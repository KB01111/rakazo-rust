// Production edge cutover gate. Applies the production Caddyfile and edge route table to the
// disposable topology stack, runs the deploy gate through Caddy and directly against Node, stops
// the edge to prove the Node fallback, recreates it at a different address with both the all-off
// table and the live table, and proves Caddy refreshed to the new address for the live restore.
// It checks the access-log canaries and always tears the stack down.
//
// Usage: pnpm test:edge-production [--skip-build] [--report <path>]
//   --skip-build  reuse the topology images already on this machine
//   --report      write the public-safe proof JSON to this path (parent directories are created)
//
// The preview listener defaults to 127.0.0.1:3201; set EDGE_PRODUCTION_PORT to override it.

import { randomBytes } from "node:crypto";
import { mkdirSync, writeFileSync } from "node:fs";
import path from "node:path";
import type { Compose } from "./topology-compose.js";
import {
  composeRunner,
  delay,
  docker,
  freePort,
  removeManagedComputers,
  topologyComposeFile,
  waitForApiHealth,
} from "./topology-compose.js";
import { seedIntegrationClaims } from "./topology-seed.js";

interface GateRow {
  check: string;
  expectedOwner: string;
  owner: string;
  status: number;
  ok: boolean;
  problems: string[];
}

interface GateReport {
  gate: string;
  ok: boolean;
  expect: string;
  summary: { checks: number; passed: number; failed: number };
  rows: GateRow[];
}

interface EdgeAddress {
  previous: string;
  current: string;
  forced: boolean;
}

const skipBuild = process.argv.includes("--skip-build");
const reportPath = reportPathFromArgs(process.argv.slice(2));
const project = `rakazo-edge-production-${process.pid}-${Date.now().toString(36)}`;
const edgeProductionComposeFile = path.resolve(
  "infra/compose/docker-compose.edge-production-preview.yml",
);
const gateScript = "/app/scripts/deploy/edge-production-gate.mjs";
// Mount the checkout's gate into the one-off container: --skip-build may reuse an app image built
// before this file existed, while production runs the copy baked into the image.
const gateOnHost = path.resolve("scripts/deploy/edge-production-gate.mjs");
const REDACTED_HEADER_KEYS = [
  "Authorization",
  "Proxy-Authorization",
  "Cookie",
  "Referer",
  "Set-Cookie",
  "Location",
];

/** `--report <path>` or `--report=<path>`; absent leaves stdout only. */
function reportPathFromArgs(args: string[]) {
  for (const [index, argument] of args.entries()) {
    if (argument.startsWith("--report=")) return argument.slice("--report=".length);
    if (argument === "--report") return args[index + 1];
  }
  return undefined;
}

if (reportPath !== undefined && (!reportPath || reportPath.startsWith("--"))) {
  console.error("--report requires a file path");
  process.exit(1);
}

function assert(condition: unknown, message: string): asserts condition {
  if (!condition) throw new Error(message);
}

function containerId(compose: Compose, service: string) {
  return compose(["ps", "--quiet", service], true).trim();
}

function imageId(container: string) {
  return docker(["inspect", container, "--format", "{{.Image}}"]).trim();
}

/** The container's address on the Compose default network. Empty when it is not attached. */
function containerAddress(container: string, network: string): string {
  const networks = JSON.parse(
    docker(["inspect", container, "--format", "{{json .NetworkSettings.Networks}}"]),
  ) as Record<string, { IPAddress?: string }>;
  return networks[network]?.IPAddress ?? "";
}

function rowFor(report: GateReport, check: string) {
  const row = report.rows.find((candidate) => candidate.check === check);
  assert(row, `the gate did not report ${check}`);
  return row;
}

/**
 * The API resolves the `caddy-edge` and `edge` trusted-proxy hostnames once and caches them for 30
 * seconds. Restart it after both containers exist so the trust list names the current addresses.
 */
async function restartApi(compose: Compose, topologyPort: number) {
  compose(["restart", "api"], false, 120_000);
  await waitForApiHealth(`http://127.0.0.1:${topologyPort}`, 120_000);
  await waitForPreview(compose, 60_000);
}

async function waitForPreview(compose: Compose, timeoutMs: number) {
  const started = Date.now();
  let last = "";
  while (Date.now() - started < timeoutMs) {
    try {
      compose(
        [
          "exec",
          "-T",
          "api",
          "node",
          "-e",
          "fetch('http://caddy-edge:8080/health').then((health) => process.exit(health.ok ? 0 : 1)).catch(() => process.exit(1))",
        ],
        true,
      );
      return;
    } catch (error) {
      last = error instanceof Error ? error.message : String(error);
    }
    await delay(500);
  }
  throw new Error(`Caddy did not become healthy: ${last}`);
}

async function waitForEdge(compose: Compose, timeoutMs: number) {
  const started = Date.now();
  let last = "";
  while (Date.now() - started < timeoutMs) {
    try {
      compose(
        [
          "exec",
          "-T",
          "api",
          "node",
          "-e",
          "fetch('http://edge:3100/health').then((response) => process.exit(response.ok ? 0 : 1)).catch(() => process.exit(1))",
        ],
        true,
      );
      return;
    } catch (error) {
      last = error instanceof Error ? error.message : String(error);
    }
    await delay(500);
  }
  throw new Error(`the edge did not become healthy: ${last}`);
}

/** Wait until Caddy sends the exact health target to Rust at the recreated edge's address. */
async function waitForRustOwnership(compose: Compose, timeoutMs: number) {
  const started = Date.now();
  let last = "";
  while (Date.now() - started < timeoutMs) {
    try {
      const output = compose(
        [
          "exec",
          "-T",
          "api",
          "node",
          "-e",
          "fetch('http://caddy-edge:8080/health', { headers: { origin: process.env.WEB_ORIGIN } }).then(async (response) => { const body = await response.text(); process.stdout.write(JSON.stringify({ status: response.status, body, cors: response.headers.get('access-control-allow-origin'), expose: response.headers.get('access-control-expose-headers') })); })",
        ],
        true,
      );
      const result = JSON.parse(output) as {
        status: number;
        body: string;
        cors: string | null;
        expose: string | null;
      };
      // Rust /health has neither CORS nor Node's x-voice-id exposure. Requiring both keeps this
      // wait from treating a Caddy retry to Node as restored Rust ownership.
      if (
        result.status === 200 &&
        result.body === '{"ok":true}' &&
        result.cors === null &&
        result.expose === null
      )
        return;
      last = JSON.stringify(result);
    } catch (error) {
      last = error instanceof Error ? error.message : String(error);
    }
    await delay(500);
  }
  throw new Error(`Caddy did not return health to Rust: ${last}`);
}

function runGate(compose: Compose, expect: "rust" | "node", origin: string): GateReport {
  const output = compose(
    [
      "run",
      "--rm",
      "--no-deps",
      "-T",
      "-e",
      `EDGE_GATE_EXPECT=${expect}`,
      "-e",
      "EDGE_GATE_PUBLIC_URL=http://caddy-edge:8080",
      "-e",
      "EDGE_GATE_NODE_URL=http://api:3100",
      "-e",
      `EDGE_GATE_ORIGIN=${origin}`,
      "-v",
      `${gateOnHost}:${gateScript}:ro`,
      "api",
      "node",
      gateScript,
    ],
    true,
    300_000,
  );
  try {
    return JSON.parse(output) as GateReport;
  } catch (error) {
    throw new Error(
      `the production gate did not print a JSON report: ${error instanceof Error ? error.message : error}\n${output.slice(-2_000)}`,
    );
  }
}

/**
 * The production access log deletes these header keys and rewrites token-bearing URIs. The gate
 * sends unique synthetic canaries in each channel; none may appear anywhere in the Caddy log, and
 * the access log itself may not keep a redacted header key.
 */
async function assertAccessLogRedacted(compose: Compose, canaries: Record<string, string>) {
  let logs = "";
  for (let attempt = 0; attempt < 20; attempt++) {
    logs = compose(["logs", "--no-color", "caddy-edge"], true);
    if (logs.includes('"logger":"http.log.access')) break;
    await delay(250);
  }
  for (const [channel, canary] of Object.entries(canaries)) {
    assert(!logs.includes(canary), `the Caddy log leaked the ${channel} canary`);
  }
  const access = logs
    .split("\n")
    .filter((line) => line.includes('"logger":"http.log.access'))
    .join("\n");
  assert(access.length > 0, "the Caddy access log has no request lines");
  assert(access.includes("token=REDACTED"), "the Caddy access log does not redact a token URI");
  for (const header of REDACTED_HEADER_KEYS) {
    assert(!access.includes(`"${header}"`), `the Caddy access log kept the ${header} header`);
  }
  assert(
    !access.includes("better-auth.session_token="),
    "the Caddy access log leaked a session cookie value",
  );
}

async function sendCanaries(previewOrigin: string) {
  const canaries = {
    cookie: `production-canary-cookie-${randomBytes(8).toString("hex")}`,
    authorization: `production-canary-auth-${randomBytes(8).toString("hex")}`,
    referer: `production-canary-referer-${randomBytes(8).toString("hex")}`,
    uri: `production-canary-uri-${randomBytes(8).toString("hex")}`,
  };
  const response = await fetch(
    `${previewOrigin}/api/v1/integration-claims?token=${encodeURIComponent(canaries.uri)}`,
    {
      headers: {
        origin: previewOrigin,
        cookie: `rakazo_canary_cookie=${canaries.cookie}`,
        authorization: `Bearer ${canaries.authorization}`,
        referer: `https://preview.rakazo.test/${canaries.referer}`,
      },
    },
  );
  assert(response.status === 200, `canary claims request answered ${response.status}`);
  await response.arrayBuffer();
  return canaries;
}

let addressHolders: string[] = [];

/**
 * Removes every temporary address holder. Returns true when none remains. "No such container"
 * counts as gone because a holder may never have started; any other failure keeps the name so the
 * gate cannot exit successfully with a live holder.
 */
function removeAddressHolders(): boolean {
  let removed = true;
  for (const name of [...addressHolders]) {
    try {
      docker(["rm", "--force", name]);
    } catch (error) {
      const detail = error instanceof Error ? error.message : String(error);
      if (!/no such container/i.test(detail)) {
        console.error(`edge production cleanup: ${name} is still running: ${detail}`);
        removed = false;
        continue;
      }
    }
    addressHolders = addressHolders.filter((holder) => holder !== name);
  }
  return removed;
}

/**
 * Recreates only the edge and returns its address before and after. Docker reuses freed addresses,
 * which can leave Caddy's dynamic refresh untested, so the old address and every earlier edge
 * address stay held by temporary containers on the same network. The new edge therefore gets an
 * address Caddy has never seen; the restore gate returning Rust proves the refresh.
 */
function recreateEdge(
  composeForEdge: Compose,
  compose: Compose,
  project: string,
  network: string,
  holderImage: string,
  earlierAddresses: string[] = [],
): EdgeAddress {
  const previous = containerAddress(containerId(compose, "edge"), network);
  assert(previous, "the edge has no address on the Compose network");
  const held = [...new Set([previous, ...earlierAddresses])];
  compose(["rm", "--stop", "--force", "edge"], false, 120_000);
  try {
    for (const [index, address] of held.entries()) {
      const holder = `${project}-edge-address-holder-${index}`;
      addressHolders.push(holder);
      docker([
        "run",
        "--detach",
        "--rm",
        "--pull",
        "never",
        "--name",
        holder,
        "--network",
        network,
        "--ip",
        address,
        "--entrypoint",
        "sleep",
        holderImage,
        "600",
      ]);
    }
    composeForEdge(["up", "--detach", "--no-deps", "--force-recreate", "edge"], false, 120_000);
    const current = containerAddress(containerId(compose, "edge"), network);
    assert(
      current && !held.includes(current),
      `the recreated edge reused an address Caddy already knew: ${current}`,
    );
    return { previous, current, forced: true };
  } finally {
    assert(removeAddressHolders(), "a temporary edge address holder could not be removed");
  }
}

const EXACT_TARGETS = [
  ["GET", "/health"],
  ["HEAD", "/health"],
  ["GET", "/api/v1/integration-claims"],
  ["HEAD", "/api/v1/integration-claims"],
  ["POST", "/rpc/capabilities/sourcePresets"],
  ["POST", "/rpc/availability/items"],
  ["POST", "/rpc/availability/set"],
  ["POST", "/rpc/availability/chooseForSpace"],
] as const;

function assertExactOwnership(report: GateReport, owner: "rust" | "node", context: string) {
  for (const [method, target] of EXACT_TARGETS) {
    assert(
      rowFor(report, `${method} ${target}`).owner === owner,
      `${method} ${target} did not report ${owner} ownership ${context}`,
    );
  }
}

async function main() {
  docker(["info", "--format", "{{.ServerVersion}}"]);
  const topologyPort = await freePort();
  const previewPort = Number(process.env.EDGE_PRODUCTION_PORT ?? 3201);
  assert(
    Number.isInteger(previewPort) && previewPort > 0 && previewPort < 65_536,
    `EDGE_PRODUCTION_PORT is not a port: ${process.env.EDGE_PRODUCTION_PORT}`,
  );
  const origin = `http://127.0.0.1:${previewPort}`;
  const baseEnv: NodeJS.ProcessEnv = { ...process.env };
  delete baseEnv.EDGE_PRODUCTION_ROUTES;
  delete baseEnv.RAKAZO_EDGE_ROUTES;
  const env: NodeJS.ProcessEnv = {
    ...baseEnv,
    TOPOLOGY_API_PORT: String(topologyPort),
    EDGE_PRODUCTION_PORT: String(previewPort),
    TOPOLOGY_APP_IMAGE: process.env.TOPOLOGY_APP_IMAGE ?? "rakazo/app:topology",
    TOPOLOGY_COMPUTER_IMAGE: process.env.TOPOLOGY_COMPUTER_IMAGE ?? "rakazo/computer:topology",
    TOPOLOGY_EDGE_IMAGE: process.env.TOPOLOGY_EDGE_IMAGE ?? "rakazo/edge:topology",
    TOPOLOGY_API_HEALTH_IMAGE:
      process.env.TOPOLOGY_API_HEALTH_IMAGE ?? "rakazo/api-health:topology",
  };
  const compose = composeRunner(project, env, [topologyComposeFile, edgeProductionComposeFile]);
  const offCompose = composeRunner(
    project,
    { ...env, EDGE_PRODUCTION_ROUTES: "/etc/rakazo/edge-prod-off.toml" },
    [topologyComposeFile, edgeProductionComposeFile],
  );
  const network = `${project}_default`;
  const holderImage = env.TOPOLOGY_APP_IMAGE ?? "rakazo/app:topology";
  let cleanupFailed = false;

  try {
    compose([
      "up",
      ...(skipBuild ? [] : ["--build"]),
      "--detach",
      "postgres",
      "computer-image",
      "api-health-image",
      "api-health",
      "supervisor",
      "api",
      "web",
      "worker",
      "edge",
      "caddy-edge",
    ]);
    await waitForApiHealth(`http://127.0.0.1:${topologyPort}`, 120_000);
    await waitForPreview(compose, 60_000);
    await restartApi(compose, topologyPort);
    seedIntegrationClaims(compose);
    // No session is used, so the sign-in rate-limit table needs no clearing.

    // 1. Live routes: every exact Rust target, every Node fallback, and /internal denial.
    const rust = runGate(compose, "rust", origin);
    assert(rust.ok, "the live production gate did not report ok");
    assertExactOwnership(rust, "rust", "on the live routes");
    assert(
      rust.rows.every((row) => row.expectedOwner !== "node" || row.owner === "node"),
      "a Node-owned fallback did not report Node ownership",
    );

    // 2. Access log: the production redaction classes survive the Caddyfile.edge copy.
    const canaries = await sendCanaries(origin);
    await assertAccessLogRedacted(compose, canaries);

    // 3. Stopped edge: Caddy's first-upstream retry falls back to the exact Node responses.
    compose(["stop", "edge"], false, 120_000);
    const fallback = runGate(compose, "node", origin);
    assert(fallback.ok, "the stopped-edge fallback gate did not report ok");
    assertExactOwnership(fallback, "node", "after stopping the edge");

    // 4. Start the edge again so the rollback recreates it from a known address, then recreate
    // only the edge with the all-off table. Caddy keeps Caddyfile.edge and both images stay
    // unchanged. The all-off gate may reach Node through the edge or through Caddy's dial fallback.
    compose(["start", "edge"], false, 120_000);
    await waitForEdge(compose, 60_000);
    const caddyBefore = containerId(compose, "caddy-edge");
    const edgeBefore = containerId(compose, "edge");
    const edgeImageBefore = imageId(edgeBefore);
    const liveAddress = containerAddress(edgeBefore, network);
    assert(liveAddress, "the edge has no address on the Compose network");

    const allOff = recreateEdge(offCompose, compose, project, network, holderImage);
    await waitForEdge(compose, 60_000);
    const rollback = runGate(compose, "node", origin);
    assert(rollback.ok, "the edge all-off rollback gate did not report ok");
    assertExactOwnership(rollback, "node", "through the all-off edge");

    // 5. Put the live table back and force another address change. The restore gate must return
    // Rust through the new address, which proves Caddy refreshed the dynamic edge upstream.
    const restore = recreateEdge(compose, compose, project, network, holderImage, [liveAddress]);
    await waitForEdge(compose, 60_000);
    await restartApi(compose, topologyPort);
    await waitForRustOwnership(compose, 60_000);
    const restored = runGate(compose, "rust", origin);
    assert(restored.ok, "the restored-edge gate did not report ok");
    assertExactOwnership(restored, "rust", "after restoring the live table at a new address");

    const caddyAfter = containerId(compose, "caddy-edge");
    const edgeAfter = containerId(compose, "edge");
    assert(caddyAfter === caddyBefore, "the rollback or restore restarted Caddy");
    assert(edgeAfter !== edgeBefore, "the rollback or restore did not recreate the edge");
    assert(
      imageId(edgeAfter) === edgeImageBefore,
      "the rollback or restore changed the edge image",
    );
    assert(
      allOff.current !== liveAddress,
      "the all-off recreate kept the edge address; Caddy's dynamic refresh was not exercised",
    );
    assert(
      restore.current !== allOff.current,
      "the restore kept the all-off edge address; Caddy's dynamic refresh was not exercised",
    );
    assert(
      restore.previous === allOff.current,
      "the restore did not start from the all-off edge address",
    );

    const artifact = {
      proof: "rust-edge-production-gate",
      ok: true,
      date: new Date().toISOString().slice(0, 10),
      previewOrigin: origin,
      previewPort,
      stack: [topologyComposeFile, edgeProductionComposeFile].map((file) =>
        path.relative(process.cwd(), file).replaceAll("\\", "/"),
      ),
      caddyfile: "infra/compose/Caddyfile.edge",
      routes: "infra/compose/edge-prod.toml",
      gate: {
        rust: { summary: rust.summary, rows: rust.rows },
        fallback: { summary: fallback.summary, rows: fallback.rows },
        rollback: { summary: rollback.summary, rows: rollback.rows },
        restored: { summary: restored.summary, rows: restored.rows },
      },
      fallback: {
        edgeStopped: true,
        exactTargetsOwnedByNode: true,
        caddyUpstream: "dynamic multi { a edge 3100; a api 3100 } refreshed every second",
        mechanism: "lb_policy first, lb_retries 2, lb_try_duration 5s, fail_duration 2s",
      },
      rollback: {
        config: "infra/compose/edge-prod-off.toml",
        selector: "EDGE_PRODUCTION_ROUTES in the preview; RAKAZO_EDGE_ROUTES in production",
        edgeRecreated: true,
        edgeImageUnchanged: true,
        caddyContainerUnchanged: true,
        caddyfileUnchanged: true,
        exactTargetsOwnedByNode: true,
        address: {
          live: liveAddress,
          allOff: allOff.current,
          restored: restore.current,
          liveToAllOffChanged: allOff.current !== liveAddress,
          allOffToRestoredChanged: restore.current !== allOff.current,
          forcedAllOff: allOff.forced,
          forcedRestore: restore.forced,
        },
        caddyRefresh:
          "dynamic multi { a edge 3100; a api 3100 } refreshed every second; the restore gate returned Rust after the edge address changed, so recreating the edge needs no Caddy reload",
      },
      accessLog: {
        classes: REDACTED_HEADER_KEYS,
        tokenUriRedacted: true,
        canariesAbsent: true,
      },
      limits: {
        edgeReplicas: 1,
        trustedProxyCacheSeconds: 30,
        readyOwner: "web",
      },
    };
    if (reportPath) {
      const target = path.resolve(reportPath);
      mkdirSync(path.dirname(target), { recursive: true });
      writeFileSync(target, `${JSON.stringify(artifact, null, 2)}\n`);
      console.error(`proof report written to ${target}`);
    }
    process.stdout.write(`${JSON.stringify(artifact, null, 2)}\n`);
  } catch (error) {
    console.error("\nEdge production logs:\n");
    try {
      console.error(compose(["logs", "--no-color", "--tail", "250"], true));
    } catch {
      // Preserve the original failure if log collection also fails.
    }
    throw error;
  } finally {
    if (!removeAddressHolders()) cleanupFailed = true;
    if (!removeManagedComputers(compose, project)) cleanupFailed = true;
    try {
      compose(["down", "--volumes", "--remove-orphans"]);
    } catch (error) {
      cleanupFailed = true;
      console.error(
        `edge production cleanup failed: ${error instanceof Error ? error.message : error}`,
      );
    }
    if (cleanupFailed) process.exitCode = 1;
  }
}

main().catch((error) => {
  console.error(error);
  process.exit(1);
});

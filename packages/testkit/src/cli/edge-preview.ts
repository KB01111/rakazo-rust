// Caddy-fronted edge preview gate. Applies the preview overlay on the production-shaped topology
// stack, proves every Rust-owned and Node fallback path through Caddy, recreates only the edge with
// the one-config rollback, proves Node owns everything, then restores and proves Rust again.
//
// Usage: pnpm test:edge-preview [--skip-build]
//   --skip-build  reuse the topology and Caddy images already on this machine
//
// The preview listener defaults to 127.0.0.1:3200; set EDGE_PREVIEW_PORT to override it. The gate
// lives on its own Compose project and always tears the stack, volumes, and computers down.

import { writeFileSync } from "node:fs";
import path from "node:path";
import type { Compose } from "./topology-compose.js";
import {
  composeRunner,
  delay,
  docker,
  edgePreviewComposeFile,
  freePort,
  removeManagedComputers,
  topologyComposeFile,
  waitForApiHealth,
} from "./topology-compose.js";
import { clearRateLimits, seedIntegrationClaims } from "./topology-seed.js";

interface ProofReport {
  preview: string;
  expect: string;
  scope: string;
  ok: boolean;
  canaries?: Record<string, string>;
  steps: {
    health?: { ownedBy?: string };
    claims?: { ownedBy?: string };
    presets?: { ownership?: string };
    rpc?: {
      emailMatches?: boolean;
      userIdPresent?: boolean;
      spaceIdPresent?: boolean;
    };
    rateLimit?: {
      attempts?: number;
      spoofedForwardedFor?: number;
      statuses?: number[];
      blockedOnAttempt?: number;
      blocked?: number;
      retryAfterHeader?: boolean;
    };
    export?: {
      entries?: number;
      entryCountsEqual?: boolean;
      payloadsEqual?: boolean;
      payloadEntriesCompared?: number;
      manifestEqualIgnoringExportedAt?: boolean;
    };
  };
}

interface EdgeAddress {
  previous: string;
  current: string;
  forced: boolean;
}

const skipBuild = process.argv.includes("--skip-build");
const project = `rakazo-edge-preview-${process.pid}-${Date.now().toString(36)}`;
const proofScript = "/app/scripts/edge/caddy-preview-proof.mjs";
const composeFiles = [topologyComposeFile, edgePreviewComposeFile];
const REDACTED_HEADER_KEYS = [
  "Authorization",
  "Proxy-Authorization",
  "Cookie",
  "Referer",
  "Set-Cookie",
  "Location",
];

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
          "Promise.all([fetch('http://caddy:8080/health'), fetch('http://caddy:8080/ready')]).then(([health, ready]) => process.exit(health.ok && ready.ok ? 0 : 1)).catch(() => process.exit(1))",
        ],
        true,
      );
      return;
    } catch (error) {
      last = error instanceof Error ? error.message : String(error);
    }
    await delay(500);
  }
  throw new Error(`Caddy did not become healthy and ready: ${last}`);
}

function runProof(compose: Compose, overrides: Record<string, string>): ProofReport {
  const args = ["run", "--rm", "--no-deps", "-T"];
  for (const [name, value] of Object.entries(overrides)) args.push("-e", `${name}=${value}`);
  args.push("api", "node", proofScript);
  const output = compose(args, true, 300_000);
  try {
    return JSON.parse(output) as ProofReport;
  } catch (error) {
    throw new Error(
      `preview proof did not print a JSON report: ${error instanceof Error ? error.message : error}\n${output.slice(-2_000)}`,
    );
  }
}

/**
 * The production access log deletes these header keys and rewrites token-bearing URIs. The proof
 * sends unique canaries in each channel; none may appear anywhere in the Caddy log, and the access
 * log itself may not keep a redacted header key. Caddy's own reverse-proxy warnings also mask
 * Cookie values, so a value check stays on the whole log while key checks stay on access lines.
 */
function assertAccessLogRedacted(logs: string, canaries: Record<string, string>) {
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

/**
 * Two controls separate the trust failures. Both run inside the long-lived API container, so they
 * do not consume the one-off proof container's bucket.
 *
 * - Eleven direct requests to the API's loopback, each with a different spoofed X-Forwarded-For and
 *   the same synthetic email, must share the untrusted loopback bucket: ten 401 then a 429. Under a
 *   trust-all configuration every spoof would be a new client and the eleventh would stay 401.
 * - One failed sign-in through Caddy with a different synthetic email and the API container's own
 *   address must stay 401 after the proof container exhausted its bucket. If the API trusted no
 *   forwarded hop, both Caddy clients would bucket as the edge address and this would be 429.
 */
function proveClientIdentityControls(compose: Compose, origin: string) {
  const directScript = [
    `const origin = ${JSON.stringify(origin)};`,
    'const email = "direct-client@rakazo.test";',
    "const statuses = [];",
    "const spoofs = [];",
    "(async () => {",
    "  for (let index = 0; index < 11; index += 1) {",
    '    const spoof = "192.0.2." + (index + 1);',
    "    spoofs.push(spoof);",
    '    const response = await fetch("http://127.0.0.1:3100/api/auth/sign-in/email", {',
    '      method: "POST",',
    '      headers: { "content-type": "application/json", origin, "x-forwarded-for": spoof },',
    '      body: JSON.stringify({ email, password: "definitely-not-the-password" }),',
    "    });",
    "    statuses.push(response.status);",
    "    await response.arrayBuffer();",
    "  }",
    "  process.stdout.write(JSON.stringify({ statuses, spoofs: spoofs.length }));",
    "  process.exit(0);",
    "})().catch((error) => { console.error(error); process.exit(1); });",
  ].join("\n");
  const direct = JSON.parse(
    compose(["exec", "-T", "api", "node", "-e", directScript], true, 120_000),
  ) as { statuses: number[]; spoofs: number };
  assert(
    direct.statuses.length === 11,
    `the direct control answered ${direct.statuses.length} times`,
  );
  assert(
    direct.statuses.slice(0, 10).every((status) => status === 401),
    `the direct control's first ten answers were ${direct.statuses.join(",")}; expected 401`,
  );
  assert(
    direct.statuses[10] === 429,
    `the direct control's eleventh answer was ${direct.statuses[10]}, expected 429; trust-all would leave it 401`,
  );

  const secondScript = [
    `const origin = ${JSON.stringify(origin)};`,
    'fetch("http://caddy:8080/api/auth/sign-in/email", {',
    '  method: "POST",',
    '  headers: { "content-type": "application/json", origin, "x-forwarded-for": "203.0.113.77" },',
    '  body: JSON.stringify({ email: "second-caddy-client@rakazo.test", password: "definitely-not-the-password" }),',
    "}).then(async (response) => {",
    "  await response.arrayBuffer();",
    "  process.stdout.write(JSON.stringify({ status: response.status }));",
    "  process.exit(0);",
    "}).catch((error) => { console.error(error); process.exit(1); });",
  ].join("\n");
  const second = JSON.parse(
    compose(["exec", "-T", "api", "node", "-e", secondScript], true, 60_000),
  ) as { status: number };
  assert(
    second.status === 401,
    `a second Caddy client answered ${second.status}, expected an unblocked 401`,
  );
  return { direct, second };
}

let addressHolder: string | undefined;

/**
 * Removes the temporary address holder. Returns true when no holder remains. "No such container"
 * counts as gone because the holder may never have started; any other failure keeps the name so the
 * gate cannot exit successfully with a live holder.
 */
function removeAddressHolder(): boolean {
  if (!addressHolder) return true;
  const name = addressHolder;
  try {
    docker(["rm", "--force", name]);
  } catch (error) {
    const detail = error instanceof Error ? error.message : String(error);
    if (!/no such container/i.test(detail)) {
      console.error(`edge preview cleanup: ${name} is still running: ${detail}`);
      return false;
    }
  }
  addressHolder = undefined;
  return true;
}

/**
 * The API resolves the `caddy` and `edge` trusted-proxy hostnames once and caches them for 30
 * seconds. Restart it after both containers exist, and after every edge recreate, so the trust list
 * never keeps an old edge address.
 */
async function restartApi(compose: Compose, topologyPort: number) {
  compose(["restart", "api"], false, 120_000);
  await waitForApiHealth(`http://127.0.0.1:${topologyPort}`, 120_000);
  await waitForPreview(compose, 60_000);
}

/**
 * Recreates only the edge and returns its address before and after. Docker often reuses the old
 * address, which would leave Caddy's dynamic refresh and the API's trust cache untested, so hold the
 * old address with a temporary container on the same network and start the edge again.
 */
function recreateEdge(
  composeForEdge: Compose,
  compose: Compose,
  project: string,
  network: string,
  holderImage: string,
): EdgeAddress {
  const previous = containerAddress(containerId(compose, "edge"), network);
  assert(previous, "the edge has no address on the Compose network");
  composeForEdge(["up", "--detach", "--no-deps", "--force-recreate", "edge"], false, 120_000);
  let current = containerAddress(containerId(compose, "edge"), network);
  assert(current, "the recreated edge has no address on the Compose network");
  if (current !== previous) return { previous, current, forced: false };

  const holder = `${project}-edge-address-holder`;
  addressHolder = holder;
  let holderRemoved = true;
  try {
    compose(["rm", "--stop", "--force", "edge"], false, 120_000);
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
      previous,
      "--entrypoint",
      "sleep",
      holderImage,
      "600",
    ]);
    composeForEdge(["up", "--detach", "--no-deps", "--force-recreate", "edge"], false, 120_000);
    current = containerAddress(containerId(compose, "edge"), network);
    assert(
      current && current !== previous,
      `the edge kept its address ${previous} even with that address held`,
    );
  } finally {
    holderRemoved = removeAddressHolder();
  }
  assert(holderRemoved, "the temporary edge address holder could not be removed");
  return { previous, current, forced: true };
}

async function main() {
  docker(["info", "--format", "{{.ServerVersion}}"]);
  const topologyPort = await freePort();
  const previewPort = Number(process.env.EDGE_PREVIEW_PORT ?? 3200);
  assert(
    Number.isInteger(previewPort) && previewPort > 0 && previewPort < 65_536,
    `EDGE_PREVIEW_PORT is not a port: ${process.env.EDGE_PREVIEW_PORT}`,
  );
  const origin = `http://127.0.0.1:${previewPort}`;
  const baseEnv: NodeJS.ProcessEnv = { ...process.env };
  delete baseEnv.EDGE_PREVIEW_ROUTES;
  const env: NodeJS.ProcessEnv = {
    ...baseEnv,
    TOPOLOGY_API_PORT: String(topologyPort),
    EDGE_PREVIEW_PORT: String(previewPort),
    TOPOLOGY_APP_IMAGE: process.env.TOPOLOGY_APP_IMAGE ?? "rakazo/app:topology",
    TOPOLOGY_COMPUTER_IMAGE: process.env.TOPOLOGY_COMPUTER_IMAGE ?? "rakazo/computer:topology",
    TOPOLOGY_EDGE_IMAGE: process.env.TOPOLOGY_EDGE_IMAGE ?? "rakazo/edge:topology",
    TOPOLOGY_API_HEALTH_IMAGE:
      process.env.TOPOLOGY_API_HEALTH_IMAGE ?? "rakazo/api-health:topology",
  };
  const compose = composeRunner(project, env, composeFiles);
  const offCompose = composeRunner(
    project,
    { ...env, EDGE_PREVIEW_ROUTES: "/etc/rakazo/edge-preview-off.toml" },
    composeFiles,
  );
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
      "caddy",
    ]);
    await waitForApiHealth(`http://127.0.0.1:${topologyPort}`, 120_000);
    await waitForPreview(compose, 60_000);
    // The API started before Caddy and the edge, so its first hostname lookup can fail and cache
    // that failure. Restart it once both trusted-proxy hostnames resolve.
    await restartApi(compose, topologyPort);
    seedIntegrationClaims(compose);

    const network = `${project}_default`;
    const holderImage = env.TOPOLOGY_APP_IMAGE ?? "rakazo/app:topology";
    const before = {
      caddy: containerId(compose, "caddy"),
      edge: containerId(compose, "edge"),
      edgeAddress: containerAddress(containerId(compose, "edge"), network),
    };
    assert(before.caddy, "the Caddy container is not running");
    assert(before.edge, "the edge container is not running");
    assert(before.edgeAddress, "the edge has no address on the Compose network");
    const edgeImage = imageId(before.edge);

    // 1. Live routes: every Rust-owned target and every Node fallback through Caddy.
    clearRateLimits(compose);
    const onReport = runProof(compose, {
      PREVIEW_EXPECT: "rust",
      PREVIEW_SCOPE: "full",
    });
    assert(onReport.ok, "the live preview proof did not report ok");
    assert(onReport.steps.health?.ownedBy === "rust", "health did not come from Rust");
    assert(onReport.steps.claims?.ownedBy === "rust", "claims did not come from Rust");
    assert(onReport.steps.presets?.ownership === "rust", "presets did not come from Rust");
    assert(onReport.steps.rateLimit?.blocked === 429, "the rate limiter did not answer 429");
    assert(
      onReport.steps.rpc?.emailMatches === true &&
        onReport.steps.rpc?.userIdPresent === true &&
        onReport.steps.rpc?.spaceIdPresent === true,
      "the RPC identity checks did not pass",
    );
    assert(
      onReport.steps.export?.entryCountsEqual === true &&
        onReport.steps.export?.payloadsEqual === true &&
        (onReport.steps.export?.payloadEntriesCompared ?? 0) > 0,
      "the Caddy archive did not match the direct Node archive, or had no payload entries",
    );
    assertAccessLogRedacted(
      compose(["logs", "--no-color", "caddy"], true),
      onReport.canaries ?? {},
    );
    const controls = proveClientIdentityControls(compose, origin);

    // 2. One-config rollback: recreate only the edge with every route off. Caddy and the images
    // stay exactly as they were; the switch is one mounted file and one environment variable.
    const rollbackAddress = recreateEdge(offCompose, compose, project, network, holderImage);
    await restartApi(compose, topologyPort);
    const rolledBack = {
      caddy: containerId(compose, "caddy"),
      edge: containerId(compose, "edge"),
      edgeAddress: containerAddress(containerId(compose, "edge"), network),
    };
    assert(
      rolledBack.caddy === before.caddy,
      "the rollback restarted Caddy; the switch must need only the edge",
    );
    assert(rolledBack.edge !== before.edge, "the rollback did not recreate the edge");
    const rollbackImageUnchanged = imageId(rolledBack.edge) === edgeImage;
    assert(rollbackImageUnchanged, "the rollback changed the edge image");
    assert(
      rolledBack.edgeAddress !== before.edgeAddress,
      "the rollback kept the edge address; Caddy's dynamic refresh was not exercised",
    );

    clearRateLimits(compose);
    const rollbackReport = runProof(compose, {
      PREVIEW_EXPECT: "node",
      PREVIEW_SCOPE: "full",
    });
    assert(rollbackReport.ok, "the rollback proof did not report ok");
    assert(rollbackReport.steps.health?.ownedBy === "node", "health did not return to Node");
    assert(rollbackReport.steps.claims?.ownedBy === "node", "claims did not return to Node");
    assert(rollbackReport.steps.presets?.ownership === "node", "presets did not return to Node");
    assert(
      rollbackReport.steps.rateLimit?.blocked === 429,
      "the Node rate limiter did not answer 429",
    );

    // 3. Restore the live routes and prove the Rust markers are back.
    const restoreAddress = recreateEdge(compose, compose, project, network, holderImage);
    await restartApi(compose, topologyPort);
    const restored = {
      caddy: containerId(compose, "caddy"),
      edge: containerId(compose, "edge"),
      edgeAddress: containerAddress(containerId(compose, "edge"), network),
    };
    assert(restored.edge !== rolledBack.edge, "the restore did not recreate the edge");
    const restoreImageUnchanged = imageId(restored.edge) === edgeImage;
    assert(restoreImageUnchanged, "the restore changed the edge image");
    assert(
      restored.edgeAddress !== rolledBack.edgeAddress,
      "the restore kept the edge address; Caddy's dynamic refresh was not exercised",
    );
    clearRateLimits(compose);
    const restoredReport = runProof(compose, {
      PREVIEW_EXPECT: "rust",
      PREVIEW_SCOPE: "quick",
    });
    assert(restoredReport.ok, "the restore proof did not report ok");
    assert(restoredReport.steps.health?.ownedBy === "rust", "health stayed on Node after restore");
    assert(restoredReport.steps.claims?.ownedBy === "rust", "claims stayed on Node after restore");
    assert(
      restoredReport.steps.presets?.ownership === "rust",
      "presets stayed on Node after restore",
    );

    const artifact = {
      proof: "rust-edge-caddy-preview",
      ok: true,
      date: new Date().toISOString().slice(0, 10),
      previewOrigin: origin,
      previewPort,
      composeProject: project,
      stack: composeFiles.map((file) => path.relative(process.cwd(), file).replaceAll("\\", "/")),
      rollback: {
        config: "infra/compose/edge-preview-off.toml",
        selector: "EDGE_PREVIEW_ROUTES",
        caddyContainerUnchanged: rolledBack.caddy === before.caddy,
        edgeContainerRecreated: rolledBack.edge !== before.edge,
        edgeImageUnchanged: rollbackImageUnchanged,
        restoredImageUnchanged: restoreImageUnchanged,
        edgeAddress: {
          live: before.edgeAddress,
          rollback: rolledBack.edgeAddress,
          restored: restored.edgeAddress,
          liveToRollbackChanged: rolledBack.edgeAddress !== before.edgeAddress,
          rollbackToRestoreChanged: restored.edgeAddress !== rolledBack.edgeAddress,
          addressHeldToForceRollbackChange: rollbackAddress.forced,
          addressHeldToForceRestoreChange: restoreAddress.forced,
        },
        apiRestartedAfterEveryEdgeRecreate: true,
        caddyRefresh:
          "Caddy's dynamic upstream is configured with `refresh 1s`; the proof observed successful requests after the edge address changed, and the Caddy container ID stayed unchanged",
        trustedProxyRefresh:
          "The API was restarted after each edge recreate so its caddy/edge hostname cache resolved the current address. A production rollback that changes the edge address needs the 30-second trusted-proxy refresh or an API restart. Caddy is configured with `refresh 1s`; the proof observed successful requests after the address changed without recreating the Caddy container. The route-file switch still needs no image rebuild or Caddy rewrite.",
        nodeOwned: {
          health: rollbackReport.steps.health?.ownedBy,
          claims: rollbackReport.steps.claims?.ownedBy,
          presets: rollbackReport.steps.presets?.ownership,
        },
        restoredRust: {
          health: restoredReport.steps.health?.ownedBy,
          claims: restoredReport.steps.claims?.ownedBy,
          presets: restoredReport.steps.presets?.ownership,
        },
      },
      accessLog: {
        classes: REDACTED_HEADER_KEYS,
        tokenUriRedacted: true,
        canariesAbsent: true,
      },
      clientIdentity: {
        throughCaddy: {
          attempts: onReport.steps.rateLimit?.attempts,
          spoofedForwardedFor: onReport.steps.rateLimit?.spoofedForwardedFor,
          statuses: onReport.steps.rateLimit?.statuses,
          blockedOnAttempt: onReport.steps.rateLimit?.blockedOnAttempt,
          retryAfterHeader: onReport.steps.rateLimit?.retryAfterHeader,
        },
        directToNode: {
          attempts: controls.direct.statuses.length,
          spoofedForwardedFor: controls.direct.spoofs,
          statuses: controls.direct.statuses,
          blockedOnAttempt: controls.direct.statuses.length,
        },
        secondCaddyClient: {
          status: controls.second.status,
          blocked: controls.second.status === 429,
        },
        bucketKey: "resolved client address + auth path",
        bucketIsolation:
          "the disposable rateLimit table is cleared between phases; each phase still proves ten allowed then 429",
        trustAllControl:
          "eleven direct requests from the API loopback, each with a different spoofed X-Forwarded-For, share one bucket: ten 401 then 429. Trust-all would leave the eleventh at 401.",
        noTrustControl:
          "one failed sign-in from the API container through Caddy, with a different synthetic email, stays 401 after the proof container's bucket is exhausted. Trusting no forwarded hop would bucket both Caddy clients as the edge address and answer 429.",
      },
      exportParity: {
        entries: onReport.steps.export?.entries,
        entryCountsEqual: onReport.steps.export?.entryCountsEqual,
        payloadsEqual: onReport.steps.export?.payloadsEqual,
        payloadEntriesCompared: onReport.steps.export?.payloadEntriesCompared,
        manifestEqualIgnoringExportedAt: onReport.steps.export?.manifestEqualIgnoringExportedAt,
      },
      runs: { on: onReport, rollback: rollbackReport, restored: restoredReport },
    };
    const reportPath = path.resolve("rust/edge/report/edge-preview-proof.json");
    writeFileSync(reportPath, `${JSON.stringify(artifact, null, 2)}\n`);
    process.stdout.write(`${JSON.stringify(artifact, null, 2)}\n`);
  } catch (error) {
    console.error("\nEdge preview logs:\n");
    try {
      console.error(compose(["logs", "--no-color", "--tail", "250"], true));
    } catch {
      // Preserve the original failure if log collection also fails.
    }
    throw error;
  } finally {
    if (!removeAddressHolder()) cleanupFailed = true;
    if (!removeManagedComputers(compose, project)) cleanupFailed = true;
    try {
      compose(["down", "--volumes", "--remove-orphans"]);
    } catch (error) {
      cleanupFailed = true;
      console.error(
        `edge preview cleanup failed: ${error instanceof Error ? error.message : error}`,
      );
    }
    if (cleanupFailed) process.exitCode = 1;
  }
}

main().catch((error) => {
  console.error(error);
  process.exit(1);
});

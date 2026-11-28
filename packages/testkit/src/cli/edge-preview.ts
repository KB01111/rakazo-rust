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
    rateLimit?: { blocked?: number };
  };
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
 * A genuinely different client is not blocked by the bucket the proof exhausted. This runs inside
 * the long-lived API container, so its loopback peer is a different client address from the
 * one-off proof container that Caddy saw. The spoofed X-Forwarded-For must be ignored.
 */
function proveDirectClientNotBlocked(compose: Compose, origin: string) {
  const script = [
    `const origin = ${JSON.stringify(origin)};`,
    'fetch("http://127.0.0.1:3100/api/auth/sign-in/email", {',
    '  method: "POST",',
    '  headers: { "content-type": "application/json", origin, "x-forwarded-for": "198.51.100.99" },',
    '  body: JSON.stringify({ email: "direct-client@rakazo.test", password: "definitely-not-the-password" }),',
    "}).then(async (response) => {",
    "  const text = await response.text();",
    "  process.stdout.write(JSON.stringify({ status: response.status, text: text.slice(0, 200) }));",
    "  process.exit(response.status === 401 ? 0 : 1);",
    "}).catch((error) => { console.error(error); process.exit(1); });",
  ].join("\n");
  const output = compose(["exec", "-T", "api", "node", "-e", script], true, 60_000);
  const result = JSON.parse(output) as { status: number; text: string };
  assert(
    result.status === 401,
    `the direct client answered ${result.status}, expected an unblocked 401: ${result.text}`,
  );
  return result;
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
    seedIntegrationClaims(compose);

    const before = {
      caddy: containerId(compose, "caddy"),
      edge: containerId(compose, "edge"),
    };
    assert(before.caddy, "the Caddy container is not running");
    assert(before.edge, "the edge container is not running");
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
    assertAccessLogRedacted(
      compose(["logs", "--no-color", "caddy"], true),
      onReport.canaries ?? {},
    );
    const directClient = proveDirectClientNotBlocked(compose, origin);

    // 2. One-config rollback: recreate only the edge with every route off. Caddy and the images
    // stay exactly as they were; the switch is one mounted file and one environment variable.
    offCompose(["up", "--detach", "--no-deps", "--force-recreate", "edge"], false, 120_000);
    await waitForPreview(compose, 60_000);
    const rolledBack = {
      caddy: containerId(compose, "caddy"),
      edge: containerId(compose, "edge"),
    };
    assert(
      rolledBack.caddy === before.caddy,
      "the rollback restarted Caddy; the switch must need only the edge",
    );
    assert(rolledBack.edge !== before.edge, "the rollback did not recreate the edge");
    assert(imageId(rolledBack.edge) === edgeImage, "the rollback changed the edge image");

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
    compose(["up", "--detach", "--no-deps", "--force-recreate", "edge"], false, 120_000);
    await waitForPreview(compose, 60_000);
    const restored = containerId(compose, "edge");
    assert(restored !== rolledBack.edge, "the restore did not recreate the edge");
    assert(imageId(restored) === edgeImage, "the restore changed the edge image");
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
        caddyContainerUnchanged: true,
        edgeContainerRecreated: true,
        edgeImageUnchanged: true,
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
        spoofedForwardedForAttempts: 10,
        oneClientBucket: true,
        blocked: onReport.steps.rateLimit?.blocked,
        directClientStatus: directClient.status,
        directClientBlocked: false,
        bucketIsolation:
          "the disposable rateLimit table is cleared between phases; each phase still proves 10 allowed then 429",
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

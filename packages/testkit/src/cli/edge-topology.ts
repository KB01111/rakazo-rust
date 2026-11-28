// Reproducible edge-topology gate. It starts the production-shaped Compose stack, the Rust health
// service, and the transport-only Rust edge, then runs scripts/edge/topology-proof.mjs inside a
// one-off API container. Neither Rust service publishes a port, so the proof reaches them over the
// Compose network.
//
// Usage: pnpm test:edge-topology [--keep] [--skip-build]
//   --skip-build  reuse the topology images already on this machine
//   --keep        leave the stack and its volumes running; prints the cleanup command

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

const keep = process.argv.includes("--keep");
const skipBuild = process.argv.includes("--skip-build");
const project = `rakazo-edge-topology-${process.pid}-${Date.now().toString(36)}`;
const proofScript = "/app/scripts/edge/topology-proof.mjs";

// Synthetic rows for the public integration-claims proof. One transaction, one statement, and
// idempotent ids keep a rerun against a kept stack from duplicating or half-seeding the cases.
const INTEGRATION_CLAIMS_SEED = `
INSERT INTO plugin_submissions
  (id, email, name, website, description, status, claim, "reviewedAt", "updatedAt")
VALUES
  ('topology-claim-pending', 'pending@rakazo.test', 'Topology Pending',
   'https://pending.rakazo.test', 'Synthetic pending claim.', 'pending', 'topology-pending',
   TIMESTAMP '2026-01-05 00:00:00', TIMESTAMP '2026-01-05 00:00:00'),
  ('topology-claim-old', 'old@rakazo.test', 'Topology Old',
   'https://old.rakazo.test', 'Synthetic older approved claim.', 'approved', 'topology-claims',
   TIMESTAMP '2026-01-01 00:00:00', TIMESTAMP '2026-01-01 00:00:00'),
  ('topology-claim-new', 'new@rakazo.test', 'Topology New',
   'https://new.rakazo.test', 'Synthetic newer approved claim.', 'approved', 'topology-claims',
   TIMESTAMP '2026-01-02 00:00:00', TIMESTAMP '2026-01-02 00:00:00'),
  ('topology-claim-no-website', 'no-website@rakazo.test', 'Topology No Website',
   NULL, 'Synthetic approved claim without a website.', 'approved', 'topology-no-website',
   TIMESTAMP '2026-01-03 00:00:00', TIMESTAMP '2026-01-03 00:00:00'),
  ('topology-claim-no-claim', 'no-claim@rakazo.test', 'Topology No Claim',
   'https://no-claim.rakazo.test', 'Synthetic approved submission without a claim.', 'approved', NULL,
   TIMESTAMP '2026-01-04 00:00:00', TIMESTAMP '2026-01-04 00:00:00')
ON CONFLICT (id) DO NOTHING;
`;

async function main() {
  docker(["info", "--format", "{{.ServerVersion}}"]);
  const port = Number(process.env.TOPOLOGY_API_PORT ?? (await freePort()));
  const baseUrl = `http://127.0.0.1:${port}`;
  const env = {
    ...process.env,
    TOPOLOGY_API_PORT: String(port),
    TOPOLOGY_APP_IMAGE: process.env.TOPOLOGY_APP_IMAGE ?? "rakazo/app:topology",
    TOPOLOGY_COMPUTER_IMAGE: process.env.TOPOLOGY_COMPUTER_IMAGE ?? "rakazo/computer:topology",
    TOPOLOGY_EDGE_IMAGE: process.env.TOPOLOGY_EDGE_IMAGE ?? "rakazo/edge:topology",
    TOPOLOGY_API_HEALTH_IMAGE:
      process.env.TOPOLOGY_API_HEALTH_IMAGE ?? "rakazo/api-health:topology",
  };
  const compose = composeRunner(project, env);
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
    ]);
    await waitForApiHealth(baseUrl, 120_000);
    await waitForEdgeHealth(compose, 60_000);
    seedIntegrationClaims(compose);
    // The API service one-off carries the API environment and working directory, joins the
    // Compose network, and publishes no ports.
    const report = compose(
      ["run", "--rm", "--no-deps", "-T", "api", "node", proofScript],
      true,
      300_000,
    );
    process.stdout.write(report);
  } catch (error) {
    console.error("\nEdge topology logs:\n");
    try {
      console.error(compose(["logs", "--no-color", "--tail", "250"], true));
    } catch {
      // Preserve the original failure if log collection also fails.
    }
    throw error;
  } finally {
    if (keep) {
      console.log(
        `Edge topology kept running. Clean up with: docker compose -p ${project} -f ${topologyComposeFile} down -v`,
      );
    } else {
      if (!removeManagedComputers(compose, project)) cleanupFailed = true;
      try {
        compose(["down", "--volumes", "--remove-orphans"]);
      } catch (error) {
        cleanupFailed = true;
        console.error(
          `edge topology cleanup failed: ${error instanceof Error ? error.message : error}`,
        );
      }
      if (cleanupFailed) process.exitCode = 1;
    }
  }
}

function seedIntegrationClaims(compose: Compose) {
  compose(
    [
      "exec",
      "-T",
      "postgres",
      "psql",
      "-U",
      "rakazo",
      "-d",
      "rakazo",
      "--single-transaction",
      "--set",
      "ON_ERROR_STOP=1",
      "--command",
      INTEGRATION_CLAIMS_SEED,
    ],
    true,
    60_000,
  );
}

async function waitForEdgeHealth(compose: Compose, timeoutMs: number) {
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
          "Promise.all([fetch('http://edge:3100/health'), fetch('http://edge:3100/ready')]).then(([health, ready]) => process.exit(health.ok && ready.ok ? 0 : 1)).catch(() => process.exit(1))",
        ],
        true,
      );
      return;
    } catch (error) {
      last = error instanceof Error ? error.message : String(error);
    }
    await delay(500);
  }
  throw new Error(`edge did not become healthy and ready: ${last}`);
}

main().catch((error) => {
  console.error(error);
  process.exit(1);
});

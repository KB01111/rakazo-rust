// Reproducible edge-topology gate. It starts the production-shaped Compose stack, the Rust health
// service, and the transport-only Rust edge, then runs scripts/edge/topology-proof.mjs inside a
// one-off API container. Neither Rust service publishes a port, so the proof reaches them over the
// Compose network.
//
// Usage: pnpm test:edge-topology [--keep] [--skip-build] [--report <path>]
//   --skip-build  reuse the topology images already on this machine
//   --keep        leave the stack and its volumes running; prints the cleanup command
//   --report      write the proof's JSON stdout to this path (parent directories are created)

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

const keep = process.argv.includes("--keep");
const skipBuild = process.argv.includes("--skip-build");
const reportPath = reportPathFromArgs(process.argv.slice(2));
const project = `rakazo-edge-topology-${process.pid}-${Date.now().toString(36)}`;
const proofScript = "/app/scripts/edge/topology-proof.mjs";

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
    if (reportPath) {
      const target = path.resolve(reportPath);
      mkdirSync(path.dirname(target), { recursive: true });
      writeFileSync(target, `${report.trimEnd()}\n`);
      console.error(`proof report written to ${target}`);
    }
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

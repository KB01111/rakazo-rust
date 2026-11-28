// Shared helpers for the production-shaped Compose topology gates. The gates use a disposable
// project name and clean up the stack, its volumes, and any managed computers it provisioned.
import { spawnSync } from "node:child_process";
import { get } from "node:http";
import { createServer } from "node:net";
import path from "node:path";
import { computerNetworkNameFor } from "@rakazo/sandbox-supervisor/computer-spec";

export const topologyComposeFile = path.resolve("infra/compose/docker-compose.topology.yml");
export const edgePreviewComposeFile = path.resolve("infra/compose/docker-compose.edge-preview.yml");

export type Compose = (args: string[], capture?: boolean, timeoutMs?: number) => string;

export function composeRunner(
  project: string,
  env: NodeJS.ProcessEnv,
  files: string[] = [topologyComposeFile],
): Compose {
  return (args, capture = false, timeoutMs) =>
    command(
      "docker",
      ["compose", "--project-name", project, ...files.flatMap((file) => ["--file", file]), ...args],
      env,
      capture,
      timeoutMs,
    );
}

export function docker(args: string[]) {
  return command("docker", args, process.env, true);
}

/**
 * The deployment-details route refuses browser-shaped requests, and Node's `fetch` sends
 * `sec-fetch-mode: cors`. Use the plain HTTP client so this readiness poll is not mistaken for a
 * browser request.
 */
function internalHealth(baseUrl: string): Promise<{ ok: boolean; body: Record<string, unknown> }> {
  return new Promise((resolve, reject) => {
    const request = get(`${baseUrl}/internal/health`, { agent: false }, (response) => {
      const chunks: Buffer[] = [];
      response.on("data", (chunk: Buffer) => chunks.push(chunk));
      response.on("end", () => {
        try {
          const body = JSON.parse(Buffer.concat(chunks).toString("utf8")) as Record<
            string,
            unknown
          >;
          const status = response.statusCode ?? 0;
          resolve({ ok: status >= 200 && status < 300, body });
        } catch (error) {
          reject(error instanceof Error ? error : new Error(String(error)));
        }
      });
      response.on("error", reject);
    });
    request.on("error", reject);
    request.setTimeout(5_000, () => request.destroy(new Error("internal health timed out")));
  });
}

export async function waitForApiHealth(baseUrl: string, timeoutMs: number) {
  const started = Date.now();
  let last = "";
  while (Date.now() - started < timeoutMs) {
    try {
      const { ok, body } = await internalHealth(baseUrl);
      if (
        ok &&
        body.jobs === "graphile" &&
        body.runtime === "scripted" &&
        body.sandbox === "docker"
      ) {
        return;
      }
      last = JSON.stringify(body);
    } catch (error) {
      last = error instanceof Error ? error.message : String(error);
    }
    await delay(500);
  }
  throw new Error(`topology API did not become healthy: ${last}`);
}

export async function waitForComposeHealth(compose: Compose, service: string, timeoutMs: number) {
  const started = Date.now();
  while (Date.now() - started < timeoutMs) {
    const containerId = compose(["ps", "--quiet", service], true).trim();
    if (containerId) {
      const status = docker([
        "inspect",
        containerId,
        "--format",
        "{{.State.Health.Status}}",
      ]).trim();
      if (status === "healthy") return;
      if (status === "unhealthy") throw new Error(`${service} became unhealthy`);
    }
    await delay(500);
  }
  throw new Error(`${service} did not become healthy`);
}

export function isolatedSupervisorNetworks(supervisorId: string, projectName: string): string[] {
  if (!supervisorId) return [];
  const networks = JSON.parse(
    docker(["inspect", supervisorId, "--format", "{{json .NetworkSettings.Networks}}"]),
  ) as Record<string, unknown>;
  return Object.keys(networks).filter((name) => name !== `${projectName}_default`);
}

export function removeManagedComputers(compose: Compose, projectName: string): boolean {
  try {
    const supervisorId = compose(["ps", "--quiet", "supervisor"], true).trim();
    const networks = new Set(isolatedSupervisorNetworks(supervisorId, projectName));
    // A failed run may provision a computer without ever opening its screen.
    // Such a network has no supervisor peer; discover it from this disposable
    // topology's own database, never from unrelated managed host computers.
    try {
      const homes = compose(
        [
          "exec",
          "-T",
          "postgres",
          "psql",
          "-U",
          "rakazo",
          "-d",
          "rakazo",
          "-Atc",
          'SELECT "homeKey" FROM computers',
        ],
        true,
      );
      for (const home of homes.split("\n").filter(Boolean)) {
        networks.add(computerNetworkNameFor(home));
      }
    } catch {
      // The database may not exist yet when Compose startup itself fails.
    }
    for (const networkName of networks) {
      const ids = docker([
        "ps",
        "--all",
        "--quiet",
        "--filter",
        `network=${networkName}`,
        "--filter",
        "label=rakazo.managed=true",
      ])
        .split("\n")
        .map((id) => id.trim())
        .filter(Boolean);
      if (ids.length) docker(["rm", "--force", ...ids]);
      const networkId = docker([
        "network",
        "ls",
        "--quiet",
        "--filter",
        `name=^${networkName}$`,
      ]).trim();
      if (!networkId) continue;
      const peers = JSON.parse(
        docker(["network", "inspect", networkId, "--format", "{{json .Containers}}"]),
      ) as Record<string, unknown>;
      for (const peerId of Object.keys(peers)) {
        const owner = docker([
          "inspect",
          peerId,
          "--format",
          '{{index .Config.Labels "com.docker.compose.project"}}',
        ]).trim();
        if (owner === projectName) docker(["network", "disconnect", networkId, peerId]);
      }
      docker(["network", "rm", networkId]);
    }
    return true;
  } catch (error) {
    console.error(
      `managed computer cleanup failed: ${error instanceof Error ? error.message : error}`,
    );
    return false;
  }
}

export function freePort() {
  return new Promise<number>((resolve, reject) => {
    const server = createServer();
    server.once("error", reject);
    server.listen(0, "127.0.0.1", () => {
      const address = server.address();
      if (!address || typeof address === "string") {
        server.close();
        reject(new Error("could not allocate a topology port"));
        return;
      }
      const { port } = address;
      server.close((error) => (error ? reject(error) : resolve(port)));
    });
  });
}

export function delay(ms: number) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

function command(
  commandName: string,
  args: string[],
  env: NodeJS.ProcessEnv,
  capture: boolean,
  timeoutMs?: number,
) {
  const result = spawnSync(commandName, args, {
    env,
    encoding: "utf8",
    stdio: capture ? "pipe" : "inherit",
    timeout: timeoutMs,
  });
  if (result.error) throw result.error;
  if (result.status !== 0) {
    const detail = [result.stdout, result.stderr].filter(Boolean).join("\n").trim();
    throw new Error(
      `${commandName} ${args.join(" ")} exited ${result.status}${detail ? `\n${detail}` : ""}`,
    );
  }
  return result.stdout ?? "";
}

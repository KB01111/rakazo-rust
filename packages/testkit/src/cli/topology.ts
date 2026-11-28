import type { RunsListOutput, ThreadSnapshot } from "@rakazo/contracts";
import { isTerminal } from "@rakazo/core";
import {
  composeRunner,
  delay,
  docker,
  freePort,
  isolatedSupervisorNetworks,
  removeManagedComputers,
  topologyComposeFile,
  waitForApiHealth,
  waitForComposeHealth,
} from "./topology-compose.js";

const keep = process.argv.includes("--keep");
const skipBuild = process.argv.includes("--skip-build");
const project = `rakazo-topology-${process.pid}-${Date.now().toString(36)}`;

async function main() {
  docker(["info", "--format", "{{.ServerVersion}}"]);
  const port = Number(process.env.TOPOLOGY_API_PORT ?? (await freePort()));
  const baseUrl = `http://127.0.0.1:${port}`;
  const env = {
    ...process.env,
    TOPOLOGY_API_PORT: String(port),
    TOPOLOGY_APP_IMAGE: process.env.TOPOLOGY_APP_IMAGE ?? "rakazo/app:topology",
    TOPOLOGY_COMPUTER_IMAGE: process.env.TOPOLOGY_COMPUTER_IMAGE ?? "rakazo/computer:topology",
  };
  const compose = composeRunner(project, env);
  let cookie: string | undefined;
  let botId: string | undefined;

  try {
    compose([
      "up",
      ...(skipBuild ? [] : ["--build"]),
      "--detach",
      "postgres",
      "computer-image",
      "supervisor",
      "api",
      "web",
      "worker",
    ]);
    await waitForApiHealth(baseUrl, 120_000);
    await waitForWorker(compose, 60_000);
    await waitForComposeHealth(compose, "web", 60_000);

    compose(["stop", "worker"]);
    cookie = await signup(baseUrl);
    const bot = await rpc<{ id: string }>(baseUrl, cookie, "bots/create", {
      name: "Topology",
      title: "Topology smoke bot",
      description: "Exercises the production-shaped test topology",
      instructions: "Use the file tool when asked to write a file.",
      notifyOnFinish: false,
    });
    botId = bot.id;
    const sent = await rpc<{ runId: string }>(baseUrl, cookie, "threads/send", {
      botId: bot.id,
      text: "write a file in your home called notes/result.txt that says topology-recovery-ok",
    });
    const queued = await rpc<ThreadSnapshot>(baseUrl, cookie, "threads/get", { botId: bot.id });
    if (queued.run?.id !== sent.runId || queued.run.status !== "queued") {
      throw new Error(
        `run was not left queued while worker was stopped: ${JSON.stringify(queued.run)}`,
      );
    }

    compose(["start", "worker"]);
    const completed = await waitForRun(baseUrl, cookie, bot.id, sent.runId, 90_000);
    if (completed.runId !== sent.runId || completed.status !== "completed") {
      throw new Error(`worker did not complete queued run: ${JSON.stringify(completed)}`);
    }
    const file = await rpc<{ content: string }>(baseUrl, cookie, "computer/readFile", {
      botId: bot.id,
      path: "notes/result.txt",
    });
    if (file.content !== "topology-recovery-ok\n") {
      throw new Error(`unexpected sandbox file content: ${JSON.stringify(file.content)}`);
    }
    const computer = await rpc<{ state: string }>(baseUrl, cookie, "computer/status", {
      botId: bot.id,
    });
    if (computer.state !== "running") {
      throw new Error(`Docker computer did not remain running: ${JSON.stringify(computer)}`);
    }
    // File-only runs leave desktops unopened. Request the actual screen before
    // checking the supervisor/web peers that the screen connection attaches.
    const screen = await rpc<{ url: string | null }>(baseUrl, cookie, "computer/screenUrl", {
      botId: bot.id,
    });
    if (!screen.url) throw new Error("Docker computer did not expose a screen");
    assertComputerNetworkIsolation(compose, project);
    await rpc(baseUrl, cookie, "bots/remove", { botId: bot.id });
    botId = undefined;

    console.log(
      JSON.stringify(
        {
          ok: true,
          topology: [
            "postgres",
            "api",
            "web-proxy",
            "graphile-worker",
            "supervisor",
            "docker-computer",
          ],
          recovery: "queued while worker stopped, completed after worker restart",
          runId: sent.runId,
        },
        null,
        2,
      ),
    );
  } catch (error) {
    console.error("\nTopology logs:\n");
    try {
      console.error(compose(["logs", "--no-color", "--tail", "250"], true));
    } catch {
      // Preserve the original failure if log collection also fails.
    }
    throw error;
  } finally {
    if (keep) {
      console.log(
        `Topology kept running. Clean up with: docker compose -p ${project} -f ${topologyComposeFile} down -v`,
      );
    } else {
      if (cookie && botId) {
        await rpc(baseUrl, cookie, "bots/remove", { botId }).catch(() => undefined);
      }
      if (!removeManagedComputers(compose, project)) process.exitCode = 1;
      try {
        compose(["down", "--volumes", "--remove-orphans"]);
      } catch (error) {
        process.exitCode = 1;
        console.error(`topology cleanup failed: ${error instanceof Error ? error.message : error}`);
      }
    }
  }
}

async function signup(baseUrl: string) {
  const response = await fetch(`${baseUrl}/api/auth/sign-up/email`, {
    method: "POST",
    headers: { "content-type": "application/json", origin: baseUrl },
    body: JSON.stringify({
      email: `topology-${Date.now()}@rakazo.test`,
      password: "password12",
      name: "Topology",
    }),
  });
  if (!response.ok) throw new Error(`signup failed ${response.status}: ${await response.text()}`);
  const cookies = response.headers.getSetCookie?.() ?? [];
  const cookie = cookies.length
    ? cookies.map((value) => value.split(";")[0]).join("; ")
    : response.headers.get("set-cookie")?.split(";")[0];
  if (!cookie) throw new Error("signup response did not include a session cookie");
  return cookie;
}

async function rpc<T>(baseUrl: string, cookie: string, procedure: string, input: unknown = {}) {
  const response = await fetch(`${baseUrl}/rpc/${procedure}`, {
    method: "POST",
    headers: { "content-type": "application/json", cookie, origin: baseUrl },
    body: JSON.stringify({ json: input }),
  });
  const text = await response.text();
  const parsed = JSON.parse(text) as { json?: T; error?: { message?: string } };
  if (!response.ok || parsed.error) {
    throw new Error(`${procedure} failed ${response.status}: ${parsed.error?.message ?? text}`);
  }
  return parsed.json as T;
}

async function waitForRun(
  baseUrl: string,
  cookie: string,
  botId: string,
  runId: string,
  timeoutMs: number,
) {
  const started = Date.now();
  while (Date.now() - started < timeoutMs) {
    // Thread snapshots intentionally omit completed runs. Inspect persisted run
    // history so a reply from another run cannot stand in for this completion.
    const recent = await rpc<RunsListOutput>(baseUrl, cookie, "runs/list", { filter: "recent" });
    const run = recent.runs.find((run) => run.runId === runId && run.botId === botId);
    if (run && isTerminal(run.status)) return run;
    await delay(300);
  }
  throw new Error(`timed out waiting for run ${runId}`);
}

async function waitForWorker(
  compose: (args: string[], capture?: boolean) => string,
  timeoutMs: number,
) {
  const started = Date.now();
  while (Date.now() - started < timeoutMs) {
    const logs = compose(["logs", "--no-color", "--tail", "100", "worker"], true);
    // The worker logs readiness as a structured JSON record; match its message field alone so
    // the sink's key order does not matter.
    if (logs.includes('"message":"worker ready"')) return;
    await delay(500);
  }
  throw new Error("Graphile worker did not become ready");
}

function assertComputerNetworkIsolation(
  compose: (args: string[], capture?: boolean) => string,
  projectName: string,
) {
  const supervisorId = compose(["ps", "--quiet", "supervisor"], true).trim();
  const webId = compose(["ps", "--quiet", "web"], true).trim();
  const networkNames = isolatedSupervisorNetworks(supervisorId, projectName);
  if (networkNames.length !== 1) {
    throw new Error(`expected one isolated computer network: ${JSON.stringify(networkNames)}`);
  }
  const peers = JSON.parse(
    docker(["network", "inspect", networkNames[0]!, "--format", "{{json .Containers}}"]),
  ) as Record<string, { Name?: string }>;
  const computerIds = Object.keys(peers).filter(
    (containerId) => containerId !== supervisorId && containerId !== webId,
  );
  if (computerIds.length !== 1) {
    throw new Error(`expected one computer peer: ${JSON.stringify(Object.values(peers))}`);
  }
  const computerId = computerIds[0]!;
  const managed = docker([
    "inspect",
    computerId,
    "--format",
    '{{index .Config.Labels "rakazo.managed"}}',
  ]).trim();
  if (managed !== "true") throw new Error("isolated peer is not a managed computer");
  const [spec] = JSON.parse(docker(["inspect", computerId])) as Array<{
    Config?: { User?: string };
    HostConfig?: { CapDrop?: string[]; SecurityOpt?: string[]; PidsLimit?: number };
  }>;
  if (
    spec?.Config?.User !== "1000:1000" ||
    !spec.HostConfig?.CapDrop?.includes("ALL") ||
    !spec.HostConfig.SecurityOpt?.some((option) => option.startsWith("no-new-privileges")) ||
    spec.HostConfig.PidsLimit !== 2048
  ) {
    throw new Error(`computer hardening is incomplete: ${JSON.stringify(spec)}`);
  }
  const expected = new Set([computerId, supervisorId, webId]);
  const actual = Object.keys(peers);
  if (actual.length !== expected.size || actual.some((containerId) => !expected.has(containerId))) {
    const peerNames = Object.values(peers).flatMap((peer) => (peer.Name ? [peer.Name] : []));
    throw new Error(`unexpected isolated screen peers: ${JSON.stringify(peerNames)}`);
  }
}

main().catch((error) => {
  console.error(error);
  process.exit(1);
});

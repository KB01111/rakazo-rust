// Local parity between Node's `chooseForSpace` and the Rust
// `POST /rpc/availability/chooseForSpace` route.
//
// Runs only with a disposable local PostgreSQL database whose migrations have run and whose
// runtime login matches the stored row-level-security bypass key. For every case it builds two
// identical fresh fixtures: it runs Node's real oRPC handler and `chooseForSpace`, records the
// returned bytes and every affected row, removes the fixture, rebuilds it, runs the Rust binary,
// and compares both the HTTP result and all rows. It also captures Node's exact validation,
// NOT_FOUND, and CONFLICT envelopes and both outage paths.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { existsSync } from "node:fs";
import http from "node:http";
import path from "node:path";
import readline from "node:readline";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../..");
const databaseUrl = process.env.DATABASE_URL;
const skip = !databaseUrl
  ? "DATABASE_URL must point at a disposable local PostgreSQL database"
  : localDatabase(databaseUrl)
    ? false
    : "DATABASE_URL must point at localhost, 127.0.0.1 or ::1";

const ROUTE = "/rpc/availability/chooseForSpace";
const ORIGIN = "https://app.example.test";
const TOKEN = "synthetic-auth-sidecar-token-0123456789";
const FIXTURE_TIME = "2026-01-01T00:00:00.000Z";

function localDatabase(value) {
  try {
    const url = new URL(value);
    const local = ["localhost", "127.0.0.1", "::1", "[::1]"].includes(url.hostname);
    return local && (url.protocol === "postgres:" || url.protocol === "postgresql:");
  } catch {
    return false;
  }
}

function deferred() {
  let resolve;
  let reject;
  const promise = new Promise((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function withTimeout(promise, milliseconds, label) {
  let timer;
  const timeout = new Promise((_, reject) => {
    timer = setTimeout(() => reject(new Error(`timed out: ${label}`)), milliseconds);
  });
  return Promise.race([promise, timeout]).finally(() => clearTimeout(timer));
}

function binaryPath() {
  if (process.env.API_HEALTH_BIN) return process.env.API_HEALTH_BIN;
  const name = process.platform === "win32" ? "rakazo-api-health.exe" : "rakazo-api-health";
  return path.join(root, "rust/api/target/release", name);
}

async function startStub() {
  let current = null;
  const seen = [];
  const server = http.createServer((request, response) => {
    request.resume();
    request.on("end", () => {
      seen.push({ url: request.url, headers: request.headers });
      response.writeHead(current ? 200 : 401, { "content-type": "application/json" });
      response.end(
        JSON.stringify(current ? { actor: current, sessionId: "session-1" } : { actor: null }),
      );
    });
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const { port } = server.address();
  return {
    url: `http://127.0.0.1:${port}`,
    seen,
    set(actor) {
      current = actor;
    },
    close() {
      server.closeAllConnections();
      return new Promise((resolve) => server.close(resolve));
    },
  };
}

async function startRust({ internal, database }) {
  const binary = binaryPath();
  assert.ok(
    existsSync(binary),
    `build the Rust service first: cargo build --manifest-path rust/api/Cargo.toml --release`,
  );
  const env = { ...process.env };
  for (const name of [
    "RAKAZO_API_LISTEN",
    "RAKAZO_API_DB_POOL_MAX",
    "RAKAZO_AUTH_SIDECAR_TOKEN",
    "WEB_ORIGIN",
    "MAX_UPLOAD_SIZE_MB",
  ]) {
    delete env[name];
  }
  env.RAKAZO_API_LISTEN = "127.0.0.1:0";
  env.RAKAZO_API_INTERNAL_URL = internal;
  env.RAKAZO_AUTH_SIDECAR_TOKEN = TOKEN;
  env.WEB_ORIGIN = ORIGIN;
  env.MAX_UPLOAD_SIZE_MB = "10";
  env.RAKAZO_API_DB_POOL_MAX = "2";
  env.DATABASE_URL = database;

  const child = spawn(binary, [], { env, stdio: ["ignore", "pipe", "pipe"] });
  let stderr = "";
  child.stderr.setEncoding("utf8");
  child.stderr.on("data", (chunk) => {
    stderr += chunk;
  });

  const lines = readline.createInterface({ input: child.stdout });
  const listening = deferred();
  let exited = false;
  child.on("exit", (code, signal) => {
    exited = true;
    listening.reject(
      new Error(`the Rust service exited before listening (${code ?? signal}): ${stderr}`),
    );
  });
  lines.on("line", (line) => {
    if (!line.includes('"event":"listening"')) return;
    try {
      listening.resolve(`http://${JSON.parse(line).address}`);
    } catch (error) {
      listening.reject(new Error(`bad listening line ${line}: ${error}`));
    }
  });

  const url = await withTimeout(listening.promise, 10_000, "Rust listening").catch((error) => {
    child.kill("SIGKILL");
    throw error;
  });
  return {
    url,
    async close() {
      lines.close();
      if (exited) return;
      child.kill("SIGTERM");
      const timer = setTimeout(() => child.kill("SIGKILL"), 5_000);
      await once(child, "exit").catch(() => {});
      clearTimeout(timer);
    },
  };
}

/** The bytes and content type of one request; `input` uses oRPC's JSON envelope. */
function requestPayload(spec) {
  return spec.body === undefined ? JSON.stringify({ json: spec.input }) : spec.body;
}

function requestContentType(spec) {
  if (spec.body !== undefined) return spec.contentType;
  return spec.contentType ?? "application/json";
}

function request(baseUrl, spec) {
  return new Promise((resolve, reject) => {
    const payload = requestPayload(spec);
    const contentType = requestContentType(spec);
    const request = http.request(
      new URL(ROUTE, baseUrl),
      {
        method: "POST",
        agent: false,
        headers: {
          origin: ORIGIN,
          cookie: "session_token=synthetic",
          "content-length": Buffer.byteLength(payload),
          ...(contentType === undefined ? {} : { "content-type": contentType }),
        },
      },
      (response) => {
        const chunks = [];
        response.on("data", (chunk) => chunks.push(chunk));
        response.on("end", () =>
          resolve({
            status: response.statusCode,
            headers: response.headers,
            body: Buffer.concat(chunks).toString("utf8"),
          }),
        );
      },
    );
    request.on("error", reject);
    request.end(payload);
  });
}

function actorFor(user, spaceId) {
  return {
    userId: user.id,
    spaceId,
    email: user.email,
    isDeploymentOwner: false,
  };
}

/** Node's real oRPC handler for this procedure, wrapping `chooseForSpace` in a tenant context. */
async function nodeHandler() {
  const { implement, onError } = await import("@orpc/server");
  const { RPCHandler } = await import("@orpc/server/fetch");
  const { appContract } = await import("@rakazo/contracts");
  const { createLogger, installLogger } = await import("@rakazo/logging");
  const { runAsTenant } = await import("@rakazo/db");
  const { chooseForSpace } = await import("../src/spaces/name-claims.ts");
  const { handleRpcError } = await import("../src/rpc-errors.ts");
  installLogger(createLogger({ service: "availability-choose-parity", level: "off", sinks: [] }));

  return async function run(prisma, actor, spec) {
    const osi = implement({
      availability: { chooseForSpace: appContract.availability.chooseForSpace },
    }).$context();
    const router = osi.router({
      availability: {
        chooseForSpace: osi.availability.chooseForSpace.handler(async ({ context, input }) => {
          await chooseForSpace(prisma, context.actor, input);
          return { ok: true };
        }),
      },
    });
    const rpc = new RPCHandler(router, {
      clientInterceptors: [onError((error, { path }) => handleRpcError(error, path))],
    });
    const contentType = requestContentType(spec);
    const { response } = await runAsTenant(actor, () =>
      rpc.handle(
        new Request(`http://127.0.0.1${ROUTE}`, {
          method: "POST",
          headers: contentType === undefined ? {} : { "content-type": contentType },
          body: requestPayload(spec),
        }),
        { prefix: "/rpc", context: { actor } },
      ),
    );
    return {
      status: response.status,
      body: await response.text(),
    };
  };
}

/**
 * Node's real Hono app, mounted with `mountRpcRoute`, for the handler and session outage paths.
 * A bare `RPCHandler` misses the route's `Retry-After` and Hono's plain-text session failure.
 */
async function nodeOutageResponses(actor) {
  const { Hono } = await import("hono");
  const { cors } = await import("hono/cors");
  const { implement } = await import("@orpc/server");
  const { appContract } = await import("@rakazo/contracts");
  const { createLogger, installLogger } = await import("@rakazo/logging");
  const { requestLogging } = await import("@rakazo/logging/hono");
  const { mountRpcRoute } = await import("../src/http/rpc-route.ts");
  const { handleHttpError } = await import("../src/rpc-errors.ts");
  const { chooseForSpace } = await import("../src/spaces/name-claims.ts");
  installLogger(createLogger({ service: "availability-choose-parity", level: "off", sinks: [] }));

  const outage = () =>
    Object.assign(new Error("Can't reach database server at db:5432"), { code: "P1001" });
  const outagePrisma = { $transaction: async () => Promise.reject(outage()) };
  const env = {
    webOrigin: ORIGIN,
    apiUrl: ORIGIN,
    authUrl: ORIGIN,
    nodeEnv: "test",
    maxUploadSizeBytes: 16 * 1024 * 1024,
    minimumClientBuilds: {},
  };

  function build({ requestSession, handler }) {
    const osi = implement({
      availability: { chooseForSpace: appContract.availability.chooseForSpace },
    }).$context();
    const router = osi.router({
      availability: {
        chooseForSpace: osi.availability.chooseForSpace.handler(({ context, input }) =>
          handler(context.actor, input),
        ),
      },
    });
    const app = new Hono();
    app.onError(handleHttpError);
    app.use(
      "*",
      requestLogging(
        createLogger({ service: "availability-choose-parity", level: "off", sinks: [] }),
      ),
    );
    app.use(
      "*",
      cors({
        origin: ORIGIN,
        credentials: true,
        exposeHeaders: ["x-rakazo-build", "x-voice-id"],
      }),
    );
    app.use("/rpc/*", async (c, next) => {
      await next();
      c.header("cache-control", "no-store");
    });
    mountRpcRoute(app, router, requestSession, env);
    return app;
  }

  const call = async (app) => {
    const response = await app.request(`http://127.0.0.1${ROUTE}`, {
      method: "POST",
      headers: { "content-type": "application/json", origin: ORIGIN },
      body: JSON.stringify({ json: { spaceId: "space", items: [] } }),
    });
    return {
      status: response.status,
      contentType: response.headers.get("content-type"),
      retryAfter: response.headers.get("retry-after"),
      cacheControl: response.headers.get("cache-control"),
      body: await response.text(),
    };
  };

  const handlerApp = build({
    requestSession: async () => ({ actor, sessionId: "session-1" }),
    handler: (contextActor, input) => chooseForSpace(outagePrisma, contextActor, input),
  });
  const sessionApp = build({
    requestSession: async () => {
      throw outage();
    },
    handler: () => undefined,
  });
  return {
    handler: await call(handlerApp),
    session: await call(sessionApp),
  };
}

/** The rows a case can affect, read as system so nothing is hidden by row-level security. */
async function snapshot(prisma, userIds) {
  const { runAsSystem } = await import("@rakazo/db");
  return runAsSystem("availability-choose parity snapshot", async () => {
    const [skills, servers, installs, skillSpaces, serverSpaces, installSpaces, secrets] =
      await Promise.all([
        prisma.agentSkill.findMany({
          where: { userId: { in: userIds } },
          select: {
            id: true,
            spaceId: true,
            userId: true,
            name: true,
            source: true,
            installId: true,
            allSpaces: true,
            updatedAt: true,
          },
          orderBy: { id: "asc" },
        }),
        prisma.mcpServer.findMany({
          where: { userId: { in: userIds } },
          select: {
            id: true,
            spaceId: true,
            userId: true,
            slug: true,
            secretId: true,
            installId: true,
            allSpaces: true,
            updatedAt: true,
          },
          orderBy: { id: "asc" },
        }),
        prisma.capabilityInstall.findMany({
          where: { userId: { in: userIds } },
          select: {
            id: true,
            spaceId: true,
            userId: true,
            kind: true,
            name: true,
            source: true,
            secretId: true,
            allSpaces: true,
          },
          orderBy: { id: "asc" },
        }),
        prisma.agentSkillSpace.findMany({
          where: { userId: { in: userIds } },
          select: { skillId: true, spaceId: true, userId: true },
          orderBy: [{ skillId: "asc" }, { spaceId: "asc" }],
        }),
        prisma.mcpServerSpace.findMany({
          where: { userId: { in: userIds } },
          select: { serverId: true, spaceId: true, userId: true },
          orderBy: [{ serverId: "asc" }, { spaceId: "asc" }],
        }),
        prisma.capabilityInstallSpace.findMany({
          where: { userId: { in: userIds } },
          select: { installId: true, spaceId: true, userId: true },
          orderBy: [{ installId: "asc" }, { spaceId: "asc" }],
        }),
        prisma.secret.findMany({
          where: { userId: { in: userIds } },
          select: { id: true, userId: true, spaceId: true, kind: true, ciphertext: true },
          orderBy: { id: "asc" },
        }),
      ]);
    const fixtureTime = Date.parse(FIXTURE_TIME);
    return {
      agentSkills: skills.map(({ updatedAt, ...row }) => ({
        ...row,
        updatedAfterFixture: updatedAt.getTime() > fixtureTime,
      })),
      mcpServers: servers.map(({ updatedAt, ...row }) => ({
        ...row,
        updatedAfterFixture: updatedAt.getTime() > fixtureTime,
      })),
      capabilityInstalls: installs,
      agentSkillSpaces: skillSpaces,
      mcpServerSpaces: serverSpaces,
      capabilityInstallSpaces: installSpaces,
      secrets,
    };
  });
}

function caseIds(stamp, name) {
  const prefix = `${stamp}-${name}`;
  return {
    owner: {
      id: `${prefix}-owner`,
      email: `${prefix}-owner@rakazo.test`,
      organizationId: `${prefix}-owner-org`,
    },
    other: {
      id: `${prefix}-other`,
      email: `${prefix}-other@rakazo.test`,
      organizationId: `${prefix}-other-org`,
    },
    spaces: [`${prefix}-space-a`, `${prefix}-space-b`, `${prefix}-space-c`, `${prefix}-space-d`],
    deletingSpace: `${prefix}-space-deleting`,
    otherSpace: `${prefix}-other-space`,
    skill: `${prefix}-skill`,
    skillB: `${prefix}-skill-b`,
    server: `${prefix}-server`,
    serverB: `${prefix}-server-b`,
    install: `${prefix}-install`,
    secret: `${prefix}-secret`,
    childSkill: `${prefix}-child-skill`,
    childServer: `${prefix}-child-server`,
  };
}

async function createFixture(prisma, ids) {
  const { runAsSystem } = await import("@rakazo/db");
  await runAsSystem("availability-choose parity seed", async () => {
    const now = new Date(FIXTURE_TIME);
    for (const user of [ids.owner, ids.other]) {
      await prisma.user.create({
        data: {
          id: user.id,
          name: user.id,
          email: user.email,
          emailVerified: true,
          createdAt: now,
          updatedAt: now,
        },
      });
      await prisma.organization.create({
        data: { id: user.organizationId, name: user.id, slug: user.organizationId, createdAt: now },
      });
      await prisma.member.create({
        data: {
          id: `${user.id}-member`,
          organizationId: user.organizationId,
          userId: user.id,
          role: "owner",
          createdAt: now,
        },
      });
    }
    for (const [index, spaceId] of [...ids.spaces, ids.deletingSpace].entries()) {
      await prisma.space.create({
        data: {
          id: spaceId,
          organizationId: ids.owner.organizationId,
          name: spaceId,
          isDefault: index === 0,
          createdByUserId: ids.owner.id,
          createdAt: now,
          ...(spaceId === ids.deletingSpace ? { deletingAt: now } : {}),
        },
      });
      await prisma.spaceMember.create({
        data: {
          id: `${spaceId}-member`,
          spaceId,
          organizationId: ids.owner.organizationId,
          userId: ids.owner.id,
          role: "owner",
          createdAt: now,
        },
      });
    }
    await prisma.space.create({
      data: {
        id: ids.otherSpace,
        organizationId: ids.other.organizationId,
        name: ids.otherSpace,
        isDefault: true,
        createdByUserId: ids.other.id,
        createdAt: now,
      },
    });
    await prisma.spaceMember.create({
      data: {
        id: `${ids.otherSpace}-member`,
        spaceId: ids.otherSpace,
        organizationId: ids.other.organizationId,
        userId: ids.other.id,
        role: "owner",
        createdAt: now,
      },
    });
  });
}

async function destroyFixture(prisma, ids) {
  const { runAsSystem } = await import("@rakazo/db");
  await runAsSystem("availability-choose parity cleanup", async () => {
    await prisma.organization.deleteMany({
      where: { id: { in: [ids.owner.organizationId, ids.other.organizationId] } },
    });
    await prisma.user.deleteMany({ where: { id: { in: [ids.owner.id, ids.other.id] } } });
  });
}

/** Shared item seeds. Each case uses the ids it needs. */
function seeds(prisma, ids) {
  const now = new Date(FIXTURE_TIME);
  return {
    async skill({
      id = ids.skill,
      name = "Synthetic Skill",
      spaceId = ids.spaces[0],
      allSpaces = false,
      availableIn = [],
      source = "user",
      installId = null,
      userId = ids.owner.id,
    } = {}) {
      await prisma.agentSkill.create({
        data: {
          id,
          spaceId,
          userId,
          name,
          description: "Synthetic skill",
          content: "Synthetic content",
          source,
          installId,
          allSpaces,
          createdAt: now,
          updatedAt: now,
        },
      });
      for (const available of availableIn) {
        await prisma.agentSkillSpace.create({
          data: { skillId: id, spaceId: available, userId },
        });
      }
    },
    async server({
      id = ids.server,
      slug = "synthetic-server",
      spaceId = ids.spaces[0],
      allSpaces = false,
      availableIn = [],
      secretId = null,
      installId = null,
      userId = ids.owner.id,
    } = {}) {
      await prisma.mcpServer.create({
        data: {
          id,
          spaceId,
          userId,
          slug,
          name: slug,
          description: "",
          transport: "streamable_http",
          endpoint: "https://mcp.example.test/mcp",
          secretId,
          installId,
          allSpaces,
          createdAt: now,
          updatedAt: now,
        },
      });
      for (const available of availableIn) {
        await prisma.mcpServerSpace.create({
          data: { serverId: id, spaceId: available, userId },
        });
      }
    },
    async install({
      id = ids.install,
      kind = "plugin",
      name = "Synthetic Plugin",
      spaceId = ids.spaces[0],
      allSpaces = false,
      availableIn = [],
      secretId = null,
      userId = ids.owner.id,
    } = {}) {
      await prisma.capabilityInstall.create({
        data: {
          id,
          spaceId,
          userId,
          kind,
          name,
          source: "synthetic",
          secretId,
          allSpaces,
          createdAt: now,
        },
      });
      for (const available of availableIn) {
        await prisma.capabilityInstallSpace.create({
          data: { installId: id, spaceId: available, userId },
        });
      }
    },
    async secret({ id = ids.secret, spaceId = ids.spaces[0], userId = ids.owner.id } = {}) {
      await prisma.secret.create({
        data: { id, userId, spaceId, kind: "mcp", ciphertext: "synthetic-ciphertext" },
      });
    },
  };
}

function items(...entries) {
  return (ids) =>
    entries.map(([kind, id]) => ({
      kind,
      id: typeof id === "function" ? id(ids) : id,
    }));
}

const cases = [
  {
    // All three kinds gain the new space; the install's child rows and secret follow it.
    name: "all-kinds-new-space",
    target: (ids) => ids.spaces[3],
    seed: async ({ skill, server, install, secret }, ids) => {
      await secret();
      await install({ name: "Choose Plugin", secretId: ids.secret });
      await skill({
        id: ids.childSkill,
        name: "Choose Child Skill",
        source: "plugin",
        installId: ids.install,
      });
      await server({
        id: ids.childServer,
        slug: "choose-child-server",
        secretId: ids.secret,
        installId: ids.install,
      });
      await server({ id: ids.serverB, slug: "choose-server", spaceId: ids.spaces[1] });
      await skill({ name: "Choose Skill" });
    },
    input: items(
      ["install", (ids) => ids.install],
      ["mcpServer", (ids) => ids.serverB],
      ["skill", (ids) => ids.skill],
    ),
  },
  {
    // An item available everywhere that is left out moves to the actor's other spaces.
    name: "all-spaces-left-out",
    target: (ids) => ids.spaces[3],
    seed: async ({ skill }) => {
      await skill({ name: "Everywhere", allSpaces: true });
    },
    input: items(),
  },
  {
    // An item only in the new space has nowhere else to stay, so leaving it out keeps it.
    name: "only-in-target-left-out",
    target: (ids) => ids.spaces[3],
    seed: async ({ skill }, ids) => {
      await skill({ name: "Only Here", spaceId: ids.spaces[3] });
    },
    input: items(),
  },
  {
    // The item is also elsewhere, so leaving it out removes only the new space.
    name: "target-and-other-left-out",
    target: (ids) => ids.spaces[3],
    seed: async ({ skill }, ids) => {
      await skill({
        name: "Two Spaces",
        spaceId: ids.spaces[3],
        availableIn: [ids.spaces[0]],
      });
    },
    input: items(),
  },
  {
    // Already here and chosen is a no-op.
    name: "already-here-chosen",
    target: (ids) => ids.spaces[3],
    seed: async ({ skill }, ids) => {
      await skill({
        name: "Already Here",
        spaceId: ids.spaces[3],
        availableIn: [ids.spaces[0]],
      });
    },
    input: items(["skill", (ids) => ids.skill]),
  },
  {
    // Duplicate requested entries collapse to one placement.
    name: "duplicate-items",
    target: (ids) => ids.spaces[3],
    seed: async ({ skill }) => {
      await skill({ name: "Duplicate Skill" });
    },
    input: (ids) => [
      { kind: "skill", id: ids.skill },
      { kind: "skill", id: ids.skill },
      { kind: "skill", id: ids.skill },
    ],
  },
  {
    // Two items in the new space, one with another home: the one with a home moves out, the
    // other stays because it has nowhere else.
    name: "empty-choice-mixed",
    target: (ids) => ids.spaces[3],
    seed: async ({ skill }, ids) => {
      await skill({ id: ids.skill, name: "Alpha Holder", spaceId: ids.spaces[3] });
      await skill({
        id: ids.skillB,
        name: "Beta Holder",
        spaceId: ids.spaces[3],
        availableIn: [ids.spaces[0]],
      });
    },
    input: items(),
  },
  {
    // A skill owned by another user and a nonexistent id are invisible and change nothing.
    name: "invisible-items",
    target: (ids) => ids.spaces[3],
    seed: async ({ skill }, ids) => {
      await skill({
        id: ids.skillB,
        name: "Other User Skill",
        spaceId: ids.otherSpace,
        userId: ids.other.id,
      });
    },
    input: (ids) => [
      { kind: "skill", id: ids.skillB },
      { kind: "skill", id: `${ids.skillB}-missing` },
      { kind: "install", id: `${ids.install}-missing` },
    ],
  },
  {
    // The target belongs to another user.
    name: "second-user-target",
    target: (ids) => ids.otherSpace,
    status: 404,
    seed: async ({ skill }) => {
      await skill({ name: "Owner Skill" });
    },
    input: items(["skill", (ids) => ids.skill]),
  },
  {
    // The target space is being deleted.
    name: "deleting-target",
    target: (ids) => ids.deletingSpace,
    status: 404,
    seed: async ({ skill }) => {
      await skill({ name: "Deleting Target" });
    },
    input: items(["skill", (ids) => ids.skill]),
  },
  {
    // Two same-named skills cannot both enter the new space; the first placement rolls back with
    // the install placed before it.
    name: "skill-conflict-rollback",
    status: 409,
    target: (ids) => ids.spaces[2],
    seed: async ({ skill, install, secret }, ids) => {
      await secret();
      await install({ name: "Rollback Plugin", secretId: ids.secret });
      await skill({ id: ids.skill, name: "Rollback Duo" });
      await skill({ id: ids.skillB, name: "Rollback Duo", spaceId: ids.spaces[1] });
    },
    input: (ids) => [
      { kind: "install", id: ids.install },
      { kind: "skill", id: ids.skill },
      { kind: "skill", id: ids.skillB },
    ],
  },
  {
    // Two same-slug MCP servers cannot both enter the new space.
    name: "server-conflict-rollback",
    status: 409,
    target: (ids) => ids.spaces[2],
    seed: async ({ server, install }, ids) => {
      await install({ name: "Server Rollback Plugin" });
      await server({ id: ids.server, slug: "rollback-server" });
      await server({ id: ids.serverB, slug: "rollback-server", spaceId: ids.spaces[1] });
    },
    input: (ids) => [
      { kind: "install", id: ids.install },
      { kind: "mcpServer", id: ids.server },
      { kind: "mcpServer", id: ids.serverB },
    ],
  },
  {
    // A plugin's child skill conflicts with a skill already in the target; the batch fails.
    name: "plugin-child-conflict",
    status: 409,
    target: (ids) => ids.spaces[2],
    seed: async ({ install, skill }, ids) => {
      await install({ name: "Child Clash Plugin" });
      await skill({
        id: ids.childSkill,
        name: "Child Clash",
        source: "plugin",
        installId: ids.install,
      });
      await skill({ id: ids.skillB, name: "child clash", spaceId: ids.spaces[2] });
    },
    input: items(["install", (ids) => ids.install]),
  },
  {
    // A server's secret moves to the account scope once it reaches a second space.
    name: "server-secret-moves",
    target: (ids) => ids.spaces[3],
    seed: async ({ server, secret }, ids) => {
      await secret();
      await server({ slug: "secret-server", secretId: ids.secret });
    },
    input: items(["mcpServer", (ids) => ids.server]),
  },
  {
    // An account-scoped install secret stays account-scoped.
    name: "install-account-secret",
    target: (ids) => ids.spaces[3],
    seed: async ({ install, secret }, ids) => {
      await secret({ spaceId: null });
      await install({ name: "Account Secret Plugin", secretId: ids.secret });
    },
    input: items(["install", (ids) => ids.install]),
  },
  {
    // The contract accepts exactly 500 entries; duplicates collapse.
    name: "five-hundred-duplicates",
    target: (ids) => ids.spaces[3],
    seed: async ({ skill }) => {
      await skill({ name: "Five Hundred" });
    },
    input: (ids) => Array.from({ length: 500 }, () => ({ kind: "skill", id: ids.skill })),
  },
];

test("availability.chooseForSpace matches Node byte for byte and row for row", {
  skip,
  timeout: 300_000,
}, async (t) => {
  const { createDb } = await import("@rakazo/db");
  const { prisma, pool } = createDb(databaseUrl, {
    poolMax: 4,
    applicationName: "availability-choose-parity",
    encryptContent: false,
  });
  const stub = await startStub();
  const rust = await startRust({ internal: stub.url, database: databaseUrl });
  const runNode = await nodeHandler();
  let outageRust;
  let authOutageRust;

  const stamp = `availability-choose-parity-${process.pid}-${Date.now().toString(36)}`;
  const created = [];

  t.after(async () => {
    try {
      if (created.length) {
        for (const ids of created) await destroyFixture(prisma, ids);
      }
    } finally {
      if (outageRust) await outageRust.close();
      if (authOutageRust) await authOutageRust.close();
      await rust.close();
      await stub.close();
      await pool.end();
    }
  });

  for (const testCase of cases) {
    const ids = caseIds(stamp, testCase.name);
    const owner = { id: ids.owner.id, email: ids.owner.email };
    const actor = actorFor(owner, ids.spaces[0]);

    async function freshState() {
      const { runAsSystem } = await import("@rakazo/db");
      await createFixture(prisma, ids);
      created.push(ids);
      await runAsSystem("availability-choose parity case seed", () =>
        testCase.seed(seeds(prisma, ids), ids),
      );
      return snapshot(prisma, [ids.owner.id, ids.other.id]);
    }

    const spec = { input: { spaceId: testCase.target(ids), items: testCase.input(ids) } };
    const expectedStatus = testCase.status ?? 200;

    // Node's real `chooseForSpace` through its real oRPC handler.
    const nodeBefore = await freshState();
    const node = await runNode(prisma, actor, spec);
    const nodeAfter = await snapshot(prisma, [ids.owner.id, ids.other.id]);
    await destroyFixture(prisma, ids);
    created.pop();

    // The same fresh state for the Rust route.
    const rustBefore = await freshState();
    stub.set(actor);
    const rustReply = await request(rust.url, spec);
    const rustAfter = await snapshot(prisma, [ids.owner.id, ids.other.id]);
    await destroyFixture(prisma, ids);
    created.pop();

    assert.deepEqual(rustBefore, nodeBefore, `${testCase.name}: fixtures differ between runs`);
    assert.equal(node.status, expectedStatus, `${testCase.name}: Node status`);
    assert.equal(rustReply.status, node.status, `${testCase.name}: status`);
    assert.equal(rustReply.body, node.body, `${testCase.name}: body`);
    if (node.status !== 200) {
      assert.deepEqual(nodeAfter, nodeBefore, `${testCase.name}: Node changed rows on an error`);
      assert.deepEqual(rustAfter, rustBefore, `${testCase.name}: Rust changed rows on an error`);
    }
    assert.deepEqual(rustAfter, nodeAfter, `${testCase.name}: affected rows`);
    if (node.status === 200) {
      assert.equal(node.body, '{"json":{"ok":true}}', `${testCase.name}: success body`);
    }
  }

  // Node's exact validation envelopes, compared with the Rust route before any database work.
  const validationActor = actorFor(
    { id: `${stamp}-validation`, email: `${stamp}@rakazo.test` },
    "space",
  );
  const validationPrisma = {
    $transaction: async () => {
      throw new Error("validation must not reach the database");
    },
  };
  for (const [label, input] of [
    ["missing spaceId", { items: [] }],
    ["empty spaceId", { spaceId: "", items: [] }],
    ["missing items", { spaceId: "space" }],
    ["bad kind", { spaceId: "space", items: [{ kind: "nope", id: "id" }] }],
    ["empty id", { spaceId: "space", items: [{ kind: "skill", id: "" }] }],
    ["entry number", { spaceId: "space", items: [5] }],
    [
      "too many items",
      {
        spaceId: "space",
        items: Array.from({ length: 501 }, (_, index) => ({ kind: "skill", id: `id-${index}` })),
      },
    ],
    ["no envelope", { spaceId: "space", items: [] }],
  ]) {
    const spec = label === "no envelope" ? { body: JSON.stringify(input) } : { input };
    const node = await runNode(validationPrisma, validationActor, spec);
    stub.set(validationActor);
    const rustReply = await request(rust.url, spec);
    assert.equal(rustReply.status, node.status, `${label}: status`);
    assert.equal(rustReply.body, node.body, `${label}: body`);
  }

  // oRPC's content-type decoding, compared byte for byte with the Rust route. The actor has no
  // membership, so a decoded valid input reaches the handler and answers Node's 404.
  const contentTypeBody = Buffer.from(
    JSON.stringify({ json: { spaceId: "no-such-space", items: [] } }),
  );
  for (const [label, spec, expectedStatus] of [
    ["missing", { body: contentTypeBody }, 404],
    ["empty", { body: contentTypeBody, contentType: "" }, 404],
    ["mixed case", { body: contentTypeBody, contentType: "Application/JSON" }, 400],
    ["json patch", { body: contentTypeBody, contentType: "application/json-patch+json" }, 404],
    [
      "json charset",
      { body: contentTypeBody, contentType: "application/json; charset=utf-8" },
      404,
    ],
  ]) {
    const node = await runNode(prisma, validationActor, spec);
    assert.equal(node.status, expectedStatus, `content-type ${label}: Node status`);
    stub.set(validationActor);
    const rustReply = await request(rust.url, spec);
    assert.equal(rustReply.status, node.status, `content-type ${label}: status`);
    assert.equal(rustReply.body, node.body, `content-type ${label}: body`);
  }

  // Node's own handler outage, captured through the real Hono RPC route.
  const nodeOutage = await nodeOutageResponses(validationActor);
  assert.equal(nodeOutage.handler.status, 503);
  assert.equal(nodeOutage.handler.contentType, "application/json");
  assert.equal(nodeOutage.handler.cacheControl, "no-store");
  assert.equal(nodeOutage.handler.retryAfter, "5");
  assert.equal(
    nodeOutage.handler.body,
    '{"json":{"defined":false,"code":"SERVICE_UNAVAILABLE","status":503,"message":"Service Unavailable"}}',
  );

  stub.set(validationActor);
  outageRust = await startRust({
    internal: stub.url,
    database: "postgres://synthetic:synthetic@127.0.0.1:1/synthetic",
  });
  const rustOutage = await request(outageRust.url, {
    input: { spaceId: "space", items: [] },
  });
  assert.equal(rustOutage.status, nodeOutage.handler.status);
  assert.equal(rustOutage.headers["content-type"], nodeOutage.handler.contentType);
  assert.equal(rustOutage.headers["retry-after"], nodeOutage.handler.retryAfter);
  assert.equal(rustOutage.body, nodeOutage.handler.body);
  assert.equal(rustOutage.body.includes("postgres"), false);

  // Node's session lookup fails outside oRPC, so Hono answers plain text.
  assert.equal(nodeOutage.session.status, 503);
  assert.equal(nodeOutage.session.contentType, "text/plain; charset=UTF-8");
  assert.equal(nodeOutage.session.cacheControl, "no-store");
  assert.equal(nodeOutage.session.retryAfter, "5");
  assert.equal(nodeOutage.session.body, "Service Unavailable");
  authOutageRust = await startRust({ internal: "http://127.0.0.1:1", database: databaseUrl });
  const rustAuthOutage = await request(authOutageRust.url, {
    input: { spaceId: "space", items: [] },
  });
  assert.equal(rustAuthOutage.status, nodeOutage.session.status);
  assert.equal(rustAuthOutage.headers["content-type"], nodeOutage.session.contentType);
  assert.equal(rustAuthOutage.headers["retry-after"], nodeOutage.session.retryAfter);
  assert.equal(rustAuthOutage.body, nodeOutage.session.body);
});

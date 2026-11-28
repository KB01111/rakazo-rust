// Local parity between Node's `listOwnItems` and the Rust `POST /rpc/availability/items` route.
//
// Runs only with a disposable local PostgreSQL database whose migrations have run. It seeds two
// users, two spaces, all three item kinds, `allSpaces` and `availableIn` rows (including a
// duplicate home entry and an empty name), and rows for another user. It compares Node's real
// projection with the Rust service byte for byte, proves the tenant context sees less than the
// bypass, and captures Node's actual database-outage envelope for the same route.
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

const ROUTE = "/rpc/availability/items";
const ORIGIN = "https://app.example.test";
const TOKEN = "synthetic-auth-sidecar-token-0123456789";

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
  env.RAKAZO_API_DB_POOL_MAX = "1";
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

function request(baseUrl, { method = "POST", requestPath = ROUTE, headers = {}, body } = {}) {
  return new Promise((resolve, reject) => {
    const request = http.request(
      new URL(requestPath, baseUrl),
      { method, headers, agent: false },
      (response) => {
        const chunks = [];
        response.on("data", (chunk) => chunks.push(chunk));
        response.on("end", () =>
          resolve({
            status: response.statusCode,
            headers: response.headers,
            body: Buffer.concat(chunks),
          }),
        );
      },
    );
    request.on("error", reject);
    request.end(body);
  });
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
  const { listOwnItems } = await import("../src/spaces/name-claims.ts");
  installLogger(createLogger({ service: "availability-parity", level: "off", sinks: [] }));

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
    const osi = implement({ availability: { items: appContract.availability.items } }).$context();
    const router = osi.router({
      availability: {
        items: osi.availability.items.handler(({ context }) => handler(context.actor)),
      },
    });
    const app = new Hono();
    app.onError(handleHttpError);
    app.use(
      "*",
      requestLogging(createLogger({ service: "availability-parity", level: "off", sinks: [] })),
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
      body: "{}",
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
    handler: (contextActor) => listOwnItems(outagePrisma, contextActor),
  });
  const sessionApp = build({
    requestSession: async () => {
      throw outage();
    },
    handler: () => [],
  });
  return {
    handler: await call(handlerApp),
    session: await call(sessionApp),
  };
}

test("availability.items matches Node byte for byte", { skip, timeout: 90_000 }, async (t) => {
  const { listOwnItems } = await import("../src/spaces/name-claims.ts");
  const { createDb, asSystem, runAsSystem, runAsTenant } = await import("@rakazo/db");
  const { prisma, pool } = createDb(databaseUrl, {
    poolMax: 2,
    applicationName: "availability-parity",
    encryptContent: false,
  });
  const stub = await startStub();
  const rust = await startRust({ internal: stub.url, database: databaseUrl });
  let outageRust;
  let authOutageRust;

  const stamp = `availability-parity-${process.pid}-${Date.now().toString(36)}`;
  const now = new Date("2026-01-01T00:00:00Z");
  const created = [];
  const actor = (user, spaceId) => ({
    userId: user.id,
    spaceId,
    email: user.email,
    isDeploymentOwner: false,
  });

  async function user(tag) {
    const id = `${stamp}-${tag}-user`;
    const email = `${id}@rakazo.test`;
    const organizationId = `${stamp}-${tag}-org`;
    const spaces = [1, 2, 3].map((number) => `${stamp}-${tag}-space-${number}`);
    created.push({ id, organizationId, spaces });
    await prisma.user.create({
      data: {
        id,
        name: `Synthetic ${tag}`,
        email,
        emailVerified: true,
        createdAt: now,
        updatedAt: now,
      },
    });
    await prisma.organization.create({
      data: { id: organizationId, name: `Synthetic ${tag}`, slug: organizationId, createdAt: now },
    });
    await prisma.member.create({
      data: {
        id: `${stamp}-${tag}-member`,
        organizationId,
        userId: id,
        role: "owner",
        createdAt: now,
      },
    });
    for (const [index, spaceId] of spaces.entries()) {
      await prisma.space.create({
        data: {
          id: spaceId,
          organizationId,
          name: `Synthetic ${tag} ${index + 1}`,
          isDefault: index === 0,
          createdByUserId: id,
          createdAt: now,
        },
      });
      await prisma.spaceMember.create({
        data: {
          id: `${stamp}-${tag}-membership-${index}`,
          spaceId,
          organizationId,
          userId: id,
          role: "owner",
          createdAt: now,
        },
      });
    }
    return { id, email, organizationId, spaceId: spaces[0], spaces };
  }

  const owner = await user("owner");
  const other = await user("other");
  const empty = await user("empty");

  t.after(async () => {
    try {
      await asSystem(prisma, "availability parity cleanup").space.deleteMany({
        where: { organizationId: { in: created.map((entry) => entry.organizationId) } },
      });
      await prisma.user.deleteMany({ where: { id: { in: created.map((entry) => entry.id) } } });
      await prisma.organization.deleteMany({
        where: { id: { in: created.map((entry) => entry.organizationId) } },
      });
    } finally {
      if (outageRust) await outageRust.close();
      if (authOutageRust) await authOutageRust.close();
      await rust.close();
      await stub.close();
      await pool.end();
    }
  });

  await runAsSystem("availability parity seed", async () => {
    for (const [name, allSpaces, extraSpaces] of [
      ["alpha-skill", true, []],
      ['Zeta "quoted" 技能', false, [owner.spaces[1]]],
      ["", false, [owner.spaces[1]]],
      // Inserted out of space order, with the home space among them: Node keeps this order and
      // drops only the entry equal to the home space.
      ["many-spaces", false, [owner.spaces[2], owner.spaceId, owner.spaces[1]]],
      // Homed outside the active space, available nowhere else: invisible to a tenant read.
      ["hidden-from-tenant", false, []],
    ]) {
      const id = `${stamp}-skill-${name || "empty"}`;
      const spaceId = name === "hidden-from-tenant" ? owner.spaces[1] : owner.spaceId;
      await prisma.agentSkill.create({
        data: {
          id,
          spaceId,
          userId: owner.id,
          name,
          description: "Synthetic skill",
          content: "Synthetic content",
          source: "user",
          allSpaces,
          createdAt: now,
          updatedAt: now,
        },
      });
      for (const availableIn of extraSpaces) {
        await prisma.agentSkillSpace.create({
          data: { skillId: id, spaceId: availableIn, userId: owner.id },
        });
      }
    }
    await prisma.agentSkill.create({
      data: {
        id: `${stamp}-skill-builtin`,
        spaceId: owner.spaceId,
        userId: owner.id,
        name: "builtin-skill",
        description: "Synthetic builtin",
        content: "Synthetic content",
        source: "builtin",
        createdAt: now,
        updatedAt: now,
      },
    });

    for (const [name, kind, allSpaces, extraSpaces] of [
      ["beta-install", "plugin", false, [owner.spaces[1]]],
      ["A Install", "api", true, []],
      ["tool-install", "mcp", false, [owner.spaces[2], owner.spaces[1]]],
      ["graphql-install", "graphql", false, []],
    ]) {
      const id = `${stamp}-install-${name.replaceAll(" ", "-")}`;
      await prisma.capabilityInstall.create({
        data: {
          id,
          spaceId: owner.spaceId,
          userId: owner.id,
          kind,
          name,
          source: "synthetic",
          allSpaces,
          createdAt: now,
        },
      });
      for (const availableIn of extraSpaces) {
        await prisma.capabilityInstallSpace.create({
          data: { installId: id, spaceId: availableIn, userId: owner.id },
        });
      }
    }
    await prisma.capabilityInstall.create({
      data: {
        id: `${stamp}-install-skill-kind`,
        spaceId: owner.spaceId,
        userId: owner.id,
        kind: "skill",
        name: "skill-kind-install",
        source: "synthetic",
        createdAt: now,
      },
    });

    for (const [slug, name, allSpaces] of [
      ["mcp-alpha", "alpha-server", false],
      ["mcp-beta", "Beta Server", true],
    ]) {
      const id = `${stamp}-server-${slug}`;
      await prisma.mcpServer.create({
        data: {
          id,
          spaceId: owner.spaceId,
          userId: owner.id,
          slug,
          name,
          description: "",
          transport: "streamable_http",
          endpoint: "https://mcp.example.test/mcp",
          allSpaces,
          createdAt: now,
          updatedAt: now,
        },
      });
      if (!allSpaces) {
        await prisma.mcpServerSpace.create({
          data: { serverId: id, spaceId: owner.spaces[1], userId: owner.id },
        });
      }
    }

    // Another user's rows must never appear.
    await prisma.agentSkill.create({
      data: {
        id: `${stamp}-other-skill`,
        spaceId: other.spaceId,
        userId: other.id,
        name: "other-user-skill",
        description: "Synthetic skill",
        content: "Synthetic content",
        source: "user",
        createdAt: now,
        updatedAt: now,
      },
    });
    await prisma.capabilityInstall.create({
      data: {
        id: `${stamp}-other-install`,
        spaceId: other.spaceId,
        userId: other.id,
        kind: "plugin",
        name: "other-user-install",
        source: "synthetic",
        createdAt: now,
      },
    });
  });

  const ownerActor = actor(owner, owner.spaceId);
  const expectedItems = await listOwnItems(prisma, ownerActor);
  const expectedBody = JSON.stringify({ json: expectedItems });

  // The owner sees every own item, including the one homed in another space.
  const ids = new Set(expectedItems.map((item) => item.id));
  assert.ok(
    ids.has(`${stamp}-skill-hidden-from-tenant`),
    "the bypass lost a skill homed elsewhere",
  );
  assert.equal(
    expectedItems.some(
      (item) => item.name === "other-user-skill" || item.name === "other-user-install",
    ),
    false,
    "another user's items leaked into the owner's list",
  );
  assert.equal(
    expectedItems.some((item) => item.id.endsWith("skill-builtin")),
    false,
    "a builtin skill leaked into the account list",
  );
  assert.equal(
    expectedItems.some((item) => item.id.endsWith("skill-kind-install")),
    false,
    "an install of an unlisted kind leaked into the account list",
  );
  const kindOrder = { install: 0, mcpServer: 1, skill: 2 };
  const kinds = expectedItems.map((item) => item.kind);
  assert.deepEqual(
    [...kinds].sort((a, b) => kindOrder[a] - kindOrder[b]),
    kinds,
    "kind order is installs, MCP servers, then skills",
  );

  // A tenant-scoped read of the same rows sees only what the active space may use, while the
  // system read behind the route sees the owner's item homed elsewhere too.
  const tenantVisible = await runAsTenant({ spaceId: owner.spaceId, userId: owner.id }, () =>
    prisma.agentSkill.findMany({
      where: { userId: owner.id, source: "user" },
      select: { id: true },
    }),
  );
  const tenantIds = new Set(tenantVisible.map((row) => row.id));
  assert.ok(tenantIds.has(`${stamp}-skill-alpha-skill`));
  assert.equal(tenantIds.has(`${stamp}-skill-hidden-from-tenant`), false);

  stub.set(ownerActor);
  const got = await request(rust.url, {
    headers: { origin: ORIGIN, cookie: "session_token=synthetic" },
  });
  assert.equal(got.status, 200);
  assert.equal(got.headers["content-type"], "application/json");
  assert.equal(got.headers["cache-control"], "no-store");
  assert.equal(got.headers["access-control-allow-origin"], ORIGIN);
  assert.equal(got.body.toString("utf8"), expectedBody);

  const emptyActor = actor(empty, empty.spaceId);
  const emptyItems = await listOwnItems(prisma, emptyActor);
  assert.deepEqual(emptyItems, []);
  stub.set(emptyActor);
  const gotEmpty = await request(rust.url, {
    headers: { origin: ORIGIN, cookie: "session_token=synthetic" },
  });
  assert.equal(gotEmpty.status, 200);
  assert.equal(gotEmpty.body.toString("utf8"), '{"json":[]}');

  // Node's own handler outage, captured through the real Hono RPC route.
  const nodeOutage = await nodeOutageResponses(ownerActor);
  assert.equal(nodeOutage.handler.status, 503);
  assert.equal(nodeOutage.handler.contentType, "application/json");
  assert.equal(nodeOutage.handler.cacheControl, "no-store");
  assert.equal(nodeOutage.handler.retryAfter, "5");
  assert.equal(
    nodeOutage.handler.body,
    '{"json":{"defined":false,"code":"SERVICE_UNAVAILABLE","status":503,"message":"Service Unavailable"}}',
  );

  stub.set(ownerActor);
  outageRust = await startRust({
    internal: stub.url,
    database: "postgres://synthetic:synthetic@127.0.0.1:1/synthetic",
  });
  const rustOutage = await request(outageRust.url, {
    headers: { origin: ORIGIN, cookie: "session_token=synthetic" },
  });
  assert.equal(rustOutage.status, nodeOutage.handler.status);
  assert.equal(rustOutage.headers["content-type"], nodeOutage.handler.contentType);
  assert.equal(rustOutage.headers["retry-after"], nodeOutage.handler.retryAfter);
  assert.equal(rustOutage.body.toString("utf8"), nodeOutage.handler.body);
  assert.equal(rustOutage.body.toString("utf8").includes("postgres"), false);

  // Node's session lookup fails outside oRPC, so Hono answers plain text.
  assert.equal(nodeOutage.session.status, 503);
  assert.equal(nodeOutage.session.contentType, "text/plain; charset=UTF-8");
  assert.equal(nodeOutage.session.cacheControl, "no-store");
  assert.equal(nodeOutage.session.retryAfter, "5");
  assert.equal(nodeOutage.session.body, "Service Unavailable");
  authOutageRust = await startRust({
    internal: "http://127.0.0.1:1",
    database: databaseUrl,
  });
  const rustAuthOutage = await request(authOutageRust.url, {
    headers: { origin: ORIGIN, cookie: "session_token=synthetic" },
  });
  assert.equal(rustAuthOutage.status, nodeOutage.session.status);
  assert.equal(rustAuthOutage.headers["content-type"], nodeOutage.session.contentType);
  assert.equal(rustAuthOutage.headers["retry-after"], nodeOutage.session.retryAfter);
  assert.equal(rustAuthOutage.body.toString("utf8"), nodeOutage.session.body);

  const unknown = await request(rust.url, {
    method: "GET",
    headers: { origin: ORIGIN, cookie: "session_token=synthetic" },
  });
  assert.equal(unknown.status, 404);
});

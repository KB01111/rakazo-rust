// Local parity between Node's bot-section repositories and the Rust `POST /rpc/botSections/*`
// routes.
//
// Runs only with a disposable local PostgreSQL database whose migrations have run and whose
// runtime login matches the stored row-level-security bypass key. For every case it builds two
// identical fresh fixtures: it runs Node's real oRPC handler and repository on one, records the
// returned bytes and every affected row, removes the fixture, rebuilds it, runs the Rust binary,
// and compares both the HTTP result and all rows. Generated ids and runtime timestamps are the only
// normalized values; every seeded id, name, position, and timestamp is compared exactly.
//
// It also compares Node's validation, NOT_FOUND, and CONFLICT envelopes, both outage paths, and
// proves that a create or rename waits on Node's Space advisory lock while a remove and a move
// wait on the section row lock.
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

const LIST_ROUTE = "/rpc/botSections/list";
const CREATE_ROUTE = "/rpc/botSections/create";
const UPDATE_ROUTE = "/rpc/botSections/update";
const REMOVE_ROUTE = "/rpc/botSections/remove";
const ORIGIN = "https://app.example.test";
const TOKEN = "synthetic-auth-sidecar-token-0123456789";
const FIXTURE_TIME = "2026-01-01T00:00:00.000Z";
const FIXTURE_MS = Date.parse(FIXTURE_TIME);
const ISO_MILLISECONDS = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z$/;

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
    "build the Rust service first: cargo build --manifest-path rust/api/Cargo.toml --release",
  );
  const env = { ...process.env };
  for (const name of [
    "RAKAZO_API_LISTEN",
    "RAKAZO_API_DB_POOL_MAX",
    "RAKAZO_AUTH_SIDECAR_TOKEN",
    "RAKAZO_NOTIFICATIONS_TOKEN",
    "WEB_ORIGIN",
    "MAX_UPLOAD_SIZE_MB",
  ]) {
    delete env[name];
  }
  env.RAKAZO_API_LISTEN = "127.0.0.1:0";
  env.RAKAZO_API_INTERNAL_URL = internal;
  env.RAKAZO_AUTH_SIDECAR_TOKEN = TOKEN;
  env.RAKAZO_NOTIFICATIONS_TOKEN = "synthetic-notifications-token-0123456789";
  env.WEB_ORIGIN = ORIGIN;
  env.MAX_UPLOAD_SIZE_MB = "10";
  env.RAKAZO_API_DB_POOL_MAX = "4";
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

function requestPayload(spec) {
  return spec.body === undefined ? JSON.stringify({ json: spec.input }) : spec.body;
}

function requestContentType(spec) {
  if (spec.body !== undefined) return spec.contentType;
  return spec.contentType ?? "application/json";
}

function request(baseUrl, route, spec) {
  return new Promise((resolve, reject) => {
    const payload = requestPayload(spec);
    const contentType = requestContentType(spec);
    const outgoing = http.request(
      new URL(route, baseUrl),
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
    outgoing.on("error", reject);
    outgoing.end(payload);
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

/** Node's real oRPC handler for the four procedures, wrapping the repositories in a tenant. */
async function nodeHandler() {
  const { implement, onError } = await import("@orpc/server");
  const { RPCHandler } = await import("@orpc/server/fetch");
  const { appContract } = await import("@rakazo/contracts");
  const { createLogger, installLogger } = await import("@rakazo/logging");
  const { runAsTenant, createRepos } = await import("@rakazo/db");
  const { handleRpcError } = await import("../src/rpc-errors.ts");
  installLogger(createLogger({ service: "bot-sections-parity", level: "off", sinks: [] }));

  const osi = implement({ botSections: appContract.botSections }).$context();
  return async function run(prisma, actor, route, spec) {
    const repos = createRepos(prisma);
    const router = osi.router({
      botSections: {
        list: osi.botSections.list.handler(({ context }) =>
          createRepos(prisma).listBotSections(context.actor),
        ),
        create: osi.botSections.create.handler(({ context, input: body }) =>
          repos.createBotSection(context.actor, body),
        ),
        update: osi.botSections.update.handler(({ context, input: body }) =>
          repos.updateBotSection(context.actor, body),
        ),
        remove: osi.botSections.remove.handler(({ context, input: body }) =>
          repos.deleteBotSection(context.actor, body),
        ),
      },
    });
    const rpc = new RPCHandler(router, {
      clientInterceptors: [onError((error, { path }) => handleRpcError(error, path))],
    });
    const contentType = requestContentType(spec);
    const { response } = await runAsTenant(actor, () =>
      rpc.handle(
        new Request(`http://127.0.0.1${route}`, {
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

/** Node's real Hono app for the handler and session outage paths. */
async function nodeOutageResponses(actor) {
  const { Hono } = await import("hono");
  const { cors } = await import("hono/cors");
  const { implement } = await import("@orpc/server");
  const { appContract } = await import("@rakazo/contracts");
  const { createLogger, installLogger } = await import("@rakazo/logging");
  const { requestLogging } = await import("@rakazo/logging/hono");
  const { mountRpcRoute } = await import("../src/http/rpc-route.ts");
  const { handleHttpError } = await import("../src/rpc-errors.ts");
  const { createRepos } = await import("@rakazo/db");
  installLogger(createLogger({ service: "bot-sections-parity", level: "off", sinks: [] }));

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
    const osi = implement({ botSections: appContract.botSections }).$context();
    const router = osi.router({
      botSections: {
        list: osi.botSections.list.handler(({ context }) =>
          createRepos(outagePrisma).listBotSections(context.actor),
        ),
        create: osi.botSections.create.handler(({ context, input }) =>
          handler(context.actor, input),
        ),
        update: osi.botSections.update.handler(({ context, input }) =>
          handler(context.actor, input),
        ),
        remove: osi.botSections.remove.handler(({ context, input }) =>
          handler(context.actor, input),
        ),
      },
    });
    const app = new Hono();
    app.onError(handleHttpError);
    app.use(
      "*",
      requestLogging(createLogger({ service: "bot-sections-parity", level: "off", sinks: [] })),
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
    const response = await app.request(`http://127.0.0.1${CREATE_ROUTE}`, {
      method: "POST",
      headers: { "content-type": "application/json", origin: ORIGIN },
      body: JSON.stringify({ json: { botId: "bot", name: "Outage" } }),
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
    handler: (contextActor, input) =>
      createRepos(outagePrisma).createBotSection(contextActor, input),
  });
  const sessionApp = build({
    requestSession: async () => {
      throw outage();
    },
    handler: () => ({ id: "id" }),
  });
  return {
    handler: await call(handlerApp),
    session: await call(sessionApp),
  };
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
    spaceA: `${prefix}-space-a`,
    spaceB: `${prefix}-space-b`,
    otherSpace: `${prefix}-other-space`,
    botFree: `${prefix}-bot-free`,
    botFiled: `${prefix}-bot-filed`,
    botArchived: `${prefix}-bot-archived`,
    groupFree: `${prefix}-group-free`,
    groupFiled: `${prefix}-group-filed`,
    groupArchived: `${prefix}-group-archived`,
    strangerBot: `${prefix}-stranger-bot`,
    sectionAlpha: `${prefix}-section-alpha`,
    sectionBeta: `${prefix}-section-beta`,
    sectionGamma: `${prefix}-section-gamma`,
    strangerSection: `${prefix}-stranger-section`,
  };
}

async function createFixture(prisma, ids) {
  const { runAsSystem } = await import("@rakazo/db");
  await runAsSystem("bot-sections parity seed", async () => {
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
    for (const [index, spaceId] of [ids.spaceA, ids.spaceB].entries()) {
      await prisma.space.create({
        data: {
          id: spaceId,
          organizationId: ids.owner.organizationId,
          name: spaceId,
          isDefault: index === 0,
          createdByUserId: ids.owner.id,
          createdAt: now,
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

    // Positions and creation times make the list order observable: position first, then createdAt.
    for (const [id, name, position, offset] of [
      [ids.sectionAlpha, "Alpha", 0, 0],
      [ids.sectionBeta, "Beta", 2, 500],
      [ids.sectionGamma, "Gamma", 2, 250],
      [ids.strangerSection, "Far", 0, 0],
    ]) {
      await prisma.botSection.create({
        data: {
          id,
          spaceId: id === ids.strangerSection ? ids.otherSpace : ids.spaceA,
          userId: id === ids.strangerSection ? ids.other.id : ids.owner.id,
          name,
          position,
          createdAt: new Date(FIXTURE_MS + offset),
          updatedAt: new Date(FIXTURE_MS + offset),
        },
      });
    }
    for (const [id, sectionId, archivedAt] of [
      [ids.botFree, null, null],
      [ids.botFiled, ids.sectionAlpha, null],
      [ids.botArchived, null, new Date(FIXTURE_MS + 1000)],
    ]) {
      await prisma.bot.create({
        data: {
          id,
          spaceId: ids.spaceA,
          userId: ids.owner.id,
          name: id,
          color: "#000000",
          sectionId,
          archivedAt,
          createdAt: now,
          updatedAt: now,
        },
      });
    }
    for (const [id, sectionId, archivedAt] of [
      [ids.groupFree, null, null],
      [ids.groupFiled, ids.sectionBeta, null],
      [ids.groupArchived, null, new Date(FIXTURE_MS + 1000)],
    ]) {
      await prisma.chatGroup.create({
        data: {
          id,
          spaceId: ids.spaceA,
          userId: ids.owner.id,
          name: id,
          sectionId,
          archivedAt,
          createdAt: now,
          updatedAt: now,
        },
      });
    }
    await prisma.bot.create({
      data: {
        id: ids.strangerBot,
        spaceId: ids.otherSpace,
        userId: ids.other.id,
        name: ids.strangerBot,
        color: "#000000",
        sectionId: ids.strangerSection,
        createdAt: now,
        updatedAt: now,
      },
    });
  });
}

async function destroyFixture(prisma, ids) {
  const { runAsSystem } = await import("@rakazo/db");
  await runAsSystem("bot-sections parity cleanup", async () => {
    await prisma.organization.deleteMany({
      where: { id: { in: [ids.owner.organizationId, ids.other.organizationId] } },
    });
    await prisma.user.deleteMany({ where: { id: { in: [ids.owner.id, ids.other.id] } } });
  });
}

/** A seeded timestamp stays exact; a runtime one becomes a label because the runs differ. */
function timestampLabel(value) {
  const iso = value.toISOString();
  const time = Date.parse(iso);
  if (time >= FIXTURE_MS && time < FIXTURE_MS + 60_000) return iso;
  return ISO_MILLISECONDS.test(iso) ? "runtime" : iso;
}

async function snapshot(prisma, ids) {
  const { runAsSystem } = await import("@rakazo/db");
  return runAsSystem("bot-sections parity snapshot", async () => {
    const seededSections = new Set([
      ids.sectionAlpha,
      ids.sectionBeta,
      ids.sectionGamma,
      ids.strangerSection,
      `${ids.spaceA}-shared-section`,
    ]);
    const sectionId = (value) =>
      value === null || seededSections.has(value) ? value : "<generated>";
    const [sections, bots, groups] = await Promise.all([
      prisma.botSection.findMany({
        where: { spaceId: { in: [ids.spaceA, ids.spaceB, ids.otherSpace] } },
        select: {
          id: true,
          spaceId: true,
          userId: true,
          name: true,
          position: true,
          createdAt: true,
          updatedAt: true,
        },
        orderBy: { id: "asc" },
      }),
      prisma.bot.findMany({
        where: { spaceId: { in: [ids.spaceA, ids.spaceB, ids.otherSpace] } },
        select: { id: true, spaceId: true, sectionId: true, archivedAt: true, updatedAt: true },
        orderBy: { id: "asc" },
      }),
      prisma.chatGroup.findMany({
        where: { spaceId: { in: [ids.spaceA, ids.spaceB, ids.otherSpace] } },
        select: { id: true, spaceId: true, sectionId: true, archivedAt: true, updatedAt: true },
        orderBy: { id: "asc" },
      }),
    ]);
    return {
      sections: sections.map(({ createdAt, updatedAt, id, ...row }) => ({
        ...row,
        id: sectionId(id),
        createdAt: timestampLabel(createdAt),
        updatedAt: timestampLabel(updatedAt),
      })),
      bots: bots.map(({ archivedAt, updatedAt, sectionId: section, ...row }) => ({
        ...row,
        sectionId: sectionId(section),
        archivedAt: archivedAt ? archivedAt.toISOString() : null,
        updatedAt: timestampLabel(updatedAt),
      })),
      groups: groups.map(({ archivedAt, updatedAt, sectionId: section, ...row }) => ({
        ...row,
        sectionId: sectionId(section),
        archivedAt: archivedAt ? archivedAt.toISOString() : null,
        updatedAt: timestampLabel(updatedAt),
      })),
    };
  });
}

/** Ids the fixture knows, so a generated id can be told apart from a seeded one. */
function isSeededSection(ids, id) {
  return [
    ids.sectionAlpha,
    ids.sectionBeta,
    ids.sectionGamma,
    ids.strangerSection,
    `${ids.spaceA}-shared-section`,
  ].includes(id);
}

/** Replaces exactly one occurrence, so a key keeps its position and every other byte stays. */
function replaceOnce(text, needle, replacement, label) {
  const index = text.indexOf(needle);
  assert.ok(index >= 0, `${label}: ${needle} was not in the body`);
  return text.slice(0, index) + replacement + text.slice(index + needle.length);
}

/**
 * The raw reply with only generated ids and runtime timestamps replaced. Field order, escaping,
 * number formatting, and every other byte are compared exactly as each side wrote them.
 */
function comparableBody(body, ids, options = {}) {
  if (!options.generated && !options.updated) return body;
  const value = JSON.parse(body).json;
  let text = body;
  if (options.generated && !isSeededSection(ids, value.id)) {
    text = replaceOnce(
      text,
      `"id":${JSON.stringify(value.id)}`,
      '"id":"<generated>"',
      "generated id",
    );
    text = replaceOnce(
      text,
      `"createdAt":${JSON.stringify(value.createdAt)}`,
      '"createdAt":"<timestamp>"',
      "createdAt",
    );
    text = replaceOnce(
      text,
      `"updatedAt":${JSON.stringify(value.updatedAt)}`,
      '"updatedAt":"<timestamp>"',
      "updatedAt",
    );
  } else if (options.updated) {
    text = replaceOnce(
      text,
      `"updatedAt":${JSON.stringify(value.updatedAt)}`,
      '"updatedAt":"<timestamp>"',
      "updatedAt",
    );
  }
  return text;
}

/** Asserts a runtime timestamp is Prisma/JS ISO milliseconds and not a seeded value. */
function assertRuntimeTimestamps(value, label) {
  for (const field of ["createdAt", "updatedAt"]) {
    assert.match(value[field], ISO_MILLISECONDS, `${label}: ${field}`);
    assert.notEqual(value[field], FIXTURE_TIME, `${label}: ${field} was not written`);
  }
}

const sleep = (milliseconds) => new Promise((resolve) => setTimeout(resolve, milliseconds));

/**
 * Waits until a backend running a query matching `like` is blocked by one of `blockers`, and
 * returns its pid. This replaces a fixed sleep: the test proceeds the moment the database reports
 * the wait, and fails if the wait never happens.
 */
async function waitForBlockedQuery(observer, like, blockers) {
  const deadline = Date.now() + 10_000;
  let last = [];
  while (Date.now() < deadline) {
    const { rows } = await observer.query(
      `SELECT pid, state, wait_event_type, wait_event, query, pg_blocking_pids(pid) AS blockers
       FROM pg_stat_activity
       WHERE datname = current_database() AND pid <> pg_backend_pid() AND query LIKE $1`,
      [like],
    );
    last = rows;
    const match = rows.find((row) => row.blockers.some((pid) => blockers.includes(pid)));
    if (match) return match.pid;
    await sleep(25);
  }
  const dump = await observer.query(
    `SELECT pid, state, wait_event_type, wait_event, left(query, 80) AS query,
            pg_blocking_pids(pid) AS blockers
     FROM pg_stat_activity
     WHERE datname = current_database() AND pid <> pg_backend_pid()`,
  );
  throw new Error(
    `timed out waiting for a blocked query like ${like}; matches: ${JSON.stringify(last)}; all: ${JSON.stringify(dump.rows)}`,
  );
}

/** Waits until `pid` is blocked by `blockerPid`. */
async function waitForBlocker(observer, pid, blockerPid) {
  const deadline = Date.now() + 10_000;
  while (Date.now() < deadline) {
    const { rows } = await observer.query("SELECT pg_blocking_pids($1) AS blockers", [pid]);
    if ((rows[0]?.blockers ?? []).includes(blockerPid)) return;
    await sleep(25);
  }
  throw new Error(`timed out waiting for backend ${pid} to be blocked by ${blockerPid}`);
}

const CASES = [
  {
    name: "list-ordered",
    route: LIST_ROUTE,
    input: undefined,
    expected: (ids) => [ids.sectionAlpha, ids.sectionGamma, ids.sectionBeta],
  },
  {
    name: "create-bot-new",
    route: CREATE_ROUTE,
    input: (ids) => ({ botId: ids.botFree, name: "  New Bot Section  " }),
    generated: true,
    expectedName: "New Bot Section",
    expectedPosition: 3,
    expectedBotSection: (ids, id) => [ids.botFree, id],
  },
  {
    name: "create-group-new",
    route: CREATE_ROUTE,
    input: (ids) => ({ groupId: ids.groupFree, name: "Group Section" }),
    generated: true,
    expectedName: "Group Section",
    expectedPosition: 3,
    expectedGroupSection: (ids, id) => [ids.groupFree, id],
  },
  {
    name: "create-existing-other-member",
    route: CREATE_ROUTE,
    seed: async (prisma, ids) => {
      await prisma.botSection.create({
        data: {
          id: `${ids.spaceA}-shared-section`,
          spaceId: ids.spaceA,
          userId: ids.other.id,
          name: "Shared",
          position: 5,
          createdAt: new Date(FIXTURE_MS + 2000),
          updatedAt: new Date(FIXTURE_MS + 2000),
        },
      });
    },
    input: (ids) => ({ botId: ids.botFree, name: "Shared" }),
    generated: false,
    expectedName: "Shared",
    expectedPosition: 5,
    expectedBotSection: (ids) => [ids.botFree, `${ids.spaceA}-shared-section`],
  },
  {
    name: "create-existing-same-name",
    route: CREATE_ROUTE,
    input: (ids) => ({ botId: ids.botFree, name: "Beta" }),
    generated: false,
    expectedName: "Beta",
    expectedPosition: 2,
    expectedBotSection: (ids) => [ids.botFree, ids.sectionBeta],
  },
  {
    name: "create-archived-bot",
    route: CREATE_ROUTE,
    input: (ids) => ({ botId: ids.botArchived, name: "Archived" }),
  },
  {
    name: "create-archived-group",
    route: CREATE_ROUTE,
    input: (ids) => ({ groupId: ids.groupArchived, name: "Archived" }),
  },
  {
    name: "create-stranger-bot",
    route: CREATE_ROUTE,
    input: (ids) => ({ botId: ids.strangerBot, name: "Stranger" }),
  },
  {
    name: "create-stranger-group",
    route: CREATE_ROUTE,
    input: (ids) => ({ groupId: ids.groupFiled, name: "Stranger" }),
    actorSpace: (ids) => ids.otherSpace,
  },
  {
    name: "create-deleting-space",
    route: CREATE_ROUTE,
    seed: async (prisma, ids) => {
      await prisma.space.update({
        where: { id: ids.spaceA },
        data: { deletingAt: new Date(FIXTURE_MS + 1000) },
      });
    },
    input: (ids) => ({ botId: ids.botFree, name: "Deleting" }),
  },
  {
    name: "create-no-membership",
    route: CREATE_ROUTE,
    actorSpace: (ids) => ids.otherSpace,
    input: (ids) => ({ botId: ids.strangerBot, name: "No Membership" }),
  },
  {
    name: "update-rename",
    route: UPDATE_ROUTE,
    input: (ids) => ({ sectionId: ids.sectionGamma, name: "Renamed" }),
    updated: true,
    expectedName: "Renamed",
  },
  {
    name: "update-same",
    route: UPDATE_ROUTE,
    input: (ids) => ({ sectionId: ids.sectionBeta, name: "Beta" }),
    expectedName: "Beta",
  },
  {
    // Zod strips the unknown key; its repaired value is not the name, so this is still the
    // same-name no-op and must not take the lock or bump updatedAt.
    name: "update-unknown-key-repaired",
    route: UPDATE_ROUTE,
    input: (ids) => ({ sectionId: ids.sectionBeta, name: "Beta", extra: "\uD800" }),
    expectedName: "Beta",
  },
  {
    // Duplicate keys keep their last occurrence, as JSON.parse and serde_json do. The first name
    // is repaired but the last is a normal U+FFFD, so this is the same-name no-op.
    name: "update-duplicate-name-last-normal",
    route: UPDATE_ROUTE,
    seed: async (prisma, ids) => {
      await prisma.botSection.update({
        where: { id: ids.sectionGamma },
        data: { name: "\uFFFD", updatedAt: new Date(FIXTURE_MS) },
      });
    },
    body: (ids) =>
      `{"json":{"sectionId":${JSON.stringify(ids.sectionGamma)},"name":"\\ud800","name":"\\uFFFD"}}`,
    expectedName: "\uFFFD",
  },
  {
    // A duplicate outer `json` key follows its last object, whose name is a normal U+FFFD.
    name: "update-duplicate-outer-last-normal",
    route: UPDATE_ROUTE,
    seed: async (prisma, ids) => {
      await prisma.botSection.update({
        where: { id: ids.sectionGamma },
        data: { name: "\uFFFD", updatedAt: new Date(FIXTURE_MS) },
      });
    },
    body: (ids) =>
      `{"json":{"sectionId":${JSON.stringify(ids.sectionGamma)},"name":"\\ud800"},` +
      `"json":{"sectionId":${JSON.stringify(ids.sectionGamma)},"name":"\\uFFFD"}}`,
    expectedName: "\uFFFD",
  },
  {
    // The last duplicate name is repaired, so it takes the lock and replaces the stored U+FFFD.
    name: "update-duplicate-name-last-repaired",
    route: UPDATE_ROUTE,
    seed: async (prisma, ids) => {
      await prisma.botSection.update({
        where: { id: ids.sectionGamma },
        data: { name: "\uFFFD", updatedAt: new Date(FIXTURE_MS) },
      });
    },
    body: (ids) =>
      `{"json":{"sectionId":${JSON.stringify(ids.sectionGamma)},"name":"\\uFFFD","name":"\\ud800"}}`,
    updated: true,
    expectedName: "\uFFFD",
  },
  {
    // A deep but valid unknown sibling before the name must not hide the repaired name. Node
    // parses 65 levels, so the raw name takes the lock and bumps updatedAt instead of no-oping.
    name: "update-deep-sibling-repaired",
    route: UPDATE_ROUTE,
    seed: async (prisma, ids) => {
      await prisma.botSection.update({
        where: { id: ids.sectionGamma },
        data: { name: "\uFFFD", updatedAt: new Date(FIXTURE_MS) },
      });
    },
    body: (ids) =>
      `{"json":{"deep":${"[".repeat(65)}${"]".repeat(65)},"sectionId":${JSON.stringify(ids.sectionGamma)},"name":"\\ud800"}}`,
    updated: true,
    expectedName: "\uFFFD",
  },
  {
    name: "update-conflict",
    route: UPDATE_ROUTE,
    input: (ids) => ({ sectionId: ids.sectionGamma, name: "Beta" }),
  },
  {
    name: "update-case-variant",
    route: UPDATE_ROUTE,
    input: (ids) => ({ sectionId: ids.sectionGamma, name: "beta" }),
    updated: true,
    expectedName: "beta",
  },
  {
    name: "update-trimmed-conflict",
    route: UPDATE_ROUTE,
    input: (ids) => ({ sectionId: ids.sectionGamma, name: "  Beta  " }),
  },
  {
    name: "update-stranger-section",
    route: UPDATE_ROUTE,
    input: (ids) => ({ sectionId: ids.strangerSection, name: "Taken" }),
  },
  {
    name: "update-missing",
    route: UPDATE_ROUTE,
    input: () => ({ sectionId: "missing-section", name: "Missing" }),
  },
  {
    name: "update-directional-controls",
    route: UPDATE_ROUTE,
    input: (ids) => ({ sectionId: ids.sectionGamma, name: "a\u202Eb" }),
    updated: true,
    expectedName: "ab",
  },
  {
    name: "update-astral-name",
    route: UPDATE_ROUTE,
    input: (ids) => ({ sectionId: ids.sectionGamma, name: "😀".repeat(60) }),
    updated: true,
    expectedName: "😀".repeat(60),
  },
  {
    // Node keeps a lone surrogate through validation, then its database encoding stored and
    // looked up U+FFFD. The Rust decoder repairs the escape the same way.
    name: "create-lone-surrogate",
    route: CREATE_ROUTE,
    input: (ids) => ({ botId: ids.botFree, name: "\uD800" }),
    generated: true,
    expectedName: "\uFFFD",
    expectedPosition: 3,
  },
  {
    name: "update-lone-surrogate",
    route: UPDATE_ROUTE,
    input: (ids) => ({ sectionId: ids.sectionGamma, name: "x\uDC00" }),
    updated: true,
    expectedName: "x\uFFFD",
  },
  {
    // Node's no-op comparison uses the raw surrogate, so a stored U+FFFD never matches it. The
    // conflict lookup encodes the raw name as U+FFFD and finds the other section.
    name: "update-lone-surrogate-conflict",
    route: UPDATE_ROUTE,
    seed: async (prisma, ids) => {
      await prisma.botSection.update({
        where: { id: ids.sectionBeta },
        data: { userId: ids.other.id, name: "\uFFFD" },
      });
      await prisma.botSection.update({
        where: { id: ids.sectionGamma },
        data: { name: "\uFFFD", updatedAt: new Date(FIXTURE_MS) },
      });
    },
    input: (ids) => ({ sectionId: ids.sectionGamma, name: "\uD800" }),
  },
  {
    // With no other U+FFFD section, the same raw input takes the lock and updates, bumping
    // updatedAt; it is not the stored-name no-op.
    name: "update-lone-surrogate-replaces",
    route: UPDATE_ROUTE,
    seed: async (prisma, ids) => {
      await prisma.botSection.update({
        where: { id: ids.sectionGamma },
        data: { name: "\uFFFD", updatedAt: new Date(FIXTURE_MS) },
      });
    },
    input: (ids) => ({ sectionId: ids.sectionGamma, name: "\uD800" }),
    updated: true,
    expectedName: "\uFFFD",
  },
  {
    name: "remove-filed",
    route: REMOVE_ROUTE,
    seed: async (prisma, ids) => {
      await prisma.chatGroup.update({
        where: { id: ids.groupFiled },
        data: { sectionId: ids.sectionAlpha },
      });
    },
    input: (ids) => ({ sectionId: ids.sectionAlpha }),
    expectedReleased: [1, 1],
  },
  {
    name: "remove-empty",
    route: REMOVE_ROUTE,
    input: (ids) => ({ sectionId: ids.sectionGamma }),
    expectedReleased: [0, 0],
  },
  {
    name: "remove-stranger-section",
    route: REMOVE_ROUTE,
    input: (ids) => ({ sectionId: ids.strangerSection }),
  },
  {
    name: "remove-missing",
    route: REMOVE_ROUTE,
    input: () => ({ sectionId: "missing-section" }),
  },
  {
    name: "create-astral-60",
    route: CREATE_ROUTE,
    input: (ids) => ({ botId: ids.botFree, name: "😀".repeat(60) }),
    generated: true,
    expectedName: "😀".repeat(60),
    expectedPosition: 3,
  },
  {
    name: "create-astral-61",
    route: CREATE_ROUTE,
    input: (ids) => ({ botId: ids.botFree, name: "😀".repeat(61) }),
  },
  {
    name: "create-bom-trim",
    route: CREATE_ROUTE,
    input: (ids) => ({ botId: ids.botFree, name: "\uFEFF  Trimmed  \uFEFF" }),
    generated: true,
    expectedName: "Trimmed",
    expectedPosition: 3,
  },
  {
    name: "create-nel-kept",
    route: CREATE_ROUTE,
    input: (ids) => ({ botId: ids.botFree, name: "\u0085Kept\u0085" }),
    generated: true,
    expectedName: "\u0085Kept\u0085",
    expectedPosition: 3,
  },
  {
    name: "create-60-ascii",
    route: CREATE_ROUTE,
    input: (ids) => ({ botId: ids.botFree, name: "a".repeat(60) }),
    generated: true,
    expectedName: "a".repeat(60),
    expectedPosition: 3,
  },
  {
    name: "create-61-ascii",
    route: CREATE_ROUTE,
    input: (ids) => ({ botId: ids.botFree, name: "a".repeat(61) }),
  },
  {
    name: "create-both-targets",
    route: CREATE_ROUTE,
    input: (ids) => ({ botId: ids.botFree, groupId: ids.groupFree, name: "Both" }),
  },
  {
    name: "create-no-target",
    route: CREATE_ROUTE,
    input: () => ({ name: "None" }),
  },
  {
    name: "create-unknown-key",
    route: CREATE_ROUTE,
    input: (ids) => ({ botId: ids.botFree, name: "Unknown Key", extra: 1 }),
    generated: true,
    expectedName: "Unknown Key",
    expectedPosition: 3,
  },
  {
    name: "create-empty-bot-id",
    route: CREATE_ROUTE,
    input: () => ({ botId: "", name: "Empty" }),
  },
  {
    name: "create-number-bot-id",
    route: CREATE_ROUTE,
    input: () => ({ botId: 5, name: "Number" }),
  },
  {
    name: "create-missing-name",
    route: CREATE_ROUTE,
    input: (ids) => ({ botId: ids.botFree }),
  },
  {
    name: "update-empty-section",
    route: UPDATE_ROUTE,
    input: () => ({ sectionId: "", name: "Empty" }),
  },
  {
    name: "update-long-name",
    route: UPDATE_ROUTE,
    input: (ids) => ({ sectionId: ids.sectionBeta, name: "a".repeat(61) }),
  },
  {
    name: "remove-empty-section",
    route: REMOVE_ROUTE,
    input: () => ({ sectionId: "" }),
  },
];

test("botSections matches Node byte for byte and row for row", {
  skip,
  timeout: 300_000,
}, async (t) => {
  const { createDb } = await import("@rakazo/db");
  const { prisma, pool } = createDb(databaseUrl, {
    poolMax: 6,
    applicationName: "bot-sections-parity",
    encryptContent: false,
  });
  const stub = await startStub();
  const rust = await startRust({ internal: stub.url, database: databaseUrl });
  const runNode = await nodeHandler();
  let outageRust;
  let authOutageRust;

  const stamp = `bot-sections-parity-${process.pid}-${Date.now().toString(36)}`;
  const created = [];

  t.after(async () => {
    try {
      if (created.length) {
        for (const entry of created.map((value) => value.ids)) await destroyFixture(prisma, entry);
      }
    } finally {
      if (outageRust) await outageRust.close();
      if (authOutageRust) await authOutageRust.close();
      await rust.close();
      await stub.close();
      await pool.end();
    }
  });

  for (const testCase of CASES) {
    const ids = caseIds(stamp, testCase.name);
    const actor = actorFor(ids.owner, testCase.actorSpace?.(ids) ?? ids.spaceA);
    const spec = testCase.body
      ? { body: Buffer.from(testCase.body(ids)), contentType: "application/json" }
      : { input: testCase.input ? testCase.input(ids) : undefined };

    async function freshState() {
      const { runAsSystem } = await import("@rakazo/db");
      await createFixture(prisma, ids);
      created.push({ ids });
      if (testCase.seed) {
        await runAsSystem("bot-sections parity case seed", () => testCase.seed(prisma, ids));
      }
      return snapshot(prisma, ids);
    }

    const nodeBefore = await freshState();
    const node = await runNode(prisma, actor, testCase.route, spec);
    const nodeAfter = await snapshot(prisma, ids);
    await destroyFixture(prisma, ids);
    created.pop();

    const rustBefore = await freshState();
    stub.set(actor);
    const rustReply = await request(rust.url, testCase.route, spec);
    const rustAfter = await snapshot(prisma, ids);
    await destroyFixture(prisma, ids);
    created.pop();

    assert.deepEqual(rustBefore, nodeBefore, `${testCase.name}: fixtures differ`);
    assert.equal(rustReply.status, node.status, `${testCase.name}: status`);
    const options = { generated: testCase.generated, updated: testCase.updated };
    assert.equal(
      comparableBody(rustReply.body, ids, options),
      comparableBody(node.body, ids, options),
      `${testCase.name}: body bytes`,
    );

    if (node.status === 200 && testCase.route !== LIST_ROUTE) {
      const value = JSON.parse(node.body).json;
      if (testCase.expectedName !== undefined) {
        assert.equal(value.name, testCase.expectedName, `${testCase.name}: name`);
      }
      if (testCase.expectedPosition !== undefined) {
        assert.equal(value.position, testCase.expectedPosition, `${testCase.name}: position`);
      }
      if (testCase.generated) assertRuntimeTimestamps(value, `${testCase.name} response`);
      if (testCase.expectedReleased) {
        assert.deepEqual(
          [value.releasedBots, value.releasedGroups],
          testCase.expectedReleased,
          `${testCase.name}: released counts`,
        );
      }
    }
    if (testCase.route === LIST_ROUTE && node.status === 200) {
      const names = JSON.parse(node.body).json.map((section) => section.name);
      assert.deepEqual(
        JSON.parse(node.body).json.map((section) => section.id),
        testCase.expected(ids),
        `${testCase.name}: order ${names.join(",")}`,
      );
    }
    if (testCase.expectedBotSection) {
      const [botId, sectionId] = testCase.expectedBotSection(ids);
      const expected = sectionId ?? "<generated>";
      assert.equal(
        nodeAfter.bots.find((row) => row.id === botId).sectionId,
        expected,
        `${testCase.name}: Node filed the bot`,
      );
      assert.equal(
        rustAfter.bots.find((row) => row.id === botId).sectionId,
        expected,
        `${testCase.name}: Rust filed the bot`,
      );
    }
    if (testCase.expectedGroupSection) {
      const [groupId, sectionId] = testCase.expectedGroupSection(ids);
      const expected = sectionId ?? "<generated>";
      assert.equal(
        nodeAfter.groups.find((row) => row.id === groupId).sectionId,
        expected,
        `${testCase.name}: Node filed the group`,
      );
      assert.equal(
        rustAfter.groups.find((row) => row.id === groupId).sectionId,
        expected,
        `${testCase.name}: Rust filed the group`,
      );
    }

    if (node.status !== 200) {
      assert.deepEqual(nodeAfter, nodeBefore, `${testCase.name}: Node changed rows on an error`);
      assert.deepEqual(rustAfter, rustBefore, `${testCase.name}: Rust changed rows on an error`);
    }
    assert.deepEqual(rustAfter, nodeAfter, `${testCase.name}: affected rows`);
  }

  // Node's exact validation envelopes for the shapes the cases do not send as a body.
  const validationActor = actorFor(
    { id: `${stamp}-validation`, email: `${stamp}@validation.rakazo.test` },
    "space",
  );
  for (const [label, route, spec] of [
    ["missing envelope", CREATE_ROUTE, {}],
    ["null envelope", CREATE_ROUTE, { body: Buffer.from("null") }],
    ["malformed", CREATE_ROUTE, { body: Buffer.from("not json") }],
    ["update missing envelope", UPDATE_ROUTE, {}],
    ["remove null", REMOVE_ROUTE, { body: Buffer.from("null") }],
  ]) {
    const node = await runNode(prisma, validationActor, route, spec);
    stub.set(validationActor);
    const rustReply = await request(rust.url, route, spec);
    assert.equal(rustReply.status, node.status, `${label}: status`);
    assert.equal(rustReply.body, node.body, `${label}: body`);
  }

  // oRPC's content-type decoding.
  const contentTypeBody = Buffer.from(JSON.stringify({ json: { botId: "bot", name: "Content" } }));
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
    const node = await runNode(prisma, validationActor, CREATE_ROUTE, spec);
    assert.equal(node.status, expectedStatus, `content-type ${label}: Node status`);
    stub.set(validationActor);
    const rustReply = await request(rust.url, CREATE_ROUTE, spec);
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
  const rustOutage = await request(outageRust.url, CREATE_ROUTE, {
    input: { botId: "bot", name: "Outage" },
  });
  assert.equal(rustOutage.status, nodeOutage.handler.status);
  assert.equal(rustOutage.headers["content-type"], nodeOutage.handler.contentType);
  assert.equal(rustOutage.headers["retry-after"], nodeOutage.handler.retryAfter);
  assert.equal(rustOutage.body, nodeOutage.handler.body);
  assert.equal(rustOutage.body.includes("postgres"), false);

  assert.equal(nodeOutage.session.status, 503);
  assert.equal(nodeOutage.session.contentType, "text/plain; charset=UTF-8");
  assert.equal(nodeOutage.session.cacheControl, "no-store");
  assert.equal(nodeOutage.session.retryAfter, "5");
  assert.equal(nodeOutage.session.body, "Service Unavailable");
  authOutageRust = await startRust({ internal: "http://127.0.0.1:1", database: databaseUrl });
  const rustAuthOutage = await request(authOutageRust.url, CREATE_ROUTE, {
    input: { botId: "bot", name: "Outage" },
  });
  assert.equal(rustAuthOutage.status, nodeOutage.session.status);
  assert.equal(rustAuthOutage.headers["content-type"], nodeOutage.session.contentType);
  assert.equal(rustAuthOutage.headers["retry-after"], nodeOutage.session.retryAfter);
  assert.equal(rustAuthOutage.body, nodeOutage.session.body);
});

/**
 * Proof that the routes take the same locks Node takes. A competing connection holds the Space
 * advisory lock and then the section row lock, so the request cannot answer until it is released.
 */
test("botSections waits on Node's Space advisory lock and section row lock", {
  skip,
  timeout: 120_000,
}, async (t) => {
  const { createDb } = await import("@rakazo/db");
  const { createRequire } = await import("node:module");
  const require = createRequire(new URL("../../../packages/db/package.json", import.meta.url));
  const { Client } = require("pg");
  const { prisma, pool } = createDb(databaseUrl, {
    poolMax: 6,
    applicationName: "bot-sections-locks",
    encryptContent: false,
  });
  const stub = await startStub();
  const rust = await startRust({ internal: stub.url, database: databaseUrl });
  const runNode = await nodeHandler();
  const stamp = `bot-sections-locks-${process.pid}-${Date.now().toString(36)}`;
  const created = [];
  const clients = [];

  async function client() {
    const connection = new Client({ connectionString: databaseUrl });
    await connection.connect();
    clients.push(connection);
    return connection;
  }

  async function fresh(ids) {
    await createFixture(prisma, ids);
    created.push({ ids });
  }

  async function reset(ids) {
    await destroyFixture(prisma, ids);
    created.pop();
  }

  t.after(async () => {
    try {
      for (const connection of clients) await connection.end().catch(() => undefined);
    } finally {
      try {
        for (const entry of created.map((value) => value.ids)) await destroyFixture(prisma, entry);
      } finally {
        await rust.close();
        await stub.close();
        await pool.end();
      }
    }
  });

  // A create and a rename wait on the Space advisory lock. The database reports the wait through
  // pg_blocking_pids before the test releases the holder, so a request that has not reached the
  // database cannot pass.
  for (const [label, implementation] of [
    ["Node", "node"],
    ["Rust", "rust"],
  ]) {
    const ids = caseIds(stamp, `space-lock-${label.toLowerCase()}`);
    await fresh(ids);
    const actor = actorFor(ids.owner, ids.spaceA);
    stub.set(actor);
    const holder = await client();
    const observer = await client();
    const holderPid = (await holder.query("SELECT pg_backend_pid() AS pid")).rows[0].pid;
    await holder.query("BEGIN");
    await holder.query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))", [ids.spaceA]);

    const createInput = { botId: ids.botFree, name: "Waited" };
    const create =
      implementation === "node"
        ? runNode(prisma, actor, CREATE_ROUTE, { input: createInput })
        : request(rust.url, CREATE_ROUTE, { input: createInput });
    await waitForBlockedQuery(observer, "%pg_advisory_xact_lock%", [holderPid]);
    await holder.query("ROLLBACK");
    const createdReply = await create;
    assert.equal(createdReply.status, 200, `${label} create status`);

    const renameInput = { sectionId: ids.sectionGamma, name: "Waited Rename" };
    await holder.query("BEGIN");
    await holder.query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))", [ids.spaceA]);
    const rename =
      implementation === "node"
        ? runNode(prisma, actor, UPDATE_ROUTE, { input: renameInput })
        : request(rust.url, UPDATE_ROUTE, { input: renameInput });
    await waitForBlockedQuery(observer, "%pg_advisory_xact_lock%", [holderPid]);
    await holder.query("ROLLBACK");
    const renamed = await rename;
    assert.equal(renamed.status, 200, `${label} rename status`);
    await reset(ids);
  }

  // A move into the section waits on the holder's row lock, and the remove queues behind the move.
  // `pg_blocking_pids` proves both waits; the move commits first so the remove is never left
  // waiting on the mover's foreign-key key-share past the test's deadline.
  {
    const ids = caseIds(stamp, "row-lock");
    await fresh(ids);
    const actor = actorFor(ids.owner, ids.spaceA);
    stub.set(actor);
    const holder = await client();
    const mover = await client();
    const observer = await client();
    const holderPid = (await holder.query("SELECT pg_backend_pid() AS pid")).rows[0].pid;
    const moverPid = (await mover.query("SELECT pg_backend_pid() AS pid")).rows[0].pid;

    await holder.query("BEGIN");
    await holder.query('SELECT "id" FROM "bot_sections" WHERE "id" = $1 FOR UPDATE', [
      ids.sectionGamma,
    ]);

    await mover.query("BEGIN");
    await mover.query("SELECT set_config('app.space_id', $1, true)", [ids.spaceA]);
    const move = mover
      .query('UPDATE "bots" SET "sectionId" = $1 WHERE "id" = $2', [ids.sectionGamma, ids.botFree])
      .then(
        () => "moved",
        (error) => error,
      );
    await waitForBlockedQuery(observer, '%UPDATE "bots" SET "sectionId"%', [holderPid]);

    const remove = request(rust.url, REMOVE_ROUTE, { input: { sectionId: ids.sectionGamma } });
    const removePid = await waitForBlockedQuery(observer, '%FROM "bot_sections"%FOR UPDATE%', [
      holderPid,
      moverPid,
    ]);

    await holder.query("ROLLBACK");
    // The move queued first and now holds the row key-share; the remove must wait for its commit.
    await waitForBlocker(observer, removePid, moverPid);
    await mover.query("COMMIT");

    const removed = await remove;
    assert.equal(removed.status, 200, "Rust remove status");
    assert.deepEqual(
      [JSON.parse(removed.body).json.releasedBots, JSON.parse(removed.body).json.releasedGroups],
      [1, 0],
      "Rust remove released counts after the move",
    );
    assert.equal(await move, "moved", "the move did not complete");
    await reset(ids);
  }
});

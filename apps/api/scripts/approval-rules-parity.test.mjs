// Local parity between Node's approval-rule repositories and the Rust
// `POST /rpc/approvalRules/{list,set,remove}` routes.
//
// Runs only with a disposable local PostgreSQL database whose migrations have run and whose runtime
// login matches the stored row-level-security bypass key. For every case it builds two identical
// fresh fixtures: it runs Node's real oRPC handler and repositories on one, records the returned
// bytes and every approval rule, removes the fixture, rebuilds it, runs the Rust binary, and
// compares both the HTTP result and all rows. Generated ids and runtime timestamps are the only
// normalized values; every seeded id, effect, spelling, and timestamp is compared exactly.
//
// It also compares Node's validation envelopes, the generic settings-lock 500, both outage paths,
// proves row-level security hides another user's and Space's rules, and proves a save waits on the
// per-match advisory lock Node takes.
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

const LIST_ROUTE = "/rpc/approvalRules/list";
const SET_ROUTE = "/rpc/approvalRules/set";
const REMOVE_ROUTE = "/rpc/approvalRules/remove";
const ORIGIN = "https://app.example.test";
const TOKEN = "synthetic-auth-sidecar-token-0123456789";
const SECURITY_EVENTS_TOKEN = "synthetic-security-events-token-0123456789";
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
    "RAKAZO_SECURITY_EVENTS_TOKEN",
    "WEB_ORIGIN",
    "MAX_UPLOAD_SIZE_MB",
  ]) {
    delete env[name];
  }
  env.RAKAZO_API_LISTEN = "127.0.0.1:0";
  env.RAKAZO_API_INTERNAL_URL = internal;
  env.RAKAZO_AUTH_SIDECAR_TOKEN = TOKEN;
  env.RAKAZO_SECURITY_EVENTS_TOKEN = SECURITY_EVENTS_TOKEN;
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

/** Node's `approvalRuleDto`, field order included. */
function approvalRuleDto(row) {
  return {
    id: row.id,
    effect: row.effect,
    matchKind: row.matchKind,
    matchValue: row.matchValue,
    createdAt: row.createdAt.toISOString(),
  };
}

/** Node's real oRPC handler for the three procedures, wrapping the repositories in a tenant. */
async function nodeHandler() {
  const { implement, onError } = await import("@orpc/server");
  const { RPCHandler } = await import("@orpc/server/fetch");
  const { appContract } = await import("@rakazo/contracts");
  const { createLogger, installLogger } = await import("@rakazo/logging");
  const { runAsTenant } = await import("@rakazo/db");
  const { listApprovalRules, saveApprovalRule, removeApprovalRule } = await import("@rakazo/db");
  const { handleRpcError } = await import("../src/rpc-errors.ts");
  installLogger(createLogger({ service: "approval-rules-parity", level: "off", sinks: [] }));

  const osi = implement({ approvalRules: appContract.approvalRules }).$context();
  return async function run(prisma, actor, route, spec) {
    const router = osi.router({
      approvalRules: {
        list: osi.approvalRules.list.handler(async ({ context, input }) => {
          const rows = await listApprovalRules(prisma, context.actor, input?.scope);
          return rows.map(approvalRuleDto);
        }),
        set: osi.approvalRules.set.handler(async ({ context, input }) => {
          const { scope, ...rule } = input;
          const row = await prisma.$transaction((tx) =>
            saveApprovalRule(tx, context.actor, rule, scope),
          );
          return approvalRuleDto(row);
        }),
        remove: osi.approvalRules.remove.handler(async ({ context, input }) => {
          await prisma.$transaction((tx) =>
            removeApprovalRule(tx, context.actor, input.id, input.scope),
          );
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
  const { saveApprovalRule } = await import("@rakazo/db");
  installLogger(createLogger({ service: "approval-rules-parity", level: "off", sinks: [] }));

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

  function build({ requestSession }) {
    const osi = implement({ approvalRules: appContract.approvalRules }).$context();
    const router = osi.router({
      approvalRules: {
        list: osi.approvalRules.list.handler(async ({ context, input }) => {
          const { listApprovalRules } = await import("@rakazo/db");
          const rows = await listApprovalRules(outagePrisma, context.actor, input?.scope);
          return rows.map(approvalRuleDto);
        }),
        set: osi.approvalRules.set.handler(async ({ context, input }) => {
          const { scope, ...rule } = input;
          const row = await outagePrisma.$transaction((tx) =>
            saveApprovalRule(tx, context.actor, rule, scope),
          );
          return approvalRuleDto(row);
        }),
        remove: osi.approvalRules.remove.handler(async () => ({ ok: true })),
      },
    });
    const app = new Hono();
    app.onError(handleHttpError);
    app.use(
      "*",
      requestLogging(createLogger({ service: "approval-rules-parity", level: "off", sinks: [] })),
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
    const response = await app.request(`http://127.0.0.1${SET_ROUTE}`, {
      method: "POST",
      headers: { "content-type": "application/json", origin: ORIGIN },
      body: JSON.stringify({
        json: { effect: "deny", matchKind: "tool", matchValue: "Outage" },
      }),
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
  });
  const sessionApp = build({
    requestSession: async () => {
      throw outage();
    },
  });
  return {
    handler: await call(handlerApp),
    session: await call(sessionApp),
  };
}

function caseIds(stamp, name) {
  const prefix = `${stamp}-${name}`;
  const ids = {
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
    ruleOne: `${prefix}-rule-one`,
    ruleTwo: `${prefix}-rule-two`,
    ruleThree: `${prefix}-rule-three`,
    ruleOther: `${prefix}-rule-other`,
    rules: [],
  };
  ids.rules = [ids.ruleOne, ids.ruleTwo, ids.ruleThree, ids.ruleOther];
  return ids;
}

async function createFixture(prisma, ids) {
  const { runAsSystem } = await import("@rakazo/db");
  await runAsSystem("approval-rules parity seed", async () => {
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
  });
}

async function destroyFixture(prisma, ids) {
  const { runAsSystem } = await import("@rakazo/db");
  await runAsSystem("approval-rules parity cleanup", async () => {
    await prisma.organization.deleteMany({
      where: { id: { in: [ids.owner.organizationId, ids.other.organizationId] } },
    });
    await prisma.user.deleteMany({ where: { id: { in: [ids.owner.id, ids.other.id] } } });
  });
}

/** Seeds one rule exactly, so its id and creation time stay observable. */
function seedRule(prisma, ids, options) {
  const {
    account = true,
    id = ids.ruleOne,
    effect = "deny",
    matchKind = "tool",
    matchValue = "Bash",
    createdAt = FIXTURE_TIME,
    user = ids.owner,
    spaceId = ids.spaceA,
  } = options;
  const at = new Date(createdAt);
  return account
    ? prisma.userActionApprovalRule.create({
        data: { id, userId: user.id, effect, matchKind, matchValue, createdAt: at },
      })
    : prisma.actionApprovalRule.create({
        data: {
          id,
          spaceId,
          createdByUserId: user.id,
          effect,
          matchKind,
          matchValue,
          createdAt: at,
        },
      });
}

function enableConfirmationsCopy(prisma, ids, spaceId = ids.spaceA) {
  return prisma.spaceSettingOverride.create({
    data: { spaceId, userId: ids.owner.id, setting: "confirmations" },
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
  return runAsSystem("approval-rules parity snapshot", async () => {
    const seeded = new Set(ids.rules);
    const idOf = (value) => (seeded.has(value) ? value : "<generated>");
    const [account, space] = await Promise.all([
      prisma.userActionApprovalRule.findMany({
        where: { userId: { in: [ids.owner.id, ids.other.id] } },
        orderBy: { id: "asc" },
      }),
      prisma.actionApprovalRule.findMany({
        where: { spaceId: { in: [ids.spaceA, ids.spaceB, ids.otherSpace] } },
        orderBy: { id: "asc" },
      }),
    ]);
    return {
      account: account.map(({ createdAt, id, ...row }) => ({
        ...row,
        id: idOf(id),
        createdAt: timestampLabel(createdAt),
      })),
      space: space.map(({ createdAt, id, ...row }) => ({
        ...row,
        id: idOf(id),
        createdAt: timestampLabel(createdAt),
      })),
    };
  });
}

/** Replaces exactly one occurrence, so a key keeps its position and every other byte stays. */
function replaceOnce(text, needle, replacement, label) {
  const index = text.indexOf(needle);
  assert.ok(index >= 0, `${label}: ${needle} was not in the body`);
  return text.slice(0, index) + replacement + text.slice(index + needle.length);
}

/**
 * The raw reply with only a generated id and its runtime timestamp replaced. Field order,
 * escaping, number formatting, and every other byte are compared exactly as each side wrote them.
 */
function comparableBody(body, ids, options = {}) {
  if (!options.generated) return body;
  const value = JSON.parse(body).json;
  if (ids.rules.includes(value.id)) return body;
  let text = replaceOnce(
    body,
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
  return text;
}

function assertRuntimeTimestamp(value, label) {
  assert.match(value.createdAt, ISO_MILLISECONDS, `${label}: createdAt`);
  assert.notEqual(value.createdAt, FIXTURE_TIME, `${label}: createdAt was not written`);
}

const sleep = (milliseconds) => new Promise((resolve) => setTimeout(resolve, milliseconds));

/** Waits until a backend running `like` is blocked by one of `blockers`, and returns its pid. */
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
  throw new Error(
    `timed out waiting for a blocked query like ${like}; matches: ${JSON.stringify(last)}`,
  );
}

const CASES = [
  {
    name: "list-empty-account",
    route: LIST_ROUTE,
  },
  {
    name: "list-account-ordered",
    route: LIST_ROUTE,
    seed: async (prisma, ids) => {
      await seedRule(prisma, ids, {
        id: ids.ruleOne,
        matchValue: "Bash",
        createdAt: FIXTURE_TIME,
      });
      await seedRule(prisma, ids, {
        id: ids.ruleTwo,
        effect: "always_allow",
        matchKind: "site",
        matchValue: "example.test",
        createdAt: new Date(FIXTURE_MS + 2000).toISOString(),
      });
      await seedRule(prisma, ids, {
        id: ids.ruleThree,
        effect: "require_approval",
        matchKind: "connector",
        matchValue: "github",
        createdAt: new Date(FIXTURE_MS + 1000).toISOString(),
      });
    },
    expectedOrder: (ids) => [ids.ruleOne, ids.ruleThree, ids.ruleTwo],
  },
  {
    name: "list-space-implicit",
    route: LIST_ROUTE,
    seed: async (prisma, ids) => {
      await enableConfirmationsCopy(prisma, ids);
      await seedRule(prisma, ids, { id: ids.ruleOne, account: false });
      // Another member's rule in the same Space must stay invisible.
      await seedRule(prisma, ids, {
        id: ids.ruleOther,
        account: false,
        user: ids.other,
        matchValue: "Other",
      });
      await seedRule(prisma, ids, {
        id: ids.ruleTwo,
        effect: "always_allow",
        matchValue: "Account",
      });
    },
    expectedOrder: (ids) => [ids.ruleOne],
  },
  {
    name: "list-space-explicit-no-override",
    route: LIST_ROUTE,
    input: () => ({ scope: "space" }),
    seed: async (prisma, ids) => {
      await seedRule(prisma, ids, { id: ids.ruleOne, account: false });
      await seedRule(prisma, ids, {
        id: ids.ruleTwo,
        effect: "always_allow",
        matchValue: "Account",
      });
    },
    expectedOrder: (ids) => [ids.ruleOne],
  },
  {
    name: "list-account-explicit-with-override",
    route: LIST_ROUTE,
    input: () => ({ scope: "account" }),
    seed: async (prisma, ids) => {
      await enableConfirmationsCopy(prisma, ids);
      await seedRule(prisma, ids, { id: ids.ruleOne, account: false });
      await seedRule(prisma, ids, {
        id: ids.ruleTwo,
        effect: "always_allow",
        matchValue: "Account",
      });
    },
    expectedOrder: (ids) => [ids.ruleTwo],
  },
  {
    name: "list-legacy-category",
    route: LIST_ROUTE,
    seed: async (prisma, ids) => {
      await seedRule(prisma, ids, {
        id: ids.ruleOne,
        effect: "require_approval",
        matchKind: "category",
        matchValue: "run",
      });
    },
    expectedOrder: (ids) => [ids.ruleOne],
  },
  {
    name: "set-account-new",
    route: SET_ROUTE,
    input: () => ({ effect: "always_allow", matchKind: "tool", matchValue: "Bash" }),
    generated: true,
  },
  {
    name: "set-space-explicit",
    route: SET_ROUTE,
    input: () => ({
      scope: "space",
      effect: "deny",
      matchKind: "connector",
      matchValue: "github",
    }),
    generated: true,
  },
  {
    name: "set-implicit-space",
    route: SET_ROUTE,
    seed: (prisma, ids) => enableConfirmationsCopy(prisma, ids),
    input: () => ({ effect: "require_approval", matchKind: "site", matchValue: "example.test" }),
    generated: true,
  },
  {
    name: "set-trims-value",
    route: SET_ROUTE,
    input: () => ({
      effect: "always_allow",
      matchKind: "tool",
      matchValue: "\uFEFF  Bash  \u00A0",
    }),
    generated: true,
    expectedValue: "Bash",
  },
  {
    name: "set-replaces-other-effect",
    route: SET_ROUTE,
    seed: (prisma, ids) => seedRule(prisma, ids, { id: ids.ruleOne, effect: "deny" }),
    input: () => ({ effect: "always_allow", matchKind: "tool", matchValue: "Bash" }),
    generated: true,
  },
  {
    name: "set-replaces-other-spelling",
    route: SET_ROUTE,
    seed: (prisma, ids) => seedRule(prisma, ids, { id: ids.ruleOne, effect: "deny" }),
    input: () => ({ effect: "deny", matchKind: "tool", matchValue: "BASH" }),
    generated: true,
  },
  {
    name: "set-exact-resave",
    route: SET_ROUTE,
    seed: (prisma, ids) =>
      seedRule(prisma, ids, { id: ids.ruleOne, effect: "deny", matchValue: "bash" }),
    input: () => ({ effect: "deny", matchKind: "tool", matchValue: "bash" }),
    seededResponse: (ids) => ids.ruleOne,
  },
  {
    name: "set-exact-keeps-row-and-drops-other",
    route: SET_ROUTE,
    seed: async (prisma, ids) => {
      await seedRule(prisma, ids, { id: ids.ruleOne, effect: "always_allow", matchValue: "Bash" });
      await seedRule(prisma, ids, {
        id: ids.ruleTwo,
        effect: "deny",
        matchValue: "BASH",
        createdAt: new Date(FIXTURE_MS + 1000).toISOString(),
      });
    },
    input: () => ({ effect: "always_allow", matchKind: "tool", matchValue: "Bash" }),
    seededResponse: (ids) => ids.ruleOne,
  },
  {
    name: "set-keeps-another-users-match",
    route: SET_ROUTE,
    seed: (prisma, ids) =>
      seedRule(prisma, ids, {
        id: ids.ruleOther,
        user: ids.other,
        spaceId: ids.otherSpace,
        effect: "always_allow",
        matchValue: "Bash",
      }),
    input: () => ({ effect: "deny", matchKind: "tool", matchValue: "Bash" }),
    generated: true,
  },
  {
    name: "set-keeps-another-creators-space-match",
    route: SET_ROUTE,
    seed: async (prisma, ids) => {
      // The override makes the omitted scope the Space's copy.
      await enableConfirmationsCopy(prisma, ids);
      await seedRule(prisma, ids, {
        id: ids.ruleOne,
        account: false,
        effect: "always_allow",
        matchValue: "Bash",
      });
      // Another creator's rule on the same match in the same Space must survive.
      await seedRule(prisma, ids, {
        id: ids.ruleOther,
        account: false,
        user: ids.other,
        effect: "require_approval",
        matchValue: "BASH",
      });
    },
    input: () => ({ effect: "deny", matchKind: "tool", matchValue: "Bash" }),
    generated: true,
    expected: (after, ids, side) => {
      const other = after.space.find((row) => row.id === ids.ruleOther);
      assert.ok(other, `${side}: the other creator's Space rule was removed by the save`);
      assert.equal(
        other.createdByUserId,
        ids.other.id,
        `${side}: the other creator's owner changed`,
      );
      assert.equal(other.effect, "require_approval", `${side}: the other creator's effect changed`);
      assert.ok(
        !after.space.some((row) => row.id === ids.ruleOne),
        `${side}: the actor's own rule was not replaced`,
      );
      assert.equal(
        after.space.filter(
          (row) => row.spaceId === ids.spaceA && row.createdByUserId === ids.owner.id,
        ).length,
        1,
        `${side}: the actor has more than one rule for the match`,
      );
    },
  },
  {
    name: "set-missing-membership",
    route: SET_ROUTE,
    actorSpace: (ids) => ids.otherSpace,
    input: () => ({ effect: "deny", matchKind: "tool", matchValue: "Bash" }),
  },
  {
    name: "remove-account",
    route: REMOVE_ROUTE,
    input: (ids) => ({ scope: "account", id: ids.ruleOne }),
    seed: (prisma, ids) => seedRule(prisma, ids, { id: ids.ruleOne }),
  },
  {
    name: "remove-space-implicit",
    route: REMOVE_ROUTE,
    seed: async (prisma, ids) => {
      await enableConfirmationsCopy(prisma, ids);
      await seedRule(prisma, ids, { id: ids.ruleOne, account: false });
      // Another creator's rule in the same Space must survive the actor's own removal.
      await seedRule(prisma, ids, {
        id: ids.ruleOther,
        account: false,
        user: ids.other,
        matchValue: "Other",
      });
    },
    input: (ids) => ({ id: ids.ruleOne }),
    expected: (after, ids, side) => {
      assert.ok(
        !after.space.some((row) => row.id === ids.ruleOne),
        `${side}: the actor's own Space rule was not removed`,
      );
      assert.ok(
        after.space.some((row) => row.id === ids.ruleOther),
        `${side}: the other creator's Space rule was removed with the actor's`,
      );
    },
  },
  {
    name: "remove-missing",
    route: REMOVE_ROUTE,
    input: () => ({ id: "missing-rule" }),
    seed: (prisma, ids) => seedRule(prisma, ids, { id: ids.ruleOne }),
  },
  {
    name: "remove-other-users-account-rule",
    route: REMOVE_ROUTE,
    seed: (prisma, ids) =>
      seedRule(prisma, ids, {
        id: ids.ruleOther,
        user: ids.other,
        spaceId: ids.otherSpace,
      }),
    input: (ids) => ({ scope: "account", id: ids.ruleOther }),
  },
  {
    name: "remove-wrong-copy",
    route: REMOVE_ROUTE,
    seed: (prisma, ids) => seedRule(prisma, ids, { id: ids.ruleOne }),
    input: (ids) => ({ scope: "space", id: ids.ruleOne }),
  },
  {
    name: "remove-other-creators-space-rule",
    route: REMOVE_ROUTE,
    seed: async (prisma, ids) => {
      await enableConfirmationsCopy(prisma, ids);
      await seedRule(prisma, ids, { id: ids.ruleOne, account: false, matchValue: "Own" });
      await seedRule(prisma, ids, {
        id: ids.ruleOther,
        account: false,
        user: ids.other,
        matchValue: "Other",
      });
    },
    // The id belongs to another creator in the Space, so the delete must match nothing.
    input: (ids) => ({ scope: "space", id: ids.ruleOther }),
    expected: (after, ids, side) => {
      assert.ok(
        after.space.some((row) => row.id === ids.ruleOther),
        `${side}: another creator's Space rule was removed by the actor`,
      );
      assert.ok(
        after.space.some((row) => row.id === ids.ruleOne),
        `${side}: the actor's own Space rule was removed by another id`,
      );
    },
  },
];

test("approvalRules matches Node byte for byte and row for row", {
  skip,
  timeout: 300_000,
}, async (t) => {
  const { createDb } = await import("@rakazo/db");
  const { prisma, pool } = createDb(databaseUrl, {
    poolMax: 6,
    applicationName: "approval-rules-parity",
    encryptContent: false,
  });
  const stub = await startStub();
  const rust = await startRust({ internal: stub.url, database: databaseUrl });
  const runNode = await nodeHandler();
  let outageRust;
  let authOutageRust;

  const stamp = `approval-rules-parity-${process.pid}-${Date.now().toString(36)}`;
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
        await runAsSystem("approval-rules parity case seed", () => testCase.seed(prisma, ids));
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
    assert.equal(
      comparableBody(rustReply.body, ids, { generated: testCase.generated }),
      comparableBody(node.body, ids, { generated: testCase.generated }),
      `${testCase.name}: body bytes`,
    );

    if (node.status === 200 && testCase.route === SET_ROUTE) {
      const value = JSON.parse(node.body).json;
      assert.deepEqual(
        Object.keys(value),
        ["id", "effect", "matchKind", "matchValue", "createdAt"],
        `${testCase.name}: field order`,
      );
      if (testCase.generated) assertRuntimeTimestamp(value, testCase.name);
      if (testCase.expectedValue !== undefined) {
        assert.equal(value.matchValue, testCase.expectedValue, `${testCase.name}: matchValue`);
      }
      if (testCase.seededResponse) {
        assert.equal(value.id, testCase.seededResponse(ids), `${testCase.name}: seeded id`);
        assert.equal(value.createdAt, FIXTURE_TIME, `${testCase.name}: seeded createdAt`);
      }
    }
    if (node.status === 200 && testCase.route === REMOVE_ROUTE) {
      assert.equal(node.body, '{"json":{"ok":true}}', `${testCase.name}: ok body`);
    }
    if (testCase.route === LIST_ROUTE && node.status === 200) {
      const rules = JSON.parse(node.body).json;
      for (const rule of rules) {
        assert.deepEqual(
          Object.keys(rule),
          ["id", "effect", "matchKind", "matchValue", "createdAt"],
          `${testCase.name}: field order`,
        );
      }
      if (testCase.expectedOrder) {
        assert.deepEqual(
          rules.map((rule) => rule.id),
          testCase.expectedOrder(ids),
          `${testCase.name}: order`,
        );
      }
    }

    if (testCase.expected) {
      testCase.expected(nodeAfter, ids, "Node");
      testCase.expected(rustAfter, ids, "Rust");
    }

    if (node.status !== 200) {
      assert.deepEqual(nodeAfter, nodeBefore, `${testCase.name}: Node changed rows on an error`);
      assert.deepEqual(rustAfter, rustBefore, `${testCase.name}: Rust changed rows on an error`);
    }
    assert.deepEqual(rustAfter, nodeAfter, `${testCase.name}: affected rows`);
  }

  // Node's exact validation envelopes and the generic settings-lock 500.
  const validationActor = actorFor(
    { id: `${stamp}-validation`, email: `${stamp}@validation.rakazo.test` },
    idsForValidation(stamp).spaceA,
  );
  for (const [label, route, spec] of [
    ["list bad scope", LIST_ROUTE, { input: { scope: "bogus" } }],
    ["list null", LIST_ROUTE, { body: Buffer.from('{"json":null}') }],
    ["list number", LIST_ROUTE, { input: 5 }],
    ["set empty", SET_ROUTE, { input: {} }],
    [
      "set category",
      SET_ROUTE,
      { input: { effect: "deny", matchKind: "category", matchValue: "x" } },
    ],
    [
      "set blank value",
      SET_ROUTE,
      { input: { effect: "deny", matchKind: "tool", matchValue: " \t\uFEFF" } },
    ],
    ["remove empty", REMOVE_ROUTE, { input: { id: "" } }],
    ["remove number", REMOVE_ROUTE, { input: { id: 5 } }],
    ["missing envelope", SET_ROUTE, {}],
    ["null envelope", SET_ROUTE, { body: Buffer.from("null") }],
    ["malformed", SET_ROUTE, { body: Buffer.from("not json") }],
  ]) {
    const node = await runNode(prisma, validationActor, route, spec);
    stub.set(validationActor);
    const rustReply = await request(rust.url, route, spec);
    assert.equal(rustReply.status, node.status, `${label}: status`);
    assert.equal(rustReply.body, node.body, `${label}: body`);
  }

  // oRPC's content-type decoding. Each probe runs on its own fresh fixture for Node and again for
  // Rust, so a successful save returns a generated rule and no probe can see another's state.
  const contentTypeIds = caseIds(stamp, "content-type");
  const contentTypeActor = actorFor(contentTypeIds.owner, contentTypeIds.spaceA);
  async function onFreshContentTypeState(work) {
    await createFixture(prisma, contentTypeIds);
    created.push({ ids: contentTypeIds });
    try {
      return await work();
    } finally {
      await destroyFixture(prisma, contentTypeIds);
      created.pop();
    }
  }
  for (const [label, contentType, expectedStatus] of [
    ["missing", undefined, 200],
    ["empty", "", 200],
    ["json patch", "application/json-patch+json", 200],
    ["json charset", "application/json; charset=utf-8", 200],
    ["mixed case", "Application/JSON", 400],
  ]) {
    const matchValue = `Content probe ${label}`;
    const spec = {
      body: Buffer.from(
        JSON.stringify({ json: { effect: "deny", matchKind: "tool", matchValue } }),
      ),
      ...(contentType === undefined ? {} : { contentType }),
    };
    const node = await onFreshContentTypeState(() =>
      runNode(prisma, contentTypeActor, SET_ROUTE, spec),
    );
    const rustReply = await onFreshContentTypeState(() => {
      stub.set(contentTypeActor);
      return request(rust.url, SET_ROUTE, spec);
    });
    assert.equal(node.status, expectedStatus, `content-type ${label}: Node status`);
    assert.equal(rustReply.status, expectedStatus, `content-type ${label}: Rust status`);
    if (expectedStatus === 200) {
      assert.equal(
        comparableBody(rustReply.body, contentTypeIds, { generated: true }),
        comparableBody(node.body, contentTypeIds, { generated: true }),
        `content-type ${label}: body`,
      );
      const rule = JSON.parse(node.body).json;
      assert.deepEqual(
        Object.keys(rule),
        ["id", "effect", "matchKind", "matchValue", "createdAt"],
        `content-type ${label}: field order`,
      );
      assert.equal(rule.matchValue, matchValue, `content-type ${label}: matchValue`);
      assert.match(rule.createdAt, ISO_MILLISECONDS, `content-type ${label}: createdAt`);
    } else {
      assert.equal(rustReply.body, node.body, `content-type ${label}: body`);
      assert.match(
        node.body,
        /"expected":"object".*"message":"Invalid input: expected object, received undefined"/,
        `content-type ${label}: Node did not decode no input`,
      );
    }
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
  const rustOutage = await request(outageRust.url, SET_ROUTE, {
    input: { effect: "deny", matchKind: "tool", matchValue: "Outage" },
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
  const rustAuthOutage = await request(authOutageRust.url, SET_ROUTE, {
    input: { effect: "deny", matchKind: "tool", matchValue: "Outage" },
  });
  assert.equal(rustAuthOutage.status, nodeOutage.session.status);
  assert.equal(rustAuthOutage.headers["content-type"], nodeOutage.session.contentType);
  assert.equal(rustAuthOutage.headers["retry-after"], nodeOutage.session.retryAfter);
  assert.equal(rustAuthOutage.body, nodeOutage.session.body);
});

/** A space id that no membership names, for the validation actor only. */
function idsForValidation(stamp) {
  return { spaceA: `${stamp}-validation-space` };
}

/**
 * Row-level security hides another user's and Space's rules from the actor's tenant, while the
 * Space copy itself only exposes rows in the tenant Space. Read as plain SQL with transaction-local
 * settings, exactly as `runAsTenant` does.
 */
test("approvalRules rows are hidden from another tenant", {
  skip,
  timeout: 120_000,
}, async (t) => {
  const { createDb } = await import("@rakazo/db");
  const { createRequire } = await import("node:module");
  const require = createRequire(new URL("../../../packages/db/package.json", import.meta.url));
  const { Client } = require("pg");
  const { prisma, pool } = createDb(databaseUrl, {
    poolMax: 4,
    applicationName: "approval-rules-rls",
    encryptContent: false,
  });
  const stamp = `approval-rules-rls-${process.pid}-${Date.now().toString(36)}`;
  const ids = caseIds(stamp, "isolation");
  const clients = [];

  await createFixture(prisma, ids);
  const { runAsSystem } = await import("@rakazo/db");
  await runAsSystem("approval-rules parity RLS seed", async () => {
    await seedRule(prisma, ids, { id: ids.ruleOne, matchValue: "Mine" });
    await seedRule(prisma, ids, {
      id: ids.ruleTwo,
      account: false,
      matchValue: "Space",
    });
    await seedRule(prisma, ids, {
      id: ids.ruleOther,
      user: ids.other,
      spaceId: ids.otherSpace,
      matchValue: "Theirs",
    });
    await seedRule(prisma, ids, {
      id: ids.ruleThree,
      account: false,
      user: ids.other,
      spaceId: ids.otherSpace,
      matchValue: "Their space",
    });
  });

  async function client() {
    const connection = new Client({ connectionString: databaseUrl });
    await connection.connect();
    clients.push(connection);
    return connection;
  }

  await t.test("tenant sees only its own rows", async () => {
    const tenant = await client();
    await tenant.query("BEGIN");
    await tenant.query(
      `SELECT set_config('app.space_id', $1, true),
              set_config('app.user_id', $2, true),
              set_config('app.rls_bypass', 'off', true),
              set_config('app.rls_bypass_key', '', true)`,
      [ids.spaceA, ids.owner.id],
    );
    const account = await tenant.query(
      'SELECT "id" FROM "user_action_approval_rules" ORDER BY "id"',
    );
    const space = await tenant.query('SELECT "id" FROM "action_approval_rules" ORDER BY "id"');
    assert.deepEqual(
      account.rows.map((row) => row.id),
      [ids.ruleOne],
      "the tenant account read saw another user's rule",
    );
    assert.deepEqual(
      space.rows.map((row) => row.id),
      [ids.ruleTwo],
      "the tenant space read saw another Space's rule",
    );
    await tenant.query("ROLLBACK");
  });

  await t.test("the other tenant sees its own rows", async () => {
    const tenant = await client();
    await tenant.query("BEGIN");
    await tenant.query(
      `SELECT set_config('app.space_id', $1, true),
              set_config('app.user_id', $2, true),
              set_config('app.rls_bypass', 'off', true),
              set_config('app.rls_bypass_key', '', true)`,
      [ids.otherSpace, ids.other.id],
    );
    const account = await tenant.query(
      'SELECT "id" FROM "user_action_approval_rules" ORDER BY "id"',
    );
    const space = await tenant.query('SELECT "id" FROM "action_approval_rules" ORDER BY "id"');
    assert.deepEqual(
      account.rows.map((row) => row.id),
      [ids.ruleOther],
    );
    assert.deepEqual(
      space.rows.map((row) => row.id),
      [ids.ruleThree],
    );
    await tenant.query("ROLLBACK");
  });

  t.after(async () => {
    try {
      for (const connection of clients) await connection.end().catch(() => undefined);
    } finally {
      await destroyFixture(prisma, ids);
      await pool.end();
    }
  });
});

/**
 * Proof that a save takes the same per-match advisory lock Node takes. A competing connection
 * holds the lock, so each implementation's save cannot answer until it is released. Both run on
 * their own fresh fixture and must return the same normalized reply and rows.
 */
test("approvalRules saves wait on the per-match advisory lock", {
  skip,
  timeout: 180_000,
}, async (t) => {
  const { createDb } = await import("@rakazo/db");
  const { createRequire } = await import("node:module");
  const require = createRequire(new URL("../../../packages/db/package.json", import.meta.url));
  const { Client } = require("pg");
  const { prisma, pool } = createDb(databaseUrl, {
    poolMax: 6,
    applicationName: "approval-rules-locks",
    encryptContent: false,
  });
  const stub = await startStub();
  const rust = await startRust({ internal: stub.url, database: databaseUrl });
  const runNode = await nodeHandler();
  const stamp = `approval-rules-locks-${process.pid}-${Date.now().toString(36)}`;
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

  const replies = [];
  for (const implementation of ["node", "rust"]) {
    const ids = caseIds(stamp, `match-lock-${implementation}`);
    await fresh(ids);
    const actor = actorFor(ids.owner, ids.spaceA);
    stub.set(actor);
    const holder = await client();
    const observer = await client();
    const holderPid = (await holder.query("SELECT pg_backend_pid() AS pid")).rows[0].pid;
    const key = `approval-rule:account:${ids.owner.id}:tool:bash`;
    await holder.query("BEGIN");
    await holder.query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))", [key]);

    const input = { effect: "deny", matchKind: "tool", matchValue: "bash" };
    const save =
      implementation === "node"
        ? runNode(prisma, actor, SET_ROUTE, { input })
        : request(rust.url, SET_ROUTE, { input });
    await waitForBlockedQuery(observer, "%pg_advisory_xact_lock%", [holderPid]);
    await holder.query("ROLLBACK");
    const reply = await save;
    assert.equal(reply.status, 200, `${implementation} save status`);
    replies.push({ implementation, body: reply.body, rows: await snapshot(prisma, ids) });
    await reset(ids);
  }

  // Both saves wrote the same row, so only generated ids and runtime timestamps differ. The two
  // fixtures use their own synthetic owner and Space ids, which are labels rather than values
  // under test.
  assert.equal(
    comparableBody(replies[1].body, { rules: [] }, { generated: true }),
    comparableBody(replies[0].body, { rules: [] }, { generated: true }),
    "the Node and Rust saves differ",
  );
  const normalizeRows = (rows, ids) =>
    JSON.stringify(rows).replaceAll(ids.owner.id, "<owner>").replaceAll(ids.spaceA, "<space>");
  assert.equal(
    normalizeRows(replies[1].rows, caseIds(stamp, "match-lock-rust")),
    normalizeRows(replies[0].rows, caseIds(stamp, "match-lock-node")),
    "the Node and Rust rows differ",
  );
});

/**
 * Node's `authed` middleware records the approval-rule change itself; the sidecar route Rust calls
 * must produce the same two rows. Both events run on one fixture with the same caller fields, then
 * every stored column is compared after dropping only the generated id and timestamp.
 */
test("approvalRules security events match Node's middleware rows", {
  skip,
  timeout: 120_000,
}, async (t) => {
  const {
    createDb,
    installAuditEventStore,
    installSecurityEventStore,
    recordSecurityEvent,
    runAsSystem,
    withSecurityRequest,
  } = await import("@rakazo/db");
  const { procedureSecurityEvent } = await import("../src/auth/security-audit.ts");
  const { SECURITY_EVENTS_PATH, SECURITY_EVENTS_TOKEN_HEADER, securityEventRoutes } = await import(
    "../src/security/security-events-route.ts"
  );
  const { Hono } = await import("hono");
  const { prisma, pool } = createDb(databaseUrl, {
    poolMax: 4,
    applicationName: "approval-rules-audit-parity",
    encryptContent: false,
  });
  const stamp = `approval-rules-audit-${process.pid}-${Date.now().toString(36)}`;
  const ids = caseIds(stamp, "audit");
  const actor = actorFor(ids.owner, ids.spaceA);
  const app = new Hono();
  app.route("/", securityEventRoutes({ token: SECURITY_EVENTS_TOKEN }));

  const callSidecar = async (event) => {
    const response = await app.request(`http://127.0.0.1${SECURITY_EVENTS_PATH}`, {
      method: "POST",
      headers: {
        "content-type": "application/json",
        [SECURITY_EVENTS_TOKEN_HEADER]: SECURITY_EVENTS_TOKEN,
      },
      body: JSON.stringify(event),
    });
    assert.equal(response.status, 200, `sidecar answered ${response.status}`);
    assert.deepEqual(await response.json(), { ok: true });
  };

  await createFixture(prisma, ids);
  installSecurityEventStore(prisma);
  installAuditEventStore(prisma);
  t.after(async () => {
    installSecurityEventStore(undefined);
    installAuditEventStore(undefined);
    try {
      await destroyFixture(prisma, ids);
    } finally {
      await pool.end();
    }
  });

  const rowsFor = (ip, userAgent) =>
    runAsSystem("approval-rules audit parity read", async () => {
      const [events, audit] = await Promise.all([
        prisma.securityEvent.findMany({
          where: { userId: ids.owner.id, ip, userAgent },
          orderBy: { createdAt: "asc" },
        }),
        prisma.auditEvent.findMany({
          where: { actorId: ids.owner.id, ip, userAgent },
          orderBy: { createdAt: "asc" },
        }),
      ]);
      return { events, audit };
    });

  const withoutGenerated = ({ id, createdAt, ...row }) => row;

  async function expectBothPaths(procedure, input, metadata, caller) {
    const event = procedureSecurityEvent(procedure.split("."), input, actor);
    assert.ok(event, `${procedure}: Node does not audit this procedure`);
    assert.deepEqual(event.metadata, metadata, `${procedure}: metadata`);
    await withSecurityRequest(caller, () => recordSecurityEvent(event));
    await callSidecar({ ...event, ...caller });

    const rows = await rowsFor(caller.ip, caller.userAgent);
    assert.equal(rows.events.length, 2, `${procedure}: security_events rows`);
    assert.equal(rows.audit.length, 2, `${procedure}: audit_events rows`);
    const [firstEvent, secondEvent] = rows.events.map(withoutGenerated);
    const [firstAudit, secondAudit] = rows.audit.map(withoutGenerated);
    assert.deepEqual(secondEvent, firstEvent, `${procedure}: sidecar event differs`);
    assert.deepEqual(secondAudit, firstAudit, `${procedure}: sidecar audit differs`);
    assert.deepEqual(firstEvent, {
      type: "approval.policy.changed",
      userId: ids.owner.id,
      spaceId: ids.spaceA,
      ip: caller.ip,
      userAgent: caller.userAgent,
      metadata,
    });
    assert.deepEqual(firstAudit, {
      organizationId: ids.owner.organizationId,
      spaceId: ids.spaceA,
      spaceName: ids.spaceA,
      actorType: "user",
      actorId: ids.owner.id,
      actorLabel: ids.owner.email,
      action: "approval.policy.changed",
      targetType: null,
      targetId: null,
      targetLabel: null,
      outcome: "success",
      runId: null,
      threadId: null,
      ip: caller.ip,
      userAgent: caller.userAgent,
      metadata,
    });
  }

  await expectBothPaths(
    "approvalRules.set",
    { effect: "deny", matchKind: "tool" },
    { procedure: "approvalRules.set", effect: "deny", matchKind: "tool" },
    { ip: "198.51.100.10", userAgent: "approval-audit-parity/1.0" },
  );
  await expectBothPaths(
    "approvalRules.remove",
    { id: `${stamp}-rule` },
    { procedure: "approvalRules.remove", id: `${stamp}-rule` },
    { ip: "198.51.100.11", userAgent: "approval-audit-parity/2.0" },
  );
});

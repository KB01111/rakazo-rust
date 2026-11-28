// Local parity between Node's `capabilities.sourcePresets` procedure and the Rust
// `POST /rpc/capabilities/sourcePresets` route.
//
// It starts a stub auth sidecar and the release Rust binary (no PostgreSQL needed), then compares
// the Rust success body byte for byte with the body Node's real oRPC handler writes for
// `MCP_SOURCE_PRESETS`. The same run pins the refusal envelopes Node writes for an ended session,
// a database outage, and an unexpected failure, plus the exact 403, 413, and 426 bodies.
//
// The fixture at rust/api/tests/fixtures/source-presets-body.json is what the Rust route must
// serve; the first test proves it is still exactly Node's envelope.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { existsSync, readFileSync } from "node:fs";
import http from "node:http";
import path from "node:path";
import readline from "node:readline";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../..");
const fixturePath = path.join(root, "rust/api/tests/fixtures/source-presets-body.json");
const route = "/rpc/capabilities/sourcePresets";
const origin = "https://app.example.test";
const token = "synthetic-auth-sidecar-token-0123456789";
const actorBody = JSON.stringify({
  actor: {
    userId: "user-1",
    spaceId: "space-1",
    email: "owner@example.test",
    isDeploymentOwner: false,
  },
  sessionId: "session-1",
});
const nodeUpdateRequiredBody =
  '{"json":{"defined":false,"code":"CLIENT_UPDATE_REQUIRED","status":426,"message":"Update required"}}';
const nodeOriginRefusedBody = '{"error":"Request origin is not allowed."}';
const nodeTooLargeBody = '{"error":"Request body is too large. Upload limit: 10 MiB per file."}';

const { implement, ORPCError } = await import("@orpc/server");
const { Hono } = await import("hono");
const { cors } = await import("hono/cors");
const { appContract } = await import("@rakazo/contracts");
const { MCP_SOURCE_PRESETS } = await import("@rakazo/core");
const { createLogger, installLogger } = await import("@rakazo/logging");
const { requestLogging } = await import("@rakazo/logging/hono");
const { mountRpcRoute } = await import("../src/http/rpc-route.ts");
const { handleHttpError } = await import("../src/rpc-errors.ts");

installLogger(createLogger({ service: "auth-presets-parity", level: "off", sinks: [] }));

const env = {
  webOrigin: origin,
  apiUrl: origin,
  authUrl: origin,
  nodeEnv: "test",
  maxUploadSizeBytes: 10 * 1024 * 1024,
  minimumClientBuilds: {},
};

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

/** Node's real Hono app with the presets route mounted as `mountRpcRoute` mounts it. */
function nodeApp({ requestSession, handler }) {
  const osi = implement({
    capabilities: { sourcePresets: appContract.capabilities.sourcePresets },
  }).$context();
  const router = osi.router({
    capabilities: {
      sourcePresets: osi.capabilities.sourcePresets.handler(({ context }) => handler(context)),
    },
  });
  const app = new Hono();
  app.onError(handleHttpError);
  app.use(
    "*",
    requestLogging(createLogger({ service: "auth-presets-parity", level: "off", sinks: [] })),
  );
  app.use(
    "*",
    cors({
      origin,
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

async function nodeCall(app) {
  const response = await app.request(`http://127.0.0.1${route}`, {
    method: "POST",
    headers: { "content-type": "application/json", origin },
    body: "{}",
  });
  return {
    status: response.status,
    contentType: response.headers.get("content-type"),
    retryAfter: response.headers.get("retry-after"),
    cacheControl: response.headers.get("cache-control"),
    body: await response.text(),
  };
}

const actorSession = async () => ({ actor: JSON.parse(actorBody).actor, sessionId: "session-1" });

/** The exact body Node's real contract implementation writes for this procedure. */
async function nodeSuccessBody() {
  const response = await nodeCall(
    nodeApp({ requestSession: actorSession, handler: () => MCP_SOURCE_PRESETS }),
  );
  assert.equal(response.status, 200);
  return response.body;
}

const unauthorized = await nodeCall(
  nodeApp({
    requestSession: async () => null,
    handler: () => {
      throw new ORPCError("UNAUTHORIZED");
    },
  }),
);
// Node's session lookup fails outside oRPC, so Hono answers plain text for a sidecar/DB outage.
const outage = await nodeCall(
  nodeApp({
    requestSession: async () => {
      throw Object.assign(new Error("Can't reach database server at db:5432"), {
        code: "P1001",
      });
    },
    handler: () => MCP_SOURCE_PRESETS,
  }),
);
const internal = await nodeCall(
  nodeApp({
    requestSession: actorSession,
    handler: () => {
      throw new Error("synthetic failure");
    },
  }),
);

test("the Rust fixture is Node's exact source-presets envelope", async () => {
  const fixture = readFileSync(fixturePath, "utf8");
  assert.equal(fixture, await nodeSuccessBody());
  assert.equal(fixture, JSON.stringify({ json: MCP_SOURCE_PRESETS }));
});

function deferredReply(status, body, headers = {}, delay = 0) {
  return { status, body, headers, delay };
}

async function startStub() {
  let current = deferredReply(200, actorBody, {
    "x-rakazo-build": "20261022093015",
    "set-cookie": ["session_token=one; Path=/; HttpOnly", "session_data=two; Path=/; HttpOnly"],
  });
  const seen = [];
  const server = http.createServer((request, response) => {
    const chunks = [];
    request.on("data", (chunk) => chunks.push(chunk));
    request.on("end", () => {
      seen.push({
        method: request.method,
        url: request.url,
        headers: request.headers,
        body: Buffer.concat(chunks),
      });
      const reply = current;
      setTimeout(() => {
        response.writeHead(reply.status, reply.headers);
        response.end(reply.body);
      }, reply.delay);
    });
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const { port } = server.address();
  return {
    url: `http://127.0.0.1:${port}`,
    seen,
    set(reply) {
      current = reply;
    },
    close() {
      server.closeAllConnections();
      return new Promise((resolve) => server.close(resolve));
    },
  };
}

function binaryPath() {
  if (process.env.API_HEALTH_BIN) return process.env.API_HEALTH_BIN;
  const name = process.platform === "win32" ? "rakazo-api-health.exe" : "rakazo-api-health";
  return path.join(root, "rust/api/target/release", name);
}

async function startRust(internal) {
  const binary = binaryPath();
  assert.ok(
    existsSync(binary),
    `build the Rust service first: cargo build --manifest-path rust/api/Cargo.toml --release`,
  );
  const env = { ...process.env };
  delete env.RAKAZO_API_LISTEN;
  delete env.RAKAZO_API_DB_POOL_MAX;
  delete env.RAKAZO_AUTH_SIDECAR_TOKEN;
  delete env.WEB_ORIGIN;
  delete env.MAX_UPLOAD_SIZE_MB;
  env.RAKAZO_API_LISTEN = "127.0.0.1:0";
  env.RAKAZO_API_INTERNAL_URL = internal;
  env.RAKAZO_AUTH_SIDECAR_TOKEN = token;
  env.WEB_ORIGIN = origin;
  env.MAX_UPLOAD_SIZE_MB = "10";
  // The health and claims routes are unused here, but startup still reads a valid URL. The lazy
  // pool never dials it, so no PostgreSQL is required.
  env.DATABASE_URL = "postgres://synthetic:synthetic@127.0.0.1:1/synthetic";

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
      const address = JSON.parse(line).address;
      listening.resolve(`http://${address}`);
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

function request(baseUrl, { method = "POST", requestPath = route, headers = {}, body } = {}) {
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

function assertJson(reply, status, expected) {
  assert.equal(reply.status, status);
  assert.equal(reply.headers["content-type"], "application/json");
  assert.equal(reply.headers["cache-control"], "no-store");
  assert.equal(reply.body.toString("utf8"), expected);
}

/** Node's Hono answer when the session lookup fails outside oRPC. */
function assertTextOutage(reply, expected) {
  assert.equal(reply.status, expected.status);
  assert.equal(reply.headers["content-type"], expected.contentType);
  assert.equal(reply.headers["cache-control"], "no-store");
  assert.equal(reply.headers["retry-after"], expected.retryAfter);
  assert.equal(reply.body.toString("utf8"), expected.body);
}

test("Rust serves Node's exact success bytes and refusal envelopes", {
  timeout: 60_000,
}, async (t) => {
  const stub = await startStub();
  const rust = await startRust(stub.url);
  t.after(async () => {
    await rust.close();
    await stub.close();
  });

  const fixture = readFileSync(fixturePath, "utf8");
  const actor = await request(rust.url, {
    headers: { origin, cookie: "session_token=synthetic", "x-rakazo-space-id": "space-1" },
  });
  assert.equal(actor.status, 200);
  assert.equal(actor.headers["content-type"], "application/json");
  assert.equal(actor.headers["cache-control"], "no-store");
  assert.equal(actor.headers["access-control-allow-origin"], origin);
  assert.equal(actor.headers["x-rakazo-build"], "20261022093015");
  assert.deepEqual(actor.headers["set-cookie"], [
    "session_token=one; Path=/; HttpOnly",
    "session_data=two; Path=/; HttpOnly",
  ]);
  assert.equal(actor.body.toString("utf8"), fixture);

  const sidecarRequest = stub.seen.at(-1);
  assert.equal(sidecarRequest.method, "POST");
  assert.equal(sidecarRequest.url, "/internal/auth/session");
  assert.equal(sidecarRequest.headers["x-rakazo-sidecar-token"], token);
  assert.equal(sidecarRequest.headers["content-length"], "0");
  assert.equal(sidecarRequest.body.length, 0);
  assert.equal(sidecarRequest.headers.forwarded, undefined);
  assert.equal(sidecarRequest.headers["x-forwarded-for"], undefined);

  stub.set(deferredReply(200, '{"actor":null}'));
  const anonymous = await request(rust.url, { headers: { origin } });
  assertJson(anonymous, unauthorized.status, unauthorized.body);
  assert.equal(anonymous.headers["access-control-allow-origin"], origin);

  stub.set(deferredReply(403, '{"refusal":"origin"}'));
  const refusedOrigin = await request(rust.url, { headers: { origin } });
  assertJson(refusedOrigin, 403, nodeOriginRefusedBody);

  stub.set(
    deferredReply(426, '{"refusal":"client_update"}', {
      "x-rakazo-build": "20261022093015",
    }),
  );
  const update = await request(rust.url, { headers: { origin, "x-rakazo-client-build": "web/1" } });
  assertJson(update, 426, nodeUpdateRequiredBody);
  assert.equal(update.headers["x-rakazo-build"], "20261022093015");

  stub.set(deferredReply(500, '{"refusal":"error"}'));
  const failed = await request(rust.url, { headers: { origin } });
  assertJson(failed, internal.status, internal.body);

  stub.set(deferredReply(503, '{"refusal":"outage"}', { "retry-after": "5" }));
  const unavailable = await request(rust.url, { headers: { origin } });
  assertTextOutage(unavailable, outage);

  stub.set(deferredReply(200, "not json"));
  const malformed = await request(rust.url, { headers: { origin } });
  assertTextOutage(malformed, outage);

  stub.set(deferredReply(200, "x".repeat(70 * 1024)));
  const oversized = await request(rust.url, { headers: { origin } });
  assertTextOutage(oversized, outage);

  stub.set(deferredReply(200, actorBody));
  const tooLarge = await request(rust.url, {
    headers: { origin, "content-length": "17000000" },
  });
  assertJson(tooLarge, 413, nodeTooLargeBody);

  const unknownPath = await request(rust.url, { requestPath: "/rpc/capabilities/sourcePreset" });
  assert.equal(unknownPath.status, 404);
  const unknownMethod = await request(rust.url, { method: "GET" });
  assert.equal(unknownMethod.status, 404);

  await stub.close();
  const refused = await request(rust.url, { headers: { origin } });
  assertTextOutage(refused, outage);

  for (const reply of [
    actor,
    anonymous,
    refusedOrigin,
    update,
    failed,
    unavailable,
    malformed,
    oversized,
    tooLarge,
    refused,
  ]) {
    assert.equal(reply.body.toString("utf8").includes(token), false);
  }
});

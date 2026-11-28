// Local parity between Node's health routes and the Rust `rakazo-api-health` service.
//
// Runs only when HEALTH_PARITY=1 and DATABASE_URL point at a disposable local PostgreSQL database.
// It starts the real Node `healthRoutes` with a stub secret-store and database function, starts the
// release Rust binary against the same database and Node's private health endpoint, and compares
// status, content type and body bytes for both endpoints and every readiness state.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { existsSync } from "node:fs";
import http from "node:http";
import { createRequire } from "node:module";
import path from "node:path";
import readline from "node:readline";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const requireFromApi = createRequire(new URL("../../apps/api/package.json", import.meta.url));
const { serve } = requireFromApi("@hono/node-server");
const { healthRoutes } = await import("../../apps/api/src/http/health.ts");

// Port 1 is outside the ephemeral range, so the operating system cannot hand it to another server.
const CLOSED_DATABASE = "postgres://synthetic:synthetic@127.0.0.1:1/synthetic";

const databaseUrl = process.env.DATABASE_URL;
const skip =
  process.env.HEALTH_PARITY !== "1"
    ? "set HEALTH_PARITY=1 and DATABASE_URL to run the local PostgreSQL parity proof"
    : !databaseUrl
      ? "DATABASE_URL must point at a disposable local PostgreSQL database"
      : localDatabase(databaseUrl)
        ? false
        : "DATABASE_URL must point at localhost, 127.0.0.1 or ::1";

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

async function startNodeHealth({ degraded, database }) {
  const app = healthRoutes(() => ({ degraded }), database);
  const server = serve({ fetch: app.fetch, port: 0, hostname: "127.0.0.1" });
  await once(server, "listening");
  const { port } = server.address();
  return {
    url: `http://127.0.0.1:${port}`,
    async close() {
      server.closeAllConnections();
      await new Promise((resolve) => server.close(resolve));
    },
  };
}

function binaryPath() {
  if (process.env.API_HEALTH_BIN) return process.env.API_HEALTH_BIN;
  const name = process.platform === "win32" ? "rakazo-api-health.exe" : "rakazo-api-health";
  return path.join(root, "rust/api/target/release", name);
}

async function startRustHealth({ database, internal }) {
  const binary = binaryPath();
  assert.ok(
    existsSync(binary),
    `build the Rust service first: cargo build --manifest-path rust/api/Cargo.toml --release`,
  );
  const env = { ...process.env };
  delete env.RAKAZO_API_LISTEN;
  delete env.RAKAZO_API_DB_POOL_MAX;
  env.RAKAZO_API_LISTEN = "127.0.0.1:0";
  env.RAKAZO_API_INTERNAL_URL = internal;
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

function request(baseUrl, method, requestPath) {
  return new Promise((resolve, reject) => {
    const request = http.request(new URL(requestPath, baseUrl), { method }, (response) => {
      const chunks = [];
      response.on("data", (chunk) => chunks.push(chunk));
      response.on("end", () =>
        resolve({
          status: response.statusCode,
          headers: response.headers,
          body: Buffer.concat(chunks),
        }),
      );
    });
    request.on("error", reject);
    request.end();
  });
}

function assertJson(rust, node, expected) {
  assert.equal(rust.status, node.status);
  assert.equal(rust.headers["content-type"], node.headers["content-type"]);
  assert.equal(rust.headers["content-type"], "application/json");
  assert.deepEqual(rust.body, node.body);
  assert.equal(rust.body.toString("utf8"), expected);
}

async function compareEndpoint(rustUrl, nodeUrl, method, requestPath, expected) {
  const [rust, node] = await Promise.all([
    request(rustUrl, method, requestPath),
    request(nodeUrl, method, requestPath),
  ]);
  if (method === "HEAD") {
    assert.equal(rust.status, node.status);
    assert.equal(rust.headers["content-type"], node.headers["content-type"]);
    assert.equal(rust.body.length, 0);
    assert.equal(node.body.length, 0);
    return;
  }
  assertJson(rust, node, expected);
}

async function compareHealthy(rustUrl, nodeUrl) {
  await compareEndpoint(rustUrl, nodeUrl, "GET", "/health", '{"ok":true}');
  await compareEndpoint(rustUrl, nodeUrl, "HEAD", "/health");
  await compareEndpoint(rustUrl, nodeUrl, "GET", "/health?x=1", '{"ok":true}');
  await compareEndpoint(rustUrl, nodeUrl, "GET", "/ready", '{"ok":true,"degraded":false}');
  await compareEndpoint(rustUrl, nodeUrl, "HEAD", "/ready");
  for (const [method, requestPath] of [
    ["GET", "/nope"],
    ["GET", "/health/"],
    ["POST", "/health"],
    ["OPTIONS", "/health"],
  ]) {
    const [rust, node] = await Promise.all([
      request(rustUrl, method, requestPath),
      request(nodeUrl, method, requestPath),
    ]);
    assert.equal(rust.status, 404, `${method} ${requestPath} on Rust`);
    assert.equal(node.status, 404, `${method} ${requestPath} on Node`);
  }
}

test("healthy and degraded readiness match Node byte for byte", {
  skip,
  timeout: 60_000,
}, async (t) => {
  const healthyNode = await startNodeHealth({ degraded: false, database: async () => ({}) });
  const healthyRust = await startRustHealth({ database: databaseUrl, internal: healthyNode.url });
  t.after(async () => {
    await healthyRust.close();
    await healthyNode.close();
  });
  await compareHealthy(healthyRust.url, healthyNode.url);

  const degradedNode = await startNodeHealth({ degraded: true, database: async () => ({}) });
  const degradedRust = await startRustHealth({
    database: databaseUrl,
    internal: degradedNode.url,
  });
  t.after(async () => {
    await degradedRust.close();
    await degradedNode.close();
  });
  await compareEndpoint(
    degradedRust.url,
    degradedNode.url,
    "GET",
    "/ready",
    '{"ok":false,"degraded":true}',
  );
  await compareEndpoint(degradedRust.url, degradedNode.url, "HEAD", "/ready");
  await compareEndpoint(degradedRust.url, degradedNode.url, "GET", "/health", '{"ok":true}');
});

test("an unreachable database matches Node", {
  skip,
  timeout: 60_000,
}, async (t) => {
  const node = await startNodeHealth({
    degraded: false,
    database: async () => {
      throw new Error("synthetic connection refused");
    },
  });
  const rust = await startRustHealth({ database: CLOSED_DATABASE, internal: node.url });
  t.after(async () => {
    await rust.close();
    await node.close();
  });

  await compareEndpoint(
    rust.url,
    node.url,
    "GET",
    "/ready",
    '{"ok":false,"degraded":false,"database":"unreachable"}',
  );
  await compareEndpoint(rust.url, node.url, "HEAD", "/ready");
  await compareEndpoint(rust.url, node.url, "GET", "/health", '{"ok":true}');
});

test("degraded and an unreachable database match Node together", {
  skip,
  timeout: 60_000,
}, async (t) => {
  const node = await startNodeHealth({
    degraded: true,
    database: async () => {
      throw new Error("synthetic connection refused");
    },
  });
  const rust = await startRustHealth({ database: CLOSED_DATABASE, internal: node.url });
  t.after(async () => {
    await rust.close();
    await node.close();
  });

  await compareEndpoint(
    rust.url,
    node.url,
    "GET",
    "/ready",
    '{"ok":false,"degraded":true,"database":"unreachable"}',
  );
  await compareEndpoint(rust.url, node.url, "HEAD", "/ready");
});

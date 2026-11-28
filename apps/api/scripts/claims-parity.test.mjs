// Local parity between Node's `approvedIntegrationClaims` and the Rust
// `GET /api/v1/integration-claims` route.
//
// Runs only when CLAIMS_PARITY=1 and DATABASE_URL point at a disposable local PostgreSQL database
// whose migrations have run. It seeds synthetic rows in one unique batch, compares the real Node
// projection with the Rust service byte for byte (including the null-reviewedAt order), and then
// removes only those rows.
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
const skip =
  process.env.CLAIMS_PARITY !== "1"
    ? "set CLAIMS_PARITY=1 and DATABASE_URL to run the local PostgreSQL claims parity proof"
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

function binaryPath() {
  if (process.env.API_HEALTH_BIN) return process.env.API_HEALTH_BIN;
  const name = process.platform === "win32" ? "rakazo-api-health.exe" : "rakazo-api-health";
  return path.join(root, "rust/api/target/release", name);
}

async function startRustClaims(database) {
  const binary = binaryPath();
  assert.ok(
    existsSync(binary),
    `build the Rust service first: cargo build --manifest-path rust/api/Cargo.toml --release`,
  );
  const env = { ...process.env };
  delete env.RAKAZO_API_LISTEN;
  delete env.RAKAZO_API_DB_POOL_MAX;
  env.RAKAZO_API_LISTEN = "127.0.0.1:0";
  env.RAKAZO_API_INTERNAL_URL = "http://127.0.0.1:1";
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

test("approved integration claims match Node byte for byte", {
  skip,
  timeout: 60_000,
}, async (t) => {
  const { approvedIntegrationClaims } = await import("../src/integrations/plugin-submissions.ts");
  const { createDb } = await import("@rakazo/db");
  const { prisma, pool } = createDb(databaseUrl, {
    poolMax: 1,
    applicationName: "claims-parity",
  });
  const rust = await startRustClaims(databaseUrl);
  const stamp = `${process.pid}-${Date.now().toString(36)}`;
  const prefix = `claims-parity-${stamp}`;
  const claim = (name) => `${prefix}-${name}`;
  const ids = [];
  const row = (name, values) => {
    const id = `${prefix}-${name}`;
    ids.push(id);
    return {
      id,
      email: "claims-parity@rakazo.test",
      name: "Claims Parity",
      description: "Synthetic integration-claims parity row.",
      updatedAt: new Date("2026-01-01T00:00:00Z"),
      status: "approved",
      claim: null,
      website: null,
      reviewedAt: null,
      ...values,
    };
  };

  t.after(async () => {
    try {
      await prisma.pluginSubmission.deleteMany({ where: { id: { in: ids } } });
    } finally {
      await rust.close();
      await pool.end();
    }
  });

  await prisma.pluginSubmission.createMany({
    data: [
      row("pending", {
        status: "pending",
        claim: claim("pending"),
        website: "https://pending.rakazo.test",
        reviewedAt: new Date("2026-01-05T00:00:00Z"),
      }),
      row("duplicate-old", {
        claim: claim("duplicate"),
        website: "https://old.rakazo.test",
        reviewedAt: new Date("2026-01-01T00:00:00Z"),
      }),
      row("duplicate-new", {
        claim: claim("duplicate"),
        website: "https://new.rakazo.test",
        reviewedAt: new Date("2026-01-02T00:00:00Z"),
      }),
      row("null-website", {
        claim: claim("null-website"),
        website: null,
        reviewedAt: new Date("2026-01-03T00:00:00Z"),
      }),
      row("empty-website", {
        claim: claim("empty-website"),
        website: "",
        reviewedAt: new Date("2026-01-03T00:00:00Z"),
      }),
      row("no-claim", {
        claim: null,
        website: "https://no-claim.rakazo.test",
        reviewedAt: new Date("2026-01-04T00:00:00Z"),
      }),
      row("empty-claim", {
        claim: "",
        website: "https://empty-claim.rakazo.test",
        reviewedAt: new Date("2026-01-04T00:00:00Z"),
      }),
      // PostgreSQL's `ORDER BY ... DESC` puts nulls first, which is what Prisma emits. Node's
      // answer decides which website this claim publishes; Rust must produce the same bytes.
      row("null-order-null", {
        claim: claim("null-order"),
        website: "https://null-order-null.rakazo.test",
        reviewedAt: null,
      }),
      row("null-order-dated", {
        claim: claim("null-order"),
        website: "https://null-order-dated.rakazo.test",
        reviewedAt: new Date("2026-01-01T00:00:00Z"),
      }),
    ],
  });

  const expected = await approvedIntegrationClaims(prisma);
  const expectedBody = JSON.stringify({ claims: expected });
  const bySlug = new Map(expected.map((entry) => [entry.slug, entry.website]));

  assert.equal(bySlug.get(claim("duplicate")), "https://new.rakazo.test");
  assert.equal(bySlug.has(claim("pending")), false);
  assert.equal(bySlug.has(claim("null-website")), false);
  assert.equal(bySlug.has(claim("empty-website")), false);
  assert.equal(bySlug.has(claim("no-claim")), false);
  assert.equal(bySlug.has(claim("empty-claim")), false);
  assert.ok(
    bySlug.get(claim("null-order")) === "https://null-order-null.rakazo.test" ||
      bySlug.get(claim("null-order")) === "https://null-order-dated.rakazo.test",
    "the null-reviewedAt claim did not resolve to one of its rows",
  );

  const got = await request(rust.url, "GET", "/api/v1/integration-claims");
  assert.equal(got.status, 200);
  assert.equal(got.headers["content-type"], "application/json");
  assert.equal(got.headers["cache-control"], "public, max-age=300");
  assert.equal(got.body.toString("utf8"), expectedBody);

  const head = await request(rust.url, "HEAD", "/api/v1/integration-claims");
  assert.equal(head.status, 200);
  assert.equal(head.headers["content-type"], "application/json");
  assert.equal(head.headers["cache-control"], "public, max-age=300");
  assert.equal(head.body.length, 0);

  const rejected = await request(rust.url, "POST", "/api/v1/integration-claims");
  assert.equal(rejected.status, 404);
});

test("a database outage matches Node's 503", {
  skip,
  timeout: 30_000,
}, async (t) => {
  // Port 1 is outside the ephemeral range, so the OS cannot hand it to another server.
  const rust = await startRustClaims("postgres://synthetic:synthetic@127.0.0.1:1/synthetic");
  t.after(async () => {
    await rust.close();
  });

  const got = await request(rust.url, "GET", "/api/v1/integration-claims");
  assert.equal(got.status, 503);
  assert.equal(got.headers["content-type"], "text/plain; charset=UTF-8");
  assert.equal(got.headers["retry-after"], "5");
  assert.equal(got.body.toString("utf8"), "Service Unavailable");

  const head = await request(rust.url, "HEAD", "/api/v1/integration-claims");
  assert.equal(head.status, 503);
  assert.equal(head.headers["retry-after"], "5");
  assert.equal(head.body.length, 0);
});

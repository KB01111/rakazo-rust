// Opt-in production edge deploy gate. Run it from the deployment's own network, for example:
//
//   docker compose --env-file .env \
//     -f infra/compose/docker-compose.prod.yml \
//     -f infra/compose/docker-compose.prod.edge.yml \
//     exec -T api env \
//       EDGE_GATE_PUBLIC_URL=https://app.example.com \
//       EDGE_GATE_NODE_URL=http://127.0.0.1:3100 \
//       EDGE_GATE_ORIGIN=https://app.example.com \
//       node /app/scripts/deploy/edge-production-gate.mjs
//
// It compares the public Caddy answer with the direct Node answer for every exact Rust-owned
// target, every Node fallback form, and /internal/*. It needs no session: the authenticated 200s
// stay topology-proven. `EDGE_GATE_EXPECT=node` proves the stopped-edge fallback; the default is
// `rust`. `EDGE_GATE_EXPECTED_BUILD` optionally pins the deployed web build.
//
// The table goes to stderr and a public-safe JSON summary to stdout. Any mismatch exits nonzero.

import { request as httpRequest } from "node:http";

const PUBLIC_BASE = normalizeBase(process.env.EDGE_GATE_PUBLIC_URL ?? "http://caddy-edge:8080");
const NODE_BASE = normalizeBase(process.env.EDGE_GATE_NODE_URL ?? "http://api:3100");
const configuredOrigin =
  process.env.EDGE_GATE_ORIGIN ?? process.env.BETTER_AUTH_URL ?? process.env.WEB_ORIGIN;
if (!configuredOrigin) {
  throw new Error("EDGE_GATE_ORIGIN, BETTER_AUTH_URL, or WEB_ORIGIN is required");
}
const ORIGIN = new URL(configuredOrigin).origin;
const EXPECT = process.env.EDGE_GATE_EXPECT === "node" ? "node" : "rust";
const EXPECTED_BUILD = process.env.EDGE_GATE_EXPECTED_BUILD || undefined;
const UNTRUSTED_ORIGIN = "https://untrusted.example.test";
const PROBE_COOKIE = "rakazo_gate_probe=synthetic";

const EXACT_READS = [
  ["GET", "/health"],
  ["HEAD", "/health"],
  ["GET", "/api/v1/integration-claims"],
  ["HEAD", "/api/v1/integration-claims"],
];

const EXACT_RPC = [
  "/rpc/capabilities/sourcePresets",
  "/rpc/availability/items",
  "/rpc/availability/set",
  "/rpc/availability/chooseForSpace",
];

// Every form here must stay on Node. The trailing-slash and encoded cases use the /api and /rpc
// prefixes, which Caddyfile.prod already sends to the API; /health/ is web-owned today and is not
// part of this comparison.
const NODE_FALLBACKS = [
  ["GET", "/health?x=1"],
  ["GET", "/HEALTH"],
  ["GET", "/%68ealth"],
  ["GET", "/api/v1/integration-claims/"],
  ["GET", "/api/v1/integration-claims?x=1"],
  ["GET", "/API/v1/integration-claims"],
  ["GET", "/api/v1/integration%2Dclaims"],
  ["GET", "/%61pi/v1/integration-claims"],
  ["GET", "/rpc/capabilities/sourcePresets"],
  ["OPTIONS", "/rpc/capabilities/sourcePresets"],
  ["POST", "/rpc/capabilities/sourcePresets/"],
  ["POST", "/rpc/capabilities/sourcePresets?x=1"],
  ["POST", "/RPC/capabilities/sourcePresets"],
  ["POST", "/rpc/capabilities/source%50resets"],
  ["GET", "/rpc/availability/items"],
  ["POST", "/rpc/availability/items/"],
  ["POST", "/rpc/availability/items?x=1"],
  ["POST", "/rpc/availability/SET"],
  ["GET", "/rpc/availability/set"],
  ["POST", "/rpc/availability/set?x=1"],
  ["POST", "/rpc/availability/chooseForSpace/"],
  ["POST", "/rpc/availability/CHOOSEFORSPACE?x=1"],
];

const rows = [];

function normalizeBase(value) {
  const trimmed = value.replace(/\/+$/, "");
  if (!/^https?:\/\//.test(trimmed)) throw new Error(`base URL must be http(s): ${value}`);
  return trimmed;
}

async function fetchResponse(base, method, target, init = {}) {
  const response = await fetch(`${base}${target}`, {
    method,
    headers: { origin: ORIGIN, ...init.headers },
    body: init.body,
    redirect: "manual",
  });
  const body = Buffer.from(await response.arrayBuffer());
  return { status: response.status, headers: response.headers, body };
}

function rawGet(url) {
  return new Promise((resolve, reject) => {
    const request = httpRequest(url, { method: "GET" }, (response) => {
      const chunks = [];
      response.on("data", (chunk) => chunks.push(chunk));
      response.on("end", () =>
        resolve({
          status: response.statusCode ?? 0,
          body: Buffer.concat(chunks).toString("utf8"),
        }),
      );
    });
    request.on("error", reject);
    request.setTimeout(5_000, () => request.destroy(new Error("direct health timed out")));
    request.end();
  });
}

const header = (response, name) => response.headers.get(name);
const cache = (response) => header(response, "cache-control");
const allowOrigin = (response) => header(response, "access-control-allow-origin");
const credentials = (response) => header(response, "access-control-allow-credentials");
const expose = (response) => header(response, "access-control-expose-headers");
const build = (response) => header(response, "x-rakazo-build");

function compareBasics(problems, publicResponse, nodeResponse) {
  if (publicResponse.status !== nodeResponse.status) {
    problems.push(`status ${publicResponse.status} != Node ${nodeResponse.status}`);
  }
  if (!publicResponse.body.equals(nodeResponse.body)) {
    problems.push("body differs from Node");
  }
  if (header(publicResponse, "content-type") !== header(nodeResponse, "content-type")) {
    problems.push(
      `content-type ${header(publicResponse, "content-type")} != Node ${header(nodeResponse, "content-type")}`,
    );
  }
  if (cache(publicResponse) !== cache(nodeResponse)) {
    problems.push(`cache-control ${cache(publicResponse)} != Node ${cache(nodeResponse)}`);
  }
}

function compareNodeOwnership(problems, publicResponse, nodeResponse) {
  if (allowOrigin(nodeResponse) !== ORIGIN) {
    problems.push(`direct Node allow-origin is ${allowOrigin(nodeResponse)}, not ${ORIGIN}`);
  }
  if (allowOrigin(publicResponse) !== allowOrigin(nodeResponse)) {
    problems.push(
      `allow-origin ${allowOrigin(publicResponse)} != Node ${allowOrigin(nodeResponse)}`,
    );
  }
  if (credentials(publicResponse) !== credentials(nodeResponse)) {
    problems.push(
      `allow-credentials ${credentials(publicResponse)} != Node ${credentials(nodeResponse)}`,
    );
  }
  const nodeExpose = expose(nodeResponse) ?? "";
  if (!nodeExpose.includes("x-voice-id")) {
    problems.push(
      `direct Node expose header is ${nodeExpose || "absent"}, so Node ownership is unproven`,
    );
  }
  if (expose(publicResponse) !== expose(nodeResponse)) {
    problems.push(`expose ${expose(publicResponse)} != Node ${expose(nodeResponse)}`);
  }
  if (build(publicResponse) !== build(nodeResponse)) {
    problems.push(`build ${build(publicResponse)} != Node ${build(nodeResponse)}`);
  }
}

function compareRustOwnership(problems, publicResponse, nodeResponse, options) {
  if (options.rustCors === "absent") {
    if (allowOrigin(publicResponse) !== null) {
      problems.push(`Rust target carries Node CORS ${allowOrigin(publicResponse)}`);
    }
  } else if (allowOrigin(publicResponse) !== ORIGIN) {
    problems.push(`Rust allow-origin is ${allowOrigin(publicResponse)}, not ${ORIGIN}`);
  }
  if (options.rustCors === "present" && credentials(publicResponse) !== "true") {
    problems.push(`Rust allow-credentials is ${credentials(publicResponse)}, not true`);
  }
  const publicExpose = expose(publicResponse) ?? "";
  if (publicExpose.includes("x-voice-id")) {
    problems.push("Rust target exposes Node's x-voice-id");
  }
  if (options.rustExpose === "absent" && expose(publicResponse) !== null) {
    problems.push(`Rust read target has expose ${publicExpose}`);
  }
  if (options.rustExpose === "build" && expose(publicResponse) !== "x-rakazo-build") {
    problems.push(`Rust RPC expose is ${publicExpose || "absent"}, not x-rakazo-build`);
  }
  const nodeExpose = expose(nodeResponse) ?? "";
  if (!nodeExpose.includes("x-voice-id")) {
    problems.push(
      `direct Node expose header is ${nodeExpose || "absent"}, so Node parity is unproven`,
    );
  }
  if (allowOrigin(nodeResponse) !== ORIGIN) {
    problems.push(`direct Node allow-origin is ${allowOrigin(nodeResponse)}, not ${ORIGIN}`);
  }
  if (options.compareBuild && build(publicResponse) !== build(nodeResponse)) {
    problems.push(`build ${build(publicResponse)} != Node ${build(nodeResponse)}`);
  }
  if (EXPECTED_BUILD) {
    if (build(nodeResponse) !== EXPECTED_BUILD) {
      problems.push(`direct Node build is ${build(nodeResponse)}, expected ${EXPECTED_BUILD}`);
    }
    if (options.compareBuild && build(publicResponse) !== EXPECTED_BUILD) {
      problems.push(`public build is ${build(publicResponse)}, expected ${EXPECTED_BUILD}`);
    }
  }
}

async function compareExact(method, target, init, options) {
  const expectedOwner = EXPECT;
  const problems = [];
  try {
    const [publicResponse, nodeResponse] = await Promise.all([
      fetchResponse(PUBLIC_BASE, method, target, init),
      fetchResponse(NODE_BASE, method, target, init),
    ]);
    compareBasics(problems, publicResponse, nodeResponse);
    if (expectedOwner === "rust")
      compareRustOwnership(problems, publicResponse, nodeResponse, options);
    else compareNodeOwnership(problems, publicResponse, nodeResponse);
    rows.push({
      check: `${method} ${target}`,
      expectedOwner,
      owner: problems.length === 0 ? expectedOwner : "unexpected",
      status: publicResponse.status,
      ok: problems.length === 0,
      problems,
    });
  } catch (error) {
    rows.push({
      check: `${method} ${target}`,
      expectedOwner,
      owner: "unreachable",
      status: 0,
      ok: false,
      problems: [error instanceof Error ? error.message : String(error)],
    });
  }
}

async function compareNodeFallback(method, target, body) {
  const init = body === undefined ? {} : { body, headers: { "content-type": "application/json" } };
  const problems = [];
  try {
    const [publicResponse, nodeResponse] = await Promise.all([
      fetchResponse(PUBLIC_BASE, method, target, init),
      fetchResponse(NODE_BASE, method, target, init),
    ]);
    compareBasics(problems, publicResponse, nodeResponse);
    compareNodeOwnership(problems, publicResponse, nodeResponse);
    rows.push({
      check: `${method} ${target}`,
      expectedOwner: "node",
      owner: problems.length === 0 ? "node" : "unexpected",
      status: publicResponse.status,
      ok: problems.length === 0,
      problems,
    });
  } catch (error) {
    rows.push({
      check: `${method} ${target}`,
      expectedOwner: "node",
      owner: "unreachable",
      status: 0,
      ok: false,
      problems: [error instanceof Error ? error.message : String(error)],
    });
  }
}

async function compareUntrustedOrigin(target) {
  const init = {
    body: "{}",
    headers: { "content-type": "application/json", origin: UNTRUSTED_ORIGIN, cookie: PROBE_COOKIE },
  };
  const expectedOwner = EXPECT;
  const problems = [];
  try {
    const [publicResponse, nodeResponse] = await Promise.all([
      fetchResponse(PUBLIC_BASE, "POST", target, init),
      fetchResponse(NODE_BASE, "POST", target, init),
    ]);
    compareBasics(problems, publicResponse, nodeResponse);
    if (allowOrigin(publicResponse) !== allowOrigin(nodeResponse)) {
      problems.push(
        `allow-origin ${allowOrigin(publicResponse)} != Node ${allowOrigin(nodeResponse)}`,
      );
    }
    if (expectedOwner === "rust") {
      const publicExpose = expose(publicResponse) ?? "";
      if (publicExpose.includes("x-voice-id")) {
        problems.push("untrusted 403 exposes Node's x-voice-id");
      }
      if (publicExpose !== "x-rakazo-build") {
        problems.push(`untrusted 403 expose is ${publicExpose || "absent"}, not x-rakazo-build`);
      }
    } else if (expose(publicResponse) !== expose(nodeResponse)) {
      problems.push(
        `untrusted 403 expose ${expose(publicResponse)} != Node ${expose(nodeResponse)}`,
      );
    }
    if (publicResponse.status !== 403) {
      problems.push(`untrusted Origin answered ${publicResponse.status}, expected 403`);
    }
    rows.push({
      check: `POST ${target} (untrusted Origin)`,
      expectedOwner,
      owner: problems.length === 0 ? expectedOwner : "unexpected",
      status: publicResponse.status,
      ok: problems.length === 0,
      problems,
    });
  } catch (error) {
    rows.push({
      check: `POST ${target} (untrusted Origin)`,
      expectedOwner,
      owner: "unreachable",
      status: 0,
      ok: false,
      problems: [error instanceof Error ? error.message : String(error)],
    });
  }
}

async function compareInternal() {
  const problems = [];
  for (const target of ["/internal/health", "/%69nternal/health"]) {
    try {
      const response = await fetchResponse(PUBLIC_BASE, "GET", target, {
        headers: { accept: "application/json" },
      });
      if (response.status !== 404) {
        problems.push(`${target} answered ${response.status}, expected 404`);
      }
    } catch (error) {
      problems.push(`${target}: ${error instanceof Error ? error.message : String(error)}`);
    }
  }
  try {
    const direct = await rawGet(`${NODE_BASE}/internal/health`);
    let parsed;
    try {
      parsed = JSON.parse(direct.body);
    } catch {
      parsed = undefined;
    }
    if (direct.status !== 200 || parsed?.ok !== true) {
      problems.push(`direct Node /internal/health answered ${direct.status}, expected 200`);
    }
  } catch (error) {
    problems.push(
      `direct Node /internal/health: ${error instanceof Error ? error.message : String(error)}`,
    );
  }
  rows.push({
    check: "GET /internal/* (denied publicly)",
    expectedOwner: "denied",
    owner: problems.length === 0 ? "denied" : "unexpected",
    status: problems.length === 0 ? 404 : 0,
    ok: problems.length === 0,
    problems,
  });
}

async function main() {
  for (const [method, target] of EXACT_READS) {
    await compareExact(
      method,
      target,
      {},
      {
        rustCors: "absent",
        rustExpose: "absent",
        compareBuild: false,
      },
    );
  }
  for (const target of EXACT_RPC) {
    await compareExact(
      "POST",
      target,
      { body: "{}", headers: { "content-type": "application/json" } },
      {
        rustCors: "present",
        rustExpose: "build",
        compareBuild: true,
      },
    );
    await compareUntrustedOrigin(target);
  }
  for (const [method, target] of NODE_FALLBACKS) {
    const body = method === "POST" ? "{}" : undefined;
    await compareNodeFallback(method, target, body);
  }
  await compareInternal();

  const failed = rows.filter((row) => !row.ok);
  const width = Math.max(5, ...rows.map((row) => row.check.length));
  process.stderr.write(`${"CHECK".padEnd(width)}  EXPECT  OWNER       STATUS  RESULT\n`);
  for (const row of rows) {
    process.stderr.write(
      `${row.check.padEnd(width)}  ${row.expectedOwner.padEnd(6)}  ${row.owner.padEnd(10)}  ${String(row.status).padEnd(6)}  ${row.ok ? "ok" : `FAIL: ${row.problems.join("; ")}`}\n`,
    );
  }
  process.stderr.write(
    `\n${rows.length - failed.length}/${rows.length} checks passed (${EXPECT} expected)\n`,
  );

  const summary = {
    gate: "rust-edge-production",
    ok: failed.length === 0,
    expect: EXPECT,
    origin: ORIGIN,
    publicUrl: PUBLIC_BASE,
    nodeUrl: NODE_BASE,
    expectedBuild: EXPECTED_BUILD ?? null,
    summary: { checks: rows.length, passed: rows.length - failed.length, failed: failed.length },
    ownershipMarker:
      "Rust-owned targets omit Node's x-voice-id exposure; Node fallbacks keep Node's exact headers",
    rows,
  };
  process.stdout.write(`${JSON.stringify(summary, null, 2)}\n`);
  if (failed.length > 0) process.exitCode = 1;
}

try {
  await main();
} catch (error) {
  console.error(error instanceof Error ? (error.stack ?? error.message) : String(error));
  process.exit(1);
}

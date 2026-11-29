import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const read = (file) => readFileSync(path.join(root, file), "utf8");
const EXACT_URIS = [
  "/health",
  "/api/v1/integration-claims",
  "/rpc/capabilities/sourcePresets",
  "/rpc/availability/items",
  "/rpc/availability/set",
  "/rpc/availability/chooseForSpace",
];

/** The service block for `name` in a Compose overlay, by its two-space indentation. */
function serviceBlock(source, name) {
  const start = source.indexOf(`\n  ${name}:\n`);
  assert.ok(start >= 0, `the overlay has no ${name} service`);
  const rest = source.slice(start + 1);
  const next = rest.search(/\n {2}[a-z][\w-]*:\n/);
  return next < 0 ? rest : rest.slice(0, next);
}

test("Caddyfile.edge owns only the six exact raw targets", () => {
  const config = read("infra/compose/Caddyfile.edge");
  const matcher = /^\t@rust `(.+)`$/m.exec(config)?.[1];
  assert.ok(matcher, "Caddyfile.edge must keep one named @rust expression matcher");
  for (const uri of EXACT_URIS) {
    assert.ok(matcher.includes(`"${uri}"`), uri);
  }
  assert.match(matcher, /\{method\} == "GET"/);
  assert.match(matcher, /\{method\} == "HEAD"/);
  assert.match(matcher, /\{method\} == "POST"/);
  assert.ok(!matcher.includes("/ready"), "/ready must stay Node-owned");
  assert.ok(!matcher.includes("/internal"), "/internal must stay denied");
  // The raw URI placeholder is what keeps queries, trailing slashes, encodings and mixed case off
  // the edge; the decoded `{path}` placeholder would overmatch all of them.
  assert.ok(matcher.includes("{uri}"));
  assert.ok(!matcher.includes("{path}"));
});

test("Caddyfile.edge keeps the production site block and a proved fallback", () => {
  const config = read("infra/compose/Caddyfile.edge");
  for (const line of [
    "import access_log",
    "encode zstd gzip",
    "import api",
    "reverse_proxy web:5173",
    "dynamic multi",
    "a edge 3100",
    "a api 3100",
    "refresh 1s",
    "lb_policy first",
    "lb_retries 2",
    "lb_try_duration 5s",
    "lb_try_interval 250ms",
    "fail_duration 2s",
    "header_up X-Forwarded-For {client_ip}",
  ]) {
    assert.ok(config.includes(line), `Caddyfile.edge is missing ${line}`);
  }
  assert.ok(!read("infra/compose/Caddyfile.prod").includes("@rust"));
  assert.ok(config.includes("Do not use this file as a drop-in replacement"));
});

test("the Cloudflare edge example keeps the CDN protections and the rust route", () => {
  const config = read("infra/compose/Caddyfile.cloudflare.edge.example");
  for (const line of [
    "trusted_proxies static",
    "client_ip_headers CF-Connecting-IP",
    "(cloudflare_only)",
    "import cloudflare_only",
    ":80 {",
    "dynamic multi",
    "a edge 3100",
    "a api 3100",
    "lb_policy first",
  ]) {
    assert.ok(config.includes(line), `the Cloudflare edge example is missing ${line}`);
  }
  assert.match(config, /^\t@rust `(.+)`$/m);
});

test("edge-prod.toml turns only the six routes on and leaves /ready off", () => {
  const config = read("infra/compose/edge-prod.toml");
  assert.match(config, /^node = "http:\/\/api:3100"$/m);
  assert.match(config, /^health = "http:\/\/api-health:3110"$/m);
  assert.match(config, /^"GET \/ready" = "off"$/m);
  const onRoutes = [
    ...config.matchAll(/^"([A-Z]+ [^"]+)" = \{ mode = "on", upstream = "health" \}$/gm),
  ];
  assert.deepEqual(onRoutes.map((match) => match[1]).sort(), [
    "GET /api/v1/integration-claims",
    "GET /health",
    "POST /rpc/availability/chooseForSpace",
    "POST /rpc/availability/items",
    "POST /rpc/availability/set",
    "POST /rpc/capabilities/sourcePresets",
  ]);
});

test("edge-prod-off.toml turns every route off with the same upstreams", () => {
  const config = read("infra/compose/edge-prod-off.toml");
  assert.match(config, /^node = "http:\/\/api:3100"$/m);
  assert.match(config, /^health = "http:\/\/api-health:3110"$/m);
  const routes = [...config.matchAll(/^"([A-Z]+ [^"]+)" = "off"$/gm)].map((match) => match[1]);
  assert.deepEqual(routes.sort(), [
    "GET /api/v1/integration-claims",
    "GET /health",
    "GET /ready",
    "POST /rpc/availability/chooseForSpace",
    "POST /rpc/availability/items",
    "POST /rpc/availability/set",
    "POST /rpc/capabilities/sourcePresets",
  ]);
  assert.ok(!config.includes('mode = "on"'));
});

test("the production overlay is opt-in, unprivileged, and swaps only the Caddyfile", () => {
  const overlay = read("infra/compose/docker-compose.prod.edge.yml");
  assert.ok(overlay.includes("Caddyfile.edge"));
  assert.ok(overlay.includes("RAKAZO_AUTH_SIDECAR_TOKEN"));
  assert.ok(overlay.includes("CADDYFILE_PATH"));
  const caddy = serviceBlock(overlay, "caddy");
  for (const guard of [
    "entrypoint:",
    "- /bin/sh",
    "- /etc/caddy-guard/entrypoint.sh",
    "command:",
    "- run",
    "- --config",
    "- /etc/caddy/Caddyfile",
    "- --adapter",
    "- caddyfile",
    "./edge-caddy-entrypoint.sh:/etc/caddy-guard/entrypoint.sh:ro",
    // biome-ignore lint/suspicious/noTemplateCurlyInString: literal Compose interpolation
    "CADDYFILE_PATH: ${CADDYFILE_PATH:-}",
    // biome-ignore lint/suspicious/noTemplateCurlyInString: literal Compose interpolation
    "EDGE_CADDYFILE_PATH: ${EDGE_CADDYFILE_PATH:-}",
  ]) {
    assert.ok(caddy.includes(guard), `the overlay is missing ${guard}`);
  }
  assert.ok(read("infra/compose/Caddyfile.edge").includes("Caddyfile.cloudflare.edge.example"));
  assert.ok(overlay.includes("TRUSTED_PROXIES: caddy,edge"));
  assert.ok(overlay.includes("edge-prod.toml"));
  assert.ok(overlay.includes("edge-prod-off.toml"));
  assert.ok(overlay.includes("ghcr.io/kb01111/rakazo/edge"));
  assert.ok(overlay.includes("ghcr.io/kb01111/rakazo/api-health"));
  assert.ok(
    overlay.includes(`RAKAZO_EDGE_ROUTES: \${RAKAZO_EDGE_ROUTES:-/etc/rakazo/edge-prod.toml}`),
  );
  for (const name of ["api-health", "edge"]) {
    const block = serviceBlock(overlay, name);
    for (const setting of [
      "read_only: true",
      "cap_drop:",
      "no-new-privileges:true",
      'user: "65532:65532"',
    ]) {
      assert.ok(block.includes(setting), `${name} is missing ${setting}`);
    }
    assert.ok(!/^\s+ports:/m.test(block), `${name} must not publish a port`);
    assert.ok(!/^\s+expose:/m.test(block), `${name} must not expose a port`);
  }
  const base = read("infra/compose/docker-compose.prod.yml");
  assert.ok(base.includes(`\${CADDYFILE_PATH:-./Caddyfile.prod}:/etc/caddy/Caddyfile:ro`));
  assert.ok(!base.includes("Caddyfile.edge"));
});

test("the edge Caddy entrypoint refuses a custom base Caddyfile without an edge copy", {
  skip: process.platform === "win32" ? "requires a POSIX shell" : false,
}, () => {
  const script = path.join(root, "infra/compose/edge-caddy-entrypoint.sh");
  const caddyArgs = ["run", "--config", "/etc/caddy/Caddyfile", "--adapter", "caddyfile"];
  const temp = mkdtempSync(path.join(tmpdir(), "rakazo-edge-caddy-"));
  const fakeCaddy = path.join(temp, "caddy");
  const config = path.join(temp, "Caddyfile");
  writeFileSync(fakeCaddy, '#!/bin/sh\nprintf "%s\\n" "$@"\n');
  writeFileSync(config, "");
  chmodSync(fakeCaddy, 0o755);
  const run = (env, args = caddyArgs) =>
    spawnSync("sh", [script, ...args], {
      encoding: "utf8",
      env: { ...process.env, CADDY_BIN: fakeCaddy, CADDY_CONFIG: config, ...env },
    });
  const assertCaddyArgs = (result) => {
    assert.equal(result.status, 0, result.stderr);
    assert.deepEqual(
      result.stdout.trim().split("\n").filter(Boolean),
      caddyArgs,
      "the guard must pass Caddy's exact argument vector",
    );
  };
  try {
    const refused = run({ CADDYFILE_PATH: "./Caddyfile.prod", EDGE_CADDYFILE_PATH: "" });
    assert.equal(refused.status, 1);
    assert.match(refused.stderr, /EDGE_CADDYFILE_PATH/);
    assert.equal(refused.stdout, "");
    const missing = run({ CADDY_CONFIG: path.join(temp, "missing"), CADDYFILE_PATH: "" });
    assert.equal(missing.status, 1);
    assert.match(missing.stderr, /is missing/);
    assert.equal(missing.stdout, "");
    const directory = run({ CADDY_CONFIG: temp, CADDYFILE_PATH: "" });
    assert.equal(directory.status, 1);
    assert.match(directory.stderr, /is a directory, not a Caddyfile/);
    assert.equal(directory.stdout, "");
    for (const env of [
      { CADDYFILE_PATH: "", EDGE_CADDYFILE_PATH: "" },
      { CADDYFILE_PATH: "./Caddyfile.prod", EDGE_CADDYFILE_PATH: "./Caddyfile.prod.edge" },
    ]) {
      assertCaddyArgs(run(env));
    }
    // The pinned image's original CMD starts with `caddy`; the guard accepts that shape too.
    assertCaddyArgs(run({ CADDYFILE_PATH: "" }, ["caddy", ...caddyArgs]));
  } finally {
    rmSync(temp, { recursive: true, force: true });
  }
});

test("the preview overlay runs the production Caddyfile on its own port", () => {
  const overlay = read("infra/compose/docker-compose.edge-production-preview.yml");
  assert.ok(overlay.includes('RAKAZO_HOST: ":8080"'));
  assert.ok(overlay.includes("Caddyfile.edge:/etc/caddy/Caddyfile:ro"));
  assert.ok(overlay.includes("EDGE_PRODUCTION_PORT:-3201"));
  assert.ok(overlay.includes("edge-prod.toml"));
  assert.ok(overlay.includes("EDGE_PRODUCTION_ROUTES"));
  assert.ok(overlay.includes("TRUSTED_PROXIES: caddy-edge,edge"));
});

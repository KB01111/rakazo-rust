import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");

const CADDYFILES = [
  "infra/compose/Caddyfile.prod",
  "infra/compose/Caddyfile.cloudflare.example",
  "docs/examples/kubernetes/Caddyfile.edge.example",
];

/** Whether a path matcher would publish the API's private `/internal` routes. */
function publishesInternal(source) {
  const hits = [];
  for (const [index, raw] of source.split("\n").entries()) {
    const line = raw.replace(/#.*$/, "");
    if (!/\b(?:path|path_regexp)\b/.test(line)) continue;
    for (const token of line.match(/\/[^\s{}]+/g) ?? []) {
      if (token === "/internal" || token.startsWith("/internal/")) {
        hits.push(`${index + 1}: ${raw.trim()}`);
      }
    }
  }
  return hits;
}

test("no Caddyfile publishes the API's /internal routes", () => {
  const hits = CADDYFILES.flatMap((file) =>
    publishesInternal(readFileSync(path.join(root, file), "utf8")).map((hit) => `${file} ${hit}`),
  );
  assert.deepEqual(
    hits,
    [],
    "The API's /internal routes are for operators and the auth sidecar on the deployment's own " +
      "network. Keep them off every public Caddy matcher; a browser or a proxy must never reach " +
      "them through the edge.",
  );
});

test("the check rejects every /internal matcher spelling", () => {
  for (const source of [
    "@api path /health /internal/*",
    "@api path /internal/health",
    "@internal path /internal",
    "path_regexp internal ^/internal/",
  ]) {
    assert.equal(publishesInternal(source).length, 1, source);
  }
  assert.deepEqual(publishesInternal("@api path /health /api/* /rpc/*"), []);
  assert.deepEqual(publishesInternal("# /internal is denied by the edge"), []);
});

test("the Rust edge keeps denying /internal before it selects an upstream", () => {
  const proxy = readFileSync(path.join(root, "rust/edge/src/proxy.rs"), "utf8");
  assert.match(proxy, /pub fn is_internal\(path: &str\) -> bool/);
  assert.match(proxy, /if is_internal\(&path\) \{/);

  const config = readFileSync(path.join(root, "rust/edge/src/config.rs"), "utf8");
  const allowlist = /const ON_PATHS: \[&str; \d+\] = \[([^\]]*)\]/.exec(config)?.[1] ?? "";
  assert.ok(allowlist, "rust/edge/src/config.rs must keep its exact route allowlist");
  assert.doesNotMatch(allowlist, /\/internal/);
});

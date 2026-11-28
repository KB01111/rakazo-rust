import assert from "node:assert/strict";
import { globSync, readFileSync } from "node:fs";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");

/** Every Caddyfile in the repository, not only the ones known today. */
const CADDYFILES = globSync("**/Caddyfile*", {
  cwd: root,
  exclude: ["**/node_modules/**", "**/.git/**"],
}).sort();

/**
 * `/internal` path tokens in executable Caddyfile lines, whatever directive carries them. A
 * token is normalized for surrounding matcher punctuation (`(`, quotes, `^`) so a regexp or an
 * inline matcher cannot hide the path.
 */
function internalPublications(source) {
  const hits = [];
  for (const [index, raw] of source.split("\n").entries()) {
    const line = raw.replace(/(^|\s)#.*$/, "");
    if (!line.trim()) continue;
    for (const token of line.split(/[\s,]+/)) {
      const value = token.replace(/^[("'`{[\]:=^]+/, "").replace(/[)"'`}\];]+$/, "");
      // A path boundary after `/internal`, so `/internals` is not a hit. This catches
      // `/internal`, `/internal/*`, `/internal*`, `/internal$`, and regex forms such as
      // `^/internal.*` or `^/internal(?:/|$)`.
      const rest = value.startsWith("/internal") ? value.slice("/internal".length) : undefined;
      if (rest !== undefined && !/^[A-Za-z0-9_-]/.test(rest)) {
        hits.push(`${index + 1}: ${raw.trim()}`);
      }
    }
  }
  return hits;
}

test("no Caddyfile publishes the API's /internal routes", () => {
  assert.ok(CADDYFILES.length > 0, "the check must find at least one Caddyfile");
  const hits = CADDYFILES.flatMap((file) =>
    internalPublications(readFileSync(path.join(root, file), "utf8")).map(
      (hit) => `${file} ${hit}`,
    ),
  );
  assert.deepEqual(
    hits,
    [],
    "The API's /internal routes are for operators and the auth sidecar on the deployment's own " +
      "network. Keep them off every Caddy matcher, handle, route or proxy; a browser or a proxy " +
      "must never reach them through the edge.",
  );
});

test("the check rejects every /internal matcher spelling", () => {
  for (const source of [
    "@api path /health /internal/*",
    "@api path /internal/health",
    "@internal path /internal",
    "path_regexp internal ^/internal/",
    "handle /internal/*",
    "handle_path /internal/*",
    "reverse_proxy /internal/* api:3000",
    "route /internal/*",
    "/internal*",
    "path_regexp internal ^/internal.*",
    "path_regexp internal ^/internal$",
    "path_regexp internal ^/internal(?:/|$)",
    'path_regexp internal "^/internal$"',
  ]) {
    assert.equal(internalPublications(source).length, 1, source);
  }
  assert.deepEqual(internalPublications("@api path /health /api/* /rpc/*"), []);
  assert.deepEqual(internalPublications("# handle /internal/*"), []);
  assert.deepEqual(internalPublications("@api path /internals"), []);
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

import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");

function shadowFiles(directory) {
  return readdirSync(directory, { withFileTypes: true }).flatMap((entry) => {
    const file = path.join(directory, entry.name);
    if (entry.isDirectory()) return shadowFiles(file);
    return entry.name.endsWith(".shadow.ts") ? [file] : [];
  });
}

function relativeImports(source) {
  return [...source.matchAll(/^\s*import\b[^\n]*?\bfrom\s+["'](\.[^"']+)["']/gm)].map(
    (match) => match[1],
  );
}

test("generated Rust shadows import originals through package exports", () => {
  const files = shadowFiles(path.join(root, "rust/units"));
  assert.ok(files.length > 0, "expected generated Rust shadow modules");
  for (const file of files) {
    assert.deepEqual(
      relativeImports(readFileSync(file, "utf8")),
      [],
      `${path.relative(root, file)} must import the original through its package exports map`,
    );
  }
});

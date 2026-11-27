import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

import { bodyBufferingHits } from "./edge-no-body-buffering.mjs";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");

test("the edge proxy does not buffer request or response bodies", () => {
  const source = readFileSync(path.join(root, "rust/edge/src/proxy.rs"), "utf8");
  assert.deepEqual(bodyBufferingHits(source), []);
});

test("the check names every buffering form it rejects", () => {
  for (const snippet of [
    "let body = body.collect().await;",
    "let bytes = body.to_bytes();",
    "let value = serde_json::from_slice(&bytes);",
    "let body = body.aggregate().await;",
    "reader.read_to_end(&mut buffer).await;",
    "let mut buffer = BytesMut::new();",
    "let buffer: Vec<u8> = Vec::new();",
  ]) {
    assert.equal(bodyBufferingHits(snippet).length, 1, snippet);
  }
  assert.deepEqual(
    bodyBufferingHits(
      "// body.collect() is deliberately absent\nlet body = body.map_err(Box::new);",
    ),
    [],
  );
});

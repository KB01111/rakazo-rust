// Differential and benchmark for the typed binary export.
//
// The typed export is outside `record`/`diff`/`gate`, so this script is its proof. It compares
// the typed path with `apps/api/src/content/search-message-rows.ts` over the explicit edge corpus
// in `inputs.jsonl` and over generated rows, then times the complete typed path (encoding the
// page, the wasm call and decoding the result) against the TypeScript call at 0, 1, 20, 100 and
// 200 rows.
import { readFileSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { isDeepStrictEqual } from "node:util";

const { searchMessageTextRows } = await import(
  new URL("../../../../apps/api/src/content/search-message-rows.ts", import.meta.url).href
);
const { searchMessageTextRowsTyped } = createRequire(import.meta.url)("../typed.cjs");

const outIndex = process.argv.indexOf("--out");
const out =
  outIndex === -1
    ? new URL("../report/typed-wire-differential.json", import.meta.url)
    : process.argv[outIndex + 1];

class Writer {
  constructor(capacity) {
    this.bytes = new Uint8Array(capacity);
    this.view = new DataView(this.bytes.buffer);
    this.at = 0;
  }
  need(length) {
    if (this.at + length <= this.bytes.length) return;
    let size = this.bytes.length * 2;
    while (size < this.at + length) size *= 2;
    const next = new Uint8Array(size);
    next.set(this.bytes);
    this.bytes = next;
    this.view = new DataView(next.buffer);
  }
  u32(value) {
    this.need(4);
    this.view.setUint32(this.at, value, true);
    this.at += 4;
  }
  units(text) {
    this.u32(text.length);
    this.need(2 * text.length);
    for (let index = 0; index < text.length; index += 1) {
      this.view.setUint16(this.at, text.charCodeAt(index), true);
      this.at += 2;
    }
  }
  done() {
    return this.bytes.subarray(0, this.at);
  }
}

class Reader {
  constructor(bytes) {
    this.bytes = bytes;
    this.view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    this.at = 0;
  }
  u32() {
    const value = this.view.getUint32(this.at, true);
    this.at += 4;
    return value;
  }
  u8() {
    const value = this.view.getUint8(this.at);
    this.at += 1;
    return value;
  }
  units() {
    const count = this.u32();
    let text = "";
    for (let index = 0; index < count; index += 1) {
      text += String.fromCharCode(this.view.getUint16(this.at, true));
      this.at += 2;
    }
    return text;
  }
}

const encode = (query, rows) => {
  let size = 4 + 2 * query.length + 4;
  for (const row of rows) {
    size += 4;
    for (const text of row) size += 4 + 2 * text.length;
  }
  const writer = new Writer(size);
  writer.units(query);
  writer.u32(rows.length);
  for (const row of rows) {
    writer.u32(row.length);
    for (const text of row) writer.units(text);
  }
  return writer.done();
};

const decode = (bytes) => {
  const reader = new Reader(bytes);
  const rows = [];
  const rowCount = reader.u32();
  for (let row = 0; row < rowCount; row += 1) {
    const candidates = [];
    const candidateCount = reader.u32();
    for (let index = 0; index < candidateCount; index += 1) {
      const kind = reader.u8();
      if (kind === 0) candidates.push({ kind: "message", snippet: reader.units() });
      else candidates.push({ kind: "link", url: reader.units(), snippet: reader.units() });
    }
    const flag = reader.u8();
    rows.push({ candidates, needsSerializedFallback: flag === 1 });
  }
  if (reader.at !== bytes.length) throw new Error("typed result has trailing bytes");
  return rows;
};

const same = (query, rows) => {
  const expected = searchMessageTextRows(query, rows);
  const actual = decode(searchMessageTextRowsTyped(encode(query, rows)));
  if (!isDeepStrictEqual(expected, actual)) {
    throw new Error(`typed result differs for ${JSON.stringify(query)} at ${rows.length} rows`);
  }
};

// Every valid explicit edge case is part of the typed corpus too.
const recorded = readFileSync(new URL("../inputs.jsonl", import.meta.url), "utf8")
  .trim()
  .split("\n")
  .map((line) => JSON.parse(line))
  .filter(({ args: [query, rows] }) => {
    if (typeof query !== "string" || !query.isWellFormed()) return false;
    return (
      Array.isArray(rows) &&
      rows.every(
        (row) =>
          Array.isArray(row) &&
          row.every((text) => typeof text === "string" && text.isWellFormed()),
      )
    );
  });
for (const { args } of recorded) same(args[0], args[1]);

const queries = ["report", "https", "İ", "ς", "😀", "Σ", ""];
const corpora = [
  [],
  [[]],
  [["the quarterly report"], ["https://example.test/report"]],
  [["**https://example.test/a**"], ["https://example.test/ΟΣ'x"]],
  [["İSTANBUL quarterly"], ["ΣΊΣΥΦΟΣ report"], ["😀 report 😀"], ["e\u0301 report"]],
  [["https://a.test/)http://b.test/x"], ["see https://one.test and https://two.test."]],
  [[`${"ab\u{1F600}".repeat(20)} report`], [`report ${"a".repeat(112)}\u{1F600}rest`]],
];
for (const query of queries) for (const rows of corpora) same(query, rows);

const rejection = (bytes) => {
  try {
    searchMessageTextRowsTyped(bytes);
  } catch (error) {
    return error?.message ?? String(error);
  }
  throw new Error("the typed path accepted malformed input");
};
const truncation = rejection(encode("report", [["text"]]).slice(0, -1));
const loneSurrogate = (() => {
  const writer = new Writer(10);
  writer.u32(1);
  writer.view.setUint16(writer.at, 0xd800, true);
  writer.at += 2;
  writer.u32(0);
  return rejection(writer.done());
})();

const row = (index) =>
  index % 4 === 0
    ? [`the quarterly report ${index}`]
    : index % 4 === 1
      ? [`https://example.test/${index}`, `see https://example.test/${index}`]
      : index % 4 === 2
        ? [`**https://example.test/a${index}** and report`]
        : [];

const rounds = 4;
const minMs = 150;
let sink;
const measure = (run) => {
  let calls = 0;
  const start = performance.now();
  do {
    sink = run();
    calls += 1;
  } while (performance.now() - start < minMs);
  return ((performance.now() - start) * 1e6) / calls;
};

const timeBoth = (typescript, typed) => {
  for (let warm = 0; warm < 25; warm += 1) {
    sink = typescript();
    sink = typed();
  }
  const ts = [];
  const rs = [];
  for (let round = 0; round < rounds; round += 1) {
    if (round % 2 === 0) {
      ts.push(measure(typescript));
      rs.push(measure(typed));
    } else {
      rs.push(measure(typed));
      ts.push(measure(typescript));
    }
  }
  const typescriptNs = Math.min(...ts);
  const typedNs = Math.min(...rs);
  return {
    typescriptNsPerCall: typescriptNs,
    typedNsPerCall: typedNs,
    speedup: typescriptNs / typedNs,
  };
};

const results = [];
for (const count of [0, 1, 20, 100, 200]) {
  const rows = Array.from({ length: count }, (_, index) => row(index));
  same("report", rows);
  results.push({
    rows: count,
    ...timeBoth(
      () => searchMessageTextRows("report", rows),
      () => decode(searchMessageTextRowsTyped(encode("report", rows))),
    ),
  });
}

if (sink === undefined) throw new Error("benchmark produced no result");
const report = {
  command: "node --import=tsx rust/units/api-message-search/bench/typed-wire-differential.mjs",
  method:
    "Four alternating 150 ms rounds per side after warmup; the typed side includes UTF-16 encoding, the wasm call and decoding. The corpus is every valid explicit edge case plus Unicode, link and snippet-boundary rows.",
  corpusCases: recorded.length + queries.length * corpora.length,
  rejections: { truncation, loneSurrogate },
  results,
};
const text = `${JSON.stringify(report, null, 2)}\n`;
writeFileSync(out, text);
process.stdout.write(text);

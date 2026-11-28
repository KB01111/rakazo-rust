// Focused checks for the archive helpers shared by the edge proofs. They need no Docker or edge
// binary, so they run with the other script tests.
import assert from "node:assert/strict";
import { test } from "node:test";
import { deflateRawSync } from "node:zlib";
import { compareZipArchives, readZipEntries } from "./edge-proof-helpers.mjs";

const CRC_TABLE = new Int32Array(256);
for (let index = 0; index < CRC_TABLE.length; index += 1) {
  let value = index;
  for (let bit = 0; bit < 8; bit += 1) {
    value = value & 1 ? 0xedb88320 ^ (value >>> 1) : value >>> 1;
  }
  CRC_TABLE[index] = value;
}

function crc32(bytes) {
  let crc = -1;
  for (const byte of bytes) crc = (crc >>> 8) ^ CRC_TABLE[(crc ^ byte) & 0xff];
  return (crc ^ -1) >>> 0;
}

/** A minimal zip with no data descriptors, so the test controls gathered and stored bytes. */
function buildArchive(files, method = 0) {
  const localParts = [];
  const centralParts = [];
  let offset = 0;
  for (const [name, value] of files) {
    const body = Buffer.from(value);
    const stored = method === 8 ? deflateRawSync(body) : body;
    const nameBytes = Buffer.from(name);
    const crc = crc32(body);
    const local = Buffer.alloc(30);
    local.writeUInt32LE(0x04034b50, 0);
    local.writeUInt16LE(20, 4);
    local.writeUInt16LE(0, 6);
    local.writeUInt16LE(method, 8);
    local.writeUInt32LE(crc, 14);
    local.writeUInt32LE(stored.length, 18);
    local.writeUInt32LE(body.length, 22);
    local.writeUInt16LE(nameBytes.length, 26);
    localParts.push(local, nameBytes, stored);
    const central = Buffer.alloc(46);
    central.writeUInt32LE(0x02014b50, 0);
    central.writeUInt16LE(20, 4);
    central.writeUInt16LE(20, 6);
    central.writeUInt16LE(0, 8);
    central.writeUInt16LE(method, 10);
    central.writeUInt32LE(crc, 16);
    central.writeUInt32LE(stored.length, 20);
    central.writeUInt32LE(body.length, 24);
    central.writeUInt16LE(nameBytes.length, 28);
    central.writeUInt32LE(offset, 42);
    centralParts.push(central, nameBytes);
    offset += local.length + nameBytes.length + stored.length;
  }
  const directory = Buffer.concat(centralParts);
  const end = Buffer.alloc(22);
  end.writeUInt32LE(0x06054b50, 0);
  end.writeUInt16LE(files.length, 8);
  end.writeUInt16LE(files.length, 10);
  end.writeUInt32LE(directory.length, 12);
  end.writeUInt32LE(offset, 16);
  return Buffer.concat([...localParts, directory, end]);
}

function manifest(exportedAt) {
  return `{"exportedAt":"${exportedAt}","spaces":[]}`;
}

test("readZipEntries reads a stored entry", () => {
  const entries = readZipEntries(buildArchive([["manifest.json", '{"a":1}']], 0));
  assert.equal(entries.length, 1);
  assert.equal(entries[0].name, "manifest.json");
  assert.equal(entries[0].method, 0);
  assert.equal(entries[0].body.toString("utf8"), '{"a":1}');
});

test("readZipEntries inflates a deflated entry", () => {
  const text = '{"type":"message"}\n'.repeat(64);
  const entries = readZipEntries(buildArchive([["records.jsonl", text]], 8));
  assert.equal(entries.length, 1);
  assert.equal(entries[0].method, 8);
  assert.equal(entries[0].body.toString("utf8"), text);
});

test("compareZipArchives ignores only the manifest timestamp", () => {
  const payload = '{"type":"message"}\n';
  const left = buildArchive([
    ["manifest.json", manifest("2026-11-28T00:00:00.000Z")],
    ["records.jsonl", payload],
  ]);
  const right = buildArchive([
    ["manifest.json", manifest("2026-11-28T00:00:01.000Z")],
    ["records.jsonl", payload],
  ]);
  const comparison = compareZipArchives(left, right);
  assert.equal(comparison.entries, 2);
  assert.equal(comparison.otherEntries, 2);
  assert.equal(comparison.entryCountsEqual, true);
  assert.equal(comparison.payloadEntriesCompared, 1);
  assert.equal(comparison.payloadsEqual, true);
  assert.equal(comparison.manifestEqualIgnoringExportedAt, true);
  assert.equal(comparison.problem, undefined);
});

test("compareZipArchives reports a payload mismatch", () => {
  const left = buildArchive([
    ["manifest.json", manifest("2026-11-28T00:00:00.000Z")],
    ["records.jsonl", "one\n"],
  ]);
  const right = buildArchive([
    ["manifest.json", manifest("2026-11-28T00:00:00.000Z")],
    ["records.jsonl", "two\n"],
  ]);
  const comparison = compareZipArchives(left, right);
  assert.equal(comparison.payloadEntriesCompared, 0);
  assert.equal(comparison.payloadsEqual, false);
  assert.match(comparison.problem, /differs/);
});

test("compareZipArchives reports a payload missing from either side", () => {
  const withPayload = buildArchive([
    ["manifest.json", manifest("2026-11-28T00:00:00.000Z")],
    ["records.jsonl", "one\n"],
  ]);
  const withoutPayload = buildArchive([["manifest.json", manifest("2026-11-28T00:00:00.000Z")]]);

  const missingFromRight = compareZipArchives(withPayload, withoutPayload);
  assert.equal(missingFromRight.entryCountsEqual, false);
  assert.equal(missingFromRight.payloadEntriesCompared, 0);
  assert.equal(missingFromRight.payloadsEqual, false);
  assert.match(missingFromRight.problem, /Caddy archive entry 1 is missing/);

  const missingFromLeft = compareZipArchives(withoutPayload, withPayload);
  assert.equal(missingFromLeft.entryCountsEqual, false);
  assert.equal(missingFromLeft.payloadEntriesCompared, 0);
  assert.equal(missingFromLeft.payloadsEqual, false);
  assert.match(missingFromLeft.problem, /direct Node archive entry 1 is missing/);
});

test("compareZipArchives fails a Caddy-only extra payload with equal counts", () => {
  const left = buildArchive([
    ["manifest.json", manifest("2026-11-28T00:00:00.000Z")],
    ["caddy-only.jsonl", "one\n"],
  ]);
  const right = buildArchive([
    ["manifest.json", manifest("2026-11-28T00:00:00.000Z")],
    ["node-only.jsonl", "two\n"],
  ]);
  const comparison = compareZipArchives(left, right);
  assert.equal(comparison.entryCountsEqual, true);
  assert.equal(comparison.payloadEntriesCompared, 0);
  assert.equal(comparison.payloadsEqual, false);
  assert.match(comparison.problem, /Caddy archive entry 1 is missing/);
});

test("compareZipArchives rejects duplicate entry names without counting twice", () => {
  const leftDuplicate = buildArchive([
    ["manifest.json", manifest("2026-11-28T00:00:00.000Z")],
    ["records.jsonl", "one\n"],
    ["records.jsonl", "two\n"],
  ]);
  const rightDuplicate = buildArchive([
    ["manifest.json", manifest("2026-11-28T00:00:00.000Z")],
    ["records.jsonl", "one\n"],
    ["records.jsonl", "one\n"],
  ]);
  const single = buildArchive([
    ["manifest.json", manifest("2026-11-28T00:00:00.000Z")],
    ["records.jsonl", "one\n"],
  ]);

  const leftComparison = compareZipArchives(leftDuplicate, single);
  assert.equal(leftComparison.payloadEntriesCompared, 1);
  assert.equal(leftComparison.payloadsEqual, false);
  assert.equal(leftComparison.problem, "an archive has duplicate entry names");

  const rightComparison = compareZipArchives(single, rightDuplicate);
  assert.equal(rightComparison.payloadEntriesCompared, 1);
  assert.equal(rightComparison.payloadsEqual, false);
  assert.equal(rightComparison.problem, "an archive has duplicate entry names");
});

test("compareZipArchives rejects a malformed manifest without echoing it", () => {
  const malformed = buildArchive([["manifest.json", '{"broken":"secret-id"']]);
  const valid = buildArchive([["manifest.json", manifest("2026-11-28T00:00:00.000Z")]]);
  for (const [left, right] of [
    [malformed, valid],
    [valid, malformed],
  ]) {
    assert.throws(
      () => compareZipArchives(left, right),
      (error) => {
        assert.equal(error.message, "manifest.json is not valid JSON");
        assert.equal(error.message.includes("secret-id"), false);
        return true;
      },
    );
  }
});

test("compareZipArchives reports a missing manifest", () => {
  const left = buildArchive([["manifest.json", manifest("2026-11-28T00:00:00.000Z")]]);
  const right = buildArchive([["records.jsonl", "one\n"]]);
  const comparison = compareZipArchives(left, right);
  assert.equal(comparison.manifestEqualIgnoringExportedAt, false);
  assert.equal(comparison.problem, "an archive has no manifest.json");
});

test("a manifest-only archive has no payload entries to compare", () => {
  const left = buildArchive([["manifest.json", manifest("2026-11-28T00:00:00.000Z")]]);
  const right = buildArchive([["manifest.json", manifest("2026-11-28T00:00:01.000Z")]]);
  const comparison = compareZipArchives(left, right);
  assert.equal(comparison.entryCountsEqual, true);
  assert.equal(comparison.payloadEntriesCompared, 0);
  assert.equal(comparison.payloadsEqual, true);
  assert.equal(comparison.manifestEqualIgnoringExportedAt, true);
});

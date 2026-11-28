// Cross-language proof for the `RKZA\x01` artifact stream in the proof-only
// content-crypto Rust crate.
//
// The TypeScript implementation stays authoritative. This file is imported by
// `content-crypto-cross.test.mjs` so the plan's single verification command covers
// it. All keys, ids, and plaintext are synthetic.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createCipheriv, createHash } from "node:crypto";
import { existsSync } from "node:fs";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import {
  artifactKeyId,
  isSealedArtifact,
  openArtifact,
  sealArtifact,
} from "../src/encryption/content-crypto.ts";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../..");
const binary =
  process.env.CONTENT_CRYPTO_CLI ??
  path.join(
    root,
    "rust/units/content-crypto/target/debug",
    process.platform === "win32" ? "content-crypto-cli.exe" : "content-crypto-cli",
  );
if (!existsSync(binary)) {
  throw new Error(`content-crypto CLI not found at ${binary}; build the crate first`);
}

const key = {
  id: "key-1",
  spaceId: "space-1",
  version: 1,
  key: Buffer.from(Array.from({ length: 32 }, (_, index) => index)),
};
const dataKey = key.key;
const ARTIFACT_FILE_ID = "file-1";
const ARTIFACT_PREFIX = Buffer.from("a0a1a2a3a4a5a6a7", "hex");
const ARTIFACT_MAGIC = Buffer.from("RKZA\x01", "latin1");
const ARTIFACT_SEGMENT = 64 * 1024;
const ARTIFACT_TAG = 16;
const artifactVectors = [
  [0, 0, 0, 35, "a8e0d7280efdbf39396ade8c64928c98598a961721dbc9f90673bef9bd5c9cdf"],
  [1, 0, 1, 36, "2dcc8f0cf26915e3cd6c05c1a230ed753a4859c0cd84159aca695d9171139804"],
  [31, 0, 31, 66, "703329785c49bfa35bb33be3a3956c16ef94739634f0f5c3c4db793d0f6b70f4"],
  [65535, 0, 65535, 65570, "b930b1b98219e19e1fc7dd892f4f2cde2ace3bc1db3b3b939cc6d928bab941fc"],
  [65536, 1, 0, 65587, "ba52a268c03365bddadb5d222f7d765ecdde6a6903503a8a5490a07361232848"],
  [65537, 1, 1, 65588, "d73cec2646a498f5a7f930c1f2d78a128da134512caf68d6f11bae1043128155"],
  [131072, 2, 0, 131139, "42bb8a857e5e72ff43fe13829a977317daca621a4fd5ede82a958d74d8dc0870"],
  [200001, 3, 3393, 200084, "46300bae161c8bfb7a0a49de00b7422bbe9640e8ffd2610409cb76dee95a8ec1"],
];

function cliKey(value) {
  return {
    id: value.id,
    spaceId: value.spaceId,
    version: value.version,
    key: value.key.toString("hex"),
  };
}

function rust(request) {
  const result = spawnSync(binary, [], {
    input: `${JSON.stringify(request)}\n`,
    encoding: "utf8",
    maxBuffer: 32 * 1024 * 1024,
    timeout: 60_000,
    windowsHide: true,
  });
  assert.equal(result.error, undefined, `spawn failed: ${result.error}`);
  assert.equal(result.status, 0, result.stderr);
  const line = result.stdout.trim().split(/\r?\n/).filter(Boolean).at(-1);
  assert.ok(line, `no response; stderr: ${result.stderr}`);
  return JSON.parse(line);
}

function rustOk(request) {
  const response = rust(request);
  assert.equal(response.ok, true, JSON.stringify(response));
  return response.result;
}

function rustError(request) {
  const response = rust(request);
  assert.equal(response.ok, false, JSON.stringify(response));
  return response.error;
}

async function tsErrorAsync(run) {
  try {
    await run();
  } catch (error) {
    assert.ok(error instanceof Error);
    return { name: error.name, message: error.message };
  }
  assert.fail("expected an error");
}

function artifactPlaintext(size) {
  return Buffer.from(Array.from({ length: size }, (_, index) => (index * 131 + 7) & 0xff));
}

function artifactHeader(keyId, prefix) {
  const id = Buffer.from(keyId, "utf8");
  return Buffer.concat([ARTIFACT_MAGIC, Buffer.from([id.length]), id, prefix]);
}

function artifactNonce(prefix, counter) {
  const nonce = Buffer.alloc(12);
  prefix.copy(nonce, 0);
  nonce.writeUInt32BE(counter, 8);
  return nonce;
}

function artifactOracle(
  plaintext,
  {
    keyId = "key-1",
    spaceId = "space-1",
    fileId = ARTIFACT_FILE_ID,
    prefix = ARTIFACT_PREFIX,
    keyBytes = dataKey,
  } = {},
) {
  const header = artifactHeader(keyId, prefix);
  const aad = (final) =>
    Buffer.concat([header, Buffer.from(`\0${spaceId}\0${fileId}\0`), Buffer.from([final ? 1 : 0])]);
  const segments = [];
  let counter = 0;
  const emit = (value, final) => {
    const cipher = createCipheriv("aes-256-gcm", keyBytes, artifactNonce(prefix, counter));
    counter += 1;
    cipher.setAAD(aad(final));
    return Buffer.concat([cipher.update(value), cipher.final(), cipher.getAuthTag()]);
  };
  let pending = Buffer.alloc(0);
  for (let offset = 0; offset < plaintext.length; offset += ARTIFACT_SEGMENT) {
    pending = Buffer.concat([pending, plaintext.subarray(offset, offset + ARTIFACT_SEGMENT)]);
    while (pending.length > ARTIFACT_SEGMENT) {
      segments.push(emit(pending.subarray(0, ARTIFACT_SEGMENT), false));
      pending = pending.subarray(ARTIFACT_SEGMENT);
    }
  }
  if (pending.length === ARTIFACT_SEGMENT) {
    segments.push(emit(pending, false));
    pending = Buffer.alloc(0);
  }
  segments.push(emit(pending, true));
  return { header, segments, bytes: Buffer.concat([header, ...segments]) };
}

function splitEvery(buffer, size) {
  const chunks = [];
  for (let offset = 0; offset < buffer.length; offset += size)
    chunks.push(buffer.subarray(offset, offset + size));
  return chunks;
}

function artifactSegments(sealed) {
  const headerLength = ARTIFACT_MAGIC.length + 1 + sealed[ARTIFACT_MAGIC.length] + 8;
  const header = sealed.subarray(0, headerLength);
  let rest = sealed.subarray(headerLength);
  const segments = [];
  while (rest.length > ARTIFACT_SEGMENT + ARTIFACT_TAG) {
    segments.push(rest.subarray(0, ARTIFACT_SEGMENT + ARTIFACT_TAG));
    rest = rest.subarray(ARTIFACT_SEGMENT + ARTIFACT_TAG);
  }
  segments.push(rest);
  return { header, segments };
}

function flipByte(buffer, index) {
  const copy = Buffer.from(buffer);
  copy[index < 0 ? copy.length + index : index] ^= 1;
  return copy;
}

function sealArtifactInRust(chunks, { keyValue = key, fileId = ARTIFACT_FILE_ID, prefix } = {}) {
  const request = {
    op: "seal_artifact",
    key: cliKey(keyValue),
    fileId,
    chunks: chunks.map((chunk) => Buffer.from(chunk).toString("hex")),
  };
  if (prefix) request.prefix = prefix.toString("hex");
  return rustOk(request);
}

function openArtifactInRust(chunks, keyValue = key, fileId = ARTIFACT_FILE_ID) {
  const hex = rustOk({
    op: "open_artifact",
    key: cliKey(keyValue),
    fileId,
    chunks: chunks.map((chunk) => Buffer.from(chunk).toString("hex")),
  });
  return Buffer.from(hex, "hex");
}

function openArtifactErrorInRust(chunks, keyValue = key, fileId = ARTIFACT_FILE_ID) {
  return rustError({
    op: "open_artifact",
    key: cliKey(keyValue),
    fileId,
    chunks: chunks.map((chunk) => Buffer.from(chunk).toString("hex")),
  });
}

function parseArtifactHeadInRust(head) {
  return rustOk({ op: "parse_artifact_head", head: head.toString("hex") });
}

async function* artifactSource(chunks) {
  for (const chunk of chunks) yield chunk;
}

async function sealArtifactInTs(chunks, keyValue = key, fileId = ARTIFACT_FILE_ID) {
  const parts = [];
  for await (const part of sealArtifact(keyValue, fileId, artifactSource(chunks)))
    parts.push(Buffer.from(part));
  return Buffer.concat(parts);
}

async function openArtifactInTs(chunks, keyFor = async () => key, fileId = ARTIFACT_FILE_ID) {
  const parts = [];
  for await (const part of openArtifact(keyFor, fileId, artifactSource(chunks)))
    parts.push(Buffer.from(part));
  return Buffer.concat(parts);
}

function artifactHash(bytes) {
  return createHash("sha256").update(bytes).digest("hex");
}

function expectedHeaderState(head) {
  if (head.length < ARTIFACT_MAGIC.length)
    return ARTIFACT_MAGIC.subarray(0, head.length).equals(head) ? "need_more" : "not_sealed";
  if (!head.subarray(0, ARTIFACT_MAGIC.length).equals(ARTIFACT_MAGIC)) return "not_sealed";
  if (head.length < ARTIFACT_MAGIC.length + 1) return "need_more";
  const length = head[ARTIFACT_MAGIC.length];
  if (head.length < ARTIFACT_MAGIC.length + 1 + length + 8) return "need_more";
  try {
    new TextDecoder("utf-8", { fatal: true }).decode(
      head.subarray(ARTIFACT_MAGIC.length + 1, ARTIFACT_MAGIC.length + 1 + length),
    );
  } catch {
    return "malformed";
  }
  return "complete";
}

test("Rust fixed-prefix artifact seal matches an independent Node oracle", async () => {
  for (const [size, full, finalBytes, total, hash] of artifactVectors) {
    const plaintext = artifactPlaintext(size);
    const oracle = artifactOracle(plaintext);
    const sealed = sealArtifactInRust([plaintext], { prefix: ARTIFACT_PREFIX });
    assert.equal(sealed.bytes, oracle.bytes.toString("hex"), `sealed bytes for ${size}`);
    assert.equal(sealed.header, oracle.header.toString("hex"), `header for ${size}`);
    assert.deepEqual(
      sealed.segments,
      oracle.segments.map((segment) => segment.toString("hex")),
      `segments for ${size}`,
    );
    const bytes = Buffer.from(sealed.bytes, "hex");
    assert.equal(bytes.length, total);
    assert.equal(artifactHash(bytes), hash);
    if (size === 0)
      assert.equal(
        sealed.bytes,
        "524b5a4101056b65792d31a0a1a2a3a4a5a6a7aa87932249dd351954c02cfcf7958355",
      );
    if (size === 1)
      assert.equal(
        sealed.bytes,
        "524b5a4101056b65792d31a0a1a2a3a4a5a6a7f9310c08155e3d681709cd728e3d99c8df",
      );

    const framing = artifactSegments(bytes);
    assert.equal(framing.segments.length, full + 1);
    for (const segment of framing.segments.slice(0, full))
      assert.equal(segment.length, ARTIFACT_SEGMENT + ARTIFACT_TAG);
    assert.equal(framing.segments[full].length, finalBytes + ARTIFACT_TAG);

    assert.deepEqual(await openArtifactInTs(splitEvery(bytes, 9_973)), plaintext);
  }
});

test("artifact chunking matrix agrees across languages", async () => {
  for (const [size] of artifactVectors) {
    const plaintext = artifactPlaintext(size);
    const chunkings = [
      ["one chunk", [plaintext]],
      ["zero chunks", []],
      ["9973-byte chunks", splitEvery(plaintext, 9_973)],
    ];
    if (size <= 31) chunkings.push(["1-byte chunks", splitEvery(plaintext, 1)]);
    for (const [name, chunks] of chunkings) {
      const context = `size ${size}, ${name}`;
      const input = Buffer.concat(chunks);
      const sealed = sealArtifactInRust(chunks, { prefix: ARTIFACT_PREFIX });
      assert.equal(sealed.bytes, artifactOracle(input).bytes.toString("hex"), context);
      assert.deepEqual(
        await openArtifactInTs(splitEvery(Buffer.from(sealed.bytes, "hex"), 7_001)),
        input,
        `Rust seal to TypeScript open, ${context}`,
      );

      const tsSealed = await sealArtifactInTs(chunks);
      assert.equal(
        openArtifactInRust(splitEvery(tsSealed, 7_001)).toString("hex"),
        input.toString("hex"),
        `TypeScript seal to Rust open, ${context}`,
      );
    }
  }
});

test("artifact header helpers agree in both implementations", () => {
  const longId = "k".repeat(255);
  const cases = [
    Buffer.alloc(0),
    Buffer.from("R"),
    Buffer.from("RKZA"),
    Buffer.from("RKZA\x01"),
    Buffer.from("RKZB"),
    Buffer.from("rkza\x01"),
    Buffer.alloc(269),
    artifactHeader("", ARTIFACT_PREFIX),
    artifactHeader(":", ARTIFACT_PREFIX),
    artifactHeader("\0", ARTIFACT_PREFIX),
    artifactHeader("key-1", ARTIFACT_PREFIX),
    artifactHeader("café😀", ARTIFACT_PREFIX),
    artifactHeader(longId, ARTIFACT_PREFIX),
    artifactHeader("key-1", ARTIFACT_PREFIX).subarray(0, 18),
    Buffer.concat([artifactHeader("key-1", ARTIFACT_PREFIX), Buffer.from("segment")]),
  ];
  for (const head of cases) {
    const label = `head ${head.toString("hex")}`;
    const rust = parseArtifactHeadInRust(head);
    assert.equal(rust.sealed, isSealedArtifact(head), label);
    assert.equal(rust.state, expectedHeaderState(head), label);
    assert.equal(rust.keyId ?? null, artifactKeyId(head) ?? null, label);
    if (rust.state === "complete") {
      assert.equal(
        rust.raw,
        head
          .subarray(0, ARTIFACT_MAGIC.length + 1 + head[ARTIFACT_MAGIC.length] + 8)
          .toString("hex"),
        label,
      );
      assert.equal(rust.noncePrefix, ARTIFACT_PREFIX.toString("hex"), label);
    } else {
      assert.equal(rust.raw, null, label);
      assert.equal(rust.noncePrefix, null, label);
    }
  }

  // Known divergence: Node decodes an invalid UTF-8 id lossily and keeps going;
  // Rust rejects it. Only valid UTF-8 ids are claimed as parity.
  const invalid = Buffer.concat([ARTIFACT_MAGIC, Buffer.from([1, 0xff]), ARTIFACT_PREFIX]);
  const rust = parseArtifactHeadInRust(invalid);
  assert.equal(rust.state, "malformed");
  assert.equal(rust.keyId, null);
  assert.equal(artifactKeyId(invalid), "\ufffd");
});

test("artifact key id limits match TypeScript", async () => {
  const longKey = { ...key, id: "k".repeat(255) };
  const plaintext = Buffer.from("255-byte key id");
  const sealed = sealArtifactInRust([plaintext], {
    keyValue: longKey,
    prefix: ARTIFACT_PREFIX,
  });
  assert.equal(Buffer.from(sealed.header, "hex")[5], 255);
  assert.deepEqual(
    await openArtifactInTs([Buffer.from(sealed.bytes, "hex")], async () => longKey),
    plaintext,
  );

  const tsSealed = await sealArtifactInTs([plaintext], longKey);
  assert.equal(openArtifactInRust([tsSealed], longKey).toString("utf8"), "255-byte key id");

  const tooLong = { ...key, id: "k".repeat(256) };
  const rustFailure = rustError({
    op: "seal_artifact",
    key: cliKey(tooLong),
    fileId: ARTIFACT_FILE_ID,
    chunks: [],
  });
  const tsFailure = await tsErrorAsync(() => sealArtifactInTs([], tooLong));
  assert.deepEqual(rustFailure, tsFailure);
  assert.deepEqual(rustFailure, { name: "Error", message: "Space key id is too long" });
});

test("artifact errors carry the same public name and message", async () => {
  const plaintext = artifactPlaintext(200_001);
  const sealed = Buffer.from(
    sealArtifactInRust([plaintext], { prefix: ARTIFACT_PREFIX }).bytes,
    "hex",
  );
  const { header, segments } = artifactSegments(sealed);
  assert.equal(segments.length, 4);
  const headerLength = header.length;
  const fullLength = segments[0].length;
  const otherPlaintext = Buffer.from(plaintext.map((byte) => byte ^ 0xff));
  const other = Buffer.from(
    sealArtifactInRust([otherPlaintext], { prefix: ARTIFACT_PREFIX, fileId: "file-2" }).bytes,
    "hex",
  );
  const otherSegments = artifactSegments(other).segments;

  const wrongKey = { ...key, key: Buffer.alloc(32, 0x22) };
  const wrongSpace = { ...key, spaceId: "space-2" };
  const wrongId = { ...key, id: "key-2" };
  const cases = [
    { name: "wrong key", chunks: [sealed], keyValue: wrongKey },
    { name: "wrong space", chunks: [sealed], keyValue: wrongSpace },
    { name: "wrong file", chunks: [sealed], fileId: "file-2" },
    {
      name: "wrong key id",
      chunks: [sealed],
      keyValue: wrongId,
      keyFor: async () => wrongId,
    },
    { name: "tampered prefix", chunks: [flipByte(sealed, 18)] },
    { name: "tampered full ciphertext", chunks: [flipByte(sealed, headerLength + 100)] },
    { name: "tampered full tag", chunks: [flipByte(sealed, headerLength + fullLength - 1)] },
    { name: "tampered final tag", chunks: [flipByte(sealed, -1)] },
    {
      name: "truncated header",
      chunks: [sealed.subarray(0, headerLength - 1)],
    },
    { name: "header only", chunks: [sealed.subarray(0, headerLength)] },
    {
      name: "truncated final",
      chunks: [sealed.subarray(0, headerLength + fullLength * 3 + 15)],
    },
    {
      name: "full segment at EOF",
      chunks: [sealed.subarray(0, headerLength + fullLength)],
    },
    { name: "non-sealed input", chunks: [Buffer.alloc(269, 0x41)] },
    { name: "appended byte", chunks: [Buffer.concat([sealed, Buffer.from([0x7f])])] },
    {
      name: "dropped final",
      chunks: [sealed.subarray(0, headerLength + fullLength * 3)],
    },
    {
      name: "dropped first full",
      chunks: [Buffer.concat([header, segments[1], segments[2], segments[3]])],
    },
    {
      name: "reordered full segments",
      chunks: [Buffer.concat([header, segments[1], segments[0], segments[2], segments[3]])],
    },
    {
      name: "duplicated full segment",
      chunks: [
        Buffer.concat([header, segments[0], segments[0], segments[1], segments[2], segments[3]]),
      ],
    },
    {
      name: "spliced segments",
      chunks: [
        Buffer.concat([header, segments[0], otherSegments[1], otherSegments[2], otherSegments[3]]),
      ],
    },
  ];

  for (const item of cases) {
    const rustFailure = openArtifactErrorInRust(
      item.chunks,
      item.keyValue ?? key,
      item.fileId ?? ARTIFACT_FILE_ID,
    );
    const tsFailure = await tsErrorAsync(() =>
      openArtifactInTs(
        item.chunks,
        item.keyFor ?? (async () => item.keyValue ?? key),
        item.fileId ?? ARTIFACT_FILE_ID,
      ),
    );
    assert.deepEqual(rustFailure, tsFailure, item.name);
    assert.equal(rustFailure.name, "ContentDecryptionError", item.name);
  }
});

test("random-prefix artifact output is structurally comparable", async () => {
  const plaintext = artifactPlaintext(65_536);
  const first = sealArtifactInRust([plaintext]);
  const second = sealArtifactInRust([plaintext]);
  const firstBytes = Buffer.from(first.bytes, "hex");
  const secondBytes = Buffer.from(second.bytes, "hex");
  assert.equal(first.header.length, 38);
  assert.equal(second.header.length, 38);
  assert.notEqual(first.header.slice(-16), second.header.slice(-16));
  assert.deepEqual(
    artifactSegments(firstBytes).segments.map((segment) => segment.length),
    [ARTIFACT_SEGMENT + ARTIFACT_TAG, ARTIFACT_TAG],
  );
  assert.deepEqual(await openArtifactInTs([firstBytes]), plaintext);
  assert.deepEqual(await openArtifactInTs([secondBytes]), plaintext);

  const tsFirst = await sealArtifactInTs([plaintext]);
  const tsSecond = await sealArtifactInTs([plaintext]);
  assert.notDeepEqual(tsFirst.subarray(11, 19), tsSecond.subarray(11, 19));
  assert.deepEqual(openArtifactInRust([tsFirst]), plaintext);
  assert.deepEqual(openArtifactInRust([tsSecond]), plaintext);
});

test("artifact splits around header and segment boundaries open in both languages", async () => {
  const plaintext = artifactPlaintext(65_536);
  const rustSealed = Buffer.from(
    sealArtifactInRust([plaintext], { prefix: ARTIFACT_PREFIX }).bytes,
    "hex",
  );
  const tsSealed = await sealArtifactInTs([plaintext]);
  for (const sealed of [rustSealed, tsSealed]) {
    const headerLength = ARTIFACT_MAGIC.length + 1 + sealed[5] + 8;
    const splitPoints = [
      headerLength - 1,
      headerLength,
      headerLength + 1,
      headerLength + ARTIFACT_SEGMENT + ARTIFACT_TAG - 1,
      headerLength + ARTIFACT_SEGMENT + ARTIFACT_TAG,
      headerLength + ARTIFACT_SEGMENT + ARTIFACT_TAG + 1,
      sealed.length - 1,
    ];
    for (const split of splitPoints) {
      const chunks = [sealed.subarray(0, split), sealed.subarray(split)];
      assert.deepEqual(await openArtifactInTs(chunks), plaintext, `TypeScript split ${split}`);
      assert.deepEqual(openArtifactInRust(chunks), plaintext, `Rust split ${split}`);
    }
  }

  const small = artifactPlaintext(31);
  const smallSealed = Buffer.from(
    sealArtifactInRust([small], { prefix: ARTIFACT_PREFIX }).bytes,
    "hex",
  );
  assert.deepEqual(await openArtifactInTs(splitEvery(smallSealed, 1)), small);
  assert.deepEqual(openArtifactInRust(splitEvery(smallSealed, 1)), small);
});

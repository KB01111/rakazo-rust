// Cross-language proof for the proof-only content-crypto Rust crate.
//
// The TypeScript implementation stays authoritative. This harness starts the
// test-only Rust CLI, drives the real TypeScript functions through `tsx`, and
// checks both directions plus the public error text. All keys are synthetic.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createCipheriv } from "node:crypto";
import { existsSync } from "node:fs";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { ciphertextKeyId, decryptText, encryptText } from "../src/encryption/content-crypto.ts";
import { LocalKeyProvider } from "../src/encryption/content-keys.ts";
import "./content-artifact-cross.test.mjs";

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

const TEXT_VECTOR_PLAINTEXT = "hello\nworld \0 café 😀 漢字 e\u0301";
const TEXT_VECTOR_BODY =
  "AAECAwQFBgcICQoLL2e6d6rvtXT_LfOrsckbDOUVLhQA5Mf8GIFZJ_jEl5Jk3C-ZbHdC3HjWSKGsciCauFuS";
const WRAP_VECTOR_BODY =
  "DA0ODxAREhMUFRYXftV-uk9LS9gVLWMXhZTlG7e9H943K33moQKdvTytbKMB5mNLWt7rFGFxcHjAPbA-";

const key = {
  id: "key-1",
  spaceId: "space-1",
  version: 1,
  key: Buffer.from(Array.from({ length: 32 }, (_, index) => index)),
};
const location = {
  table: "messages",
  column: "blocks",
  rowId: "row-1",
  owner: "thread-1",
};
const masterKeyId = "master-test";
const masterKey = Buffer.from(Array.from({ length: 32 }, (_, index) => 0xa0 + index));
const dataKey = Buffer.from(Array.from({ length: 32 }, (_, index) => index));
const provider = new LocalKeyProvider([{ id: masterKeyId, key: masterKey }]);

const plaintexts = [
  "",
  "hello",
  "line\nbreak",
  "nul\0byte",
  "café",
  "😀",
  "漢字",
  "e\u0301",
  "a\0b\0c",
  "mixed 😀 漢字 café e\u0301 \0 end",
];

function cliKey(value) {
  return {
    id: value.id,
    spaceId: value.spaceId,
    version: value.version,
    key: value.key.toString("hex"),
  };
}

function cliLocation(value) {
  return {
    table: value.table,
    column: value.column,
    rowId: value.rowId,
    owner: value.owner,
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

function tsError(run) {
  try {
    run();
  } catch (error) {
    assert.ok(error instanceof Error);
    return { name: error.name, message: error.message };
  }
  assert.fail("expected an error");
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

function bodyOf(value) {
  const parts = value.split(":");
  assert.equal(parts[0], "rkz1");
  return parts.slice(2).join(":");
}

function tamper(value, index) {
  const parts = value.split(":");
  return `${parts[0]}:${parts[1]}:${tamperEncoded(bodyOf(value), index)}`;
}

function tamperEncoded(value, index) {
  const body = Buffer.from(value, "base64url");
  body[index < 0 ? body.length + index : index] ^= 1;
  return body.toString("base64url");
}

function encryptInRust(plaintext, keyValue = key, locationValue = location) {
  return rustOk({
    op: "encrypt_text",
    key: cliKey(keyValue),
    location: cliLocation(locationValue),
    plaintext,
  });
}

function decryptInRust(value, keyValue = key, locationValue = location) {
  return rustOk({
    op: "decrypt_text",
    key: cliKey(keyValue),
    location: cliLocation(locationValue),
    value,
  });
}

function decryptErrorInRust(value, keyValue = key, locationValue = location) {
  return rustError({
    op: "decrypt_text",
    key: cliKey(keyValue),
    location: cliLocation(locationValue),
    value,
  });
}

test("Rust ciphertext carries rkz1 and decrypts in TypeScript", () => {
  for (const plaintext of plaintexts) {
    const sealed = encryptInRust(plaintext);
    assert.equal(ciphertextKeyId(sealed), "key-1");
    assert.match(sealed, /^rkz1:key-1:[A-Za-z0-9_-]+$/);
    const encoded = bodyOf(sealed);
    const body = Buffer.from(encoded, "base64url");
    assert.equal(body.toString("base64url"), encoded, "body must be canonical base64url");
    assert.equal(body.length, 12 + Buffer.byteLength(plaintext, "utf8") + 16);
    assert.equal(decryptText(key, location, sealed), plaintext);
  }
});

test("Rust generates a fresh IV for every encryption", () => {
  const first = encryptInRust("same plaintext");
  const second = encryptInRust("same plaintext");
  assert.notEqual(first, second);
  assert.notDeepEqual(
    Buffer.from(bodyOf(first), "base64url").subarray(0, 12),
    Buffer.from(bodyOf(second), "base64url").subarray(0, 12),
  );
});

test("TypeScript ciphertext decrypts in Rust", () => {
  for (const plaintext of plaintexts) {
    const sealed = encryptText(key, location, plaintext);
    assert.equal(decryptInRust(sealed), plaintext);
  }
});

test("text errors carry the same public name and message", () => {
  const sealed = encryptInRust("bound value");
  const wrongId = { ...key, id: "key-2" };
  assert.deepEqual(
    decryptErrorInRust(sealed, wrongId),
    tsError(() => decryptText(wrongId, location, sealed)),
  );
  assert.deepEqual(
    decryptErrorInRust("not a ciphertext"),
    tsError(() => decryptText(key, location, "not a ciphertext")),
  );

  const wrongContexts = [
    { key: { ...key, spaceId: "space-2" }, location },
    { key, location: { ...location, table: "events" } },
    { key, location: { ...location, column: "payload" } },
    { key, location: { ...location, rowId: "row-2" } },
    { key, location: { ...location, owner: "thread-2" } },
    { key: { ...key, key: Buffer.alloc(32, 0x22) }, location },
  ];
  for (const context of wrongContexts) {
    assert.deepEqual(
      decryptErrorInRust(sealed, context.key, context.location),
      tsError(() => decryptText(context.key, context.location, sealed)),
    );
  }

  const tampered = [
    tamper(sealed, 0),
    tamper(sealed, 11),
    tamper(sealed, 12),
    tamper(sealed, -17),
    tamper(sealed, -1),
  ];
  for (const value of tampered) {
    assert.deepEqual(
      decryptErrorInRust(value),
      tsError(() => decryptText(key, location, value)),
    );
  }

  for (const value of ["rkz1:key-1:AAAA", "rkz1:key-1:!!!!", "rkz1:key-1:"]) {
    const rustFailure = decryptErrorInRust(value);
    assert.equal(rustFailure.name, "ContentDecryptionError");
    assert.equal(rustFailure.message, "Encrypted content could not be decrypted");
    const tsFailure = tsError(() => decryptText(key, location, value));
    assert.equal(tsFailure.name, "ContentDecryptionError");
    assert.equal(tsFailure.message, rustFailure.message);
  }
});

test("a fixed independent text vector decrypts in Rust", () => {
  const iv = Buffer.from("000102030405060708090a0b", "hex");
  const aad = Buffer.from(
    [
      "rakazo/content/v1",
      location.table,
      location.column,
      location.rowId,
      location.owner,
      key.spaceId,
    ].join("\0"),
  );
  const cipher = createCipheriv("aes-256-gcm", key.key, iv);
  cipher.setAAD(aad);
  const sealed = Buffer.concat([cipher.update(TEXT_VECTOR_PLAINTEXT, "utf8"), cipher.final()]);
  const value = `rkz1:${key.id}:${Buffer.concat([iv, sealed, cipher.getAuthTag()]).toString("base64url")}`;
  assert.equal(value, `rkz1:${key.id}:${TEXT_VECTOR_BODY}`);
  assert.equal(decryptInRust(value), TEXT_VECTOR_PLAINTEXT);
});

test("Rust-wrapped space keys unwrap in TypeScript", async () => {
  const first = rustOk({
    op: "wrap_key",
    master_key_id: masterKeyId,
    master_key: masterKey.toString("hex"),
    data_key: dataKey.toString("hex"),
    space_id: "space-1",
    version: 1,
  });
  const second = rustOk({
    op: "wrap_key",
    master_key_id: masterKeyId,
    master_key: masterKey.toString("hex"),
    data_key: dataKey.toString("hex"),
    space_id: "space-1",
    version: 1,
  });
  assert.equal(first.masterKeyId, masterKeyId);
  assert.match(first.wrappedKey, /^[A-Za-z0-9_-]+$/);
  assert.equal(Buffer.from(first.wrappedKey, "base64url").length, 12 + 32 + 16);
  assert.notEqual(first.wrappedKey, second.wrappedKey);

  for (const wrapped of [first, second]) {
    const opened = await provider.unwrap(wrapped, { spaceId: "space-1", version: 1 });
    assert.deepEqual(Buffer.from(opened), dataKey);
  }
});

test("TypeScript-wrapped space keys unwrap in Rust", async () => {
  const wrapped = await provider.wrap(dataKey, { spaceId: "space-1", version: 1 });
  const hex = rustOk({
    op: "unwrap_key",
    master_key: masterKey.toString("hex"),
    wrapped,
    space_id: "space-1",
    version: 1,
  });
  assert.equal(hex, dataKey.toString("hex"));
});

test("wrap errors carry the same public message", async () => {
  const wrapped = await provider.wrap(dataKey, { spaceId: "space-1", version: 1 });
  const otherProvider = new LocalKeyProvider([{ id: masterKeyId, key: Buffer.alloc(32, 0x33) }]);
  const cases = [
    {
      rust: { master_key: Buffer.alloc(32, 0x33).toString("hex"), space_id: "space-1", version: 1 },
      ts: () => otherProvider.unwrap(wrapped, { spaceId: "space-1", version: 1 }),
    },
    {
      rust: { master_key: masterKey.toString("hex"), space_id: "space-2", version: 1 },
      ts: () => provider.unwrap(wrapped, { spaceId: "space-2", version: 1 }),
    },
    {
      rust: { master_key: masterKey.toString("hex"), space_id: "space-1", version: 2 },
      ts: () => provider.unwrap(wrapped, { spaceId: "space-1", version: 2 }),
    },
  ];
  for (const { rust: context, ts } of cases) {
    const rustFailure = rustError({ op: "unwrap_key", wrapped, ...context });
    const tsFailure = await tsErrorAsync(ts);
    assert.equal(rustFailure.name, "Error");
    assert.equal(
      rustFailure.message,
      `Space key could not be unwrapped with master key ${masterKeyId}`,
    );
    assert.deepEqual(rustFailure, tsFailure);
  }

  for (const index of [0, 11, 12, -17, -1]) {
    const tampered = { ...wrapped, wrappedKey: tamperEncoded(wrapped.wrappedKey, index) };
    assert.deepEqual(
      rustError({
        op: "unwrap_key",
        master_key: masterKey.toString("hex"),
        wrapped: tampered,
        space_id: "space-1",
        version: 1,
      }),
      await tsErrorAsync(() => provider.unwrap(tampered, { spaceId: "space-1", version: 1 })),
    );
  }

  for (const length of [0, 1, 11, 12, 27, 28]) {
    const short = { ...wrapped, wrappedKey: Buffer.alloc(length).toString("base64url") };
    assert.deepEqual(
      rustError({
        op: "unwrap_key",
        master_key: masterKey.toString("hex"),
        wrapped: short,
        space_id: "space-1",
        version: 1,
      }),
      await tsErrorAsync(() => provider.unwrap(short, { spaceId: "space-1", version: 1 })),
    );
  }
});

test("a fixed independent wrap vector unwraps in Rust", () => {
  const iv = Buffer.from("0c0d0e0f1011121314151617", "hex");
  const aad = Buffer.from(["rakazo/space-key/v1", "space-1", "1"].join("\0"));
  const cipher = createCipheriv("aes-256-gcm", masterKey, iv);
  cipher.setAAD(aad);
  const sealed = Buffer.concat([cipher.update(dataKey), cipher.final()]);
  const wrappedKey = Buffer.concat([iv, sealed, cipher.getAuthTag()]).toString("base64url");
  assert.equal(wrappedKey, WRAP_VECTOR_BODY);
  assert.equal(
    rustOk({
      op: "unwrap_key",
      master_key: masterKey.toString("hex"),
      wrapped: { masterKeyId: masterKeyId, wrappedKey },
      space_id: "space-1",
      version: 1,
    }),
    dataKey.toString("hex"),
  );
});

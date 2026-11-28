// Transport helpers shared by the edge proofs. They keep the topology and Caddy-fronted gates on
// one implementation of the raw upgrade, SSE pump, SSE queue, ZIP reader, and cookie jar.
import { createHash, randomBytes } from "node:crypto";
import { request as httpRequest } from "node:http";
import { inflateRawSync } from "node:zlib";
import { setCookiesOf } from "./topology-presets.mjs";

export const delay = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/**
 * A cookie jar that keeps only unexpired cookies the server set. Expiry is recognised the same way
 * the topology proof always did: a `max-age=0` attribute or an empty value deletes the name.
 */
export function createCookieJar() {
  const cookies = new Map();
  function rememberCookies(response) {
    const list = setCookiesOf(response);
    for (const raw of list) {
      const [pair, ...attributes] = raw.split(";");
      const equals = pair.indexOf("=");
      if (equals <= 0) continue;
      const name = pair.slice(0, equals).trim();
      const value = pair.slice(equals + 1).trim();
      const expired = attributes.some((attribute) => /^\s*max-age=0\s*$/i.test(attribute));
      if (expired || value === "") cookies.delete(name);
      else cookies.set(name, value);
    }
    return list;
  }
  return {
    cookies,
    rememberCookies,
    cookieHeader: () => [...cookies].map(([name, value]) => `${name}=${value}`).join("; "),
  };
}

export function createEventQueue() {
  const items = [];
  let waiters = [];
  let failure;
  return {
    push(item) {
      if (failure) return;
      items.push(item);
      const pending = waiters;
      waiters = [];
      for (const waiter of pending) waiter.resolve();
    },
    fail(error) {
      if (failure) return;
      failure = error;
      const pending = waiters;
      waiters = [];
      for (const waiter of pending) waiter.reject(error);
    },
    drain() {
      items.length = 0;
    },
    async next(timeoutMs) {
      if (failure) throw failure;
      if (items.length) return items.shift();
      return new Promise((resolve, reject) => {
        const waiter = {};
        const timer = setTimeout(() => {
          waiters = waiters.filter((candidate) => candidate !== waiter);
          const timeout = new Error("timed out waiting for an SSE frame");
          timeout.name = "SseTimeoutError";
          process.stderr.write(`edge proof: sse timeout after ${timeoutMs}ms\n`);
          reject(timeout);
        }, timeoutMs);
        waiter.resolve = () => {
          clearTimeout(timer);
          resolve(items.shift());
        };
        waiter.reject = (error) => {
          clearTimeout(timer);
          reject(error);
        };
        waiters.push(waiter);
      });
    },
  };
}

export async function pumpSse(response, queue, controller) {
  const reader = response.body.getReader();
  const decoder = new TextDecoder();
  let buffer = "";
  try {
    while (true) {
      const { value, done } = await reader.read();
      if (done) return;
      buffer += decoder.decode(value, { stream: true });
      for (;;) {
        const boundary = buffer.indexOf("\n\n");
        if (boundary < 0) break;
        const block = buffer.slice(0, boundary);
        buffer = buffer.slice(boundary + 2);
        const lines = block.split("\n");
        const event = lines
          .find((line) => line.startsWith("event:"))
          ?.slice(6)
          .trim();
        const data = lines
          .filter((line) => line.startsWith("data:"))
          .map((line) => line.slice(5).trimStart())
          .join("\n");
        if (!data) continue;
        if (event === "error") {
          queue.fail(new Error(`stream error: ${data.slice(0, 500)}`));
          return;
        }
        try {
          const parsed = JSON.parse(data);
          if (parsed && typeof parsed === "object" && "json" in parsed) {
            queue.push(parsed.json);
          }
        } catch {
          // An unparseable frame is not a signal.
        }
      }
    }
  } catch (error) {
    if (controller.signal.aborted) return;
    queue.fail(error instanceof Error ? error : new Error(String(error)));
  }
}

export function httpUpgrade(base, path, options = {}) {
  const method = options.method ?? "GET";
  const headers = options.headers ?? {};
  return new Promise((resolve, reject) => {
    const key = randomBytes(16).toString("base64");
    let settled = false;
    const finish = (callback, value) => {
      if (settled) return;
      settled = true;
      callback(value);
    };
    const request = httpRequest({
      host: new URL(base).hostname,
      port: Number(new URL(base).port || 80),
      path,
      method,
      agent: false,
      headers: {
        Connection: "Upgrade",
        Upgrade: "websocket",
        "Sec-WebSocket-Version": "13",
        "Sec-WebSocket-Key": key,
        ...headers,
      },
    });
    request.setTimeout(5_000, () =>
      request.destroy(new Error(`upgrade timed out: ${method} ${path}`)),
    );
    request.on("error", (error) => finish(reject, error));
    request.on("upgrade", (response, socket, head) => {
      const expected = createHash("sha1")
        .update(`${key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11`)
        .digest("base64");
      finish(resolve, {
        status: response.statusCode,
        headers: response.headers,
        socket,
        head,
        expected,
      });
    });
    request.on("response", (response) => {
      let body = "";
      response.setEncoding("utf8");
      response.on("data", (chunk) => {
        body += chunk;
      });
      response.on("end", () =>
        finish(resolve, { status: response.statusCode, headers: response.headers, body }),
      );
      response.on("error", (error) => finish(reject, error));
    });
    request.end();
  });
}

export function pingPong(socket, payload, timeoutMs = 3_000) {
  return new Promise((resolve, reject) => {
    const mask = randomBytes(4);
    const frame = Buffer.alloc(2 + 4 + payload.length);
    frame[0] = 0x89;
    frame[1] = 0x80 | payload.length;
    mask.copy(frame, 2);
    for (let index = 0; index < payload.length; index += 1) {
      frame[6 + index] = payload[index] ^ mask[index % 4];
    }
    let buffered = Buffer.alloc(0);
    const onData = (chunk) => {
      buffered = Buffer.concat([buffered, chunk]);
      while (buffered.length >= 2) {
        const opcode = buffered[0] & 0x0f;
        const masked = (buffered[1] & 0x80) !== 0;
        let length = buffered[1] & 0x7f;
        let offset = 2;
        if (length === 126) {
          if (buffered.length < 4) return;
          length = buffered.readUInt16BE(2);
          offset = 4;
        } else if (length === 127) {
          if (buffered.length < 10) return;
          length = Number(buffered.readBigUInt64BE(2));
          offset = 10;
        }
        let maskKey;
        if (masked) {
          if (buffered.length < offset + 4) return;
          maskKey = buffered.subarray(offset, offset + 4);
          offset += 4;
        }
        if (buffered.length < offset + length) return;
        const data = Buffer.from(buffered.subarray(offset, offset + length));
        if (masked && maskKey) {
          for (let index = 0; index < data.length; index += 1) {
            data[index] ^= maskKey[index % 4];
          }
        }
        buffered = buffered.subarray(offset + length);
        if (opcode === 0x0a) {
          clearTimeout(timer);
          socket.off("data", onData);
          resolve(data.toString());
          return;
        }
        if (opcode === 0x08) {
          clearTimeout(timer);
          socket.off("data", onData);
          reject(new Error("socket closed before pong"));
          return;
        }
      }
    };
    const timer = setTimeout(() => {
      socket.off("data", onData);
      reject(new Error("no pong from the device socket"));
    }, timeoutMs);
    socket.on("data", onData);
    socket.write(frame);
  });
}

export function httpGet(url) {
  return new Promise((resolve, reject) => {
    const request = httpRequest(
      url,
      { method: "GET", agent: false, headers: { accept: "application/json" } },
      (response) => {
        const chunks = [];
        response.on("data", (chunk) => chunks.push(chunk));
        response.on("end", () =>
          resolve({
            status: response.statusCode,
            body: Buffer.concat(chunks).toString("utf8"),
          }),
        );
      },
    );
    request.on("error", reject);
    request.setTimeout(5_000, () => request.destroy(new Error(`GET ${url} timed out`)));
    request.end();
  });
}

export function zipEntryCount(bytes) {
  const eocd = bytes.lastIndexOf(Buffer.from([0x50, 0x4b, 0x05, 0x06]));
  if (eocd < 0 || eocd + 22 > bytes.length) return 0;
  return bytes.readUInt16LE(eocd + 10);
}

/**
 * Reads every entry of a small archive from its central directory, keeping the entry name, CRC32,
 * stored sizes, and uncompressed bytes. The account export uses stored or deflated entries; a data
 * descriptor after the payload does not matter because the central directory supplies the sizes.
 */
export function readZipEntries(bytes) {
  const eocd = bytes.lastIndexOf(Buffer.from([0x50, 0x4b, 0x05, 0x06]));
  if (eocd < 0 || eocd + 22 > bytes.length) throw new Error("zip has no central directory");
  const count = bytes.readUInt16LE(eocd + 10);
  const directorySize = bytes.readUInt32LE(eocd + 12);
  const directoryOffset = bytes.readUInt32LE(eocd + 16);
  if (count === 0xffff || directorySize === 0xffffffff || directoryOffset === 0xffffffff) {
    throw new Error("zip64 archives are not supported");
  }
  const entries = [];
  let offset = directoryOffset;
  for (let index = 0; index < count; index += 1) {
    if (offset + 46 > bytes.length || bytes.readUInt32LE(offset) !== 0x02014b50) {
      throw new Error(`zip central directory entry ${index} is malformed`);
    }
    const method = bytes.readUInt16LE(offset + 10);
    const crc32 = bytes.readUInt32LE(offset + 16);
    const compressedSize = bytes.readUInt32LE(offset + 20);
    const uncompressedSize = bytes.readUInt32LE(offset + 24);
    const nameLength = bytes.readUInt16LE(offset + 28);
    const extraLength = bytes.readUInt16LE(offset + 30);
    const commentLength = bytes.readUInt16LE(offset + 32);
    const localOffset = bytes.readUInt32LE(offset + 42);
    if (localOffset + 30 > bytes.length || bytes.readUInt32LE(localOffset) !== 0x04034b50) {
      throw new Error(`zip local header for entry ${index} is malformed`);
    }
    const name = bytes.subarray(offset + 46, offset + 46 + nameLength).toString("utf8");
    const localNameLength = bytes.readUInt16LE(localOffset + 26);
    const localExtraLength = bytes.readUInt16LE(localOffset + 28);
    const dataStart = localOffset + 30 + localNameLength + localExtraLength;
    const stored = bytes.subarray(dataStart, dataStart + compressedSize);
    if (stored.length !== compressedSize) throw new Error(`zip entry ${index} is truncated`);
    let body;
    if (method === 0) body = Buffer.from(stored);
    else if (method === 8) body = inflateRawSync(stored);
    else throw new Error(`zip entry ${index} uses unsupported compression method ${method}`);
    if (body.length !== uncompressedSize) {
      throw new Error(
        `zip entry ${index} inflated to ${body.length} bytes, expected ${uncompressedSize}`,
      );
    }
    entries.push({ name, method, crc32, compressedSize, uncompressedSize, body });
    offset += 46 + nameLength + extraLength + commentLength;
  }
  return entries;
}

/** JSON with object keys sorted, so two exports compare independently of property order. */
function stableJson(value) {
  if (Array.isArray(value)) return `[${value.map(stableJson).join(",")}]`;
  if (value && typeof value === "object") {
    return `{${Object.keys(value)
      .sort()
      .map((key) => `${JSON.stringify(key)}:${stableJson(value[key])}`)
      .join(",")}}`;
  }
  return JSON.stringify(value);
}

/** The manifest is the one entry that cannot be byte-equal: each export stamps its own time. */
function manifestWithoutExportedAt(entry) {
  let manifest;
  try {
    manifest = JSON.parse(entry.body.toString("utf8"));
  } catch {
    throw new Error("manifest.json is not valid JSON");
  }
  if (!manifest || typeof manifest !== "object" || Array.isArray(manifest)) {
    throw new Error("manifest.json is not valid JSON");
  }
  const { exportedAt: _exportedAt, ...rest } = manifest;
  return stableJson(rest);
}

/** The first entry for each name, with its original index, and whether a name repeated. */
function uniqueEntries(entries) {
  const seen = new Set();
  const unique = [];
  for (const [index, entry] of entries.entries()) {
    if (seen.has(entry.name)) continue;
    seen.add(entry.name);
    unique.push({ entry, index });
  }
  return { unique, duplicated: unique.length !== entries.length };
}

/**
 * Compares two account-export archives by entry name. Every non-manifest entry must match in
 * uncompressed bytes, central-directory CRC32, and size; the manifest may differ only in
 * `exportedAt`. Duplicate names in either archive are rejected, and both directions are checked so
 * each side must account for the other's entries. `problem` names the first mismatch by index or by
 * a generic label, never by entry name, because export names contain account or space ids.
 */
export function compareZipArchives(leftBytes, rightBytes) {
  const left = readZipEntries(leftBytes);
  const right = readZipEntries(rightBytes);
  const leftView = uniqueEntries(left);
  const rightView = uniqueEntries(right);
  const leftByName = new Map(leftView.unique.map(({ entry }) => [entry.name, entry]));
  const rightByName = new Map(rightView.unique.map(({ entry }) => [entry.name, entry]));
  let problem;
  let payloadsEqual = true;
  let manifestEqualIgnoringExportedAt = true;
  if (leftView.duplicated || rightView.duplicated) {
    payloadsEqual = false;
    problem = "an archive has duplicate entry names";
  }
  const leftManifest = leftByName.get("manifest.json");
  const rightManifest = rightByName.get("manifest.json");
  if (!leftManifest || !rightManifest) {
    manifestEqualIgnoringExportedAt = false;
    problem ??= "an archive has no manifest.json";
  } else if (manifestWithoutExportedAt(leftManifest) !== manifestWithoutExportedAt(rightManifest)) {
    manifestEqualIgnoringExportedAt = false;
    problem ??= "the manifests differ beyond exportedAt";
  }
  let payloadEntriesCompared = 0;
  for (const { entry, index } of leftView.unique) {
    if (entry.name === "manifest.json") continue;
    const other = rightByName.get(entry.name);
    if (!other) {
      payloadsEqual = false;
      problem ??= `Caddy archive entry ${index} is missing from the direct Node archive`;
      continue;
    }
    if (entry.crc32 !== other.crc32 || entry.uncompressedSize !== other.uncompressedSize) {
      payloadsEqual = false;
      problem ??= `Caddy archive entry ${index} differs from the direct Node archive in size or CRC32`;
      continue;
    }
    if (!entry.body.equals(other.body)) {
      payloadsEqual = false;
      problem ??= `Caddy archive entry ${index} differs from the direct Node archive`;
      continue;
    }
    payloadEntriesCompared += 1;
  }
  for (const { entry, index } of rightView.unique) {
    if (entry.name === "manifest.json") continue;
    if (!leftByName.has(entry.name)) {
      payloadsEqual = false;
      problem ??= `direct Node archive entry ${index} is missing from the Caddy archive`;
    }
  }
  return {
    entries: left.length,
    otherEntries: right.length,
    entryCountsEqual: left.length === right.length,
    payloadEntriesCompared,
    payloadsEqual,
    manifestEqualIgnoringExportedAt,
    problem,
  };
}

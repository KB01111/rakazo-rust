// Caddy-fronted edge preview proof. Run inside the Compose API container with Node 24:
//   docker compose -p <project> -f infra/compose/docker-compose.topology.yml \
//     -f infra/compose/docker-compose.edge-preview.yml run --rm --no-deps -T api \
//     node /app/scripts/edge/caddy-preview-proof.mjs
//
// PREVIEW_EXPECT is `rust` for the live routes and `node` after the one-config rollback.
// PREVIEW_SCOPE is `full` or `quick` (health, claims, signup, presets only).
//
// The script talks to Caddy, and directly to Node and the Rust health service only to compare
// replies. It uses synthetic data, never prints the session cookie or the device bearer token, and
// reports only redaction canaries (safe synthetic strings) for the access-log check.
import { randomBytes } from "node:crypto";
import {
  createCookieJar,
  createEventQueue,
  delay,
  httpGet,
  httpUpgrade,
  pingPong,
  pumpSse,
  readZipEntries,
} from "./edge-proof-helpers.mjs";
import { cookieNames, proveSourcePresets } from "./topology-presets.mjs";

const PREVIEW = (process.env.PREVIEW_BASE_URL ?? "http://caddy:8080").replace(/\/+$/, "");
const API = (process.env.API_BASE_URL ?? "http://api:3100").replace(/\/+$/, "");
const configuredOrigin = process.env.BETTER_AUTH_URL ?? process.env.WEB_ORIGIN ?? "";
if (!configuredOrigin) throw new Error("BETTER_AUTH_URL or WEB_ORIGIN is required");
const ORIGIN = new URL(configuredOrigin).origin;
const EXPECT = process.env.PREVIEW_EXPECT === "node" ? "node" : "rust";
const SCOPE = process.env.PREVIEW_SCOPE === "quick" ? "quick" : "full";
if (!PREVIEW.startsWith("http://")) {
  throw new Error(`PREVIEW_BASE_URL must be http:// (got ${PREVIEW})`);
}

const jar = createCookieJar();
const { cookies, cookieHeader, rememberCookies } = jar;
let step = "start";
const mark = (name) => {
  step = name;
  process.stderr.write(`edge preview proof: ${name}\n`);
};
const assert = (condition, message) => {
  if (!condition) throw new Error(message);
};

const crossOrigin = { headers: { origin: ORIGIN } };

/** The Rust health service sends no Node CORS headers; Node's global middleware always does. */
function assertOwnership(label, response) {
  const cors = response.headers.get("access-control-allow-origin");
  if (EXPECT === "rust") {
    assert(cors === null, `${label} carries Node CORS (${cors}); it did not reach Rust`);
  } else {
    assert(cors === ORIGIN, `${label} CORS is ${cors}; the rollback did not reach Node`);
  }
}

async function postTo(base, path, body, headers = {}) {
  const response = await fetch(`${base}${path}`, {
    method: "POST",
    headers: { "content-type": "application/json", ...headers },
    body: JSON.stringify(body),
  });
  const setCookies = rememberCookies(response);
  const text = await response.text();
  let json;
  try {
    json = JSON.parse(text);
  } catch {
    json = undefined;
  }
  return { response, setCookies, text, json };
}

const post = (path, body, headers = {}) => postTo(PREVIEW, path, body, headers);

async function waitForPreview() {
  const deadline = Date.now() + 30_000;
  let last = "no attempt";
  while (Date.now() < deadline) {
    try {
      const [health, ready] = await Promise.all([
        fetch(`${PREVIEW}/health`),
        fetch(`${PREVIEW}/ready`),
      ]);
      if (health.ok && ready.ok) return;
      last = `health ${health.status}, ready ${ready.status}`;
    } catch (error) {
      last = error instanceof Error ? error.message : String(error);
    }
    await delay(250);
  }
  throw new Error(`Caddy did not answer GET /health and GET /ready: ${last}`);
}

async function rpcAt(base, procedure, input, headers = {}) {
  const { response, text, json } = await postTo(
    base,
    `/rpc/${procedure}`,
    input === undefined ? {} : { json: input },
    { origin: ORIGIN, cookie: cookieHeader(), ...headers },
  );
  assert(
    response.status === 200,
    `rpc ${procedure} answered ${response.status}: ${text.slice(0, 500)}`,
  );
  assert(
    json && Object.hasOwn(json, "json"),
    `rpc ${procedure} reply is not {json}: ${text.slice(0, 500)}`,
  );
  return json.json;
}

const rpc = (procedure, input, headers = {}) => rpcAt(PREVIEW, procedure, input, headers);

async function proveHealth(report) {
  mark("health");
  const directHealth = await fetch(`${API}/health`, crossOrigin);
  const directHealthBody = await directHealth.text();
  assert(directHealth.status === 200, `direct Node /health answered ${directHealth.status}`);
  assert(directHealthBody === '{"ok":true}', `direct Node /health body is ${directHealthBody}`);
  assert(
    directHealth.headers.get("access-control-allow-origin") === ORIGIN,
    `direct Node /health CORS is ${directHealth.headers.get("access-control-allow-origin")}`,
  );

  const health = await fetch(`${PREVIEW}/health`, crossOrigin);
  const healthBody = await health.text();
  assert(health.status === 200, `Caddy /health answered ${health.status}`);
  assert(
    (health.headers.get("content-type") ?? "").startsWith("application/json"),
    `Caddy /health content-type is ${health.headers.get("content-type")}`,
  );
  assert(healthBody === '{"ok":true}', `Caddy /health body is ${healthBody}`);
  assertOwnership("Caddy /health", health);
  const healthHead = await fetch(`${PREVIEW}/health`, { method: "HEAD", ...crossOrigin });
  assert(healthHead.status === 200, `Caddy HEAD /health answered ${healthHead.status}`);
  assert((await healthHead.text()) === "", "Caddy HEAD /health returned a body");
  assertOwnership("Caddy HEAD /health", healthHead);

  const directReady = await fetch(`${API}/ready`, crossOrigin);
  const directReadyBody = await directReady.text();
  assert(directReady.status === 200, `direct Node /ready answered ${directReady.status}`);
  assert(
    directReady.headers.get("access-control-allow-origin") === ORIGIN,
    `direct Node /ready CORS is ${directReady.headers.get("access-control-allow-origin")}`,
  );

  const ready = await fetch(`${PREVIEW}/ready`, crossOrigin);
  const readyBody = await ready.text();
  assert(ready.status === 200, `Caddy /ready answered ${ready.status}`);
  assert(
    (ready.headers.get("content-type") ?? "").startsWith("application/json"),
    `Caddy /ready content-type is ${ready.headers.get("content-type")}`,
  );
  assert(readyBody === '{"ok":true,"degraded":false}', `Caddy /ready body is ${readyBody}`);
  assert(
    readyBody === directReadyBody,
    `Caddy /ready ${readyBody} differs from Node ${directReadyBody}`,
  );
  assertOwnership("Caddy /ready", ready);
  const readyHead = await fetch(`${PREVIEW}/ready`, { method: "HEAD", ...crossOrigin });
  assert(readyHead.status === 200, `Caddy HEAD /ready answered ${readyHead.status}`);
  assert((await readyHead.text()) === "", "Caddy HEAD /ready returned a body");
  assertOwnership("Caddy HEAD /ready", readyHead);

  // A query string is not an exact health target: Node owns it whatever the edge routes.
  const queryHealth = await fetch(`${PREVIEW}/health?x=1`, crossOrigin);
  const queryHealthBody = await queryHealth.text();
  assert(queryHealth.status === 200, `Caddy /health?x=1 answered ${queryHealth.status}`);
  assert(queryHealthBody === '{"ok":true}', `Caddy /health?x=1 body is ${queryHealthBody}`);
  assert(
    queryHealth.headers.get("access-control-allow-origin") === ORIGIN,
    "Caddy /health?x=1 did not reach Node",
  );

  const fallback = await fetch(`${PREVIEW}/api/devices/connect`);
  assert(
    fallback.status === 426,
    `Caddy GET /api/devices/connect answered ${fallback.status}, expected Node 426`,
  );

  report.steps.health = {
    edge: 200,
    ready: 200,
    healthBody,
    readyBody,
    headHealth: 200,
    headReady: 200,
    directNodeHealth: 200,
    directNodeReady: 200,
    ownedBy: EXPECT,
    queryFallbackToNode: 200,
    nodeOnlyFallback: 426,
    routedBy:
      EXPECT === "rust"
        ? "access-control-allow-origin absent through Caddy and present on direct Node"
        : "access-control-allow-origin present through Caddy after the rollback",
  };
}

async function proveClaims(report) {
  mark("claims");
  const directClaims = await fetch(`${API}/api/v1/integration-claims`, crossOrigin);
  const directClaimsBody = await directClaims.text();
  assert(directClaims.status === 200, `direct Node claims answered ${directClaims.status}`);
  assert(
    directClaims.headers.get("cache-control") === "public, max-age=300",
    `direct Node claims cache-control is ${directClaims.headers.get("cache-control")}`,
  );
  assert(
    directClaims.headers.get("access-control-allow-origin") === ORIGIN,
    "direct Node claims is missing its CORS header",
  );
  const seeded = JSON.parse(directClaimsBody);
  assert(
    Array.isArray(seeded.claims) && seeded.claims.length === 1,
    `direct Node claims seeded ${JSON.stringify(seeded)}`,
  );
  assert(
    seeded.claims[0].slug === "topology-claims" &&
      seeded.claims[0].website === "https://new.rakazo.test",
    `direct Node claims are ${JSON.stringify(seeded.claims[0])}`,
  );

  const claims = await fetch(`${PREVIEW}/api/v1/integration-claims`, crossOrigin);
  const claimsBody = await claims.text();
  assert(claims.status === 200, `Caddy claims answered ${claims.status}`);
  assert(
    (claims.headers.get("content-type") ?? "").startsWith("application/json"),
    `Caddy claims content-type is ${claims.headers.get("content-type")}`,
  );
  assert(
    claims.headers.get("cache-control") === "public, max-age=300",
    `Caddy claims cache-control is ${claims.headers.get("cache-control")}`,
  );
  assert(
    claimsBody === directClaimsBody,
    `Caddy claims ${claimsBody} differs from Node ${directClaimsBody}`,
  );
  assertOwnership("Caddy claims", claims);
  const claimsJson = JSON.parse(claimsBody);
  assert(
    Object.keys(claimsJson.claims[0]).join(",") === "slug,website",
    `Caddy claims field order is ${Object.keys(claimsJson.claims[0]).join(",")}`,
  );

  const claimsHead = await fetch(`${PREVIEW}/api/v1/integration-claims`, {
    method: "HEAD",
    ...crossOrigin,
  });
  assert(claimsHead.status === 200, `Caddy HEAD claims answered ${claimsHead.status}`);
  assert((await claimsHead.text()) === "", "Caddy HEAD claims returned a body");
  assert(
    claimsHead.headers.get("cache-control") === "public, max-age=300",
    `Caddy HEAD claims cache-control is ${claimsHead.headers.get("cache-control")}`,
  );
  assertOwnership("Caddy HEAD claims", claimsHead);

  for (const [label, path, init] of [
    ["POST", "/api/v1/integration-claims", { method: "POST" }],
    ["encoded", "/api/v1/integration%2Dclaims", {}],
    ["query", "/api/v1/integration-claims?x=1", {}],
  ]) {
    const direct = await fetch(`${API}${path}`, { ...init, ...crossOrigin });
    const directBody = await direct.text();
    const through = await fetch(`${PREVIEW}${path}`, { ...init, ...crossOrigin });
    const throughBody = await through.text();
    assert(
      through.status === direct.status,
      `Caddy ${label} claims answered ${through.status}, Node ${direct.status}`,
    );
    assert(
      throughBody === directBody,
      `Caddy ${label} claims body ${throughBody} differs from Node ${directBody}`,
    );
    assert(
      through.headers.get("access-control-allow-origin") === ORIGIN,
      `Caddy ${label} claims did not reach Node`,
    );
  }

  report.steps.claims = {
    edge: 200,
    directNode: 200,
    body: claimsBody,
    oneClaim: true,
    newestWebsite: "https://new.rakazo.test",
    nullWebsiteSkipped: true,
    cacheControl: "public, max-age=300",
    head: 200,
    postStayedOnNode: true,
    encodedStayedOnNode: true,
    queryStayedOnNode: true,
    ownedBy: EXPECT,
  };
}

/**
 * Send unique synthetic canaries in every channel the production access-log filters redact, so the
 * harness can assert none of them reach the Caddy log. The claim GET stays a Node fallback with a
 * token query, which exercises the URI redaction too.
 */
async function sendRedactionCanaries(report) {
  mark("redaction-canaries");
  const canaries = {
    cookie: `preview-canary-cookie-${randomBytes(8).toString("hex")}`,
    authorization: `preview-canary-auth-${randomBytes(8).toString("hex")}`,
    referer: `preview-canary-referer-${randomBytes(8).toString("hex")}`,
    uri: `preview-canary-uri-${randomBytes(8).toString("hex")}`,
  };
  const response = await fetch(
    `${PREVIEW}/api/v1/integration-claims?token=${encodeURIComponent(canaries.uri)}`,
    {
      headers: {
        origin: ORIGIN,
        cookie: `preview_canary_cookie=${canaries.cookie}`,
        authorization: `Bearer ${canaries.authorization}`,
        referer: `https://preview.rakazo.test/${canaries.referer}`,
      },
    },
  );
  assert(response.status === 200, `canary claims request answered ${response.status}`);
  await response.arrayBuffer();
  report.canaries = canaries;
}

async function proveSignup(report) {
  mark("signup");
  const email = `edge-preview-${Date.now()}-${randomBytes(4).toString("hex")}@rakazo.test`;
  const signup = await post(
    "/api/auth/sign-up/email",
    { email, password: "password12", name: "Edge Preview" },
    { origin: ORIGIN },
  );
  assert(
    signup.response.status === 200,
    `signup answered ${signup.response.status}: ${signup.text.slice(0, 500)}`,
  );
  assert(signup.setCookies.length >= 2, "signup returned fewer than two Set-Cookie headers");
  const sessionCookie = signup.setCookies.find((value) =>
    /^(?:__Secure-)?better-auth\.session_token=/.test(value),
  );
  const lastSignInCookie = signup.setCookies.find((value) => /^rakazo_last_sign_in=/.test(value));
  assert(
    sessionCookie,
    `no session_token Set-Cookie; saw ${cookieNames(signup.setCookies).join(", ")}`,
  );
  assert(
    lastSignInCookie,
    `no rakazo_last_sign_in Set-Cookie; saw ${cookieNames(signup.setCookies).join(", ")}`,
  );
  const session = {
    httpOnly: /;\s*httponly/i.test(sessionCookie),
    pathRoot: /;\s*path=\//i.test(sessionCookie),
    sameSiteLax: /;\s*samesite=lax/i.test(sessionCookie),
  };
  assert(session.httpOnly, "session cookie is not HttpOnly");
  assert(session.pathRoot, "session cookie path is not /");
  assert(session.sameSiteLax, "session cookie SameSite is not Lax");
  const lastSignIn = {
    present: true,
    httpOnly: /;\s*httponly/i.test(lastSignInCookie),
    pathRoot: /;\s*path=\//i.test(lastSignInCookie),
    sameSiteLax: /;\s*samesite=lax/i.test(lastSignInCookie),
  };
  // The page reads this cookie to preselect the last provider, so it must not be HttpOnly.
  assert(!lastSignIn.httpOnly, "rakazo_last_sign_in is HttpOnly; the page cannot read it");
  assert(lastSignIn.pathRoot, "rakazo_last_sign_in path is not /");
  assert(lastSignIn.sameSiteLax, "rakazo_last_sign_in SameSite is not Lax");
  assert(cookieHeader().includes("session_token="), "cookie jar does not hold the session cookie");
  report.steps.signup = {
    status: 200,
    setCookieCount: signup.setCookies.length,
    cookieNames: cookieNames(signup.setCookies),
    session,
    lastSignIn,
  };
  return email;
}

async function provePresets(report) {
  mark("presets");
  report.steps.presets = await proveSourcePresets({
    api: API,
    edge: PREVIEW,
    origin: ORIGIN,
    cookieHeader,
    cookies,
    assert,
    rememberCookies,
    expectRust: EXPECT === "rust",
  });
}

async function proveRpc(report, email) {
  mark("rpc");
  const me = await rpc("me");
  // The account identifiers stay local; public evidence records only that they matched.
  assert(me.email === email, "me returned another account");
  assert(typeof me.userId === "string" && me.userId.length > 0, "me returned no userId");
  assert(typeof me.spaceId === "string" && me.spaceId.length > 0, "me returned no spaceId");
  const space = { "x-rakazo-space-id": me.spaceId };
  report.steps.rpc = {
    procedure: "me",
    emailMatches: true,
    userIdPresent: true,
    spaceIdPresent: true,
  };
  return { space, userId: me.userId };
}

async function proveStream(report, space) {
  mark("stream");
  const controller = new AbortController();
  const streamPromise = fetch(`${PREVIEW}/rpc/notifications/subscribe`, {
    method: "POST",
    headers: {
      "content-type": "application/json",
      accept: "text/event-stream",
      origin: ORIGIN,
      cookie: cookieHeader(),
      ...space,
    },
    body: "{}",
    signal: controller.signal,
  });
  // ORPC sends the response headers with the first event. Trigger one immediately instead of
  // waiting for the 20-second heartbeat, which would otherwise keep `fetch` unresolved.
  await rpc("preferences/update", { chatPreferences: { streamReplies: true } }, space);
  const headerTimer = setTimeout(
    () => controller.abort(new Error("stream headers timed out")),
    5_000,
  );
  let stream;
  try {
    stream = await streamPromise;
  } finally {
    clearTimeout(headerTimer);
  }
  if (stream.status !== 200) {
    throw new Error(
      `notifications/subscribe answered ${stream.status}: ${(await stream.text()).slice(0, 500)}`,
    );
  }
  assert(
    (stream.headers.get("content-type") ?? "").startsWith("text/event-stream"),
    `stream content-type is ${stream.headers.get("content-type")}`,
  );
  const queue = createEventQueue();
  const pump = pumpSse(stream, queue, controller).catch((error) => {
    queue.fail(error instanceof Error ? error : new Error(String(error)));
  });
  const startedAt = Date.now();
  const first = await queue.next(3_000);
  const firstFrameMs = Date.now() - startedAt;
  assert(
    typeof first.type === "string",
    `first stream frame has no type: ${JSON.stringify(first)}`,
  );
  const initialTypes = new Set([first.type]);
  const quiet = Date.now() + 750;
  while (Date.now() < quiet) {
    try {
      initialTypes.add((await queue.next(Math.max(1, quiet - Date.now()))).type);
    } catch (error) {
      if (error instanceof Error && error.name === "SseTimeoutError") break;
      throw error;
    }
  }
  queue.drain();
  const live = [];
  for (const value of [false, true]) {
    await rpc("preferences/update", { chatPreferences: { streamReplies: value } }, space);
    const deadline = Date.now() + 5_000;
    let frame;
    while (Date.now() < deadline) {
      try {
        const next = await queue.next(Math.max(1, deadline - Date.now()));
        if (next.type === "preferences") {
          frame = next;
          break;
        }
      } catch (error) {
        if (error instanceof Error && error.name === "SseTimeoutError") break;
        throw error;
      }
    }
    assert(frame, `no live preferences frame after preferences/update (${value})`);
    live.push(frame.type);
  }
  controller.abort();
  await pump.catch(() => undefined);
  const afterAbort = await fetch(`${PREVIEW}/health`);
  assert(afterAbort.ok, `Caddy /health failed after the stream abort: ${afterAbort.status}`);
  report.steps.stream = {
    firstFrameMs,
    initialTypes: [...initialTypes].sort(),
    liveFrames: live.length,
    afterAbort: 200,
    transport: "Caddy flush_interval -1",
  };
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
  const manifest = JSON.parse(entry.body.toString("utf8"));
  const { exportedAt: _exportedAt, ...rest } = manifest;
  return stableJson(rest);
}

async function downloadExport(base, token) {
  const response = await fetch(`${base}/api/account/export?token=${encodeURIComponent(token)}`, {
    redirect: "manual",
  });
  assert(
    response.status === 200,
    `account export from ${new URL(base).host} answered ${response.status}`,
  );
  return {
    type: response.headers.get("content-type") ?? "",
    disposition: response.headers.get("content-disposition") ?? "",
    cache: response.headers.get("cache-control") ?? "",
    bytes: Buffer.from(await response.arrayBuffer()),
  };
}

async function proveExport(report, space) {
  mark("export");
  const confirmation = await post(
    "/api/auth/confirm-identity",
    { password: "password12" },
    { origin: ORIGIN, cookie: cookieHeader() },
  );
  assert(
    confirmation.response.status === 200 && confirmation.json?.success === true,
    `confirm-identity answered ${confirmation.response.status}: ${confirmation.text.slice(0, 500)}`,
  );
  const exported = await rpc("export/accountToken", undefined, space);
  assert(
    typeof exported.token === "string" && exported.token.length >= 20,
    "export/accountToken returned no token",
  );
  const archive = await downloadExport(PREVIEW, exported.token);
  const { type, disposition, cache, bytes } = archive;
  assert(type === "application/zip", `export content-type is ${type}`);
  assert(
    /^attachment; filename="rakazo-export-\d{4}-\d{2}-\d{2}\.zip"$/.test(disposition),
    `export disposition is ${disposition}`,
  );
  assert(/no-store/i.test(cache), `export cache-control is ${cache}`);
  assert(
    bytes.length > 22 &&
      bytes[0] === 0x50 &&
      bytes[1] === 0x4b &&
      bytes[2] === 0x03 &&
      bytes[3] === 0x04,
    "export is not a zip",
  );
  assert(bytes.includes(Buffer.from("manifest.json")), "zip has no manifest.json");
  const entries = readZipEntries(bytes);
  assert(entries.length > 0, `zip central directory has ${entries.length} entries`);

  // The same session cookie and Origin against the direct Node port must produce the same payload.
  const directExport = await rpcAt(API, "export/accountToken", undefined, space);
  assert(
    typeof directExport.token === "string" && directExport.token.length >= 20,
    "direct Node export/accountToken returned no token",
  );
  const directArchive = await downloadExport(API, directExport.token);
  const directEntries = readZipEntries(directArchive.bytes);
  assert(
    entries.length === directEntries.length,
    `Caddy archive has ${entries.length} entries; direct Node has ${directEntries.length}`,
  );
  const caddyByName = new Map(entries.map((entry) => [entry.name, entry]));
  let payloadsCompared = 0;
  for (const [index, direct] of directEntries.entries()) {
    const caddy = caddyByName.get(direct.name);
    assert(caddy, `direct Node archive entry ${index} is missing from the Caddy archive`);
    if (direct.name === "manifest.json") {
      assert(
        manifestWithoutExportedAt(direct) === manifestWithoutExportedAt(caddy),
        "the manifests differ beyond exportedAt",
      );
      continue;
    }
    assert(
      direct.crc32 === caddy.crc32 && direct.uncompressedSize === caddy.uncompressedSize,
      `direct Node archive entry ${index} differs in size or CRC32`,
    );
    assert(direct.body.equals(caddy.body), `direct Node archive entry ${index} differs from Caddy`);
    payloadsCompared += 1;
  }
  report.steps.export = {
    bytes: bytes.length,
    directNodeBytes: directArchive.bytes.length,
    entries: entries.length,
    entryCountsEqual: true,
    payloadsEqual: true,
    payloadEntriesCompared: payloadsCompared,
    manifestEqualIgnoringExportedAt: true,
    type,
    disposition,
  };
}

async function proveDevice(report, userId) {
  mark("device");
  const pair = await post(
    "/api/devices/pair",
    { name: "Edge Preview", platform: "linux" },
    { origin: ORIGIN, cookie: cookieHeader() },
  );
  assert(
    pair.response.status === 201,
    `device pair answered ${pair.response.status}: ${pair.text.slice(0, 500)}`,
  );
  assert(pair.json && pair.json.userId === userId, "device pair returned another user");
  assert(/^[a-f0-9]{64}$/.test(pair.json.token), "device token is not 64 hex");
  const device = pair.json;

  const plain = await fetch(`${PREVIEW}/api/devices/connect`);
  assert(
    plain.status === 426,
    `plain GET /api/devices/connect answered ${plain.status}, expected 426`,
  );

  const socket = await httpUpgrade(PREVIEW, "/api/devices/connect", {
    headers: { authorization: `Bearer ${device.token}` },
  });
  assert(socket.status === 101, `device upgrade answered ${socket.status}, expected 101`);
  assert(
    String(socket.headers.upgrade ?? "").toLowerCase() === "websocket",
    `upgrade header is ${socket.headers.upgrade}`,
  );
  assert(
    /upgrade/i.test(String(socket.headers.connection ?? "")),
    `connection header is ${socket.headers.connection}`,
  );
  assert(
    socket.headers["sec-websocket-accept"] === socket.expected,
    "sec-websocket-accept mismatch",
  );
  const pong = await pingPong(socket.socket, Buffer.from("edge-preview"));
  assert(pong === "edge-preview", `pong was ${JSON.stringify(pong)}`);
  socket.socket.destroy();

  const unknown = await httpUpgrade(PREVIEW, "/api/devices/connect", {
    headers: { authorization: `Bearer ${"c".repeat(64)}` },
  });
  assert(unknown.status === 401, `unknown device token answered ${unknown.status}, expected 401`);
  assert(
    !("x-rakazo-device-revoked" in unknown.headers),
    "unknown token unexpectedly carries a revocation reason",
  );

  const extra = await httpUpgrade(PREVIEW, "/api/devices/connect/extra", {
    headers: { authorization: `Bearer ${device.token}` },
  });
  assert(
    extra.status === 404,
    `GET /api/devices/connect/extra answered ${extra.status}, expected 404`,
  );
  const trailing = await httpUpgrade(PREVIEW, "/api/devices/connect/", {
    headers: { authorization: `Bearer ${device.token}` },
  });
  assert(
    trailing.status === 404,
    `GET /api/devices/connect/ answered ${trailing.status}, expected 404`,
  );
  const wrongMethod = await httpUpgrade(PREVIEW, "/api/devices/connect", {
    method: "POST",
    headers: { authorization: `Bearer ${device.token}` },
  });
  assert(
    wrongMethod.status === 404,
    `POST /api/devices/connect upgrade answered ${wrongMethod.status}, expected 404`,
  );

  const internal = await fetch(`${PREVIEW}/internal/health`);
  assert(
    internal.status === 404,
    `Caddy /internal/health answered ${internal.status}, expected 404`,
  );
  const encodedInternal = await fetch(`${PREVIEW}/%69nternal/health`);
  assert(
    encodedInternal.status === 404,
    `Caddy /%69nternal/health answered ${encodedInternal.status}, expected 404`,
  );
  // Node's `fetch` sends `sec-fetch-mode: cors`, which the intentional private-peer guard refuses.
  // Use the plain HTTP client so this is not mistaken for a browser request.
  const direct = await httpGet(`${API}/internal/health`);
  let directBody;
  try {
    directBody = JSON.parse(direct.body);
  } catch {
    directBody = undefined;
  }
  assert(
    direct.status === 200 && directBody?.ok === true,
    `direct /internal/health answered ${direct.status}`,
  );

  report.steps.device = {
    paired: true,
    upgrade: 101,
    pong: true,
    plainGet: 426,
    unknownToken: 401,
    extraPath: 404,
    trailingSlash: 404,
    wrongMethod: 404,
  };
  report.steps.internal = {
    health: 404,
    encodedHealth: 404,
    directHealth: 200,
  };
  return device;
}

async function proveRevocation(report, device) {
  mark("signout");
  const signOut = await post("/api/auth/sign-out", {}, { origin: ORIGIN, cookie: cookieHeader() });
  assert(
    signOut.response.status === 200,
    `sign-out answered ${signOut.response.status}: ${signOut.text.slice(0, 500)}`,
  );
  let revoked;
  for (let attempt = 0; attempt < 15; attempt += 1) {
    revoked = await httpUpgrade(PREVIEW, "/api/devices/connect", {
      headers: { authorization: `Bearer ${device.token}` },
    });
    if (revoked.status === 101) revoked.socket.destroy();
    if (revoked.status === 401 && revoked.headers["x-rakazo-device-revoked"] === "session-ended")
      break;
    await delay(200);
  }
  assert(revoked.status === 401, `revoked device upgrade answered ${revoked.status}, expected 401`);
  assert(
    revoked.headers["x-rakazo-device-revoked"] === "session-ended",
    `revocation header is ${revoked.headers["x-rakazo-device-revoked"]}`,
  );
  report.steps.revocation = { upgrade: 401, reason: "session-ended" };
}

/**
 * Rate limiting depends on a real client identity. Caddy replaces any client-sent
 * X-Forwarded-For with the address it saw, so ten failed sign-ins with ten different spoofed hops
 * must still share one bucket and the eleventh must be 429. The harness proves a genuinely
 * different client (a direct call from the API container) is not blocked.
 */
async function proveRateLimit(report) {
  mark("rate-limit");
  const email = `edge-preview-rate-${Date.now()}-${randomBytes(4).toString("hex")}@rakazo.test`;
  const spoofed = [];
  const statuses = [];
  for (let index = 0; index < 10; index += 1) {
    const spoof = `198.51.100.${index + 1}`;
    spoofed.push(spoof);
    const attempt = await post(
      "/api/auth/sign-in/email",
      { email, password: "definitely-not-the-password" },
      { origin: ORIGIN, "x-forwarded-for": spoof },
    );
    statuses.push(attempt.response.status);
    assert(
      attempt.response.status === 401,
      `spoofed sign-in attempt ${index + 1} answered ${attempt.response.status}: ${attempt.text.slice(0, 300)}`,
    );
  }
  const finalSpoof = "203.0.113.250";
  spoofed.push(finalSpoof);
  const blocked = await post(
    "/api/auth/sign-in/email",
    { email, password: "definitely-not-the-password" },
    { origin: ORIGIN, "x-forwarded-for": finalSpoof },
  );
  statuses.push(blocked.response.status);
  assert(
    blocked.response.status === 429,
    `the eleventh spoofed sign-in answered ${blocked.response.status}, expected 429`,
  );
  assert(/too many requests/i.test(blocked.text), `the 429 body is ${blocked.text.slice(0, 300)}`);
  assert(blocked.response.headers.get("x-retry-after"), "the 429 reply carries no X-Retry-After");
  report.steps.rateLimit = {
    attempts: statuses.length,
    spoofedForwardedFor: spoofed.length,
    statuses,
    blockedOnAttempt: statuses.length,
    blocked: 429,
    retryAfterHeader: true,
  };
}

async function main() {
  step = "waitForPreview";
  await waitForPreview();
  const report = {
    preview: PREVIEW,
    api: API,
    origin: ORIGIN,
    expect: EXPECT,
    scope: SCOPE,
    steps: {},
  };

  await proveHealth(report);
  await proveClaims(report);
  if (SCOPE === "quick") {
    await proveSignup(report);
    await provePresets(report);
    report.steps.rpc = { skipped: "quick scope" };
    report.ok = true;
    process.stdout.write(`${JSON.stringify(report, null, 2)}\n`);
    process.stderr.write("edge preview proof: quick ok\n");
    return;
  }

  await sendRedactionCanaries(report);
  const email = await proveSignup(report);
  await provePresets(report);
  const { space, userId } = await proveRpc(report, email);
  await proveStream(report, space);
  await proveExport(report, space);
  const device = await proveDevice(report, userId);
  await proveRevocation(report, device);
  // Run last: it consumes the sign-in bucket for this proof container's address.
  await proveRateLimit(report);

  report.ok = true;
  process.stdout.write(`${JSON.stringify(report, null, 2)}\n`);
}

try {
  await main();
} catch (error) {
  console.error(
    `edge preview proof failed at ${step}: ${error instanceof Error ? (error.stack ?? error.message) : String(error)}`,
  );
  setTimeout(() => process.exit(1), 100);
}

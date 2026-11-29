// Edge topology proof. Run inside the Compose API container with Node 24:
//   docker compose -p <project> -f infra/compose/docker-compose.topology.yml \
//     exec -T api node --input-type=module - < scripts/edge/topology-proof.mjs
//
// The script talks to the edge, and directly to Node and the Rust health service only to compare
// their replies. It uses synthetic data and never prints the session cookie or the device bearer
// token.
import { randomBytes } from "node:crypto";
import {
  createCookieJar,
  createEventQueue,
  delay,
  httpGet,
  httpUpgrade,
  pingPong,
  pumpSse,
  zipEntryCount,
} from "./edge-proof-helpers.mjs";
import { proveApprovalRules } from "./topology-approval-rules.mjs";
import { proveAvailabilityItems, proveAvailabilitySet } from "./topology-availability.mjs";
import { proveAvailabilityChoose } from "./topology-choose.mjs";
import { cookieNames, proveSourcePresets } from "./topology-presets.mjs";
import { proveBotSections } from "./topology-sections.mjs";

const EDGE = (process.env.EDGE_BASE_URL ?? "http://edge:3100").replace(/\/+$/, "");
const API = (process.env.API_BASE_URL ?? "http://api:3100").replace(/\/+$/, "");
const configuredOrigin = process.env.BETTER_AUTH_URL ?? process.env.WEB_ORIGIN ?? "";
if (!configuredOrigin) throw new Error("BETTER_AUTH_URL or WEB_ORIGIN is required");
const ORIGIN = new URL(configuredOrigin).origin;
if (!EDGE.startsWith("http://")) throw new Error(`EDGE_BASE_URL must be http:// (got ${EDGE})`);

const jar = createCookieJar();
const { cookies, cookieHeader, rememberCookies } = jar;
let step = "start";
const mark = (name) => {
  step = name;
  process.stderr.write(`edge proof: ${name}\n`);
};
const assert = (condition, message) => {
  if (!condition) throw new Error(message);
};

async function post(path, body, headers = {}) {
  const response = await fetch(`${EDGE}${path}`, {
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

async function waitForEdge() {
  const deadline = Date.now() + 30_000;
  let last = "no attempt";
  while (Date.now() < deadline) {
    try {
      const [health, ready] = await Promise.all([fetch(`${EDGE}/health`), fetch(`${EDGE}/ready`)]);
      if (health.ok && ready.ok) return;
      last = `health ${health.status}, ready ${ready.status}`;
    } catch (error) {
      last = error instanceof Error ? error.message : String(error);
    }
    await delay(250);
  }
  throw new Error(`edge did not answer GET /health and GET /ready: ${last}`);
}

async function rpc(procedure, input, headers = {}) {
  const { response, text, json } = await post(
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

async function main() {
  step = "waitForEdge";
  await waitForEdge();
  const report = { edge: EDGE, origin: ORIGIN, steps: {} };

  // 0. Exact health routes go to Rust; the edge keeps Node for every other target.
  mark("health");
  const crossOrigin = { headers: { origin: ORIGIN } };
  const directHealth = await fetch(`${API}/health`, crossOrigin);
  const directHealthBody = await directHealth.text();
  assert(directHealth.status === 200, `direct Node /health answered ${directHealth.status}`);
  assert(directHealthBody === '{"ok":true}', `direct Node /health body is ${directHealthBody}`);
  const nodeCors = directHealth.headers.get("access-control-allow-origin");
  assert(nodeCors === ORIGIN, `direct Node /health CORS is ${nodeCors}`);
  const directHealthHead = await fetch(`${API}/health`, { method: "HEAD", ...crossOrigin });
  assert(
    directHealthHead.status === 200,
    `direct Node HEAD /health answered ${directHealthHead.status}`,
  );
  assert(
    directHealthHead.headers.get("access-control-allow-origin") === ORIGIN,
    `direct Node HEAD /health CORS is ${directHealthHead.headers.get("access-control-allow-origin")}`,
  );

  const edgeHealth = await fetch(`${EDGE}/health`, crossOrigin);
  const edgeHealthBody = await edgeHealth.text();
  assert(edgeHealth.status === 200, `edge /health answered ${edgeHealth.status}`);
  assert(
    edgeHealth.headers.get("content-type") === "application/json",
    `edge /health content-type is ${edgeHealth.headers.get("content-type")}`,
  );
  assert(edgeHealthBody === '{"ok":true}', `edge /health body is ${edgeHealthBody}`);
  assert(
    edgeHealth.headers.get("access-control-allow-origin") === null,
    "edge /health carries Node CORS headers; it did not reach the Rust service",
  );
  const healthHead = await fetch(`${EDGE}/health`, { method: "HEAD", ...crossOrigin });
  assert(healthHead.status === 200, `edge HEAD /health answered ${healthHead.status}`);
  assert((await healthHead.text()) === "", "edge HEAD /health returned a body");
  assert(
    healthHead.headers.get("content-type") === "application/json",
    `edge HEAD /health content-type is ${healthHead.headers.get("content-type")}`,
  );
  // Direct Node HEAD /health carries CORS too, so its absence proves this HEAD reached Rust.
  assert(
    healthHead.headers.get("access-control-allow-origin") === null,
    "edge HEAD /health carries Node CORS headers; it did not reach the Rust service",
  );

  const directReady = await fetch(`${API}/ready`, crossOrigin);
  const directReadyBody = await directReady.text();
  assert(directReady.status === 200, `direct Node /ready answered ${directReady.status}`);
  assert(
    directReady.headers.get("access-control-allow-origin") === ORIGIN,
    `direct Node /ready CORS is ${directReady.headers.get("access-control-allow-origin")}`,
  );
  const directReadyHead = await fetch(`${API}/ready`, { method: "HEAD", ...crossOrigin });
  assert(
    directReadyHead.status === 200,
    `direct Node HEAD /ready answered ${directReadyHead.status}`,
  );
  assert(
    directReadyHead.headers.get("access-control-allow-origin") === ORIGIN,
    `direct Node HEAD /ready CORS is ${directReadyHead.headers.get("access-control-allow-origin")}`,
  );

  const edgeReady = await fetch(`${EDGE}/ready`, crossOrigin);
  const edgeReadyBody = await edgeReady.text();
  assert(edgeReady.status === 200, `edge /ready answered ${edgeReady.status}`);
  assert(
    edgeReady.headers.get("content-type") === "application/json",
    `edge /ready content-type is ${edgeReady.headers.get("content-type")}`,
  );
  assert(edgeReadyBody === '{"ok":true,"degraded":false}', `edge /ready body is ${edgeReadyBody}`);
  assert(
    edgeReadyBody === directReadyBody,
    `edge /ready body ${edgeReadyBody} differs from Node /ready ${directReadyBody}`,
  );
  assert(
    edgeReady.headers.get("access-control-allow-origin") === null,
    "edge /ready carries Node CORS headers; it did not reach the Rust service",
  );
  const readyHead = await fetch(`${EDGE}/ready`, { method: "HEAD", ...crossOrigin });
  assert(readyHead.status === 200, `edge HEAD /ready answered ${readyHead.status}`);
  assert((await readyHead.text()) === "", "edge HEAD /ready returned a body");
  assert(
    readyHead.headers.get("content-type") === "application/json",
    `edge HEAD /ready content-type is ${readyHead.headers.get("content-type")}`,
  );
  // Direct Node HEAD /ready carries CORS too, so its absence proves this HEAD reached Rust.
  assert(
    readyHead.headers.get("access-control-allow-origin") === null,
    "edge HEAD /ready carries Node CORS headers; it did not reach the Rust service",
  );

  // A query string is not an exact health target, so this one stays on Node and keeps its CORS
  // header, which the Rust service does not send.
  const queryHealth = await fetch(`${EDGE}/health?x=1`, crossOrigin);
  const queryHealthBody = await queryHealth.text();
  assert(queryHealth.status === 200, `edge /health?x=1 answered ${queryHealth.status}`);
  assert(queryHealthBody === '{"ok":true}', `edge /health?x=1 body is ${queryHealthBody}`);
  assert(
    queryHealth.headers.get("access-control-allow-origin") === ORIGIN,
    "edge /health?x=1 did not reach Node",
  );

  // A Node-only route proves ordinary application traffic still falls through to Node.
  const fallback = await fetch(`${EDGE}/api/devices/connect`);
  assert(
    fallback.status === 426,
    `edge GET /api/devices/connect answered ${fallback.status}, expected Node 426`,
  );

  report.steps.health = {
    edgeHealth: 200,
    edgeReady: 200,
    edgeHealthBodyOk: edgeHealthBody === '{"ok":true}',
    edgeReadyBodyByteEqual: edgeReadyBody === directReadyBody,
    headHealth: 200,
    headReady: 200,
    headHealthRust: true,
    headReadyRust: true,
    directNodeHealth: 200,
    directNodeReady: 200,
    directNodeHeadHealth: 200,
    directNodeHeadReady: 200,
    queryFallbackToNode: 200,
    nodeOnlyFallback: 426,
    routedToRust: true,
    routedToRustBy: "access-control-allow-origin absent on edge and present on direct Node",
  };

  // 0b. The exact public integration-claims target is Rust; every variant stays on Node. The
  // seed in edge-topology.ts makes the newest approved row for one claim the published website,
  // and the null-website and no-claim rows must disappear.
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
    seeded.claims[0].slug === "topology-claims",
    `direct Node claims slug is ${seeded.claims[0].slug}`,
  );
  assert(
    seeded.claims[0].website === "https://new.rakazo.test",
    `direct Node claims website is ${seeded.claims[0].website}`,
  );

  const edgeClaims = await fetch(`${EDGE}/api/v1/integration-claims`, crossOrigin);
  const edgeClaimsBody = await edgeClaims.text();
  assert(edgeClaims.status === 200, `edge claims answered ${edgeClaims.status}`);
  assert(
    edgeClaims.headers.get("content-type") === "application/json",
    `edge claims content-type is ${edgeClaims.headers.get("content-type")}`,
  );
  assert(
    edgeClaims.headers.get("cache-control") === "public, max-age=300",
    `edge claims cache-control is ${edgeClaims.headers.get("cache-control")}`,
  );
  assert(
    edgeClaimsBody === directClaimsBody,
    `edge claims ${edgeClaimsBody} differs from Node claims ${directClaimsBody}`,
  );
  assert(
    edgeClaims.headers.get("access-control-allow-origin") === null,
    "edge claims carries Node CORS headers; it did not reach the Rust service",
  );
  const edgeClaimsJson = JSON.parse(edgeClaimsBody);
  assert(
    Object.keys(edgeClaimsJson.claims[0]).join(",") === "slug,website",
    `edge claims field order is ${Object.keys(edgeClaimsJson.claims[0]).join(",")}`,
  );

  const claimsHead = await fetch(`${EDGE}/api/v1/integration-claims`, {
    method: "HEAD",
    ...crossOrigin,
  });
  assert(claimsHead.status === 200, `edge HEAD claims answered ${claimsHead.status}`);
  assert((await claimsHead.text()) === "", "edge HEAD claims returned a body");
  assert(
    claimsHead.headers.get("content-type") === "application/json",
    `edge HEAD claims content-type is ${claimsHead.headers.get("content-type")}`,
  );
  assert(
    claimsHead.headers.get("cache-control") === "public, max-age=300",
    `edge HEAD claims cache-control is ${claimsHead.headers.get("cache-control")}`,
  );
  assert(
    claimsHead.headers.get("access-control-allow-origin") === null,
    "edge HEAD claims carries Node CORS headers; it did not reach the Rust service",
  );

  // A method the Rust route does not own and an encoded path must both reach Node. Node's CORS
  // header proves it answered, and the direct Node reply must match byte for byte.
  for (const [label, path, init] of [
    ["POST", "/api/v1/integration-claims", { method: "POST" }],
    ["encoded", "/api/v1/integration%2Dclaims", {}],
    ["query", "/api/v1/integration-claims?x=1", {}],
  ]) {
    const direct = await fetch(`${API}${path}`, { ...init, ...crossOrigin });
    const directBody = await direct.text();
    const throughEdge = await fetch(`${EDGE}${path}`, { ...init, ...crossOrigin });
    const throughEdgeBody = await throughEdge.text();
    assert(
      throughEdge.status === direct.status,
      `edge ${label} claims answered ${throughEdge.status}, Node ${direct.status}`,
    );
    assert(
      throughEdgeBody === directBody,
      `edge ${label} claims body ${throughEdgeBody} differs from Node ${directBody}`,
    );
    assert(
      throughEdge.headers.get("access-control-allow-origin") === ORIGIN,
      `edge ${label} claims did not reach Node`,
    );
  }

  report.steps.claims = {
    edge: 200,
    directNode: 200,
    bodyByteEqual: edgeClaimsBody === directClaimsBody,
    oneClaim: true,
    newestWebsite: "https://new.rakazo.test",
    nullWebsiteSkipped: true,
    cacheControl: "public, max-age=300",
    head: 200,
    postStayedOnNode: true,
    encodedStayedOnNode: true,
    queryStayedOnNode: true,
    routedToRustBy: "access-control-allow-origin absent on edge and present on direct Node",
  };

  // 1. Signup through the edge. The Set-Cookie must survive and be accepted back.
  mark("signup");
  const email = `edge-proof-${Date.now()}-${randomBytes(4).toString("hex")}@rakazo.test`;
  const signup = await post(
    "/api/auth/sign-up/email",
    { email, password: "password12", name: "Edge Proof" },
    { origin: ORIGIN },
  );
  assert(
    signup.response.status === 200,
    `signup answered ${signup.response.status}: ${signup.text.slice(0, 500)}`,
  );
  assert(signup.setCookies.length >= 1, "signup returned no Set-Cookie through the edge");
  const sessionCookie = signup.setCookies.find((value) =>
    /^(?:__Secure-)?better-auth\.session_token=/.test(value),
  );
  assert(
    sessionCookie,
    `no session_token Set-Cookie; saw ${cookieNames(signup.setCookies).join(", ")}`,
  );
  assert(/;\s*httponly/i.test(sessionCookie), "session cookie is not HttpOnly");
  assert(/;\s*path=\//i.test(sessionCookie), "session cookie path is not /");
  assert(/;\s*samesite=lax/i.test(sessionCookie), "session cookie SameSite is not Lax");
  assert(cookieHeader().includes("session_token="), "cookie jar does not hold the session cookie");
  report.steps.signup = {
    status: 200,
    setCookieCount: signup.setCookies.length,
    sessionCookieHttpOnly: true,
  };

  // 1b. The exact authenticated presets target is Rust; Node still decides the session and keeps
  // every other form of the request.
  mark("presets");
  report.steps.presets = await proveSourcePresets({
    api: API,
    edge: EDGE,
    origin: ORIGIN,
    cookieHeader,
    cookies,
    assert,
    rememberCookies,
  });

  // 2. One RPC through the edge with the cookie from step 1.
  mark("rpc");
  const me = await rpc("me");
  const emailMatches = me.email === email;
  const userIdPresent = typeof me.userId === "string" && me.userId.length > 0;
  const spaceIdPresent = typeof me.spaceId === "string" && me.spaceId.length > 0;
  assert(emailMatches, `me returned ${me.email}, expected ${email}`);
  assert(userIdPresent, "me returned no userId");
  assert(spaceIdPresent, "me returned no spaceId");
  const space = { "x-rakazo-space-id": me.spaceId };
  report.steps.rpc = { procedure: "me", emailMatches, userIdPresent, spaceIdPresent };

  // 2b. The exact authenticated availability target is Rust; a second space and two owned items
  // make availability and isolation observable. Every other form stays on Node.
  mark("availability");
  const secondSpace = await rpc("spaces/create", { name: "Topology Second Space" }, space);
  report.steps.availability = await proveAvailabilityItems({
    api: API,
    edge: EDGE,
    origin: ORIGIN,
    cookieHeader,
    cookies,
    assert,
    rememberCookies,
    userId: me.userId,
    spaceId: me.spaceId,
    secondSpaceId: secondSpace.id,
    databaseUrl: process.env.DATABASE_URL,
  });

  // 2c. The exact authenticated availability write target is Rust. Rust and Node each place the
  // seeded install and skill, the other reads the result, and name-conflict and non-member
  // refusals match Node's bytes without changing a row. Every other form stays on Node.
  mark("availabilitySet");
  report.steps.availabilitySet = await proveAvailabilitySet({
    api: API,
    edge: EDGE,
    origin: ORIGIN,
    cookieHeader,
    assert,
    rememberCookies,
    userId: me.userId,
    spaceId: me.spaceId,
    secondSpaceId: secondSpace.id,
    databaseUrl: process.env.DATABASE_URL,
  });

  // 2d. The exact batch write route is Rust. Rust and Node each choose a skill and an install into
  // a new space, the other reads the result, and conflict and non-member refusals match Node's
  // bytes without changing a row. Every other form stays on Node.
  mark("availabilityChoose");
  const thirdSpace = await rpc("spaces/create", { name: "Topology Choose Space" }, space);
  report.steps.availabilityChoose = await proveAvailabilityChoose({
    api: API,
    edge: EDGE,
    origin: ORIGIN,
    cookieHeader,
    assert,
    rememberCookies,
    userId: me.userId,
    spaceId: me.spaceId,
    secondSpaceId: secondSpace.id,
    thirdSpaceId: thirdSpace.id,
    databaseUrl: process.env.DATABASE_URL,
  });

  // 2e. The four bot-section routes are Rust. Rust creates a section for a bot and Node reads it;
  // Node creates one for a group, Rust lists and renames it; each side removes a section and the
  // other reads the released rows; a conflict and a missing section match Node's bytes and leave
  // every row unchanged. Every other form stays on Node.
  mark("botSections");
  report.steps.botSections = await proveBotSections({
    api: API,
    edge: EDGE,
    origin: ORIGIN,
    cookieHeader,
    assert,
    rememberCookies,
    userId: me.userId,
    spaceId: me.spaceId,
    databaseUrl: process.env.DATABASE_URL,
  });

  // 2f. The three approval-rule routes are Rust. The account and Space copies, the
  // `confirmations` override, explicit and implicit scope, replacement and an exact re-save all
  // round-trip between Rust and Node; a validation refusal and a missing membership match Node's
  // bytes, and every other form stays on Node.
  mark("approvalRules");
  report.steps.approvalRules = await proveApprovalRules({
    api: API,
    edge: EDGE,
    origin: ORIGIN,
    cookieHeader,
    assert,
    rememberCookies,
    userId: me.userId,
    spaceId: me.spaceId,
    databaseUrl: process.env.DATABASE_URL,
    rpc,
  });

  // 3. SSE: first frame quickly, then live preference signals.
  mark("stream");
  const controller = new AbortController();
  const streamPromise = fetch(`${EDGE}/rpc/notifications/subscribe`, {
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
  mark("stream:headers");
  if (stream.status !== 200) {
    throw new Error(
      `notifications/subscribe answered ${stream.status}: ${(await stream.text()).slice(0, 500)}`,
    );
  }
  assert(
    (stream.headers.get("content-type") ?? "").startsWith("text/event-stream"),
    `stream content-type is ${stream.headers.get("content-type")}`,
  );
  mark("stream:queue");
  const queue = createEventQueue();
  mark("stream:pump-start");
  const pump = pumpSse(stream, queue, controller).catch((error) => {
    queue.fail(error instanceof Error ? error : new Error(String(error)));
  });
  mark("stream:pump-created");
  const startedAt = Date.now();
  mark("stream:first-wait");
  const first = await queue.next(3_000);
  const firstFrameMs = Date.now() - startedAt;
  mark("stream:first");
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
  mark("stream:live");
  controller.abort();
  await pump.catch(() => undefined);
  mark("stream:abort");
  const afterAbort = await fetch(`${EDGE}/health`);
  assert(afterAbort.ok, `edge /health failed after the stream abort: ${afterAbort.status}`);
  report.steps.stream = {
    firstFrameMs,
    initialTypes: [...initialTypes].sort(),
    liveFrames: live.length,
    afterAbort: 200,
  };

  // 4. ZIP export: confirm identity, issue the one-time token, fetch the zip token-only.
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
  const zipResponse = await fetch(
    `${EDGE}/api/account/export?token=${encodeURIComponent(exported.token)}`,
    { redirect: "manual" },
  );
  assert(zipResponse.status === 200, `account export answered ${zipResponse.status}`);
  const type = zipResponse.headers.get("content-type") ?? "";
  const disposition = zipResponse.headers.get("content-disposition") ?? "";
  const cache = zipResponse.headers.get("cache-control") ?? "";
  const bytes = Buffer.from(await zipResponse.arrayBuffer());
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
  const entries = zipEntryCount(bytes);
  assert(entries > 0, `zip central directory has ${entries} entries`);
  report.steps.export = { bytes: bytes.length, entries, type, disposition };

  // 5. Pair a device, then tunnel the exact upgrade and carry a ping/pong.
  mark("device");
  const pair = await post(
    "/api/devices/pair",
    { name: "Edge Proof", platform: "linux" },
    { origin: ORIGIN, cookie: cookieHeader() },
  );
  assert(
    pair.response.status === 201,
    `device pair answered ${pair.response.status}: ${pair.text.slice(0, 500)}`,
  );
  assert(pair.json && pair.json.userId === me.userId, "device pair returned another user");
  assert(/^[a-f0-9]{64}$/.test(pair.json.token), "device token is not 64 hex");
  const device = pair.json;

  const plain = await fetch(`${EDGE}/api/devices/connect`);
  assert(
    plain.status === 426,
    `plain GET /api/devices/connect answered ${plain.status}, expected 426`,
  );

  const socket = await httpUpgrade(EDGE, "/api/devices/connect", {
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
  const pong = await pingPong(socket.socket, Buffer.from("edge-proof"));
  assert(pong === "edge-proof", `pong was ${JSON.stringify(pong)}`);
  socket.socket.destroy();

  const unknown = await httpUpgrade(EDGE, "/api/devices/connect", {
    headers: { authorization: `Bearer ${"c".repeat(64)}` },
  });
  assert(unknown.status === 401, `unknown device token answered ${unknown.status}, expected 401`);
  assert(
    !("x-rakazo-device-revoked" in unknown.headers),
    "unknown token unexpectedly carries a revocation reason",
  );

  const extra = await httpUpgrade(EDGE, "/api/devices/connect/extra", {
    headers: { authorization: `Bearer ${device.token}` },
  });
  assert(
    extra.status === 404,
    `GET /api/devices/connect/extra answered ${extra.status}, expected 404`,
  );
  const trailing = await httpUpgrade(EDGE, "/api/devices/connect/", {
    headers: { authorization: `Bearer ${device.token}` },
  });
  assert(
    trailing.status === 404,
    `GET /api/devices/connect/ answered ${trailing.status}, expected 404`,
  );
  const wrongMethod = await httpUpgrade(EDGE, "/api/devices/connect", {
    method: "POST",
    headers: { authorization: `Bearer ${device.token}` },
  });
  assert(
    wrongMethod.status === 404,
    `POST /api/devices/connect upgrade answered ${wrongMethod.status}, expected 404`,
  );

  const internal = await fetch(`${EDGE}/internal/health`);
  assert(
    internal.status === 404,
    `edge /internal/health answered ${internal.status}, expected 404`,
  );
  const encodedInternal = await fetch(`${EDGE}/%69nternal/health`);
  assert(
    encodedInternal.status === 404,
    `edge /%69nternal/health answered ${encodedInternal.status}, expected 404`,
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

  // 6. Ending the sign-in revokes the device; the edge keeps the 401 revocation header.
  mark("signout");
  const signOut = await post("/api/auth/sign-out", {}, { origin: ORIGIN, cookie: cookieHeader() });
  assert(
    signOut.response.status === 200,
    `sign-out answered ${signOut.response.status}: ${signOut.text.slice(0, 500)}`,
  );
  let revoked;
  for (let attempt = 0; attempt < 15; attempt += 1) {
    revoked = await httpUpgrade(EDGE, "/api/devices/connect", {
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

  report.steps.device = {
    paired: true,
    upgrade: 101,
    pong: true,
    plainGet: 426,
    unknownToken: 401,
    extraPath: 404,
    trailingSlash: 404,
    wrongMethod: 404,
    revocationHeader: "session-ended",
  };
  report.steps.edge = {
    internalHealth: 404,
    encodedInternalHealth: 404,
    directInternalHealth: 200,
  };
  report.ok = true;
  console.log(JSON.stringify(report, null, 2));
}

try {
  await main();
} catch (error) {
  console.error(
    `edge topology proof failed at ${step}: ${error instanceof Error ? (error.stack ?? error.message) : String(error)}`,
  );
  setTimeout(() => process.exit(1), 100);
}

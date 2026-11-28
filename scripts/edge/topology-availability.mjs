// Authenticated availability-items proof for the edge topology. It seeds two owned items for the
// signup user through a system-context SQL transaction in the disposable database (the Node RPCs
// for these kinds are either network-bound plugin installs or admin-only stdio servers), then
// compares the exact POST body through the edge with Node's own answer.
import { createHmac, randomBytes } from "node:crypto";
import { createRequire } from "node:module";
import { createCookieJar } from "./edge-proof-helpers.mjs";
import { cookieNames, setCookiesOf } from "./topology-presets.mjs";

const ITEMS_PATH = "/rpc/availability/items";

/** Node's `rlsBypassKey`: lowercase hex HMAC-SHA256 of the runtime password. */
export function rlsBypassKey(connectionString) {
  let normalized = connectionString ?? "";
  if (/ |%[^a-f0-9]|%[a-f0-9][^a-f0-9]/i.test(normalized))
    normalized = encodeURI(normalized).replace(/%25(\d\d)/g, "%$1");
  let password = "";
  try {
    const url = new URL(normalized);
    password = url.searchParams.get("password") || decodeURIComponent(url.password);
  } catch {
    password = "";
  }
  return password ? createHmac("sha256", password).update("rakazo rls bypass").digest("hex") : "";
}

export function availabilityItemIds(userId) {
  return {
    install: `${userId}-topology-plugin`,
    skill: `${userId}-topology-skill`,
  };
}

/**
 * Inserts one plugin install available in the signup space and the second space, and one user
 * skill available in every space, under the app's system context. The derived key must match the
 * digest the migrations stored, so a mismatch fails here as a row-level-security violation.
 */
export async function seedAvailabilityItems({ databaseUrl, userId, spaceId, secondSpaceId }) {
  if (!databaseUrl) throw new Error("DATABASE_URL is required to seed availability items");
  const require = createRequire(new URL("../../packages/db/package.json", import.meta.url));
  const { Client } = require("pg");
  const ids = availabilityItemIds(userId);
  const client = new Client({ connectionString: databaseUrl });
  await client.connect();
  try {
    await client.query("BEGIN");
    await client.query(
      `SELECT set_config('app.space_id', '', true),
              set_config('app.user_id', '', true),
              set_config('app.rls_bypass', 'on', true),
              set_config('app.rls_bypass_key', $1, true),
              set_config('app.vault_access_version', '1', true)`,
      [rlsBypassKey(databaseUrl)],
    );
    await client.query(
      `INSERT INTO "agent_skills"
         ("id", "spaceId", "userId", "name", "description", "content", "source", "allSpaces", "createdAt", "updatedAt")
       VALUES ($1, $2, $3, $4, $5, $6, 'user', true, now(), now())
       ON CONFLICT ("id") DO NOTHING`,
      [
        ids.skill,
        spaceId,
        userId,
        "Topology Skill",
        "Synthetic topology skill.",
        "Synthetic content",
      ],
    );
    await client.query(
      `INSERT INTO "capability_installs"
         ("id", "spaceId", "userId", "kind", "name", "source", "config", "allSpaces", "createdAt")
       VALUES ($1, $2, $3, 'plugin', $4, 'synthetic', '{}'::jsonb, false, now())
       ON CONFLICT ("id") DO NOTHING`,
      [ids.install, spaceId, userId, "Topology Plugin"],
    );
    await client.query(
      `INSERT INTO "capability_install_spaces" ("installId", "spaceId", "userId")
       VALUES ($1, $2, $3)
       ON CONFLICT ("installId", "spaceId") DO NOTHING`,
      [ids.install, secondSpaceId, userId],
    );
    await client.query("COMMIT");
    return ids;
  } catch (error) {
    await client.query("ROLLBACK").catch(() => undefined);
    throw error;
  } finally {
    await client.end();
  }
}

export async function signUpSecondUser({ edge, origin }) {
  const jar = createCookieJar();
  const email = `availability-other-${Date.now()}-${randomBytes(4).toString("hex")}@rakazo.test`;
  const response = await fetch(`${edge}/api/auth/sign-up/email`, {
    method: "POST",
    headers: { "content-type": "application/json", origin },
    body: JSON.stringify({ email, password: "password12", name: "Availability Other" }),
  });
  const body = await response.text();
  jar.rememberCookies(response);
  return { response, body, email, jar };
}

/**
 * Proves the exact POST target through the edge, its 401/403 refusals, and that every other form
 * stays on Node. `expectRust` false proves the same flow after the one-config rollback.
 */
export async function proveAvailabilityItems({
  api,
  edge,
  origin,
  cookieHeader,
  cookies,
  assert,
  rememberCookies,
  userId,
  spaceId,
  secondSpaceId,
  databaseUrl,
  expectRust = true,
}) {
  const ids = await seedAvailabilityItems({ databaseUrl, userId, spaceId, secondSpaceId });
  const headers = { "content-type": "application/json", origin, cookie: cookieHeader() };
  const outgoingCookieNames = new Set(cookies.keys());
  const expectEdgeOwnership = (label, nodeValue, edgeValue) => {
    if (expectRust) {
      assert(
        edgeValue === "x-rakazo-build",
        `${label} expose header is ${edgeValue}; it did not reach Rust`,
      );
    } else {
      assert(
        edgeValue === nodeValue,
        `${label} expose header ${edgeValue} differs from Node ${nodeValue}; the rollback did not reach Node`,
      );
    }
  };

  const direct = await fetch(`${api}${ITEMS_PATH}`, { method: "POST", headers, body: "{}" });
  const directBody = await direct.text();
  const directCookies = setCookiesOf(direct);
  assert(
    direct.status === 200,
    `direct Node availability answered ${direct.status}: ${directBody}`,
  );
  assert(
    direct.headers.get("content-type") === "application/json",
    `direct Node availability content-type is ${direct.headers.get("content-type")}`,
  );
  assert(
    direct.headers.get("cache-control") === "no-store",
    `direct Node availability cache-control is ${direct.headers.get("cache-control")}`,
  );
  assert(
    direct.headers.get("access-control-allow-origin") === origin,
    `direct Node availability CORS is ${direct.headers.get("access-control-allow-origin")}`,
  );
  const directBuild = direct.headers.get("x-rakazo-build");
  assert(directBuild, "direct Node availability carries no x-rakazo-build");
  assert(
    direct.headers.get("access-control-expose-headers") === "x-rakazo-build,x-voice-id",
    `direct Node availability expose header is ${direct.headers.get("access-control-expose-headers")}`,
  );

  const throughEdge = await fetch(`${edge}${ITEMS_PATH}`, {
    method: "POST",
    headers,
    body: "{}",
  });
  const edgeBody = await throughEdge.text();
  const edgeCookies = setCookiesOf(throughEdge);
  assert(
    throughEdge.status === 200,
    `edge availability answered ${throughEdge.status}: ${edgeBody.slice(0, 500)}`,
  );
  assert(
    edgeBody === directBody,
    `edge availability ${edgeBody.slice(0, 500)} differs from Node ${directBody.slice(0, 500)}`,
  );
  assert(
    throughEdge.headers.get("content-type") === "application/json",
    `edge availability content-type is ${throughEdge.headers.get("content-type")}`,
  );
  assert(
    throughEdge.headers.get("cache-control") === "no-store",
    `edge availability cache-control is ${throughEdge.headers.get("cache-control")}`,
  );
  assert(
    throughEdge.headers.get("access-control-allow-origin") === origin,
    `edge availability CORS is ${throughEdge.headers.get("access-control-allow-origin")}`,
  );
  assert(
    throughEdge.headers.get("access-control-allow-credentials") === "true",
    "edge availability is missing its CORS credentials header",
  );
  assert(
    throughEdge.headers.get("x-rakazo-build") === directBuild,
    `edge availability build ${throughEdge.headers.get("x-rakazo-build")} differs from Node ${directBuild}`,
  );
  expectEdgeOwnership(
    "edge availability",
    direct.headers.get("access-control-expose-headers"),
    throughEdge.headers.get("access-control-expose-headers"),
  );
  assert(
    cookieNames(edgeCookies).join(",") === cookieNames(directCookies).join(","),
    `edge availability renewed ${cookieNames(edgeCookies).join(",")}, Node renewed ${cookieNames(directCookies).join(",")}`,
  );
  for (const raw of edgeCookies) {
    assert(
      outgoingCookieNames.has(raw.split("=")[0]),
      `edge availability renewed an unrequested cookie ${raw.split("=")[0]}`,
    );
  }
  rememberCookies(throughEdge);

  const parsed = JSON.parse(edgeBody);
  assert(Array.isArray(parsed.json), `edge availability is not {json:[...]}: ${edgeBody}`);
  const install = parsed.json.find((item) => item.id === ids.install);
  const skill = parsed.json.find((item) => item.id === ids.skill);
  assert(install, "the seeded plugin install is missing");
  assert(skill, "the seeded skill is missing");
  assert(install.kind === "install", `seeded install kind is ${install.kind}`);
  assert(install.name === "Topology Plugin", `seeded install name is ${install.name}`);
  assert(
    JSON.stringify(install.availability) ===
      JSON.stringify({ allSpaces: false, spaceIds: [spaceId, secondSpaceId] }),
    `seeded install availability is ${JSON.stringify(install.availability)}`,
  );
  assert(skill.kind === "skill", `seeded skill kind is ${skill.kind}`);
  assert(skill.name === "Topology Skill", `seeded skill name is ${skill.name}`);
  assert(
    JSON.stringify(skill.availability) === JSON.stringify({ allSpaces: true, spaceIds: [spaceId] }),
    `seeded skill availability is ${JSON.stringify(skill.availability)}`,
  );
  const kinds = parsed.json.map((item) => item.kind);
  const order = { install: 0, mcpServer: 1, skill: 2 };
  assert(
    JSON.stringify([...kinds].sort((a, b) => order[a] - order[b])) === JSON.stringify(kinds),
    `edge availability kind order is ${kinds.join(",")}`,
  );
  assert(
    Object.keys(install).join(",") === "kind,id,name,availability",
    `edge availability field order is ${Object.keys(install).join(",")}`,
  );
  assert(
    Object.keys(install.availability).join(",") === "allSpaces,spaceIds",
    `edge availability Availability field order is ${Object.keys(install.availability).join(",")}`,
  );

  // A second signup sees none of the first user's items.
  const other = await signUpSecondUser({ edge, origin });
  assert(
    other.response.status === 200,
    `second signup answered ${other.response.status}: ${other.body.slice(0, 500)}`,
  );
  const otherItems = await fetch(`${edge}${ITEMS_PATH}`, {
    method: "POST",
    headers: { "content-type": "application/json", origin, cookie: other.jar.cookieHeader() },
    body: "{}",
  });
  const otherBody = await otherItems.text();
  assert(
    otherItems.status === 200,
    `second user availability answered ${otherItems.status}: ${otherBody.slice(0, 500)}`,
  );
  const otherParsed = JSON.parse(otherBody);
  assert(
    !otherParsed.json.some((item) => item.id === ids.install || item.id === ids.skill),
    "another user's availability list contains the first user's items",
  );

  // No session: Node's exact 401 envelope, through the edge.
  const anonymousHeaders = { "content-type": "application/json", origin };
  const directAnonymous = await fetch(`${api}${ITEMS_PATH}`, {
    method: "POST",
    headers: anonymousHeaders,
    body: "{}",
  });
  const directAnonymousBody = await directAnonymous.text();
  const anonymous = await fetch(`${edge}${ITEMS_PATH}`, {
    method: "POST",
    headers: anonymousHeaders,
    body: "{}",
  });
  const anonymousBody = await anonymous.text();
  assert(
    directAnonymous.status === 401,
    `direct Node availability answered ${directAnonymous.status}`,
  );
  assert(
    anonymous.status === 401,
    `edge availability answered ${anonymous.status}: ${anonymousBody}`,
  );
  assert(
    anonymousBody === directAnonymousBody,
    `edge 401 ${anonymousBody} differs from Node ${directAnonymousBody}`,
  );
  expectEdgeOwnership(
    "edge 401",
    directAnonymous.headers.get("access-control-expose-headers"),
    anonymous.headers.get("access-control-expose-headers"),
  );

  // An untrusted Origin: Node's exact 403 envelope, through the edge.
  const refusedHeaders = {
    "content-type": "application/json",
    origin: "https://untrusted.example.test",
    cookie: cookieHeader(),
  };
  const directRefused = await fetch(`${api}${ITEMS_PATH}`, {
    method: "POST",
    headers: refusedHeaders,
    body: "{}",
  });
  const directRefusedBody = await directRefused.text();
  const refused = await fetch(`${edge}${ITEMS_PATH}`, {
    method: "POST",
    headers: refusedHeaders,
    body: "{}",
  });
  const refusedBody = await refused.text();
  assert(directRefused.status === 403, `direct Node availability answered ${directRefused.status}`);
  assert(refused.status === 403, `edge availability answered ${refused.status}: ${refusedBody}`);
  assert(
    refusedBody === directRefusedBody,
    `edge 403 ${refusedBody} differs from Node ${directRefusedBody}`,
  );
  assert(
    refused.headers.get("access-control-allow-origin") === null,
    "edge availability 403 echoes an untrusted Origin",
  );
  expectEdgeOwnership(
    "edge 403",
    directRefused.headers.get("access-control-expose-headers"),
    refused.headers.get("access-control-expose-headers"),
  );

  // Every other method and path form stays on Node and keeps Node's CORS headers.
  const fallbacks = [
    ["GET", ITEMS_PATH, undefined],
    ["OPTIONS", ITEMS_PATH, undefined],
    ["PUT", ITEMS_PATH, undefined],
    ["POST", `${ITEMS_PATH}/`, "{}"],
    ["POST", `${ITEMS_PATH}?x=1`, "{}"],
    ["POST", "/RPC/availability/items", "{}"],
    ["POST", "/rpc/availabilit%79/items", "{}"],
  ];
  for (const [method, path, body] of fallbacks) {
    const init = {
      method,
      headers: {
        origin,
        cookie: cookieHeader(),
        ...(body === undefined ? {} : { "content-type": "application/json" }),
      },
      ...(body === undefined ? {} : { body }),
    };
    const direct = await fetch(`${api}${path}`, init);
    const directBody = await direct.text();
    const throughEdge = await fetch(`${edge}${path}`, init);
    const throughEdgeBody = await throughEdge.text();
    assert(
      throughEdge.status === direct.status,
      `edge ${method} ${path} answered ${throughEdge.status}, Node ${direct.status}`,
    );
    assert(
      throughEdgeBody === directBody,
      `edge ${method} ${path} body ${throughEdgeBody.slice(0, 300)} differs from Node ${directBody.slice(0, 300)}`,
    );
    const directExpose = direct.headers.get("access-control-expose-headers");
    assert(
      directExpose === "x-rakazo-build,x-voice-id",
      `direct Node ${method} ${path} expose header is ${directExpose}`,
    );
    const throughEdgeExpose = throughEdge.headers.get("access-control-expose-headers");
    assert(
      throughEdgeExpose === directExpose,
      `edge ${method} ${path} expose header ${throughEdgeExpose} differs from Node ${directExpose}; it did not reach Node`,
    );
    assert(
      throughEdge.headers.get("access-control-allow-origin") === origin,
      `edge ${method} ${path} did not reach Node`,
    );
  }

  return {
    edge: 200,
    directNode: 200,
    bodyByteEqual: true,
    itemKinds: parsed.json.map((item) => item.kind),
    installAvailableInTwoSpaces: install.availability.spaceIds.length === 2,
    skillAllSpaces: skill.availability.allSpaces,
    contentType: "application/json",
    cacheControl: "no-store",
    cors: true,
    buildHeader: true,
    renewalCookiesMatch:
      cookieNames(edgeCookies).join(",") === cookieNames(directCookies).join(","),
    secondUserIsolated: true,
    anonymous: 401,
    untrustedOrigin: 403,
    fallbacksStayedOnNode: fallbacks.map(([method, path]) => `${method} ${path}`),
    routedToRust: expectRust,
    ownership: expectRust ? "rust" : "node",
    routedBy: expectRust
      ? "the exact items body plus access-control-expose-headers x-rakazo-build (Node also exposes x-voice-id)"
      : "the exact items body plus Node's access-control-expose-headers x-rakazo-build,x-voice-id",
  };
}

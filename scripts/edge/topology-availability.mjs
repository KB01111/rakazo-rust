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
    chooseSkill: `${userId}-topology-choose-skill`,
    childSkill: `${userId}-topology-child-skill`,
    childServer: `${userId}-topology-child-server`,
    secret: `${userId}-topology-child-secret`,
    conflictA: `${userId}-topology-conflict-a`,
    conflictB: `${userId}-topology-conflict-b`,
    skillIds: [
      `${userId}-topology-skill`,
      `${userId}-topology-choose-skill`,
      `${userId}-topology-child-skill`,
      `${userId}-topology-conflict-a`,
      `${userId}-topology-conflict-b`,
    ],
    serverIds: [`${userId}-topology-child-server`],
    installIds: [`${userId}-topology-plugin`],
    secretIds: [`${userId}-topology-child-secret`],
  };
}

export async function withSystemClient(databaseUrl, work) {
  if (!databaseUrl) throw new Error("DATABASE_URL is required to seed availability items");
  const require = createRequire(new URL("../../packages/db/package.json", import.meta.url));
  const { Client } = require("pg");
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
    const result = await work(client);
    await client.query("COMMIT");
    return result;
  } catch (error) {
    await client.query("ROLLBACK").catch(() => undefined);
    throw error;
  } finally {
    await client.end();
  }
}

/**
 * Rebuilds the proof's items from a known state: one plugin install available in the signup space
 * and the second space with a child skill, a child server, and its secret; one user skill
 * available in every space; and two same-named skills (case-insensitively) in different spaces for
 * the conflict check. The derived key must match the digest the migrations stored, so a mismatch
 * fails here as a row-level-security violation.
 */
export async function seedAvailabilityItems({ databaseUrl, userId, spaceId, secondSpaceId }) {
  const ids = availabilityItemIds(userId);
  await withSystemClient(databaseUrl, async (client) => {
    await client.query(`DELETE FROM "agent_skills" WHERE "id" = ANY($1)`, [ids.skillIds]);
    await client.query(`DELETE FROM "mcp_servers" WHERE "id" = ANY($1)`, [ids.serverIds]);
    await client.query(`DELETE FROM "capability_installs" WHERE "id" = ANY($1)`, [ids.installIds]);
    await client.query(`DELETE FROM "secrets" WHERE "id" = ANY($1)`, [ids.secretIds]);
    await client.query(
      `INSERT INTO "agent_skills"
         ("id", "spaceId", "userId", "name", "description", "content", "source", "allSpaces", "createdAt", "updatedAt")
       VALUES ($1, $2, $3, $4, $5, $6, 'user', true, now(), now())`,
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
       VALUES ($1, $2, $3, 'plugin', $4, 'synthetic', '{}'::jsonb, false, now())`,
      [ids.install, spaceId, userId, "Topology Plugin"],
    );
    await client.query(
      `INSERT INTO "capability_install_spaces" ("installId", "spaceId", "userId")
       VALUES ($1, $2, $3)`,
      [ids.install, secondSpaceId, userId],
    );
    await client.query(
      `INSERT INTO "agent_skills"
         ("id", "spaceId", "userId", "name", "description", "content", "source", "installId", "allSpaces", "createdAt", "updatedAt")
       VALUES ($1, $2, $3, $4, $5, $6, 'plugin', $7, false, now(), now())`,
      [
        ids.childSkill,
        spaceId,
        userId,
        "Topology Child Skill",
        "Synthetic topology child skill.",
        "Synthetic content",
        ids.install,
      ],
    );
    await client.query(
      `INSERT INTO "secrets" ("id", "userId", "spaceId", "kind", "ciphertext", "createdAt")
       VALUES ($1, $2, $3, 'mcp', 'synthetic-ciphertext', now())`,
      [ids.secret, userId, spaceId],
    );
    await client.query(
      `INSERT INTO "mcp_servers"
         ("id", "spaceId", "userId", "slug", "name", "transport", "endpoint", "secretId", "installId", "allSpaces", "createdAt", "updatedAt")
       VALUES ($1, $2, $3, $4, $5, 'streamable_http', 'https://mcp.example.test/mcp', $6, $7, false, now(), now())`,
      [
        ids.childServer,
        spaceId,
        userId,
        "topology-child",
        "Topology Child Server",
        ids.secret,
        ids.install,
      ],
    );
    for (const [id, name, home] of [
      [ids.conflictA, "Topology Conflict", spaceId],
      [ids.conflictB, "topology conflict", secondSpaceId],
      [ids.chooseSkill, "Topology Choose Skill", spaceId],
    ]) {
      await client.query(
        `INSERT INTO "agent_skills"
           ("id", "spaceId", "userId", "name", "description", "content", "source", "allSpaces", "createdAt", "updatedAt")
         VALUES ($1, $2, $3, $4, 'Synthetic conflict skill.', 'Synthetic content', 'user', false, now(), now())`,
        [id, home, userId, name],
      );
    }
  });
  return ids;
}

/**
 * Reads the proof's item rows and availability rows as system, for exact placement and unchanged-on-
 * error assertions. Timestamps are included so a refused call that still wrote is caught.
 */
export async function readAvailabilityRows({ databaseUrl, userId, ids }) {
  return withSystemClient(databaseUrl, async (client) => {
    const skills = await client.query(
      `SELECT "id", "spaceId", "allSpaces", "installId", "source", "updatedAt"::text AS updated_at
       FROM "agent_skills" WHERE "userId" = $1 AND "id" = ANY($2) ORDER BY "id"`,
      [userId, ids.skillIds],
    );
    const servers = await client.query(
      `SELECT "id", "spaceId", "allSpaces", "secretId", "installId", "updatedAt"::text AS updated_at
       FROM "mcp_servers" WHERE "userId" = $1 AND "id" = ANY($2) ORDER BY "id"`,
      [userId, ids.serverIds],
    );
    const installs = await client.query(
      `SELECT "id", "spaceId", "allSpaces", "secretId"
       FROM "capability_installs" WHERE "userId" = $1 AND "id" = ANY($2) ORDER BY "id"`,
      [userId, ids.installIds],
    );
    const skillSpaces = await client.query(
      `SELECT "skillId", "spaceId" FROM "agent_skill_spaces"
       WHERE "userId" = $1 AND "skillId" = ANY($2) ORDER BY "skillId", "spaceId"`,
      [userId, ids.skillIds],
    );
    const serverSpaces = await client.query(
      `SELECT "serverId", "spaceId" FROM "mcp_server_spaces"
       WHERE "userId" = $1 AND "serverId" = ANY($2) ORDER BY "serverId", "spaceId"`,
      [userId, ids.serverIds],
    );
    const installSpaces = await client.query(
      `SELECT "installId", "spaceId" FROM "capability_install_spaces"
       WHERE "userId" = $1 AND "installId" = ANY($2) ORDER BY "installId", "spaceId"`,
      [userId, ids.installIds],
    );
    const secrets = await client.query(
      `SELECT "id", "spaceId" FROM "secrets"
       WHERE "userId" = $1 AND "id" = ANY($2) ORDER BY "id"`,
      [userId, ids.secretIds],
    );
    return {
      skills: skills.rows,
      servers: servers.rows,
      installs: installs.rows,
      skillSpaces: skillSpaces.rows,
      serverSpaces: serverSpaces.rows,
      installSpaces: installSpaces.rows,
      secrets: secrets.rows,
    };
  });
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

const SET_PATH = "/rpc/availability/set";

function setInput(kind, id, allSpaces, spaceIds) {
  return { kind, id, allSpaces, spaceIds };
}

async function sendSet(base, { headers, body }) {
  const response = await fetch(`${base}${SET_PATH}`, {
    method: "POST",
    headers,
    body: JSON.stringify({ json: body }),
  });
  return { response, text: await response.text() };
}

function availabilityOf(items, id) {
  return items.json.find((item) => item.id === id)?.availability;
}

function assertPlacement({ entries, label, expected, assert }) {
  assert(
    JSON.stringify(entries) === JSON.stringify(expected),
    `${label} is ${JSON.stringify(entries)}, expected ${JSON.stringify(expected)}`,
  );
}

/**
 * Proves the write route through the edge: Rust write then Node read, Node write then Rust read,
 * for an install (with a child skill, child server, and secret) and a skill; exact availability;
 * a name-conflict and a non-member refusal with Node's exact bytes and unchanged rows; 401/403;
 * and that every other form stays on Node. Every prior proof step is untouched.
 */
export async function proveAvailabilitySet({
  api,
  edge,
  origin,
  cookieHeader,
  assert,
  rememberCookies,
  userId,
  spaceId,
  secondSpaceId,
  databaseUrl,
}) {
  const ids = await seedAvailabilityItems({ databaseUrl, userId, spaceId, secondSpaceId });
  const headers = { "content-type": "application/json", origin, cookie: cookieHeader() };
  const rowState = () => readAvailabilityRows({ databaseUrl, userId, ids });
  const itemsThroughNode = async () => {
    const response = await fetch(`${api}/rpc/availability/items`, {
      method: "POST",
      headers,
      body: "{}",
    });
    const text = await response.text();
    assert(response.status === 200, `direct Node items answered ${response.status}: ${text}`);
    return JSON.parse(text);
  };
  const itemsThroughRust = async () => {
    const response = await fetch(`${edge}/rpc/availability/items`, {
      method: "POST",
      headers,
      body: "{}",
    });
    const text = await response.text();
    assert(response.status === 200, `Rust items answered ${response.status}: ${text}`);
    return JSON.parse(text);
  };

  // 1. Rust marks the install available everywhere; Node reads the install and the child rows.
  const allSpaces = await sendSet(edge, {
    headers,
    body: setInput("install", ids.install, true, [spaceId]),
  });
  assert(
    allSpaces.response.status === 200,
    `Rust install allSpaces answered ${allSpaces.response.status}: ${allSpaces.text.slice(0, 500)}`,
  );
  assertPlacement({
    entries: JSON.parse(allSpaces.text),
    label: "Rust install allSpaces result",
    expected: { json: { allSpaces: true, spaceIds: [spaceId] } },
    assert,
  });
  rememberCookies(allSpaces.response);
  const nodeAfterRustInstall = await itemsThroughNode();
  const nodeInstall = availabilityOf(nodeAfterRustInstall, ids.install);
  assertPlacement({
    entries: nodeInstall,
    label: "Node-read install availability after the Rust write",
    expected: { allSpaces: true, spaceIds: [spaceId] },
    assert,
  });
  const allSpacesState = await rowState();
  const allSpacesSkills = new Map(allSpacesState.skills.map((row) => [row.id, row]));
  const allSpacesServers = new Map(allSpacesState.servers.map((row) => [row.id, row]));
  assert(
    allSpacesSkills.get(ids.childSkill)?.allSpaces === true,
    "the Rust install write did not cascade allSpaces to the child skill",
  );
  assert(
    allSpacesSkills.get(ids.childSkill)?.spaceId === spaceId,
    "the Rust install write moved the child skill",
  );
  assert(
    allSpacesServers.get(ids.childServer)?.allSpaces === true,
    "the Rust install write did not cascade allSpaces to the child server",
  );
  assert(
    allSpacesState.secrets.find((row) => row.id === ids.secret)?.spaceId === null,
    "the Rust install write left the child server's secret in one space",
  );

  // 2. Node puts the install back in exactly two spaces; Rust reads it and the child rows.
  const nodeBack = await sendSet(api, {
    headers,
    body: setInput("install", ids.install, false, [spaceId, secondSpaceId]),
  });
  assert(
    nodeBack.response.status === 200,
    `Node install write answered ${nodeBack.response.status}: ${nodeBack.text.slice(0, 500)}`,
  );
  assertPlacement({
    entries: JSON.parse(nodeBack.text),
    label: "Node install result",
    expected: { json: { allSpaces: false, spaceIds: [spaceId, secondSpaceId] } },
    assert,
  });
  rememberCookies(nodeBack.response);
  const rustAfterNodeInstall = await itemsThroughRust();
  const rustInstall = availabilityOf(rustAfterNodeInstall, ids.install);
  assertPlacement({
    entries: rustInstall,
    label: "Rust-read install availability after the Node write",
    expected: { allSpaces: false, spaceIds: [spaceId, secondSpaceId] },
    assert,
  });
  const nodeInstallState = await rowState();
  const nodeSkills = new Map(nodeInstallState.skills.map((row) => [row.id, row]));
  const nodeServers = new Map(nodeInstallState.servers.map((row) => [row.id, row]));
  assert(
    nodeSkills.get(ids.childSkill)?.allSpaces === false &&
      nodeSkills.get(ids.childSkill)?.spaceId === spaceId,
    "the Node install write left the child skill misplaced",
  );
  assert(
    nodeInstallState.skillSpaces.some(
      (row) => row.skillId === ids.childSkill && row.spaceId === secondSpaceId,
    ),
    "the Node install write did not add the child skill's second space",
  );
  assert(
    nodeServers.get(ids.childServer)?.allSpaces === false &&
      nodeServers.get(ids.childServer)?.spaceId === spaceId,
    "the Node install write left the child server misplaced",
  );
  assert(
    nodeInstallState.serverSpaces.some(
      (row) => row.serverId === ids.childServer && row.spaceId === secondSpaceId,
    ),
    "the Node install write did not add the child server's second space",
  );

  // 3. Rust limits the skill to the first and second space (home plus one availability row), and
  // Node reads the result and the row. Node then moves the home to the second space, Rust reads
  // it, and Node brings it back from that space, which Rust reads again.
  const addRow = await sendSet(edge, {
    headers,
    body: setInput("skill", ids.skill, false, [spaceId, secondSpaceId]),
  });
  assert(
    addRow.response.status === 200,
    `Rust skill availability row answered ${addRow.response.status}: ${addRow.text.slice(0, 500)}`,
  );
  assertPlacement({
    entries: JSON.parse(addRow.text),
    label: "Rust skill availability result",
    expected: { json: { allSpaces: false, spaceIds: [spaceId, secondSpaceId] } },
    assert,
  });
  const nodeAfterSkill = await itemsThroughNode();
  assertPlacement({
    entries: availabilityOf(nodeAfterSkill, ids.skill),
    label: "Node-read skill after the Rust write",
    expected: { allSpaces: false, spaceIds: [spaceId, secondSpaceId] },
    assert,
  });
  const rowStateAfterAdd = await rowState();
  assert(
    rowStateAfterAdd.skills.find((row) => row.id === ids.skill)?.spaceId === spaceId,
    "the Rust skill write moved the row's home space",
  );
  assert(
    rowStateAfterAdd.skillSpaces.some(
      (row) => row.skillId === ids.skill && row.spaceId === secondSpaceId,
    ),
    "the Rust skill write did not insert the availability row",
  );

  const nodeMoveHome = await sendSet(api, {
    headers,
    body: setInput("skill", ids.skill, false, [secondSpaceId]),
  });
  assert(
    nodeMoveHome.response.status === 200,
    `Node skill move answered ${nodeMoveHome.response.status}: ${nodeMoveHome.text.slice(0, 500)}`,
  );
  assertPlacement({
    entries: JSON.parse(nodeMoveHome.text),
    label: "Node skill move result",
    expected: { json: { allSpaces: false, spaceIds: [secondSpaceId] } },
    assert,
  });
  const rustAfterMove = await itemsThroughRust();
  assertPlacement({
    entries: availabilityOf(rustAfterMove, ids.skill),
    label: "Rust-read skill after the Node home move",
    expected: { allSpaces: false, spaceIds: [secondSpaceId] },
    assert,
  });
  const movedState = await rowState();
  assert(
    movedState.skills.find((row) => row.id === ids.skill)?.spaceId === secondSpaceId,
    "the Node skill write did not move the row's home space",
  );
  assert(
    movedState.skillSpaces.every((row) => row.skillId !== ids.skill),
    "the Node skill home move left an availability row",
  );

  const secondSpaceHeaders = { ...headers, "x-rakazo-space-id": secondSpaceId };
  const nodeSkillBack = await sendSet(api, {
    headers: secondSpaceHeaders,
    body: setInput("skill", ids.skill, false, [spaceId]),
  });
  assert(
    nodeSkillBack.response.status === 200,
    `Node skill back answered ${nodeSkillBack.response.status}: ${nodeSkillBack.text.slice(0, 500)}`,
  );
  assertPlacement({
    entries: JSON.parse(nodeSkillBack.text),
    label: "Node skill back result",
    expected: { json: { allSpaces: false, spaceIds: [spaceId] } },
    assert,
  });
  const rustAfterSkillBack = await itemsThroughRust();
  assertPlacement({
    entries: availabilityOf(rustAfterSkillBack, ids.skill),
    label: "Rust-read skill after the Node write",
    expected: { allSpaces: false, spaceIds: [spaceId] },
    assert,
  });

  // 4. A name conflict and a non-member space match Node byte for byte and change no row.
  const conflictInput = setInput("skill", ids.conflictA, false, [spaceId, secondSpaceId]);
  const conflictBefore = await rowState();
  const nodeConflict = await sendSet(api, { headers, body: conflictInput });
  const conflictAfterNode = await rowState();
  assert(
    nodeConflict.response.status === 409,
    `direct Node conflict answered ${nodeConflict.response.status}`,
  );
  assert(
    JSON.stringify(conflictAfterNode) === JSON.stringify(conflictBefore),
    "the direct Node conflict changed a row",
  );
  const rustConflict = await sendSet(edge, { headers, body: conflictInput });
  const conflictAfterRust = await rowState();
  assert(
    rustConflict.response.status === 409,
    `edge conflict answered ${rustConflict.response.status}: ${rustConflict.text.slice(0, 500)}`,
  );
  assert(
    rustConflict.text === nodeConflict.text,
    `edge conflict ${rustConflict.text} differs from Node ${nodeConflict.text}`,
  );
  assert(
    JSON.stringify(conflictAfterRust) === JSON.stringify(conflictBefore),
    "the edge conflict changed a row",
  );
  assert(
    rustConflict.text.includes('"code":"CONFLICT"'),
    `edge conflict is not Node's CONFLICT envelope: ${rustConflict.text}`,
  );

  // A real space the actor is not a member of.
  const nonMemberUser = await signUpSecondUser({ edge, origin });
  assert(
    nonMemberUser.response.status === 200,
    `non-member signup answered ${nonMemberUser.response.status}: ${nonMemberUser.body.slice(0, 500)}`,
  );
  const nonMemberMe = await fetch(`${edge}/rpc/me`, {
    method: "POST",
    headers: {
      "content-type": "application/json",
      origin,
      cookie: nonMemberUser.jar.cookieHeader(),
    },
    body: "{}",
  });
  const nonMemberMeBody = await nonMemberMe.text();
  assert(nonMemberMe.status === 200, `non-member me answered ${nonMemberMe.status}`);
  const nonMemberSpaceId = JSON.parse(nonMemberMeBody).json.spaceId;
  assert(typeof nonMemberSpaceId === "string", "non-member me returned no space");

  const nonMemberInput = setInput("skill", ids.skill, false, [spaceId, nonMemberSpaceId]);
  const nonMemberBefore = await rowState();
  const nodeNonMember = await sendSet(api, { headers, body: nonMemberInput });
  const nonMemberAfterNode = await rowState();
  assert(
    nodeNonMember.response.status === 404,
    `direct Node non-member answered ${nodeNonMember.response.status}`,
  );
  assert(
    JSON.stringify(nonMemberAfterNode) === JSON.stringify(nonMemberBefore),
    "the direct Node non-member refusal changed a row",
  );
  const rustNonMember = await sendSet(edge, { headers, body: nonMemberInput });
  const nonMemberAfterRust = await rowState();
  assert(
    rustNonMember.response.status === 404,
    `edge non-member answered ${rustNonMember.response.status}: ${rustNonMember.text.slice(0, 500)}`,
  );
  assert(
    rustNonMember.text === nodeNonMember.text,
    `edge non-member ${rustNonMember.text} differs from Node ${nodeNonMember.text}`,
  );
  assert(
    JSON.stringify(nonMemberAfterRust) === JSON.stringify(nonMemberBefore),
    "the edge non-member refusal changed a row",
  );
  assert(
    rustNonMember.text.includes('"code":"NOT_FOUND"'),
    `edge non-member is not Node's NOT_FOUND envelope: ${rustNonMember.text}`,
  );

  // 5. No session and an untrusted Origin answer Node's exact envelopes through the edge.
  const anonymousHeaders = { "content-type": "application/json", origin };
  const anonymousBody = setInput("skill", ids.skill, false, [spaceId]);
  const directAnonymous = await sendSet(api, { headers: anonymousHeaders, body: anonymousBody });
  const edgeAnonymous = await sendSet(edge, { headers: anonymousHeaders, body: anonymousBody });
  assert(
    directAnonymous.response.status === 401,
    `direct Node set answered ${directAnonymous.response.status}`,
  );
  assert(
    edgeAnonymous.response.status === 401,
    `edge set answered ${edgeAnonymous.response.status}: ${edgeAnonymous.text}`,
  );
  assert(
    edgeAnonymous.text === directAnonymous.text,
    `edge 401 ${edgeAnonymous.text} differs from Node ${directAnonymous.text}`,
  );
  assert(
    edgeAnonymous.response.headers.get("access-control-expose-headers") === "x-rakazo-build",
    "edge 401 did not reach Rust",
  );

  const refusedHeaders = {
    "content-type": "application/json",
    origin: "https://untrusted.example.test",
    cookie: cookieHeader(),
  };
  const directRefused = await sendSet(api, { headers: refusedHeaders, body: anonymousBody });
  const edgeRefused = await sendSet(edge, { headers: refusedHeaders, body: anonymousBody });
  assert(
    directRefused.response.status === 403,
    `direct Node set answered ${directRefused.response.status}`,
  );
  assert(edgeRefused.response.status === 403, `edge set answered ${edgeRefused.response.status}`);
  assert(
    edgeRefused.text === directRefused.text,
    `edge 403 ${edgeRefused.text} differs from Node ${directRefused.text}`,
  );
  assert(
    edgeRefused.response.headers.get("access-control-expose-headers") === "x-rakazo-build",
    "edge 403 did not reach Rust",
  );

  // 6. Every other method and path form stays on Node and keeps Node's expose marker.
  const fallbacks = [
    ["GET", SET_PATH, undefined],
    ["OPTIONS", SET_PATH, undefined],
    ["PUT", SET_PATH, undefined],
    ["POST", `${SET_PATH}/`, setInput("skill", ids.skill, false, [spaceId])],
    ["POST", `${SET_PATH}?x=1`, setInput("skill", ids.skill, false, [spaceId])],
    ["POST", "/RPC/availability/set", setInput("skill", ids.skill, false, [spaceId])],
    ["POST", "/rpc/availabilit%79/set", setInput("skill", ids.skill, false, [spaceId])],
  ];
  for (const [method, path, body] of fallbacks) {
    const init = {
      method,
      headers: {
        origin,
        cookie: cookieHeader(),
        ...(body === undefined ? {} : { "content-type": "application/json" }),
      },
      ...(body === undefined ? {} : { body: JSON.stringify({ json: body }) }),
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
    assert(
      throughEdge.headers.get("access-control-expose-headers") === directExpose,
      `edge ${method} ${path} did not reach Node`,
    );
    assert(
      throughEdge.headers.get("access-control-allow-origin") === origin,
      `edge ${method} ${path} did not reach Node`,
    );
  }

  return {
    installAllSpacesViaRust: true,
    installPlacedByNodeReadByRust: true,
    childPlacementFollowedInstall: true,
    childSecretMovedToAccountScope: true,
    skillAvailabilityRowViaRust: true,
    skillRowReadByNode: true,
    skillHomeMovedViaNodeReadByRust: true,
    skillBackViaNodeReadByRust: true,
    conflict: 409,
    conflictBodyByteEqual: true,
    conflictRowsUnchanged: true,
    nonMember: 404,
    nonMemberBodyByteEqual: true,
    nonMemberRowsUnchanged: true,
    anonymous: 401,
    untrustedOrigin: 403,
    fallbacksStayedOnNode: fallbacks.map(([method, path]) => `${method} ${path}`),
    routedToRust: true,
  };
}

// Authenticated bot-section CRUD proof for the edge topology. It seeds two bots and two chat groups
// for the signup user through the shared system-context SQL client, then drives create, list,
// update, and remove through Rust and Node in both directions. Conflict and missing refusals are
// compared byte for byte and must leave every row unchanged. The report carries booleans, counts,
// and labels only: no ids, names chosen by a person, cookies, or bodies.
import { createEventQueue, pumpSse } from "./edge-proof-helpers.mjs";
import { withSystemClient } from "./topology-availability.mjs";

const LIST_PATH = "/rpc/botSections/list";
const CREATE_PATH = "/rpc/botSections/create";
const UPDATE_PATH = "/rpc/botSections/update";
const REMOVE_PATH = "/rpc/botSections/remove";
const ISO_MILLISECONDS = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z$/;

export function botSectionIds(userId) {
  return {
    botFree: `${userId}-topology-section-bot`,
    botFiled: `${userId}-topology-section-filed-bot`,
    botConflict: `${userId}-topology-section-conflict-bot`,
    botDoomed: `${userId}-topology-section-doomed-bot`,
    groupFree: `${userId}-topology-section-group`,
    groupFiled: `${userId}-topology-section-filed-group`,
    groupDoomed: `${userId}-topology-section-doomed-group`,
    sectionFiled: `${userId}-topology-section-filed`,
    sectionDoomed: `${userId}-topology-section-doomed`,
    botIds: [
      `${userId}-topology-section-bot`,
      `${userId}-topology-section-filed-bot`,
      `${userId}-topology-section-conflict-bot`,
      `${userId}-topology-section-doomed-bot`,
    ],
    groupIds: [
      `${userId}-topology-section-group`,
      `${userId}-topology-section-filed-group`,
      `${userId}-topology-section-doomed-group`,
    ],
    sectionIds: [`${userId}-topology-section-filed`, `${userId}-topology-section-doomed`],
  };
}

/**
 * Rebuilds the proof's bots, groups, and two sections: one filed section holding a bot and a group
 * for the Node-side removal, and one doomed section holding a bot and a group for the Rust-side
 * removal. A third bot has no section and is used for creation and the conflict check.
 */
export async function seedBotSectionTargets({ databaseUrl, userId, spaceId }) {
  const ids = botSectionIds(userId);
  await withSystemClient(databaseUrl, async (client) => {
    await client.query(`UPDATE "bots" SET "sectionId" = NULL WHERE "id" = ANY($1)`, [ids.botIds]);
    await client.query(`UPDATE "chat_groups" SET "sectionId" = NULL WHERE "id" = ANY($1)`, [
      ids.groupIds,
    ]);
    await client.query(`DELETE FROM "bot_sections" WHERE "id" = ANY($1)`, [ids.sectionIds]);
    await client.query(`DELETE FROM "bots" WHERE "id" = ANY($1)`, [ids.botIds]);
    await client.query(`DELETE FROM "chat_groups" WHERE "id" = ANY($1)`, [ids.groupIds]);
    for (const [id, name] of [
      [ids.sectionFiled, "Topology Filed"],
      [ids.sectionDoomed, "Topology Doomed"],
    ]) {
      await client.query(
        `INSERT INTO "bot_sections" ("id", "spaceId", "userId", "name", "position", "createdAt", "updatedAt")
         VALUES ($1, $2, $3, $4, 0, now(), now())`,
        [id, spaceId, userId, name],
      );
    }
    for (const [id, sectionId] of [
      [ids.botFiled, ids.sectionFiled],
      [ids.botDoomed, ids.sectionDoomed],
      [ids.botFree, null],
      [ids.botConflict, null],
    ]) {
      await client.query(
        `INSERT INTO "bots" ("id", "spaceId", "userId", "name", "color", "sectionId", "createdAt", "updatedAt")
         VALUES ($1, $2, $3, 'Topology Section Bot', '#000000', $4, now(), now())`,
        [id, spaceId, userId, sectionId],
      );
    }
    for (const [id, sectionId] of [
      [ids.groupFiled, ids.sectionFiled],
      [ids.groupDoomed, ids.sectionDoomed],
      [ids.groupFree, null],
    ]) {
      await client.query(
        `INSERT INTO "chat_groups" ("id", "spaceId", "userId", "name", "sectionId", "createdAt", "updatedAt")
         VALUES ($1, $2, $3, 'Topology Section Group', $4, now(), now())`,
        [id, spaceId, userId, sectionId],
      );
    }
  });
  return ids;
}

/** Every section, bot, and group in the Space, for exact and unchanged-on-error checks. */
export async function readBotSectionRows({ databaseUrl, spaceId }) {
  return withSystemClient(databaseUrl, async (client) => {
    const sections = await client.query(
      `SELECT "id", "spaceId", "userId", "name", "position", "createdAt", "updatedAt"
       FROM "bot_sections" WHERE "spaceId" = $1 ORDER BY "id"`,
      [spaceId],
    );
    const bots = await client.query(
      `SELECT "id", "spaceId", "userId", "name", "position", "sectionId", "archivedAt", "createdAt", "updatedAt"
       FROM "bots" WHERE "spaceId" = $1 ORDER BY "id"`,
      [spaceId],
    );
    const groups = await client.query(
      `SELECT "id", "spaceId", "userId", "name", "sectionId", "archivedAt", "createdAt", "updatedAt"
       FROM "chat_groups" WHERE "spaceId" = $1 ORDER BY "id"`,
      [spaceId],
    );
    return { sections: sections.rows, bots: bots.rows, groups: groups.rows };
  });
}

async function send(base, path, { headers, body }) {
  const response = await fetch(`${base}${path}`, {
    method: "POST",
    headers,
    body: JSON.stringify({ json: body }),
  });
  return { response, text: await response.text() };
}

function assertSectionBody({ text, label, assert, expectedName, expectedPosition }) {
  const parsed = JSON.parse(text);
  assert(parsed && typeof parsed.json === "object", `${label} is not {json:{...}}: ${text}`);
  const section = parsed.json;
  assert(
    Object.keys(section).join(",") === "id,name,position,createdAt,updatedAt",
    `${label} field order is ${Object.keys(section).join(",")}`,
  );
  assert(typeof section.id === "string" && section.id.length > 0, `${label} has no id`);
  assert(
    ISO_MILLISECONDS.test(section.createdAt) && ISO_MILLISECONDS.test(section.updatedAt),
    `${label} timestamps are not Prisma ISO milliseconds`,
  );
  if (expectedName !== undefined)
    assert(section.name === expectedName, `${label} name is ${section.name}`);
  if (expectedPosition !== undefined)
    assert(section.position === expectedPosition, `${label} position is ${section.position}`);
  return section;
}

function stableRows(state) {
  const order = (rows) => [...rows].sort((a, b) => a.id.localeCompare(b.id));
  return JSON.stringify({
    sections: order(state.sections),
    bots: order(state.bots),
    groups: order(state.groups),
  });
}

/**
 * Proves the four section routes through the edge: Rust create then Node read, Node create then
 * Rust list/update, both removals with their released rows, conflict and missing refusals that
 * match Node's bytes and leave rows unchanged, 401/403, and Node ownership of every other form.
 */
export async function proveBotSections({
  api,
  edge,
  origin,
  cookieHeader,
  assert,
  rememberCookies,
  userId,
  spaceId,
  databaseUrl,
}) {
  const ids = await seedBotSectionTargets({ databaseUrl, userId, spaceId });
  const headers = { "content-type": "application/json", origin, cookie: cookieHeader() };
  const state = () => readBotSectionRows({ databaseUrl, spaceId });
  const listThroughNode = async () => {
    const response = await fetch(`${api}${LIST_PATH}`, {
      method: "POST",
      headers,
      body: "{}",
    });
    const text = await response.text();
    assert(response.status === 200, `direct Node list answered ${response.status}: ${text}`);
    return JSON.parse(text).json;
  };
  const listThroughRust = async () => {
    const response = await fetch(`${edge}${LIST_PATH}`, {
      method: "POST",
      headers,
      body: "{}",
    });
    const text = await response.text();
    assert(response.status === 200, `Rust list answered ${response.status}: ${text}`);
    return JSON.parse(text).json;
  };

  // 1. Rust creates a section for a bot; Node lists it and the row is filed.
  const rustCreate = await send(edge, CREATE_PATH, {
    headers,
    body: { botId: ids.botFree, name: "  Topology Rust Section  " },
  });
  assert(
    rustCreate.response.status === 200,
    `Rust create answered ${rustCreate.response.status}: ${rustCreate.text.slice(0, 500)}`,
  );
  const rustSection = assertSectionBody({
    text: rustCreate.text,
    label: "Rust create",
    assert,
    expectedName: "Topology Rust Section",
    expectedPosition: 1,
  });
  rememberCookies(rustCreate.response);
  const nodeAfterRustCreate = await listThroughNode();
  assert(
    nodeAfterRustCreate.some((section) => section.id === rustSection.id),
    "Node did not list the section Rust created",
  );
  const afterRustCreate = await state();
  assert(
    afterRustCreate.bots.find((row) => row.id === ids.botFree)?.sectionId === rustSection.id,
    "Rust create did not file the bot",
  );

  // 2. Node creates one for a group; Rust lists it, renames it, and Node reads the rename.
  const nodeCreate = await send(api, CREATE_PATH, {
    headers,
    body: { groupId: ids.groupFree, name: "Topology Node Section" },
  });
  assert(
    nodeCreate.response.status === 200,
    `Node create answered ${nodeCreate.response.status}: ${nodeCreate.text.slice(0, 500)}`,
  );
  const nodeSection = assertSectionBody({
    text: nodeCreate.text,
    label: "Node create",
    assert,
    expectedName: "Topology Node Section",
    expectedPosition: 2,
  });
  const rustListAfterNodeCreate = await listThroughRust();
  assert(
    rustListAfterNodeCreate.some((section) => section.id === nodeSection.id),
    "Rust did not list the section Node created",
  );
  const rustUpdate = await send(edge, UPDATE_PATH, {
    headers,
    body: { sectionId: nodeSection.id, name: "Topology Node Renamed" },
  });
  assert(
    rustUpdate.response.status === 200,
    `Rust update answered ${rustUpdate.response.status}: ${rustUpdate.text.slice(0, 500)}`,
  );
  assertSectionBody({
    text: rustUpdate.text,
    label: "Rust update",
    assert,
    expectedName: "Topology Node Renamed",
    expectedPosition: 2,
  });
  rememberCookies(rustUpdate.response);
  const nodeAfterRustUpdate = await listThroughNode();
  assert(
    nodeAfterRustUpdate.find((section) => section.id === nodeSection.id)?.name ===
      "Topology Node Renamed",
    "Node did not read the Rust rename",
  );
  const afterRustUpdate = await state();
  assert(
    afterRustUpdate.groups.find((row) => row.id === ids.groupFree)?.sectionId === nodeSection.id,
    "Node create did not file the group",
  );

  // 3. A rename onto another section's name matches Node's exact 409 and changes no row. Creation
  // never conflicts: it files into the existing same-named section instead.
  const conflictInput = { sectionId: rustSection.id, name: "Topology Node Renamed" };
  const conflictBefore = await state();
  const nodeConflict = await send(api, UPDATE_PATH, { headers, body: conflictInput });
  assert(
    nodeConflict.response.status === 409,
    `direct Node conflict answered ${nodeConflict.response.status}`,
  );
  const conflictAfterNode = await state();
  assert(
    stableRows(conflictAfterNode) === stableRows(conflictBefore),
    "the direct Node conflict changed a row",
  );
  const rustConflict = await send(edge, UPDATE_PATH, { headers, body: conflictInput });
  const conflictAfterRust = await state();
  assert(
    rustConflict.response.status === 409,
    `edge conflict answered ${rustConflict.response.status}: ${rustConflict.text.slice(0, 500)}`,
  );
  assert(
    rustConflict.text === nodeConflict.text,
    `edge conflict ${rustConflict.text} differs from Node ${nodeConflict.text}`,
  );
  assert(
    rustConflict.text.includes('"code":"CONFLICT"'),
    `edge conflict is not Node's CONFLICT envelope: ${rustConflict.text}`,
  );
  assert(
    stableRows(conflictAfterRust) === stableRows(conflictBefore),
    "the edge conflict changed a row",
  );

  const missingInput = { sectionId: "topology-missing-section", name: "Missing" };
  const missingBefore = await state();
  const nodeMissing = await send(api, UPDATE_PATH, { headers, body: missingInput });
  assert(
    nodeMissing.response.status === 404,
    `direct Node missing answered ${nodeMissing.response.status}`,
  );
  const rustMissing = await send(edge, UPDATE_PATH, { headers, body: missingInput });
  const missingAfterRust = await state();
  assert(
    rustMissing.response.status === 404,
    `edge missing answered ${rustMissing.response.status}: ${rustMissing.text.slice(0, 500)}`,
  );
  assert(
    rustMissing.text === nodeMissing.text,
    `edge missing ${rustMissing.text} differs from Node ${nodeMissing.text}`,
  );
  assert(
    stableRows(missingAfterRust) === stableRows(missingBefore),
    "the edge missing refusal changed a row",
  );

  // 4. Rust removes the doomed section, releasing its bot and group; Node removes the filed one.
  const rustRemove = await send(edge, REMOVE_PATH, {
    headers,
    body: { sectionId: ids.sectionDoomed },
  });
  assert(
    rustRemove.response.status === 200,
    `Rust remove answered ${rustRemove.response.status}: ${rustRemove.text.slice(0, 500)}`,
  );
  const removed = JSON.parse(rustRemove.text).json;
  assert(
    Object.keys(removed).join(",") === "id,releasedBots,releasedGroups",
    `Rust remove field order is ${Object.keys(removed).join(",")}`,
  );
  assert(
    removed.id === ids.sectionDoomed && removed.releasedBots === 1 && removed.releasedGroups === 1,
    `Rust remove released ${removed.releasedBots} bots and ${removed.releasedGroups} groups`,
  );
  rememberCookies(rustRemove.response);
  const afterRustRemove = await state();
  assert(
    !afterRustRemove.sections.some((row) => row.id === ids.sectionDoomed),
    "Rust remove left the section",
  );
  assert(
    afterRustRemove.bots.find((row) => row.id === ids.botDoomed)?.sectionId === null &&
      afterRustRemove.groups.find((row) => row.id === ids.groupDoomed)?.sectionId === null,
    "Rust remove did not release its rows",
  );

  const nodeRemove = await send(api, REMOVE_PATH, {
    headers,
    body: { sectionId: ids.sectionFiled },
  });
  assert(
    nodeRemove.response.status === 200,
    `Node remove answered ${nodeRemove.response.status}: ${nodeRemove.text.slice(0, 500)}`,
  );
  const removedByNode = JSON.parse(nodeRemove.text).json;
  assert(
    removedByNode.id === ids.sectionFiled &&
      removedByNode.releasedBots === 1 &&
      removedByNode.releasedGroups === 1,
    `Node remove released ${removedByNode.releasedBots} bots and ${removedByNode.releasedGroups} groups`,
  );
  const afterNodeRemove = await state();
  assert(
    !afterNodeRemove.sections.some((row) => row.id === ids.sectionFiled),
    "Node remove left the section",
  );
  assert(
    afterNodeRemove.bots.find((row) => row.id === ids.botFiled)?.sectionId === null &&
      afterNodeRemove.groups.find((row) => row.id === ids.groupFiled)?.sectionId === null,
    "Node remove did not release its rows",
  );
  const rustListAfterNodeRemove = await listThroughRust();
  assert(
    !rustListAfterNodeRemove.some((section) => section.id === ids.sectionFiled),
    "Rust still lists the section Node removed",
  );

  // 5. No session and an untrusted Origin answer Node's exact envelopes through the edge.
  const anonymousHeaders = { "content-type": "application/json", origin };
  const anonymousBody = { botId: ids.botConflict, name: "Anonymous" };
  const directAnonymous = await send(api, CREATE_PATH, {
    headers: anonymousHeaders,
    body: anonymousBody,
  });
  const edgeAnonymous = await send(edge, CREATE_PATH, {
    headers: anonymousHeaders,
    body: anonymousBody,
  });
  assert(
    directAnonymous.response.status === 401,
    `direct Node create answered ${directAnonymous.response.status}`,
  );
  assert(
    edgeAnonymous.response.status === 401,
    `edge create answered ${edgeAnonymous.response.status}: ${edgeAnonymous.text}`,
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
  const directRefused = await send(api, CREATE_PATH, {
    headers: refusedHeaders,
    body: anonymousBody,
  });
  const edgeRefused = await send(edge, CREATE_PATH, {
    headers: refusedHeaders,
    body: anonymousBody,
  });
  assert(
    directRefused.response.status === 403,
    `direct Node create answered ${directRefused.response.status}`,
  );
  assert(
    edgeRefused.response.status === 403,
    `edge create answered ${edgeRefused.response.status}`,
  );
  assert(
    edgeRefused.text === directRefused.text,
    `edge 403 ${edgeRefused.text} differs from Node ${directRefused.text}`,
  );
  assert(
    edgeRefused.response.headers.get("access-control-expose-headers") === "x-rakazo-build",
    "edge 403 did not reach Rust",
  );

  // 6. Every other method and path form stays on Node and keeps its expose marker.
  const fallbacks = [];
  for (const path of [LIST_PATH, CREATE_PATH, UPDATE_PATH, REMOVE_PATH]) {
    fallbacks.push(
      ["GET", path, undefined],
      ["OPTIONS", path, undefined],
      ["PUT", path, undefined],
      ["POST", `${path}/`, anonymousBody],
      ["POST", `${path}?x=1`, anonymousBody],
      ["POST", path.replace("/rpc/", "/RPC/"), anonymousBody],
      ["POST", path.replace("botSections", "botSection%73"), anonymousBody],
    );
  }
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

  const roster = await proveRosterSignals({
    api,
    edge,
    origin,
    cookieHeader,
    assert,
    rememberCookies,
    userId,
    spaceId,
    databaseUrl,
  });

  return {
    rustCreate: 200,
    nodeReadsRustCreate: true,
    nodeCreate: 200,
    rustListsNodeCreate: true,
    nodeReadsRustUpdate: true,
    rustRemove: 200,
    rustRemoveReleased: { bots: 1, groups: 1 },
    rustRemoveReleasedRows: true,
    nodeRemove: 200,
    nodeRemoveReleased: { bots: 1, groups: 1 },
    nodeRemoveReleasedRows: true,
    rustReadsNodeRemove: true,
    conflict: 409,
    conflictBodyByteEqual: true,
    conflictRowsUnchanged: true,
    missing: 404,
    missingBodyByteEqual: true,
    missingRowsUnchanged: true,
    anonymous: 401,
    untrustedOrigin: 403,
    fallbacksStayedOnNode: fallbacks.map(([method, path]) => `${method} ${path}`),
    rosterSignals: roster,
    routedToRust: true,
  };
}

/**
 * Proves the roster signal Node's middleware publishes for the three write procedures reaches the
 * notifications stream after Rust commits, including a same-name no-op rename, and that Node's own
 * write path still publishes without the bridge. The stream's first roster frame opens it; every
 * later one is a change. No signal is synthesized.
 */
async function proveRosterSignals({
  api,
  edge,
  origin,
  cookieHeader,
  assert,
  rememberCookies,
  userId,
  spaceId,
  databaseUrl,
}) {
  const mark = (name) => process.stderr.write(`roster probe: ${name}\n`);
  const withDeadline = (promise, milliseconds, label) =>
    Promise.race([
      promise,
      new Promise((_, reject) =>
        setTimeout(() => reject(new Error(`roster step timed out: ${label}`)), milliseconds),
      ),
    ]);
  mark("seed");
  const ids = await withDeadline(
    seedBotSectionTargets({ databaseUrl, userId, spaceId }),
    15_000,
    "seed",
  );
  const headers = { "content-type": "application/json", origin, cookie: cookieHeader() };
  const controller = new AbortController();
  mark("open stream");
  const streamPromise = fetch(`${edge}/rpc/notifications/subscribe`, {
    method: "POST",
    headers: { ...headers, accept: "text/event-stream" },
    body: "{}",
    signal: controller.signal,
  });
  // oRPC sends the response headers with the first event; a harmless preferences update opens the
  // stream now instead of waiting for a heartbeat. It is not a roster signal.
  const flush = await withDeadline(
    send(edge, "/rpc/preferences/update", {
      headers,
      body: { chatPreferences: { streamReplies: true } },
    }),
    10_000,
    "stream flush",
  );
  assert(
    flush.response.status === 200,
    `roster stream flush answered ${flush.response.status}: ${flush.text.slice(0, 500)}`,
  );
  const headerTimer = setTimeout(
    () => controller.abort(new Error("roster stream headers timed out")),
    5_000,
  );
  let stream;
  try {
    stream = await withDeadline(streamPromise, 5_000, "stream headers");
  } finally {
    clearTimeout(headerTimer);
  }
  mark("stream open");
  if (stream.status !== 200) {
    const text = await stream.text();
    throw new Error(`roster stream answered ${stream.status}: ${text.slice(0, 500)}`);
  }
  assert(
    (stream.headers.get("content-type") ?? "").startsWith("text/event-stream"),
    `roster stream content-type is ${stream.headers.get("content-type")}`,
  );

  const queue = createEventQueue();
  const pump = pumpSse(stream, queue, controller).catch((error) => {
    queue.fail(error instanceof Error ? error : new Error(String(error)));
  });
  const nextRoster = async (label) => {
    const deadline = Date.now() + 15_000;
    while (Date.now() < deadline) {
      try {
        const frame = await queue.next(Math.max(1, deadline - Date.now()));
        if (frame?.type === "roster") {
          mark(`roster after ${label}`);
          return;
        }
      } catch (error) {
        if (error instanceof Error && error.name === "SseTimeoutError") break;
        throw error;
      }
    }
    throw new Error(`no roster signal after ${label}`);
  };

  try {
    // The stream opens with one roster frame; later frames are the changes under test.
    await nextRoster("stream open");

    mark("rust create");
    const created = await withDeadline(
      send(edge, CREATE_PATH, {
        headers,
        body: { botId: ids.botFree, name: "Roster Rust Section" },
      }),
      10_000,
      "Rust create",
    );
    assert(
      created.response.status === 200,
      `Rust roster create answered ${created.response.status}: ${created.text.slice(0, 500)}`,
    );
    rememberCookies(created.response);
    const rustSection = assertSectionBody({
      text: created.text,
      label: "Rust roster create",
      assert,
      expectedName: "Roster Rust Section",
    });
    await nextRoster("Rust create");

    mark("rust update");
    const renamed = await withDeadline(
      send(edge, UPDATE_PATH, {
        headers,
        body: { sectionId: rustSection.id, name: "Roster Rust Renamed" },
      }),
      10_000,
      "Rust update",
    );
    assert(
      renamed.response.status === 200,
      `Rust roster update answered ${renamed.response.status}: ${renamed.text.slice(0, 500)}`,
    );
    await nextRoster("Rust update");

    // Node publishes this one too: the repository returns the section unchanged.
    mark("rust same-name update");
    const sameName = await withDeadline(
      send(edge, UPDATE_PATH, {
        headers,
        body: { sectionId: rustSection.id, name: "Roster Rust Renamed" },
      }),
      10_000,
      "Rust same-name update",
    );
    assert(
      sameName.response.status === 200,
      `Rust same-name update answered ${sameName.response.status}: ${sameName.text.slice(0, 500)}`,
    );
    await nextRoster("Rust same-name update");

    mark("rust remove");
    const removed = await withDeadline(
      send(edge, REMOVE_PATH, {
        headers,
        body: { sectionId: rustSection.id },
      }),
      10_000,
      "Rust remove",
    );
    assert(
      removed.response.status === 200,
      `Rust roster remove answered ${removed.response.status}: ${removed.text.slice(0, 500)}`,
    );
    await nextRoster("Rust remove");

    // Control: Node's own middleware publishes for its own write, without the Rust bridge.
    mark("node control");
    const nodeCreated = await withDeadline(
      send(api, CREATE_PATH, {
        headers,
        body: { botId: ids.botConflict, name: "Roster Node Section" },
      }),
      10_000,
      "Node create",
    );
    assert(
      nodeCreated.response.status === 200,
      `Node roster create answered ${nodeCreated.response.status}: ${nodeCreated.text.slice(0, 500)}`,
    );
    rememberCookies(nodeCreated.response);
    await nextRoster("Node create");

    return {
      rustCreate: true,
      rustUpdate: true,
      rustSameNameUpdate: true,
      rustRemove: true,
      nodeControl: true,
    };
  } finally {
    controller.abort();
    await pump.catch(() => undefined);
  }
}

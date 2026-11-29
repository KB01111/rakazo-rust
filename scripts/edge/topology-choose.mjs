// Authenticated availability batch-write proof for the edge topology. It reseeds the shared
// synthetic items, runs Rust then Node as the writer, and reads the result back through the other
// side. It uses the same system-context seed and row reader as the items and set proofs.
import {
  readAvailabilityRows,
  seedAvailabilityItems,
  signUpSecondUser,
} from "./topology-availability.mjs";

function availabilityOf(items, id) {
  return items.json.find((item) => item.id === id)?.availability;
}

function assertPlacement({ entries, label, expected, assert }) {
  assert(
    JSON.stringify(entries) === JSON.stringify(expected),
    `${label} is ${JSON.stringify(entries)}, expected ${JSON.stringify(expected)}`,
  );
}

const CHOOSE_PATH = "/rpc/availability/chooseForSpace";

function chooseInput(spaceId, items) {
  return { spaceId, items };
}

async function sendChoose(base, { headers, body }) {
  const response = await fetch(`${base}${CHOOSE_PATH}`, {
    method: "POST",
    headers,
    body: JSON.stringify({ json: body }),
  });
  return { response, text: await response.text() };
}

/**
 * Proves the batch write route through the edge: Rust choose then Node read, and Node choose then
 * Rust read, for a skill and an install; exact availability and child rows; a name conflict and a
 * real non-member refusal with Node's exact bytes and unchanged rows; 401/403; and that every other
 * form stays on Node. It reseeds the shared items before each direction so the transitions are
 * observable. Every prior proof step is untouched.
 */
export async function proveAvailabilityChoose({
  api,
  edge,
  origin,
  cookieHeader,
  assert,
  rememberCookies,
  userId,
  spaceId,
  secondSpaceId,
  thirdSpaceId,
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
  const chosen = [
    { kind: "install", id: ids.install },
    { kind: "skill", id: ids.chooseSkill },
  ];
  const expectTransitions = (items, label) => {
    assertPlacement({
      entries: availabilityOf(items, ids.install),
      label: `${label} install availability`,
      expected: { allSpaces: false, spaceIds: [spaceId, secondSpaceId, thirdSpaceId] },
      assert,
    });
    assertPlacement({
      entries: availabilityOf(items, ids.chooseSkill),
      label: `${label} skill availability`,
      expected: { allSpaces: false, spaceIds: [spaceId, thirdSpaceId] },
      assert,
    });
    // The seeded all-spaces skill was left out, so it moves to the actor's other spaces.
    assertPlacement({
      entries: availabilityOf(items, ids.skill),
      label: `${label} left-out all-spaces skill`,
      expected: { allSpaces: false, spaceIds: [spaceId, secondSpaceId] },
      assert,
    });
  };
  const expectRows = (state, label) => {
    const skills = new Map(state.skills.map((row) => [row.id, row]));
    const servers = new Map(state.servers.map((row) => [row.id, row]));
    assert(
      skills.get(ids.chooseSkill)?.spaceId === spaceId,
      `${label} moved the choose skill's home`,
    );
    assert(
      state.skillSpaces.some(
        (row) => row.skillId === ids.chooseSkill && row.spaceId === thirdSpaceId,
      ),
      `${label} did not add the choose skill's third space`,
    );
    assert(
      state.skillSpaces.some(
        (row) => row.skillId === ids.childSkill && row.spaceId === thirdSpaceId,
      ),
      `${label} did not cascade to the child skill`,
    );
    assert(
      state.serverSpaces.some(
        (row) => row.serverId === ids.childServer && row.spaceId === thirdSpaceId,
      ),
      `${label} did not cascade to the child server`,
    );
    assert(
      state.installSpaces.some(
        (row) => row.installId === ids.install && row.spaceId === thirdSpaceId,
      ),
      `${label} did not add the install's third space`,
    );
    assert(
      skills.get(ids.skill)?.allSpaces === false && skills.get(ids.skill)?.spaceId === spaceId,
      `${label} left the all-spaces skill everywhere`,
    );
    assert(
      state.secrets.find((row) => row.id === ids.secret)?.spaceId === null,
      `${label} left the child server's secret in one space`,
    );
    assert(servers.get(ids.childServer)?.allSpaces === false, `${label} child server allSpaces`);
  };

  // 1. Rust chooses the install and the skill into the third space; Node reads the result.
  const rustChoose = await sendChoose(edge, {
    headers,
    body: chooseInput(thirdSpaceId, chosen),
  });
  assert(
    rustChoose.response.status === 200,
    `Rust choose answered ${rustChoose.response.status}: ${rustChoose.text.slice(0, 500)}`,
  );
  assertPlacement({
    entries: JSON.parse(rustChoose.text),
    label: "Rust choose result",
    expected: { json: { ok: true } },
    assert,
  });
  rememberCookies(rustChoose.response);
  const nodeAfterRustChoose = await itemsThroughNode();
  expectTransitions(nodeAfterRustChoose, "Node-read after the Rust choose");
  const rustChooseRows = await rowState();
  expectRows(rustChooseRows, "Rust choose");

  // 2. The same transition through Node, read back through Rust.
  await seedAvailabilityItems({ databaseUrl, userId, spaceId, secondSpaceId });
  const nodeChoose = await sendChoose(api, {
    headers,
    body: chooseInput(thirdSpaceId, chosen),
  });
  assert(
    nodeChoose.response.status === 200,
    `Node choose answered ${nodeChoose.response.status}: ${nodeChoose.text.slice(0, 500)}`,
  );
  assertPlacement({
    entries: JSON.parse(nodeChoose.text),
    label: "Node choose result",
    expected: { json: { ok: true } },
    assert,
  });
  rememberCookies(nodeChoose.response);
  const rustAfterNodeChoose = await itemsThroughRust();
  expectTransitions(rustAfterNodeChoose, "Rust-read after the Node choose");
  const nodeChooseRows = await rowState();
  expectRows(nodeChooseRows, "Node choose");
  const stableRows = (state) =>
    JSON.stringify({
      skills: state.skills.map(({ updated_at: _updated, ...row }) => row),
      servers: state.servers.map(({ updated_at: _updated, ...row }) => row),
      installs: state.installs,
      skillSpaces: state.skillSpaces,
      serverSpaces: state.serverSpaces,
      installSpaces: state.installSpaces,
      secrets: state.secrets,
    });
  assert(
    stableRows(nodeChooseRows) === stableRows(rustChooseRows),
    "Node choose and Rust choose left different rows",
  );

  // 3. A name conflict matches Node byte for byte and changes no row. The seeded conflict skills
  // live in the first and second spaces, so moving the first into the second conflicts.
  const conflictInput = chooseInput(secondSpaceId, [{ kind: "skill", id: ids.conflictA }]);
  const conflictBefore = await rowState();
  const nodeConflict = await sendChoose(api, { headers, body: conflictInput });
  const conflictAfterNode = await rowState();
  assert(
    nodeConflict.response.status === 409,
    `direct Node choose conflict answered ${nodeConflict.response.status}`,
  );
  assert(
    JSON.stringify(conflictAfterNode) === JSON.stringify(conflictBefore),
    "the direct Node choose conflict changed a row",
  );
  const rustConflict = await sendChoose(edge, { headers, body: conflictInput });
  const conflictAfterRust = await rowState();
  assert(
    rustConflict.response.status === 409,
    `edge choose conflict answered ${rustConflict.response.status}: ${rustConflict.text.slice(0, 500)}`,
  );
  assert(
    rustConflict.text === nodeConflict.text,
    `edge choose conflict ${rustConflict.text} differs from Node ${nodeConflict.text}`,
  );
  assert(
    JSON.stringify(conflictAfterRust) === JSON.stringify(conflictBefore),
    "the edge choose conflict changed a row",
  );

  // 4. A real space the actor is not a member of.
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

  const nonMemberInput = chooseInput(nonMemberSpaceId, [{ kind: "skill", id: ids.chooseSkill }]);
  const nonMemberBefore = await rowState();
  const nodeNonMember = await sendChoose(api, { headers, body: nonMemberInput });
  const nonMemberAfterNode = await rowState();
  assert(
    nodeNonMember.response.status === 404,
    `direct Node choose non-member answered ${nodeNonMember.response.status}`,
  );
  assert(
    JSON.stringify(nonMemberAfterNode) === JSON.stringify(nonMemberBefore),
    "the direct Node choose non-member refusal changed a row",
  );
  const rustNonMember = await sendChoose(edge, { headers, body: nonMemberInput });
  const nonMemberAfterRust = await rowState();
  assert(
    rustNonMember.response.status === 404,
    `edge choose non-member answered ${rustNonMember.response.status}: ${rustNonMember.text.slice(0, 500)}`,
  );
  assert(
    rustNonMember.text === nodeNonMember.text,
    `edge choose non-member ${rustNonMember.text} differs from Node ${nodeNonMember.text}`,
  );
  assert(
    JSON.stringify(nonMemberAfterRust) === JSON.stringify(nonMemberBefore),
    "the edge choose non-member refusal changed a row",
  );

  // 5. No session and an untrusted Origin answer Node's exact envelopes through the edge.
  const anonymousHeaders = { "content-type": "application/json", origin };
  const anonymousBody = chooseInput(thirdSpaceId, chosen);
  const directAnonymous = await sendChoose(api, {
    headers: anonymousHeaders,
    body: anonymousBody,
  });
  const edgeAnonymous = await sendChoose(edge, {
    headers: anonymousHeaders,
    body: anonymousBody,
  });
  assert(
    directAnonymous.response.status === 401,
    `direct Node choose answered ${directAnonymous.response.status}`,
  );
  assert(
    edgeAnonymous.response.status === 401,
    `edge choose answered ${edgeAnonymous.response.status}: ${edgeAnonymous.text}`,
  );
  assert(
    edgeAnonymous.text === directAnonymous.text,
    `edge choose 401 ${edgeAnonymous.text} differs from Node ${directAnonymous.text}`,
  );
  assert(
    edgeAnonymous.response.headers.get("access-control-expose-headers") === "x-rakazo-build",
    "edge choose 401 did not reach Rust",
  );

  const refusedHeaders = {
    "content-type": "application/json",
    origin: "https://untrusted.example.test",
    cookie: cookieHeader(),
  };
  const directRefused = await sendChoose(api, { headers: refusedHeaders, body: anonymousBody });
  const edgeRefused = await sendChoose(edge, { headers: refusedHeaders, body: anonymousBody });
  assert(
    directRefused.response.status === 403,
    `direct Node choose answered ${directRefused.response.status}`,
  );
  assert(
    edgeRefused.response.status === 403,
    `edge choose answered ${edgeRefused.response.status}`,
  );
  assert(
    edgeRefused.text === directRefused.text,
    `edge choose 403 ${edgeRefused.text} differs from Node ${directRefused.text}`,
  );
  assert(
    edgeRefused.response.headers.get("access-control-expose-headers") === "x-rakazo-build",
    "edge choose 403 did not reach Rust",
  );

  // 6. Every other method and path form stays on Node and keeps Node's expose marker.
  const fallbacks = [
    ["GET", CHOOSE_PATH, undefined],
    ["OPTIONS", CHOOSE_PATH, undefined],
    ["PUT", CHOOSE_PATH, undefined],
    ["POST", `${CHOOSE_PATH}/`, anonymousBody],
    ["POST", `${CHOOSE_PATH}?x=1`, anonymousBody],
    ["POST", "/RPC/availability/chooseForSpace", anonymousBody],
    ["POST", "/rpc/availabilit%79/chooseForSpace", anonymousBody],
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
    rustChoose: 200,
    nodeReadsRustChoose: true,
    nodeChoose: 200,
    rustReadsNodeChoose: true,
    exactAvailability: true,
    childPlacementFollowedInstall: true,
    leftOutAllSpacesMovedToOtherSpaces: true,
    nodeAndRustRowsEqual: true,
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

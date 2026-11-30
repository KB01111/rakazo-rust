// Authenticated approval-rule proof for the edge topology. It creates two dedicated Spaces, gives
// one the `confirmations` override so its copy is the Space's, then drives list, set, and remove
// through Rust and Node in both directions. Validation, a missing membership, and 401/403 refusals
// are compared byte for byte. The report carries booleans, counts, and labels only: no ids, match
// values chosen by a person, cookies, or bodies.
import { createRequire } from "node:module";
import { networkInterfaces } from "node:os";
import { withSystemClient } from "./topology-availability.mjs";

const LIST_PATH = "/rpc/approvalRules/list";
const SET_PATH = "/rpc/approvalRules/set";
const REMOVE_PATH = "/rpc/approvalRules/remove";
const ISO_MILLISECONDS = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z$/;

/** Rule ids this proof owns, so a repeated run starts from a known state. */
export function approvalRuleIds(userId) {
  const prefix = `${userId}-topology-approval`;
  return {
    prefix: `${prefix}-`,
    rules: [`${prefix}-seed-one`, `${prefix}-seed-two`, `${prefix}-seed-three`],
  };
}

/**
 * Removes the proof's rules and override rows for the given Spaces, then adds the two Spaces'
 * starting rules: one account rule, and one Space rule the proof never expects to see by default.
 */
export async function seedApprovalRules({ databaseUrl, userId, spaceIds }) {
  const ids = approvalRuleIds(userId);
  await withSystemClient(databaseUrl, async (client) => {
    await client.query(`DELETE FROM "user_action_approval_rules" WHERE "id" LIKE $1`, [
      `${ids.prefix}%`,
    ]);
    await client.query(`DELETE FROM "action_approval_rules" WHERE "id" LIKE $1`, [
      `${ids.prefix}%`,
    ]);
    await client.query(
      `DELETE FROM "space_setting_overrides"
       WHERE "userId" = $1 AND "spaceId" = ANY($2) AND "setting" = 'confirmations'`,
      [userId, spaceIds],
    );
    for (const [id, effect, kind, value] of [
      [ids.rules[0], "deny", "tool", "Topology Bash"],
      [ids.rules[1], "require_approval", "connector", "topology-connector"],
      [ids.rules[2], "always_allow", "category", "synthetic-legacy"],
    ]) {
      await client.query(
        `INSERT INTO "user_action_approval_rules"
           ("id", "userId", "effect", "matchKind", "matchValue", "createdAt")
         VALUES ($1, $2, $3, $4, $5, now())`,
        [id, userId, effect, kind, value],
      );
    }
  });
  return ids;
}

/** Adds the Space's confirmations override, which makes an omitted scope mean the Space's copy. */
export async function enableSpaceApprovalCopy({ databaseUrl, userId, spaceId }) {
  await withSystemClient(databaseUrl, async (client) => {
    await client.query(
      `INSERT INTO "space_setting_overrides" ("spaceId", "userId", "setting")
       VALUES ($1, $2, 'confirmations')
       ON CONFLICT ("spaceId", "userId", "setting") DO NOTHING`,
      [spaceId, userId],
    );
  });
}

/** Every approval rule for the user's account copy and the given Spaces. */
export async function readApprovalRuleRows({ databaseUrl, userId, spaceIds }) {
  return withSystemClient(databaseUrl, async (client) => {
    const account = await client.query(
      `SELECT "id", "effect", "matchKind", "matchValue", "createdAt"
       FROM "user_action_approval_rules" WHERE "userId" = $1 ORDER BY "createdAt", "id"`,
      [userId],
    );
    const space = await client.query(
      `SELECT "id", "effect", "matchKind", "matchValue", "createdByUserId", "spaceId", "createdAt"
       FROM "action_approval_rules" WHERE "spaceId" = ANY($1) ORDER BY "createdAt", "id"`,
      [spaceIds],
    );
    return { account: account.rows, space: space.rows };
  });
}

/**
 * The security and audit rows one request wrote, plus the labels Node copies at write time. All
 * rows are selected by the synthetic caller fields, so a repeated run never mixes with a prior one.
 */
export async function readApprovalAuditRows({ databaseUrl, userId, spaceId, ip, userAgent }) {
  return withSystemClient(databaseUrl, async (client) => {
    const event = await client.query(
      `SELECT "id", "type", "userId", "spaceId", "ip", "userAgent", "metadata"
       FROM "security_events"
       WHERE "userId" = $1 AND "ip" = $2 AND "userAgent" = $3 AND "type" = 'approval.policy.changed'
       ORDER BY "createdAt", "id"`,
      [userId, ip, userAgent],
    );
    const audit = await client.query(
      `SELECT "id", "organizationId", "spaceId", "spaceName", "actorType", "actorId",
              "actorLabel", "action", "targetType", "targetId", "targetLabel", "outcome",
              "runId", "threadId", "ip", "userAgent", "metadata"
       FROM "audit_events"
       WHERE "actorId" = $1 AND "ip" = $2 AND "userAgent" = $3
         AND "action" = 'approval.policy.changed'
       ORDER BY "createdAt", "id"`,
      [userId, ip, userAgent],
    );
    const space = await client.query(
      `SELECT "name", "organizationId" FROM "spaces" WHERE "id" = $1`,
      [spaceId],
    );
    const user = await client.query(`SELECT "email" FROM "user" WHERE "id" = $1`, [userId]);
    return {
      events: event.rows,
      audit: audit.rows,
      spaceName: space.rows[0]?.name,
      organizationId: space.rows[0]?.organizationId,
      email: user.rows[0]?.email,
    };
  });
}

function stableRows(rows) {
  const order = (value) => [...value].sort((a, b) => a.id.localeCompare(b.id));
  return JSON.stringify({ account: order(rows.account), space: order(rows.space) });
}

function assertRuleBody({ text, label, assert }) {
  const parsed = JSON.parse(text);
  assert(parsed && typeof parsed.json === "object", `${label} is not {json:{...}}: ${text}`);
  const rule = parsed.json;
  assert(
    Object.keys(rule).join(",") === "id,effect,matchKind,matchValue,createdAt",
    `${label} field order is ${Object.keys(rule).join(",")}`,
  );
  assert(typeof rule.id === "string" && rule.id.length > 0, `${label} has no id`);
  assert(
    ISO_MILLISECONDS.test(rule.createdAt),
    `${label} createdAt is not Prisma ISO milliseconds`,
  );
  return rule;
}

async function send(base, path, { headers, body }) {
  const response = await fetch(`${base}${path}`, {
    method: "POST",
    headers,
    body: JSON.stringify({ json: body }),
  });
  return { response, text: await response.text() };
}

/**
 * Proves the three approval-rule routes through the edge: account and Space copies with the
 * override row, explicit and implicit scope, replacement and exact re-save, both removals, a
 * validation refusal, the settings-lock 500, 401/403, and Node ownership of every other form. The
 * report carries booleans and counts only.
 */
export async function proveApprovalRules({
  api,
  edge,
  origin,
  cookieHeader,
  assert,
  rememberCookies,
  userId,
  spaceId,
  databaseUrl,
  rpc,
}) {
  const spaceB = await rpc("spaces/create", { name: "Topology Approval Space" });
  const spaceC = await rpc("spaces/create", { name: "Topology Lock Space" });
  const spaceIds = [spaceId, spaceB.id, spaceC.id];
  await seedApprovalRules({ databaseUrl, userId, spaceIds });
  const headers = (id = spaceId) => ({
    "content-type": "application/json",
    origin,
    cookie: cookieHeader(),
    "x-rakazo-space-id": id,
  });
  const state = () => readApprovalRuleRows({ databaseUrl, userId, spaceIds });
  const list = async (base, id, scope) => {
    const response = await fetch(`${base}${LIST_PATH}`, {
      method: "POST",
      headers: headers(id),
      body: scope === undefined ? "{}" : JSON.stringify({ json: { scope } }),
    });
    const text = await response.text();
    assert(response.status === 200, `list answered ${response.status}: ${text.slice(0, 300)}`);
    return JSON.parse(text).json;
  };
  const listThroughNode = (id, scope) => list(api, id, scope);
  const listThroughRust = (id, scope) => list(edge, id, scope);

  // 1. The account copy starts with the two seeded account rows and the legacy category row. The
  // edge reply must be Rust's: Rust omits Node's `x-voice-id` expose header.
  const rustAccountList = await fetch(`${edge}${LIST_PATH}`, {
    method: "POST",
    headers: headers(spaceId),
    body: JSON.stringify({ json: { scope: "account" } }),
  });
  const rustAccountText = await rustAccountList.text();
  const nodeAccountList = await fetch(`${api}${LIST_PATH}`, {
    method: "POST",
    headers: headers(spaceId),
    body: JSON.stringify({ json: { scope: "account" } }),
  });
  const nodeAccountText = await nodeAccountList.text();
  assert(rustAccountList.status === 200, `Rust account list answered ${rustAccountList.status}`);
  assert(
    nodeAccountList.status === 200,
    `direct Node account list answered ${nodeAccountList.status}`,
  );
  const rustListExpose = rustAccountList.headers.get("access-control-expose-headers");
  const nodeListExpose = nodeAccountList.headers.get("access-control-expose-headers");
  assert(
    rustListExpose === "x-rakazo-build",
    `edge list expose header is ${rustListExpose}, not Rust's x-rakazo-build`,
  );
  assert(
    nodeListExpose === "x-rakazo-build,x-voice-id",
    `direct Node list expose header is ${nodeListExpose}`,
  );
  const accountStart = JSON.parse(rustAccountText).json;
  assert(accountStart.length === 3, `Rust account list has ${accountStart.length} rows`);
  assert(
    accountStart.some((rule) => rule.matchKind === "category"),
    "a legacy category rule is missing from the list",
  );
  const rustRuleIds = accountStart.map((rule) => rule.id).sort();
  const nodeRuleIds = JSON.parse(nodeAccountText)
    .json.map((rule) => rule.id)
    .sort();
  assert(
    rustRuleIds.length === nodeRuleIds.length &&
      rustRuleIds.every((id, index) => id === nodeRuleIds[index]),
    "the edge and direct Node account lists name different rules",
  );

  // 2. Rust saves an account rule; Node reads it. Node saves another; Rust reads both.
  const rustSet = await send(edge, SET_PATH, {
    headers: headers(),
    body: { effect: "always_allow", matchKind: "tool", matchValue: "Topology Git" },
  });
  assert(
    rustSet.response.status === 200,
    `Rust set answered ${rustSet.response.status}: ${rustSet.text.slice(0, 300)}`,
  );
  assert(
    rustSet.response.headers.get("access-control-expose-headers") === "x-rakazo-build",
    `edge set expose header is ${rustSet.response.headers.get("access-control-expose-headers")}`,
  );
  const rustRule = assertRuleBody({ text: rustSet.text, label: "Rust set", assert });
  rememberCookies(rustSet.response);
  const nodeSeesRust = await listThroughNode(spaceId, "account");
  assert(
    nodeSeesRust.some((rule) => rule.id === rustRule.id),
    "Node did not list the rule Rust saved",
  );

  const nodeSet = await send(api, SET_PATH, {
    headers: headers(),
    body: { effect: "deny", matchKind: "site", matchValue: "topology.example.test" },
  });
  assert(
    nodeSet.response.status === 200,
    `Node set answered ${nodeSet.response.status}: ${nodeSet.text.slice(0, 300)}`,
  );
  assert(
    nodeSet.response.headers.get("access-control-expose-headers") === "x-rakazo-build,x-voice-id",
    `direct Node set expose header is ${nodeSet.response.headers.get("access-control-expose-headers")}`,
  );
  const nodeRule = assertRuleBody({ text: nodeSet.text, label: "Node set", assert });
  const rustSeesNode = await listThroughRust(spaceId, "account");
  assert(
    rustSeesNode.some((rule) => rule.id === nodeRule.id),
    "Rust did not list the rule Node saved",
  );

  // 3. A case-insensitive save replaces the match; the exact re-save keeps its `createdAt`.
  const replaced = await send(edge, SET_PATH, {
    headers: headers(),
    body: { effect: "require_approval", matchKind: "tool", matchValue: "topology git" },
  });
  assert(
    replaced.response.status === 200,
    `Rust replacement answered ${replaced.response.status}: ${replaced.text.slice(0, 300)}`,
  );
  const replacedRule = assertRuleBody({ text: replaced.text, label: "Rust replacement", assert });
  rememberCookies(replaced.response);
  assert(replacedRule.effect === "require_approval", "the replacement kept the old effect");
  assert(replacedRule.matchValue === "topology git", "the replacement kept the old spelling");
  const afterReplace = await listThroughNode(spaceId, "account");
  assert(
    afterReplace.filter((rule) => rule.matchValue.toLowerCase() === "topology git").length === 1,
    "the account copy has more than one rule for the match",
  );
  const resaved = await send(edge, SET_PATH, {
    headers: headers(),
    body: { effect: "require_approval", matchKind: "tool", matchValue: "topology git" },
  });
  assert(
    resaved.response.status === 200,
    `Rust re-save answered ${resaved.response.status}: ${resaved.text.slice(0, 300)}`,
  );
  const resavedRule = assertRuleBody({ text: resaved.text, label: "Rust re-save", assert });
  assert(resavedRule.id === replacedRule.id, "the exact re-save created a new rule");
  assert(resavedRule.createdAt === replacedRule.createdAt, "the exact re-save changed createdAt");
  rememberCookies(resaved.response);

  // 4. The second Space gets the confirmations override: an omitted scope now means its copy.
  await enableSpaceApprovalCopy({ databaseUrl, userId, spaceId: spaceB.id });
  const spaceImplicitBefore = await listThroughRust(spaceB.id, undefined);
  assert(spaceImplicitBefore.length === 0, "the Space copy was not empty before the save");
  const rustSpaceSet = await send(edge, SET_PATH, {
    headers: headers(spaceB.id),
    body: { effect: "deny", matchKind: "tool", matchValue: "Topology Space Bash" },
  });
  assert(
    rustSpaceSet.response.status === 200,
    `Rust Space set answered ${rustSpaceSet.response.status}: ${rustSpaceSet.text.slice(0, 300)}`,
  );
  const rustSpaceRule = assertRuleBody({
    text: rustSpaceSet.text,
    label: "Rust Space set",
    assert,
  });
  rememberCookies(rustSpaceSet.response);
  const nodeSeesRustSpace = await listThroughNode(spaceB.id, "space");
  assert(
    nodeSeesRustSpace.some((rule) => rule.id === rustSpaceRule.id),
    "Node did not list the Space rule Rust saved",
  );
  const accountUnaffected = await listThroughNode(spaceId, "account");
  assert(
    !accountUnaffected.some((rule) => rule.id === rustSpaceRule.id),
    "the Space rule landed in the account copy",
  );

  // Node writes the Space copy with the same implicit scope; Rust reads it, then a different
  // effect replaces it there without touching the account copy.
  const nodeSpaceSet = await send(api, SET_PATH, {
    headers: headers(spaceB.id),
    body: { effect: "always_allow", matchKind: "connector", matchValue: "topology-space" },
  });
  assert(
    nodeSpaceSet.response.status === 200,
    `Node Space set answered ${nodeSpaceSet.response.status}: ${nodeSpaceSet.text.slice(0, 300)}`,
  );
  const nodeSpaceRule = assertRuleBody({
    text: nodeSpaceSet.text,
    label: "Node Space set",
    assert,
  });
  const rustSeesNodeSpace = await listThroughRust(spaceB.id, undefined);
  assert(
    rustSeesNodeSpace.some((rule) => rule.id === nodeSpaceRule.id),
    "Rust did not list the Space rule Node saved",
  );
  const replaceSpace = await send(edge, SET_PATH, {
    headers: headers(spaceB.id),
    body: { effect: "require_approval", matchKind: "connector", matchValue: "TOPOLOGY-SPACE" },
  });
  assert(
    replaceSpace.response.status === 200,
    `Rust Space replacement answered ${replaceSpace.response.status}: ${replaceSpace.text.slice(0, 300)}`,
  );
  const replacementRule = assertRuleBody({
    text: replaceSpace.text,
    label: "Rust Space replacement",
    assert,
  });
  rememberCookies(replaceSpace.response);
  const nodeSeesReplacement = await listThroughNode(spaceB.id, undefined);
  assert(
    nodeSeesReplacement.filter((rule) => rule.matchValue.toLowerCase() === "topology-space")
      .length === 1,
    "the Space copy has more than one rule for the match",
  );
  assert(
    (await listThroughNode(spaceId, "account")).some((rule) => rule.id === nodeRule.id),
    "the Space replacement removed an account rule",
  );

  // 5. Rust removes a Space rule; Node reads the removal. The account copy keeps its rows.
  const beforeRemove = await state();
  const rustRemove = await send(edge, REMOVE_PATH, {
    headers: headers(spaceB.id),
    body: { id: rustSpaceRule.id },
  });
  assert(
    rustRemove.response.status === 200,
    `Rust remove answered ${rustRemove.response.status}: ${rustRemove.text.slice(0, 300)}`,
  );
  assert(rustRemove.text === '{"json":{"ok":true}}', `Rust remove body is ${rustRemove.text}`);
  const rustRemoveExpose = rustRemove.response.headers.get("access-control-expose-headers");
  assert(
    rustRemoveExpose === "x-rakazo-build",
    `edge remove expose header is ${rustRemoveExpose}, not Rust's x-rakazo-build`,
  );
  rememberCookies(rustRemove.response);
  const afterRemove = await state();
  assert(
    !afterRemove.space.some((row) => row.id === rustSpaceRule.id),
    "Rust remove left the Space rule",
  );
  assert(
    afterRemove.account.length === beforeRemove.account.length,
    "Rust remove changed the account copy",
  );
  const nodeSeesRemoval = await listThroughNode(spaceB.id, undefined);
  assert(
    !nodeSeesRemoval.some((rule) => rule.id === rustSpaceRule.id),
    "Node still lists the rule Rust removed",
  );

  // 6. Node removes its Space rule and Rust reads it. A missing id still answers ok.
  const nodeRemove = await send(api, REMOVE_PATH, {
    headers: headers(spaceB.id),
    body: { id: replacementRule.id },
  });
  assert(
    nodeRemove.response.status === 200,
    `Node remove answered ${nodeRemove.response.status}: ${nodeRemove.text.slice(0, 300)}`,
  );
  const nodeRemoveExpose = nodeRemove.response.headers.get("access-control-expose-headers");
  assert(
    nodeRemoveExpose === "x-rakazo-build,x-voice-id",
    `direct Node remove expose header is ${nodeRemoveExpose}`,
  );
  const missingRemove = await send(edge, REMOVE_PATH, {
    headers: headers(spaceB.id),
    body: { id: "topology-missing-rule" },
  });
  assert(
    missingRemove.response.status === 200 && missingRemove.text === '{"json":{"ok":true}}',
    `Rust missing remove answered ${missingRemove.response.status}: ${missingRemove.text}`,
  );
  rememberCookies(missingRemove.response);
  const rustSeesNodeRemove = await listThroughRust(spaceB.id, undefined);
  assert(
    !rustSeesNodeRemove.some((rule) => rule.id === replacementRule.id),
    "Rust still lists the rule Node removed",
  );

  // 7. A validation refusal matches Node's bytes and changes no row.
  const validationBefore = await state();
  const validationInput = { effect: "deny", matchKind: "category", matchValue: "x" };
  const nodeValidation = await send(api, SET_PATH, {
    headers: headers(),
    body: validationInput,
  });
  const rustValidation = await send(edge, SET_PATH, {
    headers: headers(),
    body: validationInput,
  });
  assert(
    nodeValidation.response.status === 400,
    `direct Node validation answered ${nodeValidation.response.status}`,
  );
  assert(
    rustValidation.response.status === 400,
    `edge validation answered ${rustValidation.response.status}: ${rustValidation.text.slice(0, 300)}`,
  );
  assert(
    rustValidation.text === nodeValidation.text,
    `edge validation ${rustValidation.text} differs from Node ${nodeValidation.text}`,
  );
  assert(
    stableRows(await state()) === stableRows(validationBefore),
    "the validation refusal changed a row",
  );

  // 8. No session and an untrusted Origin answer Node's exact envelopes through the edge.
  const anonymousHeaders = { "content-type": "application/json", origin };
  const anonymousInput = { effect: "deny", matchKind: "tool", matchValue: "Anonymous" };
  const directAnonymous = await send(api, SET_PATH, {
    headers: anonymousHeaders,
    body: anonymousInput,
  });
  const edgeAnonymous = await send(edge, SET_PATH, {
    headers: anonymousHeaders,
    body: anonymousInput,
  });
  assert(
    directAnonymous.response.status === 401,
    `direct Node anonymous answered ${directAnonymous.response.status}`,
  );
  assert(
    edgeAnonymous.response.status === 401,
    `edge anonymous answered ${edgeAnonymous.response.status}: ${edgeAnonymous.text}`,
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
  const directRefused = await send(api, SET_PATH, {
    headers: refusedHeaders,
    body: anonymousInput,
  });
  const edgeRefused = await send(edge, SET_PATH, { headers: refusedHeaders, body: anonymousInput });
  assert(
    directRefused.response.status === 403,
    `direct Node refusal answered ${directRefused.response.status}`,
  );
  assert(
    edgeRefused.response.status === 403,
    `edge refusal answered ${edgeRefused.response.status}`,
  );
  assert(
    edgeRefused.text === directRefused.text,
    `edge 403 ${edgeRefused.text} differs from Node ${directRefused.text}`,
  );
  assert(
    edgeRefused.response.headers.get("access-control-expose-headers") === "x-rakazo-build",
    "edge 403 did not reach Rust",
  );

  // 9. The settings lock: a delete of the membership row is held open while both requests resolve
  // their session, so each waits on the row and then finds no member. Both answer Node's 500.
  const lockResult = await proveMissingMembership({
    api,
    edge,
    assert,
    rememberCookies,
    userId,
    spaceId: spaceC.id,
    databaseUrl,
    headers,
  });

  // 10. Every other method and path form stays on Node and keeps its expose marker.
  const fallbacks = [];
  for (const path of [LIST_PATH, SET_PATH, REMOVE_PATH]) {
    fallbacks.push(
      ["GET", path, undefined],
      ["OPTIONS", path, undefined],
      ["PUT", path, undefined],
      ["POST", `${path}/`, anonymousInput],
      ["POST", `${path}?x=1`, anonymousInput],
      ["POST", path.replace("/rpc/", "/RPC/"), anonymousInput],
      ["POST", path.replace("approvalRules", "approvalRule%73"), anonymousInput],
    );
  }
  for (const [method, path, body] of fallbacks) {
    const init = {
      method,
      headers: {
        origin,
        cookie: cookieHeader(),
        "x-rakazo-space-id": spaceId,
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

  // 11. Rust set and remove, plus a Node control, write Node's exact `security_events` and
  // `audit_events` rows with the synthetic caller address and user agent.
  const audit = await proveApprovalAudit({
    api,
    edge,
    assert,
    rememberCookies,
    userId,
    spaceId: spaceB.id,
    databaseUrl,
    headers,
  });

  // Ownership is proven by the expose header Rust and Node differ on, not by the report itself.
  const listWentToRust =
    rustListExpose === "x-rakazo-build" && nodeListExpose === "x-rakazo-build,x-voice-id";
  const removeWentToRust =
    rustRemoveExpose === "x-rakazo-build" && nodeRemoveExpose === "x-rakazo-build,x-voice-id";
  const routedToRust = listWentToRust && removeWentToRust;

  return {
    accountRules: accountStart.length,
    rustSet: 200,
    nodeReadsRustSet: true,
    nodeSet: 200,
    rustReadsNodeSet: true,
    replacement: "require_approval",
    replacementSpelling: "topology git",
    oneRulePerMatch: true,
    exactResaveKeepsCreatedAt: true,
    spaceCopy: true,
    explicitAndImplicitScope: true,
    rustRemove: 200,
    nodeReadsRustRemove: true,
    nodeRemove: 200,
    rustReadsNodeRemove: true,
    missingRemoveOk: true,
    validation: 400,
    validationBodyByteEqual: true,
    missingMembership: lockResult.status,
    missingMembershipBodyByteEqual: lockResult.equal,
    anonymous: 401,
    untrustedOrigin: 403,
    fallbacksStayedOnNode: fallbacks.map(([method, path]) => `${method} ${path}`),
    listExposeHeader: rustListExpose,
    removeExposeHeader: rustRemoveExpose,
    directNodeListExposeHeader: nodeListExpose,
    directNodeRemoveExposeHeader: nodeRemoveExpose,
    routedToRust,
    routedToRustBy:
      "list and remove through the edge expose x-rakazo-build; direct Node exposes x-rakazo-build,x-voice-id",
    audit,
  };
}

/**
 * Proves the audit rows a Rust approval-rule write records are Node's own. Each request carries a
 * synthetic `X-Forwarded-For` address and `User-Agent` unique to this run, so the rows are selected
 * exactly and a repeated proof never mixes with a prior one. The Node control runs the same
 * procedure directly, and every stored column is compared: the event type and actor, the metadata,
 * the caller fields, and the audit actor label, Space name, organization, outcome, and null target.
 */
/** The IPv4 address this one-off container uses for the direct Node control request. */
function containerIp() {
  for (const entries of Object.values(networkInterfaces())) {
    for (const entry of entries ?? []) {
      if (!entry.internal && (entry.family === "IPv4" || entry.family === 4)) return entry.address;
    }
  }
  return undefined;
}

async function proveApprovalAudit({
  api,
  edge,
  assert,
  rememberCookies,
  userId,
  spaceId,
  databaseUrl,
  headers,
}) {
  const stamp = `${process.pid}-${Date.now().toString(36)}`;
  const write = async (base, path, input, label, sentIp, storedIp) => {
    const reply = await send(base, path, {
      headers: {
        ...headers(spaceId),
        "x-forwarded-for": sentIp,
        "user-agent": `rakazo-topology-approval-audit/${label}/${stamp}`,
      },
      body: input,
    });
    rememberCookies(reply.response);
    assert(
      reply.response.status === 200,
      `${label} answered ${reply.response.status}: ${reply.text.slice(0, 300)}`,
    );
    return { reply, ip: storedIp, userAgent: `rakazo-topology-approval-audit/${label}/${stamp}` };
  };
  const stable = (value) => {
    if (Array.isArray(value)) return value.map(stable);
    if (value && typeof value === "object")
      return Object.fromEntries(
        Object.keys(value)
          .sort()
          .map((key) => [key, stable(value[key])]),
      );
    return value;
  };
  const same = (left, right) => JSON.stringify(stable(left)) === JSON.stringify(stable(right));

  const rustSet = await write(
    edge,
    SET_PATH,
    { effect: "always_allow", matchKind: "tool", matchValue: `Topology Audit ${stamp}` },
    "set-rust",
    "198.51.100.11",
    "198.51.100.11",
  );
  const rustRule = assertRuleBody({ text: rustSet.reply.text, label: "Rust audit set", assert });
  const nodeIp = containerIp();
  assert(nodeIp, "the proof container has no IPv4 address for the Node control");
  const nodeSet = await write(
    api,
    SET_PATH,
    { effect: "deny", matchKind: "connector", matchValue: `Topology Audit Node ${stamp}` },
    "set-node",
    nodeIp,
    nodeIp,
  );
  const nodeRule = assertRuleBody({ text: nodeSet.reply.text, label: "Node audit set", assert });
  const rustRemove = await write(
    edge,
    REMOVE_PATH,
    { id: rustRule.id },
    "remove-rust",
    "198.51.100.13",
    "198.51.100.13",
  );
  const nodeRemove = await write(
    api,
    REMOVE_PATH,
    { id: nodeRule.id },
    "remove-node",
    nodeIp,
    nodeIp,
  );

  const rowsFor = (entry) =>
    readApprovalAuditRows({
      databaseUrl,
      userId,
      spaceId,
      ip: entry.ip,
      userAgent: entry.userAgent,
    });

  function expectRows(label, rows, entry, metadata) {
    assert(rows.events.length === 1, `${label}: ${rows.events.length} security_events rows`);
    assert(rows.audit.length === 1, `${label}: ${rows.audit.length} audit_events rows`);
    const event = rows.events[0];
    assert(event.type === "approval.policy.changed", `${label}: event type is ${event.type}`);
    assert(event.userId === userId, `${label}: event userId differs`);
    assert(event.spaceId === spaceId, `${label}: event spaceId differs`);
    assert(event.ip === entry.ip, `${label}: event ip is ${event.ip}`);
    assert(event.userAgent === entry.userAgent, `${label}: event userAgent differs`);
    assert(
      same(event.metadata, metadata),
      `${label}: event metadata is ${JSON.stringify(event.metadata)}`,
    );

    const audit = rows.audit[0];
    assert(audit.action === "approval.policy.changed", `${label}: action is ${audit.action}`);
    assert(audit.actorType === "user", `${label}: actorType is ${audit.actorType}`);
    assert(audit.actorId === userId, `${label}: actorId differs`);
    assert(audit.actorLabel === rows.email, `${label}: actorLabel is not the email`);
    assert(audit.spaceId === spaceId, `${label}: audit spaceId differs`);
    assert(audit.spaceName === rows.spaceName, `${label}: spaceName is not the Space name`);
    assert(audit.organizationId === rows.organizationId, `${label}: organization differs`);
    assert(audit.targetType === null, `${label}: targetType is ${audit.targetType}`);
    assert(audit.targetId === null, `${label}: targetId is ${audit.targetId}`);
    assert(audit.targetLabel === null, `${label}: targetLabel is ${audit.targetLabel}`);
    assert(audit.outcome === "success", `${label}: outcome is ${audit.outcome}`);
    assert(audit.runId === null, `${label}: runId is ${audit.runId}`);
    assert(audit.threadId === null, `${label}: threadId is ${audit.threadId}`);
    assert(audit.ip === entry.ip, `${label}: audit ip is ${audit.ip}`);
    assert(audit.userAgent === entry.userAgent, `${label}: audit userAgent differs`);
    assert(same(audit.metadata, metadata), `${label}: audit metadata differs`);
  }

  expectRows("Rust set", await rowsFor(rustSet), rustSet, {
    procedure: "approvalRules.set",
    effect: "always_allow",
    matchKind: "tool",
  });
  expectRows("Node set control", await rowsFor(nodeSet), nodeSet, {
    procedure: "approvalRules.set",
    effect: "deny",
    matchKind: "connector",
  });
  expectRows("Rust remove", await rowsFor(rustRemove), rustRemove, {
    procedure: "approvalRules.remove",
    id: rustRule.id,
  });
  expectRows("Node remove control", await rowsFor(nodeRemove), nodeRemove, {
    procedure: "approvalRules.remove",
    id: nodeRule.id,
  });

  return {
    rustSet: rustSet.reply.response.status,
    rustRemove: rustRemove.reply.response.status,
    nodeSet: nodeSet.reply.response.status,
    nodeRemove: nodeRemove.reply.response.status,
    rustSetSecurityEvents: 1,
    rustSetAuditEvents: 1,
    rustRemoveSecurityEvents: 1,
    rustRemoveAuditEvents: 1,
    nodeSetSecurityEvents: 1,
    nodeSetAuditEvents: 1,
    nodeRemoveSecurityEvents: 1,
    nodeRemoveAuditEvents: 1,
    eventAndAuditMetadataMatch: true,
    actorLabelIsEmail: true,
    spaceNameAndOrganizationMatch: true,
    outcomeSuccessWithNullTarget: true,
    ipAndUserAgentExact: true,
    nodeControlMatches: true,
  };
}

/**
 * Holds a delete of the membership row open while one implementation receives a request for that
 * Space. The sidecar reads the committed row, so the request resolves its session; the settings
 * lock then waits on the delete and finds no member once it commits. The two implementations run
 * one at a time, so each wait ends well inside Node's five-second interactive-transaction ceiling,
 * and both must answer Node's exact 500 envelope.
 */
async function proveMissingMembership({
  api,
  edge,
  assert,
  rememberCookies,
  userId,
  spaceId,
  databaseUrl,
  headers,
}) {
  const require = createRequire(new URL("../../packages/db/package.json", import.meta.url));
  const { Client } = require("pg");
  const admin = new Client({ connectionString: databaseUrl });
  const observer = new Client({ connectionString: databaseUrl });
  await admin.connect();
  await observer.connect();
  let restore = null;
  let inTransaction = false;
  let pending = [];
  try {
    const { rows } = await admin.query(
      `SELECT "id", "spaceId", "organizationId", "userId", "role", "createdAt"
       FROM "space_members" WHERE "spaceId" = $1 AND "userId" = $2`,
      [spaceId, userId],
    );
    assert(rows.length === 1, `the lock Space has ${rows.length} memberships`);
    restore = rows[0];
    const body = { effect: "deny", matchKind: "tool", matchValue: "Locked Out" };

    async function measure(implementation) {
      const holderPid = (await admin.query("SELECT pg_backend_pid() AS pid")).rows[0].pid;
      await admin.query("BEGIN");
      inTransaction = true;
      await admin.query(`DELETE FROM "space_members" WHERE "spaceId" = $1 AND "userId" = $2`, [
        spaceId,
        userId,
      ]);
      const base = implementation === "node" ? api : edge;
      const request = send(base, SET_PATH, { headers: headers(spaceId), body });
      pending.push(request);

      const deadline = Date.now() + 5_000;
      let seen = [];
      while (Date.now() < deadline) {
        const { rows: waiting } = await observer.query(
          `SELECT pid, pg_blocking_pids(pid) AS blockers
           FROM pg_stat_activity
           WHERE datname = current_database() AND pid <> pg_backend_pid()
             AND wait_event_type = 'Lock' AND query LIKE $1`,
          ['%"space_members"%'],
        );
        seen = waiting;
        if (waiting.some((row) => row.blockers.includes(holderPid))) break;
        await new Promise((resolve) => setTimeout(resolve, 25));
      }
      assert(
        seen.some((row) => row.blockers.includes(holderPid)),
        `${implementation} settings lock did not wait on the membership delete: ${JSON.stringify(seen)}`,
      );

      await admin.query("COMMIT");
      inTransaction = false;
      const result = await request;
      pending = pending.filter((value) => value !== request);
      await admin.query(
        `INSERT INTO "space_members" ("id", "spaceId", "organizationId", "userId", "role", "createdAt")
         VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT ("spaceId", "userId") DO NOTHING`,
        [
          restore.id,
          restore.spaceId,
          restore.organizationId,
          restore.userId,
          restore.role,
          restore.createdAt,
        ],
      );
      return result;
    }

    const nodeResult = await measure("node");
    const rustResult = await measure("rust");
    assert(
      nodeResult.response.status === 500,
      `direct Node missing membership answered ${nodeResult.response.status}: ${nodeResult.text.slice(0, 300)}`,
    );
    assert(
      rustResult.response.status === 500,
      `edge missing membership answered ${rustResult.response.status}: ${rustResult.text.slice(0, 300)}`,
    );
    assert(
      rustResult.text === nodeResult.text,
      `edge missing membership ${rustResult.text} differs from Node ${nodeResult.text}`,
    );
    assert(
      rustResult.text.includes('"code":"INTERNAL_SERVER_ERROR"'),
      `edge missing membership is not Node's 500 envelope: ${rustResult.text}`,
    );
    rememberCookies(rustResult.response);
    return { status: 500, equal: true };
  } finally {
    if (inTransaction) await admin.query("ROLLBACK").catch(() => undefined);
    await Promise.allSettled(pending);
    if (restore) {
      await admin
        .query(
          `INSERT INTO "space_members" ("id", "spaceId", "organizationId", "userId", "role", "createdAt")
           VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT ("spaceId", "userId") DO NOTHING`,
          [
            restore.id,
            restore.spaceId,
            restore.organizationId,
            restore.userId,
            restore.role,
            restore.createdAt,
          ],
        )
        .catch(() => undefined);
    }
    await admin.end().catch(() => undefined);
    await observer.end().catch(() => undefined);
  }
}

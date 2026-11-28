// Authenticated source-presets proof for the edge topology, kept beside the topology proof so both
// files stay within the repository's source line limit. It runs after signup, with the session
// cookie in the jar. Every body and refusal is compared with the same request sent directly to
// Node; the edge's extra `access-control-expose-headers` value is the positive Rust marker because
// Node's global CORS middleware also exposes `x-voice-id`.

const PRESETS_PATH = "/rpc/capabilities/sourcePresets";

export const cookieNames = (list) => list.map((value) => value.split("=")[0]);

export const setCookiesOf = (response) =>
  typeof response.headers.getSetCookie === "function" ? response.headers.getSetCookie() : [];

/**
 * Proves the exact POST target through the edge, its 401/403 refusals, and that every other form
 * stays on Node. `expectRust` false proves the same flow after the one-config rollback, when the
 * edge sends every target to Node.
 * Returns the report step.
 */
export async function proveSourcePresets({
  api,
  edge,
  origin,
  cookieHeader,
  cookies,
  assert,
  rememberCookies,
  expectRust = true,
}) {
  const presetsHeaders = {
    "content-type": "application/json",
    origin,
    cookie: cookieHeader(),
  };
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
  const directPresets = await fetch(`${api}${PRESETS_PATH}`, {
    method: "POST",
    headers: presetsHeaders,
    body: "{}",
  });
  const directPresetsBody = await directPresets.text();
  const directPresetsCookies = setCookiesOf(directPresets);
  assert(directPresets.status === 200, `direct Node presets answered ${directPresets.status}`);
  assert(
    directPresets.headers.get("content-type") === "application/json",
    `direct Node presets content-type is ${directPresets.headers.get("content-type")}`,
  );
  assert(
    directPresets.headers.get("cache-control") === "no-store",
    `direct Node presets cache-control is ${directPresets.headers.get("cache-control")}`,
  );
  assert(
    directPresets.headers.get("access-control-allow-origin") === origin,
    `direct Node presets CORS is ${directPresets.headers.get("access-control-allow-origin")}`,
  );
  assert(
    directPresets.headers.get("access-control-allow-credentials") === "true",
    "direct Node presets is missing its CORS credentials header",
  );
  const directPresetsBuild = directPresets.headers.get("x-rakazo-build");
  assert(directPresetsBuild, "direct Node presets carries no x-rakazo-build");
  assert(
    directPresets.headers.get("access-control-expose-headers") === "x-rakazo-build,x-voice-id",
    `direct Node presets expose header is ${directPresets.headers.get("access-control-expose-headers")}`,
  );

  const edgePresets = await fetch(`${edge}${PRESETS_PATH}`, {
    method: "POST",
    headers: presetsHeaders,
    body: "{}",
  });
  const edgePresetsBody = await edgePresets.text();
  const edgePresetsCookies = setCookiesOf(edgePresets);
  assert(
    edgePresets.status === 200,
    `edge presets answered ${edgePresets.status}: ${edgePresetsBody.slice(0, 500)}`,
  );
  assert(
    edgePresetsBody === directPresetsBody,
    `edge presets body ${edgePresetsBody} differs from Node ${directPresetsBody}`,
  );
  const presetsJson = JSON.parse(edgePresetsBody);
  assert(
    Array.isArray(presetsJson.json) && presetsJson.json.length === 4,
    `edge presets is not the four-entry fixture: ${edgePresetsBody.slice(0, 500)}`,
  );
  assert(
    presetsJson.json.map((preset) => preset.id).join(",") === "github,linear,notion,executor",
    `edge presets order is ${presetsJson.json.map((preset) => preset.id).join(",")}`,
  );
  assert(!edgePresetsBody.includes('"ok":true'), "edge presets returned the health marker");
  assert(
    edgePresets.headers.get("content-type") === "application/json",
    `edge presets content-type is ${edgePresets.headers.get("content-type")}`,
  );
  assert(
    edgePresets.headers.get("cache-control") === "no-store",
    `edge presets cache-control is ${edgePresets.headers.get("cache-control")}`,
  );
  assert(
    edgePresets.headers.get("access-control-allow-origin") === origin,
    `edge presets CORS is ${edgePresets.headers.get("access-control-allow-origin")}`,
  );
  assert(
    edgePresets.headers.get("access-control-allow-credentials") === "true",
    "edge presets is missing its CORS credentials header",
  );
  assert(
    edgePresets.headers.get("x-rakazo-build") === directPresetsBuild,
    `edge presets build ${edgePresets.headers.get("x-rakazo-build")} differs from Node ${directPresetsBuild}`,
  );
  expectEdgeOwnership(
    "edge presets",
    directPresets.headers.get("access-control-expose-headers"),
    edgePresets.headers.get("access-control-expose-headers"),
  );
  // Rust forwards Node's renewed cookies only for names the client sent, exactly as Node does.
  assert(
    cookieNames(edgePresetsCookies).join(",") === cookieNames(directPresetsCookies).join(","),
    `edge presets renewed ${cookieNames(edgePresetsCookies).join(",")}, Node renewed ${cookieNames(directPresetsCookies).join(",")}`,
  );
  for (const raw of edgePresetsCookies) {
    assert(
      outgoingCookieNames.has(raw.split("=")[0]),
      `edge presets renewed an unrequested cookie ${raw.split("=")[0]}`,
    );
  }
  rememberCookies(edgePresets);

  // No session: Node's exact 401 envelope, through the edge.
  const anonymousHeaders = { "content-type": "application/json", origin };
  const directAnonymous = await fetch(`${api}${PRESETS_PATH}`, {
    method: "POST",
    headers: anonymousHeaders,
    body: "{}",
  });
  const directAnonymousBody = await directAnonymous.text();
  const anonymous = await fetch(`${edge}${PRESETS_PATH}`, {
    method: "POST",
    headers: anonymousHeaders,
    body: "{}",
  });
  const anonymousBody = await anonymous.text();
  assert(directAnonymous.status === 401, `direct Node presets answered ${directAnonymous.status}`);
  assert(anonymous.status === 401, `edge presets answered ${anonymous.status}: ${anonymousBody}`);
  assert(
    anonymousBody === directAnonymousBody,
    `edge 401 ${anonymousBody} differs from Node ${directAnonymousBody}`,
  );
  assert(anonymousBody.includes('"code":"UNAUTHORIZED"'), `edge 401 is ${anonymousBody}`);
  assert(
    anonymous.headers.get("cache-control") === "no-store",
    `edge 401 cache-control is ${anonymous.headers.get("cache-control")}`,
  );
  assert(
    anonymous.headers.get("access-control-allow-origin") === origin,
    `edge 401 CORS is ${anonymous.headers.get("access-control-allow-origin")}`,
  );
  expectEdgeOwnership(
    "edge 401",
    directAnonymous.headers.get("access-control-expose-headers"),
    anonymous.headers.get("access-control-expose-headers"),
  );

  // An untrusted Origin: Node's exact 403 envelope, through the edge.
  const untrustedOrigin = "https://untrusted.example.test";
  const refusedHeaders = {
    "content-type": "application/json",
    origin: untrustedOrigin,
    cookie: cookieHeader(),
  };
  const directRefused = await fetch(`${api}${PRESETS_PATH}`, {
    method: "POST",
    headers: refusedHeaders,
    body: "{}",
  });
  const directRefusedBody = await directRefused.text();
  const refused = await fetch(`${edge}${PRESETS_PATH}`, {
    method: "POST",
    headers: refusedHeaders,
    body: "{}",
  });
  const refusedBody = await refused.text();
  assert(directRefused.status === 403, `direct Node presets answered ${directRefused.status}`);
  assert(refused.status === 403, `edge presets answered ${refused.status}: ${refusedBody}`);
  assert(
    refusedBody === directRefusedBody,
    `edge 403 ${refusedBody} differs from Node ${directRefusedBody}`,
  );
  assert(
    refusedBody === '{"error":"Request origin is not allowed."}',
    `edge 403 is ${refusedBody}`,
  );
  assert(
    refused.headers.get("access-control-allow-origin") === null,
    "edge 403 echoes an untrusted Origin",
  );
  expectEdgeOwnership(
    "edge 403",
    directRefused.headers.get("access-control-expose-headers"),
    refused.headers.get("access-control-expose-headers"),
  );

  // Every other method, a trailing slash, a query string, a mixed-case path, or an encoded path
  // stays on Node and keeps Node's CORS headers; the Rust route never answers those forms.
  const fallbacks = [
    ["GET", PRESETS_PATH, undefined],
    ["OPTIONS", PRESETS_PATH, undefined],
    ["PUT", PRESETS_PATH, undefined],
    ["POST", `${PRESETS_PATH}/`, "{}"],
    ["POST", `${PRESETS_PATH}?x=1`, "{}"],
    ["POST", "/RPC/capabilities/sourcePresets", "{}"],
    ["POST", "/rpc/capabilities/source%50resets", "{}"],
  ];
  for (const [method, path, body] of fallbacks) {
    const headers = { origin, cookie: cookieHeader() };
    if (body !== undefined) headers["content-type"] = "application/json";
    const init = { method, headers, ...(body === undefined ? {} : { body }) };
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
      `edge ${method} ${path} body ${throughEdgeBody} differs from Node ${directBody}`,
    );
    // Node's global CORS middleware also exposes x-voice-id; the Rust presets route never does.
    // Requiring Node's value makes a misrouted trailing-slash or query fallback fail even though
    // Rust would answer both with the same body and allow-origin.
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
    entries: presetsJson.json.map((preset) => preset.id),
    contentType: "application/json",
    cacheControl: "no-store",
    cors: true,
    buildHeader: true,
    renewalCookiesMatch:
      cookieNames(edgePresetsCookies).join(",") === cookieNames(directPresetsCookies).join(","),
    anonymous: 401,
    untrustedOrigin: 403,
    fallbacksStayedOnNode: fallbacks.map(([method, path]) => `${method} ${path}`),
    sidecarOutage: "unit tests cover 503 + Retry-After; this proof never stops Node",
    routedToRust: expectRust,
    ownership: expectRust ? "rust" : "node",
    routedBy: expectRust
      ? "the presets body plus access-control-expose-headers x-rakazo-build (Node also exposes x-voice-id)"
      : "the presets body plus Node's access-control-expose-headers x-rakazo-build,x-voice-id",
  };
}

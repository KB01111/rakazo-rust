import { Hono } from "hono";
import { describe, expect, it, vi } from "vitest";
import {
  mountSecurityEvents,
  SECURITY_EVENTS_PATH,
  SECURITY_EVENTS_TOKEN_HEADER,
  securityEventRoutes,
} from "./security-events-route.js";

const TOKEN = "synthetic-security-events-token-0123456789";

const EVENT = {
  type: "approval.policy.changed",
  userId: "user-1",
  spaceId: "space-1",
  ip: "203.0.113.7",
  userAgent: "topology-audit/1.0",
  metadata: { procedure: "approvalRules.set", effect: "deny", matchKind: "tool" },
};

function routes(record = vi.fn(async () => undefined)) {
  const app = new Hono();
  app.route("/", securityEventRoutes({ token: TOKEN, record }));
  return { app, record };
}

function call(app: Hono, body: unknown, headers: Record<string, string> = {}, method = "POST") {
  return app.request(`http://api.test${SECURITY_EVENTS_PATH}`, {
    method,
    headers: {
      "content-type": "application/json",
      [SECURITY_EVENTS_TOKEN_HEADER]: TOKEN,
      ...headers,
    },
    ...(method === "POST" ? { body: typeof body === "string" ? body : JSON.stringify(body) } : {}),
  });
}

describe("security event route", () => {
  it("records the exact event through the existing recorder", async () => {
    const { app, record } = routes();
    const response = await call(app, EVENT);
    expect(response.status).toBe(200);
    expect(await response.json()).toEqual({ ok: true });
    expect(record).toHaveBeenCalledWith(EVENT);
    expect(response.headers.get("cache-control")).toBe("no-store");
  });

  it("accepts absent or null caller fields", async () => {
    const { app, record } = routes();
    const response = await call(app, { type: "auth.sign_in", ip: null, metadata: {} });
    expect(response.status).toBe(200);
    expect(record).toHaveBeenCalledWith({
      type: "auth.sign_in",
      userId: undefined,
      spaceId: undefined,
      ip: null,
      userAgent: undefined,
      metadata: {},
    });
  });

  it("answers every guard failure with the same empty 404", async () => {
    const { app, record } = routes();
    const cases: [string, string, Record<string, string>][] = [
      ["GET", "GET", {}],
      ["wrong token", "POST", { [SECURITY_EVENTS_TOKEN_HEADER]: "wrong-token" }],
      ["missing token", "POST", { [SECURITY_EVENTS_TOKEN_HEADER]: "" }],
      ["forwarded", "POST", { "x-forwarded-for": "203.0.113.9" }],
      ["forwarded host", "POST", { "x-forwarded-host": "public.example.test" }],
      ["browser", "POST", { "sec-fetch-mode": "cors" }],
    ];
    for (const [label, method, headers] of cases) {
      const response = await app.request(`http://api.test${SECURITY_EVENTS_PATH}`, {
        method,
        headers: {
          "content-type": "application/json",
          [SECURITY_EVENTS_TOKEN_HEADER]: TOKEN,
          ...headers,
        },
        ...(method === "GET" ? {} : { body: JSON.stringify(EVENT) }),
      });
      expect(response.status, label).toBe(404);
      expect(await response.text(), label).toBe("");
    }
    expect(record).not.toHaveBeenCalled();
  });

  it("rejects a body that is not a known security event", async () => {
    const { app, record } = routes();
    for (const body of [
      {},
      { type: "not.a.real.event" },
      { type: "auth.sign_in", userId: 5 },
      { type: "auth.sign_in", spaceId: [] },
      { type: "auth.sign_in", ip: {} },
      { type: "auth.sign_in", userAgent: false },
      { type: "auth.sign_in", metadata: [] },
      { type: "auth.sign_in", metadata: { count: [1] } },
      { type: "auth.sign_in", metadata: { nested: { key: "value" } } },
      [],
      "not json",
    ]) {
      const response = await call(app, body);
      expect(response.status, JSON.stringify(body)).toBe(400);
      expect(await response.json()).toEqual({ refusal: "invalid" });
    }
    expect(record).not.toHaveBeenCalled();
  });

  it("refuses an oversized body before parsing, and only after the guard", async () => {
    const { app, record } = routes();
    const declared = await app.request(`http://api.test${SECURITY_EVENTS_PATH}`, {
      method: "POST",
      headers: {
        "content-type": "application/json",
        "content-length": String(64 * 1024 + 1),
        [SECURITY_EVENTS_TOKEN_HEADER]: TOKEN,
      },
      body: "not json",
    });
    expect(declared.status).toBe(413);
    expect(await declared.json()).toEqual({ error: "Request body is too large." });
    expect(record).not.toHaveBeenCalled();

    const streamed = new Request(`http://api.test${SECURITY_EVENTS_PATH}`, {
      method: "POST",
      headers: {
        "content-type": "application/json",
        [SECURITY_EVENTS_TOKEN_HEADER]: TOKEN,
      },
      body: new ReadableStream({
        start(controller) {
          controller.enqueue(new Uint8Array(64 * 1024 + 1));
          controller.close();
        },
      }),
      duplex: "half",
    } as RequestInit & { duplex: "half" });
    expect((await app.request(streamed)).status).toBe(413);

    // The guard precedes the limit, so an unauthorized oversized request is still the empty 404.
    const unauthorized = await app.request(`http://api.test${SECURITY_EVENTS_PATH}`, {
      method: "POST",
      headers: {
        "content-type": "application/json",
        "content-length": "70000",
        [SECURITY_EVENTS_TOKEN_HEADER]: "wrong-token",
      },
      body: "{}",
    });
    expect(unauthorized.status).toBe(404);
    expect(await unauthorized.text()).toBe("");
  });

  it("still answers ok when the audit write fails", async () => {
    const secret = "synthetic-audit-store-detail";
    const { app } = routes(
      vi.fn(async () => {
        throw new Error(secret);
      }),
    );
    const response = await call(app, EVENT);
    expect(response.status).toBe(200);
    expect(await response.json()).toEqual({ ok: true });
  });

  it("does not mount without a token and never echoes it", async () => {
    const app = new Hono();
    mountSecurityEvents(app, { env: { securityEventsToken: undefined } });
    const missing = await call(app, EVENT);
    expect(missing.status).toBe(404);

    const { app: mounted } = routes();
    const response = await call(mounted, EVENT);
    expect(response.headers.get(SECURITY_EVENTS_TOKEN_HEADER)).toBeNull();
    expect(await response.text()).not.toContain(TOKEN);
  });
});

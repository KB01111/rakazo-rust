import { Hono } from "hono";
import { describe, expect, it, vi } from "vitest";
import {
  mountRosterNotifications,
  ROSTER_NOTIFICATIONS_PATH,
  ROSTER_NOTIFICATIONS_TOKEN_HEADER,
} from "./roster-route.js";

const TOKEN = "synthetic-notifications-token-0123456789";

function mount(events = { publishRosterChange: vi.fn(async () => undefined) }) {
  const app = new Hono();
  mountRosterNotifications(app, { env: { notificationsToken: TOKEN }, events });
  return { app, events };
}

function call(app: Hono, body: unknown, headers: Record<string, string> = {}, method = "POST") {
  return app.request(`http://api.test${ROSTER_NOTIFICATIONS_PATH}`, {
    method,
    headers: {
      "content-type": "application/json",
      [ROSTER_NOTIFICATIONS_TOKEN_HEADER]: TOKEN,
      ...headers,
    },
    ...(method === "POST" ? { body: typeof body === "string" ? body : JSON.stringify(body) } : {}),
  });
}

describe("roster notification route", () => {
  it("publishes the Space roster change Node's middleware publishes", async () => {
    const { app, events } = mount();
    const response = await call(app, { spaceIds: ["space-1"] });
    expect(response.status).toBe(200);
    expect(await response.json()).toEqual({ ok: true });
    expect(events.publishRosterChange).toHaveBeenCalledWith({ spaceIds: ["space-1"] });
    expect(response.headers.get("cache-control")).toBe("no-store");
  });

  it("answers every guard failure with the same empty 404", async () => {
    const { app, events } = mount();
    const cases: [string, string, Record<string, string>][] = [
      ["GET", "GET", {}],
      ["wrong token", "POST", { [ROSTER_NOTIFICATIONS_TOKEN_HEADER]: "wrong-token" }],
      ["missing token", "POST", { [ROSTER_NOTIFICATIONS_TOKEN_HEADER]: "" }],
      ["forwarded", "POST", { "x-forwarded-for": "203.0.113.9" }],
      ["forwarded host", "POST", { "x-forwarded-host": "public.example.test" }],
      ["browser", "POST", { "sec-fetch-mode": "cors" }],
    ];
    for (const [label, method, headers] of cases) {
      const response = await app.request(`http://api.test${ROSTER_NOTIFICATIONS_PATH}`, {
        method,
        headers: {
          "content-type": "application/json",
          [ROSTER_NOTIFICATIONS_TOKEN_HEADER]: TOKEN,
          ...headers,
        },
        ...(method === "GET" ? {} : { body: JSON.stringify({ spaceIds: ["space-1"] }) }),
      });
      expect(response.status, label).toBe(404);
      expect(await response.text(), label).toBe("");
    }
    expect(events.publishRosterChange).not.toHaveBeenCalled();
  });

  it("rejects a body that is not a bounded list of Space ids", async () => {
    const { app, events } = mount();
    for (const body of [
      {},
      { spaceIds: [] },
      { spaceIds: "space-1" },
      { spaceIds: [1] },
      { spaceIds: [""] },
      { spaceIds: Array.from({ length: 65 }, (_, index) => `space-${index}`) },
      "not json",
    ]) {
      const response = await call(app, body);
      expect(response.status, JSON.stringify(body)).toBe(400);
      expect(await response.json()).toEqual({ refusal: "invalid" });
    }
    expect(events.publishRosterChange).not.toHaveBeenCalled();
  });

  it("refuses an oversized body before parsing, and only after the guard", async () => {
    const { app, events } = mount();
    const declared = await app.request(`http://api.test${ROSTER_NOTIFICATIONS_PATH}`, {
      method: "POST",
      headers: {
        "content-type": "application/json",
        "content-length": String(64 * 1024 + 1),
        [ROSTER_NOTIFICATIONS_TOKEN_HEADER]: TOKEN,
      },
      body: "not json",
    });
    expect(declared.status).toBe(413);
    expect(await declared.json()).toEqual({ error: "Request body is too large." });
    expect(events.publishRosterChange).not.toHaveBeenCalled();

    const streamed = new Request(`http://api.test${ROSTER_NOTIFICATIONS_PATH}`, {
      method: "POST",
      headers: {
        "content-type": "application/json",
        [ROSTER_NOTIFICATIONS_TOKEN_HEADER]: TOKEN,
      },
      body: new ReadableStream({
        start(controller) {
          controller.enqueue(new Uint8Array(64 * 1024 + 1));
          controller.close();
        },
      }),
      duplex: "half",
    } as RequestInit & { duplex: "half" });
    const streamedResponse = await app.request(streamed);
    expect(streamedResponse.status).toBe(413);

    // The guard precedes the limit, so an unauthorized oversized request is still the empty 404.
    const unauthorized = await app.request(`http://api.test${ROSTER_NOTIFICATIONS_PATH}`, {
      method: "POST",
      headers: {
        "content-type": "application/json",
        "content-length": "70000",
        [ROSTER_NOTIFICATIONS_TOKEN_HEADER]: "wrong-token",
      },
      body: "{}",
    });
    expect(unauthorized.status).toBe(404);
    expect(await unauthorized.text()).toBe("");
  });

  it("answers a publish failure as a sanitized server error", async () => {
    const secret = "synthetic-publisher-detail";
    const { app } = mount({
      publishRosterChange: vi.fn(async () => {
        throw new Error(secret);
      }),
    });
    const response = await call(app, { spaceIds: ["space-1"] });
    expect(response.status).toBe(500);
    expect(await response.json()).toEqual({ refusal: "error" });
  });

  it("does not mount without a token and never echoes it", async () => {
    const app = new Hono();
    mountRosterNotifications(app, {
      env: { notificationsToken: undefined },
      events: { publishRosterChange: vi.fn(async () => undefined) },
    });
    const missing = await call(app, { spaceIds: ["space-1"] });
    expect(missing.status).toBe(404);

    const { app: mounted } = mount();
    const response = await call(mounted, { spaceIds: ["space-1"] });
    const text = `${JSON.stringify([...response.headers])}${await response.text()}`;
    expect(text).not.toContain(TOKEN);
  });
});

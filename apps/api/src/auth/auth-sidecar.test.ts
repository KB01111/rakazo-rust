import type { Actor, MinimumClientBuilds } from "@rakazo/contracts";
import { CLIENT_BUILD_HEADER, SERVER_BUILD_HEADER } from "@rakazo/contracts";
import { Hono } from "hono";
import { describe, expect, it, vi } from "vitest";
import { AUTH_SIDECAR_PATH, AUTH_SIDECAR_TOKEN_HEADER, mountAuthSidecar } from "./auth-sidecar.js";

const TOKEN = "auth-sidecar-test-token-0123456789";
const origin = "https://app.example.test";
const originEnv = {
  webOrigin: origin,
  apiUrl: "https://api.example.test",
  authUrl: origin,
};
const actor: Actor = {
  userId: "user-1",
  spaceId: "space-1",
  email: "owner@example.test",
  isDeploymentOwner: false,
};
const session = { actor, sessionId: "session-1" };

function app(
  options: {
    requestSession?: () => Promise<typeof session | null>;
    minimumClientBuilds?: MinimumClientBuilds;
    webBuild?: string;
  } = {},
) {
  const hono = new Hono();
  mountAuthSidecar(hono, {
    env: {
      ...originEnv,
      authSidecarToken: TOKEN,
      minimumClientBuilds: options.minimumClientBuilds ?? {},
    },
    requestSession: options.requestSession ?? (async () => null),
    webBuild: options.webBuild,
  });
  return hono;
}

function call(
  hono: Hono,
  headers: Record<string, string> = {},
  options: { method?: string; body?: string } = {},
) {
  return hono.request(AUTH_SIDECAR_PATH, {
    method: options.method ?? "POST",
    headers: { "content-length": "0", [AUTH_SIDECAR_TOKEN_HEADER]: TOKEN, ...headers },
    ...(options.body === undefined ? {} : { body: options.body }),
  });
}

describe("auth sidecar guard", () => {
  it("answers a missing or wrong token with an empty 404", async () => {
    for (const token of ["", "wrong-token"]) {
      const response = await call(app(), { [AUTH_SIDECAR_TOKEN_HEADER]: token });
      expect(response.status).toBe(404);
      expect(await response.text()).toBe("");
    }
  });

  it("answers a forwarded, browser-shaped, or non-empty request with 404", async () => {
    const forwarded: Record<string, string>[] = [
      { forwarded: "for=203.0.113.7;proto=https" },
      { "x-forwarded-for": "203.0.113.7" },
      { "x-real-ip": "203.0.113.7" },
      { "x-forwarded-host": "app.example.test" },
      { "x-forwarded-proto": "https" },
      { "sec-fetch-site": "cross-site" },
      { "sec-fetch-mode": "navigate" },
    ];
    for (const headers of forwarded) {
      expect((await call(app(), headers)).status, headers.toString()).toBe(404);
    }
    expect((await call(app(), { "content-length": "2" }, { body: "{}" })).status).toBe(404);
    expect((await call(app(), { "transfer-encoding": "chunked" })).status).toBe(404);
  });

  it("answers every non-POST method with the same empty guarded 404", async () => {
    for (const method of ["GET", "PUT", "HEAD"]) {
      const response = await call(app({ webBuild: "20261022093015" }), {}, { method });
      expect(response.status, method).toBe(404);
      expect(await response.text(), method).toBe("");
      expect(response.headers.get("cache-control"), method).toBe("no-store");
      expect(response.headers.get(SERVER_BUILD_HEADER), method).toBe("20261022093015");
    }
  });

  it("answers a public peer with 404 and allows an in-process or private peer", async () => {
    const fromPeer = (remoteAddress: string) =>
      app().fetch(
        new Request(`http://api.test${AUTH_SIDECAR_PATH}`, {
          method: "POST",
          headers: { "content-length": "0", [AUTH_SIDECAR_TOKEN_HEADER]: TOKEN },
        }),
        { incoming: { socket: { remoteAddress } } },
      );
    expect((await fromPeer("203.0.113.7")).status).toBe(404);
    expect((await fromPeer("127.0.0.1")).status).toBe(200);
    expect((await fromPeer("::ffff:127.0.0.1")).status).toBe(200);
    expect((await call(app())).status).toBe(200);
  });

  it("does not register the route without a configured token", async () => {
    const hono = new Hono();
    mountAuthSidecar(hono, {
      env: { ...originEnv, authSidecarToken: undefined, minimumClientBuilds: {} },
      requestSession: async () => null,
    });
    expect((await hono.request(AUTH_SIDECAR_PATH, { method: "POST" })).status).toBe(404);
  });
});

describe("auth sidecar session", () => {
  it("returns the actor and session id for an authenticated request", async () => {
    const response = await call(app({ requestSession: async () => session }));
    expect(response.status).toBe(200);
    await expect(response.json()).resolves.toEqual({ actor, sessionId: "session-1" });
    expect(response.headers.get("cache-control")).toBe("no-store");
  });

  it("returns actor null when there is no session", async () => {
    const response = await call(app());
    expect(response.status).toBe(200);
    await expect(response.json()).resolves.toEqual({ actor: null });
  });

  it("refuses an outdated client build before reading the session", async () => {
    const requestSession = vi.fn(async () => session);
    const response = await call(
      app({ requestSession, minimumClientBuilds: { web: "20270101000000" } }),
      { [CLIENT_BUILD_HEADER]: "web/20200101000000" },
    );
    expect(response.status).toBe(426);
    await expect(response.json()).resolves.toEqual({ refusal: "client_update" });
    expect(requestSession).not.toHaveBeenCalled();
  });

  it("refuses a cross-site cookie before reading the session", async () => {
    const requestSession = vi.fn(async () => session);
    const response = await call(app({ requestSession }), {
      cookie: "session_token=abc",
      origin: "https://www.example.test",
    });
    expect(response.status).toBe(403);
    await expect(response.json()).resolves.toEqual({ refusal: "origin" });
    expect(requestSession).not.toHaveBeenCalled();
  });

  it("checks the token and transport before the client build", async () => {
    const response = await call(app({ minimumClientBuilds: { web: "20270101000000" } }), {
      [AUTH_SIDECAR_TOKEN_HEADER]: "wrong-token",
      [CLIENT_BUILD_HEADER]: "web/20200101000000",
    });
    expect(response.status).toBe(404);
  });

  it("checks the client build before the request origin", async () => {
    const response = await call(app({ minimumClientBuilds: { web: "20270101000000" } }), {
      [CLIENT_BUILD_HEADER]: "web/20200101000000",
      cookie: "session_token=abc",
      origin: "https://www.example.test",
    });
    expect(response.status).toBe(426);
  });

  it("names the deployed build and keeps every reply out of caches", async () => {
    for (const response of [
      await call(app({ webBuild: "20261022093015" })),
      await call(app({ webBuild: "20261022093015" }), { "content-length": "2" }, { body: "{}" }),
    ]) {
      expect(response.headers.get("cache-control")).toBe("no-store");
      expect(response.headers.get(SERVER_BUILD_HEADER)).toBe("20261022093015");
    }
  });

  it("never answers 401 and never echoes the token", async () => {
    const responses = [
      await call(app(), { [AUTH_SIDECAR_TOKEN_HEADER]: "" }),
      await call(app(), { cookie: "session_token=abc", origin: "https://www.example.test" }),
      await call(app({ requestSession: async () => null })),
      await call(
        app({
          requestSession: async () => {
            throw new Error("boom");
          },
        }),
      ),
    ];
    for (const response of responses) {
      expect(response.status).not.toBe(401);
      expect(await response.text()).not.toContain(TOKEN);
    }
  });

  it("answers a database outage as a JSON 503 that asks the caller to retry", async () => {
    const response = await call(
      app({
        requestSession: async () => {
          throw Object.assign(new Error("Can't reach database server"), { code: "P1001" });
        },
      }),
    );
    expect(response.status).toBe(503);
    expect(response.headers.get("retry-after")).toBe("5");
    expect(response.headers.get("cache-control")).toBe("no-store");
    await expect(response.json()).resolves.toEqual({ refusal: "outage" });
  });

  it("answers any other session failure as a JSON 500", async () => {
    const response = await call(
      app({
        requestSession: async () => {
          throw new Error("boom");
        },
      }),
    );
    expect(response.status).toBe(500);
    expect(response.headers.get("cache-control")).toBe("no-store");
    await expect(response.json()).resolves.toEqual({ refusal: "error" });
  });
});

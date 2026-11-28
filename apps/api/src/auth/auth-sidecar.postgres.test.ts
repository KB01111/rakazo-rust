import { randomUUID } from "node:crypto";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { CLIENT_BUILD_HEADER } from "@rakazo/contracts";
import { asSystem, databaseOutage } from "@rakazo/db";
import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";
import type { AppHandles } from "../app.js";
import { createApp } from "../app.js";
import { AUTH_SIDECAR_PATH, AUTH_SIDECAR_TOKEN_HEADER } from "./auth-sidecar.js";

const databaseUrl = process.env.VERIFY_DATABASE === "1" ? process.env.DATABASE_URL : undefined;
const origin = "http://127.0.0.1:5173";
const token = "auth-sidecar-postgres-token-0123456789";
const minimumWebBuild = "20270101000000";
const DAY_MS = 24 * 60 * 60 * 1000;

type Account = {
  email: string;
  cookie: string;
  bearer: string;
  userId: string;
  spaceId: string;
};

describe.skipIf(!databaseUrl)("auth sidecar with PostgreSQL", () => {
  let dataDir: string;
  let handles: AppHandles;
  let system: AppHandles["prisma"];
  const accounts = {} as Record<"alice" | "bob" | "carol" | "dave", Account>;

  const signUp = async (label: keyof typeof accounts): Promise<Account> => {
    const email = `auth-sidecar-${label}-${randomUUID()}@example.test`;
    const response = await handles.app.request("/api/auth/sign-up/email", {
      method: "POST",
      headers: { "content-type": "application/json", origin },
      body: JSON.stringify({ email, password: "test-password-123", name: label }),
    });
    expect(response.status, await response.clone().text()).toBeLessThan(400);
    const setCookies = response.headers.getSetCookie();
    const cookie = setCookies.map((value) => value.split(";")[0]).join("; ");
    const sessionCookie = cookie.split("; ").find((part) => part.includes("session_token="))!;
    const bearer = decodeURIComponent(sessionCookie.slice(sessionCookie.indexOf("=") + 1));
    const user = await system.user.findUniqueOrThrow({ where: { email } });
    const membership = await system.spaceMember.findFirstOrThrow({
      where: { userId: user.id },
      select: { spaceId: true },
    });
    return { email, cookie, bearer, userId: user.id, spaceId: membership.spaceId };
  };

  const sidecar = (headers: Record<string, string> = {}) =>
    handles.app.request(AUTH_SIDECAR_PATH, {
      method: "POST",
      headers: {
        "content-length": "0",
        [AUTH_SIDECAR_TOKEN_HEADER]: token,
        origin,
        ...headers,
      },
    });

  const me = (headers: Record<string, string>) =>
    handles.app.request("/rpc/me", {
      method: "POST",
      headers: { "content-type": "application/json", origin, ...headers },
      body: JSON.stringify({ json: {} }),
    });

  const sessionCookies = (response: Response) =>
    response.headers.getSetCookie().filter((value) => value.includes("session_token="));

  const ageSession = (userId: string) =>
    system.session.updateMany({
      where: { userId },
      data: { expiresAt: new Date(Date.now() + 4 * DAY_MS) },
    });

  beforeAll(async () => {
    dataDir = await mkdtemp(join(tmpdir(), "rakazo-auth-sidecar-"));
    handles = await createApp({
      databaseUrl: databaseUrl!,
      dataDir,
      sandboxProvider: "fake",
      agentRuntime: "scripted",
      wakeupDriver: "memory",
      signupsEnabled: "true",
      webOrigin: origin,
      authUrl: origin,
      authSidecarToken: token,
      minimumClientBuilds: { web: minimumWebBuild },
      nodeEnv: "development",
    });
    system = asSystem(handles.prisma);
    for (const label of ["alice", "bob", "carol", "dave"] as const) {
      accounts[label] = await signUp(label);
    }
    await system.spaceMember.deleteMany({ where: { userId: accounts.carol.userId } });
    await system.user.update({
      where: { id: accounts.dave.userId },
      data: { deactivatedAt: new Date() },
    });
  });

  afterAll(async () => {
    await handles?.stop();
    await rm(dataDir, { recursive: true, force: true });
  });

  it("returns the actor for a cookie session", async () => {
    const response = await sidecar({
      cookie: accounts.alice.cookie,
      "x-rakazo-space-id": accounts.alice.spaceId,
    });
    expect(response.status).toBe(200);
    expect(response.headers.get("cache-control")).toBe("no-store");
    expect(response.headers.get("access-control-allow-origin")).toBe(origin);
    const body = await response.text();
    expect(body).not.toContain(token);
    expect(JSON.parse(body)).toEqual({
      actor: {
        userId: accounts.alice.userId,
        spaceId: accounts.alice.spaceId,
        email: accounts.alice.email,
        isDeploymentOwner: false,
      },
      sessionId: expect.any(String),
    });
  });

  it("returns the actor for a bearer session without sending a cookie back", async () => {
    const response = await sidecar({ authorization: `Bearer ${accounts.alice.bearer}` });
    expect(response.status).toBe(200);
    expect(sessionCookies(response)).toEqual([]);
    const body = (await response.json()) as { actor: { userId: string } };
    expect(body.actor.userId).toBe(accounts.alice.userId);
  });

  it("returns actor null for a foreign Space, no membership, signed-out, or deactivated caller", async () => {
    const foreign = await sidecar({
      cookie: accounts.alice.cookie,
      "x-rakazo-space-id": accounts.bob.spaceId,
    });
    expect(foreign.status).toBe(200);
    await expect(foreign.json()).resolves.toEqual({ actor: null });

    const anonymous: Record<string, string>[] = [
      { cookie: accounts.carol.cookie },
      {},
      { cookie: accounts.dave.cookie },
    ];
    for (const headers of anonymous) {
      const response = await sidecar(headers);
      expect(response.status).toBe(200);
      await expect(response.json()).resolves.toEqual({ actor: null });
    }
  });

  it("forwards only renewed cookies whose names arrived, and renews on actor null", async () => {
    await ageSession(accounts.alice.userId);
    const renewed = await sidecar({ cookie: accounts.alice.cookie });
    expect(renewed.status).toBe(200);
    const [cookie] = sessionCookies(renewed);
    expect(cookie).toBeDefined();
    expect(Number(/max-age=(\d+)/i.exec(cookie ?? "")?.[1])).toBeGreaterThan(6 * 24 * 60 * 60);

    // A bearer request renews the session, but its cookie name did not arrive, so none is sent.
    await ageSession(accounts.alice.userId);
    const bearer = await sidecar({
      authorization: `Bearer ${accounts.alice.bearer}`,
      cookie: "preference=compact",
    });
    expect(bearer.status).toBe(200);
    expect(sessionCookies(bearer)).toEqual([]);

    // A valid session with no membership still renews before it answers null.
    await ageSession(accounts.carol.userId);
    const noMembership = await sidecar({ cookie: accounts.carol.cookie });
    expect(noMembership.status).toBe(200);
    await expect(noMembership.clone().json()).resolves.toEqual({ actor: null });
    expect(sessionCookies(noMembership)).toHaveLength(1);
  });

  it("refuses an outdated client build with 426", async () => {
    const response = await sidecar({
      cookie: accounts.alice.cookie,
      [CLIENT_BUILD_HEADER]: "web/20200101000000",
    });
    expect(response.status).toBe(426);
    await expect(response.json()).resolves.toEqual({ refusal: "client_update" });
  });

  it("refuses a cross-site cookie request with 403", async () => {
    const response = await sidecar({
      cookie: accounts.alice.cookie,
      origin: "https://www.example.test",
    });
    expect(response.status).toBe(403);
    await expect(response.json()).resolves.toEqual({ refusal: "origin" });
  });

  it("answers a database failure while reading the membership as a retryable 503", async () => {
    const findFirst = vi
      .spyOn(handles.prisma.spaceMember, "findFirst")
      .mockRejectedValueOnce(
        Object.assign(new Error("Can't reach database server"), { code: "P1001" }),
      );
    try {
      const response = await sidecar({
        cookie: accounts.alice.cookie,
        "x-rakazo-space-id": accounts.alice.spaceId,
      });
      expect(response.status).toBe(503);
      expect(response.headers.get("retry-after")).toBe("5");
      expect(response.headers.get("access-control-allow-origin")).toBe(origin);
      await expect(response.json()).resolves.toEqual({ refusal: "outage" });
    } finally {
      findFirst.mockRestore();
      databaseOutage.succeeded();
    }
  });

  it("renews the same session cookie as /rpc/me", async () => {
    await ageSession(accounts.alice.userId);
    const rpc = await me({ cookie: accounts.alice.cookie });
    expect(rpc.status).toBe(200);
    const [rpcCookie] = sessionCookies(rpc);
    expect(rpcCookie).toBeDefined();

    await ageSession(accounts.alice.userId);
    const session = await sidecar({ cookie: accounts.alice.cookie });
    expect(session.status).toBe(200);
    const [sidecarCookie] = sessionCookies(session);
    expect(sidecarCookie).toBeDefined();

    for (const cookie of [rpcCookie, sidecarCookie]) {
      expect(cookie).toContain("session_token=");
      expect(Number(/max-age=(\d+)/i.exec(cookie ?? "")?.[1])).toBeGreaterThan(6 * 24 * 60 * 60);
    }
  });
});

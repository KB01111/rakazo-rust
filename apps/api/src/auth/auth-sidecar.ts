import type { MinimumClientBuilds } from "@rakazo/contracts";
import {
  CLIENT_BUILD_HEADER,
  CLIENT_UPDATE_REQUIRED_STATUS,
  clientUpdateRequired,
  SERVER_BUILD_HEADER,
} from "@rakazo/contracts";
import { timingSafeStringEqual } from "@rakazo/core/node/secrets-guard";
import { getLogger } from "@rakazo/logging";
import type { Context, Hono } from "hono";
import { Hono as HonoApp } from "hono";
import type { AppEnv } from "../env.js";
import { readDeployedWebBuild } from "../http/client-build.js";
import { isPrivatePeerRequest } from "../http/private-peer.js";
import { crossSiteCookieRequest } from "../http/rpc-route.js";
import { DATABASE_RETRY_AFTER_SECONDS, failedOnDatabaseOutage } from "../rpc-errors.js";
import type { requestSessions } from "./request-session.js";

/** The private endpoint the Rust API asks to verify a client's Better Auth session. */
export const AUTH_SIDECAR_PATH = "/internal/auth/session";
/** The dedicated bearer credential, never one of the client's own headers. */
export const AUTH_SIDECAR_TOKEN_HEADER = "x-rakazo-sidecar-token";

type OriginEnv = Parameters<typeof crossSiteCookieRequest>[1];

export interface AuthSidecarOptions {
  /** The dedicated sidecar credential; a request without it gets 404. */
  token: string;
  requestSession: ReturnType<typeof requestSessions>["requestSession"];
  minimumClientBuilds: MinimumClientBuilds;
  webBuild?: string;
  originEnv: OriginEnv;
}

/**
 * A guarded session check for the Rust API. Better Auth stays the only auth authority: the
 * sidecar forwards the client's own cookie, bearer, origin, Space and build headers to the same
 * `requestSession` the RPC layer uses, then answers with the actor or null.
 *
 * It is reachable only from this deployment's own network with the dedicated token, answers every
 * guard failure as 404, and never answers 401: a sidecar outage must not make a client sign out.
 */
export function authSidecarRoutes(options: AuthSidecarOptions): Hono {
  const app = new HonoApp();
  app.onError((error, c) => {
    setSidecarHeaders(c, options.webBuild);
    if (failedOnDatabaseOutage(error)) {
      return c.json({ refusal: "outage" }, 503, {
        "Retry-After": String(DATABASE_RETRY_AFTER_SECONDS),
      });
    }
    getLogger().error("auth sidecar request failed", error);
    return c.json({ refusal: "error" }, 500);
  });
  // Every method enters the guard so a probe or a wrong method gets the same empty, no-store
  // 404 with the build header instead of Hono's default body.
  app.all(AUTH_SIDECAR_PATH, async (c) => {
    setSidecarHeaders(c, options.webBuild);
    if (!isAuthSidecarRequest(c, options.token)) return c.body(null, 404);
    // Before any client-controlled state is read: an outdated client updates first.
    if (clientUpdateRequired(c.req.header(CLIENT_BUILD_HEADER), options.minimumClientBuilds))
      return c.json({ refusal: "client_update" }, CLIENT_UPDATE_REQUIRED_STATUS);
    // SameSite=Lax still sends cookies on a form post from a sibling subdomain.
    if (crossSiteCookieRequest(c.req.raw, options.originEnv))
      return c.json({ refusal: "origin" }, 403);
    const session = await options.requestSession(c.req.raw);
    return session
      ? c.json({ actor: session.actor, sessionId: session.sessionId })
      : c.json({ actor: null });
  });
  return app;
}

export interface AuthSidecarMountOptions {
  /** The app environment: the token, client-build minimums, and trusted origins. */
  env: Pick<AppEnv, "authSidecarToken" | "minimumClientBuilds"> & OriginEnv;
  requestSession: ReturnType<typeof requestSessions>["requestSession"];
  /** The web build beside the API; read from its assets when omitted. */
  webBuild?: string;
}

/** Mounts the sidecar only when an operator configured its token. */
export function mountAuthSidecar(app: Hono, options: AuthSidecarMountOptions): void {
  const { env } = options;
  if (!env.authSidecarToken) return;
  app.route(
    "/",
    authSidecarRoutes({
      token: env.authSidecarToken,
      requestSession: options.requestSession,
      minimumClientBuilds: env.minimumClientBuilds ?? {},
      webBuild: options.webBuild ?? readDeployedWebBuild(),
      originEnv: env,
    }),
  );
}

/**
 * The sidecar's whole guard: a POST with no body, the dedicated token, a direct private peer, and
 * no forwarding or browser headers. Every failure answers 404, so a probe learns nothing.
 */
export function isAuthSidecarRequest(c: Context, token: string): boolean {
  if (c.req.method !== "POST") return false;
  const contentLength = c.req.header("content-length");
  if (contentLength !== undefined && contentLength.trim() !== "0") return false;
  if (c.req.header("transfer-encoding") !== undefined) return false;
  if (!timingSafeStringEqual(c.req.header(AUTH_SIDECAR_TOKEN_HEADER), token)) return false;
  return isPrivatePeerRequest(c);
}

function setSidecarHeaders(c: Context, webBuild: string | undefined) {
  // A session reply must never be stored by a client or an HTTP cache.
  c.header("cache-control", "no-store");
  if (webBuild) c.header(SERVER_BUILD_HEADER, webBuild);
}

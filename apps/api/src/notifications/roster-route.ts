import { timingSafeStringEqual } from "@rakazo/core/node/secrets-guard";
import type { ThreadEvents } from "@rakazo/db";
import { getLogger } from "@rakazo/logging";
import type { Context, Hono } from "hono";
import { Hono as HonoApp } from "hono";
import type { AppEnv } from "../env.js";
import { isPrivatePeerRequest } from "../http/private-peer.js";
import { requestBodyLimit } from "../http/request-body-limit.js";

/** The private endpoint the Rust API asks to publish a roster change. */
export const ROSTER_NOTIFICATIONS_PATH = "/internal/notifications/roster";
/** The dedicated bearer credential, never one of the client's own headers. */
export const ROSTER_NOTIFICATIONS_TOKEN_HEADER = "x-rakazo-notifications-token";

/** Most Space ids one call may name. The RPC path publishes one. */
const MAX_SPACES = 64;
/** A dedicated body ceiling, matching the auth routes' JSON limit. */
const MAX_ROSTER_NOTIFICATION_BYTES = 64 * 1024;

export interface RosterNotificationOptions {
  /** The dedicated credential; a request without it gets 404. */
  token: string;
  events: Pick<ThreadEvents, "publishRosterChange">;
}

/**
 * A guarded roster signal for the Rust API. Node stays the only realtime publisher: the Rust
 * route calls this after its write commits, and this route publishes the same
 * `{spaceIds:[actor.spaceId]}` change the authed middleware publishes for the RPC.
 *
 * It is reachable only from this deployment's own network with the dedicated token, answers every
 * guard failure as an empty 404, and never answers 401.
 */
export function rosterNotificationRoutes(options: RosterNotificationOptions): Hono {
  const app = new HonoApp();
  app.onError((error, c) => {
    c.header("cache-control", "no-store");
    getLogger().error("roster notification request failed", error);
    return c.json({ refusal: "error" }, 500);
  });
  // The guard reads no body, so an unauthorized caller gets the same empty 404 whatever the body
  // size; the dedicated limit runs only after the token and private peer are accepted.
  app.use(ROSTER_NOTIFICATIONS_PATH, async (c, next) => {
    c.header("cache-control", "no-store");
    if (!isRosterNotificationRequest(c, options.token)) return c.body(null, 404);
    await next();
  });
  app.use(ROSTER_NOTIFICATIONS_PATH, requestBodyLimit(MAX_ROSTER_NOTIFICATION_BYTES));
  app.all(ROSTER_NOTIFICATIONS_PATH, async (c) => {
    let input: unknown;
    try {
      input = await c.req.json();
    } catch {
      return c.json({ refusal: "invalid" }, 400);
    }
    const spaceIds = rosterSpaceIds(input);
    if (!spaceIds) return c.json({ refusal: "invalid" }, 400);
    const publish = options.events.publishRosterChange;
    if (!publish) return c.json({ refusal: "unavailable" }, 503);
    await publish.call(options.events, { spaceIds });
    return c.json({ ok: true });
  });
  return app;
}

export interface RosterNotificationMountOptions {
  /** The app environment; the route mounts only when its dedicated token is set. */
  env: Pick<AppEnv, "notificationsToken">;
  events: Pick<ThreadEvents, "publishRosterChange">;
}

/** Mounts the route only when an operator configured its token. */
export function mountRosterNotifications(app: Hono, options: RosterNotificationMountOptions): void {
  const { env } = options;
  if (!env.notificationsToken) return;
  app.route(
    "/",
    rosterNotificationRoutes({
      token: env.notificationsToken,
      events: options.events,
    }),
  );
}

/**
 * The route's whole guard: a POST, the dedicated token, a direct private peer, and no forwarding
 * or browser headers. Every failure answers the same empty 404, so a probe learns nothing.
 */
export function isRosterNotificationRequest(c: Context, token: string): boolean {
  if (c.req.method !== "POST") return false;
  if (!timingSafeStringEqual(c.req.header(ROSTER_NOTIFICATIONS_TOKEN_HEADER), token)) return false;
  return isPrivatePeerRequest(c);
}

/** The validated `{spaceIds:[...]}` body, or undefined when it is not exactly that shape. */
function rosterSpaceIds(input: unknown): string[] | undefined {
  if (!input || typeof input !== "object" || Array.isArray(input)) return undefined;
  const value = (input as { spaceIds?: unknown }).spaceIds;
  if (!Array.isArray(value) || value.length === 0 || value.length > MAX_SPACES) return undefined;
  if (!value.every((spaceId) => typeof spaceId === "string" && spaceId.length > 0))
    return undefined;
  return value as string[];
}

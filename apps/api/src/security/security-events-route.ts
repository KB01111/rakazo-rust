import { SECURITY_EVENT_TYPES } from "@rakazo/contracts";
import { timingSafeStringEqual } from "@rakazo/core/node/secrets-guard";
import type { SecurityEventInput } from "@rakazo/db";
import { recordSecurityEvent } from "@rakazo/db";
import { getLogger } from "@rakazo/logging";
import type { Context, Hono } from "hono";
import { Hono as HonoApp } from "hono";
import type { AppEnv } from "../env.js";
import { isPrivatePeerRequest } from "../http/private-peer.js";
import { requestBodyLimit } from "../http/request-body-limit.js";

/** The private endpoint the Rust API asks to record a security event. */
export const SECURITY_EVENTS_PATH = "/internal/security-events";
/** The dedicated bearer credential, never one of the client's own headers. */
export const SECURITY_EVENTS_TOKEN_HEADER = "x-rakazo-security-events-token";

/** A dedicated body ceiling: one flat event with a small metadata map. */
const MAX_SECURITY_EVENT_BYTES = 64 * 1024;
const SECURITY_EVENT_TYPES_SET = new Set<string>(SECURITY_EVENT_TYPES);

export interface SecurityEventsOptions {
  /** The dedicated credential; a request without it gets 404. */
  token: string;
  /** The existing recorder. Tests pass a collector; production keeps the one source of truth. */
  record?: typeof recordSecurityEvent;
}

/**
 * A guarded audit sink for the Rust API. Node stays the only place that sanitizes metadata,
 * bounds the caller fields, resolves the actor's email and Space name, and writes the
 * `security_events` and `audit_events` rows. The Rust route calls this after its write commits,
 * and a failed write here is logged rather than reported: the action already happened.
 *
 * It is reachable only from this deployment's own network with the dedicated token, answers every
 * guard failure as an empty 404, and never answers 401.
 */
export function securityEventRoutes(options: SecurityEventsOptions): Hono {
  const record = options.record ?? recordSecurityEvent;
  const app = new HonoApp();
  app.onError((error, c) => {
    c.header("cache-control", "no-store");
    getLogger().error("security event request failed", error);
    return c.json({ refusal: "error" }, 500);
  });
  // The guard reads no body, so an unauthorized caller gets the same empty 404 whatever the body
  // size; the dedicated limit runs only after the token and private peer are accepted.
  app.use(SECURITY_EVENTS_PATH, async (c, next) => {
    c.header("cache-control", "no-store");
    if (!isSecurityEventsRequest(c, options.token)) return c.body(null, 404);
    await next();
  });
  app.use(SECURITY_EVENTS_PATH, requestBodyLimit(MAX_SECURITY_EVENT_BYTES));
  app.all(SECURITY_EVENTS_PATH, async (c) => {
    let input: unknown;
    try {
      input = await c.req.json();
    } catch {
      return c.json({ refusal: "invalid" }, 400);
    }
    const event = securityEventInput(input);
    if (!event) return c.json({ refusal: "invalid" }, 400);
    try {
      await record(event);
    } catch (error) {
      // recordSecurityEvent never throws, but the write is best effort either way.
      getLogger().error("security.event.write_failed", error);
    }
    return c.json({ ok: true });
  });
  return app;
}

export interface SecurityEventsMountOptions {
  /** The app environment; the route mounts only when its dedicated token is set. */
  env: Pick<AppEnv, "securityEventsToken">;
}

/** Mounts the route only when an operator configured its token. */
export function mountSecurityEvents(app: Hono, options: SecurityEventsMountOptions): void {
  const { env } = options;
  if (!env.securityEventsToken) return;
  app.route("/", securityEventRoutes({ token: env.securityEventsToken }));
}

/**
 * The route's whole guard: a POST, the dedicated token, a direct private peer, and no forwarding
 * or browser headers. Every failure answers the same empty 404, so a probe learns nothing.
 */
export function isSecurityEventsRequest(c: Context, token: string): boolean {
  if (c.req.method !== "POST") return false;
  if (!timingSafeStringEqual(c.req.header(SECURITY_EVENTS_TOKEN_HEADER), token)) return false;
  return isPrivatePeerRequest(c);
}

/**
 * The validated `SecurityEventInput`, or undefined when the body is not exactly that shape.
 * Only the shape is checked here: the existing recorder still bounds every field, drops
 * content-like metadata keys, and redacts values that look like secrets.
 */
function securityEventInput(input: unknown): SecurityEventInput | undefined {
  if (!input || typeof input !== "object" || Array.isArray(input)) return undefined;
  const value = input as Record<string, unknown>;
  if (typeof value.type !== "string" || !SECURITY_EVENT_TYPES_SET.has(value.type)) return undefined;
  const userId = field(value.userId);
  if (!userId.ok) return undefined;
  const spaceId = field(value.spaceId);
  if (!spaceId.ok) return undefined;
  const ip = field(value.ip);
  if (!ip.ok) return undefined;
  const userAgent = field(value.userAgent);
  if (!userAgent.ok) return undefined;
  const metadata = metadataField(value.metadata);
  if (!metadata) return undefined;
  return {
    type: value.type as SecurityEventInput["type"],
    userId: userId.value,
    spaceId: spaceId.value,
    ip: ip.value,
    userAgent: userAgent.value,
    metadata,
  };
}

type Field = { ok: true; value: string | null | undefined } | { ok: false };

/** An optional string or null; anything else is refused rather than coerced. */
function field(value: unknown): Field {
  if (value === undefined || value === null || typeof value === "string")
    return { ok: true, value };
  return { ok: false };
}

/** A flat map of the scalar values the audit contract allows. */
function metadataField(
  value: unknown,
): Record<string, string | number | boolean | null> | undefined {
  if (value === undefined) return {};
  if (!value || typeof value !== "object" || Array.isArray(value)) return undefined;
  const metadata: Record<string, string | number | boolean | null> = {};
  for (const [key, entry] of Object.entries(value)) {
    if (typeof entry === "string" || typeof entry === "boolean" || entry === null) {
      metadata[key] = entry;
      continue;
    }
    if (typeof entry === "number" && Number.isFinite(entry)) {
      metadata[key] = entry;
      continue;
    }
    return undefined;
  }
  return metadata;
}

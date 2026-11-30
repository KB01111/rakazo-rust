import type { ThreadEvents } from "@rakazo/db";
import type { Hono } from "hono";
import type { AppEnv } from "../env.js";
import { mountRosterNotifications } from "../notifications/roster-route.js";
import { mountSecurityEvents } from "../security/security-events-route.js";

export interface InternalBridgeOptions {
  env: Pick<AppEnv, "notificationsToken" | "securityEventsToken">;
  events: Pick<ThreadEvents, "publishRosterChange">;
}

/**
 * The private bridges Rust-owned writes call after they commit: the roster signal apps re-read
 * `spaces.list` for, and the security and audit rows Node's RPC middleware records. Each mounts
 * only when its own dedicated token is configured.
 */
export function mountInternalBridges(app: Hono, options: InternalBridgeOptions): void {
  mountRosterNotifications(app, options);
  mountSecurityEvents(app, options);
}

import { isPrivateNetworkAddress } from "@rakazo/contracts/network-host";
import type { Context } from "hono";
import { socketPeer } from "./socket-peer.js";

/** Headers a forwarding proxy adds, so a private peer behind one is not the real caller. */
const FORWARDING_HEADERS = [
  "forwarded",
  "x-forwarded-for",
  "x-real-ip",
  "x-forwarded-host",
  "x-forwarded-proto",
] as const;

/**
 * Whether a request reached the API directly from this deployment's own network: loopback, a
 * private address, or the bridge a published container port reports. An in-process request has
 * no peer. A forwarded or browser-issued request is refused even when its socket peer is private,
 * because the proxy or the browser, not the operator, chose what the request means.
 */
export function isPrivatePeerRequest(c: Context): boolean {
  if (FORWARDING_HEADERS.some((header) => c.req.header(header) !== undefined)) return false;
  for (const name of c.req.raw.headers.keys()) {
    if (name.toLowerCase().startsWith("sec-fetch-")) return false;
  }
  const peer = socketPeer(c);
  return peer === undefined || isPrivateNetworkAddress(unmapped(peer));
}

/** A dual-stack listener reports IPv4 peers as `::ffff:a.b.c.d`. */
export function unmapped(address: string): string {
  return address.replace(/^::ffff:(?=\d+\.\d+\.\d+\.\d+$)/i, "");
}

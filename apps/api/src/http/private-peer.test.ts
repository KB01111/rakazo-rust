import { Hono } from "hono";
import { describe, expect, it } from "vitest";
import { isPrivatePeerRequest, unmapped } from "./private-peer.js";

const app = new Hono();
app.get("/check", (c) => c.json({ allowed: isPrivatePeerRequest(c) }));

function inProcess(headers: Record<string, string> = {}) {
  return app.request("/check", { headers });
}

function fromPeer(remoteAddress: string, headers: Record<string, string> = {}) {
  return app.fetch(new Request("http://api.test/check", { headers }), {
    incoming: { socket: { remoteAddress } },
  });
}

async function allowed(response: Response) {
  return ((await response.json()) as { allowed: boolean }).allowed;
}

describe("isPrivatePeerRequest", () => {
  it("allows an in-process request and this deployment's own networks", async () => {
    expect(await allowed(await inProcess())).toBe(true);
    for (const address of ["127.0.0.1", "::1", "::ffff:127.0.0.1", "172.18.0.1", "10.0.0.7"]) {
      expect(await allowed(await fromPeer(address)), address).toBe(true);
    }
  });

  it("refuses a public peer", async () => {
    for (const address of ["203.0.113.7", "2001:db8::7"]) {
      expect(await allowed(await fromPeer(address)), address).toBe(false);
    }
  });

  it("refuses a request a forwarding proxy touched, even from a private peer", async () => {
    const forwarded: Record<string, string>[] = [
      { forwarded: "for=203.0.113.7;proto=https" },
      { "x-forwarded-for": "203.0.113.7" },
      { "x-real-ip": "203.0.113.7" },
      { "x-forwarded-host": "app.example.test" },
      { "x-forwarded-proto": "https" },
    ];
    for (const headers of forwarded) {
      expect(await allowed(await fromPeer("127.0.0.1", headers)), headers.toString()).toBe(false);
      expect(await allowed(await inProcess(headers)), headers.toString()).toBe(false);
    }
  });

  it("refuses a browser-shaped request", async () => {
    const browser: Record<string, string>[] = [
      { "sec-fetch-site": "cross-site" },
      { "sec-fetch-mode": "navigate" },
      { "sec-fetch-dest": "document" },
    ];
    for (const headers of browser) {
      expect(await allowed(await inProcess(headers)), headers.toString()).toBe(false);
    }
  });

  it("unmaps only an IPv4-mapped literal", () => {
    expect(unmapped("::ffff:127.0.0.1")).toBe("127.0.0.1");
    expect(unmapped("::FFFF:203.0.113.7")).toBe("203.0.113.7");
    expect(unmapped("::ffff:7f00:1")).toBe("::ffff:7f00:1");
    expect(unmapped("127.0.0.1")).toBe("127.0.0.1");
    expect(unmapped("2001:db8::1")).toBe("2001:db8::1");
  });
});

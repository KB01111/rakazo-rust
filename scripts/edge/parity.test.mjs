// Node-level parity for the Rust edge. Runs only when EDGE_BIN points at a built binary.
//
// These cases exercise behavior a pure Rust test cannot: Node's own client and server framing for
// cookies, `100-continue`, SSE flush timing, and WebSocket upgrade handling.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import http from "node:http";
import readline from "node:readline";
import { test } from "node:test";

const skip = !process.env.EDGE_BIN;

function deferred() {
  let resolve;
  let reject;
  const promise = new Promise((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function withTimeout(promise, milliseconds, label) {
  let timer;
  const timeout = new Promise((_, reject) => {
    timer = setTimeout(() => reject(new Error(`timed out: ${label}`)), milliseconds);
  });
  return Promise.race([promise, timeout]).finally(() => clearTimeout(timer));
}

async function startUpstream(handler) {
  const server = http.createServer(handler);
  const sockets = new Set();
  server.on("connection", (socket) => {
    sockets.add(socket);
    socket.on("close", () => sockets.delete(socket));
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const { port } = server.address();
  return {
    port,
    server,
    async close() {
      for (const socket of sockets) socket.destroy();
      server.closeAllConnections();
      await new Promise((resolve) => server.close(resolve));
    },
  };
}

async function startEdge(upstreamPort) {
  const env = { ...process.env };
  delete env.RAKAZO_EDGE_ROUTES;
  env.RAKAZO_EDGE_LISTEN = "127.0.0.1:0";
  env.RAKAZO_EDGE_UPSTREAM = `http://127.0.0.1:${upstreamPort}`;

  const child = spawn(process.env.EDGE_BIN, [], {
    env,
    stdio: ["ignore", "pipe", "pipe"],
  });
  let stderr = "";
  child.stderr.setEncoding("utf8");
  child.stderr.on("data", (chunk) => {
    stderr += chunk;
  });

  const lines = readline.createInterface({ input: child.stdout });
  const listening = deferred();
  let exited = false;
  child.on("exit", (code, signal) => {
    exited = true;
    listening.reject(new Error(`edge exited before listening (${code ?? signal}): ${stderr}`));
  });
  lines.on("line", (line) => {
    if (!line.includes('"event":"listening"')) return;
    try {
      const address = JSON.parse(line).address;
      const port = Number(address.slice(address.lastIndexOf(":") + 1));
      listening.resolve(port);
    } catch (error) {
      listening.reject(new Error(`bad listening line ${line}: ${error}`));
    }
  });

  const port = await withTimeout(listening.promise, 10_000, "edge listening").catch((error) => {
    child.kill("SIGKILL");
    throw error;
  });
  return {
    port,
    child,
    lines,
    stderr: () => stderr,
    async close() {
      lines.close();
      if (exited) return;
      child.kill("SIGTERM");
      const timer = setTimeout(() => child.kill("SIGKILL"), 2_000);
      await once(child, "exit").catch(() => {});
      clearTimeout(timer);
    },
  };
}

function send(port, options = {}) {
  const { method = "GET", path = "/", headers = {}, body } = options;
  return new Promise((resolve, reject) => {
    const request = http.request({ host: "127.0.0.1", port, method, path, headers }, (response) => {
      const chunks = [];
      response.on("data", (chunk) => chunks.push(chunk));
      response.on("end", () =>
        resolve({
          status: response.statusCode,
          headers: response.headers,
          body: Buffer.concat(chunks),
        }),
      );
    });
    request.on("error", reject);
    if (body !== undefined) request.write(body);
    request.end();
  });
}

async function withEdge(t, handler) {
  const upstream = await startUpstream(handler);
  const edge = await startEdge(upstream.port);
  t.after(async () => {
    await edge.close();
    await upstream.close();
  });
  return { edge, upstream };
}

test("two Set-Cookie lines survive, including an Expires comma", {
  skip,
  timeout: 20_000,
}, async (t) => {
  const expires = "session=abc; Path=/; Expires=Wed, 21 Oct 2015 07:28:00 GMT";
  const other = "theme=dark; Path=/; HttpOnly";
  const { edge } = await withEdge(t, (_request, response) => {
    response.setHeader("Set-Cookie", [expires, other]);
    response.end("ok");
  });

  const result = await send(edge.port);
  assert.equal(result.status, 200);
  assert.deepEqual(result.headers["set-cookie"], [expires, other]);
});

test("SSE flushes the first chunk before the stream finishes", {
  skip,
  timeout: 20_000,
}, async (t) => {
  const release = deferred();
  const { edge } = await withEdge(t, (_request, response) => {
    response.writeHead(200, { "content-type": "text/event-stream" });
    response.write("data: first\n\n");
    release.promise.then(() => response.end("data: second\n\n"));
  });

  let firstBeforeEnd = false;
  let sawFirst = false;
  const finished = new Promise((resolve, reject) => {
    http
      .get({ host: "127.0.0.1", port: edge.port, path: "/events" }, (response) => {
        let body = "";
        response.setEncoding("utf8");
        response.on("data", (chunk) => {
          body += chunk;
          if (body.includes("data: first") && !sawFirst) {
            sawFirst = true;
            firstBeforeEnd = true;
            release.resolve();
          }
        });
        response.on("end", () => resolve(body));
      })
      .on("error", reject);
  });

  const body = await withTimeout(finished, 10_000, "SSE stream");
  assert.ok(firstBeforeEnd, "first chunk should be observed before the stream ends");
  assert.match(body, /data: first/);
  assert.match(body, /data: second/);
});

test("Expect: 100-continue is answered and the body is forwarded", {
  skip,
  timeout: 20_000,
}, async (t) => {
  const { edge } = await withEdge(t, (request, response) => {
    const chunks = [];
    request.on("data", (chunk) => chunks.push(chunk));
    request.on("end", () => response.end(Buffer.concat(chunks)));
  });

  const result = await new Promise((resolve, reject) => {
    const request = http.request(
      {
        host: "127.0.0.1",
        port: edge.port,
        method: "POST",
        path: "/continue",
        headers: { Expect: "100-continue", "Content-Length": 7 },
      },
      (response) => {
        const chunks = [];
        response.on("data", (chunk) => chunks.push(chunk));
        response.on("end", () =>
          resolve({ status: response.statusCode, body: Buffer.concat(chunks) }),
        );
      },
    );
    request.on("error", reject);
    request.on("continue", () => request.end("payload"));
  });

  assert.equal(result.status, 200);
  assert.equal(result.body.toString(), "payload");
});

test("the device upgrade tunnels bytes in both directions", {
  skip,
  timeout: 20_000,
}, async (t) => {
  const { edge, upstream } = await withEdge(t, (_request, response) => {
    response.statusCode = 500;
    response.end();
  });
  upstream.server.on("upgrade", (_request, socket) => {
    socket.write(
      "HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Accept: test-accept\r\n\r\n",
    );
    socket.on("data", (chunk) => socket.write(chunk));
  });

  const echoed = await new Promise((resolve, reject) => {
    const request = http.request({
      host: "127.0.0.1",
      port: edge.port,
      path: "/api/devices/connect?token=x%2Fy",
      headers: {
        Connection: "Upgrade",
        Upgrade: "websocket",
        "Sec-WebSocket-Key": "dGhlIHNhbXBsZSBub25jZQ==",
        "Sec-WebSocket-Version": "13",
      },
    });
    request.on("error", reject);
    request.on("upgrade", (response, socket) => {
      try {
        assert.equal(response.statusCode, 101);
        assert.equal(response.headers["sec-websocket-accept"], "test-accept");
      } catch (error) {
        reject(error);
        return;
      }
      socket.write("hello");
      socket.once("data", (chunk) => {
        socket.destroy();
        resolve(chunk.toString());
      });
    });
    request.end();
  });

  assert.equal(echoed, "hello");
});

test("a 401 upgrade response keeps the revocation header and body", {
  skip,
  timeout: 20_000,
}, async (t) => {
  const body = "device revoked";
  const { edge, upstream } = await withEdge(t, (_request, response) => {
    response.statusCode = 500;
    response.end();
  });
  upstream.server.on("upgrade", (_request, socket) => {
    socket.end(
      `HTTP/1.1 401 Unauthorized\r\nContent-Length: ${Buffer.byteLength(body)}\r\nContent-Type: text/plain\r\nx-rakazo-device-revoked: true\r\nConnection: close\r\n\r\n${body}`,
    );
  });

  const result = await send(edge.port, {
    path: "/api/devices/connect",
    headers: {
      Connection: "Upgrade",
      Upgrade: "websocket",
      "Sec-WebSocket-Key": "dGhlIHNhbXBsZSBub25jZQ==",
      "Sec-WebSocket-Version": "13",
    },
  });

  assert.equal(result.status, 401);
  assert.equal(result.headers["x-rakazo-device-revoked"], "true");
  assert.equal(result.body.toString(), body);
});

test("slow upstream headers end when the client disconnects", {
  skip,
  timeout: 20_000,
}, async (t) => {
  const seen = deferred();
  const gone = deferred();
  const { edge } = await withEdge(t, (request) => {
    seen.resolve();
    request.socket.on("close", () => gone.resolve());
    // Never respond.
  });

  const request = http.request({
    host: "127.0.0.1",
    port: edge.port,
    path: "/slow-headers",
    headers: { Connection: "close" },
  });
  request.on("error", () => {});
  request.end();

  await withTimeout(seen.promise, 10_000, "upstream request");
  request.destroy();
  await withTimeout(gone.promise, 10_000, "upstream cancellation");
});

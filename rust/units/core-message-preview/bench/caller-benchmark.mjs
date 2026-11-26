import { writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { isDeepStrictEqual } from "node:util";

const { normalizeBotMessages, previewMessageText } = await import(
  new URL("../../../../packages/core/src/messages/preview-message-bridge.ts", import.meta.url).href
);

const rust = createRequire(import.meta.url)("../index.cjs");
const labels = { photo: "Photo", attachment: "Attachment", message: "Message" };
const outIndex = process.argv.indexOf("--out");
const out = outIndex === -1 ? undefined : process.argv[outIndex + 1];

const projectBlock = (block) => {
  const projected = { kind: block.kind };
  for (const key of [
    "text",
    "input",
    "approvalEffectId",
    "instructionUpdate",
    "artifactId",
    "mimeType",
    "name",
  ]) {
    if (key in block) projected[key] = block[key];
  }
  return projected;
};

const projectMessage = (message) => ({
  role: message.role,
  blocks: message.blocks.map(projectBlock),
});

const rounds = 4;
const minMs = 150;
let sink;
const measure = (run) => {
  let calls = 0;
  const start = performance.now();
  do {
    sink = run();
    calls += 1;
  } while (performance.now() - start < minMs);
  return ((performance.now() - start) * 1e6) / calls;
};

const timeBoth = (typescript, rustCall) => {
  for (let warm = 0; warm < 25; warm++) {
    sink = typescript();
    sink = rustCall();
  }
  const ts = [];
  const rs = [];
  for (let round = 0; round < rounds; round++) {
    if (round % 2 === 0) {
      ts.push(measure(typescript));
      rs.push(measure(rustCall));
    } else {
      rs.push(measure(rustCall));
      ts.push(measure(typescript));
    }
  }
  const typescriptNs = Math.min(...ts);
  const rustNs = Math.min(...rs);
  return {
    typescriptNsPerCall: typescriptNs,
    rustNsPerCall: rustNs,
    speedup: typescriptNs / rustNs,
  };
};

const message = (index) =>
  index % 4 === 0
    ? {
        role: "bot",
        blocks: [
          { kind: "text", text: `## Release ${index}\n\n**Ready** for review` },
          { kind: "text", text: "See [the notes](https://example.test/notes) and `run --fast`." },
        ],
        chart: { points: Array.from({ length: 1_000 }, (_, point) => point) },
      }
    : index % 4 === 1
      ? {
          role: "user",
          blocks: [
            { kind: "text", text: `Literal **text** ${index}` },
            { kind: "channel_message", text: "Channel context" },
          ],
        }
      : index % 4 === 2
        ? {
            role: "bot",
            blocks: [{ kind: "ask", text: `Which release ${index}?`, status: "pending" }],
          }
        : {
            role: "user",
            blocks: [
              {
                kind: "file",
                artifactId: `doc-${index}`,
                mimeType: "application/pdf",
                name: `notes-${index}.pdf`,
                size: 12,
              },
            ],
          };

const messages = (count) => Array.from({ length: count }, (_, index) => message(index));
const results = [];

for (const count of [1, 6, 20, 100]) {
  const full = messages(count);
  const projected = full.map(projectMessage);
  const expected = normalizeBotMessages(projected, labels);
  const actual = rust.normalizeBotMessages(projected, labels);
  if (!isDeepStrictEqual(expected, actual)) {
    throw new Error(`normalizeBotMessages differs at ${count} messages`);
  }
  results.push({
    operation: "normalizeBotMessages",
    messages: count,
    ...timeBoth(
      () => normalizeBotMessages(full.map(projectMessage), labels),
      () => rust.normalizeBotMessages(full.map(projectMessage), labels),
    ),
  });
}

const single = message(0);
const singleProjected = projectMessage(single);
if (
  !isDeepStrictEqual(
    previewMessageText(singleProjected, labels),
    rust.previewMessageText(singleProjected, labels),
  )
) {
  throw new Error("previewMessageText differs");
}
results.push({
  operation: "previewMessageText",
  messages: 1,
  ...timeBoth(
    () => previewMessageText(projectMessage(single), labels),
    () => rust.previewMessageText(projectMessage(single), labels),
  ),
});

if (sink === undefined) throw new Error("benchmark produced no result");
const slowest = Math.min(...results.map((result) => result.speedup));
const verdict =
  slowest >= 1
    ? "The compact bridge matches or beats TypeScript; integration still needs caller review."
    : "Keep the crates disabled. Projection and bridge overhead still make the Rust call slower than TypeScript.";

const report = {
  command: "node --import=tsx rust/units/core-message-preview/bench/caller-benchmark.mjs",
  method:
    "Four alternating 150 ms rounds per side after warmup; compact preview projection, wasm bridge and encoding included; synthetic mixed bot/user messages.",
  results,
  verdict,
};
const text = `${JSON.stringify(report, null, 2)}\n`;
if (out) writeFileSync(out, text);
else process.stdout.write(text);

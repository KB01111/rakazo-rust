// Rejects body buffering in the edge's forwarding module. The proxy must hand bodies from one
// HTTP engine to the other, never collect, aggregate, decode, or reserialize them.
const BUFFERING = [
  { name: "collect", pattern: /\bcollect\s*\(/g },
  { name: "to_bytes", pattern: /\bto_bytes\s*\(/g },
  { name: "aggregate", pattern: /\baggregate\s*\(/g },
  { name: "serde_json", pattern: /\bserde_json\b/g },
  { name: "read_to_end", pattern: /\bread_to_end\s*\(/g },
  { name: "BytesMut", pattern: /\bBytesMut\b/g },
  { name: "Vec<u8>", pattern: /\bVec\s*<\s*u8\s*>/g },
];

/** Returns one description per buffering construct found outside line comments. */
export function bodyBufferingHits(source) {
  const code = source
    .split("\n")
    .map((line) => line.replace(/\/\/.*$/, ""))
    .join("\n");
  const hits = [];
  for (const { name, pattern } of BUFFERING) {
    for (const match of code.matchAll(pattern)) {
      const line = code.slice(0, match.index).split("\n").length;
      hits.push(`${name} at line ${line}`);
    }
  }
  return hits;
}

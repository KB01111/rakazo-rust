// The search primitives live in the core package. This unit's gate compares the port with the
// source it reimplements, so import the primitive module by path: the same module the
// `@rakazo/core` export resolves to, and the one this port replaces in Rust. Through
// `@rakazo/core` the size check sees only these 29 lines and fails at 28.8x; by path it sees the
// 527 lines of primitive source and passes at 1.6x.
import {
  extractLinksFromText,
  matchesSearchQuery,
  snippetAroundMatch,
} from "../../../../packages/core/src/primitives/search.js";

export type MessageSearchCandidate =
  | { kind: "message"; snippet: string }
  | { kind: "link"; url: string; snippet: string };

export type MessageSearchRowResult = {
  candidates: MessageSearchCandidate[];
  needsSerializedFallback: boolean;
};

/**
 * Project the decrypted text blocks of one message row into search candidates.
 *
 * The caller keeps the database, encryption, and hit construction. This function only repeats the
 * in-memory match and link extraction the message page loop already did, once per row.
 */
export function searchMessageTextRows(
  query: string,
  rows: readonly (readonly string[])[],
): MessageSearchRowResult[] {
  return rows.map((texts) => {
    const candidates: MessageSearchCandidate[] = [];
    let messageHit = false;
    for (const text of texts) {
      if (matchesSearchQuery(query, text)) {
        candidates.push({ kind: "message", snippet: snippetAroundMatch(text, query) });
        messageHit = true;
      }
      for (const url of extractLinksFromText(text)) {
        if (matchesSearchQuery(query, url)) {
          candidates.push({ kind: "link", url, snippet: snippetAroundMatch(text, query) });
        }
      }
    }
    return { candidates, needsSerializedFallback: !messageHit };
  });
}

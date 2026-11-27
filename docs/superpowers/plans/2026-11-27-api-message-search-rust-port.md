# API message-search projection Rust port

## Goal

Port the per-message text-search projection used by `querySpaceSearch` into a Rust Wasm unit with exact TypeScript parity, one compact typed call per database page, and a caller-level benchmark. Keep the Rust path disabled until API Wasm packaging and the benchmark gates pass.

## Global constraints

- Production TypeScript behavior and public RPC shapes must not change.
- PostgreSQL, Prisma, RLS, authorization, decryption, deduplication, and `SearchHit` construction stay in TypeScript.
- Rust receives already-decrypted text only.
- No enable/disable, no kill switch activation, no API build change in this unit.
- Use Rust 1.100.0, edition 2024, no unsafe, no `unwrap`/`expect`/`panic!` on reachable errors.
- Every behavior change starts with a failing test.
- Synthetic data only; no machine-specific paths in committed files.
- Run the repository's Biome formatter on TypeScript, not Prettier.

## Files

- Modify `packages/core/src/primitives/search.ts` (the projection lives with the search primitives)
- Create `packages/core/src/primitives/search-message-rows.test.ts`
- Modify `apps/api/src/content/search.ts`
- Create `rust/units/api-message-search/` via `rust-anything bridge`
- Create `rust/units/api-message-search/bench/typed-wire-differential.mjs`
- Update `rust/MAP.md`, `rust/HANDOFF.md`, and this plan
- Update `docs/superpowers/specs/2026-11-26-rust-core-migration-design.md` only if a decision changes

## Task 1: TypeScript extraction and caller refactor

Add to `packages/core/src/primitives/search.ts`, where the search primitives already live, so the API can import it through `@rakazo/core`:

```ts
export type MessageSearchCandidate =
  | { kind: "message"; snippet: string }
  | { kind: "link"; url: string; snippet: string };

export type MessageSearchRowResult = {
  candidates: MessageSearchCandidate[];
  needsSerializedFallback: boolean;
};

export function searchMessageTextRows(
  query: string,
  rows: readonly (readonly string[])[],
): MessageSearchRowResult[];
```

Behavior, per row:

- Preserve row order and duplicates.
- For each text in order:
  - If `matchesSearchQuery(query, text)`, push `{ kind: "message", snippet: snippetAroundMatch(text, query) }`.
  - For each `extractLinksFromText(text)` result in order, if `matchesSearchQuery(query, url)`, push `{ kind: "link", url, snippet: snippetAroundMatch(text, query) }`.
- `needsSerializedFallback` is true when no text block produced a message candidate. Link candidates do not clear it.
- A true flag is conservative: the caller still runs the existing JSON check and only pushes a fallback hit when that check matches.
- Empty query and empty rows return empty candidate lists with the flag computed the same way.

Refactor only the message-page loop in `apps/api/src/content/search.ts:401-415`:

1. Call `storedMessageBlocks(row)` once.
2. Project each block with `kind === "text"` and `typeof text === "string"` to its text.
3. Call `searchMessageTextRows(query, projectedRows)` once per yielded page.
4. Reconstruct `SearchHit` objects with the existing destination, title, message ID, and sequence.
5. If `needsSerializedFallback`, run the existing `matchesSearchQuery(query, JSON.stringify(blocks))` check and push the existing fallback message hit.
6. Remove `pushMessageHits` if it has no other caller.

Tests in `packages/core/src/primitives/search-message-rows.test.ts` must cover:

- empty query and empty rows
- ordered duplicate rows and duplicate text blocks
- message before link candidates within a block
- `needsSerializedFallback` true with link hits
- bold links, escaped stars, code delimiters, IPv6, balanced parentheses and brackets, CJK punctuation, apostrophes, adjacent links
- Turkish `İ`, Greek sigma, astral characters, combining marks
- snippet boundaries at UTF-16 offsets
- 50,000 adjacent wrapped links using `expectLinearTime` from `@rakazo/contracts/test-timing`
- batch sizes 0, 1, 20, 100, 200

Commands:

```sh
rtk pnpm exec vitest run packages/core/src/primitives/search-message-rows.test.ts apps/api/src/content/search.test.ts
rtk pnpm --filter @rakazo/core check
rtk pnpm --filter @rakazo/api check
rtk pnpm exec biome check --write packages/core/src/primitives/search.ts packages/core/src/primitives/search-message-rows.test.ts apps/api/src/content/search.ts
```

## Task 2: Bridge and record

```sh
rtk rust-anything bridge <repo-root> packages/core/src/primitives/search.ts --kind wasm --out <repo-root>/rust/units/api-message-search --name api-message-search-rs --keep extractLinksFromText --keep matchesSearchQuery --keep escapeSearchWildcards --keep escapeJsonSearchWildcards --keep originalLowercaseOffset --keep snippetAroundMatch --keep searchHitThreadTarget --keep searchHitListKey --keep dedupeSearchHits
```

Set `root` to `../../..`. The unit exports only `searchMessageTextRows`; the other functions are recorded under `js_only` and stay in TypeScript. Add explicit inputs for the edge corpus above. Record core unit tests and API caller tests:

```sh
rtk node <repo-root>/node_modules/vitest/vitest.mjs run packages/core/src/primitives/search-message-rows.test.ts apps/api/src/content/search.test.ts
```

Use the absolute Vitest and tsx loader because the bridge runs from a scratch directory. Keep the recorded test-derived corpus; do not replace it with only explicit inputs. Document the combined-input workflow in `rust/HANDOFF.md`.

## Task 3: Rust JSON port and proof

Implement `src/port.rs` only. Use a shared internal search module that operates on UTF-16 units. Do not use Rust byte lengths as JavaScript lengths.

Required semantics:

- JavaScript whitespace for query trim and word starts, including U+FEFF.
- Whole-string `to_lowercase`; never combine context-free `char::to_lowercase` output for matching.
- UTF-16 code-unit matching and offsets.
- Reject unpaired surrogates in the typed fast path and fall back to TypeScript; the JSON oracle may use the existing marker codec.
- Reproduce `URL_PATTERN`, `URL_START`, trailing punctuation, bold-wrapper, bracket/parenthesis balancing, and first-occurrence deduplication.
- `needsSerializedFallback` is `!messageHit`, even with link hits.
- Exact JS error behavior for malformed JSON-shaped inputs.

Prove:

```sh
RUSTUP_TOOLCHAIN=1.100.0 rtk rust-anything build <repo-root>/rust/units/api-message-search
RUSTUP_TOOLCHAIN=1.100.0 rtk rust-anything diff <repo-root>/rust/units/api-message-search
RUSTUP_TOOLCHAIN=1.100.0 rtk rust-anything gate <repo-root>/rust/units/api-message-search
```

Run fresh MCP fuzz and keep the seed. `diff` must be N/N and `gate` 15/15.

## Task 4: Typed binary fast path

In user-owned `src/port.rs`, add a nested `pub mod typed_wire` with a distinct Wasm export:

```rust
#[wasm_bindgen(js_name = "searchMessageTextRowsTyped")]
pub fn search_message_text_rows_typed(input: &[u8]) -> Result<Vec<u8>, JsError>;
```

It must survive `refresh`. Do not reuse a generated JS name.

Input, little-endian:

```text
u32 query_units
u32 row_count
for each row:
  u32 text_count
  for each text:
    u32 unit_count
    unit_count * u16
```

Output:

```text
u32 row_count
for each row:
  u32 candidate_count
  for each candidate:
    u8 kind (0 message, 1 link)
    if link: u32 url_units, url_units * u16
    u32 snippet_units, snippet_units * u16
  u8 needs_serialized_fallback
```

Reject malformed lengths and unpaired surrogates with an error; the caller falls back to TypeScript. Add a hand-owned `typed.cjs` that loads the built `pkg` and exposes a `Uint8Array -> Uint8Array` call.

Create `bench/typed-wire-differential.mjs` that compares the typed export against the TypeScript module over the same corpus and benchmarks the complete path at 0, 1, 20, 100, and 200 rows. Save evidence under `report/`.

The typed export is outside `record`/`diff`/`gate`; its separate differential test is required.

## Task 5: Checkpoint

- Both crates remain disabled. No production import of the Wasm crate.
- Run focused Vitest, API typecheck, `pnpm checks`, `git diff --check`.
- Update `rust/MAP.md`, `rust/HANDOFF.md`, this plan, and reports with exact counts, seeds, benchmark ratios, and the packaging blocker.
- Commit with a public-safe message. Return commit SHA, test evidence, and concerns.

## Execution record (2026-11-27)

Status: complete. Crate `rust/units/api-message-search` stays disabled and `apps/api` packaging is unchanged.

- Task 1: `searchMessageTextRows` and its types added to `packages/core/src/primitives/search.ts`; its 24 tests live in `packages/core/src/primitives/search-message-rows.test.ts`. The API imports it through `@rakazo/core`, and the message-page loop calls it once per page. Two caller-level tests in `apps/api/src/content/search.test.ts` assert a full link hit and the serialized fallback hit after candidates. Focused Vitest 42/42 passed; core and API typechecks passed.
- Task 2: `root` set to `../../..`; the bridge unit is `packages/core/src/primitives/search.ts` and only `searchMessageTextRows` is ported; the other exports are `js_only`. 315 recorded cases (226 generated plus traps, 37 test-derived, 52 explicit), 17 of them errors, all match. `test-inputs.jsonl`, `inputs.jsonl` and `record-inputs.jsonl` are kept; the combined-input workflow is in `rust/HANDOFF.md`.
- Task 3: `src/search.rs` operates on UTF-16 units; `src/port.rs` is the JSON oracle. Malformed non-text values reproduce the TypeScript messages exactly, including `[[null]]` and `[[{"$undefined":true}]]` (`matchAll` property access) and empty queries with `[[5]]` or `[[{}]]` (`text.matchAll is not a function or its return value is not iterable`). `diff` 315/315, `gate` passed all 15 checks, fresh MCP fuzz 1,161/1,161 with seed `664917055`.
- Task 4: `typed_wire` and the hand-owned `typed.cjs` added; `bench/typed-wire-differential.mjs` matches 83 corpus cases, rejects truncated input and unpaired surrogates, and records complete-path speedups of 0.06x (0 rows), 0.19x (1), 0.77x (20), 0.72x (100) and 0.80x (200) in `report/typed-wire-differential.json`. The recorded-call benchmark is about 12x slower.
- Task 5: focused Vitest 42/42, core and API typechecks, `pnpm checks` 159/159, `git diff --check` clean.
- Boundary: the gate sees the core search source and its markdown import, 836 lines of Rust for 522 lines of TypeScript/JavaScript (1.6x). The API import goes through `@rakazo/core`; there is no cross-package relative import and no allowlist entry.
- Concern: the typed path is still slower than TypeScript at 200 rows, so the crate must not be enabled. The API has no Wasm packaging or loader; adding one is a separate reviewed change.
- Review follow-up: the first review fixed malformed-input parity and caller coverage; a scoped re-review rejected the relative-import workaround, and this record reflects moving the unit into core and removing the allowlist entry.

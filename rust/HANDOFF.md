# Rust Migration Handoff

Updated: 2026-11-27

## Current state

- Approach: Rust core plus compatibility islands.
- First milestone: Linux API/worker, web, and Windows desktop; macOS/mobile later.
- Production fallback: unchanged. No TypeScript source was enabled or rewritten.
- Whole-app front door: not scaffolded; a reproducible local API/database recording harness is still required.
- First unit: `rust/units/contracts-text` is correctness-proven but performance-held.
- Second unit: `rust/units/core-message-preview` is correctness-proven but performance-held.
- Preview batch: `normalizeBotMessages` is correctness-proven through a compact bridge DTO but performance-held at production batch sizes; no renderer integration exists.
- Third unit: `rust/units/api-message-search` is correctness-proven through a typed binary page call. Every measured caller batch is still slower than TypeScript, so the crate stays disabled and API packaging is unchanged.

## First-unit evidence

- Ported exports: `linkLabel`, `droppedTableHtmlText`, `decodeHtmlEntities`, `trimEndChars`, `trimStartChars`.
- TypeScript-only: `httpUrl`; it is absent from crate metadata, bindings, port, tests and recordings.
- Recorded cases: 1,323/1,323 match, including 65 calls captured from the focused TypeScript tests.
- Fresh differential cases: 2,184/2,184 match, seed `912591266`.
- `rust-anything gate`: passed all 15 checks.
- Repository checks: 159/159 passed.
- Benchmark: overall 0.16x across the wasm bridge. `linkLabel` is 10.15x faster; the four small string helpers are slower.
- Activation: none. Do not enable this crate by itself.

## Second-unit evidence

- Bridge module: `packages/core/src/messages/preview-message-bridge.ts`; the public preview API is unchanged and the DTO carries only fields used by preview or attachment classification.
- Recorded cases: 1,038/1,038 match, including 374 test-derived inputs and explicit UTF-16/parser regressions.
- Fresh differential cases: 1,410/1,410 match, seed `208829818`.
- `rust-anything gate`: passed all 15 checks; 22 native tests passed.
- Focused TypeScript tests: 523/523 passed; core typecheck passed.
- Repository checks: 159/159 passed.
- Benchmark: `plainTextFromMarkdown` 1.79x faster; `previewMessageText` 0.23x; `normalizeBotMessages` 0.19x; overall 0.42x.
- Activation: none. The preview aggregate is too small to ship across wasm by itself.

## Preview-batch evidence

- Recorded cases: 1,038/1,038 match; fresh differential cases: 1,410/1,410 match, seed `208829818`.
- `rust-anything gate`: passed all 15 checks; 22 native tests passed.
- Caller benchmark: `normalizeBotMessages` 1.33x at 1 message, 1.03x at 6, 0.84x at 20 and 0.65x at 100; `previewMessageText` 1.35x at one message. Projection, bridge and encoding are included.
- Focused TypeScript tests: 523/523 passed; core typecheck passed; repository checks 159/159 passed.
- Activation: none. Larger batches remain slower, so do not integrate this batch into web or mobile rendering.

## API message-search evidence

- Unit: `apps/api/src/content/search-message-rows.ts`; the message-page loop in `apps/api/src/content/search.ts` calls it once per yielded page.
- Recorded cases: 303/303 match, including 37 test-derived calls and 52 explicit edge inputs; 17 recorded error cases.
- Fresh differential cases: 1,160/1,160 match, seed `56239751`.
- `rust-anything gate`: passed all 15 checks; 13 tracked Rust tests with 27 assertions.
- Typed binary export: `searchMessageTextRowsTyped` in `src/port.rs` under `typed_wire`, loaded by the hand-owned `typed.cjs`; it is outside `record`/`diff`/`gate`.
- Typed differential: 83 valid corpus cases match and the malformed cases are rejected. Complete-path speedup is 0.05x at 0 rows, 0.24x at 1, 0.59x at 20, 0.78x at 100 and 0.79x at 200; evidence in `report/typed-wire-differential.json`.
- Focused TypeScript tests: 40/40 passed; API typecheck passed; repository checks 159/159 passed.
- Activation: none. No API Wasm packaging change; the TypeScript caller remains authoritative.

## Important implementation details

- `httpUrl` is TypeScript-only. Only the five recorded contracts-text exports may be claimed as ported.
- `droppedTableHtmlText` returns JSON `null`, not `undefined`.
- Trim bridges preserve raw UTF-16 code units, including lone surrogates; the public TypeScript behavior is unchanged.
- The preview bridge escapes lone surrogates reversibly with no finite sentinel capacity and never falls back to lossy conversion.
- `port.rs` is the public port surface and delegates to focused modules, each below 1,000 lines.
- rust-anything invokes Cargo from a scratch directory, so commands that build or gate must set `RUSTUP_TOOLCHAIN=1.100.0` or they miss the repository toolchain file. On Windows, pass the crate path as an absolute path.
- Node-based diff/fuzz/bench/gate commands use the repository-local tsx loader: `--node-arg=--import=file://<repo-root>/node_modules/tsx/dist/loader.mjs`.
- `record` accepts one `--inputs` file. Concatenate `test-inputs.jsonl` with the explicit regression inputs for a recording run, then restore `test-inputs.jsonl` because `record --from-tests` rewrites that cache from the current test run.
- The generated shadows import the originals through package exports. `scripts/checks/rust-shadow-imports.test.mjs` rejects regenerated relative cross-package imports.
- `api-message-search` combines inputs as follows: `record --from-tests` writes `test-inputs.jsonl`; concatenate it with the explicit `inputs.jsonl` into `record-inputs.jsonl`, then run `record --inputs record-inputs.jsonl`. The last step keeps the test-derived cache intact; do not delete it.
- The API unit reimplements `matchesSearchQuery`, `snippetAroundMatch` and `extractLinksFromText` on UTF-16 units, so `apps/api/src/content/search-message-rows.ts` imports the primitive module by path instead of through `@rakazo/core`. That is what the size gate measures: through `@rakazo/core` the crate gate fails only the size check at 836 lines of Rust for 29 lines of TypeScript/JavaScript (28.8x); through the path it counts the 527 lines of primitive source the port replaces and passes at 1.6x. The deliberate relative import is listed in `scripts/checks/import-boundaries.allowlist.json`; remove it only together with a unit-boundary change that makes the primitive source visible to the gate.
- `typed.cjs` is hand-owned and survives `refresh`; `typed_wire` lives in user-owned `port.rs`. The typed export is not part of `record`/`diff`/`gate`; run `node --import=tsx rust/units/api-message-search/bench/typed-wire-differential.mjs` for its differential and benchmark.
- API Wasm packaging is the blocker for a production call: `apps/api` has no Wasm build or loader, and adding one is a separate reviewed change. Until then both the JSON oracle and the typed path remain proof-only.

## Next unit

The API message-search projection proves a compact binary boundary, but it is still slower than the TypeScript primitives at every measured page size. Do not port another JSON-shaped server projection or another tiny leaf for speed. The next unit needs a caller that does substantially more per crossing, or it should stay in TypeScript. Before any production call, decide whether the API should ship a Wasm module at all; that packaging change is separate from this proof crate. Keep all proof crates disabled until a caller-inclusive integration proves neutral or faster. Perform a read-only scope review and get user approval before bridging. Do not combine `markdown-plain.ts` and `message-quote.ts`: quote derivation needs a proven Rust CommonMark/GFM dependency and renderer-parity corpus.

## References

- Plan and claims: `rust/MAP.md`
- Decisions: `rust/DECISIONS.md`
- Rules: `rust/RULES.md`
- Glossary: `rust/GLOSSARY.md`
- Design: `docs/superpowers/specs/2026-11-26-rust-core-migration-design.md`
- First-unit plan: `docs/superpowers/plans/2026-11-26-contracts-text-rust-port.md`
- Second-unit plan: `docs/superpowers/plans/2026-11-26-preview-message-text-rust-port.md`
- Preview-batch plan: `docs/superpowers/plans/2026-11-26-preview-batch-rust-port.md`
- API message-search plan: `docs/superpowers/plans/2026-11-27-api-message-search-rust-port.md`
- Research: `rust/research/`
- Crates: `rust/units/contracts-text/`, `rust/units/core-message-preview/`, `rust/units/api-message-search/`

Load the `rust-anything` skill and read `whole-app.md` before continuing.

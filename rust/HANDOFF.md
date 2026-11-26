# Rust Migration Handoff

Updated: 2026-11-26

## Current state

- Approach: Rust core plus compatibility islands.
- First milestone: Linux API/worker, web, and Windows desktop; macOS/mobile later.
- Production fallback: unchanged. No TypeScript source was enabled or rewritten.
- Whole-app front door: not scaffolded; a reproducible local API/database recording harness is still required.
- First unit: `rust/units/contracts-text` is correctness-proven but performance-held.
- Second unit: `rust/units/core-message-preview` is correctness-proven but performance-held.
- Preview batch: `normalizeBotMessages` is correctness-proven but performance-held; no renderer integration exists.

## First-unit evidence

- Recorded cases: 1,505/1,505 match.
- Fresh differential cases: 974/974 match, seed `437734048`.
- `rust-anything gate`: passed.
- Repository checks: 158/158 passed.
- Benchmark: 2.7x slower overall across the wasm bridge. `httpUrl` and `linkLabel` are faster; the four small string helpers are slower.
- Activation: none. Do not enable this crate by itself.

## Second-unit evidence

- Recorded cases: 807/807 match.
- Fresh differential cases: 900/900 match, seed `661295116`.
- `rust-anything gate`: passed all 15 checks.
- Focused TypeScript tests: 230/230 passed; core typecheck passed.
- Repository checks: 158/158 passed.
- Benchmark: `plainTextFromMarkdown` 2.06x faster; `previewMessageText` 0.37x; overall 0.87x.
- Activation: none. The preview aggregate is too small to ship across wasm by itself.

## Preview-batch evidence

- Recorded cases: 1,029/1,029 match; fresh differential cases: 1,394/1,394 match, seed `846982861`.
- `rust-anything gate`: passed all 15 checks; 17 native tests passed.
- Benchmark: 0.37x at 6 messages, 0.41x at 20, and 0.41x at 100. The standard report measures the batch at 0.41x.
- Focused TypeScript tests: 234/234 passed; core typecheck passed; repository checks 158/158 passed.
- Activation: none. JSON/bridge overhead exceeds the saved Markdown work, so do not integrate this batch into web or mobile rendering.

## Important implementation details

- `httpUrl` returns an empty object for a valid URL because that is how the recording represents a `URL`; invalid input returns rust-anything's `$undefined` marker.
- `droppedTableHtmlText` returns JSON `null`, not `undefined`.
- Trim functions return structured UTF-16 markers when JavaScript would produce a lone surrogate.
- rust-anything invokes Cargo from a scratch directory, so commands that build or gate must set `RUSTUP_TOOLCHAIN=1.100.0` or they miss the repository toolchain file.
- Node-based diff/fuzz/bench/gate commands use the repository-local tsx loader: `--node-arg=--import=file://<repo-root>/node_modules/tsx/dist/loader.mjs`.
- The generated shadow's `/* eslint-disable */` line was removed because the repository's Biome ratchet rejects it. Regeneration may add it back; remove it again before checks.

## Next unit

Do not port another tiny leaf, single-message preview, or JSON-heavy preview batch for speed. The approved preview aggregate and its 6/20/100-message batch are correct but still slower once wasm and JSON crossing costs are included. The next unit must either use a compact binary/projection boundary or include a larger server-side caller loop where one crossing replaces substantial orchestration. Perform a read-only scope review and get user approval before bridging. Do not combine `markdown-plain.ts` and `message-quote.ts`: quote derivation needs a proven Rust CommonMark/GFM dependency and renderer-parity corpus. Keep all proof crates disabled until a caller-inclusive integration proves neutral or faster.

## References

- Plan and claims: `rust/MAP.md`
- Decisions: `rust/DECISIONS.md`
- Rules: `rust/RULES.md`
- Glossary: `rust/GLOSSARY.md`
- Design: `docs/superpowers/specs/2026-11-26-rust-core-migration-design.md`
- First-unit plan: `docs/superpowers/plans/2026-11-26-contracts-text-rust-port.md`
- Second-unit plan: `docs/superpowers/plans/2026-11-26-preview-message-text-rust-port.md`
- Preview-batch plan: `docs/superpowers/plans/2026-11-26-preview-batch-rust-port.md`
- Research: `rust/research/`
- Crates: `rust/units/contracts-text/`, `rust/units/core-message-preview/`

Load the `rust-anything` skill and read `whole-app.md` before continuing.

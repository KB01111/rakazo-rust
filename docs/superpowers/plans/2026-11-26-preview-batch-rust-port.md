# Preview Batch Rust Port Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [x]`) syntax for tracking.

**Goal:** Add a caller-inclusive `normalizeBotMessages` batch to the existing preview unit and prove that one wasm crossing can compute ordered per-message preview text and attachment metadata without changing behavior or making the batch slower than TypeScript.

**Architecture:** Extend `packages/core/src/messages/preview-message-text.ts` with a behavior-preserving plural aggregate. Extend the existing `rust/units/core-message-preview` wasm crate so the batch reuses the already-proved Markdown and single-message preview implementations. Keep the crate disabled and keep production callers on TypeScript until a browser-only caller benchmark and integration gate pass.

**Tech Stack:** TypeScript, Vitest, Biome, rust-anything, Rust 1.100.0 edition 2024, wasm-bindgen, serde_json, regex.

## Global Constraints

- Preserve all public and persisted contracts from `rust/DECISIONS.md`; this unit adds a new internal API and changes no existing result.
- Match JavaScript UTF-16, property-access, error, ordering, attachment, delivery, and localization behavior exactly.
- Process batch inputs sequentially in input order and return one result per input, including duplicates.
- Compute preview text and attachment metadata independently, matching current `previewMessageText` and `replyAttachment` callers.
- Project only preview-relevant fields at future integration boundaries; never serialize large app payloads or sealed values merely to derive a preview.
- Do not enable generated Rust bindings or alter production rendering until build, diff, fuzz, benchmark, shadow, and gate pass.
- Singleton composer/send paths remain TypeScript unless a measured caller-inclusive benchmark proves otherwise.
- Use synthetic test data only.

---

### Task 1: Specify and test the TypeScript batch contract

**Files:**
- Modify: `packages/core/src/messages/message-replies.test.ts`
- Modify: `packages/core/src/messages/message-replies.ts`
- Modify: `packages/core/src/messages/preview-message-text.ts`

**Interfaces:**
- Produces: `normalizeBotMessages(messages, labels): BotMessagePreview[]`
- Produces: `BotMessagePreview = { text: string; attachment?: ReplyPreview["attachment"] }`

- [x] Add failing tests for empty input, ordered duplicate results, text plus attachment metadata, first-image preference, file-size stripping, and delivery text hiding with independent attachment metadata.
- [x] Run `rtk pnpm exec vitest run packages/core/src/messages/message-replies.test.ts` and confirm the new tests fail because `normalizeBotMessages` is missing.
- [x] Implement `normalizeBotMessages` as a sequential map over `previewMessageText` and `replyAttachment`.
- [x] Re-export it from `message-replies.ts` so the public core surface is covered.
- [x] Run the focused test and `rtk pnpm --filter @rakazo/core check`; confirm green.
- [x] Run `rtk pnpm exec biome check --write packages/core/src/messages/preview-message-text.ts packages/core/src/messages/message-replies.ts packages/core/src/messages/message-replies.test.ts`.

### Task 2: Refresh the bridge and record batch behavior

**Files:**
- Modify: `rust/units/core-message-preview/rust-anything.json` (generated)
- Modify: `rust/units/core-message-preview/src/lib.rs` (generated)
- Modify: `rust/units/core-message-preview/index.cjs` (generated)
- Modify: `rust/units/core-message-preview/src/js.rs` (generated)
- Modify: `rust/units/core-message-preview/src/wire.rs` (generated)
- Create: `rust/units/core-message-preview/batch-inputs.jsonl`
- Modify: `rust/units/core-message-preview/cases.jsonl` (recorded)

**Interfaces:**
- Consumes: `normalizeBotMessages(messages, labels)`
- Produces: generated `normalize_bot_messages(Value, Value) -> Result<Value, String>` binding

- [x] Run `rust-anything refresh` for the crate and confirm the new export appears in generated bindings.
- [x] Add explicit batch inputs covering sizes 0, 1, 6, 20, and 100; bot/user Markdown; asks; channel messages; image/file precedence; delivery blocks; Unicode; duplicates; and malformed runtime inputs.
- [x] Record generated cases, explicit inputs, and existing focused tests using the absolute Node/Vitest loader commands documented in `rust/HANDOFF.md`.
- [x] Confirm recording completes with zero capture errors and includes `normalizeBotMessages` cases.

### Task 3: Port the batch with RED-first Rust tests

**Files:**
- Modify: `rust/units/core-message-preview/src/port.rs`

**Interfaces:**
- Consumes: existing `preview_message_text` and a private `reply_attachment` helper
- Produces: `normalize_bot_messages(messages: Value, labels: Value) -> Result<Value, String>`

- [x] Add inline Rust tests for empty batches, order and duplicates, independent text/attachment results, first-image preference, delivery behavior, UTF-16 output, and first-error ordering.
- [x] Run native `cargo test` and confirm the new tests fail on the generated stub.
- [x] Extract a private `reply_attachment` helper from the existing single-message fallback without changing its behavior.
- [x] Implement `normalize_bot_messages` by sequentially calling `preview_message_text` and `reply_attachment`, omitting absent attachment values exactly as the TypeScript API does.
- [x] Run native `cargo test`; confirm all tests pass.

### Task 4: Prove differential equivalence

**Files:**
- Modify: `rust/units/core-message-preview/src/port.rs`
- Modify: `rust/units/core-message-preview/cases.jsonl` only by recording, never by hand-editing expected results

- [x] Build wasm with `RUSTUP_TOOLCHAIN=1.100.0` and the absolute `tsx` loader.
- [x] Run `rust-anything diff` and require every recorded case to match.
- [x] Run fresh differential fuzzing with at least 500 cases per export and retain the reported seed.
- [x] Fix every mismatch in Rust; never weaken or rewrite recordings.
- [x] Re-run native tests, wasm build, full diff, and fuzz after the final fix.

### Task 5: Benchmark the caller-inclusive batch

**Files:**
- Modify: `rust/units/core-message-preview/report/REPORT.md` (generated)
- Modify: `rust/units/core-message-preview/report/card.svg` (generated)

- [x] Benchmark `normalizeBotMessages` at batch sizes 6, 20, and 100 with representative bot Markdown, user text, asks, and attachments.
- [x] Benchmark the existing singleton exports as a regression check.
- [x] Include bridge and JSON/projection costs; record the complete caller-level verdict.
- [x] If the batch is slower, stop before integration, keep the crate disabled, and report the measured boundary rather than enabling it.

### Task 6: Shadow, gate, and checkpoint

**Files:**
- Modify: `rust/units/core-message-preview/shadow/core-message-preview.shadow.ts` (generated)
- Modify: `rust/MAP.md`
- Modify: `rust/HANDOFF.md`
- Modify: `docs/superpowers/plans/2026-11-26-preview-batch-rust-port.md`

- [x] Generate the shadow and remove only the repository-incompatible generated `/* eslint-disable */` line if present.
- [x] Run `rust-anything gate` and require every check to pass.
- [x] Run focused Vitest, core typecheck, `pnpm checks`, and `git diff --check`.
- [x] Update the map and handoff with diff/fuzz/bench/gate evidence and the next approved integration decision.
- [x] Do not enable the crate. Report results and wait for user go-ahead before the next unit or production caller integration.

## Execution result

- TypeScript contract: four RED-first tests added, then 42/42 reply tests and 234/234 focused message tests passed; core typecheck passed.
- Recording: 1,029 cases, including 217 `normalizeBotMessages` cases and 148 expected JavaScript error results; test capture passed.
- Differential proof: 1,029/1,029 recorded cases and 1,394/1,394 fresh cases passed, seed `846982861`.
- Gate: passed all 15 checks; 17 native Rust tests passed; clippy and fmt clean.
- Performance: the standard report measured `normalizeBotMessages` at 0.41x. The caller-level benchmark measured 0.37x at 6 messages, 0.41x at 20, and 0.41x at 100. JSON/bridge overhead dominates, so the batch remains disabled and no renderer integration was made.
- Repository checks: 158/158 passed; unrelated pnpm lockfile churn was restored.

## Checkpoint review fixes (2026-11-27)

- The bridge unit now points at `packages/core/src/messages/preview-message-bridge.ts`, whose explicit compact DTO carries only fields used by preview or attachment classification. Public `previewMessageText` and `normalizeBotMessages` behavior is unchanged.
- Lone surrogates use a reversible escape instead of a finite private-use sentinel; the recording covers an input that exhausts the old sentinel capacity.
- Empty-emphasis regexes no longer use multiline mode, and `maxSource` follows JavaScript number coercion for null, booleans, numeric strings, hex/binary/octal, whitespace, NaN and Infinity.
- `port.rs` is the public surface over focused modules, each below 1,000 lines.
- Fresh evidence: 1,038/1,038 recorded, including 374 test-derived inputs, and 1,410/1,410 fresh (seed `208829818`), gate 15/15 with 22 native tests, focused tests 523/523, core typecheck passed, repository checks 159/159.
- Caller benchmark (`bench/caller-benchmark.mjs`, projection and bridge included): 1.33x at 1 message, 1.03x at 6, 0.84x at 20, 0.65x at 100. The crate remains disabled.
- Underscore flanking now uses decoded UTF-16 units, so the reversible escape framing stays invisible to Unicode classification.
- Report: `report/REPORT.md`; caller results: `report/batch-benchmark.json`.

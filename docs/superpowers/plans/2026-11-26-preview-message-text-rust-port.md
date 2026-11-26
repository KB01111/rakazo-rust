# Preview Message Text Rust Port Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [x]`) syntax for tracking.

**Goal:** Port the caller-inclusive `previewMessageText` aggregate to Rust with one wasm crossing per message, recorded parity for the plain-Markdown pipeline and preview precedence, and no application-level performance regression.

**Architecture:** Extract the existing preview aggregate and its three helpers into `packages/core/src/messages/preview-message-text.ts` without changing the public `message-replies.ts` API. Bridge only `previewMessageText`; keep the helper exports in TypeScript. The Rust crate privately implements plain-Markdown conversion, delivery hiding, ask classification, excerpt compaction, and attachment precedence so callers cross wasm once.

**Tech Stack:** Rust 1.100.0, edition 2024, wasm-bindgen, serde_json, regex, unicode categories, Vitest, rust-anything.

## Global Constraints

- Preserve exact public behavior and the existing `message-replies.ts` export surface.
- Match JavaScript UTF-16 indexing, whitespace, case, regex, and error behavior.
- Keep delivery prompts hidden before any other preview rule.
- Project only preview-relevant block fields across the bridge; never serialize large chart/app payloads or sealed values.
- Preserve `undefined`, `null`, and empty-string distinctions where they reach callers.
- No `unsafe`, `unwrap`, `expect`, `panic!`, or `unimplemented!` on reachable error paths.
- Use synthetic data only.
- Do not enable the crate unless `diff`, fresh differential cases, `bench`, and `gate` meet ADR-015.

---

### Task 1: Extract the aggregate without behavior changes

**Files:**

- Create: `packages/core/src/messages/preview-message-text.ts`
- Modify: `packages/core/src/messages/message-replies.ts`

**Interfaces:**

- Consumes: existing `plainTextFromMarkdown`, `isQuestionAskBlock`, and `isDeliveryMessage`.
- Produces: the same `MAX_QUOTABLE_SOURCE_LENGTH`, `compactReplyExcerpt`, `replyAttachment`, and `previewMessageText` exports, re-exported from `message-replies.ts`.

- [x] **Step 1: Run the existing focused tests as the baseline**

Run: `rtk pnpm exec vitest run packages/core/src/messages/markdown-plain.test.ts packages/core/src/messages/message-replies.test.ts packages/core/src/messages/message-quote.test.ts packages/core/src/messages/routine-rows.test.ts`

Expected: 230 tests pass before extraction.

- [x] **Step 2: Move the four declarations into the new module**

Move `MAX_QUOTABLE_SOURCE_LENGTH`, `compactReplyExcerpt`, `replyAttachment`, and `previewMessageText` byte-for-byte in behavior. Add imports for `MessageBlock`, `ReplyPreview`, `plainTextFromMarkdown`, `isQuestionAskBlock`, and `isDeliveryMessage`.

- [x] **Step 3: Re-export the moved declarations from `message-replies.ts`**

Add:

```ts
export {
  MAX_QUOTABLE_SOURCE_LENGTH,
  compactReplyExcerpt,
  previewMessageText,
  replyAttachment,
} from "./preview-message-text.js";
```

Remove the moved declarations and now-unused imports from `message-replies.ts`.

- [x] **Step 4: Run the same focused tests**

Expected: the same 230 tests pass, proving the extraction preserved behavior.

- [x] **Step 5: Typecheck core**

Run: `rtk pnpm --filter @rakazo/core check`

Expected: no type errors.

### Task 2: Bridge only the aggregate

**Files:**

- Create: `rust/units/core-message-preview/` (generated)
- Create: `rust/units/core-message-preview/inputs.jsonl`

**Interfaces:**

- Consumes: `previewMessageText` and the existing `plainTextFromMarkdown` helper from `packages/core/src/messages/preview-message-text.ts`.
- Produces: a wasm crate that exports `previewMessageText` and `plainTextFromMarkdown` for characterization; `compactReplyExcerpt` and `replyAttachment` remain TypeScript-only.

- [x] **Step 1: Bridge the extracted module**

From the repository root, run:

```sh
rust-anything bridge . packages/core/src/messages/preview-message-text.ts --kind wasm --out rust/units/core-message-preview --name core-message-preview-rs --keep compactReplyExcerpt --keep replyAttachment
```

Expected: the generated crate exports `previewMessageText` and `plainTextFromMarkdown`.

- [x] **Step 2: Inspect the generated argument types**

Read `rust/units/core-message-preview/rust-anything.json`, `src/lib.rs`, and `src/port.rs`. If the generated `MessageBlock` input carries the full union, replace the bridge-facing TypeScript parameter with a local structural DTO containing only `kind`, `text`, `input`, `approvalEffectId`, `instructionUpdate`, `artifactId`, `mimeType`, and `name`, then rerun the focused tests and `refresh`.

- [x] **Step 3: Add explicit aggregate inputs**

Create `inputs.jsonl` cases for delivery hiding, bot Markdown, user literal Markdown, channel text, ordinary and protected asks, mixed-card precedence, image/file fallback, empty labels, Unicode, and long bounded source.

- [x] **Step 4: Record generated, explicit, and existing test cases**

Run through MCP `record` or CLI from the repository root with `--resolve-from .`, the repository-local tsx loader, and both `markdown-plain.test.ts` plus `message-replies.test.ts`. Use the absolute Node executable and Vitest module because rust-anything runs the test command from a scratch directory.

Expected: `cases.jsonl` includes generated traps, explicit aggregate cases, all existing test calls to `previewMessageText`, and the full plain-Markdown corpus.

### Task 3: Port the private plain-Markdown pipeline test-first

**Files:**

- Modify: `rust/units/core-message-preview/src/port.rs`
- Test: inline `#[cfg(test)]` module in `src/port.rs`

**Interfaces:**

- Consumes: recorded Markdown and aggregate cases.
- Produces: private `plain_text_from_markdown`, UTF-16 truncation, HTML stripping, code/escape/link protection, table flattening, emphasis removal, entity decoding, and whitespace collapse.

- [x] **Step 1: Add failing tests for source bounds and UTF-16 cuts**

Cover CRLF normalization, leading-whitespace bounds, astral-safe cuts, the 4,096-unit default, and the private-use payload marker.

- [x] **Step 2: Implement bounded source and UTF-16 helpers**

Port `boundedPreviewSource`, `textBoundary`, `truncatePlainText`, and payload stash/restore with bounded recursion and no recorded-value literals.

- [x] **Step 3: Add failing tests for code, escapes, links, HTML, tables, emphasis, and entities**

Use the existing `markdown-plain.test.ts` cases as the behavioral corpus, including adversarial linear-time cases and private-use marker traps.

- [x] **Step 4: Implement the pipeline in source order**

Port `takeFencedCode`, `takeInlineCode`, `takeEscapes`, `takeLinks`, `stripHtmlTags`, `flattenTableRows`, `stripUnderscoreEmphasis`, entity decoding, and final whitespace collapse. Use `fancy-regex` only if aported pattern needs lookaround or backreferences; otherwise use `regex` with explicit JavaScript-compatible character classes.

- [x] **Step 5: Run Rust tests**

Run: `rtk cargo test --manifest-path rust/units/core-message-preview/Cargo.toml`

Expected: all private pipeline tests pass.

### Task 4: Port preview precedence and classification

**Files:**

- Modify: `rust/units/core-message-preview/src/port.rs`
- Test: inline aggregate tests in `src/port.rs`

**Interfaces:**

- Consumes: the projected message DTO and labels.
- Produces: `preview_message_text` with exact delivery, text, channel, ask, attachment, and generic-label precedence.

- [x] **Step 1: Add failing aggregate tests**

Cover delivery hiding, bot vs user text, channel text, ordinary asks, secret/approval/instruction asks, text-before-ask-before-attachment, first image preference, file-name fallback, and localized labels.

- [x] **Step 2: Implement private classification and excerpt helpers**

Port `isDeliveryMessage`, `isQuestionAskBlock`, `compactReplyExcerpt`, and `replyAttachment` without additional wasm calls.

- [x] **Step 3: Implement `previewMessageText`**

Preserve the original order exactly: delivery label; joined channel/text; first qualifying ask excerpt; first image or file; generic message label.

- [x] **Step 4: Run Rust tests**

Expected: all pipeline and aggregate tests pass.

### Task 5: Prove the aggregate

**Files:**

- Modify: `rust/units/core-message-preview/src/port.rs` only when a recorded mismatch requires it.
- Create: generated build, diff, fuzz, bench, shadow, and gate evidence.

- [x] **Step 1: Refresh and build**

Run `rust-anything refresh`, then `rust-anything build` with `RUSTUP_TOOLCHAIN=1.100.0`.

Expected: the wasm package builds.

- [x] **Step 2: Replay recorded cases**

Run `rust-anything diff` with the absolute tsx loader.

Expected: every recorded case matches. Fix the Rust port, not the recording.

- [x] **Step 3: Run fresh differential cases**

Run `rust-anything fuzz --cases 200 --keep=mismatches` from the repository root with `--resolve-from .` and the repository-local tsx loader.

Expected: no unaccepted mismatch.

- [x] **Step 4: Benchmark real caller work**

Run `rust-anything bench` with the same resolver and loader. Include projection cost in the measured caller path if the bridge DTO is built in TypeScript.

Expected: follow the verdict. If the aggregate is still slower, keep it unenabled and report the measured boundary rather than weakening ADR-015.

- [x] **Step 5: Generate shadow support**

Run `rust-anything shadow`. Remove any generated `/* eslint-disable */` line before repository checks.

- [x] **Step 6: Run the definition-of-done gate**

Run `rust-anything gate` with `RUSTUP_TOOLCHAIN=1.100.0` and the absolute tsx loader.

Expected: every gate check passes.

### Task 6: Checkpoint

**Files:**

- Modify: `rust/MAP.md`
- Modify: `rust/HANDOFF.md`
- Modify: `rust/PORT_MAP.md` through `rust-anything map --write`

- [x] **Step 1: Record evidence and activation state**

Mark the aggregate done only if gate passes. Record diff, fuzz, benchmark, known differences, and whether it remains performance-held.

- [x] **Step 2: Run repository checks**

Run: `rtk pnpm checks`

Expected: all checks pass. Restore any unrelated lockfile change made by the local package-manager shim.

- [x] **Step 3: Update the handoff and wait for user approval**

Point to the next coherent unit or the whole-app recording/front-door harness. Do not enable the unit without explicit user approval.

## Execution result (2026-11-26)

- Recorded parity: 807/807 cases.
- Fresh differential parity: 900/900 cases, seed `661295116`.
- Rust tests: 12/12 passed.
- `rust-anything gate`: passed all 15 checks.
- Benchmark: `plainTextFromMarkdown` 2.06x faster; `previewMessageText` 0.37x; overall 0.87x.
- Focused TypeScript tests: 230/230 passed; `@rakazo/core` typecheck passed.
- Repository checks: 158/158 passed.
- Activation: none. The aggregate is correctness-proven but performance-held because one wasm/JSON crossing costs more than the preview work. The next unit must batch messages or include the caller loop.

## Checkpoint review fixes (2026-11-27)

- The crate is bridged through the compact `preview-message-bridge.ts` DTO; the public preview API is unchanged.
- Fresh evidence after re-recording: 1,038/1,038 recorded, including 374 test-derived inputs, and 1,410/1,410 fresh (seed `208829818`), gate 15/15 with 22 native tests, focused tests 523/523, core typecheck passed, repository checks 159/159.
- Bench: `plainTextFromMarkdown` 1.79x, `previewMessageText` 0.23x, `normalizeBotMessages` 0.19x; overall 0.42x. Remain disabled.
- Underscore flanking now decodes escape framing before Unicode classification; recorded cases cover lone surrogates and U+10FFFF before `_a_`.
- `port.rs` is split into focused modules under 1,000 lines each; parser and UTF-16 regressions are recorded.

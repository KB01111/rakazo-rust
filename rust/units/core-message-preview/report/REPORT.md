## `core-message-preview-rs` in Rust

| | |
| --- | --- |
| Unit | `packages/core/src/messages/preview-message-bridge.ts` (compact bridge over the public TypeScript preview) |
| Recorded cases matched | 1038 / 1038 |
| Fresh differential cases | 1410 / 1410, seed `208829818` |
| Gate | passed all 15 checks; 22 native Rust tests |
| Speedup, call included | 0.42x (geometric mean) |
| Fallback to the original | 0.0% (0 of 1038 cases) |
| Switched on | off |

| Function | Cases | Original per call | Rust per call | Speedup |
| --- | ---: | ---: | ---: | ---: |
| `plainTextFromMarkdown` | 569 | 381.2 µs | 212.8 µs | 1.79x |
| `previewMessageText` | 250 | 4.5 µs | 19.7 µs | 0.23x |
| `normalizeBotMessages` | 219 | 4.7 µs | 25.2 µs | 0.19x |

The caller benchmark in `bench/caller-benchmark.mjs` includes compact projection, the wasm bridge and encoding. Its latest results are in `report/batch-benchmark.json`: `normalizeBotMessages` is 1.33x faster at one message, 1.03x at 6, 0.84x at 20 and 0.65x at 100; `previewMessageText` is 1.35x faster at one message. Larger batches remain slower, so the crate stays disabled.

The recorded corpus includes generated cases, 374 test-derived inputs restored from `test-inputs.jsonl`, and explicit regressions for parser and UTF-16 behavior. The public TypeScript preview API is unchanged; the bridge DTO carries only `kind`, `text`, `input`, `approvalEffectId`, `instructionUpdate`, `artifactId`, `mimeType` and `name`.

## `core-message-preview-rs` in Rust

| | |
| --- | --- |
| Unit | `packages/core/src/messages/preview-message-bridge.ts` (compact bridge over the public TypeScript preview) |
| Recorded cases matched | 657 / 657 |
| Fresh differential cases | 1404 / 1404, seed `259121063` |
| Gate | passed all 15 checks; 21 native Rust tests |
| Speedup, call included | 0.45x (geometric mean), so the port is about 2.2x slower |
| Fallback to the original | 0.0% (0 of 657 cases) |
| Switched on | off |

| Function | Cases | Original per call | Rust per call | Speedup |
| --- | ---: | ---: | ---: | ---: |
| `plainTextFromMarkdown` | 226 | 8.0 µs | 5.5 µs | 1.44x |
| `previewMessageText` | 217 | 4.2 µs | 13.0 µs | 0.32x |
| `normalizeBotMessages` | 214 | 4.4 µs | 22.3 µs | 0.20x |

The caller benchmark in `bench/caller-benchmark.mjs` includes compact projection, the wasm bridge and encoding. Its latest results are in `report/batch-benchmark.json`: `normalizeBotMessages` is 1.56x faster at one message, 0.89x at 6, 0.84x at 20 and 0.73x at 100; `previewMessageText` is 1.53x faster at one message. Larger batches remain slower, so the crate stays disabled.

Measured on this machine with `rust-anything diff`, `rust-anything fuzz`, `rust-anything bench` and the caller benchmark. The public TypeScript preview API is unchanged; the bridge DTO carries only `kind`, `text`, `input`, `approvalEffectId`, `instructionUpdate`, `artifactId`, `mimeType` and `name`.

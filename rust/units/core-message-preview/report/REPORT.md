## `core-message-preview-rs` in Rust

![core-message-preview-rs report card](card.svg)

| | |
| --- | --- |
| Unit | `packages/core/src/messages/preview-message-text.ts` (TypeScript/JavaScript) |
| Recorded cases matched | 1029 / 1029 |
| Speedup, call included | 1.7x slower (geometric mean) |
| Fallback to the original | 0.0% (0 of 1029 cases) |
| Switched on | off |

| Function | Cases | Original per call | Rust per call | Speedup |
| --- | ---: | ---: | ---: | ---: |
| `plainTextFromMarkdown` | 563 | 359.1 µs | 170.1 µs | 2.1x |
| `previewMessageText` | 249 | 5.5 µs | 22.4 µs | 4.1x slower |
| `normalizeBotMessages` | 217 | 10.5 µs | 24.9 µs | 2.4x slower |

Measured with `rust-anything report` on x86_64, 24 cores, Windows: `diff` replays every recorded case, `bench` times them on both sides as callers call them. Reproduce: `rust-anything diff` and `rust-anything bench` in the crate folder.

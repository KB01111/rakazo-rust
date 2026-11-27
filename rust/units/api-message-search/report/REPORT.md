## `api-message-search-rs` in Rust

![api-message-search-rs report card](card.svg)

| | |
| --- | --- |
| Unit | `packages/core/src/primitives/search.ts` (TypeScript/JavaScript) |
| Recorded cases matched | 315 / 315 |
| Speedup, call included | 12x slower (geometric mean) |
| Fallback to the original | 0.0% (0 of 315 cases) |
| Switched on | off |

| Function | Cases | Original per call | Rust per call | Speedup |
| --- | ---: | ---: | ---: | ---: |
| `searchMessageTextRows` | 315 | 32.1 µs | 399.8 µs | 12x slower |

Measured with `rust-anything report` on x86_64, 24 cores, Windows: `diff` replays every recorded case, `bench` times them on both sides as callers call them. Reproduce: `rust-anything diff` and `rust-anything bench` in the crate folder.

The unit is `packages/core/src/primitives/search.ts`; the API imports `searchMessageTextRows` through `@rakazo/core`, and the other exports of that module stay in TypeScript. The recorded corpus includes 226 generated cases, 37 calls captured from the focused TypeScript tests and 52 explicit edge inputs (Unicode case folds, links, snippet boundaries, batch sizes 0/1/20/100/200, malformed arguments and non-text values); 17 cases are deliberate errors. Fresh differential fuzz matched 1,161 of 1,161 cases with seed `664917055`.

The compact typed export `searchMessageTextRowsTyped` is proven separately because it is outside `record`/`diff`/`gate`. `bench/typed-wire-differential.mjs` matches 83 valid corpus cases, rejects truncated input and unpaired surrogates, and times the complete path (UTF-16 encoding, wasm call and decoding). Its latest results are in `report/typed-wire-differential.json`: 0.06x at 0 rows, 0.19x at 1, 0.77x at 20, 0.72x at 100 and 0.80x at 200. The typed path remains slower, so the crate stays disabled. The API has no Wasm packaging or loader; adding one is a separate reviewed change.

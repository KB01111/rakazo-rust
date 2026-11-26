## `contracts-text-rs` in Rust

| | |
| --- | --- |
| Unit | `packages/contracts/src/text/` (TypeScript/JavaScript) |
| Ported exports | `linkLabel`, `droppedTableHtmlText`, `decodeHtmlEntities`, `trimEndChars`, `trimStartChars` |
| Kept in TypeScript | `httpUrl` (its `URL` return contract has no recorded Rust shape) |
| Recorded cases matched | 1323 / 1323 |
| Fresh differential cases | 2184 / 2184, seed `912591266` |
| Gate | passed all 15 checks |
| Speedup, call included | 0.16x (geometric mean) |
| Switched on | off |

| Function | Cases | Original per call | Rust per call | Speedup |
| --- | ---: | ---: | ---: | ---: |
| `linkLabel` | 304 | 9.6 µs | 0.95 µs | 10.15x |
| `droppedTableHtmlText` | 281 | 18.4 µs | 25.5 µs | 0.72x |
| `decodeHtmlEntities` | 247 | 164 ns | 548 ns | 0.30x |
| `trimEndChars` | 249 | 34 ns | 23.1 µs | 0.00x |
| `trimStartChars` | 242 | 35 ns | 1.0 µs | 0.03x |

Measured on this machine with `rust-anything diff`, `rust-anything fuzz` and `rust-anything bench`, the last with the TypeScript original resolved through the repository root. The bench includes the wasm bridge. The four small string helpers cost more to call across the bridge than they do in TypeScript, so this unit remains disabled and no production caller uses it.

The recorded corpus includes generated cases, the explicit regression inputs, and 65 calls captured from the focused TypeScript tests. `httpUrl` is intentionally absent from crate metadata, bindings, port, tests and recordings.

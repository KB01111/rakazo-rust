## `contracts-text-rs` in Rust

| | |
| --- | --- |
| Unit | `packages/contracts/src/text/` (TypeScript/JavaScript) |
| Ported exports | `linkLabel`, `droppedTableHtmlText`, `decodeHtmlEntities`, `trimEndChars`, `trimStartChars` |
| Kept in TypeScript | `httpUrl` (its `URL` return contract has no recorded Rust shape) |
| Recorded cases matched | 1193 / 1193 |
| Fresh differential cases | 2180 / 2180, seed `917231926` |
| Gate | passed all 15 checks |
| Speedup, call included | 0.22x (geometric mean), so the port is about 4.5x slower |
| Switched on | off |

| Function | Cases | Original per call | Rust per call | Speedup |
| --- | ---: | ---: | ---: | ---: |
| `linkLabel` | 260 | 9.6 µs | 0.7 µs | 14.7x |
| `droppedTableHtmlText` | 229 | 54 ns | 418 ns | 0.13x |
| `decodeHtmlEntities` | 227 | 118 ns | 539 ns | 0.22x |
| `trimEndChars` | 239 | 30 ns | 913 ns | 0.03x |
| `trimStartChars` | 238 | 30 ns | 830 ns | 0.04x |

Measured on this machine with `rust-anything diff`, `rust-anything fuzz` and `rust-anything bench`, the last with the TypeScript original resolved through the repository root. The bench includes the wasm bridge. The four small string helpers cost more to call across the bridge than they do in TypeScript, so this unit remains disabled and no production caller uses it.

`httpUrl` is intentionally absent from the crate metadata, bindings, port, tests and recordings. The remaining five exports are the only parity claim.

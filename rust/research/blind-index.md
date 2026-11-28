# Blind-index tokens Rust boundary

## Verdict

Proof crate: conditionally viable.

Production replacement: NO-GO now. Keep `searchTerms`, `searchTokens`, and `querySearchTokens` in TypeScript until the product stores a token/Unicode version and defines a reindex path.

The functions are pure, but their output is defined by the writer runtime’s Unicode data. Stored tokens carry no version marker, so an apparently correct Rust port can silently stop matching rows written by a different Node/ICU/Unicode version.

## Version evidence

| Side | Version | Unicode data |
| --- | --- | --- |
| Node 24.15.0 / V8 13.6 / ICU 78.2 / CLDR 48 | 24.15.0 | Unicode 17.0 |
| Rust 1.100.0 std | 1.100.0 | Unicode 18.0 |
| `regex-syntax` 0.8.12 | cached | Unicode 16.0 |
| `unicode-normalization` 0.1.26 | 0.1.26 | Unicode 18.0 |
| ICU4X 2.2/2.3 data | cached | ICU 78.1rc / Unicode 17 |
| ICU4X 2.4 data | cached | Unicode 18 / CLDR 49 |

Node 24.15 treats Beria Erfe `U+16EA2` as a letter and lowercases it to `U+16EBD`. It treats CJK Ext J `U+323B2` as `Script=Han`. Rust std and the `regex` crate differ for such newly assigned characters.

## Exact contract

`searchTerms(text)`:

1. `text.normalize("NFKC")`
2. `.toLowerCase()` (root locale, contextual Final_Sigma, no tailoring)
3. match maximal `/[\p{L}\p{N}]+/gu`
4. dedupe by first occurrence

Marks, punctuation, symbols, format characters, and spaces separate terms. `N` includes `Nd`, `Nl`, `No`; `L` includes all letter categories. Lone surrogates are copied by Node NFKC and act as separators.

`searchTokens(key, { words, strings }, { hanPairs })`:

- word tokens: `searchTerms(words)` only.
- prefix tokens: `searchTerms(strings.join("\n"))`.
- Han-pair tokens: adjacent `Script=Han` code points from the same term, at most 512 distinct, insertion order; the pair that reaches 512 is included, then scanning stops.
- prefix loop: `length = 2 .. min(term.length, 10)` in UTF-16 units; slice by UTF-16 units, so an astral split hashes U+FFFD.
- HMAC input: `UTF-8(domain + "\0" + term)`.
- token: first 4 bytes of HMAC-SHA256 as signed big-endian i32.
- dedupe across domains, then sort ascending signed.

`querySearchTokens(key, query, domain)`:

- `word`: one token per term in query order; duplicates may remain only on HMAC collision.
- `prefix`: keep terms of UTF-16 length >= 2, hash `term.slice(0, 10)`.
- `han-pair`: insertion order from `hanPairs`.

Search key:

```text
HKDF-SHA256(ikm = data key, salt = empty, info = "rakazo/search/v1", L = 32)
```

Anchor vector for key bytes `00..1f`:

```text
searchKey = 2cfd658679ab2290e747e04323f721e6be09edd4549d2210a2ddbe9084209a22
word "hello" = 1326380284
prefix "he" = 912178821
han-pair "部署" = 1387836020
```

## Important verified cases

| Input | Terms |
| --- | --- |
| `İstanbul` | `["i","stanbul"]` |
| `ẞ` | `["ß"]` |
| `ǅ` | `["dž"]` |
| `ﬁ` | `["fi"]` |
| `½` | `["1","2"]` |
| `①` | `["1"]` |
| `㍿` | `["株式会社"]` |
| `ＡＰＩ９` | `["api9"]` |
| `e\u0301` | `["é"]` |
| `ẞß` | `["ßß"]` |
| Devanagari `क्ष` | `["क","ष"]` |
| `a\uD800b` | `["a","b"]` |
| `a\u00ADb` | `["a","b"]` |
| `々` | `["々"]` |
| `〇` | `["〇"]` |
| `ー` | `["ー"]` |
| `ـ中` | `["ـ中"]` |
| `カ\u3099` | `["ガ"]` |
| Hangul jamo `\u1100\u1161` | `["가"]` |
| `a𠮷b` | `["a𠮷b"]` |

Prefix slicing example: `012345678𠮷abc` has 14 UTF-16 units. `slice(0,10)` ends after the high surrogate, which Node hashes as U+FFFD. The writer emits nine prefixes; the query emits one.

## Storage semantics

- Tokens are stored in Postgres `INTEGER[]`.
- `NULL` means never encrypted, so search reads plaintext.
- Empty array means rewritten while encryption was off, so search reads plaintext.
- Non-empty array means token search.
- No token format or Unicode version marker exists.
- `migrateContent` rewrites tokens using the current runtime, so old and new rows can disagree after a Node upgrade.

These caller semantics stay TypeScript.

## Required corpus if revisited

Record with Node 24.15.0 / V8 13.6.233.17-node.48 / ICU 78.2 / Unicode 17 / CLDR 48 and store metadata plus a source hash. Use UTF-16LE hex for inputs and decimal i32 arrays for outputs.

Cover:

- NFKC compatibility characters, halfwidth katakana, Hangul jamo, ligatures, circled/superscript numbers, spaces, bidi controls, variation selectors, ZWJ sequences, combining sequences, virama.
- Turkish `İ`, `ẞ`, German `ß`, Greek sigma in all contexts, case-ignorable sequences.
- `L`/`N`/neither for `々 〇 〆 ー ـ ・ 〻 〳 〴 〵`, Kangxi radicals, CJK strokes, Roman numerals.
- Every Unicode 15.0–17.0 script/character relevant to `L`, `N`, or Han, plus a Unicode 18 discriminator set.
- UTF-16 prefix lengths around 2/9/10/11 with astral characters at every boundary, including the U+FFFD split.
- Han pairs across BMP/astral, extensions I/J, compatibility ideographs, adjacency with kana/Hangul/Latin/digits, 510/511/512/513 cap cases, term boundaries.
- Signed i32 boundaries and sort order, domain isolation, `\n` join, NUL, the 84,000-unit run, and 12,000 repeated `中<number>` terms.
- Query order and duplicates, one-character prefix filtering, >10-unit clamping.

## Blockers

1. Rust std/regex Unicode differs from Node 24.15.
2. ECMAScript contextual lowercase must match Unicode 17.
3. UTF-16 slicing may split surrogate pairs and hash U+FFFD.
4. Node is not pinned to one ICU build in `package.json`/CI.
5. No token version marker or reindex policy.
6. Wasm string ABI is UTF-8; a future bridge needs `Vec<u16>`/`Uint16Array`.
7. No caller benchmark; token generation runs on every encrypted write.
8. ICU4X 2.2/2.3 and casemap dependencies are not cached and need a pinned data story.

## Decision needed before a proof

Choose one:

- Canonical data is exactly Node 24.15/Unicode 17, and Rust carries pinned Unicode 17 tables.
- Or add a stored token/Unicode version plus a rewrite path before porting.

Without that decision, a proof only describes one moment and cannot support production replacement.

## Sources

- `packages/db/src/encryption/content-crypto.ts:142-224`
- `packages/db/src/encryption/content-crypto.test.ts:94-166`
- `packages/db/src/encryption/content-encryption.ts:432-437,591-594`
- `packages/db/src/history/history-retrieval.ts:229-249,479,509-515`
- `apps/api/src/content/search.ts:48-72`
- `packages/adapters/src/runs/tools/run-tools-email.ts:59-74`
- `packages/db/prisma/schema.prisma:1240,1253,1688`
- `rust/research/unicode-lowercase-parity.md`

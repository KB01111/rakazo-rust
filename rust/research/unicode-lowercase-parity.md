# JavaScript and Rust lowercase parity

Research for the API message-search port. Read-only; no product behavior changed.

## Conclusion

For well-formed Unicode, Rust 1.100 `str::to_lowercase()` matches JavaScript `String.prototype.toLowerCase()`, including Greek `Final_Sigma`. Rust `char::to_lowercase()` is not a whole-string equivalent: it maps `Σ` to `σ` unconditionally. Use `str::to_lowercase()` for searchable text and `char::to_lowercase()` only for per-character output lengths.

Lone surrogates have no exact `&str`/`String` representation. Search must either retain WTF-16 through matching and snippet construction, or explicitly reject such input. Silent `from_utf16_lossy` is not parity.

## Semantics

- ECMAScript applies Unicode Default Case Conversion to code points, not UTF-16 code units. Surrogate pairs become scalar values; an unpaired surrogate remains that code point.
- Rust 1.100 `str::to_lowercase()` implements the contextual sigma rule using the surrounding string. `char::to_lowercase()` is context-free.
- Neither side normalizes. Do not add NFC/NFD.
- Both lowercase `İ` to `i` plus U+0307 COMBINING DOT ABOVE. Neither applies Turkish/Azeri tailoring.
- Rust 1.100 uses Unicode 18.0.0. ECMAScript references the latest Unicode edition, while engines may lag. Differential tests should pin the target engine's data version.

## Offsets and snippets

Rust byte offsets are not JavaScript UTF-16 offsets. Convert a byte match position to UTF-16 by counting `encode_utf16()` units before it. Do not compare Rust byte lengths to JavaScript string lengths.

Safe shape:

```rust
fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

fn original_lowercase_offset(text: &str, lower: &str, lower_utf16: usize) -> Option<usize> {
    if lower_utf16 > utf16_len(lower) {
        return None;
    }
    let mut lower_offset = 0;
    let mut original_offset = 0;
    for character in text.chars() {
        let lowered_len = character
            .to_lowercase()
            .map(char::len_utf16)
            .sum::<usize>();
        if lower_offset + lowered_len > lower_utf16 {
            return Some(original_offset);
        }
        lower_offset += lowered_len;
        original_offset += character.len_utf16();
    }
    Some(original_offset)
}
```

The existing `truncatePlainText`/`textBoundary` logic indexes UTF-16. Preserve that indexing and avoid deriving it from Rust byte lengths.

## Lone surrogates

ECMAScript preserves an unpaired surrogate. It is neither `Cased` nor `Case_Ignorable`, so it breaks sigma context. If the wire keeps `Vec<u16>`, lowercase maximal well-formed runs with `str::to_lowercase()`, copy unpaired surrogates unchanged, and keep the result as WTF-16. If the contract rejects lone surrogates, reject them explicitly and test the rejection.

## Differential corpus

```text
"\u0130"                    -> "i\u0307"
"A\u0130\u{1F642}B"         -> "ai\u0307\u{1F642}b"
"\u039F\u03A3"              -> "\u03BF\u03C2"
"\u039F\u03A3\u0391"        -> "\u03BF\u03C3\u03B1"
"\u03A3"                    -> "\u03C3"
"A\u0345\u03A3"             -> "a\u0345\u03C2"
"\u0345\u03A3"              -> "\u0345\u03C3"
"A\u03A3\u0345"             -> "a\u03C2\u0345"
"A\u03A3\u0345\u0391"       -> "a\u03C3\u0345\u03B1"
"A\u00AD\u03A3"             -> "a\u00AD\u03C2"
"A\u03A3\u00ADB"            -> "a\u03C3\u00ADb"
"\uD801\uDC00"              -> "\uD801\uDC28"
"\uD835\uDCA2\u03A3"        -> "\uD835\uDCA2\u03C2"
"A\u03A3\uD835\uDCA2"       -> "a\u03C3\uD835\uDCA2"
"A\uD834\uDE42\u03A3"       -> "a\uD834\uDE42\u03C2"
"A\u03A3\uD834\uDE42B"      -> "a\u03C3\uD834\uDE42b"
"A\u00E9B"                  -> "a\u00E9b"
"e\u0301"                   -> "e\u0301"
```

Offset assertions:

```text
"Aİ🙂B" lower "ai\u0307🙂b":
  1 -> 1   // i inside İ expansion
  2 -> 1   // combining dot inside İ expansion
  3 -> 2   // astral emoji
  5 -> 4   // B
"AéB" lower "aéb":    1 -> 1   // byte offset would be 2
"A🙂B" lower "a🙂b":  3 -> 3   // Rust find byte offset would be 5
"İ🙂" lower "i\u0307🙂": 2 -> 1
```

JavaScript-only surrogate cases:

```text
"\uD800".toLowerCase()        == "\uD800"
"A\uD800\u03A3".toLowerCase() == "a\uD800\u03C3"
"😀".includes("\uD83D")       == true
"😀".includes("\uDE00")       == true
```

## Sources

- ECMAScript `String.prototype.toLowerCase`: https://tc39.es/ecma262/multipage/text-processing.html#sec-string.prototype.tolowercase
- ECMAScript String type: https://tc39.es/ecma262/multipage/ecmascript-data-types-and-values.html#sec-ecmascript-language-types-string-type
- ECMAScript `StringToCodePoints`: https://tc39.es/ecma262/multipage/ecmascript-language-source-code.html#sec-stringtocodepoints
- Unicode `Final_Sigma`: https://www.unicode.org/versions/latest/core-spec/chapter-3/#G54277
- Unicode `SpecialCasing.txt`: https://www.unicode.org/Public/UCD/latest/ucd/SpecialCasing.txt
- Rust 1.100 `str::to_lowercase`: https://doc.rust-lang.org/1.100.0/std/primitive.str.html#method.to_lowercase
- Rust 1.100 `char::to_lowercase`: https://doc.rust-lang.org/1.100.0/std/primitive.char.html#method.to_lowercase
- Test262 lowercase tests: https://github.com/tc39/test262/tree/main/test/built-ins/String/prototype/toLowerCase

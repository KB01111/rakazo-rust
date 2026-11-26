# Contracts Text Rust Port Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [x]`) syntax for tracking.

**Goal:** Port `packages/contracts/src/text/` to Rust with recorded behavioral parity, UTF-16 correctness, benchmarks, shadow support, and a passing rust-anything gate.

**Architecture:** A single wasm-bindgen unit crate at `rust/units/contracts-text` ports five exports. The original TypeScript remains unchanged and authoritative until the crate passes `diff`, `bench`, `shadow`, and `gate`.

**Tech Stack:** Rust 1.100.0, edition 2024, wasm-bindgen, serde_json, `url`, `unicode_categories`, Vitest, rust-anything.

## Execution Result

The proof plan completed on 2026-11-26. After checkpoint review fixes on 2026-11-27, the crate ports five exports and matches 1,323 recorded cases and 2,184 fresh differential cases; `gate` passes all 15 checks. Bridge-inclusive benchmarks show the unit is 0.16x overall, so it remains unenabled. `httpUrl` stays TypeScript-only and is absent from metadata, bindings, port, tests and recordings. The implemented signatures use structured `serde_json::Value` values where JavaScript needs `undefined`, `null`, or lone-surrogate markers; the code examples below are the original design sketches, while `rust/units/contracts-text/src/port.rs` is authoritative.

## Global Constraints

- Preserve exact public behavior; normalize only nondeterministic timestamps and generated IDs.
- Match JavaScript UTF-16 indexing and truncation.
- Keep browser/native islands unless a replacement passes behavior, accessibility, locale, and screenshot gates.
- No `unsafe`, `unwrap`, `expect`, `panic!`, or `unimplemented!` on reachable error paths.
- Provider-specific behavior stays behind provider-neutral interfaces.
- Use synthetic data only in fixtures and screenshots.
- A unit is done only after `rust-anything gate` passes.

---

### Task 1: Record the original behavior

**Files:**

- Create: `rust/units/contracts-text/cases.jsonl` (generated)
- Create: `rust/units/contracts-text/.rust-anything/` (generated)

**Interfaces:**

- Consumes: the five ported exports from `packages/contracts/src/text/`.
- Produces: recorded cases used by every later diff and gate.

- [x] **Step 1: Install locked workspace dependencies**

Run: `rtk pnpm install --frozen-lockfile`

Expected: dependency installation completes without lockfile changes.

- [x] **Step 2: Record generated and existing test cases**

Run through the rust-anything MCP `record` tool or CLI:

```sh
rust-anything record rust/units/contracts-text --count 200 --inputs rust/units/contracts-text/inputs.jsonl --resolve-from . --node-arg=--import=tsx --from-tests -- pnpm exec vitest run --root ../.. packages/contracts/src/text
```

On Windows, invoke the test runner through `cmd.exe /c` if direct `.cmd` execution is unavailable.

Expected: `cases.jsonl` contains generated edge cases and calls from the existing Vitest suite.

- [x] **Step 3: Inspect URL recording shape**

Read the `httpUrl` cases in `cases.jsonl`.

Expected: determine whether the recorded `URL` result is represented as its serialized href string or another JSON shape before writing `http_url`.

### Task 2: Port UTF-16 trim functions test-first

**Files:**

- Modify: `rust/units/contracts-text/src/port.rs`
- Test: inline `#[cfg(test)]` module in `src/port.rs`

**Interfaces:**

- Consumes: `crate::utf16::{slice, units}`.
- Produces: `trim_end_chars` and `trim_start_chars` with JavaScript UTF-16 semantics.

- [x] **Step 1: Add failing tests**

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trims_only_the_requested_utf16_run() {
        assert_eq!(trim_end_chars("a--b---".into(), "-".into()).unwrap(), "a--b");
        assert_eq!(trim_end_chars("---".into(), "-".into()).unwrap(), "");
        assert_eq!(trim_end_chars("abc".into(), "".into()).unwrap(), "abc");
        assert_eq!(trim_start_chars("//a/b".into(), "/".into()).unwrap(), "a/b");
        assert_eq!(trim_start_chars("---".into(), "-".into()).unwrap(), "");
    }

    #[test]
    fn trim_membership_uses_utf16_code_units() {
        assert_eq!(trim_end_chars("a👍".into(), "\u{1f600}".into()).unwrap(), "a");
        assert_eq!(trim_start_chars("👍a".into(), "\u{1f600}".into()).unwrap(), "a");
    }
}
```

- [x] **Step 2: Run tests and verify the expected failure**

Run: `rtk cargo test --manifest-path rust/units/contracts-text/Cargo.toml`

Expected: tests fail because the functions are still `unimplemented!`.

- [x] **Step 3: Implement the minimal UTF-16 trim behavior**

```rust
pub fn trim_end_chars(text: String, chars: String) -> Result<String, String> {
    let text_units = crate::utf16::units(&text);
    let char_units = crate::utf16::units(&chars);
    let mut end = text_units.len();
    while end > 0 && char_units.contains(&text_units[end - 1]) {
        end -= 1;
    }
    Ok(crate::utf16::slice(&text_units, 0, end))
}

pub fn trim_start_chars(text: String, chars: String) -> Result<String, String> {
    let text_units = crate::utf16::units(&text);
    let char_units = crate::utf16::units(&chars);
    let mut start = 0;
    while start < text_units.len() && char_units.contains(&text_units[start]) {
        start += 1;
    }
    Ok(crate::utf16::slice(&text_units, start, text_units.len()))
}
```

- [x] **Step 4: Run tests again**

Run: `rtk cargo test --manifest-path rust/units/contracts-text/Cargo.toml`

Expected: trim tests pass.

### Task 3: Port HTML salvage and entity decoding test-first

**Files:**

- Modify: `rust/units/contracts-text/src/port.rs`
- Test: inline tests in `src/port.rs`

**Interfaces:**

- Consumes: Rust string parsing only.
- Produces: `decode_html_entities` and `dropped_table_html_text`.

- [x] **Step 1: Add failing entity tests**

```rust
#[test]
fn decodes_only_supported_single_pass_entities() {
    assert_eq!(decode_html_entities("&amp;lt; &#67; &#x1f600;".into()).unwrap(), "&lt; C 😀");
    assert_eq!(decode_html_entities("&unknown; &amp &#-1;".into()).unwrap(), "&unknown; &amp &#-1;");
    assert_eq!(decode_html_entities("&#0;&#xD800;&#x110000;".into()).unwrap(), "\u{fffd}\u{fffd}\u{fffd}");
}
```

- [x] **Step 2: Add failing table-salvage tests**

```rust
#[test]
fn salvages_only_leading_br_or_img_alt() {
    assert_eq!(dropped_table_html_text("<BR />".into()).unwrap(), Some(" ".into()));
    assert_eq!(dropped_table_html_text("<img title=\"alt=no\" alt=\"Chart &amp; graph\">".into()).unwrap(), Some("Chart & graph".into()));
    assert_eq!(dropped_table_html_text("<img data-alt=\"no\">".into()).unwrap(), None);
    assert_eq!(dropped_table_html_text("<img-custom alt=\"no\">".into()).unwrap(), None);
}
```

- [x] **Step 3: Run tests and verify failure**

Run: `rtk cargo test --manifest-path rust/units/contracts-text/Cargo.toml`

Expected: new tests fail on the stubs.

- [x] **Step 4: Implement a single-pass entity decoder**

Scan for `&`, accept only the six supported names and semicolon-terminated decimal/hex references, parse with checked integer conversion, map invalid Unicode scalars to U+FFFD, and never recursively decode output.

- [x] **Step 5: Implement the narrow HTML salvage parser**

Parse only a leading `<br>` boundary or a complete leading `<img>` tag. Consume quoted attributes atomically, preserve the first real `alt`, support boolean/empty/unquoted values, and return `None` for near misses. Do not introduce a general HTML parser.

- [x] **Step 6: Run tests**

Run: `rtk cargo test --manifest-path rust/units/contracts-text/Cargo.toml`

Expected: all trim and markdown tests pass.

### Task 4: Port URL normalization and link labels test-first

**Files:**

- Modify: `rust/units/contracts-text/Cargo.toml`
- Modify: `rust/units/contracts-text/src/port.rs`
- Test: inline tests in `src/port.rs`

**Interfaces:**

- Consumes: `url::Url`, `unicode_categories::UnicodeCategories`.
- Produces: `link_label`; `httpUrl` remains TypeScript-only.

- [x] **Step 1: Add pinned dependencies**

```toml
url = "2.5.9"
unicode-categories = "0.1.1"
```

- [x] **Step 2: Add failing URL and label tests**

```rust
#[test]
fn normalizes_http_urls_and_rejects_other_schemes() {
    assert_eq!(http_url("https://example.com:443/a b".into()).unwrap(), Some(serde_json::json!("https://example.com/a%20b")));
    assert_eq!(http_url("mailto:me@example.com".into()).unwrap(), None);
    assert_eq!(http_url("not a url".into()).unwrap(), None);
}

#[test]
fn shortens_only_bare_web_addresses() {
    assert_eq!(link_label("https://x.com/elonmusk/status/123?s=20".into(), "https://x.com/elonmusk/status/123?s=20".into()).unwrap(), "x.com/elonmusk/status/123");
    assert_eq!(link_label("Post".into(), "https://x.com/a".into()).unwrap(), "Post");
    assert_eq!(link_label("https://example.com/café".into(), "https://example.com/caf%C3%A9".into()).unwrap(), "example.com/café");
}
```

Adjust the exact `http_url` expectation to the recorded shape from Task 1 before treating the test as authoritative.

- [x] **Step 3: Run tests and verify failure**

Run: `rtk cargo test --manifest-path rust/units/contracts-text/Cargo.toml`

Expected: URL tests fail on the stubs.

- [x] **Step 4: Implement WHATWG HTTP(S) parsing**

Use `url::Url::parse`, accept only `http` and `https`, and return the recorded JSON representation. Preserve default-port removal, punycode, IPv6 brackets, path normalization, and credential omission.

- [x] **Step 5: Implement `decodeURI`-compatible fallback**

Decode valid percent-encoded UTF-8 for non-reserved URI characters. Preserve encoded reserved delimiters, and return the original string when any escape or UTF-8 sequence is malformed.

- [x] **Step 6: Implement label comparison and truncation**

Match JavaScript trim/lowercase behavior, compare bare and decoded forms, strip `www.`, drop query/fragment and trailing path slashes, remove Unicode Cc/Cf characters, compute room in UTF-16 units, and avoid splitting a surrogate pair at the ellipsis boundary.

- [x] **Step 7: Run tests**

Run: `rtk cargo test --manifest-path rust/units/contracts-text/Cargo.toml`

Expected: all unit tests pass.

### Task 5: Prove the port

**Files:**

- Modify: `src/port.rs` only if a recorded mismatch requires it.
- Create: generated build, diff, bench, shadow, and gate reports.

**Interfaces:**

- Consumes: recorded cases and the completed port.
- Produces: proof evidence and a gate verdict.

- [x] **Step 1: Build the wasm crate**

Run: `rtk rust-anything build rust/units/contracts-text`

Expected: build succeeds for `wasm32-unknown-unknown`.

- [x] **Step 2: Replay recorded cases**

Run: `rtk rust-anything diff rust/units/contracts-text`

Expected: every recorded case matches. Fix the Rust port, not the recording.

- [x] **Step 3: Run fresh differential cases**

Run: `rtk rust-anything fuzz rust/units/contracts-text --cases 200 --keep mismatches`

Expected: no unaccepted mismatch. Investigate every mismatch by root cause.

- [x] **Step 4: Benchmark bridge-inclusive behavior**

Run: `rtk rust-anything bench rust/units/contracts-text`

Expected: follow the verdict. If bridge overhead makes a tiny function slower, keep it in TypeScript or port it with its caller rather than claiming a win.

- [x] **Step 5: Generate shadow support**

Run: `rtk rust-anything shadow rust/units/contracts-text`

Expected: shadow files are generated without changing the original source.

- [x] **Step 6: Run the definition-of-done gate**

Run: `rtk rust-anything gate rust/units/contracts-text`

Expected: formatting, clippy, tests, build, API, recorded parity, error-path, and source-size checks all pass.

### Task 6: Checkpoint and map update

**Files:**

- Modify: `rust/MAP.md`
- Create: `rust/HANDOFF.md`

**Interfaces:**

- Consumes: gate, diff, fuzz, and bench results.
- Produces: a durable checkpoint for the next session.

- [x] **Step 1: Update the unit state**

Mark `packages/contracts/src/text/` done only if the gate passes. Otherwise record the exact failing check and keep it claimed.

- [x] **Step 2: Write the handoff**

Include the crate path, gate result, diff count, benchmark verdict, known differences, fallback state, next unit, and links to `MAP.md`, `DECISIONS.md`, and the relevant research.

- [x] **Step 3: Run repository checks**

Run: `rtk pnpm checks`

Expected: no new repository convention failure. Do not run the desktop Playwright suite locally as routine verification.

- [x] **Step 4: Report and stop for the next checkpoint**

Report files changed, proof results, benchmark verdict, risks, and the next proposed unit. Wait for user go-ahead before enabling the unit in production source or starting the next unit.

## Checkpoint review fixes (2026-11-27)

- `httpUrl` left the crate metadata, generated bindings, port, tests and recordings; five exports remain.
- The trim bridge now carries raw UTF-16 units, so lone surrogates are not rejected.
- Quoted HTML attributes require separating whitespace before the next attribute, matching the TypeScript parser.
- The recorded corpus includes both demonstrated regressions, and the previous build failed them before the fixes.
- Fresh evidence: 1,323/1,323 recorded, including 65 test-derived calls, and 2,184/2,184 fresh (seed `912591266`), gate 15/15, repository checks 159/159, benchmark 0.16x overall.
- Report: `rust/units/contracts-text/report/REPORT.md`.

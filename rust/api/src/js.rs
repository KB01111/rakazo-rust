//! The JavaScript string behavior the routes share.
//!
//! `trim` is `String.prototype.trim()` with its exact whitespace set: Unicode `WhiteSpace` and
//! `LineTerminator`, which includes a leading BOM and excludes NEL (U+0085) and U+180E.
//! `lowercase` is `toLowerCase()`, which lowercases every Unicode letter and is what the approval
//! rules use to compare a match across spellings.

/// `String.prototype.trim()`.
pub fn trim(value: &str) -> &str {
    value.trim_matches(is_whitespace)
}

/// The code points `trim()` removes.
pub fn is_whitespace(ch: char) -> bool {
    matches!(ch, '\u{0009}'..='\u{000d}' | '\u{0020}' | '\u{00a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
}

/// `String.prototype.toLowerCase()`.
///
/// Rust's `str::to_lowercase` applies the same default Unicode lowercase mapping, including the
/// context-sensitive Final_Sigma rule, so the product's ASCII tool, connector, and site values
/// match byte for byte. The one difference is the Unicode version: JavaScript in Node 24.15 uses
/// Unicode 17 and Rust 1.100 uses Unicode 18, so a letter assigned in between can lowercase
/// differently. No product match value contains one.
pub fn lowercase(value: &str) -> String {
    value.to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::{lowercase, trim};

    #[test]
    fn trim_uses_javascript_whitespace() {
        assert_eq!(trim("\u{feff}  Work \u{a0}"), "Work");
        // NEL and U+180E are not JavaScript whitespace.
        assert_eq!(trim("\u{85}Kept\u{85}"), "\u{85}Kept\u{85}");
        assert_eq!(trim("\u{180e}Kept\u{180e}"), "\u{180e}Kept\u{180e}");
        assert_eq!(trim("\u{2028}\tLine\u{3000}"), "Line");
    }

    #[test]
    fn lowercase_matches_javascript_for_the_product_values() {
        assert_eq!(lowercase("Bash"), "bash");
        assert_eq!(lowercase("COM.Example.TEST"), "com.example.test");
        assert_eq!(lowercase("stra\u{df}e"), "stra\u{df}e");
        // Rust applies the same Final_Sigma rule JavaScript does.
        assert_eq!(lowercase("\u{391}\u{3a3}"), "\u{3b1}\u{3c2}");
    }
}

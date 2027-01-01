//! Syntax colours for the code in replies and diffs.
use gpui_kit::{HighlightStyle, rgb};
use std::ops::Range;
use std::sync::LazyLock;
use syntect::easy::HighlightLines;
use syntect::highlighting::{Color, ScopeSelectors, StyleModifier, Theme, ThemeItem, ThemeSettings};
use syntect::parsing::SyntaxSet;
use syntect::util::LinesWithEndings;
use two_face::re_exports::syntect;

/// Longer code stays plain. In bytes.
const MAX: usize = 50_000;

static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(two_face::syntax::extra_newlines);
/// GitHub's colours, but the mockup's for keywords and functions. Constants are left plain.
static THEMES: LazyLock<[Theme; 2]> = LazyLock::new(|| {
    [
        theme([0x6a737d, 0x032f62, 0x1f66d1, 0x9c4526, 0x22863a]),
        theme([0x8b949e, 0x9ecbff, 0x7cb0ff, 0xe08a6b, 0x85e89d]),
    ]
});

fn theme(colours: [u32; 5]) -> Theme {
    let scopes = [
        "comment, punctuation.definition.comment",
        "string, punctuation.definition.string",
        "keyword, storage",
        "entity.name, entity.other.attribute-name, support.function, variable.function",
        "entity.name.tag",
    ];
    let item = |(scope, c): (&str, u32)| {
        let [_, r, g, b] = c.to_be_bytes();
        let foreground = Some(Color { r, g, b, a: 255 });
        let scope: ScopeSelectors = scope.parse().expect("a valid selector");
        ThemeItem { scope, style: StyleModifier { foreground, ..Default::default() } }
    };
    // Text without a colour of its own is recognized by its alpha.
    let foreground = Some(Color { r: 0, g: 0, b: 0, a: 0 });
    let settings = ThemeSettings { foreground, ..Default::default() };
    Theme { settings, scopes: scopes.into_iter().zip(colours).map(item).collect(), ..Default::default() }
}

/// The coloured parts of `code`. None if `lang`, a name or a file extension, isn't known.
pub fn highlight(code: &str, lang: &str, dark: bool) -> Vec<(Range<usize>, HighlightStyle)> {
    let mut out = vec![];
    if lang.is_empty() || code.len() > MAX {
        return out;
    }
    let Some(syntax) = SYNTAXES.find_syntax_by_token(lang) else { return out };
    let mut lines = HighlightLines::new(syntax, &THEMES[usize::from(dark)]);
    let mut at = 0;
    for line in LinesWithEndings::from(code) {
        let Ok(parts) = lines.highlight_line(line, &SYNTAXES) else { break };
        for (style, part) in parts {
            let c = style.foreground;
            if c.a > 0 {
                let color = rgb(u32::from_be_bytes([0, c.r, c.g, c.b])).into();
                out.push((at..at + part.len(), HighlightStyle { color: Some(color), ..Default::default() }));
            }
            at += part.len();
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_cover_what_they_should() {
        let code = "// é\nfn main() { \"x\"; }\n";
        let parts = |lang| highlight(code, lang, false).into_iter().map(|(at, _)| &code[at]).collect::<Vec<_>>();
        for lang in ["rs", "rust"] {
            let parts = parts(lang);
            assert!(parts.concat().contains("// é") && parts.contains(&"fn") && parts.contains(&"main"), "{parts:?}");
            assert!(!parts.concat().contains('{'), "{parts:?}");
        }
        assert!(parts("nonsense").is_empty() && parts("").is_empty());
        assert!(highlight(&"fn ".repeat(MAX), "rs", true).is_empty(), "long code stays plain");
    }
}

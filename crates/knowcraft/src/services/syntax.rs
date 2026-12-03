// SPDX-License-Identifier: MIT

//! Syntax highlighting for source previews.
//!
//! syntect turns the text into scope stacks; a preview only needs ranges with a
//! colour category. The UI maps each category to one of the theme's syntax text
//! tags, so no syntect theme assets take part.

use std::path::Path;
use std::sync::OnceLock;

pub(crate) use syntect::parsing::SyntaxReference;
use syntect::parsing::{ParseState, ScopeStack, SyntaxSet};

/// Colour category of a highlighted range; one theme text tag per category.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SyntaxCategory {
    Keyword,
    Type,
    String,
    Constant,
    Preprocessor,
    Comment,
}

impl SyntaxCategory {
    /// All categories, in the order their tags are created.
    pub(crate) const ALL: [SyntaxCategory; 6] = [
        SyntaxCategory::Keyword,
        SyntaxCategory::Type,
        SyntaxCategory::String,
        SyntaxCategory::Constant,
        SyntaxCategory::Preprocessor,
        SyntaxCategory::Comment,
    ];

    pub(crate) fn tag_name(self) -> &'static str {
        match self {
            SyntaxCategory::Keyword => "syntax-keyword",
            SyntaxCategory::Type => "syntax-type",
            SyntaxCategory::String => "syntax-string",
            SyntaxCategory::Constant => "syntax-constant",
            SyntaxCategory::Preprocessor => "syntax-preprocessor",
            SyntaxCategory::Comment => "syntax-comment",
        }
    }
}

/// Highlighted range of the highlighted text, in characters.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct SyntaxSpan {
    pub start: usize,
    pub end: usize,
    pub category: SyntaxCategory,
}

/// Scope prefixes, most specific first: `keyword.control.import` has to reach
/// the preprocessor role before the plain `keyword` one does. `None` keeps the
/// scope uncoloured, so operators stay in the text colour.
const CATEGORY_PREFIXES: &[(&str, Option<SyntaxCategory>)] = &[
    ("comment", Some(SyntaxCategory::Comment)),
    ("keyword.control.import", Some(SyntaxCategory::Preprocessor)),
    ("storage.modifier.import", Some(SyntaxCategory::Preprocessor)),
    ("meta.preprocessor", Some(SyntaxCategory::Preprocessor)),
    (
        "punctuation.definition.preprocessor",
        Some(SyntaxCategory::Preprocessor),
    ),
    ("support.macro", Some(SyntaxCategory::Preprocessor)),
    ("keyword.operator", None),
    ("string", Some(SyntaxCategory::String)),
    ("constant.numeric", Some(SyntaxCategory::Constant)),
    ("constant.language", Some(SyntaxCategory::Constant)),
    ("constant.character", Some(SyntaxCategory::Constant)),
    ("variable.language", Some(SyntaxCategory::Constant)),
    ("storage.type.function", Some(SyntaxCategory::Keyword)),
    ("storage.type.struct", Some(SyntaxCategory::Keyword)),
    ("storage.type.impl", Some(SyntaxCategory::Keyword)),
    ("storage.type.enum", Some(SyntaxCategory::Keyword)),
    ("storage.type.trait", Some(SyntaxCategory::Keyword)),
    ("storage.type.class", Some(SyntaxCategory::Keyword)),
    ("storage.type.mod", Some(SyntaxCategory::Keyword)),
    ("storage.type", Some(SyntaxCategory::Type)),
    ("support.type", Some(SyntaxCategory::Type)),
    ("support.class", Some(SyntaxCategory::Type)),
    ("support.function", Some(SyntaxCategory::Type)),
    ("entity.name", Some(SyntaxCategory::Type)),
    ("keyword", Some(SyntaxCategory::Keyword)),
    ("storage", Some(SyntaxCategory::Keyword)),
];

fn syntax_set() -> &'static SyntaxSet {
    static SET: OnceLock<SyntaxSet> = OnceLock::new();
    SET.get_or_init(SyntaxSet::load_defaults_newlines)
}

/// Syntax of a file: its extension first, the content type second.
pub(crate) fn language_for(
    path: Option<&Path>,
    content_type: &str,
) -> Option<&'static SyntaxReference> {
    let set = syntax_set();
    let by_extension = path
        .and_then(Path::extension)
        .and_then(|extension| extension.to_str())
        .and_then(|extension| set.find_syntax_by_extension(extension));
    by_extension.or_else(|| {
        let subtype = content_type.split(';').next()?.trim().strip_prefix("text/")?;
        let token = subtype.strip_prefix("x-").unwrap_or(subtype);
        set.find_syntax_by_extension(token)
            .or_else(|| set.find_syntax_by_token(token))
    })
}

/// Incremental highlighter. One instance walks one text and keeps syntect's
/// parse state across chunks, so multi-line constructs survive the boundaries.
pub(crate) struct Highlighter {
    state: ParseState,
    scopes: ScopeStack,
    chars: usize,
}

impl Highlighter {
    pub(crate) fn new(syntax: &SyntaxReference) -> Self {
        Self {
            state: ParseState::new(syntax),
            scopes: ScopeStack::new(),
            chars: 0,
        }
    }

    /// Ranges of `chunk`, in characters counted from the start of the text.
    pub(crate) fn highlight(&mut self, chunk: &str) -> Vec<SyntaxSpan> {
        let set = syntax_set();
        let mut spans = Vec::new();
        let mut line_start = 0;
        while line_start < chunk.len() {
            let rest = &chunk[line_start..];
            let line = match rest.find('\n') {
                Some(index) => &rest[..=index],
                None => rest,
            };
            let ops = self.state.parse_line(line, set).unwrap_or_default();
            let mut byte = 0;
            let mut consumed = 0;
            let mut segment = 0;
            for (offset, op) in ops {
                let offset = offset.min(line.len());
                if offset > byte {
                    consumed += line[byte..offset].chars().count();
                    byte = offset;
                }
                push_span(
                    &mut spans,
                    &self.scopes,
                    self.chars + segment,
                    self.chars + consumed,
                );
                let _ = self.scopes.apply(&op);
                segment = consumed;
            }
            let line_chars = line.chars().count();
            push_span(
                &mut spans,
                &self.scopes,
                self.chars + segment,
                self.chars + line_chars,
            );
            self.chars += line_chars;
            line_start += line.len();
        }
        spans
    }
}

fn push_span(spans: &mut Vec<SyntaxSpan>, scopes: &ScopeStack, start: usize, end: usize) {
    if end <= start {
        return;
    }
    let Some(category) = category(scopes) else {
        return;
    };
    match spans.last_mut() {
        Some(last) if last.end == start && last.category == category => {
            last.end = end;
            return;
        }
        _ => {}
    }
    spans.push(SyntaxSpan {
        start,
        end,
        category,
    });
}

/// Category of the top-most scope that maps to a palette role.
fn category(scopes: &ScopeStack) -> Option<SyntaxCategory> {
    scopes
        .as_slice()
        .iter()
        .rev()
        .find_map(|scope| category_of_scope(&scope.build_string()))
}

fn category_of_scope(name: &str) -> Option<SyntaxCategory> {
    CATEGORY_PREFIXES
        .iter()
        .find(|(prefix, _)| name.starts_with(prefix))
        .and_then(|(_, category)| *category)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn highlighted(text: &str, extension: &str) -> Vec<(String, SyntaxCategory)> {
        let syntax = language_for(
            Some(Path::new(&format!("sample.{extension}"))),
            "text/plain",
        )
        .expect("a syntax for the sample");
        Highlighter::new(syntax)
            .highlight(text)
            .into_iter()
            .map(|span| {
                let text = text
                    .chars()
                    .skip(span.start)
                    .take(span.end - span.start)
                    .collect();
                (text, span.category)
            })
            .collect()
    }

    fn category_of(spans: &[(String, SyntaxCategory)], text: &str) -> Option<SyntaxCategory> {
        spans
            .iter()
            .find(|(piece, _)| piece == text)
            .map(|(_, category)| *category)
    }

    #[test]
    fn rust_keywords_strings_comments_and_numbers_keep_their_categories() {
        let spans = highlighted(
            "fn main() {\n    // note\n    let s = \"hi\";\n    let n = 42;\n}\n",
            "rs",
        );
        assert_eq!(category_of(&spans, "fn"), Some(SyntaxCategory::Keyword));
        assert_eq!(category_of(&spans, "\"hi\""), Some(SyntaxCategory::String));
        assert_eq!(category_of(&spans, "42"), Some(SyntaxCategory::Constant));
        assert_eq!(
            category_of(&spans, "// note\n"),
            Some(SyntaxCategory::Comment)
        );
        // Operators stay uncoloured, so their scope must not fall back to the
        // keyword category.
        assert_eq!(category_of(&spans, "="), None);
    }

    #[test]
    fn spans_count_characters_across_chunks() {
        let syntax = language_for(Some(Path::new("sample.rs")), "text/plain")
            .expect("a syntax for the sample");
        let mut highlighter = Highlighter::new(syntax);
        highlighter.highlight("// 汉字\n");
        let first_chars = "// 汉字\n".chars().count();
        let spans = highlighter.highlight("fn main() {}\n");
        assert!(!spans.is_empty(), "the second chunk must be highlighted");
        assert!(spans.iter().all(|span| span.start >= first_chars));
    }

    #[test]
    fn an_unknown_extension_has_no_syntax() {
        assert!(language_for(Some(Path::new("sample.zzz")), "text/plain").is_none());
    }
}

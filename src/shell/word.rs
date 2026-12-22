use std::ops::{Deref, Range};

use tree_sitter::Node;

use super::{Lang, Scope, Walker, children};

/// Stands in a word for text known only at run time. A private-use character, so grammars read it
/// as an ordinary letter when a word is parsed again as a script.
pub const DYNAMIC: char = '\u{E000}';

pub fn is_dynamic(word: &str) -> bool {
    word.contains(DYNAMIC)
}

#[derive(Debug, Clone)]
pub struct Word {
    pub text: String,
    /// Where the word stands in the command the agent sent; `None` inside a nested script.
    pub place: Option<Range<usize>>,
}

impl Word {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            place: None,
        }
    }
}

impl Deref for Word {
    type Target = String;

    fn deref(&self) -> &String {
        &self.text
    }
}

impl PartialEq<str> for Word {
    fn eq(&self, other: &str) -> bool {
        self.text == other
    }
}

struct Hole {
    start: usize,
    end: usize,
    value: String,
}

impl Walker<'_, '_> {
    pub(super) fn word(&self, node: Node<'_>, scope: &Scope) -> String {
        let mut holes = vec![];
        self.holes(node, scope, &mut holes);
        self.unquote(node, &holes, scope)
    }

    pub(super) fn argument(&self, node: Node<'_>, scope: &Scope) -> Word {
        Word {
            text: self.word(node, scope),
            place: self.nesting.editable.then(|| node.byte_range()),
        }
    }

    pub(super) fn expanded(&self, node: Node<'_>, scope: &Scope) -> String {
        let mut holes = vec![];
        self.holes(node, scope, &mut holes);
        let mut out = String::new();
        let mut at = node.start_byte();
        for hole in holes {
            out.push_str(&self.source[at..hole.start]);
            out.push_str(&hole.value);
            at = hole.end;
        }
        out.push_str(&self.source[at..node.end_byte()]);
        out
    }

    fn holes(&self, node: Node<'_>, scope: &Scope, found: &mut Vec<Hole>) {
        let value = match node.kind() {
            "command_substitution" | "process_substitution" | "arithmetic_expansion" => {
                DYNAMIC.to_string()
            }
            "expansion" | "simple_expansion" | "variable_ref" | "variable_expansion" => {
                let text = self.text(node).trim_start_matches('$');
                let name = text
                    .strip_prefix('{')
                    .and_then(|t| t.strip_suffix('}'))
                    .unwrap_or(text);
                if name.chars().all(|c| c.is_alphanumeric() || c == '_') {
                    scope.var(name)
                } else {
                    DYNAMIC.to_string()
                }
            }
            _ => {
                for child in children(node) {
                    self.holes(child.node, scope, found);
                }
                return;
            }
        };
        found.push(Hole {
            start: node.start_byte(),
            end: node.end_byte(),
            value,
        });
    }

    fn unquote(&self, node: Node<'_>, holes: &[Hole], scope: &Scope) -> String {
        #[derive(PartialEq)]
        enum Quote {
            None,
            Single,
            Double,
            AnsiC,
        }
        let fish = self.lang == Lang::Fish;
        let end = node.end_byte();
        let mut out = String::new();
        let mut quote = Quote::None;
        let mut at = node.start_byte();
        let mut holes = holes.iter().peekable();

        if self.source[at..end].starts_with('~') {
            at += 1;
            if at == end || self.source[at..].starts_with('/') {
                out.push_str(&scope.var("HOME"));
            } else {
                out.push(DYNAMIC);
            }
        }
        while at < end {
            if let Some(hole) = holes.next_if(|h| h.start <= at) {
                out.push_str(&hole.value);
                at = hole.end;
                continue;
            }
            let rest = &self.source[at..end];
            let c = rest.chars().next().expect("at is before end");
            let next = rest[c.len_utf8()..].chars().next();
            at += c.len_utf8();
            match (&quote, c) {
                (Quote::None, '\'') => quote = Quote::Single,
                (Quote::None, '"') => quote = Quote::Double,
                (Quote::None, '$') if !fish && next == Some('\'') => {
                    quote = Quote::AnsiC;
                    at += 1;
                }
                (Quote::None, '$') if !fish && next == Some('"') => {}
                (Quote::Single | Quote::AnsiC, '\'') | (Quote::Double, '"') => quote = Quote::None,
                (Quote::Single, '\\') if fish && matches!(next, Some('\'' | '\\')) => {
                    out.extend(next);
                    at += 1;
                }
                (Quote::Single, _) => out.push(c),
                (Quote::Double, '\\') if !matches!(next, Some('$' | '`' | '"' | '\\' | '\n')) => {
                    out.push(c);
                }
                (_, '\\') => {
                    let Some(escaped) = next else { continue };
                    at += escaped.len_utf8();
                    match escaped {
                        '\n' if quote != Quote::AnsiC => {}
                        'n' if quote == Quote::AnsiC => out.push('\n'),
                        't' if quote == Quote::AnsiC => out.push('\t'),
                        c if quote == Quote::AnsiC && c.is_alphanumeric() => out.push(DYNAMIC),
                        c => out.push(c),
                    }
                }
                _ => out.push(c),
            }
        }
        out
    }
}

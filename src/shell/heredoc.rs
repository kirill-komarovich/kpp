use std::ops::Range;

use tree_sitter::{Node, Tree};

use super::{children, comparison, timed};

const MAX_HEREDOCS: usize = 64;

/// The bash and zsh grammars end a heredoc at any line that starts with its closing word, need
/// that word, and take no pipe after `<<E 2>&1`; the zsh one takes no `$x` after a body's first
/// indent. So they parse a copy without what trips them, where every byte keeps its place. Returns
/// the source, with any missing closing word, and its tree.
pub(super) fn parse(source: &str, mut tree_of: impl FnMut(&[u8]) -> Tree) -> (String, Tree) {
    let mut source = source.to_string();
    let mut copy = source.clone().into_bytes();
    for operator in comparison::operators(&source) {
        let at = operator.start + 1;
        hide(&mut copy, operator, b' ');
        copy[at] = b'=';
    }
    for keyword in timed::keywords(&source) {
        hide(&mut copy, keyword, b' ');
    }
    let mut tree = tree_of(&copy);
    let mut seen = 0;
    let mut line = 0..0;
    for _ in 0..MAX_HEREDOCS {
        let Some(opener) = opener(tree.root_node(), seen) else {
            break;
        };
        seen = opener.end;
        hide(&mut copy, quiet_redirects(&source, opener.end), b' ');
        if opener.start >= line.start {
            let start = line_end(&source, opener.end);
            line = start..start;
        }
        let word = &source[opener.clone()];
        let raw = word.contains(['\'', '"', '\\']);
        let word = word.replace(['\'', '"', '\\'], "");
        let indented = source[..opener.start].trim_end().ends_with("<<-");
        let filler = if word.starts_with('.') { b',' } else { b'.' };
        match closing(&source, line.end, &word, indented) {
            Some(closing) => {
                let body = line.end..closing.start;
                if raw {
                    hide(&mut copy, body, filler);
                } else {
                    let text = source[body.clone()].trim_start();
                    hide(&mut copy, body.start..body.end - text.len(), filler);
                    for text in lines(&source, body) {
                        let line = &source[text.clone()];
                        let start = text.start + line.len() - line.trim_start().len();
                        if source[start..text.end].starts_with(&word) {
                            hide(&mut copy, start..start + word.len(), filler);
                        }
                    }
                }
                line.end = closing.end;
            }
            None => {
                let missing = format!("{word}\n");
                source.push_str(&missing);
                copy.extend(missing.bytes());
                line.end = source.len();
            }
        }
        tree = tree_of(&copy);
    }
    (source, tree)
}

fn opener(node: Node<'_>, from: usize) -> Option<Range<usize>> {
    if node.end_byte() <= from {
        return None;
    }
    if node.kind() == "heredoc_start" && node.start_byte() >= from {
        return Some(node.byte_range()).filter(|range| !range.is_empty());
    }
    children(node)
        .iter()
        .find_map(|child| opener(child.node, from))
}

/// Where the line after the one at `from` starts.
fn line_end(source: &str, from: usize) -> usize {
    let rest = &source[from..];
    rest.match_indices('\n')
        .find(|(at, _)| !rest[..*at].ends_with('\\'))
        .map_or(source.len(), |(at, _)| from + at + 1)
}

fn lines(source: &str, range: Range<usize>) -> impl Iterator<Item = Range<usize>> {
    let mut at = range.start;
    source[range].split_inclusive('\n').map(move |line| {
        let start = at;
        at += line.len();
        start..at
    })
}

fn closing(source: &str, from: usize, word: &str, indented: bool) -> Option<Range<usize>> {
    let after = |line: &Range<usize>| {
        let text = source[line.clone()].trim_end_matches('\n');
        let text = if indented {
            text.trim_start_matches('\t')
        } else {
            text
        };
        text.strip_prefix(word)
    };
    let mut rest = lines(source, from.min(source.len())..source.len());
    let exact = rest.find(|line| after(line) == Some(""));
    exact.or_else(|| {
        lines(source, from.min(source.len())..source.len())
            .find(|line| after(line).is_some_and(|rest| rest.starts_with([')', '`'])))
    })
}

fn quiet_redirects(source: &str, from: usize) -> Range<usize> {
    let mut end = from;
    loop {
        let rest = &source[end..];
        let start = rest.len() - rest.trim_start_matches([' ', '\t']).len();
        match quiet_redirect(&rest[start..]) {
            Some(length) => end += start + length,
            None => return from..end,
        }
    }
}

/// The length of a leading redirect that names no file: `2>&1`, `>/dev/null`.
fn quiet_redirect(text: &str) -> Option<usize> {
    let rest = text
        .strip_prefix('&')
        .unwrap_or_else(|| text.trim_start_matches(|c: char| c.is_ascii_digit()));
    let rest = rest.strip_prefix('>')?;
    let rest = match rest.strip_prefix('&') {
        Some(rest) => rest.strip_prefix(|c: char| c.is_ascii_digit() || c == '-')?,
        None => rest
            .strip_prefix('>')
            .unwrap_or(rest)
            .trim_start_matches([' ', '\t'])
            .strip_prefix("/dev/null")?,
    };
    let ends = rest.starts_with([' ', '\t', '\n', '|', ';', '&', ')']);
    ends.then_some(text.len() - rest.len())
}

fn hide(copy: &mut [u8], range: Range<usize>, filler: u8) {
    for byte in &mut copy[range] {
        if *byte != b'\n' {
            *byte = filler;
        }
    }
}

use std::ops::Range;
use std::sync::Arc;

use unicode_width::UnicodeWidthChar;

use crate::shell::DYNAMIC;

const LONG_LINE: usize = 80;
const CONTEXT: usize = 16;
const MAX_LINES: usize = 3;

/// The parts of a script a finding is about.
#[derive(Debug, Clone)]
pub struct Spot {
    pub source: Arc<str>,
    pub marks: Vec<Range<usize>>,
    /// Whether the script stands inside the command the agent sent, or comes from an alias.
    pub nested: bool,
}

impl Spot {
    /// Quotes the marked lines with carets under the marks. `None` when that would only repeat the
    /// command, which the agent's prompt shows already.
    pub fn excerpt(&self) -> Option<String> {
        let marks = self.joined();
        let whole = self.source.trim();
        let start = self.source.len() - self.source.trim_start().len();
        let covers = |m: &Range<usize>| m.start <= start && start + whole.len() <= m.end;
        if marks.is_empty() || (!self.nested && marks.iter().any(covers)) {
            return None;
        }
        let mut at = 0;
        let mut shown = vec![];
        for line in self.source.split_inclusive('\n') {
            let text = line.trim();
            let from = at + line.len() - line.trim_start().len();
            let to = from + text.len();
            at += line.len();
            let inside: Vec<_> = marks
                .iter()
                .map(|m| m.start.clamp(from, to) - from..m.end.clamp(from, to) - from)
                .filter(|m| !m.is_empty())
                .collect();
            if !inside.is_empty() {
                shown.push(underlined(text, &inside));
            }
        }
        shown.truncate(MAX_LINES);
        (!shown.is_empty()).then(|| shown.join("\n"))
    }

    fn joined(&self) -> Vec<Range<usize>> {
        let mut marks = self.marks.clone();
        marks.sort_by_key(|m| (m.start, m.end));
        let mut joined: Vec<Range<usize>> = vec![];
        for mark in marks {
            match joined.last_mut() {
                Some(last)
                    if mark.start <= last.end
                        || self.source[last.end..mark.start].trim().is_empty() =>
                {
                    last.end = last.end.max(mark.end);
                }
                _ => joined.push(mark),
            }
        }
        joined
    }
}

fn underlined(line: &str, marks: &[Range<usize>]) -> String {
    let long = line.chars().count() > LONG_LINE;
    let mut text = String::from("  ");
    let mut carets = String::from("  ");
    let mut put = |part: &str, under: char| {
        for c in part.chars() {
            let before = text.len();
            match c {
                DYNAMIC => text.push_str("$…"),
                c if c.is_control() => text.push(' '),
                c => text.push(c),
            }
            let width: usize = text[before..].chars().filter_map(char::width).sum();
            carets.extend(std::iter::repeat_n(under, width));
        }
    };
    let mut at = 0;
    for mark in marks {
        let gap = &line[at..mark.start];
        put(&shortened(gap, long, at > 0, true), ' ');
        put(&shortened(&line[mark.clone()], long, true, true), '^');
        at = mark.end;
    }
    put(&shortened(&line[at..], long, true, false), ' ');
    format!("{text}\n{}", carets.trim_end())
}

fn shortened(text: &str, long: bool, head: bool, tail: bool) -> String {
    let count = text.chars().count();
    let head = if head { CONTEXT } else { 0 };
    let tail = if tail { CONTEXT } else { 0 };
    if !long || count <= head + tail + 1 {
        return text.to_string();
    }
    let start: String = text.chars().take(head).collect();
    let end: String = text.chars().skip(count - tail).collect();
    format!("{start}…{end}")
}

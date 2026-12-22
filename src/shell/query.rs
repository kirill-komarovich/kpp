use std::ops::Range;
use std::path::PathBuf;

use streaming_iterator::StreamingIterator;
use tree_sitter::{Node, Query, QueryCursor};

use super::{Lang, Scope, Walker};
use crate::spot::Spot;

#[derive(Default)]
pub struct ShellQuery(Vec<(Lang, Query)>);

impl ShellQuery {
    pub fn add(&mut self, lang: Lang, source: &str) -> Result<(), String> {
        let query = Query::new(&lang.grammar(), source)
            .map_err(|e| format!("the query doesn't fit {}: {e}", lang.name()))?;
        let taken = ["cwd", "project", "settings"];
        if let Some(name) = query.capture_names().iter().find(|n| taken.contains(n)) {
            return Err(format!("a capture can't be named @{name}"));
        }
        self.0.push((lang, query));
        Ok(())
    }
}

#[derive(Debug)]
pub struct QueryMatch {
    pub query: usize,
    pub cwd: Option<PathBuf>,
    pub captures: Vec<Capture>,
    pub spot: Spot,
}

#[derive(Debug, Clone)]
pub struct Capture {
    pub name: String,
    pub kind: String,
    pub text: String,
    pub value: String,
}

pub(super) struct Snapshot {
    pub range: Range<usize>,
    pub scope: Scope,
}

impl Walker<'_, '_> {
    pub(super) fn matches(&mut self, root: Node<'_>, queries: &[ShellQuery], start: &Scope) {
        for (index, query) in queries.iter().enumerate() {
            let Some((_, query)) = query.0.iter().find(|(lang, _)| *lang == self.lang) else {
                continue;
            };
            let mut cursor = QueryCursor::new();
            let mut found = cursor.matches(query, root, self.source.as_bytes());
            while let Some(found) = found.next() {
                let first = found.captures().first();
                let cwd = first
                    .map_or(start, |c| self.scope_at(c.node, start))
                    .cwd
                    .clone();
                let spot = self.spot(first.map(|c| c.node.byte_range()));
                let captures = found.captures().iter().map(|capture| {
                    let node = capture.node;
                    Capture {
                        name: query.capture_names()[capture.index as usize].to_string(),
                        kind: node.kind().to_string(),
                        text: self.text(node).to_string(),
                        value: self.word(node, self.scope_at(node, start)),
                    }
                });
                let captures = captures.collect();
                self.script.matches.push(QueryMatch {
                    query: index,
                    cwd,
                    captures,
                    spot,
                });
            }
        }
    }

    fn scope_at<'s>(&'s self, node: Node<'_>, start: &'s Scope) -> &'s Scope {
        let node = node.byte_range();
        self.snapshots
            .iter()
            .filter(|s| s.range.start <= node.start && node.end <= s.range.end)
            .min_by_key(|s| s.range.len())
            .map_or(start, |s| &s.scope)
    }
}

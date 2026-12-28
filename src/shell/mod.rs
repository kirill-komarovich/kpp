mod comparison;
mod edit;
mod heredoc;
mod query;
mod timed;
mod word;
mod wrappers;
mod zsh;

use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tree_sitter::{Language, Node, Parser};

use crate::spot::Spot;
pub use edit::Edit;
use query::Snapshot;
pub use query::{Capture, QueryMatch, ShellQuery};
pub use word::{DYNAMIC, Word, is_dynamic};

const MAX_DEPTH: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Lang {
    Bash,
    Zsh,
    Fish,
}

impl Lang {
    pub fn named(name: &str) -> Option<Self> {
        match name {
            "sh" | "bash" => Some(Lang::Bash),
            "zsh" => Some(Lang::Zsh),
            "fish" => Some(Lang::Fish),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Lang::Bash => "bash",
            Lang::Zsh => "zsh",
            Lang::Fish => "fish",
        }
    }

    pub fn of_tool() -> Self {
        ["CLAUDE_CODE_SHELL", "SHELL"]
            .iter()
            .filter_map(|name| std::env::var(name).ok())
            .filter_map(|path| Self::named(Path::new(&path).file_name()?.to_str()?))
            .find(|lang| *lang != Lang::Fish)
            .unwrap_or_else(|| {
                let zsh = ["/bin/zsh", "/usr/bin/zsh"];
                if zsh.iter().any(|path| Path::new(path).exists()) {
                    Lang::Zsh
                } else {
                    Lang::Bash
                }
            })
    }

    fn grammar(self) -> Language {
        match self {
            Lang::Bash => tree_sitter_bash::LANGUAGE.into(),
            Lang::Zsh => tree_sitter_zsh::LANGUAGE.into(),
            Lang::Fish => tree_sitter_fish::language(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Call {
    pub argv: Vec<Word>,
    pub source: Arc<str>,
    /// False inside a nested script.
    pub editable: bool,
    pub lang: Lang,
    /// `None` when the folder is known only at run time.
    pub cwd: Option<PathBuf>,
    pub env: HashMap<String, String>,
}

impl Call {
    pub fn program(&self) -> &str {
        let program = self.argv[0].as_str();
        program.rsplit('/').next().unwrap_or(program)
    }

    pub fn spot(&self, words: impl IntoIterator<Item = usize>) -> Spot {
        let places = words
            .into_iter()
            .filter_map(|at| self.argv[at].place.clone());
        Spot {
            source: self.source.clone(),
            marks: places.collect(),
            nested: !self.editable,
        }
    }
}

#[derive(Debug, Default)]
pub struct Script {
    pub calls: Vec<Call>,
    pub matches: Vec<QueryMatch>,
    pub unparsed: Vec<Spot>,
}

pub fn parse(source: &str, lang: Lang, cwd: Option<PathBuf>, queries: &[ShellQuery]) -> Script {
    let nesting = Nesting {
        queries,
        depth: 0,
        editable: true,
    };
    parse_nested(source, lang, cwd, HashMap::new(), nesting)
}

pub fn parse_with(
    source: &str,
    lang: Lang,
    cwd: Option<PathBuf>,
    vars: HashMap<String, String>,
    queries: &[ShellQuery],
) -> Script {
    let nesting = Nesting {
        queries,
        depth: 0,
        editable: false,
    };
    parse_nested(source, lang, cwd, vars, nesting)
}

fn parse_nested(
    source: &str,
    lang: Lang,
    cwd: Option<PathBuf>,
    vars: HashMap<String, String>,
    nesting: Nesting,
) -> Script {
    let mut script = Script::default();
    let mut scope = Scope {
        cwd,
        vars,
        ..Scope::default()
    };
    run(source, lang, &mut scope, &mut script, nesting);
    script
}

#[derive(Clone, Copy)]
struct Nesting<'a> {
    queries: &'a [ShellQuery],
    depth: usize,
    editable: bool,
}

impl Nesting<'_> {
    fn deeper(self) -> Self {
        Self {
            depth: self.depth + 1,
            editable: false,
            ..self
        }
    }
}

#[derive(Debug, Clone, Default)]
struct Scope {
    cwd: Option<PathBuf>,
    previous: Option<PathBuf>,
    stack: Vec<Option<PathBuf>>,
    vars: HashMap<String, String>,
}

impl Scope {
    fn var(&self, name: &str) -> String {
        if let Some(value) = self.vars.get(name) {
            return value.clone();
        }
        let known = match name {
            "HOME" => std::env::var("HOME").ok(),
            "PWD" => self.cwd.as_ref().map(|p| p.to_string_lossy().into_owned()),
            _ => None,
        };
        known.unwrap_or_else(|| DYNAMIC.to_string())
    }

    fn resolve(&self, dir: &str) -> Option<PathBuf> {
        if is_dynamic(dir) {
            return None;
        }
        let dir = PathBuf::from(dir);
        if dir.is_absolute() {
            return Some(dir);
        }
        self.cwd.as_ref().map(|cwd| cwd.join(dir))
    }

    fn enter(&mut self, dir: Option<PathBuf>) {
        self.previous = std::mem::replace(&mut self.cwd, dir);
    }

    fn join(&mut self, other: Scope) {
        if self.cwd != other.cwd {
            self.cwd = None;
        }
        if self.previous != other.previous {
            self.previous = None;
        }
        for (name, value) in other.vars {
            if self.vars.get(&name) != Some(&value) {
                self.vars.insert(name, DYNAMIC.to_string());
            }
        }
    }
}

fn run(source: &str, lang: Lang, scope: &mut Scope, script: &mut Script, nesting: Nesting) {
    if nesting.depth > MAX_DEPTH {
        script.unparsed.push(Spot {
            source: source.into(),
            marks: vec![],
            nested: true,
        });
        return;
    }
    // tree-sitter-fish reports an error for a last line without its newline.
    let source = format!("{source}\n");
    let mut parser = Parser::new();
    parser
        .set_language(&lang.grammar())
        .expect("grammar matches the tree-sitter version");
    let (source, tree) = heredoc::parse(&source, |source| {
        let mut tree_of = |source: &[u8]| {
            let tree = parser.parse(source, None);
            tree.expect("parser has a language")
        };
        match lang {
            Lang::Zsh => tree_of(&zsh::respell(source)),
            _ => tree_of(source),
        }
    });
    let mut walker = Walker {
        source: source.into(),
        lang,
        script,
        nesting,
        snapshots: vec![],
        tails: vec![],
    };
    if tree.root_node().has_error() {
        let spot = walker.spot(error(tree.root_node()));
        walker.script.unparsed.push(spot);
    }
    let start = scope.clone();
    walker.walk(tree.root_node(), scope);
    walker.matches(tree.root_node(), nesting.queries, &start);
}

struct Walker<'a, 't> {
    source: Arc<str>,
    lang: Lang,
    script: &'a mut Script,
    nesting: Nesting<'a>,
    snapshots: Vec<Snapshot>,
    tails: Vec<Tail<'t>>,
}

struct Tail<'t> {
    command: usize,
    more: Vec<Node<'t>>,
    redirects: Vec<Node<'t>>,
}

struct Child<'t> {
    node: Node<'t>,
    field: Option<&'t str>,
}

fn children(node: Node<'_>) -> Vec<Child<'_>> {
    let mut cursor = node.walk();
    let mut found = vec![];
    if cursor.goto_first_child() {
        loop {
            found.push(Child {
                node: cursor.node(),
                field: cursor.field_name(),
            });
            if !cursor.goto_next_sibling() {
                break;
            }
        }
    }
    found
}

fn last_command(node: Node<'_>) -> Option<Node<'_>> {
    match node.kind() {
        "command" => Some(node),
        "list" | "pipeline" | "negated_command" => {
            let count = u32::try_from(node.named_child_count()).ok()?;
            last_command(node.named_child(count.checked_sub(1)?)?)
        }
        _ => None,
    }
}

fn error(node: Node<'_>) -> Option<Range<usize>> {
    if node.is_error() || node.is_missing() {
        return Some(node.byte_range());
    }
    children(node).iter().find_map(|child| error(child.node))
}

fn is_substitution(node: Node<'_>) -> bool {
    matches!(node.kind(), "command_substitution" | "process_substitution")
}

impl<'t> Walker<'_, 't> {
    fn walk(&mut self, node: Node<'t>, scope: &mut Scope) {
        if !self.nesting.queries.is_empty() && node.is_named() {
            self.snapshots.push(Snapshot {
                range: node.byte_range(),
                scope: scope.clone(),
            });
        }
        match node.kind() {
            "command" => self.command(node, scope),
            "redirected_statement" => self.redirected(node, scope),
            "variable_assignment" => {
                self.substitutions(node, scope);
                let (name, value) = self.assignment(node, scope);
                scope.vars.insert(name, value);
            }
            "unset_command" => {
                for child in children(node).iter().filter(|c| c.node.is_named()) {
                    scope.vars.remove(self.text(child.node));
                }
            }
            "subshell"
            | "command_substitution"
            | "process_substitution"
            | "coprocess_statement" => {
                self.walk_children(node, &mut scope.clone());
            }
            "function_definition" => {
                let mut body = scope.clone();
                body.cwd = None;
                self.walk_children(node, &mut body);
            }
            "pipeline" | "pipe" => {
                for child in children(node) {
                    self.walk(child.node, &mut scope.clone());
                }
            }
            "list" | "conditional_execution" => self.and_or(node, scope),
            "if_statement" | "case_statement" | "switch_statement" => self.branches(node, scope),
            "for_statement"
            | "terse_for_statement"
            | "c_style_for_statement"
            | "while_statement"
            | "repeat_statement" => {
                let mut body = scope.clone();
                for child in children(node) {
                    if child.field == Some("variable") {
                        let name = self.text(child.node).to_string();
                        body.vars.insert(name, DYNAMIC.to_string());
                    } else {
                        self.walk(child.node, &mut body);
                    }
                }
                scope.join(body);
            }
            _ => self.walk_children(node, scope),
        }
    }

    fn walk_children(&mut self, node: Node<'t>, scope: &mut Scope) {
        for child in children(node) {
            self.walk(child.node, scope);
        }
    }

    fn and_or(&mut self, node: Node<'t>, scope: &mut Scope) {
        let mut on_failure = false;
        for child in children(node) {
            match child.node.kind() {
                "||" | "or" => on_failure = true,
                "&&" | "and" => on_failure = false,
                _ if on_failure => {
                    let mut other = scope.clone();
                    self.walk(child.node, &mut other);
                    scope.join(other);
                }
                _ => self.walk(child.node, scope),
            }
        }
    }

    fn branches(&mut self, node: Node<'t>, scope: &mut Scope) {
        let mut entry = scope.clone();
        let mut ends = vec![];
        for child in children(node) {
            if matches!(
                child.node.kind(),
                "elif_clause" | "else_if_clause" | "else_clause" | "case_item" | "case_clause"
            ) {
                let mut branch = entry.clone();
                self.walk(child.node, &mut branch);
                ends.push(branch);
            } else {
                self.walk(child.node, scope);
                if child.field == Some("condition") {
                    entry = scope.clone();
                }
            }
        }
        ends.push(entry);
        ends.into_iter().for_each(|end| scope.join(end));
    }

    fn substitutions(&mut self, node: Node<'t>, scope: &Scope) {
        for child in children(node) {
            if is_substitution(child.node) {
                self.walk(child.node, &mut scope.clone());
            } else {
                self.substitutions(child.node, scope);
            }
        }
    }

    fn assignment(&self, node: Node<'t>, scope: &Scope) -> (String, String) {
        let name = node
            .child_by_field_name("name")
            .map_or("", |n| self.text(n))
            .to_string();
        let plain = self.text(node)[name.len()..].starts_with('=');
        let value = match node.child_by_field_name("value") {
            Some(value) if plain && value.kind() != "array" => self.word(value, scope),
            None if plain => String::new(),
            _ => DYNAMIC.to_string(),
        };
        (name, value)
    }

    fn command(&mut self, node: Node<'t>, scope: &mut Scope) {
        self.substitutions(node, scope);
        let mut env = scope.vars.clone();
        let mut argv = vec![];
        let mut stdin = None;
        for child in children(node) {
            match (child.node.kind(), child.field) {
                ("variable_assignment", _) => {
                    let (name, value) = self.assignment(child.node, scope);
                    env.insert(name, value);
                }
                ("herestring_redirect", _) => stdin = self.herestring(child.node, scope),
                (_, Some("name" | "argument")) => argv.push(self.argument(child.node, scope)),
                _ => {}
            }
        }
        if let Some(at) = self.tails.iter().position(|t| t.command == node.id()) {
            let tail = self.tails.remove(at);
            argv.extend(tail.more.iter().map(|n| self.argument(*n, scope)));
            for redirect in tail.redirects {
                self.substitutions(redirect, scope);
                stdin = self.stdin(redirect, scope).or(stdin);
                self.snapshots.push(Snapshot {
                    range: redirect.byte_range(),
                    scope: scope.clone(),
                });
            }
        }
        if self.lang == Lang::Fish {
            while let Some((name, value)) = argv.first().and_then(|a| wrappers::assignment(a)) {
                env.insert(name, value);
                argv.remove(0);
            }
        }
        self.invoke(argv, env, stdin, scope);
    }

    fn herestring(&self, node: Node<'t>, scope: &Scope) -> Option<String> {
        children(node)
            .iter()
            .find(|c| c.node.is_named())
            .map(|c| self.word(c.node, scope))
    }

    fn redirected(&mut self, node: Node<'t>, scope: &mut Scope) {
        let mut more = vec![];
        let mut redirects = vec![];
        let mut then = vec![];
        let mut body = None;
        for child in children(node) {
            match child.node.kind() {
                "file_redirect" => {
                    redirects.push(child.node);
                    // The grammar reads words after a redirect's target as more targets.
                    more.extend(
                        children(child.node)
                            .iter()
                            .filter(|c| c.field == Some("destination"))
                            .skip(1)
                            .map(|c| c.node),
                    );
                }
                "herestring_redirect" => redirects.push(child.node),
                "heredoc_redirect" => {
                    for part in children(child.node) {
                        match (part.node.kind(), part.field) {
                            ("heredoc_body", _) => redirects.push(part.node),
                            ("heredoc_start" | "heredoc_end", _) => {}
                            (_, Some("argument")) => more.push(part.node),
                            _ => then.push(part.node),
                        }
                    }
                }
                _ if child.field == Some("body") => body = Some(child.node),
                _ => {}
            }
        }
        match body.and_then(last_command) {
            Some(command) => self.tails.push(Tail {
                command: command.id(),
                more,
                redirects,
            }),
            None => {
                for redirect in redirects {
                    self.substitutions(redirect, scope);
                }
            }
        }
        for node in body.into_iter().chain(then) {
            self.walk(node, scope);
        }
    }

    fn stdin(&self, redirect: Node<'t>, scope: &Scope) -> Option<String> {
        match redirect.kind() {
            "heredoc_body" => Some(self.expanded(redirect, scope)),
            "herestring_redirect" => self.herestring(redirect, scope),
            _ => None,
        }
    }

    fn spot(&self, mark: Option<Range<usize>>) -> Spot {
        Spot {
            source: self.source.clone(),
            marks: mark.into_iter().collect(),
            nested: !self.nesting.editable,
        }
    }

    fn text(&self, node: Node<'t>) -> &str {
        &self.source[node.byte_range()]
    }
}

#[cfg(test)]
mod tests;

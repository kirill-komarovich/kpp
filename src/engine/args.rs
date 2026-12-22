use std::collections::HashMap;

use crate::shell::Word;

use super::pattern::Pattern;

#[derive(Debug, Clone, Default)]
pub struct Spec {
    pub valued: Vec<String>,
    pub abbreviated: bool,
}

#[derive(Debug, Default)]
pub struct Programs(HashMap<String, Spec>);

impl Programs {
    pub fn add(&mut self, pattern: &Pattern, spec: Spec) {
        let mut paths = pattern.programs.clone();
        for choices in &pattern.words {
            paths = paths
                .iter()
                .flat_map(|path| choices.iter().map(move |c| format!("{path} {c}")))
                .collect();
        }
        for path in paths {
            self.0.insert(path, spec.clone());
        }
    }
}

#[derive(Debug, Clone)]
pub struct Opt {
    pub name: String,
    pub value: Option<String>,
    /// Its index among all arguments.
    pub at: usize,
    depth: usize,
}

#[derive(Debug, Clone)]
pub struct Args {
    options: Vec<Opt>,
    positionals: Vec<String>,
    places: Vec<usize>,
    abbreviated: bool,
    skipped: usize,
}

impl Args {
    /// An option before the subcommand means something else after it (`git -C dir`, `git switch
    /// -C name`), so each subcommand has its own spec.
    pub fn read(program: &str, args: &[Word], specs: &Programs) -> Self {
        let root = specs.0.get(program).cloned().unwrap_or_default();
        let mut found = Self {
            options: vec![],
            positionals: vec![],
            places: vec![],
            abbreviated: root.abbreviated,
            skipped: 0,
        };
        let mut valued = root.valued;
        let mut path = program.to_string();
        let mut words = args.iter().map(|word| word.as_str()).enumerate();
        while let Some((at, word)) = words.next() {
            let depth = found.positionals.len();
            let mut add = |name: &str, value: Option<String>| {
                found.options.push(Opt {
                    name: name.to_string(),
                    value,
                    at,
                    depth,
                });
            };
            let takes_value = |name: &str| valued.iter().any(|v| v == name);
            if word == "--" {
                add(word, None);
                for (at, word) in words {
                    found.positionals.push(word.to_string());
                    found.places.push(at);
                }
                break;
            }
            if !word.starts_with('-') || word == "-" {
                found.positionals.push(word.to_string());
                found.places.push(at);
                path = format!("{path} {word}");
                match specs.0.get(&path) {
                    Some(spec) => valued = spec.valued.clone(),
                    None if depth == 0 => valued = vec![],
                    None => {}
                }
                continue;
            }
            if takes_value(word) {
                add(word, words.next().map(|(_, value)| value.to_string()));
                continue;
            }
            match word.split_once('=') {
                Some((name, value)) => add(name, Some(value.to_string())),
                None => add(word, None),
            }
            if word.starts_with("--") || word.chars().count() == 2 {
                continue;
            }
            for (start, letter) in word.char_indices().skip(1) {
                let name = format!("-{letter}");
                let rest = &word[start + letter.len_utf8()..];
                if takes_value(&name) {
                    let value = if rest.is_empty() {
                        words.next().map(|(_, value)| value.to_string())
                    } else {
                        Some(rest.to_string())
                    };
                    add(&name, value);
                    break;
                }
                add(&name, None);
            }
        }
        found
    }

    pub fn after(mut self, words: usize) -> Self {
        self.skipped = words;
        self
    }

    /// Indexes, among all arguments, of the words the pattern matched.
    pub fn matched(&self) -> &[usize] {
        &self.places[..self.skipped]
    }

    pub fn positionals(&self) -> &[String] {
        &self.positionals[self.skipped..]
    }

    /// The nth word after the pattern's, from 1, and its index among all arguments.
    pub fn positional(&self, n: usize) -> Option<(&str, usize)> {
        let at = self.skipped + n.checked_sub(1)?;
        Some((self.positionals.get(at)?, *self.places.get(at)?))
    }

    pub fn globals(&self) -> impl Iterator<Item = &Opt> {
        self.options.iter().filter(|o| o.depth == 0)
    }

    pub fn find(&self, flag: &str) -> Option<&Opt> {
        self.options.iter().find(|o| {
            let abbreviates = self.abbreviated
                && o.name.starts_with("--")
                && o.name.len() >= 4
                && flag.starts_with(&o.name);
            o.depth >= self.skipped && (o.name == flag || abbreviates)
        })
    }
}

use crate::shell::{Call, is_dynamic};

use super::args::{Args, Programs};

#[derive(Debug, Clone)]
pub struct Pattern {
    pub programs: Vec<String>,
    pub words: Vec<Vec<String>>,
    flags: Vec<Vec<String>>,
}

pub struct Match {
    pub args: Args,
    pub words: Vec<String>,
    /// Indexes, among all arguments, of the flags the pattern matched.
    pub flags: Vec<usize>,
    pub label: String,
    /// False when the program or a word is known only at run time.
    pub certain: bool,
}

impl Pattern {
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut parts = text.split_whitespace().map(|part| {
            let choices: Vec<String> = part.split('|').map(String::from).collect();
            if choices.iter().any(String::is_empty) {
                return Err(format!("\"{text}\" has an empty choice in {part}"));
            }
            let dashes = choices.iter().filter(|c| c.starts_with('-')).count();
            if dashes != 0 && dashes != choices.len() {
                return Err(format!("\"{text}\" mixes a flag and a word in {part}"));
            }
            Ok(choices)
        });
        let programs = parts.next().ok_or("an empty pattern")??;
        let rest = parts.collect::<Result<Vec<_>, _>>()?;
        let (flags, words) = rest.into_iter().partition(|c| c[0].starts_with('-'));
        Ok(Self {
            programs,
            words,
            flags,
        })
    }

    pub fn find(&self, call: &Call, specs: &Programs) -> Option<Match> {
        let program = call.program();
        let guessed = is_dynamic(program);
        if !guessed && !self.programs.iter().any(|p| p == program) {
            return None;
        }
        if guessed && self.words.is_empty() {
            return None;
        }
        let args = if guessed {
            Args::read(&self.programs[0], &call.argv[1..], specs)
        } else {
            Args::read(program, &call.argv[1..], specs)
        };
        let mut certain = !guessed;
        let mut words = vec![];
        for (choices, word) in self.words.iter().zip(args.positionals()) {
            if !choices.contains(word) {
                if guessed || !is_dynamic(word) {
                    return None;
                }
                certain = false;
            }
            words.push(word.clone());
        }
        if words.len() < self.words.len() {
            return None;
        }
        let args = args.after(words.len());
        let flags = self
            .flags
            .iter()
            .map(|choices| {
                choices
                    .iter()
                    .find_map(|flag| Some((flag, args.find(flag)?.at)))
            })
            .collect::<Option<Vec<_>>>()?;
        let label = std::iter::once(if guessed { &self.programs[0] } else { program })
            .chain(words.iter().map(String::as_str))
            .chain(flags.iter().map(|(flag, _)| flag.as_str()))
            .collect::<Vec<_>>()
            .join(" ");
        Some(Match {
            label: readable(&label),
            flags: flags.into_iter().map(|(_, at)| at).collect(),
            args,
            words,
            certain,
        })
    }

    pub fn mentioned_in(&self, source: &str) -> bool {
        let mut tokens = source
            .split(|c: char| !c.is_alphanumeric() && !matches!(c, '-' | '_' | '.'))
            .skip_while(|t| !self.programs.iter().any(|p| p == t));
        tokens.next().is_some()
            && self
                .words
                .iter()
                .all(|choices| tokens.any(|t| choices.iter().any(|c| c == t)))
    }
}

pub fn readable(text: &str) -> String {
    text.replace(crate::shell::DYNAMIC, "$…")
}

#[cfg(test)]
mod tests {
    use super::super::args::Spec;
    use super::*;
    use crate::shell::{Lang, parse};

    fn finds(pattern: &str, command: &str) -> Option<(String, bool)> {
        let mut specs = Programs::default();
        let valued = |options: &[&str]| Spec {
            valued: options.iter().map(|o| o.to_string()).collect(),
            abbreviated: true,
        };
        specs.add(&Pattern::parse("git").unwrap(), valued(&["-C", "-c"]));
        specs.add(
            &Pattern::parse("git commit|push").unwrap(),
            valued(&["-m", "-o"]),
        );
        let script = parse(command, Lang::Bash, None, &[]);
        Pattern::parse(pattern)
            .unwrap()
            .find(&script.calls[0], &specs)
            .map(|m| (m.label, m.certain))
    }

    #[track_caller]
    fn hit(pattern: &str, command: &str, label: &str) {
        assert_eq!(
            finds(pattern, command),
            Some((label.into(), true)),
            "{command}"
        );
    }

    #[track_caller]
    fn miss(pattern: &str, command: &str) {
        assert_eq!(finds(pattern, command), None, "{command}");
    }

    #[test]
    fn words_lead_in_order() {
        hit("git push", "/usr/bin/git -C push push origin", "git push");
        hit("git checkout|switch", "git switch x", "git switch");
        miss("git push", "git log push");
        miss("git worktree add", "git worktree list add");
    }

    #[test]
    fn flags_match_anywhere_after_the_words() {
        let force = "git push -f|--force";
        hit(force, "git push origin x --force", "git push --force");
        hit(force, "git push -uf", "git push -f");
        hit(force, "git push --forc", "git push --force");
        hit(force, "git push --force=x", "git push --force");
        miss(force, "git push -o --force");
        miss(force, "git push -ofoo");
        miss(force, "git push -- --force");
        miss("git switch -c", "git -c a=b switch x");
        hit(
            "terraform apply -auto-approve",
            "terraform apply -auto-approve",
            "terraform apply -auto-approve",
        );
    }

    #[test]
    fn unknown_parts_match_uncertainly() {
        assert_eq!(
            finds("git push", "$g push"),
            Some(("git push".into(), false))
        );
        assert_eq!(finds("git push", "git $v"), Some(("git $…".into(), false)));
        miss("git push", "$g $v");
        miss("git", "$g push");
    }

    #[test]
    fn bad_patterns_are_refused() {
        assert!(Pattern::parse(" ").is_err());
        assert!(Pattern::parse("git push|").is_err());
        assert!(Pattern::parse("git push|-f").is_err());
    }
}

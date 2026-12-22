mod args;
mod repo;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::shell::{self, Call, DYNAMIC, Lang, is_dynamic};
use crate::verdict::Verdict;
use args::Args;
use repo::{Head, Place, Repo, words};

const MAX_ALIASES: usize = 8;

const GUARDED: &[&str] = &[
    "am",
    "branch",
    "checkout",
    "cherry-pick",
    "clean",
    "commit",
    "fetch",
    "merge",
    "pull",
    "push",
    "rebase",
    "reset",
    "restore",
    "revert",
    "switch",
    "update-ref",
    "worktree",
];

const COMMON: &[&str] = &[
    "add",
    "blame",
    "config",
    "describe",
    "diff",
    "for-each-ref",
    "grep",
    "init",
    "log",
    "ls-files",
    "ls-remote",
    "merge-base",
    "remote",
    "rev-list",
    "rev-parse",
    "show",
    "stash",
    "status",
    "symbolic-ref",
    "tag",
];

#[derive(Default)]
pub struct Git {
    repos: HashMap<PathBuf, Repo>,
}

struct Invocation {
    dir: Option<PathBuf>,
    options: Vec<String>,
    config: HashMap<String, String>,
    verb: String,
    args: Vec<String>,
}

impl Invocation {
    fn read(call: &Call) -> Option<Self> {
        let mut dir = call.cwd.clone();
        let mut options = vec![];
        let mut config = HashMap::new();
        for (name, option) in [("GIT_DIR", "--git-dir"), ("GIT_WORK_TREE", "--work-tree")] {
            if let Some(value) = call.env.get(name) {
                options.push(format!("{option}={value}"));
            }
        }
        let mut words = call.argv[1..].iter();
        let verb = loop {
            let word = words.next()?;
            let (option, mut value) = match word.split_once('=') {
                Some((option, value)) if word.starts_with("--") => (option, Some(value)),
                _ => (word.as_str(), None),
            };
            if matches!(
                option,
                "-C" | "-c"
                    | "--git-dir"
                    | "--work-tree"
                    | "--namespace"
                    | "--config-env"
                    | "--super-prefix"
                    | "--attr-source"
            ) && value.is_none()
            {
                value = Some(words.next()?);
            }
            match (option, value) {
                ("--help" | "-h" | "--version" | "-v", _) => return None,
                ("-C", Some(path)) if is_dynamic(path) => dir = None,
                ("-C", Some(path)) if Path::new(path).is_absolute() => dir = Some(path.into()),
                ("-C", Some(path)) => dir = dir.map(|d| d.join(path)),
                ("-c", Some(setting)) => {
                    let (key, value) = setting.split_once('=').unwrap_or((setting, "true"));
                    config.insert(key.to_lowercase(), value.to_string());
                }
                ("--git-dir" | "--work-tree", Some(path)) => {
                    options.push(format!("{option}={path}"));
                }
                _ if option.starts_with('-') => {}
                _ => break word.clone(),
            }
        };
        if options.iter().any(|o| is_dynamic(o)) {
            dir = None;
        }
        Some(Self {
            dir,
            options,
            config,
            verb,
            args: words.cloned().collect(),
        })
    }

    fn place(&self) -> Option<Place> {
        let dir = self.dir.clone().filter(|d| d.is_dir())?;
        Some(Place {
            dir,
            options: self.options.clone(),
        })
    }
}

enum Where<'a> {
    Repo(&'a mut Repo),
    NoRepo,
    Unknown,
}

impl Where<'_> {
    fn allows(&self, key: &str) -> bool {
        let env = std::env::var("AGENT_GIT_ALLOW").unwrap_or_default();
        words(&env).any(|w| w == key) || matches!(self, Where::Repo(repo) if repo.allows(key))
    }
}

impl Git {
    pub fn mentioned_in(source: &str) -> bool {
        let mut words = source
            .split(|c: char| !c.is_alphanumeric() && c != '-' && c != '_')
            .skip_while(|w| *w != "git");
        words.any(|w| GUARDED.contains(&w))
    }

    pub fn check(&mut self, call: &Call) -> Verdict {
        self.check_alias(call, 0)
    }

    pub fn check_worktree(&mut self, cwd: Option<PathBuf>) -> Verdict {
        self.check(&Call {
            argv: ["git", "worktree", "add"].map(String::from).to_vec(),
            cwd,
            env: HashMap::new(),
        })
    }

    fn check_alias(&mut self, call: &Call, depth: usize) -> Verdict {
        let program = call.argv[0].rsplit('/').next().unwrap_or_default();
        let guessed = is_dynamic(program);
        if program != "git" && !guessed {
            return Verdict::default();
        }
        let Some(invocation) = Invocation::read(call) else {
            return Verdict::default();
        };
        let verb = invocation.verb.as_str();
        if GUARDED.contains(&verb) {
            let verdict = self.check_verb(&invocation);
            return if guessed {
                verdict.denials_as_asks()
            } else {
                verdict
            };
        }
        if guessed || COMMON.contains(&verb) {
            return Verdict::default();
        }
        if is_dynamic(verb) {
            return Verdict::asking("git with a subcommand known only at run time");
        }
        let key = format!("alias.{}", verb.to_lowercase());
        let alias = invocation
            .config
            .get(&key)
            .cloned()
            .or_else(|| invocation.place()?.git(&["config", "--get", &key]));
        match alias {
            Some(_) if depth == MAX_ALIASES => Verdict::asking(format!("git {verb}")),
            Some(alias) => self.expand(&alias, &invocation, depth),
            None => Verdict::default(),
        }
    }

    fn expand(&mut self, alias: &str, invocation: &Invocation, depth: usize) -> Verdict {
        let shell = alias.strip_prefix('!');
        let source = shell.map_or_else(|| format!("git {alias}"), str::to_string);
        let dir = if shell.is_some() {
            invocation.place().and_then(|place| {
                let top = place.git(&["rev-parse", "--show-toplevel"]);
                top.map(PathBuf::from).or(Some(place.dir))
            })
        } else {
            invocation.dir.clone()
        };
        let mut script = shell::parse(&source, Lang::Bash, dir);
        if let Some(last) = script.calls.last_mut() {
            last.argv.extend(invocation.args.iter().cloned());
        }
        let mut verdict = Verdict::default();
        for mut call in script.calls {
            let options = invocation.options.iter().cloned();
            if call.argv[0] == "git" {
                call.argv.splice(1..1, options);
            }
            verdict.merge(self.check_alias(&call, depth + 1));
        }
        if verdict.is_pass() && script.unparsed.iter().any(|s| Self::mentioned_in(s)) {
            verdict.ask(format!("git {}", invocation.verb));
        }
        verdict
    }

    fn find(&mut self, invocation: &Invocation) -> Where<'_> {
        let Some(place) = invocation.place() else {
            return Where::Unknown;
        };
        match Repo::git_dir(&place) {
            Some(git_dir) => Where::Repo(
                self.repos
                    .entry(git_dir.clone())
                    .or_insert_with(|| Repo::open(&place, &git_dir)),
            ),
            None => Where::NoRepo,
        }
    }

    fn check_verb(&mut self, invocation: &Invocation) -> Verdict {
        let verb = invocation.verb.as_str();
        let args = Args(&invocation.args);
        let mut verdict = Verdict::default();
        if matches!(
            invocation.args.first().map(String::as_str),
            Some("-h" | "--help")
        ) {
            return verdict;
        }
        let mut place = self.find(invocation);

        if let Some((what, key)) = gate(verb, &args)
            && !place.allows(key)
        {
            verdict.gate(format!("git {what}"), key);
        }
        match &mut place {
            Where::Repo(repo) => {
                if verb == "commit"
                    && verdict.is_pass()
                    && let Some(branch) = repo.asks_on_head()
                {
                    verdict.ask(format!("commit on {branch}"));
                }
                if repo.is_squash_only() {
                    squash_only(verb, &args, repo, &mut verdict);
                }
                follow(verb, &args, repo);
            }
            Where::Unknown if moves_head(verb) || verb == "push" => {
                verdict.ask(format!("git {verb} in a folder kpp can't work out"));
            }
            Where::Unknown | Where::NoRepo => {}
        }
        verdict
    }
}

fn moves_head(verb: &str) -> bool {
    matches!(
        verb,
        "merge" | "rebase" | "cherry-pick" | "revert" | "am" | "pull" | "reset"
    )
}

fn gate(verb: &str, args: &Args) -> Option<(&'static str, &'static str)> {
    let subcommand = args.0.first().map(String::as_str);
    match verb {
        "commit" => Some(("commit", "commit")),
        "checkout" => Some(("checkout", "checkout")),
        "switch" => Some(("switch", "checkout")),
        "worktree" if subcommand == Some("add") => Some(("worktree add", "worktree")),
        "reset" if args.long("--hard") => Some(("reset --hard", "reset")),
        "push" if is_forced_push(args) => Some(("push --force", "force-push")),
        "clean" => {
            let force = args.long("--force") || args.short('f', "e");
            let dry = args.long("--dry-run") || args.short('n', "e");
            (force && !dry).then_some(("clean -f", "clean"))
        }
        "restore" => {
            let staged = args.long("--staged") || args.short('S', "s");
            let worktree = args.long("--worktree") || args.short('W', "s");
            (!staged || worktree).then_some(("restore", "restore"))
        }
        _ => None,
    }
}

const PUSH_VALUED: &[&str] = &["-o", "--push-option", "--repo", "--receive-pack", "--exec"];

fn is_dry_push(args: &Args) -> bool {
    args.long("--dry-run") || args.short('n', "o")
}

fn refspecs<'a>(args: &Args<'a>, valued: &[&str]) -> Vec<&'a str> {
    args.positionals(valued).into_iter().skip(1).collect()
}

fn is_forced_push(args: &Args) -> bool {
    !is_dry_push(args)
        && (args.long("--force")
            || args.long("--force-with-lease")
            || args.long("--mirror")
            || args.short('f', "o")
            || refspecs(args, PUSH_VALUED)
                .iter()
                .any(|r| r.starts_with('+')))
}

fn squash_only(verb: &str, args: &Args, repo: &Repo, verdict: &mut Verdict) {
    if verb == "push" && !is_dry_push(args) {
        check_push(args, repo, verdict);
    }
    for branch in moved_branches(verb, args, repo) {
        if repo.protects(&branch) {
            verdict.deny(format!(
                "{branch} moves only by git merge --squash <branch> && git commit"
            ));
        }
    }

    let branch = match &repo.head {
        Head::On(branch) if repo.protects(branch) => branch,
        Head::Unknown if moves_head(verb) || verb == "commit" => {
            verdict.ask(format!("git {verb} on a branch kpp can't work out"));
            return;
        }
        _ => return,
    };
    match verb {
        "merge" if !args.exactly("--squash") && !args.exactly("--abort") => verdict.deny(format!(
            "on {branch}, merge only with git merge --squash <branch>, then git commit -m '<subject>'"
        )),
        "commit" if !repo.squashing => verdict.deny(format!(
            "on {branch}, commit only a squash: git merge --squash <branch> first; commit on a branch otherwise"
        )),
        "rebase" | "cherry-pick" | "revert" | "am" | "pull" => verdict.deny(only_squash(branch)),
        "reset" if !args.exactly("--merge") => verdict.deny(only_squash(branch)),
        _ => {}
    }
}

fn only_squash(branch: &str) -> String {
    format!(
        "on {branch}, only git merge --squash and its commit (git reset --merge drops a squash)"
    )
}

fn check_push(args: &Args, repo: &Repo, verdict: &mut Verdict) {
    let refspecs = refspecs(args, PUSH_VALUED);
    let every = ["--all", "--branches", "--mirror"];
    if every.iter().any(|option| args.long(option)) {
        verdict.ask("pushing every branch");
        return;
    }
    let targets = if refspecs.is_empty() {
        vec!["HEAD"]
    } else {
        refspecs
    };
    for target in targets {
        let target = target.trim_start_matches('+');
        let target = target.split_once(':').map_or(target, |(_, to)| to);
        let branch = match (target, &repo.head) {
            ("HEAD" | "@", Head::On(branch)) => branch,
            ("HEAD" | "@", Head::Detached) => continue,
            ("HEAD" | "@", Head::Unknown) => "a branch kpp can't work out",
            _ => target,
        };
        if repo.protects(branch) {
            verdict.ask(format!("pushing {branch}"));
        } else if is_dynamic(branch) || (*branch != *target && repo.head == Head::Unknown) {
            verdict.ask("pushing a branch kpp can't work out");
        }
    }
}

fn moved_branches(verb: &str, args: &Args, repo: &Repo) -> Vec<String> {
    let owned = |names: Vec<&str>| names.into_iter().map(String::from).collect::<Vec<_>>();
    match verb {
        "update-ref" => owned(args.positionals(&["-m"]).into_iter().take(1).collect()),
        "checkout" => owned(args.value_of(&["-B"]).into_iter().collect()),
        "switch" => owned(
            args.value_of(&["-C", "--force-create"])
                .into_iter()
                .collect(),
        ),
        "fetch" | "pull" => refspecs(args, &["-j", "--depth", "-o"])
            .iter()
            .filter_map(|r| r.split_once(':'))
            .map(|(_, to)| to.to_string())
            .collect(),
        "branch" => {
            let names = args.positionals(&["-u", "--set-upstream-to"]);
            let has = |short, long| args.short(short, "u") || args.long(long);
            if has('d', "--delete") || has('D', "--delete") {
                owned(names)
            } else if has('m', "--move") || has('M', "--move") {
                let mut names = owned(names);
                if let (1, Head::On(branch)) = (names.len(), &repo.head) {
                    names.push(branch.clone());
                }
                names
            } else if has('c', "--copy") || has('C', "--copy") {
                owned(names.into_iter().rev().take(1).collect())
            } else if has('f', "--force") {
                owned(names.into_iter().take(1).collect())
            } else {
                vec![]
            }
        }
        _ => vec![],
    }
}

fn follow(verb: &str, args: &Args, repo: &mut Repo) {
    match verb {
        "merge" if args.exactly("--squash") => repo.squashing = true,
        "commit" => repo.squashing = false,
        "reset" if args.exactly("--merge") => repo.squashing = false,
        "checkout" | "switch" => {
            let create = [
                "-b",
                "-B",
                "-c",
                "-C",
                "--create",
                "--force-create",
                "--orphan",
            ];
            if let Some(name) = args.value_of(&create) {
                if name.contains(DYNAMIC) {
                    repo.head = Head::Unknown;
                } else {
                    repo.create_branch(name);
                }
                return;
            }
            if args.long("--detach") || (verb == "switch" && args.short('d', "")) {
                repo.head = Head::Detached;
                return;
            }
            let targets = args.positionals(&[]);
            let [target] = targets[..] else { return };
            if args.0.iter().any(|a| a == "--") {
                return;
            }
            if is_dynamic(target) {
                repo.head = Head::Unknown;
            } else if args.long("--track") || args.short('t', "") {
                let name = target.split_once('/').map_or(target, |(_, name)| name);
                repo.create_branch(name);
            } else {
                repo.move_head(target);
            }
        }
        _ => {}
    }
}

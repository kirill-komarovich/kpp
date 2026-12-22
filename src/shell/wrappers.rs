use std::collections::HashMap;
use std::path::Path;

use super::{Call, DYNAMIC, Lang, Scope, Walker, Word, is_dynamic, run};

type Env = HashMap<String, String>;

pub(super) fn assignment(word: &str) -> Option<(String, String)> {
    let (name, value) = word.split_once('=')?;
    let mut chars = name.chars();
    let starts_well = chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_');
    (starts_well && chars.all(|c| c.is_ascii_alphanumeric() || c == '_'))
        .then(|| (name.to_string(), value.to_string()))
}

fn joined(words: &[Word]) -> String {
    let words: Vec<&str> = words.iter().map(|word| word.as_str()).collect();
    words.join(" ")
}

fn after_options<'a>(args: &'a [Word], valued: &[&str]) -> &'a [Word] {
    let mut at = 0;
    while let Some(arg) = args.get(at) {
        if arg == "--" {
            return &args[at + 1..];
        }
        if !arg.starts_with('-') || arg == "-" {
            break;
        }
        at += if valued.contains(&arg.as_str()) { 2 } else { 1 };
    }
    args.get(at..).unwrap_or_default()
}

fn take_assignments<'a>(mut args: &'a [Word], env: &mut Env) -> &'a [Word] {
    while let Some((name, value)) = args.first().and_then(|a| assignment(a)) {
        env.insert(name, value);
        args = &args[1..];
    }
    args
}

impl Walker<'_, '_> {
    pub(super) fn invoke(
        &mut self,
        mut argv: Vec<Word>,
        mut env: Env,
        stdin: Option<String>,
        scope: &mut Scope,
    ) {
        let Some(first) = argv.first_mut() else {
            return;
        };
        if self.lang == Lang::Zsh && first.starts_with('=') {
            first.text.remove(0);
        }
        self.script.calls.push(Call {
            argv: argv.clone(),
            source: self.source.clone(),
            editable: self.nesting.editable,
            lang: self.lang,
            cwd: scope.cwd.clone(),
            env: env.clone(),
        });
        let name = Path::new(argv[0].as_str())
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        let args = &argv[1..];
        let inner: &[Word] = match name.as_str() {
            "cd" | "pushd" | "popd" => return change_dir(&name, args, scope),
            "set" if self.lang == Lang::Fish => return fish_set(args, scope),
            "read" => {
                for var in args.iter().filter(|a| !a.starts_with('-')) {
                    scope.vars.insert(var.text.clone(), DYNAMIC.to_string());
                }
                return;
            }
            "eval" => {
                let source = joined(args);
                return run(
                    &source,
                    self.lang,
                    scope,
                    self.script,
                    self.nesting.deeper(),
                );
            }
            "sh" | "bash" | "zsh" | "dash" | "ksh" | "fish" => {
                if let Some(source) = shell_script(args, stdin) {
                    let lang = match name.as_str() {
                        "fish" => Lang::Fish,
                        "zsh" => Lang::Zsh,
                        _ => Lang::Bash,
                    };
                    let mut inner = scope.clone();
                    inner.vars = env;
                    run(
                        &source,
                        lang,
                        &mut inner,
                        self.script,
                        self.nesting.deeper(),
                    );
                }
                return;
            }
            "find" => return self.find(args, env, scope),
            "command" if args.first().is_some_and(|a| a == "-v" || a == "-V") => return,
            "command" | "builtin" | "noglob" | "nocorrect" | "nohup" | "setsid" | "time" => {
                after_options(args, &["-f", "-o"])
            }
            "exec" => after_options(args, &["-a"]),
            "caffeinate" => after_options(args, &["-t", "-w"]),
            "nice" => after_options(args, &["-n"]),
            "stdbuf" => after_options(args, &["-i", "-o", "-e"]),
            "timeout" | "gtimeout" => {
                after_options(args, &["-k", "-s", "--kill-after", "--signal"])
                    .get(1..)
                    .unwrap_or_default()
            }
            "sudo" | "doas" => {
                let valued = ["-u", "-g", "-h", "-p", "-C", "-T", "-U", "-D", "-r", "-t"];
                take_assignments(after_options(args, &valued), &mut env)
            }
            "env" => {
                if let Some(at) = args.iter().position(|a| a == "-S" || a == "--split-string") {
                    let source = joined(&args[at + 1..]);
                    return run(
                        &source,
                        Lang::Bash,
                        &mut scope.clone(),
                        self.script,
                        self.nesting.deeper(),
                    );
                }
                let valued = ["-u", "-C", "-P", "--unset", "--chdir"];
                let rest = after_options(args, &valued);
                let options = &args[..args.len() - rest.len()];
                let dir = options.iter().enumerate().find_map(|(i, a)| {
                    a.strip_prefix("--chdir=").map(str::to_string).or_else(|| {
                        (a == "-C" || a == "--chdir")
                            .then(|| options.get(i + 1).map(|dir| dir.text.clone()))
                            .flatten()
                    })
                });
                let rest = take_assignments(rest, &mut env).to_vec();
                let mut inner = scope.clone();
                if let Some(dir) = dir {
                    inner.cwd = scope.resolve(&dir);
                }
                return self.invoke(rest, env, stdin, &mut inner);
            }
            "xargs" => {
                let valued = [
                    "-I", "-n", "-P", "-L", "-d", "-E", "-s", "-a", "-J", "-R", "-S",
                ];
                let mut rest = after_options(args, &valued).to_vec();
                if !rest.is_empty() {
                    rest.push(Word::new(DYNAMIC));
                }
                return self.invoke(rest, env, None, &mut scope.clone());
            }
            "mise" if args.first().is_some_and(|a| a == "exec" || a == "x") => args
                .iter()
                .position(|a| a == "--")
                .map_or(&[], |at| &args[at + 1..]),
            _ => return,
        };
        let inner = inner.to_vec();
        self.invoke(inner, env, stdin, scope);
    }

    fn find(&mut self, args: &[Word], env: Env, scope: &Scope) {
        let mut rest = args;
        while let Some(at) = rest
            .iter()
            .position(|a| matches!(a.as_str(), "-exec" | "-execdir" | "-ok" | "-okdir"))
        {
            let command = &rest[at + 1..];
            let end = command
                .iter()
                .position(|a| a == ";" || a == "+")
                .unwrap_or(command.len());
            let argv = command[..end]
                .iter()
                .map(|a| Word {
                    text: a.replace("{}", &DYNAMIC.to_string()),
                    place: a.place.clone(),
                })
                .collect();
            let mut inner = scope.clone();
            if rest[at].ends_with("dir") {
                inner.cwd = None;
            }
            self.invoke(argv, env.clone(), None, &mut inner);
            rest = &command[end..];
        }
    }
}

fn shell_script(args: &[Word], stdin: Option<String>) -> Option<String> {
    let mut takes_script = false;
    let mut at = 0;
    while let Some(arg) = args.get(at) {
        if let Some(source) = arg.strip_prefix("--command=") {
            return Some(source.to_string());
        }
        if arg == "--" {
            at += 1;
            break;
        }
        if !arg.starts_with(['-', '+']) {
            break;
        }
        takes_script |= arg == "--command" || (!arg.starts_with("--") && arg.contains('c'));
        let valued = matches!(
            arg.as_str(),
            "-o" | "+o" | "-O" | "+O" | "--rcfile" | "--init-file"
        );
        at += if valued { 2 } else { 1 };
    }
    match args.get(at) {
        Some(source) if takes_script => Some(source.text.clone()),
        Some(_) => None,
        None => stdin,
    }
}

fn change_dir(name: &str, args: &[Word], scope: &mut Scope) {
    let target = args
        .iter()
        .find(|a| !a.starts_with('-') || a.as_str() == "-")
        .map(|a| a.as_str());
    match (name, target) {
        ("popd", _) => {
            let dir = scope.stack.pop().flatten();
            scope.enter(dir);
        }
        ("pushd", None) => {
            if let Some(dir) = scope.stack.pop() {
                scope.stack.push(scope.cwd.clone());
                scope.enter(dir);
            }
        }
        (_, Some("-")) => {
            let dir = scope.previous.clone();
            scope.enter(dir);
        }
        (_, target) => {
            let home = scope.var("HOME");
            let dir = scope.resolve(target.unwrap_or(&home));
            if name == "pushd" {
                scope.stack.push(scope.cwd.clone());
            }
            scope.enter(dir);
        }
    }
}

fn fish_set(args: &[Word], scope: &mut Scope) {
    let words = after_options(args, &[]);
    let Some((name, values)) = words.split_first() else {
        return;
    };
    let options = &args[..args.len() - words.len()];
    let short = |c: char| {
        options
            .iter()
            .any(|o| !o.starts_with("--") && o.contains(c))
    };
    if short('q') || short('S') {
        return;
    }
    if short('e') {
        scope.vars.remove(&name.text);
        return;
    }
    let value = match values {
        [value] if !short('a') && !short('p') && !is_dynamic(name) => value.text.clone(),
        _ => DYNAMIC.to_string(),
    };
    scope.vars.insert(name.text.clone(), value);
}

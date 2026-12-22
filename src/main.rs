mod claude;
mod engine;
mod shell;
mod spot;
mod verdict;

use std::fs::File;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use engine::Engine;
use shell::Lang;
use verdict::Verdict;

const USAGE: &str = "usage: kpp claude < hook-event.json
       kpp check [--shell bash|zsh|fish] [--cwd DIR] [COMMAND]";

const STACK: usize = 256 * 1024 * 1024;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.split_first() {
        Some((mode, [])) if mode == "claude" => hook(),
        Some((mode, rest)) if mode == "check" => check(rest),
        _ => usage(),
    }
}

fn usage() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(2)
}

fn guarded<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(work)
        .ok()?
        .join()
        .ok()
}

fn claim_stdout() -> std::io::Result<File> {
    let answers = rustix::io::dup(rustix::stdio::stdout())?;
    rustix::stdio::dup2_stdout(rustix::stdio::stderr())?;
    Ok(File::from(answers))
}

fn asking(reason: impl Into<String>) -> claude::Checked {
    claude::Checked {
        verdict: Verdict::asking(reason),
        input: None,
    }
}

fn hook() -> ExitCode {
    let Ok(mut answers) = claim_stdout() else {
        return ExitCode::from(2);
    };
    let checked = guarded(|| {
        let mut input = String::new();
        std::io::stdin()
            .read_to_string(&mut input)
            .map_err(|e| e.to_string())?;
        claude::check(&input)
    });
    let checked = match checked {
        Some(Ok(checked)) => checked,
        Some(Err(problem)) => asking(format!("kpp couldn't read the hook event: {problem}")),
        None => asking("kpp crashed on this call"),
    };
    match claude::answer(checked).map(|answer| writeln!(answers, "{answer}")) {
        Some(Err(_)) => ExitCode::from(2),
        _ => ExitCode::SUCCESS,
    }
}

fn check(args: &[String]) -> ExitCode {
    let mut shell = Lang::of_tool();
    let mut cwd = std::env::current_dir().ok();
    let mut command = None;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--shell" => match args.next().and_then(|name| Lang::named(name)) {
                Some(lang) => shell = lang,
                None => return usage(),
            },
            "--cwd" => match args.next().map(std::fs::canonicalize) {
                Some(Ok(dir)) => cwd = Some(dir),
                _ => return usage(),
            },
            _ if command.is_none() => command = Some(arg.clone()),
            _ => return usage(),
        }
    }
    let checked = guarded(move || check_command(command.as_deref(), shell, cwd));
    checked.unwrap_or_else(|| {
        eprintln!("kpp crashed on this command");
        ExitCode::FAILURE
    })
}

fn check_command(command: Option<&str>, shell: Lang, cwd: Option<PathBuf>) -> ExitCode {
    let engine = Engine::load();
    let mut edited = None;
    if let Some(command) = command {
        edited = engine.check_source(command, shell, cwd);
    } else {
        println!("{}", engine.summary());
    }
    match engine.verdict().result() {
        Some((decision, reason)) => println!("{}: {reason}", decision.word()),
        None if command.is_some() => println!("pass"),
        None => {}
    }
    if let Some(edited) = edited {
        println!("runs as: {edited}");
    }
    ExitCode::SUCCESS
}

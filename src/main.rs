mod claude;
mod git;
mod shell;
mod verdict;

use std::io::Read;
use std::panic;
use std::process::ExitCode;

use verdict::Verdict;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args != ["claude"] {
        eprintln!("usage: kpp claude < hook-event.json");
        return ExitCode::from(2);
    }
    panic::set_hook(Box::new(|_| {}));
    let verdict = panic::catch_unwind(|| {
        let mut input = String::new();
        std::io::stdin()
            .read_to_string(&mut input)
            .map_err(|e| e.to_string())?;
        claude::check(&input)
    });
    let verdict = match verdict {
        Ok(Ok(verdict)) => verdict,
        Ok(Err(problem)) => {
            Verdict::asking(format!("kpp couldn't read the hook event ({problem})"))
        }
        Err(_) => Verdict::asking("kpp crashed on this call; it"),
    };
    if let Some(answer) = claude::answer(&verdict) {
        println!("{answer}");
    }
    ExitCode::SUCCESS
}

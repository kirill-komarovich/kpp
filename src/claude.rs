use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::git::Git;
use crate::shell::{self, Lang};
use crate::verdict::{Decision, Verdict};

pub fn check(input: &str) -> Result<Verdict, String> {
    let event: Value = serde_json::from_str(input).map_err(|e| e.to_string())?;
    let tool = event["tool_name"].as_str().ok_or("no tool_name")?;
    let cwd = event["cwd"].as_str().map(PathBuf::from);
    let mut git = Git::default();
    let mut verdict = Verdict::default();
    match tool {
        "Bash" => {
            let command = event["tool_input"]["command"]
                .as_str()
                .ok_or("no command")?;
            let script = shell::parse(command, tool_shell(), cwd);
            for call in &script.calls {
                verdict.merge(git.check(call));
            }
            if verdict.is_pass() && script.unparsed.iter().any(|s| Git::mentioned_in(s)) {
                verdict.ask("a git command kpp couldn't parse");
            }
        }
        "EnterWorktree" => verdict.merge(git.check_worktree(cwd)),
        "Agent" if event["tool_input"]["isolation"] == "worktree" => {
            verdict.merge(git.check_worktree(cwd));
        }
        _ => {}
    }
    Ok(verdict)
}

pub fn answer(verdict: &Verdict) -> Option<Value> {
    let (decision, reason) = match verdict.decision() {
        Decision::Pass => return None,
        Decision::Ask(reason) => ("ask", reason),
        Decision::Deny(reason) => ("deny", reason),
    };
    Some(json!({"hookSpecificOutput": {
        "hookEventName": "PreToolUse",
        "permissionDecision": decision,
        "permissionDecisionReason": reason,
    }}))
}

fn tool_shell() -> Lang {
    ["CLAUDE_CODE_SHELL", "SHELL"]
        .iter()
        .filter_map(|name| std::env::var(name).ok())
        .find_map(|path| match Path::new(&path).file_name()?.to_str()? {
            "bash" => Some(Lang::Bash),
            "zsh" => Some(Lang::Zsh),
            _ => None,
        })
        .unwrap_or_else(|| {
            if ["/bin/zsh", "/usr/bin/zsh"]
                .iter()
                .any(|p| Path::new(p).exists())
            {
                Lang::Zsh
            } else {
                Lang::Bash
            }
        })
}

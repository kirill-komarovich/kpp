use std::path::PathBuf;

use serde_json::{Value, json};

use crate::engine::Engine;
use crate::shell::Lang;
use crate::verdict::Verdict;

pub fn check(input: &str) -> Result<Verdict, String> {
    let event: Value = serde_json::from_str(input).map_err(|e| e.to_string())?;
    let tool = event["tool_name"].as_str().ok_or("no tool_name")?;
    let cwd = event["cwd"].as_str().map(PathBuf::from);
    let makes_worktree = tool == "EnterWorktree"
        || (tool == "Agent" && event["tool_input"]["isolation"] == "worktree");
    if tool != "Bash" && !makes_worktree {
        return Ok(Verdict::default());
    }
    let engine = Engine::load();
    if makes_worktree {
        engine.check_source("git worktree add", Lang::Bash, cwd);
    } else {
        let command = event["tool_input"]["command"]
            .as_str()
            .ok_or("no command")?;
        engine.check_source(command, Lang::of_tool(), cwd);
    }
    Ok(engine.verdict())
}

pub fn answer(verdict: &Verdict) -> Option<Value> {
    let (decision, reason) = verdict.result()?;
    Some(json!({"hookSpecificOutput": {
        "hookEventName": "PreToolUse",
        "permissionDecision": decision.word(),
        "permissionDecisionReason": format!("kpp: {reason}"),
    }}))
}

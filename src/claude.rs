use std::path::PathBuf;

use serde_json::{Value, json};

use crate::engine::Engine;
use crate::shell::Lang;
use crate::verdict::Verdict;

#[derive(Default)]
pub struct Checked {
    pub verdict: Verdict,
    pub input: Option<Value>,
}

pub fn check(input: &str) -> Result<Checked, String> {
    let event: Value = serde_json::from_str(input).map_err(|e| e.to_string())?;
    let tool = event["tool_name"].as_str().ok_or("no tool_name")?;
    let cwd = event["cwd"].as_str().map(PathBuf::from);
    let makes_worktree = tool == "EnterWorktree"
        || (tool == "Agent" && event["tool_input"]["isolation"] == "worktree");
    if tool != "Bash" && !makes_worktree {
        return Ok(Checked::default());
    }
    let engine = Engine::load();
    let mut input = None;
    if makes_worktree {
        engine.check_source("git worktree add", Lang::Bash, cwd);
    } else {
        let command = event["tool_input"]["command"]
            .as_str()
            .ok_or("no command")?;
        if let Some(edited) = engine.check_source(command, Lang::of_tool(), cwd) {
            let mut whole = event["tool_input"].clone();
            whole["command"] = edited.into();
            input = Some(whole);
        }
    }
    Ok(Checked {
        verdict: engine.verdict(),
        input,
    })
}

pub fn answer(checked: Checked) -> Option<Value> {
    let mut answer = json!({"hookEventName": "PreToolUse"});
    let result = checked.verdict.result();
    if result.is_none() && checked.input.is_none() {
        return None;
    }
    if let Some(input) = checked.input {
        answer["updatedInput"] = input;
    }
    if let Some((decision, reason)) = result {
        answer["permissionDecision"] = decision.word().into();
        answer["permissionDecisionReason"] = format!("kpp: {reason}").into();
    }
    Some(json!({"hookSpecificOutput": answer}))
}

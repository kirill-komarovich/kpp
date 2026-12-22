use std::io::Write;
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};
use tempfile::TempDir;

struct Config(TempDir);

impl Config {
    fn new(init: &str) -> Self {
        let dir = TempDir::new().unwrap();
        let init = format!("local kpp = require \"kpp\"\n{init}");
        std::fs::write(dir.path().join("init.lua"), init).unwrap();
        Self(dir)
    }

    fn kpp(&self, args: &[&str], input: &str) -> Output {
        let mut child = Command::new(env!("CARGO_BIN_EXE_kpp"))
            .args(args)
            .env("KPP_CONFIG", self.0.path())
            .env("CLAUDE_CODE_SHELL", "/bin/zsh")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(input.as_bytes()).unwrap();
        drop(stdin);
        child.wait_with_output().unwrap()
    }

    fn hook(&self, event: &str) -> (String, String) {
        let out = self.kpp(&["claude"], event);
        assert!(out.status.success());
        if out.stdout.is_empty() {
            return ("pass".into(), String::new());
        }
        let answer: Value = serde_json::from_slice(&out.stdout).unwrap();
        let answer = &answer["hookSpecificOutput"];
        let text = |key: &str| answer[key].as_str().unwrap().to_string();
        (text("permissionDecision"), text("permissionDecisionReason"))
    }

    fn bash(&self, command: &str) -> (String, String) {
        let event =
            json!({"tool_name": "Bash", "cwd": self.0.path(), "tool_input": {"command": command}});
        self.hook(&event.to_string())
    }

    #[track_caller]
    fn gives(&self, command: &str, decision: &str, reason: &str) {
        let expected = (decision.to_string(), reason.to_string());
        assert_eq!(self.bash(command), expected, "{command}");
    }

    #[track_caller]
    fn asks_about(&self, command: &str, part: &str) {
        let (decision, reason) = self.bash(command);
        assert_eq!(decision, "ask", "{command}");
        assert!(reason.contains(part), "{reason}");
    }
}

#[test]
fn simple_rules_write_their_own_reason() {
    let config = Config::new(
        r#"kpp.deny "terraform destroy"
kpp.ask "git push -f|--force"
kpp.deny { "npm publish", hint = "CI publishes; push a tag instead" }
kpp.ask "sudo""#,
    );
    config.gives(
        "terraform destroy",
        "deny",
        "kpp: terraform destroy: denied by init.lua:2",
    );
    config.gives(
        "cd x && sh -c 'git push origin --force'",
        "ask",
        "kpp: git push --force: needs approval by init.lua:3",
    );
    config.gives(
        "npm publish",
        "deny",
        "kpp: npm publish: denied by init.lua:4. CI publishes; push a tag instead",
    );
    config.gives("sudo ls", "ask", "kpp: sudo: needs approval by init.lua:5");
    config.gives("git push; terraform plan", "pass", "");
    config.gives(
        "$tf destroy",
        "ask",
        "kpp: maybe terraform destroy: needs approval by init.lua:2",
    );
    config.gives(
        "git push -f; npm publish",
        "deny",
        "kpp: npm publish: denied by init.lua:4. CI publishes; push a tag instead",
    );
    config.gives(
        "terraform destroy \"x",
        "deny",
        "kpp: terraform destroy: denied by init.lua:2",
    );
    config.asks_about("echo terraform $(destroy \"x", "syntax error");
}

#[test]
fn functions_see_the_call() {
    let config = Config::new(
        r#"kpp.program("git", { valued = { "-C" } })
kpp.program("git commit", { valued = { "-m" } })
kpp.on("git commit", function(call)
  assert(call.program == "git" and call.words[1] == "commit")
  return "ask", table.concat({
    call.cwd, call.globals[1].value, call:value("-m"), call:positionals()[1],
    tostring(call:has("-a", "--all")), call.env.X, (call:run { "echo", "ran" }),
  }, ",")
end)
kpp.on("ls", function() end)"#,
    );
    config.gives(
        "cd /; X=1 git -C d commit -am msg file",
        "ask",
        "kpp: git commit: /,d,msg,file,true,1,ran (needs approval by init.lua:4)",
    );
    config.gives("ls", "pass", "");
}

#[test]
fn a_call_expands_into_other_commands() {
    let config = Config::new(
        r#"kpp.deny "rm -r"
kpp.on("just", function(call) call:expand("cd sub; rm", { args = call:positionals() }) end)
kpp.on("loop", function(call) call:expand("loop") end)"#,
    );
    config.gives("just -- -r", "deny", "kpp: rm -r: denied by init.lua:2");
    config.gives("just x", "pass", "");
    config.asks_about("loop", "expands into itself");
}

#[test]
fn queries_see_nested_scripts_and_values() {
    let config = Config::new(
        r#"kpp.query("(file_redirect destination: (_) @to)", function(m)
  if m.to:value():match("%.env$") then return "deny", m.to:value() end
end)
kpp.query({ zsh = "(variable_ref) @var" }, function(m)
  if m.var:text() == "$SECRET" then return "ask", m.var:kind() end
end)"#,
    );
    let denied = "kpp: \"$f\": .env (denied by init.lua:2)";
    config.gives("f=.env; echo x > \"$f\"", "deny", denied);
    config.gives("bash -c 'f=.env; echo x > \"$f\"'", "deny", denied);
    config.gives("echo x > /dev/null", "pass", "");
    config.asks_about("echo $SECRET", "variable_ref");
}

#[test]
fn broken_rules_ask() {
    let ask = |init: &str, part: &str| Config::new(init).asks_about("ls", part);
    ask("kpp.ask(", "init.lua:");
    ask("kpp.aks 'x'", "init.lua:2");
    ask("kpp.ask { 'x', hnt = 'y' }", "unknown key \"hnt\"");
    ask("kpp.query('(nope) @x', print)", "doesn't fit bash");
    ask(
        "kpp.on('ls', function() error('boom') end)",
        "init.lua:2: boom",
    );
    ask("kpp.on('ls', function() return 'dney' end)", "not dney");
    ask("kpp.on('ls', function() os.exit(0) end)", "init.lua:2");
}

#[test]
fn a_rule_cannot_break_the_answer_by_printing() {
    let config =
        Config::new("kpp.on('ls', function() print('hi') io.write('x') return 'deny' end)");
    config.gives("ls", "deny", "kpp: ls: denied by init.lua:2");
}

#[test]
fn unknown_folders_stop_run() {
    let config = Config::new("kpp.on('ls', function(call) call:run { 'pwd' } end)");
    config.gives("cd /; ls", "pass", "");
    config.asks_about("cd $x; ls", "known only at run time");
}

#[test]
fn modules_load_from_the_lua_folder() {
    let config = Config::new("require 'mine'");
    std::fs::create_dir(config.0.path().join("lua")).unwrap();
    let module = "require('kpp').deny 'ls'";
    std::fs::write(config.0.path().join("lua/mine.lua"), module).unwrap();
    config.gives("ls", "deny", "kpp: ls: denied by lua/mine.lua:1");
}

#[test]
fn worktree_tools_read_as_git_worktree_add() {
    let config = Config::new("kpp.ask 'git worktree add'");
    let tool = |name: &str, input: Value| {
        config
            .hook(&json!({"tool_name": name, "tool_input": input}).to_string())
            .0
    };
    assert_eq!(tool("EnterWorktree", json!({})), "ask");
    assert_eq!(tool("Agent", json!({"isolation": "worktree"})), "ask");
    assert_eq!(tool("Agent", json!({})), "pass");
    assert_eq!(config.hook("not json").0, "ask");
}

#[test]
fn check_prints_the_verdict() {
    let config = Config::new("kpp.deny 'ls'");
    let check = |args: &[&str]| {
        let out = config.kpp(&[&["check"], args].concat(), "");
        String::from_utf8(out.stdout).unwrap()
    };
    assert_eq!(check(&["ls"]), "deny: ls: denied by init.lua:2\n");
    assert_eq!(check(&["--shell", "fish", "pwd"]), "pass\n");
    assert!(check(&[]).starts_with("1 rules in "));
}

#[test]
fn an_endless_rule_asks() {
    Config::new("kpp.on('ls', function() while true do end end)").asks_about("ls", "too long");
}

#[test]
fn an_endless_program_asks() {
    let config = Config::new("kpp.on('ls', function(c) c:run { 'sleep', '60' } end)");
    config.asks_about("ls", "too long");
}

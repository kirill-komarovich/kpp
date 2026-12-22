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
        "kpp: git push --force: needs approval by init.lua:3
  git push origin --force
  ^^^^^^^^        ^^^^^^^",
    );
    config.gives(
        "npm publish",
        "deny",
        "kpp: npm publish: denied by init.lua:4. CI publishes; push a tag instead",
    );
    config.gives(
        "sudo ls",
        "ask",
        "kpp: sudo: needs approval by init.lua:5\n  sudo ls\n  ^^^^",
    );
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
        "kpp: git commit: /,d,msg,file,true,1,ran (needs approval by init.lua:4)
  cd /; X=1 git -C d commit -am msg file
            ^^^      ^^^^^^^^^^",
    );
    config.gives("ls", "pass", "");
}

#[test]
fn an_ask_points_at_the_problem() {
    let config = Config::new(
        r#"kpp.ask "git push -f|--force"
kpp.on("git reset", function(call) if call:has("--hard") then return "ask" end end)
kpp.on("git pf", function(call) call:expand("git push -f", { args = call:positionals() }) end)
kpp.query("(file_redirect destination: (_) @to)", function(m)
  if m.to:value():match("%.env$") then return "ask" end
end)
kpp.on("boom", function() error("no") end)
kpp.deny "dd"
kpp.on("web", function(call) if call:positional(1) == "tabs" then return "ask" end end)"#,
    );
    let points = |command: &str, excerpt: &str| {
        let (decision, reason) = config.bash(command);
        assert_eq!(decision, "ask", "{command}");
        let shown = reason.split_once('\n').map_or("", |(_, shown)| shown);
        assert_eq!(shown, excerpt, "{command}: {reason}");
    };
    points("git push -f", "");
    points("  git push -f\n", "");
    points(
        "cd a && git push -uf origin x",
        "  cd a && git push -uf origin x\n          ^^^^^^^^^^^^",
    );
    points(
        "git reset -q --hard",
        "  git reset -q --hard\n  ^^^^^^^^^    ^^^^^^",
    );
    points("ls && git pf x", "  git push -f\n  ^^^^^^^^^^^");
    points(
        "ls\n  git push origin \\\n    --force\nls",
        "  git push origin \\\n  ^^^^^^^^\n  --force\n  ^^^^^^^",
    );
    points(
        "git push -f a; git push -f b",
        "  git push -f a; git push -f b\n  ^^^^^^^^^^^    ^^^^^^^^^^^",
    );
    points("echo 🚀 é > .env", "  echo 🚀 é > .env\n              ^^^^");
    points(
        "bash -c \"git push $x -f\"",
        "  git push $… -f\n  ^^^^^^^^    ^^",
    );
    points("ls; boom", "  ls; boom\n      ^^^^");
    points(
        "ls; web -q tabs x",
        "  ls; web -q tabs x\n      ^^^    ^^^^",
    );
    points(
        &format!(
            "echo {}; git push {} -f {}",
            "a".repeat(90),
            "b".repeat(90),
            "c".repeat(90)
        ),
        "  …aaaaaaaaaaaaaa; git push bbbbbbbbbbbbbbb…bbbbbbbbbbbbbbb -f ccccccccccccccc…\n                   ^^^^^^^^                                 ^^",
    );
    let (_, both) = config.bash("git push -f a; git reset --hard b");
    assert_eq!(
        both,
        "kpp: git push -f: needs approval by init.lua:2
  git push -f a; git reset --hard b
  ^^^^^^^^^^^
git reset: needs approval by init.lua:3
  git push -f a; git reset --hard b
                 ^^^^^^^^^^^^^^^^"
    );
    config.gives("ls; dd x", "deny", "kpp: dd: denied by init.lua:9");
}

#[test]
fn a_syntax_error_is_pointed_at() {
    let config = Config::new("kpp.ask 'git push'");
    config.asks_about(
        "ls; echo git push )",
        "\n  ls; echo git push )\n                    ^",
    );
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

fn repo(config: &Config, path: &str) {
    std::fs::create_dir_all(config.0.path().join(path).join(".git")).unwrap();
}

#[test]
fn settings_follow_the_project_a_command_runs_in() {
    let config = Config::new(
        r#"local root = os.getenv "KPP_CONFIG"
kpp.projects {
  [root .. "/work"] = { name = "work" },
  [root .. "/work/*-infra"] = { name = "infra" },
  [root .. "/work/x-infra"] = { name = "x" },
}
kpp.on("show", function(call)
  return "ask", (call.project or "none"):match "[^/]*$" .. " " .. tostring(call.settings.name)
end)
kpp.on("other", function(call)
  local project, settings = kpp.project(call.cwd .. "/work/a")
  return "ask", project:match "[^/]*$" .. " " .. settings.name
end)
kpp.query("(file_redirect) @to", function(m)
  return "ask", m.project:match "[^/]*$" .. " " .. m.settings.name
end)"#,
    );
    for path in [
        "work/a",
        "work/deep/b",
        "work/x-infra",
        "work/y-infra",
        "else",
    ] {
        repo(&config, path);
    }
    let root = config.0.path();
    std::fs::create_dir_all(root.join("work/a/src")).unwrap();
    std::fs::create_dir_all(root.join("work/plain")).unwrap();
    std::fs::create_dir_all(root.join("work/a/.git/worktrees/w")).unwrap();
    std::fs::write(root.join("work/a/.git/worktrees/w/commondir"), "../..\n").unwrap();
    std::fs::create_dir(root.join("w")).unwrap();
    let link = format!(
        "gitdir: {}\n",
        root.join("work/a/.git/worktrees/w").display()
    );
    std::fs::write(root.join("w/.git"), link).unwrap();

    for (command, expected) in [
        ("cd work/a/src && show", "a work"),
        ("cd work/deep/b && show", "b work"),
        ("cd work/x-infra && show", "x-infra x"),
        ("cd work/y-infra && show", "y-infra infra"),
        ("cd w && show", "a work"),
        ("cd else && show", "else nil"),
        ("cd work/plain && show", "none work"),
        ("cd $x && show", "none nil"),
        ("other", "a work"),
        ("cd work/a && echo > f", "a work"),
    ] {
        config.asks_about(command, &format!(": {expected} ("));
    }
}

#[test]
fn bad_projects_ask() {
    let ask = |init: &str, part: &str| Config::new(init).asks_about("ls", part);
    ask("kpp.projects { ['work'] = {} }", "must start with");
    ask("kpp.projects { ['~/work'] = true }", "init.lua:2");
    ask(
        "kpp.query('(word) @project', print)",
        "can't be named @project",
    );
}

#[test]
fn rules_edit_commands() {
    let config = Config::new(
        r#"kpp.program("web", { valued = { "-s" } })
kpp.on("web open", function(call) call:insert("--profile", "it's me") end)
kpp.on("web repl", function(call) call:replace("env", "ID=1", "/x y/repl") end)
kpp.on("two", function(call) call:insert("a") call:insert("b") end)
kpp.on("clash", function(call) call:replace("a") call:replace("b") end)
kpp.ask "rm"
kpp.deny "dd""#,
    );
    let edited = |command: &str| {
        let event = json!({"tool_name": "Bash", "tool_input": {"command": command, "timeout": 5}});
        let out = config.kpp(&["claude"], &event.to_string());
        let answer: Value = serde_json::from_slice(&out.stdout).unwrap();
        let answer = answer["hookSpecificOutput"].clone();
        let input = &answer["updatedInput"];
        assert!(input.is_null() || input["timeout"] == 5);
        let decision = answer["permissionDecision"].as_str().unwrap_or("none");
        (
            decision.to_string(),
            input["command"].as_str().unwrap_or("-").to_string(),
        )
    };
    for (command, decision, result) in [
        (
            "web open 'u r l'",
            "none",
            r"web open --profile 'it'\''s me' 'u r l'",
        ),
        (
            "web -s open open x",
            "none",
            r"web -s open open --profile 'it'\''s me' x",
        ),
        (
            "cd /; timeout 5 \"web\"  open x | tail",
            "none",
            r#"cd /; timeout 5 "web"  open --profile 'it'\''s me' x | tail"#,
        ),
        (
            "web -s 1 repl -e 'x' <<< y",
            "none",
            "env ID=1 '/x y/repl' -s 1 -e 'x' <<< y",
        ),
        (
            "é=1; web repl; web repl",
            "none",
            "é=1; env ID=1 '/x y/repl'; env ID=1 '/x y/repl'",
        ),
        ("two c", "none", "two a b c"),
        ("rm x; two", "ask", "rm x; two a b"),
        ("dd; two", "deny", "dd; two a b"),
        ("sh -c 'web repl'", "ask", "-"),
        ("$w repl", "ask", "-"),
        ("clash", "ask", "a"),
    ] {
        assert_eq!(
            edited(command),
            (decision.into(), result.into()),
            "{command}"
        );
    }
    config.gives(
        "sh -c 'web repl'",
        "ask",
        "kpp: web repl: a rule changes this command, so run it directly, spelled out (needs approval by init.lua:4)\n  web repl\n  ^^^^^^^^",
    );
    config.asks_about("$w repl", "run it directly, spelled out");
    config.asks_about("clash", "two rules edit the same words");
}

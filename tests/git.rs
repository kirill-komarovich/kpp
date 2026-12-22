use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use serde_json::{Value, json};
use tempfile::TempDir;

struct Bench {
    root: TempDir,
}

const GIT_CONFIG: &str = r#"[user]
	name = t
	email = t@example.invalid
[init]
	defaultBranch = master
[alias]
	ci = commit
	fph = push --force-with-lease
	undo = reset --soft HEAD^
	wip = !git add . && git commit -m wip
	loop = loop
"#;

impl Bench {
    fn new() -> Self {
        let bench = Self {
            root: TempDir::new().unwrap(),
        };
        std::fs::write(bench.path("gitconfig"), GIT_CONFIG).unwrap();
        for repo in ["plain", "squash"] {
            std::fs::create_dir(bench.path(repo)).unwrap();
            bench.git(repo, &["init", "-q"]);
            bench.git(repo, &["commit", "-q", "--allow-empty", "-m", "first"]);
            bench.git(repo, &["branch", "feat"]);
        }
        bench.git("squash", &["config", "agent.squashOnly", "master"]);
        bench.git("squash", &["config", "agent.allow", "commit,checkout"]);
        std::fs::create_dir(bench.path("empty")).unwrap();
        bench
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    fn isolated(&self, program: &str) -> Command {
        let mut command = Command::new(program);
        command
            .env("GIT_CONFIG_GLOBAL", self.path("gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("CLAUDE_CODE_SHELL", "/bin/zsh")
            .env_remove("AGENT_GIT_ALLOW");
        command
    }

    fn git(&self, repo: &str, args: &[&str]) {
        let status = self
            .isolated("git")
            .arg("-C")
            .arg(self.path(repo))
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    fn send(&self, input: &str) -> (String, String) {
        let mut child = self
            .isolated(env!("CARGO_BIN_EXE_kpp"))
            .arg("claude")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success());
        if out.stdout.is_empty() {
            return ("pass".into(), String::new());
        }
        let answer: Value = serde_json::from_slice(&out.stdout).unwrap();
        let answer = &answer["hookSpecificOutput"];
        let text = |key: &str| answer[key].as_str().unwrap().to_string();
        (text("permissionDecision"), text("permissionDecisionReason"))
    }

    fn tool(&self, repo: &str, tool: &str, input: Value) -> (String, String) {
        let event = json!({"tool_name": tool, "cwd": self.path(repo), "tool_input": input});
        self.send(&event.to_string())
    }

    #[track_caller]
    fn check(&self, repo: &str, expected: &str, commands: &[&str]) {
        for command in commands {
            let command = command.replace("ROOT", self.root.path().to_str().unwrap());
            let (decision, reason) = self.tool(repo, "Bash", json!({"command": command}));
            assert_eq!(decision, expected, "{repo}: {command}\n{reason}");
        }
    }
}

#[test]
fn asks_before_guarded_commands() {
    Bench::new().check(
        "plain",
        "ask",
        &[
            "git commit -m x",
            "\"git\" commit -m x",
            "/usr/bin/git commit -m x",
            "git -c user.name=\"a b\" commit -m x",
            "git --git-dir .git commit -m x",
            "git \\\ncommit -m x",
            "g=git; $g commit -m x",
            "$g commit -m x",
            "git $verb",
            "sh -c \"git commit -m x\"",
            "git commit -m \"unclosed",
            "git checkout feat",
            "git switch -c new",
            "git worktree add ../w",
            "git reset --hard",
            "git reset --har HEAD^",
            "git push --force",
            "git push -uf origin feat",
            "git push --force-with-lease=feat origin feat",
            "git push origin +feat",
            "git clean -fdx",
            "git restore .",
            "git restore --staged --worktree .",
        ],
    );
}

#[test]
fn aliases_are_expanded() {
    let bench = Bench::new();
    bench.check(
        "plain",
        "ask",
        &[
            "git ci -m x",
            "git fph",
            "git wip",
            "git -c alias.x=commit x",
            "git loop",
        ],
    );
    bench.check("squash", "deny", &["git undo", "git wip"]);
}

#[test]
fn passes_everything_else() {
    Bench::new().check(
        "plain",
        "pass",
        &[
            "echo \"git commit\"",
            "grep -rn \"git commit\" .",
            "git log --grep commit",
            "git log --oneline # then git checkout",
            "cat <<EOF\ngit commit\nEOF",
            "git status; ls",
            "git commit --help",
            "git reset HEAD file",
            "git push origin feat",
            "git push --dry-run --force",
            "git clean -nfd",
            "git restore --staged file",
            "git worktree list",
            "git merge feat",
            "$tool \"$file\"",
            "echo \"unclosed",
        ],
    );
}

#[test]
fn a_repo_allows_what_it_lists() {
    let bench = Bench::new();
    let allow = "commit checkout worktree reset force-push clean restore";
    bench.git("plain", &["config", "agent.allow", allow]);
    bench.check(
        "plain",
        "pass",
        &[
            "git commit -m x",
            "git checkout feat",
            "git worktree add ../w",
            "git reset --hard",
            "git push -f",
            "git clean -fdx",
            "git restore .",
        ],
    );
    bench.check(
        "plain",
        "ask",
        &[
            "cd ROOT/empty && git commit -m x",
            "cd $x && git commit -m x",
        ],
    );
    bench.check(
        "empty",
        "pass",
        &[
            "git -C ../plain commit -m x",
            "cd ../plain && git commit -m x",
        ],
    );
}

#[test]
fn ask_branches_still_ask() {
    let bench = Bench::new();
    bench.git("plain", &["config", "agent.allow", "commit checkout"]);
    bench.git(
        "plain",
        &["config", "agent.askBranches", "master release/*"],
    );
    bench.check(
        "plain",
        "ask",
        &[
            "git commit -m x",
            "git checkout --detach && git commit -m x",
            "git switch -c release/1 && git commit -m x",
            "git switch $b && git commit -m x",
        ],
    );
    bench.check(
        "plain",
        "pass",
        &[
            "git switch feat && git commit -m x",
            "git checkout -b new; git commit -m x",
        ],
    );
}

#[test]
fn squash_only_branches_move_only_by_squash() {
    let bench = Bench::new();
    bench.check(
        "squash",
        "deny",
        &[
            "git commit -m x",
            "git merge feat",
            "git merge feat; echo merge --squash",
            "git -C ROOT/plain status; git commit -m x",
            "git switch feat && git switch master && git commit -m x",
            "git merge --squash feat && git commit -m x && git commit -m y",
            "git rebase feat",
            "git pull",
            "git reset HEAD^",
            "git update-ref refs/heads/master feat",
            "git branch -f master feat",
            "git branch -D master",
            "git branch -m old",
            "git switch feat; git checkout -B master",
            "git fetch . feat:master",
        ],
    );
    bench.check(
        "squash",
        "pass",
        &[
            "git merge --squash feat && git commit -m x",
            "git merge --abort",
            "git reset --merge",
            "git switch feat && git commit -m x",
            "git switch -c new && git commit -m x && git rebase master",
            "git branch -f feat master",
            "git branch -d feat",
            "git push origin feat",
            "git fetch",
        ],
    );
    bench.check(
        "squash",
        "ask",
        &[
            "git push",
            "git push origin master",
            "git push origin feat:master",
            "git push origin HEAD",
            "git push --all",
            "git push origin $b",
            "$g merge feat",
            "cd $x && git merge feat",
        ],
    );
}

#[test]
fn a_started_squash_can_be_committed() {
    let bench = Bench::new();
    std::fs::write(bench.path("squash/.git/SQUASH_MSG"), "x").unwrap();
    bench.check("squash", "pass", &["git commit -m x"]);
}

#[test]
fn worktree_tools_ask() {
    let bench = Bench::new();
    assert_eq!(bench.tool("plain", "EnterWorktree", json!({})).0, "ask");
    assert_eq!(
        bench
            .tool("plain", "Agent", json!({"isolation": "worktree"}))
            .0,
        "ask"
    );
    assert_eq!(bench.tool("plain", "Agent", json!({})).0, "pass");
    bench.git("plain", &["config", "agent.allow", "worktree"]);
    assert_eq!(bench.tool("plain", "EnterWorktree", json!({})).0, "pass");
}

#[test]
fn a_broken_event_asks() {
    assert_eq!(Bench::new().send("not json").0, "ask");
}

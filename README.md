# kpp

A checkpoint for the commands AI agents run. kpp reads each shell command with tree-sitter (bash, zsh or fish), runs your Lua rules on it, and answers the agent's hook: pass, ask or deny. It ships no rules.

## Install

```sh
mise use -g github:kirill-komarovich/kpp
```

Or take a binary for macOS or Linux from the [releases](https://github.com/kirill-komarovich/kpp/releases), or build one with `cargo install --git https://github.com/kirill-komarovich/kpp`.

For Claude Code, add to `settings.json`:

```json
{ "hooks": { "PreToolUse": [{
  "matcher": "Bash|EnterWorktree|Agent",
  "hooks": [{ "type": "command", "command": "kpp claude || exit 2", "timeout": 10 }]
}] } }
```

Claude Code runs a command when its hook fails; `|| exit 2` blocks it instead, so a missing kpp never leaves you unguarded.

## Rules

Rules live in `~/.config/kpp/init.lua` (`$XDG_CONFIG_HOME/kpp`, or `$KPP_CONFIG`). `require "x"` loads `lua/x.lua` beside it.

```lua
local kpp = require "kpp"

kpp.deny "terraform destroy"
kpp.ask "git push -f|--force"
kpp.deny { "npm publish", hint = "CI publishes; push a tag instead" }
```

A pattern is a program, then words that must lead its arguments in order, then flags that match anywhere after them. `|` separates choices. Quotes, variables, `cd`, `sh -c`, `env`, `xargs` and similar are already resolved. Every matching rule counts: deny beats ask, ask beats pass.

### Rules with logic

```lua
kpp.on("git commit", function(call)
  local branch = call:run { "git", "branch", "--show-current" }
  if branch == "master" then return "ask", "on master" end
end)
```

Return `"ask"` or `"deny"` and an optional detail, or nothing to pass.

| On `call` | |
| --- | --- |
| `program`, `args`, `env` | As the shell would run it |
| `cwd` | Its folder, `nil` when known only at run time |
| `project` | Root of the repo it runs in, `nil` outside one |
| `settings` | What `kpp.projects` has for that project, else an empty table |
| `words` | The arguments the pattern's words matched |
| `globals` | Options before the first word, each `{ name, value }` |
| `call:has("-f", "--force")` | Whether any of these flags follow the words |
| `call:value("-m", "--message")` | The value of the first one given |
| `call:positionals()` | Arguments after the words that aren't options |
| `call:positional(1)` | The first of them, `nil` when there is none |
| `call:run { "git", … }` | Runs in the call's folder; returns stdout (`nil` if it failed) and the exit code |
| `call:insert("--flag", "value")` | Adds arguments right after the words |
| `call:replace("program", …)` | Puts these in place of the program and the words, keeping its other arguments |
| `call:expand(source, { args, cwd, env, shell })` | Runs all rules on another script, for aliases |

`insert` and `replace` quote for the shell and leave the rest of the command as written; the other rules see the command as it was. Inside a nested script such as `sh -c "…"` there is nothing to edit, so they ask for the command to be run directly.

`kpp.run(argv, { cwd = … })` runs a program anywhere. `kpp.project(dir)` returns the project and settings of a folder. `kpp.unknown(word)` tells whether part of a word is known only at run time.

### What an ask shows

An ask quotes the line and points at the command, the words and flags the pattern matched, and what your rule found with `call:has`, `call:value` or `call:positional`. For a query it points at the first capture:

```
kpp: git push --force: needs approval by init.lua:4
  cd app && git push origin main --force
            ^^^^^^^^             ^^^^^^^
```

For `sh -c "…"` and `call:expand` it quotes the inner script. When the whole command is the match, there is nothing to point at.

### Projects

Settings per project, under any names your rules use:

```lua
kpp.projects {
  ["~/work"] = { commit = true },
  ["~/work/*-infra"] = { commit = false },
}

kpp.on("git commit", function(call)
  if not call.settings.commit then return "ask" end
end)
```

A path covers everything below it, and `*` matches within one folder name. The longest match wins whole: tables aren't merged. The project is the repo a command runs in, after any `cd`; a worktree counts as its main repo.

To keep paths out of a shared config, put the table in a file of its own, say `lua/private.lua`, and `require` it.

### Options that take a value

```lua
kpp.program("git", { valued = { "-C", "-c" }, abbreviated = true })
kpp.program("git push", { valued = { "-o" } })
```

Each entry covers the options at that level. `abbreviated` also accepts unique prefixes of long options, as git does.

### Queries

For syntax that isn't a command, use a [tree-sitter query](https://tree-sitter.github.io/tree-sitter/using-parsers/queries/):

```lua
kpp.query("(file_redirect destination: (_) @to)", function(m)
  if m.to:value():match "%.env$" then return "deny" end
end)
```

`value()` is unquoted with variables filled in, `text()` is the source, `kind()` the node's type. `m.cwd`, `m.project` and `m.settings` are as on a call. Where the grammars differ, pass one query per shell: `{ bash = …, zsh = …, fish = … }`.

## Try it

```sh
kpp check 'git push -f'
kpp check
```

The second only loads the config.

## When something is wrong

kpp asks when a rule fails or takes over 5 seconds, when the config doesn't load, and on a syntax error in a command that mentions a program you have rules for. A match that depends on a part known only at run time asks, even for a `deny` rule.

kpp catches accidents. It doesn't see what a script or another program runs, nor text piped into a shell.

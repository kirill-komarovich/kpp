mod api;
mod args;
mod pattern;
mod process;
mod project;

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use mlua::{Function, HookTriggers, Lua, MultiValue, Table, Value, VmState};

use crate::shell::{self, Call, Edit, Lang, QueryMatch, ShellQuery};
use crate::spot::Spot;
use crate::verdict::{Decision, Verdict};
use api::{LuaCall, LuaMatch, Uneditable};
use args::Programs;
use pattern::{Match, Pattern, readable};
use project::Projects;

const TIME_LIMIT: Duration = Duration::from_secs(5);
const MAX_EXPANSIONS: usize = 8;

enum Action {
    Fixed(Decision, Option<String>),
    Run(Function),
}

struct Rule {
    pattern: Pattern,
    action: Action,
    origin: String,
}

/// What a rule matched.
struct Hit<'a> {
    label: &'a str,
    spot: Spot,
    /// False when it depends on a part known only at run time.
    certain: bool,
    origin: &'a str,
}

struct QueryRule {
    run: Function,
    origin: String,
}

struct State {
    config: PathBuf,
    rules: RefCell<Vec<Rc<Rule>>>,
    query_rules: RefCell<Vec<Rc<QueryRule>>>,
    queries: RefCell<Rc<Vec<ShellQuery>>>,
    programs: RefCell<Programs>,
    projects: RefCell<Projects>,
    verdict: RefCell<Verdict>,
    edits: RefCell<Vec<Edit>>,
    expansions: Cell<usize>,
    deadline: Instant,
}

pub struct Engine {
    lua: Lua,
    state: Rc<State>,
}

fn config_dir() -> PathBuf {
    let var = |name| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    var("KPP_CONFIG").unwrap_or_else(|| {
        var("XDG_CONFIG_HOME")
            .or_else(|| var("HOME").map(|home| home.join(".config")))
            .unwrap_or_default()
            .join("kpp")
    })
}

impl Engine {
    pub fn load() -> Self {
        let state = Rc::new(State {
            config: config_dir(),
            rules: RefCell::default(),
            query_rules: RefCell::default(),
            queries: RefCell::default(),
            programs: RefCell::default(),
            projects: RefCell::default(),
            verdict: RefCell::default(),
            edits: RefCell::default(),
            expansions: Cell::new(0),
            deadline: Instant::now() + TIME_LIMIT,
        });
        let engine = Self {
            lua: Lua::new(),
            state,
        };
        let init = engine.state.config.join("init.lua");
        let loaded = match std::fs::read(&init) {
            Ok(source) => engine.run_config(&init, &source),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(mlua::Error::external(e)),
        };
        if let Err(problem) = loaded {
            engine
                .state
                .problem("the config didn't load", &problem, None);
        }
        engine
    }

    fn run_config(&self, init: &Path, source: &[u8]) -> mlua::Result<()> {
        let deadline = self.state.deadline;
        self.lua.set_global_hook(
            HookTriggers::new().every_nth_instruction(10_000),
            move |_, _| {
                if Instant::now() > deadline {
                    return Err(mlua::Error::runtime("the rules took too long"));
                }
                Ok(VmState::Continue)
            },
        )?;
        api::install(&self.lua, &self.state)?;
        self.lua
            .load(source)
            .set_name(format!("@{}", init.display()))
            .exec()
    }

    pub fn summary(&self) -> String {
        let rules = self.state.rules.borrow().len() + self.state.query_rules.borrow().len();
        format!("{rules} rules in {}", self.state.config.display())
    }

    /// Returns the command as the rules edited it, or `None` when they left it alone.
    pub fn check_source(&self, source: &str, lang: Lang, cwd: Option<PathBuf>) -> Option<String> {
        let queries = self.state.queries.borrow().clone();
        let script = shell::parse(source, lang, cwd, &queries);
        self.state.check_script(&self.lua, script);
        let edits = self.state.edits.take();
        (!edits.is_empty()).then(|| Edit::apply_all(edits, source))
    }

    pub fn verdict(&self) -> Verdict {
        self.state.verdict.take()
    }
}

impl State {
    fn problem(&self, what: &str, error: &mlua::Error, spot: Option<Spot>) {
        let text = match error {
            mlua::Error::CallbackError { cause, traceback } => {
                let line = traceback
                    .lines()
                    .map(str::trim)
                    .find(|l| l.contains(".lua:"))
                    .map(|l| self.origin(l.split(": in ").next().unwrap_or(l)));
                match line {
                    Some(line) => format!("{line}: {cause}"),
                    None => cause.to_string(),
                }
            }
            other => other.to_string(),
        };
        let text = text.split("\nstack traceback:").next().unwrap_or_default();
        let text = text.replace(&format!("{}/", self.config.display()), "");
        self.verdict
            .borrow_mut()
            .add(Decision::Ask, format!("{what}: {text}"), spot);
    }

    fn origin(&self, position: &str) -> String {
        position
            .strip_prefix(&format!("{}/", self.config.display()))
            .unwrap_or(position)
            .to_string()
    }

    fn check_script(self: &Rc<Self>, lua: &Lua, script: shell::Script) {
        let before = self.verdict.borrow().is_pass();
        for call in &script.calls {
            self.check_call(lua, call);
        }
        for found in script.matches {
            self.check_match(lua, found);
        }
        if before && self.verdict.borrow().is_pass() {
            self.check_unparsed(&script.unparsed);
        }
    }

    fn check_call(self: &Rc<Self>, lua: &Lua, call: &Call) {
        let rules = self.rules.borrow().clone();
        for rule in rules {
            let found = rule.pattern.find(call, &self.programs.borrow());
            let Some(found) = found else { continue };
            let matched = found.args.matched().iter().chain(&found.flags);
            let mut marks = vec![0];
            marks.extend(matched.map(|at| at + 1));
            match &rule.action {
                Action::Fixed(decision, hint) => {
                    let hit = Hit {
                        label: &found.label,
                        spot: call.spot(marks),
                        certain: found.certain,
                        origin: &rule.origin,
                    };
                    self.found(hit, *decision, None, hint.as_deref());
                }
                Action::Run(run) => {
                    let Match {
                        args,
                        words,
                        label,
                        certain,
                        ..
                    } = found;
                    let seen = Rc::default();
                    let lua_call = LuaCall {
                        call: call.clone(),
                        args,
                        words,
                        certain,
                        found: Rc::clone(&seen),
                        state: self.clone(),
                    };
                    let answer = lua
                        .create_userdata(lua_call)
                        .and_then(|call| run.call::<MultiValue>(call));
                    marks.extend(seen.borrow().iter().map(|at| at + 1));
                    let hit = Hit {
                        label: &label,
                        spot: call.spot(marks),
                        certain,
                        origin: &rule.origin,
                    };
                    self.answered(hit, answer);
                }
            }
        }
    }

    fn check_match(self: &Rc<Self>, lua: &Lua, found: QueryMatch) {
        let rule = self.query_rules.borrow()[found.query].clone();
        let label = found.captures.first().map_or("a query", |c| &c.text);
        let label = readable(label).trim().chars().take(80).collect::<String>();
        let spot = found.spot.clone();
        let lua_match = LuaMatch {
            found,
            state: self.clone(),
        };
        let answer = lua
            .create_userdata(lua_match)
            .and_then(|found| rule.run.call::<MultiValue>(found));
        let hit = Hit {
            label: &label,
            spot,
            certain: true,
            origin: &rule.origin,
        };
        self.answered(hit, answer);
    }

    fn answered(&self, hit: Hit, answer: mlua::Result<MultiValue>) {
        let what = format!("the rule at {} failed on {}", hit.origin, hit.label);
        match answer.and_then(read_answer) {
            Ok(None) => {}
            Ok(Some((decision, detail))) => {
                self.found(hit, decision, detail.as_deref(), None);
            }
            Err(error) if error.downcast_ref::<Uneditable>().is_some() => {
                self.found(hit, Decision::Ask, Some(&Uneditable.to_string()), None);
            }
            Err(error) => self.problem(&what, &error, Some(hit.spot)),
        }
    }

    fn found(&self, hit: Hit, decision: Decision, detail: Option<&str>, hint: Option<&str>) {
        let Hit {
            label,
            spot,
            certain,
            origin,
        } = hit;
        let decision = if certain { decision } else { Decision::Ask };
        let by = match decision {
            Decision::Ask => format!("needs approval by {origin}"),
            Decision::Deny => format!("denied by {origin}"),
        };
        let maybe = if certain { "" } else { "maybe " };
        let mut reason = match detail {
            Some(detail) => format!("{maybe}{label}: {} ({by})", readable(detail)),
            None => format!("{maybe}{label}: {by}"),
        };
        if let Some(hint) = hint {
            reason.push_str(&format!(". {hint}"));
        }
        self.verdict.borrow_mut().add(decision, reason, Some(spot));
    }

    fn project(&self, lua: &Lua, dir: Option<&Path>) -> mlua::Result<(Option<String>, Table)> {
        let dir = dir.and_then(|dir| dir.canonicalize().ok());
        let root = dir.as_deref().and_then(project::root);
        let settings = root
            .as_ref()
            .or(dir.as_ref())
            .and_then(|path| self.projects.borrow().settings(path));
        let settings = settings.map_or_else(|| lua.create_table(), Ok)?;
        Ok((root.map(|p| p.to_string_lossy().into_owned()), settings))
    }

    fn check_unparsed(&self, spots: &[Spot]) {
        let rules = self.rules.borrow();
        let mentioned = rules.iter().find_map(|rule| {
            let spot = spots
                .iter()
                .find(|s| rule.pattern.mentioned_in(&s.source))?;
            Some((rule, spot))
        });
        if let Some((rule, spot)) = mentioned {
            let program = rule.pattern.programs.join("|");
            self.verdict.borrow_mut().add(
                Decision::Ask,
                format!("a syntax error in a command that mentions {program}"),
                Some(spot.clone()),
            );
        }
    }

    fn expand(self: &Rc<Self>, lua: &Lua, script: shell::Script) -> mlua::Result<()> {
        if self.expansions.get() == MAX_EXPANSIONS {
            return Err(mlua::Error::runtime("expands into itself"));
        }
        self.expansions.set(self.expansions.get() + 1);
        self.check_script(lua, script);
        self.expansions.set(self.expansions.get() - 1);
        Ok(())
    }
}

fn read_answer(answer: MultiValue) -> mlua::Result<Option<(Decision, Option<String>)>> {
    let mut values = answer.into_iter();
    let decision = match values.next() {
        None | Some(Value::Nil) => return Ok(None),
        Some(Value::String(word)) if word == "ask" => Decision::Ask,
        Some(Value::String(word)) if word == "deny" => Decision::Deny,
        Some(other) => {
            let other = other.to_string()?;
            return Err(mlua::Error::runtime(format!(
                "a rule returns \"ask\", \"deny\" or nothing, not {other}"
            )));
        }
    };
    let detail = match values.next() {
        None | Some(Value::Nil) => None,
        Some(detail) => Some(detail.to_string()?),
    };
    Ok(Some((decision, detail)))
}

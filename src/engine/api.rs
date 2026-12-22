use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use mlua::{
    Error, FromLua, Function, IntoLua, Lua, Result, Table, UserData, UserDataFields,
    UserDataMethods, Value, Variadic,
};

use crate::shell::{self, Call, Edit, Lang, QueryMatch, ShellQuery, Word, is_dynamic};
use crate::verdict::Decision;

use super::args::{Args, Opt, Spec};
use super::pattern::Pattern;
use super::{Action, QueryRule, Rule, State, process};

pub struct LuaCall {
    pub call: Call,
    pub args: Args,
    pub words: Vec<String>,
    pub certain: bool,
    /// Indexes, among all arguments, of the flags and words the rule looked up.
    pub found: Rc<RefCell<Vec<usize>>>,
    pub state: Rc<State>,
}

pub struct LuaMatch {
    pub found: QueryMatch,
    pub state: Rc<State>,
}

struct LuaNode(shell::Capture);

/// A rule edits a command that has no text of its own to edit.
#[derive(Debug)]
pub struct Uneditable;

impl std::error::Error for Uneditable {}

impl std::fmt::Display for Uneditable {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("a rule changes this command, so run it directly, spelled out")
    }
}

pub fn install(lua: &Lua, state: &Rc<State>) -> Result<()> {
    let globals = lua.globals();
    globals.get::<Table>("os")?.set("exit", Value::Nil)?;
    let package: Table = globals.get("package")?;
    let modules = state.config.join("lua");
    let modules = modules.display();
    package.set("path", format!("{modules}/?.lua;{modules}/?/init.lua"))?;
    package.set("cpath", "")?;

    let kpp = lua.create_table()?;
    for (name, decision) in [("ask", Decision::Ask), ("deny", Decision::Deny)] {
        let state = state.clone();
        kpp.set(
            name,
            lua.create_function(move |lua, rule: Value| {
                let (text, hint) = match rule {
                    Value::Table(table) => {
                        only_keys(&table, &["hint"])?;
                        (table.get::<String>(1)?, table.get("hint")?)
                    }
                    text => (String::from_lua(text, lua)?, None),
                };
                add_rule(lua, &state, &text, Action::Fixed(decision, hint))
            })?,
        )?;
    }
    let on = state.clone();
    kpp.set(
        "on",
        lua.create_function(move |lua, (text, run): (String, Function)| {
            add_rule(lua, &on, &text, Action::Run(run))
        })?,
    )?;
    let query = state.clone();
    kpp.set(
        "query",
        lua.create_function(move |lua, (source, run): (Value, Function)| {
            let compiled = compile(lua, source)?;
            let rule = QueryRule {
                run,
                origin: caller(lua, &query),
            };
            query.query_rules.borrow_mut().push(Rc::new(rule));
            Rc::get_mut(&mut query.queries.borrow_mut())
                .ok_or_else(|| Error::runtime("kpp.query only works while the config loads"))?
                .push(compiled);
            Ok(())
        })?,
    )?;
    let program = state.clone();
    kpp.set(
        "program",
        lua.create_function(move |_, (text, spec): (String, Table)| {
            only_keys(&spec, &["valued", "abbreviated"])?;
            let spec = Spec {
                valued: spec.get::<Option<_>>("valued")?.unwrap_or_default(),
                abbreviated: spec.get::<Option<_>>("abbreviated")?.unwrap_or_default(),
            };
            program.programs.borrow_mut().add(&pattern(&text)?, spec);
            Ok(())
        })?,
    )?;
    let projects = state.clone();
    kpp.set(
        "projects",
        lua.create_function(move |_, paths: Table| {
            for pair in paths.pairs::<String, Table>() {
                let (path, settings) = pair?;
                let mut projects = projects.projects.borrow_mut();
                projects.add(&path, settings).map_err(Error::runtime)?;
            }
            Ok(())
        })?,
    )?;
    let project = state.clone();
    kpp.set(
        "project",
        lua.create_function(move |lua, dir: Option<String>| {
            let dir = dir.filter(|dir| !is_dynamic(dir)).map(PathBuf::from);
            if dir.as_ref().is_some_and(|dir| dir.is_relative()) {
                return Err(Error::runtime("kpp.project needs an absolute path"));
            }
            project.project(lua, dir.as_deref())
        })?,
    )?;
    kpp.set(
        "unknown",
        lua.create_function(|_, word: String| Ok(is_dynamic(&word)))?,
    )?;
    let run = state.clone();
    kpp.set(
        "run",
        lua.create_function(move |_, (argv, options): (Vec<String>, Option<Table>)| {
            let cwd: Option<String> = match options {
                Some(options) => {
                    only_keys(&options, &["cwd"])?;
                    options.get("cwd")?
                }
                None => None,
            };
            run_process(&run, &argv, cwd.map(PathBuf::from))
        })?,
    )?;
    package.get::<Table>("loaded")?.set("kpp", kpp)
}

fn texts(words: &[Word]) -> Vec<String> {
    words.iter().map(|word| word.text.clone()).collect()
}

impl LuaCall {
    fn find(&self, flags: &[String]) -> Option<&Opt> {
        let found = flags.iter().find_map(|flag| self.args.find(flag))?;
        self.found.borrow_mut().push(found.at);
        Some(found)
    }

    fn edit(&self, words: &[String], edit: impl Fn(&[Edit], String) -> Vec<Edit>) -> Result<()> {
        if words.iter().any(|word| is_dynamic(word)) {
            return Err(Error::runtime("can't add a word known only at run time"));
        }
        let matched = self.args.matched().iter().map(|at| at + 1);
        let places = std::iter::once(0)
            .chain(matched)
            .map(|at| self.call.argv[at].place.clone().map(Edit::delete))
            .collect::<Option<Vec<_>>>()
            .filter(|_| self.certain && self.call.editable)
            .ok_or_else(|| Error::external(Uneditable))?;
        let quoted: Vec<String> = words
            .iter()
            .map(|word| self.call.lang.quote(word))
            .collect();
        let mut edits = self.state.edits.borrow_mut();
        for edit in edit(&places, quoted.join(" ")) {
            if edits.iter().any(|other| other.overlaps(&edit)) {
                return Err(Error::runtime("two rules edit the same words"));
            }
            edits.push(edit);
        }
        Ok(())
    }
}

fn only_keys(table: &Table, known: &[&str]) -> Result<()> {
    for pair in table.pairs::<Value, Value>() {
        if let Value::String(key) = pair?.0 {
            let key = key.to_string_lossy();
            if !known.contains(&key.as_str()) {
                return Err(Error::runtime(format!("unknown key \"{key}\"")));
            }
        }
    }
    Ok(())
}

fn pattern(text: &str) -> Result<Pattern> {
    Pattern::parse(text).map_err(Error::runtime)
}

fn caller(lua: &Lua, state: &State) -> String {
    lua.inspect_stack(1, |frame| {
        let source = frame.source().source.unwrap_or_default().into_owned();
        let line = frame.current_line().unwrap_or_default();
        state.origin(&format!("{}:{line}", source.trim_start_matches('@')))
    })
    .unwrap_or_else(|| "the config".into())
}

fn add_rule(lua: &Lua, state: &State, text: &str, action: Action) -> Result<()> {
    let rule = Rule {
        pattern: pattern(text)?,
        action,
        origin: caller(lua, state),
    };
    state.rules.borrow_mut().push(Rc::new(rule));
    Ok(())
}

fn compile(lua: &Lua, source: Value) -> Result<ShellQuery> {
    let mut compiled = ShellQuery::default();
    if let Value::Table(table) = source {
        for pair in table.pairs::<String, String>() {
            let (name, source) = pair?;
            let lang = Lang::named(&name)
                .ok_or_else(|| Error::runtime(format!("no shell named \"{name}\"")))?;
            compiled.add(lang, &source).map_err(Error::runtime)?;
        }
    } else {
        let source = String::from_lua(source, lua)?;
        for lang in [Lang::Bash, Lang::Zsh, Lang::Fish] {
            compiled.add(lang, &source).map_err(|e| {
                Error::runtime(format!(
                    "{e}; give each shell its own: {{ bash = …, zsh = … }}"
                ))
            })?;
        }
    }
    Ok(compiled)
}

fn run_process(
    state: &State,
    argv: &[String],
    cwd: Option<PathBuf>,
) -> Result<(Option<String>, Option<i32>)> {
    if argv.iter().any(|word| is_dynamic(word)) {
        return Err(Error::runtime("can't run a command with unknown parts"));
    }
    let output = process::run(argv, cwd.as_deref(), state.deadline).map_err(Error::runtime)?;
    let stdout = (output.code == Some(0)).then_some(output.stdout);
    Ok((stdout, output.code))
}

impl UserData for LuaCall {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_field_method_get("program", |_, this| Ok(this.call.program().to_string()));
        fields.add_field_method_get("args", |_, this| Ok(texts(&this.call.argv[1..])));
        fields.add_field_method_get("words", |_, this| Ok(this.words.clone()));
        fields.add_field_method_get("env", |_, this| Ok(this.call.env.clone()));
        fields.add_field_method_get("cwd", |_, this| {
            let cwd = this.call.cwd.as_ref();
            Ok(cwd.map(|dir| dir.to_string_lossy().into_owned()))
        });
        fields.add_field_method_get("project", |lua, this| {
            Ok(this.state.project(lua, this.call.cwd.as_deref())?.0)
        });
        fields.add_field_method_get("settings", |lua, this| {
            Ok(this.state.project(lua, this.call.cwd.as_deref())?.1)
        });
        fields.add_field_method_get("globals", |lua, this| {
            let options = this.args.globals().map(|option| {
                let table = lua.create_table()?;
                table.set("name", option.name.clone())?;
                table.set("value", option.value.clone())?;
                Ok(table)
            });
            options.collect::<Result<Vec<_>>>()
        });
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("has", |_, this, flags: Variadic<String>| {
            Ok(this.find(&flags).is_some())
        });
        methods.add_method("value", |_, this, flags: Variadic<String>| {
            Ok(this.find(&flags).and_then(|option| option.value.clone()))
        });
        methods.add_method("positionals", |_, this, ()| {
            Ok(this.args.positionals().to_vec())
        });
        methods.add_method("positional", |_, this, n: usize| {
            Ok(this.args.positional(n).map(|(word, at)| {
                this.found.borrow_mut().push(at);
                word.to_string()
            }))
        });
        methods.add_method("insert", |_, this, words: Variadic<String>| {
            this.edit(&words, |places, words| {
                vec![Edit::insert(
                    places[places.len() - 1].range.end,
                    format!(" {words}"),
                )]
            })
        });
        methods.add_method("replace", |_, this, words: Variadic<String>| {
            if words.is_empty() {
                return Err(Error::runtime("replace needs a program"));
            }
            this.edit(&words, |places, words| {
                let mut edits = places.to_vec();
                edits[0].text = words;
                edits
            })
        });
        methods.add_method("run", |_, this, argv: Vec<String>| {
            let Some(cwd) = this.call.cwd.clone() else {
                return Err(Error::runtime("its folder is known only at run time"));
            };
            run_process(&this.state, &argv, Some(cwd))
        });
        methods.add_method(
            "expand",
            |lua, this, (source, options): (String, Option<Table>)| {
                let options = match options {
                    Some(options) => options,
                    None => lua.create_table()?,
                };
                only_keys(&options, &["args", "cwd", "env", "shell"])?;
                let shell = options.get::<Option<String>>("shell")?;
                let shell = shell.as_deref().unwrap_or("bash");
                let lang = Lang::named(shell)
                    .ok_or_else(|| Error::runtime(format!("no shell named \"{shell}\"")))?;
                let cwd = options.get::<Option<String>>("cwd")?.map(PathBuf::from);
                let cwd = cwd.or_else(|| this.call.cwd.clone());
                let mut env = this.call.env.clone();
                env.extend(
                    options
                        .get::<Option<std::collections::HashMap<String, String>>>("env")?
                        .unwrap_or_default(),
                );
                let queries = this.state.queries.borrow().clone();
                let mut script = shell::parse_with(&source, lang, cwd, env, &queries);
                let more = options
                    .get::<Option<Vec<String>>>("args")?
                    .unwrap_or_default();
                if let Some(last) = script.calls.last_mut() {
                    last.argv.extend(more.into_iter().map(Word::new));
                }
                this.state.expand(lua, script)
            },
        );
    }
}

impl UserData for LuaMatch {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method("__index", |lua, this, name: String| {
            let cwd: Option<&Path> = this.found.cwd.as_deref();
            match name.as_str() {
                "cwd" => cwd.map(|dir| dir.to_string_lossy()).into_lua(lua),
                "project" => this.state.project(lua, cwd)?.0.into_lua(lua),
                "settings" => this.state.project(lua, cwd)?.1.into_lua(lua),
                _ => {
                    let captures = &this.found.captures;
                    let found = captures.iter().find(|c| c.name == name);
                    found.cloned().map(LuaNode).into_lua(lua)
                }
            }
        });
    }
}

impl UserData for LuaNode {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("text", |_, this, ()| Ok(this.0.text.clone()));
        methods.add_method("value", |_, this, ()| Ok(this.0.value.clone()));
        methods.add_method("kind", |_, this, ()| Ok(this.0.kind.clone()));
    }
}

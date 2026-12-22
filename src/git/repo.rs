use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use glob::Pattern;

#[derive(Debug, Clone, PartialEq)]
pub enum Head {
    On(String),
    Detached,
    Unknown,
}

#[derive(Debug, Clone)]
pub struct Place {
    pub dir: PathBuf,
    pub options: Vec<String>,
}

impl Place {
    pub fn git(&self, args: &[&str]) -> Option<String> {
        let out = Command::new("git")
            .arg("-C")
            .arg(&self.dir)
            .args(&self.options)
            .args(args)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).trim_end().to_string())
    }
}

#[derive(Debug)]
pub struct Repo {
    place: Place,
    config: HashMap<String, String>,
    created: HashSet<String>,
    pub head: Head,
    pub squashing: bool,
}

impl Repo {
    pub fn git_dir(place: &Place) -> Option<PathBuf> {
        place
            .git(&["rev-parse", "--absolute-git-dir"])
            .map(PathBuf::from)
    }

    pub fn open(place: &Place, git_dir: &Path) -> Self {
        let config = place
            .git(&["config", "--get-regexp", r"^agent\."])
            .unwrap_or_default()
            .lines()
            .filter_map(|line| line.split_once(' '))
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect();
        let head = place
            .git(&["symbolic-ref", "--short", "-q", "HEAD"])
            .map_or(Head::Detached, Head::On);
        Self {
            place: place.clone(),
            config,
            created: HashSet::new(),
            head,
            squashing: git_dir.join("SQUASH_MSG").exists(),
        }
    }

    fn list(&self, key: &str) -> Vec<&str> {
        self.config
            .get(key)
            .map(|v| words(v).collect())
            .unwrap_or_default()
    }

    pub fn allows(&self, key: &str) -> bool {
        self.list("agent.allow").contains(&key)
    }

    pub fn is_squash_only(&self) -> bool {
        !self.list("agent.squashonly").is_empty()
    }

    pub fn protects(&self, branch: &str) -> bool {
        let branch = branch.strip_prefix("refs/heads/").unwrap_or(branch);
        self.list("agent.squashonly").contains(&branch)
    }

    pub fn asks_on_head(&self) -> Option<&str> {
        let globs = self.list("agent.askbranches");
        if globs.is_empty() {
            return None;
        }
        match &self.head {
            Head::On(branch) => globs
                .iter()
                .any(|g| Pattern::new(g).map_or(*g == branch, |p| p.matches(branch)))
                .then_some(branch.as_str()),
            Head::Detached => Some("detached HEAD"),
            Head::Unknown => Some("a branch kpp can't work out"),
        }
    }

    pub fn create_branch(&mut self, name: &str) {
        self.created.insert(name.to_string());
        self.head = Head::On(name.to_string());
    }

    pub fn move_head(&mut self, target: &str) {
        let has = |r: &str| {
            self.place
                .git(&["rev-parse", "--verify", "-q", r])
                .is_some()
        };
        if target == "-" {
            self.head = self
                .place
                .git(&["rev-parse", "--abbrev-ref", "@{-1}"])
                .filter(|name| !name.is_empty())
                .map_or(Head::Unknown, Head::On);
        } else if self.created.contains(target) || has(&format!("refs/heads/{target}")) {
            self.head = Head::On(target.to_string());
        } else if has(&format!("{target}^{{commit}}")) {
            self.head = Head::Detached;
        } else if self
            .place
            .git(&["for-each-ref", &format!("refs/remotes/*/{target}")])
            .is_some_and(|refs| !refs.is_empty())
        {
            self.head = Head::On(target.to_string());
        }
    }
}

pub fn words(list: &str) -> impl Iterator<Item = &str> {
    list.split([' ', ',']).filter(|w| !w.is_empty())
}

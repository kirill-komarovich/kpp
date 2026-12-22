use std::path::{Component, Path, PathBuf};

use mlua::Table;

struct Entry {
    parts: Vec<String>,
    settings: Table,
}

#[derive(Default)]
pub struct Projects(Vec<Entry>);

impl Projects {
    pub fn add(&mut self, path: &str, settings: Table) -> Result<(), String> {
        let full = match path.strip_prefix('~') {
            Some(rest) if rest.is_empty() || rest.starts_with('/') => {
                let home = std::env::var("HOME").map_err(|_| "HOME isn't set")?;
                format!("{home}{rest}")
            }
            _ => path.to_string(),
        };
        if !full.starts_with('/') {
            return Err(format!("\"{path}\" must start with / or ~/"));
        }
        let all = parts(Path::new(&full));
        let literal = all.iter().take_while(|part| !part.contains('*')).count();
        let start: PathBuf = std::iter::once("/")
            .chain(all[..literal].iter().map(String::as_str))
            .collect();
        let mut resolved = parts(&start.canonicalize().unwrap_or(start));
        resolved.extend_from_slice(&all[literal..]);
        self.0.push(Entry {
            parts: resolved,
            settings,
        });
        Ok(())
    }

    pub fn settings(&self, path: &Path) -> Option<Table> {
        let path = parts(path);
        self.0
            .iter()
            .filter(|entry| {
                entry.parts.len() <= path.len()
                    && entry.parts.iter().zip(&path).all(|(p, part)| glob(p, part))
            })
            .max_by_key(|entry| {
                let literal = entry.parts.iter().filter(|p| !p.contains('*')).count();
                (entry.parts.len(), literal)
            })
            .map(|entry| entry.settings.clone())
    }
}

fn parts(path: &Path) -> Vec<String> {
    path.components()
        .filter_map(|part| match part {
            Component::Normal(name) => Some(name.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect()
}

fn glob(pattern: &str, text: &str) -> bool {
    match pattern.split_once('*') {
        None => pattern == text,
        Some((before, after)) => text.strip_prefix(before).is_some_and(|rest| {
            (0..=rest.len())
                .filter(|at| rest.is_char_boundary(*at))
                .any(|at| glob(after, &rest[at..]))
        }),
    }
}

pub fn root(dir: &Path) -> Option<PathBuf> {
    dir.ancestors().find_map(|folder| {
        let git = folder.join(".git");
        if git.is_dir() {
            return Some(folder.to_path_buf());
        }
        let link = std::fs::read_to_string(&git).ok()?;
        Some(main_repo(folder, &link).unwrap_or_else(|| folder.to_path_buf()))
    })
}

fn main_repo(folder: &Path, link: &str) -> Option<PathBuf> {
    let git_dir = folder.join(link.strip_prefix("gitdir:")?.trim());
    let common = std::fs::read_to_string(git_dir.join("commondir")).ok()?;
    let common = git_dir.join(common.trim()).canonicalize().ok()?;
    if common.ends_with(".git") {
        return common.parent().map(Path::to_path_buf);
    }
    Some(common)
}

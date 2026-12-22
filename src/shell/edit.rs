use std::ops::Range;

use super::Lang;

#[derive(Debug, Clone, PartialEq)]
pub struct Edit {
    pub range: Range<usize>,
    pub text: String,
}

impl Edit {
    pub fn insert(at: usize, text: String) -> Self {
        Self {
            range: at..at,
            text,
        }
    }

    pub fn delete(range: Range<usize>) -> Self {
        Self {
            range,
            text: String::new(),
        }
    }

    pub fn overlaps(&self, other: &Self) -> bool {
        self.range.start < other.range.end && other.range.start < self.range.end
    }

    pub fn apply_all(mut edits: Vec<Self>, source: &str) -> String {
        edits.sort_by_key(|edit| (edit.range.start, edit.range.end));
        let mut out = String::new();
        let mut at = 0;
        for edit in edits {
            let mut kept = &source[at..edit.range.start];
            if edit.text.is_empty() {
                kept = kept.trim_end_matches([' ', '\t']);
            }
            out.push_str(kept);
            out.push_str(&edit.text);
            at = edit.range.end;
        }
        out.push_str(&source[at..]);
        out
    }
}

impl Lang {
    pub fn quote(self, word: &str) -> String {
        let plain = |c: char| c.is_ascii_alphanumeric() || "-_./:,@%+=".contains(c);
        if !word.is_empty() && !word.starts_with('=') && word.chars().all(plain) {
            return word.to_string();
        }
        let inside = match self {
            Lang::Fish => word.replace('\\', "\\\\").replace('\'', "\\'"),
            Lang::Bash | Lang::Zsh => word.replace('\'', r"'\''"),
        };
        format!("'{inside}'")
    }
}

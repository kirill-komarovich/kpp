use std::ops::Range;

const BEFORE: &[&str] = &[
    "!", "do", "elif", "else", "if", "then", "until", "while", "{",
];
const COMPOUND: &[&str] = &[
    "!", "[[", "case", "for", "if", "repeat", "select", "until", "while", "{",
];

pub(super) fn keywords(source: &str) -> impl Iterator<Item = Range<usize>> {
    source.match_indices("time").filter_map(|(start, word)| {
        let after = &source[start + word.len()..];
        let rest = after.trim_start_matches([' ', '\t']);
        let rest = match rest.strip_prefix("-p") {
            Some(more) if more.starts_with([' ', '\t']) => more.trim_start_matches([' ', '\t']),
            _ => rest,
        };
        let spaced = after.starts_with([' ', '\t']);
        let timed = opens_subshell(rest) || spaced && COMPOUND.contains(&first_word(rest));
        (timed && starts_command(&source[..start])).then(|| start..source.len() - rest.len())
    })
}

fn opens_subshell(text: &str) -> bool {
    text.strip_prefix('(')
        .is_some_and(|inner| !inner.trim_start().starts_with(')'))
}

fn first_word(text: &str) -> &str {
    text.split([' ', '\t', '\n']).next().unwrap_or_default()
}

pub(super) fn starts_command(before: &str) -> bool {
    let trimmed = before.trim_end_matches([' ', '\t']);
    if trimmed.is_empty() || trimmed.ends_with([';', '&', '|', '(', '`']) {
        return true;
    }
    if let Some(line) = trimmed.strip_suffix('\n') {
        return !line.ends_with('\\');
    }
    let last = trimmed.rsplit([' ', '\t', '\n', ';', '&', '|', '(']).next();
    trimmed.len() < before.len() && last.is_some_and(|word| BEFORE.contains(&word))
}

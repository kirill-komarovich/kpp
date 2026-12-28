use std::ops::Range;

use super::timed::starts_command;

/// Swaps what the zsh grammar misreads for something of the same length and meaning to a rule:
/// `$$;` for `$!;`, `&& \` before a line that starts with `$` for `&&`, and `x-$(a | b)`, which it takes
/// for a glob, for `x]$(a | b)`.
pub(super) fn respell(source: &[u8]) -> Vec<u8> {
    let mut copy = source.to_vec();
    let mut at = 0;
    while at < source.len() {
        match &source[at..] {
            [b'$', b'$', ..] => {
                copy[at + 1] = b'!';
                at += 2;
            }
            [b'\\', b'\n', next @ ..] => {
                let before = std::str::from_utf8(&source[..at]).unwrap_or_default();
                if next.trim_ascii_start().starts_with(b"$") && starts_command(before) {
                    copy[at] = b' ';
                }
                at += 2;
            }
            [b'$', b'(', ..] => {
                if let Some((glue, stand_in)) = glue(source, at) {
                    copy[glue.clone()].fill(b'_');
                    copy[glue.end - 1] = stand_in;
                }
                at += 2;
            }
            [b'\\', ..] => at += 2,
            _ => at += 1,
        }
    }
    copy
}

/// The character that joins a bare word to the `$(` at `at`, or to the variables before
/// it, and what stands in for it.
fn glue(source: &[u8], at: usize) -> Option<(Range<usize>, u8)> {
    let before = std::str::from_utf8(&source[..at]).ok()?;
    let last = before.chars().next_back()?;
    if last.is_whitespace() || "\"'`(){}[]<>|&;=$\\".contains(last) {
        return None;
    }
    let name = before.trim_end_matches(|c: char| c.is_alphanumeric() || c == '_');
    let name = if name.len() == at {
        &before[..at - last.len_utf8()]
    } else {
        name
    };
    if name.ends_with('$') {
        return glue(source, name.len() - 1);
    }
    let is_open = |opens: &str, closes: &str| {
        let open = before.rfind(opens);
        open.is_some_and(|open| !before[open..].contains(closes))
    };
    let word = before.rsplit(char::is_whitespace).next()?;
    let in_subscript = word.rfind('[') > word.rfind(']');
    let in_braces = word.rfind('{') > word.rfind('}');
    let stand_in = if in_subscript || is_open("((", "))") {
        b'='
    } else if in_braces || is_open("[ ", " ]") {
        b'}'
    } else {
        b']'
    };
    Some((at - last.len_utf8()..at, stand_in))
}

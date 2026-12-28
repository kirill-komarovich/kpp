use std::ops::Range;

const QUOTED: &[&str] = &["\\>", "\\<", "'>'", "'<'", "\">\"", "\"<\""];

/// Every quoted `>` or `<` that compares strings inside `[ … ]`, where the bash and zsh grammars
/// take only an unquoted operator.
pub(super) fn operators(source: &str) -> impl Iterator<Item = Range<usize>> {
    QUOTED.iter().flat_map(move |operator| {
        source.match_indices(operator).filter_map(|(start, _)| {
            let end = start + operator.len();
            let (before, after) = (&source[..start], &source[end..]);
            let spaced = before.ends_with([' ', '\t']) && after.starts_with([' ', '\t']);
            let open = before.rfind("[ ")?;
            (spaced && !before[open..].contains(" ]")).then_some(start..end)
        })
    })
}

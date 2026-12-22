use super::timed::starts_command;

/// Swaps what the zsh grammar misreads for something of the same length and meaning to a rule:
/// `$$;` for `$!;`, and `&& \` before a line that starts with `$` for `&&`.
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
            [b'\\', ..] => at += 2,
            _ => at += 1,
        }
    }
    copy
}

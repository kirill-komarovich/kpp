use super::*;

fn calls(source: &str, lang: Lang) -> Vec<String> {
    let script = parse(source, lang, Some("/repo".into()), &[]);
    script
        .calls
        .iter()
        .filter(|c| !matches!(c.program(), "cd" | "pushd" | "popd" | "set"))
        .map(|c| {
            let cwd = c
                .cwd
                .as_ref()
                .map_or("?".into(), |p| p.display().to_string());
            format!(
                "{cwd}: {}",
                c.argv
                    .iter()
                    .map(|w| w.as_str())
                    .collect::<Vec<_>>()
                    .join("|")
                    .replace(DYNAMIC, "?")
            )
        })
        .collect()
}

#[track_caller]
fn check(langs: &[Lang], source: &str, expected: &[&str]) {
    for lang in langs {
        assert_eq!(calls(source, *lang), expected, "{lang:?}: {source}");
    }
}

const POSIX: &[Lang] = &[Lang::Bash, Lang::Zsh];
const ALL: &[Lang] = &[Lang::Bash, Lang::Zsh, Lang::Fish];

#[test]
fn quotes_come_off() {
    check(
        ALL,
        r#"git -c user.name="a b" commit -m 'x y'"#,
        &["/repo: git|-c|user.name=a b|commit|-m|x y"],
    );
    check(ALL, r#""git" c\ d"#, &["/repo: git|c d"]);
    check(ALL, "git \\\ncommit", &["/repo: git|commit"]);
    check(
        POSIX,
        r#"g""it "a\"b\c" $'x\ty'"#,
        &["/repo: git|a\"b\\c|x\ty"],
    );
}

#[test]
fn text_is_not_a_command() {
    check(
        ALL,
        "echo 'git commit' # git commit",
        &["/repo: echo|git commit"],
    );
    check(POSIX, "cat <<EOF\ngit commit\nEOF", &["/repo: cat"]);
}

#[test]
fn control_flow_is_walked() {
    check(POSIX, "if a; then git b; fi", &["/repo: a", "/repo: git|b"]);
    check(
        &[Lang::Fish],
        "if a; git b; end",
        &["/repo: a", "/repo: git|b"],
    );
    check(POSIX, "! git b", &["/repo: git|b"]);
    check(POSIX, "x=$(git b)", &["/repo: git|b"]);
    check(POSIX, "f() { git b; }", &["?: git|b"]);
    check(
        &[Lang::Zsh],
        "echo ${(f)x}; git b **/*(.)",
        &["/repo: echo|?", "/repo: git|b|**/*(.)"],
    );
}

#[test]
fn folders_are_followed() {
    check(ALL, "cd a && git b", &["/repo/a: git|b"]);
    check(ALL, "cd /a; cd -; git b", &["/repo: git|b"]);
    check(ALL, "cd $x; git b", &["?: git|b"]);
    check(
        POSIX,
        "(cd /a; git b); git c",
        &["/a: git|b", "/repo: git|c"],
    );
    check(POSIX, "pushd /a; popd; git b", &["/repo: git|b"]);
    check(
        POSIX,
        "if a; then cd /b; fi; git c",
        &["/repo: a", "?: git|c"],
    );
    check(POSIX, "cd /a || exit; git b", &["/a: exit", "/a: git|b"]);
}

#[test]
fn variables_are_followed() {
    check(POSIX, "g=git; $g b", &["/repo: git|b"]);
    check(&[Lang::Fish], "set -l g git; $g b", &["/repo: git|b"]);
    check(
        POSIX,
        "g=echo; if a; then g=git; fi; $g b",
        &["/repo: a", "/repo: ?|b"],
    );
    check(POSIX, "for g in a b; do $g c; done", &["/repo: ?|c"]);
}

#[track_caller]
fn check_last(source: &str, expected: &str) {
    for lang in POSIX {
        let calls = calls(source, *lang);
        assert_eq!(calls.last().unwrap(), expected, "{lang:?}: {source}");
    }
}

#[test]
fn wrappers_come_off() {
    for wrapped in [
        "timeout -k 1 5 git b",
        "env -u X A=1 git b",
        "sudo -u me git b",
        "nohup nice -n 5 git b",
        "command git b",
        "time git b",
        "mise exec node -- git b",
        "sh -c 'git b'",
        "bash -lc 'git b'",
        "fish -c 'git b'",
        "eval 'git b'",
    ] {
        check_last(wrapped, "/repo: git|b");
    }
    check_last("ls | xargs -n 1 git b", "/repo: git|b|?");
    check_last(r"find . -exec git b {} \;", "/repo: git|b|?");
    check_last("env -C /a git b", "/a: git|b");
    check_last("bash <<EOF\ngit b\nEOF", "/repo: git|b");
    check_last("bash <<< 'git b'", "/repo: git|b");
    check(POSIX, "command -v git", &["/repo: command|-v|git"]);
}

#[test]
fn wrappers_are_commands_too() {
    check(POSIX, "sudo git b", &["/repo: sudo|git|b", "/repo: git|b"]);
}

#[test]
fn words_after_a_redirect_stay_arguments() {
    check(
        POSIX,
        "git push >/dev/null --force",
        &["/repo: git|push|--force"],
    );
}

#[test]
fn syntax_errors_are_reported() {
    assert!(
        !parse("git commit \"x", Lang::Zsh, None, &[])
            .unparsed
            .is_empty()
    );
    assert!(
        parse("git commit", Lang::Fish, None, &[])
            .unparsed
            .is_empty()
    );
}

#[test]
fn redirects_belong_to_the_last_command_of_a_list() {
    let last = |source: &str| calls(source, Lang::Zsh).last().unwrap().clone();
    for lang in POSIX {
        let calls = calls("cd /a && bash <<EOF\ngit b\nEOF", *lang);
        assert_eq!(calls.last().unwrap(), "/a: git|b", "{lang:?}");
    }
    assert_eq!(last("cd /a && bash <<< 'git b'"), "/a: git|b");
    assert_eq!(
        last("cd /a && git push >/dev/null --force"),
        "/a: git|push|--force"
    );
    assert_eq!(
        last("ls | git push >/dev/null --force"),
        "/repo: git|push|--force"
    );
    assert_eq!(last("x=1; cd /a && ls > $(git b)"), "/a: ls");
    assert_eq!(calls("cd /a && ls > $(git b)", Lang::Zsh)[0], "/a: git|b");
    assert_eq!(
        calls("(cd /a; ls) > $(git b)", Lang::Zsh)[0],
        "/repo: git|b"
    );
}

#[test]
fn heredocs_end_where_the_shell_ends_them() {
    for (source, expected) in [
        ("cat <<'E'\nErr('\n  E x\nE\ngit b", &["cat", "git|b"][..]),
        (
            "cat <<E\nEnd ' $(git a)\nE\ngit b",
            &["cat", "git|a", "git|b"],
        ),
        ("cat <<'E'\nx \\\nE\ngit b", &["cat", "git|b"]),
        ("cat <<-'E'\n\tEé '\n\tE\ngit b", &["cat", "git|b"]),
        (
            "cat <<'E' 2>&1 | wc -l\nit's\nE\ngit b",
            &["cat", "wc|-l", "git|b"],
        ),
        (
            "cat <<'E' >/dev/null 2>&1 | wc\nx\nE\ngit b",
            &["cat", "wc", "git|b"],
        ),
        (
            "cat <<'E' > x\nx\nE\ncat <<'F' > y\nFor '\nF\ngit b",
            &["cat", "cat", "git|b"],
        ),
        ("cat <<'E'\nit's\ngit a", &["cat"]),
        ("cat <<E\n $x\n it's (\nE\ngit b", &["cat", "git|b"]),
        ("cat <<E\n\n\t${x}\nE\ngit b", &["cat", "git|b"]),
        (
            "cat <<E\n  $(git a)\n x\nE\ngit b",
            &["cat", "git|a", "git|b"],
        ),
        (
            "bash <<E\n  $x git b\n git c\nE",
            &["bash", "?|git|b", "git|c"],
        ),
        (
            "git c \"$(cat <<'E'\nEx '\nE\n)\"; git b",
            &["cat", "git|c|?", "git|b"],
        ),
        (
            "bash <<'E' 2>&1 | wc\nEcho=1\ngit b\nE",
            &["git|b", "bash", "wc"],
        ),
    ] {
        for lang in POSIX {
            assert!(
                parse(source, *lang, None, &[]).unparsed.is_empty(),
                "{lang:?}: {source}"
            );
            let mut found = calls(source, *lang);
            let mut expected: Vec<_> = expected.iter().map(|c| format!("/repo: {c}")).collect();
            found.sort();
            expected.sort();
            assert_eq!(found, expected, "{lang:?}: {source}");
        }
    }
}

#[test]
fn time_takes_any_command() {
    for source in [
        "time (git b)",
        "time -p (git b)",
        "time(git b)",
        "time { git b; }",
        "time ! git b",
        "! time (git b)",
        "time for i in 1; do git b; done",
        "time if true; then git b; fi",
        "true && time (git b) | cat",
        "if time (git b); then true; fi",
        "x=$(time (git b))",
        "cat <<'E'\ntime (x\nE\ntime (git b)",
    ] {
        for lang in POSIX {
            assert!(
                parse(source, *lang, None, &[]).unparsed.is_empty(),
                "{lang:?}: {source}"
            );
            let found = calls(source, *lang);
            assert!(
                found.contains(&"/repo: git|b".to_string()),
                "{lang:?}: {source}: {found:?}"
            );
        }
    }
    check(
        POSIX,
        "git b 'x; time (y)' \\\n time { ",
        &["/repo: git|b|x; time (y)|time|{"],
    );
    check(POSIX, "time() { git b; }", &["?: git|b"]);
}

#[test]
fn process_ids_and_continued_lines_are_read() {
    for (source, expected) in [
        ("D=/tmp/x.$$; git b", "/repo: git|b"),
        ("git b x-$$.y \"a-$$\"; c", "/repo: git|b|x-?.y|a-?"),
        ("(git b $$)", "/repo: git|b|?"),
        ("x=y; git b \"\\$$x\"", "/repo: git|b|$y"),
        ("a && \\\n$x b; git b", "/repo: git|b"),
        ("a | \\\n  $(git b)", "/repo: git|b"),
        ("if a; then \\\n$x git b; fi", "/repo: ?|git|b"),
        ("g=git; a; \\\n$g b && \\\n$g c", "/repo: git|b"),
        ("git b \\\n  $x \\\n  c", "/repo: git|b|?|c"),
        ("cat <<'E'\na && \\\n$x\nE\ngit b", "/repo: git|b"),
    ] {
        for lang in POSIX {
            let unparsed = parse(source, *lang, None, &[]).unparsed;
            assert!(unparsed.is_empty(), "{lang:?}: {source}");
            let found = calls(source, *lang);
            assert!(
                found.contains(&expected.to_string()),
                "{lang:?}: {source}: {found:?}"
            );
        }
    }
}

#[test]
fn quoted_operators_compare() {
    check(
        POSIX,
        "[ \"$a\" \\> b ] && git b; [ a '<' b ]; git b '>' c",
        &["/repo: git|b", "/repo: git|b|>|c"],
    );
    check(POSIX, "[ a = b ]; git b \\> c", &["/repo: git|b|>|c"]);
}

#[test]
fn a_substitution_glued_to_a_word_is_read() {
    for (source, expected) in [
        ("h x-$(c | git b) g", "/repo: h|x-?|g"),
        ("h é$(c | git b)", "/repo: h|é?"),
        ("h -$(c || git b 'a)')", "/repo: h|-?"),
        (
            "h x-$(sed 's/^0-\\(.*\\)$/\\1/' | git b) g",
            "/repo: h|x-?|g",
        ),
        ("h x/$(c | (git b))-y.$(d | e)", "/repo: h|x/?-y.?"),
        ("h $x$(c | git b)", "/repo: h|??"),
        ("h x$y$(c | git b)", "/repo: h|x??"),
        ("h x-$!$(c | git b)", "/repo: h|x-??"),
        ("h \"x-$(c | git b)\"", "/repo: h|x-?"),
        ("x-$(c | git b) y", "/repo: x-?|y"),
        ("a=b-$(c | git b); h $a", "/repo: h|b-?"),
        ("[ x-$(c | git b) = y ]; h", "/repo: h"),
        ("h $((n-$(c | git b)))", "/repo: h|?"),
        ("h $((1 + n-$(c | git b)))", "/repo: h|?"),
        ("h ${a[x-$(c | git b)]}", "/repo: h|?"),
        ("r() { h=x-$(git b | c ' -').y; h \"$@\"; }", "?: h|?"),
        ("h {a-$(c | git b),b}", "/repo: h|{a-?,b}"),
        ("h [a-z]-$(c | git b)", "/repo: h|[a-z]-?"),
        ("[ x-$(git b) = y ] && h", "/repo: h"),
        ("[[ y == x-$(c | git b) ]]; h", "/repo: h"),
        ("for i in x-$(c | git b); do h; done", "/repo: h"),
        ("h x > a-$(c | git b)", "/repo: h|x"),
    ] {
        for lang in POSIX {
            let unparsed = parse(source, *lang, None, &[]).unparsed;
            assert!(unparsed.is_empty(), "{lang:?}: {source}");
            let found = calls(source, *lang);
            for call in [expected, ": git|b"] {
                assert!(
                    found.iter().any(|found| found.contains(call)),
                    "{lang:?}: {source}: {found:?}"
                );
            }
        }
    }
}

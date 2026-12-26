//! The rules: by the message's words, the paths and the commands of their
//! triggers (#202), and one edited or that does not fit.

use super::*;

/// #717: an edited rule is found by its new text only, comes again to a
/// conversation that had the old one, and is refused, unchanged, where a
/// new rule would be.
#[test]
fn an_edited_rule_comes_again_with_its_new_text() {
    use nomd_core::{RulePatch, RuleTrigger};
    let text = |t: &str| RulePatch {
        text: Some(t.into()),
        ..RulePatch::default()
    };
    let mut s = store();
    let r = s
        .create_rule("project", "Deploy with the zebra script", true)
        .unwrap();
    s.start_session(Some("a")).unwrap();
    assert!(prompt(&mut s, "next step").contains("zebra script"));
    assert!(!prompt(&mut s, "next step").contains("zebra script"));

    s.start_session(Some("b")).unwrap();
    assert!(
        s.update_rule(r, text(" Deploy with the walrus script "))
            .unwrap()
    );
    assert!(
        !s.update_rule(r, text("Deploy with the walrus script"))
            .unwrap()
    );
    s.start_session(Some("a")).unwrap();
    let t = prompt(&mut s, "next step");
    assert!(t.contains("walrus script"), "changed by b: {t}");
    let found = |s: &Store, word: &str| -> i64 {
        s.connection()
            .query_row(
                "SELECT count(*) FROM rules_fts WHERE rules_fts MATCH ?1",
                [word],
                |r| r.get(0),
            )
            .unwrap()
    };
    assert_eq!((found(&s, "zebra"), found(&s, "walrus")), (0, 1));

    // Too long to come before its command: refused, and nothing written.
    s.set_rule_triggers(r, &[RuleTrigger::Command("git tag*".into())])
        .unwrap();
    let err = s.update_rule(r, text(&"long text ".repeat(2000)));
    assert!(
        err.unwrap_err()
            .to_string()
            .contains("never come whole before the command")
    );
    assert!(s.update_rule(r, text("  ")).is_err());
    assert!(s.update_rule(99, text("x")).is_err());
    assert_eq!(
        s.list_rules(true).unwrap()[0].text,
        "Deploy with the walrus script"
    );
}

#[test]
fn a_rule_the_session_wrote_is_not_given_back_to_it() {
    let mut s = store();
    s.start_session(Some("a")).unwrap();
    let r = s
        .create_rule("project", "Commit without asking once CI is green", true)
        .unwrap();
    let t = prompt(&mut s, "next step");
    assert!(
        !t.contains("Commit without asking"),
        "the agent wrote it: {t}"
    );

    // Another session switches it off and on: news to the first one.
    s.start_session(Some("b")).unwrap();
    s.set_rule_active(r, false).unwrap();
    s.set_rule_active(r, true).unwrap();
    s.start_session(Some("a")).unwrap();
    let t = prompt(&mut s, "next step");
    assert!(t.contains("Commit without asking"), "changed by b: {t}");

    // Switched on by this session: it knows the rule as it is.
    s.set_rule_active(r, false).unwrap();
    compact(&mut s);
    s.set_rule_active(r, true).unwrap();
    s.connection()
        .execute(
            "UPDATE sessions SET context_reset_at = '2000-01-01T00:00:00Z'",
            [],
        )
        .unwrap();
    let t = prompt(&mut s, "next step");
    assert!(
        !t.contains("Commit without asking"),
        "switched on here: {t}"
    );

    // A compaction after the write brings it back.
    compact(&mut s);
    let t = prompt(&mut s, "next step");
    assert!(t.contains("Commit without asking"), "after compaction: {t}");
}

/// #170: a path-scoped rule keeps coming after the commit, while the
/// commit is not pushed: its files count as changed for rules.
#[test]
fn a_path_rule_comes_for_files_committed_but_not_pushed() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let git = |cwd: &std::path::Path, args: &[&str]| {
        let ok = common::command("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "init.defaultBranch=main",
            ])
            .args(args)
            .current_dir(cwd)
            .output()
            .unwrap()
            .status
            .success();
        assert!(ok, "git {args:?}");
    };
    let remote = dir.path().join("remote.git");
    std::fs::create_dir(&remote).unwrap();
    git(&remote, &["init", "-q", "--bare"]);
    git(
        dir.path(),
        &["clone", "-q", remote.to_str().unwrap(), "work"],
    );
    let work = dir.path().join("work");
    std::fs::write(work.join("README"), "x").unwrap();
    git(&work, &["add", "."]);
    git(&work, &["commit", "-q", "-m", "first"]);
    git(&work, &["push", "-q", "origin", "HEAD:main"]);
    git(&work, &["branch", "-q", "--set-upstream-to=origin/main"]);

    let mut s = Store::open_in_memory(Actor {
        worktree: Some(work.to_str().unwrap().to_owned()),
        branch: Some("main".into()),
        ..Actor::default()
    })
    .unwrap();
    s.create_rule("migrations/**", "Never edit a pushed migration", false)
        .unwrap();
    let ask = |s: &mut Store| {
        s.context_prompt("go on", &[], PROMPT_BUDGET, &DEFAULT_COUNTER)
            .unwrap()
            .text
    };
    assert!(!ask(&mut s).contains("Never edit a pushed migration"));

    std::fs::create_dir(work.join("migrations")).unwrap();
    std::fs::write(work.join("migrations").join("0002.sql"), "-- x").unwrap();
    git(&work, &["add", "."]);
    git(&work, &["commit", "-q", "-m", "migration"]);
    // Committed, clean worktree, not pushed: the rule still comes.
    assert!(ask(&mut s).contains("Never edit a pushed migration"));
    git(&work, &["push", "-q"]);
    assert!(!ask(&mut s).contains("Never edit a pushed migration"));
}

/// #202: a rule's triggers bring it at the right moment. Its words in the
/// owner's message, by their stems, whatever the search made of its text
/// (the release rule of #170 missed "cria a release 0.4.0" and "faz o
/// lançamento da 0.4"); its command patterns before the agent runs a
/// command, once per conversation.
#[test]
fn a_rule_comes_with_its_words_and_its_commands() {
    use nomd_core::RuleTrigger::{Command, Words};
    let mut s = store();
    let release = "Release notes summarize the version: Upgrading, What's new, Fixes; \
                   never only the list of commits";
    let r = s
        .create_rule_with(
            "project",
            release,
            false,
            &[
                Words("release".into()),
                Words("lançamento".into()),
                Words("nova versão".into()),
                Words("publicar".into()),
                Words("tag".into()),
                Command("git tag*".into()),
                Command("gh release*".into()),
            ],
        )
        .unwrap();
    s.create_rule("project", "Parser errors carry the line and column", false)
        .unwrap();
    for m in [
        "cria a release 0.4.0",
        "publica a tag v0.4.0 no GitHub",
        "vamos lançar uma nova versão",
        "faz o lançamento da 0.4",
        "prepara as novas releases",
        "sobe a versão para 0.4.0 e publica",
    ] {
        let t = prompt(&mut s, m);
        assert!(t.contains("Release notes summarize"), "{m}: {t}");
    }
    // A phrase needs its words in order; a message about something else
    // does not bring it.
    for m in ["a versão nova do parser", "corrige o parser"] {
        assert!(!prompt(&mut s, m).contains("Release notes"), "{m}");
    }
    // Recorded in a session, with the signal that brought it.
    s.start_session(Some("cmd")).unwrap();
    assert!(prompt(&mut s, "cria a release 0.4.0").contains("Release notes"));
    let signals: String = s
        .connection()
        .query_row(
            "SELECT signals FROM injections WHERE target_type = 'rule' AND target_id = ?1",
            [r],
            |row| row.get(0),
        )
        .unwrap();
    assert!(signals.contains("trigger"), "{signals}");
    compact(&mut s);

    // Commands: once per conversation.
    let command = |s: &mut Store, c: &str| {
        s.context_command(
            c,
            Shell::Bash,
            nomd_core::context::COMMAND_BUDGET,
            &DEFAULT_COUNTER,
        )
        .unwrap()
        .text
    };
    assert_eq!(command(&mut s, "git status"), "");
    let t = command(&mut s, "cd repo && git tag -a v0.4.0 -m 'v0.4.0'");
    assert!(
        t.starts_with("nomd: project rules for the command you are about to run:"),
        "{t}"
    );
    assert!(t.contains(&format!("R{r} (project): Release notes")), "{t}");
    assert!(!t.contains("Parser errors"), "{t}");
    assert_eq!(
        command(&mut s, "git tag v0.4.1"),
        "",
        "the conversation has it"
    );
    // A new context epoch (a compaction) brings it again.
    compact(&mut s);
    assert!(command(&mut s, "GH_TOKEN=\"x y\" gh release create v0.4.0").contains("Release notes"));
}

/// #251: a rule that does not fit is named by its id, scope and the start
/// of its text; its whole line, as its index line, did not fit either, and
/// it became "... and 1 more" with neither. A command trigger is refused
/// on a rule too long to come before the command; one already in the
/// database still comes as its index line, which is not recorded as given.
#[test]
fn a_rule_that_does_not_fit_is_named_by_its_start() {
    use nomd_core::RuleTrigger::{Command, Words};
    use nomd_core::context::COMMAND_BUDGET;
    let mut s = store();
    let long = format!(
        "Release notes: {}",
        "summarize what the version brings, by area. ".repeat(30)
    );
    let start = format!("(project): {}", &long[..60]);
    let err = s
        .create_rule_with("project", &long, false, &[Command("git tag*".into())])
        .unwrap_err()
        .to_string();
    assert!(err.contains("before a command"), "{err}");
    assert!(s.list_rules(true).unwrap().is_empty(), "rolled back");
    let r = s
        .create_rule_with("project", &long, false, &[Words("release".into())])
        .unwrap();
    let err = s
        .set_rule_triggers(r, &[Words("release".into()), Command("git tag*".into())])
        .unwrap_err()
        .to_string();
    assert!(err.contains(&format!("R{r} would take")), "{err}");
    assert_eq!(
        s.list_rules(false).unwrap()[0].triggers,
        vec![Words("release".into())]
    );

    // A message: the rule past the budget is named, and list_rules (not
    // show, which takes an item's number) brings its text.
    let c = s
        .context_prompt("cria a release 0.4.0", &[], 300, &DEFAULT_COUNTER)
        .unwrap();
    assert_eq!((c.injected, c.indexed), (0, 1), "{}", c.text);
    assert!(c.text.contains(&format!("R{r} {start}")), "{}", c.text);
    assert!(
        c.text.contains("list_rules for a rule's text"),
        "{}",
        c.text
    );
    assert!(!c.text.contains("... and"), "{}", c.text);

    // Written before the check: before `git tag`, every time, by its start.
    s.connection()
        .execute(
            "UPDATE rules SET triggers = 'cmd:git tag*' WHERE id = ?1",
            [r],
        )
        .unwrap();
    s.start_session(Some("cmd")).unwrap();
    for _ in 0..2 {
        let c = s
            .context_command("git tag v1", Shell::Bash, COMMAND_BUDGET, &DEFAULT_COUNTER)
            .unwrap();
        assert_eq!((c.injected, c.indexed), (0, 1), "{}", c.text);
        assert!(c.text.contains(&format!("R{r} {start}")), "{}", c.text);
        assert!(c.text.contains("list_rules"), "{}", c.text);
        assert!(!c.text.contains("... and"), "{}", c.text);
        assert!(
            DEFAULT_COUNTER.tokens(&c.text) <= COMMAND_BUDGET,
            "{}",
            c.text
        );
    }
    let (n, titles): (i64, i64) = s
        .connection()
        .query_row(
            "SELECT COUNT(*), SUM(title_only) FROM injections
              WHERE target_type = 'rule' AND target_id = ?1",
            [r],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!((n, titles), (2, 2), "named twice, given never");

    // Two rules on one command, each fitting alone: the second is named,
    // and the next command brings it whole.
    let mut s = store();
    let text = |n: u8| {
        format!(
            "Tag rule {n}: {}",
            "check the version and the notes first. ".repeat(22)
        )
        .trim()
        .to_owned()
    };
    let a = s
        .create_rule_with("project", &text(1), false, &[Command("git tag*".into())])
        .unwrap();
    let b = s
        .create_rule_with("project", &text(2), false, &[Command("git tag*".into())])
        .unwrap();
    s.start_session(Some("two")).unwrap();
    let command = |s: &mut Store| {
        s.context_command("git tag v1", Shell::Bash, COMMAND_BUDGET, &DEFAULT_COUNTER)
            .unwrap()
            .text
    };
    let t = command(&mut s);
    assert!(t.contains(&format!("R{a} (project): {}", text(1))), "{t}");
    assert!(
        t.contains(&format!("R{b} (project): Tag rule 2: check")),
        "{t}"
    );
    assert!(!t.contains(&text(2)), "{t}");
    let t = command(&mut s);
    assert!(t.contains(&format!("R{b} (project): {}", text(2))), "{t}");
    assert!(!t.contains(&format!("R{a} ")), "{t}");
}

/// The command patterns of #202: the whole command or one it chains,
/// without the assignments in front.
#[test]
fn command_patterns() {
    use nomd_core::context::command_matches;
    let m = |p: &str, c: &str| command_matches(p, c, Shell::Bash);
    assert!(m("git tag*", "git tag v1"));
    assert!(m("git tag*", "cd x && git tag v1 && git push --tags"));
    assert!(m("git tag*", "git status; git tag"));
    assert!(m("cargo run*", "RUST_LOG=debug cargo run -- todo"));
    assert!(m("cargo run*", "A='1 2' B=3 cargo run"));
    assert!(m("target/debug/nomd*", "./x | target/debug/nomd todo"));
    assert!(m("git ta?", "git tag"));
    assert!(!m("git tag*", "git status"));
    assert!(
        !m("git tag*", "echo git tag"),
        "the whole command, not a piece"
    );
    assert!(!m("git tag", "git tag v1"), "no star, the exact command");
    assert!(!m("", "git tag"));
}

/// #458: a pattern matches each command the line runs, as Bash or
/// PowerShell chains them (`if ($?) { … }`, `then`, `do`, `& "git"`), and
/// never what is only text (quotes, comments, here-documents).
#[test]
fn command_patterns_follow_the_shell() {
    use nomd_core::context::command_matches;
    let bash = |c: &str| command_matches("git tag*", c, Shell::Bash);
    let ps = |c: &str| command_matches("git tag*", c, Shell::PowerShell);

    // PowerShell 5.1 has no `&&`: the chaining its tool teaches.
    assert!(ps("cargo test; if ($?) { git tag v1.2.0 }"));
    assert!(ps("cargo test\nif ($?) {\n    git tag v1\n}"));
    assert!(ps("if (Test-Path x) { echo y } else { git tag v1 }"));
    assert!(ps("if (Test-Path x) { echo y } Else {git tag v1}"));
    assert!(ps("& \"git\" tag v1"));
    assert!(ps("& 'git' tag v1"));
    assert!(ps("$v = 1; foreach ($t in $tags) { git tag $t }"));
    // Bash's compound commands.
    assert!(bash("if cargo test; then git tag v1; fi"));
    assert!(bash("if true\nthen\n  git tag v1\nfi"));
    assert!(bash("for t in v1 v2; do git tag $t; done"));
    assert!(bash("cargo test || { echo no; exit 1; } && git tag v1"));
    assert!(bash("(cd x && git tag v1)"));
    assert!(bash("echo $(git tag -l)"));
    assert!(bash("! git tag v1"));
    assert!(bash("echo ${#a}; git tag v1"));

    // Quoted text is not a command: the false positive of #264's work.
    let heredoc = "python - <<'EOF'\nprint(\"cd x && git tag v4\")\nEOF";
    assert!(!bash(heredoc));
    assert!(bash(&format!("{heredoc}\ngit tag v1")), "after the text");
    assert!(bash("python - <<'EOF' && git tag v1\nprint(1)\nEOF"));
    assert!(!bash("cat <<EOF\ngit tag v1\nEOF"));
    assert!(!bash("cat <<-\"END\" | sh -n\n\tx; git tag v1\n\tEND"));
    assert!(!bash("cat <<A <<B\ngit tag v1\nA\ngit tag v2\nB"));
    assert!(bash("cat <<A <<B\nx\nA\ny\nB\ngit tag v3"));
    assert!(!bash("cat <<< 'a; git tag v1'"));
    assert!(!bash("echo $((1<<2)); echo 'x; git tag v1'"));
    assert!(bash("echo $((1<<2)); git tag v1"), "a shift, not a heredoc");
    assert!(!bash("echo \"a; git tag v1\""));
    assert!(!bash("echo 'a && git tag v1'"));
    assert!(!bash("python -c \"print(\\\"x; git tag v1\\\")\""));
    assert!(bash("echo \"it's\"; git tag v1"), "an apostrophe in quotes");
    assert!(bash("echo it\\'s; git tag v1"), "an escaped one");
    assert!(!bash("echo $'a\\'; git tag v1'"));
    assert!(!bash("cargo build # then; git tag v1"));
    assert!(
        bash("# let's tag it\ngit tag v1"),
        "an apostrophe in a comment"
    );
    assert!(bash("echo a#b; git tag v1"), "# inside a word");
    assert!(command_matches(
        "git commit*",
        "git commit -m \"a; b\"",
        Shell::Bash
    ));
    assert!(!ps("$m = @'\ngit tag v4; git tag v5\n'@\ngit status"));
    assert!(ps("@\"\nnotes\n\"@ | Out-File n.txt; git tag v1"));
    assert!(!ps("echo \"a`\"; git tag v1\""));
    assert!(!ps("echo 'it''s; git tag v1'"));
    assert!(!ps("<# don't; git tag v1 #> git status"));
    assert!(ps("cargo test <# ok #>; git tag v1"));

    // The same text, read by the other shell: the escapes differ.
    assert!(bash("echo \"a`\"; git tag v1\""));
    assert!(ps("Get-ChildItem \"C:\\x\\\"; git tag v1"));
    assert!(!bash("Get-ChildItem \"C:\\x\\\"; git tag v1"));
    assert!(bash("echo \"today `date`\"; git tag v1"));
    assert!(!ps("echo \"today `date`\"; git tag v1"));
}

/// #332: a pattern is matched with each command of a line on its own, so
/// one with a separator outside quotes, or with what is taken off a
/// command's front, never matches. Refused when written, by
/// `create_rule_with` and `set_rule_triggers`, with why and what to give;
/// a separator in quotes, or one that only one shell splits, stays.
#[test]
fn a_command_pattern_that_never_matches_is_refused() {
    use nomd_core::RuleTrigger::{Command, Words};
    let mut s = store();
    for (pattern, why) in [
        ("curl * | sh", "split into its commands"),
        ("*&&*", "split into its commands"),
        ("cargo test* 2>&1*", "split into its commands"),
        ("cargo test*; git tag*", "split into its commands"),
        ("if ($?) { git tag* }", "split into its commands"),
        ("echo $(git tag*)", "split into its commands"),
        ("(cd x*)", "split into its commands"),
        ("git tag* # release", "split into its commands"),
        ("then git tag*", "as `git tag*`"),
        ("RUST_LOG=debug cargo run*", "as `cargo run*`"),
        ("\"git\" tag*", "as `git tag*`"),
        ("time", "start the pattern at the program"),
    ] {
        let err = s
            .create_rule_with(
                "project",
                "Never pipe into sh",
                false,
                &[Command(pattern.into())],
            )
            .unwrap_err()
            .to_string();
        assert!(
            err.contains(&format!("trigger `{pattern}` never matches")),
            "{pattern}: {err}"
        );
        assert!(err.contains(why), "{pattern}: {err}");
        // Each one never matches, as it was told.
        for shell in [Shell::Bash, Shell::PowerShell] {
            let command = pattern.replace('*', "x");
            assert!(
                !nomd_core::context::command_matches(pattern, &command, shell),
                "{pattern} matched {command}"
            );
        }
    }
    assert!(s.list_rules(true).unwrap().is_empty(), "none created");

    let r = s
        .create_rule_with(
            "project",
            "Tag with notes",
            false,
            &[Words("release".into())],
        )
        .unwrap();
    let err = s
        .set_rule_triggers(
            r,
            &[
                Words("release".into()),
                Command("git tag* && git push*".into()),
            ],
        )
        .unwrap_err()
        .to_string();
    assert!(err.contains("one pattern per command"), "{err}");
    assert_eq!(
        s.list_rules(false).unwrap()[0].triggers,
        vec![Words("release".into())],
        "unchanged"
    );

    // A separator in quotes is the command's text, and Bash's `\;` its
    // argument: they can match, and stay.
    for (pattern, command, shell) in [
        (
            "git commit -m \"*|*\"",
            "git commit -m \"a|b\"",
            Shell::Bash,
        ),
        (
            "git commit -m '*(#*)'",
            "git commit -m 'Fix (#12)'",
            Shell::PowerShell,
        ),
        ("echo a\\;*", "echo a\\;b", Shell::Bash),
    ] {
        assert!(
            nomd_core::context::command_matches(pattern, command, shell),
            "{pattern}"
        );
        s.set_rule_triggers(r, &[Command(pattern.into())])
            .unwrap_or_else(|e| panic!("{pattern}: {e}"));
    }
}

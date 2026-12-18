//! Phase 5 commands through the binary, in a real git repository.

use std::path::Path;
use std::process::Output;

use nomd_core::process;

fn run(dir: &Path, args: &[&str]) -> Output {
    process::command(env!("CARGO_BIN_EXE_nomd"))
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env("NOMD_KIND_JUDGE", "off")
        .args(args)
        .current_dir(dir)
        .env_remove("NOMD_DB")
        .output()
        .unwrap()
}

fn ok(dir: &Path, args: &[&str]) -> String {
    let out = run(dir, args);
    assert!(
        out.status.success(),
        "nomd {args:?}: {}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

fn git(dir: &Path, args: &[&str]) {
    let out = process::command("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}");
}

fn repo() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    git(d, &["init", "-q", "-b", "main"]);
    git(d, &["config", "user.name", "t"]);
    git(d, &["config", "user.email", "t@example.invalid"]);
    std::fs::write(d.join("a.txt"), "a").unwrap();
    git(d, &["add", "-A"]);
    git(d, &["commit", "-qm", "a"]);
    ok(d, &["init"]);
    tmp
}

#[test]
fn discard_a_branch_from_the_cli() {
    let tmp = repo();
    let d = tmp.path();
    ok(d, &["add", "On main"]);
    git(d, &["checkout", "-q", "-b", "feat"]);
    ok(d, &["add", "On feat"]);
    ok(d, &["status", "1", "in_progress"]);

    let ls = ok(d, &["branch", "ls"]);
    assert!(ls.contains("feat") && ls.contains("active"), "{ls}");

    git(d, &["checkout", "-q", "main"]);
    let plan = ok(d, &["branch", "discard", "feat"]);
    assert!(
        plan.contains("On feat") && plan.contains("#1 status: in_progress -> open"),
        "{plan}"
    );
    assert!(plan.contains("--yes"), "{plan}");
    assert!(
        ok(d, &["show", "1"]).contains("in_progress"),
        "dry run changes nothing"
    );

    ok(d, &["branch", "discard", "feat", "--yes"]);
    assert!(ok(d, &["show", "1"]).contains("status: open"));
    assert!(ok(d, &["show", "2"]).contains("status: discarded"));
    assert!(ok(d, &["branch", "ls"]).contains("discarded"));
    assert!(
        !run(d, &["branch", "discard", "feat", "--yes"])
            .status
            .success()
    );
}

/// #345: a discard that would take the start of a session past its budget
/// with the handoffs it puts back is refused; the plan says so first.
#[test]
fn a_discard_past_the_start_budget_is_refused_from_the_cli() {
    let tmp = repo();
    let d = tmp.path();
    let long = "Did a long piece of A on main. ".repeat(170);
    ok(
        d,
        &["handoff", "--summary", &long, "--next", "Go on with A"],
    );
    git(d, &["checkout", "-q", "-b", "feat"]);
    ok(d, &["handoff", "--close", "1"]);
    let feat = "Tried B on feat, at length. ".repeat(100);
    ok(d, &["handoff", "--summary", &feat, "--next", "Drop feat"]);

    git(d, &["checkout", "-q", "main"]);
    let plan = ok(d, &["branch", "discard", "feat"]);
    assert!(
        plan.contains("refused: discarding feat") && plan.contains("session 2 on feat"),
        "{plan}"
    );
    assert!(plan.contains("--yes is refused"), "{plan}");
    let out = run(d, &["branch", "discard", "feat", "--yes"]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(err.contains("nomd handoff --close SESSION"), "{err}");
    assert!(ok(d, &["branch", "ls"]).contains("active"));

    ok(d, &["handoff", "--close", "2"]);
    ok(d, &["branch", "discard", "feat", "--yes"]);
    assert!(ok(d, &["handoff"]).contains("Go on with A"));
}

/// #345: when the handoffs a discard puts back do not fit even alone, the
/// plan says that no close makes room, not to close handoffs until they fit.
#[test]
fn a_discard_whose_handoffs_never_fit_says_so_from_the_cli() {
    let tmp = repo();
    let d = tmp.path();
    let long = |what: &str| format!("Did a long piece of {what} on main. ").repeat(140);
    ok(
        d,
        &["handoff", "--summary", &long("A"), "--next", "Go on with A"],
    );
    git(d, &["checkout", "-q", "-b", "feat"]);
    ok(d, &["handoff", "--close", "1"]);
    git(d, &["checkout", "-q", "main"]);
    ok(
        d,
        &["handoff", "--summary", &long("C"), "--next", "Go on with C"],
    );
    git(d, &["checkout", "-q", "feat"]);
    ok(d, &["handoff", "--close", "2"]);
    ok(
        d,
        &[
            "handoff",
            "--summary",
            "Tried on feat",
            "--next",
            "Drop feat",
        ],
    );

    git(d, &["checkout", "-q", "main"]);
    let plan = ok(d, &["branch", "discard", "feat"]);
    assert!(
        plan.contains("refused: discarding feat")
            && plan.contains("no handoff closed nor brief shortened makes room"),
        "{plan}"
    );
    assert!(
        plan.contains("--yes is refused, and no close makes room"),
        "{plan}"
    );
    let out = run(d, &["branch", "discard", "feat", "--yes"]);
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("feat stays active"),
        "{out:?}"
    );
    assert!(ok(d, &["branch", "ls"]).contains("active"));
}

#[test]
fn verify_backup_export() {
    let tmp = repo();
    let d = tmp.path();
    ok(d, &["add", "Sessões em worktrees", "--body", "corpo"]);
    assert!(ok(d, &["verify"]).contains("ok: no problems"));

    // A branch merged into main is found and marked by --fix.
    git(d, &["checkout", "-q", "-b", "feat"]);
    ok(d, &["add", "Feature work"]);
    std::fs::write(d.join("b.txt"), "b").unwrap();
    git(d, &["add", "-A"]);
    git(d, &["commit", "-qm", "b"]);
    git(d, &["checkout", "-q", "main"]);
    git(d, &["merge", "-q", "--no-ff", "-m", "m", "feat"]);
    let v = ok(d, &["verify"]);
    assert!(v.contains("feat is merged"), "{v}");
    assert!(ok(d, &["verify", "--fix"]).contains("(fixed)"));
    assert!(ok(d, &["branch", "ls"]).contains("merged"));

    let b = ok(d, &["backup"]);
    assert!(b.contains("manual-"), "{b}");
    assert!(ok(d, &["backup", "--list"]).contains("manual-"));

    let e1 = ok(d, &["export"]);
    assert_eq!(e1, ok(d, &["export"]), "deterministic");
    assert!(
        e1.contains("### #1 Sessões em worktrees — task open P2"),
        "{e1}"
    );
    assert!(e1.contains("    corpo"));
    assert!(e1.contains("- feat: merged"));

    // The CLI shows local time, without the stored UTC format.
    let show = ok(d, &["show", "1"]);
    let created = show.lines().find(|l| l.starts_with("created:")).unwrap();
    assert!(
        !created.contains('T') && !created.contains('Z'),
        "{created}"
    );
}

/// #383: `nomd verify` points to `--fix` only when a finding has a
/// repair, and marks the ones that have. With `--fix`, a repair that
/// failed is marked and fails the command, instead of the same list with
/// code 0.
#[test]
fn verify_points_to_fix_only_for_what_it_repairs() {
    let tmp = repo();
    let d = tmp.path();
    let db = d.join(".git").join("nomd").join("state.db");
    let sql = |q: &str| {
        rusqlite::Connection::open(&db)
            .unwrap()
            .execute_batch(q)
            .unwrap();
    };
    let line = |out: &str, what: &str| {
        out.lines()
            .find(|l| l.contains(what))
            .unwrap_or_default()
            .to_owned()
    };
    ok(d, &["add", "Quiet work"]);
    ok(d, &["status", "1", "in_progress"]);
    sql("UPDATE items SET updated_at = '2020-01-01T00:00:00Z' WHERE id = 1");

    // Only a finding with no repair: no mark, no hint, and --fix leaves
    // it as it was, with no failure.
    let v = ok(d, &["verify"]);
    assert!(v.contains("[stale work]"), "{v}");
    assert!(!v.contains("(fixable)") && !v.contains("--fix"), "{v}");
    let v = ok(d, &["verify", "--fix"]);
    assert!(v.contains("[stale work]"), "{v}");
    assert!(!v.contains("(fixed)") && !v.contains("failed"), "{v}");

    // A branch merged into main has a repair; the stale work still has none.
    git(d, &["checkout", "-q", "-b", "feat"]);
    ok(d, &["add", "Feature work"]);
    std::fs::write(d.join("b.txt"), "b").unwrap();
    git(d, &["add", "-A"]);
    git(d, &["commit", "-qm", "b"]);
    git(d, &["checkout", "-q", "main"]);
    git(d, &["merge", "-q", "--no-ff", "-m", "m", "feat"]);
    let v = ok(d, &["verify"]);
    assert!(line(&v, "feat is merged").ends_with("(fixable)"), "{v}");
    assert!(!line(&v, "[stale work]").contains("(fixable)"), "{v}");
    assert!(
        v.contains("--fix makes the safe repairs: the findings marked (fixable)"),
        "{v}"
    );

    // The repair fails: the line says so and the command fails.
    sql(
        "CREATE TRIGGER refuse_merge BEFORE UPDATE OF state ON branches
          WHEN NEW.state = 'merged' BEGIN SELECT RAISE(ABORT, 'refused'); END;",
    );
    let out = run(d, &["verify", "--fix"]);
    let (stdout, stderr) = (
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    assert!(!out.status.success(), "{stdout}");
    assert!(
        line(&stdout, "feat is merged").ends_with("(repair failed)"),
        "{stdout}"
    );
    assert!(stderr.contains("1 repair(s) failed"), "{stderr}");
    assert!(ok(d, &["branch", "ls"]).contains("active"));

    sql("DROP TRIGGER refuse_merge");
    let v = ok(d, &["verify", "--fix"]);
    assert!(line(&v, "feat is merged").ends_with("(fixed)"), "{v}");
    assert!(!v.contains("--fix makes"), "{v}");
    assert!(ok(d, &["branch", "ls"]).contains("merged"));
}

#[test]
fn import_markdown_files() {
    let tmp = repo();
    let d = tmp.path();
    let docs = d.join("docs");
    std::fs::create_dir(&docs).unwrap();
    std::fs::write(
        docs.join("TODO.md"),
        "# TODO\n\n- [ ] Parser\n  - [x] Lexer\n- [x] Setup\n",
    )
    .unwrap();
    std::fs::write(docs.join("CLAUDE.md"), "- Responda em português\n").unwrap();
    std::fs::write(
        docs.join("HANDOFF.md"),
        "Fiz o lexer.\n\n## Próximo passo\n\nTerminar o parser.\n",
    )
    .unwrap();
    std::fs::write(docs.join("README.md"), "- [ ] not imported\n").unwrap();

    let dry = ok(d, &["import-md", "docs"]);
    assert!(dry.contains("Parser") && dry.contains("--apply"), "{dry}");
    assert!(!dry.contains("not imported"), "README skipped: {dry}");
    assert!(
        ok(d, &["ls", "--all"]).contains("(nothing)"),
        "dry run writes nothing"
    );

    let applied = ok(d, &["import-md", "docs", "--apply"]);
    assert!(applied.contains("3 item(s)"), "{applied}");
    let all = ok(d, &["ls", "--all"]);
    assert!(
        all.contains("Parser") && all.contains("Lexer") && all.contains("Setup"),
        "{all}"
    );
    assert!(ok(d, &["show", "2"]).contains("parent: #1"));
    assert!(ok(d, &["rule", "ls"]).contains("[always]: Responda em português"));
    let h = ok(d, &["handoff"]);
    assert!(
        h.contains("Fiz o lexer") && h.contains("Terminar o parser"),
        "{h}"
    );

    let again = ok(d, &["import-md", "docs", "--apply"]);
    assert!(
        again.contains("0 item(s)") && again.contains("already there"),
        "{again}"
    );
    assert!(docs.join("TODO.md").is_file(), "files are kept");
}

/// #352: a file is recorded by its path from the root of the repository,
/// however the command names it and from wherever it runs. Imported again
/// from inside its folder, by `.` or by its absolute path, its handoff
/// does not come in a second time; a task it gives then references
/// `docs/TODO.md`, which verify finds in the worktree.
#[test]
fn import_md_records_a_file_by_its_path_from_the_root() {
    let tmp = repo();
    let d = tmp.path();
    let docs = d.join("docs");
    std::fs::create_dir(&docs).unwrap();
    std::fs::write(
        docs.join("HANDOFF.md"),
        "Fiz o lexer.\n\n## Próximo passo\n\nTerminar o parser.\n",
    )
    .unwrap();
    std::fs::write(docs.join("TODO.md"), "- [ ] Parser\n").unwrap();

    let applied = ok(d, &["import-md", "./docs", "--apply"]);
    assert!(
        applied.contains("docs/HANDOFF.md (Handoff)") && applied.contains("1 handoff(s)"),
        "{applied}"
    );
    assert!(!applied.contains("./docs"), "{applied}");

    let absolute = docs.join("HANDOFF.md").to_string_lossy().into_owned();
    let mut again = vec![
        ok(&docs, &["import-md", ".", "--apply"]),
        ok(&docs, &["import-md", "HANDOFF.md", "--apply"]),
        ok(d, &["import-md", &absolute, "--apply"]),
    ];
    if cfg!(windows) {
        let lower = absolute[..1].to_ascii_lowercase() + &absolute[1..];
        let upper = absolute[..1].to_ascii_uppercase() + &absolute[1..];
        again.push(ok(d, &["import-md", "docs\\HANDOFF.md", "--apply"]));
        again.push(ok(&docs, &["import-md", &lower, "--apply"]));
        again.push(ok(&docs, &["import-md", &upper, "--apply"]));
    }
    for out in &again {
        assert!(
            out.contains("docs/HANDOFF.md (Handoff)")
                && out.contains("0 handoff(s); 1 already there"),
            "{out}"
        );
    }
    let h = ok(d, &["handoff"]);
    assert_eq!(h.matches("Fiz o lexer").count(), 1, "one handoff: {h}");

    std::fs::write(docs.join("TODO.md"), "- [ ] Parser\n- [ ] Lexer\n").unwrap();
    let applied = ok(&docs, &["import-md", "TODO.md", "--apply"]);
    assert!(
        applied.contains("docs/TODO.md (List(Task))") && applied.contains("1 item(s)"),
        "{applied}"
    );
    let lexer = ok(d, &["ls"])
        .lines()
        .find(|l| l.contains("Lexer"))
        .and_then(|l| l.split_whitespace().next())
        .map(|id| id.trim_start_matches('#').to_owned())
        .unwrap();
    let show = ok(d, &["show", &lexer]);
    assert!(show.contains("file: docs/TODO.md"), "{show}");
    let verify = ok(d, &["verify"]);
    assert!(!verify.contains("no longer in the worktree"), "{verify}");
}

/// #279: a progress.md too long for the start of a session does not stop
/// the import: it is kept as a note, named, with no session left behind,
/// and the next file is read. Importing again adds nothing.
#[test]
fn import_md_keeps_a_handoff_the_start_cannot_hold_as_a_note() {
    let tmp = repo();
    let d = tmp.path();
    let docs = d.join("docs");
    std::fs::create_dir(&docs).unwrap();
    let long = "Worked on a long piece of the parser and wrote it all down. ".repeat(200);
    std::fs::write(
        docs.join("progress.md"),
        format!("# Progress\n\n{long}\n\n## Next steps\n\nGo on.\n"),
    )
    .unwrap();
    std::fs::write(docs.join("tasks.md"), "- [ ] Write the docs\n").unwrap();

    let applied = ok(d, &["import-md", "docs", "--apply"]);
    assert!(
        applied.contains("the handoff is kept as note #1")
            && applied.contains("1 item(s), 0 rule(s), 0 handoff(s)"),
        "{applied}"
    );
    assert!(
        ok(d, &["show", "1"]).contains("Handoff imported from progress.md"),
        "{applied}"
    );
    assert!(
        ok(d, &["ls"]).contains("Write the docs"),
        "the file after progress.md is read"
    );
    let h = ok(d, &["handoff"]);
    assert!(
        h.contains("(no pending handoff)") && !h.contains("open sessions"),
        "no session is left: {h}"
    );

    let again = ok(d, &["import-md", "docs", "--apply"]);
    assert!(
        again.contains("0 item(s)") && again.contains("0 handoff(s); 1 already there"),
        "{again}"
    );
    assert!(!again.contains("kept as note"), "{again}");
}

/// #351: import-md reads a file in UTF-16 (the `>` of Windows PowerShell
/// 5.1) as text, and refuses one that is not UTF-8, saying where, rather
/// than import its letters lost.
#[test]
fn import_md_reads_utf16_and_refuses_what_is_not_utf8() {
    let tmp = repo();
    let d = tmp.path();
    let docs = d.join("docs");
    std::fs::create_dir(&docs).unwrap();
    let todo: Vec<u8> = std::iter::once(0xFEFF)
        .chain("# TODO\r\n\r\n- [ ] Revisar a ação\r\n".encode_utf16())
        .flat_map(u16::to_le_bytes)
        .collect();
    std::fs::write(docs.join("TODO.md"), todo).unwrap();
    let applied = ok(d, &["import-md", "docs/TODO.md", "--apply"]);
    assert!(applied.contains("1 item(s)"), "{applied}");
    assert!(ok(d, &["ls"]).contains("Revisar a ação"));

    std::fs::write(docs.join("notes.md"), b"- [ ] a\xe7\xe3o\n").unwrap();
    let out = run(d, &["import-md", "docs/notes.md", "--apply"]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success()
            && err.contains("not UTF-8: byte 0xE7 on line 1, and 1 more")
            && err.contains("save it as UTF-8"),
        "{err}"
    );
    assert!(!ok(d, &["ls"]).contains("a\u{fffd}"), "nothing imported");
}

/// #278: a checked task over an unchecked subtask does not stop the
/// import: it stays open and is named, the checked ones before it close,
/// the next file is read; checking the subtask and importing again
/// closes both.
#[test]
fn import_md_goes_on_past_a_checked_task_with_open_work_under_it() {
    let tmp = repo();
    let d = tmp.path();
    let docs = d.join("docs");
    std::fs::create_dir(&docs).unwrap();
    let todo = "- [x] Alpha done\n- [x] Beta done\n- [ ] Gamma open\n- [x] Parser\n  - [ ] AST\n";
    std::fs::write(docs.join("TODO.md"), todo).unwrap();
    std::fs::write(docs.join("decisions.md"), "## Use SQLite\n\nOne file.\n").unwrap();

    let applied = ok(d, &["import-md", "docs", "--apply"]);
    assert!(applied.contains("2 closed as checked"), "{applied}");
    assert!(
        applied.contains("checked but left open")
            && applied.contains("#4 Parser: open work under it: #5"),
        "{applied}"
    );
    let open = ok(d, &["ls"]);
    assert!(
        !open.contains("Alpha") && !open.contains("Beta") && open.contains("Parser"),
        "{open}"
    );
    assert!(
        ok(d, &["ls", "--kind", "decision"]).contains("Use SQLite"),
        "the file after TODO.md is read"
    );

    std::fs::write(docs.join("TODO.md"), todo.replace("[ ] AST", "[x] AST")).unwrap();
    let again = ok(d, &["import-md", "docs", "--apply"]);
    assert!(
        again.contains("0 item(s)") && again.contains("2 closed as checked"),
        "{again}"
    );
    assert!(!again.contains("left open"), "{again}");
    let open = ok(d, &["ls"]);
    assert!(
        open.contains("Gamma") && !open.contains("Parser") && !open.contains("AST"),
        "{open}"
    );
}

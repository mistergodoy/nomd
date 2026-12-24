//! Phase 5 commands through the binary, in a real git repository.

#[path = "../../nomd-core/tests/common/mod.rs"]
mod common;

use std::path::Path;
use std::process::Output;

fn run(dir: &Path, args: &[&str]) -> Output {
    common::command(env!("CARGO_BIN_EXE_nomd"))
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
    let out = common::command("git")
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

/// #345, the owner's answer (20/12/2026): a discard puts back every handoff
/// from elsewhere the branch closed, even when they take the start of a
/// session past its budget, alone too: the plan lists them, and `--yes`
/// applies it.
#[test]
fn a_discard_puts_back_its_handoffs_past_the_start_budget_from_the_cli() {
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
        plan.contains(
            "handoffs pending again (taken over or closed on feat):\n  session 1\n  session 2\n"
        ),
        "{plan}"
    );
    assert!(
        plan.contains("nothing changed yet: nomd branch discard feat --yes applies it"),
        "{plan}"
    );
    assert!(!plan.contains("refused"), "{plan}");

    let done = ok(d, &["branch", "discard", "feat", "--yes"]);
    assert!(done.contains("feat: discarded"), "{done}");
    assert!(ok(d, &["branch", "ls"]).contains("discarded"));
    let pending = ok(d, &["handoff"]);
    for next in ["Go on with A", "Go on with C", "Drop feat"] {
        assert!(pending.contains(next), "{next:?} in {pending}");
    }
}

/// #489: `nomd handoff` names the sessions whose handoff was left out of
/// the start, with no room for it, while one that took the room is pending.
#[test]
fn the_handoffs_left_out_of_the_start_are_named() {
    use nomd_core::{Actor, Kind, NewItem, Store};
    let tmp = repo();
    let d = tmp.path();
    ok(d, &["handoff"]);
    let mut s = Store::open(&d.join(".git/nomd/state.db"), Actor::default()).unwrap();
    for words in [1000, 100, 10, 1] {
        loop {
            s.start_session(None).unwrap();
            let full = s.record_session(&"word ".repeat(words), "go on").is_err();
            s.end_session(None).unwrap();
            if full {
                break;
            }
        }
    }
    let said = "left out of the start";
    assert!(!ok(d, &["handoff"]).contains(said));
    let left = s.start_session(Some("left")).unwrap();
    s.create_item(NewItem::new(Kind::Task, "Left behind"))
        .unwrap();
    s.end_session(None).unwrap();
    let out = ok(d, &["handoff"]);
    assert!(out.contains(said), "{out}");
    assert!(out.contains(&format!("session(s) {left} (")), "{out}");
    // The ones that took the room closed, it is of the past.
    for h in s.pending_handoffs().unwrap() {
        s.close_handoff(h.id).unwrap();
    }
    assert!(!ok(d, &["handoff"]).contains(said));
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

    // The repair fails: the line says so and why, and the command fails.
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
        line(&stdout, "feat is merged").ends_with("(repair failed: refused)"),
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

/// #597: the ADRs adr-tools writes (`doc/adr/0001-use-sqlite.md`) come in
/// as decisions, by their folder, from the root or from inside it.
#[test]
fn import_md_reads_the_files_of_an_adr_folder_as_decisions() {
    let tmp = repo();
    let d = tmp.path();
    let adr = d.join("doc").join("adr");
    std::fs::create_dir_all(&adr).unwrap();
    std::fs::write(
        adr.join("0001-use-sqlite.md"),
        "# 1. Use SQLite\n\nDate: 2026-12-01\n\n## Status\n\nAccepted\n\n## Decision\n\nOne file.\n",
    )
    .unwrap();
    for out in [
        ok(d, &["import-md", "doc/adr"]),
        ok(&adr, &["import-md", "0001-use-sqlite.md", "--apply"]),
    ] {
        assert!(
            out.contains("doc/adr/0001-use-sqlite.md (Sections(Decision))"),
            "{out}"
        );
    }
    let all = ok(d, &["ls", "--all", "-k", "decision"]);
    assert!(all.contains("1. Use SQLite > Decision"), "{all}");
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

/// #562: a file reference is recorded by its path from the root, however
/// the command names the file.
#[test]
fn file_references_are_recorded_from_the_root() {
    let tmp = repo();
    let d = tmp.path();
    let sub = d.join("sub");
    std::fs::create_dir(&sub).unwrap();
    std::fs::write(sub.join("y.rs"), "").unwrap();
    let absolute = sub.join("y.rs").to_string_lossy().into_owned();
    let files = |id: &str| -> Vec<String> {
        ok(d, &["show", id])
            .lines()
            .filter_map(|l| l.trim().strip_prefix("file: ").map(str::to_owned))
            .collect()
    };

    ok(&sub, &["add", "Parser", "--file", "y.rs"]);
    assert_eq!(files("1"), ["sub/y.rs"]);
    let verify = ok(d, &["verify"]);
    assert!(!verify.contains("no longer in the worktree"), "{verify}");
    for (from, path) in [
        (d, "./sub/y.rs"),
        (&sub, "sub/y.rs"),
        (&sub, "./y.rs"),
        (&sub, &absolute),
    ] {
        let out = ok(from, &["file", "1", "--add", path]);
        assert!(out.contains("nothing changed"), "{path}: {out}");
        let out = ok(from, &["update", "1", "--add-file", path]);
        assert!(out.contains("nothing changed"), "{path}: {out}");
    }
    ok(&sub, &["file", "1", "--remove", "y.rs"]);
    assert!(files("1").is_empty());

    // One recorded before, spelled another way, comes off as listed.
    let mut s =
        nomd_core::Store::open(&d.join(".git/nomd/state.db"), nomd_core::Actor::default()).unwrap();
    s.add_ref(1, nomd_core::RefKind::File, "./sub/y.rs")
        .unwrap();
    drop(s);
    ok(d, &["update", "1", "--remove-file", "./sub/y.rs"]);
    assert!(files("1").is_empty());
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

/// The scan and the inventory say which tracked files name what is
/// archived, those that may read it apart (#701).
#[test]
fn md_scan_and_ls_list_who_names_the_archived_files() {
    let tmp = repo();
    let d = tmp.path();
    for dir in ["docs", "tools", ".claude/skills/x"] {
        std::fs::create_dir_all(d.join(dir)).unwrap();
    }
    let put = |path: &str, text: &str| std::fs::write(d.join(path), text).unwrap();
    put("docs/SCOPE.md", "# Scope\n\nSee AUDIT.md.\n");
    put("docs/AUDIT.md", "# Audit\n\nFindings.\n");
    put("docs/ALONE.md", "# Alone\n\nNobody cites it.\n");
    put(
        "tools/trace.py",
        "# reads docs/SCOPE.md\nopen('docs/SCOPE.md')\n",
    );
    put(".claude/skills/x/SKILL.md", "Write to docs/AUDIT.md.\n");
    git(d, &["add", "-A"]);
    git(d, &["commit", "-qm", "docs"]);

    let code = "  docs/SCOPE.md\n    IN CODE, may be read: tools/trace.py:2\n    \
                cited: tools/trace.py:1\n";
    let cited = "  docs/AUDIT.md\n    cited: .claude/skills/x/SKILL.md:1\n";
    for args in [
        &["md", "scan"][..],
        &["md", "scan", "--apply"],
        &["md", "ls"],
    ] {
        let out = ok(d, args);
        assert!(out.contains(&format!("{code}{cited}")), "{args:?}: {out}");
        assert!(!out.contains("  docs/ALONE.md\n"), "{args:?}: {out}");
    }

    // Fixed, a reference is off the list; with none left, nothing is said.
    put("tools/trace.py", "open('docs/scope.tsv')\n");
    let ls = ok(d, &["md", "ls"]);
    assert!(!ls.contains("trace.py") && ls.contains(cited), "{ls}");
    put(".claude/skills/x/SKILL.md", "Use nomd.\n");
    let ls = ok(d, &["md", "ls"]);
    assert!(!ls.contains("named by tracked files"), "{ls}");
}

/// A folder with a space, an accented name in another case, and a command
/// with `--` before the path are found, as code (#701).
#[test]
fn md_scan_lists_who_names_a_file_in_a_folder_with_a_space() {
    let tmp = repo();
    let d = tmp.path();
    for dir in ["My Docs", "tools"] {
        std::fs::create_dir_all(d.join(dir)).unwrap();
    }
    let put = |path: &str, text: &str| std::fs::write(d.join(path), text).unwrap();
    put("My Docs/Decisão.md", "# One\n\nText.\n");
    put(
        "tools/t.py",
        "open('My Docs/Decisão.md')\n/* x */ load('../My Docs/DECISÃO.md')\n",
    );
    put("tools/t.sh", "cat -- My\\ Docs/Decisão.md\n");
    put("tools/link.txt", "[it](../My%20Docs/Decisão.md)\n");
    git(d, &["add", "-A"]);
    git(d, &["commit", "-qm", "docs"]);

    let out = ok(d, &["md", "scan"]);
    assert!(
        out.contains(
            "  My Docs/Decisão.md\n    IN CODE, may be read: tools/t.py:1,2; tools/t.sh:1\n    \
             cited: tools/link.txt:1\n"
        ),
        "{out}"
    );
}

/// Claude Code's auto memory of the project, which `init --hooks` turns
/// off, is said by it and archived as copies by the scan (#702).
#[test]
fn the_auto_memory_of_the_project_is_copied_into_the_archive() {
    common::out_of_git_env!();
    let tmp = repo();
    let d = tmp.path();
    let config = tempfile::tempdir().unwrap();
    // From `at`, with Claude Code's folder in `config`.
    let nomd = |at: &Path, args: &[&str]| {
        let out = common::command(env!("CARGO_BIN_EXE_nomd"))
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env_remove("NOMD_DB")
            .env("NOMD_KIND_JUDGE", "off")
            .env("CLAUDE_CONFIG_DIR", config.path())
            .args(args)
            .current_dir(at)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned()
            + &String::from_utf8_lossy(&out.stderr);
        (out.status.success(), text)
    };
    let top = nomd_core::git::info(d).unwrap().toplevel;
    let key: String = top
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let memory = config.path().join("projects").join(&key).join("memory");

    // No memory: nothing said.
    let (done, out) = nomd(d, &["init", "--hooks"]);
    assert!(
        done && !out.contains("auto memory of this project"),
        "{out}"
    );

    std::fs::create_dir_all(&memory).unwrap();
    std::fs::write(memory.join("MEMORY.md"), "# Index\n\n- one build\n").unwrap();
    std::fs::write(memory.join("same.md"), "# Notes\n\nA note.\n").unwrap();
    std::fs::write(memory.join("state.json"), "{}").unwrap();
    // Another project's is not this one's.
    let other = config.path().join("projects").join("other").join("memory");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join("OTHER.md"), "Other.\n").unwrap();
    std::fs::write(d.join("notes.md"), "# Notes\n\nA note.\n").unwrap();
    std::fs::write(d.join("x.py"), "open('MEMORY.md')\n").unwrap();
    git(d, &["add", "-A"]);
    git(d, &["commit", "-qm", "docs"]);

    let (done, out) = nomd(d, &["init", "--hooks"]);
    assert!(done && out.contains("has 2 markdown file(s)"), "{out}");
    let (_, out) = nomd(d, &["init", "--hooks", "--keep-auto-memory"]);
    assert!(!out.contains("markdown file(s)"), "{out}");

    // From another worktree too: they share the repository's memory.
    let wt = tempfile::tempdir().unwrap();
    let wt = wt.path().join("w");
    git(
        d,
        &["worktree", "add", "-q", "--detach", wt.to_str().unwrap()],
    );
    let (done, out) = nomd(&wt, &["md", "scan"]);
    assert!(done && out.contains("memory/MEMORY.md"), "{out}");

    let label = format!("~/.claude/projects/{key}/memory/");
    let (done, out) = nomd(d, &["md", "scan"]);
    assert!(done && out.contains(&format!("{label}MEMORY.md")), "{out}");
    assert!(
        out.contains("archive, duplicate of notes.md (a copy)"),
        "{out}"
    );
    assert!(out.contains("move 1 file(s) and copy 2 to"), "{out}");
    assert!(!out.contains("OTHER.md") && !out.contains("x.py"), "{out}");
    let (_, out) = nomd(d, &["md", "scan", "--exclude", "~/**"]);
    assert!(!out.contains("(a copy)"), "{out}");

    let (done, out) = nomd(d, &["md", "scan", "--apply"]);
    assert!(done && out.contains("; 2 to convert"), "{out}");
    assert!(!out.contains("not as the scan said"), "{out}");
    assert!(!d.join("notes.md").exists());
    assert!(memory.join("MEMORY.md").is_file() && memory.join("same.md").is_file());

    // md #1 is notes.md, #2 MEMORY.md, #3 same.md, its duplicate.
    // Refused until both are classified (#705), but for the skim.
    let (done, out) = nomd(d, &["md", "read", "2"]);
    assert!(!done && out.contains("md #1 notes.md"), "{out}");
    let (done, out) = nomd(d, &["md", "read", "2", "--skim"]);
    assert!(done && out.contains("- one build"), "{out}");
    for id in ["1", "2"] {
        let (done, out) = nomd(d, &["md", "classify", id, "rules", "--summary", "x"]);
        assert!(done, "{out}");
    }
    let (_, out) = nomd(d, &["md", "read", "2"]);
    assert!(out.contains("- one build"), "{out}");
    let (_, out) = nomd(d, &["md", "ls"]);
    assert!(!out.contains("x.py"), "{out}");
    let (done, out) = nomd(d, &["md", "restore", "2"]);
    assert!(!done && out.contains("the original never left"), "{out}");
    let (done, out) = nomd(d, &["verify"]);
    assert!(done, "{out}");

    // Never twice, unless it changes.
    let (_, out) = nomd(d, &["md", "scan"]);
    assert!(
        out.contains("keep: already archived as md #2") && out.contains("nothing to archive"),
        "{out}"
    );
    let (_, out) = nomd(d, &["init", "--hooks"]);
    assert!(!out.contains("markdown file(s)"), "{out}");
    std::fs::write(memory.join("MEMORY.md"), "# Index\n\n- two builds\n").unwrap();
    let (_, out) = nomd(d, &["md", "scan"]);
    assert!(out.contains("move 0 file(s) and copy 1 to"), "{out}");
}

/// #382: `verify` lists an error and fails with code 1.
#[test]
fn verify_fails_on_an_error() {
    let tmp = repo();
    let d = tmp.path();
    ok(d, &["add", "Parser"]);
    ok(d, &["add", "Lexer", "--parent", "1"]);
    rusqlite::Connection::open(d.join(".git/nomd/state.db"))
        .unwrap()
        .execute_batch("UPDATE items SET parent_id = 2 WHERE id = 1")
        .unwrap();
    let out = run(d, &["verify"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stdout}{stderr}");
    assert!(stdout.starts_with("error   ["), "{stdout}");
    assert!(stderr.contains("1 error(s) found"), "{stderr}");
}

/// #382: `backup --keep` keeps that many of the manual backups, the
/// newest, and `export -o` writes what `export` prints.
#[test]
fn backup_keeps_what_it_is_told_and_export_writes_a_file() {
    let tmp = repo();
    let d = tmp.path();
    ok(d, &["add", "Parser"]);
    let name = |path: &str| {
        let file = Path::new(path).file_name().unwrap();
        file.to_str().unwrap().to_owned()
    };
    let backup = |keep: &str| {
        let out = ok(d, &["backup", "--keep", keep]);
        name(out.trim_end().strip_prefix("backup: ").unwrap())
    };
    let kept = || -> std::collections::BTreeSet<String> {
        ok(d, &["backup", "--list"])
            .lines()
            .filter(|l| l.contains("manual-"))
            .map(|l| name(l.rsplit_once("  ").unwrap().0))
            .collect()
    };
    let first = backup("2");
    let second = backup("2");
    assert_eq!(kept(), [first, second.clone()].into());
    let third = backup("2");
    assert_eq!(kept(), [second, third].into());
    let fourth = backup("1");
    assert_eq!(kept(), [fourth].into());

    assert_eq!(
        ok(d, &["export", "-o", "state.txt"]),
        "exported to state.txt\n"
    );
    let written = std::fs::read_to_string(d.join("state.txt")).unwrap();
    assert!(written.contains("### #1 Parser"), "{written}");
    assert_eq!(written, ok(d, &["export"]));
    let out = run(d, &["export", "-o", "missing/state.txt"]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{err}");
    assert!(err.contains("writing missing/state.txt"), "{err}");
}

/// #227: without --send nothing leaves the machine and no key is asked;
/// with it, the samples go to the endpoint and the ratio comes out.
#[test]
fn calibrate_shows_the_samples_and_sends_them_only_when_told() {
    use std::io::{BufRead, BufReader, Read, Write};

    let tmp = repo();
    let d = tmp.path();
    let body = "Uma tarefa com texto em português. ".repeat(60);
    ok(d, &["add", "Parser", "--body", &body]);
    let err = |out: Output| String::from_utf8_lossy(&out.stderr).into_owned();
    let out = run(d, &["calibrate"]);
    assert!(err(out).contains("nothing to count"));

    // The text of the item, as a session's agent would have pulled it.
    let store =
        nomd_core::Store::open(&d.join(".git/nomd/state.db"), nomd_core::Actor::default()).unwrap();
    store
        .connection()
        .execute_batch(
            "INSERT INTO sessions(started_at) VALUES ('2026-12-24T00:00:00Z');
             INSERT INTO injections(session_id, origin, target_type, target_id, epoch, text)
             SELECT max(s.id), 'pulled', 'item', i.id, 0, i.body
               FROM sessions s, items i GROUP BY i.id;",
        )
        .unwrap();
    drop(store);

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/count", listener.local_addr().unwrap());
    let calibrate = |args: &[&str], key: &str| {
        common::command(env!("CARGO_BIN_EXE_nomd"))
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env_remove("NOMD_DB")
            .env("ANTHROPIC_API_KEY", key)
            .env("NOMD_COUNT_TOKENS_URL", &url)
            .arg("calibrate")
            .args(args)
            .current_dir(d)
            .output()
            .unwrap()
    };
    let out = calibrate(&[], "");
    let shown = String::from_utf8(out.stdout).unwrap();
    assert!(shown.contains("items"), "{shown}");
    assert!(shown.contains("nothing sent"), "{shown}");
    let out = calibrate(&["--send"], " ");
    assert!(!out.status.success());
    assert!(err(out).contains("ANTHROPIC_API_KEY is not set"));
    // Neither called the endpoint.
    listener.set_nonblocking(true).unwrap();
    assert!(listener.accept().is_err(), "sent without --send or a key");
    listener.set_nonblocking(false).unwrap();

    // Two characters a token, and seven tokens around the text.
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let (mut line, mut length) = (String::new(), 0);
            while line != "\r\n" {
                line.clear();
                reader.read_line(&mut line).unwrap();
                if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = n.trim().parse().unwrap();
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
            let text = body["messages"][0]["content"].as_str().unwrap();
            let answer = format!(
                r#"{{"input_tokens":{}}}"#,
                7 + (text.chars().count() / 2).max(1)
            );
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                answer.len()
            )
            .unwrap();
        }
    });
    let out = calibrate(&["--send", "--model", "some-model"], "test-key");
    let shown = String::from_utf8(out.stdout.clone()).unwrap();
    assert!(out.status.success(), "{shown}{}", err(out));
    assert!(
        shown.contains("CharRatio(2.0), measured with some-model"),
        "{shown}"
    );
}

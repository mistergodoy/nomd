//! A decision against the project's objective (#668), in `add`, `update --kind
//! decision` and `import-md`.

use super::*;

/// #668: `nomd objective` sets, shows and clears the objective; a
/// decision `nomd add` records that Jev reads as diverging from it goes to
/// the owner as a task waiting on them, and `nomd similar` shows the
/// reading.
#[test]
fn a_decision_against_the_objective_goes_to_the_owner() {
    let (dir, db) = new_project();
    let d = dir.path();
    assert!(ok(d, &db, &["objective"]).starts_with("(no objective yet"));
    let objective = "A local memory for coding agents, for any harness.";
    assert_eq!(
        ok(d, &db, &["objective", "--set", objective]),
        "objective updated\n"
    );
    // Shown with its version, which a reading of a decision names.
    assert_eq!(
        ok(d, &db, &["objective"]),
        format!(
            "{objective}\n(version {})\n",
            nomd_core::objective_version(objective)
        )
    );
    let (url, _) = serve_always(r#"{"answers": {"objective": {"noul": 0.88}}}"#);
    let run = |args: &[&str]| {
        common::command(env!("CARGO_BIN_EXE_nomd"))
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env("NOMD_RELEVANCE", "off")
            .env("NOMD_KIND_JUDGE", "jev")
            .env("NOMD_KIND_JUDGE_URL", &url)
            .env("TYPESAFE_API_KEY", "test-key")
            .env("NOMD_DB", &db)
            .current_dir(d)
            .args(args)
            .output()
            .unwrap()
    };
    let out = run(&[
        "add",
        "Only Claude Code is supported",
        "-k",
        "decision",
        "--body",
        "Codex and OpenCode are refused.",
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(said.starts_with("created #1\n"), "{said}");
    assert!(
        said.contains(
            "note: Jev reads decision #1 as diverging from the project objective (0.88): the \
             owner settles it. Task #2 waits on them (awaiting_owner)"
        ) && said.contains("(nomd answer 2 <letter>)"),
        "{said}"
    );
    let task = ok(d, &db, &["show", "2"]);
    assert!(
        task.contains("status: awaiting_owner") && task.contains("Keep the decision"),
        "{task}"
    );
    // The owner keeps it: the task goes to the to-do list with the answer.
    ok(d, &db, &["answer", "2", "a"]);
    let task = ok(d, &db, &["show", "2"]);
    assert!(
        task.contains("status: open") && task.contains("Owner's answer"),
        "{task}"
    );
    let shown = String::from_utf8_lossy(&run(&["similar", "1"]).stdout).into_owned();
    assert!(
        shown.contains("the project objective 0.88  diverges: a question to the owner"),
        "{shown}"
    );
    assert_eq!(ok(d, &db, &["objective", "--clear"]), "objective cleared\n");
    assert!(ok(d, &db, &["objective"]).starts_with("(no objective yet"));
}

/// #668: while the project has an objective, a decision whose check did
/// not run is not recorded (one that diverges from it is the owner's to
/// settle); other items are, as before. With no judge at all, the agent
/// checks it: refused without its reading (`--objective`), and recorded
/// with a question to the owner when it reads a divergence.
#[test]
fn a_decision_unchecked_against_the_objective_is_not_recorded() {
    let (dir, db) = new_project();
    let d = dir.path();
    ok(d, &db, &["objective", "--set", "Never lose an upload."]);
    // An answer without the objective's reading: the check did not run.
    let (url, _) = serve_always(r#"{"answers": {}}"#);
    let run = |args: &[&str]| {
        common::command(env!("CARGO_BIN_EXE_nomd"))
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env("NOMD_RELEVANCE", "off")
            .env("NOMD_KIND_JUDGE", "jev")
            .env("NOMD_KIND_JUDGE_URL", &url)
            .env("TYPESAFE_API_KEY", "test-key")
            .env("NOMD_DB", &db)
            .current_dir(d)
            .args(args)
            .output()
            .unwrap()
    };
    let out = run(&["add", "Uploads are never retried", "-k", "decision"]);
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains(
            "not created: the check of the decision did not run (Jev's answer has no \
             'objective'), and the project has an objective"
        ),
        "{err}"
    );
    assert_eq!(ok(d, &db, &["ls"]).trim(), "(nothing)");
    // A task is not checked against the objective: created, with the note.
    let out = run(&["add", "Retry the upload"]);
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).starts_with("created #1\n"));
    // No judge: the agent checks it (the owner's answer of 20/12/2026).
    // Without its reading, refused, with the objective to read it against.
    let out = nomd(
        d,
        &db,
        &["add", "Uploads are never retried", "-k", "decision"],
    );
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    let version = nomd_core::objective_version("Never lose an upload.");
    let again =
        format!("--objective agrees or --objective diverges, and --objective-version {version}");
    assert!(
        err.contains("not created: no judge runs here")
            && err.contains(&again)
            && err.contains(&format!(
                "The objective, version {version}:\nNever lose an upload."
            )),
        "{err}"
    );
    // A reading with no version, or of another version (the objective
    // changed since it was read): refused, with the objective as it is.
    let out = nomd(
        d,
        &db,
        &[
            "add",
            "Uploads are never retried",
            "-k",
            "decision",
            "--objective",
            "diverges",
        ],
    );
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("does not name the version of the objective you read") && err.contains(&again),
        "{err}"
    );
    let out = nomd(
        d,
        &db,
        &[
            "add",
            "Uploads are never retried",
            "-k",
            "decision",
            "--objective",
            "agrees",
            "--objective-version",
            "0badc0de",
        ],
    );
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains(&format!(
            "is of its version 0badc0de, and the objective is version {version} now"
        )),
        "{err}"
    );
    // A version with no reading is not taken.
    let out = nomd(
        d,
        &db,
        &[
            "add",
            "Uploads are never retried",
            "-k",
            "decision",
            "--objective-version",
            &version,
        ],
    );
    assert!(!out.status.success());
    assert_eq!(ok(d, &db, &["ls", "-k", "decision"]).trim(), "(nothing)");
    // Read as diverging: recorded with the question to the owner.
    let said = ok(
        d,
        &db,
        &[
            "add",
            "Uploads are never retried",
            "-k",
            "decision",
            "--objective",
            "diverges",
            "--objective-version",
            &version,
        ],
    );
    assert!(
        said.starts_with(
            "created #2\nnote: you read decision #2 as diverging from the project objective: \
             the owner settles it. Task #3 waits on them (awaiting_owner)"
        ) && said.contains("(nomd answer 3 <letter>)"),
        "{said}"
    );
    assert!(ok(d, &db, &["show", "3"]).contains("status: awaiting_owner"));
    // Read as agreeing: recorded alone.
    let said = ok(
        d,
        &db,
        &[
            "add",
            "Failed uploads are kept",
            "-k",
            "decision",
            "--objective",
            "agrees",
            "--objective-version",
            &version,
        ],
    );
    assert_eq!(said, "created #4\n");
    // Without an objective, nothing changes for a decision.
    ok(d, &db, &["objective", "--clear"]);
    let said = ok(
        d,
        &db,
        &["add", "Uploads go through the queue", "-k", "decision"],
    );
    assert_eq!(said, "created #5\n");
    let out = run(&["add", "Uploads wait in the queue", "-k", "decision"]);
    assert!(out.status.success());
}

/// Review of aff91a9 (#668): `nomd update --kind decision` checks the item
/// against the objective as `add` checks a new decision: with no judge,
/// refused without the agent's reading, and asked when it reads a
/// divergence; with Jev, asked when Jev reads one, and refused when the
/// check does not run. Nothing changes when it is refused.
#[test]
fn an_item_made_a_decision_is_checked_against_the_objective() {
    let (dir, db) = new_project();
    let d = dir.path();
    ok(d, &db, &["objective", "--set", "Never lose an upload."]);
    let version = nomd_core::objective_version("Never lose an upload.");
    assert_eq!(
        ok(
            d,
            &db,
            &["add", "Uploads are dropped when full", "-k", "note"]
        ),
        "created #1\n"
    );
    let out = nomd(d, &db, &["update", "1", "--kind", "decision"]);
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    // The reading names the version of the item's text too (review of
    // abed461), which the refusal shows with the text.
    let item = nomd_core::item_version("Uploads are dropped when full", None);
    assert!(
        err.contains("not changed: no judge runs here")
            && err.contains(&format!(
                "make it a decision again with --objective agrees or --objective diverges, \
                 --objective-version {version} and --item-version {item}"
            ))
            && err.contains(&format!(
                "The objective, version {version}:\nNever lose an upload.\n\nThe item as the \
                 update leaves it, version {item}:\nUploads are dropped when full"
            )),
        "{err}"
    );
    assert!(ok(d, &db, &["show", "1"]).contains("kind: note"));
    // Without --item-version: refused, nothing changed.
    let out = nomd(
        d,
        &db,
        &[
            "update",
            "1",
            "--kind",
            "decision",
            "--objective",
            "diverges",
            "--objective-version",
            &version,
        ],
    );
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains(
            "not changed: your reading does not name the version of the item's title and body \
             you read"
        ) && err.contains(&format!("--item-version {item}")),
        "{err}"
    );
    assert!(ok(d, &db, &["show", "1"]).contains("kind: note"));
    let said = ok(
        d,
        &db,
        &[
            "update",
            "1",
            "--kind",
            "decision",
            "--objective",
            "diverges",
            "--objective-version",
            &version,
            "--item-version",
            &item,
        ],
    );
    assert!(
        said.starts_with(
            "updated #1\nnote: you read decision #1 as diverging from the project objective: \
             the owner settles it. Task #2 waits on them (awaiting_owner)"
        ) && said.contains("(nomd answer 2 <letter>)"),
        "{said}"
    );
    let shown = ok(d, &db, &["show", "2"]);
    assert!(shown.contains("status: awaiting_owner"), "{shown}");
    assert!(ok(d, &db, &["show", "1"]).contains("kind: decision"));
    // Review of fc18780: --kind decision on an item that is a decision
    // already (another write may have made it one since it was read) is
    // refused, nothing changed; without --kind, an edit.
    let out = nomd(
        d,
        &db,
        &["update", "1", "--kind", "decision", "-b", "Then dropped."],
    );
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("not changed: item 1 is a decision already")
            && err.contains(
                "update it without --kind. An edit is not checked against the project objective: \
                 a change you read as diverging from it goes to the owner first, as a task linked \
                 to the decision waiting on them."
            ),
        "{err}"
    );
    assert!(!ok(d, &db, &["show", "1"]).contains("Then dropped."));
    // Review of 4455366: with the agent's reading of it as diverging, the
    // refusal does not send it to an edit, which would write it with no
    // question, but to the owner first; nothing changed. Review of
    // 1c9799a: task #2, linked to the decision and waiting on the owner,
    // asks about making it one, not about this change, which it does not
    // spare a question of its own; and the decision is shown whole
    // (--full), the tasks linked to it with their status.
    let dropped = nomd_core::item_version("Uploads are dropped when full", Some("Then dropped."));
    let out = nomd(
        d,
        &db,
        &[
            "update",
            "1",
            "--kind",
            "decision",
            "-b",
            "Then dropped.",
            "--objective",
            "diverges",
            "--objective-version",
            &version,
            "--item-version",
            &dropped,
        ],
    );
    assert!(!out.status.success());
    // Review of 1d18ed2: compared whole (a check of fragments would pass a
    // refusal that added another wording offering the edit), and it says
    // to read each linked task's question, which its title and status in
    // the decision's links do not tell.
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        err.trim_end(),
        "nomd: not changed: item 1 is a decision already, and the update says it makes it one \
         (#668): another write may have made it one since you read it, and what the update gives \
         would be written over that decision with no check against the project objective. You \
         read what the update makes of it as diverging from the objective: that is the owner's \
         to settle, and an edit of the decision (nomd update without --kind) is neither checked \
         against the objective nor put to them, so do not change it with one. Look at the \
         decision as it is now, whole, with its links (nomd show 1 --full). If it diverges, or \
         would with your change, put it to them before you change it, unless a task linked to it \
         already waits on them about this same change. What such a task asks is in its question, \
         not in the title and status the decision's links show: two tasks with one title may ask \
         opposite things. Open each task linked to it that waits on them whole (nomd show <that \
         task> --full) and read its question (asks the owner), its alternatives and its body \
         before you decide: such a task asks about your change only if they say that change, \
         what you meant to write. The question the project puts when a decision is recorded or \
         made one (Decision #1 ...: does it hold, or does the objective change?) asks whether the \
         decision as it was then holds, not about a change of it made after; nor does one about \
         another change, or one not waiting on them, ask about yours. Unless you can confirm \
         that one asks about your change, put yours to them: a task (nomd add --kind task) that \
         says what diverges and the change you meant, linked to the decision (nomd link 1 \
         related <that task>) and moved to awaiting_owner (nomd status <that task> awaiting_owner \
         --reason <the question> --choice <each alternative>), with the alternatives: keep the \
         decision as it is, change it so, or change the objective. Change the decision as they \
         answer."
    );
    let whole = ok(d, &db, &["show", "1", "--full"]);
    assert!(
        !whole.contains("Then dropped.")
            && whole.contains("#2 task")
            && whole.contains("(awaiting_owner)")
            && !whole.contains("asks the owner"),
        "{whole}"
    );
    // Task #2 opened whole, as the refusal says: its question is about
    // making decision 1 one, read as diverging, not about this change.
    // Review of a8bebc8: it is the question the project puts, in the form
    // the refusal cites; its alternatives, the whole block compared (a show
    // that lost them passed a check of the question alone), and its body,
    // which names the decision by its title, say nothing of the change of
    // the body either, so it does not spare a question about it.
    let task = ok(d, &db, &["show", "2", "--full"]);
    assert!(
        task.contains(
            "asks the owner: Decision #1 diverges from the project objective (the agent's \
             reading): does it hold, or does the objective change?\n  a) Keep the decision: It \
             holds as recorded, and the objective stays as it is.\n  b) Discard the decision: It \
             goes against where the project is going: #1 is discarded.\n  c) Change the \
             objective: The decision is where the project is going now: the objective is \
             rewritten to take it in.\n"
        ) && task.contains("Decision #1: Uploads are dropped when full\n")
            && !task.contains("Then dropped."),
        "{task}"
    );
    // Not confirmed to ask about the change, so the agent puts it to the
    // owner, as the refusal says: task #3, linked to the decision.
    ok(
        d,
        &db,
        &[
            "add",
            "Decision 1: uploads dropped diverges from the objective",
            "-k",
            "task",
            "-b",
            "The change meant, of the body of decision #1: Then dropped.",
        ],
    );
    ok(d, &db, &["link", "1", "related", "3"]);
    let mine = "Uploads dropped: does decision 1 change so?";
    ok(
        d,
        &db,
        &[
            "status",
            "3",
            "awaiting_owner",
            "--reason",
            mine,
            "--choice",
            "keep: the decision as it is",
            "--choice",
            "change it so: then dropped",
            "--choice",
            "objective: change the objective",
        ],
    );
    let task = ok(d, &db, &["show", "3", "--full"]);
    assert!(
        task.contains(&format!(
            "asks the owner: {mine}\n  a) keep: the decision as it is\n  b) change it so: then \
             dropped\n  c) objective: change the objective\n"
        )),
        "{task}"
    );
    assert!(!ok(d, &db, &["show", "1"]).contains("Then dropped."));
    // The owner answers change it so: the decision changed as they answer,
    // without --kind, an edit (not checked, #673).
    ok(d, &db, &["answer", "3", "b"]);
    ok(d, &db, &["update", "1", "-b", "Then dropped."]);
    assert!(ok(d, &db, &["show", "1"]).contains("Then dropped."));
    // With Jev: what it reads decides, as for a new decision.
    let judged = |body: &str, args: &[&str]| {
        let (url, _) = serve_always(body);
        common::command(env!("CARGO_BIN_EXE_nomd"))
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env("NOMD_RELEVANCE", "off")
            .env("NOMD_KIND_JUDGE", "jev")
            .env("NOMD_KIND_JUDGE_URL", &url)
            .env("TYPESAFE_API_KEY", "test-key")
            .env("NOMD_DB", &db)
            .current_dir(d)
            .args(args)
            .output()
            .unwrap()
    };
    ok(d, &db, &["add", "Uploads skip the retry", "-k", "note"]);
    let out = judged(
        r#"{"answers": {"objective": {"noul": 0.88}}}"#,
        &["update", "4", "--kind", "decision"],
    );
    assert!(out.status.success());
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(
        said.starts_with(
            "updated #4\nnote: Jev reads decision #4 as diverging from the project objective \
             (0.88)"
        ),
        "{said}"
    );
    ok(d, &db, &["add", "Uploads wait for the night", "-k", "note"]);
    let out = judged(r#"{"answers": {}}"#, &["update", "6", "--kind", "decision"]);
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("not changed: the check of the decision did not run"),
        "{err}"
    );
    assert!(ok(d, &db, &["show", "6"]).contains("kind: note"));
}

/// #668: `import-md` checks each decision it brings against the objective
/// before it writes it, as `add` does; a check that does not run stops
/// the import there, and importing again goes on from it. With no judge,
/// every decision goes to the owner.
#[test]
fn import_md_checks_each_decision_against_the_objective() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    std::fs::write(
        d.join("decisions.md"),
        "# Decisions\n\n## Only Claude Code is supported\n\nCodex is refused.\n\n\
         ## Items live in SQLite\n\nOne file, no server.\n",
    )
    .unwrap();
    let import = |db: &Path, body: &str| {
        let (url, _) = serve_always(body);
        common::command(env!("CARGO_BIN_EXE_nomd"))
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env("NOMD_RELEVANCE", "off")
            .env("NOMD_KIND_JUDGE", "jev")
            .env("NOMD_KIND_JUDGE_URL", &url)
            .env("TYPESAFE_API_KEY", "test-key")
            .env("NOMD_DB", db)
            .current_dir(d)
            .args(["import-md", "decisions.md", "--apply"])
            .output()
            .unwrap()
    };
    let db = d.join("state.db");
    ok(d, &db, &["init"]);
    ok(
        d,
        &db,
        &["objective", "--set", "A local memory for any harness."],
    );
    let out = import(&db, r#"{"answers": {"objective": {"noul": 0.9}}}"#);
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{said}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        said.contains(
            "Jev reads decision #1 as diverging from the project objective: the owner settles \
             it. Task #2 waits on them (awaiting_owner)"
        ) && said.contains("Task #4 waits on them"),
        "{said}"
    );
    assert!(ok(d, &db, &["show", "2"]).contains("status: awaiting_owner"));

    // A check that does not run: nothing of the decision, the import
    // stops; once the check runs, importing again brings it.
    let stopped = d.join("stopped.db");
    ok(d, &stopped, &["init"]);
    ok(
        d,
        &stopped,
        &["objective", "--set", "A local memory for any harness."],
    );
    let out = import(&stopped, r#"{"answers": {}}"#);
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("was not imported, nor what follows it: its check against the project objective did not run (Jev's answer has no 'objective')"),
        "{err}"
    );
    assert_eq!(ok(d, &stopped, &["ls"]).trim(), "(nothing)");
    let out = import(&stopped, r#"{"answers": {"objective": {"noul": 0.1}}}"#);
    assert!(out.status.success());
    assert_eq!(
        ok(d, &stopped, &["ls", "-k", "decision"]).lines().count(),
        2
    );
    assert!(!String::from_utf8_lossy(&out.stdout).contains("diverging"));

    // No judge: every decision comes in with a question to the owner (the
    // owner's answer of 20/12/2026).
    let off = d.join("off.db");
    ok(d, &off, &["init"]);
    ok(
        d,
        &off,
        &["objective", "--set", "A local memory for any harness."],
    );
    let said = ok(d, &off, &["import-md", "decisions.md", "--apply"]);
    assert!(
        said.contains(
            "decision #1 was not checked against the project objective: no judge runs here"
        ) && said.contains("the owner settles it. Task #2 waits on them (awaiting_owner)")
            && said.contains("decision #3 was not checked")
            && said.contains("Task #4 waits on them"),
        "{said}"
    );
    let task = ok(d, &off, &["show", "2"]);
    assert!(
        task.contains("status: awaiting_owner")
            && task
                .contains("Decision #1 was imported with no check against the project objective"),
        "{task}"
    );
}

mod common;

use common::{new_db, open, store};
use nomd_core::session_log::{CallVia, NewCall};
use nomd_core::verify::{Finding, Severity, VerifyOptions};
use nomd_core::{Kept, Kind, NewItem, Status, Store};

const CHECK: VerifyOptions = VerifyOptions {
    full: true,
    fix: false,
};
const FIX: VerifyOptions = VerifyOptions {
    full: true,
    fix: true,
};

fn find<'a>(f: &'a [Finding], check: &str) -> Option<&'a Finding> {
    f.iter().find(|x| x.check == check)
}

fn sql(s: &Store, q: &str) {
    s.connection().execute_batch(q).unwrap();
}

#[test]
fn healthy_database_has_nothing_to_say() {
    let mut s = store();
    let a = s.create_item(NewItem::new(Kind::Task, "a")).unwrap();
    s.set_status(a, Status::InProgress, None).unwrap();
    s.create_rule("project", "r", false).unwrap();
    assert_eq!(s.verify(None, CHECK).unwrap(), []);
}

#[test]
fn search_index_problems_are_found_and_fixed() {
    let mut s = store();
    let a = s.create_item(NewItem::new(Kind::Task, "Sessões")).unwrap();
    s.create_item(NewItem::new(Kind::Task, "Outro")).unwrap();
    // Outdated shadow column, and an index entry removed behind its back.
    sql(
        &s,
        &format!("UPDATE items SET search_title = 'velho' WHERE id = {a}"),
    );
    sql(
        &s,
        "INSERT INTO items_fts(items_fts, rowid, search_title, search_body)
         SELECT 'delete', id, search_title, search_body FROM items WHERE id = 2",
    );

    let f = s.verify(None, CHECK).unwrap();
    let idx = find(&f, "search index").unwrap();
    assert_eq!(idx.severity, Severity::Warning);
    assert!(
        idx.message.contains("items_fts") && idx.message.contains("1 row"),
        "{idx:?}"
    );
    assert!(!idx.fixed);

    assert!(
        find(&s.verify(None, FIX).unwrap(), "search index")
            .unwrap()
            .fixed
    );
    assert_eq!(s.verify(None, CHECK).unwrap(), []);
    assert_eq!(s.search("sessão", 5).unwrap().len(), 1);
}

/// #831: the check of the index is a write. Another process holding the
/// write lock is an error of `verify`, not a broken index to rebuild, and a
/// note the last slow checks left about the index stands meanwhile.
#[test]
fn a_locked_database_is_not_a_broken_search_index() {
    let (_dir, db) = new_db();
    let mut s = open(&db);
    s.create_item(NewItem::new(Kind::Task, "a")).unwrap();
    sql(
        &s,
        "INSERT INTO meta(key, value) VALUES ('upkeep_notes', 'search index		as noted')",
    );
    s.connection()
        .busy_timeout(std::time::Duration::ZERO)
        .unwrap();
    let other = open(&db);
    sql(&other, "BEGIN IMMEDIATE");
    for opts in [CHECK, FIX] {
        let e = s.verify(None, opts).unwrap_err();
        assert!(e.to_string().contains("database is locked"), "{e}");
    }
    assert_eq!(s.upkeep_notes().unwrap(), ["as noted"]);

    sql(&other, "ROLLBACK");
    assert_eq!(s.verify(None, CHECK).unwrap(), []);
    assert_eq!(s.upkeep_notes().unwrap(), Vec::<String>::new());
}

/// #831: an index in a format FTS5 does not read fails its check with a plain
/// `SQLITE_ERROR`, not as corruption: still a broken index.
#[test]
fn an_index_fts5_cannot_read_is_a_broken_one() {
    let (_dir, db) = new_db();
    sql(
        &open(&db),
        "INSERT INTO meta(key, value) VALUES ('upkeep_notes', 'search index\t\tas noted');
         UPDATE items_fts_config SET v = 99 WHERE k = 'version'",
    );
    // Looked at again by the note.
    let notes = open(&db).upkeep_notes().unwrap();
    assert!(
        notes.len() == 1 && notes[0].contains("items_fts out of sync"),
        "{notes:?}"
    );
}

/// #884: such an index fails `PRAGMA integrity_check` too. `verify` still
/// gives every finding, and `--fix` and `reindex` make the index anew.
#[test]
fn an_index_fts5_cannot_read_is_found_and_made_anew() {
    let breaks = [
        "UPDATE items_fts_config SET v = 99 WHERE k = 'version';
         UPDATE rules_fts_config SET v = 99 WHERE k = 'version';",
        "DROP TABLE items_fts_config",
        "DROP TABLE items_fts_data",
    ];
    for broken in breaks {
        for by_reindex in [false, true] {
            let (_dir, db) = new_db();
            {
                let mut s = open(&db);
                s.create_item(NewItem::new(Kind::Task, "Sessões")).unwrap();
                s.create_rule("project", "Regra", false).unwrap();
                // Outdated too: its repair writes through the triggers.
                sql(&s, "UPDATE items SET search_title = 'velho'");
                sql(&s, broken);
            }
            let schema = |s: &Store| -> Vec<String> {
                let mut q = s
                    .connection()
                    .prepare(
                        "SELECT sql FROM sqlite_schema
                          WHERE sql IS NOT NULL AND name NOT LIKE 'sqlite_%' ORDER BY sql",
                    )
                    .unwrap();
                let rows = q.query_map([], |r| r.get(0)).unwrap();
                rows.map(Result::unwrap).collect()
            };
            let mut s = open(&db);
            for full in [true, false] {
                let f = s.verify(None, VerifyOptions { full, fix: false }).unwrap();
                let idx = find(&f, "search index").unwrap();
                assert!(idx.fixable && idx.message.contains("items_fts"), "{f:?}");
                assert_eq!(f.len(), 1, "{broken}: {f:?}");
            }
            if by_reindex {
                s.reindex().unwrap();
            } else {
                let f = s.verify(None, FIX).unwrap();
                assert!(find(&f, "search index").unwrap().fixed, "{broken}: {f:?}");
            }
            assert_eq!(s.verify(None, CHECK).unwrap(), [], "{broken}");
            assert_eq!(schema(&s), schema(&store()), "{broken}");
            drop(s);
            let mut s = open(&db);
            assert_eq!(s.search("sessão", 5).unwrap().len(), 1);
            s.create_item(NewItem::new(Kind::Task, "Outra sessão"))
                .unwrap();
            assert_eq!(s.search("sessão", 5).unwrap().len(), 2);
        }
    }
}

/// #884: what is wrong elsewhere in the database is not hidden by an index
/// that cannot be read.
#[test]
fn an_unreadable_index_hides_no_other_problem() {
    let (_dir, db) = new_db();
    {
        let mut s = open(&db);
        s.create_item(NewItem::new(Kind::Task, "a")).unwrap();
        sql(
            &s,
            "UPDATE items_fts_config SET v = 99 WHERE k = 'version';
             PRAGMA ignore_check_constraints = ON;
             UPDATE items SET priority = 77;",
        );
    }
    let f = open(&db).verify(None, CHECK).unwrap();
    assert!(
        find(&f, "integrity").unwrap().message.contains("items"),
        "{f:?}"
    );
    assert!(find(&f, "search index").is_some(), "{f:?}");
}

/// #884: nor by the name of a table, whatever it is: each is checked by its
/// name, and `--fix` still makes the index anew.
#[test]
fn an_unreadable_index_is_found_beside_a_table_of_any_name() {
    for name in ["a\"b", "\"", "a'b", "a) b", "99"] {
        let (_dir, db) = new_db();
        let quoted = format!("\"{}\"", name.replace('"', "\"\""));
        {
            let mut s = open(&db);
            s.create_item(NewItem::new(Kind::Task, "Sessões")).unwrap();
            sql(
                &s,
                &format!(
                    "CREATE TABLE {quoted} (n INTEGER CHECK (n < 5));
                     PRAGMA ignore_check_constraints = ON;
                     INSERT INTO {quoted} VALUES (77);
                     UPDATE items_fts_config SET v = 99 WHERE k = 'version';"
                ),
            );
        }
        let mut s = open(&db);
        for full in [true, false] {
            let f = s.verify(None, VerifyOptions { full, fix: false }).unwrap();
            let integrity = find(&f, "integrity").unwrap();
            assert!(integrity.message.contains(name), "{name}: {f:?}");
            assert!(find(&f, "search index").is_some(), "{name}: {f:?}");
        }
        let f = s.verify(None, FIX).unwrap();
        assert!(find(&f, "search index").unwrap().fixed, "{name}: {f:?}");
        let f = s.verify(None, CHECK).unwrap();
        assert!(find(&f, "search index").is_none(), "{name}: {f:?}");
        assert_eq!(s.search("sessão", 5).unwrap().len(), 1, "{name}");
    }
}

/// #884: nor by a temporary table of the same name, which an unqualified
/// name in the check would mean instead.
#[test]
fn an_unreadable_index_hides_no_problem_behind_a_temporary_table() {
    let (_dir, db) = new_db();
    sql(
        &open(&db),
        "CREATE TABLE other (n INTEGER CHECK (n < 5));
         PRAGMA ignore_check_constraints = ON;
         INSERT INTO other VALUES (77);
         UPDATE items_fts_config SET v = 99 WHERE k = 'version';",
    );
    let mut s = open(&db);
    sql(&s, "CREATE TEMP TABLE other (n INTEGER)");
    for full in [true, false] {
        let f = s.verify(None, VerifyOptions { full, fix: false }).unwrap();
        let integrity = find(&f, "integrity").unwrap();
        assert!(integrity.message.contains("other"), "{f:?}");
        assert!(find(&f, "search index").is_some(), "{f:?}");
    }
}

/// #890: SQLite's own check speaks of a corrupt index too. That is no reason
/// to restore a backup, and hides nothing it says of the rest.
#[test]
fn a_corrupt_index_is_not_an_integrity_error() {
    let breaks = [
        "DELETE FROM items_fts_data",
        "DELETE FROM items_fts_data WHERE id > 10",
        "UPDATE items_fts_data SET block = x'00' WHERE id > 10",
        "UPDATE items_fts_data SET block = x'00000000000100' WHERE id = 10",
        "DELETE FROM rules_fts_data WHERE id > 10",
    ];
    let mut said = Vec::new();
    for broken in breaks {
        let (_dir, db) = new_db();
        {
            let mut s = open(&db);
            s.create_item(NewItem::new(Kind::Task, "Sessões")).unwrap();
            s.create_rule("project", "Regra", false).unwrap();
            sql(&s, broken);
        }
        let mut s = open(&db);
        let line: String = s
            .connection()
            .query_row("PRAGMA integrity_check", [], |r| r.get(0))
            .unwrap();
        assert_ne!(line, "ok", "{broken}");
        said.push(line);
        for full in [true, false] {
            let f = s.verify(None, VerifyOptions { full, fix: false }).unwrap();
            assert_eq!(f.len(), 1, "{broken}: {f:?}");
            assert_eq!(f[0].check, "search index", "{broken}: {f:?}");
        }

        sql(
            &s,
            "PRAGMA ignore_check_constraints = ON;
             UPDATE items SET priority = 77;
             PRAGMA ignore_check_constraints = OFF;",
        );
        let f = s.verify(None, CHECK).unwrap();
        let message = &find(&f, "integrity").unwrap().message;
        assert!(
            message.contains("items") && !message.contains("_fts"),
            "{broken}: {message}"
        );
        sql(&s, "UPDATE items SET priority = 2");

        let f = s.verify(None, FIX).unwrap();
        assert!(f.len() == 1 && f[0].fixed, "{broken}: {f:?}");
        assert_eq!(s.verify(None, CHECK).unwrap(), [], "{broken}");
    }
    // More than one way FTS5 words it was seen.
    for way in ["fts5: corruption found", "fts5: corrupt structure"] {
        assert!(said.iter().any(|l| l.starts_with(way)), "{way}: {said:?}");
    }
}

/// #288: the resolution is part of what `search_body` holds; a row
/// without it is outdated.
#[test]
fn a_resolution_left_out_of_the_index_is_outdated() {
    let mut s = store();
    let a = s.create_item(NewItem::new(Kind::Bug, "Busca")).unwrap();
    s.set_status(a, Status::InProgress, None).unwrap();
    s.finish_item(
        a,
        Some("commit afb8b30"),
        Some(&Kept::Nothing("nada a guardar".into())),
    )
    .unwrap();
    assert_eq!(s.verify(None, CHECK).unwrap(), []);

    // As v18 wrote it: the body only (none here).
    sql(
        &s,
        &format!("UPDATE items SET search_body = NULL WHERE id = {a}"),
    );
    assert!(s.search("afb8b30", 5).unwrap().is_empty());
    let f = s.verify(None, CHECK).unwrap();
    let idx = find(&f, "search index").unwrap();
    assert!(idx.message.contains("1 row(s) with outdated"), "{idx:?}");
    assert!(
        find(&s.verify(None, FIX).unwrap(), "search index")
            .unwrap()
            .fixed
    );
    assert_eq!(s.search("afb8b30", 5).unwrap()[0].id, a);
}

#[test]
fn cycles_made_outside_the_core_are_errors() {
    let mut s = store();
    let a = s.create_item(NewItem::new(Kind::Task, "a")).unwrap();
    let b = s.create_item(NewItem::new(Kind::Task, "b")).unwrap();
    sql(
        &s,
        &format!(
            "INSERT INTO links(src_id, dst_id, kind) VALUES ({a}, {b}, 'blocks'), ({b}, {a}, 'blocks');
             UPDATE items SET parent_id = {b} WHERE id = {a};
             UPDATE items SET parent_id = {a} WHERE id = {b};"
        ),
    );
    let f = s.verify(None, CHECK).unwrap();
    let cycles: Vec<&Finding> = f.iter().filter(|x| x.check == "cycles").collect();
    assert_eq!(cycles.len(), 2, "{f:?}");
    assert!(cycles.iter().all(|c| c.severity == Severity::Error));
    assert_eq!(f[0].severity, Severity::Error, "errors first");
}

#[test]
fn stale_work_sessions_and_claims() {
    let mut s = store();
    let a = s.create_item(NewItem::new(Kind::Task, "quiet")).unwrap();
    s.set_status(a, Status::InProgress, None).unwrap();
    let b = s.create_item(NewItem::new(Kind::Task, "held")).unwrap();
    let c = s
        .create_item(NewItem::new(Kind::Task, "old claim"))
        .unwrap();
    s.claim(c, "someone").unwrap();

    // A session that ended still holding a claim (written before
    // SessionEnd released claims: no claim is taken for an ended one now,
    // #644), and one never ended.
    let ended = s.start_session(Some("x")).unwrap();
    s.claim(b, &nomd_core::session_holder(ended)).unwrap();
    sql(
        &s,
        &format!("UPDATE sessions SET ended_at = '2020-01-02T00:00:00Z' WHERE id = {ended}"),
    );
    let never = s.start_session(Some("y")).unwrap();
    let current = s.start_session(Some("z")).unwrap();
    sql(
        &s,
        &format!(
            "UPDATE items SET updated_at = '2020-01-01T00:00:00Z' WHERE id = {a};
             UPDATE items SET claimed_at = '2020-01-01T00:00:00Z' WHERE id = {c};
             UPDATE sessions SET started_at = '2020-01-01T00:00:00Z' WHERE id IN ({never}, {current});"
        ),
    );

    let f = s.verify(None, CHECK).unwrap();
    assert!(
        find(&f, "stale work")
            .unwrap()
            .message
            .contains(&format!("#{a}"))
    );
    let sessions = find(&f, "sessions").unwrap();
    assert!(
        sessions.message.contains(&never.to_string()),
        "{sessions:?}"
    );
    assert!(
        !sessions.message.contains(&current.to_string()),
        "the running session is not stale"
    );
    let claims: Vec<&Finding> = f.iter().filter(|x| x.check == "claims").collect();
    assert_eq!(claims.len(), 2, "{claims:?}");

    s.verify(None, FIX).unwrap();
    assert_eq!(s.get_item(b).unwrap().claimed_by, None, "orphan released");
    assert_eq!(
        s.get_item(c).unwrap().claimed_by.as_deref(),
        Some("someone"),
        "an old claim is only reported"
    );
    assert!(s.get_session(never).unwrap().unwrap().ended_at.is_some());
    assert!(s.get_session(current).unwrap().unwrap().ended_at.is_none());
}

/// #383: each finding says whether `fix` has a repair for it, and a run
/// with `fix` tells a repair that failed (fixable, not fixed) from a
/// finding that has none.
#[test]
fn each_finding_says_whether_fix_repairs_it() {
    let mut s = store();
    let quiet = s.create_item(NewItem::new(Kind::Task, "quiet")).unwrap();
    s.set_status(quiet, Status::InProgress, None).unwrap();
    let held = s
        .create_item(NewItem::new(Kind::Task, "old claim"))
        .unwrap();
    s.claim(held, "someone").unwrap();
    let never = s.start_session(Some("never")).unwrap();
    s.set_session(None);
    sql(
        &s,
        &format!(
            "UPDATE items SET updated_at = '2020-01-01T00:00:00Z' WHERE id = {quiet};
             UPDATE items SET claimed_at = '2020-01-01T00:00:00Z' WHERE id = {held};
             UPDATE items SET search_title = 'velho' WHERE id = {held};
             UPDATE sessions SET started_at = '2020-01-01T00:00:00Z' WHERE id = {never};"
        ),
    );

    let f = s.verify(None, CHECK).unwrap();
    let fixable = |f: &[Finding], check| find(f, check).map(|x| x.fixable);
    assert_eq!(fixable(&f, "stale work"), Some(false), "{f:?}");
    assert_eq!(fixable(&f, "claims"), Some(false), "{f:?}");
    assert_eq!(fixable(&f, "sessions"), Some(true), "{f:?}");
    assert_eq!(fixable(&f, "search index"), Some(true), "{f:?}");
    assert!(f.iter().all(|x| !x.fixed), "{f:?}");

    // Ending the session is refused: its repair fails, the others are made.
    sql(
        &s,
        "CREATE TRIGGER refuse_end BEFORE UPDATE OF ended_at ON sessions
         BEGIN SELECT RAISE(ABORT, 'refused'); END;",
    );
    let f = s.verify(None, FIX).unwrap();
    let sessions = find(&f, "sessions").unwrap();
    assert!(sessions.fixable && !sessions.fixed, "{sessions:?}");
    assert!(find(&f, "search index").unwrap().fixed, "{f:?}");
    let stale = find(&f, "stale work").unwrap();
    assert!(!stale.fixable && !stale.fixed, "{stale:?}");

    sql(&s, "DROP TRIGGER refuse_end");
    let f = s.verify(None, FIX).unwrap();
    assert!(find(&f, "sessions").unwrap().fixed, "{f:?}");
    assert!(s.get_session(never).unwrap().unwrap().ended_at.is_some());
}

/// #585: a repair of several things that fails for one is made for the
/// others, the finding says of which it failed and why, and a session's
/// start gives it even when it is only information.
#[test]
fn a_repair_that_fails_says_why_and_keeps_no_other_from_being_made() {
    let mut s = store();
    let open: Vec<i64> = ["a", "b", "c"]
        .iter()
        .map(|id| s.start_session(Some(id)).unwrap())
        .collect();
    s.set_session(None);
    let refused = open[0];
    sql(
        &s,
        &format!(
            "UPDATE sessions SET started_at = '2020-01-01T00:00:00Z';
             CREATE TRIGGER refuse_end BEFORE UPDATE OF ended_at ON sessions
             WHEN NEW.id = {refused} BEGIN SELECT RAISE(ABORT, 'refused'); END;"
        ),
    );
    let f = s.verify(None, CHECK).unwrap();
    let found = find(&f, "sessions").unwrap();
    assert_eq!(found.repair_error, None, "{found:?}");
    assert!(!found.needs_attention(), "{found:?}");

    let f = s.verify_start().unwrap();
    let found = find(&f, "sessions").unwrap();
    assert!(found.fixable && !found.fixed, "{found:?}");
    let why = found.repair_error.clone().expect("why it failed");
    assert!(why.starts_with(&format!("{refused}: ")), "{why}");
    assert!(why.ends_with("refused"), "{why}");
    assert!(found.needs_attention(), "{found:?}");
    assert!(
        found.note().ends_with(&format!("(repair failed: {why})")),
        "{found:?}"
    );
    let ended: Vec<bool> = open
        .iter()
        .map(|&id| s.get_session(id).unwrap().unwrap().ended_at.is_some())
        .collect();
    assert_eq!(ended, [false, true, true]);
}

/// Logs a call of session `id` that started `ago` (SQL modifier, such as
/// `-2 minutes`), as the MCP server does for each tool call.
fn call(s: &mut Store, id: i64, ago: &str) {
    let before = s.actor().session_id;
    s.set_session(Some(id));
    let mark = s.call_mark().unwrap();
    s.log_call(&mark, &NewCall::new(CallVia::Mcp, "start"))
        .unwrap();
    s.set_session(before);
    sql(
        s,
        &format!(
            "UPDATE calls SET at = strftime('%Y-%m-%dT%H:%M:%SZ','now','{ago}')
              WHERE id = (SELECT max(id) FROM calls)"
        ),
    );
}

/// #296: a client of the MCP server with no hooks never sets
/// `activity_at`. Its session, opened a day and more ago, is alive while
/// its calls come, and its claims stay; quiet for a day, it ends.
#[test]
fn a_session_without_hooks_is_seen_by_its_calls() {
    let mut s = store();
    let held = s.create_item(NewItem::new(Kind::Task, "held")).unwrap();
    let busy = s.start_session(None).unwrap();
    s.set_status(held, Status::InProgress, None).unwrap();
    let idle = s.start_session(None).unwrap();
    let never = s.start_session(None).unwrap();
    s.set_session(None);
    call(&mut s, busy, "-2 hours");
    call(&mut s, busy, "-1 minutes");
    call(&mut s, idle, "-25 hours");
    sql(
        &s,
        &format!(
            "UPDATE sessions SET started_at = strftime('%Y-%m-%dT%H:%M:%SZ','now','-30 hours')
              WHERE id IN ({busy}, {idle}, {never})"
        ),
    );

    let f = s.verify(None, CHECK).unwrap();
    let sessions = find(&f, "sessions").unwrap();
    assert!(
        sessions.message.ends_with(&format!(": {idle}, {never}")),
        "{sessions:?}"
    );

    s.verify(None, FIX).unwrap();
    let ended = |id| s.get_session(id).unwrap().unwrap().ended_at.is_some();
    assert!(!ended(busy), "a call a minute ago");
    assert!(ended(idle) && ended(never));
    assert_eq!(
        s.get_item(held).unwrap().claimed_by,
        Some(nomd_core::session_holder(busy))
    );
}

/// #530: the line of another open session says when it was last seen by its
/// last call too: one with no hooks was "last seen" when it opened.
#[test]
fn an_open_session_without_hooks_is_last_seen_at_its_last_call() {
    let mut s = store();
    let id = s.start_session(None).unwrap();
    s.set_session(None);
    sql(
        &s,
        &format!("UPDATE sessions SET started_at = '2026-01-02T03:04:05Z' WHERE id = {id}"),
    );
    let line = |s: &Store| {
        let open = s.open_sessions().unwrap();
        nomd_core::render::open_session(&open[0], &s.draft(id).unwrap())
    };
    assert_eq!(s.draft(id).unwrap().seen, "2026-01-02T03:04:05Z");
    assert!(line(&s).contains("last seen 2026-01-02"), "{}", line(&s));
    call(&mut s, id, "-1 minutes");
    let at: String = s
        .connection()
        .query_row("SELECT max(at) FROM calls", [], |r| r.get(0))
        .unwrap();
    assert_eq!(s.draft(id).unwrap().seen, at);
    let seen = format!("last seen {}", nomd_core::render::time(&at));
    assert!(line(&s).contains(&seen), "{}", line(&s));
    // A hook after it counts as before.
    sql(
        &s,
        &format!("UPDATE sessions SET activity_at = '2999-01-01T00:00:00Z' WHERE id = {id}"),
    );
    assert_eq!(s.draft(id).unwrap().seen, "2999-01-01T00:00:00Z");
}

#[test]
fn sessions_whose_transcript_was_deleted_are_ended() {
    let tmp = tempfile::tempdir().unwrap();
    let path = |name: &str| tmp.path().join(name).to_string_lossy().replace('\'', "''");
    std::fs::write(tmp.path().join("alive.jsonl"), "{}\n").unwrap();

    let mut s = store();
    let gone = s.start_session(Some("gone")).unwrap();
    let alive = s.start_session(Some("alive")).unwrap();
    let fresh = s.start_session(Some("fresh")).unwrap();
    let no_prompt = s.start_session(Some("no-prompt")).unwrap();
    let no_folder = s.start_session(Some("no-folder")).unwrap();
    let relative = s.start_session(Some("relative")).unwrap();
    let calling = s.start_session(Some("calling")).unwrap();
    let current = s.start_session(Some("current")).unwrap();
    let quiet = "strftime('%Y-%m-%dT%H:%M:%SZ','now','-10 minutes')";
    let now = "strftime('%Y-%m-%dT%H:%M:%SZ','now')";
    for (id, transcript, prompt, at) in [
        (gone, path("gone.jsonl"), "'x'", quiet),
        (alive, path("alive.jsonl"), "'x'", quiet),
        (fresh, path("fresh.jsonl"), "'x'", now),
        (no_prompt, path("no-prompt.jsonl"), "NULL", quiet),
        (no_folder, path("missing/x.jsonl"), "'x'", quiet),
        (relative, "projects/x.jsonl".to_string(), "'x'", quiet),
        (calling, path("calling.jsonl"), "'x'", quiet),
        (current, path("current.jsonl"), "'x'", quiet),
    ] {
        sql(
            &s,
            &format!(
                "UPDATE sessions SET transcript = '{transcript}', last_prompt = {prompt},
                        activity_at = {at} WHERE id = {id};"
            ),
        );
    }
    // No hook for minutes, but a call now (#296).
    call(&mut s, calling, "-10 seconds");

    let f = s.verify(None, CHECK).unwrap();
    let sessions = find(&f, "sessions").unwrap();
    assert!(
        sessions.message.contains("transcript was deleted"),
        "{sessions:?}"
    );
    assert!(
        sessions.message.ends_with(&format!(": {gone}")),
        "{sessions:?}"
    );

    s.verify(None, FIX).unwrap();
    let ended = |id| s.get_session(id).unwrap().unwrap().ended_at.is_some();
    assert!(ended(gone));
    for id in [
        alive, fresh, no_prompt, no_folder, relative, calling, current,
    ] {
        assert!(!ended(id), "session {id} is not judged dead");
    }
}

/// #706, from its review: what the slow checks left is not given again
/// once it is settled, nor lost when it is not.
#[test]
fn a_note_of_the_slow_checks_goes_once_it_is_settled() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = open(&dir.path().join("state.db"));
    s.create_item(NewItem::new(Kind::Task, "Busca")).unwrap();
    let round = s.begin_upkeep(false).unwrap().unwrap();
    s.run_upkeep(round, None).unwrap();
    assert_eq!(s.upkeep_notes().unwrap(), Vec::<String>::new());

    let lines = "search index\t\tindex\nbackup\t\tdaily backup failed: full\n\
                 foreign keys\t\tkeys\nintegrity\t\tbad";
    s.connection()
        .execute(
            "UPDATE meta SET value = ?1 WHERE key = 'upkeep_notes'",
            [lines],
        )
        .unwrap();
    // The run made a backup, and nothing else is wrong.
    assert_eq!(s.upkeep_notes().unwrap(), Vec::<String>::new());

    std::fs::remove_dir_all(dir.path().join("backups")).unwrap();
    sql(&s, "UPDATE items SET search_title = 'velho'");
    let notes = s.upkeep_notes().unwrap();
    assert!(
        matches!(notes.as_slice(), [index, backup]
            if index.contains("1 row(s) with outdated") && backup.contains("full")),
        "{notes:?}"
    );
    // A repair that failed says why, for as long as it is needed (#585).
    sql(
        &s,
        "CREATE TRIGGER refuse_search BEFORE UPDATE OF search_title ON items
         BEGIN SELECT RAISE(ABORT, 'refused'); END;",
    );
    let round = s.begin_upkeep(false).unwrap().unwrap();
    s.run_upkeep(round, None).unwrap();
    let notes = s.upkeep_notes().unwrap();
    assert!(
        matches!(notes.as_slice(), [index] if index.ends_with("(repair failed: refused)")),
        "{notes:?}"
    );
    sql(&s, "DROP TRIGGER refuse_search");
    std::fs::remove_dir_all(dir.path().join("backups")).unwrap();
    // The next run repairs the one and makes the other.
    let round = s.begin_upkeep(false).unwrap().unwrap();
    s.run_upkeep(round, None).unwrap();
    assert_eq!(s.upkeep_notes().unwrap(), Vec::<String>::new());
    assert_eq!(s.search("busca", 5).unwrap().len(), 1);
}

/// #308: a scope that is not a valid glob is refused in a new rule and in
/// an edit; one stored before that is named, and holds back neither the
/// other fields nor the context.
#[test]
fn a_rule_scope_that_is_no_glob_is_refused_and_an_old_one_reported() {
    use nomd_core::RulePatch;
    const BAD: &str = "crates/[nomd/**";
    let scope = |v: &str| RulePatch {
        scope: Some(v.into()),
        ..Default::default()
    };
    let mut s = store();
    let e = s.create_rule(BAD, "Test it", false).unwrap_err();
    assert!(e.to_string().contains("not a valid path glob"), "{e}");
    let id = s.create_rule("crates/nomd/**", "Test it", false).unwrap();
    let e = s.update_rule(id, scope(BAD)).unwrap_err();
    assert!(e.to_string().contains("not a valid path glob"), "{e}");
    assert_eq!(s.verify(None, CHECK).unwrap(), []);

    sql(
        &s,
        &format!("UPDATE rules SET scope = '{BAD}' WHERE id = {id}"),
    );
    let f = s.verify(None, CHECK).unwrap();
    let found = find(&f, "rules").unwrap();
    assert_eq!(found.severity, Severity::Warning);
    assert!(!found.fixable, "{found:?}");
    assert!(
        found.message.contains(&format!("nomd rule edit {id} ")),
        "{found:?}"
    );
    let text = RulePatch {
        text: Some("Test it twice".into()),
        ..Default::default()
    };
    assert!(s.update_rule(id, text).unwrap());
    assert!(s.update_rule(id, scope("crates/**")).unwrap());
    assert_eq!(s.verify(None, CHECK).unwrap(), []);
}

/// #322: a superseded item or a duplicate left open, as a database from
/// before v41 may hold it, is named; closing it settles it.
#[test]
fn a_replaced_item_still_open_is_reported() {
    use nomd_core::LinkKind;
    let mut s = store();
    let mut new = |kind, title: &str| s.create_item(NewItem::new(kind, title)).unwrap();
    let old = new(Kind::Decision, "Use X");
    let by = new(Kind::Decision, "Use Y");
    let dup = new(Kind::Task, "Fix it again");
    let orig = new(Kind::Task, "Fix it");
    for id in [old, dup] {
        s.set_status(id, Status::Discarded, None).unwrap();
    }
    s.link(by, LinkKind::Supersedes, old).unwrap();
    s.link(dup, LinkKind::Duplicates, orig).unwrap();
    assert_eq!(s.verify(None, CHECK).unwrap(), []);

    sql(&s, "DROP TRIGGER items_replaced_stays_closed");
    sql(
        &s,
        &format!("UPDATE items SET status = 'open', closed_at = NULL WHERE id IN ({old}, {dup})"),
    );
    let f = s.verify(None, CHECK).unwrap();
    let found = find(&f, "item states").unwrap();
    assert_eq!(found.severity, Severity::Warning);
    assert!(!found.fixable, "{found:?}");
    assert!(
        found.message.contains(&format!(
            "#{by} supersedes #{old}, #{dup} duplicates #{orig};"
        )),
        "{found:?}"
    );
    for id in [old, dup] {
        s.set_status(id, Status::Discarded, None).unwrap();
    }
    assert_eq!(s.verify(None, CHECK).unwrap(), []);
}

/// #331: links made both ways round before that was refused. The later
/// `related` goes with `--fix`; two items replacing each other are reported.
#[test]
fn links_made_both_ways_round_are_reported() {
    let mut s = store();
    for title in ["a", "b", "c", "d"] {
        let id = s.create_item(NewItem::new(Kind::Task, title)).unwrap();
        s.set_status(id, Status::Discarded, None).unwrap();
    }
    sql(
        &s,
        "INSERT INTO links(src_id, dst_id, kind, created_at) VALUES
           (1, 2, 'related', '2026-12-02T00:00:00Z'), (2, 1, 'related', '2026-12-01T00:00:00Z'),
           (3, 4, 'supersedes', '2026-12-01T00:00:00Z'), (4, 3, 'supersedes', '2026-12-01T00:00:00Z'),
           (1, 3, 'related', '2026-12-01T00:00:00Z'), (3, 1, 'duplicates', '2026-12-01T00:00:00Z');",
    );
    let of = |f: Vec<Finding>| -> Vec<Finding> {
        f.into_iter().filter(|x| x.check == "links").collect()
    };
    let f = of(s.verify(None, CHECK).unwrap());
    assert_eq!(f.len(), 2, "{f:?}");
    assert!(f[0].fixable && !f[0].fixed, "{f:?}");
    assert!(f[0].message.ends_with("each way: #2 and #1"), "{f:?}");
    assert!(!f[1].fixable, "{f:?}");
    assert!(
        f[1].message
            .contains("#3 supersedes #4 and #4 supersedes #3;"),
        "{f:?}"
    );

    assert!(of(s.verify(None, FIX).unwrap())[0].fixed);
    let left: String = s
        .connection()
        .query_row(
            "SELECT group_concat(src_id || '-' || dst_id) FROM links WHERE kind = 'related'
                AND 1 IN (src_id, dst_id) AND 2 IN (src_id, dst_id)",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(left, "2-1", "the older one stays");
    s.unlink(4, nomd_core::LinkKind::Supersedes, 3).unwrap();
    assert_eq!(of(s.verify(None, CHECK).unwrap()), []);
}

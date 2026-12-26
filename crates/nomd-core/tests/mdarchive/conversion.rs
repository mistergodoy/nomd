//! The conversion of the archived files: whose each one is, its order, its
//! end, and the text of a file that is not UTF-8.

use super::*;

/// #349: a file archived when the split gave more parts is read with the
/// parts as split now, and closes once they are read.
#[test]
fn the_part_count_follows_the_split_when_a_part_is_read() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    let text = format!("## Log\n\n```\n{}\n```\n", "x".repeat(5986));
    write(root, "log.md", &text);
    let (mut s, archive) = in_memory(root);
    let f = archive_all(&mut s, root, &archive)[0].clone();
    assert_eq!(f.parts, 1);
    // As an older version recorded it: the heading alone in part 1.
    s.connection()
        .execute(
            "UPDATE md_files SET parts = 2, parts_read = '2' WHERE id = ?1",
            [f.id],
        )
        .unwrap();
    classify_all(&mut s);
    let first = s.md_part(&archive, f.id, 1).unwrap();
    assert!(first.contains("part 1 of 1"), "{first}");
    assert!(first.contains("every part read"), "{first}");
    let now = s.md_file(f.id).unwrap();
    assert_eq!((now.parts, now.parts_read), (1, vec![1]));
    s.md_done(f.id, "the log, into a note", false).unwrap();
}

/// #709: a file converted in batches of parts by several subagents. A part
/// another conversation read says so, a subagent that read only its batch
/// does not close the file, and the agent that started them does, told that
/// the note covers all of it.
#[test]
fn a_file_read_in_batches_is_closed_by_the_agent_that_started_them() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    for name in ["log.md", "more.md", "old.md"] {
        let text: String = (0..3)
            .map(|k| format!("## {name} {k}\n\n```\n{}\n```\n\n", "x".repeat(5000)))
            .collect();
        write(root, name, &text);
    }
    let (mut s, archive) = in_memory(root);
    let rows = archive_all(&mut s, root, &archive);
    let id = |p: &str| rows.iter().find(|r| r.path == p).unwrap().id;
    let (log, old) = (id("log.md"), id("old.md"));
    assert_eq!((rows[0].parts, rows[1].parts), (3, 3));
    classify_all(&mut s);
    let session = s.start_session(Some("conversation")).unwrap();
    s.set_session(Some(session));

    s.set_agent(Some("one".to_owned()));
    for part in [1, 2, 2] {
        let text = s.md_part(&archive, log, part).unwrap();
        assert!(!text.contains("already read"), "its own reads: {text}");
    }
    // Before the others read theirs (#745): it reports, with no word of
    // forcing it.
    let err = s.md_done(log, "parts 1-2", false).unwrap_err().to_string();
    assert!(err.contains("part(s) 3 not read"), "{err}");
    assert!(err.contains("report") && !err.contains("force"), "{err}");
    s.set_agent(Some("two".to_owned()));
    let again = s.md_part(&archive, log, 2).unwrap();
    assert!(
        again.contains("part 2 was already read by subagent one of this session"),
        "{again}"
    );
    assert!(again.contains("leave it"), "{again}");
    let last = s.md_part(&archive, log, 3).unwrap();
    assert!(!last.contains("already read"), "{last}");
    assert!(last.contains("do not close the file"), "{last}");
    let err = s.md_done(log, "parts 2-3", false).unwrap_err().to_string();
    assert!(err.contains("part(s) 1 were read by other"), "{err}");
    assert!(err.contains("read those parts too"), "{err}");
    assert_eq!(s.md_file(log).unwrap().status, MdStatus::Pending);

    // The main conversation, which read none before.
    s.set_agent(None);
    let end = s.md_part(&archive, log, 3).unwrap();
    assert!(end.contains("the note covers the whole file"), "{end}");
    // It has no batch: never told to leave the part (#745).
    assert!(end.contains("part 3 was already read by"), "{end}");
    assert!(
        end.contains("record what is missing") && !end.contains("leave it"),
        "{end}"
    );
    s.md_done(log, "all of it", false).unwrap();
    s.set_agent(Some("two".to_owned()));
    let closed = s.md_part(&archive, log, 1).unwrap();
    assert!(!closed.contains("already read"), "converted: {closed}");

    // A successor that reads what another read closes it (#745).
    let more = id("more.md");
    s.set_agent(Some("one".to_owned()));
    s.md_part(&archive, more, 1).unwrap();
    s.set_agent(Some("two".to_owned()));
    for part in 1..=3 {
        s.md_part(&archive, more, part).unwrap();
    }
    s.md_done(more, "items", false).unwrap();

    // A subagent that read the whole file closes it; a part read before
    // the readers were recorded is no one's.
    for part in 1..=3 {
        s.md_part(&archive, old, part).unwrap();
    }
    s.connection()
        .execute("DELETE FROM md_reads WHERE md_id = ?1 AND part = 1", [old])
        .unwrap();
    s.md_done(old, "items", false).unwrap();
}

/// #422: two sessions opened after a scan are told to convert the same
/// file. The first to read a part holds it: the other is refused its parts
/// and its closing, and told by whom, until the first ends or the file is
/// taken over. The subagents of the holder read on, and a converted file
/// is held by none.
#[test]
fn a_file_one_session_converts_is_refused_to_another() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    write(root, "CLAUDE.md", "# Rules\n\n- Test first.\n");
    let db = root.join("state.db");
    let mut a = open(&db);
    let archive = a.md_archive_dir().unwrap();
    let id = archive_all(&mut a, root, &archive)[0].id;
    let mut b = open(&db);
    let one = a.start_session(Some("one")).unwrap();
    a.set_session(Some(one));
    let two = b.start_session(Some("two")).unwrap();
    b.set_session(Some(two));

    assert_eq!(a.md_file(id).unwrap().held_by, None);
    a.md_part(&archive, id, 1).unwrap();
    assert_eq!(b.md_file(id).unwrap().held_by, Some(one));
    let by = format!("being converted by session-{one}");
    let err = b.md_part(&archive, id, 1).unwrap_err().to_string();
    assert!(err.contains(&by) && err.contains("take_over"), "{err}");
    let err = b.md_done(id, "rule R1", false).unwrap_err().to_string();
    assert!(err.contains(&by) && err.contains("or force"), "{err}");
    let said = format!("session-{one} is converting it");
    let line = b.md_pending_line().unwrap().unwrap();
    assert!(line.contains(&said), "{line}");
    let inv = mdarchive::inventory_text(&b.md_files(None).unwrap());
    assert!(inv.contains(&said), "{inv}");
    // Its own subagents are the same session.
    a.set_agent(Some("batch".to_owned()));
    a.md_part(&archive, id, 1).unwrap();
    a.set_agent(None);
    // A part it read before is read again under another's write lock
    // (#745).
    b.connection().execute_batch("BEGIN IMMEDIATE").unwrap();
    a.md_part(&archive, id, 1).unwrap();
    b.connection().execute_batch("ROLLBACK").unwrap();

    // Ended, it holds nothing; the next reader does, though the first
    // comes back.
    a.end_session(None).unwrap();
    assert_eq!(b.md_file(id).unwrap().held_by, None);
    b.md_part(&archive, id, 1).unwrap();
    assert_eq!(a.start_session(Some("one")).unwrap(), one);
    let err = a.md_part(&archive, id, 1).unwrap_err().to_string();
    assert!(err.contains(&format!("session-{two}")), "{err}");

    // A reading refused takes nothing over (#781): a part it does not have,
    // or the order of the conversion.
    let err = a.md_take_over(&archive, id, 9).unwrap_err().to_string();
    assert!(err.contains("ask for 1 to 1"), "{err}");
    assert_eq!(a.md_file(id).unwrap().held_by, Some(two));
    write(root, "why.md", "# Why\n\nBecause.\n");
    let why = archive_all(&mut a, root, &archive)[0].id;
    let err = a.md_take_over(&archive, why, 1).unwrap_err().to_string();
    assert!(err.contains("CLAUDE.md"), "{err}");
    assert_eq!(a.md_file(why).unwrap().held_by, None);
    b.md_part(&archive, id, 1).unwrap();

    // Taken over, with the part read.
    let text = a.md_take_over(&archive, id, 1).unwrap();
    assert!(text.contains("Test first."), "{text}");
    assert_eq!(b.md_file(id).unwrap().held_by, Some(one));
    assert!(b.md_part(&archive, id, 1).is_err());
    a.md_done(id, "rule R1", false).unwrap();
    assert_eq!(b.md_file(id).unwrap().held_by, None);
    b.md_part(&archive, id, 1).unwrap();
    assert!(b.md_take_over(&archive, id, 1).is_err());
}

/// #354: a file with nothing to read (no bytes, blank lines alone, a byte
/// order mark alone) has no part and is archived already converted, never
/// a duplicate; one an older version left to convert reads as empty and
/// closes. Put back, it stays at the next scan.
#[test]
fn an_empty_file_is_archived_as_converted_and_reads_as_empty() {
    common::out_of_git_env!();
    for blank in ["", "\n", " \n\n\t\n", "\u{a0}\r\n"] {
        assert!(split_parts(blank, PART_CHARS).is_empty(), "{blank:?}");
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    let empty = ["NOTES.md", "TODO.md", "bom.md", "docs/blank.md"];
    write(root, "TODO.md", "");
    write(root, "NOTES.md", "");
    write(root, "docs/blank.md", " \n\n\t\n");
    std::fs::write(root.join("bom.md"), b"\xef\xbb\xbf").unwrap();
    write(root, "CLAUDE.md", "# Rules\n\n- Test first.\n");
    let (mut s, archive) = in_memory(root);
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    for p in empty {
        let f = file_at(&found, p);
        assert_eq!((&f.action, f.parts), (&Action::Empty, 0), "{p}");
    }
    let rows = archive_found(&mut s, root, &archive, &found);
    assert_eq!(rows.len(), 5);
    let row = |s: &Store, p: &str| {
        let rows = s.md_files(None).unwrap();
        rows.into_iter().find(|r| r.path == p).unwrap()
    };
    for p in empty {
        let r = row(&s, p);
        assert_eq!(r.status, MdStatus::Converted, "{p}");
        assert_eq!(r.note.as_deref(), Some(mdarchive::EMPTY_NOTE), "{p}");
        assert!(r.duplicate_of.is_none() && r.done_at.is_some(), "{p}");
        assert!(!root.join(p).exists(), "{p}");
    }
    let line = s.md_pending_line().unwrap().unwrap();
    assert!(line.starts_with("1 markdown file(s)"), "{line}");
    let todo = row(&s, "TODO.md");
    let read = s.md_part(&archive, todo.id, 1).unwrap();
    assert!(read.contains("TODO.md is empty"), "{read}");
    assert!(!read.contains("md_done"), "already converted: {read}");

    // As an older version left them: pending, with no part (the file of
    // no bytes) or with one of blank lines.
    let blank = row(&s, "docs/blank.md");
    for (id, parts) in [(todo.id, 0), (blank.id, 1)] {
        s.connection()
            .execute(
                "UPDATE md_files SET status = 'pending', note = NULL, done_at = NULL,
                        parts = ?1 WHERE id = ?2",
                [parts, id],
            )
            .unwrap();
    }
    let line = s.md_pending_line().unwrap().unwrap();
    assert!(
        line.contains(&format!("md #{} TODO.md (empty)", todo.id)),
        "{line}"
    );
    let skim = s.md_skim(&archive, blank.id).unwrap();
    assert!(
        skim.contains("is empty") && skim.contains("md_done"),
        "{skim}"
    );
    let err = s.md_done(blank.id, "empty", false).unwrap_err().to_string();
    assert!(err.contains("not read"), "{err}");
    for (id, part) in [(todo.id, 1), (blank.id, 2)] {
        let read = s.md_part(&archive, id, part).unwrap();
        assert!(
            read.contains("is empty") && read.contains("md_done"),
            "{read}"
        );
        s.md_done(id, mdarchive::EMPTY_NOTE, false).unwrap();
        assert_eq!(s.md_file(id).unwrap().parts, 0);
    }
    assert!(s.md_pending_line().unwrap().unwrap().starts_with("1 "));

    s.md_restore(root, &archive, todo.id, Some("wanted"))
        .unwrap();
    assert_eq!(std::fs::read(root.join("TODO.md")).unwrap(), b"");
    let again = mdarchive::scan(&s, root, &[]).unwrap();
    let f = file_at(&again, "TODO.md");
    assert!(
        matches!(&f.action, Action::Keep(why) if why.contains("put back")),
        "{:?}",
        f.action
    );
}

#[test]
fn the_conversion_goes_agent_files_first_then_by_category() {
    common::out_of_git_env!();
    // #136.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    write(root, "AGENTS.md", "# Agents\n\nUse the CLI.\n");
    write(root, "CLAUDE.md", "# Rules\n\n- Answer in Portuguese.\n");
    write(root, "app/CLAUDE.md", "# App rules\n\n- Keep it small.\n");
    write(root, "TODO.md", "# Backlog\n\n- [ ] Ship it.\n");
    write(
        root,
        "docs/history.md",
        "# History\n\n## Why SQLite\n\nOne file.\n\n```\n# not a heading\n```\n",
    );
    write(root, "notes.md", "# Style\n\n- Short commits.\n");
    write(root, "guide.md", "# Guide\n\nFor people.\n");

    let (mut s, archive) = in_memory(root);
    let rows = archive_all(&mut s, root, &archive);
    let id = |p: &str| rows.iter().find(|r| r.path == p).unwrap().id;
    let order = |s: &Store| -> Vec<String> {
        let inv = mdarchive::inventory_text(&s.md_files(None).unwrap());
        inv.lines()
            .filter_map(|l| l.split_once(". md #"))
            .map(|(_, rest)| rest.split_whitespace().nth(2).unwrap().to_owned())
            .collect()
    };

    // The agent files first, those at the root before a folder's; the
    // others wait for the skim.
    assert_eq!(order(&s)[..3], ["AGENTS.md", "CLAUDE.md", "app/CLAUDE.md"]);
    let line = s.md_pending_line().unwrap().unwrap();
    assert!(line.contains("4 not classified yet"), "{line}");
    assert!(line.contains("`md_read` without an id"), "{line}");

    // The skim: outline (not what is inside a code block) and opening,
    // nothing counted as read.
    let skim = s.md_skim(&archive, id("docs/history.md")).unwrap();
    assert!(skim.contains("## Why SQLite"), "{skim}");
    assert!(!skim.contains("    8  # not a heading"), "{skim}");
    assert!(skim.contains("not counted as read"), "{skim}");
    assert!(
        s.md_file(id("docs/history.md"))
            .unwrap()
            .parts_read
            .is_empty()
    );

    // Classified: rules, decisions, todo, other, whatever the names say.
    s.md_classify(id("TODO.md"), "todo", "the backlog").unwrap();
    s.md_classify(id("docs/history.md"), "Decisions", "why\n SQLite")
        .unwrap();
    s.md_classify(id("notes.md"), "rules", "the commit style")
        .unwrap();
    s.md_classify(id("guide.md"), "other", "a user guide")
        .unwrap();
    assert!(s.md_classify(id("guide.md"), "epic", "x").is_err());
    assert!(s.md_classify(id("guide.md"), "other", "  ").is_err());
    assert_eq!(
        order(&s),
        [
            "AGENTS.md",
            "CLAUDE.md",
            "app/CLAUDE.md",
            "notes.md",
            "docs/history.md",
            "TODO.md",
            "guide.md"
        ]
    );
    let inv = mdarchive::inventory_text(&s.md_files(None).unwrap());
    assert!(inv.contains("decisions   docs/history.md"), "{inv}");
    assert!(inv.contains("why SQLite"), "{inv}");
    assert!(
        !s.md_pending_line()
            .unwrap()
            .unwrap()
            .contains("not classified")
    );

    // The last part of a file says which comes next.
    let end = s.md_part(&archive, id("AGENTS.md"), 1).unwrap();
    assert!(end.contains("Next in the order: md #"), "{end}");
    assert!(end.contains(" CLAUDE.md."), "{end}");
    s.md_done(id("AGENTS.md"), "rule R1", false).unwrap();
    assert!(s.md_classify(id("AGENTS.md"), "rules", "x").is_err());
    let inv = mdarchive::inventory_text(&s.md_files(None).unwrap());
    assert!(inv.contains("done:\n") && inv.contains("rule R1"), "{inv}");
}

/// #705: the order is enforced. A part is refused while a file of an
/// earlier step is open or one is not classified; a skim never is, nor a
/// file of the same step, one already converted, or by what an empty file
/// or a duplicate would hold. A file put back frees its step.
#[test]
fn a_part_is_refused_out_of_the_order_of_the_conversion() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    write(root, "AGENTS.md", "# Agents\n\nUse the CLI.\n");
    write(root, "app/CLAUDE.md", "# App\n\n- Keep it small.\n");
    write(root, "why.md", "# Why\n\nOne file.\n");
    write(root, "how.md", "# How\n\nIn parts.\n");
    write(root, "how-copy.md", "# How\n\nIn parts.\n");
    write(root, "TODO.md", "# Backlog\n\n- [ ] Ship it.\n");
    write(root, "README.md", "# App\n\nFor people.\n");
    write(root, "blank.md", "");

    let (mut s, archive) = in_memory(root);
    let rows = archive_all(&mut s, root, &archive);
    let id = |p: &str| rows.iter().find(|r| r.path == p).unwrap().id;
    // The first copy of the two; the other is its duplicate.
    let how = id("how-copy.md");
    // An empty file left to convert by an older version holds no step.
    s.connection()
        .execute(
            "UPDATE md_files SET status = 'pending', note = NULL, done_at = NULL WHERE id = ?1",
            [id("blank.md")],
        )
        .unwrap();
    let refused = |s: &mut Store, id: i64| {
        let err = s.md_part(&archive, id, 1).unwrap_err().to_string();
        assert!(s.md_file(id).unwrap().parts_read.is_empty(), "{err}");
        err
    };
    let says = |s: &Store, step: &str| {
        let line = s.md_pending_line().unwrap().unwrap();
        let inv = mdarchive::inventory_text(&s.md_files(None).unwrap());
        for text in [line, inv] {
            assert!(text.contains(&format!("Step now: {step}")), "{text}");
            assert!(text.contains("the order is enforced"), "{text}");
        }
    };

    // The agent files first, both at once.
    says(&s, "AGENTS.md and CLAUDE.md, 2 file(s)");
    let err = refused(&mut s, id("why.md"));
    assert!(
        err.contains(&format!("md #{} AGENTS.md", id("AGENTS.md")))
            && err.contains(&format!("md #{} app/CLAUDE.md", id("app/CLAUDE.md")))
            && err.contains(&format!("Read md #{} next", id("AGENTS.md"))),
        "{err}"
    );
    s.md_part(&archive, id("app/CLAUDE.md"), 1).unwrap();
    s.md_part(&archive, id("AGENTS.md"), 1).unwrap();
    s.md_done(id("app/CLAUDE.md"), "rule R1", false).unwrap();
    let end = s.md_part(&archive, id("AGENTS.md"), 1).unwrap();
    assert!(end.contains("Next in the order: classify"), "{end}");
    s.md_done(id("AGENTS.md"), "rule R2", false).unwrap();

    // Then nothing until all are classified, but the skim, and what is
    // converted already.
    s.md_classify(id("why.md"), "decisions", "why").unwrap();
    s.md_classify(how, "decisions", "how").unwrap();
    s.md_classify(id("TODO.md"), "todo", "the backlog").unwrap();
    says(&s, "classification, 1 file(s)");
    for p in ["why.md", "README.md"] {
        let err = refused(&mut s, id(p));
        assert!(
            err.contains(&format!("md #{} README.md", id("README.md")))
                && err.contains("md_classify")
                && !err.contains("blank.md"),
            "{err}"
        );
    }
    s.md_skim(&archive, id("README.md")).unwrap();
    s.md_part(&archive, id("AGENTS.md"), 1).unwrap();
    s.md_classify(id("README.md"), "other", "for people")
        .unwrap();

    // The files of a step at once, a later step's not before.
    says(&s, "decisions, 2 file(s)");
    let end = s.md_part(&archive, id("why.md"), 1).unwrap();
    assert!(end.contains("Step now: decisions, 2 file(s)"), "{end}");
    s.md_part(&archive, how, 1).unwrap();
    s.md_done(how, "a note", false).unwrap();
    for p in ["TODO.md", "README.md"] {
        let err = refused(&mut s, id(p));
        assert!(
            err.contains(&format!("still has open: md #{} why.md.", id("why.md"))),
            "{err}"
        );
        s.md_skim(&archive, id(p)).unwrap();
    }

    // Put back, a file frees its step.
    s.md_restore(root, &archive, id("why.md"), None).unwrap();
    says(&s, "todo, 1 file(s)");
    refused(&mut s, id("README.md"));
    s.md_part(&archive, id("TODO.md"), 1).unwrap();
    s.md_done(id("TODO.md"), "a task", false).unwrap();
    s.md_part(&archive, id("README.md"), 1).unwrap();
}

/// #275: a byte order mark at the start of a file hides its first heading
/// neither from the skim nor from what the parts fall under; the archived
/// copy keeps it, and so does the file put back.
#[test]
fn a_byte_order_mark_hides_no_heading_and_the_archive_keeps_it() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    let text = format!("\u{feff}{}", document());
    write(root, "notes.md", &text);

    let (mut s, archive) = in_memory(root);
    let rows = archive_all(&mut s, root, &archive);
    let f = &rows[0];
    assert_eq!(f.parts, split_parts(&document(), PART_CHARS).len() as i64);
    assert!(f.parts > 1, "{}", f.parts);

    let skim = s.md_skim(&archive, f.id).unwrap();
    assert!(skim.contains("    1  # Project notes"), "{skim}");
    classify_all(&mut s);
    let first = s.md_part(&archive, f.id, 1).unwrap();
    assert!(!first.contains('\u{feff}'), "{first}");
    let second = s.md_part(&archive, f.id, 2).unwrap();
    assert!(
        second.contains("; under: # Project notes > ## "),
        "{second}"
    );

    s.md_restore(root, &archive, f.id, None).unwrap();
    assert_eq!(
        std::fs::read_to_string(root.join("notes.md")).unwrap(),
        text
    );
}

/// `text` in UTF-16 with its byte order mark, little or big endian.
fn utf16(text: &str, little: bool) -> Vec<u8> {
    std::iter::once(0xFEFF)
        .chain(text.encode_utf16())
        .flat_map(|u| {
            if little {
                u.to_le_bytes()
            } else {
                u.to_be_bytes()
            }
        })
        .collect()
}

/// #351: UTF-8 and UTF-16 with a byte order mark read whole; bytes that
/// are not UTF-8 (CP1252) and NUL characters (UTF-16 with no byte order
/// mark) are said, with where.
#[test]
fn decode_reads_utf16_and_says_what_is_not_text() {
    let whole = |raw: &[u8]| {
        let t = decode(raw);
        assert_eq!(t.lost, None, "{raw:?}");
        t.text
    };
    let text = "# Decisões\r\n\r\n- ação\r\n";
    assert_eq!(whole(text.as_bytes()), text);
    assert_eq!(whole(format!("\u{feff}{text}").as_bytes()), text);
    assert_eq!(whole(&utf16(text, true)), text);
    assert_eq!(whole(&utf16(text, false)), text);
    assert_eq!(whole(&utf16("𝄞 clef\n", true)), "𝄞 clef\n");
    assert_eq!(whole(b""), "");

    // CP1252: "ação" on line 3.
    let cp = b"# Notes\n\n- a\xe7\xe3o\n";
    let t = decode(cp);
    assert_eq!(t.text, "# Notes\n\n- a\u{fffd}\u{fffd}o\n");
    assert_eq!(
        t.lost.as_deref(),
        Some("not UTF-8: byte 0xE7 on line 3, and 1 more (CP1252 or Latin-1?)")
    );

    // UTF-16LE with no byte order mark passes for UTF-8 with NULs.
    let no_bom: Vec<u8> = "# A\nb\n"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let t = decode(&no_bom);
    assert!(
        t.lost
            .as_deref()
            .is_some_and(|w| w.starts_with("NUL characters, the first on line 1")),
        "{:?}",
        t.lost
    );

    // An unpaired surrogate on line 2, and an odd last byte.
    let mut bad = utf16("a\nb", true);
    bad.extend_from_slice(&0xD800u16.to_le_bytes());
    bad.push(b'c');
    let t = decode(&bad);
    assert_eq!(t.text, "a\nb\u{fffd}\u{fffd}");
    assert_eq!(
        t.lost.as_deref(),
        Some("not UTF-16LE: a unit that is not text on line 2, and 1 more")
    );
}

/// #351: a file in UTF-16 (the `>` of Windows PowerShell 5.1) is archived
/// as it is and read as text, its lines and parts counted on the text; a
/// file in CP1252 stays in the worktree with the reason, and once saved
/// as UTF-8 a scan archives it.
#[test]
fn a_utf16_file_reads_as_text_and_one_not_utf8_stays_with_the_reason() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    let doc = document().replace('\n', "\r\n");
    let raw = utf16(&format!("# Decisões\r\n\r\n{doc}"), true);
    std::fs::write(root.join("notas.md"), &raw).unwrap();
    std::fs::write(root.join("cp.md"), b"# Notes\n\n- a\xe7\xe3o\n").unwrap();

    let (mut s, archive) = in_memory(root);
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    let cp = file_at(&found, "cp.md");
    assert_eq!(
        cp.action,
        Action::Keep(
            "not UTF-8: byte 0xE7 on line 3, and 1 more (CP1252 or Latin-1?); \
             save it as UTF-8 and scan again"
                .into()
        )
    );
    let notas = file_at(&found, "notas.md");
    assert_eq!(notas.action, Action::Archive);
    assert_eq!(notas.lines, doc.lines().count() + 2);
    assert_eq!(notas.bytes, raw.len() as u64);

    let rows = archive_found(&mut s, root, &archive, &found);
    assert_eq!(rows.len(), 1);
    assert!(root.join("cp.md").is_file(), "kept where it is");
    let f = &rows[0];
    assert!(f.parts > 1, "{}", f.parts);
    classify_all(&mut s);
    let first = s.md_part(&archive, f.id, 1).unwrap();
    assert!(
        first.contains("lines 1-") && first.contains("\n\n# Decisões\r\n"),
        "{first}"
    );
    assert!(
        !first.contains('\0') && !first.contains('\u{fffd}') && !first.contains("warning"),
        "{first}"
    );
    let skim = s.md_skim(&archive, f.id).unwrap();
    assert!(
        skim.contains("    1  # Decisões") && skim.contains("    3  # Project notes"),
        "{skim}"
    );
    for k in 2..=f.parts {
        s.md_part(&archive, f.id, k).unwrap();
    }
    s.md_done(f.id, "decisions, into items", false).unwrap();

    // Put back, it is the same bytes.
    s.md_restore(root, &archive, f.id, None).unwrap();
    assert_eq!(std::fs::read(root.join("notas.md")).unwrap(), raw);

    // Saved as UTF-8, the CP1252 file goes.
    std::fs::write(root.join("cp.md"), "# Notes\n\n- ação\n").unwrap();
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    let cp = file_at(&found, "cp.md");
    assert_eq!(cp.action, Action::Archive);
}

/// #351: a file that does not read whole but was archived anyway (by a
/// version before the scan kept such files) is read with a warning that
/// says why and how to read it whole, in each part and in the skim.
#[test]
fn a_file_archived_before_that_is_not_utf8_reads_with_a_warning() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    let raw = b"# Notes\n\n- a\xe7\xe3o\n";
    std::fs::write(root.join("cp.md"), raw).unwrap();

    let (mut s, archive) = in_memory(root);
    // As an older scan found it: to archive.
    let mut found = mdarchive::scan(&s, root, &[]).unwrap();
    assert!(matches!(found[0].action, Action::Keep(_)));
    found[0].action = Action::Archive;
    let rows = archive_found(&mut s, root, &archive, &found);
    let id = rows[0].id;

    let warning = format!(
        "(warning: md #{id}: not UTF-8: byte 0xE7 on line 3, and 1 more (CP1252 or \
         Latin-1?). What is not text in it reads as U+FFFD or NUL here; the archived copy \
         keeps the bytes. Before converting it, tell the user: put back (`nomd md restore \
         {id}`), saved as UTF-8 and scanned again, it reads whole.)"
    );
    classify_all(&mut s);
    let part = s.md_part(&archive, id, 1).unwrap();
    assert!(
        part.contains(&format!("{warning}\n\n# Notes\n\n- a\u{fffd}\u{fffd}o\n")),
        "{part}"
    );
    let skim = s.md_skim(&archive, id).unwrap();
    assert!(
        skim.contains(&format!("\n\n{warning}\n\noutline:")),
        "{skim}"
    );
}

//! Files of one content (#274, #474): the first copy is the one converted, and
//! what happens to the others when one is put back.

use super::*;

/// #274: a file put back stays at the next scan even when an older row
/// has its content (the copy it was a duplicate of, or the same content
/// archived before from another path). Only the path put back stays: a
/// new copy elsewhere is still a duplicate.
#[test]
fn a_duplicate_put_back_stays_and_a_new_copy_elsewhere_does_not() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    let text = "# Rules\n\n- Run the tests before a commit.\n";
    write(root, "AGENTS.md", text);
    write(root, "CLAUDE.md", text);

    let (mut s, archive) = in_memory(root);
    let rows = archive_all(&mut s, root, &archive);
    let row = |p: &str| rows.iter().find(|r| r.path == p).unwrap().clone();
    let (agents, claude) = (row("AGENTS.md"), row("CLAUDE.md"));
    assert_eq!(agents.status, MdStatus::Pending);
    assert_eq!(claude.duplicate_of, Some(agents.id));

    // The duplicate goes back; the first copy stays archived.
    s.md_restore(root, &archive, claude.id, None).unwrap();
    write(root, "app/CLAUDE.md", text);
    let again = mdarchive::scan(&s, root, &[]).unwrap();
    assert_eq!(
        file_at(&again, "CLAUDE.md").action,
        Action::Keep(format!("put back before (md #{})", claude.id))
    );
    assert_eq!(
        file_at(&again, "app/CLAUDE.md").action,
        Action::Duplicate(format!("md #{}", agents.id))
    );
    let rows = archive_found(&mut s, root, &archive, &again);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].path, "app/CLAUDE.md");
    assert!(root.join("CLAUDE.md").is_file(), "what came back stays");
    let third = mdarchive::scan(&s, root, &[]).unwrap();
    assert_eq!(third.len(), 1);
    assert!(matches!(&third[0].action, Action::Keep(why) if why.contains("put back")));

    // The first copy put back too: each stays at its own path.
    s.md_restore(root, &archive, agents.id, None).unwrap();
    let last = mdarchive::scan(&s, root, &[]).unwrap();
    assert_eq!(last.len(), 2);
    assert!(
        last.iter()
            .all(|f| matches!(&f.action, Action::Keep(why) if why.contains("put back"))),
        "{last:?}"
    );
}

/// Files of one content archived from `root`, in the order given, by one
/// scan: their rows, the first copy (pending) first, then its duplicates.
fn copies(s: &mut Store, root: &Path, archive: &Path, paths: &[&str]) -> Vec<MdFile> {
    git(root, &["init", "-q"]);
    for p in paths {
        write(root, p, "# Rules\n\n- Run the tests before a commit.\n");
    }
    let mut rows = archive_all(s, root, archive);
    rows.sort_by_key(|r| (r.status != MdStatus::Pending, r.id));
    assert_eq!(rows.len(), paths.len());
    assert_eq!(rows[0].status, MdStatus::Pending);
    for dup in &rows[1..] {
        assert_eq!(
            (dup.status, dup.duplicate_of),
            (MdStatus::Converted, Some(rows[0].id))
        );
    }
    rows
}

/// Status, duplicate_of and note of row `id`.
fn state(s: &Store, id: i64) -> (MdStatus, Option<i64>, Option<String>) {
    let r = s.md_file(id).unwrap();
    (r.status, r.duplicate_of, r.note)
}

/// #474: a duplicate is archived as converted only because its first copy
/// is read. The first copy put back before its conversion hands it to the
/// duplicate, which becomes the copy to convert (the answer says so), and
/// a later copy of the content is its duplicate. In the transaction of the
/// put back: one that fails changes neither row.
#[test]
fn the_first_copy_put_back_before_its_conversion_hands_it_to_its_duplicate() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (mut s, archive) = in_memory(root);
    let rows = copies(&mut s, root, &archive, &["AGENTS.md", "CLAUDE.md"]);
    let (agents, claude) = (rows[0].clone(), rows[1].clone());
    assert_eq!(
        (agents.path.as_str(), claude.path.as_str()),
        ("AGENTS.md", "CLAUDE.md")
    );
    let as_archived = |s: &Store| {
        assert_eq!(state(s, agents.id), (MdStatus::Pending, None, None));
        assert_eq!(
            state(s, claude.id),
            (
                MdStatus::Converted,
                Some(agents.id),
                Some(format!("same content as md #{}", agents.id))
            )
        );
        assert!(root.join("AGENTS.md").symlink_metadata().is_err());
    };

    // The hand-over refused by the database: nothing put back.
    s.connection()
        .execute_batch(
            "CREATE TEMP TRIGGER no_hand_over BEFORE UPDATE OF duplicate_of ON md_files
             BEGIN SELECT RAISE(ABORT, 'no hand-over'); END;",
        )
        .unwrap();
    let err = restore_refused(&mut s, root, &archive, agents.id);
    assert!(err.contains("no hand-over"), "{err}");
    as_archived(&s);
    s.connection()
        .execute_batch("DROP TRIGGER no_hand_over")
        .unwrap();
    // The file that cannot go back: nothing handed over.
    let copy = archive.join(&agents.archive_path);
    std::fs::rename(&copy, root.join("elsewhere")).unwrap();
    let err = restore_refused(&mut s, root, &archive, agents.id);
    assert!(err.contains("cannot put AGENTS.md back"), "{err}");
    as_archived(&s);
    std::fs::rename(root.join("elsewhere"), &copy).unwrap();

    let said = s
        .md_restore(root, &archive, agents.id, Some("for another tool"))
        .unwrap();
    assert_eq!(
        said,
        format!(
            "AGENTS.md; md #{} CLAUDE.md, archived as its duplicate, is now the copy to convert",
            claude.id
        )
    );
    assert!(root.join("AGENTS.md").is_file());
    assert!(
        root.join("CLAUDE.md").symlink_metadata().is_err(),
        "the duplicate stays archived"
    );
    assert_eq!(
        state(&s, agents.id),
        (MdStatus::Restored, None, Some("for another tool".into()))
    );
    assert_eq!(state(&s, claude.id), (MdStatus::Pending, None, None));
    assert!(s.md_file(claude.id).unwrap().done_at.is_none());
    let line = s.md_pending_line().unwrap().unwrap();
    assert!(
        line.contains(&format!("md #{} CLAUDE.md", claude.id)),
        "{line}"
    );

    // A later copy elsewhere is a duplicate of the copy to convert.
    write(
        root,
        "app/CLAUDE.md",
        "# Rules\n\n- Run the tests before a commit.\n",
    );
    let again = mdarchive::scan(&s, root, &[]).unwrap();
    assert_eq!(
        file_at(&again, "AGENTS.md").action,
        Action::Keep(format!("put back before (md #{})", agents.id))
    );
    assert_eq!(
        file_at(&again, "app/CLAUDE.md").action,
        Action::Duplicate(format!("md #{}", claude.id))
    );
    // And recorded so.
    let later = archive_found(&mut s, root, &archive, &again);
    assert_eq!(later.len(), 1);
    assert_eq!(later[0].path, "app/CLAUDE.md");
    assert_eq!(
        state(&s, later[0].id),
        (
            MdStatus::Converted,
            Some(claude.id),
            Some(format!("same content as md #{}", claude.id))
        )
    );
    assert!(root.join("app/CLAUDE.md").symlink_metadata().is_err());

    // Read and closed as any first copy.
    s.md_part(&archive, claude.id, 1).unwrap();
    s.md_done(claude.id, "rule R1", false).unwrap();
    assert!(s.md_pending_line().unwrap().is_none());
}

/// #474, review: the scan names the first copy, but the row is written
/// later, and a put back in between may have moved the conversion. The
/// copy points at the row still archived on its own as it is written,
/// not at the one the scan named: put back unread in turn, that row hands
/// the conversion on to it.
#[test]
fn a_copy_archived_after_a_put_back_follows_the_copy_to_convert_then() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (mut s, archive) = in_memory(root);
    let rows = copies(&mut s, root, &archive, &["AGENTS.md", "CLAUDE.md"]);
    let (agents, claude) = (rows[0].clone(), rows[1].clone());

    write(
        root,
        "app/CLAUDE.md",
        "# Rules\n\n- Run the tests before a commit.\n",
    );
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    let new = file_at(&found, "app/CLAUDE.md");
    assert_eq!(new.action, Action::Duplicate(format!("md #{}", agents.id)));
    // Another process puts the first copy back, unread, meanwhile.
    s.md_restore(root, &archive, agents.id, None).unwrap();
    assert_eq!(state(&s, claude.id), (MdStatus::Pending, None, None));

    let written = archive_found(&mut s, root, &archive, &found);
    assert_eq!(written.len(), 1);
    let app = &written[0];
    assert_eq!(app.path, "app/CLAUDE.md");
    assert_eq!(
        state(&s, app.id),
        (
            MdStatus::Converted,
            Some(claude.id),
            Some(format!("same content as md #{}", claude.id))
        )
    );

    // The copy to convert put back unread too: the new copy takes it.
    let said = s.md_restore(root, &archive, claude.id, None).unwrap();
    assert_eq!(
        said,
        format!(
            "CLAUDE.md; md #{} app/CLAUDE.md, archived as its duplicate, is now the copy to convert",
            app.id
        )
    );
    assert_eq!(state(&s, app.id), (MdStatus::Pending, None, None));
    let line = s.md_pending_line().unwrap().unwrap();
    assert!(
        line.contains(&format!("md #{} app/CLAUDE.md", app.id)),
        "{line}"
    );
}

/// #639: a copy of a content whose rows were all put back is archived to
/// convert, not as a duplicate of a row put back, which may never have
/// been converted (the row does not say). The same when the only row
/// still archived is put back between the scan and the archive. A
/// content converted and still archived keeps its copies as duplicates.
#[test]
fn a_copy_of_a_content_put_back_is_archived_to_convert() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    let text = "# Rules\n\n- Run the tests before a commit.\n";
    write(root, "AGENTS.md", text);
    let (mut s, archive) = in_memory(root);
    let agents = archive_all(&mut s, root, &archive)[0].clone();
    assert_eq!(
        s.md_restore(root, &archive, agents.id, Some("for another tool"))
            .unwrap(),
        "AGENTS.md"
    );

    // A copy for Claude Code, made from the file put back.
    write(root, "CLAUDE.md", text);
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    assert_eq!(file_at(&found, "CLAUDE.md").action, Action::Archive);
    let claude = archive_found(&mut s, root, &archive, &found)[0].clone();
    assert_eq!(claude.path, "CLAUDE.md");
    assert_eq!(state(&s, claude.id), (MdStatus::Pending, None, None));
    let line = s.md_pending_line().unwrap().unwrap();
    assert!(
        line.contains(&format!("md #{} CLAUDE.md", claude.id)),
        "{line}"
    );

    // Named by the scan, put back before the archive: none left.
    write(root, "GEMINI.md", text);
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    assert_eq!(
        file_at(&found, "GEMINI.md").action,
        Action::Duplicate(format!("md #{}", claude.id))
    );
    s.md_restore(root, &archive, claude.id, None).unwrap();
    let gemini = archive_found(&mut s, root, &archive, &found)[0].clone();
    assert_eq!(gemini.path, "GEMINI.md");
    assert_eq!(state(&s, gemini.id), (MdStatus::Pending, None, None));

    // Converted and still archived: a copy is its duplicate.
    classify_all(&mut s);
    s.md_part(&archive, gemini.id, 1).unwrap();
    s.md_done(gemini.id, "rule R1", false).unwrap();
    write(root, "docs/AGENTS.md", text);
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    assert_eq!(
        file_at(&found, "docs/AGENTS.md").action,
        Action::Duplicate(format!("md #{}", gemini.id))
    );
    let docs = archive_found(&mut s, root, &archive, &found)[0].clone();
    assert_eq!(
        state(&s, docs.id),
        (
            MdStatus::Converted,
            Some(gemini.id),
            Some(format!("same content as md #{}", gemini.id))
        )
    );
    assert!(s.md_pending_line().unwrap().is_none());
}

/// #474, review: a file the scan found new, whose content another scan
/// (of another worktree) archives before its row is written, is that
/// one's duplicate: the content is read once.
#[test]
fn a_content_archived_by_another_scan_meanwhile_is_read_once() {
    common::out_of_git_env!();
    let one = tempfile::tempdir().unwrap();
    let two = tempfile::tempdir().unwrap();
    let (mut s, archive) = in_memory(one.path());
    git(two.path(), &["init", "-q"]);
    write(
        two.path(),
        "AGENTS.md",
        "# Rules\n\n- Run the tests before a commit.\n",
    );
    let found = mdarchive::scan(&s, two.path(), &[]).unwrap();
    assert_eq!(found[0].action, Action::Archive);

    let first = copies(&mut s, one.path(), &archive, &["AGENTS.md"])[0].clone();
    let rows = archive_found(&mut s, two.path(), &archive, &found);
    assert_eq!(
        state(&s, rows[0].id),
        (
            MdStatus::Converted,
            Some(first.id),
            Some(format!("same content as md #{}", first.id))
        )
    );
    assert!(two.path().join("AGENTS.md").symlink_metadata().is_err());
    let pending: Vec<i64> = s
        .md_files(Some(MdStatus::Pending))
        .unwrap()
        .iter()
        .map(|r| r.id)
        .collect();
    assert_eq!(pending, [first.id]);
}

/// #474, three copies: the first duplicate takes the place of the first
/// copy put back, with its classification (the same text), and the other
/// points at it; put back in turn before its conversion, it hands the
/// conversion on to the last.
#[test]
fn with_three_copies_the_first_duplicate_takes_the_place_and_the_other_follows() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (mut s, archive) = in_memory(root);
    let rows = copies(
        &mut s,
        root,
        &archive,
        &["app/notes.md", "docs/notes.md", "notes.md"],
    );
    let (first, second, third) = (&rows[0], &rows[1], &rows[2]);
    s.md_classify(first.id, "decisions", "Why the tests run before a commit.")
        .unwrap();

    let said = s.md_restore(root, &archive, first.id, None).unwrap();
    assert_eq!(
        said,
        format!(
            "{}; md #{} {}, archived as its duplicate, is now the copy to convert",
            first.path, second.id, second.path
        )
    );
    assert_eq!(state(&s, second.id), (MdStatus::Pending, None, None));
    let heir = s.md_file(second.id).unwrap();
    assert_eq!(
        (heir.category, heir.summary.as_deref()),
        (
            Some(MdCategory::Decisions),
            Some("Why the tests run before a commit.")
        )
    );
    assert_eq!(
        state(&s, third.id),
        (
            MdStatus::Converted,
            Some(second.id),
            Some(format!("same content as md #{}", second.id))
        )
    );
    let pending: Vec<i64> = s
        .md_files(Some(MdStatus::Pending))
        .unwrap()
        .iter()
        .map(|r| r.id)
        .collect();
    assert_eq!(pending, [second.id]);

    let said = s.md_restore(root, &archive, second.id, None).unwrap();
    assert_eq!(
        said,
        format!(
            "{}; md #{} {}, archived as its duplicate, is now the copy to convert",
            second.path, third.id, third.path
        )
    );
    assert_eq!(state(&s, third.id), (MdStatus::Pending, None, None));
    assert_eq!(state(&s, first.id).0, MdStatus::Restored);
    assert_eq!(state(&s, second.id).0, MdStatus::Restored);
    for r in [first, second] {
        assert!(root.join(&r.path).is_file(), "{}", r.path);
    }
    assert!(root.join(&third.path).symlink_metadata().is_err());

    // The last copy put back too: no one left to hand it to.
    assert_eq!(
        s.md_restore(root, &archive, third.id, None).unwrap(),
        third.path
    );
    assert!(s.md_pending_line().unwrap().is_none());
}

/// #474: a duplicate put back changes nothing in the others, and one put
/// back before is not handed the conversion: the first duplicate still
/// archived is.
#[test]
fn a_duplicate_put_back_hands_nothing_over_nor_is_handed_it() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (mut s, archive) = in_memory(root);
    let rows = copies(
        &mut s,
        root,
        &archive,
        &["AGENTS.md", "CLAUDE.md", "GEMINI.md"],
    );
    let (first, second, third) = (&rows[0], &rows[1], &rows[2]);
    let dup_of = |of: i64| {
        (
            MdStatus::Converted,
            Some(of),
            Some(format!("same content as md #{of}")),
        )
    };

    assert_eq!(
        s.md_restore(root, &archive, second.id, None).unwrap(),
        second.path
    );
    assert_eq!(state(&s, first.id), (MdStatus::Pending, None, None));
    assert_eq!(state(&s, third.id), dup_of(first.id));
    let (status, of, _) = state(&s, second.id);
    assert_eq!((status, of), (MdStatus::Restored, Some(first.id)));

    let said = s.md_restore(root, &archive, first.id, None).unwrap();
    assert_eq!(
        said,
        format!(
            "{}; md #{} {}, archived as its duplicate, is now the copy to convert",
            first.path, third.id, third.path
        )
    );
    assert_eq!(state(&s, third.id), (MdStatus::Pending, None, None));
    let (status, of, _) = state(&s, second.id);
    assert_eq!((status, of), (MdStatus::Restored, Some(first.id)));
}

/// #474: the first copy put back once converted hands nothing over: its
/// content is in the database, and its duplicates stay converted.
#[test]
fn the_first_copy_put_back_once_converted_hands_nothing_over() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (mut s, archive) = in_memory(root);
    let rows = copies(
        &mut s,
        root,
        &archive,
        &["AGENTS.md", "CLAUDE.md", "GEMINI.md"],
    );
    let first = &rows[0];
    s.md_part(&archive, first.id, 1).unwrap();
    s.md_done(first.id, "rule R1", false).unwrap();

    assert_eq!(
        s.md_restore(root, &archive, first.id, Some("for another tool"))
            .unwrap(),
        first.path
    );
    assert_eq!(
        state(&s, first.id),
        (
            MdStatus::Restored,
            None,
            Some("rule R1; put back: for another tool".into())
        )
    );
    for dup in &rows[1..] {
        assert_eq!(
            state(&s, dup.id),
            (
                MdStatus::Converted,
                Some(first.id),
                Some(format!("same content as md #{}", first.id))
            )
        );
        assert!(root.join(&dup.path).symlink_metadata().is_err());
    }
    assert!(s.md_pending_line().unwrap().is_none());
}

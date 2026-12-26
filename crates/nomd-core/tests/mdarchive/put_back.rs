//! A file put back: what is recorded of it, and the worktree it goes into, the
//! one it was archived from or the one asking (#421).

use super::*;

/// The same, but the `CLAUDE.md` of [`repo_with_rules`].
fn archive_but_rules(s: &mut Store, root: &Path, archive: &Path) -> Vec<MdFile> {
    let found = mdarchive::scan(s, root, &["CLAUDE.md".to_owned()]).unwrap();
    archive_found(s, root, archive, &found)
}

#[test]
fn a_restore_is_refused_where_a_symbolic_link_is_even_one_pointing_nowhere() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    write(
        root,
        "CLAUDE.md",
        "# Rules\n\n- Run the tests before a commit.\n",
    );
    let (mut s, archive) = in_memory(root);
    let rows = archive_all(&mut s, root, &archive);
    if !symlink(Path::new("elsewhere.md"), &root.join("CLAUDE.md"), false) {
        return;
    }
    let err = restore_refused(&mut s, root, &archive, rows[0].id);
    assert!(err.contains("exists again"), "{err}");
    assert!(
        root.join("elsewhere.md").symlink_metadata().is_err(),
        "not written where the link points"
    );
}

/// #415: a restore that cannot be recorded leaves nothing in the
/// worktree, and one whose copy cannot be put back changes no row.
#[test]
fn a_restore_changes_the_row_and_the_worktree_together() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    write(root, "notes.md", "# Notes\n");
    let (mut s, archive) = in_memory(root);
    let id = archive_all(&mut s, root, &archive)[0].id;

    s.connection()
        .execute_batch(
            "CREATE TEMP TRIGGER no_restore BEFORE UPDATE ON md_files
             BEGIN SELECT RAISE(ABORT, 'database is locked'); END;",
        )
        .unwrap();
    let err = s
        .md_restore(root, &archive, id, Some("for people"))
        .unwrap_err()
        .to_string();
    assert!(err.contains("database is locked"), "{err}");
    assert!(root.join("notes.md").symlink_metadata().is_err());
    assert_eq!(s.md_file(id).unwrap().status, MdStatus::Pending);
    s.connection()
        .execute_batch("DROP TRIGGER no_restore")
        .unwrap();

    let copy = archive.join(s.md_file(id).unwrap().archive_path);
    std::fs::rename(&copy, root.join("elsewhere")).unwrap();
    let err = restore_refused(&mut s, root, &archive, id);
    assert!(
        err.contains("cannot put notes.md back") && err.contains("still archived"),
        "{err}"
    );
    assert!(root.join("notes.md").symlink_metadata().is_err());
    assert_eq!(s.md_file(id).unwrap().status, MdStatus::Pending);

    std::fs::rename(root.join("elsewhere"), &copy).unwrap();
    s.md_restore(root, &archive, id, Some("for people"))
        .unwrap();
    assert_eq!(s.md_file(id).unwrap().status, MdStatus::Restored);
    assert!(root.join("notes.md").is_file());
}

/// #724: an archived copy changed since is not put back as if it were the
/// original: no file, no folder made for it, the row as it was. With the
/// file as archived at its path already, the copy is not needed.
#[test]
fn a_changed_archived_copy_is_not_put_back() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    write(root, "docs/notes.md", "# Notes\n");
    let (mut s, archive) = in_memory(root);
    let id = archive_all(&mut s, root, &archive)[0].id;
    let copy = archive.join(s.md_file(id).unwrap().archive_path);
    let docs = root.join("docs");
    if docs.exists() {
        std::fs::remove_dir(&docs).unwrap();
    }

    std::fs::write(&copy, "# Changed\n").unwrap();
    let err = restore_refused(&mut s, root, &archive, id);
    assert!(
        err.contains("changed since it was archived (checksum)") && err.contains("still archived"),
        "{err}"
    );
    assert!(!docs.exists());
    assert_eq!(s.md_file(id).unwrap().status, MdStatus::Pending);
    assert_eq!(std::fs::read_to_string(&copy).unwrap(), "# Changed\n");

    write(root, "docs/notes.md", "# Notes\n");
    let said = s.md_restore(root, &archive, id, None).unwrap();
    assert_eq!(said, "docs/notes.md (it was there already, as archived)");
    assert_eq!(s.md_file(id).unwrap().status, MdStatus::Restored);
}

/// #348: a converted file put back keeps what it became, when and by which
/// session; the reason it goes back comes after. A file never converted
/// gets the reason alone, and the date and session of the put back.
#[test]
fn a_converted_file_put_back_keeps_what_it_became() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    write(root, "README.md", "# The project\n");
    write(root, "TODO.md", "- [ ] Ship it\n");
    write(root, "docs/TODO.md", "- [ ] Ship it\n");
    write(root, "notes.md", "# Notes\n");
    let (mut s, archive) = in_memory(root);
    let converting = s.start_session(Some("converting")).unwrap();
    let rows = archive_all(&mut s, root, &archive);
    let id = |p: &str| rows.iter().find(|r| r.path == p).unwrap().id;
    let (readme, notes) = (id("README.md"), id("notes.md"));
    // One of the two TODO.md is the other's duplicate.
    let copy = rows.iter().find(|r| r.duplicate_of.is_some()).unwrap();
    let (copy, todo) = (copy.id, copy.duplicate_of.unwrap());
    classify_all(&mut s);
    s.md_part(&archive, readme, 1).unwrap();
    s.md_done(readme, "brief and notes #40-#42", false).unwrap();
    s.md_part(&archive, todo, 1).unwrap();
    s.md_done(todo, "task #7", false).unwrap();
    let session = |s: &Store, id: i64| -> Option<i64> {
        s.connection()
            .query_row("SELECT session_id FROM md_files WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .unwrap()
    };
    let before = |id: i64| s.md_file(id).unwrap().done_at;
    let (readme_at, todo_at, copy_at) = (before(readme), before(todo), before(copy));

    let restoring = s.start_session(Some("restoring")).unwrap();
    assert_ne!(converting, restoring);
    for (id, note) in [
        (readme, None),
        (todo, Some("  the user wants it back ")),
        (copy, None),
        (notes, Some("for people")),
    ] {
        s.md_restore(root, &archive, id, note).unwrap();
    }
    let row = |id: i64| s.md_file(id).unwrap();
    let r = row(readme);
    assert_eq!(r.status, MdStatus::Restored);
    assert_eq!(r.note.as_deref(), Some("brief and notes #40-#42"));
    assert_eq!(
        (r.done_at, session(&s, readme)),
        (readme_at, Some(converting))
    );
    let t = row(todo);
    assert_eq!(
        t.note.as_deref(),
        Some("task #7; put back: the user wants it back")
    );
    assert_eq!((t.done_at, session(&s, todo)), (todo_at, Some(converting)));
    // A duplicate was converted when archived.
    let c = row(copy);
    assert_eq!(c.note, Some(format!("same content as md #{todo}")));
    assert_eq!((c.done_at, session(&s, copy)), (copy_at, Some(converting)));
    let n = row(notes);
    assert_eq!(n.note.as_deref(), Some("for people"));
    assert!(n.done_at.is_some());
    assert_eq!(session(&s, notes), Some(restoring));

    let inv = mdarchive::inventory_text(&s.md_files(None).unwrap());
    assert!(
        inv.lines().any(|l| l.contains("restored")
            && l.contains("README.md")
            && l.ends_with("brief and notes #40-#42")),
        "{inv}"
    );
}

/// A repository on `main` at `root`, with a tracked `CLAUDE.md` committed:
/// one commit, for worktrees (#421).
fn repo_with_rules(root: &Path) {
    std::fs::create_dir_all(root).unwrap();
    new_repo(root, "main");
    write(
        root,
        "CLAUDE.md",
        "# Rules\n\n- Run the tests before a commit.\n",
    );
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "rules"]);
}

/// #421: the inventory is one for every worktree, as the database is, and
/// a file's path is relative to the worktree it was archived from. Asked
/// back from another worktree it goes into that one, untracked or tracked
/// (the other worktree's own copy of a tracked file is no reason to
/// refuse), and the answer says where; asked again, from there too, it is
/// refused and nothing is written. From the worktree it came from,
/// however its root is written (on Windows, `\\?\` and another case too),
/// the path alone. A row from before v28, with no worktree, goes into the
/// one asking, as before.
#[test]
fn a_file_goes_back_into_the_worktree_it_was_archived_from() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let main = dir.path().join("repo");
    repo_with_rules(&main);
    write(&main, "docs/notas.md", "# Notas\n\n- Uma nota.\n");
    write(&main, "here.md", "# Here\n");
    write(&main, "case.md", "# Case\n");
    write(&main, "again.md", "# Again\n");
    write(&main, "old.md", "# Old\n");
    let feat = dir.path().join("feat");
    add_worktree(&main, "feat", &feat);
    let (mut s, archive) = in_memory(&main);
    let rows = archive_all(&mut s, &main, &archive);
    assert_eq!(rows.len(), 6, "{rows:?}");
    assert!(
        rows.iter()
            .all(|r| r.worktree.as_deref() == Some(main.to_str().unwrap())),
        "{rows:?}"
    );
    let id = |p: &str| rows.iter().find(|r| r.path == p).unwrap().id;
    assert!(!main.join("CLAUDE.md").exists());
    assert!(feat.join("CLAUDE.md").is_file(), "the worktree's own copy");

    // The reproduction (MD-13): asked from feat, back in the repository.
    let said = s
        .md_restore(&feat, &archive, id("docs/notas.md"), None)
        .unwrap();
    assert_eq!(
        said,
        format!(
            "docs/notas.md in {}, where it was archived from",
            main.display()
        )
    );
    assert!(main.join("docs/notas.md").is_file());
    assert!(!feat.join("docs").exists());
    assert_eq!(
        s.md_file(id("docs/notas.md")).unwrap().status,
        MdStatus::Restored
    );
    // Asked again from feat: refused, and nothing written in either.
    std::fs::write(main.join("docs/notas.md"), "# Notas, edited\n").unwrap();
    let err = restore_refused(&mut s, &feat, &archive, id("docs/notas.md"));
    assert!(err.contains("was already put back"), "{err}");
    assert!(!feat.join("docs").exists());
    assert_eq!(
        std::fs::read_to_string(main.join("docs/notas.md")).unwrap(),
        "# Notas, edited\n"
    );
    // Tracked: feat has its copy, the repository gets its own back.
    let said = s
        .md_restore(&feat, &archive, id("CLAUDE.md"), Some("for people"))
        .unwrap();
    assert!(said.starts_with("CLAUDE.md in "), "{said}");
    assert!(main.join("CLAUDE.md").is_file());
    // Written there again: refused, saying where, and nothing in feat.
    write(&main, "again.md", "# Again, by hand\n");
    let err = restore_refused(&mut s, &feat, &archive, id("again.md"));
    assert!(
        err.contains(&format!(
            "again.md exists again in {}, where it was archived from; not overwritten",
            main.display()
        )),
        "{err}"
    );
    assert!(!feat.join("again.md").exists());
    assert_eq!(s.md_file(id("again.md")).unwrap().status, MdStatus::Pending);

    // From where it came from, written another way.
    let said = s
        .md_restore(&main.join("docs").join(".."), &archive, id("here.md"), None)
        .unwrap();
    assert_eq!(said, "here.md");
    assert!(main.join("here.md").is_file());
    // On Windows, verbatim (`\\?\`) and in capitals: the same folder.
    #[cfg(windows)]
    {
        let odd = std::path::PathBuf::from(format!(
            r"\\?\{}",
            main.display().to_string().to_uppercase()
        ));
        let said = s.md_restore(&odd, &archive, id("case.md"), None).unwrap();
        assert_eq!(said, "case.md");
        assert!(main.join("case.md").is_file());
    }

    // Archived before v28: nothing says where from.
    s.connection()
        .execute(
            "UPDATE md_files SET worktree = NULL WHERE id = ?1",
            [id("old.md")],
        )
        .unwrap();
    let said = s.md_restore(&feat, &archive, id("old.md"), None).unwrap();
    assert_eq!(said, "old.md");
    assert!(feat.join("old.md").is_file());
    assert!(!main.join("old.md").exists());
}

/// #421: when the worktree a file was archived from is gone, it goes into
/// the one asking, and the answer says the other is gone: moved (`git
/// worktree move`, and the one asking is most likely where it went), or a
/// folder made again where it was, inside another worktree, which is no
/// worktree of its own, even with a `.git` file that gives it the
/// repository's git common dir and itself as toplevel: gone is what `git
/// worktree list` says in the one asking.
#[test]
fn a_file_from_a_worktree_that_is_gone_goes_into_the_one_asking() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let main = dir.path().join("repo");
    repo_with_rules(&main);
    let feat = main.join(".claude").join("worktrees").join("feat");
    add_worktree(&main, "feat", &feat);
    write(&feat, "a.md", "# A\n");
    write(&feat, "b.md", "# B\n");
    write(&feat, "c.md", "# C\n");
    let (mut s, archive) = in_memory(&main);
    let rows = archive_but_rules(&mut s, &feat, &archive);
    let id = |p: &str| rows.iter().find(|r| r.path == p).unwrap().id;

    let moved = dir.path().join("moved");
    git(
        &main,
        &[
            "worktree",
            "move",
            feat.to_str().unwrap(),
            moved.to_str().unwrap(),
        ],
    );
    let said = s.md_restore(&moved, &archive, id("a.md"), None).unwrap();
    assert_eq!(
        said,
        format!(
            "a.md in {} ({}, where it was archived from, is gone)",
            moved.display(),
            feat.display()
        )
    );
    assert!(moved.join("a.md").is_file());

    // A folder where it was, inside the repository: no worktree.
    std::fs::create_dir_all(&feat).unwrap();
    let said = s.md_restore(&main, &archive, id("b.md"), None).unwrap();
    assert!(
        said.starts_with("b.md in ") && said.ends_with("is gone)"),
        "{said}"
    );
    assert!(main.join("b.md").is_file());
    assert!(!feat.join("b.md").exists());

    // The same folder made a worktree in all but git's list: a `.git` file
    // pointing at the repository. Read in it, git gives the repository's
    // common dir and the folder as toplevel, as in a worktree.
    std::fs::write(
        feat.join(".git"),
        format!("gitdir: {}\n", main.join(".git").display()),
    )
    .unwrap();
    let g = nomd_core::git::info(&feat).expect("git reads the folder as a worktree");
    let canonical = |p: &Path| std::fs::canonicalize(p).unwrap();
    assert_eq!(canonical(&g.toplevel), canonical(&feat));
    assert_eq!(canonical(&g.common_dir), canonical(&main.join(".git")));
    let said = s.md_restore(&main, &archive, id("c.md"), None).unwrap();
    assert!(
        said.starts_with("c.md in ") && said.ends_with("is gone)"),
        "{said}"
    );
    assert!(main.join("c.md").is_file());
    assert!(!feat.join("c.md").exists());
}

/// #421, outside git (`.nomd/`): a file's path is relative to the folder
/// the scan ran in, and it goes back into that folder, asked from another.
#[test]
fn outside_git_a_file_goes_back_into_the_folder_it_was_archived_from() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    if skipped_in_git(dir.path()) {
        return;
    }
    let sub = dir.path().join("sub");
    write(&sub, "notes.md", "# Notes\n");
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let archive = dir.path().join(".nomd").join("archive");
    let rows = archive_all(&mut s, &sub, &archive);
    let said = s
        .md_restore(dir.path(), &archive, rows[0].id, None)
        .unwrap();
    assert_eq!(
        said,
        format!("notes.md in {}, where it was archived from", sub.display())
    );
    assert!(sub.join("notes.md").is_file());
    assert!(!dir.path().join("notes.md").exists());
}

/// A link at `link` to the folder `target`: a symbolic link, or on Windows
/// a junction, which needs no privilege (`mklink /J`). Rust reads both as
/// links (`is_symlink`).
fn folder_link(target: &Path, link: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    {
        let out = nomd_core::process::command("cmd")
            .arg("/C")
            .arg("mklink")
            .arg("/J")
            .arg(link)
            .arg(target)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "mklink /J: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    assert!(link.is_symlink(), "{} is a link", link.display());
}

/// Takes away the link [`folder_link`] made, not what it points to: on
/// Windows a junction goes as a folder, on Unix a link as a file.
fn unlink_folder(link: &Path) {
    #[cfg(windows)]
    std::fs::remove_dir(link).unwrap();
    #[cfg(not(windows))]
    std::fs::remove_file(link).unwrap();
}

/// #421, from its review: a folder on the path of a file put back made a
/// link (symbolic, or a junction) would take the copy where it points, out
/// of the worktree. Refused, asked from another worktree or from the one
/// it came from, at any depth, with nothing written where the link points
/// and the row as it was; with the folder real again, it goes back.
#[test]
fn a_file_never_goes_back_through_a_folder_made_a_link() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let main = dir.path().join("repo");
    repo_with_rules(&main);
    write(&main, "docs/notas.md", "# Notas\n");
    write(&main, "docs/sub/fundo.md", "# Fundo\n");
    let feat = dir.path().join("feat");
    add_worktree(&main, "feat", &feat);
    let (mut s, archive) = in_memory(&main);
    let rows = archive_but_rules(&mut s, &main, &archive);
    let id = |p: &str| rows.iter().find(|r| r.path == p).unwrap().id;
    let outside = tempfile::tempdir().unwrap();

    // docs made a link out of the worktree.
    let _ = std::fs::remove_dir_all(main.join("docs"));
    folder_link(outside.path(), &main.join("docs"));
    for asking in [&feat, &main] {
        let err = restore_refused(&mut s, asking, &archive, id("docs/notas.md"));
        assert!(
            err.contains("cannot put docs/notas.md back")
                && err.contains("docs is a link")
                && err.contains("still archived"),
            "{err}"
        );
    }
    assert!(!outside.path().join("notas.md").exists());
    assert_eq!(
        s.md_file(id("docs/notas.md")).unwrap().status,
        MdStatus::Pending
    );

    // Deeper: docs a folder, docs/sub a link.
    unlink_folder(&main.join("docs"));
    std::fs::create_dir(main.join("docs")).unwrap();
    folder_link(outside.path(), &main.join("docs").join("sub"));
    let err = restore_refused(&mut s, &feat, &archive, id("docs/sub/fundo.md"));
    assert!(err.contains("docs/sub is a link"), "{err}");
    assert!(!outside.path().join("fundo.md").exists());
    assert_eq!(
        s.md_file(id("docs/sub/fundo.md")).unwrap().status,
        MdStatus::Pending
    );

    // A file where a folder is.
    unlink_folder(&main.join("docs").join("sub"));
    std::fs::write(main.join("docs").join("sub"), "a file\n").unwrap();
    let err = restore_refused(&mut s, &feat, &archive, id("docs/sub/fundo.md"));
    assert!(err.contains("docs/sub is not a folder"), "{err}");

    // Real folders again (docs/sub made by the put back).
    std::fs::remove_file(main.join("docs").join("sub")).unwrap();
    for p in ["docs/notas.md", "docs/sub/fundo.md"] {
        s.md_restore(&feat, &archive, id(p), None).unwrap();
        assert!(main.join(p).is_file(), "{p}");
    }
    assert!(outside.path().read_dir().unwrap().next().is_none());
}

/// #421, from its review: git on disk that does not answer is not outside
/// git, where any folder would do. When `git worktree list` fails in the
/// worktree asking, whether the one a file came from is still a worktree
/// cannot be told: the file stays archived, written nowhere. Once git
/// answers, it goes back there.
#[test]
fn when_git_cannot_tell_the_worktree_is_still_there_the_file_stays_archived() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let main = dir.path().join("repo");
    repo_with_rules(&main);
    let feat = dir.path().join("feat");
    add_worktree(&main, "feat", &feat);
    write(&feat, "d.md", "# D\n");
    let (mut s, archive) = in_memory(&main);
    let rows = archive_but_rules(&mut s, &feat, &archive);
    let d = rows[0].id;

    // A configuration git cannot read: every git command fails.
    let config = main.join(".git").join("config");
    let kept = std::fs::read(&config).unwrap();
    std::fs::write(&config, "[core\n").unwrap();
    assert!(nomd_core::git::worktree_list(&main).is_none());
    let err = restore_refused(&mut s, &main, &archive, d);
    std::fs::write(&config, &kept).unwrap();
    assert!(
        err.contains("cannot tell whether")
            && err.contains("git worktree list")
            && err.contains("still archived"),
        "{err}"
    );
    assert!(!main.join("d.md").exists() && !feat.join("d.md").exists());
    assert_eq!(s.md_file(d).unwrap().status, MdStatus::Pending);

    let said = s.md_restore(&main, &archive, d, None).unwrap();
    assert!(said.ends_with("where it was archived from"), "{said}");
    assert!(feat.join("d.md").is_file());
    assert!(!main.join("d.md").exists());
}

/// #421, from its reviews: gone is only what is certain. A worktree whose
/// folder was removed by hand is one git would prune: with nothing at its
/// path it is gone, and the file goes into the one asking; with a folder
/// made again there, it cannot be told, and the file stays archived,
/// written nowhere. One locked (`git worktree lock`: on a drive not
/// mounted, say) is kept by git with no folder, and never said to be
/// pruned: with nothing there, or a folder made again that is not its
/// checkout, it cannot be told either, until it is unlocked.
#[test]
fn a_worktree_git_would_prune_or_keeps_locked_is_not_taken_for_gone() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let main = dir.path().join("repo");
    repo_with_rules(&main);
    let add = |name: &str| {
        let w = dir.path().join(name);
        add_worktree(&main, name, &w);
        w
    };
    let (feat, kept) = (add("feat"), add("kept"));
    write(&feat, "a.md", "# A\n");
    write(&kept, "k.md", "# K\n");
    let (mut s, archive) = in_memory(&main);
    let mut rows = Vec::new();
    for w in [&feat, &kept] {
        rows.extend(archive_but_rules(&mut s, w, &archive));
    }
    let id = |p: &str| rows.iter().find(|r| r.path == p).unwrap().id;
    let refused = |s: &mut Store, p: &str, why: &str| {
        let err = restore_refused(s, &main, &archive, id(p));
        assert!(
            err.contains("cannot tell whether")
                && err.contains(why)
                && err.contains("still archived"),
            "{err}"
        );
        assert_eq!(s.md_file(id(p)).unwrap().status, MdStatus::Pending);
    };

    // Removed by hand, and a folder made again where it was.
    std::fs::remove_dir_all(&feat).unwrap();
    std::fs::create_dir(&feat).unwrap();
    refused(&mut s, "a.md", "git would prune it");
    assert!(!feat.join("a.md").exists() && !main.join("a.md").exists());
    // Nothing there: gone.
    std::fs::remove_dir(&feat).unwrap();
    let said = s.md_restore(&main, &archive, id("a.md"), None).unwrap();
    assert!(
        said.starts_with("a.md in ") && said.ends_with("is gone)"),
        "{said}"
    );
    assert!(main.join("a.md").is_file());

    // Locked, and a folder made again where it was, with no checkout: git
    // says nothing of one locked, but its `.git` is not there.
    git(&main, &["worktree", "lock", "kept"]);
    std::fs::remove_dir_all(&kept).unwrap();
    std::fs::create_dir(&kept).unwrap();
    refused(
        &mut s,
        "k.md",
        "keeps it (locked), and the folder at its path is not its checkout",
    );
    assert!(!kept.join("k.md").exists() && !main.join("k.md").exists());
    // Locked, and its folder not there.
    std::fs::remove_dir(&kept).unwrap();
    refused(&mut s, "k.md", "keeps it (locked)");
    assert!(!main.join("k.md").exists());
    git(&main, &["worktree", "unlock", "kept"]);
    let said = s.md_restore(&main, &archive, id("k.md"), None).unwrap();
    assert!(said.ends_with("is gone)"), "{said}");
    assert!(main.join("k.md").is_file());
}

/// #421, from its review: a link left where the worktree a file came from
/// was, even one to the worktree asking, is not that worktree: the folder
/// it leads to is the one asking, but git's record says what is at its
/// path, and one locked with a link there cannot be told. Gone once git
/// keeps no record of it.
#[test]
fn a_link_where_the_worktree_was_is_not_the_one_asking() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let main = dir.path().join("repo");
    repo_with_rules(&main);
    let feat = dir.path().join("feat");
    add_worktree(&main, "feat", &feat);
    write(&feat, "f.md", "# F\n");
    let (mut s, archive) = in_memory(&main);
    let rows = archive_but_rules(&mut s, &feat, &archive);
    let f = rows[0].id;

    git(&main, &["worktree", "lock", "feat"]);
    std::fs::remove_dir_all(&feat).unwrap();
    folder_link(&main, &feat);
    let err = restore_refused(&mut s, &main, &archive, f);
    assert!(
        err.contains("cannot tell whether")
            && err.contains("a link (symbolic link or junction) or a file is where its folder was")
            && err.contains("still archived"),
        "{err}"
    );
    assert!(!main.join("f.md").exists());
    assert_eq!(s.md_file(f).unwrap().status, MdStatus::Pending);

    // No record of it: gone, and into the one asking.
    git(&main, &["worktree", "unlock", "feat"]);
    unlink_folder(&feat);
    git(&main, &["worktree", "prune"]);
    let said = s.md_restore(&main, &archive, f, None).unwrap();
    assert!(said.ends_with("is gone)"), "{said}");
    assert!(main.join("f.md").is_file());
}

/// #421, from its 5th review: a worktree whose `.git` leads to another
/// worktree's record is not its checkout, though that record names back
/// the file it leads to: a hard link to the other's `.git`, a symbolic
/// link to it (where this machine makes one) or a copy. git, run there,
/// would take it for the other one. Locked, as there, git says nothing of
/// it: the file stays archived, written in no worktree. With its own
/// `.git` back, it goes there.
#[test]
fn a_worktree_whose_git_leads_to_another_ones_record_is_not_its_checkout() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let main = dir.path().join("repo");
    repo_with_rules(&main);
    let add = |name: &str| {
        let w = dir.path().join(name);
        add_worktree(&main, name, &w);
        w
    };
    let (feat, bee) = (add("feat"), add("bee"));
    write(&bee, "b.md", "# B\n");
    let (mut s, archive) = in_memory(&main);
    let rows = archive_but_rules(&mut s, &bee, &archive);
    let b = rows[0].id;
    git(&main, &["worktree", "lock", "bee"]);
    let dotgit = bee.join(".git");
    let own = std::fs::read(&dotgit).unwrap();
    let refused = |s: &mut Store, how: &str| {
        let err = restore_refused(s, &main, &archive, b);
        assert!(
            err.contains("cannot tell whether")
                && err
                    .contains("keeps it (locked), and the folder at its path is not its checkout")
                && err.contains("still archived"),
            "{how}: {err}"
        );
        for w in [&main, &feat, &bee] {
            assert!(!w.join("b.md").exists(), "{how}: {}", w.display());
        }
        assert_eq!(s.md_file(b).unwrap().status, MdStatus::Pending, "{how}");
    };

    std::fs::remove_file(&dotgit).unwrap();
    std::fs::hard_link(feat.join(".git"), &dotgit).unwrap();
    refused(&mut s, "a hard link");
    std::fs::remove_file(&dotgit).unwrap();
    if symlink(&feat.join(".git"), &dotgit, false) {
        refused(&mut s, "a symbolic link");
        std::fs::remove_file(&dotgit).unwrap();
    }
    std::fs::copy(feat.join(".git"), &dotgit).unwrap();
    refused(&mut s, "a copy");

    std::fs::write(&dotgit, own).unwrap();
    let said = s.md_restore(&main, &archive, b, None).unwrap();
    assert!(
        said.starts_with("b.md in ") && said.ends_with(", where it was archived from"),
        "{said}"
    );
    assert!(bee.join("b.md").is_file());
    assert!(!feat.join("b.md").exists() && !main.join("b.md").exists());
}

/// #421, from its review: a put back stopped after its file was made and
/// before its row changed leaves the archived copy at its path and the
/// row pending. Asked again, that copy, a file of its own with the
/// archived content, is taken as put back, and the answer says so;
/// anything else there (half of it, say) is not overwritten, and neither
/// a link, even to the same content, nor a hard link to the copy in the
/// archive is a file of its own.
#[test]
fn the_archived_copy_left_at_its_path_is_taken_as_put_back() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    write(root, "notes.md", "# Notes\n");
    write(root, "half.md", "# Half\n\n- One.\n");
    let (mut s, archive) = in_memory(root);
    let rows = archive_all(&mut s, root, &archive);
    let id = |p: &str| rows.iter().find(|r| r.path == p).unwrap().id;

    write(root, "notes.md", "# Notes\n");
    let said = s
        .md_restore(root, &archive, id("notes.md"), Some("for people"))
        .unwrap();
    assert_eq!(said, "notes.md (it was there already, as archived)");
    let row = s.md_file(id("notes.md")).unwrap();
    assert_eq!(
        (row.status, row.note.as_deref()),
        (MdStatus::Restored, Some("for people"))
    );
    assert_eq!(
        std::fs::read_to_string(root.join("notes.md")).unwrap(),
        "# Notes\n"
    );

    write(root, "half.md", "# Half\n");
    let err = restore_refused(&mut s, root, &archive, id("half.md"));
    assert!(
        err.contains("half.md exists again; not overwritten"),
        "{err}"
    );
    // A hard link to the copy in the archive: the same content, but every
    // edit in the worktree would change the archive too.
    std::fs::remove_file(root.join("half.md")).unwrap();
    let copy = copy_of(&archive, "half.md", "# Half\n\n- One.\n");
    std::fs::hard_link(&copy, root.join("half.md")).unwrap();
    let err = restore_refused(&mut s, root, &archive, id("half.md"));
    assert!(
        err.contains("half.md exists again; not overwritten"),
        "{err}"
    );
    std::fs::remove_file(root.join("half.md")).unwrap();
    write(root, "half.md", "# Half\n");
    assert_eq!(s.md_file(id("half.md")).unwrap().status, MdStatus::Pending);
    assert_eq!(
        std::fs::read_to_string(root.join("half.md")).unwrap(),
        "# Half\n"
    );
    #[cfg(unix)]
    {
        std::fs::remove_file(root.join("half.md")).unwrap();
        write(root, "elsewhere.txt", "# Half\n\n- One.\n");
        std::os::unix::fs::symlink(root.join("elsewhere.txt"), root.join("half.md")).unwrap();
        let err = restore_refused(&mut s, root, &archive, id("half.md"));
        assert!(err.contains("exists again"), "{err}");
        assert_eq!(s.md_file(id("half.md")).unwrap().status, MdStatus::Pending);
    }
}

/// #421, from its review: `git worktree list` is read with `-z`, so a
/// worktree whose root has a line break in its name is still one, and a
/// file archived from it goes back there, not into the one asking. (Only
/// where a name can have one: not on Windows.)
#[cfg(unix)]
#[test]
fn a_worktree_with_a_line_break_in_its_name_is_still_one() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let main = dir.path().join("repo");
    repo_with_rules(&main);
    let feat = dir.path().join("fe\nat");
    add_worktree(&main, "feat", &feat);
    assert!(
        nomd_core::git::worktree_list(&main)
            .unwrap()
            .iter()
            .any(|w| w.path.ends_with("fe\nat")),
    );
    write(&feat, "n.md", "# N\n");
    let (mut s, archive) = in_memory(&main);
    let rows = archive_but_rules(&mut s, &feat, &archive);
    let said = s.md_restore(&main, &archive, rows[0].id, None).unwrap();
    assert!(said.ends_with("where it was archived from"), "{said}");
    assert!(feat.join("n.md").is_file());
    assert!(!main.join("n.md").exists());
}

/// #421, from its review: `git worktree list` is read as bytes, so on
/// Linux a worktree whose root is not UTF-8 is still that root, byte for
/// byte, and its common dir too. (Only where a name can be any bytes: not
/// on Windows, nor on macOS, whose file systems refuse one.) The row of a
/// file archived from it keeps the root as text, as every worktree path in
/// the database: that limit is #421's note.
#[cfg(target_os = "linux")]
#[test]
fn a_worktree_whose_name_is_not_utf8_is_read_as_it_is() {
    common::out_of_git_env!();
    use std::os::unix::ffi::OsStrExt;
    let dir = tempfile::tempdir().unwrap();
    let main = dir.path().join("repo");
    repo_with_rules(&main);
    let feat = dir.path().join(std::ffi::OsStr::from_bytes(b"fe\xffat"));
    let ok = common::command("git")
        .args(["worktree", "add", "-q", "-b", "feat"])
        .arg(&feat)
        .current_dir(&main)
        .status()
        .unwrap()
        .success();
    assert!(ok);
    let list = nomd_core::git::worktree_list(&main).unwrap();
    assert!(list.iter().any(|w| w.path == feat), "{list:?}");
    let common = nomd_core::git::common_dir(&feat).unwrap();
    assert_eq!(
        std::fs::canonicalize(common).unwrap(),
        std::fs::canonicalize(main.join(".git")).unwrap()
    );
}

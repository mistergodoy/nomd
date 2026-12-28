//! What a scan finds and leaves where it is, and a file that leaves the
//! worktree for the archive: only once its copy is there and recorded.

use super::*;

/// #350: Claude Code's configuration stays in a `.claude` folder at any
/// depth (a package of a monorepo), not only the worktree's; the memory
/// beside it (`CLAUDE.md`, `rules/`) goes, and a folder only ending in
/// `.claude` is not one.
#[test]
fn claude_code_configuration_stays_at_any_depth() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    let kept = [
        ".claude/skills/x/SKILL.md",
        "packages/web/.claude/skills/deploy/SKILL.md",
        "packages/web/.claude/commands/ship.md",
        "packages/api/.Claude/agents/review.md",
        "a/b/c/.claude/output-styles/terse.md",
        "tools/.claude/plugins/p/README.md",
    ];
    let archived = [
        "packages/web/.claude/CLAUDE.md",
        "packages/web/.claude/rules/style.md",
        "packages/web/my.claude/skills/x/SKILL.md",
        "packages/web/skills/deploy/SKILL.md",
    ];
    for p in kept.iter().chain(&archived) {
        write(root, p, &format!("# {p}\n"));
    }
    let (mut s, archive) = in_memory(root);
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    for p in kept {
        assert_eq!(
            file_at(&found, p).action,
            Action::Keep("Claude Code configuration".into()),
            "{p}"
        );
    }
    for p in archived {
        assert_eq!(file_at(&found, p).action, Action::Archive, "{p}");
    }
    let rows = archive_found(&mut s, root, &archive, &found);
    assert_eq!(rows.len(), archived.len());
    assert!(kept.iter().all(|p| root.join(p).is_file()));
    assert!(archived.iter().all(|p| !root.join(p).exists()));
}

/// #644: the configuration other agent harnesses read as such stays, as
/// Claude Code's does (#350): the skills and agents of `.agents` (Codex,
/// Kimi Code, OpenCode) and of `.kimi-code`, and OpenCode's agents, modes,
/// commands, skills and plugins in every folder its version 2 discovers,
/// singular and plural, at any depth. Their instruction files
/// (`.kimi-code/AGENTS.md`, Codex's `AGENTS.override.md`) are memory:
/// archived, and converted first, as `AGENTS.md` is; so is what lies in
/// those folders outside the configuration, a folder only ending in their
/// names, and one no harness documents (`.agents/skill/`).
#[test]
fn other_harnesses_configuration_stays_at_any_depth() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    let agents = "agent configuration in .agents (Codex, Kimi Code, OpenCode)";
    let kimi = "Kimi Code configuration";
    let opencode = "OpenCode configuration";
    let kept = [
        (".agents/skills/deploy/SKILL.md", agents),
        ("packages/web/.agents/skills/x/SKILL.md", agents),
        (".agents/agents/reviewer.md", agents),
        ("lib/.Agents/Skills/y/SKILL.md", agents),
        (".kimi-code/skills/release/SKILL.md", kimi),
        ("apps/cli/.kimi-code/agents/coder.md", kimi),
        (".opencode/agents/review.md", opencode),
        (".opencode/agent/old.md", opencode),
        (".opencode/modes/build.md", opencode),
        (".opencode/mode/plan.md", opencode),
        (".opencode/commands/ship.md", opencode),
        (".opencode/command/test.md", opencode),
        (".opencode/skills/x/SKILL.md", opencode),
        (".opencode/skill/y/SKILL.md", opencode),
        ("packages/web/.OpenCode/Skill/z/SKILL.md", opencode),
        ("tools/.opencode/plugins/p/README.md", opencode),
        (".opencode/plugin/q/README.md", opencode),
    ];
    let archived = [
        ".kimi-code/AGENTS.md",
        ".agents/AGENTS.md",
        ".agents/notes.md",
        ".agents/skill/x/SKILL.md",
        ".kimi-code/skill/x/SKILL.md",
        ".opencode/notes.md",
        ".codex/notes.md",
        "AGENTS.override.md",
        "packages/api/AGENTS.local.md",
        "packages/web/my.agents/skills/x/SKILL.md",
        "packages/web/x.opencode/agents/a.md",
        "docs/agents/skills.md",
    ];
    for p in kept.iter().map(|(p, _)| *p).chain(archived) {
        write(root, p, &format!("# {p}\n"));
    }
    let (mut s, archive) = in_memory(root);
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    for (p, why) in kept {
        assert_eq!(file_at(&found, p).action, Action::Keep(why.into()), "{p}");
    }
    for p in archived {
        assert_eq!(file_at(&found, p).action, Action::Archive, "{p}");
    }
    let rows = archive_found(&mut s, root, &archive, &found);
    assert_eq!(rows.len(), archived.len());
    assert!(kept.iter().all(|(p, _)| root.join(p).is_file()));
    assert!(archived.iter().all(|p| !root.join(p).exists()));
    // The instruction files come first in the conversion, not skimmed.
    let first = [
        ".kimi-code/AGENTS.md",
        ".agents/AGENTS.md",
        "AGENTS.override.md",
        "packages/api/AGENTS.local.md",
    ];
    for p in archived {
        assert_eq!(mdarchive::is_agent_file(p), first.contains(&p), "{p}");
    }
}

#[test]
fn inventory_archive_read_convert_and_put_back() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    write(root, ".gitignore", "ignored.md\n");
    write(root, "README.md", "# The project\n");
    write(
        root,
        "CLAUDE.md",
        "# Rules\n\n- Run the tests before a commit.\n",
    );
    write(root, "docs/notes.md", &document());
    write(root, "docs/copy.md", &document());
    write(root, "docs/guide.md", "# User guide\n\nHow to use it.\n");
    write(root, ".claude/skills/x/SKILL.md", "skill\n");
    write(root, "ignored.md", "ignored\n");
    write(root, "src/main.rs", "fn main() {}\n");

    let (mut s, archive) = in_memory(root);
    let found = mdarchive::scan(&s, root, &["docs/guide.md".to_owned()]).unwrap();
    assert_eq!(file_at(&found, "CLAUDE.md").action, Action::Archive);
    assert_eq!(file_at(&found, "docs/copy.md").action, Action::Archive);
    assert_eq!(
        file_at(&found, "docs/notes.md").action,
        Action::Duplicate("docs/copy.md".into())
    );
    // By content, not by name: a README goes too, the agent judges it.
    assert_eq!(file_at(&found, "README.md").action, Action::Archive);
    assert!(matches!(
        file_at(&found, ".claude/skills/x/SKILL.md").action,
        Action::Keep(_)
    ));
    assert_eq!(
        file_at(&found, "docs/guide.md").action,
        Action::Keep("--exclude".into())
    );
    assert!(
        found.iter().all(|f| f.path != "ignored.md"),
        "ignored by git"
    );
    let notes = file_at(&found, "docs/notes.md");
    assert_eq!(notes.sha256.len(), 64);
    assert!(notes.parts > 1);

    let rows = archive_found(&mut s, root, &archive, &found);
    assert_eq!(rows.len(), 4);
    assert!(!root.join("CLAUDE.md").exists() && !root.join("README.md").exists());
    assert!(root.join(".claude/skills/x/SKILL.md").exists());
    let claude = rows.iter().find(|r| r.path == "CLAUDE.md").unwrap();
    assert!(archive.join(&claude.archive_path).is_file());
    let copy = rows.iter().find(|r| r.path == "docs/copy.md").unwrap();
    let dup = rows.iter().find(|r| r.path == "docs/notes.md").unwrap();
    assert_eq!(
        (dup.status, dup.duplicate_of),
        (MdStatus::Converted, Some(copy.id))
    );

    // The start says what waits.
    let line = s.md_pending_line().unwrap().unwrap();
    assert!(line.starts_with("3 markdown file(s)"), "{line}");
    assert!(
        line.contains(&format!("md #{} CLAUDE.md (1 part)", claude.id)),
        "{line}"
    );

    let readme = rows.iter().find(|r| r.path == "README.md").unwrap();
    s.md_classify(copy.id, "decisions", "the notes").unwrap();
    s.md_classify(readme.id, "other", "for people").unwrap();

    // A changed copy is refused.
    std::fs::write(archive.join(&claude.archive_path), "changed").unwrap();
    assert!(
        s.md_part(&archive, claude.id, 1)
            .unwrap_err()
            .to_string()
            .contains("checksum")
    );
    std::fs::write(
        archive.join(&claude.archive_path),
        "# Rules\n\n- Run the tests before a commit.\n",
    )
    .unwrap();

    // Put back: a later scan keeps it, and its step, the first, no longer
    // holds the others (#705).
    assert_eq!(
        s.md_restore(root, &archive, claude.id, Some("kept"))
            .unwrap(),
        "CLAUDE.md"
    );
    assert!(root.join("CLAUDE.md").is_file());

    // Read in parts; done refuses while a part is unread.
    let first = s.md_part(&archive, copy.id, 1).unwrap();
    assert!(
        first.starts_with(&format!("md #{} docs/copy.md, part 1 of", copy.id)),
        "{first}"
    );
    assert!(first.contains("not read yet"), "{first}");
    let err = s
        .md_done(copy.id, "notes into items", false)
        .unwrap_err()
        .to_string();
    assert!(err.contains("not read"), "{err}");
    for k in 2..=copy.parts {
        let part = s.md_part(&archive, copy.id, k).unwrap();
        if k == copy.parts {
            assert!(part.contains("every part read"), "{part}");
        }
    }
    s.md_done(copy.id, "notes into items", false).unwrap();
    assert!(s.md_part(&archive, copy.id, copy.parts + 1).is_err());

    s.md_part(&archive, readme.id, 1).unwrap();
    s.md_restore(root, &archive, readme.id, Some("for people"))
        .unwrap();
    assert!(s.md_pending_line().unwrap().is_none());
    let again = mdarchive::scan(&s, root, &[]).unwrap();
    let c = file_at(&again, "CLAUDE.md");
    assert!(
        matches!(&c.action, Action::Keep(why) if why.contains("put back")),
        "{:?}",
        c.action
    );
    let inv = mdarchive::inventory_text(&s.md_files(None).unwrap());
    assert!(
        inv.contains("restored") && inv.contains("converted"),
        "{inv}"
    );
}

/// A repository at `root` whose AGENTS.md is a link to its CLAUDE.md, the
/// common case (#273); whether the link can be made here.
fn with_a_link(root: &Path) -> bool {
    git(root, &["init", "-q"]);
    write(
        root,
        "CLAUDE.md",
        "# Rules\n\n- Run the tests before a commit.\n",
    );
    symlink(Path::new("CLAUDE.md"), &root.join("AGENTS.md"), false)
}

#[test]
fn a_symbolic_link_is_archived_by_its_content_and_leaves_the_worktree() {
    common::out_of_git_env!();
    // The link came first and was moved; from the archive it pointed to a
    // CLAUDE.md not there yet, and the archive stopped with the link gone
    // and no row.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    if !with_a_link(root) {
        return;
    }
    // A link to a live file out of the project.
    let outside = tempfile::tempdir().unwrap();
    write(
        outside.path(),
        "shared.md",
        "# Shared\n\nFor every project.\n",
    );
    assert!(symlink(
        &outside.path().join("shared.md"),
        &root.join("shared.md"),
        false
    ));

    let (mut s, archive) = in_memory(root);
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    let get = |p: &str| file_at(&found, p);
    let agents = get("AGENTS.md");
    assert_eq!(agents.link.as_deref(), Some("CLAUDE.md"));
    assert_eq!(agents.action, Action::Archive);
    assert_eq!(get("CLAUDE.md").link, None);
    assert_eq!(
        get("CLAUDE.md").action,
        Action::Duplicate("AGENTS.md".into())
    );
    assert!(get("shared.md").link.is_some());

    // What the archive before #273 left there: the link itself, moved.
    // Left as it is, never written through: each copy goes into a folder
    // of its own (#474).
    let old = archive.join(&agents.sha256[..12]).join("AGENTS.md");
    std::fs::create_dir_all(old.parent().unwrap()).unwrap();
    assert!(symlink(Path::new("CLAUDE.md"), &old, false));

    let rows = archive_found(&mut s, root, &archive, &found);
    assert_eq!(rows.len(), 3);
    for p in ["AGENTS.md", "CLAUDE.md", "shared.md"] {
        assert!(
            root.join(p).symlink_metadata().is_err(),
            "{p} left the worktree"
        );
    }
    for r in &rows {
        let copy = archive.join(&r.archive_path);
        assert!(
            !copy.is_symlink() && copy.is_file(),
            "{} archived as a file of its own",
            r.path
        );
    }
    assert!(old.is_symlink(), "what was there before is left as it is");
    assert!(
        outside.path().join("shared.md").is_file(),
        "what a link points to stays"
    );
    let row = |p: &str| rows.iter().find(|r| r.path == p).unwrap();
    let a = row("AGENTS.md");
    assert_eq!(a.status, MdStatus::Pending);
    assert_eq!(
        (row("CLAUDE.md").status, row("CLAUDE.md").duplicate_of),
        (MdStatus::Converted, Some(a.id))
    );
    assert!(
        s.md_part(&archive, a.id, 1)
            .unwrap()
            .contains("Run the tests")
    );
    // Its step closed, the next one is read (#705).
    s.md_done(a.id, "rule R1", false).unwrap();
    s.md_classify(row("shared.md").id, "other", "shared")
        .unwrap();
    // The live file changes: the archived copy does not follow it.
    write(outside.path(), "shared.md", "changed\n");
    assert!(
        s.md_part(&archive, row("shared.md").id, 1)
            .unwrap()
            .contains("For every project")
    );

    // Put back, it comes back as a file.
    s.md_restore(root, &archive, a.id, None).unwrap();
    let back = root.join("AGENTS.md");
    assert!(!back.is_symlink());
    assert_eq!(
        std::fs::read_to_string(back).unwrap(),
        "# Rules\n\n- Run the tests before a commit.\n"
    );
}

#[test]
fn a_symbolic_link_that_cannot_be_archived_stays_with_nothing_recorded() {
    common::out_of_git_env!();
    // #273: whatever fails, the link is still in the worktree, and
    // nothing in the archive or in md_files.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    if !with_a_link(root) {
        return;
    }
    let (mut s, archive) = in_memory(root);
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    let copied = || {
        !copies_of(
            &archive,
            "AGENTS.md",
            "# Rules\n\n- Run the tests before a commit.\n",
        )
        .is_empty()
    };

    // What it points to changed since the scan.
    write(root, "CLAUDE.md", "# Rules\n\n- Something else.\n");
    let err = mdarchive::archive(&mut s, root, &archive, &found)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("AGENTS.md") && err.contains("changed since the scan"),
        "{err}"
    );
    assert!(root.join("AGENTS.md").is_symlink());
    assert!(!copied());
    assert!(s.md_files(None).unwrap().is_empty());

    // What it points to is gone.
    std::fs::remove_file(root.join("CLAUDE.md")).unwrap();
    let err = mdarchive::archive(&mut s, root, &archive, &found)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("AGENTS.md") && err.contains("cannot read"),
        "{err}"
    );
    assert!(root.join("AGENTS.md").is_symlink());
    assert!(!copied());
    assert!(s.md_files(None).unwrap().is_empty());
}

#[test]
fn outside_git_a_folder_link_is_not_followed_and_a_dangling_link_is_left_out() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    if skipped_in_git(root) {
        return;
    }
    write(root, "notes.md", "# Notes\n");
    let other = tempfile::tempdir().unwrap();
    write(other.path(), "theirs.md", "# Another project\n");
    if !symlink(other.path(), &root.join("docs"), true) {
        return;
    }
    // A loop: followed, the walk would never end.
    assert!(symlink(root, &root.join("again"), true));
    assert!(symlink(
        Path::new("missing.md"),
        &root.join("dangling.md"),
        false
    ));

    let s = Store::open_in_memory(Actor::default()).unwrap();
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    let paths: Vec<&str> = found.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["notes.md"]);
}

/// #357: outside git nothing says what is ignored, so the walk leaves out
/// the hidden folders but the agents' (#852), `target` and `node_modules`, at any
/// depth, and gives the rest in order.
#[test]
fn outside_git_the_walk_leaves_out_hidden_and_build_folders() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    if skipped_in_git(root) {
        return;
    }
    for path in [
        "TODO.md",
        "docs/api/ação.md",
        "docs/targets/a.md",
        ".claude/CLAUDE.md",
        "pkg/.claude/rules/db.md",
        ".hidden.md",
        ".agents/skills/x/SKILL.md",
        ".github/copilot-instructions.md",
        ".kimi-code/AGENTS.md",
        "pkg/.opencode/agent/a.md",
        // Left out.
        ".opencode/node_modules/x/README.md",
        ".githubx/a.md",
        ".venv/a.md",
        "pkg/.cache/a.md",
        "target/doc/a.md",
        "pkg/target/a.md",
        "node_modules/x/README.md",
        "pkg/node_modules/x/README.md",
        "docs/plain.txt",
    ] {
        write(root, path, &format!("# {path}\n"));
    }
    let s = Store::open_in_memory(Actor::default()).unwrap();
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    let paths: Vec<&str> = found.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(
        paths,
        [
            ".agents/skills/x/SKILL.md",
            ".claude/CLAUDE.md",
            ".github/copilot-instructions.md",
            ".hidden.md",
            ".kimi-code/AGENTS.md",
            "TODO.md",
            "docs/api/ação.md",
            "docs/targets/a.md",
            "pkg/.claude/rules/db.md",
            "pkg/.opencode/agent/a.md",
        ]
    );
    // The agents' configuration stays, as in a repository; the instructions go.
    let kept: Vec<&str> = found
        .iter()
        .filter(|f| !f.to_archive())
        .map(|f| f.path.as_str())
        .collect();
    assert_eq!(
        kept,
        [".agents/skills/x/SKILL.md", "pkg/.opencode/agent/a.md"]
    );
}

/// #852: a hidden folder named as an agent's but for the case is that agent's
/// only where the disk does not tell the two names apart; where it does,
/// it is a hidden folder like any other, beside the agent's own or not.
#[test]
fn outside_git_a_folder_in_another_case_is_the_agents_only_where_the_disk_says_so() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    if skipped_in_git(root) {
        return;
    }
    write(root, "a/.GITHUB/draft.md", "# Draft\n");
    write(root, "a/.Kimi-Code/AGENTS.md", "# Agents\n");
    write(root, "b/.github/copilot-instructions.md", "# Copilot\n");
    let one_name = root.join("a/.github").exists();
    if !one_name {
        write(root, "b/.GITHUB/draft.md", "# Another draft\n");
    }
    let s = Store::open_in_memory(Actor::default()).unwrap();
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    let paths: Vec<&str> = found.iter().map(|f| f.path.as_str()).collect();
    let expected: &[&str] = if one_name {
        &[
            "a/.GITHUB/draft.md",
            "a/.Kimi-Code/AGENTS.md",
            "b/.github/copilot-instructions.md",
        ]
    } else {
        &["b/.github/copilot-instructions.md"]
    };
    assert_eq!(paths, expected);
}

/// #415: a file leaves the worktree only once its copy is checked and
/// recorded. A failure stops the archive at that file, left in place
/// with nothing recorded and nothing in the archive; those before it stay
/// archived, and a later scan archives the rest.
#[test]
fn a_file_that_cannot_be_recorded_stays_in_the_worktree_with_nothing_archived() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    write(root, "a.md", "# A\n");
    write(root, "b.md", "# B\n");
    write(root, "c.md", "# C\n");
    let (mut s, archive) = in_memory(root);
    // The INSERT of b.md fails, as a busy or full database would.
    s.connection()
        .execute_batch(
            "CREATE TEMP TRIGGER no_b BEFORE INSERT ON md_files WHEN NEW.path = 'b.md'
             BEGIN SELECT RAISE(ABORT, 'database is locked'); END;",
        )
        .unwrap();
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    let err = mdarchive::archive(&mut s, root, &archive, &found)
        .unwrap_err()
        .to_string();
    assert!(
        err.starts_with("b.md: cannot record it (database is locked)")
            && err.contains("left in place")
            && err.contains("1 file(s) archived before it"),
        "{err}"
    );
    assert_eq!(std::fs::read_to_string(root.join("b.md")).unwrap(), "# B\n");
    assert!(copies_of(&archive, "b.md", "# B\n").is_empty());
    assert!(root.join("c.md").is_file(), "the archive stopped at b.md");
    let rows = s.md_files(None).unwrap();
    assert_eq!(
        rows.iter().map(|r| r.path.as_str()).collect::<Vec<_>>(),
        ["a.md"]
    );
    assert!(!root.join("a.md").exists());

    s.connection().execute_batch("DROP TRIGGER no_b").unwrap();
    let again = mdarchive::scan(&s, root, &[]).unwrap();
    assert_eq!(
        again.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(),
        ["b.md", "c.md"]
    );
    archive_found(&mut s, root, &archive, &again);
    assert!(!root.join("b.md").exists() && !root.join("c.md").exists());
    assert_eq!(s.md_files(Some(MdStatus::Pending)).unwrap().len(), 3);
}

#[test]
fn a_file_changed_since_the_scan_or_whose_copy_cannot_be_written_stays_in_place() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    write(root, "notes.md", "# Notes\n");
    let (mut s, archive) = in_memory(root);
    let found = mdarchive::scan(&s, root, &[]).unwrap();

    write(root, "notes.md", "# Notes\n\n- edited since the scan\n");
    let err = mdarchive::archive(&mut s, root, &archive, &found)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("notes.md: it changed since the scan; left in place"),
        "{err}"
    );
    assert!(
        std::fs::read_to_string(root.join("notes.md"))
            .unwrap()
            .contains("edited")
    );
    assert!(copies_of(&archive, "notes.md", "# Notes\n").is_empty());
    assert!(s.md_files(None).unwrap().is_empty());

    // A file where the folder of its copies goes: no copy is written.
    write(root, "notes.md", "# Notes\n");
    let top = archive.join(&found[0].sha256[..12]);
    std::fs::create_dir_all(&archive).unwrap();
    std::fs::write(&top, "").unwrap();
    let err = mdarchive::archive(&mut s, root, &archive, &found)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("notes.md: cannot write its copy in the archive"),
        "{err}"
    );
    assert!(root.join("notes.md").is_file() && top.is_file());
    assert!(s.md_files(None).unwrap().is_empty());
}

/// Makes removing `path` fail: on Windows a handle that does not share
/// deletion, on Unix a read-only folder (`None` where that does not
/// stop it, as for root). Undone when the guard drops.
struct Unremovable {
    #[cfg(windows)]
    _held: std::fs::File,
    #[cfg(unix)]
    folder: std::path::PathBuf,
}

impl Unremovable {
    fn new(path: &Path) -> Option<Self> {
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            const FILE_SHARE_READ: u32 = 1;
            let held = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ)
                .open(path)
                .unwrap();
            Some(Self { _held: held })
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let folder = path.parent().unwrap().to_path_buf();
            std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o555)).unwrap();
            let guard = Self { folder };
            let probe = guard.folder.join("probe");
            if std::fs::write(&probe, "").is_ok() {
                let _ = std::fs::remove_file(probe);
                eprintln!("skipped: a read-only folder does not stop this user");
                return None;
            }
            Some(guard)
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = path;
            None
        }
    }
}

#[cfg(unix)]
impl Drop for Unremovable {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&self.folder, std::fs::Permissions::from_mode(0o755));
    }
}

#[test]
fn a_file_that_cannot_be_removed_stays_with_nothing_recorded() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    write(root, "docs/notes.md", "# Notes\n");
    let (mut s, archive) = in_memory(root);
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    let Some(held) = Unremovable::new(&root.join("docs/notes.md")) else {
        return;
    };
    let err = mdarchive::archive(&mut s, root, &archive, &found)
        .unwrap_err()
        .to_string();
    drop(held);
    assert!(
        err.contains("docs/notes.md: cannot remove it from the worktree")
            && err.contains("left in place"),
        "{err}"
    );
    assert!(root.join("docs/notes.md").is_file());
    assert!(copies_of(&archive, "docs/notes.md", "# Notes\n").is_empty());
    assert!(s.md_files(None).unwrap().is_empty());
}

/// #415: `nomd verify` compares the rows with the archive: a copy gone,
/// a copy changed, a file with no row. Only the archive's layout is
/// looked into.
#[test]
fn verify_compares_the_inventory_with_the_archive() {
    common::out_of_git_env!();
    use nomd_core::verify::{Severity, VerifyOptions};
    let full = VerifyOptions {
        full: true,
        fix: false,
    };
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    write(root, "a.md", "# A\n");
    write(root, "b.md", "# B\n");
    write(root, "docs/c.md", "# C\n");
    let db = tempfile::tempdir().unwrap();
    let mut s = open(&db.path().join("state.db"));
    let archive = s.md_archive_dir().unwrap();
    let rows = archive_all(&mut s, root, &archive);
    let md = |s: &mut Store| -> Vec<String> {
        s.verify(None, full)
            .unwrap()
            .into_iter()
            .filter(|f| f.check == "md archive")
            .inspect(|f| assert_eq!(f.severity, Severity::Warning))
            .map(|f| f.message)
            .collect()
    };
    write(&archive, "README.txt", "not of the layout\n");
    assert_eq!(md(&mut s), Vec::<String>::new());

    let id = |p: &str| rows.iter().find(|r| r.path == p).unwrap().id;
    std::fs::remove_file(copy_of(&archive, "a.md", "# A\n")).unwrap();
    std::fs::write(copy_of(&archive, "b.md", "# B\n"), "# B, edited\n").unwrap();
    write(
        &archive,
        "0123456789ab/0123456789abcdef/docs/lost.md",
        "# Lost\n",
    );
    let found = md(&mut s);
    assert_eq!(found.len(), 3, "{found:?}");
    assert!(
        found[0].contains("copy is gone")
            && found[0].ends_with(&format!("md #{} a.md", id("a.md"))),
        "{}",
        found[0]
    );
    assert!(
        found[1].contains("no longer match")
            && found[1].ends_with(&format!("md #{} b.md", id("b.md"))),
        "{}",
        found[1]
    );
    assert!(
        found[2].contains("no row")
            && found[2].contains("0123456789ab/0123456789abcdef/docs/lost.md"),
        "{}",
        found[2]
    );
    assert!(!found.iter().any(|m| m.contains("c.md")), "{found:?}");
}

/// Makes reading `path`, a file, fail: on Windows a handle that shares
/// nothing, on Unix no permission (`None` where that does not stop this
/// user, as for root). Undone when the guard drops.
struct Unreadable {
    #[cfg(windows)]
    _held: std::fs::File,
    #[cfg(unix)]
    path: std::path::PathBuf,
}

impl Unreadable {
    fn new(path: &Path) -> Option<Self> {
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let held = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(0)
                .open(path)
                .unwrap();
            Some(Self { _held: held })
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o000)).unwrap();
            let guard = Self {
                path: path.to_path_buf(),
            };
            if std::fs::File::open(path).is_ok() {
                eprintln!("skipped: no permission does not stop this user");
                return None;
            }
            Some(guard)
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = path;
            None
        }
    }
}

#[cfg(unix)]
impl Drop for Unreadable {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&self.path, std::fs::Permissions::from_mode(0o755));
    }
}

fn is_unread(f: &Found) -> bool {
    f.sha256.is_empty()
        && matches!(&f.action, Action::Keep(why) if why.starts_with("cannot read it ("))
}

/// #851: a file that cannot be read stays with the reason, and the others
/// are inventoried and archived; before, the scan stopped with an error that
/// did not name it. What `--exclude` names says so, readable or not.
#[test]
fn a_file_that_cannot_be_read_stays_and_the_others_go_on() {
    common::out_of_git_env!();
    for in_git in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        if in_git {
            git(root, &["init", "-q"]);
        } else if skipped_in_git(root) {
            continue;
        }
        for p in ["a.md", "docs/g.md", "z.md"] {
            write(root, p, &format!("# {p}\n"));
        }
        let Some(held) = Unreadable::new(&root.join("docs/g.md")) else {
            return;
        };
        let mut s = Store::open_in_memory(Actor::default()).unwrap();
        let db = tempfile::tempdir().unwrap();
        let found = mdarchive::scan(&s, root, &[]).unwrap();
        assert_eq!(found.len(), 3, "{found:?}");
        assert!(is_unread(file_at(&found, "docs/g.md")), "{found:?}");
        let excluded = mdarchive::scan(&s, root, &["docs/**".to_owned()]).unwrap();
        assert_eq!(
            file_at(&excluded, "docs/g.md").action,
            Action::Keep("--exclude".into())
        );

        let rows = archive_found(&mut s, root, db.path(), &found);
        assert_eq!(
            rows.iter().map(|r| r.path.as_str()).collect::<Vec<_>>(),
            ["a.md", "z.md"]
        );
        drop(held);
        // Readable again, the next scan takes it.
        let again = mdarchive::scan(&s, root, &[]).unwrap();
        assert_eq!(file_at(&again, "docs/g.md").action, Action::Archive);
    }
}

/// #851: the same for a file of Claude Code's auto memory.
#[test]
fn a_memory_file_that_cannot_be_read_does_not_stop_the_others() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let config = tempfile::tempdir().unwrap();
    let key: String = root
        .to_string_lossy()
        .encode_utf16()
        .map(|u| match u8::try_from(u) {
            Ok(b) if b.is_ascii_alphanumeric() => char::from(b),
            _ => '-',
        })
        .collect();
    let memory = config.path().join("projects").join(&key).join("memory");
    write(&memory, "MEMORY.md", "# Memory\n");
    write(&memory, "rules.md", "# Rules\n");
    let Some(_held) = Unreadable::new(&memory.join("MEMORY.md")) else {
        return;
    };
    let s = Store::open_in_memory(Actor::default()).unwrap();
    let mut found = Vec::new();
    mdarchive::scan_memory(&s, config.path(), root, &[], &mut found).unwrap();
    let at = |name: &str| file_at(&found, &format!("~/.claude/projects/{key}/memory/{name}"));
    assert!(is_unread(at("MEMORY.md")) && at("MEMORY.md").memory.is_some());
    assert_eq!(at("rules.md").action, Action::Archive);
}

/// #851, and in git #881: a folder that cannot be listed and a file whose
/// name is not Unicode, tracked or not, stand in the inventory with the reason.
#[cfg(unix)]
#[test]
fn a_folder_that_cannot_be_listed_and_a_name_not_unicode_are_said() {
    use std::os::unix::ffi::OsStrExt;
    common::out_of_git_env!();
    for in_git in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        if in_git {
            git(root, &["init", "-q"]);
        } else if skipped_in_git(root) {
            continue;
        }
        write(root, "a.md", "# A\n");
        write(root, "shut/b.md", "# B\n");
        let s = Store::open_in_memory(Actor::default()).unwrap();
        let name = std::ffi::OsStr::from_bytes(b"caf\xe9.md");
        // Some file systems (macOS) refuse such a name.
        if std::fs::write(root.join(name), "# C\n").is_ok() {
            let found = mdarchive::scan(&s, root, &[]).unwrap();
            assert_eq!(found.len(), 3, "{found:?}");
            let is_odd = |found: &[Found]| {
                let odd = file_at(found, "caf\u{fffd}.md");
                matches!(&odd.action, Action::Keep(why) if why.contains("not valid Unicode"))
            };
            assert!(is_odd(&found), "{found:?}");
            if in_git {
                git(root, &["add", "-A", "--", ":!shut"]);
                let found = mdarchive::scan(&s, root, &[]).unwrap();
                assert!(is_odd(&found), "{found:?}");
            }
        }
        let Some(_shut) = Unreadable::new(&root.join("shut")) else {
            return;
        };
        let found = mdarchive::scan(&s, root, &[]).unwrap();
        assert_eq!(file_at(&found, "a.md").action, Action::Archive);
        let shut = file_at(&found, "shut/");
        assert!(
            matches!(&shut.action, Action::Keep(why) if why.starts_with("cannot list this folder (")),
            "{shut:?}"
        );
    }
}

/// #851: a folder that stays by rule, or by `--exclude`, and cannot be listed
/// says both: the files in it are not in the inventory.
#[cfg(unix)]
#[test]
fn a_kept_folder_that_cannot_be_listed_says_so_too() {
    common::out_of_git_env!();
    for in_git in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        if in_git {
            git(root, &["init", "-q"]);
        } else if skipped_in_git(root) {
            continue;
        }
        write(root, ".claude/skills/x/SKILL.md", "# X\n");
        write(root, "shut/b.md", "# B\n");
        let Some(_skills) = Unreadable::new(&root.join(".claude/skills")) else {
            return;
        };
        let _shut = Unreadable::new(&root.join("shut")).unwrap();
        let s = Store::open_in_memory(Actor::default()).unwrap();
        let found = mdarchive::scan(&s, root, &["shut/**".to_owned()]).unwrap();
        for (path, kept) in [
            (".claude/skills/", "Claude Code configuration"),
            ("shut/", "--exclude"),
        ] {
            let folder = file_at(&found, path);
            let start = format!("{kept}; cannot list this folder (");
            assert!(
                matches!(&folder.action, Action::Keep(why) if why.starts_with(&start)),
                "{folder:?}"
            );
        }
    }
}

/// #881: a folder whose name is not UTF-8 is in the inventory with U+FFFD,
/// and does not hide who names a file of a folder really named so.
#[cfg(unix)]
#[test]
fn a_folder_not_unicode_does_not_hide_a_reference_to_the_real_one() {
    use std::os::unix::ffi::OsStrExt;
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    let odd = root.join(std::ffi::OsStr::from_bytes(b"caf\xe9"));
    // Some file systems (macOS) refuse such a name.
    if std::fs::create_dir(&odd).is_err() {
        return;
    }
    std::fs::write(odd.join("a.md"), "# Odd\n").unwrap();
    let real = "sub/caf\u{fffd}/a.md";
    write(root, real, "# Real\n");
    write(root, "run.sh", "cat caf\u{fffd}/a.md\n");
    git(root, &["add", "-A"]);
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    assert_eq!(found.len(), 2, "{found:?}");
    let refs = nomd_core::mdrefs::of_scan(root, &found).unwrap();
    assert_eq!(refs.keys().collect::<Vec<_>>(), [real]);
    assert_eq!(refs[real][0].from, "run.sh");

    // Archived, the inventory still says so.
    let db = tempfile::tempdir().unwrap();
    let rows = archive_found(&mut s, root, db.path(), &found);
    let refs = nomd_core::mdrefs::of_inventory(root, &rows).unwrap();
    assert_eq!(refs.keys().collect::<Vec<_>>(), [real]);
}

/// #851, #881: outside Windows a `\` is a character of the name. The file is
/// read, archived and put back as itself, not as the one of a folder.
#[cfg(unix)]
#[test]
fn a_backslash_in_a_name_is_not_a_folder() {
    common::out_of_git_env!();
    for in_git in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        if in_git {
            git(root, &["init", "-q"]);
        } else if skipped_in_git(root) {
            continue;
        }
        write(root, "a/b.md", "# In the folder\n");
        write(root, r"a\b.md", "# Backslash\n");
        write(root, r"c\d.md", "# Alone\n");
        write(root, "run.sh", "cat 'a\\b.md'\ncat a/b.md\n");
        if in_git {
            git(root, &["add", "-A"]);
        }
        let mut s = Store::open_in_memory(Actor::default()).unwrap();
        let db = tempfile::tempdir().unwrap();
        let found = mdarchive::scan(&s, root, &[]).unwrap();
        assert_eq!(found.len(), 3, "{found:?}");
        for (path, text) in [
            ("a/b.md", "# In the folder\n"),
            (r"a\b.md", "# Backslash\n"),
            (r"c\d.md", "# Alone\n"),
        ] {
            let file = file_at(&found, path);
            assert_eq!(file.action, Action::Archive, "{file:?}");
            assert_eq!(file.sha256, sha256_hex(text.as_bytes()), "{file:?}");
        }
        // The script that reads it is listed with it, and with `a/b.md`,
        // which the same text names where `\` is a separator.
        if in_git {
            let refs = nomd_core::mdrefs::of_scan(root, &found).unwrap();
            let lines = |path: &str| -> Vec<usize> {
                refs.get(path)
                    .map(|of| of.iter().map(|m| m.line).collect())
                    .unwrap_or_default()
            };
            assert_eq!(lines(r"a\b.md"), [1], "{refs:?}");
            assert_eq!(lines("a/b.md"), [1, 2], "{refs:?}");
        }
        let rows = archive_found(&mut s, root, db.path(), &found);
        assert_eq!(rows.len(), 3, "{rows:?}");
        assert!(!root.join(r"a\b.md").exists());
        for row in &rows {
            s.md_restore(root, db.path(), row.id, None).unwrap();
        }
        let back = std::fs::read_to_string(root.join(r"a\b.md")).unwrap();
        assert_eq!(back, "# Backslash\n");
    }
}

/// #853: with the database at the root of the worktree, the archive is
/// `archive/`, which may be a folder of the project too: only the copies
/// nomd made in it are left out of the inventory.
#[test]
fn the_projects_own_archive_folder_is_in_the_inventory_with_the_database_at_the_root() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(root, "notes.md", "# Notes\n");
    write(root, "archive/old.md", "# Old\n");
    write(root, "archive/2025/plan.md", "# Plan\n");
    let mut s = open(&root.join("state.db"));
    let archive_dir = s.md_archive_dir().unwrap();
    // Both as the disk has them: macOS's temporary folder is behind a link.
    assert_eq!(
        archive_dir.canonicalize().unwrap(),
        root.join("archive").canonicalize().unwrap()
    );
    let paths = |found: &[Found]| {
        let mut p: Vec<String> = found.iter().map(|f| f.path.clone()).collect();
        p.sort();
        p
    };

    let keep = ["archive/**".to_owned()];
    let found = mdarchive::scan(&s, root, &keep).unwrap();
    let all = ["archive/2025/plan.md", "archive/old.md", "notes.md"];
    assert_eq!(paths(&found), all);
    mdarchive::archive(&mut s, root, &archive_dir, &found).unwrap();
    assert!(!root.join("notes.md").exists());

    // The copy of notes.md is in there now, and is not listed.
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    assert_eq!(paths(&found), all[..2]);
    assert!(found.iter().all(|f| f.action == Action::Archive));

    // The project's go too, beside the copies.
    mdarchive::archive(&mut s, root, &archive_dir, &found).unwrap();
    assert!(!root.join("archive/old.md").exists());
    assert!(mdarchive::scan(&s, root, &[]).unwrap().is_empty());

    // The archive's folder as the worktree: the copies are left out too.
    write(root, "archive/new.md", "# New\n");
    let found = mdarchive::scan(&s, &archive_dir, &[]).unwrap();
    assert_eq!(paths(&found), ["new.md"]);
}

/// #853: a folder of the project's `archive/` named as nomd names those of its
/// copies, 12 hex digits, is in the inventory too, and `nomd verify` does not
/// take its files for copies left without a row. The copies are left out:
/// recorded or not, and in the layout from before #474.
#[test]
fn a_folder_of_the_project_named_as_one_of_copies_is_in_the_inventory() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let own = [
        "archive/20250101abcd/deep/plan.md",
        "archive/20250101abcd/plan.md",
    ];
    write(root, own[0], "# Deep\n");
    write(root, own[1], "# Plan\n");
    // Named as the folder of a copy, but a file.
    write(root, "archive/20250101abcd/0123456789abcdef", "data\n");
    write(root, "notes.md", "# Notes\n");
    let mut s = open(&root.join("state.db"));
    let archive_dir = s.md_archive_dir().unwrap();
    let keep = ["archive/**".to_owned()];
    let found = mdarchive::scan(&s, root, &keep).unwrap();
    assert_eq!(found.len(), 3, "{found:?}");
    mdarchive::archive(&mut s, root, &archive_dir, &found).unwrap();
    // Copies no row points to, as an archive that stopped leaves them.
    let top = |text: &str| sha256_hex(text.as_bytes())[..12].to_owned();
    let left = format!("{}/0123456789abcdef/left.md", top("# Left\n"));
    let old = format!("{}/docs/old.md", top("# Old\n"));
    write(root, &format!("archive/{left}"), "# Left\n");
    write(root, &format!("archive/{old}"), "# Old\n");

    let found = mdarchive::scan(&s, root, &[]).unwrap();
    let mut paths: Vec<&str> = found.iter().map(|f| f.path.as_str()).collect();
    paths.sort_unstable();
    assert_eq!(paths, own);
    assert!(found.iter().all(|f| f.action == Action::Archive));

    let full = nomd_core::verify::VerifyOptions {
        full: true,
        ..Default::default()
    };
    let report = format!("{:?}", s.verify(None, full).unwrap());
    assert!(report.contains(&left) && report.contains(&old), "{report}");
    assert!(!report.contains("20250101abcd"), "{report}");

    // A copy its row records stays out, whatever its folder and content.
    let row = s.md_files(None).unwrap().remove(0);
    drop(s);
    let old_row = "20250101abcd/plan.md";
    rusqlite::Connection::open(root.join("state.db"))
        .unwrap()
        .execute(
            "UPDATE md_files SET archive_path = ?1 WHERE id = ?2",
            rusqlite::params![old_row, row.id],
        )
        .unwrap();
    let s = open(&root.join("state.db"));
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    let paths: Vec<&str> = found.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, own[..1]);
}

/// #853: a FIFO in the archive, which nothing writes to, is not opened: `nomd
/// verify` ends, whether no row points to it or one does, and so do reading
/// and putting back the copy it took the place of. In a thread of its own: one
/// that waits on the FIFO fails the test instead of holding the suite.
#[cfg(unix)]
#[test]
fn a_fifo_in_the_archive_is_not_waited_on() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let (said, wait) = std::sync::mpsc::channel();
    let work = std::thread::spawn(move || {
        let fifo = |path: &Path| {
            let out = common::command("mkfifo").arg(path).output().unwrap();
            assert!(out.status.success(), "mkfifo: {out:?}");
        };
        write(&root, "notes.md", "# Notes\n");
        let mut s = open(&root.join("state.db"));
        let archive = s.md_archive_dir().unwrap();
        let row = archive_all(&mut s, &root, &archive).remove(0);
        std::fs::create_dir_all(archive.join("20250101abcd")).unwrap();
        fifo(&archive.join("20250101abcd/pipe.md"));
        // Nor is one a copy by its name, or by that of its folder.
        fifo(&archive.join("20250101abcd/0123456789abcdef"));
        std::fs::create_dir_all(archive.join("20250101abcd/fedcba9876543210")).unwrap();
        fifo(&archive.join("20250101abcd/fedcba9876543210/pipe.md"));
        let full = nomd_core::verify::VerifyOptions {
            full: true,
            ..Default::default()
        };
        let report = format!("{:?}", s.verify(None, full).unwrap());
        assert!(!report.contains("md archive"), "{report}");

        let copy = archive.join(&row.archive_path);
        std::fs::remove_file(&copy).unwrap();
        fifo(&copy);
        let report = format!("{:?}", s.verify(None, full).unwrap());
        assert!(report.contains("not a regular file"), "{report}");
        let part = s.md_part(&archive, row.id, 1).unwrap_err().to_string();
        assert!(part.contains("not a regular file"), "{part}");
        let back = restore_refused(&mut s, &root, &archive, row.id);
        assert!(back.contains("not a regular file"), "{back}");
        said.send(()).unwrap();
    });
    // Disconnected: the thread panicked, and `join` says it.
    if wait.recv_timeout(Duration::from_secs(60)) == Err(std::sync::mpsc::RecvTimeoutError::Timeout)
    {
        panic!("still waiting on a FIFO after 60 s");
    }
    work.join().unwrap();
}

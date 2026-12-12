use std::path::Path;
use std::process::Command;

use nomd_core::mdarchive::{self, Action, PART_CHARS, split_parts};
use nomd_core::{Actor, Store};

/// A long document: sections with paragraphs of numbered sentences, a
/// list, a code block with blank lines inside.
fn document() -> String {
    let mut doc = String::from("# Project notes\n\nIntro sentence one. Intro sentence two.\n\n");
    let mut n = 0;
    for section in 1..=6 {
        doc.push_str(&format!("## Section {section}\n\n"));
        for _ in 0..4 {
            let mut para = String::new();
            for _ in 0..12 {
                n += 1;
                para.push_str(&format!(
                    "Sentence {n} says something about the parser and the queue. "
                ));
            }
            doc.push_str(para.trim_end());
            doc.push_str("\n\n");
        }
        doc.push_str("- first item of the list\n- second item of the list\n\n");
        doc.push_str("```rust\nfn main() {\n\n    println!(\"hi\");\n}\n```\n\n");
    }
    doc
}

#[test]
fn parts_join_back_to_the_file_and_never_cut_a_sentence() {
    let doc = document();
    let parts = split_parts(&doc, 1500);
    assert!(parts.len() > 5, "{}", parts.len());
    let joined: String = parts.iter().map(|p| p.text.as_str()).collect();
    assert_eq!(joined, doc);
    // Every sentence whole in one part.
    for n in 1..=288 {
        let s = format!("Sentence {n} says something about the parser and the queue.");
        assert!(
            parts.iter().any(|p| p.text.contains(&s)),
            "sentence {n} was cut"
        );
    }
    for p in &parts {
        // The code block whole, and no part ends on a heading.
        assert_eq!(p.text.matches("```").count() % 2, 0, "{}", p.text);
        let last = p.text.trim_end().lines().last().unwrap();
        assert!(!last.starts_with('#'), "ends on a heading: {last}");
        assert!(p.text.chars().count() <= 1500 + 200, "{}", p.text.len());
    }
    // Line numbers follow each other, and the headings in force are said.
    for w in parts.windows(2) {
        assert!(w[1].first_line > w[0].last_line);
    }
    assert!(
        parts
            .iter()
            .skip(1)
            .any(|p| p.under.first().is_some_and(|h| h == "# Project notes"))
    );
}

#[test]
fn an_oversized_paragraph_breaks_after_a_sentence_and_a_long_sentence_stays_whole() {
    let mut para = String::new();
    for n in 1..=40 {
        para.push_str(&format!(
            "This is sentence number {n} of one long paragraph. "
        ));
    }
    let long = format!("{} end.", "word ".repeat(150));
    para.push_str(&long);
    para.push('\n');
    let parts = split_parts(&para, 300);
    assert!(parts.len() > 3);
    assert_eq!(
        parts.iter().map(|p| p.text.as_str()).collect::<String>(),
        para
    );
    for p in &parts[..parts.len() - 1] {
        assert!(
            p.text.trim_end().ends_with('.'),
            "cut mid-sentence: {:?}",
            p.text
        );
    }
    assert!(
        parts.iter().any(|p| p.text.contains(long.trim())),
        "the long sentence whole"
    );
    // A file shorter than a part is one part.
    assert_eq!(split_parts("# T\n\nshort.\n", PART_CHARS).len(), 1);
}

/// A block far past the limit with no sentence end is cut just past a
/// space, and that space may take more than one byte: a wide table with
/// NBSP in the numbers, Chinese or Japanese text with U+3000 (#272). With
/// no space at all, the cut falls between characters.
#[test]
fn a_hard_cut_keeps_a_multibyte_space_and_character_whole() {
    for space in ['\u{a0}', '\u{202f}', '\u{3000}'] {
        let words: String = (0..4000).map(|n| format!("palavra{n}{space}")).collect();
        let cjk = format!("これは長い段落です{space}").repeat(3000);
        for text in [words, cjk] {
            for max in [300, 1500, PART_CHARS] {
                let parts = split_parts(&text, max);
                assert!(parts.len() > 1, "{space:?} {max}");
                let joined: String = parts.iter().map(|p| p.text.as_str()).collect();
                assert_eq!(joined, text, "{space:?} {max}");
                for p in &parts[..parts.len() - 1] {
                    assert!(p.text.ends_with(space), "{space:?} {max}: {:?}", p.text);
                    assert!(p.text.chars().count() <= max, "{space:?} {max}");
                }
            }
        }
    }
    let unspaced = "漢字".repeat(15_000);
    let parts = split_parts(&unspaced, 1500);
    assert_eq!(
        parts.iter().map(|p| p.text.as_str()).collect::<String>(),
        unspaced
    );
    let (last, cut) = parts.split_last().unwrap();
    assert!(cut.iter().all(|p| p.text.chars().count() == 1500));
    assert!(last.text.chars().count() <= 1500 * 4);
}

fn git(dir: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap()
        .status
        .success();
    assert!(ok, "git {args:?}");
}

fn write(root: &Path, path: &str, text: &str) {
    let p = root.join(path);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

#[test]
fn inventory_archive_read_convert_and_put_back() {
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

    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let archive = root.join(".git").join("nomd").join("archive");
    let found = mdarchive::scan(&s, root, &["docs/guide.md".to_owned()]).unwrap();
    let action = |p: &str| {
        found
            .iter()
            .find(|f| f.path == p)
            .map(|f| f.action.clone())
            .unwrap_or_else(|| panic!("{p} not found"))
    };
    assert_eq!(action("CLAUDE.md"), Action::Archive);
    assert_eq!(action("docs/copy.md"), Action::Archive);
    assert_eq!(
        action("docs/notes.md"),
        Action::Duplicate("docs/copy.md".into())
    );
    // By content, not by name: a README goes too, the agent judges it.
    assert_eq!(action("README.md"), Action::Archive);
    assert!(matches!(
        action(".claude/skills/x/SKILL.md"),
        Action::Keep(_)
    ));
    assert_eq!(action("docs/guide.md"), Action::Keep("--exclude".into()));
    assert!(
        found.iter().all(|f| f.path != "ignored.md"),
        "ignored by git"
    );
    let notes = found.iter().find(|f| f.path == "docs/notes.md").unwrap();
    assert_eq!(notes.sha256.len(), 64);
    assert!(notes.parts > 1);

    let rows = mdarchive::archive(&mut s, root, &archive, &found).unwrap();
    assert_eq!(rows.len(), 4);
    assert!(!root.join("CLAUDE.md").exists() && !root.join("README.md").exists());
    assert!(root.join(".claude/skills/x/SKILL.md").exists());
    let claude = rows.iter().find(|r| r.path == "CLAUDE.md").unwrap();
    assert!(archive.join(&claude.archive_path).is_file());
    let copy = rows.iter().find(|r| r.path == "docs/copy.md").unwrap();
    let dup = rows.iter().find(|r| r.path == "docs/notes.md").unwrap();
    assert_eq!(
        (dup.status.as_str(), dup.duplicate_of),
        ("converted", Some(copy.id))
    );

    // The start says what waits.
    let line = s.md_pending_line().unwrap().unwrap();
    assert!(line.starts_with("3 markdown file(s)"), "{line}");
    assert!(
        line.contains(&format!("md #{} CLAUDE.md (1 part)", claude.id)),
        "{line}"
    );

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

    // Put back: documentation for people. A later scan keeps it.
    assert_eq!(
        s.md_restore(root, &archive, claude.id, Some("kept"))
            .unwrap(),
        "CLAUDE.md"
    );
    assert!(root.join("CLAUDE.md").is_file());
    let readme = rows.iter().find(|r| r.path == "README.md").unwrap();
    s.md_part(&archive, readme.id, 1).unwrap();
    s.md_restore(root, &archive, readme.id, Some("for people"))
        .unwrap();
    assert!(s.md_pending_line().unwrap().is_none());
    let again = mdarchive::scan(&s, root, &[]).unwrap();
    let c = again.iter().find(|f| f.path == "CLAUDE.md").unwrap();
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

/// #274: a file put back stays at the next scan even when an older row
/// has its content (the copy it was a duplicate of, or the same content
/// archived before from another path). Only the path put back stays: a
/// new copy elsewhere is still a duplicate.
#[test]
fn a_duplicate_put_back_stays_and_a_new_copy_elsewhere_does_not() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    let text = "# Rules\n\n- Run the tests before a commit.\n";
    write(root, "AGENTS.md", text);
    write(root, "CLAUDE.md", text);

    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let archive = root.join(".git").join("nomd").join("archive");
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    let rows = mdarchive::archive(&mut s, root, &archive, &found).unwrap();
    let row = |p: &str| rows.iter().find(|r| r.path == p).unwrap().clone();
    let (agents, claude) = (row("AGENTS.md"), row("CLAUDE.md"));
    assert_eq!(agents.status, "pending");
    assert_eq!(claude.duplicate_of, Some(agents.id));

    // The duplicate goes back; the first copy stays archived.
    s.md_restore(root, &archive, claude.id, None).unwrap();
    write(root, "app/CLAUDE.md", text);
    let again = mdarchive::scan(&s, root, &[]).unwrap();
    let action = |p: &str| again.iter().find(|f| f.path == p).unwrap().action.clone();
    assert_eq!(
        action("CLAUDE.md"),
        Action::Keep(format!("put back before (md #{})", claude.id))
    );
    assert_eq!(
        action("app/CLAUDE.md"),
        Action::Duplicate(format!("md #{}", agents.id))
    );
    let rows = mdarchive::archive(&mut s, root, &archive, &again).unwrap();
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

#[test]
fn the_conversion_goes_agent_files_first_then_by_category() {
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

    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let archive = root.join(".git").join("nomd").join("archive");
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    let rows = mdarchive::archive(&mut s, root, &archive, &found).unwrap();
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

/// #275: a byte order mark at the start of a file hides its first heading
/// neither from the skim nor from what the parts fall under; the archived
/// copy keeps it, and so does the file put back.
#[test]
fn a_byte_order_mark_hides_no_heading_and_the_archive_keeps_it() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    let text = format!("\u{feff}{}", document());
    write(root, "notes.md", &text);

    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let archive = root.join(".git").join("nomd").join("archive");
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    let rows = mdarchive::archive(&mut s, root, &archive, &found).unwrap();
    let f = &rows[0];
    assert_eq!(f.parts, split_parts(&document(), PART_CHARS).len() as i64);
    assert!(f.parts > 1, "{}", f.parts);

    let skim = s.md_skim(&archive, f.id).unwrap();
    assert!(skim.contains("    1  # Project notes"), "{skim}");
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

/// A symbolic link at `link` to `target`, or `false` where this machine
/// cannot make one: Windows without the privilege (os error 1314, no
/// Developer Mode), where the test is skipped. Anywhere else a failure
/// fails the test.
fn symlink(target: &Path, link: &Path, dir: bool) -> bool {
    #[cfg(unix)]
    {
        let _ = dir;
        std::os::unix::fs::symlink(target, link)
            .unwrap_or_else(|e| panic!("symlink {}: {e}", link.display()));
        true
    }
    #[cfg(windows)]
    {
        let made = if dir {
            std::os::windows::fs::symlink_dir(target, link)
        } else {
            std::os::windows::fs::symlink_file(target, link)
        };
        match made {
            Ok(()) => true,
            Err(e) if e.raw_os_error() == Some(1314) => {
                eprintln!("skipped: this Windows cannot make a symbolic link ({e})");
                false
            }
            Err(e) => panic!("symlink {}: {e}", link.display()),
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (target, link, dir);
        false
    }
}

fn is_link(path: &Path) -> bool {
    path.symlink_metadata()
        .is_ok_and(|m| m.file_type().is_symlink())
}

#[test]
fn a_symbolic_link_is_archived_by_its_content_and_leaves_the_worktree() {
    // #273: AGENTS.md -> CLAUDE.md, the common case. The link came first
    // and was moved; from the archive it pointed to a CLAUDE.md not there
    // yet, and the archive stopped with the link gone and no row.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    write(
        root,
        "CLAUDE.md",
        "# Rules\n\n- Run the tests before a commit.\n",
    );
    if !symlink(Path::new("CLAUDE.md"), &root.join("AGENTS.md"), false) {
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

    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let archive = root.join(".git").join("nomd").join("archive");
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    let get = |p: &str| found.iter().find(|f| f.path == p).unwrap();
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
    // Replaced by the content, never written through.
    let old = archive.join(&agents.sha256[..12]).join("AGENTS.md");
    std::fs::create_dir_all(old.parent().unwrap()).unwrap();
    assert!(symlink(Path::new("CLAUDE.md"), &old, false));

    let rows = mdarchive::archive(&mut s, root, &archive, &found).unwrap();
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
            !is_link(&copy) && copy.is_file(),
            "{} archived as a file of its own",
            r.path
        );
    }
    assert!(
        outside.path().join("shared.md").is_file(),
        "what a link points to stays"
    );
    let row = |p: &str| rows.iter().find(|r| r.path == p).unwrap();
    let a = row("AGENTS.md");
    assert_eq!(a.status, "pending");
    assert_eq!(
        (
            row("CLAUDE.md").status.as_str(),
            row("CLAUDE.md").duplicate_of
        ),
        ("converted", Some(a.id))
    );
    assert!(
        s.md_part(&archive, a.id, 1)
            .unwrap()
            .contains("Run the tests")
    );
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
    assert!(!is_link(&back));
    assert_eq!(
        std::fs::read_to_string(back).unwrap(),
        "# Rules\n\n- Run the tests before a commit.\n"
    );
}

#[test]
fn a_symbolic_link_that_cannot_be_archived_stays_with_nothing_recorded() {
    // #273: whatever fails, the link is still in the worktree, and
    // nothing in the archive or in md_files.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    write(
        root,
        "CLAUDE.md",
        "# Rules\n\n- Run the tests before a commit.\n",
    );
    if !symlink(Path::new("CLAUDE.md"), &root.join("AGENTS.md"), false) {
        return;
    }
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let archive = root.join(".git").join("nomd").join("archive");
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    let copy = archive.join(&found[0].sha256[..12]).join("AGENTS.md");

    // What it points to changed since the scan.
    write(root, "CLAUDE.md", "# Rules\n\n- Something else.\n");
    let err = mdarchive::archive(&mut s, root, &archive, &found)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("AGENTS.md") && err.contains("changed since the scan"),
        "{err}"
    );
    assert!(is_link(&root.join("AGENTS.md")));
    assert!(copy.symlink_metadata().is_err());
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
    assert!(is_link(&root.join("AGENTS.md")));
    assert!(copy.symlink_metadata().is_err());
    assert!(s.md_files(None).unwrap().is_empty());
}

#[test]
fn a_restore_is_refused_where_a_symbolic_link_is_even_one_pointing_nowhere() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    write(
        root,
        "CLAUDE.md",
        "# Rules\n\n- Run the tests before a commit.\n",
    );
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let archive = root.join(".git").join("nomd").join("archive");
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    let rows = mdarchive::archive(&mut s, root, &archive, &found).unwrap();
    if !symlink(Path::new("elsewhere.md"), &root.join("CLAUDE.md"), false) {
        return;
    }
    let err = s
        .md_restore(root, &archive, rows[0].id, None)
        .unwrap_err()
        .to_string();
    assert!(err.contains("exists again"), "{err}");
    assert!(
        root.join("elsewhere.md").symlink_metadata().is_err(),
        "not written where the link points"
    );
}

#[test]
fn outside_git_a_folder_link_is_not_followed_and_a_dangling_link_is_left_out() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    if nomd_core::git::ls_files(root).is_some() {
        eprintln!("skipped: the temporary folder is inside a git worktree");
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

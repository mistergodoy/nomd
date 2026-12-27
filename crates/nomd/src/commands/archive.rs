//! `nomd md`: the project's markdown files, archived and converted.

use std::path::Path;

use anyhow::Result;
use nomd_core::mdarchive::{self, Action, Archived, EMPTY_NOTE, Found, MdStatus};
use nomd_core::{Store, mdrefs};

use crate::claude;
use crate::cli::MdCommand;
use crate::output::{out, outln};

/// `nomd md`, in the project whose root is `root`.
pub(super) fn run(store: &mut Store, command: MdCommand, root: &Path) -> Result<()> {
    let archive = store.md_archive_dir()?;
    match command {
        MdCommand::Scan { apply, exclude } => {
            scan(store, root, &archive, &exclude, apply)?;
        }
        MdCommand::Ls => {
            let files = store.md_files(None)?;
            out!("{}", mdarchive::inventory_text(&files));
            if !files.is_empty() {
                let refs = mdrefs::of_inventory(root, &files);
                out!("{}", mdrefs::text(refs.as_ref()));
            }
        }
        MdCommand::Read {
            id,
            part,
            skim,
            take_over,
        } => {
            let text = if skim {
                store.md_skim(&archive, id)?
            } else if take_over {
                store.md_take_over(&archive, id, part)?
            } else {
                store.md_part(&archive, id, part)?
            };
            out!("{text}");
        }
        MdCommand::Classify {
            id,
            category,
            summary,
        } => {
            let category = store.md_classify(id, &category, &summary)?;
            outln!("md #{id}: {category}");
        }
        MdCommand::Done { id, note, force } => {
            store.md_done(id, &note, force)?;
            outln!("md #{id}: converted");
        }
        MdCommand::Restore { id, note } => {
            let path = store.md_restore(root, &archive, id, note.as_deref())?;
            outln!("md #{id}: put back at {path}");
        }
    }
    Ok(())
}

/// `nomd md scan`: the inventory of the worktree's markdown files and of
/// Claude Code's auto memory of the project (#702), and with `apply` the
/// archive of those to convert (#133).
fn scan(
    store: &mut Store,
    root: &Path,
    archive: &Path,
    exclude: &[String],
    apply: bool,
) -> Result<()> {
    let mut found = mdarchive::scan(store, root, exclude)?;
    if let Some(config) = claude::config_dir() {
        mdarchive::scan_memory(store, &config, root, exclude, &mut found)?;
    }
    if found.is_empty() {
        outln!("(no markdown files in {})", root.display());
        return Ok(());
    }
    for line in found_lines(&found) {
        outln!("{line}");
    }
    let to_archive = || found.iter().filter(|f| f.to_archive());
    let copying = to_archive().filter(|f| f.memory.is_some()).count();
    let moving = to_archive().count() - copying;
    if moving + copying == 0 {
        outln!("\nnothing to archive.");
        return Ok(());
    }
    if to_archive().any(|f| f.link.is_some()) {
        outln!(
            "\na symbolic link (->) is archived by the content it points to: the link leaves \
             the worktree, and what it points to stays unless it is archived on its own line."
        );
    }
    if copying > 0 {
        outln!(
            "\n{copying} file(s) of Claude Code's auto memory of this project (~/.claude/projects/) \
             are copied, and stay where they are; leave them out with --exclude \"~/**\"."
        );
    }
    // Before anything moves (#701).
    let refs = mdrefs::of_scan(root, &found);
    out!("{}", mdrefs::text(refs.as_ref()));
    if !apply {
        outln!(
            "\nnothing moved yet: add --apply to move {moving} file(s){} to {}. \
             Keep one where it is with --exclude GLOB.",
            and_copies(copying),
            archive.display()
        );
        return Ok(());
    }
    let rows = mdarchive::archive(store, root, archive, &found)?;
    let pending = rows
        .iter()
        .filter(|a| a.row.status == MdStatus::Pending)
        .count();
    let moved = rows
        .iter()
        .filter(|a| a.left.is_none() && !a.row.is_memory())
        .count();
    outln!(
        "\nmoved {moved} file(s){} to {} (each checked against its checksum); {pending} to convert.\n\
         The next session is told and converts them, reading each in parts; `nomd md ls` \
         follows it. Tracked files now show as deleted in `git status`: commit that once \
         converted; `nomd md restore ID` puts one back.",
        and_copies(copying),
        archive.display()
    );
    let changed = changed_since_scan(&found, &rows);
    if !changed.is_empty() {
        outln!("\nnot as the scan said (the database changed meanwhile):");
        for line in changed {
            outln!("  {line}");
        }
    }
    Ok(())
}

/// The files found, one line each after the heading: its lines, its parts, its
/// checksum and what is done with it.
fn found_lines(found: &[Found]) -> Vec<String> {
    let shown: Vec<String> = found
        .iter()
        .map(|f| match &f.link {
            Some(to) => format!("{} -> {to}", f.path),
            None => f.path.clone(),
        })
        .collect();
    let width = shown.iter().map(String::len).max().unwrap_or(4).max(4);
    let mut out = vec![format!(
        "{:<width$}  {:>6}  {:>5}  {:<12}  action",
        "path", "lines", "parts", "sha256"
    )];
    for (f, path) in found.iter().zip(&shown) {
        let action = match &f.action {
            Action::Archive => "archive, to convert".to_owned(),
            Action::Duplicate(of) => format!("archive, duplicate of {of}"),
            Action::Empty => "archive, empty: nothing to convert".to_owned(),
            Action::Keep(why) => format!("keep: {why}"),
        };
        let copy = if f.memory.is_some() && f.to_archive() {
            " (a copy)"
        } else {
            ""
        };
        // Not read (#851): nothing is known of its content.
        let (lines, parts, sha256) = match f.sha256.get(..12) {
            Some(sha256) => (f.lines.to_string(), f.parts.to_string(), sha256),
            None => ("-".to_owned(), "-".to_owned(), "-"),
        };
        out.push(format!(
            "{path:<width$}  {lines:>6}  {parts:>5}  {sha256:<12}  {action}{copy}"
        ));
    }
    out
}

/// ` and copy N` for the auto memory (#702), or nothing.
fn and_copies(copying: usize) -> String {
    match copying {
        0 => String::new(),
        n => format!(" and copy {n}"),
    }
}

/// The files archived otherwise than the scan said (#474), one line each: each
/// row is decided again as it is written (a duplicate of another row, or to
/// convert), and a file may be put back meanwhile, by its row or by another of
/// its path and content, and left in the worktree. `rows` are what `archive`
/// returned, each as it stood under the database's lock, in the order of the
/// files of `found` it archived.
fn changed_since_scan(found: &[Found], rows: &[Archived]) -> Vec<String> {
    let archived = found.iter().filter(|f| f.to_archive());
    let id_of = |path: &str| rows.iter().find(|a| a.row.path == path).map(|a| a.row.id);
    let mut out = Vec::new();
    for (f, a) in archived.zip(rows) {
        let r = &a.row;
        let said = match &f.action {
            Action::Archive => "to convert".to_owned(),
            Action::Empty => "empty: nothing to convert".to_owned(),
            // A file archived before it by this scan, or a row already there.
            Action::Duplicate(of) => match id_of(of) {
                Some(id) => format!("duplicate of md #{id}"),
                None => format!("duplicate of {of}"),
            },
            Action::Keep(_) => continue,
        };
        let now = match (r.status, r.duplicate_of) {
            (MdStatus::Restored, _) => {
                "put back meanwhile (`nomd md restore`), so left in the worktree".to_owned()
            }
            (MdStatus::Converted, Some(of)) => format!("duplicate of md #{of}"),
            (MdStatus::Converted, None) if r.note.as_deref() == Some(EMPTY_NOTE) => {
                "empty: nothing to convert".to_owned()
            }
            _ => "to convert".to_owned(),
        };
        // Put back by another row of its path and content: this one stays
        // archived with its copy, the file in the worktree.
        let now = match a.left {
            Some(by) if by != r.id => {
                format!("{now}, its file left in the worktree: put back meanwhile as md #{by}")
            }
            _ => now,
        };
        if now != said {
            out.push(format!(
                "md #{} {}: {now} (the scan said {said})",
                r.id, r.path
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{changed_since_scan, found_lines};
    use nomd_core::mdarchive::{Action, Archived, EMPTY_NOTE, Found, MdFile, MdStatus};

    fn found(path: &str, action: Action) -> Found {
        Found {
            path: path.to_owned(),
            bytes: 1,
            lines: 1,
            sha256: "0".repeat(64),
            parts: 1,
            action,
            link: None,
            memory: None,
        }
    }

    fn row(id: i64, path: &str, status: MdStatus, duplicate_of: Option<i64>) -> MdFile {
        MdFile {
            id,
            path: path.to_owned(),
            sha256: "0".repeat(64),
            lines: 1,
            parts: 1,
            archive_path: String::new(),
            status,
            parts_read: Vec::new(),
            duplicate_of,
            done_at: None,
            note: (status == MdStatus::Converted && duplicate_of.is_none())
                .then(|| EMPTY_NOTE.to_owned()),
            category: None,
            summary: None,
            worktree: None,
            held_by: None,
        }
    }

    /// What the archive returned for `row`, its file taken out of the
    /// worktree, or left there, put back as `left`.
    fn out(row: MdFile, left: Option<i64>) -> Archived {
        Archived { row, left }
    }

    /// #851: a file that could not be read has no checksum, lines or parts to
    /// show, only the reason it stays.
    #[test]
    fn a_file_not_read_is_listed_with_the_reason() {
        let unread = Found {
            sha256: String::new(),
            lines: 0,
            parts: 0,
            ..found("g.md", Action::Keep("cannot read it (in use)".into()))
        };
        assert_eq!(
            found_lines(&[found("a.md", Action::Archive), unread]),
            [
                "path   lines  parts  sha256        action",
                "a.md       1      1  000000000000  archive, to convert",
                "g.md       -      -  -             keep: cannot read it (in use)",
            ]
        );
    }

    /// #474: the scan's output says which files were archived otherwise
    /// than it said, as the database stood when each row was written and
    /// its file taken out, or left in the worktree.
    #[test]
    fn the_scan_says_what_was_archived_otherwise() {
        let found = [
            found("AGENTS.md", Action::Archive),
            found("CLAUDE.md", Action::Duplicate("AGENTS.md".into())),
            found(
                ".claude/skills/x/SKILL.md",
                Action::Keep("Claude Code configuration".into()),
            ),
            found("TODO.md", Action::Empty),
            found("docs/a.md", Action::Duplicate("md #3".into())),
            found("docs/b.md", Action::Duplicate("md #3".into())),
            found("notes.md", Action::Archive),
            found("todo.md", Action::Duplicate("md #5".into())),
            found("ideas.md", Action::Archive),
        ];
        let rows = [
            out(row(10, "AGENTS.md", MdStatus::Pending, None), None),
            out(row(11, "CLAUDE.md", MdStatus::Converted, Some(10)), None),
            out(row(12, "TODO.md", MdStatus::Converted, None), None),
            // The first copy was put back meanwhile: the heir.
            out(row(13, "docs/a.md", MdStatus::Converted, Some(4)), None),
            // None left archived on its own: to convert.
            out(row(14, "docs/b.md", MdStatus::Pending, None), None),
            out(row(15, "notes.md", MdStatus::Restored, None), Some(15)),
            // Recorded by another scan too, as md #5, put back meanwhile,
            // which handed this one the conversion.
            out(row(16, "todo.md", MdStatus::Pending, None), Some(5)),
            // Recorded by another scan too, as md #6, put back before this
            // row was written: to convert, as the scan said, but left.
            out(row(17, "ideas.md", MdStatus::Pending, None), Some(6)),
        ];
        assert_eq!(
            changed_since_scan(&found, &rows),
            [
                "md #13 docs/a.md: duplicate of md #4 (the scan said duplicate of md #3)",
                "md #14 docs/b.md: to convert (the scan said duplicate of md #3)",
                "md #15 notes.md: put back meanwhile (`nomd md restore`), so left in the \
                 worktree (the scan said to convert)",
                "md #16 todo.md: to convert, its file left in the worktree: put back \
                 meanwhile as md #5 (the scan said duplicate of md #5)",
                "md #17 ideas.md: to convert, its file left in the worktree: put back \
                 meanwhile as md #6 (the scan said to convert)",
            ]
        );
    }
}

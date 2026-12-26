//! What nomd's setup of a harness leaves out of git (#649): the files it
//! writes in the project name this machine's setup, not the project's, so each
//! goes in the repository's `info/exclude`, unless git already leaves it out.
//!
//! Codex's `.codex/` goes whole; of the other harnesses' folders, which a
//! project may version, only what nomd writes: `.kimi-code/mcp.json`,
//! `.zcode/config.json`, `.opencode/plugins/nomd/`.

use std::path::{Path, PathBuf};

use anyhow::Result;
use nomd_core::git;

use crate::config_file::{read_or_empty, write_text};
use crate::output::outln;

/// [`exclude`] of `entry` in the worktree at `root`, saying what it did.
pub(crate) fn say_excluded(root: &Path, entry: &str) -> Result<()> {
    let excluded = exclude(root, entry)?;
    match &excluded {
        Excluded::Added(file) => outln!("{entry} added to {}", file.display()),
        Excluded::Overridden { file, added } => outln!(
            "note: {entry} {} {}, but a line git reads before that file (a .gitignore's, \
             such as !/{entry}) takes it back in: git shows what nomd wrote there",
            if *added {
                "was added to"
            } else {
                "is already in"
            },
            file.display()
        ),
        Excluded::Present | Excluded::NoGit => {}
    }
    if !matches!(excluded, Excluded::Overridden { .. })
        && let Ok(Some(files)) = git::list_files(root)
        && files.iter().any(|f| f.starts_with(entry))
    {
        let (files, them) = if entry.ends_with('/') {
            ("files of ", "them")
        } else {
            ("", "it")
        };
        outln!(
            "note: git has {files}{entry} in this repository: the exclude does not apply to \
             {them}, and what nomd wrote there shows as a change"
        );
    }
    Ok(())
}

/// What [`exclude`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Excluded {
    /// The line went into this file.
    Added(PathBuf),
    /// git still does not leave the entry out of the worktree, with the
    /// line in `file`: a line it reads first takes it back in (a
    /// `.gitignore`'s `!/.codex/`, which comes before `info/exclude`).
    /// `added`: the line went in now; otherwise it was already the file's
    /// last word on it ([`excludes`]), and another would change
    /// nothing.
    Overridden { file: PathBuf, added: bool },
    /// git already left it out.
    Present,
    /// Not in a git repository.
    NoGit,
}

/// `entry`, a folder of the worktree's root (`.codex/`) or a file in one
/// (`.zcode/config.json`), added to the repository's `info/exclude` (in its
/// common dir, which every worktree reads), unless git already leaves it out.
/// git itself is asked ([`git::ignored`]), so that its exclude sources are
/// read as it reads them: in its order of precedence, the last matching line
/// of each deciding, `!` taking back in what a line before it left out (a
/// `.codex/` followed by `!/.codex/` leaves nothing out), and patterns other
/// than the name (`.c*`). The line goes at the end of the file, after any line
/// there that takes the entry back in; not when the file's last word on it is
/// already that line ([`excludes`], its lines matched with or without case as
/// git matches them, `core.ignoreCase`): a `.gitignore` that takes it back in
/// would otherwise get the file one more line at each run (review of 5ccdc59).
/// Then git is asked again: a `.gitignore` comes before `info/exclude`, and
/// its `!/.codex/` still takes it back in ([`Excluded::Overridden`]).
pub(crate) fn exclude(root: &Path, entry: &str) -> Result<Excluded> {
    let Some(common) = git::common_dir(root) else {
        return Ok(Excluded::NoGit);
    };
    if git::ignored(root, entry) == Some(true) {
        return Ok(Excluded::Present);
    }
    let file = common.join("info").join("exclude");
    let mut text = read_or_empty(&file)?;
    let added = !excludes(&text, entry, git::ignore_case(root));
    if added {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(entry);
        text.push('\n');
        write_text(&file, &text)?;
    }
    Ok(match (git::ignored(root, entry) == Some(false), added) {
        (true, added) => Excluded::Overridden { file, added },
        (false, true) => Excluded::Added(file),
        (false, false) => Excluded::Present,
    })
}

/// Whether the exclude file's text `text` has the line [`exclude`] writes for
/// `entry` with no line after it that may take it back in ([`takes_back`]): a
/// line there after it of another pattern could only leave the entry out as
/// well, and a `!` of something else (`!keep.log`, review of 8739e19) leaves
/// it as it is, so the file's last word on it is that line, and the same line
/// at the end would change nothing. git ignores the spaces that end a line.
/// `ignore_case`: git matches without case ([`takes_back`]).
fn excludes(text: &str, entry: &str, ignore_case: bool) -> bool {
    let mut excludes = false;
    for line in text.lines() {
        if line.trim_end_matches(' ') == entry {
            excludes = true;
        } else if takes_back(line, entry, ignore_case) {
            excludes = false;
        }
    }
    excludes
}

/// Whether the line `line` of an exclude file is a negation (`!`) whose
/// pattern may match `entry`, as git matches a pattern of `info/exclude`
/// (gitignore(5)): a `/` at its end (folders only) or at its start (from the
/// root) changes nothing for it, `*` and `?` take no `/`, `**/` takes any
/// folders or none, and a pattern of a path under a folder left out
/// (`!.codex/hooks.json`) cannot take back what is in it. Without a case when
/// `ignore_case`, the repository's `core.ignoreCase` ([`git::ignore_case`]),
/// as git matches then; with it otherwise (review of b6794c0: under
/// `core.ignoreCase=false` a `!.CODEX/` takes nothing back, and taken to, it
/// got the line written again). A pattern with no `/` in it matches the name
/// of a file entry (`config.json`), another its path. One that is no pattern
/// nomd can read may: then the line goes in again, at worst one more.
fn takes_back(line: &str, entry: &str, ignore_case: bool) -> bool {
    let Some(pattern) = line.strip_prefix('!') else {
        return false;
    };
    let pattern = pattern.trim_end_matches(' ');
    let pattern = pattern.strip_suffix('/').unwrap_or(pattern);
    let path = entry.trim_end_matches('/');
    let path = if pattern.contains('/') {
        path
    } else {
        path.rsplit('/').next().unwrap_or(path)
    };
    let pattern = pattern.strip_prefix('/').unwrap_or(pattern);
    globset::GlobBuilder::new(pattern)
        .literal_separator(true)
        .backslash_escape(true)
        .case_insensitive(ignore_case)
        .build()
        .map_or(true, |g| g.compile_matcher().is_match(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    const CODEX: &str = ".codex/";

    /// Review of 5ccdc59 (#649): the line of the exclude is there when the
    /// file's last word on `.codex/` is that line: a pattern after it does
    /// not change that, a line that may take `.codex/` back in does. Review
    /// of 8739e19: a `!` of something else does not. Review of b6794c0: a
    /// negation of other case takes it back in only where git matches
    /// without case (`core.ignoreCase`); every other line reads the same
    /// either way.
    #[test]
    fn the_exclude_line_is_found_where_it_holds() {
        for (text, there) in [
            ("", false),
            (".codex/\n", true),
            ("*.log\n.codex/", true),
            (".codex/  \r\n*.log\r\n", true),
            (".codex/\n!/.codex/\n", false),
            (".codex/\n!/.codex/\n.codex/\n", true),
            ("/.codex/\n", false),
            ("# .codex/\n", false),
            (" .codex/\n", false),
            // Negations of something else.
            (".codex/\n!keep.log\n", true),
            (".codex/\n!*.log\n", true),
            (".codex/\n!.codex/hooks.json\n", true),
            (".codex/\n!sub/.codex/\n", true),
            (".codex/\n!.codexx\n", true),
            (".codex/\n\\!.codex\n", true),
            // Negations that may take it back in.
            (".codex/\n!.codex\n", false),
            (".codex/\n!.codex/ \n", false),
            (".codex/\n!.c*\n", false),
            (".codex/\n!*\n", false),
            (".codex/\n!*/\n", false),
            (".codex/\n!**/.codex\n", false),
            (".codex/\n![.]codex\n", false),
            (".codex/\n!.?odex\n", false),
            (".codex/\n![\n", false),
        ] {
            for ignore_case in [false, true] {
                assert_eq!(
                    excludes(text, CODEX, ignore_case),
                    there,
                    "{text:?} {ignore_case}"
                );
            }
        }
        // Of other case: by core.ignoreCase.
        for text in [
            ".codex/\n!.CODEX\n",
            ".codex/\n!.CODEX/\n",
            ".codex/\n!/.Codex/\n",
            ".codex/\n!.C*\n",
            ".codex/\n![.]CODEX\n",
        ] {
            assert!(excludes(text, CODEX, false), "{text:?}");
            assert!(!excludes(text, CODEX, true), "{text:?}");
        }
    }
}

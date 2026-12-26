//! The files git knows in a worktree: listed, searched, left out, changed and
//! renamed.

use std::path::Path;

use super::{Failed, answer, git, output, run_raw};

/// Every file of the worktree git knows or would add (tracked, and
/// untracked but not ignored), relative to its root, with forward slashes.
/// `None` outside git, or when git did not answer ([`list_files`]).
pub fn ls_files(dir: &Path) -> Option<Vec<String>> {
    list_files(dir).ok().flatten()
}

/// [`ls_files`], with `None` only outside git and [`Failed`] when git did
/// not answer (#341).
pub fn list_files(dir: &Path) -> Result<Option<Vec<String>>, Failed> {
    let Some(out) = answer(dir, &["ls-files", "-co", "--exclude-standard", "-z"])? else {
        return Ok(None);
    };
    let mut files: Vec<String> = out
        .split('\0')
        .filter(|f| !f.is_empty())
        .map(str::to_owned)
        .collect();
    files.sort();
    files.dedup();
    Ok(Some(files))
}

/// The lines of the files git tracks, as they are in the worktree at `dir`
/// (its root), with any of `texts` in them, whatever the case: path, line
/// number and text. Binary files are left out, and submodules. `None` when
/// git does not answer.
pub(crate) fn grep(dir: &Path, texts: &[&str]) -> Option<Vec<(String, usize, String)>> {
    let mut cmd = git();
    // Each option against the user's `grep.*` configuration.
    cmd.args(["grep", "-nIizF", "--no-color", "--no-column", "--full-name"])
        .arg("--no-recurse-submodules");
    for t in texts {
        cmd.args(["-e", t]);
    }
    let out = output(cmd.current_dir(dir)).ok()?;
    // 1: no line has them.
    if !out.status.success() && out.status.code() != Some(1) {
        return None;
    }
    Some(
        out.stdout
            .split(|b| *b == b'\n')
            .filter_map(|l| {
                let (path, rest) = l.split_at(l.iter().position(|b| *b == 0)?);
                let rest = &rest[1..];
                // After the number, a NUL or a colon, by git's version.
                let end = rest.iter().position(|b| !b.is_ascii_digit())?;
                let line = std::str::from_utf8(&rest[..end]).ok()?.parse().ok()?;
                Some((
                    String::from_utf8_lossy(path).into_owned(),
                    line,
                    String::from_utf8_lossy(&rest[end + 1..]).into_owned(),
                ))
            })
            .collect(),
    )
}

/// Whether git leaves `path` (relative to `dir`; a folder ends in `/`) out
/// of what it would add, as `git status` reads its exclude sources: the
/// `.gitignore` files, `info/exclude` and `core.excludesFile`, each in
/// git's order of precedence, its negations (`!`) and its last matching
/// line deciding; a path in a folder left out is left out. Whether git
/// already tracks it does not count (`--no-index`), and the path need not
/// exist. `None` when git does not answer (outside a repository, or no
/// git).
pub fn ignored(dir: &Path, path: &str) -> Option<bool> {
    let out = output(
        git()
            .args(["check-ignore", "-q", "--no-index", "--", path])
            .current_dir(dir),
    )
    .ok()?;
    match out.status.code() {
        Some(0) => Some(true),
        Some(1) => Some(false),
        _ => None,
    }
}

/// Where the file `path` (relative to the root) went by `git mv` (#197):
/// a rename against HEAD (staged or not), else the latest committed rename
/// of it, followed while the new name is gone too. `None` when git knows
/// no rename of it (deleted, or never there).
pub fn renamed_to(dir: &Path, path: &str) -> Option<String> {
    // diff-index, not diff: `git diff HEAD` writes the index it refreshes
    // even without optional locks (#420). Unrefreshed, a file whose stat
    // changed comes as modified: never a rename.
    let pending = run_raw(dir, &["diff-index", "-M", "--name-status", "-z", "HEAD"]);
    let mut path = path.to_owned();
    let mut found = None;
    for _ in 0..10 {
        let committed = || {
            run_raw(
                dir,
                &[
                    "log",
                    // log.follow fails with --full-diff.
                    "--no-follow",
                    "--no-show-signature",
                    "-M",
                    "--diff-filter=R",
                    "--name-status",
                    "--format=",
                    "--full-diff",
                    "-z",
                    "--",
                    &path,
                ],
            )
        };
        let new_name = |out: &str| {
            renames_in(out)
                .find(|(old, _)| *old == path)
                .map(|(_, new)| new.to_owned())
        };
        let next = pending
            .as_deref()
            .and_then(new_name)
            .or_else(|| committed().as_deref().and_then(new_name))?;
        found = Some(next.clone());
        if dir.join(&next).exists() {
            break;
        }
        path = next;
    }
    found
}

/// The renames (old path, new path) in the output of
/// `--name-status -z`: a status field, then one path, or two for a rename
/// or a copy. With `-z` git gives each path as it is: without it, a path
/// out of ASCII (`core.quotepath`, on by default), or with a quote, a
/// backslash or a control character, comes quoted and escaped (#267).
fn renames_in(out: &str) -> impl Iterator<Item = (&str, &str)> {
    let mut fields = out.split('\0').filter(|f| !f.is_empty());
    std::iter::from_fn(move || {
        loop {
            let status = fields.next()?;
            let first = fields.next()?;
            if !status.starts_with(['R', 'C']) {
                continue;
            }
            let second = fields.next()?;
            if status.starts_with('R') {
                return Some((first, second));
            }
        }
    })
}

/// Files changed in the worktree (modified, staged or untracked), relative to
/// its root, with forward slashes. Empty outside git.
pub fn changed_files(dir: &Path) -> Vec<String> {
    // -z: paths as they are, never quoted nor escaped (#267).
    let Some(out) = run_raw(
        dir,
        &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
    ) else {
        return Vec::new();
    };
    let mut entries = out.split('\0');
    let mut files = Vec::new();
    while let Some(entry) = entries.next() {
        // "XY path"; a rename or a copy is "XY new\0old": the new path is
        // the one that exists.
        let (Some(xy), Some(path)) = (entry.get(..2), entry.get(3..)) else {
            continue;
        };
        if xy.contains(['R', 'C']) {
            entries.next();
        }
        if !path.is_empty() {
            files.push(path.to_owned());
        }
    }
    files
}

/// Files changed by the commits not yet in the upstream branch (`@{u}`):
/// committed, but not pushed. Empty without an upstream or outside git.
pub fn unpushed_files(dir: &Path) -> Vec<String> {
    // -z: paths as they are, never quoted nor escaped (#267).
    let Some(out) = run_raw(
        dir,
        &[
            "log",
            "--no-show-signature",
            "--name-only",
            "--format=",
            "-z",
            "@{upstream}..HEAD",
        ],
    ) else {
        return Vec::new();
    };
    let mut files: Vec<String> = out
        .split('\0')
        .filter(|f| !f.is_empty())
        .map(str::to_owned)
        .collect();
    files.sort();
    files.dedup();
    files
}

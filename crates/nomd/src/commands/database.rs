//! The database itself: its checks and repairs, its copies and its text.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use nomd_core::verify::{Severity, VerifyOptions};
use nomd_core::{Store, db, git};

use crate::output::{out, outln};

/// `nomd verify`: what is wrong with the database, checked against the repository
/// that `dir` is in, and with `fix` the safe repairs.
pub(super) fn verify(store: &mut Store, dir: &Path, fix: bool, quick: bool) -> Result<()> {
    let repo = git::info(dir).map(|g| g.toplevel);
    let findings = store.verify(repo.as_deref(), VerifyOptions { full: !quick, fix })?;
    if findings.is_empty() {
        outln!("ok: no problems found");
        return Ok(());
    }
    // What --fix does about each finding (#383): made the repair, failed
    // at it (and why, #585), or would make it. A finding with no repair
    // has no mark.
    for f in &findings {
        let mark = match (&f.repair_error, f.fixed, f.fixable) {
            (Some(why), ..) => format!("  (repair failed: {why})"),
            (None, true, _) => "  (fixed)".to_owned(),
            (None, false, true) => "  (fixable)".to_owned(),
            (None, false, false) => String::new(),
        };
        outln!("{:<7} [{}] {}{mark}", f.severity, f.check, f.message);
    }
    if !fix && findings.iter().any(|f| f.fixable) {
        outln!("\n--fix makes the safe repairs: the findings marked (fixable)");
    }
    let errors = findings
        .iter()
        .filter(|f| f.severity == Severity::Error && !f.fixed)
        .count();
    let failed = findings.iter().filter(|f| f.repair_error.is_some()).count();
    match (errors, failed) {
        (0, 0) => Ok(()),
        (e, 0) => bail!("{e} error(s) found"),
        (0, n) => bail!("{n} repair(s) failed"),
        (e, n) => bail!("{e} error(s) found; {n} repair(s) failed"),
    }
}

/// `nomd backup`: a copy of the database, the last `keep` kept, or with `list` the
/// ones there are.
pub(super) fn backup(store: &Store, list: bool, keep: usize) -> Result<()> {
    let conn = store.connection();
    let dir = db::backup_dir(conn).context("this database has no file")?;
    if list {
        let mut files: Vec<PathBuf> = if dir.is_dir() {
            std::fs::read_dir(&dir)?
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.extension().is_some_and(|e| e == "db"))
                .collect()
        } else {
            Vec::new()
        };
        files.sort();
        if files.is_empty() {
            outln!("(no backups in {})", dir.display());
        }
        for f in files {
            let size = std::fs::metadata(&f).map(|m| m.len()).unwrap_or(0);
            outln!("{}  {} KB", f.display(), size.div_ceil(1024));
        }
        return Ok(());
    }
    let file = db::backup(conn, "manual", keep)?;
    outln!("backup: {}", file.display());
    Ok(())
}

/// `nomd export`: the whole database as text, into file `out`.
pub(super) fn export(store: &Store, out: Option<&Path>) -> Result<()> {
    let text = nomd_core::export::export(store)?;
    match out {
        Some(path) => {
            std::fs::write(path, text).with_context(|| format!("writing {}", path.display()))?;
            outln!("exported to {}", path.display());
        }
        None => out!("{text}"),
    }
    Ok(())
}

//! The checks of [`Store::verify`], in their order.

use std::path::Path;

use super::VerifyOptions;
use super::finding::{Finding, Repair, Severity};
use crate::{Result, Store};

/// Which checks a run makes (#706).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Part {
    /// Every one: `nomd verify`.
    All,
    /// The ones a session's start waits for: queries of the database, no
    /// reading of every row's text, a look at whether images and transcripts
    /// are there, and git only for the base.
    Light,
    /// The others.
    Slow,
}

/// A run of the checks: what it was asked for, and what it found so far.
pub(super) struct Run {
    /// It makes the repairs ([`VerifyOptions::fix`]).
    pub(super) fix: bool,
    /// The full run ([`VerifyOptions::full`]).
    pub(super) full: bool,
    /// The session it never ends.
    pub(super) current: Option<i64>,
    pub(super) found: Vec<Finding>,
}

impl Run {
    pub(super) fn push(
        &mut self,
        severity: Severity,
        check: &'static str,
        message: String,
        repair: Repair,
    ) {
        self.found
            .push(Finding::new(severity, check, message, repair));
    }
}

impl Store {
    /// The `part` of [`Store::verify`], with `current` the session it never
    /// ends.
    pub(super) fn checks(
        &mut self,
        repo: Option<&Path>,
        opts: VerifyOptions,
        current: Option<i64>,
        part: Part,
    ) -> Result<Vec<Finding>> {
        // Its integrity checks of the search index and `PRAGMA optimize`
        // go around the Store's writes.
        self.check_atomic()?;
        let (light, slow) = (part != Part::Slow, part != Part::Light);
        let mut run = Run {
            fix: opts.fix,
            full: opts.full,
            current,
            found: Vec::new(),
        };
        if slow {
            self.check_integrity(&mut run)?;
            self.check_search_index(&mut run)?;
        }
        if light {
            self.check_cycles(&mut run)?;
            self.check_tags(&mut run)?;
            self.check_scopes(&mut run)?;
            self.check_images(&mut run)?;
            self.check_quiet_work(&mut run)?;
            self.check_states(&mut run)?;
            self.check_mirrored_links(&mut run)?;
            self.check_open_sessions(&mut run)?;
            self.check_claims(&mut run)?;
        }
        if let (Some(repo), true) = (repo, slow) {
            self.check_worktrees(repo, &mut run)?;
        }
        if let (Some(repo), true) = (repo, opts.full) {
            self.check_file_refs(repo, &mut run)?;
        }
        if light {
            self.check_registered_base(&mut run)?;
            // A start on the base needs no git to tell that it is there.
            if let Some(repo) = repo
                && (part == Part::All
                    || self.base_branch().is_none()
                    || self.actor().branch.as_deref() != self.base_branch())
            {
                self.check_base(repo, &mut run)?;
            }
        }
        if let (Some(repo), true) = (repo, slow) {
            self.check_branches(repo, &mut run)?;
        }
        if light {
            self.check_late_writes(&mut run)?;
        }
        if opts.full {
            self.check_md_archive(&mut run)?;
        }
        if slow {
            self.check_written_secrets(&mut run)?;
        }
        if opts.full {
            self.check_kept_secrets(&mut run)?;
        }
        if slow && opts.fix {
            self.connection().execute_batch("PRAGMA optimize")?;
        }
        run.found.sort_by_key(|f| f.severity);
        Ok(run.found)
    }
}

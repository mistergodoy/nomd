//! What a check found, and the repair made or not ([`Finding`]).

use std::fmt;

use crate::Result;

/// The names of the checks whose notes are looked at again
/// ([`Store::upkeep_notes`]): kept with them in `meta`, by this binary or by
/// an older one, so they do not change.
///
/// [`Store::upkeep_notes`]: crate::Store::upkeep_notes
pub(super) const INTEGRITY: &str = "integrity";
pub(super) const FOREIGN_KEYS: &str = "foreign keys";
pub(super) const SEARCH_INDEX: &str = "search index";
pub(super) const SECRETS: &str = "secrets";
pub(super) const BRANCHES: &str = "branches";
pub(super) const BACKUP: &str = "backup";
/// The checks themselves, when they failed.
pub(super) const VERIFY: &str = "verify";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Error,
    Warning,
    Info,
}

impl fmt::Display for Severity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Info => "info",
        })
    }
}

/// One thing a check found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub severity: Severity,
    pub check: &'static str,
    pub message: String,
    /// `fix` has a repair for it (#383): a run without `fix` can point to
    /// it, and a run with `fix` that left it unrepaired failed. The others
    /// are for a person (the message says what to run) or only reported.
    pub fixable: bool,
    /// Repaired by this run (`fix`). Only a fixable finding is.
    pub fixed: bool,
    /// Why this run (`fix`) did not repair it (#585): the repair was tried
    /// and failed, for all or some of what the finding names.
    pub repair_error: Option<String>,
    /// The branch it is about, one the owner decides on: once that is
    /// settled, the finding no longer holds.
    pub(super) branch: Option<String>,
}

/// What a run did about a finding.
pub(super) enum Repair {
    /// `fix` has no repair for it.
    None,
    /// It has, and this run was not to make it.
    Offered,
    Made,
    /// Tried, and why it was not made.
    Failed(String),
}

impl Repair {
    /// Makes the repair, with `fix`.
    pub(super) fn run(fix: bool, repair: impl FnOnce() -> Result<()>) -> Repair {
        if !fix {
            return Repair::Offered;
        }
        match repair() {
            Ok(()) => Repair::Made,
            Err(e) => Repair::Failed(e.to_string()),
        }
    }

    /// With `fix`, makes the repair of each of `all`: one that fails keeps
    /// no other from being made, and each reason is given once, after the
    /// ones it is of (`name`).
    pub(super) fn each<T>(
        fix: bool,
        all: &[T],
        name: impl Fn(&T) -> String,
        mut repair: impl FnMut(&T) -> Result<()>,
    ) -> Repair {
        if !fix {
            return Repair::Offered;
        }
        let mut failed: Vec<(String, Vec<String>)> = Vec::new();
        for one in all {
            if let Err(e) = repair(one) {
                let why = e.to_string();
                match failed.iter_mut().find(|(w, _)| *w == why) {
                    Some((_, of)) => of.push(name(one)),
                    None => failed.push((why, vec![name(one)])),
                }
            }
        }
        if failed.is_empty() {
            return Repair::Made;
        }
        let failed: Vec<String> = failed
            .into_iter()
            .map(|(why, of)| format!("{}: {why}", of.join(", ")))
            .collect();
        Repair::Failed(failed.join("; "))
    }

    /// Of a repair whose failure ends the run.
    pub(super) fn done(fix: bool) -> Repair {
        if fix { Repair::Made } else { Repair::Offered }
    }

    pub(super) fn made(&self) -> bool {
        matches!(self, Repair::Made)
    }
}

impl Finding {
    pub(super) fn new(
        severity: Severity,
        check: &'static str,
        message: String,
        repair: Repair,
    ) -> Finding {
        Finding {
            severity,
            check,
            message,
            fixable: !matches!(repair, Repair::None),
            fixed: repair.made(),
            repair_error: match repair {
                Repair::Failed(why) => Some(why),
                _ => None,
            },
            branch: None,
        }
    }

    /// Left for a person: not repaired, and more than information or its
    /// repair failed (#585).
    pub fn needs_attention(&self) -> bool {
        !self.fixed && (self.severity != Severity::Info || self.repair_error.is_some())
    }

    /// As a session's start gives it.
    pub fn note(&self) -> String {
        let note = format!("{} [{}]: {}", self.severity, self.check, self.message);
        match &self.repair_error {
            Some(why) => format!("{note}{REPAIR_FAILED}{why})"),
            None => note,
        }
    }
}

/// Before why the repair failed, at the end of a finding's note.
pub(super) const REPAIR_FAILED: &str = " (repair failed: ";

//! The order of the conversion (#136, #705), and the step it is at.

use super::{MdFile, MdStatus};
use crate::model::str_enum;
use crate::{Error, Result};

str_enum!(
    /// The main subject of a file, as its skim says it. They are converted in
    /// this order.
    MdCategory {
        /// Standing instructions for the agent.
        Rules => "rules",
        /// Decisions and notes.
        Decisions => "decisions",
        /// Work to do: tasks, bugs, debts, next steps.
        Todo => "todo",
        /// Anything else.
        Other => "other",
    }
);

impl MdCategory {
    /// Every category, as the agent is told them.
    pub(super) fn all_named() -> String {
        MdCategory::ALL
            .iter()
            .map(|c| c.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// A file an agent harness loads as its instructions, in any folder:
/// converted before everything else, and not skimmed. `AGENTS.md`,
/// `CLAUDE.md` and `CLAUDE.local.md`; `AGENTS.override.md`, which Codex
/// reads in a folder's place of its `AGENTS.md`; and `AGENTS.local.md`,
/// the personal one of the DeepSeek harness (#644, #646).
pub fn is_agent_file(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path).to_lowercase();
    matches!(
        name.as_str(),
        "agents.md" | "agents.override.md" | "agents.local.md" | "claude.md" | "claude.local.md"
    )
}

impl MdFile {
    /// Whether its skim has still to say what it is: an agent file is not
    /// skimmed.
    pub(super) fn unclassified(&self) -> bool {
        !is_agent_file(&self.path) && self.category.is_none()
    }
}

/// Where a file comes in the conversion (#136), lowest first: the agent
/// files (0), then by category (1 to 4), then the files not skimmed yet
/// (5). Ties go by folder depth, then id.
fn conversion_rank(f: &MdFile) -> (usize, usize, i64) {
    let rank = if is_agent_file(&f.path) {
        0
    } else {
        f.category
            .map_or(MdCategory::ALL.len() + 1, |c| c as usize + 1)
    };
    (rank, f.path.matches('/').count(), f.id)
}

/// The pending files in the order they are converted.
pub(super) fn queue(files: &[MdFile]) -> Vec<&MdFile> {
    let mut q: Vec<&MdFile> = files
        .iter()
        .filter(|f| f.status == MdStatus::Pending)
        .collect();
    q.sort_by_key(|f| conversion_rank(f));
    q
}

/// The step the conversion is at (#705): the first with a file open.
pub(super) struct Step<'a> {
    /// Its name, as said to the agent.
    name: &'static str,
    /// Its files still open, in the order they are converted.
    open: Vec<&'a MdFile>,
}

/// The name of the step that classifies, where no part is read.
const CLASSIFY: &str = "classification";

/// How many files a step, a refusal or the line of the pending ones names.
const LISTED: usize = 6;

/// The first [`LISTED`] of `files`, each as `say` names it, and how many more.
pub(super) fn listed(files: &[&MdFile], say: impl Fn(&MdFile) -> String) -> String {
    let mut names: Vec<String> = files.iter().take(LISTED).map(|f| say(f)).collect();
    if files.len() > LISTED {
        names.push(format!("{} more", files.len() - LISTED));
    }
    names.join(", ")
}

impl<'a> Step<'a> {
    /// The step `files` are at, or `None` with nothing left to read. A
    /// pending file with no part (empty, left by an older version, #354)
    /// holds no step.
    pub(super) fn now(files: &'a [MdFile]) -> Option<Step<'a>> {
        let mut open = queue(files);
        open.retain(|f| f.parts > 0);
        let of = |name, keep: &dyn Fn(&MdFile) -> bool| {
            let open: Vec<&MdFile> = open.iter().copied().filter(|f| keep(f)).collect();
            (!open.is_empty()).then_some(Step { name, open })
        };
        of("AGENTS.md and CLAUDE.md", &|f| is_agent_file(&f.path))
            .or_else(|| of(CLASSIFY, &MdFile::unclassified))
            .or_else(|| {
                MdCategory::ALL
                    .iter()
                    .find_map(|&c| of(c.as_str(), &|f| f.category == Some(c)))
            })
    }

    /// The step `files` are at, to follow a sentence: empty with nothing left
    /// to read.
    pub(super) fn said(files: &[MdFile]) -> String {
        Step::now(files).map_or_else(String::new, |s| format!(" {}", s.line()))
    }

    /// Its open files.
    fn names(&self) -> String {
        listed(&self.open, |f| format!("md #{} {}", f.id, f.path))
    }

    /// The step, and that the order is enforced, in one sentence.
    pub(super) fn line(&self) -> String {
        let n = self.open.len();
        if self.name == CLASSIFY {
            format!(
                "Step now: {CLASSIFY}, {n} file(s) left (`md_read` with `skim: true`, then \
                 `md_classify`); the order is enforced: no part is read until all are classified."
            )
        } else {
            format!(
                "Step now: {}, {n} file(s) open; the order is enforced: the parts of a later \
                 step's files are refused until these are closed.",
                self.name
            )
        }
    }

    /// Refuses a part of pending file `f` out of its step.
    pub(super) fn admit(&self, f: &MdFile) -> Result<()> {
        if self.name == CLASSIFY {
            return Err(Error::invalid(format!(
                "md #{}: no part is read until every file is classified (the order of the \
                 conversion is enforced). Not classified yet: {}. Skim each (`md_read` with \
                 `skim: true`) and record it with `md_classify`",
                f.id,
                self.names()
            )));
        }
        if self.open.iter().any(|o| o.id == f.id) {
            return Ok(());
        }
        Err(Error::invalid(format!(
            "md #{} {} comes in a later step: the order of the conversion is enforced, and the \
             step of {} still has open: {}. Read md #{} next, and close each with `md_done`; \
             only a skim (`skim: true`) is free meanwhile",
            f.id,
            f.path,
            self.name,
            self.names(),
            self.open[0].id
        )))
    }
}

/// Where a pending file stands in the order, for the inventory.
pub(super) fn step_label(f: &MdFile) -> &'static str {
    if is_agent_file(&f.path) {
        "first"
    } else {
        f.category.map_or("not skimmed", MdCategory::as_str)
    }
}

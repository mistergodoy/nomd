//! `nomd md`: the project's markdown files moved out of the agent's way,
//! then converted into the database by the agent itself (#133).
//!
//! `nomd import-md` converts by file name, mechanically. But a name can
//! mislead: a `CLAUDE.md` mixes rules, a brief and decisions, a `README`
//! holds instructions for the agent, `notes.md` holds tasks. And Claude
//! Code keeps loading those files every session, so once imported the
//! rules would come twice and drift apart. So the migration is the
//! agent's, by content, and nothing is decided by a file's name:
//!
//! 1. **Inventory** (`inventory`): every `.md` git knows in the worktree, and
//!    what to do with each; the files of Claude Code's auto memory too
//!    (`memory`).
//! 2. **Archive** (`archiving`): each file to convert is copied into the
//!    archive next to the database, checked there and recorded, and only then
//!    leaves the worktree.
//! 3. **Conversion, by the agent** (`convert`): in a fixed order (`order`),
//!    each file is read in parts (`parts`), turned into rules, items, the
//!    brief or handoffs, and closed.
//!
//! A file goes back only when the user asks (`put_back`), into the worktree
//! that `origin` finds. The rows that record all this are in `rows`.

use std::path::PathBuf;

use crate::model::str_enum;
use crate::{Error, Result, Store, db};

mod archiving;
mod convert;
mod inventory;
mod memory;
mod order;
mod origin;
mod parts;
mod put_back;
mod rows;
#[cfg(test)]
mod tests;

pub use archiving::{Archived, EMPTY_NOTE, archive};
pub use convert::{CONVERT_GUIDE, inventory_text};
pub use inventory::{Action, Found, scan};
pub(crate) use inventory::{is_markdown, markdown_files};
pub use memory::scan_memory;
pub use order::{MdCategory, is_agent_file};
pub use parts::{PART_CHARS, Part, split_parts};

use memory::MEMORY_ROOT;
use rows::{MD_COLUMNS, md_from_row, md_row};

str_enum!(
    /// Where an archived file stands.
    MdStatus {
        /// To convert.
        Pending => "pending",
        /// What it holds is in the database, or it had nothing of its own to
        /// convert: a duplicate, or an empty file.
        Converted => "converted",
        /// Put back in a worktree.
        Restored => "restored",
    }
);

/// One row of `md_files`.
#[derive(Debug, Clone)]
pub struct MdFile {
    pub id: i64,
    pub path: String,
    pub sha256: String,
    pub lines: i64,
    pub parts: i64,
    /// Relative to [`Store::md_archive_dir`].
    pub archive_path: String,
    pub status: MdStatus,
    /// Parts read so far (1-based).
    pub parts_read: Vec<i64>,
    pub duplicate_of: Option<i64>,
    /// When it was converted (a duplicate: when archived); a file put back
    /// before any conversion, when it was put back. Putting back a
    /// converted file keeps this date and the session of the conversion
    /// (#348).
    pub done_at: Option<String>,
    /// What it became. Put back, the reason follows: `rule R1; put back:
    /// for people` (#348).
    pub note: Option<String>,
    /// Its main subject, from the skim.
    pub category: Option<MdCategory>,
    /// One line on what the file does, from the skim.
    pub summary: Option<String>,
    /// The root of the worktree it was archived from, which `path` is
    /// relative to and where it goes back (#421). `None` for a file
    /// archived before v28.
    pub worktree: Option<String>,
    /// The session converting it (#422): the one that read a part of it
    /// first, or took it over, while it has not ended. Said of a pending
    /// file only.
    pub held_by: Option<i64>,
}

impl MdFile {
    /// A copy of a file of Claude Code's auto memory, whose original stays
    /// where it is (#702).
    pub fn is_memory(&self) -> bool {
        self.worktree.is_none() && self.path.starts_with(MEMORY_ROOT)
    }
}

/// A test's hook at a step of [`write_back`](put_back::write_back) (#421), of [`archive_one`](archiving::archive_one)
/// and [`take_out`](archiving::take_out) (#474, #643), or of [`Store::md_done`] (#732): what it put
/// for `step` runs there, once, on the thread of that operation.
#[cfg(test)]
fn meanwhile(step: &str) {
    let hook = tests::MEANWHILE.with(|m| m.borrow_mut().remove(step));
    if let Some(hook) = hook {
        hook();
    }
}

#[cfg(not(test))]
fn meanwhile(_: &str) {}

// ------------------------------------------------------------ the store

impl Store {
    /// Where the archive lives, next to the database file; refused for a
    /// database in memory.
    pub fn md_archive_dir(&self) -> Result<PathBuf> {
        db::file(self.connection())
            .map(|p| p.with_file_name("archive"))
            .ok_or_else(|| Error::invalid("the database is in memory: no archive"))
    }

    /// One archived file.
    pub fn md_file(&self, id: i64) -> Result<MdFile> {
        md_row(self.connection(), id)?
            .ok_or_else(|| Error::invalid(format!("md #{id} is not in the inventory")))
    }

    /// The inventory: every file archived, or those with `status`.
    pub fn md_files(&self, status: Option<MdStatus>) -> Result<Vec<MdFile>> {
        db::rows(
            self.connection(),
            &format!(
                "SELECT {MD_COLUMNS} FROM md_files WHERE ?1 IS NULL OR status = ?1 ORDER BY id"
            ),
            [status],
            md_from_row,
        )
    }
}

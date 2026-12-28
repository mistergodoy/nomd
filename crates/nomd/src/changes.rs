//! What the MCP server and the command line both do of a change to an item,
//! and say of it: the same steps and the same answer, each naming its own
//! calls ([`Via`](crate::via::Via)).
//!
//! `create` makes an item, `plan` a plan with its steps, `update` changes its fields, and `status` moves it
//! from one status to another, closing its work, returning it from review and
//! recording the owner's answer included; `archive` puts a closed one in the
//! archive, and takes it out.
//!
//! A judge may read a change for seconds before it is written. A command has
//! its database open all the while; the server, which serves every
//! conversation from one, takes it for each step and leaves it while the judge
//! reads (#535). [`OnStore`] is what a change needs of either.

use nomd_core::{RefKind, RuleTrigger, Store, render};

mod archive;
mod create;
mod plan;
mod status;
mod update;

pub use archive::archive_item;
pub use create::create_item;
pub use plan::{PlanInput, create_plan};
pub use status::{
    answer, choice_from_line, close, kept, moved, owner_answer, return_of, review_taken_line,
    started_line,
};
pub use update::update_item;

/// Where a change is made, in steps: a command's store, or the server's.
pub trait OnStore {
    type Error;

    /// Runs one step on the store. For one that writes (`write`) the server
    /// reads the branch again.
    fn on<T>(
        &mut self,
        write: bool,
        step: impl FnOnce(&mut Store) -> nomd_core::Result<T>,
    ) -> Result<T, Self::Error>;

    /// The change is refused, and why.
    fn refused(why: String) -> Self::Error;
}

impl OnStore for &mut Store {
    type Error = anyhow::Error;

    fn on<T>(
        &mut self,
        _write: bool,
        step: impl FnOnce(&mut Store) -> nomd_core::Result<T>,
    ) -> anyhow::Result<T> {
        Ok(step(self)?)
    }

    fn refused(why: String) -> anyhow::Error {
        anyhow::Error::msg(why)
    }
}

/// An optional text left empty is not given (#315): models fill optional
/// fields with "", and the store reads an empty text as none. Checked
/// before deciding what a status change carries, so that an empty
/// `reason` does not send done down the wrong path.
pub fn given(text: Option<String>) -> Option<String> {
    text.filter(|t| !t.trim().is_empty())
}

/// References to `files`, as an item takes them.
pub fn file_refs(files: impl IntoIterator<Item = String>) -> Vec<(RefKind, String)> {
    files.into_iter().map(|f| (RefKind::File, f)).collect()
}

/// The period of a due date, in `days`, as a patch takes it: 0 makes the item
/// a one-off.
pub fn period(days: Option<i64>) -> Option<Option<i64>> {
    days.map(|n| Some(n).filter(|n| *n != 0))
}

/// What brings rule `id` once its triggers are `triggers` (#202).
pub fn triggers_line(id: i64, triggers: &[RuleTrigger]) -> String {
    if triggers.is_empty() {
        return format!("R{id}: no triggers, it comes by search only");
    }
    format!("R{id} comes with: {}", render::trigger_list(triggers))
}

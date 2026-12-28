//! The store, the only way to write in the database: what each write takes and
//! refuses, and what the database itself holds it to.

mod common;

#[path = "store/atomically.rs"]
mod atomically;
#[path = "store/dates.rs"]
mod dates;
#[path = "store/items.rs"]
mod items;
#[path = "store/links.rs"]
mod links;
#[path = "store/plans.rs"]
mod plans;
#[path = "store/search.rs"]
mod search;
#[path = "store/work.rs"]
mod work;
#[path = "store/workflows.rs"]
mod workflows;

use common::{done, invalid, nothing, open, pull, remove_file, task, topic};
use nomd_core::{
    Actor, Error, ItemFilter, ItemPatch, Kind, LinkKind, NewItem, RefKind, Status, Store, db,
};

fn actor(branch: &str) -> Actor {
    Actor {
        session_id: None,
        agent: None,
        branch: Some(branch.into()),
        worktree: None,
    }
}

fn store() -> Store {
    common::based(actor("main"))
}

fn todo_ids(s: &Store) -> Vec<i64> {
    s.todo().unwrap().iter().map(|i| i.id).collect()
}

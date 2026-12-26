//! Review before done (#553), with the priority of what is left on a
//! return (#659), and work waiting on the owner (#554), as
//! decision #591 chose them.

mod common;

#[path = "review/closing.rs"]
mod closing;
#[path = "review/owner.rs"]
mod owner;
#[path = "review/priority.rs"]
mod priority;
#[path = "review/returns.rs"]
mod returns;

use common::{invalid, nothing, open, task};
use nomd_core::{
    Actor, CHANGED_WHILE_READ, Choice, ItemPatch, JudgedPriority, Kept, Kind, LinkKind, NewItem,
    OwnerAnswer, PriorityBy, ReturnPriority, ReturnedPriority, Status, Store, session_holder,
};

fn store() -> Store {
    common::based(Actor::default())
}

/// The changes recorded to `field` of item `id`, oldest first: `old ->
/// new` (NULL for none), with the session and the agent that made each.
fn changes(s: &Store, id: i64, field: &str) -> Vec<(String, Option<i64>, Option<String>)> {
    let mut stmt = s
        .connection()
        .prepare(
            "SELECT coalesce(old_value, 'NULL') || ' -> ' || coalesce(new_value, 'NULL'),
                    session_id, agent
               FROM events
              WHERE target_type = 'item' AND target_id = ?1 AND field = ?2
              ORDER BY id",
        )
        .unwrap();
    stmt.query_map([id.to_string(), field.to_owned()], |r| {
        Ok((r.get(0)?, r.get(1)?, r.get(2)?))
    })
    .unwrap()
    .collect::<Result<_, _>>()
    .unwrap()
}

fn choices(labels: &[(&str, &str)]) -> Vec<Choice> {
    labels
        .iter()
        .map(|(l, t)| Choice::new(*l, (!t.is_empty()).then(|| (*t).to_owned())))
        .collect()
}

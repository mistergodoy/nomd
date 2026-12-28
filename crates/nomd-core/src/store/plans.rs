//! A plan recorded before it is carried out (#905): a task whose body is the
//! plan's text, and each step a task under it, all in one write. No kind of
//! item of its own: once written it is edited, listed, started and closed as
//! any other work, and a step comes into the to-do list when the ones it
//! waits on (its `blocks` links) are done, the plan's own task last.

use std::collections::{BTreeMap, BTreeSet};

use super::Store;
use crate::model::{Item, ItemDetail, LinkKind, NewItem, Status};
use crate::{Error, Result, db};

/// A step of a plan, for [`Store::create_plan`].
#[derive(Debug, Clone)]
pub struct PlanStep {
    /// Its parent is the plan, whatever this one says.
    pub item: NewItem,
    /// The steps it waits on, by their place in the plan (the first is 1),
    /// each before it; `None`: the one before it.
    pub after: Option<Vec<usize>>,
}

/// What [`Store::create_plan`] made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanCreated {
    pub id: i64,
    /// The steps' items, in the plan's order.
    pub steps: Vec<i64>,
}

/// How far the work under an item is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    pub done: usize,
    /// The tasks, bugs and debts under it, the discarded ones left out.
    pub total: usize,
}

impl Store {
    /// Creates `plan` and its `steps` under it, each blocked by those it
    /// waits on, in one transaction: a step refused leaves nothing written,
    /// and the refusal names it.
    pub fn create_plan(&mut self, plan: NewItem, steps: Vec<PlanStep>) -> Result<PlanCreated> {
        if steps.is_empty() {
            return Err(Error::invalid("a plan has at least one step"));
        }
        self.atomically(|s| {
            let id = s.create_item(plan)?;
            let mut made: Vec<i64> = Vec::with_capacity(steps.len());
            for (n, step) in steps.into_iter().enumerate() {
                let place = n + 1;
                let new = s
                    .create_step(id, step, &made)
                    .map_err(|e| in_step(place, e))?;
                made.push(new);
            }
            Ok(PlanCreated { id, steps: made })
        })
    }

    /// Creates `step` under `plan`, after the steps `made` before it.
    fn create_step(&mut self, plan: i64, step: PlanStep, made: &[i64]) -> Result<i64> {
        let after: BTreeSet<usize> = match step.after {
            Some(places) => places.into_iter().collect(),
            None => (!made.is_empty())
                .then_some(made.len())
                .into_iter()
                .collect(),
        };
        let blockers = after
            .into_iter()
            .map(|place| {
                let before = place.checked_sub(1).and_then(|n| made.get(n));
                before.copied().ok_or_else(|| {
                    Error::invalid(format!(
                        "after: {place} is not a step before this one (steps count from 1)"
                    ))
                })
            })
            .collect::<Result<Vec<i64>>>()?;
        let mut item = step.item;
        item.parent_id = Some(plan);
        let id = self.create_item(item)?;
        for blocker in blockers {
            self.link(blocker, LinkKind::Blocks, id)?;
        }
        Ok(id)
    }

    /// [`ItemDetail::progress`] of every item with work under it, by its id.
    pub fn progress_by_item(&self) -> Result<BTreeMap<i64, Progress>> {
        let rows = db::rows(
            &self.conn,
            "SELECT parent_id, count(CASE status WHEN 'done' THEN 1 END), count(*) FROM items
              WHERE parent_id IS NOT NULL AND kind IN ('task','bug','debt')
                AND status <> 'discarded'
              GROUP BY parent_id",
            [],
            |r| Ok((r.get(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?)),
        )?;
        let size = |n: i64| usize::try_from(n).unwrap_or_default();
        Ok(rows
            .into_iter()
            .map(|(id, done, total)| {
                let progress = Progress {
                    done: size(done),
                    total: size(total),
                };
                (id, progress)
            })
            .collect())
    }
}

impl ItemDetail {
    /// How far the work under it is; `None` with none.
    pub fn progress(&self) -> Option<Progress> {
        let counts = |c: &&Item| c.kind.is_work() && c.status != Status::Discarded;
        let work: Vec<&Item> = self.children.iter().filter(counts).collect();
        (!work.is_empty()).then(|| Progress {
            done: work.iter().filter(|c| c.status == Status::Done).count(),
            total: work.len(),
        })
    }
}

/// A refusal in step `place` of a plan, naming it.
fn in_step(place: usize, e: Error) -> Error {
    match e {
        Error::Invalid(why) => Error::Invalid(format!("step {place}: {why}")),
        e => e,
    }
}

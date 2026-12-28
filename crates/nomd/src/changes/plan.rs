//! A plan and its steps, recorded at once before the work (#905). No judge
//! reads them, unlike a new item: the steps of one plan are alike, and a
//! reading of each would hold the write for as many calls.

use std::fmt::Write as _;

use nomd_core::{Item, Kind, NewItem, PlanStep, RefKind, Store};
use rmcp::schemars;
use serde::Deserialize;

use super::{OnStore, file_refs, given};
use crate::mcp::flex;
use crate::similar;
use crate::via::Via;

/// A plan as `create_plan` and `nomd plan` take it.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlanInput {
    /// What the plan is for, one line.
    title: String,
    /// The plan's text, in Markdown: context, approach, what was ruled out,
    /// how to check it. The steps go in steps.
    #[serde(alias = "description")]
    body: String,
    /// The steps, in order: each becomes a task under the plan's.
    steps: Vec<StepInput>,
    /// 0 (most urgent) to 4, the steps' too. Default: 2.
    #[serde(default)]
    priority: Option<u8>,
    /// Parent item id: the work the plan is part of.
    #[serde(default, deserialize_with = "flex::opt_id")]
    parent_id: Option<i64>,
    /// Repository-relative paths the plan is about.
    #[serde(default, alias = "file", deserialize_with = "flex::strings")]
    files: Vec<String>,
    /// Topics of the project (list_topics), one to three; the steps' too,
    /// where a step gives none.
    #[serde(default, alias = "tag", deserialize_with = "flex::strings")]
    tags: Vec<String>,
}

/// One step of a plan.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StepInput {
    /// One line: what the step does.
    title: String,
    /// Details: what to change, how to check it.
    #[serde(default, alias = "description")]
    body: Option<String>,
    /// The steps it waits on, by their place in the list (the first is 1),
    /// each before it. Default: the one before it. [] waits on none.
    #[serde(default)]
    after: Option<Vec<usize>>,
    /// Repository-relative paths the step is about.
    #[serde(default, alias = "file", deserialize_with = "flex::strings")]
    files: Vec<String>,
    /// Topics of the step, one to three. Default: the plan's.
    #[serde(default, alias = "tag", deserialize_with = "flex::strings")]
    tags: Vec<String>,
}

/// Records `plan` and its steps in one write, and answers with their ids and
/// what each cites with no link. `file` reads a path as a reference.
pub fn create_plan<S: OnStore>(
    mut on: S,
    plan: PlanInput,
    file: impl Fn(&Store, &str) -> String,
    via: Via,
) -> Result<String, S::Error> {
    on.on(true, |s| {
        let refs = |files: &[String]| -> Vec<(RefKind, String)> {
            file_refs(files.iter().map(|f| file(s, f)))
        };
        let mut item = NewItem::new(Kind::Task, plan.title);
        item.body = given(Some(plan.body));
        item.priority = plan.priority.unwrap_or(item.priority);
        item.parent_id = plan.parent_id;
        item.refs = refs(&plan.files);
        item.tags = plan.tags;
        let steps: Vec<PlanStep> = plan
            .steps
            .into_iter()
            .map(|step| {
                let mut new = NewItem::new(Kind::Task, step.title);
                new.body = step.body;
                new.priority = item.priority;
                new.refs = refs(&step.files);
                new.tags = if step.tags.is_empty() {
                    item.tags.clone()
                } else {
                    step.tags
                };
                PlanStep {
                    item: new,
                    after: step.after,
                }
            })
            .collect();
        s.atomically(|s| {
            let made = s.create_plan(item, steps)?;
            let mut out = format!("created #{}, the plan, and its steps:\n", made.id);
            let mut notes = String::new();
            for id in &made.steps {
                let step = s.get_item(*id)?;
                let _ = writeln!(out, "#{id} {}", step.title);
            }
            for id in std::iter::once(&made.id).chain(&made.steps) {
                let text = s.get_item(*id)?.text();
                let cited: Vec<Item> = s.unlinked_citations(*id, &text, "")?;
                notes.push_str(&similar::citation_note(*id, &cited, &[], via));
            }
            out.push_str(&notes);
            Ok(out.trim_end().to_owned())
        })
    })
}

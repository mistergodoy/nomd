//! Workflows (#906): the prompts the owner would otherwise write again at
//! every session, as the one that empties the to-do list with a subagent an
//! item. Each is a name and a text, kept as a setting of the project (`meta`),
//! its options (the model, one at a time or several, review or not) said in
//! the text itself: the agent that follows it is who reads them.
//!
//! Two are in the binary ([`BUILT_IN`]), in every project; one saved under
//! the same name takes its place until it is removed.

use std::collections::BTreeMap;

use super::Store;
use super::project::lf;
use crate::{Error, Result, db, secrets};

/// A text the agent is sent as the owner's message: longer than this, it is
/// a document, not a prompt.
pub const WORKFLOW_MAX_CHARS: usize = 8000;

/// The name is typed as a command: a word.
pub const WORKFLOW_NAME_MAX_CHARS: usize = 40;

/// What the `meta` key of a workflow begins with, before its name.
const WORKFLOW: &str = "workflow:";

/// The workflows every project has, by name.
const BUILT_IN: &[(&str, &str)] = &[
    (
        "queue",
        "\
Empty this project's nomd to-do list, one item at a time.

1. Read the list with `todo` and take its first item. When it is empty, go to 5.
2. Give it to a new subagent (the model and effort of this session, unless the project's rules \
say otherwise), with the item's id and what it needs to know: it reads the project's rules, \
begins with `start`, does the work, checks it, commits if the project's rules let it, and closes \
the item with `set_status`. One subagent at a time: wait for it to end. With no subagents, do the \
item here.
3. Look at how the item ended. One left in progress with no one on it goes to another subagent \
once; the second time, set it `blocked` with the reason.
4. Go back to 1.
5. With the list empty, work in `review` may hold the rest back, as a step of a plan holds the \
next: `todo` says what each waiting item waits on. Take the first item in `review` that another \
one waits on and no one holds, and give it to a new subagent, one that did none of the work: it \
reads the project's rules, takes the item with `start` and `review`, reads the summary against the \
item, the commits and the files, and runs the tests that matter. Then it approves (`set_status` \
`done`, with what it checked) or returns it to the list (`set_status` `open`, with what is missing \
in `reason`). It does not fix what it finds. One returned for the second time is set `blocked` \
with the reason; one its reviewer left undecided goes to another subagent once, and then stays in \
`review`. With no subagents, review here only what this conversation did not submit. Then go back \
to 1, until the list is empty and nothing left to review here holds another item back.

Review nothing else in this session: work in `review` that no item waits on stays there for \
another one. Do not stop to ask me: what only I decide goes to `awaiting_owner`, with the question \
and its choices, and you go on to the next item. At the end, tell me in a few lines what was done, \
what you had reviewed and how it ended, what waits for review and what waits on me.",
    ),
    (
        "review",
        "\
Review the work this project's nomd has in `review`, one item at a time.

1. List it with `list_items` (status `review`) and take the first item.
2. Give it to a new subagent, one that did none of the work: it reads the project's rules, takes \
the item with `start` and `review`, reads the summary against the item, the commits and the files, \
and runs the tests that matter. Then it approves (`set_status` `done`, with what it checked) or \
returns it (`set_status` `in_progress`, with what is missing in `reason`). It does not fix what it \
finds. One subagent at a time: wait for it to end. With no subagents, review here what this \
conversation did not submit.
3. Go on to the next, each item once, until none is left that was not looked at.

A problem apart from the item becomes an item of its own. Do not stop to ask me: what only I \
decide goes to `awaiting_owner`, with the question and its choices. At the end, tell me in a few \
lines what was approved, what was returned and why.",
    ),
];

/// A workflow of the project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Workflow {
    pub name: String,
    pub text: String,
    /// nomd brings one of this name.
    pub built_in: bool,
    /// The text is the project's, not the one nomd brings.
    pub saved: bool,
}

impl Workflow {
    /// What it is, in a line: the first of its text that is not blank.
    pub fn summary(&self) -> &str {
        let line = self.text.lines().map(str::trim).find(|l| !l.is_empty());
        line.unwrap_or_default().trim_start_matches('#').trim()
    }
}

fn built_in(name: &str) -> Option<&'static str> {
    BUILT_IN.iter().find(|(n, _)| *n == name).map(|(_, t)| *t)
}

fn key(name: &str) -> String {
    format!("{WORKFLOW}{name}")
}

impl Store {
    /// The workflows of the project by name, those nomd brings included.
    pub fn workflows(&self) -> Result<Vec<Workflow>> {
        let mut all: BTreeMap<String, Workflow> = BUILT_IN
            .iter()
            .map(|&(name, text)| {
                let w = Workflow {
                    name: name.to_owned(),
                    text: text.to_owned(),
                    built_in: true,
                    saved: false,
                };
                (name.to_owned(), w)
            })
            .collect();
        let saved: Vec<(String, String)> = db::rows(
            &self.conn,
            &format!(
                "SELECT substr(key, {}), value FROM meta WHERE key LIKE '{WORKFLOW}%'",
                WORKFLOW.len() + 1
            ),
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        for (name, text) in saved {
            let w = Workflow {
                built_in: built_in(&name).is_some(),
                name: name.clone(),
                text,
                saved: true,
            };
            all.insert(name, w);
        }
        Ok(all.into_values().collect())
    }

    /// The workflow `name`; refused, with the names there are, when there is
    /// none.
    pub fn workflow(&self, name: &str) -> Result<Workflow> {
        let name = name.trim();
        let all = self.workflows()?;
        if let Some(w) = all.iter().find(|w| w.name == name) {
            return Ok(w.clone());
        }
        let names: Vec<&str> = all.iter().map(|w| w.name.as_str()).collect();
        Err(Error::invalid(format!(
            "no workflow {name:?}: there are {}",
            names.join(", ")
        )))
    }

    /// Saves `text` as the workflow `name`, in place of the one there. The
    /// text nomd brings under that name is not saved: it goes on following
    /// the binary. Returns `false` when nothing changed.
    pub fn set_workflow(&mut self, name: &str, text: &str) -> Result<bool> {
        let name = name.trim();
        let word = name.starts_with(|c: char| c.is_ascii_lowercase())
            && name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
        if !word || name.len() > WORKFLOW_NAME_MAX_CHARS {
            return Err(Error::invalid(format!(
                "the name of a workflow is typed as a command: lowercase letters (a to z), digits \
                 and hyphens, beginning with a letter, {WORKFLOW_NAME_MAX_CHARS} at most"
            )));
        }
        let text = lf(text.trim());
        if text.is_empty() {
            return Err(Error::invalid("the text of a workflow cannot be empty"));
        }
        secrets::refuse("the workflow's text", &text)?;
        let chars = text.chars().count();
        if chars > WORKFLOW_MAX_CHARS {
            return Err(Error::invalid(format!(
                "the workflow has {chars} characters, more than {WORKFLOW_MAX_CHARS}: keep what \
                 the agent is to do, and point to items or rules for the rest"
            )));
        }
        let new = (built_in(name) != Some(text.as_str())).then_some(text.as_str());
        self.write(|w| w.set_project("workflow", &key(name), new))
    }

    /// Removes the saved workflow `name`: gone, or back to the one nomd
    /// brings. Refused when none is saved under that name.
    pub fn remove_workflow(&mut self, name: &str) -> Result<()> {
        let found = self.workflow(name)?;
        if !found.saved {
            return Err(Error::invalid(format!(
                "the workflow {} is the one nomd brings, which stays: save another text under its \
                 name to change it",
                found.name
            )));
        }
        self.write(|w| w.set_project("workflow", &key(&found.name), None))?;
        Ok(())
    }
}

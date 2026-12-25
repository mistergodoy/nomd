//! `nomd rule`: the project's rules.

use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use nomd_core::{RulePatch, RuleTrigger, Store, render};

use crate::changes::triggers_line;
use crate::cli::RuleCommand;
use crate::hook;
use crate::output::{out, outln};
use crate::similar::{self, Via};

/// `nomd rule`, on the database `db`; `root` is the root of the project, asked
/// only when the hook on shell commands may be needed.
pub(super) fn run(
    store: &mut Store,
    command: RuleCommand,
    db: &Path,
    root: impl Fn() -> PathBuf,
) -> Result<()> {
    match command {
        RuleCommand::Add {
            text,
            scope,
            always,
            when,
            when_cmd,
        } => {
            let triggers = RuleTrigger::list(&when, &when_cmd);
            // Asked what it contradicts before it is written (#515), its text
            // checked first (#245).
            store.check_new_rule(&scope, &text, always, &triggers)?;
            let judge = similar::from_env();
            let read = similar::new_rule(store, &text, judge.is_some()).read(judge.as_deref());
            let id = store.create_rule_with(&scope, &text, always, &triggers)?;
            outln!("created rule R{id}");
            out!("{}", read.notes(id, (&text, None), Via::Cli));
            unused_words_note(store, id)?;
            ensure_shell_hook(&root(), db, &triggers);
        }
        RuleCommand::Edit {
            id,
            text,
            scope,
            always,
        } => {
            let patch = RulePatch {
                text,
                scope,
                always,
                ..Default::default()
            };
            if patch.is_empty() {
                bail!("give what changes: `nomd rule edit --help` lists the options");
            }
            if store.update_rule(id, patch)? {
                outln!("updated R{id}");
            } else {
                outln!("R{id}: nothing changed");
            }
            if always == Some(true) {
                unused_words_note(store, id)?;
            }
        }
        RuleCommand::When {
            id,
            words,
            commands,
        } => {
            let triggers = RuleTrigger::list(&words, &commands);
            store.set_rule_triggers(id, &triggers)?;
            outln!("{}", triggers_line(id, &triggers));
            unused_words_note(store, id)?;
            ensure_shell_hook(&root(), db, &store.active_triggers(id)?);
        }
        RuleCommand::Ls { all } => out!("{}", render::rule_list(&store.list_rules(all)?)),
        RuleCommand::Off { id } => {
            store.set_rule_active(id, false)?;
            outln!("R{id} deactivated");
        }
        RuleCommand::On { id } => {
            store.set_rule_active(id, true)?;
            outln!("R{id} activated");
            ensure_shell_hook(&root(), db, &store.active_triggers(id)?);
        }
    }
    Ok(())
}

/// Says that the words of `always` rule `id` change nothing (#604).
fn unused_words_note(store: &Store, id: i64) -> Result<()> {
    if let Some(note) = store.unused_words_note(id)? {
        outln!("{note}");
    }
    Ok(())
}

/// A command trigger needs the hook on shell commands: added where nomd's
/// hooks are, and the note about it ([`hook::ensure_shell_hook`]).
fn ensure_shell_hook(root: &Path, db: &Path, triggers: &[RuleTrigger]) {
    if let Some(note) = hook::ensure_shell_hook(root, db, triggers) {
        outln!("{note}");
    }
}

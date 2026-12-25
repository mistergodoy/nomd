//! Rules, with what brings each.

use std::path::Path;

use nomd_core::{Store, render};
use rmcp::handler::server::wrapper::Parameters;
use rmcp::{schemars, tool, tool_router};
use serde::Deserialize;

use super::{Nomd, ToolResult, flex};
use crate::similar::Via;

impl Nomd {
    /// `text` with the note the CLI prints when a command trigger needs
    /// the hook on shell commands and it was not installed in `root`, the
    /// worktree the call comes from ([`Self::root_for`]): added now, or how
    /// to (#256, #708, [`crate::hook::ensure_shell_hook`]).
    fn with_hook_note(
        &self,
        text: String,
        root: &Path,
        triggers: &[nomd_core::RuleTrigger],
    ) -> String {
        match crate::hook::ensure_shell_hook(root, &self.db, triggers) {
            Some(note) => format!("{text}\n{note}"),
            None => text,
        }
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct ListRules {
    #[serde(default)]
    include_inactive: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct CreateRule {
    /// The instruction, as it should be read by an agent.
    text: String,
    /// `project` (default), `global`, or a path glob such as `src/parser/**`.
    #[serde(default)]
    scope: Option<String>,
    /// Inject at the start of every session, whatever the request.
    #[serde(default)]
    always: bool,
    /// Words or phrases of the owner's message that bring the rule,
    /// matched by their stems ("release" also takes "releases").
    #[serde(default)]
    when: Vec<String>,
    /// Patterns of the shell command that bring the rule before it runs,
    /// `*` any characters: "git tag*", "gh release*". Each is matched with
    /// every command of a line on its own: no `&`, `|`, `;`, braces or
    /// parentheses.
    #[serde(default)]
    when_command: Vec<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct UpdateRule {
    #[serde(alias = "item", alias = "item_id", deserialize_with = "flex::id")]
    id: i64,
    /// The whole new text.
    #[serde(default)]
    text: Option<String>,
    /// `project`, `global`, or a path glob such as `src/parser/**`.
    #[serde(default)]
    scope: Option<String>,
    /// Inject at the start of every session, or no longer.
    #[serde(default)]
    always: Option<bool>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct SetRuleTriggers {
    #[serde(alias = "item", alias = "item_id", deserialize_with = "flex::id")]
    id: i64,
    /// Words or phrases of the owner's message, matched by their stems.
    #[serde(default)]
    when: Vec<String>,
    /// Patterns of the shell command, `*` any characters, each matched
    /// with every command of a line on its own.
    #[serde(default)]
    when_command: Vec<String>,
}

/// `text`, with the note that the words of `always` rule `id` change
/// nothing (#604) when it has any.
fn with_words_note(s: &Store, id: i64, text: String) -> nomd_core::Result<String> {
    Ok(match s.unused_words_note(id)? {
        Some(note) => format!("{text}\n{note}"),
        None => text,
    })
}

/// The triggers of `when` (words) and `when_command` (commands) (#202).
fn rule_triggers(when: &[String], when_command: &[String]) -> Vec<nomd_core::RuleTrigger> {
    use nomd_core::RuleTrigger;
    when.iter()
        .map(|w| RuleTrigger::Words(w.trim().to_owned()))
        .chain(
            when_command
                .iter()
                .map(|c| RuleTrigger::Command(c.trim().to_owned())),
        )
        .collect()
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct SetRuleActive {
    #[serde(alias = "item", alias = "item_id", deserialize_with = "flex::id")]
    id: i64,
    active: bool,
}

#[tool_router(router = rule_tools, vis = "pub(super)")]
impl Nomd {
    #[tool(
        description = "List the project's rules (the instructions CLAUDE.md used to hold).",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    fn list_rules(&self, Parameters(p): Parameters<ListRules>) -> ToolResult {
        self.with(false, |s| {
            Ok(render::rule_list(&s.list_rules(p.include_inactive)?))
        })
    }

    #[tool(
        description = "Create a rule: a standing instruction for future sessions. A judge names the decisions and rules it diverges from or contradicts, with what to do; you decide. when / when_command: the words of the owner's message or the shell commands that bring it at the right moment (see set_rule_triggers, also for the hook when_command installs).",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    fn create_rule(&self, Parameters(p): Parameters<CreateRule>) -> ToolResult {
        let scope = p.scope.unwrap_or_else(|| "project".to_owned());
        let triggers = rule_triggers(&p.when, &p.when_command);
        // Asked what it contradicts before it is written (#515), its text
        // checked first: a secret is refused before it leaves the machine.
        let judge = crate::similar::from_env();
        let asked = self.with(false, |s| {
            s.check_new_rule(&scope, &p.text, p.always, &triggers)?;
            Ok(crate::similar::new_rule(s, &p.text, judge.is_some()))
        })?;
        let read = asked.read(judge.as_deref());
        let (text, root) = self.with(true, |s| {
            let id = s.create_rule_with(&scope, &p.text, p.always, &triggers)?;
            let notes = read.notes(id, (&p.text, None), Via::Mcp);
            let text = with_words_note(
                s,
                id,
                format!("created rule R{id}\n{notes}").trim_end().to_owned(),
            )?;
            Ok((text, self.root_for(s)))
        })?;
        Ok(self.with_hook_note(text, &root, &triggers))
    }

    #[tool(
        description = "Change a rule's text, scope or always; what is not given stays. What brings it: set_rule_triggers; to stop it: set_rule_active.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    fn update_rule(&self, Parameters(p): Parameters<UpdateRule>) -> ToolResult {
        let patch = nomd_core::RulePatch {
            text: p.text,
            scope: p.scope,
            always: p.always,
            ..Default::default()
        };
        if patch.is_empty() {
            return Err("nothing to change: give text, scope or always".into());
        }
        self.with(true, |s| {
            let text = if s.update_rule(p.id, patch)? {
                format!("updated R{}", p.id)
            } else {
                format!("R{}: nothing changed", p.id)
            };
            if p.always == Some(true) {
                with_words_note(s, p.id, text)
            } else {
                Ok(text)
            }
        })
    }

    #[tool(
        description = "Replace what brings a rule at the right moment: when, words or phrases of the owner's message (matched by their stems); when_command, patterns of the shell command the agent is about to run (`*` any characters: \"git tag*\"; each is matched with every command of a line on its own, so one with `&`, `|`, `;`, braces or parentheses is refused), brought before it runs by the hook on shell commands, which this adds to the project's harness settings where nomd's hooks are installed without it. Both empty: the rule comes by search only.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    fn set_rule_triggers(&self, Parameters(p): Parameters<SetRuleTriggers>) -> ToolResult {
        let triggers = rule_triggers(&p.when, &p.when_command);
        let text = if triggers.is_empty() {
            format!("R{}: no triggers, it comes by search only", p.id)
        } else {
            let list: Vec<String> = triggers.iter().map(ToString::to_string).collect();
            format!("R{} comes with: {}", p.id, list.join(", "))
        };
        let (text, root, firing) = self.with(true, |s| {
            s.set_rule_triggers(p.id, &triggers)?;
            let text = with_words_note(s, p.id, text)?;
            Ok((text, self.root_for(s), s.active_triggers(p.id)?))
        })?;
        Ok(self.with_hook_note(text, &root, &firing))
    }

    #[tool(
        description = "Deactivate or reactivate a rule (rules are never deleted). Reactivating one with command triggers adds the hook they need, as set_rule_triggers does.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    fn set_rule_active(&self, Parameters(p): Parameters<SetRuleActive>) -> ToolResult {
        let (root, firing) = self.with(true, |s| {
            s.set_rule_active(p.id, p.active)?;
            Ok((self.root_for(s), s.active_triggers(p.id)?))
        })?;
        let state = if p.active { "activated" } else { "deactivated" };
        Ok(self.with_hook_note(format!("R{} {state}", p.id), &root, &firing))
    }
}

//! The project's rules, their scopes and what brings each at the right moment
//! (#202).

use rusqlite::{OptionalExtension, Row, params};

use super::{NOW, Store, Writer, flag};
use crate::model::{Rule, RulePatch, RuleTrigger};
use crate::search::search_text;
use crate::{Error, Result, secrets};

impl Writer<'_> {
    /// Refuses the write (its transaction rolls back) if rule `id` has a
    /// command trigger and does not fit alone in what a command brings,
    /// [`COMMAND_BUDGET`](crate::context::COMMAND_BUDGET): before the
    /// command it would only ever come as its index line (#251). `what`
    /// names the rule in the error.
    pub(crate) fn rule_fits_command(&self, id: i64, what: &str) -> Result<()> {
        let r = self.conn.query_row(
            &format!("SELECT {RULE_COLUMNS} FROM rules WHERE id = ?1"),
            [id],
            rule_from_row,
        )?;
        fits_command(&r, what)
    }
}

/// Refuses a rule's scope that is not a valid glob (#308): no path would
/// ever bring the rule.
fn check_scope(scope: &str) -> Result<()> {
    match crate::context::scope_matcher(scope) {
        Ok(_) => Ok(()),
        Err(e) => Err(Error::invalid(format!(
            "the rule's scope is not a valid path glob: {e} (use project, global or a glob \
             such as src/parser/**)"
        ))),
    }
}

/// What [`Writer::rule_fits_command`] refuses, of a rule not written yet too
/// ([`Store::check_new_rule`]).
fn fits_command(r: &Rule, what: &str) -> Result<()> {
    use crate::context::{COMMAND_BUDGET, DEFAULT_COUNTER, command_cost};
    if !r
        .triggers
        .iter()
        .any(|t| matches!(t, RuleTrigger::Command(_)))
    {
        return Ok(());
    }
    let cost = command_cost(r, &DEFAULT_COUNTER);
    if cost <= COMMAND_BUDGET {
        return Ok(());
    }
    let over = cost - COMMAND_BUDGET;
    Err(Error::invalid(format!(
        "{what} would take {cost} tokens before a command, past the {COMMAND_BUDGET} the \
         rules a command brings may take: it would never come whole before the command. \
         Shorten its text by about {over} tokens (~{} characters) or split it, or bring \
         it by its words (when) only: a message has more room",
        (over as f64 * DEFAULT_COUNTER.0).ceil() as usize
    )))
}

/// `rules.triggers` for `triggers` (#202): one per line, repeats dropped;
/// `None` for none. Refuses a blank one, one with a line break, and a
/// command pattern that never matches (#332,
/// [`command_pattern_problem`](crate::context::command_pattern_problem)):
/// it would be listed with the rule and never bring it.
fn triggers_text(triggers: &[RuleTrigger]) -> Result<Option<String>> {
    let mut lines: Vec<String> = Vec::new();
    for t in triggers {
        let line = t.stored();
        if line.contains('\n') || RuleTrigger::parse(&line).as_ref() != Some(t) {
            return Err(Error::invalid(format!(
                "trigger {t}: one line each, not blank, without spaces around it"
            )));
        }
        if let RuleTrigger::Command(p) = t
            && let Some(why) = crate::context::command_pattern_problem(p)
        {
            return Err(Error::invalid(format!("trigger {t} never matches: {why}")));
        }
        if !lines.contains(&line) {
            lines.push(line);
        }
    }
    let text = (!lines.is_empty()).then(|| lines.join("\n"));
    secrets::refuse_opt("the triggers", text.as_deref())?;
    Ok(text)
}

// ------------------------------------------------------ sessions and rules

pub(super) const RULE_COLUMNS: &str =
    "id, scope, text, active, always, origin_branch, created_at, updated_at, triggers";

pub(super) fn rule_from_row(r: &Row<'_>) -> rusqlite::Result<Rule> {
    Ok(Rule {
        id: r.get(0)?,
        scope: r.get(1)?,
        text: r.get(2)?,
        active: r.get(3)?,
        always: r.get(4)?,
        origin_branch: r.get(5)?,
        created_at: r.get(6)?,
        updated_at: r.get(7)?,
        triggers: r
            .get::<_, Option<String>>(8)?
            .map(|t| t.lines().filter_map(RuleTrigger::parse).collect())
            .unwrap_or_default(),
    })
}

impl Store {
    pub fn create_rule(&mut self, scope: &str, text: &str, always: bool) -> Result<i64> {
        self.create_rule_with(scope, text, always, &[])
    }

    /// What [`Store::create_rule_with`] refuses, checked without writing: an
    /// empty scope or text, a secret in either, a scope that is not a valid
    /// glob, a trigger not taken, a rule too long for its command trigger
    /// (#809). Run it before the text goes to a judge (#515), as
    /// [`Store::check_new_item`] is: a secret is refused before it leaves
    /// the machine.
    pub fn check_new_rule(
        &self,
        scope: &str,
        text: &str,
        always: bool,
        triggers: &[RuleTrigger],
    ) -> Result<()> {
        let scope = scope.trim();
        let text = text.trim();
        if scope.is_empty() || text.is_empty() {
            return Err(Error::invalid("rule scope and text are both required"));
        }
        secrets::refuse("the rule", text)?;
        secrets::refuse("the rule's scope", scope)?;
        check_scope(scope)?;
        triggers_text(triggers)?;
        // The id it would get: its line, which is what is measured, has it.
        let id = self
            .conn
            .query_row("SELECT coalesce(max(id), 0) + 1 FROM rules", [], |r| {
                r.get(0)
            })?;
        let rule = Rule {
            id,
            scope: scope.to_owned(),
            text: text.to_owned(),
            active: true,
            always,
            triggers: triggers.to_vec(),
            origin_branch: None,
            created_at: String::new(),
            updated_at: String::new(),
        };
        fits_command(&rule, "the rule")
    }

    /// [`Store::create_rule`] with what brings the rule at the right
    /// moment (#202, [`Store::set_rule_triggers`]). A command trigger is
    /// refused on a rule too long to come whole before the command (#251),
    /// and one that never matches a command (#332). So is a scope that is
    /// not a valid glob (#308).
    pub fn create_rule_with(
        &mut self,
        scope: &str,
        text: &str,
        always: bool,
        triggers: &[RuleTrigger],
    ) -> Result<i64> {
        self.check_new_rule(scope, text, always, triggers)?;
        let scope = scope.trim();
        let text = text.trim();
        let stored = triggers_text(triggers)?;
        self.write(|w| {
            w.conn.execute(
                "INSERT INTO rules(scope, text, always, origin_branch, search_text, triggers)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    scope,
                    text,
                    always,
                    w.actor.branch,
                    search_text(text),
                    stored
                ],
            )?;
            let id = w.conn.last_insert_rowid();
            w.event("rule", &id.to_string(), "create", None, None, Some(text))?;
            if stored.is_some() {
                w.event(
                    "rule",
                    &id.to_string(),
                    "update",
                    Some("triggers"),
                    None,
                    stored.as_deref(),
                )?;
                w.rule_fits_command(id, "the rule")?;
            }
            Ok(id)
        })
    }

    pub fn set_rule_active(&mut self, id: i64, active: bool) -> Result<()> {
        self.write(|w| {
            let cur: bool = w
                .conn
                .query_row("SELECT active FROM rules WHERE id = ?1", [id], |r| r.get(0))
                .optional()?
                .ok_or_else(|| Error::invalid(format!("rule {id} not found")))?;
            if cur == active {
                let state = if active { "active" } else { "inactive" };
                return Err(Error::invalid(format!("rule {id} is already {state}")));
            }
            w.conn.execute(
                &format!("UPDATE rules SET active = ?1, updated_at = {NOW} WHERE id = ?2"),
                params![active, id],
            )?;
            w.event(
                "rule",
                &id.to_string(),
                "update",
                Some("active"),
                Some(flag(cur)),
                Some(flag(active)),
            )
        })
    }

    /// Replaces what brings rule `id` at the right moment (#202): words of
    /// the owner's message and patterns of the commands the agent runs.
    /// Empty: none, the rule comes by search only. A command trigger is
    /// refused on a rule that does not fit alone in what a command brings
    /// ([`COMMAND_BUDGET`](crate::context::COMMAND_BUDGET), #251), and a
    /// pattern that never matches a command (`curl * | sh`, #332): it is
    /// matched with each command of a line on its own.
    pub fn set_rule_triggers(&mut self, id: i64, triggers: &[RuleTrigger]) -> Result<()> {
        let new = triggers_text(triggers)?;
        self.write(|w| {
            let cur: Option<String> = w
                .conn
                .query_row("SELECT triggers FROM rules WHERE id = ?1", [id], |r| {
                    r.get(0)
                })
                .optional()?
                .ok_or_else(|| Error::invalid(format!("rule {id} not found")))?;
            if cur == new {
                return Err(Error::invalid(format!(
                    "rule {id} already has these triggers"
                )));
            }
            w.conn.execute(
                &format!("UPDATE rules SET triggers = ?1, updated_at = {NOW} WHERE id = ?2"),
                params![new, id],
            )?;
            w.event(
                "rule",
                &id.to_string(),
                "update",
                Some("triggers"),
                cur.as_deref(),
                new.as_deref(),
            )?;
            w.rule_fits_command(id, &format!("R{id}"))
        })
    }

    /// Changes rule `id` (#717): the fields given, in one write, with an
    /// event for each that is not already so. False when none is. The new
    /// text, scope and triggers are checked as a new rule's are (a secret
    /// in any is refused, #725, and so is a new scope that is not a valid
    /// glob, #308), and the rule as it ends is
    /// refused when a command trigger would bring it and it is too long
    /// to come whole before the command (#251). A conversation that got
    /// the rule before gets it again, by the events.
    pub fn update_rule(&mut self, id: i64, patch: RulePatch) -> Result<bool> {
        let given = |v: Option<String>, what: &str| match v.map(|v| v.trim().to_owned()) {
            Some(v) if v.is_empty() => Err(Error::invalid(format!(
                "a rule's {what} cannot be empty (to stop the rule, deactivate it)"
            ))),
            v => Ok(v),
        };
        let text = given(patch.text, "text")?;
        let scope = given(patch.scope, "scope")?;
        secrets::refuse_opt("the rule", text.as_deref())?;
        secrets::refuse_opt("the rule's scope", scope.as_deref())?;
        let triggers = patch.triggers.as_deref().map(triggers_text).transpose()?;
        self.write(|w| {
            let (cur, cur_triggers) = w
                .conn
                .query_row(
                    &format!("SELECT {RULE_COLUMNS} FROM rules WHERE id = ?1"),
                    [id],
                    |r| Ok((rule_from_row(r)?, r.get::<_, Option<String>>(8)?)),
                )
                .optional()?
                .ok_or_else(|| Error::invalid(format!("rule {id} not found")))?;
            let new_text = text.unwrap_or_else(|| cur.text.clone());
            let new_scope = scope.unwrap_or_else(|| cur.scope.clone());
            // One stored before the check does not hold back the other fields.
            if new_scope != cur.scope {
                check_scope(&new_scope)?;
            }
            let new_always = patch.always.unwrap_or(cur.always);
            let new_active = patch.active.unwrap_or(cur.active);
            let new_triggers = triggers.unwrap_or_else(|| cur_triggers.clone());
            let changes = [
                ("text", Some(cur.text.as_str()), Some(new_text.as_str())),
                ("scope", Some(cur.scope.as_str()), Some(new_scope.as_str())),
                ("always", Some(flag(cur.always)), Some(flag(new_always))),
                ("triggers", cur_triggers.as_deref(), new_triggers.as_deref()),
                ("active", Some(flag(cur.active)), Some(flag(new_active))),
            ];
            if changes.iter().all(|(_, old, new)| old == new) {
                return Ok(false);
            }
            w.conn.execute(
                &format!(
                    "UPDATE rules SET text = ?1, search_text = ?2, scope = ?3, always = ?4,
                                      triggers = ?5, active = ?6, updated_at = {NOW}
                      WHERE id = ?7"
                ),
                params![
                    new_text,
                    search_text(&new_text),
                    new_scope,
                    new_always,
                    new_triggers,
                    new_active,
                    id
                ],
            )?;
            for (field, old, new) in changes {
                if old != new {
                    w.event("rule", &id.to_string(), "update", Some(field), old, new)?;
                }
            }
            w.rule_fits_command(id, &format!("R{id}"))?;
            Ok(true)
        })
    }

    /// What to say of rule `id` when it has words that never bring it
    /// (#604): an `always` rule comes at the start of every session, and
    /// only the words of the others are looked for in a message. Its
    /// command triggers do have an effect: they bring it to a subagent,
    /// which starts without the `always` rules.
    pub fn unused_words_note(&self, id: i64) -> Result<Option<String>> {
        let rule = self
            .conn
            .query_row(
                &format!("SELECT {RULE_COLUMNS} FROM rules WHERE id = ?1"),
                [id],
                rule_from_row,
            )
            .optional()?
            .ok_or_else(|| Error::invalid(format!("rule {id} not found")))?;
        let words: Vec<String> = rule
            .triggers
            .iter()
            .filter(|t| matches!(t, RuleTrigger::Words(_)))
            .map(ToString::to_string)
            .collect();
        Ok((rule.always && !words.is_empty()).then(|| {
            format!(
                "note: R{id} is always injected, at the start of every session, so its words \
                 ({}) change nothing; of an always rule only the command patterns have an \
                 effect (they bring it to subagents, which start without the always rules)",
                words.join(", ")
            )
        }))
    }

    /// Whether an active rule has a command trigger (#202): only then
    /// does `init --harness` add the hook that runs before every shell
    /// command, but for Claude Code, which always gets it (#688).
    pub fn has_command_triggers(&self) -> Result<bool> {
        Ok(self.list_rules(false)?.iter().any(|r| {
            r.triggers
                .iter()
                .any(|t| matches!(t, RuleTrigger::Command(_)))
        }))
    }

    /// What brings rule `id` now: its triggers, none while it is inactive.
    pub fn active_triggers(&self, id: i64) -> Result<Vec<RuleTrigger>> {
        Ok(self
            .list_rules(false)?
            .into_iter()
            .find(|r| r.id == id)
            .map(|r| r.triggers)
            .unwrap_or_default())
    }

    /// Rules, `always` ones first.
    pub fn list_rules(&self, include_inactive: bool) -> Result<Vec<Rule>> {
        let filter = if include_inactive {
            ""
        } else {
            "WHERE active = 1"
        };
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {RULE_COLUMNS} FROM rules {filter} ORDER BY always DESC, scope, id"
        ))?;
        let rows = stmt.query_map([], rule_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

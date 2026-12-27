//! The rules a message or a shell command brings.
//!
//! Rules per prompt: `always` rules not yet given, path-scoped rules whose
//! glob matches a path in the prompt (8) or in the diff (4), and any rule,
//! whatever its scope, found by the search under the same criterion.
//! For rules, the diff includes the files of the commits not pushed yet
//! (`git::unpushed_files`, #170): the work a rule is about does not end at
//! the commit. The start lists every rule that is not `always` in one line
//! (the start of its text, recorded as `title_only`), so it is known even
//! when no message points at it.
//!
//! A rule's triggers bring it at the right moment (#202, `rules.triggers`,
//! the `trigger` signal, 8, strong: no judge). Its words or phrases come
//! when the message has them, by their stems and in order
//! (`words_trigger`), whatever the search ranking made of the rule's own
//! text (the release rule of #170). Its command patterns come before the
//! agent runs a matching shell command ([`command_matches`]): the
//! PreToolUse hook on shell commands (Bash, PowerShell, Monitor, #264)
//! calls [`Store::context_command`], the one moment of a `/goal` with no
//! message from the owner. A pattern matches each command the line runs,
//! as Bash or PowerShell chains them ([`Shell`], #458): after `;`, `&&`,
//! `|`, a new line, `then`, `do` or inside `if ($?) { … }`, and never in
//! quoted text, a comment or a here-document. So a pattern with one of
//! these separators (`curl * | sh`) or a keyword in front never matches,
//! and `create_rule` and `set_rule_triggers` refuse it
//! (`command_pattern_problem`, #332). That hook runs before every shell
//! command, so outside Claude Code (where it also says whose each nomd in
//! the command is, #688) it is installed only when a rule has a command
//! trigger. It finds the database from the `.git` entries (with git only
//! when they lead to none, or git's environment sets the repository), and
//! costs a process and a read of the rules (measured on Windows in December
//! 2026, release build, the real database: 24 ms median, 26 ms p90, against
//! 16 ms for the bare process; each git call would add about 40 ms).

use std::path::Path;

use globset::{Glob, GlobMatcher};

use super::Context;
use super::budget::TokenCounter;
use super::builder::{Builder, Target, message_start};
use super::matching::{Message, path_signal, text_rules};
use super::shell::{Shell, command_matches};
use super::signal::{ALWAYS_RULE, Score, Scores, Signal, TRIGGER};
use crate::model::{Rule, RuleTrigger};
use crate::{Result, Store, render};

/// Characters of a rule's text where it is only named
/// ([`rule_index_line`]): the start's list (#170) and the index of what did
/// not fit (#251).
const RULE_INDEX_CHARS: usize = 100;

/// Opens the rules a command brings (#202).
const COMMAND_PREAMBLE: &str = "nomd: project rules for the command you are about to run:";

/// What the rules a command brings may take: a few rules. A rule with a
/// command trigger fits in it alone (`command_cost`), checked when it is
/// written (#251).
pub const COMMAND_BUDGET: usize = 600;

/// What the context of a command takes with rule `r` alone in it: the
/// preamble, the heading and the rule's line, counted as
/// [`Store::context_command`] counts them. Over [`COMMAND_BUDGET`], the
/// rule never comes whole before the command, only its index line, so
/// [`Store::create_rule_with`] and [`Store::set_rule_triggers`] refuse a
/// command trigger on it (#251), as the start's budget is checked when
/// the brief and the handoffs are written (#172).
pub(crate) fn command_cost(r: &Rule, counter: &dyn TokenCounter) -> usize {
    counter.tokens(&format!("{COMMAND_PREAMBLE}\n"))
        + counter.tokens("## rules\n")
        + counter.tokens(&format!("{}\n", render::rule_line(r)))
}

/// What matches the paths a rule's scope is about: `None` for `project`
/// and `global`, which are about no path. An error is a scope that is not
/// a valid glob: the rule would never come by a path (#308).
pub(crate) fn scope_matcher(
    scope: &str,
) -> std::result::Result<Option<GlobMatcher>, globset::Error> {
    if matches!(scope, "global" | "project") {
        return Ok(None);
    }
    Ok(Some(Glob::new(scope)?.compile_matcher()))
}

/// A rule's line where it is only named (#251): the index of what did not
/// fit and the start's list of the rules that are not `always` (#170). Its
/// id, its scope and the start of its text, never the whole text: a rule
/// that did not fit whole would not fit as its own index line either, and
/// would only be counted in "… and N more".
pub(super) fn rule_index_line(r: &Rule) -> String {
    format!(
        "R{} ({}): {}",
        r.id,
        r.scope,
        crate::text::cut(&r.text, RULE_INDEX_CHARS)
    )
}

/// Gives rule `r`, unless the conversation has it: whole, or in the index
/// when it does not fit.
pub(super) fn give_rule(b: &mut Builder<'_>, r: &Rule, score: &Score) -> Result<()> {
    if !push_rule(b, r, score)? {
        b.index(rule_index_line(r), Target::Rule(r.id));
    }
    Ok(())
}

/// Gives rule `r`, unless the conversation has it. Returns whether it has it
/// now: `false` when it did not fit.
pub(super) fn push_rule(b: &mut Builder<'_>, r: &Rule, score: &Score) -> Result<bool> {
    let t = Target::Rule(r.id);
    Ok(b.already(t, &r.updated_at)? || b.push(&render::rule_line(r), t, score))
}

/// The stems of a message's words, in order, as the search stores them.
fn message_stems(text: &str) -> Vec<String> {
    crate::search::search_text(text)
        .split_whitespace()
        .map(str::to_owned)
        .collect()
}

/// Whether `stems` (a message's, [`message_stems`]) has the trigger's
/// words, by their stems and in order (#202): "release" takes
/// "releases", "cria a release" needs the three.
fn words_trigger(trigger: &str, stems: &[String]) -> bool {
    let want = message_stems(trigger);
    !want.is_empty() && stems.windows(want.len()).any(|w| w == want.as_slice())
}

impl Store {
    /// The rules in force, and what brings each with the message.
    pub(super) fn message_rules(&self, message: &Message<'_>) -> Result<(Vec<Rule>, Scores)> {
        let rules = self.list_rules(false)?;
        let mut scores = Scores::default();
        // A path-scoped rule is about the work, which does not end at the
        // commit: the files of the commits not pushed yet count as changed
        // for rules (#170), not for items (there would be too many).
        let mut changed = message.changed.to_vec();
        if rules.iter().any(|r| !r.always)
            && let Some(w) = self.actor().worktree.as_deref()
        {
            changed.extend(crate::git::unpushed_files(Path::new(w)));
        }
        for r in &rules {
            if r.always {
                scores.add(r.id, ALWAYS_RULE, Signal::AlwaysRule);
                continue;
            }
            // An invalid scope, stored before they were refused (#308), does
            // not take the context down: `nomd verify` names it.
            let Ok(Some(scope)) = scope_matcher(&r.scope) else {
                continue;
            };
            if let Some((points, signal, _)) =
                path_signal(&message.paths, &changed, |p| scope.is_match(p))
            {
                // Its scope was written for its files: never shared.
                scores.add_path(r.id, points, signal, 1);
            }
        }
        for (id, points) in text_rules(self.connection(), message.text)? {
            scores.add(id, points, Signal::Text);
        }
        // A rule's words in the message bring it whatever the ranking of
        // the search did with them (#202, the release of #170).
        let stems = message_stems(message.text);
        for r in rules.iter().filter(|r| !r.always) {
            if r.triggers
                .iter()
                .any(|t| matches!(t, RuleTrigger::Words(w) if words_trigger(w, &stems)))
            {
                scores.add(r.id, TRIGGER, Signal::Trigger);
            }
        }
        Ok((rules, scores))
    }

    /// The rules a shell command brings (#202): those with a command
    /// trigger it matches ([`command_matches`], read as `shell` writes it),
    /// each once per conversation (until it changes or the context starts
    /// over), within `budget`. The PreToolUse hook on shell commands sends
    /// it before the command runs. Recorded as a message's context, via the
    /// hook (`set_context_via`).
    pub fn context_command(
        &mut self,
        command: &str,
        shell: Shell,
        budget: usize,
        counter: &dyn TokenCounter,
    ) -> Result<Context> {
        self.check_atomic()?;
        let mark = self.event_mark()?;
        let rules: Vec<Rule> = self
            .list_rules(false)?
            .into_iter()
            .filter(|r| {
                r.triggers.iter().any(
                    |t| matches!(t, RuleTrigger::Command(p) if command_matches(p, command, shell)),
                )
            })
            .collect();
        if rules.is_empty() {
            return Ok(Context::default());
        }
        let mut b = Builder::new(self, counter, "prompt", budget, mark, COMMAND_PREAMBLE)?;
        b.message = Some(message_start(&format!("$ {command}")));
        b.section("rules");
        for r in &rules {
            give_rule(&mut b, r, &Score::of(TRIGGER, Signal::Trigger))?;
        }
        b.finish(false)
    }
}

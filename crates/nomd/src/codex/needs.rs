//! What nomd's hook of each event must run for in Codex, and what of it the
//! hooks already there leave out.

use super::matcher::{Matcher, all_but};
use super::server::SERVER;
use crate::harness::Harness;
use crate::hook::{self, Event, PROGRAM};

/// The SessionStart hook's matcher: every source Codex runs it for
/// (`SessionStartSource`, `hooks/src/events/session_start.rs` of
/// rust-v0.178.0), each by its name. `startup` and `clear` open a session;
/// `resume` takes one up; `compact` opens a new context window. `fork` is a
/// thread forked by the user (`/fork`): a new id, so a new session of nomd's,
/// whose conversation has its parent's start but not one of its own; without
/// the hook its first message would open the session and say the start failed
/// (`hook::starts::MISSED_START`). A subagent's fork runs SubagentStart
/// instead. Named one by one, not `*`: a source Codex adds later does not run
/// nomd's start until nomd knows it.
pub(super) const START_MATCHER: &str = "startup|resume|clear|compact|fork";

/// Whether the hook handler `handler` runs nomd's Codex hook for `event`
/// here: the command Codex runs for it on this system ([`command_on`]) is
/// the words of [`command`](super::hooks::command), with any spacing.
fn runs(handler: &serde_json::Value, event: Event) -> bool {
    command_on(handler, cfg!(windows)).is_some_and(|c| {
        c.split_whitespace()
            .eq(std::iter::once(PROGRAM).chain(Harness::Codex.hook_args(event)))
    })
}

/// The command Codex runs for the hook handler `handler`, on Windows
/// (`windows`) or elsewhere: on Windows its `commandWindows` (or
/// `command_windows`, the other name Codex reads it by) when it has one, in
/// place of its `command` (`append_matcher_groups`,
/// `hooks/src/engine/discovery.rs` of rust-v0.178.0). Review of 8739e19: a
/// `command` of nomd's under a `commandWindows` of something else does not
/// run nomd on Windows, and a `commandWindows` of nomd's under a `command`
/// of a Unix script does.
pub(super) fn command_on(handler: &serde_json::Value, windows: bool) -> Option<&str> {
    let own = windows
        .then(|| {
            ["commandWindows", "command_windows"]
                .into_iter()
                .find_map(|k| handler.get(k).filter(|c| !c.is_null()))
        })
        .flatten();
    own.unwrap_or(&handler["command"]).as_str()
}

/// Whether the group `group` (of `hooks.<Event>`) has a handler that runs
/// nomd's Codex hook for `event`.
fn has_nomds(group: &serde_json::Value, event: Event) -> bool {
    group["hooks"]
        .as_array()
        .is_some_and(|hs| hs.iter().any(|h| runs(h, event)))
}

/// SessionEnd's reason, the one Codex gives (`SESSION_END_REASON`,
/// `hooks/src/events/session_end.rs` of rust-v0.178.0): what its matcher
/// is matched against.
const SESSION_END_REASON: &str = "other";

/// What Codex matches a group's matcher against, for one thing nomd's hook
/// of an event runs for ([`Need`]).
enum Inputs {
    /// Nothing: Codex runs each group of the event whatever its matcher
    /// (UserPromptSubmit, Stop: `matcher_pattern_for_event`,
    /// `hooks/src/events/common.rs` of rust-v0.178.0).
    Ignored,
    /// Each of these names, the whole of what nomd's hook runs for, a set
    /// nomd lists: Codex's sources of SessionStart (`SessionStartSource`;
    /// one Codex adds later is left out on purpose, [`START_MATCHER`]), its
    /// one reason of SessionEnd ([`SESSION_END_REASON`]), this nomd's
    /// tools, `Bash`. A matcher is matched against each, so what it leaves
    /// out is known by name, and a group of those names runs nomd's hook
    /// once for each. A tool a later nomd adds is that nomd's to complete
    /// (its `init` finds it left out), as nomd's own `mcp__nomd__.*` takes
    /// it in already.
    Names(Vec<String>),
    /// Every name of a set nomd cannot list: a subagent's type
    /// (`agent_type`), one of Codex's (`default`, `explorer`, `worker`,
    /// `agent/role.rs` of rust-v0.178.0) or the name of any agent the user
    /// defines (`reviewer`). No names tried show that a matcher covers it
    /// (review of b6794c0): only its structure does ([`Matcher::every`]).
    Every,
}

/// One thing nomd's hook of an event runs for in Codex: what Codex matches
/// a matcher against for it, and the matcher nomd writes for it.
pub(super) struct Need {
    inputs: Inputs,
    /// The matcher nomd writes for all of it: none, a pattern
    /// (`mcp__nomd__.*`, which also takes nomd's tools to come), or names.
    pub(super) matcher: Option<&'static str>,
}

/// What [`Need::left`] found.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Left<'a> {
    /// Nothing: nomd's hooks run for all of it.
    Nothing,
    /// All of it: no group with nomd's hook runs for any of it, or none
    /// has nomd's hook.
    All,
    /// These names of [`Inputs::Names`].
    Some(Vec<&'a str>),
    /// For [`Inputs::Every`]: every name but these, the ones nomd's groups
    /// of names (`worker`, `default|explorer`) run for.
    AllBut(Vec<String>),
    /// For [`Inputs::Every`]: some, which nomd can neither tell nor list,
    /// under a regular expression it cannot tell matches every name
    /// ([`Matcher::every`]).
    Unknown,
}

impl Need {
    fn names(inputs: Vec<String>, matcher: Option<&'static str>) -> Need {
        Need {
            inputs: Inputs::Names(inputs),
            matcher,
        }
    }

    /// What of it the groups of `groups` with nomd's hook for `event` do
    /// not run for, as Codex matches their matchers ([`Matcher`]): between
    /// them, so that two groups of nomd's hook, each for some sources, run
    /// it for those. Of [`Inputs::Every`], by [`every_left`].
    pub(super) fn left(&self, groups: &[serde_json::Value], event: Event) -> Left<'_> {
        let nomds: Vec<Matcher> = groups
            .iter()
            .filter(|g| has_nomds(g, event))
            .map(Matcher::of)
            .collect();
        match &self.inputs {
            Inputs::Ignored if nomds.is_empty() => Left::All,
            Inputs::Ignored => Left::Nothing,
            Inputs::Names(inputs) => {
                let left: Vec<&str> = inputs
                    .iter()
                    .map(String::as_str)
                    .filter(|i| !nomds.iter().any(|m| m.matches(i)))
                    .collect();
                if left.is_empty() {
                    Left::Nothing
                } else if left.len() == inputs.len() {
                    Left::All
                } else {
                    Left::Some(left)
                }
            }
            Inputs::Every => every_left(&nomds),
        }
    }
}

/// What of every subagent type nomd's hook leaves out, under the matchers
/// `nomds` of its groups: nothing under one that matches every name
/// ([`Matcher::every`]); all of it under none that Codex loads; every type
/// but the names of its matchers of names, under those alone ([`all_but`]
/// makes the group for them). Under a regular expression that nomd cannot
/// tell matches every name, what it matches can be neither told nor
/// listed ([`Left::Unknown`]): `^(?:default|explorer|worker|my-.*)$`
/// leaves out a custom agent `reviewer`, and a group for the others would
/// run nomd's hook twice for some. Save one: the group nomd adds for every
/// type but the names of the others ([`all_but`] of them, the same names),
/// with which they run nomd's hook for every type, once. With one of those
/// names taken out of the others, it no longer does (the name's subagent
/// has no hook of nomd's), and it is a regular expression like any.
fn every_left(nomds: &[Matcher]) -> Left<'static> {
    if nomds.iter().any(Matcher::every) {
        return Left::Nothing;
    }
    let mut names: Vec<String> = Vec::new();
    let mut patterns: Vec<&str> = Vec::new();
    for m in nomds {
        match m {
            Matcher::Names(list) => names.extend(list.split('|').map(str::to_owned)),
            Matcher::Pattern(re) => patterns.push(re.as_str()),
            Matcher::All | Matcher::Invalid => {}
        }
    }
    match patterns[..] {
        [] if names.is_empty() => Left::All,
        [] => Left::AllBut(names),
        [p] if !names.is_empty() && p == all_but(&names) => Left::Nothing,
        _ => Left::Unknown,
    }
}

/// nomd's MCP tools as Codex names them to its hooks (`mcp__nomd__<tool>`),
/// what PreToolUse's `mcp__nomd__.*` is for.
pub(super) fn nomd_tools() -> Vec<String> {
    crate::mcp::tools()
        .iter()
        .map(|t| format!("mcp__{SERVER}__{}", t.name))
        .collect()
}

/// The hook before each shell command (#202): one need per tool of Codex's
/// that runs one, by its name.
pub(super) fn shell_needs() -> impl Iterator<Item = Need> {
    Harness::Codex
        .shell_tools()
        .iter()
        .map(|&tool| Need::names(vec![tool.to_owned()], Some(tool)))
}

/// SessionStart's need: each of Codex's sources ([`START_MATCHER`]).
pub(super) fn start_need() -> Need {
    Need::names(
        START_MATCHER.split('|').map(str::to_owned).collect(),
        Some(START_MATCHER),
    )
}

/// What nomd's hook of `event` runs for in Codex: the sources of
/// SessionStart; PreToolUse's nomd's tools and, with `shell`, the shell
/// (#202); SessionEnd's reason; every subagent; and the events whose
/// matcher Codex does not read.
pub(super) fn needs(event: Event, shell: bool) -> Vec<Need> {
    match event {
        Event::SessionStart => vec![start_need()],
        Event::PreToolUse => std::iter::once(Need::names(nomd_tools(), Some(hook::NOMD_TOOLS)))
            .chain(shell_needs().filter(|_| shell))
            .collect(),
        Event::SessionEnd => vec![Need::names(vec![SESSION_END_REASON.to_owned()], None)],
        Event::SubagentStart | Event::SubagentStop => vec![Need {
            inputs: Inputs::Every,
            matcher: None,
        }],
        _ => vec![Need {
            inputs: Inputs::Ignored,
            matcher: None,
        }],
    }
}

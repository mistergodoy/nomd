//! Codex's setup (#649): what `nomd init --harness codex` writes, in the
//! project's `.codex/`, which Codex's CLI, its IDE extension and the
//! ChatGPT desktop app (which runs Codex) read in a project they trust.
//!
//! - `.codex/hooks.json`: nomd's hooks, in Codex's format (Claude Code's,
//!   with no `args`: Codex runs each `command` through a shell, `cmd /C` on
//!   Windows with no window, `$SHELL -lc` elsewhere), each as
//!   `nomd hook --harness codex <event>` ([`command`]), for the events of
//!   [`Harness::events`]: SessionStart for each source Codex has
//!   ([`START_MATCHER`]), `compact` (a new context window, as in Claude
//!   Code) and `fork` included; and PreToolUse on nomd's tools
//!   (`mcp__nomd__.*`), and on `Bash` once a rule has a command trigger
//!   (#202): before that, it would put a shell of Codex's and a nomd
//!   before each command of the agent's for nothing (`cmd /C` on Windows,
//!   a login shell elsewhere, which reads the user's profile), and a
//!   new command trigger adds it (`hook::ensure_shell_hook`).
//!   SessionEnd asks for the most Codex gives it, [`SESSION_END_TIMEOUT`]
//!   seconds (its default is 1); the others for `hook::TIMEOUT`. A hook that brings context asks for no
//!   `additionalContextLimit` (0): Codex would otherwise put what passes
//!   about 2,500 tokens in a file and give the agent its head and tail,
//!   which the start never reaches in Codex's measure
//!   (`nomd_core::context::HookLimit`), but a message's context in a
//!   language of three bytes a character could.
//! - `.codex/config.toml`: the MCP server, `[mcp_servers.nomd]`, as
//!   `nomd mcp --harness codex`, with the environment nomd reads passed on
//!   ([`FORWARDED_ENV`]): Codex gives a server only a few variables of its
//!   own (PATH, the home and temporary folders), not the user's. Without
//!   `NOMD_DB` there, a project whose database only that variable names
//!   has hooks that find it and a server that does not.
//! - `.codex/` in the repository's `info/exclude`, as `.claude/` is kept out
//!   by the user: the files name this machine's setup, not the project's.
//!   Unless git already leaves it out, as git reads its exclude sources
//!   ([`exclude`]).
//!
//! Both files are merged, never overwritten: every other hook, server and
//! setting is kept, with the TOML's comments and order (`toml_edit`), and
//! what is already there is not added again, so a second run changes
//! nothing. nomd's hooks already there are read by what Codex runs them
//! for, their matchers read as Codex reads them, and their commands as it
//! runs them on this system (`commandWindows` on Windows), in
//! [`install_hooks`]: one that runs where nomd needs it is kept as it is,
//! under any matcher (`Bash|mcp__nomd__.*`, `*`, none) and with its
//! options, and only what none runs for is added (a SessionStart of
//! `startup` alone gets `resume|clear|compact|fork`), in groups at the end
//! of their event's: none already there is taken out, moved or changed, as
//! Codex keys each hook's trust by its place. A matcher of SubagentStart or
//! SubagentStop runs for every subagent type only by its structure, never
//! by names tried ([`Matcher::every`]): under a regular expression nomd
//! cannot tell does, nothing is added and `init` says so. nomd's server, already running `nomd mcp
//! --harness codex`, gets the variables of [`FORWARDED_ENV`] its `env_vars`
//! lacks, the user's kept ([`add_server`]). Each file is read and tried
//! before anything is made ([`Setup::read`]): one nomd cannot merge into
//! stops `init` with nothing changed. A `hooks.json` that begins with a
//! byte order mark is written back without it: Codex does not read it with
//! one.
//!
//! Codex runs a project's hooks only once the user has reviewed them
//! (`/hooks`), and again after one changes, since it trusts each by its
//! hash; and reads the project's `.codex/` only in a project the user
//! trusts. `init` says so ([`TRUST`]).
//!
//! Whether nomd's start hook runs for a worktree is looked for in its
//! `.codex/hooks.json` and in Codex's home (`$CODEX_HOME`, by default
//! `~/.codex`): [`start_hook_installed`]. Hooks written inline in a
//! `config.toml` (`[hooks]`) are not looked for: the MCP server then gives
//! the whole guide, which costs only tokens.
//!
//! Codex's sandbox (#663). The commands Codex's agent runs go in a sandbox,
//! `workspace-write` by default in a project the user trusts, which leaves
//! read-only `.git/` (where nomd's database is by default) and every folder
//! outside the workspace (nomd's state folder, `session_dbs`): there the
//! agent's `nomd` reads the database and cannot write it. Codex runs its
//! hooks and its MCP servers outside the sandbox: nomd's MCP tools write.
//! A writable root for the database's folder (`writable_roots` of
//! `[sandbox_workspace_write]`) does not open it on Windows: Codex refuses
//! to run any command in a sandbox with a writable folder inside a
//! read-only one (`.git/nomd` inside `.git`), elevated or not
//! ("cannot reopen writable descendants under read-only carveouts",
//! `sandboxing/src/windows.rs` of rust-v0.178.0; a real Codex 0.178.0 on
//! Windows refused every command so). `init` does not write it. So in the
//! agent's shell ([`in_shell`]) a write the database refuses as read-only
//! says to write with nomd's MCP tools ([`read_only_note`]), and what a
//! read writes on the side (the session's log, the pull `show` counts, the
//! handoffs `nomd handoff` read, the note of the session's database) is
//! left out without a word ([`sandboxed`]). That shell is told by the
//! session the command works in, not by `CODEX_SESSION_ID` alone: one left
//! in a terminal where another harness's agent runs nomd is not Codex's
//! sandbox.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use regex_syntax::hir::{Class, ClassUnicodeRange, Hir, HirKind, Look};
use serde_json::json;
use toml_edit::{Array, DocumentMut, InlineTable, Item, Table, Value};

use crate::harness::Harness;
use crate::hook::{self, Event, PROGRAM};
use crate::json_file::{self, JsonFile};
use crate::output::outln;

/// The project's folder for Codex, at the worktree's root.
pub const DIR: &str = ".codex";

/// The hooks file in [`DIR`] (and in Codex's home).
pub const HOOKS_FILE: &str = "hooks.json";

/// The configuration file in [`DIR`], where the MCP server goes.
pub const CONFIG_FILE: &str = "config.toml";

/// The MCP server's name, which nomd's tools take in Codex
/// (`mcp__nomd__<tool>`, the PreToolUse matcher's).
pub const SERVER: &str = "nomd";

/// What the MCP server runs: `nomd mcp --harness codex`.
pub const SERVER_ARGS: [&str; 3] = ["mcp", "--harness", "codex"];

/// The SessionEnd hook's time limit, in seconds: the most Codex gives it
/// (`SESSION_END_MAX_TIMEOUT_SEC`, rust-v0.178.0; it clamps a larger one).
/// It covers all the hook's work: there every wait for the database ends
/// sooner (`harness::CODEX_SESSION_END_WAIT`).
pub const SESSION_END_TIMEOUT: u64 = 3;

/// The SessionStart hook's matcher: every source Codex runs it for
/// (`SessionStartSource`, `hooks/src/events/session_start.rs` of
/// rust-v0.178.0), each by its name. `startup` and `clear` open a session;
/// `resume` takes one up; `compact` opens a new context window. `fork` is a
/// thread forked by the user (`/fork`): a new id, so a new session of
/// nomd's, whose conversation has its parent's start but not one of its
/// own; without the hook its first message would open the session and say
/// the start failed (`hook::MISSED_START`). A subagent's fork runs
/// SubagentStart instead. Named one by one, not `*`: a source Codex adds
/// later does not run nomd's start until nomd knows it.
pub const START_MATCHER: &str = "startup|resume|clear|compact|fork";

/// The variables Codex passes on to nomd's MCP server (`env_vars`), the
/// ones set: where the database is, nomd's state folder and its judges'
/// settings, and where the judges' key and the state folder may come from.
/// Its hooks get the whole environment.
pub const FORWARDED_ENV: [&str; 17] = [
    "NOMD_DB",
    "NOMD_STATE_DIR",
    "NOMD_JUDGE",
    "NOMD_JUDGE_CMD",
    "NOMD_JUDGE_MODEL",
    "NOMD_JUDGE_URL",
    "NOMD_KIND_JUDGE",
    "NOMD_KIND_JUDGE_MODEL",
    "NOMD_KIND_JUDGE_URL",
    "NOMD_RELEVANCE",
    "NOMD_RELEVANCE_MODEL",
    "NOMD_RELEVANCE_URL",
    "NOMD_SUMMARY",
    "NOMD_SUMMARY_CMD",
    "NOMD_SUMMARY_MODEL",
    "TYPESAFE_API_KEY",
    "XDG_STATE_HOME",
];

/// What `init` says of Codex's trust, after writing. Codex also asks
/// before each call of an MCP tool (`codex exec` refuses them), unless the
/// user approves the server's tools: `init` leaves that to them.
pub const TRUST: &str = "Codex reads a project's .codex/ only once you trust the project, and runs \
                         its hooks only once you have reviewed them: open Codex here, trust the \
                         project, and run /hooks to review and trust nomd's (a hook that changes \
                         asks again). It also asks before each call of nomd's tools, unless you \
                         approve them (default_tools_approval_mode = \"approve\" under \
                         [mcp_servers.nomd]). Codex reads hooks and MCP servers when a session \
                         starts: open a new one to get them.";

/// Codex's variable of the session in its agent's shell (`harness`'s
/// `SESSION_ENV`): Codex sets it in every command its agent runs, and in
/// nothing else of nomd's (not its hooks, not its MCP server).
pub const SESSION_ENV: &str = "CODEX_SESSION_ID";

/// Whether this process runs in the shell of Codex's agent, in Codex's
/// sandbox when the session has one ([`shell_in`] of the environment).
pub fn in_shell() -> bool {
    shell_in(
        |name| std::env::var(name).ok(),
        crate::harness::session_from_env(),
    )
}

/// Whether the environment `var` gives is the shell of Codex's agent:
/// `session`, the one the command works in (`harness::session_from_env`),
/// is the one [`SESSION_ENV`] names. Not when it works in another
/// harness's (review of b8ff3e4; of several open, the one opened last,
/// #655): a `CODEX_SESSION_ID` left in a terminal where
/// Claude Code's agent runs nomd (`CLAUDE_CODE_SESSION_ID`), or under an
/// adapter's `NOMD_SESSION_ID`, is not Codex's sandbox, and what nomd
/// fails to write there is said as anywhere else. `NOMD_SESSION_ID` set to
/// Codex's own session names it: Codex's.
fn shell_in(var: impl Fn(&str) -> Option<String>, session: Option<String>) -> bool {
    let codexs = var(SESSION_ENV)
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty());
    codexs.is_some() && session == codexs
}

/// What nomd adds, in the shell of Codex's agent, to the error of a write
/// the database refused as read-only ([`read_only_note`]).
pub const READ_ONLY: &str = "this is a shell of Codex's agent, and Codex's sandbox (workspace-write, \
                             its default) leaves .git/, where nomd's database is by default, and \
                             every folder outside the workspace read-only: here nomd's commands \
                             read the database but cannot write it. Write with nomd's MCP tools \
                             instead (create_item, update_item, start, set_status, \
                             record_session...), which Codex runs outside its sandbox. `nomd init \
                             --harness codex` registers them in .codex/config.toml; Codex asks \
                             before each of their calls unless default_tools_approval_mode = \
                             \"approve\" is under [mcp_servers.nomd].";

/// Whether `e` is a write the database refused as read-only
/// (`nomd_core::Error::is_read_only`) in the shell of Codex's agent: its
/// sandbox's doing, which nothing in that shell can change.
pub fn sandboxed(e: &nomd_core::Error) -> bool {
    e.is_read_only() && in_shell()
}

/// [`READ_ONLY`] when `e`, a command's error, is a write the database
/// refused as read-only, at any level of its chain, in the shell of
/// Codex's agent; none elsewhere.
pub fn read_only_note(e: &anyhow::Error) -> Option<&'static str> {
    (in_shell() && read_only(e)).then_some(READ_ONLY)
}

/// Whether the database refused `e` as read-only, at any level of its
/// chain (`nomd_core::Error::is_read_only`): under the context nomd puts
/// on it (`opening <db>`) too.
fn read_only(e: &anyhow::Error) -> bool {
    e.chain().any(|c| {
        c.downcast_ref::<nomd_core::Error>()
            .is_some_and(nomd_core::Error::is_read_only)
    })
}

/// The command of nomd's hook for `event` in Codex: shell form, the only
/// one Codex has.
pub fn command(event: Event) -> String {
    format!("{PROGRAM} {}", Harness::Codex.hook_args(event).join(" "))
}

/// Whether the hook handler `handler` runs nomd's Codex hook for `event`
/// here: the command Codex runs for it on this system ([`command_on`]) is
/// the words of [`command`], with any spacing.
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
fn command_on(handler: &serde_json::Value, windows: bool) -> Option<&str> {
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

/// A group's `matcher` as Codex reads it (`HookMatcher::new`,
/// `hooks/src/engine/matcher.rs` of rust-v0.178.0): none, empty or `*`
/// matches everything; one of letters, digits, `_` and `|` alone is a list
/// of names, each matched whole; any other is a regular expression, of the
/// `regex` crate as in Codex, found anywhere in what it is matched against
/// (`mcp__nomd__.*`, `Bash|mcp__nomd__.*`). One that is not a valid
/// expression, or not text, matches nothing: Codex skips its group.
enum Matcher {
    All,
    Names(String),
    Pattern(regex::Regex),
    Invalid,
}

impl Matcher {
    fn of(group: &serde_json::Value) -> Matcher {
        match group.get("matcher") {
            None | Some(serde_json::Value::Null) => Matcher::All,
            Some(serde_json::Value::String(m)) if m.is_empty() || m == "*" => Matcher::All,
            Some(serde_json::Value::String(m)) if m.chars().all(|c| word(c) || c == '|') => {
                Matcher::Names(m.clone())
            }
            Some(serde_json::Value::String(m)) => {
                regex::Regex::new(m).map_or(Matcher::Invalid, Matcher::Pattern)
            }
            Some(_) => Matcher::Invalid,
        }
    }

    /// Whether Codex runs the group for `input` (a source, a tool's name).
    fn matches(&self, input: &str) -> bool {
        match self {
            Matcher::All => true,
            Matcher::Names(names) => names.split('|').any(|n| n == input),
            Matcher::Pattern(re) => re.is_match(input),
            Matcher::Invalid => false,
        }
    }

    /// Whether Codex runs the group for every input, whatever it is: none,
    /// empty or `*`, or a regular expression that matches every name by its
    /// structure ([`matches_every`]). A list of names never does.
    fn every(&self) -> bool {
        match self {
            Matcher::All => true,
            Matcher::Pattern(re) => matches_every(re.as_str()),
            Matcher::Names(_) | Matcher::Invalid => false,
        }
    }
}

/// Whether the regular expression `pattern` matches every name, whatever
/// it is, as Codex matches one (`is_match`, anywhere in the name), told by
/// its structure (`regex_syntax`, the parser of the `regex` crate), never by
/// names tried: review of b6794c0, where four names taken as samples of
/// every subagent type (`default`, `explorer`, `worker` and one of the
/// user's) were matched by `^(?:default|explorer|worker|my-.*)$`, which
/// was then taken to match every type, and a custom agent `reviewer` got
/// no hook of nomd's and no word of it. It does when it matches the empty
/// text at the start of any name, whatever follows (`.*`, `^`, `x?`,
/// `(?:)`), at its end, whatever comes before (`$`), or the whole of any
/// name (`(?s)^.*$`, `\A[\s\S]*\z`): each of these, for every name, is a
/// match. One it cannot tell so is taken not to, even one that does
/// (`^(?s:.+)?$`): that costs a note of `init`'s, the other way a subagent
/// without nomd's hook. `.+` does not (the empty name), nor `^.*$` (a name
/// with a line break).
fn matches_every(pattern: &str) -> bool {
    regex_syntax::Parser::new()
        .parse(pattern)
        .is_ok_and(|hir| empty_at(&hir, Edge::Start) || empty_at(&hir, Edge::End) || whole(&hir))
}

/// An end of a text, where [`empty_at`] looks.
#[derive(Clone, Copy)]
enum Edge {
    Start,
    End,
}

/// Whether `hir` matches the empty text at `edge` of any text, whatever
/// the text is: with no assertion but the ones that hold there in any text
/// (`^`, `\A`, `(?m)^` at the start; `$`, `\z`, `(?m)$` at the end), and
/// none of a word's boundary, which hold by the characters around.
fn empty_at(hir: &Hir, edge: Edge) -> bool {
    match hir.kind() {
        HirKind::Empty => true,
        HirKind::Literal(l) => l.0.is_empty(),
        HirKind::Class(_) => false,
        HirKind::Look(look) => match edge {
            Edge::Start => matches!(look, Look::Start | Look::StartLF | Look::StartCRLF),
            Edge::End => matches!(look, Look::End | Look::EndLF | Look::EndCRLF),
        },
        HirKind::Repetition(r) => r.min == 0 || empty_at(&r.sub, edge),
        HirKind::Capture(c) => empty_at(&c.sub, edge),
        HirKind::Concat(hs) => hs.iter().all(|h| empty_at(h, edge)),
        HirKind::Alternation(hs) => hs.iter().any(|h| empty_at(h, edge)),
    }
}

/// Whether `hir` matches any text whole, from its start to its end: any
/// character, any number of times (`(?s:.)*`, `[\s\S]*`), after what
/// matches the empty text at the start of any text ([`empty_at`]) and
/// before what does at its end.
fn whole(hir: &Hir) -> bool {
    match hir.kind() {
        HirKind::Repetition(r) => {
            (r.min == 0 && r.max.is_none() && any_char(&r.sub))
                || (r.min <= 1 && r.max != Some(0) && whole(&r.sub))
        }
        HirKind::Capture(c) => whole(&c.sub),
        HirKind::Alternation(hs) => hs.iter().any(whole),
        HirKind::Concat(hs) => (0..hs.len()).any(|i| {
            whole(&hs[i])
                && hs[..i].iter().all(|h| empty_at(h, Edge::Start))
                && hs[i + 1..].iter().all(|h| empty_at(h, Edge::End))
        }),
        _ => false,
    }
}

/// Whether `hir` is a class of every character, a line break too.
fn any_char(hir: &Hir) -> bool {
    matches!(hir.kind(), HirKind::Class(Class::Unicode(c))
        if c.ranges() == [ClassUnicodeRange::new('\0', char::MAX)])
}

/// A character of the names Codex matches whole ([`Matcher::Names`]).
fn word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// The matcher that Codex reads as `names`, each matched whole: the names
/// joined by `|` when each is of letters, digits and `_` alone (as Codex
/// reads such a matcher); otherwise an expression that matches each from
/// its start to its end.
fn names_matcher(names: &[&str]) -> String {
    if names.iter().all(|n| !n.is_empty() && n.chars().all(word)) {
        names.join("|")
    } else {
        let names: Vec<String> = names.iter().map(|n| regex::escape(n)).collect();
        format!("^(?:{})$", names.join("|"))
    }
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
struct Need {
    inputs: Inputs,
    /// The matcher nomd writes for all of it: none, a pattern
    /// (`mcp__nomd__.*`, which also takes nomd's tools to come), or names.
    matcher: Option<&'static str>,
}

/// What [`Need::left`] found.
#[derive(Debug, PartialEq, Eq)]
enum Left<'a> {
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
    fn left(&self, groups: &[serde_json::Value], event: Event) -> Left<'_> {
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
fn nomd_tools() -> Vec<String> {
    crate::mcp::tools()
        .iter()
        .map(|t| format!("mcp__{SERVER}__{}", t.name))
        .collect()
}

/// The hook before each shell command (#202): one need per tool of Codex's
/// that runs one, by its name.
fn shell_needs() -> impl Iterator<Item = Need> {
    Harness::Codex
        .shell_tools()
        .iter()
        .map(|&tool| Need::names(vec![tool.to_owned()], Some(tool)))
}

/// SessionStart's need: each of Codex's sources ([`START_MATCHER`]).
fn start_need() -> Need {
    Need::names(
        START_MATCHER.split('|').map(str::to_owned).collect(),
        Some(START_MATCHER),
    )
}

/// What nomd's hook of `event` runs for in Codex: the sources of
/// SessionStart; PreToolUse's nomd's tools and, with `shell`, the shell
/// (#202); SessionEnd's reason; every subagent; and the events whose
/// matcher Codex does not read.
fn needs(event: Event, shell: bool) -> Vec<Need> {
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

/// Whether nomd's hook for `event` brings context, where Codex takes
/// `additionalContextLimit` (it warns of one elsewhere).
fn brings_context(event: Event) -> bool {
    matches!(
        event,
        Event::SessionStart | Event::Prompt | Event::PreToolUse | Event::SubagentStart
    )
}

/// The handler `init` writes for `event`.
fn handler(event: Event) -> serde_json::Value {
    let timeout = match event {
        Event::SessionEnd => SESSION_END_TIMEOUT,
        _ => hook::TIMEOUT.as_secs(),
    };
    let mut h = json!({
        "type": "command",
        "command": command(event),
        "timeout": timeout,
    });
    if brings_context(event) {
        h["additionalContextLimit"] = json!(0);
    }
    h
}

/// What [`install_hooks`] changed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Installed {
    /// Groups added: one for each event, and each PreToolUse need, that
    /// no hook of nomd's ran for; one for what of it they left out.
    pub added: usize,
    /// Events whose nomd hook runs under a regular expression that nomd
    /// cannot tell matches every subagent type, left as they are
    /// ([`Left::Unknown`], [`every_left`]).
    pub partial: Vec<&'static str>,
}

/// nomd's hooks for Codex merged into the JSON object `file` (a
/// `hooks.json`); every other group and field kept. `shell`: also the hook
/// before every shell command (#202).
///
/// What nomd's hooks already there run for is read as Codex reads their
/// matchers ([`Need::left`]), all the groups of an event with a hook of
/// nomd's together. A group that runs nomd's hook where nomd needs it is
/// kept as it is, whatever its matcher: the user's `Bash|mcp__nomd__.*`
/// keeps its hook before `Bash` with no rule asking for it, `*` keeps
/// nomd's hook before every tool, and the handler keeps its options
/// (`timeout` and the rest). Only what none covers is added: a group of
/// nomd's matcher where none runs for any of it, and one of the names left
/// out where some do (a SessionStart of `startup` alone gets
/// `resume|clear|compact|fork`; a SubagentStart of `worker` alone, one of
/// every type but `worker`, [`all_but`]): never a second hook where one
/// runs, since Codex would run both. Where that cannot be told, under a
/// regular expression of SubagentStart or SubagentStop that nomd cannot
/// tell matches every type ([`every_left`]), nothing is added, and the
/// event is in [`Installed::partial`], which `init` says.
///
/// Groups are only added, at the end of their event's: none already there
/// is removed, moved or changed, nor any handler in one (review of
/// 8739e19). Codex keys a hook's trust and its being turned off by its
/// place, the event and the indexes of its group and of the handler in it
/// (`hook_key`, `hooks/src/engine/discovery.rs` of rust-v0.178.0), and
/// trusts it by a hash of its matcher and its handler: a group taken out
/// would move each one after it, and a matcher changed would change the
/// hash of every hook of its group, each then asking to be reviewed again
/// (`/hooks`), and a hook turned off would hand that on to another.
pub fn install_hooks(file: &mut serde_json::Value, shell: bool) -> Result<Installed> {
    let Some(root) = file.as_object_mut() else {
        bail!("it is not a JSON object");
    };
    let hooks = root
        .entry("hooks")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .context("its \"hooks\" is not a JSON object")?;
    let mut done = Installed::default();
    for event in Harness::Codex.events() {
        let groups = hooks
            .entry(event.name())
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .with_context(|| format!("its hooks.{} is not a JSON array", event.name()))?;
        for need in needs(event, shell) {
            let matcher = match need.left(groups, event) {
                Left::Nothing => continue,
                Left::All => need.matcher.map(str::to_owned),
                Left::Some(names) => Some(names_matcher(&names)),
                Left::AllBut(names) => Some(all_but(&names)),
                Left::Unknown => {
                    done.partial.push(event.name());
                    continue;
                }
            };
            let mut group = serde_json::Map::new();
            if let Some(m) = matcher {
                group.insert("matcher".into(), json!(m));
            }
            group.insert("hooks".into(), json!([handler(event)]));
            groups.push(serde_json::Value::Object(group));
            done.added += 1;
        }
    }
    Ok(done)
}

/// A matcher Codex reads as every name but `names`: a regular expression
/// matched from the start of the name to its end (`^...$`). The `regex`
/// crate, Codex's, has no lookaround to say "not these", so it spells out,
/// one character after another, where a name leaves each of `names`: at a
/// character none of them has there, ending sooner, or going on after one
/// ends. `(?s:.)` takes any character, a line break too. Added at the end
/// of SubagentStart's or SubagentStop's groups for every type but the names
/// of nomd's groups of names (`worker`, `default|explorer`), it runs nomd's
/// hook once for each subagent, the groups there each with its own options
/// for its types (review of 8739e19: the earlier fix gave every subagent
/// the options of one group and took out the others). The same names give
/// the same matcher, in any order and repeated: [`every_left`] knows it so.
fn all_but<S: AsRef<str>>(names: &[S]) -> String {
    let mut names: Vec<Vec<char>> = names.iter().map(|n| n.as_ref().chars().collect()).collect();
    names.sort();
    names.dedup();
    let names: Vec<&[char]> = names.iter().map(Vec::as_slice).collect();
    format!("^{}$", rest_but(&names, 0))
}

/// What may follow, from the character `at` on, a beginning that each of
/// `names` (sorted) has until `at`, for the whole not to be one of them.
fn rest_but(names: &[&[char]], at: usize) -> String {
    let next: Vec<char> = {
        let mut next: Vec<char> = names.iter().filter_map(|n| n.get(at).copied()).collect();
        next.dedup();
        next
    };
    let one = |c: &char| regex::escape(c.encode_utf8(&mut [0; 4]));
    let mut ways: Vec<String> = next
        .iter()
        .map(|c| {
            let on: Vec<&[char]> = names
                .iter()
                .copied()
                .filter(|n| n.get(at) == Some(c))
                .collect();
            format!("{}{}", one(c), rest_but(&on, at + 1))
        })
        .collect();
    ways.push(if next.is_empty() {
        "(?s:.)+".to_owned()
    } else {
        format!("[^{}](?s:.)*", next.iter().map(one).collect::<String>())
    });
    // Ending here is a name other than these when none of them ends here.
    let may_end = names.iter().all(|n| n.len() > at);
    if ways.len() == 1 && !may_end {
        ways.remove(0)
    } else {
        format!("(?:{}){}", ways.join("|"), if may_end { "?" } else { "" })
    }
}

/// What [`add_server`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Server {
    /// `[mcp_servers.nomd]` added.
    Added,
    /// Already there, running `nomd mcp --harness codex`, with every
    /// variable of [`FORWARDED_ENV`] in its `env_vars`.
    Present,
    /// Already there, running `nomd mcp --harness codex`, without these
    /// variables of [`FORWARDED_ENV`] in its `env_vars`: added, after the
    /// ones it had.
    Completed(Vec<&'static str>),
    /// A server named nomd that runs something else: left as it is.
    Other,
}

/// Whether the server table `server` runs `nomd mcp --harness codex`.
fn runs_server(server: &Item) -> bool {
    let Some(t) = server.as_table_like() else {
        return false;
    };
    let args: Option<Vec<&str>> = t
        .get("args")
        .and_then(Item::as_array)
        .map(|a| a.iter().map(Value::as_str).collect::<Option<_>>())
        .unwrap_or_default();
    t.get("command").and_then(Item::as_str) == Some(PROGRAM)
        && args.as_deref() == Some(&SERVER_ARGS[..])
}

/// The server's settings, in `[mcp_servers.nomd]`.
fn server_table() -> Table {
    let mut t = Table::new();
    t.insert("command", toml_edit::value(PROGRAM));
    t.insert("args", toml_edit::value(Array::from_iter(SERVER_ARGS)));
    t.insert(
        "env_vars",
        toml_edit::value(Array::from_iter(FORWARDED_ENV)),
    );
    t
}

/// The variables of [`FORWARDED_ENV`] the server table `server` does not
/// pass on, added to its `env_vars` (made if missing), after the ones
/// there, which stay as they are; the ones added. Codex takes an entry as
/// a name or as a table with a `name` (and a `source`): either counts. An
/// `env_vars` that is not an array is refused.
fn complete_env_vars(server: &mut Item) -> Result<Vec<&'static str>> {
    let t = server
        .as_table_like_mut()
        .context("its mcp_servers.nomd is not a table")?;
    let missing = |names: &[&str]| -> Vec<&'static str> {
        FORWARDED_ENV
            .into_iter()
            .filter(|n| !names.contains(n))
            .collect()
    };
    let added = match t.get_mut("env_vars") {
        None => {
            t.insert(
                "env_vars",
                toml_edit::value(Array::from_iter(FORWARDED_ENV)),
            );
            FORWARDED_ENV.to_vec()
        }
        Some(Item::Value(Value::Array(vars))) => {
            let added = missing(
                &vars
                    .iter()
                    .filter_map(|v| {
                        v.as_str().or_else(|| {
                            v.as_inline_table()
                                .and_then(|t| t.get("name"))
                                .and_then(Value::as_str)
                        })
                    })
                    .collect::<Vec<_>>(),
            );
            for name in &added {
                vars.push(*name);
            }
            added
        }
        Some(Item::ArrayOfTables(vars)) => {
            let added = missing(
                &vars
                    .iter()
                    .filter_map(|t| t.get("name").and_then(Item::as_str))
                    .collect::<Vec<_>>(),
            );
            for name in &added {
                let mut var = Table::new();
                var.insert("name", toml_edit::value(*name));
                vars.push(var);
            }
            added
        }
        Some(_) => bail!("its mcp_servers.nomd.env_vars is not an array"),
    };
    Ok(added)
}

/// nomd's MCP server added to the Codex configuration `doc`, unless one
/// named nomd is there: in the `mcp_servers` table, made if missing, or
/// in the inline table it may be. One there that runs `nomd mcp --harness
/// codex` gets the variables of [`FORWARDED_ENV`] its `env_vars` lacks
/// ([`complete_env_vars`]); one that runs something else is left as it is.
pub fn add_server(doc: &mut DocumentMut) -> Result<Server> {
    let root = doc.as_table_mut();
    if !root.contains_key("mcp_servers") {
        let mut servers = Table::new();
        servers.set_implicit(true);
        root.insert("mcp_servers", Item::Table(servers));
    }
    let servers = root
        .get_mut("mcp_servers")
        .context("mcp_servers was just made")?;
    if let Some(found) = servers.as_table_like_mut().and_then(|t| t.get_mut(SERVER)) {
        if !runs_server(found) {
            return Ok(Server::Other);
        }
        let added = complete_env_vars(found)?;
        return Ok(if added.is_empty() {
            Server::Present
        } else {
            Server::Completed(added)
        });
    }
    match servers {
        Item::Table(t) => {
            t.insert(SERVER, Item::Table(server_table()));
        }
        Item::Value(Value::InlineTable(t)) => {
            t.insert(
                SERVER,
                Value::InlineTable(InlineTable::from_iter(
                    server_table()
                        .iter()
                        .filter_map(|(k, v)| Some((k.to_owned(), v.as_value()?.clone()))),
                )),
            );
        }
        _ => bail!("its mcp_servers is not a table"),
    }
    Ok(Server::Added)
}

/// The project's Codex files, read and tried before anything is made.
pub struct Setup {
    /// The worktree's root, whose `.codex/` they are.
    root: PathBuf,
    hooks: serde_json::Value,
    /// The hooks file began with a byte order mark (dropped on writing).
    bom: bool,
    config: DocumentMut,
}

impl Setup {
    /// The `.codex/` files of the worktree `cwd` is in (or of `cwd`, outside
    /// git), each tried with what `init` merges into it: one that cannot be
    /// read, is not JSON (TOML), or has another shape is refused, with
    /// nothing made or changed. A missing file is an empty one.
    pub fn read(cwd: &Path) -> Result<Setup> {
        let root = nomd_core::git::info(cwd).map_or_else(|| cwd.to_path_buf(), |g| g.toplevel);
        let dir = root.join(DIR);
        let refused = "Codex was not set up, and nothing was changed";
        let hooks_path = dir.join(HOOKS_FILE);
        let raw = read_or_empty(&hooks_path).context(refused)?;
        let hooks = hook::parse_settings(&raw)
            .with_context(|| format!("{} is not valid JSON", hooks_path.display()))
            .context(refused)?;
        install_hooks(&mut hooks.clone(), true)
            .with_context(|| hooks_path.display().to_string())
            .context(refused)?;
        let config_path = dir.join(CONFIG_FILE);
        let config: DocumentMut = read_or_empty(&config_path)
            .context(refused)?
            .parse()
            .with_context(|| format!("{} is not valid TOML", config_path.display()))
            .context(refused)?;
        add_server(&mut config.clone())
            .with_context(|| config_path.display().to_string())
            .context(refused)?;
        Ok(Setup {
            root,
            hooks,
            bom: raw.starts_with('\u{feff}'),
            config,
        })
    }

    /// Writes what is missing ([`install_hooks`], [`add_server`],
    /// [`exclude`]) and says what it did. `shell`: also the hook before
    /// every shell command.
    pub fn install(self, shell: bool) -> Result<()> {
        let Setup {
            root,
            mut hooks,
            bom,
            mut config,
        } = self;
        let dir = root.join(DIR);
        let hooks_path = dir.join(HOOKS_FILE);
        let done = install_hooks(&mut hooks, shell)
            .with_context(|| format!("updating {}", hooks_path.display()))?;
        if done.added > 0 || bom {
            std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
            let mut text = serde_json::to_string_pretty(&hooks)?;
            text.push('\n');
            std::fs::write(&hooks_path, text)
                .with_context(|| format!("writing {}", hooks_path.display()))?;
        }
        if done.added > 0 {
            outln!("Codex hooks installed: {}", hooks_path.display());
        } else {
            outln!("Codex hooks already installed: {}", hooks_path.display());
        }
        for event in &done.partial {
            outln!(
                "note: nomd's {event} hook in {} runs under a regular expression that nomd \
                 cannot tell matches every subagent type (Codex's and each agent of yours, by \
                 its name), and it was left as it is: a group for the others would run nomd's \
                 hook twice for some. For nomd in every subagent, give that group a matcher of \
                 names (worker|explorer), which nomd completes, or none; a group nomd added for \
                 the types such names leave out (a long ^...$) can be taken out, and init adds \
                 what is missing",
                hooks_path.display()
            );
        }

        let config_path = dir.join(CONFIG_FILE);
        let server = add_server(&mut config)
            .with_context(|| format!("updating {}", config_path.display()))?;
        if matches!(server, Server::Added | Server::Completed(_)) {
            std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
            std::fs::write(&config_path, config.to_string())
                .with_context(|| format!("writing {}", config_path.display()))?;
        }
        match server {
            Server::Added => {
                outln!(
                    "Codex MCP server registered (nomd mcp --harness codex): {}",
                    config_path.display()
                );
            }
            Server::Present => {
                outln!(
                    "Codex MCP server already registered: {}",
                    config_path.display()
                );
            }
            Server::Completed(added) => {
                outln!(
                    "Codex MCP server already registered; nomd's variables it did not pass on \
                     added to its env_vars ({}): {}",
                    added.join(", "),
                    config_path.display()
                );
            }
            Server::Other => {
                outln!(
                    "note: {} already has an MCP server named nomd that does not run `nomd mcp \
                     --harness codex`; it was left as it is. Without that, nomd's tools work in \
                     the session the server's environment names, not in each conversation's",
                    config_path.display()
                );
            }
        }

        say_excluded(&root, EXCLUDED)?;
        outln!("{TRUST}");
        Ok(())
    }
}

/// The file's text, or none if it does not exist.
pub(crate) fn read_or_empty(path: &Path) -> Result<String> {
    if !path.is_file() {
        return Ok(String::new());
    }
    std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))
}

/// [`exclude`] of `entry` of the worktree at `root`, saying what it did.
pub(crate) fn say_excluded(root: &Path, entry: &str) -> Result<()> {
    let excluded = exclude(root, entry)?;
    match &excluded {
        Excluded::Added(file) => outln!("{entry} added to {}", file.display()),
        Excluded::Overridden { file, added } => outln!(
            "note: {entry} {} {}, but a line git reads before that file (a .gitignore's, \
             such as !/{entry}) takes it back in: git shows what nomd wrote there",
            if *added {
                "was added to"
            } else {
                "is already in"
            },
            file.display()
        ),
        Excluded::Present | Excluded::NoGit => {}
    }
    if !matches!(excluded, Excluded::Overridden { .. })
        && nomd_core::git::ls_files(root)
            .is_some_and(|files| files.iter().any(|f| f.starts_with(entry)))
    {
        outln!(
            "note: git has {}{entry} in this repository: the exclude does not apply to {}, and \
             what nomd wrote there shows as a change",
            if entry.ends_with('/') {
                "files of "
            } else {
                ""
            },
            if entry.ends_with('/') { "them" } else { "it" },
        );
    }
    Ok(())
}

/// What [`exclude`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Excluded {
    /// The line went into this file.
    Added(PathBuf),
    /// git still does not leave the entry out of the worktree, with the
    /// line in `file`: a line it reads first takes it back in (a
    /// `.gitignore`'s `!/.codex/`, which comes before `info/exclude`).
    /// `added`: the line went in now; otherwise it was already the file's
    /// last word on it ([`excludes`]), and another would change
    /// nothing.
    Overridden { file: PathBuf, added: bool },
    /// git already left it out.
    Present,
    /// Not in a git repository.
    NoGit,
}

/// The worktree root's `.codex/`, as git is asked about it.
const EXCLUDED: &str = ".codex/";

/// `entry`, a folder of the worktree's root (`.codex/`) or a file in one
/// (`.zcode/config.json`), added to the repository's `info/exclude` (in its common dir,
/// which every worktree reads), unless git already leaves it out. git
/// itself is asked (`git::ignored`), so that its exclude sources are read
/// as it reads them: in its order of precedence, the last matching line of
/// each deciding, `!` taking back in what a line before it left out (a
/// `.codex/` followed by `!/.codex/` leaves nothing out), and patterns
/// other than the name (`.c*`). The line goes at the end of the file,
/// after any line there that takes `.codex/` back in; not when the file's
/// last word on `.codex/` is already that line ([`excludes`], its lines
/// matched with or without case as git matches them, `core.ignoreCase`): a
/// `.gitignore` that takes it back in would otherwise get the file one more
/// line at each run (review of 5ccdc59). Then git is asked again: a
/// `.gitignore` comes before `info/exclude`, and its `!/.codex/` still
/// takes it back in ([`Excluded::Overridden`]).
pub fn exclude(root: &Path, entry: &str) -> Result<Excluded> {
    let Some(common) = nomd_core::git::common_dir(root) else {
        return Ok(Excluded::NoGit);
    };
    if nomd_core::git::ignored(root, entry) == Some(true) {
        return Ok(Excluded::Present);
    }
    let file = common.join("info").join("exclude");
    let text = read_or_empty(&file)?;
    let added = !excludes(&text, entry, nomd_core::git::ignore_case(root));
    if added {
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        }
        let mut out = text;
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(entry);
        out.push('\n');
        std::fs::write(&file, out).with_context(|| format!("writing {}", file.display()))?;
    }
    Ok(
        match (nomd_core::git::ignored(root, entry) == Some(false), added) {
            (true, added) => Excluded::Overridden { file, added },
            (false, true) => Excluded::Added(file),
            (false, false) => Excluded::Present,
        },
    )
}

/// Whether the exclude file's text `text` has the line [`exclude`] writes
/// with no line after it that may take `.codex/` back in ([`takes_back`]):
/// a line there after it of another pattern could only leave `.codex/` out
/// as well, and a `!` of something else (`!keep.log`, review of 8739e19)
/// leaves it as it is, so the file's last word on `.codex/` is that line,
/// and the same line at the end would change nothing. git ignores the
/// spaces that end a line. `ignore_case`: git matches without case
/// ([`takes_back`]).
fn excludes(text: &str, entry: &str, ignore_case: bool) -> bool {
    let mut excludes = false;
    for line in text.lines() {
        if line.trim_end_matches(' ') == entry {
            excludes = true;
        } else if takes_back(line, entry, ignore_case) {
            excludes = false;
        }
    }
    excludes
}

/// Whether the line `line` of an exclude file is a negation (`!`) whose
/// pattern may match the worktree root's `.codex` folder, as git matches a
/// pattern of `info/exclude` (gitignore(5)): a `/` at its end (folders
/// only) or at its start (from the root) changes nothing for it, `*` and
/// `?` take no `/`, `**/` takes any folders or none, and a pattern of a
/// path under `.codex/` (`!.codex/hooks.json`) cannot take back what is in
/// a folder left out. Without a case when `ignore_case`, the repository's
/// `core.ignoreCase` (`git::ignore_case`), as git matches then; with it
/// otherwise (review of b6794c0: under `core.ignoreCase=false` a
/// `!.CODEX/` takes nothing back, and taken to, it got the line written
/// again). A pattern with no `/` in it matches the name of a file entry
/// (`config.json`), another its path. One that is no pattern nomd can read may: then the line goes in
/// again, at worst one more.
fn takes_back(line: &str, entry: &str, ignore_case: bool) -> bool {
    let Some(pattern) = line.strip_prefix('!') else {
        return false;
    };
    let pattern = pattern.trim_end_matches(' ');
    let pattern = pattern.strip_suffix('/').unwrap_or(pattern);
    let path = entry.trim_end_matches('/');
    let path = if pattern.contains('/') {
        path
    } else {
        path.rsplit('/').next().unwrap_or(path)
    };
    let pattern = pattern.strip_prefix('/').unwrap_or(pattern);
    globset::GlobBuilder::new(pattern)
        .literal_separator(true)
        .backslash_escape(true)
        .case_insensitive(ignore_case)
        .build()
        .map_or(true, |g| g.compile_matcher().is_match(path))
}

/// Codex's home: `$CODEX_HOME`, or `~/.codex`.
fn codex_home() -> Option<PathBuf> {
    if let Some(home) = std::env::var_os("CODEX_HOME").filter(|h| !h.is_empty()) {
        return Some(PathBuf::from(home));
    }
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(|h| PathBuf::from(h).join(DIR))
}

/// Whether Codex runs nomd's SessionStart hook for the worktree at `root`,
/// for each of its sources ([`START_MATCHER`]), by its `.codex/hooks.json`
/// and Codex's home's together, their matchers read as Codex reads them
/// ([`Need::left`]): what `init` would leave as it is. The MCP server then
/// leaves the guide to the start context (#82).
pub fn start_hook_installed(root: &Path) -> bool {
    hook_installed(root, Event::SessionStart, &start_need())
}

/// Whether Codex runs nomd's hook before its `Bash` tool for the worktree
/// at `root`, where [`start_hook_installed`] looks and as it reads them: a
/// group of the user's whose matcher covers `Bash` too
/// (`Bash|mcp__nomd__.*`, `*`) counts. `init --harness codex` adds it once
/// a rule has a command trigger (#202), and a new trigger too
/// ([`add_shell_hook`]).
pub fn shell_hook_installed(root: &Path) -> bool {
    shell_needs().all(|need| hook_installed(root, Event::PreToolUse, &need))
}

/// Adds that hook alone to the `.codex/hooks.json` of the worktree at
/// `root`, in a group at the end, and gives the file back (#708): the other
/// hooks, and the MCP server, may be in Codex's home.
pub fn add_shell_hook(root: &Path) -> Result<PathBuf> {
    let mut file = JsonFile::read(root.join(DIR).join(HOOKS_FILE))?;
    let top = file.value.as_object_mut().context("it is not an object")?;
    let event = Event::PreToolUse;
    let groups = json_file::object(top, "hooks")?
        .entry(event.name())
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .with_context(|| format!("its hooks.{} is not a JSON array", event.name()))?;
    for need in shell_needs() {
        if !hook_installed(root, event, &need) {
            groups.push(json!({"matcher": need.matcher, "hooks": [handler(event)]}));
        }
    }
    exclude(root, EXCLUDED)?;
    file.write(true)?;
    Ok(file.path)
}

fn hook_installed(root: &Path, event: Event, need: &Need) -> bool {
    let groups: Vec<serde_json::Value> = [Some(root.join(DIR)), codex_home()]
        .into_iter()
        .flatten()
        .filter_map(|dir| std::fs::read_to_string(dir.join(HOOKS_FILE)).ok())
        .filter_map(|raw| hook::parse_settings(&raw).ok())
        .filter_map(|v| v["hooks"][event.name()].as_array().cloned())
        .flatten()
        .collect();
    need.left(&groups, event) == Left::Nothing
}

#[cfg(test)]
mod tests {
    use super::*;

    fn added(n: usize) -> Installed {
        Installed {
            added: n,
            partial: Vec::new(),
        }
    }

    /// #649: every event of Codex's, once, in shell form with the harness;
    /// SessionStart for each of Codex's sources (review of f1a6e3e: it had
    /// no matcher); SessionEnd within Codex's 3 s; the context limit off
    /// where a hook brings context, and only there.
    #[test]
    fn the_hooks_are_codexs_and_go_in_once() {
        let mut file = json!({});
        assert_eq!(install_hooks(&mut file, false).unwrap(), added(7));
        let hooks = file["hooks"].as_object().unwrap();
        let names: Vec<&str> = hooks.keys().map(String::as_str).collect();
        assert_eq!(
            names,
            [
                "SessionStart",
                "UserPromptSubmit",
                "Stop",
                "PreToolUse",
                "SubagentStart",
                "SubagentStop",
                "SessionEnd"
            ]
        );
        let only = |event: &str| hooks[event][0]["hooks"][0].clone();
        assert_eq!(
            only("SessionStart"),
            json!({"type": "command", "command": "nomd hook --harness codex session-start",
                   "timeout": 30, "additionalContextLimit": 0})
        );
        assert_eq!(
            hooks["SessionStart"][0]["matcher"],
            "startup|resume|clear|compact|fork"
        );
        for event in ["UserPromptSubmit", "Stop", "SessionEnd", "SubagentStart"] {
            assert!(hooks[event][0].get("matcher").is_none(), "{event}");
        }
        assert_eq!(only("SessionEnd")["timeout"], 3);
        assert_eq!(only("Stop").get("additionalContextLimit"), None);
        assert_eq!(only("SubagentStop").get("additionalContextLimit"), None);
        assert_eq!(only("UserPromptSubmit")["additionalContextLimit"], 0);
        assert_eq!(hooks["PreToolUse"][0]["matcher"], "mcp__nomd__.*");
        assert_eq!(hooks["PreToolUse"].as_array().unwrap().len(), 1);
        for (event, groups) in hooks {
            for g in groups.as_array().unwrap() {
                let h = &g["hooks"][0];
                assert!(h.get("args").is_none(), "{event}");
                assert!(
                    h["command"]
                        .as_str()
                        .unwrap()
                        .starts_with("nomd hook --harness codex "),
                    "{event}"
                );
            }
        }
        // Again: nothing; with a command trigger, only Bash's group, which
        // stays when the install runs without one.
        let before = file.clone();
        assert_eq!(install_hooks(&mut file, false).unwrap(), added(0));
        assert_eq!(file, before);
        assert_eq!(install_hooks(&mut file, true).unwrap(), added(1));
        assert_eq!(file["hooks"]["PreToolUse"][1]["matcher"], "Bash");
        let with_bash = file.clone();
        assert_eq!(install_hooks(&mut file, true).unwrap(), added(0));
        assert_eq!(install_hooks(&mut file, false).unwrap(), added(0));
        assert_eq!(file, with_bash);
    }

    /// nomd's handler of `event` as a user may write it: with spacing of
    /// their own and options nomd does not write.
    fn mine(event: &str) -> serde_json::Value {
        json!({"type": "command", "command": format!(" nomd  hook --harness codex {event}"),
               "timeout": 9, "statusMessage": "nomd"})
    }

    /// Review of 5ccdc59 (#649): nomd's hook already there is read by what
    /// Codex runs it for, its matcher read as Codex reads one, and kept as
    /// it is where it runs for what nomd needs: under a matcher wider than
    /// nomd's, the same, or one that takes nomd's in (`Bash|mcp__nomd__.*`,
    /// with no rule asking for Bash: its hook before Bash stays), with its
    /// options. Only what it leaves out is added, never where it runs: a
    /// group of nomd's matcher where it runs for none of it, one of the
    /// names left out where it runs for some. UserPromptSubmit and Stop
    /// run whatever their matcher, even one that is no expression.
    #[test]
    fn nomds_hook_is_kept_where_it_runs_and_completed_where_not() {
        let mut base = json!({});
        install_hooks(&mut base, true).unwrap();
        let tools = nomd_tools();
        assert!(tools.len() > 20 && tools.iter().all(|t| t.starts_with("mcp__nomd__")));
        let others: Vec<&str> = tools
            .iter()
            .map(String::as_str)
            .filter(|t| !matches!(*t, "mcp__nomd__show" | "mcp__nomd__todo"))
            .collect();
        let others = others.join("|");
        let none: Option<&str> = None;
        // The event, the user's matcher of nomd's hook, whether a rule has
        // a command trigger, and the matchers of the groups added.
        type Case<'a> = (&'a str, Option<&'a str>, bool, &'a [Option<&'a str>]);
        let cases: &[Case] = &[
            // The review's: with no command trigger, and with one.
            ("PreToolUse", Some("Bash|mcp__nomd__.*"), false, &[]),
            ("PreToolUse", Some("Bash|mcp__nomd__.*"), true, &[]),
            ("PreToolUse", Some("*"), true, &[]),
            ("PreToolUse", Some(""), true, &[]),
            ("PreToolUse", none, true, &[]),
            ("PreToolUse", Some(".*"), true, &[]),
            ("PreToolUse", Some("^(Bash|mcp__nomd__.+)$"), true, &[]),
            ("PreToolUse", Some("mcp__.*"), false, &[]),
            ("PreToolUse", Some("mcp__.*"), true, &[Some("Bash")]),
            ("PreToolUse", Some("Bash"), false, &[Some("mcp__nomd__.*")]),
            (
                "PreToolUse",
                Some("bash|BASH"),
                true,
                &[Some("mcp__nomd__.*"), Some("Bash")],
            ),
            (
                "PreToolUse",
                Some("mcp__nomd__show|mcp__nomd__todo"),
                false,
                &[Some(others.as_str())],
            ),
            ("SessionStart", none, false, &[]),
            ("SessionStart", Some("*"), false, &[]),
            (
                "SessionStart",
                Some("startup|resume|clear|compact|fork|new"),
                false,
                &[],
            ),
            (
                "SessionStart",
                Some("^(?:startup|resume|clear|compact|fork)$"),
                false,
                &[],
            ),
            (
                "SessionStart",
                Some("startup"),
                false,
                &[Some("resume|clear|compact|fork")],
            ),
            (
                "SessionStart",
                Some("^(startup|resume)$"),
                false,
                &[Some("clear|compact|fork")],
            ),
            ("SessionStart", Some("start"), false, &[Some(START_MATCHER)]),
            (
                "SessionStart",
                Some("(startup"),
                false,
                &[Some(START_MATCHER)],
            ),
            ("Stop", Some("anything"), false, &[]),
            ("UserPromptSubmit", Some("(no expression"), false, &[]),
            ("SessionEnd", Some("other"), false, &[]),
            ("SessionEnd", Some("o.*"), false, &[]),
            ("SessionEnd", Some("logout"), false, &[none]),
            ("SubagentStart", Some(".*"), false, &[]),
            ("SubagentStart", Some("$"), false, &[]),
            ("SubagentStart", Some("(?s)^.*$"), false, &[]),
            ("SubagentStop", Some("^"), false, &[]),
        ];
        for &(event, matcher, shell, more) in cases {
            let at = Harness::Codex
                .events()
                .into_iter()
                .find(|e| e.name() == event)
                .unwrap();
            let mut group = json!({"hooks": [mine(at.arg())]});
            if let Some(m) = matcher {
                group["matcher"] = json!(m);
            }
            let mut file = base.clone();
            file["hooks"][event] = json!([group.clone()]);
            let done = install_hooks(&mut file, shell).unwrap();
            let case = format!("{event} {matcher:?} {shell}");
            assert_eq!(done, added(more.len()), "{case}: {file:#}");
            let groups = file["hooks"][event].as_array().unwrap();
            assert_eq!(groups[0], group, "{case}");
            assert_eq!(groups.len(), 1 + more.len(), "{case}: {groups:?}");
            for (g, m) in groups[1..].iter().zip(more) {
                assert_eq!(g.get("matcher").and_then(|m| m.as_str()), *m, "{case}");
                assert_eq!(g["hooks"], json!([handler(at)]), "{case}");
            }
            for other in Harness::Codex.events() {
                if other != at {
                    assert_eq!(file["hooks"][other.name()], base["hooks"][other.name()]);
                }
            }
            let right = file.clone();
            assert_eq!(install_hooks(&mut file, shell).unwrap(), added(0), "{case}");
            assert_eq!(file, right, "{case}");
        }

        // A matcher of names that are not all words: an expression, each
        // name matched whole.
        let m = names_matcher(&["a-b", "c"]);
        assert_eq!(m, "^(?:a\\-b|c)$");
        let m = Matcher::of(&json!({ "matcher": m }));
        assert!(m.matches("a-b") && m.matches("c"));
        assert!(!m.matches("xa-b") && !m.matches("cc"));
        assert!(!Matcher::of(&json!({"matcher": 1})).matches("Bash"));
        assert!(Matcher::of(&json!({"matcher": null})).matches("Bash"));
    }

    /// Review of 8739e19 (#649): a SubagentStart or SubagentStop of nomd's
    /// under matchers of a few agent types, in groups of its own or with
    /// the user's hooks, each with options of its own: every group stays
    /// where it is, as it is (Codex keys a hook's trust by the indexes of
    /// its group and handler), and one group is added at the end, for every
    /// type but those ([`all_but`]), with nomd's options: each subagent runs
    /// nomd's hook once, the types of the user's groups with theirs. A
    /// matcher Codex does not load covers nothing. Under a regular
    /// expression of the user's that does not match every type, nothing is
    /// added and the event is said. Then a run changes nothing.
    #[test]
    fn a_subagent_hook_of_a_few_types_gets_a_group_for_the_others() {
        let theirs = json!({"type": "command", "command": "theirs"});
        let mut nomds_30 = mine("subagent-start");
        nomds_30["timeout"] = json!(30);
        let start = json!([
            {"matcher": "worker", "hooks": [mine("subagent-start")]},
            {"matcher": "explorer", "hooks": [theirs.clone(), nomds_30]},
            {"matcher": "default", "hooks": [theirs.clone()]},
            {"matcher": "(bad", "hooks": [mine("subagent-start")]},
        ]);
        let stop = json!([
            {"matcher": "work.*", "hooks": [mine("subagent-stop")]},
            {"matcher": "explorer", "hooks": [theirs]},
        ]);
        let mut file = json!({"hooks": {"SubagentStart": start, "SubagentStop": stop}});
        let done = install_hooks(&mut file, false).unwrap();
        assert_eq!(
            done,
            Installed {
                added: 6,
                partial: vec!["SubagentStop"]
            },
            "{file:#}"
        );
        let groups = file["hooks"]["SubagentStart"].as_array().unwrap();
        assert_eq!(groups.len(), 5, "{groups:#?}");
        assert_eq!(groups[..4], start.as_array().unwrap()[..]);
        assert_eq!(groups[4]["hooks"], json!([handler(Event::SubagentStart)]));
        let m = groups[4]["matcher"].as_str().unwrap();
        assert_eq!(m, all_but(&["worker", "explorer"]));
        let m = Matcher::of(&groups[4]);
        for t in ["default", "my-agent 2.é", "workers", "explore", ""] {
            assert!(m.matches(t), "{t}");
        }
        assert!(!m.matches("worker") && !m.matches("explorer"));
        assert_eq!(file["hooks"]["SubagentStop"], stop);

        let right = file.clone();
        assert_eq!(
            install_hooks(&mut file, true).unwrap(),
            Installed {
                added: 1,
                partial: vec!["SubagentStop"]
            }
        );
        assert_eq!(
            file["hooks"]["SubagentStart"],
            right["hooks"]["SubagentStart"]
        );
        assert_eq!(file["hooks"]["SubagentStop"], stop);

        // Only under a matcher Codex does not load: a group for all.
        let mut file = json!({"hooks": {"SubagentStop": [
            {"matcher": "(bad", "hooks": [mine("subagent-stop")]},
        ]}});
        install_hooks(&mut file, false).unwrap();
        let groups = file["hooks"]["SubagentStop"].as_array().unwrap();
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[1], json!({"hooks": [handler(Event::SubagentStop)]}));
    }

    /// Review of b6794c0 (#649): a SubagentStart or SubagentStop of nomd's
    /// under a regular expression that matched four names taken as samples
    /// of every type was taken to run for every subagent: under
    /// `^(?:default|explorer|worker|my-.*)$` a custom agent `reviewer` got
    /// no hook of nomd's and `init` said nothing. Now that is told by the
    /// expression's structure: there nothing is added (a group for the
    /// others would run nomd's hook twice for some) and the event is said.
    /// The same when the group of names of a type is taken out after nomd
    /// added the one for every other type, or one more is put beside them:
    /// that group, the same names' alone, runs nomd's hook once for every
    /// type, and is left as it is with no word.
    #[test]
    fn a_subagent_hook_under_an_expression_is_complete_only_by_its_structure() {
        let partial = |event: &'static str| Installed {
            added: 0,
            partial: vec![event],
        };
        // The review's: the expression matches the four names, not reviewer.
        let review = "^(?:default|explorer|worker|my-.*)$";
        let re = regex::Regex::new(review).unwrap();
        assert!(
            ["default", "explorer", "worker", "my-agent 2.é"]
                .iter()
                .all(|t| re.is_match(t))
        );
        assert!(!re.is_match("reviewer"));
        let group = json!({"matcher": review, "hooks": [mine("subagent-start")]});
        let mut file = json!({"hooks": {"SubagentStart": [group.clone()]}});
        assert_eq!(
            install_hooks(&mut file, false).unwrap(),
            Installed {
                added: 6,
                partial: vec!["SubagentStart"]
            }
        );
        assert_eq!(file["hooks"]["SubagentStart"], json!([group]));
        let right = file.clone();
        assert_eq!(
            install_hooks(&mut file, false).unwrap(),
            partial("SubagentStart")
        );
        assert_eq!(file, right);

        // A group of names, then the one nomd adds for every other type.
        let reviewer = json!({"matcher": "reviewer", "hooks": [mine("subagent-stop")]});
        let mut file = json!({"hooks": {"SubagentStop": [reviewer.clone()]}});
        let done = install_hooks(&mut file, false).unwrap();
        assert_eq!(done.partial, Vec::<&str>::new());
        let groups = file["hooks"]["SubagentStop"].as_array().unwrap().clone();
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[1]["matcher"], all_but(&["reviewer"]));
        let once = file.clone();
        let mut again = file.clone();
        assert_eq!(install_hooks(&mut again, false).unwrap(), added(0));
        assert_eq!(again, once);
        // The group of reviewer taken out: reviewer has no hook of nomd's.
        let mut taken = json!({"hooks": {"SubagentStop": [groups[1].clone()]}});
        let before = taken.clone();
        assert_eq!(
            install_hooks(&mut taken, false).unwrap().partial,
            ["SubagentStop"]
        );
        assert_eq!(
            taken["hooks"]["SubagentStop"],
            before["hooks"]["SubagentStop"]
        );
        // One more group of names beside them: tester runs it twice.
        let mut more = once.clone();
        more["hooks"]["SubagentStop"]
            .as_array_mut()
            .unwrap()
            .push(json!({"matcher": "tester", "hooks": [mine("subagent-stop")]}));
        let before = more.clone();
        assert_eq!(
            install_hooks(&mut more, false).unwrap().partial,
            ["SubagentStop"]
        );
        assert_eq!(
            more["hooks"]["SubagentStop"],
            before["hooks"]["SubagentStop"]
        );
        // The same names in two groups, in another order: the same one.
        let mut split = json!({"hooks": {"SubagentStart": [
            {"matcher": "worker|explorer", "hooks": [mine("subagent-start")]},
        ]}});
        install_hooks(&mut split, false).unwrap();
        let mut split = json!({"hooks": {"SubagentStart": [
            {"matcher": "explorer", "hooks": [mine("subagent-start")]},
            {"matcher": "worker|explorer", "hooks": [mine("subagent-start")]},
            split["hooks"]["SubagentStart"][1].clone(),
        ]}});
        let before = split.clone();
        install_hooks(&mut split, false).unwrap();
        assert_eq!(
            split["hooks"]["SubagentStart"],
            before["hooks"]["SubagentStart"]
        );
        // Two expressions of every type: nothing, as one.
        let mut two = json!({"hooks": {"SubagentStart": [
            {"matcher": "worker", "hooks": [mine("subagent-start")]},
            {"matcher": ".*", "hooks": [mine("subagent-start")]},
        ]}});
        let before = two.clone();
        install_hooks(&mut two, false).unwrap();
        assert_eq!(
            two["hooks"]["SubagentStart"],
            before["hooks"]["SubagentStart"]
        );
    }

    /// Review of b6794c0 (#649): a regular expression is taken to match
    /// every name only by its structure ([`matches_every`]), and then it
    /// does: Codex's reading of it (`is_match`) matches each name tried,
    /// the empty one, line breaks and the review's `reviewer` among them.
    /// One it cannot tell so is not taken to: each of these leaves a name
    /// out, but the last two, which match every name and nomd does not tell
    /// so (a note of `init`'s more, not a hook less).
    #[test]
    fn an_expression_matches_every_name_only_by_its_structure() {
        let tried = [
            "",
            "\n",
            "\r\n",
            "a\nb",
            "reviewer",
            "default",
            "my-agent 2.é",
            " ",
            "-",
            "日本",
        ];
        for every in [
            ".*",
            ".*?",
            "^",
            "$",
            "\\A",
            "\\z",
            "(?m)^",
            "(?m)$",
            "(?mR)$",
            "(?:)",
            "x?",
            "(x|)",
            "x*y*",
            "^.*",
            ".*$",
            "[^\\n]*\\z",
            "^|$",
            "^(?:a|.*)",
            "(?s)^.*$",
            "^(?s:.*)$",
            "\\A[\\s\\S]*\\z",
            "^(?:(?s).*)$",
            "^(?s:.)*$",
            "(?s)^(.*)$",
            "^(?:x|(?s:.*))$",
        ] {
            assert!(matches_every(every), "{every}");
            let re = regex::Regex::new(every).unwrap();
            for t in tried {
                assert!(re.is_match(t), "{every} {t:?}");
            }
        }
        let all_but_reviewer = all_but(&["reviewer"]);
        for (some, out) in [
            ("^(?:default|explorer|worker|my-.*)$", "reviewer"),
            (".+", ""),
            (".", ""),
            ("^.*$", "a\nb"),
            ("^$", "a"),
            ("\\b", "-"),
            ("\\B", "a"),
            ("\\b{start-half}$", "a"),
            ("work.*", "reviewer"),
            ("(?i)WORK.*", "reviewer"),
            ("^(?:x|.*)$", "a\nb"),
            ("^(?s:.)+$", ""),
            ("^(?s:.)*x$", ""),
            ("^x(?s:.*)", ""),
            ("(?s:.*)x", ""),
            ("(?:^(?s:.*)x){1,2}", ""),
            (all_but_reviewer.as_str(), "reviewer"),
        ] {
            assert!(!matches_every(some), "{some}");
            assert!(
                !regex::Regex::new(some).unwrap().is_match(out),
                "{some} {out:?}"
            );
        }
        for every_untold in ["^(?s:.+)?$", "(?m)^.*$"] {
            assert!(!matches_every(every_untold), "{every_untold}");
            let re = regex::Regex::new(every_untold).unwrap();
            for t in tried {
                assert!(re.is_match(t), "{every_untold} {t:?}");
            }
        }
        assert!(!matches_every("(bad"));
    }

    /// Review of 8739e19 (#649): the matcher of every name but some, as
    /// Codex reads it (a regular expression, its `is_match`), matches each
    /// name that is not one of them, the empty one, their beginnings, more
    /// after them, line breaks and characters of any script included, and
    /// none of them.
    #[test]
    fn the_matcher_of_all_but_some_names_matches_every_other() {
        let sets: &[&[&str]] = &[
            &["worker"],
            &["worker", "explorer", "default"],
            &["a", "ab", "abc", "b"],
            &["a_b", "ab", "a_b"],
            &["é-1", "x y"],
        ];
        for &names in sets {
            let m = Matcher::of(&json!({ "matcher": all_but(names) }));
            assert!(matches!(m, Matcher::Pattern(_)), "{names:?}");
            let mut tried: Vec<String> = vec![
                String::new(),
                "\n".into(),
                "default".into(),
                "my-agent 2.é".into(),
            ];
            for n in names {
                let chars: Vec<char> = n.chars().collect();
                for i in 0..chars.len() {
                    tried.push(chars[..i].iter().collect());
                    tried.push(chars[i + 1..].iter().collect());
                }
                for more in ["x", "\n", "é", "_"] {
                    tried.push(format!("{n}{more}"));
                    tried.push(format!("{more}{n}"));
                }
            }
            for t in &tried {
                assert_eq!(
                    m.matches(t),
                    !names.contains(&t.as_str()),
                    "{names:?} {t:?}"
                );
            }
            for n in names {
                assert!(!m.matches(n), "{names:?} {n}");
            }
        }
        assert_eq!(
            all_but(&["ab", "a"]),
            "^(?:a(?:b(?s:.)+|[^b](?s:.)*)|[^a](?s:.)*)?$"
        );
    }

    /// Review of 8739e19 (#649): a handler's command is the one Codex runs
    /// on this system: on Windows its `commandWindows` (or
    /// `command_windows`) when it has one, elsewhere its `command`. So on
    /// Windows a `commandWindows` of nomd's under a `command` of a Unix
    /// script runs nomd's hook before `Bash`, and nothing is added for it
    /// (Codex would run both); a `command` of nomd's under a
    /// `commandWindows` of another does not, and nomd's goes in.
    #[test]
    fn the_command_is_the_one_codex_runs_here() {
        let nomds = "nomd hook --harness codex pre-tool-use";
        let both = |command: &str, windows: serde_json::Value| json!({"type": "command", "command": command, "commandWindows": windows});
        let unix = both("./hook.sh", json!(nomds));
        assert_eq!(command_on(&unix, true), Some(nomds));
        assert_eq!(command_on(&unix, false), Some("./hook.sh"));
        let other = both(nomds, json!("other.cmd"));
        assert_eq!(command_on(&other, true), Some("other.cmd"));
        assert_eq!(command_on(&other, false), Some(nomds));
        let null = both(nomds, serde_json::Value::Null);
        assert_eq!(command_on(&null, true), Some(nomds));
        let alias = json!({"type": "command", "command": "x", "command_windows": nomds});
        assert_eq!(command_on(&alias, true), Some(nomds));
        assert_eq!(command_on(&alias, false), Some("x"));

        for (handler, runs_here) in [(unix, cfg!(windows)), (other, !cfg!(windows))] {
            let bash = json!({"matcher": "^Bash$", "hooks": [handler]});
            let mut file = json!({"hooks": {"PreToolUse": [bash.clone()]}});
            install_hooks(&mut file, true).unwrap();
            let groups = file["hooks"]["PreToolUse"].as_array().unwrap();
            assert_eq!(groups[0], bash);
            let matchers: Vec<&str> = groups[1..]
                .iter()
                .map(|g| g["matcher"].as_str().unwrap())
                .collect();
            if runs_here {
                assert_eq!(matchers, ["mcp__nomd__.*"], "{bash}");
            } else {
                assert_eq!(matchers, ["mcp__nomd__.*", "Bash"], "{bash}");
            }
        }
    }

    /// Review of 5ccdc59 (#649): the line of the exclude is there when the
    /// file's last word on `.codex/` is that line: a pattern after it does
    /// not change that, a line that may take `.codex/` back in does. Review
    /// of 8739e19: a `!` of something else does not. Review of b6794c0: a
    /// negation of other case takes it back in only where git matches
    /// without case (`core.ignoreCase`); every other line reads the same
    /// either way.
    #[test]
    fn the_exclude_line_is_found_where_it_holds() {
        for (text, there) in [
            ("", false),
            (".codex/\n", true),
            ("*.log\n.codex/", true),
            (".codex/  \r\n*.log\r\n", true),
            (".codex/\n!/.codex/\n", false),
            (".codex/\n!/.codex/\n.codex/\n", true),
            ("/.codex/\n", false),
            ("# .codex/\n", false),
            (" .codex/\n", false),
            // Negations of something else.
            (".codex/\n!keep.log\n", true),
            (".codex/\n!*.log\n", true),
            (".codex/\n!.codex/hooks.json\n", true),
            (".codex/\n!sub/.codex/\n", true),
            (".codex/\n!.codexx\n", true),
            (".codex/\n\\!.codex\n", true),
            // Negations that may take it back in.
            (".codex/\n!.codex\n", false),
            (".codex/\n!.codex/ \n", false),
            (".codex/\n!.c*\n", false),
            (".codex/\n!*\n", false),
            (".codex/\n!*/\n", false),
            (".codex/\n!**/.codex\n", false),
            (".codex/\n![.]codex\n", false),
            (".codex/\n!.?odex\n", false),
            (".codex/\n![\n", false),
        ] {
            for ignore_case in [false, true] {
                assert_eq!(
                    excludes(text, EXCLUDED, ignore_case),
                    there,
                    "{text:?} {ignore_case}"
                );
            }
        }
        // Of other case: by core.ignoreCase.
        for text in [
            ".codex/\n!.CODEX\n",
            ".codex/\n!.CODEX/\n",
            ".codex/\n!/.Codex/\n",
            ".codex/\n!.C*\n",
            ".codex/\n![.]CODEX\n",
        ] {
            assert!(excludes(text, EXCLUDED, false), "{text:?}");
            assert!(!excludes(text, EXCLUDED, true), "{text:?}");
        }
    }

    /// Another's hooks and fields stay; a nomd hook written with other
    /// spacing is nomd's; one of Claude Code's form is not Codex's.
    #[test]
    fn the_hooks_merge_into_what_is_there() {
        let mut file = json!({
            "description": "the team's",
            "hooks": {
                "Stop": [{"hooks": [{"type": "command", "command": "  nomd  hook --harness codex stop "}]}],
                "SessionStart": [{"matcher": "startup", "hooks": [{"type": "command", "command": "echo hi"}]}],
                "PostToolUse": [{"matcher": "Bash", "hooks": [{"type": "command", "command": "lint"}]}],
                "PreToolUse": [{"matcher": "Bash", "hooks": [{"type": "command", "command": "nomd hook pre-tool-use"}]}]
            }
        });
        assert_eq!(install_hooks(&mut file, true).unwrap(), added(7));
        assert_eq!(file["description"], "the team's");
        assert_eq!(file["hooks"]["Stop"].as_array().unwrap().len(), 1);
        assert_eq!(
            file["hooks"]["PostToolUse"][0]["hooks"][0]["command"],
            "lint"
        );
        let start = file["hooks"]["SessionStart"].as_array().unwrap();
        assert_eq!(start.len(), 2);
        assert_eq!(start[0]["hooks"][0]["command"], "echo hi");
        assert_eq!(start[0]["matcher"], "startup");
        assert_eq!(start[1]["matcher"], START_MATCHER);
        let pre = file["hooks"]["PreToolUse"].as_array().unwrap();
        assert_eq!(pre.len(), 3);
        assert_eq!(pre[0]["hooks"][0]["command"], "nomd hook pre-tool-use");
        for bad in [
            json!([]),
            json!({"hooks": []}),
            json!({"hooks": {"Stop": {}}}),
        ] {
            assert!(install_hooks(&mut bad.clone(), false).is_err(), "{bad}");
        }
    }

    /// The server goes in the `mcp_servers` table, inline or not, keeping
    /// comments and the other servers; one named nomd is never replaced.
    #[test]
    fn the_server_merges_into_the_config() {
        let mut doc: DocumentMut =
            "# mine\nmodel = \"gpt-5\"\n\n[mcp_servers.other]\ncommand = \"x\"\n"
                .parse()
                .unwrap();
        assert_eq!(add_server(&mut doc).unwrap(), Server::Added);
        let text = doc.to_string();
        assert!(text.starts_with("# mine\nmodel = \"gpt-5\"\n"), "{text}");
        assert!(
            text.contains("[mcp_servers.other]\ncommand = \"x\"\n"),
            "{text}"
        );
        assert!(
            text.contains(
                "[mcp_servers.nomd]\ncommand = \"nomd\"\nargs = [\"mcp\", \"--harness\", \"codex\"]\n"
            ),
            "{text}"
        );
        assert!(text.contains("env_vars = [\"NOMD_DB\", "), "{text}");
        assert_eq!(add_server(&mut doc).unwrap(), Server::Present);
        assert_eq!(doc.to_string(), text);

        let mut empty = DocumentMut::new();
        assert_eq!(add_server(&mut empty).unwrap(), Server::Added);
        assert!(
            empty.to_string().starts_with("[mcp_servers.nomd]\n"),
            "{empty}"
        );

        let mut inline: DocumentMut = "mcp_servers = { a = { command = \"a\" } }\n"
            .parse()
            .unwrap();
        assert_eq!(add_server(&mut inline).unwrap(), Server::Added);
        let reread: DocumentMut = inline.to_string().parse().unwrap();
        assert!(runs_server(&reread["mcp_servers"]["nomd"]), "{inline}");
        assert_eq!(reread["mcp_servers"]["a"]["command"].as_str(), Some("a"));

        let mut theirs: DocumentMut = "[mcp_servers.nomd]\ncommand = \"nomd\"\nargs = [\"mcp\"]\n"
            .parse()
            .unwrap();
        let before = theirs.to_string();
        assert_eq!(add_server(&mut theirs).unwrap(), Server::Other);
        assert_eq!(theirs.to_string(), before);

        let mut bad: DocumentMut = "mcp_servers = 1\n".parse().unwrap();
        assert!(add_server(&mut bad).is_err());
    }

    /// Review of f1a6e3e (#649): a server that runs `nomd mcp --harness
    /// codex` and does not pass on nomd's variables is not taken as
    /// registered: its `env_vars` get the ones missing, after its own,
    /// which stay, by name or as a table; written by hand without
    /// `env_vars`, inline, or as an array of tables. Then it is.
    #[test]
    fn a_servers_env_vars_get_nomds() {
        let all = |doc: &DocumentMut| -> Vec<String> {
            let reread: DocumentMut = doc.to_string().parse().unwrap();
            let vars = &reread["mcp_servers"]["nomd"]["env_vars"];
            match vars {
                Item::ArrayOfTables(t) => t
                    .iter()
                    .map(|t| t["name"].as_str().unwrap().to_owned())
                    .collect(),
                _ => vars
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| {
                        v.as_str()
                            .or_else(|| v.as_inline_table()?.get("name")?.as_str())
                            .unwrap()
                            .to_owned()
                    })
                    .collect(),
            }
        };
        let args = "args = [\"mcp\", \"--harness\", \"codex\"]";

        // By hand, none: all of them.
        let mut none: DocumentMut = format!(
            "# mine\n[mcp_servers.nomd]\ncommand = \"nomd\"\n{args}\nenv = {{ A = \"1\" }}\n"
        )
        .parse()
        .unwrap();
        assert_eq!(
            add_server(&mut none).unwrap(),
            Server::Completed(FORWARDED_ENV.to_vec())
        );
        assert_eq!(all(&none), FORWARDED_ENV);
        assert!(none.to_string().starts_with("# mine\n"), "{none}");
        assert_eq!(none["mcp_servers"]["nomd"]["env"]["A"].as_str(), Some("1"));
        assert_eq!(add_server(&mut none).unwrap(), Server::Present);

        // Some, the user's own among them, one as a table.
        let mut some: DocumentMut = format!(
            "[mcp_servers.nomd]\ncommand = \"nomd\"\n{args}\n\
             env_vars = [\"MINE\", {{ name = \"NOMD_DB\", source = \"local\" }}, \"NOMD_JUDGE\"]\n"
        )
        .parse()
        .unwrap();
        let Server::Completed(added) = add_server(&mut some).unwrap() else {
            panic!("{some}");
        };
        assert_eq!(added.len(), FORWARDED_ENV.len() - 2);
        assert!(!added.contains(&"NOMD_DB") && !added.contains(&"NOMD_JUDGE"));
        let names = all(&some);
        assert_eq!(names[..3], ["MINE", "NOMD_DB", "NOMD_JUDGE"]);
        for name in FORWARDED_ENV {
            assert_eq!(names.iter().filter(|n| *n == name).count(), 1, "{name}");
        }
        assert!(
            some.to_string()
                .contains("{ name = \"NOMD_DB\", source = \"local\" }"),
            "{some}"
        );
        assert_eq!(add_server(&mut some).unwrap(), Server::Present);

        // Inline, and as an array of tables.
        let mut inline: DocumentMut =
            "mcp_servers = { nomd = { command = \"nomd\", args = [\"mcp\", \"--harness\", \"codex\"] } }\n"
                .parse()
                .unwrap();
        assert!(matches!(
            add_server(&mut inline).unwrap(),
            Server::Completed(_)
        ));
        assert_eq!(all(&inline), FORWARDED_ENV);
        let mut tables: DocumentMut = format!(
            "[mcp_servers.nomd]\ncommand = \"nomd\"\n{args}\n\n\
             [[mcp_servers.nomd.env_vars]]\nname = \"MINE\"\n"
        )
        .parse()
        .unwrap();
        assert!(matches!(
            add_server(&mut tables).unwrap(),
            Server::Completed(_)
        ));
        let names = all(&tables);
        assert_eq!(names[0], "MINE");
        assert_eq!(names[1..], FORWARDED_ENV);

        // Not an array: refused.
        let mut odd: DocumentMut =
            format!("[mcp_servers.nomd]\ncommand = \"nomd\"\n{args}\nenv_vars = \"NOMD_DB\"\n")
                .parse()
                .unwrap();
        assert!(add_server(&mut odd).is_err());
    }

    /// #663: a write the database refused as read-only is found in a
    /// command's error, under the context nomd puts on it (`opening <db>`)
    /// too; another error is not one, even one that says the same.
    #[test]
    fn a_write_refused_as_read_only_is_found_in_the_error() {
        let refused = || {
            anyhow::Error::from(nomd_core::Error::from(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_READONLY),
                None,
            )))
        };
        assert!(read_only(&refused()));
        assert!(read_only(&refused().context("opening state.db")));
        let other = anyhow::Error::from(nomd_core::Error::NotFound(9)).context("opening state.db");
        assert!(!read_only(&other));
        assert!(!read_only(&anyhow::anyhow!(
            "database error: attempt to write a readonly database"
        )));
    }

    /// #663, review of b8ff3e4: the shell of Codex's agent is the one whose
    /// session comes from `CODEX_SESSION_ID`, in `harness::SESSION_ENV`'s
    /// order: another harness's variable before it, with text and another
    /// session, makes it that harness's, Claude Code's and an adapter's
    /// (`NOMD_SESSION_ID`) above all; `NOMD_SESSION_ID` with Codex's own
    /// session, or one blank, leaves it Codex's.
    #[test]
    fn the_shell_is_codexs_only_when_the_session_is() {
        let shell = |pairs: &[(&str, &str)]| {
            let pairs: Vec<(String, String)> = pairs
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect();
            let var = |name: &str| {
                pairs
                    .iter()
                    .find(|(k, _)| k == name)
                    .map(|(_, v)| v.clone())
            };
            shell_in(var, crate::harness::session_in(var))
        };
        let codex = (SESSION_ENV, "019b-cx");
        assert!(shell(&[codex]));
        assert!(!shell(&[]));
        assert!(!shell(&[(SESSION_ENV, " \t")]));
        assert!(!shell(&[("CLAUDE_CODE_SESSION_ID", "cc-1")]));
        assert!(!shell(&[("CODEX_THREAD_ID", "t")]));
        for other in [
            "NOMD_SESSION_ID",
            "CLAUDE_CODE_SESSION_ID",
            "KIMI_CODE_SESSION_ID",
            "OPENCODE_SESSION_ID",
        ] {
            assert!(!shell(&[(other, "cc-1"), codex]), "{other}");
            assert!(shell(&[(other, " "), codex]), "{other} blank");
        }
        // Codex's own session under nomd's variable, trimmed as it is read.
        assert!(shell(&[("NOMD_SESSION_ID", " 019b-cx\n"), codex]));
        assert!(shell(&[
            ("NOMD_SESSION_ID", "019b-cx"),
            (SESSION_ENV, " 019b-cx ")
        ]));
        assert!(!shell(&[
            ("NOMD_SESSION_ID", "019b-cx"),
            ("CLAUDE_CODE_SESSION_ID", "cc-1"),
            (SESSION_ENV, "other")
        ]));
        // #655: Codex's session, opened last, chosen over an inherited one.
        let var = |name: &str| match name {
            "CLAUDE_CODE_SESSION_ID" => Some("cc-1".to_owned()),
            SESSION_ENV => Some("019b-cx".to_owned()),
            _ => None,
        };
        assert!(shell_in(var, Some("019b-cx".to_owned())));
        assert!(!shell_in(var, Some("cc-1".to_owned())));
    }
}

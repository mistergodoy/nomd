//! Claude Code's setup: what `nomd init --hooks` (or `--harness claude`)
//! writes in the worktree's `.claude/settings.local.json` (personal, not
//! committed).
//!
//! - nomd's hooks, each in exec form ([`install_hooks`], #519): `"command":
//!   "nomd"` with `"args": ["hook", "<event>"]`, which Claude Code starts
//!   directly. In shell form (`"command": "nomd hook <event>"`, what it wrote
//!   before) the command goes through a shell first: Git Bash on Windows,
//!   about 50 ms more per hook, and the PreToolUse hook runs before every
//!   shell command. A Claude Code older than 2.1.139, which does not know
//!   `args`, would run `nomd` alone through the shell: that is the hook its
//!   input names (`hook::bare`), not clap's 2.
//! - `autoMemoryEnabled: false`, unless the user keeps it on: Claude Code's
//!   auto memory would be a second memory beside the database. What it already
//!   wrote is told, for `nomd md scan` to archive ([`memory_note`]).
//!
//! The file is merged, never overwritten, and keeps its byte order mark; one
//! nomd cannot merge into stops `init` with nothing changed ([`Setup::read`]).
//! The MCP server is the user's to register (`claude mcp add`): `init` says
//! how.
//!
//! Whether nomd's hooks run for a worktree is looked for in that file, in the
//! worktree's `.claude/settings.json` and in the user's
//! ([`start_hook_installed`]). Claude Code runs the hooks of all of them, so
//! `init` adds only what none has (#886), and writes in the first alone: a
//! hook in shell form in another is told ([`shell_form_note`]).

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use nomd_core::mdarchive::{self, Action};
use nomd_core::{Store, location};
use serde_json::{Map, Value, json};

use crate::config_file;
use crate::harness::Harness;
use crate::hook::{Event, NOMD_TOOLS, PROGRAM, TIMEOUT};
use crate::js_regex;
use crate::output::outln;
use crate::skill;

/// The folder of Claude Code's settings, at the worktree's root and in the
/// user's folder.
const DIR: &str = ".claude";

/// The worktree's settings that are the user's own, not committed, in [`DIR`]:
/// where nomd writes.
const LOCAL_SETTINGS: &str = "settings.local.json";

/// Every source Claude Code runs SessionStart for, what a group's matcher is
/// matched against (its hooks reference, 2.1.337): a group of nomd's under
/// some of them alone leaves the sessions of the others with no context
/// (#833).
const START_SOURCES: [&str; 5] = ["startup", "resume", "clear", "compact", "fork"];

/// What starts a compaction, matched as [`START_SOURCES`] are for PreCompact
/// (the same reference; #885).
const COMPACT_TRIGGERS: [&str; 2] = ["manual", "auto"];

/// Why a session ends, matched as [`START_SOURCES`] are for SessionEnd (the
/// same reference; #885).
const END_REASONS: [&str; 5] = ["clear", "resume", "logout", "prompt_input_exit", "other"];

/// How a hook entry (one of a group's `hooks`) runs nomd's hook for an
/// event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Form {
    /// `"command": "nomd", "args": ["hook", "<event>"]`: Claude Code
    /// (2.1.139 and newer) starts nomd itself, with no shell in between
    /// (#519). What `init --hooks` writes.
    Exec,
    /// `"command": "nomd hook <event>"`, no `args`: through a shell (`sh
    /// -c`; on Windows Git Bash, or PowerShell without it), which on
    /// Windows costs about 50 ms more per hook. What `init --hooks` wrote
    /// before #519.
    Shell,
}

/// Whether the hook entry `hook` runs nomd's hook for `event`, and in
/// which form.
fn form(hook: &Value, event: Event) -> Option<Form> {
    let command = hook["command"].as_str()?.trim();
    let words = Harness::ClaudeCode.hook_args(event);
    match hook.get("args") {
        Some(args) => (command == PROGRAM && *args == json!(words)).then_some(Form::Exec),
        None => (command == format!("{PROGRAM} {}", words.join(" "))).then_some(Form::Shell),
    }
}

/// The hook entry `init --hooks` writes for `event`: exec form.
fn entry(event: Event) -> Value {
    json!({
        "type": "command",
        "command": PROGRAM,
        "args": Harness::ClaudeCode.hook_args(event),
        "timeout": TIMEOUT.as_secs(),
    })
}

/// A nomd hook entry in shell form moved to exec form, in place: its other
/// fields (the timeout) kept, `args` right after `command`.
fn to_exec(hook: &mut Value, event: Event) {
    let Some(fields) = hook.as_object() else {
        return;
    };
    let mut exec = Map::new();
    for (key, value) in fields {
        if key == "command" {
            exec.insert(key.clone(), json!(PROGRAM));
            exec.insert(
                "args".to_owned(),
                json!(Harness::ClaudeCode.hook_args(event)),
            );
        } else {
            exec.insert(key.clone(), value.clone());
        }
    }
    *hook = Value::Object(exec);
}

/// Whether Claude Code runs a group of `matcher` for `name` (a tool, or a
/// source of SessionStart), or it is `name` itself (nomd's own
/// `mcp__nomd__.*`): every one with none, blank or `*`; the names of a list split by `|` or `,` (`Bash|Monitor`);
/// a regular expression otherwise. One nomd cannot read as JavaScript does
/// ([`js_regex::read`]: a lookahead, `\x{61}`) takes in none (#796): the group nomd then adds beside it for a
/// tool is added once and runs the hook twice at worst, while taking it as
/// covering could leave a tool without its rules and say nothing. For an event
/// with a list of values nothing is added beside it ([`unreadable`]).
fn covers(matcher: Option<&str>, name: &str) -> bool {
    match matcher {
        None | Some("" | "*") => true,
        Some(m) if m == name => true,
        Some(m)
            if m.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ' ' | ',' | '|')) =>
        {
            m.split(['|', ',']).any(|n| n.trim() == name)
        }
        Some(m) => js_regex::read(m).is_some_and(|r| r.is_match(name)),
    }
}

/// Whether `matcher` is a regular expression [`covers`] cannot read: Claude
/// Code may run its group for any name.
fn unreadable(matcher: &str) -> bool {
    matcher != "*" && js_regex::read(matcher).is_none()
}

/// The `if` of a hook entry, a permission rule (`Bash(git *)`) that narrows
/// the calls Claude Code runs it for; `None` with none.
fn condition(hook: &Value) -> Option<&Value> {
    hook.get("if").filter(|rule| !rule.is_null())
}

/// Whether the `if` of the hook entry `hook` lets it run for every call that
/// `name` (one of [`tool_matchers`]) takes in; without `name`, for some. Claude
/// Code reads `if` on tool events alone, and on any other never runs a hook
/// that has one (its hooks reference). Only a rule of the whole tool leaves
/// nothing out: any other counts as not covering, as in [`covers`], since
/// the group then added runs the hook twice for some calls at worst (#886).
fn unconditional(hook: &Value, event: Event, name: Option<&str>) -> bool {
    let Some(rule) = condition(hook) else {
        return true;
    };
    if event != Event::PreToolUse {
        return false;
    }
    match (name, rule.as_str()) {
        (None, _) => true,
        (Some(_), None) => false,
        (Some(NOMD_TOOLS), Some(rule)) => matches!(rule, "mcp__nomd" | "mcp__nomd__*"),
        (Some(tool), Some(rule)) => rule.strip_suffix("(*)").unwrap_or(rule) == tool,
    }
}

/// Whether a group of a hook group list (`hooks.<Event>`) runs nomd's hook
/// for `event`, in either form; with `matcher`, a group of that matcher
/// (the PreToolUse hook has several, #202) or of one that takes in what it
/// names ([`covers`]), and with no `if` that leaves some of it out
/// ([`unconditional`]). An event with a list of values is asked about one at
/// a time ([`values_left`]).
fn has_command(groups: &[Value], event: Event, matcher: Option<&str>) -> bool {
    groups.iter().any(|g| {
        matcher.is_none_or(|m| covers(g["matcher"].as_str(), m))
            && g["hooks"].as_array().is_some_and(|hs| {
                hs.iter()
                    .any(|h| form(h, event).is_some() && unconditional(h, event, matcher))
            })
    })
}

/// The tools Claude Code runs nomd's PreToolUse hook for, one settings group
/// each (the `matcher`): nomd's own, and every one that runs a shell command,
/// whatever the rules (#688: the nomd a subagent runs there is told apart
/// only by it, #525), one group per tool ([`Harness::shell_tools`]): an
/// install from before #264, with only `Bash`, gets the others.
fn tool_matchers() -> impl Iterator<Item = &'static str> {
    std::iter::once(NOMD_TOOLS).chain(Harness::ClaudeCode.shell_tools().iter().copied())
}

/// The `values` of `event` no group of `groups` runs nomd's hook for, the
/// groups taken together: two, each for some values, may cover them all.
fn values_left(groups: &[Value], event: Event, values: &[&'static str]) -> Vec<&'static str> {
    values
        .iter()
        .copied()
        .filter(|v| !has_command(groups, event, Some(v)))
        .collect()
}

/// What a list of groups lacks for nomd's hook of an event ([`missing`]).
#[derive(Debug, PartialEq, Eq)]
enum Missing {
    /// The matcher of each group to add (`None`: a group with no matcher);
    /// empty: nothing is missing.
    Groups(Vec<Option<String>>),
    /// Some values, maybe, which nomd cannot tell: its hook is under a
    /// regular expression it cannot read ([`unreadable`]), or, for subagent
    /// types, one that does more than name them ([`subagents_missing`]).
    Unknown,
}

/// What `groups` lacks for nomd's hook of `event`. One that runs for some of
/// the event's values gets a group for the others alone (#833, #885): with no
/// matcher, it would run twice for those. So would a group added beside one
/// whose matcher nomd cannot read, for the values that one does run for:
/// nothing is added unless the other groups leave none out.
fn missing(groups: &[Value], event: Event) -> Missing {
    let values: &[&'static str] = match event {
        Event::SessionStart => &START_SOURCES,
        Event::PreCompact => &COMPACT_TRIGGERS,
        Event::SessionEnd => &END_REASONS,
        Event::SubagentStart | Event::SubagentStop => return subagents_missing(groups, event),
        Event::PreToolUse => {
            return Missing::Groups(
                tool_matchers()
                    .filter(|m| !has_command(groups, event, Some(m)))
                    .map(|m| Some(m.to_owned()))
                    .collect(),
            );
        }
        // Claude Code reads no matcher of theirs.
        Event::Prompt | Event::Stop | Event::PostCompact => {
            let there = has_command(groups, event, None);
            return Missing::Groups(if there { vec![] } else { vec![None] });
        }
    };
    let left = values_left(groups, event, values);
    let unread = |g: &Value| {
        g["matcher"].as_str().is_some_and(unreadable)
            && has_command(std::slice::from_ref(g), event, None)
    };
    if !left.is_empty() && groups.iter().any(unread) {
        return Missing::Unknown;
    }
    Missing::Groups(match left.len() {
        0 => vec![],
        n if n == values.len() => vec![None],
        _ => vec![Some(left.join("|"))],
    })
}

/// What the groups `here`, of the file `init` writes in, lack for nomd's hook
/// of `event`, given those `elsewhere`, in the other files. A group elsewhere
/// that alone leaves it [`Missing::Unknown`] then counts for nothing (#886):
/// the hook added here is the same one, which Claude Code runs once
/// ([`install_hooks`]), or at worst twice (that one in shell form), while
/// adding none could leave sessions without it. Only a group here still leaves
/// it unknown.
fn missing_here(here: &[Value], elsewhere: &[Value], event: Event) -> Missing {
    match missing(&[here, elsewhere].concat(), event) {
        Missing::Unknown => {
            let told = elsewhere
                .iter()
                .filter(|g| missing(std::slice::from_ref(g), event) != Missing::Unknown);
            let groups: Vec<Value> = here.iter().chain(told).cloned().collect();
            missing(&groups, event)
        }
        known => known,
    }
}

/// [`missing`] of SubagentStart and SubagentStop, whose matcher is matched
/// against the subagent's type: an open set (the user defines agents), so no
/// types tried show that a matcher covers it (#885). Under names alone
/// (`Explore`), the group added is for every type but those ([`all_but`]).
/// With such a group there, it is for the types that one leaves out and no
/// other runs for. Under any other regular expression, what is left out can
/// be neither told nor listed, and a group for the others would run nomd's
/// hook twice for some.
fn subagents_missing(groups: &[Value], event: Event) -> Missing {
    let nomds: Vec<Option<&str>> = groups
        .iter()
        .filter(|g| has_command(std::slice::from_ref(g), event, None))
        .map(|g| g["matcher"].as_str())
        .collect();
    // An agent's name has no line break: these take in every one.
    let every = |m: &Option<&str>| {
        matches!(
            m,
            None | Some("" | "*" | ".*" | "^.*" | ".*$" | "^.*$" | "^(.*)$")
        )
    };
    if nomds.iter().any(every) {
        return Missing::Groups(vec![]);
    }
    let nomds: Vec<&str> = nomds.into_iter().flatten().collect();
    let but: Vec<Vec<&str>> = nomds.iter().filter_map(|m| left_out(m)).collect();
    if let Some(first) = but.first() {
        let left: Vec<&str> = first
            .iter()
            .copied()
            .filter(|n| {
                !but.iter().any(|out| !out.contains(n)) && !nomds.iter().any(|m| covers(Some(m), n))
            })
            .collect();
        return Missing::Groups(if left.is_empty() {
            vec![]
        } else {
            vec![Some(format!("^(?:{})$", left.join("|")))]
        });
    }
    match nomds
        .iter()
        .map(|m| type_names(m))
        .collect::<Option<Vec<_>>>()
    {
        None => Missing::Unknown,
        Some(names) => {
            let names = names.concat();
            Missing::Groups(vec![(!names.is_empty()).then(|| all_but(&names))])
        }
    }
}

/// Whether `c` may be in a name that a matcher takes whole with no regular
/// expression ([`covers`]).
fn plain(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ' ')
}

/// The names in `list`, split by `|`, each of them [`plain`] or with a `:`
/// (a plugin's agent, `my-plugin:reviewer`): none of them needs an escape in
/// a regular expression.
fn typed(list: &str) -> Option<Vec<&str>> {
    let names: Vec<&str> = list.split('|').collect();
    names
        .iter()
        .all(|n| !n.is_empty() && n.chars().all(|c| plain(c) || c == ':'))
        .then_some(names)
}

/// The subagent types the matcher `m` names, when it only names them: a list
/// (`Explore|Plan`), or an expression that matches names whole, as Claude
/// Code's reference writes a plugin's agent (`^my-plugin:reviewer$`,
/// `^(?:a|b)$`). `None`: another regular expression.
fn type_names(m: &str) -> Option<Vec<&str>> {
    if m.chars().all(|c| plain(c) || matches!(c, ',' | '|')) {
        return Some(
            m.split(['|', ','])
                .map(str::trim)
                .filter(|n| !n.is_empty())
                .collect(),
        );
    }
    let whole = m.strip_prefix('^')?.strip_suffix('$')?;
    match whole.strip_prefix('(').and_then(|w| w.strip_suffix(')')) {
        Some(list) => typed(list.strip_prefix("?:").unwrap_or(list)),
        None => typed(whole).filter(|names| names.len() == 1),
    }
}

/// What [`all_but`] writes before and after the names.
const ALL_BUT: (&str, &str) = ("^(?!(?:", ")$)");

/// A matcher Claude Code reads as every subagent type but `names`: a
/// JavaScript regular expression, which has the lookahead the regex crate
/// lacks ([`left_out`] reads it back).
fn all_but(names: &[&str]) -> String {
    let mut names = names.to_vec();
    names.sort_unstable();
    names.dedup();
    format!("{}{}{}", ALL_BUT.0, names.join("|"), ALL_BUT.1)
}

/// The names the matcher `m` leaves out, when it is one of [`all_but`].
fn left_out(m: &str) -> Option<Vec<&str>> {
    typed(m.strip_prefix(ALL_BUT.0)?.strip_suffix(ALL_BUT.1)?)
}

/// Whether Claude Code runs nomd's SessionStart hook for the worktree at
/// `root`, for each of its sources, by its `.claude/settings.local.json`
/// (where `init --hooks` writes), its `.claude/settings.json` and the user's
/// `settings.json` ([`config_dir`]) together.
/// The MCP server then leaves the guide to the start context (#82).
pub fn start_hook_installed(root: &Path) -> bool {
    let event = Event::SessionStart;
    values_left(&installed_groups(root, event), event, &START_SOURCES).is_empty()
}

/// Whether nomd's PreToolUse hook on shell commands is installed for the
/// worktree at `root` (#202), where [`start_hook_installed`] looks: for
/// every tool of Claude Code's that runs one ([`Harness::shell_tools`]).
/// An install from before #264 has only `Bash`, and a command run with
/// PowerShell would pass without its rules.
pub fn shell_hook_installed(root: &Path) -> bool {
    Harness::ClaudeCode
        .shell_tools()
        .iter()
        .all(|&tool| hook_installed(root, Event::PreToolUse, Some(tool)))
}

/// Adds the hook on shell commands to the `.claude/settings.local.json` of the
/// worktree at `root`, for each tool no hook of nomd's runs for in any of
/// Claude Code's files ([`hook_installed`]), and nothing else: what `init
/// --hooks` writes besides may be in another of them. Gives the file back.
pub fn add_shell_hook(root: &Path) -> Result<PathBuf> {
    let mut settings = Settings::read(root)?;
    let event = Event::PreToolUse;
    let groups = event_groups(settings_hooks(&mut settings.value)?, event)?;
    for &tool in Harness::ClaudeCode.shell_tools() {
        if !hook_installed(root, event, Some(tool)) {
            groups.push(group(event, Some(tool)));
        }
    }
    settings.write()?;
    Ok(settings.path)
}

fn hook_installed(root: &Path, event: Event, matcher: Option<&str>) -> bool {
    has_command(&installed_groups(root, event), event, matcher)
}

/// The hook groups of `event` in every settings file Claude Code reads for
/// the worktree at `root`: it runs those of all of them. The user's is in
/// [`config_dir`], which `CLAUDE_CONFIG_DIR` moves (#834).
fn installed_groups(root: &Path, event: Event) -> Vec<Value> {
    let mut files: Vec<_> = read_settings(root.join(DIR).join(LOCAL_SETTINGS))
        .into_iter()
        .collect();
    files.extend(other_settings(root));
    groups_in(&files, event)
}

/// A settings file and what is in it.
type SettingsFile = (PathBuf, Value);

/// The settings file at `path`; `None` when it is missing or not JSON.
fn read_settings(path: PathBuf) -> Option<SettingsFile> {
    let raw = std::fs::read_to_string(&path).ok()?;
    let value = config_file::parse(&raw).ok()?;
    Some((path, value))
}

/// The settings files Claude Code reads for the worktree at `root` besides
/// the one nomd writes in ([`LOCAL_SETTINGS`]): the worktree's
/// `settings.json` and the user's.
fn other_settings(root: &Path) -> Vec<SettingsFile> {
    let mut paths = vec![root.join(DIR).join("settings.json")];
    paths.extend(config_dir().map(|d| d.join("settings.json")));
    // The same file, for a project in the user's folder.
    paths.dedup();
    paths.into_iter().filter_map(read_settings).collect()
}

/// The hook groups of `event` in `files`.
fn groups_in(files: &[SettingsFile], event: Event) -> Vec<Value> {
    files
        .iter()
        .filter_map(|(_, settings)| settings["hooks"][event.name()].as_array())
        .flatten()
        .cloned()
        .collect()
}

/// The entries of nomd's hook for `event` in shell form in `groups`.
fn shell_forms(groups: &[Value], event: Event) -> impl Iterator<Item = &Value> {
    groups
        .iter()
        .filter_map(|g| g["hooks"].as_array())
        .flatten()
        .filter(move |h| form(h, event) == Some(Form::Shell))
}

/// What to say of the hooks of nomd's in shell form in `file`, one of
/// [`other_settings`], which `init` does not write in (#886): `None` with
/// none there.
fn shell_form_note(file: &SettingsFile) -> Option<String> {
    let events: Vec<&str> = Harness::ClaudeCode
        .events()
        .into_iter()
        .filter(|&e| {
            shell_forms(&groups_in(std::slice::from_ref(file), e), e)
                .next()
                .is_some()
        })
        .map(Event::name)
        .collect();
    (!events.is_empty()).then(|| {
        format!(
            "note: {} has nomd's hooks in shell form (\"command\": \"nomd hook <event>\"), for {}: \
             they start through a shell, and run twice where another settings file has them in \
             exec form. init does not change that file: take them out of it and run `nomd init \
             --hooks` again, or write each there as \"command\": \"nomd\", \"args\": [\"hook\", \
             \"<event>\"]",
            file.0.display(),
            events.join(", ")
        )
    })
}

/// What [`install_hooks`] changed in the settings.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct Installed {
    /// Hook groups added: an event, a PreToolUse matcher or some of an
    /// event's values that had no nomd hook ([`missing`]).
    added: usize,
    /// nomd hooks moved from shell form to exec form (#519).
    converted: usize,
    /// The events whose nomd hook may leave some values out, left as they are
    /// ([`Missing::Unknown`]).
    partial: Vec<Event>,
}

/// The `hooks` object of the settings, made if missing.
fn settings_hooks(settings: &mut Value) -> Result<&mut Map<String, Value>> {
    settings
        .as_object_mut()
        .context("the settings file is not a JSON object")?
        .entry("hooks")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .context("\"hooks\" in the settings file is not a JSON object")
}

/// The groups of `event` in the `hooks` object, made if missing.
fn event_groups(hooks: &mut Map<String, Value>, event: Event) -> Result<&mut Vec<Value>> {
    hooks
        .entry(event.name())
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .with_context(|| format!("hooks.{} is not a JSON array", event.name()))
}

/// The hook group nomd writes for `event`, under `matcher`.
fn group(event: Event, matcher: Option<&str>) -> Value {
    let mut group = json!({ "hooks": [entry(event)] });
    if let Some(m) = matcher {
        group["matcher"] = json!(m);
    }
    group
}

/// Hook settings for Claude Code, merged into the JSON object `settings`,
/// in exec form ([`Form::Exec`], #519). Existing nomd hooks stay where they
/// are; those in shell form, from an earlier `init --hooks`, move to exec
/// form in place, not beside it: the two forms are two commands, and
/// Claude Code would run both. Other hooks are kept.
///
/// `others` are the other settings files Claude Code reads
/// ([`other_settings`]): a hook of nomd's that runs from one of them is not
/// added here (#886). The same hook in two files runs once: Claude Code
/// (2.1.337) compares `type`, `command`, `args`, `shell` and `if`. So one in
/// shell form here stays in it while another file has the event's in that
/// form too, with the same `if`: moved, it would be another command, and both
/// would run.
///
/// The PreToolUse hook on shell commands ([`Harness::shell_tools`]) is one
/// of them whether or not a rule has a command trigger (#202): it also says
/// which conversation runs each nomd (#525). The owner chose that over its
/// cost, about 21 ms per command (#688). The events are Claude Code's
/// ([`Harness::events`]): all of them.
fn install_hooks(settings: &mut Value, others: &[SettingsFile]) -> Result<Installed> {
    let hooks = settings_hooks(settings)?;
    let mut done = Installed::default();
    for event in Harness::ClaudeCode.events() {
        let elsewhere = groups_in(others, event);
        let new = !hooks.contains_key(event.name());
        let groups = event_groups(hooks, event)?;
        // Every group's, also of a matcher this install does not add.
        for hook in groups
            .iter_mut()
            .filter_map(|g| g.get_mut("hooks").and_then(|h| h.as_array_mut()))
            .flatten()
        {
            if form(hook, event) == Some(Form::Shell)
                && !shell_forms(&elsewhere, event).any(|h| condition(h) == condition(hook))
            {
                to_exec(hook, event);
                done.converted += 1;
            }
        }
        match missing_here(groups, &elsewhere, event) {
            Missing::Groups(matchers) => {
                for matcher in matchers {
                    groups.push(group(event, matcher.as_deref()));
                    done.added += 1;
                }
            }
            Missing::Unknown => done.partial.push(event),
        }
        if new && groups.is_empty() {
            hooks.remove(event.name());
        }
    }
    Ok(done)
}

/// The worktree's settings file nomd writes in ([`LOCAL_SETTINGS`]).
struct Settings {
    path: PathBuf,
    /// What is in it; an empty object when there is no file, or nothing in it
    /// ([`config_file::parse`]).
    value: Value,
    /// It began with a byte order mark: written back with it, as Claude Code
    /// writes it back (#576).
    bom: bool,
}

impl Settings {
    /// The one of the worktree at `root`.
    fn read(root: &Path) -> Result<Settings> {
        let path = root.join(DIR).join(LOCAL_SETTINGS);
        let raw = config_file::read_or_empty(&path)?;
        let value = config_file::parse(&raw)
            .with_context(|| format!("{} is not valid JSON", path.display()))?;
        Ok(Settings {
            path,
            value,
            bom: raw.starts_with('\u{feff}'),
        })
    }

    fn write(&self) -> Result<()> {
        let bom = if self.bom { "\u{feff}" } else { "" };
        let text = format!("{bom}{}\n", serde_json::to_string_pretty(&self.value)?);
        config_file::write_text(&self.path, &text)
    }
}

/// The worktree's settings file, read and tried before anything is made
/// (#375).
pub struct Setup {
    /// The worktree's root, where an earlier nomd wrote the handoff skill too.
    root: PathBuf,
    settings: Settings,
}

impl Setup {
    /// The file of the worktree `cwd` is in (or of `cwd`, outside git):
    /// refused, with nothing made or changed, when the hooks cannot go into
    /// it. It cannot be read, is not JSON, or is JSON of another shape (what
    /// [`install_hooks`] refuses, tried on a copy).
    pub fn read(cwd: &Path) -> Result<Setup> {
        let refused = "the hooks were not installed, and nothing was changed";
        let root = location::root(cwd, None);
        let settings = Settings::read(&root).context(refused)?;
        install_hooks(&mut settings.value.clone(), &other_settings(&root))
            .with_context(|| settings.path.display().to_string())
            .context(refused)?;
        Ok(Setup { root, settings })
    }

    /// Adds nomd's hooks, keeping whatever else is there, turns Claude Code's
    /// auto memory off unless `keep_auto_memory`, takes out the handoff
    /// skill's file of an earlier nomd, and says what it did. `db` is the
    /// project's database.
    pub fn install(self, keep_auto_memory: bool, db: &Path) -> Result<()> {
        // An explicit true in the file is respected: still loaded.
        let memory_off =
            !keep_auto_memory && self.settings.value.get("autoMemoryEnabled") != Some(&true.into());
        retire_handoff_skill(&self.root)?;
        update(
            self.settings,
            &other_settings(&self.root),
            !keep_auto_memory,
        )?;
        // A note only: the hooks are in, whatever it finds.
        if memory_off && let Ok(Some(note)) = memory_note(&Store::open_read_only(db)?, &self.root) {
            outln!("{note}");
        }
        Ok(())
    }
}

/// Writes the hooks neither `settings` nor `others` ([`other_settings`]) has
/// and, with `no_auto_memory`, turns the auto memory off in it; says what it
/// did.
fn update(mut settings: Settings, others: &[SettingsFile], no_auto_memory: bool) -> Result<()> {
    let Installed {
        added,
        converted,
        partial,
    } = install_hooks(&mut settings.value, others)
        .with_context(|| format!("updating {}", settings.path.display()))?;
    // Claude Code's auto memory would be a second memory beside the
    // database. An explicit value already in the file is respected.
    let memory_off = no_auto_memory
        && settings.value.get("autoMemoryEnabled").is_none()
        && settings
            .value
            .as_object_mut()
            .map(|o| o.insert("autoMemoryEnabled".into(), false.into()))
            .is_some();
    let path = settings.path.display();
    // The files with nomd's hooks, as this leaves them.
    let has_nomds = |file: &SettingsFile| {
        Harness::ClaudeCode
            .events()
            .into_iter()
            .any(|e| has_command(&groups_in(std::slice::from_ref(file), e), e, None))
    };
    let local = (settings.path.clone(), settings.value.clone());
    let files = std::iter::once(&local)
        .chain(others)
        .filter(|f| has_nomds(f))
        .map(|f| f.0.display().to_string())
        .collect::<Vec<_>>()
        .join(", ");
    for note in others.iter().filter_map(shell_form_note) {
        outln!("{note}");
    }
    for &event in &partial {
        outln!("{}", partial_note(event, &files));
    }
    // Not "installed" alone for a hook that may not run every time (#833).
    let uncertain = (!partial.is_empty()).then(|| {
        let events: Vec<&str> = partial.iter().map(|e| e.name()).collect();
        format!("{} may not run every time, see above", events.join(", "))
    });
    if added == 0 && converted == 0 {
        match &uncertain {
            Some(what) => outln!("no hooks added ({what}): {files}"),
            None => outln!("hooks already installed: {files}"),
        }
        if !memory_off {
            return Ok(());
        }
    }
    settings.write()?;
    if added > 0 {
        match &uncertain {
            Some(what) => outln!("hooks installed ({what}): {path}"),
            None => outln!("hooks installed: {path}"),
        }
    }
    if converted > 0 {
        outln!(
            "{converted} nomd hook(s) moved to exec form (\"command\": \"nomd\" with \"args\"), \
             which Claude Code starts without a shell: {path}"
        );
    }
    if memory_off {
        outln!("Claude Code auto memory turned off for this project (autoMemoryEnabled: false)");
    }
    outln!("MCP server, if not registered yet: claude mcp add --scope local nomd -- nomd mcp");
    outln!(
        "Claude Code reads MCP servers when a session starts: open a new session to get the \
         nomd tools (the hooks apply right away)"
    );
    Ok(())
}

/// What to say of nomd's hook of `event`, left as it is in `files` under a
/// regular expression that may leave some values out ([`Missing::Unknown`]).
fn partial_note(event: Event, files: &str) -> String {
    let (every, whole, names) = match event {
        Event::SubagentStart | Event::SubagentStop => {
            ("subagent type", "in every subagent", "Explore|Plan")
        }
        Event::PreCompact => ("trigger", "at every compaction", "manual|auto"),
        Event::SessionEnd => ("reason", "at the end of every session", "clear|logout"),
        _ => ("source", "at the start of every session", "startup|resume"),
    };
    format!(
        "note: nomd's {} hook in Claude Code's settings ({files}) runs under a regular expression \
         that nomd cannot tell matches every {every}, and it was left as it is: a group for the \
         others could run nomd's hook twice for some. For nomd {whole}, give that group no \
         matcher, or one of names ({names}), which init completes",
        event.name()
    )
}

/// Takes out the handoff skill's file an earlier `init --hooks` wrote: the
/// MCP server serves the skill now ([`skill`], #521). One that is not as
/// nomd wrote it stays, and is named.
fn retire_handoff_skill(root: &Path) -> Result<()> {
    match skill::retire_file(root)? {
        Some(skill::Retired::Removed(path)) => outln!(
            "skill file removed: {} (the MCP server serves it now, as /nomd:handoff: Claude Code \
             2.1.331 or newer)",
            path.display()
        ),
        Some(skill::Retired::Kept(path)) => outln!(
            "skill file kept, not as nomd wrote it: {} (the MCP server serves nomd's as \
             /nomd:handoff, Claude Code 2.1.331 or newer; delete the file if you do not want both)",
            path.display()
        ),
        None => {}
    }
    Ok(())
}

/// Claude Code's folder in the user's: `CLAUDE_CONFIG_DIR`, or `~/.claude`.
pub(crate) fn config_dir() -> Option<PathBuf> {
    let var = |name| std::env::var_os(name).filter(|v| !v.is_empty());
    var("CLAUDE_CONFIG_DIR").map(PathBuf::from).or_else(|| {
        var("USERPROFILE")
            .or_else(|| var("HOME"))
            .map(|h| PathBuf::from(h).join(".claude"))
    })
}

/// For the end of `nomd init --hooks`, which turns Claude Code's auto memory
/// off: what it already wrote for the project at `root` and is not in the
/// archive yet, and how to convert it (#702). `None` with nothing.
fn memory_note(store: &Store, root: &Path) -> Result<Option<String>> {
    let Some(config) = config_dir() else {
        return Ok(None);
    };
    let mut found = Vec::new();
    mdarchive::scan_memory(store, &config, root, &[], &mut found)?;
    let left: Vec<_> = found
        .iter()
        .filter(|f| !matches!(f.action, Action::Keep(_) | Action::Empty))
        .collect();
    let Some(dir) = left
        .first()
        .and_then(|f| f.path.rfind("/memory/").map(|at| &f.path[..at + 7]))
    else {
        return Ok(None);
    };
    Ok(Some(format!(
        "Claude Code's auto memory of this project has {} markdown file(s) that sessions no longer \
         load ({dir}): `nomd md scan` lists them with the project's own, and `nomd md scan \
         --apply` archives them all for the agent to convert (the memory is copied, its files \
         stay where they are)",
        left.len()
    )))
}

/// How the messages Claude Code writes into the conversation by itself
/// begin: a subagent's report, a background task's or another session's
/// notification, a monitored pull request's event. They reach the
/// UserPromptSubmit hook like a message from the user, but nobody wrote
/// them: their text picks no context (it brought 2,600 tokens of noise
/// with one subagent's report), and they are not the user's last request.
const AUTOMATIC: [&str; 5] = [
    "<agent-message",
    "<task-notification>",
    "[SYSTEM NOTIFICATION",
    "<side-sessions-event>",
    "<ci-monitor-event>",
];

/// Whether `prompt` is a message Claude Code wrote itself ([`AUTOMATIC`]).
pub(crate) fn automatic(prompt: &str) -> bool {
    let p = prompt.trim_start();
    AUTOMATIC.iter().any(|a| p.starts_with(a))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A group's matcher (`None`: it has none).
    type M<'a> = Option<&'a str>;

    fn start(matcher: Option<&str>) -> Value {
        group(Event::SessionStart, matcher)
    }

    /// #833: nomd's SessionStart under some sources alone is completed with
    /// the others, once; one that runs for all of them is left as it is.
    #[test]
    fn a_partial_session_start_is_completed() {
        let every = "startup|resume|clear|compact|fork";
        let other = json!({"hooks": [{"type": "command", "command": "echo hi"}]});
        // The groups there, and the matcher of the one added (none: none is).
        let cases: [(Vec<Value>, Option<Option<&str>>); 10] = [
            (vec![], Some(None)),
            (vec![other], Some(None)),
            (vec![start(None)], None),
            (vec![start(Some(""))], None),
            (vec![start(Some("*"))], None),
            (vec![start(Some(".*"))], None),
            (vec![start(Some(every))], None),
            (
                vec![start(Some("startup"))],
                Some(Some("resume|clear|compact|fork")),
            ),
            (
                vec![start(Some("startup, resume")), start(Some("^c"))],
                Some(Some("fork")),
            ),
            (
                vec![
                    start(Some("startup|resume")),
                    start(Some("clear|compact|fork")),
                ],
                None,
            ),
        ];
        for (before, added) in cases {
            let mut settings = json!({"hooks": {"SessionStart": before.clone()}});
            install_hooks(&mut settings, &[]).unwrap();
            let mut expected = before;
            expected.extend(added.map(start));
            assert_eq!(settings["hooks"]["SessionStart"], json!(expected));
            assert!(values_left(&expected, Event::SessionStart, &START_SOURCES).is_empty());
            assert_eq!(
                install_hooks(&mut settings, &[]).unwrap(),
                Installed::default()
            );
        }
    }

    /// #885: PreCompact and SessionEnd under some values alone are completed
    /// with the others.
    #[test]
    fn a_partial_compaction_or_end_is_completed() {
        for (event, there, added) in [
            (Event::PreCompact, "auto", Some("manual")),
            (Event::PreCompact, "manual|auto", None),
            (
                Event::SessionEnd,
                "clear, other",
                Some("resume|logout|prompt_input_exit"),
            ),
            (Event::SessionEnd, ".*", None),
        ] {
            let groups = [group(event, Some(there))];
            let added = added.map(|m| Some(m.to_owned())).into_iter().collect();
            assert_eq!(missing(&groups, event), Missing::Groups(added), "{there}");
        }
    }

    /// #885: nomd's hook under some subagent types alone is completed with
    /// one for every other type, once; a regular expression nomd cannot read
    /// as names is left as it is, and told.
    #[test]
    fn a_partial_subagent_hook_is_completed() {
        // The matchers there, and the one of the group added.
        let cases: [(&[M], Option<M>); 12] = [
            (&[], Some(None)),
            (&[None], None),
            (&[Some("Explore"), Some("*")], None),
            (&[Some(".*")], None),
            (&[Some("|")], Some(None)),
            (&[Some("Explore")], Some(Some("^(?!(?:Explore)$)"))),
            (
                &[Some("Plan, code-reviewer"), Some("Explore|Plan")],
                Some(Some("^(?!(?:Explore|Plan|code-reviewer)$)")),
            ),
            (
                &[Some("^my-plugin:reviewer$"), Some("^(a|b)$")],
                Some(Some("^(?!(?:a|b|my-plugin:reviewer)$)")),
            ),
            // The group nomd added, and the user's since taken out or changed.
            (&[Some("^(?!(?:Explore)$)")], Some(Some("^(?:Explore)$"))),
            (
                &[Some("Plan"), Some("^(?!(?:Explore|Plan)$)")],
                Some(Some("^(?:Explore)$")),
            ),
            (&[Some("^Exp"), Some("^(?!(?:Explore)$)")], None),
            (&[Some("^(?!(?:Plan)$)"), Some("^(?!(?:Explore)$)")], None),
        ];
        for event in [Event::SubagentStart, Event::SubagentStop] {
            for (there, added) in &cases {
                let mut expected: Vec<Value> = there.iter().map(|m| group(event, *m)).collect();
                let mut settings = json!({"hooks": {event.name(): expected.clone()}});
                install_hooks(&mut settings, &[]).unwrap();
                expected.extend(added.map(|m| group(event, m)));
                assert_eq!(settings["hooks"][event.name()], json!(expected));
                assert_eq!(
                    install_hooks(&mut settings, &[]).unwrap(),
                    Installed::default()
                );
            }
            for unknown in ["Exp.*", "^Explore|Plan$", "^a.b$", "^(?!Explore)", "(bad"] {
                let groups = [group(event, Some("Plan")), group(event, Some(unknown))];
                assert_eq!(missing(&groups, event), Missing::Unknown, "{unknown}");
            }
        }
        let mut settings = json!({"hooks": {
            "SubagentStop": [group(Event::SubagentStop, Some("Exp.*"))],
        }});
        assert_eq!(
            install_hooks(&mut settings, &[]).unwrap().partial,
            [Event::SubagentStop]
        );
    }

    /// #833: nomd's hook under a regular expression it cannot read (it may
    /// run for any value) gets no group beside it, which could run twice, and
    /// is told, unless the other groups cover every value.
    #[test]
    fn a_matcher_nomd_cannot_read_gets_no_group_beside_it() {
        for (event, unread, some, every) in [
            (
                Event::SessionStart,
                "^(?=startup$)startup$",
                "resume",
                "startup|resume|clear|compact|fork",
            ),
            (Event::PreCompact, "^(?!auto$)", "manual", "manual|auto"),
            // Only the regex crate reads these as `auto` and `clear` (#885).
            (
                Event::PreCompact,
                r"^\x{61}uto$",
                "manual",
                "^(?:manual|auto)$",
            ),
            (Event::SessionEnd, r"\Aclear\z", "resume", ".*"),
            (Event::SessionEnd, "^(?!clear$)", "clear", ".*"),
        ] {
            let there = group(event, Some(unread));
            for groups in [
                vec![there.clone()],
                vec![there.clone(), group(event, Some(some))],
            ] {
                let mut settings = json!({"hooks": {event.name(): groups.clone()}});
                let done = install_hooks(&mut settings, &[]).unwrap();
                assert_eq!(done.partial, [event], "{groups:?}");
                assert_eq!(settings["hooks"][event.name()], json!(groups));
            }
            for matcher in [None, Some("*"), Some(every)] {
                let groups = [there.clone(), group(event, matcher)];
                assert_eq!(missing(&groups, event), Missing::Groups(vec![]));
            }
            // Another's hook under such a matcher says nothing of nomd's.
            let other = json!({"matcher": unread, "hooks": [
                {"type": "command", "command": "echo hi"}
            ]});
            assert_eq!(missing(&[other], event), Missing::Groups(vec![None]));
        }
    }

    /// #886: nomd's hook under a regular expression it cannot read in another
    /// settings file alone does not keep it from being added here, once; one
    /// here still does (#833, #885).
    #[test]
    fn a_matcher_nomd_cannot_read_elsewhere_does_not_leave_the_hook_out() {
        let unread = "^(?=startup$)startup$";
        // The event, the matchers elsewhere and the one of the group added.
        let cases: [(Event, &[M], M); 7] = [
            (Event::SessionStart, &[Some(unread)], None),
            (
                Event::SessionStart,
                &[Some(unread), Some("startup|clear")],
                Some("resume|compact|fork"),
            ),
            (Event::PreCompact, &[Some("^(?!auto$)")], None),
            (Event::SessionEnd, &[Some(r"\Aclear\z")], None),
            (Event::SubagentStart, &[Some("Exp.*")], None),
            (
                Event::SubagentStart,
                &[Some("Exp.*"), Some("Plan")],
                Some("^(?!(?:Plan)$)"),
            ),
            (Event::SubagentStop, &[Some("^(?!Explore)")], None),
        ];
        for (event, there, added) in cases {
            let there: Vec<Value> = there.iter().map(|m| group(event, *m)).collect();
            let file = json!({"hooks": {event.name(): there.clone()}});
            let others = [(PathBuf::from("settings.json"), file)];
            let mut local = json!({});
            let done = install_hooks(&mut local, &others).unwrap();
            assert_eq!(done.partial, [], "{there:?}");
            assert_eq!(
                local["hooks"][event.name()],
                json!([group(event, added)]),
                "{there:?}"
            );
            assert_eq!(
                install_hooks(&mut local, &others).unwrap(),
                Installed::default(),
                "{there:?}"
            );

            let mut local = json!({"hooks": {event.name(): [there[0].clone()]}});
            let done = install_hooks(&mut local, &others).unwrap();
            assert_eq!(done.partial, [event], "{there:?}");
            assert_eq!(local["hooks"][event.name()], json!([there[0]]));
        }
    }

    /// #886: a hook of nomd's with an `if`, in another settings file or in
    /// this one, covers a tool only when the rule is the whole tool's; on an
    /// event with no tool it never runs, and covers nothing.
    #[test]
    fn a_hook_with_an_if_covers_only_a_whole_tool() {
        let with_if = |event, matcher, rule: &Value| {
            let mut group = group(event, matcher);
            group["hooks"][0]["if"] = rule.clone();
            group
        };
        let tool = Event::PreToolUse;
        // The matcher and the `if` there, and whether they cover the matcher
        // `name`.
        for (matcher, rule, name, covered) in [
            ("Bash", json!("Bash(git *)"), "Bash", false),
            ("Bash", json!("Bash"), "Bash", true),
            ("Bash", json!("Bash(*)"), "Bash", true),
            ("Bash", json!(null), "Bash", true),
            ("Bash", json!(1), "Bash", false),
            ("*", json!("Bash"), "Bash", true),
            ("*", json!("Bash"), "PowerShell", false),
            ("*", json!("Bash"), NOMD_TOOLS, false),
            (NOMD_TOOLS, json!("mcp__nomd__show"), NOMD_TOOLS, false),
            (NOMD_TOOLS, json!("mcp__nomd__*"), NOMD_TOOLS, true),
        ] {
            let there = with_if(tool, Some(matcher), &rule);
            let case = format!("{matcher} if {rule}, for {name}");
            let of_name = |groups: &Value| {
                let groups = groups.as_array().unwrap().iter();
                groups.filter(|g| g["matcher"] == name).count()
            };
            let file = json!({"hooks": {"PreToolUse": [there.clone()]}});
            let mut here = file.clone();
            let before = of_name(&here["hooks"]["PreToolUse"]);
            install_hooks(&mut here, &[]).unwrap();
            let after = of_name(&here["hooks"]["PreToolUse"]);
            assert_eq!(after - before, usize::from(!covered), "{case}");
            assert_eq!(here["hooks"]["PreToolUse"][0], there, "{case}");

            let others = [(PathBuf::from("settings.json"), file)];
            let mut local = json!({});
            install_hooks(&mut local, &others).unwrap();
            let added = of_name(&local["hooks"]["PreToolUse"]);
            assert_eq!(added, usize::from(!covered), "{case}");
            assert_eq!(
                install_hooks(&mut local, &others).unwrap(),
                Installed::default(),
                "{case}"
            );
        }

        for event in Harness::ClaudeCode.events() {
            if event != tool {
                let groups = [with_if(event, None, &json!("Bash"))];
                assert_eq!(missing(&groups, event), Missing::Groups(vec![None]));
            }
        }
    }

    /// #886: a hook in shell form here waits for the same one in another
    /// file, and one with another `if` is not the same.
    #[test]
    fn a_shell_form_hook_with_another_if_elsewhere_is_moved() {
        let shell = |rule: Option<&str>| {
            let words = Harness::ClaudeCode.hook_args(Event::PreToolUse).join(" ");
            let mut hook = json!({"type": "command", "command": format!("{PROGRAM} {words}")});
            if let Some(rule) = rule {
                hook["if"] = json!(rule);
            }
            json!({"hooks": {"PreToolUse": [{"matcher": "Bash", "hooks": [hook]}]}})
        };
        let git = Some("Bash(git *)");
        for (here, there, converted) in [
            (None, git, 1),
            (git, None, 1),
            (None, None, 0),
            (git, git, 0),
        ] {
            let others = [(PathBuf::from("settings.json"), shell(there))];
            let done = install_hooks(&mut shell(here), &others).unwrap();
            assert_eq!(done.converted, converted, "{here:?} {there:?}");
        }
    }
}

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
//! ([`start_hook_installed`]).

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use nomd_core::mdarchive::{self, Action};
use nomd_core::{Store, location};
use serde_json::{Map, Value, json};

use crate::config_file;
use crate::harness::Harness;
use crate::hook::{Event, NOMD_TOOLS, PROGRAM, TIMEOUT};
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
/// a regular expression otherwise. One the regex crate cannot read (JavaScript's
/// lookahead) takes in none (#796): the group nomd then adds beside it is
/// added once and runs the hook twice at worst, while taking it as covering
/// could leave a tool without its rules and say nothing.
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
        Some(m) => regex::Regex::new(m).is_ok_and(|r| r.is_match(name)),
    }
}

/// Whether a group of a hook group list (`hooks.<Event>`) runs nomd's hook
/// for `event`, in either form; with `matcher`, a group of that matcher
/// (the PreToolUse hook has several, #202) or of one that takes in what it
/// names ([`covers`]). SessionStart is asked about one source at a time
/// ([`starts_left`]).
fn has_command(groups: &[Value], event: Event, matcher: Option<&str>) -> bool {
    groups.iter().any(|g| {
        matcher.is_none_or(|m| covers(g["matcher"].as_str(), m))
            && g["hooks"]
                .as_array()
                .is_some_and(|hs| hs.iter().any(|h| form(h, event).is_some()))
    })
}

/// The tools Claude Code runs nomd's hook of `event` for, one settings group
/// each (the `matcher`); `[None]`: the event has no matcher. PreToolUse also
/// runs before every shell command, whatever the rules (#688: the nomd a
/// subagent runs there is told apart only by it, #525), one group per tool
/// that runs one ([`Harness::shell_tools`]): an install from before #264, with
/// only `Bash`, gets the others.
fn matchers(event: Event) -> Vec<Option<&'static str>> {
    match event {
        Event::PreToolUse => std::iter::once(NOMD_TOOLS)
            .chain(Harness::ClaudeCode.shell_tools().iter().copied())
            .map(Some)
            .collect(),
        _ => vec![None],
    }
}

/// The sources of SessionStart ([`START_SOURCES`]) no group of `groups` runs
/// nomd's hook for, the groups taken together: two, each for some sources,
/// may cover them all.
fn starts_left(groups: &[Value]) -> Vec<&'static str> {
    START_SOURCES
        .into_iter()
        .filter(|s| !has_command(groups, Event::SessionStart, Some(s)))
        .collect()
}

/// The matcher of each group `groups` lacks for nomd's hook of `event`
/// (`None`: a group with no matcher). A SessionStart that runs for some
/// sources gets one for the others alone (#833): with no matcher, it would
/// run twice for those.
fn missing(groups: &[Value], event: Event) -> Vec<Option<String>> {
    if event == Event::SessionStart {
        let left = starts_left(groups);
        return match left.len() {
            0 => vec![],
            n if n == START_SOURCES.len() => vec![None],
            _ => vec![Some(left.join("|"))],
        };
    }
    matchers(event)
        .into_iter()
        .filter(|&m| !has_command(groups, event, m))
        .map(|m| m.map(str::to_owned))
        .collect()
}

/// Whether Claude Code runs nomd's SessionStart hook for the worktree at
/// `root`, for each of its sources, by its `.claude/settings.local.json`
/// (where `init --hooks` writes), its `.claude/settings.json` and the user's
/// `settings.json` ([`config_dir`]) together.
/// The MCP server then leaves the guide to the start context (#82).
pub fn start_hook_installed(root: &Path) -> bool {
    starts_left(&installed_groups(root, Event::SessionStart)).is_empty()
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
    let files = [
        Some(root.join(DIR).join(LOCAL_SETTINGS)),
        Some(root.join(DIR).join("settings.json")),
        config_dir().map(|d| d.join("settings.json")),
    ];
    files
        .into_iter()
        .flatten()
        .filter_map(|f| {
            let raw = std::fs::read_to_string(&f).ok()?;
            let settings = config_file::parse(&raw).ok()?;
            settings["hooks"][event.name()].as_array().cloned()
        })
        .flatten()
        .collect()
}

/// What [`install_hooks`] changed in the settings.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Installed {
    /// Hook groups added: an event, a PreToolUse matcher or sources of
    /// SessionStart that had no nomd hook ([`missing`]).
    added: usize,
    /// nomd hooks moved from shell form to exec form (#519).
    converted: usize,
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
/// The PreToolUse hook on shell commands ([`Harness::shell_tools`]) is one
/// of them whether or not a rule has a command trigger (#202): it also says
/// which conversation runs each nomd (#525). The owner chose that over its
/// cost, about 21 ms per command (#688). The events are Claude Code's
/// ([`Harness::events`]): all of them.
fn install_hooks(settings: &mut Value) -> Result<Installed> {
    let hooks = settings_hooks(settings)?;
    let mut done = Installed::default();
    for event in Harness::ClaudeCode.events() {
        let groups = event_groups(hooks, event)?;
        // Every group's, also of a matcher this install does not add.
        for hook in groups
            .iter_mut()
            .filter_map(|g| g.get_mut("hooks").and_then(|h| h.as_array_mut()))
            .flatten()
        {
            if form(hook, event) == Some(Form::Shell) {
                to_exec(hook, event);
                done.converted += 1;
            }
        }
        for matcher in missing(groups, event) {
            groups.push(group(event, matcher.as_deref()));
            done.added += 1;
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
        install_hooks(&mut settings.value.clone())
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
        update(self.settings, !keep_auto_memory)?;
        // A note only: the hooks are in, whatever it finds.
        if memory_off && let Ok(Some(note)) = memory_note(&Store::open_read_only(db)?, &self.root) {
            outln!("{note}");
        }
        Ok(())
    }
}

/// Writes the hooks `settings` lacks and, with `no_auto_memory`, turns the
/// auto memory off in it; says what it did.
fn update(mut settings: Settings, no_auto_memory: bool) -> Result<()> {
    let Installed { added, converted } = install_hooks(&mut settings.value)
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
    if added == 0 && converted == 0 && !memory_off {
        outln!("hooks already installed: {path}");
        return Ok(());
    }
    settings.write()?;
    if added > 0 {
        outln!("hooks installed: {path}");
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
            install_hooks(&mut settings).unwrap();
            let mut expected = before;
            expected.extend(added.map(start));
            assert_eq!(settings["hooks"]["SessionStart"], json!(expected));
            assert!(starts_left(&expected).is_empty());
            assert_eq!(install_hooks(&mut settings).unwrap(), Installed::default());
        }
    }
}

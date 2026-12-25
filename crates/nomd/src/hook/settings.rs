//! Claude Code's settings that run the hooks: whether they are installed, and
//! installing them.
//!
//! `init --hooks` writes each hook in exec form ([`install`], #519):
//! `"command": "nomd"` with `"args": ["hook", "<event>"]`, which Claude
//! Code starts directly. In shell form (`"command": "nomd hook <event>"`,
//! what it wrote before) the command goes through a shell first: Git Bash
//! on Windows, about 50 ms more per hook, and the PreToolUse hook runs
//! before every shell command. A Claude Code older than 2.1.139, which
//! does not know `args`, would run `nomd` alone through the shell: that
//! is the hook its input names ([`bare`](super::command_line::bare)), not clap's 2.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context as _, Result};
use nomd_core::location;
use serde_json::json;

use super::Event;
use super::place::same_file;
use crate::harness::Harness;

/// The PreToolUse matcher: the tools of the MCP server registered as
/// `nomd` (what `init` registers), for Claude Code and Codex.
pub(crate) const NOMD_TOOLS: &str = "mcp__nomd__.*";

/// The time limit `init --hooks` gives each hook. Claude Code kills a hook
/// that passes it and takes nothing from it: what a hook waits for (the
/// relevance judge, `relevance.rs`) stays well under it (#265).
pub const TIMEOUT: Duration = Duration::from_secs(30);

/// The program a nomd hook runs.
pub(crate) const PROGRAM: &str = "nomd";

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
fn form(hook: &serde_json::Value, event: Event) -> Option<Form> {
    let command = hook["command"].as_str()?.trim();
    let words = Harness::ClaudeCode.hook_args(event);
    match hook.get("args") {
        Some(args) => (command == PROGRAM && *args == json!(words)).then_some(Form::Exec),
        None => (command == format!("{PROGRAM} {}", words.join(" "))).then_some(Form::Shell),
    }
}

/// The hook entry `init --hooks` writes for `event`: exec form.
pub(super) fn entry(event: Event) -> serde_json::Value {
    json!({
        "type": "command",
        "command": PROGRAM,
        "args": Harness::ClaudeCode.hook_args(event),
        "timeout": TIMEOUT.as_secs(),
    })
}

/// A nomd hook entry in shell form moved to exec form, in place: its other
/// fields (the timeout) kept, `args` right after `command`.
fn to_exec(hook: &mut serde_json::Value, event: Event) {
    let Some(fields) = hook.as_object() else {
        return;
    };
    let mut exec = serde_json::Map::new();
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
    *hook = serde_json::Value::Object(exec);
}

/// Whether Claude Code runs a group of `matcher` for the tool `name`, or
/// it is `name` itself (nomd's own `mcp__nomd__.*`): every tool with none,
/// blank or `*`; the names of a list split by `|` or `,` (`Bash|Monitor`);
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
/// names ([`covers`]).
fn has_command(groups: &[serde_json::Value], event: Event, matcher: Option<&str>) -> bool {
    groups.iter().any(|g| {
        matcher.is_none_or(|m| covers(g["matcher"].as_str(), m))
            && g["hooks"]
                .as_array()
                .is_some_and(|hs| hs.iter().any(|h| form(h, event).is_some()))
    })
}

/// Whether Claude Code runs nomd's SessionStart hook for the worktree at
/// `root`: in its `.claude/settings.local.json` or `.claude/settings.json`
/// (where `init --hooks` writes), or in the user's `~/.claude/settings.json`.
/// The MCP server then leaves the guide to the start context (#82). Claude
/// Code's: [`Harness::start_hook_installed`] asks it for that harness.
pub fn start_hook_installed(root: &Path) -> bool {
    hook_installed(root, Event::SessionStart, None)
}

/// Whether nomd's PreToolUse hook on shell commands is installed for the
/// worktree at `root` (#202), where [`start_hook_installed`] looks: for
/// every tool of Claude Code's that runs one ([`Harness::shell_tools`]).
/// An install from before #264 has only `Bash`, and a command run with
/// PowerShell would pass without its rules.
pub(super) fn shell_hook_installed(root: &Path) -> bool {
    Harness::ClaudeCode
        .shell_tools()
        .iter()
        .all(|&tool| hook_installed(root, Event::PreToolUse, Some(tool)))
}

/// What a rule's new triggers need when one of them is a shell command: the
/// hook on shell commands, which `init` installs only once a rule has a
/// command trigger (#202), but for Claude Code, where an install from
/// before #688 may lack it. In the usual order (hooks first, rule later) the
/// trigger would never fire, so where a harness's nomd hooks run for the
/// worktree at `root` without that one, it is added here (#708), alone.
/// The answer is the note that says so, or, where it was not added (no
/// nomd hooks there, a file nomd cannot merge into), what is missing and
/// the `init` that adds it. The CLI prints it and the MCP tools add it to
/// their answer, in the same words (#256, #62). Each harness is looked for
/// by its own hooks: Codex (#649), ZCode (#652), OpenCode's plugin (#651),
/// and Claude Code, also named when no harness's hooks are there. In a
/// project set up for Kimi Code, whose hooks cannot bring a rule before a
/// command (`kimi.rs`), the note says so; and in ZCode, where the user
/// turned that hook off, that it was left so. `db` is the rule's database:
/// where it is not the one the hooks at `root` open (another, given with
/// `--db`, which no hook carries), nothing is added, and the note says why.
/// Where only `NOMD_DB` names it and `root` has a database of its own, the
/// hooks open the rule's only if the harness has the variable too, which is
/// not known here: the hook is added, and a note says so (#796).
pub fn ensure_shell_hook(
    root: &Path,
    db: &Path,
    triggers: &[nomd_core::RuleTrigger],
) -> Option<String> {
    let command = triggers
        .iter()
        .any(|t| matches!(t, nomd_core::RuleTrigger::Command(_)));
    if !command {
        return None;
    }
    let own = location::find(root).ok().flatten();
    let set = std::env::var_os(crate::DB_ENV)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let by_env = set.is_some();
    let theirs = set.or_else(|| own.clone());
    if !theirs.as_deref().is_some_and(|t| same_file(t, db)) {
        let theirs = theirs.map_or_else(|| "none".to_owned(), |t| t.display().to_string());
        return Some(format!(
            "note: this command trigger will not fire in {}: the rule is in {}, and nomd's hooks \
             there open their own database ({theirs}); no hook was added",
            root.display(),
            db.display()
        ));
    }
    let claude = start_hook_installed(root);
    let codex = crate::codex::start_hook_installed(root);
    let opencode = crate::opencode::start_hook_installed(root);
    let zcode = crate::zcode::start_hook_installed(root);
    let kimi = crate::kimi::set_up(root);
    let mut added = Vec::new();
    let mut missing = Vec::new();
    // `then`: what the harness still asks for before it runs a new hook.
    let mut ensure = |harness: Harness,
                      hooks: bool,
                      add: fn(&Path) -> Result<PathBuf>,
                      run: &str,
                      then: &str| {
        // Named by its tools: the PreToolUse on nomd's own MCP tools was
        // taken for this one (#708).
        let hook = format!("PreToolUse on {}", harness.shell_tools().join(", "));
        let failed = match hooks.then(|| add(root)) {
            Some(Ok(path)) => {
                added.push(format!(
                    "{} ({hook}) in {}{then}",
                    harness.label(),
                    path.display()
                ));
                return;
            }
            Some(Err(e)) => format!(" (nomd could not add it now: {e:#})"),
            None => String::new(),
        };
        missing.push(format!("{hook}: run `{run}` to add it{failed}"));
    };
    if (claude || !(codex || opencode || zcode || kimi)) && !shell_hook_installed(root) {
        ensure(
            Harness::ClaudeCode,
            claude,
            add_shell_hook,
            "nomd init --hooks",
            "",
        );
    }
    if codex && !crate::codex::shell_hook_installed(root) {
        ensure(
            Harness::Codex,
            true,
            crate::codex::add_shell_hook,
            "nomd init --harness codex",
            ", which Codex runs once the user reviews it there (/hooks), in a new session",
        );
    }
    if opencode && !crate::opencode::shell_hook_installed(root) {
        ensure(
            Harness::OpenCode,
            true,
            crate::opencode::add_shell_hook,
            "nomd init --harness opencode",
            ", from a new session on",
        );
    }
    let zcode_missing = zcode && !crate::zcode::shell_hook_installed(root);
    let zcode_off = zcode_missing
        .then(|| crate::zcode::shell_hook_off(root))
        .flatten();
    if zcode_missing && zcode_off.is_none() {
        ensure(
            Harness::ZCode,
            true,
            crate::zcode::add_shell_hook,
            "nomd init --harness zcode",
            ", which ZCode runs once the user trusts it there (zcode hooks trust), in a new session",
        );
    }
    let mut notes = Vec::new();
    if by_env && let Some(own) = own.filter(|own| !same_file(own, db)) {
        notes.push(format!(
            "note: the rule is in {}, which {} names: this command trigger fires in {} only where \
             the harness has that variable too; without it, nomd's hooks there open {}",
            db.display(),
            crate::DB_ENV,
            root.display(),
            own.display()
        ));
    }
    if !added.is_empty() {
        notes.push(format!(
            "note: this command trigger needs the hook that runs before shell commands, which \
             was not installed here; nomd added it: {}",
            added.join("; ")
        ));
    }
    if !missing.is_empty() {
        notes.push(format!(
            "note: this command trigger will not fire: the hook that runs before shell commands \
             is not installed here (a PreToolUse on mcp__nomd__ tools is another hook). Missing: {}",
            missing.join("; ")
        ));
    }
    if let Some(path) = zcode_off {
        notes.push(format!(
            "note: in ZCode this command trigger will not fire: the hook that runs before shell \
             commands is turned off in {} (enabled: false), and nomd left it so; it is the \
             user's to turn on",
            path.display()
        ));
    }
    if kimi {
        notes.push(
            "note: in Kimi Code this command trigger never brings the rule: its hooks pass no \
             context on before a command. Give the rule words too, or make it an always rule, if \
             it matters there"
                .to_owned(),
        );
    }
    (!notes.is_empty()).then(|| notes.join("\n"))
}

/// Adds the hook on shell commands to the `.claude/settings.local.json` of
/// the worktree at `root`, for each tool no hook of nomd's runs for in any
/// of Claude Code's files ([`hook_installed`]), and nothing else: what
/// `init --hooks` writes besides may be in another of them. The file, which
/// it returns, keeps its byte order mark (#576).
fn add_shell_hook(root: &Path) -> Result<PathBuf> {
    let path = root.join(".claude").join("settings.local.json");
    let raw = crate::codex::read_or_empty(&path)?;
    let mut settings =
        parse_settings(&raw).with_context(|| format!("{} is not valid JSON", path.display()))?;
    let event = Event::PreToolUse;
    let groups = event_groups(settings_hooks(&mut settings)?, event)?;
    for &tool in Harness::ClaudeCode.shell_tools() {
        if !hook_installed(root, event, Some(tool)) {
            groups.push(group(event, Some(tool)));
        }
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    let bom = if raw.starts_with('\u{feff}') {
        "\u{feff}"
    } else {
        ""
    };
    let text = format!("{bom}{}\n", serde_json::to_string_pretty(&settings)?);
    std::fs::write(&path, text).with_context(|| format!("writing {}", path.display()))?;
    Ok(path)
}

fn hook_installed(root: &Path, event: Event, matcher: Option<&str>) -> bool {
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from);
    let files = [
        Some(root.join(".claude").join("settings.local.json")),
        Some(root.join(".claude").join("settings.json")),
        home.map(|h| h.join(".claude").join("settings.json")),
    ];
    files.into_iter().flatten().any(|f| {
        std::fs::read_to_string(&f)
            .ok()
            .and_then(|raw| parse_settings(&raw).ok())
            .and_then(|v| v["hooks"][event.name()].as_array().cloned())
            .is_some_and(|groups| has_command(&groups, event, matcher))
    })
}

/// A Claude Code settings file's text as JSON, read as Claude Code reads
/// it (#375, #576): without the byte order mark an editor may put at its
/// start (U+FEFF: `Set-Content -Encoding UTF8` in PowerShell 5.1), which
/// is not whitespace to the parser; and empty, or only whitespace (a file
/// made by `touch` or `New-Item`), as a file with no settings, an empty
/// object.
pub fn parse_settings(raw: &str) -> serde_json::Result<serde_json::Value> {
    let text = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    if text.trim().is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_str(text)
}

/// What [`install`] changed in the settings.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Installed {
    /// Hook groups added: an event, or a PreToolUse matcher, that had no
    /// nomd hook.
    pub added: usize,
    /// nomd hooks moved from shell form to exec form (#519).
    pub converted: usize,
}

/// The `hooks` object of the settings, made if missing.
fn settings_hooks(
    settings: &mut serde_json::Value,
) -> Result<&mut serde_json::Map<String, serde_json::Value>> {
    settings
        .as_object_mut()
        .context("the settings file is not a JSON object")?
        .entry("hooks")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .context("\"hooks\" in the settings file is not a JSON object")
}

/// The groups of `event` in the `hooks` object, made if missing.
fn event_groups(
    hooks: &mut serde_json::Map<String, serde_json::Value>,
    event: Event,
) -> Result<&mut Vec<serde_json::Value>> {
    hooks
        .entry(event.name())
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .with_context(|| format!("hooks.{} is not a JSON array", event.name()))
}

/// The hook group nomd writes for `event`, under `matcher`.
fn group(event: Event, matcher: Option<&str>) -> serde_json::Value {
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
pub fn install(settings: &mut serde_json::Value) -> Result<Installed> {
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
        for matcher in event.matchers() {
            if has_command(groups, event, matcher) {
                continue;
            }
            groups.push(group(event, matcher));
            done.added += 1;
        }
    }
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #375: a settings file with a byte order mark, empty or only
    /// whitespace is read as Claude Code reads it; anything else that is
    /// not JSON is still refused.
    #[test]
    fn a_settings_file_is_read_with_its_bom_and_empty() {
        let hooks = json!({"hooks": {"Stop": []}});
        for raw in [
            "{\"hooks\":{\"Stop\":[]}}",
            "\u{feff}{\"hooks\":{\"Stop\":[]}}",
            "\u{feff}\r\n  {\"hooks\":{\"Stop\":[]}}\r\n",
        ] {
            assert_eq!(parse_settings(raw).unwrap(), hooks, "{raw:?}");
        }
        for raw in ["", "\u{feff}", " \r\n\t", "\u{feff}\n"] {
            assert_eq!(parse_settings(raw).unwrap(), json!({}), "{raw:?}");
        }
        for raw in ["{", "\u{feff}{\"hooks\":", "\u{feff}\u{feff}{}", "x"] {
            assert!(parse_settings(raw).is_err(), "{raw:?}");
        }
    }
}

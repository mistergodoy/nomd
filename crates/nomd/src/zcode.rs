//! ZCode's setup (#652): what `nomd init --harness zcode` writes, in the
//! project's `.zcode/config.json`, which ZCode's desktop app and its CLI
//! read. Read in ZCode's documentation (`docs/hooks`, `docs/mcp-services`)
//! and source (zai-org/ZCode, zcode-cli 0.18.4); not run in a real ZCode.
//!
//! - `hooks.events`: nomd's hooks, each `type: process` (ZCode starts nomd
//!   itself, with no shell) as `nomd hook --harness zcode <event>`, for the
//!   events of [`Harness::events`]: SessionStart, with no matcher, for
//!   every source, `compact` after each compaction included, as in Claude
//!   Code; UserPromptSubmit; Stop; and PreToolUse on `Bash` once a rule has
//!   a command trigger (#202). None on nomd's own tools: ZCode names the
//!   call's session in `_meta` (`harness::session_from_meta`), and no call
//!   id to find a hook's record by. ZCode has no SessionEnd: a session
//!   stays open until a start's `verify` ends it, a day later.
//! - `hooks.enabled`: ZCode runs no hook of the file without it. Missing,
//!   it is set; a `false` of the user's is theirs, and `init` says so.
//! - `mcp.servers.nomd`: `nomd mcp --harness zcode`. ZCode starts one per
//!   session, in the project's folder.
//! - Not the memory of ZCode's own: its schema of a project's file drops
//!   `features` and `memory` (`projectConfigFileSchema`), so only the user
//!   turns it off, and `init` says where (#788).
//! - `.zcode/config.json` in the repository's `info/exclude`
//!   (`codex::exclude`): only the file, since a project may version its
//!   own `.zcode/` commands and skills.
//!
//! The file is merged as Codex's are: what is there is kept, a hook of
//! nomd's that already runs where it is needed is not added again, and a
//! file nomd cannot merge into stops `init` with nothing changed. ZCode's
//! schema refuses unknown keys in `hooks`, `events` and a group: only its
//! own are written.
//!
//! A subagent in ZCode is a session of its own, whose hooks run with its
//! own id ([`child_session`]) and no word of the parent's: its start gives
//! the subagent's guide, its shell commands the rules they trigger, before
//! each one, as no session records them given (#795), and its other hooks
//! nothing (`hook::handle`). Its tool calls name the parent's session too, and work in it, as its agent.
//!
//! ZCode shows the user nothing of a Stop hook's `systemMessage` (#554): it
//! drops it, or, beside a `decision: block`, gives it to the agent
//! (`processHookOutput`, #788).

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use serde_json::{Value, json};

use crate::harness::Harness;
use crate::hook::{Event, PROGRAM, TIMEOUT};
use crate::json_file::{self, JsonFile, Server};
use crate::output::outln;

/// The project's file, relative to the worktree's root.
pub const CONFIG: &str = ".zcode/config.json";

/// Every source ZCode runs SessionStart for (`SessionStartSource`).
const SOURCES: [&str; 5] = ["startup", "resume", "fork", "clear", "compact"];

/// What `init` says last: ZCode runs a project's hooks and MCP servers only
/// once the user trusts them.
const TRUST: &str = "ZCode runs a project's hooks and MCP servers only once you trust them: in \
                     ZCode, Settings > Hooks and Settings > MCP Servers, trust nomd's (one that \
                     changes asks again); in the CLI, zcode hooks trust review, then grant. It reads them when a session starts: open a new one. \
                     ZCode's own memory is yours to turn off, not a project's: in the app it is off unless \
                     you turned it on (Settings > Memory); in the CLI it is on, until \
                     ~/.zcode/cli/config.json has \"features\": {\"memory\": false}.";

/// Whether `session` is a ZCode subagent's or workflow actor's
/// (`createSessionId` of `subagent/runner.ts` and `workflow-facade.ts`).
pub fn child_session(session: &str) -> bool {
    let id = session.trim();
    id.starts_with("sess_subagent_") || id.starts_with("sess_workflow_")
}

fn handler(event: Event) -> Value {
    json!({
        "type": "process",
        "command": PROGRAM,
        "args": Harness::ZCode.hook_args(event),
        "timeoutMs": u64::try_from(TIMEOUT.as_millis()).unwrap_or(u64::MAX),
    })
}

/// Whether the hook entry `hook` runs nomd's hook for `event`: as argv, or
/// as a shell command (`type: command`); not one turned off.
fn runs(hook: &Value, event: Event) -> bool {
    hook["enabled"] != json!(false) && is_nomds(hook, event)
}

/// Whether the hook entry `hook` is nomd's for `event`, on or off.
fn is_nomds(hook: &Value, event: Event) -> bool {
    let words = Harness::ZCode.hook_args(event);
    let command = hook["command"].as_str().unwrap_or_default().trim();
    match hook.get("args") {
        Some(args) => command == PROGRAM && *args == json!(words),
        None => command == format!("{PROGRAM} {}", words.join(" ")),
    }
}

/// Whether ZCode runs a group of `matcher` for `name`: all with none, blank
/// or `*`; exact names split by `|`; a regular expression otherwise.
fn covers(matcher: Option<&str>, name: &str) -> bool {
    match matcher {
        None | Some("" | "*") => true,
        Some(m)
            if m.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '|')) =>
        {
            m.split('|').any(|n| n == name)
        }
        Some(m) => regex::Regex::new(m).is_ok_and(|r| r.is_match(name)),
    }
}

/// What nomd's hook of `event` must run for: the sources of SessionStart,
/// the tools of PreToolUse; nothing for an event with no matcher.
fn names(event: Event) -> &'static [&'static str] {
    match event {
        Event::SessionStart => &SOURCES,
        Event::PreToolUse => Harness::ZCode.shell_tools(),
        _ => &[],
    }
}

/// The names of [`names`] no group of `groups` runs nomd's hook of `event`
/// for; `None` when nothing is missing.
fn missing(groups: &[Value], event: Event) -> Option<Vec<&'static str>> {
    let nomds: Vec<&Value> = groups
        .iter()
        .filter(|g| {
            g["hooks"]
                .as_array()
                .is_some_and(|hs| hs.iter().any(|h| runs(h, event)))
        })
        .collect();
    let left: Vec<&str> = names(event)
        .iter()
        .copied()
        .filter(|n| !nomds.iter().any(|g| covers(g["matcher"].as_str(), n)))
        .collect();
    (nomds.is_empty() || !left.is_empty()).then_some(left)
}

/// Whether the user turned nomd's hook of `event` off in `groups`: it is
/// there with `enabled: false`, for something it must run for and no other
/// group runs it for. Theirs to turn on again, not a hook that is missing.
fn turned_off(groups: &[Value], event: Event) -> bool {
    let Some(left) = missing(groups, event) else {
        return false;
    };
    groups.iter().any(|g| {
        g["hooks"].as_array().is_some_and(|hs| {
            hs.iter()
                .any(|h| h["enabled"] == json!(false) && is_nomds(h, event))
        }) && (left.is_empty() || left.iter().any(|n| covers(g["matcher"].as_str(), n)))
    })
}

/// What [`merge`] did.
#[derive(Debug, PartialEq, Eq)]
struct Merged {
    hooks: usize,
    /// `hooks.enabled` was missing beside hooks of the user's, and is now
    /// true: theirs run too.
    woke: bool,
    /// The user's `hooks.enabled: false`.
    off: bool,
    /// The events whose hook of nomd's the user turned off, left so.
    left_off: Vec<&'static str>,
    server: Server,
    changed: bool,
}

/// nomd's hooks and MCP server merged into the file's `value`. `shell`:
/// also the hook before every shell command.
fn merge(value: &mut Value, shell: bool) -> Result<Merged> {
    let root = value.as_object_mut().context("it is not an object")?;
    let hooks = json_file::object(root, "hooks")?;
    let enabled = hooks.get("enabled").cloned();
    if enabled.is_none() {
        hooks.insert("enabled".to_owned(), json!(true));
    }
    let events = json_file::object(hooks, "events")?;
    let others = events
        .values()
        .any(|g| g.as_array().is_some_and(|g| !g.is_empty()));
    let mut added = 0;
    let mut left_off = Vec::new();
    for event in Harness::ZCode.events() {
        if event == Event::PreToolUse && !shell {
            continue;
        }
        let groups = events
            .entry(event.name())
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .with_context(|| format!("its hooks.events.{} is not an array", event.name()))?;
        if turned_off(groups, event) {
            left_off.push(event.name());
            continue;
        }
        let Some(left) = missing(groups, event) else {
            continue;
        };
        let mut group = serde_json::Map::new();
        // Every source of SessionStart: no matcher, which takes one ZCode
        // adds later too.
        if !left.is_empty() && !(event == Event::SessionStart && left.len() == SOURCES.len()) {
            group.insert("matcher".to_owned(), json!(left.join("|")));
        }
        group.insert("hooks".to_owned(), json!([handler(event)]));
        groups.push(Value::Object(group));
        added += 1;
    }
    let servers = json_file::object(json_file::object(root, "mcp")?, "servers")?;
    let server = json_file::add_server(
        servers,
        json!({"type": "stdio", "command": PROGRAM, "args": ["mcp", "--harness", "zcode"]}),
    );
    Ok(Merged {
        hooks: added,
        woke: enabled.is_none() && others,
        off: enabled == Some(json!(false)),
        left_off,
        server,
        changed: added > 0 || enabled.is_none() || server == Server::Added,
    })
}

/// The project's ZCode file, read and tried before anything is made.
pub struct Setup {
    root: PathBuf,
    config: JsonFile,
}

impl Setup {
    /// The file of the worktree `cwd` is in (or of `cwd`, outside git),
    /// tried with what `init` merges into it: refused, with nothing made,
    /// when nomd cannot.
    pub fn read(cwd: &Path) -> Result<Setup> {
        let refused = "ZCode was not set up, and nothing was changed";
        let root = nomd_core::git::info(cwd).map_or_else(|| cwd.to_path_buf(), |g| g.toplevel);
        let config = JsonFile::read(root.join(CONFIG)).context(refused)?;
        merge(&mut config.value.clone(), true)
            .with_context(|| config.path.display().to_string())
            .context(refused)?;
        Ok(Setup { root, config })
    }

    /// Writes what is missing and says what it did. `shell`: also the hook
    /// before every shell command.
    pub fn install(self, shell: bool) -> Result<()> {
        let Setup { root, mut config } = self;
        let no_server = config.value["mcp"]["servers"]
            .as_object()
            .is_none_or(serde_json::Map::is_empty);
        let done = merge(&mut config.value, shell)
            .with_context(|| format!("updating {}", config.path.display()))?;
        config.write(done.changed)?;
        let path = config.path.display();
        if done.hooks > 0 {
            outln!("ZCode hooks installed: {path}");
        } else {
            outln!("ZCode hooks already installed: {path}");
        }
        if done.off {
            outln!(
                "note: hooks.enabled is false in {path}, and was left so: ZCode runs none of its \
                 hooks, nomd's included, until you set it to true"
            );
        }
        if !done.left_off.is_empty() {
            outln!(
                "note: nomd's hook of {} is turned off in {path} (enabled: false), and was left so",
                done.left_off.join(", ")
            );
        }
        if done.woke {
            outln!(
                "note: {path} had hooks but no hooks.enabled, without which ZCode runs none: now \
                 it is true, and the hooks that were there run too, once trusted"
            );
        }
        json_file::say_server(Harness::ZCode, done.server, &config.path);
        // ZCode reads the first file of a scope that has servers.
        let agents = root.join(".agents").join("mcp.json");
        if no_server
            && done.server == Server::Added
            && JsonFile::read(agents.clone()).is_ok_and(|f| {
                f.value["mcpServers"]
                    .as_object()
                    .is_some_and(|s| !s.is_empty())
            })
        {
            outln!(
                "note: ZCode ignores {} once {CONFIG} has an MCP server, as it now does: copy the \
                 servers you use in ZCode from it to mcp.servers of {CONFIG}",
                agents.display()
            );
        }
        crate::codex::say_excluded(&root, CONFIG)?;
        outln!("{TRUST}");
        Ok(())
    }
}

/// The files ZCode reads hooks from for the worktree at `root`: its
/// `.zcode/config.json` and the user's `~/.zcode/cli/config.json`.
fn files(root: &Path) -> impl Iterator<Item = JsonFile> {
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(|h| {
            PathBuf::from(h)
                .join(".zcode")
                .join("cli")
                .join("config.json")
        });
    [Some(root.join(CONFIG)), home]
        .into_iter()
        .flatten()
        .filter_map(|path| JsonFile::read(path).ok())
}

/// Whether ZCode's files ([`files`]) run nomd's hook of `event` for the
/// worktree at `root`, each with `hooks.enabled` true. Whether the user
/// trusted them is not known: a start that does not run leaves the guide to
/// `todo`.
fn installed(root: &Path, event: Event) -> bool {
    let groups: Vec<Value> = files(root)
        .filter(|f| f.value["hooks"]["enabled"] == json!(true))
        .filter_map(|f| f.value["hooks"]["events"][event.name()].as_array().cloned())
        .flatten()
        .collect();
    missing(&groups, event).is_none()
}

/// Whether nomd's start hook is installed for the worktree at `root`, for
/// every source: the MCP server then leaves the guide to it (#82).
pub fn start_hook_installed(root: &Path) -> bool {
    installed(root, Event::SessionStart)
}

/// Whether nomd's hook before shell commands is (#202).
pub fn shell_hook_installed(root: &Path) -> bool {
    installed(root, Event::PreToolUse)
}

/// The file where the user turned that hook off (`enabled: false`), if one
/// did: it is not added again beside it (#708).
pub fn shell_hook_off(root: &Path) -> Option<PathBuf> {
    let event = Event::PreToolUse;
    files(root)
        .find(|f| {
            f.value["hooks"]["events"][event.name()]
                .as_array()
                .is_some_and(|groups| turned_off(groups, event))
        })
        .map(|f| f.path)
}

/// Adds that hook alone to the `.zcode/config.json` of the worktree at
/// `root`, and gives the file back (#708): the other hooks may be in the
/// user's file. Refused where it would not run, or would wake hooks of the
/// user's: a file with hooks and no `hooks.enabled: true`.
pub fn add_shell_hook(root: &Path) -> Result<PathBuf> {
    let mut config = JsonFile::read(root.join(CONFIG))?;
    let event = Event::PreToolUse;
    let top = config
        .value
        .as_object_mut()
        .context("it is not an object")?;
    if !top.contains_key("hooks") {
        top.insert("hooks".to_owned(), json!({"enabled": true}));
    }
    let hooks = json_file::object(top, "hooks")?;
    if hooks.get("enabled") != Some(&json!(true)) {
        bail!("hooks.enabled is not true in {}", config.path.display());
    }
    json_file::object(hooks, "events")?
        .entry(event.name())
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .with_context(|| format!("its hooks.events.{} is not an array", event.name()))?
        .push(json!({"matcher": names(event).join("|"), "hooks": [handler(event)]}));
    crate::codex::exclude(root, CONFIG)?;
    config.write(true)?;
    Ok(config.path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hooks_and_the_server_go_in_once() {
        let mut file = json!({});
        let done = merge(&mut file, false).unwrap();
        assert_eq!((done.hooks, done.server), (3, Server::Added));
        assert!(!done.woke && !done.off);
        assert_eq!(
            file,
            json!({
                "hooks": {"enabled": true, "events": {
                    "SessionStart": [{"hooks": [{"type": "process", "command": "nomd",
                        "args": ["hook", "--harness", "zcode", "session-start"],
                        "timeoutMs": 30000}]}],
                    "UserPromptSubmit": [{"hooks": [{"type": "process", "command": "nomd",
                        "args": ["hook", "--harness", "zcode", "prompt"],
                        "timeoutMs": 30000}]}],
                    "Stop": [{"hooks": [{"type": "process", "command": "nomd",
                        "args": ["hook", "--harness", "zcode", "stop"],
                        "timeoutMs": 30000}]}],
                }},
                "mcp": {"servers": {"nomd": {"type": "stdio", "command": "nomd",
                    "args": ["mcp", "--harness", "zcode"]}}},
            })
        );
        let before = file.clone();
        assert!(!merge(&mut file, false).unwrap().changed);
        assert_eq!(file, before);
        assert_eq!(merge(&mut file, true).unwrap().hooks, 1);
        assert_eq!(file["hooks"]["events"]["PreToolUse"][0]["matcher"], "Bash");
        assert!(!merge(&mut file, true).unwrap().changed);
    }

    /// What is there is kept, and only what no hook of nomd's runs for is
    /// added; the user's `enabled: false` stays.
    #[test]
    fn what_is_there_is_kept() {
        let nomds = |event| json!({"type": "command", "command": format!("nomd hook --harness zcode {event}")});
        let mut file = json!({
            "model": "glm-5",
            "hooks": {"enabled": false, "events": {
                "SessionStart": [{"matcher": "startup|resume", "hooks": [nomds("session-start")]}],
                "PreToolUse": [{"matcher": "^(Bash|Edit)$", "hooks": [nomds("pre-tool-use")]}],
                "Stop": [{"hooks": [{"type": "process", "command": "mine"}]}],
            }},
            "mcp": {"servers": {"nomd": {"command": "other"}, "mine": {"command": "x"}}},
        });
        let done = merge(&mut file, true).unwrap();
        assert!(done.off && !done.woke);
        assert_eq!((done.hooks, done.server), (3, Server::Other));
        let events = &file["hooks"]["events"];
        assert_eq!(events["SessionStart"][1]["matcher"], "fork|clear|compact");
        assert_eq!(events["PreToolUse"].as_array().unwrap().len(), 1);
        assert_eq!(events["Stop"][0]["hooks"][0]["command"], "mine");
        assert_eq!(events["Stop"].as_array().unwrap().len(), 2);
        assert_eq!(file["hooks"]["enabled"], false);
        assert_eq!(file["model"], "glm-5");
        assert_eq!(file["mcp"]["servers"]["nomd"], json!({"command": "other"}));

        // One of nomd's the user turned off is not added again beside it.
        let mut off = nomds("pre-tool-use");
        off["enabled"] = json!(false);
        let groups = |matcher| json!([{"matcher": matcher, "hooks": [off]}]);
        let mut file =
            json!({"hooks": {"enabled": true, "events": {"PreToolUse": groups("Bash")}}});
        let done = merge(&mut file, true).unwrap();
        assert_eq!((done.hooks, done.left_off), (3, vec!["PreToolUse"]));
        assert_eq!(file["hooks"]["events"]["PreToolUse"], groups("Bash"));
        // Off for another tool, it says nothing of the shell's.
        file["hooks"]["events"]["PreToolUse"] = groups("Edit");
        let done = merge(&mut file, true).unwrap();
        assert_eq!((done.hooks, done.left_off), (1, vec![]));

        let mut asleep = json!({"hooks": {"events": {"Stop": [{"hooks": [{"command": "x"}]}]}}});
        assert!(merge(&mut asleep, false).unwrap().woke);
        for odd in [
            json!({"hooks": []}),
            json!({"hooks": {"events": {"Stop": {}}}}),
            json!({"mcp": {"servers": 1}}),
        ] {
            assert!(merge(&mut odd.clone(), false).is_err(), "{odd}");
        }
    }

    #[test]
    fn a_subagents_session_is_known_by_its_id() {
        assert!(child_session("sess_subagent_agent_1f"));
        assert!(child_session("sess_workflow_a"));
        assert!(!child_session("sess_0b9c"));
    }
}

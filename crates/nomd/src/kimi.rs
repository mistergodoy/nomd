//! Kimi Code's setup (#650): what `nomd init --harness kimi` writes. Read
//! in Kimi Code's documentation (`customization/hooks`, `plugins`, `mcp`)
//! and source (MoonshotAI/kimi-code, 2.11.0); not run in a real Kimi Code.
//!
//! - The project's `.kimi-code/mcp.json`: the MCP server, `nomd mcp
//!   --harness kimi`, its tools loaded with the session (`deferred:
//!   false`). Not in the plugin: Kimi Code starts a plugin's servers in the
//!   plugin's own folder, where nomd would find no project, and names their
//!   tools after the plugin (`mcp__plugin-nomd_nomd__todo`). The file goes
//!   in the repository's `info/exclude` (`codex::exclude`), alone: a
//!   project may version the rest of `.kimi-code/` (`AGENTS.md`, skills).
//! - A plugin with nomd's hooks, in nomd's folder of the user
//!   ([`plugin_dir`]). Kimi Code has no hooks of a project: only the user's
//!   (`config.toml`) and plugins'. nomd does not install it: the user does,
//!   with `/plugins install <folder>`, and Kimi Code copies it.
//!
//! The plugin is the user's, so its hooks run in every project of theirs:
//! in one with no nomd database they do and say nothing
//! ([`Harness::hooks_every_project`]).
//!
//! What differs from Claude Code's hooks, by Kimi Code's source:
//! - SessionStart does not run after a compaction. PostCompact marks it
//!   (`hook::Event::PostCompact`), and the next message of the user's
//!   brings the start again, before its own context
//!   ([`Harness::message_brings_start`]). A fork is a new session that says
//!   `resume` when it is opened (#787): its start comes whole, from
//!   SessionStart or, if that did not run, from the message;
//! - SubagentStart takes no output, so a subagent's guide is in the
//!   plugin's `systemPrompt`, which also says to call `todo` where the
//!   start is missing (a compaction in the middle of a turn). A subagent
//!   whose own message runs the UserPromptSubmit hook gets the guide there;
//! - the Stop hook keeps the turn going with `permissionDecision: deny`,
//!   not `decision: block`, and nothing it says reaches the user: what
//!   waits on the owner (#554) is not shown;
//! - PreToolUse passes no context on, so the rules a shell command triggers
//!   (#202) cannot reach the agent there: it is not installed, and
//!   `hook::ensure_shell_hook` says so;
//! - an MCP call names neither its session nor its id: the server works in
//!   the newest session nomd's hooks opened in the worktree.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use serde_json::{Value, json};

use crate::harness::Harness;
use crate::hook::{Event, PROGRAM, TIMEOUT};
use crate::json_file::{self, JsonFile, Server};
use crate::output::outln;

/// The project's MCP servers, relative to the worktree's root.
pub const MCP_FILE: &str = ".kimi-code/mcp.json";

/// The plugin's name, its id in Kimi Code.
const PLUGIN: &str = "nomd";

/// The plugin's manifest, in its folder.
const MANIFEST: &str = "kimi.plugin.json";

/// The plugin's `systemPrompt`: in every conversation of the user's, a
/// subagent's included, in projects with no nomd too.
const SYSTEM_PROMPT: &str = "\
nomd (only where the tools mcp__nomd__* are available; ignore this otherwise): the project's \
memory (tasks, bugs, debts, decisions, notes, rules, handoffs) lives in the nomd database, not in \
markdown files. Its usage guide comes in the context nomd's hooks add when a session starts and, \
after a compaction, with the user's next message: follow it. If this conversation has no such \
guide, call `todo` before the work.
If you are a subagent, that context does not reach you: `show` an item for its body; `search` \
before creating one; `start` an item before changing it; record what you find as items, tagged \
with one to three of the topics of `list_topics`; do not call `record_session`, which is for the \
agent that started you; never write TODO.md, NOTES.md or similar files.";

fn command(event: Event) -> String {
    format!("{PROGRAM} {}", Harness::Kimi.hook_args(event).join(" "))
}

/// The plugin's manifest.
fn manifest() -> Value {
    let hooks: Vec<Value> = Harness::Kimi
        .events()
        .into_iter()
        .map(|e| json!({"event": e.name(), "command": command(e), "timeout": TIMEOUT.as_secs()}))
        .collect();
    json!({
        "name": PLUGIN,
        "version": env!("CARGO_PKG_VERSION"),
        "description": "The project's memory, from the nomd database: its hooks for Kimi Code",
        "interface": {
            "displayName": "nomd",
            "shortDescription": "Project memory for coding agents",
        },
        "systemPrompt": SYSTEM_PROMPT,
        "hooks": hooks,
    })
}

/// Where `init` writes the plugin: `kimi-plugin/` in nomd's folder of the
/// user, one for every project.
fn plugin_dir() -> Option<PathBuf> {
    Some(crate::session_dbs::state_dir()?.join("kimi-plugin"))
}

/// nomd's server merged into the `mcp.json` in `value`.
fn merge(value: &mut Value) -> Result<Server> {
    let root = value.as_object_mut().context("it is not an object")?;
    Ok(json_file::add_server(
        json_file::object(root, "mcpServers")?,
        json!({"command": PROGRAM, "args": ["mcp", "--harness", "kimi"], "deferred": false}),
    ))
}

/// The project's `mcp.json`, read and tried before anything is made.
pub struct Setup {
    root: PathBuf,
    mcp: JsonFile,
    plugin: PathBuf,
}

impl Setup {
    /// The file of the worktree `cwd` is in (or of `cwd`, outside git): one
    /// nomd cannot merge into is refused, with nothing made or changed.
    pub fn read(cwd: &Path) -> Result<Setup> {
        let refused = "Kimi Code was not set up, and nothing was changed";
        let root = nomd_core::git::info(cwd).map_or_else(|| cwd.to_path_buf(), |g| g.toplevel);
        let mcp = JsonFile::read(root.join(MCP_FILE)).context(refused)?;
        merge(&mut mcp.value.clone())
            .with_context(|| mcp.path.display().to_string())
            .context(refused)?;
        let plugin = plugin_dir()
            .with_context(|| {
                format!(
                    "no folder for the plugin: set {}",
                    crate::session_dbs::STATE_DIR_ENV
                )
            })
            .context(refused)?;
        Ok(Setup { root, mcp, plugin })
    }

    /// Writes the server and the plugin, and says what is left to the user.
    pub fn install(self) -> Result<()> {
        let Setup {
            root,
            mut mcp,
            plugin,
        } = self;
        let server = merge(&mut mcp.value)?;
        mcp.write(server == Server::Added)?;
        json_file::say_server(Harness::Kimi, server, &mcp.path);
        crate::codex::say_excluded(&root, MCP_FILE)?;

        let manifest = manifest();
        json_file::write(&plugin.join(MANIFEST), &manifest)?;
        if home().is_some_and(|h| installed_manifests(&h).contains(&manifest)) {
            outln!("Kimi Code plugin with nomd's hooks already installed");
        } else {
            outln!(
                "Kimi Code plugin with nomd's hooks written: {}\n\
                 Install it in Kimi Code (once: it serves every project of yours, and does \
                 nothing in one without nomd; again when nomd's hooks change):\n\
                 \x20 /plugins install {0}\n\
                 Without it the agent has nomd's tools but not its guide (Kimi Code does not \
                 read a server's instructions), unless the project's AGENTS.md says to call \
                 todo first and record_session before ending.",
                plugin.display()
            );
        }
        outln!(
            "Kimi Code reads a project's {MCP_FILE} only once you trust the project (`kimi -p` \
             needs KIMI_CODE_TRUST_WORKSPACE=1), and asks before each call of nomd's tools unless \
             a permission rule of yours allows mcp__nomd__*. Then start a new session."
        );
        Ok(())
    }
}

/// Kimi Code's folder of the user: `$KIMI_CODE_HOME`, or `~/.kimi-code`.
fn home() -> Option<PathBuf> {
    if let Some(home) = std::env::var_os("KIMI_CODE_HOME").filter(|h| !h.is_empty()) {
        return Some(PathBuf::from(home));
    }
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(|h| PathBuf::from(h).join(".kimi-code"))
}

/// The manifests of the plugins installed and enabled in Kimi Code's folder
/// `home`, each read from the copy it runs (`plugins/installed.json`).
fn installed_manifests(home: &Path) -> Vec<Value> {
    let installed = JsonFile::read(home.join("plugins").join("installed.json"));
    installed
        .ok()
        .and_then(|f| f.value["plugins"].as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter(|p| p["enabled"] == json!(true))
        .filter_map(|p| JsonFile::read(Path::new(p["root"].as_str()?).join(MANIFEST)).ok())
        .map(|f| f.value)
        .collect()
}

/// Whether Kimi Code runs nomd's SessionStart hook, by the plugins
/// installed in it or the `[[hooks]]` of its `config.toml`, with no
/// matcher: the user's, whatever the project.
pub fn start_hook_installed() -> bool {
    home().is_some_and(|h| start_hook_in(&h))
}

fn start_hook_in(home: &Path) -> bool {
    let (name, command) = (Event::SessionStart.name(), command(Event::SessionStart));
    let plugins = installed_manifests(home)
        .iter()
        .filter_map(|m| m["hooks"].as_array())
        .flatten()
        .any(|h| {
            h["event"] == name
                && h["matcher"].as_str().is_none_or(str::is_empty)
                && h["command"].as_str().map(str::trim) == Some(&command)
        });
    plugins
        || std::fs::read_to_string(home.join("config.toml"))
            .ok()
            .and_then(|raw| raw.parse::<toml_edit::DocumentMut>().ok())
            .and_then(|doc| {
                let hooks = doc.get("hooks")?.as_array_of_tables()?;
                Some(hooks.iter().any(|h| {
                    let text = |key| h.get(key).and_then(toml_edit::Item::as_str);
                    text("event") == Some(name)
                        && text("matcher").is_none_or(str::is_empty)
                        && text("command").map(str::trim) == Some(&command)
                }))
            })
            .unwrap_or(false)
}

/// Whether the worktree at `root` is set up for Kimi Code: its `mcp.json`
/// has nomd's server.
pub fn set_up(root: &Path) -> bool {
    JsonFile::read(root.join(MCP_FILE))
        .is_ok_and(|mut f| merge(&mut f.value).is_ok_and(|s| s == Server::Present))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only the keys Kimi Code's strict schema takes, and only the events
    /// whose output it uses, or that nomd needs to know of.
    #[test]
    fn the_plugin_has_kimis_hooks() {
        let m = manifest();
        let hooks = m["hooks"].as_array().unwrap();
        let commands: Vec<(&str, &str)> = hooks
            .iter()
            .map(|h| {
                assert_eq!(h.as_object().unwrap().len(), 3, "{h}");
                assert_eq!(h["timeout"], 30);
                (h["event"].as_str().unwrap(), h["command"].as_str().unwrap())
            })
            .collect();
        assert_eq!(
            commands,
            [
                ("SessionStart", "nomd hook --harness kimi session-start"),
                ("UserPromptSubmit", "nomd hook --harness kimi prompt"),
                ("Stop", "nomd hook --harness kimi stop"),
                ("PostCompact", "nomd hook --harness kimi post-compact"),
                ("SessionEnd", "nomd hook --harness kimi session-end"),
            ]
        );
        assert!(m.get("mcpServers").is_none());
        assert!(SYSTEM_PROMPT.len() < 32 * 1024);
    }

    #[test]
    fn the_server_goes_in_once_beside_the_others() {
        let mut file = json!({"mcpServers": {"mine": {"url": "https://x"}}});
        assert_eq!(merge(&mut file).unwrap(), Server::Added);
        assert_eq!(merge(&mut file).unwrap(), Server::Present);
        assert_eq!(file["mcpServers"]["mine"]["url"], "https://x");
        assert_eq!(
            file["mcpServers"]["nomd"],
            json!({"command": "nomd", "args": ["mcp", "--harness", "kimi"], "deferred": false})
        );
        assert_eq!(
            merge(&mut json!({"mcpServers": {"nomd": {"command": "x"}}})).unwrap(),
            Server::Other
        );
        assert!(merge(&mut json!({"mcpServers": []})).is_err());
    }

    /// The start hook is found in the copy of an enabled plugin, or in the
    /// user's own `[[hooks]]`.
    #[test]
    fn the_start_hook_is_found_where_kimi_keeps_it() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        assert!(!start_hook_in(home));
        let copy = home.join("plugins").join("managed").join("nomd");
        json_file::write(&copy.join(MANIFEST), &manifest()).unwrap();
        let record = |enabled: bool| {
            let file = json!({"version": 1,
                              "plugins": [{"id": "nomd", "root": copy, "enabled": enabled}]});
            json_file::write(&home.join("plugins").join("installed.json"), &file).unwrap();
        };
        assert!(!start_hook_in(home), "copied, not installed");
        record(false);
        assert!(!start_hook_in(home));
        record(true);
        assert!(start_hook_in(home));
        record(false);
        std::fs::write(
            home.join("config.toml"),
            "[[hooks]]\nevent = \"SessionStart\"\ncommand = \"nomd hook --harness kimi session-start\"\n",
        )
        .unwrap();
        assert!(start_hook_in(home));
    }
}

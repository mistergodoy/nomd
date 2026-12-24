//! OpenCode's setup (#651): what `nomd init --harness opencode` writes, one
//! plugin in the project's `.opencode/plugins/nomd/`, for OpenCode 2.
//!
//! OpenCode has no hooks that run commands: a plugin in TypeScript, which
//! its server loads from that folder with nothing to install, runs nomd's
//! ([`TEMPLATE`], as `nomd hook --harness opencode <event>` with Claude
//! Code's input) and registers the MCP server. The plugin API is that of
//! OpenCode 2.6.7 (`opencode.ai/docs/build/plugins/server`, and its
//! source). `opencode.json` is not touched: a server named nomd configured
//! there stays the one that runs.
//!
//! What runs when, in the plugin:
//! - `session.hook("prompt")`, before a message of the user's is admitted:
//!   the session's start the first time (`startup`, `resume`, or `fork`),
//!   then the message's context;
//! - `session.hook("experimental.step")`, before each request to the model:
//!   the context waiting goes into the conversation there. After a
//!   compaction, the start again first (`compact`);
//! - `session.hook("experimental.idle")`, when a turn ends: the Stop hook,
//!   whose request for the handoff goes in as a message that keeps the
//!   session working, once a turn. What Stop says to the user alone
//!   (`systemMessage`) has nowhere to go there;
//! - `tool.hook("execute.before")` on `shell`, only once a rule has a
//!   command trigger (#202, `SHELL_RULES` in the file);
//! - `shell.hook("create.before")`: the agent's commands go without the
//!   session of a harness that started OpenCode, so that their
//!   `OPENCODE_SESSION_ID` decides (#655);
//! - the event `session.deleted`, and the plugin's end: SessionEnd.
//!
//! A subagent is a session of its own in OpenCode (`parentID`). For nomd it
//! is its parent's subagent, as in every other harness: the plugin gives
//! SubagentStart the first session's id and the subagent's as `agent_id`,
//! and that hook records the subagent's id as the origin of its calls
//! (`hook.rs`, `Store::record_call`): each call's `_meta` has it
//! ([`Harness::meta_call_id`](crate::harness::Harness::meta_call_id)), and
//! so has the `OPENCODE_SESSION_ID` of its shell.
//!
//! A hook that fails never stops OpenCode: there a plugin that fails stops
//! the user's message as a defect. The message then goes on with a note
//! that nomd failed, where Claude Code would hold it back.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};

use crate::output::outln;

/// The plugin, as written with no command trigger ([`plugin`]).
const TEMPLATE: &str = include_str!("opencode_plugin.ts");

/// The plugin's folder from the worktree's root, as git is asked about it.
pub const DIR: &str = ".opencode/plugins/nomd/";

/// How a file nomd wrote begins: any other is the user's.
const MARKER: &str = "// Written by `nomd init --harness opencode`";

/// The line of [`TEMPLATE`] that keeps nomd off the shell commands, and the
/// one that runs it before them.
const SHELL_OFF: &str = "const SHELL_RULES = false";
const SHELL_ON: &str = "const SHELL_RULES = true";

/// The plugin's text, with LF line ends however git wrote the source;
/// `shell`: with the hook before every shell command.
fn plugin(shell: bool) -> String {
    let text = TEMPLATE.replace("\r\n", "\n");
    if shell {
        text.replace(SHELL_OFF, SHELL_ON)
    } else {
        text
    }
}

/// The plugin's file in the worktree at `root`.
fn file(root: &Path) -> PathBuf {
    root.join(".opencode")
        .join("plugins")
        .join("nomd")
        .join("index.ts")
}

/// The text of nomd's plugin installed at `root`, if it is there and
/// nomd's, with the line ends nomd writes.
fn installed(root: &Path) -> Option<String> {
    std::fs::read_to_string(file(root))
        .ok()
        .filter(|t| t.starts_with(MARKER))
        .map(|t| t.replace("\r\n", "\n"))
}

/// Whether nomd's plugin, which runs the start hook, is installed for the
/// worktree at `root`.
pub fn start_hook_installed(root: &Path) -> bool {
    installed(root).is_some()
}

/// Whether that plugin runs nomd before the shell commands (#202).
pub fn shell_hook_installed(root: &Path) -> bool {
    installed(root).is_some_and(|t| t.contains(SHELL_ON))
}

/// The plugin's place, looked at before anything is made.
pub struct Setup {
    root: PathBuf,
}

impl Setup {
    /// The worktree `cwd` is in (or `cwd`, outside git): refused, with
    /// nothing made, when a file nomd did not write is where the plugin
    /// goes.
    pub fn read(cwd: &Path) -> Result<Setup> {
        let root = nomd_core::git::info(cwd).map_or_else(|| cwd.to_path_buf(), |g| g.toplevel);
        let path = file(&root);
        if path.exists() && installed(&root).is_none() {
            bail!(
                "OpenCode was not set up, and nothing was changed: {} is not a file nomd wrote; \
                 move it away and run this again",
                path.display()
            );
        }
        Ok(Setup { root })
    }

    /// Writes the plugin, when it is not there as this nomd writes it, and
    /// leaves it out of git ([`exclude`]). `shell`: also the hook before
    /// every shell command.
    pub fn install(self, shell: bool) -> Result<()> {
        let path = file(&self.root);
        let text = plugin(shell);
        if installed(&self.root).as_deref() == Some(&text) {
            outln!("OpenCode plugin already installed: {}", path.display());
        } else {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)
                    .with_context(|| format!("creating {}", dir.display()))?;
            }
            std::fs::write(&path, text).with_context(|| format!("writing {}", path.display()))?;
            outln!(
                "OpenCode plugin installed (nomd's hooks and its MCP server): {}",
                path.display()
            );
        }
        if let Some(line) = exclude(&self.root)? {
            outln!("{line}");
        }
        outln!(
            "It takes OpenCode 2 (written for 2.6.7) and `nomd` in its PATH. Start a new session \
             in OpenCode; one that was already open gets nomd at its next message."
        );
        Ok(())
    }
}

/// [`DIR`] added to the repository's `info/exclude`, unless git already
/// leaves it out or the line is there: the plugin is this machine's setup,
/// and the rest of `.opencode/` the project's. What it did, to say.
fn exclude(root: &Path) -> Result<Option<String>> {
    let Some(common) = nomd_core::git::common_dir(root) else {
        return Ok(None);
    };
    let ignored = || nomd_core::git::ignored(root, DIR);
    if ignored() == Some(true) {
        return Ok(None);
    }
    let file = common.join("info").join("exclude");
    let mut text = if file.is_file() {
        std::fs::read_to_string(&file).with_context(|| format!("reading {}", file.display()))?
    } else {
        String::new()
    };
    let added = !text.lines().any(|l| l.trim_end() == DIR);
    if added {
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        }
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(DIR);
        text.push('\n');
        std::fs::write(&file, text).with_context(|| format!("writing {}", file.display()))?;
    }
    Ok(if ignored() == Some(false) {
        Some(format!(
            "note: {DIR} is in {}, but another line git reads takes it back in: git shows the \
             plugin",
            file.display()
        ))
    } else {
        added.then(|| format!("{DIR} added to {}", file.display()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #651: the file has the marker that tells it from the user's, and its
    /// one switch turns the hook on shell commands on.
    #[test]
    fn the_plugin_is_marked_and_has_its_switch() {
        assert!(TEMPLATE.starts_with(MARKER));
        assert_eq!(TEMPLATE.matches(SHELL_OFF).count(), 1);
        assert!(!plugin(false).contains(SHELL_ON));
        let on = plugin(true);
        assert!(on.contains(SHELL_ON) && !on.contains(SHELL_OFF));
    }

    /// #651: every event the plugin runs is one nomd's hooks cover there,
    /// and every one they cover, the plugin runs.
    #[test]
    fn the_plugin_runs_the_harnesss_events() {
        for event in crate::hook::Event::ALL {
            assert_eq!(
                TEMPLATE.contains(&format!("\"{}\"", event.arg())),
                crate::harness::Harness::OpenCode.events().contains(&event),
                "{event:?}"
            );
        }
    }
}

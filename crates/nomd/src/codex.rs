//! Codex's setup (#649): what `nomd init --harness codex` writes, in the
//! project's `.codex/`, which Codex's CLI, its IDE extension and the
//! ChatGPT desktop app (which runs Codex) read in a project they trust.
//!
//! - `.codex/hooks.json`: nomd's hooks, in Codex's format (Claude Code's, with
//!   no `args`: Codex runs each `command` through a shell, `cmd /C` on Windows
//!   with no window, `$SHELL -lc` elsewhere), each as `nomd hook --harness
//!   codex <event>` ([`command`](hooks::command)), for the events of
//!   [`Harness::events`](crate::harness::Harness::events): SessionStart for
//!   each source Codex has ([`START_MATCHER`](needs::START_MATCHER)),
//!   `compact` (a new context window, as in Claude Code) and `fork` included;
//!   and PreToolUse on nomd's tools (`mcp__nomd__.*`), and on `Bash` once a
//!   rule has a command trigger (#202): before that, it would put a shell of
//!   Codex's and a nomd before each command of the agent's for nothing (`cmd
//!   /C` on Windows, a login shell elsewhere, which reads the user's profile),
//!   and a new command trigger adds it (`shell_hook.rs`). SessionEnd asks for
//!   the most Codex gives it, [`SESSION_END_TIMEOUT`] seconds (its default is
//!   1); the others for `hook::TIMEOUT`. A hook that brings context asks for
//!   no `additionalContextLimit` (0): Codex would otherwise put what passes
//!   about 2,500 tokens in a file and give the agent its head and tail, which
//!   the start never reaches in Codex's measure
//!   (`nomd_core::context::HookLimit`), but a message's context in a language
//!   of three bytes a character could.
//! - `.codex/config.toml`: the MCP server, `[mcp_servers.nomd]`, as
//!   `nomd mcp --harness codex`, with the environment nomd reads passed on
//!   (`FORWARDED_ENV`): Codex gives a server only a few variables of its
//!   own (PATH, the home and temporary folders), not the user's. Without
//!   `NOMD_DB` there, a project whose database only that variable names
//!   has hooks that find it and a server that does not.
//! - `.codex/` in the repository's `info/exclude`, as `.claude/` is kept out
//!   by the user: the files name this machine's setup, not the project's.
//!   Unless git already leaves it out, as git reads its exclude sources
//!   ([`exclude`](crate::exclude::exclude)).
//!
//! Both files are merged, never overwritten: every other hook, server and
//! setting is kept, with the TOML's comments and order (`toml_edit`), and
//! what is already there is not added again, so a second run changes
//! nothing. nomd's hooks already there are read by what Codex runs them
//! for, their matchers read as Codex reads them, and their commands as it
//! runs them on this system (`commandWindows` on Windows), in
//! [`install_hooks`]: one that runs where nomd needs it is kept as it is,
//! under any matcher (`Bash|mcp__nomd__.*`, `*`, none) and with its options,
//! and only what none runs for is added (a SessionStart of `startup` alone
//! gets `resume|clear|compact|fork`), in groups at the end of their event's:
//! none already there is taken out, moved or changed, as Codex keys each
//! hook's trust by its place. A matcher of SubagentStart or SubagentStop runs
//! for every subagent type only by its structure, never by names tried
//! ([`Matcher::every`](matcher::Matcher::every)): under a regular expression
//! nomd cannot tell does, nothing is added and `init` says so. nomd's server,
//! already running `nomd mcp --harness codex`, gets the variables of
//! `FORWARDED_ENV` its `env_vars` lacks, the user's kept ([`add_server`]).
//! Each file is read and tried before anything is made ([`Setup::read`]): one
//! nomd cannot merge into stops `init` with nothing changed. A `hooks.json`
//! that begins with a byte order mark is written back without it: Codex does
//! not read it with one.
//!
//! Codex runs a project's hooks only once the user has reviewed them
//! (`/hooks`), and again after one changes, since it trusts each by its
//! hash; and reads the project's `.codex/` only in a project the user
//! trusts. `init` says so ([`TRUST`]).
//!
//! The hooks are in `hooks`: `needs` says what each must run for and what the
//! ones there leave out, and `matcher` reads a matcher as Codex does. The MCP
//! server is in `server`, and what the agent's sandbox keeps nomd from writing
//! in `sandbox`.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use toml_edit::DocumentMut;

use crate::config_file::{self, read_or_empty};
use crate::exclude::say_excluded;
use crate::output::outln;

mod hooks;
mod matcher;
mod needs;
mod sandbox;
mod server;

pub use hooks::{add_shell_hook, shell_hook_installed, start_hook_installed};
pub use sandbox::{SESSION_ENV, in_shell, read_only_note, sandboxed};

use hooks::install_hooks;
use server::{Server, add_server};

/// The project's folder for Codex, at the worktree's root.
pub const DIR: &str = ".codex";

/// The same, as git is asked about it.
const EXCLUDED: &str = ".codex/";

/// The hooks file in [`DIR`] (and in Codex's home).
const HOOKS_FILE: &str = "hooks.json";

/// The configuration file in [`DIR`], where the MCP server goes.
const CONFIG_FILE: &str = "config.toml";

/// The SessionEnd hook's time limit, in seconds: the most Codex gives it
/// (`SESSION_END_MAX_TIMEOUT_SEC`, rust-v0.178.0; it clamps a larger one).
/// It covers all the hook's work: there every wait for the database ends
/// sooner (`harness::CODEX_SESSION_END_WAIT`).
pub const SESSION_END_TIMEOUT: u64 = 3;

/// What `init` says of Codex's trust, after writing. Nothing of approving
/// nomd's tools: by their annotations (#661) Codex runs them without
/// asking, all but `merge_topic`, the one marked destructive (seen in
/// `codex exec` 0.178.0, #773).
pub const TRUST: &str = "Codex reads a project's .codex/ only once you trust the project, and runs \
                         its hooks only once you have reviewed them: open Codex here, trust the \
                         project, and run /hooks to review and trust nomd's (a hook that changes \
                         asks again). Codex reads hooks and MCP servers when a session starts: \
                         open a new one to get them.";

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
        let root = nomd_core::location::root(cwd, None);
        let dir = root.join(DIR);
        let refused = "Codex was not set up, and nothing was changed";
        let hooks_path = dir.join(HOOKS_FILE);
        let raw = read_or_empty(&hooks_path).context(refused)?;
        let hooks = config_file::parse(&raw)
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
    /// [`exclude`](crate::exclude::exclude)) and says what it did. `shell`:
    /// also the hook before every shell command.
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
            config_file::write_json(&hooks_path, &hooks)?;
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
            config_file::write_text(&config_path, &config.to_string())?;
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

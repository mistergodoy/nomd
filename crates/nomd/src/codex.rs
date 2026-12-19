//! Codex's setup (#649): what `nomd init --harness codex` writes, in the
//! project's `.codex/`, which Codex's CLI, its IDE extension and the
//! ChatGPT desktop app (which runs Codex) read in a project they trust.
//!
//! - `.codex/hooks.json`: nomd's hooks, in Codex's format (Claude Code's,
//!   with no `args`: Codex runs each `command` through a shell, `cmd /C` on
//!   Windows with no window, `$SHELL -lc` elsewhere), each as
//!   `nomd hook --harness codex <event>` ([`command`]), for the events of
//!   [`Harness::events`]: SessionStart with no matcher, so also on Codex's
//!   `compact` (a new context window, as in Claude Code) and `fork`; and
//!   PreToolUse on nomd's tools (`mcp__nomd__.*`), and on `Bash` once a rule
//!   has a command trigger (#202). SessionEnd asks for the most Codex gives
//!   it, [`SESSION_END_TIMEOUT`] seconds (its default is 1); the others for
//!   `hook::TIMEOUT`. A hook that brings context asks for no
//!   `additionalContextLimit` (0): Codex would otherwise put what passes
//!   about 2,500 tokens in a file and give the agent its head and tail,
//!   which the start never reaches in Codex's measure
//!   (`nomd_core::context::HookLimit`), but a message's context in a
//!   language of three bytes a character could.
//! - `.codex/config.toml`: the MCP server, `[mcp_servers.nomd]`, as
//!   `nomd mcp --harness codex`, with the environment nomd reads passed on
//!   ([`FORWARDED_ENV`]): Codex gives a server only a few variables of its
//!   own (PATH, the home and temporary folders), not the user's.
//! - `.codex/` in the repository's `info/exclude`, as `.claude/` is kept out
//!   by the user: the files name this machine's setup, not the project's.
//!
//! Both files are merged, never overwritten: every other hook, server and
//! setting is kept, with the TOML's comments and order (`toml_edit`), and
//! what is already there is not added again, so a second run changes
//! nothing. Each is read and tried before anything is made ([`Setup::read`]):
//! one nomd cannot merge into stops `init` with nothing changed. A
//! `hooks.json` that begins with a byte order mark is written back without
//! it: Codex does not read it with one.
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

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use serde_json::json;
use toml_edit::{Array, DocumentMut, InlineTable, Item, Table, Value};

use crate::harness::Harness;
use crate::hook::{self, Event, PROGRAM};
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
pub const SESSION_END_TIMEOUT: u64 = 3;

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

/// The command of nomd's hook for `event` in Codex: shell form, the only
/// one Codex has.
pub fn command(event: Event) -> String {
    format!("{PROGRAM} {}", Harness::Codex.hook_args(event).join(" "))
}

/// Whether the hook handler `handler` runs nomd's Codex hook for `event`:
/// its command, the words of [`command`] with any spacing.
fn runs(handler: &serde_json::Value, event: Event) -> bool {
    handler["command"].as_str().is_some_and(|c| {
        c.split_whitespace()
            .eq(std::iter::once(PROGRAM).chain(Harness::Codex.hook_args(event)))
    })
}

/// Whether a group of `groups` (`hooks.<Event>`) runs nomd's Codex hook for
/// `event`; with `matcher`, a group of that matcher.
fn has_handler(groups: &[serde_json::Value], event: Event, matcher: Option<&str>) -> bool {
    groups.iter().any(|g| {
        (matcher.is_none() || g["matcher"].as_str() == matcher)
            && g["hooks"]
                .as_array()
                .is_some_and(|hs| hs.iter().any(|h| runs(h, event)))
    })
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

/// nomd's hooks for Codex merged into the JSON object `file` (a
/// `hooks.json`): a group for each event, and each PreToolUse matcher, that
/// has no nomd hook; every other group and field kept. How many groups it
/// added. `shell`: also the hook before every shell command (#202).
pub fn install_hooks(file: &mut serde_json::Value, shell: bool) -> Result<usize> {
    let Some(root) = file.as_object_mut() else {
        bail!("it is not a JSON object");
    };
    let hooks = root
        .entry("hooks")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .context("its \"hooks\" is not a JSON object")?;
    let mut added = 0;
    for event in Harness::Codex.events() {
        let groups = hooks
            .entry(event.name())
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .with_context(|| format!("its hooks.{} is not a JSON array", event.name()))?;
        for matcher in event.matchers(Harness::Codex, shell) {
            if has_handler(groups, event, matcher) {
                continue;
            }
            let mut group = serde_json::Map::new();
            if let Some(m) = matcher {
                group.insert("matcher".into(), json!(m));
            }
            group.insert("hooks".into(), json!([handler(event)]));
            groups.push(serde_json::Value::Object(group));
            added += 1;
        }
    }
    Ok(added)
}

/// What [`add_server`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Server {
    /// `[mcp_servers.nomd]` added.
    Added,
    /// Already there, running `nomd mcp --harness codex`.
    Present,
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

/// nomd's MCP server added to the Codex configuration `doc`, unless one
/// named nomd is there: in the `mcp_servers` table, made if missing, or
/// in the inline table it may be.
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
    if let Some(found) = servers.as_table_like().and_then(|t| t.get(SERVER)) {
        return Ok(if runs_server(found) {
            Server::Present
        } else {
            Server::Other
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
        let added = install_hooks(&mut hooks, shell)
            .with_context(|| format!("updating {}", hooks_path.display()))?;
        if added > 0 || bom {
            std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
            let mut text = serde_json::to_string_pretty(&hooks)?;
            text.push('\n');
            std::fs::write(&hooks_path, text)
                .with_context(|| format!("writing {}", hooks_path.display()))?;
        }
        if added > 0 {
            outln!("Codex hooks installed: {}", hooks_path.display());
        } else {
            outln!("Codex hooks already installed: {}", hooks_path.display());
        }

        let config_path = dir.join(CONFIG_FILE);
        match add_server(&mut config)
            .with_context(|| format!("updating {}", config_path.display()))?
        {
            Server::Added => {
                std::fs::create_dir_all(&dir)
                    .with_context(|| format!("creating {}", dir.display()))?;
                std::fs::write(&config_path, config.to_string())
                    .with_context(|| format!("writing {}", config_path.display()))?;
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
            Server::Other => {
                outln!(
                    "note: {} already has an MCP server named nomd that does not run `nomd mcp \
                     --harness codex`; it was left as it is. Without that, nomd's tools work in \
                     the session the server's environment names, not in each conversation's",
                    config_path.display()
                );
            }
        }

        match exclude(&root)? {
            Excluded::Added(file) => outln!(".codex/ added to {}", file.display()),
            Excluded::Present | Excluded::NoGit => {}
        }
        if nomd_core::git::ls_files(&root)
            .is_some_and(|files| files.iter().any(|f| f.starts_with(".codex/")))
        {
            outln!(
                "note: git has files of .codex/ in this repository: the exclude does not apply \
                 to them, and what nomd wrote there shows as a change"
            );
        }
        outln!("{TRUST}");
        Ok(())
    }
}

/// The file's text, or none if it does not exist.
fn read_or_empty(path: &Path) -> Result<String> {
    if !path.is_file() {
        return Ok(String::new());
    }
    std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))
}

/// What [`exclude`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Excluded {
    /// The line went into this file.
    Added(PathBuf),
    /// A line that leaves `.codex/` out was there.
    Present,
    /// Not in a git repository.
    NoGit,
}

/// The lines of an exclude file that leave the root's `.codex/` out.
const EXCLUDE_LINES: [&str; 4] = [".codex/", "/.codex/", ".codex", "/.codex"];

/// `.codex/` added to the repository's `info/exclude` (in its common dir,
/// which every worktree reads), unless a line there leaves it out.
pub fn exclude(root: &Path) -> Result<Excluded> {
    let Some(common) = nomd_core::git::common_dir(root) else {
        return Ok(Excluded::NoGit);
    };
    let file = common.join("info").join("exclude");
    let text = read_or_empty(&file)?;
    if text.lines().any(|l| EXCLUDE_LINES.contains(&l.trim())) {
        return Ok(Excluded::Present);
    }
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    let mut out = text;
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(".codex/\n");
    std::fs::write(&file, out).with_context(|| format!("writing {}", file.display()))?;
    Ok(Excluded::Added(file))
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

/// Whether Codex runs nomd's SessionStart hook for the worktree at `root`:
/// in its `.codex/hooks.json`, or in Codex's home's. The MCP server then
/// leaves the guide to the start context (#82).
pub fn start_hook_installed(root: &Path) -> bool {
    hook_installed(root, Event::SessionStart, None)
}

/// Whether Codex runs nomd's hook before its `Bash` tool for the worktree
/// at `root`, where [`start_hook_installed`] looks: `init --harness codex`
/// adds it once a rule has a command trigger (#202).
pub fn shell_hook_installed(root: &Path) -> bool {
    Harness::Codex
        .shell_tools()
        .iter()
        .all(|&tool| hook_installed(root, Event::PreToolUse, Some(tool)))
}

fn hook_installed(root: &Path, event: Event, matcher: Option<&str>) -> bool {
    [Some(root.join(DIR)), codex_home()]
        .into_iter()
        .flatten()
        .any(|dir| {
            std::fs::read_to_string(dir.join(HOOKS_FILE))
                .ok()
                .and_then(|raw| hook::parse_settings(&raw).ok())
                .and_then(|v| v["hooks"][event.name()].as_array().cloned())
                .is_some_and(|groups| has_handler(&groups, event, matcher))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #649: every event of Codex's, once, in shell form with the harness;
    /// SessionEnd within Codex's 3 s; the context limit off where a hook
    /// brings context, and only there.
    #[test]
    fn the_hooks_are_codexs_and_go_in_once() {
        let mut file = json!({});
        assert_eq!(install_hooks(&mut file, false).unwrap(), 7);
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
        assert!(hooks["SessionStart"][0].get("matcher").is_none());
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
        // Again: nothing; with a command trigger, only Bash's group.
        let before = file.clone();
        assert_eq!(install_hooks(&mut file, false).unwrap(), 0);
        assert_eq!(file, before);
        assert_eq!(install_hooks(&mut file, true).unwrap(), 1);
        assert_eq!(file["hooks"]["PreToolUse"][1]["matcher"], "Bash");
        assert_eq!(install_hooks(&mut file, true).unwrap(), 0);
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
        assert_eq!(install_hooks(&mut file, true).unwrap(), 7);
        assert_eq!(file["description"], "the team's");
        assert_eq!(file["hooks"]["Stop"].as_array().unwrap().len(), 1);
        assert_eq!(
            file["hooks"]["PostToolUse"][0]["hooks"][0]["command"],
            "lint"
        );
        let start = file["hooks"]["SessionStart"].as_array().unwrap();
        assert_eq!(start.len(), 2);
        assert_eq!(start[0]["hooks"][0]["command"], "echo hi");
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
}

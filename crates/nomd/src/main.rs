//! `nomd`: one binary with four roles: the command-line interface, the MCP
//! server (`nomd mcp`), the hooks of the agent's harness (`nomd hook`) and
//! the local web page (`nomd web`).
//!
//! The command line is in `cli`, what each command does in `commands`, and the
//! setup of a project in `init`. Here is what the roles share: how times are
//! shown ([`main_on_big_stack`]) and the refusal of a development build to
//! migrate a database it found by itself ([`guard_migration`]).

// A command writes its output with `out!`/`outln!` (#376, see `output`).
#![warn(clippy::print_stdout)]

mod admin;
mod calibrate;
mod cli;
mod codex;
mod commands;
mod eval;
mod harness;
mod hook;
mod init;
mod json_file;
mod judge;
mod kimi;
mod kind_judge;
mod mcp;
mod opencode;
mod output;
mod owners;
mod priority_judge;
mod relevance;
mod round;
mod session_dbs;
mod similar;
mod skill;
mod summary;
mod upkeep;
mod usage;
mod watch;
mod web;
mod zcode;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, anyhow, bail};
use harness::Harness;
use nomd_core::session_log::{CallVia, NewCall};
use nomd_core::{Actor, Store, git, location, render};
use output::outln;

pub(crate) use cli::choice_from_line;
pub(crate) use commands::text_file;

use cli::{Cli, Command, DB_ENV, parse, refused};
use commands::{command_line, dispatch, run_eval};
use init::{LocalSettings, init, install_hooks, refuse_second_database};

/// Stack for the command's thread. `run` is one match over every command,
/// and a debug build gives it a frame near the 1 MiB main thread of
/// Windows: adding a command overflowed it (#215).
const STACK: usize = 8 * 1024 * 1024;

fn main() -> ExitCode {
    // Before any process is started: on Windows the summary a hook leaves
    // running held the hook's stdout and stderr open (#335).
    nomd_win::std_handles_not_inherited();
    output::exit_code(
        std::thread::Builder::new()
            .stack_size(STACK)
            .spawn(main_on_big_stack)
            .expect("the command's thread")
            .join(),
    )
}

fn main_on_big_stack() -> ExitCode {
    let (cli, name) = match parse() {
        Ok(parsed) => parsed,
        Err(e) => return refused(&e),
    };
    // Humans read local time; the hooks and the MCP server keep UTC.
    if !matches!(cli.command, Command::Hook { .. } | Command::Mcp { .. }) {
        render::set_time_format(admin::local_time);
    }
    if let Command::Hook { event, harness } = cli.command {
        // Clap takes `--harness` after the event too; it is refused, for
        // the nomd from before it, which would block the message (#648).
        if hook::invoked_harness(std::env::args_os()).is_some_and(|h| h.after_event) {
            return hook::misplaced_harness();
        }
        return hook::run(event, harness, cli.db);
    }
    match run(cli, &name) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("nomd: {e:#}");
            // In Codex's sandbox, where only nomd's MCP tools write (#663).
            if let Some(note) = codex::read_only_note(&e) {
                eprintln!("nomd: {note}");
            }
            ExitCode::FAILURE
        }
    }
}

/// Set to 1, a development build migrates the database it found by itself.
pub(crate) const ALLOW_MIGRATE_ENV: &str = "NOMD_ALLOW_MIGRATE";

/// A development build does not migrate the database it found by itself
/// (#165): the installed nomd, which the hooks and the MCP server run,
/// would stop opening it. A database given with `--db`/`NOMD_DB`
/// (`explicit`), or `NOMD_ALLOW_MIGRATE=1`, lets it through. A hook's
/// look at the version waits for the locks of other connections never
/// past its deadline (`until`, `hook::DB_WAIT`, #476); a command's, up to
/// the busy timeout of an open.
pub(crate) fn guard_migration(
    path: &Path,
    explicit: bool,
    until: Option<std::time::Instant>,
) -> Result<()> {
    if explicit || std::env::var_os(ALLOW_MIGRATE_ENV).is_some_and(|v| v == "1") {
        return Ok(());
    }
    let Some(exe) = dev_build() else {
        return Ok(());
    };
    let pending = match until {
        Some(until) => nomd_core::db::pending_migration_until(path, until),
        None => nomd_core::db::pending_migration(path),
    };
    let Some(found) =
        pending.with_context(|| format!("reading the schema version of {}", path.display()))?
    else {
        return Ok(());
    };
    bail!(
        "this nomd is a development build ({}) and opening {} would migrate it from \
         schema v{found} to v{}: after that, the installed nomd (the hooks, the MCP server) \
         could no longer open it. Install this build first (`cargo install --path \
         crates/nomd`), use a copy with --db, or set {ALLOW_MIGRATE_ENV}=1 to migrate anyway",
        exe.display(),
        path.display(),
        nomd_core::db::schema_version()
    )
}

/// The running executable, if it is a development build: compiled with
/// debug assertions, or run from a cargo `target/` directory.
fn dev_build() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok();
    let from_target = exe.as_deref().is_some_and(in_cargo_target);
    (cfg!(debug_assertions) || from_target).then(|| exe.unwrap_or_default())
}

/// `exe` lies under `target/{debug,release}` or `target/<triple>/{debug,release}`.
fn in_cargo_target(exe: &Path) -> bool {
    fn name(p: Option<&Path>) -> Option<&str> {
        p?.file_name()?.to_str()
    }
    exe.ancestors().any(|a| {
        matches!(name(Some(a)), Some("debug" | "release"))
            && (name(a.parent()) == Some("target")
                || name(a.parent().and_then(Path::parent)) == Some("target"))
    })
}

/// Branch and worktree of `cwd`, as recorded on writes: none outside git.
/// An error when git does not answer in a repository (#341): a write with
/// no branch is definitive.
pub(crate) fn location_of(cwd: &Path) -> Result<(Option<String>, Option<String>), git::Failed> {
    let Some(g) = git::read(cwd)? else {
        return Ok((None, None));
    };
    // With a detached HEAD, the branch the write belongs to (#184).
    let branch = git::write_branch(cwd, &g)?;
    Ok((Some(branch), Some(g.toplevel.display().to_string())))
}

/// Who writes from `dir`: no session yet, the branch and worktree of `dir`.
fn actor_in(dir: &Path) -> Result<Actor, git::Failed> {
    let (branch, worktree) = location_of(dir)?;
    Ok(Actor {
        session_id: None,
        agent: None,
        branch,
        worktree,
    })
}

fn run(cli: Cli, name: &str) -> Result<()> {
    let cwd = std::env::current_dir().context("reading the current directory")?;

    if let Command::Init {
        hooks,
        harnesses,
        keep_auto_memory,
    } = cli.command
    {
        // `--hooks` is Claude Code's; each harness once, in the order given.
        let mut set: Vec<Harness> = Vec::new();
        for h in hooks
            .then_some(Harness::ClaudeCode)
            .into_iter()
            .chain(harnesses)
        {
            if !set.contains(&h) {
                set.push(h);
            }
        }
        let claude = set.contains(&Harness::ClaudeCode);
        if keep_auto_memory && !claude {
            bail!(
                "--keep-auto-memory is about Claude Code's auto memory: it goes with --hooks or \
                 --harness claude"
            );
        }
        let explicit = cli.db.is_some();
        let path = match cli.db {
            Some(db) => db,
            None => location::default_path(&cwd)?,
        };
        if !explicit {
            refuse_second_database(&cwd, &path)?;
        }
        guard_migration(&path, explicit, None)?;
        let actor = actor_in(&cwd)?;
        // Read before anything is made: settings the hooks cannot go into
        // stop `init --hooks` with no database made (#375);
        // Codex's files too (#649).
        let settings = claude.then(|| LocalSettings::read(&cwd)).transpose()?;
        let codex = set
            .contains(&Harness::Codex)
            .then(|| codex::Setup::read(&cwd))
            .transpose()?;
        let opencode = set
            .contains(&Harness::OpenCode)
            .then(|| opencode::Setup::read(&cwd))
            .transpose()?;
        let kimi = set
            .contains(&Harness::Kimi)
            .then(|| kimi::Setup::read(&cwd))
            .transpose()?;
        let zcode = set
            .contains(&Harness::ZCode)
            .then(|| zcode::Setup::read(&cwd))
            .transpose()?;
        init(&path, &cwd, actor)?;
        // The hook before every shell command only when a rule needs it
        // (#202), but for Claude Code's, always installed (#688).
        let shell =
            || -> Result<bool> { Ok(Store::open_read_only(&path)?.has_command_triggers()?) };
        if let Some(settings) = settings {
            let root = settings.root.clone();
            // An explicit true in the file is respected: still loaded.
            let memory_off =
                !keep_auto_memory && settings.value.get("autoMemoryEnabled") != Some(&true.into());
            install_hooks(settings, !keep_auto_memory)?;
            // A note only: the hooks are in, whatever it finds.
            if memory_off
                && let Ok(Some(note)) = admin::memory_note(&Store::open_read_only(&path)?, &root)
            {
                outln!("{note}");
            }
        }
        if let Some(codex) = codex {
            codex.install(shell()?)?;
        }
        if let Some(opencode) = opencode {
            opencode.install(shell()?)?;
        }
        if let Some(kimi) = kimi {
            kimi.install()?;
        }
        if let Some(zcode) = zcode {
            zcode.install(shell()?)?;
        }
        // The harnesses whose hooks this nomd does not install yet: what
        // is left to the user (#648).
        for left in set.into_iter().filter_map(Harness::left_to_do) {
            outln!("{left}");
        }
        return Ok(());
    }

    // Its own database, built in memory: none of the project's.
    if let Command::Eval {
        judge,
        record,
        all,
        out,
    } = cli.command
    {
        return run_eval(judge.as_deref(), record.as_deref(), all, out.as_deref());
    }

    // The agent of a Claude Code session (#61) works in the database that
    // knows its session, as its hooks do: gone into a repository nested in
    // the project (a submodule, a clone in vendor/), it would find there
    // that one's database, or none (#455). Git is read in `dir`, the
    // worktree that database was found from. A database on the way that
    // cannot be read fails the command, naming it: it may be the
    // session's; so does a folder on the way that cannot be read, where it
    // may be. Anyone else: the nearest database (#196), or the error of
    // the folder that hides it.
    // The MCP server reads only its harness's variable (#655); a command,
    // every harness's: one started from another's shell has both.
    let sessions = match cli.command {
        Command::Mcp { harness } => harness.session_from_env().into_iter().collect(),
        _ => harness::sessions_from_env(),
    };
    let named: Vec<&str> = sessions.iter().map(String::as_str).collect();
    let hook::Place {
        db: path,
        dir,
        explicit,
    } = hook::locate(&cwd, cli.db, &named, true, None).map_err(|e| {
        if e.is::<hook::NoDatabase>() {
            anyhow!("no nomd database found here; run `nomd init`")
        } else {
            e
        }
    })?;
    let actor = actor_in(&dir)?;
    // Read-only: no migration, no session, nothing recorded.
    if let Command::Web { port } = cli.command {
        let store = Store::open_read_only(&path)
            .with_context(|| format!("opening {} read-only", path.display()))?;
        // The owner's answers are its one write (#591): through the
        // store, as this terminal, with no session.
        return web::serve(store, port, web::Writes { db: path, actor });
    }
    if let Command::Calibrate {
        send,
        model,
        samples,
        files,
    } = cli.command
    {
        let store = Store::open_read_only(&path)
            .with_context(|| format!("opening {} read-only", path.display()))?;
        return calibrate::run(&store, &model, samples, &files, send);
    }
    guard_migration(&path, explicit, None)?;
    let mut store =
        Store::open(&path, actor).with_context(|| format!("opening {}", path.display()))?;
    // Run by the agent of a Claude Code session: what it writes and reads
    // belongs to that session (handoff check, metrics). `context` only
    // previews and records nothing; the MCP server joins per call.
    if !matches!(
        cli.command,
        Command::Mcp { .. }
            | Command::Context { .. }
            | Command::SummarizeSession { .. }
            | Command::Upkeep { .. }
    ) && !sessions.is_empty()
    {
        // Of several, the one opened last is the inner harness's (#655);
        // with none open, the first named, as with one.
        if sessions.len() > 1
            && let Some(ext) = store.newest_open_among(&sessions)?
        {
            harness::work_in(ext);
        }
        let ext = harness::session_from_env().unwrap_or_default();
        // An OpenCode subagent's is its own id, not the session's: its start
        // recorded it as the origin of its calls (#651).
        if store.join_open_session(&ext)?.is_none()
            && let Some(origin) = store.call_origin(&ext)?
        {
            store.set_session(Some(origin.session));
            store.set_agent(origin.agent);
        }
        // Its conversation's compactions first (#449): what it reads and
        // gives goes by the conversation's current context window, even
        // when no hook of the session took them.
        hook::take_compactions(&path, &mut store, Some(&ext))?;
        // Its conversation (#525): a subagent's shell has the session's id,
        // not the subagent's. The hook before the shell command recorded
        // whose command runs this nomd; without that record (no hook on
        // shell commands, nomd started by a script), the main
        // conversation's, as before. A record it cannot delete (a lock, or
        // Codex's sandbox, where the database is read-only, #663) still
        // says whose it is; a failure to read it leaves the command to the
        // main conversation, not without its work.
        let args: Vec<String> = std::env::args_os()
            .skip(1)
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        match store.take_shell_call(&args) {
            Ok(Some(call)) => {
                store.set_agent(call.agent);
                // It may be another's, waiting to run the same words
                // (#720): items come whole.
                store.set_whole_items(call.ambiguous);
            }
            Ok(None) => {}
            Err(e) if codex::sandboxed(&e) => {}
            Err(e) => eprintln!("nomd: finding the conversation that runs this command: {e}"),
        }
    }

    if let Command::Mcp { harness } = cli.command {
        let root = location::root(&dir, (!explicit).then_some(path.as_path()));
        return mcp::serve(store, path, dir, root, harness);
    }
    // In a session, the command goes into its log (#499), with what it
    // failed with; the time and the last event before it, so it comes
    // before what it did.
    let mark = match store.actor().session_id {
        Some(_) => Some(store.call_mark()?),
        None => None,
    };
    let result = dispatch(cli.command, &mut store, &path, explicit, &dir, &cwd);
    if let Some(mark) = mark {
        let error = result.as_ref().err().map(|e| format!("{e:#}"));
        let args = command_line();
        let mut call = NewCall::new(CallVia::Cli, name);
        call.args = Some(&args);
        call.error = error.as_deref();
        // Not in Codex's sandbox, where the database is read-only (#663):
        // a read goes on without its log, and a write's error says why.
        if let Err(e) = store.log_call(&mark, &call)
            && !codex::sandboxed(&e)
        {
            eprintln!("nomd: recording the command in the session's log: {e}");
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cargo_target_directories_are_development_builds() {
        let dev = [
            "/w/nomd/target/debug/nomd",
            "/w/nomd/target/release/nomd",
            "/w/nomd/target/x86_64-pc-windows-msvc/release/nomd.exe",
            "/w/nomd/target/debug/deps/nomd-1234",
        ];
        for p in dev {
            assert!(in_cargo_target(Path::new(p)), "{p}");
        }
        let installed = [
            "/home/u/.cargo/bin/nomd",
            "/usr/local/bin/nomd",
            "/w/release/nomd",
            "/w/debug/nomd",
        ];
        for p in installed {
            assert!(!in_cargo_target(Path::new(p)), "{p}");
        }
    }
}

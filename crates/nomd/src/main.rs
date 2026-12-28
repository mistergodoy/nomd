//! `nomd`: one binary with four roles: the command-line interface, the MCP
//! server (`nomd mcp`), the hooks of the agent's harness (`nomd hook`) and
//! the local web page (`nomd web`).
//!
//! The command line is in `cli`, what each command does in `commands`, and the
//! setup of a project in `init`. Here is what the roles share: the database a
//! command works in, the one that knows the session that runs it
//! (`hook::locate`, #455); that session joined, so that what the command reads
//! and writes is its conversation's (#61, #525), and the command in its log
//! (#499); how times are shown ([`local_time`]); and the refusal of a
//! development build to migrate a database it found by itself
//! ([`guard_migration`]); and the version that opened the database, for an older
//! MCP server still running to tell ([`record_version`], #909).

// A command writes its output with `out!`/`outln!` (#376, see `output`).
#![warn(clippy::print_stdout)]

mod background;
mod calibrate;
mod changes;
mod claude;
mod cli;
mod codex;
mod commands;
mod config_file;
mod eval;
mod exclude;
#[cfg(test)]
#[path = "../tests/common/fake_api.rs"]
mod fake_api;
mod harness;
mod hook;
mod http_client;
mod init;
mod js_regex;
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
mod shell_hook;
mod similar;
mod skill;
mod summary;
mod topic_judge;
mod upkeep;
mod usage;
mod via;
mod watch;
mod web;
mod zcode;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, anyhow, bail};
use chrono::{DateTime, Local};
use nomd_core::session_log::{CallVia, NewCall};
use nomd_core::{Actor, Store, git, render};

use cli::{Cli, Command, parse, refused};
use commands::{command_line, dispatch, words};

/// Stack for the command's thread. The main thread of Windows has 1 MiB, which
/// the frames of a debug build, with every command and its arguments in them,
/// came to overflow (#215).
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
        render::set_time_format(local_time);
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

/// `2026-12-05T21:04:00Z` → `2026-12-05 18:04` in the local time zone.
fn local_time(t: &str) -> String {
    DateTime::parse_from_rfc3339(t).map_or_else(
        |_| t.to_owned(),
        |d| d.with_timezone(&Local).format("%Y-%m-%d %H:%M").to_string(),
    )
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
    let Some(found) = nomd_core::db::pending_migration(path, until)
        .with_context(|| format!("reading the schema version of {}", path.display()))?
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

/// This nomd's version.
pub(crate) const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Notes in the database that this nomd opened it, so that an MCP server of
/// an older one, still running, tells its conversations (#909). Not a
/// development build, which is not the nomd installed (#165). A failure (a
/// lock, Codex's sandbox) is left to the next open.
pub(crate) fn record_version(store: &mut Store) {
    if dev_build().is_none() {
        let _ = store.record_nomd(VERSION);
    }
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

/// Branch and worktree of `dir`, as recorded on writes: none outside git.
/// An error when git does not answer in a repository (#341): a write with
/// no branch is definitive.
pub(crate) fn location_of(dir: &Path) -> Result<(Option<String>, Option<String>), git::Failed> {
    let Some(g) = git::read(dir)? else {
        return Ok((None, None));
    };
    // With a detached HEAD, the branch the write belongs to (#184).
    let branch = git::write_branch(dir, &g)?;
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
        return init::run(&cwd, cli.db, hooks, harnesses, keep_auto_memory);
    }

    // Its own database, built in memory: none of the project's.
    if let Command::Eval {
        judge,
        record,
        all,
        out,
    } = cli.command
    {
        return eval::run(judge.as_deref(), record.as_deref(), all, out.as_deref());
    }

    // The agent of a harness's session (#61, #644) works in the database that
    // knows its session, as its hooks do: gone into a repository nested in the
    // project (a submodule, a clone in vendor/), it would find there that
    // one's database, or none (#455). Git is read in `dir`, the worktree that
    // database was found from. A database on the way that cannot be read fails
    // the command, naming it: it may be the session's; so does a folder on the
    // way that cannot be read, where it may be. Anyone else: the nearest
    // database (#196), or the error of the folder that hides it. The MCP
    // server reads only its harness's variable (#655); a command, every
    // harness's: one started from another's shell has both.
    let sessions = match cli.command {
        Command::Mcp { harness } => harness.session_from_env().into_iter().collect(),
        _ => harness::sessions_from_env(),
    };
    let named: Vec<&str> = sessions.iter().map(String::as_str).collect();
    let place = hook::locate(&cwd, cli.db, &named, true, None).map_err(|e| {
        if e.is::<hook::NoDatabase>() {
            anyhow!("no nomd database found here; run `nomd init`")
        } else {
            e
        }
    })?;
    let actor = actor_in(&place.dir)?;
    // Read-only: no migration, no session, nothing recorded.
    if let Command::Web { port } = cli.command {
        let store = open_read_only(&place.db)?;
        // What its forms write (the owner's answers, #591; an item, #667; a
        // rule, #717) goes through the store, as this terminal, with no
        // session.
        let writes = web::Writes {
            db: place.db,
            actor,
        };
        return web::serve(store, port, writes);
    }
    if let Command::Calibrate {
        send,
        model,
        samples,
        files,
    } = cli.command
    {
        let store = open_read_only(&place.db)?;
        return calibrate::run(&store, &model, samples, &files, send);
    }
    guard_migration(&place.db, place.explicit, None)?;
    let mut store =
        Store::open(&place.db, actor).with_context(|| format!("opening {}", place.db.display()))?;
    record_version(&mut store);
    // `context` only previews and records nothing; the MCP server joins per
    // call.
    let joins = !matches!(
        cli.command,
        Command::Mcp { .. }
            | Command::Context { .. }
            | Command::SummarizeSession { .. }
            | Command::Upkeep { .. }
    );
    if joins && !sessions.is_empty() {
        join_session(&mut store, &place.db, &sessions)?;
    }
    if let Command::Mcp { harness } = cli.command {
        let root = place.root();
        return mcp::serve(store, place.db, place.dir, root, harness);
    }
    logged(&mut store, name, |store| {
        dispatch(cli.command, store, &place, &cwd)
    })
}

/// The database at `db`, with no migration and nothing recorded.
fn open_read_only(db: &Path) -> Result<Store> {
    Store::open_read_only(db).with_context(|| format!("opening {} read-only", db.display()))
}

/// Joins the session whose agent runs this command: what the command writes
/// and reads belongs to it (handoff check, metrics). `sessions` are those the
/// environment names ([`harness::sessions_from_env`]), one or more.
fn join_session(store: &mut Store, db: &Path, sessions: &[String]) -> Result<()> {
    // Of several, the one opened last is the inner harness's (#655); with none
    // open, the first named, as with one.
    if sessions.len() > 1
        && let Some(ext) = store.newest_open_among(sessions)?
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
    // Its conversation's compactions first (#449): what it reads and gives
    // goes by the conversation's current context window, even when no hook of
    // the session took them.
    hook::take_compactions(db, store, Some(&ext))?;
    // Its conversation (#525): a subagent's shell has the session's id, not
    // the subagent's. The hook before the shell command recorded whose command
    // runs this nomd; without that record (no hook on shell commands, nomd
    // started by a script), the main conversation's, as before. A record it
    // cannot delete (a lock, or Codex's sandbox, where the database is
    // read-only, #663) still says whose it is; a failure to read it leaves the
    // command to the main conversation, not without its work.
    match store.take_shell_call(&words()) {
        Ok(Some(call)) => {
            store.set_agent(call.agent);
            // It may be another's, waiting to run the same words: items come
            // whole (#720) and do not count as given to it (#819).
            store.set_guessed(call.ambiguous);
        }
        Ok(None) => {}
        Err(e) if codex::sandboxed(&e) => {}
        Err(e) => eprintln!("nomd: finding the conversation that runs this command: {e}"),
    }
    Ok(())
}

/// Does the `work` of the command `name`. In a session, the command goes into
/// its log (#499), with what it failed with; the time and the last event are
/// of before it, so it comes before what it did.
fn logged(
    store: &mut Store,
    name: &str,
    work: impl FnOnce(&mut Store) -> Result<()>,
) -> Result<()> {
    let mark = match store.actor().session_id {
        Some(_) => Some(store.call_mark()?),
        None => None,
    };
    let result = work(store);
    if let Some(mark) = mark {
        let error = result.as_ref().err().map(|e| format!("{e:#}"));
        let args = command_line();
        let mut call = NewCall::new(CallVia::Cli, name);
        call.args = Some(&args);
        call.error = error.as_deref();
        // Not in Codex's sandbox, where the database is read-only (#663): a
        // read goes on without its log, and a write's error says why.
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

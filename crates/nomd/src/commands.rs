//! What each command does on the database: [`dispatch`] gives it to its function,
//! in a file per subject, the ones of the MCP server's tools (`items`, `work`,
//! `reading`, `rules`, `topics`, `project`, `archive`), or in `similar` and
//! `context`, for `nomd similar` and `nomd context`. What a change to an item does
//! and says as the server's is in `changes.rs`, and the maintenance of the
//! database in `admin.rs`.

use std::path::Path;

use anyhow::{Context, Result, bail};
use nomd_core::render::History;
use nomd_core::{Store, location, mdarchive};

use crate::cli::{BranchCommand, Command};
use crate::output::outln;
use crate::{admin, codex, round, summary, upkeep, watch};

mod archive;
mod context;
mod items;
mod project;
mod reading;
mod rules;
mod similar;
mod topics;
mod work;

/// The text of a file given for a body (`--body-file`): UTF-8, or UTF-16
/// with its byte order mark, which the `>` of Windows PowerShell 5.1
/// writes; the mark taken off and CRLF read as LF, as a body typed in
/// would come. What does not read whole is refused, never recorded with
/// letters lost (as `import-md` does, #351), and so is a file with no text.
pub(crate) fn text_file(path: &Path) -> Result<String> {
    let raw = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    let mdarchive::Text { text, lost } = mdarchive::decode(&raw);
    if let Some(why) = lost {
        bail!("{}: {why}; save it as UTF-8", path.display());
    }
    if text.trim().is_empty() {
        bail!("{} has no text", path.display());
    }
    Ok(text.replace("\r\n", "\n"))
}

/// The command line after `nomd`, as the session's log keeps it.
pub(super) fn command_line() -> String {
    std::env::args()
        .skip(1)
        .map(|a| {
            if a.is_empty() || a.contains(char::is_whitespace) {
                format!("\"{a}\"")
            } else {
                a
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// What a command that only reads records of itself in the session: not in Codex's
/// sandbox, where the database is read-only (#663), and what was shown stays shown.
fn recorded<T>(result: nomd_core::Result<T>) -> Result<()> {
    match result {
        Err(e) if !codex::sandboxed(&e) => Err(e.into()),
        _ => Ok(()),
    }
}

/// Runs a command other than init, hook, web, mcp, eval and calibrate, on the
/// database at `path`. Git and the project's files are read in `dir`, the
/// worktree the database was found from ([`hook::locate`](crate::hook::locate),
/// #455), or given with `--db` (`explicit`); the paths the command line gives are
/// from `cwd`, and recorded from the project's root ([`location::root`]).
pub(super) fn dispatch(
    command: Command,
    store: &mut Store,
    path: &Path,
    explicit: bool,
    dir: &Path,
    cwd: &Path,
) -> Result<()> {
    // Asked only by the commands that need it: it runs git.
    let root = || location::root(dir, (!explicit).then_some(path));
    match command {
        Command::Init { .. }
        | Command::Hook { .. }
        | Command::Web { .. }
        | Command::Mcp { .. }
        | Command::Eval { .. }
        | Command::Calibrate { .. } => {
            unreachable!()
        }
        Command::SummarizeSession { id } => outln!("{}", summary::run(store, path, id)?),
        Command::Upkeep { repo } => {
            upkeep::run(store, &repo, true)?;
            summary::spawn(path, &store.sessions_to_summarize()?);
        }
        Command::Context {
            prompt,
            claim,
            budget,
            judge,
        } => match claim {
            Some(id) => context::of_claim(store, id, judge.as_deref())?,
            None => context::of_message(store, prompt.as_deref(), budget, judge.as_deref(), dir)?,
        },
        Command::Add(args) => items::add(store, args, &root(), cwd)?,
        Command::Update(args) => items::update(store, args, &root(), cwd)?,
        Command::Tag { id, add, remove } => items::tag(store, id, add, remove)?,
        Command::File { id, add, remove } => items::file(store, id, add, remove, &root(), cwd)?,
        Command::Due {
            id,
            date,
            every,
            clear,
            reviewed,
        } => items::due(store, id, date, every, clear, reviewed)?,
        Command::Status(args) => items::status(store, args)?,
        Command::Link { src, kind, dst } => {
            store.link(src, kind, dst)?;
            outln!("#{src} {kind} #{dst}");
        }
        Command::Unlink { src, kind, dst } => {
            store.unlink(src, kind, dst)?;
            outln!("removed #{src} {kind} #{dst}");
        }
        Command::Attach { id, file } => items::attach(store, id, &file)?,
        Command::Start {
            id,
            review,
            tags,
            all_tags,
            all_topics,
        } => work::start(store, id, review, &tags, all_tags, all_topics)?,
        Command::Release { id } => {
            store.release(id, None)?;
            outln!("#{id} released");
        }
        Command::Answer {
            id,
            choice,
            text,
            release,
            start,
        } => work::answer(store, id, choice, text, release, start)?,
        Command::Review { action } => work::review(store, action)?,
        Command::Round { command } => round::run(store, command, root)?,
        Command::Watch {
            item,
            topics,
            since,
        } => match item {
            Some(id) => watch::item(store, id)?,
            None => watch::topics(store, &topics, since)?,
        },
        Command::Ls {
            status,
            kind,
            tags,
            all_tags,
            all,
        } => reading::list(store, status, kind, tags, all_tags, all)?,
        Command::Todo {
            count,
            limit,
            tags,
            all_tags,
            all_topics,
        } => reading::todo(store, count.or(limit), &tags, all_tags, all_topics)?,
        Command::Show {
            id,
            history,
            full_history,
            full,
        } => reading::show(store, id, History::from_flags(history, full_history), full)?,
        Command::Search {
            query,
            limit,
            tags,
            all_tags,
        } => reading::search(store, &query, limit, &tags, all_tags)?,
        Command::Citations { id, limit } => reading::citations(store, id, limit)?,
        Command::Similar {
            id,
            kind,
            title,
            body,
            rule,
        } => similar::run(store, id, kind, title, body, rule)?,
        Command::Rule { command } => rules::run(store, command, path, root)?,
        Command::Topic { command } => topics::run(store, command)?,
        Command::Focus { topics, clear } => topics::focus(store, &topics, clear)?,
        Command::Brief { set, file, clear } => project::brief(store, set, file, clear)?,
        Command::Objective { set, file, clear } => project::objective(store, set, file, clear)?,
        Command::Handoff {
            summary,
            next,
            close,
        } => project::handoff(store, summary, next, close)?,
        Command::Md { command } => archive::run(store, command, &root())?,
        Command::ImportMd { paths, apply } => admin::import_md(store, &root(), cwd, &paths, apply)?,
        Command::Reindex => {
            store.reindex()?;
            outln!("search index rebuilt");
        }
        Command::Verify { fix, quick } => admin::verify(store, dir, fix, quick)?,
        Command::Branch { command } => match command {
            BranchCommand::Ls => admin::branches(store, dir)?,
            BranchCommand::Merged { name } => {
                store.merge_branch(&name)?;
                outln!("{name}: merged; its writes are definitive");
            }
            BranchCommand::Discard { name, yes } => admin::discard(store, &name, yes)?,
            BranchCommand::Base { name } => admin::base(store, dir, name.as_deref())?,
        },
        Command::Backup { list, keep } => admin::backup(store, list, keep)?,
        Command::Export { out } => admin::export(store, out.as_deref())?,
        Command::Stats { limit, baseline } => admin::stats(store, limit, &baseline)?,
    }
    Ok(())
}

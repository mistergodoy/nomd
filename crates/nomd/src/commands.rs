//! What each command does on the database: [`dispatch`] gives it to its
//! function, in a file per subject: the ones of the MCP server's tools
//! (`items`, `work`, `reading`, `rules`, `topics`, `project`, `archive`), and
//! the command line's own, `workflows`, `similar`, `context`, `import`, `stats`, `branches`
//! and `database`. What a change to an item does and says as the server's is
//! in `changes.rs`.

use std::io::{IsTerminal as _, Read as _};
use std::path::Path;

use anyhow::{Context, Result, bail};
use nomd_core::Store;
use nomd_core::encoding::{Text, decode};
use nomd_core::render::History;

use crate::cli::Command;
use crate::hook::Place;
use crate::output::outln;
use crate::{changes, codex, round, summary, upkeep, watch};

mod archive;
mod branches;
mod context;
mod database;
mod import;
mod items;
mod project;
mod reading;
mod rules;
mod similar;
mod stats;
mod topics;
mod work;
mod workflows;

/// The text of a file: UTF-8, or UTF-16 with its byte order mark, which the
/// `>` of Windows PowerShell 5.1 writes; the mark taken off. What does not
/// read whole is refused, never recorded with letters lost (#351).
pub(crate) fn read_whole(path: &Path) -> Result<String> {
    let raw = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    let Text { text, lost } = decode(&raw);
    if let Some(why) = lost {
        bail!("{}: {why}; save it as UTF-8", path.display());
    }
    Ok(text)
}

/// The text of a file given to be recorded (`--body-file`, `brief --file`), read whole
/// ([`read_whole`]) and CRLF as LF, as a body typed in would come. One with no
/// text is refused.
pub(crate) fn text_file(path: &Path) -> Result<String> {
    let text = read_whole(path)?;
    if text.trim().is_empty() {
        bail!("{} has no text", path.display());
    }
    Ok(text.replace("\r\n", "\n"))
}

/// The JSON of `what` a command takes: from the file `input` ([`text_file`]),
/// or the standard input, in UTF-8 or in UTF-16 with its byte order mark,
/// which Windows PowerShell 5.1 writes.
pub(crate) fn json_text(input: Option<&Path>, what: &str) -> Result<String> {
    if let Some(path) = input {
        let text = text_file(path)?;
        return Ok(text.trim_start_matches('\u{feff}').to_owned());
    }
    // A terminal would wait for what no one types.
    if std::io::stdin().is_terminal() {
        bail!("give {what} as JSON on the standard input, or in a file with --input");
    }
    let mut raw = Vec::new();
    std::io::stdin()
        .read_to_end(&mut raw)
        .with_context(|| format!("reading {what} from the standard input"))?;
    let Text { text, lost } = decode(&raw);
    if let Some(why) = lost {
        bail!("the standard input: {why}; send it as UTF-8");
    }
    if text.trim().is_empty() {
        bail!(
            "nothing on the standard input: give {what} as JSON there, or in a file with --input"
        );
    }
    let text = text.replace("\r\n", "\n");
    Ok(text.trim_start_matches('\u{feff}').to_owned())
}

/// The words of the command line after `nomd`. One that is not Unicode, which
/// a path may be, comes with U+FFFD in place of what is not: `std::env::args`
/// would panic on it (#836).
pub(super) fn words() -> Vec<String> {
    std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect()
}

/// The command line after `nomd`, as the session's log keeps it.
pub(super) fn command_line() -> String {
    words()
        .into_iter()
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

/// What a command that only reads records of itself in the session: not in
/// Codex's sandbox, where the database is read-only (#663), and what was shown
/// stays shown.
fn recorded<T>(result: nomd_core::Result<T>) -> Result<()> {
    match result {
        Err(e) if !codex::sandboxed(&e) => Err(e.into()),
        _ => Ok(()),
    }
}

/// Runs a command other than init, hook, web, mcp, eval and calibrate, on the
/// database of `place`, where git and the project's files are read (#455). The
/// paths the command line gives are from `cwd`, and recorded from the
/// project's root ([`Place::root`]).
pub(super) fn dispatch(
    command: Command,
    store: &mut Store,
    place: &Place,
    cwd: &Path,
) -> Result<()> {
    let Place { db, dir, .. } = place;
    // Asked only by the commands that need it.
    let root = || place.root();
    match command {
        Command::Init { .. }
        | Command::Hook { .. }
        | Command::Web { .. }
        | Command::Mcp { .. }
        | Command::Eval { .. }
        | Command::Calibrate { .. } => {
            unreachable!()
        }
        Command::SummarizeSession { id } => outln!("{}", summary::run(store, db, id)?),
        Command::Upkeep { repo } => {
            upkeep::run(store, &repo, true)?;
            summary::spawn(db, &store.sessions_to_summarize()?);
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
        Command::Plan { input } => items::plan(store, input.as_deref(), &root(), cwd)?,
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
        Command::Archive { id, undo } => outln!("{}", changes::archive_item(store, id, undo)?),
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
        Command::Rule { command } => rules::run(store, command, db, root)?,
        Command::Topic { command } => topics::run(store, command)?,
        Command::Focus { topics, clear } => topics::focus(store, &topics, clear)?,
        Command::Name { name, clear } => project::name(store, name, clear)?,
        Command::Brief { set, file, clear } => project::brief(store, set, file, clear)?,
        Command::Objective { set, file, clear } => project::objective(store, set, file, clear)?,
        Command::Workflow { command } => workflows::run(store, command)?,
        Command::Handoff {
            summary,
            next,
            close,
        } => project::handoff(store, summary, next, close)?,
        Command::Md { command } => archive::run(store, command, &root())?,
        Command::ImportMd { paths, apply } => import::run(store, &root(), cwd, &paths, apply)?,
        Command::Reindex => {
            store.reindex()?;
            outln!("search index rebuilt");
        }
        Command::Verify { fix, quick } => database::verify(store, dir, fix, quick)?,
        Command::Branch { command } => branches::run(store, command, dir)?,
        Command::Backup { list, keep } => database::backup(store, list, keep)?,
        Command::Export { out } => database::export(store, out.as_deref())?,
        Command::Stats { limit, baseline } => stats::run(store, limit, &baseline)?,
    }
    Ok(())
}

//! `nomd`: command-line interface.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use nomd_core::{
    Actor, Item, ItemFilter, Kind, LinkKind, NewItem, RefKind, Status, Store, git, location,
};

#[derive(Parser)]
#[command(
    name = "nomd",
    version,
    about = "Work tracking for AI coding agents, in SQLite instead of markdown"
)]
struct Cli {
    /// Database file. Default: <git-common-dir>/nomd/state.db, or .nomd/state.db outside git.
    #[arg(long, env = "NOMD_DB", global = true)]
    db: Option<PathBuf>,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Create the database (shared by every worktree of the repository).
    Init,
    /// Create an item.
    Add {
        title: String,
        /// task, debt, decision, note or bug.
        #[arg(short, long, default_value = "task")]
        kind: Kind,
        /// 0 (highest) to 4.
        #[arg(short, long, default_value_t = 2, value_parser = clap::value_parser!(u8).range(0..=4))]
        priority: u8,
        #[arg(short, long)]
        body: Option<String>,
        #[arg(long)]
        parent: Option<i64>,
        /// File the item is about (repeatable).
        #[arg(long = "file")]
        files: Vec<String>,
        /// Tag (repeatable).
        #[arg(long = "tag")]
        tags: Vec<String>,
        /// Keep the item even if its branch is discarded.
        #[arg(long)]
        permanent: bool,
    },
    /// List items (default: not closed, not archived).
    Ls {
        /// Filter by status (repeatable): open, in_progress, blocked, done, discarded.
        #[arg(short, long)]
        status: Vec<Status>,
        /// Filter by kind (repeatable).
        #[arg(short, long)]
        kind: Vec<Kind>,
        #[arg(long)]
        tag: Option<String>,
        /// Every status, archived included.
        #[arg(long, conflicts_with = "status")]
        all: bool,
    },
    /// What can be done now: no open blocker, no open child.
    Ready,
    /// Show an item with its links, references, tags and history.
    Show { id: i64 },
    /// Change an item's status.
    Status {
        id: i64,
        status: Status,
        /// Required for `blocked`: what the item is waiting on.
        #[arg(long)]
        reason: Option<String>,
    },
    /// Link two items: `nomd link 3 blocks 5`.
    Link { src: i64, kind: LinkKind, dst: i64 },
    /// Remove a link: `nomd unlink 3 blocks 5`.
    Unlink { src: i64, kind: LinkKind, dst: i64 },
    /// Rebuild the search index (normally automatic).
    Reindex,
    /// Full-text search over titles and bodies.
    ///
    /// Words are matched by stem, ignoring accents ("sessões" finds "sessao").
    /// `word*` searches by prefix; "quoted phrases" must appear in order.
    Search {
        #[arg(required = true)]
        query: Vec<String>,
        #[arg(short, long, default_value_t = 20)]
        limit: usize,
    },
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("nomd: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<()> {
    let cwd = std::env::current_dir().context("reading the current directory")?;
    let git = git::info(&cwd);
    let actor = Actor {
        session_id: None,
        branch: git.as_ref().and_then(|g| g.branch.clone()),
        worktree: git.as_ref().map(|g| g.toplevel.display().to_string()),
    };

    if let Command::Init = cli.command {
        let path = cli.db.unwrap_or_else(|| location::default_path(&cwd));
        return init(&path, &cwd, actor);
    }

    let path = match cli.db {
        Some(p) if p.is_file() => p,
        Some(p) => bail!("{} does not exist; run `nomd init`", p.display()),
        None => location::find(&cwd).context("no nomd database found here; run `nomd init`")?,
    };
    let mut store =
        Store::open(&path, actor).with_context(|| format!("opening {}", path.display()))?;

    match cli.command {
        Command::Init => unreachable!(),
        Command::Add {
            title,
            kind,
            priority,
            body,
            parent,
            files,
            tags,
            permanent,
        } => {
            let mut new = NewItem::new(kind, title);
            new.priority = priority;
            new.body = body;
            new.parent_id = parent;
            new.permanent = permanent;
            new.refs = files.into_iter().map(|f| (RefKind::File, f)).collect();
            new.tags = tags;
            let id = store.create_item(new)?;
            println!("created #{id}");
        }
        Command::Ls {
            status,
            kind,
            tag,
            all,
        } => {
            let filter = ItemFilter {
                statuses: if all { Status::ALL.to_vec() } else { status },
                kinds: kind,
                tag,
                include_archived: all,
            };
            print_items(&store.list_items(&filter)?);
        }
        Command::Ready => print_items(&store.ready()?),
        Command::Show { id } => print!("{}", render_detail(&store, id)?),
        Command::Status { id, status, reason } => {
            store.set_status(id, status, reason.as_deref())?;
            println!("#{id} -> {status}");
        }
        Command::Link { src, kind, dst } => {
            store.link(src, kind, dst)?;
            println!("#{src} {kind} #{dst}");
        }
        Command::Unlink { src, kind, dst } => {
            store.unlink(src, kind, dst)?;
            println!("removed #{src} {kind} #{dst}");
        }
        Command::Reindex => {
            store.reindex()?;
            println!("search index rebuilt");
        }
        Command::Search { query, limit } => {
            let hits = store.search(&query.join(" "), limit)?;
            if hits.is_empty() {
                println!("(no matches)");
            }
            for h in hits {
                println!("{}", item_line(&h.item));
            }
        }
    }
    Ok(())
}

fn init(path: &Path, cwd: &Path, actor: Actor) -> Result<()> {
    let existed = path.is_file();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    let mut store =
        Store::open(path, actor).with_context(|| format!("opening {}", path.display()))?;
    if store.base_branch().is_none()
        && let Some(base) = git::default_branch(cwd)
    {
        store.set_base_branch(&base)?;
    }
    let verb = if existed {
        "already initialized"
    } else {
        "initialized"
    };
    println!("{verb}: {}", path.display());
    if let Some(base) = store.base_branch() {
        println!("base branch: {base}");
    }
    Ok(())
}

fn item_line(i: &Item) -> String {
    let mut line = format!(
        "#{:<4} P{} {:<8} {:<11} {}",
        i.id, i.priority, i.kind, i.status, i.title
    );
    if let Some(r) = &i.blocked_reason {
        let _ = write!(line, "  (waiting: {r})");
    }
    if let Some(c) = &i.claimed_by {
        let _ = write!(line, "  [claimed by {c}]");
    }
    if i.archived {
        line.push_str("  [archived]");
    }
    line
}

fn print_items(items: &[Item]) {
    if items.is_empty() {
        println!("(nothing)");
    }
    for i in items {
        println!("{}", item_line(i));
    }
}

fn render_detail(store: &Store, id: i64) -> Result<String> {
    let d = store.show(id)?;
    let i = &d.item;
    let mut out = String::new();
    writeln!(out, "#{} {}", i.id, i.title)?;
    writeln!(
        out,
        "kind: {}   status: {}   priority: P{}",
        i.kind, i.status, i.priority
    )?;
    if let Some(r) = &i.blocked_reason {
        writeln!(out, "waiting on: {r}")?;
    }
    if let Some(p) = i.parent_id {
        writeln!(out, "parent: #{p}")?;
    }
    if let Some(c) = &i.claimed_by {
        writeln!(
            out,
            "claimed by: {c} since {}",
            i.claimed_at.as_deref().unwrap_or("?")
        )?;
    }
    if let Some(b) = &i.origin_branch {
        writeln!(out, "created on branch: {b}")?;
    }
    if i.permanent {
        writeln!(out, "permanent: kept if its branch is discarded")?;
    }
    writeln!(out, "created: {}   updated: {}", i.created_at, i.updated_at)?;
    if let Some(c) = &i.closed_at {
        writeln!(
            out,
            "closed: {c}{}",
            if i.archived { " (archived)" } else { "" }
        )?;
    }
    if !d.tags.is_empty() {
        writeln!(out, "tags: {}", d.tags.join(", "))?;
    }
    if let Some(body) = &i.body {
        writeln!(out, "\n{body}")?;
    }
    if !d.children.is_empty() {
        writeln!(out, "\nchildren:")?;
        for c in &d.children {
            writeln!(out, "  {}", item_line(c))?;
        }
    }
    if !d.links.is_empty() {
        writeln!(out, "\nlinks:")?;
        for l in &d.links {
            let (a, b) = if l.outgoing {
                ("this".to_owned(), format!("#{}", l.other_id))
            } else {
                (format!("#{}", l.other_id), "this".to_owned())
            };
            writeln!(
                out,
                "  {a} {} {b}: {} ({})",
                l.kind, l.other_title, l.other_status
            )?;
        }
    }
    if !d.refs.is_empty() {
        writeln!(out, "\nreferences:")?;
        for (k, v) in &d.refs {
            writeln!(out, "  {k}: {v}")?;
        }
    }
    writeln!(out, "\nhistory:")?;
    for e in &d.events {
        let what = match (&e.field, e.target_type.as_str()) {
            (Some(f), _) => format!(
                "{f}: {} -> {}",
                e.old_value.as_deref().unwrap_or("-"),
                e.new_value.as_deref().unwrap_or("-")
            ),
            (None, "item") => e.action.clone(),
            (None, t) => format!("{} {t} {}", e.action, e.target_id),
        };
        let branch = e
            .branch
            .as_deref()
            .map(|b| format!(" [{b}]"))
            .unwrap_or_default();
        writeln!(out, "  {}{branch}  {what}", e.at)?;
    }
    Ok(out)
}

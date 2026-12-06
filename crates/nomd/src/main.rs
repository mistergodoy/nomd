//! `nomd`: command-line interface and MCP server.

mod mcp;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use nomd_core::{
    Actor, ItemFilter, Kind, LinkKind, NewItem, RefKind, Status, Store, git, location, render,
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
    /// Rules for the agent (what CLAUDE.md used to hold).
    Rule {
        #[command(subcommand)]
        command: RuleCommand,
    },
    /// Show the latest session handoff (summary and next step).
    Handoff,
    /// Run the MCP server on stdio (for `claude mcp add nomd -- nomd mcp`).
    Mcp,
}

#[derive(Subcommand)]
enum RuleCommand {
    /// Add a rule.
    Add {
        text: String,
        /// `project`, `global` or a path glob such as `src/parser/**`.
        #[arg(short, long, default_value = "project")]
        scope: String,
        /// Inject at the start of every session.
        #[arg(long)]
        always: bool,
    },
    /// List rules.
    Ls {
        /// Include deactivated rules.
        #[arg(long)]
        all: bool,
    },
    /// Deactivate a rule (rules are never deleted).
    Off { id: i64 },
    /// Reactivate a rule.
    On { id: i64 },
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

/// Branch and worktree of `cwd`, as recorded on writes.
pub(crate) fn location_of(cwd: &Path) -> (Option<String>, Option<String>) {
    let git = git::info(cwd);
    (
        git.as_ref().and_then(|g| g.branch.clone()),
        git.as_ref().map(|g| g.toplevel.display().to_string()),
    )
}

fn run(cli: Cli) -> Result<()> {
    let cwd = std::env::current_dir().context("reading the current directory")?;
    let (branch, worktree) = location_of(&cwd);
    let actor = Actor {
        session_id: None,
        branch,
        worktree,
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
        Command::Mcp => return mcp::serve(store, cwd),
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
            print!("{}", render::item_list(&store.list_items(&filter)?));
        }
        Command::Ready => print!("{}", render::item_list(&store.ready()?)),
        Command::Show { id } => print!("{}", render::detail(&store.show(id)?)),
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
                println!("{}", render::item_line(&h.item));
            }
        }
        Command::Rule { command } => match command {
            RuleCommand::Add {
                text,
                scope,
                always,
            } => {
                let id = store.create_rule(&scope, &text, always)?;
                println!("created rule R{id}");
            }
            RuleCommand::Ls { all } => print!("{}", render::rule_list(&store.list_rules(all)?)),
            RuleCommand::Off { id } => {
                store.set_rule_active(id, false)?;
                println!("R{id} deactivated");
            }
            RuleCommand::On { id } => {
                store.set_rule_active(id, true)?;
                println!("R{id} activated");
            }
        },
        Command::Handoff => match store.last_handoff()? {
            Some(s) => print!("{}", render::handoff(&s)),
            None => println!("(no handoff recorded yet)"),
        },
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

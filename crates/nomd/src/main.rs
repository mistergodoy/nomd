//! `nomd`: one binary with four roles: the command-line interface, the MCP
//! server (`nomd mcp`), the hooks of the agent's harness (`nomd hook`) and
//! the local web page (`nomd web`).
//!
//! Here are the command line and its dispatch to the modules, and what the
//! roles share: how times are shown ([`main_on_big_stack`]) and the refusal
//! of a development build to migrate a database it found by itself
//! ([`guard_migration`]).

// A command writes its output with `out!`/`outln!` (#376, see `output`).
#![warn(clippy::print_stdout)]

mod admin;
mod calibrate;
mod codex;
mod eval;
mod harness;
mod hook;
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
use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};
use nomd_core::import::file_ref;
use nomd_core::session_log::{CallVia, NewCall};
use nomd_core::{
    Actor, ItemFilter, ItemPatch, Kind, LinkKind, NewItem, RefKind, Status, Store, git, location,
    mdarchive, mdrefs, render,
};

use harness::Harness;
use output::{out, outln};
use similar::Via;

#[derive(Parser)]
#[command(
    name = "nomd",
    version,
    about = "Context manager for AI coding agents: project memory in SQLite, selected per message"
)]
struct Cli {
    /// Database file. Default: `<git-common-dir>/nomd/state.db`, or `.nomd/state.db` outside git.
    #[arg(long, env = DB_ENV, global = true)]
    db: Option<PathBuf>,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Create the database (shared by every worktree of the repository).
    #[command(group(
        clap::ArgGroup::new("claude_hooks")
            .args(["hooks", "harnesses"])
            .multiple(true)
    ))]
    Init {
        /// Also install the Claude Code hooks in .claude/settings.local.json
        /// of this worktree (as `--harness claude`).
        #[arg(long)]
        hooks: bool,
        /// Set nomd up for this agent harness too (repeatable): `claude`
        /// installs the Claude Code hooks, as --hooks; `codex` the hooks and
        /// the MCP server of Codex (its CLI, IDE extension and the ChatGPT
        /// desktop app) in .codex/ of this worktree, which git is told to
        /// leave out; `kimi` the MCP server of Kimi Code in .kimi-code/ of
        /// this worktree and a plugin with its hooks, which it says how to
        /// install; `zcode` both of ZCode's in .zcode/ of this worktree;
        /// `opencode` the plugin with both of OpenCode 2's in
        /// .opencode/plugins/nomd/ of this worktree; for dsh (DeepSeek
        /// Harness), whose hooks this nomd does not install, it says how to
        /// register the MCP server there.
        #[arg(long = "harness", value_enum, value_name = "HARNESS")]
        harnesses: Vec<Harness>,
        /// With --hooks (or --harness claude): leave Claude Code's auto
        /// memory on in this project (by default it is turned off, so the
        /// database is the only memory).
        #[arg(long, requires = "claude_hooks")]
        keep_auto_memory: bool,
    },
    /// Create an item.
    Add {
        /// One line: the details go in --body.
        title: String,
        /// task, debt, decision, note or bug.
        #[arg(short, long, default_value = "task")]
        kind: Kind,
        /// 0 (highest) to 4.
        #[arg(short, long, default_value_t = 2, value_parser = clap::value_parser!(u8).range(0..=4))]
        priority: u8,
        #[arg(short, long)]
        body: Option<String>,
        /// Read the body from this file, UTF-8 or UTF-16 with its byte
        /// order mark: a text with quotes, which Windows PowerShell 5.1
        /// splits when it is an argument.
        #[arg(long, value_name = "PATH", conflicts_with = "body")]
        body_file: Option<PathBuf>,
        #[arg(long)]
        parent: Option<i64>,
        /// File the item is about (repeatable): its path from the root of
        /// the repository, or from the current folder if it is there.
        #[arg(long = "file")]
        files: Vec<String>,
        /// Tag (repeatable).
        #[arg(long = "tag")]
        tags: Vec<String>,
        /// Keep the item even if its branch is discarded.
        #[arg(long)]
        permanent: bool,
        /// Due date, YYYY-MM-DD: the start of a session warns when it is
        /// near or past.
        #[arg(long)]
        due: Option<String>,
        /// Recurring: the due date moves this many days when reviewed
        /// (`nomd due ID --reviewed`), up to 3650. Needs --due.
        #[arg(long, requires = "due")]
        every: Option<i64>,
        /// An item the judge read as the same thing that, looked at, is
        /// not (repeatable): create it anyway.
        #[arg(long = "not-same-as")]
        not_same_as: Vec<i64>,
        /// A decision: your own reading of it against the project
        /// objective, with --objective-version. Required when no judge
        /// runs and the project has an objective (the refusal says so,
        /// with the objective); diverges creates it with a question to the
        /// owner, with a judge too.
        #[arg(long, value_enum, value_name = "READING")]
        objective: Option<similar::OwnReading>,
        /// With --objective: the version of the objective you read it
        /// against, as `nomd objective`, the start of the session or the
        /// refusal shows it. A reading of another version (the objective
        /// changed since) is refused, with the objective as it is now.
        #[arg(long, requires = "objective", value_name = "VERSION")]
        objective_version: Option<String>,
    },
    /// The live items whose text (title, body, resolution) cites `#N` with
    /// no link, each with what it cites (#240): to review what was written
    /// before the creation pointed it out. Lists only; link the ones that
    /// bear on each other with `nomd link`.
    Citations {
        /// Only this item.
        id: Option<i64>,
        /// Show at most this many items (default, or 0: all, as `todo`).
        #[arg(short, long)]
        limit: Option<usize>,
    },
    /// The live items of the same kind closest to an item, or to a text,
    /// with how sure Jev is that each is about the same thing (#237), the
    /// items of any kind with how sure it is that each bears on it (#238)
    /// and, for a decision or a note, the decisions, notes and rules with
    /// how sure it is that it diverges from or contradicts each (#494,
    /// #515), and, for a decision, how sure it is that it diverges from the
    /// project objective (#668): what the creation checks. `nomd similar
    /// 12`, or `nomd similar --kind bug --title "..."`. With `--rule`, the
    /// decisions and rules a new rule diverges from or contradicts; with an
    /// id and `--title` or `--body`, what a decision edited so does. With
    /// no judge, those close in words.
    Similar {
        /// An item already recorded (it is left out of the candidates).
        id: Option<i64>,
        #[arg(short, long, conflicts_with = "id", default_value = "task")]
        kind: Kind,
        #[arg(short, long, required_unless_present_any = ["id", "rule"])]
        title: Option<String>,
        #[arg(short, long)]
        body: Option<String>,
        /// The text of a rule not yet recorded.
        #[arg(long, value_name = "TEXT", conflicts_with_all = ["id", "kind", "title", "body"])]
        rule: Option<String>,
    },
    /// List items (default: not closed, not archived).
    Ls {
        /// Filter by status (repeatable): open, in_progress, blocked, done, discarded.
        #[arg(short, long)]
        status: Vec<Status>,
        /// Filter by kind (repeatable).
        #[arg(short, long)]
        kind: Vec<Kind>,
        /// Filter by topic (repeatable): items with any of them.
        #[arg(long = "tag")]
        tags: Vec<String>,
        /// With --tag: only items with every topic given.
        #[arg(long, requires = "tags")]
        all_tags: bool,
        /// Every status, archived included.
        #[arg(long, conflicts_with = "status")]
        all: bool,
    },
    /// The to-do list: what can be started now (open, no open blocker, no open child).
    ///
    /// First what is started or waits, a heading each: in progress,
    /// awaiting review, waiting on the owner, waiting on something outside.
    /// Then the list, most urgent first (by priority; inside one, bugs,
    /// then debts, then tasks), then oldest. `nomd todo 3` (or `-l 3`) lists only
    /// the next 3, and a line says how many more there are; the line of
    /// what waits on another item always comes whole.
    ///
    /// `--tag` keeps the items of some topics. Without it, a worktree with a
    /// focus (`nomd focus`) lists only the items of its topics, and says
    /// how many it left out; `--all-topics` lists everything.
    Todo {
        /// How many items to list (default: all).
        #[arg(value_name = "N", conflicts_with = "limit")]
        count: Option<usize>,
        /// The same as N.
        #[arg(short, long, value_name = "N")]
        limit: Option<usize>,
        /// Only items with this topic (repeatable): any of them.
        #[arg(long = "tag")]
        tags: Vec<String>,
        /// With --tag: only items with every topic given.
        #[arg(long, requires = "tags")]
        all_tags: bool,
        /// Ignore this worktree's focus.
        #[arg(long, conflicts_with = "tags")]
        all_topics: bool,
    },
    /// This worktree's focus: the topics `todo` and the start of a session
    /// list (`nomd focus contexto busca`). No topic: show it.
    ///
    /// For a worktree, or an agent, dedicated to a subject. Rules, the brief
    /// and the handoffs have no topic and always come.
    Focus {
        /// Topics (names or aliases).
        topics: Vec<String>,
        /// Remove the focus.
        #[arg(long, conflicts_with = "topics")]
        clear: bool,
    },
    /// Wait for another conversation's work: print how an item ended once
    /// it is done or discarded, or a line per item that enters a topic.
    ///
    /// For an agent to leave running in the background, which wakes its
    /// session when there is news. `--item` prints the conclusion and
    /// exits (at once if the item is already closed; work in review is not
    /// done yet): in Claude Code, Bash with run_in_background. `--topic`
    /// runs until it is stopped: there, the Monitor tool, which ends after
    /// 30 minutes at most; open it again with the `--since` of the last
    /// line, and what entered meanwhile comes first. In a session, what
    /// its own conversation put in the topic is left out.
    #[command(group(clap::ArgGroup::new("target").required(true)))]
    Watch {
        /// The item to wait for.
        #[arg(long, value_name = "ID", group = "target")]
        item: Option<i64>,
        /// The topic to watch (repeatable): items created in it, or tagged
        /// with it later.
        #[arg(long = "topic", value_name = "TOPIC", group = "target")]
        topics: Vec<String>,
        /// With --topic: start after this event, the one a line of the
        /// watch before ends with. Default: from now on.
        #[arg(long, value_name = "EVENT", conflicts_with = "item")]
        since: Option<i64>,
    },
    /// Show an item with its links, references, tags and dates.
    ///
    /// Inside a session, an item the conversation already got (since its
    /// last compaction or /clear) comes as only what changed since, or a
    /// line saying nothing did; `--full` brings it whole again.
    ///
    /// The history is left out unless `--history` is given: then every
    /// change, with when, on which branch, by which session (`s12`), and the
    /// value before and after. Values over 160 characters are cut unless
    /// `--full-history` is given.
    Show {
        id: i64,
        /// Add the history (long values cut).
        #[arg(long)]
        history: bool,
        /// Add the history with every value whole (an edited body, before
        /// and after). Implies --history.
        #[arg(long)]
        full_history: bool,
        /// The whole item, even if this conversation already has it.
        #[arg(long)]
        full: bool,
    },
    /// Change an item, what the MCP tool update_item does: title, body,
    /// kind, priority, parent, due date, tags and file references, in one
    /// write.
    ///
    /// `--append` adds the text of --body or --body-file at the end of the
    /// body, after a blank line: how an item already recorded is
    /// complemented, as the refusal of `nomd add` asks. A text with quotes
    /// goes by file in Windows PowerShell 5.1, which splits it as an
    /// argument. A title or body that now cites #N with no link gets the
    /// link suggested.
    Update(UpdateArgs),
    /// Add or remove an item's tags: `nomd tag 3 --add busca --remove decisao`.
    // At least one of the two (#379), here and in `file`: without them the
    // answer was `#N: nothing changed`, as if the item were already so.
    #[command(group(clap::ArgGroup::new("change").required(true).multiple(true)))]
    Tag {
        id: i64,
        /// Topic to add (repeatable).
        #[arg(long = "add", group = "change")]
        add: Vec<String>,
        /// Tag to remove (repeatable), applied before --add.
        #[arg(long = "remove", group = "change")]
        remove: Vec<String>,
    },
    /// Add or remove an item's file references:
    /// `nomd file 3 --add src/retry.rs --remove docs/DESIGN.md`.
    #[command(group(clap::ArgGroup::new("change").required(true).multiple(true)))]
    File {
        id: i64,
        /// Repository-relative path to add (repeatable), or one from the
        /// current folder if the file is there.
        #[arg(long = "add", group = "change")]
        add: Vec<String>,
        /// Reference to remove (repeatable), as `show` lists it; applied
        /// before --add.
        #[arg(long = "remove", group = "change")]
        remove: Vec<String>,
    },
    /// Set, change or clear an item's due date, or mark a recurring one
    /// reviewed: `nomd due 2 2026-12-13 --every 7`, `nomd due 2 --reviewed`.
    ///
    /// The start of a session lists what is overdue or due within 3 days.
    /// A reviewed recurring item moves its due date by its period until it
    /// is after today, so a late review keeps the schedule.
    Due {
        id: i64,
        /// The due date, YYYY-MM-DD.
        #[arg(conflicts_with_all = ["clear", "reviewed"])]
        date: Option<String>,
        /// Period in days (recurring), up to 3650; 0 makes it a one-off.
        #[arg(long, conflicts_with_all = ["clear", "reviewed"])]
        every: Option<i64>,
        /// Remove the due date (and the period).
        #[arg(long, conflicts_with = "reviewed")]
        clear: bool,
        /// A recurring item was reviewed: move its due date on.
        #[arg(long)]
        reviewed: bool,
    },
    /// Change an item's status.
    Status {
        id: i64,
        status: Status,
        /// One line. Required for `blocked`: what the item is waiting on.
        /// For `awaiting_owner`: the question for the owner. Returning work
        /// from review (`in_progress` or `open`): what the review found
        /// missing. Optional for `discarded`: why.
        #[arg(long)]
        reason: Option<String>,
        /// Returning work from review (`in_progress` or `open`, with
        /// --reason), 0 (highest) to 4: the priority of what is left,
        /// yours. Without it Jev picks it from what is missing in --reason,
        /// and with no judge the current one stays. The urgent part is
        /// often fixed and what is missing worth less (or more). Recorded
        /// in the history with the return, and who decided it. Or, what is
        /// left being a piece apart: approve the item (`done`) and record
        /// the rest as a debt with its own priority (`nomd add --kind
        /// debt`, linked).
        #[arg(short, long, value_parser = clap::value_parser!(u8).range(0..=4))]
        priority: Option<u8>,
        /// With `done` or `review`: what was done, fixed or implemented
        /// (commits, files), kept as the item's resolution. Required on a
        /// task, bug or debt, which is done only from in_progress (`nomd
        /// start`), or from review. Approving work in review: what the
        /// review checked.
        #[arg(long)]
        summary: Option<String>,
        /// With `done` or `review` on a task, bug or debt, this or
        /// --no-notes is required: a note recorded from this work (`nomd
        /// add --kind note`, or one already on the subject complemented
        /// with `nomd update ID --append`), something worth keeping once it
        /// closes (a measurement, how something behaved, the cause of a
        /// defect). Repeatable; linked to it as related.
        #[arg(long = "note")]
        notes: Vec<i64>,
        /// With `done` or `review`, instead of --note: why nothing in this
        /// work is worth keeping once it closes.
        #[arg(long)]
        no_notes: Option<String>,
        /// With `awaiting_owner`, repeated for each alternative the owner
        /// picks from (two to eight, shown as a, b, ...): `label: what it
        /// means`, or only the label.
        #[arg(long = "choice")]
        choices: Vec<String>,
        /// With `awaiting_owner`, the letter of an alternative that only
        /// defers the item (wait, not now), repeated for each: picked, the
        /// item is blocked with it as the reason, out of the to-do list.
        #[arg(long = "wait", value_name = "LETTER")]
        waits: Vec<String>,
    },
    /// Start work: the item given, or the first of the to-do list. Claims
    /// it and moves it to in_progress, then shows it.
    ///
    /// Without an id, the list is the one `todo` shows with the same
    /// options: `--tag` keeps the items of some topics, whatever this
    /// worktree's focus (`nomd focus`); without it, a worktree with a focus
    /// takes only from its topics, and `--all-topics` from every one. With
    /// `--review`, `--tag` keeps the work in review of those topics; the
    /// focus does not apply to it.
    Start {
        #[arg(conflicts_with_all = ["tags", "all_topics"])]
        id: Option<i64>,
        /// Take work in review to review it instead: the item given, or the
        /// first that this conversation did not submit. Approve it with
        /// `nomd status ID done --summary`, return it with `nomd status ID
        /// in_progress --reason`.
        #[arg(long)]
        review: bool,
        /// Without an id: only items with this topic (repeatable): any of
        /// them.
        #[arg(long = "tag")]
        tags: Vec<String>,
        /// With --tag: only items with every topic given.
        #[arg(long, requires = "tags")]
        all_tags: bool,
        /// Without an id: ignore this worktree's focus.
        #[arg(long, conflicts_with_all = ["tags", "review"])]
        all_topics: bool,
    },
    /// The owner's answer to an item waiting on them: the alternative
    /// picked, or something else; or their go-ahead on one they told to
    /// wait (--release). Without an answer, shows what waits on the owner.
    Answer {
        /// The item; without it, every item waiting on the owner, and every
        /// one they told to wait.
        id: Option<i64>,
        /// The letter of the alternative picked (a, b, ...).
        #[arg(conflicts_with = "release")]
        choice: Option<String>,
        /// What the owner adds to the alternative or the release; alone,
        /// what they want instead of the alternatives (the proposal is made
        /// again).
        #[arg(long)]
        text: Option<String>,
        /// The owner's go-ahead on an item they told to wait (an
        /// alternative that keeps it waiting): it goes back to work.
        #[arg(long, requires = "id")]
        release: bool,
        /// Take the work in progress for this conversation; otherwise it
        /// goes back to the to-do list.
        #[arg(long)]
        start: bool,
    },
    /// Review before done (#553): which kinds need it in this project, and
    /// what is in review.
    Review {
        #[command(subcommand)]
        action: Option<ReviewCommand>,
    },
    /// Link two items: `nomd link 3 blocks 5`.
    Link { src: i64, kind: LinkKind, dst: i64 },
    /// Remove a link: `nomd unlink 3 blocks 5`.
    Unlink { src: i64, kind: LinkKind, dst: i64 },
    /// Rebuild the search index (normally automatic).
    Reindex,
    /// Full-text search over titles, bodies and resolutions.
    ///
    /// Words are matched by stem, ignoring accents ("sessões" finds "sessao").
    /// `word*` searches by prefix. Words given as separate arguments are any
    /// of them: an item with more of them ranks higher.
    ///
    /// A phrase (its words in that order, required) is one argument with
    /// spaces, which the shell's quotes make: `nomd search "relevance judge"`
    /// in bash, PowerShell or cmd. Beside it, separate words only rank. An
    /// argument with its own `"` is read as the query syntax, the way the MCP
    /// tool takes it; one with a `*` stays words, since a phrase holds no
    /// prefix.
    Search {
        #[arg(required = true)]
        query: Vec<String>,
        /// At most this many items, 1 to 100, as the MCP tool.
        // 0 is refused, not read as no limit (#380): it answered
        // `(no matches)`, as if nothing were recorded on the subject.
        #[arg(
            short,
            long,
            default_value_t = mcp::SEARCH_LIMIT,
            value_parser = clap::builder::RangedU64ValueParser::<usize>::new()
                .range(1..=mcp::SEARCH_MAX as u64)
        )]
        limit: usize,
        /// Only items with this topic (repeatable): any of them.
        #[arg(long = "tag")]
        tags: Vec<String>,
        /// With --tag: only items with every topic given.
        #[arg(long, requires = "tags")]
        all_tags: bool,
    },
    /// Review rounds by agents (#431): what the reviewers find waits in
    /// the round, out of the items (the to-do list, the context, the
    /// search and the judges never see it), is checked in batches, one
    /// verdict per command, and only the confirmed findings become items,
    /// at the promotion.
    ///
    /// The orchestrator opens the round (`open --for`); each reviewer adds
    /// what it finds (`add`, JSON on the standard input); the candidates
    /// go in batches (`batch`), each checked by the reviewer that takes it
    /// (`next --as`), a verdict per candidate (`verdict`); then `promote
    /// --dry-run`, `promote`, `summary` (the text of the note) and
    /// `close`. `status` and `next` pick a round up where a cut left it.
    Round {
        #[command(subcommand)]
        command: round::RoundCommand,
    },
    /// Rules for the agent (what CLAUDE.md used to hold).
    Rule {
        #[command(subcommand)]
        command: RuleCommand,
    },
    /// The project's markdown files: inventory, archive out of the agent's
    /// way, then conversion into the database by the agent.
    ///
    /// `nomd md scan` lists every .md git knows in the worktree, with its
    /// checksum and what would happen to it; `--apply` moves the files to
    /// convert into the nomd archive (next to the database, inside .git).
    /// Claude Code's auto memory of the project (~/.claude/projects/) is
    /// copied there too, its files left where they are.
    /// The next session is told and converts them, reading each in parts.
    Md {
        #[command(subcommand)]
        command: MdCommand,
    },
    /// The project's topics: the values item tags take.
    Topic {
        #[command(subcommand)]
        command: TopicCommand,
    },
    /// Show the handoffs not taken over yet; with --summary and --next,
    /// record this session's (what the MCP tool record_session does), which
    /// takes over the ones it received.
    ///
    /// Run outside an open Claude Code session (a person at a terminal),
    /// the handoff goes into a session of its own, ended at once, for the
    /// next session to get: it never takes the place of the handoff of an
    /// agent's session open in the worktree.
    Handoff {
        /// What this session did, decided and left unfinished.
        #[arg(long, requires = "next")]
        summary: Option<String>,
        /// The concrete next step for whoever continues.
        #[arg(long, requires = "summary")]
        next: Option<String>,
        /// Close the pending handoff left by session SESSION, usually an
        /// earlier one (its next step is done or dropped).
        #[arg(long, value_name = "SESSION", conflicts_with = "summary")]
        close: Option<i64>,
    },
    /// Show the project brief (read at the start of every session), or
    /// replace it.
    Brief {
        /// The new brief.
        #[arg(long, conflicts_with_all = ["file", "clear"])]
        set: Option<String>,
        /// Read the new brief from this file.
        #[arg(long, conflicts_with = "clear")]
        file: Option<PathBuf>,
        /// Remove the brief.
        #[arg(long)]
        clear: bool,
    },
    /// Show the project objective (where it wants to go, its mission: read
    /// below the brief at the start of every session), with its version,
    /// or replace it. A new decision that diverges from it goes to the
    /// owner as a question.
    Objective {
        /// The new objective.
        #[arg(long, conflicts_with_all = ["file", "clear"])]
        set: Option<String>,
        /// Read the new objective from this file.
        #[arg(long, conflicts_with = "clear")]
        file: Option<PathBuf>,
        /// Remove the objective.
        #[arg(long)]
        clear: bool,
    },
    /// Run the MCP server on stdio (for `claude mcp add nomd -- nomd mcp`).
    Mcp {
        /// The agent harness that runs it (default: Claude Code): its
        /// instructions point to the guide only where that harness's nomd
        /// start hook brings it, and give it whole everywhere else.
        #[arg(long, value_enum, default_value_t)]
        harness: Harness,
    },
    /// Print the context the hooks would inject (nothing is recorded).
    Context {
        /// Context for this message (UserPromptSubmit); without it, the
        /// start of a session.
        #[arg(long, group = "judged")]
        prompt: Option<String>,
        /// What the MCP tool `claim` would list for this item: the related
        /// decisions and notes (the item is not claimed).
        #[arg(
            long,
            value_name = "ID",
            conflicts_with_all = ["prompt", "budget"],
            group = "judged"
        )]
        claim: Option<i64>,
        /// Token budget.
        #[arg(long)]
        budget: Option<usize>,
        /// With --prompt or --claim: the relevance judge (default:
        /// NOMD_RELEVANCE, as the hook and the MCP server). `jev` or
        /// `claude` runs that one, and fails when it is not available (no
        /// TYPESAFE_API_KEY, no claude in the PATH); NOMD_RELEVANCE_MODEL
        /// goes to the judge NOMD_RELEVANCE picks, as in the hook. With
        /// --prompt only, `compare` shows the mechanical selection and what
        /// Jev and Haiku each keep, with the time they took.
        #[arg(
            long,
            value_parser = ["jev", "claude", "off", "compare"],
            requires = "judged"
        )]
        judge: Option<String>,
    },
    /// Measure whether the context selection brings what matters (#220):
    /// a synthetic project with an answer key, built into the binary, run
    /// through the start of a session, messages, claim, the first show
    /// and search. Prints, per tool, recall, precision and tokens per
    /// case; per signal, what each brought; and the verdict, healthy or
    /// regressed (then the command fails). Uses no project database.
    ///
    /// Without --judge, the mechanical selection and Jev's recorded
    /// answers (no network) are both measured.
    Eval {
        /// `off`: the mechanical selection only; `recorded`: Jev's recorded
        /// answers; `jev` or `claude`: that judge, over the network.
        #[arg(long, value_parser = ["off", "recorded", "jev", "claude"])]
        judge: Option<String>,
        /// With --judge jev or claude: write its answers to this file, to
        /// replay them (crates/nomd/eval/jev.json for Jev).
        #[arg(long, value_name = "FILE")]
        record: Option<PathBuf>,
        /// Print every case, not only those with a miss, noise or a judge
        /// failure.
        #[arg(long)]
        all: bool,
        /// Only write the synthetic project's database to this new file,
        /// for the other commands to read (`NOMD_DB=FILE`); nothing is
        /// measured.
        #[arg(long, value_name = "FILE", conflicts_with_all = ["judge", "record", "all"])]
        out: Option<PathBuf>,
    },
    /// Measure the token estimate against Claude's own count (#227): a
    /// development command, never run by the hooks or the MCP server.
    ///
    /// Takes samples of the texts nomd injected, by kind, and prints what
    /// it would count. With --send they go to Anthropic's API
    /// (count_tokens, free of charge), their secrets masked, and it prints
    /// the error of the estimate by kind and the ratio of characters per
    /// token to write in the code. Reads the database only.
    Calibrate {
        /// Send the samples to Anthropic's API, with the key in the
        /// environment variable ANTHROPIC_API_KEY.
        #[arg(long)]
        send: bool,
        /// The model whose tokenizer counts.
        #[arg(long, default_value = calibrate::DEFAULT_MODEL)]
        model: String,
        /// Samples of each kind of text, of about 6000 characters (1 or
        /// more).
        #[arg(long, default_value_t = 5, value_parser = at_least_one)]
        samples: usize,
        /// Count these files too (code, a README): shown, but the ratio
        /// comes only from what nomd injects.
        #[arg(long = "file", value_name = "FILE", num_args = 1..)]
        files: Vec<PathBuf>,
    },
    /// Release an item's claim (whoever holds it).
    Release { id: i64 },
    /// Attach an image (PNG, JPEG, GIF, WebP) to an item: copied into
    /// files/ next to the database. Name it in the body as ![alt](name);
    /// `nomd web` shows it.
    Attach { id: i64, file: PathBuf },
    /// Check integrity, invariants and branches to resolve.
    Verify {
        /// Make the safe repairs; the rest is only reported.
        ///
        /// In any run: rebuilds the search index, ends sessions never ended,
        /// releases claims of ended sessions and on items that are not
        /// started work, and takes the base out of the branches.
        ///
        /// In a git repository: follows a rename of the base branch, marks
        /// merged branches, moves or drops the focus of a worktree that is
        /// gone and ends the sessions left open in it.
        ///
        /// Without --quick: masks secrets in the captured text (messages,
        /// injected texts, logged calls), the review rounds and the history,
        /// rewriting those values, and, in a git repository, moves file
        /// references to a renamed file.
        #[arg(long)]
        fix: bool,
        /// `quick_check` instead of the full `integrity_check`, without the
        /// checks of file references, the markdown archive and secrets in
        /// the captured text and the history.
        #[arg(long)]
        quick: bool,
    },
    /// Branches with pending writes: list, mark merged, discard; the base.
    Branch {
        #[command(subcommand)]
        command: BranchCommand,
    },
    /// Consistent copy of the database into backups/ next to it.
    Backup {
        /// Show the existing backups instead.
        #[arg(long)]
        list: bool,
        /// How many manual backups to keep.
        #[arg(long, default_value_t = 10)]
        keep: usize,
    },
    /// The whole database as deterministic text (for reading and diffs).
    Export {
        /// Write to this file instead of stdout.
        #[arg(short, long)]
        out: Option<PathBuf>,
    },
    /// Import TODO/HANDOFF/NOTES/CLAUDE.md-style files (dry run by default).
    ///
    /// The file name decides what each file becomes:
    /// CLAUDE/AGENTS/rules → `always` rules, one per list item or paragraph;
    /// TODO/backlog/roadmap, debt, bug → one item per list line (`[x]` or a
    /// "done" section closes it, unless it has open work under it; nesting
    /// makes subtasks);
    /// decision/adr → one decision per section (a file in an `adr` or
    /// `decisions` folder too, when it is numbered or its name says nothing);
    /// HANDOFF/progress/status → a past session's handoff (a "next step"
    /// section becomes its next step);
    /// brief/overview → the project brief (skipped when there is one already),
    /// or a note when it is too long for one;
    /// anything else → one note per section.
    ///
    /// Checkboxes become tasks in any file. Everything gets the `imported`
    /// topic and a reference to its file, by its path from the root of the
    /// repository wherever the command runs; importing again does not
    /// duplicate (same kind and title from the same file, same rule text, a
    /// handoff from the same file), and closes what the file checks and an
    /// earlier import left open. In a directory only its own *.md files are read, without
    /// README, CHANGELOG, LICENSE and CONTRIBUTING. The markdown files are
    /// never changed.
    ImportMd {
        /// Markdown files, or directories (their *.md files).
        #[arg(required = true)]
        paths: Vec<PathBuf>,
        /// Write to the database (without it, only shows what would be imported).
        #[arg(long)]
        apply: bool,
    },
    /// Context metrics per session: tokens injected, hits, noise, misses.
    Stats {
        /// How many recent sessions (1 or more).
        // 0 answered `(no sessions with context yet)` (#380).
        #[arg(
            short,
            long,
            default_value_t = 20,
            value_parser = at_least_one
        )]
        limit: usize,
        /// Markdown files the project loaded every session before nomd
        /// (CLAUDE.md, TODO.md...), to compare token costs.
        #[arg(long = "baseline", num_args = 1..)]
        baseline: Vec<PathBuf>,
    },
    /// Local web page over the database (rules, handoff, sessions, to-do,
    /// items with filters, rounds, topics, and docs of every command), on
    /// 127.0.0.1. It writes only through its forms: the owner's answers on
    /// Waiting on you, on an item's page its fields, status, links and
    /// claim (#667), and on Rules each rule (#717), as this terminal writes.
    Web {
        #[arg(long, default_value_t = web::DEFAULT_PORT)]
        port: u16,
    },
    /// Claude Code hook entry point; reads the event JSON on stdin.
    #[command(hide = true)]
    Hook {
        /// The harness that runs the hook (default: Claude Code), written
        /// before the event (`harness.rs`); after it, the hook is refused
        /// without blocking (`hook::misplaced_harness`).
        #[arg(long, value_enum, default_value_t)]
        harness: Harness,
        event: hook::Event,
    },
    /// Rewrites the automatic handoff of a session that ended without one,
    /// from its transcript (started by the hooks in the background).
    #[command(hide = true)]
    SummarizeSession { id: i64 },
    /// The daily backup and the slow checks a session's start does not wait
    /// for (started by its hook in the background).
    #[command(hide = true)]
    Upkeep {
        /// The folder of the worktree to read git in.
        #[arg(long)]
        repo: PathBuf,
    },
}

/// `nomd update` (#378): the fields of the MCP tool update_item.
#[derive(clap::Args)]
struct UpdateArgs {
    id: i64,
    /// New title, one line.
    #[arg(short, long)]
    title: Option<String>,
    /// New body; with --append, the text to add.
    #[arg(short, long, group = "text")]
    body: Option<String>,
    /// The body (with --append, the text to add) from this file: UTF-8,
    /// or UTF-16 with its byte order mark.
    #[arg(long, value_name = "PATH", group = "text")]
    body_file: Option<PathBuf>,
    /// Add the text at the end of the body, after a blank line, instead
    /// of replacing it.
    #[arg(long, requires = "text")]
    append: bool,
    /// Remove the body.
    #[arg(long, conflicts_with = "text")]
    clear_body: bool,
    /// task, debt, decision, note or bug.
    #[arg(short, long)]
    kind: Option<Kind>,
    /// 0 (highest) to 4.
    #[arg(short, long, value_parser = clap::value_parser!(u8).range(0..=4))]
    priority: Option<u8>,
    /// New parent item.
    #[arg(long, conflicts_with = "clear_parent")]
    parent: Option<i64>,
    /// No parent any more.
    #[arg(long)]
    clear_parent: bool,
    /// Keep the item even if its branch is discarded; `--permanent
    /// false` undoes it.
    #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "true")]
    permanent: Option<bool>,
    /// Topic to add (repeatable).
    #[arg(long = "add-tag", value_name = "TOPIC")]
    add_tags: Vec<String>,
    /// Tag to remove (repeatable), applied before --add-tag.
    #[arg(long = "remove-tag", value_name = "TAG")]
    remove_tags: Vec<String>,
    /// Repository-relative path to add as a reference (repeatable), or
    /// one from the current folder if the file is there.
    #[arg(long = "add-file", value_name = "PATH")]
    add_files: Vec<String>,
    /// File reference to remove (repeatable), as `show` lists it;
    /// applied before --add-file.
    #[arg(long = "remove-file", value_name = "PATH")]
    remove_files: Vec<String>,
    /// Due date, YYYY-MM-DD.
    #[arg(long, conflicts_with_all = ["clear_due", "reviewed"])]
    due: Option<String>,
    /// Remove the due date (and the period).
    #[arg(long, conflicts_with = "reviewed")]
    clear_due: bool,
    /// Period in days (recurring), up to 3650; 0 makes it a one-off.
    #[arg(long, conflicts_with = "reviewed")]
    every: Option<i64>,
    /// A recurring item was reviewed: its due date moves on, in the
    /// same write as the rest (the body with what the review found).
    #[arg(long)]
    reviewed: bool,
    /// Making an item a decision (--kind decision): your own reading of it
    /// against the project objective, with --objective-version and
    /// --item-version, as `nomd add` takes it. Required when no judge runs
    /// and the project has an objective (the refusal says so, with the
    /// objective and the item's text); diverges makes it a decision with a
    /// question to the owner, with a judge too.
    #[arg(long, value_enum, value_name = "READING")]
    objective: Option<similar::OwnReading>,
    /// With --objective: the version of the objective you read it against.
    #[arg(long, requires = "objective", value_name = "VERSION")]
    objective_version: Option<String>,
    /// With --objective: the version of the item's title and body you read
    /// (as the update leaves them), which the refusal shows with the text.
    /// A reading of a text another write changed since is refused, with
    /// the text as it is now.
    #[arg(long, requires = "objective", value_name = "VERSION")]
    item_version: Option<String>,
}

#[derive(Subcommand)]
enum BranchCommand {
    /// Branches known to the database and what the repository says.
    Ls,
    /// The branch was merged: its writes become definitive.
    Merged { name: String },
    /// Revert the branch's work (shows the plan; --yes applies it).
    Discard {
        name: String,
        #[arg(long)]
        yes: bool,
    },
    /// Show the base branch, whose writes are definitive, or set it.
    ///
    /// `init` records it once (origin/HEAD, else the current branch). A
    /// rename of it is followed by `nomd verify --fix`; this sets it by
    /// hand: what the new base wrote while pending becomes definitive.
    Base {
        /// A local branch, or a branch of a remote.
        name: Option<String>,
    },
}

#[derive(Subcommand)]
enum MdCommand {
    /// Inventory of the worktree's markdown files (dry run by default).
    ///
    /// Every one moves to the archive with --apply, README included, but
    /// the agent harnesses' own configuration (.claude/skills, commands,
    /// agents...; .agents/skills; .kimi-code and .opencode skills, agents,
    /// commands, .opencode/skill/ and the other singular folders OpenCode
    /// still reads; at any depth), what --exclude names, files
    /// put back before, and a file that would not read whole as text (not
    /// UTF-8: save it as UTF-8 and scan again; UTF-16 with a byte order
    /// mark is read). The next session
    /// reads each by its content, not its name, and converts it into the
    /// database. Files stay archived: `nomd md restore` puts one back.
    Scan {
        /// Move the files to convert into the archive.
        #[arg(long)]
        apply: bool,
        /// Glob of paths to keep where they are (repeatable): `docs/**`.
        #[arg(long)]
        exclude: Vec<String>,
    },
    /// The archived files: status, parts read, what each became.
    Ls,
    /// Print part N of an archived file (it counts as read). Refused while a
    /// file of an earlier step of the conversion is open or one is not
    /// classified, or while another session is converting it (--take-over);
    /// --skim is free at any step.
    Read {
        id: i64,
        #[arg(long, default_value_t = 1)]
        part: i64,
        /// Only its outline and opening, to classify it (not counted as read).
        #[arg(long, conflicts_with = "part")]
        skim: bool,
        /// Convert it here though another session holds it: one that stopped
        /// halfway.
        #[arg(long, conflicts_with = "skim")]
        take_over: bool,
    },
    /// Record what an archived file is about, before converting it: its
    /// category sets the order of the conversion.
    Classify {
        id: i64,
        /// rules, decisions, todo or other.
        category: String,
        /// One line: what the file does.
        #[arg(long)]
        summary: String,
    },
    /// Close an archived file as converted, saying what it became.
    Done {
        id: i64,
        #[arg(long)]
        note: String,
        /// Even with parts not read, or read by other conversations.
        #[arg(long)]
        force: bool,
    },
    /// Put an archived file back where it was, when the user wants it back.
    ///
    /// Into the worktree it was archived from, whichever worktree this runs
    /// in; into this one only when that one is gone (removed or moved), or
    /// when the file was archived before nomd kept the worktree (schema
    /// v28), with nothing saying where from. Refused, the file still
    /// archived, when whether it is gone cannot be told: git failing, a
    /// worktree git would prune with a folder made again where it was
    /// (`git worktree prune` settles it), a folder at its path that is not
    /// its checkout, a locked one whose folder is not there, a link where
    /// it was.
    ///
    /// Put back before it is converted, a file archived with copies of its
    /// content leaves the conversion to the first of them, as the answer
    /// says.
    Restore {
        id: i64,
        /// Why it goes back. The note of what it became, if it was
        /// converted, stays, with this one after it.
        #[arg(long)]
        note: Option<String>,
    },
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
        /// A word or phrase of the owner's message that brings the rule,
        /// matched by its stems (repeatable): `--when release`.
        #[arg(long = "when", value_name = "WORDS")]
        when: Vec<String>,
        /// A pattern of the shell command that brings the rule before it
        /// runs, `*` any characters (repeatable): `--when-cmd "git tag*"`.
        /// It is matched with each command of a line on its own (`cd x &&
        /// git tag v1` runs `git tag v1`), so one with `&`, `|`, `;`,
        /// braces or parentheses is refused: one pattern per command.
        /// The hook on shell commands it needs is added where nomd's hooks
        /// are installed without it.
        #[arg(long = "when-cmd", value_name = "PATTERN")]
        when_cmd: Vec<String>,
    },
    /// Change a rule: its text, its scope or whether it is always
    /// injected; what is not given stays. What brings it is `rule when`.
    Edit {
        id: i64,
        /// The whole new text.
        text: Option<String>,
        /// `project`, `global` or a path glob such as `src/parser/**`.
        #[arg(short, long)]
        scope: Option<String>,
        /// Inject at the start of every session, or no longer.
        #[arg(long, value_name = "true|false")]
        always: Option<bool>,
    },
    /// Replace what brings a rule at the right moment: words of the
    /// owner's message and patterns of shell commands. None given: the
    /// rule comes by search only.
    When {
        id: i64,
        /// A word or phrase of the owner's message (repeatable).
        #[arg(long = "word", value_name = "WORDS")]
        words: Vec<String>,
        /// A pattern of the shell command, `*` any characters, matched with
        /// each command of a line on its own (repeatable).
        #[arg(long = "cmd", value_name = "PATTERN")]
        commands: Vec<String>,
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

#[derive(Subcommand)]
enum TopicCommand {
    /// List topics with their descriptions, aliases, item counts and the
    /// version `add` asks for.
    Ls,
    /// Register a topic (refused if the same as or close to an existing one).
    Add {
        name: String,
        /// What belongs under it, with its synonyms.
        description: String,
        /// Another name for it (repeatable).
        #[arg(long = "alias")]
        aliases: Vec<String>,
        /// When asked: `topic=why it is different` (repeatable).
        #[arg(long = "distinct", value_parser = parse_distinct)]
        distinct_from: Vec<(String, String)>,
        /// topics_version printed by `nomd topic ls`.
        #[arg(long = "seen")]
        seen_version: Option<i64>,
    },
    /// Change a topic's description or aliases.
    Update {
        name: String,
        #[arg(long)]
        description: Option<String>,
        #[arg(long = "alias")]
        add_aliases: Vec<String>,
        #[arg(long = "remove-alias")]
        remove_aliases: Vec<String>,
        #[arg(long = "distinct", value_parser = parse_distinct)]
        distinct_from: Vec<(String, String)>,
        /// topics_version printed by `nomd topic ls`: required with
        /// --description.
        #[arg(long = "seen")]
        seen_version: Option<i64>,
    },
    /// Merge `from` into `into`: its items move, its name becomes an alias.
    Merge { from: String, into: String },
}

/// A count of 1 or more (#380), with a message clap's open range would
/// write as `1..18446744073709551615`.
#[derive(Subcommand)]
enum ReviewCommand {
    /// Require review before done for these kinds (default: task, bug and
    /// debt): done on them comes only out of review, approved by another
    /// conversation or the owner.
    On {
        #[arg(value_parser = work_kind)]
        kinds: Vec<Kind>,
    },
    /// No review required: work is done from in progress.
    Off,
}

/// A kind that is reviewed: task, bug or debt.
fn work_kind(s: &str) -> Result<Kind, String> {
    match s.parse::<Kind>() {
        Ok(k) if k.is_work() => Ok(k),
        Ok(k) => Err(format!(
            "a {k} is never done, so it has no review: task, bug or debt"
        )),
        Err(e) => Err(e.to_string()),
    }
}

/// One alternative for the owner from `label: what it means` (#554): the
/// label is what comes before the first `: `, or the whole line.
pub(crate) fn choice_from_line(line: &str) -> nomd_core::Choice {
    let line = line.trim();
    match line.split_once(": ") {
        Some((label, text)) if !label.trim().is_empty() && !text.trim().is_empty() => {
            nomd_core::Choice::new(label.trim(), Some(text.trim().to_owned()))
        }
        _ => nomd_core::Choice::new(line.trim_end_matches(':').trim(), None),
    }
}

/// The alternatives of `nomd status awaiting_owner`, those whose letters
/// `--wait` gives marked as deferring the item (#595).
fn with_waits(
    choices: impl Iterator<Item = nomd_core::Choice>,
    waits: &[String],
) -> Result<Vec<nomd_core::Choice>> {
    let mut choices: Vec<nomd_core::Choice> = choices.collect();
    let last = nomd_core::Choice::letter(choices.len().clamp(1, 26) - 1);
    for w in waits {
        let c = nomd_core::Choice::index(w)
            .and_then(|i| choices.get_mut(i))
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "--wait takes the letter of one of the alternatives given with --choice \
                     (a to {last}), not {w:?}"
                )
            })?;
        c.wait = true;
    }
    Ok(choices)
}

/// `nomd answer`: the owner's answer to an item waiting on them (#554),
/// or their go-ahead on one they told to wait (#664); without one, what
/// waits on them. Out of `run`, whose frame is already large.
fn answer_owner(
    store: &mut Store,
    id: Option<i64>,
    choice: Option<String>,
    text: Option<String>,
    release: bool,
    start: bool,
) -> Result<()> {
    let (choice, text) = (mcp::given(choice), mcp::given(text));
    let Some(id) = id else {
        let waiting = store.awaiting_owner()?;
        let told = store.owner_waits()?;
        if waiting.is_empty() && told.is_empty() {
            outln!("nothing waits on the owner");
        }
        for i in waiting.iter().chain(&told) {
            out!("{}", owner_question(i));
        }
        return Ok(());
    };
    if !release && choice.is_none() && text.is_none() {
        out!("{}", owner_question(&store.get_item(id)?));
        return Ok(());
    }
    let given = if release {
        nomd_core::OwnerAnswer::Release(text)
    } else {
        mcp::owner_answer(choice.as_deref(), text)?
    };
    // In an agent's conversation the owner answered in its chat.
    let via = if store.actor().session_id.is_some() {
        "chat"
    } else {
        nomd_core::Event::AT_TERMINAL
    };
    let r = store.answer_owner(id, &given, via, start)?;
    outln!("{}", mcp::answered_line(id, &given, &r));
    Ok(())
}

/// An item waiting on the owner: its line, the question, the
/// alternatives and how to answer; one they told to wait (#664), what it
/// waits on and how to release it.
fn owner_question(i: &nomd_core::Item) -> String {
    let mut out = format!(
        "#{} {}\n  {}\n",
        i.id,
        i.title,
        i.blocked_reason.as_deref().unwrap_or("")
    );
    if i.waits_for_owner_release() {
        out.push_str(&format!(
            "  release: nomd answer {} --release [--text \"...\"]\n",
            i.id
        ));
        return out;
    }
    for (n, c) in i.choices.iter().enumerate() {
        out.push_str(&format!("    {}\n", nomd_core::choice_line(n, c)));
    }
    out.push_str(&format!(
        "  answer: nomd answer {} LETTER [--text \"...\"], or nomd answer {} --text \"...\"\n",
        i.id, i.id
    ));
    out
}

/// `nomd review`: shows or sets the kinds that need review (#553).
fn review(store: &mut Store, action: Option<ReviewCommand>) -> Result<()> {
    let kinds = match action {
        None => store.review_kinds()?,
        Some(ReviewCommand::Off) => store.set_review_kinds(&[])?,
        Some(ReviewCommand::On { kinds }) if kinds.is_empty() => {
            store.set_review_kinds(&[Kind::Task, Kind::Bug, Kind::Debt])?
        }
        Some(ReviewCommand::On { kinds }) => store.set_review_kinds(&kinds)?,
    };
    if kinds.is_empty() {
        outln!("review: off (work is done from in progress)");
    } else {
        let names: Vec<&str> = kinds.iter().map(|k| k.as_str()).collect();
        outln!(
            "review: required for {} (done only out of review, approved by another \
             conversation or the owner)",
            names.join(", ")
        );
    }
    let waiting = store.list_items(&ItemFilter {
        statuses: vec![Status::Review],
        ..ItemFilter::default()
    })?;
    if !waiting.is_empty() {
        outln!("in review:");
        out!("{}", render::item_list(&waiting));
    }
    Ok(())
}

fn at_least_one(s: &str) -> Result<usize, String> {
    match s.parse() {
        Ok(0) => Err("give 1 or more".to_owned()),
        Ok(n) => Ok(n),
        Err(e) => Err(format!("{e}")),
    }
}

fn parse_distinct(s: &str) -> Result<(String, String), String> {
    s.split_once('=')
        .map(|(t, r)| (t.trim().to_owned(), r.trim().to_owned()))
        .ok_or_else(|| format!("expected topic=reason, got {s:?}"))
}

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

/// The environment variable that gives the database, as `--db` does.
const DB_ENV: &str = "NOMD_DB";

/// The command line: the derive's parser, with each command's examples in
/// its --help. `NOMD_DB` set but empty counts as not set (#289): what
/// `export NOMD_DB=` or `"NOMD_DB": ""` in Claude Code's settings mean is
/// the default database, not the empty `--db` clap would refuse. With the
/// command's name (`show`, `rule add`), for the session's log (#499).
fn parse() -> Result<(Cli, String), clap::Error> {
    let mut cmd = usage::with_examples(Cli::command());
    if std::env::var_os(DB_ENV).is_some_and(|v| v.is_empty()) {
        cmd = cmd.mut_arg("db", |a| a.env(None));
    }
    let matches = cmd.try_get_matches()?;
    let mut name: Vec<&str> = Vec::new();
    let mut sub = matches.subcommand();
    while let Some((n, m)) = sub {
        name.push(n);
        sub = m.subcommand();
    }
    let name = name.join(" ");
    Ok((Cli::from_arg_matches(&matches)?, name))
}

/// A command line clap refused: its message, and its exit code (2), or 0
/// for --help and --version. A hook's exit code is Claude Code's verdict,
/// and 2 would stop the Stop hook from letting the agent stop and refuse
/// every nomd tool in PreToolUse: `nomd hook` exits as its other failures
/// do instead ([`hook::refused`], #289), and one that names a harness
/// (one this nomd does not know, after the event, or any other) fails
/// without blocking (#648). `nomd` alone, run as a hook by a
/// Claude Code that does not know the exec form `init --hooks` writes, is
/// the hook its input names ([`hook::bare`], #519).
fn refused(e: &clap::Error) -> ExitCode {
    match hook::invoked(std::env::args_os()) {
        Some(event) if e.use_stderr() => {
            let harness = hook::invoked_harness(std::env::args_os());
            hook::refused(e, event.as_deref(), harness.as_ref())
        }
        Some(_) => e.exit(),
        None => {
            // What clap would take from `NOMD_DB` (empty: not set).
            let db = std::env::var_os(DB_ENV)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from);
            hook::bare(e, db).unwrap_or_else(|| e.exit())
        }
    }
}

/// `nomd start` (#215): claims the item and moves it to in_progress, then
/// shows it as `nomd show` does: in an agent's session, an item its
/// conversation already got comes as what changed since (#493). Without
/// an id, `tags`, `all_tags` and `all_topics` pick from the list as `todo`
/// reads them (#635); clap refuses them with an id. Out of `run`, whose
/// frame is already large.
fn start(
    store: &mut Store,
    id: Option<i64>,
    review: bool,
    tags: &[String],
    all_tags: bool,
    all_topics: bool,
) -> Result<()> {
    let holder = store.actor().holder();
    let id = if review {
        let id = match id {
            Some(id) => store.start_review(Some(id), &holder)?,
            None => store.start_next_review(&holder, tags, all_tags)?,
        };
        let by = store
            .review_submitter(id)?
            .unwrap_or_else(|| "the owner".to_owned());
        outln!("#{id} in review (submitted by {by}), taken by {holder} to review it\n");
        id
    } else {
        let id = match id {
            Some(id) => store.start_item(Some(id), &holder)?,
            None => store.start_next(&holder, tags, all_tags, all_topics)?,
        };
        // Work returned from review: its priority, Jev's pick or to
        // reassess (#659, #691).
        let returned = mcp::returned_start_line(store, id, Via::Cli)?;
        outln!("#{id} -> in_progress, claimed by {holder}\n{returned}");
        id
    };
    let mark = store.event_mark()?;
    let text = store.show_text(id, render::History::from_flags(false, false), false)?;
    out!("{text}");
    store.record_pull_seen(id, "nomd start", &text, mark)?;
    Ok(())
}

/// `nomd update` (#378): the patch the MCP tool update_item would make of
/// the same fields, applied and answered as that tool does
/// ([`mcp::update`]). Out of `run`, whose frame is already large.
fn update(store: &mut Store, a: UpdateArgs, root: &Path, cwd: &Path) -> Result<()> {
    let text = match (a.body, a.body_file) {
        // An empty --body would clear the body by mistake (an empty
        // variable); and Windows PowerShell 5.1 drops an empty argument.
        (Some(t), _) if t.trim().is_empty() => {
            bail!("--body is empty: to remove the body, use --clear-body")
        }
        (Some(t), _) => Some(t),
        (None, Some(path)) => Some(text_file(&path)?),
        (None, None) => None,
    };
    let body = match text {
        // The body read, then written whole, as an agent of the MCP tool
        // does: a body changed in between is replaced (its history keeps
        // it).
        Some(t) if a.append => {
            let cur = store.get_item(a.id)?.body.unwrap_or_default();
            let cur = cur.trim_end();
            let t = t.trim();
            Some(Some(if cur.is_empty() {
                t.to_owned()
            } else {
                format!("{cur}\n\n{t}")
            }))
        }
        Some(t) => Some(Some(t)),
        None if a.clear_body => Some(None),
        None => None,
    };
    let mut patch = ItemPatch {
        kind: a.kind,
        title: a.title,
        body,
        priority: a.priority,
        parent_id: if a.clear_parent {
            Some(None)
        } else {
            a.parent.map(Some)
        },
        permanent: a.permanent,
        due: if a.clear_due {
            Some(None)
        } else {
            a.due.map(Some)
        },
        every: a.every.map(|n| Some(n).filter(|n| *n != 0)),
        reviewed: a.reviewed,
        remove_refs: a
            .remove_files
            .into_iter()
            .map(|f| (RefKind::File, f))
            .collect(),
        add_refs: a
            .add_files
            .into_iter()
            .map(|f| (RefKind::File, f))
            .collect(),
        remove_tags: a.remove_tags,
        add_tags: a.add_tags,
    };
    if patch.is_empty() {
        bail!("give what changes: `nomd update --help` lists the options");
    }
    store.place_files(a.id, &mut patch, root, Some(cwd))?;
    // An item made a decision is checked against the objective as a new
    // one is (#668, review of aff91a9), with the agent's reading.
    let own = a.objective.map(|reading| similar::AgentReading {
        reading,
        version: a.objective_version,
        item: a.item_version,
    });
    let judge = similar::from_env();
    let (retyped, edited) = similar::before_update(store, a.id, &patch, judge.is_some())?;
    let check = retyped
        .map(|r| similar::retype_check(judge.as_deref(), r))
        .transpose()
        .map_err(anyhow::Error::msg)?;
    // An edited decision is asked what it contradicts (#515).
    let edit = edited.map(|e| e.read(judge.as_deref()));
    outln!(
        "{}",
        mcp::update(
            store,
            a.id,
            patch,
            check.as_ref(),
            edit.as_ref(),
            own.as_ref(),
            Via::Cli
        )?
    );
    Ok(())
}

/// `nomd similar` of a new rule or an edited decision: what it diverges
/// from or contradicts, as `rule add` and `update` ask (#515); with no
/// judge, what is close to it in words, as for an item (#809).
fn similar_contradicted(
    check: similar::Contradictions,
    judge: Option<&dyn similar::SimilarJudge>,
) -> Result<()> {
    if judge.is_none() {
        let (c, note) = check
            .close()
            .map_err(|e| anyhow::anyhow!("the search did not run: {e}"))?;
        if c.conflict.is_empty() && c.rules.is_empty() {
            outln!("(nothing alike)");
        }
        close_in_words(&c);
        out!("{note}");
        outln!("(no judge: close in words only)");
        return Ok(());
    }
    match check.read(judge).found {
        Ok(found) => {
            if found.conflict.is_empty() && found.rule_conflict.is_empty() {
                outln!("(nothing alike)");
            }
            contradicted(&found);
            if !found.unanswered.is_empty() {
                outln!("not answered: {}", found.unanswered.join(", "));
            }
            Ok(())
        }
        Err(why) => bail!(
            "the check did not run: {}",
            why.unwrap_or_else(|| "no judge".to_owned())
        ),
    }
}

/// The lines of what may be contradicted, with no judge to say, for `nomd
/// similar`.
fn close_in_words(c: &similar::Candidates) {
    for i in &c.conflict {
        outln!("#{} {}: {}", i.id, i.kind, render::one_line(&i.title));
    }
    for r in &c.rules {
        outln!("R{} rule: {}", r.id, similar::rule_start(&r.text));
    }
}

/// The lines of what was read as contradicted, for `nomd similar`.
fn contradicted(found: &similar::Found) {
    let mark = |p: f64| {
        if p >= similar::CONFLICT_MIN {
            "  contradicts"
        } else {
            ""
        }
    };
    for (i, p) in &found.conflict {
        outln!(
            "#{} {p:.2} {}: {}{}",
            i.id,
            i.kind,
            render::one_line(&i.title),
            mark(*p)
        );
    }
    for (r, p) in &found.rule_conflict {
        outln!(
            "R{} {p:.2} rule: {}{}",
            r.id,
            similar::rule_start(&r.text),
            mark(*p)
        );
    }
}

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

/// `nomd eval` (#220, `eval.rs`): the reports, then the verdict as the
/// exit status.
fn run_eval(
    judge: Option<&str>,
    record: Option<&Path>,
    all: bool,
    out: Option<&Path>,
) -> Result<()> {
    if let Some(path) = out {
        eval::write_database(path)?;
        outln!(
            "wrote the synthetic project to {}: nomd --db {} ...",
            path.display(),
            path.display()
        );
        return Ok(());
    }
    let judges = match judge {
        None => vec![eval::Judge::Off, eval::Judge::Recorded],
        Some("off") => vec![eval::Judge::Off],
        Some("recorded") => vec![eval::Judge::Recorded],
        Some("jev") => vec![eval::Judge::Live(relevance::Which::Jev)],
        Some("claude") => vec![eval::Judge::Live(relevance::Which::Claude)],
        Some(other) => bail!("--judge {other}: off, recorded, jev or claude"),
    };
    if record.is_some() && !matches!(judges[..], [eval::Judge::Live(_)]) {
        bail!("--record writes a live judge's answers: give --judge jev or claude");
    }
    outln!("{}", eval::heading()?);
    let reports = eval::evaluate(&judges, record, all)?;
    for r in &reports {
        outln!();
        out!("{}", r.text);
    }
    if let Some(path) = record {
        outln!("\nrecorded the judge's answers in {}", path.display());
    }
    if reports.iter().any(|r| !r.failures.is_empty()) {
        bail!("the context selection regressed (see the verdicts above)");
    }
    Ok(())
}

/// The command line after `nomd`, as the session's log keeps it.
fn command_line() -> String {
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

/// Runs a command other than init, hook, web, mcp, eval and calibrate, on the
/// database at `path`. Git and the project's files are read in `dir`, the
/// worktree the database was found from ([`hook::locate`], #455), or given
/// with `--db` (`explicit`); the paths the command line gives are from
/// `cwd`, and recorded from the project's root ([`location::root`]).
fn dispatch(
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
        } => {
            use nomd_core::context::{DEFAULT_COUNTER, PROMPT_BUDGET, START_BUDGET};
            // Clap only sees that --judge has --prompt or --claim: a
            // requirement on a value is waived when the argument it asks
            // for conflicts with one given, as --prompt with --claim.
            if claim.is_some() && judge.as_deref() == Some("compare") {
                bail!(
                    "--judge compare works with --prompt only; with --claim, use jev, claude or off"
                );
            }
            // A judge asked for by name runs or the command fails: the
            // mechanical selection in its place would read as the judge
            // keeping everything (#377).
            let pick = |judge: Option<&str>| -> Result<_> {
                let Some(name) = judge else {
                    return Ok(relevance::from_env());
                };
                let which = match name {
                    "jev" => relevance::Which::Jev,
                    "claude" => relevance::Which::Claude,
                    _ => return Ok(None),
                };
                match relevance::named(which) {
                    Ok(judge) => Ok(Some(judge)),
                    Err(e) => bail!("--judge {name}: {e}"),
                }
            };
            if let Some(id) = claim {
                let judge = pick(judge.as_deref())?;
                let ctx = store.context_claim(id, &DEFAULT_COUNTER, judge.as_deref())?;
                if let Some(e) = &ctx.judge_error {
                    eprintln!("nomd: the relevance judge failed, nothing was left out: {e}");
                } else if !ctx.dropped.is_empty() {
                    eprintln!(
                        "nomd: left out by the relevance judge: {}",
                        ctx.dropped.join(" ")
                    );
                }
                if ctx.text.is_empty() {
                    outln!("(no related decision or note)");
                } else {
                    out!("{}", ctx.text);
                }
                return Ok(());
            }
            let ctx = match prompt {
                Some(p) if judge.as_deref() == Some("compare") => {
                    return compare_judges(store, &p, dir, budget.unwrap_or(PROMPT_BUDGET));
                }
                Some(p) => {
                    let judge = pick(judge.as_deref())?;
                    let ctx = store.context_prompt_with(
                        &p,
                        &git::changed_files(dir),
                        budget.unwrap_or(PROMPT_BUDGET),
                        &DEFAULT_COUNTER,
                        judge.as_deref(),
                    )?;
                    if let Some(e) = &ctx.judge_error {
                        eprintln!("nomd: the relevance judge failed, nothing was left out: {e}");
                    } else if !ctx.dropped.is_empty() {
                        eprintln!(
                            "nomd: left out by the relevance judge: {}",
                            ctx.dropped.join(" ")
                        );
                    }
                    ctx
                }
                None => store.context_start(budget.unwrap_or(START_BUDGET), &DEFAULT_COUNTER)?,
            };
            if ctx.text.is_empty() {
                outln!("(nothing to inject)");
            } else {
                out!("{}", ctx.text);
                outln!(
                    "-- ~{} tokens, {} in full, {} as titles",
                    ctx.tokens,
                    ctx.injected,
                    ctx.indexed
                );
            }
        }
        Command::Add {
            title,
            kind,
            priority,
            body,
            body_file,
            parent,
            files,
            tags,
            permanent,
            due,
            every,
            not_same_as,
            objective,
            objective_version,
        } => {
            // The agent's reading against the objective (#668), with the
            // version of the objective it is of (review of fab0c21).
            let own = objective.map(|reading| similar::AgentReading {
                reading,
                version: objective_version,
                item: None,
            });
            let mut new = NewItem::new(kind, title);
            new.due = due;
            new.every = every;
            new.priority = priority;
            new.body = match body_file {
                Some(path) => Some(text_file(&path)?),
                None => body,
            };
            new.parent_id = parent;
            new.permanent = permanent;
            let root = root();
            new.refs = files
                .iter()
                .map(|f| (RefKind::File, file_ref(&root, Some(cwd), f)))
                .collect();
            new.tags = tags;
            // Checked before the judges get the title and the body (#245):
            // a secret is refused before it leaves the machine.
            store.check_new_item(&new)?;
            let (title, body) = (new.title.clone(), new.body.clone());
            // Already recorded? (#237) And a second opinion on the kind and
            // the topic (#231, #238): both judges at once, before the item
            // exists, as `create_item` asks them (#314).
            let ask = similar::New {
                kind,
                title: &title,
                body: body.as_deref(),
            };
            let topics = kind_judge::topics(store)?;
            let reading_ask = kind_judge::Ask {
                kind,
                title: &title,
                body: body.as_deref(),
                topics: &topics,
            };
            let second = kind_judge::from_env();
            let same = similar::from_env();
            let candidates = same
                .as_ref()
                .map(|_| similar::candidates(&*store, &ask, None))
                .transpose()?;
            let mut read = candidates.as_ref().and_then(|c| c.objective_given(kind));
            let judged = |c| {
                same.as_deref()
                    .zip(c)
                    .map(|(judge, c)| similar::judge(judge, &ask, c))
            };
            let (mut checked, reading) =
                kind_judge::alongside(second.as_deref(), &reading_ask, || judged(candidates));
            let text = format!("{title}\n{}", body.as_deref().unwrap_or(""));
            let mut readings = 1;
            let (created, found, warn) = loop {
                let mut warn = String::new();
                let mut found = similar::Found::default();
                match checked {
                    Some(Ok(f)) => {
                        if let Some(no) = f.refusal(&not_same_as, Via::Cli) {
                            anyhow::bail!("{no}");
                        }
                        found = f;
                    }
                    // A decision that diverges from the objective is the
                    // owner's to settle (#668): one the judge could not read
                    // against it is not recorded.
                    Some(Err(e)) if matches!(read, Some(Some(_))) => {
                        anyhow::bail!("{}", similar::objective_not_run(&e, similar::Act::Create));
                    }
                    Some(Err(e)) => warn = similar::not_run(kind, &e),
                    None => warn = similar::unknown_judge(kind),
                }
                // A decision that diverges from the objective goes to the owner
                // in the same write (#668); with no judge, the agent's reading
                // decides.
                let written = similar::create_checked(
                    store,
                    new.clone(),
                    &found,
                    read.as_ref().map(|r| r.as_deref()),
                    own.as_ref(),
                    Via::Cli,
                )?;
                match written {
                    similar::Checked::Created(created) => break (created, found, warn),
                    similar::Checked::Missed(items) if readings == similar::READINGS => {
                        anyhow::bail!("{}", similar::missed_each_time(&items));
                    }
                    // Recorded by another process while the judge read this
                    // one (#617): read again, with it.
                    similar::Checked::Missed(_) => {
                        let c = similar::candidates(&*store, &ask, None)?;
                        read = c.objective_given(kind);
                        checked = judged(Some(c));
                        readings += 1;
                    }
                }
            };
            let id = created.id;
            outln!("created #{id}");
            let cited = store.unlinked_citations(id, &text, "")?;
            let tags = store.show(id)?.tags;
            // The question to the owner first (#668), then what a decision
            // contradicts (#494), then what it bears on, then what the
            // second opinion read.
            out!(
                "{warn}{}{}{}{}{}",
                created.objective_note(Via::Cli),
                found.conflicts(id, Via::Cli),
                found.links(id, Via::Cli),
                similar::citation_note(id, &cited, &found.suggested(), Via::Cli),
                kind_judge::second_opinion(&reading, id, kind, &tags, Via::Cli)
            );
        }
        Command::Citations { id, limit } => {
            let found = store.citations_without_links(id)?;
            if found.is_empty() {
                outln!("(every citation has a link)");
            }
            let total: usize = found.iter().map(|(_, c)| c.len()).sum();
            // 0 is the whole list, as in `todo` (#380), not none of it.
            let shown = limit
                .filter(|&n| n > 0)
                .unwrap_or(found.len())
                .min(found.len());
            for (item, cited) in &found[..shown] {
                outln!(
                    "#{} {}/{}: {}",
                    item.id,
                    item.kind,
                    item.status,
                    render::one_line(&item.title)
                );
                for c in cited {
                    outln!(
                        "  cites #{} {}/{}: {}",
                        c.id,
                        c.kind,
                        c.status,
                        render::one_line(&c.title)
                    );
                }
            }
            if shown < found.len() {
                outln!("... and {} more item(s)", found.len() - shown);
            }
            if let Some((item, cited)) = found.first() {
                outln!(
                    "{total} citation(s) with no link in {} item(s). A suggestion: link the ones \
                     that bear on each other (nomd link {} related {}); a passing mention needs \
                     nothing.",
                    found.len(),
                    item.id,
                    cited[0].id
                );
            }
        }
        Command::Similar {
            id,
            kind,
            title,
            body,
            rule,
        } => {
            if let Some(text) = rule {
                store.check_new_rule("project", &text, false, &[])?;
                let judge = similar::from_env();
                return similar_contradicted(
                    similar::new_rule(store, &text, true),
                    judge.as_deref(),
                );
            }
            if let (Some(id), true) = (id, title.is_some() || body.is_some()) {
                let patch = ItemPatch {
                    title,
                    body: body.map(Some),
                    ..Default::default()
                };
                let Some(check) = similar::edited(store, id, &patch, true)? else {
                    bail!(
                        "an id takes --title or --body only for a live decision, with a text \
                         other than the one it has"
                    );
                };
                let judge = similar::from_env();
                if judge.is_some() {
                    store.check_update(id, &patch)?;
                }
                return similar_contradicted(check, judge.as_deref());
            }
            let (kind, title, body) = match id {
                Some(id) => {
                    let i = store.get_item(id)?;
                    (i.kind, i.title, i.body)
                }
                None => (kind, title.unwrap_or_default(), body),
            };
            let new = similar::New {
                kind,
                title: &title,
                body: body.as_deref(),
            };
            match similar::from_env() {
                Some(judge) => {
                    let found = similar::check(store, judge.as_ref(), &new, id)
                        .map_err(|e| anyhow::anyhow!("the check did not run: {e}"))?;
                    if found.judged.is_empty()
                        && found.related.is_empty()
                        && found.conflict.is_empty()
                        && found.rule_conflict.is_empty()
                        && found.objective.is_none()
                    {
                        outln!("(nothing alike)");
                    }
                    for (i, p) in &found.judged {
                        let mark = if *p >= similar::SAME_MIN {
                            "  same"
                        } else {
                            ""
                        };
                        outln!("#{} {p:.2} {}{mark}", i.id, render::one_line(&i.title));
                    }
                    if !found.related.is_empty() {
                        outln!("bearing on it, any kind:");
                    }
                    for (i, p) in &found.related {
                        let mark = if *p >= similar::RELATED_MIN {
                            "  related"
                        } else {
                            ""
                        };
                        outln!(
                            "#{} {p:.2} {}: {}{mark}",
                            i.id,
                            i.kind,
                            render::one_line(&i.title)
                        );
                    }
                    if !found.conflict.is_empty() || !found.rule_conflict.is_empty() {
                        outln!(
                            "diverging from it (a decision or a note), decisions, notes and rules:"
                        );
                    }
                    contradicted(&found);
                    if let Some((_, p)) = &found.objective {
                        let mark = if *p >= similar::OBJECTIVE_MIN {
                            "  diverges: a question to the owner"
                        } else {
                            ""
                        };
                        outln!("the project objective {p:.2}{mark}");
                    }
                    if !found.unanswered.is_empty() {
                        outln!("not answered: {}", found.unanswered.join(", "));
                    }
                }
                None => {
                    let c = similar::candidates(store, &new, id)?;
                    if c.same.is_empty()
                        && c.related.is_empty()
                        && c.conflict.is_empty()
                        && c.rules.is_empty()
                        && c.objective.is_none()
                    {
                        outln!("(nothing alike)");
                    }
                    for i in &c.same {
                        outln!("#{} {}", i.id, render::one_line(&i.title));
                    }
                    if !c.related.is_empty() {
                        outln!("bearing on it, any kind:");
                    }
                    for i in &c.related {
                        outln!("#{} {}: {}", i.id, i.kind, render::one_line(&i.title));
                    }
                    if !c.conflict.is_empty() || !c.rules.is_empty() {
                        outln!(
                            "diverging from it (a decision or a note), decisions, notes and rules:"
                        );
                    }
                    close_in_words(&c);
                    if c.objective.is_some() {
                        outln!("the project objective");
                    }
                    out!("{}", similar::unknown_judge(kind));
                    outln!("(no judge: close in words only)");
                }
            }
        }
        Command::Due {
            id,
            date,
            every,
            clear,
            reviewed,
        } => {
            if reviewed {
                let next = store.reviewed(id)?;
                outln!("#{id}: reviewed, next due {next}");
            } else {
                if !clear && date.is_none() && every.is_none() {
                    anyhow::bail!("give a date, --every, --clear or --reviewed");
                }
                let patch = ItemPatch {
                    due: if clear { Some(None) } else { date.map(Some) },
                    every: every.map(|n| Some(n).filter(|n| *n != 0)),
                    ..Default::default()
                };
                if store.update_item(id, patch)? {
                    let i = store.get_item(id)?;
                    match &i.due {
                        Some(d) => outln!(
                            "#{id}: due {d}{}",
                            i.every
                                .map_or(String::new(), |n| format!(", every {n} days"))
                        ),
                        None => outln!("#{id}: no due date"),
                    }
                } else {
                    outln!("#{id}: nothing changed");
                }
            }
        }
        Command::Ls {
            status,
            kind,
            tags,
            all_tags,
            all,
        } => {
            let filter = ItemFilter {
                statuses: if all { Status::ALL.to_vec() } else { status },
                kinds: kind,
                tags,
                all_tags,
                include_archived: all,
            };
            out!("{}", render::item_list(&store.list_items(&filter)?));
        }
        Command::Todo {
            count,
            limit,
            tags,
            all_tags,
            all_topics,
        } => {
            // What is started or waits comes first (#591); the to-do list
            // has a heading when something came before it.
            let sections = render::work_sections(&store.work_sections(&tags, all_tags)?);
            let heading = if sections.is_empty() { "" } else { "todo:\n" };
            out!(
                "{sections}{heading}{}{}",
                render::todo_view(
                    &store.todo_view(&tags, all_tags, all_topics)?,
                    count.or(limit)
                ),
                render::waiting_line(&store.waiting_on_items()?)
            )
        }
        Command::Focus { topics, clear } => {
            let focus = if clear || !topics.is_empty() {
                store.set_focus(&topics)?
            } else {
                store.focus()?
            };
            if focus.is_empty() {
                outln!("no focus: todo lists every topic");
            } else {
                outln!("focus: {}", focus.join(", "));
            }
        }
        Command::Watch {
            item,
            topics,
            since,
        } => match item {
            Some(id) => watch::item(store, id)?,
            None => watch::topics(store, &topics, since)?,
        },
        Command::Show {
            id,
            history,
            full_history,
            full,
        } => {
            let mark = store.event_mark()?;
            let text =
                store.show_text(id, render::History::from_flags(history, full_history), full)?;
            out!("{text}");
            // Counts as a pull for the metrics, inside a session; not in
            // Codex's sandbox, where the database is read-only (#663): what
            // was shown stays shown.
            if let Err(e) = store.record_pull_seen(id, "nomd show", &text, mark)
                && !codex::sandboxed(&e)
            {
                return Err(e.into());
            }
        }
        Command::Update(args) => update(store, args, &root(), cwd)?,
        Command::Tag { id, add, remove } => {
            // One write (#253): a tag refused keeps the ones --remove named.
            let patch = ItemPatch {
                remove_tags: remove,
                add_tags: add,
                ..Default::default()
            };
            if store.update_item(id, patch)? {
                outln!("updated #{id}");
            } else {
                outln!("#{id}: nothing changed");
            }
        }
        Command::File { id, add, remove } => {
            let mut patch = ItemPatch {
                remove_refs: remove.into_iter().map(|f| (RefKind::File, f)).collect(),
                add_refs: add.into_iter().map(|f| (RefKind::File, f)).collect(),
                ..Default::default()
            };
            store.place_files(id, &mut patch, &root(), Some(cwd))?;
            if store.update_item(id, patch)? {
                outln!("updated #{id}");
            } else {
                outln!("#{id}: nothing changed");
            }
        }
        Command::Status {
            id,
            status,
            reason,
            priority,
            summary,
            notes,
            no_notes,
            choices,
            waits,
        } => {
            // An option left empty is not given, and one given with a
            // status it does not go with is refused by name (#315).
            let (reason, summary) = (mcp::given(reason), mcp::given(summary));
            let no_notes = mcp::given(no_notes);
            if reason.is_some()
                && !matches!(
                    status,
                    Status::Blocked
                        | Status::AwaitingOwner
                        | Status::Discarded
                        | Status::InProgress
                        | Status::Open
                )
            {
                anyhow::bail!(
                    "--reason is only accepted with blocked, awaiting_owner or discarded (or \
                     in_progress or open, returning work from review), not {status}"
                );
            }
            if !choices.is_empty() && status != Status::AwaitingOwner {
                anyhow::bail!("--choice is only accepted with awaiting_owner, not {status}");
            }
            if !waits.is_empty() && status != Status::AwaitingOwner {
                anyhow::bail!("--wait is only accepted with awaiting_owner, not {status}");
            }
            if priority.is_some() && !matches!(status, Status::InProgress | Status::Open) {
                anyhow::bail!(
                    "--priority is only accepted returning work from review (in_progress or open, \
                     with --reason), not {status}; to change it otherwise, nomd update {id} \
                     --priority N"
                );
            }
            // Whoever closes a piece of work says what was done (#215);
            // the database refuses it without that since v18 (#225). And
            // what it leaves to remember (#236).
            let mut note = String::new();
            let before = store.get_item(id)?;
            let mut done = format!("#{id} -> {status}");
            if matches!(status, Status::Done | Status::Review) {
                let kept = mcp::kept(notes, no_notes)?;
                if status == Status::Done {
                    store.finish_item(id, summary.as_deref(), kept.as_ref())?;
                    if before.status == Status::Review {
                        done = format!("#{id} -> done: approved");
                        if store.actor().session_id.is_none() {
                            done.push_str(" by the owner (");
                            done.push_str(nomd_core::Event::AT_TERMINAL);
                            done.push(')');
                        }
                    }
                } else {
                    store.submit_review(id, summary.as_deref(), kept.as_ref())?;
                    done = format!(
                        "#{id} -> review: another conversation approves it (nomd start --review), \
                         or the owner"
                    );
                }
                let cited = store.unlinked_citations(
                    id,
                    summary.as_deref().unwrap_or(""),
                    &mcp::before_text(&before),
                )?;
                note = similar::citation_note(id, &cited, &[], Via::Cli);
            } else if summary.is_some() || !notes.is_empty() || no_notes.is_some() {
                anyhow::bail!(
                    "--summary, --note and --no-notes are only accepted with done or review"
                );
            } else if status == Status::AwaitingOwner {
                let choices = with_waits(choices.iter().map(|c| choice_from_line(c)), &waits)?;
                store.ask_owner(id, reason.as_deref().unwrap_or(""), &choices)?;
            } else if let Some(given) = priority {
                // Only out of review (#659): the store refuses it for an
                // item that is not there.
                let how = nomd_core::ReturnPriority::Given(given);
                let r = store.return_review(id, status, reason.as_deref(), how)?;
                done = mcp::returned_line(store, id, status)?;
                done.push_str(&mcp::priority_line(&r, id, Via::Cli));
            } else if let Some(check) = store.return_check(id, status, reason.as_deref())? {
                // Work returned from review with no priority given: Jev
                // picks that of what is left (#691), the return checked
                // first (nothing goes to the judge for one the write would
                // refuse), and written for the submission checked.
                let missing = reason.as_deref().unwrap_or_default();
                let how = priority_judge::decide_from_env(check.item.clone(), missing);
                let r = store.return_checked(&check, status, reason.as_deref(), how)?;
                done = mcp::returned_line(store, id, status)?;
                done.push_str(&mcp::priority_line(&r, id, Via::Cli));
            } else {
                // Checked as no return (#691): submitted for review since,
                // it is refused, not returned without Jev.
                store.set_status_not_returning(id, status, reason.as_deref())?;
                if before.status == Status::Review {
                    done = mcp::returned_line(store, id, status)?;
                }
            }
            outln!("{done}");
            out!("{note}");
        }
        Command::Start {
            id,
            review,
            tags,
            all_tags,
            all_topics,
        } => start(store, id, review, &tags, all_tags, all_topics)?,
        Command::Answer {
            id,
            choice,
            text,
            release,
            start,
        } => answer_owner(store, id, choice, text, release, start)?,
        Command::Review { action } => review(store, action)?,
        Command::Round { command } => round::run(store, command, root)?,
        Command::Link { src, kind, dst } => {
            store.link(src, kind, dst)?;
            outln!("#{src} {kind} #{dst}");
        }
        Command::Unlink { src, kind, dst } => {
            store.unlink(src, kind, dst)?;
            outln!("removed #{src} {kind} #{dst}");
        }
        Command::Reindex => {
            store.reindex()?;
            outln!("search index rebuilt");
        }
        Command::Search {
            query,
            limit,
            tags,
            all_tags,
        } => {
            let (query, phrases) = search_query(&query);
            let hits = store.search_tagged(&query, &tags, all_tags, limit)?;
            if hits.is_empty() {
                outln!("(no matches)");
                if let Some(hint) = phrase_hint(&phrases) {
                    outln!("{hint}");
                }
            }
            for h in hits {
                outln!("{}", render::item_line(&h.item));
            }
        }
        Command::Md { command } => {
            let root = root();
            let archive = store.md_archive_dir()?;
            match command {
                MdCommand::Scan { apply, exclude } => {
                    admin::md_scan(store, &root, &archive, &exclude, apply)?;
                }
                MdCommand::Ls => {
                    let files = store.md_files(None)?;
                    out!("{}", mdarchive::inventory_text(&files));
                    if !files.is_empty() {
                        let refs = mdrefs::of_inventory(&root, &files);
                        out!("{}", mdrefs::text(refs.as_ref()));
                    }
                }
                MdCommand::Read {
                    id,
                    part,
                    skim,
                    take_over,
                } => {
                    if skim {
                        out!("{}", store.md_skim(&archive, id)?);
                    } else if take_over {
                        out!("{}", store.md_take_over(&archive, id, part)?);
                    } else {
                        out!("{}", store.md_part(&archive, id, part)?);
                    }
                }
                MdCommand::Classify {
                    id,
                    category,
                    summary,
                } => {
                    store.md_classify(id, &category, &summary)?;
                    outln!("md #{id}: {}", category.trim().to_lowercase());
                }
                MdCommand::Done { id, note, force } => {
                    store.md_done(id, &note, force)?;
                    outln!("md #{id}: converted");
                }
                MdCommand::Restore { id, note } => {
                    let path = store.md_restore(&root, &archive, id, note.as_deref())?;
                    outln!("md #{id}: put back at {path}");
                }
            }
        }
        Command::Rule { command } => match command {
            RuleCommand::Add {
                text,
                scope,
                always,
                when,
                when_cmd,
            } => {
                let triggers = rule_triggers(&when, &when_cmd);
                // Asked what it contradicts before it is written (#515), its
                // text checked first (#245).
                store.check_new_rule(&scope, &text, always, &triggers)?;
                let judge = similar::from_env();
                let read = similar::new_rule(store, &text, judge.is_some()).read(judge.as_deref());
                let id = store.create_rule_with(&scope, &text, always, &triggers)?;
                outln!("created rule R{id}");
                out!("{}", read.notes(id, (&text, None), Via::Cli));
                unused_words_note(store, id)?;
                ensure_shell_hook(&root(), path, &triggers);
            }
            RuleCommand::Edit {
                id,
                text,
                scope,
                always,
            } => {
                let patch = nomd_core::RulePatch {
                    text,
                    scope,
                    always,
                    ..Default::default()
                };
                if patch.is_empty() {
                    bail!("give what changes: `nomd rule edit --help` lists the options");
                }
                if store.update_rule(id, patch)? {
                    outln!("updated R{id}");
                } else {
                    outln!("R{id}: nothing changed");
                }
                if always == Some(true) {
                    unused_words_note(store, id)?;
                }
            }
            RuleCommand::When {
                id,
                words,
                commands,
            } => {
                let triggers = rule_triggers(&words, &commands);
                store.set_rule_triggers(id, &triggers)?;
                if triggers.is_empty() {
                    outln!("R{id}: no triggers, it comes by search only");
                } else {
                    let list: Vec<String> = triggers.iter().map(ToString::to_string).collect();
                    outln!("R{id} comes with: {}", list.join(", "));
                }
                unused_words_note(store, id)?;
                ensure_shell_hook(&root(), path, &store.active_triggers(id)?);
            }
            RuleCommand::Ls { all } => out!("{}", render::rule_list(&store.list_rules(all)?)),
            RuleCommand::Off { id } => {
                store.set_rule_active(id, false)?;
                outln!("R{id} deactivated");
            }
            RuleCommand::On { id } => {
                store.set_rule_active(id, true)?;
                outln!("R{id} activated");
                ensure_shell_hook(&root(), path, &store.active_triggers(id)?);
            }
        },
        Command::Topic { command } => match command {
            TopicCommand::Ls => {
                let (version, topics) = store.list_topics()?;
                out!("{}", render::topic_list(version, &topics));
            }
            TopicCommand::Add {
                name,
                description,
                aliases,
                distinct_from,
                seen_version,
            } => {
                let judge = judge::from_env();
                let created = store.create_topic(
                    nomd_core::topics::NewTopic {
                        name,
                        description,
                        aliases,
                        distinct_from,
                        seen_version,
                    },
                    judge.as_ref(),
                )?;
                outln!("created topic {}", created.value);
                if let Some(note) = created.note {
                    outln!("note: {note}");
                }
            }
            TopicCommand::Update {
                name,
                description,
                add_aliases,
                remove_aliases,
                distinct_from,
                seen_version,
            } => {
                let patch = nomd_core::topics::TopicPatch {
                    description,
                    add_aliases,
                    remove_aliases,
                    distinct_from,
                    seen_version,
                };
                let judge = judge::from_env();
                let updated = store.update_topic(&name, patch, judge.as_ref())?;
                if updated.value {
                    outln!("updated topic {name}");
                } else {
                    outln!("{name}: nothing changed");
                }
                if let Some(note) = updated.note {
                    outln!("note: {note}");
                }
            }
            TopicCommand::Merge { from, into } => {
                let n = store.merge_topic(&from, &into)?;
                outln!("merged {from} into {into} ({n} item(s) retagged)");
            }
        },
        Command::Release { id } => {
            store.release(id, None)?;
            outln!("#{id} released");
        }
        Command::Attach { id, file } => {
            let name = store.attach_image(id, &file)?;
            outln!("#{id}: image {name}");
            let alt = file.file_stem().and_then(|s| s.to_str()).unwrap_or("image");
            outln!("in the body: ![{alt}]({name})");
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
        Command::Export { out } => {
            let text = nomd_core::export::export(store)?;
            match out {
                Some(path) => {
                    std::fs::write(&path, text)
                        .with_context(|| format!("writing {}", path.display()))?;
                    outln!("exported to {}", path.display());
                }
                None => out!("{text}"),
            }
        }
        Command::Stats { limit, baseline } => admin::stats(store, limit, &baseline)?,
        Command::ImportMd { paths, apply } => admin::import_md(store, &root(), cwd, &paths, apply)?,
        Command::Handoff {
            summary: Some(summary),
            next: Some(next),
            ..
        } => {
            // The agent of a Claude Code session records its session's
            // handoff (joined above). Whoever else runs it, a person at a
            // terminal above all, is not the agent of the session open in
            // this worktree, and its handoff must not take the place of
            // that session's (#260): it goes into a session of its own.
            let ext = harness::session_from_env();
            // A session the hooks opened, of whichever harness: the
            // variable does not say which (ZCode sets Claude Code's). Not
            // one an MCP server opened for a conversation of its own (#644).
            // DeepSeek Harness has no hooks (#656): none open is its.
            let guess = match (&ext, store.actor().session_id) {
                (Some(_), None) if !harness::in_dsh() => store.newest_open_session(None)?,
                _ => None,
            };
            if store.actor().session_id.is_some() {
                let id = store.record_session(&summary, &next)?;
                outln!("session {id} recorded");
            } else if let (Some(ext), Some(open)) = (ext, guess) {
                // Run by Claude Code, but its session is not open here (it
                // ended, or no hook opened it): the newest open session
                // of the worktree is a guess, said as one (#61).
                store.set_session(Some(open));
                let id = store.record_session(&summary, &next)?;
                outln!("session {id} recorded");
                eprintln!(
                    "nomd: Claude Code session {ext} is not open in this database: the handoff \
                     went to session {id}, the newest open one in this worktree"
                );
            } else {
                let id = store.record_handoff_apart(None, &summary, &next)?;
                outln!(
                    "session {id} recorded, a session of its own, already ended: \
                     not run by an open Claude Code session"
                );
            }
        }
        Command::Handoff {
            close: Some(id), ..
        } => {
            store.close_handoff(id)?;
            outln!("handoff of session {id} closed");
        }
        Command::Handoff { .. } => {
            // Taken before the read: a rewrite after it is not in it (#252).
            let mark = store.event_mark()?;
            let pending = store.pending_handoffs()?;
            if pending.is_empty() {
                outln!("(no pending handoff)");
            }
            for (n, s) in pending.iter().enumerate() {
                if n > 0 {
                    outln!();
                }
                out!("{}", render::handoff(s));
            }
            // Those that ended after the oldest pending one, with no room
            // left at the start by them (#489): the start only names them.
            let left: Vec<String> = store
                .handoffs_crowded_out()?
                .iter()
                .map(ToString::to_string)
                .collect();
            if !left.is_empty() {
                outln!(
                    "\nleft out of the start, with no room for them beside the ones above: \
                     session(s) {} (the Handoff page of `nomd web` has them; closing the \
                     ones above already done, `nomd handoff --close N`, makes room for the \
                     next)",
                    left.join(", ")
                );
            }
            // Inside a session: recording its own takes these over. Not in
            // Codex's sandbox, where the database is read-only (#663, review
            // of b8ff3e4): what was shown stays shown, as `show`'s.
            if let Err(e) = store.record_handoffs_read(&pending, "nomd handoff", mark)
                && !codex::sandboxed(&e)
            {
                return Err(e.into());
            }
            let open = store.open_sessions()?;
            if !open.is_empty() {
                outln!("\nother open sessions (no handoff yet):");
                for o in &open {
                    outln!("{}", render::open_session(o, &store.draft(o.id)?));
                }
            }
        }
        Command::Brief { set, file, clear } => {
            let text = match (set, file) {
                (Some(t), _) => Some(t),
                (None, Some(f)) => {
                    let text = std::fs::read_to_string(&f)
                        .with_context(|| format!("reading {}", f.display()))?;
                    // Not whitespace to the trim of what it becomes (#475).
                    Some(nomd_core::import::strip_bom(&text).to_owned())
                }
                (None, None) if clear => Some(String::new()),
                (None, None) => None,
            };
            match text {
                Some(t) => {
                    let what = if t.trim().is_empty() {
                        "cleared"
                    } else {
                        "updated"
                    };
                    if store.set_brief(&t)? {
                        outln!("brief {what}");
                    } else {
                        outln!("brief unchanged");
                    }
                }
                None => match store.brief()? {
                    Some(b) => outln!("{b}"),
                    None => outln!("(no brief yet: nomd brief --set TEXT or --file PATH)"),
                },
            }
        }
        Command::Objective { set, file, clear } => {
            let text = match (set, file) {
                (Some(t), _) => Some(t),
                (None, Some(f)) => {
                    let text = std::fs::read_to_string(&f)
                        .with_context(|| format!("reading {}", f.display()))?;
                    // Not whitespace to the trim of what it becomes (#475).
                    Some(nomd_core::import::strip_bom(&text).to_owned())
                }
                (None, None) if clear => Some(String::new()),
                (None, None) => None,
            };
            match text {
                Some(t) => {
                    let what = if t.trim().is_empty() {
                        "cleared"
                    } else {
                        "updated"
                    };
                    if store.set_objective(&t)? {
                        outln!("objective {what}");
                    } else {
                        outln!("objective unchanged");
                    }
                }
                None => match store.objective()? {
                    // With its version, which a reading of a decision
                    // against it names (`add --objective-version`, #668).
                    Some(o) => outln!("{o}\n(version {})", nomd_core::objective_version(&o)),
                    None => outln!(
                        "(no objective yet: nomd objective --set TEXT or --file PATH; where the \
                         project wants to go; a new decision that diverges from it goes to the \
                         owner as a question)"
                    ),
                },
            }
        }
    }
    Ok(())
}

/// `nomd init` never makes a second database beside the one every command
/// run in `cwd` finds ([`location::find`]): it would split the memory in
/// two. `path` is where it would make one. Given with `--db`, the database
/// is the caller's choice, and this is not asked.
///
/// Nor does it take for this folder's a database the commands here do not
/// use (#455): it comes to what they come to first. `path` is in the
/// repository git says `cwd` is in, and a place before it that cannot be
/// read (a `.git` that git goes past, which may be a repository's with a
/// database of its own) fails them, naming it, and fails `init` the same,
/// even with a database at `path`, which `init` would open and call
/// initialized.
fn refuse_second_database(cwd: &Path, path: &Path) -> Result<()> {
    // A place on the way that cannot be read is its own error: nothing
    // tells whether the database is there (#455).
    let found = location::find(cwd)?;
    if found.as_ref().is_some_and(|f| hook::same_file(f, path)) {
        return Ok(());
    }
    if location::is_file(path)? {
        // Git's word on the repository against the `.git` entries below
        // its root, read as git reads them (git sent elsewhere, by
        // `GIT_DIR` and `GIT_WORK_TREE`, say).
        bail!(
            "{} is not the database the nomd commands run here use: they find {}. Give \
             the one meant with --db",
            path.display(),
            found.map_or_else(|| "none".to_owned(), |f| f.display().to_string())
        );
    }
    let Some(found) = found else {
        return Ok(());
    };
    let folder = |p: &Path| {
        p.parent()
            .map_or_else(|| p.to_path_buf(), Path::to_path_buf)
    };
    if git::info(cwd).is_some() {
        // A database made before this folder became a git repository
        // (`.nomd/state.db`) is still the one every command finds, instead
        // of one in the git directory (#194). In a repository, `find` gives
        // only one of its own, never the `.nomd` of a folder above it
        // (#290).
        bail!(
            "this project already has a database at {}, made before it was a git \
             repository, and every nomd command still uses it. To move it where git \
             projects keep it, stop the MCP server, move the folder {} to {}, and run \
             `nomd init` again; or keep it with --db {}",
            found.display(),
            folder(&found).display(),
            folder(path).display(),
            found.display()
        );
    }
    // Outside git, `find` gives the `.nomd` of the nearest folder above
    // that has one (#12): the project this folder is in. One made here
    // would hide it from this folder down, and `--hooks` would write the
    // hooks here instead of in the project's folder (#374). Which of the two
    // was meant, init in the wrong folder or a project of its own nested in
    // that one (a folder of projects, the home), only the caller knows.
    let root = folder(&folder(&found));
    bail!(
        "this folder is in the project at {}, whose database {} every nomd command here \
         uses; a second one here would hide it. To install the hooks for that project, \
         run `nomd init --hooks` in {}. To make this folder a project of its own, with \
         its own database, run `nomd --db .nomd/state.db init` here",
        root.display(),
        found.display(),
        root.display()
    );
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
    outln!("{verb}: {}", path.display());
    if let Some(base) = store.base_branch() {
        outln!("base branch: {base}");
    }
    Ok(())
}

/// The query `nomd search` runs, from its arguments, and the arguments it
/// made phrases (#365). The shell takes the quotes off (bash, PowerShell
/// and cmd alike), so `"relevance judge"` arrives as one argument with a
/// space and no quotes: only quotes put the space there, and the query
/// syntax reads quotes as a phrase. One with its own `"` keeps its syntax
/// (the whole query in one argument, as the MCP tool takes it); one with a
/// `*` stays words, since a phrase holds no prefix.
fn search_query(args: &[String]) -> (String, Vec<&str>) {
    let mut phrases = Vec::new();
    let query: Vec<String> = args
        .iter()
        .map(|a| {
            let t = a.trim();
            if t.contains(char::is_whitespace) && !t.contains(['"', '*']) {
                phrases.push(t);
                format!("\"{t}\"")
            } else {
                a.clone()
            }
        })
        .collect();
    (query.join(" "), phrases)
}

/// Under `(no matches)`, when arguments became phrases: how to search for
/// any of their words instead, the reading of `nomd search "a b c"` that
/// an agent used to quoting may have meant.
fn phrase_hint(phrases: &[&str]) -> Option<String> {
    let quoted: Vec<String> = phrases.iter().map(|p| format!("\"{p}\"")).collect();
    let (what, verb) = match quoted.len() {
        0 => return None,
        1 => ("a phrase", "was"),
        _ => ("phrases", "were"),
    };
    Some(format!(
        "{} {verb} searched as {what}: an argument with spaces is one, its words in that \
         order. For any of the words, pass them as separate arguments, without quotes.",
        quoted.join(", ")
    ))
}

/// The triggers of `--when` (words) and `--when-cmd` (commands) (#202).
fn rule_triggers(words: &[String], commands: &[String]) -> Vec<nomd_core::RuleTrigger> {
    use nomd_core::RuleTrigger;
    words
        .iter()
        .map(|w| RuleTrigger::Words(w.trim().to_owned()))
        .chain(
            commands
                .iter()
                .map(|c| RuleTrigger::Command(c.trim().to_owned())),
        )
        .collect()
}

/// Says that the words of `always` rule `id` change nothing (#604).
fn unused_words_note(store: &Store, id: i64) -> Result<()> {
    if let Some(note) = store.unused_words_note(id)? {
        outln!("{note}");
    }
    Ok(())
}

/// A command trigger needs the hook on shell commands: added where nomd's
/// hooks are, and the note about it ([`hook::ensure_shell_hook`]).
fn ensure_shell_hook(root: &Path, db: &Path, triggers: &[nomd_core::RuleTrigger]) {
    if let Some(note) = hook::ensure_shell_hook(root, db, triggers) {
        outln!("{note}");
    }
}

/// The worktree's `.claude/settings.local.json` (personal, not committed),
/// where `init --hooks` installs the hooks, read before anything is made
/// (#375).
struct LocalSettings {
    /// The worktree's root, where an earlier nomd wrote the handoff skill too.
    root: PathBuf,
    path: PathBuf,
    /// What is in it; an empty object when there is no file, or nothing
    /// in it ([`hook::parse_settings`]).
    value: serde_json::Value,
    /// The file began with a byte order mark: written back with it, as
    /// Claude Code writes it back (#576).
    bom: bool,
}

impl LocalSettings {
    /// Refused, with nothing made or changed, when the hooks cannot go
    /// into it: a file that cannot be read, is not JSON, or is JSON of
    /// another shape (what [`hook::install`] refuses, tried on a copy).
    fn read(cwd: &Path) -> Result<Self> {
        let root = git::info(cwd).map_or_else(|| cwd.to_path_buf(), |g| g.toplevel);
        let path = root.join(".claude").join("settings.local.json");
        let (value, bom) =
            Self::parse(&path).context("the hooks were not installed, and nothing was changed")?;
        Ok(Self {
            root,
            path,
            value,
            bom,
        })
    }

    fn parse(path: &Path) -> Result<(serde_json::Value, bool)> {
        if !path.is_file() {
            return Ok((serde_json::json!({}), false));
        }
        let raw =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        let value = hook::parse_settings(&raw)
            .with_context(|| format!("{} is not valid JSON", path.display()))?;
        hook::install(&mut value.clone()).with_context(|| path.display().to_string())?;
        Ok((value, raw.starts_with('\u{feff}')))
    }
}

/// Adds the nomd hooks to the worktree's `.claude/settings.local.json`
/// ([`LocalSettings`]), keeping whatever else is there, and takes out the
/// handoff skill's file of an earlier nomd.
fn install_hooks(settings: LocalSettings, no_auto_memory: bool) -> Result<()> {
    let LocalSettings {
        root,
        path,
        value: mut settings,
        bom,
    } = settings;
    retire_handoff_skill(&root)?;
    let hook::Installed { added, converted } =
        hook::install(&mut settings).with_context(|| format!("updating {}", path.display()))?;
    // Claude Code's auto memory would be a second memory beside the
    // database. An explicit value already in the file is respected.
    let memory_off = no_auto_memory
        && settings.get("autoMemoryEnabled").is_none()
        && settings
            .as_object_mut()
            .map(|o| o.insert("autoMemoryEnabled".into(), false.into()))
            .is_some();
    if added == 0 && converted == 0 && !memory_off {
        outln!("hooks already installed: {}", path.display());
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    let mut text = if bom { "\u{feff}" } else { "" }.to_owned();
    text.push_str(&serde_json::to_string_pretty(&settings)?);
    text.push('\n');
    std::fs::write(&path, text).with_context(|| format!("writing {}", path.display()))?;
    if added > 0 {
        outln!("hooks installed: {}", path.display());
    }
    if converted > 0 {
        outln!(
            "{converted} nomd hook(s) moved to exec form (\"command\": \"nomd\" with \"args\"), \
             which Claude Code starts without a shell: {}",
            path.display()
        );
    }
    if memory_off {
        outln!("Claude Code auto memory turned off for this project (autoMemoryEnabled: false)");
    }
    outln!("MCP server, if not registered yet: claude mcp add --scope local nomd -- nomd mcp");
    outln!(
        "Claude Code reads MCP servers when a session starts: open a new session to get the \
         nomd tools (the hooks apply right away)"
    );
    Ok(())
}

/// Takes out the handoff skill's file an earlier `init --hooks` wrote: the
/// MCP server serves the skill now ([`skill`], #521). One that is not as
/// nomd wrote it stays, and is named.
fn retire_handoff_skill(root: &Path) -> Result<()> {
    match skill::retire_file(root)? {
        Some(skill::Retired::Removed(path)) => outln!(
            "skill file removed: {} (the MCP server serves it now, as /nomd:handoff: Claude Code \
             2.1.331 or newer)",
            path.display()
        ),
        Some(skill::Retired::Kept(path)) => outln!(
            "skill file kept, not as nomd wrote it: {} (the MCP server serves nomd's as \
             /nomd:handoff, Claude Code 2.1.331 or newer; delete the file if you do not want both)",
            path.display()
        ),
        None => {}
    }
    Ok(())
}

/// `nomd context --prompt ... --judge compare`: the mechanical selection,
/// then what each judge keeps of the entries sent to it, and its time.
fn compare_judges(store: &mut Store, prompt: &str, cwd: &Path, budget: usize) -> Result<()> {
    use nomd_core::context::DEFAULT_COUNTER;
    use std::time::Instant;
    let changed = git::changed_files(cwd);
    let plain = store.context_prompt(prompt, &changed, budget, &DEFAULT_COUNTER)?;
    outln!(
        "off    {:>7}  ~{} tokens injected, {} in full, {} as titles",
        "",
        plain.tokens,
        plain.injected,
        plain.indexed
    );
    // Each with the model the hook would give it (#377).
    let judges = [
        ("jev", relevance::named(relevance::Which::Jev)),
        ("haiku", relevance::named(relevance::Which::Claude)),
    ];
    let mut judged_shown = false;
    for (name, judge) in &judges {
        let judge = match judge {
            Ok(judge) => judge,
            Err(e) => {
                outln!("{name:<6} unavailable: {e}");
                continue;
            }
        };
        let start = Instant::now();
        let ctx = store.context_prompt_with(
            prompt,
            &changed,
            budget,
            &DEFAULT_COUNTER,
            Some(judge.as_ref()),
        )?;
        let secs = start.elapsed().as_secs_f64();
        if ctx.judged.is_empty() {
            outln!("judged: (nothing: no entry came only from weak signals)");
            return Ok(());
        }
        // Both judges get the same entries: listed once, before the first
        // that ran (Haiku's when Jev is unavailable).
        if !judged_shown {
            outln!("judged: {}", ctx.judged.join(" "));
            judged_shown = true;
        }
        match &ctx.judge_error {
            Some(e) => outln!("{name:<6} {secs:>5.1} s  failed: {e}"),
            None => {
                outln!(
                    "{name:<6} {secs:>5.1} s  keeps: {}  (~{} tokens injected)",
                    if ctx.kept.is_empty() {
                        "-".to_owned()
                    } else {
                        ctx.kept.join(" ")
                    },
                    ctx.tokens
                );
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_argument_with_spaces_is_a_phrase() {
        let q = |args: &[&str]| {
            let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
            let (query, phrases) = search_query(&args);
            let phrases: Vec<String> = phrases.into_iter().map(str::to_owned).collect();
            (query, phrases)
        };
        let none: Vec<String> = Vec::new();
        // Separate arguments: words, as before.
        assert_eq!(
            q(&["relevance", "judge"]),
            ("relevance judge".into(), none.clone())
        );
        // What the shell leaves of `"relevance judge"` (#365).
        assert_eq!(
            q(&["relevance judge"]),
            (
                "\"relevance judge\"".into(),
                vec!["relevance judge".to_owned()]
            )
        );
        assert_eq!(
            q(&[" banco de\tdados ", "lento"]),
            (
                "\"banco de\tdados\" lento".into(),
                vec!["banco de\tdados".to_owned()]
            )
        );
        // Spaces only around one word: still a word.
        assert_eq!(q(&[" parser "]), (" parser ".into(), none.clone()));
        // Its own quotes: the query syntax, whole, as the MCP tool takes it.
        assert_eq!(
            q(&["\"banco de dados\" lento"]),
            ("\"banco de dados\" lento".into(), none.clone())
        );
        // A prefix: words, since a phrase holds none.
        assert_eq!(q(&["config* parser"]), ("config* parser".into(), none));
    }

    #[test]
    fn the_hint_names_the_phrases() {
        assert_eq!(phrase_hint(&[]), None);
        let one = phrase_hint(&["relevance judge"]).unwrap();
        assert!(
            one.starts_with("\"relevance judge\" was searched as a phrase:"),
            "{one}"
        );
        let two = phrase_hint(&["a b", "c d"]).unwrap();
        assert!(
            two.starts_with("\"a b\", \"c d\" were searched as phrases:"),
            "{two}"
        );
        assert!(two.contains("separate arguments, without quotes"), "{two}");
    }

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

//! The command line: the commands, their arguments and help, and what a
//! refused one says.

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Result;
use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};
use nomd_core::{Kind, LinkKind, Status};

use super::harness::Harness;
use super::{calibrate, hook, mcp, round, similar, usage, web};

#[derive(Parser)]
#[command(
    name = "nomd",
    version,
    about = "Context manager for AI coding agents: project memory in SQLite, selected per message"
)]
pub(super) struct Cli {
    /// Database file. Default: `<git-common-dir>/nomd/state.db`, or
    /// `.nomd/state.db` outside git.
    #[arg(long, env = DB_ENV, global = true)]
    pub(super) db: Option<PathBuf>,

    #[command(subcommand)]
    pub(super) command: Command,
}

#[derive(Subcommand)]
pub(super) enum Command {
    /// Create the database (shared by every worktree of the repository).
    ///
    /// A new database starts with review before done on for tasks, bugs and
    /// debts (`nomd review off` turns it off); one already there keeps its
    /// setting.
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
    Add(AddArgs),
    /// Record a plan before it is carried out, from JSON: a task with the
    /// plan's text and each step a task under it, all or nothing (#905).
    ///
    /// Fields: `title` and `body` (the plan's text), required; `steps`, a
    /// list, each with a `title` and, if given, `body`, `after` (the steps
    /// it waits on, by their place, the first is 1; default: the one
    /// before it; `[]`: none), `files` and `tags` (default: the plan's);
    /// `priority` (0 to 4, the steps' too; default 2); `parent_id`;
    /// `files`; `tags` (topics, one to three). The steps are then items as
    /// any other: `nomd start` takes the next, `nomd update` corrects one.
    Plan {
        /// The JSON from this file (UTF-8, or UTF-16 with its byte order
        /// mark); default: the standard input.
        #[arg(long, value_name = "PATH")]
        input: Option<PathBuf>,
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
        /// Filter by status (repeatable): open, in_progress, review,
        /// awaiting_owner, blocked, done, discarded.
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
    /// Add or remove an item's file references: `nomd file 3 --add
    /// src/retry.rs --remove docs/DESIGN.md`.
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
    Status(StatusArgs),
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
    #[command(group(clap::ArgGroup::new("owner_answer").multiple(true)))]
    Answer {
        /// The item; without it, every item waiting on the owner, and every
        /// one they told to wait.
        id: Option<i64>,
        /// The letter of the alternative picked (a, b, ...).
        #[arg(conflicts_with = "release", group = "owner_answer")]
        choice: Option<String>,
        /// What the owner adds to the alternative or the release; alone,
        /// what they want instead of the alternatives (the proposal is made
        /// again).
        #[arg(long, requires = "id", group = "owner_answer")]
        text: Option<String>,
        /// The owner's go-ahead on an item they told to wait (an
        /// alternative that keeps it waiting): it goes back to work.
        #[arg(long, requires = "id", group = "owner_answer")]
        release: bool,
        /// With an answer: take the work in progress for this conversation;
        /// otherwise it goes back to the to-do list.
        #[arg(long, requires = "owner_answer")]
        start: bool,
    },
    /// Review before done (#553): which kinds need it in this project, and
    /// what is in review. On for tasks, bugs and debts in a database
    /// `nomd init` creates (#903).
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
    ///
    /// A refactoring round (`open --kind refactor`, #904) goes the same way
    /// over what to refactor, with a script ready (`guide`); its confirmed
    /// candidates become debts under the item it is for, done one at a time.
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
    /// copied there too, its files left where they are. The next session is
    /// told and converts them, reading each in parts.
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
    /// Run outside an agent's open session (a person at a terminal),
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
    /// Show the project's name, or give it one: what tells its `nomd web`
    /// from another project's, in the browser tab and at the top of every
    /// page. Without one, it is the name of the project's folder. A name
    /// given also opens the brief at the start of every session.
    Name {
        /// The new name: one line, 60 characters at most.
        #[arg(conflicts_with = "clear")]
        name: Option<String>,
        /// Remove the name given: back to the folder's.
        #[arg(long)]
        clear: bool,
    },
    /// Show the project brief (read at the start of every session), or
    /// replace it.
    Brief {
        /// The new brief.
        #[arg(long, conflicts_with_all = ["file", "clear"])]
        set: Option<String>,
        /// Read the new brief from this file: UTF-8, or UTF-16 with its
        /// byte order mark.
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
        /// Read the new objective from this file: UTF-8, or UTF-16 with
        /// its byte order mark.
        #[arg(long, conflicts_with = "clear")]
        file: Option<PathBuf>,
        /// Remove the objective.
        #[arg(long)]
        clear: bool,
    },
    /// The project's workflows: prompts saved once instead of written again
    /// at every session, as the one that empties the to-do list.
    ///
    /// The MCP server gives each as a prompt, which in Claude Code is a
    /// command (`/mcp__nomd__queue`); where the harness has no MCP prompts,
    /// ask the agent to follow `nomd workflow show queue`. How it is to be
    /// done (which model, one subagent at a time or several, review or not)
    /// is said in the text. nomd brings two, `queue` and `review`, and one
    /// saved under their name takes their place.
    Workflow {
        #[command(subcommand)]
        command: WorkflowCommand,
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
        /// Count these files too (code, a README), UTF-8 or UTF-16 with
        /// its byte order mark: shown, but the ratio comes only from what
        /// nomd injects.
        #[arg(long = "file", value_name = "FILE", num_args = 1..)]
        files: Vec<PathBuf>,
    },
    /// Archive a done or discarded item: out of the lists, not deleted.
    ///
    /// It leaves `ls`, the items page and the topic counts, and a new item
    /// is no longer compared with it. `show`, `search`, `ls --all` and a
    /// #N in a message still find it. Reopening it takes it out too.
    Archive {
        id: i64,
        /// Take it out of the archive; it stays done or discarded.
        #[arg(long)]
        undo: bool,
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
        /// injected texts, logged calls), the review rounds, the history and
        /// what no command writes again (the summary of an item, what tells a
        /// topic from another, the handoff of an ended session), rewriting
        /// those values, and, in a git repository, moves file references to a
        /// renamed file.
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
    /// The file name decides what each file becomes: CLAUDE/AGENTS/rules →
    /// `always` rules, one per list item or paragraph; TODO/backlog/roadmap,
    /// debt, bug → one item per list line (`[x]` or a "done" section closes
    /// it, unless it has open work under it; nesting makes subtasks);
    /// decision/adr → one decision per section (a file in an `adr` or
    /// `decisions` folder too, when it is numbered or its name says nothing);
    /// HANDOFF/progress/status → a past session's handoff (a "next step"
    /// section becomes its next step); brief/overview → the project brief
    /// (skipped when there is one already), or a note when it is too long for
    /// one; anything else → one note per section.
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
        /// (CLAUDE.md, TODO.md...), to compare token costs: UTF-8, or
        /// UTF-16 with its byte order mark.
        #[arg(long = "baseline", num_args = 1..)]
        baseline: Vec<PathBuf>,
    },
    /// Local web page over the database (rules, handoff, sessions, to-do,
    /// items with filters, rounds, topics, workflows, and docs of every
    /// command), on 127.0.0.1. It writes only through its forms: the owner's answers on
    /// Waiting on you, on an item's page its fields, status, links,
    /// archive and claim (#667), and on Rules each rule (#717) and on
    /// Workflows each workflow (#906), as this terminal writes.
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

/// `nomd add`: the fields of the MCP tool create_item.
#[derive(clap::Args)]
pub(super) struct AddArgs {
    /// One line: the details go in --body.
    pub(super) title: String,
    /// task, debt, decision, note or bug.
    #[arg(short, long, default_value = "task")]
    pub(super) kind: Kind,
    /// 0 (highest) to 4.
    #[arg(short, long, default_value_t = 2, value_parser = clap::value_parser!(u8).range(0..=4))]
    pub(super) priority: u8,
    #[arg(short, long)]
    pub(super) body: Option<String>,
    /// Read the body from this file, UTF-8 or UTF-16 with its byte
    /// order mark: a text with quotes, which Windows PowerShell 5.1
    /// splits when it is an argument.
    #[arg(long, value_name = "PATH", conflicts_with = "body")]
    pub(super) body_file: Option<PathBuf>,
    #[arg(long)]
    pub(super) parent: Option<i64>,
    /// File the item is about (repeatable): its path from the root of
    /// the repository, or from the current folder if it is there.
    #[arg(long = "file")]
    pub(super) files: Vec<String>,
    /// Tag (repeatable).
    #[arg(long = "tag")]
    pub(super) tags: Vec<String>,
    /// Keep the item even if its branch is discarded.
    #[arg(long)]
    pub(super) permanent: bool,
    /// Due date, YYYY-MM-DD: the start of a session warns when it is
    /// near or past.
    #[arg(long)]
    pub(super) due: Option<String>,
    /// Recurring: the due date moves this many days when reviewed
    /// (`nomd due ID --reviewed`), up to 3650. Needs --due.
    #[arg(long, requires = "due")]
    pub(super) every: Option<i64>,
    /// An item the judge read as the same thing that, looked at, is
    /// not (repeatable): create it anyway.
    #[arg(long = "not-same-as")]
    pub(super) not_same_as: Vec<i64>,
    /// A decision: your own reading of it against the project
    /// objective, with --objective-version. Required when no judge
    /// runs and the project has an objective (the refusal says so,
    /// with the objective); diverges creates it with a question to the
    /// owner, with a judge too.
    #[arg(long, value_enum, value_name = "READING")]
    pub(super) objective: Option<similar::Stance>,
    /// With --objective: the version of the objective you read it
    /// against, as `nomd objective`, the start of the session or the
    /// refusal shows it. A reading of another version (the objective
    /// changed since) is refused, with the objective as it is now.
    #[arg(long, requires = "objective", value_name = "VERSION")]
    pub(super) objective_version: Option<String>,
}

/// `nomd update` (#378): the fields of the MCP tool update_item.
#[derive(clap::Args)]
pub(super) struct UpdateArgs {
    pub(super) id: i64,
    /// New title, one line.
    #[arg(short, long)]
    pub(super) title: Option<String>,
    /// New body; with --append, the text to add.
    #[arg(short, long, group = "text")]
    pub(super) body: Option<String>,
    /// The body (with --append, the text to add) from this file: UTF-8,
    /// or UTF-16 with its byte order mark.
    #[arg(long, value_name = "PATH", group = "text")]
    pub(super) body_file: Option<PathBuf>,
    /// Add the text at the end of the body, after a blank line, instead
    /// of replacing it.
    #[arg(long, requires = "text")]
    pub(super) append: bool,
    /// Remove the body.
    #[arg(long, conflicts_with = "text")]
    pub(super) clear_body: bool,
    /// task, debt, decision, note or bug.
    #[arg(short, long)]
    pub(super) kind: Option<Kind>,
    /// 0 (highest) to 4.
    #[arg(short, long, value_parser = clap::value_parser!(u8).range(0..=4))]
    pub(super) priority: Option<u8>,
    /// New parent item.
    #[arg(long, conflicts_with = "clear_parent")]
    pub(super) parent: Option<i64>,
    /// No parent any more.
    #[arg(long)]
    pub(super) clear_parent: bool,
    /// Keep the item even if its branch is discarded; `--permanent
    /// false` undoes it.
    #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "true")]
    pub(super) permanent: Option<bool>,
    /// Topic to add (repeatable).
    #[arg(long = "add-tag", value_name = "TOPIC")]
    pub(super) add_tags: Vec<String>,
    /// Tag to remove (repeatable), applied before --add-tag.
    #[arg(long = "remove-tag", value_name = "TAG")]
    pub(super) remove_tags: Vec<String>,
    /// Repository-relative path to add as a reference (repeatable), or
    /// one from the current folder if the file is there.
    #[arg(long = "add-file", value_name = "PATH")]
    pub(super) add_files: Vec<String>,
    /// File reference to remove (repeatable), as `show` lists it;
    /// applied before --add-file.
    #[arg(long = "remove-file", value_name = "PATH")]
    pub(super) remove_files: Vec<String>,
    /// Due date, YYYY-MM-DD.
    #[arg(long, conflicts_with_all = ["clear_due", "reviewed"])]
    pub(super) due: Option<String>,
    /// Remove the due date (and the period).
    #[arg(long, conflicts_with = "reviewed")]
    pub(super) clear_due: bool,
    /// Period in days (recurring), up to 3650; 0 makes it a one-off.
    #[arg(long, conflicts_with = "reviewed")]
    pub(super) every: Option<i64>,
    /// A recurring item was reviewed: its due date moves on, in the
    /// same write as the rest (the body with what the review found).
    #[arg(long)]
    pub(super) reviewed: bool,
    /// Making an item a decision (--kind decision): your own reading of it
    /// against the project objective, with --objective-version and
    /// --item-version, as `nomd add` takes it. Required when no judge runs
    /// and the project has an objective (the refusal says so, with the
    /// objective and the item's text); diverges makes it a decision with a
    /// question to the owner, with a judge too.
    #[arg(long, value_enum, value_name = "READING")]
    pub(super) objective: Option<similar::Stance>,
    /// With --objective: the version of the objective you read it against.
    #[arg(long, requires = "objective", value_name = "VERSION")]
    pub(super) objective_version: Option<String>,
    /// With --objective: the version of the item's title and body you read
    /// (as the update leaves them), which the refusal shows with the text.
    /// A reading of a text another write changed since is refused, with
    /// the text as it is now.
    #[arg(long, requires = "objective", value_name = "VERSION")]
    pub(super) item_version: Option<String>,
}

/// `nomd status`: the options of the MCP tool set_status.
#[derive(clap::Args)]
pub(super) struct StatusArgs {
    pub(super) id: i64,
    pub(super) status: Status,
    /// One line. Required for `blocked`: what the item is waiting on.
    /// For `awaiting_owner`: the question for the owner. Returning work
    /// from review (`in_progress` or `open`): what the review found
    /// missing. Optional for `discarded`: why.
    #[arg(long)]
    pub(super) reason: Option<String>,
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
    pub(super) priority: Option<u8>,
    /// With `done` or `review`: what was done, fixed or implemented
    /// (commits, files), kept as the item's resolution. Required on a
    /// task, bug or debt, which is done only from in_progress (`nomd
    /// start`), or from review where the project turned review on
    /// (`nomd review`). Approving work in review: what the review
    /// checked.
    #[arg(long)]
    pub(super) summary: Option<String>,
    /// With `done` or `review` on a task, bug or debt, this or
    /// --no-notes is required: a note recorded from this work (`nomd
    /// add --kind note`, or one already on the subject complemented
    /// with `nomd update ID --append`), something worth keeping once it
    /// closes (a measurement, how something behaved, the cause of a
    /// defect). Repeatable; linked to it as related.
    #[arg(long = "note")]
    pub(super) notes: Vec<i64>,
    /// With `done` or `review`, instead of --note: why nothing in this
    /// work is worth keeping once it closes.
    #[arg(long)]
    pub(super) no_notes: Option<String>,
    /// With `awaiting_owner`, repeated for each alternative the owner
    /// picks from (two to eight, shown as a, b, ...): `label: what it
    /// means`, or only the label.
    #[arg(long = "choice")]
    pub(super) choices: Vec<String>,
    /// With `awaiting_owner`, the letter of an alternative that only
    /// defers the item (wait, not now), repeated for each: picked, the
    /// item is blocked with it as the reason, out of the to-do list.
    #[arg(long = "wait", value_name = "LETTER")]
    pub(super) waits: Vec<String>,
}

#[derive(Subcommand)]
pub(super) enum BranchCommand {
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
pub(super) enum MdCommand {
    /// Inventory of the worktree's markdown files (dry run by default).
    ///
    /// Every one moves to the archive with --apply, README included, but the
    /// agent harnesses' own configuration (.claude/skills, commands,
    /// agents...; .agents/skills; .kimi-code and .opencode skills, agents,
    /// commands, .opencode/skill/ and the other singular folders OpenCode
    /// still reads; at any depth), what --exclude names, files put back
    /// before, and a file that would not read whole as text (not UTF-8: save
    /// it as UTF-8 and scan again; UTF-16 with a byte order mark is read). The
    /// next session reads each by its content, not its name, and converts it
    /// into the database. Files stay archived: `nomd md restore` puts one
    /// back.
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
pub(super) enum RuleCommand {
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
pub(super) enum TopicCommand {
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

#[derive(Subcommand)]
pub(super) enum WorkflowCommand {
    /// List the workflows, each with the first line of its text.
    Ls,
    /// Print a workflow's text, for an agent to follow.
    Show { name: String },
    /// Save a workflow, in place of the one with its name.
    Set {
        /// What it is called by: lowercase letters, digits and hyphens.
        name: String,
        /// Its text: what the agent is told, as you would write it.
        #[arg(long, conflicts_with = "file", required_unless_present = "file")]
        text: Option<String>,
        /// Read the text from this file: UTF-8, or UTF-16 with its byte
        /// order mark.
        #[arg(long)]
        file: Option<PathBuf>,
    },
    /// Remove a saved workflow; one nomd brings goes back to its text.
    Rm { name: String },
}

#[derive(Subcommand)]
pub(super) enum ReviewCommand {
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

/// A count of 1 or more (#380), with a message clap's open range would
/// write as `1..18446744073709551615`.
pub(crate) fn at_least_one(s: &str) -> Result<usize, String> {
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

/// The environment variable that gives the database, as `--db` does.
pub(super) const DB_ENV: &str = "NOMD_DB";

/// The database [`DB_ENV`] gives, as clap takes it: empty is not set (#289).
pub(super) fn db_from_env() -> Option<PathBuf> {
    std::env::var_os(DB_ENV)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// The command line: the derive's parser, with each command's examples in
/// its --help. `NOMD_DB` set but empty counts as not set (#289): what
/// `export NOMD_DB=` or `"NOMD_DB": ""` in Claude Code's settings mean is
/// the default database, not the empty `--db` clap would refuse. With the
/// command's name (`show`, `rule add`), for the session's log (#499).
pub(super) fn parse() -> Result<(Cli, String), clap::Error> {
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
pub(super) fn refused(e: &clap::Error) -> ExitCode {
    match hook::invoked(std::env::args_os()) {
        Some(event) if e.use_stderr() => {
            let harness = hook::invoked_harness(std::env::args_os());
            hook::refused(e, event.as_deref(), harness.as_ref())
        }
        Some(_) => e.exit(),
        None => hook::bare(e, db_from_env()).unwrap_or_else(|| e.exit()),
    }
}

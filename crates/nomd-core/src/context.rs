//! Context selection: what the hooks inject into the agent's conversation.
//! `nomd context [--prompt TEXT]` prints what would be injected, without
//! recording anything.
//!
//! # Start of a session (`Store::context_start`, `START_BUDGET`)
//!
//! In this order: the usage guide (`GUIDE`), the current time, local and
//! UTC (`Store::now_line`, #119), one line of what is overdue or due
//! within `DUE_WINDOW_DAYS` (`Store::due_soon`, #122), the markdown files
//! archived and still to convert (`Store::md_pending_line`, #133), the
//! project brief with the objective below it (#668, `Store::project_text`:
//! one piece, which `Store::brief_given` tells as given), the
//! `always` rules, the pending handoffs (newest first, each with its age),
//! one line per other
//! open session without a handoff, then one title line per item in
//! progress, waiting on something outside (`blocked`) and to do. The first
//! two say since when and how long (`since 2026-12-06, 2 days`, from the
//! last status change); the to-do list ends with one line for the items
//! waiting on another item, which the list leaves out (#120:
//! `Store::waiting_on_items`). Dates cost a few tokens a line, so the
//! to-do lines and the per-prompt items go without, except decisions and
//! notes, which say when they were recorded. The to-do
//! list brings at least `START_TODO_MIN` items (every P0/P1 one if there
//! are more), most urgent first, then oldest (the order of `Store::todo`),
//! under a heading that says how many of how many (#95); `nomd web` shows
//! the same list on its Start tab (`Store::start_todo`, #98). A worktree
//! with a focus (`Store::focus`, #167) lists only the items of its topics,
//! names the focus in the heading and says how many it left out; rules,
//! the brief and the handoffs have no topic and always come. The focus is
//! chosen by whoever sets up the worktree, never inferred from a message
//! (#75 still holds for the per-prompt injection).
//!
//! What was recorded is read whole (#172): the guide, the time, the brief,
//! the `always` rules, the pending handoffs and the open sessions are
//! never cut. `START_BUDGET` holds the brief, the objective and the pending
//! handoffs together, and it is checked when they are written:
//! `Store::set_brief`, `Store::set_objective` and `Store::record_session`
//! refuse what would go past it, and the
//! automatic handoff is cut to fit when written (`Writer::auto_handoff`),
//! or written closed when the room left cannot hold a useful one (#286).
//! A branch's discard puts back the handoffs from elsewhere it closed even
//! past the budget (#345, [`branch`](crate::branch)): the budget is a guide,
//! held where someone chooses what to write, and what the start cannot fit
//! under the harness's limit is left out whole and named (see below).
//! Only the title lines, a listing and not a record, have a room of their
//! own: what the budget has left, and at least `START_TITLES_MAX` percent
//! of it. The closing lines say, per section, how many did not fit and
//! where they are listed (#310): `list_rules` for the rules, `list_items`
//! by status for the items in progress or waiting on something outside,
//! `todo` for the to-do items; a line about several items (what waits on
//! another, how many are outside the focus) is named, not counted as an
//! item. Those items come
//! as titles only (#92): the agent calls `show` for one it needs, and a
//! message about one still brings its body. The title lines are recorded
//! as `title_only` (see below). A resume in the same epoch (`Store::context_resume`)
//! brings only the rules and handoffs not given yet, or changed since
//! (a handoff rewritten after it was given, #309, but for a model's
//! rewrite of a draft, #333): the conversation still has the rest.
//! The MCP tool `todo` does not send again what this put in the
//! conversation (`Store::brief_given`, `Store::handoff_given`), and sends
//! what it did not, recorded as given: the brief, the handoffs and, when
//! the MCP server's instructions only point to the guide
//! ([`GUIDE_POINTER`]), the guide (`Store::guide_given`). A start that
//! never came (the SessionStart hook failed or timed out, and the message
//! hook opened the session) has given none of them (#257): the message
//! hook says so once per epoch and sends the agent to `todo`, and the
//! `always` rules come with the message's context, as always. A start
//! that the message hook waited for no more, before it decided to give its
//! context, gives none of them either (#700, the hook's): it would reach
//! the conversation a turn late; so does one that finds, when it would
//! record its context, that the message hook already said it did not come
//! (#707). A start that began after that notice (`Store::missed_start_since`)
//! is of a later process, and gives them: what a start recorded as given is
//! given, for `todo` too. A notice whose hook ended before writing it
//! (`Store::missed_start_told`) is told again by the next message.
//!
//! Claude Code passes a hook's text on whole up to 10,000 characters;
//! past that the agent gets a file path and the first 2,000 characters,
//! and is not asked to read the file (#127). So the start stays under
//! `START_CHARS` ([`utf16_len`]), the start hook's notes included (#244).
//! Codex passes on about 2,500 tokens, which it counts as a quarter of the
//! text's bytes of UTF-8, and past that gives a preview and the path of
//! the whole: there the start stays under `START_CHARS` bytes (#649). The
//! harness that runs the hook says which ([`HookLimit`]).
//! The title lines come last and give way first. A recorded piece that
//! still does not fit (a pending handoff, an `always` rule, even the
//! brief) is left out whole, never cut: it is not recorded, so nothing
//! counts it as given, and the closing lines, which always fit in the room
//! kept for them (`START_TAIL_CHARS`), name it and where it is (by id, the
//! first `LEFT_OUT_IDS` of a kind, then how many more, if any: a discard
//! may put back any number of handoffs, #345): `todo` brings the brief
//! and the handoffs this conversation was not given, and the next message
//! brings the `always` rules it was not given. An automatic handoff
//! recorded closed, with no room beside the pending ones, is only named, in
//! one line below them, while one of these is pending
//! (`Store::handoffs_crowded_out`, #489).
//!
//! # Each prompt (`Store::context_prompt`, `PROMPT_BUDGET`)
//!
//! Every item gets a score from the signals (`Signal`):
//!
//! | Signal | Points |
//! |---|---|
//! | `#N` cited | `CITED` (brings even a closed or archived item) |
//! | a path in the prompt matches the item's `refs` | `PATH_IN_PROMPT` |
//! | a path only in the git diff (`git status`, untracked included) | `PATH_CHANGED` |
//! | full-text match | `TEXT` × (BM25 / best BM25), see below |
//! | open blocker of a relevant item | +`BLOCKER` |
//! | parent of a relevant item | +`PARENT` |
//!
//! An item enters at `THRESHOLD`. Closed tasks, debts and bugs, and
//! discarded and archived items, only enter when cited; the full-text
//! search leaves them out before it ranks (#249), so they neither take the
//! `TEXT_CANDIDATES` places nor set the best BM25 score (closed work never
//! leaves the index). A text match counts only if its
//! ratio is at least `TEXT_MIN_RATIO` **and** the item has at least two
//! of the prompt's terms (or the only one), or a matching term is written
//! in its title as a name (two capitals, or a letter next to a digit:
//! PostgreSQL, FTS5): one common word alone is noise. Paths match by suffix
//! (`store.rs` matches `crates/nomd-core/src/store.rs`; `file.rs:42` and
//! `file.rs:42:7`, line and column, count as `file.rs`).
//!
//! Priority and in-progress bonuses only reorder; they are not signals
//! (#250). The signals' points alone decide what reaches `THRESHOLD`:
//! what goes to the judge, which items bring their blockers and parent,
//! and what enters; they are the score recorded with the entry
//! (`injections.score`). The bonuses, +(4 − P) × `PRIORITY_STEP` and
//! +`IN_PROGRESS` for an item `in_progress`, then order what passed, in
//! the judge's list and in the text. So a text match alone enters from a
//! ratio of `THRESHOLD` / `TEXT` (0.4) whatever the item's priority;
//! between `TEXT_MIN_RATIO` and that, it only adds to another signal (in a
//! claim, to shared topics).
//!
//! **Relevance judge** (`Store::context_prompt_with`, [`RelevanceJudge`]).
//! Words are a weak signal: a one-word message like "continuar" matches
//! every item that says "continua", and two common words of the project
//! match half the database. Entries brought only by a text match or a
//! changed file (`weak`), that would enter and the session was not given
//! yet, go to a judge with the message and the newest handoff (up to
//! `JUDGE_MAX` items and as many rules, strongest first). The message is
//! masked first ([`crate::secrets::mask`], #389), whoever calls: a key in
//! it goes to the judge as `[secret: <kind>]`, and the selection is made
//! from the masked text, as the message hook, which masks before it
//! records, makes it. When it answers,
//! every weak entry it did not keep stays out, those past the cap included;
//! blockers and parents then come only for what is left. An item it left
//! out that is the blocker or parent of one that stays comes back by that
//! signal alone, recorded without the match the judge refused, and is not
//! listed as left out (`Context::dropped`, #303). A weak entry the session
//! was given already is not judged, since it is not given again, and
//! brings no blocker or parent either, even when there is nothing else to
//! judge and the judge is not called (#312). What it keeps
//! goes in with the `judged` signal too, so the metrics split the judge's
//! hits and noise from entries that went in without one. A `#N` or a path
//! the user wrote is never judged. If the judge fails, the mechanical
//! selection stands (`Context::judge_error`), and the weak entries it was
//! to decide on go in with the `judge_failed` signal: the metrics tell
//! them from entries no judge was asked about (#291). The binary picks the
//! judge (`relevance.rs` in the `nomd` crate), and the message hook tells
//! the conversation once that it failed ([`Piece::JudgeFailed`]).
//!
//! Rules per prompt: `always` rules not yet given, path-scoped rules whose
//! glob matches a path in the prompt (8) or in the diff (4), and
//! `global`/`project` rules found by the search under the same criterion.
//! For rules, the diff includes the files of the commits not pushed yet
//! (`git::unpushed_files`, #170): the work a rule is about does not end at
//! the commit. The start lists every rule that is not `always` in one line
//! (the start of its text, recorded as `title_only`), so it is known even
//! when no message points at it.
//!
//! A rule's triggers bring it at the right moment (#202, `rules.triggers`,
//! the `trigger` signal, 8, strong: no judge). Its words or phrases come
//! when the message has them, by their stems and in order
//! (`words_trigger`), whatever the search ranking made of the rule's own
//! text (the release rule of #170). Its command patterns come before the
//! agent runs a matching shell command ([`command_matches`]): the
//! PreToolUse hook on shell commands (Bash, PowerShell, Monitor, #264)
//! calls [`Store::context_command`], the one moment of a `/goal` with no
//! message from the owner. A pattern matches each command the line runs,
//! as Bash or PowerShell chains them ([`Shell`], #458): after `;`, `&&`,
//! `|`, a new line, `then`, `do` or inside `if ($?) { … }`, and never in
//! quoted text, a comment or a here-document. So a pattern with one of
//! these separators (`curl * | sh`) or a keyword in front never matches,
//! and `create_rule` and `set_rule_triggers` refuse it
//! (`command_pattern_problem`, #332). That hook runs
//! before every shell command, so outside Claude Code (where it also says
//! whose each nomd in the command is, #688) it is installed only when a
//! rule has a command trigger. It finds the database without git, and costs a process
//! and a read of the rules (measured on Windows in December 2026, release
//! build, the real database: 24 ms median, 26 ms p90, against 16 ms for
//! the bare process; each git call would add about 40 ms).
//!
//! What does not fit in the budget becomes an index line (title and id, up
//! to `INDEX_MAX`, then "… and N more"), so it can come in full with a
//! later prompt. A rule's index line is its id, scope and the start of its
//! text, as in the start's list (#251): its whole line did not fit, so it
//! would not fit as an index line either, and the rule would never be
//! named. The index heading then points at `list_rules`, since `show`
//! takes an item's number. A rule with a command trigger fits alone in
//! `COMMAND_BUDGET` (`command_cost`): `create_rule` and
//! `set_rule_triggers` refuse a command trigger on a rule that does not,
//! which would only ever come as its index line before the command (the
//! budget is checked when written, as the start's is, #172).
//!
//! An item's body is never cut (#174): it comes whole, or, past
//! `BODY_MAX_CHARS`, the item comes as its title line with the body's size,
//! recorded as `title_only`, so `show` brings it whole. A body cut short
//! made the agent call `show` with `full`, and its start came twice.
//!
//! The budget is the whole text's (#154): the preamble (the guide, at the
//! start) counts from the beginning, and an index line goes in only while
//! it fits. Only the lines that say a list was cut ("… and N more", "did
//! not fit the budget") may go past it. The start is different: what was
//! recorded goes in whole there (#171, #172; see above).
//!
//! # Claiming an item (`Store::context_claim`, `CLAIM_BUDGET`)
//!
//! The MCP tool `claim` answers with the decisions and notes the work on
//! the item needs (#97), one title line each, under a heading, after its
//! confirmation. Candidates: linked either way (`CITED`, never judged),
//! sharing a file reference (`CLAIM_SAME_FILE`) or a topic
//! (`CLAIM_SAME_TOPIC` each), and the full-text match of the item's title
//! and start of body, among decisions and notes only, neither discarded nor
//! archived, as for a prompt.
//! Those reaching `THRESHOLD` and not given to the session in this epoch
//! (in full or as a title) go, but the linked ones, to the relevance judge
//! as "Work on #N: title. body"; what it does not keep stays out, and if it
//! fails the mechanical ranking stands. At most `CLAIM_MAX` lines. They
//! are recorded as pulled title lines (`via` `MCP claim`): in the session's
//! history, neither hit nor noise. A claim that brings none says so, and
//! that line is recorded too (piece `claim`), so the history tells an
//! empty claim from one never made.
//!
//! What a claim is for (#46, #214): it keeps one session on a piece of
//! work, atomically, so parallel sessions do not take the same task; the
//! list of related decisions and notes (#99) rides on it because claiming
//! is when work starts. Only tasks, bugs and debts are claimed: decisions
//! and notes are knowledge, not worked on, and a claim on one is refused
//! (`set_status in_progress` on one claims nothing). Another session's
//! claim also keeps the item's status to it (#224).
//!
//! Hints (#221, `Store::hint_once`): one line where the agent picks its
//! next step, in the MCP tools' answers, once per conversation (its
//! context epoch, its subagent apart): `HINT_START` after `show` of an
//! open task, bug or debt it does not hold; `HINT_DONE` when work starts
//! (`start`, `claim`, `set_status in_progress`); `HINT_REVIEW` when a
//! review starts (`start` with review), which says that Jev picks the
//! priority of what is left from what is missing, and that a return gives
//! one to decide it instead (#659, #691). Recorded as pulled text (pieces
//! `hint-start`, `hint-done`, `hint-review`) with its tokens. They remind;
//! what can be required is (`start`, done with a summary, #215). Not a
//! hint, so said at every `start`: the priority of work returned from
//! review, Jev's pick as such, and otherwise to reassess it (#659).
//!
//! Work need not go through `claim` (#175): an agent may read the item
//! with `show` and start. So the first `show` of an open task, bug or
//! debt in a context epoch (`Store::show_brings_related`) brings the same
//! list after the item (`via` `MCP show`), unless this conversation holds
//! the claim; and `set_status in_progress` on an item no one holds claims
//! it and brings the list (`via` `MCP set_status`). The same candidates
//! and deduplication apply (`Store::context_related`): whatever the claim
//! or an earlier show already listed is not listed again.
//!
//! # What is recorded
//!
//! Everything a context puts into the conversation goes to `injections`,
//! in order, with the exact text that went in (`injections.text`), which
//! the session page shows: the records of one context add up to its text
//! (#103; `Builder::emit` is the one way into it). An entry about an item,
//! rule or handoff names it; any other piece (the guide, a heading, the
//! brief, an open session, a note) is `target_type = 'text'`, named by
//! `injections.piece` (every name in [`Piece`]). Text said outside a
//! context (the start's `nomd verify` notes, the Stop hook's request, the
//! MCP server's instructions) goes in through `Store::record_text`. Such pieces count as tokens in
//! `nomd stats`, never as hit or noise, and never as given. A title line (the start's item lists, an index line) is recorded
//! with `title_only`: it does not count as given, so it neither blocks a
//! later full injection nor counts as hit or noise (`metrics.rs`).
//!
//! # Deduplication by context epoch
//!
//! A conversation is a session's main one or one of its subagents'
//! (`Actor::agent`, `injections.agent` and `events.agent`; #146): a
//! subagent shares the session but starts with nothing, so "given" and
//! "written here" below go by session and conversation, and a change made
//! in another conversation of the session counts as a change from
//! elsewhere.
//!
//! `sessions.context_epoch` starts at 0 and advances when the conversation
//! loses what was injected (a compaction: the SessionStart hook after it
//! marks it next to every database it may work in, before it opens any,
//! and whichever process of the session opens the database first (that
//! hook, or if it fails before, another hook, the MCP server, the nomd
//! the agent runs) takes the mark and advances the epoch, once per
//! compaction, which `compactions` records, #449; not the PreCompact
//! hook, which may come long before the compaction or with none after
//! it).
//! Nothing already in `injections` for this session and epoch is injected
//! again, unless the item or rule changed since (by its events, the item's
//! tags and references included, which do not move `updated_at`) by another
//! session or outside any: a change this session made itself (an update,
//! a claim, a tag) is already in its conversation. What the agent pulled
//! with `show` counts as seen. An item the session itself created in the
//! current epoch, or a rule it created or switched on or off there, with
//! no change from another session since, is not injected into it; a later
//! compaction (`sessions.context_reset_at`) brings it back.
//!
//! "Since" goes by event id, not by time: times have one-second
//! resolution, and a change in the same second as a delivery could not be
//! told before or after it. Each delivery records the last event that
//! existed before its text was read (`injections.seen_event`, from
//! `Store::event_mark`), and each compaction the last event before it
//! (`sessions.context_reset_event`); event ids follow the commit order and
//! never tie. Rows recorded before those columns compare by time.
//!
//! An item that did change since it was given in this epoch comes as its
//! changes only (#128): the conversation still holds the old version, and
//! nothing in Claude Code removes it (#127), so sending the whole item
//! again would leave two versions in it. `render::changes` writes the
//! fields from their first old value to their last new one, the body as a
//! line diff, and the tags, files and links added or removed, from the
//! events after the last time it was given (`Store::item_given_at`). `show`
//! does the same (`Store::show_text`): an item the conversation has comes
//! as its changes, or one line saying nothing changed, unless the full
//! item or its history is asked for, or the command may be another
//! conversation's (#720, `shell_calls.rs`). So does `start` (#493), whose
//! changes then include its own claim. After a compaction or a `/clear` the
//! epoch is new, nothing counts as given, and the item comes whole.
//!
//! Every injection records the signals that brought it (`injections.signals`),
//! which feeds the hit/read/noise/miss metrics per signal (`metrics.rs`).
//! The weights here are tuned from those numbers.
//!
//! # The token estimate
//!
//! Tokens are characters over a ratio ([`DEFAULT_COUNTER`]): no network
//! and no key on the way of a message. The tokenizer changes with the
//! model, so the ratio is measured again now and then, by hand (#227):
//! `nomd calibrate` shows what it would count, and `nomd calibrate --send
//! --model MODEL`, with a key of the Claude Console in
//! `ANTHROPIC_API_KEY`, counts samples of `injections.text` with the API's
//! `count_tokens` and says the error by kind of text and the ratio to
//! write in [`DEFAULT_COUNTER`], whose comment keeps the date and the
//! model.

use std::collections::{BTreeSet, HashMap};
use std::fmt::Write as _;
use std::path::Path;
use std::time::SystemTime;

use globset::{Glob, GlobMatcher};
use rusqlite::{Connection, OptionalExtension, params};

use crate::draft::epoch_ms;
use crate::model::{Item, Kind, Rule, RuleTrigger, Status};
use crate::search::{any_of, name_terms, terms};
use crate::{Error, ItemFilter, Result, Store, TodoView, render};

/// Estimates how many tokens a text costs. Behind a trait so a real
/// tokenizer can replace the estimate.
pub trait TokenCounter {
    fn tokens(&self, text: &str) -> usize;
}

/// `chars / ratio`, rounded up.
#[derive(Debug, Clone, Copy)]
pub struct CharRatio(pub f64);

impl TokenCounter for CharRatio {
    fn tokens(&self, text: &str) -> usize {
        (text.chars().count() as f64 / self.0).ceil() as usize
    }
}

/// 2.0 characters per token, calibrated on 25/12/2026 with
/// `claude-opus-5-6` (Haiku 5.5 and Sonnet 5.6 gave the same numbers) on
/// what nomd injected in this repository, about 6,000 characters a sample
/// (#785): handoffs came to 2.08 to 2.22 characters per token, items 2.20
/// to 2.46, the brief, the rules and the title lines 2.28 to 2.51, nomd's
/// own English 2.56 and up; Rust code 2.73, the English README 2.84.
/// Portuguese full of names, ids and paths tokenizes worst, and going over
/// the budget is worse than staying under, so the ratio sits just under
/// the lowest sample. It was 2.2 from 07/12/2026, and 3.0 before.
/// `nomd calibrate` measures it again (see the module doc).
pub const DEFAULT_COUNTER: CharRatio = CharRatio(2.0);
/// The brief with the objective (#668) and the pending handoffs together,
/// as the start of a session shows them: checked when they are written,
/// never cut when read (#172). A guide, not a ceiling on a branch's
/// discard, which puts back the other branches' handoffs it closed even
/// past it (#345).
pub const START_BUDGET: usize = 3500;
pub const PROMPT_BUDGET: usize = 2000;
/// Claude Code passes a hook's `additionalContext` on whole up to 10,000
/// characters; past that it saves the text to a file and gives the agent
/// the path and the first 2,000 characters, without asking it to read the
/// rest (#127, #244). The start of a session stays under this many
/// characters ([`utf16_len`]), the start hook's `nomd verify` notes
/// included, with room to spare: Portuguese text, about 2% of it
/// accented, stays under 10,000 even counted in UTF-8 bytes.
pub const START_CHARS: usize = 9_500;
/// Room kept under the start's characters, while what was recorded is
/// placed, for the closing lines (what was left out and where it is,
/// always said): the most they take (#244). The closing lines on the
/// title lines that did not fit are measured from the titles and kept on
/// top of it (#310).
const START_TAIL_CHARS: usize = 700;
/// Ids the start names per kind of what it left out, at most; past that
/// the closing lines say how many more (#345; with none past it, no
/// count), and [`GUIDE`] says so with this number. They stay in `START_TAIL_CHARS` however many were left
/// out: a branch's discard puts back any number of handoffs, even past
/// `START_BUDGET`. Nothing is lost: `todo` brings every handoff the
/// conversation was not given, and `list_rules` every rule.
pub const LEFT_OUT_IDS: usize = 8;

/// A text's length as Claude Code measures it: JavaScript's, in UTF-16
/// units (a character outside the BMP counts two).
pub fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// What the harness that runs the hooks passes on whole of a hook's text,
/// and how it measures it (#244, #649): the start stays under
/// [`START_CHARS`] of its measure ([`HookLimit::len`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HookLimit {
    /// 10,000 characters as JavaScript counts them ([`utf16_len`]); past
    /// that the agent gets a file path and the first 2,000 characters.
    #[default]
    ClaudeCode,
    /// About 2,500 tokens by default (a hook's `additionalContextLimit`
    /// changes it), each counted as 4 bytes of UTF-8: 10,000 bytes. Past
    /// that the agent gets the head and tail of the text and the path of
    /// the whole (Codex's `output_spill.rs`, rust-v0.178.0). Accented
    /// Portuguese takes two bytes a letter, Chinese three: measured in
    /// characters, the start would go past it.
    Codex,
}

impl HookLimit {
    /// `text`'s length in this harness's measure.
    pub fn len(self, text: &str) -> usize {
        match self {
            HookLimit::ClaudeCode => utf16_len(text),
            HookLimit::Codex => text.len(),
        }
    }

    /// The limit, as the start's closing lines name it.
    fn named(self) -> &'static str {
        match self {
            HookLimit::ClaudeCode => "the 10,000 characters Claude Code passes on in full",
            HookLimit::Codex => "the 2,500 tokens Codex passes on in full",
        }
    }
}

// Scores (tuned in Phase 6 from the injection metrics).
const CITED: f64 = 100.0;
const ALWAYS_RULE: f64 = 50.0;
const PATH_IN_PROMPT: f64 = 8.0;
const PATH_CHANGED: f64 = 4.0;
/// A rule's trigger matched (#202): the owner named what the rule is for,
/// or the agent is about to run it. Strong, as a path the owner wrote:
/// the judge does not overrule it.
const TRIGGER: f64 = 8.0;
const TEXT: f64 = 5.0;
/// A text match counts only if its BM25 score is at least this fraction of
/// the best one among the items that may enter (#249).
const TEXT_MIN_RATIO: f64 = 0.25;
const BLOCKER: f64 = 6.0;
const PARENT: f64 = 4.0;
const PRIORITY_STEP: f64 = 0.3;
const IN_PROGRESS: f64 = 0.5;
const THRESHOLD: f64 = 2.0;

const MAX_TERMS: usize = 48;
/// How much of the message is kept with its injections (`injections.message`).
const MESSAGE_CHARS: usize = 120;
const TEXT_CANDIDATES: usize = 30;
/// An item's body comes whole up to this many characters; past it, only
/// its title line, and `show` brings it (#174). A body cut short made the
/// agent call `show` with `full`, and its start came twice.
const BODY_MAX_CHARS: usize = 3000;
const INDEX_MAX: usize = 12;
/// Claiming an item (#97): a decision or note sharing a file reference, or
/// one topic, with it (a link counts `CITED`, text as for a prompt).
const CLAIM_SAME_FILE: f64 = 4.0;
const CLAIM_SAME_TOPIC: f64 = 0.75;
/// Title lines a claim brings, at most, and their budget.
const CLAIM_MAX: usize = 8;
const CLAIM_BUDGET: usize = 600;
/// Characters of a rule that is not `always` in the start's index (#170).
const RULE_INDEX_CHARS: usize = 100;

/// To-do titles at the start of a session, at least (every P0/P1 if more).
const START_TODO_MIN: usize = 5;
/// The title lines of the start of a session get at least this percent of
/// its budget, past it if need be (#98).
const START_TITLES_MAX: usize = 25;
/// The start warns of what is due within this many days, or overdue (#122).
const DUE_WINDOW_DAYS: i64 = 3;
/// Items listed with their state in the PreCompact instructions (#129).
const COMPACT_ITEMS_MAX: usize = 30;

/// The start of the PreCompact instructions (#129); the item lines follow.
const COMPACT_INSTRUCTIONS: &str = "\
nomd: this conversation has items of the project's nomd database (#N). \
The database keeps them whole, and nomd sends an item again after the \
compaction when it is relevant. In the summary, name each item that \
matters to the work by its number and title, with what the work needed \
from it and its current state below. Do not copy item bodies, and do not \
rebuild an item from the versions or the changes (\"changed since you got \
it\") earlier in the conversation: they may be out of date. Current state:
";
/// At most this many items, and this many rules, go to the judge.
const JUDGE_MAX: usize = 12;
const JUDGE_BODY_CHARS: usize = 400;
const JUDGE_HANDOFF_CHARS: usize = 700;

/// What to inject, formatted to print.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Context {
    /// Empty when there is nothing new to say.
    pub text: String,
    pub tokens: usize,
    /// Entries injected in full (recorded in `injections`).
    pub injected: usize,
    /// Entries that did not fit and went to the title index.
    pub indexed: usize,
    /// Entries sent to the relevance judge (`#12`, `R3`).
    pub judged: Vec<String>,
    /// Those the judge kept: its answer.
    pub kept: Vec<String>,
    /// The weak entries the judge left out that stay out, those past the
    /// cap included. One it left out that came back as the blocker or
    /// parent of an entry that stays is in neither list (#303).
    pub dropped: Vec<String>,
    /// The judge failed: the mechanical selection stood, and the entries
    /// it was to decide on carry [`Signal::JudgeFailed`].
    pub judge_error: Option<String>,
    /// The judge was not asked, having too little time left
    /// ([`RelevanceJudge::declines`]): the selection went as without one.
    pub judge_declined: Option<String>,
    /// How long a message's judge took to answer, or to fail; `None` when
    /// it was not asked (#503).
    pub judge_took: Option<std::time::Duration>,
}

crate::model::str_enum!(
    /// A piece of text about no entry (`injections.target_type = 'text'`),
    /// by the name `injections.piece` keeps: every one that the contexts
    /// built here, the hooks and the MCP server record, in one list for who
    /// writes them and who reads them (the session's history names each,
    /// #406). Entries recorded by an older or newer nomd may name one that
    /// is not here.
    Piece {
        /// nomd's usage guide: the start context opens with it, the
        /// SubagentStart hook gives a subagent its own, and `todo` brings
        /// it to a conversation whose start never came (#257).
        Guide => "guide",
        /// The opening line of a context that does not open with the
        /// guide: a resumed start's, a message's, a command's.
        Preamble => "preamble",
        /// A section's heading, or the index's.
        Heading => "heading",
        /// A line of the index about no entry, or its "... and N more".
        Index => "index",
        /// The current time, at the start.
        Now => "now",
        /// What is overdue or due soon, at the start (#122).
        Due => "due",
        /// The markdown files archived for conversion still waiting, at
        /// the start (#133).
        Md => "md",
        /// The project brief: the start's, or `todo`'s.
        Project => "project",
        /// A session running in parallel, at the start.
        OpenSession => "open session",
        /// A summary line of the start's title lists: how many wait on
        /// another item.
        Waiting => "waiting",
        /// The start's closing lines: what was left out and where it is.
        Note => "note",
        /// The start's `nomd verify` notes.
        Verify => "verify",
        /// The message hook's notice that the session's start did not come.
        MissedStart => "missed start",
        /// The message hook's notice that the relevance judge failed
        /// (#291): once per context epoch, with the reason. The metrics
        /// count the messages it failed on by it and by
        /// [`Signal::JudgeFailed`].
        JudgeFailed => "judge failed",
        /// The Stop hook's request.
        Stop => "stop",
        /// The PreCompact hook's instructions.
        Compact => "compact",
        /// The MCP server's instructions.
        Instructions => "instructions",
        /// A claim's line saying it brought nothing related (#175).
        Claim => "claim",
        /// The hint after `show` of an open task, bug or debt (#221,
        /// [`HINT_START`]).
        HintStart => "hint-start",
        /// The hint when work starts (#221, [`HINT_DONE`]).
        HintDone => "hint-done",
        /// The hint when a review starts ([`HINT_REVIEW`]).
        HintReview => "hint-review",
    }
);

/// An entry the relevance judge decides on: `key` is `#12` for an item,
/// `R3` for a rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub key: String,
    /// The item's kind, or `rule`.
    pub kind: String,
    pub title: String,
    /// The start of the body (empty for a rule: its text is the title).
    pub text: String,
}

/// What the judge reads: the user's message, the newest handoff (what the
/// conversation is probably continuing) and the candidates.
#[derive(Debug, Clone, Copy)]
pub struct RelevanceAsk<'a> {
    pub message: &'a str,
    pub handoff: Option<&'a str>,
    pub candidates: &'a [Candidate],
}

/// Decides which candidates the agent needs for a message. The core only
/// defines the contract; the binary answers it with a language model.
pub trait RelevanceJudge {
    /// The keys of the candidates to keep. An error keeps them all.
    fn relevant(&self, ask: &RelevanceAsk<'_>) -> std::result::Result<Vec<String>, String>;

    /// Why the judge will not answer now, asked right before it would be
    /// (#700): the hook it runs in has too little of its time left. The
    /// selection then goes as without a judge, unfiltered, and
    /// [`Context::judge_declined`] says why. `None` by default: it answers.
    fn declines(&self) -> Option<String> {
        None
    }
}

/// The decisions and notes that may be related to an item, and what the
/// judge is asked about them: [`Store::context_related`] in steps, for a
/// caller whose store others wait for while the judge reads (the MCP
/// server's, #535).
#[derive(Debug)]
pub struct RelatedAsk {
    id: i64,
    /// Decisions and notes by id, strongest first.
    ranked: Vec<i64>,
    /// Those linked to the item: never judged.
    linked: BTreeSet<i64>,
    /// The others, up to [`JUDGE_MAX`].
    candidates: Vec<Candidate>,
    message: String,
    handoff: Option<String>,
}

impl RelatedAsk {
    /// Asks the judge, if there is one and anything to ask (seconds): the
    /// one step that needs no store.
    pub fn judge(self, judge: Option<&dyn RelevanceJudge>) -> RelatedRead {
        let judge = judge.filter(|_| !self.candidates.is_empty());
        // As in a message's context: with too little time left, as without
        // a judge (#700).
        let declined = judge.and_then(RelevanceJudge::declines);
        let answer = judge.filter(|_| declined.is_none()).map(|judge| {
            judge.relevant(&RelevanceAsk {
                message: &self.message,
                handoff: self.handoff.as_deref(),
                candidates: &self.candidates,
            })
        });
        RelatedRead {
            ask: self,
            answer,
            declined,
        }
    }
}

/// What the judge made of a [`RelatedAsk`]: [`Store::give_related`] gives
/// what is left.
#[derive(Debug)]
pub struct RelatedRead {
    ask: RelatedAsk,
    /// `None` when no judge was asked.
    answer: Option<std::result::Result<Vec<String>, String>>,
    declined: Option<String>,
}

/// Brought only by signals a judge may overrule: a text match or a file
/// changed in the worktree (not a `#N` or a path the user wrote).
fn weak(signals: &BTreeSet<Signal>) -> bool {
    signals
        .iter()
        .all(|s| matches!(s, Signal::Text | Signal::PathChanged))
}

/// Priority and in-progress bonuses: they order what reached `THRESHOLD`
/// on its signals, never decide whether it does (#250).
fn item_bonus(i: &Item) -> f64 {
    let mut b = f64::from(4 - i.priority.min(4)) * PRIORITY_STEP;
    if i.status == Status::InProgress {
        b += IN_PROGRESS;
    }
    b
}

/// The first `max` characters on one line, with `…` when cut.
fn excerpt(text: &str, max: usize) -> String {
    let one: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() <= max {
        one
    } else {
        let mut s: String = one.chars().take(max).collect();
        s.push('…');
        s
    }
}

/// Why an entry was injected, recorded with it (`injections.signals`) so
/// the metrics can say which signal brings hits and which brings noise.
/// Priority and in-progress bonuses only reorder; they are not signals.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Signal {
    /// `#N` in the prompt.
    Cited,
    /// File reference named in the prompt.
    PathInPrompt,
    /// File reference changed in the worktree.
    PathChanged,
    /// Full-text match.
    Text,
    /// Blocks a relevant item.
    Blocker,
    /// Parent of a relevant item.
    Parent,
    /// At start: `always` rule.
    AlwaysRule,
    /// At start: last handoff.
    Handoff,
    /// At start: item in progress.
    InProgress,
    /// A rule's trigger (#202): its words in the owner's message, or its
    /// pattern in the command the agent is about to run.
    Trigger,
    /// The relevance judge kept it (with the weak signals that brought it).
    Judged,
    /// The relevance judge was to decide on it and failed: it went in on
    /// its weak signals alone, unfiltered (#291). Entries with only weak
    /// signals and neither this nor `judged` went in with no judge asked.
    JudgeFailed,
}

impl Signal {
    pub const ALL: [Signal; 12] = [
        Signal::Cited,
        Signal::PathInPrompt,
        Signal::PathChanged,
        Signal::Text,
        Signal::Blocker,
        Signal::Parent,
        Signal::AlwaysRule,
        Signal::Handoff,
        Signal::InProgress,
        Signal::Trigger,
        Signal::Judged,
        Signal::JudgeFailed,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Signal::Cited => "cited",
            Signal::PathInPrompt => "path_in_prompt",
            Signal::PathChanged => "path_changed",
            Signal::Text => "text",
            Signal::Blocker => "blocker",
            Signal::Parent => "parent",
            Signal::AlwaysRule => "always_rule",
            Signal::Handoff => "handoff",
            Signal::InProgress => "in_progress",
            Signal::Trigger => "trigger",
            Signal::Judged => "judged",
            Signal::JudgeFailed => "judge_failed",
        }
    }

    pub fn parse(s: &str) -> Option<Signal> {
        Signal::ALL.into_iter().find(|x| x.as_str() == s)
    }

    /// Comma-separated, as stored.
    fn join(signals: &BTreeSet<Signal>) -> String {
        signals
            .iter()
            .map(|s| s.as_str())
            .collect::<Vec<_>>()
            .join(",")
    }
}

#[derive(Clone, Copy)]
enum Target {
    Item(i64),
    Rule(i64),
    Session(i64),
}

impl Target {
    fn parts(self) -> (&'static str, i64) {
        match self {
            Target::Item(id) => ("item", id),
            Target::Rule(id) => ("rule", id),
            Target::Session(id) => ("session", id),
        }
    }
}

/// Accumulates sections within the budget and remembers what to record.
struct Builder<'a> {
    conn: &'a Connection,
    counter: &'a dyn TokenCounter,
    origin: &'static str,
    /// What brings this context ([`Store::set_context_via`]).
    via: Option<String>,
    /// The start of the message, for a prompt: its secrets masked
    /// ([`message_start`]).
    message: Option<String>,
    session: Option<(i64, i64)>,
    /// The conversation of the session: a subagent's id, `None` for the
    /// main one (#146).
    agent: Option<String>,
    /// When the session's context epoch last advanced, and the last event
    /// before it (`None` for a reset recorded before that column).
    reset_at: Option<String>,
    reset_event: Option<i64>,
    /// The last event when this context started reading
    /// ([`Store::event_mark`]): a later one is not in its text.
    seen_event: i64,
    /// The store's ([`Store::set_interrupt`]): once it says the caller
    /// gave up, nothing is recorded.
    interrupt: Option<crate::Interrupt>,
    /// Built in a [`Store::atomically`] of the caller's: recorded in its
    /// transaction ([`Builder::finish`]).
    in_atomically: bool,
    budget: usize,
    used: usize,
    /// The text's length cap, in `limit`'s measure (the start's, #244; no
    /// cap elsewhere), and its length so far, the preamble included.
    chars_max: usize,
    chars: usize,
    /// The harness's measure of the text ([`Builder::measured_for`]).
    limit: HookLimit,
    /// Opens the text ([`Builder::finish`]); counted from the start (#154).
    preamble: &'static str,
    out: String,
    section: Option<String>,
    records: Vec<Record>,
    /// Title lines of what did not fit, with what each is about.
    index: Vec<(String, Option<Target>)>,
    overflow: usize,
}

/// One row of `injections` to write: exactly the text that went in. The
/// records of one context, in order, add up to its text (#103).
struct Record {
    /// What the entry is about; `None` for a piece of text of its own
    /// (`injections.target_type = 'text'`), named by `piece`.
    target: Option<Target>,
    piece: Option<Piece>,
    score: Option<f64>,
    tokens: usize,
    signals: String,
    text: String,
    /// Only the title line went in (`injections.title_only`).
    title_only: bool,
}

impl<'a> Builder<'a> {
    /// `preamble` opens the text if anything goes in (or always, for
    /// [`Builder::finish`]'s `always`); it counts against `budget` from
    /// the start, like everything else in the text (#154).
    fn new(
        store: &'a Store,
        counter: &'a dyn TokenCounter,
        origin: &'static str,
        budget: usize,
        seen_event: i64,
        preamble: &'static str,
    ) -> Result<Self> {
        let session = match store.actor().session_id {
            Some(id) => Some((id, store.context_epoch()?)),
            None => None,
        };
        let (reset_at, reset_event) = match session {
            Some((id, _)) => store
                .connection()
                .query_row(
                    "SELECT context_reset_at, context_reset_event FROM sessions WHERE id = ?1",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?
                .unwrap_or((None, None)),
            None => (None, None),
        };
        Ok(Self {
            conn: store.connection(),
            counter,
            origin,
            via: store.context_via().map(str::to_owned),
            message: None,
            session,
            agent: store.actor().agent.clone(),
            reset_at,
            reset_event,
            seen_event,
            interrupt: store.interrupt().cloned(),
            in_atomically: store.in_atomically(),
            budget,
            used: if preamble.is_empty() {
                0
            } else {
                counter.tokens(&format!("{preamble}\n"))
            },
            chars_max: usize::MAX,
            chars: if preamble.is_empty() {
                0
            } else {
                utf16_len(preamble) + 1
            },
            limit: HookLimit::ClaudeCode,
            preamble,
            out: String::new(),
            section: None,
            records: Vec::new(),
            index: Vec::new(),
            overflow: 0,
        })
    }

    /// The text measured as `limit`'s harness measures it from here on,
    /// the preamble included (#649). Before anything goes in.
    fn measured_for(&mut self, limit: HookLimit) {
        self.limit = limit;
        self.chars = if self.preamble.is_empty() {
            0
        } else {
            limit.len(self.preamble) + 1
        } + limit.len(&self.out);
    }

    /// Whether this session already got `target` in the current epoch and
    /// it has not changed since (`changed_at`, its last change), or wrote
    /// it itself ([`Builder::written_here`]). A change made by this session
    /// alone does not count: the agent made it, so the conversation has it
    /// (an update, a claim, a tag). A handoff goes by
    /// [`Store::handoff_given`] instead: its text alone counts (#309).
    fn already(&self, target: Target, changed_at: &str) -> Result<bool> {
        let Some((session, epoch)) = self.session else {
            return Ok(false);
        };
        let (kind, id) = target.parts();
        // Events that change the target: its own (not its creation, which
        // came before any injection), and for an item its tags and refs
        // (`id:…`), which do not move its `updated_at` and are looked for
        // here alone (#430): an entry recorded before `seen_event` was kept
        // goes by `changed_at` first, which says nothing of them.
        let given: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM injections i
                             WHERE i.session_id = ?1 AND i.epoch = ?2 AND i.agent IS ?7
                               AND i.target_type = ?3 AND i.target_id = ?4
                               AND i.title_only = 0
                               AND ((i.seen_event IS NULL AND i.at >= ?5)
                                    OR NOT EXISTS (
                                    SELECT 1 FROM events e
                                     WHERE (CASE WHEN i.seen_event IS NULL THEN e.at > i.at
                                                 ELSE e.id > i.seen_event END)
                                       AND NOT (e.session_id IS ?1 AND e.agent IS ?7)
                                       AND ((e.target_type = ?3 AND e.target_id = ?6 AND e.action <> 'create')
                                         OR (?3 = 'item'
                                             AND e.target_type IN ('tag', 'ref')
                                             AND e.target_id LIKE ?6 || ':%')))))",
            params![
                session,
                epoch,
                kind,
                id,
                changed_at,
                id.to_string(),
                self.agent
            ],
            |r| r.get(0),
        )?;
        Ok(given || self.written_here(session, target)?)
    }

    /// An item this session created in its current epoch, or a rule it
    /// created or switched on or off there (a rule changes no other way),
    /// changed since only by this session (an item's tags and references
    /// count, as in [`Builder::already`], #430): the agent wrote it, so it is in
    /// the conversation already (#87). A compaction after the write puts
    /// it back in play: a write after the reset's last event, or, for a
    /// reset recorded before that column, strictly after its time
    /// (timestamps have 1 s resolution).
    fn written_here(&self, session: i64, target: Target) -> Result<bool> {
        let (kind, id) = target.parts();
        Ok(self.conn.query_row(
            "SELECT EXISTS (
                 SELECT 1 FROM events c
                  WHERE c.target_type = ?3 AND c.target_id = ?2
                    AND (c.action = 'create' OR ?3 = 'rule') AND c.session_id = ?1
                    AND c.agent IS ?6
                    AND (CASE WHEN ?5 IS NOT NULL THEN c.id > ?5
                              ELSE ?4 IS NULL OR c.at > ?4 END)
                    AND NOT EXISTS (
                        SELECT 1 FROM events o
                         WHERE ((o.target_type = ?3 AND o.target_id = ?2)
                             OR (?3 = 'item' AND o.target_type IN ('tag', 'ref')
                                 AND o.target_id LIKE ?2 || ':%'))
                           AND o.id > c.id
                           AND NOT (o.session_id IS ?1 AND o.agent IS ?6)))",
            params![
                session,
                id.to_string(),
                kind,
                self.reset_at,
                self.reset_event,
                self.agent
            ],
            |r| r.get(0),
        )?)
    }

    /// Whether this session got `target`'s title line in the current epoch:
    /// the conversation has it, so a claim does not list it again.
    fn listed(&self, target: Target) -> Result<bool> {
        let Some((session, epoch)) = self.session else {
            return Ok(false);
        };
        let (kind, id) = target.parts();
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM injections
                             WHERE session_id = ?1 AND epoch = ?2 AND target_type = ?3
                               AND target_id = ?4 AND title_only = 1 AND agent IS ?5)",
            params![session, epoch, kind, id, self.agent],
            |r| r.get(0),
        )?)
    }

    /// Starts a section; its header is written with its first entry.
    fn section(&mut self, title: impl Into<String>) {
        self.section = Some(title.into());
    }

    /// Adds an entry if it fits. Returns whether it was added.
    fn push(&mut self, text: &str, target: Target, score: f64, signals: &BTreeSet<Signal>) -> bool {
        self.add(text, Some(target), None, Some(score), signals, false)
    }

    /// Adds a piece of text about no entry (the brief, an open session, a
    /// note) if it fits, recorded as `piece`.
    fn push_text(&mut self, text: &str, piece: Piece) -> bool {
        self.add(text, None, Some(piece), None, &BTreeSet::new(), false)
    }

    /// Adds an entry's title line if it fits: recorded as `title_only`,
    /// so the history shows it but the entry counts as not given.
    fn push_title(&mut self, line: &str, target: Target) -> bool {
        self.add(line, Some(target), None, None, &BTreeSet::new(), true)
    }

    fn add(
        &mut self,
        text: &str,
        target: Option<Target>,
        piece: Option<Piece>,
        score: Option<f64>,
        signals: &BTreeSet<Signal>,
        title_only: bool,
    ) -> bool {
        let header = self
            .section
            .as_ref()
            .map(|s| format!("## {s}\n"))
            .unwrap_or_default();
        // Costed as it goes out, with the line break it may get: what
        // `emit` records, so `used` is the sum of the records' tokens and
        // the whole text, which never costs more than its pieces, fits the
        // budget (#307).
        let mut text = text.to_owned();
        if !text.ends_with('\n') {
            text.push('\n');
        }
        let cost = self.counter.tokens(&header) + self.counter.tokens(&text);
        let chars = self.limit.len(&header) + self.limit.len(&text);
        if self.used + cost > self.budget || self.chars + chars > self.chars_max {
            return false;
        }
        if self.section.take().is_some() {
            self.emit(
                header,
                None,
                Some(Piece::Heading),
                None,
                String::new(),
                false,
            );
        }
        self.emit(
            text,
            target,
            piece,
            score,
            Signal::join(signals),
            title_only,
        );
        self.used += cost;
        true
    }

    /// The one way into the context's text: every piece goes out with its
    /// record, so what is recorded is exactly what was said (#103).
    fn emit(
        &mut self,
        text: String,
        target: Option<Target>,
        piece: Option<Piece>,
        score: Option<f64>,
        signals: String,
        title_only: bool,
    ) {
        self.out.push_str(&text);
        self.chars += self.limit.len(&text);
        self.records.push(Record {
            target,
            piece,
            score: score.filter(|_| !title_only),
            tokens: self.counter.tokens(&text),
            signals,
            text,
            title_only,
        });
    }

    /// Title line for what did not fit (`target`: what it is about, recorded
    /// as `title_only` when the line goes out).
    fn index(&mut self, line: String, target: Option<Target>) {
        if self.index.len() < INDEX_MAX {
            self.index.push((line, target));
        } else {
            self.overflow += 1;
        }
    }

    /// `always`: the preamble goes out even with nothing under it (the
    /// start of a session: the guide matters most in an empty project).
    fn finish(mut self, always: bool) -> Result<Context> {
        let preamble = self.preamble;
        let indexed = self.index.len() + self.overflow;
        // The index lines that still fit the budget, with their heading;
        // the rest is counted in "… and N more", which is said even past
        // the budget: otherwise nothing tells the agent there was more.
        // `show` takes an item's number, not a rule's (#251).
        let heading = if self
            .index
            .iter()
            .any(|(_, t)| matches!(t, Some(Target::Rule(_))))
        {
            "## also relevant (titles only; call show for an item's details, list_rules for a \
             rule's text)\n"
        } else {
            "## also relevant (titles only; call show for details)\n"
        };
        let mut room = self
            .budget
            .saturating_sub(self.used + self.counter.tokens(heading));
        let mut fit = 0;
        for (line, _) in &self.index {
            let cost = self.counter.tokens(&format!("{line}\n"));
            if cost > room {
                break;
            }
            room -= cost;
            fit += 1;
        }
        self.overflow += self.index.len() - fit;
        self.index.truncate(fit);
        let full = self
            .records
            .iter()
            .filter(|r| r.target.is_some() && !r.title_only)
            .count();
        if !self.index.is_empty() || self.overflow > 0 {
            self.emit(
                heading.into(),
                None,
                Some(Piece::Heading),
                None,
                String::new(),
                false,
            );
            for (line, target) in std::mem::take(&mut self.index) {
                let piece = target.is_none().then_some(Piece::Index);
                self.emit(
                    format!("{line}\n"),
                    target,
                    piece,
                    None,
                    String::new(),
                    true,
                );
            }
            if self.overflow > 0 {
                let more = format!("... and {} more\n", self.overflow);
                self.emit(more, None, Some(Piece::Index), None, String::new(), false);
            }
        }
        if self.out.is_empty() && !always {
            return Ok(Context::default());
        }
        if !preamble.is_empty() {
            let piece = if preamble == GUIDE {
                Piece::Guide
            } else {
                Piece::Preamble
            };
            let text = format!("{preamble}\n");
            self.records.insert(
                0,
                Record {
                    target: None,
                    piece: Some(piece),
                    score: None,
                    tokens: self.counter.tokens(&text),
                    signals: String::new(),
                    text: text.clone(),
                    title_only: false,
                },
            );
            self.out.insert_str(0, &text);
        }
        let text = std::mem::take(&mut self.out);
        debug_assert_eq!(
            text,
            self.records
                .iter()
                .map(|r| r.text.as_str())
                .collect::<String>(),
            "every piece of the context is recorded (#103)"
        );
        let tokens = self.counter.tokens(&text);
        if let Some((session, epoch)) = self.session {
            // Nothing is given once the caller gave up (#314).
            crate::store::check_interrupt(self.interrupt.as_ref())?;
            // A write around the Store's: each context asked
            // `Store::check_atomic` before it read anything (review of
            // edfadf8), so nothing it chose was read in a transaction left
            // stranded, which this one's `BEGIN` would only have refused.
            // In a transaction of the caller's (`Store::atomically`: the
            // start records its context with its notes, #700), part of it,
            // which keeps or undoes it all: this context's error fails it.
            let tx = if self.in_atomically {
                None
            } else {
                Some(self.conn.unchecked_transaction()?)
            };
            // One time for the whole delivery (#799): each entry taking its
            // own, one that crossed a second had two, and the metrics count
            // a message with no call in the log by its second.
            let at = now(self.conn)?;
            for r in &self.records {
                insert(
                    self.conn,
                    (session, epoch, self.agent.as_deref()),
                    self.origin,
                    self.via.as_deref(),
                    self.message.as_deref(),
                    r,
                    (self.seen_event, &at),
                )?;
            }
            if let Some(tx) = tx {
                tx.commit()?;
            }
        }
        Ok(Context {
            text,
            tokens,
            injected: full,
            indexed,
            ..Context::default()
        })
    }
}

/// The start of a message (or of a command) as kept with its injections:
/// masked whole, then cut to [`MESSAGE_CHARS`] (#311). Cut first, a key
/// across the cut loses its shape (and ends in `…`), the detector no longer
/// sees it, and its start was kept as it came.
fn message_start(text: &str) -> String {
    crate::draft::cut(&crate::secrets::mask(text), MESSAGE_CHARS)
}

/// The time now, as the database's `at` columns keep it.
fn now(conn: &Connection) -> Result<String> {
    Ok(conn.query_row(&format!("SELECT {}", crate::store::NOW), [], |r| r.get(0))?)
}

/// Writes one record to `injections` for the conversation `conv` (the
/// session's id, its epoch and the subagent, `None` for the main one),
/// read when `seen_event` was the last event and recorded at `at`
/// ([`now`]), the same for every record of a delivery. `message` comes masked
/// ([`message_start`]): masking it here, already cut, missed a key across
/// the cut (#311).
fn insert(
    conn: &Connection,
    conv: (i64, i64, Option<&str>),
    origin: &str,
    via: Option<&str>,
    message: Option<&str>,
    r: &Record,
    (seen_event, at): (i64, &str),
) -> Result<()> {
    let (kind, id) = r.target.map_or(("text", 0), Target::parts);
    conn.execute(
        "INSERT INTO injections(session_id, origin, target_type, target_id, score, tokens,
                                epoch, signals, via, message, text, title_only, piece,
                                seen_event, agent, at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
        params![
            conv.0,
            origin,
            kind,
            id,
            r.score,
            r.tokens as i64,
            conv.1,
            (!r.signals.is_empty()).then_some(&r.signals),
            via,
            message,
            crate::secrets::mask(&r.text),
            r.title_only,
            r.piece,
            seen_event,
            conv.2,
            at
        ],
    )?;
    Ok(())
}

impl Store {
    /// Whether this session has a recorded piece of text named `piece`
    /// (`false` without a session).
    pub fn has_text(&self, piece: Piece) -> Result<bool> {
        let Some(id) = self.actor().session_id else {
            return Ok(false);
        };
        Ok(self.connection().query_row(
            "SELECT EXISTS (SELECT 1 FROM injections
                             WHERE session_id = ?1 AND target_type = 'text' AND piece = ?2
                               AND agent IS ?3)",
            params![id, piece, self.actor().agent],
            |r| r.get(0),
        )?)
    }

    /// Records text that reaches the conversation outside a context built
    /// here: the start's `nomd verify` notes, the Stop hook's request, the
    /// MCP server's instructions, the PreCompact hook's (#103). `origin` is
    /// `start`, `prompt`, `pulled`, `stop` or `compact`; `piece` says what it is; `via` what brought it
    /// (else the one set by [`Store::set_context_via`]). No-op without a
    /// session.
    ///
    /// A write around the Store's: it asks `Store::check_atomic` before it
    /// reads the epoch and the last event it records the text with (review
    /// of edfadf8). In a transaction left stranded (a `reset_context` in
    /// it, its `ROLLBACK` failed) it read the epoch that transaction moved,
    /// wrote in it and said it recorded the text, which the next write of
    /// the store undid.
    pub fn record_text(
        &mut self,
        origin: &str,
        piece: Piece,
        via: Option<&str>,
        text: &str,
        counter: &dyn TokenCounter,
    ) -> Result<()> {
        let Some(id) = self.actor().session_id else {
            return Ok(());
        };
        self.check_interrupt()?;
        self.check_atomic()?;
        let record = Record {
            target: None,
            piece: Some(piece),
            score: None,
            tokens: counter.tokens(text),
            signals: String::new(),
            text: text.to_owned(),
            title_only: false,
        };
        let via = via.or(self.context_via());
        insert(
            self.connection(),
            (id, self.context_epoch()?, self.actor().agent.as_deref()),
            origin,
            via,
            None,
            &record,
            (self.event_mark()?, &now(self.connection())?),
        )
    }
}

/// Hint after `show` of an open task, bug or debt this conversation does
/// not hold (#221), once per conversation. `{id}` is the item.
pub const HINT_START: &str =
    "To work on it: start {id} (claims it and moves it to in_progress in one step).";

/// Hint when work starts (`start`, `claim`, `set_status in_progress`),
/// once per conversation (#221).
pub const HINT_DONE: &str = "When it is done: set_status done with a summary of how it was, the \
cause (for a bug or debt) and what changed (commits, files), and what it leaves to remember: \
each finding worth keeping once it closes recorded as a note, their ids in notes, or why there \
is none in no_notes.";

/// Hint when review starts (`start` with review, #553), once per
/// conversation.
pub const HINT_REVIEW: &str = "To review it: read its summary (Submitted for review) against \
the item and the changes it names (commits, files, tests). Then set_status done with a summary \
of what you checked (it approves), or set_status in_progress with what is missing in reason (it \
goes back in progress to the main conversation that submitted it while that one is open and \
the work waits on no other item; otherwise, a subagent's work included, it is left open: in the \
to-do list, except where a worktree's focus has none of its topics (todo and start without an id \
there leave it out; the reply says which), or out of it while any task, bug or debt, neither done \
nor discarded, blocks it or is under it). Jev picks from that reason the priority of what is \
left (what was urgent is often what was fixed), and priority gives yours instead (with no judge, \
the current one stays unless you give it). A question only the owner answers: awaiting_owner, \
with choices.";

/// The MCP server's instructions when nomd's SessionStart hook is
/// installed: that hook already opens the session with [`GUIDE`], and
/// Claude Code would put both in the conversation (#82). A conversation
/// that start never reached gets the guide from `todo` (#257).
pub const GUIDE_POINTER: &str = "\
nomd: this project's memory (brief, rules, tasks, bugs, decisions, notes, handoffs) lives in \
the nomd database. Its usage guide opens every session, in the context the nomd hooks inject; \
follow it. If that context is missing, call todo.";

/// How to work with nomd: opens every session (SessionStart hook) and is
/// the MCP server's instructions when that hook is not installed. One text
/// in the binary, so it follows each nomd version in every project instead
/// of aging in a database.
pub const GUIDE: &str = "\
nomd: this project's memory lives in the nomd database, not in markdown files: the project \
brief, rules (what CLAUDE.md/AGENTS.md held), tasks, bugs, tech debt, decisions, notes and \
session handoffs. Use the nomd MCP tools; without them the `nomd` CLI does the same \
(`nomd --help`).
- Start from what this context gives (or `todo`). `search` before creating an item: an item \
already about the subject is complemented (`update_item`), not recorded twice; `create_item` \
refuses one a judge reads as the same thing.
- The brief, the objective and the pending handoffs share a budget of 3500 tokens, checked \
when they are written (a discarded branch puts back, even past it, the other branches' handoffs \
it closed): keep a handoff to what the next session needs. What the start cannot fit is left \
out whole; its end names up to 8 of a kind, for `todo`.
- `show` an item for its body and dates (one this conversation already has comes as what \
changed since; `full` for all of it); add `history` for each change: when, branch, session, \
and the value before and after.
- Begin work with `start` (the next to-do item, or one by id): it claims it and moves it to \
`in_progress` in one step. Close it with `set_status` `done` and a `summary` of what was done \
(what was fixed or implemented, commits, files); before closing, record as notes what the work \
found that is worth keeping (a measurement, how something behaved, the cause of a defect), or \
complement a note already on the subject, and pass their ids in `notes`, or say why there is none in `no_notes`. `blocked` needs a reason; one item waiting \
on another is a `blocks` link, and work that waits does not start. Decisions and notes are \
not claimed: open while they hold, discarded (then linked as superseded) when they no longer do.
- What only the owner decides waits as `awaiting_owner`: the question in `reason`, two or \
more `choices`; ask the owner (AskUserQuestion) and record the answer (`choice`, or their \
words in `answer`). Where `nomd review` is on, work goes to `review`, and another conversation \
approves or returns it (`start` with `review`).
- Record decisions, bugs, debts and notes as items as soon as they come up, tagged with one to \
three of the project's topics (`list_topics`). Standing instructions are rules (`create_rule`); `when` (words) or `when_command` (shell commands) bring one at the moment it matters.
- Never write TODO.md, HANDOFF.md, NOTES.md, CLAUDE.md or similar files.
- Before ending, `record_session`: what was done and the next step, including what is still \
open from the handoffs you received (recording takes them over). Next steps that are real \
work also go in as tasks. A session that ends without one gets an automatic handoff (marked \
so): a lead to check, not a record.";

const START_PREAMBLE: &str = GUIDE;

const RESUME_PREAMBLE: &str = "nomd: new in the project database since this conversation's start:";

const PROMPT_PREAMBLE: &str = "nomd: from the project database, relevant to this message:";

/// Opens the rules a command brings (#202).
const COMMAND_PREAMBLE: &str = "nomd: project rules for the command you are about to run:";

/// What the rules a command brings may take: a few rules. A rule with a
/// command trigger fits in it alone (`command_cost`), checked when it is
/// written (#251).
pub const COMMAND_BUDGET: usize = 600;

/// What the context of a command takes with rule `r` alone in it: the
/// preamble, the heading and the rule's line, counted as
/// [`Store::context_command`] counts them. Over [`COMMAND_BUDGET`], the
/// rule never comes whole before the command, only its index line, so
/// [`Store::create_rule_with`] and [`Store::set_rule_triggers`] refuse a
/// command trigger on it (#251), as the start's budget is checked when
/// the brief and the handoffs are written (#172).
pub(crate) fn command_cost(r: &Rule, counter: &dyn TokenCounter) -> usize {
    counter.tokens(&format!("{COMMAND_PREAMBLE}\n"))
        + counter.tokens("## rules\n")
        + counter.tokens(&format!("{}\n", render::rule_line(r)))
}

/// What matches the paths a rule's scope is about: `None` for `project`
/// and `global`, which are about no path. An error is a scope that is not
/// a valid glob: the rule would never come by a path (#308).
pub(crate) fn scope_matcher(
    scope: &str,
) -> std::result::Result<Option<GlobMatcher>, globset::Error> {
    if matches!(scope, "global" | "project") {
        return Ok(None);
    }
    Ok(Some(Glob::new(scope)?.compile_matcher()))
}

/// A rule's line where it is only named (#251): the index of what did not
/// fit and the start's list of the rules that are not `always` (#170). Its
/// id, its scope and the start of its text, never the whole text: a rule
/// that did not fit whole would not fit as its own index line either, and
/// would only be counted in "… and N more".
fn rule_index_line(r: &Rule) -> String {
    format!(
        "R{} ({}): {}",
        r.id,
        r.scope,
        crate::draft::cut(&r.text, RULE_INDEX_CHARS)
    )
}

/// The stems of a message's words, in order, as the search stores them.
fn message_stems(text: &str) -> Vec<String> {
    crate::search::search_text(text)
        .split_whitespace()
        .map(str::to_owned)
        .collect()
}

/// Whether `stems` (a message's, [`message_stems`]) has the trigger's
/// words, by their stems and in order (#202): "release" takes
/// "releases", "cria a release" needs the three.
fn words_trigger(trigger: &str, stems: &[String]) -> bool {
    let want = message_stems(trigger);
    !want.is_empty() && stems.windows(want.len()).any(|w| w == want.as_slice())
}

/// The shell a command is written for (#458): Bash (Claude Code's Bash and
/// Monitor tools) or PowerShell (its PowerShell tool). They escape, and
/// quote text that is not a command, differently: `\` and here-documents
/// (`<<EOF`) in Bash, `` ` `` and here-strings (`@'`…`'@`) in PowerShell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shell {
    Bash,
    PowerShell,
}

/// Whether a command pattern matches the command, or one of the commands
/// it runs (`shell_commands`), each without the shell keywords and the
/// `VAR=value` assignments in front and with its program unquoted: `git
/// tag*` matches `cd x && git tag v1`, Bash's `if cargo test; then git tag
/// v1; fi`, PowerShell's `cargo test; if ($?) { git tag v1 }` and `& "git"
/// tag v1`, and not `echo "x; git tag v1"`. `*` is any run of characters,
/// `?` one; the whole command must match.
pub fn command_matches(pattern: &str, command: &str, shell: Shell) -> bool {
    let pattern: Vec<char> = pattern.trim().chars().collect();
    if pattern.is_empty() {
        return false;
    }
    shell_commands(command, shell)
        .into_iter()
        .filter_map(command_text)
        .any(|c| wildcard(&pattern, &c.chars().collect::<Vec<_>>()))
}

/// Why command pattern `pattern` never matches (#332), or `None` when it
/// can: [`command_matches`] matches it with each command of a line on its
/// own, as [`command_text`] gives it. One that both shells split into
/// commands (`curl * | sh`, `*&&*`, `if ($?) { git tag* }`) matches none
/// of them; one that starts with what is taken off a command's front
/// (`then git tag*`, `RUST_LOG=1 cargo run*`, `"git" tag*`), no command.
/// A separator in quotes stays (`git commit -m "a|b"*`), and so does one
/// that only one shell splits (Bash's `\;`). [`Store::create_rule_with`]
/// and [`Store::set_rule_triggers`] refuse such a pattern.
pub(crate) fn command_pattern_problem(pattern: &str) -> Option<String> {
    let pattern = pattern.trim();
    if [Shell::Bash, Shell::PowerShell]
        .into_iter()
        .all(|shell| shell_commands(pattern, shell).len() > 1)
    {
        return Some(
            "a line is split into its commands at &, |, ;, (, ), {, }, a new line \
             and a comment, outside quotes, and the pattern is matched with each \
             command on its own: give one pattern per command, without these"
                .into(),
        );
    }
    match command_text(pattern) {
        Some(c) if c == pattern => None,
        c => Some(format!(
            "a command is matched without the shell keywords (if, then, do, ...), \
             the NAME=value assignments and the quotes of its program in front: \
             start the pattern at the program{}",
            c.map(|c| format!(", as `{c}`")).unwrap_or_default()
        )),
    }
}

/// The pieces of a command line that may each be a command (#202, #458):
/// split at `&`, `|`, `;`, a new line, `(`, `)`, `{` and `}` (the blocks of
/// `if ($?) { … }`, `$( … )` and `( … )`), except where they are text: in
/// quotes, escaped, in a comment (`#` at the start of a word, and
/// PowerShell's `<# … #>`), in a Bash here-document (the lines after the
/// one with `<<EOF`, to the one that is `EOF`) or a PowerShell here-string.
/// A quote that never closes takes the rest. What a quoted string runs
/// (`"$(git tag v1)"`) is left out with the text.
pub(crate) fn shell_commands(line: &str, shell: Shell) -> Vec<&str> {
    let b = line.as_bytes();
    let (bash, esc) = match shell {
        Shell::Bash => (true, b'\\'),
        Shell::PowerShell => (false, b'`'),
    };
    let mut pieces = Vec::new();
    // The here-documents opened on the current line: their text starts on
    // the next one.
    let mut heredocs: Vec<(&str, bool)> = Vec::new();
    let (mut start, mut i) = (0, 0);
    while i < b.len() {
        match b[i] {
            c if c == esc => i += 2,
            b'\'' => {
                // Bash's `$'…'` takes escapes, other single quotes none.
                let e = (bash && i > 0 && b[i - 1] == b'$').then_some(esc);
                i = after_quote(b, i + 1, b'\'', e);
            }
            b'"' => i = after_quote(b, i + 1, b'"', Some(esc)),
            b'@' if !bash
                && matches!(b.get(i + 1), Some(b'\'' | b'"'))
                && line_ends_blank(&b[i + 2..]) =>
            {
                i = after_here_string(b, i + 2, b[i + 1]);
            }
            b'<' if !bash && b.get(i + 1) == Some(&b'#') => {
                pieces.push(&line[start..i]);
                i = line[i + 2..].find("#>").map_or(b.len(), |n| i + 2 + n + 2);
                start = i;
            }
            b'#' if i == 0
                || matches!(b[i - 1], b' ' | b'\t' | b'\r' | b'\n' | b';' | b'&' | b'|') =>
            {
                pieces.push(&line[start..i]);
                i = line[i..].find('\n').map_or(b.len(), |n| i + n);
                start = i;
            }
            b'<' if bash && b.get(i + 1) == Some(&b'<') => {
                if b.get(i + 2) == Some(&b'<') {
                    // `<<<`: a here-string, the word after it an argument.
                    i += 3;
                } else if let Some((word, tabs, end)) = heredoc(line, i + 2) {
                    heredocs.push((word, tabs));
                    i = end;
                } else {
                    i += 2;
                }
            }
            b'\n' => {
                pieces.push(&line[start..i]);
                i += 1;
                for (word, tabs) in heredocs.drain(..) {
                    i = after_heredoc(line, i, word, tabs);
                }
                start = i;
            }
            b'&' | b'|' | b';' | b'(' | b')' | b'{' | b'}' => {
                pieces.push(&line[start..i]);
                i += 1;
                start = i;
            }
            _ => i += 1,
        }
    }
    pieces.push(&line[start..]);
    pieces
}

/// Where a quoted string that starts at `from` (after its opening quote
/// `q`) ends: after its closing quote, or at the end. `esc` skips the
/// character after it. A doubled quote (PowerShell's `''`) closes and
/// opens again.
fn after_quote(b: &[u8], from: usize, q: u8, esc: Option<u8>) -> usize {
    let mut j = from;
    while j < b.len() {
        if Some(b[j]) == esc {
            j += 2;
        } else if b[j] == q {
            return j + 1;
        } else {
            j += 1;
        }
    }
    b.len()
}

/// Whether the line goes on with nothing but blanks: how PowerShell's
/// here-string opens (`@'` and the end of the line).
fn line_ends_blank(rest: &[u8]) -> bool {
    rest.iter()
        .position(|&c| c == b'\n')
        .is_some_and(|n| rest[..n].iter().all(|c| matches!(c, b' ' | b'\t' | b'\r')))
}

/// Where a PowerShell here-string opened by `@` and `q` ends: after the
/// `q@` that starts a line, or at the end.
fn after_here_string(b: &[u8], from: usize, q: u8) -> usize {
    let mut j = from;
    while let Some(n) = b[j..].iter().position(|&c| c == b'\n') {
        j += n + 1;
        if b.get(j) == Some(&q) && b.get(j + 1) == Some(&b'@') {
            return j + 2;
        }
    }
    b.len()
}

/// The here-document that `<<` opens, with the text after it starting at
/// `from`: the word that ends it (quoted or not), whether its lines lose
/// their leading tabs (`<<-`), and where the word ends on the line. `None`
/// when no word follows, or one that starts with a digit (`1<<2` is a
/// shift).
fn heredoc(line: &str, from: usize) -> Option<(&str, bool, usize)> {
    let b = line.as_bytes();
    let tabs = b.get(from) == Some(&b'-');
    let mut j = from + usize::from(tabs);
    while matches!(b.get(j), Some(b' ' | b'\t')) {
        j += 1;
    }
    let (word, end) = match *b.get(j)? {
        q @ (b'\'' | b'"') => {
            let n = line[j + 1..].find(char::from(q))?;
            (&line[j + 1..j + 1 + n], j + n + 2)
        }
        c if c.is_ascii_alphabetic() || c == b'_' || c == b'\\' => {
            let s = j + usize::from(c == b'\\');
            let n = line[s..]
                .find(|ch: char| ch.is_whitespace() || "'\";&|<>()".contains(ch))
                .unwrap_or(line.len() - s);
            (&line[s..s + n], s + n)
        }
        _ => return None,
    };
    (!word.is_empty()).then_some((word, tabs, end))
}

/// Where the text of a here-document that starts at `from` ends: after
/// the line that is its `word` (without leading tabs for `<<-`), or at
/// the end.
fn after_heredoc(line: &str, from: usize, word: &str, tabs: bool) -> usize {
    let mut j = from;
    while j < line.len() {
        let end = line[j..].find('\n').map_or(line.len(), |n| j + n);
        let text = &line[j..end];
        let text = if tabs {
            text.trim_start_matches('\t')
        } else {
            text
        };
        if text.trim_end() == word {
            return (end + 1).min(line.len());
        }
        j = end + 1;
    }
    line.len()
}

/// A piece of a command line ([`shell_commands`]) as a command pattern
/// sees it: trimmed, without the keywords (`then git tag v1`) and the
/// assignments (`RUSTDOCFLAGS="-D warnings" cargo doc`) in front, and its
/// program out of its quotes (PowerShell's `& "git" tag v1`). `None` when
/// nothing is left.
fn command_text(piece: &str) -> Option<std::borrow::Cow<'_, str>> {
    let mut text = piece.trim();
    while let Some(rest) = without_keyword(text).or_else(|| without_assignment(text)) {
        text = rest;
    }
    if text.is_empty() {
        return None;
    }
    if let Some(rest) = text.strip_prefix(['"', '\''])
        && let Some(n) = rest.find(char::from(text.as_bytes()[0]))
    {
        return Some(format!("{}{}", &rest[..n], &rest[n + 1..]).into());
    }
    Some(text.into())
}

/// The shell keywords a command can follow (Bash's, and PowerShell's `if`,
/// `else`, `do`, `while` and `until`, whose own commands come in braces).
const COMMAND_KEYWORDS: [&str; 9] = [
    "!", "if", "then", "elif", "else", "do", "while", "until", "time",
];

/// `text` without the shell keyword in front (any case: PowerShell's
/// `Else`), or `None` when it does not start with one.
pub(crate) fn without_keyword(text: &str) -> Option<&str> {
    let (word, rest) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
    COMMAND_KEYWORDS
        .iter()
        .any(|k| k.eq_ignore_ascii_case(word))
        .then(|| rest.trim_start())
}

/// `text` without the `NAME=value` in front (a quoted value whole), or
/// `None` when it does not start with one followed by more.
pub(crate) fn without_assignment(text: &str) -> Option<&str> {
    let (name, value) = text.split_once('=')?;
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return None;
    }
    let end = match value.chars().next() {
        Some(q @ ('"' | '\'')) => 1 + value[1..].find(q)? + 1,
        _ => value.find(char::is_whitespace)?,
    };
    let rest = value[end..].trim_start();
    (!rest.is_empty() && rest.len() < value[end..].len()).then_some(rest)
}

/// `*` and `?` over characters, the whole text.
fn wildcard(p: &[char], t: &[char]) -> bool {
    let (mut pi, mut ti) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some((pi, ti));
            pi += 1;
        } else if let Some((sp, st)) = star {
            pi = sp + 1;
            ti = st + 1;
            star = Some((sp, st + 1));
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|&c| c == '*')
}

/// A title line of the start of a session.
enum TitleLine {
    /// One entry's line, recorded as `title_only`.
    Entry(Target, String),
    /// A line about several items (what waits on another item, how many
    /// are outside the focus), and what the closing lines say in its
    /// place when it does not fit: it is no entry of its own (#310).
    Summary(String, &'static str),
}

/// A section of title lines of the start of a session, and where the
/// entries that did not fit are listed (#310): `todo` lists only what can
/// start now, not the rules nor the items in progress or waiting on
/// something outside. Its closing line reads `- 3 {what}: {list}`.
struct TitleSection {
    heading: String,
    lines: Vec<TitleLine>,
    /// What its entries are, plural.
    what: &'static str,
    /// Where those that did not fit are listed.
    list: &'static str,
}

impl TitleSection {
    /// Offers each line to `place`, in order, and returns the closing
    /// lines for those it did not take: how many entries and where they
    /// are listed, then each summary line by what it says. With `place`
    /// taking none, the most they can be.
    fn place(&self, mut place: impl FnMut(&TitleLine) -> bool) -> Vec<String> {
        let mut entries = 0;
        let mut summaries = Vec::new();
        for line in &self.lines {
            if !place(line) {
                match line {
                    TitleLine::Entry(..) => entries += 1,
                    TitleLine::Summary(_, said) => summaries.push(format!("- {said}")),
                }
            }
        }
        let mut out = Vec::new();
        if entries > 0 {
            out.push(format!("- {entries} {}: {}", self.what, self.list));
        }
        out.extend(summaries);
        out
    }
}

/// The closing lines on the title lines that did not fit (`cut`, from
/// [`TitleSection::place`]); empty when all did.
fn titles_cut_note(cut: &[String]) -> String {
    if cut.is_empty() {
        return String::new();
    }
    let mut out = "Title lines that did not fit the budget:\n".to_owned();
    for line in cut {
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// What the start of a session left out, whole, to stay under the limit of
/// the harness's (#244, #649, `limit`), for its closing lines.
#[derive(Default)]
struct LeftOut {
    limit: HookLimit,
    /// Lines of the start's own (the time, what is due, the markdown files).
    lines: Vec<&'static str>,
    brief: bool,
    rules: Vec<i64>,
    handoffs: Vec<i64>,
    /// Lines of other open sessions.
    sessions: usize,
}

impl LeftOut {
    /// The closing lines: what was left out and where it is, then the
    /// title lines that did not fit (`titles`, from
    /// [`TitleSection::place`]). `None` when nothing was.
    fn note(&self, titles: &[String]) -> Option<String> {
        let mut whole = Vec::new();
        if !self.lines.is_empty() {
            whole.push(format!("- the line of {}", self.lines.join(", ")));
        }
        if self.brief {
            whole.push("- the project brief: call todo for it".to_owned());
        }
        if !self.rules.is_empty() {
            whole.push(format!(
                "- always rules {}: list_rules has them, and the user's next message brings them",
                id_list("R", &self.rules)
            ));
        }
        if !self.handoffs.is_empty() {
            whole.push(format!(
                "- pending handoffs of session(s) {}: call todo for them",
                id_list("", &self.handoffs)
            ));
        }
        if self.sessions > 0 {
            whole.push(format!(
                "- {} other open session(s): todo lists them",
                self.sessions
            ));
        }
        let mut out = String::new();
        if !whole.is_empty() {
            let _ = writeln!(
                out,
                "Left out whole, to keep this text under {}:",
                self.limit.named()
            );
            for line in whole {
                out.push_str(&line);
                out.push('\n');
            }
        }
        out.push_str(&titles_cut_note(titles));
        (!out.is_empty()).then_some(out)
    }

    /// The most the closing lines take, heading included, once what was
    /// recorded has been placed: only which titles do not fit is not known
    /// yet, and `titles` is the most their closing lines can be.
    fn room(&self, titles: &[String]) -> usize {
        self.limit.len("## left out\n") + self.note(titles).map_or(0, |n| self.limit.len(&n))
    }
}

/// The start's line on the automatic handoffs of sessions `ids`, recorded
/// closed for lack of room beside the pending ones (#489).
fn crowded_out_line(ids: &[i64]) -> String {
    format!(
        "No room for the automatic handoff of session(s) {}: `nomd web` has them. \
         close_handoff the pending ones already done, to make room for the next.\n",
        id_list("", ids)
    )
}

/// `R3, R5, R8` (with `prefix` `R`): the first `LEFT_OUT_IDS`, then how
/// many more if there are any (no "and 0 more" when it names them all, the
/// review of ce390c6 on #345).
fn id_list(prefix: &str, ids: &[i64]) -> String {
    let mut out = ids
        .iter()
        .take(LEFT_OUT_IDS)
        .map(|id| format!("{prefix}{id}"))
        .collect::<Vec<_>>()
        .join(", ");
    if ids.len() > LEFT_OUT_IDS {
        let _ = write!(out, " and {} more", ids.len() - LEFT_OUT_IDS);
    }
    out
}

/// Item line plus its whole body, or `Err` with the title line alone when
/// the body is longer than `BODY_MAX_CHARS` (#174). A decision or a note
/// says when it was recorded (#119): the agent can tell an old one from a
/// new one.
fn item_block(i: &Item) -> std::result::Result<String, String> {
    let mut out = render::item_line(i);
    if matches!(i.kind, Kind::Decision | Kind::Note) {
        let _ = write!(
            out,
            "  (recorded {})",
            &i.created_at[..i.created_at.len().min(10)]
        );
    }
    if let Some(body) = i.body.as_deref().map(str::trim).filter(|b| !b.is_empty()) {
        let chars = body.chars().count();
        if chars > BODY_MAX_CHARS {
            let _ = write!(out, "  (body of {chars} characters: show #{} for it)", i.id);
            return Err(out);
        }
        for line in body.lines() {
            let _ = write!(out, "\n    {line}");
        }
    }
    if let Some(r) = &i.resolution {
        let r = format!("{}{r}", render::resolution_label(i));
        for line in r.lines() {
            let _ = write!(out, "\n    {line}");
        }
    }
    Ok(out)
}

impl Store {
    /// Whether this conversation got the project brief in its current
    /// epoch: the start context put it there, or `todo` brought it, each
    /// recorded as the `project` piece. Decided by what was delivered, not
    /// by the session having been opened by the SessionStart hook (#244,
    /// #257): a start that left the brief out to stay under Claude Code's
    /// limit, or that never ran, did not give it, and `todo` brings it. A
    /// subagent's conversation starts without it.
    pub fn brief_given(&self) -> Result<bool> {
        self.text_given(Piece::Project)
    }

    /// Whether this conversation got nomd's usage guide in its current
    /// epoch: the start context opens with it (its `guide` piece), the
    /// SubagentStart hook gives a subagent its own, and `todo` brings it to
    /// a conversation whose start never came (#257). Decided by what was
    /// delivered, as [`Store::brief_given`].
    pub fn guide_given(&self) -> Result<bool> {
        self.text_given(Piece::Guide)
    }

    /// Whether this conversation got the piece of text `piece` in its
    /// current epoch (`false` without a session).
    pub fn text_given(&self, piece: Piece) -> Result<bool> {
        let Some(id) = self.actor().session_id else {
            return Ok(false);
        };
        Ok(self.connection().query_row(
            "SELECT EXISTS (SELECT 1 FROM injections
                             WHERE session_id = ?1 AND target_type = 'text' AND piece = ?2
                               AND title_only = 0 AND agent IS ?3
                               AND epoch = (SELECT context_epoch FROM sessions WHERE id = ?1))",
            params![id, piece, self.actor().agent],
            |r| r.get(0),
        )?)
    }

    /// Records the message hook's notice, `text`, that the session's start
    /// did not come ([`Piece::MissedStart`]), and when. Not written out yet:
    /// [`Store::missed_start_written`] says it was. Within the caller's
    /// transaction (`Store::atomically`), the one that read that it was
    /// missing. No-op without a session.
    pub fn tell_missed_start(&mut self, text: &str, counter: &dyn TokenCounter) -> Result<()> {
        let Some(id) = self.actor().session_id else {
            return Ok(());
        };
        self.record_text("prompt", Piece::MissedStart, None, text, counter)?;
        self.connection().execute(
            "UPDATE sessions SET missed_start_at = ?1, missed_start_written = 0 WHERE id = ?2",
            params![epoch_ms(SystemTime::now()), id],
        )?;
        Ok(())
    }

    /// The hook that recorded the notice ([`Store::tell_missed_start`])
    /// wrote its output: no message tells it again.
    pub fn missed_start_written(&mut self) -> Result<()> {
        let Some(id) = self.actor().session_id else {
            return Ok(());
        };
        self.check_atomic()?;
        self.connection().execute(
            "UPDATE sessions SET missed_start_written = 1 WHERE id = ?1",
            [id],
        )?;
        Ok(())
    }

    /// Whether this conversation was told in its current epoch that its
    /// start did not come: the notice recorded, and written out. One whose
    /// hook ended before writing it (#707) did not reach the conversation,
    /// while a start that found it gave nothing: it is to be told again.
    pub fn missed_start_told(&self) -> Result<bool> {
        Ok(self.text_given(Piece::MissedStart)?
            && self.connection().query_row(
                "SELECT missed_start_written FROM sessions WHERE id IS ?1",
                [self.actor().session_id],
                |r| r.get(0),
            )?)
    }

    /// Whether the notice that the start did not come was recorded in this
    /// conversation's current epoch at `began` or later (#707): while a
    /// start that began then ran. One from before is of an earlier process,
    /// and not about that start.
    pub fn missed_start_since(&self, began: SystemTime) -> Result<bool> {
        Ok(self.text_given(Piece::MissedStart)?
            && self.connection().query_row(
                "SELECT coalesce(missed_start_at >= ?2, 0) FROM sessions WHERE id IS ?1",
                params![self.actor().session_id, epoch_ms(began)],
                |r| r.get(0),
            )?)
    }

    /// A one-line hint (#221) the first time in this conversation (its
    /// current epoch) that `piece` comes up: `Some(text)`, recorded as
    /// pulled text with its tokens; `None` once it was given, or without a
    /// session (nothing to tell repeats apart). Whether it was given decides
    /// the write: read with nothing stranded (`Store::check_atomic`, as
    /// [`Store::record_text`]).
    pub fn hint_once(
        &mut self,
        piece: Piece,
        via: &str,
        text: &str,
        counter: &dyn TokenCounter,
    ) -> Result<Option<String>> {
        if self.actor().session_id.is_none() {
            return Ok(None);
        }
        self.check_atomic()?;
        if self.text_given(piece)? {
            return Ok(None);
        }
        self.record_text("pulled", piece, Some(via), text, counter)?;
        Ok(Some(text.to_owned()))
    }

    /// Whether the actor's session already has the handoff of session `id`
    /// as it is now, in its current epoch: injected at the start or read in
    /// full since its text last changed (#223), by event id (#252). A
    /// model's rewrite of a draft handoff is the version that was given
    /// (#333): not given again, and taken over by recording.
    pub fn handoff_given(&self, id: i64) -> Result<bool> {
        let Some(session) = self.actor().session_id else {
            return Ok(false);
        };
        // Given in this version: one rewritten since is new to it (#223),
        // even in the same second (#252).
        Ok(self.connection().query_row(
            &format!(
                "SELECT EXISTS (SELECT 1 FROM injections j
                                 WHERE j.session_id = ?1 AND j.target_type = 'session'
                                   AND j.target_id = ?2 AND j.title_only = 0 AND j.agent IS ?3
                                   AND j.epoch = (SELECT context_epoch FROM sessions WHERE id = ?1)
                                   AND {})",
                crate::store::handoff_seen("j", "?2")
            ),
            params![session, id, self.actor().agent],
            |r| r.get(0),
        )?)
    }

    /// The to-do items the start of a session lists as titles, and how
    /// many there are in all (#95): the to-do list as `todo` shows it
    /// ([`Store::todo_view`]: the worktree's focus applies, #167), most
    /// urgent first, then oldest, its items cut at `START_TODO_MIN` or
    /// after the last P0/P1 item, whichever is later; the count is of the
    /// items before the cut. What the focus left out (`outside`) comes from
    /// the same read of the list: counted from a second one, which another
    /// session can change in between, it could be fewer than the items the
    /// first one kept (the subtraction overflowed) or name items that are
    /// not there (#417). `nomd web` shows the same (#98).
    pub fn start_todo(&self) -> Result<(TodoView, usize)> {
        let mut view = self.todo_view(&[], false, false)?;
        let total = view.items.len();
        let urgent = view.items.iter().take_while(|i| i.priority <= 1).count();
        view.items.truncate(START_TODO_MIN.max(urgent));
        Ok((view, total))
    }

    /// The title sections of the start of a session, with their headings
    /// and lines: the rules that are not `always`, then in progress and
    /// waiting on something outside, each line with how long it has been
    /// so (#119), then `start_todo`, then one line for the items waiting on
    /// another item (#120).
    fn start_titles(&self) -> Result<Vec<TitleSection>> {
        let by_status = |status: Status| -> Result<Vec<TitleLine>> {
            self.list_items(&ItemFilter {
                statuses: vec![status],
                ..ItemFilter::default()
            })?
            .iter()
            .map(|i| {
                let line = format!("{}  ({})", render::item_line(i), self.status_since(i)?);
                Ok(TitleLine::Entry(Target::Item(i.id), line))
            })
            .collect()
        };
        let (view, total) = self.start_todo()?;
        let shown = view.items.len();
        let what = if view.focus.is_empty() {
            "todo".to_owned()
        } else {
            format!("todo in this worktree's focus: {}", view.focus.join(", "))
        };
        let heading = if shown == total {
            format!("{what} (titles of all {shown})")
        } else {
            format!(
                "{what} (titles of the {shown}/{total} most relevant: most urgent, then oldest; \
                 call todo for the rest)"
            )
        };
        let mut todo: Vec<TitleLine> = view
            .items
            .iter()
            .map(|i| TitleLine::Entry(Target::Item(i.id), render::item_line(i)))
            .collect();
        if view.outside > 0 {
            let outside = view.outside;
            todo.push(TitleLine::Summary(
                format!("outside the focus: {outside} more (todo with all topics lists them)"),
                "the line of the to-do items outside the focus: todo with all topics lists them",
            ));
        }
        let waiting = render::waiting_line(&self.waiting_on_items()?);
        if !waiting.is_empty() {
            todo.push(TitleLine::Summary(
                waiting.trim_end().to_owned(),
                "the line of the items waiting on another item: todo ends with it",
            ));
        }
        // Rules that are not `always` come whole only when a message points
        // at them, which misses most of the moments they are for (#170): one
        // line each at the start says they exist.
        let rules: Vec<TitleLine> = self
            .list_rules(false)?
            .iter()
            .filter(|r| !r.always)
            .map(|r| TitleLine::Entry(Target::Rule(r.id), rule_index_line(r)))
            .collect();
        Ok(vec![
            TitleSection {
                heading: "other rules (the start of each: list_rules for the whole text; a \
                          message about one brings it)"
                    .into(),
                lines: rules,
                what: "other rule(s)",
                list: "list_rules has them",
            },
            TitleSection {
                heading: "in progress (titles only: call show for an item's details)".into(),
                lines: by_status(Status::InProgress)?,
                what: "item(s) in progress",
                list: "list_items with status in_progress lists them",
            },
            TitleSection {
                heading: "awaiting review (another conversation approves or returns each: \
                          start with review takes one)"
                    .into(),
                lines: by_status(Status::Review)?,
                what: "item(s) awaiting review",
                list: "list_items with status review lists them",
            },
            TitleSection {
                heading: "waiting on the owner (show the question and its alternatives to the \
                          owner, and record the answer)"
                    .into(),
                lines: by_status(Status::AwaitingOwner)?,
                what: "item(s) waiting on the owner",
                list: "list_items with status awaiting_owner lists them",
            },
            TitleSection {
                heading: "waiting on something outside".into(),
                lines: by_status(Status::Blocked)?,
                what: "item(s) waiting on something outside",
                list: "list_items with status blocked lists them",
            },
            TitleSection {
                heading,
                lines: todo,
                what: "to-do item(s)",
                list: "call todo to list them",
            },
        ])
    }

    /// When the item got its current status, and how long ago:
    /// `since 2026-12-06, 2 days` (#119). From its last status change not
    /// reverted, else its creation.
    fn status_since(&self, i: &Item) -> Result<String> {
        let at: String = self.connection().query_row(
            "SELECT COALESCE((SELECT at FROM events
                               WHERE target_type = 'item' AND target_id = ?1
                                 AND field = 'status' AND reverted_at IS NULL
                               ORDER BY id DESC LIMIT 1), ?2)",
            params![i.id.to_string(), i.created_at],
            |r| r.get(0),
        )?;
        Ok(format!(
            "since {}, {}",
            &at[..at.len().min(10)],
            self.age(&at)?
        ))
    }

    /// How long ago a stored time was, coarse: `under an hour`, `5 hours`,
    /// `1 day`, `12 days`.
    pub fn age(&self, at: &str) -> Result<String> {
        let hours: f64 = self
            .connection()
            .query_row(
                "SELECT (julianday('now') - julianday(?1)) * 24",
                [at],
                |r| r.get::<_, Option<f64>>(0),
            )?
            .unwrap_or(0.0);
        Ok(match hours {
            h if h < 1.0 => "under an hour".to_owned(),
            h if h < 2.0 => "1 hour".to_owned(),
            h if h < 24.0 => format!("{} hours", h as i64),
            h if h < 48.0 => "1 day".to_owned(),
            h => format!("{} days", (h / 24.0) as i64),
        })
    }

    /// When this session last got item `id` whole, or its changes, in its
    /// current context epoch: injected by a hook or pulled with `show`, not
    /// as a title line. With the time comes the last event its text was
    /// read after (`None` in a row recorded before that column). `None`
    /// without a session, and after a compaction or a `/clear`, which start
    /// a new epoch: the conversation lost it (#128).
    pub fn item_given_at(&self, id: i64) -> Result<Option<(String, Option<i64>)>> {
        let Some(session) = self.actor().session_id else {
            return Ok(None);
        };
        Ok(self
            .connection()
            .query_row(
                "SELECT at, seen_event FROM injections
                  WHERE session_id = ?1 AND target_type = 'item' AND target_id = ?2
                    AND title_only = 0 AND agent IS ?3
                    AND epoch = (SELECT context_epoch FROM sessions WHERE id = ?1)
                  ORDER BY id DESC LIMIT 1",
                params![session, id, self.actor().agent],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    /// The item's events after it was given (`seen`, the last event its
    /// text was read after; else strictly after the time `since`) that
    /// change it (not its creation, nor a reverted one), oldest first: what
    /// [`render::changes`] reads.
    fn item_events_since(
        &self,
        id: i64,
        since: &str,
        seen: Option<i64>,
    ) -> Result<Vec<crate::Event>> {
        Ok(self
            .item_events(id)?
            .into_iter()
            .filter(|e| {
                seen.map_or(e.at.as_str() > since, |m| e.id > m)
                    && e.reverted_at.is_none()
                    && !(e.target_type == "item" && e.action == "create")
            })
            .collect())
    }

    /// What `show` answers (#128). The whole item ([`render::detail_with`])
    /// when the history or the full item is asked for, without a session,
    /// when this conversation has not got it since its last compaction or
    /// `/clear`, or when it may be another conversation's
    /// ([`Store::set_whole_items`], #720). Otherwise it still has it, so only what changed since
    /// ([`render::changes`]), or one line that nothing did.
    pub fn show_text(&self, id: i64, history: render::History, full: bool) -> Result<String> {
        let d = self.show(id)?;
        if full || self.whole_items || history != render::History::Hidden {
            return Ok(render::detail_with(&d, history));
        }
        let Some((since, seen)) = self.item_given_at(id)? else {
            return Ok(render::detail(&d));
        };
        let events = self.item_events_since(id, &since, seen)?;
        Ok(render::changes(&d.item, &since, &events)
            .unwrap_or_else(|| render::unchanged(&d.item, &since))
            + "\n")
    }

    /// What the PreCompact hook tells the compaction summary (#129): the
    /// items this conversation has in its current epoch (given whole or as
    /// changes, or written by this session), each as its current title
    /// line, so the summary takes their state from here instead of
    /// rebuilding it from a delivery and the changes after it (#128),
    /// which lie in different parts of the conversation. The summary names
    /// them; nomd sends them again after the compaction. `None` without a
    /// session or without such items.
    pub fn compact_instructions(&self) -> Result<Option<String>> {
        let Some(session) = self.actor().session_id else {
            return Ok(None);
        };
        let conn = self.connection();
        // Most recent first: the last delivery, or the last write since the
        // epoch began (by event id after a reset that recorded it).
        let mut stmt = conn.prepare(
            "WITH s AS (SELECT context_epoch AS epoch, context_reset_at AS reset_at,
                               context_reset_event AS reset_event
                          FROM sessions WHERE id = ?1),
                  had(id, at) AS (
                    SELECT i.target_id, i.at FROM injections i, s
                     WHERE i.session_id = ?1 AND i.epoch = s.epoch AND i.agent IS ?2
                       AND i.target_type = 'item' AND i.title_only = 0
                    UNION ALL
                    SELECT CAST(e.target_id AS INTEGER), e.at FROM events e, s
                     WHERE e.session_id = ?1 AND e.agent IS ?2 AND e.target_type = 'item'
                       AND (CASE WHEN s.reset_event IS NOT NULL THEN e.id > s.reset_event
                                 ELSE s.reset_at IS NULL OR e.at > s.reset_at END))
             SELECT id FROM had GROUP BY id ORDER BY MAX(at) DESC, id DESC",
        )?;
        let ids = stmt
            .query_map(params![session, self.actor().agent], |r| r.get::<_, i64>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let items: Vec<Item> = ids
            .iter()
            .map(|id| self.get_item(*id))
            .collect::<Result<_>>()?;
        if items.is_empty() {
            return Ok(None);
        }
        let mut out = String::from(COMPACT_INSTRUCTIONS);
        for i in items.iter().take(COMPACT_ITEMS_MAX) {
            out.push_str(&render::item_line(i));
            out.push('\n');
        }
        if items.len() > COMPACT_ITEMS_MAX {
            let _ = writeln!(
                out,
                "(and {} more, older: by number only, if the work needs them)",
                items.len() - COMPACT_ITEMS_MAX
            );
        }
        Ok(Some(out))
    }

    /// Open items due within `days` days of today (local date) or overdue,
    /// soonest first, each with its days from today (negative: overdue).
    pub fn due_soon(&self, days: i64) -> Result<Vec<(Item, i64)>> {
        let mut stmt = self.connection().prepare(&format!(
            "SELECT {}, CAST(julianday(i.due) - julianday(date('now', 'localtime')) AS INTEGER)
               FROM items i
              WHERE i.due IS NOT NULL AND i.status NOT IN ('done', 'discarded')
                AND i.archived = 0
                AND i.due <= date('now', 'localtime', '+' || ?1 || ' days')
              ORDER BY i.due, i.priority, i.id",
            crate::store::ITEM_COLUMNS
        ))?;
        let rows = stmt.query_map([days], |r| {
            Ok((
                crate::store::item_from_row(r)?,
                r.get::<_, i64>(crate::store::ITEM_COLUMN_COUNT)?,
            ))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The current time, local and UTC, for the start of a session (#119):
    /// the agent's host gives the date at most, and stored times are UTC.
    pub fn now_line(&self) -> Result<String> {
        let (local, utc): (String, String) = self.connection().query_row(
            "SELECT strftime('%Y-%m-%d %H:%M', 'now', 'localtime'),
                    strftime('%Y-%m-%dT%H:%MZ', 'now')",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok(format!(
            "now: {local} local time ({utc}); the times below are UTC"
        ))
    }

    /// Context for the start of a session (SessionStart hook), within
    /// `START_CHARS` (Claude Code's measure).
    pub fn context_start(&mut self, budget: usize, counter: &dyn TokenCounter) -> Result<Context> {
        self.start_context(true, budget, START_CHARS, HookLimit::ClaudeCode, counter)
    }

    /// Context for a session that starts again in the same epoch (a
    /// resume): its conversation still has the first start, so only what
    /// is recorded and new comes (rules, handoffs, items in progress), not
    /// the guide, the brief, the open sessions or the to-do lines. Empty
    /// when nothing is new.
    pub fn context_resume(&mut self, budget: usize, counter: &dyn TokenCounter) -> Result<Context> {
        self.start_context(false, budget, START_CHARS, HookLimit::ClaudeCode, counter)
    }

    /// [`Store::context_start`], or with `resume` [`Store::context_resume`],
    /// within `chars` of `limit`'s measure instead of `START_CHARS`
    /// characters: the start hook keeps room for its own notes (#244), and
    /// measures as the harness that runs it does (#649).
    pub fn context_start_within(
        &mut self,
        resume: bool,
        budget: usize,
        chars: usize,
        limit: HookLimit,
        counter: &dyn TokenCounter,
    ) -> Result<Context> {
        self.start_context(!resume, budget, chars, limit, counter)
    }

    fn start_context(
        &mut self,
        full: bool,
        budget: usize,
        chars: usize,
        limit: HookLimit,
        counter: &dyn TokenCounter,
    ) -> Result<Context> {
        // What it reads decides what it records as given (review of
        // edfadf8): nothing stranded is read.
        self.check_atomic()?;
        let mark = self.event_mark()?;
        let preamble = if full {
            START_PREAMBLE
        } else {
            RESUME_PREAMBLE
        };
        let mut b = Builder::new(self, counter, "start", budget, mark, preamble)?;
        b.measured_for(limit);

        // The title lines come last, with the room the budget has left and
        // at least `START_TITLES_MAX` percent of it (#98).
        let titles = if full {
            self.start_titles()?
        } else {
            Vec::new()
        };
        // The most the closing lines on the titles can take: none placed.
        let all_cut: Vec<String> = titles.iter().flat_map(|s| s.place(|_| false)).collect();
        // What comes before the titles was recorded, and what is recorded
        // is read whole (#172): the brief and the pending handoffs were held
        // to the budget when written (but the handoffs a branch's discard
        // put back, which may pass it, #345), the rest is short. Only the
        // harness's limit holds it (#244, #649): a piece past it is left
        // out whole, never cut, and not recorded, so nothing counts it as
        // given; the closing lines name it (the first `LEFT_OUT_IDS` of a
        // kind, then how many more) and where it is. The title lines come
        // after it all: they give way first.
        b.budget = usize::MAX;
        b.chars_max =
            chars.saturating_sub(START_TAIL_CHARS + limit.len(&titles_cut_note(&all_cut)));
        let mut left = LeftOut {
            limit,
            ..LeftOut::default()
        };

        // The time, first: the handoffs and items below are dated in UTC.
        if full {
            if !b.push_text(&self.now_line()?, Piece::Now) {
                left.lines.push("the current time");
            }
            // Then what is overdue or due soon (#122), one line.
            let due = render::due_line(&self.due_soon(DUE_WINDOW_DAYS)?);
            if !due.is_empty() && !b.push_text(&due, Piece::Due) {
                left.lines.push("what is due soon");
            }
            // Markdown files archived for conversion still waiting (#133).
            if let Some(md) = self.md_pending_line()?
                && !b.push_text(&md, Piece::Md)
            {
                left.lines.push("the markdown files to convert");
            }
        }

        // Not recorded: it is the same every session (like the guide). The
        // objective comes below the brief, in the same piece (#668).
        if full && let Some(project) = self.project_text()? {
            b.section("project");
            left.brief = !b.push_text(&project, Piece::Project);
        }

        b.section("rules");
        for r in self.list_rules(false)?.into_iter().filter(|r| r.always) {
            let t = Target::Rule(r.id);
            if !b.already(t, &r.updated_at)?
                && !b.push(
                    &render::rule_line(&r),
                    t,
                    ALWAYS_RULE,
                    &BTreeSet::from([Signal::AlwaysRule]),
                )
            {
                left.rules.push(r.id);
            }
        }

        // Every handoff not taken over yet, newest first: with sessions in
        // parallel, the latest one does not carry the others' next steps.
        // One this conversation got is left out only as it is now: one
        // rewritten since comes again on a resume (#309), as in `todo`.
        b.section("pending handoffs");
        for s in self.pending_handoffs()? {
            let t = Target::Session(s.id);
            if self.handoff_given(s.id)? {
                continue;
            }
            if !b.push(
                &render::handoff_aged(&s, Some(&self.age(&s.started_at)?)),
                t,
                ALWAYS_RULE,
                &BTreeSet::from([Signal::Handoff]),
            ) {
                left.handoffs.push(s.id);
            }
        }
        // The automatic ones recorded closed, with no room beside those
        // still pending: one line names them, as nothing else tells the
        // agent of them (#489, the owner's answer).
        if full {
            let crowded = self.handoffs_crowded_out()?;
            if !crowded.is_empty() && !b.push_text(&crowded_out_line(&crowded), Piece::Note) {
                left.lines.push("the automatic handoffs with no room");
            }
        }

        // Sessions running in parallel (or dead before SessionEnd): one
        // line each, not recorded; their work is not handed over yet.
        if full {
            b.section("other open sessions");
            for s in self.open_sessions()? {
                let d = self.draft(s.id)?;
                if !b.push_text(&render::open_session(&s, &d), Piece::OpenSession) {
                    left.sessions += 1;
                }
            }
        }

        // Work in progress, waiting and to do: one title line each (#92).
        // The agent calls show for an item it needs; a message about one
        // still brings its body. Recorded as `title_only`. Their room
        // is what the budget has left, and at least `START_TITLES_MAX`
        // percent of it, under the harness's limit less the room the
        // closing lines take. What did not fit is counted per section, as
        // entries of its own kind, with where it is listed (#310).
        let mut cut = Vec::new();
        if full {
            b.budget = budget.max(b.used + budget * START_TITLES_MAX / 100);
            b.chars_max = chars.saturating_sub(left.room(&all_cut));
            for section in &titles {
                b.section(section.heading.clone());
                cut.extend(section.place(|line| match line {
                    TitleLine::Entry(t, text) => b.push_title(text, *t),
                    TitleLine::Summary(text, _) => b.push_text(text, Piece::Waiting),
                }));
            }
        }

        // Always said, past the budget, in the room kept for them:
        // otherwise nothing tells the agent what is missing.
        if let Some(note) = left.note(&cut) {
            b.section("left out");
            b.budget = usize::MAX;
            b.chars_max = chars;
            b.push_text(&note, Piece::Note);
        }

        b.finish(full)
    }

    /// Context for one user message (UserPromptSubmit hook). `changed` are
    /// the worktree's changed files (from git), relative to its root.
    /// The rules a shell command brings (#202): those with a command
    /// trigger it matches ([`command_matches`], read as `shell` writes it),
    /// each once per conversation (until it changes or the context starts
    /// over), within `budget`. The PreToolUse hook on shell commands sends
    /// it before the command runs. Recorded as a message's context, via the
    /// hook (`set_context_via`).
    pub fn context_command(
        &mut self,
        command: &str,
        shell: Shell,
        budget: usize,
        counter: &dyn TokenCounter,
    ) -> Result<Context> {
        self.check_atomic()?;
        let mark = self.event_mark()?;
        let rules: Vec<Rule> = self
            .list_rules(false)?
            .into_iter()
            .filter(|r| {
                r.triggers.iter().any(|t| match t {
                    RuleTrigger::Command(p) => command_matches(p, command, shell),
                    RuleTrigger::Words(_) => false,
                })
            })
            .collect();
        if rules.is_empty() {
            return Ok(Context::default());
        }
        let mut b = Builder::new(self, counter, "prompt", budget, mark, COMMAND_PREAMBLE)?;
        b.message = Some(message_start(&format!("$ {command}")));
        b.section("rules");
        let why = BTreeSet::from([Signal::Trigger]);
        for r in &rules {
            let t = Target::Rule(r.id);
            if !b.already(t, &r.updated_at)? && !b.push(&render::rule_line(r), t, TRIGGER, &why) {
                b.index(rule_index_line(r), Some(t));
            }
        }
        b.finish(false)
    }

    pub fn context_prompt(
        &mut self,
        prompt: &str,
        changed: &[String],
        budget: usize,
        counter: &dyn TokenCounter,
    ) -> Result<Context> {
        self.context_prompt_with(prompt, changed, budget, counter, None)
    }

    /// [`Store::context_prompt`], with a relevance judge that decides on the
    /// entries only weak signals brought (see the module doc). If the judge
    /// fails, the mechanical selection stands and `judge_error` says why.
    pub fn context_prompt_with(
        &mut self,
        prompt: &str,
        changed: &[String],
        budget: usize,
        counter: &dyn TokenCounter,
        judge: Option<&dyn RelevanceJudge>,
    ) -> Result<Context> {
        self.check_atomic()?;
        // Masked before anything reads it (#389), whoever calls: the judge
        // gets `[secret: <kind>]`, never the key, and the selection is made
        // from the message the hook sees (it masks before it records), so
        // `nomd context --prompt` shows what the hook would bring.
        let prompt = crate::secrets::mask(prompt);
        let prompt = prompt.as_ref();
        // Before anything is read: a change after it is not in this text.
        let mark = self.event_mark()?;
        let conn = self.connection();
        let cited = cited_ids(prompt);
        let prompt_paths = paths_in(prompt);
        let terms = terms(prompt, MAX_TERMS);

        // ---- items
        let mut scores: HashMap<i64, f64> = HashMap::new();
        let mut why: HashMap<i64, BTreeSet<Signal>> = HashMap::new();
        let add = |scores: &mut HashMap<i64, f64>,
                   why: &mut HashMap<i64, BTreeSet<Signal>>,
                   id: i64,
                   s: f64,
                   signal: Signal| {
            *scores.entry(id).or_default() += s;
            why.entry(id).or_default().insert(signal);
        };
        for &id in &cited {
            add(&mut scores, &mut why, id, CITED, Signal::Cited);
        }
        {
            let mut stmt = conn.prepare("SELECT item_id, value FROM refs WHERE kind = 'file'")?;
            let refs = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
            for r in refs {
                let (id, value) = r?;
                let value = normalize_path(&value);
                if let Some((s, signal)) = path_score(&value, &prompt_paths, changed) {
                    add(&mut scores, &mut why, id, s, signal);
                }
            }
        }
        if let Some(q) = any_of(&terms) {
            // Only what may enter uncited (#249): a cited item enters by its
            // citation, and the rest would take the candidates' places and
            // set the best score the ratios are measured against.
            let mut stmt = conn.prepare(&format!(
                "SELECT i.id, bm25(items_fts, 10.0, 1.0), i.search_title, coalesce(i.search_body, ''),
                        i.title
                   FROM items_fts JOIN items i ON i.id = items_fts.rowid
                  WHERE items_fts MATCH ?1 AND {UNCITED_SQL}
                  ORDER BY 2, i.id LIMIT ?2"
            ))?;
            let hits = stmt
                .query_map(params![q, TEXT_CANDIDATES as i64], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        -r.get::<_, f64>(1)?,
                        format!("{} {}", r.get::<_, String>(2)?, r.get::<_, String>(3)?),
                        name_terms(&r.get::<_, String>(4)?),
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            for (id, s) in text_scores(&terms, &hits) {
                add(&mut scores, &mut why, id, s, Signal::Text);
            }
        }

        // Closed work, discarded and archived only when cited (a path also
        // finds them).
        let mut items: HashMap<i64, Item> = HashMap::new();
        for &id in scores.keys() {
            match self.get_item(id) {
                Ok(item) => {
                    if cited.contains(&id) || enters_uncited(&item) {
                        items.insert(id, item);
                    }
                }
                // A `#N` in the message that is no item of this project.
                Err(Error::NotFound(_)) => {}
                Err(e) => return Err(e),
            }
        }
        scores.retain(|id, _| items.contains_key(id));

        // ---- rules
        let mut rule_scores: HashMap<i64, f64> = HashMap::new();
        let mut rule_why: HashMap<i64, BTreeSet<Signal>> = HashMap::new();
        let rules = self.list_rules(false)?;
        // A path-scoped rule is about the work, which does not end at the
        // commit: the files of the commits not pushed yet count as changed
        // for rules (#170), not for items (there would be too many).
        let mut rule_changed: Vec<String> = changed.to_vec();
        if rules.iter().any(|r| !r.always)
            && let Some(w) = self.actor().worktree.as_deref()
        {
            rule_changed.extend(crate::git::unpushed_files(Path::new(w)));
        }
        for r in &rules {
            if r.always {
                rule_scores.insert(r.id, ALWAYS_RULE);
                rule_why.entry(r.id).or_default().insert(Signal::AlwaysRule);
            } else if let Ok(Some(m)) = scope_matcher(&r.scope) {
                // An invalid scope, stored before they were refused (#308),
                // does not take the context down: `nomd verify` names it.
                let s = if prompt_paths.iter().any(|p| m.is_match(p)) {
                    Some((PATH_IN_PROMPT, Signal::PathInPrompt))
                } else if rule_changed.iter().any(|p| m.is_match(normalize_path(p))) {
                    Some((PATH_CHANGED, Signal::PathChanged))
                } else {
                    None
                };
                if let Some((s, signal)) = s {
                    rule_scores.insert(r.id, s);
                    rule_why.entry(r.id).or_default().insert(signal);
                }
            }
        }
        if let Some(q) = any_of(&terms) {
            let mut stmt = conn.prepare(
                "SELECT r.id, bm25(rules_fts), r.search_text, r.text
                   FROM rules_fts JOIN rules r ON r.id = rules_fts.rowid
                  WHERE rules_fts MATCH ?1 AND r.active = 1 AND r.always = 0
                  ORDER BY 2, r.id LIMIT ?2",
            )?;
            let hits = stmt
                .query_map(params![q, TEXT_CANDIDATES as i64], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        -r.get::<_, f64>(1)?,
                        r.get::<_, String>(2)?,
                        name_terms(&r.get::<_, String>(3)?),
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            for (id, s) in text_scores(&terms, &hits) {
                *rule_scores.entry(id).or_default() += s;
                rule_why.entry(id).or_default().insert(Signal::Text);
            }
        }
        // A rule's words in the message bring it whatever the ranking of
        // the search did with them (#202, the release of #170).
        let stems = message_stems(prompt);
        for r in rules.iter().filter(|r| !r.always) {
            if r.triggers.iter().any(|t| match t {
                RuleTrigger::Words(w) => words_trigger(w, &stems),
                RuleTrigger::Command(_) => false,
            }) {
                *rule_scores.entry(r.id).or_default() += TRIGGER;
                rule_why.entry(r.id).or_default().insert(Signal::Trigger);
            }
        }

        let mut b = Builder::new(self, counter, "prompt", budget, mark, PROMPT_PREAMBLE)?;
        b.message = Some(message_start(prompt));

        // ---- relevance judge: entries only weak signals brought, that
        // would enter and the session has not been given yet.
        let mut judged = Vec::new();
        let mut kept = Vec::new();
        let mut dropped_items = Vec::new();
        let mut dropped_rules = Vec::new();
        let mut judge_error = None;
        let mut judge_declined = None;
        let mut judge_took = None;
        if let Some(judge) = judge {
            // Weak entries the session was not given yet, strongest first.
            // The judge reads the first JUDGE_MAX of each; when it answers,
            // every weak entry it did not keep stays out, those past the
            // cap included (they would rank below the ones it read). The
            // signals decide which reach the threshold, the bonuses only
            // order them, as in the text (#250).
            let mut weak_items: Vec<(i64, f64)> = Vec::new();
            // Those the conversation has: not judged, since they are not
            // given again.
            let mut weak_given: Vec<i64> = Vec::new();
            for (&id, &s) in &scores {
                let i = &items[&id];
                if weak(&why[&id]) && s >= THRESHOLD {
                    if b.already(Target::Item(id), &i.updated_at)? {
                        weak_given.push(id);
                    } else {
                        weak_items.push((id, s + item_bonus(i)));
                    }
                }
            }
            weak_items.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
            let mut weak_rules: Vec<(i64, f64)> = Vec::new();
            for (&id, &s) in &rule_scores {
                let Some(r) = rules.iter().find(|r| r.id == id) else {
                    continue;
                };
                if weak(&rule_why[&id])
                    && s >= THRESHOLD
                    && !b.already(Target::Rule(id), &r.updated_at)?
                {
                    weak_rules.push((id, s));
                }
            }
            weak_rules.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));

            let mut candidates = Vec::new();
            for &(id, _) in weak_items.iter().take(JUDGE_MAX) {
                let i = &items[&id];
                candidates.push(Candidate {
                    key: format!("#{id}"),
                    kind: i.kind.as_str().to_owned(),
                    title: i.title.clone(),
                    text: excerpt(i.body.as_deref().unwrap_or(""), JUDGE_BODY_CHARS),
                });
            }
            for &(id, _) in weak_rules.iter().take(JUDGE_MAX) {
                if let Some(r) = rules.iter().find(|r| r.id == id) {
                    candidates.push(Candidate {
                        key: format!("R{id}"),
                        kind: "rule".to_owned(),
                        title: excerpt(&r.text, JUDGE_BODY_CHARS),
                        text: String::new(),
                    });
                }
            }
            // Asked right before the judge would be, after the reading
            // above: with too little time left, as without a judge (#700).
            let declined = (!candidates.is_empty()).then(|| judge.declines()).flatten();
            if let Some(why) = declined {
                judge_declined = Some(why);
            } else if !candidates.is_empty() {
                let handoff = self.latest_handoff()?;
                let ask = RelevanceAsk {
                    message: prompt,
                    handoff: handoff.as_deref(),
                    candidates: &candidates,
                };
                let asked = std::time::Instant::now();
                let answer = judge.relevant(&ask);
                judge_took = Some(asked.elapsed());
                match answer {
                    Ok(keep) => {
                        for (id, _) in weak_items {
                            let key = format!("#{id}");
                            if keep.contains(&key) {
                                why.entry(id).or_default().insert(Signal::Judged);
                                kept.push(key);
                            } else {
                                // Its signals go with it: brought back as
                                // the blocker or parent of an entry that
                                // stays, it comes by that signal alone, not
                                // by the match the judge refused (#303).
                                scores.remove(&id);
                                why.remove(&id);
                                dropped_items.push(id);
                            }
                        }
                        for (id, _) in weak_rules {
                            let key = format!("R{id}");
                            if keep.contains(&key) {
                                rule_why.entry(id).or_default().insert(Signal::Judged);
                                kept.push(key);
                            } else {
                                rule_scores.remove(&id);
                                dropped_rules.push(id);
                            }
                        }
                    }
                    // The mechanical selection stands; what the judge was
                    // to decide on says so (#291), those past the cap
                    // included: a judge that answered would have left them
                    // out.
                    Err(e) => {
                        for (id, _) in weak_items {
                            why.entry(id).or_default().insert(Signal::JudgeFailed);
                        }
                        for (id, _) in weak_rules {
                            rule_why.entry(id).or_default().insert(Signal::JudgeFailed);
                        }
                        judge_error = Some(e);
                    }
                }
                judged = candidates.into_iter().map(|c| c.key).collect();
            }
            // A weak entry the conversation has brings no blocker or parent
            // either: they come only for what the judge kept, and it was
            // not asked, nor called when there was nothing else to ask
            // (#312). If it failed, the mechanical selection stands, and so
            // it does, as without a judge, if it declined. With nothing
            // else to ask it does not decline either, however little time
            // is left: it would not be called, so its time changes nothing
            // (#700).
            if judge_error.is_none() && judge_declined.is_none() {
                for id in weak_given {
                    scores.remove(&id);
                    why.remove(&id);
                }
            }
        }

        // Graph: what blocks a relevant item, and its parent.
        let relevant: Vec<i64> = scores
            .iter()
            .filter(|(_, s)| **s >= THRESHOLD)
            .map(|(id, _)| *id)
            .collect();
        for id in relevant {
            let mut stmt = conn.prepare(
                "SELECT l.src_id FROM links l JOIN items s ON s.id = l.src_id
                  WHERE l.kind = 'blocks' AND l.dst_id = ?1
                    AND s.status NOT IN ('done','discarded')",
            )?;
            let blockers = stmt
                .query_map([id], |r| r.get::<_, i64>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let parent = items[&id].parent_id;
            for (other, s, signal) in blockers
                .into_iter()
                .map(|b| (b, BLOCKER, Signal::Blocker))
                .chain(parent.map(|p| (p, PARENT, Signal::Parent)))
            {
                if let std::collections::hash_map::Entry::Vacant(slot) = items.entry(other) {
                    let item = self.get_item(other)?;
                    if item.archived || item.status.is_closed() {
                        continue;
                    }
                    slot.insert(item);
                }
                add(&mut scores, &mut why, other, s, signal);
            }
        }
        // What the graph brought back is not left out (#303).
        let dropped: Vec<String> = dropped_items
            .into_iter()
            .filter(|id| !scores.contains_key(id))
            .map(|id| format!("#{id}"))
            .chain(dropped_rules.into_iter().map(|id| format!("R{id}")))
            .collect();

        // The same score as the judge's list and the graph: the signals'
        // points reach the threshold, the bonuses only order (#250).
        let mut ranked: Vec<(i64, f64, f64)> = scores
            .into_iter()
            .filter(|(_, s)| *s >= THRESHOLD)
            .map(|(id, s)| (id, s, s + item_bonus(&items[&id])))
            .collect();
        ranked.sort_by(|a, b| b.2.total_cmp(&a.2).then(a.0.cmp(&b.0)));

        // ---- output
        b.section("rules");
        let mut ranked_rules: Vec<(i64, f64)> = rule_scores
            .into_iter()
            .filter(|(_, s)| *s >= THRESHOLD)
            .collect();
        ranked_rules.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        for (id, score) in ranked_rules {
            let Some(r) = rules.iter().find(|r| r.id == id) else {
                continue;
            };
            let t = Target::Rule(id);
            if !b.already(t, &r.updated_at)?
                && !b.push(&render::rule_line(r), t, score, &rule_why[&id])
            {
                b.index(rule_index_line(r), Some(t));
            }
        }

        b.section("items");
        for (id, score, _) in ranked {
            let i = &items[&id];
            let t = Target::Item(id);
            if b.already(t, &i.updated_at)? {
                continue;
            }
            // Given whole in this epoch and changed since by someone else:
            // the conversation still has it, so only the changes (#128).
            let block = match self.item_given_at(id)? {
                Some((since, seen)) => {
                    let events = self.item_events_since(id, &since, seen)?;
                    // The new body whole, as the first one came (#174).
                    match render::changes(i, &since, &events) {
                        Some(changes) => changes,
                        None => continue,
                    }
                }
                None => match item_block(i) {
                    Ok(block) => block,
                    // Too long to come whole: the title line, recorded as
                    // not given, so `show` brings all of it.
                    Err(title) => {
                        if !b.push_title(&title, t) {
                            b.index(render::item_line(i), Some(t));
                        }
                        continue;
                    }
                },
            };
            if !b.push(&block, t, score, &why[&id]) {
                b.index(render::item_line(i), Some(t));
            }
        }

        let mut ctx = b.finish(false)?;
        ctx.judged = judged;
        ctx.kept = kept;
        ctx.dropped = dropped;
        ctx.judge_error = judge_error;
        ctx.judge_declined = judge_declined;
        ctx.judge_took = judge_took;
        Ok(ctx)
    }

    /// Decisions and notes related to item `id`, which the agent just
    /// claimed (MCP `claim`, #97): title lines under one heading, or an
    /// empty context when there is none (see the module doc).
    pub fn context_claim(
        &mut self,
        id: i64,
        counter: &dyn TokenCounter,
        judge: Option<&dyn RelevanceJudge>,
    ) -> Result<Context> {
        self.context_related(id, "MCP claim", counter, judge)
    }

    /// Whether `show` of item `id` should bring its related decisions and
    /// notes (#175): an open task, bug or debt that this conversation has
    /// not got since its last compaction and that `holder` (this
    /// conversation's claim name) does not hold, since a claim already
    /// brought them.
    pub fn show_brings_related(&self, id: i64, holder: &str) -> Result<bool> {
        let item = self.get_item(id)?;
        Ok(matches!(item.kind, Kind::Task | Kind::Bug | Kind::Debt)
            && !matches!(item.status, Status::Done | Status::Discarded)
            && item.claimed_by.as_deref() != Some(holder)
            && self.item_given_at(id)?.is_none())
    }

    /// [`Store::context_claim`] for whatever brought it (`via`: `MCP
    /// claim`, `MCP show`, `MCP set_status`), recorded under that name.
    pub fn context_related(
        &mut self,
        id: i64,
        via: &str,
        counter: &dyn TokenCounter,
        judge: Option<&dyn RelevanceJudge>,
    ) -> Result<Context> {
        let read = self.related_ask(id)?.judge(judge);
        self.give_related(read, via, counter)
    }

    /// Whether `i` may come as related in what `b` builds: a decision or
    /// note, live, that this conversation has not seen in this context
    /// epoch.
    fn may_relate(b: &Builder<'_>, i: &Item) -> Result<bool> {
        Ok(matches!(i.kind, Kind::Decision | Kind::Note)
            && enters_uncited(i)
            && !b.already(Target::Item(i.id), &i.updated_at)?
            && !b.listed(Target::Item(i.id))?)
    }

    /// The first step of [`Store::context_related`]: the decisions and
    /// notes that may be related to item `id`, for the judge.
    pub fn related_ask(&mut self, id: i64) -> Result<RelatedAsk> {
        self.check_atomic()?;
        let mark = self.event_mark()?;
        let conn = self.connection();
        let item = self.get_item(id)?;
        let mut scores: HashMap<i64, f64> = HashMap::new();
        // Linked either way: never judged.
        let mut linked: BTreeSet<i64> = BTreeSet::new();
        {
            let mut stmt = conn.prepare(
                "SELECT dst_id FROM links WHERE src_id = ?1
                 UNION SELECT src_id FROM links WHERE dst_id = ?1",
            )?;
            for other in stmt.query_map([id], |r| r.get::<_, i64>(0))? {
                let other = other?;
                *scores.entry(other).or_default() += CITED;
                linked.insert(other);
            }
        }
        {
            let mut stmt = conn.prepare(
                "SELECT o.item_id FROM refs r
                   JOIN refs o ON o.kind = 'file' AND o.value = r.value AND o.item_id <> r.item_id
                  WHERE r.item_id = ?1 AND r.kind = 'file'",
            )?;
            for other in stmt.query_map([id], |r| r.get::<_, i64>(0))? {
                *scores.entry(other?).or_default() += CLAIM_SAME_FILE;
            }
        }
        {
            let mut stmt = conn.prepare(
                "SELECT o.item_id FROM tags t JOIN tags o ON o.name = t.name AND o.item_id <> t.item_id
                  WHERE t.item_id = ?1",
            )?;
            for other in stmt.query_map([id], |r| r.get::<_, i64>(0))? {
                *scores.entry(other?).or_default() += CLAIM_SAME_TOPIC;
            }
        }
        let about = format!(
            "{} {}",
            item.title,
            excerpt(item.body.as_deref().unwrap_or(""), JUDGE_BODY_CHARS)
        );
        let terms = terms(&about, MAX_TERMS);
        if let Some(q) = any_of(&terms) {
            // Among decisions and notes that may enter only, the item
            // itself left out: either would be the best hit and squeeze
            // every ratio (#249).
            let mut stmt = conn.prepare(&format!(
                "SELECT i.id, bm25(items_fts, 10.0, 1.0), i.search_title, coalesce(i.search_body, ''),
                        i.title
                   FROM items_fts JOIN items i ON i.id = items_fts.rowid
                  WHERE items_fts MATCH ?1 AND i.id <> ?3 AND i.kind IN ('decision', 'note')
                    AND {UNCITED_SQL}
                  ORDER BY 2, i.id LIMIT ?2"
            ))?;
            let hits = stmt
                .query_map(params![q, TEXT_CANDIDATES as i64, id], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        -r.get::<_, f64>(1)?,
                        format!("{} {}", r.get::<_, String>(2)?, r.get::<_, String>(3)?),
                        name_terms(&r.get::<_, String>(4)?),
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            for (other, s) in text_scores(&terms, &hits) {
                *scores.entry(other).or_default() += s;
            }
        }

        // Only to tell what the conversation has: nothing is given here.
        let b = Builder::new(self, &DEFAULT_COUNTER, "pulled", CLAIM_BUDGET, mark, "")?;
        // Those that reach the threshold, strongest first.
        let mut ranked: Vec<(Item, f64)> = Vec::new();
        for (other, s) in scores {
            if s < THRESHOLD || other == id {
                continue;
            }
            let i = self.get_item(other)?;
            if Self::may_relate(&b, &i)? {
                ranked.push((i, s));
            }
        }
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.id.cmp(&b.0.id)));
        let candidates: Vec<Candidate> = ranked
            .iter()
            .filter(|(i, _)| !linked.contains(&i.id))
            .take(JUDGE_MAX)
            .map(|(i, _)| Candidate {
                key: format!("#{}", i.id),
                kind: i.kind.as_str().to_owned(),
                title: i.title.clone(),
                text: excerpt(i.body.as_deref().unwrap_or(""), JUDGE_BODY_CHARS),
            })
            .collect();
        // Asked as the user would: what does this work need?
        let message = format!(
            "Work on #{id} ({}): {}. {}",
            item.kind.as_str(),
            item.title,
            excerpt(item.body.as_deref().unwrap_or(""), JUDGE_BODY_CHARS)
        );
        Ok(RelatedAsk {
            id,
            ranked: ranked.iter().map(|(i, _)| i.id).collect(),
            linked,
            candidates,
            message,
            handoff: self.latest_handoff()?,
        })
    }

    /// The last step of [`Store::context_related`]: gives what the judge
    /// kept, recorded as brought by `via`. Each entry is read again: one
    /// that another call gave this conversation while the judge read, or
    /// that was discarded meanwhile, stays out.
    pub fn give_related(
        &mut self,
        read: RelatedRead,
        via: &str,
        counter: &dyn TokenCounter,
    ) -> Result<Context> {
        self.check_atomic()?;
        let mark = self.event_mark()?;
        let RelatedRead {
            ask,
            answer,
            declined,
        } = read;
        let id = ask.id;
        let mut ranked = ask.ranked;
        let mut judged = Vec::new();
        let mut kept = Vec::new();
        let mut dropped = Vec::new();
        let mut judge_error = None;
        if let Some(answer) = answer {
            judged = ask.candidates.into_iter().map(|c| c.key).collect();
            match answer {
                // Every weak entry it did not keep stays out, those past
                // the cap included.
                Ok(keep) => {
                    kept = judged
                        .iter()
                        .filter(|k| keep.contains(k))
                        .cloned()
                        .collect();
                    ranked.retain(|i| {
                        let key = format!("#{i}");
                        let stays = ask.linked.contains(i) || keep.contains(&key);
                        if !stays {
                            dropped.push(key);
                        }
                        stays
                    });
                }
                Err(e) => judge_error = Some(e),
            }
        }

        let mut b = Builder::new(self, counter, "pulled", CLAIM_BUDGET, mark, "")?;
        b.via = Some(via.to_owned());
        b.section(format!(
            "decisions and notes related to #{id} (titles only: call show for details)"
        ));
        let mut listed = 0;
        for other in ranked {
            if listed == CLAIM_MAX {
                break;
            }
            let i = self.get_item(other)?;
            if !Self::may_relate(&b, &i)? {
                continue;
            }
            if !b.push_title(&render::item_line(&i), Target::Item(other)) {
                break;
            }
            listed += 1;
        }
        let mut ctx = b.finish(false)?;
        ctx.judged = judged;
        ctx.kept = kept;
        ctx.dropped = dropped;
        ctx.judge_error = judge_error;
        ctx.judge_declined = declined;
        Ok(ctx)
    }

    /// The newest recorded handoff, as the judge reads it: what the
    /// conversation is probably continuing.
    fn latest_handoff(&self) -> Result<Option<String>> {
        Ok(self
            .connection()
            .query_row(
                "SELECT summary, next_step FROM sessions WHERE summary IS NOT NULL
                  ORDER BY coalesce(handoff_event, 0) DESC, id DESC LIMIT 1",
                [],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)),
            )
            .optional()?
            .map(|(done, next)| {
                let mut s = format!("done: {}", excerpt(&done, JUDGE_HANDOFF_CHARS));
                if let Some(next) = next {
                    s.push_str(&format!("\nnext: {}", excerpt(&next, JUDGE_HANDOFF_CHARS)));
                }
                s
            }))
    }
}

/// `#12` references in free text (not `abc#12`, not `#12a`).
pub(crate) fn cited_ids(text: &str) -> Vec<i64> {
    let mut out = Vec::new();
    let chars: Vec<char> = text.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        if c != '#' || (i > 0 && chars[i - 1].is_alphanumeric()) {
            continue;
        }
        let digits: String = chars[i + 1..]
            .iter()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        let after = chars.get(i + 1 + digits.len());
        if digits.is_empty() || after.is_some_and(|c| c.is_alphanumeric() || *c == '_') {
            continue;
        }
        if let Ok(id) = digits.parse::<i64>()
            && !out.contains(&id)
        {
            out.push(id);
        }
    }
    out
}

/// Forward slashes, no leading `./`.
fn normalize_path(p: &str) -> String {
    let p = p.replace('\\', "/");
    p.strip_prefix("./").unwrap_or(&p).to_owned()
}

/// Things in the prompt that look like file paths: contain a slash, or end
/// in `.ext`. The `:line` and `:line:column` suffixes (rustc, clippy and
/// test output) are dropped before the test.
fn paths_in(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for raw in text.split(|c: char| c.is_whitespace() || "\"'`()[]{}<>,;".contains(c)) {
        let mut w = raw.trim_end_matches(['.', ':', '!', '?']);
        while let Some((p, n)) = w.rsplit_once(':')
            && !n.is_empty()
            && n.chars().all(|c| c.is_ascii_digit())
        {
            w = p;
        }
        if w.contains("://") || w.is_empty() {
            continue;
        }
        let has_slash = w.contains('/') || w.contains('\\');
        let has_ext = w.rsplit_once('.').is_some_and(|(name, ext)| {
            !name.is_empty()
                && (1..=6).contains(&ext.len())
                && ext.chars().all(|c| c.is_ascii_alphanumeric())
                && ext.chars().any(|c| c.is_ascii_alphabetic())
        });
        if has_slash || has_ext {
            let p = normalize_path(w);
            if !out.contains(&p) {
                out.push(p);
            }
        }
    }
    out
}

/// Same file, allowing one side to be a suffix of the other
/// (`store.rs` ~ `crates/nomd-core/src/store.rs`).
fn same_file(a: &str, b: &str) -> bool {
    a == b
        || a.strip_suffix(b).is_some_and(|p| p.ends_with('/'))
        || b.strip_suffix(a).is_some_and(|p| p.ends_with('/'))
}

fn path_score(value: &str, prompt_paths: &[String], changed: &[String]) -> Option<(f64, Signal)> {
    if prompt_paths.iter().any(|p| same_file(value, p)) {
        Some((PATH_IN_PROMPT, Signal::PathInPrompt))
    } else if changed.iter().any(|p| same_file(value, &normalize_path(p))) {
        Some((PATH_CHANGED, Signal::PathChanged))
    } else {
        None
    }
}

/// Whether an item may enter a context without a citation: not archived,
/// not discarded, and not done work (a task, debt or bug). [`UNCITED_SQL`]
/// says the same in SQL.
fn enters_uncited(item: &Item) -> bool {
    !(item.archived
        || item.status == Status::Discarded
        || (item.status == Status::Done && item.kind.is_work()))
}

/// [`enters_uncited`] as a condition on `items i`, for the full-text
/// queries (#249): what cannot enter is left out before the ranking, so it
/// neither takes the `TEXT_CANDIDATES` places nor sets the best score that
/// `TEXT_MIN_RATIO` is measured against. Closed work never leaves the
/// index and only grows.
const UNCITED_SQL: &str = "NOT i.archived AND i.status <> 'discarded'
                    AND NOT (i.status = 'done' AND i.kind IN ('task', 'debt', 'bug'))";

/// One full-text hit: id, BM25 score (higher is better), its normalized
/// text and the terms its title writes as names ([`name_terms`]).
type Hit = (i64, f64, String, Vec<String>);

/// Text score per hit: `TEXT × score / best`, kept only when the ratio is
/// at least `TEXT_MIN_RATIO` and the hit matches at least two of the
/// prompt's terms (or the only one): one common word is not enough. A
/// single term is enough when the hit's title writes it as a name
/// (PostgreSQL, FTS5): then it says what the item is about.
fn text_scores(terms: &[String], hits: &[Hit]) -> Vec<(i64, f64)> {
    let Some(best) = hits.iter().map(|h| h.1).reduce(f64::max) else {
        return Vec::new();
    };
    if best <= 0.0 {
        return Vec::new();
    }
    let need = terms.len().min(2);
    hits.iter()
        .filter_map(|(id, score, text, names)| {
            let ratio = score / best;
            let words: Vec<&str> = text.split(' ').collect();
            let matched: Vec<&String> = terms
                .iter()
                .filter(|t| words.contains(&t.as_str()))
                .collect();
            let enough = matched.len() >= need || matched.iter().any(|t| names.contains(t));
            (ratio >= TEXT_MIN_RATIO && enough).then_some((*id, TEXT * ratio))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cited() {
        assert_eq!(
            cited_ids("fix #12 and #3, not a#4 nor #5x; #12 again"),
            [12, 3]
        );
        assert_eq!(cited_ids("#7."), [7]);
    }

    #[test]
    fn paths() {
        let p = paths_in("look at `crates/nomd/src/main.rs:42` and store.rs, see https://x.y/z.");
        assert_eq!(p, ["crates/nomd/src/main.rs", "store.rs"]);
        // Line and column, as rustc, clippy and the tests write them (#302):
        // with a slash, and without one (the extension is `rs`, not `rs:120`).
        let p = paths_in("error at a.rs:1:2, src/store.rs:120:9: and store.rs:120:9.");
        assert_eq!(p, ["a.rs", "src/store.rs", "store.rs"]);
        assert_eq!(paths_in(r"see C:\x\y.rs:3:4"), ["C:/x/y.rs"]);
        assert!(paths_in("at 10:30:15 and std::fs::read").is_empty());
        assert!(paths_in("version 1.2 is out. Done.").is_empty());
        assert!(same_file("crates/nomd-core/src/store.rs", "store.rs"));
        assert!(same_file("store.rs", "src/store.rs"));
        assert!(!same_file("crates/x/restore.rs", "store.rs"));
    }

    #[test]
    fn char_ratio() {
        assert_eq!(CharRatio(3.0).tokens("abcd"), 2);
        assert_eq!(CharRatio(3.0).tokens("ção"), 1);
    }

    /// The line break `add` puts at the end of an entry counts against the
    /// budget (#307): two entries of 11 characters cost 5 tokens each as
    /// written, but go out as 12 characters, 6 tokens each, so only one
    /// fits a budget of 10.
    #[test]
    fn the_added_line_break_counts() {
        let s = Store::open_in_memory(crate::Actor {
            session_id: None,
            agent: None,
            branch: Some("main".into()),
            worktree: None,
        })
        .unwrap();
        let counter = CharRatio(2.2);
        let mut b = Builder::new(&s, &counter, "prompt", 10, 0, "").unwrap();
        assert!(b.push_text("abcdefghijk", Piece::Note));
        assert!(!b.push_text("lmnopqrstuv", Piece::Note));
        assert_eq!(b.used, b.records.iter().map(|r| r.tokens).sum::<usize>());
        // Under a section too: 6 + 3 for "## x\n" + 2 for "ab\n" (1 as
        // written) is past 10.
        b.section("x");
        assert!(!b.push_text("ab", Piece::Note));
        let c = b.finish(false).unwrap();
        assert_eq!(c.text, "abcdefghijk\n");
        assert!(c.tokens <= 10, "{c:?}");
    }

    #[test]
    fn uncited_sql_says_what_enters_uncited_says() {
        let mut s = Store::open_in_memory(crate::Actor {
            session_id: None,
            agent: None,
            branch: Some("main".into()),
            worktree: None,
        })
        .unwrap();
        let kinds = [
            Kind::Task,
            Kind::Debt,
            Kind::Bug,
            Kind::Decision,
            Kind::Note,
        ];
        let statuses = [
            Status::Open,
            Status::InProgress,
            Status::Blocked,
            Status::Done,
            Status::Discarded,
        ];
        // Every combination the schema's CHECKs allow, the ones the state
        // triggers refuse too (a done decision, say): they step aside while
        // a branch discard restores.
        s.connection()
            .execute("INSERT INTO meta(key, value) VALUES ('restoring', '1')", [])
            .unwrap();
        let mut ids = Vec::new();
        for kind in kinds {
            for status in statuses {
                for archived in [false, true] {
                    if archived && !status.is_closed() {
                        continue; // the schema refuses it
                    }
                    let id = s.create_item(crate::NewItem::new(kind, "an item")).unwrap();
                    s.connection()
                        .execute(
                            "UPDATE items SET status = ?2, archived = ?3,
                                    blocked_reason = iif(?2 = 'blocked', 'outside', NULL),
                                    closed_at = iif(?2 IN ('done', 'discarded'), updated_at, NULL)
                              WHERE id = ?1",
                            params![id, status.as_str(), archived],
                        )
                        .unwrap();
                    ids.push(id);
                }
            }
        }
        let mut stmt = s
            .connection()
            .prepare(&format!("SELECT i.id FROM items i WHERE {UNCITED_SQL}"))
            .unwrap();
        let by_sql: BTreeSet<i64> = stmt
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let by_rust: BTreeSet<i64> = ids
            .into_iter()
            .filter(|&id| enters_uncited(&s.get_item(id).unwrap()))
            .collect();
        assert_eq!(by_sql, by_rust);
        // Work neither done nor discarded, decisions and notes not
        // discarded; none archived.
        assert_eq!(by_rust.len(), 3 * 3 + 2 * 4);
    }

    /// Another session changes an item of the focus right after the start
    /// of a session read the to-do list (#417): a trace on its connection
    /// writes from a second one when the statement after that read begins,
    /// so any later read of the list sees the change. What the focus left
    /// out comes from the read the titles come from: counted from a second
    /// read, an item leaving the list made the `usize` subtraction
    /// overflow, and one coming back showed as "outside the focus: 1 more"
    /// with every item in the focus. Data that holds still between the
    /// reads (`tests/focus.rs`) tells neither apart from one read.
    #[test]
    fn start_titles_counts_outside_the_focus_from_the_same_read() {
        use rusqlite::trace::{TraceEvent, TraceEventCodes};
        use std::sync::{Arc, Mutex};

        let actor = crate::Actor {
            worktree: Some("/repo/main".into()),
            ..crate::Actor::default()
        };
        // Whether the item leaves the list (open -> in_progress) or comes
        // back to it (in_progress -> open) between the reads.
        for leaves in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let db = dir.path().join("state.db");
            let mut s = Store::open(&db, actor.clone()).unwrap();
            let seen = s.list_topics().unwrap().0;
            s.create_topic(
                crate::topics::NewTopic {
                    name: "parser".into(),
                    description: "Lexer, parser and syntax errors of the input".into(),
                    seen_version: Some(seen),
                    ..Default::default()
                },
                &crate::topics::NoJudge,
            )
            .unwrap();
            let ids: Vec<i64> = ["Fix the lexer", "Parse the flags", "Report the column"]
                .into_iter()
                .map(|title| {
                    let mut new = crate::NewItem::new(Kind::Task, title);
                    new.tags = vec!["parser".into()];
                    s.create_item(new).unwrap()
                })
                .collect();
            s.set_focus(&["parser".into()]).unwrap();
            let moved = ids[1];
            if !leaves {
                s.set_status(moved, Status::InProgress, None).unwrap();
            }

            // The other session, and what its write gave (once).
            let mut other = Store::open(&db, actor.clone()).unwrap();
            let to = if leaves {
                Status::InProgress
            } else {
                Status::Open
            };
            let wrote: Arc<Mutex<Vec<String>>> = Arc::default();
            let log = Arc::clone(&wrote);
            let mut read = false;
            s.connection_mut()
                .trace_v2(
                    TraceEventCodes::SQLITE_TRACE_STMT,
                    Some(move |event: TraceEvent<'_>| {
                        let TraceEvent::Stmt(_, sql) = event else {
                            return;
                        };
                        let mut log = log.lock().unwrap();
                        if read && log.is_empty() {
                            log.push(format!("{:?}", other.set_status(moved, to, None)));
                        }
                        read |= sql.contains("FROM todo i WHERE i.status = 'open'");
                    }),
                )
                .unwrap();
            let sections = s.start_titles().unwrap();
            s.connection_mut()
                .trace_v2(TraceEventCodes::empty(), None::<fn(TraceEvent<'_>)>)
                .unwrap();
            assert_eq!(*wrote.lock().unwrap(), ["Ok(())"], "leaves: {leaves}");
            assert_eq!(s.get_item(moved).unwrap().status, to, "leaves: {leaves}");

            // The titles are those of the read before the change, and no
            // line says anything is outside the focus.
            let todo = sections.last().unwrap();
            let mut shown = Vec::new();
            let mut summaries = Vec::new();
            for line in &todo.lines {
                match line {
                    TitleLine::Entry(target, _) => shown.push(target.parts()),
                    TitleLine::Summary(text, _) => summaries.push(text.as_str()),
                }
            }
            let before: Vec<i64> = if leaves {
                ids.clone()
            } else {
                vec![ids[0], ids[2]]
            };
            let items: Vec<_> = before.iter().map(|&id| ("item", id)).collect();
            assert_eq!(shown, items, "leaves: {leaves}");
            assert_eq!(
                todo.heading,
                format!(
                    "todo in this worktree's focus: parser (titles of all {})",
                    before.len()
                )
            );
            assert!(summaries.is_empty(), "leaves: {leaves}: {summaries:?}");
        }
    }

    /// #799: a delivery whose entries are written across the turn of a second
    /// is recorded at one time, so a message with no call in the log, told by
    /// its second, still counts one.
    #[test]
    fn a_delivery_that_crosses_a_second_is_one_message() {
        use rusqlite::trace::{TraceEvent, TraceEventCodes};
        let mut s = Store::open_in_memory(crate::Actor::default()).unwrap();
        let new =
            |s: &mut Store, t: &str| s.create_item(crate::NewItem::new(Kind::Task, t)).unwrap();
        let (a, b) = (new(&mut s, "one"), new(&mut s, "other"));
        let sid = s.start_session(Some("claude-1")).unwrap();
        // Each entry is written more than a second after the one before.
        s.connection_mut()
            .trace_v2(
                TraceEventCodes::SQLITE_TRACE_STMT,
                Some(|event: TraceEvent<'_>| {
                    if let TraceEvent::Stmt(_, sql) = event
                        && sql.starts_with("INSERT INTO injections")
                    {
                        std::thread::sleep(std::time::Duration::from_millis(1100));
                    }
                }),
            )
            .unwrap();
        let begun = std::time::Instant::now();
        let ctx = s
            .context_prompt(&format!("#{a} #{b}"), &[], PROMPT_BUDGET, &DEFAULT_COUNTER)
            .unwrap();
        assert_eq!(ctx.injected, 2);
        assert!(begun.elapsed().as_millis() >= 2200, "the entries waited");

        let log = s.injection_log(sid).unwrap();
        assert!(log.iter().all(|j| j.at == log[0].at), "{log:?}");
        let st = s.session_stat(sid).unwrap().unwrap();
        assert_eq!(st.prompts_with_context, 1, "{st:?}");
    }
}

//! Context selection: what the hooks inject into the agent's conversation.
//! `nomd context [--prompt TEXT | --claim ID]` prints what would be injected,
//! without recording anything.
//!
//! Each part says how it works in its own documentation:
//!
//! - `start`: the start of a session, whose title lines are in `titles`;
//! - `prompt`: a message, with the relevance judge in `judge`;
//! - `rules`: the rules a message or a shell command brings (`shell` reads the
//!   command line);
//! - `related`: the decisions and notes that a claim or a `show` brings;
//! - `signal`: why an item or a rule comes, and the points of each reason
//!   (`matching` finds the ids, paths and words);
//! - `builder`: one text within its budget, and what is recorded of it;
//! - `given`: what the conversation already has, which does not come again;
//! - `guide`: the usage guide and the hints;
//! - `budget`: the budgets, how much of a hook's text a harness passes on, and
//!   the token estimate.

mod budget;
mod builder;
mod given;
mod guide;
mod judge;
mod matching;
mod prompt;
mod related;
mod rules;
mod shell;
mod signal;
mod start;
mod titles;

pub use budget::{
    CharRatio, DEFAULT_COUNTER, HookLimit, PROMPT_BUDGET, START_BUDGET, START_CHARS, TokenCounter,
    utf16_len,
};
pub use guide::{GUIDE, GUIDE_POINTER, HINT_DONE, HINT_REVIEW, HINT_START};
pub use judge::{Candidate, RelevanceAsk, RelevanceJudge};
pub(crate) use matching::cited_ids;
pub use related::{RelatedAsk, RelatedRead};
pub use rules::COMMAND_BUDGET;
pub(crate) use rules::{command_cost, scope_matcher};
pub use shell::{Shell, command_matches};
pub(crate) use shell::{
    command_pattern_problem, shell_commands, without_assignment, without_keyword,
};
pub use signal::Signal;
pub use start::LEFT_OUT_IDS;

/// What to inject, formatted to print.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Context {
    /// Empty when there is nothing new to say.
    pub text: String,
    pub tokens: usize,
    /// Entries injected in full (recorded in `injections`).
    pub injected: usize,
    /// Entries that did not fit: those of the title index, and those only
    /// counted in its "... and N more".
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
    /// How long the judge took to answer, or to fail; `None` when it was
    /// not asked (#503).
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
        /// The index's last line, "... and N more".
        Index => "index",
        /// The current time, at the start.
        Now => "now",
        /// What is overdue or due soon, at the start (#122).
        Due => "due",
        /// The markdown files archived for conversion still waiting, at
        /// the start (#133).
        Md => "md",
        /// The project brief with the objective below it (#668): the
        /// start's, or `todo`'s.
        Project => "project",
        /// A session running in parallel, at the start.
        OpenSession => "open session",
        /// A summary line of the start's to-do list: how many items are
        /// outside the focus (#167), or those waiting on another item
        /// (#120).
        Waiting => "waiting",
        /// The start's closing lines (what was left out and where it is),
        /// and its line on the automatic handoffs with no room (#489).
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

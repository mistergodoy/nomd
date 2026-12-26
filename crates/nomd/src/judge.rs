//! What the judges share. A judge is a language model asked about what is
//! being recorded or brought to a conversation:
//!
//! - whether a topic repeats another (`topic_judge.rs`);
//! - what kind of item a new one is (`kind_judge.rs`);
//! - whether it is already recorded, and what it bears on or contradicts
//!   (`similar.rs`);
//! - what priority the work a review returns has (`priority_judge.rs`);
//! - which entries a message needs (`relevance.rs`).
//!
//! Each has its own questions, variables and time to answer in. The one
//! that answers is Jev, TypeSafe AI's decision model ([`jev`]), or a Claude
//! model, through the Claude Code CLI ([`claude_cli`]).

pub(crate) mod claude_cli;
pub(crate) mod jev;

pub(crate) use claude_cli::{
    CLAUDE_MISSING, answer_json, fill, find_claude, run_claude, run_claude_within,
};

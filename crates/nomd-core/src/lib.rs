//! Core of nomd: a SQLite-backed replacement for the markdown files
//! (memory, handoff, todo, tech debt) that AI coding agents keep in a repo.
//!
//! Every write goes through [`Store`]: one `BEGIN IMMEDIATE` transaction per
//! operation that validates, writes and records its [`Event`]s, tagged with
//! the git branch it was made on. Each module documents how its part works.

pub mod branch;
pub mod context;
pub mod db;
pub mod draft;
pub mod encoding;
mod error;
pub mod export;
pub mod file_refs;
mod folder;
pub mod git;
pub mod images;
pub mod import;
pub mod location;
pub mod markdown;
pub mod mdarchive;
pub mod mdrefs;
pub mod metrics;
mod model;
pub mod process;
pub mod render;
pub mod rounds;
pub mod search;
pub mod secrets;
pub mod session_log;
pub mod shell_calls;
mod store;
pub mod text;
pub mod topics;
pub mod verify;

pub use error::{Error, Result};
pub use model::{
    Choice, Event, EventTarget, Item, ItemDetail, ItemFilter, ItemPatch, Kind, LinkInfo, LinkKind,
    NewItem, OwnerAnswer, PriorityBy, RefKind, ReturnedPriority, Rule, RulePatch, RuleTrigger,
    Session, Status, Waiting,
};
pub use store::{
    Actor, Answered, AskOwner, BRIEF_MAX_CHARS, CHANGED_WHILE_READ, CallOrigin, Compaction,
    Interrupt, JudgedPriority, Kept, NAME_MAX_CHARS, OBJECTIVE_MAX_CHARS, Opener, OwnerQuestion,
    PlanCreated, PlanStep, Progress, ReturnCheck, ReturnPriority, SessionBy, SessionKey,
    SessionSeen, Store, TodoView, WAIT_MARK, WORKFLOW_MAX_CHARS, WORKFLOW_NAME_MAX_CHARS, Workflow,
    choice_line, conversation_holder, item_version, objective_heading, objective_version,
    session_holder,
};

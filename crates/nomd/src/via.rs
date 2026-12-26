//! Who reads an answer, and how they make the calls it names: the MCP tools and
//! the commands name the same call each in its own words.

use nomd_core::Kind;

/// Who reads an answer that names a call to make (#378): an agent on the MCP
/// tools, or one running the CLI, which may have no MCP tools at all. Each
/// answer names the call the way its reader makes it: `update_item {"id": 7,
/// "kind": "bug"}` or `nomd update 7 --kind bug`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Via {
    Mcp,
    Cli,
}

impl Via {
    /// The call that links `src` to `dst` (an id, or a placeholder such as
    /// `<that bug>`).
    pub fn link(self, src: i64, kind: &str, dst: impl std::fmt::Display) -> String {
        match self {
            Via::Mcp => format!("link {{\"src\": {src}, \"kind\": \"{kind}\", \"dst\": {dst}}}"),
            Via::Cli => format!("nomd link {src} {kind} {dst}"),
        }
    }

    /// What changes an item: its body complemented, a field corrected.
    pub fn update(self) -> &'static str {
        match self {
            Via::Mcp => "update_item",
            Via::Cli => "nomd update",
        }
    }

    /// The call that makes item `id` a `kind`.
    pub fn set_kind(self, id: i64, kind: Kind) -> String {
        match self {
            Via::Mcp => format!("update_item {{\"id\": {id}, \"kind\": \"{kind}\"}}"),
            Via::Cli => format!("nomd update {id} --kind {kind}"),
        }
    }

    /// The call that tags item `id` with `topic`.
    pub fn add_tag(self, id: i64, topic: &str) -> String {
        match self {
            Via::Mcp => format!("update_item {{\"id\": {id}, \"add_tags\": [\"{topic}\"]}}"),
            Via::Cli => format!("nomd tag {id} --add {topic}"),
        }
    }

    /// The call that discards item `id`.
    pub fn discard(self, id: i64) -> String {
        match self {
            Via::Mcp => "set_status".to_owned(),
            Via::Cli => format!("nomd status {id} discarded"),
        }
    }

    /// The call that deactivates rule `id`.
    pub fn deactivate(self, id: i64) -> String {
        match self {
            Via::Mcp => "set_rule_active".to_owned(),
            Via::Cli => format!("nomd rule off {id}"),
        }
    }

    /// The call that changes rule `id`.
    pub fn edit_rule(self, id: i64) -> String {
        match self {
            Via::Mcp => "update_rule".to_owned(),
            Via::Cli => format!("nomd rule edit {id}"),
        }
    }

    /// What creates an item of `kind`.
    pub fn create(self, kind: Kind) -> String {
        match self {
            Via::Mcp => format!("create_item with kind {kind}"),
            Via::Cli => format!("nomd add --kind {kind}"),
        }
    }

    /// The call that shows item `id` (an id, or a placeholder such as
    /// `<that task>`) whole, its links included, even if the conversation
    /// already got it: without `full`, such an item comes as only what
    /// changed since (#493), with no word of what it was linked to before.
    pub fn show_full(self, id: impl std::fmt::Display) -> String {
        match self {
            Via::Mcp => format!("show {{\"id\": {id}, \"full\": true}}"),
            Via::Cli => format!("nomd show {id} --full"),
        }
    }
}

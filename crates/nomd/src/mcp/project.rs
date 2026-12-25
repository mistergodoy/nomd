//! The session's handoff, the brief and the objective.

use rmcp::handler::server::wrapper::Parameters;
use rmcp::{schemars, tool, tool_router};
use serde::Deserialize;

use super::{Nomd, ToolResult, flex};

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct RecordSession {
    /// What this session did, decided and left unfinished.
    summary: String,
    /// The concrete next step for whoever continues.
    next_step: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct CloseHandoff {
    /// The session whose handoff is done with (the number after "session").
    #[serde(alias = "session", alias = "session_id", deserialize_with = "flex::id")]
    id: i64,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct SetBrief {
    /// The whole brief (replaces the current one; empty clears it): what the
    /// project is, its stack and where things are. At most 2000 characters.
    text: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct SetObjective {
    /// The whole objective (replaces the current one; empty clears it):
    /// where the project wants to go, its mission. At most 1000 characters.
    text: String,
}

#[tool_router(router = project_tools, vis = "pub(super)")]
impl Nomd {
    #[tool(
        description = "Record this session's handoff: what was done and the next step. Call before ending. Include what is still open from the handoffs you received: recording takes them over.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    fn record_session(&self, Parameters(p): Parameters<RecordSession>) -> ToolResult {
        let id = self.with(true, |s| s.record_session(&p.summary, &p.next_step))?;
        Ok(format!("session {id} recorded"))
    }

    #[tool(
        description = "Close a pending handoff whose next step is done or dropped, when you will not record a handoff that carries it on.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    fn close_handoff(&self, Parameters(p): Parameters<CloseHandoff>) -> ToolResult {
        self.with(true, |s| s.close_handoff(p.id))?;
        Ok(format!("handoff of session {} closed", p.id))
    }

    #[tool(
        description = "Replace the project brief: what the project is, its stack and where things are, read at the start of every session.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    fn set_brief(&self, Parameters(p): Parameters<SetBrief>) -> ToolResult {
        let changed = self.with(true, |s| s.set_brief(&p.text))?;
        Ok(if changed {
            "brief updated"
        } else {
            "brief unchanged"
        }
        .to_owned())
    }

    #[tool(
        description = "Replace the project objective: where the project wants to go, its mission, read below the brief at the start of every session. A new decision that diverges from it goes to the owner as a question. The owner's to set: write it in their words.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    fn set_objective(&self, Parameters(p): Parameters<SetObjective>) -> ToolResult {
        let changed = self.with(true, |s| s.set_objective(&p.text))?;
        Ok(if changed {
            "objective updated"
        } else {
            "objective unchanged"
        }
        .to_owned())
    }
}

//! The project's workflows as MCP prompts (#906): in Claude Code each is a
//! command, `/mcp__nomd__queue`, which sends its text as the owner's message.
//! A client reads the list when it connects, so a workflow saved meanwhile
//! shows once the server is reconnected; the text of one already listed is
//! read at each use.
//!
//! A prompt is asked for by the owner, not by a conversation: nothing is
//! recorded, and no session is opened for it.

use nomd_core::Store;
use rmcp::ErrorData;
use rmcp::model::{GetPromptResult, Prompt, PromptMessage, Role};

use super::{Nomd, said};

/// What a menu shows of a workflow, at most.
const SUMMARY_CHARS: usize = 120;

/// A workflow's description: its first line, cut.
fn description(summary: &str) -> String {
    if summary.chars().count() <= SUMMARY_CHARS {
        return summary.to_owned();
    }
    let mut cut: String = summary.chars().take(SUMMARY_CHARS - 1).collect();
    cut.push('…');
    cut
}

pub(super) fn list(store: &Store) -> Result<Vec<Prompt>, ErrorData> {
    let all = store.workflows().map_err(internal)?;
    Ok(all
        .into_iter()
        .map(|w| Prompt::new(w.name.clone(), Some(description(w.summary())), None))
        .collect())
}

pub(super) fn get(store: &Store, name: &str) -> Result<GetPromptResult, ErrorData> {
    let w = store.workflow(name).map_err(|e| match e {
        nomd_core::Error::Invalid(why) => ErrorData::invalid_params(why, None),
        e => internal(e),
    })?;
    let summary = description(w.summary());
    let message = PromptMessage::new_text(Role::User, w.text);
    Ok(GetPromptResult::new(vec![message]).with_description(summary))
}

fn internal(e: nomd_core::Error) -> ErrorData {
    ErrorData::internal_error(said(e), None)
}

impl Nomd {
    /// Reads the store with `f` on a thread of its own: a call may hold it,
    /// and the server goes on reading meanwhile (#314).
    pub(super) async fn read_apart<T: Send + 'static>(
        &self,
        f: impl FnOnce(&Store) -> Result<T, ErrorData> + Send + 'static,
    ) -> Result<T, ErrorData> {
        let nomd = self.clone();
        let work = tokio::task::spawn_blocking(move || {
            let mut state = nomd.state();
            state
                .ready(None)
                .map_err(|why| ErrorData::internal_error(why, None))?;
            f(&state.store)
        });
        work.await
            .map_err(|e| ErrorData::internal_error(e.to_string(), None))?
    }
}

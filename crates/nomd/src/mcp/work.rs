//! Taking an item to work on, or to review.

use nomd_core::context::{Piece, RelatedRead};
use nomd_core::{Store, render};
use rmcp::handler::server::wrapper::Parameters;
use rmcp::{schemars, tool, tool_router};
use serde::Deserialize;

use super::answers::returned_start_line;
use super::{Nomd, ToolResult, flex};
use crate::similar::Via;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct Start {
    /// The item to start; default: the first of the to-do list.
    #[serde(
        default,
        alias = "item",
        alias = "item_id",
        deserialize_with = "flex::opt_id"
    )]
    id: Option<i64>,
    /// Take work in review to review it instead (the item given, or the first
    /// in review that this conversation did not submit): approve it with
    /// set_status done and a summary of what you checked, or return it with
    /// set_status in_progress and what is missing in reason.
    #[serde(default)]
    review: bool,
    /// Without id: only items with any of these topics (or their aliases),
    /// as todo takes them, whatever the worktree's focus; with review, only
    /// work in review of them.
    #[serde(default, alias = "tag", deserialize_with = "flex::strings")]
    tags: Vec<String>,
    /// With tags: only items with every topic given (without tags it
    /// changes nothing).
    #[serde(default)]
    all_tags: bool,
    /// Without id or review: ignore the worktree's focus (`nomd focus`),
    /// which otherwise keeps only its topics' items. tags already pass over
    /// the focus: with them it changes nothing.
    #[serde(default)]
    all_topics: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct Claim {
    #[serde(alias = "item", alias = "item_id", deserialize_with = "flex::id")]
    id: i64,
    /// Release this session's claim instead of taking one.
    #[serde(default)]
    release: bool,
}

#[tool_router(router = work_tools, vis = "pub(super)")]
impl Nomd {
    #[tool(
        description = "Start work: the item given, or the first of the to-do list (the next one). Claims it for this session and moves it to in_progress in one step, then shows it as show does (whole, or only what changed if this conversation already got it), with the decisions and notes related to it. Fails if another session holds it (without id, the first that no one holds is taken). Without id, the list is todo's with the same options: tags, only some topics' items, whatever the worktree's focus (a worktree with a focus takes only from its topics unless all_topics; with tags, all_topics changes nothing, nor all_tags without tags). With review: takes work in review to review it instead (the item given, or the first that this conversation did not submit; tags: only some topics' work).",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    fn start(&self, Parameters(p): Parameters<Start>) -> ToolResult {
        // The filters pick the item from a list (#635): the id names it.
        if p.id.is_some() && (!p.tags.is_empty() || p.all_topics) {
            return Err(
                "tags and all_topics pick the item start takes from the to-do list (or from the \
                 work in review): leave them out with id, which names the item"
                    .into(),
            );
        }
        if p.review && p.all_topics {
            return Err(
                "all_topics lifts the worktree's focus, which review does not follow: work in \
                 review is taken whatever its topics (tags keeps some of them)"
                    .into(),
            );
        }
        if p.review {
            return self.start_review(p.id, &p.tags, p.all_tags);
        }
        let (id, head, text, mark, ask) = self.with(true, |s| {
            let holder = Self::holder(s);
            let id = match p.id {
                Some(id) => s.start_item(Some(id), &holder)?,
                None => s.start_next(&holder, &p.tags, p.all_tags, p.all_topics)?,
            };
            let mark = s.event_mark()?;
            // As show answers (#131): an item this conversation already got
            // comes as what changed since (the start's own claim included),
            // not whole a second time (#493).
            let text = s.show_text(id, render::History::from_flags(false, false), false)?;
            // Work returned from review: its priority, Jev's pick or to
            // reassess (#659, #691).
            let returned = returned_start_line(s, id, Via::Mcp)?;
            let head = format!("#{id} -> in_progress, claimed by {holder}\n{returned}\n{text}");
            Ok((id, head, text, mark, s.related_ask(id)))
        })?;
        Ok(self.after_claim(head, ask, |s, head, read| {
            Self::started(s, head, (id, &text, mark), read, Piece::HintDone)
        }))
    }

    /// The end of `start`: what is related to item `id`, which `head` shows
    /// with `text` read at `mark`, recorded as given only now: a start
    /// cancelled while the judge read leaves it not given (#314).
    fn started(
        s: &mut Store,
        head: &str,
        (id, text, mark): (i64, &str, i64),
        read: nomd_core::Result<RelatedRead>,
        hint: Piece,
    ) -> nomd_core::Result<String> {
        let related = Self::related(s, read, "MCP start").text();
        s.record_pull_seen(id, "MCP start", text, mark)?;
        let line = match hint {
            Piece::HintReview => nomd_core::context::HINT_REVIEW,
            _ => nomd_core::context::HINT_DONE,
        };
        let hint = Self::hint(s, hint, "MCP start", line);
        Ok(Self::with_hint(
            format!("{head}\n{related}").trim_end().to_owned(),
            hint,
        ))
    }

    /// `start` with review (#553): takes work in review for this
    /// conversation to review, shown as `start` shows work; without an id,
    /// of the topics `tags` if any (#635).
    fn start_review(&self, id: Option<i64>, tags: &[String], all_tags: bool) -> ToolResult {
        let (id, head, text, mark, ask) = self.with(true, |s| {
            let holder = Self::holder(s);
            let id = match id {
                Some(id) => s.start_review(Some(id), &holder)?,
                None => s.start_next_review(&holder, tags, all_tags)?,
            };
            let mark = s.event_mark()?;
            let text = s.show_text(id, render::History::from_flags(false, false), false)?;
            let by = s
                .review_submitter(id)?
                .unwrap_or_else(|| "the owner".to_owned());
            let head = format!(
                "#{id} in review (submitted by {by}), taken by {holder} to review it\n\n{text}"
            );
            Ok((id, head, text, mark, s.related_ask(id)))
        })?;
        Ok(self.after_claim(head, ask, |s, head, read| {
            Self::started(s, head, (id, &text, mark), read, Piece::HintReview)
        }))
    }

    #[tool(
        description = "Claim a task, bug or debt for this session before working on it (fails if another session holds it; decisions and notes are not claimed), or release it. A claim is held on started work only: claiming an open item moves it to in_progress, like start. A claim also lists, by title, the decisions and notes related to the item that this work needs (call show for one), or says there is none new.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    fn claim(&self, Parameters(p): Parameters<Claim>) -> ToolResult {
        let (head, ask) = self.with(true, |s| {
            let holder = Self::holder(s);
            if p.release {
                s.release(p.id, Some(&holder))?;
                return Ok((format!("#{} released", p.id), None));
            }
            s.claim(p.id, &holder)?;
            let head = format!("#{} claimed by {holder}", p.id);
            Ok((head, Some(s.related_ask(p.id))))
        })?;
        let Some(ask) = ask else {
            return Ok(head);
        };
        Ok(self.after_claim(head, ask, |s, head, read| {
            let mut related = Self::related(s, read, "MCP claim");
            if related.list.is_empty() && related.looked {
                // Said and recorded (#175): a claim that brought nothing is
                // told apart from one never made. Not when the lookup
                // failed (#418): there may be some.
                related.list =
                    "no related decision or note that this conversation does not have already"
                        .to_owned();
                // The claim stands without the record.
                if let Err(e) = s.record_text(
                    "pulled",
                    Piece::Claim,
                    Some("MCP claim"),
                    &format!("#{}: {}", p.id, related.list),
                    &nomd_core::context::DEFAULT_COUNTER,
                ) {
                    eprintln!("nomd: recording what the claim of #{} said: {e}", p.id);
                }
            }
            let hint = Self::hint(
                s,
                Piece::HintDone,
                "MCP claim",
                nomd_core::context::HINT_DONE,
            );
            Ok(Self::with_hint(
                format!("{head}\n{}", related.text()).trim_end().to_owned(),
                hint,
            ))
        }))
    }
}

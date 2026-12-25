//! Reading: the to-do list, the lists, the search, an item whole.

use std::sync::PoisonError;

use nomd_core::context::Piece;
use nomd_core::{ItemFilter, Kind, Store, render};
use rmcp::handler::server::wrapper::Parameters;
use rmcp::{schemars, tool, tool_router};
use serde::Deserialize;

use super::related::Related;
use super::{Nomd, ToolResult, flex, parse_all};

/// How many items a search brings unless asked, here and in `nomd search`.
pub const SEARCH_LIMIT: usize = 20;

/// The most a search brings, here and in `nomd search` (#380).
pub const SEARCH_MAX: usize = 100;

/// The search limit asked for, refused out of 1 to [`SEARCH_MAX`] (#380),
/// as `nomd search --limit` is: 0 answered `(no matches)`, read as nothing
/// recorded on the subject, and was 1 here; past the most, the answer was
/// cut to it with nothing said.
fn search_limit(limit: Option<usize>) -> Result<usize, String> {
    match limit.unwrap_or(SEARCH_LIMIT) {
        n @ 1..=SEARCH_MAX => Ok(n),
        n => Err(format!(
            "limit is 1 to {SEARCH_MAX} (default {SEARCH_LIMIT}), not {n}"
        )),
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct Todo {
    /// Only the next N to-do items, most urgent first; a line says how
    /// many more there are. Default: all. The brief, the handoffs and the
    /// open sessions always come whole.
    #[serde(default, alias = "n", alias = "count")]
    limit: Option<usize>,
    /// Only items with any of these topics (or their aliases).
    #[serde(default, alias = "tag", deserialize_with = "flex::strings")]
    tags: Vec<String>,
    /// With tags: only items with every topic given (without tags it
    /// changes nothing).
    #[serde(default)]
    all_tags: bool,
    /// Ignore the worktree's focus (`nomd focus`), which otherwise keeps
    /// only its topics' items. tags already pass over the focus: with them
    /// it changes nothing.
    #[serde(default)]
    all_topics: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct ListItems {
    /// Filter by status (open, in_progress, review, awaiting_owner, blocked, done,
    /// discarded). Default: not closed.
    #[serde(default)]
    status: Vec<String>,
    /// Filter by kind (task, debt, decision, note, bug).
    #[serde(default)]
    kind: Vec<String>,
    /// Topics (or their aliases): items with any of them.
    #[serde(default, alias = "tag", deserialize_with = "flex::strings")]
    tags: Vec<String>,
    /// With tags: only items with every topic given.
    #[serde(default)]
    all_tags: bool,
    /// How many items at most, most urgent first. Default: 100; 0 lists all.
    #[serde(default, alias = "n", alias = "count")]
    limit: Option<usize>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct Search {
    /// Free text (accents and plurals don't matter). `word*` = prefix,
    /// "quoted phrase" = required, in order.
    query: String,
    /// 1 to 100. Default: 20.
    #[serde(default)]
    limit: Option<usize>,
    /// Only items with any of these topics (or their aliases).
    #[serde(default, alias = "tag", deserialize_with = "flex::strings")]
    tags: Vec<String>,
    /// With tags: only items with every topic given.
    #[serde(default)]
    all_tags: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct Show {
    #[serde(alias = "item", alias = "item_id", deserialize_with = "flex::id")]
    id: i64,
    /// Add the history: every change with when, branch, session, and the
    /// value before and after (values over 160 characters cut). Off by
    /// default: the item comes without it.
    #[serde(default)]
    history: bool,
    /// The history with every value whole (an edited body, before and
    /// after). Implies `history`.
    #[serde(default)]
    full_history: bool,
    /// The whole item even if this conversation already has it. By default,
    /// an item already shown or injected since the last compaction or /clear
    /// comes as only what changed since, or a line saying nothing did.
    #[serde(default)]
    full: bool,
}

#[tool_router(router = reading_tools, vis = "pub(super)")]
impl Nomd {
    #[tool(
        description = "Start here: the project brief and objective, the handoffs not taken over yet, the work in progress, awaiting review, waiting on the owner and waiting on something outside, then the to-do list: the items that can be started now (open, no open blocker, no open child), most urgent first. The brief, objective and handoffs this conversation already got (the start of the session brings them) come only as a line saying so. limit: only the next N of them; tags: only some topics' items (a worktree with a focus lists only its topics unless all_topics).",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    fn todo(&self, Parameters(p): Parameters<Todo>) -> ToolResult {
        // The instructions only point to the guide: the start brings it.
        let pointer = self.instructions == nomd_core::context::GUIDE_POINTER;
        let mut text = self.with(false, |s| {
            let mut out = String::new();
            let counter = &nomd_core::context::DEFAULT_COUNTER;
            // A start that never reached this conversation (the SessionStart
            // hook failed or timed out, or the message hook waited for it no
            // more and it built nothing, #700) did not give the guide the
            // instructions point to (#257): it comes here, once. A
            // subagent's conversation gets the subagent's.
            if pointer && !s.guide_given()? {
                let guide = if s.actor().agent.is_some() {
                    crate::hook::subagent_guide(s)?
                } else {
                    nomd_core::context::GUIDE.to_owned()
                };
                s.record_text("pulled", Piece::Guide, Some("MCP todo"), &guide, counter)?;
                out.push_str(&guide);
                out.push_str("\n\n");
                // The start's line on the markdown files still to convert
                // (#133), as they are now (#700): without it a conversation
                // asked to convert them does not know where they are.
                if s.actor().agent.is_none()
                    && !s.text_given(Piece::Md)?
                    && let Some(md) = s.md_pending_line()?
                {
                    s.record_text("pulled", Piece::Md, Some("MCP todo"), &md, counter)?;
                    out.push_str(&md);
                    out.push_str("\n\n");
                }
            }
            // What the start context already put in this conversation is
            // not sent again: one line stands for it. What it left out, or
            // a start that never came, is sent (#244), and recorded: the
            // next call does not send it again (#257).
            // The brief with the objective below it (#668): one piece.
            if let Some(project) = s.project_text()? {
                if s.brief_given()? {
                    let what = match (s.brief()?.is_some(), s.objective()?.is_some()) {
                        (true, true) => "the brief and the objective",
                        (true, false) => "the brief",
                        _ => "the objective",
                    };
                    out.push_str(&format!(
                        "project: {what}, already in this conversation\n\n"
                    ));
                } else {
                    s.record_text(
                        "pulled",
                        Piece::Project,
                        Some("MCP todo"),
                        &project,
                        counter,
                    )?;
                    out.push_str("project:\n");
                    out.push_str(&project);
                    out.push_str("\n\n");
                }
            }
            // The last event before the handoffs are read: one rewritten
            // after it is not in this text, even in the same second (#252).
            let mark = s.event_mark()?;
            let pending = s.pending_handoffs()?;
            let mut read = Vec::new();
            if !pending.is_empty() {
                out.push_str("pending handoffs:\n");
                for h in pending {
                    if s.handoff_given(h.id)? {
                        out.push_str(&format!("session {}: already in this conversation\n", h.id));
                    } else {
                        out.push_str(&render::handoff_aged(&h, Some(&s.age(&h.started_at)?)));
                        read.push(h);
                    }
                }
                out.push('\n');
            }
            // Read now: recording this session's handoff takes them over.
            s.record_handoffs_read(&read, "MCP todo", mark)?;
            let open = s.open_sessions()?;
            if !open.is_empty() {
                out.push_str("other open sessions:\n");
                for o in &open {
                    out.push_str(&render::open_session(o, &s.draft(o.id)?));
                    out.push('\n');
                }
                out.push('\n');
            }
            // What is started or waits comes first, in the order the start
            // shows it (#591).
            out.push_str(&render::work_sections(
                &s.work_sections(&p.tags, p.all_tags)?,
            ));
            out.push_str("todo:\n");
            out.push_str(&render::todo_view(
                &s.todo_view(&p.tags, p.all_tags, p.all_topics)?,
                p.limit,
            ));
            out.push_str(&render::waiting_line(&s.waiting_on_items()?));
            Ok(out)
        })?;
        // What the maintenance of a session this server opened left (#539),
        // once: with hooks, the start says it.
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let attention = std::mem::take(&mut state.attention);
        if !attention.is_empty() {
            text.push('\n');
            text.push_str(&attention);
        }
        Ok(text)
    }

    #[tool(
        description = "List items by status, kind or topics (default: everything not closed), the first 100 unless limit says otherwise; a line says how many more there are. Prefer a filter to a longer list; to find an item by its subject, search.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    fn list_items(&self, Parameters(p): Parameters<ListItems>) -> ToolResult {
        let filter = ItemFilter {
            statuses: parse_all(&p.status)?,
            kinds: parse_all(&p.kind)?,
            tags: p.tags,
            all_tags: p.all_tags,
            include_archived: false,
        };
        self.with(false, |s| {
            Ok(render::filtered_list(&s.list_items(&filter)?, p.limit))
        })
    }

    #[tool(
        description = "Full-text search over items (closed ones included), most relevant first.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    fn search(&self, Parameters(p): Parameters<Search>) -> ToolResult {
        let limit = search_limit(p.limit)?;
        self.with(false, |s| {
            let hits = s.search_tagged(&p.query, &p.tags, p.all_tags, limit)?;
            if hits.is_empty() {
                return Ok("(no matches)\n".to_owned());
            }
            Ok(hits
                .iter()
                .map(|h| render::item_line(&h.item) + "\n")
                .collect())
        })
    }

    #[tool(
        description = "Show one item in full: body, children, links, files, tags and dates; the first show of an open task, bug or debt this session has not claimed also lists, as claim does, its related decisions and notes. If this conversation already got the item (since its last compaction or /clear), only what changed since comes, or a line saying nothing did; full: true brings it whole again. With history: true, also every change: when it was made (UTC), on which branch, by which session, and the value before and after; ask for it for when something changed, who changed it or what it was before.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    fn show(&self, Parameters(p): Parameters<Show>) -> ToolResult {
        let (text, mark, ask) = self.with(false, |s| {
            // Asked before the item is recorded as given.
            let brings = s.show_brings_related(p.id, &Self::holder(s))?;
            // Before the read: a change after it is not in the text.
            let mark = s.event_mark()?;
            let text = s.show_text(
                p.id,
                render::History::from_flags(p.history, p.full_history),
                p.full,
            )?;
            if !brings {
                return Ok((
                    Self::shown(s, p.id, text, mark, Related::none())?,
                    mark,
                    None,
                ));
            }
            // Work may start from a show, without a claim (#175): the
            // first show of an open work item brings what a claim would.
            Ok((text, mark, Some(s.related_ask(p.id))))
        })?;
        let Some(ask) = ask else {
            return Ok(text);
        };
        let read = Self::judged(ask);
        self.with(false, |s| {
            let related = Self::related(s, read, "MCP show");
            Self::shown(s, p.id, text, mark, related)
        })
    }

    /// The end of `show`: item `id`, whose `text` was read at `mark`,
    /// recorded as given only now: a show cancelled while the judge read
    /// leaves it not given (#314).
    fn shown(
        s: &mut Store,
        id: i64,
        mut text: String,
        mark: i64,
        related: Related,
    ) -> nomd_core::Result<String> {
        s.record_pull_seen(id, "MCP show", &text, mark)?;
        let related = related.text();
        if !related.is_empty() {
            text = format!("{}\n\n{}", text.trim_end(), related.trim_end()) + "\n";
        }
        // How to start on it (#221): an open work item this conversation
        // does not hold, once per conversation.
        let item = s.get_item(id)?;
        if matches!(item.kind, Kind::Task | Kind::Bug | Kind::Debt)
            && !item.status.is_closed()
            && item.claimed_by.as_deref() != Some(Self::holder(s).as_str())
        {
            let line = nomd_core::context::HINT_START.replace("{id}", &id.to_string());
            let hint = Self::hint(s, Piece::HintStart, "MCP show", &line);
            if !hint.is_empty() {
                text = format!("{}\n\n{hint}\n", text.trim_end());
            }
        }
        Ok(text)
    }
}

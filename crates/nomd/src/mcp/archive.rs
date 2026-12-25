//! The project's Markdown files, archived and converted to items.

use std::path::PathBuf;

use rmcp::handler::server::wrapper::Parameters;
use rmcp::{schemars, tool, tool_router};
use serde::Deserialize;

use super::{Nomd, ToolResult, flex};

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct MdRead {
    /// The archived file (md #N). Without it: the list of archived files
    /// and how to convert them.
    #[serde(default, deserialize_with = "flex::opt_id")]
    id: Option<i64>,
    /// Which part, from 1. Default: 1. Refused out of the inventory's order.
    #[serde(default)]
    part: Option<i64>,
    /// With id: only the outline of its headings and its opening, to
    /// classify it (`md_classify`); nothing counts as read.
    #[serde(default)]
    skim: bool,
    /// With id: convert it here though another session holds it, one that
    /// stopped halfway.
    #[serde(default)]
    take_over: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct MdClassify {
    #[serde(deserialize_with = "flex::id")]
    id: i64,
    /// The file's main subject: rules (standing instructions for the
    /// agent), decisions (choices, findings, notes), todo (tasks, bugs,
    /// debts, next steps) or other.
    category: String,
    /// One line: what the file does.
    summary: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct MdDone {
    #[serde(deserialize_with = "flex::id")]
    id: i64,
    /// One line: what the file became (rules, items #40-#52, the brief...).
    /// With keep: why it goes back; the note of what it became stays.
    #[serde(default)]
    note: Option<String>,
    /// Only when the user asks for the file back: put it back where it was,
    /// in the worktree it was archived from. Files stay archived otherwise.
    #[serde(default)]
    keep: bool,
    /// Close it even with parts not read, or read by other conversations.
    #[serde(default)]
    force: bool,
}

#[tool_router(router = archive_tools, vis = "pub(super)")]
impl Nomd {
    #[tool(
        description = "Read the project's markdown files that `nomd md scan` archived out of the worktree, to convert them into the database. Without id: the inventory in the order to convert, the tracked files that cite or read them, and how. With id: one part (part, from 1) of about 6 000 characters, cut between paragraphs, never inside a sentence; refused while a file of an earlier step is open or one is not classified; skim: true, free at any step, gives only its outline and opening, to classify it. A part another conversation already read says so; a file another session is converting is refused, unless take_over.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    fn md_read(&self, Parameters(p): Parameters<MdRead>) -> ToolResult {
        let root = self.root.clone();
        self.with(true, |s| match p.id {
            None => {
                let files = s.md_files(None)?;
                // Who names them (#701), in the worktree the call comes from.
                let refs = if files.is_empty() {
                    String::new()
                } else {
                    let root = s.actor().worktree.as_ref().map_or(root, PathBuf::from);
                    nomd_core::mdrefs::text(nomd_core::mdrefs::of_inventory(&root, &files).as_ref())
                };
                Ok(format!(
                    "{}{refs}\n{}\n",
                    nomd_core::mdarchive::inventory_text(&files),
                    nomd_core::mdarchive::CONVERT_GUIDE
                ))
            }
            Some(id) => {
                let dir = s.md_archive_dir()?;
                let part = p.part.unwrap_or(1);
                if p.skim {
                    s.md_skim(&dir, id)
                } else if p.take_over {
                    s.md_take_over(&dir, id, part)
                } else {
                    s.md_part(&dir, id, part)
                }
            }
        })
    }

    #[tool(
        description = "Record what the skim of an archived markdown file found, before converting it: its main subject (rules, decisions, todo or other), which sets the order of the conversion, and one line on what it does.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    fn md_classify(&self, Parameters(p): Parameters<MdClassify>) -> ToolResult {
        self.with(true, |s| {
            s.md_classify(p.id, &p.category, &p.summary)?;
            Ok(format!(
                "md #{}: {}",
                p.id,
                p.category.trim().to_lowercase()
            ))
        })
    }

    #[tool(
        description = "Close an archived markdown file once converted into the database, with a one-line note of what it became. Files stay archived; keep: true puts one back, only when the user asks for it. Refused while a part is unread, and to a subagent that read only some of the parts (the agent that started it closes the file, with a note for all of it), unless force.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    fn md_done(&self, Parameters(p): Parameters<MdDone>) -> ToolResult {
        let root = self.root.clone();
        self.with(true, |s| {
            if p.keep {
                // Asked from the worktree the call comes from (#454), as the
                // CLI from the one it runs in: the file goes back into the
                // one it was archived from (#421), into this one only when
                // that one is gone.
                let root = s.actor().worktree.as_ref().map_or(root, PathBuf::from);
                let dir = s.md_archive_dir()?;
                let path = s.md_restore(&root, &dir, p.id, p.note.as_deref())?;
                Ok(format!("md #{}: put back at {path}", p.id))
            } else {
                s.md_done(p.id, p.note.as_deref().unwrap_or(""), p.force)?;
                Ok(format!("md #{}: converted", p.id))
            }
        })
    }
}

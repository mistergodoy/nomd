//! `nomd md`: the project's markdown files moved out of the agent's way,
//! then converted into the database by the agent itself (#133).
//!
//! `nomd import-md` converts by file name, mechanically. But a name can
//! mislead: a `CLAUDE.md` mixes rules, a brief and decisions, a `README`
//! holds instructions for the agent, `notes.md` holds tasks. And Claude
//! Code keeps loading those files every session, so once imported the
//! rules would come twice and drift apart. So the migration is the
//! agent's, by content, and nothing is decided by a file's name:
//!
//! 1. **Inventory** ([`scan`]): every `.md` git knows in the worktree
//!    (tracked, or untracked and not ignored), with its size, lines and
//!    SHA-256. Every one is archived but the agent harnesses' own
//!    configuration (`.claude/skills`, `commands`, `agents`,
//!    `output-styles`, `plugins`; the skills and agents of `.agents`
//!    and `.kimi-code`; the agents, modes, commands, skills and plugins
//!    of `.opencode`, in its singular folders too (`skill/`, `mode/`);
//!    in such a folder at any depth, a package's in a
//!    monorepo included: `HARNESS_CONFIG`), what `--exclude` names, a
//!    file put back before with the same content, at the path it was put
//!    back to, and a file that does not read as text whole ([`decode`]:
//!    CP1252, say), which stays with the reason until saved as UTF-8
//!    (#351). A README
//!    goes too, and stays archived. A file with nothing but blank space in
//!    it, or nothing at all (a `TODO.md` created and never filled), is
//!    empty: there is nothing in it to read or convert (#354). Any other
//!    file whose content is still archived on a row of its own (pending,
//!    or converted, not as a duplicate) is a duplicate of that row. A copy
//!    of a content whose rows were all put back, or are duplicates, is
//!    archived to convert (#639): whether a row was converted before it
//!    went back is not recorded, and reading it again costs a reading,
//!    where pointing it at a row never converted would lose it.
//! 2. **Archive** ([`archive`]): each file to convert is copied to
//!    `<database dir>/archive/<first 12 of its SHA-256>/<16 hex>/<its
//!    path>` (inside `.git`, so out of the worktree and of what Claude Code
//!    loads), in a folder made new for it, never shared with another row
//!    (#474: two worktrees may archive the same path with the same content
//!    at once, and one taking its copy back would take the other's), the
//!    copy checked against its checksum there, and it gets a row in
//!    `md_files`; only then it leaves the worktree (#415). Whatever fails,
//!    or stops the process, a file is in the worktree or recorded with its
//!    copy, never in the archive alone, where nothing would find it; `nomd
//!    verify` compares the rows with the archive. It leaves under the
//!    database's lock, the rows read again: a put back, which looks at the
//!    worktree with that lock held, may have come between the row and that,
//!    found the file still there and taken it as put back; then it stays,
//!    as a file put back at its path with its content stays at the next
//!    scan, whichever row was put back (#474: two scans of the worktree may
//!    record it twice before either takes it out, and one row be put back
//!    while the other, still archived, keeps its copy, to convert as it
//!    says). It leaves by the folders of its path held open, checked and
//!    removed by one handle (#643). A duplicate is archived
//!    as converted, pointing at the first copy, and an empty file as
//!    converted too, with the note [`EMPTY_NOTE`]: a session is never told
//!    to read a file with no part. A first copy put back before it is
//!    converted hands the conversion to its first duplicate still archived,
//!    which becomes pending, the others and a later copy of the content
//!    pointing at it (#474): otherwise the content would reach neither the
//!    database nor, out of the worktree, the agent. So the first copy is
//!    read again as each row is written, in the transaction of the INSERT,
//!    which takes the database first as a put back does: a put back between
//!    the scan and the archive may have moved it, or left none.
//! 3. **Conversion, by the agent**: the start of the next session says
//!    what is pending ([`Store::md_pending_line`]). The agent reads the
//!    inventory first, then works in a fixed order (decision of the owner,
//!    08/12/2026, #136; [`conversion_rank`]): the `AGENTS.md` and
//!    `CLAUDE.md` files and their variants ([`is_agent_file`]), which set
//!    how the project works; then a subagent
//!    skims the others ([`Store::md_skim`]: outline and opening, not
//!    counted as read) and records what each does and its main subject
//!    ([`Store::md_classify`]); then the files of standing rules, of
//!    decisions and notes, of work to do, and the others. Each file is read
//!    in parts ([`Store::md_part`]), turned into rules, items, the brief or
//!    handoffs with the usual tools, and closed with [`Store::md_done`].
//!    What each piece becomes is decided by what it says
//!    ([`CONVERT_GUIDE`]): the category only orders the work. The order is
//!    enforced (decision of the owner, 21/12/2026, #136, #705): a part of a
//!    file is refused while a file of an earlier step is open, or, but for
//!    the agent files, one is not classified. The skim is free at any step,
//!    the files of one step may be read at once, and an empty file or a
//!    duplicate holds nothing. `md_done`
//!    refuses a file with parts not read, unless forced. A big file may be
//!    converted in batches of parts, by several subagents: who read each
//!    part is recorded (`md_reads`, #709), one read again by another
//!    conversation says so, and a subagent that did not read them all does
//!    not close the file, whose note covers it whole. One session at a time
//!    converts a file (#422): the first to read a part of it holds it until it
//!    ends ([`MdFile::held_by`]), and another is refused its parts and its
//!    closing, unless it takes it over ([`Store::md_take_over`]). Files stay
//!    archived: one goes back
//!    ([`Store::md_restore`]) only when the user asks (decision of the
//!    owner, 08/12/2026), and a later scan leaves it where it is.
//!
//! **Claude Code's auto memory** (#702): what it wrote for the project
//! (`~/.claude/projects/<project>/memory/`, out of the worktree) holds the
//! user's working rules and decisions, and `init --hooks` stops it from
//! being loaded (decision #54). So the scan takes it too ([`scan_memory`]):
//! each file is copied into the archive and converted like the others, but
//! the original stays where it is, since neither git nor a put back would
//! bring it back. Its row has `memory_label` for a path and no worktree
//! ([`MdFile::is_memory`]); it cannot be put back, never having left, and a
//! content already archived from that path is not archived again. The
//! folder is the one Claude Code names after the main worktree, which every
//! worktree of the repository shares, or after the worktree itself. Not
//! found: one moved by the `autoMemoryDirectory` setting, or whose path is
//! too long for its name to be the path alone ([`MEMORY_KEY_MAX`]).
//!
//! **Who names them** (#701): code, tests, scripts and skills may cite or
//! read a file that leaves; the scan and the inventory list them (module
//! [`crate::mdrefs`]).
//!
//! **Worktrees** (#421): the database, and so the archive and the
//! inventory, is one for every worktree (#12), and the start of a session
//! in any of them says what is pending, so a file archived in one is
//! converted, and may be asked back, from another. Its path is relative
//! to the worktree the scan ran in, and its row keeps that worktree's
//! root: put back, it goes into that one, whichever asks, and the answer
//! names it. Into the one asking only when the row does not say (archived
//! before v28) or that worktree is gone (removed, or moved, and then the
//! one asking is most likely where it went). Gone is what the repository
//! of the one asking says: a worktree `git worktree list` no longer gives
//! there, or gives as one to prune with nothing at its path. Still there
//! is a record of it and its checkout at its path: what git reads in the
//! folder leads to that record, and the record names back the folder's
//! own `.git` (not the file it leads to: a link to another worktree's
//! `.git`, a hard link or a copy of it lead to that one's record, which
//! names that one's). When that cannot be told (git on disk that does not
//! answer, a folder made again where one to prune was, a folder there
//! that is not its checkout, a locked one with no folder, a link where it
//! was, a folder that cannot be read), the file stays archived. Not
//! refused when asked from another worktree: the agent converting in one,
//! whose `md_done` with `keep` runs there, would have no way left to put
//! the file back where the user wants it.
//!
//! **Putting a file back** (#421): the worktree's own folder is held open
//! from the moment it is taken for the one the file goes into: the one it
//! was archived from is opened (a link there not followed) before git's
//! record of it is read, and what is checked of it, its `.git` leading to
//! that record and back, is read by the folder held, which the record's
//! path must lead to, and which must still be at its path once all is
//! read. That folder, never its path opened again, is what the file goes
//! into. It goes in by the worktree's folders held open one by one (module
//! `folder`: `openat` on Unix, handles on Windows), each opened by its
//! name in the one above and never followed if it is a link (symbolic, or
//! a junction); a missing one is made, and opened as it is made. The file
//! is made under a fresh name in the last one, written, and given its own
//! by a rename that replaces nothing: never over a file or a link, so two
//! put backs that reach one path, from two worktrees or two processes, do
//! not write over each other, and the file is there whole or not at all.
//! Before a byte goes in, after the last, and once it has its name, it is
//! checked to be where it was made: the worktree's path still leading to
//! the folder held (a file at its root too), every folder below at its
//! name in the one above, the same one (by identity), and no other name (a
//! hard link) given to the file. Otherwise it is emptied and taken back,
//! by what it is (Windows: its handle; Unix: its name in the folder held,
//! once checked to be it), and the put back is refused; a folder made goes
//! the same way, only while empty. A worktree whose own folder is a link
//! (its path as git or the caller gives it, which git gives resolved) is
//! refused, as a link where a folder of the path is.
//!
//! What that guards against is another process of the same user (an
//! agent, an editor, a script) changing the worktree while a file goes
//! back: nomd never writes through a link, into a file it did not make or
//! out of the worktree's folders, and never takes away what it did not
//! make. What stays out: the archive is that user's to read, so the copy
//! is no secret from such a process, which can read it while it is
//! written (on Unix; Windows shares the file with nobody) or keep it by a
//! hard link made once the last check passed, when the file is in its
//! place like any other of the worktree. On Windows a folder held, the
//! worktree's own included, is not shared for deleting, and neither it nor
//! a folder above it can be renamed or moved while it is held. On Unix
//! nothing stops a folder held from moving, the worktree's own or one
//! above it: one moved out of the worktree while the copy is written
//! carries it there until the next check takes it back (emptied, by the
//! folder held, wherever it went), and a move between the checks of two
//! folders of the way, or a swap between the check of what is at a name
//! and its `unlinkat`, is a window no Unix call closes. Where the
//! system has no rename that replaces nothing (a Unix other than Linux
//! and macOS, or a file system without one), a folder is made under its
//! own name and opened by it, and one put there in between would be taken
//! for it. A worktree whose root is not UTF-8 (Unix) is kept in the row as
//! text, as every worktree path in the database: no record of git matches
//! it, and a file archived from it goes into the one asking, as from one
//! gone.
//!
//! A **symbolic link** (`AGENTS.md -> CLAUDE.md`) is what Claude Code
//! reads through it: the scan inventories the content it points to, and
//! the archive keeps a copy of that content as a file of its own, never the
//! link, which in the archive would point somewhere else or to a live file
//! (#273). The content is read before anything moves (what it points to
//! may be archived first), and the link leaves the worktree, like any
//! file, only once the copy is checked and recorded; what it points to
//! stays where it is, unless the scan archives it on its own row. Put
//! back, it comes back as a file. Outside git, a link to a folder is not
//! followed, as git does not follow one.
//!
//! **Parts** ([`split_parts`]): a long file confuses the agent and costs a
//! long tool result, so it is read in parts of about [`PART_CHARS`]
//! characters. A part ends between blocks (a paragraph, a list, a code
//! block, a heading), never inside a sentence: an oversized paragraph is
//! split after a sentence ends (in Chinese and Japanese too, at a `。`
//! with no space after it, with the `」` or `）` it closes, but not at a
//! `．` before a digit or a Latin letter, as in `３．１４`: #471) or at
//! the start of a line that starts a list item, its indentation included
//! (one cut there, when a sentence ends just before it; the `.` of the
//! item's number, as in `12. `, ends no sentence: #641), and a
//! single sentence longer than a part stays whole up to four times a
//! part. Past that (minified text, a table in one line, a paragraph with
//! no stop it knows) it is cut just past a space, or between any two
//! characters where there is none. A code block is split
//! only when it alone is longer than a part, and then between lines. A
//! heading is never the last block of a part, nor a part's only text: the
//! block after it goes in with it even past the size. A part starts at a
//! heading when it is already well filled.
//! Each part says the headings it falls under. Joined, the parts are the
//! file, less the byte order mark an editor may put at its start: the
//! copy in the archive keeps it, the text read from it does not. An empty
//! file has no part: one an older version left to convert reads as empty,
//! and closes with `md_done` (#354). A file in
//! UTF-16 is archived as it is and read as text. One that does not read
//! whole but was archived anyway, by a version before #351, is read with a
//! warning first.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rusqlite::{OptionalExtension, params};
use sha2::{Digest, Sha256};

use crate::folder::{self, Folder, Id, Kind, Meta, Removed, Sub};
use crate::markdown::{Fenced, Fences};
use crate::{Error, Result, Store, git};

/// About how many characters a part holds (~2 700 tokens).
pub const PART_CHARS: usize = 6000;

/// A part may exceed [`PART_CHARS`] to keep a sentence whole, up to this
/// many times; past that (minified text, a table in one line) it is cut
/// at a space.
const HARD_FACTOR: usize = 4;

/// Where the archive lives, next to the database file.
pub fn archive_dir(db_path: &Path) -> PathBuf {
    db_path
        .parent()
        .map_or_else(|| PathBuf::from("archive"), |d| d.join("archive"))
}

// ------------------------------------------------------------- inventory

/// What `scan` decided for one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// To archive and convert.
    Archive,
    /// Stays where it is, and why.
    Keep(String),
    /// Same content as another file, still archived on its own or archived
    /// before it by this scan: archived as converted, pointing at it. Which
    /// row it points at, or whether it is archived to convert after all
    /// (none is left), is decided again as its row is written (#474).
    Duplicate(String),
    /// Nothing but blank space, or nothing ([`is_empty_text`]): archived as
    /// converted, with [`EMPTY_NOTE`] (#354).
    Empty,
}

/// The note of an empty file, archived as converted (#354).
pub const EMPTY_NOTE: &str = "empty: nothing to convert";

/// Whether `text` has nothing to read: nothing but blank space, or
/// nothing (#354). It has no part.
pub fn is_empty_text(text: &str) -> bool {
    text.trim().is_empty()
}

/// One markdown file of the worktree.
#[derive(Debug, Clone)]
pub struct Found {
    /// Relative to the worktree root, with forward slashes.
    pub path: String,
    pub bytes: u64,
    pub lines: usize,
    pub sha256: String,
    pub parts: usize,
    pub action: Action,
    /// For a symbolic link, what it points to, as written in it: the size,
    /// lines and checksum are of that content (see the module docs).
    pub link: Option<String>,
    /// For a file of Claude Code's auto memory, where it is: out of the
    /// worktree, and it stays there, only copied (#702). `path` is then its
    /// `memory_label`.
    pub memory: Option<PathBuf>,
}

impl Found {
    /// Where the file is, for the worktree at `root`.
    fn at(&self, root: &Path) -> PathBuf {
        self.memory.clone().unwrap_or_else(|| root.join(&self.path))
    }
}

/// One row of `md_files`.
#[derive(Debug, Clone)]
pub struct MdFile {
    pub id: i64,
    pub path: String,
    pub sha256: String,
    pub bytes: i64,
    pub lines: i64,
    pub parts: i64,
    /// Relative to [`archive_dir`].
    pub archive_path: String,
    pub archived_at: String,
    pub status: String,
    /// Parts read so far (1-based).
    pub parts_read: Vec<i64>,
    pub duplicate_of: Option<i64>,
    /// When it was converted (a duplicate: when archived); a file put back
    /// before any conversion, when it was put back. Putting back a
    /// converted file keeps this date and the session of the conversion
    /// (#348).
    pub done_at: Option<String>,
    /// What it became. Put back, the reason follows: `rule R1; put back:
    /// for people` (#348).
    pub note: Option<String>,
    /// Its main subject, from the skim: one of [`CATEGORIES`].
    pub category: Option<String>,
    /// One line on what the file does, from the skim.
    pub summary: Option<String>,
    /// The root of the worktree it was archived from, which `path` is
    /// relative to and where it goes back (#421). `None` for a file
    /// archived before v28.
    pub worktree: Option<String>,
    /// The session converting it (#422): the one that read a part of it
    /// first, or took it over, while it has not ended. Said of a pending
    /// file only.
    pub held_by: Option<i64>,
}

impl MdFile {
    /// A copy of a file of Claude Code's auto memory, whose original stays
    /// where it is (#702).
    pub fn is_memory(&self) -> bool {
        self.worktree.is_none() && self.path.starts_with(MEMORY_ROOT)
    }
}

/// The categories a skim gives a file, in the order they are converted:
/// standing instructions for the agent, decisions and notes, work to do
/// (tasks, bugs, debts, next steps), anything else.
pub const CATEGORIES: [&str; 4] = ["rules", "decisions", "todo", "other"];

/// A file an agent harness loads as its instructions, in any folder:
/// converted before everything else, and not skimmed. `AGENTS.md`,
/// `CLAUDE.md` and `CLAUDE.local.md`; `AGENTS.override.md`, which Codex
/// reads in a folder's place of its `AGENTS.md`; and `AGENTS.local.md`,
/// the personal one of the DeepSeek harness (#644, #646).
pub fn is_agent_file(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path).to_lowercase();
    matches!(
        name.as_str(),
        "agents.md" | "agents.override.md" | "agents.local.md" | "claude.md" | "claude.local.md"
    )
}

/// Where a file comes in the conversion (#136), lowest first: the agent
/// files (0), then by category (1 to 4), then the files not skimmed yet
/// (5). Ties go by folder depth, then id.
pub fn conversion_rank(f: &MdFile) -> (usize, usize, i64) {
    let rank = if is_agent_file(&f.path) {
        0
    } else {
        f.category
            .as_deref()
            .and_then(|c| CATEGORIES.iter().position(|k| *k == c))
            .map_or(CATEGORIES.len() + 1, |k| k + 1)
    };
    (rank, f.path.matches('/').count(), f.id)
}

/// The pending files in the order they are converted.
fn queue(files: &[MdFile]) -> Vec<&MdFile> {
    let mut q: Vec<&MdFile> = files.iter().filter(|f| f.status == "pending").collect();
    q.sort_by_key(|f| conversion_rank(f));
    q
}

/// The step the conversion is at (#705): the first with a file open.
struct Stage<'a> {
    /// Its name, as said to the agent.
    name: &'static str,
    /// Its files still open, in the order they are converted.
    open: Vec<&'a MdFile>,
}

/// The name of the step that classifies, where no part is read.
const CLASSIFY: &str = "classification";

/// How many files a step or a refusal names.
const STEP_LISTED: usize = 6;

impl<'a> Stage<'a> {
    /// The step `files` are at, or `None` with nothing left to read. A
    /// pending file with no part (empty, left by an older version, #354)
    /// holds no step.
    fn now(files: &'a [MdFile]) -> Option<Stage<'a>> {
        let mut open = queue(files);
        open.retain(|f| f.parts > 0);
        let of = |name, keep: &dyn Fn(&MdFile) -> bool| {
            let open: Vec<&MdFile> = open.iter().copied().filter(|f| keep(f)).collect();
            (!open.is_empty()).then_some(Stage { name, open })
        };
        of("AGENTS.md and CLAUDE.md", &|f| is_agent_file(&f.path))
            .or_else(|| of(CLASSIFY, &|f| f.category.is_none()))
            .or_else(|| {
                CATEGORIES
                    .into_iter()
                    .find_map(|c| of(c, &|f| f.category.as_deref() == Some(c)))
            })
    }

    /// Its open files, the first [`STEP_LISTED`] by name.
    fn names(&self) -> String {
        let mut names: Vec<String> = self
            .open
            .iter()
            .take(STEP_LISTED)
            .map(|f| format!("md #{} {}", f.id, f.path))
            .collect();
        if self.open.len() > STEP_LISTED {
            names.push(format!("{} more", self.open.len() - STEP_LISTED));
        }
        names.join(", ")
    }

    /// The step, and that the order is enforced, in one sentence.
    fn line(&self) -> String {
        let n = self.open.len();
        if self.name == CLASSIFY {
            format!(
                "Step now: {CLASSIFY}, {n} file(s) left (`md_read` with `skim: true`, then \
                 `md_classify`); the order is enforced: no part is read until all are classified."
            )
        } else {
            format!(
                "Step now: {}, {n} file(s) open; the order is enforced: the parts of a later \
                 step's files are refused until these are closed.",
                self.name
            )
        }
    }

    /// Refuses a part of pending file `f` out of its step.
    fn admit(&self, f: &MdFile) -> Result<()> {
        if self.name == CLASSIFY {
            return Err(Error::invalid(format!(
                "md #{}: no part is read until every file is classified (the order of the \
                 conversion is enforced). Not classified yet: {}. Skim each (`md_read` with \
                 `skim: true`) and record it with `md_classify`",
                f.id,
                self.names()
            )));
        }
        if self.open.iter().any(|o| o.id == f.id) {
            return Ok(());
        }
        Err(Error::invalid(format!(
            "md #{} {} comes in a later step: the order of the conversion is enforced, and the \
             step of {} still has open: {}. Read md #{} next, and close each with `md_done`; \
             only a skim (`skim: true`) is free meanwhile",
            f.id,
            f.path,
            self.name,
            self.names(),
            self.open[0].id
        )))
    }
}

pub(crate) fn is_markdown(path: &str) -> bool {
    let p = path.to_lowercase();
    p.ends_with(".md") || p.ends_with(".markdown")
}

/// The folders of each agent harness's own configuration, which it reads
/// as such (a skill, a command, an agent, a plugin), not as memory, with
/// the reason [`kept_by_rule`] gives. Archived, the harness would lose
/// them (#644; where each harness looks for them: #646):
/// - Claude Code: `.claude/` (#350);
/// - `.agents/`, which Codex, Kimi Code and OpenCode share: skills
///   (`<name>/SKILL.md`) in all three, agents in Kimi Code;
/// - Kimi Code: `.kimi-code/`, its skills and agents;
/// - OpenCode: `.opencode/`, its agents, modes, commands, skills and
///   plugins, in every folder version 2 discovers, singular and plural:
///   `agent/` and `agents/`, `mode/` and `modes/` (primary agents),
///   `command/` and `commands/`, `skill/` and `skills/`, `plugin/` and
///   `plugins/` (its guide for moving from version 1, "migrate-v1").
///
/// Codex, Kimi Code and OpenCode document only the plural `skills/` and
/// `agents/` in `.agents/` and `.kimi-code/`. What an instruction file
/// holds (`.kimi-code/AGENTS.md`, `.claude/rules/`) is memory, and is
/// converted.
const HARNESS_CONFIG: [(&str, &[&str]); 4] = [
    (
        "Claude Code configuration",
        &[
            ".claude/skills/",
            ".claude/commands/",
            ".claude/agents/",
            ".claude/output-styles/",
            ".claude/plugins/",
        ],
    ),
    (
        "agent configuration in .agents (Codex, Kimi Code, OpenCode)",
        &[".agents/skills/", ".agents/agents/"],
    ),
    (
        "Kimi Code configuration",
        &[".kimi-code/skills/", ".kimi-code/agents/"],
    ),
    (
        "OpenCode configuration",
        &[
            ".opencode/agents/",
            ".opencode/agent/",
            ".opencode/modes/",
            ".opencode/mode/",
            ".opencode/commands/",
            ".opencode/command/",
            ".opencode/skills/",
            ".opencode/skill/",
            ".opencode/plugins/",
            ".opencode/plugin/",
        ],
    ),
];

/// Why a file stays where it is whatever `--exclude` says: only an agent
/// harness's own configuration ([`HARNESS_CONFIG`]). Everything else is
/// judged by its content, by the agent, never by its name (#133).
///
/// In such a folder at any depth, not only the worktree's (#350): Claude
/// Code finds the skills of a nested `.claude` (`packages/web/.claude`, in
/// a monorepo), Codex and OpenCode look for `.agents/skills` in every
/// folder from where they run up to the root, and a package opened on its
/// own has its folders as the project's. The folder has to be named so
/// itself (`my.claude/skills` is not one).
fn kept_by_rule(path: &str) -> Option<&'static str> {
    let lower = path.to_lowercase();
    HARNESS_CONFIG.iter().find_map(|(why, folders)| {
        folders
            .iter()
            .any(|c| lower.starts_with(c) || lower.contains(&format!("/{c}")))
            .then_some(*why)
    })
}

/// Lowercase hex SHA-256 of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

// -------------------------------------------------------------- encoding

/// The text of a markdown file, from its bytes (#351).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Text {
    /// Without the byte order mark at its start (#275).
    pub text: String,
    /// Why `text` is not the file whole, `None` when it is: what is not
    /// text in the file reads as U+FFFD in `text`, or as NUL.
    pub lost: Option<String>,
}

/// Reads `raw`, the bytes of a markdown file, as text (#351). UTF-8 is
/// read whole, and UTF-16 with its byte order mark too: the `>` of
/// Windows PowerShell 5.1 and `Out-File -Encoding unicode` write it. Two
/// cases are not text, and [`Text::lost`] says which and where: bytes that
/// are not UTF-8 (a file saved in CP1252 or Latin-1: `ação` would read
/// `a��o`), and NUL characters (UTF-16 without a byte order mark: every
/// other byte of ASCII text is NUL, and it passes for UTF-8). Not guessed:
/// CP1252 read as such would turn a file in any other legacy encoding
/// into other letters with nothing to show it.
pub fn decode(raw: &[u8]) -> Text {
    let (text, mut lost) = if raw.starts_with(&[0xFF, 0xFE]) {
        utf16(raw, u16::from_le_bytes, "UTF-16LE")
    } else if raw.starts_with(&[0xFE, 0xFF]) {
        utf16(raw, u16::from_be_bytes, "UTF-16BE")
    } else {
        utf8(raw)
    };
    if lost.is_none()
        && let Some(at) = text.find('\0')
    {
        lost = Some(format!(
            "NUL characters, the first on line {} (UTF-16 without a byte order mark?)",
            line_after(&text.as_bytes()[..at])
        ));
    }
    let text = match text.strip_prefix('\u{feff}') {
        Some(rest) => rest.to_owned(),
        None => text,
    };
    Text { text, lost }
}

/// The line (1-based) that starts after `before`.
fn line_after(before: &[u8]) -> usize {
    before.iter().filter(|b| **b == b'\n').count() + 1
}

/// `raw` as UTF-8, and where it is not.
fn utf8(raw: &[u8]) -> (String, Option<String>) {
    match std::str::from_utf8(raw) {
        Ok(t) => (t.to_owned(), None),
        Err(e) => {
            let at = e.valid_up_to();
            let line = line_after(&raw[..at]);
            let more = raw
                .utf8_chunks()
                .filter(|c| !c.invalid().is_empty())
                .count()
                - 1;
            let more = match more {
                0 => String::new(),
                n => format!(", and {n} more"),
            };
            (
                String::from_utf8_lossy(raw).into_owned(),
                Some(format!(
                    "not UTF-8: byte 0x{:02X} on line {line}{more} (CP1252 or Latin-1?)",
                    raw[at]
                )),
            )
        }
    }
}

/// `raw` as UTF-16 in the byte order of `unit`, the byte order mark
/// included (read as U+FEFF), and where it is not.
fn utf16(raw: &[u8], unit: fn([u8; 2]) -> u16, name: &str) -> (String, Option<String>) {
    let (units, odd) = raw.as_chunks::<2>();
    let mut text = String::with_capacity(raw.len());
    let mut bad = 0usize;
    let mut first: Option<usize> = None;
    let mut push_bad = |text: &mut String| {
        bad += 1;
        first.get_or_insert_with(|| line_after(text.as_bytes()));
        text.push('\u{fffd}');
    };
    for c in char::decode_utf16(units.iter().map(|u| unit(*u))) {
        match c {
            Ok(c) => text.push(c),
            Err(_) => push_bad(&mut text),
        }
    }
    if !odd.is_empty() {
        push_bad(&mut text);
    }
    let lost = first.map(|line| {
        let more = match bad - 1 {
            0 => String::new(),
            n => format!(", and {n} more"),
        };
        format!("not {name}: a unit that is not text on line {line}{more}")
    });
    (text, lost)
}

/// Markdown files of the worktree at `root`: those git lists, or outside
/// git every one under `root` but in hidden directories, `target` and
/// `node_modules`. Only what reads as a file: a symbolic link that points
/// nowhere is left out. Outside git a link to a folder is not followed,
/// as git does not follow one: it may lead out of the project, or back
/// into it. When git does not answer in a repository, an error: the walk
/// would take the files git ignores too (#341).
pub(crate) fn markdown_files(root: &Path) -> Result<Vec<String>> {
    if let Some(files) = git::list_files(root)? {
        return Ok(files
            .into_iter()
            .filter(|f| is_markdown(f) && root.join(f).is_file())
            .collect());
    }
    let mut out = Vec::new();
    let mut dirs = vec![root.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = entry.path();
            // `file_type` does not follow a link: a link to a folder is
            // not a folder here.
            if entry.file_type()?.is_dir() {
                if !(name.starts_with('.') && name != ".claude")
                    && name != "target"
                    && name != "node_modules"
                {
                    dirs.push(path);
                }
            } else if is_markdown(&name)
                && path.is_file()
                && let Ok(rel) = path.strip_prefix(root)
            {
                out.push(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    out.sort();
    Ok(out)
}

/// The inventory of the worktree at `root` and what to do with each file
/// (see the module docs). `exclude`: globs of paths to keep, relative to
/// `root` (`docs/**`). Writes nothing.
pub fn scan(store: &Store, root: &Path, exclude: &[String]) -> Result<Vec<Found>> {
    let excluded = exclusions(exclude)?;
    // The archive itself, when the database lives inside the worktree
    // (`NOMD_DB`, or `.nomd/` outside git): never scanned again.
    let inside: Option<String> = store
        .md_archive_dir()
        .ok()
        .and_then(|a| {
            let a = a.canonicalize().unwrap_or(a);
            let r = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
            a.strip_prefix(&r).ok().map(Path::to_path_buf)
        })
        .map(|p| format!("{}/", p.to_string_lossy().replace('\\', "/")));
    let mut seen: Vec<(String, String)> = Vec::new();
    let mut out = Vec::new();
    for path in markdown_files(root)? {
        if inside.as_deref().is_some_and(|a| path.starts_with(a)) {
            continue;
        }
        let full = root.join(&path);
        // Through a link: what it points to is what Claude Code reads.
        let raw = std::fs::read(&full)?;
        let link = is_symlink(&full).then(|| {
            std::fs::read_link(&full).map_or_else(
                |_| "?".to_owned(),
                |t| t.to_string_lossy().replace('\\', "/"),
            )
        });
        let Text { text, lost } = decode(&raw);
        let sha = sha256_hex(&raw);
        let back = put_back(store.connection(), &sha, &path)?;
        // What the archive will most likely point it at: chosen again when
        // the row is written, under the database's lock (`insert_md`).
        let known = first_copy(store.connection(), &sha)?;
        let action = if let Some(why) = kept_by_rule(&path) {
            Action::Keep(why.to_owned())
        } else if excluded.is_match(&path) {
            Action::Keep("--exclude".to_owned())
        } else if let Some(id) = back {
            Action::Keep(format!("put back before (md #{id})"))
        } else if is_empty_text(&text) {
            // Before the duplicates: every file of zero bytes has the same
            // checksum, and "empty" says more than "same content as md #N".
            Action::Empty
        } else if let Some(id) = known {
            Action::Duplicate(format!("md #{id}"))
        } else if let Some((first, _)) = seen.iter().find(|(_, s)| *s == sha) {
            Action::Duplicate(first.clone())
        } else if let Some(why) = lost {
            // Archived, it would be read with what is not text lost
            // (#351): the agent would convert the rest without knowing.
            Action::Keep(format!("{why}; save it as UTF-8 and scan again"))
        } else {
            Action::Archive
        };
        if action == Action::Archive {
            seen.push((path.clone(), sha.clone()));
        }
        out.push(Found {
            bytes: raw.len() as u64,
            lines: text.lines().count(),
            parts: split_parts(&text, PART_CHARS).len(),
            path,
            sha256: sha,
            action,
            link,
            memory: None,
        });
    }
    Ok(out)
}

/// The globs of `--exclude`.
fn exclusions(exclude: &[String]) -> Result<globset::GlobSet> {
    let mut builder = globset::GlobSetBuilder::new();
    for e in exclude {
        let glob = globset::Glob::new(e.trim())
            .map_err(|err| Error::invalid(format!("--exclude {e:?}: {err}")))?;
        builder.add(glob);
    }
    builder
        .build()
        .map_err(|err| Error::invalid(format!("--exclude: {err}")))
}

/// Where Claude Code keeps what it knows of each project, as the inventory
/// writes it.
const MEMORY_ROOT: &str = "~/.claude/projects/";

/// The longest folder name Claude Code makes of a project's path alone:
/// past it, the name is cut and ends in a hash nomd does not compute.
pub const MEMORY_KEY_MAX: usize = 200;

/// The folder name Claude Code gives the project at `path`: every UTF-16
/// unit that is not an ASCII letter or digit becomes `-`
/// (`C:\Users\me\my_app` is `C--Users-me-my-app`, `/home/me/app` is
/// `-home-me-app`). `None` past [`MEMORY_KEY_MAX`].
fn project_key(path: &Path) -> Option<String> {
    let key: String = path
        .to_string_lossy()
        .encode_utf16()
        .map(|u| match u8::try_from(u) {
            Ok(b) if b.is_ascii_alphanumeric() => char::from(b),
            _ => '-',
        })
        .collect();
    (key.len() <= MEMORY_KEY_MAX).then_some(key)
}

/// The path the inventory gives a file of the auto memory:
/// `~/.claude/projects/<project>/memory/<name>`, also when
/// `CLAUDE_CONFIG_DIR` puts it elsewhere. Never an absolute path: the copy
/// goes under the archive by it.
fn memory_label(key: &str, name: &str) -> String {
    format!("{MEMORY_ROOT}{key}/memory/{name}")
}

/// The files of Claude Code's auto memory of the project at `root`
/// (#702): the label of each and where it is, sorted. `config` is Claude
/// Code's folder (`~/.claude`). Links are not followed.
fn memory_files(config: &Path, root: &Path) -> Result<Vec<(String, PathBuf)>> {
    // The repository's, shared by its worktrees; and this one's own.
    let main = git::common_dir(root)
        .filter(|c| c.file_name().is_some_and(|n| n == ".git"))
        .and_then(|c| c.parent().map(Path::to_path_buf));
    let mut keys: Vec<String> = Vec::new();
    for key in [main.as_deref(), Some(root)]
        .into_iter()
        .flatten()
        .filter_map(project_key)
    {
        if !keys.iter().any(|k| k.eq_ignore_ascii_case(&key)) {
            keys.push(key);
        }
    }
    let mut out = Vec::new();
    for key in keys {
        let top = config.join("projects").join(&key).join("memory");
        if !top.is_dir() {
            continue;
        }
        let mut dirs = vec![top.clone()];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir)? {
                let entry = entry?;
                let path = entry.path();
                let kind = entry.file_type()?;
                if kind.is_dir() {
                    dirs.push(path);
                } else if kind.is_file()
                    && is_markdown(&entry.file_name().to_string_lossy())
                    && let Ok(rel) = path.strip_prefix(&top)
                {
                    let rel = rel.to_string_lossy().replace('\\', "/");
                    out.push((memory_label(&key, &rel), path));
                }
            }
        }
    }
    out.sort();
    Ok(out)
}

/// Adds to `found`, what [`scan`] gave for the worktree at `root`, the
/// files of Claude Code's auto memory of the project (#702; see the module
/// docs), with what to do with each. `config` is Claude Code's folder
/// (`~/.claude`); `exclude` matches the path the inventory gives them
/// (`~/**`). Writes nothing.
pub fn scan_memory(
    store: &Store,
    config: &Path,
    root: &Path,
    exclude: &[String],
    found: &mut Vec<Found>,
) -> Result<()> {
    let excluded = exclusions(exclude)?;
    for (path, at) in memory_files(config, root)? {
        let raw = std::fs::read(&at)?;
        let Text { text, lost } = decode(&raw);
        let sha = sha256_hex(&raw);
        // It never leaves, so every scan finds it again.
        let before: Option<i64> = store
            .connection()
            .query_row(
                "SELECT id FROM md_files WHERE sha256 = ?1 AND path = ?2 ORDER BY id LIMIT 1",
                params![sha, path],
                |r| r.get(0),
            )
            .optional()?;
        let action = if excluded.is_match(&path) {
            Action::Keep("--exclude".to_owned())
        } else if let Some(id) = before {
            Action::Keep(format!("already archived as md #{id}"))
        } else if is_empty_text(&text) {
            Action::Empty
        } else if let Some(id) = first_copy(store.connection(), &sha)? {
            Action::Duplicate(format!("md #{id}"))
        } else if let Some(first) = found
            .iter()
            .find(|f| f.sha256 == sha && f.action == Action::Archive)
        {
            Action::Duplicate(first.path.clone())
        } else if let Some(why) = lost {
            Action::Keep(format!("{why}; save it as UTF-8 and scan again"))
        } else {
            Action::Archive
        };
        found.push(Found {
            bytes: raw.len() as u64,
            lines: text.lines().count(),
            parts: split_parts(&text, PART_CHARS).len(),
            path,
            sha256: sha,
            action,
            link: None,
            memory: Some(at),
        });
    }
    Ok(())
}

/// The row that put a file of the content `sha256` back at `path`, if any:
/// a file there with that content is the user's again, and the scan leaves
/// it where it is. Decided by the rows of that path, not by the first row
/// with the content, which may be another copy's, the one it was a
/// duplicate of (#274). Whichever worktree the row was archived from: one
/// gone went back into the one asking (#421), and the row does not say
/// which that was.
fn put_back(conn: &rusqlite::Connection, sha256: &str, path: &str) -> Result<Option<i64>> {
    Ok(conn
        .query_row(
            "SELECT id FROM md_files
              WHERE sha256 = ?1 AND path = ?2 AND status = 'restored'
              ORDER BY id LIMIT 1",
            params![sha256, path],
            |r| r.get(0),
        )
        .optional()?)
}

/// Whether `path` is a symbolic link itself (not followed).
fn is_symlink(path: &Path) -> bool {
    path.symlink_metadata()
        .is_ok_and(|m| m.file_type().is_symlink())
}

/// A file the archive recorded ([`archive_files`]): its row, as it stood
/// under the database's lock when the file left the worktree, or was left
/// there (#474).
#[derive(Debug, Clone)]
pub struct Archived {
    pub row: MdFile,
    /// The file was left in the worktree, put back meanwhile: the row put
    /// back, this one (then `restored`) or another of its path and content
    /// (then this one stays archived with its copy, to convert as it says).
    pub left: Option<i64>,
}

/// [`archive_files`], the rows alone.
pub fn archive(
    store: &mut Store,
    root: &Path,
    archive_root: &Path,
    found: &[Found],
) -> Result<Vec<MdFile>> {
    Ok(archive_files(store, root, archive_root, found)?
        .into_iter()
        .map(|a| a.row)
        .collect())
}

/// Archives the files `found` marks to archive into `archive_root` and
/// records them (see the module docs), each with `root`, the worktree it
/// leaves, where it goes back (#421). Returns what became of each, in
/// order, its row as it stood under the database's lock once its file was
/// out, or left in the worktree: what the scan said of a file may have
/// changed since (#474). Whether it is a duplicate, and of which row, is
/// decided again as its row is written ([`Action::Duplicate`]); and a file
/// put back meanwhile, by another process, while it was still in the
/// worktree, is left where the put back found it ([`Archived::left`],
/// `take_out`), its row `restored` if that was the one put back.
///
/// A file leaves the worktree only once its copy is checked and recorded
/// (#415): whatever fails, or stops the process, it is in the worktree or
/// recorded with its copy, never in the archive alone. Each copy goes into
/// a folder of its own (`Copied`), never shared with another row, so
/// taking one back never takes another's. The first failure stops the
/// archive with an error that names the file, left in place with nothing
/// recorded; the files archived before it stay archived. A symbolic link is
/// archived by the content it points to, read before anything moves
/// (#273).
pub fn archive_files(
    store: &mut Store,
    root: &Path,
    archive_root: &Path,
    found: &[Found],
) -> Result<Vec<Archived>> {
    // Read now: a link may point to a file archived before its turn, and
    // from the archive its relative target would point elsewhere (#273).
    let mut linked: HashMap<&str, std::io::Result<Vec<u8>>> = found
        .iter()
        .filter(|f| !matches!(f.action, Action::Keep(_)) && is_symlink(&f.at(root)))
        .map(|f| (f.path.as_str(), std::fs::read(f.at(root))))
        .collect();
    let mut written = Vec::new();
    for f in found {
        if matches!(f.action, Action::Keep(_)) {
            continue;
        }
        let link = linked.remove(f.path.as_str());
        let done = archive_one(store, f, root, archive_root, link).map_err(|why| {
            let before = match written.len() {
                0 => String::new(),
                n => format!(" ({n} file(s) archived before it: `nomd md ls`)"),
            };
            Error::invalid(format!("{}: {why}; left in place{before}", f.path))
        })?;
        written.push(done);
    }
    Ok(written)
}

/// The copy of a file in the archive (#415), in a folder of its own:
/// `<first 12 of its SHA-256>/<16 hex digits>/<its path>`. The folder is
/// made new, by a call that refuses one already there (another name tried
/// if it was), so no other row, from this process or another, a scan of
/// another worktree with the same path and content included, ever has its
/// copy there: taking this one back ([`Copied::undo`]) never takes a copy
/// another row points to (#474). The same content archived again gets a
/// copy of its own too.
struct Copied {
    /// Relative to the archive, with forward slashes: the row's
    /// `archive_path`.
    rel: String,
    /// The folder of its own.
    own: PathBuf,
    /// The copy.
    file: PathBuf,
}

impl Copied {
    /// Writes `content`, of `f`, into a folder of its own made in the
    /// archive at `archive_root`, as a file made new, and checks it there
    /// against `f`'s checksum. On failure what was made is taken back, and
    /// `Err` says why.
    fn write(
        archive_root: &Path,
        f: &Found,
        content: &[u8],
    ) -> std::result::Result<Copied, String> {
        let cannot = |why: String| format!("cannot write its copy in the archive ({why})");
        let top = archive_root.join(&f.sha256[..12]);
        std::fs::create_dir_all(&top).map_err(|e| cannot(e.to_string()))?;
        let mut tries = 0;
        let (name, own) = loop {
            let name = folder::random_hex();
            let own = top.join(&name);
            match std::fs::create_dir(&own) {
                Ok(()) => break (name, own),
                Err(e)
                    if e.kind() == std::io::ErrorKind::AlreadyExists && tries < folder::TRIES =>
                {
                    tries += 1;
                }
                Err(e) => return Err(cannot(e.to_string())),
            }
        };
        let copied = Copied {
            rel: format!("{}/{name}/{}", &f.sha256[..12], f.path),
            file: own.join(&f.path),
            own,
        };
        let checked = copied
            .file
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| {
                let mut out = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&copied.file)?;
                std::io::Write::write_all(&mut out, content)?;
                drop(out);
                std::fs::read(&copied.file)
            })
            .map(|b| sha256_hex(&b) == f.sha256);
        match checked {
            Ok(true) => Ok(copied),
            Ok(false) => {
                copied.undo();
                Err(cannot("it does not match its checksum".into()))
            }
            Err(e) => {
                copied.undo();
                Err(cannot(e.to_string()))
            }
        }
    }

    /// Takes the copy back, and the folders made for it, from the deepest
    /// up to its own, each only while empty. Nobody else writes in them:
    /// the folder of its own was made new by this archive.
    fn undo(&self) {
        let _ = std::fs::remove_file(&self.file);
        let mut dir = self.file.parent();
        while let Some(d) = dir.filter(|d| d.starts_with(&self.own)) {
            if std::fs::remove_dir(d).is_err() || d == self.own {
                break;
            }
            dir = d.parent();
        }
    }
}

/// The row a new copy of the content `sha256` is a duplicate of: the first
/// still archived on its own, pending or converted, whose conversion stands
/// for the copy's. That may be a duplicate its first copy, put back unread,
/// handed the conversion to (`hand_over`, #474). Never a row put back, nor
/// a duplicate: whether a row put back was converted before it went back
/// is not recorded, and a duplicate is converted only as a copy of another
/// (#639). With none, the copy is archived to convert: a content read
/// before and put back is read again, which costs a reading and duplicates
/// nothing, as the agent searches before it records.
fn first_copy(conn: &rusqlite::Connection, sha256: &str) -> Result<Option<i64>> {
    Ok(conn
        .query_row(
            "SELECT id FROM md_files
              WHERE sha256 = ?1
                AND (status = 'pending' OR status = 'converted' AND duplicate_of IS NULL)
              ORDER BY id LIMIT 1",
            [sha256],
            |r| r.get(0),
        )
        .optional()?)
}

/// The note of a duplicate of row `of`, archived as converted.
fn duplicate_note(of: i64) -> String {
    format!("same content as md #{of}")
}

/// Hands the conversion of row `first`, a first copy put back before it
/// was converted, to its duplicates (#474). A duplicate is archived as
/// converted only because its first copy is read: with that one put back
/// unread, the content would never reach the database, and the duplicate,
/// out of the worktree, would no longer be loaded either. The first of them
/// still archived (the lowest id) becomes pending, the first copy of the
/// content, with the classification of the one put back when it has none
/// (it is the same text); the others still archived point at it. One put
/// back before stays as it is. Run in the transaction of the put back, so
/// the rows change together. Returns the new first copy, id and path.
fn hand_over(conn: &rusqlite::Connection, first: i64) -> Result<Option<(i64, String)>> {
    let heir: Option<(i64, String)> = conn
        .query_row(
            "SELECT id, path FROM md_files
              WHERE duplicate_of = ?1 AND status = 'converted'
              ORDER BY id LIMIT 1",
            [first],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((id, _)) = &heir else {
        return Ok(None);
    };
    conn.execute(
        "UPDATE md_files
            SET status = 'pending', duplicate_of = NULL, note = NULL, done_at = NULL,
                category = COALESCE(category, (SELECT category FROM md_files WHERE id = ?2)),
                summary = COALESCE(summary, (SELECT summary FROM md_files WHERE id = ?2))
          WHERE id = ?1",
        params![id, first],
    )?;
    conn.execute(
        "UPDATE md_files
            SET duplicate_of = ?1, note = CASE WHEN note = ?3 THEN ?4 ELSE note END
          WHERE duplicate_of = ?2 AND status = 'converted'",
        params![id, first, duplicate_note(first), duplicate_note(*id)],
    )?;
    Ok(heir)
}

/// The row of `f`, archived at `rel` from the worktree at `root`. Returns
/// its id.
///
/// Whether it is a duplicate, and of which row ([`first_copy`]), is read
/// here, in the transaction of the INSERT, which takes the database first,
/// as a put back does (#474): not what the scan said, which another
/// process may have changed since. A put back of the row the scan named,
/// before its conversion, may have handed the conversion to a duplicate,
/// or left no row still archived; pointing at it, the copy would be
/// converted only by a row that never will be. And another scan may have
/// archived the content in between: the copy is its duplicate.
fn insert_md(store: &Store, f: &Found, rel: &str, root: &Path) -> Result<i64> {
    let tx = rusqlite::Transaction::new_unchecked(
        store.connection(),
        rusqlite::TransactionBehavior::Immediate,
    )?;
    let duplicate_of = match f.action {
        Action::Empty => None,
        _ => first_copy(&tx, &f.sha256)?,
    };
    // Converted as it is archived: a duplicate, read in its first copy, and
    // an empty file, with nothing to read (#354).
    let converted: Option<String> = match duplicate_of {
        Some(of) => Some(duplicate_note(of)),
        None => (f.action == Action::Empty).then(|| EMPTY_NOTE.to_owned()),
    };
    tx.execute(
        "INSERT INTO md_files(path, sha256, bytes, lines, parts, archive_path, status,
                              duplicate_of, done_at, session_id, note, worktree)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6,
                 CASE WHEN ?9 IS NULL THEN 'pending' ELSE 'converted' END, ?7,
                 CASE WHEN ?9 IS NULL THEN NULL
                      ELSE strftime('%Y-%m-%dT%H:%M:%SZ','now') END,
                 ?8, ?9, ?10)",
        params![
            f.path,
            f.sha256,
            f.bytes as i64,
            f.lines as i64,
            f.parts as i64,
            rel,
            duplicate_of,
            store.actor().session_id,
            converted,
            // The memory is of no worktree (#702).
            f.memory.is_none().then(|| root.to_string_lossy())
        ],
    )?;
    let id = tx.last_insert_rowid();
    tx.commit()?;
    Ok(id)
}

/// Archives `f`, in the worktree at `root`, into the archive at
/// `archive_root`: its content (for a symbolic link, `link`, what it
/// pointed to when the archive began) checked against the scan, written as
/// a file of its own in a folder of its own and checked there ([`Copied`]),
/// recorded with `root`, and only then it leaves the worktree (#415), under
/// the database's lock ([`take_out`]), or is left there, put back
/// meanwhile. On any failure, `Err` says why and what was done is undone:
/// it stays, with no row and nothing new in the archive.
fn archive_one(
    store: &Store,
    f: &Found,
    root: &Path,
    archive_root: &Path,
    link: Option<std::io::Result<Vec<u8>>>,
) -> std::result::Result<Archived, String> {
    let from = &f.at(root);
    let is_link = link.is_some();
    let what = if is_link {
        "what the symbolic link points to"
    } else {
        "it"
    };
    let content = link
        .unwrap_or_else(|| std::fs::read(from))
        .map_err(|e| format!("cannot read {what} ({e})"))?;
    if sha256_hex(&content) != f.sha256 {
        return Err(format!("{what} changed since the scan"));
    }
    let copied = Copied::write(archive_root, f, &content)?;
    meanwhile("copied");
    let id = insert_md(store, f, &copied.rel, root).map_err(|e| {
        copied.undo();
        format!("cannot record it ({e})")
    })?;
    meanwhile("recorded");
    // The auto memory is only copied (#702).
    if f.memory.is_some() {
        let row = store
            .md_file(id)
            .map_err(|e| format!("cannot read its row again ({e}); md #{id} stays recorded"))?;
        return Ok(Archived { row, left: None });
    }
    take_out(store, id, f, root, is_link, &copied)
}

/// Takes `f`, recorded as row `id` with its copy `copied`, out of the
/// worktree at `root` ([`remove`], #415). In a transaction that takes the database
/// first, as a put back does ([`Store::md_restore`]), which looks at the
/// worktree and writes in it with that lock held: the two take turns, and
/// neither sees the other halfway (#474). The rows are read again under
/// the lock, and the file stays where it is when the scan, run now, would
/// leave it there: put back at its path with its content ([`put_back`]),
/// by its own row or by another. A put back meanwhile found the file still
/// there, as archived, and took it as put back, the user's again; the row
/// put back may be another than this one, which read alone would still say
/// archived: two scans of the worktree record the file twice before either
/// takes it out, the second row a duplicate of the first, and either one is
/// put back. The row put back comes back `restored`; another stays archived
/// with its copy, to convert as it says (the first copy put back unread
/// has handed it the conversion, `hand_over`), its file the one put back.
/// Otherwise it leaves, if it is still what was archived (a link is only a
/// name: what it points to stays), and a put back after that writes it
/// again. Either way, what is returned is the row as it stood under the
/// lock, and which row put the file back.
///
/// When it cannot leave (it changed, or cannot be removed), the row is
/// deleted in the same transaction and the copy taken back, and `Err` says
/// why. A row that cannot be deleted (a duplicate recorded since points at
/// it), or a database that cannot be taken, leaves the row recorded with
/// its copy, and `Err` says that too: the next scan archives the file as
/// its duplicate.
fn take_out(
    store: &Store,
    id: i64,
    f: &Found,
    root: &Path,
    is_link: bool,
    copied: &Copied,
) -> std::result::Result<Archived, String> {
    let kept = |why: String| format!("{why}; md #{id} stays recorded with its copy");
    let tx = rusqlite::Transaction::new_unchecked(
        store.connection(),
        rusqlite::TransactionBehavior::Immediate,
    )
    .map_err(|e| kept(format!("cannot take the database to remove it ({e})")))?;
    let again = |e: Error| kept(format!("cannot read its row again ({e})"));
    let row = tx
        .query_row(
            &format!("SELECT {MD_COLUMNS} FROM md_files WHERE id = ?1"),
            [id],
            md_from_row,
        )
        .optional()
        .map_err(|e| again(e.into()))?;
    let Some(row) = row else {
        copied.undo();
        return Err(format!("its row, md #{id}, went while it was archived"));
    };
    let left = if row.status == "restored" {
        Some(id)
    } else {
        put_back(&tx, &f.sha256, &f.path).map_err(again)?
    };
    if left.is_some() {
        return Ok(Archived { row, left });
    }
    meanwhile("taking");
    let removed = remove(root, f, is_link);
    // Out of the worktree, nothing to write: the lock goes with `tx`.
    let Err(why) = removed else {
        return Ok(Archived { row, left: None });
    };
    let forgot = tx
        .execute("DELETE FROM md_files WHERE id = ?1", [id])
        .and_then(|_| tx.commit());
    if forgot.is_err() {
        return Err(kept(why));
    }
    copied.undo();
    Err(why)
}

/// Takes the file `f` of the worktree at `root` away, if it is still what
/// was archived, or the link it is (#643). By the worktree's folders held
/// open one by one, none followed if it is a link (symbolic, or a
/// junction), as a put back goes in: by its path, a folder made a link
/// since the scan would take away a file somewhere else with that content.
/// The file is read and checked by the handle it is taken away by: on
/// Windows nobody writes in it, moves it or puts another in its place from
/// one to the other; on Unix what is at its name then must be the file
/// read, and a file saved over it by a rename stays (what is left is the
/// instant between that check and `unlinkat`, and one written in place
/// after it is read, which no Unix call closes). `Err` says why it stays.
fn remove(root: &Path, f: &Found, is_link: bool) -> std::result::Result<(), String> {
    let cannot = |e: std::io::Error| {
        let what = if is_link {
            "the symbolic link"
        } else {
            "it from the worktree"
        };
        format!("cannot remove {what} ({e})")
    };
    let changed = || "it changed while it was archived".to_owned();
    let mut names: Vec<&std::ffi::OsStr> = Vec::new();
    for c in Path::new(&f.path).components() {
        match c {
            std::path::Component::Normal(n) => names.push(n),
            _ => return Err("not a path inside the worktree".to_owned()),
        }
    }
    let Some((name, folders)) = names.split_last() else {
        return Err("no path".to_owned());
    };
    // The root may be a link itself, given so by who runs the scan: the
    // folder it leads to. All are held to the end, so that on Windows none
    // moves.
    let mut held = vec![Folder::open(&canonical(root)).map_err(cannot)?];
    for n in folders {
        let up = held.last().expect("the worktree's folder");
        held.push(match up.sub(n).map_err(cannot)? {
            Sub::Folder(dir) => dir,
            Sub::Link => {
                return Err(format!(
                    "{} in its path is now a link (symbolic link or junction)",
                    n.to_string_lossy()
                ));
            }
            Sub::Missing | Sub::NotFolder => return Err(changed()),
        });
    }
    let dir = held.last().expect("the worktree's folder");
    meanwhile("reached");
    if is_link {
        return match dir.unlink(name).map_err(cannot)? {
            true => Ok(()),
            false => Err(changed()),
        };
    }
    let Some(mut file) = dir.take(name).map_err(cannot)? else {
        return Err(changed());
    };
    let mut content = Vec::new();
    std::io::Read::read_to_end(&mut file, &mut content)
        .map_err(|e| format!("cannot read it again before removing it ({e})"))?;
    if sha256_hex(&content) != f.sha256 {
        return Err(changed());
    }
    meanwhile("checked");
    match dir.remove(name, &file).map_err(cannot)? {
        Removed::Done => Ok(()),
        Removed::Moved | Removed::Replaced => Err(changed()),
    }
}

/// Where archived file `f` goes back when the worktree at `root` asks for
/// it (#421), and what the answer adds to its path when that is not
/// `root`. The inventory is one for every worktree, as the database is
/// (#12), and `f.path` is relative to the worktree it was archived from:
/// into that one, from whichever worktree it is asked. Into `root` when
/// the row does not say (archived before v28), when that worktree is
/// `root` itself (written the same, or another way, a folder and not a
/// link left where it was), or when it is gone ([`Origin::Gone`]):
/// removed, or moved (`git worktree move`), and then the one asking is
/// most likely where it went. `Err`, saying why, when whether it is gone
/// cannot be told ([`Origin::Unknown`]): the file stays archived rather
/// than go into the wrong checkout.
///
/// The folder it goes into comes held ([`Root`]), never as a path to open
/// again: the worktree it was archived from is held before anything is
/// checked of it, and what [`origin`] checks is read by the folder held,
/// which is the one [`write_back`] writes in. Along with it, what is said
/// of where it went; `Err` says why it cannot go back.
fn home(root: &Path, f: &MdFile) -> std::result::Result<(Root, String), String> {
    let asking = |said: String| match Root::open(root) {
        Ok(held) => Ok((held, said)),
        Err(e) => Err(format!(
            "cannot put {} back{said} ({})",
            f.path,
            unheld(root, &e)
        )),
    };
    let Some(from) = f.worktree.as_deref().map(Path::new) else {
        return asking(String::new());
    };
    if from == root {
        return asking(String::new());
    }
    let entry = match Entry::at(from) {
        // The one asking, written another way. A link where it was, even
        // one to `root`, is not it: git's record says what it is.
        Entry::Folder(held) if Id::of_path(root).is_ok_and(|id| id == held.id) => {
            return Ok((held, String::new()));
        }
        entry => entry,
    };
    meanwhile("held");
    match (origin(root, from, &entry), entry) {
        (Origin::Here, Entry::Folder(held)) => {
            let said = format!(" in {}, where it was archived from", from.display());
            Ok((held, said))
        }
        (Origin::Gone, _) => asking(format!(
            " in {} ({}, where it was archived from, is gone)",
            root.display(),
            from.display()
        )),
        (Origin::Unknown(why), _) => Err(format!(
            "cannot tell whether {}, where it was archived from, is still a worktree of \
             this repository ({why})",
            from.display()
        )),
        // Here is only for a folder held ([`listed`], [`outside_git`]).
        (Origin::Here, _) => Err(format!(
            "cannot tell whether {}, where it was archived from, is still a worktree of \
             this repository (its folder is not held)",
            from.display()
        )),
    }
}

/// The folder of the worktree a file goes back into, held open from the
/// moment it is taken for that one ([`home`]) to the end of the put back
/// (#421): what is checked of it is read by the folder held, and what is
/// written goes into it, never by its path again, which another process
/// could make lead elsewhere meanwhile. Its path stays, for what is said
/// and to check that it still leads to it ([`Root::in_place`]).
struct Root {
    dir: Folder,
    /// Which folder it is.
    id: Id,
    /// Its path, as git or the caller gives it.
    at: PathBuf,
}

impl Root {
    /// The folder at `at`, held; a link there (symbolic, or a junction) is
    /// not followed ([`Folder::open`]).
    fn open(at: &Path) -> std::io::Result<Root> {
        let dir = Folder::open(at)?;
        let id = dir.meta()?.id;
        Ok(Root {
            dir,
            id,
            at: at.to_path_buf(),
        })
    }

    /// Whether its path still leads to it: the folder there, not a link,
    /// is the one held ([`Id`]). On Windows nobody moves it while it is
    /// held; on Unix it can be moved, a folder above it too, or a link put
    /// where it was, and what is written in it would then be elsewhere.
    fn in_place(&self) -> bool {
        matches!(Meta::at(&self.at), Ok(Some(m)) if m.kind == Kind::Folder && m.id == self.id)
    }
}

/// Why the folder at `at` cannot be held ([`Root::open`] failed with
/// `e`), for what is said.
fn unheld(at: &Path, e: &std::io::Error) -> String {
    match Meta::at(at) {
        Ok(Some(m)) if m.kind == Kind::Link => format!(
            "the worktree's folder at {} is a link (symbolic link or junction)",
            at.display()
        ),
        Ok(Some(m)) if m.kind != Kind::Folder => {
            format!("the worktree at {} is not a folder", at.display())
        }
        Ok(None) => format!("the worktree's folder at {} is not there", at.display()),
        _ => format!("the worktree cannot be read ({e})"),
    }
}

/// What the worktree a file was archived from is now, as the one asking
/// sees it ([`origin`]).
#[derive(Debug, PartialEq, Eq)]
enum Origin {
    /// Still a worktree: the file goes back there.
    Here,
    /// Gone (removed, or moved): the file goes into the one asking.
    Gone,
    /// Cannot be told, saying why: the file stays archived.
    Unknown(String),
}

/// What is at the path of the worktree a file was archived from, read
/// without following a link ([`origin`]).
enum Entry {
    /// A folder, held from here on ([`Root`]).
    Folder(Root),
    /// A symbolic link or a junction (left where the folder was), or a
    /// file.
    NoFolder,
    Missing,
    /// It cannot be read: a folder above it closed to this user, say.
    Unreadable(std::io::Error),
}

impl std::fmt::Debug for Entry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Entry::Folder(held) => write!(f, "Folder({})", held.at.display()),
            Entry::NoFolder => f.write_str("NoFolder"),
            Entry::Missing => f.write_str("Missing"),
            Entry::Unreadable(e) => write!(f, "Unreadable({e})"),
        }
    }
}

impl Entry {
    /// The folder at `dir` held, or what is there instead.
    fn at(dir: &Path) -> Entry {
        let e = match Root::open(dir) {
            Ok(held) => return Entry::Folder(held),
            Err(e) => e,
        };
        match Meta::at(dir) {
            Ok(None) => Entry::Missing,
            Ok(Some(m)) if m.kind != Kind::Folder => Entry::NoFolder,
            // A folder that cannot be opened (closed to this user).
            Ok(Some(_)) => Entry::Unreadable(e),
            Err(e) if is_missing(&e) => Entry::Missing,
            Err(e) => Entry::Unreadable(e),
        }
    }

    /// Why it tells nothing of the worktree, for [`Origin::Unknown`].
    fn unknown(&self) -> Origin {
        Origin::Unknown(match self {
            Entry::Unreadable(e) => format!("its folder cannot be read: {e}"),
            _ => "a link (symbolic link or junction) or a file is where its folder was".into(),
        })
    }
}

/// Whether `e` says there is nothing at the path: neither the entry nor,
/// for a folder above it that is a file, a way to it.
fn is_missing(e: &std::io::Error) -> bool {
    matches!(
        e.kind(),
        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
    )
}

/// What `dir`, the worktree a file was archived from, is now (#421), as
/// the repository of `root`, the one asking, says it, `entry` being what
/// is at its path ([`Entry::at`]). In git, the record `git worktree list`
/// read in `root` has of it is what counts, with what is at its path,
/// which must be its checkout ([`checked_out`]): the same toplevel and git
/// common dir read in `dir` are not enough, since a `.git` file pointing
/// at the repository gives them to any folder. A folder there is read by
/// the folder held, which the record's path must lead to, and which must
/// still be at its path once all is read: else it cannot be told. When
/// git is on disk and does not answer (a `.git` entry in `root`, in `dir`
/// or in a folder above either), it cannot be told: git failing is not
/// being outside git, where any folder would do.
fn origin(root: &Path, dir: &Path, entry: &Entry) -> Origin {
    let origin = match (git::worktree_list(root), git::common_dir(root)) {
        (Some(list), Some(common)) => {
            let found = list.iter().position(|w| match entry {
                Entry::Folder(held) => Id::of_path(&w.path).is_ok_and(|id| id == held.id),
                _ => same_dir(&w.path, dir),
            });
            let checkout = match entry {
                Entry::Folder(held) => checked_out(held, &common, found == Some(0)),
                _ => false,
            };
            listed(found.map(|i| &list[i]), entry, checkout)
        }
        (None, None) if !git_on_disk(root) && !git_on_disk(dir) => outside_git(entry),
        (Some(_), None) => Origin::Unknown(format!(
            "`git rev-parse --git-common-dir` failed in {}",
            root.display()
        )),
        _ => Origin::Unknown(format!("`git worktree list` failed in {}", root.display())),
    };
    match entry {
        Entry::Folder(held) if !held.in_place() => Origin::Unknown(
            "its folder was moved, or something else put at its path, while it was looked at"
                .into(),
        ),
        _ => origin,
    }
}

/// [`origin`] in git, from `w`, the record of the worktree in `git
/// worktree list`, if there is one, `entry`, what is at its path, and
/// `checkout`, whether a folder there is its checkout ([`checked_out`]).
/// Gone only when that is certain: no record of it (moved, removed, or
/// never a worktree), or a record git would prune and nothing at its path
/// (removed by hand). Here with a record git would not prune and its
/// checkout there. Anything else cannot be told: a folder that cannot be
/// read (its record may not have been recognized), a record to prune with
/// a folder made again where it was, a record kept with a folder there
/// that is not its checkout (git never says one locked is to prune) or
/// with nothing there (locked), a link or a file where the folder was.
fn listed(w: Option<&git::Worktree>, entry: &Entry, checkout: bool) -> Origin {
    let Some(w) = w else {
        return match entry {
            Entry::Unreadable(_) => entry.unknown(),
            _ => Origin::Gone,
        };
    };
    let locked = if w.locked { " (locked)" } else { "" };
    match entry {
        Entry::Folder(_) if !w.prunable && checkout => Origin::Here,
        Entry::Missing if w.prunable => Origin::Gone,
        Entry::Folder(_) if w.prunable => Origin::Unknown(
            "git would prune it (its `.git` is gone) and a folder is there again: \
             `git worktree prune` drops it"
                .into(),
        ),
        Entry::Folder(_) => Origin::Unknown(format!(
            "`git worktree list` keeps it{locked}, and the folder at its path is not its \
             checkout: its `.git` does not lead to git's record of it"
        )),
        Entry::Missing => Origin::Unknown(format!(
            "`git worktree list` keeps it{locked}, and its folder is not there"
        )),
        Entry::NoFolder | Entry::Unreadable(_) => entry.unknown(),
    }
}

/// [`origin`] outside git: a folder there is enough, and nothing there is
/// gone.
fn outside_git(entry: &Entry) -> Origin {
    match entry {
        Entry::Folder(_) => Origin::Here,
        Entry::Missing => Origin::Gone,
        Entry::NoFolder | Entry::Unreadable(_) => entry.unknown(),
    }
}

/// Whether the folder `dir`, held, is the checkout of a worktree of the
/// repository whose git common dir is `common` (#421), `main` when its
/// record is the main worktree's: what git reads in it leads to the
/// repository's record of it, and back. The main one: its `.git` is that
/// dir, or a file (`gitdir: <path>`) pointing at it. Another: its `.git`
/// is a file pointing at `<common>/worktrees/<id>`, whose `gitdir` names
/// back this very `.git` ([`names_own`]). `git worktree list` checks none
/// of it for a worktree locked (it never says one is to prune), and for
/// one not locked only that something is at `<dir>/.git`: a folder made
/// again where one was, with no checkout, would pass for it, and so would
/// one whose `.git` leads to another worktree's record.
///
/// The `.git` is read in the folder held, by its name there. A symbolic
/// link (or a junction) as `.git`, which git follows, is followed too
/// ([`Folder::follow`]: only to a file or a folder, never waiting on a
/// FIFO), and it is that link, not what it leads to, that the record must
/// name back.
fn checked_out(dir: &Root, common: &Path, main: bool) -> bool {
    let name = std::ffi::OsStr::new(".git");
    let Ok(Some(entry)) = dir.dir.look(name) else {
        return false;
    };
    let common_is = |id: Id| main && Id::of_path(common).is_ok_and(|c| c == id);
    let mut file = match entry.kind {
        Kind::Folder => return common_is(entry.id),
        Kind::File => match dir.dir.read(name) {
            Ok(Some(file)) if Meta::of(&file).is_ok_and(|m| m.id == entry.id) => file,
            _ => return false,
        },
        Kind::Link => match dir.dir.follow(name, &dir.at.join(name)) {
            Ok(Some(folder::Reached::Folder(id))) => return common_is(id),
            Ok(Some(folder::Reached::File(file))) => file,
            _ => return false,
        },
        Kind::Other => return false,
    };
    let mut text = Vec::new();
    if std::io::Read::read_to_end(&mut file, &mut text).is_err() {
        return false;
    }
    let Some(record) = pointed(text, "gitdir: ", &dir.at) else {
        return false;
    };
    if main {
        return same_dir(&record, common);
    }
    let in_repository = record.parent().is_some_and(|w| {
        w.file_name() == Some(std::ffi::OsStr::new("worktrees"))
            && w.parent().is_some_and(|c| same_dir(c, common))
    });
    in_repository
        && std::fs::read(record.join("gitdir"))
            .ok()
            .and_then(|back| pointed(back, "", &record))
            .is_some_and(|back| names_own(dir, &back, &entry))
}

/// Whether `back`, the `gitdir` of a worktree's record in the repository,
/// names the `.git` of `dir`, the folder held, `entry` being what that is
/// (itself, a link not followed): the entry `.git` in that folder, still
/// the one looked at. Not the file it leads to: a `.git` that is a link to
/// another worktree's, a hard link to it or a copy of it leads to that
/// one's record, whose `gitdir` names that one's `.git`, the same file as
/// what this one leads to (#421, from its 5th review); git, run in `dir`,
/// would take it for that worktree.
fn names_own(dir: &Root, back: &Path, entry: &Meta) -> bool {
    back.file_name() == Some(std::ffi::OsStr::new(".git"))
        && back
            .parent()
            .is_some_and(|up| Id::of_path(up).is_ok_and(|id| id == dir.id))
        && matches!(Meta::at(back), Ok(Some(m)) if m.id == entry.id && m.kind == entry.kind)
}

/// The path written after `prefix` in `text`, the content of a file in
/// the folder `base`, as git reads it: the whole file but the line breaks
/// it ends with (a path may have one inside), taken from `base` when
/// relative (as git writes them with `worktree.useRelativePaths`).
fn pointed(mut text: Vec<u8>, prefix: &str, base: &Path) -> Option<PathBuf> {
    while text.last().is_some_and(|b| matches!(b, b'\n' | b'\r')) {
        text.pop();
    }
    let path = git::path_from_bytes(text.strip_prefix(prefix.as_bytes())?.to_vec());
    Some(base.join(path))
}

/// Whether `dir` is in a git worktree as the disk shows it, without git:
/// a `.git` entry in it or in a folder above (#421).
fn git_on_disk(dir: &Path) -> bool {
    dir.ancestors()
        .any(|d| d.join(".git").symlink_metadata().is_ok())
}

/// Whether `a` and `b` are the same folder, written either way (on
/// Windows git gives `C:/x`, a caller may give `\\?\C:\x`, a short 8.3
/// name may come instead of the long one, #210). When both are there, by
/// which one each leads to ([`Id`]): the file system resolves the names,
/// with its own rules of case (a volume, or on Windows a folder, may tell
/// `Repo` from `repo`). When neither is, by the names: the deepest folder
/// above each that is there, as the disk has it ([`canonical`]), and the
/// rest as written, compared as names compare on the system
/// ([`same_path`]); that only matches git's records of worktrees gone
/// with the one a file came from, where a match can only make a put back
/// refused ([`listed`]), never sent elsewhere.
fn same_dir(a: &Path, b: &Path) -> bool {
    match (Id::of_path(a), Id::of_path(b)) {
        (Ok(x), Ok(y)) => x == y,
        (Err(x), Err(y)) if is_missing(&x) && is_missing(&y) => {
            same_path(&canonical(a), &canonical(b))
        }
        _ => false,
    }
}

/// `p` as the disk has it (`canonicalize`); when it does not exist (or
/// cannot be read), the deepest folder above it that does, as the disk has
/// it, with the rest as written.
fn canonical(p: &Path) -> PathBuf {
    let mut rest = Vec::new();
    let mut at = p;
    loop {
        if let Ok(c) = std::fs::canonicalize(at) {
            return rest.iter().rev().fold(c, |c, n| c.join(n));
        }
        match (at.parent(), at.file_name()) {
            (Some(up), Some(name)) => {
                rest.push(name);
                at = up;
            }
            _ => return p.to_path_buf(),
        }
    }
}

/// Whether `a` and `b` are the same names, component by component, as
/// names that are not there compare: on Windows and macOS, where volumes
/// are mostly blind to case and Unicode form, case and form apart.
fn same_path(a: &Path, b: &Path) -> bool {
    let names = |p: &Path| {
        p.components()
            .map(|c| fold(c.as_os_str()))
            .collect::<Vec<_>>()
    };
    names(a) == names(b)
}

#[cfg(any(windows, target_vendor = "apple"))]
fn fold(name: &std::ffi::OsStr) -> std::ffi::OsString {
    use unicode_normalization::UnicodeNormalization;
    name.to_string_lossy()
        .nfc()
        .collect::<String>()
        .to_lowercase()
        .into()
}

#[cfg(not(any(windows, target_vendor = "apple")))]
fn fold(name: &std::ffi::OsStr) -> std::ffi::OsString {
    name.to_os_string()
}

/// Why a file was not put back ([`write_back`]).
enum NotBack {
    /// A file or a link other than its archived copy is at its path now:
    /// not overwritten.
    There,
    /// Anything else, in a few words.
    Cannot(String),
}

/// What [`write_back`] did.
enum Back {
    /// The copy was written, to take back if the row cannot change.
    Written(Written),
    /// Its archived copy was at its path already, a file of its own with
    /// that content ([`found_there`]): left by a put back that could not
    /// record it, or put there by hand. Nothing written.
    Found,
}

/// The way from a worktree's folder to where a file goes back, held open
/// folder by folder ([`folder`]): what [`write_back`] makes goes in by
/// it, and is taken back by it.
struct Way {
    /// The worktree's folder.
    root: Root,
    /// The folders of the path, outermost first.
    steps: Vec<Step>,
}

/// A folder on a [`Way`].
struct Step {
    name: std::ffi::OsString,
    dir: Folder,
    /// Which one it is: [`Way::in_place`] checks it by name.
    id: Id,
    /// Made by this put back: taken back with it.
    made: bool,
    /// Where it is, for what is said.
    at: PathBuf,
}

impl Way {
    /// The folder the file goes in.
    fn last(&self) -> &Folder {
        self.steps.last().map_or(&self.root.dir, |s| &s.dir)
    }

    /// One folder further: `name`, at `at` (for what is said), the folder
    /// there, or one made where nothing is. `Err` says what is there
    /// instead, to follow its name: a link (symbolic, or a junction), which
    /// would take the copy where it points, out of the worktree or into
    /// another one, or no folder.
    fn step(&mut self, name: &std::ffi::OsStr, at: &Path) -> std::result::Result<(), String> {
        let up = self.last();
        let mut tried = false;
        let (dir, made) = loop {
            match up.sub(name) {
                Ok(Sub::Folder(dir)) => break (dir, false),
                Ok(Sub::Link) => {
                    return Err(
                        "is a link (symbolic link or junction): the copy would go where it points"
                            .into(),
                    );
                }
                Ok(Sub::NotFolder) => return Err("is not a folder".into()),
                Ok(Sub::Missing) if !tried => {
                    tried = true;
                    match up.make(name) {
                        Ok(dir) => break (dir, true),
                        // Made meanwhile, by someone else: as it is now.
                        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                        Err(e) => return Err(format!("cannot be made ({e})")),
                    }
                }
                Ok(Sub::Missing) => return Err("went as soon as it was made".into()),
                Err(e) => return Err(format!("cannot be read ({e})")),
            }
        };
        let id = match dir.meta() {
            Ok(m) => m.id,
            Err(e) => {
                if made {
                    let _ = up.unmake(name, dir);
                }
                return Err(format!("cannot be read ({e})"));
            }
        };
        self.steps.push(Step {
            name: name.to_os_string(),
            dir,
            id,
            made,
            at: at.to_path_buf(),
        });
        Ok(())
    }

    /// Whether every folder on the way is still in its place: the
    /// worktree's folder at its path ([`Root::in_place`]), then each at its
    /// name in the one above, the same one ([`Id`]), a folder and not a
    /// link, checked name by name from the worktree's folder down. On
    /// Windows none of them can have moved, held as they are ([`folder`]);
    /// on Unix one can, the worktree's folder or one above it too, and a
    /// file made in it would be where it went.
    fn in_place(&self) -> bool {
        if !self.root.in_place() {
            return false;
        }
        let mut up = &self.root.dir;
        for s in &self.steps {
            match up.look(&s.name) {
                Ok(Some(m)) if m.kind == Kind::Folder && m.id == s.id => {}
                _ => return false,
            }
            up = &s.dir;
        }
        true
    }

    /// Takes away the folders made, deepest first, each only while it is
    /// the one made and empty: one someone put something in stays, and
    /// says nothing. Says, to follow an error, each that stays for another
    /// reason.
    fn unmake(self) -> Vec<String> {
        let Way { root, mut steps } = self;
        let mut left = Vec::new();
        while let Some(s) = steps.pop() {
            if !s.made {
                continue;
            }
            let up = steps.last().map_or(&root.dir, |u| &u.dir);
            // Deleted by someone else (no name left): nothing to say.
            let deleted = s.dir.meta().is_ok_and(|m| m.links == 0);
            match up.unmake(&s.name, s.dir) {
                Ok(Removed::Done) => {}
                Ok(Removed::Moved | Removed::Replaced) if deleted => {}
                Ok(Removed::Moved) => left.push(format!(
                    "the folder made at {} was moved away meanwhile, and is left where it went",
                    s.at.display()
                )),
                Ok(Removed::Replaced) => left.push(format!(
                    "the folder made at {} was moved away meanwhile, and is left where it \
                     went; the one there now is left as it is",
                    s.at.display()
                )),
                Err(e) if folder::not_empty(&e) => {}
                Err(e) => left.push(format!("the folder made at {} stays ({e})", s.at.display())),
            }
        }
        left
    }
}

/// What of a put back taken back stays, each after `; `, to follow an
/// error; empty when nothing.
fn said(left: Vec<String>) -> String {
    left.iter().map(|l| format!("; {l}")).collect()
}

/// What [`write_back`] made: the file, open from its making on, at `name`
/// in the last folder of `way`, to take back if the row cannot change.
struct Written {
    way: Way,
    file: std::fs::File,
    /// Its name there: a fresh one ([`Folder::create`]) until it gets its
    /// own.
    name: std::ffi::OsString,
    /// Where it is, for what is said.
    at: PathBuf,
}

impl Written {
    /// Whether it is still where it was made, as it was made: every folder
    /// on its way in place ([`Way::in_place`]), the entry at its name the
    /// file itself, and no other name (a hard link) given to it. `Err`
    /// says what changed.
    fn alone(&self) -> std::result::Result<(), String> {
        if !self.way.root.in_place() {
            return Err(format!(
                "the worktree's folder at {} was moved, or something else put at its path, \
                 while it was put back",
                self.way.root.at.display()
            ));
        }
        if !self.way.in_place() {
            return Err("a folder on its way changed while it was put back".into());
        }
        let mine = Meta::of(&self.file)
            .map_err(|e| format!("the file made for it cannot be read ({e})"))?;
        if !matches!(self.way.last().look(&self.name), Ok(Some(m)) if m.id == mine.id) {
            return Err("the file made for it was moved or replaced while it was put back".into());
        }
        if mine.links != 1 {
            return Err(
                "another name (a hard link) was given to the file made for it while it was put back"
                    .into(),
            );
        }
        Ok(())
    }

    /// Takes the file back, emptied first: whatever has it meanwhile (a
    /// name given to it, a folder that took it elsewhere), the copy is not
    /// left in it. Its name goes by what the file is ([`Folder::remove`]).
    /// Returns the way, and what of it stays.
    fn unwrite(self) -> (Way, Vec<String>) {
        let Written {
            way,
            file,
            name,
            at,
        } = self;
        let mut left = Vec::new();
        let emptied = match file.set_len(0) {
            Ok(()) => ", emptied",
            Err(e) => {
                left.push(format!(
                    "the file made at {} cannot be emptied ({e})",
                    at.display()
                ));
                ""
            }
        };
        // Its names before its own goes: another one someone gave it (a
        // hard link), or on Unix the place it was moved to; none, and it
        // was deleted.
        let names = Meta::of(&file).map_or(1, |m| m.links);
        let removed = way.last().remove(&name, &file);
        let named = names > 0;
        match removed {
            Ok(Removed::Done) if names > 1 => left.push(format!(
                "another name (a hard link) given to the file made at {} meanwhile is \
                 left{emptied}",
                at.display()
            )),
            Ok(Removed::Done) => {}
            Ok(Removed::Moved) if named => left.push(format!(
                "the file made at {} was moved away meanwhile, and is left where it \
                 went{emptied}",
                at.display()
            )),
            Ok(Removed::Moved) => {}
            Ok(Removed::Replaced) if named => left.push(format!(
                "the file made at {} was moved away meanwhile, and is left where it \
                 went{emptied}; the one there now is left as it is",
                at.display()
            )),
            Ok(Removed::Replaced) => left.push(format!(
                "another file is at {} now, left as it is",
                at.display()
            )),
            Err(e) => left.push(format!(
                "the file made at {} stays{emptied} ({e})",
                at.display()
            )),
        }
        (way, left)
    }

    /// Takes back the file and the folders made for it, each only while it
    /// is the one made ([`Written::unwrite`], [`Way::unmake`]): what
    /// someone put in their place, or in them, meanwhile stays. What of it
    /// stays, and why, is said ([`said`]).
    fn undo(self) -> String {
        let (way, mut left) = self.unwrite();
        left.extend(way.unmake());
        said(left)
    }
}

/// A test's hook at a step of [`write_back`] (#421), of [`archive_one`]
/// and [`take_out`] (#474, #643), or of [`Store::md_done`] (#732): what it put
/// for `step` runs there, once, on the thread of that operation.
#[cfg(test)]
fn meanwhile(step: &str) {
    let hook = tests::MEANWHILE.with(|m| m.borrow_mut().remove(step));
    if let Some(hook) = hook {
        hook();
    }
}

#[cfg(not(test))]
fn meanwhile(_: &str) {}

/// Writes the archived copy at `copy`, of SHA-256 `sha256`, back as `rel`
/// in the worktree whose folder is `into`, held since it was taken for
/// that one ([`home`]) (#421, #415), by the way to it held open folder by
/// folder ([`Way`], [`folder`]): each folder is opened by its name in the
/// one above, never followed if it is a link (symbolic, or a junction),
/// which would take the copy where it points, out of the worktree or into
/// another one; one missing is made, and opened as it is made. The file is
/// made under a fresh name in the last folder, and gets
/// its own by a rename that replaces nothing: so two put backs going to
/// one path, from two worktrees or two processes, never write over each
/// other, nor over what someone put there meanwhile, and the file is
/// there whole or not at all.
///
/// Before a byte goes in, after the last one, and once the file has its
/// name, it is checked to be where it was made and as it was made
/// ([`Written::alone`]): the worktree's folder no longer at its path (a
/// file at its root included), a folder on its way moved or made a link,
/// the file moved, or another name (a hard link) given to it, and it is
/// emptied and taken back ([`Written::undo`]), and the put back refused;
/// on Windows no other process can do any of that while the folders and
/// the file are held. What is at its path already, if it is its archived
/// copy, a file of its own there ([`found_there`]), is [`Back::Found`].
/// A copy that no longer has that SHA-256 is not written (#724): it would
/// pass for the original. On any failure, what was made is taken back, and what of it stays is
/// said.
fn write_back(
    into: Root,
    rel: &str,
    copy: &Path,
    sha256: &str,
) -> std::result::Result<Back, NotBack> {
    let mut names = Vec::new();
    for c in Path::new(rel).components() {
        match c {
            std::path::Component::Normal(n) => names.push(n),
            _ => return Err(NotBack::Cannot("not a path inside the worktree".into())),
        }
    }
    let Some((name, folders)) = names.split_last() else {
        return Err(NotBack::Cannot("no path".into()));
    };
    // The copy first: missing, nothing in the worktree changes. What is
    // checked is what is written, not the copy read again.
    let content = std::fs::read(copy).map_err(|e| NotBack::Cannot(e.to_string()))?;
    let mut at = into.at.clone();
    let mut way = Way {
        root: into,
        steps: Vec::new(),
    };
    for (i, n) in folders.iter().enumerate() {
        at.push(n);
        if let Err(why) = way.step(n, &at) {
            let shown: Vec<_> = folders[..=i].iter().map(|n| n.to_string_lossy()).collect();
            let left = said(way.unmake());
            return Err(NotBack::Cannot(format!("{} {why}{left}", shown.join("/"))));
        }
    }
    meanwhile("walked");
    match way.last().look(name) {
        Ok(None) => {}
        Ok(Some(_)) => return already(way, name, sha256),
        Err(e) => {
            let left = said(way.unmake());
            return Err(NotBack::Cannot(format!("{e}{left}")));
        }
    }
    // Only now: the file as archived, there already, is put back whatever
    // became of the copy.
    if sha256_hex(&content) != sha256 {
        let left = said(way.unmake());
        return Err(NotBack::Cannot(format!(
            "the archived copy at {} changed since it was archived (checksum){left}",
            copy.display()
        )));
    }
    let (temp, file) = match way.last().create() {
        Ok(made) => made,
        Err(e) => {
            let left = said(way.unmake());
            return Err(NotBack::Cannot(format!("{e}{left}")));
        }
    };
    let mut written = Written {
        at: at.join(&temp),
        way,
        file,
        name: temp,
    };
    meanwhile("made");
    if let Err(why) = written.alone() {
        return Err(taken(written, &why, false));
    }
    let copied = std::io::Write::write_all(&mut written.file, &content)
        .and_then(|()| written.file.sync_all());
    if let Err(e) = copied {
        return Err(taken(written, &e.to_string(), true));
    }
    meanwhile("written");
    if let Err(why) = written.alone() {
        return Err(taken(written, &why, true));
    }
    match written
        .way
        .last()
        .rename(&written.name, &written.file, name)
    {
        Ok(()) => {
            written.name = name.to_os_string();
            written.at = at.join(name);
        }
        // Its name taken meanwhile: as if something had been there.
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            let (way, left) = written.unwrite();
            if left.is_empty() {
                return already(way, name, sha256);
            }
            let left = said(left) + &said(way.unmake());
            return Err(NotBack::Cannot(format!(
                "its name was taken while it was put back{left}"
            )));
        }
        Err(e) => {
            return Err(taken(
                written,
                &format!("the file made for it cannot be given its name ({e})"),
                true,
            ));
        }
    }
    meanwhile("named");
    if let Err(why) = written.alone() {
        return Err(taken(written, &why, true));
    }
    Ok(Back::Written(written))
}

/// Something is at the path already: its archived copy ([`found_there`]),
/// [`Back::Found`], or anything else, not overwritten. The folders made,
/// if any, are taken back.
fn already(way: Way, name: &std::ffi::OsStr, sha256: &str) -> std::result::Result<Back, NotBack> {
    let found = found_there(&way, name, sha256);
    way.unmake();
    if found {
        Ok(Back::Found)
    } else {
        Err(NotBack::There)
    }
}

/// The put back refused because `why`, and what was made taken back
/// ([`Written::undo`]); `wrote`: whether the copy went into the file.
fn taken(written: Written, why: &str, wrote: bool) -> NotBack {
    let left = written.undo();
    let done = match (wrote, left.is_empty()) {
        (false, true) => "nothing was written in the file made for it, which is taken back",
        (false, false) => "nothing was written in the file made for it",
        (true, true) => "the file made for it is emptied and taken back",
        (true, false) => "the file made for it is emptied",
    };
    NotBack::Cannot(format!("{why}; {done}{left}"))
}

/// Whether the entry at `name`, in the last folder of `way`, where a file
/// goes back, is its archived copy already (#421): a file of its own (not
/// a link, no other name: a hard link to the copy in the archive would
/// share every later edit with it) with the content of SHA-256 `sha256`,
/// read by the open file, and still that file, at that name, once read,
/// on the way still in place. On Windows it is held shared only for
/// reading, so nobody changes, moves or deletes it while it is read.
fn found_there(way: &Way, name: &std::ffi::OsStr, sha256: &str) -> bool {
    let dir = way.last();
    let Ok(Some(mut file)) = dir.read(name) else {
        return false;
    };
    let Ok(seen) = Meta::of(&file) else {
        return false;
    };
    if seen.kind != Kind::File || seen.links != 1 {
        return false;
    }
    let mut content = Vec::new();
    if std::io::Read::read_to_end(&mut file, &mut content).is_err()
        || sha256_hex(&content) != sha256
    {
        return false;
    }
    matches!(dir.look(name), Ok(Some(now)) if now.id == seen.id && now.links == 1) && way.in_place()
}

// ----------------------------------------------------------------- parts

/// One part of a file, for reading in pieces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    pub text: String,
    /// 1-based, inclusive.
    pub first_line: usize,
    pub last_line: usize,
    /// The headings in force where the part starts, outermost first.
    pub under: Vec<String>,
}

/// A run of whole lines that a part never splits, unless it alone is
/// longer than a part.
#[derive(Debug, Clone)]
struct Block {
    text: String,
    first_line: usize,
    /// `Some(level)` for a heading line.
    heading: Option<usize>,
    code: bool,
    /// Headings in force before this block.
    under: Vec<String>,
}

impl Block {
    fn chars(&self) -> usize {
        self.text.chars().count()
    }

    fn lines(&self) -> usize {
        self.text.lines().count().max(1)
    }
}

/// The file as blocks: paragraphs and lists up to a blank line, code
/// blocks whole, headings alone. Blank lines stay with the block before.
/// Fences and headings are read by [`Fences`]: a `#` line in an indented
/// code block is no heading (#358).
fn blocks(text: &str) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::new();
    let mut under: Vec<(usize, String)> = Vec::new();
    let mut cur: Option<Block> = None;
    let mut fences = Fences::default();
    let trail = |under: &[(usize, String)]| under.iter().map(|(_, h)| h.clone()).collect();
    for (n, line) in text.split_inclusive('\n').enumerate() {
        let line_no = n + 1;
        let bare = line.trim_end_matches(['\n', '\r']);
        let read = fences.read(bare);
        let fenced = read.fenced;
        if matches!(fenced, Fenced::Inside | Fenced::Close) {
            let b = cur.as_mut().expect("a fence is inside a block");
            b.text.push_str(line);
            continue;
        }
        if fenced == Fenced::Open {
            if let Some(b) = cur.take() {
                out.push(b);
            }
            cur = Some(Block {
                text: line.to_owned(),
                first_line: line_no,
                heading: None,
                code: true,
                under: trail(&under),
            });
            continue;
        }
        let blank = bare.trim().is_empty();
        if blank {
            match cur.as_mut().or(out.last_mut()) {
                Some(b) => b.text.push_str(line),
                None => {
                    cur = Some(Block {
                        text: line.to_owned(),
                        first_line: line_no,
                        heading: None,
                        code: false,
                        under: Vec::new(),
                    });
                }
            }
            if let Some(b) = cur.take() {
                out.push(b);
            }
            continue;
        }
        if let Some((level, _)) = read.heading {
            if let Some(b) = cur.take() {
                out.push(b);
            }
            out.push(Block {
                text: line.to_owned(),
                first_line: line_no,
                heading: Some(level),
                code: false,
                under: trail(&under),
            });
            under.retain(|(l, _)| *l < level);
            under.push((level, bare.trim().to_owned()));
            continue;
        }
        match cur.as_mut() {
            Some(b) if !b.code => b.text.push_str(line),
            _ => {
                if let Some(b) = cur.take() {
                    out.push(b);
                }
                cur = Some(Block {
                    text: line.to_owned(),
                    first_line: line_no,
                    heading: None,
                    code: false,
                    under: trail(&under),
                });
            }
        }
    }
    if let Some(b) = cur.take() {
        out.push(b);
    }
    out
}

/// Whether `c` ends a sentence in Chinese or Japanese before `next`, with
/// no space after it (#471): the ideographic full stop, the wide `！` and
/// `？`, the halfwidth `｡` and the wide `．` of technical writing, unless
/// a digit or a Latin letter follows it, half or full width: then it is a
/// decimal point or the dot in a name (`３．１４`, `ｖ１．２`, `Ｕ．Ｓ`).
fn wide_stop(c: char, next: Option<char>) -> bool {
    match c {
        '。' | '！' | '？' | '｡' => true,
        '．' => !next.is_some_and(|n| {
            n.is_ascii_alphanumeric() || matches!(n, '０'..='９' | 'Ａ'..='Ｚ' | 'ａ'..='ｚ')
        }),
        _ => false,
    }
}

/// The quotes and brackets a sentence may close after its stop (`。」`,
/// `。）`, `。”` in Chinese).
const CLOSERS: &str = "」』）】〕〉》］｝〗〙｣”’)";

/// What may follow a wide stop before `next` and belongs with it, so the
/// next part does not start with it: another stop (`！？`), each checked
/// as [`wide_stop`] checks the first (`。．５`: the `．` stays with the
/// `５`), and the quote or bracket the sentence closes ([`CLOSERS`]).
fn after_stop(c: char, next: Option<char>) -> bool {
    wide_stop(c, next) || c == '!' || c == '?' || CLOSERS.contains(c)
}

/// Where a sentence ends inside `text`, in order: byte offsets just past
/// the end (after the punctuation and the whitespace that follows it),
/// and at each line that starts a list item. A Chinese or Japanese stop
/// ([`wide_stop`]) ends one with no space after it too, with the stops
/// and closing quotes that follow it ([`after_stop`]). When the
/// whitespace after a stop runs into a line that starts a list item
/// (`A.\n  - B.`), the two are one cut, at the start of that line: the
/// item keeps its indentation, as an item after no stop does, and no
/// piece is indentation alone. The `.` of a numbered item's marker
/// (`12. `) ends no sentence, so the number stays with the item's text
/// (#641).
///
/// In time proportional to `text`, whatever it holds (#471): each
/// character is looked at a bounded number of times, and the offsets come
/// out in order, with no sort. The stops a wide stop takes with it are
/// not looked at again (they would end the same sentence at the same
/// place, and a run of 100 000 `！` walked the rest of the run for each
/// one); the whitespace after a stop is walked by it at most three times
/// (past it, back to its last line break, that line's indentation once
/// more), and the loop goes on past it; a line is read up to its first
/// character that is not indentation, nor a digit of a numbered item.
fn sentence_ends(text: &str) -> Vec<usize> {
    let mut ends: Vec<usize> = Vec::new();
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let next = |k: usize| chars.get(k + 1).map(|x| x.1);
    // Past the characters from `j` on that `keep` takes, each before the
    // one after it: the index there.
    let past = |mut j: usize, keep: &dyn Fn(char, Option<char>) -> bool| {
        while chars.get(j).is_some_and(|&(_, w)| keep(w, next(j))) {
            j += 1;
        }
        j
    };
    let space = |w: char, _: Option<char>| w.is_whitespace();
    let at = |j: usize| chars.get(j).map_or(text.len(), |x| x.0);
    // The byte of the last character of the list marker (the `-`, the `.`
    // of `12.`) on the line that starts at byte `i`, when it starts an
    // item; read past its indentation only: in a block, only blank lines
    // follow a blank one, so none of them starts an item further down.
    let item = |i: usize| {
        let t = text[i..].trim_start_matches(|w: char| w != '\n' && w.is_whitespace());
        let digits = t.len() - t.trim_start_matches(|d: char| d.is_ascii_digit()).len();
        let bullet = t.starts_with("- ") || t.starts_with("* ") || t.starts_with("+ ");
        let numbered = digits > 0 && t[digits..].starts_with(". ");
        (bullet || numbered).then_some(text.len() - t.len() + digits)
    };
    // The cut after a stop whose whitespace starts at `k`, and the index
    // past that whitespace. Of the lines that start in it, only the last
    // may start an item (the others are blank): then the cut is at the
    // start of that line, with its marker as `item` gives it, and else
    // past the whitespace.
    let cut_after = |k: usize| {
        let end = past(k, &space);
        let line = chars[k..end].iter().rev().find(|x| x.1 == '\n');
        let start = line.map(|x| x.0 + 1);
        match start.and_then(|l| Some((l, item(l)?))) {
            Some((l, m)) => (l, end, Some(m)),
            None => (at(end), end, None),
        }
    };
    // The marker of the last item the loop came to: its `.` is no stop.
    let mut marker = item(0);
    let mut k = 0;
    while let Some(&(i, c)) = chars.get(k) {
        let after = next(k);
        k += 1;
        if marker == Some(i) {
            continue;
        }
        let cut = if matches!(c, '.' | '!' | '?' | '…') && after.is_some_and(char::is_whitespace)
        {
            // Past the punctuation and the whitespace after it.
            let (cut, end, m) = cut_after(k);
            k = end;
            marker = m.or(marker);
            Some(cut)
        } else if wide_stop(c, after) {
            // Past the stop, what closes with it and any whitespace; the
            // offset where the next character starts, never `i + 1` (#470).
            let (cut, end, m) = cut_after(past(k, &after_stop));
            k = end;
            marker = m.or(marker);
            Some(cut)
        } else if c == '\n'
            && let Some(m) = item(i + 1)
        {
            marker = Some(m);
            Some(i + 1)
        } else {
            None
        };
        // The loop goes on past what the stop took, so each cut is past
        // the one before it.
        if let Some(e) = cut.filter(|&e| e < text.len()) {
            debug_assert!(
                ends.last().is_none_or(|&l| l < e),
                "{:?} then {e}",
                ends.last()
            );
            ends.push(e);
        }
    }
    ends
}

/// Cuts an oversized block into pieces of at most `max` characters where
/// it can: a paragraph after a sentence ends (a sentence longer than
/// `max` stays whole, up to [`HARD_FACTOR`] times it, and past that is
/// cut at a space, or anywhere with none), a code block between lines. In
/// time proportional to the block (#471): its characters are counted once
/// from cut to cut, and those of a piece cut at a space once more.
fn cut_block(b: &Block, max: usize) -> Vec<Block> {
    let text = &b.text;
    let cuts: Vec<usize> = if b.code {
        text.match_indices('\n')
            .map(|(i, _)| i + 1)
            .filter(|c| *c < text.len())
            .collect()
    } else {
        sentence_ends(text)
    };
    let len = |a: usize, z: usize| text[a..z].chars().count();
    // Each cut with the characters before it, so a piece's size is a
    // difference: counting it again for each cut took the square of the
    // block with a sentence every few characters.
    let mut counted = (0, 0);
    let cuts: Vec<(usize, usize)> = cuts
        .into_iter()
        .map(|c| {
            counted = (c, counted.1 + len(counted.0, c));
            counted
        })
        .collect();
    let total = counted.1 + len(counted.0, text.len());
    // Greedy: each piece runs to the last cut that keeps it within `max`;
    // with no such cut, to the next one (a long sentence stays whole).
    let mut bounds = vec![0];
    let mut start = (0, 0);
    let mut prev: Option<(usize, usize)> = None;
    for &(c, n) in &cuts {
        if n - start.1 > max
            && let Some(p) = prev.filter(|p| p.0 > start.0)
        {
            bounds.push(p.0);
            start = p;
        }
        prev = Some((c, n));
    }
    if total - start.1 > max
        && let Some(p) = prev.filter(|p| p.0 > start.0)
    {
        bounds.push(p.0);
    }
    bounds.push(text.len());
    // A piece still far past the limit (no sentence end in it): just past
    // a space, which may take more than one byte (NBSP, U+3000: #272).
    let mut fine = vec![0];
    for w in bounds.windows(2) {
        let (mut a, z) = (w[0], w[1]);
        let mut left = len(a, z);
        while left > max * HARD_FACTOR {
            let limit = text[a..z].char_indices().nth(max).map_or(z, |(i, _)| a + i);
            let cut = text[a..limit]
                .char_indices()
                .rfind(|(_, c)| c.is_whitespace())
                .map_or(limit, |(i, c)| a + i + c.len_utf8());
            left -= len(a, cut);
            fine.push(cut);
            a = cut;
        }
        fine.push(z);
    }
    fine.dedup();
    let mut line = b.first_line;
    fine.windows(2)
        .map(|w| {
            let piece = text[w[0]..w[1]].to_owned();
            let first_line = line;
            line += piece.matches('\n').count();
            Block {
                text: piece,
                first_line,
                heading: None,
                code: b.code,
                under: b.under.clone(),
            }
        })
        .collect()
}

/// `text` in parts of about `max` characters (see the module docs).
/// Joined, the parts are `text`; an empty one ([`is_empty_text`]) has none
/// (#354).
pub fn split_parts(text: &str, max: usize) -> Vec<Part> {
    if is_empty_text(text) {
        return Vec::new();
    }
    let mut all: Vec<Block> = Vec::new();
    for b in blocks(text) {
        if b.chars() > max {
            all.extend(cut_block(&b, max));
        } else {
            all.push(b);
        }
    }
    let mut parts: Vec<Vec<Block>> = Vec::new();
    let mut cur: Vec<Block> = Vec::new();
    let mut size = 0;
    for b in all {
        let n = b.chars();
        let full = size + n > max;
        let section = b.heading.is_some_and(|l| l <= 2) && size * 10 >= max * 6;
        // A part of headings alone is not closed: the block that follows
        // goes in with them even past `max`, which is only about (#349).
        if cur.iter().any(|x| x.heading.is_none()) && (full || section) {
            // A heading never ends a part: it goes with what follows.
            let mut carry = Vec::new();
            while cur.last().is_some_and(|x| x.heading.is_some()) {
                carry.insert(0, cur.pop().expect("checked"));
            }
            parts.push(std::mem::take(&mut cur));
            size = carry.iter().map(Block::chars).sum();
            cur = carry;
        }
        size += n;
        cur.push(b);
    }
    if !cur.is_empty() {
        parts.push(cur);
    }
    parts
        .into_iter()
        .map(|blocks| {
            let first = &blocks[0];
            let last = blocks.last().expect("a part has blocks");
            let trailing_blank = last
                .text
                .lines()
                .rev()
                .take_while(|l| l.trim().is_empty())
                .count();
            Part {
                first_line: first.first_line,
                last_line: (last.first_line + last.lines() - 1)
                    .saturating_sub(trailing_blank)
                    .max(first.first_line),
                under: first.under.clone(),
                text: blocks.iter().map(|b| b.text.as_str()).collect(),
            }
        })
        .collect()
}

// ------------------------------------------------------------ the store

const MD_COLUMNS: &str = "id, path, sha256, bytes, lines, parts, archive_path, archived_at, \
    status, parts_read, duplicate_of, done_at, note, category, summary, worktree, \
    (SELECT s.id FROM sessions s WHERE s.id = md_files.reader_session AND s.ended_at IS NULL
        AND md_files.status = 'pending')";

fn md_from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<MdFile> {
    let read: String = r.get(9)?;
    Ok(MdFile {
        id: r.get(0)?,
        path: r.get(1)?,
        sha256: r.get(2)?,
        bytes: r.get(3)?,
        lines: r.get(4)?,
        parts: r.get(5)?,
        archive_path: r.get(6)?,
        archived_at: r.get(7)?,
        status: r.get(8)?,
        parts_read: read.split(',').filter_map(|p| p.parse().ok()).collect(),
        duplicate_of: r.get(10)?,
        done_at: r.get(11)?,
        note: r.get(12)?,
        category: r.get(13)?,
        summary: r.get(14)?,
        worktree: r.get(15)?,
        held_by: r.get(16)?,
    })
}

/// How to convert, for the agent: said with the inventory (#136).
pub const CONVERT_GUIDE: &str = "\
How to convert, in this order (the inventory above lists the pending files in it):
1. The AGENTS.md and CLAUDE.md files first: they say how the project works, and the rest is \
judged against them.
2. Then classify the others, without converting them: launch one subagent (in Claude Code, \
the Agent tool) that, for every pending file marked \"not skimmed\", calls `md_read` with \
`skim: true` (its outline and opening, not counted as read) and records with `md_classify` a \
one-line summary of what the file does and its main subject: `rules` (standing instructions \
for the agent), `decisions` (choices with their reasons, findings, notes), `todo` (tasks, \
bugs, debts, next steps) or `other`. A file that also holds standing instructions says so in \
its summary; one that is mostly that is `rules`. Without subagents, skim them yourself.
3. Convert the files of `rules`, then `decisions`, then `todo`, then `other`, in the \
inventory's order.
The order is enforced: a part of a file is refused while a file of an earlier step is open \
(not closed nor put back) or one is not classified. Files of the same step may be read at \
once, by subagents, and a skim is free at any time. So with no brief yet, write a first one \
from the skim of the file that presents the project (a README), and complete it when that \
file's step comes.
Each file: read every part (`md_read` with id and part), judge it by what it says, not by \
its name or category, and put each piece where it belongs, `search` first so nothing is \
duplicated: a standing instruction, a rule (`create_rule`; `always` only for what every \
session needs); what the project is, its stack and where things are, the brief \
(`set_brief`, if it says more than the current one); work to do, task, bug or debt items; a \
choice with its reason, a decision; a finding worth keeping, a note; the next steps of an \
old handoff, tasks. Drop what is done, stale or already in the database. Then close the \
file with `md_done` and a one-line note of what it became.
A big file may go in batches of parts to several subagents. Give each its own range, with no \
part in two of them, and tell it to read no other, not to call `md_done`, and to report what \
its parts became (rules, items) and what it dropped, and why. Once the last batch is back, \
close the file yourself, with one note for the whole file put together from every report, \
what was dropped included.
The first session to read a part of a file holds it until it ends, and another one is refused: \
leave a file that the inventory says another session is converting to it.
Tracked files that name an archived one are listed below the inventory: with it gone, a \
test or a tool that reads it stops, and a citation is dead. Before the removal is committed, \
adapt those that read it and point the citations at the item or rule it became; look too for \
its name without the extension, which the list leaves out. Files outside the repository (your \
harness's global agents, memories, the user's configuration) may cite it as well: never edit \
one without asking the user first, as no commit nor restore undoes that.
The files under ~/.claude/projects/ are Claude Code's auto memory of this project, which it \
no longer loads: mostly the user's working rules and decisions, converted like the others. They \
are copies, and the originals stay as they are: do not edit nor delete them. They may name the \
user's machines and addresses: that goes into the database only, never into a tracked file.
Every file stays archived, a README or a license too: never put one back on your own. When \
a file looks needed where it was (a README, a license, docs a site is built from), say so to \
the user once you are done; they ask for it back if they want it (`md_done` with \
`keep: true`, or `nomd md restore ID`).";

/// What comes after the last part of a file: how to close it, and the
/// next file in the order.
const FILE_DONE: &str = "Put each piece where it belongs (`search` first), \
then `md_done` with a one-line note of what the file became.";

/// [`FILE_DONE`] for a subagent that read only some of the parts (#709).
const BATCH_DONE: &str = "Other conversations read some of them, so do not close the file: put \
each piece of yours where it belongs (`search` first) and report to the agent that started you \
what your parts became and what you dropped. It closes the file, with a note for all of it.";

/// What [`FILE_DONE`] adds when other conversations read some of the
/// parts, for the one that closes the file (#709).
const WHOLE_NOTE: &str = " Other conversations read some of the parts: close it once they are \
done with theirs, and the note covers the whole file, what they dropped included.";

impl Store {
    /// The archive of this store's database ([`archive_dir`]); refused
    /// for a database in memory.
    pub fn md_archive_dir(&self) -> Result<PathBuf> {
        match self.connection().path() {
            Some(p) if !p.is_empty() => Ok(archive_dir(Path::new(p))),
            _ => Err(Error::invalid("the database is in memory: no archive")),
        }
    }

    /// One archived file.
    pub fn md_file(&self, id: i64) -> Result<MdFile> {
        self.connection()
            .query_row(
                &format!("SELECT {MD_COLUMNS} FROM md_files WHERE id = ?1"),
                [id],
                md_from_row,
            )
            .optional()?
            .ok_or_else(|| Error::invalid(format!("md #{id} is not in the inventory")))
    }

    /// The inventory: every file archived, or those with `status`.
    pub fn md_files(&self, status: Option<&str>) -> Result<Vec<MdFile>> {
        let mut stmt = self.connection().prepare(&format!(
            "SELECT {MD_COLUMNS} FROM md_files WHERE ?1 IS NULL OR status = ?1 ORDER BY id"
        ))?;
        let rows = stmt.query_map([status], md_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Part `part` (1-based) of archived file `id`, with a header saying
    /// where it is and what comes next, and a warning when its text is not
    /// the file whole ([`decode`]); the part counts as read. The copy must
    /// still match its checksum. An empty file, which has no part, says so
    /// whatever part is asked for (#354). A pending file is refused out of
    /// the order of the conversion (#705): while one of an earlier step is
    /// open, or one is not classified. A part of a pending file that
    /// another conversation already read says so (#709), and a pending file
    /// another session is converting is refused (#422): the first session
    /// to read a part holds it.
    ///
    /// The parts it counts go around the Store's writes: it asks
    /// `Store::check_atomic` before it reads the row (review of 55f359a).
    /// Asked after, the parts read in a transaction left stranded (its
    /// `ROLLBACK` failed) were in what it read, and stayed recorded once
    /// the check undid them.
    pub fn md_part(&mut self, archive_root: &Path, id: i64, part: i64) -> Result<String> {
        self.check_atomic()?;
        let f = self.md_file(id)?;
        let Text { text, lost } = archived_text(archive_root, &f)?;
        let parts = split_parts(&text, PART_CHARS);
        let total = parts.len() as i64;
        if parts.is_empty() {
            // Archived by an older version, left to convert (#354): with no
            // part counted, `md_done` closes it.
            if f.parts != 0 || !f.parts_read.is_empty() {
                self.connection().execute(
                    "UPDATE md_files SET parts = 0, parts_read = '' WHERE id = ?1",
                    [id],
                )?;
            }
            return self.md_empty(&f);
        }
        if f.status == "pending"
            && let Some(step) = Stage::now(&self.md_files(Some("pending"))?)
        {
            step.admit(&f)?;
        }
        let Some(p) = usize::try_from(part - 1).ok().and_then(|k| parts.get(k)) else {
            return Err(Error::invalid(format!(
                "md #{id} has {total} part(s); ask for 1 to {total}"
            )));
        };
        let others = if f.status == "pending" {
            self.md_other_readers(id, part)?
        } else {
            Vec::new()
        };
        // Read again by the same conversation, nothing changes: no write
        // lock is waited for (#745).
        let read = if self.md_counted(&f, part, total)? {
            f.parts_read.clone()
        } else {
            self.atomically(|s| s.md_count_read(id, part, total))?
        };
        let under = if p.under.is_empty() {
            String::new()
        } else {
            format!("; under: {}", p.under.join(" > "))
        };
        let mut out = format!(
            "md #{id} {}, part {part} of {total} (lines {}-{}{under}):\n\n{}",
            f.path,
            p.first_line,
            p.last_line,
            lost_warning(id, lost.as_deref())
        );
        if !others.is_empty() {
            // Only a subagent has a batch to keep to: the main conversation
            // of a later session, told to leave the part, skipped it (#745).
            let what = if self.actor().agent.is_some() {
                "if it is not in the batch you were given, leave it; if it is, `search` before \
                 you record anything from it"
            } else {
                "what it says may be recorded already, or not: `search` before you record \
                 anything from it, and record what is missing"
            };
            out.push_str(&format!(
                "(part {part} was already read by {}: {what}.)\n\n",
                others.join(", ")
            ));
        }
        out.push_str(&p.text);
        if !out.ends_with('\n') {
            out.push('\n');
        }
        let unread: Vec<String> = (1..=total)
            .filter(|k| !read.contains(k))
            .map(|k| k.to_string())
            .collect();
        if unread.is_empty() {
            let next = self.md_next(id)?;
            let batch = !self.md_read_by_others(id, total)?.is_empty();
            let close = match (batch, &self.actor().agent) {
                (false, _) => FILE_DONE.to_owned(),
                (true, Some(_)) => BATCH_DONE.to_owned(),
                (true, None) => format!("{FILE_DONE}{WHOLE_NOTE}"),
            };
            out.push_str(&format!(
                "\n(end of md #{id}: every part read. {close}{next})\n"
            ));
        } else {
            out.push_str(&format!(
                "\n(md #{id}: part(s) {} not read yet)\n",
                unread.join(", ")
            ));
        }
        Ok(out)
    }

    /// Refuses pending file `f` when another session is converting it
    /// (#422); `or` is what else the refusal may offer.
    fn md_not_held(&self, f: &MdFile, or: &str) -> Result<()> {
        match f.held_by {
            Some(holder) if self.actor().session_id != Some(holder) => {
                Err(Error::invalid(format!(
                    "md #{} {} is being converted by session-{holder}, which has not ended: \
                     converted twice, its rules and items would go in twice. Leave it to that \
                     session; only if it stopped halfway, take the file over (`md_read` with \
                     `take_over: true`, or `nomd md read {} --take-over`) and `search` before \
                     recording what it may have recorded{or}",
                    f.id, f.path, f.id
                )))
            }
            _ => Ok(()),
        }
    }

    /// This session converts pending file `id` from now on, whichever held
    /// it (#422): one that died without ending, or stopped halfway; and
    /// reads part `part` of it, as [`Store::md_part`]. The parts read stay
    /// read, and each says who read it. A reading refused (the order of the
    /// conversion, a part it does not have) takes nothing over (#781): both
    /// go in one transaction, or the session would hold a file it did not
    /// read, and the one converting it would be refused.
    pub fn md_take_over(&mut self, archive_root: &Path, id: i64, part: i64) -> Result<String> {
        self.atomically(|s| {
            let f = s.md_file(id)?;
            if f.status != "pending" {
                return Err(Error::invalid(format!("md #{id} is already {}", f.status)));
            }
            s.connection().execute(
                "UPDATE md_files SET reader_session = ?1 WHERE id = ?2",
                params![s.actor().session_id, id],
            )?;
            s.md_part(archive_root, id, part)
        })
    }

    /// Whether part `part` of `f`, split in `total` now, is counted as read
    /// by this conversation, and the file, pending, held by its session:
    /// [`Store::md_count_read`] would write nothing.
    fn md_counted(&self, f: &MdFile, part: i64, total: i64) -> Result<bool> {
        let who = self.actor();
        if f.parts != total
            || !f.parts_read.contains(&part)
            || f.parts_read.iter().any(|k| *k > total)
            || (f.status == "pending" && f.held_by != who.session_id)
        {
            return Ok(false);
        }
        Ok(self.connection().query_row(
            "SELECT EXISTS (SELECT 1 FROM md_reads
                             WHERE md_id = ?1 AND part = ?2
                               AND session_id IS ?3 AND agent IS ?4)",
            params![f.id, part, who.session_id, who.agent],
            |r| r.get(0),
        )?)
    }

    /// Counts part `part` of file `id`, split in `total` now, as read, and
    /// by whom (#709); the parts read so far. The row is read here, in the
    /// caller's transaction, so that parts read at once by several
    /// processes all count.
    fn md_count_read(&mut self, id: i64, part: i64, total: i64) -> Result<Vec<i64>> {
        let f = self.md_file(id)?;
        self.md_not_held(&f, "")?;
        // Read here, in the transaction that writes it: of two sessions that
        // read the file at once, one holds it and the other is refused.
        let session = self.actor().session_id;
        if f.status == "pending" && session.is_some() && f.held_by.is_none() {
            self.connection().execute(
                "UPDATE md_files SET reader_session = ?1 WHERE id = ?2",
                params![session, id],
            )?;
        }
        // The parts as split now: a file archived by an older version may
        // have been split otherwise (#349), and `md_done` counts the parts
        // recorded, so the count follows the split.
        let mut read: Vec<i64> = f
            .parts_read
            .iter()
            .copied()
            .filter(|k| *k <= total)
            .collect();
        if !read.contains(&part) {
            read.push(part);
            read.sort_unstable();
        }
        if read != f.parts_read || total != f.parts {
            let list = read
                .iter()
                .map(i64::to_string)
                .collect::<Vec<_>>()
                .join(",");
            self.connection().execute(
                "UPDATE md_files SET parts = ?1, parts_read = ?2 WHERE id = ?3",
                params![total, list, id],
            )?;
        }
        let who = self.actor();
        self.connection().execute(
            "INSERT INTO md_reads(md_id, part, session_id, agent)
             SELECT ?1, ?2, ?3, ?4
              WHERE NOT EXISTS (SELECT 1 FROM md_reads
                                 WHERE md_id = ?1 AND part = ?2
                                   AND session_id IS ?3 AND agent IS ?4)",
            params![id, part, who.session_id, who.agent],
        )?;
        Ok(read)
    }

    /// The conversations other than this one that read part `part` of file
    /// `id` (#709), as the reader of the part is told.
    fn md_other_readers(&self, id: i64, part: i64) -> Result<Vec<String>> {
        let who = self.actor();
        let mut stmt = self.connection().prepare(
            "SELECT session_id, agent FROM md_reads
              WHERE md_id = ?1 AND part = ?2 AND NOT (session_id IS ?3 AND agent IS ?4)
              ORDER BY id",
        )?;
        let rows = stmt.query_map(params![id, part, who.session_id, who.agent], |r| {
            Ok((r.get::<_, Option<i64>>(0)?, r.get::<_, Option<String>>(1)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (session, agent) = row?;
            let of = match session {
                Some(_) if session == who.session_id => "this session".to_owned(),
                Some(n) => format!("session-{n}"),
                None => "no session (the CLI)".to_owned(),
            };
            out.push(match agent {
                Some(a) => format!("subagent {a} of {of}"),
                None if session.is_some() => format!("the main conversation of {of}"),
                None => of,
            });
        }
        Ok(out)
    }

    /// The parts of file `id`, up to `total`, that other conversations read
    /// and this one did not (#709). One read before the readers were
    /// recorded is not among them.
    fn md_read_by_others(&self, id: i64, total: i64) -> Result<Vec<i64>> {
        let who = self.actor();
        let mut stmt = self.connection().prepare(
            "SELECT part FROM md_reads WHERE md_id = ?1 AND part <= ?2
              GROUP BY part HAVING NOT max(session_id IS ?3 AND agent IS ?4)
              ORDER BY part",
        )?;
        let rows = stmt.query_map(params![id, total, who.session_id, who.agent], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// What follows file `id` in the order of the conversion, for the
    /// end of a file: the next pending file, or that none is left, and the
    /// step the conversion is at (#705).
    fn md_next(&self, id: i64) -> Result<String> {
        let pending = self.md_files(Some("pending"))?;
        let Some(next) = queue(&pending).into_iter().find(|n| n.id != id) else {
            return Ok(" It is the last file to convert.".to_owned());
        };
        let next = if !is_agent_file(&next.path)
            && pending.iter().any(|f| {
                f.id != id && f.parts > 0 && !is_agent_file(&f.path) && f.category.is_none()
            }) {
            " Next in the order: classify the files not classified yet.".to_owned()
        } else {
            format!(" Next in the order: md #{} {}.", next.id, next.path)
        };
        let step = Stage::now(&pending).map_or_else(String::new, |s| format!(" {}", s.line()));
        Ok(next + &step)
    }

    /// What reading or skimming empty file `f` says (#354): nothing to
    /// read and, left to convert by an older version, how to close it.
    fn md_empty(&self, f: &MdFile) -> Result<String> {
        let close = if f.status == "pending" {
            format!(
                " Close it with `md_done` and the note \"{EMPTY_NOTE}\".{}",
                self.md_next(f.id)?
            )
        } else {
            String::new()
        };
        Ok(format!(
            "md #{} {} is empty (nothing but blank space): no part to read, nothing to \
             convert.{close}\n",
            f.id, f.path
        ))
    }

    /// A skim of archived file `id`, to classify it before converting
    /// (#136): its size, the outline of its headings and its opening.
    /// Nothing counts as read. An empty file says so instead (#354): there
    /// is nothing to classify.
    pub fn md_skim(&self, archive_root: &Path, id: i64) -> Result<String> {
        let f = self.md_file(id)?;
        let Text { text, lost } = archived_text(archive_root, &f)?;
        if is_empty_text(&text) {
            return self.md_empty(&f);
        }
        let mut out = format!(
            "md #{id} {} (skim: {} lines, {} part(s){}):\n",
            f.path,
            f.lines,
            f.parts,
            f.category
                .as_deref()
                .map(|c| format!(", classified {c}"))
                .unwrap_or_default()
        );
        if lost.is_some() {
            out.push('\n');
            out.push_str(lost_warning(id, lost.as_deref()).trim_end());
            out.push('\n');
        }
        let heads = outline(&text);
        if heads.is_empty() {
            out.push_str("\noutline: no headings\n");
        } else {
            out.push_str("\noutline:\n");
            for (line, h) in heads.iter().take(SKIM_HEADINGS) {
                out.push_str(&format!("  {line:>5}  {h}\n"));
            }
            if heads.len() > SKIM_HEADINGS {
                out.push_str(&format!("  ... {} more\n", heads.len() - SKIM_HEADINGS));
            }
        }
        let opening = split_parts(&text, SKIM_CHARS)
            .into_iter()
            .next()
            .map(|p| p.text)
            .unwrap_or_default();
        out.push_str("\nopening:\n\n");
        out.push_str(&opening);
        if !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(&format!(
            "\n(skim only, not counted as read. Record it: `md_classify` id {id}, a category \
             ({}) and a one-line summary of what the file does.)\n",
            CATEGORIES.join(", ")
        ));
        Ok(out)
    }

    /// Records what the skim of pending file `id` found: its main subject
    /// (one of [`CATEGORIES`]) and a one-line summary. Classifying again
    /// replaces both. A write around the Store's: it asks
    /// `Store::check_atomic` before it reads the row, as [`Store::md_part`]
    /// does.
    pub fn md_classify(&mut self, id: i64, category: &str, summary: &str) -> Result<()> {
        self.check_atomic()?;
        let f = self.md_file(id)?;
        if f.status != "pending" {
            return Err(Error::invalid(format!("md #{id} is already {}", f.status)));
        }
        let category = category.trim().to_lowercase();
        if !CATEGORIES.contains(&category.as_str()) {
            return Err(Error::invalid(format!(
                "category {category:?}: one of {}",
                CATEGORIES.join(", ")
            )));
        }
        let summary = summary.split_whitespace().collect::<Vec<_>>().join(" ");
        if summary.is_empty() {
            return Err(Error::invalid("say in a line what the file does"));
        }
        crate::secrets::refuse("the summary", &summary)?;
        self.connection().execute(
            "UPDATE md_files SET category = ?1, summary = ?2 WHERE id = ?3",
            params![category, summary, id],
        )?;
        Ok(())
    }

    /// File `id` was converted: closed with `note` (what it became).
    /// Refused while some part is unread, unless `force`; and so to a
    /// subagent when other conversations read parts it did not (#709): its
    /// note would cover its batch alone, and the agent that started it
    /// closes the file; and to a session while another converts it (#422),
    /// unless `force`. The row is read and written in one transaction
    /// (#732): a put back by another process ([`Store::md_restore`])
    /// between the two left a file back in its worktree recorded as
    /// converted. It is [`Store::atomically`]'s, which undoes one left
    /// stranded before anything is read (review of 55f359a): the last part
    /// read in it let this close the file without `force`.
    pub fn md_done(&mut self, id: i64, note: &str, force: bool) -> Result<()> {
        self.atomically(|s| s.md_convert(id, note, force))
    }

    /// [`Store::md_done`], in its transaction.
    fn md_convert(&mut self, id: i64, note: &str, force: bool) -> Result<()> {
        let f = self.md_file(id)?;
        if f.status != "pending" {
            return Err(Error::invalid(format!("md #{id} is already {}", f.status)));
        }
        if !force {
            self.md_not_held(&f, ", or force")?;
        }
        let unread: Vec<String> = (1..=f.parts)
            .filter(|k| !f.parts_read.contains(k))
            .map(|k| k.to_string())
            .collect();
        if !unread.is_empty() && !force {
            // A subagent with a batch, before the others read theirs, was
            // told to read them or force, and closed the file with a note
            // for its batch alone (#745).
            let how = if self.actor().agent.is_some() {
                ". If you were given only some of the parts, do not close the file: report what \
                 yours became and what you dropped to the agent that started you, which closes \
                 it. If the whole file is yours, read them"
            } else {
                "; read them, or force"
            };
            return Err(Error::invalid(format!(
                "md #{id}: part(s) {} not read{how}",
                unread.join(", ")
            )));
        }
        if self.actor().agent.is_some() && !force {
            let others = self.md_read_by_others(id, f.parts)?;
            if !others.is_empty() {
                let others: Vec<String> = others.iter().map(i64::to_string).collect();
                return Err(Error::invalid(format!(
                    "md #{id}: part(s) {} were read by other conversations, not by you: report \
                     what your parts became and what you dropped to the agent that started you, \
                     which closes the file with one note for all of it. If the whole file is yours \
                     to finish (a conversion that another conversation stopped halfway), read \
                     those parts too, `search` before recording from them, and close it; with \
                     every batch's report in hand, force",
                    others.join(", ")
                )));
            }
        }
        let note = note.trim();
        if note.is_empty() {
            return Err(Error::invalid("say in a line what the file became"));
        }
        crate::secrets::refuse("the note", note)?;
        meanwhile("converting");
        self.connection().execute(
            "UPDATE md_files SET status = 'converted', note = ?1, session_id = ?2,
                    done_at = strftime('%Y-%m-%dT%H:%M:%SZ','now')
              WHERE id = ?3",
            params![note, self.actor().session_id, id],
        )?;
        Ok(())
    }

    /// Puts archived file `id` back at its path in the worktree it was
    /// archived from (documentation for people, or a mistake), whichever
    /// worktree `root`, the one asking, is (#421); into `root` when the
    /// row does not say (archived before v28) or that worktree is gone, as
    /// `git worktree list` read in `root` says; refused when that cannot
    /// be told (git failing, a worktree git would prune with a folder made
    /// again where it was, a folder there that is not its checkout, a
    /// locked one with no folder, a link where it was, a folder that cannot
    /// be read). Refused if a file is there now, or a link, even one
    /// pointing nowhere, or if a folder on the way is a link (symbolic, or
    /// a junction): the copy would be written where it points. The file
    /// goes in by the folders held open, and a change on its way while it
    /// goes back (a folder moved or made a link, another name given to the
    /// file) refuses it, the file emptied and taken back (see the module
    /// docs). The archived copy itself there, a file of its own (left by a
    /// put back that could not finish, or not yet taken out by the scan
    /// that recorded it), is taken as put back, and the answer says so: the
    /// scan takes its file out under the same lock, the rows read again, and
    /// leaves a file put back meanwhile where it is, by this row or by
    /// another of its path and content, a second scan's (`take_out`, #474).
    /// An archived copy that no longer matches its checksum is refused, as
    /// it is when read (#724), and the error says where it is.
    /// The row and the file change together (#415): the row is updated in a
    /// transaction that takes the database first, reads the status again
    /// under it (another put back of the row, from another worktree or
    /// process, may have gone first) and commits once the file is back,
    /// created new, and a failure undoes both, saying what of the file
    /// stays if it cannot be taken back. A converted file keeps what it
    /// became (#348):
    /// `note`, why it goes back, comes after the note of the conversion,
    /// which stays, as do when and by which session it was converted. A
    /// pending file, put back before its conversion, hands it to its first
    /// duplicate still archived, in the same transaction (`hand_over`,
    /// #474). Returns where it went: the path, and the worktree when it is
    /// not `root`; then, when a duplicate took its place, which one is now
    /// the copy to convert.
    pub fn md_restore(
        &mut self,
        root: &Path,
        archive_root: &Path,
        id: i64,
        note: Option<&str>,
    ) -> Result<String> {
        crate::secrets::refuse_opt("the note", note)?;
        let f = self.md_file(id)?;
        let already = || Error::invalid(format!("md #{id} was already put back"));
        if f.status == "restored" {
            return Err(already());
        }
        if f.is_memory() {
            return Err(Error::invalid(format!(
                "md #{id} is a copy of Claude Code's auto memory: the original never left {}, so \
                 there is nothing to put back; close it with md_done and a note",
                f.path
            )));
        }
        // Before the transaction: git runs here, not with the database
        // taken. The worktree of a row never changes. Its folder comes
        // held: what is written goes into the one checked.
        let (into, said) = home(root, &f)
            .map_err(|why| Error::invalid(format!("md #{id}: {why}; still archived")))?;
        meanwhile("home");
        // Immediate: a busy database fails here, before the file is back,
        // and two put backs take turns from here on.
        let tx = rusqlite::Transaction::new_unchecked(
            self.connection(),
            rusqlite::TransactionBehavior::Immediate,
        )?;
        // What it is under the lock: it may have been converted since.
        let was: String = tx.query_row("SELECT status FROM md_files WHERE id = ?1", [id], |r| {
            r.get(0)
        })?;
        // Old values on the right, whatever the order: a converted row
        // keeps its note, its date and its session (#348). Only a row not
        // put back yet, read under the lock.
        let changed = tx.execute(
            "UPDATE md_files
                SET status = 'restored',
                    note = CASE WHEN ?1 IS NULL OR ?1 = note THEN note
                                WHEN note IS NULL THEN ?1
                                ELSE note || '; put back: ' || ?1 END,
                    session_id = CASE WHEN status = 'converted' THEN session_id
                                      ELSE ?2 END,
                    done_at = CASE WHEN status = 'converted' THEN done_at
                                   ELSE strftime('%Y-%m-%dT%H:%M:%SZ','now') END
              WHERE id = ?3 AND status <> 'restored'",
            params![
                note.map(str::trim).filter(|n| !n.is_empty()),
                self.actor().session_id,
                id
            ],
        )?;
        if changed == 0 {
            return Err(already());
        }
        // Before the file moves: a failure here leaves the worktree as it
        // is, and one after it undoes this too.
        let heir = if was == "pending" {
            hand_over(&tx, id)?
        } else {
            None
        };
        let copy = archive_root.join(&f.archive_path);
        let written = match write_back(into, &f.path, &copy, &f.sha256) {
            Ok(Back::Written(w)) => Some(w),
            Ok(Back::Found) => None,
            Err(NotBack::There) => {
                return Err(Error::invalid(format!(
                    "md #{id}: {} exists again{said}; not overwritten",
                    f.path
                )));
            }
            Err(NotBack::Cannot(why)) => {
                return Err(Error::invalid(format!(
                    "md #{id}: cannot put {} back{said} ({why}); still archived",
                    f.path
                )));
            }
        };
        let found = if written.is_none() {
            " (it was there already, as archived)"
        } else {
            ""
        };
        if let Err(e) = tx.commit() {
            let left = written.map(Written::undo).unwrap_or_default();
            if left.is_empty() {
                return Err(e.into());
            }
            return Err(Error::invalid(format!(
                "md #{id}: {e}{left}; still archived"
            )));
        }
        let heir = heir
            .map(|(h, path)| {
                format!("; md #{h} {path}, archived as its duplicate, is now the copy to convert")
            })
            .unwrap_or_default();
        Ok(format!("{}{said}{found}{heir}", f.path))
    }

    /// For the start of a session: the archived files still to convert,
    /// in the order they are converted (#136), in one line, or `None`.
    pub fn md_pending_line(&self) -> Result<Option<String>> {
        let pending = self.md_files(Some("pending"))?;
        if pending.is_empty() {
            return Ok(None);
        }
        let q = queue(&pending);
        const LISTED: usize = 6;
        let mut names: Vec<String> = q
            .iter()
            .take(LISTED)
            .map(|f| {
                let parts = match f.parts {
                    // Archived by an older version (#354).
                    0 => "empty".to_owned(),
                    1 => "1 part".to_owned(),
                    n => format!("{n} parts"),
                };
                format!("md #{} {} ({parts}{})", f.id, f.path, held(f))
            })
            .collect();
        if q.len() > LISTED {
            names.push(format!("{} more", q.len() - LISTED));
        }
        let unskimmed = q
            .iter()
            .filter(|f| !is_agent_file(&f.path) && f.category.is_none())
            .count();
        let unskimmed = if unskimmed == 0 {
            String::new()
        } else {
            format!(" {unskimmed} not classified yet.")
        };
        let step = Stage::now(&pending).map_or_else(String::new, |s| format!(" {}", s.line()));
        let memory = match q.iter().filter(|f| f.is_memory()).count() {
            0 => String::new(),
            n => format!(" ({n} copied from Claude Code's auto memory)"),
        };
        Ok(Some(format!(
            "{} markdown file(s) archived from the worktree{memory} wait to be converted into the \
             database: {}.{unskimmed}{step} Start with `md_read` without an id: the inventory and \
             the order (AGENTS.md and CLAUDE.md first, then a subagent classifies the rest); \
             then read each file with `md_read` (id and part) and close it with `md_done`. \
             The inventory also lists the tracked files that cite or read them: fix those \
             before committing the removal.\n",
            q.len(),
            names.join(", ")
        )))
    }
}

/// What `nomd verify` finds between `md_files` and the archive (#415).
#[derive(Debug, Default)]
pub(crate) struct ArchiveCheck {
    /// Rows whose copy is not in the archive: `md #3 notes.md`.
    pub missing: Vec<String>,
    /// Rows whose copy cannot be read or no longer matches its checksum.
    pub changed: Vec<String>,
    /// Files of the archive no row points to, relative to it.
    pub unrecorded: Vec<String>,
}

impl Store {
    /// Compares the rows of `md_files` with the archive at `archive_root`
    /// (#415): a row whose copy is gone or changed, and a file no row
    /// points to, which nothing else would find. Only the folders of the
    /// archive's layout are looked into (`<first 12 of a SHA-256>/`).
    pub(crate) fn md_archive_check(&self, archive_root: &Path) -> Result<ArchiveCheck> {
        let mut out = ArchiveCheck::default();
        let rows = self.md_files(None)?;
        for f in &rows {
            match std::fs::read(archive_root.join(&f.archive_path)) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    out.missing.push(format!("md #{} {}", f.id, f.path));
                }
                Err(e) => out
                    .changed
                    .push(format!("md #{} {} (cannot read it: {e})", f.id, f.path)),
                Ok(b) if sha256_hex(&b) != f.sha256 => {
                    out.changed.push(format!("md #{} {}", f.id, f.path));
                }
                Ok(_) => {}
            }
        }
        let recorded: std::collections::HashSet<&str> =
            rows.iter().map(|f| f.archive_path.as_str()).collect();
        let Ok(top) = std::fs::read_dir(archive_root) else {
            return Ok(out);
        };
        let mut dirs: Vec<PathBuf> = top
            .filter_map(|e| e.ok())
            .filter(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                name.len() == 12
                    && name.bytes().all(|c| c.is_ascii_hexdigit())
                    && e.file_type().is_ok_and(|t| t.is_dir())
            })
            .map(|e| e.path())
            .collect();
        while let Some(dir) = dirs.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.filter_map(|e| e.ok()) {
                let path = entry.path();
                // Not followed: a link here is an entry of its own.
                if entry.file_type().is_ok_and(|t| t.is_dir()) {
                    dirs.push(path);
                } else if let Ok(rel) = path.strip_prefix(archive_root) {
                    let rel = rel
                        .components()
                        .map(|c| c.as_os_str().to_string_lossy())
                        .collect::<Vec<_>>()
                        .join("/");
                    if !recorded.contains(rel.as_str()) {
                        out.unrecorded.push(rel);
                    }
                }
            }
        }
        out.unrecorded.sort();
        Ok(out)
    }
}

/// Who is converting `f`, for the lists of pending files (#422).
fn held(f: &MdFile) -> String {
    f.held_by
        .map(|s| format!(", session-{s} is converting it"))
        .unwrap_or_default()
}

/// Where a pending file stands in the order, for the inventory.
fn step_label(f: &MdFile) -> &str {
    if is_agent_file(&f.path) {
        "first"
    } else {
        f.category.as_deref().unwrap_or("not skimmed")
    }
}

/// The inventory as text, for `md_read` without an id and `nomd md ls`:
/// the pending files in the order they are converted (#136), after the step
/// the conversion is at (#705), then the others.
pub fn inventory_text(files: &[MdFile]) -> String {
    if files.is_empty() {
        return "(no markdown file archived: `nomd md scan` makes the inventory)\n".to_owned();
    }
    let mut out = String::new();
    let pending = queue(files);
    if !pending.is_empty() {
        out.push_str("to convert, in this order:\n");
    }
    if let Some(step) = Stage::now(files) {
        out.push_str(&format!("{}\n", step.line()));
    }
    for (n, f) in pending.iter().enumerate() {
        out.push_str(&format!(
            "{:>3}. md #{:<3} {:<11} {}  ({} lines, {} part(s), read {}/{}, sha256 {}{})\n",
            n + 1,
            f.id,
            step_label(f),
            f.path,
            f.lines,
            f.parts,
            f.parts_read.len(),
            f.parts,
            &f.sha256[..12],
            held(f)
        ));
        if let Some(s) = &f.summary {
            out.push_str(&format!("                     {s}\n"));
        }
    }
    let rest: Vec<&MdFile> = files.iter().filter(|f| f.status != "pending").collect();
    if !rest.is_empty() {
        if !pending.is_empty() {
            out.push('\n');
        }
        out.push_str("done:\n");
    }
    for f in rest {
        out.push_str(&format!(
            "     md #{:<3} {:<11} {}  ({} lines, {} part(s), sha256 {})",
            f.id,
            f.status,
            f.path,
            f.lines,
            f.parts,
            &f.sha256[..12]
        ));
        if let Some(n) = &f.note {
            out.push_str(&format!("  {n}"));
        }
        out.push('\n');
    }
    out
}

/// The text of the archived copy of `f`, checked against its checksum
/// ([`decode`]): without a byte order mark at its start (#275), which
/// would hide the first heading from the outline and from what the parts
/// fall under, and UTF-16 read as such (#351).
fn archived_text(archive_root: &Path, f: &MdFile) -> Result<Text> {
    let raw = std::fs::read(archive_root.join(&f.archive_path)).map_err(|e| {
        Error::invalid(format!(
            "md #{}: cannot read its archived copy {}: {e}",
            f.id, f.archive_path
        ))
    })?;
    if sha256_hex(&raw) != f.sha256 {
        return Err(Error::invalid(format!(
            "md #{}: the archived copy changed since it was archived (checksum)",
            f.id
        )));
    }
    Ok(decode(&raw))
}

/// What a part or a skim of file `id` says first when its text is not
/// the file whole (#351): only a file archived before the scan kept such
/// files where they are.
fn lost_warning(id: i64, lost: Option<&str>) -> String {
    lost.map_or_else(String::new, |why| {
        format!(
            "(warning: md #{id}: {why}. What is not text in it reads as U+FFFD or NUL here; \
             the archived copy keeps the bytes. Before converting it, tell the user: put back \
             (`nomd md restore {id}`), saved as UTF-8 and scanned again, it reads whole.)\n\n"
        )
    })
}

/// How many headings a skim lists, and about how many characters of the
/// opening it shows.
const SKIM_HEADINGS: usize = 40;
const SKIM_CHARS: usize = 1500;

/// The headings of a markdown text, as [`Fences`] reads them (none in a
/// code block), with their line numbers (1-based).
fn outline(text: &str) -> Vec<(usize, String)> {
    let mut fences = Fences::default();
    let mut heads = Vec::new();
    for (n, line) in text.lines().enumerate() {
        if fences.read(line).heading.is_some() {
            heads.push((n + 1, line.trim().to_owned()));
        }
    }
    heads
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Actor;
    use crate::process::command;
    use std::cell::RefCell;

    /// What a test runs at a step of [`write_back`] or of the archive, by
    /// the step's name.
    type Hooks = HashMap<&'static str, Box<dyn FnOnce()>>;

    thread_local! {
        /// What a test runs at a step ([`meanwhile`]).
        pub(super) static MEANWHILE: RefCell<Hooks> = RefCell::new(HashMap::new());
    }

    fn at_step(step: &'static str, hook: impl FnOnce() + 'static) {
        MEANWHILE.with(|m| m.borrow_mut().insert(step, Box::new(hook)));
    }

    fn git(dir: &Path, args: &[&str]) {
        let out = git::git().args(args).current_dir(dir).output().unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// A link at `link` to the folder `target`: a symbolic link, or on
    /// Windows a junction, which needs no privilege (`mklink /J`).
    fn folder_link(target: &Path, link: &Path) {
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, link).unwrap();
        #[cfg(windows)]
        {
            let out = command("cmd")
                .arg("/C")
                .arg("mklink")
                .arg("/J")
                .arg(link)
                .arg(target)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "mklink /J: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        assert!(is_symlink(link), "{} is a link", link.display());
    }

    /// Takes away the link [`folder_link`] made, not what it points to.
    fn unlink(link: &Path) {
        #[cfg(windows)]
        std::fs::remove_dir(link).unwrap();
        #[cfg(not(windows))]
        std::fs::remove_file(link).unwrap();
    }

    /// The folder at `dir`, held, as [`home`] gives it.
    fn held(dir: &Path) -> Root {
        Root::open(dir).unwrap()
    }

    fn empty(dir: &Path) -> bool {
        dir.read_dir().unwrap().next().is_none()
    }

    /// The file a put back made in `dir` under a fresh name, before it got
    /// its own ([`folder::Folder::create`]).
    fn fresh_in(dir: &Path) -> PathBuf {
        dir.read_dir()
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| {
                p.file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with(".nomd-put-back-"))
            })
            .expect("the file made under a fresh name")
    }

    /// `docs` in `root` made a link to `to`, the folder kept aside.
    #[cfg(unix)]
    fn swap(root: &Path, to: &Path) {
        std::fs::rename(root.join("docs"), root.join("docs-kept")).unwrap();
        folder_link(to, &root.join("docs"));
    }

    /// `docs` in `root` the folder again ([`swap`]).
    #[cfg(unix)]
    fn swap_back(root: &Path) {
        unlink(&root.join("docs"));
        std::fs::rename(root.join("docs-kept"), root.join("docs")).unwrap();
    }

    /// #421, from its reviews: while a file goes back, another process may
    /// give it another name (a hard link) elsewhere, or, on Unix, move a
    /// folder on its way out of the worktree or make it a link, before
    /// anything is written in it, while it is written, or once it has its
    /// name. The file goes in by the folders held open ([`Way`]), never by
    /// a path again, and is checked after each step: it is emptied and
    /// taken back, by the folder held, wherever that went, the put back is
    /// refused, and the row stays as it was; the copy is left nowhere out
    /// of place, and another name given to it holds an empty file. On
    /// Windows the folders and the file cannot move, nor the file be read,
    /// while the put back holds them. Left alone, it goes back.
    #[test]
    fn a_folder_moved_or_made_a_link_while_the_file_goes_back_leaves_nothing_out_of_place() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        std::fs::create_dir_all(root.join("docs")).unwrap();
        git(&root, &["init", "-q"]);
        std::fs::write(root.join("docs").join("notas.md"), "# Notas\n").unwrap();
        let mut s = Store::open_in_memory(Actor::default()).unwrap();
        let archive_dir = root.join(".git").join("nomd").join("archive");
        let found = scan(&s, &root, &[]).unwrap();
        let id = archive(&mut s, &root, &archive_dir, &found).unwrap()[0].id;
        // Beside the worktree, on its file system: a folder moved there
        // carries what is in it.
        let outside = dir.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        let docs = root.join("docs");

        let refused = |s: &mut Store, why: &str, done: &str| {
            let err = s
                .md_restore(&root, &archive_dir, id, None)
                .unwrap_err()
                .to_string();
            assert!(
                err.contains(why) && err.contains(done) && err.contains("still archived"),
                "{err}"
            );
            assert_eq!(s.md_file(id).unwrap().status, "pending");
            assert!(!docs.join("notas.md").exists());
        };

        // Another name given to the file before anything is written in it:
        // emptied, and nothing was written.
        let early = outside.join("early.md");
        let (d, e) = (docs.clone(), early.clone());
        at_step("made", move || {
            std::fs::hard_link(fresh_in(&d), &e).unwrap();
        });
        refused(
            &mut s,
            "another name (a hard link) was given to the file made for it",
            "nothing was written in the file made for it; another name (a hard link)",
        );
        assert_eq!(std::fs::read(&early).unwrap(), b"");
        std::fs::remove_file(&early).unwrap();

        // The same once it has its own: emptied.
        let linked = outside.join("linked.md");
        let (d, l) = (docs.clone(), linked.clone());
        at_step("named", move || {
            std::fs::hard_link(d.join("notas.md"), &l).unwrap();
        });
        refused(
            &mut s,
            "another name (a hard link) was given to the file made for it",
            "is left, emptied",
        );
        assert_eq!(std::fs::read(&linked).unwrap(), b"");
        std::fs::remove_file(&linked).unwrap();
        assert!(empty(&docs) && empty(&outside));

        #[cfg(unix)]
        {
            // Made a link after it was looked at: the file is made in the
            // folder held, now aside, and taken back from there.
            let (r, to) = (root.clone(), outside.clone());
            at_step("walked", move || swap(&r, &to));
            refused(
                &mut s,
                "a folder on its way changed while it was put back",
                "nothing was written in the file made for it, which is taken back",
            );
            assert!(empty(&outside) && empty(&root.join("docs-kept")));
            swap_back(&root);

            // Moved out of the worktree while the copy is written: taken
            // back from where it went.
            let moved = dir.path().join("moved");
            let (d, m) = (docs.clone(), moved.clone());
            at_step("written", move || std::fs::rename(&d, &m).unwrap());
            refused(
                &mut s,
                "a folder on its way changed while it was put back",
                "the file made for it is emptied and taken back",
            );
            assert!(empty(&moved));
            std::fs::rename(&moved, &docs).unwrap();
        }

        // On Windows, held: the folder does not move, and nobody opens the
        // file, to read it or move it, before or after it has its name.
        #[cfg(windows)]
        {
            let d = docs.clone();
            at_step("walked", move || {
                assert!(std::fs::rename(&d, d.with_file_name("docs-kept")).is_err());
            });
            let d = docs.clone();
            at_step("made", move || {
                let fresh = fresh_in(&d);
                assert!(std::fs::read(&fresh).is_err());
                assert!(std::fs::rename(&fresh, d.join("other.md")).is_err());
            });
            let d = docs.clone();
            at_step("written", move || {
                assert!(std::fs::rename(&d, d.with_file_name("docs-kept")).is_err());
            });
            let d = docs.clone();
            at_step("named", move || {
                assert!(std::fs::read(d.join("notas.md")).is_err());
                assert!(std::fs::rename(&d, d.with_file_name("docs-kept")).is_err());
            });
        }

        // Left alone (on Windows, as it was held), it goes back.
        assert_eq!(
            s.md_restore(&root, &archive_dir, id, None).unwrap(),
            "docs/notas.md"
        );
        assert!(MEANWHILE.with(|m| m.borrow().is_empty()));
        assert_eq!(
            std::fs::read_to_string(docs.join("notas.md")).unwrap(),
            "# Notas\n"
        );
        assert_eq!(s.md_file(id).unwrap().status, "restored");
        assert!(empty(&outside));
        let names: Vec<_> = docs
            .read_dir()
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["notas.md"], "no file left under a fresh name");
    }

    /// `path` with `-kept` after its name: where [`aside`] keeps it.
    fn kept(path: &Path) -> PathBuf {
        let mut name = path.file_name().unwrap().to_os_string();
        name.push("-kept");
        path.with_file_name(name)
    }

    /// The folder at `path` moved aside ([`kept`]), and a link to `to` put
    /// where it was.
    #[cfg(unix)]
    fn aside(path: &Path, to: &Path) {
        std::fs::rename(path, kept(path)).unwrap();
        folder_link(to, path);
    }

    /// The folder [`aside`] moved back in its place.
    #[cfg(unix)]
    fn back(path: &Path) {
        unlink(path);
        std::fs::rename(kept(path), path).unwrap();
    }

    /// The files under `dir`, at any depth, but `.git`; links not followed.
    fn files_under(dir: &Path) -> Vec<PathBuf> {
        let mut files = Vec::new();
        for e in dir.read_dir().unwrap() {
            let e = e.unwrap();
            if e.file_name() == ".git" {
                continue;
            }
            if e.file_type().unwrap().is_dir() {
                files.extend(files_under(&e.path()));
            } else {
                files.push(e.path());
            }
        }
        files
    }

    /// #421, from its 4th review: the worktree's folder a file goes into is
    /// held from the moment it is taken for that worktree ([`home`]), read
    /// by the folder held while git's record of it is checked, and written
    /// in, never opened by its path again; before the copy goes in, after
    /// the last byte, and once the file has its name, its path must still
    /// lead to it, for a file at its root too. On Unix, where it can move:
    /// moved away, or made a link to another tree, or a folder above it
    /// made one, at any of those steps, and the put back is refused, what
    /// was made is taken back from the folder held, wherever it went,
    /// nothing is written in the other tree, and the row stays as it was;
    /// between being held and being checked, whether it is still the
    /// worktree cannot be told. The same for the worktree asking, when the
    /// file goes there. On Windows, held, neither it nor a folder above it
    /// moves. Left alone, the files go back.
    #[test]
    fn the_worktree_moved_or_made_a_link_while_a_file_goes_back_leaves_nothing_out_of_place() {
        let dir = tempfile::tempdir().unwrap();
        let main = dir.path().join("repo");
        std::fs::create_dir(&main).unwrap();
        git(&main, &["init", "-q", "-b", "main"]);
        git(
            &main,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.invalid",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "start",
            ],
        );
        let trees = dir.path().join("trees");
        let feat = trees.join("feat");
        git(
            &main,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "feat",
                feat.to_str().unwrap(),
            ],
        );
        std::fs::write(feat.join("notes.md"), "# Notes\n").unwrap();
        std::fs::create_dir(feat.join("docs")).unwrap();
        std::fs::write(feat.join("docs").join("notas.md"), "# Notas\n").unwrap();
        std::fs::write(main.join("top.md"), "# Top\n").unwrap();
        let mut s = Store::open_in_memory(Actor::default()).unwrap();
        // Out of the worktrees, which move here.
        let archive_dir = dir.path().join("archive");
        let mut rows = Vec::new();
        for w in [&feat, &main] {
            let found = scan(&s, w, &[]).unwrap();
            rows.extend(archive(&mut s, w, &archive_dir, &found).unwrap());
        }
        let id = |p: &str| rows.iter().find(|r| r.path == p).unwrap().id;
        let (notes, notas, top) = (id("notes.md"), id("docs/notas.md"), id("top.md"));
        // Other trees, with the same folders, where a link would lead.
        let other = dir.path().join("other");
        std::fs::create_dir_all(other.join("docs")).unwrap();
        let elsewhere = dir.path().join("elsewhere");
        std::fs::create_dir_all(elsewhere.join("feat").join("docs")).unwrap();

        #[cfg(unix)]
        {
            let refused = |s: &mut Store, row: i64, why: &str, done: &str| {
                let err = s
                    .md_restore(&main, &archive_dir, row, None)
                    .unwrap_err()
                    .to_string();
                assert!(
                    err.contains(why) && err.contains(done) && err.contains("still archived"),
                    "{err}"
                );
                assert_eq!(s.md_file(row).unwrap().status, "pending");
                assert!(files_under(&other).is_empty() && files_under(&elsewhere).is_empty());
            };
            let moved = format!(
                "the worktree's folder at {} was moved, or something else put at its path, while \
                 it was put back",
                feat.display()
            );

            // Made a link to another tree once taken for the worktree,
            // before anything is made in it: the file is made in the folder
            // held, now aside, and taken back from there.
            let (f, o) = (feat.clone(), other.clone());
            at_step("home", move || aside(&f, &o));
            refused(
                &mut s,
                notes,
                &moved,
                "nothing was written in the file made for it, which is taken back",
            );
            assert!(files_under(&kept(&feat)).is_empty());
            back(&feat);

            // A folder above it made a link to a tree with the same names.
            let (t, e) = (trees.clone(), elsewhere.clone());
            at_step("home", move || aside(&t, &e));
            refused(
                &mut s,
                notas,
                &moved,
                "nothing was written in the file made for it, which is taken back",
            );
            assert!(files_under(&kept(&trees)).is_empty());
            back(&trees);

            // Made a link once held, before git's record of it is read:
            // what is read is the folder held, no longer at its path.
            let (f, o) = (feat.clone(), other.clone());
            at_step("held", move || aside(&f, &o));
            refused(
                &mut s,
                notes,
                "cannot tell whether",
                "its folder was moved, or something else put at its path, while it was \
                 looked at",
            );
            assert!(files_under(&kept(&feat)).is_empty());
            assert!(files_under(&main).is_empty());
            back(&feat);

            // Moved away while the copy is written, a file at its root:
            // emptied, and taken back from where it went.
            let gone = dir.path().join("gone");
            let (f, g) = (feat.clone(), gone.clone());
            at_step("written", move || std::fs::rename(&f, &g).unwrap());
            refused(
                &mut s,
                notes,
                &moved,
                "the file made for it is emptied and taken back",
            );
            assert!(files_under(&gone).is_empty());
            std::fs::rename(&gone, &feat).unwrap();

            // Moved away once the file has its name.
            let (f, g) = (feat.clone(), gone.clone());
            at_step("named", move || std::fs::rename(&f, &g).unwrap());
            refused(
                &mut s,
                notas,
                &moved,
                "the file made for it is emptied and taken back",
            );
            assert!(files_under(&gone).is_empty());
            std::fs::rename(&gone, &feat).unwrap();

            // The worktree asking, where its own file goes, made a link.
            let (m, o) = (main.clone(), other.clone());
            at_step("home", move || aside(&m, &o));
            refused(
                &mut s,
                top,
                &format!("the worktree's folder at {} was moved", main.display()),
                "nothing was written in the file made for it, which is taken back",
            );
            assert!(files_under(&kept(&main)).is_empty());
            back(&main);
        }

        // Left alone, they go back. On Windows, held: neither the worktree's
        // folder nor one above it moves, from the moment it is taken for
        // the worktree on.
        #[cfg(windows)]
        let unmoved = |dirs: &[&PathBuf]| {
            let dirs: Vec<PathBuf> = dirs.iter().map(|d| d.to_path_buf()).collect();
            move || {
                for d in &dirs {
                    assert!(
                        std::fs::rename(d, kept(d)).is_err(),
                        "{} moved",
                        d.display()
                    );
                }
            }
        };
        #[cfg(windows)]
        for step in ["held", "home", "walked", "made", "written", "named"] {
            at_step(step, unmoved(&[&feat, &trees]));
        }
        assert_eq!(
            s.md_restore(&main, &archive_dir, notes, None).unwrap(),
            format!("notes.md in {}, where it was archived from", feat.display())
        );
        #[cfg(windows)]
        for step in ["home", "named"] {
            at_step(step, unmoved(&[&main]));
        }
        assert_eq!(
            s.md_restore(&main, &archive_dir, top, None).unwrap(),
            "top.md"
        );
        assert_eq!(
            s.md_restore(&main, &archive_dir, notas, None).unwrap(),
            format!(
                "docs/notas.md in {}, where it was archived from",
                feat.display()
            )
        );
        assert!(MEANWHILE.with(|m| m.borrow().is_empty()));
        assert_eq!(
            std::fs::read_to_string(feat.join("notes.md")).unwrap(),
            "# Notes\n"
        );
        assert_eq!(
            std::fs::read_to_string(feat.join("docs").join("notas.md")).unwrap(),
            "# Notas\n"
        );
        assert_eq!(
            std::fs::read_to_string(main.join("top.md")).unwrap(),
            "# Top\n"
        );
        assert_eq!(
            files_under(&feat).len(),
            2,
            "no file left under a fresh name"
        );
        assert!(files_under(&other).is_empty() && files_under(&elsewhere).is_empty());
    }

    /// #421, from its reviews: a put back taken back takes only what it
    /// made, by what it is, not by its name: the file (emptied first) and
    /// the folders made for it, a folder only while empty. On Unix, where
    /// another process can move them meanwhile, another file in the place
    /// of the one made stays, and the one made, moved away, is left
    /// emptied, and that is said; a folder made again in the place of one
    /// made stays. On Windows they cannot move while held. The archived
    /// copy at the path already, a file of its own, is found; anything else
    /// there, a hard link to the copy in the archive included, is not
    /// overwritten.
    #[test]
    fn taking_a_put_back_back_leaves_what_it_did_not_make() {
        let dir = tempfile::tempdir().unwrap();
        let into = dir.path().join("w");
        std::fs::create_dir(&into).unwrap();
        let copy = dir.path().join("copy.md");
        std::fs::write(&copy, "# Notas\n").unwrap();
        let sha = sha256_hex(b"# Notas\n");
        let put = || match write_back(held(&into), "a/b/n.md", &copy, &sha) {
            Ok(Back::Written(w)) => w,
            Err(NotBack::Cannot(why)) => panic!("not written: {why}"),
            _ => panic!("not written"),
        };
        let file = into.join("a").join("b").join("n.md");

        // Taken back whole.
        let w = put();
        assert_eq!(w.way.steps.iter().filter(|s| s.made).count(), 2);
        assert!(file.is_file());
        assert_eq!(w.undo(), "");
        assert!(!into.join("a").exists());

        #[cfg(unix)]
        {
            // Another file where the one made was: it stays, and the one
            // made, moved away, is emptied.
            let w = put();
            let moved = dir.path().join("moved.md");
            std::fs::rename(&file, &moved).unwrap();
            std::fs::write(&file, "# Another\n").unwrap();
            let left = w.undo();
            assert!(
                left.starts_with("; the file made at ")
                    && left
                        .contains("was moved away meanwhile, and is left where it went, emptied")
                    && left.ends_with("the one there now is left as it is"),
                "{left}"
            );
            assert_eq!(std::fs::read_to_string(&file).unwrap(), "# Another\n");
            assert_eq!(std::fs::read(&moved).unwrap(), b"");
            std::fs::remove_dir_all(into.join("a")).unwrap();

            // A folder made again in the place of one made, which was
            // deleted: the new one stays, and nothing is said of the old.
            let w = put();
            std::fs::rename(&file, dir.path().join("moved-too.md")).unwrap();
            std::fs::create_dir(into.join("a").join("c")).unwrap();
            std::fs::remove_dir(into.join("a").join("b")).unwrap();
            std::fs::rename(into.join("a").join("c"), into.join("a").join("b")).unwrap();
            let left = w.undo();
            assert!(
                left.contains("moved-too") || left.contains("moved away"),
                "{left}"
            );
            assert!(into.join("a").join("b").is_dir());
            std::fs::remove_dir_all(into.join("a")).unwrap();
        }

        #[cfg(windows)]
        {
            // Held: neither the file nor a folder made moves.
            let w = put();
            assert!(std::fs::rename(&file, dir.path().join("moved.md")).is_err());
            assert!(std::fs::rename(into.join("a").join("b"), into.join("a").join("c")).is_err());
            assert!(std::fs::remove_dir_all(into.join("a")).is_err());
            assert_eq!(w.undo(), "");
            assert!(!into.join("a").exists());
        }

        // The archived copy there already, a file of its own: found, and
        // nothing written; anything else there: not overwritten.
        std::fs::create_dir_all(into.join("a").join("b")).unwrap();
        std::fs::write(&file, "# Notas\n").unwrap();
        assert!(matches!(
            write_back(held(&into), "a/b/n.md", &copy, &sha),
            Ok(Back::Found)
        ));
        std::fs::write(&file, "# Notas, half").unwrap();
        assert!(matches!(
            write_back(held(&into), "a/b/n.md", &copy, &sha),
            Err(NotBack::There)
        ));
        // A hard link to the copy in the archive: every edit would change
        // the archive too.
        std::fs::remove_file(&file).unwrap();
        std::fs::hard_link(&copy, &file).unwrap();
        assert!(matches!(
            write_back(held(&into), "a/b/n.md", &copy, &sha),
            Err(NotBack::There)
        ));
        assert_eq!(std::fs::read_to_string(&copy).unwrap(), "# Notas\n");
    }

    /// #421, from its review: the worktree a file came from is gone only
    /// when that is certain, and the file goes into the one asking only
    /// then; it goes back there only when the folder at its path is its
    /// checkout ([`checked_out`]). A folder that cannot be read (closed to
    /// this user), a record git would prune with a folder made again where
    /// it was, a record kept (locked or not) with a folder there that is
    /// not its checkout, or with nothing there, a link where the folder
    /// was: it cannot be told, and the file stays archived.
    #[test]
    fn a_worktree_is_gone_only_when_that_is_certain() {
        let dir = tempfile::tempdir().unwrap();
        let folder = || Entry::Folder(held(dir.path()));
        let w = |prunable: bool, locked: bool| git::Worktree {
            path: "/r/feat".into(),
            branch: None,
            prunable,
            locked,
        };
        let closed = || Entry::Unreadable(std::io::ErrorKind::PermissionDenied.into());
        assert_eq!(
            listed(Some(&w(false, false)), &folder(), true),
            Origin::Here
        );
        assert_eq!(listed(Some(&w(false, true)), &folder(), true), Origin::Here);
        assert_eq!(listed(None, &folder(), false), Origin::Gone);
        assert_eq!(listed(None, &Entry::Missing, false), Origin::Gone);
        assert_eq!(listed(None, &Entry::NoFolder, false), Origin::Gone);
        assert_eq!(
            listed(Some(&w(true, false)), &Entry::Missing, false),
            Origin::Gone
        );
        for (record, entry, why) in [
            (Some(w(false, false)), closed(), "its folder cannot be read"),
            (None, closed(), "its folder cannot be read"),
            (Some(w(true, false)), folder(), "git would prune it"),
            (Some(w(false, true)), Entry::Missing, "keeps it (locked)"),
            (
                Some(w(false, true)),
                folder(),
                "keeps it (locked), and the folder",
            ),
            (Some(w(false, false)), folder(), "is not its checkout"),
            (Some(w(false, false)), Entry::NoFolder, "a link"),
        ] {
            match listed(record.as_ref(), &entry, false) {
                Origin::Unknown(said) => assert!(said.contains(why), "{said}"),
                other => panic!("{record:?}: {other:?}"),
            }
        }
        assert_eq!(outside_git(&folder()), Origin::Here);
        assert_eq!(outside_git(&Entry::Missing), Origin::Gone);
        assert!(matches!(outside_git(&closed()), Origin::Unknown(_)));
        assert!(matches!(outside_git(&Entry::NoFolder), Origin::Unknown(_)));
    }

    /// #421, from its review: a folder is a worktree's checkout only when
    /// what git reads in it leads to the repository's record of that
    /// worktree, and back: not a folder made again where it was, not one
    /// with a `.git` pointing at the repository (which gives any folder
    /// its toplevel and common dir), not a copy of another worktree's
    /// `.git`, nor a link or a hard link to it.
    #[test]
    fn a_folder_is_a_worktree_only_as_its_checkout() {
        let dir = tempfile::tempdir().unwrap();
        let main = dir.path().join("repo");
        std::fs::create_dir(&main).unwrap();
        git(&main, &["init", "-q", "-b", "main"]);
        git(
            &main,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.invalid",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "start",
            ],
        );
        let feat = dir.path().join("feat");
        git(
            &main,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "feat",
                feat.to_str().unwrap(),
            ],
        );
        let common = git::common_dir(&main).unwrap();
        assert!(checked_out(&held(&main), &common, true));
        assert!(checked_out(&held(&feat), &common, false));
        // Each record its own: the main one is no linked worktree's.
        assert!(!checked_out(&held(&main), &common, false));
        assert!(!checked_out(&held(&feat), &common, true));

        // A `.git` pointing at the repository.
        let other = dir.path().join("other");
        std::fs::create_dir(&other).unwrap();
        std::fs::write(
            other.join(".git"),
            format!("gitdir: {}\n", main.join(".git").display()),
        )
        .unwrap();
        assert!(!checked_out(&held(&other), &common, false));
        // A copy of feat's `.git`: its record points back at feat.
        std::fs::copy(feat.join(".git"), other.join(".git")).unwrap();
        assert!(!checked_out(&held(&other), &common, false));

        // Another worktree, registered, whose `.git` leads to feat's record
        // (#421, from its 5th review): a hard link to feat's `.git`, or a
        // symbolic link to it (on Windows where this machine makes one).
        // feat's record names back feat's `.git`, the file this one leads
        // to, but not this one.
        let bee = dir.path().join("bee");
        git(
            &main,
            &["worktree", "add", "-q", "-b", "bee", bee.to_str().unwrap()],
        );
        let (dotgit, own) = (bee.join(".git"), std::fs::read(bee.join(".git")).unwrap());
        assert!(checked_out(&held(&bee), &common, false));
        std::fs::remove_file(&dotgit).unwrap();
        std::fs::hard_link(feat.join(".git"), &dotgit).unwrap();
        assert!(!checked_out(&held(&bee), &common, false), "a hard link");
        std::fs::remove_file(&dotgit).unwrap();
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(feat.join(".git"), &dotgit).map(|()| true);
        #[cfg(windows)]
        let linked = match std::os::windows::fs::symlink_file(feat.join(".git"), &dotgit) {
            Err(e) if e.raw_os_error() == Some(1314) => Ok(false),
            made => made.map(|()| true),
        };
        if linked.unwrap() {
            assert!(!checked_out(&held(&bee), &common, false), "a symbolic link");
            std::fs::remove_file(&dotgit).unwrap();
        }
        // On Unix a symbolic link to a FIFO: not opened, not waited on.
        #[cfg(unix)]
        {
            let fifo = dir.path().join("fifo");
            let out = command("mkfifo").arg(&fifo).output().unwrap();
            assert!(out.status.success(), "mkfifo: {out:?}");
            std::os::unix::fs::symlink(&fifo, &dotgit).unwrap();
            assert!(!checked_out(&held(&bee), &common, false), "a FIFO");
            std::fs::remove_file(&dotgit).unwrap();
        }
        std::fs::write(&dotgit, own).unwrap();
        assert!(checked_out(&held(&bee), &common, false));

        // A `.git` that is a link, which git follows (#421, from its 4th
        // review): to the repository's folder (on Windows a junction), or
        // on Unix, for a linked worktree, to its `.git` file kept
        // elsewhere.
        let sym = dir.path().join("sym");
        std::fs::create_dir(&sym).unwrap();
        git(&sym, &["init", "-q", "-b", "main"]);
        let store = dir.path().join("sym.git");
        std::fs::rename(sym.join(".git"), &store).unwrap();
        folder_link(&store, &sym.join(".git"));
        let sym_common = git::common_dir(&sym).unwrap();
        assert!(checked_out(&held(&sym), &sym_common, true));
        assert!(!checked_out(&held(&sym), &sym_common, false));
        assert!(!checked_out(&held(&sym), &common, true));
        #[cfg(unix)]
        {
            let gitfile = dir.path().join("feat.gitfile");
            std::fs::rename(feat.join(".git"), &gitfile).unwrap();
            std::os::unix::fs::symlink(&gitfile, feat.join(".git")).unwrap();
            git(&feat, &["status", "--short"]);
            assert!(checked_out(&held(&feat), &common, false));
            assert!(!checked_out(&held(&feat), &common, true));
        }

        // feat's folder made again, with no checkout.
        std::fs::remove_dir_all(&feat).unwrap();
        std::fs::create_dir(&feat).unwrap();
        assert!(!checked_out(&held(&feat), &common, false));
    }

    /// #421, from its review: two folders are the same as the file system
    /// says, by which one each name leads to: on a volume that tells case
    /// apart, `repo` and `Repo` are two; on one that does not, one. Names
    /// that lead nowhere compare as names.
    #[test]
    fn the_same_folder_is_what_the_file_system_says() {
        let dir = tempfile::tempdir().unwrap();
        let lower = dir.path().join("repo");
        let upper = dir.path().join("Repo");
        std::fs::create_dir(&lower).unwrap();
        let two = std::fs::create_dir(&upper).is_ok();
        assert_eq!(same_dir(&lower, &upper), !two);
        assert!(same_dir(&lower, &lower.join("..").join("repo")));
        assert!(!same_dir(&lower, &dir.path().join("gone")));
        assert!(same_dir(
            &dir.path().join("gone").join("feat"),
            &dir.path().join("gone").join("feat")
        ));
        assert!(!same_dir(
            &dir.path().join("gone").join("feat"),
            &dir.path().join("gone").join("main")
        ));
    }

    /// #421, from its review: two put backs at once. They reach one file
    /// now from any worktree: the same row asked from two, or two rows of
    /// one path. The status is read again under the database's lock and
    /// the file is created new: the one that goes second is refused, and
    /// what the first wrote stays. Here the first holds the lock while the
    /// second, already past its first look at the row, waits for it: told
    /// by the busy handler of its connection, which SQLite calls only once
    /// it asks for the lock, not by a time to wait.
    #[test]
    fn two_put_backs_at_once_never_write_over_each_other() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::{Duration, Instant};
        let dir = tempfile::tempdir().unwrap();
        let main = dir.path().join("repo");
        std::fs::create_dir_all(&main).unwrap();
        git(&main, &["init", "-q", "-b", "main"]);
        git(
            &main,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.invalid",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "start",
            ],
        );
        let feat = dir.path().join("feat");
        git(
            &main,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "feat",
                feat.to_str().unwrap(),
            ],
        );
        let db = dir.path().join("db").join("state.db");
        std::fs::create_dir_all(db.parent().unwrap()).unwrap();
        let mut s = Store::open(&db, Actor::default()).unwrap();
        let archive_dir = s.md_archive_dir().unwrap();
        std::fs::write(main.join("same.md"), "# Same\n").unwrap();
        let mut rows = Vec::new();
        for text in ["# Notes, first\n", "# Notes, second\n"] {
            std::fs::write(main.join("notes.md"), text).unwrap();
            let found = scan(&s, &main, &[]).unwrap();
            rows.extend(archive(&mut s, &main, &archive_dir, &found).unwrap());
        }
        let id = |p: &str, text: &str| {
            let sha = sha256_hex(text.as_bytes());
            rows.iter()
                .find(|r| r.path == p && r.sha256 == sha)
                .unwrap()
                .id
        };
        let same = id("same.md", "# Same\n");
        let first = id("notes.md", "# Notes, first\n");
        let second = id("notes.md", "# Notes, second\n");
        drop(s);

        // `row` put back from feat, while another put back holds the lock
        // and does `other` (the same row, or another of the same path),
        // writing `text` at `path` in the repository.
        let race = |row: i64, other: i64, path: &str, text: &str| -> String {
            let holder = rusqlite::Connection::open(&db).unwrap();
            holder.execute_batch("BEGIN IMMEDIATE").unwrap();
            let mut s = Store::open(&db, Actor::default()).unwrap();
            let waits = Arc::new(AtomicBool::new(false));
            let told = Arc::clone(&waits);
            s.connection_mut()
                .busy_handler(Some(move |tries: i32| {
                    told.store(true, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(5));
                    tries < 2000
                }))
                .unwrap();
            let (feat, archive_dir) = (feat.clone(), archive_dir.clone());
            let asking = std::thread::spawn(move || {
                s.md_restore(&feat, &archive_dir, row, None)
                    .map_err(|e| e.to_string())
            });
            // Past its first look at the row, waiting for the lock.
            let since = Instant::now();
            while !waits.load(Ordering::SeqCst) {
                if asking.is_finished() {
                    panic!("it did not wait for the lock: {:?}", asking.join());
                }
                assert!(since.elapsed() < Duration::from_secs(60), "never waited");
                std::thread::sleep(Duration::from_millis(1));
            }
            holder
                .execute(
                    "UPDATE md_files SET status = 'restored' WHERE id = ?1",
                    [other],
                )
                .unwrap();
            std::fs::write(main.join(path), text).unwrap();
            holder.execute_batch("COMMIT").unwrap();
            asking.join().unwrap().unwrap_err()
        };

        let err = race(same, same, "same.md", "# Same, by the first\n");
        assert!(err.contains("was already put back"), "{err}");
        assert_eq!(
            std::fs::read_to_string(main.join("same.md")).unwrap(),
            "# Same, by the first\n"
        );
        assert!(!feat.join("same.md").exists());

        let err = race(first, second, "notes.md", "# Notes, second\n");
        assert!(
            err.contains("notes.md exists again in ") && err.contains("not overwritten"),
            "{err}"
        );
        assert_eq!(
            std::fs::read_to_string(main.join("notes.md")).unwrap(),
            "# Notes, second\n"
        );
        let s = Store::open(&db, Actor::default()).unwrap();
        assert_eq!(s.md_file(first).unwrap().status, "pending");
    }

    /// A store on a database file in `dir`, and its archive.
    fn store_in(dir: &Path) -> (PathBuf, Store, PathBuf) {
        let db = dir.join("db").join("state.db");
        std::fs::create_dir_all(db.parent().unwrap()).unwrap();
        let s = Store::open(&db, Actor::default()).unwrap();
        let archive_dir = s.md_archive_dir().unwrap();
        (db, s, archive_dir)
    }

    /// #474: the scan records a file, then takes it out of the worktree. A
    /// put back of its row in between, by another process, finds the file
    /// still there, as archived, and takes it as put back: the scan, which
    /// takes the file out under the database's lock with the row read
    /// again, leaves it where it is, put back. A put back that comes while
    /// the scan holds that lock waits for it (told by the busy handler of
    /// its connection, as in the race of two put backs), and then writes
    /// the file again.
    #[test]
    fn a_file_put_back_while_it_is_archived_stays_put_back() {
        use std::rc::Rc;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::{Duration, Instant};
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        std::fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-q"]);
        let (db, mut s, archive_dir) = store_in(dir.path());

        // Between its row and taking it out.
        std::fs::write(root.join("notes.md"), "# Notes\n").unwrap();
        let found = scan(&s, &root, &[]).unwrap();
        let said = Rc::new(RefCell::new(String::new()));
        {
            let (db, root, archive_dir) = (db.clone(), root.clone(), archive_dir.clone());
            let said = Rc::clone(&said);
            at_step("recorded", move || {
                let mut other = Store::open(&db, Actor::default()).unwrap();
                let id = other.md_files(None).unwrap()[0].id;
                *said.borrow_mut() = other.md_restore(&root, &archive_dir, id, None).unwrap();
            });
        }
        let rows = archive(&mut s, &root, &archive_dir, &found).unwrap();
        assert!(MEANWHILE.with(|m| m.borrow().is_empty()));
        assert_eq!(
            *said.borrow(),
            "notes.md (it was there already, as archived)"
        );
        assert_eq!(rows[0].status, "restored");
        assert_eq!(
            std::fs::read_to_string(root.join("notes.md")).unwrap(),
            "# Notes\n"
        );
        assert!(s.md_pending_line().unwrap().is_none());
        let again = scan(&s, &root, &[]).unwrap();
        assert!(matches!(&again[0].action, Action::Keep(why) if why.contains("put back")));

        // While the scan takes it out, holding the lock.
        std::fs::write(root.join("todo.md"), "# Todo\n").unwrap();
        let found = scan(&s, &root, &[]).unwrap();
        type Asking = std::thread::JoinHandle<std::result::Result<String, String>>;
        let asking: Rc<RefCell<Option<Asking>>> = Rc::new(RefCell::new(None));
        {
            let (db, root, archive_dir) = (db.clone(), root.clone(), archive_dir.clone());
            let asking = Rc::clone(&asking);
            at_step("taking", move || {
                let mut other = Store::open(&db, Actor::default()).unwrap();
                let id = other.md_files(Some("pending")).unwrap()[0].id;
                let waits = Arc::new(AtomicBool::new(false));
                let told = Arc::clone(&waits);
                other
                    .connection_mut()
                    .busy_handler(Some(move |tries: i32| {
                        told.store(true, Ordering::SeqCst);
                        std::thread::sleep(Duration::from_millis(5));
                        tries < 2000
                    }))
                    .unwrap();
                let thread = std::thread::spawn(move || {
                    other
                        .md_restore(&root, &archive_dir, id, None)
                        .map_err(|e| e.to_string())
                });
                let since = Instant::now();
                while !waits.load(Ordering::SeqCst) {
                    if thread.is_finished() {
                        panic!("it did not wait for the lock: {:?}", thread.join());
                    }
                    assert!(since.elapsed() < Duration::from_secs(60), "never waited");
                    std::thread::sleep(Duration::from_millis(1));
                }
                *asking.borrow_mut() = Some(thread);
            });
        }
        let rows = archive(&mut s, &root, &archive_dir, &found).unwrap();
        let thread = asking.borrow_mut().take().expect("the hook ran");
        assert_eq!(thread.join().unwrap().unwrap(), "todo.md");
        assert_eq!(s.md_file(rows[0].id).unwrap().status, "restored");
        assert_eq!(
            std::fs::read_to_string(root.join("todo.md")).unwrap(),
            "# Todo\n"
        );
    }

    /// #643: the file leaves by the folders held, not by its path: with a
    /// folder of the path made a link to one outside after the scan read
    /// it, the file there with the same content stays, and so does the one
    /// of the worktree, with nothing recorded. One saved over (a new file
    /// renamed to its name) once the old was read and checked stays too;
    /// on Windows nobody can save over it then, and the old one leaves.
    #[test]
    fn a_file_swapped_as_it_leaves_the_worktree_is_not_taken_away() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        let docs = root.join("docs");
        std::fs::create_dir_all(&docs).unwrap();
        git(&root, &["init", "-q"]);
        let (_, mut s, archive_dir) = store_in(dir.path());
        let outside = dir.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        for d in [&docs, &outside] {
            std::fs::write(d.join("notes.md"), "# Notes\n").unwrap();
        }
        let found = scan(&s, &root, &[]).unwrap();

        let kept = root.join("docs-kept");
        {
            let (docs, kept, outside) = (docs.clone(), kept.clone(), outside.clone());
            at_step("taking", move || {
                std::fs::rename(&docs, &kept).unwrap();
                folder_link(&outside, &docs);
            });
        }
        let err = archive(&mut s, &root, &archive_dir, &found)
            .unwrap_err()
            .to_string();
        assert!(MEANWHILE.with(|m| m.borrow().is_empty()));
        assert!(err.contains("docs in its path is now a link"), "{err}");
        assert!(outside.join("notes.md").is_file(), "not the worktree's");
        assert!(kept.join("notes.md").is_file());
        assert!(s.md_files(None).unwrap().is_empty());
        unlink(&docs);
        std::fs::rename(&kept, &docs).unwrap();

        // Saved over between the check and the removal.
        let saved = std::rc::Rc::new(RefCell::new(false));
        {
            let (docs, saved) = (docs.clone(), std::rc::Rc::clone(&saved));
            at_step("checked", move || {
                let new = docs.join("notes.tmp");
                std::fs::write(&new, "# New\n").unwrap();
                *saved.borrow_mut() = std::fs::rename(&new, docs.join("notes.md")).is_ok();
            });
        }
        let archived = archive(&mut s, &root, &archive_dir, &found);
        assert!(MEANWHILE.with(|m| m.borrow().is_empty()));
        assert_eq!(*saved.borrow(), cfg!(unix));
        if cfg!(unix) {
            let err = archived.unwrap_err().to_string();
            assert!(err.contains("it changed while it was archived"), "{err}");
            assert_eq!(
                std::fs::read_to_string(docs.join("notes.md")).unwrap(),
                "# New\n"
            );
            assert!(s.md_files(None).unwrap().is_empty());
        } else {
            assert_eq!(archived.unwrap().len(), 1);
            assert!(!docs.join("notes.md").exists());
        }
    }

    /// #732: `md_done` reads the row and writes it in one transaction. A put
    /// back of the file by another process, come between the two, waits for
    /// it (told by the busy handler of its connection), and then puts back a
    /// converted file: the row ends restored, with what the file became.
    /// Before, the put back went first and the row then said converted, with
    /// the file back in the worktree. One put back earlier is refused.
    #[test]
    fn a_file_put_back_while_it_is_closed_ends_put_back() {
        use std::rc::Rc;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::{Duration, Instant};
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        std::fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-q"]);
        let (db, mut s, archive_dir) = store_in(dir.path());
        std::fs::write(root.join("notes.md"), "# Notes\n").unwrap();
        let found = scan(&s, &root, &[]).unwrap();
        let id = archive(&mut s, &root, &archive_dir, &found).unwrap()[0].id;

        type Asking = std::thread::JoinHandle<std::result::Result<String, String>>;
        let asking: Rc<RefCell<Option<Asking>>> = Rc::new(RefCell::new(None));
        {
            let (root, archive_dir) = (root.clone(), archive_dir.clone());
            let asking = Rc::clone(&asking);
            at_step("converting", move || {
                let mut other = Store::open(&db, Actor::default()).unwrap();
                let waits = Arc::new(AtomicBool::new(false));
                let told = Arc::clone(&waits);
                other
                    .connection_mut()
                    .busy_handler(Some(move |tries: i32| {
                        told.store(true, Ordering::SeqCst);
                        std::thread::sleep(Duration::from_millis(5));
                        tries < 2000
                    }))
                    .unwrap();
                let thread = std::thread::spawn(move || {
                    other
                        .md_restore(&root, &archive_dir, id, None)
                        .map_err(|e| e.to_string())
                });
                let since = Instant::now();
                while !waits.load(Ordering::SeqCst) {
                    if thread.is_finished() {
                        panic!("it did not wait for the lock: {:?}", thread.join());
                    }
                    assert!(since.elapsed() < Duration::from_secs(60), "never waited");
                    std::thread::sleep(Duration::from_millis(1));
                }
                *asking.borrow_mut() = Some(thread);
            });
        }
        s.md_done(id, "into items", true).unwrap();
        let thread = asking.borrow_mut().take().expect("the hook ran");
        assert_eq!(thread.join().unwrap().unwrap(), "notes.md");
        let f = s.md_file(id).unwrap();
        assert_eq!(f.status, "restored");
        assert_eq!(f.note.as_deref(), Some("into items"));
        assert_eq!(
            std::fs::read_to_string(root.join("notes.md")).unwrap(),
            "# Notes\n"
        );

        let err = s.md_done(id, "again", true).unwrap_err().to_string();
        assert!(err.contains("is already restored"), "{err}");
        assert_eq!(s.md_file(id).unwrap().status, "restored");
    }

    /// #474: two scans of one worktree record the same file before either
    /// takes it out, the second's row a duplicate of the first's, and one
    /// of the two rows is put back in between: the put back finds the file
    /// still there, as archived, and takes it as put back. Neither scan
    /// takes it out then, the one whose own row still says archived
    /// included: a file put back at its path with its content stays,
    /// whichever row was put back. That other row stays archived with its
    /// copy, to convert as it says: the first copy put back unread hands
    /// the conversion to the second (`hand_over`); with the second put
    /// back, the first is still the copy to convert.
    #[test]
    fn a_file_put_back_by_either_of_two_rows_of_its_path_stays_put_back() {
        use std::rc::Rc;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        std::fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-q"]);
        let (db, mut s, archive_dir) = store_in(dir.path());
        // Which row is put back: the first scan's (0), or the second's (1).
        for (back, text) in [(0, "# Notes\n"), (1, "# Notes, again\n")] {
            std::fs::write(root.join("notes.md"), text).unwrap();
            let found = scan(&s, &root, &[]).unwrap();
            assert_eq!(found[0].action, Action::Archive);
            let theirs: Rc<RefCell<Vec<Archived>>> = Rc::default();
            let said: Rc<RefCell<String>> = Rc::default();
            {
                let (db, root, archive_dir) = (db.clone(), root.clone(), archive_dir.clone());
                let (theirs, said) = (Rc::clone(&theirs), Rc::clone(&said));
                let sha = found[0].sha256.clone();
                // The first scan's row recorded: the second scan records the
                // file too, and before it takes it out, a row is put back.
                at_step("recorded", move || {
                    let mut other = Store::open(&db, Actor::default()).unwrap();
                    let found = scan(&other, &root, &[]).unwrap();
                    assert!(matches!(found[0].action, Action::Duplicate(_)));
                    {
                        let (db, root, archive_dir) =
                            (db.clone(), root.clone(), archive_dir.clone());
                        at_step("recorded", move || {
                            let mut third = Store::open(&db, Actor::default()).unwrap();
                            let rows: Vec<i64> = third
                                .md_files(None)
                                .unwrap()
                                .into_iter()
                                .filter(|r| r.sha256 == sha)
                                .map(|r| r.id)
                                .collect();
                            assert_eq!(rows.len(), 2);
                            *said.borrow_mut() = third
                                .md_restore(&root, &archive_dir, rows[back], None)
                                .unwrap();
                        });
                    }
                    *theirs.borrow_mut() =
                        archive_files(&mut other, &root, &archive_dir, &found).unwrap();
                });
            }
            let ours = archive_files(&mut s, &root, &archive_dir, &found).unwrap();
            assert!(MEANWHILE.with(|m| m.borrow().is_empty()));
            let theirs = theirs.borrow();
            let (first, second) = (&ours[0].row, &theirs[0].row);
            let (put, kept) = if back == 0 {
                (first.id, second.id)
            } else {
                (second.id, first.id)
            };
            assert_eq!(
                std::fs::read_to_string(root.join("notes.md"))
                    .ok()
                    .as_deref(),
                Some(text),
                "taken out of the worktree, though md #{put} was put back"
            );
            assert_eq!((ours[0].left, theirs[0].left), (Some(put), Some(put)));
            assert_eq!(second.duplicate_of.is_some(), back == 1);
            let heir = if back == 0 {
                format!(
                    "; md #{kept} notes.md, archived as its duplicate, is now the copy to convert"
                )
            } else {
                String::new()
            };
            assert_eq!(
                *said.borrow(),
                format!("notes.md (it was there already, as archived){heir}")
            );
            for (row, id) in [(first, first.id), (second, second.id)] {
                let status = if id == put { "restored" } else { "pending" };
                assert_eq!(row.status, status, "md #{id}");
                assert_eq!(s.md_file(id).unwrap().status, status, "md #{id}");
            }
            s.md_classify(kept, "other", "notes").unwrap();
            assert!(
                s.md_part(&archive_dir, kept, 1)
                    .unwrap()
                    .contains(text.trim_end())
            );
            let again = scan(&s, &root, &[]).unwrap();
            assert_eq!(
                again[0].action,
                Action::Keep(format!("put back before (md #{put})"))
            );
        }
        let check = s.md_archive_check(&archive_dir).unwrap();
        assert!(
            check.missing.is_empty() && check.changed.is_empty() && check.unrecorded.is_empty(),
            "{check:?}"
        );
    }

    /// #474: each copy goes into a folder of its own in the archive. Two
    /// worktrees with a file of the same path and content, archived at
    /// once: the second scan writes, records and takes out its own while
    /// the first is between its copy and its row; then the first one's file
    /// changes, so it deletes its row and takes its copy back. The second's
    /// copy stays: a shared one would be gone, and its row with it.
    #[test]
    fn two_scans_of_one_path_and_content_never_share_a_copy() {
        let dir = tempfile::tempdir().unwrap();
        let (one, two) = (dir.path().join("one"), dir.path().join("two"));
        for r in [&one, &two] {
            std::fs::create_dir_all(r).unwrap();
            git(r, &["init", "-q"]);
            std::fs::write(r.join("notes.md"), "# Notes\n").unwrap();
        }
        let (db, mut s, archive_dir) = store_in(dir.path());
        let found = scan(&s, &one, &[]).unwrap();
        {
            let (db, one, two, archive_dir) =
                (db.clone(), one.clone(), two.clone(), archive_dir.clone());
            at_step("copied", move || {
                let mut other = Store::open(&db, Actor::default()).unwrap();
                let found = scan(&other, &two, &[]).unwrap();
                let rows = archive(&mut other, &two, &archive_dir, &found).unwrap();
                assert_eq!(rows[0].status, "pending");
                std::fs::write(one.join("notes.md"), "# Notes, edited\n").unwrap();
            });
        }
        let err = archive(&mut s, &one, &archive_dir, &found)
            .unwrap_err()
            .to_string();
        assert!(MEANWHILE.with(|m| m.borrow().is_empty()));
        assert!(
            err.contains("notes.md: it changed while it was archived; left in place"),
            "{err}"
        );
        assert_eq!(
            std::fs::read_to_string(one.join("notes.md")).unwrap(),
            "# Notes, edited\n"
        );
        assert!(!two.join("notes.md").exists());
        let rows = s.md_files(None).unwrap();
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row.worktree.as_deref(), Some(&*two.to_string_lossy()));
        s.md_classify(row.id, "other", "notes").unwrap();
        assert!(
            s.md_part(&archive_dir, row.id, 1)
                .unwrap()
                .contains("# Notes")
        );
        let check = s.md_archive_check(&archive_dir).unwrap();
        assert!(
            check.missing.is_empty() && check.changed.is_empty() && check.unrecorded.is_empty(),
            "{check:?}"
        );
        s.md_restore(&two, &archive_dir, row.id, None).unwrap();
        assert_eq!(
            std::fs::read_to_string(two.join("notes.md")).unwrap(),
            "# Notes\n"
        );
    }
}

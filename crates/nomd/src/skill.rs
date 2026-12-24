//! The handoff skill, which the MCP server serves (#521): the user asks for
//! the handoff before a `/clear`, the one moment no hook gives the agent
//! (#73). In Claude Code it is `/nomd:handoff`, after the name the server is
//! registered under.
//!
//! It goes by the Skills extension of MCP (`io.modelcontextprotocol/skills`,
//! SEP-2640): the server lists it with its frontmatter and the digest of its
//! one file, which `resources/read` gives. So its text is always this
//! binary's, as the guide's is (#57), and it takes no file in the worktree.
//! Claude Code reads it from 2.1.331 on (2.1.332 lists it in every case); a
//! client without the extension never asks for it.
//!
//! `init --hooks` used to write it to `.claude/skills/handoff/SKILL.md`, and
//! both would show: it now takes that file out while it is as nomd wrote it
//! ([`retire_file`]).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use rmcp::model::{Skill, SkillFrontmatter, SkillResource, SkillResources, sha256_digest};

/// Where the skill is served.
pub const URI: &str = "skill://handoff/SKILL.md";

const NAME: &str = "handoff";
const DESCRIPTION: &str = "Record this session's nomd handoff now, before a /clear or a break.";

/// The body of the skill, after its frontmatter.
const BODY: &str = "\
Record this session's handoff in nomd now: the user is about to clear the
conversation (/clear) or stop, and what is not recorded is lost.

1. Call the nomd tool `record_session`: `summary` is what this session did,
   decided and left unfinished; `next_step` is the concrete next step for
   whoever continues. Include what is still open from the handoffs this
   session received: recording takes them over. Without the tool, run
   `nomd handoff --summary \"...\" --next \"...\"`.
2. Next steps that are real work also go in as tasks (`search` first: no
   duplicates).
3. Do not write a handoff file. Then tell the user, in one line, that the
   handoff is recorded and they can run /clear.
";

/// The digest of the file `init --hooks` wrote until #521, the same in every
/// version: what [`retire_file`] knows it by.
const WRITTEN: &str = "sha256:bb29e045c538d311bb4190e26b4e69457396588b9be86a62f672bfa41fbc68d8";

/// The whole `SKILL.md`.
pub fn text() -> String {
    format!(
        "---\nname: {NAME}\ndescription: {DESCRIPTION}\n\
         disable-model-invocation: true\n---\n\n{BODY}"
    )
}

/// The skill's entry: the client compares its frontmatter with the file's,
/// field by field, and the file with its digest.
pub fn entry() -> Skill {
    Skill::new(
        URI,
        SkillFrontmatter::new(NAME, DESCRIPTION).with_field("disable-model-invocation", true),
        SkillResources::Files(vec![SkillResource::from_bytes(URI, text().as_bytes())]),
    )
}

/// What became of the file an earlier `init --hooks` wrote.
pub enum Retired {
    /// It was as nomd wrote it: removed.
    Removed(PathBuf),
    /// It is not (edited, or the user's own skill): left there.
    Kept(PathBuf),
}

/// Removes the skill's file from the worktree if it is as nomd wrote it,
/// line endings aside, and its folder if nothing else is in it.
pub fn retire_file(root: &Path) -> Result<Option<Retired>> {
    let dir = root.join(".claude").join("skills").join(NAME);
    let path = dir.join("SKILL.md");
    if !path.is_file() {
        return Ok(None);
    }
    let found = std::fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
    let found = String::from_utf8_lossy(&found).replace("\r\n", "\n");
    if sha256_digest(found.as_bytes()) != WRITTEN {
        return Ok(Some(Retired::Kept(path)));
    }
    std::fs::remove_file(&path).with_context(|| format!("removing {}", path.display()))?;
    // Fails, as it should, when the folder has something else.
    let _ = std::fs::remove_dir(&dir);
    Ok(Some(Retired::Removed(path)))
}

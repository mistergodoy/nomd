//! A harness's JSON configuration file (`zcode.rs`, `kimi.rs`), read
//! before `nomd init --harness` makes anything and written back with what
//! nomd added: the user's own keys, and their order, are kept.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use serde_json::{Map, Value, json};

pub(crate) struct JsonFile {
    pub path: PathBuf,
    pub value: Value,
    /// It began with a byte order mark, which the harnesses' parser
    /// (`JSON.parse`) does not read: dropped on writing.
    bom: bool,
}

impl JsonFile {
    /// The file at `path`: an empty object when it is missing or blank; an
    /// error when it is not JSON, or not an object.
    pub fn read(path: PathBuf) -> Result<JsonFile> {
        let raw = crate::codex::read_or_empty(&path)?;
        let value = crate::hook::parse_settings(&raw)
            .with_context(|| format!("{} is not valid JSON", path.display()))?;
        if !value.is_object() {
            bail!("{} is not a JSON object", path.display());
        }
        Ok(JsonFile {
            path,
            value,
            bom: raw.starts_with('\u{feff}'),
        })
    }

    /// Writes it, with its folder, when `changed` or to drop its byte order
    /// mark.
    pub fn write(&self, changed: bool) -> Result<()> {
        if changed || self.bom {
            write(&self.path, &self.value)?;
        }
        Ok(())
    }
}

/// `value` written at `path`, its folder made.
pub(crate) fn write(path: &Path, value: &Value) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    let mut text = serde_json::to_string_pretty(value)?;
    text.push('\n');
    std::fs::write(path, text).with_context(|| format!("writing {}", path.display()))
}

/// The object at `key` of `parent`, made if missing; an error when what is
/// there is not one.
pub(crate) fn object<'a>(
    parent: &'a mut Map<String, Value>,
    key: &str,
) -> Result<&'a mut Map<String, Value>> {
    parent
        .entry(key)
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .with_context(|| format!("its {key} is not an object"))
}

/// Where nomd's MCP server stands among a file's servers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Server {
    Added,
    Present,
    /// One named nomd runs something else: left as it is.
    Other,
}

/// `entry` added to `servers` as `nomd`, unless one with that name is there.
pub(crate) fn add_server(servers: &mut Map<String, Value>, entry: Value) -> Server {
    match servers.get("nomd") {
        Some(found) if found["command"] == entry["command"] && found["args"] == entry["args"] => {
            Server::Present
        }
        Some(_) => Server::Other,
        None => {
            servers.insert("nomd".to_owned(), entry);
            Server::Added
        }
    }
}

/// Says what [`add_server`] did for `harness` in the file at `path`.
pub(crate) fn say_server(harness: crate::harness::Harness, server: Server, path: &Path) {
    use crate::output::outln;
    let (label, name, path) = (harness.label(), harness.name(), path.display());
    match server {
        Server::Added => {
            outln!("{label} MCP server registered (nomd mcp --harness {name}): {path}");
        }
        Server::Present => outln!("{label} MCP server already registered: {path}"),
        Server::Other => outln!(
            "note: {path} already has an MCP server named nomd that does not run `nomd mcp \
             --harness {name}`; it was left as it is, and nomd's tools may work in another \
             conversation's session there"
        ),
    }
}

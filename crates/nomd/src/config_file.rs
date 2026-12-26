//! A harness's configuration file, read before anything is written and written
//! back with what nomd added (`nomd init --harness`, or a rule whose command
//! trigger needs a hook): the user's own keys, and their order, are kept.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use nomd_core::text::strip_bom;
use serde_json::{Map, Value, json};

/// The text of the file at `path`; empty when there is none.
pub(crate) fn read_or_empty(path: &Path) -> Result<String> {
    if !path.is_file() {
        return Ok(String::new());
    }
    std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))
}

/// `text` written at `path`, its folder made.
pub(crate) fn write_text(path: &Path, text: &str) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    std::fs::write(path, text).with_context(|| format!("writing {}", path.display()))
}

/// `value` written at `path` as JSON, its folder made.
pub(crate) fn write_json(path: &Path, value: &Value) -> Result<()> {
    write_text(path, &format!("{}\n", serde_json::to_string_pretty(value)?))
}

/// A file's text as JSON, read as Claude Code reads its settings (#375, #576):
/// without the byte order mark an editor may put at its start (U+FEFF:
/// `Set-Content -Encoding UTF8` in PowerShell 5.1), which is not whitespace to
/// the parser; and empty, or only whitespace (a file made by `touch` or
/// `New-Item`), as a file with no settings, an empty object.
pub(crate) fn parse(raw: &str) -> serde_json::Result<Value> {
    let text = strip_bom(raw);
    if text.trim().is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_str(text)
}

/// A file of one JSON object.
pub(crate) struct JsonFile {
    pub path: PathBuf,
    pub value: Value,
    /// It began with a byte order mark, which the harnesses' parsers do not
    /// read: dropped on writing.
    bom: bool,
}

impl JsonFile {
    /// The file at `path`: an empty object when it is missing or blank; an
    /// error when it is not JSON, or not an object.
    pub fn read(path: PathBuf) -> Result<JsonFile> {
        let raw = read_or_empty(&path)?;
        let value = parse(&raw).with_context(|| format!("{} is not valid JSON", path.display()))?;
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
            write_json(&self.path, &self.value)?;
        }
        Ok(())
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// #375: a settings file with a byte order mark, empty or only
    /// whitespace is read as Claude Code reads it; anything else that is
    /// not JSON is still refused.
    #[test]
    fn a_settings_file_is_read_with_its_bom_and_empty() {
        let hooks = json!({"hooks": {"Stop": []}});
        for raw in [
            "{\"hooks\":{\"Stop\":[]}}",
            "\u{feff}{\"hooks\":{\"Stop\":[]}}",
            "\u{feff}\r\n  {\"hooks\":{\"Stop\":[]}}\r\n",
        ] {
            assert_eq!(parse(raw).unwrap(), hooks, "{raw:?}");
        }
        for raw in ["", "\u{feff}", " \r\n\t", "\u{feff}\n"] {
            assert_eq!(parse(raw).unwrap(), json!({}), "{raw:?}");
        }
        for raw in ["{", "\u{feff}{\"hooks\":", "\u{feff}\u{feff}{}", "x"] {
            assert!(parse(raw).is_err(), "{raw:?}");
        }
    }
}

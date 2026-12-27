//! The candidates of `nomd round add`, read as JSON from the standard input,
//! or from a file: UTF-8, or UTF-16 with its byte order mark, which Windows
//! PowerShell 5.1 writes.

use std::io::{IsTerminal as _, Read as _};
use std::path::Path;

use anyhow::{Context, Result, bail};
use nomd_core::Kind;
use nomd_core::encoding::{Text, decode};
use nomd_core::rounds::{Confidence, NewCandidate, Severity};
use serde::Deserialize;
use serde_json::Value;

use crate::commands::text_file;

/// The candidates of `path`, or of the standard input: one JSON object, or a
/// list of them.
pub(super) fn candidates(path: Option<&Path>) -> Result<Vec<NewCandidate>> {
    let text = read_input(path)?;
    let value: Value = serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .context("the candidates are not JSON: one object, or a list of objects")?;
    let list = match value {
        Value::Array(list) => list,
        one @ Value::Object(_) => vec![one],
        _ => bail!("the candidates are one JSON object, or a list of objects"),
    };
    if list.is_empty() {
        bail!("the list of candidates is empty");
    }
    let many = list.len() > 1;
    let total = list.len();
    list.into_iter()
        .enumerate()
        .map(|(n, v)| {
            let c = serde_json::from_value::<CandidateJson>(v)
                .map_err(anyhow::Error::from)
                .and_then(CandidateJson::into_new);
            c.map_err(|e| {
                if many {
                    e.context(format!("candidate {} of {total}", n + 1))
                } else {
                    e
                }
            })
        })
        .collect()
}

/// The JSON of `round add`: from `input`, or the standard input.
fn read_input(input: Option<&Path>) -> Result<String> {
    if let Some(path) = input {
        return text_file(path);
    }
    // A terminal would wait for what no one types.
    if std::io::stdin().is_terminal() {
        bail!("give the candidates as JSON on the standard input, or in a file with --input");
    }
    let mut raw = Vec::new();
    std::io::stdin()
        .read_to_end(&mut raw)
        .context("reading the candidates from the standard input")?;
    let Text { text, lost } = decode(&raw);
    if let Some(why) = lost {
        bail!("the standard input: {why}; send it as UTF-8");
    }
    if text.trim().is_empty() {
        bail!("no candidate on the standard input: give the JSON there, or in a file with --input");
    }
    Ok(text.replace("\r\n", "\n"))
}

/// A candidate as JSON (`nomd round add`).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CandidateJson {
    title: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    lead: bool,
    #[serde(default)]
    severity: Option<String>,
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    confidence: Option<String>,
    #[serde(default)]
    evidence: Option<String>,
    #[serde(default)]
    scenario: Option<String>,
    #[serde(default)]
    unit: Option<String>,
    #[serde(default)]
    files: Vec<String>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    cites: Vec<IdJson>,
    #[serde(default)]
    related: Vec<IdJson>,
}

impl CandidateJson {
    fn into_new(self) -> Result<NewCandidate> {
        Ok(NewCandidate {
            kind: trimmed(self.kind).map(|k| k.parse::<Kind>()).transpose()?,
            lead: self.lead,
            title: self.title,
            body: self.body,
            severity: trimmed(self.severity)
                .map(|s| s.parse::<Severity>())
                .transpose()?,
            category: self.category,
            confidence: trimmed(self.confidence)
                .map(|s| s.parse::<Confidence>())
                .transpose()?,
            evidence: self.evidence,
            scenario: self.scenario,
            unit: self.unit,
            files: self.files,
            tags: self.tags,
            cites: self.cites.iter().map(IdJson::item).collect::<Result<_>>()?,
            related: self
                .related
                .iter()
                .map(IdJson::candidate)
                .collect::<Result<_>>()?,
        })
    }
}

/// A value given as text, the spaces around it taken off; none when blank.
fn trimmed(v: Option<String>) -> Option<String> {
    v.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
}

/// An id as a number, or as text, bare or with its prefix: `#12` is an
/// item, `C12` a candidate. Each field takes one of the two and refuses the
/// other: read by its number alone, it would name something else (#840).
#[derive(Deserialize)]
#[serde(untagged)]
enum IdJson {
    Number(i64),
    Text(String),
}

impl IdJson {
    /// The id of an item, for `cites`.
    fn item(&self) -> Result<i64> {
        if let Some(n) = self.after(&['C', 'c']) {
            bail!("cites: C{n} is a candidate, and cites takes items (#N); give it in related");
        }
        self.number("cites", &['#'])
    }

    /// The id of a candidate, for `related`.
    fn candidate(&self) -> Result<i64> {
        if let Some(n) = self.after(&['#']) {
            bail!("related: #{n} is an item, and related takes candidates (CN); give it in cites");
        }
        self.number("related", &['C', 'c'])
    }

    /// The number, when it comes as text after one of `prefixes`.
    fn after(&self, prefixes: &[char]) -> Option<i64> {
        match self {
            IdJson::Number(_) => None,
            IdJson::Text(t) => t.trim().strip_prefix(prefixes)?.parse().ok(),
        }
    }

    /// The number, bare or after one of `prefixes`.
    fn number(&self, field: &str, prefixes: &[char]) -> Result<i64> {
        match self {
            IdJson::Number(n) => Ok(*n),
            IdJson::Text(t) => {
                let id = t.trim();
                id.strip_prefix(prefixes)
                    .unwrap_or(id)
                    .parse()
                    .with_context(|| format!("{field}: {t:?} is not an id"))
            }
        }
    }
}

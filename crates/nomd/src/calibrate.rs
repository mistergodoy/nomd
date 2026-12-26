//! `nomd calibrate` (#227): the token estimate
//! ([`DEFAULT_COUNTER`]) against Claude's own count, by the API's
//! `POST /v1/messages/count_tokens`. A development command: no hook and no
//! MCP tool calls it, and the estimate itself never goes to the network.
//!
//! # What is counted
//!
//! The texts nomd put into conversations (`injections.text`, newest
//! first, each once), by kind ([`Group`]): prose in the project's
//! language and lists of titles do not cost the same. Those of a kind go
//! joined into samples of about [`SAMPLE_CHARS`], as a context joins them:
//! a title line alone is too short to say a ratio. `--file` counts files
//! too (code, a README), to compare: they are shown, and do not set the
//! ratio, which is for what nomd injects.
//!
//! # What leaves the machine
//!
//! Nothing without `--send`: the command then only says what it would
//! count. With it, the samples go to the API, their secrets masked
//! ([`nomd_core::secrets::mask`]). The key comes from `ANTHROPIC_API_KEY`
//! and from nowhere else. The database is opened read-only.
//!
//! # The ratio
//!
//! A message costs a few tokens besides its text: what a message of one
//! letter counts, less that letter, comes off each count. The ratio
//! suggested is the lowest of the injected samples rounded down to a tenth
//! (#16: going over a budget is worse than staying under it); a sample
//! under [`MIN_CHARS`] is shown and does not set it. The command changes no
//! source: the constant is edited by hand, with the date and the model,
//! since the tokenizer changes with the model.
//!
//! # Environment
//!
//! - `ANTHROPIC_API_KEY`: a key of the Claude Console. Set it for this
//!   command only: Claude Code reads the same variable, and would use the
//!   key instead of the subscription.
//! - `NOMD_COUNT_TOKENS_URL`: the endpoint (default the API's; tests). The
//!   texts and the key go to it.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, bail};
use nomd_core::Store;
use nomd_core::context::{DEFAULT_COUNTER, Piece, TokenCounter};
use nomd_core::metrics::InjectedText;
use nomd_core::secrets::{mask, mask_cut_with};
use serde_json::{Value, json};

use crate::http_client;
use crate::output::outln;

const URL: &str = "https://api.anthropic.com/v1/messages/count_tokens";
const API_VERSION: &str = "2026-10-21";
/// The model counted by default: Claude Code's.
pub const DEFAULT_MODEL: &str = "claude-opus-5-6";
const TIMEOUT: Duration = Duration::from_secs(60);
/// How long a sample gets before the next one starts.
const SAMPLE_CHARS: usize = 6000;
/// A sample shorter than this does not set the ratio.
const MIN_CHARS: usize = 1000;
/// Tries of one request while the API is busy, and the wait after the
/// first (it doubles).
const TRIES: u32 = 4;
const RETRY_WAIT: Duration = Duration::from_secs(1);

/// The kinds of text that are measured apart.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Group {
    Items,
    Titles,
    Rules,
    Handoffs,
    Brief,
    /// The guide, the hints, the headings: nomd's own English.
    Nomd,
    /// A file given with `--file`, by its name.
    File(String),
}

impl Group {
    fn of(t: &InjectedText) -> Self {
        if t.title_only {
            return Self::Titles;
        }
        match t.target_type.as_str() {
            "item" => Self::Items,
            "rule" => Self::Rules,
            "session" => Self::Handoffs,
            _ if t.piece.as_deref() == Some(Piece::Project.as_str()) => Self::Brief,
            _ => Self::Nomd,
        }
    }

    fn name(&self) -> &str {
        match self {
            Self::Items => "items",
            Self::Titles => "title lines",
            Self::Rules => "rules",
            Self::Handoffs => "handoffs",
            Self::Brief => "brief",
            Self::Nomd => "nomd's own text",
            Self::File(name) => name,
        }
    }

    fn injected(&self) -> bool {
        !matches!(self, Self::File(_))
    }
}

type Samples = BTreeMap<Group, Vec<String>>;

/// Up to `per_group` samples of each kind, from the texts in order.
fn samples(texts: &[InjectedText], per_group: usize) -> Samples {
    let mut out = Samples::new();
    for t in texts {
        let of = out.entry(Group::of(t)).or_default();
        let taken = of.len();
        match of.last_mut() {
            Some(last) if last.chars().count() < SAMPLE_CHARS => {
                last.push('\n');
                last.push_str(&t.text);
            }
            _ if taken < per_group => of.push(t.text.clone()),
            _ => {}
        }
    }
    // Joined first: a secret is masked with what is around it.
    for text in out.values_mut().flatten() {
        *text = mask(text).into_owned();
    }
    out
}

/// What one kind of text measured.
#[derive(Debug, Default, PartialEq)]
struct Measure {
    samples: usize,
    chars: usize,
    real: usize,
    estimated: usize,
    /// The lowest characters per token of its samples of [`MIN_CHARS`] or
    /// more.
    lowest: Option<f64>,
}

/// Counts every sample with `count`, which answers a whole message's
/// tokens.
fn measure(
    samples: &Samples,
    count: &dyn Fn(&str) -> Result<usize>,
) -> Result<Vec<(Group, Measure)>> {
    // One letter is one token: the rest is the message around the text.
    let around = count("a")?.saturating_sub(1);
    let mut out = Vec::new();
    for (group, texts) in samples {
        let mut m = Measure::default();
        for text in texts {
            let real = count(text)?.saturating_sub(around);
            if real == 0 {
                bail!("the API counted no tokens in a sample of {}", group.name());
            }
            let chars = text.chars().count();
            m.samples += 1;
            m.chars += chars;
            m.real += real;
            m.estimated += DEFAULT_COUNTER.tokens(text);
            if chars >= MIN_CHARS {
                let ratio = chars as f64 / real as f64;
                m.lowest = Some(m.lowest.map_or(ratio, |l| l.min(ratio)));
            }
        }
        out.push((group.clone(), m));
    }
    Ok(out)
}

/// The ratio for [`DEFAULT_COUNTER`]: the lowest injected sample's, rounded
/// down to a tenth.
fn suggested(measures: &[(Group, Measure)]) -> Option<f64> {
    measures
        .iter()
        .filter(|(g, _)| g.injected())
        .filter_map(|(_, m)| m.lowest)
        .min_by(f64::total_cmp)
        .map(|r| (r * 10.0).floor() / 10.0)
}

/// The samples to count: of what nomd injected, up to `per_group` of a kind, and
/// `files`.
fn gathered(store: &Store, per_group: usize, files: &[PathBuf]) -> Result<Samples> {
    let mut out = samples(&store.injected_texts()?, per_group);
    for f in files {
        let text =
            std::fs::read_to_string(f).with_context(|| format!("reading {}", f.display()))?;
        if text.trim().is_empty() {
            bail!("{} is empty", f.display());
        }
        out.insert(
            Group::File(f.display().to_string()),
            vec![mask(&text).into_owned()],
        );
    }
    if out.is_empty() {
        bail!("nothing to count: no text was injected yet, and no --file given");
    }
    Ok(out)
}

/// What `--send` would count, with `model`.
fn say_unsent(samples: &Samples, model: &str) {
    outln!(
        "{:<24} {:>7} {:>8} {:>9}",
        "text",
        "samples",
        "chars",
        "estimate"
    );
    for (group, texts) in samples {
        outln!(
            "{:<24} {:>7} {:>8} {:>9}",
            group.name(),
            texts.len(),
            texts.iter().map(|t| t.chars().count()).sum::<usize>(),
            texts
                .iter()
                .map(|t| DEFAULT_COUNTER.tokens(t))
                .sum::<usize>(),
        );
    }
    outln!(
        "\nnothing sent: --send sends these texts, secrets masked, to Anthropic's API \
         (count_tokens, {model}), with the key in ANTHROPIC_API_KEY"
    );
}

/// What was counted with `model`, and the ratio it suggests.
fn say_measured(measures: &[(Group, Measure)], model: &str) {
    outln!(
        "{:<24} {:>7} {:>8} {:>7} {:>9} {:>6} {:>11} {:>7}",
        "text",
        "samples",
        "chars",
        "tokens",
        "estimate",
        "error",
        "chars/token",
        "lowest"
    );
    for (group, m) in measures {
        outln!(
            "{:<24} {:>7} {:>8} {:>7} {:>9} {:>+5.0}% {:>11.2} {:>7}",
            group.name(),
            m.samples,
            m.chars,
            m.real,
            m.estimated,
            100.0 * (m.estimated as f64 / m.real as f64 - 1.0),
            m.chars as f64 / m.real as f64,
            m.lowest.map_or("-".to_owned(), |l| format!("{l:.2}")),
        );
    }
    outln!(
        "\nlowest: the lowest sample's characters per token (- under {MIN_CHARS} characters). \
         Now: {} characters per token.",
        DEFAULT_COUNTER.0
    );
    match suggested(measures) {
        Some(r) => outln!(
            "suggested, from what nomd injects: CharRatio({r:.1}), measured with {model} on {}\n\
             (DEFAULT_COUNTER, crates/nomd-core/src/context/budget.rs: write the date and the \
             model there)",
            chrono::Local::now().format("%d/%m/%Y")
        ),
        None => outln!("no ratio suggested: no injected sample of {MIN_CHARS} characters or more"),
    }
}

/// `nomd calibrate`.
pub fn run(
    store: &Store,
    model: &str,
    per_group: usize,
    files: &[PathBuf],
    send: bool,
) -> Result<()> {
    let samples = gathered(store, per_group, files)?;
    if !send {
        say_unsent(&samples, model);
        return Ok(());
    }
    let key = std::env::var("ANTHROPIC_API_KEY").unwrap_or_default();
    let key = key.trim();
    if key.is_empty() {
        bail!("ANTHROPIC_API_KEY is not set: --send needs a key of the Claude Console");
    }
    let url = std::env::var("NOMD_COUNT_TOKENS_URL").unwrap_or_else(|_| URL.to_owned());
    let measures = measure(&samples, &|text| {
        count_tokens(&url, key, model, text, RETRY_WAIT)
    })?;
    say_measured(&measures, model);
    Ok(())
}

/// The input tokens of a message with only `text`, as the API counts them.
/// Tried again while it is busy (429, 529). An error keeps the start of
/// what it answered, with its secrets and the key masked.
fn count_tokens(
    url: &str,
    key: &str,
    model: &str,
    text: &str,
    retry_wait: Duration,
) -> Result<usize> {
    let agent = http_client::agent(url);
    let body = json!({"model": model, "messages": [{"role": "user", "content": text}]}).to_string();
    let auth = format!("Bearer {key}");
    let mut attempt = 0;
    loop {
        attempt += 1;
        let mut resp = agent
            .post(url)
            .config()
            .timeout_global(Some(TIMEOUT))
            .build()
            .header("Authorization", auth.as_str())
            .header("anthropic-version", API_VERSION)
            .header("Content-Type", "application/json")
            .send(body.as_str())
            .context("calling count_tokens")?;
        let status = resp.status().as_u16();
        let answer = resp
            .body_mut()
            .read_to_string()
            .context("reading count_tokens' answer")?;
        match status {
            200 => {
                let answer: Value =
                    serde_json::from_str(&answer).context("unreadable answer from count_tokens")?;
                return answer["input_tokens"]
                    .as_u64()
                    .map(|n| n as usize)
                    .ok_or_else(|| anyhow!("count_tokens' answer has no input_tokens"));
            }
            429 | 529 if attempt < TRIES => {
                std::thread::sleep(retry_wait * 2u32.pow(attempt - 1));
            }
            401 => bail!("Anthropic's API refused the key (401): check ANTHROPIC_API_KEY"),
            _ => bail!(
                "count_tokens answered {status}: {}",
                mask_cut_with(answer.trim(), 300, key, "the Anthropic API key")
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::judge::jev::tests::serve;

    fn text(target_type: &str, title_only: bool, piece: Option<Piece>, text: &str) -> InjectedText {
        InjectedText {
            target_type: target_type.to_owned(),
            title_only,
            piece: piece.map(|p| p.as_str().to_owned()),
            text: text.to_owned(),
        }
    }

    #[test]
    fn texts_are_sampled_by_kind_joined_and_masked() {
        let long = "x ".repeat(SAMPLE_CHARS / 2);
        let texts = [
            text("item", false, None, "#1 one"),
            text("item", true, None, "#2 two"),
            text("item", true, None, "#3 three"),
            text("rule", false, None, "R1"),
            text("session", false, None, "handoff"),
            text("text", false, Some(Piece::Project), "brief"),
            text("text", false, Some(Piece::Guide), "guide"),
            text("item", false, None, &long),
            text("item", false, None, &long),
            text("item", false, None, "past the limit"),
        ];
        let s = samples(&texts, 2);
        assert_eq!(s[&Group::Titles], ["#2 two\n#3 three"]);
        assert_eq!(s[&Group::Rules], ["R1"]);
        assert_eq!(s[&Group::Handoffs], ["handoff"]);
        assert_eq!(s[&Group::Brief], ["brief"]);
        assert_eq!(s[&Group::Nomd], ["guide"]);
        assert_eq!(s[&Group::Items], [format!("#1 one\n{long}"), long]);

        let secret = format!("ghp_{}", "a1B2c3D4e5F6g7H8i9J0".repeat(2));
        let s = samples(&[text("item", false, None, &secret[..40])], 1);
        assert!(!s[&Group::Items][0].contains("a1B2c3"), "{s:?}");
    }

    /// The message's own tokens come off, a short sample and a file do not
    /// set the ratio, and the lowest is rounded down.
    #[test]
    fn the_ratio_is_just_under_the_lowest_injected_sample() {
        let s = Samples::from([
            (Group::Items, vec!["i".repeat(2380), "j".repeat(3000)]),
            (Group::Rules, vec!["r".repeat(100)]),
            (Group::File("a.rs".into()), vec!["f".repeat(2000)]),
        ]);
        let count = |t: &str| {
            Ok(7 + match t.as_bytes()[0] {
                b'a' => 1,
                b'i' | b'j' => 1000,
                b'r' => 100,
                _ => 2000,
            })
        };
        let m = measure(&s, &count).unwrap();
        assert_eq!(m[0].1.real, 2000);
        assert_eq!((m[0].1.samples, m[0].1.chars), (2, 5380));
        assert_eq!(m[0].1.lowest, Some(2.38));
        assert_eq!((m[1].1.real, m[1].1.lowest), (100, None));
        assert_eq!(m[2].1.lowest, Some(1.0));
        assert_eq!(suggested(&m), Some(2.3));
        assert_eq!(suggested(&m[1..]), None);
    }

    #[test]
    fn the_request_is_the_api_s_and_an_error_hides_the_key() {
        let (url, server) = serve("200 OK", r#"{"input_tokens":14}"#.into());
        let n = count_tokens(&url, "test-key", "some-model", "olá", Duration::ZERO).unwrap();
        assert_eq!(n, 14);
        let req = server.join().unwrap();
        let (head, body) = req.split_once("\r\n\r\n").unwrap();
        let head = head.to_ascii_lowercase();
        assert!(head.contains("authorization: bearer test-key"), "{head}");
        assert!(head.contains("anthropic-version: 2026-10-21"), "{head}");
        assert_eq!(
            serde_json::from_str::<Value>(body).unwrap(),
            json!({"model": "some-model", "messages": [{"role": "user", "content": "olá"}]})
        );

        let (url, server) = serve("400 Bad Request", r#"{"error":"no test-key"}"#.into());
        let e = count_tokens(&url, "test-key", "m", "x", Duration::ZERO).unwrap_err();
        server.join().unwrap();
        let e = format!("{e:#}");
        assert!(e.starts_with("count_tokens answered 400"), "{e}");
        assert!(!e.contains("test-key"), "{e}");
    }
}

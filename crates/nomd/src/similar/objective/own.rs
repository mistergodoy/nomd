//! The agent's own reading of a decision against the project objective: what it
//! names, when it does not count, and how to give it again.

use super::Act;
use crate::via::Via;

/// How a new decision stands to the project objective, as the agent reads
/// it (#668, the owner's answer of 20/12/2026): what `create_item`
/// (`objective`) and `nomd add` (`--objective`) take for a decision. With
/// no judge, required while the project has an objective; with one, a
/// divergence it reads puts the decision to the owner even when the judge
/// does not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Stance {
    /// The decision agrees with the objective: it is recorded.
    #[value(alias = "agree")]
    Agrees,
    /// It diverges: it is recorded with a question to the owner.
    #[value(alias = "diverge")]
    Diverges,
}

impl std::str::FromStr for Stance {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "agrees" | "agree" => Ok(Self::Agrees),
            "diverges" | "diverge" => Ok(Self::Diverges),
            other => Err(format!(
                "objective must be agrees or diverges (your reading of the decision against the \
                 project objective), not {other:?}"
            )),
        }
    }
}

/// The agent's own reading of a new decision against the project objective,
/// with the version of the objective it read (`nomd_core::objective_version`,
/// which the start of a session, `todo` and the refusals show): `objective`
/// and `objective_version` in `create_item`, `--objective` and
/// `--objective-version` in `nomd add`. A reading counts only against the
/// objective it is of (review of fab0c21): without the version, or with
/// another than the objective's when the decision is written (it changed since
/// the agent read it), the decision is refused, with the objective as it is
/// ([`own_reading`]).
///
/// On an update that makes an item a decision, the reading is of the
/// item's text too, which the update does not carry: it names the version
/// of the title and body it read (`nomd_core::item_version`, `item` here,
/// `item_version` in `update_item`, `--item-version` in `nomd update`),
/// and is refused, with the text as it is, without it or with another
/// (review of abed461: with no judge, a note another write rewrote before
/// the update was made a decision of a text the agent never read).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentReading {
    pub stance: Stance,
    /// The version of the objective it read.
    pub version: Option<String>,
    /// The version of the item's title and body it read, on an update
    /// that makes an item a decision.
    pub item: Option<String>,
}

/// The title and body an update makes an item a decision with (#668), as
/// the transaction that writes reads them: what the agent's reading on
/// that update names the version of (review of abed461).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Text<'a> {
    pub(crate) title: &'a str,
    pub(crate) body: Option<&'a str>,
}

impl Text<'_> {
    fn version(self) -> String {
        nomd_core::item_version(self.title, self.body)
    }

    /// The text as a refusal shows it, to read it again.
    fn shown(self) -> String {
        let body = self.body.map(|b| format!("\n\n{b}")).unwrap_or_default();
        format!(
            "\n\nThe item as the update leaves it, version {}:\n{}{body}",
            self.version(),
            self.title
        )
    }
}

/// A write of a decision, as a refusal of it says how to try again (#668).
#[derive(Clone, Copy)]
pub(crate) struct Attempt<'a> {
    pub(crate) act: Act,
    /// On an update that makes an item a decision, the item's title and body
    /// as the update leaves them, which the agent's reading names the version
    /// of (review of abed461).
    pub(crate) text: Option<Text<'a>>,
    pub(crate) via: Via,
}

impl Attempt<'_> {
    /// How to give the agent's reading again: of `objective` and, on an
    /// update that makes an item a decision, of the item's text.
    fn give_reading(self, objective: &str) -> String {
        let version = nomd_core::objective_version(objective);
        match (self.via, self.text.map(Text::version)) {
            (Via::Mcp, None) => format!(
                "objective: \"agrees\" or \"diverges\", and objective_version: \"{version}\""
            ),
            (Via::Mcp, Some(item)) => format!(
                "objective: \"agrees\" or \"diverges\", objective_version: \"{version}\" and \
                 item_version: \"{item}\""
            ),
            (Via::Cli, None) => format!(
                "--objective agrees or --objective diverges, and --objective-version {version}"
            ),
            (Via::Cli, Some(item)) => format!(
                "--objective agrees or --objective diverges, --objective-version {version} and \
                 --item-version {item}"
            ),
        }
    }

    /// How to try again with no reading, when the project has no objective
    /// ([`no_objective_now`]).
    pub(super) fn give_none(self) -> String {
        let flags = match (self.via, self.act) {
            (Via::Mcp, Act::Retype) => "objective, objective_version and item_version",
            (Via::Mcp, _) => "objective and objective_version",
            (Via::Cli, Act::Retype) => "--objective, --objective-version and --item-version",
            (Via::Cli, _) => "--objective and --objective-version",
        };
        format!(
            "With no objective there is nothing to read it against: {} without {flags}",
            self.act.again()
        )
    }

    /// What to read again: `objective` as it is and, on an update that makes
    /// an item a decision, the item's text.
    fn shown(self, objective: &str) -> String {
        format!(
            "The objective, version {}:\n{objective}{}",
            nomd_core::objective_version(objective),
            self.text.map(Text::shown).unwrap_or_default()
        )
    }
}

/// The version a reading names, if any.
fn named_version(given: Option<&str>) -> Option<&str> {
    given.map(str::trim).filter(|v| !v.is_empty())
}

/// The version a reading names as a refusal shows it, which is what the agent
/// wrote, of any size.
fn shown_version(given: &str) -> String {
    given.chars().take(16).collect()
}

/// Why a reading that names version `given` does not count for what is at
/// version `now`: `other` of the version it names, when that is another, or
/// `none`, when it names none. `None` when it counts.
fn stale_version(
    given: Option<&str>,
    now: &str,
    other: impl FnOnce(String) -> String,
    none: &str,
) -> Option<String> {
    match named_version(given) {
        Some(v) if v.eq_ignore_ascii_case(now) => None,
        Some(v) => Some(other(shown_version(v))),
        None => Some(none.to_owned()),
    }
}

/// Why the agent's reading `own`, on an update that makes an item a
/// decision, does not count for `text`, the item's title and body as the
/// transaction that writes reads them: it names no version of them, or
/// another (review of abed461). `None` when it counts.
fn stale_text(own: &AgentReading, text: Text<'_>) -> Option<String> {
    let now = text.version();
    let other = |v| {
        format!(
            "your reading is of version {v} of the item's title and body, and as the update leaves \
             them they are version {now} now: another write changed them since you read them"
        )
    };
    let none = "your reading does not name the version of the item's title and body you read, \
                which another write may have changed since";
    stale_version(own.item.as_deref(), &now, other, none)
}

/// Why the agent's reading `own` does not count against `objective`, the
/// project objective as the decision is written: it names no version, or
/// another (review of fab0c21). `None` when it counts.
fn stale_reading(own: &AgentReading, objective: &str) -> Option<String> {
    let now = nomd_core::objective_version(objective);
    let other = |v| {
        format!(
            "your reading of the decision against the project objective is of its version {v}, \
             and the objective is version {now} now: it changed since you read it"
        )
    };
    let none = "your reading of the decision against the project objective does not name the \
                version of the objective you read, which may have changed since";
    stale_version(own.version.as_deref(), &now, other, none)
}

/// Why the agent's reading `own` does not count against `objective` and,
/// on an update that makes an item a decision, for its `text`: each
/// reason, or `None` when it counts, or there is none.
pub(super) fn stale(
    own: Option<&AgentReading>,
    objective: &str,
    text: Option<Text<'_>>,
) -> Option<String> {
    let own = own?;
    let whys: Vec<String> = [
        stale_reading(own, objective),
        text.and_then(|t| stale_text(own, t)),
    ]
    .into_iter()
    .flatten()
    .collect();
    (!whys.is_empty()).then(|| whys.join("; and "))
}

/// The agent's reading `own` of a decision, against `objective`, the project
/// objective as the decision is written: `None` when it gave none. Refused,
/// with the objective as it is to read again, when the reading does not name
/// the objective's version, or names another: it is of an objective that
/// changed since (review of fab0c21). On an update that makes an item a
/// decision, the reading is refused, with the item's text as it is, when it
/// does not name the version of that text, or names another (review of
/// abed461: it changed since the agent read it).
pub(super) fn own_reading(
    own: Option<&AgentReading>,
    objective: &str,
    attempt: Attempt<'_>,
) -> nomd_core::Result<Option<Stance>> {
    let Some(why) = stale(own, objective, attempt.text) else {
        return Ok(own.map(|o| o.stance));
    };
    let (of, read) = match attempt.text {
        None => ("", "Read it against this one"),
        Some(_) => (
            ", and for the text it is recorded with",
            "Read the item as it is against the objective",
        ),
    };
    Err(nomd_core::Error::Invalid(format!(
        "{}: {why}, and a reading counts only against the objective as it is when the decision \
         is recorded{of} (#668). {read} and {} with {}. {}",
        attempt.act.refused(),
        attempt.act.again(),
        attempt.give_reading(objective),
        attempt.shown(objective)
    )))
}

/// Why a decision Jev checked is refused when the objective, `now` as it is
/// written, is not the one Jev was given (#668): it changed while Jev read the
/// decision. With the agent's reading `own` of another version than the
/// objective's now, or of none named (or, on an update that makes an item a
/// decision, of another version of its text), the refusal brings the objective
/// as it is, read in the transaction that writes (review of aff91a9: not the
/// one Jev read, which is no longer the objective), and the text.
pub(super) fn changed_while_checked(
    own: Option<&AgentReading>,
    now: Option<&str>,
    attempt: Attempt<'_>,
) -> nomd_core::Error {
    let mut out = format!(
        "{}: the project objective changed while the decision was being checked against it \
         (#668). Try again: it is checked against the objective as it is now.",
        attempt.act.refused()
    );
    match (now, own) {
        (Some(objective), _) => {
            if let Some(why) = stale(own, objective, attempt.text) {
                out.push_str(&format!(
                    " And {why}: read it against this one and give your reading again with {}. {}",
                    attempt.give_reading(objective),
                    attempt.shown(objective)
                ));
            }
        }
        // Cleared: the agent's reading is of none there is now (review of
        // 39a57ad).
        (None, Some(own)) => out.push_str(&format!(
            " And {}. {}.",
            no_objective_now(own),
            attempt.give_none()
        )),
        (None, None) => {}
    }
    nomd_core::Error::Invalid(out)
}

/// Why the agent's reading `own` does not count when the project has no
/// objective as the decision is written (review of 39a57ad: one cleared
/// after the agent read it let the decision through before its version
/// was looked at): there is no objective it can be of.
pub(super) fn no_objective_now(own: &AgentReading) -> String {
    let of = named_version(own.version.as_deref())
        .map(|v| format!(" (version {})", shown_version(v)))
        .unwrap_or_default();
    format!(
        "you gave your reading of the decision against the project objective{of}, and the \
         project has no objective now: a reading counts only against the objective it is of \
         (#668)"
    )
}

/// Why a decision no judge checked is not created, or an item not made one,
/// while the project has `objective` and the agent gave no reading of its own
/// ([`AgentReading`], the owner's answer of 20/12/2026): the agent checks it,
/// and calls again with what it read and the objective's version. The
/// objective comes along, to read it against; and, on an update that makes an
/// item a decision, the item's text as the update leaves it, with its version,
/// which the reading names too (review of abed461).
pub(super) fn undeclared(objective: &str, attempt: Attempt<'_>) -> String {
    format!(
        "{}: no judge runs here to check the decision against the project objective (Jev, with \
         TYPESAFE_API_KEY, and NOMD_KIND_JUDGE unset or jev), and a decision that diverges from \
         it is the owner's to settle (#668): with no judge, you read it. Read it against the \
         objective yourself and {} with {}: diverges records it with a question to the owner (a \
         task awaiting_owner). {}",
        attempt.act.refused(),
        attempt.act.again(),
        attempt.give_reading(objective),
        attempt.shown(objective)
    )
}

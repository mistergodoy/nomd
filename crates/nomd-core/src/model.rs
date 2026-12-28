//! Domain types.

/// A closed set of strings stored as TEXT and guarded by a CHECK in the
/// schema (or, as `context::Piece`, named in one place for who writes and
/// who reads them). Its paths are whole, so any module of the crate can
/// use it (`crate::model::str_enum!`).
macro_rules! str_enum {
    ($(#[$meta:meta])* $name:ident { $($(#[$vmeta:meta])* $variant:ident => $s:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum $name { $($(#[$vmeta])* $variant),+ }

        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$variant),+];

            pub fn as_str(self) -> &'static str {
                match self { $($name::$variant => $s),+ }
            }
        }

        impl ::std::fmt::Display for $name {
            fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                // `pad` honors width/alignment (`{:<8}`).
                f.pad(self.as_str())
            }
        }

        impl ::std::str::FromStr for $name {
            type Err = $crate::Error;
            fn from_str(s: &str) -> ::std::result::Result<Self, $crate::Error> {
                match s {
                    $($s => Ok($name::$variant),)+
                    _ => Err($crate::Error::Invalid(format!(
                        "invalid {}: {s:?} (expected one of: {})",
                        stringify!($name).to_lowercase(),
                        [$($s),+].join(", ")
                    ))),
                }
            }
        }

        impl ::rusqlite::types::ToSql for $name {
            fn to_sql(&self) -> ::rusqlite::Result<::rusqlite::types::ToSqlOutput<'_>> {
                Ok(self.as_str().into())
            }
        }

        impl ::rusqlite::types::FromSql for $name {
            fn column_result(
                v: ::rusqlite::types::ValueRef<'_>,
            ) -> ::rusqlite::types::FromSqlResult<Self> {
                v.as_str()?.parse().map_err(|e: $crate::Error| {
                    ::rusqlite::types::FromSqlError::Other(Box::new(e))
                })
            }
        }
    };
}
pub(crate) use str_enum;

str_enum!(
    /// What an item is.
    Kind {
        Task => "task",
        Debt => "debt",
        Decision => "decision",
        Note => "note",
        Bug => "bug",
    }
);

str_enum!(
    Status {
        Open => "open",
        InProgress => "in_progress",
        /// Work done and submitted, waiting for another conversation (or the
        /// owner) to approve it as done or return it (#553). It carries the
        /// proposed resolution; the submitter's claim is let go.
        Review => "review",
        /// Waiting on a choice or a go-ahead only the owner gives (#554):
        /// the question in its reason, the alternatives in
        /// [`Item::choices`].
        AwaitingOwner => "awaiting_owner",
        /// Waiting on something outside the tracker; always carries a reason.
        /// Blocking between items is derived from `blocks` links instead.
        Blocked => "blocked",
        Done => "done",
        Discarded => "discarded",
    }
);

impl Kind {
    /// The kinds of work ([`Kind::is_work`]), in the order `nomd review`
    /// names them.
    pub const WORK: [Kind; 3] = [Kind::Task, Kind::Bug, Kind::Debt];

    /// A piece of work (task, bug, debt): claimed while worked on, and
    /// closed as done with a resolution. Decisions and notes are
    /// knowledge (#214).
    pub fn is_work(self) -> bool {
        Kind::WORK.contains(&self)
    }

    /// The tiebreak inside one priority (#178): a bug before a debt, a debt
    /// before a task, then the rest. The SQL of the same order is `ORDER`, in
    /// `store/lists.rs`.
    pub fn rank(self) -> u8 {
        match self {
            Kind::Bug => 0,
            Kind::Debt => 1,
            Kind::Task => 2,
            Kind::Decision | Kind::Note => 3,
        }
    }
}

impl Status {
    pub fn is_closed(self) -> bool {
        matches!(self, Status::Done | Status::Discarded)
    }

    /// Waits with a reason: on something outside (`blocked`) or on the
    /// owner (`awaiting_owner`), whose reason is the question.
    pub(crate) fn has_reason(self) -> bool {
        matches!(self, Status::Blocked | Status::AwaitingOwner)
    }

    /// A claim may be held on a task, bug or debt in this status: started
    /// work, waiting or not, and the review of it.
    pub(crate) fn holds_claim(self) -> bool {
        matches!(
            self,
            Status::InProgress | Status::Blocked | Status::Review | Status::AwaitingOwner
        )
    }
}

/// One alternative put to the owner (#554): a short label, the name the
/// owner picks it by, and what it means. Shown as `a)`, `b)`... in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub label: String,
    pub text: Option<String>,
    /// Picking it defers the item (#595): to wait, not do it now. The
    /// answer leaves the item blocked, with the alternative as its reason,
    /// out of the to-do list until the owner releases it
    /// ([`OwnerAnswer::Release`], #664), instead of sending it back to work.
    pub wait: bool,
}

impl Choice {
    /// The most alternatives one question takes: `a` to `h`.
    pub const MAX: usize = 8;
    /// The longest label, in characters: it names a button.
    pub(crate) const LABEL_MAX: usize = 100;

    pub fn new(label: impl Into<String>, text: Option<String>) -> Self {
        Choice {
            label: label.into(),
            text,
            wait: false,
        }
    }

    /// The same alternative, deferring the item when picked (#595).
    pub fn waiting(self) -> Self {
        Choice { wait: true, ..self }
    }

    /// The letter of the alternative at `index`: `a` for the first.
    pub fn letter(index: usize) -> char {
        (b'a' + (index as u8)) as char
    }

    /// The index of the alternative a letter names (`b` is 1), any case.
    pub fn index(letter: &str) -> Option<usize> {
        let l = letter.trim().trim_end_matches(')');
        let mut chars = l.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) if c.is_ascii_alphabetic() => {
                Some((c.to_ascii_lowercase() as u8 - b'a') as usize)
            }
            _ => None,
        }
    }

    /// The column `items.choices`: one per line, the label, a tab, the
    /// text, and for one that defers the item another tab and `wait`
    /// (#595). Label and text are trimmed: a tab or a line break at the
    /// end of a label would move the columns (#614). `None` for none.
    pub fn stored(choices: &[Choice]) -> Option<String> {
        (!choices.is_empty()).then(|| {
            choices
                .iter()
                .map(|c| {
                    let label = c.label.trim();
                    let text = c.text.as_deref().unwrap_or("").trim();
                    if c.wait {
                        format!("{label}\t{text}\t{}", Self::WAIT)
                    } else {
                        format!("{label}\t{text}")
                    }
                })
                .collect::<Vec<_>>()
                .join("\n")
        })
    }

    /// The third column of a stored alternative that defers the item.
    const WAIT: &'static str = "wait";

    /// Read back from [`Choice::stored`]; a line of two columns, from
    /// before #595, does not defer.
    pub fn parse(stored: Option<&str>) -> Vec<Choice> {
        stored
            .unwrap_or_default()
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| {
                let mut cols = l.splitn(3, '\t');
                let label = cols.next().unwrap_or_default().trim();
                let text = cols.next().unwrap_or_default().trim();
                let wait = cols.next().is_some_and(|w| w.trim() == Self::WAIT);
                Choice {
                    wait,
                    ..Choice::new(label, (!text.is_empty()).then(|| text.to_owned()))
                }
            })
            .collect()
    }
}

/// What the owner answered to an item waiting on them (#554).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OwnerAnswer {
    /// One of the item's alternatives, by index (`a` is 0), with what the
    /// owner added to it, if anything.
    Choice(usize, Option<String>),
    /// None of them: what the owner wants instead. The item goes back for
    /// the proposal to be made again.
    Other(String),
    /// The go-ahead on an item the owner told to wait (#664): one left
    /// blocked by an alternative that defers it ([`Choice::wait`], #595)
    /// goes back to work, with what the owner adds, if anything.
    Release(Option<String>),
}

str_enum!(
    /// Direction matters: `src blocks dst`, `src supersedes dst`, `src duplicates dst`.
    LinkKind {
        Blocks => "blocks",
        Related => "related",
        Supersedes => "supersedes",
        Duplicates => "duplicates",
    }
);

str_enum!(
    RefKind {
        File => "file",
        Commit => "commit",
        Url => "url",
        /// A file in `files/` next to the database (`Store::attach_image`).
        Image => "image",
    }
);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub id: i64,
    pub kind: Kind,
    pub title: String,
    pub body: Option<String>,
    pub status: Status,
    pub blocked_reason: Option<String>,
    pub priority: u8,
    pub parent_id: Option<i64>,
    pub archived: bool,
    /// Survives the discard of the branch it was created on.
    pub permanent: bool,
    pub origin_branch: Option<String>,
    pub claimed_by: Option<String>,
    pub claimed_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub closed_at: Option<String>,
    /// Due date, a calendar day (`YYYY-MM-DD`).
    pub due: Option<String>,
    /// Recurring: the due date moves this many days when reviewed.
    pub every: Option<i64>,
    /// How the work ended (#225): what was done, fixed or implemented,
    /// given when a task, bug or debt is closed as done. `None` before
    /// v18, when the summary went into the body under a `Done:` line.
    pub resolution: Option<String>,
    /// What a review found missing when it returned the work (#553): shown
    /// until it is submitted again. On a discarded item, why it was
    /// discarded (#711), shown until it is reopened.
    pub review_note: Option<String>,
    /// The alternatives put to the owner while it is `awaiting_owner`
    /// (#554), in order.
    pub choices: Vec<Choice>,
    /// Blocked by the owner's choice to wait (#664): the mark the answer
    /// that picked an alternative deferring it ([`Choice::wait`], #595)
    /// writes with the wait, and any other change of its status or reason
    /// takes off. A branch discard puts it back only with the wait it
    /// marked, never onto one changed elsewhere in the meantime. See
    /// [`Item::waits_for_owner_release`].
    pub owner_wait: bool,
    /// Active branches (not the base, not yet merged or discarded) that
    /// wrote to the item: what it shows from them may still be reverted
    /// (#148).
    pub pending_on: Vec<String>,
    /// The resolution is what was submitted for review and never approved
    /// (#619): the last write that left the item with it, of `done` and
    /// `review`, is a `review`. Tells work returned from review, put to the owner or
    /// discarded there from work done and then reopened, which keep the
    /// resolution alike. What a branch discard reverted does not count, also when
    /// it put back only the resolution and kept the status.
    pub unapproved: bool,
}

impl Item {
    /// Blocked by the owner's choice to wait (an alternative that defers
    /// it, #595), not by something outside: it waits for the owner's
    /// go-ahead ([`OwnerAnswer::Release`], #664). Read from the mark the
    /// answer left ([`Item::owner_wait`], schema 33), never from the words
    /// of the reason.
    pub fn waits_for_owner_release(&self) -> bool {
        self.status == Status::Blocked && self.owner_wait
    }

    /// Its title and its body: what cites others as `#N` (#239).
    pub fn text(&self) -> String {
        format!("{}\n{}", self.title, self.body.as_deref().unwrap_or(""))
    }

    /// [`Item::text`], and its resolution.
    pub fn whole_text(&self) -> String {
        let resolution = self.resolution.as_deref().unwrap_or("");
        format!("{}\n{resolution}", self.text())
    }
}

/// Input for [`crate::Store::create_item`].
#[derive(Debug, Clone)]
pub struct NewItem {
    pub kind: Kind,
    pub title: String,
    pub body: Option<String>,
    pub priority: u8,
    pub parent_id: Option<i64>,
    pub permanent: bool,
    pub refs: Vec<(RefKind, String)>,
    pub tags: Vec<String>,
    /// Due date, `YYYY-MM-DD`.
    pub due: Option<String>,
    /// Period in days of a recurring due date (needs `due`).
    pub every: Option<i64>,
}

impl NewItem {
    pub fn new(kind: Kind, title: impl Into<String>) -> Self {
        Self {
            kind,
            title: title.into(),
            body: None,
            priority: 2,
            parent_id: None,
            permanent: false,
            refs: Vec::new(),
            tags: Vec::new(),
            due: None,
            every: None,
        }
    }

    /// [`Item::text`] of the item it makes.
    pub fn text(&self) -> String {
        format!("{}\n{}", self.title, self.body.as_deref().unwrap_or(""))
    }
}

/// Fields to change in [`crate::Store::update_item`]; `None` leaves a field alone.
/// For nullable fields, `Some(None)` clears it. The references and tags
/// to take off and put on go in the same call, so that one refused (a
/// tag that is not a topic, a fourth topic) leaves the item as it was
/// (#253).
#[derive(Debug, Clone, Default)]
pub struct ItemPatch {
    pub kind: Option<Kind>,
    pub title: Option<String>,
    pub body: Option<Option<String>>,
    pub priority: Option<u8>,
    pub parent_id: Option<Option<i64>>,
    pub permanent: Option<bool>,
    /// `Some(None)` clears the due date (and the period with it).
    pub due: Option<Option<String>>,
    /// `Some(None)`: no longer recurring.
    pub every: Option<Option<i64>>,
    /// A recurring item was reviewed: its due date moves on by its period, as
    /// [`crate::Store::recurring_reviewed`] does, in the same write as the
    /// other fields, so what the review found goes with it (#316). Not with
    /// `due` or `every`.
    pub reviewed: bool,
    /// References to take off, as stored; before `add_refs`.
    pub remove_refs: Vec<(RefKind, String)>,
    pub add_refs: Vec<(RefKind, String)>,
    /// Tags to take off (as stored, or a topic's alias); before
    /// `add_tags`, so an item with three topics can swap one.
    pub remove_tags: Vec<String>,
    /// Topics (or their aliases) to put on.
    pub add_tags: Vec<String>,
}

impl ItemPatch {
    /// No field, reference, tag or review asked for. The interfaces refuse
    /// it rather than answer `nothing changed`, which reads as "the item is
    /// already so" (#379): the option forgotten or misnamed.
    pub fn is_empty(&self) -> bool {
        self.kind.is_none()
            && self.title.is_none()
            && self.body.is_none()
            && self.priority.is_none()
            && self.parent_id.is_none()
            && self.permanent.is_none()
            && self.due.is_none()
            && self.every.is_none()
            && !self.reviewed
            && self.remove_refs.is_empty()
            && self.add_refs.is_empty()
            && self.remove_tags.is_empty()
            && self.add_tags.is_empty()
    }
}

/// Filter for [`crate::Store::list_items`]. Empty `statuses` means "not closed".
#[derive(Debug, Clone, Default)]
pub struct ItemFilter {
    pub statuses: Vec<Status>,
    pub kinds: Vec<Kind>,
    /// Items tagged with any of these topics (or their aliases). Empty: no filter.
    pub tags: Vec<String>,
    /// With `tags`: only items tagged with every one of them.
    pub all_tags: bool,
    pub include_archived: bool,
}

/// A link seen from one item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkInfo {
    pub kind: LinkKind,
    /// `true`: this item is the source (`this <kind> other`).
    pub outgoing: bool,
    pub other_id: i64,
    pub other_kind: Kind,
    pub other_title: String,
    pub other_status: Status,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    pub id: i64,
    /// What it is about, with `target_id`: [`Event::target`] reads the two.
    pub target_type: String,
    pub target_id: String,
    pub action: String,
    pub field: Option<String>,
    pub old_value: Option<String>,
    pub new_value: Option<String>,
    pub session_id: Option<i64>,
    pub branch: Option<String>,
    pub at: String,
    pub reverted_at: Option<String>,
}

/// What an event of an item is about, as `events.target_type` and
/// `target_id` hold it. Its [`Display`](std::fmt::Display) is the
/// `target_id` the store writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventTarget<'a> {
    /// `N`.
    Item(i64),
    /// `src:dst:kind`.
    Link { src: i64, dst: i64, kind: LinkKind },
    /// `N:kind:value`, whose value may hold a `:` too.
    Ref {
        item: i64,
        kind: RefKind,
        value: &'a str,
    },
    /// `N:topic`.
    Tag { item: i64, name: &'a str },
}

impl<'a> EventTarget<'a> {
    /// `None` for an event of something else (a rule, a session, a topic),
    /// or a target written otherwise.
    pub fn parse(target_type: &str, target_id: &'a str) -> Option<Self> {
        let mut parts = target_id.splitn(3, ':');
        Some(match target_type {
            "item" => Self::Item(target_id.parse().ok()?),
            "link" => Self::Link {
                src: parts.next()?.parse().ok()?,
                dst: parts.next()?.parse().ok()?,
                kind: parts.next()?.parse().ok()?,
            },
            "ref" => Self::Ref {
                item: parts.next()?.parse().ok()?,
                kind: parts.next()?.parse().ok()?,
                value: parts.next()?,
            },
            "tag" => {
                let (item, name) = target_id.split_once(':')?;
                Self::Tag {
                    item: item.parse().ok()?,
                    name,
                }
            }
            _ => return None,
        })
    }

    /// The item it changes: of a link, the one it goes from.
    pub fn item(self) -> i64 {
        match self {
            Self::Item(item)
            | Self::Link { src: item, .. }
            | Self::Ref { item, .. }
            | Self::Tag { item, .. } => item,
        }
    }
}

impl std::fmt::Display for EventTarget<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Item(item) => write!(f, "{item}"),
            Self::Link { src, dst, kind } => write!(f, "{src}:{dst}:{kind}"),
            Self::Ref { item, kind, value } => write!(f, "{item}:{kind}:{value}"),
            Self::Tag { item, name } => write!(f, "{item}:{name}"),
        }
    }
}

/// What the owner did at a terminal, by [`Event::at_terminal`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AtTerminal {
    /// Approved work in review.
    Approved,
    /// Answered a question, or released what they had told to wait.
    Answered,
}

impl AtTerminal {
    /// As the history says it.
    pub fn said(self) -> &'static str {
        match self {
            AtTerminal::Approved => "approved at the terminal, no session",
            AtTerminal::Answered => "answered at the terminal, no session",
        }
    }
}

impl Event {
    /// Where an approval or an owner's answer came from when a `nomd` with
    /// no session gave it (#593). It passes for the owner, but an agent
    /// that runs `nomd` without its session's variable does too: the item
    /// says it, so that it shows.
    pub const AT_TERMINAL: &'static str = "terminal, no session";

    /// How the text of an approval by the owner begins, and those of their
    /// answer and of their go-ahead, up to where it was given:
    /// [`Event::at_terminal`] finds it by them, in what is already written
    /// too.
    pub(crate) const REVIEWED: &'static str = "Reviewed by the owner (";
    pub(crate) const ANSWERED: &'static str = "Owner's answer (";
    pub(crate) const RELEASED: &'static str = "Released by the owner (";

    /// What it is about, when that is an item, or a link, reference or topic
    /// of one.
    pub fn target(&self) -> Option<EventTarget<'_>> {
        EventTarget::parse(&self.target_type, &self.target_id)
    }

    /// Whether this status change is an approval or an owner's answer
    /// given at a terminal, with no session (#593). Read from what the same
    /// write added after it in `events` (the item's, oldest first): the
    /// `Reviewed by` of the resolution, or the answer in the body.
    pub fn at_terminal(&self, events: &[Event]) -> Option<AtTerminal> {
        let is = |e: &Event, field: &str| {
            e.target_type == "item"
                && e.target_id == self.target_id
                && e.field.as_deref() == Some(field)
        };
        if self.session_id.is_some() || !is(self, "status") {
            return None;
        }
        let (did, field) = match (self.old_value.as_deref()?, self.new_value.as_deref()?) {
            ("review", "done") => (AtTerminal::Approved, "resolution"),
            ("awaiting_owner" | "blocked", _) => (AtTerminal::Answered, "body"),
            _ => return None,
        };
        let written = events
            .iter()
            .filter(|e| e.id > self.id)
            .take_while(|e| !is(e, "status"))
            .find(|e| is(e, field))?;
        let old = written.old_value.as_deref().unwrap_or_default();
        let added = written.new_value.as_deref()?.strip_prefix(old.trim_end())?;
        let heads: &[&str] = match did {
            AtTerminal::Approved => &[Self::REVIEWED],
            AtTerminal::Answered => &[Self::ANSWERED, Self::RELEASED],
        };
        let added = added.trim_start();
        let from = heads.iter().find_map(|h| added.strip_prefix(h))?;
        let (from, _) = from.split_once(')')?;
        from.ends_with(Self::AT_TERMINAL).then_some(did)
    }
}

#[derive(Debug, Clone)]
pub struct ItemDetail {
    pub item: Item,
    pub children: Vec<Item>,
    pub links: Vec<LinkInfo>,
    pub refs: Vec<(RefKind, String)>,
    pub tags: Vec<String>,
    pub events: Vec<Event>,
    /// What each return from review recorded of the priority (#659,
    /// #691), by the id of its status event in `events`: the history says
    /// it with that event. Returns recorded before schema 31 have none.
    pub returns: Vec<(i64, ReturnedPriority)>,
}

/// The priority of work around its return from review (#659):
/// [`crate::Store::return_review`] and [`crate::Store::returned_priority`].
#[derive(Debug, Clone, PartialEq)]
pub struct ReturnedPriority {
    /// The one the item had when the work came back, before the return.
    pub before: u8,
    /// The one the return left it with, that of what is left: `before`
    /// when the review kept it.
    pub after: u8,
    /// Who decided it (#691); `None` for a return recorded before schema
    /// 36, which did not say.
    pub by: Option<PriorityBy>,
}

/// Who decided the priority a return from review left to what is left
/// (#691): since the owner's change of 20/12/2026, Jev, the judge, unless
/// whoever returns the work gives one.
#[derive(Debug, Clone, PartialEq)]
pub enum PriorityBy {
    /// Given with the return: by the reviewer (`priority` in `set_status`,
    /// `--priority` in `nomd status`) or by the owner (`nomd web`).
    Given,
    /// Jev's pick, with the probability Jev gave it.
    Jev(f64),
    /// No one: the priority stayed, and why when the return knew it (no
    /// judge, Jev's failure, the item changed while Jev read it).
    Kept(Option<String>),
}

impl ReturnedPriority {
    /// What the return did to the priority, as the history says it with
    /// its status event: `priority of what is left: P1 -> P3, Jev's pick
    /// (0.72)`, `priority of what is left: P2 kept, given with the
    /// return`, `priority of what is left: P2 kept: no judge picked it
    /// (...)`.
    pub fn said(&self) -> String {
        let change = if self.before == self.after {
            format!("P{} kept", self.after)
        } else {
            format!("P{} -> P{}", self.before, self.after)
        };
        let by = match &self.by {
            None | Some(PriorityBy::Kept(None)) => String::new(),
            Some(PriorityBy::Given) => ", given with the return".to_owned(),
            Some(PriorityBy::Jev(p)) => format!(", Jev's pick ({p:.2})"),
            Some(PriorityBy::Kept(Some(why))) => format!(": {why}"),
        };
        format!("priority of what is left: {change}{by}")
    }
}

/// A task, debt or bug that would be in the to-do list but waits on other
/// items (#120): open `blocks` sources, or open children.
#[derive(Debug, Clone)]
pub struct Waiting {
    pub item: Item,
    /// Open items that block it (`src blocks item`).
    pub blockers: Vec<i64>,
    /// Its open children.
    pub children: Vec<i64>,
}

/// Replaces CLAUDE.md: a standing instruction for the agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    pub id: i64,
    /// `global`, `project` or a path glob such as `src/parser/**`.
    pub scope: String,
    pub text: String,
    pub active: bool,
    /// Injected at the start of every session, whatever the request.
    pub always: bool,
    /// What brings it at the right moment (#202), one entry each: a word
    /// or phrase of the owner's message, matched by its stems, or a
    /// pattern of the shell command the agent is about to run
    /// ([`RuleTrigger`]).
    pub triggers: Vec<RuleTrigger>,
    pub origin_branch: Option<String>,
    pub updated_at: String,
}

/// Fields to change in [`crate::Store::update_rule`] (#717); `None` leaves
/// a field alone.
#[derive(Debug, Clone, Default)]
pub struct RulePatch {
    pub text: Option<String>,
    pub scope: Option<String>,
    pub always: Option<bool>,
    /// The whole list, as [`crate::Store::set_rule_triggers`] takes it.
    pub triggers: Option<Vec<RuleTrigger>>,
    pub active: Option<bool>,
}

impl RulePatch {
    /// No field asked for: the interfaces refuse it, as with
    /// [`ItemPatch::is_empty`].
    pub fn is_empty(&self) -> bool {
        self.text.is_none()
            && self.scope.is_none()
            && self.always.is_none()
            && self.triggers.is_none()
            && self.active.is_none()
    }
}

/// One trigger of a rule (#202), stored one per line in `rules.triggers`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuleTrigger {
    /// A word or phrase of the owner's message, matched by its stems
    /// (`release` also takes `releases`; a phrase, its words in order).
    Words(String),
    /// A pattern of the shell command the agent is about to run: `*` any
    /// run of characters, `?` one (`git tag*`). Stored as `cmd:<pattern>`.
    Command(String),
}

impl RuleTrigger {
    /// The prefix of a command trigger in `rules.triggers`.
    const COMMAND_PREFIX: &'static str = "cmd:";

    /// The triggers of `words` (of the owner's message) and `commands`
    /// (patterns of the shell command), as given.
    pub fn list<S: AsRef<str>>(
        words: impl IntoIterator<Item = S>,
        commands: impl IntoIterator<Item = S>,
    ) -> Vec<RuleTrigger> {
        let words = words
            .into_iter()
            .map(|w| RuleTrigger::Words(w.as_ref().trim().to_owned()));
        let commands = commands
            .into_iter()
            .map(|c| RuleTrigger::Command(c.as_ref().trim().to_owned()));
        words.chain(commands).collect()
    }

    /// The words of `triggers`, then its command patterns: what
    /// [`RuleTrigger::list`] takes.
    pub fn split(triggers: &[RuleTrigger]) -> (Vec<&str>, Vec<&str>) {
        let (mut words, mut commands) = (Vec::new(), Vec::new());
        for t in triggers {
            match t {
                RuleTrigger::Words(w) => words.push(w.as_str()),
                RuleTrigger::Command(p) => commands.push(p.as_str()),
            }
        }
        (words, commands)
    }

    /// One stored line; `None` for a blank one.
    pub fn parse(line: &str) -> Option<RuleTrigger> {
        let line = line.trim();
        if line.is_empty() {
            return None;
        }
        Some(match line.strip_prefix(Self::COMMAND_PREFIX) {
            Some(p) if !p.trim().is_empty() => RuleTrigger::Command(p.trim().to_owned()),
            Some(_) => return None,
            None => RuleTrigger::Words(line.to_owned()),
        })
    }

    /// As stored: one line.
    pub fn stored(&self) -> String {
        match self {
            RuleTrigger::Words(w) => w.clone(),
            RuleTrigger::Command(p) => format!("{}{p}", Self::COMMAND_PREFIX),
        }
    }

    pub fn is_command(&self) -> bool {
        matches!(self, RuleTrigger::Command(_))
    }
}

impl std::fmt::Display for RuleTrigger {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RuleTrigger::Words(w) => write!(f, "\"{w}\""),
            RuleTrigger::Command(p) => write!(f, "`{p}`"),
        }
    }
}

/// One agent session: replaces HANDOFF.md.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub id: i64,
    /// `session_id` given by the agent host (Claude Code hooks).
    pub external_id: Option<String>,
    pub started_at: String,
    pub ended_at: Option<String>,
    pub summary: Option<String>,
    pub next_step: Option<String>,
    pub branch: Option<String>,
    pub commit_hash: Option<String>,
    /// When the handoff stopped being pending: a session that received it
    /// recorded its own, or it was closed by hand.
    pub taken_over_at: Option<String>,
    /// The session that took it over (`None` when closed outside one).
    pub taken_over_by: Option<i64>,
    /// Who wrote the handoff: `None` the agent; `draft` nomd, when the
    /// session ended without one; `model` a model, from the transcript.
    pub handoff_source: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_target_is_read_as_it_is_written() {
        let link = EventTarget::Link {
            src: 3,
            dst: 12,
            kind: LinkKind::Blocks,
        };
        let address = EventTarget::Ref {
            item: 12,
            kind: RefKind::Url,
            value: "https://example.com/a:b",
        };
        let topic = EventTarget::Tag {
            item: 12,
            name: "parser",
        };
        for (kind, target, written) in [
            ("item", EventTarget::Item(12), "12"),
            ("link", link, "3:12:blocks"),
            ("ref", address, "12:url:https://example.com/a:b"),
            ("tag", topic, "12:parser"),
        ] {
            assert_eq!(target.to_string(), written);
            assert_eq!(EventTarget::parse(kind, written), Some(target));
        }
        assert_eq!(link.item(), 3);
        for (kind, other) in [("ref", "1:gone:x"), ("tag", "parser"), ("rule", "1")] {
            assert_eq!(EventTarget::parse(kind, other), None, "{kind} {other}");
        }
    }
}

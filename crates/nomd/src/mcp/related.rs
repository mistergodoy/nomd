//! The decisions and notes the work on an item needs, as a call brings them, and
//! the one-line hints.

use nomd_core::Store;
use nomd_core::context::{Piece, RelatedAsk, RelatedRead};

use super::Nomd;

impl Nomd {
    /// Asks the relevance judge about what `ask` found (#97), outside the
    /// lock (seconds, #535): called between two [`Nomd::with`].
    pub(super) fn judged(ask: nomd_core::Result<RelatedAsk>) -> nomd_core::Result<RelatedRead> {
        Ok(ask?.judge(crate::relevance::from_env().as_deref()))
    }

    /// The decisions and notes the work on an item needs (#97), as `claim`
    /// lists them, recorded as brought by `via`. The call stands when the
    /// judge or the lookup fails, and says so (#418).
    pub(super) fn related(
        store: &mut Store,
        read: nomd_core::Result<RelatedRead>,
        via: &str,
    ) -> Related {
        let counter = &nomd_core::context::DEFAULT_COUNTER;
        Related::of(read.and_then(|read| store.give_related(read, via, counter)))
    }

    /// The answer of a call that claimed an item, `head`, then what `rest`
    /// adds once the judge read what is related, under the lock again. The
    /// claim is written by then: when the store cannot be used, the answer
    /// says so and stands.
    pub(super) fn after_claim(
        &self,
        head: String,
        ask: nomd_core::Result<RelatedAsk>,
        rest: impl FnOnce(&mut Store, &str, nomd_core::Result<RelatedRead>) -> nomd_core::Result<String>,
    ) -> String {
        let read = Self::judged(ask);
        self.with(false, |s| rest(s, &head, read))
            .unwrap_or_else(|e| with_note(head.trim_end().to_owned(), Some(not_looked_up(&e))))
    }

    /// The one-line hint `piece` (#221), the first time in this
    /// conversation; empty after that. One that could not be recorded is
    /// left out, the reason on stderr: the call's work stands without it.
    pub(super) fn hint(store: &mut Store, piece: Piece, via: &str, text: &str) -> String {
        store
            .hint_once(piece, via, text, &nomd_core::context::DEFAULT_COUNTER)
            .unwrap_or_else(|e| {
                eprintln!("nomd: the hint of {via} was left out: {e}");
                None
            })
            .unwrap_or_default()
    }

    /// `text`, then `hint` on a line of its own if there is one.
    pub(super) fn with_hint(text: String, hint: String) -> String {
        if hint.is_empty() {
            text
        } else {
            format!("{}\n{hint}", text.trim_end())
        }
    }
}

/// Why a call did not bring what is related to its item (#418).
fn not_looked_up(e: &dyn std::fmt::Display) -> String {
    format!(
        "the related decisions and notes could not be looked up, so there may be some (search \
         finds them): {e}"
    )
}

/// The decisions and notes related to an item, as a call brings them
/// ([`Nomd::related`]).
pub(super) struct Related {
    /// The list; empty when there is none new.
    pub(super) list: String,
    /// What went wrong (#418): the judge failed and the list is not
    /// filtered, or there is no list because the lookup failed.
    note: Option<String>,
    /// The lookup went to its end: an empty list means there is none.
    pub(super) looked: bool,
}

impl Related {
    /// For a call that does not bring them.
    pub(super) fn none() -> Self {
        Self {
            list: String::new(),
            note: None,
            looked: true,
        }
    }

    fn of(found: nomd_core::Result<nomd_core::context::Context>) -> Self {
        match found {
            Ok(c) => Self {
                list: c.text,
                note: c.judge_error.map(|e| {
                    format!("the relevance judge failed, so the related list was not filtered: {e}")
                }),
                looked: true,
            },
            Err(e) => Self {
                list: String::new(),
                note: Some(not_looked_up(&e)),
                looked: false,
            },
        }
    }

    /// The list, then the note on a line of its own.
    pub(super) fn text(self) -> String {
        match self.note {
            Some(n) if self.list.is_empty() => format!("note: {n}"),
            note => with_note(self.list.trim_end().to_owned(), note),
        }
    }
}

/// A result line plus, when the semantic check did not run, why.
pub(super) fn with_note(text: String, note: Option<String>) -> String {
    match note {
        Some(n) => format!("{text}\nnote: {n}"),
        None => text,
    }
}

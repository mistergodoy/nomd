//! `/rounds` and `/round/N` (#431): the review rounds by agents and their
//! candidates.

use std::fmt::Write as _;

use nomd_core::rounds::{Candidate, RoundKind, Verdict};
use nomd_core::{Error, Store, render};

use super::i18n::{t, tf};
use super::layout::layout;
use super::markdown::text;
use super::pieces::{empty, esc, item_link, kind_label, table, th, th_num};
use super::{Res, no_page};

/// `/rounds` (#431): the review rounds, each with where its candidates
/// stand. A round's candidates are not items until promoted: only here
/// and on `/round/N` does the owner see them.
pub(super) fn rounds(store: &Store) -> Res {
    let rounds = store.rounds(false)?;
    if rounds.is_empty() {
        let c = empty(t(
            "No review round yet: an agent opens one with nomd round open.",
        ));
        return Ok(layout(store, t("Review rounds"), "rounds", "", &c));
    }
    let mut rows = String::new();
    for r in rounds {
        let st = store.round_status(r.id)?;
        let state = match &r.closed_at {
            Some(at) => tf("closed {}", &[&esc(&render::time(at))]),
            None => t("open").to_owned(),
        };
        let kind = match r.kind {
            RoundKind::Review => String::new(),
            RoundKind::Refactor => {
                format!(" <span class=\"muted\">({})</span>", t("refactoring"))
            }
        };
        let _ = write!(
            rows,
            "<tr><td><a href=\"/round/{id}\">{id}</a></td><td>{}</td><td>{}{kind}</td><td>{state}</td>\
             <td class=\"num\">{}</td><td class=\"num\">{}</td><td class=\"num\">{}</td>\
             <td class=\"num\">{}</td></tr>",
            item_link(r.item_id),
            esc(&r.title),
            st.candidates,
            st.pending,
            st.with_verdict(Verdict::Confirmed),
            st.promoted,
            id = r.id
        );
    }
    let heads = [
        th(t("Round")),
        th(t("For")),
        th(t("Title")),
        th(t("State")),
        th_num(t("Candidates")),
        th_num(t("To check")),
        th_num(t("Confirmed")),
        th_num(t("Promoted")),
    ];
    Ok(layout(
        store,
        t("Review rounds"),
        "rounds",
        t("What review rounds by agents found: candidates out of the items until promoted."),
        &table("", &heads, &rows),
    ))
}

/// `/round/N`: a round's batches and candidates, one row each.
pub(super) fn round(store: &Store, id: i64) -> Res {
    // No such round: the page that is not there.
    let st = store.round_status(id).map_err(|e| match e {
        Error::Invalid(_) => no_page(),
        e => e,
    })?;
    let r = &st.round;
    let mut c = format!(
        "<p class=\"count-line\">{}</p>",
        tf(
            "For {}, opened {} by {}; {} candidate(s), {} to check, {} promoted, {} confirmed to \
             promote.",
            &[
                &item_link(r.item_id),
                &esc(&render::time(&r.opened_at)),
                &esc(&r.opened_by),
                &st.candidates,
                &st.pending,
                &st.promoted,
                &st.to_promote
            ]
        )
    );
    if !st.batches.is_empty() {
        let rows: String = st
            .batches
            .iter()
            .map(|b| {
                format!(
                    "<tr><td>B{}</td><td>{}</td><td>{}</td><td class=\"num\">{}</td>\
                     <td class=\"num\">{}</td></tr>",
                    b.id,
                    esc(&b.label),
                    esc(b.holder.as_deref().unwrap_or("")),
                    b.candidates,
                    b.pending
                )
            })
            .collect();
        let heads = [
            th(t("Batch")),
            th(t("Units")),
            th(t("Held by")),
            th_num(t("Candidates")),
            th_num(t("To check")),
        ];
        let _ = write!(c, "<h2>{}</h2>{}", t("Batches"), table("", &heads, &rows));
    }
    let rows: String = store
        .candidates(id, None)?
        .iter()
        .map(candidate_row)
        .collect();
    let heads = [
        th(t("Candidate")),
        th(t("Severity")),
        th(t("Kind")),
        th(t("Title")),
        th(t("Unit")),
        th(t("Verdict")),
        th(t("Item")),
    ];
    let _ = write!(
        c,
        "<h2>{}</h2>{}",
        t("Candidates"),
        table("", &heads, &rows)
    );
    let title = match r.kind {
        RoundKind::Review => tf("Review round {}: {}", &[&r.id, &r.title]),
        RoundKind::Refactor => tf("Refactoring round {}: {}", &[&r.id, &r.title]),
    };
    Ok(layout(store, &title, "rounds", "", &c))
}

fn candidate_row(k: &Candidate) -> String {
    let verdict = match (k.verdict, k.duplicate_of, k.duplicate_item) {
        (Some(v), Some(of), _) => format!("{} C{of}", esc(v.as_str())),
        (Some(v), _, Some(item)) => format!("{} {}", esc(v.as_str()), item_link(item)),
        (Some(v), _, _) => esc(v.as_str()),
        (None, _, _) => format!("<span class=\"muted\">{}</span>", t("to check")),
    };
    let note = k
        .verdict_note
        .as_deref()
        .map(|n| format!("<br><span class=\"muted\">{}</span>", text(n)))
        .unwrap_or_default();
    let lead = if k.lead {
        format!(" <span class=\"muted\">({})</span>", t("lead"))
    } else {
        String::new()
    };
    format!(
        "<tr><td>C{}</td><td>{}</td><td>{}</td><td>{}{lead}</td><td>{}</td><td>{verdict}{note}</td>\
         <td>{}</td></tr>",
        k.id,
        esc(k.severity.as_str()),
        kind_label(k.kind),
        esc(&k.title),
        esc(k.unit_key()),
        k.item_id.map(item_link).unwrap_or_default()
    )
}

#[cfg(test)]
mod tests {
    use crate::web::tests::{get, store};

    /// #431: the rounds and a round's candidates, which are no items: the
    /// item pages never show them.
    #[test]
    fn rounds_show_their_candidates_and_the_items_do_not() {
        let mut s = store();
        assert!(get(&s, "/rounds").body.contains("No review round yet"));
        let round = s
            .open_round(1, Some("Parser review"), "orchestrator")
            .unwrap();
        let ids = s
            .add_candidates(
                round,
                &[
                    nomd_core::rounds::NewCandidate {
                        title: "Lexer drops the <last> token".into(),
                        severity: Some(nomd_core::rounds::Severity::High),
                        files: vec!["src/lexer.rs".into()],
                        ..Default::default()
                    },
                    nomd_core::rounds::NewCandidate {
                        title: "Comment parsing is slow".into(),
                        lead: true,
                        ..Default::default()
                    },
                ],
                "finder",
            )
            .unwrap();
        s.make_batches(round, 1, false).unwrap();
        s.next_batch(round, "checker-1", None).unwrap();
        let mut v = nomd_core::rounds::VerdictGiven::new(
            nomd_core::rounds::Verdict::Confirmed,
            "checker-1",
        );
        v.note = Some("Seen with #1's input".into());
        s.give_verdict(ids[0], &v).unwrap();

        let list = get(&s, "/rounds").body;
        assert!(list.contains("<a href=\"/round/1\">1</a>"), "{list}");
        assert!(list.contains("Parser review"), "{list}");
        assert!(list.contains("<a href=\"/rounds\" class=\"active\">Rounds</a>"));
        let page = get(&s, "/round/1");
        assert_eq!(page.status, 200);
        let body = page.body;
        assert!(
            body.contains("Lexer drops the &lt;last&gt; token"),
            "{body}"
        );
        assert!(body.contains("checker-1"), "{body}");
        assert!(body.contains("(lead)"), "{body}");
        assert!(body.contains("<a href=\"/item/1\">#1</a>"), "{body}");
        assert!(body.contains("to check"), "{body}");
        assert!(!get(&s, "/items?closed=1").body.contains("Lexer drops"));
        assert!(!get(&s, "/todo").body.contains("Lexer drops"));
        assert_eq!(get(&s, "/round/9").status, 404);

        let c = s.candidate(ids[0]).unwrap();
        let item = s.promotion_item(&c).unwrap();
        let (made, _) = s.promote_candidate(&c, item, |_| Ok(None)).unwrap();
        let body = get(&s, "/round/1").body;
        assert!(
            body.contains(&format!("<a href=\"/item/{0}\">#{0}</a>", made.item)),
            "{body}"
        );
    }
}

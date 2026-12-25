//! `/rounds` and `/round/N` (#431): the review rounds by agents and their
//! candidates.

use std::fmt::Write as _;

use nomd_core::{Error, Store};

use super::Res;
use super::i18n::{t, tf};
use super::layout::{esc, kind_label, layout};
use super::markdown::text;

/// `/rounds` (#431): the review rounds, each with where its candidates
/// stand. A round's candidates are not items until promoted: only here
/// and on `/round/N` does the owner see them.
pub(super) fn rounds(store: &Store) -> Res {
    let rounds = store.rounds(false)?;
    if rounds.is_empty() {
        let c = format!(
            "<p class=\"empty\">{}</p>",
            t("No review round yet: an agent opens one with nomd round open.")
        );
        return Ok(layout(store, t("Review rounds"), "rounds", "", &c));
    }
    let mut c = format!(
        "<table><thead><tr><th>{}</th><th>{}</th><th>{}</th><th>{}</th>\
         <th class=\"num\">{}</th><th class=\"num\">{}</th><th class=\"num\">{}</th>\
         <th class=\"num\">{}</th></tr></thead><tbody>",
        t("Round"),
        t("For"),
        t("Title"),
        t("State"),
        t("Candidates"),
        t("To check"),
        t("Confirmed"),
        t("Promoted")
    );
    for r in rounds {
        let st = store.round_status(r.id)?;
        let state = match &r.closed_at {
            Some(at) => tf("closed {}", &[&esc(at)]),
            None => t("open").to_owned(),
        };
        let _ = write!(
            c,
            "<tr><td><a href=\"/round/{id}\">{id}</a></td><td>{}</td><td>{}</td><td>{state}</td>\
             <td class=\"num\">{}</td><td class=\"num\">{}</td><td class=\"num\">{}</td>\
             <td class=\"num\">{}</td></tr>",
            text(&format!("#{}", r.item_id)),
            esc(&r.title),
            st.candidates,
            st.pending,
            st.verdicts
                .get(&nomd_core::rounds::Verdict::Confirmed)
                .copied()
                .unwrap_or(0),
            st.promoted,
            id = r.id
        );
    }
    c.push_str("</tbody></table>");
    Ok(layout(
        store,
        t("Review rounds"),
        "rounds",
        t("What review rounds by agents found: candidates out of the items until promoted."),
        &c,
    ))
}

/// `/round/N`: a round's batches and candidates, one row each.
pub(super) fn round(store: &Store, id: i64) -> Res {
    // No such round: the page that is not there.
    let st = store.round_status(id).map_err(|e| match e {
        Error::Invalid(_) => Error::Invalid(String::new()),
        e => e,
    })?;
    let r = &st.round;
    let mut c = format!(
        "<p class=\"count-line\">{}</p>",
        tf(
            "For {}, opened {} by {}; {} candidate(s), {} to check, {} promoted, {} confirmed to \
             promote.",
            &[
                &text(&format!("#{}", r.item_id)),
                &esc(&r.opened_at),
                &esc(&r.opened_by),
                &st.candidates,
                &st.pending,
                &st.promoted,
                &st.to_promote
            ]
        )
    );
    if !st.batches.is_empty() {
        let _ = write!(
            c,
            "<h2>{}</h2><table><thead><tr><th>{}</th><th>{}</th><th>{}</th>\
             <th class=\"num\">{}</th><th class=\"num\">{}</th></tr></thead><tbody>",
            t("Batches"),
            t("Batch"),
            t("Units"),
            t("Held by"),
            t("Candidates"),
            t("To check")
        );
        for b in &st.batches {
            let _ = write!(
                c,
                "<tr><td>B{}</td><td>{}</td><td>{}</td><td class=\"num\">{}</td>\
                 <td class=\"num\">{}</td></tr>",
                b.id,
                esc(&b.label),
                esc(b.holder.as_deref().unwrap_or("")),
                b.candidates,
                b.pending
            );
        }
        c.push_str("</tbody></table>");
    }
    let _ = write!(
        c,
        "<h2>{}</h2><table><thead><tr><th>{}</th><th>{}</th><th>{}</th><th>{}</th><th>{}</th>\
         <th>{}</th><th>{}</th></tr></thead><tbody>",
        t("Candidates"),
        t("Candidate"),
        t("Severity"),
        t("Kind"),
        t("Title"),
        t("Unit"),
        t("Verdict"),
        t("Item")
    );
    for k in store.candidates(id, None)? {
        let verdict = match (k.verdict, k.duplicate_of, k.duplicate_item) {
            (Some(v), Some(of), _) => format!("{} C{of}", esc(v.as_str())),
            (Some(v), _, Some(item)) => {
                format!("{} {}", esc(v.as_str()), text(&format!("#{item}")))
            }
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
        let _ = write!(
            c,
            "<tr><td>C{}</td><td>{}</td><td>{}</td><td>{}{lead}</td><td>{}</td><td>{verdict}{note}</td>\
             <td>{}</td></tr>",
            k.id,
            esc(k.severity.as_str()),
            kind_label(k.kind),
            esc(&k.title),
            esc(k.unit_key()),
            k.item_id
                .map(|i| text(&format!("#{i}")))
                .unwrap_or_default()
        );
    }
    c.push_str("</tbody></table>");
    let title = tf("Review round {}: {}", &[&r.id, &r.title]);
    Ok(layout(store, &title, "rounds", "", &c))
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
        let made = s.promote_candidate(&c, item).unwrap().item;
        let body = get(&s, "/round/1").body;
        assert!(
            body.contains(&format!("<a href=\"/item/{made}\">#{made}</a>")),
            "{body}"
        );
    }
}

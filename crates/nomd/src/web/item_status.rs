//! The status forms of an item's page (#667): the moves that fit the status it
//! is in.

use std::fmt::Write as _;

use nomd_core::{Error, Item, ReturnPriority, Status, Store};

use super::form::{hidden, item_form};
use super::i18n::{t, tf};
use super::pieces::esc;
use super::query::Params;

/// The statuses an item's page moves item `i` to (#667) from the one it
/// is in, as the CLI's `nomd status` makes them: [`status_forms`] shows
/// these, and [`status_change`] takes no other, worked out again from the
/// item as the write finds it. `review`: the item's kind needs review in
/// this project, so it is not closed as done from in progress (the agent
/// working on it submits it). What only an agent does (start, submit for
/// review, ask the owner) is not here, nor the answer to the owner's
/// question or the go-ahead on what they told to wait (#664), which
/// `/owner` takes: such an item is only discarded here.
fn status_moves(i: &Item, review: bool) -> Vec<Status> {
    let mut to = match (i.kind.is_work(), i.status) {
        (true, Status::Open) => vec![Status::Blocked],
        (true, Status::InProgress) if review => vec![Status::Open, Status::Blocked],
        (true, Status::InProgress) => vec![Status::Open, Status::Done, Status::Blocked],
        (true, Status::Blocked) if !i.waits_for_owner_release() => vec![Status::Open],
        (true, Status::Review) => vec![Status::Done, Status::InProgress, Status::Open],
        (_, Status::Done | Status::Discarded) => vec![Status::Open],
        _ => Vec::new(),
    };
    if !i.status.is_closed() {
        to.push(Status::Discarded);
    }
    to
}

/// The status moves of an item's page (#667), [`status_moves`], each a
/// form that says what status it saw (`from`): those with nothing to fill
/// in as buttons, the others each in a `<details>` with what goes with
/// them. Then the button that archives a closed item, or takes it out of the
/// archive, and the one that lets go of the claim, with the holder it saw.
pub(super) fn status_forms(i: &Item, review: bool) -> (String, String) {
    let id = i.id;
    let from = hidden("from", i.status);
    let to_hidden = |s: Status| hidden("status", s);
    let move_to = |s: Status, label: &str| {
        format!(
            "{}{from}{}<button type=\"submit\">{label}</button></form>",
            item_form(id, "status", "inline"),
            to_hidden(s)
        )
    };
    // The status goes in `fields`: a hidden one, or radios to pick it.
    let with = |label: &str, fields: &str| {
        format!(
            "<details class=\"act\"><summary>{label}</summary>{}{from}{fields}\
             <button type=\"submit\">{label}</button></form></details>",
            item_form(id, "status", "act")
        )
    };
    let input = |name: &str, placeholder: &str, required: bool| {
        format!(
            "<label class=\"wide\"><input name=\"{name}\"{} placeholder=\"{1}\" \
             aria-label=\"{1}\"></label>",
            if required { " required" } else { "" },
            esc(placeholder)
        )
    };
    let summary = |placeholder: &str| {
        format!(
            "<label class=\"wide\"><textarea name=\"summary\" rows=\"3\" required \
             placeholder=\"{0}\" aria-label=\"{0}\"></textarea></label>",
            esc(placeholder)
        )
    };
    let (mut buttons, mut forms) = (Vec::new(), Vec::new());
    for to in status_moves(i, review) {
        match (i.status, to) {
            (_, Status::Discarded) => buttons.push(move_to(to, t("Discard"))),
            (Status::Blocked, Status::Open) => buttons.push(move_to(to, t("Unblock"))),
            (Status::InProgress, Status::Open) => {
                buttons.push(move_to(to, t("Back to the to-do list")));
            }
            (Status::Done | Status::Discarded, Status::Open) => {
                buttons.push(move_to(to, t("Reopen")));
            }
            (_, Status::Blocked) => forms.push(with(
                t("Block"),
                &format!(
                    "{}{}",
                    to_hidden(to),
                    input(
                        "reason",
                        t("What it waits on, outside the project (one line)"),
                        true
                    )
                ),
            )),
            (Status::InProgress, Status::Done) => forms.push(with(
                t("Close as done"),
                &format!(
                    "{}{}{}{}",
                    to_hidden(to),
                    summary(t("What was done, fixed or implemented (commits, files)")),
                    input(
                        "notes",
                        t("Notes recorded from it, by number: 12 15"),
                        false
                    ),
                    input(
                        "no_notes",
                        t("Or why nothing in it is worth keeping"),
                        false
                    )
                ),
            )),
            (Status::Review, Status::Done) => forms.push(with(
                t("Approve"),
                &format!(
                    "{}{}{}",
                    to_hidden(to),
                    summary(t("What you checked")),
                    input(
                        "notes",
                        t("Notes the review leaves, by number (optional): 12 15"),
                        false
                    )
                ),
            )),
            // Returned to whoever submitted it or to the list: one form,
            // the status picked in it.
            (Status::Review, Status::InProgress) => {
                let mut keep = format!(
                    "<option value=\"\">{}</option>",
                    tf("keep P{}", &[&i.priority])
                );
                for p in 0..=4u8 {
                    let _ = write!(keep, "<option value=\"{p}\">P{p}</option>");
                }
                forms.push(with(
                    t("Return"),
                    &format!(
                        "{}<label class=\"choice\"><input type=\"radio\" name=\"status\" \
                         value=\"in_progress\" checked> {}</label>\
                         <label class=\"choice\"><input type=\"radio\" name=\"status\" \
                         value=\"open\"> {}</label>\
                         <label>{} <select name=\"priority\">{keep}</select></label>",
                        input(
                            "reason",
                            t("What the review found missing (one line)"),
                            true
                        ),
                        t("to whoever submitted it, if they are still on it"),
                        t("to the to-do list"),
                        t("Priority of what is left")
                    ),
                ));
            }
            _ => {}
        }
    }
    if i.status.is_closed() {
        let (what, label) = if i.archived {
            ("unarchive", t("Unarchive"))
        } else {
            ("archive", t("Archive"))
        };
        buttons.push(format!(
            "{}{from}<button type=\"submit\" class=\"quiet\">{label}</button></form>",
            item_form(id, what, "inline")
        ));
    }
    if let Some(holder) = &i.claimed_by {
        buttons.push(format!(
            "{}{}<button type=\"submit\" class=\"quiet\">{}</button></form>",
            item_form(id, "release", "inline"),
            hidden("holder", holder),
            t("Release the claim")
        ));
    }
    (buttons.concat(), forms.concat())
}

/// Refuses a form that saw item `cur` in another status than the one it is in
/// (`from`): someone changed it since the page was loaded.
pub(super) fn as_seen(cur: &Item, form: &Params) -> nomd_core::Result<()> {
    let Some(from) = form.get("from") else {
        return Err(Error::Invalid(
            "the form does not say what status it saw the item in: reload the page and send \
             it again"
                .into(),
        ));
    };
    if from != cur.status.as_str() {
        return Err(Error::Invalid(format!(
            "#{} is {} now, not {from} as this page showed it: someone changed it since the \
             page was loaded; it is shown as it is now",
            cur.id, cur.status
        )));
    }
    Ok(())
}

/// The status form of item `id`'s page (#667, [`status_forms`]): to
/// `status`, with what goes with it, as `nomd status` writes it. `from`,
/// the status the page showed, goes with it: a form made before someone
/// else moved the item is refused, not applied to what it is now. Only a
/// move the page offers from the status the item is in
/// ([`status_moves`]) is taken: the go-ahead on what the owner told to
/// wait is `/owner`'s. Run in the transaction of the write
/// ([`Store::atomically`]): the item checked is the one written.
pub(super) fn status_change(w: &mut Store, id: i64, form: &Params) -> nomd_core::Result<()> {
    let to: Status = form.get("status").unwrap_or_default().parse()?;
    let cur = w.get_item(id)?;
    as_seen(&cur, form)?;
    let review = w.review_kinds()?.contains(&cur.kind);
    if !status_moves(&cur, review).contains(&to) {
        return Err(Error::Invalid(if cur.waits_for_owner_release() {
            format!(
                "#{id} waits because the owner told it to: release it on Waiting on you \
                 (/owner), where the go-ahead goes in its body"
            )
        } else {
            format!(
                "this page does not move #{id} from {} to {to}: an agent does (nomd status \
                 {id} {to})",
                cur.status
            )
        }));
    }
    let reason = form.get("reason");
    match to {
        Status::Done => {
            let notes = form
                .get("notes")
                .unwrap_or_default()
                .split(|c: char| c == ',' || c.is_whitespace())
                .filter(|n| !n.is_empty())
                .map(|n| {
                    n.trim_start_matches('#').parse::<i64>().map_err(|_| {
                        Error::Invalid(format!("the notes are item numbers, not {n:?}"))
                    })
                })
                .collect::<nomd_core::Result<Vec<_>>>()?;
            let kept = crate::changes::kept(notes, form.get("no_notes").map(str::to_owned))?;
            w.finish_item(id, form.get("summary"), kept.as_ref())
        }
        // The priority of what is left is the owner's pick (#691): one of
        // the five, or "keep" for the one it has, a choice too. Jev picks
        // it only when an agent returns the work without one.
        Status::InProgress | Status::Open if cur.status == Status::Review => {
            let priority = form
                .get("priority")
                .map(|p| {
                    p.parse::<u8>()
                        .map_err(|_| Error::Invalid(format!("the priority is 0 to 4, not {p:?}")))
                })
                .transpose()?
                .unwrap_or(cur.priority);
            w.return_review(id, to, reason, ReturnPriority::Given(priority))
                .map(drop)
        }
        _ => w.set_status(id, to, reason),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nomd_core::{Actor, Kept, Kind, NewItem};

    use crate::web::tests::{browser_form, form_db, get, send};

    /// An item's page moves its status (#667) the ways that fit the one it
    /// is in, as `nomd status` does, and refuses a form made before
    /// someone else moved it.
    #[test]
    fn an_items_page_moves_its_status() {
        let (_dir, path) = form_db(&["Ship it", "Reviewed", "Returned", "Started"]);
        let mut w = Store::open(&path, Actor::default()).unwrap();
        for id in [2, 3] {
            w.start_item(id, "cli").unwrap();
            w.submit_review(id, Some("did it"), Some(&Kept::Nothing("small".into())))
                .unwrap();
        }
        w.start_item(4, "session-9").unwrap();
        let decision = w
            .create_item(NewItem::new(Kind::Decision, "Use SQLite"))
            .unwrap();
        drop(w);
        let read = Store::open_read_only(&path).unwrap();
        let send = |id: i64, body: &str| send(&read, &format!("/item/{id}"), body);
        let page = |id: i64| get(&read, &format!("/item/{id}")).body;
        let status = |id: i64| read.get_item(id).unwrap().status;

        // Open: block it with what it waits on, then unblock it.
        let p = page(1);
        assert!(p.contains("<summary>Block</summary>"), "{p}");
        assert!(!p.contains(">Unblock</button>"), "{p}");
        let stale = browser_form(&p, "status", 0, &[]);
        let r = send(
            1,
            &browser_form(&p, "status", 1, &[("reason", "the vendor")]),
        );
        assert_eq!(
            r.location.as_deref(),
            Some("/item/1?done=status"),
            "{}",
            r.body
        );
        let i = read.get_item(1).unwrap();
        assert_eq!(
            (i.status, i.blocked_reason.as_deref()),
            (Status::Blocked, Some("the vendor"))
        );
        let said = get(&read, "/item/1?done=status").body;
        assert!(
            said.contains("Status changed: now <span class=\"badge st-blocked\">"),
            "{said}"
        );
        // The discard of the page made while it was open: refused.
        let r = send(1, &stale);
        assert_eq!(r.status, 400);
        assert!(r.body.contains("#1 is blocked now, not open"), "{}", r.body);
        assert_eq!(status(1), Status::Blocked);
        let r = send(1, &browser_form(&page(1), "status", 0, &[]));
        assert_eq!(r.status, 303, "{}", r.body);
        assert_eq!(status(1), Status::Open);

        // In review: approved by the owner, or returned with what is
        // missing and the priority of what is left.
        let p = page(2);
        assert!(p.contains("<summary>Approve</summary>"), "{p}");
        let r = send(
            2,
            &browser_form(&p, "status", 1, &[("summary", "ran the tests")]),
        );
        assert_eq!(r.status, 303, "{}", r.body);
        let i = read.get_item(2).unwrap();
        assert_eq!(i.status, Status::Done);
        assert!(
            i.resolution
                .unwrap()
                .ends_with("Reviewed by the owner (web): ran the tests"),
        );
        let r = send(
            3,
            &browser_form(
                &page(3),
                "status",
                2,
                &[("reason", "no test"), ("status", "open"), ("priority", "3")],
            ),
        );
        assert_eq!(r.status, 303, "{}", r.body);
        let i = read.get_item(3).unwrap();
        assert_eq!(
            (i.status, i.priority, i.review_note.as_deref()),
            (Status::Open, 3, Some("no test"))
        );

        // In progress, held by a session: the claim let go, then closed
        // as done by the owner.
        let p = page(4);
        assert!(p.contains(">Release the claim</button>"), "{p}");
        let wrong = browser_form(&p, "release", 0, &[("holder", "session-8")]);
        assert_eq!(send(4, &wrong).status, 400);
        let r = send(4, &browser_form(&p, "release", 0, &[]));
        assert_eq!(
            r.location.as_deref(),
            Some("/item/4?done=release"),
            "{}",
            r.body
        );
        assert_eq!(read.get_item(4).unwrap().claimed_by, None);
        let p = page(4);
        assert!(p.contains("<summary>Close as done</summary>"), "{p}");
        // The buttons first (back to the list, discard), then the forms.
        let r = send(
            4,
            &browser_form(&p, "status", 2, &[("summary", "done by hand")]),
        );
        assert_eq!(r.status, 400, "{}", r.body);
        assert_eq!(status(4), Status::InProgress);
        let r = send(
            4,
            &browser_form(
                &p,
                "status",
                2,
                &[("summary", "done by hand"), ("no_notes", "nothing new")],
            ),
        );
        assert_eq!(r.status, 303, "{}", r.body);
        assert_eq!(status(4), Status::Done);
        assert!(page(4).contains(">Reopen</button>"));

        // A decision: discarded, and reopened.
        let p = page(decision);
        assert!(!p.contains("<summary>Block</summary>"), "{p}");
        assert_eq!(
            send(decision, &browser_form(&p, "status", 0, &[])).status,
            303
        );
        assert_eq!(status(decision), Status::Discarded);
        assert_eq!(
            send(decision, &browser_form(&page(decision), "status", 0, &[])).status,
            303
        );
        assert_eq!(status(decision), Status::Open);
        // What only an agent does is refused.
        let ask = browser_form(&page(1), "status", 0, &[("status", "awaiting_owner")]);
        assert_eq!(send(1, &ask).status, 400);
        assert_eq!(status(1), Status::Open);
    }
}

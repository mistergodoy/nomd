//! `/workflows` (#906): the project's workflows, each with the form that
//! changes its text and the one that removes it, and a form for a new one.
//! A text someone else changed since the page was made is not written over:
//! a form sent as it was shown writes nothing, and an edited one is refused
//! with the text of now and what was typed kept, as an item's is.

use std::fmt::Write as _;

use nomd_core::{Error, Store, Workflow, secrets};

use super::Res;
use super::form::{
    Refused, done, fingerprint, form_text, hidden, left_mask_input, post_form, refusal,
    refuse_left_mask, was_input,
};
use super::i18n::{t, tf};
use super::layout::layout;
use super::markdown::text;
use super::pieces::esc;
use super::query::Params;

pub(super) fn workflows(store: &Store, q: &Params, refused: Option<&Refused>) -> Res {
    let mut c = String::new();
    if let Some(r) = refused {
        c.push_str(&refusal(t("Not changed:"), &r.why));
    }
    if let Some(name) = q.get("name") {
        let name = esc(name);
        let said = match q.get("done") {
            Some("saved") => Some(tf("{} saved.", &[&name])),
            Some("same") => Some(tf("Nothing changed: the form had {} as it is.", &[&name])),
            Some("removed") => Some(tf("{} removed.", &[&name])),
            Some("back") => Some(tf("{} is back to the one nomd brings.", &[&name])),
            _ => None,
        };
        if let Some(said) = said {
            c.push_str(&done(&said));
        }
    }
    let typed = |what: &str| {
        refused
            .map(|r| r.form)
            .filter(|f| f.get("do") == Some(what))
    };
    let mut edited = typed("workflow");
    for w in store.workflows()? {
        let typed = edited.take_if(|f| f.get("name") == Some(&w.name));
        c.push_str(&card(&w, typed));
    }
    // An edit left without its card, the workflow removed meanwhile, goes
    // in the form for a new one: what was typed is not lost.
    c.push_str(&new_form(typed("new-workflow").or(edited)));
    Ok(layout(
        store,
        t("Workflows"),
        "workflows",
        t(
            "Prompts saved once instead of written again at every session. In Claude Code each is a command, /mcp__nomd__NAME (a new one, once nomd is reconnected in /mcp); elsewhere, ask the agent to follow nomd workflow show NAME.",
        ),
        &c,
    ))
}

/// The text field, with `now` or what a refused form typed, a secret in it
/// masked.
fn text_field(now: &str, typed: Option<&Params>) -> String {
    let mut out = String::new();
    let mut shown = now.to_owned();
    if let Some(form) = typed {
        let value = form_text(form.get("text").unwrap_or_default());
        let masked = secrets::mask(&value).into_owned();
        out.push_str(&left_mask_input("text", &value, &masked, form));
        shown = masked;
    }
    let _ = write!(
        out,
        "<label class=\"wide\">{} <textarea name=\"text\" rows=\"12\" required>\n{}</textarea></label>",
        t("Text"),
        esc(&shown)
    );
    out
}

/// A workflow with its forms. Refused, its field has what was typed, and the
/// text there is now is shown above it (#921).
fn card(w: &Workflow, typed: Option<&Params>) -> String {
    let mut badges = String::new();
    for (on, name) in [
        (w.built_in, t("built into nomd")),
        (w.built_in && w.saved, t("changed here")),
    ] {
        if on {
            let _ = write!(badges, " <span class=\"badge\">{name}</span>");
        }
    }
    let now = typed.map_or_else(String::new, |_| {
        format!(
            "<h3>{}</h3><div class=\"body\">{}</div>",
            t("The text as it is now"),
            text(&w.text)
        )
    });
    let mut c = format!(
        "<article class=\"card\" id=\"w-{0}\"><header><strong>{0}</strong>{badges}</header>{now}{1}{2}{3}{4}{5}\
         <button type=\"submit\">{6}</button></form>",
        esc(&w.name),
        post_form("/workflows", "edit"),
        hidden("do", "workflow"),
        hidden("name", &w.name),
        was_input("text", &fingerprint(&w.text)),
        text_field(&w.text, typed),
        t("Save")
    );
    if w.saved {
        let label = if w.built_in {
            t("Back to the one nomd brings")
        } else {
            t("Remove this workflow")
        };
        let _ = write!(
            c,
            "{}{}{}{}<button type=\"submit\">{label}</button></form>",
            post_form("/workflows", "edit"),
            hidden("do", "remove-workflow"),
            hidden("name", &w.name),
            was_input("text", &fingerprint(&w.text)),
        );
    }
    c.push_str("</article>");
    c
}

fn new_form(typed: Option<&Params>) -> String {
    let name = typed.and_then(|f| f.get("name")).unwrap_or_default();
    format!(
        "<details class=\"act\"{}><summary>{}</summary>{}{}\
         <label class=\"wide\">{} <input name=\"name\" required value=\"{}\"></label>{}\
         <button type=\"submit\">{}</button></form></details>",
        if typed.is_some() { " open" } else { "" },
        t("New workflow"),
        post_form("/workflows", "edit"),
        hidden("do", "new-workflow"),
        t("Name: lowercase letters, digits and hyphens"),
        esc(&secrets::mask(name)),
        text_field("", typed),
        t("Save")
    )
}

/// Writes what a form of `/workflows` sent through `w`, inside
/// [`Store::atomically`], and says the page to go back to.
pub(super) fn workflow_change(w: &mut Store, form: &Params) -> nomd_core::Result<String> {
    let name = form.get("name").unwrap_or_default().trim().to_owned();
    let text = form_text(form.get("text").unwrap_or_default());
    let done = match form.get("do") {
        Some("new-workflow") => {
            if w.workflows()?.iter().any(|x| x.name == name) {
                return Err(Error::Invalid(format!(
                    "there is already a workflow {name}: change it in its own form"
                )));
            }
            refuse_left_mask("text", &text, form)?;
            w.set_workflow(&name, &text)?;
            "saved"
        }
        Some("workflow") => {
            let Some(now) = w.workflows()?.into_iter().find(|x| x.name == name) else {
                return Err(Error::Invalid(format!(
                    "someone removed the workflow {name} since this page was loaded (an agent, or \
                     another tab): what you typed is in the form for a new one; send it to save \
                     it again"
                )));
            };
            // Sent as the page showed it, the owner did not edit it: what
            // someone else wrote since stays (#921), as in a rule's form.
            if now.text == text || form.was("text") == Some(&fingerprint(&text)) {
                "same"
            } else {
                unchanged_since(
                    &now,
                    form,
                    "its text is shown as it is now, and what you typed is still in its form; \
                     send it again to write yours over it",
                )?;
                refuse_left_mask("text", &text, form)?;
                w.set_workflow(&name, &text)?;
                "saved"
            }
        }
        Some("remove-workflow") => {
            let now = w.workflow(&name)?;
            unchanged_since(
                &now,
                form,
                "it was not removed, and its text is shown as it is now; send the removal again \
                 if you still want it",
            )?;
            w.remove_workflow(&name)?;
            if now.built_in { "back" } else { "removed" }
        }
        _ => return Err(Error::Invalid("the form says nothing to do".into())),
    };
    // A name taken is a word (`Store::set_workflow`): it goes in as it is.
    Ok(format!("/workflows?done={done}&name={name}#w-{name}"))
}

/// Refuses a form made from another text than `now` has; `then`: what
/// became of it, and what to do.
fn unchanged_since(now: &Workflow, form: &Params, then: &str) -> nomd_core::Result<()> {
    if form.was("text") == Some(&fingerprint(&now.text)) {
        return Ok(());
    }
    Err(Error::Invalid(format!(
        "someone changed the workflow {} since this page was loaded (an agent, or another tab): \
         {then}",
        now.name
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use nomd_core::Actor;

    use crate::web::tests::{browser_form, form_db, get, send};

    #[test]
    fn the_workflows_page_changes_adds_and_removes_one() {
        let (_dir, path) = form_db(&[]);
        let mut w = Store::open(&path, Actor::default()).unwrap();
        let read = Store::open_read_only(&path).unwrap();
        let page = || get(&read, "/workflows").body;
        let to = |body: &str| {
            let p = send(&read, "/workflows", body);
            p.location.unwrap_or(p.body)
        };
        let first = page();
        assert_eq!(first.matches("built into nomd").count(), 2);
        assert!(!first.contains("remove-workflow"));

        assert_eq!(
            to(&browser_form(&first, "workflow", 0, &[])),
            "/workflows?done=same&name=queue#w-queue"
        );
        let mine = [("text", "One <Opus> an item.\r\nGo.")];
        assert_eq!(
            to(&browser_form(&first, "workflow", 0, &mine)),
            "/workflows?done=saved&name=queue#w-queue"
        );
        assert_eq!(
            read.workflow("queue").unwrap().text,
            "One <Opus> an item.\nGo."
        );

        // From the old page, over the text changed since: refused, kept
        // typed, and written when sent again.
        let p = send(
            &read,
            "/workflows",
            &browser_form(&first, "workflow", 0, &[("text", "Mine <b>")]),
        );
        assert_eq!(p.status, 400);
        assert!(p.body.contains("someone changed the workflow queue"));
        assert!(p.body.contains("\nMine &lt;b&gt;</textarea>"), "{}", p.body);
        to(&browser_form(&p.body, "workflow", 0, &[]));
        assert_eq!(read.workflow("queue").unwrap().text, "Mine <b>");

        // One removed under a page that shows another text stays.
        let old = page();
        w.set_workflow("queue", "An agent's").unwrap();
        assert!(to(&browser_form(&old, "remove-workflow", 0, &[])).contains("someone changed"));
        assert_eq!(
            to(&browser_form(&page(), "remove-workflow", 0, &[])),
            "/workflows?done=back&name=queue#w-queue"
        );
        assert!(!read.workflow("queue").unwrap().saved);

        // A new one; not under a name taken or with a bad one.
        let new = |name: &str, text: &str| {
            browser_form(
                &page(),
                "new-workflow",
                0,
                &[("name", name), ("text", text)],
            )
        };
        assert!(to(&new("queue", "x")).contains("already a workflow queue"));
        assert!(to(&new("A b", "x")).contains("typed as a command"));
        assert_eq!(
            to(&new("fila", "Vai.")),
            "/workflows?done=saved&name=fila#w-fila"
        );
        assert_eq!(
            to(&browser_form(&page(), "remove-workflow", 0, &[])),
            "/workflows?done=removed&name=fila#w-fila"
        );

        // One removed while it was edited: what was typed is in the form for
        // a new one, a secret masked, and sending that brings it back.
        to(&new("fila", "Vai."));
        let old = page();
        let edit = |text: &str| {
            let at = (0..3)
                .map(|n| browser_form(&old, "workflow", n, &[("text", text)]))
                .find(|f| f.contains("name=fila"));
            at.expect("the form of fila")
        };
        w.remove_workflow("fila").unwrap();
        let p = send(&read, "/workflows", &edit("password=hunter22"));
        assert_eq!(p.status, 400);
        assert!(!p.body.contains("hunter22"), "{}", p.body);
        let again = to(&browser_form(&p.body, "new-workflow", 0, &[]));
        assert!(again.contains("still has the mask"), "{again}");
        let p = send(&read, "/workflows", &edit("Vai <b>.\r\nJá."));
        assert_eq!(p.status, 400);
        assert!(p.body.contains("someone removed the workflow fila"));
        assert!(p.body.contains("<details class=\"act\" open>"));
        assert_eq!(
            to(&browser_form(&p.body, "new-workflow", 0, &[])),
            "/workflows?done=saved&name=fila#w-fila"
        );
        assert_eq!(read.workflow("fila").unwrap().text, "Vai <b>.\nJá.");

        // A secret comes back masked, and the mask is not written.
        let p = send(&read, "/workflows", &new("a", "password=hunter22"));
        assert_eq!(p.status, 400);
        assert!(!p.body.contains("hunter22"), "{}", p.body);
        let again = to(&browser_form(&p.body, "new-workflow", 0, &[]));
        assert!(again.contains("still has the mask"), "{again}");
    }

    /// A form of a page an agent's change made old (#921): sent as it was
    /// shown, it writes nothing over that change; refused, it shows the text
    /// there is now; and a removal says what is removed when it is sent again.
    #[test]
    fn an_old_page_does_not_undo_a_change_to_a_workflow() {
        let (_dir, path) = form_db(&[]);
        let mut w = Store::open(&path, Actor::default()).unwrap();
        w.set_workflow("fila", "Version A").unwrap();
        let read = Store::open_read_only(&path).unwrap();
        let page = || get(&read, "/workflows").body;
        let text = || read.workflow("fila").unwrap().text;
        let form = |page: &str, set: &[(&str, &str)]| {
            (0..3)
                .map(|n| browser_form(page, "workflow", n, set))
                .find(|f| f.contains("name=fila"))
                .expect("the form of fila")
        };
        let old = page();
        w.set_workflow("fila", "Version B, <the agent's>").unwrap();

        let p = send(&read, "/workflows", &form(&old, &[]));
        assert_eq!(
            p.location.as_deref(),
            Some("/workflows?done=same&name=fila#w-fila"),
            "{}",
            p.body
        );
        assert_eq!(text(), "Version B, <the agent's>");

        // Edited, it is refused beside the text of now, and sent again is
        // written over it.
        let now = "<div class=\"body\">Version B, &lt;the agent&#39;s&gt;</div>";
        assert!(!page().contains(now));
        let p = send(&read, "/workflows", &form(&old, &[("text", "Mine")]));
        assert_eq!(p.status, 400);
        assert!(p.body.contains(now), "{}", p.body);
        assert!(p.body.contains("\nMine</textarea>"), "{}", p.body);
        assert_eq!(p.body.matches("The text as it is now").count(), 1);
        let p = send(&read, "/workflows", &form(&p.body, &[]));
        assert_eq!(p.status, 303, "{}", p.body);
        assert_eq!(text(), "Mine");

        // A removal typed nothing, and sent again removes.
        let p = send(
            &read,
            "/workflows",
            &browser_form(&old, "remove-workflow", 0, &[]),
        );
        assert_eq!(p.status, 400);
        assert!(p.body.contains("it was not removed"), "{}", p.body);
        assert!(!p.body.contains("what you typed"), "{}", p.body);
        assert_eq!(text(), "Mine");
        let p = send(
            &read,
            "/workflows",
            &browser_form(&p.body, "remove-workflow", 0, &[]),
        );
        assert_eq!(
            p.location.as_deref(),
            Some("/workflows?done=removed&name=fila#w-fila")
        );
    }
}

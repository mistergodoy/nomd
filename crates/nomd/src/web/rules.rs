//! `/rules`: the rules by scope, each with what brings it and the form that
//! changes it (#717).
//!
//! `/rules` (#717): each rule's text, scope, always, triggers and
//! whether it is active ([`rule_patch`], `Store::update_rule`), checked
//! against what the form was made from as an item's fields are. A new
//! rule comes from the CLI or an agent.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use nomd_core::{Error, Rule, RulePatch, RuleTrigger, Store, render, secrets};

use super::Res;
use super::form::{Refused, fingerprint, form_text, form_token, left_mask_input, refuse_left_mask};
use super::i18n::{t, tf};
use super::layout::{checked, esc, layout};
use super::markdown::text;
use super::query::Query;

pub(super) fn rules(store: &Store, q: &Query, refused: Option<&Refused>) -> Res {
    // After a refusal, the inactive ones too: the rule of the form may be
    // one, or have become one since.
    let all = q.flag("all") || refused.is_some();
    let rules = store.list_rules(all)?;
    let mut c = String::new();
    // What the form just sent did (#717), or why it was refused.
    if let Some(r) = refused {
        let _ = write!(
            c,
            "<p class=\"error\">{} {}</p>",
            t("Not changed:"),
            esc(&r.why)
        );
    }
    let rule = q.get("rule").and_then(|n| n.parse::<i64>().ok());
    if let Some(id) = rule {
        let said = match q.get("done") {
            Some("edit") => Some(tf("R{} saved.", &[&id])),
            Some("same") => Some(tf("Nothing changed: the form had R{} as it is.", &[&id])),
            _ => None,
        };
        if let Some(said) = said {
            let _ = write!(c, "<p class=\"done\">{said}</p>");
        }
    }
    let _ = write!(
        c,
        "<form class=\"filters\" method=\"get\" action=\"/rules\">\
         <label><input type=\"checkbox\" name=\"all\" value=\"1\"{}> {}</label>\
         <button>{}</button></form>",
        checked(all),
        t("Include inactive rules"),
        t("Apply")
    );
    // 0: always; 1: project and global, found by text or by their
    // triggers (#202, each card lists them); 2: by path.
    let group = |r: &Rule| match (r.always, r.scope.as_str()) {
        (true, _) => 0,
        (false, "project" | "global") => 1,
        _ => 2,
    };
    let titles = [
        "Every session (always)",
        "Project and global (found by text or by their triggers)",
        "By path (glob)",
    ];
    for (g, title) in titles.into_iter().enumerate() {
        let rs: Vec<&Rule> = rules.iter().filter(|r| group(r) == g).collect();
        if rs.is_empty() {
            continue;
        }
        let _ = write!(
            c,
            "<section><h2>{} <span class=\"count\">{}</span></h2>",
            t(title),
            rs.len()
        );
        for r in rs {
            c.push_str(&rule_card(r, &rule_form(r, q.flag("all"), refused)));
        }
        c.push_str("</section>");
    }
    if rules.is_empty() {
        let _ = write!(c, "<p class=\"empty\">{}</p>", t("No rules."));
    }
    Ok(layout(
        store,
        t("Rules"),
        "rules",
        t("Standing instructions for the agent: what AGENTS.md and CLAUDE.md used to hold."),
        &c,
    ))
}

/// The fields of a rule's edit form (#717), in its order.
const RULE_FIELDS: &[&str] = &["text", "scope", "words", "commands", "always", "active"];

/// Rule `r`'s fields as its edit form carries them (#717), a text each, as
/// `item_fields` does for an item: the triggers one per line, the words
/// of a message apart from the commands.
fn rule_fields(r: &Rule) -> BTreeMap<&'static str, String> {
    let on = |b: bool| if b { "1" } else { "" }.to_owned();
    let mut words = Vec::new();
    let mut commands = Vec::new();
    for tr in &r.triggers {
        match tr {
            RuleTrigger::Words(w) => words.push(w.as_str()),
            RuleTrigger::Command(p) => commands.push(p.as_str()),
        }
    }
    BTreeMap::from([
        ("text", form_text(&r.text)),
        ("scope", form_text(&r.scope)),
        ("words", words.join("\n")),
        ("commands", commands.join("\n")),
        ("always", on(r.always)),
        ("active", on(r.active)),
    ])
}

/// The fields of a rule its form changed (#717), as [`rule_fields`] makes
/// them: those whose text is no longer the one its `was_` fingerprint was
/// made from. One with no fingerprint was not in the form, and stays.
fn rule_typed(form: &Query) -> BTreeMap<&'static str, String> {
    RULE_FIELDS
        .iter()
        .filter_map(|&f| {
            let was = form.get(&format!("was_{f}"))?;
            let sent = form_text(form.get(f).unwrap_or_default());
            let value = match f {
                "always" | "active" => if form.flag(f) { "1" } else { "" }.to_owned(),
                "words" | "commands" => sent
                    .lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .collect::<Vec<_>>()
                    .join("\n"),
                _ => sent,
            };
            (fingerprint(&value) != was).then_some((f, value))
        })
        .collect()
}

/// What rule `r`'s edit form changes (#717), as one patch
/// ([`Store::update_rule`]): the fields the owner changed in it. One that
/// someone else changed since the page was made is refused, named, as in
/// an item's form ([`edit_patch`](super::item_edit::edit_patch)). `r` is the rule as the write finds it.
fn rule_patch(r: &Rule, form: &Query) -> nomd_core::Result<RulePatch> {
    let mut now = rule_fields(r);
    let mut patch = RulePatch::default();
    let mut changed_since = Vec::new();
    let mut triggers = false;
    for (field, value) in rule_typed(form) {
        if now[field] == value {
            continue;
        }
        if form.get(&format!("was_{field}")) != Some(&fingerprint(&now[field])) {
            changed_since.push(field);
            continue;
        }
        refuse_left_mask(field, &value, form)?;
        match field {
            "text" => patch.text = Some(value),
            "scope" => patch.scope = Some(value),
            "always" => patch.always = Some(value == "1"),
            "active" => patch.active = Some(value == "1"),
            _ => {
                triggers = true;
                now.insert(field, value);
            }
        }
    }
    if !changed_since.is_empty() {
        return Err(Error::Invalid(format!(
            "someone changed the {} of R{} since this page was loaded (an agent, or another \
             tab): the rule is shown as it is now, and what you typed is still in its form; \
             send it again to write yours over it",
            changed_since.join(", "),
            r.id
        )));
    }
    if triggers {
        let words = now["words"].lines().map(|l| RuleTrigger::Words(l.into()));
        let commands = now["commands"]
            .lines()
            .map(|l| RuleTrigger::Command(l.into()));
        patch.triggers = Some(words.chain(commands).collect());
    }
    Ok(patch)
}

/// Writes what a form of `/rules` sent (#717) through `w`, inside
/// [`Store::atomically`], and says the page to go back to, at the rule:
/// with the inactive ones if it showed them, or if the rule is one now.
pub(super) fn rule_change(w: &mut Store, form: &Query) -> nomd_core::Result<String> {
    let id = form
        .get("rule")
        .and_then(|v| v.parse::<i64>().ok())
        .ok_or_else(|| Error::Invalid("the form names no rule".into()))?;
    let find = |w: &Store| -> nomd_core::Result<Rule> {
        w.list_rules(true)?
            .into_iter()
            .find(|r| r.id == id)
            .ok_or_else(|| Error::Invalid(format!("rule {id} not found")))
    };
    let patch = rule_patch(&find(w)?, form)?;
    let done = if !patch.is_empty() && w.update_rule(id, patch)? {
        "edit"
    } else {
        "same"
    };
    let all = if form.flag("all") || !find(w)?.active {
        "all=1&"
    } else {
        ""
    };
    Ok(format!("/rules?{all}done={done}&rule={id}#r{id}"))
}

/// Rule `r`'s edit form (#717), closed until asked for. `all`: the page
/// shows the inactive rules, and does so again after the write. After a
/// refused edit of this rule, open, with what the owner typed, masked, as
/// [`edit_form`](super::item_edit::edit_form) does.
fn rule_form(r: &Rule, all: bool, refused: Option<&Refused>) -> String {
    let now = rule_fields(r);
    let typed = refused
        .map(|x| x.form)
        .filter(|f| f.get("rule") == Some(&r.id.to_string()));
    let mut shown = now.clone();
    let mut left_masks = String::new();
    if let Some(form) = typed {
        for (field, value) in rule_typed(form) {
            let masked = secrets::mask(&value).into_owned();
            left_masks.push_str(&left_mask_input(field, &value, &masked, form));
            shown.insert(field, masked);
        }
    }
    let all = all || typed.is_some_and(|f| f.flag("all"));
    let mut c = format!(
        "<details class=\"act\"{}><summary>{}</summary>\
         <form method=\"post\" action=\"/rules\" class=\"edit\">\
         <input type=\"hidden\" name=\"token\" value=\"{}\">\
         <input type=\"hidden\" name=\"do\" value=\"rule\">\
         <input type=\"hidden\" name=\"rule\" value=\"{}\">",
        if typed.is_some() { " open" } else { "" },
        t("Edit"),
        form_token(),
        r.id
    );
    if all {
        c.push_str("<input type=\"hidden\" name=\"all\" value=\"1\">");
    }
    c.push_str(&left_masks);
    for f in RULE_FIELDS {
        let _ = write!(
            c,
            "<input type=\"hidden\" name=\"was_{f}\" value=\"{}\">",
            fingerprint(&now[f])
        );
    }
    let _ = write!(
        c,
        "<label class=\"wide\">{} <textarea name=\"text\" rows=\"6\" required>\n{}</textarea></label>\
         <label class=\"wide\">{} <input name=\"scope\" required value=\"{}\"></label>\
         <label class=\"wide\">{} <textarea name=\"words\" rows=\"2\">\n{}</textarea></label>\
         <label class=\"wide\">{} <textarea name=\"commands\" rows=\"2\">\n{}</textarea></label>\
         <label><input type=\"checkbox\" name=\"always\" value=\"1\"{}> {}</label>\
         <label><input type=\"checkbox\" name=\"active\" value=\"1\"{}> {}</label>\
         <button type=\"submit\">{}</button></form></details>",
        t("Text"),
        esc(&shown["text"]),
        t("Scope: project, global or a path glob (src/parser/**)"),
        esc(&shown["scope"]),
        t("Words of a message that bring it, one per line"),
        esc(&shown["words"]),
        t(
            "Shell commands that bring it, one pattern per line (they need the hook on \
             shell commands, which this page does not install: nomd init --hooks does)"
        ),
        esc(&shown["commands"]),
        checked(shown["always"] == "1"),
        t("Always: goes into the start of every session"),
        checked(shown["active"] == "1"),
        t("Active"),
        t("Save")
    );
    c
}

/// Rule `r`, with `form` (its edit form on `/rules`, #717) at the end.
pub(super) fn rule_card(r: &Rule, form: &str) -> String {
    let mut flags = vec![format!("<span class=\"badge\">{}</span>", esc(&r.scope))];
    if r.always {
        flags.push(format!("<span class=\"badge\">{}</span>", t("always")));
    }
    if !r.active {
        flags.push(format!(
            "<span class=\"badge st-discarded\">{}</span>",
            t("inactive")
        ));
    }
    if let Some(b) = &r.origin_branch {
        flags.push(format!(
            "<span class=\"muted\">{}</span>",
            tf("on {}", &[&esc(b)])
        ));
    }
    let inactive = if r.active { "" } else { " inactive" };
    format!(
        "<article class=\"card rule{inactive}\" id=\"r{0}\"><header><strong>R{0}</strong> {1} \
         <span class=\"muted\">{2}</span></header><div class=\"body\">{3}</div>{4}{form}</article>",
        r.id,
        flags.join(" "),
        tf("updated {}", &[&esc(&render::time(&r.updated_at))]),
        text(&r.text),
        rule_triggers(&r.triggers)
    )
}

/// What brings a rule besides its scope (#202, #408), as `nomd rule ls`
/// lists it under "comes with": the words of the owner's message, quoted,
/// and the patterns of the commands, as code. One line each; nothing for
/// a rule without triggers.
fn rule_triggers(triggers: &[RuleTrigger]) -> String {
    let mut words = Vec::new();
    let mut commands = Vec::new();
    for tr in triggers {
        match tr {
            RuleTrigger::Words(w) => words.push(format!("\"{}\"", esc(w))),
            RuleTrigger::Command(p) => commands.push(format!("<code>{}</code>", esc(p))),
        }
    }
    let mut out = String::new();
    if !words.is_empty() {
        let _ = write!(
            out,
            "<div class=\"note\">{}</div>",
            tf(
                "Comes with these words in a message: {}",
                &[&words.join(", ")]
            )
        );
    }
    if !commands.is_empty() {
        let _ = write!(
            out,
            "<div class=\"note\">{}</div>",
            tf(
                "Comes before these shell commands run: {}",
                &[&commands.join(", ")]
            )
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use nomd_core::Actor;

    use crate::web::form::post;
    use crate::web::tests::{browser_form, form_db, form_headers, get, store};

    #[test]
    fn rules_group_by_scope() {
        let s = store();
        let p = get(&s, "/rules");
        assert!(p.body.contains("Every session (always)"));
        assert!(p.body.contains("By path (glob)"));
        assert!(p.body.contains("src/**"));
        assert!(!p.body.contains("Comes with"), "no rule has triggers");
    }

    /// A rule's card says what brings it, as `nomd rule ls` does (#408):
    /// the words of a message and the commands, escaped.
    #[test]
    fn rules_show_their_triggers() {
        let mut s = store();
        let id = s
            .create_rule_with(
                "project",
                "Tag releases only from main",
                false,
                &[
                    RuleTrigger::Words("release".into()),
                    RuleTrigger::Words("nova <versão>".into()),
                    RuleTrigger::Command("git tag*".into()),
                    // `&&` in quotes: a separator outside them never
                    // matches, and is refused (#332).
                    RuleTrigger::Command("gh release* '&& <x>'".into()),
                ],
            )
            .unwrap();
        let p = get(&s, "/rules");
        let card = p
            .body
            .split(&format!("<strong>R{id}</strong>"))
            .nth(1)
            .unwrap()
            .split("</article>")
            .next()
            .unwrap();
        assert!(
            card.contains(
                "Comes with these words in a message: \"release\", \"nova &lt;versão&gt;\""
            ),
            "{card}"
        );
        assert!(
            card.contains(
                "Comes before these shell commands run: <code>git tag*</code>, \
                 <code>gh release* &#39;&amp;&amp; &lt;x&gt;&#39;</code>"
            ),
            "{card}"
        );
        assert!(
            p.body
                .contains("Project and global (found by text or by their triggers)")
        );
        // The other cards say nothing of triggers, and the Start page's
        // always-on rules use the same card.
        assert_eq!(p.body.matches("Comes with").count(), 1);
        s.set_rule_triggers(1, &[RuleTrigger::Command("cargo publish*".into())])
            .unwrap();
        let p = get(&s, "/");
        assert!(
            p.body
                .contains("Comes before these shell commands run: <code>cargo publish*</code>")
        );
        let p = get(&s, "/pt/rules");
        assert!(p.body.contains(
            "Vem com estas palavras numa mensagem: \"release\", \"nova &lt;versão&gt;\""
        ));
        assert!(
            p.body
                .contains("Projeto e globais (achadas pelo texto ou pelos gatilhos)")
        );
    }

    /// A rule's edit form on `/rules` (#717): what the owner changed is
    /// written, one event per field, and the rest left as it is now, an
    /// agent's change to it included; a field both changed is refused, with
    /// what was typed kept in the form, and sending it again writes it.
    #[test]
    fn the_rules_page_edits_a_rule() {
        let (_dir, path) = form_db(&[]);
        let mut w = Store::open(&path, Actor::default()).unwrap();
        w.create_rule("project", "Another rule", false).unwrap();
        w.create_rule_with(
            "project",
            "Tag <only>\nfrom main",
            true,
            &[
                RuleTrigger::Command("git tag*".into()),
                RuleTrigger::Words("release".into()),
            ],
        )
        .unwrap();
        let read = Store::open_read_only(&path).unwrap();
        let send = |target: &str, body: &str| {
            post(
                &format!("POST {target} HTTP/1.1"),
                &form_headers(),
                body,
                7700,
                || Ok(&read),
                || Store::open(&path, Actor::default()),
            )
        };
        let rule = || {
            let rules = read.list_rules(true).unwrap();
            rules.into_iter().find(|r| r.id == 2).unwrap()
        };
        let fields = || -> Vec<String> {
            read.connection()
                .prepare(
                    "SELECT field FROM events WHERE target_type = 'rule' AND target_id = '2'
                        AND action = 'update' ORDER BY id",
                )
                .unwrap()
                .query_map([], |r| r.get(0))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap()
        };
        assert_eq!(fields(), ["triggers"]);

        // R2, always, is the first of the page. Unchanged: nothing written.
        let page = get(&read, "/rules").body;
        let p = send("/rules", &browser_form(&page, "rule", 0, &[]));
        assert_eq!(
            p.location.as_deref(),
            Some("/rules?done=same&rule=2#r2"),
            "{}",
            p.body
        );
        assert_eq!(fields(), ["triggers"]);

        // An agent changes the scope meanwhile: it stays.
        w.update_rule(
            2,
            RulePatch {
                scope: Some("global".into()),
                ..RulePatch::default()
            },
        )
        .unwrap();
        let p = send(
            "/pt/rules",
            &browser_form(
                &page,
                "rule",
                0,
                &[
                    ("text", "Tag from main\r\nwith notes"),
                    ("words", "release\r\n\r\n nova versão "),
                    ("always", ""),
                ],
            ),
        );
        assert_eq!(
            p.location.as_deref(),
            Some("/pt/rules?done=edit&rule=2#r2"),
            "{}",
            p.body
        );
        let r = rule();
        assert_eq!(r.text, "Tag from main\nwith notes");
        assert_eq!(
            (r.scope.as_str(), r.always, r.active),
            ("global", false, true)
        );
        assert_eq!(
            r.triggers,
            [
                RuleTrigger::Words("release".into()),
                RuleTrigger::Words("nova versão".into()),
                RuleTrigger::Command("git tag*".into()),
            ]
        );
        assert_eq!(
            fields(),
            ["triggers", "scope", "text", "always", "triggers"]
        );
        let after = get(&read, "/rules?done=edit&rule=2").body;
        assert!(after.contains("<p class=\"done\">R2 saved.</p>"), "{after}");

        // From the old page, the text both changed: refused, kept typed.
        let p = send(
            "/rules",
            &browser_form(&page, "rule", 0, &[("text", "Mine <b>")]),
        );
        assert_eq!(p.status, 400);
        assert!(
            p.body.contains("someone changed the text of R2"),
            "{}",
            p.body
        );
        assert!(p.body.contains("\nMine &lt;b&gt;</textarea>"), "{}", p.body);
        assert_eq!(p.body.matches("<details class=\"act\" open>").count(), 1);
        assert_eq!(rule().text, "Tag from main\nwith notes");
        // Sent again, over it. R2 is still the first: neither is
        // always now, and global comes before project.
        let p = send("/rules", &browser_form(&p.body, "rule", 0, &[]));
        assert!(p.location.is_some(), "{}", p.body);
        assert_eq!(rule().text, "Mine <b>");

        // Deactivated: the page goes back with the inactive ones.
        let page = get(&read, "/rules").body;
        let off = browser_form(&page, "rule", 0, &[("active", "")]);
        let p = send("/rules", &off);
        assert_eq!(
            p.location.as_deref(),
            Some("/rules?all=1&done=edit&rule=2#r2"),
            "{}",
            p.body
        );
        assert!(!rule().active);

        // An empty text, and a rule that is not there.
        let page = get(&read, "/rules?all=1").body;
        let p = send("/rules", &browser_form(&page, "rule", 0, &[("text", "")]));
        assert!(p.body.contains("cannot be empty"), "{}", p.body);
        let p = send("/rules", &browser_form(&page, "rule", 0, &[("rule", "9")]));
        assert!(p.body.contains("rule 9 not found"), "{}", p.body);
        // The Start page shows the always rules without the form.
        assert!(!get(&read, "/").body.contains("value=\"rule\""));
    }

    /// A rule's form refused for a secret comes back masked, and sent again
    /// as it is, is refused again: the mask is not written in the place of
    /// what was typed (#725). A mask the rule already quotes stays.
    #[test]
    fn a_mask_left_in_a_rules_form_is_not_written() {
        let (_dir, path) = form_db(&[]);
        let mut w = Store::open(&path, Actor::default()).unwrap();
        w.create_rule("project", "Shown as [secret: x]", false)
            .unwrap();
        let read = Store::open_read_only(&path).unwrap();
        let send = |body: &str| {
            post(
                "POST /rules HTTP/1.1",
                &form_headers(),
                body,
                7700,
                || Ok(&read),
                || Store::open(&path, Actor::default()),
            )
        };
        let rule = || read.list_rules(true).unwrap().remove(0);
        let before = rule();
        let page = get(&read, "/rules").body;
        for (field, typed) in [
            ("text", "Shown as [secret: x], password=hunter22"),
            ("scope", "password=hunter22"),
            ("words", "release\r\npassword=hunter22"),
            ("commands", "deploy password=hunter22"),
        ] {
            let mut p = send(&browser_form(&page, "rule", 0, &[(field, typed)]));
            assert_eq!(p.status, 400, "{field}: {}", p.body);
            assert!(p.body.contains("looks like it holds a secret"), "{field}");
            // As many times as it is sent.
            for _ in 0..2 {
                p = send(&browser_form(&p.body, "rule", 0, &[]));
                assert_eq!(p.status, 400, "{field}: {}", p.body);
                let why = format!("the {field} still has the mask");
                assert!(p.body.contains(&why), "{field}: {}", p.body);
                assert!(!p.body.contains("hunter22"), "{field}: {}", p.body);
            }
            let now = rule();
            assert_eq!(
                (&now.text, &now.scope, &now.triggers),
                (&before.text, &before.scope, &before.triggers)
            );
            if field == "text" {
                // The mask taken off, the one the text quotes kept.
                let text = "Shown as [secret: x], from the vault";
                let p = send(&browser_form(&p.body, "rule", 0, &[("text", text)]));
                assert_eq!(p.status, 303, "{}", p.body);
                assert_eq!(rule().text, text);
                w.update_rule(
                    1,
                    RulePatch {
                        text: Some(before.text.clone()),
                        ..RulePatch::default()
                    },
                )
                .unwrap();
            }
        }
        // One typed on purpose, with no refusal before, is text.
        let p = send(&browser_form(
            &page,
            "rule",
            0,
            &[("text", "Shown as [secret: x] or [secret: y]")],
        ));
        assert_eq!(p.status, 303, "{}", p.body);
    }
}

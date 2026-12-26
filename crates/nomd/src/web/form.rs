//! What the forms of the pages are made of (#591, #667): this process's token,
//! and beside each field what it was made from, to tell what the owner changed
//! in it and what someone else changed since.
//!
//! The edit form of an item or of a rule, refused, is shown again with what
//! was typed ([`Refused`]); a secret in it comes back masked, and the mask,
//! sent again, is refused, not written (#725).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{Display, Write as _};
use std::sync::OnceLock;

use nomd_core::{Error, secrets};

use super::pieces::esc;
use super::query::Params;

/// The fields of an edit form by their names, each the text it carries.
pub(super) type Fields = BTreeMap<&'static str, String>;

/// A form sent and refused (#667): why, for its page to say, and what it
/// carried, for an edit form to show again.
pub(super) struct Refused<'a> {
    pub(super) why: String,
    pub(super) form: &'a Params,
}

/// The token the forms of this process carry (#591): random, so a page of
/// another site cannot send an answer it could not read.
pub(super) fn form_token() -> &'static str {
    static TOKEN: OnceLock<String> = OnceLock::new();
    TOKEN.get_or_init(|| {
        use std::hash::{BuildHasher, Hasher};
        let mut out = String::new();
        for n in 0..2u8 {
            // A fresh random key each time (std's hash seed).
            let mut h = std::collections::hash_map::RandomState::new().build_hasher();
            h.write_u8(n);
            h.write_u32(std::process::id());
            h.write_u128(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or_default(),
            );
            let _ = write!(out, "{:016x}", h.finish());
        }
        out
    })
}

/// The start of a form of the pages: a POST to `action`, with this process's
/// token ([`form_token`]). The caller closes it.
pub(super) fn post_form(action: &str, class: &str) -> String {
    format!(
        "<form method=\"post\" action=\"{action}\" class=\"{class}\">{}",
        hidden("token", form_token())
    )
}

/// The start of a form of item `id`'s page (#667), which does `what`
/// ([`item_change`](super::item::item_change) reads it). The caller closes it.
pub(super) fn item_form(id: i64, what: &str, class: &str) -> String {
    post_form(&format!("/item/{id}"), class) + &hidden("do", what)
}

/// What a form carries unseen.
pub(super) fn hidden(name: &str, value: impl Display) -> String {
    format!(
        "<input type=\"hidden\" name=\"{name}\" value=\"{}\">",
        esc(&value.to_string())
    )
}

/// A field of many lines, `rows` of them shown. The line break after its tag
/// is not of the text: a browser drops one there, and without it would drop
/// the text's own.
pub(super) fn text_area(name: &str, label: &str, rows: u8, text: &str) -> String {
    format!(
        "<label class=\"wide\">{label} <textarea name=\"{name}\" rows=\"{rows}\">\n{}</textarea></label>",
        esc(text)
    )
}

/// What the page shows of the form just refused: that it was not taken
/// (`label`), and why.
pub(super) fn refusal(label: &str, why: &str) -> String {
    format!("<p class=\"error\">{label} {}</p>", esc(why))
}

/// What the page shows of the form just taken: what it did (HTML).
pub(super) fn done(said: &str) -> String {
    format!("<p class=\"done\">{said}</p>")
}

/// A text of a form as the item's field reads (#667): a browser sends the
/// line breaks of a `<textarea>` as CRLF, and a value comes trimmed, as the
/// store keeps it.
pub(super) fn form_text(s: &str) -> String {
    s.replace("\r\n", "\n")
        .replace('\r', "\n")
        .trim()
        .to_owned()
}

/// A box as the text of its field: what it sends when checked, nothing when
/// not.
pub(super) fn box_value(on: bool) -> String {
    if on { "1" } else { "" }.to_owned()
}

/// Lines as a set: sorted, without repeats, one per line.
pub(super) fn line_set<'a>(lines: impl Iterator<Item = &'a str>) -> String {
    lines
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>()
        .join("\n")
}

/// How many masked secrets `text` shows.
fn masks_in(text: &str) -> usize {
    text.matches(secrets::MASK_PREFIX).count()
}

/// What a refused form carries beside a text field that comes back masked
/// (#725): how many of the masks in it the owner wrote themselves (a text
/// may quote one, or hold one from an import), for [`refuse_left_mask`] to
/// tell those that stand for a secret they typed. `value` is the field as
/// sent and `masked` as shown again. The number stays until the form is
/// taken: sent again as it came, the masks are plain text. Empty when no
/// secret was masked.
pub(super) fn left_mask_input(field: &str, value: &str, masked: &str, form: &Params) -> String {
    let key = format!("masked_{field}");
    let own = form.number::<usize>(&key).or_else(|| {
        // One that ran into a mask already there is masked with it.
        (value != masked).then(|| masks_in(value).min(masks_in(masked).saturating_sub(1)))
    });
    own.map_or_else(String::new, |n| hidden(&key, n))
}

/// Refuses a text `field` sent again with the mask a refusal put in the
/// place of a secret ([`left_mask_input`], #725): it would be written as if
/// the owner had typed it. The files of an item have their own check
/// ([`edit_patch`](super::item_edit::edit_patch)).
pub(super) fn refuse_left_mask(field: &str, value: &str, form: &Params) -> nomd_core::Result<()> {
    let own = form.number::<usize>(&format!("masked_{field}"));
    if own.is_some_and(|own| masks_in(value) > own) {
        return Err(Error::Invalid(format!(
            "the {field} still has the mask ({}…]) shown in place of a secret you typed: write \
             it without the secret, and take the mask off",
            secrets::MASK_PREFIX
        )));
    }
    Ok(())
}

/// A text as the form carries it beside a field ([`was`]), 16 hex digits,
/// keyed at random once per process: a form is this process's (another's
/// is refused by its token), and what a field holds, a file with a secret
/// included (#498), cannot be tried against it outside the process.
pub(super) fn fingerprint(text: &str) -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    static KEYS: OnceLock<RandomState> = OnceLock::new();
    let mut h = KEYS.get_or_init(RandomState::new).build_hasher();
    h.write(text.as_bytes());
    format!("{:016x}", h.finish())
}

impl Params {
    /// What a form carries beside `field` ([`was_input`]): with none, the
    /// field was not in the form.
    pub(super) fn was(&self, field: &str) -> Option<&str> {
        self.get(&format!("was_{field}"))
    }
}

/// What a form carries beside `field`, unseen: `was`, what the field was made
/// from ([`was`], or the [`fingerprint`] of its text).
pub(super) fn was_input(field: &str, was: &str) -> String {
    hidden(&format!("was_{field}"), was)
}

/// What the form carries beside a field (`was_`, #667): the fingerprint of
/// the text it shows in the field, to tell what the owner changed, then
/// that of what the item holds there, to tell what someone else changed
/// since. They differ only for files with a secret, shown masked (#498).
pub(super) fn was(shown: &str, held: &str) -> String {
    format!("{}{}", fingerprint(shown), fingerprint(held))
}

/// A `was_` sent back ([`was`]), as its two fingerprints: of what the
/// form showed and of what the item held. One that is not of this shape
/// (a form not made by the page) matches no text.
pub(super) fn was_parts(was: &str) -> (&str, &str) {
    match (was.get(..16), was.get(16..)) {
        (Some(shown), Some(held)) if held.len() == 16 => (shown, held),
        _ => ("", ""),
    }
}

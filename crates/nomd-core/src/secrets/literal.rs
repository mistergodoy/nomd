//! Whether a value in quotes after a `:` is a literal, by where its name
//! stands on the line and what comes after it (#691).
//!
//! It is one when it ends the entry of a key: the line of a name that starts
//! it (`password: "…"`, YAML, a comment after it included, `#1 …` too; on the
//! next line, indented deeper; also after the place grep prints,
//! `app.yml:12:`, #772, and after a line break written in two characters,
//! `user: bob\ntoken: '…'`, #874), or an entry in braces left open, after the `{` or a
//! `,` or starting a line in them, opened on its line or one before
//! (`nesting`: `{user: bob, password: "…"}`, `{user: bob,\n password: "…",
//! port: 5432}`). A word in quotes after a label in a sentence is prose, and
//! so is a label of a form after a name written as a sentence starts
//! (`Password: "Required"`).

use super::escapes::{before_written_line, opening_quote};
use super::nesting::Nesting;
use super::value::Assignment;

/// Where a name out of quotes stands, which tells a literal in quotes after
/// it from a word in quotes after a label in a sentence (#691).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    /// After other words: a label in a sentence.
    Prose,
    /// Starting its line, as the key of a YAML mapping: before it, only
    /// spaces, tabs and a list's `-` or `*`, and the place grep prints
    /// ([`grep_prefix`]); not in braces left open.
    Block,
    /// Starting a line of the text a string holds, after a line break written
    /// in two characters (#874: `"user: bob\ntoken: '…'"`): a key as in
    /// [`Place::Block`], whose entry the end of that string ends too.
    Written,
    /// In braces left open ([`Nesting`]), right after the `{` or a `,`: a
    /// YAML mapping in flow, an object of JS or Ruby (`{user: bob,
    /// password: "…"}`), also one opened on a line before; or starting a
    /// line in them, an entry of a mapping in flow laid out on many lines
    /// (`{user: bob,\n password: "…", port: 5432}`).
    Flow,
}

/// Where the name at byte `at` of `text` stands ([`Place`]), with what is open
/// around it read in `nesting`. It reads back only over the spaces, tabs, `-`
/// and `*` right before the name, not to the start of its line: a long line of
/// many names costs what reading it once does (the review of e8c3a09: going
/// back to the start of the line at each one made it quadratic).
///
/// A name that starts its line in braces left open is an entry of them,
/// not a key of YAML's block (the review of df63ddd: read as one first,
/// another field after its value on the line failed the end of its entry,
/// and a password of letters went to Jev as it was).
///
/// The place grep prints before a line (`app.yml:12:`, [`grep_prefix`]) is
/// not part of it: a name right after it, or after the indentation grep
/// keeps, starts the line (#772).
///
/// After a line break written in two characters, the braces open may be those
/// of the JSON that holds the string (`{"text":"…\nPassword: 'Required'"}`):
/// the name is an entry of them only if the line before ends with a `{` or a
/// `,`.
fn place_at(text: &str, at: usize, nesting: &Nesting<'_>) -> Place {
    let lead = text[..at].trim_end_matches([' ', '\t']);
    let list = lead.trim_end_matches([' ', '\t', '-', '*']);
    if let Some(before) = before_written_line(list) {
        let entry = before.trim_end_matches([' ', '\t']).ends_with(['{', ',']);
        return if entry && nesting.open_at(at) {
            Place::Flow
        } else {
            Place::Written
        };
    }
    let starts_line = starts_line(lead) || grep_prefix(lead);
    if (starts_line || lead.ends_with(['{', ','])) && nesting.open_at(at) {
        Place::Flow
    } else if starts_line {
        Place::Block
    } else {
        Place::Prose
    }
}

/// Whether what comes after `before` starts its line, but for spaces, tabs
/// and a list's `-` or `*`.
fn starts_line(before: &str) -> bool {
    let line = before.trim_end_matches([' ', '\t', '-', '*']);
    line.is_empty() || line.ends_with(['\n', '\r'])
}

/// Whether `before` is, from the start of its line, what grep prints before
/// one (#772): the number of the line, after the path of the file or not,
/// each with its `:` (`app.yml:12:`, `C:\app\app.yml:12:`, `12:`), then the
/// indentation of the line and a list's `-` or `*`. Not a path with spaces:
/// `see item 3:12: password: "…"` is a sentence. Nor a path with no number
/// (`app.yml:`), which reads as a label.
///
/// It reads back no further than the quote before, and is asked only of a
/// name with a value in quotes: a line of many names is read once.
fn grep_prefix(before: &str) -> bool {
    let line = before.trim_end_matches([' ', '\t', '-', '*']);
    let Some(numbered) = line.strip_suffix(':') else {
        return false;
    };
    let place = numbered.trim_end_matches(|c: char| c.is_ascii_digit());
    if place.len() == numbered.len() {
        return false;
    }
    if starts_line(place) {
        return true;
    }
    place.strip_suffix(':').is_some_and(|path| {
        path.char_indices()
            .rev()
            .take_while(|&(_, c)| !c.is_whitespace() && !matches!(c, '"' | '\'' | '`'))
            .last()
            .is_some_and(|(from, _)| starts_line(&path[..from]))
    })
}

/// The byte where the line of byte `at` of `text` starts.
fn line_start(text: &str, at: usize) -> usize {
    text[..at].rfind(['\n', '\r']).map_or(0, |i| i + 1)
}

/// The spaces and tabs that start the line of byte `at` of `text`.
fn indent(text: &str, at: usize) -> usize {
    let line = &text[line_start(text, at)..];
    line.len() - line.trim_start_matches([' ', '\t']).len()
}

/// Whether the value in quotes that ends at byte `end` of `text` (its
/// closing quote, or where it stops without one) ends the entry of a name
/// at `place`: the line, as a YAML value does (after it, only spaces, tabs,
/// `,` and `}`, then the end of the line or a comment after a space, `// …`
/// or `# …`); in braces, a `,` or a `}` too, before another entry (the
/// review of 2a26637: both went to Jev as they were). A line break written in
/// two characters ends the line as well, and so does, after a name on a line
/// written so, the quote that closes the string they are in (#874).
///
/// A `#` after a space starts a comment whatever follows it, as YAML reads
/// it (the review of e8c3a09: `password: "riverstone" #1 main` went as it
/// was). So prose that starts its line with a name and a word in quotes
/// followed by a reference (`token: "expired" #123 after the refresh`)
/// reads as YAML: refused, it is written again; the other way, a password
/// would go to Jev.
fn ends_entry(text: &str, end: usize, quote: char, place: Place) -> bool {
    let rest = &text[end..];
    let rest = match opening_quote(rest) {
        Some((slashes, closing)) if closing == quote => &rest[slashes + 1..],
        _ => rest,
    };
    if place == Place::Flow && rest.trim_start_matches([' ', '\t']).starts_with([',', '}']) {
        return true;
    }
    let tail = rest.trim_start_matches([' ', '\t', ',', '}']);
    let spaced = rest[..rest.len() - tail.len()].ends_with([' ', '\t']);
    let comment = tail.starts_with("//") || tail.starts_with('#');
    let slashes = tail.len() - tail.trim_start_matches('\\').len();
    tail.is_empty()
        || tail.starts_with(['\n', '\r'])
        || (slashes > 0 && tail[slashes..].starts_with(['n', 'r']))
        || (place == Place::Written && opening_quote(tail).is_some())
        || (spaced && comment)
}

/// Whether the value in quotes whose text starts at byte `body` is on a line
/// after that of its name, and not indented deeper than it. The line break may
/// be written in two characters (#874), and then so may the one before the
/// name, at byte `name_at`.
fn on_a_shallow_line(text: &str, after: usize, name_at: usize, body: usize) -> bool {
    let between = &text[after..body];
    if between.contains(['\n', '\r']) {
        return indent(text, body) <= indent(text, after);
    }
    let Some(line) = ["\\n", "\\r"]
        .iter()
        .filter_map(|line| between.rfind(line))
        .max()
    else {
        return false;
    };
    let value = between[line + 2..].trim_end_matches(['"', '\'', '\\']);
    let lead = text[..name_at].trim_end_matches([' ', '\t', '-', '*']);
    let name = &text[lead.len()..name_at];
    value.len() <= name.len() - name.trim_start_matches([' ', '\t']).len()
}

/// Whether `name` is written as the first word of a sentence: a capital,
/// then lower case letters (`Password`, `Senha`; not `password`,
/// `PASSWORD` or `Db_password`).
fn capitalized(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(char::is_uppercase)
        && !chars.as_str().is_empty()
        && chars.all(char::is_lowercase)
}

/// Whether `v` reads as a label of a form or a screen: words of letters,
/// the first one capitalized, maybe ended by `.`, `?`, `!`, `…` or `:`
/// (`Required`, `Forgot your password?`, `Mostrar senha`).
fn form_label(v: &str) -> bool {
    let words = v.trim_end_matches(['.', '?', '!', '…', ':']);
    words.chars().next().is_some_and(char::is_uppercase)
        && words
            .chars()
            .all(|c| c.is_alphabetic() || matches!(c, ' ' | '\'' | '-'))
}

/// Whether the value in quotes `v`, from byte `body` to byte `end` of `text`,
/// after a name out of quotes, is a literal by its line (#691): its name
/// stands as a key ([`Place::Block`], [`Place::Flow`], with what is open
/// around it in `nesting`) and it ends the entry ([`ends_entry`]); on the line
/// after its name, it is indented deeper, as YAML has it (a line after a
/// label, as prose lays it out, is not; nor one past a blank line, which
/// `extent` does not cross after such a name). Not a label of a form after a
/// name as a sentence starts (`Password: "Required"`, the review of 2a26637: a
/// line of prose was refused for it).
pub(super) fn literal_by_line(
    text: &str,
    after: Assignment<'_>,
    body: usize,
    end: usize,
    quote: char,
    v: &str,
    nesting: &Nesting<'_>,
) -> bool {
    let Some(name_at) = after.name_at else {
        return false;
    };
    let place = place_at(text, name_at, nesting);
    if place == Place::Prose
        || on_a_shallow_line(text, after.at, name_at, body)
        || !ends_entry(text, end, quote, place)
    {
        return false;
    }
    !(matches!(place, Place::Block | Place::Written) && capitalized(after.name) && form_label(v))
}

#[cfg(test)]
mod tests;

//! Assignments to a secret-sounding name, where their value starts, and
//! whether a value in quotes after a `:` is a literal.
//!
//! Assignments to a secret-sounding name (`password=`, `senha:`,
//! `api_key=`, `GITHUB_TOKEN=`..., in camelCase too, `clientSecret:`, and
//! `PGPASSWORD=`, #359; `pass` alone only where it is not the result of a
//! test, `PASS: TestLogin2`, `pass=12`), also in a pair after `?`, `&` or `#`
//! (a query string, a form body: `?api_key=…`, `user=bob&password=…`),
//! whose value ends at the next `&`, as that of a word's first pair does
//! when only pairs of a form follow it (`password=…&page=2`, #498), and
//! after a prefix with `:` in the word (`config:senha=…`,
//! `app.yml:12:password=…`, #690), but not after a path's `::` nor a
//! URL's `://`, nor the kind of resource an AWS ARN names
//! (`arn:aws:secretsmanager:…:secret:…`); after any of these prefixes also
//! with spaces around the separator (`config.py:12:password = …`, what
//! grep prints, #739). The value is whole (#360): in quotes,
//! up to the closing quote, spaces included, also when it starts on the
//! next line (`"password":\n  "…"`; past a blank line only after a name in
//! quotes or a `=`, not after a label of prose); out of quotes, up to the
//! next space or quote, parentheses and commas included, but not into the
//! next word that assigns to a secret name (`password=…,token=…` holds
//! two); backticks too, but those that close the code span of markdown it
//! is in, and out of quotes those that open one (a span ends with its
//! block, as CommonMark lays them out: a blank line, a heading, a list
//! item, a nested quote...; none is in code, in a fence or indented 4
//! columns). With `=` any
//! real value counts; with `:`, which prose uses too ("token: 3500",
//! "senha: pede"), the value needs letters and digits and 8 characters or
//! more, but a value in quotes counts as with `=` when its name is in
//! quotes too (`{"password":"…"}`, JSON, a dict) or it ends the entry of
//! a key: the line of a name that starts it (`password: "…"`, YAML, a
//! comment after it included, `#1 …` too; on the next line, indented
//! deeper; also after the place grep prints, `app.yml:12:`, #772), or an entry in braces left open, after the `{` or a `,` or
//! starting a line in them, opened on its line or one before, counted out
//! of strings, of comments in them and of markdown's code (`{user: bob,
//! password: "…"}`, `{user: bob,\n password: "…", port: 5432}`). That is a
//! literal, not prose (#691), unlike a word in quotes after a label in a
//! sentence, or a label of a form after a name written as a sentence
//! starts (`Password: "Required"`).
//! Out of quotes, code and prose are not a value (#283): a path, or a
//! call, an index or a generic type that takes the whole value
//! (`req.header(…)`, `os.environ[…]`, `input.password`, `std::env::var`,
//! `Option<u64>`), a keyword (`await`), a word only of letters with spaces
//! around the `=` (`token = chars / 2.2`) and, after `:`, a type name
//! (`password: Utf8String`); nor is a path a name (`token::decode`).

use super::masking::ends_escape;
use super::names::{last_name, secret_name};
use super::nesting::Nesting;
use super::value::value_span;

/// Whether `v`, given to the name `key` after `sep`, is what a test gave and
/// not a password (the review of 32fd947): `pass` alone also labels a result
/// (`--- PASS: TestLogin2 (0.00s)` of `go test -v`, `PASS: test_2.sh`) and
/// counts them (`PASS=12 WARN=0`, `pass=12,fail=3`). So after `:` it takes
/// only a value in quotes, and not after a name with capitals out of quotes
/// (`PASS: "adds 2 items"`); after `=`, out of quotes, no number. A name with
/// more before it (`DB_PASS`) is no such label.
pub(super) fn test_result(key: &str, quoted_name: bool, sep: u8, quoted: bool, v: &str) -> bool {
    // What a log may glue before the word: a line break written `\n`, and
    // the end of a terminal's color (`ESC[32mPASS`).
    let mut word = key;
    if let Some(at) = key.rfind('\\')
        && let Some((escape, rest)) = key.split_at_checked(at + 2)
        && ends_escape(escape)
    {
        word = rest;
    }
    let color = word.trim_start_matches(|c: char| c.is_ascii_digit());
    if color.len() < word.len() {
        word = color.strip_prefix('m').unwrap_or(word);
    }
    let word = word.trim_start_matches(['-', '$', '@']);
    if !word.eq_ignore_ascii_case("pass") {
        return false;
    }
    if sep == b':' {
        !quoted || (!quoted_name && word != "pass")
    } else {
        let after = v.trim_start_matches(|c: char| c.is_ascii_digit());
        !quoted && after.len() < v.len() && !after.starts_with(char::is_alphanumeric)
    }
}

/// Only spaces and quotes between a name and its separator: anything else
/// (a comma, a closing backtick, a new line) means it is not an assignment.
fn adjacent(gap: &str) -> bool {
    gap.chars().all(|c| matches!(c, ' ' | '\t' | '"' | '\''))
}

/// The values of `name=value` or `name: value` starting at token `i`
/// whose name sounds secret and whose value is real: in a word, each of its
/// pairs (#498: `?password=…&token=…` holds two), given in `named` as
/// [`named_pairs`] tells them, after the index of the word, then what the
/// separator after the word gives its last name (#739). `assigning`:
/// where the words that assign to a secret name start, each with the
/// backticks right before it ([`Assignment`]).
pub(super) fn assignments(
    text: &str,
    toks: &[(usize, &str)],
    i: usize,
    nesting: &Nesting<'_>,
    named: &[(usize, Pair)],
    assigning: &[(usize, usize)],
) -> Vec<(usize, usize)> {
    let (pos, tok) = toks[i];
    // `key=value` or `key:value` in one token, in any of its pairs.
    named
        .iter()
        .filter_map(|&(_, pair)| {
            let Pair { at, sep_at, .. } = pair;
            // The value is read in the text, past the end of the token
            // (#360); a pair further on ends at its `&`.
            let after = Assignment {
                at: pos + at + sep_at + 1,
                sep: tok.as_bytes()[at + sep_at],
                amp: pair.amp,
                until: pair.until.map(|until| pos + until),
                spaced: false,
                quoted_name: false,
                name: &tok[at..at + sep_at],
                name_at: name_place(tok, at).then_some(pos + at),
                assigning,
            };
            value_span(text, after, nesting)
        })
        .chain(assignment_spaced(text, toks, i, nesting, assigning))
        .collect()
}

/// Whether the place of the name at byte `at` of the word `tok` is read
/// ([`place_at`]): it starts the word, or comes after a `:` in it, which may
/// be that of the place grep prints before a line (`app.yml:12:password: …`,
/// #772).
fn name_place(tok: &str, at: usize) -> bool {
    at == 0 || tok[..at].ends_with(':')
}

/// The value of `name = value` or `name : value` starting at token `i`, if
/// the name sounds secret and the value is real. The name may come after a
/// prefix in its word ([`last_name`]), but is not the kind of resource of an
/// ARN ([`arn_resource`]).
fn assignment_spaced(
    text: &str,
    toks: &[(usize, &str)],
    i: usize,
    nesting: &Nesting<'_>,
    assigning: &[(usize, usize)],
) -> Option<(usize, usize)> {
    let (pos, tok) = toks[i];
    // The word itself, when all of it names a secret (`#db_password`, #750):
    // read as a prefix, what comes before its last name hid where it stands.
    let at = if !tok.contains(['=', ':']) && secret_name(tok) {
        0
    } else {
        last_name(tok)?
    };
    let name = &tok[at..];
    if secret_name(name) {
        let (spos, s) = *toks.get(i + 1)?;
        let before = &text[pos + tok.len()..spos];
        // `:=` gives a value as `=` does. A `=` may have the value glued to
        // it (`password =hunter22`, #750), but is not part of another
        // operator (`==`, `=>`, `=~`).
        let glued = s.strip_prefix('=').is_some_and(|value| {
            !value.starts_with(['=', '~']) && !text[spos + 1..].starts_with('>')
        });
        let sep_len = if s == ":=" { 2 } else { 1 };
        if (glued || s == ":" || s == ":=") && adjacent(before) {
            let rest = &text[spos + sep_len..];
            // A separator in quotes of its own is grammar, not an
            // assignment: `token "=" ( token / quoted-string )`. The quote
            // of `"key":` is the key's.
            let own = before
                .strip_suffix(['"', '\''])
                .is_some_and(|b| b.ends_with([' ', '\t']) && rest.starts_with(&before[b.len()..]));
            if own || (s == ":" && at > 0 && arn_resource(&text[..pos + at - 1])) {
                return None;
            }
            let after = Assignment {
                at: spos + sep_len,
                sep: if s == ":" { b':' } else { b'=' },
                amp: false,
                until: None,
                // With the value glued to the `=`, a word of letters reads
                // as code too.
                spaced: before.contains([' ', '\t'])
                    && (s.len() > sep_len || rest.starts_with([' ', '\t'])),
                // The quote that closes the name: `"password":`.
                quoted_name: before.starts_with(['"', '\'']),
                name,
                name_at: name_place(tok, at).then_some(pos + at),
                assigning,
            };
            return value_span(text, after, nesting);
        }
    }
    None
}

/// Where the `name=value` pairs of a word start (#281): the word itself,
/// whose value runs to its end (`password=a&b#c` is one value; but see
/// `form_value`), then what follows each `?`, `&` or `#`, up to the next
/// `&` (a query string, a form body: `user=bob&password=…`,
/// `?api_key=…&page=2`).
fn pairs(t: &str) -> impl Iterator<Item = usize> + '_ {
    std::iter::once(0).chain(t.match_indices(['?', '&', '#']).map(|(i, s)| i + s.len()))
}

/// A pair of a word whose name sounds secret ([`named_pairs`]).
#[derive(Clone, Copy)]
pub(super) struct Pair {
    /// Where it starts in the word.
    at: usize,
    /// Where its separator is in the pair, a `=` or a `:`.
    sep_at: usize,
    /// Whether its value ends at the next `&`.
    amp: bool,
    /// Where in the word its value ends at the latest, if before its end.
    until: Option<usize>,
}

/// The pairs of the word `tok`, at `pos` in `text`, whose name sounds secret: those of [`pairs`],
/// then those after a prefix ([`prefixed_pairs`]). The separator is not that
/// of a path: `token::decode` is none (#283).
///
/// In a word of more than [`MANY_PAIRS`] of them, the value of each ends
/// before the next, as after a prefix: read to the end of the word at each
/// pair, a word of many (`#senha:…#senha:…`) cost the square of its length
/// (#695).
pub(super) fn named_pairs(text: &str, pos: usize, tok: &str) -> Vec<Pair> {
    // Where the separators of a name and the `&` are, each found once: looked
    // for from each pair on, they were read to the end of the word again.
    let separators: Vec<usize> = tok.match_indices(['=', ':']).map(|(i, _)| i).collect();
    let amps: Vec<usize> = tok.match_indices('&').map(|(i, _)| i).collect();
    let next = |found: &[usize], from: usize| {
        found
            .get(found.partition_point(|&i| i < from))
            .copied()
            .unwrap_or(tok.len())
    };
    let mut out: Vec<Pair> = pairs(tok)
        .filter_map(|at| {
            let sep = next(&separators, at);
            // A pair further on ends at its `&`: its name is before it.
            if sep == tok.len() || (at > 0 && sep > next(&amps, at)) {
                return None;
            }
            let (key, rest) = (&tok[at..sep], &tok[sep..]);
            (!key.is_empty() && secret_name(key) && !rest.starts_with("::")).then_some(Pair {
                at,
                sep_at: sep - at,
                amp: at > 0,
                until: None,
            })
        })
        .collect();
    out.extend(prefixed_pairs(text, pos, tok));
    if out.len() > MANY_PAIRS {
        let mut starts: Vec<usize> = out.iter().map(|pair| pair.at).collect();
        starts.sort_unstable();
        for pair in &mut out {
            // The next one past the separator: a name may hold a `#`, after
            // which another pair starts within it.
            let after = starts.partition_point(|&at| at <= pair.at + pair.sep_at + 1);
            if let Some(&at) = starts.get(after) {
                pair.until = Some(pair.until.map_or(at - 1, |until| until.min(at - 1)));
            }
        }
    }
    out
}

/// Above how many pairs that name a secret the value of each pair of a word
/// ends before the next ([`named_pairs`]). Up to it, the value of the first
/// runs to the end of its word (`password=a&b#pwd=c` is one value): more is
/// no query string of a real page, and what reading each value costs stays
/// within this many times the word.
const MANY_PAIRS: usize = 8;

/// The pairs of the word `tok`, at `pos` in `text`, that start after a `:` in it and whose name
/// sounds secret (#690: `config:senha=…`, `1:file:password=…`), but not
/// after the `::` of a path nor the `:` of a URL's scheme, nor where an ARN
/// says its kind of resource ([`arn_resource`]). The name goes to
/// the next `=` or `:`, and holds no `?`, `&` or `#`, which start a pair of
/// their own ([`pairs`]). The value goes as far as that of the pair the `:`
/// is in: to the end of the word (but see `form_value`) or, past a `?`,
/// `&` or `#`, to the next `&`; and it ends before the next of these pairs,
/// so a word of many costs what reading it once does.
fn prefixed_pairs(text: &str, pos: usize, tok: &str) -> Vec<Pair> {
    let query = tok.find(['?', '&', '#']).unwrap_or(tok.len());
    let mut out: Vec<Pair> = Vec::new();
    for (colon, _) in tok.match_indices(':') {
        let at = colon + 1;
        let rest = &tok[at..];
        if tok[..colon].ends_with(':') || rest.starts_with(':') || rest.starts_with("//") {
            continue;
        }
        let Some(sep_at) = rest.find(['=', ':', '?', '&', '#']) else {
            continue;
        };
        let (key, value) = rest.split_at(sep_at);
        if !value.starts_with(['=', ':']) || value.starts_with("::") || !secret_name(key) {
            continue;
        }
        if value.starts_with(':') && arn_resource(&text[..pos + colon]) {
            continue;
        }
        if let Some(last) = out.last_mut() {
            last.until = Some(colon);
        }
        out.push(Pair {
            at,
            sep_at,
            amp: query < at,
            until: None,
        });
    }
    out
}

/// Whether what follows `before` and a `:` is the resource of an AWS ARN
/// (`arn:partition:service:region:account:resource`), whose first word is
/// its kind: the `secret` of `arn:aws:secretsmanager:…:secret:prod/db-…`
/// names an identifier, not a value (the review of 938d23b). Only that field:
/// a name further on, or one with `=`, is still an assignment. A field may
/// be a placeholder with `:` of its own (`${AWS::Region}`, `<account>`), and
/// with spaces and quotes (#742: `${{ env.REGION }}`, `<your region>`,
/// `{{ lookup('env', 'REGION') }}`), which out of one end the word. The
/// `arn` may come right after an escape as JSON writes it (`\narn:…`).
/// Reads back at most 256 characters, so a word of many names costs no more
/// than its length.
fn arn_resource(before: &str) -> bool {
    let mut colons = 0;
    let mut depth = 0u32;
    for (i, c) in before.char_indices().rev().take(256) {
        match c {
            '}' | '>' => depth += 1,
            '{' | '<' => depth = depth.saturating_sub(1),
            ':' if depth == 0 => {
                colons += 1;
                if colons == 4 {
                    return before[..i].strip_suffix("arn").is_some_and(|b| {
                        ends_escape(b) || !b.ends_with(|c: char| c.is_alphanumeric() || c == '_')
                    });
                }
            }
            '\n' | '\r' => return false,
            c if depth == 0 && (c.is_whitespace() || matches!(c, '"' | '\'' | '`')) => {
                return false;
            }
            _ => {}
        }
    }
    false
}

/// What a value comes after: the name it is given to and the separator, and
/// what the text around them says of where it ends and of how it is judged.
#[derive(Clone, Copy)]
pub(super) struct Assignment<'a> {
    /// The byte just after the separator: the value starts there, or past
    /// the spaces.
    pub(super) at: usize,
    /// The separator, a `=` or a `:`.
    pub(super) sep: u8,
    /// In a pair further on in a word: the value ends at the next `&`.
    pub(super) amp: bool,
    /// Where the value ends at the latest: before the next pair after a `:`
    /// in its word ([`prefixed_pairs`]).
    pub(super) until: Option<usize>,
    /// With spaces on both sides of the separator (`token = …`, not
    /// `token=…`).
    pub(super) spaced: bool,
    /// With the name in quotes (`"token":`).
    pub(super) quoted_name: bool,
    /// The name as it is written.
    pub(super) name: &'a str,
    /// The byte where the name starts, whose place ([`place_at`]) is read
    /// only when a value in quotes after `:` asks it and the name has no
    /// quotes of its own; none in a pair of a query string ([`name_place`]).
    name_at: Option<usize>,
    /// Where the words of the text that assign to a secret name start (a
    /// pair of [`named_pairs`]), in order, which a value out of quotes does
    /// not reach (`extent`), each with where the backticks right before it
    /// start (the word, if none).
    pub(super) assigning: &'a [(usize, usize)],
}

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
fn place_at(text: &str, at: usize, nesting: &Nesting<'_>) -> Place {
    let lead = text[..at].trim_end_matches([' ', '\t']);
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
/// review of 2a26637: both went to Jev as they were).
///
/// A `#` after a space starts a comment whatever follows it, as YAML reads
/// it (the review of e8c3a09: `password: "riverstone" #1 main` went as it
/// was). So prose that starts its line with a name and a word in quotes
/// followed by a reference (`token: "expired" #123 after the refresh`)
/// reads as YAML: refused, it is written again; the other way, a password
/// would go to Jev.
fn ends_entry(text: &str, end: usize, quote: char, place: Place) -> bool {
    let rest = &text[end..];
    let rest = rest.strip_prefix(quote).unwrap_or(rest);
    if place == Place::Flow && rest.trim_start_matches([' ', '\t']).starts_with([',', '}']) {
        return true;
    }
    let tail = rest.trim_start_matches([' ', '\t', ',', '}']);
    let spaced = rest[..rest.len() - tail.len()].ends_with([' ', '\t']);
    let comment = tail.starts_with("//") || tail.starts_with('#');
    tail.is_empty() || tail.starts_with(['\n', '\r']) || (spaced && comment)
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
    let place = after
        .name_at
        .map_or(Place::Prose, |at| place_at(text, at, nesting));
    let next_line = text[after.at..body].contains(['\n', '\r']);
    if place == Place::Prose
        || (next_line && indent(text, body) <= indent(text, after.at))
        || !ends_entry(text, end, quote, place)
    {
        return false;
    }
    !(place == Place::Block && capitalized(after.name) && form_label(v))
}

#[cfg(test)]
mod tests;

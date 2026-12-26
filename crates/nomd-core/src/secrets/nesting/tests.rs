use super::*;
use crate::secrets::masking::mask;
use crate::secrets::tests::{assert_linear, timed};
use crate::secrets::{refuse, scan, scan_with};

/// #691, the review of e8c3a09: whether a name stands in braces left
/// open was told by counting `{` and `}` on its line as written: a `}`
/// in a string of a field before, or a `{` on a line before with
/// another field before the name on its own, left a password of letters
/// in quotes as prose, and a `{` in markdown's code before a label in a
/// sentence made it a key. Braces are counted as code has them: not in
/// strings, in a code span only for the names in it, across lines up to
/// a blank line.
#[test]
fn braces_are_counted_out_of_strings_and_code_and_across_lines() {
    let a = "[secret: a password or token assigned to a name]";
    for (text, want) in [
        // A `}` in a string of a field before.
        (
            "{note: \"}\", password: \"riverstone\"}",
            format!("{{note: \"}}\", password: \"{a}\"}}"),
        ),
        (
            "{note: 'a } b', password: \"riverstone\"}",
            format!("{{note: 'a }} b', password: \"{a}\"}}"),
        ),
        (
            "{note: \"say \\\"}\\\"\", password: \"riverstone\"}",
            format!("{{note: \"say \\\"}}\\\"\", password: \"{a}\"}}"),
        ),
        // The `{` on a line before, another field before the name.
        (
            "{\n  user: bob, password: \"riverstone\"\n}",
            format!("{{\n  user: bob, password: \"{a}\"\n}}"),
        ),
        (
            "login({\r\n  user: \"bob\", password: \"riverstone\",\r\n})",
            format!("login({{\r\n  user: \"bob\", password: \"{a}\",\r\n}})"),
        ),
        (
            "{\n  a: {b: 1},\n  user: bob, senha: 'mesa azul'\n}",
            format!("{{\n  a: {{b: 1}},\n  user: bob, senha: '{a}'\n}}"),
        ),
        // In a code span, the braces opened in it; an apostrophe opens
        // no string.
        (
            "Use `{user: bob, password: \"riverstone\"}` there",
            format!("Use `{{user: bob, password: \"{a}\"}}` there"),
        ),
        (
            "It's {user: bob, password: \"riverstone\"}",
            format!("It's {{user: bob, password: \"{a}\"}}"),
        ),
    ] {
        assert_eq!(mask(text), want, "{text:?}");
        assert!(refuse("the body", text).is_err(), "{text:?}");
    }
    for text in [
        // A `{` in markdown's code or in quotes before a label in a
        // sentence.
        "Press `{` to open the form, password: \"Required\"",
        "Type \"{\" first, password: \"Required\"",
        "In `{a, b}` and the rest, password: \"Required\"",
        // Braces closed on a line before, or left open past a blank
        // line, in another paragraph.
        "{user: bob}\nFill in the user, password: \"Required\"",
        "Set {a, b\n\nFill in the user, password: \"Required\"",
        "Set {a, b\r\n  \r\nFill in the user, password: \"Required\"",
    ] {
        assert!(scan(text).is_empty(), "{text:?}: {:?}", scan(text));
        assert!(refuse("the title", text).is_ok(), "{text:?}");
    }
    // Assumed (the review of 8b1eecf): a backtick that none closes is
    // no code, and the `{` after it stands open on the next line as
    // written, a code span left open by mistake or not.
    let text = "See `{a\nFill in the user, password: \"Required\"";
    assert!(refuse("the title", text).is_err(), "{text:?}");
}

/// #691, the review of df63ddd: a name that starts a line of a mapping
/// in flow laid out on many lines was read as a key of YAML's block
/// before what was open around it, and with another field after its
/// value on the line the `,` failed the end of the entry: a password of
/// letters went to Jev as it was. Starting a line in braces left open,
/// it is an entry of them.
#[test]
fn a_name_that_starts_a_line_in_open_braces_is_an_entry_of_them() {
    let a = "[secret: a password or token assigned to a name]";
    for (text, want) in [
        (
            "{\n  user: bob,\n  password: \"riverstone\", host: db\n}",
            format!("{{\n  user: bob,\n  password: \"{a}\", host: db\n}}"),
        ),
        (
            "{user: bob,\n password: \"riverstone\", port: 5432}",
            format!("{{user: bob,\n password: \"{a}\", port: 5432}}"),
        ),
        (
            "login({\r\n  senha: 'mesa azul' , porta: 5432 })",
            format!("login({{\r\n  senha: '{a}' , porta: 5432 }})"),
        ),
        (
            "- {\n  - token: \"riverstone\"}",
            format!("- {{\n  - token: \"{a}\"}}"),
        ),
        // In braces it is code, not a line of a form.
        (
            "{\n  Password: \"Required\", User: bob\n}",
            format!("{{\n  Password: \"{a}\", User: bob\n}}"),
        ),
    ] {
        assert_eq!(mask(text), want, "{text:?}");
        assert!(refuse("the body", text).is_err(), "{text:?}");
    }
    for text in [
        // Not in braces, or in braces closed before or left open past a
        // blank line: the sentence goes on after the value.
        "password: \"expired\", then the refresh",
        "{user: bob}\npassword: \"expired\", then the refresh",
        "Set {a, b\n\npassword: \"expired\", then the refresh",
        "Set {a, b\r\n\r\nPassword: \"Required\"",
    ] {
        assert!(scan(text).is_empty(), "{text:?}: {:?}", scan(text));
        assert!(refuse("the title", text).is_ok(), "{text:?}");
    }
}

/// #691, the review of df63ddd: a `}` in a comment of YAML closed the
/// mapping left open, and a password after it went as prose; and a `{`
/// in a code span of two backticks was read as prose between two empty
/// spans, which made a label in a sentence after it a key. In braces
/// left open a comment runs to the end of its line, its braces none; a
/// code span closes at a run of backticks as long as the one that
/// opened it.
#[test]
fn comments_in_braces_and_code_spans_of_many_backticks() {
    let a = "[secret: a password or token assigned to a name]";
    for (text, want) in [
        (
            "{ # closes with }\n  user: bob, password: \"riverstone\" }",
            format!("{{ # closes with }}\n  user: bob, password: \"{a}\" }}"),
        ),
        (
            "{user: bob, # a } here\n host: db, password: \"riverstone\"}",
            format!("{{user: bob, # a }} here\n host: db, password: \"{a}\"}}"),
        ),
        (
            "{\n  user: bob, // see }\n  host: db, password: \"riverstone\"\n}",
            format!("{{\n  user: bob, // see }}\n  host: db, password: \"{a}\"\n}}"),
        ),
        (
            "{\t#}\n user: bob, password: \"riverstone\"}",
            format!("{{\t#}}\n user: bob, password: \"{a}\"}}"),
        ),
        // Out of braces a `#` is a reference of prose, and the braces
        // after it a mapping's.
        (
            "see #12: {user: bob, password: \"riverstone\"}",
            format!("see #12: {{user: bob, password: \"{a}\"}}"),
        ),
        // A code span of two backticks, a single one in it.
        (
            "Use ``{user: bob, password: \"riverstone\"}`` there",
            format!("Use ``{{user: bob, password: \"{a}\"}}`` there"),
        ),
        (
            "Use ``{note: `x`, password: \"riverstone\"}`` there",
            format!("Use ``{{note: `x`, password: \"{a}\"}}`` there"),
        ),
        // A comment in braces in a code span ends at the run that closes it.
        (
            "Use `{a, # }` and {user: bob, password: \"riverstone\"}",
            format!("Use `{{a, # }}` and {{user: bob, password: \"{a}\"}}"),
        ),
    ] {
        assert_eq!(mask(text), want, "{text:?}");
        assert!(refuse("the body", text).is_err(), "{text:?}");
    }
    for text in [
        // A `{` in a code span of two backticks, on the line before a
        // label in a sentence or on its line.
        "Write ``{`` to open it,\nthe user, password: \"Required\"",
        "Press ``{`` to open the form, password: \"Required\"",
        "Press `` `{` `` to open the form, password: \"Required\"",
        "In ``{a, `b` `` and the rest, password: \"Required\"",
        "In ```{a``` and the rest, password: \"Required\"",
        // In a string or after no space, a `#` or `//` is no comment:
        // the `}` after it closes the braces.
        "{note: \"a # b\"} and the user, password: \"Required\"",
        "{color: x#1} and the user, password: \"Required\"",
        "{url: http://x/} and the user, password: \"Required\"",
    ] {
        assert!(scan(text).is_empty(), "{text:?}: {:?}", scan(text));
        assert!(refuse("the title", text).is_ok(), "{text:?}");
    }
}

/// #691, the review of df63ddd: a value in quotes after `=` still read
/// where its name stood, and the braces of the whole text with it,
/// though after `=` any value in quotes counts. Only a value in quotes
/// after `:` reads them.
#[test]
fn a_value_after_an_equals_sign_does_not_read_the_braces() {
    for text in [
        "{a, token = \"hunter22\"}",
        "f(x, {y}, password=\"riverstone\")",
        "{\n  secret = 'blue sky'\n}",
        "{user=bob, api_key=\"abcd\"}",
    ] {
        let nesting = Nesting::new(text);
        assert!(!scan_with(text, &nesting).is_empty(), "{text:?}");
        assert!(nesting.read.get().is_none(), "{text:?}");
    }
    let text = "{user: bob, password: \"riverstone\"}";
    let nesting = Nesting::new(text);
    assert_eq!(scan_with(text, &nesting).len(), 1);
    assert!(nesting.read.get().is_some());
}

/// #691, the review of c050453: two backticks in a string of a mapping
/// in flow ended the string, and the `}` after them, in it, closed the
/// mapping: on the next line a password of letters went as prose (the
/// commit before masked it). In braces left open a string's backticks
/// are its own; out of braces a run still ends it, and the braces after
/// it count.
#[test]
fn backticks_in_a_string_in_braces_are_its_own() {
    let a = "[secret: a password or token assigned to a name]";
    for (text, want) in [
        (
            "{note: \"a``}\",\n password: \"riverstone\", port: 5432}",
            format!("{{note: \"a``}}\",\n password: \"{a}\", port: 5432}}"),
        ),
        (
            "{note: \"a``}\",\n user: bob, password: \"riverstone\"}",
            format!("{{note: \"a``}}\",\n user: bob, password: \"{a}\"}}"),
        ),
        (
            "{note: 'a`}', user: bob,\n password: \"riverstone\", port: 5432}",
            format!("{{note: 'a`}}', user: bob,\n password: \"{a}\", port: 5432}}"),
        ),
        (
            "{\n  note: \"```}\",\n  password: \"riverstone\", port: 5432\n}",
            format!("{{\n  note: \"```}}\",\n  password: \"{a}\", port: 5432\n}}"),
        ),
        // A run as long further on in the paragraph, in a string too.
        (
            "{note: \"a``}\",\n password: \"riverstone\", hint: \"``\"}",
            format!("{{note: \"a``}}\",\n password: \"{a}\", hint: \"``\"}}"),
        ),
        // Out of braces a run ends the string: the `{` after it opens.
        (
            "say \"hi `{user: bob, password: \"riverstone\"}",
            format!("say \"hi `{{user: bob, password: \"{a}\"}}"),
        ),
    ] {
        assert_eq!(mask(text), want, "{text:?}");
        assert!(refuse("the body", text).is_err(), "{text:?}");
    }
}

/// #691, the review of 8b1eecf: the braces opened after a backtick
/// that none closes closed with its line, as those of a code span left
/// open by mistake: in a mapping in flow with the backtick of a
/// contraction, a mapping opened in it on that line lost its depth at
/// the line break, its `}` on the next line seemed to close the outer
/// one, and a password of letters in quotes with another field after it
/// went as prose. Such a backtick changes nothing of the braces.
#[test]
fn braces_after_a_backtick_none_closes_stay_open() {
    let a = "[secret: a password or token assigned to a name]";
    for (text, want) in [
        (
            "{user: bob, note: it`s, meta: {a: 1,\n b: 2}, password: \"riverstone\", port: 5432}",
            format!(
                "{{user: bob, note: it`s, meta: {{a: 1,\n b: 2}}, password: \"{a}\", port: 5432}}"
            ),
        ),
        (
            "{user: bob, it`s {x,\n y}, senha: 'mesa azul', porta: 5432}",
            format!("{{user: bob, it`s {{x,\n y}}, senha: '{a}', porta: 5432}}"),
        ),
        // Out of braces at the backtick: the mapping opened after it.
        (
            "it`s config: {user: bob,\n password: \"riverstone\", port: 5432}",
            format!("it`s config: {{user: bob,\n password: \"{a}\", port: 5432}}"),
        ),
        (
            "See `{user: bob,\n password: \"riverstone\", port: 5432}",
            format!("See `{{user: bob,\n password: \"{a}\", port: 5432}}"),
        ),
    ] {
        assert_eq!(mask(text), want, "{text:?}");
        assert!(refuse("the body", text).is_err(), "{text:?}");
    }
}

/// #691, the review of a131fd3: out of braces a backtick that opened
/// and closed nothing still ended a string: a `{` in a quote of prose
/// after one stood open on the next line, and a label of a form after a
/// comma there was refused as an entry. Such a backtick is the string's,
/// as any character. A quote of prose that does not close (at the end of
/// its line or of the text, at a quote that reads as opening one, or
/// where a code span opens in it) was stray: the braces in it count, so a
/// mapping after a stray quote is still read as one.
#[test]
fn a_backtick_that_opens_no_span_leaves_a_string_open() {
    let a = "[secret: a password or token assigned to a name]";
    for text in [
        "Type \"it`s {\" to open it,\nthen the user, password: \"Required\"",
        "Type \"don`t press {\" here, then the user, password: \"Required\"",
        "Type 'it`s {' to open it,\nthen the user, password: \"Required\"",
    ] {
        assert!(scan(text).is_empty(), "{text:?}: {:?}", scan(text));
        assert!(refuse("the title", text).is_ok(), "{text:?}");
    }
    for (text, want) in [
        (
            "say \"hi {user: bob, password: \"riverstone\"}",
            format!("say \"hi {{user: bob, password: \"{a}\"}}"),
        ),
        (
            "say \"hi `{user: bob, password:\"riverstone\"}",
            format!("say \"hi `{{user: bob, password:\"{a}\"}}"),
        ),
        (
            "say \"hi `{user: bob,\n password: \"riverstone\", port: 5432}",
            format!("say \"hi `{{user: bob,\n password: \"{a}\", port: 5432}}"),
        ),
        (
            "say \"hi {user: bob, password: 'riverstone'}",
            format!("say \"hi {{user: bob, password: '{a}'}}"),
        ),
        (
            "say \"hi {user: bob, `x`, password: \"riverstone\"}",
            format!("say \"hi {{user: bob, `x`, password: \"{a}\"}}"),
        ),
    ] {
        assert_eq!(mask(text), want, "{text:?}");
        assert!(refuse("the body", text).is_err(), "{text:?}");
    }
    // Assumed: a `{` in a quote of prose left open at the end of its line
    // stands open on the next, and a label of a form there is refused.
    let text = "He typed \"{\nthen the user, password: \"Required\"";
    assert!(refuse("the title", text).is_err(), "{text:?}");
}

/// #691, the review of a1dd8d1: in a quote of prose, a quote opened a
/// string only before a letter or a digit: of `say "{user: bob,
/// password: "!…"}` the quote before a password that starts with a sign
/// closed the quote of prose, its `{` was dropped, and the password of
/// letters went as prose. A quote opens one before any character that is
/// no space, after a space or a sign a value follows ([`opens`]).
#[test]
fn a_quote_before_a_sign_opens_a_string() {
    let a = "[secret: a password or token assigned to a name]";
    for (text, want) in [
        (
            "say \"{user: bob, password: \"!riverstone\"}",
            format!("say \"{{user: bob, password: \"{a}\"}}"),
        ),
        (
            "say \"{user: bob, password:\"#riverstone\"}",
            format!("say \"{{user: bob, password:\"{a}\"}}"),
        ),
        (
            "say \"{user: bob, password: \"-river stone\", port: 5432}",
            format!("say \"{{user: bob, password: \"{a}\", port: 5432}}"),
        ),
    ] {
        assert_eq!(mask(text), want, "{text:?}");
        assert!(refuse("the body", text).is_err(), "{text:?}");
    }
    // Before a space after another sign, or after another sign before a
    // sign, it closes one.
    for text in [
        "Type \"{\", then the user, password: \"Required\"",
        "Type \"{ \" and then the user, password: \"Required\"",
    ] {
        assert!(scan(text).is_empty(), "{text:?}: {:?}", scan(text));
        assert!(refuse("the title", text).is_ok(), "{text:?}");
    }
    assert!(opens(' ', 'a', Some('!'), true));
    assert!(opens(':', ':', Some('#'), true));
    assert!(opens('(', '(', Some('a'), false));
    assert!(!opens('{', '{', Some(','), true));
    assert!(!opens(' ', 'a', Some(' '), true));
    assert!(!opens('a', 'a', Some('b'), true));
    assert!(!opens(' ', 'a', None, true));
}

/// #691, the review of 27c7322: in a quote of prose, a quote before a
/// space closed it, even after a sign a value follows: of `say "{user:
/// bob, password: " !…"}`, a password in quotes with a space first, the
/// `{` was dropped, and the password of letters went as prose. After
/// `:`, `=`, `,`, `(` or `[` and maybe spaces, a quote opens a string
/// before a space too ([`opens`]).
#[test]
fn a_quote_after_a_sign_opens_a_string_before_a_space() {
    let a = "[secret: a password or token assigned to a name]";
    for (text, want) in [
        (
            "say \"{user: bob, password: \" !riverstone\"}",
            format!("say \"{{user: bob, password: \" {a}\"}}"),
        ),
        (
            "say \"{user: bob, password:\" river stone\", port: 5432}",
            format!("say \"{{user: bob, password:\" {a}\", port: 5432}}"),
        ),
    ] {
        assert_eq!(mask(text), want, "{text:?}");
        assert!(refuse("the body", text).is_err(), "{text:?}");
    }
    // Not after another sign: the quote of prose closes.
    let text = "Type \"{ \" and then the user, password: \"Required\"";
    assert!(refuse("the title", text).is_ok(), "{text:?}");
    assert!(opens(' ', ':', Some(' '), true));
    assert!(opens(',', ',', Some('\t'), true));
    assert!(!opens(' ', '{', Some(' '), true));
    assert!(!opens(' ', ':', Some('\n'), true));
    assert!(!opens(' ', ':', None, true));
}

/// #691, the review of 2fdbee7: the sign before a quote counted out of
/// a mapping too, and of `the 'Config: ' {password: "…", port: 5432}
/// but isn't active` the quote after `: ` stood open past the mapping,
/// held its braces and dropped them at the apostrophe of `isn't`, which
/// closed it: the password of letters went as prose. So it did after `:`
/// with no space, before a sign (`'Config:'.`) and after `=` or `(`. Out
/// of a mapping in the quote of prose, that quote closes it ([`opens`]).
#[test]
fn a_quote_after_a_sign_out_of_a_mapping_closes_a_quote_of_prose() {
    let a = "[secret: a password or token assigned to a name]";
    for (quoted, prose) in [
        ("'Config: '", "but isn't active"),
        ("'Config:'", "but isn't active"),
        ("'Config:',", "but isn't active"),
        ("'Config:'.", "but isn't active"),
        ("'user=' or", "it isn't active"),
        ("'(' and", "it isn't active"),
    ] {
        let text = format!("The {quoted} {{password: \"riverstone\", port: 5432}} {prose}");
        let want = format!("The {quoted} {{password: \"{a}\", port: 5432}} {prose}");
        assert_eq!(mask(&text), want, "{text:?}");
        assert!(refuse("the body", &text).is_err(), "{text:?}");
    }
    // In double quotes, closed by the inches of `5"`.
    let text = "The \"Config: \" {password: 'riverstone', port: 5432} on the 5\" screen";
    let want = format!("The \"Config: \" {{password: '{a}', port: 5432}} on the 5\" screen");
    assert_eq!(mask(text), want, "{text:?}");
    // In a mapping in it, the quote after the sign opens a string, as
    // before, also once the braces before it closed and opened again.
    let text = "say \"{a: {b: 1}, password: \" riverstone\"}";
    assert_eq!(
        mask(text),
        format!("say \"{{a: {{b: 1}}, password: \" {a}\"}}")
    );
    assert!(!opens(' ', ':', Some(' '), false));
    assert!(!opens(':', ':', Some(' '), false));
    assert!(!opens(':', ':', Some('.'), false));
    for (braces, depth) in [("{}", 0), ("}}{}", 0), ("}{{}", 1)] {
        let mut held = Held::default();
        for (at, c) in braces.char_indices() {
            held.brace(at, c);
        }
        assert_eq!(held.depth, depth, "{braces:?}");
    }
}

/// #691, the review of 1c4741f: in a quote of prose, a quote after a
/// space before a sign opened a string out of a mapping too, and of
/// `The 'Config: ', followed by {password: "…", port: 5432} isn't
/// active` the quote after `: ` stood open past the mapping, held its
/// braces and dropped them at the apostrophe of `isn't`, which closed
/// it: the password of letters went as prose. The test before had the
/// space and the sign after the quote apart, not together. Out of a
/// mapping in the quote of prose, such a quote closes it ([`opens`]),
/// and the mapping after it stands open past an apostrophe in it.
#[test]
fn a_quote_after_a_space_before_a_sign_out_of_a_mapping_closes_a_quote_of_prose() {
    let a = "[secret: a password or token assigned to a name]";
    for text in [
        "The 'Config: ', followed by {password: \"riverstone\", port: 5432} isn't active",
        "The 'Config: '. Then {password: \"riverstone\", port: 5432} isn't active",
        "The 'Config: '; then {password: \"riverstone\", port: 5432} isn't active",
        "The ('Config: ') with {password: \"riverstone\", port: 5432} isn't active",
        "The 'Config: ', followed by {user: bob, it's on, password: \"riverstone\"}",
        "The \"Config: \", then {password: 'riverstone', port: 5432} on the 5\" screen",
        "The \"user= \", then {password: 'riverstone', port: 5432} on the 5\" screen",
        "The \"Config: \", then {user: bob, the 5\" one, password: 'riverstone'}",
    ] {
        assert_eq!(mask(text), text.replace("riverstone", a), "{text:?}");
        assert!(refuse("the body", text).is_err(), "{text:?}");
    }
    assert!(!opens(' ', ':', Some(','), false));
    assert!(!opens(' ', 'a', Some('!'), false));
    assert!(opens(' ', ':', Some(','), true));
    assert!(opens(' ', 'a', Some('b'), false));
}

/// #691, the review of 1c4741f: the braces of a quote of prose that
/// closed were dropped, and of `The log printed "{password: '…'}",
/// before restarting` the mapping in it was not read as one: the
/// password of letters went as prose, whatever came after the quote.
/// They count in it, from where they are, and those it left open close
/// with it ([`read_nesting`]): a label of a form after it is no entry.
#[test]
fn the_braces_of_a_quote_of_prose_count_in_it() {
    let a = "[secret: a password or token assigned to a name]";
    for text in [
        "The log printed \"{password: 'riverstone'}\", before restarting",
        "The log printed \"{password: 'riverstone'}\" before restarting",
        "The log printed '{password: \"riverstone\"}'. Then it stopped",
        "He wrote \"{user: bob, password: 'river stone', port: 5432}\" twice",
        // In a code span, closed in it or with it.
        "see `\"{password: 'riverstone'}\"` here",
        "see `\"{password: 'riverstone'}` here",
    ] {
        let want = text.replace("riverstone", a).replace("river stone", a);
        assert_eq!(mask(text), want, "{text:?}");
        assert!(refuse("the body", text).is_err(), "{text:?}");
    }
    for text in [
        "Type \"{\" or \"}\", then the user, password: \"Required\"",
        "Type '{', then the user, password: \"Required\"",
        "see `\"{` then, password: \"Required\"",
    ] {
        assert!(scan(text).is_empty(), "{text:?}: {:?}", scan(text));
        assert!(refuse("the title", text).is_ok(), "{text:?}");
    }
    assert_eq!(read_nesting("a \"{b}\" c").depths, vec![(3, 1), (5, 0)]);
    assert_eq!(read_nesting("a \"{b\" c").depths, vec![(3, 1), (5, 0)]);
}

/// #691, the review of e3ffb76: in a quote of prose, a brace in a string
/// of a mapping in it, in the other quotes, counted, and of `"{note:
/// '}', password: '…'}"` the password of letters went as prose. Such a
/// string has its own braces ([`Held::quote`]).
#[test]
fn a_string_in_a_mapping_in_a_quote_of_prose_has_its_own_braces() {
    let a = "[secret: a password or token assigned to a name]";
    for text in [
        "The log says \"Config: \", '{', then \"{note: '}', password: 'riverstone'}\", before restart",
        "The log printed \"{note: '}', password: 'riverstone'}\", before restart",
        "The log printed '{note: \"}\", password: \"riverstone\"}', before restart",
        "The log printed \"{note: 'a } b', on: '}}', password: 'riverstone', port: 5432}\" twice",
        "The log printed \"{note: 'say \"}\" x', password: 'riverstone'}\", before restart",
        // The quote of prose does not close.
        "The log printed \"{note: '}', password: 'riverstone'}, before restart",
        // An apostrophe opens no string, nor does a quote out of a
        // mapping; a stray one leaves the braces after it.
        "The log printed \"{note: it's {a: 1}, password: 'riverstone'}\" twice",
        "He said \"'tis {password: 'riverstone'}\" twice",
        "see `\"{note: '}', password: 'riverstone'}\"` here",
    ] {
        assert_eq!(mask(text), text.replace("riverstone", a), "{text:?}");
        assert!(refuse("the body", text).is_err(), "{text:?}");
    }
    assert_eq!(read_nesting("\"{a '}' b}\"").depths, vec![(1, 1), (9, 0)]);
    assert_eq!(read_nesting("\"{a '} b\"").depths, vec![(1, 1), (5, 0)]);
}

/// #691, the review of e3ffb76: a `{` that prose in quotes only names
/// made an entry of the label after a comma in the same quotes, and
/// `"Press { to expand, Password: 'Required', then click Save"` was
/// refused. Left open in a quote that closes, it counts for nothing
/// ([`named_brace`]); a mapping cut short there still counts.
#[test]
fn a_brace_that_prose_in_quotes_names_opens_no_mapping() {
    for text in [
        "The UI says \"Press { to expand, Password: 'Required', then click Save\".",
        "The UI says 'Press { to expand, Password: \"Required\", then click Save'.",
        "The UI says \"Press {, then the user, password: 'Required', then Save\".",
        "The UI says \"Press '{' to expand, password: 'Required', then Save\".",
    ] {
        assert!(scan(text).is_empty(), "{text:?}: {:?}", scan(text));
        assert!(refuse("the title", text).is_ok(), "{text:?}");
    }
    let a = "[secret: a password or token assigned to a name]";
    for text in [
        "The log printed \"{user: bob, password: 'riverstone', po...\" and stopped",
        "The log printed \"{user, password: 'riverstone', po...\" and stopped",
        "The log printed \"{password: 'riverstone', po...\" and stopped",
        "The log printed \"{'user': 1, password: 'riverstone', po...\" and stopped",
        "It says \"Press { to expand, {user: bob, password: 'riverstone'}\" there",
        "It says \"'{' or {password: 'riverstone', port: 5432}\" there",
        "It says \"'{' or {note: '}', password: 'riverstone', po...\" there",
        "It says \"Press { to expand, {user: bob, password: 'riverstone', po...\" there",
    ] {
        assert_eq!(mask(text), text.replace("riverstone", a), "{text:?}");
        assert!(refuse("the body", text).is_err(), "{text:?}");
    }
}

/// #691, the review of 4d10376: the `{` of a mapping cut short after more
/// than one word was dropped as one prose names, and the quote in a
/// regular expression opened a string, which took a `{` or a `}` after
/// it: passwords of letters went as prose, and a label after the mapping
/// was refused as an entry ([`named_brace`], [`regex_end`]).
#[test]
fn a_mapping_in_a_quote_of_prose_may_start_with_dots_and_hold_a_regex() {
    let a = "[secret: a password or token assigned to a name]";
    for text in [
        "The log printed \"{... defaults, password: 'riverstone', por...\" and stopped",
        "The log printed \"{ ... defaults, password: 'riverstone', por...\" and stopped",
        "The log printed \"dump { ... defaults, password: 'riverstone', por...\" and stopped",
        "The log printed \"{ first name, password: 'riverstone', por...\" and stopped",
        "The log printed \"{pattern: /'/, nested: {note: 'ok'}, password: 'riverstone'}\", before restart",
        "The log printed '{pattern: /\"/, nested: {note: \"ok\"}, password: \"riverstone\"}', before restart",
        "The log printed \"{pattern: /[/'}]/gi, nested: {note: 'ok'}, password: 'riverstone'}\" twice",
        "The log printed \"{pattern: /}/, password: 'riverstone', port: 5432}\" twice",
        "{pattern: /}/, password: 'riverstone', port: 5432}",
        // Paths are no regular expressions.
        "The log printed \"{dir: /tmp, other: {dir: /, password: 'riverstone'}}\" twice",
        "The log printed \"{dir: /, other: {dir: /, password: 'riverstone'}}\" twice",
        "The log printed \"{dir: /etc/hosts, note: '}', b: /srv/g, password: 'riverstone'}\" twice",
    ] {
        assert_eq!(mask(text), text.replace("riverstone", a), "{text:?}");
        assert!(refuse("the body", text).is_err(), "{text:?}");
    }
    for text in [
        "The UI says \"Use {pattern: /'/}, Password: 'Required', then click Save\".",
        "The UI says 'Use {pattern: /\"/}, Password: \"Required\", then click Save'.",
        "The UI says \"Use {pattern: /{/}, Password: 'Required', then click Save\".",
        "Use {pattern: /'/}, Password: 'Required', then click Save.",
        "The UI says \"Press { (left brace) to expand, Password: 'Required', then Save\".",
    ] {
        assert!(scan(text).is_empty(), "{text:?}: {:?}", scan(text));
        assert!(refuse("the title", text).is_ok(), "{text:?}");
    }
}

/// #691, the review of a50fa4b: a path out of quotes was read as a regular
/// expression up to a `/` in a string of a later field, whose `}` closed
/// the mapping, and a password of letters went as prose ([`regex_end`]).
#[test]
fn a_path_before_a_string_with_a_slash_is_no_regex() {
    let a = "[secret: a password or token assigned to a name]";
    for text in [
        "{dir: /tmp, note: 'x / }', password: 'riverstone'}",
        "{route: /users, help: 'GET / returns }', password: 'riverstone'}",
        "{route: /users, help: 'GET/ returns }', password: 'riverstone'}",
        "{dir: /tmp, user, 'note': 'x/, }', password: 'riverstone'}",
        "{dir: /tmp,note:'x / }', password: 'riverstone'}",
        "{dirs: [/tmp, 'x / }'], password: 'riverstone'}",
        "{cmd: /run 'x/ }', password: 'riverstone'}",
        "The log printed \"{dir: /tmp, note: 'x / }', password: 'riverstone'}\", before",
        "The log printed '{dir: /tmp, note: \"x / }\", password: \"riverstone\"}', before",
        // Still regular expressions.
        "{pattern: /^\\d{1,3}:'/, nested: {note: 'ok'}, password: 'riverstone'}",
        "{pattern: /a, (?:b)'/, nested: {note: 'ok'}, password: 'riverstone'}",
        "{pattern: /[, ':]}/, password: 'riverstone', port: 5432}",
    ] {
        assert_eq!(mask(text), text.replace("riverstone", a), "{text:?}");
        assert!(refuse("the body", text).is_err(), "{text:?}");
    }
}

/// #691, the review of a50fa4b: a `{` that prose names at the start of a
/// quote, or after a sign, opened a mapping, and the label after the
/// comma was refused ([`named_brace`]).
#[test]
fn a_brace_named_at_the_start_of_a_quote_opens_no_mapping() {
    for text in [
        "The UI says \"{ to expand, Password: 'Required', then click Save\".",
        "The UI says '{ to expand, Password: \"Required\", then click Save'.",
        "The UI says \"{ (left brace) to expand, Password: 'Required', then Save\".",
        "The UI says \"Hint: { to expand, Password: 'Required', then click Save\".",
        "The UI says \"({ to expand, Password: 'Required', then click Save)\".",
    ] {
        assert!(scan(text).is_empty(), "{text:?}: {:?}", scan(text));
        assert!(refuse("the title", text).is_ok(), "{text:?}");
    }
    let a = "[secret: a password or token assigned to a name]";
    for text in [
        "The log printed \"{ first name, password: 'riverstone', por…\" and stopped",
        "The log printed \"{ ... defaults, password: 'riverstone', por\" and stopped",
        "The log printed \"{ user, password: 'riverstone', por\" and stopped",
    ] {
        assert_eq!(mask(text), text.replace("riverstone", a), "{text:?}");
    }
}

/// #718: in a mapping in single quotes of prose, an apostrophe closed the
/// quote and the mapping with it, and of `'{user: bob, it's on, password:
/// "…"}'` the password of letters went as prose ([`apostrophe`]).
#[test]
fn an_apostrophe_in_a_mapping_closes_no_quote_of_prose() {
    let a = "[secret: a password or token assigned to a name]";
    for text in [
        "The log printed '{user: bob, it's on, password: \"riverstone\"}', before",
        "The log printed '{note: \"it's } on\", password: \"riverstone\"}', before",
        "The log printed '{user: bob, it's on, password: \"riverstone\", po...' and stopped",
        // #746: a `}` in the string, then the apostrophe.
        "The log printed '{note: \"a } it's on\", password: \"riverstone\"}', before",
        "The log printed '{note: \"}} it's on\", password: \"riverstone\"}, before",
        "The log printed '{a: {note: \"}} it's\"}, password: \"riverstone\"}' twice",
        "The 'Config: ' {note: \"a } it's on\", password: \"riverstone\"} isn't active",
        "The 'Config: ', followed by {note: \"} it's\", password: \"riverstone\"}",
        "It says '{note: \"} it's\"}' and isn't {user: bob, password: \"riverstone\"}",
        "The log printed '{user: bob, it's on, password: \"riverstone\"}, before",
        "The log printed '{a: {it's: 1}, isn't: 2, password: \"riverstone\"}' twice",
        // Out of a mapping it closes the quote, or one after it.
        "The 'Config: ' {user: bob, it's on, password: \"riverstone\"} isn't active",
        "The 'Config: ', followed by {user: bob, it's on, password: \"riverstone\"}",
        "It says '{a: 1}' and isn't {user: bob, it's on, password: \"riverstone\"}",
    ] {
        assert_eq!(mask(text), text.replace("riverstone", a), "{text:?}");
        assert!(refuse("the body", text).is_err(), "{text:?}");
    }
    for text in [
        // The quote still closes, and the braces in it.
        "Type '{user: it's', then the user, password: \"Required\"",
        "It's '{it's: 1}', then the user, password: \"Required\"",
        "Type '{note: \"} it's\"}', then the user, password: \"Required\"",
        // A `{` that prose names before a word with an apostrophe.
        "The UI says 'Press { if it isn't open, Password: \"Required\", then Save'.",
        "The UI says \"Press { if it isn't open, Password: 'Required', then Save\".",
    ] {
        assert!(scan(text).is_empty(), "{text:?}: {:?}", scan(text));
        assert!(refuse("the title", text).is_ok(), "{text:?}");
    }
}

/// #691: the strings and the braces in a quote of prose are read once
/// each, however many.
#[test]
fn many_strings_in_a_quote_of_prose_take_linear_time() {
    for unit in ["'}' ", "{a ", "{a, 'b' ", "{ a b, ", "a: /b ", "{ a's "] {
        assert_linear(unit, 100_000, |times| {
            let text = format!("say \"{{x: {}\" password: \"Required\"", unit.repeat(times));
            timed(|| read_nesting(&text)).1
        });
    }
}

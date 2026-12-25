use super::*;
use crate::secrets::tests::{GH, SCANNED, assert_linear, timed};

/// #691, the review of 7c6645a: [`mask_cut`] masks a key across the
/// cut whole, and reads only the start of a text of any size, ended
/// before a delimiter: with many assignments the detector's cost grows
/// faster than the text, and masking a whole error page to keep 200
/// characters of it held a return past its time limit.
#[test]
fn mask_cut_reads_only_the_start() {
    // A key across the cut: masked whole, then cut.
    let text = format!("{} {GH} and more", "x".repeat(190));
    let cut = mask_cut(&text, 200);
    assert!(!cut.contains("ghp_"), "{cut}");
    assert!(cut.ends_with(" [secret: …"), "{cut}");
    // Short: as cut of mask, in one line.
    assert_eq!(
        mask_cut("bad\n  password=hunter22  ", 200),
        "bad password=[secret: a password or token assigned to a name]"
    );
    assert_eq!(mask_cut("", 200), "");
    // What is read ends after a space or a quote: no word cut in two.
    assert_eq!(head("abc def ghi", 6), ("abc ", true));
    assert_eq!(head("abc def ghi", 7), ("abc def", false));
    assert_eq!(head("abc def", 7), ("abc def", false));
    assert_eq!(head("abcdefghij", 4), ("", true));
    assert_eq!(head("çãoçãoção x", 9), ("çãoçãoção", false));
    assert_eq!(head("ab \"cdefgh", 6), ("ab \"", true));
    // A key at the end of what is read is not cut into a piece that no
    // longer reads as one: the word goes, or stays whole.
    let edge = format!("{} {GH}", "y".repeat(CUT_MARGIN + 200 - 10));
    assert_eq!(
        head(&edge, CUT_MARGIN + 200),
        (format!("{} ", "y".repeat(CUT_MARGIN + 190)).as_str(), true)
    );
    // A page of many assignments: only its start goes to the detector,
    // told by how much it was given, not by a clock (#752: two short
    // runs of some 10 ms against another failed on a busy machine).
    let page = "password=hunter22 ".repeat(10_000);
    SCANNED.set(0);
    mask_cut(&page, 200);
    let read = SCANNED.get();
    assert!((200..=CUT_MARGIN + 200).contains(&read), "{read}");
    let cut = mask_cut(&page, 200);
    assert!(!cut.contains("hunter22"), "{cut}");
    assert!(
        cut.starts_with("password=[secret: a password or token assigned to a name] ")
            && cut.ends_with('…')
            && cut.chars().count() == 201,
        "{cut}"
    );
}

/// #691, the review of 396484c: a word longer than what [`mask_cut`]
/// reads is never shown in part. The password of a URL whose `@` came
/// past what was read went as it was, for want of the `@`; now what was
/// read of the word is masked, also when it is all that was read.
#[test]
fn mask_cut_never_shows_a_word_read_in_part() {
    let unread = "[secret: a word too long to check]";
    let long = "x".repeat(CUT_MARGIN + 300);
    let url = format!("postgres://admin:hunter22{long}@db.example.com/app");
    assert_eq!(mask_cut(&url, 200), unread);
    assert_eq!(
        mask_cut(&format!("connecting to {url} failed"), 200),
        format!("connecting to {unread}")
    );
    assert_eq!(
        mask_cut(&format!("bad url \"{url}\""), 200),
        format!("bad url \"{unread}")
    );
    // Whole, the same URL is masked as it always was.
    assert_eq!(
        mask_cut("postgres://admin:hunter22@db/app", 200),
        "postgres://admin:[secret: a password in a URL]@db/app"
    );
    // A value goes on across the delimiters that are no space nor
    // quote, so what is read does not stop at one (cut there,
    // `hunter22(` would read as a call, which is code).
    let call = format!("password=hunter22({long})");
    assert!(!mask_cut(&call, 200).contains("hunter22"));
    assert_eq!(mask_cut(&format!("a {call}"), 200), format!("a {unread}"));
    // A value in quotes cut where it was read is masked up to there.
    let quoted = format!(
        "password: \"correct horse battery {}\"",
        "staple ".repeat(400)
    );
    let cut = mask_cut(&quoted, 200);
    assert!(cut.starts_with("password: \"[secret: "), "{cut}");
    assert!(!cut.contains("horse"), "{cut}");
    // What was read whole is shown as before: the word not read whole
    // is masked past the cut, where nothing is shown.
    let page = format!("{} {long}", "word ".repeat(1000));
    let cut = mask_cut(&page, 200);
    assert_eq!(cut, format!("{}…", "word ".repeat(40)));
}

/// #691, the review of 396484c: [`mask_cut_with`] masks the value it is
/// given (a key of no shape the detector knows) in the text as it came,
/// with the detector's secrets: masked first, the rest of a password
/// that began with it read as text after a mask, and was shown.
#[test]
fn mask_cut_with_masks_a_value_with_the_secrets_around_it() {
    const KEY: &str = "tsk-riverstone-meadowlark-quartz-91";
    const KIND: &str = "the service's key";
    let with = |t: &str| mask_cut_with(t, 200, KEY, KIND);
    assert_eq!(
        with(&format!("Bearer {KEY} and {KEY}.")),
        "Bearer [secret: the service's key] and [secret: the service's key]."
    );
    for text in [
        format!("{{\"password\": \"{KEY}hunter22\"}}"),
        format!("password={KEY}hunter22 next"),
        format!("password: {KEY}hunter22"),
        format!("{{\"password\": \"hunter22{KEY}\"}}"),
    ] {
        let cut = with(&text);
        assert!(!cut.contains("hunter22"), "{text}: {cut}");
        assert!(!cut.contains("riverstone"), "{text}: {cut}");
        assert_eq!(cut.matches(MASK_PREFIX).count(), 1, "{text}: {cut}");
    }
    assert_eq!(
        with(&format!("password={KEY}hunter22 next")),
        "password=[secret: a password or token assigned to a name] next"
    );
    // Past the cut, as the detector's secrets: masked whole first.
    let cut = with(&format!("{} {KEY}", "x".repeat(190)));
    assert!(
        !cut.contains("riverstone") && cut.ends_with(" [secret: …"),
        "{cut}"
    );
    // Nothing given, nothing more masked.
    assert_eq!(mask_cut_with("a key here", 200, "", KIND), "a key here");
}

/// #691, the review of e8c3a09: the value was looked for only as it
/// is, and an echo in JSON of one with a `\` went as it was; and one of
/// a character was masked at each time it was written, the text made of
/// masks before the cut. It is masked as JSON writes it too, and a value
/// of fewer than 4 characters only where it stands apart.
#[test]
fn mask_cut_with_masks_a_value_as_json_writes_it_and_a_short_one_apart() {
    const KIND: &str = "the key";
    let k = "[secret: the key]";
    let with = |t: &str, v: &str| mask_cut_with(t, 200, v, KIND);
    // As JSON writes it in a string.
    for (value, text) in [
        (r"k\9", r#"{"auth": "Bearer k\\9"}"#),
        (r#"k"9"#, r#"{"auth": "Bearer k\"9"}"#),
        (
            "tsk/river\\stone",
            r#"{"auth": "Bearer tsk\/river\\stone"}"#,
        ),
        ("tsk/river\\stone", r#"{"auth": "Bearer tsk/river\\stone"}"#),
        ("chave-ção-9", r#"{"auth": "Bearer chave-\u00e7\u00e3o-9"}"#),
        ("tab\there", r#"{"auth": "Bearer tab\there"}"#),
    ] {
        assert_eq!(
            with(text, value),
            format!(r#"{{"auth": "Bearer {k}"}}"#),
            "{value:?}"
        );
    }
    assert_eq!(with(r"k\9 as sent", r"k\9"), format!("{k} as sent"));
    // A short one stands apart: its letters in the text's words are not
    // it, and what the text says is kept.
    assert_eq!(
        with("Expected a string at line 1, column 7: a", "a"),
        format!("Expected {k} string at line 1, column 7: {k}")
    );
    assert_eq!(
        with("bad key k9, as in Bearer k9!", "k9"),
        format!("bad key {k}, as in Bearer {k}!")
    );
    assert_eq!(with("ok9 k9k k9", "k9"), format!("ok9 k9k {k}"));
    assert_eq!(with("\"x\"", "x"), format!("\"{k}\""));
    // From 4 characters on, inside words too.
    assert_eq!(with("tokenabc1ok", "abc1"), format!("token{k}ok"));
    // Nothing given, or only spaces trimmed away by the caller.
    assert_eq!(
        with("bad password=hunter22", ""),
        "bad password=[secret: a password or token assigned to a name]"
    );
}

/// #691, the review of df63ddd: a value of fewer than 4 characters
/// right after a line break that JSON writes `\n` was seen after the
/// `n`, a letter, and went as it was. The letter or the digit that ends
/// an escape of JSON is the escape's: after it the value stands apart.
#[test]
fn a_short_value_after_an_escape_of_json_stands_apart() {
    const KIND: &str = "the key";
    let k = "[secret: the key]";
    let with = |t: &str, v: &str| mask_cut_with(t, 200, v, KIND);
    for (value, text, want) in [
        (
            "k9",
            r#"{"detail": "bad key:\nk9"}"#,
            format!(r#"{{"detail": "bad key:\n{k}"}}"#),
        ),
        ("abc", r#""a\r\nabc""#, format!(r#""a\r\n{k}""#)),
        (
            "k9",
            r#""\tk9, \bk9, \fk9""#,
            format!(r#""\t{k}, \b{k}, \f{k}""#),
        ),
        ("k9", r#""ç\u00e7k9""#, format!(r#""ç\u00e7{k}""#)),
        ("k9", r#""\u00BFk9""#, format!(r#""\u00BF{k}""#)),
        // A JSON string inside another doubles the backslash.
        ("k9", r#""line\\nk9""#, format!(r#""line\\n{k}""#)),
    ] {
        assert_eq!(with(text, value), want, "{text}");
    }
    // Still not inside a word: a letter that ends no escape, or one
    // after the value.
    for text in [r"ank9", r"\nk9x", r"\u00ek9", r"\xk9", r"nk9"] {
        assert_eq!(with(text, "k9"), text, "{text}");
    }
    assert!(ends_escape(r"\n") && ends_escape(r"a\\t") && ends_escape(r"\u001b"));
    assert!(!ends_escape("n") && !ends_escape(r"\u01b") && !ends_escape(r"\x"));
}

/// #691, the review of c050453: of `\nnn`, `match_indices` gave the
/// value `nn` only at the `n` of the escape, where it does not stand
/// apart, and skipped the one after it, which went as it was. Every
/// byte it starts at is looked at, where two overlap too.
#[test]
fn a_short_value_is_looked_for_where_two_overlap() {
    const KIND: &str = "the key";
    let k = "[secret: the key]";
    let with = |t: &str, v: &str| mask_cut_with(t, 200, v, KIND);
    for (value, text, want) in [
        (
            "nn",
            r#"{"detail": "bad key:\nnn"}"#,
            format!(r#"{{"detail": "bad key:\n{k}"}}"#),
        ),
        ("nnn", r#""a\r\nnnn""#, format!(r#""a\r\n{k}""#)),
        ("tt", r#""\ttt, \\ttt""#, format!(r#""\t{k}, \\t{k}""#)),
        ("bb", r#""\bbb""#, format!(r#""\b{k}""#)),
        // Not only after an escape: the first one is inside a word.
        ("a-a", "ba-a-a here", format!("ba-{k} here")),
    ] {
        assert_eq!(with(text, value), want, "{text}");
    }
    // Inside a word it is still not masked.
    for text in [r"\nnnx", "annn", r"\xnn"] {
        assert_eq!(with(text, "nn"), text, "{text}");
    }
    let all = |t, p| occurrences(t, p).collect::<Vec<_>>();
    assert_eq!(all("aaaa", "aa"), [0, 1, 2]);
    assert_eq!(all("çççx", "çç"), [0, 2]);
    assert_eq!(all("abc", "x"), Vec::<usize>::new());
    assert_eq!(all("abababcab", "abab"), [0, 2]);
    assert_eq!(all("aabaaab", "aab"), [0, 4]);
    assert_eq!(all("ab", "abc"), Vec::<usize>::new());
}

/// #691, the review of a131fd3: every place the value starts was kept
/// before the filter of where it stands apart, and a value of one
/// character in a long word only of it kept a number for each byte. Each
/// is given as found: the text is read only as far as the match asked.
#[test]
fn the_places_of_a_value_are_given_as_found() {
    let text = "a".repeat(1_000_000);
    let mut found = occurrences(&text, "a");
    assert_eq!(found.next(), Some(0));
    assert_eq!(found.at, 1);
    assert_eq!(found.next(), Some(1));
    assert_eq!(found.at, 2);
    let mut found = occurrences("xxabxab", "ab");
    assert_eq!(found.next(), Some(2));
    assert_eq!(found.at, 4);
    assert_eq!(found.next(), Some(5));
    assert_eq!((found.next(), found.at), (None, 7));
    // In a word only of it, a value of one character never stands apart:
    // nothing is masked, and nothing of it kept.
    let word = format!("see {} there", "k".repeat(100_000));
    assert_eq!(mask_cut_with(&word, 200_000, "k", "the key"), word);
    assert_eq!(
        mask_cut_with("see k there", 200, "k", "the key"),
        "see [secret: the key] there"
    );
}

/// #691, the review of 8b1eecf: the value was looked for from each
/// character on, and each search read it whole again: a value of one
/// letter repeated, in a text twice as long, cost the square of its
/// length. It is found in one pass over the text. Measured in a debug
/// build: of 10 and 20 thousand letters, 1.2 s and 5.2 s before; the
/// three cases here, of 100 thousand, take under a second now.
#[test]
fn a_long_repeated_value_is_looked_for_in_linear_time() {
    const KIND: &str = "the key";
    // The value and the text, for a value of `n` letters.
    type Make = fn(usize) -> (String, String);
    let cases: [(&str, Make); 3] = [
        ("a", |n| ("a".repeat(n), "a".repeat(2 * n))),
        ("ab", |n| ("ab".repeat(n / 2), "ab".repeat(n))),
        ("a, then b", |n| {
            (format!("{}b", "a".repeat(n - 1)), "a".repeat(2 * n))
        }),
    ];
    for (name, make) in cases {
        assert_linear(name, 100_000, |n| {
            let (value, text) = make(n);
            let (out, took) = timed(|| mask_cut_with(&text, 400_000, &value, KIND));
            let want = if text.contains(&value) {
                "[secret: the key]".to_owned()
            } else {
                text.clone()
            };
            assert_eq!(out, want, "{name}: {n}");
            took
        });
    }
}

#[test]
fn what_an_older_nomd_masked_in_part_is_masked_whole() {
    // #360: before, the mask took the value up to its first space or
    // delimiter and left the rest. Masked again, it is whole, as
    // masking the original is now: the history compared masked (#344)
    // agrees once `verify --fix` runs.
    let a = "[secret: a password or token assigned to a name]";
    let cases = [
        (
            format!(r#"password="{a} horse battery""#),
            r#"password="correct horse battery""#.to_string(),
        ),
        (
            format!("password={a}(Def)123!"),
            "password=abcd(Def)123!".to_string(),
        ),
        (
            format!("PASSWORD={a},efgh"),
            "PASSWORD=abcd,efgh".to_string(),
        ),
        (
            format!(r#"token="{a} [secret: a GitHub token]""#),
            format!(r#"token="Bearer {GH}""#),
        ),
    ];
    for (stored, original) in cases {
        assert_eq!(mask(&stored), mask(&original), "{stored}");
        assert_eq!(scan(&stored).len(), 1, "{stored}");
    }
    // A mask alone, or followed only by what ends the sentence, is done.
    for text in [
        format!(r#"password="{a}""#),
        format!("password={a}"),
        format!("(senha={a}), depois"),
        format!("`password={a}`"),
        format!("?api_key={a}&page=2"),
        format!("x-access-token:{a}"),
        "password=[secret: a pass".to_string(),
        r#""private_key": "[secret: a private key]\n", "x": 1"#.to_string(),
    ] {
        assert!(scan(&text).is_empty(), "{text}: {:?}", scan(&text));
    }
}

#[test]
fn mask_replaces_only_the_secret() {
    let text = format!("use {GH} and password=hunter22, then go");
    assert_eq!(
        mask(&text),
        "use [secret: a GitHub token] and password=[secret: a password or token assigned to a name], then go"
    );
    // Masked text is clean.
    assert!(scan(&mask(&text)).is_empty());
    assert!(matches!(mask("nothing here"), Cow::Borrowed(_)));
    assert_eq!(
        mask("postgres://admin:hunter22@db/app"),
        "postgres://admin:[secret: a password in a URL]@db/app"
    );
}

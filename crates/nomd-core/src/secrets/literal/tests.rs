use crate::secrets::masking::mask;
use crate::secrets::tests::{assert_linear, timed};
use crate::secrets::{refuse, scan};

/// #691, the review of 7c6645a: a value in quotes after `:` is a
/// literal when its name is in quotes too (JSON, a dict) or it is one
/// word (YAML), and counts as after `=`: `{"password":"riverstone"}`
/// went to Jev as it was, for want of a digit.
#[test]
fn a_literal_in_quotes_after_a_colon_is_a_value() {
    let a = "[secret: a password or token assigned to a name]";
    for (text, want) in [
        (
            r#"{"password":"riverstone"}"#,
            format!(r#"{{"password":"{a}"}}"#),
        ),
        (
            r#"{"password": "correct horse battery", "user": "bob"}"#,
            format!(r#"{{"password": "{a}", "user": "bob"}}"#),
        ),
        ("{'api_key': 'riverstone'}", format!("{{'api_key': '{a}'}}")),
        (r#"password: "riverstone""#, format!(r#"password: "{a}""#)),
        ("senha:'riverstone'", format!("senha:'{a}'")),
    ] {
        assert_eq!(mask(text), want, "{text}");
        assert!(refuse("the body", text).is_err(), "{text}");
    }
    for text in [
        // Prose in quotes, the name out of them: letters and digits.
        r#"the secret: "the reason why""#,
        r#"a senha: "mesa azul""#,
        // Too short, a placeholder, nothing of its own.
        r#"{"token":"abc"}"#,
        r#"{"password": "<from the vault>"}"#,
        r#"{"token": "$GITHUB_TOKEN"}"#,
        r#"{"password": ""}"#,
        // A name that is no secret's.
        r#"{"tokens":"riverstone"}"#,
    ] {
        assert!(scan(text).is_empty(), "{text}: {:?}", scan(text));
    }
}

/// #691, the review of 396484c: what makes a value in quotes after `:`
/// a literal, its name out of quotes, is the line, not the value. A
/// passphrase of YAML, spaces and all, on a line of only its name and
/// it, is masked (it went to Jev for its spaces); a word in quotes
/// after a label in a sentence is not (a title was refused for it).
#[test]
fn a_yaml_value_in_quotes_is_told_from_a_label_by_its_line() {
    let a = "[secret: a password or token assigned to a name]";
    for (text, want) in [
        (
            "db:\n  password: \"correct horse battery staple\"\n  user: bob",
            format!("db:\n  password: \"{a}\"\n  user: bob"),
        ),
        (
            "senha: 'mesa azul do canto'\r\nporta: 5432",
            format!("senha: '{a}'\r\nporta: 5432"),
        ),
        (
            "- api_key: \"blue sky river\"  ",
            format!("- api_key: \"{a}\"  "),
        ),
        (
            "{password: \"correct horse\"}",
            format!("{{password: \"{a}\"}}"),
        ),
        (
            "config:\n  token: \"riverstone\",\n",
            format!("config:\n  token: \"{a}\",\n"),
        ),
    ] {
        assert_eq!(mask(text), want, "{text}");
        assert!(refuse("the body", text).is_err(), "{text}");
    }
    for text in [
        // A label in a sentence, a word in quotes after it: a title.
        r#"Login form: the password: "Required" label is not translated"#,
        r#"O campo senha: "Obrigatório" aparece em inglês"#,
        // The name starts the line, but the sentence goes on.
        r#"Password: "Required" shows twice on the form"#,
        "token: \"expired\" (#123) after the refresh",
        // Prose with the value on its own line, the sentence going on.
        "The field password:\n\"Required\" is shown in red",
    ] {
        assert!(scan(text).is_empty(), "{text}: {:?}", scan(text));
        assert!(refuse("the title", text).is_ok(), "{text}");
    }
}

/// #691, the review of 2a26637: a YAML password in quotes of letters
/// only with a comment after it, or with another entry in braces before
/// or after it, failed the check of the end of the line and went to Jev
/// as it was. The entry ends at the comment, and in braces at the `,`
/// or the `}`.
#[test]
fn a_literal_ends_its_entry_at_a_comment_or_in_braces() {
    let a = "[secret: a password or token assigned to a name]";
    for (text, want) in [
        (
            "db:\n  password: \"riverstone\" # the main one\n  user: bob",
            format!("db:\n  password: \"{a}\" # the main one\n  user: bob"),
        ),
        ("senha: 'mesa azul'\t#", format!("senha: '{a}'\t#")),
        (
            "  token: \"riverstone\", // dev only",
            format!("  token: \"{a}\", // dev only"),
        ),
        (
            "{password: \"riverstone\", user: bob}",
            format!("{{password: \"{a}\", user: bob}}"),
        ),
        (
            "db: {user: bob, password: \"riverstone\"}",
            format!("db: {{user: bob, password: \"{a}\"}}"),
        ),
        (
            "- { user: bob,  api_key: 'blue sky' , port: 5432 } # x",
            format!("- {{ user: bob,  api_key: '{a}' , port: 5432 }} # x"),
        ),
        (
            "login({ password: \"riverstone\" })",
            format!("login({{ password: \"{a}\" }})"),
        ),
        (
            "{ user: bob,\n  password: \"riverstone\" }",
            format!("{{ user: bob,\n  password: \"{a}\" }}"),
        ),
        (
            "{ password: \"riverstone\"\n, user: bob }",
            format!("{{ password: \"{a}\"\n, user: bob }}"),
        ),
    ] {
        assert_eq!(mask(text), want, "{text:?}");
        assert!(refuse("the body", text).is_err(), "{text:?}");
    }
    for text in [
        // The sentence goes on after the value (a `#` right after the
        // quote is no comment; one after a space is, whatever follows
        // it: `a_yaml_comment_may_start_with_a_digit`).
        "token: \"expired\", then the refresh",
        "token: \"expired\"#later",
        "token: \"expired\"#123 after the refresh",
        // Not in braces: a label in a sentence after a comma.
        "Fill in the user, password: \"Required\"",
        // Braces closed before the name.
        "{user: bob} and the password: \"riverstone\"",
        // The sentence goes on after the entry in braces.
        "see {the password: \"riverstone\" field}",
    ] {
        assert!(scan(text).is_empty(), "{text:?}: {:?}", scan(text));
        assert!(refuse("the title", text).is_ok(), "{text:?}");
    }
}

/// #691, the review of 2a26637: a line of prose that starts with the
/// label of a password and has only a label of a form in quotes after
/// it read as YAML and was refused; so was one with the label in quotes
/// past a blank line, in the next paragraph. A label of a form after a
/// name written as a sentence starts is not a literal; the string is
/// not read past a blank line, and on the next line it is a YAML value
/// only indented deeper than its name.
#[test]
fn a_label_of_a_form_on_a_line_of_prose_is_not_a_literal() {
    for text in [
        "The login form shows:\nPassword: \"Required\"\nUser: \"Required\"",
        "- Senha: \"Obrigatório\"",
        "Password: \"Forgot your password?\"",
        "Senha: 'Mostrar senha'",
        "Token: \"Expired\" # after a day",
        // The label past a blank line, in the next paragraph.
        "senha:\n\n\"mesa azul\"",
        "Senha:\n\n\"Obrigatório\" aparece em inglês",
        "The form:\n  password:\r\n\r\n  \"Required\"\n",
        // On the next line, not indented deeper than the name.
        "senha:\n\"mesa azul\"",
        "  password:\n  \"Required\"",
    ] {
        assert!(scan(text).is_empty(), "{text:?}: {:?}", scan(text));
        assert!(refuse("the title", text).is_ok(), "{text:?}");
    }
    let a = "[secret: a password or token assigned to a name]";
    for (text, want) in [
        // A key as configuration writes it, or a value no label is.
        ("password: \"Required\"", format!("password: \"{a}\"")),
        ("PASSWORD: \"Riverstone\"", format!("PASSWORD: \"{a}\"")),
        ("Password: \"riverstone\"", format!("Password: \"{a}\"")),
        ("Password: \"Hunter&Pass\"", format!("Password: \"{a}\"")),
        // In braces, or its name in quotes: code, not prose.
        ("{Password: \"Required\"}", format!("{{Password: \"{a}\"}}")),
        (
            "\"Password\": \"Required\"",
            format!("\"Password\": \"{a}\""),
        ),
        // On the next line, indented deeper, as YAML has it.
        (
            "db:\n  senha:\n    \"mesa azul\"",
            format!("db:\n  senha:\n    \"{a}\""),
        ),
    ] {
        assert_eq!(mask(text), want, "{text:?}");
        assert!(refuse("the body", text).is_err(), "{text:?}");
    }
}

/// #691, the review of e8c3a09: a `#` after a space starts a YAML
/// comment whatever follows it, a digit too; read as a reference of
/// prose (`#12`), it left the password before it as it was. Prose that
/// writes a reference so reads as YAML (assumed: refused, it is written
/// again).
#[test]
fn a_yaml_comment_may_start_with_a_digit() {
    let a = "[secret: a password or token assigned to a name]";
    for (text, want) in [
        (
            "db:\n  password: \"riverstone\" #1 main\n  user: bob",
            format!("db:\n  password: \"{a}\" #1 main\n  user: bob"),
        ),
        ("senha: 'mesa azul'\t#2026", format!("senha: '{a}'\t#2026")),
        (
            "{user: bob, token: \"riverstone\"} #3",
            format!("{{user: bob, token: \"{a}\"}} #3"),
        ),
        (
            "token: \"expired\" #123 after the refresh",
            format!("token: \"{a}\" #123 after the refresh"),
        ),
    ] {
        assert_eq!(mask(text), want, "{text:?}");
        assert!(refuse("the body", text).is_err(), "{text:?}");
    }
    // Right after the quote it is no comment, as YAML has it.
    assert!(scan("token: \"expired\"#1 after the refresh").is_empty());
}

/// #691, the review of e8c3a09: where a name stands was read going back
/// to the start of its line, at each assignment (with `=` too, where it
/// is not needed): a long line of many assignments, with no secret,
/// took time quadratic in its length. It is read only when a value in
/// quotes after `:` asks, over what is right before the name, and the
/// braces open in the text are read once.
#[test]
fn a_long_line_of_assignments_is_read_in_linear_time() {
    for unit in [
        "token: \"abc\", ",
        "{a: 1}, senha: 'xyz', ",
        "x, password=abc ",
        "- - token: \"$X\" ",
    ] {
        assert_linear(unit, 40_000, |times| {
            let line = unit.repeat(times);
            let (found, took) = timed(|| scan(&line));
            assert!(found.is_empty(), "{unit}");
            took
        });
    }
}

/// #772: a literal of letters in quotes, in a line of YAML as grep
/// prints it: its name starts the line, after the place of it.
#[test]
fn a_yaml_value_in_quotes_in_what_grep_prints() {
    let a = "[secret: a password or token assigned to a name]";
    for (before, after) in [
        ("app.yml:12:password: \"", "\""),
        ("app.yml:12:password : \"", "\""),
        ("app.yml:12:  password: \"", "\""),
        ("app.yml:12:\tdb_password: '", "' # prod"),
        ("app.yml:12:  - password: \"", "\""),
        ("app.js:12:  password: \"", "\","),
        ("C:\\app\\app.yml:12:password: \"", "\""),
        ("src/app.yml:12:5:  password: \"", "\""),
        ("12:password: \"", "\""),
        ("12:  password: \"", "\""),
        ("found:\n- app.yml:12:  password: \"", "\"\nsee it"),
        ("app.yml:12:{user: bob, password: \"", "\", port: 5432}"),
    ] {
        let text = format!("{before}correct horse{after}");
        let want = format!("{before}{a}{after}");
        assert_eq!(mask(&text), want, "{text}");
        assert!(scan(&want).is_empty(), "{want}: {:?}", scan(&want));
        assert!(refuse("the body", &text).is_err(), "{text}");
    }
    for text in [
        // The line goes on: a sentence.
        r#"docs.md:3:password: "expired" shows twice"#,
        r#"docs.md:3:the password: "expired""#,
        // A label of a form, as without the prefix.
        r#"docs.md:3:Password: "Required""#,
        r#"docs.md:3:  Password : "Required""#,
        // No place of a line before the name, or not at its start.
        r#"see item 3:12: password: "expired""#,
        r#"docs.md:x:password: "expired""#,
        r#"Login: password: "expired""#,
        r#"docs.md:3:password: "$DB_PASSWORD""#,
    ] {
        assert!(scan(text).is_empty(), "{text}: {:?}", scan(text));
    }
}

/// #772: what comes before a name is read back once, also in a line of
/// many after a place.
#[test]
fn many_names_after_the_place_of_a_line_take_linear_time() {
    for unit in ["a:1:password:\"x y\",", "a:1:1:1:password:'$x':1:"] {
        assert_linear(unit, 40_000, |times| {
            let text = unit.repeat(times);
            timed(|| scan(&text)).1
        });
    }
}

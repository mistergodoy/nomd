use super::*;
use crate::secrets::json::mask_json;
use crate::secrets::masking::mask;
use crate::secrets::tests::{GH, assert_linear, kind, timed};
use crate::secrets::{refuse, scan};

#[test]
fn assignments() {
    for text in [
        "password=hunter22",
        "export GITHUB_TOKEN=abcd1234",
        "api_key: \"AbCd1234XyZ\"",
        "senha: minhaSenha123",
        "db.password = s3cr3tvalue",
        "client-secret=qwerty12",
        "NOMD_TOKEN='zzzz9999'",
    ] {
        assert_eq!(
            kind(text),
            Some("a password or token assigned to a name"),
            "{text}"
        );
    }
    for text in [
        "token: 3500",
        "tokens: 3500",
        "sudo pede senha: pede a do dono",
        "`password=`, `senha:`, `token=` e `api_key=`",
        "password=$DB_PASSWORD",
        "token=<your token>",
        "password: ***",
        "api_key=${API_KEY}",
        "secret: the reason why",
        "max_tokens=1024",
        "senha:",
    ] {
        assert!(scan(text).is_empty(), "{text}: {:?}", scan(text));
    }
}

#[test]
fn common_names_of_a_secret() {
    // #359: names without a `_` before the word that tells a secret.
    let a = "[secret: a password or token assigned to a name]";
    for name in [
        "PGPASSWORD",
        "dbpassword",
        "DB_PASS",
        "SMTP-PASS",
        "passphrase",
        "SSH_PASSPHRASE",
        "keyPassphrase",
        "dbPassword",
        "DBPassword",
        "dbPass",
        "accessToken",
        "refreshToken",
        "oauth2Token",
        "APIToken",
        "clientSecret",
        "ClientSecret",
        "secretKey",
        "apiKey",
        "awsSecretAccessKey",
        "spring.datasource.dbPassword",
        "minhaSenha",
    ] {
        for (before, after) in [
            (format!("{name}="), " psql -h db"),
            (format!("{name} = \""), "\""),
            (format!("{{\"{name}\":\""), "\"}"),
            (format!("{name}: "), ""),
            (format!("https://h/?a=b&{name}="), "&page=2"),
        ] {
            let text = format!("{before}hunter22{after}");
            assert_eq!(mask(&text), format!("{before}{a}{after}"));
            assert!(refuse("the body", &text).is_err(), "{text}");
        }
    }
    // Words that only end in the same letters, a name that goes on after
    // the secret's, and what a name is given in code and prose.
    for text in [
        "compass=north22a",
        "bypass=enabled1",
        "COMPASS: north22a",
        "desenha=quadro22",
        "tokenCount=1024",
        "maxTokens=1024",
        "accessTokenUrl=https://h/token",
        "passwordHint=hunter22",
        "passphrases=hunter22",
        "GOOGLE_APPLICATION_CREDENTIALS=/etc/app/key.json",
        r#"fetch(url, { credentials: "include" })"#,
        "all tests pass: 1024 of them",
        "accessToken: string",
        "clientSecret=clientSecret",
        "dbPassword=$DB_PASSWORD",
        "PGPASSWORD=<password>",
        "const accessToken = await getToken();",
        "accessToken={props.token}",
        "dbPass = config.dbPass",
        "mysql://root:passphrase@localhost/app",
        // Names of code that end in one of a secret.
        "lowPass=1200.5",
        "highPass: filter22x",
        "renderPass = \"shadow22\"",
        "vk.render_pass=shadow22",
        "nextToken=page22abc",
        r#"{"nextPageToken":"page22abc"}"#,
        "https://h/?pageToken=page22abc",
    ] {
        assert!(scan(text).is_empty(), "{text}: {:?}", scan(text));
    }
}

#[test]
fn the_result_of_a_test_is_not_a_password() {
    // The review of 32fd947 (#359): `pass` alone labels a result.
    for text in [
        "=== RUN   TestLogin2\n--- PASS: TestLogin2 (0.00s)\nPASS\nok  \tapp/auth\t0.012s",
        "    --- PASS: TestLogin2/with_token_22 (0.00s)",
        r"FAIL: test_1.sh\nPASS: test_login22.sh\n",
        "\u{1b}[32mPASS: test_login22.sh",
        "PASS: test_login22.sh",
        "PASS:test_login22.sh",
        "PASS : test_login22.sh",
        "Pass: test_login22",
        "pass: test_login22",
        "- PASS: tests/test_login22.py::test_ok",
        "run.log:12:PASS: test_login22.sh",
        r#"PASS: "adds 22 items""#,
        r#"Pass: "adds 22 items""#,
        "Done. PASS=1024 WARN=0 ERROR=0 SKIP=0 TOTAL=1024",
        "pass=1024,fail=3",
        "pass = 1024/1030",
        "pass=1024&fail=3",
        r#"{"pass": 1024, "fail": 3}"#,
    ] {
        assert!(scan(text).is_empty(), "{text}: {:?}", scan(text));
        assert!(refuse("the body", text).is_ok(), "{text}");
    }
    // What gives a password to `pass`, or to a name that ends in it.
    let a = "[secret: a password or token assigned to a name]";
    for (before, value, after) in [
        ("pass=", "hunter22", " user=bob"),
        ("mysqldump --pass=", "hunter22", " app"),
        ("pass=", "22hunter", ""),
        ("pass = \"", "hunter22", "\""),
        ("PASS=\"", "20241122", "\""),
        ("https://h/?user=bob&pass=", "hunter22", "&page=2"),
        ("{\"pass\":\"", "hunter22", "\"}"),
        ("{\"PASS\": \"", "hunter22", "\"}"),
        ("auth: { user: 'bob', pass: '", "riverstone", "' }"),
        ("smtp:\n  pass: \"", "hunter22", "\""),
        ("DB_PASS: ", "hunter22", ""),
        ("DB_PASS=", "20241122", ""),
        ("dbPass: ", "hunter22", ""),
    ] {
        let text = format!("{before}{value}{after}");
        assert_eq!(mask(&text), format!("{before}{a}{after}"));
    }
    assert_eq!(
        mask_json(r#"{"pass":"riverstone"}"#),
        format!(r#"{{"pass":"{a}"}}"#)
    );
}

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

/// #691, the review of 396484c: JSON laid out with the value on the
/// line after its name went to Jev as it was; the string is read on the
/// next line too. A new line with no string after it is still no value.
#[test]
fn a_value_in_quotes_on_the_next_line_is_read() {
    let a = "[secret: a password or token assigned to a name]";
    for (text, want) in [
        (
            "{\n  \"password\":\n    \"riverstone\"\n}",
            format!("{{\n  \"password\":\n    \"{a}\"\n}}"),
        ),
        (
            "{\"password\":\r\n\t\"correct horse\", \"user\": \"bob\"}",
            format!("{{\"password\":\r\n\t\"{a}\", \"user\": \"bob\"}}"),
        ),
        ("password=\n  \"hunter22\"", format!("password=\n  \"{a}\"")),
    ] {
        assert_eq!(mask(text), want, "{text:?}");
        assert!(refuse("the body", text).is_err(), "{text:?}");
    }
    for text in [
        "password=\nhunter22",
        "token:\n\nThe next paragraph",
        "{\"password\":\n  null}",
    ] {
        assert!(scan(text).is_empty(), "{text:?}: {:?}", scan(text));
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

/// #691, the review of e8c3a09: the string was no longer read past a
/// blank line after any name, and a password of JSON laid out with a
/// blank line before its value went to Jev as it was (the commit before
/// masked it). A blank line ends the value of a label of prose (a name
/// out of quotes, then `:`), not one of code: after a name in quotes or
/// a `=`.
#[test]
fn a_blank_line_ends_only_a_value_of_prose() {
    let a = "[secret: a password or token assigned to a name]";
    for (text, want) in [
        (
            "{\"password\":\n\n  \"riverstone\"}",
            format!("{{\"password\":\n\n  \"{a}\"}}"),
        ),
        (
            "{'api_key':\r\n\r\n\t'blue sky'}",
            format!("{{'api_key':\r\n\r\n\t'{a}'}}"),
        ),
        (
            "login(\n    password=\n\n    \"hunter22\",\n)",
            format!("login(\n    password=\n\n    \"{a}\",\n)"),
        ),
    ] {
        assert_eq!(mask(text), want, "{text:?}");
        assert!(refuse("the body", text).is_err(), "{text:?}");
    }
    for text in [
        "senha:\n\n\"mesa azul\"",
        "Password:\n\n  \"Required\" is shown in red",
        "{\"password\":\n\n  null}",
    ] {
        assert!(scan(text).is_empty(), "{text:?}: {:?}", scan(text));
    }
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

/// #691, the review of 27c7322: a value out of quotes cut before the
/// next word that assigns to a secret name was judged alone, and after
/// `password = ` (spaces around the `=`) a password of letters glued to
/// `,token=…` read as a name in code and was shown (the commit before
/// read the word whole, which is no name, and masked it). A value that
/// runs into such a word is a literal of a list of them: not code nor
/// prose, of 4 characters or more.
#[test]
fn a_value_that_runs_into_the_next_assignment_is_a_literal() {
    let a = "[secret: a password or token assigned to a name]";
    for (text, want) in [
        (
            "password = hunter,token=riverstone1 x",
            format!("password = {a},token={a} x"),
        ),
        (
            "senha: abcdefgh,token=riverstone x",
            format!("senha: {a},token={a} x"),
        ),
        (
            "token = hunter``password=riverstone x",
            format!("token = {a}``password={a} x"),
        ),
        // Ended by a space, or where a code span opens, it is judged
        // alone, as before: a name in code, a label in prose.
        (
            "password = hunter, token=riverstone1",
            format!("password = hunter, token={a}"),
        ),
        (
            "password = hunter`token=riverstone1` x",
            format!("password = hunter`token={a}` x"),
        ),
        (
            "senha: abcdefgh, token=riverstone x",
            format!("senha: abcdefgh, token={a} x"),
        ),
    ] {
        assert_eq!(mask(text), want, "{text:?}");
    }
}

/// #695: each pair after a `?`, `&` or `#` in one word read the value to
/// the end of the word, and its name from the pair to the next `&`.
#[test]
fn many_pairs_in_one_word_take_linear_time() {
    for unit in [
        "#password=hunter22",
        "#senha:riverstone",
        "#password=$x",
        "?token=hunter22",
        "#password=ab",
        "#a",
        "#a_token",
        "&a",
    ] {
        assert_linear(unit, 20_000, |times| {
            let text = format!("{}=x", unit.repeat(times));
            let (found, took) = timed(|| scan(&text));
            assert!(found.len() <= times + 1, "{unit:?}");
            took
        });
    }
    // Many pairs: each value on its own, all masked; few: the first one
    // takes the rest of the word, as before.
    let a = "[secret: a password or token assigned to a name]";
    assert_eq!(
        mask(&"#password=hunter22".repeat(MANY_PAIRS + 2)),
        format!("#password={a}").repeat(MANY_PAIRS + 2)
    );
    assert_eq!(mask("password=a&b#pwd=hunter22"), format!("password={a}"));
}

#[test]
fn assignments_in_a_query_or_a_form() {
    // #281: every pair of the word, not only its first `=` or `:`.
    let a = "[secret: a password or token assigned to a name]";
    let cases = [
        (
            "curl -d \"user=bob&password=hunter22\" https://x/login".to_string(),
            format!("curl -d \"user=bob&password={a}\" https://x/login"),
        ),
        (
            "curl \"https://api.example.com/v1/items?api_key=abcd1234efgh5678\"".to_string(),
            format!("curl \"https://api.example.com/v1/items?api_key={a}\""),
        ),
        // The value of a pair ends at the next `&`.
        (
            "https://api.example.com/v1/items?api_key=abcd1234efgh5678&page=2".to_string(),
            format!("https://api.example.com/v1/items?api_key={a}&page=2"),
        ),
        (
            "https://app.example.com/cb#access_token=abcd1234efgh&token_type=bearer".to_string(),
            format!("https://app.example.com/cb#access_token={a}&token_type=bearer"),
        ),
        // What comes before the pair is still checked.
        (
            "https://admin:hunter22@db.example.com/?token=abcd1234".to_string(),
            format!("https://admin:[secret: a password in a URL]@db.example.com/?token={a}"),
        ),
        // A placeholder in the first pair does not hide the next one.
        (
            "token=$T&password=hunter22".to_string(),
            format!("token=$T&password={a}"),
        ),
        // Nor does a secret in it (#498): each pair is masked.
        (
            "https://example.com/hook?password=73519&token=abcd1234&page=2".to_string(),
            format!("https://example.com/hook?password={a}&token={a}&page=2"),
        ),
        (
            "user=bob&pwd=hunter22&api_key=abcd1234efgh".to_string(),
            format!("user=bob&pwd={a}&api_key={a}"),
        ),
        // The value in quotes after the last pair's `=`.
        (
            "-d user=bob&password=\"hunter22\"".to_string(),
            format!("-d user=bob&password=\"{a}\""),
        ),
        // A key of a known format keeps its kind.
        (
            format!("export GITHUB_TOKEN={GH}"),
            "export GITHUB_TOKEN=[secret: a GitHub token]".to_string(),
        ),
    ];
    for (text, want) in cases {
        assert_eq!(mask(&text), want, "{text}");
        assert!(scan(&mask(&text)).is_empty(), "{text}");
        assert!(refuse("the body", &text).is_err(), "{text}");
    }
    // The first pair's value is the rest of the word, as before, unless
    // that is the other fields of a form (#498).
    for text in [
        "password=ab&cd#12",
        "password=ab&cd=12",
        "password=hunter22&x&page=2",
    ] {
        assert_eq!(mask(text), format!("password={a}"), "{text}");
    }
    for (text, want) in [
        ("password=hunter22&page=2", format!("password={a}&page=2")),
        (
            "password=hunter22&token=abcd1234&page=2",
            format!("password={a}&token={a}&page=2"),
        ),
        // The padding of base64 is the value's (#498).
        (
            "https://example.com/hook?token=YWJjZDEyMw==&page=2",
            format!("https://example.com/hook?token={a}&page=2"),
        ),
        (
            "https://example.com/hook?token=YWJjZDEyMzQ=",
            format!("https://example.com/hook?token={a}"),
        ),
        (
            r#"{"password":"YWJjZDEyMw=="}"#,
            format!(r#"{{"password":"{a}"}}"#),
        ),
    ] {
        assert_eq!(mask(text), want, "{text}");
        assert!(scan(&want).is_empty(), "{text}");
    }
    for text in [
        "if token== x",
        "token=api_key=",
        "token=self.token=",
        "token=$T=",
    ] {
        assert!(scan(text).is_empty(), "{text}: {:?}", scan(text));
    }
    for text in [
        "https://example.com/search?q=token&page=2",
        "https://example.com/a?token_type=bearer&max_tokens=1024",
        "user=bob&password=&remember=1",
        "https://example.com/login?password=$DB_PASSWORD&user=bob",
        "https://example.com/docs?api_key=<your key>",
        "https://example.com/hook?token=…&x=1",
        "R&D: token=…, AT&T#senha:",
    ] {
        assert!(scan(text).is_empty(), "{text}: {:?}", scan(text));
    }
}

#[test]
fn assignments_after_a_prefix_with_a_colon() {
    // #690: the name after a `:` of the word, not only its first one.
    let a = "[secret: a password or token assigned to a name]";
    for (text, want) in [
        ("config:senha=hunter22", format!("config:senha={a}")),
        ("1:file:password=73519", format!("1:file:password={a}")),
        (
            "app.yml:12:password: hunter2024",
            format!("app.yml:12:password: {a}"),
        ),
        (
            "env:DB_PASSWORD=\"a b c d\"",
            format!("env:DB_PASSWORD=\"{a}\""),
        ),
        ("x:token=abcd1234,y", format!("x:token={a}")),
        // The value ends as that of the pair the `:` is in.
        ("config:password=ab&cd#12", format!("config:password={a}")),
        (
            "config:password=hunter22&page=2",
            format!("config:password={a}&page=2"),
        ),
        (
            "/x?set=db:password=hunter22&page=2",
            format!("/x?set=db:password={a}&page=2"),
        ),
        // Before the next one, and past a placeholder.
        (
            "a:password=hunter22:token=abcd1234",
            format!("a:password={a}:token={a}"),
        ),
        (
            "a:password=$P:token=abcd1234",
            format!("a:password=$P:token={a}"),
        ),
        // The first pair's value is still the rest of the word.
        ("password=ab:token=abcd1234", format!("password={a}")),
        // A port is no scheme; a query keeps its own pairs.
        (
            "http://localhost:8080/cb?access_token=ab#cd&page=2",
            format!("http://localhost:8080/cb?access_token={a}&page=2"),
        ),
    ] {
        assert_eq!(mask(text), want, "{text}");
        assert!(scan(&want).is_empty(), "{want}: {:?}", scan(&want));
        assert!(refuse("the body", text).is_err(), "{text}");
    }
    for text in [
        "use crate:token::decode_hs256;",
        "crate::token=abcd1234",
        "std::env::var",
        "https://example.com/token",
        "https://x.io/a.token=abcd",
        "config:senha=",
        "config:senha=<valor>",
        "config:senha=$SENHA",
        "a:password=:token=",
        "f(x:token=self.token)",
        "auth.rs:12:token: Utf8String",
        "docs.md:3:senha: pede a do dono",
        "limits:max_tokens=1024",
    ] {
        assert!(scan(text).is_empty(), "{text}: {:?}", scan(text));
    }
}

/// #739: a prefix in the word of the name, and spaces around the
/// separator, as in what grep prints.
#[test]
fn assignments_with_spaces_after_a_prefix() {
    let a = "[secret: a password or token assigned to a name]";
    for (text, want) in [
        (
            r#"config.py:12:password = "riverstone""#,
            format!(r#"config.py:12:password = "{a}""#),
        ),
        (
            "config.py:12:password = hunter22",
            format!("config.py:12:password = {a}"),
        ),
        (
            "a.php:3:$db_password = 'riverstone';",
            format!("a.php:3:$db_password = '{a}';"),
        ),
        (
            "app.yml:12:password : hunter2024",
            format!("app.yml:12:password : {a}"),
        ),
        (
            r#"C:\app\config.py:12:token= "riverstone""#,
            format!(r#"C:\app\config.py:12:token= "{a}""#),
        ),
        ("a&password = hunter22", format!("a&password = {a}")),
        ("#password = hunter22", format!("#password = {a}")),
        // The pairs of the word are still read.
        (
            "a:password=hunter22:token = abcd1234",
            format!("a:password={a} = {a}"),
        ),
        (
            "a:password=$P:token = abcd1234",
            format!("a:password=$P:token = {a}"),
        ),
    ] {
        assert_eq!(mask(text), want, "{text}");
        assert!(scan(&want).is_empty(), "{want}: {:?}", scan(&want));
        assert!(refuse("the body", text).is_err(), "{text}");
    }
    for text in [
        "auth.rs:12:token = accessToken",
        "auth.rs:12:token = req.header(\"Authorization\")",
        "auth.rs:12:password = input.password",
        "config.py:12:password = os.environ[\"DB_PASSWORD\"]",
        "config.py:12:password = \"$DB_PASSWORD\"",
        "config.py:12:password = ",
        "auth.rs:12:token == abcd1234",
        "docs.md:3:senha : pede a do dono",
        "limits.py:3:max_tokens = 1024",
        "crate::token = abcd1234",
        "https://x.io/a.token = abcd1234",
        "x=token = abcd1234",
        "arn:aws:secretsmanager:us-east-1:123456789012:secret : db-a1B2c3",
    ] {
        assert!(scan(text).is_empty(), "{text}: {:?}", scan(text));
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

/// #750: a word with `#`, `&` or `?` that names a secret as a whole
/// starts its line or its entry, as before #739; a `=` glued to its value
/// and `:=` assign as `=` does, after a prefix or not.
#[test]
fn assignments_with_spaces_of_a_whole_word_and_other_operators() {
    let a = "[secret: a password or token assigned to a name]";
    for (text, want) in [
        (
            "#db_password : \"riverstone\"",
            format!("#db_password : \"{a}\""),
        ),
        (
            "a&db_password : 'riverstone'",
            format!("a&db_password : '{a}'"),
        ),
        (
            "{x: 1, ?api_token : \"riverstone\"}",
            format!("{{x: 1, ?api_token : \"{a}\"}}"),
        ),
        ("password =hunter22", format!("password ={a}")),
        (
            "config.py:12:password =hunter22",
            format!("config.py:12:password ={a}"),
        ),
        ("password =\"riverstone\"", format!("password =\"{a}\"")),
        ("password := \"riverstone\"", format!("password := \"{a}\"")),
        (
            "main.go:12:password := \"riverstone\"",
            format!("main.go:12:password := \"{a}\""),
        ),
        ("token := hunter22", format!("token := {a}")),
    ] {
        assert_eq!(mask(text), want, "{text}");
        assert!(scan(&want).is_empty(), "{want}: {:?}", scan(&want));
    }
    for text in [
        "the a&db_password : \"expired\" field",
        "if token ==abcd1234",
        "token =~ hunter22",
        "token =~hunter22",
        "password => 'riverstone'",
        "password =>hunter22",
        "o token =metade",
        "token := accessToken",
        "token := req.Header.Get(\"X-Token\")",
        "main.go:12:token := os.Getenv(\"TOKEN\")",
        "password :=",
    ] {
        assert!(scan(text).is_empty(), "{text}: {:?}", scan(text));
    }
}

#[test]
fn the_resource_of_an_arn_is_no_assignment() {
    // The review of 938d23b: an ARN names a secret, it does not hold it.
    for text in [
        "arn:aws:secretsmanager:us-east-1:123456789012:secret:prod/db-a1B2c3",
        "arn:aws-us-gov:secretsmanager:us-gov-west-1:123456789012:secret:db-a1B2c3",
        "DB_ARN=arn:aws:secretsmanager:us-east-1:123456789012:secret:db-a1B2c3",
        "main.tf:12:arn:aws:secretsmanager:us-east-1:123456789012:secret:db-a1B2c3",
        r#"{"Resource":"arn:aws:secretsmanager:*:*:secret:prod/db-a1B2c3"}"#,
        "arn:aws:secretsmanager:us-east-1:123456789012:secret:db-a1B2c3:password::",
        "arn:aws:secretsmanager:${AWS::Region}:${AWS::AccountId}:secret:db-a1B2c3",
        "arn:aws:secretsmanager:<region>:123456789012:secret:db-a1B2c3",
        // #742: placeholders with spaces and quotes, and after an escape.
        "arn:aws:secretsmanager:${{ env.AWS_REGION }}:123456789012:secret:db-a1B2c3",
        "arn:aws:secretsmanager:{{ region }}:{{ account }}:secret:db-a1B2c3",
        "arn:aws:secretsmanager:{{ lookup('env', \"REGION\") }}:123456789012:secret:db-a1B2c3",
        "arn:aws:secretsmanager:${self:custom.region, 'us-east-1'}:123456789012:secret:db-a1B2c3",
        "arn:aws:secretsmanager:<your region>:<your account>:secret:db-a1B2c3",
        r"see:\narn:aws:secretsmanager:us-east-1:123456789012:secret:db-a1B2c3",
    ] {
        assert!(scan(text).is_empty(), "{text}: {:?}", scan(text));
        assert!(refuse("the body", text).is_ok(), "{text}");
    }
    // Only that field, only with `:`, only in an ARN.
    for text in [
        "arn:aws:iam::123456789012:role/x:password:hunter2024",
        "arn:aws:iam::123456789012:password=hunter22",
        "arn:password:hunter2024",
        "barn:a:b:c:d:secret:hunter2024",
        "a:b:c:d:e:secret:hunter2024",
        "arn:aws:s3:::x a:secret:hunter2024",
        // A bracket that nothing opens, or opened on another line.
        "arn:aws:x -> y:z:secret:hunter2024",
        "arn:aws:{x\ny}:z:w:secret:hunter2024",
        "arn:aws:x 'y':z:w:secret:hunter2024",
    ] {
        assert_eq!(scan(text).len(), 1, "{text}: {:?}", scan(text));
    }
}

/// #690: each value after a prefix ends before the next one, so a word
/// of many, none a secret, is not read to its end at each.
#[test]
fn many_pairs_after_a_colon_take_linear_time() {
    assert_linear("pairs after a colon", 40_000, |times| {
        let text = "a:password=$x".repeat(times);
        let (found, took) = timed(|| scan(&text));
        assert!(found.is_empty());
        took
    });
}

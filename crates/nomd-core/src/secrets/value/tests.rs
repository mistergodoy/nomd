use crate::secrets::json::mask_json;
use crate::secrets::masking::{head, mask, mask_cut};
use crate::secrets::tests::{GH, assert_linear, kind, timed};
use crate::secrets::value::trim_value;
use crate::secrets::{refuse, scan};

#[test]
fn code_and_prose_are_not_values() {
    // #283: what code or prose gives a secret name is not the secret.
    for text in [
        r#"let token = req.header("Authorization");"#,
        "let token = chars / 2.2;",
        r#"SECRET_KEY = os.environ["SECRET_KEY"]"#,
        "password = input.password",
        "use token::decode_hs256;",
        "use crate::token::{decode_hs256, encode};",
        "pub struct Login { pub password: Utf8String, digest: Sha256Digest }",
        "    password: Utf8String",
        "const token = accessToken;",
        "const token = await getToken();",
        "token=await fetch(url)",
        "o token = metade dos caracteres, e o resto",
        r#"let token = std::env::var("GITHUB_TOKEN")?;"#,
        "connect(password=getpass(), token=self.token)",
        "Client(api_key=settings.api_key2)",
        "{ token: req.headers.authorization2 }",
        "password = hashlib.sha256(raw).hexdigest()",
    ] {
        assert!(scan(text).is_empty(), "{text}: {:?}", scan(text));
    }
    let a = Some("a password or token assigned to a name");
    for text in [
        // In quotes it is a literal, even if it reads as code.
        r#"password = "hunter""#,
        "token = 'req.header'",
        r#"password: "Utf8String""#,
        // Without spaces around `=` (`.env`, a URL), letters are a value.
        "PASSWORD=hunter",
        "password = hunter22",
        "senha: Summer2024",
        "senha: Passw0rd99",
        "senha: minhaSenha123",
        // A token cut at dots is not a path: its parts mix the digits.
        "DISCORD_TOKEN=MTAxNjc4OTAxMjM0NTY3ODkw.GaBc1D.Synthetic0nlyForTests_abc123XYZ",
    ] {
        assert_eq!(kind(text), a, "{text}");
    }
    // A key of a known format is caught whatever surrounds it.
    assert_eq!(kind(&format!("token = {GH}")), Some("a GitHub token"));
    assert_eq!(
        mask("let token = env::var(\"X\"); password = \"hunter22\""),
        "let token = env::var(\"X\"); password = \"[secret: a password or token assigned to a name]\""
    );
}

#[test]
fn values_are_whole() {
    // #360: the value no longer ends at the first space in quotes, nor
    // at the first parenthesis, comma or `|` out of quotes.
    let a = "[secret: a password or token assigned to a name]";
    let cases = [
        (
            r#"use password="correct horse battery" now"#,
            format!(r#"use password="{a}" now"#),
        ),
        // With `:` too, letters and digits counted in the whole value.
        (
            r#"{"password": "abc def 42", "user": "bob"}"#,
            format!(r#"{{"password": "{a}", "user": "bob"}}"#),
        ),
        (
            r#"{"password":"abc def 42"}"#,
            format!(r#"{{"password":"{a}"}}"#),
        ),
        ("senha: 'mesa azul 2024'", format!("senha: '{a}'")),
        // Digits after a dot are no tuple's field out of brackets.
        ("senha=nome.2024", format!("senha={a}")),
        // An escaped quote does not close the string; a closing one
        // further on the line is another string.
        (
            r#"token="ab\"cd ef" and "x y""#,
            format!(r#"token="{a}" and "x y""#),
        ),
        // No closing quote: up to the end of the line, or a backtick.
        (
            "password=\"open quote here\nnext line",
            format!("password=\"{a}\nnext line"),
        ),
        (
            "`password=\"two words` and more",
            format!("`password=\"{a}` and more"),
        ),
        // Out of quotes: up to the next space, brackets and commas in.
        ("password=abc(Def)123! ok", format!("password={a} ok")),
        ("password=a|b(c;d) ok", format!("password={a} ok")),
        ("PASSWORD=abc,def", format!("PASSWORD={a}")),
        ("token=Xy(z)w9", format!("token={a}")),
        // What closes the sentence or the code around it stays out.
        ("(senha=abc123), depois", format!("(senha={a}), depois")),
        ("f(password=hunter22)", format!("f(password={a})")),
        ("password=hunter22; echo", format!("password={a}; echo")),
        (
            "curl -d \"user=bob&password=hunter22\" x",
            format!("curl -d \"user=bob&password={a}\" x"),
        ),
    ];
    for (text, want) in cases {
        assert_eq!(mask(text), want, "{text}");
        assert!(scan(&mask(text)).is_empty(), "{text}");
        assert!(refuse("the body", text).is_err(), "{text}");
    }
    for text in [
        // Still code: the call takes the whole value, or is cut by the
        // quote of its argument.
        r#"password=getpass("Senha: ")"#,
        "token: Option<u64>,",
        "pub secret_key: HashMap<String,u32>,",
        "let token = Token::new(&secret)?;",
        "token=fetch(url).await?",
        "password = &args[1];",
        "token=format!(\"{x}\")",
        "let pre_master_secret = &[0u8; 48];",
        "nodes[i].token = tokens[ix].0;",
        "pub type CREATE_TOKEN = ::core::option::Option<unsafe extern \"system\" fn()>;",
        // A separator in quotes of its own is grammar.
        r#"parameter = token "=" ( token / quoted-string )"#,
        // Text after the name that is not a separator, in any script.
        r#"o token "ção" e a senha "çã" ou senha:ção"#,
        // Still nothing of its own after the separator.
        "password=(none)",
        "password= , token=",
        "password=\nhunter22",
        r#"password="" and"#,
        r#"token="$GITHUB_TOKEN""#,
        r#"password: "<from the vault>""#,
        // Prose in quotes after `:` needs letters and digits (a line
        // of only the name and the value is YAML: #691).
        r#"the secret: "the reason why""#,
    ] {
        assert!(scan(text).is_empty(), "{text}: {:?}", scan(text));
    }
}

/// #691, the review of 8b1eecf: a value in quotes ended at the first
/// backtick in it not escaped: of a password of JSON with one in it only
/// what came before was masked, and the rest shown (or nothing, under 4
/// characters). A backtick ends a value, in quotes or not, only in the
/// run that closes the code span the value is in; any other is its own.
#[test]
fn a_backtick_in_a_value_is_its_own_but_the_end_of_its_code() {
    let a = "[secret: a password or token assigned to a name]";
    for (text, want) in [
        (
            "{\"password\": \"correct`horse battery staple\"}",
            format!("{{\"password\": \"{a}\"}}"),
        ),
        (
            "\"password\": \"ab`cdefgh\", \"user\": \"bob\"",
            format!("\"password\": \"{a}\", \"user\": \"bob\""),
        ),
        ("{'token': 'a``b`c d'}", format!("{{'token': '{a}'}}")),
        ("password: \"ab`cd efgh\"", format!("password: \"{a}\"")),
        ("password=\"ab`cdefgh\" x", format!("password=\"{a}\" x")),
        ("password=ab`cdefgh x", format!("password={a} x")),
        // In a code span, a run of another length.
        (
            "Use ``{\"password\": \"ab`cd efgh\"}`` there",
            format!("Use ``{{\"password\": \"{a}\"}}`` there"),
        ),
        // The run that closes the code span ends it.
        (
            "Use `password=\"hunter22` there",
            format!("Use `password=\"{a}` there"),
        ),
        (
            "Use `password=hunter22` and `x`",
            format!("Use `password={a}` and `x`"),
        ),
    ] {
        assert_eq!(mask(text), want, "{text:?}");
        assert!(refuse("the body", text).is_err(), "{text:?}");
    }
    for text in [
        "Use `password=\"` then type it",
        "Run `export TOKEN=\"` and paste the token",
        "Set `token: \"` in the file, then `x`",
        "Set `password=` then `x`",
    ] {
        assert!(scan(text).is_empty(), "{text:?}: {:?}", scan(text));
        assert!(refuse("the title", text).is_ok(), "{text:?}");
    }
    // What is read of a long text does not end at a backtick: cut after
    // one, the start of the value would read as all of it.
    assert_eq!(head("ab`cd efgh", 4), ("", true));
    let text = format!("see password=ab`{}", "c".repeat(5000));
    assert_eq!(
        mask_cut(&text, 100),
        "see [secret: a word too long to check]"
    );
}

/// #691, the review of a131fd3: out of a code span, a value out of
/// quotes read on past a run that opens one, to the end of its word: in
/// a word of many assignments with a backtick between each, each value
/// out of a span between runs that pair read the rest of the word, which
/// cost the square of its length (the commit before stopped at the next
/// backtick). It ends where a span opens, as CommonMark has code start
/// there; a run that opens none is still its own.
#[test]
fn a_value_out_of_code_ends_where_a_span_opens() {
    let a = "[secret: a password or token assigned to a name]";
    for (text, want) in [
        (
            "password=hunter22`code` here",
            format!("password={a}`code` here"),
        ),
        (
            "Use token=hunter22``{`` there",
            format!("Use token={a}``{{`` there"),
        ),
        ("password=ab`cdefgh x", format!("password={a} x")),
    ] {
        assert_eq!(mask(text), want, "{text:?}");
    }
    // Each unit, and how many secrets in it. Measured in a debug build:
    // of `token=$TOKEN` and a backtick, 2.5 and 10 thousand took 1.5 s
    // and 16 s before; of `senha:abcdefgh` and one, 2.4 s and 41 s; 80
    // thousand of each take some 2.2 s now, 20 thousand half a second.
    for (unit, each) in [
        ("password=hunter22`", 1),
        ("?password=hunter22`", 1),
        ("token=$TOKEN`", 0),
        ("senha:abcdefgh`", 0),
    ] {
        assert_linear(unit, 20_000, |times| {
            let text = unit.repeat(times);
            let (found, took) = timed(|| scan(&text));
            assert_eq!(found.len(), times * each, "{unit}");
            took
        });
    }
}

/// #691, the review of a1dd8d1: in a fence, where backticks open no
/// span, a value out of quotes read on past each backtick to the end of
/// its word: a line of many `senha:` with a password of letters, each
/// after a backtick, read the rest of the line at each, which cost the
/// square of its length; commas and parentheses between such words did
/// so too (#695). A value out of quotes ends before the next word that
/// assigns to a secret name, and the backticks right before it.
#[test]
fn a_value_out_of_quotes_ends_before_the_next_word_that_assigns() {
    let a = "[secret: a password or token assigned to a name]";
    for (text, want) in [
        (
            "password=hunter22,token=riverstone1 x",
            format!("password={a},token={a} x"),
        ),
        (
            "~~~\npassword=hunter22`token=riverstone x\n~~~",
            format!("~~~\npassword={a}`token={a} x\n~~~"),
        ),
        (
            "~~~\nsenha:abcd1234``x?api_key=riverstone x\n~~~",
            format!("~~~\nsenha:{a}``x?api_key={a} x\n~~~"),
        ),
        // A word that assigns nothing secret is still the value's.
        ("password=ab`cd,efgh x", format!("password={a} x")),
        ("password=ab,user=bob x", format!("password={a} x")),
    ] {
        assert_eq!(mask(text), want, "{text:?}");
    }
    // Each unit, written 20 thousand times on a line in a fence, the
    // secrets in it, and in the last: a password of letters glued to the
    // next `senha:` runs into it, a literal since the review of 27c7322,
    // and only the last is a word of prose. Measured in a debug build: of
    // `` `senha:abcdefgh ``, 2.5, 5 and 10 thousand took 5 s, 16 s and 65 s
    // before, as long with commas or parentheses in place of the
    // backticks; 40 thousand of each take some 1 s now.
    for (unit, each, last) in [
        ("`senha:abcdefgh", 1, 0),
        ("`senha:abcdefgh`x", 1, 0),
        ("`password=hunter22", 1, 1),
        ("senha:abcdefgh,", 1, 0),
        ("senha:abcdefgh(", 0, 0),
        ("senha:abcdefgh,x?", 1, 0),
        ("password=hunter22,", 1, 1),
    ] {
        assert_linear(unit, 20_000, |times| {
            let text = format!("~~~\n{}\n~~~", unit.repeat(times));
            let (found, took) = timed(|| scan(&text));
            assert_eq!(found.len(), (times - 1) * each + last, "{unit}");
            took
        });
    }
}

/// #691, the review of 27c7322: each value out of quotes looked for the
/// next word that assigns to a secret name and took off the backticks
/// right before it, again at each: many `password = …` and then many
/// backticks glued to a `token=` cost the square of their number. Where
/// each such word cuts a value is read once.
#[test]
fn many_values_before_backticks_and_a_word_that_assigns_take_linear_time() {
    // Measured in a debug build: 40 thousand took 214 s before, and take
    // some 2 s now.
    assert_linear("values, then backticks", 20_000, |times| {
        let text = format!(
            "{}{}token=riverstone",
            "password = hunter22 ".repeat(times),
            "`".repeat(times)
        );
        let (found, took) = timed(|| scan(&text));
        assert_eq!(found.len(), times + 1);
        took
    });
}

#[test]
fn only_the_closing_brackets_a_value_does_not_open_come_off_its_end() {
    for (raw, want) in [
        ("abc123", "abc123"),
        ("abc123).", "abc123"),
        ("ab(c1)23)", "ab(c1)23"),
        ("abc(123)", "abc(123)"),
        ("abc(123));", "abc(123)"),
        ("a[b(c123)])},", "a[b(c123)]"),
        ("a(b1.),;)]", "a(b1.)"),
        ("a<b{1>.}.>;}", "a<b{1>.}"),
        ("a)b(123)", "a)b(123"),
        ("é123>}", "é123"),
        (")].,", ""),
        ("", ""),
    ] {
        assert_eq!(trim_value(raw), want, "{raw}");
    }
}

/// #828: at each closing bracket taken off the end of a value, those of the
/// whole value were counted again: many of them cost the square of their
/// number.
#[test]
fn many_closing_brackets_after_a_value_take_linear_time() {
    for unit in [")", "]", "}", ">", ").", ")]}>,"] {
        assert_linear(unit, 80_000, |times| {
            let text = format!("password=hunter22{}", unit.repeat(times));
            let (found, took) = timed(|| scan(&text));
            assert_eq!(found.len(), 1, "{unit}");
            took
        });
    }
}

#[test]
fn a_word_in_place_of_the_secret_is_not_one() {
    // #361: the name of a secret, or `pass`, where the value goes, as in
    // the examples of documentation and in code.
    for text in [
        "DATABASE_URL=postgres://user:password@localhost:5432/db",
        "scheme://user:password@host",
        "mysql://root:pass@localhost/app",
        "mysql://root:PASS@localhost/app.",
        "redis://:secret@localhost:6379",
        "https://USER:TOKEN@github.com/o/r.git",
        "https://oauth2:token@gitlab.com/o/r.git",
        "postgresql://admin:senha@db:5432/app",
        "ftp://me:pwd@ftp.example.com/",
        "postgres://u:Password@h/db?password=password",
        "https://u:api-key@h/",
        "amqp://guest:passwd@rabbit:5672/",
        "password=password",
        "PASSWORD=secret",
        "Client(api_key=api_key, token=token, password=pass)",
        r#"{"password": "password", "token": "token"}"#,
    ] {
        assert!(scan(text).is_empty(), "{text}: {:?}", scan(text));
    }
    // A word with more to it is a password.
    let url = "[secret: a password in a URL]";
    let a = "[secret: a password or token assigned to a name]";
    let cases = [
        (
            "postgres://user:password1@localhost/db".to_string(),
            format!("postgres://user:{url}@localhost/db"),
        ),
        (
            "mysql://root:passw0rd@localhost/app".to_string(),
            format!("mysql://root:{url}@localhost/app"),
        ),
        (
            "redis://:secret22@localhost".to_string(),
            format!("redis://:{url}@localhost"),
        ),
        (
            "https://user:tokens@host/".to_string(),
            format!("https://user:{url}@host/"),
        ),
        ("password=passwords".to_string(), format!("password={a}")),
        ("PASSWORD=supersecret".to_string(), format!("PASSWORD={a}")),
        (
            r#"password = "my password""#.to_string(),
            format!(r#"password = "{a}""#),
        ),
    ];
    for (text, want) in cases {
        assert_eq!(mask(&text), want, "{text}");
        assert!(refuse("the body", &text).is_err(), "{text}");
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

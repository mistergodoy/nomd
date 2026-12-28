use super::*;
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
        r"\ntoken=hunter22",
        r"\ntoken=$x",
        r"\ntoken",
        r"\r\n",
        r"a\n",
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

#[test]
fn a_name_after_a_written_break_is_one() {
    // #872: what comes before the break is not part of the name.
    let a = "[secret: a password or token assigned to a name]";
    for e in [r"\n", r"\r", r"\t", r"\r\n", r"\\n", r"\u000a"] {
        for (text, want) in [
            (
                format!("done{e}token=riverstone22"),
                format!("done{e}token={a}"),
            ),
            (
                format!("done{e}senha: riverstone22 x"),
                format!("done{e}senha: {a} x"),
            ),
            (
                format!("done{e}token = riverstone22 x"),
                format!("done{e}token = {a} x"),
            ),
            (
                format!("a=b{e}secret = riverstone22 x"),
                format!("a=b{e}secret = {a} x"),
            ),
            (
                format!(r#"{{"stdout":"x?a=1{e}pass=ab&cd#12"}}"#),
                format!(r#"{{"stdout":"x?a=1{e}pass={a}"}}"#),
            ),
            // The place grep prints, after the break.
            (
                format!("done{e}app.yml:12:token=riverstone22"),
                format!("done{e}app.yml:12:token={a}"),
            ),
        ] {
            assert_eq!(mask(&text), want, "{text}");
            assert!(scan(&mask(&text)).is_empty(), "{text}");
            assert!(refuse("the body", &text).is_err(), "{text}");
        }
    }
    // After a path the next line is one too.
    assert_eq!(
        mask(r"C:\app\run.log\ntoken=riverstone22"),
        format!(r"C:\app\run.log\ntoken={a}")
    );
}

#[test]
fn a_name_after_a_written_break_that_assigns_no_secret() {
    for text in [
        // Folders and files, whose first letter is not an escape's.
        r"C:\notas\token: riverstone22",
        r"C:\notas\token=riverstone22",
        r"notas\token: riverstone22",
        r"C:\notas\senha = riverstone22",
        // Prose, code, placeholders and the results of tests.
        r"done\ntoken: 3500 used",
        r"done\ntoken: $TOKEN",
        r"{\ntoken: req.header2(x)}",
        r"use a;\ntoken::decode22()",
        r"done\nPASS: TestLogin2",
        r"done\ntokens=riverstone22",
        // The token of a page, also after two breaks in a row.
        r"utf-8;a=b\nnext_token=abc12345",
        r"utf-8;a=b\r\n\r\nnext_token=abc12345",
        r"a=b\r\npage_token=abc12345&size=2",
        r"a=b\\r\\nnext_token = abc12345",
        r"done\n=riverstone22",
    ] {
        assert!(scan(text).is_empty(), "{text}: {:?}", scan(text));
    }
}

/// #874: a name and a value in escaped quotes, as in JSON inside a string,
/// read as in quotes of their own: the value whole, and nothing around it.
#[test]
fn a_name_and_a_value_in_escaped_quotes() {
    let a = "[secret: a password or token assigned to a name]";
    for (text, want) in [
        (
            r#"{\"token\":\"hunter22\"}"#,
            format!(r#"{{\"token\":\"{a}\"}}"#),
        ),
        // Letters only count too: the name is in quotes.
        (
            r#"{\"token\": \"riverstone\", \"page\": 2}"#,
            format!(r#"{{\"token\": \"{a}\", \"page\": 2}}"#),
        ),
        (
            r#"{\"user\":\"bob\",\"dbPassword\" : \"river stone\"}"#,
            format!(r#"{{\"user\":\"bob\",\"dbPassword\" : \"{a}\"}}"#),
        ),
        // One string deeper, and another.
        (
            r#"{\\\"token\\\":\\\"riverstone\\\",\\\"a\\\":1}"#,
            format!(r#"{{\\\"token\\\":\\\"{a}\\\",\\\"a\\\":1}}"#),
        ),
        (
            r#"\\\\\\\"token\\\\\\\":\\\\\\\"riverstone\\\\\\\""#,
            format!(r#"\\\\\\\"token\\\\\\\":\\\\\\\"{a}\\\\\\\""#),
        ),
        // Glued to a prefix or to a break.
        (
            r#"{\n  \"token\": \"riverstone\"\n}"#,
            format!(r#"{{\n  \"token\": \"{a}\"\n}}"#),
        ),
        // Only the value in them.
        (
            r#""psql \"password=\"river stone\" host=db\"""#,
            format!(r#""psql \"password=\"{a}\" host=db\"""#),
        ),
        (
            r#"say token = \"riverstone\" and go"#,
            format!(r#"say token = \"{a}\" and go"#),
        ),
        (
            r"{\'token\': \'riverstone\'}",
            format!(r"{{\'token\': \'{a}\'}}"),
        ),
        // A quote and a `\` of the value's own.
        (
            r#"{\"token\":\"river\\\"stone\",\"a\":\"b\"}"#,
            format!(r#"{{\"token\":\"{a}\",\"a\":\"b\"}}"#),
        ),
        (
            r#"{\"token\":\"riverstone\\\\\",\"a\":\"b\"}"#,
            format!(r#"{{\"token\":\"{a}\",\"a\":\"b\"}}"#),
        ),
        // A line break of its own is in it, that of the text is not.
        (
            r#"{\"token\":\"river\\nstone\"}"#,
            format!(r#"{{\"token\":\"{a}\"}}"#),
        ),
        (
            r#"token = \"riverstone\n next = \"b\""#,
            format!(r#"token = \"{a}\n next = \"b\""#),
        ),
        (
            r#"token = \\\"riverstone\\n next = \\\"b\\\""#,
            format!(r#"token = \\\"{a}\\n next = \\\"b\\\""#),
        ),
        // Left open: the string around it ends it.
        (
            r#"{"body":"{\"token\":\"riverstone"} and more"#,
            format!(r#"{{"body":"{{\"token\":\"{a}"}} and more"#),
        ),
    ] {
        assert_eq!(mask(text), want, "{text}");
        assert!(scan(&want).is_empty(), "{want}: {:?}", scan(&want));
        assert!(refuse("the body", text).is_err(), "{text}");
    }
    for text in [
        r#"{\"token\":\"\"}"#,
        r#"{\"token\":\"$TOKEN\"}"#,
        r#"{\"token\":\"<token>\",\"user\":\"bob\"}"#,
        r#"{\"token\":null,\"next_token\":\"riverstone\"}"#,
        r#"{\"token\":{\"type\":\"string\"}}"#,
        r#"let body = "{\"token\":\"" + token + "\"}";"#,
        r#"format!("{{\"token\":\"{token}\"}}")"#,
        // A label in a sentence, as out of a string.
        r#"the password: \"Required\" field"#,
        r#"folder C:\token\ "riverstone""#,
        // The quote after the name closes a string.
        r#"const START: &str = \"[secret: \";\nlet other = \"b\";"#,
    ] {
        assert!(scan(text).is_empty(), "{text}: {:?}", scan(text));
    }
}

/// #877: a quote written by its code, as .NET's JSON has it, is read as an
/// escaped one: the value whole, and nothing around it.
#[test]
fn a_name_and_a_value_in_quotes_written_by_their_code() {
    let a = "[secret: a password or token assigned to a name]";
    for (text, want) in [
        (
            r"{\u0022token\u0022:\u0022riverstone\u0022}",
            format!(r"{{\u0022token\u0022:\u0022{a}\u0022}}"),
        ),
        (
            r"{\u0022dbPassword\u0022 : \u0022river stone\u0022,\u0022a\u0022:1}",
            format!(r"{{\u0022dbPassword\u0022 : \u0022{a}\u0022,\u0022a\u0022:1}}"),
        ),
        (
            r"{\u0027token\u0027: \u0027riverstone\u0027}",
            format!(r"{{\u0027token\u0027: \u0027{a}\u0027}}"),
        ),
        // One string deeper, and another.
        (
            r"{\\u0022token\\u0022:\\u0022riverstone\\u0022,\\u0022a\\u0022:1}",
            format!(r"{{\\u0022token\\u0022:\\u0022{a}\\u0022,\\u0022a\\u0022:1}}"),
        ),
        (
            r"\\\\u0022token\\\\u0022:\\\\u0022riverstone\\\\u0022",
            format!(r"\\\\u0022token\\\\u0022:\\\\u0022{a}\\\\u0022"),
        ),
        // `\"` in a string of .NET.
        (
            r"{\\\u0022token\\\u0022:\\\u0022riverstone\\\u0022}",
            format!(r"{{\\\u0022token\\\u0022:\\\u0022{a}\\\u0022}}"),
        ),
        // A quote and a `\` of the value's own.
        (
            r"{\u0022token\u0022:\u0022river\\u0022stone\u0022}",
            format!(r"{{\u0022token\u0022:\u0022{a}\u0022}}"),
        ),
        (
            r"{\u0022token\u0022:\u0022river\\\u0022stone\u0022}",
            format!(r"{{\u0022token\u0022:\u0022{a}\u0022}}"),
        ),
        (
            r"{\u0022token\u0022:\u0022riverstone\\\\\u0022,\u0022a\u0022:\u0022b\u0022}",
            format!(r"{{\u0022token\u0022:\u0022{a}\u0022,\u0022a\u0022:\u0022b\u0022}}"),
        ),
        (
            r#"{"token":"river\u0022stone","a":"b"}"#,
            format!(r#"{{"token":"{a}","a":"b"}}"#),
        ),
        // Out of quotes, the string around it ends it.
        (
            r"{\u0022cmd\u0022:\u0022x token=hunter22\u0022}",
            format!(r"{{\u0022cmd\u0022:\u0022x token={a}\u0022}}"),
        ),
        // Left open, and with characters of many bytes around.
        (
            r#"{"açúcar":"{\u0022token\u0022:\u0022pão de ló"} é"#,
            format!(r#"{{"açúcar":"{{\u0022token\u0022:\u0022{a}"}} é"#),
        ),
        // Two in a text, and mixed with `\"`.
        (
            r#"\u0022token\u0022:\u0022riverstone\u0022 \"token\":\"riverstone\" token=hunter22"#,
            format!(r#"\u0022token\u0022:\u0022{a}\u0022 \"token\":\"{a}\" token={a}"#),
        ),
    ] {
        assert_eq!(mask(text), want, "{text}");
        assert!(scan(&want).is_empty(), "{want}: {:?}", scan(&want));
        assert!(refuse("the body", text).is_err(), "{text}");
    }
    for text in [
        r"{\u0022token\u0022:\u0022\u0022}",
        r"{\u0022token\u0022:\u0022$TOKEN\u0022}",
        r"{\u0022token\u0022:null,\u0022next_token\u0022:\u0022riverstone\u0022}",
        r"{\u0022token\u0022:{\u0022type\u0022:\u0022string\u0022}}",
        r"the password: \u0022Required\u0022 field",
        r"\u0022",
        r"\u002",
        // No escape without its backslash.
        "u0022token u0022:u0022riverstone u0022",
    ] {
        assert!(scan(text).is_empty(), "{text}: {:?}", scan(text));
    }
}

/// #874: after a line break written in two characters, a name starts a line
/// as after a real one, and a value of letters in quotes is a literal.
#[test]
fn a_literal_on_a_line_written_in_a_string() {
    let a = "[secret: a password or token assigned to a name]";
    for (text, want) in [
        (
            r"user: bob\ntoken: 'riverstone'",
            format!(r"user: bob\ntoken: '{a}'"),
        ),
        (
            r"user: bob\r\n  - token: 'riverstone'\r\nport: 1",
            format!(r"user: bob\r\n  - token: '{a}'\r\nport: 1"),
        ),
        (
            r#"{"text":"user: bob\ntoken: \"riverstone\""}"#,
            format!(r#"{{"text":"user: bob\ntoken: \"{a}\""}}"#),
        ),
        (
            r"token: 'riverstone'\nport: 1",
            format!(r"token: '{a}'\nport: 1"),
        ),
        (
            r"{user: bob,\n password: 'riverstone', port: 1}",
            format!(r"{{user: bob,\n password: '{a}', port: 1}}"),
        ),
    ] {
        assert_eq!(mask(text), want, "{text}");
        assert!(refuse("the body", text).is_err(), "{text}");
    }
    for text in [
        r"the form:\nPassword: 'Required'\nUser: 'Required'",
        r#"{"text":"the form:\nPassword: 'Required', then go"}"#,
        r"the form:\nthe password: 'required'\n",
        r"the form:\npassword: 'required' field",
        r"a\ttoken: 'riverstone' b",
    ] {
        assert!(scan(text).is_empty(), "{text}: {:?}", scan(text));
    }
}

/// #874, the review of 4e44101: a line break written in two characters
/// between the separator and the value in quotes, as a real one there.
#[test]
fn a_value_after_a_written_break() {
    let a = "[secret: a password or token assigned to a name]";
    for (text, value) in [
        (r#"{"body":"{\"token\":\n\"riverstone\"}"}"#, "riverstone"),
        (
            r#"{"body":"{\"token\":\r\n  \"riverstone\",\n\"a\":1}"}"#,
            "riverstone",
        ),
        (r#"{\"token\" : \n\n\t\"river stone\"}"#, "river stone"),
        (r#"{\"token\":\t\"riverstone\"}"#, "riverstone"),
        (r"{\'token\':\n\'riverstone\'}", "riverstone"),
        // One string deeper, and quotes written by their code.
        (r#"{\\\"token\\\":\\n\\\"riverstone\\\"}"#, "riverstone"),
        (
            r"{\u0022token\u0022:\n\u0022riverstone\u0022}",
            "riverstone",
        ),
        // In a string of the other quote.
        (r#"'{"token":\n  "riverstone"}'"#, "riverstone"),
        // A name out of quotes.
        (r#""password=\n\"riverstone\"""#, "riverstone"),
        (r#""password =\n\"riverstone\"""#, "riverstone"),
        (r#""password :=\n\"riverstone\"""#, "riverstone"),
        (r#""the token:\n\"hunter22\"""#, "hunter22"),
        (r#""user: bob\ntoken:\n  \"riverstone\"""#, "riverstone"),
    ] {
        for text in [text.to_owned(), breaks_by_code(text)] {
            let want = text.replace(value, a);
            assert_eq!(mask(&text), want, "{text}");
            assert!(scan(&want).is_empty(), "{want}: {:?}", scan(&want));
            assert!(refuse("the body", &text).is_err(), "{text}");
        }
    }
    for text in [
        // The quote closes the string the break is in.
        r#"print("token=\n" + riverstone + "x")"#,
        r#"print("the token:\n" + hunter22 + "x")"#,
        r#"print("{\"token\":\n" + hunter22 + "x")"#,
        r#"print('{"token":\n' + hunter22 + 'x')"#,
        r#"{\"token\":\n\"\"}"#,
        r#"{\"token\":\n\"$TOKEN\"}"#,
        r#"{\"token\":\n{\"type\":\"string\"}}"#,
        r#"{\"token\":\nnull,\"a\":\"riverstone\"}"#,
        r"token :=\n\n x",
        // As after a real break: a label of prose, its value not deeper, or
        // past a blank line.
        r#""user: bob\ntoken:\n\"riverstone\"""#,
        r#""user: bob\n  token:\n  \"riverstone\"""#,
        r#""the token:\n\n\"hunter22\"""#,
    ] {
        for text in [text.to_owned(), breaks_by_code(text)] {
            assert!(scan(&text).is_empty(), "{text}: {:?}", scan(&text));
        }
    }
    // Hex digits in capitals.
    let text = r#"{\"token\":\u000D\u000A\"riverstone\"}"#;
    assert_eq!(mask(text), text.replace("riverstone", a));
}

/// #874, the review of 1f2d7c0: a line break or a tab written before the
/// separator, in two characters or by its code.
#[test]
fn a_value_after_a_break_written_before_the_separator() {
    let a = "[secret: a password or token assigned to a name]";
    for before in [r"\t", r"\n", r"\r\n  ", r" \t ", r"\n\n\t"] {
        for sep in [":", "=", ":="] {
            for after in ["", " ", r"\t", r"\n", r" \r\n  "] {
                for (name, value) in [
                    (r#"{"body":"{\"token\"@\"riverstone\"}"}"#, "riverstone"),
                    (r#"{\"token\"@\"river stone\",\"a\":1}"#, "river stone"),
                    (r"{\'token\'@\'riverstone\'}", "riverstone"),
                    (r"{\u0022token\u0022@\u0022riverstone\u0022}", "riverstone"),
                    // In a string of the other quote.
                    (r#"'{"token"@"riverstone"}'"#, "riverstone"),
                    (r#""{'token'@'riverstone'}""#, "riverstone"),
                    // The name in the other quote, the value in the string's.
                    (r#""{'token'@\"riverstone\"}""#, "riverstone"),
                    (r#"'{"token"@\'riverstone\'}'"#, "riverstone"),
                    (r#""{\"token\"@\'riverstone\'}""#, "riverstone"),
                ] {
                    let gap = format!("{before}{sep}{after}");
                    let text = name.replace('@', &gap);
                    // One string deeper.
                    let deeper = r#"{\\\"token\\\"@\\\"riverstone\\\"}"#
                        .replace('@', &gap.replace('\\', r"\\"));
                    let by_code = breaks_by_code(&text);
                    for (text, value) in [(text, value), (by_code, value), (deeper, "riverstone")] {
                        let want = text.replace(value, a);
                        assert_eq!(mask(&text), want, "{text}");
                        assert!(scan(&want).is_empty(), "{want}: {:?}", scan(&want));
                        assert!(refuse("the body", &text).is_err(), "{text}");
                    }
                }
            }
        }
    }
    // A name out of quotes.
    for (text, value) in [
        (r#""password\t=\"riverstone\"""#, "riverstone"),
        (r#""password \t = \"riverstone\"""#, "riverstone"),
        (r#""password\n:=\n\"riverstone\"""#, "riverstone"),
        (r#""the token\t: \"hunter22\"""#, "hunter22"),
        (r#""user: bob\npassword\t=\t\"riverstone\"""#, "riverstone"),
    ] {
        for text in [text.to_owned(), breaks_by_code(text)] {
            assert_eq!(mask(&text), text.replace(value, a), "{text}");
        }
    }
    for text in [
        // The quote closes the string the break is in.
        r#"print("token\t:" + riverstone + "x")"#,
        r#"print("the token\t: " + hunter22 + "x")"#,
        r#"print("password\t=" + hunter22 + "x")"#,
        r#"print("{\"token\"\t:" + hunter22 + "x")"#,
        // The name in the other quote (the review of 8b848c3).
        r#"print("'token'\t:" + hunter22 + "x")"#,
        r#"print("{'token' \t = " + hunter22 + "x")"#,
        r#"print("'token'\n:\t" + hunter22 + "x")"#,
        r#"print('"token"\t:' + hunter22 + 'x')"#,
        r#"print("{'token'\t:\"" + hunter22 + "\"}")"#,
        // No value, or none that is real.
        r#"{\"token\"\t:\"\"}"#,
        r#"{\"token\"\t:\"$TOKEN\"}"#,
        r#"{\"token\"\t:{\"type\":\"string\"}}"#,
        r#"{\"token\"\t:null,\"a\":\"riverstone\"}"#,
        // Not a separator, nor a name.
        r#"{\"token\"\t,\"riverstone\"}"#,
        r#"if (\"token\"\t==\"riverstone\")"#,
        r#"{\"token\"\t=>\"riverstone\"}"#,
        r#"token\t::\"riverstone\""#,
        r#"{\"title\"\t:\"riverstone\"}"#,
        r#"C:\password\temp: \"riverstone\""#,
        // A label of prose past a blank line.
        r#""the token\n\n: \"hunter22\"""#,
        // As with a space there: a word in quotes in a sentence.
        r#""the password\t: \"Required\" field""#,
    ] {
        for text in [text.to_owned(), breaks_by_code(text)] {
            assert!(scan(&text).is_empty(), "{text}: {:?}", scan(&text));
        }
    }
}

/// `text` with its line breaks and tabs written by their code.
fn breaks_by_code(text: &str) -> String {
    text.replace(r"\n", r"\u000a")
        .replace(r"\r", r"\u000d")
        .replace(r"\t", r"\u0009")
}

#[test]
fn many_escaped_quotes_take_linear_time() {
    for unit in [
        r#"\"token\":\"riverstone\","#,
        r#"\"token\":\"$x\\\""#,
        r#"token=\""#,
        r#"\"token\":\n\"riverstone\","#,
        r"token:\n\n",
        r#"\"token\":\u000a\"riverstone\","#,
        r"token:\u000a\u000a",
        r#"\"token\"\t:\t\"riverstone\","#,
        r"token\t",
        r"token\t \n:",
        r"\t ",
        r#"token=\\\" "#,
        r"\u0022token\u0022:\u0022riverstone\u0022,",
        r"\\\\u0022",
        r"https://bob:x\u0027y@h.example",
        r"\u0022http://h.example:80\u0022:\u0022a@b.example",
        r"\ntoken: 'x' ",
        r"\n\r",
        r"\\\\",
    ] {
        assert_linear(unit, 20_000, |times| {
            let text = format!("token: \\\"{}", unit.repeat(times));
            timed(|| scan(&text)).1
        });
    }
}

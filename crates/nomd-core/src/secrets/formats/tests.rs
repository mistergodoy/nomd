use super::*;
use std::borrow::Cow;

use crate::secrets::masking::mask;
use crate::secrets::tests::{GH, assert_linear, kind, pem, timed};
use crate::secrets::{refuse, scan};

/// A GitLab token built at run time, so that the source holds nothing
/// shaped like one: the classic format (`glpat-` and 20 characters) or
/// the routable one (#423: 27 characters or more, a dot, 2 of version
/// and 7 of CRC in lowercase base36).
fn glpat(routable: bool) -> String {
    let fake = "Fake_0nly-";
    if routable {
        format!("glpat-{}.{}{}", fake.repeat(3), "01", "testcrc")
    } else {
        format!("glpat-{}", fake.repeat(2))
    }
}

#[test]
fn known_formats() {
    let (classic, routable) = (glpat(false), glpat(true));
    let cases = [
        (
            "key sk-ant-api03-AbCdEf1234567890xyzXYZ-_abc here",
            "Anthropic",
        ),
        ("OPENAI sk-proj-1234567890abcdefABCDEF", "sk-"),
        (GH, "GitHub"),
        (
            "github_pat_11ABCDEFG0123456789_abcdefghijklmnopqrstuv",
            "GitHub",
        ),
        (classic.as_str(), "GitLab"),
        (routable.as_str(), "GitLab"),
        ("xoxb-123456789012-abcdefABCDEF", "Slack"),
        ("AKIAIOSFODNN7EXAMPLE", "AWS"),
        ("AIzaSyA1234567890abcdefghijklmnopqrstuv", "Google"),
        ("sk_live_51H8abcdefghijklmnop", "Stripe"),
        ("npm_abcdefghijklmnopqrstuvwxyz0123456789", "npm"),
        (
            "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U",
            "JWT",
        ),
        ("postgres://admin:hunter22@db.example.com/app", "URL"),
    ];
    for (text, want) in cases {
        let k = kind(text).unwrap_or_else(|| panic!("not found in {text}"));
        assert!(k.contains(want), "{text}: {k}");
    }
}

/// Letters and digits, for the bodies of the fake keys below.
const B62: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";

/// Hex digits, for the bodies of the fake keys below.
const HEX: &str = "0123456789abcdef";

/// `n` characters of `alphabet`, the same on every run: the random body
/// of a fake key, made at run time so that the source holds nothing
/// shaped like one.
fn body(seed: u64, n: usize, alphabet: &str) -> String {
    let a = alphabet.as_bytes();
    let mut x = seed;
    (0..n)
        .map(|_| {
            // A 64-bit LCG (the constants of Knuth's MMIX), its high bits.
            x = x
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            char::from(a[(x >> 33) as usize % a.len()])
        })
        .collect()
}

/// [`body`] of base62 with a hyphen as every `every`-th character, from
/// the `from`-th on: no run between them reaches `every` characters.
fn hyphenated(seed: u64, n: usize, every: usize, from: usize) -> String {
    body(seed, n, B62)
        .chars()
        .enumerate()
        .map(|(i, c)| if i % every == from { '-' } else { c })
        .collect()
}

/// A UUID of [`body`]'s hex digits.
fn uuid(seed: u64) -> String {
    let h = body(seed, 32, HEX);
    format!(
        "{}-{}-{}-{}-{}",
        &h[..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..]
    )
}

/// Base64 of `OpenAI`, in the middle of every OpenAI key.
const OPENAI_MARK: &str = "T3BlbkFJ";

/// Lower-case letters, for the groups of the fake Helicone keys.
const LOWER: &str = "abcdefghijklmnopqrstuvwxyz";

/// `n` characters of words joined by hyphens, as a slug is made.
fn words(n: usize) -> String {
    "Fake-Only-Body-".repeat(n / 15 + 1)[..n].to_string()
}

/// Four groups of 7 characters of `alphabet` joined by hyphens, as
/// Helicone's keys end.
fn groups(seed: u64, alphabet: &str) -> String {
    (0..4)
        .map(|i| body(seed + i, 7, alphabet))
        .collect::<Vec<_>>()
        .join("-")
}

/// Keys in the shape of the real ones (#483), with their kind: OpenAI's
/// (`sk-proj-`, `sk-svcacct-`, `sk-admin-`, 58 or 74 characters of
/// base64url on each side of the mark; the legacy ones, 20 of base62 on
/// each side and no family), Anthropic's (`sk-ant-api03-`,
/// `sk-ant-admin01-`, 93 of base64url and `AA`, and families with no
/// version), OpenRouter's (`sk-or-v1-` and 64 hex digits), Langfuse's
/// (`sk-lf-` and a UUID, or what its operator sets), Helicone's (four
/// groups of 7 after `sk-`, `sk-helicone-` or `pk-helicone-`, and its
/// proxy keys) and the `sk-` of other services (32 hex digits, 22
/// characters, a UUID).
fn sk_keys() -> Vec<(String, &'static str)> {
    let b64 = format!("{B62}-_");
    let sk = SK;
    let mark = |family: &str, half: usize, seed: u64, alphabet: &str| {
        format!(
            "sk-{family}{}{OPENAI_MARK}{}",
            body(seed, half, alphabet),
            body(seed + 1, half, alphabet)
        )
    };
    // Groups that are words: letters, then the digits of a number.
    let worded = (0..4)
        .map(|i| {
            format!(
                "{}{}",
                body(80 + i, 4, LOWER),
                body(90 + i, 3, "0123456789")
            )
        })
        .collect::<Vec<_>>()
        .join("-");
    vec![
        (mark("proj-", 74, 1, &b64), sk),
        (mark("proj-", 58, 3, &b64), sk),
        (mark("svcacct-", 74, 5, &b64), sk),
        (mark("admin-", 58, 7, &b64), sk),
        (mark("", 20, 9, B62), sk),
        (format!("sk-ant-api03-{}AA", body(11, 93, &b64)), ANTHROPIC),
        (
            format!("sk-ant-admin01-{}AA", body(12, 93, &b64)),
            ANTHROPIC,
        ),
        // Hyphens of base64url in the body, one right before `AA`.
        (
            format!(
                "sk-ant-api03-{}-{}_{}-AA",
                body(13, 40, B62),
                body(14, 30, B62),
                body(15, 20, B62)
            ),
            ANTHROPIC,
        ),
        // Hyphens that leave no run of 16 (the 98847e2 rule needed
        // one), `AA` in a short run, and the mark in one.
        (
            format!("sk-ant-api03-{}-AA", hyphenated(22, 92, 13, 12)),
            ANTHROPIC,
        ),
        (
            format!("sk-ant-admin01-{}AA", hyphenated(23, 93, 11, 5)),
            ANTHROPIC,
        ),
        (
            format!(
                "sk-proj-{}{OPENAI_MARK}-{}",
                hyphenated(24, 74, 12, 6),
                hyphenated(25, 73, 12, 11)
            ),
            sk,
        ),
        (
            format!(
                "sk-proj-{}-{}{OPENAI_MARK}{}-{}",
                body(16, 3, B62),
                body(17, 70, B62),
                body(18, 70, B62),
                body(19, 3, B62)
            ),
            sk,
        ),
        (format!("sk-or-v1-{}", body(20, 64, HEX)), sk),
        (format!("sk-lf-{}", uuid(26)), sk),
        // Only letters in the groups: words, and no digit.
        (format!("sk-helicone-{}", groups(27, LOWER)), sk),
        (
            format!("sk-helicone-eu-{}", groups(31, "abc0123456789")),
            sk,
        ),
        // Its older keys, the groups after a bare `sk-`: words, with no
        // digit or with the digits of a number.
        (format!("sk-{}", groups(50, LOWER)), sk),
        (format!("sk-{worded}"), sk),
        // Any letter, digit or `_` in the groups, after a region and a
        // kind; a proxy key (base32 groups and a UUID); a key to write.
        (format!("sk-eu-cp-{}", groups(54, &format!("{B62}_"))), sk),
        (format!("sk-helicone-eu-rl-{worded}"), sk),
        (
            format!(
                "sk-helicone-proxy-{}-{}",
                groups(58, "abcdefghijklmnopqrstuvwxyz234567"),
                uuid(62)
            ),
            sk,
        ),
        (format!("pk-helicone-{}", groups(63, LOWER)), HELICONE),
        (format!("pk-helicone-eu-{worded}"), HELICONE),
        // Anthropic's of a family with no version, and words in the
        // body: after `sk-ant-` the words are a key.
        (format!("sk-ant-usr-{}", words(39)), ANTHROPIC),
        (format!("sk-ant-svc-{}", words(24)), ANTHROPIC),
        // Langfuse's as its operator sets them: the example of its
        // documentation, short, and words with a number.
        (format!("sk-lf-{}", "1234567890"), sk),
        (format!("sk-lf-acme-prod-{}-{}", "secret", "2024"), sk),
        // And with no digit, if it does not read as words (the review of
        // 4b38862): letters of both cases, or lower case with five
        // consonants in a row.
        (format!("sk-lf-{}", "NqVpZmtKaXwr"), sk),
        (format!("sk-lf-{}", body(64, 16, &B62[..52])), sk),
        (format!("sk-lf-{}", "qwhfkzmtrb"), sk),
        (format!("sk-{}", body(21, 32, HEX)), sk),
        (format!("sk-{}", uuid(35)), sk),
        // 22 characters a hyphen cuts short (a proxy's, as LiteLLM's).
        (
            format!("sk-{}-{}", body(36, 10, B62), body(37, 11, B62)),
            sk,
        ),
        // The same in lower case, in runs that read as words, or would
        // with no limit of consonants (the reviews of 4b38862 and
        // 5c79a37): words after `sk-` are a key.
        (format!("sk-{}-{}", "muspqcwgh8", "kvjnrytbzcw"), sk),
        (
            format!("sk-{}8-{}", body(65, 9, LOWER), body(66, 11, LOWER)),
            sk,
        ),
        (format!("sk-{}-{}", "kavomebuxi8", "tolerifan"), sk),
        (format!("sk-{}-{}-{}", "qavomebu8", "toler", "ivanog"), sk),
        (
            format!(
                "sk-{}-{}-{}2",
                body(67, 8, LOWER),
                body(68, 5, LOWER),
                body(69, 6, LOWER)
            ),
            sk,
        ),
        // Anthropic's cut short.
        (
            format!("sk-ant-api03-{}", hyphenated(38, 40, 9, 8)),
            ANTHROPIC,
        ),
        // With no hyphen, no slug: digits only at the end of lower-case
        // letters, and `sk-ant-` of no known family, without a digit.
        (
            format!("sk-{}{}", body(46, 28, LOWER), body(47, 4, "0123456789")),
            sk,
        ),
        (format!("sk-ant-{}", body(48, 40, &B62[..52])), ANTHROPIC),
    ]
}

/// #930: with token rotation on, Slack writes `xoxe.` before the token of a
/// bot, a user or an app, and gives another to renew it.
#[test]
fn slack_tokens_in_their_real_shapes() {
    let digits = "0123456789";
    let app = format!(
        "1-A{}-{}-{}",
        body(1, 10, B62),
        body(2, 13, digits),
        body(3, 64, HEX)
    );
    let rotated = body(4, 146, B62);
    let user = format!("{}-{}", body(5, 12, digits), body(6, 32, HEX));
    for key in [
        format!("xapp-{app}"),
        format!("xoxe.xapp-{app}"),
        format!("xoxe.xoxb-1-{rotated}"),
        format!("xoxe.xoxp-1-{rotated}"),
        format!("xoxe-1-{rotated}"),
        format!("xoxp-{user}"),
        format!("xwfp-{user}"),
    ] {
        for (before, after) in [
            ("a chave ", " vazou"),
            ("", "."),
            ("https://a.example/?t=", "&b=1"),
            (r#"{"access":""#, r#"","ok":true}"#),
            (r#"{\"access\":\""#, r#"\",\"ok\":true}"#),
            (r"done\n", r"\nnext"),
            ("next=%2Fx%3Ft%3D", "%26b"),
            (r"C:\work\", r"\x"),
        ] {
            let text = format!("{before}{key}{after}");
            let want = format!("{before}[secret: a Slack token]{after}");
            assert_eq!(mask(&text), want, "{text}");
            assert!(refuse("the body", &text).is_err(), "{text}");
        }
    }
}

/// #932: the version after the prefix of an app's token is what tells it from
/// the name of a folder or of a project.
#[test]
fn a_name_that_starts_as_a_slack_token_is_no_key() {
    for name in [
        "xapp-frame-python",
        "xapp-storefront-admin",
        "xapp-5g-core-network",
        "xapp-2024_storefront",
        "xoxe.storefront-admin",
    ] {
        for text in [
            name.to_owned(),
            format!("NAME={name}"),
            format!("/home/ana/{name}/README.md"),
            format!("https://github.com/ana/{name}.git"),
            format!(r"C:\work\{name}\README.md"),
            format!(r"C:\work\n{name}\README.md"),
        ] {
            assert!(scan(&text).is_empty(), "{text}: {:?}", scan(&text));
        }
    }
}

#[test]
fn sk_keys_in_their_real_shapes() {
    // #483: the rule that leaves a name out still takes every format.
    for (key, kind) in sk_keys() {
        let k = format!("[secret: {kind}]");
        let cases = [
            (key.clone(), k.clone()),
            (
                format!("a chave {key} vazou."),
                format!("a chave {k} vazou."),
            ),
            (
                format!("OPENAI_API_KEY={key}"),
                format!("OPENAI_API_KEY={k}"),
            ),
            (
                format!("export KEY=\"{key}\""),
                format!("export KEY=\"{k}\""),
            ),
            (
                format!("https://api.example.com/v1/x?key={key}&page=2"),
                format!("https://api.example.com/v1/x?key={k}&page=2"),
            ),
            (
                format!("https://example.com/keys/{key}/edit"),
                format!("https://example.com/keys/{k}/edit"),
            ),
            (format!("**{key}**"), format!("**{k}**")),
        ];
        for (text, want) in cases {
            assert_eq!(mask(&text), want, "{text}");
            assert!(scan(&mask(&text)).is_empty(), "{text}");
            let err = refuse("the body", &text).unwrap_err().to_string();
            assert!(err.contains(kind), "{err}");
            assert!(!err.contains(&key[key.len().saturating_sub(20)..]), "{err}");
        }
    }
}

#[test]
fn words_after_sk_are_a_key() {
    // #483: what reads as words after `sk-` is a key all the same, but
    // after a name that is none (`SK_NAMES`): after a provider's mark
    // (`sk-ant-`, a family) an operator may choose them, and a random
    // body of lower-case letters may read as words. So is a Helicone
    // key with no digit. Helicone's groups as words: four of 7
    // lower-case letters, none with five consonants in a row.
    let hel = ["fake", "only", "test", "demo"]
        .map(|w| format!("{w}key"))
        .join("-");
    // Capitals and `_` in the groups, still with no digit.
    let caps: Vec<String> = hel
        .split('-')
        .map(|g| g[..1].to_uppercase() + &g[1..])
        .collect();
    let caps = caps.join("-");
    let under = format!("ab_cdef-{}", &hel[8..]);
    let keys = [
        (format!("sk-ant-api03-{}ab-AA", words(90)), ANTHROPIC),
        (format!("sk-ant-admin01-{}ab-AA", words(90)), ANTHROPIC),
        // Families with no version, or none.
        (format!("sk-ant-usr-{}", words(20)), ANTHROPIC),
        (format!("sk-ant-svc-{}", words(20)), ANTHROPIC),
        (format!("sk-ant-{}", words(20)), ANTHROPIC),
        (
            "sk-ant-colony-optimization-2024-tutorial-part-1".to_string(),
            ANTHROPIC,
        ),
        (
            format!("sk-proj-{}{OPENAI_MARK}{}", words(74), words(74)),
            SK,
        ),
        (format!("sk-proj-{}-2024", words(19)), SK),
        (format!("sk-svcacct-{}-2024", words(19)), SK),
        (format!("sk-admin-{}-2024", words(19)), SK),
        (format!("sk-or-{}-2024", words(19)), SK),
        (format!("sk-lf-{}-2024", words(19)), SK),
        // Langfuse's from 8 characters after `lf-`.
        (format!("sk-lf-{}-{}", "secret", "1"), SK),
        (format!("sk-helicone-{}-2024", words(19)), SK),
        // Helicone's groups, after a bare `sk-`, its parts, or `pk-helicone-`.
        (format!("sk-{hel}"), SK),
        (format!("sk-helicone-{hel}"), SK),
        (format!("sk-helicone-rl-{hel}"), SK),
        (format!("sk-eu-cp-{hel}"), SK),
        (format!("sk-cp-{caps}"), SK),
        (format!("sk-helicone-{under}"), SK),
        (format!("pk-helicone-{hel}"), HELICONE),
        (format!("pk-helicone-eu-rl-{hel}"), HELICONE),
        // Words with a digit after a bare `sk-`.
        (format!("sk-{}-2024", words(19)), SK),
        (format!("sk-blog-tutorial-{}", "2024-intro"), SK),
    ];
    for (key, kind) in &keys {
        assert_eq!(known(key), Some(*kind), "{key}");
    }
    // Near them, not keys: short after `sk-ant-` or `lf-`, the prefix
    // in prose, words or a placeholder after `lf-` with no digit,
    // Langfuse's public key, `pk-` with no `helicone-`, a group of 6 or
    // a part that is not Helicone's (and no digit), the placeholders of
    // Helicone's documentation, and words with no digit after a bare
    // `sk-`.
    for t in [
        format!("sk-ant-{}", words(19)),
        format!("sk-lf-{}", "secret1"),
        format!("sk-lf-{}", "NqVpZmt"),
        "sk-lf-prefixed".to_string(),
        "sk-lf-acme-production-secret".to_string(),
        "sk-lf-YOUR_SECRET_KEY".to_string(),
        "sk-lf-xxxxxxxxxxxx".to_string(),
        "sk-lf-XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX".to_string(),
        format!("pk-lf-{}", uuid(45)),
        format!("pk-{hel}"),
        format!("sk-{}", &hel[1..]),
        format!("sk-helicone-{}", &hel[1..]),
        format!("sk-blog-{hel}"),
        "sk-helicone-xxxxxxx-xxxxxxx-xxxxxxx-xxxxxxx".to_string(),
        "sk-helicone-rrrrrrr-xxxxxxx-vvvvvvv-wwwwwww".to_string(),
        "pk-helicone-xxxxxxx-xxxxxxx-xxxxxxx-xxxxxxx".to_string(),
    ] {
        assert_eq!(known(&t), None, "{t}");
    }
}

#[test]
fn a_name_after_sk_is_no_key() {
    // #483: `sk-` and 20 characters with a digit were taken for a key,
    // and the name of scikit-learn starts many a slug: alone or in a URL
    // (#280), none is one, whatever follows the name (the review of
    // 5c79a37), even in the shape of a Helicone key (that of 0e99d2e),
    // nor is the slug of a company of the SK group.
    let slug = "sk-learn-tutorial-2024-intro";
    let texts = [
        slug.to_string(),
        format!("veja {slug}."),
        format!("https://example.com/blog/{slug}"),
        format!("https://example.com/blog/{slug}/"),
        format!("[o artigo](https://example.com/blog/{slug}?utm_source=x#parte-2)"),
        format!("https://example.com/login?next=/{slug}&page=2"),
        format!("**{slug}**"),
        "https://example.com/sk-learn-0-24-2-release-highlights-for-2024".to_string(),
        // Capitals and digits in its words: still words.
        "https://example.com/wiki/sk-Learn-Python3-Tutorial-Part2-Intro".to_string(),
        "https://example.com/sk-learn-Python3Developers-guide-2024".to_string(),
        "https://example.com/sk-learn-RandomForestClassifier-API-v1-2".to_string(),
        "https://example.com/blog/sk-learn-rhythm-of-mysql-and-html5-in-2024".to_string(),
        "https://exemplo.com.br/sk-learn-aprendizado-de-maquina-em-2024".to_string(),
        // Whatever follows the name: two words, five consonants in a
        // row, digits between letters, a blog's id, a UUID.
        "https://example.com/sk-learn-introduction2024".to_string(),
        "https://example.com/sk-learn-strengths-and-weaknesses-2024".to_string(),
        "https://example.com/sk-learn-on-k8s-in-2024".to_string(),
        "https://medium.com/@autor/sk-learn-pipelines-explained-3f9a2c1b7e4d".to_string(),
        "https://example.com/sk-learn-6f1c2d3e-4b5a-6978-8a9b-0c1d2e3f4a5b".to_string(),
        // The SK group's companies, in any case.
        "https://example.com/news/sk-hynix-q3-2024-earnings-record-high".to_string(),
        "https://example.com/news/sk-Hynix-Q3-2024-Earnings-Record".to_string(),
        "https://example.com/news/sk-telecom-5g-network-in-2024".to_string(),
        "https://example.com/news/sk-innovation-battery-plant-2025".to_string(),
        // In the shape of Helicone's older keys, four groups of 7 after
        // a bare `sk-` (the review of 0e99d2e): with a digit or not, and
        // the name and `_` in the first group.
        "sk-telecom-network-upgrade-2024_q3".to_string(),
        "https://example.com/news/sk-telecom-network-upgrade-2024_q3".to_string(),
        "https://example.com/news/sk-Telecom-Network-Upgrade-Release".to_string(),
        "https://example.com/sk-learn_1-release-summary-2024_q3".to_string(),
        // Words joined by `_`.
        "sk-learn_tutorial_2024_intro_to_machine_learning_part_3".to_string(),
        // The formats written about.
        "the prefixes sk-proj- and sk-ant-api03- come before the body".to_string(),
    ];
    let taken: Vec<(&str, Vec<Secret>)> = texts
        .iter()
        .map(|t| (t.as_str(), scan(t)))
        .filter(|(_, found)| !found.is_empty())
        .collect();
    assert!(taken.is_empty(), "{taken:#?}");
    for text in &texts {
        assert!(refuse("the body", text).is_ok(), "{text}");
        assert!(matches!(mask(text), Cow::Borrowed(_)), "{text}");
    }
    // Next to a key, the slug stays and the key goes.
    let (key, what) = &sk_keys()[0];
    assert_eq!(
        mask(&format!(
            "https://example.com/blog/{slug} e OPENAI_API_KEY={key}"
        )),
        format!("https://example.com/blog/{slug} e OPENAI_API_KEY=[secret: {what}]")
    );
    // Any other slug after `sk-` is taken for a key: by its shape it
    // cannot be told from a random body of lower-case letters and
    // digits, nor from words an operator chose after a provider's mark.
    // So is a name with no `-` or `_` after it, or not right after
    // `sk-`.
    for (text, want) in [
        (
            "https://example.com/sk-ant-colony-optimization-2024-tutorial-part-1",
            ANTHROPIC,
        ),
        ("https://example.com/sk-proj-management-tips-for-2024", SK),
        ("https://example.com/sk-planner-tutorial-2024-intro", SK),
        ("https://example.com/sk-learner-tutorial-2024-intro", SK),
        ("https://example.com/sk-learn2024-tutorial-intro", SK),
        ("https://example.com/sk-my-learn-tutorial-2024", SK),
        // Helicone's groups, with no digit: after its name, or after a
        // name with no `-` or `_` after it.
        (
            "https://example.com/sk-helicone-telecom-network-upgrade-release",
            SK,
        ),
        ("https://example.com/sk-learnxy-network-upgrade-release", SK),
    ] {
        assert_eq!(kind(text), Some(want), "{text}");
    }
    // The slugs in Helicone's shape above are its shape indeed: only
    // the name keeps them from being a key.
    for tail in [
        "telecom-network-upgrade-2024_q3",
        "Telecom-Network-Upgrade-Release",
        "learn_1-release-summary-2024_q3",
    ] {
        assert!(helicone(tail) && starts_as_name(tail), "{tail}");
        assert_eq!(sk_key(tail), None, "{tail}");
    }
    assert!(starts_as_name("learn"));
    assert!(starts_as_name("LEARN_x"));
    assert!(!starts_as_name("lear"));
    assert!(!starts_as_name("learn.x"));
}

#[test]
fn what_reads_as_words() {
    // #483: what reads as a word (a placeholder after `sk-lf-`), and
    // what a random body gives.
    for w in [
        "learn",
        "Learn",
        "2024",
        "python3",
        "Part2",
        "API",
        "API2",
        "q3",
        "learnPython",
        "Python3Developers",
        "RandomForestClassifier",
        "api03",
        "v1",
        // Four consonants in a row, `y` as a vowel, a letter repeated.
        "html5",
        "rhythm",
        "mysql",
        "Postgresql",
        "xxxxxxxx",
        "XXXXXXXX",
    ] {
        assert!(word(w), "{w}");
    }
    for w in [
        "k8s",
        "3rd",
        "XGBoost",
        "To",
        "aB",
        "Ab7c",
        "x9fq",
        "3f9a2c1b7e4d",
        "T3BlbkFJ",
        "learnAPI",
        "A",
        // Five consonants in a row (the review of 4b38862), and words
        // that have them.
        "muspqcwgh8",
        "kvjnrytbzcw",
        "HTTPS",
        "lengths",
        "xxxxyxxxxz",
    ] {
        assert!(!word(w), "{w}");
    }
    // How many runs read as words, if all do.
    assert_eq!(word_runs("learn-tutorial_2024--intro"), Some(4));
    assert_eq!(word_runs("--"), Some(0));
    assert_eq!(word_runs("learn-kvjnrytbzcw"), None);
}

#[test]
fn gitlab_tokens_loose_in_a_sentence() {
    // #423: the dot of the routable format no longer hides it. Loose in
    // a sentence, with or without a full stop after it, the token is
    // found whole, as the classic one is.
    let gl = "[secret: a GitLab token]";
    for tok in [glpat(true), glpat(false)] {
        let cases = [
            (
                format!("o token {tok} vazou"),
                format!("o token {gl} vazou"),
            ),
            (
                format!("o token vazou: {tok}"),
                format!("o token vazou: {gl}"),
            ),
            (
                format!("o token vazou: {tok}."),
                format!("o token vazou: {gl}."),
            ),
            (
                format!("Use {tok}. Depois troque."),
                format!("Use {gl}. Depois troque."),
            ),
            (format!("(era {tok})."), format!("(era {gl}).")),
            (format!("o token **{tok}**."), format!("o token **{gl}**.")),
            // Assigned to a name, it keeps its kind.
            (
                format!("GITLAB_TOKEN={tok}."),
                format!("GITLAB_TOKEN={gl}."),
            ),
        ];
        for (text, want) in cases {
            assert_eq!(mask(&text), want, "{text}");
            assert!(scan(&mask(&text)).is_empty(), "{text}");
            let err = refuse("the body", &text).unwrap_err().to_string();
            assert!(err.contains("a GitLab token"), "{err}");
            assert!(!err.contains(&tok[6..]), "{err}");
        }
    }
    // The format written about is not a token.
    for text in [
        "o formato `glpat-….01…` tem um ponto",
        "o prefixo glpat-. e depois",
        r"a regra: glpat-[0-9a-zA-Z_-]{27,300}\.[0-9a-z]{2}[0-9a-z]{7}",
    ] {
        assert!(scan(text).is_empty(), "{text}: {:?}", scan(text));
    }
}

#[test]
fn private_key_blocks() {
    let pem = "before\n-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEAu1SU1LfVLPHCozMxH2Mo4lgOEePzNm0tRgeLezV6ffAt0gun\nVTLw7onLRnrq0/IzW7yWR7QkrmBL7jTKEn5u+qKhbwKfBstIs+bMY2Zkp18gnTxK\n-----END RSA PRIVATE KEY-----\nafter";
    let s = scan(pem);
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].kind, "a private key");
    assert_eq!(mask(pem), "before\n[secret: a private key]\nafter");
    // Talking about the format is not a key.
    assert!(scan("-----BEGIN ... PRIVATE KEY-----").is_empty());
    assert!(scan("-----BEGIN RSA PRIVATE KEY----- headers").is_empty());
}

#[test]
fn private_keys_with_written_line_breaks() {
    // #282: `\n` written, as in a service account's JSON or a `.env`.
    let pk = "[secret: a private key]";
    let json = |key: &str| {
        format!(
            r#"{{"type": "service_account", "private_key": "{key}\n", "client_email": "a@b.iam.gserviceaccount.com"}}"#
        )
    };
    let cases = [
        (json(&pem(r"\n")), json(pk)),
        // JSON may write `/` as `\/`.
        (json(&pem(r"\n").replace('/', r"\/")), json(pk)),
        // The mask takes the whole block, not only `-----BEGIN`.
        (
            format!(r#"PRIVATE_KEY="{}""#, pem(r"\n")),
            format!(r#"PRIVATE_KEY="{pk}""#),
        ),
        (
            format!("PRIVATE_KEY={}", pem(r"\n")),
            format!("PRIVATE_KEY={pk}"),
        ),
        (pem(r"\r\n"), pk.to_string()),
        // Real CRLF breaks, at the margin (#364).
        (
            format!("key:\r\n{}\r\nend", pem("\r\n")),
            format!("key:\r\n{pk}\r\nend"),
        ),
        // A JSON string inside another doubles the backslashes.
        (
            format!(r#""{{\"private_key\": \"{}\\n\"}}""#, pem(r"\\n")),
            format!(r#""{{\"private_key\": \"{pk}\\n\"}}""#),
        ),
        // Indented, as in YAML: the short last line goes with the rest.
        (
            format!("tls:\n  key: |\n    {}\n  cert: x", pem("\n    ")),
            format!("tls:\n  key: |\n    {pk}\n  cert: x"),
        ),
        (
            format!("key:\r\n\t{}", pem("\r\n\t")),
            format!("key:\r\n\t{pk}"),
        ),
    ];
    for (text, want) in cases {
        assert_eq!(mask(&text), want, "{text}");
        assert!(scan(&mask(&text)).is_empty(), "{text}");
        assert!(refuse("the body", &text).is_err(), "{text}");
    }
    // Talking about the format is not a key.
    for text in [
        r"-----BEGIN PRIVATE KEY-----\n...\n-----END PRIVATE KEY-----",
        r#""private_key": "-----BEGIN PRIVATE KEY-----\nMIIEvAIBADANSyntheticKey…""#,
        r#""private_key": "-----BEGIN PRIVATE KEY-----\nMIIEvAIBADANSyntheticKey\x""#,
        r"-----BEGIN PRIVATE KEY-----\nnot the key itself\n",
    ] {
        assert!(scan(text).is_empty(), "{text}: {:?}", scan(text));
    }
}

#[test]
fn legitimate_ids_are_not_secrets() {
    for text in [
        "commit 3dcd1e8a5b7c9d0e1f2a3b4c5d6e7f8091a2b3c4 on main",
        "sha256 9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08",
        "session 6f1c2d3e-4b5a-6978-8a9b-0c1d2e3f4a5b",
        "call toolu_01AbCdEfGhIjKlMnOpQrStUvWxYz0123456789",
        "crates/nomd-core/migrations/0017_agents.sql",
        "SessionStartHookAdditionalContextBudget",
        "https://github.com/owner/repo/pull/12",
        "ssh user@db-server",
        "sk-learn and sk-ant- are names",
        "JWT eyJ... and the sk- prefix",
    ] {
        assert!(scan(text).is_empty(), "{text}: {:?}", scan(text));
    }
}

/// Synthetic: 42 characters, upper, lower and digits, high entropy.
const RANDOM: &str = "Zx9Qm2Lp7Rt4Vb8Nc1Hy6Kd3Wf5Gs0Ja2Ue7Io4Pz";

#[test]
fn keys_inside_a_word() {
    // #280: after a name, in a URL, in markdown.
    let gh = "[secret: a GitHub token]";
    let rnd = "[secret: a long random-looking string]";
    let cases = [
        (
            format!("git clone https://{GH}@github.com/o/r.git"),
            format!("git clone https://{gh}@github.com/o/r.git"),
        ),
        (
            format!("https://{GH}:x-oauth-basic@github.com/o/r.git"),
            format!("https://{gh}:x-oauth-basic@github.com/o/r.git"),
        ),
        (
            "AWS_ACCESS_KEY_ID=AKIAIOSFODNN7EXAMPLE".to_string(),
            "AWS_ACCESS_KEY_ID=[secret: an AWS access key]".to_string(),
        ),
        (
            "STRIPE_KEY=sk_live_FAKE0000fake0000FAKE".to_string(),
            "STRIPE_KEY=[secret: a Stripe key]".to_string(),
        ),
        (format!("GitHub:{GH}."), format!("GitHub:{gh}.")),
        (
            format!("o token **{GH}** vale"),
            format!("o token **{gh}** vale"),
        ),
        (
            format!("https://example.com/hook?token={GH}&x=1"),
            format!("https://example.com/hook?token={gh}&x=1"),
        ),
        (format!("MY_KEY={GH}"), format!("MY_KEY={gh}")),
        (
            format!("https://{RANDOM}@host.example.com/"),
            format!("https://{rnd}@host.example.com/"),
        ),
        (
            format!("db.example.com:{RANDOM}"),
            format!("db.example.com:{rnd}"),
        ),
    ];
    for (text, want) in cases {
        assert_eq!(mask(&text), want, "{text}");
        assert!(scan(&mask(&text)).is_empty(), "{text}");
        assert!(refuse("the body", &text).is_err(), "{text}");
    }
}

#[test]
fn a_key_is_apart_from_what_delimits_it_and_from_accented_text() {
    // #364: each delimiter of a word, with letters of more than one
    // byte around it: the mask takes the key and nothing else.
    let gh = "[secret: a GitHub token]";
    for d in "\"'`()<>[]{},;| \t\n\r\u{a0}\u{3000}".chars() {
        let text = format!("não é{d}{GH}{d}ção");
        assert_eq!(mask(&text), format!("não é{d}{gh}{d}ção"), "{d:?}");
    }
    // A value with accents is whole, and so is the text around it.
    let a = "[secret: a password or token assigned to a name]";
    assert_eq!(
        mask("a conexão usa senha=coração22 até amanhã"),
        format!("a conexão usa senha={a} até amanhã")
    );
    assert_eq!(
        mask("vá em https://joão:coração22@bd.example.com/é"),
        "vá em https://joão:[secret: a password in a URL]@bd.example.com/é"
    );
}

#[test]
fn words_with_separators_are_not_keys() {
    // A Google Docs id looks random, but in its URL it is part of a path.
    let id = "1AbCdEfGhIjKlMnOpQrStUvWxYz0123456789_-AbCdE";
    assert!(random_looking(id));
    for text in [
        format!("planilha: https://docs.google.com/spreadsheets/d/{id}/edit?usp=sharing"),
        "crate::secrets::scan and nomd_core::store::Store".to_string(),
        "glob **/*.rs and src/**/mod.rs".to_string(),
        "npm i @types/node; mail dono@example.com".to_string(),
        "C:\\Users\\dono\\x at 12:34:56".to_string(),
        "the prefixes `KEY=ghp_`, **ghp_**, `sk_live_` and AKIA".to_string(),
        "https://github.com/owner/repo/blob/3dcd1e8a5b7c9d0e1f2a3b4c5d6e7f8091a2b3c4/src/lib.rs"
            .to_string(),
        "https://user@example.com:8080/path?q=1&page=2#top".to_string(),
    ] {
        assert!(scan(&text).is_empty(), "{text}: {:?}", scan(&text));
    }
}

#[test]
fn random_strings() {
    let s = "the value Zx9Qm2Lp7Rt4Vb8Nc1Hy6Kd3Wf5Gs0Ja2Ue7Io4Pz is long";
    assert_eq!(kind(s), Some("a long random-looking string"));
}

/// #825: the escapes of a break, a quote or a `/` written in two
/// characters, as JSON or a log pasted has them, also with their `\`
/// doubled (JSON inside JSON).
const WRITTEN: [&str; 12] = [
    r"\n", r"\r", r"\t", r#"\""#, r"\/", r"\r\n", r"\\n", r"\\r\\n", r"\\t", r#"\\\""#, r"\\/",
    r"\u0022",
];

#[test]
fn a_key_glued_to_a_written_escape_is_found() {
    // #825: before the key, after it and on both sides, the escape stays as
    // it was written and the mask takes the key alone.
    let classic = glpat(false);
    let routable = glpat(true);
    let jwt = format!(
        "eyJ{}.{}.{}",
        body(1, 20, B62),
        body(2, 20, B62),
        body(3, 40, B62)
    );
    let slack = format!("xoxb-{}", body(4, 24, B62));
    let mut keys = vec![
        (GH, "a GitHub token"),
        (classic.as_str(), "a GitLab token"),
        (routable.as_str(), "a GitLab token"),
        (jwt.as_str(), "a JWT"),
        (slack.as_str(), "a Slack token"),
        ("AKIAIOSFODNN7EXAMPLE", "an AWS access key"),
        ("npm_abcdefghijklmnopqrstuvwxyz0123456789", "an npm token"),
        (RANDOM, LONG_RANDOM),
    ];
    let sk = sk_keys();
    keys.extend(sk.iter().map(|(key, kind)| (key.as_str(), *kind)));
    for (key, kind) in keys {
        let m = format!("[secret: {kind}]");
        for e in WRITTEN {
            // A `\/` is a `/`, which base64 has: glued to other letters, the
            // word may be one key and is masked whole, as with a `/`.
            let (done, next) = if e.ends_with('/') {
                ("done:", " next")
            } else {
                ("done", "next")
            };
            for (before, after) in [
                ("", e.to_owned()),
                ("done", format!("{e}{next}")),
                ("", format!("{e}{e}")),
                ("", format!(".{e}{next}")),
            ] {
                let text = format!(r#"{{"stdout":"{before} {key}{after}"}}"#);
                let want = format!(r#"{{"stdout":"{before} {m}{after}"}}"#);
                assert_eq!(mask(&text), want, "{text}");
            }
            for after in ["", e, ".", " next"] {
                let text = format!(r#"{{"stdout":"{done}{e}{key}{after}"}}"#);
                let want = format!(r#"{{"stdout":"{done}{e}{m}{after}"}}"#);
                assert_eq!(mask(&text), want, "{text}");
                assert!(scan(&mask(&text)).is_empty(), "{text}");
                assert!(refuse("the body", &text).is_err(), "{text}");
            }
        }
    }
}

#[test]
fn written_escapes_around_keys_in_real_shapes() {
    let gh = "[secret: a GitHub token]";
    let rnd = "[secret: a long random-looking string]";
    // Base64 as PHP's `json_encode` writes it, each `/` as `\/`.
    let base64 = format!(r"{}\/{}\/{}", &RANDOM[..14], &RANDOM[14..28], &RANDOM[28..]);
    for (text, want) in [
        // Two keys on two lines.
        (format!(r"{GH}\n{GH}"), format!(r"{gh}\n{gh}")),
        // A URL with its slashes escaped.
        (
            format!(r"https:\/\/{GH}@github.com\/o\/r.git"),
            format!(r"https:\/\/{gh}@github.com\/o\/r.git"),
        ),
        // .NET writes a quote as `\u0022`, Go a `&` as `\u0026`.
        (
            format!(r"{{\u0022t\u0022:\u0022{GH}\u0022}}"),
            format!(r"{{\u0022t\u0022:\u0022{gh}\u0022}}"),
        ),
        (
            format!(r"/hook?t={GH}\u0026x=1"),
            format!(r"/hook?t={gh}\u0026x=1"),
        ),
        (
            format!(r"MY_KEY={RANDOM}\nOTHER=1"),
            format!(r"MY_KEY={rnd}\nOTHER=1"),
        ),
        (format!(r"done\n{base64}\n"), format!(r"done\n{rnd}\n")),
        (format!(r"done\/{GH}\/next"), rnd.to_owned()),
        (format!("done/{GH}/next"), rnd.to_owned()),
        // A log that ends a line in a path, then a key on the next one.
        (
            format!(r"C:\app\run.log\n{GH}\nok"),
            format!(r"C:\app\run.log\n{gh}\nok"),
        ),
        (
            format!(r"C:\app\run.log:\n{RANDOM}"),
            format!(r"C:\app\run.log:\n{rnd}"),
        ),
        // A name that ends in one letter is no drive.
        (format!(r"key_a:\n{RANDOM}\n"), format!(r"key_a:\n{rnd}\n")),
        // With letters of more than one byte around.
        (format!(r"não\n{GH}\té"), format!(r"não\n{gh}\té")),
    ] {
        assert_eq!(mask(&text), want, "{text}");
    }
}

#[test]
fn windows_paths_are_not_cut_into_keys() {
    // #825: `\n`, `\r`, `\t` and `\u` start the names of folders too.
    let id = "AbCdEfGhIjKlMnOpQrStUvWxYz0123456789AbCdEfGh";
    assert!(random_looking(id));
    for path in [
        r"C:\notas\token_de_acesso_2024.txt".to_owned(),
        r"C:\notas\tokens\renovar\notas.md".to_owned(),
        r"C:\new\temp".to_owned(),
        r"C:\new\temp\readme.txt".to_owned(),
        r"C:\Users\dono\nomd\target\release\nomd.exe".to_owned(),
        r"D:\repos\nomd\tests\up2date\u00e7\report.txt".to_owned(),
        r"\\server\new\temp\reports".to_owned(),
        // A folder whose name after its first letter reads as `sk-` and a
        // slug, or as a random string.
        r"C:\work\tsk-1234-implement-login-page\readme.md".to_owned(),
        r"..\work\nsk-bearings-2024-catalogue".to_owned(),
        // #873: with runs that are no words, and in a network path.
        r"C:\work\tsk-1234-k8s-deploy-login-v2\readme.md".to_owned(),
        r"C:\work\tsk-2024-fix-https-redirect-loop".to_owned(),
        r"\\nas\repos\tsk-1234-implement-login-page".to_owned(),
        format!(r"\\nas\repos\t{id}"),
        format!(r"file:///C:\new\t{id}"),
        format!(r"C:\new\t{id}=x"),
        format!(r"C:\cache\n{id}\index.json"),
        format!(r"C:\notes\t{id}"),
        format!(r"..\cache\r{id}\t{id}"),
        format!(r"file=C:\new\t{id}"),
        format!(r"C:\Temp\{id}\new"),
    ] {
        for text in [
            path.clone(),
            format!("open {path} now"),
            // As JSON writes the path.
            format!(r#"{{"file":"{}"}}"#, path.replace('\\', r"\\")),
        ] {
            assert!(scan(&text).is_empty(), "{text}: {:?}", scan(&text));
        }
    }
}

/// #924: a link in the query of another has its separators written by their
/// code, and so may JSON, a space, a line break or a `\` be.
#[test]
fn a_key_between_characters_written_by_their_code_is_found() {
    let (classic, routable) = (glpat(false), glpat(true));
    let jwt = format!(
        "eyJ{}.{}.{}",
        body(1, 20, B62),
        body(2, 20, B62),
        body(3, 40, B62)
    );
    let slack = format!("xoxb-{}", body(4, 24, B62));
    let npm = format!("npm_{}", body(5, 36, B62));
    let stripe = format!("rk_live_{}", body(6, 24, B62));
    let google = format!("AIza{}", body(7, 35, B62));
    let pypi = format!("pypi-{}", body(8, 60, B62));
    let sendgrid = format!("SG.{}.{}", body(9, 22, B62), body(10, 43, B62));
    let mut keys = vec![
        (GH, "a GitHub token"),
        (classic.as_str(), "a GitLab token"),
        (routable.as_str(), "a GitLab token"),
        (jwt.as_str(), "a JWT"),
        (slack.as_str(), "a Slack token"),
        ("AKIAIOSFODNN7EXAMPLE", "an AWS access key"),
        (npm.as_str(), "an npm token"),
        (stripe.as_str(), "a Stripe key"),
        (google.as_str(), "a Google API key"),
        (pypi.as_str(), "a PyPI token"),
        (sendgrid.as_str(), "a SendGrid key"),
    ];
    let sk = sk_keys();
    keys.extend(sk.iter().map(|(key, kind)| (key.as_str(), *kind)));
    // A code of each, in either case, and of the `%` of another code.
    let codes = [
        "%3D", "%3d", "%3A", "%2F", "%40", "%3F", "%26", "%23", "%20", "%22", "%0A", "%0D%0A",
        "%5C", "%C3%A9", "%253D", "%25253d", "%25",
    ];
    for (key, kind) in keys {
        let m = format!("[secret: {kind}]");
        for code in codes {
            for (before, after) in [
                (code.to_owned(), String::new()),
                (String::new(), code.to_owned()),
                (format!("x{code}"), format!("{code}next")),
                (format!("x{code}"), format!(".{code}next")),
                (format!("/cb?next=%2Fx%3Ft{code}"), "&b=1".to_owned()),
                (format!(r"C:\work{code}"), format!(r"{code}\src\x")),
                (r"done\n".to_owned(), format!("{code}next")),
            ] {
                let text = format!("open {before}{key}{after} now");
                let want = format!("open {before}{m}{after} now");
                assert_eq!(mask(&text), want, "{text}");
                assert!(scan(&want).is_empty(), "{want}");
                assert!(refuse("the body", &text).is_err(), "{text}");
            }
        }
    }
    // Nor does a key there hide one of another shape in the same word.
    let base64 = format!("{}={}", &RANDOM[..20], &RANDOM[20..]);
    assert_eq!(
        mask(&format!(r"{base64}\nx%3D{GH}")),
        format!(r"[secret: {LONG_RANDOM}]\nx%3D[secret: a GitHub token]")
    );
    // What has no known format is no key there (an id, a hash of a login),
    // and a code closes no Windows path.
    let id = "1AbCdEfGhIjKlMnOpQrStUvWxYz0123456789_-AbCdE";
    assert!(random_looking(id));
    for text in [
        format!("https://a.example/open?url=https%3A%2F%2Fdocs.example%2Fd%2F{id}%2Fedit"),
        format!("https://a.example/login?next=%2Fauth%3Fcode_challenge%3D{id}%26state%3Dx"),
        format!(r"C:\my%20files\t{id}"),
        r"C:\my%20files\tsk-1234-implement-login-page\readme.md".to_owned(),
        r"C:\work\tsk-1234-implement-login-page%20v2\readme.md".to_owned(),
        r"work\tsk-1234-implement-login-page%20v2\src\x".to_owned(),
        "https://a.example/?next=%2Fblog%2Fsk-learn-tutorial-2024-intro%2F".to_owned(),
        "%3Dghp_, 100%, %2, %zz, 5%é, LIKE '%ghp_%' and %25".to_owned(),
    ] {
        assert!(scan(&text).is_empty(), "{text}: {:?}", scan(&text));
    }
}

/// #915: a `\` that starts no escape was part of the name after it, and the
/// letter of one that seems to start an escape was not.
#[test]
fn a_key_in_a_windows_path_is_found() {
    let slack = format!("xoxb-{}", body(4, 24, B62));
    let npm = format!("npm_{}", body(5, 36, B62));
    let stripe = format!("rk_live_{}", body(6, 24, B62));
    let (classic, routable) = (glpat(false), glpat(true));
    let mut keys = vec![
        (GH, "a GitHub token"),
        (classic.as_str(), "a GitLab token"),
        (routable.as_str(), "a GitLab token"),
        (slack.as_str(), "a Slack token"),
        ("AKIAIOSFODNN7EXAMPLE", "an AWS access key"),
        (npm.as_str(), "an npm token"),
        (stripe.as_str(), "a Stripe key"),
    ];
    let sk = sk_keys();
    keys.extend(sk.iter().map(|(key, kind)| (key.as_str(), *kind)));
    for (key, kind) in keys {
        let m = format!("[secret: {kind}]");
        for (before, after) in [
            (r"C:\work\", r"\.nomd\state.db"),
            (r"C:\work\", r"\target\x"),
            (r"C:\work\", ""),
            (r"C:\work\", "."),
            (r"C:\", r"\x"),
            (r"\\nas\repos\", r"\x"),
            (r"..\work\", r"\x"),
            (r"C:\new\é\", r"\ç"),
            (r"DIR=C:\work\", r"\x"),
        ] {
            for (before, after) in [
                (before.to_owned(), after.to_owned()),
                // As JSON writes the path.
                (before.replace('\\', r"\\"), after.replace('\\', r"\\")),
            ] {
                let text = format!("open {before}{key}{after} now");
                let want = format!("open {before}{m}{after} now");
                assert_eq!(mask(&text), want, "{text}");
                assert!(scan(&want).is_empty(), "{want}");
                assert!(refuse("the body", &text).is_err(), "{text}");
            }
        }
    }
    // Names that only start as a key does.
    for text in [
        r"C:\work\ghp_notes\npm_modules\rk_live_x\readme.md",
        r"C:\work\npm_cache\sk-learn-tutorial-2024-intro\x",
        r"C:\Users\dono\task-1234-implement-login-page\x",
        r"\bghp_[A-Za-z0-9]{36}\b",
    ] {
        assert!(scan(text).is_empty(), "{text}: {:?}", scan(text));
    }
}

/// #915, its review: with the letter of an escape cut off, the rest of a
/// folder's name was read as a key when another folder came after it.
#[test]
fn a_folder_that_starts_with_the_letter_of_an_escape_is_no_key() {
    let slugs = [
        "sk-1234-implement-login-page",
        "sk-1234-k8s-deploy-login-v2",
        "sk-1234-fix-XGBoost-on-iOS17",
        "sk-0a1b2c3d-1a2b-4c3d-8e4f-0123456789ab",
        "xapp-storefront-admin",
        "sk_test_integration_suite_2024",
        "sk_live_migration_checklist",
    ];
    for slug in slugs {
        for letter in ["n", "r", "t"] {
            for before in [
                r"C:\work\",
                r"\\nas\repos\",
                r"..\work\",
                r"work\",
                r"repos\new\",
                r"DIR=work\",
                r"\",
            ] {
                for after in [r"\docs\x.md", r"\src", r"\.git\new"] {
                    let path = format!("{before}{letter}{slug}{after}");
                    for text in [
                        format!("open {path} now"),
                        format!(r#"{{"file":"{}"}}"#, path.replace('\\', r"\\")),
                    ] {
                        assert!(scan(&text).is_empty(), "{text}: {:?}", scan(&text));
                        assert!(refuse("the body", &text).is_ok(), "{text}");
                    }
                }
            }
        }
    }
    // A key there is still found, and so is one on a line of its own.
    let slack = format!("xapp-1-{}", body(4, 24, B62));
    let stripe = format!("sk_test_{}", body(6, 24, B62));
    let mut keys = vec![
        (GH, "a GitHub token"),
        (slack.as_str(), "a Slack token"),
        (stripe.as_str(), "a Stripe key"),
        ("AKIAIOSFODNN7EXAMPLE", "an AWS access key"),
        ("sk-1234-implement-login-page", "an API key (sk-)"),
    ];
    let sk = format!("sk-{}", body(7, 32, B62));
    let ant = format!("sk-ant-{}", body(8, 32, B62));
    keys.push((&sk, "an API key (sk-)"));
    keys.push((&ant, "an Anthropic API key"));
    for (key, kind) in keys {
        let slug = key.contains("login");
        for letter in ["n", "r", "t"] {
            for (before, after) in [
                ("done", ""),
                ("done", r"\nnext"),
                (r"work", r"\docs"),
                (r"C:\work", r"\docs"),
                (r"C:\app\run.log", r"\nok"),
            ] {
                if slug && before != "done" {
                    continue;
                }
                let text = format!(r"{before}\{letter}{key}{after}");
                let want = format!(r"{before}\{letter}[secret: {kind}]{after}");
                assert_eq!(mask(&text), want, "{text}");
            }
        }
    }
}

/// #915, its second review: a `\f` or `\b` of JSON after a key was read as one
/// more folder, and a key made of words as the name of the one before it.
#[test]
fn a_key_between_two_escapes_of_json_is_found() {
    let slack = format!("xapp-1-{}", body(4, 24, B62));
    let mut keys = vec![
        (GH.to_owned(), "a GitHub token"),
        (glpat(false), "a GitLab token"),
        (glpat(true), "a GitLab token"),
        (slack, "a Slack token"),
        ("AKIAIOSFODNN7EXAMPLE".to_owned(), "an AWS access key"),
        (format!("npm_{}", body(5, 36, B62)), "an npm token"),
        (format!("rk_live_{}", body(6, 24, B62)), "a Stripe key"),
    ];
    // Keys that read as words, as an operator may choose them.
    for (key, kind) in [
        ("sk-lf-local-dev-2024", "an API key (sk-)"),
        (
            "sk-lf-0a1b2c3d-1a2b-4c3d-8e4f-0123456789ab",
            "an API key (sk-)",
        ),
        ("sk-1234-implement-login-page", "an API key (sk-)"),
        (
            "sk-0a1b2c3d-1a2b-4c3d-8e4f-0123456789ab",
            "an API key (sk-)",
        ),
        ("sk-ant-local-development-key", "an Anthropic API key"),
        ("sk_test_integration_suite_2024", "a Stripe key"),
    ] {
        keys.push((key.to_owned(), kind));
    }
    keys.extend(sk_keys());
    for (key, kind) in &keys {
        for before in [r"\n", r"\r", r"\t", r"\r\n", r"\u000a", r"\u000c", r#"\""#] {
            for after in [
                r"\b", r"\f", r"\n", r"\r", r"\t", r"\/", r"\u000c", r"\u0008", r"\u0022", r#"\""#,
            ] {
                for next in ["", "next", "Page"] {
                    // The word may be one key with a `/`: masked whole.
                    if after == r"\/" && !next.is_empty() {
                        continue;
                    }
                    let text = format!(r#"{{"log":"done{before}{key}{after}{next}"}}"#);
                    // As a string inside another has it, too.
                    let nested = text.replace('\\', r"\\").replace('"', r#"\""#);
                    for text in [text, nested] {
                        let masked = mask(&text);
                        assert!(!masked.contains(key.as_str()), "{text}: {masked}");
                        assert!(masked.contains(kind), "{text}: {masked}");
                        assert!(refuse("the body", &text).is_err(), "{text}");
                    }
                }
            }
        }
    }
    // A Langfuse key is one in a folder too.
    let text = r"C:\work\tsk-lf-local-dev-2024\docs";
    assert_eq!(mask(text), r"C:\work\t[secret: an API key (sk-)]\docs");
    // Folders that start with those letters are still folders.
    for slug in ["sk-1234-implement-login-page", "xapp-storefront-admin"] {
        for after in [
            r"\backend",
            r"\bin\x",
            r"\frontend\src",
            r"\foo\src",
            r"\brief.md",
            r"\build.rs",
        ] {
            let path = format!(r"work\t{slug}{after}");
            for text in [path.clone(), path.replace('\\', r"\\")] {
                assert!(scan(&text).is_empty(), "{text}: {:?}", scan(&text));
            }
        }
    }
}

/// #915, its third review: in a path that starts at a drive or a server, a
/// file or folder with `b` or `f` was read as a `\b` or `\f` of JSON when its
/// name was not a common one or had a long extension.
#[test]
fn a_file_with_the_letter_of_b_or_f_goes_on_a_path() {
    let slugs = [
        "sk-1234-implement-login-page",
        "sk-1234-fix-XGBoost-on-iOS17",
        "sk-0a1b2c3d-1a2b-4c3d-8e4f-0123456789ab",
        "xapp-storefront-admin",
        "sk_test_integration_suite_2024",
    ];
    let with_extension = [
        r"\build.gradle",
        r"\build.gradle.kts",
        r"\foo.properties",
        r"\bar.csproj",
        r"\flow.ipynb",
    ];
    let bare = [r"\foo", r"\bar", r"\foo\bar", r"\b", r"\foo.code-workspace"];
    let check = |path: String| {
        for text in [path.clone(), path.replace('\\', r"\\")] {
            assert!(scan(&text).is_empty(), "{text}: {:?}", scan(&text));
            assert!(refuse("the body", &text).is_ok(), "{text}");
        }
    };
    for slug in slugs {
        for letter in ["n", "r", "t"] {
            for after in with_extension {
                check(format!(r"work\{letter}{slug}{after}"));
            }
            for before in [r"C:\work\", r"D:\", r"\\nas\repos\", r"..\work\"] {
                for after in with_extension.iter().chain(&bare) {
                    check(format!("{before}{letter}{slug}{after}"));
                }
            }
        }
    }
    // A key of random characters is found there, whatever comes after it.
    for (key, kind) in [
        (GH.to_owned(), "a GitHub token"),
        (format!("sk-{}", body(7, 32, B62)), "an API key (sk-)"),
    ] {
        for before in [r"C:\work\t", r"C:\app\run.log\n", r"work\t", r"done\n"] {
            for after in with_extension.iter().chain(&bare) {
                let text = format!("{before}{key}{after}");
                assert_eq!(mask(&text), format!("{before}[secret: {kind}]{after}"));
            }
        }
    }
}

#[test]
fn long_paths_with_an_id_are_not_keys() {
    // #825: with an id in it, a long path has the letters, the digits and the
    // entropy of a random string, next to a written escape or not (#871).
    let id = uuid(7);
    // Folders in a row too short to be told from pieces of a key.
    let short = "CLI/SDK/v2/arm/x86/bin/log/tmp/QA/js/Go/k8s/3f9c2b1";
    assert!(random_looking(short));
    for path in [
        format!("/srv/work/tools/cache/vendor/{short}/{id}/tasks"),
        format!("/srv/work/tools/cache/vendor/{id}/{short}"),
        // With less than four words.
        format!("/{short}/{id}/tasks"),
        format!("/srv/{id}/{short}"),
        format!("/c/Users/ana/src/GUI/x86/v2/{id}/QA/Go/tmp/k8s"),
        format!("/c/Users/dono/AppData/Local/Temp/claude/0ce94f057bdb7500/{id}/tasks"),
        format!("C:/Users/dono/AppData/Local/Claude-Data/side-session-notes/local_{id}"),
        format!("C--Users-dono-AppData-Local-Claude-Data-scratch-workspaces-{id}"),
        format!("/c/Users/dono/claude/projects/C--Users-dono-Documents-Work-Notes/{id}/tasks"),
        format!("/c/Users/dono/AppData/Local/Temp/a1/2026/12/27/3f9c2b1/{id}/src/bin/tasks"),
    ] {
        assert!(random_looking(path.trim_start_matches("C:/")), "{path}");
        for text in [
            path.clone(),
            format!("the output is in {path}."),
            format!(r#"cp "{path}" x"#),
            format!("DIR={path}"),
            format!("--dir={path}&b"),
            format!(r#"{{"command":"cp \"{path}\" x"}}"#),
            format!(r"done\n{path}\nnext"),
            format!(r"done\n{}\n", path.replace('/', r"\/")),
        ] {
            assert!(scan(&text).is_empty(), "{text}: {:?}", scan(&text));
        }
    }
    // A key with words before its random part is one, next to an escape or
    // not (#873).
    let rnd = "[secret: a long random-looking string]";
    let key = format!("prod_live_service_main_{RANDOM}");
    for (text, want) in [
        (format!(r"done\n{key}\n"), format!(r"done\n{rnd}\n")),
        (format!(r"KEY={key}\n"), format!(r"KEY={rnd}\n")),
        (
            format!(r#"https://h.example/cb?state={key}&x=\""#),
            format!(r#"https://h.example/cb?state={rnd}&x=\""#),
        ),
    ] {
        assert_eq!(mask(&text), want, "{text}");
    }
    // A key among the folders of a path is one, with a `/` in it too.
    let slashed = format!("{}/{}/{}", &RANDOM[..14], &RANDOM[14..28], &RANDOM[28..]);
    // Also when what is between two `/` of it could be a short id or word.
    let split = |middle: &str| format!("{}/{middle}/{}", &RANDOM[..20], &RANDOM[20..]);
    let ends = format!("3f/{}/a7c", &RANDOM[..36]);
    // Or when its longest piece has 8 characters.
    let eights: Vec<&str> = (0..5).map(|i| &RANDOM[i * 8..(i + 1) * 8]).collect();
    let mut keys = vec![RANDOM.to_string(), slashed, ends, eights.join("/")];
    keys.extend(
        [
            "", "7", "3f", "a7c", "beef", "CAFE99", "0a1b2c3", "xy", "Qk",
        ]
        .map(split),
    );
    for key in &keys {
        for path in [
            format!("/srv/hooks/live/service/incoming/{key}"),
            format!("/srv/hooks/live/service/incoming/{key}/tasks"),
            format!("{key}/hooks/live/service/incoming"),
            // With less than four words.
            format!("/srv/x86/v2/{key}"),
            format!("/c/QA/{key}/bin/{}", uuid(7)),
        ] {
            for text in [path.clone(), format!("DIR={path}"), format!(r"a\n{path}\n")] {
                assert_eq!(kind(&text), Some(LONG_RANDOM), "{text}");
            }
        }
    }
}

#[test]
fn short_paths_around_a_whole_id_are_not_keys() {
    // #871: three `/` with the first one, which is cut before the path is read.
    let id = uuid(818); // With digits enough for the entropy of a key.
    let hex = id.replace('-', "");
    for path in [
        format!("/SDK/{id}/MyApp"),
        format!("/SDK/{hex}/MyTool"),
        format!("/{id}/SDK/MyApp"),
        format!("/SDK/MyApp/{id}"),
        format!("SDK/{id}/MyApp"),
        format!("/SDK/{id}/MyApp/"),
    ] {
        assert!(random_looking(path.trim_matches('/')), "{path}");
        for text in [
            path.clone(),
            format!("the output is in {path}."),
            format!("DIR={path}"),
            format!(r#"{{"command":"cp \"{path}\" x"}}"#),
            format!(r"done\n{path}\nnext"),
            format!(r"done\n{}\n", path.replace('/', r"\/")),
        ] {
            assert!(scan(&text).is_empty(), "{text}: {:?}", scan(&text));
        }
    }
    // A key next to the id is one, and so is one cut by two `/`, with a short
    // id in the middle or not.
    for text in [
        format!("/SDK/{id}/{RANDOM}"),
        format!("/{RANDOM}/{id}/MyApp"),
        format!("/SDK/{id}/{}", &RANDOM[..12]),
        format!("{}/3f9c2b1/{}", &RANDOM[..20], &RANDOM[20..]),
        format!("/{}/{}/{}", &RANDOM[..7], &RANDOM[7..35], &RANDOM[35..]),
    ] {
        assert_eq!(kind(&text), Some(LONG_RANDOM), "{text}");
    }
}

#[test]
fn base64_with_an_equals_sign_between_escapes_is_found() {
    // #873: neither side is long enough alone.
    let rnd = "[secret: a long random-looking string]";
    let key = format!("{}={}", &RANDOM[..25], &RANDOM[17..]);
    for (text, want) in [
        (key.clone(), rnd.to_owned()),
        (format!(r"done\n{key}"), format!(r"done\n{rnd}")),
        (format!(r"{key}\r\nnext"), format!(r"{rnd}\r\nnext")),
        (
            format!(r#"{{"a":"{key}\""}}"#),
            format!(r#"{{"a":"{rnd}\""}}"#),
        ),
    ] {
        assert_eq!(mask(&text), want, "{text}");
    }
}

#[test]
fn passwords_in_urls_next_to_written_escapes() {
    // #872: the slashes written `\/`, as PHP writes them, and a URL on a line
    // after another.
    let pw = "[secret: a password in a URL]";
    for (text, want) in [
        (
            r"https:\/\/bob:hunter22@db.example.com\/x".to_owned(),
            format!(r"https:\/\/bob:{pw}@db.example.com\/x"),
        ),
        (
            r"postgres:\\/\\/bob:hunter22@db".to_owned(),
            format!(r"postgres:\\/\\/bob:{pw}@db"),
        ),
        (
            r"https://a.example/x\nhttps://bob:hunter22@b.example/\n".to_owned(),
            format!(r"https://a.example/x\nhttps://bob:{pw}@b.example/\n"),
        ),
        (
            r"https://a:hunter21@a.example\nhttps://bob:hunter22@b.example".to_owned(),
            format!(r"https://a:{pw}@a.example\nhttps://bob:{pw}@b.example"),
        ),
        // After a URL with no password, whichever way each is written.
        (
            r"s#https:\/\/a.example#https://bob:hunter22@a.example#g".to_owned(),
            format!(r"s#https:\/\/a.example#https://bob:{pw}@a.example#g"),
        ),
        (
            r"s/https:\/\/a.example/https:\/\/bob:hunter22@a.example/g".to_owned(),
            format!(r"s/https:\/\/a.example/https:\/\/bob:{pw}@a.example/g"),
        ),
        (
            r"https:\/\/a.example\/login?next=https://bob:hunter22@b.example\/x".to_owned(),
            format!(r"https:\/\/a.example\/login?next=https://bob:{pw}@b.example\/x"),
        ),
        (
            "https://a.example/login?next=https://bob:hunter22@b.example/x".to_owned(),
            format!("https://a.example/login?next=https://bob:{pw}@b.example/x"),
        ),
        // After the address of a download mirror, with a password or not (#827).
        (
            "git clone https://proxy.example/https://bob:hunter22@b.example/o/r.git".to_owned(),
            format!("git clone https://proxy.example/https://bob:{pw}@b.example/o/r.git"),
        ),
        (
            "https://a:hunter21@proxy.example/https://bob:hunter22@b.example/x".to_owned(),
            format!("https://a:{pw}@proxy.example/https://bob:{pw}@b.example/x"),
        ),
        // One with an escape in it is whole, as it was.
        (
            r"https://bob:hun\nter22@b.example".to_owned(),
            format!("https://bob:{pw}@b.example"),
        ),
    ] {
        assert_eq!(mask(&text), want, "{text}");
    }
    for text in [
        r"https:\/\/db.example.com:5432\/x",
        r"https:\/\/bob:password@localhost\/x",
        r"C:\/x:y@z",
        r"https:\/\/a.example?next=https://b.example:80/x@y",
    ] {
        assert!(scan(text).is_empty(), "{text}: {:?}", scan(text));
    }
}

/// #877: a quote written by its code in the password of a URL, or in its user,
/// does not end the URL.
#[test]
fn passwords_in_urls_with_a_quote_written_by_its_code() {
    let pw = "[secret: a password in a URL]";
    let a = "[secret: a password or token assigned to a name]";
    for (text, want) in [
        (
            r"https://bob:hunter\u002722@db.example/x".to_owned(),
            format!("https://bob:{pw}@db.example/x"),
        ),
        (
            r"https://bob:\u0022hunter22\u0022@db.example".to_owned(),
            format!("https://bob:{pw}@db.example"),
        ),
        (
            r"https:\/\/bob:hunter\\u002722@db.example\/x".to_owned(),
            format!(r"https:\/\/bob:{pw}@db.example\/x"),
        ),
        (
            r"https://o\u0027hara:hunter22@db.example".to_owned(),
            format!(r"https://o\u0027hara:{pw}@db.example"),
        ),
        // An `@` before the quote too: up to the last one.
        (
            r"https://bob:hunter@22\u0027x@db.example".to_owned(),
            format!("https://bob:{pw}@db.example"),
        ),
        // In a string whose quotes are written so too.
        (
            r"{\u0022url\u0022:\u0022https://bob:hunter\u002722@db.example\u0022}".to_owned(),
            format!(r"{{\u0022url\u0022:\u0022https://bob:{pw}@db.example\u0022}}"),
        ),
        // After another secret and characters of many bytes.
        (
            r"{\u0022token\u0022:\u0022riverstone\u0022} é https://bob:hunter\u002722@db.example."
                .to_owned(),
            format!(r"{{\u0022token\u0022:\u0022{a}\u0022}} é https://bob:{pw}@db.example."),
        ),
    ] {
        assert_eq!(mask(&text), want, "{text}");
        assert!(scan(&want).is_empty(), "{want}: {:?}", scan(&want));
        assert!(refuse("the body", &text).is_err(), "{text}");
    }
    // The value of a name, cut at the quote, goes on to the end of the
    // password; and a pair inside the password goes on to the end of the word.
    for text in [
        r"token=https://bob:hunter\u002722stone@db.example",
        r"https://bob:hunter\u0027token=river22stone@db.example",
    ] {
        let masked = mask(text);
        assert!(
            !masked.contains("hunter") && !masked.contains("22stone"),
            "{masked}"
        );
        assert_eq!(scan(text).len(), 1, "{text}: {:?}", scan(text));
    }
    for text in [
        r"{\u0022url\u0022:\u0022https://db.example:8080\u0022,\u0022to\u0022:\u0022a@b.example\u0022}",
        r"\u0022http://localhost:3000\u0022:\u0022a@b.example\u0022",
        r"\u0022https://bob:password@localhost\u0022",
    ] {
        assert!(scan(text).is_empty(), "{text}: {:?}", scan(text));
    }
}

/// #877: the quotes, written by their code, of a URL with no password end it:
/// the email after them is not its host.
#[test]
fn a_url_between_quotes_written_by_their_code_ends_at_them() {
    for text in [
        r"{\u0022http://db.example:8080\u0022:\u0022bob@b.example\u0022}",
        r"{\u0027http://db.example:8080\u0027:\u0027bob@b.example\u0027}",
        r"{\u0022a\u0022:1,\u0022http://db.example:8080\u0022:\u0022bob@b.example\u0022}",
        r"{\u0022http:\/\/db.example:8080\u0022:\u0022bob@b.example\u0022}",
        r"{\\u0022http://db.example:8080\\u0022:\\u0022bob@b.example\\u0022}",
        r"{\\\u0022http://db.example:8080\\\u0022:\\\u0022bob@b.example\\\u0022}",
        // No port.
        r"{\u0022https://db.example\u0022:\u0022bob@b.example\u0022}",
        // A line break or a tab beside the `:`.
        r"{\u0022http://db.example:8080\u0022:\n\t\u0022bob@b.example\u0022}",
        r"{\u0022http://db.example:8080\u0022\u000D\u000a:\u0009\u0022bob@b.example\u0022}",
        // On the next line, and in a tag.
        r"\u0022http://db.example:8080\u0022\nbob@b.example",
        r"\u003Ca href=\u0022http://db.example:8080\u0022\u003Ebob@b.example\u003C/a\u003E",
    ] {
        assert!(scan(text).is_empty(), "{text}: {:?}", scan(text));
        assert!(refuse("the body", text).is_ok(), "{text}");
        assert_eq!(mask(text), text);
    }
    let pw = "[secret: a password in a URL]";
    for (text, want) in [
        // The quote is part of the password: another one, or not at its end.
        (
            r"\u0022https://bob:2024\u0027:\u0027x@db.example\u0022",
            format!(r"\u0022https://bob:{pw}@db.example\u0022"),
        ),
        (
            r"\u0027https://bob:2024\u0027x@db.example\u0027",
            format!(r"\u0027https://bob:{pw}@db.example\u0027"),
        ),
        (
            r"\u0027https://bob:hunter\u002722@db.example\u0027",
            format!(r"\u0027https://bob:{pw}@db.example\u0027"),
        ),
        (
            r"\u0022https://bob:hunter\\\u002222@db.example\u0022",
            format!(r"\u0022https://bob:{pw}@db.example\u0022"),
        ),
        // No quote before the URL, or more than a port before the next.
        (
            r"https://bob:2024\u0027:\u0027x@db.example",
            format!("https://bob:{pw}@db.example"),
        ),
        (
            r"\u0027https://bob:hunter22\u0027:\u0027x@db.example\u0027",
            format!(r"\u0027https://bob:{pw}@db.example\u0027"),
        ),
        // No host: the user is empty and the password starts with digits.
        (
            r"\u0022redis://:2024\u0022\u003Eriver@cache.example\u0022",
            format!(r"\u0022redis://:{pw}@cache.example\u0022"),
        ),
        (
            r"\u0027redis://:2024\u0027:\u0027river@cache.example\u0027",
            format!(r"\u0027redis://:{pw}@cache.example\u0027"),
        ),
        (
            r"\u0022redis:\/\/-:2024\u0022\nriver@cache.example\u0022",
            format!(r"\u0022redis:\/\/-:{pw}@cache.example\u0022"),
        ),
        // The value of such a key is still read.
        (
            r"{\u0022http://db.example:8080\u0022:\u0022https://bob:hunter\u002722@db.example\u0022}",
            format!(
                r"{{\u0022http://db.example:8080\u0022:\u0022https://bob:{pw}@db.example\u0022}}"
            ),
        ),
    ] {
        assert_eq!(mask(text), want, "{text}");
        assert!(refuse("the body", text).is_err(), "{text}");
    }
}

#[test]
fn a_port_or_a_mailto_before_an_email_is_no_password_in_a_url() {
    // #875: with no `/` after the host, what comes next is read with it.
    for text in [
        "http://localhost:3000&login_hint=bob@x.example",
        "https://login.example/auth?redirect_uri=http://localhost:3000&login_hint=bob@x.example",
        "http://localhost:3000?a=1&email=bob@x.example",
        "http://127.0.0.1:8080#email=bob@x.example",
        "http://LOCALHOST:3000&login_hint=bob@x.example",
        "http://localhost:3000&amp;login_hint=bob@x.example",
        r"http://localhost:3000\u0026login_hint=bob@x.example",
        r"http://localhost:3000\n@scope/pkg",
        r"http:\/\/localhost:3000\r\nbob@x.example",
        "https://a.example&to=mailto:bob@x.example",
        "https://a.example/share?u=https://b.example&to=mailto:bob@x.example",
        "http://localhost:3000&to=mailto:bob@x.example",
        r"https://a.example\nmailto:bob@x.example",
        "https://a.example&to=MAILTO:bob@x.example",
        "https://a.example&to=Mailto:bob@x.example",
        r"https://a.example\nMAILTO:bob@x.example",
    ] {
        assert!(scan(text).is_empty(), "{text}: {:?}", scan(text));
    }
    // What only looks like it is still a password.
    let pw = "[secret: a password in a URL]";
    for (user, pass) in [
        ("bob", "2024#abc"),
        ("bob", "12&34xyz"),
        ("bob", "3000?hunter"),
        ("bob", r"12\xyz99"),
        ("bob", "73519"),
        ("bob", "99999&a=b"),
        ("bob", "hunter22&a=b"),
        ("", "3000&a=b"),
        ("app_user", "3000&a=b"),
        ("bob", "2024&k=v"),
        ("bob", "2024?k=v"),
        ("bob", "2024#k=v"),
        ("bob", "2024&login_hint=v"),
        ("bob", r"2024\nxyz"),
        ("bob.smith", "2024&k=v"),
        ("svc-app", "2024&k=v"),
        ("10.0.0", "2024&k=v"),
        ("mailto", "hunter22"),
        ("svc-mailto", "hunter22"),
        ("MAILTO", "hunter22"),
        ("svc-MAILTO", "hunter22"),
        // The sixth byte from the end is inside a character.
        ("éailto", "hunter22"),
    ] {
        assert_eq!(
            mask(&format!("redis://{user}:{pass}@db.example")),
            format!("redis://{user}:{pw}@db.example"),
            "{user}:{pass}"
        );
    }
    // Nor does the port of one URL hide the password of the next.
    assert_eq!(
        mask("http://localhost:3000&next=https://bob:hunter22@b.example/x"),
        format!("http://localhost:3000&next=https://bob:{pw}@b.example/x")
    );
}

/// #827: the `:` and the `@` of a query right after the host are no password,
/// in the first URL of a word or in the next; a password beside it still is.
#[test]
fn a_query_right_after_the_host_is_no_password() {
    for text in [
        "https://b.example?at=10:30&email=bob@c.example",
        "https://proxy.example/https://b.example?at=10:30&email=bob@c.example",
        "https://a.example/login?next=https://b.example?ref=x:y@z",
        "https://proxy.example/https://b.example#at=10:30&email=bob@c.example",
        r"https:\/\/proxy.example\/https:\/\/b.example?at=10:30&email=bob@c.example",
        // A name with characters written by their code.
        "https://b.example?at%5B%5D=10:30&email=bob@c.example",
        "https://b.example#%5bat%5d=10:30&email=bob@c.example",
        "https://proxy.example/https://b.example?in%C3%ADcio=10:30&email=bob@c.example",
        "http://localhost:3000?to%5B%5D=bob@c.example",
    ] {
        assert!(scan(text).is_empty(), "{text}: {:?}", scan(text));
    }
    let pw = "[secret: a password in a URL]";
    for (before, after) in [
        ("https://proxy.example/https://bob:", "@b.example?at=10:30"),
        ("https://a.example?next=https://bob:", "@b.example/x"),
        ("https://b.example?at=10:30&next=https://bob:", "@c.example"),
        // With no `name=`, it may be a user.
        ("redis://bob?x:", "@db.example"),
        ("redis://bob#1:", "@db.example"),
        ("redis://bob?x%5B%5D:", "@db.example"),
        // Nor with a `%` that writes no character.
        ("redis://bob?x%=:", "@db.example"),
        ("redis://bob?x%5=:", "@db.example"),
        ("redis://bob?x%zz=:", "@db.example"),
        // Beside a name written so, and in a user written so.
        (
            "https://b.example?at%5B%5D=10:30&next=https://bob:",
            "@c.example",
        ),
        ("https://bob:", "@b.example?at%5B%5D=10:30"),
        ("https://bob%5B%5D=:", "@b.example"),
    ] {
        assert_eq!(
            mask(&format!("{before}hunter22{after}")),
            format!("{before}{pw}{after}")
        );
    }
}

/// #825: a word of many escapes, of many `\` or of many codes of a URL
/// (#924) is read once.
#[test]
fn many_written_escapes_take_linear_time() {
    for unit in [
        r"\n",
        r"ab\n",
        r"k=a\n",
        r"C:\n",
        r"\\nas\n",
        r":\/",
        r"https:\/\/a\n",
        "x://a:",
        "x://a:1&b=",
        "x://a=mailto:",
        "x://a?b=c:",
        "x://a?b%5B%5D=c:",
        "x://a?%5B",
        r"\r\n",
        r"C:\new\x",
        r"\\\\",
        r"\/",
        r"\u0022a",
        "%",
        "%25",
        "%3D",
        "%3Dsk-",
        r"%5C\",
        r"C:\n%20a",
    ] {
        assert_linear(unit, 40_000, |times| {
            let text = unit.repeat(times);
            let (found, took) = timed(|| scan(&text));
            assert!(found.is_empty(), "{unit:?}");
            took
        });
    }
}

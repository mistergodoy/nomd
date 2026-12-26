//! How a file is split into the parts an agent reads, and its skim: never in
//! the middle of a sentence, of a character or of a code fence.

use super::*;

#[test]
fn parts_join_back_to_the_file_and_never_cut_a_sentence() {
    let doc = document();
    let parts = split_parts(&doc, 1500);
    assert!(parts.len() > 5, "{}", parts.len());
    let joined: String = parts.iter().map(|p| p.text.as_str()).collect();
    assert_eq!(joined, doc);
    // Every sentence whole in one part.
    for n in 1..=288 {
        let s = format!("Sentence {n} says something about the parser and the queue.");
        assert!(
            parts.iter().any(|p| p.text.contains(&s)),
            "sentence {n} was cut"
        );
    }
    for p in &parts {
        // The code block whole, and no part ends on a heading.
        assert_eq!(p.text.matches("```").count() % 2, 0, "{}", p.text);
        let last = p.text.trim_end().lines().last().unwrap();
        assert!(!last.starts_with('#'), "ends on a heading: {last}");
        assert!(p.text.chars().count() <= 1500 + 200, "{}", p.text.len());
    }
    // Line numbers follow each other, and the headings in force are said.
    for w in parts.windows(2) {
        assert!(w[1].first_line > w[0].last_line);
    }
    assert!(
        parts
            .iter()
            .skip(1)
            .any(|p| p.under.first().is_some_and(|h| h == "# Project notes"))
    );
}

#[test]
fn an_oversized_paragraph_breaks_after_a_sentence_and_a_long_sentence_stays_whole() {
    let mut para = String::new();
    for n in 1..=40 {
        para.push_str(&format!(
            "This is sentence number {n} of one long paragraph. "
        ));
    }
    let long = format!("{} end.", "word ".repeat(150));
    para.push_str(&long);
    para.push('\n');
    let parts = split_parts(&para, 300);
    assert!(parts.len() > 3);
    assert_eq!(
        parts.iter().map(|p| p.text.as_str()).collect::<String>(),
        para
    );
    for p in &parts[..parts.len() - 1] {
        assert!(
            p.text.trim_end().ends_with('.'),
            "cut mid-sentence: {:?}",
            p.text
        );
    }
    assert!(
        parts.iter().any(|p| p.text.contains(long.trim())),
        "the long sentence whole"
    );
    // A file shorter than a part is one part.
    assert_eq!(split_parts("# T\n\nshort.\n", PART_CHARS).len(), 1);
}

/// A block far past the limit with no sentence end is cut just past a
/// space, and that space may take more than one byte: a wide table with
/// NBSP in the numbers, Chinese or Japanese text with U+3000 (#272). With
/// no space at all, the cut falls between characters.
#[test]
fn a_hard_cut_keeps_a_multibyte_space_and_character_whole() {
    for space in ['\u{a0}', '\u{202f}', '\u{3000}'] {
        let words: String = (0..4000).map(|n| format!("palavra{n}{space}")).collect();
        let cjk = format!("これは長い段落です{space}").repeat(3000);
        for text in [words, cjk] {
            for max in [300, 1500, PART_CHARS] {
                let parts = split_parts(&text, max);
                assert!(parts.len() > 1, "{space:?} {max}");
                let joined: String = parts.iter().map(|p| p.text.as_str()).collect();
                assert_eq!(joined, text, "{space:?} {max}");
                for p in &parts[..parts.len() - 1] {
                    assert!(p.text.ends_with(space), "{space:?} {max}: {:?}", p.text);
                    assert!(p.text.chars().count() <= max, "{space:?} {max}");
                }
            }
        }
    }
    let unspaced = "漢字".repeat(15_000);
    let parts = split_parts(&unspaced, 1500);
    assert_eq!(
        parts.iter().map(|p| p.text.as_str()).collect::<String>(),
        unspaced
    );
    let (last, cut) = parts.split_last().unwrap();
    assert!(cut.iter().all(|p| p.text.chars().count() == 1500));
    assert!(last.text.chars().count() <= 1500 * 4);
}

/// #357: a sentence may end in `…` and be followed by a space of more
/// than one byte. The cut falls past both, whole, never inside a
/// character (#470).
#[test]
fn a_sentence_cut_keeps_a_multibyte_stop_and_the_space_after_it_whole() {
    for stop in ['…', '.', '!', '?'] {
        for space in [" ", "\u{a0}", "\u{202f}", "\u{3000}", "\u{a0}\u{3000} "] {
            let text: String = (1..=200)
                .map(|n| format!("A {n}ª ação não terminou{stop}{space}"))
                .collect();
            let parts = split_parts(&text, 300);
            assert!(parts.len() > 10, "{stop:?} {space:?}: {}", parts.len());
            let joined: String = parts.iter().map(|p| p.text.as_str()).collect();
            assert_eq!(joined, text, "{stop:?} {space:?}");
            for p in &parts {
                assert!(
                    p.text.starts_with("A ") && p.text.ends_with(&format!("{stop}{space}")),
                    "{stop:?} {space:?}: {:?}",
                    p.text
                );
                assert!(p.text.chars().count() <= 300, "{stop:?} {space:?}");
            }
        }
    }
}

/// #357: a file with CRLF is split where the same file with LF is, with
/// the same lines and headings, and keeps its line breaks.
#[test]
fn a_file_with_crlf_is_split_as_the_same_one_with_lf() {
    // Each section is under a part, so the one character more per line
    // moves no cut: the parts close at the sections.
    let lf: String = (1..=8)
        .map(|n| {
            format!(
                "## Seção {n}\n\n{}\n\n- um\n- dois\n\n```sh\n# não é título\n\nls\n```\n\n",
                "Uma frase da seção. ".repeat(40).trim_end()
            )
        })
        .collect();
    let crlf = lf.replace('\n', "\r\n");
    let (a, b) = (split_parts(&lf, 1000), split_parts(&crlf, 1000));
    assert_eq!((a.len(), b.len()), (8, 8));
    for (a, b) in a.iter().zip(&b) {
        assert_eq!(a.text.replace('\n', "\r\n"), b.text);
        assert_eq!(
            (a.first_line, a.last_line, &a.under),
            (b.first_line, b.last_line, &b.under)
        );
    }
}

/// A long paragraph in Japanese, then one in Chinese: numbered sentences
/// that end in `。`, `！？`, `？` or `！` with no space after them, some
/// closing a quote or a bracket, one in five followed by U+3000.
fn cjk_paragraphs() -> [(&'static str, Vec<String>); 2] {
    let japanese = (1..=600)
        .map(|k| match k % 5 {
            0 => format!("「第{k}番目の文は引用で、かぎかっこを閉じます。」"),
            1 => format!("これは第{k}番目の文で、長い段落の途中にあります。"),
            2 => format!("本当に第{k}番目まで続くのですか！？"),
            3 => format!("値は３．１４で、版はｖ１．２です（第{k}番目の注記。）"),
            _ => format!("第{k}番目の文は全角スペースで終わります。\u{3000}"),
        })
        .collect();
    let chinese = (1..=1000)
        .map(|k| match k % 5 {
            0 => format!("他说：“第{k}句是一段引用。”"),
            1 => format!("这是第{k}句话，它在一个很长的段落里。"),
            2 => format!("真的有第{k}句吗？"),
            3 => format!("太好了，第{k}句写完了！"),
            _ => format!("（第{k}句是括号里的说明。）"),
        })
        .collect();
    [("# 設計メモ\n\n", japanese), ("# 设计笔记\n\n", chinese)]
}

/// #471: Chinese and Japanese end a sentence with no space after it. A
/// paragraph in them longer than a part breaks after a `。` (with the
/// stop, quote or bracket that closes with it), into parts as full as in
/// any other language, not one sentence the whole paragraph long: kept
/// whole up to four parts, then cut anywhere. A `．` between digits or
/// Latin letters is no stop.
#[test]
fn chinese_and_japanese_paragraphs_break_after_a_stop_with_no_space() {
    for (heading, sentences) in cjk_paragraphs() {
        let para: String = sentences.concat();
        let text = format!("{heading}{para}\n");
        assert!(para.chars().count() > 2 * PART_CHARS, "{heading}");
        let title = heading.trim_end();
        for max in [1500, PART_CHARS] {
            let parts = split_parts(&text, max);
            assert!(parts.len() > 2, "{heading} {max}: {}", parts.len());
            let joined: String = parts.iter().map(|p| p.text.as_str()).collect();
            assert_eq!(joined, text, "{heading} {max}");
            for (n, p) in parts.iter().enumerate() {
                let body = p.text.strip_prefix(heading).unwrap_or(&p.text);
                let size = body.chars().count();
                assert!(size <= max, "{heading} {max}: part {n} of {size}");
                let first = body.chars().next().unwrap();
                assert!(
                    !"。！？．」』）”".contains(first),
                    "{heading} {max}: part {n} starts with {first:?}"
                );
                if n + 1 < parts.len() {
                    assert!(
                        sentences.iter().any(|s| p.text.ends_with(s.as_str())),
                        "{heading} {max}: part {n} ends mid-sentence: {:?}",
                        p.text.chars().rev().take(20).collect::<String>()
                    );
                    assert!(size > max - 100, "{heading} {max}: part {n} of {size}");
                }
                if n > 0 {
                    assert_eq!(p.under, [title], "{heading} {max}");
                }
            }
            for s in &sentences {
                assert!(
                    parts.iter().any(|p| p.text.contains(s.as_str())),
                    "{heading} {max}: {s} was cut"
                );
            }
        }
    }

    // Where each cut falls, in short paragraphs: past the quote or the
    // bracket a stop closes (the halfwidth `｣` after the halfwidth `｡`,
    // an ASCII `)` after a wide stop), past `！？` together; not at a
    // decimal point, a version's dot or an abbreviation's, before a digit
    // or a Latin letter (half or full width), which a stop at the end of a
    // sentence is. A `．` taken with the stop before it is checked the
    // same way: the one before `５` stays with it. An ASCII stop needs the
    // space right after it: `.)` and a space is no cut (one cut less,
    // never one inside a sentence). With parts of 3 characters, each
    // sentence is under 12: past four times a part, a cut falls anywhere.
    let cases: [(&str, &[&str]); 7] = [
        (
            "「はい。」と言った。（注。）次！？終わり。",
            &["「はい。」", "と言った。", "（注。）", "次！？", "終わり。"],
        ),
        ("他说：“好。”然后走了。", &["他说：“好。”", "然后走了。"]),
        (
            "値は３．１４です。版はｖ１．２です。これは例である．次の文。\n",
            &[
                "値は３．１４です。",
                "版はｖ１．２です。",
                "これは例である．",
                "次の文。\n",
            ],
        ),
        (
            "Ｕ．Ｓです。U．Sです。Ｖ．Ａとｖ．ａ。",
            &["Ｕ．Ｓです。", "U．Sです。", "Ｖ．Ａとｖ．ａ。"],
        ),
        ("甲。．５。乙です。", &["甲。", "．５。", "乙です。"]),
        ("｢ﾊｲ｡｣と言った｡終わり｡", &["｢ﾊｲ｡｣", "と言った｡", "終わり｡"]),
        (
            "(注。)次の文。(ok.) Yes. End.",
            &["(注。)", "次の文。", "(ok.) Yes. ", "End."],
        ),
    ];
    for (text, want) in cases {
        let got: Vec<String> = split_parts(text, 3).into_iter().map(|p| p.text).collect();
        assert_eq!(got, want, "{text}");
    }
}

/// #471: the skim of a Japanese file opens with its first sentences, up
/// to about a skim's size and ending where a sentence ends, not with a
/// piece cut in the middle of one.
#[test]
fn the_skim_of_a_japanese_file_opens_with_whole_sentences() {
    common::out_of_git_env!();
    let [(heading, sentences), _] = cjk_paragraphs();
    let text = format!("{heading}{}\n", sentences.concat());
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    write(root, "notes.md", &text);
    let (mut s, archive) = in_memory(root);
    let f = archive_all(&mut s, root, &archive)[0].clone();
    assert_eq!(f.parts, split_parts(&text, PART_CHARS).len() as i64);
    assert!(f.parts > 2, "{}", f.parts);
    let skim = s.md_skim(&archive, f.id).unwrap();
    let opening = skim
        .split_once("opening:\n\n")
        .and_then(|(_, o)| o.split_once("\n(skim only"))
        .map(|(o, _)| o.trim_end())
        .unwrap_or_else(|| panic!("{skim}"));
    let body = opening
        .strip_prefix(heading)
        .unwrap_or_else(|| panic!("{opening}"));
    assert!(body.starts_with(sentences[0].as_str()), "{opening}");
    let size = body.chars().count();
    assert!((1400..=1500).contains(&size), "{size}");
    let whole = sentences.iter().position(|s| body.ends_with(s.trim_end()));
    let whole = whole.unwrap_or_else(|| panic!("ends mid-sentence: {opening}"));
    assert_eq!(body.trim_end(), sentences[..=whole].concat().trim_end());
}

/// #471: splitting a paragraph takes time in proportion to its length,
/// whatever it holds. A run of 100 000 stops (`！！！…`, or `。」` over and
/// over) took the rest of the run again for each stop, some 5 billion
/// steps; a sentence every two characters had each piece counted again
/// for every sentence; each line of a paragraph searched the rest of it
/// for a numbered item, and each blank line after it the blank lines left;
/// in a list of indented items, the cut after each stop and the one where
/// the next item starts came out of order, and all of them were sorted.
///
/// Timed against itself, not against a clock (#632): a text split at once
/// against eight splits of an eighth of it, half of them before and half
/// after. The two sides do the same work when the time is linear, so they
/// last about as long and a busy machine slows both alike; a square takes
/// eight times as long at once. A round over the limit is measured again,
/// the fastest of each side kept. Against four times one short split, the
/// short one could fit in a quiet moment that the long one never got, and
/// the test failed with the processor at 100% (#679).
#[test]
fn splitting_takes_time_in_proportion_to_the_text() {
    // A text of about `n` characters.
    type Make = fn(usize) -> String;
    let texts: [(&str, Make); 8] = [
        ("！！", |n| "！".repeat(n)),
        ("。」", |n| "。」".repeat(n / 2)),
        ("甲。", |n| "甲。".repeat(n / 2)),
        ("行\\n", |n| "行\n".repeat(n / 2)),
        ("blank lines", |n| format!("段落。{}", "\n".repeat(n))),
        ("sentences", |n| "A short one. ".repeat(n / 13)),
        ("indented items", |n| {
            let items = "\n  - An item.\n    12. A step in it.\n  * 甲。";
            format!("A list.{}", items.repeat(n / items.chars().count()))
        }),
        ("indented lines", |n| "Text.\n    ".repeat(n / 10)),
    ];
    let n = 100_000;
    for (name, make) in texts {
        let split = |text: &str| {
            let clock = Instant::now();
            let parts = split_parts(text, 1500);
            let took = clock.elapsed();
            let joined: String = parts.iter().map(|p| p.text.as_str()).collect();
            assert!(joined == text, "{name} {}", text.len());
            assert!(parts.len() > 1, "{name} {}", text.len());
            for p in &parts {
                assert!(p.text.chars().count() <= 1500 * 4, "{name}");
            }
            took
        };
        let (short, long) = (make(n / 8), make(n));
        let (mut eighths, mut whole) = (Duration::MAX, Duration::MAX);
        let paced = (0..8).any(|_| {
            let before: Duration = (0..4).map(|_| split(&short)).sum();
            let took = split(&long);
            let after: Duration = (0..4).map(|_| split(&short)).sum();
            eighths = eighths.min(before + after);
            whole = whole.min(took);
            whole.as_secs_f64() < 2.5 * eighths.as_secs_f64()
        });
        assert!(paced, "{name}: {whole:?} at once, {eighths:?} in eighths");
    }
    // The same texts in parts of PART_CHARS, at the longer length.
    for (name, make) in texts {
        let text = make(n);
        let parts = split_parts(&text, PART_CHARS);
        let joined: String = parts.iter().map(|p| p.text.as_str()).collect();
        assert!(joined == text, "{name}");
        assert!(parts.len() > 1, "{name}");
        for p in &parts {
            assert!(p.text.chars().count() <= PART_CHARS * 4, "{name}");
        }
    }
}

/// #471: a sentence that ends just before a line that starts a list item
/// is cut once, at the start of that line, so the item keeps its
/// indentation, as an item after no stop does; the cut past the stop's
/// whitespace, inside the indentation, made a piece of indentation alone.
/// A line indented with no item is cut past the whitespace, as before.
#[test]
fn a_sentence_before_an_indented_item_is_cut_at_the_start_of_its_line() {
    let cases: [(&str, &[&str]); 10] = [
        ("A.\n  - B.\n  - C.", &["A.\n", "  - B.\n", "  - C."]),
        (
            "A!\r\n\t* B?\n\t+ C…\n",
            &["A!\r\n", "\t* B?\n", "\t+ C…\n"],
        ),
        (
            "甲。\n  - 乙。」\n  - 丙。",
            &["甲。\n", "  - 乙。」\n", "  - 丙。"],
        ),
        ("A\n  - B\n  - C\n", &["A\n", "  - B\n", "  - C\n"]),
        ("A.\n  B.\n  C.", &["A.\n  ", "B.\n  ", "C."]),
        // #641: the number of an item stays with its text, after a stop,
        // after none, after a wide one and at the start of the block; a
        // number that ends a sentence is still its end.
        (
            "A.\n  1. B.\n  2. C.\n",
            &["A.\n", "  1. B.\n", "  2. C.\n"],
        ),
        ("A\n1. B\n12. C\n", &["A\n", "1. B\n", "12. C\n"]),
        (
            "甲。\n 1. 乙。\n 2. 丙。",
            &["甲。\n", " 1. 乙。\n", " 2. 丙。"],
        ),
        ("1. Um.\n2. Dois.", &["1. Um.\n", "2. Dois."]),
        ("1. B 2. C.", &["1. B 2. ", "C."]),
    ];
    for (text, want) in cases {
        let got: Vec<String> = split_parts(text, 3).into_iter().map(|p| p.text).collect();
        assert_eq!(got, want, "{text:?}");
    }
}

/// #349: a heading goes with the block after it even when the two pass
/// the size together; no part is headings alone.
#[test]
fn a_heading_is_never_alone_in_a_part() {
    // A code block that fits a part alone but not with the heading.
    let code = format!("```\n{}\n```\n", "x".repeat(5986));
    assert_eq!(code.chars().count(), 5995);
    let log = format!("## Log\n\n{code}");
    let parts = split_parts(&log, PART_CHARS);
    assert_eq!(parts.len(), 1, "{:?}", parts[0].text);

    // The opening of the skim: a title, then a long paragraph cut in
    // pieces that fill up to the size.
    let sentence = |n: usize| {
        format!(
            "Sentence {n:03} of the notes, padded to a hundred characters{}. ",
            "-".repeat(41)
        )
    };
    assert_eq!(sentence(1).chars().count(), 100);
    let para: String = (1..=40).map(sentence).collect();
    let notes = format!("# Notas do projeto\n\n{}\n", para.trim_end());
    let opening = &split_parts(&notes, 1500)[0];
    assert!(
        opening
            .text
            .starts_with("# Notas do projeto\n\nSentence 001"),
        "{:?}",
        opening.text
    );

    // Headings in a row, after a full part and before oversized pieces.
    let full = "Short words here. ".repeat(80);
    let text = format!(
        "{}\n\n# One\n\n## Two\n\n### Three\n\n{}\n\n## Four\n\n{code}\n## Five\n",
        full.trim_end(),
        para.trim_end()
    );
    for max in [300, 1500, PART_CHARS] {
        for doc in [&log, &notes, &text] {
            let parts = split_parts(doc, max);
            let joined: String = parts.iter().map(|p| p.text.as_str()).collect();
            assert_eq!(&joined, doc, "{max}");
            for p in &parts[..parts.len() - 1] {
                assert!(
                    p.text
                        .lines()
                        .any(|l| !l.trim().is_empty() && !l.starts_with('#')),
                    "{max}: headings alone: {:?}",
                    p.text
                );
            }
        }
    }
}

/// #353: the parts and the skim read code fences as CommonMark does: a
/// run of backticks inside a longer fence, or inside one of tildes, does
/// not close it; four spaces at the margin, or backticks with a backtick
/// after them, open none that would hide the headings that follow.
#[test]
fn parts_and_skim_read_code_fences_as_commonmark_does() {
    common::out_of_git_env!();
    let text = "# Guide\n\n````md\n```\n## Inside four\n````\n\n~~~\n```\n## Inside tildes\n~~~\n\n\
                Intro:\n\n    ```sh\n\n## Indented code\n\nText one.\n\nMore one.\n\n\
                ```x``` is inline.\n\n## Inline code\n\nText two.\n\nMore two.\n";
    let parts = split_parts(text, 20);
    let joined: String = parts.iter().map(|p| p.text.as_str()).collect();
    assert_eq!(joined, text);
    let under = |start: &str| {
        let part = parts.iter().find(|p| p.text.starts_with(start));
        part.unwrap_or_else(|| panic!("{start}: {parts:?}"))
            .under
            .clone()
    };
    assert_eq!(under("More one."), ["# Guide", "## Indented code"]);
    assert_eq!(under("More two."), ["# Guide", "## Inline code"]);
    assert!(
        parts
            .iter()
            .all(|p| p.under.iter().all(|h| !h.contains("Inside"))),
        "{parts:?}"
    );

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    write(root, "guide.md", text);
    let (mut s, archive) = in_memory(root);
    let f = archive_all(&mut s, root, &archive)[0].clone();
    let skim = s.md_skim(&archive, f.id).unwrap();
    let outline = skim.split("opening:").next().unwrap();
    assert!(!outline.contains("Inside"), "{skim}");
    assert!(outline.contains("## Indented code"), "{skim}");
    assert!(outline.contains("## Inline code"), "{skim}");
}

/// #358: a `#` line indented four columns past the margin (a shell
/// comment in an indented code block, or under a paragraph line) is no
/// heading to the parts or to the skim: the parts after it do not fall
/// under it, and the outline does not list it. Under a list item the
/// indentation counts from the item's text.
#[test]
fn parts_and_skim_take_no_heading_from_indented_code() {
    common::out_of_git_env!();
    let text = "# Guide\n\nTexto.\n\n    # instale as dependências\n    npm i\n\n\
                Depois.\n    # sob o parágrafo\n\nMais um.\n\n- item\n    ## Item heading\n\n\
                Fim.\n";
    let parts = split_parts(text, 20);
    let joined: String = parts.iter().map(|p| p.text.as_str()).collect();
    assert_eq!(joined, text);
    let under = |start: &str| {
        let part = parts.iter().find(|p| p.text.starts_with(start));
        part.unwrap_or_else(|| panic!("{start}: {parts:?}"))
            .under
            .clone()
    };
    assert_eq!(under("Depois."), ["# Guide"]);
    assert_eq!(under("Mais um."), ["# Guide"]);
    assert_eq!(under("Fim."), ["# Guide", "## Item heading"]);

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    write(root, "README.md", text);
    let (mut s, archive) = in_memory(root);
    let f = archive_all(&mut s, root, &archive)[0].clone();
    let skim = s.md_skim(&archive, f.id).unwrap();
    let outline = skim.split("opening:").next().unwrap();
    assert!(
        outline.ends_with("\noutline:\n      1  # Guide\n     14  ## Item heading\n\n"),
        "{skim}"
    );
}

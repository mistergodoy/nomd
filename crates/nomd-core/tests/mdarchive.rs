mod common;

use std::path::Path;
use std::time::{Duration, Instant};

use nomd_core::mdarchive::{self, Action, PART_CHARS, split_parts};
use nomd_core::{Actor, Store};

/// A long document: sections with paragraphs of numbered sentences, a
/// list, a code block with blank lines inside.
fn document() -> String {
    let mut doc = String::from("# Project notes\n\nIntro sentence one. Intro sentence two.\n\n");
    let mut n = 0;
    for section in 1..=6 {
        doc.push_str(&format!("## Section {section}\n\n"));
        for _ in 0..4 {
            let mut para = String::new();
            for _ in 0..12 {
                n += 1;
                para.push_str(&format!(
                    "Sentence {n} says something about the parser and the queue. "
                ));
            }
            doc.push_str(para.trim_end());
            doc.push_str("\n\n");
        }
        doc.push_str("- first item of the list\n- second item of the list\n\n");
        doc.push_str("```rust\nfn main() {\n\n    println!(\"hi\");\n}\n```\n\n");
    }
    doc
}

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
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let archive = root.join(".git").join("nomd").join("archive");
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    let f = mdarchive::archive(&mut s, root, &archive, &found).unwrap()[0].clone();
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
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let archive = root.join(".git").join("nomd").join("archive");
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    let f = mdarchive::archive(&mut s, root, &archive, &found).unwrap()[0].clone();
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
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let archive = root.join(".git").join("nomd").join("archive");
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    let f = mdarchive::archive(&mut s, root, &archive, &found).unwrap()[0].clone();
    let skim = s.md_skim(&archive, f.id).unwrap();
    let outline = skim.split("opening:").next().unwrap();
    assert!(
        outline.ends_with("\noutline:\n      1  # Guide\n     14  ## Item heading\n\n"),
        "{skim}"
    );
}

/// #349: a file archived when the split gave more parts is read with the
/// parts as split now, and closes once they are read.
#[test]
fn the_part_count_follows_the_split_when_a_part_is_read() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    let text = format!("## Log\n\n```\n{}\n```\n", "x".repeat(5986));
    write(root, "log.md", &text);
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let archive = root.join(".git").join("nomd").join("archive");
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    let f = mdarchive::archive(&mut s, root, &archive, &found).unwrap()[0].clone();
    assert_eq!(f.parts, 1);
    // As an older version recorded it: the heading alone in part 1.
    s.connection()
        .execute(
            "UPDATE md_files SET parts = 2, parts_read = '2' WHERE id = ?1",
            [f.id],
        )
        .unwrap();
    classify_all(&mut s);
    let first = s.md_part(&archive, f.id, 1).unwrap();
    assert!(first.contains("part 1 of 1"), "{first}");
    assert!(first.contains("every part read"), "{first}");
    let now = s.md_file(f.id).unwrap();
    assert_eq!((now.parts, now.parts_read), (1, vec![1]));
    s.md_done(f.id, "the log, into a note", false).unwrap();
}

/// #709: a file converted in batches of parts by several subagents. A part
/// another conversation read says so, a subagent that read only its batch
/// does not close the file, and the agent that started them does, told that
/// the note covers all of it.
#[test]
fn a_file_read_in_batches_is_closed_by_the_agent_that_started_them() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    for name in ["log.md", "more.md", "old.md"] {
        let text: String = (0..3)
            .map(|k| format!("## {name} {k}\n\n```\n{}\n```\n\n", "x".repeat(5000)))
            .collect();
        write(root, name, &text);
    }
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let archive = root.join(".git").join("nomd").join("archive");
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    let rows = mdarchive::archive(&mut s, root, &archive, &found).unwrap();
    let id = |p: &str| rows.iter().find(|r| r.path == p).unwrap().id;
    let (log, old) = (id("log.md"), id("old.md"));
    assert_eq!((rows[0].parts, rows[1].parts), (3, 3));
    classify_all(&mut s);
    let session = s.start_session(Some("conversation")).unwrap();
    s.set_session(Some(session));

    s.set_agent(Some("one".to_owned()));
    for part in [1, 2, 2] {
        let text = s.md_part(&archive, log, part).unwrap();
        assert!(!text.contains("already read"), "its own reads: {text}");
    }
    // Before the others read theirs (#745): it reports, with no word of
    // forcing it.
    let err = s.md_done(log, "parts 1-2", false).unwrap_err().to_string();
    assert!(err.contains("part(s) 3 not read"), "{err}");
    assert!(err.contains("report") && !err.contains("force"), "{err}");
    s.set_agent(Some("two".to_owned()));
    let again = s.md_part(&archive, log, 2).unwrap();
    assert!(
        again.contains("part 2 was already read by subagent one of this session"),
        "{again}"
    );
    assert!(again.contains("leave it"), "{again}");
    let last = s.md_part(&archive, log, 3).unwrap();
    assert!(!last.contains("already read"), "{last}");
    assert!(last.contains("do not close the file"), "{last}");
    let err = s.md_done(log, "parts 2-3", false).unwrap_err().to_string();
    assert!(err.contains("part(s) 1 were read by other"), "{err}");
    assert!(err.contains("read those parts too"), "{err}");
    assert_eq!(s.md_file(log).unwrap().status, "pending");

    // The main conversation, which read none before.
    s.set_agent(None);
    let end = s.md_part(&archive, log, 3).unwrap();
    assert!(end.contains("the note covers the whole file"), "{end}");
    // It has no batch: never told to leave the part (#745).
    assert!(end.contains("part 3 was already read by"), "{end}");
    assert!(
        end.contains("record what is missing") && !end.contains("leave it"),
        "{end}"
    );
    s.md_done(log, "all of it", false).unwrap();
    s.set_agent(Some("two".to_owned()));
    let closed = s.md_part(&archive, log, 1).unwrap();
    assert!(!closed.contains("already read"), "converted: {closed}");

    // A successor that reads what another read closes it (#745).
    let more = id("more.md");
    s.set_agent(Some("one".to_owned()));
    s.md_part(&archive, more, 1).unwrap();
    s.set_agent(Some("two".to_owned()));
    for part in 1..=3 {
        s.md_part(&archive, more, part).unwrap();
    }
    s.md_done(more, "items", false).unwrap();

    // A subagent that read the whole file closes it; a part read before
    // the readers were recorded is no one's.
    for part in 1..=3 {
        s.md_part(&archive, old, part).unwrap();
    }
    s.connection()
        .execute("DELETE FROM md_reads WHERE md_id = ?1 AND part = 1", [old])
        .unwrap();
    s.md_done(old, "items", false).unwrap();
}

/// #422: two sessions opened after a scan are told to convert the same
/// file. The first to read a part holds it: the other is refused its parts
/// and its closing, and told by whom, until the first ends or the file is
/// taken over. The subagents of the holder read on, and a converted file
/// is held by none.
#[test]
fn a_file_one_session_converts_is_refused_to_another() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    write(root, "CLAUDE.md", "# Rules\n\n- Test first.\n");
    let db = root.join("state.db");
    let mut a = Store::open(&db, Actor::default()).unwrap();
    let archive = a.md_archive_dir().unwrap();
    let found = mdarchive::scan(&a, root, &[]).unwrap();
    let id = mdarchive::archive(&mut a, root, &archive, &found).unwrap()[0].id;
    let mut b = Store::open(&db, Actor::default()).unwrap();
    let one = a.start_session(Some("one")).unwrap();
    a.set_session(Some(one));
    let two = b.start_session(Some("two")).unwrap();
    b.set_session(Some(two));

    assert_eq!(a.md_file(id).unwrap().held_by, None);
    a.md_part(&archive, id, 1).unwrap();
    assert_eq!(b.md_file(id).unwrap().held_by, Some(one));
    let by = format!("being converted by session-{one}");
    let err = b.md_part(&archive, id, 1).unwrap_err().to_string();
    assert!(err.contains(&by) && err.contains("take_over"), "{err}");
    let err = b.md_done(id, "rule R1", false).unwrap_err().to_string();
    assert!(err.contains(&by) && err.contains("or force"), "{err}");
    let said = format!("session-{one} is converting it");
    let line = b.md_pending_line().unwrap().unwrap();
    assert!(line.contains(&said), "{line}");
    let inv = mdarchive::inventory_text(&b.md_files(None).unwrap());
    assert!(inv.contains(&said), "{inv}");
    // Its own subagents are the same session.
    a.set_agent(Some("batch".to_owned()));
    a.md_part(&archive, id, 1).unwrap();
    a.set_agent(None);
    // A part it read before is read again under another's write lock
    // (#745).
    b.connection().execute_batch("BEGIN IMMEDIATE").unwrap();
    a.md_part(&archive, id, 1).unwrap();
    b.connection().execute_batch("ROLLBACK").unwrap();

    // Ended, it holds nothing; the next reader does, though the first
    // comes back.
    a.end_session(None).unwrap();
    assert_eq!(b.md_file(id).unwrap().held_by, None);
    b.md_part(&archive, id, 1).unwrap();
    assert_eq!(a.start_session(Some("one")).unwrap(), one);
    let err = a.md_part(&archive, id, 1).unwrap_err().to_string();
    assert!(err.contains(&format!("session-{two}")), "{err}");

    // A reading refused takes nothing over (#781): a part it does not have,
    // or the order of the conversion.
    let err = a.md_take_over(&archive, id, 9).unwrap_err().to_string();
    assert!(err.contains("ask for 1 to 1"), "{err}");
    assert_eq!(a.md_file(id).unwrap().held_by, Some(two));
    write(root, "why.md", "# Why\n\nBecause.\n");
    let found = mdarchive::scan(&a, root, &[]).unwrap();
    let why = mdarchive::archive(&mut a, root, &archive, &found).unwrap()[0].id;
    let err = a.md_take_over(&archive, why, 1).unwrap_err().to_string();
    assert!(err.contains("CLAUDE.md"), "{err}");
    assert_eq!(a.md_file(why).unwrap().held_by, None);
    b.md_part(&archive, id, 1).unwrap();

    // Taken over, with the part read.
    let text = a.md_take_over(&archive, id, 1).unwrap();
    assert!(text.contains("Test first."), "{text}");
    assert_eq!(b.md_file(id).unwrap().held_by, Some(one));
    assert!(b.md_part(&archive, id, 1).is_err());
    a.md_done(id, "rule R1", false).unwrap();
    assert_eq!(b.md_file(id).unwrap().held_by, None);
    b.md_part(&archive, id, 1).unwrap();
    assert!(b.md_take_over(&archive, id, 1).is_err());
}

/// #354: a file with nothing to read (no bytes, blank lines alone, a byte
/// order mark alone) has no part and is archived already converted, never
/// a duplicate; one an older version left to convert reads as empty and
/// closes. Put back, it stays at the next scan.
#[test]
fn an_empty_file_is_archived_as_converted_and_reads_as_empty() {
    common::out_of_git_env!();
    for blank in ["", "\n", " \n\n\t\n", "\u{a0}\r\n"] {
        assert!(split_parts(blank, PART_CHARS).is_empty(), "{blank:?}");
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    let empty = ["NOTES.md", "TODO.md", "bom.md", "docs/blank.md"];
    write(root, "TODO.md", "");
    write(root, "NOTES.md", "");
    write(root, "docs/blank.md", " \n\n\t\n");
    std::fs::write(root.join("bom.md"), b"\xef\xbb\xbf").unwrap();
    write(root, "CLAUDE.md", "# Rules\n\n- Test first.\n");
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let archive = root.join(".git").join("nomd").join("archive");
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    for p in empty {
        let f = found.iter().find(|f| f.path == p).unwrap();
        assert_eq!((&f.action, f.parts), (&Action::Empty, 0), "{p}");
    }
    let rows = mdarchive::archive(&mut s, root, &archive, &found).unwrap();
    assert_eq!(rows.len(), 5);
    let row = |s: &Store, p: &str| {
        let rows = s.md_files(None).unwrap();
        rows.into_iter().find(|r| r.path == p).unwrap()
    };
    for p in empty {
        let r = row(&s, p);
        assert_eq!(r.status, "converted", "{p}");
        assert_eq!(r.note.as_deref(), Some(mdarchive::EMPTY_NOTE), "{p}");
        assert!(r.duplicate_of.is_none() && r.done_at.is_some(), "{p}");
        assert!(!root.join(p).exists(), "{p}");
    }
    let line = s.md_pending_line().unwrap().unwrap();
    assert!(line.starts_with("1 markdown file(s)"), "{line}");
    let todo = row(&s, "TODO.md");
    let read = s.md_part(&archive, todo.id, 1).unwrap();
    assert!(read.contains("TODO.md is empty"), "{read}");
    assert!(!read.contains("md_done"), "already converted: {read}");

    // As an older version left them: pending, with no part (the file of
    // no bytes) or with one of blank lines.
    let blank = row(&s, "docs/blank.md");
    for (id, parts) in [(todo.id, 0), (blank.id, 1)] {
        s.connection()
            .execute(
                "UPDATE md_files SET status = 'pending', note = NULL, done_at = NULL,
                        parts = ?1 WHERE id = ?2",
                [parts, id],
            )
            .unwrap();
    }
    let line = s.md_pending_line().unwrap().unwrap();
    assert!(
        line.contains(&format!("md #{} TODO.md (empty)", todo.id)),
        "{line}"
    );
    let skim = s.md_skim(&archive, blank.id).unwrap();
    assert!(
        skim.contains("is empty") && skim.contains("md_done"),
        "{skim}"
    );
    let err = s.md_done(blank.id, "empty", false).unwrap_err().to_string();
    assert!(err.contains("not read"), "{err}");
    for (id, part) in [(todo.id, 1), (blank.id, 2)] {
        let read = s.md_part(&archive, id, part).unwrap();
        assert!(
            read.contains("is empty") && read.contains("md_done"),
            "{read}"
        );
        s.md_done(id, mdarchive::EMPTY_NOTE, false).unwrap();
        assert_eq!(s.md_file(id).unwrap().parts, 0);
    }
    assert!(s.md_pending_line().unwrap().unwrap().starts_with("1 "));

    s.md_restore(root, &archive, todo.id, Some("wanted"))
        .unwrap();
    assert_eq!(std::fs::read(root.join("TODO.md")).unwrap(), b"");
    let again = mdarchive::scan(&s, root, &[]).unwrap();
    let f = again.iter().find(|f| f.path == "TODO.md").unwrap();
    assert!(
        matches!(&f.action, Action::Keep(why) if why.contains("put back")),
        "{:?}",
        f.action
    );
}

fn git(dir: &Path, args: &[&str]) {
    let ok = common::command("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap()
        .status
        .success();
    assert!(ok, "git {args:?}");
}

fn write(root: &Path, path: &str, text: &str) {
    let p = root.join(path);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

/// #350: Claude Code's configuration stays in a `.claude` folder at any
/// depth (a package of a monorepo), not only the worktree's; the memory
/// beside it (`CLAUDE.md`, `rules/`) goes, and a folder only ending in
/// `.claude` is not one.
#[test]
fn claude_code_configuration_stays_at_any_depth() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    let kept = [
        ".claude/skills/x/SKILL.md",
        "packages/web/.claude/skills/deploy/SKILL.md",
        "packages/web/.claude/commands/ship.md",
        "packages/api/.Claude/agents/review.md",
        "a/b/c/.claude/output-styles/terse.md",
        "tools/.claude/plugins/p/README.md",
    ];
    let archived = [
        "packages/web/.claude/CLAUDE.md",
        "packages/web/.claude/rules/style.md",
        "packages/web/my.claude/skills/x/SKILL.md",
        "packages/web/skills/deploy/SKILL.md",
    ];
    for p in kept.iter().chain(&archived) {
        write(root, p, &format!("# {p}\n"));
    }
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let archive = root.join(".git").join("nomd").join("archive");
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    let action = |p: &str| {
        found
            .iter()
            .find(|f| f.path == p)
            .map(|f| f.action.clone())
            .unwrap_or_else(|| panic!("{p} not found"))
    };
    for p in kept {
        assert_eq!(
            action(p),
            Action::Keep("Claude Code configuration".into()),
            "{p}"
        );
    }
    for p in archived {
        assert_eq!(action(p), Action::Archive, "{p}");
    }
    let rows = mdarchive::archive(&mut s, root, &archive, &found).unwrap();
    assert_eq!(rows.len(), archived.len());
    assert!(kept.iter().all(|p| root.join(p).is_file()));
    assert!(archived.iter().all(|p| !root.join(p).exists()));
}

/// #644: the configuration other agent harnesses read as such stays, as
/// Claude Code's does (#350): the skills and agents of `.agents` (Codex,
/// Kimi Code, OpenCode) and of `.kimi-code`, and OpenCode's agents, modes,
/// commands, skills and plugins in every folder its version 2 discovers,
/// singular and plural, at any depth. Their instruction files
/// (`.kimi-code/AGENTS.md`, Codex's `AGENTS.override.md`) are memory:
/// archived, and converted first, as `AGENTS.md` is; so is what lies in
/// those folders outside the configuration, a folder only ending in their
/// names, and one no harness documents (`.agents/skill/`).
#[test]
fn other_harnesses_configuration_stays_at_any_depth() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    let agents = "agent configuration in .agents (Codex, Kimi Code, OpenCode)";
    let kimi = "Kimi Code configuration";
    let opencode = "OpenCode configuration";
    let kept = [
        (".agents/skills/deploy/SKILL.md", agents),
        ("packages/web/.agents/skills/x/SKILL.md", agents),
        (".agents/agents/reviewer.md", agents),
        ("lib/.Agents/Skills/y/SKILL.md", agents),
        (".kimi-code/skills/release/SKILL.md", kimi),
        ("apps/cli/.kimi-code/agents/coder.md", kimi),
        (".opencode/agents/review.md", opencode),
        (".opencode/agent/old.md", opencode),
        (".opencode/modes/build.md", opencode),
        (".opencode/mode/plan.md", opencode),
        (".opencode/commands/ship.md", opencode),
        (".opencode/command/test.md", opencode),
        (".opencode/skills/x/SKILL.md", opencode),
        (".opencode/skill/y/SKILL.md", opencode),
        ("packages/web/.OpenCode/Skill/z/SKILL.md", opencode),
        ("tools/.opencode/plugins/p/README.md", opencode),
        (".opencode/plugin/q/README.md", opencode),
    ];
    let archived = [
        ".kimi-code/AGENTS.md",
        ".agents/AGENTS.md",
        ".agents/notes.md",
        ".agents/skill/x/SKILL.md",
        ".kimi-code/skill/x/SKILL.md",
        ".opencode/notes.md",
        ".codex/notes.md",
        "AGENTS.override.md",
        "packages/api/AGENTS.local.md",
        "packages/web/my.agents/skills/x/SKILL.md",
        "packages/web/x.opencode/agents/a.md",
        "docs/agents/skills.md",
    ];
    for p in kept.iter().map(|(p, _)| *p).chain(archived) {
        write(root, p, &format!("# {p}\n"));
    }
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let archive = root.join(".git").join("nomd").join("archive");
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    let action = |p: &str| {
        found
            .iter()
            .find(|f| f.path == p)
            .map(|f| f.action.clone())
            .unwrap_or_else(|| panic!("{p} not found"))
    };
    for (p, why) in kept {
        assert_eq!(action(p), Action::Keep(why.into()), "{p}");
    }
    for p in archived {
        assert_eq!(action(p), Action::Archive, "{p}");
    }
    let rows = mdarchive::archive(&mut s, root, &archive, &found).unwrap();
    assert_eq!(rows.len(), archived.len());
    assert!(kept.iter().all(|(p, _)| root.join(p).is_file()));
    assert!(archived.iter().all(|p| !root.join(p).exists()));
    // The instruction files come first in the conversion, not skimmed.
    let first = [
        ".kimi-code/AGENTS.md",
        ".agents/AGENTS.md",
        "AGENTS.override.md",
        "packages/api/AGENTS.local.md",
    ];
    for p in archived {
        assert_eq!(mdarchive::is_agent_file(p), first.contains(&p), "{p}");
    }
}

#[test]
fn inventory_archive_read_convert_and_put_back() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    write(root, ".gitignore", "ignored.md\n");
    write(root, "README.md", "# The project\n");
    write(
        root,
        "CLAUDE.md",
        "# Rules\n\n- Run the tests before a commit.\n",
    );
    write(root, "docs/notes.md", &document());
    write(root, "docs/copy.md", &document());
    write(root, "docs/guide.md", "# User guide\n\nHow to use it.\n");
    write(root, ".claude/skills/x/SKILL.md", "skill\n");
    write(root, "ignored.md", "ignored\n");
    write(root, "src/main.rs", "fn main() {}\n");

    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let archive = root.join(".git").join("nomd").join("archive");
    let found = mdarchive::scan(&s, root, &["docs/guide.md".to_owned()]).unwrap();
    let action = |p: &str| {
        found
            .iter()
            .find(|f| f.path == p)
            .map(|f| f.action.clone())
            .unwrap_or_else(|| panic!("{p} not found"))
    };
    assert_eq!(action("CLAUDE.md"), Action::Archive);
    assert_eq!(action("docs/copy.md"), Action::Archive);
    assert_eq!(
        action("docs/notes.md"),
        Action::Duplicate("docs/copy.md".into())
    );
    // By content, not by name: a README goes too, the agent judges it.
    assert_eq!(action("README.md"), Action::Archive);
    assert!(matches!(
        action(".claude/skills/x/SKILL.md"),
        Action::Keep(_)
    ));
    assert_eq!(action("docs/guide.md"), Action::Keep("--exclude".into()));
    assert!(
        found.iter().all(|f| f.path != "ignored.md"),
        "ignored by git"
    );
    let notes = found.iter().find(|f| f.path == "docs/notes.md").unwrap();
    assert_eq!(notes.sha256.len(), 64);
    assert!(notes.parts > 1);

    let rows = mdarchive::archive(&mut s, root, &archive, &found).unwrap();
    assert_eq!(rows.len(), 4);
    assert!(!root.join("CLAUDE.md").exists() && !root.join("README.md").exists());
    assert!(root.join(".claude/skills/x/SKILL.md").exists());
    let claude = rows.iter().find(|r| r.path == "CLAUDE.md").unwrap();
    assert!(archive.join(&claude.archive_path).is_file());
    let copy = rows.iter().find(|r| r.path == "docs/copy.md").unwrap();
    let dup = rows.iter().find(|r| r.path == "docs/notes.md").unwrap();
    assert_eq!(
        (dup.status.as_str(), dup.duplicate_of),
        ("converted", Some(copy.id))
    );

    // The start says what waits.
    let line = s.md_pending_line().unwrap().unwrap();
    assert!(line.starts_with("3 markdown file(s)"), "{line}");
    assert!(
        line.contains(&format!("md #{} CLAUDE.md (1 part)", claude.id)),
        "{line}"
    );

    let readme = rows.iter().find(|r| r.path == "README.md").unwrap();
    s.md_classify(copy.id, "decisions", "the notes").unwrap();
    s.md_classify(readme.id, "other", "for people").unwrap();

    // A changed copy is refused.
    std::fs::write(archive.join(&claude.archive_path), "changed").unwrap();
    assert!(
        s.md_part(&archive, claude.id, 1)
            .unwrap_err()
            .to_string()
            .contains("checksum")
    );
    std::fs::write(
        archive.join(&claude.archive_path),
        "# Rules\n\n- Run the tests before a commit.\n",
    )
    .unwrap();

    // Put back: a later scan keeps it, and its step, the first, no longer
    // holds the others (#705).
    assert_eq!(
        s.md_restore(root, &archive, claude.id, Some("kept"))
            .unwrap(),
        "CLAUDE.md"
    );
    assert!(root.join("CLAUDE.md").is_file());

    // Read in parts; done refuses while a part is unread.
    let first = s.md_part(&archive, copy.id, 1).unwrap();
    assert!(
        first.starts_with(&format!("md #{} docs/copy.md, part 1 of", copy.id)),
        "{first}"
    );
    assert!(first.contains("not read yet"), "{first}");
    let err = s
        .md_done(copy.id, "notes into items", false)
        .unwrap_err()
        .to_string();
    assert!(err.contains("not read"), "{err}");
    for k in 2..=copy.parts {
        let part = s.md_part(&archive, copy.id, k).unwrap();
        if k == copy.parts {
            assert!(part.contains("every part read"), "{part}");
        }
    }
    s.md_done(copy.id, "notes into items", false).unwrap();
    assert!(s.md_part(&archive, copy.id, copy.parts + 1).is_err());

    s.md_part(&archive, readme.id, 1).unwrap();
    s.md_restore(root, &archive, readme.id, Some("for people"))
        .unwrap();
    assert!(s.md_pending_line().unwrap().is_none());
    let again = mdarchive::scan(&s, root, &[]).unwrap();
    let c = again.iter().find(|f| f.path == "CLAUDE.md").unwrap();
    assert!(
        matches!(&c.action, Action::Keep(why) if why.contains("put back")),
        "{:?}",
        c.action
    );
    let inv = mdarchive::inventory_text(&s.md_files(None).unwrap());
    assert!(
        inv.contains("restored") && inv.contains("converted"),
        "{inv}"
    );
}

/// #274: a file put back stays at the next scan even when an older row
/// has its content (the copy it was a duplicate of, or the same content
/// archived before from another path). Only the path put back stays: a
/// new copy elsewhere is still a duplicate.
#[test]
fn a_duplicate_put_back_stays_and_a_new_copy_elsewhere_does_not() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    let text = "# Rules\n\n- Run the tests before a commit.\n";
    write(root, "AGENTS.md", text);
    write(root, "CLAUDE.md", text);

    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let archive = root.join(".git").join("nomd").join("archive");
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    let rows = mdarchive::archive(&mut s, root, &archive, &found).unwrap();
    let row = |p: &str| rows.iter().find(|r| r.path == p).unwrap().clone();
    let (agents, claude) = (row("AGENTS.md"), row("CLAUDE.md"));
    assert_eq!(agents.status, "pending");
    assert_eq!(claude.duplicate_of, Some(agents.id));

    // The duplicate goes back; the first copy stays archived.
    s.md_restore(root, &archive, claude.id, None).unwrap();
    write(root, "app/CLAUDE.md", text);
    let again = mdarchive::scan(&s, root, &[]).unwrap();
    let action = |p: &str| again.iter().find(|f| f.path == p).unwrap().action.clone();
    assert_eq!(
        action("CLAUDE.md"),
        Action::Keep(format!("put back before (md #{})", claude.id))
    );
    assert_eq!(
        action("app/CLAUDE.md"),
        Action::Duplicate(format!("md #{}", agents.id))
    );
    let rows = mdarchive::archive(&mut s, root, &archive, &again).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].path, "app/CLAUDE.md");
    assert!(root.join("CLAUDE.md").is_file(), "what came back stays");
    let third = mdarchive::scan(&s, root, &[]).unwrap();
    assert_eq!(third.len(), 1);
    assert!(matches!(&third[0].action, Action::Keep(why) if why.contains("put back")));

    // The first copy put back too: each stays at its own path.
    s.md_restore(root, &archive, agents.id, None).unwrap();
    let last = mdarchive::scan(&s, root, &[]).unwrap();
    assert_eq!(last.len(), 2);
    assert!(
        last.iter()
            .all(|f| matches!(&f.action, Action::Keep(why) if why.contains("put back"))),
        "{last:?}"
    );
}

/// Classifies every pending file as `other`, so that their parts can be
/// read (#705).
fn classify_all(s: &mut Store) {
    for f in s.md_files(Some("pending")).unwrap() {
        s.md_classify(f.id, "other", "a file").unwrap();
    }
}

/// Files of one content archived from `root`, in the order given, by one
/// scan: their rows, the first copy (pending) first, then its duplicates.
fn copies(s: &mut Store, root: &Path, archive: &Path, paths: &[&str]) -> Vec<mdarchive::MdFile> {
    git(root, &["init", "-q"]);
    for p in paths {
        write(root, p, "# Rules\n\n- Run the tests before a commit.\n");
    }
    let found = mdarchive::scan(s, root, &[]).unwrap();
    let mut rows = mdarchive::archive(s, root, archive, &found).unwrap();
    rows.sort_by_key(|r| (r.status != "pending", r.id));
    assert_eq!(rows.len(), paths.len());
    assert_eq!(rows[0].status, "pending");
    for dup in &rows[1..] {
        assert_eq!(
            (dup.status.as_str(), dup.duplicate_of),
            ("converted", Some(rows[0].id))
        );
    }
    rows
}

/// Status, duplicate_of and note of row `id`.
fn state(s: &Store, id: i64) -> (String, Option<i64>, Option<String>) {
    let r = s.md_file(id).unwrap();
    (r.status, r.duplicate_of, r.note)
}

/// #474: a duplicate is archived as converted only because its first copy
/// is read. The first copy put back before its conversion hands it to the
/// duplicate, which becomes the copy to convert (the answer says so), and
/// a later copy of the content is its duplicate. In the transaction of the
/// put back: one that fails changes neither row.
#[test]
fn the_first_copy_put_back_before_its_conversion_hands_it_to_its_duplicate() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let archive = root.join(".git").join("nomd").join("archive");
    let rows = copies(&mut s, root, &archive, &["AGENTS.md", "CLAUDE.md"]);
    let (agents, claude) = (rows[0].clone(), rows[1].clone());
    assert_eq!(
        (agents.path.as_str(), claude.path.as_str()),
        ("AGENTS.md", "CLAUDE.md")
    );
    let as_archived = |s: &Store| {
        assert_eq!(state(s, agents.id), ("pending".into(), None, None));
        assert_eq!(
            state(s, claude.id),
            (
                "converted".into(),
                Some(agents.id),
                Some(format!("same content as md #{}", agents.id))
            )
        );
        assert!(root.join("AGENTS.md").symlink_metadata().is_err());
    };

    // The hand-over refused by the database: nothing put back.
    s.connection()
        .execute_batch(
            "CREATE TEMP TRIGGER no_hand_over BEFORE UPDATE OF duplicate_of ON md_files
             BEGIN SELECT RAISE(ABORT, 'no hand-over'); END;",
        )
        .unwrap();
    let err = s
        .md_restore(root, &archive, agents.id, None)
        .unwrap_err()
        .to_string();
    assert!(err.contains("no hand-over"), "{err}");
    as_archived(&s);
    s.connection()
        .execute_batch("DROP TRIGGER no_hand_over")
        .unwrap();
    // The file that cannot go back: nothing handed over.
    let copy = archive.join(&agents.archive_path);
    std::fs::rename(&copy, root.join("elsewhere")).unwrap();
    let err = s
        .md_restore(root, &archive, agents.id, None)
        .unwrap_err()
        .to_string();
    assert!(err.contains("cannot put AGENTS.md back"), "{err}");
    as_archived(&s);
    std::fs::rename(root.join("elsewhere"), &copy).unwrap();

    let said = s
        .md_restore(root, &archive, agents.id, Some("for another tool"))
        .unwrap();
    assert_eq!(
        said,
        format!(
            "AGENTS.md; md #{} CLAUDE.md, archived as its duplicate, is now the copy to convert",
            claude.id
        )
    );
    assert!(root.join("AGENTS.md").is_file());
    assert!(
        root.join("CLAUDE.md").symlink_metadata().is_err(),
        "the duplicate stays archived"
    );
    assert_eq!(
        state(&s, agents.id),
        ("restored".into(), None, Some("for another tool".into()))
    );
    assert_eq!(state(&s, claude.id), ("pending".into(), None, None));
    assert!(s.md_file(claude.id).unwrap().done_at.is_none());
    let line = s.md_pending_line().unwrap().unwrap();
    assert!(
        line.contains(&format!("md #{} CLAUDE.md", claude.id)),
        "{line}"
    );

    // A later copy elsewhere is a duplicate of the copy to convert.
    write(
        root,
        "app/CLAUDE.md",
        "# Rules\n\n- Run the tests before a commit.\n",
    );
    let again = mdarchive::scan(&s, root, &[]).unwrap();
    let action = |p: &str| again.iter().find(|f| f.path == p).unwrap().action.clone();
    assert_eq!(
        action("AGENTS.md"),
        Action::Keep(format!("put back before (md #{})", agents.id))
    );
    assert_eq!(
        action("app/CLAUDE.md"),
        Action::Duplicate(format!("md #{}", claude.id))
    );
    // And recorded so.
    let later = mdarchive::archive(&mut s, root, &archive, &again).unwrap();
    assert_eq!(later.len(), 1);
    assert_eq!(later[0].path, "app/CLAUDE.md");
    assert_eq!(
        state(&s, later[0].id),
        (
            "converted".into(),
            Some(claude.id),
            Some(format!("same content as md #{}", claude.id))
        )
    );
    assert!(root.join("app/CLAUDE.md").symlink_metadata().is_err());

    // Read and closed as any first copy.
    s.md_part(&archive, claude.id, 1).unwrap();
    s.md_done(claude.id, "rule R1", false).unwrap();
    assert!(s.md_pending_line().unwrap().is_none());
}

/// #474, review: the scan names the first copy, but the row is written
/// later, and a put back in between may have moved the conversion. The
/// copy points at the row still archived on its own as it is written,
/// not at the one the scan named: put back unread in turn, that row hands
/// the conversion on to it.
#[test]
fn a_copy_archived_after_a_put_back_follows_the_copy_to_convert_then() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let archive = root.join(".git").join("nomd").join("archive");
    let rows = copies(&mut s, root, &archive, &["AGENTS.md", "CLAUDE.md"]);
    let (agents, claude) = (rows[0].clone(), rows[1].clone());

    write(
        root,
        "app/CLAUDE.md",
        "# Rules\n\n- Run the tests before a commit.\n",
    );
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    let new = found.iter().find(|f| f.path == "app/CLAUDE.md").unwrap();
    assert_eq!(new.action, Action::Duplicate(format!("md #{}", agents.id)));
    // Another process puts the first copy back, unread, meanwhile.
    s.md_restore(root, &archive, agents.id, None).unwrap();
    assert_eq!(state(&s, claude.id), ("pending".into(), None, None));

    let written = mdarchive::archive(&mut s, root, &archive, &found).unwrap();
    assert_eq!(written.len(), 1);
    let app = &written[0];
    assert_eq!(app.path, "app/CLAUDE.md");
    assert_eq!(
        state(&s, app.id),
        (
            "converted".into(),
            Some(claude.id),
            Some(format!("same content as md #{}", claude.id))
        )
    );

    // The copy to convert put back unread too: the new copy takes it.
    let said = s.md_restore(root, &archive, claude.id, None).unwrap();
    assert_eq!(
        said,
        format!(
            "CLAUDE.md; md #{} app/CLAUDE.md, archived as its duplicate, is now the copy to convert",
            app.id
        )
    );
    assert_eq!(state(&s, app.id), ("pending".into(), None, None));
    let line = s.md_pending_line().unwrap().unwrap();
    assert!(
        line.contains(&format!("md #{} app/CLAUDE.md", app.id)),
        "{line}"
    );
}

/// #639: a copy of a content whose rows were all put back is archived to
/// convert, not as a duplicate of a row put back, which may never have
/// been converted (the row does not say). The same when the only row
/// still archived is put back between the scan and the archive. A
/// content converted and still archived keeps its copies as duplicates.
#[test]
fn a_copy_of_a_content_put_back_is_archived_to_convert() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    let text = "# Rules\n\n- Run the tests before a commit.\n";
    write(root, "AGENTS.md", text);
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let archive = root.join(".git").join("nomd").join("archive");
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    let agents = mdarchive::archive(&mut s, root, &archive, &found).unwrap()[0].clone();
    assert_eq!(
        s.md_restore(root, &archive, agents.id, Some("for another tool"))
            .unwrap(),
        "AGENTS.md"
    );

    // A copy for Claude Code, made from the file put back.
    write(root, "CLAUDE.md", text);
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    let action = |found: &[mdarchive::Found], p: &str| {
        found.iter().find(|f| f.path == p).unwrap().action.clone()
    };
    assert_eq!(action(&found, "CLAUDE.md"), Action::Archive);
    let claude = mdarchive::archive(&mut s, root, &archive, &found).unwrap()[0].clone();
    assert_eq!(claude.path, "CLAUDE.md");
    assert_eq!(state(&s, claude.id), ("pending".into(), None, None));
    let line = s.md_pending_line().unwrap().unwrap();
    assert!(
        line.contains(&format!("md #{} CLAUDE.md", claude.id)),
        "{line}"
    );

    // Named by the scan, put back before the archive: none left.
    write(root, "GEMINI.md", text);
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    assert_eq!(
        action(&found, "GEMINI.md"),
        Action::Duplicate(format!("md #{}", claude.id))
    );
    s.md_restore(root, &archive, claude.id, None).unwrap();
    let gemini = mdarchive::archive(&mut s, root, &archive, &found).unwrap()[0].clone();
    assert_eq!(gemini.path, "GEMINI.md");
    assert_eq!(state(&s, gemini.id), ("pending".into(), None, None));

    // Converted and still archived: a copy is its duplicate.
    classify_all(&mut s);
    s.md_part(&archive, gemini.id, 1).unwrap();
    s.md_done(gemini.id, "rule R1", false).unwrap();
    write(root, "docs/AGENTS.md", text);
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    assert_eq!(
        action(&found, "docs/AGENTS.md"),
        Action::Duplicate(format!("md #{}", gemini.id))
    );
    let docs = mdarchive::archive(&mut s, root, &archive, &found).unwrap()[0].clone();
    assert_eq!(
        state(&s, docs.id),
        (
            "converted".into(),
            Some(gemini.id),
            Some(format!("same content as md #{}", gemini.id))
        )
    );
    assert!(s.md_pending_line().unwrap().is_none());
}

/// #474, review: a file the scan found new, whose content another scan
/// (of another worktree) archives before its row is written, is that
/// one's duplicate: the content is read once.
#[test]
fn a_content_archived_by_another_scan_meanwhile_is_read_once() {
    common::out_of_git_env!();
    let one = tempfile::tempdir().unwrap();
    let two = tempfile::tempdir().unwrap();
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let archive = one.path().join(".git").join("nomd").join("archive");
    git(two.path(), &["init", "-q"]);
    write(
        two.path(),
        "AGENTS.md",
        "# Rules\n\n- Run the tests before a commit.\n",
    );
    let found = mdarchive::scan(&s, two.path(), &[]).unwrap();
    assert_eq!(found[0].action, Action::Archive);

    let first = copies(&mut s, one.path(), &archive, &["AGENTS.md"])[0].clone();
    let rows = mdarchive::archive(&mut s, two.path(), &archive, &found).unwrap();
    assert_eq!(
        state(&s, rows[0].id),
        (
            "converted".into(),
            Some(first.id),
            Some(format!("same content as md #{}", first.id))
        )
    );
    assert!(two.path().join("AGENTS.md").symlink_metadata().is_err());
    let pending: Vec<i64> = s
        .md_files(Some("pending"))
        .unwrap()
        .iter()
        .map(|r| r.id)
        .collect();
    assert_eq!(pending, [first.id]);
}

/// #474, three copies: the first duplicate takes the place of the first
/// copy put back, with its classification (the same text), and the other
/// points at it; put back in turn before its conversion, it hands the
/// conversion on to the last.
#[test]
fn with_three_copies_the_first_duplicate_takes_the_place_and_the_other_follows() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let archive = root.join(".git").join("nomd").join("archive");
    let rows = copies(
        &mut s,
        root,
        &archive,
        &["app/notes.md", "docs/notes.md", "notes.md"],
    );
    let (first, second, third) = (&rows[0], &rows[1], &rows[2]);
    s.md_classify(first.id, "decisions", "Why the tests run before a commit.")
        .unwrap();

    let said = s.md_restore(root, &archive, first.id, None).unwrap();
    assert_eq!(
        said,
        format!(
            "{}; md #{} {}, archived as its duplicate, is now the copy to convert",
            first.path, second.id, second.path
        )
    );
    assert_eq!(state(&s, second.id), ("pending".into(), None, None));
    let heir = s.md_file(second.id).unwrap();
    assert_eq!(
        (heir.category.as_deref(), heir.summary.as_deref()),
        (
            Some("decisions"),
            Some("Why the tests run before a commit.")
        )
    );
    assert_eq!(
        state(&s, third.id),
        (
            "converted".into(),
            Some(second.id),
            Some(format!("same content as md #{}", second.id))
        )
    );
    let pending: Vec<i64> = s
        .md_files(Some("pending"))
        .unwrap()
        .iter()
        .map(|r| r.id)
        .collect();
    assert_eq!(pending, [second.id]);

    let said = s.md_restore(root, &archive, second.id, None).unwrap();
    assert_eq!(
        said,
        format!(
            "{}; md #{} {}, archived as its duplicate, is now the copy to convert",
            second.path, third.id, third.path
        )
    );
    assert_eq!(state(&s, third.id), ("pending".into(), None, None));
    assert_eq!(state(&s, first.id).0, "restored");
    assert_eq!(state(&s, second.id).0, "restored");
    for r in [first, second] {
        assert!(root.join(&r.path).is_file(), "{}", r.path);
    }
    assert!(root.join(&third.path).symlink_metadata().is_err());

    // The last copy put back too: no one left to hand it to.
    assert_eq!(
        s.md_restore(root, &archive, third.id, None).unwrap(),
        third.path
    );
    assert!(s.md_pending_line().unwrap().is_none());
}

/// #474: a duplicate put back changes nothing in the others, and one put
/// back before is not handed the conversion: the first duplicate still
/// archived is.
#[test]
fn a_duplicate_put_back_hands_nothing_over_nor_is_handed_it() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let archive = root.join(".git").join("nomd").join("archive");
    let rows = copies(
        &mut s,
        root,
        &archive,
        &["AGENTS.md", "CLAUDE.md", "GEMINI.md"],
    );
    let (first, second, third) = (&rows[0], &rows[1], &rows[2]);
    let dup_of = |of: i64| {
        (
            "converted".to_owned(),
            Some(of),
            Some(format!("same content as md #{of}")),
        )
    };

    assert_eq!(
        s.md_restore(root, &archive, second.id, None).unwrap(),
        second.path
    );
    assert_eq!(state(&s, first.id), ("pending".into(), None, None));
    assert_eq!(state(&s, third.id), dup_of(first.id));
    let (status, of, _) = state(&s, second.id);
    assert_eq!((status.as_str(), of), ("restored", Some(first.id)));

    let said = s.md_restore(root, &archive, first.id, None).unwrap();
    assert_eq!(
        said,
        format!(
            "{}; md #{} {}, archived as its duplicate, is now the copy to convert",
            first.path, third.id, third.path
        )
    );
    assert_eq!(state(&s, third.id), ("pending".into(), None, None));
    let (status, of, _) = state(&s, second.id);
    assert_eq!((status.as_str(), of), ("restored", Some(first.id)));
}

/// #474: the first copy put back once converted hands nothing over: its
/// content is in the database, and its duplicates stay converted.
#[test]
fn the_first_copy_put_back_once_converted_hands_nothing_over() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let archive = root.join(".git").join("nomd").join("archive");
    let rows = copies(
        &mut s,
        root,
        &archive,
        &["AGENTS.md", "CLAUDE.md", "GEMINI.md"],
    );
    let first = &rows[0];
    s.md_part(&archive, first.id, 1).unwrap();
    s.md_done(first.id, "rule R1", false).unwrap();

    assert_eq!(
        s.md_restore(root, &archive, first.id, Some("for another tool"))
            .unwrap(),
        first.path
    );
    assert_eq!(
        state(&s, first.id),
        (
            "restored".into(),
            None,
            Some("rule R1; put back: for another tool".into())
        )
    );
    for dup in &rows[1..] {
        assert_eq!(
            state(&s, dup.id),
            (
                "converted".into(),
                Some(first.id),
                Some(format!("same content as md #{}", first.id))
            )
        );
        assert!(root.join(&dup.path).symlink_metadata().is_err());
    }
    assert!(s.md_pending_line().unwrap().is_none());
}

#[test]
fn the_conversion_goes_agent_files_first_then_by_category() {
    common::out_of_git_env!();
    // #136.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    write(root, "AGENTS.md", "# Agents\n\nUse the CLI.\n");
    write(root, "CLAUDE.md", "# Rules\n\n- Answer in Portuguese.\n");
    write(root, "app/CLAUDE.md", "# App rules\n\n- Keep it small.\n");
    write(root, "TODO.md", "# Backlog\n\n- [ ] Ship it.\n");
    write(
        root,
        "docs/history.md",
        "# History\n\n## Why SQLite\n\nOne file.\n\n```\n# not a heading\n```\n",
    );
    write(root, "notes.md", "# Style\n\n- Short commits.\n");
    write(root, "guide.md", "# Guide\n\nFor people.\n");

    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let archive = root.join(".git").join("nomd").join("archive");
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    let rows = mdarchive::archive(&mut s, root, &archive, &found).unwrap();
    let id = |p: &str| rows.iter().find(|r| r.path == p).unwrap().id;
    let order = |s: &Store| -> Vec<String> {
        let inv = mdarchive::inventory_text(&s.md_files(None).unwrap());
        inv.lines()
            .filter_map(|l| l.split_once(". md #"))
            .map(|(_, rest)| rest.split_whitespace().nth(2).unwrap().to_owned())
            .collect()
    };

    // The agent files first, those at the root before a folder's; the
    // others wait for the skim.
    assert_eq!(order(&s)[..3], ["AGENTS.md", "CLAUDE.md", "app/CLAUDE.md"]);
    let line = s.md_pending_line().unwrap().unwrap();
    assert!(line.contains("4 not classified yet"), "{line}");
    assert!(line.contains("`md_read` without an id"), "{line}");

    // The skim: outline (not what is inside a code block) and opening,
    // nothing counted as read.
    let skim = s.md_skim(&archive, id("docs/history.md")).unwrap();
    assert!(skim.contains("## Why SQLite"), "{skim}");
    assert!(!skim.contains("    8  # not a heading"), "{skim}");
    assert!(skim.contains("not counted as read"), "{skim}");
    assert!(
        s.md_file(id("docs/history.md"))
            .unwrap()
            .parts_read
            .is_empty()
    );

    // Classified: rules, decisions, todo, other, whatever the names say.
    s.md_classify(id("TODO.md"), "todo", "the backlog").unwrap();
    s.md_classify(id("docs/history.md"), "Decisions", "why\n SQLite")
        .unwrap();
    s.md_classify(id("notes.md"), "rules", "the commit style")
        .unwrap();
    s.md_classify(id("guide.md"), "other", "a user guide")
        .unwrap();
    assert!(s.md_classify(id("guide.md"), "epic", "x").is_err());
    assert!(s.md_classify(id("guide.md"), "other", "  ").is_err());
    assert_eq!(
        order(&s),
        [
            "AGENTS.md",
            "CLAUDE.md",
            "app/CLAUDE.md",
            "notes.md",
            "docs/history.md",
            "TODO.md",
            "guide.md"
        ]
    );
    let inv = mdarchive::inventory_text(&s.md_files(None).unwrap());
    assert!(inv.contains("decisions   docs/history.md"), "{inv}");
    assert!(inv.contains("why SQLite"), "{inv}");
    assert!(
        !s.md_pending_line()
            .unwrap()
            .unwrap()
            .contains("not classified")
    );

    // The last part of a file says which comes next.
    let end = s.md_part(&archive, id("AGENTS.md"), 1).unwrap();
    assert!(end.contains("Next in the order: md #"), "{end}");
    assert!(end.contains(" CLAUDE.md."), "{end}");
    s.md_done(id("AGENTS.md"), "rule R1", false).unwrap();
    assert!(s.md_classify(id("AGENTS.md"), "rules", "x").is_err());
    let inv = mdarchive::inventory_text(&s.md_files(None).unwrap());
    assert!(inv.contains("done:\n") && inv.contains("rule R1"), "{inv}");
}

/// #705: the order is enforced. A part is refused while a file of an
/// earlier step is open or one is not classified; a skim never is, nor a
/// file of the same step, one already converted, or by what an empty file
/// or a duplicate would hold. A file put back frees its step.
#[test]
fn a_part_is_refused_out_of_the_order_of_the_conversion() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    write(root, "AGENTS.md", "# Agents\n\nUse the CLI.\n");
    write(root, "app/CLAUDE.md", "# App\n\n- Keep it small.\n");
    write(root, "why.md", "# Why\n\nOne file.\n");
    write(root, "how.md", "# How\n\nIn parts.\n");
    write(root, "how-copy.md", "# How\n\nIn parts.\n");
    write(root, "TODO.md", "# Backlog\n\n- [ ] Ship it.\n");
    write(root, "README.md", "# App\n\nFor people.\n");
    write(root, "blank.md", "");

    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let archive = root.join(".git").join("nomd").join("archive");
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    let rows = mdarchive::archive(&mut s, root, &archive, &found).unwrap();
    let id = |p: &str| rows.iter().find(|r| r.path == p).unwrap().id;
    // The first copy of the two; the other is its duplicate.
    let how = id("how-copy.md");
    // An empty file left to convert by an older version holds no step.
    s.connection()
        .execute(
            "UPDATE md_files SET status = 'pending', note = NULL, done_at = NULL WHERE id = ?1",
            [id("blank.md")],
        )
        .unwrap();
    let refused = |s: &mut Store, id: i64| {
        let err = s.md_part(&archive, id, 1).unwrap_err().to_string();
        assert!(s.md_file(id).unwrap().parts_read.is_empty(), "{err}");
        err
    };
    let says = |s: &Store, step: &str| {
        let line = s.md_pending_line().unwrap().unwrap();
        let inv = mdarchive::inventory_text(&s.md_files(None).unwrap());
        for text in [line, inv] {
            assert!(text.contains(&format!("Step now: {step}")), "{text}");
            assert!(text.contains("the order is enforced"), "{text}");
        }
    };

    // The agent files first, both at once.
    says(&s, "AGENTS.md and CLAUDE.md, 2 file(s)");
    let err = refused(&mut s, id("why.md"));
    assert!(
        err.contains(&format!("md #{} AGENTS.md", id("AGENTS.md")))
            && err.contains(&format!("md #{} app/CLAUDE.md", id("app/CLAUDE.md")))
            && err.contains(&format!("Read md #{} next", id("AGENTS.md"))),
        "{err}"
    );
    s.md_part(&archive, id("app/CLAUDE.md"), 1).unwrap();
    s.md_part(&archive, id("AGENTS.md"), 1).unwrap();
    s.md_done(id("app/CLAUDE.md"), "rule R1", false).unwrap();
    let end = s.md_part(&archive, id("AGENTS.md"), 1).unwrap();
    assert!(end.contains("Next in the order: classify"), "{end}");
    s.md_done(id("AGENTS.md"), "rule R2", false).unwrap();

    // Then nothing until all are classified, but the skim, and what is
    // converted already.
    s.md_classify(id("why.md"), "decisions", "why").unwrap();
    s.md_classify(how, "decisions", "how").unwrap();
    s.md_classify(id("TODO.md"), "todo", "the backlog").unwrap();
    says(&s, "classification, 1 file(s)");
    for p in ["why.md", "README.md"] {
        let err = refused(&mut s, id(p));
        assert!(
            err.contains(&format!("md #{} README.md", id("README.md")))
                && err.contains("md_classify")
                && !err.contains("blank.md"),
            "{err}"
        );
    }
    s.md_skim(&archive, id("README.md")).unwrap();
    s.md_part(&archive, id("AGENTS.md"), 1).unwrap();
    s.md_classify(id("README.md"), "other", "for people")
        .unwrap();

    // The files of a step at once, a later step's not before.
    says(&s, "decisions, 2 file(s)");
    let end = s.md_part(&archive, id("why.md"), 1).unwrap();
    assert!(end.contains("Step now: decisions, 2 file(s)"), "{end}");
    s.md_part(&archive, how, 1).unwrap();
    s.md_done(how, "a note", false).unwrap();
    for p in ["TODO.md", "README.md"] {
        let err = refused(&mut s, id(p));
        assert!(
            err.contains(&format!("still has open: md #{} why.md.", id("why.md"))),
            "{err}"
        );
        s.md_skim(&archive, id(p)).unwrap();
    }

    // Put back, a file frees its step.
    s.md_restore(root, &archive, id("why.md"), None).unwrap();
    says(&s, "todo, 1 file(s)");
    refused(&mut s, id("README.md"));
    s.md_part(&archive, id("TODO.md"), 1).unwrap();
    s.md_done(id("TODO.md"), "a task", false).unwrap();
    s.md_part(&archive, id("README.md"), 1).unwrap();
}

/// #275: a byte order mark at the start of a file hides its first heading
/// neither from the skim nor from what the parts fall under; the archived
/// copy keeps it, and so does the file put back.
#[test]
fn a_byte_order_mark_hides_no_heading_and_the_archive_keeps_it() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    let text = format!("\u{feff}{}", document());
    write(root, "notes.md", &text);

    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let archive = root.join(".git").join("nomd").join("archive");
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    let rows = mdarchive::archive(&mut s, root, &archive, &found).unwrap();
    let f = &rows[0];
    assert_eq!(f.parts, split_parts(&document(), PART_CHARS).len() as i64);
    assert!(f.parts > 1, "{}", f.parts);

    let skim = s.md_skim(&archive, f.id).unwrap();
    assert!(skim.contains("    1  # Project notes"), "{skim}");
    classify_all(&mut s);
    let first = s.md_part(&archive, f.id, 1).unwrap();
    assert!(!first.contains('\u{feff}'), "{first}");
    let second = s.md_part(&archive, f.id, 2).unwrap();
    assert!(
        second.contains("; under: # Project notes > ## "),
        "{second}"
    );

    s.md_restore(root, &archive, f.id, None).unwrap();
    assert_eq!(
        std::fs::read_to_string(root.join("notes.md")).unwrap(),
        text
    );
}

/// `text` in UTF-16 with its byte order mark, little or big endian.
fn utf16(text: &str, little: bool) -> Vec<u8> {
    std::iter::once(0xFEFF)
        .chain(text.encode_utf16())
        .flat_map(|u| {
            if little {
                u.to_le_bytes()
            } else {
                u.to_be_bytes()
            }
        })
        .collect()
}

/// #351: UTF-8 and UTF-16 with a byte order mark read whole; bytes that
/// are not UTF-8 (CP1252) and NUL characters (UTF-16 with no byte order
/// mark) are said, with where.
#[test]
fn decode_reads_utf16_and_says_what_is_not_text() {
    let whole = |raw: &[u8]| {
        let t = mdarchive::decode(raw);
        assert_eq!(t.lost, None, "{raw:?}");
        t.text
    };
    let text = "# Decisões\r\n\r\n- ação\r\n";
    assert_eq!(whole(text.as_bytes()), text);
    assert_eq!(whole(format!("\u{feff}{text}").as_bytes()), text);
    assert_eq!(whole(&utf16(text, true)), text);
    assert_eq!(whole(&utf16(text, false)), text);
    assert_eq!(whole(&utf16("𝄞 clef\n", true)), "𝄞 clef\n");
    assert_eq!(whole(b""), "");

    // CP1252: "ação" on line 3.
    let cp = b"# Notes\n\n- a\xe7\xe3o\n";
    let t = mdarchive::decode(cp);
    assert_eq!(t.text, "# Notes\n\n- a\u{fffd}\u{fffd}o\n");
    assert_eq!(
        t.lost.as_deref(),
        Some("not UTF-8: byte 0xE7 on line 3, and 1 more (CP1252 or Latin-1?)")
    );

    // UTF-16LE with no byte order mark passes for UTF-8 with NULs.
    let no_bom: Vec<u8> = "# A\nb\n"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let t = mdarchive::decode(&no_bom);
    assert!(
        t.lost
            .as_deref()
            .is_some_and(|w| w.starts_with("NUL characters, the first on line 1")),
        "{:?}",
        t.lost
    );

    // An unpaired surrogate on line 2, and an odd last byte.
    let mut bad = utf16("a\nb", true);
    bad.extend_from_slice(&0xD800u16.to_le_bytes());
    bad.push(b'c');
    let t = mdarchive::decode(&bad);
    assert_eq!(t.text, "a\nb\u{fffd}\u{fffd}");
    assert_eq!(
        t.lost.as_deref(),
        Some("not UTF-16LE: a unit that is not text on line 2, and 1 more")
    );
}

/// #351: a file in UTF-16 (the `>` of Windows PowerShell 5.1) is archived
/// as it is and read as text, its lines and parts counted on the text; a
/// file in CP1252 stays in the worktree with the reason, and once saved
/// as UTF-8 a scan archives it.
#[test]
fn a_utf16_file_reads_as_text_and_one_not_utf8_stays_with_the_reason() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    let doc = document().replace('\n', "\r\n");
    let raw = utf16(&format!("# Decisões\r\n\r\n{doc}"), true);
    std::fs::write(root.join("notas.md"), &raw).unwrap();
    std::fs::write(root.join("cp.md"), b"# Notes\n\n- a\xe7\xe3o\n").unwrap();

    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let archive = root.join(".git").join("nomd").join("archive");
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    let cp = found.iter().find(|f| f.path == "cp.md").unwrap();
    assert_eq!(
        cp.action,
        Action::Keep(
            "not UTF-8: byte 0xE7 on line 3, and 1 more (CP1252 or Latin-1?); \
             save it as UTF-8 and scan again"
                .into()
        )
    );
    let notas = found.iter().find(|f| f.path == "notas.md").unwrap();
    assert_eq!(notas.action, Action::Archive);
    assert_eq!(notas.lines, doc.lines().count() + 2);
    assert_eq!(notas.bytes, raw.len() as u64);

    let rows = mdarchive::archive(&mut s, root, &archive, &found).unwrap();
    assert_eq!(rows.len(), 1);
    assert!(root.join("cp.md").is_file(), "kept where it is");
    let f = &rows[0];
    assert!(f.parts > 1, "{}", f.parts);
    classify_all(&mut s);
    let first = s.md_part(&archive, f.id, 1).unwrap();
    assert!(
        first.contains("lines 1-") && first.contains("\n\n# Decisões\r\n"),
        "{first}"
    );
    assert!(
        !first.contains('\0') && !first.contains('\u{fffd}') && !first.contains("warning"),
        "{first}"
    );
    let skim = s.md_skim(&archive, f.id).unwrap();
    assert!(
        skim.contains("    1  # Decisões") && skim.contains("    3  # Project notes"),
        "{skim}"
    );
    for k in 2..=f.parts {
        s.md_part(&archive, f.id, k).unwrap();
    }
    s.md_done(f.id, "decisions, into items", false).unwrap();

    // Put back, it is the same bytes.
    s.md_restore(root, &archive, f.id, None).unwrap();
    assert_eq!(std::fs::read(root.join("notas.md")).unwrap(), raw);

    // Saved as UTF-8, the CP1252 file goes.
    std::fs::write(root.join("cp.md"), "# Notes\n\n- ação\n").unwrap();
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    let cp = found.iter().find(|f| f.path == "cp.md").unwrap();
    assert_eq!(cp.action, Action::Archive);
}

/// #351: a file that does not read whole but was archived anyway (by a
/// version before the scan kept such files) is read with a warning that
/// says why and how to read it whole, in each part and in the skim.
#[test]
fn a_file_archived_before_that_is_not_utf8_reads_with_a_warning() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    let raw = b"# Notes\n\n- a\xe7\xe3o\n";
    std::fs::write(root.join("cp.md"), raw).unwrap();

    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let archive = root.join(".git").join("nomd").join("archive");
    // As an older scan found it: to archive.
    let mut found = mdarchive::scan(&s, root, &[]).unwrap();
    assert!(matches!(found[0].action, Action::Keep(_)));
    found[0].action = Action::Archive;
    let rows = mdarchive::archive(&mut s, root, &archive, &found).unwrap();
    let id = rows[0].id;

    let warning = format!(
        "(warning: md #{id}: not UTF-8: byte 0xE7 on line 3, and 1 more (CP1252 or \
         Latin-1?). What is not text in it reads as U+FFFD or NUL here; the archived copy \
         keeps the bytes. Before converting it, tell the user: put back (`nomd md restore \
         {id}`), saved as UTF-8 and scanned again, it reads whole.)"
    );
    classify_all(&mut s);
    let part = s.md_part(&archive, id, 1).unwrap();
    assert!(
        part.contains(&format!("{warning}\n\n# Notes\n\n- a\u{fffd}\u{fffd}o\n")),
        "{part}"
    );
    let skim = s.md_skim(&archive, id).unwrap();
    assert!(
        skim.contains(&format!("\n\n{warning}\n\noutline:")),
        "{skim}"
    );
}

/// A symbolic link at `link` to `target`, or `false` where this machine
/// cannot make one: Windows without the privilege (os error 1314, no
/// Developer Mode), where the test is skipped. Anywhere else a failure
/// fails the test.
fn symlink(target: &Path, link: &Path, dir: bool) -> bool {
    #[cfg(unix)]
    {
        let _ = dir;
        std::os::unix::fs::symlink(target, link)
            .unwrap_or_else(|e| panic!("symlink {}: {e}", link.display()));
        true
    }
    #[cfg(windows)]
    {
        let made = if dir {
            std::os::windows::fs::symlink_dir(target, link)
        } else {
            std::os::windows::fs::symlink_file(target, link)
        };
        match made {
            Ok(()) => true,
            Err(e) if e.raw_os_error() == Some(1314) => {
                eprintln!("skipped: this Windows cannot make a symbolic link ({e})");
                false
            }
            Err(e) => panic!("symlink {}: {e}", link.display()),
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (target, link, dir);
        false
    }
}

fn is_link(path: &Path) -> bool {
    path.symlink_metadata()
        .is_ok_and(|m| m.file_type().is_symlink())
}

#[test]
fn a_symbolic_link_is_archived_by_its_content_and_leaves_the_worktree() {
    common::out_of_git_env!();
    // #273: AGENTS.md -> CLAUDE.md, the common case. The link came first
    // and was moved; from the archive it pointed to a CLAUDE.md not there
    // yet, and the archive stopped with the link gone and no row.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    write(
        root,
        "CLAUDE.md",
        "# Rules\n\n- Run the tests before a commit.\n",
    );
    if !symlink(Path::new("CLAUDE.md"), &root.join("AGENTS.md"), false) {
        return;
    }
    // A link to a live file out of the project.
    let outside = tempfile::tempdir().unwrap();
    write(
        outside.path(),
        "shared.md",
        "# Shared\n\nFor every project.\n",
    );
    assert!(symlink(
        &outside.path().join("shared.md"),
        &root.join("shared.md"),
        false
    ));

    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let archive = root.join(".git").join("nomd").join("archive");
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    let get = |p: &str| found.iter().find(|f| f.path == p).unwrap();
    let agents = get("AGENTS.md");
    assert_eq!(agents.link.as_deref(), Some("CLAUDE.md"));
    assert_eq!(agents.action, Action::Archive);
    assert_eq!(get("CLAUDE.md").link, None);
    assert_eq!(
        get("CLAUDE.md").action,
        Action::Duplicate("AGENTS.md".into())
    );
    assert!(get("shared.md").link.is_some());

    // What the archive before #273 left there: the link itself, moved.
    // Left as it is, never written through: each copy goes into a folder
    // of its own (#474).
    let old = archive.join(&agents.sha256[..12]).join("AGENTS.md");
    std::fs::create_dir_all(old.parent().unwrap()).unwrap();
    assert!(symlink(Path::new("CLAUDE.md"), &old, false));

    let rows = mdarchive::archive(&mut s, root, &archive, &found).unwrap();
    assert_eq!(rows.len(), 3);
    for p in ["AGENTS.md", "CLAUDE.md", "shared.md"] {
        assert!(
            root.join(p).symlink_metadata().is_err(),
            "{p} left the worktree"
        );
    }
    for r in &rows {
        let copy = archive.join(&r.archive_path);
        assert!(
            !is_link(&copy) && copy.is_file(),
            "{} archived as a file of its own",
            r.path
        );
    }
    assert!(is_link(&old), "what was there before is left as it is");
    assert!(
        outside.path().join("shared.md").is_file(),
        "what a link points to stays"
    );
    let row = |p: &str| rows.iter().find(|r| r.path == p).unwrap();
    let a = row("AGENTS.md");
    assert_eq!(a.status, "pending");
    assert_eq!(
        (
            row("CLAUDE.md").status.as_str(),
            row("CLAUDE.md").duplicate_of
        ),
        ("converted", Some(a.id))
    );
    assert!(
        s.md_part(&archive, a.id, 1)
            .unwrap()
            .contains("Run the tests")
    );
    // Its step closed, the next one is read (#705).
    s.md_done(a.id, "rule R1", false).unwrap();
    s.md_classify(row("shared.md").id, "other", "shared")
        .unwrap();
    // The live file changes: the archived copy does not follow it.
    write(outside.path(), "shared.md", "changed\n");
    assert!(
        s.md_part(&archive, row("shared.md").id, 1)
            .unwrap()
            .contains("For every project")
    );

    // Put back, it comes back as a file.
    s.md_restore(root, &archive, a.id, None).unwrap();
    let back = root.join("AGENTS.md");
    assert!(!is_link(&back));
    assert_eq!(
        std::fs::read_to_string(back).unwrap(),
        "# Rules\n\n- Run the tests before a commit.\n"
    );
}

#[test]
fn a_symbolic_link_that_cannot_be_archived_stays_with_nothing_recorded() {
    common::out_of_git_env!();
    // #273: whatever fails, the link is still in the worktree, and
    // nothing in the archive or in md_files.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    write(
        root,
        "CLAUDE.md",
        "# Rules\n\n- Run the tests before a commit.\n",
    );
    if !symlink(Path::new("CLAUDE.md"), &root.join("AGENTS.md"), false) {
        return;
    }
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let archive = root.join(".git").join("nomd").join("archive");
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    let copied = || {
        !copies_of(
            &archive,
            "AGENTS.md",
            "# Rules\n\n- Run the tests before a commit.\n",
        )
        .is_empty()
    };

    // What it points to changed since the scan.
    write(root, "CLAUDE.md", "# Rules\n\n- Something else.\n");
    let err = mdarchive::archive(&mut s, root, &archive, &found)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("AGENTS.md") && err.contains("changed since the scan"),
        "{err}"
    );
    assert!(is_link(&root.join("AGENTS.md")));
    assert!(!copied());
    assert!(s.md_files(None).unwrap().is_empty());

    // What it points to is gone.
    std::fs::remove_file(root.join("CLAUDE.md")).unwrap();
    let err = mdarchive::archive(&mut s, root, &archive, &found)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("AGENTS.md") && err.contains("cannot read"),
        "{err}"
    );
    assert!(is_link(&root.join("AGENTS.md")));
    assert!(!copied());
    assert!(s.md_files(None).unwrap().is_empty());
}

#[test]
fn a_restore_is_refused_where_a_symbolic_link_is_even_one_pointing_nowhere() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    write(
        root,
        "CLAUDE.md",
        "# Rules\n\n- Run the tests before a commit.\n",
    );
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let archive = root.join(".git").join("nomd").join("archive");
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    let rows = mdarchive::archive(&mut s, root, &archive, &found).unwrap();
    if !symlink(Path::new("elsewhere.md"), &root.join("CLAUDE.md"), false) {
        return;
    }
    let err = s
        .md_restore(root, &archive, rows[0].id, None)
        .unwrap_err()
        .to_string();
    assert!(err.contains("exists again"), "{err}");
    assert!(
        root.join("elsewhere.md").symlink_metadata().is_err(),
        "not written where the link points"
    );
}

/// Whether the temporary folder `dir` is in a git worktree, where what a
/// test asks of a folder outside git cannot be seen: said, and skipped.
fn skipped_in_git(dir: &Path) -> bool {
    let inside = nomd_core::git::info(dir).is_some();
    if inside {
        eprintln!("skipped: the temporary folder is inside a git worktree");
    }
    inside
}

#[test]
fn outside_git_a_folder_link_is_not_followed_and_a_dangling_link_is_left_out() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    if skipped_in_git(root) {
        return;
    }
    write(root, "notes.md", "# Notes\n");
    let other = tempfile::tempdir().unwrap();
    write(other.path(), "theirs.md", "# Another project\n");
    if !symlink(other.path(), &root.join("docs"), true) {
        return;
    }
    // A loop: followed, the walk would never end.
    assert!(symlink(root, &root.join("again"), true));
    assert!(symlink(
        Path::new("missing.md"),
        &root.join("dangling.md"),
        false
    ));

    let s = Store::open_in_memory(Actor::default()).unwrap();
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    let paths: Vec<&str> = found.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["notes.md"]);
}

/// #357: outside git nothing says what is ignored, so the walk leaves out
/// the hidden folders but `.claude`, `target` and `node_modules`, at any
/// depth, and gives the rest in order.
#[test]
fn outside_git_the_walk_leaves_out_hidden_and_build_folders() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    if skipped_in_git(root) {
        return;
    }
    for path in [
        "TODO.md",
        "docs/api/ação.md",
        "docs/targets/a.md",
        ".claude/CLAUDE.md",
        "pkg/.claude/rules/db.md",
        ".hidden.md",
        // Left out.
        ".venv/a.md",
        "pkg/.cache/a.md",
        "target/doc/a.md",
        "pkg/target/a.md",
        "node_modules/x/README.md",
        "pkg/node_modules/x/README.md",
        "docs/plain.txt",
    ] {
        write(root, path, &format!("# {path}\n"));
    }
    let s = Store::open_in_memory(Actor::default()).unwrap();
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    let paths: Vec<&str> = found.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(
        paths,
        [
            ".claude/CLAUDE.md",
            ".hidden.md",
            "TODO.md",
            "docs/api/ação.md",
            "docs/targets/a.md",
            "pkg/.claude/rules/db.md",
        ]
    );
}

/// The copies of `path` (content `text`) in `archive`: each in a folder of
/// its own under the first 12 of its SHA-256 (#474).
fn copies_of(archive: &Path, path: &str, text: &str) -> Vec<std::path::PathBuf> {
    let top = archive.join(&mdarchive::sha256_hex(text.as_bytes())[..12]);
    let Ok(own) = top.read_dir() else {
        return Vec::new();
    };
    own.map(|d| d.unwrap().path().join(path))
        .filter(|p| p.symlink_metadata().is_ok())
        .collect()
}

/// The one copy of `path` (content `text`) in `archive`.
fn copy_of(archive: &Path, path: &str, text: &str) -> std::path::PathBuf {
    let mut all = copies_of(archive, path, text);
    assert_eq!(all.len(), 1, "{all:?}");
    all.pop().unwrap()
}

/// #415: a file leaves the worktree only once its copy is checked and
/// recorded. A failure stops the archive at that file, left in place
/// with nothing recorded and nothing in the archive; those before it stay
/// archived, and a later scan archives the rest.
#[test]
fn a_file_that_cannot_be_recorded_stays_in_the_worktree_with_nothing_archived() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    write(root, "a.md", "# A\n");
    write(root, "b.md", "# B\n");
    write(root, "c.md", "# C\n");
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let archive = root.join(".git").join("nomd").join("archive");
    // The INSERT of b.md fails, as a busy or full database would.
    s.connection()
        .execute_batch(
            "CREATE TEMP TRIGGER no_b BEFORE INSERT ON md_files WHEN NEW.path = 'b.md'
             BEGIN SELECT RAISE(ABORT, 'database is locked'); END;",
        )
        .unwrap();
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    let err = mdarchive::archive(&mut s, root, &archive, &found)
        .unwrap_err()
        .to_string();
    assert!(
        err.starts_with("b.md: cannot record it (database is locked)")
            && err.contains("left in place")
            && err.contains("1 file(s) archived before it"),
        "{err}"
    );
    assert_eq!(std::fs::read_to_string(root.join("b.md")).unwrap(), "# B\n");
    assert!(copies_of(&archive, "b.md", "# B\n").is_empty());
    assert!(root.join("c.md").is_file(), "the archive stopped at b.md");
    let rows = s.md_files(None).unwrap();
    assert_eq!(
        rows.iter().map(|r| r.path.as_str()).collect::<Vec<_>>(),
        ["a.md"]
    );
    assert!(!root.join("a.md").exists());

    s.connection().execute_batch("DROP TRIGGER no_b").unwrap();
    let again = mdarchive::scan(&s, root, &[]).unwrap();
    assert_eq!(
        again.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(),
        ["b.md", "c.md"]
    );
    mdarchive::archive(&mut s, root, &archive, &again).unwrap();
    assert!(!root.join("b.md").exists() && !root.join("c.md").exists());
    assert_eq!(s.md_files(Some("pending")).unwrap().len(), 3);
}

#[test]
fn a_file_changed_since_the_scan_or_whose_copy_cannot_be_written_stays_in_place() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    write(root, "notes.md", "# Notes\n");
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let archive = root.join(".git").join("nomd").join("archive");
    let found = mdarchive::scan(&s, root, &[]).unwrap();

    write(root, "notes.md", "# Notes\n\n- edited since the scan\n");
    let err = mdarchive::archive(&mut s, root, &archive, &found)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("notes.md: it changed since the scan; left in place"),
        "{err}"
    );
    assert!(
        std::fs::read_to_string(root.join("notes.md"))
            .unwrap()
            .contains("edited")
    );
    assert!(copies_of(&archive, "notes.md", "# Notes\n").is_empty());
    assert!(s.md_files(None).unwrap().is_empty());

    // A file where the folder of its copies goes: no copy is written.
    write(root, "notes.md", "# Notes\n");
    let top = archive.join(&found[0].sha256[..12]);
    std::fs::create_dir_all(&archive).unwrap();
    std::fs::write(&top, "").unwrap();
    let err = mdarchive::archive(&mut s, root, &archive, &found)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("notes.md: cannot write its copy in the archive"),
        "{err}"
    );
    assert!(root.join("notes.md").is_file() && top.is_file());
    assert!(s.md_files(None).unwrap().is_empty());
}

/// Makes removing `path` fail: on Windows a handle that does not share
/// deletion, on Unix a read-only folder (`None` where that does not
/// stop it, as for root). Undone when the guard drops.
struct Unremovable {
    #[cfg(windows)]
    _held: std::fs::File,
    #[cfg(unix)]
    folder: std::path::PathBuf,
}

impl Unremovable {
    fn new(path: &Path) -> Option<Self> {
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            const FILE_SHARE_READ: u32 = 1;
            let held = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ)
                .open(path)
                .unwrap();
            Some(Self { _held: held })
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let folder = path.parent().unwrap().to_path_buf();
            std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o555)).unwrap();
            let guard = Self { folder };
            let probe = guard.folder.join("probe");
            if std::fs::write(&probe, "").is_ok() {
                let _ = std::fs::remove_file(probe);
                eprintln!("skipped: a read-only folder does not stop this user");
                return None;
            }
            Some(guard)
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = path;
            None
        }
    }
}

#[cfg(unix)]
impl Drop for Unremovable {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&self.folder, std::fs::Permissions::from_mode(0o755));
    }
}

#[test]
fn a_file_that_cannot_be_removed_stays_with_nothing_recorded() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    write(root, "docs/notes.md", "# Notes\n");
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let archive = root.join(".git").join("nomd").join("archive");
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    let Some(held) = Unremovable::new(&root.join("docs/notes.md")) else {
        return;
    };
    let err = mdarchive::archive(&mut s, root, &archive, &found)
        .unwrap_err()
        .to_string();
    drop(held);
    assert!(
        err.contains("docs/notes.md: cannot remove it from the worktree")
            && err.contains("left in place"),
        "{err}"
    );
    assert!(root.join("docs/notes.md").is_file());
    assert!(copies_of(&archive, "docs/notes.md", "# Notes\n").is_empty());
    assert!(s.md_files(None).unwrap().is_empty());
}

/// #415: a restore that cannot be recorded leaves nothing in the
/// worktree, and one whose copy cannot be put back changes no row.
#[test]
fn a_restore_changes_the_row_and_the_worktree_together() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    write(root, "notes.md", "# Notes\n");
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let archive = root.join(".git").join("nomd").join("archive");
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    let id = mdarchive::archive(&mut s, root, &archive, &found).unwrap()[0].id;

    s.connection()
        .execute_batch(
            "CREATE TEMP TRIGGER no_restore BEFORE UPDATE ON md_files
             BEGIN SELECT RAISE(ABORT, 'database is locked'); END;",
        )
        .unwrap();
    let err = s
        .md_restore(root, &archive, id, Some("for people"))
        .unwrap_err()
        .to_string();
    assert!(err.contains("database is locked"), "{err}");
    assert!(root.join("notes.md").symlink_metadata().is_err());
    assert_eq!(s.md_file(id).unwrap().status, "pending");
    s.connection()
        .execute_batch("DROP TRIGGER no_restore")
        .unwrap();

    let copy = archive.join(s.md_file(id).unwrap().archive_path);
    std::fs::rename(&copy, root.join("elsewhere")).unwrap();
    let err = s
        .md_restore(root, &archive, id, None)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("cannot put notes.md back") && err.contains("still archived"),
        "{err}"
    );
    assert!(root.join("notes.md").symlink_metadata().is_err());
    assert_eq!(s.md_file(id).unwrap().status, "pending");

    std::fs::rename(root.join("elsewhere"), &copy).unwrap();
    s.md_restore(root, &archive, id, Some("for people"))
        .unwrap();
    assert_eq!(s.md_file(id).unwrap().status, "restored");
    assert!(root.join("notes.md").is_file());
}

/// #724: an archived copy changed since is not put back as if it were the
/// original: no file, no folder made for it, the row as it was. With the
/// file as archived at its path already, the copy is not needed.
#[test]
fn a_changed_archived_copy_is_not_put_back() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    write(root, "docs/notes.md", "# Notes\n");
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let archive = root.join(".git").join("nomd").join("archive");
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    let id = mdarchive::archive(&mut s, root, &archive, &found).unwrap()[0].id;
    let copy = archive.join(s.md_file(id).unwrap().archive_path);
    let docs = root.join("docs");
    if docs.exists() {
        std::fs::remove_dir(&docs).unwrap();
    }

    std::fs::write(&copy, "# Changed\n").unwrap();
    let err = s
        .md_restore(root, &archive, id, None)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("changed since it was archived (checksum)") && err.contains("still archived"),
        "{err}"
    );
    assert!(!docs.exists());
    assert_eq!(s.md_file(id).unwrap().status, "pending");
    assert_eq!(std::fs::read_to_string(&copy).unwrap(), "# Changed\n");

    write(root, "docs/notes.md", "# Notes\n");
    let said = s.md_restore(root, &archive, id, None).unwrap();
    assert_eq!(said, "docs/notes.md (it was there already, as archived)");
    assert_eq!(s.md_file(id).unwrap().status, "restored");
}

/// #348: a converted file put back keeps what it became, when and by which
/// session; the reason it goes back comes after. A file never converted
/// gets the reason alone, and the date and session of the put back.
#[test]
fn a_converted_file_put_back_keeps_what_it_became() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    write(root, "README.md", "# The project\n");
    write(root, "TODO.md", "- [ ] Ship it\n");
    write(root, "docs/TODO.md", "- [ ] Ship it\n");
    write(root, "notes.md", "# Notes\n");
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let archive = root.join(".git").join("nomd").join("archive");
    let converting = s.start_session(Some("converting")).unwrap();
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    let rows = mdarchive::archive(&mut s, root, &archive, &found).unwrap();
    let id = |p: &str| rows.iter().find(|r| r.path == p).unwrap().id;
    let (readme, notes) = (id("README.md"), id("notes.md"));
    // One of the two TODO.md is the other's duplicate.
    let copy = rows.iter().find(|r| r.duplicate_of.is_some()).unwrap();
    let (copy, todo) = (copy.id, copy.duplicate_of.unwrap());
    classify_all(&mut s);
    s.md_part(&archive, readme, 1).unwrap();
    s.md_done(readme, "brief and notes #40-#42", false).unwrap();
    s.md_part(&archive, todo, 1).unwrap();
    s.md_done(todo, "task #7", false).unwrap();
    let session = |s: &Store, id: i64| -> Option<i64> {
        s.connection()
            .query_row("SELECT session_id FROM md_files WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .unwrap()
    };
    let before = |id: i64| s.md_file(id).unwrap().done_at;
    let (readme_at, todo_at, copy_at) = (before(readme), before(todo), before(copy));

    let restoring = s.start_session(Some("restoring")).unwrap();
    assert_ne!(converting, restoring);
    for (id, note) in [
        (readme, None),
        (todo, Some("  the user wants it back ")),
        (copy, None),
        (notes, Some("for people")),
    ] {
        s.md_restore(root, &archive, id, note).unwrap();
    }
    let row = |id: i64| s.md_file(id).unwrap();
    let r = row(readme);
    assert_eq!(r.status, "restored");
    assert_eq!(r.note.as_deref(), Some("brief and notes #40-#42"));
    assert_eq!(
        (r.done_at, session(&s, readme)),
        (readme_at, Some(converting))
    );
    let t = row(todo);
    assert_eq!(
        t.note.as_deref(),
        Some("task #7; put back: the user wants it back")
    );
    assert_eq!((t.done_at, session(&s, todo)), (todo_at, Some(converting)));
    // A duplicate was converted when archived.
    let c = row(copy);
    assert_eq!(c.note, Some(format!("same content as md #{todo}")));
    assert_eq!((c.done_at, session(&s, copy)), (copy_at, Some(converting)));
    let n = row(notes);
    assert_eq!(n.note.as_deref(), Some("for people"));
    assert!(n.done_at.is_some());
    assert_eq!(session(&s, notes), Some(restoring));

    let inv = mdarchive::inventory_text(&s.md_files(None).unwrap());
    assert!(
        inv.lines().any(|l| l.contains("restored")
            && l.contains("README.md")
            && l.ends_with("brief and notes #40-#42")),
        "{inv}"
    );
}

/// #415: `nomd verify` compares the rows with the archive: a copy gone,
/// a copy changed, a file with no row. Only the archive's layout is
/// looked into.
#[test]
fn verify_compares_the_inventory_with_the_archive() {
    common::out_of_git_env!();
    use nomd_core::verify::{Severity, VerifyOptions};
    let full = VerifyOptions {
        full: true,
        fix: false,
    };
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    write(root, "a.md", "# A\n");
    write(root, "b.md", "# B\n");
    write(root, "docs/c.md", "# C\n");
    let db = tempfile::tempdir().unwrap();
    let mut s = Store::open(&db.path().join("state.db"), Actor::default()).unwrap();
    let archive = s.md_archive_dir().unwrap();
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    let rows = mdarchive::archive(&mut s, root, &archive, &found).unwrap();
    let md = |s: &mut Store| -> Vec<String> {
        s.verify(None, full)
            .unwrap()
            .into_iter()
            .filter(|f| f.check == "md archive")
            .inspect(|f| assert_eq!(f.severity, Severity::Warning))
            .map(|f| f.message)
            .collect()
    };
    write(&archive, "README.txt", "not of the layout\n");
    assert_eq!(md(&mut s), Vec::<String>::new());

    let id = |p: &str| rows.iter().find(|r| r.path == p).unwrap().id;
    std::fs::remove_file(copy_of(&archive, "a.md", "# A\n")).unwrap();
    std::fs::write(copy_of(&archive, "b.md", "# B\n"), "# B, edited\n").unwrap();
    write(&archive, "0123456789ab/docs/lost.md", "# Lost\n");
    let found = md(&mut s);
    assert_eq!(found.len(), 3, "{found:?}");
    assert!(
        found[0].contains("copy is gone")
            && found[0].ends_with(&format!("md #{} a.md", id("a.md"))),
        "{}",
        found[0]
    );
    assert!(
        found[1].contains("no longer match")
            && found[1].ends_with(&format!("md #{} b.md", id("b.md"))),
        "{}",
        found[1]
    );
    assert!(
        found[2].contains("no row") && found[2].contains("0123456789ab/docs/lost.md"),
        "{}",
        found[2]
    );
    assert!(!found.iter().any(|m| m.contains("c.md")), "{found:?}");
}

/// A repository on `main` at `root`, with a tracked `CLAUDE.md` committed:
/// one commit, for worktrees (#421).
fn repo_with_rules(root: &Path) {
    std::fs::create_dir_all(root).unwrap();
    git(root, &["init", "-q", "-b", "main"]);
    git(root, &["config", "user.name", "t"]);
    git(root, &["config", "user.email", "t@example.invalid"]);
    write(
        root,
        "CLAUDE.md",
        "# Rules\n\n- Run the tests before a commit.\n",
    );
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "rules"]);
}

/// #421: the inventory is one for every worktree, as the database is, and
/// a file's path is relative to the worktree it was archived from. Asked
/// back from another worktree it goes into that one, untracked or tracked
/// (the other worktree's own copy of a tracked file is no reason to
/// refuse), and the answer says where; asked again, from there too, it is
/// refused and nothing is written. From the worktree it came from,
/// however its root is written (on Windows, `\\?\` and another case too),
/// the path alone. A row from before v28, with no worktree, goes into the
/// one asking, as before.
#[test]
fn a_file_goes_back_into_the_worktree_it_was_archived_from() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let main = dir.path().join("repo");
    repo_with_rules(&main);
    write(&main, "docs/notas.md", "# Notas\n\n- Uma nota.\n");
    write(&main, "here.md", "# Here\n");
    write(&main, "case.md", "# Case\n");
    write(&main, "again.md", "# Again\n");
    write(&main, "old.md", "# Old\n");
    let feat = dir.path().join("feat");
    git(
        &main,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feat",
            feat.to_str().unwrap(),
        ],
    );
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let archive = main.join(".git").join("nomd").join("archive");
    let found = mdarchive::scan(&s, &main, &[]).unwrap();
    let rows = mdarchive::archive(&mut s, &main, &archive, &found).unwrap();
    assert_eq!(rows.len(), 6, "{rows:?}");
    assert!(
        rows.iter()
            .all(|r| r.worktree.as_deref() == Some(main.to_str().unwrap())),
        "{rows:?}"
    );
    let id = |p: &str| rows.iter().find(|r| r.path == p).unwrap().id;
    assert!(!main.join("CLAUDE.md").exists());
    assert!(feat.join("CLAUDE.md").is_file(), "the worktree's own copy");

    // The reproduction (MD-13): asked from feat, back in the repository.
    let said = s
        .md_restore(&feat, &archive, id("docs/notas.md"), None)
        .unwrap();
    assert_eq!(
        said,
        format!(
            "docs/notas.md in {}, where it was archived from",
            main.display()
        )
    );
    assert!(main.join("docs/notas.md").is_file());
    assert!(!feat.join("docs").exists());
    assert_eq!(s.md_file(id("docs/notas.md")).unwrap().status, "restored");
    // Asked again from feat: refused, and nothing written in either.
    std::fs::write(main.join("docs/notas.md"), "# Notas, edited\n").unwrap();
    let err = s
        .md_restore(&feat, &archive, id("docs/notas.md"), None)
        .unwrap_err()
        .to_string();
    assert!(err.contains("was already put back"), "{err}");
    assert!(!feat.join("docs").exists());
    assert_eq!(
        std::fs::read_to_string(main.join("docs/notas.md")).unwrap(),
        "# Notas, edited\n"
    );
    // Tracked: feat has its copy, the repository gets its own back.
    let said = s
        .md_restore(&feat, &archive, id("CLAUDE.md"), Some("for people"))
        .unwrap();
    assert!(said.starts_with("CLAUDE.md in "), "{said}");
    assert!(main.join("CLAUDE.md").is_file());
    // Written there again: refused, saying where, and nothing in feat.
    write(&main, "again.md", "# Again, by hand\n");
    let err = s
        .md_restore(&feat, &archive, id("again.md"), None)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains(&format!(
            "again.md exists again in {}, where it was archived from; not overwritten",
            main.display()
        )),
        "{err}"
    );
    assert!(!feat.join("again.md").exists());
    assert_eq!(s.md_file(id("again.md")).unwrap().status, "pending");

    // From where it came from, written another way.
    let said = s
        .md_restore(&main.join("docs").join(".."), &archive, id("here.md"), None)
        .unwrap();
    assert_eq!(said, "here.md");
    assert!(main.join("here.md").is_file());
    // On Windows, verbatim (`\\?\`) and in capitals: the same folder.
    #[cfg(windows)]
    {
        let odd = std::path::PathBuf::from(format!(
            r"\\?\{}",
            main.display().to_string().to_uppercase()
        ));
        let said = s.md_restore(&odd, &archive, id("case.md"), None).unwrap();
        assert_eq!(said, "case.md");
        assert!(main.join("case.md").is_file());
    }

    // Archived before v28: nothing says where from.
    s.connection()
        .execute(
            "UPDATE md_files SET worktree = NULL WHERE id = ?1",
            [id("old.md")],
        )
        .unwrap();
    let said = s.md_restore(&feat, &archive, id("old.md"), None).unwrap();
    assert_eq!(said, "old.md");
    assert!(feat.join("old.md").is_file());
    assert!(!main.join("old.md").exists());
}

/// #421: when the worktree a file was archived from is gone, it goes into
/// the one asking, and the answer says the other is gone: moved (`git
/// worktree move`, and the one asking is most likely where it went), or a
/// folder made again where it was, inside another worktree, which is no
/// worktree of its own, even with a `.git` file that gives it the
/// repository's git common dir and itself as toplevel: gone is what `git
/// worktree list` says in the one asking.
#[test]
fn a_file_from_a_worktree_that_is_gone_goes_into_the_one_asking() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let main = dir.path().join("repo");
    repo_with_rules(&main);
    let feat = main.join(".claude").join("worktrees").join("feat");
    git(
        &main,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feat",
            feat.to_str().unwrap(),
        ],
    );
    write(&feat, "a.md", "# A\n");
    write(&feat, "b.md", "# B\n");
    write(&feat, "c.md", "# C\n");
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let archive = main.join(".git").join("nomd").join("archive");
    let found = mdarchive::scan(&s, &feat, &["CLAUDE.md".to_owned()]).unwrap();
    let rows = mdarchive::archive(&mut s, &feat, &archive, &found).unwrap();
    let id = |p: &str| rows.iter().find(|r| r.path == p).unwrap().id;

    let moved = dir.path().join("moved");
    git(
        &main,
        &[
            "worktree",
            "move",
            feat.to_str().unwrap(),
            moved.to_str().unwrap(),
        ],
    );
    let said = s.md_restore(&moved, &archive, id("a.md"), None).unwrap();
    assert_eq!(
        said,
        format!(
            "a.md in {} ({}, where it was archived from, is gone)",
            moved.display(),
            feat.display()
        )
    );
    assert!(moved.join("a.md").is_file());

    // A folder where it was, inside the repository: no worktree.
    std::fs::create_dir_all(&feat).unwrap();
    let said = s.md_restore(&main, &archive, id("b.md"), None).unwrap();
    assert!(
        said.starts_with("b.md in ") && said.ends_with("is gone)"),
        "{said}"
    );
    assert!(main.join("b.md").is_file());
    assert!(!feat.join("b.md").exists());

    // The same folder made a worktree in all but git's list: a `.git` file
    // pointing at the repository. Read in it, git gives the repository's
    // common dir and the folder as toplevel, as in a worktree.
    std::fs::write(
        feat.join(".git"),
        format!("gitdir: {}\n", main.join(".git").display()),
    )
    .unwrap();
    let g = nomd_core::git::info(&feat).expect("git reads the folder as a worktree");
    let canonical = |p: &Path| std::fs::canonicalize(p).unwrap();
    assert_eq!(canonical(&g.toplevel), canonical(&feat));
    assert_eq!(canonical(&g.common_dir), canonical(&main.join(".git")));
    let said = s.md_restore(&main, &archive, id("c.md"), None).unwrap();
    assert!(
        said.starts_with("c.md in ") && said.ends_with("is gone)"),
        "{said}"
    );
    assert!(main.join("c.md").is_file());
    assert!(!feat.join("c.md").exists());
}

/// #421, outside git (`.nomd/`): a file's path is relative to the folder
/// the scan ran in, and it goes back into that folder, asked from another.
#[test]
fn outside_git_a_file_goes_back_into_the_folder_it_was_archived_from() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    if skipped_in_git(dir.path()) {
        return;
    }
    let sub = dir.path().join("sub");
    write(&sub, "notes.md", "# Notes\n");
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let archive = dir.path().join(".nomd").join("archive");
    let found = mdarchive::scan(&s, &sub, &[]).unwrap();
    let rows = mdarchive::archive(&mut s, &sub, &archive, &found).unwrap();
    let said = s
        .md_restore(dir.path(), &archive, rows[0].id, None)
        .unwrap();
    assert_eq!(
        said,
        format!("notes.md in {}, where it was archived from", sub.display())
    );
    assert!(sub.join("notes.md").is_file());
    assert!(!dir.path().join("notes.md").exists());
}

/// A link at `link` to the folder `target`: a symbolic link, or on Windows
/// a junction, which needs no privilege (`mklink /J`). Rust reads both as
/// links (`is_symlink`).
fn folder_link(target: &Path, link: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    {
        let out = nomd_core::process::command("cmd")
            .arg("/C")
            .arg("mklink")
            .arg("/J")
            .arg(link)
            .arg(target)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "mklink /J: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    assert!(is_link(link), "{} is a link", link.display());
}

/// Takes away the link [`folder_link`] made, not what it points to: on
/// Windows a junction goes as a folder, on Unix a link as a file.
fn unlink_folder(link: &Path) {
    #[cfg(windows)]
    std::fs::remove_dir(link).unwrap();
    #[cfg(not(windows))]
    std::fs::remove_file(link).unwrap();
}

/// #421, from its review: a folder on the path of a file put back made a
/// link (symbolic, or a junction) would take the copy where it points, out
/// of the worktree. Refused, asked from another worktree or from the one
/// it came from, at any depth, with nothing written where the link points
/// and the row as it was; with the folder real again, it goes back.
#[test]
fn a_file_never_goes_back_through_a_folder_made_a_link() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let main = dir.path().join("repo");
    repo_with_rules(&main);
    write(&main, "docs/notas.md", "# Notas\n");
    write(&main, "docs/sub/fundo.md", "# Fundo\n");
    let feat = dir.path().join("feat");
    git(
        &main,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feat",
            feat.to_str().unwrap(),
        ],
    );
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let archive = main.join(".git").join("nomd").join("archive");
    let found = mdarchive::scan(&s, &main, &["CLAUDE.md".to_owned()]).unwrap();
    let rows = mdarchive::archive(&mut s, &main, &archive, &found).unwrap();
    let id = |p: &str| rows.iter().find(|r| r.path == p).unwrap().id;
    let outside = tempfile::tempdir().unwrap();

    // docs made a link out of the worktree.
    let _ = std::fs::remove_dir_all(main.join("docs"));
    folder_link(outside.path(), &main.join("docs"));
    for asking in [&feat, &main] {
        let err = s
            .md_restore(asking, &archive, id("docs/notas.md"), None)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("cannot put docs/notas.md back")
                && err.contains("docs is a link")
                && err.contains("still archived"),
            "{err}"
        );
    }
    assert!(!outside.path().join("notas.md").exists());
    assert_eq!(s.md_file(id("docs/notas.md")).unwrap().status, "pending");

    // Deeper: docs a folder, docs/sub a link.
    unlink_folder(&main.join("docs"));
    std::fs::create_dir(main.join("docs")).unwrap();
    folder_link(outside.path(), &main.join("docs").join("sub"));
    let err = s
        .md_restore(&feat, &archive, id("docs/sub/fundo.md"), None)
        .unwrap_err()
        .to_string();
    assert!(err.contains("docs/sub is a link"), "{err}");
    assert!(!outside.path().join("fundo.md").exists());
    assert_eq!(
        s.md_file(id("docs/sub/fundo.md")).unwrap().status,
        "pending"
    );

    // A file where a folder is.
    unlink_folder(&main.join("docs").join("sub"));
    std::fs::write(main.join("docs").join("sub"), "a file\n").unwrap();
    let err = s
        .md_restore(&feat, &archive, id("docs/sub/fundo.md"), None)
        .unwrap_err()
        .to_string();
    assert!(err.contains("docs/sub is not a folder"), "{err}");

    // Real folders again (docs/sub made by the put back).
    std::fs::remove_file(main.join("docs").join("sub")).unwrap();
    for p in ["docs/notas.md", "docs/sub/fundo.md"] {
        s.md_restore(&feat, &archive, id(p), None).unwrap();
        assert!(main.join(p).is_file(), "{p}");
    }
    assert!(outside.path().read_dir().unwrap().next().is_none());
}

/// #421, from its review: git on disk that does not answer is not outside
/// git, where any folder would do. When `git worktree list` fails in the
/// worktree asking, whether the one a file came from is still a worktree
/// cannot be told: the file stays archived, written nowhere. Once git
/// answers, it goes back there.
#[test]
fn when_git_cannot_tell_the_worktree_is_still_there_the_file_stays_archived() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let main = dir.path().join("repo");
    repo_with_rules(&main);
    let feat = dir.path().join("feat");
    git(
        &main,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feat",
            feat.to_str().unwrap(),
        ],
    );
    write(&feat, "d.md", "# D\n");
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let archive = main.join(".git").join("nomd").join("archive");
    let found = mdarchive::scan(&s, &feat, &["CLAUDE.md".to_owned()]).unwrap();
    let rows = mdarchive::archive(&mut s, &feat, &archive, &found).unwrap();
    let d = rows[0].id;

    // A configuration git cannot read: every git command fails.
    let config = main.join(".git").join("config");
    let kept = std::fs::read(&config).unwrap();
    std::fs::write(&config, "[core\n").unwrap();
    assert!(nomd_core::git::worktree_list(&main).is_none());
    let err = s
        .md_restore(&main, &archive, d, None)
        .unwrap_err()
        .to_string();
    std::fs::write(&config, &kept).unwrap();
    assert!(
        err.contains("cannot tell whether")
            && err.contains("git worktree list")
            && err.contains("still archived"),
        "{err}"
    );
    assert!(!main.join("d.md").exists() && !feat.join("d.md").exists());
    assert_eq!(s.md_file(d).unwrap().status, "pending");

    let said = s.md_restore(&main, &archive, d, None).unwrap();
    assert!(said.ends_with("where it was archived from"), "{said}");
    assert!(feat.join("d.md").is_file());
    assert!(!main.join("d.md").exists());
}

/// #421, from its reviews: gone is only what is certain. A worktree whose
/// folder was removed by hand is one git would prune: with nothing at its
/// path it is gone, and the file goes into the one asking; with a folder
/// made again there, it cannot be told, and the file stays archived,
/// written nowhere. One locked (`git worktree lock`: on a drive not
/// mounted, say) is kept by git with no folder, and never said to be
/// pruned: with nothing there, or a folder made again that is not its
/// checkout, it cannot be told either, until it is unlocked.
#[test]
fn a_worktree_git_would_prune_or_keeps_locked_is_not_taken_for_gone() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let main = dir.path().join("repo");
    repo_with_rules(&main);
    let add = |name: &str| {
        let w = dir.path().join(name);
        git(
            &main,
            &["worktree", "add", "-q", "-b", name, w.to_str().unwrap()],
        );
        w
    };
    let (feat, kept) = (add("feat"), add("kept"));
    write(&feat, "a.md", "# A\n");
    write(&kept, "k.md", "# K\n");
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let archive = main.join(".git").join("nomd").join("archive");
    let mut rows = Vec::new();
    for w in [&feat, &kept] {
        let found = mdarchive::scan(&s, w, &["CLAUDE.md".to_owned()]).unwrap();
        rows.extend(mdarchive::archive(&mut s, w, &archive, &found).unwrap());
    }
    let id = |p: &str| rows.iter().find(|r| r.path == p).unwrap().id;
    let refused = |s: &mut Store, p: &str, why: &str| {
        let err = s
            .md_restore(&main, &archive, id(p), None)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("cannot tell whether")
                && err.contains(why)
                && err.contains("still archived"),
            "{err}"
        );
        assert_eq!(s.md_file(id(p)).unwrap().status, "pending");
    };

    // Removed by hand, and a folder made again where it was.
    std::fs::remove_dir_all(&feat).unwrap();
    std::fs::create_dir(&feat).unwrap();
    refused(&mut s, "a.md", "git would prune it");
    assert!(!feat.join("a.md").exists() && !main.join("a.md").exists());
    // Nothing there: gone.
    std::fs::remove_dir(&feat).unwrap();
    let said = s.md_restore(&main, &archive, id("a.md"), None).unwrap();
    assert!(
        said.starts_with("a.md in ") && said.ends_with("is gone)"),
        "{said}"
    );
    assert!(main.join("a.md").is_file());

    // Locked, and a folder made again where it was, with no checkout: git
    // says nothing of one locked, but its `.git` is not there.
    git(&main, &["worktree", "lock", "kept"]);
    std::fs::remove_dir_all(&kept).unwrap();
    std::fs::create_dir(&kept).unwrap();
    refused(
        &mut s,
        "k.md",
        "keeps it (locked), and the folder at its path is not its checkout",
    );
    assert!(!kept.join("k.md").exists() && !main.join("k.md").exists());
    // Locked, and its folder not there.
    std::fs::remove_dir(&kept).unwrap();
    refused(&mut s, "k.md", "keeps it (locked)");
    assert!(!main.join("k.md").exists());
    git(&main, &["worktree", "unlock", "kept"]);
    let said = s.md_restore(&main, &archive, id("k.md"), None).unwrap();
    assert!(said.ends_with("is gone)"), "{said}");
    assert!(main.join("k.md").is_file());
}

/// #421, from its review: a link left where the worktree a file came from
/// was, even one to the worktree asking, is not that worktree: the folder
/// it leads to is the one asking, but git's record says what is at its
/// path, and one locked with a link there cannot be told. Gone once git
/// keeps no record of it.
#[test]
fn a_link_where_the_worktree_was_is_not_the_one_asking() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let main = dir.path().join("repo");
    repo_with_rules(&main);
    let feat = dir.path().join("feat");
    git(
        &main,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feat",
            feat.to_str().unwrap(),
        ],
    );
    write(&feat, "f.md", "# F\n");
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let archive = main.join(".git").join("nomd").join("archive");
    let found = mdarchive::scan(&s, &feat, &["CLAUDE.md".to_owned()]).unwrap();
    let rows = mdarchive::archive(&mut s, &feat, &archive, &found).unwrap();
    let f = rows[0].id;

    git(&main, &["worktree", "lock", "feat"]);
    std::fs::remove_dir_all(&feat).unwrap();
    folder_link(&main, &feat);
    let err = s
        .md_restore(&main, &archive, f, None)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("cannot tell whether")
            && err.contains("a link (symbolic link or junction) or a file is where its folder was")
            && err.contains("still archived"),
        "{err}"
    );
    assert!(!main.join("f.md").exists());
    assert_eq!(s.md_file(f).unwrap().status, "pending");

    // No record of it: gone, and into the one asking.
    git(&main, &["worktree", "unlock", "feat"]);
    unlink_folder(&feat);
    git(&main, &["worktree", "prune"]);
    let said = s.md_restore(&main, &archive, f, None).unwrap();
    assert!(said.ends_with("is gone)"), "{said}");
    assert!(main.join("f.md").is_file());
}

/// #421, from its 5th review: a worktree whose `.git` leads to another
/// worktree's record is not its checkout, though that record names back
/// the file it leads to: a hard link to the other's `.git`, a symbolic
/// link to it (where this machine makes one) or a copy. git, run there,
/// would take it for the other one. Locked, as there, git says nothing of
/// it: the file stays archived, written in no worktree. With its own
/// `.git` back, it goes there.
#[test]
fn a_worktree_whose_git_leads_to_another_ones_record_is_not_its_checkout() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let main = dir.path().join("repo");
    repo_with_rules(&main);
    let add = |name: &str| {
        let w = dir.path().join(name);
        git(
            &main,
            &["worktree", "add", "-q", "-b", name, w.to_str().unwrap()],
        );
        w
    };
    let (feat, bee) = (add("feat"), add("bee"));
    write(&bee, "b.md", "# B\n");
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let archive = main.join(".git").join("nomd").join("archive");
    let found = mdarchive::scan(&s, &bee, &["CLAUDE.md".to_owned()]).unwrap();
    let rows = mdarchive::archive(&mut s, &bee, &archive, &found).unwrap();
    let b = rows[0].id;
    git(&main, &["worktree", "lock", "bee"]);
    let dotgit = bee.join(".git");
    let own = std::fs::read(&dotgit).unwrap();
    let refused = |s: &mut Store, how: &str| {
        let err = s
            .md_restore(&main, &archive, b, None)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("cannot tell whether")
                && err
                    .contains("keeps it (locked), and the folder at its path is not its checkout")
                && err.contains("still archived"),
            "{how}: {err}"
        );
        for w in [&main, &feat, &bee] {
            assert!(!w.join("b.md").exists(), "{how}: {}", w.display());
        }
        assert_eq!(s.md_file(b).unwrap().status, "pending", "{how}");
    };

    std::fs::remove_file(&dotgit).unwrap();
    std::fs::hard_link(feat.join(".git"), &dotgit).unwrap();
    refused(&mut s, "a hard link");
    std::fs::remove_file(&dotgit).unwrap();
    if symlink(&feat.join(".git"), &dotgit, false) {
        refused(&mut s, "a symbolic link");
        std::fs::remove_file(&dotgit).unwrap();
    }
    std::fs::copy(feat.join(".git"), &dotgit).unwrap();
    refused(&mut s, "a copy");

    std::fs::write(&dotgit, own).unwrap();
    let said = s.md_restore(&main, &archive, b, None).unwrap();
    assert!(
        said.starts_with("b.md in ") && said.ends_with(", where it was archived from"),
        "{said}"
    );
    assert!(bee.join("b.md").is_file());
    assert!(!feat.join("b.md").exists() && !main.join("b.md").exists());
}

/// #421, from its review: a put back stopped after its file was made and
/// before its row changed leaves the archived copy at its path and the
/// row pending. Asked again, that copy, a file of its own with the
/// archived content, is taken as put back, and the answer says so;
/// anything else there (half of it, say) is not overwritten, and neither
/// a link, even to the same content, nor a hard link to the copy in the
/// archive is a file of its own.
#[test]
fn the_archived_copy_left_at_its_path_is_taken_as_put_back() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q"]);
    write(root, "notes.md", "# Notes\n");
    write(root, "half.md", "# Half\n\n- One.\n");
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let archive = root.join(".git").join("nomd").join("archive");
    let found = mdarchive::scan(&s, root, &[]).unwrap();
    let rows = mdarchive::archive(&mut s, root, &archive, &found).unwrap();
    let id = |p: &str| rows.iter().find(|r| r.path == p).unwrap().id;

    write(root, "notes.md", "# Notes\n");
    let said = s
        .md_restore(root, &archive, id("notes.md"), Some("for people"))
        .unwrap();
    assert_eq!(said, "notes.md (it was there already, as archived)");
    let row = s.md_file(id("notes.md")).unwrap();
    assert_eq!(
        (row.status.as_str(), row.note.as_deref()),
        ("restored", Some("for people"))
    );
    assert_eq!(
        std::fs::read_to_string(root.join("notes.md")).unwrap(),
        "# Notes\n"
    );

    write(root, "half.md", "# Half\n");
    let err = s
        .md_restore(root, &archive, id("half.md"), None)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("half.md exists again; not overwritten"),
        "{err}"
    );
    // A hard link to the copy in the archive: the same content, but every
    // edit in the worktree would change the archive too.
    std::fs::remove_file(root.join("half.md")).unwrap();
    let copy = copy_of(&archive, "half.md", "# Half\n\n- One.\n");
    std::fs::hard_link(&copy, root.join("half.md")).unwrap();
    let err = s
        .md_restore(root, &archive, id("half.md"), None)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("half.md exists again; not overwritten"),
        "{err}"
    );
    std::fs::remove_file(root.join("half.md")).unwrap();
    write(root, "half.md", "# Half\n");
    assert_eq!(s.md_file(id("half.md")).unwrap().status, "pending");
    assert_eq!(
        std::fs::read_to_string(root.join("half.md")).unwrap(),
        "# Half\n"
    );
    #[cfg(unix)]
    {
        std::fs::remove_file(root.join("half.md")).unwrap();
        write(root, "elsewhere.txt", "# Half\n\n- One.\n");
        std::os::unix::fs::symlink(root.join("elsewhere.txt"), root.join("half.md")).unwrap();
        let err = s
            .md_restore(root, &archive, id("half.md"), None)
            .unwrap_err()
            .to_string();
        assert!(err.contains("exists again"), "{err}");
        assert_eq!(s.md_file(id("half.md")).unwrap().status, "pending");
    }
}

/// #421, from its review: `git worktree list` is read with `-z`, so a
/// worktree whose root has a line break in its name is still one, and a
/// file archived from it goes back there, not into the one asking. (Only
/// where a name can have one: not on Windows.)
#[cfg(unix)]
#[test]
fn a_worktree_with_a_line_break_in_its_name_is_still_one() {
    common::out_of_git_env!();
    let dir = tempfile::tempdir().unwrap();
    let main = dir.path().join("repo");
    repo_with_rules(&main);
    let feat = dir.path().join("fe\nat");
    git(
        &main,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feat",
            feat.to_str().unwrap(),
        ],
    );
    assert!(
        nomd_core::git::worktree_list(&main)
            .unwrap()
            .iter()
            .any(|w| w.path.ends_with("fe\nat")),
    );
    write(&feat, "n.md", "# N\n");
    let mut s = Store::open_in_memory(Actor::default()).unwrap();
    let archive = main.join(".git").join("nomd").join("archive");
    let found = mdarchive::scan(&s, &feat, &["CLAUDE.md".to_owned()]).unwrap();
    let rows = mdarchive::archive(&mut s, &feat, &archive, &found).unwrap();
    let said = s.md_restore(&main, &archive, rows[0].id, None).unwrap();
    assert!(said.ends_with("where it was archived from"), "{said}");
    assert!(feat.join("n.md").is_file());
    assert!(!main.join("n.md").exists());
}

/// #421, from its review: `git worktree list` is read as bytes, so on
/// Linux a worktree whose root is not UTF-8 is still that root, byte for
/// byte, and its common dir too. (Only where a name can be any bytes: not
/// on Windows, nor on macOS, whose file systems refuse one.) The row of a
/// file archived from it keeps the root as text, as every worktree path in
/// the database: that limit is #421's note.
#[cfg(target_os = "linux")]
#[test]
fn a_worktree_whose_name_is_not_utf8_is_read_as_it_is() {
    common::out_of_git_env!();
    use std::os::unix::ffi::OsStrExt;
    let dir = tempfile::tempdir().unwrap();
    let main = dir.path().join("repo");
    repo_with_rules(&main);
    let feat = dir.path().join(std::ffi::OsStr::from_bytes(b"fe\xffat"));
    let ok = common::command("git")
        .args(["worktree", "add", "-q", "-b", "feat"])
        .arg(&feat)
        .current_dir(&main)
        .status()
        .unwrap()
        .success();
    assert!(ok);
    let list = nomd_core::git::worktree_list(&main).unwrap();
    assert!(list.iter().any(|w| w.path == feat), "{list:?}");
    let common = nomd_core::git::common_dir(&feat).unwrap();
    assert_eq!(
        std::fs::canonicalize(common).unwrap(),
        std::fs::canonicalize(main.join(".git")).unwrap()
    );
}

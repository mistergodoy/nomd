use super::*;
use crate::secrets::masking::mask;
use crate::secrets::tests::{assert_linear, timed};
use crate::secrets::{refuse, scan};

/// #691, the review of c050453: the end of a line closed a code span
/// before the run that closes it, which on the next line opened
/// another: a `{` in the span on that line stood open past it, and a
/// label of a form below was refused as a key. A code span goes on
/// across line breaks to the run as long that closes it in its
/// paragraph; a run that none follows there is backticks, not code, and
/// takes nothing from the braces around it.
#[test]
fn a_code_span_goes_on_across_line_breaks() {
    let a = "[secret: a password or token assigned to a name]";
    for text in [
        "See ``a\n{`` and\nPassword: \"Required\"",
        "Type `a\n{` then\nPassword: \"Required\"",
        "Use ``x\r\n{`` to open it, and the user, password: \"Required\"",
        // The run that would close it is past a blank line: no span,
        // and the blank line ends the brace.
        "Use ``{\n\n`` and\nPassword: \"Required\"",
    ] {
        assert!(scan(text).is_empty(), "{text:?}: {:?}", scan(text));
        assert!(refuse("the title", text).is_ok(), "{text:?}");
    }
    for (text, want) in [
        // A mapping in a span laid out on two lines.
        (
            "Use ``{user: bob,\npassword: \"riverstone\", port: 5432}`` there",
            format!("Use ``{{user: bob,\npassword: \"{a}\", port: 5432}}`` there"),
        ),
        // A backtick that none follows is no span, on its line or after.
        (
            "{user: bob, note: it`s, password: \"riverstone\"}",
            format!("{{user: bob, note: it`s, password: \"{a}\"}}"),
        ),
        (
            "{user: bob, it`s\n password: \"riverstone\", port: 5432}",
            format!("{{user: bob, it`s\n password: \"{a}\", port: 5432}}"),
        ),
        // Those opened after it, and those before.
        (
            "{\n user: bob, it`s {x\n password: \"riverstone\", port: 5432}",
            format!("{{\n user: bob, it`s {{x\n password: \"{a}\", port: 5432}}"),
        ),
    ] {
        assert_eq!(mask(text), want, "{text:?}");
        assert!(refuse("the body", text).is_err(), "{text:?}");
    }
    // Runs whole, matched by length in their paragraph: `b`'s; not the
    // two of two backticks, a blank line between them.
    assert_eq!(closed_runs("a `b` ``c\n\n`` d ``` `"), vec![2]);
    assert_eq!(closed_runs("``a\r\n \r\n``"), Vec::<usize>::new());
    assert_eq!(closed_runs("``a\r\nb``"), vec![0]);
}

/// #691, the review of 8b1eecf: a backtick none closed in a heading of
/// `#` and the one of a contraction in a mapping on the next line were
/// read as a code span, though CommonMark ends the heading with its
/// line: the span took the braces of the mapping from the names after
/// it, and a password of letters went as prose. A code span does not
/// cross a block of markdown that starts a line: a heading, a fence of
/// code, a thematic break, the line under a heading of setext, a row of
/// a table, a list item, a quote; the lines of a quote, and those that
/// start none, go on with the block before them.
#[test]
fn a_code_span_does_not_cross_a_block_of_markdown() {
    let a = "[secret: a password or token assigned to a name]";
    let entry = "{user: bob, it`s, password: \"riverstone\", port: 5432}";
    let masked = format!("{{user: bob, it`s, password: \"{a}\", port: 5432}}");
    for before in [
        "# Setup `notes\n",
        "## Setup `notes\r\n",
        "  ###### Setup `notes\n",
        "Setup `notes\n===\n",
        "Setup `notes\n---\n",
        "see `notes\n* * *\n",
        "Use `x\n```\n",
        "Use `x\n~~~ yaml\n",
        "- see `notes\n- ",
        "1. see `notes\n2) ",
        "see `notes\n> ",
        "| see `notes |\n| ",
        "> # Setup `notes\n> ",
    ] {
        let text = format!("{before}{entry}");
        assert_eq!(mask(&text), format!("{before}{masked}"), "{text:?}");
        assert!(refuse("the body", &text).is_err(), "{text:?}");
    }
    let text = "# Setup `notes\n{user: bob, note: it`s,\n password: \"riverstone\", port: 5432}";
    assert!(refuse("the body", text).is_err(), "{text:?}");
    // A span goes on in a quote, in a list item and in a line that starts
    // no block: the `{` in it is code, and the label after it prose.
    for text in [
        "> Press `{\n> to` open the form, password: \"Required\"",
        "- Press `{\n  to` open the form, password: \"Required\"",
        "Press `{\nto` open the form, password: \"Required\"",
        "Press `{\n#to` open the form, password: \"Required\"",
        "Press `{\n-to` open the form, password: \"Required\"",
        "Press `{\n12x` open the form, password: \"Required\"",
    ] {
        assert!(scan(text).is_empty(), "{text:?}: {:?}", scan(text));
        assert!(refuse("the title", text).is_ok(), "{text:?}");
    }
    assert_eq!(closed_runs("# a `b\nc` d"), Vec::<usize>::new());
    assert_eq!(closed_runs("> a `b\n> c` d"), vec![4]);
    assert_eq!(closed_runs("> a `b\nc` d"), vec![4]);
    assert_eq!(closed_runs("a `b\n> c` d"), Vec::<usize>::new());
    assert_eq!(closed_runs("> a `b\n>\n> c` d"), Vec::<usize>::new());
    assert_eq!(closed_runs("```x``` y"), vec![0]);
    // Text, not a block that starts: no heading, no item.
    assert_eq!(closed_runs("a `b\n#5 c` d"), vec![2]);
    assert_eq!(closed_runs("a `b\n####### c` d"), vec![2]);
    assert_eq!(closed_runs("a `b\n*emphasis* c` d"), vec![2]);
    // An item numbered 2026, whose text starts at column 6.
    assert_eq!(closed_runs("a `b\n2026. c` d"), vec![2]);
    assert_eq!(closed_runs("2026. a `b\n      c` d"), vec![8]);
    assert_eq!(closed_runs("2026. a `b\n     c` d"), vec![8]);
    assert_eq!(closed_runs(">> - a `b\n>>   c` d"), vec![7]);
    assert_eq!(closed_runs("> a `b\n > \n> c` d"), Vec::<usize>::new());
}

/// #691, the review of a131fd3: a quote nested in another went on with
/// the block of the one around it, and a backtick in it closed a code
/// span opened in the quote around it: the false span took the `{` of a
/// mapping, and a password of letters in quotes after it went as prose.
/// A nested quote starts a block; a line with fewer `>` goes on with it
/// as a lazy line, but for one that starts a block.
#[test]
fn a_nested_quote_starts_a_block() {
    let a = "[secret: a password or token assigned to a name]";
    for (text, want) in [
        (
            "> it`s {user: bob,\n> > it`s ok, password: \"riverstone\", port: 5432}",
            format!("> it`s {{user: bob,\n> > it`s ok, password: \"{a}\", port: 5432}}"),
        ),
        (
            "> see `notes {user: bob,\n>> and` more, password: \"riverstone\", port: 5432}",
            format!("> see `notes {{user: bob,\n>> and` more, password: \"{a}\", port: 5432}}"),
        ),
    ] {
        assert_eq!(mask(text), want, "{text:?}");
        assert!(refuse("the body", text).is_err(), "{text:?}");
    }
    assert_eq!(closed_runs("> a `b\n> > c` d"), Vec::<usize>::new());
    assert_eq!(closed_runs("> a `b\n>> c` d"), Vec::<usize>::new());
    // Fewer `>`: a lazy line of the nested quote, in its paragraph.
    assert_eq!(closed_runs("> > a `b\n> c` d"), vec![6]);
    assert_eq!(closed_runs("> > a `b\nc` d"), vec![6]);
    assert_eq!(closed_runs("> > a `b\n> c\n> > d` e"), vec![6]);
    // But not one that starts a block: it is out of the nested quote.
    assert_eq!(closed_runs("> > a `b\n> - c` d"), Vec::<usize>::new());
}

/// #691, the review of a131fd3: the backticks in a fence of code still
/// made code spans: in an example of INI in a fence, with two passwords
/// in quotes, each with a backtick, the two read as a span, and the
/// second password ended at the one that closed it, the rest of it shown.
/// The lines of a fence are code, up to the fence that closes it (of its
/// character, as long or longer, with nothing after it), the end of the
/// text or the end of its quote.
#[test]
fn backticks_in_a_fence_of_code_are_code() {
    let a = "[secret: a password or token assigned to a name]";
    let ini = "password = \"ab`cdefgh\"\nsecret = \"xy`zwvuts\"";
    let masked = format!("password = \"{a}\"\nsecret = \"{a}\"");
    for (before, after) in [
        ("```ini\n", "\n```\n"),
        ("~~~\n", "\n~~~"),
        // Not closed by a fence shorter, nor by one with text after it.
        ("````\na\n```\n", "\n````"),
        ("```\n``` x\n", "\n```"),
        // Not closed at all: to the end of the text.
        ("Example:\n\n```\n", ""),
    ] {
        let text = format!("{before}{ini}{after}");
        assert_eq!(mask(&text), format!("{before}{masked}{after}"), "{text:?}");
        assert!(refuse("the body", &text).is_err(), "{text:?}");
    }
    let text = format!("> ```\n> {}\n> ```", ini.replace('\n', "\n> "));
    let want = format!("> ```\n> {}\n> ```", masked.replace('\n', "\n> "));
    assert_eq!(mask(&text), want);
    let text = "~~~\npassword=ab`cdefgh\ntoken=xy`zwvuts\n~~~";
    assert_eq!(mask(text), format!("~~~\npassword={a}\ntoken={a}\n~~~"));
    // Past the fence, a span is a span again.
    for text in [
        "```\nx = 1\n```\nUse `password=\"` then type it",
        "> ```\n> x\nUse `password=\"` then type it",
    ] {
        assert!(scan(text).is_empty(), "{text:?}: {:?}", scan(text));
        assert!(refuse("the title", text).is_ok(), "{text:?}");
    }
    assert_eq!(closed_runs("```\na `b\nc` d\n```"), Vec::<usize>::new());
    assert_eq!(closed_runs("```\na\n```\nb `c` d"), vec![12]);
    assert_eq!(closed_runs("> ```\n> a `b\nc `d` e"), vec![15]);
}

/// #691, the review of a131fd3: a list item numbered from 2 started a
/// block in a paragraph, which CommonMark does not have (an item
/// interrupts one only as a bullet or numbered 1, and with text after
/// its marker): a code span that went on in a line starting with `2.`
/// was not read, and the backtick that closed it fell in the value of a
/// placeholder assigned to a password, which was refused. In a list, a
/// line less indented than the text of the item is another item,
/// whatever its number.
#[test]
fn an_item_that_may_not_interrupt_a_paragraph_goes_on_with_it() {
    for text in [
        "The demo uses `db:\n2. password=changeme` by default.",
        "The demo uses `db: x,\n10) password=example` by default.",
        "Set `user: bob,\n*\npassword=changeme` first.",
    ] {
        assert!(scan(text).is_empty(), "{text:?}: {:?}", scan(text));
        assert!(refuse("the body", text).is_ok(), "{text:?}");
    }
    // In a paragraph: a number other than 1, or a marker with no text
    // after it, goes on with it; a bullet or 1 with text after it starts
    // a block.
    assert_eq!(closed_runs("a `b\n2. c` d"), vec![2]);
    assert_eq!(closed_runs("a `b\n*\nc` d"), vec![2]);
    assert_eq!(closed_runs("a `b\n1.\nc` d"), vec![2]);
    assert_eq!(closed_runs("> a `b\n> 3. c` d"), vec![4]);
    assert_eq!(closed_runs("a `b\n1. c` d"), Vec::<usize>::new());
    assert_eq!(closed_runs("a `b\n* c` d"), Vec::<usize>::new());
    // In a list: less indented than the item's text, another item; as
    // indented, the item's paragraph goes on.
    assert_eq!(closed_runs("1. a `b\n2. c` d"), Vec::<usize>::new());
    assert_eq!(closed_runs("- a `b\n7) c` d"), Vec::<usize>::new());
    assert_eq!(closed_runs("- a\n  - b `c\n  2. d` e"), Vec::<usize>::new());
    assert_eq!(closed_runs("1. a `b\n   2. c` d"), vec![5]);
    // A lazy line of the item's paragraph goes on with it.
    assert_eq!(closed_runs("- a `b\nc` d"), vec![4]);
}

/// #691, the review of a1dd8d1: a fence of backticks was read after any
/// indentation, though 4 columns make a line code (or text, in a
/// paragraph): the false fence took the span around the `}` of a mapping
/// on the next line, whose password of letters went as prose. Indented 4
/// columns or more past its containers (a tab up to the next multiple of
/// 4), a line starts no block.
#[test]
fn a_line_indented_four_columns_starts_no_block() {
    let a = "[secret: a password or token assigned to a name]";
    let entry = "{user: bob, note: `}`, password: \"riverstone\"}";
    let masked = format!("{{user: bob, note: `}}`, password: \"{a}\"}}");
    for before in [
        "    ```\n",
        "Notes:\n    ```\n",
        "\t```\n",
        "  \t~~~\n",
        "- a\n\n      ```\n",
    ] {
        let text = format!("{before}{entry}");
        assert_eq!(mask(&text), format!("{before}{masked}"), "{text:?}");
        assert!(refuse("the body", &text).is_err(), "{text:?}");
    }
    // Code, or text: its backticks pair with none after it.
    assert_eq!(closed_runs("    ```\na `b` c"), vec![10]);
    assert_eq!(closed_runs("\t```\na `b` c"), vec![7]);
    assert_eq!(closed_runs("x\n    ```\na `b` c"), vec![12]);
    // Code indented: no span in it, as in a fence.
    assert_eq!(closed_runs("    a `b` c\n    d"), Vec::<usize>::new());
    assert_eq!(closed_runs("x\n\n    a `b` c"), Vec::<usize>::new());
    // But in a paragraph, open or lazy, it is text.
    assert_eq!(closed_runs("x `a\n    b` c"), vec![2]);
    assert_eq!(closed_runs("> x `a\n      b` c"), vec![4]);
    // Up to three columns, or in a list item up to three past the column
    // of its text, a fence is one.
    assert_eq!(closed_runs("   ```\na `b` c"), Vec::<usize>::new());
    assert_eq!(
        closed_runs("- a\n\n    ```\n  b `c` d"),
        Vec::<usize>::new()
    );
}

/// #691, the review of a1dd8d1: a fence closed at a line with more `>`
/// than it had, or indented 4 columns: `> ~~~` in a fence opened out of
/// any quote closed it, and the backticks of two passwords in quotes
/// after it made a span, which ended the second at the one that closed
/// it, the rest shown. A fence closes only in its own containers, after
/// up to three columns; a line in it with more `>` is code.
#[test]
fn a_fence_closes_only_in_its_containers() {
    let a = "[secret: a password or token assigned to a name]";
    let ini = "password = \"ab`cdefgh\"\nsecret = \"xy`zwvuts\"";
    let masked = format!("password = \"{a}\"\nsecret = \"{a}\"");
    for (before, after) in [
        ("~~~\n> ~~~\n", "\n~~~"),
        ("```\n> ```\n", "\n```"),
        ("~~~\n    ~~~\n", "\n~~~"),
    ] {
        let text = format!("{before}{ini}{after}");
        assert_eq!(mask(&text), format!("{before}{masked}{after}"), "{text:?}");
        assert!(refuse("the body", &text).is_err(), "{text:?}");
    }
    for prefix in ["> ", "  "] {
        let open = if prefix == "> " { "> ~~~" } else { "- ~~~" };
        let prefixed = |v: &str| v.replace('\n', &format!("\n{prefix}"));
        let text = format!(
            "{open}\n{prefix}> ~~~\n{prefix}{}\n{prefix}~~~",
            prefixed(ini)
        );
        let want = format!(
            "{open}\n{prefix}> ~~~\n{prefix}{}\n{prefix}~~~",
            prefixed(&masked)
        );
        assert_eq!(mask(&text), want, "{text:?}");
    }
    assert_eq!(closed_runs("~~~\n> ~~~\na `b\nc` d"), Vec::<usize>::new());
    assert_eq!(closed_runs("~~~\n> ~~~\n~~~\na `b` c"), vec![16]);
    // Out of its containers, the fence ends with them.
    assert_eq!(closed_runs("> ~~~\n> a\nb `c` d"), vec![12]);
}

/// #691, the review of a1dd8d1, which asked for `> 2. c` after `> > a`
/// to go on with the paragraph of the nested quote, as a lazy line that
/// `2.` may not interrupt. A lazy line is read in the containers it goes
/// on with, where no paragraph is open, so any list item starts a block
/// there: as CommonMark's example of a delimiter that changes (`1. foo`,
/// `2. bar`, `3) baz`) has a list start at `3)`, and as cmark reads a
/// quote too. What starts no block goes on with the paragraph as a lazy
/// line: text, a line of `=`, or of two `-`, a line indented 4 columns.
#[test]
fn a_lazy_line_is_read_in_the_containers_it_goes_on_with() {
    assert_eq!(closed_runs("> > a `b\n> 2. c` d"), Vec::<usize>::new());
    assert_eq!(
        closed_runs("1. foo\n2. bar `a\n3) baz` b"),
        Vec::<usize>::new()
    );
    assert_eq!(closed_runs("- a `b\n2. c` d"), Vec::<usize>::new());
    // In the containers of the paragraph, `2.` goes on with it.
    assert_eq!(closed_runs("> > a `b\n> > 2. c` d"), vec![6]);
    // Lazy lines.
    assert_eq!(closed_runs("> > a `b\n> c` d"), vec![6]);
    assert_eq!(closed_runs("> > a `b\n> ===\n> > c` d"), vec![6]);
    assert_eq!(closed_runs("> > a `b\n>       c` d"), vec![6]);
    assert_eq!(closed_runs("- a `b\n--\nc` d"), vec![4]);
}

/// #691, the review of 27c7322: each container of a line looked for the
/// first character past the spaces left, again at each: a line of many
/// list items one in the other (`1. 1. …`) and a line after it with as
/// many spaces cost the square of their number; so did a line of many
/// bullets (`- - … x`), each looking for a thematic break to its end.
#[test]
fn many_containers_on_a_line_take_linear_time() {
    type Make = fn(usize) -> String;
    let texts: [Make; 4] = [
        |times| format!("{}a\n{}b `c` d", "1. ".repeat(times), " ".repeat(3 * times)),
        |times| {
            format!(
                "{}a\n{}\n{}b",
                "1. ".repeat(times),
                " ".repeat(3 * times),
                " ".repeat(3 * times)
            )
        },
        |times| format!("{}a `b` c", "- ".repeat(times)),
        |times| format!("{}a `b` c", "* ".repeat(times)),
    ];
    for (i, make) in texts.into_iter().enumerate() {
        assert_linear(&format!("text {i}"), 20_000, |times| {
            let text = make(times);
            let (runs, took) = timed(|| closed_runs(&text));
            assert!(!runs.is_empty() || !text.contains('`'), "{runs:?}");
            took
        });
    }
    // Read as before: the line of spaces goes on in all the items, with
    // the span in its paragraph; bullets one in the other, and a
    // thematic break.
    assert_eq!(closed_runs("1. 1. a\n      b `c` d"), vec![16]);
    assert_eq!(closed_runs("- - - a `b` c"), vec![8]);
    assert_eq!(closed_runs("- - -\na `b` c"), vec![8]);
}

/// #691, the review of 2fdbee7: a blank line went on with each item
/// that holds something one by one, and many items one in the other,
/// then as many blank lines, cost the square of their number (8
/// thousand of each took 3.3 s in a debug build, and take some 40 ms
/// now). Past where the line is blank with no column left, the items
/// that hold something go on with it at once ([`Blocks`]).
#[test]
fn many_blank_lines_after_many_containers_take_linear_time() {
    type Make = fn(usize) -> String;
    let texts: [Make; 4] = [
        |times| format!("{}a `b`\n{}c `d`", "1. ".repeat(times), "\n".repeat(times)),
        |times| {
            format!(
                "> {}a `b`\n{}> c `d`",
                "- ".repeat(times),
                ">\n".repeat(times)
            )
        },
        |times| format!("{}\n{}a `b`", "1. ".repeat(times), " \n".repeat(times)),
        |times| format!("{}~~~\n{}a `b`", "- ".repeat(times), "\n".repeat(times)),
    ];
    for (i, make) in texts.into_iter().enumerate() {
        assert_linear(&format!("text {i}"), 20_000, |times| {
            let text = make(times);
            let (runs, took) = timed(|| closed_runs(&text));
            assert!(!runs.is_empty(), "{runs:?}");
            took
        });
    }
    // Read as before: the blank lines go on in the items that hold
    // something, and close one that holds nothing, and those after it.
    assert_eq!(closed_runs("- a `b\n\n  c` d"), Vec::<usize>::new());
    assert_eq!(closed_runs("> - a `b\n>\n> - c` d"), Vec::<usize>::new());
    assert_eq!(closed_runs("- - a\n\n    b `c` d"), vec![13]);
    assert_eq!(closed_runs("- \n\n  a `b`"), vec![8]);
    assert_eq!(closed_runs("- - \n\n  a `b`"), vec![10]);
}

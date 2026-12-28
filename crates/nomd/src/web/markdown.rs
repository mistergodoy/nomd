//! Text as HTML: item bodies from their Markdown, and other texts as they are,
//! with `#N` as links.

use std::fmt::Write as _;

use nomd_core::images;
use nomd_core::markdown::{Fenced, Fences};

use super::pieces::{esc, item_link};

/// Free text (rules, handoffs, the brief, the values of the history):
/// escaped, with `#N` linking to the item. Line breaks are kept by the
/// stylesheet.
pub(super) fn text(s: &str) -> String {
    let escaped = esc(s);
    let mut out = String::with_capacity(escaped.len());
    let mut rest = escaped.as_str();
    let mut prev: Option<char> = None;
    while let Some(pos) = rest.find('#') {
        let (before, after) = rest.split_at(pos);
        out.push_str(before);
        prev = before.chars().last().or(prev);
        let digits: String = after[1..]
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        // `&#39;` is an escaped quote, and `a#1` is not a reference.
        let standalone = prev.is_none_or(|c| !(c.is_alphanumeric() || c == '&'));
        if !digits.is_empty() && standalone {
            out.push_str(&item_link(&digits));
            rest = &after[1 + digits.len()..];
            prev = digits.chars().last();
        } else {
            out.push('#');
            rest = &after[1..];
            prev = Some('#');
        }
    }
    out.push_str(rest);
    out
}

/// Text already escaped by [`text`], with each pair of backticks turned
/// into `<code>`. An unpaired backtick stays as it is.
pub(super) fn inline_code(html: &str) -> String {
    let parts: Vec<&str> = html.split('`').collect();
    let mut out = String::with_capacity(html.len());
    for (i, part) in parts.iter().enumerate() {
        let closed = i + 1 < parts.len();
        match (i % 2, closed) {
            (1, true) => {
                let _ = write!(out, "<code>{part}</code>");
            }
            (1, false) => {
                out.push('`');
                out.push_str(part);
            }
            _ => out.push_str(part),
        }
    }
    out
}

/// Item bodies, and how an item ended, as HTML: the Markdown agents and people
/// already write in them, a small subset, everything escaped. Paragraphs keep
/// their line breaks; `- `, `* ` and `1. ` lists (an indented line continues
/// the item, after blank lines too, and a code fence indented or right after
/// the marker is a block inside it, as an indented table is; a numbered list
/// starts at its first number, so one that code at the margin, a table or
/// another list cut in two goes on counting, #844);
/// code fences of backticks or tildes, as CommonMark reads them
/// ([`nomd_core::markdown`]); `#`, `##` or `###` and a space start a heading;
/// GitHub-style tables ([`table_start`]); and [`inline`] inside. Anything else
/// is plain text.
pub(super) fn markdown(src: &str) -> String {
    let lines: Vec<&str> = src.lines().collect();
    let fenced: Vec<Fenced> = {
        let mut fences = Fences::default();
        lines.iter().map(|l| fences.read(l).fenced).collect()
    };
    let mut out = String::new();
    let mut para: Vec<&str> = Vec::new();
    let flush = |para: &mut Vec<&str>, out: &mut String| {
        if !para.is_empty() {
            let _ = write!(out, "<p>{}</p>", inline_lines(&para.join("\n")));
            para.clear();
        }
    };
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim_start();
        // A fence after a list marker (`2. ```sh`) is the item's, below.
        if fenced[i] == Fenced::Open && list_item(line).is_none() {
            flush(&mut para, &mut out);
            out.push_str(&code_block(&lines, &fenced, &mut i));
            continue;
        }
        if trimmed.is_empty() {
            flush(&mut para, &mut out);
            i += 1;
            continue;
        }
        if fenced[i] == Fenced::Outside
            && let Some(table) = table_block(&lines, &fenced, &mut i, false)
        {
            flush(&mut para, &mut out);
            out.push_str(&table);
            continue;
        }
        if let Some(h) = heading(line) {
            flush(&mut para, &mut out);
            let _ = write!(out, "<h4>{}</h4>", inline(h));
            i += 1;
            continue;
        }
        if let Some((number, _)) = list_item(line) {
            flush(&mut para, &mut out);
            let tag = if number.is_some() { "ol" } else { "ul" };
            let _ = match number {
                Some(n) if n != 1 => write!(out, "<ol start=\"{n}\">"),
                _ => write!(out, "<{tag}>"),
            };
            // The number the page shows on the next item.
            let mut count = number.unwrap_or(0);
            while let Some((n, first)) = lines.get(i).and_then(|l| list_item(l))
                && n.is_some() == number.is_some()
            {
                let _ = write!(
                    out,
                    "<li>{}</li>",
                    list_entry(first, &lines, &fenced, &mut i)
                );
                count += 1;
                let next = after_blanks(&lines, i);
                if next > i && list_goes_on(&lines, next, n, count) {
                    i = next;
                }
            }
            let _ = write!(out, "</{tag}>");
            continue;
        }
        para.push(line);
        i += 1;
    }
    flush(&mut para, &mut out);
    out
}

/// The code block whose opening fence is line `i`, which is left past the
/// closing one, if there is one. The code loses the indentation of its fence,
/// or as much of it as each line has.
fn code_block(lines: &[&str], fenced: &[Fenced], i: &mut usize) -> String {
    let indent = lines[*i].find(['`', '~']).unwrap_or(0);
    let mut code = Vec::new();
    *i += 1;
    while *i < lines.len() && fenced[*i] == Fenced::Inside {
        let line = lines[*i];
        let blanks = line.len() - line.trim_start_matches([' ', '\t']).len();
        code.push(&line[blanks.min(indent)..]);
        *i += 1;
    }
    *i = (*i + 1).min(lines.len());
    format!("<pre><code>{}</code></pre>", esc(&code.join("\n")))
}

/// The first line from `i` on that is not blank (past the end if none).
fn after_blanks(lines: &[&str], i: usize) -> usize {
    let blanks = lines[i..].iter().take_while(|l| l.trim().is_empty());
    i + blanks.count()
}

/// Whether line `at`, blank lines after an item, is the next item of the same
/// list (#844): one of the same kind and, in a numbered list, written with the
/// number the page would show (`count`) or with the one the item before has
/// (`last`: every item written `1.`). Another number starts a list of its own,
/// which shows it as written.
fn list_goes_on(lines: &[&str], at: usize, last: Option<u32>, count: u32) -> bool {
    let Some((n, _)) = lines.get(at).and_then(|l| list_item(l)) else {
        return false;
    };
    let table = lines
        .get(at + 1)
        .is_some_and(|next| table_start(lines[at], next).is_some());
    !table && (n == last || (last.is_some() && n == Some(count)))
}

/// What a list item holds: `first`, its text on line `i`, and the indented
/// lines under it, blank lines before them or not, with the code fenced in
/// them and the tables as blocks: a line of code is neither the next item nor
/// the end of the list, wherever it starts (#844). Text after a blank line is
/// a paragraph. `i` is left past the item, before the blank lines that end it.
fn list_entry(first: &str, lines: &[&str], fenced: &[Fenced], i: &mut usize) -> String {
    let mut out = String::new();
    let mut text: Vec<&str> = Vec::new();
    // Whether `text` comes after a blank line.
    let mut apart = false;
    let flush = |text: &mut Vec<&str>, apart: bool, out: &mut String| {
        if !text.is_empty() {
            let html = inline_lines(&text.join("\n"));
            let _ = if apart {
                write!(out, "<p>{html}</p>")
            } else {
                write!(out, "{html}")
            };
            text.clear();
        }
    };
    let start = *i;
    let mut line = first;
    loop {
        if fenced[*i] == Fenced::Open {
            // Before the fence there may be the marker of a list inside.
            let before = line.find(['`', '~']).map_or("", |at| line[..at].trim());
            if !before.is_empty() {
                text.push(before);
            }
            flush(&mut text, apart, &mut out);
            apart = false;
            out.push_str(&code_block(lines, fenced, i));
        } else if *i > start
            && let Some(table) = table_block(lines, fenced, i, true)
        {
            flush(&mut text, apart, &mut out);
            apart = false;
            out.push_str(&table);
        } else {
            text.push(line);
            *i += 1;
        }
        if *i >= lines.len() {
            break;
        }
        let next = after_blanks(lines, *i);
        match lines.get(next) {
            Some(l) if l.starts_with([' ', '\t']) => line = l.trim(),
            _ => break,
        }
        if next > *i {
            flush(&mut text, apart, &mut out);
            apart = true;
            *i = next;
        }
    }
    flush(&mut text, apart, &mut out);
    out
}

/// The table that starts at line `i`, if one does ([`table_start`]); `i` is
/// then left past it. In a list item (`in_item`), a line at the margin is not
/// a row of it. Nor is the opening of a code fence anywhere, with a `|` after
/// its marker or not (`~~~sh a|b`, #844), nor a list item with one in its
/// text (``- `a|b` ``), as in GitHub; but `- | 5` is a row whose first cell is
/// a dash.
fn table_block(lines: &[&str], fenced: &[Fenced], i: &mut usize, in_item: bool) -> Option<String> {
    let aligns = table_start(lines[*i], lines.get(*i + 1)?)?;
    let mut rows = vec![table_cells(lines[*i])];
    *i += 2;
    while let Some(line) = lines.get(*i)
        && line.contains('|')
        && fenced[*i] == Fenced::Outside
        && (!in_item || line.starts_with([' ', '\t']))
        && list_item(line.trim_start()).is_none_or(|(_, text)| text.trim_start().starts_with('|'))
    {
        rows.push(table_cells(line));
        *i += 1;
    }
    Some(table_html(&rows, &aligns))
}

/// Column alignment of a table, from its delimiter row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Align {
    Left,
    Center,
    Right,
}

/// A GitHub-style table starts with a header line holding a `|` and, right
/// under it, a delimiter row with as many cells (`---`, `:--`, `--:`,
/// `:-:`): the alignment of each column. Without that row, lines with `|`
/// are plain text.
fn table_start(header: &str, delimiter: &str) -> Option<Vec<Align>> {
    if !header.contains('|') || !delimiter.contains('-') {
        return None;
    }
    let aligns = table_cells(delimiter)
        .iter()
        .map(|c| {
            let dashes = c.trim_start_matches(':').trim_end_matches(':');
            if dashes.is_empty() || !dashes.chars().all(|ch| ch == '-') {
                return None;
            }
            Some(match (c.starts_with(':'), c.ends_with(':')) {
                (true, true) => Align::Center,
                (false, true) => Align::Right,
                _ => Align::Left,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    (aligns.len() == table_cells(header).len()).then_some(aligns)
}

/// The cells of a table line: split on `|` outside backticks (`\|` is a
/// literal bar), outer bars optional, each cell trimmed.
fn table_cells(line: &str) -> Vec<String> {
    let line = line.trim();
    let line = line.strip_prefix('|').unwrap_or(line);
    let line = match line.strip_suffix('|') {
        Some(l) if !l.ends_with('\\') => l,
        _ => line,
    };
    let mut cells = Vec::new();
    let mut cell = String::new();
    let mut in_code = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'|') => {
                cell.push('|');
                chars.next();
            }
            '`' => {
                in_code = !in_code;
                cell.push(c);
            }
            '|' if !in_code => cells.push(std::mem::take(&mut cell).trim().to_owned()),
            _ => cell.push(c),
        }
    }
    cells.push(cell.trim().to_owned());
    cells
}

/// The table: the first row as the header, every row cut or padded to the
/// header's width, cells through [`inline`].
fn table_html(rows: &[Vec<String>], aligns: &[Align]) -> String {
    let mut out = String::from("<div class=\"md-table\"><table><thead><tr>");
    let cell = |out: &mut String, tag: &str, text: &str, align: Align| {
        let class = match align {
            Align::Left => "",
            Align::Center => " class=\"al-c\"",
            Align::Right => " class=\"al-r\"",
        };
        let _ = write!(out, "<{tag}{class}>{}</{tag}>", inline(text));
    };
    for (j, &a) in aligns.iter().enumerate() {
        cell(&mut out, "th", &rows[0][j], a);
    }
    out.push_str("</tr></thead><tbody>");
    for row in &rows[1..] {
        out.push_str("<tr>");
        for (j, &a) in aligns.iter().enumerate() {
            cell(&mut out, "td", row.get(j).map_or("", String::as_str), a);
        }
        out.push_str("</tr>");
    }
    out.push_str("</tbody></table></div>");
    out
}

/// A heading line's text: `#` to `###` and a space (`#12` is a reference).
fn heading(line: &str) -> Option<&str> {
    let hashes = line.len() - line.trim_start_matches('#').len();
    let rest = line[hashes..].strip_prefix(' ')?;
    ((1..=3).contains(&hashes) && !rest.trim().is_empty()).then(|| rest.trim())
}

/// A list line at the margin: its number, if it is numbered, and its text.
/// A number has at most nine digits, as in CommonMark (browsers read `start`
/// as an `i32`); a longer one is text.
fn list_item(line: &str) -> Option<(Option<u32>, &str)> {
    if let Some(rest) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
        return Some((None, rest));
    }
    let digits = line.len() - line.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let rest = line[digits..].strip_prefix(". ")?;
    if digits > 9 {
        return None;
    }
    // No digits at all: not a number, so no list.
    let number = line[..digits].parse().ok()?;
    Some((Some(number), rest))
}

fn inline_lines(text: &str) -> String {
    text.split('\n')
        .map(inline)
        .collect::<Vec<_>>()
        .join("<br>")
}

/// One line of a body: escaped, with `` `code` ``, `**bold**`,
/// `[text](https://…)`, `![alt](name)` for an image attached to an item
/// (`nomd attach`), and `#N` linking to the item. A link goes only to
/// http(s) and an image only to `/files/`; anything else stays as text. So
/// does `#N` in a link's own text: HTML has no link inside a link (#845).
fn inline(s: &str) -> String {
    inline_in(s, false)
}

/// [`inline`], told whether `s` is inside the text of a link.
fn inline_in(s: &str, in_link: bool) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    let mut prev: Option<char> = None;
    let mut scan = LineScan::default();
    while let Some(c) = rest.chars().next() {
        let at = s.len() - rest.len();
        if c == '`'
            && let Some(end) = rest[1..].find('`')
            && end > 0
        {
            let _ = write!(out, "<code>{}</code>", esc(&rest[1..1 + end]));
            rest = &rest[end + 2..];
            prev = Some('`');
            continue;
        }
        if c == '!'
            && let Some(image) = link_parts(s, at + 1, &mut scan)
        {
            // Not an attached image (an outside address, a path): text.
            if images::is_stored_name(image.target) {
                let _ = write!(
                    out,
                    "<img src=\"/files/{}\" alt=\"{}\">",
                    esc(image.target),
                    esc(image.label)
                );
            } else {
                out.push_str(&esc(&rest[..1 + image.len]));
            }
            rest = &rest[1 + image.len..];
            prev = Some(')');
            continue;
        }
        if c == '['
            && let Some(link) = link_parts(s, at, &mut scan)
            && (link.target.starts_with("https://") || link.target.starts_with("http://"))
            && !link.spaced
        {
            let _ = write!(
                out,
                "<a href=\"{}\" rel=\"noreferrer noopener\">{}</a>",
                esc(link.target),
                inline_in(link.label, true)
            );
            rest = &rest[link.len..];
            prev = Some(')');
            continue;
        }
        if let Some(after) = rest.strip_prefix("**")
            && let Some(end) = after.find("**")
            && end > 0
        {
            let _ = write!(
                out,
                "<strong>{}</strong>",
                inline_in(&after[..end], in_link)
            );
            rest = &after[end + 2..];
            prev = Some('*');
            continue;
        }
        if !in_link && c == '#' && prev.is_none_or(|p| !p.is_alphanumeric()) {
            let digits: String = rest[1..].chars().take_while(char::is_ascii_digit).collect();
            if !digits.is_empty() {
                out.push_str(&item_link(&digits));
                rest = &rest[1 + digits.len()..];
                prev = Some('0');
                continue;
            }
        }
        out.push_str(&esc(&rest[..c.len_utf8()]));
        prev = Some(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// A `[label](target)` of a line, as [`link_parts`] reads it.
struct LinkParts<'a> {
    /// Between the brackets: a link's text, an image's alt.
    label: &'a str,
    /// Between the parentheses: an address, an attached image's name.
    target: &'a str,
    /// Whether the target holds whitespace: a link to it stays text.
    spaced: bool,
    /// The bytes taken, from the `[` to the `)`.
    len: usize,
}

/// `[label](target)` at byte `at` of the line `s`. A label holds no
/// bracket, so it ends at the first one after the `[`, which must open
/// `](`: a line of `[` without `](` (minified JSON) is read once, not to its
/// end at each `[` (#412). The target ends at the next `)`, and whether it
/// holds whitespace comes from the next whitespace, both remembered in
/// `scan` between the links of the line.
fn link_parts<'a>(s: &'a str, at: usize, scan: &mut LineScan) -> Option<LinkParts<'a>> {
    let s2 = s[at..].strip_prefix('[')?;
    let close = s2.find(['[', ']'])?;
    if !s2[close..].starts_with("](") {
        return None;
    }
    let label = &s2[..close];
    let from = at + 1 + close + 2;
    let end = scan.paren.find(s, from)?;
    let target = &s[from..end];
    if label.is_empty() || target.is_empty() {
        return None;
    }
    // The target holds whitespace when the first one after `](` comes
    // before its `)`: read from the cache, not the whole target at each
    // `[` (a line of `[a](http://x` ending in ` )`, #412).
    let spaced = scan.space.find(s, from).is_some_and(|w| w < end);
    Some(LinkParts {
        label,
        target,
        spaced,
        len: end + 1 - at,
    })
}

/// The searches [`link_parts`] makes along one line. The targets of a
/// line are looked for in order, so each search answers until the match it
/// found is passed and the line is read a bounded number of times, not to
/// its end at each `](` (#412).
struct LineScan {
    /// The next `)`: where a target ends.
    paren: NextMatch,
    /// The next whitespace: a target holding one is no link.
    space: NextMatch,
}

impl Default for LineScan {
    fn default() -> Self {
        Self {
            paren: NextMatch::new(|t| t.find(')')),
            space: NextMatch::new(|t| t.find(char::is_whitespace)),
        }
    }
}

/// The next match of one search in a line from a byte on. It keeps the
/// last search, which still answers for any later byte up to the match it
/// found (or for any byte, when it found none).
struct NextMatch {
    /// The search: the byte of the first match in the text given.
    search: fn(&str) -> Option<usize>,
    /// Where the last search started and the match it found, if any.
    last: Option<(usize, Option<usize>)>,
}

impl NextMatch {
    fn new(search: fn(&str) -> Option<usize>) -> Self {
        Self { search, last: None }
    }

    /// The byte of the first match in `s` at or after `from`.
    fn find(&mut self, s: &str, from: usize) -> Option<usize> {
        if let Some((start, found)) = self.last
            && start <= from
            && found.is_none_or(|f| f >= from)
        {
            return found;
        }
        let found = (self.search)(&s[from..]).map(|i| from + i);
        self.last = Some((from, found));
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn markdown_subset() {
        let html = markdown(
            "Intro line\nsecond line\n\n- one `a<b`\n- two **bold**\n  continued\n\n\
             1. first\n2. see #12\n\n## Why\n\n```\nlet x = \"<y>\";\n```\nend",
        );
        assert_eq!(
            html,
            "<p>Intro line<br>second line</p>\
             <ul><li>one <code>a&lt;b</code></li><li>two <strong>bold</strong><br>continued</li></ul>\
             <ol><li>first</li><li>see <a href=\"/item/12\">#12</a></li></ol>\
             <h4>Why</h4>\
             <pre><code>let x = &quot;&lt;y&gt;&quot;;</code></pre>\
             <p>end</p>"
        );
    }

    /// #844: what comes between two numbered items closes the list, and the
    /// next one goes on from its own number instead of starting at 1.
    #[test]
    fn markdown_numbered_list_keeps_its_number() {
        assert_eq!(
            markdown("1. a\n```\nx\n```\n2. b\n3. c\n- d\n4. e\n\n5. f"),
            "<ol><li>a</li></ol><pre><code>x</code></pre>\
             <ol start=\"2\"><li>b</li><li>c</li></ol><ul><li>d</li></ul>\
             <ol start=\"4\"><li>e</li><li>f</li></ol>"
        );
        assert_eq!(
            markdown("1. a\n\nx | y\n--|--\n1 | 2\n\n2. b")
                .rsplit_once("</div>")
                .map(|(_, after)| after),
            Some("<ol start=\"2\"><li>b</li></ol>")
        );
        // Zero is a number too, and leading zeros are not kept.
        assert_eq!(markdown("0. a"), "<ol start=\"0\"><li>a</li></ol>");
        assert_eq!(markdown("01. a"), "<ol><li>a</li></ol>");
        // Ten digits, or none: text.
        assert_eq!(
            markdown("999999999. a"),
            "<ol start=\"999999999\"><li>a</li></ol>"
        );
        assert_eq!(markdown("1234567890. a"), "<p>1234567890. a</p>");
        assert_eq!(markdown(". a"), "<p>. a</p>");
    }

    /// #844 (review): a fence in a list item is a block of the item, and a
    /// line of its code that looks like an item is not one, at the margin
    /// either.
    #[test]
    fn markdown_fence_in_a_list_item_is_not_read_as_items() {
        assert_eq!(
            markdown("1. a\n  ```\n9. exemplo\n  ```\n2. b\n3. c"),
            "<ol><li>a<pre><code>9. exemplo</code></pre></li><li>b</li><li>c</li></ol>"
        );
        // The fence's indentation goes, the code's own stays; blank lines
        // and markers of the other kind are code; the item goes on after it.
        assert_eq!(
            markdown("- a\n  ~~~sh\n  if x\n    y\n\n- z\n  ~~~\n  more\n- b\nend"),
            "<ul><li>a<pre><code>if x\n  y\n\n- z</code></pre>more</li><li>b</li></ul>\
             <p>end</p>"
        );
        // Right after the marker: the item keeps its place, the first too.
        assert_eq!(
            markdown("2. ```\n   9. x\n   ```\n3. ```\n1. y\n```\n4. b"),
            "<ol start=\"2\"><li><pre><code>9. x</code></pre></li>\
             <li><pre><code>1. y</code></pre></li><li>b</li></ol>"
        );
        // In a list inside the item, whose marker stays as text.
        assert_eq!(
            markdown("1. a\n   - ```\n     x\n     ```\n2. b"),
            "<ol><li>a<br>-<pre><code>x</code></pre></li><li>b</li></ol>"
        );
        // Never closed: code to the end.
        assert_eq!(
            markdown("1. a\n   ```\n2. b"),
            "<ol><li>a<pre><code>2. b</code></pre></li></ol>"
        );
    }

    /// #844 (second review): blank lines before or after what an item holds
    /// neither take it out of the item nor start the list again.
    #[test]
    fn markdown_blank_lines_in_a_list_item_keep_the_list() {
        // Any number of blank lines, with spaces in them or not, on either
        // side of the fence, of backticks or tildes; items all written `1.`.
        for fence in ["```", "~~~"] {
            for before in ["", "\n", "\n\n\n", "   \n\t\n"] {
                for after in ["", "\n", "\n\n\n", "   \n\t\n"] {
                    for (b, c) in [(1, 1), (2, 3)] {
                        let src = format!(
                            "1. a\n{before}   {fence}sh\n   9. x\n\n   y\n   {fence}\n\
                             {after}{b}. b\n{after}{c}. c"
                        );
                        assert_eq!(
                            markdown(&src),
                            "<ol><li>a<pre><code>9. x\n\ny</code></pre></li>\
                             <li>b</li><li>c</li></ol>",
                            "{src:?}"
                        );
                    }
                }
            }
        }
        // Indented paragraphs, before and after the code.
        assert_eq!(
            markdown("1. a\n\n   p #1\n   q\n\n   ```\n   x\n   ```\n\n   r\n\n1. b\n\nend"),
            "<ol><li>a<p>p <a href=\"/item/1\">#1</a><br>q</p>\
             <pre><code>x</code></pre><p>r</p></li><li>b</li></ol><p>end</p>"
        );
        assert_eq!(
            markdown("- a\n\n  p\n\n- b\n\n1. c"),
            "<ul><li>a<p>p</p></li><li>b</li></ul><ol><li>c</li></ol>"
        );
        // An indented table is the item's; the next item is not its row.
        let html = markdown("1. a\n\n   x | y\n   --|--\n   1 | 2\n1. b | c");
        assert!(
            html.starts_with("<ol><li>a<div class=\"md-table\">"),
            "{html}"
        );
        assert!(html.ends_with("</div></li><li>b | c</li></ol>"), "{html}");
        // At the margin, code and text still end the list.
        assert_eq!(
            markdown("1. a\n\n```\nx\n```\n\n2. b\n\ntext\n\n3. c"),
            "<ol><li>a</li></ol><pre><code>x</code></pre>\
             <ol start=\"2\"><li>b</li></ol><p>text</p><ol start=\"3\"><li>c</li></ol>"
        );
        // Another number after a blank line is shown as written.
        assert_eq!(
            markdown("1. a\n2. b\n\n1. c\n\n5. d\n\n"),
            "<ol><li>a</li><li>b</li></ol><ol><li>c</li></ol>\
             <ol start=\"5\"><li>d</li></ol>"
        );
        // A fence never closed, and blank lines at the end.
        assert_eq!(
            markdown("1. a\n\n   ```\n1. b\n"),
            "<ol><li>a<pre><code>1. b</code></pre></li></ol>"
        );
    }

    /// #844 (third review): a fence right under a table ends it, even with a
    /// `|` in its opening line, in a list item and at the margin.
    #[test]
    fn markdown_fence_with_a_bar_ends_the_table_above() {
        let xy = markdown("x | y\n--|--\n1 | 2");
        assert_eq!(
            markdown(
                "1. a\n\n   x | y\n   --|--\n   1 | 2\n   ~~~sh a|b\n   9. x | z\n   ~~~\n2. b"
            ),
            format!("<ol><li>a{xy}<pre><code>9. x | z</code></pre></li><li>b</li></ol>")
        );
        assert_eq!(
            markdown("x | y\n--|--\n1 | 2\n~~~sh a|b\n9. x | z\n~~~\nend"),
            format!("{xy}<pre><code>9. x | z</code></pre><p>end</p>")
        );
        // After a list marker, the fence is the item's.
        assert_eq!(
            markdown("x | y\n--|--\n1 | 2\n- ~~~sh a|b\n  9. x\n  ~~~\n- b"),
            format!("{xy}<ul><li><pre><code>9. x</code></pre></li><li>b</li></ul>")
        );
    }

    /// #844 (fourth review): a list item right under a table ends it, even
    /// with a `|` in its text, in a list item and at the margin.
    #[test]
    fn markdown_list_item_with_a_bar_ends_the_table_above() {
        let xy = markdown("x | y\n--|--\n1 | 2");
        for (marker, open, close) in [
            ("-", "<ul>", "</ul>"),
            ("*", "<ul>", "</ul>"),
            ("2.", "<ol start=\"2\">", "</ol>"),
        ] {
            assert_eq!(
                markdown(&format!(
                    "x | y\n--|--\n1 | 2\n{marker} `a|b`\n{marker} c | d"
                )),
                format!("{xy}{open}<li><code>a|b</code></li><li>c | d</li>{close}")
            );
        }
        // Inside an item, where a marker stays as text.
        assert_eq!(
            markdown("1. a\n\n   x | y\n   --|--\n   1 | 2\n   - `a|b`\n2. b"),
            format!("<ol><li>a{xy}- <code>a|b</code></li><li>b</li></ol>")
        );
        // Still rows: a first cell that is a dash, or that only looks like
        // a marker, and any marker after an outer bar.
        for (row, cell) in [
            ("- | 5", "-"),
            ("-1 | 5", "-1"),
            ("1.5 | 5", "1.5"),
            ("**b** | 5", "<strong>b</strong>"),
            ("| - a | 5 |", "- a"),
            ("| 1. a | 5 |", "1. a"),
        ] {
            let html = markdown(&format!("x | y\n--|--\n{row}\n1 | 2"));
            assert!(
                html.contains(&format!(
                    "<tbody><tr><td>{cell}</td><td>5</td></tr><tr><td>1</td>"
                )),
                "{row:?}: {html}"
            );
        }
    }

    /// #353: a fence of tildes, or one longer than a fence inside it,
    /// holds its example whole.
    #[test]
    fn markdown_fences_of_tildes_and_longer_runs() {
        assert_eq!(
            markdown("~~~md\n# not a heading\n- [ ] x\n~~~\nend"),
            "<pre><code># not a heading\n- [ ] x</code></pre><p>end</p>"
        );
        assert_eq!(
            markdown("````\n```\nx\n````\n## After"),
            "<pre><code>```\nx</code></pre><h4>After</h4>"
        );
    }

    #[test]
    fn markdown_tables() {
        // The table of #106: empty first header cell, aligned columns.
        let html = markdown(
            "Resultado\n\n| | Jev | Haiku |\n|---|:--:|--:|\n| needed | 3 of 3 | 3 of 3 |\n\
             | `a|b` and a\\|b | **29** |\nafter",
        );
        assert_eq!(
            html,
            "<p>Resultado</p>\
             <div class=\"md-table\"><table><thead><tr><th></th><th class=\"al-c\">Jev</th>\
             <th class=\"al-r\">Haiku</th></tr></thead><tbody>\
             <tr><td>needed</td><td class=\"al-c\">3 of 3</td><td class=\"al-r\">3 of 3</td></tr>\
             <tr><td><code>a|b</code> and a|b</td><td class=\"al-c\"><strong>29</strong></td>\
             <td class=\"al-r\"></td></tr>\
             </tbody></table></div><p>after</p>",
            "a short row is padded; a bar in code or escaped is text; a line without | ends it"
        );
        // Without outer bars, too.
        assert!(markdown("a | b\n--- | ---\n1 | 2").starts_with("<div class=\"md-table\">"));
        // No delimiter row, or one with another width: plain text.
        assert_eq!(markdown("a | b\nc | d"), "<p>a | b<br>c | d</p>");
        assert_eq!(markdown("a | b\n---"), "<p>a | b<br>---</p>");
        assert!(markdown("<b> | x\n-|-").contains("<th>&lt;b&gt;</th>"));
    }

    #[test]
    fn markdown_links_and_images_stay_safe() {
        assert_eq!(
            inline("[site](https://example.com/a?b=1&c=2)"),
            "<a href=\"https://example.com/a?b=1&amp;c=2\" rel=\"noreferrer noopener\">site</a>"
        );
        // Only http(s) links; anything else stays text.
        assert_eq!(
            inline("[x](javascript:alert(1))"),
            "[x](javascript:alert(1))"
        );
        assert_eq!(
            inline("![tela](00ff00ff00ff00ff-tela.png)"),
            "<img src=\"/files/00ff00ff00ff00ff-tela.png\" alt=\"tela\">"
        );
        // An image only from files/: a path or an outside address is text.
        assert_eq!(inline("![x](../state.db)"), "![x](../state.db)");
        assert_eq!(
            inline("![x](https://evil.example/a.png)"),
            "![x](https://evil.example/a.png)"
        );
        // A label holds no bracket; a target may (#412 kept both).
        assert_eq!(
            inline("[[a](https://x) [b]](https://y) [c](https://z/[d])"),
            "[<a href=\"https://x\" rel=\"noreferrer noopener\">a</a> [b]](https://y) \
             <a href=\"https://z/[d]\" rel=\"noreferrer noopener\">c</a>"
        );
        // A target runs to the next `)`: here the first one has a space.
        assert_eq!(
            inline("[a](x [b](https://y)"),
            "[a](x <a href=\"https://y\" rel=\"noreferrer noopener\">b</a>"
        );
        assert_eq!(
            inline("[a](https://x [b](https://y)"),
            "[a](https://x <a href=\"https://y\" rel=\"noreferrer noopener\">b</a>"
        );
        // Whitespace in a target, of any kind and anywhere before its `)`,
        // leaves the link as text; after the `)` it does not count. The
        // second link reuses the space the first one found after its `)`.
        assert_eq!(inline("[a](https://x y)"), "[a](https://x y)");
        assert_eq!(inline("[a](https://x )"), "[a](https://x )");
        assert_eq!(inline("[a](https://x\ty)"), "[a](https://x\ty)");
        assert_eq!(inline("[a](https://x\u{a0}y)"), "[a](https://x\u{a0}y)");
        assert_eq!(
            inline("[a](https://x)[b](https://y) [c](https://z w) [d](https://v)"),
            "<a href=\"https://x\" rel=\"noreferrer noopener\">a</a>\
             <a href=\"https://y\" rel=\"noreferrer noopener\">b</a> \
             [c](https://z w) <a href=\"https://v\" rel=\"noreferrer noopener\">d</a>"
        );
        // An image's target is not refused for whitespace: it is text whole.
        assert_eq!(
            inline("![x](a b) #1"),
            "![x](a b) <a href=\"/item/1\">#1</a>"
        );
        assert_eq!(inline("<script>"), "&lt;script&gt;");
        assert_eq!(inline("a#1 and #2"), "a#1 and <a href=\"/item/2\">#2</a>");
        assert_eq!(inline("**"), "**");
        assert_eq!(inline("# not a heading"), "# not a heading");
        assert_eq!(heading("#12 is a reference"), None);
        assert_eq!(heading("### Title"), Some("Title"));
    }

    /// #845: a link's text holds no other link, in bold either; `#N` around
    /// the link still goes to the item.
    #[test]
    fn markdown_reference_in_link_text_stays_text() {
        assert_eq!(
            inline("#1 [issue #12, **see #13**](https://x) #2 **[#3](https://y) #4**"),
            "<a href=\"/item/1\">#1</a> \
             <a href=\"https://x\" rel=\"noreferrer noopener\">issue #12, \
             <strong>see #13</strong></a> <a href=\"/item/2\">#2</a> \
             <strong><a href=\"https://y\" rel=\"noreferrer noopener\">#3</a> \
             <a href=\"/item/4\">#4</a></strong>"
        );
        // What is no link stays text, and its `#N` a reference.
        assert_eq!(inline("[#5](x)"), "[<a href=\"/item/5\">#5</a>](x)");
    }

    /// #412 (review): a quote in a link's target or an image's alt cannot
    /// close the attribute it goes in (`href`, `alt`) and open another, of
    /// either kind; `<`, `>` and `&` are escaped there too. An image's
    /// target with a quote is no attached image: the whole of it is text.
    #[test]
    fn markdown_link_and_image_attributes_escape_quotes() {
        const LINK: &str = "\" rel=\"noreferrer noopener\">";
        // Double quote in href.
        assert_eq!(
            inline("[a](https://x/\"onmouseover=\"y)"),
            format!("<a href=\"https://x/&quot;onmouseover=&quot;y{LINK}a</a>")
        );
        // Single quote in href.
        assert_eq!(
            inline("[a](https://x/'onmouseover='y)"),
            format!("<a href=\"https://x/&#39;onmouseover=&#39;y{LINK}a</a>")
        );
        // `<`, `>` and `&` in href.
        assert_eq!(
            inline("[a](https://x/<b>&c)"),
            format!("<a href=\"https://x/&lt;b&gt;&amp;c{LINK}a</a>")
        );
        // Quotes in a link's text: escaped as text, not attribute.
        assert_eq!(
            inline("[\"a' b](https://x)"),
            format!("<a href=\"https://x{LINK}&quot;a&#39; b</a>")
        );
        const IMG: &str = "<img src=\"/files/00ff00ff00ff00ff-tela.png\" alt=\"";
        // Double quote in alt.
        assert_eq!(
            inline("![a\"onerror=\"alert(1)](00ff00ff00ff00ff-tela.png)"),
            format!("{IMG}a&quot;onerror=&quot;alert(1)\">")
        );
        // Single quote in alt.
        assert_eq!(
            inline("![a'onerror='alert(1)](00ff00ff00ff00ff-tela.png)"),
            format!("{IMG}a&#39;onerror=&#39;alert(1)\">")
        );
        // `<`, `>` and `&` in alt.
        assert_eq!(
            inline("![<b>&c](00ff00ff00ff00ff-tela.png)"),
            format!("{IMG}&lt;b&gt;&amp;c\">")
        );
        // A quote in an image's target: not an attached image, text whole.
        assert_eq!(
            inline("![x](00ff\"onerror=\"y.png)"),
            "![x](00ff&quot;onerror=&quot;y.png)"
        );
        assert_eq!(
            inline("![x](00ff'onerror='y.png)"),
            "![x](00ff&#39;onerror=&#39;y.png)"
        );
        // The same through the body's Markdown, as the item page draws it.
        assert_eq!(
            markdown("[a](https://x/\"y) ![b'c](00ff00ff00ff00ff-tela.png)"),
            format!("<p><a href=\"https://x/&quot;y{LINK}a</a> {IMG}b&#39;c\"></p>")
        );
    }

    /// #412: a line of 1 MiB with a `[` at every few bytes and no `](`
    /// (minified JSON), a `](` at every few and no `)`, or `[a](http://x`
    /// repeated up to one ` )` (every target sharing that `)` and that
    /// space), was read to its end at each one: minutes for the item page,
    /// and, then, every other tab waiting. Now each line is read a bounded
    /// number of times. Timed against itself, not a clock (#743: 5 s were
    /// passed on a busy machine): a line at once against eight of an eighth
    /// of it, half before and half after, which take as long when the time
    /// is linear and an eighth as long when it is quadratic; a round over
    /// the limit is measured again, the fastest of each side kept.
    #[test]
    fn long_lines_of_brackets_render_in_linear_time() {
        for (unit, end) in [
            ("[1,2],", ""),
            ("[](", ""),
            ("![a](x ", ""),
            ("[a](http://x", " )"),
            ("![a](x", " )"),
        ] {
            let run = |size: usize| {
                let line = unit.repeat(size / unit.len()) + end;
                let start = Instant::now();
                let html = markdown(&line);
                let took = start.elapsed();
                assert_eq!(html, format!("<p>{line}</p>"), "{unit}");
                took
            };
            let size = 1 << 18;
            let (mut shorts, mut long) = (Duration::MAX, Duration::MAX);
            let linear = (0..6).any(|_| {
                let four = || (0..4).map(|_| run(size / 8)).sum::<Duration>();
                let before = four();
                long = long.min(run(size));
                shorts = shorts.min(before + four());
                long.as_secs_f64() < 1.75 * shorts.as_secs_f64()
            });
            assert!(linear, "{unit}: {long:?}, against {shorts:?} in eight");
        }
    }

    #[test]
    fn inline_code_pairs_backticks() {
        assert_eq!(inline_code("a `b` c"), "a <code>b</code> c");
        assert_eq!(inline_code("`x` and `y"), "<code>x</code> and `y");
        assert_eq!(inline_code("none"), "none");
    }

    #[test]
    fn text_links_item_references_only() {
        assert_eq!(text("see #12."), "see <a href=\"/item/12\">#12</a>.");
        assert_eq!(text("it's a#1 #x"), "it&#39;s a#1 #x");
        assert_eq!(text("<b>"), "&lt;b&gt;");
    }
}

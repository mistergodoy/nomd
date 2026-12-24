//! Plain-text rendering shared by the CLI and the MCP server, so humans and
//! agents read exactly the same thing. Compact on purpose: every line an
//! agent reads costs context.

use std::borrow::Cow;
use std::fmt::Write as _;
use std::sync::OnceLock;

use crate::model::{Event, Item, ItemDetail, Rule, Session, Waiting};

static TIME_FORMAT: OnceLock<fn(&str) -> String> = OnceLock::new();

/// How timestamps are shown. Stored times are UTC (`2026-12-05T21:04:00Z`)
/// and shown as stored unless a formatter is set: the CLI sets one for
/// local time; the MCP server keeps UTC. Set once per process.
pub fn set_time_format(f: fn(&str) -> String) {
    let _ = TIME_FORMAT.set(f);
}

/// A stored timestamp, as this process shows it.
pub fn time(t: &str) -> String {
    TIME_FORMAT.get().map_or_else(|| t.to_owned(), |f| f(t))
}

/// A character that ends a line: the `\n` and `\r` of `\r\n`, a `\r` alone,
/// and the other line terminators of Unicode (vertical tab, form feed,
/// NEL, the line and paragraph separators), which a terminal or a reader
/// may also show as a new line. A title and the reason of a wait refuse
/// them (#363).
pub fn is_line_break(c: char) -> bool {
    matches!(
        c,
        '\n' | '\r' | '\u{0B}' | '\u{0C}' | '\u{85}' | '\u{2028}' | '\u{2029}'
    )
}

/// `text` on one line: each line break, with the spaces around it, becomes
/// one space (#363). For a title or a reason of a wait stored before nomd
/// refused line breaks in them: the line of its item stays one line, and
/// what came after the break does not read as an entry or a section of its
/// own. Text with no line break comes back as it is.
pub fn one_line(text: &str) -> Cow<'_, str> {
    if !text.contains(is_line_break) {
        return Cow::Borrowed(text);
    }
    let parts: Vec<&str> = text
        .split(is_line_break)
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect();
    Cow::Owned(parts.join(" "))
}

/// One line per item: `#12   P1 task     in_progress Title  [claimed by x]`.
/// The title and the reason of a wait go on one line ([`one_line`]).
pub fn item_line(i: &Item) -> String {
    let mut line = format!(
        "#{:<4} P{} {:<8} {:<11} {}",
        i.id,
        i.priority,
        i.kind,
        i.status,
        one_line(&i.title)
    );
    if let Some(r) = &i.blocked_reason {
        if i.status == crate::model::Status::AwaitingOwner {
            let _ = write!(line, "  (asks the owner: {})", one_line(r));
        } else {
            let _ = write!(line, "  (waiting: {})", one_line(r));
        }
    }
    if let Some(n) = &i.review_note {
        let _ = write!(line, "  ({}: {})", note_label(i), one_line(n));
    }
    if let Some(c) = &i.claimed_by {
        let _ = write!(line, "  [claimed by {c}]");
    }
    if i.archived {
        line.push_str("  [archived]");
    }
    if !i.pending_on.is_empty() {
        let _ = write!(line, "  [pending on {}]", i.pending_on.join(", "));
    }
    line
}

/// ` (every N days)` for a recurring due date, else nothing.
pub(crate) fn every(n: Option<i64>) -> String {
    match n {
        Some(1) => " (every day)".to_owned(),
        Some(n) => format!(" (every {n} days)"),
        None => String::new(),
    }
}

/// Characters of a title in the due line.
const DUE_TITLE_CHARS: usize = 60;

/// The start's line of what is overdue or due soon (#122), each item with
/// how many days from today (`days`, negative when overdue):
/// `due: #2 Weekly review (every 7 days), today; #5 Publish, 2 days overdue`.
/// Empty for no items.
pub fn due_line(items: &[(Item, i64)]) -> String {
    if items.is_empty() {
        return String::new();
    }
    let entries: Vec<String> = items
        .iter()
        .map(|(i, days)| {
            let when = match *days {
                0 => "today".to_owned(),
                1 => "tomorrow".to_owned(),
                -1 => "1 day overdue".to_owned(),
                d if d < 0 => format!("{} days overdue", -d),
                d => format!("in {d} days"),
            };
            format!(
                "#{} {}{}, {when}",
                i.id,
                crate::draft::cut(&i.title, DUE_TITLE_CHARS),
                every(i.every)
            )
        })
        .collect();
    let mut line = format!("due: {}", entries.join("; "));
    if items.iter().any(|(i, _)| i.every.is_some()) {
        line.push_str(" (a recurring one, once reviewed: update_item reviewed)");
    }
    line.push('\n');
    line
}

/// What an item waits on, for a title line: `waits on #3, #4; open child #9`.
pub fn waits_on(w: &Waiting) -> String {
    let ids = |v: &[i64]| {
        v.iter()
            .map(|i| format!("#{i}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut parts = Vec::new();
    if !w.blockers.is_empty() {
        parts.push(format!("waits on {}", ids(&w.blockers)));
    }
    match w.children.len() {
        0 => {}
        1 => parts.push(format!("open child {}", ids(&w.children))),
        _ => parts.push(format!("open children {}", ids(&w.children))),
    }
    parts.join("; ")
}

/// One line for the items waiting on another item, after the to-do list:
/// `waiting on another item: #111 (waits on #109, #110), #113 (waits on #112)`.
/// Empty when there are none.
pub fn waiting_line(waiting: &[Waiting]) -> String {
    if waiting.is_empty() {
        return String::new();
    }
    let list: Vec<String> = waiting
        .iter()
        .map(|w| format!("#{} ({})", w.item.id, waits_on(w)))
        .collect();
    format!("waiting on another item: {}\n", list.join(", "))
}

/// The heading of a section of work in one status, as `todo` and the
/// start show it (#591).
pub fn section_heading(status: crate::model::Status) -> &'static str {
    use crate::model::Status;
    match status {
        Status::InProgress => "in progress",
        Status::Review => "awaiting review",
        Status::AwaitingOwner => "waiting on the owner",
        Status::Blocked => "waiting on something outside",
        Status::Open => "todo",
        Status::Done => "done",
        Status::Discarded => "discarded",
    }
}

/// The sections `todo` opens with (#591), from
/// [`crate::Store::work_sections`]: a heading and the items' lines each.
/// Empty for none.
pub fn work_sections(sections: &[(crate::model::Status, Vec<Item>)]) -> String {
    sections
        .iter()
        .map(|(status, items)| format!("{}:\n{}\n", section_heading(*status), item_list(items)))
        .collect()
}

pub fn item_list(items: &[Item]) -> String {
    if items.is_empty() {
        return "(nothing)\n".to_owned();
    }
    items.iter().map(|i| item_line(i) + "\n").collect()
}

/// The to-do list cut to its first `limit` items (#166), in the order it
/// came (most urgent, then oldest); "… and N more" says what was left out,
/// as the context's index does. No limit, or 0, is the whole list.
pub fn todo_list(items: &[Item], limit: Option<usize>) -> String {
    cut_list(items, limit, "")
}

/// How many items `list_items` gives when no limit is asked for (#520):
/// ~14,000 characters. Whole, the list of a project with some 350 open
/// items passes the 50,000 past which Claude Code writes a tool's result to
/// a file and gives the agent its path.
pub const LIST_LIMIT: usize = 100;

/// [`item_list`] cut as [`todo_list`] is, [`LIST_LIMIT`] items without a
/// limit, and the whole list with 0; the line of what was left out says how
/// to get it (#520).
pub fn filtered_list(items: &[Item], limit: Option<usize>) -> String {
    let how = " (filter by status, kind or tags; limit: 0 lists all)";
    cut_list(items, Some(limit.unwrap_or(LIST_LIMIT)), how)
}

/// The first `limit` items, and how many more there are, with `how` to see
/// them; no limit, or 0, is all of them.
fn cut_list(items: &[Item], limit: Option<usize>, how: &str) -> String {
    match limit.filter(|&n| n > 0 && n < items.len()) {
        Some(n) => format!(
            "{}... and {} more{how}\n",
            item_list(&items[..n]),
            items.len() - n
        ),
        None => item_list(items),
    }
}

/// [`todo_list`] of a [`crate::TodoView`]: with a focus, a first line names
/// it and a last one says how many items it left out (#167).
pub fn todo_view(view: &crate::TodoView, limit: Option<usize>) -> String {
    let list = todo_list(&view.items, limit);
    if view.focus.is_empty() {
        return list;
    }
    let mut out = format!("focus: {}\n{list}", view.focus.join(", "));
    if view.outside > 0 {
        out.push_str(&format!(
            "outside the focus: {} more (todo with all topics lists them)\n",
            view.outside
        ));
    }
    out
}

/// Longest value of a field change the history shows, unless asked for
/// the full history: an edited body would otherwise come twice, before and
/// after, at every edit (#118).
pub const HISTORY_VALUE_MAX: usize = 160;

/// How much of an item's history [`detail_with`] shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum History {
    /// Not shown: one line says how many changes there are and how to ask
    /// for them. The default of `show`: most reads want the item, not how
    /// it got there.
    Hidden,
    /// Every change, long values cut at [`HISTORY_VALUE_MAX`].
    Cut,
    /// Every change, every value whole.
    Full,
}

impl History {
    /// From the two switches of `show`: `full` implies the history.
    pub fn from_flags(history: bool, full: bool) -> Self {
        match (history, full) {
            (_, true) => History::Full,
            (true, false) => History::Cut,
            (false, false) => History::Hidden,
        }
    }
}

/// The whole item, without its history.
pub fn detail(d: &ItemDetail) -> String {
    detail_with(d, History::Hidden)
}

/// How the resolution is introduced (#225): `Done:` on a done item;
/// `Submitted for review:` on one in review (#553), the resolution it
/// proposes; `Submitted for review, not approved:` on one that left the
/// review without being done (#619); `Done before:` on one reopened or
/// discarded since (#405).
pub fn resolution_label(i: &Item) -> &'static str {
    match i.status {
        crate::model::Status::Done => "Done: ",
        crate::model::Status::Review => "Submitted for review: ",
        _ if i.unapproved => "Submitted for review, not approved: ",
        _ => "Done before: ",
    }
}

/// What an item's `review_note` is: why it was discarded (#711), or what a
/// review found missing.
pub fn note_label(i: &Item) -> &'static str {
    if i.status == crate::model::Status::Discarded {
        "why discarded"
    } else {
        "returned from review"
    }
}

/// The whole item, with as much of its history as asked. Each change says
/// when (UTC, or local time in the CLI), on which branch and by which
/// session (`s12`).
pub fn detail_with(d: &ItemDetail, history: History) -> String {
    let i = &d.item;
    let mut out = String::new();
    let _ = writeln!(out, "#{} {}", i.id, one_line(&i.title));
    let _ = writeln!(
        out,
        "kind: {}   status: {}   priority: P{}",
        i.kind, i.status, i.priority
    );
    if let Some(r) = &i.blocked_reason {
        if i.status == crate::model::Status::AwaitingOwner {
            let _ = writeln!(out, "asks the owner: {}", one_line(r));
            for (n, c) in i.choices.iter().enumerate() {
                let _ = writeln!(out, "  {}", crate::store::choice_line(n, c));
            }
        } else {
            let _ = writeln!(out, "waiting on: {}", one_line(r));
        }
    }
    if let Some(n) = &i.review_note {
        let _ = writeln!(out, "{}: {}", note_label(i), one_line(n));
    }
    if let Some(due) = &i.due {
        let _ = writeln!(out, "due: {due}{}", every(i.every));
    }
    if let Some(p) = i.parent_id {
        let _ = writeln!(out, "parent: #{p}");
    }
    if let Some(c) = &i.claimed_by {
        let since = i.claimed_at.as_deref().map_or_else(|| "?".to_owned(), time);
        let _ = writeln!(out, "claimed by: {c} since {since}");
    }
    if let Some(b) = &i.origin_branch {
        let _ = writeln!(out, "created on branch: {b}");
    }
    if !i.pending_on.is_empty() {
        let _ = writeln!(
            out,
            "pending on branch: {} (changed there, not merged yet: a discard reverts it)",
            i.pending_on.join(", ")
        );
    }
    if i.permanent {
        let _ = writeln!(out, "permanent: kept if its branch is discarded");
    }
    let _ = writeln!(
        out,
        "created: {}   updated: {}",
        time(&i.created_at),
        time(&i.updated_at)
    );
    if let Some(c) = &i.closed_at {
        let archived = if i.archived { " (archived)" } else { "" };
        let _ = writeln!(out, "closed: {}{archived}", time(c));
    }
    if !d.tags.is_empty() {
        let _ = writeln!(out, "tags: {}", d.tags.join(", "));
    }
    if let Some(body) = &i.body {
        let _ = writeln!(out, "\n{body}");
    }
    if let Some(r) = &i.resolution {
        let _ = writeln!(out, "\n{}{r}", resolution_label(i));
    }
    if !d.children.is_empty() {
        let _ = writeln!(out, "\nchildren:");
        for c in &d.children {
            let _ = writeln!(out, "  {}", item_line(c));
        }
    }
    if !d.links.is_empty() {
        let _ = writeln!(out, "\nlinks:");
        // The other item with its kind (#543): `this related #508 note:
        // Title (open)`, `#3 task blocks this: Title (open)`.
        for l in &d.links {
            let other = format!("#{} {}", l.other_id, l.other_kind);
            let (a, b) = if l.outgoing {
                ("this".to_owned(), other)
            } else {
                (other, "this".to_owned())
            };
            let _ = writeln!(
                out,
                "  {a} {} {b}: {} ({})",
                l.kind,
                one_line(&l.other_title),
                l.other_status
            );
        }
    }
    if !d.refs.is_empty() {
        let _ = writeln!(out, "\nreferences:");
        // Masked (#498): the store keeps a reference as written (#325).
        for (k, v) in &d.refs {
            let _ = writeln!(out, "  {k}: {}", crate::secrets::mask(v));
        }
    }
    if history == History::Hidden {
        let _ = writeln!(
            out,
            "\nhistory: {} change(s), not shown (ask show for the history to see them)",
            d.events.len()
        );
        return out;
    }
    let _ = writeln!(out, "\nhistory:");
    let mut cut = false;
    for e in &d.events {
        let mut value = |v: Option<&str>| {
            let v = v.unwrap_or("-");
            match v.char_indices().nth(HISTORY_VALUE_MAX) {
                Some((end, _)) if history == History::Cut => {
                    cut = true;
                    format!(
                        "{}… ({} characters)",
                        v[..end].replace('\n', " "),
                        v.chars().count()
                    )
                }
                _ => v.to_owned(),
            }
        };
        let what = match (&e.field, e.target_type.as_str()) {
            (Some(f), _) => {
                let old = value(e.old_value.as_deref());
                let new = value(e.new_value.as_deref());
                // A return from review says what it did to the priority,
                // and who decided it (#691), with its status.
                let returned = d
                    .returns
                    .iter()
                    .find(|(event, _)| *event == e.id)
                    .map(|(_, r)| format!("  ({})", r.said()))
                    .unwrap_or_default();
                // An approval or answer of the owner's from a terminal with
                // no session (#593).
                let terminal = e
                    .at_terminal(&d.events)
                    .map(|a| format!("  ({})", a.said()))
                    .unwrap_or_default();
                format!("{f}: {old} -> {new}{returned}{terminal}")
            }
            (None, "item") => e.action.clone(),
            // The target, masked (#498): a reference's holds its value as
            // written, which the store does not mask there as it masks the
            // values before and after (#325).
            (None, t) => format!("{} {t} {}", e.action, masked_target(t, &e.target_id)),
        };
        let branch = e
            .branch
            .as_deref()
            .map(|b| format!(" [{b}]"))
            .unwrap_or_default();
        let session = e.session_id.map(|s| format!(" s{s}")).unwrap_or_default();
        let _ = writeln!(out, "  {}{branch}{session}  {what}", time(&e.at));
    }
    if cut {
        let _ = writeln!(
            out,
            "  (values over {HISTORY_VALUE_MAX} characters cut: ask for the full history to see them whole)"
        );
    }
    out
}

/// An event's target (`events.target_id`) as the history shows it, masked
/// (#498). A reference's (`N:kind:value`) keeps its value as written, which
/// the store does not mask there as it masks the values before and after
/// (#325); its value and a topic's (`N:topic`) are masked apart from the
/// number and kind before them ([`secrets::mask_after`]), which would hide
/// an assignment from the detector (`1:file:password=1234`). Any other
/// target is masked whole.
///
/// [`secrets::mask_after`]: crate::secrets::mask_after
pub fn masked_target<'a>(target_type: &str, target_id: &'a str) -> Cow<'a, str> {
    let fields = match target_type {
        "ref" => 2,
        "tag" => 1,
        _ => 0,
    };
    crate::secrets::mask_after(fields, target_id)
}

/// A field's net change in [`changes`]: its name, its first old value, its
/// last new one, and the session that made the last change.
type FieldChange = (String, Option<String>, Option<String>, Option<i64>);

/// What changed in an item since the conversation got it (#128), from the
/// events after that (`events`, oldest first, the item's own creation left
/// out): each field from its first old value to its last new one, the body
/// as a line diff (or whole, when the diff would be longer), and the tags,
/// files and links added or removed. `None` when nothing changed in the end
/// (a change and its undo).
pub fn changes(i: &Item, since: &str, events: &[Event]) -> Option<String> {
    let id = i.id.to_string();
    // Fields: first old, last new, and who changed it last.
    let mut fields: Vec<FieldChange> = Vec::new();
    // Tags, files and links: net count of adds minus removes, in order.
    let mut sets: Vec<(&'static str, String, i32)> = Vec::new();
    for e in events {
        match (e.target_type.as_str(), &e.field) {
            ("item", Some(f)) => match fields.iter_mut().find(|(n, ..)| n == f) {
                Some(entry) => {
                    entry.2 = e.new_value.clone();
                    entry.3 = e.session_id;
                }
                None => fields.push((
                    f.clone(),
                    e.old_value.clone(),
                    e.new_value.clone(),
                    e.session_id,
                )),
            },
            (kind @ ("tag" | "ref" | "link"), _) => {
                let name = match kind {
                    "link" => {
                        let mut p = e.target_id.splitn(3, ':');
                        let (src, dst, k) = (p.next(), p.next(), p.next());
                        match (src, dst, k) {
                            (Some(s), Some(d), Some(k)) if s == id => format!("this {k} #{d}"),
                            (Some(s), Some(_), Some(k)) => format!("#{s} {k} this"),
                            _ => e.target_id.clone(),
                        }
                    }
                    // Masked as in the history (#498): a reference's name is
                    // its value, after its kind (`url:…`). Here, so that one
                    // recorded whole and taken off masked (#325) is the same.
                    _ => {
                        let name = e.target_id.strip_prefix(&format!("{id}:"));
                        crate::secrets::mask_after(
                            usize::from(kind == "ref"),
                            name.unwrap_or(&e.target_id),
                        )
                        .into_owned()
                    }
                };
                let label = match kind {
                    "tag" => "tags",
                    "ref" => "files",
                    _ => "links",
                };
                let step = match e.action.as_str() {
                    "create" => 1,
                    "delete" => -1,
                    _ => 0,
                };
                match sets.iter_mut().find(|(l, n, _)| *l == label && *n == name) {
                    Some(entry) => entry.2 += step,
                    None => sets.push((label, name, step)),
                }
            }
            _ => {}
        }
    }

    let mut lines = Vec::new();
    for (field, old, new, session) in &fields {
        if old == new {
            continue;
        }
        let by = session.map(|s| format!(" (s{s})")).unwrap_or_default();
        if field == "body" {
            let body = body_change(old.as_deref().unwrap_or(""), new.as_deref().unwrap_or(""));
            lines.push(format!("  body{by}:\n{body}"));
        } else {
            lines.push(format!(
                "  {field}: {} -> {}{by}",
                old.as_deref().unwrap_or("-"),
                new.as_deref().unwrap_or("-")
            ));
        }
    }
    for label in ["tags", "files", "links"] {
        let parts: Vec<String> = sets
            .iter()
            .filter(|(l, _, n)| *l == label && *n != 0)
            .map(|(_, name, n)| format!("{}{name}", if *n > 0 { "+" } else { "-" }))
            .collect();
        if !parts.is_empty() {
            lines.push(format!("  {label}: {}", parts.join(", ")));
        }
    }
    if lines.is_empty() {
        return None;
    }
    Some(format!(
        "#{} {}\n  changed since you got it ({}); only the changes, the rest is as you have it:\n{}",
        i.id,
        one_line(&i.title),
        time(since),
        lines.join("\n")
    ))
}

/// The line `show` answers for an item the conversation has and that did
/// not change since (#128).
pub fn unchanged(i: &Item, since: &str) -> String {
    format!(
        "#{} {}: unchanged since you got it ({}); this conversation still has it \
         (ask show for the full item to get it again)",
        i.id,
        one_line(&i.title),
        time(since)
    )
}

/// A body's change: its lines removed (`-`) and added (`+`), in order, from
/// a longest common subsequence of lines; the new body whole when that is
/// shorter.
fn body_change(old: &str, new: &str) -> String {
    let a: Vec<&str> = old.lines().collect();
    let b: Vec<&str> = new.lines().collect();
    // lcs[i][j]: common lines of a[i..] and b[j..].
    let mut lcs = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            lcs[i][j] = if a[i] == b[j] {
                lcs[i + 1][j + 1] + 1
            } else {
                lcs[i + 1][j].max(lcs[i][j + 1])
            };
        }
    }
    let mut diff = String::new();
    let (mut i, mut j) = (0, 0);
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && a[i] == b[j] {
            i += 1;
            j += 1;
        } else if i < a.len() && (j == b.len() || lcs[i + 1][j] >= lcs[i][j + 1]) {
            // Removed before added, as a diff reads.
            let _ = writeln!(diff, "    - {}", a[i]);
            i += 1;
        } else {
            let _ = writeln!(diff, "    + {}", b[j]);
            j += 1;
        }
    }
    let whole: String = b.iter().map(|l| format!("    {l}\n")).collect();
    if whole.len() < diff.len() {
        format!("    (rewritten; the new body:)\n{}", whole.trim_end())
    } else {
        diff.trim_end().to_owned()
    }
}

pub fn rule_line(r: &Rule) -> String {
    let mut flags = Vec::new();
    if r.always {
        flags.push("always");
    }
    if !r.active {
        flags.push("inactive");
    }
    let flags = if flags.is_empty() {
        String::new()
    } else {
        format!(" [{}]", flags.join(", "))
    };
    format!("R{} ({}){flags}: {}", r.id, r.scope, r.text)
}

pub fn rule_list(rules: &[Rule]) -> String {
    if rules.is_empty() {
        return "(no rules)\n".to_owned();
    }
    rules
        .iter()
        .map(|r| {
            let mut line = rule_line(r) + "\n";
            // What brings it (#202): listed, not injected with it.
            if !r.triggers.is_empty() {
                let t: Vec<String> = r.triggers.iter().map(ToString::to_string).collect();
                line.push_str(&format!("    comes with: {}\n", t.join(", ")));
            }
            line
        })
        .collect()
}

/// The handoff left by a session: summary and next step.
pub fn handoff(s: &Session) -> String {
    handoff_aged(s, None)
}

/// The handoff with how long ago the session started (`2 days`), when
/// known (#119): `session 20 (2026-12-07T22:59:24Z, 2 days ago on main)`.
pub fn handoff_aged(s: &Session, age: Option<&str>) -> String {
    let mut out = String::new();
    let age = age.map(|a| format!(", {a} ago")).unwrap_or_default();
    let branch = s
        .branch
        .as_deref()
        .map(|b| format!(" on {b}"))
        .unwrap_or_default();
    let _ = writeln!(
        out,
        "session {} ({}{age}{branch}{})",
        s.id,
        time(&s.started_at),
        handoff_source(s)
            .map(|w| format!(", {w}"))
            .unwrap_or_default()
    );
    if let Some(summary) = &s.summary {
        let _ = writeln!(out, "done: {summary}");
    }
    if let Some(next) = &s.next_step {
        let _ = writeln!(out, "next: {next}");
    }
    out
}

/// Who wrote a handoff nomd made: `None` when the agent recorded it.
pub fn handoff_source(s: &Session) -> Option<&'static str> {
    match s.handoff_source.as_deref() {
        Some("draft") => Some("automatic: ended without a handoff, from nomd's draft"),
        Some("model") => Some("automatic: ended without a handoff, summarized from the transcript"),
        _ => None,
    }
}

/// One line for a session still open (another one, in parallel or dead).
pub fn open_session(s: &Session, d: &crate::draft::Draft) -> String {
    let branch = s
        .branch
        .as_deref()
        .map(|b| format!(" on {b}"))
        .unwrap_or_default();
    format!(
        "session {} open{branch}, last seen {}: {}",
        s.id,
        time(&d.seen),
        d.line()
    )
}

/// The topic list with the version `create_topic` asks for.
pub fn topic_list(version: i64, topics: &[crate::topics::Topic]) -> String {
    let mut out = format!("topics_version: {version} (pass it as seen_version to create_topic)\n");
    if topics.is_empty() {
        out.push_str("(no topics)\n");
    }
    for t in topics {
        let _ = write!(out, "{}: {}", t.name, t.description);
        if !t.aliases.is_empty() {
            let _ = write!(out, " (also: {})", t.aliases.join(", "));
        }
        if !t.counts.is_empty() {
            let counts: Vec<String> = t.counts.iter().map(|(s, n)| format!("{s} {n}")).collect();
            let _ = write!(out, " [{}]", counts.join(", "));
        }
        out.push('\n');
    }
    out
}

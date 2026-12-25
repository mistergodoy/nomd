//! The shell commands that run nomd (#525): how the nomd a subagent runs
//! in the shell knows it is that subagent's conversation.
//!
//! The nomd an agent runs in the shell joins its session by the session's
//! id in its environment (`CLAUDE_CODE_SESSION_ID`, #61), which a
//! subagent's shell inherits. Nothing there says which subagent runs it
//! (Claude Code 2.1.352 sets no variable for it), so what it read and wrote
//! went as the main conversation's: what it delivered, which the
//! deduplication counts per conversation (#146), its events, and its line
//! in the session's log (#499). The MCP server learns the subagent per
//! call from the PreToolUse hook, by the call's id (#153); the nomd of a
//! shell command has no id to look it up by.
//!
//! So the hook before each shell command (PreToolUse, always installed in
//! Claude Code, #688; in the other harnesses that have it, once a rule has a
//! command trigger, #202), which Claude Code tells the subagent that makes
//! the call (`agent_id`), records each command of the line whose program is
//! nomd ([`Store::record_shell_call`]): a row of
//! `shell_calls` with its words, written again as the shell that reads it
//! quotes them, for the main conversation too. A word that holds a secret
//! (a token in `--body`) is not kept: `$x` goes in its place, a value that
//! matches any word, as does every word only the shell knows. The nomd
//! that runs takes the newest row of its session whose words are its own
//! command line ([`Store::take_shell_call`]), deletes it, and works in
//! that conversation.
//!
//! The newest, not the oldest: a row whose nomd never ran (a permission
//! denied, a command before it that failed, the side of `||` that did not
//! run) stays, and the same words run later by another conversation would
//! take it instead of their own. Two conversations whose lines with the
//! same words are both waiting to run nomd may swap them: nothing the nomd
//! can read tells its command from the other's (#686). Then whose it is
//! stays a guess ([`ShellCall::ambiguous`], #720): what it writes and
//! claims may go to the other conversation, which is accepted, but `show`
//! and `start` give the item whole ([`Store::set_whole_items`]), not only
//! what changed since a conversation that may be the other one got it. The
//! first of the two sees both rows; the second finds only the one left, so
//! the first marks it (`shell_calls.ambiguous`).
//!
//! What it gives is still recorded as given to the conversation it took:
//! when both run, both have the item. If the other's nomd never runs, that
//! one counts as having an item it did not get, as after any swap.
//!
//! A row goes with the end of its subagent or of its session, or
//! [`WINDOW`] after it was made. A marked one outlives its subagent, as the
//! main conversation's ([`Store::end_agent`]): the nomd that took the other
//! row may have been that subagent's, and this row the one the other nomd
//! has yet to find.
//!
//! The words are read as the shell writes them ([`Shell`]), each command
//! of the line on its own as the command triggers of rules read them
//! (`context::shell_commands`, #458): quotes and escapes undone,
//! redirections (`2>&1`, `> out`, `<<EOF`) left out with their target. A
//! word whose value only the shell knows (`$VAR`, `"$(cat …)"`, a glob,
//! `~`) matches any. Not found (no hook, nomd started by a script, an
//! alias or `bash -c`, a word the shell split in two), the command is the
//! main conversation's, as before.

use std::time::Duration;

use rusqlite::{Connection, params};

use crate::context::{Shell, shell_commands, without_assignment, without_keyword};
use crate::{Result, Store, secrets};

/// How long a row of `shell_calls` waits for the nomd of its command: an
/// older one is no longer taken, and the next record deletes it. The hook
/// runs before Claude Code asks the user to allow the command, and what
/// the line runs before nomd (a build) can take minutes.
pub const WINDOW: Duration = Duration::from_secs(600);

/// A word of a command as the shell gives it to the program.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Word {
    /// Its value.
    Text(String),
    /// A value only the shell knows (`$VAR`, `"$(cat …)"`, a glob, `~`):
    /// it matches any. With what was read of it, the unknown parts as
    /// written (`~/.cargo/bin/nomd`), which only the program's name is
    /// taken from.
    Any(String),
}

impl Word {
    /// What was read of it.
    fn text(&self) -> &str {
        match self {
            Word::Text(t) | Word::Any(t) => t,
        }
    }
}

impl Store {
    /// Records each command of the line `command`, as the shell `shell`
    /// writes it, whose program is nomd, for the actor's conversation (the
    /// hook before a shell command, #525): the nomd it runs finds its row
    /// ([`Store::take_shell_call`]). Rows past [`WINDOW`] go first. How
    /// many it recorded; none without a session.
    pub fn record_shell_call(&mut self, command: &str, shell: Shell) -> Result<usize> {
        let Some(session) = self.actor().session_id else {
            return Ok(0);
        };
        let runs = nomd_runs(command, shell);
        if runs.is_empty() {
            return Ok(0);
        }
        self.check_atomic()?;
        let agent = self.actor().agent.clone();
        let conn = self.connection();
        conn.execute(
            &format!("DELETE FROM shell_calls WHERE at < {}", window_start()),
            [],
        )?;
        for run in &runs {
            conn.execute(
                "INSERT INTO shell_calls(session_id, agent_id, shell, command)
                 VALUES (?1, ?2, ?3, ?4)",
                params![session, agent, shell_name(shell), kept(run, shell)],
            )?;
        }
        Ok(runs.len())
    }

    /// The conversation of the actor's session whose shell command runs
    /// this nomd, with the arguments `args` (its command line after the
    /// program), as the hook before the command recorded it
    /// ([`Store::record_shell_call`]): the newest row of the session, made
    /// within [`WINDOW`], whose words are these. The row is deleted; when
    /// it is ambiguous ([`ShellCall::ambiguous`]), the others with these
    /// words are marked so. `None`: no such row (no hook, or nomd not
    /// started by a command it could read), or no session.
    ///
    /// The row is found again and deleted under the write lock: another
    /// nomd may have taken it since it was read, and its id, then free,
    /// may be a newer row's. When it cannot be deleted (the lock is not
    /// given in time, or the database is read-only, as in Codex's sandbox),
    /// the conversation is still the one read: what the command goes on to
    /// write is not the main conversation's for that. The row stays, older
    /// than any recorded later, until its subagent, its session or
    /// [`WINDOW`] ends; the next nomd sees it beside the others, so no mark
    /// is missing.
    pub fn take_shell_call(&mut self, args: &[String]) -> Result<Option<ShellCall>> {
        let Some(session) = self.actor().session_id else {
            return Ok(None);
        };
        self.check_atomic()?;
        // Without the lock first: most commands have no row to delete.
        let Some(read) = call_of(&matching(self.connection(), session, args)?) else {
            return Ok(None);
        };
        let taken = self.write_with(false, |w| {
            let rows = matching(w.conn, session, args)?;
            let Some(call) = call_of(&rows) else {
                return Ok(None);
            };
            for (i, row) in rows.iter().enumerate() {
                if i == 0 {
                    w.conn
                        .execute("DELETE FROM shell_calls WHERE id = ?1", [row.id])?;
                } else if call.ambiguous && !row.ambiguous {
                    w.conn.execute(
                        "UPDATE shell_calls SET ambiguous = 1 WHERE id = ?1",
                        [row.id],
                    )?;
                }
            }
            Ok(Some(call))
        });
        Ok(taken.unwrap_or(Some(read)))
    }
}

/// Whose shell command runs a nomd ([`Store::take_shell_call`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellCall {
    /// The subagent; `None` for the main conversation.
    pub agent: Option<String>,
    /// It may be another conversation's (#720): rows of more than one had
    /// the words of this command, now or when a nomd took one of them.
    pub ambiguous: bool,
}

/// A row of `shell_calls` whose words are a nomd's command line.
struct Row {
    id: i64,
    agent: Option<String>,
    ambiguous: bool,
}

/// What a nomd takes from the rows with its words, newest first: the
/// conversation of the first. Ambiguous when another conversation has one
/// too, or any is marked: the nomd that mark is for may be this one.
fn call_of(rows: &[Row]) -> Option<ShellCall> {
    let first = rows.first()?;
    Some(ShellCall {
        agent: first.agent.clone(),
        ambiguous: rows.iter().any(|r| r.ambiguous || r.agent != first.agent),
    })
}

/// The rows of `session`, made within [`WINDOW`], whose words are nomd with
/// the arguments `args`, newest first.
fn matching(conn: &Connection, session: i64, args: &[String]) -> Result<Vec<Row>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT id, agent_id, ambiguous, shell, command FROM shell_calls
          WHERE session_id = ?1 AND at >= {}
          ORDER BY id DESC",
        window_start()
    ))?;
    let mut rows = stmt.query([session])?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        let (shell, command): (String, String) = (r.get(3)?, r.get(4)?);
        if parse_shell(&shell).is_some_and(|shell| runs_with(&command, shell, args)) {
            out.push(Row {
                id: r.get(0)?,
                agent: r.get(1)?,
                ambiguous: r.get(2)?,
            });
        }
    }
    Ok(out)
}

/// The oldest time of a row still taken, in SQL.
fn window_start() -> String {
    format!(
        "strftime('%Y-%m-%dT%H:%M:%SZ','now','-{} seconds')",
        WINDOW.as_secs()
    )
}

fn shell_name(shell: Shell) -> &'static str {
    match shell {
        Shell::Bash => "bash",
        Shell::PowerShell => "powershell",
    }
}

fn parse_shell(name: &str) -> Option<Shell> {
    match name {
        "bash" => Some(Shell::Bash),
        "powershell" => Some(Shell::PowerShell),
        _ => None,
    }
}

/// The commands of the line `command` whose program is nomd, each from its
/// program on.
fn nomd_runs(command: &str, shell: Shell) -> Vec<&str> {
    shell_commands(command, shell)
        .into_iter()
        .map(from_program)
        .filter(|text| words(text, shell).first().is_some_and(is_nomd))
        .collect()
}

/// What a row keeps of `command`, a run of nomd from its program on: its
/// words, in the quotes of `shell`, that [`words`] reads back the same. A
/// word only the shell knows, or that a secret is in, is `$x`, which
/// matches any ([`Word::Any`]); the program is `nomd`, however it was
/// called. Secrets are looked for in the arguments together, as the
/// session's log masks them (the name of one may be the word before its
/// value), and in each apart.
fn kept(command: &str, shell: Shell) -> String {
    let words = words(command, shell);
    let args = words.get(1..).unwrap_or_default();
    let line = args.iter().map(Word::text).collect::<Vec<_>>().join(" ");
    let found = secrets::scan(&line);
    let mut out = "nomd".to_owned();
    let mut at = 0;
    for word in args {
        let end = at + word.text().len();
        out.push(' ');
        match word {
            Word::Text(t)
                if !found.iter().any(|s| s.start < end && s.end > at)
                    && secrets::scan(t).is_empty() =>
            {
                let quote = match shell {
                    Shell::Bash => r"'\''",
                    Shell::PowerShell => "''",
                };
                out.push('\'');
                out.push_str(&t.replace('\'', quote));
                out.push('\'');
            }
            _ => out.push_str("$x"),
        }
        at = end + 1;
    }
    out
}

/// A command of a line without the shell keywords (`then`, `!`) and the
/// `NAME=value` in front, trimmed.
fn from_program(piece: &str) -> &str {
    let mut text = piece.trim();
    while let Some(rest) = without_keyword(text).or_else(|| without_assignment(text)) {
        text = rest;
    }
    text
}

/// Whether a program word runs nomd: `nomd`, `nomd.exe`, a path to one
/// (`~/.cargo/bin/nomd` too).
fn is_nomd(word: &Word) -> bool {
    let program = word.text();
    let name = program.rsplit(['/', '\\']).next().unwrap_or(program);
    let stem = name
        .len()
        .checked_sub(".exe".len())
        .filter(|&n| name.is_char_boundary(n) && name[n..].eq_ignore_ascii_case(".exe"))
        .map_or(name, |n| &name[..n]);
    stem.eq_ignore_ascii_case("nomd")
}

/// Whether `command` (a row's, from its program on, as the shell `shell`
/// writes it) runs nomd with the arguments `args`.
fn runs_with(command: &str, shell: Shell, args: &[String]) -> bool {
    let words = words(command, shell);
    let Some((program, rest)) = words.split_first() else {
        return false;
    };
    is_nomd(program)
        && rest.len() == args.len()
        && rest.iter().zip(args).all(|(w, a)| match w {
            Word::Any(_) => true,
            Word::Text(t) => t == a,
        })
}

/// A word being read.
#[derive(Default)]
struct Building {
    text: String,
    /// Something was read: `''` is a word, empty.
    started: bool,
    /// Part of it was in quotes.
    quoted: bool,
    /// Part of it only the shell knows ([`Word::Any`]).
    any: bool,
}

impl Building {
    fn push(&mut self, c: char) {
        self.text.push(c);
        self.started = true;
    }

    /// The word read so far is the file descriptor of a redirection
    /// (`2>`, PowerShell's `*>`), not an argument.
    fn is_fd(&self, bash: bool) -> bool {
        !self.quoted
            && !self.any
            && !self.text.is_empty()
            && (self.text.chars().all(|c| c.is_ascii_digit()) || (!bash && self.text == "*"))
    }

    /// Ends the word: into `out`, unless it is the target of a redirection
    /// (`target`, which it takes).
    fn end(&mut self, out: &mut Vec<Word>, target: &mut bool) {
        let word = std::mem::take(self);
        if !word.started || std::mem::take(target) {
            return;
        }
        out.push(if word.any {
            Word::Any(word.text)
        } else {
            Word::Text(word.text)
        });
    }
}

/// Whether a `$` followed by `next` expands (a variable, `${…}`, `$(…)`),
/// in the shell `bash` or PowerShell. At the end of a command it is the
/// `$` of a `$(…)` or `${…}` the line was split at (`shell_commands`).
fn expands(next: Option<char>, bash: bool) -> bool {
    match next {
        None => true,
        Some(c) if c.is_alphanumeric() || matches!(c, '_' | '{' | '(') => true,
        Some(c) if bash => matches!(c, '@' | '*' | '#' | '?' | '$' | '!' | '-' | '"'),
        Some(c) => matches!(c, '$' | '?' | '^'),
    }
}

/// The words of a command as the shell `shell` gives them to its program
/// (the program first): quotes and escapes undone, redirections (`2>`,
/// `> out`, `<<EOF`, `<<< text`) left out with their target, and a value
/// only the shell knows as [`Word::Any`]. Bash: `'…'` as written, `"…"`
/// with `\` before `$`, `` ` ``, `"` and `\`, `$'…'`, `$VAR`, `` `…` ``,
/// globs and a `~` in front unknown. PowerShell: `'…'` with `''`, `"…"`
/// with `""` and `` ` `` (before a letter, a character it names: unknown),
/// `$var` and a splat (`@args`) unknown.
fn words(text: &str, shell: Shell) -> Vec<Word> {
    let bash = shell == Shell::Bash;
    let esc = if bash { '\\' } else { '`' };
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut word = Building::default();
    // The next word is the target of a redirection.
    let mut target = false;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        i += 1;
        match c {
            ' ' | '\t' | '\r' | '\n' => word.end(&mut out, &mut target),
            c if c == esc => {
                match chars.get(i) {
                    // A line continuation.
                    Some('\r' | '\n') => {}
                    // PowerShell's `` `n ``, `` `t ``: a character it names.
                    Some(&n) if !bash && n.is_ascii_alphanumeric() => {
                        word.push(n);
                        word.any = true;
                    }
                    Some(&n) => word.push(n),
                    None => word.push(c),
                }
                i += 1;
            }
            '\'' if bash => {
                word.started = true;
                word.quoted = true;
                while let Some(&n) = chars.get(i) {
                    i += 1;
                    if n == '\'' {
                        break;
                    }
                    word.push(n);
                }
            }
            '\'' => {
                word.started = true;
                word.quoted = true;
                while let Some(&n) = chars.get(i) {
                    i += 1;
                    if n == '\'' {
                        if chars.get(i) != Some(&'\'') {
                            break;
                        }
                        i += 1;
                    }
                    word.push(n);
                }
            }
            '"' => {
                word.started = true;
                word.quoted = true;
                while let Some(&n) = chars.get(i) {
                    i += 1;
                    match n {
                        '"' if !bash && chars.get(i) == Some(&'"') => {
                            i += 1;
                            word.push('"');
                        }
                        '"' => break,
                        n if n == esc => {
                            match chars.get(i) {
                                Some(&e) if bash && matches!(e, '$' | '`' | '"' | '\\') => {
                                    word.push(e);
                                }
                                Some('\n') if bash => {}
                                Some(_) if bash => {
                                    word.push(n);
                                    continue;
                                }
                                Some('\r' | '\n') => {}
                                Some(&e) if e.is_ascii_alphanumeric() => {
                                    word.push(e);
                                    word.any = true;
                                }
                                Some(&e) => word.push(e),
                                None => {}
                            }
                            i += 1;
                        }
                        '$' | '`' if n == '`' || expands(chars.get(i).copied(), bash) => {
                            word.push(n);
                            word.any = true;
                        }
                        n => word.push(n),
                    }
                }
            }
            '$' if bash && chars.get(i) == Some(&'\'') => {
                // `$'…'`: escapes the shell reads.
                word.started = true;
                word.any = true;
                i += 1;
                while let Some(&n) = chars.get(i) {
                    i += if n == '\\' { 2 } else { 1 };
                    if n == '\'' {
                        break;
                    }
                }
            }
            '$' if expands(chars.get(i).copied(), bash) => {
                word.push(c);
                word.any = true;
            }
            '`' if bash => {
                // A command's output.
                word.started = true;
                word.any = true;
                while let Some(&n) = chars.get(i) {
                    i += if n == '\\' { 2 } else { 1 };
                    if n == '`' {
                        break;
                    }
                }
            }
            '*' | '?' | '[' if bash => {
                word.push(c);
                word.any = true;
            }
            '~' if bash && !word.started => {
                word.push(c);
                word.any = true;
            }
            '@' if !bash
                && !word.started
                && chars
                    .get(i)
                    .is_some_and(|n| n.is_alphanumeric() || *n == '_') =>
            {
                word.push(c);
                word.any = true;
            }
            '<' | '>' => {
                if word.is_fd(bash) {
                    word = Building::default();
                } else {
                    word.end(&mut out, &mut target);
                }
                // The rest of the operator: `>>`, `<<`, `<<<`, `>&`, `<<-`.
                while chars
                    .get(i)
                    .is_some_and(|n| matches!(n, '<' | '>' | '&' | '|' | '-'))
                {
                    i += 1;
                }
                target = true;
            }
            c => word.push(c),
        }
    }
    word.end(&mut out, &mut target);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(words: &[&str]) -> Vec<Word> {
        words.iter().map(|w| Word::Text((*w).to_owned())).collect()
    }

    fn args(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| (*w).to_owned()).collect()
    }

    #[test]
    fn words_as_bash_gives_them() {
        let bash = |t| words(t, Shell::Bash);
        assert_eq!(bash("nomd show 5"), text(&["nomd", "show", "5"]));
        assert_eq!(
            bash(r#"nomd add "a title" --body 'it''s' x\ y"#),
            text(&["nomd", "add", "a title", "--body", "its", "x y"])
        );
        assert_eq!(
            bash(r#"nomd add "say \"hi\" \n \$5""#),
            text(&["nomd", "add", r#"say "hi" \n $5"#])
        );
        assert_eq!(bash(r#"nomd add "" x"#), text(&["nomd", "add", "", "x"]));
        // Redirections and their targets are not arguments.
        assert_eq!(
            bash("nomd show 5 2>/dev/null > out.txt <<'EOF'"),
            text(&["nomd", "show", "5"])
        );
        assert_eq!(bash("nomd show 5 2>"), text(&["nomd", "show", "5"]));
        assert_eq!(bash("nomd show 5 > out.txt"), text(&["nomd", "show", "5"]));
        assert_eq!(bash("nomd show 5 >>log"), text(&["nomd", "show", "5"]));
        assert_eq!(bash("nomd ls <<< x -s"), text(&["nomd", "ls", "-s"]));
        // What only the shell knows matches any word.
        let any = |t| {
            bash(t)
                .into_iter()
                .filter(|w| matches!(w, Word::Any(_)))
                .count()
        };
        assert_eq!(any("nomd show $ID"), 1);
        assert_eq!(any(r#"nomd add t --body "$(cat <<'EOF'"#), 1);
        assert_eq!(any("nomd show `echo 5` --full"), 1);
        assert_eq!(bash("nomd show `echo 5` --full").len(), 4);
        assert_eq!(any("nomd search foo* ~/x $'a\\'b'"), 3);
        assert_eq!(any("nomd show $"), 1, "the $ of a $( the line was split at");
        assert_eq!(bash("nomd show a$")[2], Word::Any("a$".into()));
        assert_eq!(any("nomd add 'cost: $5'"), 0);
        assert_eq!(bash("nomd add a\\\nb"), text(&["nomd", "add", "ab"]));
    }

    #[test]
    fn words_as_powershell_gives_them() {
        let ps = |t| words(t, Shell::PowerShell);
        assert_eq!(
            ps(r#"nomd add 'it''s' "say ""hi""" a`"b C:\x\y"#),
            text(&["nomd", "add", "it's", r#"say "hi""#, r#"a"b"#, r"C:\x\y"])
        );
        assert_eq!(ps("nomd show 5 2>"), text(&["nomd", "show", "5"]));
        assert_eq!(ps("nomd show 5 *> out.txt"), text(&["nomd", "show", "5"]));
        let any = |t| {
            ps(t)
                .into_iter()
                .filter(|w| matches!(w, Word::Any(_)))
                .count()
        };
        assert_eq!(any(r#"nomd show $id "$($x.Id)" @rest "a`tb" a`nb"#), 5);
        assert_eq!(any("nomd search foo* ~"), 0, "no globs for a program");
    }

    #[test]
    fn the_runs_of_nomd_in_a_line() {
        let bash = |t| nomd_runs(t, Shell::Bash);
        assert_eq!(
            bash("cd /x && nomd show 5 2>&1 | head; git status"),
            vec!["nomd show 5 2>"]
        );
        assert_eq!(
            bash("if true; then NOMD_DB=x ~/.cargo/bin/nomd ls; fi; ./target/debug/nomd todo"),
            vec!["~/.cargo/bin/nomd ls", "./target/debug/nomd todo"]
        );
        assert_eq!(
            bash(r#""C:/Users/x/.cargo/bin/nomd.exe" show 1"#),
            vec![r#""C:/Users/x/.cargo/bin/nomd.exe" show 1"#]
        );
        assert!(bash("echo 'nomd show 5'; grep nomd x; nomdx show; bash -c 'nomd ls'").is_empty());
        assert!(bash("cat <<EOF\nnomd show 5\nEOF").is_empty());
        let ps = |t| nomd_runs(t, Shell::PowerShell);
        assert_eq!(
            ps(r"git status; if ($?) { & 'C:\bin\NOMD.EXE' show 5 | Select-Object -First 3 }"),
            vec![r"'C:\bin\NOMD.EXE' show 5"]
        );
        assert!(ps("Write-Output 'nomd show 5'").is_empty());
    }

    #[test]
    fn what_a_row_keeps_reads_back_the_same_without_its_secrets() {
        for (shell, command) in [
            (
                Shell::Bash,
                r#"~/bin/nomd add "it's" '' 'a "b" $5 \ `' x\ y > out"#,
            ),
            (
                Shell::PowerShell,
                r#"nomd add 'it''s' "" 'a "b" $5 `' C:\x"#,
            ),
        ] {
            let (was, is) = (words(command, shell), words(&kept(command, shell), shell));
            assert_eq!(is[0], Word::Text("nomd".into()));
            assert_eq!(is[1..], was[1..], "{command}");
        }
        assert_eq!(
            kept(r#"nomd add t --body "$(cat <<'EOF'"#, Shell::Bash),
            "nomd 'add' 't' '--body' $x"
        );
        let token = format!("ghp_{}", "aB3dE5fG7h".repeat(4));
        for shell in [Shell::Bash, Shell::PowerShell] {
            for body in [
                format!("the key {token}"),
                "password=hunter22!x".to_owned(),
                "password = \"hunter22 x!\"".to_owned(),
            ] {
                let row = kept(&format!("nomd add t --body '{body}' -p 1"), shell);
                assert_eq!(row, "nomd 'add' 't' '--body' $x '-p' '1'", "{body}");
                assert!(runs_with(
                    &row,
                    shell,
                    &args(&["add", "t", "--body", &body, "-p", "1"])
                ));
            }
        }
    }

    #[test]
    fn a_run_matches_its_command_line() {
        let run = |c, a: &[&str]| runs_with(c, Shell::Bash, &args(a));
        assert!(run("nomd show 5 2>", &["show", "5"]));
        assert!(!run("nomd show 5 2>", &["show", "55"]));
        assert!(!run("nomd show 5", &["show", "5", "--full"]));
        assert!(run(
            r#"nomd add "a b" --body "$(cat <<'EOF'"#,
            &["add", "a b", "--body", "x\ny"]
        ));
        assert!(!run("git show 5", &["show", "5"]));
        assert!(run(r#"nomd add """#, &["add", ""]));
        assert!(runs_with(
            r"'C:\bin\nomd.exe' search 'a b'",
            Shell::PowerShell,
            &args(&["search", "a b"])
        ));
    }
}

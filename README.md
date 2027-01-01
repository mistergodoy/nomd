# nomd

**English** · [Português (Brasil)](README.pt-BR.md)

**A context manager for AI coding agents.** nomd keeps a project's memory
(rules, tasks, bugs, decisions, notes, handoffs) in one SQLite database and
decides, message by message, what the agent gets to see, within a token
budget.

Coding agents keep their memory in markdown: `CLAUDE.md` / `AGENTS.md` for
rules, `TODO.md` for tasks, `HANDOFF.md` or `progress.md` for "where I
stopped", a notes file for decisions and tech debt. That is using `.txt` as a
database:

- **no schema**: every session writes in its own way;
- **no integrity**: contradictory states, the same item in three files;
- **no queries**: to know what is blocked, the agent reads everything;
- **no atomicity**: a session that dies halfway leaves a half-written file;
- **no selection**: a file is loaded whole or not at all, so the context grows
  with the project, every session, whether it is relevant or not.

Storing the memory is the easy half. The other half is choosing what goes
into the conversation, and that is what nomd is built around:

- **it relates**: items link to each other (`blocks`, related, parent and
  children) and to the files they are about, so "what can be done now" and
  "what this change touches" are queries, not reading;
- **it weighs**: a cited `#12`, a file path in the message, a file in the git
  diff, a text match, blockers and parents each score; priority and work
  in progress only order what passed;
- **it selects**: per message, what passes the bar goes in, up to 2,000
  tokens, never twice in a context window; what
  only words or the diff brought is checked first by a relevance judge;
- **it remembers when**: every item, change, session and injection has its
  time, its session and its branch, and every change keeps the value before
  and after;
- **it measures**: everything injected is recorded, with why it came and
  whether the agent used it, so the selection can be tuned on numbers.

nomd is a CLI, an MCP server for the agent and Claude Code hooks over that
database. It works best with **TypeSafe AI's Jev** as the relevance judge
(see [The relevance judge: Jev](#the-relevance-judge-jev)): without a key,
the selection is mechanical only.

> Status: early (0.4). Built and used in its own repository. The pilot there
> ended on 25/12/2026, and the agent never touched most of the items nomd gave
> it: the rates are in [Numbers so far](#numbers-so-far).

> [!TIP]
> **Already running on `CLAUDE.md`, `TODO.md` and other markdown files?**
> After the [quick start](#quick-start-claude-code), follow
> [Migrating from markdown to the database](#migrating-from-markdown-to-the-database):
> the agent reads every file and moves what it says into the database.

## How it works

![Your agent through MCP, you through the CLI and the web page, and the harness through hooks all reach nomd-core, the one write path, which keeps the state.db SQLite database of the repository.](docs/images/architecture.svg)

- **One database per repository**, at `<git-common-dir>/nomd/state.db`: inside
  `.git`, shared by every worktree, never committed. Outside git:
  `.nomd/state.db`, in the folder or the nearest one above it that has one
  (`nomd init` in a subfolder of such a project refuses to make a second
  one). A project that began outside git and became a repository keeps
  using its `.nomd/state.db`: `nomd init --hooks` (or `--harness`) there
  installs over it. `--db` / `NOMD_DB` override it (an empty `NOMD_DB`
  counts as unset). A session that moves into another worktree, or into a
  repository nested in the project (a submodule, a clone in `vendor/`),
  keeps its database: the hooks follow it, so does the `nomd` its agent
  runs (it has the session in `CLAUDE_CODE_SESSION_ID`), and what it writes
  through the MCP server takes the branch of the worktree it is in. A
  person at a terminal inside the nested repository gets that one's
  database, or is asked for `nomd init`. A database on the way up that
  cannot be read, or stays busy, may be the session's: the hook or the
  command fails and names it, instead of working in the nested one or
  asking for `nomd init`. So does a folder on the way up that cannot be
  read, where nomd cannot tell whether a database is there, when it comes
  before the database chosen (the session's; for a person, the folder's
  own) in the order they take precedence: one after it does not matter;
  `nomd init` there fails the same way. A `.git` that git does not take
  for a repository (empty, a copy without its `HEAD`) is a plain folder
  for nomd too, with git and without it. Git's environment counts as it
  does for git: with `GIT_OBJECT_DIRECTORY` set, a `.git` with no
  `objects` of its own (made with it) is a repository's while the folder
  it names is there; where `GIT_DIR`, `GIT_WORK_TREE` or `GIT_COMMON_DIR`
  set the repository, the hook before each tool call asks git instead of
  reading the `.git` entries.
- **One write path.** The agent never runs SQL. The MCP tools and the CLI call
  the same core operations; each is one `BEGIN IMMEDIATE` transaction that
  validates, writes and appends an event (who, which session, which branch).
- **Items** are tasks, bugs, tech debt, decisions and notes, with status,
  priority, parent, `blocks` / `relates` links (cycles rejected; only a task,
  bug or debt blocks, since a decision or note never finishes), files they
  are about, tags, claims (which session is working on it), and an optional
  due date, recurring if given a period (`nomd due 2 2026-12-13 --every 7`;
  once reviewed, `nomd due 2 --reviewed` moves it on and keeps the schedule).
  **Rules** replace `CLAUDE.md`: `always` rules go into every session, the
  others when they match. **Sessions** carry the handoff: what was done and the
  next step. A handoff stays pending until a session that received it records
  its own, so sessions running in parallel do not hide each other's next
  steps; a session on a side branch takes over only that branch's handoffs.
  A short **project brief** (what the project is, its stack, where
  things are) opens every session, and below it the **objective**: where
  the project wants to go, in your words; a new decision that diverges
  from it goes to you as a question (see Contradictions, below).
- **Search** that works in Portuguese and English: accents removed, plurals
  folded, nouns in -ção joined to their verb, Snowball stems, over SQLite
  FTS5 with BM25. No custom tokenizer, so
  the file opens in any SQLite tool.

### Context, selected per message

Claude Code hooks run `nomd hook <event>`:

![A session: SessionStart, then each turn with UserPromptSubmit, PreToolUse and Stop, then SessionEnd. Around a compaction, PreCompact and SessionStart again; around a subagent, SubagentStart and SubagentStop.](docs/images/session.svg)

What each hook does, in detail (click to open):

<details>
<summary><b>SessionStart</b>: opens the session and brings its context</summary>

Opens the session; injects a short guide to working with nomd, the current
time (local and UTC) and what is overdue or due within 3 days, the project
brief, the `always` rules, the pending handoffs with their age, one line per
other open session, what is in progress or waiting and since when, the to-do
list (one line each) and which items wait on another one, all of it whole: the
brief and the pending handoffs share a 3,500-token budget that is checked when
they are written (a handoff or brief past it is refused, an automatic handoff
is cut to fit, or recorded closed when too little room is left; a discarded
branch puts back the other branches' handoffs it closed even past it), so
nothing recorded is cut when read; only the title lists have a room of their
own, and a line says when they are cut.

The whole text stays under the 10,000 characters Claude Code passes on in full
(past that the agent gets only a file path and the first 2,000): the title
lists give way first, and a recorded piece that still does not fit is left out
whole and named (the first eight of a kind by id, then how many more, if any),
for `todo` (brief, handoffs) or the next message (rules) to bring.

After a compaction it opens a new context window, in which everything may come
again: before it opens any database, it marks the compaction next to every one
it may work in (the session's may be busy, or another one above or below it)
and next to every one the session worked in, found from where it is now or not
(a nested repository with a database of its own that it left, where its MCP
server stays), so that if it fails before it gets there, whatever of the
session gets to each database next opens the window there: another of its
hooks (the message's, the one before nomd's tools or before shell commands,
any other), the MCP server at its next call or the nomd
the agent runs.

The databases a session worked in are noted outside them, one small file per
session and database, in nomd's folder of the user (`NOMD_STATE_DIR`; by
default `%LOCALAPPDATA%\nomd` on Windows, `$XDG_STATE_HOME/nomd` or
`~/.local/state/nomd` elsewhere): each process of the session notes the
database it opens before it gives anything from it. While the start runs, its
mark is there too, one per start, for the first message to wait for (see
`UserPromptSubmit`); it goes only once the start's output is written.

Each compaction opens one window, whichever takes its mark; marks that cannot
be read fail the hook (the message's blocks) and the call, instead of letting
them go by a window the conversation may have lost.

The daily backup and the slow checks of `nomd verify --quick --fix`
(integrity, search index, branches, worktrees, secrets) run after the start, in a
background process, so the start does not wait for them (`NOMD_UPKEEP=wait`
makes it wait); what they could not repair goes into the next start's "needs
attention" section, with what the start's own quick checks found.

</details>

<details>
<summary><b>UserPromptSubmit</b>: brings what the message needs</summary>

Scores items against the message: `#12` cited (100), a file path in the
message (8), a file in the git diff (4), full-text match (up to 5), plus
blockers and parents. Injects what passes the threshold (2), urgent and
in-progress work first, up to 2,000 tokens, never the same item twice in a
context window (it starts over after a compaction).

What only a text match or the diff brought goes past a relevance judge first
(below). A broken database blocks the message instead of letting the agent
work blind.

A start still running when the first message comes (Claude Code's desktop app
sends it on after about 5 s) is waited for: a start that ends before the
message's hook still reaches the first request, while one that ends after it
would be held back to the next turn. The message waits up to 10 s for the
start to decide whether it gives its context, and 3 s more for one that does
to write it; one that has not decided by then gives nothing and records
nothing as given, and leaves the message's turn alone. Which of the two
decides is whichever first makes the start's decision (a file made only if it
is not there yet), never the clock.

If the start never reached the conversation (the `SessionStart` hook failed,
timed out or was waited for no more), the next message says so, once, and
points to `todo`, which brings the guide, the brief, the handoffs and the line
on the markdown files to convert that the conversation did not get. A start
that gets to record its context after that notice (the message found none
running) gives nothing either: Claude Code would show it a turn late. A resume
that begins after the notice gives its start as usual. A notice whose hook
ended before writing it out is told again by the next message.

The relevance judge answers within what is left of the hook's 30 s by then,
counted from the hook's start, so a long wait (for the start, the database or
git) cuts the judge's time, never the hook's; with less than 5 s left when the
judge would be asked, the message goes without it.

A message Claude Code writes itself (a subagent's report, a background task's
notification) gets nothing.

</details>

<details>
<summary><b>Stop</b>: asks for the handoff</summary>

If the session changed the database or committed after its last handoff, asks
the agent to call `record_session` before stopping. Once. What a subagent
still running wrote counts only once it finishes. A commit or a file changed
between its turns (by another session in the same folder, or by you) is not
the session's. Claude Code gives the agent no turn before a `/clear`, so the
handoff has to be current when each turn ends.

</details>

<details>
<summary><b>PreCompact</b>: prepares the summary of a compaction</summary>

Before a compaction (manual or automatic), tells the summary which nomd items
the conversation has, with each one's current state: name them by number with
what the work needed, and do not rebuild them from older versions or the
changes sent since. nomd sends them again after the compaction.

</details>

<details>
<summary><b>PreToolUse</b>: says who is calling, and brings the rules of a command</summary>

On nomd's own MCP tools: records which conversation makes the call, and from
which folder, so the MCP server works in it and on the branch of the worktree
it is in, not the one the server started in.
Its process outlives a `/clear`, after which Claude Code goes on in another
session, and another conversation in the same worktree may have started since.

A subagent shares the session and the MCP server with the agent that started
it, but not its conversation, so each subagent gets whole the items it has not
seen yet, even if the main conversation has them.

It also runs before each shell command (the `Bash`, `PowerShell` and `Monitor`
tools), which costs about 21 ms per command on Windows: it brings the rules
the command triggers, and records whose conversation each `nomd` in the command is, so the `nomd` a
subagent runs in the shell counts as that subagent's too (its shell knows only
the session).

</details>

<details>
<summary><b>SubagentStart</b>: guides a subagent</summary>

Gives the subagent a short guide to nomd: its conversation starts without the
session's context, it claims what it changes, and it leaves the handoff to the
agent that started it.

</details>

<details>
<summary><b>SubagentStop</b>: releases the subagent’s claims</summary>

Releases the claims the subagent still holds. A subagent claims as
`session-N/<agent>`, so two subagents of one session keep off each other's
items; `nomd stats` counts subagents apart.

</details>

<details>
<summary><b>SessionEnd</b>: closes the session</summary>

Closes the session with the commit it ended on and releases its claims. If it
left no handoff, nomd writes one from the session's draft (below), and a model
rewrites it from the transcript in the background.

</details>

Every hook but `PreToolUse`, `SubagentStart` and `SubagentStop` also keeps a
**draft** of the session: the user's last message (cut), the files changed,
the commit, and what it wrote to the database. A
session that ends without `record_session`, or dies, still leaves a pending
handoff, marked *automatic*: first from the draft, then summarized by Haiku
from the transcript (about US$ 0.01, run outside the session;
`NOMD_SUMMARY=off` keeps only the draft). A session that only answered
questions leaves none. Resumed, a session with an automatic handoff gets a
new one when it ends again if it wrote to the database, committed or changed
files since; otherwise the old one stays. When the brief and the pending handoffs leave less
room than 200 characters of each part, the automatic handoff is recorded
whole but closed: it is on the web page, and the start only names its
session, in one line, while the handoffs that took the room are pending.

![What you pointed at (a cited item, a file path, a trigger word) goes in without a judge; what only a text match or the git diff brought needs a score of 2 and the relevance judge. Blockers and parents come along, and all of it fits a budget of 2,000 tokens.](docs/images/selection.svg)

Words are a weak signal: "continuar" matches every item that says
"continua", and two common words of the project match half the database. So
the entries only a text match or the git diff brought go to a **relevance
judge** with the message and the newest handoff, and only those it says the
agent needs are injected. A `#12`, or a path the user wrote that at most four
open items cite, is never judged (see
[Pointing the agent at an item](#pointing-the-agent-at-an-item-write-12)).
By default the judge is TypeSafe AI's Jev (`TYPESAFE_API_KEY`, see
[The relevance judge: Jev](#the-relevance-judge-jev)), one yes/no
question per entry, kept from a probability of 0.6, about half a second a
message (see [Numbers so far](#numbers-so-far)); `NOMD_RELEVANCE=claude`
uses Haiku through the Claude Code CLI (3 to 6 seconds), and `off` keeps the
mechanical selection. Without an answer from a judge, a file's points are
shared among the open items that cite it, so a `README.md` that a dozen cite
brings none of them by itself. If the judge fails or times out, that
selection goes in, and the agent is told so once per conversation, with the
reason, to pass it on to you; the entries that went in unfiltered are marked `judge_failed`,
and `nomd stats` counts the messages it failed on. The message (a key in it
masked as `[secret: <kind>]`, from the hook and from `nomd context --prompt`
alike), the handoff and the start of each candidate go to that provider.

`nomd context --prompt "<message>"` prints what a message would inject,
without recording anything; `--judge compare` shows what Jev and Haiku each
keep, and how long they took. `--judge jev` or `claude` runs that judge, with
the model `NOMD_RELEVANCE_MODEL` gives it when `NOMD_RELEVANCE` picks it, and
fails when it is not available.

### Branches and worktrees

Every write records its branch. When a branch is merged, its writes simply
stay. When it is **discarded**, its work is reverted in the database too:

```
nomd branch ls                 # branches with writes, and whether git says merged / gone
nomd branch discard feat-x     # dry run: what would be reverted, kept, or conflicts
nomd branch discard feat-x --yes
```

Until a branch is merged or discarded, every item it wrote to shows
`[pending on <branch>]` wherever it is listed or shown, in every worktree,
so another branch's agent does not take that state as final.

Tasks and debt created on the branch are discarded; status, claims and links
it changed are restored; notes, decisions, bugs, rules and items marked
`--permanent` are kept (knowledge outlives the branch); a field that someone
changed elsewhere since then is reported as a conflict and left alone, unless
it is already as it was before the branch.
Handoffs from other branches that one of its sessions closed are pending
again, every one of them, even past the start's 3,500 tokens: the budget is a
guide held where someone chooses what to write (a brief, a handoff), and a
handoff the start cannot fit is left out whole and named (the first eight by
id, then how many more, if any), for `todo`. The branch's own handoffs stay
as it left them, closed ones included: they tell of the work the discard
reverts.
Merged branches, including merged-and-deleted ones, are detected from git.

The base branch, whose writes are definitive, is recorded by `nomd init`
(`origin/HEAD`, else the current branch). Renamed afterwards (`git branch -M
main` after an init on `master`), `nomd verify --fix` follows the rename;
`nomd branch base main` sets it by hand.

### Keeping it healthy

- `nomd verify [--fix] [--quick]`: SQLite integrity, foreign keys, FTS
  consistency, stale search columns, dependency cycles, claims on items
  that are not started work, decisions and notes neither open nor discarded,
  superseded items and duplicates still open, links made both ways round,
  rules whose scope is not a valid glob,
  stale claims and sessions, branches to resolve, the markdown archive against its inventory.
  The findings `--fix` repairs are marked `(fixable)`, and it is suggested
  only when one is; with `--fix` they come back `(fixed)`, or `(repair
  failed)` with a non-zero exit. The rest is only reported, with what to
  run when there is something to do.
- `nomd backup`: consistent copies with `VACUUM INTO`, rotated (7 daily, 10
  manual, 3 before each schema migration).
- `nomd export`: the whole database as deterministic text, for reading and
  diffing.
- No secrets: keys, tokens and passwords (known formats such as `sk-`,
  `ghp_` or AWS keys, `password=`-style assignments, private keys, long
  random strings) are refused in what an agent writes (an item's references
  included), with an error that
  names the field but never echoes the value, and masked as
  `[secret: <kind>]` in what nomd captures (your messages, imported
  markdown, the automatic handoff) and in what it sends to a model (your
  message to the relevance judge, the transcript to the summary).
  `nomd verify` finds the ones an older version stored; `--fix`, without
  `--quick`, masks those in what nomd captured, in the history and in what no
  command writes again (the summary of an item, what tells a topic from
  another, the handoff of an ended session, the texts of a review round).
- Schema upgrades: a newer nomd migrates the database when it opens it, and
  older binaries then refuse it. So the hooks warn instead of blocking your
  messages when the database is newer than they are, and a running MCP
  server refuses its calls until you restart it (`/mcp`) with the new
  binary. When the schema is the same, an older MCP server keeps working and
  says once a session that a newer nomd has opened the database, so that you
  reconnect it.
- `nomd web`: a page on `http://127.0.0.1:7700/` laid out like the
  files nomd replaces (rules, handoff, TODO, decisions, debts, notes, topics),
  with filters by kind, status, topic, priority, branch and text. The browser
  tab and the top of every page name the project, to tell several apart: by
  its folder, or as you call it with `nomd name "..."`. Item bodies
  are rendered from Markdown (lists, code, bold, links, headings), with their
  images. A Sessions tab lists every session with the `nomd stats` numbers,
  and each session's page shows its whole log, in order: every call (each MCP
  tool with its arguments, each CLI command the agent ran, each hook with the
  message and the commits it saw, read-only calls included, with what it
  failed with), everything nomd put into the conversation (the usage guide,
  headings, the Stop hook's request and the MCP server's instructions
  included) with why it came (signals, score), its tokens and what became of
  it, and every change the session wrote; filtered by kind, item and
  conversation (main or a subagent), a page at a time. A Docs tab lists every
  command and MCP tool with a summary and, opened, its usage and arguments,
  read from the binary's own definitions. Every page is also in Portuguese,
  under `/pt/`, with a link to switch. It writes only through its forms
  (from this machine and this page only: the `Host`, the `Origin` and a
  per-process token are checked), as the CLI writes, each change in the
  item's history: **Waiting on you** lists the questions the agents left
  for you, each a form whose answer is written to the database, then what
  you told to wait, each with a form to release it; and an item's page
  edits its fields (title, body, kind, priority, parent, due date, topics,
  files), moves its status the ways that fit the one it is in (unblock,
  block, back to the to-do list, close as done, approve or return work in
  review, reopen, discard), archives a closed one, adds and removes its links
  and lets go of a claim. On **Rules**, each rule's text, scope, triggers, always and active
  are edited the same way, and on **Workflows** each workflow's text.
  A form made before an agent changed the item does not undo that change: the fields you did not touch are left alone, one you changed
  that the agent changed too is refused, showing what is there now and keeping
  what you typed, and so is a status move or a claim release from a status or a holder the item
  no longer has. The check and the write are one transaction.
- `nomd attach 12 screen.png`: an image (PNG, JPEG, GIF, WebP) for an item,
  copied into `files/` next to the database; the body names it as
  `![alt](name)`. The page shows it; the agent's context carries only the
  text. `files/` is not in the backups (stored files never change).
- `nomd stats`: per session, tokens injected and what happened to each item
  given: **hit** (changed), **read** (pulled), **noise** (never touched), and
  **misses** (items the agent had to look up without being given them).
  `--baseline CLAUDE.md TODO.md` estimates what the markdown files cost.
- `nomd eval`: whether the context selection still brings what matters. A
  synthetic project (a fictional clinic's booking system: 93 items, 12
  rules) and an answer key of 50 cases, both in `crates/nomd/eval/` and
  built into the binary, go through the start of a session, messages,
  `claim`, the first `show` and `search`. It prints recall, precision and
  tokens per tool, what each signal brought, and a verdict, `healthy` or
  `regressed` (a failing exit), against thresholds kept with the cases. It
  needs no project database and no network: Jev's answers are recorded
  (`--judge jev --record crates/nomd/eval/jev.json` records them again), and
  CI runs it with the tests. `--out eval.db` writes the project's database,
  for the other commands to read.
- `nomd calibrate`: the token estimate against Claude's own count, for who
  develops nomd; no hook runs it. Alone, it shows the samples it would take
  from the texts nomd injected, and sends nothing. `--send` sends them,
  secrets masked, to Anthropic's `count_tokens` (free; a Claude Console key
  in `ANTHROPIC_API_KEY`, set for this command only: Claude Code reads the
  same variable) and prints the error by kind of text and the ratio to write
  in the code. `--model` picks the tokenizer. `--file` counts files too, to
  compare: with `--send`, their contents are sent as well, masked the same
  way. `NOMD_COUNT_TOKENS_URL` changes the address the texts go to, and the
  key goes there with them.

## Install

```sh
cargo install --locked --git https://github.com/mistergodoy/nomd nomd
```

builds the latest commit on `main` with Rust 1.89 or newer (`--tag vX.Y.Z`
builds a release instead). Or download a binary for Windows, Linux or macOS
from the [releases](../../releases). The Linux ones (x86_64 and aarch64) are
static (musl): they run on any distribution, whatever its glibc version.
Requires git on the `PATH` for branch tracking.

### The relevance judge: Jev

nomd is integrated first with **Jev**, TypeSafe AI's decision model: it
does not write text, it answers yes/no questions about a content with a
probability. nomd asks it one question per entry that only a text match or
the git diff brought ("does the agent need this to answer this message?")
and keeps the entries from 0.6. A cited `#12` never goes to the judge, nor
does a path in the message that at most four open items cite.

To turn it on, create an API key in your TypeSafe AI account
([typesafe.ai](https://typesafe.ai)) and put it in the `TYPESAFE_API_KEY`
environment variable of the user that runs Claude Code, then open a new
session (the hooks read the environment when Claude Code starts):

```sh
setx TYPESAFE_API_KEY "<key>"                # Windows
export TYPESAFE_API_KEY="<key>"              # Linux / macOS, in your shell profile
nomd context --prompt "fix the upload retry" # shows what the judge kept and dropped
```

- **Without the key** nothing breaks: the selection is mechanical, and every
  entry that a text match or the diff scored over the bar goes in, up to the
  message budget. In the measurement below, Jev let 3 unneeded entries in
  over 14 messages; without a judge, all 118 entries it read were
  candidates. `NOMD_RELEVANCE=claude` uses Haiku through the Claude Code CLI
  instead (3 to 6 seconds a message, and looser: 29 unneeded entries), and
  `NOMD_RELEVANCE=off` turns the judge off. Any other value, or `claude`
  without the command, counts as a judge that failed: the agent is told.
- **What leaves the machine**: with the key set, each part below goes to
  `api.typesafe.ai` by itself, and has its switch.
  - On a message: the message, the start of the newest handoff, and the
    title and first 400 characters of each candidate item (up to 12) and the
    text of each candidate rule (up to 12); nothing when no entry needs
    judging (most messages that cite `#12` or say "continue"). When work is
    claimed or first shown, the item's title and first 400 characters go in
    place of the message. `NOMD_RELEVANCE=off` turns it off.
  - On a new item: its title and whole body, the names and descriptions of
    the project's topics, and the title and first 1,500 characters of up to
    11 items close to it. For a decision or a note, also up to 6 decisions
    and notes, the same way, and the first 1,500 characters of up to 3
    rules; for a decision, the whole objective too (an item made a decision
    goes with the objective alone). `NOMD_KIND_JUDGE=off` turns all of it
    off: the second opinion, the check for repeated items, the suggested
    links, the contradictions and Jev's reading against the objective.
  - On a decision whose title or body changes: its title and whole body,
    with those decisions, notes and rules. On a new rule: its text, with up
    to 6 decisions and 6 rules, cut the same way. The same
    `NOMD_KIND_JUDGE=off`.
  - On work returned from review: the item's title and whole body, what was
    submitted and what the review found missing. The same
    `NOMD_KIND_JUDGE=off`.
  - On a new topic, or a new description or alias of one: the names,
    aliases and descriptions of the topics, the new ones included.
    `NOMD_JUDGE=off`.

  Two parts go to Anthropic, through the Claude Code CLI: the topics, when
  there is no key (`NOMD_JUDGE=off` too), and, with the key or without it,
  the end of the transcript of a session that left no handoff
  (`NOMD_SUMMARY=off`). `NOMD_RELEVANCE=claude`, `NOMD_KIND_JUDGE=claude`
  and `NOMD_JUDGE=claude` send there what those judges read (the kind judge
  only the new item and the topics: the other checks need Jev).
  `NOMD_RELEVANCE_URL`, `NOMD_KIND_JUDGE_URL` and `NOMD_JUDGE_URL` replace
  Jev's address, for a proxy of your own: the key goes there too.
- **Cost and time**: about US$ 0.04 per million input tokens, output free.
  A message with 12 candidates is about 6,500 tokens, so about US$ 0.0003,
  answered in 0.3 to 0.5 seconds. If Jev fails or takes over 15 seconds
  (or what is left of the message hook's time, if less), the message keeps
  the mechanical selection.
- **Topics too**: with the key, Jev is also the judge that compares a new
  topic, description or alias with the existing topics. Without it, Haiku
  through the Claude Code CLI does it, as before; `NOMD_JUDGE=claude` keeps
  Haiku with the key (and a Claude model in `NOMD_JUDGE_MODEL` needs it),
  `NOMD_JUDGE=jev` wants Jev only, `NOMD_JUDGE=off` turns the check off.
  Only topic names, aliases and descriptions go out.
- **A second opinion on new items**: when an item is created
  (`create_item`, `nomd add`), Jev reads its title and whole body, before
  the item is written and at the same time as the check below: a creation
  waits for the slower of the two, and one cancelled meanwhile (Esc)
  creates nothing. The item is always created as asked; the answer adds a
  note when Jev reads it as another kind (a note that describes a defect is a bug) or as holding
  another item of its own: a decision in a task, a bug in a test report, a
  debt in a task. Recorded only inside, it does not reach later work as
  what it is (a task closes and its decision with it), so the note asks the
  agent to write it as its own item, linked to the first. It also picks
  the project topic the item is mainly about: an item with no topic, or
  whose main topic (from 0.8) is not among its tags, gets a note with the
  tag to add, since work on a subject finds items by topic.
  `NOMD_KIND_JUDGE=claude` uses Haiku, whose notes name it and show no
  probability (it answers yes or no, so each reading other than the
  agent's is a note); `NOMD_KIND_JUDGE=off` turns it off
  (with any other value, or `claude` without the command, the answer says
  the check did not run);
  if Jev fails or takes over 10 seconds, the item is created all the same.
- **Nothing recorded twice**: before an item is created, the live items of
  its kind closest in words (up to 5) go to Jev with it. When Jev reads it
  as the same thing as one of them, it is not created: the answer shows
  that item, with the start of its body (up to 1,500 characters) to compare
  the two, to be complemented instead (`update_item`, or `nomd update N
  --append` in the CLI), so a subject stays in one item.
  The item is checked first: one nomd would refuse (a secret above all, an
  empty title, a tag that is not a topic) is refused before anything goes
  to Jev. `not_same_as` (`--not-same-as` in the CLI) creates it anyway once the
  agent has compared them. `nomd similar 12` shows what the check sees. With the
  items of this project, new items rewritten from 30 existing ones found
  their source 58 times out of 60; among the real items, 7% named another.
- **Links between items**: the same request asks which items of any kind
  close in words (up to 6, done work included) bear on the new one. Once
  it is created, the answer suggests those Jev reads as related from 0.9,
  with the `link` to make, but for what the creation already tied it to
  (its parent, or what the promotion of a round linked); Jev only
  suggests, the agent checks and decides (a linked item comes along when
  the work it bears on is claimed or shown). On this project's items, Jev found 50 of the 57 links already
  made among the candidates. Of the 110 pairs it suggested that had no
  link, read one by one: from 0.95, 52 of 56 right and none wrong (in 49,
  one item already cites the other by number); between 0.9 and 0.95, 43
  of 54 right, 9 arguable and 2 wrong. A text that cites `#N` with no
  link (a new item, an edited body, a done summary) gets the link
  suggested too, without a judge: this project had 464 such citations.
  `nomd citations` lists the ones already written, item by item, to
  review: it links nothing.
- **Contradictions**: when the new item is a decision, the same request
  also sends the live decisions and notes closest to it in words (up to
  6, as above) and the active rules closest to it (up to 3, the first
  1,500 characters of each), and asks whether the new decision diverges
  from or contradicts each. The decision is created all the same; the
  answer names each one Jev reads so from 0.7, for the agent to look at
  both and decide: discard the old one and link `supersedes`, correct one
  of them, or leave both. On this project, 15 decisions written to
  contradict one already recorded (a decision, a note or a rule) named it
  from 0.81 in two runs; 15 written to agree with one never passed 0.61;
  the 82 live decisions, each against its candidates, got two notes, one
  of them a real divergence between two decisions. A new note is asked the
  same in the request of its creation; an edited title or body of a
  decision (`nomd update`, `update_item`) and a new rule (`nomd rule add`,
  `create_rule`, against decisions and up to 6 rules) in a request of their
  own, after what nomd would refuse is refused. They are written all the
  same, and so they are when Jev fails, which the answer says. Of 12 notes and 12 rules written to contradict something
  recorded, 11 of each named it; 24 written to agree never passed 0.27. Of
  10 edits that contradict another item, 9 named it when the body was
  rewritten, and 6 or 7 when the change only went on top of the old body.
- **The objective**: when the project has one (`nomd objective --set`,
  where it wants to go, in your words), the same request also sends it
  whole with a new decision and asks whether the decision diverges from
  it. Here you decide, not the agent: a decision Jev reads so from 0.6 is
  created together with a question to you, a task waiting on you (`nomd
  web` shows it under Waiting on you) with three answers: keep the
  decision, discard it, or change the objective. While there is an
  objective, a decision Jev was asked about and could not read is not
  recorded: if Jev does not answer, or the objective changes while it
  reads (or the item's text, when one is made a decision), the decision
  is refused and the agent tries again. With no judge configured at all,
  the agent checks it: a decision is refused until the agent gives its own
  reading against the objective (`--objective agrees|diverges`,
  `objective` in `create_item`), and one it reads as diverging goes to you
  the same way. The reading names the version of the objective it is of
  (shown with the objective: `--objective-version`, `objective_version`),
  and one of a version you have since rewritten, or cleared, is refused,
  with the objective as it is. `nomd import-md` checks each decision it
  brings the same way, and so do making an item a decision (`nomd update
  --kind decision`, `update_item`; a discarded item is reopened first, and
  the agent's reading names the version of the item's text too,
  `--item-version`, `item_version`, refused once another write rewrites
  it) and promoting a decision from a review round (`nomd round promote`).
  With no judge, an import and a promotion, where no agent reads each
  decision, record every one with the question to you, and you read it
  after.
  Against an objective
  written for the test, 12 decisions written to diverge from it came from
  0.64 in two runs (ten from 0.87); 12 written to agree with it, or to
  settle what it does not speak to, never passed 0.47; the 104 live
  decisions of this project, at most 0.50.
- **The priority of work returned from review**: when a reviewer returns
  a task, bug or debt without giving the priority of what is left, Jev
  picks it, at the return, from the item, what the submission says was
  done and what the review found missing (one of P0 to P4, whatever its
  probability, which the reply and the history show). A priority the
  reviewer gives, or you on the web page, is the decision instead. If Jev
  fails, takes over 10 seconds or answers without a probability, or the
  item changes while it reads, the return is written all the same and the
  priority stays, saying why. If someone else returned the item and it
  was submitted again while Jev read it, the return is refused: what the
  review found missing was of the submission before. A key an older item
  still holds goes to Jev masked, and why the priority stayed never shows
  a key, your TypeSafe one included, even when Jev's error echoes it.

## Quick start (Claude Code)

```sh
cd your-repo
nomd init --hooks                    # database + hooks in .claude/settings.local.json
claude mcp add nomd -- nomd mcp      # the MCP tools for the agent
```

Already on markdown files? The next section moves them into the database.

A new database starts with [review before
done](#review-and-questions-only-you-answer) on: a task, bug or debt closes
when another conversation, or you, approves it. `nomd review off` turns it
off.

`init --hooks` also turns off Claude Code's auto memory in that project, so
the database is the only memory (`--keep-auto-memory` to keep it). What the
auto memory already holds for the project is not loaded any more either:
`init` says so, and `nomd md scan` (next section) converts it too.

The MCP server also brings a skill: type `/nomd:handoff` before `/clear` and
the agent records its handoff while it still has the context. It takes Claude
Code 2.1.331 or newer, where [skills from MCP
servers](https://code.claude.com/docs/en/mcp#use-skills-from-mcp-servers) are
available (not in `claude -p`, for one); without it, ask the agent to record
the handoff. Earlier versions of nomd wrote the skill to
`.claude/skills/handoff/`: `init --hooks` removes that file if it is as nomd
wrote it, and keeps one you edited.

The hooks are written in exec form (`"command": "nomd", "args": ["hook",
"<event>"]`), which Claude Code 2.1.139 and newer starts with no shell in
between: on Windows, about 50 ms less per hook than through Git Bash. Hooks
an earlier `init --hooks` wrote as `"command": "nomd hook <event>"` are moved
to that form, not added twice. A hook of nomd's already in the project's
`.claude/settings.json` or in your own `~/.claude/settings.json` is not added
again: Claude Code runs the hooks of every settings file. One that an `if`
keeps to some calls (`Bash(git *)`) does not count, nor does one there under
a matcher nomd cannot read. If an older Claude Code ignores `args` and
runs `nomd` alone, nomd takes the event from the hook's input, so the hooks
still work. After updating nomd, run `init --hooks` again in each project: it
adds the hooks an earlier version did not install, such as the one before
shell commands.

Claude Code reads MCP servers when a session starts and hooks right away:
after `claude mcp add`, open a new session to get the tools. Without them the
agent is told to use the CLI, which does the same, handoff included
(`nomd handoff --summary "..." --next "..."`).

## Other harnesses

`init --hooks` installs Claude Code's hooks, and `init --harness codex`,
`kimi`, `zcode` or `opencode` that harness's. In any other harness that runs
a stdio MCP server, nomd works through its MCP server: register `nomd mcp
--harness <h>` there, and its instructions carry the whole usage guide
(where nomd's start hook runs, they only point to the guide that hook
brings).

### Codex (CLI, IDE extension, ChatGPT desktop)

```sh
cd your-repo
nomd init --harness codex     # database + .codex/hooks.json + .codex/config.toml
```

Codex's CLI, its IDE extension and the ChatGPT desktop app, which runs
Codex, read the same project files. `init --harness codex` writes, in the
worktree's `.codex/`:

- `hooks.json`: nomd's hooks in Codex's format, each as `nomd hook
  --harness codex <event>`. Codex runs a hook's command through a shell
  (`cmd /C`, with no window, on Windows). SessionStart runs for each of
  Codex's sources (`startup|resume|clear|compact|fork`: a forked thread is
  a new session). SessionEnd gets the 3 seconds Codex allows it at most, the
  others 30; there every wait for the database, to the hook's end, gives up
  within 2 seconds, so that a database another session keeps busy fails the
  hook, saying why, instead of Codex killing it (the session then stays
  open, as one whose process died, until a start's `verify` ends it a day
  later).
- `config.toml`: the MCP server, `[mcp_servers.nomd]`, running `nomd mcp
  --harness codex`, with nomd's variables passed on (`env_vars`: `NOMD_DB`
  and the judges'). Codex gives an MCP server only a few variables of its
  own.

Both are merged into what is there: other hooks and servers, the settings
and the TOML's comments are kept, and a second run changes nothing. A hook
of nomd's already there is read by what Codex runs it for (on Windows its
`commandWindows`, when it has one): under a matcher of yours that covers
nomd's (`*`, `Bash|mcp__nomd__.*`) it stays as it is, with its options, and
only what no hook of nomd's runs for is added (a SessionStart of `startup`
alone gets a group of `resume|clear|compact|fork`; a SubagentStart of
`worker` alone, one of every other agent type), in groups at the end: no
group or hook already there is taken out, moved or changed, since Codex
keys each hook's trust by its place. Under a regular expression of yours on
SubagentStart or SubagentStop that nomd cannot tell, by its structure,
matches every agent type (`.*` does; `^(?:worker|my-.*)$` leaves out an
agent of yours named `reviewer`), nothing is added, since a group for the
others would run nomd's hook twice for some, and `init` says so. nomd's
server, already running `nomd mcp --harness codex`, gets the variables its
`env_vars` lacks, yours kept.
`.codex/` goes into the repository's `.git/info/exclude`, unless git already
leaves it out (git is asked, so its negations, its order and
`core.ignoreCase` count); `init` says
when a `.gitignore` takes it back in. Codex reads a project's
`.codex/` only once you trust the project, and runs its hooks only once you
have reviewed them: open Codex in the project, trust it, and run `/hooks` to
trust nomd's (a hook that changes asks again). Then start a new session.
Codex runs nomd's tools without asking for approval, by what each says it
does (its MCP annotations), except `merge_topic`, which cannot be undone:
Codex asks before it, and `codex exec` refuses it. Those annotations speak
only of what a tool writes in the project: they do not say that some tools
send text to an external judge, which has its own switches ("What leaves the
machine", under
[The relevance judge](#the-relevance-judge-jev)).

With the hooks, Codex gets what Claude Code gets: the start, the context of
each message, the rules before shell commands, the handoff asked for at the
end of a turn, and the start again after a compaction (SessionStart
`compact`). Codex passes on about 2,500 tokens of a hook's text whole,
counting a token as 4 bytes of UTF-8, so there the start is cut in bytes,
not in characters (accented or Chinese text takes 2 or 3 bytes a letter); on
Windows Codex runs shell commands with PowerShell, and the rules read them
so. Each MCP call works in the conversation that makes it, by the call's id
and the session Codex sends in `_meta` (`callId`, `sessionId`); the agent's
`nomd` commands take their session from `CODEX_SESSION_ID`. A subagent works
in its parent's session, under its own id. In Codex's sandbox
(`workspace-write`, the default) the agent's commands cannot write in
`.git/`, where nomd's database is by default, nor outside the workspace:
there the agent's `nomd` commands only read, leaving out what a read
records on the side (the session's log, the pull `show` counts, the
handoffs `nomd handoff` read), and a write fails saying to use nomd's MCP
tools, which Codex runs outside the sandbox and which write. nomd takes
its command for Codex's agent's when the session comes from
`CODEX_SESSION_ID`: one left in a terminal, while the command works in
another session (`CLAUDE_CODE_SESSION_ID`, `NOMD_SESSION_ID`), changes
nothing there. Opening the database's folder to the sandbox
(`writable_roots = ["<repo>/.git/nomd"]` under `[sandbox_workspace_write]`)
does not work on Windows: Codex (0.178.0, elevated sandbox or not) then
refuses to run any of the agent's commands, a writable folder inside a
read-only one being what it "cannot reopen". `init` does not write it.

### Kimi Code

```sh
cd your-repo
nomd init --harness kimi      # database + .kimi-code/mcp.json + the plugin's folder
```

Kimi Code has no hooks of a project, only yours and those of the plugins you
install. So `init --harness kimi` writes the MCP server in the worktree's
`.kimi-code/mcp.json`, merged into what is there and left out of git
(`.git/info/exclude`), and a plugin with nomd's hooks in nomd's folder of
the user, and prints the command that installs it in Kimi Code:
`/plugins install <folder>`. Once is enough for every project: in one with
no nomd database the hooks do nothing. Kimi Code runs its own copy, so
install it again when `init` says it changed. It reads the project's
`.kimi-code/mcp.json` only once you trust the project (`kimi -p` needs
`KIMI_CODE_TRUST_WORKSPACE=1`), and asks before each call of nomd's tools
unless a permission rule of yours allows `mcp__nomd__*`. Without the plugin
the agent has nomd's tools but not its guide, since Kimi Code does not read a
server's instructions: tell it in the project's `AGENTS.md` to call `todo`
first and `record_session` before ending.

Kimi Code then gets the start, the context of each message and the handoff
asked for at the end of a turn. What differs there:

- No start hook runs after a compaction: your next message brings the start.
- The rules triggered by shell commands do not reach the agent: Kimi Code
  passes on nothing a hook says before a command. Give such a rule words
  too.
- What waits on you is not shown at the end of a turn; `nomd web` and `todo`
  have it.
- A tool call does not say which session makes it: with two sessions open
  in one worktree, the server works in the newest.

### ZCode (Z.ai)

```sh
cd your-repo
nomd init --harness zcode     # database + .zcode/config.json
```

`init --harness zcode` writes nomd's hooks and its MCP server in the
worktree's `.zcode/config.json`, merged into what is there and left out of
git (`.git/info/exclude`). ZCode runs them only once you trust them, in
Settings > Hooks and Settings > MCP Servers, or with `zcode hooks trust` for
the hooks (one that changes asks again);
then start a new session. If the project keeps its MCP servers in
`.agents/mcp.json`, ZCode ignores that file once `.zcode/config.json` has
one: `init` says so, and which file to copy them to. A project cannot turn
ZCode's own memory off, only you: in the app it is off unless you turned it
on (Settings > Memory); in the CLI it is on, until `~/.zcode/cli/config.json`
has `"features": {"memory": false}`.

ZCode gets what Claude Code gets: the start, also after a compaction, the
context of each message, the rules before shell commands (the first
rule with a command trigger adds that hook, which ZCode asks you to trust) and the handoff asked for at
the end of a turn. Each tool call names its session in `_meta`, and a
subagent's its parent's too, where it works under its own id. ZCode's hooks
do not say whose subagent it is, so a subagent gets a rule with a command
trigger before every command that matches it, not only the first. What waits on
you is not shown at the end of a turn; `nomd web` and `todo` have it. ZCode has no
hook for the end of a session: one stays open until a start's `verify` ends
it, a day later.

The setups of Kimi Code (2.11.0) and ZCode (0.18.4) follow their
documentation and source code, and have not yet been run in the real
programs.

### OpenCode

```sh
cd your-repo
nomd init --harness opencode  # database + .opencode/plugins/nomd/index.ts
```

OpenCode 2 has no hooks that run a command: `init --harness opencode` writes
a plugin, which OpenCode loads from the project with nothing to install. It
runs nomd's hooks (`nomd hook --harness opencode <event>`) and registers the
MCP server, unless your `opencode.json`, which `init` does not touch,
already has one named `nomd`. The plugin's folder goes into the repository's
`.git/info/exclude`, unless git already leaves it out. Running `init` again
updates the plugin; a file there that nomd did not write stops it, with
nothing changed. nomd runs before each shell command only once a rule has a
command trigger: the first one turns that on in the plugin.

With the plugin, OpenCode gets the start, the context of each message, the
handoff asked for at the end of a turn, the start again after a compaction
and the rules of a shell command, which reach the agent right after the
command, not before it. A subagent, which in OpenCode is a session of its
own, works in its parent's session, under its own id. Two things differ from
Claude Code: when nomd fails, the message goes on with a note saying so,
since a plugin has no way to hold it back; and what the Stop hook tells you
alone (the items waiting on your decision) is not shown.

The plugin was written for OpenCode 2.6.7, against its documentation and
source, and tried only outside OpenCode; its API for sessions is still
marked experimental there. In a remote workspace the plugin does nothing.

### DeepSeek Harness

```sh
nomd init --harness dsh       # the database, and the lines for dsh's YAML
```

In DeepSeek Harness (`dsh`, a preview) nomd works through the MCP server
alone: the bridge that would run its hooks is still experimental. The server
goes in `~/.dsh/cordis.patch.yml`, which is yours, for every project: `init`
says the lines and writes nothing there. Start `dsh` in the project's
folder, where the server looks for the database. dsh does not tell the
server which conversation makes a call, so the conversations of one dsh
share one session of nomd's. The lines follow the documentation of dsh
0.4.0-alpha.1 and were not tried in it.

### Where nomd has no hooks

In DeepSeek Harness, or any other harness whose hooks nomd does not install,
it works through the MCP server alone: the agent starts from
`todo` and ends with `record_session`, as the guide asks, but gets no
context per message, no handoff asked for at the end of a turn and no rules
before shell commands. Where the harness names the conversation in each
tool call, each conversation gets a session of its own, opened
under that name; elsewhere the server works in the newest session that
harness's nomd hooks opened in the worktree, or in one of its own. A session
a server opened ends when the last server working in it stops: a
conversation resumed in another process, while the first runs or after it
died, keeps it open until then.

| Harness | MCP server | nomd's hooks | Session of the agent's `nomd` |
|---|---|---|---|
| Claude Code | `claude mcp add nomd -- nomd mcp` | `nomd init --hooks` | `CLAUDE_CODE_SESSION_ID` |
| Codex (CLI, IDE extension, ChatGPT desktop) | `nomd init --harness codex` (`.codex/config.toml`) | `nomd init --harness codex` (`.codex/hooks.json`) | `CODEX_SESSION_ID` |
| Kimi Code | `nomd init --harness kimi` (`.kimi-code/mcp.json`) | the plugin `nomd init --harness kimi` writes | `KIMI_CODE_SESSION_ID` |
| OpenCode | `nomd init --harness opencode` (its plugin) | `nomd init --harness opencode` (its plugin) | `OPENCODE_SESSION_ID` |
| ZCode (Z.ai) | `nomd init --harness zcode` (`.zcode/config.json`) | `nomd init --harness zcode` (`.zcode/config.json`) | `CLAUDE_CODE_SESSION_ID`, which ZCode sets |
| DeepSeek Harness | stdio, `--harness dsh` | not yet | `DSH_SESSION_ID` |
| ChatGPT (web) | remote servers only: not supported | none | none |

The agent's `nomd` commands take their session from `NOMD_SESSION_ID`
(nomd's own, for adapters) or, without it, from `CLAUDE_CODE_SESSION_ID`,
`KIMI_CODE_SESSION_ID`, `OPENCODE_SESSION_ID`, `CODEX_SESSION_ID` and
`DSH_SESSION_ID`. A harness started from another's shell has both variables:
the session opened last that is still open wins, usually the inner
harness's (not when that one is an older session resumed); with none open,
the first in that order. A tool call that names its session in `_meta`
(OpenCode's `ai.opencode/sessionID`, ChatGPT's `openai/session`, Codex's `sessionId` to
`--harness codex`, ZCode's `session_id` to `--harness zcode`) works in it,
before any variable, and the server opens it under that id when no hook has
it open. The hooks themselves take each
harness's input in the format Codex, Kimi Code and ZCode copied from Claude
Code, as `nomd hook --harness <h> <event>`: the harness goes before the
event, so a nomd older than that fails without blocking (written after the
event, the hook is refused: an older nomd would block the message on it).
DeepSeek and GLM are models: used through Claude Code, Codex or OpenCode,
nomd works as that harness allows.

### DeepSeek and GLM as models

DeepSeek and Z.ai document how to use their models in Claude Code, Codex and
OpenCode. The hooks, the MCP server and the session are the harness's,
whatever the model: set nomd up for the harness, as above.

What changes is where nomd's own questions to a model go. The judges that
run through the Claude Code CLI, and the summary of a session that left no
handoff, use the environment of the Claude Code they run in: with
`ANTHROPIC_BASE_URL`, `ANTHROPIC_AUTH_TOKEN` and
`ANTHROPIC_DEFAULT_HAIKU_MODEL` set as the provider says, they ask that
provider, with the model it gives for Haiku. nomd leaves
`CLAUDE_CODE_EFFORT_LEVEL` out of them: DeepSeek's recipe sets it to `max`,
more than a judge's short answer needs.

- In a terminal, outside Claude Code, variables that are only in the `env` of
  `~/.claude/settings.json` do not reach them: they run without your
  settings, and go to Anthropic or fail. Set the variables in the shell too.
- In Codex and OpenCode the judges still use the Claude Code CLI, if there is
  one, with what the shell gives them, not the harness's provider.
- Z.ai limits its Coding Plan to the tools it lists as supported. nomd runs
  Claude Code, which is one, but Z.ai does not say whether automated
  requests like these are allowed: `NOMD_SUMMARY=off` and `NOMD_JUDGE=off`
  turn them off.

This follows the providers' documentation of December 2026; it was not tried
with their endpoints.

## Migrating from markdown to the database

> [!IMPORTANT]
> The migration is the agent's, by **content**, not by file name: a
> `CLAUDE.md` may hold decisions, a `README` instructions for the agent, a
> `notes.md` tasks. Every `.md` is archived (inside `.git`, never deleted)
> and stays archived; you decide what comes back.

![The migration: scan, archive, a new session where the agent converts the files in a fixed order and puts each piece where it belongs, then you check the result, put back what you want and commit.](docs/images/migration.svg)

**Before you start:** nomd installed, `nomd init --hooks` and
`claude mcp add nomd -- nomd mcp` done (the [quick start](#quick-start-claude-code)),
and nothing uncommitted in the worktree, so the archive shows clearly in
`git status`.

**1. Measure what the markdown costs today** (optional, to compare later):

```sh
nomd stats --baseline CLAUDE.md AGENTS.md TODO.md   # the files your sessions load
```

**2. See the plan.** Nothing moves yet:

```sh
nomd md scan
```

It lists every `.md` git knows in the worktree (tracked, or untracked and not
ignored, subfolders included) with its lines, how many parts the agent will
read it in, the start of its SHA-256 and what happens to it. Only the agent
harnesses' own configuration stays: Claude Code's (`.claude/skills`,
`commands`, `agents`, `output-styles`, `plugins`), the skills and agents in
`.agents` (Codex, Kimi Code, OpenCode) and `.kimi-code`, and OpenCode's
agents, modes, commands, skills and plugins in `.opencode` (in the singular
folders too, `skill/`, `agent/`, which it still reads). Such a folder stays at
any depth, so a package's own (`packages/web/.claude/skills`) stays too.
`AGENTS.override.md` (Codex) and `AGENTS.local.md` are converted first, as
`AGENTS.md` and `CLAUDE.md` are. A file that would
not read whole as text also stays, with where it fails: saved in a legacy
encoding (CP1252, Latin-1), it needs saving as UTF-8 and scanning again.
UTF-16 with a byte order mark, what `>` writes in Windows PowerShell 5.1,
is read as text. A file that cannot be read at all (open in another program,
no permission) stays with the reason, and the others are listed; so does a
folder that cannot be listed, even one that stays anyway. To keep more
where it is:

```sh
nomd md scan --exclude "docs/site/**"
```

The list ends with Claude Code's auto memory of the project
(`~/.claude/projects/<project>/memory/`, or under `CLAUDE_CONFIG_DIR`), which
`init --hooks` stops it from loading. Those files are copied into the archive
and converted like the others, and the originals stay where they are. Leave
them out with `--exclude "~/**"`. A folder set by `autoMemoryDirectory` is not
found.

Below the list come the tracked files that name one of those to archive, with
the lines: code, tests, scripts, skills. Those that name it in code, out of a
comment, come first, since they may read it and would stop without it. Keep
such a file with `--exclude`, or have the agent adapt what reads it. A name
written without its extension is not looked for.

**3. Archive.**

```sh
nomd md scan --apply
```

Each file is copied to `.git/nomd/archive/<first 12 of its SHA-256>/<16 hex>/<its path>`,
in a folder of its own, checked against its checksum there and recorded,
and only then leaves the worktree: if any step fails, the file stays where
it was and the archive stops there, naming it. A file put back while it is
archived (`nomd md restore`, from another session), by any line of its path
and content (two scans at once may record it twice), stays where it is,
and the scan says so. A file with the same content as another still
archived is archived too, but the agent reads it only once (a copy of a
content that was put back is read again); an empty one (nothing but
blank lines, or nothing at all) is archived as already converted, since
there is nothing in it to read. Claude Code stops loading them, so nothing comes twice. Tracked
files now show as deleted in `git status`; the history still has them.

**4. Open a new Claude Code session.** Its start says how many files wait.
Ask for the conversion, for example:

> convert the archived markdown files into nomd

The agent first reads the inventory (`md_read` without an id), then works
in a fixed order:

1. the `AGENTS.md` and `CLAUDE.md` files, in any folder, which say how the
   project works and set the frame for the rest;
2. a subagent skims every other file (its outline and opening, with
   `md_read` and `skim: true`) and records with `md_classify` a one-line
   summary and its main subject: `rules`, `decisions` (and notes), `todo`
   (tasks, bugs, debts) or `other`;
3. the files of standing rules;
4. those of decisions and notes;
5. those of work to do;
6. the others.

The order is enforced: a part of a file is refused while a file of an earlier
step is still open, or while one is not classified, and the refusal names what
is missing. Files of the same step may be read at once by several subagents,
and a skim is free at any time.

The category only orders the work: each piece still goes where it belongs.
For each file the agent:

- reads it in parts of about 6,000 characters (`md_read`), cut between
  paragraphs and never inside a sentence or a code block, each part saying
  the headings it falls under;
- judges it by what it says and puts each piece where it belongs:
  instructions become rules, what the project is goes into the brief, work to
  do becomes tasks, bugs and debts, choices with their reason become
  decisions, findings become notes; it searches first, so nothing is
  duplicated, and drops what is done or stale;
- closes it with a one-line note of what it became (`md_done`, refused while
  a part is unread).

A big file may be split in batches of parts among several subagents. Each
reports what its parts became and what it dropped, and the agent that started
them closes the file, with one note for all of it: `md_done` refuses a subagent
that read only some of the parts. A part another conversation already read says
so.

The inventory also lists the tracked files that still name an archived one,
for the agent to fix before the removal is committed. It asks you before it
edits anything outside the repository (global agents, memories): no commit
undoes that.

At the end it tells you which files look needed where they were (a README,
a license, docs). A large project can take more than one session: the start
of each says what is still waiting.

**5. Check the result.**

```sh
nomd md ls        # every archived file, in the order: category, parts read, what it became
nomd rule ls      # the rules
nomd todo         # the to-do list
nomd web          # all of it in the browser
```

**6. Put back only what you want.** Files stay archived until you ask:

```sh
nomd md restore 4     # back where it was; later scans leave it
```

A file put back before its conversion that has archived copies (the same
content at another path) leaves the conversion to one of them, and the
answer says which.

**7. Commit** the removal of the markdown files (and whatever you put back).

`nomd import-md` is still there for a mechanical import by file name (and, for
decision records, by folder: `adr/`, `decisions/`), without moving anything.

## Working with nomd

From the CLI:

```sh
nomd add "Retry the upload on 503" -k bug -p 1 --file src/upload.rs
nomd plan --input plan.json          # a plan and its steps, recorded at once before the work
nomd link 3 blocks 5
nomd update 12 --append --body-file found.md   # complement an item: the text goes at the end of its body
nomd archive 12                      # a closed item, out of the lists (--undo brings it back)
nomd todo                            # to do: no open blocker, no open child
nomd todo 3                          # only the next 3, and how many more
nomd todo --tag upload               # only the items of a topic
nomd start --tag upload              # claim and start the next item of a topic
nomd focus upload retry              # this worktree works on these topics
nomd watch --item 12                 # wait until #12 closes, then print how it ended
nomd watch --topic upload            # a line per item that enters the topic
nomd rule add "Run cargo test before every commit" --always
nomd rule edit 4 "Run cargo test and clippy before every commit"   # the text; --scope and --always too
nomd rule add "Release notes are a summary" --when release --when-cmd "git tag*"   # brought by a word or a command
nomd rule when 5 --word release --word deploy   # replaces what brings a rule
nomd handoff                         # pending handoffs: where sessions stopped
nomd name "Online store"             # what tells its nomd web from another project's (default: the folder's name)
nomd brief --set "..."               # the project brief read by every session
nomd objective --set "..."           # where the project wants to go: a decision that diverges goes to you
nomd handoff --summary "..." --next "..."   # record this session's (from a plain terminal: one of its own)
nomd workflow set queue --file queue.md     # the prompt that empties the to-do list, saved once
```

### A plan, recorded before the work

A long plan that lives only in the conversation is lost with it. Once it is
approved, the agent records it whole with `create_plan` (`nomd plan`, the same
JSON): a task with the plan's text, and a task under it for each step, blocked
by the steps it waits on (the one before it, unless `after` says otherwise).
It is one write: if a step is refused, nothing is recorded. The guide that opens
every session asks for it.

```json
{"title": "Move the uploads to a queue", "body": "Why, how, what was ruled out.",
 "steps": [{"title": "Create the queue"}, {"title": "Send the uploads through it"},
           {"title": "Document it", "after": [1]}]}
```

From then on they are items like any other: `start` takes the next step, the
text is corrected with `update_item`, a step is added under the plan or
discarded, and the plan's own task comes into the to-do list when no step is
left. Where review is on, a step waits until the one before it is approved.
The plan's order is the `blocks` links: link an added step after the one it
follows and, when you discard one in the middle, link its neighbours.
Discarding any item that others wait on, while what it waits on is not done,
answers with the ones that no longer wait and the link that keeps the order.
`nomd web` shows how far it is ("3 of 8 done") on the item's page, in the
list of items and in what waits on the to-do page. The judges do not read a plan: search
before recording one.

### Workflows: the prompt you would write again

"Start the next item until none is left, one subagent an item, one at a time,
no review here": a prompt like that is saved once, as a workflow. In Claude
Code each workflow is a command, by the MCP server's prompts:

```text
/mcp__nomd__queue                    empty the to-do list, a subagent an item, one at a time
/mcp__nomd__review                   review what is in review, a subagent that did not do the work for each
```

These two come with nomd. `queue` leaves what goes to review for another
session, except the work that holds other items back, as each step of a plan
holds the next: a subagent that did not do it reviews it, and the list goes on.
In both, the reviewer reads the project's rules first, so a rule can say what is
worth returning work for (`nomd rule add`).

How the work is done (the model and the effort of the subagents, one at a time
or several, review or not) is said in the text, so to change it you write the
text your way: on the **Workflows** page of `nomd web`, or from the CLI:

```sh
nomd workflow ls                         # the workflows
nomd workflow show queue > queue.md      # its text, to start from
nomd workflow set queue --file queue.md  # yours, in place of the one nomd brings
nomd workflow set triage --text "Read the open bugs and give each a priority"   # a new one
nomd workflow rm queue                   # back to the one nomd brings
```

A new workflow shows as a command once nomd is reconnected (`/mcp`), and a
changed text goes at its next use. In a harness with no MCP prompts, ask the
agent to follow `nomd workflow show queue`.

### Pointing the agent at an item: write `#12`

To bring an item into the conversation, write its number with `#` in your
message: "let's work on #102", "do #94 and #97", "is #23 still right?". A
cited item:

- comes in full with that message, even if it is done, discarded or
  archived;
- never goes past the relevance judge: you asked for it;
- is not sent again while the conversation still has it; if another
  session changed it since, only the changes come (the fields that
  changed, the body as a line diff), since the old version is still in the
  conversation and nothing can take it out. After a compaction or a
  `/clear` it comes whole again.

A bare number is just text: in "task 93" or "work on 102", nomd sees the
words, not the item, and the agent has to look it up. `#12`, `(#12)`,
`#12,` and `[#12](...)` count; `abc#12` and `#12a` don't. A file path in the
message works the same way for the open items about that file:
`src/upload.rs` brings them without the judge, unless more than four items
cite it (then the judge picks). If the cited items don't fit
in the message's 2,000 tokens, the rest come as title lines and the agent
calls `show` for them.

The agent gets 28 MCP tools:

- items: `create_item`, `create_plan`, `update_item`, `set_status`, `archive_item`, `link`,
  `claim`, `start`, `todo`, `list_items`, `search`, `show`;
- sessions, the brief and the objective: `record_session`,
  `close_handoff`, `set_brief`, `set_objective`;
- rules: `list_rules`, `create_rule`, `update_rule`, `set_rule_active`,
  `set_rule_triggers`;
- topics: `list_topics`, `create_topic`, `update_topic`, `merge_topic`;
- the markdown migration: `md_read`, `md_classify`, `md_done`.

`show` brings an item whole, without its history; an item the conversation
already got since its last compaction or `/clear` comes as only what changed
since, or a line saying nothing did (`full: true` for all of it). `start`
shows the item it starts the same way. With `history: true`, `show`
adds every change with its time (UTC), branch and session, and the value
before and after (long values cut, `full_history` for all of them), so the
agent can answer "when did this change?" or "what was it before?" from the
database, and pays for the history only when it asks.

A task, bug or debt closes as done only from in progress: `start` it first
(`nomd start 12`), which claims it for the session. Closing takes a
`summary` of what was done and what it leaves to remember: before closing,
the agent records as notes what the work found that is worth keeping (a
measurement, how something behaved, the cause of a defect) and passes their
ids in `notes`, linked to the item; or says why there is nothing in
`no_notes`. The item closes, and a finding written only in it would stop
reaching later work.

```sh
nomd start 12
nomd status 12 review --summary "Fixed the parser (abc1234)" --note 30
nomd start 13
nomd status 13 review --summary "Renamed the flag (def5678)" --no-notes "a rename"
```

With `review`, the work waits for approval, which closes it (next section);
where review is off, `done` in its place closes it directly.

### Review, and questions only you answer

Two statuses keep work from ending, or stalling, out of sight:

![The statuses of a task, bug or debt: open, in progress, then done, or review first where it is on. Review returns work with what is missing; work in progress may wait on the owner or be blocked.](docs/images/status.svg)

- **`review`**: where review is on (`nomd review on`; `nomd review on bug`
  for some kinds only, `nomd review off` for none), as it is for all three
  in a database `nomd init` creates (one from before that default keeps
  its setting), a task, bug or debt is not done
  directly: the agent submits it with the same summary and notes
  (`set_status` `review`), and another conversation approves it, a
  reviewer subagent included, never the one that submitted it. The
  reviewer takes the next item in review with `start` and `review`
  (`nomd start --review`; with `--tag`, of one topic), checks it against
  what the summary names, and approves it (`done`, with what it checked)
  or returns it (`in_progress` with what is missing in `reason`: it goes
  back in progress to the main
  conversation that submitted it, if that one is still open and the work
  waits on no other item; otherwise, what a subagent submitted included,
  it is left `open`, in the to-do list, or out of it while any task, bug
  or debt, neither done nor discarded, blocks it or is under it. Returned
  with `open` instead, it is left `open` whoever submitted it. In the
  list, a worktree whose focus, `nomd focus`, has none of its topics
  leaves it out of `todo` and of `start` without an id there, and the
  reply names that focus). You approve or return from the CLI or on the
  item's page in `nomd web`. An approval, or an answer of yours, given by
  a `nomd` run in no session is marked `terminal, no session` in the item
  and in its history: nomd takes it as yours, but an agent that runs `nomd`
  without its session's variable would pass for you too.

  A return also sets the priority of what is left: the urgent part is
  often what was fixed, and what the review found missing may be worth
  less, so work returned for ever narrower cases stops jumping the to-do
  list. Jev, the judge, picks it from what the review found missing
  (with `TYPESAFE_API_KEY`, as the other judges), unless the reviewer
  gives one (`priority` in `set_status`, `--priority` in `nomd status`);
  on the web page you pick it in the return form. Without a judge, or
  when Jev fails or answers without a probability, the current one stays
  and the reply says why. The change goes into the history with the
  return, and who decided it.
  `start` on returned work says the priority the return left (Jev's pick
  as such), the one before it when the review changed it, and the one now
  when it changed since; when no one decided it, to reassess it. When
  what is left is a piece apart, approve the item and record the rest as
  a debt with its own priority.

  ```sh
  nomd status 12 open --reason "no test for empty input" --priority 3
  ```
- **`awaiting_owner`**: what only you decide waits with its question and
  two or more alternatives, each a label and what it means:

  ```sh
  nomd status 7 awaiting_owner --reason "Which storage?" \
    --choice "SQLite: one file, no server" --choice "Postgres: needs a server"
  nomd status 8 awaiting_owner --reason "Publish now?" \
    --choice "publish: today" --choice "wait: not for now" --wait b   # b only defers it
  nomd answer                 # what waits on you, with the alternatives
  nomd answer 7 a --text "keep it small"   # pick one (and add to it)
  nomd answer 7 --text "neither: a flat file"   # something else: the agent makes a new proposal
  nomd answer 8 --release --text "the licenses are in"   # the go-ahead on what you told to wait
  ```

  The agent shows you the question in the chat (AskUserQuestion) and
  records your choice; the Stop hook shows, without holding the turn, what
  the turn left waiting on you; and `nomd web` has a **Waiting on you** tab
  where each question is a form. An answer goes into the item's body with
  the question, and the item goes back to the to-do list (or to the
  conversation that records it); an alternative that only defers it
  (`--wait`, or `wait` in `set_status`'s choices) leaves it blocked instead,
  out of the to-do list until you release it: on the same tab, under **Told
  to wait**, with `nomd answer --release`, or in the chat (`set_status` with
  `answer` alone). The items it blocks start once it is done.

Sessions start, and `todo` lists, in this order: in progress, awaiting
review, waiting on you, waiting on something outside, then the to-do list.

`claim` also answers with the decisions and notes the work on the item
needs, one title line each: the ones linked to it, plus those sharing a file
or topic with it or matching its text that the relevance judge keeps.
`nomd context --claim N` previews the list.

### Waiting for another session's work

`nomd watch` lets an agent know when work it waits for is there, without
asking: left running in the background, it wakes an idle Claude Code
session. `nomd watch --item 12` ends when the item is done or discarded and
prints its conclusion (for Bash in the background); work in review is not
done yet. `nomd watch --topic upload` prints a line per item created in the
topic or tagged with it later, except by the conversation that watches (for
the `Monitor` tool, which stops after 30 minutes at most: opened again with
the `--since` its last line ends with, it brings first what entered
meanwhile). Nothing is recorded: the wait ends with the session.

### Review rounds by agents

A review of the whole code by a team of subagents finds a lot, and much of
it turns out wrong or said twice. `nomd round` keeps what they find out of
the items until it is checked: candidates live in tables of their own, so
the to-do list, the context, the search, the judges and the export never
see them, and only the confirmed ones become items, at the promotion.

```sh
nomd round open --for 112                        # a round for the review task #112
nomd round add 1 --as finder-3 < finding.json    # each finding as JSON: title, severity, files, evidence...
nomd round batch 1 --size 10                     # batches to check, a unit's findings together
nomd round next 1 --as checker-2                 # take a batch (after a cut, the same name takes it back)
nomd round verdict C12 confirmed --note "reproduced" --as checker-2
nomd round verdict C14 duplicate --of C12
nomd round status 1                              # where it stands, who holds what
nomd round promote 1 --dry-run                   # what each would become; nothing written, no judge asked
nomd round promote 1                             # the items; run again, nothing is made twice
nomd round summary 1                             # the text of the note that sums it up
```

Each step is one command per finding or verdict, so nothing is rewritten
and a reviewer cut off by a usage limit loses nothing. A secret is refused
when the finding comes in, not at the end. The same finding written twice
is pointed out when it is added (`nomd round similar` lists the closest);
the judge of what is already recorded runs only at the promotion, against
the items that existed. A subagent started while a round is open is told
where its findings go, and one that creates an item instead is reminded.
The rounds and their candidates are on the **Rounds** page of `nomd web`.

A refactoring is long work too, and a round holds it together the same way:

```sh
nomd round open --for 113 --kind refactor        # a round for the refactoring task #113, and its script
nomd round guide 1                               # the script again, for each agent or after a cut
```

The script says what to look for (duplication, modules and functions too big,
names that no longer fit, dead code), the steps of the round, and how to show
that nothing changed: the program from before and the one from after, side by
side. The candidates are debts unless they say otherwise, and the confirmed
ones go under the task the round is for, small enough for one commit each, to
be done one at a time. A session cut midway loses nothing: what is left is in
the round and in the task's open children. A bug found on the way becomes an
item of its own, since its fix changes behavior.

## Compared with

| | Markdown (Memory Bank, `CLAUDE.md`, `TODO.md`) | Beads (`bd`) | nomd |
| --- | --- | --- | --- |
| Storage | Files in the repo | Dolt (versioned SQL) | One SQLite file inside `.git` |
| Structure | Free text | Issues, dependency graph | Items, links, rules, sessions, events |
| What reaches the agent | Whole files, every session | `bd prime` workflow context; the agent queries the rest | Scored per message, checked by a relevance judge, within a token budget, deduplicated |
| Dates and history | `git log` of the file | Issue timestamps and history | Every change with its time, session, branch, and the value before and after |
| Branches | Whatever git does to the files | Dolt branches | Every write tagged; discarded branch reverted, with conflicts reported |
| Measures its own context | No | No | Every injection recorded: hits, noise and misses per session |
| Still needs `AGENTS.md` / `CLAUDE.md` | Is it | Yes | No: rules live in the database |
| Weight | None | Dolt engine | One binary, bundled SQLite |

**Memory Bank** (Cline, Roo, Cursor, Copilot) and spec-driven layouts (Kiro)
get the split right, stable context versus volatile state, but keep both in
markdown, read whole at the start of every session. **Beads** proved that an
issue graph that says what can be done now is what agents need; it brings a
versioned database engine to get branches. nomd starts from the other end:
the problem is not where the memory is kept but what reaches the agent, so
it is a context manager first, with Beads' structure in plain SQLite
underneath, and a way to tell whether the selection worked.
Other MCP + SQLite memory servers exist (task-graph-mcp, sqlite-memory-mcp,
Engram, among others); as far as we found in December 2026, none selects
context per message within a budget, measures it, or reverts a discarded
branch's work.

## Design choices

Each choice, with the reasons and what was measured, is a `decision` item in
nomd's own database; how each part works is in its module's documentation.
The main ones:

- **SQLite with FTS5, bundled**: one file, ACID, no server, no system SQLite.
  PostgreSQL lost on search (above) and needs a server; Dolt would bring a
  whole engine to get branches, which nomd gets from its event log instead.
- **Search columns filled by Rust**, no custom FTS5 tokenizer: no `unsafe`
  FFI, and the database still opens in any SQLite tool.
- **One write path**: the agent never runs SQL; every write validates,
  writes and logs an event in one transaction, and the schema refuses
  invalid states on its own (checks, triggers, no `DELETE` of items or
  events).
- **Topics instead of free tags**: the agent may add topics, but a new one
  must be read against the list, may not repeat a name, and is compared by
  meaning with the existing ones by a small model (Jev with
  `TYPESAFE_API_KEY`, or Haiku run isolated without it), so synonyms do
  not split the search.
- **Fail loudly where it matters**: a broken database blocks the prompt
  instead of letting the agent work without its memory; the other hooks
  report and carry on.
- **Handoffs that do not get lost**: one stays pending until a session that
  received it records its own, and a session that forgets or dies gets one
  from its draft.
- **The usage guide ships in the binary**, not in the database, so every
  project gets the guide of the installed version.
- **`verify` needs no network**: a branch that vanished without being
  merged is a question for the user, not a guess (it may have been a squash
  merge).

### Trade-offs

- Rules no longer diff in git: `nomd export` gives the whole database as
  deterministic text.
- Editing by hand goes through the CLI or `nomd web` (an item's page,
  and the rules on Rules); the brief, topics, new rules and new items only through the CLI.
- An agent or person without the binary sees nothing: a one-line
  `AGENTS.md` pointing at `nomd context` helps, if needed.
- The database stays out of git, so it does not travel between machines on
  its own; syncing is out of scope for now.

## Numbers so far

- **Search, against PostgreSQL 18 full-text search**: 10 documents, 21 queries
  in the project's vocabulary (with and without accents, plurals, English
  technical terms in Portuguese text). `portuguese` config 5/21;
  `unaccent` + Snowball 8/21; Hunspell pt_BR + Snowball 12/21; **nomd 21/21**.
  We built the test set, so it favors this use.
- **Real Claude Code sessions (Haiku)**: a session that read the injected
  rules and context, claimed a task and recorded its handoff cost US$ 0.014;
  the next one started from that handoff, and the `Stop` hook made it record
  its own before finishing, US$ 0.007, one extra turn.
- **Fixed cost**: the MCP tool list (names, descriptions and argument
  schemas) is ~35 KB per session with its 27 tools (26/12/2026): ~12k tokens
  at the 2.84 characters per token of the English README, ~18k at the 2.0 of
  nomd's estimate (both below). It was ~11 KB with 19 tools. The brief and the pending handoffs are held to 3,500 tokens when written, each
  message gets up to 2,000, and an unrelated message injects nothing.
- **Against the same memory in markdown** (this repository, 07/12/2026, real
  token counts): the brief and rules as a CLAUDE.md, the 7 open tasks as a
  TODO.md, the 33 decisions and 6 notes as DECISIONS.md and NOTES.md, and
  the last handoff as a HANDOFF.md would cost **18,700 tokens** to load at
  the start of every session, growing with every decision. nomd injected
  **~4,100 tokens per session** over its first 13 sessions, start and every
  message included (plus the MCP tool list, a fixed ~4k at the time, and the
  usage guide and the brief, which `nomd stats` did not count yet).
- **Tokens per session at the end of the pilot** (`nomd stats`, this
  repository, its last 20 sessions, 45 to 64, 17/12 to 25/12/2026,
  estimates):

  | | mean | median |
  |---|---|---|
  | start and messages (what the ~4,100 above is) | ~13,800 | ~8,000 |
  | items the agent opened (`show`, `start`, `todo`) | ~88,200 | ~29,400 |
  | `Stop` hook and compactions | ~5,500 | ~3,100 |
  | total | ~107,500 | ~41,400 |

  So the comparison above does not describe these sessions: by the estimate, 5
  of the 20 passed 18,700 tokens with the start and the messages alone, and 13
  did with what the agent opened. The markdown side was not measured again,
  and it would have grown too: 109 open decisions and 213 open notes on
  25/12/2026, against the 33 and 6 above. Long sessions pull the mean up: the
  start goes in again after each compaction, and one session alone opened
  ~749,000 tokens of items. Not in the table: the MCP tool list, the answers
  of `search` and `list_items`, and 483 subagents, which took ~2.9 million
  tokens more. Sessions before 21 were recorded without the guide and the
  brief, and those before 20 without what the agent opened, so there is no
  such total for the whole pilot.
- **Relevance judge, Jev against Haiku** (08/12/2026): 14 real messages
  from the owner, each run against a copy of the database as it was when
  the message was sent, so items created from a message don't show up in
  its own context. Of the 118 entries sent to the judge, reading each one
  found 3 that the agent needed and 3 debatable.

  | | Jev (kept from 0.6) | Haiku |
  |---|---|---|
  | needed entries kept | 3 of 3 | 3 of 3 |
  | debatable entries kept | 3 | 3 |
  | unneeded entries let in | 3 | 29 |
  | time per message | 0.3–0.5 s | 2.8–5.3 s |
  | largest message context | ~1,650 tokens | ~2,100 tokens |

  Haiku keeps what Jev keeps, plus most of the neighbouring subjects: 8 of
  12 candidates on one message, and two entries on a bare "continuar". Jev
  answers with a probability per entry, so its bar can be tuned; Haiku
  returns a list. With Jev's earlier bar of 0.5, 7 to 9 unneeded entries got
  in. Rewording the question, sending less or more of each entry, a
  multiple-choice question and averaging questions did no better than Jev's
  own spread between runs (about 0.05).
- **Synthetic answer key** (`nomd eval`, 14/12/2026): 50 cases over a
  fictional project of 93 items and 12 rules (35 messages, 8 claims, 6
  first shows, 6 searches, the start). Recall is what the agent needed that
  came; precision, of what came, how much was needed (entries the key
  allows without needing them don't count either way).

  | | no judge | Jev (recorded) |
  |---|---|---|
  | messages: recall | 35 of 36 | 35 of 36 |
  | messages: precision | 35 of 72 | 35 of 36 |
  | messages: tokens per message | 327 | 160 |
  | claim: recall / precision | 8 of 8 / 8 of 29 | 6 of 8 / 6 of 6 |
  | first show: recall / precision | 3 of 4 / 3 of 13 | 3 of 4 / 3 of 3 |
  | search: recall / precision | 10 of 11 / 10 of 40 | same |

  The judge cuts the noise of messages and claims to almost nothing and
  halves the tokens; on claims it also left out 2 of the 8 decisions and
  notes the work needed. Bare "continuar" and "sim, pode seguir" bring 1
  and 4 items without a judge, by verbs that items share, and none with
  it. Searching "remarcação" misses the items that say "remarcada" or
  "remarcar". The project and the key are ours, so read them as a test
  that catches regressions, not as rates of real use.
- **Hit, noise and miss rates in real use** (`nomd stats` of nomd 0.4.0, the
  pilot, in this repository only: sessions 1 to 64, 06/12 to 25/12/2026).
  What counts is an item that went in whole, at the start or with a message,
  once per session; an item that came as a title line does not.

  | | sessions 1–64 | the last 20 (45–64) |
  |---|---|---|
  | messages that got context | 187 | 52 |
  | items given | 380 | 34 |
  | hit: the session changed it afterwards | 59 (16%) | 5 (15%) |
  | read: opened afterwards, not changed | 12 (3%) | 0 |
  | **noise: neither** | **309 (81%)** | **29 (85%)** |
  | misses: opened or changed without having been given or listed by title | 653 | 363 |

  Four of every five items given were noise, and the rate was no lower at
  the end; the pilot's own bar for changing the weights was about 50%. An
  item the user cited by number was the best signal: 24 of 45 changed, 36%
  noise. A text match had 87% noise (199 of 230) and a file changed in git
  91% (71 of 78). Of the 52 items the relevance judge kept, 42 were noise
  (81%) by this measure (the answer key above counts something else, whether
  an item was needed), and so were all 12 that
  went in unfiltered when it failed (on 6 of the 187 messages).

  Limits of these rates: noise means "not touched", so a decision the agent
  read in its context and followed counts as noise, and a hit does not show
  that giving the item is what led to the change. Misses are a count, not a
  rate, and three sessions hold 381 of the 653. The selection changed during
  the pilot (the judge came on 08/12), so the first column mixes versions,
  and the second has only 34 items. It is one project, nomd itself, and one
  user.

Token counts are estimated as characters / 2.0 behind a trait. Calibrated on
25/12/2026 against Claude's real count (the same with Haiku 5.5, Sonnet 5.6
and Opus 5.6): the Portuguese context nomd injects came to 2.08–2.51
characters per token, handoffs the lowest, the English README to 2.84, so the
estimate errs on the high side. It was characters / 2.2 from 07/12/2026: the
token numbers above from before 25/12 that are estimates use it. `nomd
calibrate` measures it again.

## Building

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --document-private-items --locked
```

The CI runs the same four. Without `--document-private-items`, `cargo doc`
does not see a broken link in the documentation of a private item of
`nomd-core`, and the CI fails on it. It runs the tests on the stable Rust of
the day, and the other three on the version in `LINT_TOOLCHAIN`
(`.github/workflows/ci.yml`): a newer clippy may ask for more.

Rust 1.89 or newer. `crates/nomd-core` is the library (schema, migrations,
operations, search, context, branches); `crates/nomd` is the binary (CLI, MCP
server, hooks, web page); `crates/nomd-win` holds the Windows calls that need
`unsafe`, which the other two forbid (today one: the binary's stdin, stdout
and stderr are not inherited by the processes it starts). Each module's documentation explains how its part
works: context selection in `context.rs`, branch reverting in `branch.rs`,
checks in `verify.rs`, topics in `topics.rs`, the page in `web.rs`
(`cargo doc --open`).

A development build (a debug build, or one run from `target/`) does not
migrate the database it finds by itself: once migrated, the installed nomd
that your hooks run could no longer open it. Point it at a copy with `--db`
or `NOMD_DB`, install the build first
(`cargo install --locked --path crates/nomd`), or set `NOMD_ALLOW_MIGRATE=1`.

## License

MIT OR Apache-2.0, at your option.

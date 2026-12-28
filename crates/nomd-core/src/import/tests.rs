use super::parser::{TITLE_MAX, is_done_heading, is_next_heading, section_title, title_and_body};
use super::*;
use crate::model::{NewItem, Status};
use crate::{AskOwner, Store};

/// What a test compares of an item: its title, its body, whether it is done,
/// and its parent.
type Item<'a> = (&'a str, Option<&'a str>, bool, Option<usize>);

fn item(e: &Entry) -> Item<'_> {
    match e {
        Entry::Item {
            title,
            body,
            done,
            parent,
            ..
        } => (title.as_str(), body.as_deref(), *done, *parent),
        _ => panic!("{e:?}"),
    }
}

/// The file `source`, of content `md`, read as `class`, gives `items` and
/// nothing else.
#[track_caller]
fn assert_items<const N: usize>(class: FileClass, source: &str, md: &str, items: [Item<'_>; N]) {
    let e = parse(class, source, md);
    let got: Vec<_> = e.iter().map(item).collect();
    assert_eq!(got, items);
}

fn rule(text: &str) -> Entry {
    Entry::Rule { text: text.into() }
}

#[test]
fn classify_by_name() {
    assert_eq!(classify("CLAUDE.md"), FileClass::Rules);
    assert_eq!(classify("TODO.md"), FileClass::List(Kind::Task));
    assert_eq!(classify("TECH_DEBT.md"), FileClass::List(Kind::Debt));
    assert_eq!(classify("HANDOFF.md"), FileClass::Handoff);
    assert_eq!(
        classify("decisions.md"),
        FileClass::Sections(Kind::Decision)
    );
    assert_eq!(classify("MEMORY.md"), FileClass::Sections(Kind::Note));
    assert_eq!(classify("projectbrief.md"), FileClass::Brief);
}

/// #356: a name with words of two classes is the first of them in the
/// table at the top of the module.
#[test]
fn classify_takes_the_first_class_the_name_has_a_word_of() {
    for (source, class) in [
        ("docs/api-overview.md", FileClass::Brief),
        ("rules-overview.md", FileClass::Brief),
        ("agents-status.md", FileClass::Rules),
        ("debt-status.md", FileClass::Handoff),
        ("bug-debt.md", FileClass::List(Kind::Debt)),
        ("dívida.md", FileClass::List(Kind::Debt)),
        ("todo-bugs.md", FileClass::List(Kind::Bug)),
        ("tarefas-decisions.md", FileClass::List(Kind::Task)),
        ("adr/0001-overview.md", FileClass::Sections(Kind::Decision)),
    ] {
        assert_eq!(classify(source), class, "{source}");
    }
}

/// #854: a word inside another one says nothing of the file.
#[test]
fn classify_takes_whole_words_only() {
    let note = FileClass::Sections(Kind::Note);
    for source in [
        "debug.md",
        "metodologia.md",
        "quadro.md",
        "padroes.md",
        "adriano.md",
        "debriefing.md",
        "APIDebug.md",
        "DEBUG.md",
    ] {
        assert_eq!(classify(source), note, "{source}");
    }
    for (source, class) in [
        ("projectBrief.md", FileClass::Brief),
        ("CLAUDE.local.md", FileClass::Rules),
        ("session12.md", FileClass::Handoff),
        ("progresso.md", FileClass::Handoff),
        ("TechDebt.md", FileClass::List(Kind::Debt)),
        ("known_bugs.md", FileClass::List(Kind::Bug)),
        ("APIBugs.md", FileClass::List(Kind::Bug)),
        ("knownBUGList.md", FileClass::List(Kind::Bug)),
        ("MyTODOs.md", FileClass::List(Kind::Task)),
        ("projectADRs.md", FileClass::Sections(Kind::Decision)),
        ("ToDo.md", FileClass::List(Kind::Task)),
        ("lista de tarefas.md", FileClass::List(Kind::Task)),
        ("decisões.md", FileClass::Sections(Kind::Decision)),
        ("ADR0001.md", FileClass::Sections(Kind::Decision)),
    ] {
        assert_eq!(classify(source), class, "{source}");
    }
}

/// #854: nor does a word inside another one say what a heading is of.
#[test]
fn a_next_heading_has_the_whole_word() {
    for h in [
        "Next",
        "Next steps:",
        "What is next?",
        "Próximos passos",
        "Proximo passo",
        "Pendentes",
        "A fazer",
        "Para fazer",
        "Pra fazer:",
        "Para fazer hoje",
        "A fazer: migração",
        "A fazer o deploy",
        "3. A fazer",
        "Coisas a fazer",
        "Tarefas a fazer antes do release",
        "O que falta para fazer",
        "O que há para fazer na migração",
        "Migração (para fazer)",
        "TODO.",
        "TODOs",
    ] {
        assert!(is_next_heading(h), "{h}");
    }
    for h in [
        "Metodologia",
        "Next.js migration",
        "Nextjs",
        "Testes independentes",
        "Nova fazer",
        "Ferramentas usadas para fazer a migração",
        "Ferramentas usadas para fazer deploy",
        "Para fazer o deploy",
        "Script pra fazer backup",
        "Como começar a fazer testes",
        "Done",
    ] {
        assert!(!is_next_heading(h), "{h}");
    }
}

/// #854: what a tool was used for stays in the summary of the handoff.
#[test]
fn a_purpose_is_not_the_next_step() {
    let md = "## Ferramentas usadas para fazer a migração\n\nsqlx\n\n## A fazer\n\nPublicar\n";
    assert_eq!(
        parse(FileClass::Handoff, "handoff", md),
        [Entry::Handoff {
            summary: "## Ferramentas usadas para fazer a migração\n\nsqlx".into(),
            next_step: "## A fazer\n\nPublicar".into(),
        }]
    );
}

/// #854: a link whose text is an `x` is no checked box.
#[test]
fn a_link_is_not_a_box() {
    assert_items(
        FileClass::List(Kind::Task),
        "TODO.md",
        "- [X](https://x.com/post) avisar\n- [x] Feita\n- [ ]\tAberta\n",
        [
            ("[X](https://x.com/post) avisar", None, false, None),
            ("Feita", None, true, None),
            ("Aberta", None, false, None),
        ],
    );
}

/// #597: the ADRs of adr-tools have no word for a decision in their
/// names, only in their folder's.
#[test]
fn classify_by_folder_where_the_name_does_not_say() {
    let decision = FileClass::Sections(Kind::Decision);
    let note = FileClass::Sections(Kind::Note);
    for source in [
        "adr/0001-use-sqlite.md",
        "doc/adr/0004-session-tokens.md",
        "docs/Architecture-Decisions/backend/0002-task-queue.md",
        "docs/decisões/usar-sqlite.md",
    ] {
        assert_eq!(classify(source), decision, "{source}");
    }
    // The name, where it says something.
    assert_eq!(classify("adr/TODO.md"), FileClass::List(Kind::Task));
    for source in [
        "adr/README.md",
        "adr/index.md",
        "adr/template.md",
        "adriano/0001-use-sqlite.md",
        "docs/0001-use-sqlite.md",
        "0001-use-sqlite.md",
    ] {
        assert_eq!(classify(source), note, "{source}");
    }
    // Outside the project: only the folder the file is in.
    let root = if cfg!(windows) { "C:/" } else { "/" };
    assert_eq!(classify(&format!("{root}x/adr/0001-a.md")), decision);
    assert_eq!(classify(&format!("{root}decisions/x/0001-a.md")), note);
}

#[test]
fn a_brief_file_becomes_the_brief_unless_too_long() {
    let md = "# Project\n\nA tracker for agents.\n\n- [ ] write docs\n";
    let e = parse(FileClass::Brief, "projectbrief", md);
    assert_eq!(
        e[1],
        Entry::Brief {
            text: "# Project\n\nA tracker for agents.".into()
        }
    );
    assert!(matches!(&e[0], Entry::Item { title, .. } if title == "write docs"));

    let long = "x".repeat(crate::store::BRIEF_MAX_CHARS + 1);
    let e = parse(FileClass::Brief, "projectbrief", &long);
    assert!(matches!(
        &e[0],
        Entry::Item {
            kind: Kind::Note,
            ..
        }
    ));

    let mut s = Store::open_in_memory(crate::Actor::default()).unwrap();
    let entries = parse(FileClass::Brief, "projectbrief", md);
    assert!(
        s.import_entries("projectbrief.md", &entries, None)
            .unwrap()
            .brief
    );
    // Imported again, or over a brief already written: kept as it is.
    let again = s.import_entries("projectbrief.md", &entries, None).unwrap();
    assert!(!again.brief);
    assert_eq!(
        s.brief().unwrap().as_deref(),
        Some("# Project\n\nA tracker for agents.")
    );
}

#[test]
fn todo_list_with_nesting_and_done_section() {
    let md = "# TODO\n\n- [ ] Parser\n  - [x] Lexer\n  - [ ] AST\n- plain bullet\n\n## Done\n\n- Setup CI\n";
    assert_items(
        FileClass::List(Kind::Task),
        "TODO",
        md,
        [
            ("Parser", None, false, None),
            ("Lexer", None, true, Some(0)),
            ("AST", None, false, Some(0)),
            ("plain bullet", None, false, None),
            ("Setup CI", None, true, None),
        ],
    );
}

#[test]
fn notes_by_section_and_checkboxes_anywhere() {
    let md = "intro line\n\n## Banco\n\nUsa WAL.\n- [ ] medir checkpoint\n\n## Busca\n\nFTS5.\n";
    let e = parse(FileClass::Sections(Kind::Note), "MEMORY", md);
    assert_eq!(e.len(), 4, "{e:?}");
    assert!(
        matches!(&e[0], Entry::Item { kind: Kind::Task, title, .. } if title == "medir checkpoint")
    );
    assert!(
        matches!(&e[1], Entry::Item { kind: Kind::Note, title, body: Some(b), .. } if title == "MEMORY" && b == "intro line")
    );
    assert!(
        matches!(&e[2], Entry::Item { title, body: Some(b), .. } if title == "Banco" && b == "Usa WAL.")
    );
    assert!(matches!(&e[3], Entry::Item { title, .. } if title == "Busca"));
}

const ADRS: &str = "# ADR-001: Use SQLite\n\n## Context\n\nOne file.\n\n## Decision\n\n\
        SQLite with WAL.\n\n## Consequences\n\nNo server.\n\n\
        # ADR-002: Use FTS5\n\n## Context\n\nSearch speed matters.\n\n## Decision\n\nFTS5.\n\n\
        ## Consequences\n\nTriggers keep it in sync.\n\n## Alternatives\n\nTantivy.\n";

/// #276: the sections of each ADR keep its title, and a heading only
/// one ADR has keeps its own.
#[test]
fn a_repeated_section_heading_is_titled_with_the_heading_above_it() {
    let section = |title, text| (title, Some(text), false, None);
    assert_items(
        FileClass::Sections(Kind::Decision),
        "decisions",
        ADRS,
        [
            section("ADR-001: Use SQLite > Context", "One file."),
            section("ADR-001: Use SQLite > Decision", "SQLite with WAL."),
            section("ADR-001: Use SQLite > Consequences", "No server."),
            section("ADR-002: Use FTS5 > Context", "Search speed matters."),
            section("ADR-002: Use FTS5 > Decision", "FTS5."),
            section(
                "ADR-002: Use FTS5 > Consequences",
                "Triggers keep it in sync.",
            ),
            section("Alternatives", "Tantivy."),
        ],
    );
}

fn items(s: &Store) -> Vec<(i64, String, Option<String>, Option<i64>)> {
    let mut stmt = s
        .connection()
        .prepare("SELECT id, title, body, parent_id FROM items ORDER BY id")
        .unwrap();
    stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

/// #276: a title the file repeats is not skipped as already there
/// because of the item made a moment before by the same import; a
/// second import still adds nothing.
#[test]
fn a_title_repeated_in_the_file_is_two_items_and_importing_again_adds_none() {
    let mut s = Store::open_in_memory(crate::Actor::default()).unwrap();
    let todo = "- [ ] Parser\n  - [ ] Testes\n- [ ] Docs\n  - [ ] Testes\n    - [ ] Exemplos\n";
    let e = parse(FileClass::List(Kind::Task), "TODO", todo);
    let r = s.import_entries("TODO.md", &e, None).unwrap();
    assert_eq!((r.items, r.skipped), (5, 0), "{r:?}");
    let got = items(&s);
    let parents: Vec<(&str, Option<i64>)> =
        got.iter().map(|(_, t, _, p)| (t.as_str(), *p)).collect();
    assert_eq!(
        parents,
        [
            ("Parser", None),
            ("Testes", Some(1)),
            ("Docs", None),
            ("Testes", Some(3)),
            ("Exemplos", Some(4)),
        ]
    );

    // Two sections of the same title with nothing above them to tell
    // them apart: two notes, each with its text.
    let notes = "## Banco\n\nUsa WAL.\n\n## Banco\n\nCheckpoint a cada 1000 páginas.\n";
    let e = parse(FileClass::Sections(Kind::Note), "MEMORY", notes);
    let r = s.import_entries("MEMORY.md", &e, None).unwrap();
    assert_eq!((r.items, r.skipped), (2, 0), "{r:?}");

    let e = parse(FileClass::Sections(Kind::Decision), "decisions", ADRS);
    let r = s.import_entries("decisions.md", &e, None).unwrap();
    assert_eq!((r.items, r.skipped), (7, 0), "{r:?}");
    let bodies: Vec<String> = items(&s).into_iter().filter_map(|i| i.2).collect();
    for text in ["Checkpoint a cada", "Search speed", "Triggers keep it"] {
        assert!(
            bodies.iter().any(|b| b.contains(text)),
            "{text}: {bodies:?}"
        );
    }

    // Again, with the tasks in another order and a new subtask under
    // the second Testes: it hangs on the Testes of its own parent.
    let before = items(&s).len();
    let todo = "- [ ] Docs\n  - [ ] Testes\n    - [ ] Exemplos\n    - [ ] Integração\n\
                    - [ ] Parser\n  - [ ] Testes\n";
    let e = parse(FileClass::List(Kind::Task), "TODO", todo);
    let r = s.import_entries("TODO.md", &e, None).unwrap();
    assert_eq!((r.items, r.skipped), (1, 5), "{r:?}");
    let new = items(&s).pop().unwrap();
    assert_eq!((new.1.as_str(), new.3), ("Integração", Some(4)));
    for (file, stem, text, kind) in [
        ("MEMORY.md", "MEMORY", notes, Kind::Note),
        ("decisions.md", "decisions", ADRS, Kind::Decision),
    ] {
        let e = parse(FileClass::Sections(kind), stem, text);
        let r = s.import_entries(file, &e, None).unwrap();
        assert_eq!(r.items, 0, "{file}: {r:?}");
        assert_eq!(r.skipped, e.len(), "{file}: {r:?}");
    }
    assert_eq!(items(&s).len(), before + 1);
}

/// #278: a checked task over an unchecked subtask stays open, named
/// with what it waits on, and the rest closes; once the subtask is
/// checked, importing again closes both. An item closed and reopened
/// since, one someone started, or one with the title but from another
/// file is left as it is.
#[test]
fn a_checked_parent_over_open_work_stays_open_and_the_rest_closes() {
    use Status::{Done, InProgress, Open};
    let mut s = Store::open_in_memory(crate::Actor::default()).unwrap();
    let status = |s: &Store, id: i64| s.get_item(id).unwrap().status;
    let statuses = |s: &Store| (1..=5).map(|id| status(s, id)).collect::<Vec<_>>();
    let tasks = |text: &str| parse(FileClass::List(Kind::Task), "TODO", text);
    let todo = "- [x] Alpha done\n- [x] Beta done\n- [ ] Gamma open\n- [x] Parser\n  - [ ] AST\n";
    let r = s.import_entries("TODO.md", &tasks(todo), None).unwrap();
    assert_eq!((r.items, r.closed), (5, 2), "{r:?}");
    assert_eq!(
        r.left_open,
        [LeftOpen {
            id: 4,
            title: "Parser".into(),
            waits_on: "open work under it: #5".into(),
        }]
    );
    assert_eq!(statuses(&s), [Done, Done, Open, Open, Open]);

    // Nothing new in the file: nothing more closes, the same is told.
    let r = s.import_entries("TODO.md", &tasks(todo), None).unwrap();
    assert_eq!((r.items, r.skipped, r.closed), (0, 5, 0), "{r:?}");
    assert_eq!(r.left_open.len(), 1, "{r:?}");

    // The subtask checked: it closes, then the parent over it.
    let todo = todo.replace("  - [ ] AST", "  - [x] AST");
    let r = s.import_entries("TODO.md", &tasks(&todo), None).unwrap();
    assert_eq!((r.items, r.skipped, r.closed), (0, 5, 2), "{r:?}");
    assert!(r.left_open.is_empty(), "{r:?}");
    assert_eq!(statuses(&s), [Done, Done, Open, Done, Done]);

    // Reopened on purpose, or started: the check mark is old news.
    s.set_status(1, Open, None).unwrap();
    s.set_status(3, InProgress, None).unwrap();
    let todo = todo.replace("[ ] Gamma", "[x] Gamma");
    let r = s.import_entries("TODO.md", &tasks(&todo), None).unwrap();
    assert_eq!((r.items, r.skipped, r.closed), (0, 5, 0), "{r:?}");
    assert_eq!(statuses(&s), [Open, Done, InProgress, Done, Done]);

    // The same title checked in another file is not that file's item:
    // it is one of its own, closed (#478).
    let r = s
        .import_entries("BACKLOG.md", &tasks("- [x] Alpha done\n"), None)
        .unwrap();
    assert_eq!((r.items, r.skipped, r.closed), (1, 0, 1), "{r:?}");
    assert_eq!((status(&s, 1), status(&s, 6)), (Open, Done));
}

/// #668 (review of 64f7f76): an import that stops at a decision whose
/// check did not run still closes what the file checks before it, and
/// says what came of it; importing again, once the check runs, goes on.
#[test]
fn an_import_stopped_at_a_decision_closes_what_it_checks_before_it() {
    use crate::{Choice, OwnerQuestion};
    let mut s = Store::open_in_memory(crate::Actor::default()).unwrap();
    s.set_objective("A local memory for any harness.").unwrap();
    let md = "- [x] Write the parser\n- [ ] Write the docs\n\n\
                  ## Only Claude Code is supported\n\nCodex is refused.\n\n\
                  ## Items live in SQLite\n\nOne file, no server.\n";
    let entries = parse(FileClass::Sections(Kind::Decision), "decisions", md);
    // The first decision diverges; the check of the second fails.
    let mut calls = 0;
    let mut failing = |_: &str, _: &str, _: Option<&str>| {
        calls += 1;
        if calls > 1 {
            return Err("no answer in 10 s".to_owned());
        }
        let ask: AskOwner<'static> = Box::new(|id| OwnerQuestion {
            title: format!("Decision #{id} diverges from the project objective"),
            body: "What it says against the objective.".into(),
            question: format!("Does #{id} hold?"),
            choices: ["Keep it", "Discard it"]
                .map(|l| Choice {
                    label: l.into(),
                    text: None,
                    wait: false,
                })
                .into(),
        });
        Ok(Some(ask))
    };
    let err = s
        .import_entries("decisions.md", &entries, Some(&mut failing))
        .unwrap_err()
        .to_string();
    assert!(
        err.contains(
            "the decision \"Items live in SQLite\" was not imported, nor what follows it: its \
                 check against the project objective did not run (no answer in 10 s)"
        ),
        "{err}"
    );
    assert!(
        err.ends_with(
            "Before it: 1 item(s) closed as checked; decision #3 went to the owner: task #4 \
                 waits on them (awaiting_owner)"
        ),
        "{err}"
    );
    let status = |s: &Store, id: i64| s.get_item(id).unwrap().status;
    assert_eq!(
        (1..=4).map(|id| status(&s, id)).collect::<Vec<_>>(),
        [
            Status::Done,
            Status::Open,
            Status::Open,
            Status::AwaitingOwner
        ]
    );
    assert_eq!(s.get_item(1).unwrap().title, "Write the parser");

    // The check runs: the rest comes in, nothing closes twice.
    let mut agreeing = |_: &str, _: &str, _: Option<&str>| Ok(None);
    let r = s
        .import_entries("decisions.md", &entries, Some(&mut agreeing))
        .unwrap();
    assert_eq!((r.items, r.skipped, r.closed), (1, 3, 0), "{r:?}");
    assert!(r.asked.is_empty(), "{r:?}");
    assert_eq!(s.get_item(5).unwrap().title, "Items live in SQLite");
}

/// #668 (the owner's answer of 20/12/2026 on the review of 508816d): no
/// decision comes in unchecked while there is an objective. An import
/// with nothing to check it stops at it, what the file checks before
/// it closed; with no objective, it comes in.
#[test]
fn an_import_with_no_check_stops_at_a_decision_while_there_is_an_objective() {
    let md = "- [x] Write the parser\n\n## Items live in SQLite\n\nOne file, no server.\n";
    let entries = parse(FileClass::Sections(Kind::Decision), "decisions", md);
    let mut s = Store::open_in_memory(crate::Actor::default()).unwrap();
    s.set_objective("A local memory for any harness.").unwrap();
    let err = s
        .import_entries("decisions.md", &entries, None)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains(
            "the decision \"Items live in SQLite\" was not imported, nor what follows it: \
                 nothing was given to check it against the project objective"
        ) && err.ends_with("Before it: 1 item(s) closed as checked"),
        "{err}"
    );
    assert_eq!(s.get_item(1).unwrap().status, Status::Done);
    assert!(s.get_item(2).is_err(), "the decision came in unchecked");
    let mut none = Store::open_in_memory(crate::Actor::default()).unwrap();
    let r = none.import_entries("decisions.md", &entries, None).unwrap();
    assert_eq!((r.items, r.closed), (2, 1), "{r:?}");
}

/// Review of 508816d: a heading that denies "done" is not a done
/// heading, and an empty box is open whatever the heading above it says.
#[test]
fn a_heading_that_denies_done_and_an_empty_box_close_nothing() {
    for h in [
        "Done",
        "DONE ✅",
        "Feito",
        "Concluídas",
        "Already-done",
        "Finished work",
        "Completed",
        "Prontos",
        "Pronto (v1)",
        "Pronto: parser",
        "Pronto para desenvolver? Pronto.",
        "Pronto? Sim, pronto.",
        "Feito no servidor",
        "O que está pronto",
        "Tarefas feitas e concluídas em 2025",
    ] {
        assert!(is_done_heading(h), "{h}");
    }
    for h in [
        "Not done",
        "Not yet done",
        "Não concluído",
        "Não está pronto",
        "nao feito",
        "To be done",
        "A ser feito",
        "Being done",
        "Undone",
        "Unfinished",
        "Abandoned",
        "Pronto para desenvolver",
        "Itens prontos para desenvolver",
        "Pronto para desenvolver? Não pronto.",
        // #854: a question, a denial after the word, and what is ready for
        // something, whatever the punctuation.
        "Pronto? Não, pronto para desenvolver",
        "Pronto? Sim, pronto para desenvolver",
        "Pronto? Pronto para desenvolver",
        "Pronto?",
        "Done?",
        "Done? Not yet",
        "Done? No, ready for development",
        "Done: no",
        "Isn't done",
        "Pronto: não",
        "Concluído (ainda não)",
        "Nada ainda foi feito",
        "Não está ainda totalmente pronto",
        "Quase pronto",
        "Pronto: para desenvolver",
        "**Pronto** para desenvolver",
        "Itens prontos: prontos para desenvolver",
        "Pronto, e pronto para publicar",
        "Definition of Done",
        "Definição de pronto",
        "Feitoria",
        "Conclusão",
        "A concluir",
        "Next",
    ] {
        assert!(!is_done_heading(h), "{h}");
    }

    let done = |class: FileClass, md: &str| -> Vec<(String, bool)> {
        parse(class, "file", md)
            .into_iter()
            .filter_map(|e| match e {
                Entry::Item {
                    kind: Kind::Task,
                    title,
                    done,
                    ..
                } => Some((title, done)),
                _ => None,
            })
            .collect()
    };
    let ready = "## Pronto? Não, pronto para desenvolver\n\n- Alpha\n";
    assert_eq!(
        done(FileClass::List(Kind::Task), ready),
        [("Alpha".into(), false)]
    );
    let todo = "## Not done\n\n- Alpha\n- [x] Beta\n\n## Done\n\n- Gamma\n- [ ] Delta\n";
    assert_eq!(
        done(FileClass::List(Kind::Task), todo),
        [
            ("Alpha".into(), false),
            ("Beta".into(), true),
            ("Gamma".into(), true),
            ("Delta".into(), false),
        ]
    );
    // In a file of sections a heading is a title, and its boxes say
    // themselves whether they are done.
    let decisions = "## Not done\n\n- [ ] Write it\n\nText.\n\n\
                         ## Deploys are done by CI\n\n- [ ] Move the secrets\n\nText.\n";
    assert_eq!(
        done(FileClass::Sections(Kind::Decision), decisions),
        [
            ("Write it".into(), false),
            ("Move the secrets".into(), false)
        ]
    );
}

/// Review of 508816d: an import that stops at the decision `## Not
/// done` leaves open the empty box under it, which the file does not
/// check.
#[test]
fn an_import_stopped_under_a_not_done_heading_closes_no_empty_box() {
    let mut s = Store::open_in_memory(crate::Actor::default()).unwrap();
    s.set_objective("A local memory for any harness.").unwrap();
    let md = "## Not done\n\n- [ ] Write the docs\n\nThe docs wait for the parser.\n";
    let entries = parse(FileClass::Sections(Kind::Decision), "decisions", md);
    let mut failing = |_: &str, _: &str, _: Option<&str>| {
        Err::<Option<AskOwner<'static>>, String>("down".to_owned())
    };
    let err = s
        .import_entries("decisions.md", &entries, Some(&mut failing))
        .unwrap_err()
        .to_string();
    assert!(!err.contains("Before it"), "{err}");
    let task = s.get_item(1).unwrap();
    assert_eq!(
        (task.title.as_str(), task.status),
        ("Write the docs", Status::Open)
    );
}

/// Review of 508816d: an item that waits on another the file checks
/// after it closes once that one does, in the same import, stopped at a
/// decision or not.
#[test]
fn a_checked_item_waiting_on_one_checked_after_it_closes_too() {
    use crate::model::LinkKind;
    let mut s = Store::open_in_memory(crate::Actor::default()).unwrap();
    s.set_objective("A local memory for any harness.").unwrap();
    let md = "- [ ] Write the parser\n- [ ] Write the docs\n\n\
                  ## Items live in SQLite\n\nOne file, no server.\n";
    let mut failing = |_: &str, _: &str, _: Option<&str>| {
        Err::<Option<AskOwner<'static>>, String>("down".to_owned())
    };
    let mut import = |s: &mut Store, md: &str| {
        let entries = parse(FileClass::Sections(Kind::Decision), "decisions", md);
        s.import_entries("decisions.md", &entries, Some(&mut failing))
            .unwrap_err()
            .to_string()
    };
    import(&mut s, md);
    // Linked since: the docs wait on the parser, checked before them.
    s.link(1, LinkKind::Blocks, 2).unwrap();
    let err = import(&mut s, &md.replace("[ ]", "[x]"));
    assert!(
        err.ends_with("Before it: 2 item(s) closed as checked"),
        "{err}"
    );
    let status = |s: &Store, id: i64| s.get_item(id).unwrap().status;
    assert_eq!((status(&s, 1), status(&s, 2)), (Status::Done, Status::Done));

    // The same in an import that goes to its end.
    let todo = "- [ ] Test it\n- [ ] Ship it\n";
    let tasks = |md: &str| parse(FileClass::List(Kind::Task), "TODO", md);
    s.import_entries("TODO.md", &tasks(todo), None).unwrap();
    s.link(3, LinkKind::Blocks, 4).unwrap();
    let r = s
        .import_entries("TODO.md", &tasks(&todo.replace("[ ]", "[x]")), None)
        .unwrap();
    assert_eq!(r.closed, 2, "{r:?}");
    assert!(r.left_open.is_empty(), "{r:?}");
}

/// An ADR per file, as adr-tools writes them.
const ADR_1: &str = "# 1. Use SQLite\n\nDate: 2026-12-01\n\n## Status\n\nAccepted\n\n\
        ## Context\n\nOne file, no server.\n\n## Decision\n\nSQLite with WAL.\n";
const ADR_2: &str = "# 2. Use FTS5\n\nDate: 2026-12-02\n\n## Status\n\nAccepted\n\n\
        ## Context\n\nOffline relevance matters.\n\n## Decision\n\nFTS5 with triggers.\n";

/// #478: the one level-1 heading of a file names every section under
/// it; a section before it, or in a file with more than one, keeps its
/// own heading unless the file repeats it (#276).
#[test]
fn the_one_title_of_a_file_names_the_sections_under_it() {
    let titles = |stem: &str, md: &str| -> Vec<String> {
        parse(FileClass::Sections(Kind::Decision), stem, md)
            .iter()
            .map(|e| item(e).0.to_owned())
            .collect()
    };
    assert_eq!(
        titles("0001-use-sqlite", ADR_1),
        [
            "1. Use SQLite",
            "1. Use SQLite > Status",
            "1. Use SQLite > Context",
            "1. Use SQLite > Decision",
        ]
    );
    let md = "Intro.\n\n## Antes\n\nTexto.\n\n# Memory\n\n## Banco\n\nUsa WAL.\n";
    assert_eq!(titles("MEMORY", md), ["MEMORY", "Antes", "Memory > Banco"]);
    // Two level-1 headings: only what the file repeats (#276).
    let e = parse(FileClass::Sections(Kind::Decision), "decisions", ADRS);
    assert_eq!(item(&e[6]).0, "Alternatives");
    // One heading, of level 1 only: it is the section.
    assert_eq!(titles("MEMORY", "# Banco\n\nUsa WAL.\n"), ["Banco"]);
}

/// #613: under a long level-1 heading, the cut takes from it, not from
/// the name of the section, and the body has the whole title.
#[test]
fn a_long_title_above_leaves_the_name_of_the_section() {
    let h1 = "ação ".repeat(30).trim().to_owned();
    let md = format!("# {h1}\n\n## Status\n\nAccepted.\n\n## Context\n\nOffline.\n");
    let e = parse(FileClass::Sections(Kind::Decision), "0001", &md);
    assert_eq!(e.len(), 2);
    for (e, name, text) in [
        (&e[0], "Status", "Accepted."),
        (&e[1], "Context", "Offline."),
    ] {
        let (title, body, ..) = item(e);
        assert!(title.chars().count() <= TITLE_MAX, "{title}");
        assert!(title.starts_with("ação ação"), "{title}");
        assert!(title.ends_with(&format!("ação… > {name}")), "{title}");
        assert_eq!(body, Some(format!("{h1} > {name}\n\n{text}").as_str()));
    }
    let mut s = Store::open_in_memory(crate::Actor::default()).unwrap();
    for want in [(2, 0), (0, 2)] {
        let r = s.import_entries("doc/adr/0001.md", &e, None).unwrap();
        assert_eq!((r.items, r.skipped), want);
    }

    // Both long: each keeps its start. A short one above stays whole.
    let long = "word ".repeat(40);
    let (t, full) = section_title(&h1, long.trim());
    assert!(t.chars().count() <= TITLE_MAX, "{t}");
    assert!(
        t.starts_with("ação ação") && t.contains("… > word word"),
        "{t}"
    );
    assert_eq!(full, Some(format!("{h1} > {}", long.trim())));
    let (t, _) = section_title("Use SQLite", long.trim());
    assert!(t.chars().count() <= TITLE_MAX, "{t}");
    assert!(
        t.starts_with("Use SQLite > word") && t.ends_with("word…"),
        "{t}"
    );
    // No space to cut at, and a title that just fits.
    let (t, _) = section_title(&"x".repeat(200), &"y".repeat(200));
    assert_eq!(t.chars().count(), TITLE_MAX);
    let (t, full) = section_title(&"x".repeat(TITLE_MAX - 9), "Status");
    assert_eq!((t.chars().count(), full), (TITLE_MAX, None));
}

/// #478: a section is already there only when an import of the same
/// file wrote it. The Status, Context and Decision of the second ADR
/// come in with their text, and so does an entry with the title of an
/// item made by hand; importing each file again adds nothing.
#[test]
fn only_an_item_of_the_same_file_is_already_there() {
    let mut s = Store::open_in_memory(crate::Actor::default()).unwrap();
    let mut by_hand = NewItem::new(Kind::Decision, "Glossary");
    by_hand.body = Some("Written by hand.".into());
    s.create_item(by_hand).unwrap();
    let glossary = "## Glossary\n\nADR: architecture decision record.\n";
    let files = [
        ("doc/adr/0001-use-sqlite.md", "0001-use-sqlite", ADR_1),
        ("doc/adr/0002-use-fts5.md", "0002-use-fts5", ADR_2),
        ("doc/adr/glossary.md", "glossary", glossary),
    ];
    let import = |s: &mut Store, (source, stem, md): (&str, &str, &str)| {
        let e = parse(FileClass::Sections(Kind::Decision), stem, md);
        s.import_entries(source, &e, None).unwrap()
    };
    for (file, want) in files.into_iter().zip([4, 4, 1]) {
        let r = import(&mut s, file);
        assert_eq!((r.items, r.skipped), (want, 0), "{}: {r:?}", file.0);
    }
    let bodies: Vec<String> = items(&s).into_iter().filter_map(|i| i.2).collect();
    for text in [
        "Offline relevance",
        "FTS5 with triggers",
        "ADR: architecture",
        "Written by hand",
    ] {
        assert!(
            bodies.iter().any(|b| b.contains(text)),
            "{text}: {bodies:?}"
        );
    }
    let before = items(&s).len();
    for (file, want) in files.into_iter().zip([4, 4, 1]) {
        let r = import(&mut s, file);
        assert_eq!((r.items, r.skipped), (0, want), "{}: {r:?}", file.0);
    }
    assert_eq!(items(&s).len(), before);
}

#[test]
fn rules_per_bullet_and_paragraph() {
    let md = "# Regras\n\nResponda em português.\nSempre.\n\n- Rode os testes\n- Sem unwrap\n";
    assert_eq!(
        parse(FileClass::Rules, "CLAUDE", md),
        [
            rule("Responda em português. Sempre."),
            rule("Rode os testes"),
            rule("Sem unwrap")
        ]
    );
}

/// #277: a bullet wrapped onto lines indented past its marker is one
/// rule; a line that is not indented past it is still a rule apart.
#[test]
fn a_wrapped_bullet_is_one_rule() {
    let md = "# Regras\n\n- Sempre rode os testes antes do commit,\n  inclusive os de \
                  integração.\n- Sem unwrap\nTexto solto.\n\n1. Numerado que\n   continua.\n  \
                  - Aninhado\n    que continua\n";
    assert_eq!(
        parse(FileClass::Rules, "CLAUDE", md),
        [
            rule("Sempre rode os testes antes do commit, inclusive os de integração."),
            rule("Sem unwrap"),
            rule("Texto solto."),
            rule("Numerado que continua."),
            rule("Aninhado que continua"),
        ]
    );
}

/// #277: a task wrapped onto the next lines keeps its whole title, and
/// what is indented under it after a blank line, a code block
/// included, is its body, not dropped.
#[test]
fn a_wrapped_task_keeps_its_title_and_what_is_under_it() {
    let md = "- [ ] Implement the parser for the new\n      syntax of rules\n\n  \
                  The grammar is in docs/grammar.md.\n  Keep it LL(1).\n\n  ```sh\n  \
                  cargo test parser\n\n  cargo test lexer\n  ```\n  - [ ] Error\n    \
                  messages\n\n    With the line and column.\n\n  Parent again.\n- [x] Next\n";
    assert_items(
        FileClass::List(Kind::Task),
        "TODO",
        md,
        [
            (
                "Implement the parser for the new syntax of rules",
                Some(
                    "The grammar is in docs/grammar.md.\nKeep it LL(1).\n\n```sh\n\
                         cargo test parser\n\ncargo test lexer\n```\n\nParent again.",
                ),
                false,
                None,
            ),
            (
                "Error messages",
                Some("With the line and column."),
                false,
                Some(0),
            ),
            ("Next", None, true, None),
        ],
    );

    // Too long for a title: the whole text opens the body.
    let first = "palavra ".repeat(20);
    let wrap = "palavra ".repeat(10);
    let md = format!("- {first}\n  {wrap}\n\n  Detalhe.\n");
    let e = parse(FileClass::List(Kind::Debt), "DEBT", &md);
    let (title, body, ..) = item(&e[0]);
    let full = format!("{first}{wrap}");
    assert!(title.ends_with('…'), "{title}");
    assert_eq!(body, Some(format!("{}\n\nDetalhe.", full.trim()).as_str()));
}

/// #277: in a file of notes the lines of a checkbox are the task's,
/// not the note's.
#[test]
fn the_lines_of_a_checkbox_are_not_the_section_s() {
    let md = "## Banco\n\nUsa WAL.\n\n- [ ] medir o checkpoint\n  com 1000 páginas\n\n  \
                  Anotar o tempo.\n\nDepois do item.\n";
    assert_items(
        FileClass::Sections(Kind::Note),
        "MEMORY",
        md,
        [
            (
                "medir o checkpoint com 1000 páginas",
                Some("Anotar o tempo."),
                false,
                None,
            ),
            ("Banco", Some("Usa WAL.\n\nDepois do item."), false, None),
        ],
    );
}

/// #353: an example in a code block, fenced with tildes or with more
/// backticks than a fence inside it, is code: its checkbox is no
/// task, and its `#` line is no heading, in any kind of file.
#[test]
fn an_example_in_a_code_fence_is_neither_an_item_nor_a_heading() {
    let md = "## Example\n\n~~~md\n- [ ] not a task\n# not a heading\n~~~\n";
    assert_items(
        FileClass::Sections(Kind::Note),
        "notes",
        md,
        [(
            "Example",
            Some("~~~md\n- [ ] not a task\n# not a heading\n~~~"),
            false,
            None,
        )],
    );

    let md = "````md\n```\n- [ ] inside four\n````\n- [ ] after\n";
    assert_items(
        FileClass::List(Kind::Task),
        "TODO",
        md,
        [("after", None, false, None)],
    );

    // A `#` line in code cuts no section, with backticks too.
    let md = "## Setup\n\n```sh\n# install\ncargo build\n```\n\n## Run\n\ncargo run\n";
    assert_items(
        FileClass::Sections(Kind::Note),
        "notes",
        md,
        [
            (
                "Setup",
                Some("```sh\n# install\ncargo build\n```"),
                false,
                None,
            ),
            ("Run", Some("cargo run"), false, None),
        ],
    );

    let md = "# Handoff\n\nFiz o parser.\n\n~~~\n## Próximos passos\n~~~\n\n\
                  ## Próximos passos\n\nEscrever testes.\n";
    assert_eq!(
        parse(FileClass::Handoff, "HANDOFF", md),
        [Entry::Handoff {
            summary: "# Handoff\n\nFiz o parser.\n\n~~~\n## Próximos passos\n~~~".into(),
            next_step: "## Próximos passos\n\nEscrever testes.".into(),
        }]
    );

    let md = "# Regras\n\n- Use o formato:\n\n  ~~~\n  - [ ] x\n  ~~~\n- Sem unwrap\n";
    assert_eq!(
        parse(FileClass::Rules, "CLAUDE", md),
        [
            rule("Use o formato:"),
            rule("~~~ - [ ] x ~~~"),
            rule("Sem unwrap")
        ]
    );
}

/// #353: a fence may be indented up to three columns past the text of
/// the list item it is in, however deep; four spaces at the margin
/// are indented code, which opens no fence that would hide the rest.
#[test]
fn a_fence_counts_its_indentation_from_its_list_item() {
    let md = "- [ ] Parent\n  - [ ] Child\n\n    ~~~sh\n    # comment\n    \
                  - [ ] not a task\n    ~~~\n- [ ] Next\n";
    assert_items(
        FileClass::List(Kind::Task),
        "TODO",
        md,
        [
            ("Parent", None, false, None),
            (
                "Child",
                Some("~~~sh\n# comment\n- [ ] not a task\n~~~"),
                false,
                Some(0),
            ),
            ("Next", None, false, None),
        ],
    );

    let md = "Exemplo:\n\n    ```rust\n\n- [ ] real task\n";
    assert_items(
        FileClass::Sections(Kind::Note),
        "notes",
        md,
        [
            ("real task", None, false, None),
            ("notes", Some("Exemplo:\n\n    ```rust"), false, None),
        ],
    );
}

/// #566: a checkbox or a bullet in an indented code block (after a
/// blank line) is an example, as in a fence; right under a line of
/// text it is taken for the list it was likely meant to be.
#[test]
fn an_example_in_indented_code_is_no_item() {
    let md = "Formato:\n\n    - [ ] exemplo\n    - outro\n\n- [ ] real\n";
    assert_items(
        FileClass::Sections(Kind::Note),
        "notes",
        md,
        [
            ("real", None, false, None),
            (
                "notes",
                Some("Formato:\n\n    - [ ] exemplo\n    - outro"),
                false,
                None,
            ),
        ],
    );
    // Under a task, its body; four columns past the margin and two past
    // the text of the item, a subtask.
    let md = "- [ ] a\n\n      - [ ] b\n- [ ] c\n\n    - [ ] d\n";
    assert_items(
        FileClass::List(Kind::Task),
        "TODO",
        md,
        [
            ("a", Some("- [ ] b"), false, None),
            ("c", None, false, None),
            ("d", None, false, Some(1)),
        ],
    );
    let md = "Tarefas:\n    - [ ] a\n    - [ ] b\n";
    assert_items(
        FileClass::List(Kind::Task),
        "TODO",
        md,
        [("a", None, false, None), ("b", None, false, None)],
    );

    let md = "- Use o formato:\n\n      - um\n      - dois\n- Sem unwrap\n";
    assert_eq!(
        parse(FileClass::Rules, "CLAUDE", md),
        [
            rule("Use o formato:"),
            rule("- um - dois"),
            rule("Sem unwrap")
        ]
    );
}

/// #358: a `#` line indented four columns past the margin (a shell
/// comment in an indented code block, or under a paragraph line) cuts
/// no section and starts no next step; one indented under a list
/// item, up to three columns past its text, is still a heading.
#[test]
fn a_hash_line_in_indented_code_is_no_heading() {
    let md = "## Setup\n\nTexto.\n\n    # instale as dependências\n    npm i\n\n\
                  Depois.\n    # não é título\n\n## Run\n\ncargo run\n";
    assert_items(
        FileClass::Sections(Kind::Note),
        "notes",
        md,
        [
            (
                "Setup",
                Some(
                    "Texto.\n\n    # instale as dependências\n    npm i\n\n\
                         Depois.\n    # não é título",
                ),
                false,
                None,
            ),
            ("Run", Some("cargo run"), false, None),
        ],
    );

    let md = "# Handoff\n\nFiz o parser:\n\n\t# Próximos passos\n\tcargo test\n\n\
                  ## Próximos passos\n\nEscrever testes.\n";
    assert_eq!(
        parse(FileClass::Handoff, "HANDOFF", md),
        [Entry::Handoff {
            summary: "# Handoff\n\nFiz o parser:\n\n\t# Próximos passos\n\tcargo test".into(),
            next_step: "## Próximos passos\n\nEscrever testes.".into(),
        }]
    );

    let md = "# Regras\n\n- Rode antes:\n\n      # formata\n      cargo fmt\n- Sem unwrap\n";
    assert_eq!(
        parse(FileClass::Rules, "CLAUDE", md),
        [
            rule("Rode antes:"),
            rule("# formata cargo fmt"),
            rule("Sem unwrap")
        ]
    );

    // Under a list item, counted from its text: two columns past it, a
    // heading (the plain bullet under it is done); four, indented code,
    // the task's body.
    let md = "- [ ] a\n    ## Feito\n- b\n";
    assert_items(
        FileClass::List(Kind::Task),
        "TODO",
        md,
        [("a", None, false, None), ("b", None, true, None)],
    );
    let md = "- [ ] a\n\n      ## Feito\n- b\n";
    assert_items(
        FileClass::List(Kind::Task),
        "TODO",
        md,
        [
            ("a", Some("## Feito"), false, None),
            ("b", None, false, None),
        ],
    );
}

/// #275: a file saved as UTF-8 with a byte order mark keeps its first
/// heading a heading and its first checkbox a task.
#[test]
fn a_byte_order_mark_hides_neither_the_first_heading_nor_the_first_bullet() {
    let e = parse(
        FileClass::Rules,
        "CLAUDE",
        "\u{feff}# Regras\n\n- Rode os testes\n",
    );
    assert_eq!(e, [rule("Rode os testes")]);

    assert_items(
        FileClass::List(Kind::Task),
        "TODO",
        "\u{feff}- [ ] Migrar o banco\n- [ ] Segunda tarefa\n",
        [
            ("Migrar o banco", None, false, None),
            ("Segunda tarefa", None, false, None),
        ],
    );

    assert_items(
        FileClass::Sections(Kind::Note),
        "MEMORY",
        "\u{feff}# Banco\n\nUsa WAL.\n",
        [("Banco", Some("Usa WAL."), false, None)],
    );

    let e = parse(FileClass::Brief, "projectbrief", "\u{feff}# Project\n");
    assert_eq!(
        e,
        [Entry::Brief {
            text: "# Project".into()
        }]
    );
}

/// Every class of file, for what holds whatever the class.
const CLASSES: [FileClass; 5] = [
    FileClass::Brief,
    FileClass::Rules,
    FileClass::Handoff,
    FileClass::List(Kind::Task),
    FileClass::Sections(Kind::Note),
];

/// #357: a file with CRLF gives the entries the same file with LF
/// does.
#[test]
fn a_file_with_crlf_gives_the_entries_of_the_same_one_with_lf() {
    let md = "# Título\n\nUm parágrafo\nem duas linhas.\n\n## Feito\n\n\
                  - [x] Um item quebrado\n  em duas linhas\n\n  Detalhe do item.\n\
                  \x20 - [ ] Um filho\n- Um item sem caixa\n  continuado\n\n\
                  ```sh\n# não é título\n\nls\n```\n\n## Próximos passos\n\nSeguir.\n";
    let crlf = md.replace('\n', "\r\n");
    for class in CLASSES {
        let lf = parse(class, "x", md);
        assert!(lf.len() > 2, "{class:?}: {lf:?}");
        assert_eq!(parse(class, "x", &crlf), lf, "{class:?}");
    }
}

/// #357: a file with nothing but blank space in it, or a byte order
/// mark, has no entries.
#[test]
fn an_empty_file_has_no_entries() {
    for class in CLASSES {
        for text in ["", "\n", " \r\n\t\r\n", "\u{feff}", "\u{feff}\r\n"] {
            assert_eq!(parse(class, "x", text), [], "{class:?} {text:?}");
        }
    }
}

#[test]
fn handoff_splits_next_step() {
    let md = "# Handoff\n\nFiz o parser.\n\n## Próximos passos\n\nEscrever testes.\n";
    let e = parse(FileClass::Handoff, "HANDOFF", md);
    assert_eq!(
        e,
        [Entry::Handoff {
            summary: "# Handoff\n\nFiz o parser.".into(),
            next_step: "## Próximos passos\n\nEscrever testes.".into(),
        }]
    );
}

/// #279: a handoff or a brief the start of a session cannot hold is
/// kept as a note, not refused: the import goes on, leaves no session
/// behind, and importing again adds nothing in any form.
#[test]
fn what_the_start_of_a_session_cannot_hold_is_kept_as_a_note() {
    let mut s = Store::open_in_memory(crate::Actor::default()).unwrap();
    let sessions = |s: &Store| -> i64 {
        s.connection()
            .query_row("SELECT count(*) FROM sessions", [], |r| r.get(0))
            .unwrap()
    };

    // One that fits is a pending handoff.
    let md = "Fiz o parser.\n\n## Next steps\n\nEscrever testes.\n";
    let e = parse(FileClass::Handoff, "HANDOFF", md);
    let r = s.import_entries("HANDOFF.md", &e, None).unwrap();
    assert_eq!((r.handoffs, r.items, r.as_notes.len()), (1, 0, 0), "{r:?}");
    assert_eq!(s.pending_handoffs().unwrap().len(), 1);

    // One past the budget (a 9 KB progress.md) is a note, and the
    // file's tasks are written.
    let long = "Worked on a long piece of the parser and wrote it all down. ".repeat(150);
    let md = format!("# Progress\n\n{long}\n\n## Next steps\n\nGo on.\n\n- [ ] Write the docs\n");
    let e = parse(FileClass::Handoff, "progress", &md);
    let before = sessions(&s);
    let r = s.import_entries("docs/progress.md", &e, None).unwrap();
    assert_eq!((r.handoffs, r.items), (0, 2), "{r:?}");
    assert_eq!(r.as_notes.len(), 1, "{r:?}");
    assert_eq!(r.as_notes[0].what, "handoff");
    assert_eq!(sessions(&s), before, "no session is left behind");
    let note = s.get_item(r.as_notes[0].id).unwrap();
    assert_eq!(
        (note.kind, note.title.as_str()),
        (Kind::Note, "Handoff imported from progress.md")
    );
    let body = note.body.unwrap();
    assert!(
        body.contains(long.trim()) && body.ends_with("Go on."),
        "{body}"
    );
    let again = s.import_entries("docs/progress.md", &e, None).unwrap();
    assert_eq!(
        (
            again.items,
            again.handoffs,
            again.skipped,
            again.as_notes.len()
        ),
        (0, 0, 2, 0),
        "{again:?}"
    );
    assert_eq!(sessions(&s), before);

    // A brief past what the pending handoffs leave: a note titled as a
    // brief too long for any session is.
    let account = "Wrote a long account of the session for the next one. ".repeat(116);
    s.record_handoff_apart(None, &account, "Go on").unwrap();
    let md = "The project is a tracker for agents. ".repeat(50);
    let e = parse(FileClass::Brief, "projectbrief", &md);
    assert!(matches!(&e[..], [Entry::Brief { .. }]), "{e:?}");
    let r = s
        .import_entries("memory-bank/projectbrief.md", &e, None)
        .unwrap();
    assert!(!r.brief, "{r:?}");
    assert_eq!(r.as_notes.len(), 1, "{r:?}");
    assert_eq!(r.as_notes[0].what, "brief");
    assert_eq!(s.brief().unwrap(), None);
    let note = s.get_item(r.as_notes[0].id).unwrap();
    assert_eq!(note.title, "projectbrief");
    assert_eq!(note.body.as_deref(), Some(md.trim()));
    let again = s
        .import_entries("memory-bank/projectbrief.md", &e, None)
        .unwrap();
    assert_eq!((again.items, again.skipped, again.brief), (0, 1, false));
}

#[test]
fn long_bullets_get_a_short_title() {
    let long = "palavra ".repeat(40);
    let (t, b) = title_and_body(&long);
    assert!(t.chars().count() <= TITLE_MAX && t.ends_with('…'));
    assert_eq!(b.as_deref(), Some(long.trim()));
}

/// #363: a title is one line, as the store asks. A line break in the
/// text (a file name with one, on Linux) becomes a space: the store
/// would refuse it and stop the import.
#[test]
fn an_imported_title_is_one_line() {
    let (t, b) = title_and_body("notes\nfrom\r\n  the team");
    assert_eq!((t.as_str(), b), ("notes from the team", None));
    let mut s = Store::open_in_memory(crate::Actor::default()).unwrap();
    let e = parse(
        FileClass::Sections(Kind::Note),
        "notes\nfrom the team",
        "Some text.\n",
    );
    let r = s
        .import_entries("notes\nfrom the team.md", &e, None)
        .unwrap();
    assert_eq!(r.items, 1);
    let i = s.list_items(&Default::default()).unwrap();
    assert_eq!(i[0].title, "notes from the team");
}

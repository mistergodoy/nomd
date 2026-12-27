mod common;

use common::{add_tag, invalid, open, remove_tag};
use nomd_core::topics::{IMPORTED, MAX_TOPICS, NewTopic, NoJudge, TopicJudge, TopicPatch, Verdict};
use nomd_core::{Actor, Error, ItemFilter, ItemPatch, Kind, NewItem, RefKind, Status, Store};

fn store() -> Store {
    Store::open_in_memory(Actor::default()).unwrap()
}

fn version(s: &Store) -> i64 {
    s.list_topics().unwrap().0
}

fn topic(name: &str, description: &str) -> NewTopic {
    NewTopic {
        name: name.into(),
        description: description.into(),
        ..Default::default()
    }
}

/// Creates after reading the list, as the agent must.
fn create(s: &mut Store, mut t: NewTopic) -> Result<String, Error> {
    t.seen_version = Some(version(s));
    s.create_topic(t, &NoJudge).map(|j| j.value)
}

/// A judge that answers from a table keyed by the proposed name.
struct Fake(Vec<(&'static str, Verdict)>);

impl TopicJudge for Fake {
    fn judge(&self, existing: &[(String, String)], name: &str, _: &str) -> Result<Verdict, String> {
        assert!(
            existing.iter().all(|(n, _)| n != name),
            "a topic is never judged against itself"
        );
        assert!(
            existing.iter().all(|(n, _)| n != IMPORTED),
            "the import marker is not a subject to compare with"
        );
        Ok(self
            .0
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| v.clone())
            .unwrap_or_default())
    }
}

fn same_as(name: &'static str, topic: &str) -> (&'static str, Verdict) {
    (
        name,
        Verdict {
            same_as: Some(topic.into()),
            close: vec![],
        },
    )
}

fn close(name: &'static str, topics: &[&str]) -> (&'static str, Verdict) {
    (
        name,
        Verdict {
            same_as: None,
            close: topics.iter().map(|t| t.to_string()).collect(),
        },
    )
}

fn judged(
    s: &mut Store,
    judge: &dyn TopicJudge,
    mut t: NewTopic,
) -> Result<nomd_core::topics::Judged<String>, Error> {
    t.seen_version = Some(version(s));
    s.create_topic(t, judge)
}

fn seeded() -> Store {
    let mut s = store();
    create(
        &mut s,
        NewTopic {
            aliases: vec!["pesquisa".into()],
            ..topic(
                "busca",
                "Busca por texto dos itens: FTS5, normalização, radicais e BM25",
            )
        },
    )
    .unwrap();
    create(
        &mut s,
        topic(
            "hooks",
            "Integração com o Claude Code: SessionStart, UserPromptSubmit, Stop e o servidor MCP",
        ),
    )
    .unwrap();
    s
}

#[test]
fn the_list_must_be_read_first() {
    let mut s = store();
    let t = topic("hooks", "Integração com o Claude Code e seus eventos");
    assert!(invalid(s.create_topic(t.clone(), &NoJudge)).contains("list_topics"));
    let v = version(&s);
    create(
        &mut s,
        topic("busca", "Busca por texto dos itens e seus índices"),
    )
    .unwrap();
    let stale = NewTopic {
        seen_version: Some(v),
        ..t.clone()
    };
    assert!(
        invalid(s.create_topic(stale, &NoJudge)).contains("list_topics"),
        "the list changed since"
    );
    create(&mut s, t).unwrap();
}

#[test]
fn names_are_slugs_and_kinds_or_statuses_are_reserved() {
    let mut s = store();
    assert_eq!(
        create(
            &mut s,
            topic("Métricas de Contexto", "Tokens, acertos e ruído da injeção")
        )
        .unwrap(),
        "metricas-de-contexto"
    );
    for name in ["Decisões", "bugs", "pendência", "in progress"] {
        let m = invalid(create(
            &mut s,
            topic(name, "Qualquer coisa que se queira marcar"),
        ));
        assert!(m.contains("kind or status"), "{name}: {m}");
    }
    assert!(invalid(create(&mut s, topic("ui", "curta"))).contains("description"));
}

/// #368: a kind or status is compared without the stemmer, which is
/// Portuguese: `dono` is not `done`, `progresso` is not `in-progress`,
/// `notar` is not `note`. Plurals, accents, the feminine and the
/// stopwords of the status still make the same word.
#[test]
fn kinds_and_statuses_are_compared_without_the_stem() {
    let mut s = store();
    for (name, description) in [
        ("dono", "Pedidos e decisões do dono do projeto, com a data"),
        ("progresso", "Medidas de avanço do roadmap entre as versões"),
        (
            "notar",
            "Sinais que o agente deve perceber sozinho na conversa",
        ),
    ] {
        assert_eq!(create(&mut s, topic(name, description)).unwrap(), name);
    }
    // As an alias too (in another project: here it would be `dono`).
    let mut other = store();
    let t = NewTopic {
        aliases: vec!["dona".into()],
        ..topic(
            "responsavel",
            "Quem responde por cada parte do código e revisa as mudanças",
        )
    };
    assert_eq!(create(&mut other, t).unwrap(), "responsavel");
    let (_, topics) = other.list_topics().unwrap();
    let t = topics.iter().find(|t| t.name == "responsavel").unwrap();
    assert_eq!(t.aliases, ["dona"]);

    for name in [
        "notas",
        "Notes",
        "bugs",
        "tarefas",
        "tasks",
        "feitos",
        "Feitas",
        "Concluídas",
        "aberta",
        "bloqueadas",
        "descartada",
        "Dívidas",
        "Done",
        "in-progress",
        "em andamento",
        "decisions",
    ] {
        let m = invalid(create(
            &mut s,
            topic(name, "Qualquer coisa que se queira marcar"),
        ));
        assert!(m.contains("kind or status"), "{name}: {m}");
    }
    for alias in ["concluidos", "Pendências", "done"] {
        let m = invalid(other.update_topic(
            "responsavel",
            TopicPatch {
                add_aliases: vec![alias.into()],
                ..Default::default()
            },
            &NoJudge,
        ));
        assert!(m.contains("kind or status"), "{alias}: {m}");
    }
}

/// #366: `todo` is a name (the product's list), not a stopword; a name of
/// stopwords only is still refused.
#[test]
fn todo_is_a_name() {
    let mut s = store();
    let t = topic(
        "todo",
        "A lista do que dá para fazer agora, com o foco e os bloqueados",
    );
    assert_eq!(create(&mut s, t).unwrap(), "todo");
    let m = invalid(create(
        &mut s,
        topic("TODO", "Algo bem diferente de tudo o que existe aqui"),
    ));
    assert!(m.contains("same name"), "{m}");
    let m = invalid(create(
        &mut s,
        topic("de-o", "Qualquer coisa que se queira marcar"),
    ));
    assert!(m.contains("no meaningful word"), "{m}");
}

#[test]
fn the_same_name_is_refused_even_with_a_reason() {
    let mut s = seeded();
    for name in ["Buscas", "pesquisas", "HOOK"] {
        let t = NewTopic {
            distinct_from: vec![
                ("busca".into(), "é outra coisa, prometo, juro mesmo".into()),
                ("hooks".into(), "é outra coisa, prometo, juro mesmo".into()),
            ],
            ..topic(name, "Algo bem diferente de tudo o que existe aqui")
        };
        let m = invalid(create(&mut s, t));
        assert!(m.contains("same name"), "{name}: {m}");
    }
}

#[test]
fn names_that_differ_only_in_numbers_are_different() {
    let mut s = store();
    create(
        &mut s,
        NewTopic {
            aliases: vec!["fase-6".into()],
            ..topic(
                "piloto",
                "Uso real neste repositório para medir acertos, ruído e faltas",
            )
        },
    )
    .unwrap();
    // Neither the same name nor a misspelling of fase-6.
    create(
        &mut s,
        NewTopic {
            aliases: vec!["fase-7".into()],
            ..topic(
                "publicacao",
                "Lançamento: crates.io, README, licença e versão pública",
            )
        },
    )
    .unwrap();
    create(
        &mut s,
        topic(
            "v1",
            "Escopo da primeira versão: o que entra e o que fica fora",
        ),
    )
    .unwrap();
    create(
        &mut s,
        topic(
            "v2",
            "Ideias guardadas para depois do lançamento, sem prazo",
        ),
    )
    .unwrap();

    // Leading zeros are another spelling of the same number.
    let m = invalid(create(
        &mut s,
        topic("fase-06", "Qualquer coisa bem diferente do que já existe"),
    ));
    assert!(m.contains("same name") && m.contains("piloto"), "{m}");
}

#[test]
fn close_topics_need_a_reason_for_each() {
    let mut s = seeded();
    let t = topic(
        "busca-contexto",
        "Seleção do que entra no contexto de cada mensagem",
    );
    let m = invalid(create(&mut s, t.clone()));
    assert!(
        m.contains("too close") && m.contains("- busca:") && !m.contains("- hooks:"),
        "{m}"
    );

    // Named in another's description.
    let m = invalid(create(
        &mut s,
        topic("mcp", "Servidor e ferramentas expostas ao agente"),
    ));
    assert!(m.contains("- hooks:") && m.contains("description"), "{m}");

    // Descriptions sharing most words.
    let m = invalid(create(
        &mut s,
        topic(
            "indice",
            "Índice de texto dos itens: FTS5, normalização e radicais",
        ),
    ));
    assert!(m.contains("- busca:"), "{m}");

    // A reason too short is not a reason.
    let short = NewTopic {
        distinct_from: vec![("busca".into(), "é outra".into())],
        ..t.clone()
    };
    assert!(invalid(create(&mut s, short)).contains("busca"));

    let ok = NewTopic {
        distinct_from: vec![(
            "Busca".into(),
            "busca é o índice de texto; isto é a escolha do que injetar".into(),
        )],
        ..t
    };
    assert_eq!(create(&mut s, ok).unwrap(), "busca-contexto");
    let kept: Option<String> = s
        .connection()
        .query_row(
            "SELECT distinctions FROM topics WHERE name = 'busca-contexto'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(kept.unwrap().starts_with("busca: busca é o índice"));
}

/// #858: the reasons a new description replaces stay in the history, as the
/// ones given at creation do; the same reasons again add no event.
#[test]
fn replaced_reasons_are_in_the_history() {
    let mut s = seeded();
    let first = "busca é o índice de texto; isto é a escolha do que injetar";
    let second = "busca acha itens; isto decide o que vai em cada mensagem";
    let reason = |r: &str| vec![("busca".to_string(), r.to_string())];
    create(
        &mut s,
        NewTopic {
            distinct_from: reason(first),
            ..topic(
                "busca-contexto",
                "Seleção do que entra no contexto de cada mensagem",
            )
        },
    )
    .unwrap();
    let judge = Fake(vec![]);
    for (description, why) in [
        ("O que entra no contexto de cada mensagem do dono", second),
        ("O que entra no contexto de cada mensagem enviada", second),
    ] {
        let patch = TopicPatch {
            description: Some(description.into()),
            distinct_from: reason(why),
            seen_version: Some(version(&s)),
            ..Default::default()
        };
        assert!(
            s.update_topic("busca-contexto", patch, &judge)
                .unwrap()
                .value
        );
    }

    let mut stmt = s
        .connection()
        .prepare(
            "SELECT old_value, new_value FROM events
              WHERE target_type = 'topic' AND target_id = 'busca-contexto'
                AND field = 'distinctions' ORDER BY id",
        )
        .unwrap();
    let events: Vec<(Option<String>, Option<String>)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let kept = |r: &str| Some(format!("busca: {r}"));
    assert_eq!(
        events,
        [(None, kept(first)), (kept(first), kept(second))],
        "the same reasons again are no change"
    );
}

#[test]
fn unrelated_topics_pass() {
    let mut s = seeded();
    create(
        &mut s,
        topic("backup", "Cópias do banco antes de migrar e diárias"),
    )
    .unwrap();
    let (_, topics) = s.list_topics().unwrap();
    let names: Vec<&str> = topics.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["backup", "busca", "hooks", "imported"]);
}

#[test]
fn tags_are_topics_or_their_aliases() {
    let mut s = seeded();
    let mut n = NewItem::new(Kind::Bug, "Plural de sessões não casa");
    n.tags = vec!["Pesquisa".into()];
    let id = s.create_item(n).unwrap();
    assert_eq!(s.show(id).unwrap().tags, ["busca"], "alias stored as topic");

    let m = invalid(add_tag(&mut s, id, "buscas-textuais"));
    assert!(m.contains("not a topic") && m.contains("'busca'"), "{m}");
    let m = invalid(add_tag(&mut s, id, "deploy"));
    assert!(m.contains("list_topics"), "{m}");

    assert!(
        !add_tag(&mut s, id, "Buscas").unwrap(),
        "plural of busca: the same topic"
    );
    add_tag(&mut s, id, "hooks").unwrap();
    add_tag(&mut s, id, "imported").unwrap();
    create(
        &mut s,
        topic("backup", "Cópias do banco antes de migrar e diárias"),
    )
    .unwrap();
    assert!(invalid(add_tag(&mut s, id, "backup")).contains("one to 3"));
    assert!(!add_tag(&mut s, id, "pesquisa").unwrap(), "already there");

    let found = s
        .list_items(&ItemFilter {
            tags: vec!["pesquisa".into()],
            statuses: Status::ALL.to_vec(),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(found.len(), 1);
    let (_, topics) = s.list_topics().unwrap();
    let busca = topics.iter().find(|t| t.name == "busca").unwrap();
    assert_eq!(busca.counts.get(&Status::Open), Some(&1));
    assert_eq!(busca.aliases, ["pesquisa"]);
}

#[test]
fn tags_come_off_by_name_alias_or_old_spelling() {
    let mut s = seeded();
    let mut n = NewItem::new(Kind::Decision, "SQLite com FTS5");
    n.tags = vec!["busca".into(), "hooks".into()];
    let id = s.create_item(n).unwrap();
    // A tag from before topics (not one of them), as databases migrated
    // to v6 have.
    s.connection()
        .execute(
            "INSERT INTO tags(item_id, name) VALUES (?1, 'decisao')",
            [id],
        )
        .unwrap();
    assert!(invalid(add_tag(&mut s, id, "imported")).contains("one to 3"));

    assert!(
        remove_tag(&mut s, id, "decisao").unwrap(),
        "not a topic, still removable"
    );
    assert!(
        remove_tag(&mut s, id, "Pesquisa").unwrap(),
        "alias of busca"
    );
    assert!(!remove_tag(&mut s, id, "busca").unwrap(), "already gone");
    assert!(!remove_tag(&mut s, id, "deploy").unwrap(), "never there");
    assert_eq!(s.show(id).unwrap().tags, ["hooks"]);
    assert!(add_tag(&mut s, id, "imported").unwrap(), "room again");

    let events = s.show(id).unwrap().events;
    let deleted = events
        .iter()
        .filter(|e| e.target_type == "tag" && e.action == "delete")
        .count();
    assert_eq!(deleted, 2, "each removal is an event");
    assert!(matches!(
        remove_tag(&mut s, 999, "busca"),
        Err(Error::NotFound(999))
    ));
}

/// An update refused at a tag writes nothing (#253): the fields, the
/// references and the tags it changed before are as they were.
#[test]
fn an_update_refused_at_a_tag_changes_nothing() {
    let mut s = seeded();
    create(
        &mut s,
        topic("backup", "Cópias do banco antes de migrar e diárias"),
    )
    .unwrap();
    let mut n = NewItem::new(Kind::Task, "Write the parser");
    n.tags = vec!["busca".into()];
    n.refs = vec![(RefKind::File, "src/parser.rs".into())];
    let id = s.create_item(n).unwrap();
    let before = s.show(id).unwrap();
    let patch = |remove_tags: &[&str], add_tags: &[&str]| ItemPatch {
        title: Some("Write the NEW parser".into()),
        kind: Some(Kind::Bug),
        remove_refs: vec![(RefKind::File, "src/parser.rs".into())],
        add_refs: vec![(RefKind::File, "src/lexer.rs".into())],
        remove_tags: remove_tags.iter().map(|t| t.to_string()).collect(),
        add_tags: add_tags.iter().map(|t| t.to_string()).collect(),
        ..Default::default()
    };
    let unchanged = |s: &Store| {
        let after = s.show(id).unwrap();
        assert_eq!(after.item.title, "Write the parser");
        assert_eq!(after.item.kind, Kind::Task);
        assert_eq!(after.item.updated_at, before.item.updated_at);
        assert_eq!(after.refs, before.refs);
        assert_eq!(after.tags, ["busca"]);
        assert_eq!(after.events.len(), before.events.len(), "no event either");
    };

    // The last tag is not a topic: refused after the old one came off.
    let m = invalid(s.update_item(id, patch(&["busca"], &["hooks", "lexer"])));
    assert!(m.contains("not a topic"), "{m}");
    unchanged(&s);
    // A fourth topic: refused after the second and the third went on.
    let m = invalid(s.update_item(id, patch(&[], &["hooks", "imported", "backup"])));
    assert!(m.contains("one to 3"), "{m}");
    unchanged(&s);

    // Accepted, all of it is applied, removals first.
    assert!(
        s.update_item(id, patch(&["busca"], &["hooks", "imported", "backup"]))
            .unwrap()
    );
    let after = s.show(id).unwrap();
    assert_eq!(after.item.title, "Write the NEW parser");
    assert_eq!(after.item.kind, Kind::Bug);
    assert_eq!(after.refs, [(RefKind::File, "src/lexer.rs".to_string())]);
    assert_eq!(after.tags, ["backup", "hooks", "imported"]);
    assert!(matches!(
        s.update_item(999, patch(&[], &["hooks"])),
        Err(Error::NotFound(999))
    ));
}

#[test]
fn aliases_must_not_be_ambiguous() {
    let mut s = seeded();
    let m = invalid(s.update_topic(
        "hooks",
        TopicPatch {
            add_aliases: vec!["buscas".into()],
            ..Default::default()
        },
        &NoJudge,
    ));
    assert!(m.contains("ambiguous") && m.contains("busca"), "{m}");
    assert!(
        s.update_topic(
            "hooks",
            TopicPatch {
                add_aliases: vec!["ganchos".into()],
                ..Default::default()
            },
            &NoJudge,
        )
        .unwrap()
        .value
    );
    // A new description is checked like a new topic.
    let patch = TopicPatch {
        description: Some("Busca por texto: FTS5, normalização, radicais e BM25".into()),
        ..Default::default()
    };
    assert!(invalid(s.update_topic("hooks", patch.clone(), &NoJudge)).contains("list_topics"));
    let m = invalid(s.update_topic(
        "hooks",
        TopicPatch {
            seen_version: Some(version(&s)),
            ..patch
        },
        &NoJudge,
    ));
    assert!(m.contains("- busca:"), "{m}");
}

#[test]
fn merging_moves_the_items_and_keeps_the_name_as_alias() {
    let mut s = seeded();
    create(
        &mut s,
        NewTopic {
            distinct_from: vec![(
                "busca".into(),
                "teste de fusão: os dois acabam sendo o mesmo assunto".into(),
            )],
            ..topic("indexacao", "Índice FTS5 e reindexação dos itens")
        },
    )
    .unwrap();
    let mut n = NewItem::new(Kind::Task, "Reindexar ao mudar a normalização");
    n.tags = vec!["indexacao".into(), "busca".into()];
    let both = s.create_item(n).unwrap();
    let mut n = NewItem::new(Kind::Task, "Reindex no verify --fix");
    n.tags = vec!["indexacao".into()];
    let one = s.create_item(n).unwrap();

    assert_eq!(s.merge_topic("indexacao", "busca").unwrap(), 2);
    assert_eq!(s.show(both).unwrap().tags, ["busca"]);
    assert_eq!(s.show(one).unwrap().tags, ["busca"]);
    let (_, topics) = s.list_topics().unwrap();
    let busca = topics.iter().find(|t| t.name == "busca").unwrap();
    assert_eq!(busca.aliases, ["indexacao", "pesquisa"]);
    assert!(!topics.iter().any(|t| t.name == "indexacao"));
    assert!(
        !add_tag(&mut s, one, "indexacao").unwrap(),
        "the old name finds busca, already there"
    );

    let events: i64 = s
        .connection()
        .query_row(
            "SELECT count(*) FROM events WHERE target_type = 'topic'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(events >= 5, "{events}");
}

/// #372: only two different topics are merged, each by its name.
#[test]
fn a_merge_takes_two_different_topics() {
    let mut s = seeded();
    let before = s.list_topics().unwrap();
    for (from, into, why) in [
        ("busca", "busca", "into a different one"),
        ("Busca", "busca", "into a different one"),
        // An alias is not a topic, on either side.
        ("pesquisa", "hooks", "no topic 'pesquisa'"),
        ("hooks", "pesquisa", "no topic 'pesquisa'"),
        ("deploy", "hooks", "no topic 'deploy'"),
        ("hooks", "deploy", "no topic 'deploy'"),
    ] {
        let m = invalid(s.merge_topic(from, into));
        assert!(m.contains(why), "{from} into {into}: {m}");
    }
    assert_eq!(s.list_topics().unwrap(), before);
}

/// #372: the aliases of the merged topic go with it, and still find the
/// items, now by the topic that stays.
#[test]
fn merging_takes_the_aliases_along() {
    let mut s = seeded();
    let mut n = NewItem::new(Kind::Task, "Ordenar os resultados");
    n.tags = vec!["pesquisa".into()];
    let id = s.create_item(n).unwrap();
    assert_eq!(s.merge_topic("busca", "hooks").unwrap(), 1);
    let (_, topics) = s.list_topics().unwrap();
    let hooks = topics.iter().find(|t| t.name == "hooks").unwrap();
    assert_eq!(hooks.aliases, ["busca", "pesquisa"]);
    assert_eq!(s.show(id).unwrap().tags, ["hooks"]);
    for name in ["busca", "pesquisa"] {
        assert!(!add_tag(&mut s, id, name).unwrap(), "{name} is hooks");
    }
}

/// #370: `imported` says where an item came from, and import-md tags with
/// that name: merged into a subject, it became its alias and the next import
/// was tagged with the subject; the other way, the subject left the judge.
#[test]
fn the_import_marker_is_not_merged_either_way() {
    let mut s = seeded();
    let mut n = NewItem::new(Kind::Task, "Item trazido do TODO.md");
    n.tags = vec![IMPORTED.into()];
    let brought = s.create_item(n).unwrap();
    let mut n = NewItem::new(Kind::Task, "Ordenar os resultados");
    n.tags = vec!["busca".into()];
    let sorted = s.create_item(n).unwrap();
    let before = s.list_topics().unwrap();

    for (from, into) in [
        (IMPORTED, "busca"),
        ("busca", IMPORTED),
        ("Imported", "busca"),
    ] {
        let m = invalid(s.merge_topic(from, into));
        assert!(m.contains("import-md"), "{from} into {into}: {m}");
    }

    assert_eq!(s.list_topics().unwrap(), before);
    assert_eq!(s.show(brought).unwrap().tags, [IMPORTED]);
    assert_eq!(s.show(sorted).unwrap().tags, ["busca"]);
}

#[test]
fn a_judged_synonym_is_refused_even_with_reasons() {
    let mut s = seeded();
    let judge = Fake(vec![same_as("localizar", "Busca")]);
    let t = NewTopic {
        distinct_from: vec![("busca".into(), "é outra coisa, prometo, juro mesmo".into())],
        ..topic("localizar", "Encontrar registros pelo conteúdo escrito")
    };
    let m = invalid(judged(&mut s, &judge, t));
    assert!(
        m.contains("semantic") && m.contains("'busca'") && m.contains("rewrite"),
        "{m}"
    );
    assert!(
        !s.list_topics()
            .unwrap()
            .1
            .iter()
            .any(|t| t.name == "localizar")
    );
}

#[test]
fn judged_close_topics_need_a_reason() {
    let mut s = seeded();
    let judge = Fake(vec![close("eventos", &["hooks", "nao-existe"])]);
    let t = topic("eventos", "Momentos do agente que disparam o nomd");
    let m = invalid(judged(&mut s, &judge, t.clone()));
    assert!(
        m.contains("- hooks:") && m.contains("semantic") && !m.contains("nao-existe"),
        "{m}"
    );
    let ok = NewTopic {
        distinct_from: vec![(
            "hooks".into(),
            "hooks é a integração; isto é a lista de momentos".into(),
        )],
        ..t
    };
    let r = judged(&mut s, &judge, ok).unwrap();
    assert_eq!(r.value, "eventos");
    assert_eq!(r.note, None, "the judge ran");
}

#[test]
fn a_name_the_judge_invents_is_ignored() {
    let mut s = seeded();
    let judge = Fake(vec![same_as("backup", "copias")]);
    let r = judged(
        &mut s,
        &judge,
        topic("backup", "Cópias do banco antes de migrar e diárias"),
    )
    .unwrap();
    assert_eq!((r.value.as_str(), r.note), ("backup", None));
}

/// #424: the judge sees each topic's aliases in its description and may
/// answer with one, the word nearest the proposed one. The alias stands for
/// its topic: only a name was taken before, and an answer with an alias was
/// dropped as made up, so the synonym got in without a word.
#[test]
fn a_judge_answering_with_an_alias_names_its_topic() {
    let mut s = seeded();
    let judge = Fake(vec![
        same_as("procura", "Pesquisa"),
        close("eventos", &["pesquisa", "hooks"]),
    ]);
    let m = invalid(judged(
        &mut s,
        &judge,
        topic("procura", "Encontrar registros pelo conteúdo escrito"),
    ));
    assert!(
        m.contains("semantic") && m.contains("the topic 'busca'"),
        "{m}"
    );

    // Close by an alias: the reason is asked for the topic, by its name.
    let t = topic("eventos", "Momentos do agente que disparam o nomd");
    let m = invalid(judged(&mut s, &judge, t.clone()));
    assert!(
        m.contains("- busca:") && m.contains("- hooks:") && !m.contains("pesquisa:"),
        "{m}"
    );
    let ok = NewTopic {
        distinct_from: vec![
            (
                "busca".into(),
                "busca acha itens; isto são momentos do agente".into(),
            ),
            (
                "hooks".into(),
                "hooks é a integração; isto é a lista de momentos".into(),
            ),
        ],
        ..t
    };
    assert_eq!(judged(&mut s, &judge, ok).unwrap().value, "eventos");

    // A new description judged the same as another topic, by its alias.
    let judge = Fake(vec![same_as("hooks", "pesquisa")]);
    let patch = TopicPatch {
        description: Some("Achar itens pelas palavras que eles contêm".into()),
        seen_version: Some(version(&s)),
        ..Default::default()
    };
    let m = invalid(s.update_topic("hooks", patch, &judge));
    assert!(
        m.contains("semantic") && m.contains("the topic 'busca'"),
        "{m}"
    );
    let (_, topics) = s.list_topics().unwrap();
    assert!(topics.iter().all(|t| t.name != "procura"));
}

/// #424, for a new alias: the judge places it in another topic by that
/// topic's alias, and it is ambiguous, on update and at creation. Placed in
/// its own topic, it is accepted.
#[test]
fn an_alias_judged_another_topics_alias_is_ambiguous() {
    let mut s = seeded();
    let judge = Fake(vec![same_as("localizar", "pesquisa")]);
    let m = invalid(s.update_topic(
        "hooks",
        TopicPatch {
            add_aliases: vec!["localizar".into()],
            ..Default::default()
        },
        &judge,
    ));
    assert!(
        m.contains("ambiguous") && m.contains("the topic 'busca'"),
        "{m}"
    );
    let m = invalid(judged(
        &mut s,
        &judge,
        NewTopic {
            aliases: vec!["localizar".into()],
            ..topic(
                "restauro",
                "Restaurar o arquivo do banco a partir de cópias",
            )
        },
    ));
    assert!(
        m.contains("ambiguous") && m.contains("the topic 'busca'"),
        "{m}"
    );
    let (_, topics) = s.list_topics().unwrap();
    assert!(
        topics
            .iter()
            .all(|t| t.name != "restauro" && !t.aliases.iter().any(|a| a == "localizar")),
        "nothing written"
    );

    let judge = Fake(vec![same_as("ganchos", "hooks")]);
    let r = s
        .update_topic(
            "hooks",
            TopicPatch {
                add_aliases: vec!["ganchos".into()],
                ..Default::default()
            },
            &judge,
        )
        .unwrap();
    assert_eq!((r.value, r.note), (true, None));
}

#[test]
fn the_import_marker_is_left_out_of_the_semantic_check() {
    let mut s = seeded();
    // Fake asserts the judge never sees 'imported'; a verdict naming it
    // anyway (same or close) counts for nothing.
    let judge = Fake(vec![
        same_as("backup", IMPORTED),
        close("restauro", &[IMPORTED]),
    ]);
    for (name, desc) in [
        ("backup", "Cópias do banco antes de migrar e diárias"),
        (
            "restauro",
            "Recuperar o estado salvo depois de uma pane do disco",
        ),
    ] {
        let r = judged(&mut s, &judge, topic(name, desc)).unwrap();
        assert_eq!((r.value.as_str(), r.note), (name, None));
    }
}

#[test]
fn without_a_judge_only_the_lexical_checks_run_and_say_so() {
    let mut s = seeded();
    let r = judged(
        &mut s,
        &NoJudge,
        topic("localizar", "Encontrar registros pelo conteúdo escrito"),
    )
    .unwrap();
    assert_eq!(r.value, "localizar");
    let note = r.note.expect("a note");
    assert!(
        note.contains("did not run") && note.contains("lexical"),
        "{note}"
    );
}

#[test]
fn the_judge_checks_new_aliases_and_descriptions() {
    let mut s = seeded();
    let judge = Fake(vec![
        same_as("localizar", "busca"),
        same_as("hooks", "busca"),
    ]);
    let m = invalid(s.update_topic(
        "hooks",
        TopicPatch {
            add_aliases: vec!["localizar".into()],
            ..Default::default()
        },
        &judge,
    ));
    assert!(m.contains("ambiguous") && m.contains("'busca'"), "{m}");

    // The same for an alias given at creation.
    let m = invalid(judged(
        &mut s,
        &judge,
        NewTopic {
            aliases: vec!["localizar".into()],
            ..topic(
                "restauro",
                "Restaurar o arquivo do banco a partir de cópias",
            )
        },
    ));
    assert!(m.contains("ambiguous"), "{m}");

    // A new description judged the same as another topic.
    let patch = TopicPatch {
        description: Some("Achar itens pelas palavras que eles contêm".into()),
        seen_version: Some(version(&s)),
        ..Default::default()
    };
    let m = invalid(s.update_topic("hooks", patch, &judge));
    assert!(m.contains("semantic") && m.contains("'busca'"), "{m}");
}

/// A judge that records the names it is asked about and finds nothing.
#[derive(Default)]
struct Asked(std::cell::RefCell<Vec<String>>);

impl TopicJudge for Asked {
    fn judge(&self, _: &[(String, String)], name: &str, _: &str) -> Result<Verdict, String> {
        self.0.borrow_mut().push(name.to_owned());
        Ok(Verdict::default())
    }
}

/// A judge that, while it answers, has another connection register a topic.
struct Meanwhile(std::path::PathBuf);

impl TopicJudge for Meanwhile {
    fn judge(&self, _: &[(String, String)], _: &str, _: &str) -> Result<Verdict, String> {
        let mut other = open(&self.0);
        create(
            &mut other,
            topic("query", "Perguntas SQL feitas ao banco de dados"),
        )
        .unwrap();
        Ok(Verdict::default())
    }
}

/// #369: a new alias is judged against the topics of that moment. One
/// created while the judge answers was never compared with it, so the write
/// refuses, with or without a `seen_version`; the retry is judged again.
#[test]
fn an_alias_judged_on_topics_that_changed_is_refused() {
    for given in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("state.db");
        let mut s = open(&db);
        create(&mut s, topic("busca", "Achar itens pelo texto que contêm")).unwrap();
        let patch = TopicPatch {
            add_aliases: vec!["consulta".into()],
            seen_version: given.then(|| version(&s)),
            ..Default::default()
        };
        let m = invalid(s.update_topic("busca", patch.clone(), &Meanwhile(db)));
        assert!(m.contains("list_topics"), "{m}");
        let (now, topics) = s.list_topics().unwrap();
        assert!(topics.iter().any(|t| t.name == "query"));
        assert!(topics.iter().all(|t| t.aliases.is_empty()), "not written");

        // A version given is checked before the judge is asked, too.
        let judge = Asked::default();
        let r = s.update_topic("busca", patch.clone(), &judge);
        if given {
            assert!(invalid(r).contains("list_topics"));
            assert!(judge.0.borrow().is_empty());
            let patch = TopicPatch {
                seen_version: Some(now),
                ..patch
            };
            assert!(s.update_topic("busca", patch, &judge).unwrap().value);
        } else {
            assert!(r.unwrap().value);
        }
        assert_eq!(*judge.0.borrow(), ["consulta"]);
    }
}

/// #372: the version is checked again inside the write (#48). The one before
/// the judge passes here: the topic it never saw is created while it answers,
/// which is how two processes would register synonyms at the same time.
#[test]
fn a_topic_judged_on_topics_that_changed_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("state.db");
    let mut s = open(&db);
    // With no other topic, there would be nothing to ask the judge.
    let other = topic("hooks", "Integração com o Claude Code e seus eventos");
    create(&mut s, other).unwrap();
    let t = topic("backup", "Cópias do banco antes de migrar e diárias");
    let m = invalid(judged(&mut s, &Meanwhile(db), t.clone()));
    assert!(m.contains("list_topics"), "{m}");
    let (_, topics) = s.list_topics().unwrap();
    let names: Vec<&str> = topics.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["hooks", IMPORTED, "query"], "not written");
    // Read again, it goes in.
    assert_eq!(create(&mut s, t).unwrap(), "backup");
}

/// #372: the same for a new description, judged against the other topics.
#[test]
fn a_description_judged_on_topics_that_changed_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("state.db");
    let mut s = open(&db);
    // With no other topic, there would be nothing to ask the judge.
    let other = topic("hooks", "Integração com o Claude Code e seus eventos");
    create(&mut s, other).unwrap();
    let old = "Achar itens pelo texto que contêm";
    create(&mut s, topic("busca", old)).unwrap();
    let new = "Localizar registros por palavras, com radicais e acentos";
    let patch = |s: &Store| TopicPatch {
        description: Some(new.into()),
        seen_version: Some(version(s)),
        ..Default::default()
    };
    let description = |s: &Store| {
        let (_, topics) = s.list_topics().unwrap();
        let t = topics.into_iter().find(|t| t.name == "busca").unwrap();
        t.description
    };
    let read = patch(&s);
    let m = invalid(s.update_topic("busca", read, &Meanwhile(db)));
    assert!(m.contains("list_topics"), "{m}");
    assert_eq!(description(&s), old, "not written");
    let read = patch(&s);
    assert!(s.update_topic("busca", read, &NoJudge).unwrap().value);
    assert_eq!(description(&s), new);
}

/// #372: an alias removed names nothing any more; one that is not of this
/// topic is refused, and the request with it.
#[test]
fn aliases_are_removed_from_their_own_topic() {
    let mut s = seeded();
    let remove = |aliases: &[&str]| TopicPatch {
        remove_aliases: aliases.iter().map(|a| a.to_string()).collect(),
        ..Default::default()
    };
    let before = s.list_topics().unwrap();
    for (name, aliases, missing) in [
        ("busca", &["procura"][..], "procura"),
        // Another topic's alias.
        ("hooks", &["pesquisa"], "pesquisa"),
        // The first one is of this topic: it stays too.
        ("busca", &["pesquisa", "procura"], "procura"),
    ] {
        let m = invalid(s.update_topic(name, remove(aliases), &NoJudge));
        assert!(
            m.contains(&format!("'{missing}' is not an alias of '{name}'")),
            "{m}"
        );
        assert_eq!(s.list_topics().unwrap(), before, "nothing written");
    }

    let r = s.update_topic("busca", remove(&["Pesquisa"]), &NoJudge);
    assert!(r.unwrap().value);
    let (now, topics) = s.list_topics().unwrap();
    assert!(now > before.0, "the list changed: a version read is stale");
    assert!(topics.iter().all(|t| t.aliases.is_empty()));
    let id = s
        .create_item(NewItem::new(Kind::Task, "Ordenar os resultados"))
        .unwrap();
    assert!(invalid(add_tag(&mut s, id, "pesquisa")).contains("not a topic"));
}

/// #372: the topic past the limit is refused before the judge is asked, and
/// a merge makes room for it.
#[test]
fn a_project_has_a_limit_of_topics() {
    let mut s = store();
    // `imported` is one of them. Written directly: the checks of each are
    // not what is tested here.
    for i in s.list_topics().unwrap().1.len()..MAX_TOPICS - 1 {
        s.connection()
            .execute(
                "INSERT INTO topics(name, description) VALUES (?1, 'Só preenche a lista até o limite')",
                [format!("fase-{i}")],
            )
            .unwrap();
    }
    let last = topic("hooks", "Integração com o Claude Code e seus eventos");
    create(&mut s, last).unwrap();
    assert_eq!(s.list_topics().unwrap().1.len(), MAX_TOPICS);

    let t = topic("backup", "Cópias do banco antes de migrar e diárias");
    let judge = Asked::default();
    let m = invalid(judged(&mut s, &judge, t.clone()));
    assert!(
        m.contains(&format!("already has {MAX_TOPICS} topics")) && m.contains("merge_topic"),
        "{m}"
    );
    assert!(judge.0.borrow().is_empty());
    assert_eq!(s.list_topics().unwrap().1.len(), MAX_TOPICS);

    s.merge_topic("fase-1", "fase-2").unwrap();
    assert_eq!(create(&mut s, t).unwrap(), "backup");
}

/// #373: an alias given twice, as written or in another spelling of its
/// slug, is added and judged once; the second insert hit the table's key
/// and the request failed with SQLite's message. Removed twice, it is
/// removed once. A new topic's own name among its aliases is neither an
/// alias nor judged as one.
#[test]
fn an_alias_given_twice_is_one_alias() {
    let mut s = seeded();
    let aliases = |s: &Store, name: &str| {
        let (_, topics) = s.list_topics().unwrap();
        topics.into_iter().find(|t| t.name == name).unwrap().aliases
    };
    let judge = Asked::default();
    let r = s
        .update_topic(
            "hooks",
            TopicPatch {
                add_aliases: vec!["ganchos".into(), "Ganchos".into(), "ganchos".into()],
                ..Default::default()
            },
            &judge,
        )
        .unwrap();
    assert_eq!((r.value, r.note), (true, None));
    assert_eq!(aliases(&s, "hooks"), ["ganchos"]);
    assert_eq!(*judge.0.borrow(), ["ganchos"]);

    let r = s
        .update_topic(
            "hooks",
            TopicPatch {
                remove_aliases: vec!["ganchos".into(), "GANCHOS".into()],
                ..Default::default()
            },
            &NoJudge,
        )
        .unwrap();
    assert!(r.value);
    assert!(aliases(&s, "hooks").is_empty());

    let judge = Asked::default();
    let t = NewTopic {
        aliases: vec!["copias".into(), "Cópias".into(), "backup".into()],
        ..topic("backup", "Cópias do banco antes de migrar e diárias")
    };
    let r = judged(&mut s, &judge, t).unwrap();
    assert_eq!((r.value.as_str(), r.note), ("backup", None));
    assert_eq!(aliases(&s, "backup"), ["copias"]);
    assert_eq!(*judge.0.borrow(), ["backup", "copias"]);
}

#[test]
fn filters_take_several_topics_any_or_all() {
    let mut s = seeded();
    let item = |s: &mut Store, title: &str, tags: &[&str]| {
        let mut n = NewItem::new(Kind::Task, title);
        n.tags = tags.iter().map(|t| t.to_string()).collect();
        s.create_item(n).unwrap()
    };
    let a = item(&mut s, "índice de busca", &["busca"]);
    let b = item(&mut s, "busca dentro do hook", &["busca", "hooks"]);
    let c = item(&mut s, "hook de parada", &["hooks"]);
    item(&mut s, "sem assunto", &[]);

    let listed = |s: &Store, tags: &[&str], all_tags: bool| {
        s.list_items(&ItemFilter {
            tags: tags.iter().map(|t| t.to_string()).collect(),
            all_tags,
            ..Default::default()
        })
        .map(|v| v.iter().map(|i| i.id).collect::<Vec<_>>())
    };
    let ids = |s: &Store, tags: &[&str], all_tags: bool| listed(s, tags, all_tags).unwrap();
    let mut any = ids(&s, &["pesquisa", "hooks"], false);
    any.sort();
    assert_eq!(any, [a, b, c], "an alias finds its topic");
    assert_eq!(ids(&s, &["pesquisa", "hooks"], true), [b]);
    let mut same = ids(&s, &["busca", "Pesquisa", "Buscas"], true);
    same.sort();
    assert_eq!(same, [a, b], "three spellings of one topic count once");
    let m = invalid(listed(&s, &["busca", "nada"], true));
    assert!(m.contains("'nada' is not a topic"), "{m}");

    let found = |tags: &[&str], all: bool| {
        let tags: Vec<String> = tags.iter().map(|t| t.to_string()).collect();
        s.search_tagged("busca", &tags, all, 10).map(|v| {
            let mut v = v.iter().map(|i| i.id).collect::<Vec<_>>();
            v.sort();
            v
        })
    };
    let hits = |tags: &[&str], all: bool| found(tags, all).unwrap();
    assert_eq!(hits(&[], false), [a, b]);
    assert_eq!(hits(&["hooks"], false), [b]);
    assert_eq!(hits(&["busca", "hooks"], true), [b]);
    assert!(invalid(found(&["nada"], false)).contains("'nada' is not a topic"));
}

/// `ls`, `search` and `todo` read a tag filter by one rule, the one that
/// tags (#259): another spelling of a topic's name is the topic, a tag
/// from before topics is found as written, and any other word is refused
/// naming the nearest topics, not answered with an empty list.
#[test]
fn every_filter_reads_a_tag_as_tagging_does() {
    let mut s = seeded();
    let mut n = NewItem::new(Kind::Task, "busca por prefixo");
    n.tags = vec!["busca".into()];
    let a = s.create_item(n).unwrap();
    let b = s
        .create_item(NewItem::new(Kind::Task, "busca antiga"))
        .unwrap();
    s.connection()
        .execute(
            "INSERT INTO tags(item_id, name) VALUES (?1, 'decisao')",
            [b],
        )
        .unwrap();

    let ls = |s: &Store, tag: &str| {
        s.list_items(&ItemFilter {
            tags: vec![tag.into()],
            ..Default::default()
        })
        .map(|v| v.iter().map(|i| i.id).collect::<Vec<_>>())
    };
    let search = |s: &Store, tag: &str| {
        s.search_tagged("busca", &[tag.into()], false, 10)
            .map(|v| v.iter().map(|i| i.id).collect::<Vec<_>>())
    };
    let todo = |s: &Store, tag: &str| {
        s.todo_view(&[tag.into()], false, false)
            .map(|v| v.items.iter().map(|i| i.id).collect::<Vec<_>>())
    };
    type Filter<'a> = &'a dyn Fn(&Store, &str) -> Result<Vec<i64>, Error>;
    let filters: [(&str, Filter); 3] = [("ls", &ls), ("search", &search), ("todo", &todo)];
    for (what, filter) in filters {
        assert_eq!(
            filter(&s, "Buscas").unwrap(),
            [a],
            "{what}: plural of busca"
        );
        assert_eq!(
            filter(&s, "decisao").unwrap(),
            [b],
            "{what}: tag from before topics"
        );
        let m = invalid(filter(&s, "hoks"));
        assert!(m.contains("Did you mean 'hooks'"), "{what}: {m}");
        let m = invalid(filter(&s, "deploy"));
        assert!(
            m.contains("not a topic") && m.contains("list_topics"),
            "{what}: {m}"
        );
    }
}

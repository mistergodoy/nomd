use nomd_core::topics::{NewTopic, TopicPatch};
use nomd_core::{Actor, Error, ItemFilter, Kind, NewItem, Status, Store};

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
    s.create_topic(t)
}

fn refused(r: Result<impl std::fmt::Debug, Error>) -> String {
    match r {
        Err(Error::Invalid(m)) => m,
        other => panic!("expected a refusal, got {other:?}"),
    }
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
    assert!(refused(s.create_topic(t.clone())).contains("list_topics"));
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
        refused(s.create_topic(stale)).contains("list_topics"),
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
        let m = refused(create(
            &mut s,
            topic(name, "Qualquer coisa que se queira marcar"),
        ));
        assert!(m.contains("kind or status"), "{name}: {m}");
    }
    assert!(refused(create(&mut s, topic("ui", "curta"))).contains("description"));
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
        let m = refused(create(&mut s, t));
        assert!(m.contains("same name"), "{name}: {m}");
    }
}

#[test]
fn close_topics_need_a_reason_for_each() {
    let mut s = seeded();
    let t = topic(
        "busca-contexto",
        "Seleção do que entra no contexto de cada mensagem",
    );
    let m = refused(create(&mut s, t.clone()));
    assert!(
        m.contains("too close") && m.contains("- busca:") && !m.contains("- hooks:"),
        "{m}"
    );

    // Named in another's description.
    let m = refused(create(
        &mut s,
        topic("mcp", "Servidor e ferramentas expostas ao agente"),
    ));
    assert!(m.contains("- hooks:") && m.contains("description"), "{m}");

    // Descriptions sharing most words.
    let m = refused(create(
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
    assert!(refused(create(&mut s, short)).contains("busca"));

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

    let m = refused(s.add_tag(id, "buscas-textuais"));
    assert!(m.contains("not a topic") && m.contains("'busca'"), "{m}");
    let m = refused(s.add_tag(id, "deploy"));
    assert!(m.contains("list_topics"), "{m}");

    assert!(
        !s.add_tag(id, "Buscas").unwrap(),
        "plural of busca: the same topic"
    );
    s.add_tag(id, "hooks").unwrap();
    s.add_tag(id, "imported").unwrap();
    create(
        &mut s,
        topic("backup", "Cópias do banco antes de migrar e diárias"),
    )
    .unwrap();
    assert!(refused(s.add_tag(id, "backup")).contains("one to 3"));
    assert!(!s.add_tag(id, "pesquisa").unwrap(), "already there");

    let found = s
        .list_items(&ItemFilter {
            tag: Some("pesquisa".into()),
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
fn aliases_must_not_be_ambiguous() {
    let mut s = seeded();
    let m = refused(s.update_topic(
        "hooks",
        TopicPatch {
            add_aliases: vec!["buscas".into()],
            ..Default::default()
        },
    ));
    assert!(m.contains("ambiguous") && m.contains("busca"), "{m}");
    assert!(
        s.update_topic(
            "hooks",
            TopicPatch {
                add_aliases: vec!["ganchos".into()],
                ..Default::default()
            },
        )
        .unwrap()
    );
    // A new description is checked like a new topic.
    let patch = TopicPatch {
        description: Some("Busca por texto: FTS5, normalização, radicais e BM25".into()),
        ..Default::default()
    };
    assert!(refused(s.update_topic("hooks", patch.clone())).contains("list_topics"));
    let m = refused(s.update_topic(
        "hooks",
        TopicPatch {
            seen_version: Some(version(&s)),
            ..patch
        },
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
        !s.add_tag(one, "indexacao").unwrap(),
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

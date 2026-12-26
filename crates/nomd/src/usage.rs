//! What the Docs page (`web/docs.rs`) and `--help` add to the binary's own
//! definitions: for every command and MCP tool, its summary in Portuguese
//! (#115) and examples of use in English and Portuguese (#116).
//!
//! The rest of each command's text (details, arguments) is read from the
//! clap definition and the tool router, in English, and is not repeated
//! here: a second copy of every help text would drift. The summary is the
//! line one scans, and the examples are what shows how a command is used.
//!
//! The tests hold this table to the binary: every visible command and tool
//! has an entry with a summary and at least one example (a command group
//! only its summary), no entry names something that does not exist, every
//! command example parses with the real clap definition, and every tool
//! example is a JSON object with the tool's required parameters and no
//! unknown one. A new command or tool without its entry fails the build's
//! tests.

/// One example: the code, and what it does in each language.
pub struct Example {
    /// A command line starting with `nomd`, or a tool's JSON arguments.
    pub code: &'static str,
    pub en: &'static str,
    pub pt: &'static str,
}

/// One command (by path, `rule add`) or tool (by name).
pub struct Entry {
    pub name: &'static str,
    /// The summary in Portuguese; the English one is the definition's.
    pub pt: &'static str,
    pub examples: &'static [Example],
}

const fn ex(code: &'static str, en: &'static str, pt: &'static str) -> Example {
    Example { code, en, pt }
}

/// The commands of the command line, by path.
pub const CLI: &[Entry] = &[
    Entry {
        name: "init",
        pt: "Cria o banco (compartilhado por todas as worktrees do repositório)",
        examples: &[
            ex(
                "nomd init --hooks",
                "Database plus the Claude Code hooks in this worktree.",
                "O banco, mais os hooks do Claude Code nesta worktree.",
            ),
            ex(
                "nomd init",
                "Only the database, for use from the CLI or the MCP server.",
                "Só o banco, para usar pela CLI ou pelo servidor MCP.",
            ),
            ex(
                "nomd init --harness codex",
                "The database, and how to register the MCP server in Codex: this nomd does not \
                 install its hooks there yet.",
                "O banco, e como registrar o servidor MCP no Codex: este nomd ainda não instala \
                 os hooks dele.",
            ),
        ],
    },
    Entry {
        name: "add",
        pt: "Cria um item",
        examples: &[
            ex(
                r#"nomd add "Retry the upload on 503" -k bug -p 1 --file src/upload.rs"#,
                "A P1 bug about a file: a message that names the file brings it.",
                "Um bug P1 sobre um arquivo: uma mensagem que cita o arquivo traz o item.",
            ),
            ex(
                r#"nomd add "Uploads go through a queue" -k decision --body "Why: ..." --tag upload"#,
                "A decision with its reason and a topic.",
                "Uma decisão com o motivo e um assunto.",
            ),
            ex(
                r#"nomd add "Weekly review of the metrics" --due 2026-12-13 --every 7"#,
                "Recurring: due on the 13th, then every 7 days once reviewed.",
                "Recorrente: vence no dia 13, depois a cada 7 dias, quando revisado.",
            ),
            ex(
                r#"nomd add "Upload fails with 503" -k note --body-file found.md"#,
                "The body from a file: a text with quotes, which Windows PowerShell 5.1 splits as an argument.",
                "O corpo de um arquivo: texto com aspas, que o Windows PowerShell 5.1 parte como argumento.",
            ),
            ex(
                r#"nomd add "Retry uploads on 503" -k bug --not-same-as 12"#,
                "The judge read it as #12; looked at, it is not the same: create it anyway.",
                "O juiz leu como o #12; conferido, não é o mesmo: cria assim mesmo.",
            ),
            ex(
                r#"nomd add "Uploads go through a queue" -k decision --objective agrees --objective-version 1a2b3c4d"#,
                "No judge runs and the project has an objective: your reading of the decision against it, and the version of the objective you read (diverges asks the owner).",
                "Sem juiz e com objetivo no projeto: sua leitura da decisão contra ele e a versão do objetivo que você leu (diverges pergunta ao dono).",
            ),
        ],
    },
    Entry {
        name: "citations",
        pt: "Os itens cujo texto cita #N sem link, cada um com o que cita: para revisar o que foi escrito antes de a criação apontar; só lista, quem liga é você",
        examples: &[
            ex(
                "nomd citations",
                "Every citation with no link, item by item.",
                "Toda citação sem link, item por item.",
            ),
            ex(
                "nomd citations 12",
                "What #12 cites with no link.",
                "O que o #12 cita sem link.",
            ),
        ],
    },
    Entry {
        name: "similar",
        pt: "Os itens vivos do mesmo tipo mais parecidos com um item ou um texto, com a chance de cada um ser a mesma coisa, e os de qualquer tipo com a chance de cada um ter a ver com ele: o que a criação confere. Com --rule, o que uma regra nova contradiz; com um id e --title ou --body, o que uma decisão editada assim contradiz",
        examples: &[
            ex(
                "nomd similar 12",
                "What is like #12: a duplicate to merge into one item.",
                "O que se parece com o #12: uma duplicata para juntar num item só.",
            ),
            ex(
                r#"nomd similar -k bug -t "Upload fails on 503""#,
                "Before recording: is it already there?",
                "Antes de registrar: já existe?",
            ),
            ex(
                r#"nomd similar --rule "Never retry an upload""#,
                "Before adding a rule: the decisions and rules it goes against.",
                "Antes de criar uma regra: as decisões e regras que ela contraria.",
            ),
        ],
    },
    Entry {
        name: "ls",
        pt: "Lista itens (padrão: não fechados, não arquivados)",
        examples: &[
            ex(
                "nomd ls -k decision",
                "The open decisions.",
                "As decisões em aberto.",
            ),
            ex(
                "nomd ls -s blocked --tag upload",
                "What waits on something outside, about one topic.",
                "O que espera algo de fora, num assunto.",
            ),
            ex(
                "nomd ls -s awaiting_owner",
                "What waits on the owner's answer.",
                "O que espera a resposta do dono.",
            ),
        ],
    },
    Entry {
        name: "todo",
        pt: "A lista A Fazer: o que dá para começar agora (aberto, sem bloqueador aberto, sem filho aberto)",
        examples: &[
            ex(
                "nomd todo",
                "What is in progress, in review, waiting on the owner and on something outside; then the to-do list, most urgent first (at the same priority bugs, then debts, then tasks), then oldest; a last line lists what waits on another item.",
                "O que está em andamento, em revisão, esperando o dono e algo de fora; depois a lista A Fazer, mais urgente primeiro (na mesma prioridade, bugs, depois dívidas, depois tasks), depois mais antigo; uma última linha lista o que espera outro item.",
            ),
            ex(
                "nomd todo 3",
                "Only the next 3, and how many more there are (also -l 3).",
                "Só as 3 próximas, e quantas mais há (também -l 3).",
            ),
            ex(
                "nomd todo 3 --tag contexto",
                "The next 3 about one topic.",
                "As 3 próximas de um assunto.",
            ),
            ex(
                "nomd todo --all-topics",
                "Everything, past this worktree's focus.",
                "Tudo, além do foco desta worktree.",
            ),
        ],
    },
    Entry {
        name: "focus",
        pt: "O foco desta worktree: os assuntos que o todo e o início da sessão listam",
        examples: &[
            ex(
                "nomd focus contexto busca",
                "This worktree works on these topics: todo lists only their items.",
                "Esta worktree trabalha nesses assuntos: o todo lista só os itens deles.",
            ),
            ex("nomd focus", "Shows the focus.", "Mostra o foco."),
            ex(
                "nomd focus --clear",
                "Every topic again.",
                "Todos os assuntos de novo.",
            ),
        ],
    },
    Entry {
        name: "watch",
        pt: "Espera o trabalho de outra conversa: imprime como um item terminou quando ele fecha, ou uma linha por item que entra num assunto",
        examples: &[
            ex(
                "nomd watch --item 12",
                "Ends when #12 is done or discarded, with its conclusion: in Claude Code, run it with Bash in the background.",
                "Termina quando o #12 é concluído ou descartado, com a conclusão: no Claude Code, rode pelo Bash em segundo plano.",
            ),
            ex(
                "nomd watch --topic upload",
                "A line per item that enters the topic, until it is stopped: in Claude Code, the Monitor tool.",
                "Uma linha por item que entra no assunto, até ser parado: no Claude Code, a ferramenta Monitor.",
            ),
            ex(
                "nomd watch --topic upload --since 5123",
                "Goes on from the event the last line ended with: nothing is lost in between.",
                "Continua do evento com que a última linha terminou: nada se perde no intervalo.",
            ),
        ],
    },
    Entry {
        name: "show",
        pt: "Mostra um item com links, referências, assuntos e datas",
        examples: &[
            ex(
                "nomd show 12",
                "The whole item without its history (in a session that already got it, what changed).",
                "O item inteiro, sem o histórico (numa sessão que já o recebeu, o que mudou).",
            ),
            ex(
                "nomd show 12 --history",
                "With every change: when, branch, session, before and after (long values cut).",
                "Com cada mudança: quando, branch, sessão, antes e depois (valores longos cortados).",
            ),
            ex(
                "nomd show 12 --full-history",
                "The history with long values (an edited body) whole.",
                "O histórico com os valores longos (um corpo editado) inteiros.",
            ),
            ex(
                "nomd show 12 --full",
                "Whole again, though this session already got it since its last compaction.",
                "Inteiro de novo, mesmo que esta sessão já o tenha recebido desde a última compactação.",
            ),
        ],
    },
    Entry {
        name: "update",
        pt: "Muda um item, o que a ferramenta update_item faz: título, corpo, tipo, prioridade, pai, prazo, assuntos e arquivos, numa escrita só",
        examples: &[
            ex(
                r#"nomd update 12 --append --body "Also fails on 502.""#,
                "Complements #12: the text goes at the end of its body, after a blank line.",
                "Complementa o #12: o texto vai no fim do corpo, depois de uma linha em branco.",
            ),
            ex(
                "nomd update 12 --append --body-file found.md",
                "The same, with the text in a file: a text with quotes, which Windows PowerShell 5.1 splits as an argument.",
                "O mesmo, com o texto num arquivo: texto com aspas, que o Windows PowerShell 5.1 parte como argumento.",
            ),
            ex(
                "nomd update 7 --kind bug --add-tag net",
                "Another kind and a topic, in one write.",
                "Outro tipo e um assunto, numa escrita só.",
            ),
            ex(
                r#"nomd update 12 -t "Retry the upload on 502 and 503" -p 1"#,
                "A new title and priority.",
                "Novo título e nova prioridade.",
            ),
            ex(
                "nomd update 2 --reviewed --append --body-file review.md",
                "A recurring item reviewed, with what the review found, in the same write.",
                "Um item recorrente revisado, com o que a revisão achou, na mesma escrita.",
            ),
            ex(
                "nomd update 9 --kind decision --objective agrees --objective-version 1a2b3c4d --item-version 5e6f7a8b",
                "A note made a decision is checked against the objective as a new one is: with no judge, your reading of it, the version of the objective you read and that of the note's text (the refusal shows both; diverges asks the owner).",
                "Uma nota que vira decisão é conferida contra o objetivo como uma nova: sem juiz, sua leitura dela, a versão do objetivo que você leu e a do texto da nota (a recusa mostra as duas; diverges pergunta ao dono).",
            ),
        ],
    },
    Entry {
        name: "tag",
        pt: "Põe ou tira assuntos de um item",
        examples: &[ex(
            "nomd tag 3 --add busca --remove decisao",
            "Retags item 3.",
            "Troca os assuntos do item 3.",
        )],
    },
    Entry {
        name: "file",
        pt: "Põe ou tira referências de arquivo de um item",
        examples: &[ex(
            "nomd file 3 --add src/retry.rs --remove docs/DESIGN.md",
            "Item 3 is about src/retry.rs, no longer about docs/DESIGN.md.",
            "O item 3 passa a ser sobre src/retry.rs, e não mais sobre docs/DESIGN.md.",
        )],
    },
    Entry {
        name: "due",
        pt: "Define, muda ou tira o prazo de um item, ou marca um recorrente como revisado",
        examples: &[
            ex(
                "nomd due 12 2026-12-20",
                "Due on 20 December: the start of a session warns 3 days before.",
                "Vence em 20 de dezembro: o início da sessão avisa 3 dias antes.",
            ),
            ex(
                "nomd due 2 --reviewed",
                "A recurring item was reviewed: its due date moves on by its period.",
                "Um item recorrente foi revisado: o prazo avança pelo período.",
            ),
            ex("nomd due 12 --clear", "No due date any more.", "Sem prazo."),
        ],
    },
    Entry {
        name: "status",
        pt: "Muda o status de um item",
        examples: &[
            ex(
                "nomd status 12 in_progress",
                "Start on item 12.",
                "Começa o item 12.",
            ),
            ex(
                r#"nomd status 12 blocked --reason "the vendor's API key""#,
                "Waiting on something outside the tracker: the reason is required.",
                "Esperando algo de fora: o motivo é obrigatório.",
            ),
            ex(
                r#"nomd status 12 done --summary "Fixed the parser (abc1234, src/parse.rs)" --note 30"#,
                "Done, saying what was done and the note recorded from it (#30): required on a task, bug or debt.",
                "Pronto, dizendo o que foi feito e a nota tirada dele (#30): obrigatório em task, bug ou dívida.",
            ),
            ex(
                r#"nomd status 13 done --summary "Renamed the flag (def5678)" --no-notes "a rename, nothing found""#,
                "Done with nothing to keep: say why.",
                "Pronto sem nada a guardar: diga por quê.",
            ),
            ex(
                r#"nomd status 12 review --summary "Parser rewritten (abc1234)" --note 30"#,
                "Done, for another conversation to approve: what done takes (required where review is on).",
                "Pronto, para outra conversa aprovar: o mesmo que o done pede (obrigatório onde a revisão está ligada).",
            ),
            ex(
                r#"nomd status 12 done --summary "Read the diff, ran the tests""#,
                "Approves work in review: what the review checked.",
                "Aprova o trabalho em revisão: o que a revisão conferiu.",
            ),
            ex(
                r#"nomd status 12 in_progress --reason "no test for empty input""#,
                "Returns work from review, with what is missing, from which Jev picks the priority of what is left (kept when no judge runs): in progress to the main conversation that submitted it, while that one is open and the work waits on no other item; otherwise (a subagent's work, a conversation that is over, work that waits on another item) it is left open: in the to-do list, except where a worktree's focus has none of its topics (todo and start without an id there leave it out; the reply says which), or out of it while any task, bug or debt, neither done nor discarded, blocks it or is under it.",
                "Devolve da revisão, com o que falta, de onde o Jev escolhe a prioridade do que sobrou (mantida quando nenhum juiz roda): em andamento para a conversa principal que enviou, enquanto ela está aberta e o trabalho não depende de outro item; senão (trabalho de subagente, conversa que acabou, trabalho que depende de outro item) fica aberto: na lista A Fazer, menos onde o foco de uma worktree não tem nenhum dos tópicos dele (o todo e o start sem id ali o deixam de fora; a resposta diz qual), ou fora dela enquanto uma task, bug ou debt, nem pronta nem descartada, o bloqueia ou está sob ele.",
            ),
            ex(
                r#"nomd status 12 open --reason "no test for empty input" --priority 3"#,
                "Returns it with your priority of what is left instead of Jev's: the urgent part is often what was fixed. Recorded in the history with the return, and who decided it.",
                "Devolve com a sua prioridade do que sobrou no lugar da do Jev: a parte urgente costuma ser a que foi corrigida. Fica no histórico com a devolução, e quem decidiu.",
            ),
            ex(
                r#"nomd status 12 awaiting_owner --reason "Which storage?" --choice "SQLite: one file" --choice "Postgres: a server""#,
                "Waits on the owner's choice: the question and the alternatives (nomd answer, the web page or the chat records it).",
                "Espera a escolha do dono: a pergunta e as alternativas (nomd answer, a página web ou o chat registram).",
            ),
            ex(
                r#"nomd status 12 awaiting_owner --reason "Publish now?" --choice "publish: today" --choice "wait: not for now" --wait b"#,
                "An alternative that only defers it (--wait): picked, the item is blocked, out of the to-do list.",
                "Uma alternativa que só adia (--wait): escolhida, o item fica bloqueado, fora da lista A Fazer.",
            ),
        ],
    },
    Entry {
        name: "start",
        pt: "Começa o trabalho: o item dado ou o próximo da lista A Fazer, com claim e in_progress",
        examples: &[
            ex(
                "nomd start",
                "The next to-do item no other session holds.",
                "O próximo item da lista A Fazer que nenhuma outra sessão segura.",
            ),
            ex("nomd start 12", "Item 12.", "O item 12."),
            ex(
                "nomd start --tag contexto",
                "The next to-do item about one topic (a name or an alias), whatever this worktree's focus.",
                "O próximo item da lista A Fazer de um assunto (nome ou apelido), qualquer que seja o foco desta worktree.",
            ),
            ex(
                "nomd start --all-topics",
                "The next to-do item, past this worktree's focus.",
                "O próximo item da lista A Fazer, além do foco desta worktree.",
            ),
            ex(
                "nomd start --review",
                "Takes work in review that this conversation did not submit, to review it.",
                "Pega trabalho em revisão que esta conversa não enviou, para revisar.",
            ),
            ex(
                "nomd start --review --tag contexto",
                "The same, only work in review about one topic.",
                "O mesmo, só trabalho em revisão de um assunto.",
            ),
        ],
    },
    Entry {
        name: "answer",
        pt: "A resposta do dono a um item que espera por ele: a alternativa escolhida ou outra coisa; ou a liberação de um que ele mandou esperar (--release); sem resposta, mostra o que espera o dono",
        examples: &[
            ex(
                "nomd answer",
                "Every item waiting on the owner, with its question and alternatives.",
                "Todo item que espera o dono, com a pergunta e as alternativas.",
            ),
            ex(
                r#"nomd answer 12 b --text "keep it simple""#,
                "Picks b, with a word more: the item goes back to the to-do list.",
                "Escolhe a b, com uma palavra a mais: o item volta para a lista A Fazer.",
            ),
            ex(
                r#"nomd answer 12 --text "neither: use a file""#,
                "Something else: the proposal is made again with it.",
                "Outra coisa: a proposta é refeita com ela.",
            ),
            ex(
                r#"nomd answer 12 --release --text "the licenses are in""#,
                "The go-ahead on an item the owner told to wait: it goes back to the to-do list.",
                "A liberação de um item que o dono mandou esperar: ele volta para a lista A Fazer.",
            ),
        ],
    },
    Entry {
        name: "review",
        pt: "Revisão antes de done: os tipos que precisam dela neste projeto e o que está em revisão",
        examples: &[ex(
            "nomd review",
            "Shows whether review is required, and for which kinds.",
            "Mostra se a revisão é obrigatória, e para quais tipos.",
        )],
    },
    Entry {
        name: "review on",
        pt: "Exige revisão antes de done (padrão: task, bug e dívida)",
        examples: &[
            ex(
                "nomd review on",
                "Tasks, bugs and debts are done only out of review.",
                "Tasks, bugs e dívidas só ficam prontos saindo da revisão.",
            ),
            ex(
                "nomd review on task bug",
                "Only tasks and bugs.",
                "Só tasks e bugs.",
            ),
        ],
    },
    Entry {
        name: "review off",
        pt: "Deixa de exigir revisão: o trabalho fica pronto saindo de em andamento",
        examples: &[ex(
            "nomd review off",
            "Done from in progress again.",
            "Pronto saindo de em andamento de novo.",
        )],
    },
    Entry {
        name: "link",
        pt: "Liga dois itens",
        examples: &[
            ex(
                "nomd link 3 blocks 5",
                "5 leaves the to-do list until 3 is done.",
                "O 5 sai da lista A Fazer até o 3 terminar.",
            ),
            ex(
                "nomd link 7 related 2",
                "A related item: claiming one lists the other's decisions and notes.",
                "Um item relacionado: o claim de um lista as decisões e notas do outro.",
            ),
        ],
    },
    Entry {
        name: "unlink",
        pt: "Remove um link",
        examples: &[ex(
            "nomd unlink 3 blocks 5",
            "5 no longer waits on 3.",
            "O 5 deixa de esperar o 3.",
        )],
    },
    Entry {
        name: "reindex",
        pt: "Reconstrói o índice de busca (normalmente é automático)",
        examples: &[ex(
            "nomd reindex",
            "After editing the database by hand in another SQLite tool.",
            "Depois de editar o banco à mão em outra ferramenta SQLite.",
        )],
    },
    Entry {
        name: "search",
        pt: "Busca de texto nos títulos, corpos e resumos de fechamento",
        examples: &[
            ex(
                "nomd search upload retries",
                "Any of the words; accents and plurals don't matter; closed items come too.",
                "Qualquer das palavras; acentos e plurais não importam; itens fechados também vêm.",
            ),
            ex(
                r#"nomd search "relevance judge" --tag contexto -l 5"#,
                "A phrase, in order, within one topic: one argument with spaces, in any shell.",
                "Uma frase, na ordem, dentro de um assunto: um argumento com espaço, em qualquer shell.",
            ),
        ],
    },
    Entry {
        name: "md",
        pt: "Os arquivos markdown do projeto: inventário, arquivo fora do caminho do agente e conversão para o banco pelo agente",
        examples: &[],
    },
    Entry {
        name: "md scan",
        pt: "Inventário dos markdown da worktree (simulação por padrão)",
        examples: &[
            ex(
                "nomd md scan",
                "Every .md git knows, with its checksum and what would happen to it.",
                "Todo .md que o git conhece, com o checksum e o que aconteceria com ele.",
            ),
            ex(
                r#"nomd md scan --apply --exclude "docs/**""#,
                "Move the rest into the archive; the next session converts it.",
                "Move o resto para o arquivo; a próxima sessão o converte.",
            ),
        ],
    },
    Entry {
        name: "md ls",
        pt: "Os arquivos arquivados, na ordem da conversão: categoria, partes lidas, no que cada um virou",
        examples: &[ex(
            "nomd md ls",
            "How the conversion goes, and what comes next.",
            "Como vai a conversão, e o que vem a seguir.",
        )],
    },
    Entry {
        name: "md read",
        pt: "Mostra a parte N de um arquivo arquivado (conta como lida); recusada fora da ordem da conversão, com o --skim livre",
        examples: &[
            ex(
                "nomd md read 3 --part 2",
                "The second part of md #3.",
                "A segunda parte do md #3.",
            ),
            ex(
                "nomd md read 5 --skim",
                "Only its outline and opening, to classify it; not counted as read.",
                "Só o sumário e o começo, para classificá-lo; não conta como lido.",
            ),
        ],
    },
    Entry {
        name: "md classify",
        pt: "Registra o assunto principal e um resumo de um arquivo arquivado; a categoria define a ordem da conversão",
        examples: &[ex(
            r#"nomd md classify 5 decisions --summary "why the queue is in SQLite""#,
            "Its category: rules, decisions, todo or other.",
            "A categoria: rules, decisions, todo ou other.",
        )],
    },
    Entry {
        name: "md done",
        pt: "Fecha um arquivo arquivado como convertido, dizendo no que virou",
        examples: &[ex(
            r#"nomd md done 3 --note "rules R6-R9 and the brief""#,
            "Converted; refused while a part is unread (--force).",
            "Convertido; recusado enquanto houver parte não lida (--force).",
        )],
    },
    Entry {
        name: "md restore",
        pt: "Devolve um arquivo arquivado ao lugar, quando o usuário quer",
        examples: &[ex(
            "nomd md restore 4",
            "Back where it was, with the note of what it became; later scans keep it.",
            "De volta ao lugar, com a nota do que virou; as varreduras seguintes o mantêm.",
        )],
    },
    Entry {
        name: "round",
        pt: "Rodadas de revisão por agentes: o que os revisores acham fica na rodada, fora dos \
             itens, e só os achados confirmados viram itens, na promoção",
        examples: &[],
    },
    Entry {
        name: "round open",
        pt: "Abre uma rodada de revisão para o trabalho de que ela faz parte (a task da revisão)",
        examples: &[ex(
            "nomd round open --for 112",
            "A round for task #112; its title is the task's.",
            "Uma rodada para a task #112; o título é o da task.",
        )],
    },
    Entry {
        name: "round ls",
        pt: "As rodadas; com uma rodada, os candidatos dela, um por linha",
        examples: &[
            ex(
                "nomd round ls",
                "Every round, with how many candidates are left to check.",
                "Todas as rodadas, com quantos candidatos faltam conferir.",
            ),
            ex(
                "nomd round ls 3 --verdict pending",
                "The candidates of round 3 with no verdict yet.",
                "Os candidatos da rodada 3 ainda sem veredito.",
            ),
        ],
    },
    Entry {
        name: "round add",
        pt: "Acrescenta candidatos (achados ou pistas) a uma rodada, em JSON: um objeto ou uma \
             lista, todos ou nenhum",
        examples: &[
            ex(
                "nomd round add 3 --as finder-2",
                "The JSON from the standard input: {\"title\": ..., \"severity\": \"high\", \
                 \"files\": [...]}.",
                "O JSON pela entrada padrão: {\"title\": ..., \"severity\": \"high\", \
                 \"files\": [...]}.",
            ),
            ex(
                "nomd round add 3 --input found.json",
                "From a file, UTF-8 or UTF-16 (what Windows PowerShell 5.1 writes).",
                "De um arquivo, UTF-8 ou UTF-16 (o que o Windows PowerShell 5.1 grava).",
            ),
        ],
    },
    Entry {
        name: "round show",
        pt: "Um candidato inteiro: o texto, o que ele cita e o veredito",
        examples: &[ex(
            "nomd round show C12",
            "Candidate 12, whole.",
            "O candidato 12, inteiro.",
        )],
    },
    Entry {
        name: "round batch",
        pt: "Agrupa em lotes os candidatos sem veredito e sem lote, cada lote para um revisor",
        examples: &[ex(
            "nomd round batch 3 --size 10",
            "Batches of up to 10, a unit's candidates together.",
            "Lotes de até 10, os candidatos de uma unidade juntos.",
        )],
    },
    Entry {
        name: "round next",
        pt: "Reserva um lote para conferir: o que o revisor já tem com candidatos sem veredito, \
             ou o primeiro livre",
        examples: &[
            ex(
                "nomd round next 3 --as checker-1",
                "A batch for checker-1; after a cut, the same name takes it back.",
                "Um lote para o checker-1; depois de um corte, o mesmo nome o pega de volta.",
            ),
            ex(
                "nomd round next 3 --as checker-4 --batch B2",
                "Batch 2, taken over from whoever held it.",
                "O lote 2, tomado de quem o tinha.",
            ),
        ],
    },
    Entry {
        name: "round verdict",
        pt: "Grava o veredito de um candidato: confirmed, refuted, uncertain ou duplicate",
        examples: &[
            ex(
                "nomd round verdict C12 confirmed --note \"reproduced with an empty file\" --as checker-1",
                "Confirmed, with what the check found.",
                "Confirmado, com o que a conferência achou.",
            ),
            ex(
                "nomd round verdict C14 duplicate --of C9",
                "The same finding as candidate 9: only that one is promoted.",
                "O mesmo achado do candidato 9: só aquele é promovido.",
            ),
            ex(
                "nomd round verdict C15 duplicate --item 210",
                "Already recorded as #210: not promoted.",
                "Já registrado como #210: não é promovido.",
            ),
        ],
    },
    Entry {
        name: "round similar",
        pt: "Os candidatos da mesma rodada mais próximos em palavras deste",
        examples: &[ex(
            "nomd round similar C12",
            "Is it the same finding as another of the round?",
            "É o mesmo achado que outro da rodada?",
        )],
    },
    Entry {
        name: "round status",
        pt: "Onde a rodada está: candidatos por veredito, o que foi promovido, os lotes e quem os \
             tem",
        examples: &[ex(
            "nomd round status 3",
            "Where round 3 stands, to pick it up after a cut.",
            "Onde a rodada 3 está, para retomá-la depois de um corte.",
        )],
    },
    Entry {
        name: "round promote",
        pt: "Faz itens dos candidatos confirmados ainda não promovidos; rodar de novo não duplica",
        examples: &[
            ex(
                "nomd round promote 3 --dry-run",
                "What each would become, what its creation would refuse and the candidates close \
                 to it; nothing written, no judge asked.",
                "O que cada um viraria, o que a criação recusaria e os candidatos próximos; nada \
                 gravado, nenhum juiz consultado.",
            ),
            ex(
                "nomd round promote 3",
                "The items made, each checked by the judge against what was already recorded.",
                "Os itens criados, cada um conferido pelo juiz contra o que já estava registrado.",
            ),
        ],
    },
    Entry {
        name: "round summary",
        pt: "O texto de uma nota que resume a rodada, para registrar como nota",
        examples: &[ex(
            "nomd round summary 3",
            "Verdicts, items made by severity, what stayed uncertain.",
            "Vereditos, itens criados por gravidade, o que ficou incerto.",
        )],
    },
    Entry {
        name: "round close",
        pt: "Fecha a rodada: nada mais é gravado nela, e ela fica guardada",
        examples: &[ex(
            "nomd round close 3",
            "Refused while confirmed candidates wait to be promoted (unless --force).",
            "Recusado enquanto houver confirmados esperando a promoção (a não ser com --force).",
        )],
    },
    Entry {
        name: "rule",
        pt: "Regras para o agente (o que o CLAUDE.md guardava)",
        examples: &[],
    },
    Entry {
        name: "rule add",
        pt: "Cria uma regra",
        examples: &[
            ex(
                r#"nomd rule add "Run cargo test before every commit" --always"#,
                "Goes into the start of every session.",
                "Entra no início de toda sessão.",
            ),
            ex(
                r#"nomd rule add "Parsers never panic" -s "src/parser/**""#,
                "Comes when a message or the diff touches those paths.",
                "Vem quando uma mensagem ou o diff toca esses caminhos.",
            ),
            ex(
                r#"nomd rule add "Release notes by hand" --when release --when-cmd "git tag*""#,
                "Comes when the message says release, and before a git tag runs.",
                "Vem quando a mensagem fala em release, e antes de um git tag rodar.",
            ),
        ],
    },
    Entry {
        name: "rule edit",
        pt: "Muda uma regra: o texto, o escopo ou se entra em toda sessão. O que não for dado fica como está",
        examples: &[
            ex(
                r#"nomd rule edit 4 "Run cargo test and clippy before every commit""#,
                "R4 has the new text; its scope and triggers stay.",
                "A R4 fica com o texto novo; o escopo e os gatilhos continuam.",
            ),
            ex(
                "nomd rule edit 4 --always false",
                "R4 no longer goes into the start of every session.",
                "A R4 deixa de entrar no início de toda sessão.",
            ),
        ],
    },
    Entry {
        name: "rule when",
        pt: "Troca o que traz uma regra na hora certa: palavras da mensagem do dono e padrões de comandos do shell. Sem nenhum, a regra vem só pela busca",
        examples: &[
            ex(
                r#"nomd rule when 11 --word release --word "nova versão" --cmd "gh release*""#,
                "R11 comes with those words, and before gh release runs.",
                "A R11 vem com essas palavras, e antes de um gh release rodar.",
            ),
            ex(
                "nomd rule when 11",
                "No triggers: R11 comes by search only.",
                "Sem gatilhos: a R11 vem só pela busca.",
            ),
        ],
    },
    Entry {
        name: "rule ls",
        pt: "Lista as regras",
        examples: &[ex(
            "nomd rule ls --all",
            "Deactivated ones included.",
            "Com as desativadas.",
        )],
    },
    Entry {
        name: "rule off",
        pt: "Desativa uma regra (regras nunca são apagadas)",
        examples: &[ex("nomd rule off 4", "Rule R4 stops.", "A regra R4 para.")],
    },
    Entry {
        name: "rule on",
        pt: "Reativa uma regra",
        examples: &[ex(
            "nomd rule on 4",
            "Rule R4 is back.",
            "A regra R4 volta.",
        )],
    },
    Entry {
        name: "topic",
        pt: "Os assuntos do projeto: os valores que as tags dos itens assumem",
        examples: &[],
    },
    Entry {
        name: "topic ls",
        pt: "Lista os assuntos com descrição, sinônimos, contagem de itens e a versão que o `add` pede",
        examples: &[ex(
            "nomd topic ls",
            "Read it before adding one: `add` asks for the version it prints.",
            "Leia antes de criar um: o `add` pede a versão que ela mostra.",
        )],
    },
    Entry {
        name: "topic add",
        pt: "Registra um assunto (recusado se for igual ou próximo de um existente)",
        examples: &[ex(
            r#"nomd topic add upload "Sending files: uploads, retries, multipart" --alias envio --seen 7"#,
            "A new topic, after reading version 7 of the list.",
            "Um assunto novo, depois de ler a versão 7 da lista.",
        )],
    },
    Entry {
        name: "topic update",
        pt: "Muda a descrição ou os sinônimos de um assunto",
        examples: &[ex(
            "nomd topic update upload --alias uploads --seen 8",
            "One more alias.",
            "Mais um sinônimo.",
        )],
    },
    Entry {
        name: "topic merge",
        pt: "Junta `from` em `into`: os itens passam, o nome vira sinônimo",
        examples: &[ex(
            "nomd topic merge envio upload",
            "Items tagged envio move to upload.",
            "Os itens com envio passam para upload.",
        )],
    },
    Entry {
        name: "handoff",
        pt: "Mostra os handoffs pendentes; com --summary e --next, grava o desta sessão (o que a ferramenta MCP record_session faz), que assume os que ela recebeu",
        examples: &[
            ex(
                "nomd handoff",
                "Where the sessions stopped.",
                "Onde as sessões pararam.",
            ),
            ex(
                r#"nomd handoff --summary "Fixed #12; #14 half done" --next "Finish #14: the retry test""#,
                "Records this session's handoff before /clear.",
                "Grava o handoff desta sessão antes do /clear.",
            ),
            ex(
                "nomd handoff --close 20",
                "Session 20's next step was done or dropped.",
                "O próximo passo da sessão 20 foi feito ou abandonado.",
            ),
        ],
    },
    Entry {
        name: "brief",
        pt: "Mostra o resumo do projeto (lido no início de toda sessão) ou o substitui",
        examples: &[
            ex("nomd brief", "Show it.", "Mostra o resumo."),
            ex(
                "nomd brief --file brief.txt",
                "Replace it with a file's text.",
                "Troca pelo texto de um arquivo.",
            ),
        ],
    },
    Entry {
        name: "objective",
        pt: "Mostra o objetivo do projeto (aonde ele quer chegar, a missão: lido abaixo do brief \
             no início de toda sessão), com a versão dele, ou o substitui. Uma decisão nova que \
             diverge dele vai para o dono como pergunta",
        examples: &[
            ex(
                "nomd objective",
                "Show it, with its version.",
                "Mostra o objetivo, com a versão.",
            ),
            ex(
                r#"nomd objective --set "A memory for coding agents that any harness can use, local and private""#,
                "Set it, in the owner's words.",
                "Define o objetivo, nas palavras do dono.",
            ),
        ],
    },
    Entry {
        name: "mcp",
        pt: "Roda o servidor MCP no stdio (para `claude mcp add nomd -- nomd mcp`)",
        examples: &[
            ex(
                "nomd mcp",
                "Started by Claude Code after `claude mcp add nomd -- nomd mcp`.",
                "Iniciado pelo Claude Code depois de `claude mcp add nomd -- nomd mcp`.",
            ),
            ex(
                "nomd mcp --harness codex",
                "Started by Codex: the whole guide in its instructions, since no nomd hook of \
                 Codex's brings it.",
                "Iniciado pelo Codex: o guia inteiro nas instruções, já que nenhum hook do nomd \
                 no Codex o traz.",
            ),
        ],
    },
    Entry {
        name: "context",
        pt: "Mostra o contexto que os hooks injetariam (nada é gravado)",
        examples: &[
            ex(
                "nomd context",
                "What the start of a session gets.",
                "O que o início de uma sessão recebe.",
            ),
            ex(
                r#"nomd context --prompt "fix the upload retry" --judge compare"#,
                "What a message would bring, and what Jev and Haiku each keep.",
                "O que uma mensagem traria, e o que o Jev e o Haiku mantêm.",
            ),
            ex(
                "nomd context --claim 12",
                "The decisions and notes claiming #12 would list.",
                "As decisões e notas que o claim do #12 listaria.",
            ),
        ],
    },
    Entry {
        name: "eval",
        pt: "Mede se a seleção de contexto traz o que importa, num projeto sintético com gabarito",
        examples: &[
            ex(
                "nomd eval",
                "Recall, precision and tokens per tool, with no judge and with Jev's recorded answers, and the verdict.",
                "Acerto, precisão e tokens por ferramenta, sem juiz e com as respostas gravadas do Jev, e o veredito.",
            ),
            ex(
                "nomd eval --judge jev --record crates/nomd/eval/jev.json",
                "Asks Jev over the network and records its answers, to replay them without it.",
                "Pergunta ao Jev pela rede e grava as respostas, para repeti-las sem ele.",
            ),
            ex(
                "nomd eval --out eval.db",
                "Writes the synthetic project's database to eval.db, for the other commands to read (NOMD_DB=eval.db).",
                "Grava o banco do projeto sintético em eval.db, para os outros comandos lerem (NOMD_DB=eval.db).",
            ),
        ],
    },
    Entry {
        name: "calibrate",
        pt: "Mede a estimativa de tokens contra a contagem do próprio Claude (comando de desenvolvimento)",
        examples: &[
            ex(
                "nomd calibrate",
                "What it would count, by kind of text; nothing is sent.",
                "O que ele contaria, por tipo de texto; nada é enviado.",
            ),
            ex(
                "nomd calibrate --send --model claude-opus-5-6 --file README.md",
                "Counts the samples and the README with Anthropic's API (key in ANTHROPIC_API_KEY): the error by kind, and the ratio to write in the code.",
                "Conta as amostras e o README com a API da Anthropic (chave em ANTHROPIC_API_KEY): o erro por tipo e a razão para escrever no código.",
            ),
        ],
    },
    Entry {
        name: "release",
        pt: "Solta o claim de um item (de quem quer que seja)",
        examples: &[ex(
            "nomd release 12",
            "A session died holding #12.",
            "Uma sessão morreu segurando o #12.",
        )],
    },
    Entry {
        name: "attach",
        pt: "Anexa uma imagem (PNG, JPEG, GIF, WebP) a um item: copiada para files/ ao lado do banco. Cite no corpo como ![alt](nome); o `nomd web` mostra",
        examples: &[ex(
            "nomd attach 12 screen.png",
            "The page shows it; the agent's context carries only the text.",
            "A página mostra; o contexto do agente leva só o texto.",
        )],
    },
    Entry {
        name: "verify",
        pt: "Confere integridade, invariantes e branches a resolver",
        examples: &[
            ex(
                "nomd verify",
                "Everything, reporting only.",
                "Tudo, só relatando.",
            ),
            ex(
                "nomd verify --fix",
                "With the safe repairs.",
                "Com os reparos seguros.",
            ),
        ],
    },
    Entry {
        name: "branch",
        pt: "Branches com escritas pendentes: listar, marcar como merged, descartar; a base",
        examples: &[],
    },
    Entry {
        name: "branch ls",
        pt: "As branches que o banco conhece e o que o repositório diz delas",
        examples: &[ex(
            "nomd branch ls",
            "Each with its writes, and whether git says merged or gone.",
            "Cada uma com suas escritas, e se o git diz merged ou sumida.",
        )],
    },
    Entry {
        name: "branch merged",
        pt: "A branch foi incorporada: suas escritas ficam definitivas",
        examples: &[ex(
            "nomd branch merged feat-x",
            "After a squash merge git cannot see.",
            "Depois de um squash merge que o git não enxerga.",
        )],
    },
    Entry {
        name: "branch discard",
        pt: "Desfaz o trabalho da branch (mostra o plano; --yes aplica)",
        examples: &[
            ex(
                "nomd branch discard feat-x",
                "Dry run: what would be reverted, kept, or conflicts.",
                "Simulação: o que seria desfeito, mantido ou conflita.",
            ),
            ex("nomd branch discard feat-x --yes", "Do it.", "Aplica."),
        ],
    },
    Entry {
        name: "branch base",
        pt: "Mostra a branch base, cujas escritas são definitivas, ou a troca",
        examples: &[
            ex(
                "nomd branch base",
                "Which branch is the base.",
                "Qual branch é a base.",
            ),
            ex(
                "nomd branch base main",
                "The base was master and is gone with no rename to follow: main is the base now.",
                "A base era master e sumiu sem rename a seguir: main passa a ser a base.",
            ),
        ],
    },
    Entry {
        name: "backup",
        pt: "Cópia consistente do banco em backups/, ao lado dele",
        examples: &[
            ex("nomd backup", "A manual backup.", "Um backup manual."),
            ex(
                "nomd backup --list",
                "The ones there are.",
                "Os que existem.",
            ),
        ],
    },
    Entry {
        name: "export",
        pt: "O banco inteiro como texto determinístico (para ler e comparar)",
        examples: &[ex(
            "nomd export -o nomd.txt",
            "Diff two of them to see what changed.",
            "Compare dois para ver o que mudou.",
        )],
    },
    Entry {
        name: "import-md",
        pt: "Importa arquivos no estilo TODO/HANDOFF/NOTES/CLAUDE.md (simulação por padrão)",
        examples: &[
            ex(
                "nomd import-md .",
                "What the project's markdown files would become.",
                "No que os arquivos markdown do projeto virariam.",
            ),
            ex(
                "nomd import-md TODO.md CLAUDE.md --apply",
                "Import them (the files are never changed).",
                "Importa (os arquivos nunca são alterados).",
            ),
        ],
    },
    Entry {
        name: "stats",
        pt: "Métricas de contexto por sessão: tokens injetados, acertos, ruído, faltas",
        examples: &[
            ex(
                "nomd stats -l 5",
                "The last 5 sessions.",
                "As últimas 5 sessões.",
            ),
            ex(
                "nomd stats --baseline CLAUDE.md TODO.md",
                "Against what those files cost every session.",
                "Contra o que esses arquivos custavam a cada sessão.",
            ),
        ],
    },
    Entry {
        name: "web",
        pt: "Página web local sobre o banco (regras, handoff, A Fazer, itens com filtros, assuntos), em 127.0.0.1: só leitura, menos as respostas do dono em Esperando você",
        examples: &[ex(
            "nomd web --port 7701",
            "Open http://127.0.0.1:7701/ (in Portuguese under /pt/).",
            "Abra http://127.0.0.1:7701/pt/ (em inglês sem o /pt/).",
        )],
    },
];

/// The MCP tools, by name; `code` is the arguments, in JSON.
pub const MCP: &[Entry] = &[
    Entry {
        name: "create_item",
        pt: "Cria um item: task, debt (dívida técnica), decision, note ou bug; recusa o que um juiz lê como já registrado",
        examples: &[
            ex(
                r#"{"title": "Retry the upload on 503", "kind": "bug", "priority": 1, "files": ["src/upload.rs"], "tags": ["upload"]}"#,
                "A P1 bug about a file, with a topic.",
                "Um bug P1 sobre um arquivo, com um assunto.",
            ),
            ex(
                r#"{"title": "Retry uploads on 503", "kind": "bug", "not_same_as": [12]}"#,
                "Refused as the same as #12; looked at, it is not: create it anyway.",
                "Recusado como o mesmo que o #12; conferido, não é: cria assim mesmo.",
            ),
            ex(
                r#"{"title": "Only Claude Code is supported", "kind": "decision", "objective": "diverges", "objective_version": "1a2b3c4d"}"#,
                "No judge runs and the project has an objective: your reading of the decision against it, and the version of the objective you read. diverges records it with a question to the owner.",
                "Sem juiz e com objetivo no projeto: sua leitura da decisão contra ele e a versão do objetivo que você leu. diverges grava com uma pergunta ao dono.",
            ),
        ],
    },
    Entry {
        name: "update_item",
        pt: "Muda campos de um item (prazo e período incluídos), põe ou tira arquivos e assuntos; ou marca um recorrente como revisado",
        examples: &[
            ex(
                r#"{"id": 12, "priority": 0, "add_files": ["src/retry.rs"]}"#,
                "Now P0, and about one more file.",
                "Agora P0, e sobre mais um arquivo.",
            ),
            ex(
                r#"{"id": 2, "remove_files": ["docs/DESIGN.md"]}"#,
                "No longer about a file that is gone.",
                "Deixa de ser sobre um arquivo que não existe mais.",
            ),
            ex(
                r#"{"id": 2, "due": "2026-12-13", "every": 7}"#,
                "Due on the 13th, then every 7 days: the start of a session warns 3 days before.",
                "Vence no dia 13, depois a cada 7 dias: o início da sessão avisa 3 dias antes.",
            ),
            ex(
                r#"{"id": 2, "reviewed": true}"#,
                "The review is done: the due date moves on by its period.",
                "A revisão foi feita: o prazo avança pelo período.",
            ),
            ex(
                r#"{"id": 2, "reviewed": true, "body": "Reviewed on 12/13: all current."}"#,
                "Reviewed, with what the review found: both in one write.",
                "Revisado, com o que a revisão achou: os dois numa escrita só.",
            ),
            ex(
                r#"{"id": 9, "kind": "decision", "objective": "diverges", "objective_version": "1a2b3c4d", "item_version": "5e6f7a8b"}"#,
                "A note made a decision is checked against the objective as a new one is: with no judge, your reading of it, the version of the objective you read and that of the note's text (the refusal shows both). diverges makes it a decision with a question to the owner.",
                "Uma nota que vira decisão é conferida contra o objetivo como uma nova: sem juiz, sua leitura dela, a versão do objetivo que você leu e a do texto da nota (a recusa mostra as duas). diverges a faz decisão com uma pergunta ao dono.",
            ),
        ],
    },
    Entry {
        name: "md_read",
        pt: "Lê os markdown que o `nomd md scan` arquivou, em partes e na ordem da conversão, que é imposta, para convertê-los para o banco",
        examples: &[
            ex(
                "{}",
                "The inventory in the order to convert, and how.",
                "O inventário na ordem da conversão, e como fazê-la.",
            ),
            ex(
                r#"{"id": 3, "part": 2}"#,
                "The second part of md #3.",
                "A segunda parte do md #3.",
            ),
            ex(
                r#"{"id": 5, "skim": true}"#,
                "Outline and opening, to classify it; not counted as read.",
                "Sumário e começo, para classificá-lo; não conta como lido.",
            ),
        ],
    },
    Entry {
        name: "md_classify",
        pt: "Registra o que a leitura rápida de um markdown arquivado achou: a categoria, que ordena a conversão, e um resumo",
        examples: &[ex(
            r#"{"id": 5, "category": "todo", "summary": "the backlog of the 0.2 release"}"#,
            "Converted after the rules and the decisions.",
            "Convertido depois das regras e das decisões.",
        )],
    },
    Entry {
        name: "md_done",
        pt: "Fecha um markdown arquivado depois de convertido; com keep, o devolve a pedido do usuário",
        examples: &[
            ex(
                r#"{"id": 3, "note": "rules R6-R9, items #40-#44"}"#,
                "Converted: what it became, in one line.",
                "Convertido: no que virou, numa linha.",
            ),
            ex(
                r#"{"id": 4, "keep": true, "note": "the user wants it back"}"#,
                "Only when the user asks: back where it was.",
                "Só quando o usuário pede: volta ao lugar.",
            ),
        ],
    },
    Entry {
        name: "set_status",
        pt: "Move um item para open, in_progress, review (pronto, à espera de outra conversa aprovar), awaiting_owner (pergunta e alternativas para o dono), blocked (com motivo), done (com resumo e as notas tiradas dele, ou por que não há) ou discarded",
        examples: &[
            ex(
                r#"{"id": 12, "status": "done", "summary": "Fixed the parser (abc1234, src/parse.rs)", "notes": [30]}"#,
                "Finished, with what was done and the notes recorded from it: required on a task, bug or debt.",
                "Terminado, com o que foi feito e as notas tiradas dele: obrigatório em task, bug ou dívida.",
            ),
            ex(
                r#"{"id": 13, "status": "done", "summary": "Renamed the flag (def5678)", "no_notes": "a rename, nothing found"}"#,
                "Finished with nothing to keep: say why.",
                "Terminado sem nada a guardar: diga por quê.",
            ),
            ex(
                r#"{"id": 12, "status": "blocked", "reason": "the vendor's API key"}"#,
                "Waiting on something outside; another item is a blocks link instead.",
                "Esperando algo de fora; outro item é um link blocks.",
            ),
            ex(
                r#"{"id": 12, "status": "review", "summary": "Parser rewritten (abc1234)", "notes": [30]}"#,
                "Done, for another conversation to approve (required where review is on).",
                "Pronto, para outra conversa aprovar (obrigatório onde a revisão está ligada).",
            ),
            ex(
                r#"{"id": 12, "status": "in_progress", "reason": "no test for empty input"}"#,
                "Returns work from review, with what is missing; Jev picks the priority of what is left from it.",
                "Devolve da revisão, com o que falta; o Jev escolhe dele a prioridade do que sobrou.",
            ),
            ex(
                r#"{"id": 12, "status": "in_progress", "reason": "no test for empty input", "priority": 3}"#,
                "Returns it with your priority of what is left instead of Jev's: the urgent part is often what was fixed.",
                "Devolve com a sua prioridade do que sobrou no lugar da do Jev: a parte urgente costuma ser a que foi corrigida.",
            ),
            ex(
                r#"{"id": 12, "status": "awaiting_owner", "reason": "Which storage?", "choices": [{"label": "SQLite", "text": "one file"}, {"label": "Postgres", "text": "a server"}]}"#,
                "Waits on the owner's choice: show them the alternatives, then record the answer.",
                "Espera a escolha do dono: mostre as alternativas, depois registre a resposta.",
            ),
            ex(
                r#"{"id": 12, "status": "awaiting_owner", "reason": "Publish now?", "choices": [{"label": "publish", "text": "today"}, {"label": "wait", "text": "not for now", "wait": true}]}"#,
                "An alternative marked wait only defers it: picked, the item is blocked, out of the to-do list.",
                "Uma alternativa marcada wait só adia: escolhida, o item fica bloqueado, fora da lista A Fazer.",
            ),
            ex(
                r#"{"id": 12, "status": "in_progress", "choice": "a", "answer": "keep it simple"}"#,
                "Records the owner's choice and takes the work back.",
                "Registra a escolha do dono e retoma o trabalho.",
            ),
            ex(
                r#"{"id": 12, "status": "open", "answer": "the licenses are in"}"#,
                "On an item the owner told to wait: their go-ahead, back to the to-do list.",
                "Num item que o dono mandou esperar: a liberação dele, de volta à lista A Fazer.",
            ),
        ],
    },
    Entry {
        name: "link",
        pt: "Liga dois itens (src blocks/related/supersedes/duplicates dst) ou remove o link",
        examples: &[ex(
            r#"{"src": 3, "kind": "blocks", "dst": 5}"#,
            "5 leaves the to-do list until 3 is done.",
            "O 5 sai da lista A Fazer até o 3 terminar.",
        )],
    },
    Entry {
        name: "start",
        pt: "Começa o trabalho: o item dado ou o próximo da lista A Fazer, com claim e in_progress",
        examples: &[
            ex(
                "{}",
                "The next to-do item, claimed and in progress, shown whole.",
                "O próximo item da lista A Fazer, com claim e em andamento, mostrado inteiro.",
            ),
            ex(r#"{"id": 12}"#, "Item 12.", "O item 12."),
            ex(
                r#"{"tags": ["contexto"]}"#,
                "The next to-do item about one topic, whatever the worktree's focus.",
                "O próximo item da lista A Fazer de um assunto, qualquer que seja o foco da worktree.",
            ),
            ex(
                r#"{"review": true}"#,
                "Work in review this conversation did not submit, to approve or return.",
                "Trabalho em revisão que esta conversa não enviou, para aprovar ou devolver.",
            ),
            ex(
                r#"{"review": true, "tags": ["contexto"]}"#,
                "The same, only work in review about one topic.",
                "O mesmo, só trabalho em revisão de um assunto.",
            ),
        ],
    },
    Entry {
        name: "claim",
        pt: "Pega um item para esta sessão antes de trabalhar nele (o aberto vai para em andamento), ou o solta",
        examples: &[ex(
            r#"{"id": 12}"#,
            "Answers with the decisions and notes the work needs, one title each.",
            "Responde com as decisões e notas de que o trabalho precisa, um título cada.",
        )],
    },
    Entry {
        name: "todo",
        pt: "Comece aqui: o resumo do projeto, os handoffs pendentes, o que está em andamento, em revisão e esperando, e a lista A Fazer",
        examples: &[
            ex(
                "{}",
                "What the start of the session would give, without repeating what it gave.",
                "O que o início da sessão daria, sem repetir o que já deu.",
            ),
            ex(
                r#"{"limit": 3}"#,
                "Only the next 3 to-do items, and how many more there are.",
                "Só as 3 próximas tarefas, e quantas mais há.",
            ),
            ex(
                r#"{"limit": 3, "tags": ["contexto"]}"#,
                "The next 3 about one topic.",
                "As 3 próximas de um assunto.",
            ),
        ],
    },
    Entry {
        name: "list_items",
        pt: "Lista itens por status, tipo ou assunto (padrão: tudo o que não está fechado)",
        examples: &[ex(
            r#"{"kind": ["decision"], "tags": ["contexto"]}"#,
            "The open decisions about one topic.",
            "As decisões em aberto de um assunto.",
        )],
    },
    Entry {
        name: "search",
        pt: "Busca de texto nos itens (fechados inclusive), mais relevantes primeiro",
        examples: &[ex(
            r#"{"query": "upload retr*", "limit": 5}"#,
            "Search before creating an item: `word*` is a prefix.",
            "Busque antes de criar um item: `palavra*` é prefixo.",
        )],
    },
    Entry {
        name: "show",
        pt: "Mostra um item inteiro: corpo, filhos, links, arquivos, assuntos e datas; o histórico só quando pedido",
        examples: &[
            ex(
                r#"{"id": 12}"#,
                "The item without its history; if this conversation already has it, only what changed since.",
                "O item sem o histórico; se a conversa já o tem, só o que mudou desde então.",
            ),
            ex(
                r#"{"id": 12, "history": true}"#,
                "When something changed, who changed it, and what it was before.",
                "Quando algo mudou, quem mudou e o que era antes.",
            ),
            ex(
                r#"{"id": 12, "full": true}"#,
                "Whole again: by default an item this conversation already has comes as its changes.",
                "Inteiro de novo: por padrão, um item que a conversa já tem vem só com o que mudou.",
            ),
        ],
    },
    Entry {
        name: "record_session",
        pt: "Grava o handoff desta sessão: o que foi feito e o próximo passo",
        examples: &[ex(
            r#"{"summary": "Fixed #12; #14 half done", "next_step": "Finish #14: the retry test"}"#,
            "Before ending: it takes over the handoffs this session received.",
            "Antes de terminar: assume os handoffs que esta sessão recebeu.",
        )],
    },
    Entry {
        name: "close_handoff",
        pt: "Fecha o handoff pendente de uma sessão cujo próximo passo foi feito ou abandonado",
        examples: &[ex(
            r#"{"id": 20}"#,
            "Session 20's handoff stops coming at the start.",
            "O handoff da sessão 20 deixa de vir no início.",
        )],
    },
    Entry {
        name: "set_brief",
        pt: "Troca o resumo do projeto, lido no início de toda sessão",
        examples: &[ex(
            r#"{"text": "nomd: context manager for AI coding agents. Rust, two crates..."}"#,
            "The whole brief: what the project is, its stack, where things are.",
            "O resumo inteiro: o que é o projeto, a stack, onde fica cada coisa.",
        )],
    },
    Entry {
        name: "set_objective",
        pt: "Troca o objetivo do projeto (aonde ele quer chegar), lido abaixo do brief no início de \
             toda sessão; uma decisão nova que diverge dele vai para o dono como pergunta",
        examples: &[ex(
            r#"{"text": "A memory for coding agents that any harness can use, local and private."}"#,
            "The whole objective, in the owner's words.",
            "O objetivo inteiro, nas palavras do dono.",
        )],
    },
    Entry {
        name: "list_rules",
        pt: "Lista as regras ativas (ou todas)",
        examples: &[ex(
            r#"{"include_inactive": true}"#,
            "Deactivated ones included.",
            "Com as desativadas.",
        )],
    },
    Entry {
        name: "create_rule",
        pt: "Cria uma regra: uma instrução permanente para o agente",
        examples: &[ex(
            r#"{"text": "Run cargo test before every commit", "always": true}"#,
            "Goes into the start of every session.",
            "Entra no início de toda sessão.",
        )],
    },
    Entry {
        name: "update_rule",
        pt: "Muda o texto, o escopo ou o always de uma regra; o que não for dado fica como está",
        examples: &[ex(
            r#"{"id": 4, "text": "Run cargo test and clippy before every commit"}"#,
            "R4 has the new text; its scope and triggers stay.",
            "A R4 fica com o texto novo; o escopo e os gatilhos continuam.",
        )],
    },
    Entry {
        name: "set_rule_triggers",
        pt: "Troca o que traz uma regra na hora certa: when, palavras ou frases da mensagem do dono (pelo radical); when_command, padrões do comando do shell que o agente vai rodar. Os dois vazios: a regra vem só pela busca",
        examples: &[ex(
            r#"{"id": 11, "when": ["release", "nova versão"], "when_command": ["git tag*", "gh release*"]}"#,
            "R11 comes with those words, and before those commands run.",
            "A R11 vem com essas palavras, e antes desses comandos rodarem.",
        )],
    },
    Entry {
        name: "set_rule_active",
        pt: "Desativa ou reativa uma regra (regras nunca são apagadas)",
        examples: &[ex(
            r#"{"id": 4, "active": false}"#,
            "Rule R4 stops.",
            "A regra R4 para.",
        )],
    },
    Entry {
        name: "list_topics",
        pt: "Lista os assuntos do projeto, com a versão que create_topic pede",
        examples: &[ex(
            "{}",
            "Read before tagging an item or creating a topic.",
            "Leia antes de pôr assunto num item ou criar um assunto.",
        )],
    },
    Entry {
        name: "create_topic",
        pt: "Cria um assunto (recusado se for igual ou próximo de um existente)",
        examples: &[ex(
            r#"{"name": "upload", "description": "Sending files: uploads, retries, multipart", "seen_version": 7}"#,
            "After reading version 7 of the list.",
            "Depois de ler a versão 7 da lista.",
        )],
    },
    Entry {
        name: "update_topic",
        pt: "Muda a descrição ou os sinônimos de um assunto",
        examples: &[ex(
            r#"{"name": "upload", "add_aliases": ["uploads"], "seen_version": 8}"#,
            "One more alias.",
            "Mais um sinônimo.",
        )],
    },
    Entry {
        name: "merge_topic",
        pt: "Junta um assunto em outro: os itens passam, o nome vira sinônimo",
        examples: &[ex(
            r#"{"from": "envio", "into": "upload"}"#,
            "Items tagged envio move to upload.",
            "Os itens com envio passam para upload.",
        )],
    },
];

pub fn cli(path: &str) -> Option<&'static Entry> {
    CLI.iter().find(|e| e.name == path)
}

pub fn mcp(name: &str) -> Option<&'static Entry> {
    MCP.iter().find(|e| e.name == name)
}

/// The clap command with each subcommand's examples as its `after_help`,
/// so `nomd add --help` shows them as the Docs page does.
pub fn with_examples(cmd: clap::Command) -> clap::Command {
    fn add(mut cmd: clap::Command, path: &str) -> clap::Command {
        let names: Vec<String> = cmd
            .get_subcommands()
            .map(|s| s.get_name().to_owned())
            .collect();
        for name in names {
            let p = if path.is_empty() {
                name.clone()
            } else {
                format!("{path} {name}")
            };
            cmd = cmd.mut_subcommand(&name, |sub| {
                let sub = add(sub, &p);
                match cli(&p).filter(|e| !e.examples.is_empty()) {
                    Some(e) => sub.after_help(help_text(e)),
                    None => sub,
                }
            });
        }
        cmd
    }
    add(cmd, "")
}

/// `Examples:` and each one, code then what it does, for `--help`.
fn help_text(e: &Entry) -> String {
    let mut out = String::from("Examples:");
    for x in e.examples {
        out.push_str(&format!("\n  {}\n      {}", x.code, x.en));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;
    use serde_json::Value;

    /// Splits an example command line into its arguments: spaces separate,
    /// double quotes group (no escapes inside: the examples need none).
    fn split(line: &str) -> Vec<String> {
        let mut args = Vec::new();
        let mut cur = String::new();
        let (mut quoted, mut any) = (false, false);
        for c in line.chars() {
            match c {
                '"' => {
                    quoted = !quoted;
                    any = true;
                }
                ' ' if !quoted => {
                    if any {
                        args.push(std::mem::take(&mut cur));
                        any = false;
                    }
                }
                c => {
                    cur.push(c);
                    any = true;
                }
            }
        }
        if any {
            args.push(cur);
        }
        args
    }

    /// Every visible command path, groups included.
    fn paths() -> Vec<(String, bool)> {
        fn walk(cmd: &clap::Command, path: &str, out: &mut Vec<(String, bool)>) {
            for sub in cmd.get_subcommands() {
                if sub.is_hide_set() || sub.get_name() == "help" {
                    continue;
                }
                let p = if path.is_empty() {
                    sub.get_name().to_owned()
                } else {
                    format!("{path} {}", sub.get_name())
                };
                let group = sub.get_subcommands().any(|s| s.get_name() != "help");
                out.push((p.clone(), group));
                walk(sub, &p, out);
            }
        }
        let mut out = Vec::new();
        walk(&crate::Cli::command(), "", &mut out);
        out
    }

    #[test]
    fn every_command_has_its_summary_and_examples() {
        let paths = paths();
        for (path, group) in &paths {
            let e = cli(path).unwrap_or_else(|| panic!("no entry for nomd {path}"));
            assert!(!e.pt.is_empty(), "nomd {path}: no Portuguese summary");
            assert!(*group || !e.examples.is_empty(), "nomd {path}: no example");
        }
        for e in CLI {
            assert!(
                paths.iter().any(|(p, _)| p == e.name),
                "entry for a command that does not exist: {}",
                e.name
            );
        }
    }

    #[test]
    fn every_command_example_parses() {
        let cmd = with_examples(crate::Cli::command());
        for e in CLI {
            for x in e.examples {
                let args = split(x.code);
                assert_eq!(args[0], "nomd", "{}", x.code);
                // The example runs the command it is listed under.
                let words: Vec<&str> = e.name.split(' ').collect();
                assert_eq!(&args[1..=words.len()], words.as_slice(), "{}", x.code);
                if let Err(err) = cmd.clone().try_get_matches_from(&args) {
                    panic!("{}: {err}", x.code);
                }
            }
        }
        assert_eq!(
            split(r#"nomd add "a b" -k bug"#),
            vec!["nomd", "add", "a b", "-k", "bug"]
        );
    }

    #[test]
    fn every_tool_has_its_summary_and_valid_examples() {
        let tools = crate::mcp::tools();
        for t in &tools {
            let e = mcp(&t.name).unwrap_or_else(|| panic!("no entry for tool {}", t.name));
            assert!(!e.pt.is_empty() && !e.examples.is_empty(), "{}", t.name);
            let props = t.input_schema.get("properties").and_then(Value::as_object);
            let required: Vec<&str> = t
                .input_schema
                .get("required")
                .and_then(Value::as_array)
                .map(|r| r.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            for x in e.examples {
                let args: Value =
                    serde_json::from_str(x.code).unwrap_or_else(|err| panic!("{}: {err}", x.code));
                let args = args.as_object().expect("an object");
                for k in args.keys() {
                    assert!(
                        props.is_some_and(|p| p.contains_key(k)),
                        "{}: unknown parameter {k}",
                        t.name
                    );
                }
                for r in &required {
                    assert!(args.contains_key(*r), "{}: missing {r}", t.name);
                }
            }
        }
        for e in MCP {
            assert!(
                tools.iter().any(|t| t.name == e.name),
                "entry for a tool that does not exist: {}",
                e.name
            );
        }
    }

    #[test]
    fn help_shows_the_examples() {
        let mut cmd = with_examples(crate::Cli::command());
        let help = cmd
            .find_subcommand_mut("rule")
            .and_then(|r| r.find_subcommand_mut("add"))
            .unwrap()
            .render_help()
            .to_string();
        assert!(help.contains("Examples:"), "{help}");
        assert!(help.contains("nomd rule add \"Run cargo test before every commit\" --always"));
    }
}

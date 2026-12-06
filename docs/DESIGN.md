# nomd: substituir arquivos .md por banco de dados na gestão de trabalho com IA

> Documento de desenho. Ironia registrada: é o último .md do projeto.
> Revisão 2 (05/12/2026): incorpora a revisão do desenho e as decisões fechadas.
> Identificadores (tabelas, colunas, comandos, ferramentas) em inglês; o texto
> deste documento segue em português.

## 1. Problema

Gerenciar memória, handoff, pendências e débitos técnicos em arquivos `.md` equivale a usar `.txt` como banco de dados:

- Sem esquema: cada sessão escreve de um jeito.
- Sem integridade: estados contraditórios, itens duplicados em vários arquivos.
- Sem consulta: para saber "o que está bloqueado" é preciso ler tudo.
- Sem atomicidade: atualização pela metade quando a sessão cai.
- Sem seleção: o arquivo é carregado inteiro ou não é carregado; o contexto incha.

## 2. Como o mercado resolve hoje (pesquisa, dez/2026)

### Padrões baseados em .md
- **CLAUDE.md / AGENTS.md**: regras do projeto na raiz. AGENTS.md virou padrão aberto.
- **Memory Bank (Cline, Roo, Cursor, Copilot)**: `projectbrief`, `productContext`, `activeContext` (handoff), `systemPatterns`, `techContext`, `progress`, `decisionLog`. Ritual: ler tudo no início, atualizar no fim.
- **Spec-driven (Kiro/AWS, cc-sdd)**: steering (`product.md`, `tech.md`, `structure.md`) + por feature `requirements.md`, `design.md`, `tasks.md` com anotações `_Depends:_` e `_Boundary:_`. Reinventa chaves estrangeiras em texto livre, sem validação.
- **Ad hoc**: TODO.md, HANDOFF.md, NOTES.md sem regra.

Ideia aproveitável: separar **contexto estável** (regras, arquitetura) de **estado volátil** (foco, progresso).

### Projetos que já substituem o .md
- **Beads (`bd`)**: issue tracker para agentes, grafo de dependências, `bd ready`, IDs por hash, compactação semântica, banco Dolt (branches de verdade). Ficou pesado. Ainda mantém AGENTS.md.
- **task-graph-mcp (Rust)**: MCP + SQLite com tarefas, agentes, dependências, locks de arquivo. Melhor referência técnica.
- **sqlite-memory-mcp**, **sqlew**, **lifecycle-mcp**, **mcp-task-manager-server**: variações MCP + SQLite.

Diferencial pretendido: (a) eliminar o .md do projeto por completo, (b) selecionar contexto por relevância com orçamento de tokens, (c) medir se a seleção funcionou, (d) acompanhar branches/worktrees, revertendo o trabalho de um branch descartado. **Reverificar essa afirmação antes do README (Fase 7)**: o mercado anda rápido.

## 3. Decisões

### Tecnologia
| Tema | Decisão | Motivo |
|---|---|---|
| Banco | SQLite + FTS5 (`rusqlite`, feature `bundled`) | Arquivo único, ACID, WAL, BM25, não depende do SQLite do sistema |
| Busca em português | Colunas-sombra (`search_*`) preenchidas pelo Rust; FTS5 com `unicode61` sobre elas; consulta passa pela mesma função (seção 9.1) | Sem tokenizador customizado: nada de FFI `unsafe` e o banco continua abrível e reparável por qualquer ferramenta. `nomd verify` detecta sombra desatualizada |
| Linguagem | Rust | Portfólio; binário único |
| Plataforma | Windows (PowerShell) primeiro; Linux/macOS compatíveis | |
| Plano B de busca | Tantivy como índice auxiliar | Só se o FTS5 não bastar |

### Pendências da revisão 1, fechadas
| Tema | Decisão |
|---|---|
| Banco global para regras pessoais | Só por projeto na v1. O esquema já aceita `scope = 'global'` |
| Contagem de tokens | Aproximação conservadora (~chars/3, português tokeniza pior que inglês) atrás de uma trait; calibrada uma vez com a API de contagem de tokens |
| TUI | Fora da v1 |
| Vários agentes simultâneos | Claim atômico já na v1 (`claimed_by`, `claimed_at`, `UPDATE … WHERE claimed_by IS NULL`), WAL, `busy_timeout`, transações `BEGIN IMMEDIATE` |
| Onde fica o banco | `<git-common-dir>/nomd/state.db`: fora do Git e o mesmo para todos os worktrees. Fora de repositório Git: `.nomd/state.db` |
| Status `blocked` | Só para bloqueio externo (esperando pessoa/sistema), com `blocked_reason` obrigatório. Bloqueio entre itens é derivado de `links` |
| Branch descartado | Trabalho do branch é revertido; conhecimento (notas, decisões, bugs, regras) é mantido por padrão (seção 5) |

## 4. Arquitetura

Um único binário `nomd` com três papéis:

1. **CLI**: comandos para humano e para hooks.
2. **Servidor MCP** (`nomd mcp`): ferramentas tipadas para o agente.
3. **Gerador de contexto** (`nomd context`): chamado pelos hooks.

Workspace Cargo: `crates/nomd-core` (banco, migrações, operações, git) e `crates/nomd` (binário).

Regra fundamental: **um único caminho de escrita**. O agente nunca roda SQL cru; só ferramentas do MCP, que chamam as mesmas operações do núcleo que a CLI. Cada operação é uma transação `BEGIN IMMEDIATE` que valida, grava e registra os eventos.

Localização do banco, nesta ordem: `--db` / `NOMD_DB`; `<git-common-dir>/nomd/state.db` (via `git rev-parse --path-format=absolute --git-common-dir`); `.nomd/state.db` na pasta atual ou acima.

## 5. Branches e worktrees

Um banco por repositório, compartilhado por todos os worktrees. Cada escrita registra o **branch** em que foi feita (lido na hora da escrita, não do início da sessão). Isso vale também para quem troca de branch na mesma pasta.

- Branch base (`meta.base_branch`, gravado no `init`): escritas nele são definitivas.
- Outros branches são registrados em `branches` (`active` → `merged` | `discarded`). Enquanto `active`, o que eles mudaram é **pendente**: aparece para todos com a marca do branch ("feito em feat-y, aguardando merge"), e o claim impede outra sessão de pegar o mesmo item.

**Merge**: o branch vira `merged`; as mudanças deixam de ser pendentes. Nada mais muda.

**Descarte**: os eventos do branch são desfeitos em ordem reversa.
- Campo alterado volta ao valor anterior **só se ninguém mexeu nele depois**; se mexeu, é conflito: avisa e não sobrescreve.
- Item criado no branch vira `discarded` (não é apagado).
- Vínculos são desfeitos e claims liberados.
- Revertido automaticamente: `task`, `debt`, mudanças de status, vínculos.
- Mantido por padrão, mas listado para revisão com a marca "veio de feat-y, descartado": `note`, `decision`, `bug`, regras e qualquer item com `permanent = 1`.
- O evento revertido recebe `reverted_at`; o desfazer gera eventos próprios. Nada é apagado de `events`.

**Detecção** (no `nomd verify`, no início de cada sessão; não há hook de "worktree descartado"):

| Situação | Ação |
|---|---|
| Branch contido no branch base | `merged`, automático |
| Worktree sumiu, branch existe | continua pendente (pode haver PR aberto) |
| Branch sumiu e não está contido no base | **pergunta**: pode ter sido squash merge, e reverter apagaria trabalho que entrou. Se o `gh` existir, sugere a resposta pelo estado do PR |

Comandos: `nomd branch merged <nome>`, `nomd branch discard <nome>` (mostra o que vai ser revertido antes de aplicar).

## 6. Esquema

Fonte da verdade: `crates/nomd-core/migrations/*.sql`. Resumo:

| Tabela | Papel |
|---|---|
| `meta` | chave/valor do banco (`base_branch`) |
| `items` | tarefas, débitos, decisões, notas, bugs (`kind`); status, prioridade 0–4, pai, arquivamento, `permanent`, `origin_branch`, claim, colunas `search_*` |
| `links` | `blocks`, `related`, `supersedes`, `duplicates` |
| `refs` | item → arquivo, commit, URL |
| `tags` | etiquetas |
| `rules` | substitui o CLAUDE.md: escopo (`global`, `project`, glob de caminho), `always`, `active`; indexada no FTS |
| `sessions` | uma linha por sessão do agente; `external_id` = `session_id` do Claude Code; resumo, próximo passo, branch, worktree, commit |
| `branches` | branches não-base e seu estado |
| `events` | auditoria e base da reversão: alvo (tipo + id, sem FK), ação, campo, valor antigo/novo, sessão, branch, `reverted_at`. Só-anexa |
| `injections` | telemetria de contexto: o que foi injetado, de onde, pontuação, tokens |
| `items_fts`, `rules_fts` | FTS5 de conteúdo externo sobre as colunas `search_*` |
| view `ready` | "o que dá para fazer agora": `task`/`debt`/`bug` abertos, sem bloqueador aberto, sem filho aberto |

## 7. Consistência no longo prazo

Camadas, cada uma pega o que a anterior deixa passar:

1. **Banco recusa o inválido**: `CHECK`, `FOREIGN KEY`, `NOT NULL` e triggers.
   - `blocked` ⇔ `blocked_reason`; fechado (`done`/`discarded`) ⇔ `closed_at`; claim completo ou vazio; arquivado só se fechado.
   - Não fecha item com filho aberto (nem `done` nem `discarded`); não abre filho sob pai fechado.
   - `DELETE` em `items` e em `events` é recusado; `events` só aceita marcar `reverted_at`.
2. **Um único caminho de escrita** (núcleo): datas (`updated_at`, `closed_at`), detecção de ciclo em `blocks` e em `parent_id` (CTE recursiva dentro da transação: o SQLite não aceita `WITH` dentro de trigger), eventos.
3. **Migrações versionadas**: `PRAGMA user_version`; nunca editar migração antiga; recusar abrir banco com versão maior que o binário.
4. **Verificação** (`nomd verify`, no início da sessão): `integrity_check`, `foreign_key_check`, `integrity-check` do FTS (+ `rebuild`), colunas `search_*` desatualizadas, ciclos, `in_progress` parado há >14 dias, sessões sem fim, claims velhos, branches a resolver (seção 5).
5. **Higiene**: arquivamento de fechados antigos, `PRAGMA optimize`, `VACUUM` ocasional.
6. **Backup**: `VACUUM INTO` antes de migração e diário com rotação. Nunca copiar o `.db` direto com WAL ativo.

Datas gravadas em UTC (`YYYY-MM-DDTHH:MM:SSZ`); a CLI mostra em hora local.

## 8. Integração com Claude Code

| Hook | Ação |
|---|---|
| `SessionStart` | abre/retoma a sessão por `session_id`; roda `verify` rápido; injeta regras `always`, último resumo, itens prontos P0/P1, índice resumido. Com `source: "compact"`, reinjeta o que a compactação levou e zera a deduplicação |
| `UserPromptSubmit` | `nomd context --prompt`: busca + escopo de caminho + grafo; injeta só o relevante e ainda não injetado nesta sessão. **Falha ruidosa mora aqui**: se o banco estiver quebrado, sai com código 2 e o pedido é barrado com a mensagem de erro |
| `Stop` | dispara a cada resposta: só bloqueia (pedindo resumo e próximo passo) se houve escrita no banco desde o último resumo, e respeita `stop_hook_active` para não entrar em laço |
| `SessionEnd` | fecha a sessão mecanicamente (fim, branch, commit). Não envolve o modelo |
| `PreCompact` | só registro mecânico (não dá a vez ao modelo) |

Para repositórios compartilhados: AGENTS.md de uma linha apontando para `nomd context` (opcional).

Atenção: a memória automática do Claude Code (`~/.claude/projects/.../memory/`) e o `~/.claude/CLAUDE.md` global continuam existindo e competem com o banco. Ver se dá para desligar a memória automática no projeto piloto.

## 9. Seleção de contexto (o diferencial)

### Sinais de relevância
- **Escopo por caminho**: arquivos no diff ou citados no pedido → regras com escopo correspondente (glob via `globset`) + itens via `refs`.
- **Texto**: BM25 sobre o pedido, em itens, regras e resumos de sessão.
- **Grafo**: item citado traz bloqueadores e pais.
- **Recência/estado**: último resumo e itens `in_progress` sempre entram.
- **Prioridade**: P0/P1 abertos ganham peso.

### 9.1 Busca textual (Fase 2)
Cada palavra passa por: minúsculas → sem acento → junção de plurais → Snowball português.

- **Sem acento antes do radical**: o Snowball dá radicais diferentes para "configuração" (`configur`) e "configuracao" (`configuraca`); tirando o acento antes, os dois lados chegam ao mesmo radical.
- **Junção de plurais**: o Snowball não junta -ão/-ões (`sessã` ≠ `sessõ`) nem plurais em inglês (`bugs`). Regras próprias, aplicadas igualmente no índice e na consulta: -ões/-ães/-ãos → -ão; -ais → -al; -eis → -el; -ens/-em → -en; -s final cai depois de consoante (bugs) e, em palavras com mais de 4 letras, depois de a/e/o (worktrees, análises); nunca depois de u/i/s (status, vírus, lápis).
- **Consulta**: palavras soltas viram termos ligados por OR (o BM25 ordena quem casa mais palavras), sem palavras vazias (pt + en); `palavra*` busca por prefixo; `"frase entre aspas"` exige as palavras em ordem e é obrigatória. Operadores do FTS5 digitados pelo usuário nunca viram sintaxe.
- **Pesos**: título 10, corpo 1.
- **Versão da normalização**: `meta.search_version`. Ao abrir um banco com versão diferente, todas as colunas `search_*` são recalculadas e o FTS é reconstruído (`nomd reindex` força).
- Tantivy não é necessário.
- **Comparação com o PostgreSQL 18** (05/12/2026; tabela + `tsvector` + GIN + `websearch_to_tsquery`; 10 documentos e 21 consultas de vocabulário do projeto: com e sem acento, plurais, termos técnicos em inglês): `portuguese` 5/21, `unaccent`+Snowball 8/21, Hunspell pt_BR + Snowball 12/21, nomd 21/21. O Hunspell acerta a forma de dicionário em português bem escrito, mas perde quando falta acento (a palavra não está no dicionário) e em termos técnicos (bugs, commits, worktrees). Custa ~300 ms para carregar o dicionário por conexão. O conjunto de teste foi montado por nós e favorece o vocabulário deste uso.
- **Possível melhoria (medir na Fase 6)**: dicionário pt_BR expandido offline numa tabela forma → forma de dicionário, com chave sem acento (crate `fst`), como camada antes das regras; termos fora do dicionário seguem o caminho atual. Verificar a licença do dicionário antes de distribuí-lo.

### Orçamento
1. Regras `always = 1`
2. Último resumo de sessão
3. Itens por pontuação até o limite (2–4 mil tokens)
4. O que não coube: só **título + ID** (índice)

### Deduplicação
O `UserPromptSubmit` roda a cada mensagem. Não reinjeta o que já entrou nesta sessão (consulta `injections`), a não ser que o item tenha mudado depois ou que tenha havido compactação.

### Medição
- **Falta**: item puxado pelo agente com `search`/`show` sem ter sido injetado na sessão.
- **Acerto**: item injetado que depois foi alterado na sessão.
- **Ruído**: item injetado e nunca tocado.

Esses três números, por sessão, alimentam o ajuste de pesos (Fase 6) e o README (Fase 7).

## 10. Servidor MCP (Fase 3)

`nomd mcp`, com `rmcp` 3.12 sobre stdio. 13 ferramentas, que chamam as mesmas operações do núcleo que a CLI e devolvem o mesmo texto (`nomd_core::render`):

| Ferramenta | Função |
|---|---|
| `ready` | **ponto de partida**: último resumo de sessão + itens prontos. Até a Fase 4 é o único jeito de uma sessão nova ver o resumo de sessão |
| `create_item` | kind, título, corpo, prioridade, pai, arquivos, tags, `permanent` |
| `update_item` | campos, `clear_parent`, `add_files`, `add_tags` |
| `set_status` | `blocked` exige motivo; respeita triggers |
| `link` | cria ou remove (`remove`) vínculo; checa ciclo |
| `claim` | reserva atômica para a sessão (`session-<id>`), ou libera (`release`) |
| `list_items` | filtro por status, kind, tag |
| `search` | FTS da seção 9.1 |
| `show` | item completo; registra `injections` com origem `pulled` |
| `record_session` | resumo + próximo passo |
| `list_rules` / `create_rule` / `set_rule_active` | gestão de regras |

- **Uma sessão por processo**: o servidor cria a linha em `sessions` na primeira chamada de ferramenta (não no `initialize`, para não criar sessão em verificação de saúde), e todo evento dele leva esse `session_id`.
- **Branch lido a cada escrita**: o processo dura a sessão inteira e o branch pode mudar.
- **Recusas viram erro de ferramenta** (`isError: true`) com a mensagem do núcleo ou do banco, para o agente ler e corrigir. Erro de protocolo só para falha de infraestrutura.
- **Falha ruidosa**: sem banco, `nomd mcp` sai com erro no stderr antes de servir, e nada vai para o stdout.
- **Custo de contexto medido**: a lista de ferramentas tem ~6,9 KB (~2 mil tokens por sessão), mais as instruções do servidor.
- **Teste real** (05/12/2026; Claude Code em modo `-p` com o Haiku, só o MCP do nomd permitido, pedido em linguagem natural sem citar ferramentas): a sessão 1 começou pelo `ready`, buscou antes de criar, registrou decisão (`permanent`), débito, tarefa com 3 subtarefas e bloqueios em ordem, e fechou com `record_session` (22 turnos, US$ 0,014). A sessão 2 leu o resumo no `ready`, reservou o próximo item, liberou a reserva quando não pôde escrever código e registrou o resumo dela (11 turnos, US$ 0,008). Nenhuma tentativa de escrever `.md`.

## 11. Comandos da CLI

```
nomd init                    # cria o banco (e, na Fase 4, instala hooks)
nomd add / ls / ready / show / status / link / unlink / search / reindex
nomd rule add|ls|on|off      # regras
nomd handoff                 # último resumo de sessão
nomd context --start         # hook SessionStart
nomd context --prompt        # hook UserPromptSubmit (lê stdin)
nomd mcp                     # servidor MCP (stdio)
nomd verify                  # integridade + invariantes + branches a resolver
nomd branch merged|discard   # seção 5
nomd backup                  # VACUUM INTO com rotação
nomd export                  # texto determinístico para revisão/git (nunca relido)
nomd import-md <dir>         # migra .md antigos para o banco
```

## 12. Custos aceitos ao eliminar o .md

- Diff de regras no git deixa de ser legível → `nomd export`.
- Edição humana exige CLI.
- Outro agente/pessoa sem o binário não vê nada → AGENTS.md de uma linha se necessário.
- O banco fica fora do Git → não viaja entre máquinas sozinho; `export` resolve a leitura, sincronização fica fora da v1.

## 13. Plano de execução

### Fase 0 — Preparação
- [x] Criar o repositório (workspace Cargo).
- [ ] Ler código do `task-graph-mcp` como referência (pontual, quando surgir dúvida).

### Fase 1 — Núcleo do banco
- [x] `rusqlite` com `bundled`; migrações com `user_version`.
- [x] Esquema da seção 6 + regras da seção 7 (camadas 1 e 2).
- [x] Eventos com branch em toda escrita.
- [x] Testes: constraints, triggers, view `ready`, ciclos, claim, migrações, FTS.
- [x] CLI mínima: `init`, `add`, `ls`, `ready`, `show`, `status`, `link`, `search`.

### Fase 2 — Busca em português
- [x] `search_text()` com remoção de acento, junção de plurais e `rust-stemmers` (português); reindexação automática por versão.
- [x] Testes de busca: plural/singular, acentos, prefixo, frase, palavras vazias, pesos, reindexação de banco antigo.
- [x] Tantivy descartado.

### Fase 3 — Servidor MCP
- [x] `rmcp` sobre stdio; ferramentas da seção 10; núcleo com regras, sessões e telemetria de `show`.
- [x] Teste de protocolo (JSON-RPC por stdio, duas sessões seguidas).
- [x] `claude mcp add --scope local nomd -- nomd mcp` neste repositório; teste real com duas sessões só com o MCP.

### Fase 4 — Contexto e hooks
- [ ] `context --start` e `context --prompt` com orçamento, sinais, deduplicação e `injections`.
- [ ] Hooks da seção 8 (testar no Windows).
- [ ] Remover CLAUDE.md do projeto piloto.

### Fase 5 — Robustez e branches
- [ ] `verify`, `backup`, `export`, `import-md`.
- [ ] `branch merged|discard` com reversão e detecção da seção 5.
- [ ] Hora local na CLI.

### Fase 6 — Uso e ajuste (contínuo)
- [ ] Usar em 2–3 projetos reais por um mês; ajustar pesos pelas métricas da seção 9.
- [ ] Métrica: tokens injetados por sessão vs. antes (com .md).

### Fase 7 — Portfólio
- [ ] README em inglês com o problema, a comparação com Beads/Memory Bank e números da Fase 6.
- [ ] crates.io; binários para Windows/Linux/macOS via GitHub Actions.

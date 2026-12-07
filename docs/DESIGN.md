# nomd: substituir arquivos .md por banco de dados na gestão de trabalho com IA

> Documento de arquitetura: o que o nomd é e por que é assim. É documentação
> para pessoas, não memória do agente: o roadmap, as pendências, o andamento e
> o registro das decisões ficam no banco do próprio nomd (`nomd ls`,
> `nomd ready`, itens `decision`), e o histórico, no `git log`.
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

Diferencial pretendido: (a) eliminar o .md do projeto por completo, (b) selecionar contexto por relevância com orçamento de tokens, (c) medir se a seleção funcionou, (d) acompanhar branches/worktrees, revertendo o trabalho de um branch descartado. Reverificada em 06/12/2026, para o README: há mais servidores MCP + SQLite de memória (Engram, passoff, memex, entre outros), com handoff estruturado e, no Engram, o branch no handoff; o Beads injeta contexto por hook (`bd prime`) e ainda cria AGENTS.md. Não achamos nenhum que selecione contexto por mensagem com orçamento, meça a seleção ou reverta o trabalho de um branch descartado.

## 3. Decisões

### Tecnologia
| Tema | Decisão | Motivo |
|---|---|---|
| Banco | SQLite + FTS5 (`rusqlite`, feature `bundled`) | Arquivo único, ACID, WAL, BM25, não depende do SQLite do sistema |
| Busca em português | Colunas-sombra (`search_*`) preenchidas pelo Rust; FTS5 com `unicode61` sobre elas; consulta passa pela mesma função (seção 9.1) | Sem tokenizador customizado: nada de FFI `unsafe` e o banco continua abrível e reparável por qualquer ferramenta. `nomd verify` detecta sombra desatualizada |
| Linguagem | Rust | Portfólio; binário único |
| Plataforma | Windows (PowerShell) primeiro; Linux/macOS compatíveis | |
| Plano B de busca | Tantivy como índice auxiliar | Só se o FTS5 não bastar |

### Outras decisões
| Tema | Decisão |
|---|---|
| Banco global para regras pessoais | Só por projeto na v1. O esquema já aceita `scope = 'global'` |
| Contagem de tokens | Aproximação conservadora (~chars/3, português tokeniza pior que inglês) atrás de uma trait; calibrada uma vez com a API de contagem de tokens |
| TUI | Fora da v1 |
| Vários agentes simultâneos | Claim atômico já na v1 (`claimed_by`, `claimed_at`, `UPDATE … WHERE claimed_by IS NULL`), WAL, `busy_timeout`, transações `BEGIN IMMEDIATE` |
| Onde fica o banco | `<git-common-dir>/nomd/state.db`: fora do Git e o mesmo para todos os worktrees. Fora de repositório Git: `.nomd/state.db` |
| Status `blocked` | Só para bloqueio externo (esperando pessoa/sistema), com `blocked_reason` obrigatório. Bloqueio entre itens é derivado de `links` |
| Branch descartado | Trabalho do branch é revertido; conhecimento (notas, decisões, bugs, regras) é mantido por padrão (seção 5) |
| Tags | Só assuntos do vocabulário do projeto (`topics`), que a IA pode ampliar sob regras (abaixo) |

### Vocabulário de assuntos

Tag livre vira bagunça: cada sessão inventa uma palavra, sinônimos separam o que é o mesmo assunto e a busca por tag perde itens. Por isso a tag de um item é um **assunto** cadastrado (`topics`): nome em forma de slug (minúsculas, sem acento, palavras unidas por `-`), descrição do que cabe nele (com os sinônimos) e apelidos (`topic_aliases`). Tag escrita com apelido, ou com outra grafia do mesmo nome (plural, acento), é gravada como o assunto. De um a três assuntos por item, no máximo 40 por projeto (passou disso, junta-se). Tipo e status não são assuntos: `task`, `bug`, `decisao`, `pendente`… já têm campo próprio e são recusados como nome.

A IA cadastra assuntos (`create_topic`), mas passa por quatro portões no núcleo:

1. **Ler a lista antes**: `list_topics` devolve um `topics_version`, e `create_topic` exige esse número (`seen_version`). Qualquer mudança no vocabulário o avança. É a prova de que a IA acabou de ler todas as descrições.
2. **Mesmo nome**: com a normalização da busca (acento, plural, radical; números contam, sem zero à esquerda), um nome igual ao de um assunto, apelido, tipo ou status é recusado, sem exceção. A recusa manda usar o existente ou acrescentar a palavra como apelido.
3. **Próximo**: recusado, a não ser que a chamada diga, para cada assunto próximo, por que este é diferente (`distinct_from`, 15 caracteres ou mais). As razões ficam gravadas em `topics.distinctions`. Conta como próximo:
   - pela grafia: um erro de digitação do outro nome (nomes que só diferem nos números, como fase-6 e fase-7, não contam), um nome contido no outro, um citado na descrição do outro, ou descrições que dividem a maior parte das palavras;
   - pelo sentido: o que o juiz semântico (abaixo) apontar como relacionado.
4. **Mesmo assunto pelo sentido**: o que o juiz apontar como o mesmo assunto de outro é recusado, sem exceção, e não há razão que libere. A saída é reescrever a descrição deixando a diferença explícita.

Apelido não pode ser igual nem próximo de outro assunto (seria ambíguo), nem ser posto pelo juiz em outro assunto. `merge_topic` junta dois assuntos: os itens passam para o que fica e o nome do outro vira apelido dele. Toda mudança é evento (`target_type = 'topic'`). O `nomd verify` avisa das tags que não são assunto (as de antes do vocabulário).

**Juiz semântico.** A comparação pela grafia não pega sinônimos sem palavra em comum (busca × pesquisa, hooks × ganchos), e é o caso mais comum. Por isso um modelo de linguagem compara o assunto proposto com os existentes. O núcleo define o contrato (`topics::TopicJudge`: recebe nomes e descrições e devolve `same_as` e `close`) e não sabe de onde vem a resposta. O binário (`crates/nomd/src/judge.rs`) usa o Claude Code já instalado e logado:

- Comando: `claude -p --model haiku`, sem ferramentas, sem servidores MCP, sem configurações (logo, sem hooks, os do nomd incluídos), sem gravar sessão, fora da sessão de quem chamou e com o texto pela entrada padrão.
- Medido com 15 assuntos do próprio projeto: o Haiku pegou os 15 sinônimos (12 como mesmo assunto, 3 como próximo) e não deu falso positivo. Leva de 7 a 10 s e custa cerca de US$ 0,0005 por consulta.
- Embeddings locais foram medidos e reprovados para isso: o potion-multilingual e o multilingual-e5-small puseram o sinônimo em 1º lugar em 3 e 4 de 10 casos.
- A consulta roda fora da transação de escrita. A escrita confere de novo o `topics_version` e refaz a checagem pela grafia.
- O apelido vai ao juiz com todos os assuntos, o dono incluído, sem dizer de qual assunto é. Quando se diz, o modelo tende a concordar.
- O assunto `imported` (`topics::IMPORTED`) não vai ao juiz: diz de onde o item veio, não do que ele trata, e "itens por conferir" parece parente de qualquer assunto novo. As checagens pela grafia continuam valendo para ele.
- "Próximo" só quando o mesmo item poderia levar qualquer um dos dois assuntos; fazer parte do mesmo projeto não basta. Sem essa regra no prompt, o Haiku apontava quase todo assunto novo como próximo de dois ou três outros, e o `distinct_from` virava texto de praxe.
- Sem juiz (`NOMD_JUDGE=off`, `claude` fora do PATH, erro ou 60 s sem resposta), valem só as checagens pela grafia, e a resposta da ferramenta traz uma nota dizendo isso. `NOMD_JUDGE_CMD` e `NOMD_JUDGE_MODEL` trocam o programa e o modelo.

**Jev como alternativa** (`NOMD_JUDGE=jev`, `crates/nomd/src/judge/jev.rs`). O Jev, da TypeSafe AI, é um modelo de decisão: em vez de texto, devolve uma escolha com probabilidades. O juiz faz uma única chamada à API System One (`POST https://api.typesafe.ai/v1/systemone`, chave em `TYPESAFE_API_KEY`, modelo `jev-latest` por padrão, `NOMD_JUDGE_URL` troca o endereço). Nessa chamada vão os assuntos no `state` e duas espécies de pergunta:

- uma `choice` "qual assunto existente é o mesmo", com os assuntos como opções e mais a opção `(none)`. Vira `same_as` quando a escolhida não é `(none)` e tem probabilidade 0,5 ou mais;
- uma `noul` (sim/não) por assunto existente, "é relacionado a ponto de o mesmo item caber nos dois". Vira `close` com 0,5 ou mais.

A resposta não tem texto para interpretar. A TypeSafe cobra US$ 0,042 por milhão de tokens de entrada, e a saída é de graça. Medido em 06/12/2026 contra o Haiku, com 6 propostas no banco do projeto: os dois pegam os sinônimos claros, e o Jev leva de 0,7 a 1,2 s (o Haiku, de 7 a 8 s). O Jev é mais severo: põe como "mesmo assunto" casos que o Haiku deixa como "próximo" (ganchos × contexto). Fica assim de propósito (decisão do dono): um assunto novo precisa de um nome e de uma descrição realmente distantes dos existentes. Erros 429 e 529 têm uma nova tentativa; o resto vira a nota de "sem juiz". Os nomes e descrições dos assuntos vão para o serviço da TypeSafe, como vão para a Anthropic no caso do Haiku.

## 4. Arquitetura

Um único binário `nomd` com quatro papéis:

1. **CLI**: comandos para humano e para hooks.
2. **Servidor MCP** (`nomd mcp`): ferramentas tipadas para o agente.
3. **Gerador de contexto** (`nomd context`): chamado pelos hooks.
4. **Página de consulta** (`nomd web`): leitura para pessoas, no navegador (seção 14).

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

Implementação (`nomd_core::branch`):
- **Campos de fluxo** (`status`, `blocked_reason`, `claimed_by`, `archived`) voltam em **qualquer** item, inclusive nos mantidos: um bug criado no branch continua existindo, mas o "fechado" que o branch deu a ele volta a aberto. **Campos de conteúdo** (título, corpo, prioridade, kind, pai, `permanent`) só voltam em `task`/`debt` não permanentes.
- O valor restaurado é o `old_value` do primeiro evento do branch naquele campo. Conflito: um evento de outro lugar no mesmo campo depois disso, ou valor atual diferente do último que o branch gravou. Item criado no branch e mexido fora dele também é conflito (não é descartado).
- Os campos restaurados de um item vão num só `UPDATE`, com `closed_at`, `claimed_at` e colunas de busca recalculados; cada item, vínculo e descarte roda num savepoint: o que falhar (trigger, ciclo) vira conflito e o resto segue.
- Itens descartados em ordem de id decrescente (filhos antes dos pais). Referências e tags ficam.
- `nomd branch discard <nome>` só mostra o plano; `--yes` aplica.

Detecção como ficou:
- `branches.start_commit` guarda o HEAD da worktree na primeira escrita do branch. "Contido no base" só vale se o último commit conhecido **passou** desse ponto: um branch recém-criado a partir do base está contido nele e não foi mergeado.
- Último commit conhecido: a ponta do branch se ele existe; se não existe mais, o `commit_hash` da última sessão encerrada nele (gravado pelo `SessionEnd`). Assim um branch mergeado e apagado ainda é reconhecido.
- Base: o branch local e `origin/<base>`, se existir.
- A sugestão pelo estado do PR no `gh` ficou de fora: o `verify` roda no início de toda sessão e não deve depender de rede.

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
| `meta` | chave/valor do banco (`base_branch`, `search_version`, `topics_version`, `brief`: o resumo do projeto) |
| `items` | tarefas, débitos, decisões, notas, bugs (`kind`); status, prioridade 0–4, pai, arquivamento, `permanent`, `origin_branch`, claim, colunas `search_*` |
| `links` | `blocks`, `related`, `supersedes`, `duplicates` |
| `refs` | item → arquivo, commit, URL |
| `tags` | assuntos de cada item (um a três) |
| `topics`, `topic_aliases` | vocabulário de assuntos: nome, descrição, razões de distinção; apelidos |
| `rules` | substitui o CLAUDE.md: escopo (`global`, `project`, glob de caminho), `always`, `active`; indexada no FTS |
| `sessions` | uma linha por sessão do agente; `external_id` = `session_id` do Claude Code; resumo, próximo passo, branch, worktree, commit, fim; `context_epoch`, `context_reset_at` e `handoff_event` (seção 9.2); `taken_over_at`/`taken_over_by` (handoff assumido, seção 9.2); o rascunho (`last_prompt`, `activity_at`, `start_commit`, `start_files`, `files`, `transcript`) e quem escreveu o handoff (`handoff_source`, `summarized_at`), seção 9.2 |
| `branches` | branches não-base, seu estado e `start_commit` (HEAD na primeira escrita) |
| `events` | auditoria e base da reversão: alvo (tipo + id, sem FK; `project`/`brief` para o resumo do projeto), ação, campo, valor antigo/novo, sessão, branch, `reverted_at`. Só-anexa |
| `injections` | telemetria de contexto: o que foi injetado, de onde (`start`, `prompt`, `pulled`), por quais sinais (`signals`), pontuação, tokens, época |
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

Datas gravadas em UTC (`YYYY-MM-DDTHH:MM:SSZ`); a CLI mostra em hora local (`2026-12-05 22:07`). O servidor MCP e os hooks mantêm UTC.

Implementação:
- **`nomd verify`**: `integrity_check` (`--quick`: `quick_check`), `foreign_key_check`, `integrity-check` dos dois FTS, colunas `search_*` desatualizadas, ciclos em `blocks` e em `parent_id`, `in_progress` parado há 14+ dias, sessões sem atividade há mais de 1 dia, reservas de sessões encerradas, reservas com 3+ dias, branches a resolver, branches que receberam escrita depois de resolvidos e tags que não são assunto. Sai com erro só se sobrar `error`.
- **`--fix`** faz só o que é seguro: reconstrói a busca, encerra sessões esquecidas (liberando reservas), libera reservas de sessões encerradas, marca branches mergeados, `PRAGMA optimize`. O resto é relatado.
- **No `SessionStart`**: backup diário e `verify --quick --fix`; o que sobrar como aviso ou erro entra no contexto do agente em "needs attention" (por exemplo, perguntar ao usuário sobre um branch sumido).
- **Backup**: `VACUUM INTO` em `backups/` ao lado do banco: `daily-*` (no `SessionStart`, um por dia, guarda 7), `manual-*` (`nomd backup`, guarda 10), `pre-v<N>-*` (antes de migrar um banco que já tem dados, guarda 3).

## 8. Integração com Claude Code

Um subcomando só, `nomd hook <evento>`, lê o JSON do evento no stdin e responde em JSON no stdout (contexto em `hookSpecificOutput.additionalContext`). `nomd init --hooks` grava os quatro hooks em `.claude/settings.local.json` da worktree, sem mexer no que já está lá (outras chaves, outros hooks, ordem das chaves).

| Hook | `nomd hook …` | Ação |
|---|---|---|
| `SessionStart` | `session-start` | abre a sessão com o `session_id` do Claude Code (ou a retoma, reabrindo se tinha terminado); injeta o contexto de início (seção 9.2). Com `source: "compact"`, avança a época de contexto e reinjeta tudo |
| `UserPromptSubmit` | `prompt` | contexto da mensagem: citação `#N`, caminhos citados ou no diff do git, busca, grafo; só o que esta sessão ainda não recebeu. **Falha ruidosa mora aqui**: banco quebrado ou ausente sai com código 2 e a mensagem é barrada com o erro |
| `Stop` | `stop` | dispara a cada resposta; bloqueia (`decision: block`, pedindo `record_session`) só se a sessão escreveu no banco depois do último resumo. Respeita `stop_hook_active`, para não entrar em laço |
| `SessionEnd` | `session-end` | fecha a sessão (hora, commit do HEAD) e libera as reservas dela. Se ela não deixou handoff, o rascunho vira um, e um modelo é chamado em segundo plano para reescrevê-lo pela transcrição (seção 9.2, "Handoff automático"); o hook não espera |

Os quatro também atualizam o rascunho da sessão: a última mensagem (cortada), os arquivos mudados, o HEAD e o caminho da transcrição.

- **Falhas**: só o `UserPromptSubmit` bloqueia (código 2). Nos outros, erro sai com código 1: o Claude Code mostra ao usuário e segue.
- **Ferramentas MCP só numa sessão nova**: o Claude Code lê os servidores MCP quando a sessão começa, e os hooks na hora. Numa sessão aberta antes do `claude mcp add`, os hooks funcionam e as ferramentas não aparecem (visto em 06/12/2026 no app desktop). Por isso o preâmbulo do início e o aviso do `Stop` apontam a CLI como alternativa, inclusive para o resumo (`nomd handoff --summary … --next …`), e o `init --hooks` avisa para abrir uma sessão nova.
- **`PreCompact` não é registrado**: não injeta contexto, e o `SessionStart` com `source: "compact"` já cobre a reinjeção.
- **Sessão do hook = sessão do agente**: o Claude Code passa o `session_id` aos hooks no JSON, e o mesmo valor na variável `CLAUDE_CODE_SESSION_ID` aos processos que abre: o servidor MCP e os comandos do agente pelo Bash (não documentado; observado no Claude Code 2.1.337, no app desktop e em `claude -p`). Quem a recebe entra na sessão **aberta** com esse `external_id`: a CLI, para que o que o agente grava e lê por ela conte no `Stop` e nas métricas (`nomd context` só mostra e não entra), e o servidor MCP, a cada chamada. Sem a variável, ou se essa sessão já terminou (um `/clear` encerra uma e abre outra, e o processo do MCP continua com a variável antiga), o servidor MCP entra na sessão aberta mais recente da mesma worktree aberta por hook; sem hooks, cria a própria. A CLI fora do Claude Code não entra em sessão nenhuma.
- **Memória automática**: `nomd init --hooks` também grava `autoMemoryEnabled: false` no mesmo arquivo (documentado pelo Claude Code como desligamento por projeto), para o banco ser a única memória. `--keep-auto-memory` não mexe; um valor já presente no arquivo nunca é sobrescrito. O `~/.claude/CLAUDE.md` global continua: a documentação só garante `claudeMdExcludes` para arquivos do projeto, e as regras pessoais desta máquina valem para todos os projetos.
- **Windows**: o comando é só `nomd hook …`, resolvido pelo PATH, e funciona tanto no Git Bash quanto no PowerShell. O teste real foi no Windows 11.

Para repositórios compartilhados: AGENTS.md de uma linha apontando para `nomd context` (opcional).

Atenção: a memória automática do Claude Code (`~/.claude/projects/.../memory/`) e o `~/.claude/CLAUDE.md` global competem com o banco. A primeira é desligada por projeto pelo `init --hooks` (acima); o segundo fica.

## 9. Seleção de contexto (o diferencial)

### Sinais de relevância
- **Escopo por caminho**: arquivos no diff ou citados no pedido → regras com escopo correspondente (glob via `globset`) + itens via `refs`.
- **Texto**: BM25 sobre o pedido, em itens, regras e resumos de sessão.
- **Grafo**: item citado traz bloqueadores e pais.
- **Recência/estado**: resumo do projeto, handoffs pendentes e itens `in_progress` sempre entram.
- **Prioridade**: P0/P1 abertos ganham peso.

### 9.1 Busca textual
Cada palavra passa por: minúsculas → sem acento → junção de plurais → Snowball português.

- **Sem acento antes do radical**: o Snowball dá radicais diferentes para "configuração" (`configur`) e "configuracao" (`configuraca`); tirando o acento antes, os dois lados chegam ao mesmo radical.
- **Junção de plurais**: o Snowball não junta -ão/-ões (`sessã` ≠ `sessõ`) nem plurais em inglês (`bugs`). Regras próprias, aplicadas igualmente no índice e na consulta: -ões/-ães/-ãos → -ão; -ais → -al; -eis → -el; -ens/-em → -en; -s final cai depois de consoante (bugs) e, em palavras com mais de 4 letras, depois de a/e/o (worktrees, análises); nunca depois de u/i/s (status, vírus, lápis).
- **Consulta**: palavras soltas viram termos ligados por OR (o BM25 ordena quem casa mais palavras), sem palavras vazias (pt + en); `palavra*` busca por prefixo; `"frase entre aspas"` exige as palavras em ordem e é obrigatória. Operadores do FTS5 digitados pelo usuário nunca viram sintaxe.
- **Pesos**: título 10, corpo 1.
- **Versão da normalização**: `meta.search_version`. Ao abrir um banco com versão diferente, todas as colunas `search_*` são recalculadas e o FTS é reconstruído (`nomd reindex` força).
- Tantivy não é necessário.
- **Comparação com o PostgreSQL 18** (05/12/2026; tabela + `tsvector` + GIN + `websearch_to_tsquery`; 10 documentos e 21 consultas de vocabulário do projeto: com e sem acento, plurais, termos técnicos em inglês): `portuguese` 5/21, `unaccent`+Snowball 8/21, Hunspell pt_BR + Snowball 12/21, nomd 21/21. O Hunspell acerta a forma de dicionário em português bem escrito, mas perde quando falta acento (a palavra não está no dicionário) e em termos técnicos (bugs, commits, worktrees). Custa ~300 ms para carregar o dicionário por conexão. O conjunto de teste foi montado por nós e favorece o vocabulário deste uso.

### Orçamento
1. Resumo do projeto e regras `always = 1`
2. Handoffs pendentes, e uma linha por sessão aberta sem handoff
3. Itens por pontuação até o limite (2–4 mil tokens)
4. O que não coube: só **título + ID** (índice)

### Deduplicação
O `UserPromptSubmit` roda a cada mensagem. Não reinjeta o que já entrou nesta sessão (consulta `injections`), a não ser que o item tenha mudado depois ou que tenha havido compactação.

### Medição
- **Falta**: item puxado pelo agente com `search`/`show` sem ter sido injetado na sessão.
- **Acerto**: item injetado que depois foi alterado na sessão.
- **Ruído**: item injetado e nunca tocado.

Esses três números, por sessão, alimentam o ajuste dos pesos.

Implementação (`nomd stats`), por sessão, contando só itens injetados no início ou por mensagem:
- **acerto** (`hit`): injetado e depois alterado pela sessão;
- **lido** (`read`): injetado, não alterado, mas puxado com `show`;
- **ruído** (`noise`): injetado e nunca tocado;
- **falta** (`miss`): item que a sessão puxou ou alterou sem tê-lo recebido antes. Itens criados na sessão não contam.
- Também: tokens injetados no início e por mensagem, mensagens que receberam contexto, regras injetadas. As linhas de prontos do início não são registradas e não entram na conta.
- **Por sinal**: cada injeção grava os sinais que a trouxeram (`context::Signal`: `cited`, `path_in_prompt`, `path_changed`, `text`, `blocker`, `parent` e, no início, `always_rule`, `handoff`, `in_progress`). Os bônus de prioridade e de andamento só reordenam e não são sinais. O `stats` soma acerto, lido e ruído por sinal; um item trazido por dois sinais conta nos dois. É o que diz qual peso mexer, sem deduzir a origem pela pontuação.
- `--baseline CLAUDE.md TODO.md …` estima os tokens que os `.md` custavam por sessão, para comparar com o que o nomd injeta.

**Ajuste dos pesos com uso real**, por projeto:
1. `nomd init --hooks` na raiz e `claude mcp add --scope local nomd -- nomd mcp`.
2. Antes de importar, registrar a linha de base: `nomd stats --baseline` com os `.md` que o projeto carregava.
3. `nomd import-md <pasta>` (conferir o plano) e `--apply`. Tirar os `.md` importados do caminho do agente.
4. Trabalhar normalmente. Uma vez por semana: `nomd stats` e `nomd verify`.
5. Sinais (constantes em `crates/nomd-core/src/context.rs`):
   - ruído alto (> ~50% dos injetados) → ver na tabela por sinal de onde ele vem; baixar o peso desse sinal, ou subir o limiar (2,0) ou o mínimo da busca (razão 0,25, dois termos);
   - faltas frequentes → olhar quais itens faltaram (`nomd show`), ver qual sinal teria pego e baixar o limiar ou dar peso a esse sinal;
   - tokens por mensagem altos sem acerto → baixar o orçamento por mensagem (2 000).
6. Cada ajuste vira um commit com os números de antes e depois na mensagem.

### 9.2 Implementação

`nomd_core::context`: `Store::context_start` e `Store::context_prompt`. A CLI `nomd context [--prompt TEXTO]` mostra o que seria injetado, sem registrar nada.

**Tokens**: estimativa `caracteres / 3`, atrás do trait `TokenCounter`. Orçamento padrão: 2 500 no início, 2 000 por mensagem.

**Início de sessão**, nesta ordem: o guia de uso, resumo do projeto, regras `always`, handoffs pendentes, itens `in_progress` (com corpo), itens prontos P0/P1 (uma linha cada, sem registrar em `injections`: são índice, e uma mensagem sobre um deles ainda traz o corpo) e a contagem dos outros prontos.

**Por mensagem**, pontuação por item:

| Sinal | Pontos |
|---|---|
| `#N` citado | 100 (traz até item fechado ou arquivado) |
| caminho citado na mensagem casa com `refs` do item | 8 |
| caminho só no diff do git (`git status`, inclusive não rastreados) | 4 |
| busca: 5 × (BM25 / melhor BM25) | só se a razão ≥ 0,25 **e** o item tiver pelo menos 2 termos da mensagem (ou o único, se ela só tiver um), ou se um termo que casa estiver no título escrito como nome (duas maiúsculas ou letra com dígito: PostgreSQL, FTS5). Uma palavra comum sozinha é ruído; um nome no título diz do que o item trata |
| bloqueador aberto de item relevante | +6 |
| pai de item relevante | +4 |
| prioridade | +(4 − P) × 0,3 |
| `in_progress` | +0,5 |

Entra quem chega a 2. Tarefa/débito/bug fechados e itens arquivados só entram citados. Caminhos casam por sufixo (`store.rs` casa `crates/nomd-core/src/store.rs`); `arquivo.rs:42` vale como `arquivo.rs`.

Regras por mensagem: `always` (se ainda não entraram), regras com escopo de caminho (glob via `globset`: `src/parser/**`, `*.rs`) que casam caminho citado (8) ou do diff (4), e regras `global`/`project` achadas pela busca com o mesmo critério dos itens.

**O que não cabe** no orçamento vira índice (título + ID, até 12 linhas, depois "… e mais N") e **não** é registrado: pode entrar inteiro numa mensagem seguinte.

**Deduplicação por época**: `sessions.context_epoch` começa em 0 e avança quando a conversa perde o que foi injetado (compactação). Não se reinjeta o que já está em `injections` na sessão e época atuais, a não ser que o item ou a regra tenha mudado depois (`updated_at` posterior). O que o agente puxou com `show` também conta como já visto. E um item que a própria sessão criou na época atual, sem mudança de outra sessão depois, não lhe é injetado: o agente o escreveu, então ele já está na conversa. Uma compactação posterior à criação (`sessions.context_reset_at`) o devolve ao jogo.

**Guia de uso** (`context::GUIDE`): um texto só, no binário, que abre toda sessão e é também o `instructions` do servidor MCP. Diz onde está a memória e o fluxo de trabalho (partir do contexto ou do `ready`, `search` antes de criar, `claim` e `set_status`, registrar decisões, bugs, débitos e notas na hora com os assuntos do projeto, nunca escrever `.md` de memória, `record_session` no fim levando o que ficou dos handoffs recebidos). Fica no binário, e não no banco, para acompanhar cada versão do nomd em todos os projetos; um texto copiado para o banco no `init` envelheceria a cada mudança. São ~350 tokens fixos por sessão (1 000 caracteres), e ele entra mesmo num projeto vazio, que o `nomd stats` não conta (não vão para `injections`, como o preâmbulo de antes). Sem o hook, as `instructions` do MCP fazem o mesmo papel.

**Resumo do projeto** (`meta.brief`): o que o projeto é, a stack e onde está cada coisa; o `projectbrief.md` do Memory Bank. Um texto só, de até 2 000 caracteres (~700 tokens), porque é lido em toda sessão: o que passa disso vai para notas, decisões ou regras. Não é regra `always`: regra é instrução ("faça", "não faça"), e o resumo descreve. Cada mudança é evento (`project`/`brief`). Entra logo depois do guia e não é registrado em `injections` (é o mesmo em toda sessão). `set_brief` (MCP), `nomd brief` (CLI) e o `import-md` de um `projectbrief.md`/`overview.md` o gravam.

**Handoffs pendentes**: antes só o último handoff entrava, e com sessões em paralelo (worktrees, sessões laterais) o mais novo escondia o próximo passo de outra sessão. Agora um handoff fica pendente até ser assumido, e o início traz todos os pendentes, do mais novo ao mais antigo (o que não cabe no orçamento vira linha de índice). Um handoff é assumido quando uma sessão que o recebeu grava o próprio: quem recebe é quem teve o handoff injetado no início ou o leu pelo `ready`/`nomd handoff` (as duas leituras ficam em `injections`, alvo `session`; as métricas contam só itens). O handoff novo deve levar o que ficou pendente dos recebidos, e o guia e a descrição de `record_session` dizem isso. Uma sessão que não recebeu um handoff (aberta antes dele) não o assume: ele continua pendente ao lado do dela. `close_handoff` (MCP) e `nomd handoff --close N` fecham à mão um handoff cujo próximo passo foi feito ou abandonado. A assunção grava `taken_over_at`, `taken_over_by` (vazio quando fechado fora de sessão) e um evento `session`/`taken_over`. A migração 0007 marcou como assumido cada handoff antigo que tinha um mais novo depois dele (até então cada sessão só recebia o último).

**Handoff automático**: o handoff só existia se o agente chamasse `record_session`. O `Stop` cobra uma vez, e só se a sessão escreveu no banco; uma sessão que esquece, que o usuário fecha antes, ou que cai, não deixava nada. Agora cada sessão tem um rascunho, um cache do handoff que os hooks atualizam enquanto ela anda:

- **O que o rascunho guarda** (colunas de `sessions`, migração 0008): a última mensagem do usuário, cortada em 300 caracteres (só a última: as mensagens podem ter texto sensível, e a transcrição já guarda o resto); os arquivos mudados no git no início da sessão e agora (a diferença é o que ela mexeu; um arquivo que já estava sujo e foi mexido de novo escapa); o HEAD no início e agora; o caminho da transcrição do Claude Code; a hora da última atividade. É telemetria, sem evento. O resto vem dos eventos da sessão: itens criados, mudados e fechados, reservas, e escritas que não são de item (regras, assuntos, resumo do projeto).
- **No fim** (`close_session`, chamado pelo `SessionEnd` e pelo `verify --fix`): se a sessão não deixou handoff e fez alguma coisa (escreveu no banco, mudou arquivo ou fez commit), o rascunho vira o handoff, com `handoff_source = 'draft'`. Ele é pendente como os outros e é assumido do mesmo jeito. O próximo passo do rascunho é continuar o que ela ainda reservava e conferir se o último pedido terminou. Uma sessão que só respondeu perguntas não deixa handoff (seria ruído em todo início); o rascunho fica no banco. O handoff do agente nunca é trocado; um automático é refeito se a sessão, retomada, escrever de novo. Um handoff automático não assume os que a sessão recebeu: eles continuam pendentes ao lado dele.
- **O modelo**: logo depois, o hook abre `nomd summarize-session N` como processo separado e não espera (no Windows, fora do job object do hook quando possível, para sobreviver ao fechamento do Claude Code). Ele chama o Claude Code isolado como o juiz de assuntos (seção 3), Haiku por padrão, com o rascunho e a conversa da transcrição: texto do usuário e do assistente, cada chamada de ferramenta em uma linha, sem resultados de ferramenta, sem pensamento, sem subagentes; a primeira mensagem e as últimas até 24 mil caracteres (~8 mil tokens, cerca de US$ 0,01). A resposta (`done`, `next`) troca o rascunho e vira `handoff_source = 'model'`, só se ninguém gravou um handoff nesse meio-tempo. Uma vez por sessão (`summarized_at`); cada tentativa deixa uma linha em `summary.log`, ao lado do banco. `NOMD_SUMMARY=off` desliga (fica o rascunho); `NOMD_SUMMARY_CMD` e `NOMD_SUMMARY_MODEL` trocam o programa e o modelo.
- **Queda**: sem `SessionEnd`, a sessão fica aberta. O `verify --fix` do início de sessão fecha a que ficou um dia sem atividade (antes contava desde o início, e fechava sessões longas e vivas), e o fechamento faz o handoff do rascunho. O mesmo início dispara o modelo para os handoffs de rascunho que ainda não passaram por ele.
- **Sessões abertas**: as outras sessões abertas sem handoff (em paralelo, ou caídas e ainda não fechadas) aparecem no início, no `ready`, no `nomd handoff` e na página web, uma linha cada: itens em que mexeram, quantos arquivos, o último pedido. Não são registradas em `injections`.
- **Marcação**: o handoff automático sai como "automatic" (rascunho ou transcrição) no início, no `ready`, no export e na página, e o guia diz que é uma pista a conferir, não um registro.

**Resumo pendente**: `sessions.handoff_event` guarda o último evento coberto pelo resumo; o `Stop` só bloqueia se a sessão tem evento (fora os da própria sessão) depois dele.

**Teste real** (05/12/2026; Claude Code 2.1 em modo `-p` com o Haiku, Windows 11, projeto de teste com `nomd init --hooks` e MCP pelo `--mcp-config`):
- Sessão 1, pedido "Corrija o problema do BOM em src/parser.rs": o início trouxe a regra `always` (o agente respondeu em português), a mensagem trouxe o bug #1 com o corpo e a regra `src/**` "toda mudança no parser precisa de teste" (o agente escreveu 4 testes e citou a regra). Reservou o #1, registrou o resumo por conta própria; o `Stop` rodou e não precisou bloquear. O `SessionEnd` fechou a sessão com o commit e liberou a reserva. Uma linha só em `sessions`: o MCP entrou na sessão do hook. 15 turnos, US$ 0,014.
- Sessão 2, pedido "crie um item de dívida e responda só 'ok'": o início trouxe o resumo da sessão 1. O agente criou o item e tentou parar; o `Stop` bloqueou, o agente chamou `record_session` e o segundo `Stop` passou. 6 turnos, US$ 0,007. Custo do bloqueio: um turno a mais, e a resposta final virou o aviso do resumo em vez do "ok".
- O teste achou um bug: a saída do `git status` era aparada e o primeiro caminho perdia uma letra (` M src/parser.rs` → `rc/parser.rs`), então o diff não trazia nada. Corrigido, com teste em repositório git real.

## 10. Servidor MCP

`nomd mcp`, com `rmcp` 3.12 sobre stdio. 19 ferramentas, que chamam as mesmas operações do núcleo que a CLI e devolvem o mesmo texto (`nomd_core::render`):

| Ferramenta | Função |
|---|---|
| `ready` | **ponto de partida**: resumo do projeto, handoffs pendentes e itens prontos. Sem hooks, é o único jeito de uma sessão nova vê-los; os handoffs lidos contam como recebidos |
| `create_item` | kind, título, corpo, prioridade, pai, arquivos, tags, `permanent` |
| `update_item` | campos, `clear_parent`, `add_files`, `add_tags`, `remove_tags` (aplicado antes de `add_tags`) |
| `set_status` | `blocked` exige motivo; respeita triggers |
| `link` | cria ou remove (`remove`) vínculo; checa ciclo |
| `claim` | reserva atômica para a sessão (`session-<id>`), ou libera (`release`) |
| `list_items` | filtro por status, kind, assunto (ou apelido) |
| `search` | FTS da seção 9.1 |
| `show` | item completo; registra `injections` com origem `pulled` |
| `record_session` | resumo + próximo passo; assume os handoffs pendentes que a sessão recebeu |
| `close_handoff` | fecha à mão um handoff pendente |
| `set_brief` | troca o resumo do projeto |
| `list_rules` / `create_rule` / `set_rule_active` | gestão de regras |
| `list_topics` / `create_topic` / `update_topic` / `merge_topic` | vocabulário de assuntos (seção 3) |

- **Uma sessão por processo**: na primeira chamada de ferramenta (não no `initialize`, para não criar sessão em verificação de saúde) o servidor entra na sessão que os hooks abriram para a worktree (seção 8) ou, sem hooks, cria a própria; todo evento dele leva esse `session_id`.
- **Branch lido a cada escrita**: o processo dura a sessão inteira e o branch pode mudar.
- **Ids flexíveis**: ids aceitam número ou texto (`12`, `"12"`, `"#12"`), e `id` aceita os apelidos `item`/`item_id`; o schema continua dizendo inteiro. Motivo: no teste real o Haiku errou o `claim` duas vezes assim (`item`, `"1"`).
- **Recusas viram erro de ferramenta** (`isError: true`) com a mensagem do núcleo ou do banco, para o agente ler e corrigir. Erro de protocolo só para falha de infraestrutura.
- **Falha ruidosa**: sem banco, `nomd mcp` sai com erro no stderr antes de servir, e nada vai para o stdout.
- **Custo de contexto medido**: a lista de ferramentas (`tools/list`) tem ~11 KB (~3,7 mil tokens por sessão) com 19 ferramentas, mais as instruções do servidor; com 13 eram ~6,9 KB.
- **Teste real** (05/12/2026; Claude Code em modo `-p` com o Haiku, só o MCP do nomd permitido, pedido em linguagem natural sem citar ferramentas): a sessão 1 começou pelo `ready`, buscou antes de criar, registrou decisão (`permanent`), débito, tarefa com 3 subtarefas e bloqueios em ordem, e fechou com `record_session` (22 turnos, US$ 0,014). A sessão 2 leu o resumo no `ready`, reservou o próximo item, liberou a reserva quando não pôde escrever código e registrou o resumo dela (11 turnos, US$ 0,008). Nenhuma tentativa de escrever `.md`.

## 11. Comandos da CLI

```
nomd init [--hooks [--keep-auto-memory]]  # cria o banco; --hooks grava os hooks (e desliga a memória automática) em .claude/settings.local.json
nomd add / ls / ready / show / status / link / unlink / search / reindex
nomd brief [--set T | --file F | --clear]  # resumo do projeto
nomd rule add|ls|on|off      # regras
nomd topic ls|add|update|merge  # vocabulário de assuntos (add pede --seen <topics_version>)
nomd tag <id> [--add T] [--remove T]  # troca as tags de um item; --remove aceita tag antiga que não é assunto
nomd handoff [--close N]     # handoffs pendentes; --close fecha o da sessão N
nomd handoff --summary … --next …   # grava o desta sessão (o record_session do MCP)
nomd context [--prompt TXT]  # mostra o contexto de início ou de uma mensagem (não registra)
nomd hook <evento>           # entrada dos hooks: session-start|prompt|stop|session-end (JSON no stdin)
nomd summarize-session <N>   # handoff automático da sessão N pela transcrição (os hooks o abrem em segundo plano)
nomd mcp                     # servidor MCP (stdio)
nomd release <id>            # libera a reserva de um item
nomd stats [--baseline .md…] # métricas de contexto por sessão (seção 9)
nomd verify [--fix] [--quick] # integridade + invariantes + branches a resolver (seção 7)
nomd branch ls|merged|discard # seção 5; discard mostra o plano, --yes aplica
nomd backup [--list]         # VACUUM INTO com rotação
nomd export [-o arquivo]     # texto determinístico para revisão/git (nunca relido)
nomd import-md <arq|dir> [--apply]  # migra .md antigos para o banco (sem --apply só mostra)
nomd web [--port N]          # página local só de leitura em 127.0.0.1 (seção 14); padrão 7700, 0 = porta livre
```

`import-md` decide pelo nome do arquivo: `CLAUDE`/`AGENTS`/`rules` → regras `always` (uma por item de lista ou parágrafo); `TODO`/`backlog`/`roadmap`, `debt`, `bug` → um item por linha de lista (`[x]` ou seção "feito/done" fecham; aninhamento vira subtarefa); `decision`/`adr` → uma decisão por seção; `HANDOFF`/`progress`/`status` → resumo de uma sessão passada (a seção "próximo passo" vira o próximo passo), que o `ready` e o início de sessão mostram; `brief`/`overview` (o `projectbrief.md` do Memory Bank) → o resumo do projeto, se ainda não houver um e couber no limite, senão uma nota; o resto → uma nota por seção. Caixas de seleção viram tarefas em qualquer arquivo. Tudo leva a tag `imported` e a referência ao arquivo; importar de novo não duplica (mesmo kind e título, mesmo texto de regra). Diretórios: só os `*.md` do nível, sem README/CHANGELOG/LICENSE/CONTRIBUTING. Os `.md` nunca são alterados.

## 12. Custos aceitos ao eliminar o .md

- Diff de regras no git deixa de ser legível → `nomd export`.
- Edição humana exige CLI.
- Outro agente/pessoa sem o binário não vê nada → AGENTS.md de uma linha se necessário.
- O banco fica fora do Git → não viaja entre máquinas sozinho; `export` resolve a leitura, sincronização fica fora da v1.

## 13. Camadas, na ordem em que foram construídas

1. **Núcleo**: esquema, migrações por `user_version`, regras de consistência, eventos com branch, CLI mínima.
2. **Busca em português** (seção 9.1).
3. **Servidor MCP** (seção 10).
4. **Contexto e hooks** (seções 8 e 9.2).
5. **Robustez e branches**: `verify`, `backup`, `export`, `import-md`, reversão de branch (seções 5, 7 e 11).
6. **Medição** (`nomd stats`, seção 9) e ajuste dos pesos com uso real.
7. **Distribuição**: README em inglês, crates.io, binários por GitHub Actions (`.github/workflows`).

O que está em andamento e o que falta fica no banco do nomd deste repositório, não aqui.

## 14. Página de consulta (`nomd web`)

O banco tirou os `.md` do caminho do agente, mas a pessoa perdeu o jeito fácil de ler a memória: a CLI mostra uma lista por vez, e o `nomd export` é um texto corrido. `nomd web` serve uma página local que reproduz a leitura dos arquivos que o nomd substitui, com filtros.

**Visões.** Cada uma faz o papel de um arquivo:

| Página | Faz o papel de | Conteúdo |
|---|---|---|
| `/` (Start) | o que se lia no início | resumo do projeto, regras `always`, handoffs pendentes, sessões abertas (se houver), itens em andamento com corpo, itens bloqueados por fora, prontos |
| `/rules` | AGENTS.md / CLAUDE.md | regras agrupadas: sempre, `project`/`global` (achadas pela busca), por caminho; inativas com a caixa marcada |
| `/handoff` | HANDOFF.md | handoffs pendentes (todos, os automáticos marcados), sessões abertas sem handoff com o rascunho até agora, e assumidos (os das últimas sessões, com quem assumiu), do mais novo ao mais antigo; filtro por branch |
| `/items` | o resto | todos os itens, filtrados |
| `/ready` | TODO.md | a view `ready` |
| `/items?kind=…` | decisões, débitos, notas… | a lista filtrada por tipo |
| `/item/N` | — | item completo: corpo, assuntos, referências, vínculos, filhos e o histórico de eventos (o mais novo primeiro; revertidos riscados) |
| `/topics` | — | vocabulário de assuntos com descrição, apelidos e contagem por status (cada número leva à lista) |

No menu ficam Start, Rules, Handoff, Items e Topics. Ready e os tipos (Tasks, Bugs, Debts, Decisions, Notes) são visões dos itens: aparecem como abas embaixo do menu quando se está em Items, numa página de tipo ou num item, e não como entradas soltas no menu.

Filtros de `/items`: texto (a busca da seção 9.1, ordenada por relevância), tipo, status, prioridade, assunto (apelido acha o assunto), branch de origem, incluir fechados, incluir arquivados e ordem. Sem status marcado, valem os abertos, como no `nomd ls`. Os filtros são aplicados em Rust sobre a lista do núcleo, depois da busca; o banco de um projeto tem dezenas a centenas de itens, e isso evita uma segunda forma de montar consulta. `#N` em qualquer texto vira link para o item.

**Só leitura, de verdade.** O banco é aberto com `SQLITE_OPEN_READ_ONLY` (`Store::open_read_only`): qualquer escrita falha no próprio SQLite, não só por disciplina do código. Por isso a página:

- não migra nem reindexa: se o esquema ou a versão da normalização da busca não forem os deste binário, recusa abrir e manda rodar outro comando uma vez (migrar e reindexar são escritas);
- não entra em sessão nem grava `pulled` em `injections`, mesmo rodando dentro de uma sessão do Claude Code: ler pela página não é o agente puxando item e não pode mexer nas métricas da seção 9;
- não muda o caminho único de escrita (seção 4): editar continua sendo pela CLI e pelo MCP.

Cada consulta é uma leitura em modo WAL, sem transação longa: a página vê na hora o que o servidor MCP grava e não o atrapalha.

**HTTP só com a biblioteca padrão.** Sem crate de servidor: `TcpListener` em `127.0.0.1`, só `GET` e `HEAD`, uma thread por conexão (o navegador abre conexões ociosas de antemão, e uma delas não pode travar as outras; o `Store` fica atrás de um `Mutex` e só é pego depois que o pedido chegou), pedido de até 16 KiB e 10 s de prazo. Uma página local para uma pessoa não precisa de mais, e o binário não ganha dependência.

**Segurança de servidor local.** Ligado só no loopback. Mesmo assim, uma página de outro site aberta no navegador poderia apontar um nome dela para 127.0.0.1 e ler a memória (DNS rebinding); por isso só são atendidos pedidos com `Host` `127.0.0.1:<porta>` ou `localhost:<porta>`. Todo texto do banco é escapado. As respostas levam `Content-Security-Policy` sem script nenhum (só o CSS embutido), `frame-ancestors 'none'`, `nosniff`, `no-referrer` e `no-store`.

**HTML gerado no servidor, sem JavaScript.** Filtros são formulários `GET`: toda visão é uma URL (dá para guardar e voltar), e o teste da página é chamar a função de rota e olhar o HTML. CSS embutido no binário, com tema claro e escuro pelo `prefers-color-scheme`. O texto da página é em inglês, como a CLI e o MCP; o conteúdo dos itens fica como foi escrito. Horas em hora local, como na CLI.

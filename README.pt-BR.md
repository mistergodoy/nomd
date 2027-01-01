# nomd

[English](README.md) · **Português (Brasil)**

**Um gerenciador de contexto para agentes de IA que programam.** O nomd guarda
a memória do projeto (regras, tarefas, bugs, decisões, notas, handoffs) num
banco SQLite e decide, mensagem a mensagem, o que o agente vai ver, dentro de
um orçamento de tokens.

Os agentes guardam a memória em markdown: `CLAUDE.md` / `AGENTS.md` para as
regras, `TODO.md` para as tarefas, `HANDOFF.md` ou `progress.md` para "onde
parei", um arquivo de notas para decisões e dívida técnica. É usar `.txt` como
banco de dados:

- **sem esquema**: cada sessão escreve do seu jeito;
- **sem integridade**: estados contraditórios, o mesmo item em três arquivos;
- **sem consulta**: para saber o que está bloqueado, o agente lê tudo;
- **sem atomicidade**: uma sessão que morre no meio deixa um arquivo pela
  metade;
- **sem seleção**: um arquivo entra inteiro ou não entra, então o contexto
  cresce com o projeto, em toda sessão, seja relevante ou não.

Guardar a memória é a metade fácil. A outra metade é escolher o que entra na
conversa, e é em torno disso que o nomd foi construído:

- **relaciona**: os itens se ligam entre si (`blocks`, relacionado, pai e
  filhos) e aos arquivos de que tratam, então "o que dá para fazer agora" e
  "o que esta mudança afeta" são consultas, não leitura;
- **pesa**: um `#12` citado, um caminho de arquivo na mensagem, um arquivo no
  diff do git, uma coincidência de texto, os bloqueios e os pais, cada um
  pontua; a prioridade e o trabalho em andamento só ordenam o que passou;
- **seleciona**: a cada mensagem, o que passa do limiar entra, até 2.000
  tokens, nunca duas vezes na mesma janela de
  contexto; o que só as palavras ou o diff trouxeram passa antes por um juiz
  de relevância;
- **lembra quando**: cada item, mudança, sessão e injeção tem a sua hora, a
  sua sessão e a sua branch, e cada mudança guarda o valor de antes e o de
  depois;
- **mede**: tudo o que é injetado fica registrado, com o motivo de ter vindo
  e se o agente usou, para a seleção ser ajustada com números.

O nomd é uma CLI, um servidor MCP para o agente e hooks do Claude Code sobre
esse banco. Funciona melhor com o **Jev, da TypeSafe AI**, como juiz de
relevância (veja [O juiz de relevância: Jev](#o-juiz-de-relevância-jev)): sem
chave, a seleção é só mecânica.

> Estado: inicial (0.4). Construído e usado no próprio repositório. O piloto
> nele terminou em 25/12/2026, e o agente não tocou na maioria dos itens que o
> nomd entregou: as taxas estão em [Números até agora](#números-até-agora).

> [!TIP]
> **Já usa `CLAUDE.md`, `TODO.md` e outros arquivos markdown?**
> Depois do [início rápido](#início-rápido-claude-code), siga
> [Migração do markdown para o banco](#migração-do-markdown-para-o-banco):
> o agente lê cada arquivo e leva o que ele diz para o banco.

## Como funciona

![Seu agente pelo MCP, você pela CLI e pela página web, e o harness pelos hooks chegam todos ao nomd-core, o único caminho de escrita, que guarda o banco SQLite state.db do repositório.](docs/images/architecture.pt-BR.svg)

- **Um banco por repositório**, em `<git-common-dir>/nomd/state.db`: dentro do
  `.git`, compartilhado por todas as worktrees, nunca commitado. Fora do git:
  `.nomd/state.db`, na pasta ou na mais próxima acima que tenha um (`nomd
  init` numa subpasta desse projeto recusa criar um segundo). Um projeto que
  começou fora do git e virou repositório continua usando o seu
  `.nomd/state.db`: `nomd init --hooks` (ou `--harness`) ali instala sobre
  ele. `--db` / `NOMD_DB` trocam o caminho (`NOMD_DB` vazio
  conta como não definido). A sessão que passa para outra worktree, ou para
  um repositório aninhado no projeto (um submódulo, um clone em `vendor/`),
  segue no banco dela: os hooks a acompanham, o `nomd` que o agente dela
  roda também (ele tem a sessão em `CLAUDE_CODE_SESSION_ID`), e o que ela
  grava pelo servidor MCP leva a branch da worktree em que ela está. Uma
  pessoa no terminal dentro do aninhado fica com o banco dele, ou recebe o
  pedido de `nomd init`. Um banco no caminho para cima que não se lê, ou
  que continua ocupado, pode ser o da sessão: o hook ou o comando falha e
  diz qual é, em vez de trabalhar no do aninhado ou pedir `nomd init`.
  Também uma pasta no caminho para cima que não se lê, onde o nomd não
  sabe dizer se há um banco, quando vem antes do banco escolhido (o da
  sessão; para uma pessoa, o da própria pasta) na ordem de precedência:
  uma depois dele não importa; o `nomd init` ali falha do mesmo jeito. Um
  `.git` que o git não toma por repositório (vazio, uma cópia sem o `HEAD`)
  é pasta comum também para o nomd, com o git e sem ele. O ambiente do git
  conta como conta para o git: com `GIT_OBJECT_DIRECTORY` definida, um
  `.git` sem `objects` próprio (criado com ela) é de repositório enquanto
  a pasta que ela nomeia existe; onde `GIT_DIR`, `GIT_WORK_TREE` ou
  `GIT_COMMON_DIR` definem o repositório, o hook antes de cada ferramenta
  pergunta ao git em vez de ler as entradas `.git`.
- **Um único caminho de escrita.** O agente nunca roda SQL. As ferramentas MCP
  e a CLI chamam as mesmas operações do núcleo; cada uma é uma transação
  `BEGIN IMMEDIATE` que valida, grava e acrescenta um evento (quem, qual
  sessão, qual branch).
- **Itens** são tarefas, bugs, dívida técnica, decisões e notas, com status,
  prioridade, pai, ligações `blocks` / `relates` (ciclos recusados; só uma
  tarefa, um bug ou uma dívida bloqueiam, já que uma decisão ou nota nunca
  termina), arquivos
  de que tratam, tags, claims (qual sessão está trabalhando nele) e um prazo
  opcional, recorrente se tiver período (`nomd due 2 2026-12-13 --every 7`;
  depois da revisão, `nomd due 2 --reviewed` avança o prazo e mantém a
  recorrência). **Regras** substituem o `CLAUDE.md`: as `always` entram em
  toda sessão, as outras quando combinam com a mensagem. **Sessões** levam o
  handoff: o que foi feito e o próximo passo. Um handoff fica pendente até que
  uma sessão que o recebeu grave o seu, então sessões em paralelo não escondem
  os próximos passos umas das outras; uma sessão numa branch lateral só
  assume os handoffs dessa branch. Um **brief do projeto** curto (o que é o
  projeto, a stack, onde fica cada coisa) abre toda sessão, e abaixo dele o
  **objetivo**: aonde o projeto quer chegar, nas suas palavras. Uma decisão
  nova que diverge dele vai para você como pergunta (veja Contradições,
  abaixo).
- **Busca** que funciona em português e em inglês: sem acentos, plurais
  reduzidos, substantivos em -ção juntos do verbo, radicais do Snowball, sobre
  o FTS5 do SQLite com BM25. Sem
  tokenizador próprio, então o arquivo abre em qualquer ferramenta de SQLite.

### Contexto selecionado a cada mensagem

Os hooks do Claude Code rodam `nomd hook <evento>`:

![Uma sessão: SessionStart, depois cada turno com UserPromptSubmit, PreToolUse e Stop, e por fim SessionEnd. Em volta de uma compactação, PreCompact e SessionStart de novo; em volta de um subagente, SubagentStart e SubagentStop.](docs/images/session.pt-BR.svg)

O que cada hook faz, em detalhe (clique para abrir):

<details>
<summary><b>SessionStart</b>: abre a sessão e traz o contexto dela</summary>

Abre a sessão; injeta um guia curto de como trabalhar com o nomd, a hora atual
(local e UTC) e o que está vencido ou vence em até 3 dias, o brief do projeto,
as regras `always`, os handoffs pendentes com a idade de cada um, uma linha
por outra sessão aberta, o que está em andamento ou esperando e desde quando,
a lista do que fazer (uma linha cada) e quais itens esperam por outro, tudo
inteiro: o brief e os handoffs pendentes dividem um orçamento de 3.500 tokens
conferido na gravação (handoff ou brief que passaria dele é recusado, e o
handoff automático é cortado até caber, ou gravado já fechado quando sobra
pouco espaço; a branch descartada devolve os handoffs de outras branches que
fechou mesmo passando dele), então nada gravado é cortado na leitura; só as
listas de títulos têm espaço próprio, e uma linha avisa quando são cortadas.

O texto inteiro fica abaixo dos 10.000 caracteres que o Claude Code repassa
inteiros (acima disso o agente recebe só o caminho de um arquivo e os 2.000
primeiros): as listas de títulos cedem primeiro, e a peça gravada que ainda
não couber fica de fora inteira e nomeada (as oito primeiras de cada tipo pelo
id, depois quantas mais, se houver), para o `todo` (brief, handoffs) ou a
próxima mensagem (regras) trazerem.

Depois de uma compactação, abre uma janela de contexto nova, em que tudo pode
vir de novo: antes de abrir qualquer banco, marca a compactação ao lado de
cada um em que pode trabalhar (o da sessão pode estar ocupado, ou ser outro
acima ou abaixo dele) e de cada um em que a sessão trabalhou, achado ou não de
onde ela está agora (o de um repositório aninhado de onde ela saiu, em que o
servidor MCP dela fica), para que, se falhar antes de chegar lá, o que da
sessão chegar primeiro a cada banco abra a janela nele: outro hook dela (o da
mensagem, o de antes das ferramentas do nomd ou o de antes dos comandos de
shell, qualquer outro), o servidor MCP na chamada
seguinte ou o nomd que o agente roda.

Os bancos em que uma sessão trabalhou ficam anotados fora deles, um arquivo
pequeno por sessão e banco, na pasta do nomd do usuário (`NOMD_STATE_DIR`; por
padrão `%LOCALAPPDATA%\nomd` no Windows, `$XDG_STATE_HOME/nomd` ou
`~/.local/state/nomd` nos outros): cada processo da sessão anota o banco que
abre antes de entregar algo dele. Enquanto o início roda, a marca dele também
fica ali, uma por início, para a primeira mensagem esperar por ele (veja
`UserPromptSubmit`); ela só sai depois que a saída do início foi escrita.

Cada compactação abre uma janela só, seja qual for quem toma a marca; marcas
que não se leem fazem falhar o hook (o da mensagem bloqueia) e a chamada, em
vez de deixá-los seguir numa janela que a conversa pode ter perdido.

O backup diário e as checagens demoradas do `nomd verify --quick --fix`
(integridade, índice de busca, branches, worktrees, segredos) rodam depois,
num processo em segundo plano, para o início não esperar por eles
(`NOMD_UPKEEP=wait` faz esperar); o que não puderam reparar vai para a seção
"precisa de atenção" do início seguinte, com o que as checagens rápidas do
próprio início acharam.

</details>

<details>
<summary><b>UserPromptSubmit</b>: traz o que a mensagem pede</summary>

Pontua os itens contra a mensagem: `#12` citado (100), caminho de arquivo na
mensagem (8), arquivo no diff do git (4), busca de texto (até 5), mais
bloqueios e pais. Injeta o que passa do limiar (2), o urgente e o em andamento
primeiro, até 2.000 tokens, nunca o mesmo item duas vezes numa janela de
contexto (recomeça depois de uma compactação).

O que só a busca de texto ou o diff trouxe passa antes por um juiz de
relevância (abaixo). Um banco quebrado bloqueia a mensagem em vez de deixar o
agente trabalhar às cegas.

Um início ainda rodando quando chega a primeira mensagem (o aplicativo desktop
do Claude Code a manda depois de uns 5 s) é esperado: um início que termina
antes do hook da mensagem ainda chega à primeira requisição, e um que termina
depois dele ficaria retido até o turno seguinte. A mensagem espera até 10 s o
início decidir se entrega o contexto, e mais 3 s para um que entrega
escrevê-lo; um que não decidiu até lá não entrega nada e não registra nada
como entregue, e deixa o turno da mensagem em paz. Quem decide entre os dois é
o primeiro a tomar a decisão do início (um arquivo criado só se ainda não
existe), nunca o relógio.

Se o início não chegou à conversa (o hook `SessionStart` falhou, estourou o
tempo ou não foi mais esperado), a mensagem seguinte avisa, uma vez, e aponta
o `todo`, que traz o guia, o brief, os handoffs e a linha sobre os arquivos
markdown a converter que a conversa não recebeu. Um início que só consegue
registrar o contexto depois desse aviso (a mensagem não achou nenhum rodando)
também não entrega nada: o Claude Code o mostraria um turno atrasado. Uma
retomada que começa depois do aviso entrega o início como sempre. Um aviso
cujo hook terminou antes de escrevê-lo é dito de novo pela mensagem seguinte.

O juiz de relevância responde dentro do que sobra dos 30 s do hook àquela
altura, contados do começo do hook, então uma espera longa (pelo início, pelo
banco ou pelo git) corta o tempo do juiz, nunca o do hook; com menos de 5 s
sobrando quando o juiz seria chamado, a mensagem segue sem ele.

Mensagem que o próprio Claude Code escreve (o relatório de um subagente, a
notificação de uma tarefa em segundo plano) não recebe nada.

</details>

<details>
<summary><b>Stop</b>: pede o handoff</summary>

Se a sessão mudou o banco ou commitou depois do último handoff, pede ao agente
que chame `record_session` antes de parar. Uma vez. O que um subagente ainda
rodando gravou só conta quando ele termina. Commit ou arquivo mudado entre os
turnos dela (por outra sessão na mesma pasta, ou por você) não é da sessão. O
Claude Code não dá um turno ao agente antes de um `/clear`, então o handoff
precisa estar em dia ao fim de cada turno.

</details>

<details>
<summary><b>PreCompact</b>: prepara o resumo de uma compactação</summary>

Antes de uma compactação (manual ou automática), diz ao resumo quais itens do
nomd a conversa tem, com o estado atual de cada um: citá-los pelo número com o
que o trabalho precisava, sem reconstruí-los a partir de versões antigas ou
das mudanças enviadas depois. O nomd os manda de novo depois da compactação.

</details>

<details>
<summary><b>PreToolUse</b>: diz quem chama, e traz as regras de um comando</summary>

Nas ferramentas MCP do próprio nomd: registra qual conversa faz a chamada, e
de qual pasta, para o servidor MCP trabalhar nela e na branch da worktree em
que ela está, não na da pasta em que o servidor começou.
O processo dele sobrevive a um `/clear`, depois do qual o Claude Code segue em
outra sessão, e outra conversa na mesma worktree pode ter começado nesse
meio-tempo.

O subagente divide a sessão e o servidor MCP com o agente que o lançou, mas
não a conversa; assim cada subagente recebe inteiros os itens que ainda não
viu, mesmo que a conversa principal já os tenha.

Roda também antes de cada comando de shell (as ferramentas `Bash`,
`PowerShell` e `Monitor`), o que custa cerca de 21 ms por comando no
Windows: traz as regras que o comando
dispara e registra de qual conversa é cada `nomd` do comando, para que o
`nomd` que um subagente roda no shell também conte como dele (o shell só
conhece a sessão).

</details>

<details>
<summary><b>SubagentStart</b>: orienta um subagente</summary>

Dá ao subagente um guia curto do nomd: a conversa dele começa sem o contexto
da sessão, ele faz claim do que muda e deixa o handoff para o agente que o
lançou.

</details>

<details>
<summary><b>SubagentStop</b>: libera os claims do subagente</summary>

Libera os claims que o subagente ainda segura. Um subagente faz claim como
`session-N/<agente>`, então dois subagentes da mesma sessão não pegam o item
um do outro; o `nomd stats` conta os subagentes à parte.

</details>

<details>
<summary><b>SessionEnd</b>: fecha a sessão</summary>

Fecha a sessão com o commit em que ela terminou e libera os claims. Se ela não
deixou handoff, o nomd escreve um a partir do rascunho da sessão (abaixo), e
um modelo o reescreve a partir da transcrição, em segundo plano.

</details>

Todo hook, menos o `PreToolUse`, o `SubagentStart` e o `SubagentStop`, também
mantém um **rascunho** da sessão: a última mensagem do usuário (cortada),
os arquivos alterados, o commit e o que ela gravou no banco. Uma sessão
que termina sem `record_session`, ou que morre, ainda deixa
um handoff pendente, marcado como *automático*: primeiro a partir do
rascunho, depois resumido pelo Haiku a partir da transcrição (cerca de
US$ 0,01, fora da sessão; `NOMD_SUMMARY=off` fica só com o rascunho). Uma
sessão que só respondeu perguntas não deixa nenhum. Retomada, uma sessão com
handoff automático ganha um novo quando termina de novo se escreveu no banco,
commitou ou mudou arquivos desde ele; senão, o antigo fica. Quando o brief e os
handoffs pendentes deixam menos espaço que 200 caracteres de cada parte, o
handoff automático é gravado inteiro, mas já fechado: fica na página web,
e o início só nomeia a sessão, numa linha, enquanto os que ocuparam o espaço
estão pendentes.

![O que você apontou (um item citado, um caminho de arquivo, uma palavra que aciona regra) entra sem juiz; o que só a busca de texto ou o diff do git trouxe precisa de pontuação 2 e do juiz de relevância. Bloqueios e pais vêm junto, e tudo cabe num orçamento de 2.000 tokens.](docs/images/selection.pt-BR.svg)

Palavras são um sinal fraco: "continuar" casa com todo item que diz
"continua", e duas palavras comuns do projeto casam com metade do banco.
Então as entradas que só a busca de texto ou o diff do git trouxeram vão para
um **juiz de relevância**, com a mensagem e o handoff mais recente, e só as
que ele diz que o agente precisa são injetadas. Um `#12`, ou um caminho que o
usuário escreveu e que no máximo quatro itens abertos citam, nunca é julgado
(veja [Apontando um item para o agente](#apontando-um-item-para-o-agente-escreva-12)).
Por padrão o juiz é o Jev, da TypeSafe AI (`TYPESAFE_API_KEY`, veja
[O juiz de relevância: Jev](#o-juiz-de-relevância-jev)), uma pergunta de sim
ou não por entrada, aceitas a partir da probabilidade 0,6, cerca de meio
segundo por mensagem (veja [Números até agora](#números-até-agora));
`NOMD_RELEVANCE=claude` usa o Haiku pela CLI do Claude Code (3 a 6 segundos),
e `off` mantém a seleção mecânica. Sem resposta de um juiz, os pontos de um
arquivo são divididos entre os itens abertos que o citam, então um `README.md`
citado por uma dúzia não traz nenhum deles sozinho. Se o juiz falha ou estoura
o tempo, vale essa seleção, e o agente é avisado uma vez por conversa, com o
motivo, para repassar a você; as entradas que entraram sem filtro ficam marcadas
`judge_failed`, e o `nomd stats` conta as mensagens em que ele falhou. A
mensagem (com uma chave que houver nela mascarada como `[secret: <tipo>]`,
pelo hook e pelo `nomd context --prompt`), o handoff e o começo de cada
candidata vão para esse provedor.

`nomd context --prompt "<mensagem>"` mostra o que uma mensagem injetaria, sem
gravar nada; `--judge compare` mostra o que o Jev e o Haiku aceitam cada um, e
quanto tempo levaram. `--judge jev` ou `claude` roda esse juiz, com o modelo
que o `NOMD_RELEVANCE_MODEL` dá a ele quando o `NOMD_RELEVANCE` o escolhe, e
falha quando ele não está disponível.

### Branches e worktrees

Toda escrita grava a sua branch. Quando uma branch é mergeada, as escritas
dela simplesmente ficam. Quando ela é **descartada**, o trabalho dela é
revertido no banco também:

```
nomd branch ls                 # branches com escritas, e se o git diz merged / gone
nomd branch discard feat-x     # simulação: o que seria revertido, mantido ou daria conflito
nomd branch discard feat-x --yes
```

Enquanto a branch não é mergeada nem descartada, todo item em que ela
escreveu aparece com `[pending on <branch>]` onde quer que seja listado ou
mostrado, em qualquer worktree, para o agente de outra branch não tomar esse
estado como definitivo.

Tarefas e dívidas criadas na branch são descartadas; status, claims e
ligações que ela mudou são restaurados; notas, decisões, bugs, regras e itens
marcados `--permanent` são mantidos (o conhecimento sobrevive à branch); um
campo que alguém mudou em outro lugar depois disso é relatado como conflito e
não é tocado. Handoffs de outras branches que uma sessão dela fechou voltam a
ficar pendentes, todos eles, mesmo passando dos 3.500 tokens do início: o
orçamento é um guia que vale onde alguém escolhe o que gravar (um brief, um
handoff), e o handoff que não couber no início fica de fora inteiro e
nomeado (os oito primeiros pelo id, depois quantos mais, se houver), para o
`todo`. Os handoffs da própria branch ficam como ela os deixou, inclusive os
fechados: falam do trabalho que o descarte reverte.
Branches mergeadas, inclusive as mergeadas e apagadas, são detectadas pelo
git.

A branch base, cujas escritas são definitivas, é gravada pelo `nomd init`
(`origin/HEAD`, senão a branch atual). Renomeada depois (`git branch -M main`
depois de um init em `master`), o `nomd verify --fix` segue o rename; `nomd
branch base main` a troca à mão.

### Mantendo o banco saudável

- `nomd verify [--fix] [--quick]`: integridade do SQLite, chaves
  estrangeiras, consistência do FTS, colunas de busca desatualizadas, ciclos
  de dependência, claims em item que
  não é trabalho começado, decisões e notas fora de aberta ou descartada,
  itens substituídos e duplicatas ainda abertos, ligações feitas nos dois sentidos,
  regras cujo escopo não é um glob válido,
  claims e sessões abandonados, branches a resolver, o
  arquivo morto dos .md contra o inventário. Os achados que o `--fix`
  repara vêm marcados `(fixable)`, e ele só é sugerido quando há algum; com
  `--fix` eles voltam `(fixed)`, ou `(repair failed)` com código de saída
  diferente de zero. O resto é só relatado, com o que rodar quando há o
  que fazer.
- `nomd backup`: cópias consistentes com `VACUUM INTO`, em rodízio (7
  diárias, 10 manuais, 3 antes de cada migração de esquema).
- `nomd export`: o banco inteiro como texto determinístico, para ler e
  comparar.
- Sem segredos: chaves, tokens e senhas (formatos conhecidos como `sk-`,
  `ghp_` ou chaves da AWS, atribuições no estilo `password=`, chaves
  privadas, textos aleatórios longos) são recusados no que um agente grava (as
  referências de um item inclusive), com um erro que nomeia o campo mas nunca
  repete o valor, e mascarados como `[secret: <tipo>]` no que o nomd captura
  (as suas mensagens, o markdown importado, o handoff automático) e no que ele
  manda a um modelo (a sua mensagem ao juiz de relevância, a transcrição ao
  resumo). O `nomd verify` acha os que uma versão anterior guardou; o `--fix`,
  sem `--quick`, mascara os que estão no que o nomd capturou, no histórico e no
  que nenhum comando reescreve (o resumo de um item, o que distingue um assunto
  de outro, o handoff de uma sessão encerrada, os textos de uma rodada de
  revisão).
- Atualizações de esquema: um nomd mais novo migra o banco ao abri-lo, e os
  binários mais antigos passam a recusá-lo. Por isso os hooks avisam, em vez
  de bloquear as suas mensagens, quando o banco é mais novo que eles, e um
  servidor MCP em execução recusa as chamadas até você reiniciá-lo (`/mcp`)
  com o binário novo. Quando o esquema é o mesmo, um servidor MCP mais antigo
  continua funcionando e avisa uma vez por sessão que um nomd mais novo já
  abriu o banco, para você reconectá-lo.
- `nomd web`: uma página em `http://127.0.0.1:7700/`, organizada
  como os arquivos que o nomd substitui (regras, handoff, TODO, decisões,
  dívidas, notas, assuntos), com filtros por tipo, status, assunto,
  prioridade, branch e texto. A aba do navegador e o topo de toda página dizem
  o nome do projeto, para distinguir vários: o da pasta, ou o que você der com
  `nomd name "..."`. O corpo dos itens é renderizado a partir de
  Markdown (listas, código, negrito, links, títulos), com as imagens. Uma aba
  Sessões lista cada sessão com os números do `nomd stats`, e a página de cada
  sessão mostra o log inteiro dela, em ordem: cada chamada (cada ferramenta MCP
  com os argumentos, cada comando da CLI que o agente rodou, cada hook com a
  mensagem e os commits que viu, inclusive as chamadas que só leem, com o erro
  que deram), tudo o que o nomd pôs na conversa (inclusive o guia de uso, os
  cabeçalhos, o pedido do hook Stop e as instruções do servidor MCP) com por
  que veio (sinais, pontuação), os tokens e o que foi feito dela, e cada
  mudança que a sessão gravou; com filtro por tipo, item e conversa (a
  principal ou um subagente), uma página por vez. Uma aba Docs lista cada
  comando e ferramenta MCP com um resumo e, aberto, o uso e os argumentos,
  lidos das próprias definições do binário. Toda página também existe em
  português, em `/pt/`, com um link para trocar. Ela só grava pelos
  formulários (só desta máquina e desta página: o `Host`, o `Origin` e um
  token por processo são conferidos), como a CLI grava, cada mudança no
  histórico do item: **Esperando você** lista as perguntas que os agentes
  deixaram para você, cada uma um formulário cuja resposta é gravada no banco,
  e depois o que você mandou esperar, cada um com um formulário para liberar;
  e a página de um item edita os campos (título, corpo, tipo, prioridade,
  pai, prazo, assuntos, arquivos), muda o status pelos caminhos que cabem no
  status em que ele está (desbloquear, bloquear, voltar para a lista, fechar
  como done, aprovar ou devolver trabalho em revisão, reabrir, descartar),
  arquiva um fechado, acrescenta e remove ligações e solta um claim. Em **Regras**, o texto, o
  escopo, os gatilhos, o always e o ativa de cada regra são editados do mesmo
  jeito, e em **Workflows** o texto de cada workflow.
  Um formulário feito antes de um agente mudar o item não desfaz essa mudança: os campos que você não tocou são deixados em paz, um que você mudou
  e o agente também mudou é recusado, mostrando o que está lá agora e mantendo
  o que você digitou, e o mesmo vale para uma troca de status ou uma liberação de claim a partir de um
  status ou de um dono que o item não tem mais. A conferência e a gravação são
  uma transação só.
- `nomd attach 12 tela.png`: uma imagem (PNG, JPEG, GIF, WebP) para um item,
  copiada para `files/` ao lado do banco; o corpo a cita como
  `![alt](nome)`. A página a mostra; o contexto do agente leva só o texto.
  `files/` não entra nos backups (arquivos guardados nunca mudam).
- `nomd stats`: por sessão, os tokens injetados e o destino de cada item
  entregue: **hit** (alterado), **read** (puxado), **noise** (nunca tocado) e
  **misses** (itens que o agente teve de buscar sem tê-los recebido).
  `--baseline CLAUDE.md TODO.md` estima quanto os arquivos markdown custam.
- `nomd eval`: se a seleção de contexto continua trazendo o que importa. Um
  projeto sintético (o sistema de agendamento de uma clínica fictícia: 93
  itens, 12 regras) e um gabarito de 50 casos, os dois em
  `crates/nomd/eval/` e embutidos no binário, passam pelo início da sessão,
  por mensagens, pelo `claim`, pelo primeiro `show` e pela `search`. Ele
  imprime acerto, precisão e tokens por ferramenta, o que cada sinal
  trouxe e um veredito, `healthy` ou `regressed` (saída com falha), contra
  limiares guardados com os casos. Não precisa do banco do projeto nem de
  rede: as respostas do Jev ficam gravadas (`--judge jev --record
  crates/nomd/eval/jev.json` grava de novo), e o CI o roda com os testes.
  `--out eval.db` grava o banco do projeto, para os outros comandos lerem.
- `nomd calibrate`: a estimativa de tokens contra a contagem do próprio
  Claude, para quem desenvolve o nomd; nenhum hook o roda. Sozinho, mostra as
  amostras que tiraria dos textos que o nomd injetou, e não envia nada.
  `--send` as envia, com os segredos mascarados, ao `count_tokens` da
  Anthropic (grátis; chave do Claude Console em `ANTHROPIC_API_KEY`, definida
  só para este comando: o Claude Code lê a mesma variável) e imprime o erro
  por tipo de texto e a razão para escrever no código. `--model` escolhe o
  tokenizador. `--file` conta também arquivos, para comparar: com `--send`, o
  conteúdo deles também é enviado, mascarado do mesmo jeito.
  `NOMD_COUNT_TOKENS_URL` muda o endereço para onde os textos vão, e a chave
  vai junto.

## Instalação

```sh
cargo install --locked --git https://github.com/mistergodoy/nomd nomd
```

compila o último commit da `main` com Rust 1.89 ou mais novo (`--tag vX.Y.Z`
compila uma release). Ou baixe um binário para Windows, Linux ou macOS nas
[releases](../../releases). Os de Linux (x86_64 e aarch64) são estáticos
(musl): rodam em qualquer distribuição, seja qual for a versão da glibc.
Precisa do git no `PATH` para acompanhar as branches.

### O juiz de relevância: Jev

O nomd é integrado primeiro com o **Jev**, o modelo de decisão da TypeSafe AI:
ele não escreve texto, responde perguntas de sim ou não sobre um conteúdo com
uma probabilidade. O nomd faz uma pergunta por entrada que só a busca de texto
ou o diff do git trouxe ("o agente precisa disto para responder a esta
mensagem?") e aceita as entradas a partir de 0,6. Um `#12` citado nunca vai
para o juiz, nem um caminho na mensagem que no máximo quatro itens abertos citam.

Para ativar, crie uma chave de API na sua conta da TypeSafe AI
([typesafe.ai](https://typesafe.ai)) e ponha na variável de ambiente
`TYPESAFE_API_KEY` do usuário que roda o Claude Code; depois abra uma sessão
nova (os hooks leem o ambiente quando o Claude Code inicia):

```sh
setx TYPESAFE_API_KEY "<chave>"              # Windows
export TYPESAFE_API_KEY="<chave>"            # Linux / macOS, no perfil do shell
nomd context --prompt "fix the upload retry" # mostra o que o juiz aceitou e recusou
```

- **Sem a chave** nada quebra: a seleção é mecânica, e toda entrada que a
  busca de texto ou o diff pontuou acima do limiar entra, até o orçamento da
  mensagem. Na medição abaixo, o Jev deixou entrar 3 entradas desnecessárias
  em 14 mensagens; sem juiz, todas as 118 entradas que ele leu seriam
  candidatas. `NOMD_RELEVANCE=claude` usa o Haiku pela CLI do Claude Code
  (3 a 6 segundos por mensagem, e mais frouxo: 29 entradas desnecessárias), e
  `NOMD_RELEVANCE=off` desliga o juiz. Qualquer outro valor, ou `claude` sem
  o comando, conta como um juiz que falhou: o agente é avisado.
- **O que sai da máquina**: com a chave definida, cada parte abaixo vai para
  `api.typesafe.ai` sozinha, e tem o seu interruptor.
  - Numa mensagem: a mensagem, o começo do handoff mais recente, e o título e
    os primeiros 400 caracteres de cada item candidato (até 12) e o texto de
    cada regra candidata (até 12); nada quando nenhuma entrada precisa de
    julgamento (a maioria das mensagens que citam `#12` ou dizem "continua").
    Quando um trabalho é pego ou mostrado pela primeira vez, o título e os
    primeiros 400 caracteres do item vão no lugar da mensagem.
    `NOMD_RELEVANCE=off` desliga.
  - Num item novo: o título e o corpo inteiro dele, os nomes e as descrições
    dos assuntos do projeto, e o título e os primeiros 1.500 caracteres de até
    11 itens próximos. Numa decisão ou nota, também até 6 decisões e notas,
    do mesmo jeito, e os primeiros 1.500 caracteres de até 3 regras; numa
    decisão, também o objetivo inteiro (um item que vira decisão vai só com
    o objetivo). `NOMD_KIND_JUDGE=off` desliga tudo isso: a segunda opinião,
    a checagem de itens repetidos, as ligações sugeridas, as contradições e a
    leitura do Jev contra o objetivo.
  - Numa decisão que muda de título ou corpo: o título e o corpo inteiro
    dela, com essas decisões, notas e regras. Numa regra nova: o texto dela,
    com até 6 decisões e 6 regras, cortadas do mesmo jeito. O mesmo
    `NOMD_KIND_JUDGE=off`.
  - Num trabalho devolvido da revisão: o título e o corpo inteiro do item, o
    que foi enviado e o que a revisão achou faltando. O mesmo
    `NOMD_KIND_JUDGE=off`.
  - Num assunto novo, ou numa descrição ou apelido novo de um: os nomes,
    os apelidos e as descrições dos assuntos, com os novos. `NOMD_JUDGE=off`.

  Duas partes vão para a Anthropic, pela CLI do Claude Code: os assuntos,
  quando não há chave (também `NOMD_JUDGE=off`), e, com a chave ou sem ela, o
  fim da transcrição de uma sessão que não deixou handoff
  (`NOMD_SUMMARY=off`). `NOMD_RELEVANCE=claude`, `NOMD_KIND_JUDGE=claude` e
  `NOMD_JUDGE=claude` mandam para lá o que esses juízes leem (o de tipo, só o
  item novo e os assuntos: as outras checagens precisam do Jev).
  `NOMD_RELEVANCE_URL`, `NOMD_KIND_JUDGE_URL` e `NOMD_JUDGE_URL` trocam o
  endereço do Jev, para um proxy seu: a chave vai para lá também.
- **Custo e tempo**: cerca de US$ 0,04 por milhão de tokens de entrada, saída
  grátis. Uma mensagem com 12 candidatas dá cerca de 6.500 tokens, ou seja,
  uns US$ 0,0003, respondida em 0,3 a 0,5 segundo. Se o Jev falha ou passa de
  15 segundos (ou do que sobra do tempo do hook da mensagem, se for menos), a
  mensagem fica com a seleção mecânica.
- **Assuntos também**: com a chave, o Jev também é o juiz que compara um
  assunto, uma descrição ou um apelido novo com os assuntos existentes. Sem
  ela, quem compara é o Haiku pela CLI do Claude Code, como antes;
  `NOMD_JUDGE=claude` mantém o Haiku com a chave (e um modelo do Claude no
  `NOMD_JUDGE_MODEL` precisa dele), `NOMD_JUDGE=jev` quer só o Jev,
  `NOMD_JUDGE=off` desliga a checagem. Só os nomes, os apelidos e as
  descrições dos assuntos saem.
- **Uma segunda opinião sobre itens novos**: quando um item é criado
  (`create_item`, `nomd add`), o Jev lê o título e o corpo inteiro, antes de o
  item ser gravado e ao mesmo tempo que a checagem abaixo: a criação espera a
  mais lenta das duas, e uma cancelada nesse meio-tempo (Esc) não cria nada. O
  item é sempre criado como pedido; a resposta acrescenta uma nota quando o Jev
  o lê como de outro tipo (uma nota que descreve um defeito é um bug) ou como
  contendo outro item próprio: uma decisão numa tarefa, um bug num relatório
  de teste, uma dívida numa tarefa. Gravado só ali dentro, ele não chega ao
  trabalho posterior como o que é (uma tarefa fecha e a decisão dela junto),
  então a nota pede ao agente que o grave como item à parte, ligado ao
  primeiro. Ele também escolhe o assunto do projeto de que o item trata
  principalmente: um item sem assunto, ou cujo assunto principal (a partir de
  0,8) não está nas tags, ganha uma nota com a tag a acrescentar, já que o
  trabalho num assunto acha os itens pelo assunto. `NOMD_KIND_JUDGE=claude`
  usa o Haiku, cujas notas o nomeiam e não mostram probabilidade (ele responde
  sim ou não, então toda leitura diferente da do agente é uma nota);
  `NOMD_KIND_JUDGE=off` desliga (com qualquer outro valor, ou `claude` sem o
  comando, a resposta diz que a checagem não rodou); se o Jev falha ou passa
  de 10 segundos, o item é criado assim mesmo.
- **Nada gravado duas vezes**: antes de um item ser criado, os itens vivos do
  mesmo tipo mais próximos em palavras (até 5) vão ao Jev com ele. Quando o
  Jev o lê como a mesma coisa que um deles, ele não é criado: a resposta
  mostra aquele item, com o começo do corpo (até 1.500 caracteres) para
  comparar os dois, e ele é complementado no lugar (`update_item`, ou `nomd
  update N --append` na CLI), e o assunto fica num item só. O item é conferido
  antes: um que o nomd recusaria (um segredo, sobretudo, um título vazio, uma
  tag que não é assunto) é recusado antes de qualquer coisa ir ao Jev.
  `not_same_as` (`--not-same-as` na CLI) o cria assim mesmo depois de o agente
  ter comparado os dois. `nomd similar 12` mostra o que a checagem vê. Com os
  itens deste projeto, itens novos reescritos a partir de 30 existentes acharam a origem
  58 vezes em 60; entre os itens reais, 7% nomearam outro.
- **Ligações entre itens**: a mesma requisição pergunta quais itens de
  qualquer tipo próximos em palavras (até 6, trabalho concluído incluído) têm
  a ver com o novo. Depois que ele é criado, a resposta sugere os que o Jev lê
  como relacionados a partir de 0,9, com o `link` a fazer, menos os que a
  própria criação já uniu a ele (o pai, ou o que a promoção de uma rodada
  ligou); o Jev só sugere, o agente confere e decide (um item ligado vem junto
  quando o trabalho a que diz respeito é pego ou mostrado). Nos itens deste projeto, o Jev achou 50
  das 57 ligações já feitas entre as candidatas. Dos 110 pares que sugeriu sem
  ligação, lidos um a um: a partir de 0,95, 52 de 56 certos e nenhum errado
  (em 49, um item já cita o outro pelo número); entre 0,9 e 0,95, 43 de 54
  certos, 9 discutíveis e 2 errados. Um texto que cita `#N` sem ligação (um
  item novo, um corpo editado, um resumo de done) também ganha a sugestão de
  ligação, sem juiz: este projeto tinha 464 citações assim. `nomd citations`
  lista as já escritas, item por item, para revisar: não liga nada.
- **Contradições**: quando o item novo é uma decisão, a mesma requisição manda
  também as decisões e notas vivas mais próximas em palavras (até 6, como
  acima) e as regras ativas mais próximas (até 3, os primeiros 1.500
  caracteres de cada), e pergunta se a decisão nova diverge de cada uma ou a
  contradiz. A decisão é criada assim mesmo; a resposta nomeia cada uma que o
  Jev lê assim a partir de 0,7, para o agente olhar as duas e decidir:
  descartar a antiga e ligar `supersedes`, corrigir uma delas, ou deixar as
  duas. Neste projeto, 15 decisões escritas para contradizer uma já gravada
  (uma decisão, uma nota ou uma regra) a nomearam a partir de 0,81 em duas
  execuções; 15 escritas para concordar com uma nunca passaram de 0,61; as 82
  decisões vivas, cada uma contra as suas candidatas, deram duas notas, uma
  delas uma divergência real entre duas decisões. De uma nota nova se
  pergunta o mesmo, na requisição da criação; de um título ou corpo editado
  de uma decisão (`nomd update`, `update_item`) e de uma regra nova (`nomd
  rule add`, `create_rule`, contra decisões e até 6 regras), numa requisição
  própria, depois de recusado o que o nomd recusaria. São gravados assim
  mesmo, também quando o Jev falha, o que a resposta diz. De 12 notas e 12 regras escritas para contradizer algo já
  gravado, 11 de cada o nomearam; 24 escritas para concordar nunca passaram
  de 0,27. De 10 edições que contradizem outro item, 9 o nomearam com o corpo
  reescrito, e 6 ou 7 com a mudança só posta em cima do corpo antigo.
- **O objetivo**: quando o projeto tem um (`nomd objective --set`, aonde quer
  chegar, nas suas palavras), a mesma requisição o manda inteiro também com
  uma decisão nova e pergunta se a decisão diverge dele. Aqui quem decide é
  você, não o agente: uma decisão que o Jev lê assim a partir de 0,6 é criada
  junto com uma pergunta para você, uma tarefa esperando você (o `nomd web` a
  mostra em Esperando você) com três respostas: manter a decisão, descartá-la
  ou mudar o objetivo. Enquanto há um objetivo, uma decisão sobre a qual o Jev
  foi consultado e que não pôde ler não é gravada: se o Jev não responde, ou o
  objetivo muda enquanto ele lê (ou o texto do item, quando um item vira
  decisão), a decisão é recusada e o agente tenta de novo. Sem juiz nenhum
  configurado, quem confere é o agente: uma decisão é recusada até ele dar a
  própria leitura contra o objetivo (`--objective agrees|diverges`,
  `objective` no `create_item`), e a que ele lê como divergente vai para você
  do mesmo jeito. A leitura nomeia a versão do objetivo de que é (mostrada com
  o objetivo: `--objective-version`, `objective_version`), e a de uma versão
  que você já reescreveu, ou apagou, é recusada, com o objetivo como está. O
  `nomd import-md` confere cada decisão que traz do mesmo jeito, e também
  transformar um item em decisão (`nomd update --kind decision`,
  `update_item`; um item descartado é reaberto antes, e a leitura do agente
  nomeia também a versão do texto do item, `--item-version`, `item_version`,
  recusada depois que outra escrita o reescreve) e promover uma decisão de uma
  rodada de revisão (`nomd round promote`). Sem juiz, uma importação e uma
  promoção, onde nenhum agente lê cada decisão, gravam todas com a pergunta
  para você, e você a lê depois. Contra um objetivo escrito para o teste, 12
  decisões escritas para divergir dele deram a partir de 0,64 em duas
  execuções (dez a partir de 0,87); 12 escritas para concordar com ele, ou
  para resolver o que ele não diz, nunca passaram de 0,47; as 104 decisões
  vivas deste projeto, no máximo 0,50.
- **A prioridade do trabalho devolvido da revisão**: quando um revisor devolve
  uma tarefa, bug ou dívida sem dar a prioridade do que sobrou, o Jev a
  escolhe, na devolução, a partir do item, do que o envio diz que foi feito e
  do que a revisão achou faltando (uma de P0 a P4, seja qual for a
  probabilidade, que a resposta e o histórico mostram). Uma prioridade que o
  revisor dá, ou você na página web, é a decisão no lugar. Se o Jev falha,
  passa de 10 segundos ou responde sem probabilidade, ou o item muda enquanto
  ele lê, a devolução é gravada assim mesmo e a prioridade fica, dizendo por
  quê. Se outra pessoa devolveu o item e ele foi submetido de novo enquanto o
  Jev lia, a devolução é recusada: o que a revisão achou faltando era da
  submissão anterior. Uma chave que um item antigo ainda guarde vai ao Jev
  mascarada, e o porquê de a prioridade ter ficado nunca mostra uma chave, nem
  a sua da TypeSafe, mesmo quando o erro do Jev a repete.

## Início rápido (Claude Code)

```sh
cd seu-repo
nomd init --hooks                    # banco + hooks em .claude/settings.local.json
claude mcp add nomd -- nomd mcp      # as ferramentas MCP para o agente
```

Já usa arquivos markdown? A próxima seção leva o conteúdo deles para o banco.

Um banco novo começa com a [revisão antes de
done](#revisão-e-perguntas-que-só-você-responde) ligada: uma tarefa, um bug
ou uma dívida fecha quando outra conversa, ou você, aprova. O `nomd review
off` desliga.

O `init --hooks` também desliga a memória automática do Claude Code naquele
projeto, para o banco ser a única memória (`--keep-auto-memory` a mantém). O
que a memória automática já guarda do projeto também deixa de ser carregado: o
`init` avisa, e o `nomd md scan` (próxima seção) converte isso também.

O servidor MCP também traz uma skill: digite `/nomd:handoff` antes do `/clear`
e o agente grava o handoff enquanto ainda tem o contexto. Ela pede o Claude
Code 2.1.331 ou mais novo, onde as [skills de servidores
MCP](https://code.claude.com/docs/en/mcp#use-skills-from-mcp-servers) estão
disponíveis (no `claude -p`, por exemplo, não); sem ela, peça ao agente que
grave o handoff. As versões anteriores do nomd gravavam a skill em
`.claude/skills/handoff/`: o `init --hooks` remove esse arquivo se ele está
como o nomd o gravou, e mantém o que você editou.

Os hooks são gravados na forma exec (`"command": "nomd", "args": ["hook",
"<evento>"]`), que o Claude Code 2.1.139 ou mais novo inicia sem shell no
meio: no Windows, cerca de 50 ms a menos por hook do que pelo Git Bash. Os
hooks que um `init --hooks` anterior gravou como `"command": "nomd hook
<evento>"` passam para essa forma, sem duplicar. Um hook do nomd que já
está no `.claude/settings.json` do projeto ou no seu
`~/.claude/settings.json` não é acrescentado de novo: o Claude Code roda os
hooks de todos os arquivos de configuração. Um que o `if` limita a algumas
chamadas (`Bash(git *)`) não conta, nem um que esteja lá sob um matcher que
o nomd não consegue ler. Se um Claude Code mais
antigo ignorar o `args` e rodar só `nomd`, o nomd tira o evento da entrada
do hook, e os hooks seguem funcionando. Depois de atualizar o nomd, rode
`init --hooks` de novo em cada projeto: ele acrescenta os hooks que uma
versão anterior não instalava, como o de antes dos comandos de shell.

O Claude Code lê os servidores MCP quando a sessão começa, e os hooks na hora:
depois do `claude mcp add`, abra uma sessão nova para ter as ferramentas. Sem
elas, o agente é orientado a usar a CLI, que faz o mesmo, handoff inclusive
(`nomd handoff --summary "..." --next "..."`).

## Outros harnesses

O `init --hooks` instala os hooks do Claude Code, e o `init --harness codex`,
`kimi`, `zcode` ou `opencode`, os daquele harness. Em qualquer outro harness
que rode um servidor MCP stdio, o nomd funciona pelo servidor MCP: registre
lá `nomd mcp --harness <h>`, e as instruções dele levam o guia de uso inteiro (onde o hook de início do nomd
roda, elas só apontam para o guia que esse hook traz).

### Codex (CLI, extensão de IDE, ChatGPT desktop)

```sh
cd seu-repo
nomd init --harness codex     # banco + .codex/hooks.json + .codex/config.toml
```

A CLI do Codex, a extensão de IDE e o aplicativo ChatGPT desktop, que roda o
Codex, leem os mesmos arquivos do projeto. O `init --harness codex` grava,
no `.codex/` da worktree:

- `hooks.json`: os hooks do nomd no formato do Codex, cada um como `nomd
  hook --harness codex <evento>`. O Codex roda o comando de um hook por um
  shell (`cmd /C`, sem janela, no Windows). O SessionStart roda para cada
  origem do Codex (`startup|resume|clear|compact|fork`: uma thread
  bifurcada é uma sessão nova). O SessionEnd ganha os 3 segundos que o Codex
  permite a ele no máximo, os outros 30; lá toda espera pelo banco, até o
  fim do hook, desiste em 2 segundos, para que um banco que outra sessão
  mantém ocupado faça o hook falhar dizendo por quê, em vez de o Codex
  matá-lo (a sessão fica então aberta, como uma cujo processo morreu, até
  que o `verify` de um início a encerre um dia depois).
- `config.toml`: o servidor MCP, `[mcp_servers.nomd]`, rodando `nomd mcp
  --harness codex`, com as variáveis do nomd repassadas (`env_vars`: o
  `NOMD_DB` e as dos juízes). O Codex só dá a um servidor MCP poucas
  variáveis próprias.

Os dois são mesclados com o que já existe: outros hooks e servidores, as
configurações e os comentários do TOML ficam, e rodar de novo não muda nada.
Um hook do nomd que já está lá é lido pelo que o Codex o roda (no Windows,
o `commandWindows` dele, quando há): sob um matcher seu que cobre o do nomd
(`*`, `Bash|mcp__nomd__.*`) ele fica como está, com as opções dele, e só se
acrescenta o que nenhum hook do nomd cobre (um SessionStart só de `startup`
ganha um grupo de `resume|clear|compact|fork`; um SubagentStart só de
`worker`, um de todos os outros tipos de agente), em grupos no fim: nenhum
grupo ou hook que já está lá sai, muda de lugar ou é alterado, porque o
Codex guarda a confiança de cada hook pelo lugar dele. Sob uma expressão
regular sua no SubagentStart ou no SubagentStop que o nomd não consegue
dizer, pela estrutura dela, que casa todos os tipos de agente (`.*` casa;
`^(?:worker|my-.*)$` deixa de fora um agente seu chamado `reviewer`), nada
se acrescenta, porque um grupo para os outros rodaria o hook do nomd duas
vezes para alguns, e o `init` avisa. O servidor do nomd, que já roda `nomd mcp
--harness codex`, ganha as variáveis que faltam no `env_vars`, mantidas as
suas. O `.codex/` entra no `.git/info/exclude` do
repositório, a menos que o git já o deixe de fora (o git é consultado, então
as negações, a ordem e o `core.ignoreCase` dele contam); o `init` avisa quando um `.gitignore` o
traz de volta. O Codex só lê o
`.codex/` de um projeto em que você confia, e só roda os hooks dele depois
que você os revisa: abra o Codex no projeto, confie nele e rode `/hooks`
para confiar nos do nomd (um hook que muda pergunta de novo). Depois abra uma
sessão nova. O Codex roda as ferramentas do nomd sem pedir aprovação, pelo
que cada uma diz que faz (as anotações MCP dela), menos a `merge_topic`, que
não se desfaz: antes dela o Codex pergunta, e o `codex exec` a recusa. Essas
anotações tratam só do que a ferramenta escreve no projeto: não dizem que
algumas mandam texto a um juiz externo, que tem os seus interruptores ("O que
sai da máquina", em
[O juiz de relevância](#o-juiz-de-relevância-jev)).

Com os hooks, o Codex recebe o que o Claude Code recebe: o início, o
contexto de cada mensagem, as regras antes dos comandos de shell, o pedido
de handoff no fim do turno e o início de novo depois de uma compactação (o
`compact` do SessionStart). O Codex passa inteiros cerca de 2.500 tokens do
texto de um hook, contando um token como 4 bytes de UTF-8, então lá o
início é cortado em bytes, não em caracteres (texto acentuado ou em chinês
ocupa 2 ou 3 bytes por letra); no Windows o Codex roda os comandos de shell
com o PowerShell, e as regras os leem assim. Cada chamada MCP trabalha na
conversa que a faz, pelo id da chamada e pela sessão que o Codex manda no
`_meta` (`callId`, `sessionId`); os comandos `nomd` do agente tomam a sessão
do `CODEX_SESSION_ID`. Um subagente trabalha na sessão de quem o abriu, com
um id próprio. No sandbox do Codex (`workspace-write`, o padrão) os comandos
do agente não escrevem em `.git/`, onde fica o banco do nomd por padrão, nem
fora do workspace: lá os comandos `nomd` do agente só leem, deixando de
fora o que uma leitura grava de lado (o log da sessão, a leitura que o
`show` conta, os handoffs que o `nomd handoff` lê), e uma escrita falha
dizendo para usar as ferramentas MCP do nomd, que o Codex roda fora do
sandbox e que escrevem. O nomd toma o comando pelo do agente do Codex
quando a sessão vem do `CODEX_SESSION_ID`: um que ficou num terminal,
enquanto o comando trabalha em outra sessão (`CLAUDE_CODE_SESSION_ID`,
`NOMD_SESSION_ID`), não muda nada ali. Abrir a pasta do
banco para o sandbox (`writable_roots = ["<repo>/.git/nomd"]` em
`[sandbox_workspace_write]`) não funciona no Windows: o Codex (0.178.0, com
o sandbox elevado ou não) passa a recusar todos os comandos do agente, por
ser uma pasta gravável dentro de uma só de leitura o que ele "cannot
reopen". O `init` não a escreve.

### Kimi Code

```sh
cd seu-repo
nomd init --harness kimi      # banco + .kimi-code/mcp.json + a pasta do plugin
```

O Kimi Code não tem hooks de projeto, só os seus e os dos plugins que você
instala. Por isso o `init --harness kimi` grava o servidor MCP no
`.kimi-code/mcp.json` da worktree, mesclado com o que já existe e deixado
fora do git (`.git/info/exclude`), e um plugin com os hooks do nomd na pasta
de usuário do nomd, e mostra o comando que o instala no Kimi Code:
`/plugins install <pasta>`. Uma vez basta para todos os projetos: num que
não tem banco do nomd, os hooks não fazem nada. O Kimi Code roda uma cópia
própria, então instale de novo quando o `init` disser que ele mudou. Ele só
lê o `.kimi-code/mcp.json` do projeto depois que você confia no projeto (o
`kimi -p` precisa de `KIMI_CODE_TRUST_WORKSPACE=1`), e pergunta antes de cada
chamada das ferramentas do nomd, a menos que uma regra de permissão sua
libere `mcp__nomd__*`. Sem o plugin, o agente tem as ferramentas do nomd mas
não o guia, porque o Kimi Code não lê as instruções de um servidor: diga a
ele, no `AGENTS.md` do projeto, que chame `todo` primeiro e `record_session`
antes de terminar.

O Kimi Code recebe então o início, o contexto de cada mensagem e o pedido de
handoff no fim do turno. O que muda lá:

- Nenhum hook de início roda depois de uma compactação: a sua mensagem
  seguinte traz o início.
- As regras disparadas por comandos de shell não chegam ao agente: o Kimi
  Code não repassa nada do que um hook diz antes de um comando. Dê também
  palavras a uma regra dessas.
- O que espera por você não aparece no fim do turno; está no `nomd web` e no
  `todo`.
- Uma chamada de ferramenta não diz qual sessão a faz: com duas sessões
  abertas na mesma worktree, o servidor trabalha na mais nova.

### ZCode (Z.ai)

```sh
cd seu-repo
nomd init --harness zcode     # banco + .zcode/config.json
```

O `init --harness zcode` grava os hooks e o servidor MCP do nomd no
`.zcode/config.json` da worktree, mesclados com o que já existe e deixados
fora do git (`.git/info/exclude`). O ZCode só os roda depois que você confia
neles, em Settings > Hooks e Settings > MCP Servers, ou com `zcode hooks
trust` para os hooks (um que muda pergunta de novo); depois abra uma sessão nova. Se o projeto guarda os servidores MCP em
`.agents/mcp.json`, o ZCode ignora esse arquivo quando o
`.zcode/config.json` tem algum: o `init` avisa, e diz para qual arquivo
copiá-los. Um projeto não consegue desligar a memória própria do ZCode, só
você: no app ela vem desligada, a menos que você a tenha ligado (Settings >
Memory); na CLI vem ligada, até o `~/.zcode/cli/config.json` ter
`"features": {"memory": false}`.

O ZCode recebe o que o Claude Code recebe: o início, também depois de uma
compactação, o contexto de cada mensagem, as regras antes dos comandos de
shell (a primeira regra com gatilho de comando acrescenta esse hook, que o
ZCode pede para você confiar) e o pedido de handoff no fim do turno. Cada chamada de ferramenta
nomeia a sessão dela no `_meta`, e a de um subagente também a de quem o
abriu, onde ele trabalha com um id próprio. Os hooks do ZCode não dizem de
quem é o subagente; por isso ele recebe uma regra com gatilho de comando antes
de cada comando que casa com ela, e não só do primeiro. O que espera por você não aparece
no fim do turno; está no `nomd web` e no `todo`. O ZCode não tem hook de fim de
sessão: ela fica aberta até que o `verify` de um início a encerre, um dia
depois.

As configurações do Kimi Code (2.11.0) e do ZCode (0.18.4) seguem a
documentação e o código-fonte deles, e ainda não foram rodadas nos programas
de verdade.

### OpenCode

```sh
cd seu-repo
nomd init --harness opencode  # banco + .opencode/plugins/nomd/index.ts
```

O OpenCode 2 não tem hooks que rodem um comando: o `init --harness opencode`
escreve um plugin, que o OpenCode carrega do projeto sem nada a instalar.
Ele roda os hooks do nomd (`nomd hook --harness opencode <evento>`) e
registra o servidor MCP, a não ser que o seu `opencode.json`, em que o
`init` não mexe, já tenha um chamado `nomd`. A pasta do plugin entra no
`.git/info/exclude` do repositório, a não ser que o git já a deixe de fora.
Rodar o `init` de novo atualiza o plugin; um arquivo ali que o nomd não
escreveu o interrompe, sem mudar nada. O nomd só roda antes de cada comando
de shell quando uma regra tem gatilho de comando: a primeira liga isso no
plugin.

Com o plugin, o OpenCode recebe o início, o contexto de cada mensagem, o
pedido de handoff no fim do turno, o início de novo depois de uma
compactação e as regras de um comando de shell, que chegam ao agente logo
depois do comando, não antes. Um subagente, que no OpenCode é uma sessão
própria, trabalha na sessão de quem o iniciou, com o id dele. Duas coisas
diferem do Claude Code: quando o nomd falha, a mensagem segue com um aviso
disso, porque um plugin não tem como segurá-la; e o que o hook de Stop diz
só a você (os itens à espera da sua decisão) não aparece.

O plugin foi escrito para o OpenCode 2.6.7, pela documentação e pelo código
dele, e testado só fora do OpenCode; a API de sessões ainda está marcada
como experimental lá. Num workspace remoto o plugin não faz nada.

### DeepSeek Harness

```sh
nomd init --harness dsh       # o banco, e as linhas para o YAML do dsh
```

No DeepSeek Harness (`dsh`, uma prévia) o nomd funciona só pelo servidor
MCP: a ponte que rodaria os hooks dele ainda é experimental. O servidor vai
no `~/.dsh/cordis.patch.yml`, que é seu, para todos os projetos: o `init`
diz as linhas e não escreve nada lá. Inicie o `dsh` na pasta do projeto,
onde o servidor procura o banco. O dsh não diz ao servidor qual conversa faz
a chamada, então as conversas de um mesmo dsh dividem uma sessão do nomd. As
linhas seguem a documentação do dsh 0.4.0-alpha.1 e não foram testadas nele.

### Onde o nomd não tem hooks

No DeepSeek Harness, ou em qualquer outro harness cujos hooks o nomd não
instala, ele funciona só pelo servidor MCP: o agente começa pelo `todo` e
termina com o `record_session`, como o guia pede, mas não recebe contexto a
cada mensagem, nem o pedido de handoff no fim do turno, nem as regras antes
dos comandos de shell. Onde o harness nomeia a conversa em cada chamada de
ferramenta, cada conversa ganha uma sessão própria, aberta com
esse nome; nos outros, o servidor trabalha na sessão mais nova que os hooks
do nomd daquele harness abriram na worktree, ou numa própria. A sessão que
um servidor abriu termina quando para o último servidor que trabalha nela:
uma conversa retomada em outro processo, com o primeiro rodando ou depois
de ele cair, a mantém aberta até lá.

| Harness | Servidor MCP | Hooks do nomd | Sessão do `nomd` do agente |
|---|---|---|---|
| Claude Code | `claude mcp add nomd -- nomd mcp` | `nomd init --hooks` | `CLAUDE_CODE_SESSION_ID` |
| Codex (CLI, extensão de IDE, ChatGPT desktop) | `nomd init --harness codex` (`.codex/config.toml`) | `nomd init --harness codex` (`.codex/hooks.json`) | `CODEX_SESSION_ID` |
| Kimi Code | `nomd init --harness kimi` (`.kimi-code/mcp.json`) | o plugin que o `nomd init --harness kimi` grava | `KIMI_CODE_SESSION_ID` |
| OpenCode | `nomd init --harness opencode` (o plugin) | `nomd init --harness opencode` (o plugin) | `OPENCODE_SESSION_ID` |
| ZCode (Z.ai) | `nomd init --harness zcode` (`.zcode/config.json`) | `nomd init --harness zcode` (`.zcode/config.json`) | `CLAUDE_CODE_SESSION_ID`, que o ZCode define |
| DeepSeek Harness | stdio, `--harness dsh` | ainda não | `DSH_SESSION_ID` |
| ChatGPT (web) | só servidores remotos: não suportado | nenhum | nenhuma |

Os comandos `nomd` do agente tomam a sessão do `NOMD_SESSION_ID` (a do
nomd, para adaptadores) ou, sem ele, do `CLAUDE_CODE_SESSION_ID`,
`KIMI_CODE_SESSION_ID`, `OPENCODE_SESSION_ID`, `CODEX_SESSION_ID` e
`DSH_SESSION_ID`. Um harness aberto do shell de outro tem as duas
variáveis: vale a sessão aberta por último que ainda está aberta, em geral
a do harness de dentro (não quando ela é uma sessão antiga retomada); sem
nenhuma aberta, a primeira nessa ordem. A chamada de ferramenta que nomeia a
sessão no `_meta`
(o `ai.opencode/sessionID` do OpenCode, o `openai/session` do ChatGPT, o
`sessionId` do Codex para o `--harness codex`, o `session_id` do ZCode para
o `--harness zcode`) trabalha nela, antes de
qualquer variável, e o servidor a abre com esse id quando nenhum hook a tem
aberta. Os hooks em si recebem a entrada de cada harness no formato que
Codex, Kimi Code e ZCode copiaram do Claude Code, como `nomd hook --harness
<h> <evento>`: o harness vem antes do evento, para um nomd mais antigo que
isso falhar sem bloquear (escrito depois do evento, o hook é recusado: um
nomd mais antigo bloquearia a mensagem com ele). DeepSeek e GLM são
modelos: usados pelo Claude Code, pelo Codex ou pelo OpenCode, o nomd
funciona como aquele harness permite.

### DeepSeek e GLM como modelos

A DeepSeek e a Z.ai documentam como usar os modelos delas no Claude Code, no
Codex e no OpenCode. Os hooks, o servidor MCP e a sessão são os do harness,
qualquer que seja o modelo: configure o nomd para o harness, como acima.

O que muda é para onde vão as perguntas que o próprio nomd faz a um modelo.
Os juízes que rodam pela CLI do Claude Code, e o resumo de uma sessão que
não deixou handoff, usam o ambiente do Claude Code em que rodam: com
`ANTHROPIC_BASE_URL`, `ANTHROPIC_AUTH_TOKEN` e
`ANTHROPIC_DEFAULT_HAIKU_MODEL` definidas como o provedor diz, eles
perguntam a esse provedor, com o modelo que ele dá para o Haiku. O nomd tira
deles a `CLAUDE_CODE_EFFORT_LEVEL`: a receita da DeepSeek a põe em `max`,
mais do que a resposta curta de um juiz pede.

- Num terminal, fora do Claude Code, as variáveis que estão só no `env` do
  `~/.claude/settings.json` não chegam a eles: eles rodam sem as suas
  configurações, e vão para a Anthropic ou falham. Defina as variáveis no
  shell também.
- No Codex e no OpenCode os juízes continuam usando a CLI do Claude Code, se
  houver uma, com o que o shell lhes dá, não o provedor do harness.
- A Z.ai limita o Coding Plan às ferramentas que ela lista como suportadas.
  O nomd roda o Claude Code, que é uma delas, mas a Z.ai não diz se pedidos
  automáticos como esses são permitidos: `NOMD_SUMMARY=off` e
  `NOMD_JUDGE=off` os desligam.

Isto segue a documentação dos provedores de dezembro de 2026; não foi
testado com os endpoints deles.

## Migração do markdown para o banco

> [!IMPORTANT]
> A migração é feita pelo agente, pelo **conteúdo**, não pelo nome do
> arquivo: um `CLAUDE.md` pode ter decisões, um `README` instruções para o
> agente, um `notes.md` tarefas. Todo `.md` é arquivado (dentro do `.git`,
> nunca apagado) e continua arquivado; você decide o que volta.

![A migração: scan, arquivamento, uma sessão nova em que o agente converte os arquivos em ordem fixa e põe cada pedaço onde pertence, e então você confere o resultado, traz de volta o que quiser e commita.](docs/images/migration.pt-BR.svg)

**Antes de começar:** nomd instalado, `nomd init --hooks` e
`claude mcp add nomd -- nomd mcp` feitos (o [início rápido](#início-rápido-claude-code)),
e nada por commitar na worktree, para o arquivamento aparecer com clareza no
`git status`.

**1. Meça quanto o markdown custa hoje** (opcional, para comparar depois):

```sh
nomd stats --baseline CLAUDE.md AGENTS.md TODO.md   # os arquivos que as sessões carregam
```

**2. Veja o plano.** Nada se move ainda:

```sh
nomd md scan
```

Ele lista cada `.md` que o git conhece na worktree (versionado, ou não
versionado e não ignorado, subpastas incluídas) com as linhas, em quantas
partes o agente vai lê-lo, o começo do SHA-256 e o que vai acontecer com ele.
Só a configuração dos próprios harnesses de agente fica: a do Claude Code
(`.claude/skills`, `commands`, `agents`, `output-styles`, `plugins`), as
skills e os agentes em `.agents` (Codex, Kimi Code, OpenCode) e em
`.kimi-code`, e os agentes, modos, comandos, skills e plugins do OpenCode em
`.opencode` (também nas pastas no singular, `skill/`, `agent/`, que ele
ainda lê). Uma pasta dessas fica em qualquer nível, então a de um pacote
(`packages/web/.claude/skills`) fica também. `AGENTS.override.md` (Codex) e
`AGENTS.local.md` são convertidos primeiro, como o `AGENTS.md` e o
`CLAUDE.md`. Um arquivo que
não se leria inteiro como texto também fica, com o ponto em que falha:
salvo numa codificação antiga (CP1252, Latin-1), precisa ser salvo como
UTF-8 e varrido de novo. UTF-16 com marca de ordem de bytes, o que o `>`
grava no Windows PowerShell 5.1, é lido como texto. Para manter mais coisa
onde está:

```sh
nomd md scan --exclude "docs/site/**"
```

A lista termina com a memória automática do Claude Code para o projeto
(`~/.claude/projects/<projeto>/memory/`, ou sob `CLAUDE_CONFIG_DIR`), que o
`init --hooks` para de carregar. Esses arquivos são copiados para o arquivo
morto e convertidos como os outros, e os originais ficam onde estão. Deixe-os
de fora com `--exclude "~/**"`. Uma pasta definida por `autoMemoryDirectory`
não é achada.

Abaixo da lista vêm os arquivos versionados que citam algum dos que serão
arquivados, com as linhas: código, testes, scripts, skills. Os que o citam em
código, fora de comentário, vêm primeiro, porque podem lê-lo e parariam sem
ele. Mantenha um arquivo desses com `--exclude`, ou peça ao agente para
adaptar o que o lê. Um nome escrito sem a extensão não é procurado.

**3. Arquive.**

```sh
nomd md scan --apply
```

Cada arquivo é copiado para `.git/nomd/archive/<12 primeiros do SHA-256>/<16 hex>/<caminho>`,
numa pasta só dele, conferido pelo checksum lá e registrado, e só então sai
da worktree: se algum passo falha, ele fica onde estava e o arquivamento
para ali, dizendo qual. Um arquivo trazido de volta enquanto é arquivado
(`nomd md restore`, de outra sessão), por qualquer linha do seu caminho e
conteúdo (dois scans ao mesmo tempo podem registrá-lo duas vezes), fica
onde está, e o scan diz isso. Um arquivo com o mesmo conteúdo de outro ainda arquivado também é
arquivado, mas o agente o lê uma vez só (a cópia de um conteúdo que foi
trazido de volta é lida de novo); um vazio (só linhas em branco, ou nada) é
arquivado como já convertido, pois não há nada nele para ler. O Claude Code deixa de carregá-los,
então nada vem em dobro. Os arquivos versionados aparecem como apagados no
`git status`; o histórico ainda os tem.

**4. Abra uma sessão nova do Claude Code.** O início dela diz quantos
arquivos esperam. Peça a conversão, por exemplo:

> converte os arquivos markdown arquivados para o nomd

O agente lê primeiro o inventário (`md_read` sem id) e depois segue uma
ordem fixa:

1. os arquivos `AGENTS.md` e `CLAUDE.md`, em qualquer pasta, que dizem como o
   projeto funciona e dão a base para o resto;
2. um subagente dá uma lida rápida em cada um dos outros arquivos (o sumário
   dos títulos e o começo, com `md_read` e `skim: true`) e registra com
   `md_classify` um resumo de uma linha e o assunto principal: `rules`,
   `decisions` (e notas), `todo` (tarefas, bugs, dívidas) ou `other`;
3. os arquivos de regras permanentes;
4. os de decisões e notas;
5. os de trabalho a fazer;
6. os demais.

A ordem é imposta: uma parte de um arquivo é recusada enquanto um arquivo de
um passo anterior ainda está aberto, ou enquanto algum não foi classificado, e
a recusa diz o que falta. Arquivos do mesmo passo podem ser lidos ao mesmo
tempo por vários subagentes, e uma lida rápida é livre a qualquer momento.

A categoria só ordena o trabalho: cada pedaço continua indo para onde
pertence. Para cada arquivo, o agente:

- lê em partes de cerca de 6.000 caracteres (`md_read`), cortadas entre
  parágrafos e nunca no meio de uma frase ou de um bloco de código, cada
  parte dizendo sob quais títulos está;
- julga pelo que o arquivo diz e põe cada pedaço no lugar certo: instruções
  viram regras, o que é o projeto vai para o brief, trabalho a fazer vira
  tarefas, bugs e dívidas, escolhas com o motivo viram decisões, achados
  viram notas; ele busca antes, para não duplicar, e descarta o que já está
  feito ou desatualizado;
- fecha o arquivo com uma nota de uma linha dizendo no que ele virou
  (`md_done`, recusado enquanto houver parte não lida).

Um arquivo grande pode ser dividido em lotes de partes entre vários
subagentes. Cada um relata no que suas partes viraram e o que descartou, e quem
fecha o arquivo é o agente que os lançou, com uma nota do arquivo inteiro: o
`md_done` recusa o subagente que leu só algumas das partes. Uma parte que outra
conversa já leu avisa disso.

O inventário também lista os arquivos versionados que ainda citam um
arquivado, para o agente corrigi-los antes do commit da remoção. Ele pergunta
antes de editar qualquer coisa fora do repositório (agentes globais,
memórias): nenhum commit desfaz isso.

No fim, ele diz quais arquivos parecem fazer falta onde estavam (um README,
uma licença, documentação). Um projeto grande pode levar mais de uma sessão:
o início de cada uma diz o que ainda espera.

**5. Confira o resultado.**

```sh
nomd md ls        # cada arquivo arquivado, na ordem: categoria, partes lidas, no que virou
nomd rule ls      # as regras
nomd todo         # a lista do que fazer
nomd web          # tudo isso no navegador
```

**6. Traga de volta só o que quiser.** Os arquivos ficam arquivados até você
pedir:

```sh
nomd md restore 4     # volta para onde estava; os próximos scans o deixam em paz
```

Um arquivo trazido de volta antes da conversão que tem cópias arquivadas (o
mesmo conteúdo em outro caminho) deixa a conversão para uma delas, e a
resposta diz qual.

**7. Commite** a remoção dos arquivos markdown (e o que você trouxe de volta).

O `nomd import-md` continua disponível para uma importação mecânica, pelo nome
do arquivo (e, para registros de decisão, pela pasta: `adr/`, `decisions/`),
sem mover nada.

## Trabalhando com o nomd

Pela CLI:

```sh
nomd add "Repetir o upload no 503" -k bug -p 1 --file src/upload.rs
nomd plan --input plan.json          # um plano e os passos, gravados de uma vez antes do trabalho
nomd link 3 blocks 5
nomd update 12 --append --body-file achado.md   # complementa um item: o texto vai no fim do corpo
nomd archive 12                      # um item fechado, fora das listas (--undo traz de volta)
nomd todo                            # a fazer: sem bloqueio aberto, sem filho aberto
nomd todo 3                          # só os 3 próximos, e quantos mais há
nomd todo --tag upload               # só os itens de um assunto
nomd start --tag upload              # pega e começa o próximo item de um assunto
nomd focus upload retry              # esta worktree trabalha nesses assuntos
nomd watch --item 12                 # espera o #12 fechar e imprime como ele terminou
nomd watch --topic upload            # uma linha por item que entra no assunto
nomd rule add "Rodar cargo test antes de todo commit" --always
nomd rule edit 4 "Rodar cargo test e clippy antes de todo commit"   # o texto; --scope e --always também
nomd rule add "As notas da release são um resumo" --when release --when-cmd "git tag*"   # trazida por uma palavra ou um comando
nomd rule when 5 --word release --word deploy   # troca o que traz uma regra
nomd handoff                         # handoffs pendentes: onde as sessões pararam
nomd name "Loja virtual"             # o que distingue o nomd web dele do de outro projeto (padrão: o nome da pasta)
nomd brief --set "..."               # o brief do projeto, lido por toda sessão
nomd objective --set "..."           # aonde o projeto quer chegar: decisão que diverge vai para você
nomd handoff --summary "..." --next "..."   # grava o desta sessão (num terminal comum: numa sessão própria)
nomd workflow set queue --file queue.md     # o prompt que esvazia a lista de afazeres, gravado uma vez
```

### Um plano, gravado antes do trabalho

Um plano longo que só existe na conversa se perde com ela. Depois de aprovado,
o agente o grava inteiro com `create_plan` (`nomd plan`, com o mesmo JSON): uma
task com o texto do plano e, abaixo dela, uma task para cada passo, bloqueada
pelos passos que ela espera (o anterior, se `after` não disser outra coisa). É
uma escrita só: se um passo é recusado, nada é gravado. O guia que abre toda
sessão pede isso.

```json
{"title": "Passar os uploads para uma fila", "body": "Por que, como, o que foi descartado.",
 "steps": [{"title": "Criar a fila"}, {"title": "Mandar os uploads por ela"},
           {"title": "Documentar", "after": [1]}]}
```

Daí em diante são itens como os outros: `start` pega o próximo passo, o texto
se corrige com `update_item`, um passo é acrescentado abaixo do plano ou
descartado, e a task do próprio plano entra na lista de afazeres quando não
sobra passo. Com a revisão ligada, um passo espera a aprovação do anterior.
A ordem do plano são os links `blocks`: ligue o passo acrescentado depois do que
ele segue e, ao descartar um do meio, ligue os vizinhos. Descartar um item que
outros esperam, quando o que ele espera não terminou, responde com os que
deixaram de esperar e o link que mantém a ordem.
O `nomd web` mostra o andamento ("3 de 8 concluídos") na página do
item, na lista de itens e no que espera na página de afazeres. Os juízes não leem um
plano: busque antes de gravar um.

### Workflows: o prompt que você escreveria de novo

"Comece o próximo item até não sobrar nenhum, um subagente por item, um por
vez, sem revisar aqui": um prompt assim é gravado uma vez, como workflow. No
Claude Code cada workflow é um comando, pelos prompts do servidor MCP:

```text
/mcp__nomd__queue                    esvazia a lista de afazeres, um subagente por item, um por vez
/mcp__nomd__review                   revisa o que está em revisão, cada item com um subagente que não fez o trabalho
```

Esses dois vêm com o nomd (os textos são em inglês). O `queue` deixa o que vai
para revisão para outra sessão, menos o trabalho que segura outros itens, como
cada passo de um plano segura o seguinte: um subagente que não o fez o revisa,
e a lista continua. Nos dois, quem revisa lê antes as regras do projeto: uma
regra pode dizer o que justifica devolver um trabalho (`nomd rule add`).

O jeito de trabalhar (o modelo e o esforço dos subagentes, um por vez ou
vários, com revisão ou sem) é dito no texto; para mudar, escreva o texto do seu
jeito, na página **Workflows** do `nomd web` ou pela CLI:

```sh
nomd workflow ls                         # os workflows
nomd workflow show queue > queue.md      # o texto dele, para partir dali
nomd workflow set queue --file queue.md  # o seu, no lugar do que vem com o nomd
nomd workflow set triage --text "Leia os bugs abertos e dê uma prioridade a cada um"   # um novo
nomd workflow rm queue                   # volta ao que vem com o nomd
```

Um workflow novo aparece como comando depois de reconectar o nomd (`/mcp`), e
um texto alterado vale já no próximo uso. Num harness sem prompts MCP, peça ao
agente que siga o `nomd workflow show queue`.

### Apontando um item para o agente: escreva `#12`

Para trazer um item para a conversa, escreva o número dele com `#` na
mensagem: "vamos trabalhar no #102", "faz o #94 e o #97", "o #23 ainda está
certo?". Um item citado:

- vem inteiro com aquela mensagem, mesmo se estiver concluído, descartado ou
  arquivado;
- nunca passa pelo juiz de relevância: você pediu por ele;
- não é mandado de novo enquanto a conversa ainda o tem; se outra sessão o
  mudou nesse meio-tempo, só as mudanças vêm (os campos que mudaram, o corpo
  como diff de linhas), já que a versão antiga ainda está na conversa e nada
  consegue tirá-la de lá. Depois de uma compactação ou de um `/clear`, ele
  volta a vir inteiro.

Um número solto é só texto: em "tarefa 93" ou "trabalha no 102", o nomd vê as
palavras, não o item, e o agente tem de buscá-lo. `#12`, `(#12)`, `#12,` e
`[#12](...)` contam; `abc#12` e `#12a` não. Um caminho de arquivo na mensagem
funciona do mesmo jeito para os itens abertos sobre aquele arquivo:
`src/upload.rs` os traz sem passar pelo juiz, a não ser que mais de quatro
itens o citem (aí o juiz escolhe). Se os itens citados não cabem
nos 2.000 tokens da mensagem, o resto vem como linhas de título e o agente
chama `show` para eles.

O agente recebe 28 ferramentas MCP:

- itens: `create_item`, `create_plan`, `update_item`, `set_status`, `archive_item`, `link`,
  `claim`, `start`, `todo`, `list_items`, `search`, `show`;
- sessões, o brief e o objetivo: `record_session`, `close_handoff`,
  `set_brief`, `set_objective`;
- regras: `list_rules`, `create_rule`, `update_rule`, `set_rule_active`,
  `set_rule_triggers`;
- assuntos: `list_topics`, `create_topic`, `update_topic`, `merge_topic`;
- a migração do markdown: `md_read`, `md_classify`, `md_done`.

O `show` traz um item inteiro, sem o histórico; um item que a conversa já
recebeu desde a última compactação ou `/clear` vem só com o que mudou desde
então, ou com uma linha dizendo que nada mudou (`full: true` para vir
inteiro). O `start` mostra do mesmo jeito o item que começa. Com
`history: true`, o `show` acrescenta cada mudança com a hora (UTC), a
branch e a sessão, e o valor de antes e o de depois (valores longos cortados,
`full_history` para todos inteiros), para o agente responder "quando isso
mudou?" ou "o que era antes?" pelo banco, pagando pelo histórico só quando
pede.

Uma tarefa, um bug ou uma dívida só fecha como done a partir de em andamento:
comece antes com `start` (`nomd start 12`), que faz o claim para a sessão.
Fechar pede um `summary` do que foi feito e do que fica para lembrar: antes de
fechar, o agente grava como notas o que o trabalho achou que vale guardar (uma
medição, como algo se comportou, a causa de um defeito) e passa os ids em
`notes`, ligadas ao item; ou diz por que não há nada em `no_notes`. O item
fecha, e um achado escrito só nele deixaria de chegar ao trabalho posterior.

```sh
nomd start 12
nomd status 12 review --summary "Corrigido o parser (abc1234)" --note 30
nomd start 13
nomd status 13 review --summary "Renomeada a opção (def5678)" --no-notes "um rename"
```

Com `review`, o trabalho espera a aprovação, que o fecha (próxima seção);
onde a revisão está desligada, `done` no lugar fecha direto.

### Revisão, e perguntas que só você responde

Dois status evitam que trabalho termine, ou pare, fora de vista:

![Os status de uma tarefa, bug ou dívida: a fazer, em andamento e depois fechado, passando antes pela revisão onde ela está ligada. A revisão devolve o trabalho com o que falta; o que está em andamento pode esperar o dono ou ficar bloqueado.](docs/images/status.pt-BR.svg)

- **`review`**: onde a revisão está ligada (`nomd review on`;
  `nomd review on bug` para só alguns tipos, `nomd review off` para nenhum),
  como vem para os três num banco criado pelo `nomd init` (um de antes desse
  padrão fica como está), uma
  task, bug ou debt não vai direto para done: o agente a envia com o mesmo
  resumo e as notas (`set_status` `review`), e outra conversa aprova,
  inclusive um subagente revisor, nunca a que enviou. O revisor pega o
  próximo item em revisão com `start` e `review` (`nomd start --review`;
  com `--tag`, de um assunto), confere com o que o resumo cita e aprova
  (`done`, com o que conferiu) ou devolve (`in_progress` com o que falta
  em `reason`: volta em andamento
  para a conversa principal que enviou, se ela ainda está aberta e o
  trabalho não depende de outro item; senão, inclusive o que um subagente
  enviou, fica `open`, na lista A Fazer, ou fora dela enquanto uma task,
  bug ou debt, nem pronta nem descartada, o bloqueia ou está sob ele.
  Devolvido com `open`, fica `open` não importa quem enviou. Na lista,
  uma worktree cujo foco, `nomd focus`, não tem nenhum dos tópicos dele o
  deixa fora do `todo` e do `start` sem id ali, e a resposta diz esse
  foco). Você aprova ou devolve pela CLI ou na página do item no
  `nomd web`. Uma aprovação, ou uma resposta sua, dada por um `nomd` rodado
  fora de sessão fica marcada `terminal, no session` (terminal, sem sessão)
  no item e no histórico: o nomd a toma como sua, mas um agente que rode o
  `nomd` sem a variável da sessão também passaria por você.

  A devolução também define a prioridade do que sobrou: a parte urgente
  costuma ser a que foi corrigida, e o que a revisão achou faltando pode
  valer menos, então o trabalho devolvido por casos cada vez mais
  estreitos para de furar a fila A Fazer. O Jev, o juiz, a escolhe a
  partir do que a revisão achou faltando (com `TYPESAFE_API_KEY`, como os
  outros juízes), a não ser que o revisor dê uma (`priority` no
  `set_status`, `--priority` no `nomd status`); na página web você a
  escolhe no formulário da devolução. Sem juiz, ou quando o Jev falha ou
  responde sem probabilidade, a atual fica e a resposta diz por quê. A
  mudança fica no histórico com a devolução, e quem decidiu.
  O `start` de um trabalho devolvido diz a prioridade que a devolução deixou
  (a escolha do Jev, como tal), a de antes quando a revisão a mudou, e a de
  agora quando ela mudou depois; quando ninguém decidiu, para ser reavaliada.
  Quando o que sobrou é um pedaço independente, aprove o item e registre o
  resto como um débito com prioridade própria.

  ```sh
  nomd status 12 open --reason "falta teste de entrada vazia" --priority 3
  ```
- **`awaiting_owner`**: o que só você decide espera com a pergunta e duas
  ou mais alternativas, cada uma com um rótulo e o que quer dizer:

  ```sh
  nomd status 7 awaiting_owner --reason "Qual armazenamento?" \
    --choice "SQLite: um arquivo, sem servidor" --choice "Postgres: precisa de servidor"
  nomd status 8 awaiting_owner --reason "Publicar agora?" \
    --choice "publicar: hoje" --choice "esperar: por enquanto não" --wait b   # b só adia
  nomd answer                 # o que espera você, com as alternativas
  nomd answer 7 a --text "pequeno"   # escolhe uma (e acrescenta)
  nomd answer 7 --text "nenhuma: um arquivo simples"   # outra coisa: o agente refaz a proposta
  nomd answer 8 --release --text "as licenças chegaram"   # libera o que você mandou esperar
  ```

  O agente mostra a pergunta no chat (AskUserQuestion) e grava a sua
  escolha; o hook de Stop mostra, sem segurar o turno, o que o turno deixou
  esperando você; e o `nomd web` tem uma aba **Esperando você** em que cada
  pergunta é um formulário. A resposta vai para o corpo do item com a
  pergunta, e o item volta para a lista (ou para a conversa que a grava);
  uma alternativa que só adia (`--wait`, ou `wait` nas choices do
  `set_status`) o deixa bloqueado, fora da lista até você liberar: na mesma
  aba, em **Você mandou esperar**, com `nomd answer --release`, ou no chat
  (`set_status` só com `answer`). Os itens que ele bloqueia começam quando
  ele termina.

O início da sessão e o `todo` seguem esta ordem: em andamento, esperando
revisão, esperando você, esperando algo de fora, e a lista a fazer.

O `claim` também responde com as decisões e notas de que o trabalho no item
precisa, uma linha de título cada: as ligadas a ele, mais as que dividem um
arquivo ou assunto com ele ou combinam com o texto dele e que o juiz de
relevância aceita. `nomd context --claim N` mostra a lista antes.

### Esperar o trabalho de outra sessão

O `nomd watch` avisa o agente quando o trabalho que ele espera chegou, sem
que precise perguntar: rodando em segundo plano, acorda uma sessão parada do
Claude Code. `nomd watch --item 12` termina quando o item é concluído ou
descartado e imprime a conclusão (para o Bash em segundo plano); trabalho em
revisão ainda não está concluído. `nomd watch --topic upload` imprime uma
linha por item criado no assunto ou etiquetado com ele depois, menos pela
própria conversa que espera (para a ferramenta `Monitor`, que para depois de
30 minutos no máximo: reaberta com o `--since` com que a última linha
termina, traz primeiro o que entrou no intervalo). Nada é gravado: a espera
acaba com a sessão.

### Rodadas de revisão por agentes

Uma revisão do código inteiro por uma equipe de subagentes acha muita coisa, e
boa parte se mostra errada ou dita duas vezes. O `nomd round` mantém o que
eles acham fora dos itens até ser conferido: os candidatos ficam em tabelas
próprias, então a lista a fazer, o contexto, a busca, os juízes e o export
nunca os veem, e só os confirmados viram itens, na promoção.

```sh
nomd round open --for 112                        # uma rodada para a tarefa de revisão #112
nomd round add 1 --as finder-3 < finding.json    # cada achado em JSON: título, severidade, arquivos, evidência...
nomd round batch 1 --size 10                     # lotes a conferir, os achados de uma unidade juntos
nomd round next 1 --as checker-2                 # pega um lote (depois de um corte, o mesmo nome o retoma)
nomd round verdict C12 confirmed --note "reproduzido" --as checker-2
nomd round verdict C14 duplicate --of C12
nomd round status 1                              # em que pé está, quem segura o quê
nomd round promote 1 --dry-run                   # o que cada um viraria; nada gravado, nenhum juiz consultado
nomd round promote 1                             # os itens; rodar de novo não cria nada duas vezes
nomd round summary 1                             # o texto da nota que resume a rodada
```

Cada passo é um comando por achado ou veredito, então nada é reescrito e um
revisor cortado pelo limite de uso não perde nada. Um segredo é recusado
quando o achado entra, não no fim. O mesmo achado escrito duas vezes é
apontado quando é acrescentado (`nomd round similar` lista os mais próximos);
o juiz do que já está gravado roda só na promoção, contra os itens que
existiam. Um subagente aberto enquanto há uma rodada aberta é avisado de onde
vão os achados dele, e um que cria um item em vez disso é lembrado. As rodadas
e os candidatos estão na página **Rodadas** do `nomd web`.

Uma refatoração também é um trabalho longo, e uma rodada a organiza do mesmo
jeito:

```sh
nomd round open --for 113 --kind refactor        # uma rodada para a tarefa de refatoração #113, e o roteiro
nomd round guide 1                               # o roteiro de novo, para cada agente ou depois de um corte
```

O roteiro (em inglês) diz o que procurar (duplicação, módulos e funções
grandes demais, nomes que não servem mais, código morto), os passos da rodada
e como mostrar que nada mudou: o programa de antes e o de depois, lado a
lado. Os candidatos são débitos, a não ser que digam outra coisa, e os
confirmados ficam sob a tarefa da rodada, pequenos o bastante para um commit
cada, feitos um por vez. Uma sessão cortada no meio não perde nada: o que
falta está na rodada e nos filhos abertos da tarefa. Um bug achado no caminho
vira um item à parte, porque o conserto muda o comportamento.

## Comparado com

| | Markdown (Memory Bank, `CLAUDE.md`, `TODO.md`) | Beads (`bd`) | nomd |
| --- | --- | --- | --- |
| Armazenamento | Arquivos no repositório | Dolt (SQL versionado) | Um arquivo SQLite dentro do `.git` |
| Estrutura | Texto livre | Issues, grafo de dependências | Itens, ligações, regras, sessões, eventos |
| O que chega ao agente | Arquivos inteiros, em toda sessão | Contexto de fluxo do `bd prime`; o agente consulta o resto | Pontuado a cada mensagem, conferido por um juiz de relevância, dentro de um orçamento de tokens, sem repetição |
| Datas e histórico | `git log` do arquivo | Datas e histórico das issues | Cada mudança com a hora, a sessão, a branch e o valor de antes e o de depois |
| Branches | O que o git fizer com os arquivos | Branches do Dolt | Toda escrita marcada; branch descartada revertida, com conflitos relatados |
| Mede o próprio contexto | Não | Não | Toda injeção registrada: hits, ruído e misses por sessão |
| Ainda precisa de `AGENTS.md` / `CLAUDE.md` | É ele | Sim | Não: as regras ficam no banco |
| Peso | Nenhum | Motor do Dolt | Um binário, SQLite embutido |

O **Memory Bank** (Cline, Roo, Cursor, Copilot) e os layouts guiados por
especificação (Kiro) acertam na divisão, contexto estável de um lado e estado
volátil do outro, mas guardam os dois em markdown, lidos inteiros no início de
toda sessão. O **Beads** provou que um grafo de issues que diz o que dá para
fazer agora é o que os agentes precisam; ele traz um motor de banco
versionado para ter branches. O nomd parte da outra ponta: o problema não é
onde a memória fica, mas o que chega ao agente, então ele é antes de tudo um
gerenciador de contexto, com a estrutura do Beads em SQLite puro por baixo, e
um jeito de saber se a seleção funcionou. Existem outros servidores de
memória MCP + SQLite (task-graph-mcp, sqlite-memory-mcp, Engram, entre
outros); até onde encontramos em dezembro de 2026, nenhum seleciona contexto
a cada mensagem dentro de um orçamento, mede isso ou reverte o trabalho de
uma branch descartada.

## Escolhas de projeto

Cada escolha, com os motivos e o que foi medido, é um item `decision` no
próprio banco do nomd; como cada parte funciona está na documentação do seu
módulo. As principais:

- **SQLite com FTS5, embutido**: um arquivo, ACID, sem servidor, sem SQLite do
  sistema. O PostgreSQL perdeu na busca (abaixo) e precisa de servidor; o
  Dolt traria um motor inteiro para ter branches, que o nomd tira do seu log
  de eventos.
- **Colunas de busca preenchidas pelo Rust**, sem tokenizador FTS5 próprio:
  nada de FFI `unsafe`, e o banco ainda abre em qualquer ferramenta de SQLite.
- **Um único caminho de escrita**: o agente nunca roda SQL; toda escrita
  valida, grava e registra um evento numa transação, e o esquema recusa
  estados inválidos por conta própria (checks, triggers, nenhum `DELETE` de
  itens ou eventos).
- **Assuntos em vez de tags livres**: o agente pode criar assuntos, mas um
  novo precisa ser lido contra a lista, não pode repetir um nome e é
  comparado pelo sentido com os existentes por um modelo pequeno (o Jev com
  `TYPESAFE_API_KEY`, ou o Haiku rodando isolado sem ela), para sinônimos
  não dividirem a busca.
- **Falhar alto onde importa**: um banco quebrado bloqueia o prompt em vez de
  deixar o agente trabalhar sem memória; os outros hooks relatam e seguem.
- **Handoffs que não se perdem**: um fica pendente até que uma sessão que o
  recebeu grave o seu, e uma sessão que esquece ou morre ganha um a partir do
  rascunho.
- **O guia de uso vem no binário**, não no banco, então todo projeto recebe o
  guia da versão instalada.
- **O `verify` não precisa de rede**: uma branch que sumiu sem ser mergeada é
  uma pergunta para o usuário, não um palpite (pode ter sido um squash
  merge).

### Concessões

- As regras deixam de aparecer em diffs do git: `nomd export` dá o banco
  inteiro como texto determinístico.
- Editar à mão passa pela CLI ou pelo `nomd web` (a página de um item, e as
  regras em Regras); o brief, os assuntos, regras novas e itens novos só pela
  CLI.
- Um agente ou uma pessoa sem o binário não vê nada: um `AGENTS.md` de uma
  linha apontando para `nomd context` ajuda, se precisar.
- O banco fica fora do git, então não viaja sozinho entre máquinas;
  sincronização está fora do escopo por enquanto.

## Números até agora

- **Busca, contra a busca textual do PostgreSQL 18**: 10 documentos, 21
  consultas no vocabulário do projeto (com e sem acento, plurais, termos
  técnicos em inglês em texto em português). Config `portuguese` 5/21;
  `unaccent` + Snowball 8/21; Hunspell pt_BR + Snowball 12/21; **nomd
  21/21**. Fomos nós que montamos o conjunto de teste, então ele favorece
  este uso.
- **Sessões reais do Claude Code (Haiku)**: uma sessão que leu as regras e o
  contexto injetados, pegou uma tarefa e gravou o handoff custou US$ 0,014; a
  seguinte partiu daquele handoff, e o hook `Stop` a fez gravar o seu antes de
  terminar, US$ 0,007, um turno a mais.
- **Custo fixo**: a lista de ferramentas MCP (nomes, descrições e esquemas dos
  argumentos) tem ~35 KB por sessão com as 27 ferramentas (26/12/2026): ~12 mil
  tokens pelos 2,84 caracteres por token do README em inglês, ~18 mil pelos
  2,0 da estimativa do nomd (os dois abaixo). Tinha ~11 KB com 19 ferramentas.
  O brief e os handoffs pendentes são limitados a 3.500 tokens na
  gravação, cada mensagem recebe até 2.000, e uma mensagem sem relação com
  nada não injeta nada.
- **Contra a mesma memória em markdown** (este repositório, 07/12/2026,
  contagem real de tokens): o brief e as regras como um CLAUDE.md, as 7
  tarefas abertas como um TODO.md, as 33 decisões e 6 notas como DECISIONS.md
  e NOTES.md, e o último handoff como um HANDOFF.md custariam **18.700
  tokens** para carregar no início de toda sessão, crescendo a cada decisão.
  O nomd injetou **~4.100 tokens por sessão** nas suas 13 primeiras sessões,
  início e todas as mensagens incluídos (mais a lista de ferramentas MCP, ~4
  mil fixos na época, e o guia de uso e o brief, que o `nomd stats` ainda não
  contava).
- **Tokens por sessão no fim do piloto** (`nomd stats`, este repositório, as
  últimas 20 sessões dele, 45 a 64, de 17/12 a 25/12/2026, estimativas):

  | | média | mediana |
  |---|---|---|
  | início e mensagens (o que os ~4.100 acima são) | ~13.800 | ~8.000 |
  | itens que o agente abriu (`show`, `start`, `todo`) | ~88.200 | ~29.400 |
  | hook `Stop` e compactações | ~5.500 | ~3.100 |
  | total | ~107.500 | ~41.400 |

  Ou seja, a comparação acima não descreve estas sessões: pela estimativa, 5
  das 20 passaram de 18.700 tokens só com o início e as mensagens, e 13
  passaram contando o que o agente abriu. O lado do markdown não foi medido de
  novo, e também teria crescido: 109 decisões e 213 notas abertas em
  25/12/2026, contra as 33 e 6 acima. As sessões longas puxam a média para
  cima: o início entra de novo depois de cada compactação, e uma sessão
  sozinha abriu ~749 mil tokens de itens. Fora da tabela: a lista de
  ferramentas MCP, as respostas de `search` e `list_items`, e 483 subagentes,
  que receberam mais ~2,9 milhões de tokens. As sessões antes da 21 foram
  gravadas sem o guia e o brief, e as antes da 20 sem o que o agente abriu,
  então não há um total assim para o piloto inteiro.
- **Juiz de relevância, Jev contra Haiku** (08/12/2026): 14 mensagens reais do
  dono, cada uma rodada contra uma cópia do banco como estava quando a
  mensagem foi enviada, para os itens criados a partir de uma mensagem não
  aparecerem no contexto dela mesma. Das 118 entradas mandadas ao juiz, a
  leitura de cada uma achou 3 de que o agente precisava e 3 discutíveis.

  | | Jev (aceita a partir de 0,6) | Haiku |
  |---|---|---|
  | entradas necessárias aceitas | 3 de 3 | 3 de 3 |
  | entradas discutíveis aceitas | 3 | 3 |
  | entradas desnecessárias que entraram | 3 | 29 |
  | tempo por mensagem | 0,3–0,5 s | 2,8–5,3 s |
  | maior contexto de uma mensagem | ~1.650 tokens | ~2.100 tokens |

  O Haiku aceita o que o Jev aceita e mais a maior parte dos assuntos
  vizinhos: 8 de 12 candidatas numa mensagem, e duas entradas num simples
  "continuar". O Jev responde com uma probabilidade por entrada, então o
  limiar dele pode ser ajustado; o Haiku devolve uma lista. Com o limiar
  anterior do Jev, 0,5, entravam de 7 a 9 entradas desnecessárias. Reescrever
  a pergunta, mandar menos ou mais de cada entrada, uma pergunta de múltipla
  escolha e a média de várias perguntas não foram melhores que a própria
  variação do Jev entre execuções (cerca de 0,05).
- **Gabarito sintético** (`nomd eval`, 14/12/2026): 50 casos sobre um
  projeto fictício de 93 itens e 12 regras (35 mensagens, 8 claims, 6
  primeiros shows, 6 buscas, o início). Acerto é o que o agente precisava e
  veio; precisão, do que veio, quanto era preciso (o que o gabarito aceita
  sem precisar não conta nem a favor nem contra).

  | | sem juiz | Jev (gravado) |
  |---|---|---|
  | mensagens: acerto | 35 de 36 | 35 de 36 |
  | mensagens: precisão | 35 de 72 | 35 de 36 |
  | mensagens: tokens por mensagem | 327 | 160 |
  | claim: acerto / precisão | 8 de 8 / 8 de 29 | 6 de 8 / 6 de 6 |
  | primeiro show: acerto / precisão | 3 de 4 / 3 de 13 | 3 de 4 / 3 de 3 |
  | busca: acerto / precisão | 10 de 11 / 10 de 40 | igual |

  O juiz leva o ruído das mensagens e dos claims a quase nada e corta os
  tokens pela metade; nos claims, também deixou de fora 2 das 8 decisões e
  notas de que o trabalho precisava. Um "continuar" ou um "sim, pode
  seguir" sozinho traz 1 e 4 itens sem juiz, por verbos que os itens têm, e
  nenhum com ele. Buscar "remarcação" não acha os itens que dizem
  "remarcada" ou "remarcar". O projeto e o gabarito são nossos: leia-os
  como um teste que pega regressão, não como taxas de uso real.
- **Taxas de hit, ruído e miss em uso real** (`nomd stats` do nomd 0.4.0, o
  piloto, só neste repositório: sessões 1 a 64, de 06/12 a 25/12/2026). Conta
  o item que entrou inteiro, no início ou com uma mensagem, uma vez por
  sessão; o que veio só como linha de título não conta.

  | | sessões 1–64 | as últimas 20 (45–64) |
  |---|---|---|
  | mensagens que receberam contexto | 187 | 52 |
  | itens entregues | 380 | 34 |
  | hit: a sessão o alterou depois | 59 (16%) | 5 (15%) |
  | read: aberto depois, sem ser alterado | 12 (3%) | 0 |
  | **ruído: nenhum dos dois** | **309 (81%)** | **29 (85%)** |
  | misses: abertos ou alterados sem terem sido entregues nem listados pelo título | 653 | 363 |

  Quatro de cada cinco itens entregues foram ruído, e a taxa não estava menor
  no fim; o limite do próprio piloto para mexer nos pesos era cerca de 50%. O
  melhor sinal foi o item que o usuário citou pelo número: 24 de 45
  alterados, 36% de ruído. O que veio por busca de texto teve 87% de ruído
  (199 de 230), e por arquivo alterado no git, 91% (71 de 78). Dos 52 itens
  que o juiz de relevância manteve, 42 foram ruído (81%) por esta medida (o gabarito acima conta outra coisa,
  se o item era
  necessário), e também todos os 12 que entraram sem filtro quando
  ele falhou (em 6 das 187 mensagens).

  Limites destas taxas: ruído quer dizer "não tocado", então uma decisão que
  o agente leu no contexto e seguiu conta como ruído, e um hit não prova que
  foi a entrega do item que levou à alteração. Os misses são uma contagem,
  não uma taxa, e três sessões somam 381 dos 653. A seleção mudou durante o
  piloto (o juiz entrou em 08/12), então a primeira coluna mistura versões, e
  a segunda tem só 34 itens. É um projeto só, o próprio nomd, e um usuário só.

As contagens de tokens são estimadas como caracteres / 2,0, atrás de um
trait. Calibrada em 25/12/2026 contra a contagem real do Claude (a mesma com
Haiku 5.5, Sonnet 5.6 e Opus 5.6): o contexto em português que o nomd injeta
deu 2,08–2,51 caracteres por token, os handoffs com o menor valor, e o README
em inglês 2,84, então a estimativa erra para mais. Era caracteres / 2,2 desde
07/12/2026: os números de tokens acima, de antes de 25/12, que são estimativa
usam essa razão. `nomd calibrate` a mede de novo.

## Compilando

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --document-private-items --locked
```

O CI roda os mesmos quatro. Sem o `--document-private-items`, o `cargo doc`
não vê um link quebrado na documentação de um item privado do `nomd-core`, e o
CI falha nele. Ele roda os testes no Rust estável do dia, e os outros três na
versão em `LINT_TOOLCHAIN` (`.github/workflows/ci.yml`): um clippy mais novo
pode cobrar mais.

Rust 1.89 ou mais novo. `crates/nomd-core` é a biblioteca (esquema,
migrações, operações, busca, contexto, branches); `crates/nomd` é o binário
(CLI, servidor MCP, hooks, página web); `crates/nomd-win` guarda as chamadas
ao Windows que precisam de `unsafe`, que os outros dois proíbem (hoje uma: o
stdin, o stdout e o stderr do binário não são herdados pelos processos que
ele inicia). A documentação de cada módulo explica
como a sua parte funciona: a seleção de contexto em `context.rs`, a reversão
de branches em `branch.rs`, as checagens em `verify.rs`, os assuntos em
`topics.rs`, a página em `web.rs` (`cargo doc --open`).

Um build de desenvolvimento (um build de debug, ou um rodado de `target/`) não
migra sozinho o banco que encontra: depois de migrado, o nomd instalado que os
seus hooks rodam não o abriria mais. Aponte-o para uma cópia com `--db` ou
`NOMD_DB`, instale o build antes (`cargo install --locked --path crates/nomd`),
ou defina `NOMD_ALLOW_MIGRATE=1`.

## Licença

MIT OR Apache-2.0, à sua escolha.

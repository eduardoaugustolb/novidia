# CLI Interativa TUI, Desktop gpUI e Integração IDE

<sub><a href="cli-and-desktop.md">English</a> · <b>Português (BR)</b></sub>

O Ivvo oferece três interfaces locais conectadas ao mesmo backend em `http://127.0.0.1:8788`: a **CLI interativa TUI** em Rust (`bun run cli`, `tui/`), o **App Desktop nativo em Rust/gpUI** (`ivvo-app`) e o **launcher Rust `ivvo`** com suporte a ACP para IDEs.

## CLI Interativa TUI (`ivvo` / `bun run cli`)

Inspirada na experiência de terminal do `MoonshotAI/kimi-code`, a CLI (`tui/src/`) oferece um editor multi-linha, detecção de paste-burst, cards estruturados de tool calls/results, diffs por turno e sincronização em tempo real com o backend. Se instalada via [`install-cli.sh`](../install-cli.sh), use diretamente o comando global `ivvo` (ou `ivvo-backend` para gerenciar/autenticar o backend compartilhado).

A interface interativa abre em tela cheia, com histórico rolável acima do editor. A CLI e o Desktop são clientes do [harness compartilhado do Ivvo](architecture.pt-BR.md#harness-rust-compartilhado-ivvo-host--ivvo-runtime), que controla as sessões, monta o contexto e executa o loop do agente.

A tela inicial centraliza o monograma `i` em braille, a marca **Ivvo**, a diretriz *Your coding partner.* e a saudação *What should we build today?*, com o diretório, a branch, o modelo e o modo abaixo. O monograma é revelado linha a linha na abertura; defina `NO_MOTION=1` para abrir já completo. A marca é texto (não depende do protocolo de imagens do terminal), então acompanha o alinhamento do restante da TUI.

A interface usa a paleta Deep Pine & Mint (`#0b1918` de fundo, `#102320` de superfície, `#a3ead3` menta de destaque, `#f3faf7` texto principal). O composer tem moldura arredondada, placeholder e uma linha de atalhos, e a marca na barra de status tem um brilho periódico que também respeita `NO_MOTION=1`.

`Ctrl+V` cola texto ou adiciona imagens PNG ao rascunho, com limite total de 1 MiB por envio. No Linux, a TUI usa `wl-paste` no Wayland ou `xclip` no X11. A imagem só sai da TUI ao enviar a mensagem, quando segue em base64 para o backend configurado. O host grava os arquivos em `attachments/` no workspace e disponibiliza ao agente o caminho e os metadados.

`/new` abre uma conversa nova. Uma conversa com título padrão usa até 150 caracteres do primeiro prompt do usuário. O seletor de `/sessions` mostra o título e o ID de cada sessão. `/sessions <id>` abre a conversa diretamente. Ao sair, a CLI imprime `ivvo --session <id>` para retomar o chat ativo com o histórico salvo.

O comando `/sessions` lista primeiro a conversa com a mensagem de usuário ou assistente mais recente. No início do texto, ↑ recupera prompts enviados no chat ativo.

Na CLI, chamadas de ferramentas consecutivas aparecem recolhidas durante a conversa e ao reabrir a sessão. Clique na contagem para ver as chamadas e os resultados ou use Ctrl+O para expandir ou recolher todos os grupos.

Ao rolar para cima, clique em **↓ Latest** ou pressione **Alt+B** ou **Esc** para voltar ao fim e acompanhar as novas mensagens.

As respostas do assistente são renderizadas como Markdown visual no chat, durante o streaming e ao reabrir a sessão: títulos, negrito/itálico/tachado, código inline, blocos de código com barra lateral, listas e listas de tarefas, citações, linhas horizontais, links e tabelas respeitam a largura atual do terminal (`NO_COLOR` desliga o estilo na hora, a estrutura permanece).

`/goal <objetivo>` define o objetivo atual da sessão, `/goal` o mostra e `/goal clear` o encerra. O objetivo fica no estado compartilhado do planner, aparece no painel **Plano** do Desktop e é reinjetado como contexto a cada turno, para o agente seguir trabalhando nele entre mensagens e registrar progresso com a tool `progress` somente com evidência real.

Trabalhos longos não precisam mais de loops de polling. `job_start` executa um comando em segundo plano e devolve o id na hora; `wait` bloqueia em eventos em vez de sondar — `wait(mode="job", job_id=…)`, `wait(mode="file", path=…, contains=…)` ou um webhook local descartável (`wait(mode="webhook_open")` devolve uma URL loopback para entregar ao serviço externo, depois `wait(mode="webhook_await", id=…)`). Toda espera aceita `timeout_ms`: no estouro, devolve o estado atual para o agente inspecionar, mudar de estratégia ou declarar o bloqueio em vez de ficar travado. `job_inspect` lê a saída até o momento e `job_kill` encerra um job.

A delegação executa em paralelo. `delegate` com `background=true` cria um subagente e devolve seu `child_id` na hora; várias chamadas `delegate(background=true)` rodam ao mesmo tempo enquanto o pai segue trabalhando. `subagent_wait` (também com teto de tempo) coleta a resposta final de cada filho, `subagent_message` entrega continuações a um filho em execução — inclusive entre subagentes irmãos, que se coordenam autonomamente pelos ids em `subagent_list` e reportam ao pai pelas respostas finais — e `subagent_interrupt` para o turno atual de um filho. As descrições das tools ensinam esse padrão ao modelo.

Uma meta ativa pode estender um turno produtivo até quatro ciclos de 32 rodadas. O agente consulta o estado atual do planner em cada rodada. Use `set_goal` com `criterion_evidence` (IDs dos critérios associados a resumos da verificação) antes de concluir a meta. Cada subagente tem 48 rodadas por padrão. A chamada síncrona de `delegate` retorna o ID do filho existente se ele ainda estiver em execução após 60 segundos. Use `delegate(background=true)` em tarefas longas e colete o resultado com `subagent_wait`, com teto de 60 segundos por espera.

A CLI salva o modelo interativo, o modo Plano e o objetivo pela workspace da sessão — não só pelo diretório de lançamento — sempre que eles mudam, então retomar com `--session` de outro diretório e até um terminal encerrado à força os preservam. As preferências ficam localmente em `$IVVO_HOME/cli/workspaces/` (`~/.ivvo/cli/workspaces/` por padrão). A opção `--model` tem prioridade. O modo de aprovação é uma configuração compartilhada do backend persistida nos settings do host (`approvalMode` em `~/.ivvo/settings.json`), então Normal/Accept Edits/YOLO também sobrevive a reinícios do host.

### Opções de linha de comando

```sh
bun run cli [opções]
bun run cli --prompt "Explique backend/src/backend_hub/mod.rs" --model orchestrator
```

| Flag | Descrição |
| --- | --- |
| `-p, --prompt <texto>` | Executa um único prompt em modo não interativo e encerra |
| `-m, --model <id>` | Modelo ou alias: `orchestrator`, `glm`, `minimax`, `inkling`, `kimi` |
| `--mode <modo>` | Modo de aprovação inicial: `normal`, `accept_edits` ou `yolo` |
| `-s, --session <id>` | Conecta a uma sessão existente pelo ID |
| `-r, --resume` | Retoma a sessão mais recente do diretório atual |
| `--backend <url>` | Conecta a uma URL específica do backend (padrão `http://127.0.0.1:8788`) |
| `--no-spawn` | Falha em vez de iniciar o backend local automaticamente |
| `-h, --help` / `-v, --version` | Exibe ajuda ou versão |

### Atalhos de teclado

| Tecla | Ação |
| --- | --- |
| `Shift+Tab` | Alterna o modo de aprovação (`Normal` → `Accept Edits` → `YOLO`) |
| `Y` / `A` / `N` | No painel de aprovação, aprova uma vez, permite na sessão ou nega. As três ações também aceitam clique |
| `Alt+M` | Abre o seletor interativo de modelos. `Ctrl+M` também funciona em terminais com suporte a teclas estendidas |
| `Alt+A` | Abre o seletor de subagentes da sessão atual. Use ↑/↓ e Enter para acompanhar a atividade ao vivo. Na tela de atividade, `Ctrl+C` interrompe apenas o filho selecionado e `Esc` volta ao seletor. Pressione `Esc` novamente para voltar à conversa |
| `Ctrl+C` | Cancela o turno ativo (pressione novamente ou quando ocioso para sair) |
| `Ctrl+L` | Redesenha a tela |
| `Ctrl+V` | Cola texto ou adiciona uma imagem PNG ao rascunho |
| `Esc` | Contextual, nesta ordem: fecha o autocomplete ou o seletor aberto, remove a última imagem do rascunho, volta ao fim de um transcript rolado e só então cancela o turno ativo |
| `Shift+Enter` / `Alt+Enter` / `Ctrl+J` | Insere quebra de linha no prompt |
| `Tab` | Autocompleta comandos `/slash`, arquivos com `@` e skills com `$` |

### Comandos `/slash`

| Comando | Aliases | Finalidade |
| --- | --- | --- |
| `/new [título]` | — | Cria uma nova sessão no workspace atual |
| `/sessions [id]` | `/session` | Abre o seletor de sessões do workspace (↑/↓, Enter, Esc) ou troca por ID ou número da lista |
| `/model [id]` | `/m` | Troca o modelo ativo ou abre o seletor |
| `/skills` | — | Atualiza e lista as skills que aceitam invocação direta |
| `/skill:<nome> [argumentos]` | — | Envia a invocação à sessão atual com o modelo ativo |
| `/mode [normal\|accept_edits\|yolo]` | `/approval` | Exibe ou altera o modo de aprovação de ferramentas |
| `/btw <pergunta>` | — | Faz uma pergunta lateral sem interromper a sessão principal |
| `/plan [on\|off\|tarefa]` | — | Alterna modo planejamento ou solicita um plano de implementação |
| `/goal [objetivo\|show\|clear]` | — | Define, mostra ou encerra o objetivo atual da sessão |
| `/compact` | — | Compacta o histórico de conversa da sessão |
| `/diff` | — | Mostra os diffs de arquivos gravados na sessão atual |
| `/backend` | `/status` | Inspeciona o estado do backend compartilhado e do orquestrador |
| `/update [apply]` | — | Verifica ou aplica atualização da CLI/backend via GitHub Releases |
| `/help` | `/h`, `/?` | Lista comandos `/slash` e atalhos |
| `/quit` | `/exit`, `/q` | Encerra a CLI |

No seletor de modelos, use ↑ e ↓ para navegar, Enter para confirmar e Esc para voltar ao editor. Digite `/` no editor para ver as sugestões de comandos e skills.

Use `@arquivo` para incluir um arquivo do workspace no contexto e `$skill` para carregar uma skill no mesmo turno. As sugestões aparecem enquanto você digita. Para caminhos com espaços, o autocomplete insere a forma `@"pasta com espaços/arquivo.md"`.

O comando `/plan` da CLI e o botão **Plano** do Desktop enviam a mesma opção de planejamento ao harness. A opção acompanha cada envio. Ela orienta o modelo a investigar e propor um plano com ações de leitura. As permissões das ferramentas seguem o modo de aprovação da sessão.

No início de um turno na CLI ou no Desktop, o modelo recebe os nomes e resumos das skills disponíveis para invocação automática no workspace. Quando uma skill se aplica, o modelo pode carregar suas instruções completas pela ferramenta `skill`. Uma skill com `disable-model-invocation: true` fica fora desse catálogo e pode ser invocada pelo usuário se aceitar invocação direta.

O runtime poda saídas grandes de ferramentas na cópia enviada ao modelo e mascara observações antigas quando o histórico estimado passa de 32 mil tokens. O histórico salvo permanece disponível. Use `/compact` para substituir intencionalmente o histórico por uma versão resumida. O proxy usa 32 mil tokens estimados como alvo de redução e, quando conhece a janela do modelo, reserva espaço para a saída e aproveita a capacidade restante do modelo. Os logs do proxy registram tamanho da entrada, fila, primeiro evento e primeira saída após o despacho.

O runtime bloqueia chamadas duplicadas no mesmo lote e limita repetições ao longo do turno. Após duas rodadas sem chamadas bem-sucedidas, orienta o modelo a mudar de abordagem ou explicar o bloqueio. Se a estagnação continuar, encerra o turno como incompleto. Após uma edição ou outro comando de shell bem-sucedido, o agente pode repetir leituras e verificações.

O harness repete uma resposta vazia uma vez. Se ela continuar vazia, o turno termina com erro. Ao atingir o limite de saída do modelo, o agente pede uma continuação concisa até duas vezes seguidas, dentro do orçamento do turno. Itens que o agente criou ou atualizou no turno devem ser concluídos, cancelados ou marcados como bloqueados antes da resposta final em modo de execução. Uma interrupção depois de saída parcial preserva o texto já exibido e descarta chamadas de ferramenta pendentes. Ao atingir o limite de rodadas, a sessão registra que a tarefa ficou incompleta.

## App Desktop Nativo (`desktop/app`, gpUI)

Construído em Rust com **gpUI** (sem Electron, sem navegador embutido) com a [paleta Ivvo](../brand/README.pt-BR.md): Deep Pine (`#0B1918` de fundo, `#102320` de superfície, `#A3EAD3` destaque menta) por padrão e tema claro Frost & Deep Pine (`#F3FAF7` de fundo, `#EAF5F0` de superfície, `#093E39` destaque pinho):

- **Imagens no compositor:** `Ctrl+V` coloca imagens PNG, JPEG, GIF ou WebP na fila acima do campo, com limite total de 1,4 MB. Clique na miniatura para abrir a prévia, pressione `Esc` para fechá-la ou use **×** para remover a imagem. A fila fica em memória até o envio. As imagens seguem em base64 para o host, que grava os arquivos em `attachments/` no workspace e fornece ao agente o caminho e os metadados.
- **Conversas em andamento:** a barra lateral exibe três pontos ao lado do nome. Clique em **⋯** ou use o botão direito sobre a conversa para abrir as ações.
- **Barra lateral de pastas de projeto:** gerencia múltiplos diretórios de workspace salvos em `~/.ivvo/projects.json` e sincronizados em tempo real via `/api/projects`. Permite alternar rapidamente entre projetos e manter sessões agrupadas por pasta.
- **Aprovações em linguagem natural:** cada chamada pendente exibe título legível, descrição em linguagem natural (`format_tool_natural_summary`), alvo afetado, nível de risco (`read`, `edit`, `command`, `destructive`) e estatísticas de diff, com opções **Aprovar**, **Permitir na sessão** e **Negar**.
- **Modos de aprovação sincronizados:** pill interativa no compositor para alternar entre **Normal** (pergunta em mutações/comandos), **Accept Edits** (aprova edições de arquivo automaticamente, mantendo confirmação para shell/remoção) e **YOLO** (execução automática), sincronizada via `/api/approval-mode` com a CLI.
- **Terminal PTY integrado:** instâncias PTY reais (`ivvo-terminal`, até 8 por host) com suporte a redimensionamento, entrada contínua e streaming de saída.
- **Heatmap de atividade estilo GitHub:** grade de `53×7` semanas na aba **Atividade**, com alternância entre **Gerações** e **Tokens**, seleção interativa de dia e escala de intensidade em 5 níveis.
- **Ferramentas do workspace e contexto:** DockKit com navegador real de arquivos, visão **Trajetória**, medidor de uso da janela (`ContextMeter`), popups instantâneos `/` e `@`, renderizador nativo de Markdown e blocos `<think>` colapsáveis, além das abas de monitoramento do proxy NVIDIA.
- **Perfis e chaves no boot:** ao subir o backend compartilhado, o app usa `--all-accounts --nvidia-api`, carregando todos os perfis de `.playground/accounts` e as chaves de `.playground/keys.env`. Defina `IVVO_BACKEND_ALL_ACCOUNTS=0` para permitir que `PLAYGROUND_ACCOUNTS` selecione os perfis. Sem essa lista, todos os perfis locais são carregados. Defina `IVVO_BACKEND_NVIDIA_API=0` para desativar as chaves de API no boot.

## Binário `ivvo` e Integração IDE (ACP)

O binário Rust `ivvo` (`desktop/crates/cli`) expõe subcomandos diretos e o **Agent Client Protocol (ACP)** via JSON-RPC sobre `stdin`/`stdout` para editores e IDEs compatíveis:

```sh
ivvo acp [--profile <nome>] [--model <id>] [--base-url <url>]
```

### T3 Code

No servidor onde o T3 Code executa os agentes, prepare o backend Ivvo em `http://127.0.0.1:8788` conforme o [guia de configuração](../README.pt-BR.md). Na raiz deste checkout, rode:

```sh
bun run t3:setup
```

O comando compila o launcher e cadastra **Ivvo** no T3 Code v0.1.13 ou posterior com suporte a ACP local. Ele grava o caminho absoluto do executável e o argumento `acp` em `$T3CODE_HOME/userdata/settings.json` (por padrão, `~/.t3/userdata/settings.json`). Se o servidor usa outro `--base-dir`, passe o mesmo caminho em `T3CODE_HOME` ao rodar o setup. Depois, selecione **Ivvo** e um modelo ao iniciar uma thread.

Por padrão, o launcher reutiliza um host do harness já disponível ou inicia um host no processo ACP. Para escolher outro perfil, acrescente `--profile` e o nome do perfil em linhas separadas. `--base-url` indica o endereço do proxy NVIDIA e `--model` escolhe o modelo inicial. O diretório da thread ou worktree é passado ao harness como workspace. O harness mantém seu histórico local no banco `$IVVO_HOME/<perfil>/sessions.db` e envia os prompts e o contexto selecionado ao backend configurado.

O ACP v1 expõe catálogo e seleção de modelos, sessões com listagem, retomada e replay de mensagens e ferramentas, respostas em streaming, chamadas de ferramentas, aprovações, perguntas por formulário e cancelamento. A seleção de modelo durante a sessão vale para a conexão ativa. Configure MCP no próprio harness. O transporte recebe texto e contexto textual embutido. Imagens, áudio e encaminhamento de MCP do cliente ainda ficam fora da integração.

Use `bun run t3:test` para validar a ponte ACP com o backend simulado local.

[Configuração de agentes ACP no T3 Code](https://github.com/pingdotgg/t3code/blob/v0.1.13/docs/user/providers-acp.md)

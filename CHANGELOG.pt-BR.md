# Changelog

<sub><a href="CHANGELOG.md">English</a> · <b>Português (BR)</b></sub>

Todas as mudanças relevantes deste projeto serão registradas neste arquivo.

O formato segue o [Keep a Changelog](https://keepachangelog.com/pt-BR/1.1.0/) e o projeto pretende adotar [Versionamento Semântico](https://semver.org/lang/pt-BR/) quando houver releases.

## [Não lançado]

### Adicionado

- Hook git de coautoria (`.harness/hooks/prepare-commit-msg`, `.harness/hooks/commit-msg`, `.harness/coauthor.ts`) e atribuição integrada no `HarnessToolMiddleware` do runtime Ivvo para adicionar ou normalizar `Co-authored-by: Ivvo <ivvo@eduardoaugusto.work>` em commits git (configurável por `IVVO_COAUTHOR_NAME`, `IVVO_COAUTHOR_EMAIL`, `IVVO_COAUTHOR_MODE` e `IVVO_NO_COAUTHOR=1`).

### Alterado

- Rebrand completo de **Novidia** para **Ivvo** (`eduardoaugustolb/ivvo`, `@withivvo`): novos tokens e ativos vetoriais Pine & Mint (`brand/icon.svg`, `brand/ivvo-dark.svg`, `brand/ivvo-light.svg`), binários e identificadores atualizados (`ivvo`, `ivvo-backend`, `ivvo-app`) e fallback compatível para variáveis `NOVIDIA_*`, `~/.novidia/`, `novidia/backend/.playground` e cabeçalhos `x-novidia-*` legados.

### Corrigido

- O adaptador OpenAI normaliza argumentos inválidos de chamadas de ferramenta ao reenviar o histórico, evitando que um erro antigo de ferramenta bloqueie novos turnos.
- O harness de agente em Rust agora deriva o orçamento de contexto e os limites de saída do catálogo do modelo em vez de tetos fixos de 32k/4096, resume automaticamente o histórico acima do orçamento antes de mascarar resultados antigos, expõe lembretes de repetição como conteúdo visível, oculta aliases do workspace do modelo, limita as tools MCP por sessão a 64, mantém cache dos schemas por execução e encerra continuações forçadas só-texto em vez de queimar todo o orçamento de rodadas.

- Na TUI, o `Esc` agora respeita a prioridade anunciada enquanto um turno roda: fecha o seletor ativo, remove a última imagem do rascunho ou volta ao fim de um transcript rolado antes de cair no cancelamento do turno. Antes o cancelamento vinha primeiro, então o `Esc` cancelava a stream mesmo com o hint **↓ Latest** prometendo voltar ao fim.
- Corrigida a perda de eventos ao vivo na TUI quando o hub não conseguia reconectar ao host na primeira tentativa. Quadros SSE interrompidos são recuperados a partir do último evento completo.

### Adicionado

- O T3 Code pode executar o harness Ivvo como provedor ACP local. Use `bun run t3:setup` para compilar e cadastrar o launcher com streaming, modelos, retomada de sessões, aprovações, perguntas por formulário e cancelamento.
- Metas ativas podem estender um turno produtivo até quatro ciclos. O planner registra evidências por critério e rejeita conclusão com critérios ou métricas pendentes. A espera por subagente tem teto de 60 segundos e inclui o relatório parcial quando o filho esgota as iterações.
- Na TUI, `Alt+A` abre o seletor de subagentes da sessão atual. Selecione um filho para acompanhar a atividade ao vivo, pressione `Ctrl+C` para interrompê-lo e use `Esc` para voltar.
- Turnos interrompidos podem ser reenviados sem um novo prompt: após um cancelamento ou erro, `Ctrl+R` na TUI retoma a sessão a partir do histórico persistido pelo novo endpoint `POST /sessions/{id}/continue` do host (o hint do composer anuncia isso enquanto o reenvio está disponível). O `Esc` também cancela de forma confiável em terminais com protocolo kitty, onde a tecla não chega mais como byte ESC puro.
- A stream de eventos da TUI ganhou timeout de leitura de 45s (acima do heartbeat de 15s do hub) e ressincroniza a sessão aberta após reconectar, para que um restart do backend não deixe mais o chat congelado enquanto o agente continua rodando.
- A aba de perfis do dashboard ganhou um botão Parar que interrompe o processamento em andamento naquele perfil sem afetar os demais nem os pedidos futuros.
- Pasta separada `backend/` com o port completo em Rust do backend TypeScript (proxy OpenAI/Anthropic, orquestrador, ponte de visão, gate/flights, estado SQLite do dashboard, supervisor com restart gracioso, backend hub, automação Chromium via CDP substituindo o Playwright), desenvolvido com TDD e testes de paridade de saída contra a implementação TS (ajuda/models/erros da CLI byte-idênticos, `/v1/models`, configuração de boot e restart do supervisor). O backend TypeScript em `backend/` foi removido: o port Rust é agora o único backend e o padrão de produção — ver `backend/README.md`.
- Pasta separada `tui/` reconstruindo toda a CLI/TUI em Rust (port da pi-tui: alt-screen, editor, autocomplete, busca, mouse; app: home, chat, slash commands, cliente SSE do backend) com testes de paridade — ver `tui/PARITY.md`. A TUI em TypeScript de `tui/` foi removida: a TUI Rust é agora o único cliente CLI.
- Rust é agora o padrão em tudo: `bun run playground`/`backend`/`cli` compilam e executam os binários Rust, os instaladores baixam/compilam o backend e a CLI Rust por padrão, o desktop inicia automaticamente o binário backend Rust, e o CI compila/testa `backend/` e `tui/` (`.github/workflows/rust.yml`); as releases publicam `novidia-backend-<tag>-x86_64.tar.gz` e `novidia-cli-<tag>-x86_64.tar.gz`. A autoatualização agora aplica esses assets de release em vez de recompilar do tarball-fonte.
- As respostas do assistente são renderizadas como Markdown visual no chat da CLI (títulos, ênfase, blocos de código, listas, citações, links e tabelas), durante o streaming e ao reabrir a sessão.
- `/goal <objetivo>` define o objetivo da sessão (mostrado com `/goal`, encerrado com `/goal clear`); o objetivo vive no estado compartilhado do planner e é reinjetado como contexto a cada turno.
- Nova tool `wait`: bloqueia em um job em segundo plano, em um arquivo ou em um webhook local descartável (`webhook_open`/`webhook_await`), sempre com teto de `timeout_ms`, em vez de loops de polling. As descrições de `job_start` agora ensinam o padrão de segundo plano para comandos longos.
- Subagentes em paralelo: `delegate(background=true)` cria filhos que executam concorrentemente e devolve o `child_id` na hora; a nova tool `subagent_wait` coleta resultados com timeout, e `subagent_message` coordena filhos em execução, inclusive autonomamente entre irmãos.

- Ao rolar para cima, clique em **↓ Latest** ou pressione **Alt+B** ou **Esc** para voltar ao fim e acompanhar as novas mensagens.

- A CLI gera títulos padrão a partir do primeiro prompt, mostra os IDs em `/sessions`, imprime o comando de retomada ao sair e lembra modelo e modo Plano por diretório de trabalho.

- A CLI/TUI ganhou uma tela inicial própria: gravura do canivete em braille, centralizada e alinhada à baseline do terminal, saudação `What should we build today?` e a diretriz `A pocketknife for local AI.` A gravura é revelada linha a linha na abertura como assinatura visual (desativável com `NO_MOTION=1`).
- O composer tem moldura arredondada em bronze, placeholder e uma linha de atalhos. As mensagens do usuário aparecem em blocos com fundo bronze escuro e rótulo `You`, e a marca na barra de status tem um brilho periódico que respeita `NO_MOTION=1`.
- `Ctrl+V` cola texto ou anexa imagens PNG no composer. `Esc` remove a última imagem do rascunho.
- O autocomplete do composer cobre arquivos com `@` e skills com `$`.
- O harness compartilhado carrega skills, servidores MCP, hooks e instruções de `.agents` e `.novidia`, com configuração global e isolamento por workspace.

- A CLI lista skills com `/skills`, oferece `/skill:<nome>` no autocomplete e usa o runtime compartilhado do Desktop para aplicar as instruções à sessão.

### Alterado

- O dashboard web adota a paleta Warm Obsidian e a navegação do app desktop. Cada seção tem seu próprio título, e as ações de perfil ficam em Perfis.

### Corrigido

- `serve` carrega todos os perfis locais no rodízio ao iniciar sem uma seleção de contas, inclusive em instalações sem o perfil `default`. Também carrega as chaves NVIDIA configuradas para permitir a troca de origens pelo painel em tempo real e aplica as preferências salvas de máscara do Chromium na inicialização.
- O agente desktop recebe critérios e métricas da meta, preserva as instruções do turno ao tentar novamente após excesso de contexto e reconhece comandos encerrados por sinal como falhas.
- Os avisos de repetição orientam o agente desktop a retomar a tarefa. O modo Goal permite uma rodada de recuperação com ferramentas dentro do limite do turno.

- A próxima geração recebe o resultado da reinicialização da aba mesmo em caso de erro. A abertura cancelada do navegador libera o perfil e o fluxo Anthropic permite trocar de modelo antes do primeiro evento emitido.
- O backend libera vagas canceladas, preserva eventos UTF-8 fragmentados e IndexedDB salvo, e informa tempos de geração sem abrir abas extras para salvar origens inativas.

- Aguarda o botão Send ficar clicável e aciona a política de retentativas se o navegador não enviar o pedido de geração em 15 segundos após o clique.

- Preserva os eventos do Chromium durante picos e permite que a TUI processe o stream enquanto define o título da sessão.

- O status de conexão cabe na navegação do dashboard em larguras menores, e o cabeçalho de Logs foi simplificado.

- A TUI indica quando o agente está pensando, trabalhando ou aguardando uma ferramenta, MCP ou subagente. O cancelamento interrompe requisições silenciosas e libera o perfil. Leitores do stream deixam de perder avisos de conclusão.

- Apertar Esc agora cancela a geração em andamento na TUI, como promete a dica do composer. Antes, só o Ctrl+C cancelava.
- Clicar no cabeçalho de um grupo de ferramentas agora alterna a expansão em sessões roladas. A síntese do clique era pulada quando o release não tinha handler, e o deslocamento de rolagem era contado duas vezes no despacho do mouse.
- As contagens em andamento por perfil no dashboard agora caem assim que a geração termina, em vez de permanecerem enquanto o voo concluído fica na janela de reuso.
- Gerações agora terminam assim que o modelo envia o motivo de término, em vez de esperar o stream do transporte fechar, o que podia travar em andamento e manter o perfil ocupado muito depois de a resposta estar completa.
- Localizadores de página por role voltam a encontrar elementos. O construtor de consulta por predicado estava sem a instrução de retorno, então o campo de chat e o botão de enviar nunca combinavam e toda geração do Playground travava esperando elementos.
- As páginas do Playground não falham mais com ERR_HTTP2_PROTOCOL_ERROR depois da restauração de uma sessão salva. Cookies de sensor de bot agora são filtrados no momento da restauração porque o servidor valida esses cookies contra a sessão do navegador que os criou, e cada conta agora tem seu contexto de navegador isolado em vez de compartilhar o contexto padrão.
- O seletor de sessões não abre mais vazio quando o host envia campos de texto nulos como model. Valores nulos agora são lidos como texto vazio e cada sessão é interpretada de forma independente.
- O aviso de atualização da TUI agora sempre revalida no GitHub ao abrir, em vez de mostrar o status cacheado de 6 horas do backend.
- O fundo dos balões de mensagem do usuário não vaza mais para as linhas seguintes (o reset de linha era cortado em largura exata do terminal).
- Os assets do dashboard agora são servidos com `Content-Type` por extensão do arquivo (HTML/CSS/JS/imagens). Sem ele, o navegador mostrava o HTML do painel como texto puro em vez de renderizá-lo.
- Fechar a janela do Chromium durante um login do Playground não trava mais o backend: os envios CDP agora abortam quando a conexão morre e as páginas reportam fechadas a partir da conexão morta, então o login assistido termina com “O Chromium foi fechado antes de o Playground confirmar o login.” em vez de girar para sempre.
- A CLI agora lembra o último modelo, o modo Plano e o objetivo por workspace da sessão (salvos imediatamente a cada mudança, inclusive ao retomar com `--session` de outro diretório), e o modo de aprovação persiste nos settings do host em vez de voltar para Normal a cada reinício.

- Na CLI, chamadas de ferramentas consecutivas aparecem recolhidas durante a conversa e ao reabrir a sessão. Clique na contagem para ver as chamadas e os resultados ou use Ctrl+O para expandir ou recolher todos os grupos.

- O comando `/sessions` lista primeiro a conversa com a mensagem de usuário ou assistente mais recente. No início do texto, ↑ recupera prompts enviados no chat ativo.

- O terminal mantém as respostas do assistente e as saídas das ferramentas em ordem, inclusive a conclusão após as ferramentas terminarem.

- O painel de aprovação do terminal exibe as cores corretamente, mostra o comando de shell completo e facilita a leitura das três decisões.

- O seletor interativo de `/sessions` voltou a abrir e permite navegar pelo teclado.

- O Kimi repete até cinco vezes após HTTP 503 da origem, com no máximo cinco segundos de espera acumulada antes de devolver o erro.

- O harness sinaliza respostas vazias persistentes, streams interrompidos e limite de rodadas. Comandos distintos com saída idêntica podem avançar e verificações podem ser repetidas após outra ação no shell.

- A TUI mantém o pedido de aprovação fora do histórico e exibe ações clicáveis com atalhos `Y`, `A` e `N`, inclusive em terminais com protocolo Kitty. O compositor volta após a resolução e o pedido continua disponível para tentar novamente se o envio falhar.

- O comando instalado `novidia-backend`, quando chamado sem argumentos, inclui todos os perfis locais no rodízio ao iniciar.

- O proxy usa a janela conhecida do modelo e reserva espaço para a saída. O runtime reduz observações antigas na cópia do prompt e preserva o histórico salvo até o usuário solicitar `/compact`. Os logs de geração separam o primeiro evento da primeira saída.
- O agente identifica rodadas sem progresso mesmo quando variam os argumentos ou IDs das chamadas. O harness orienta a recuperação, interrompe ciclos persistentes e permite verificar novamente após uma edição.
- O agente recebe os resumos das skills invocáveis no início do turno e carrega suas instruções sob demanda. Skills com invocação pelo modelo desabilitada ficam fora desse catálogo.
- O Desktop segue a paleta oficial Novidia no tema escuro, com uma variante clara neutra e prévias que usam as cores reais de cada tema.
- O Desktop mostra dicas de botões após 1,5 s, indica conversas em andamento e agrupa ações de sessão no menu de três pontos ou no clique direito. O compositor mantém o cursor visível em rascunhos longos e aceita imagens coladas com prévia antes do envio. As notificações de erro preservam o foco e o AppImage usa o ícone quadrado do aplicativo.
- A CLI/TUI mantém as respostas em tempo real na conversa que as originou, mesmo quando outro chat está aberto.

- O backend conecta ao host Rust descoberto depois do start e começa a propagar os eventos de sessão em `/api/events`; a CLI deixa de ficar presa em `Requesting...` quando o backend sobe antes do Desktop. Se o host cair ou reiniciar, a próxima requisição redescobre/relança o host e repete uma vez.
- `/new` agora limpa o histórico exibido, descarta o estado do turno e volta para a home da nova sessão; antes só criava a sessão no backend e deixava a conversa anterior na tela. `/sessions <id>` também limpa a tela e reidrata até 60 mensagens da sessão escolhida.
- A gravura da CLI deixou de ser um PNG enviado pelo protocolo Kitty em células de 16×5. O desalinhamento em relação à borda e ao texto desapareceu porque a marca passou a ser braille/texto, com largura calculada pela própria TUI.

- CLI e Desktop enviam o modo de planejamento ao mesmo harness, que aplica a orientação ao contexto de cada turno.
- O harness bloqueia chamadas de ferramenta idênticas após duas tentativas no turno e encerra a geração se o modelo continuar pedindo apenas chamadas bloqueadas.

- `/model` e `Alt+M` abrem o seletor de modelos no lugar do editor. As setas navegam, Enter confirma e Esc volta ao editor.

### Alterado

- A CLI adota a estrutura em tela cheia do Kimi Code, com histórico rolável, editor fixo e tela de boas-vindas com a marca e as informações do Novidia.
- Os instaladores `install-cli.sh` e `install-desktop.sh` atualizam o backend compartilhado quando a revisão de origem (commit, tag ou branch) muda, em vez de manter uma cópia antiga; `--update-backend` continua forçando a reinstalação.
- O cache do Cargo no CI aponta para `desktop/target` (antes restaurava `desktop/desktop/target`), reutilizando as dependências compiladas e encurtando o build do AppImage no GitHub Actions. Os workflows de qualidade e AppImage cancelam execuções obsoletas do mesmo branch.

### Adicionado

- Login assistido gravável: o primeiro `playground login` registra as ações do usuário em `<conta>/login-flow.json` (cliques, campos e valores digitados, com timing/posição variados na reprodução) e as renovações seguintes são reproduzidas automaticamente, sem interação. Se a reprodução falhar, o login assistido abre sozinho e regrava o fluxo. `login --record` força uma nova gravação a partir de uma sessão limpa.
- Email por conta: o cookie `__ngc_ui` (com fallback para o `localStorage` do Playground) identifica o email e a organização de cada perfil, persistidos em `<conta>/account.json` e exibidos somente na aba **Perfis** do dashboard. `rename` preserva e `logout` remove esses arquivos.

### Alterado

- Roteamento do Garçom Inteligente: `planning` (planejamento, decisão do orquestrador e tarefas complexas) passa a liderar com `moonshotai/kimi-k3.1-pro`; `coding` (implementações rápidas) lidera com `thinkingmachines/inkling-2-mini`; `z-ai/glm-5.3-flash` e `minimaxai/minimax-m3.1-flash` (alternativa quando o GLM estiver instável) viram fallbacks de todos os tiers. O adapter `thinkingmachines/inkling-2-small` foi substituído por `thinkingmachines/inkling-2-mini` e `mistralai/mistral-large-4-1t-a52b` foi removido da lista de adapters e do Vision Bridge.
- O gate de escopo (`.harness/scope.ts`) passa a ler os orçamentos de `.harness/scope.json` (padrão: 25 arquivos, 500 linhas, 8 commits). O arquivo registra o **orçamento de pouso** da entrega do runtime desktop Rust (500 arquivos, 120.000 linhas, 8 commits por PR) e deve ser reapertado para o padrão em PR seguinte. Detalhes em `CONTRIBUTING.md`.
- O desktop passa a iniciar o backend gerenciado com `--all-accounts --nvidia-api`, carregando todos os perfis locais e chaves de API. Pode ser desligado com `NOVIDIA_BACKEND_ALL_ACCOUNTS=0` e/ou `NOVIDIA_BACKEND_NVIDIA_API=0`.

### Corrigido

- Backend unificado passa a expor `GET /api/health` (encaminhado ao `/health` do host Rust). Sem isso, o supervisor do app nativo sondava `/api/health`, recebia `404` e reiniciava a conexão em laço contínuo mesmo com o host saudável.
- `cli/src/tui.ts`: completada a migração para o motor `pi-tui`. Sobravam chamadas a métodos/funções que não existiam (`this.dim`, `this.writeLine`, `this.submitPrompt`, `this.executeSlash`, `this.cycleApprovalMode`, `this.resolvePendingApproval`), que derrubavam a CLI no aviso de atualização, no Enter do editor, no Shift+Tab e nas teclas de aprovação. O `redrawPrompt`/streaming também não escreve mais ANSI cru no stdout quando o `pi-tui` está ativo. Corrigido ainda o atalho `Ctrl+M`, que colidia com `Enter` (`\r`) e abria o seletor de modelo a cada envio; agora usa `parseKey` em vez de `matchesKey`.

### Adicionado

- Rebrand do projeto para **Novidia** (`eduardoaugustolb/novidia`), com logotipo em `brand/engraving.png`, novos metadados do repositório e documentação modularizada em `docs/` (`architecture.md`, `installation.md`, `orchestrator.md`, `configuration.md`, `api-and-telemetry.md`, `cli-and-desktop.md` e `deepseek-harness-gap.md`).
- Instaladores separados para cada cliente (`install-cli.sh` e `install-desktop.sh`) que verificam automaticamente se o backend compartilhado (`~/.local/share/novidia/backend`) já está instalado e só o baixam quando necessário.
- Suporte multi-projeto simultâneo no host Rust (`POST /workspaces`, `GET /workspaces` e `?root=`) sem reiniciar o host nem encerrar agentes ativos ao trocar de pasta.
- Sistema de self-update no backend (`src/updater.ts`, `/api/update/*`, `NOVIDIA_AUTO_UPDATE`), na CLI (`novidia update`, `/update`) e no AppImage desktop (`desktop/app/src/updater.rs`), além de workflow de release automática na `main` (`.github/workflows/release.yml`, sempre `v0.MINOR.PATCH`).
- Backend local unificado em `http://127.0.0.1:8788` (`bun run backend` / script legado `novidia`, hoje `bun run ivvo`), descoberta atômica em `~/.novidia/backend.json`, barramento em tempo real via SSE (`GET /api/events` com `Last-Event-ID`) e WebSocket (`WS /api/ws`), além de gerenciamento de pastas de projeto (`/api/projects`).
- Orquestrador **Garçom Inteligente** (`"model": "orchestrator"`): classifica requisições em `planning` (`z-ai/glm-5.3-flash`, `minimaxai/minimax-m3.1-flash`), `coding` (`thinkingmachines/inkling-2-small`) e `extreme` (`moonshotai/kimi-k3.1-pro`) por contexto, ferramentas recentes, palavras-chave e escalonamento automático em loops de erro, além de suporte ao modelo `mistralai/mistral-large-4-1t-a52b`.
- CLI interativa TUI em TypeScript (`bun run cli`, inspirada no `MoonshotAI/kimi-code`) com editor multi-linha, seletor interativo de modelo (`Ctrl+M`), alternância de modo de aprovação (`Shift+Tab`), execução one-shot (`--prompt`), retomada (`--resume`) e comandos `/new`, `/sessions`, `/model`, `/mode`, `/btw`, `/plan`, `/compact`, `/diff`, `/backend`, `/help` e `/quit`.
- Rebuild do app desktop nativo gpUI (`desktop/app`) e do harness Rust: barra lateral de pastas de projeto (`~/.novidia/projects.json` + `/api/projects`), aprovações com resumos em linguagem natural (`format_tool_natural_summary`), modos de aprovação sincronizados (`Normal`, `Accept Edits`, `YOLO`), terminal PTY integrado corrigido com streaming via WebSocket/host, heatmap de atividade no estilo GitHub (`53×7` com alternância Gerações/Tokens), `spill` de saídas > 16 KB, `DiffRecorder`, hooks (`pre_tool`, `post_tool`, `on_stop`), `/btw` e suporte ACP (`novidia acp`).
- Proxy local compatível com OpenAI Chat Completions e Anthropic Messages.
- Adapter do Z.ai GLM-5.3-Flash (`z-ai/glm-5.3-flash`) pelo mesmo fluxo dos demais modelos.
- Streaming de respostas e conversão de ferramentas.
- Fila configurável, limites de concorrência e tentativas automáticas com backoff.
- Perfil persistente do Chromium e fluxo interativo de autenticação.
- Listagem de modelos e comando para perguntas diretas.
- Testes automatizados da interface de linha de comando e do proxy HTTP.
- Documentação de instalação, uso, contribuição, conduta e segurança.
- Máscara de dispositivo por conta e por chave de API (user agent, tela, fuso, idioma, WebGL, WebRTC).
- Suporte a proxy HTTP/SOCKS por conta, por chave ou em lista compartilhada.
- Prioridade dos perfis do Playground sobre as chaves de API na escolha do executor.
- `PLAYGROUND_ACCOUNT_CONCURRENCY` para permitir mais de uma geração simultânea por conta ou chave.
- Gerações compartilhadas: um pedido idêntico em voo é reaproveitado em vez de entrar de novo na fila da NVIDIA.
- Troca automática da máscara de dispositivo após stall local no Playground, com `PLAYGROUND_DEVICE_MASK_ROTATE` para desligar.
- `PLAYGROUND_FLIGHT_REUSE` e `PLAYGROUND_FLIGHT_ABANDON` para controlar o reuso e a sobrevida de uma geração abandonada.
- Roteamento por latência medida dentro de cada transporte, exposto como `latency_ms` em `GET /v1/accounts`.
- `PLAYGROUND_GLM_STREAM_REASONING` para transmitir o raciocínio do GLM durante a geração.
- Botão **Sincronizar API keys** no painel: relê `NVIDIA_API_KEY*` e o arquivo de `PLAYGROUND_KEYS_FILE` sem reiniciar o proxy.
- `PLAYGROUND_KEYS_FILE` para conectar e rotacionar chaves fora do ambiente do processo.
- Reserva de páginas pré-hidratadas acompanha `PLAYGROUND_ACCOUNT_CONCURRENCY`.
- Painel reorganizado em abas (Atividade, Telemetria, Ferramentas, Perfis, Modelos e Logs), sem rolagem de página, com gráficos próprios em SVG.
- Telemetria local por modelo: tokens consumidos e gerados, tokens por prompt, tool, skill e MCP, índices de uso de tools e de MCPs e tempo de execução de cada item.
- `POST /dashboard/telemetry` para clientes reportarem o tempo real de execução de tools, MCPs e skills.
- Respostas no formato Anthropic passam a informar `cache_read_input_tokens` e `cache_creation_input_tokens`, derivados do cache automático de prefixo já feito pelo Playground/NVIDIA; antes o cliente via apenas `input_tokens` cheio e nenhum acerto de cache.
- Sistema de visão de baixa latência para modelos sem suporte nativo a imagens (OpenAI `image_url`/`input_image` e Anthropic `image`), com extração de `inputModalities`, `outputModalities` e `parameters` da página de detalhes da NVIDIA, rodízio por tempo de resposta e failover entre `google/paligemma` (API) e `nvidia/nemotron-3-nano-omni-30b-a3b-reasoning` (API e Playground), cache de descrições em memória, persistência no SQLite e aba **Visão** no dashboard atualizada em tempo real via SSE (`GET /dashboard/vision/stream`).
- Paridade de UX e redesign **Warm Obsidian & Warm Cream** no app desktop gpUI (`desktop/app`): tema escuro `#11100F` com acento creme `#F2E4CB` (e variante clara Warm Parchment `#FAF7F2`), ícones vetoriais desenhados nativamente via `gpui::canvas` + `PathBuilder` em `ui/icons.rs`, botão `+ Nova sessão` sólido warm cream, card de sessão ativa em taupe `#9D907E`, cápsula delineada para mensagens do usuário, grupo tabular `Atividade do turno`, barra de execução ao vivo com spinner radial de 8 pontos e barra inclinada de 12 paralelogramos, equalizador de 5 barras no header e compositor, renderizador nativo de Markdown e blocos `<think>` colapsáveis, herói New Session com compositor e chip de workspace, visão alternativa **Trajetória**, popups `/` e `@` instantâneos em teclado, `ContextMeter`, telemetria de turno com streaming SSE em tempo real (`Last-Event-ID`, sem timeout de 10s), coluna de conversa até `1180px`, fixação/arquivamento de sessões, DockKit com navegador real de **Arquivos**, diálogo de atalhos (`Ctrl+/`), configurações interativas, painel **Plugins** real, curvas Bézier em `ui/motion.rs` e script `run-app.sh`.
- Inicialização automática, madura e segura do backend no `novidia-app` para distribuição portátil (AppImage, `.tar.xz`, `.exe`): binário único multi-modo (`--internal-host`) com `BackendManager` attach-or-spawn sob lock exclusivo (`host.lock`), bootstrap via `stdin`, `host.json` atômico (`0600` em Unix) com `instanceId` e `protocolVersion`, rotas `GET /host/identity` e `POST /host/shutdown`, proteção anti-DNS-rebinding e anti-cross-origin no `novidia-host`, watchdog anti-órfão via pipe, pool HTTP Keep-Alive compartilhado com polling paralelo, indicador de saúde/reconexão na sidebar e simplificação de `run-app.sh`.
- Workflow do GitHub Actions (`.github/workflows/desktop-appimage.yml`) para compilar o `novidia-app` e empacotar o AppImage (`novidia-app-x86_64.AppImage`) a cada `push`, publicando automaticamente uma GitHub Release quando o `push` ocorrer na branch `main`.
- Licença MIT.

### Alterado

- Módulos TypeScript da aplicação reorganizados em `src/` e testes automatizados agrupados em `tests/`, mantendo a raiz do repositório limpa.

### Removido

- Suporte ao Lightpanda e as opções `--lightpanda`, `--lightpanda-cdp` e o campo de endereço CDP do painel. O Playwright usa apenas Chromium, com o `chrome-headless-shell` no modo sem janela.
- Arquivos obsoletos sem uso: `brand/favicon.ico`, `brand/favicon-v2.ico`, `brand/symbol.png`, `dashboard/design-system.html` e a função não utilizada `createContextLengthLookup` em `src/model-metadata.ts`.

### Corrigido

- Históricos compactados com mensagem `tool` órfã ou com `tool_call_id` numérico eram recusados com `400` pelo serviço de inferência da NVIDIA. O proxy normaliza os ids para texto e converte essas mensagens em resultados de usuário antes de encaminhar o pedido, e exibe o `detail` do erro mesmo quando o Playground o embrulha em SSE.
- O transporte do Playground captura o corpo de erros HTTP antes de devolver a resposta à página, preservando o diagnóstico quando o site cancela a requisição.
- Imagens de resultados de ferramentas chegam ao MiniMax M3.1 Flash em uma mensagem de usuário após o lote de resultados. Erros de validação estruturados do Playground informam o campo e a mensagem ao cliente.
- Modelos com visão nativa recebem as imagens diretamente, inclusive quando há política de ponte configurada. O proxy envia ao MiniMax M3.1 Flash as oito imagens mais recentes e marca as anteriores como omitidas no pedido encaminhado.

- A janela padrão do orquestrador passou de 60 s para 120 s: o Playground pode segurar o POST na fila da NVIDIA por cerca de 60 s antes do primeiro evento, e o corte anterior abortava a geração exatamente quando ela começaria.
- Troca de máscara persiste a sessão antes de fechar o contexto, evitando o erro `Target.createTarget: browserContextId` ao salvar `storage-state.json`.
- Cooldown de 429/529 por conexão, permitindo que os demais perfis e chaves elegíveis continuem atendendo.
- A rota da API da NVIDIA passa a pedir `stream_options.include_usage`, então o painel recebe a contagem real de tokens.
- Geração abandonada por timeout do cliente deixa de ser cancelada na hora e deixa de recomeçar do fim da fila.

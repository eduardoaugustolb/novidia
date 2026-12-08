# Mapa da UI do DeepSeek Harness (referência para o clone gpUI)

Levantamento da interface original do
[deepseek-ai/deepseek-harness](https://github.com/deepseek-ai/deepseek-harness)
(clone de referência em `/tmp/dsh-research`) e do estado atual do clone Rust
(`desktop/app`). Este documento é a especificação de paridade visual/funcional
da interface nativa.

## 0. Arquitetura do original (o que reproduzir em espírito)

`apps/web` é uma casca Vite de 4 arquivos; toda a UI vive em
`packages/client/*` (~70 pacotes-plugin Cordis, React 19), compostos por
**Slots tipados** (`ui-slots` + `ui-renderer`). Camadas:

```
Host (estado autoritativo)
  → Transporte (WebSocket /api/remote.mux + HTTP POST RPC)
  → Modelos Client (React-free, observables, stores snapshot)
  → Conversation (correlaciona eventos → snapshots por target: chat, trajectory)
  → Presentation (componentes puros, só props)
  → Slots + Renderer → React DOM
```

`apps/desktop` é Electron servindo a mesma UI web — para o clone gpUI é
referência de chrome de janela, não de UI. Pontos de encaixe que o clone deve
manter: `root`, `sidebar.*`, `main`, `rightbar.*`, `conversation.*`,
`tool.call.toolview`, `settings.*`, `plugins.item`.

## 1. Inventário (packages/client, .ts/.tsx)

| Área | Pacotes principais | ~Linhas |
| --- | --- | --- |
| Chat/conversa | `ui-chat` (39k), `ui-conversation` (39k), `ui-trajectory` (19k) | ~98k |
| Primitivos/render | `ui-primitives` (32k), `ui-renderer`, `ui-slots`, `ui-dockkit` (9,5k) | ~55k |
| Shell/layout | `ui-layout`, `ui-sidebar` (3,8k), `ui-sidebar-right` (10,6k), `ui-workspace` (18,8k) | ~38k |
| Painéis rightbar | `ui-sidebar-files` (10,7k), `ui-sidebar-documentpreview` (16k), `ui-sidebar-terminal`, `ui-sidebar-browser`, `ui-session-panel` | ~37k |
| Settings/plugins | `ui-settings*` (~42k, models 15,9k), `ui-plugin-manager` (15,7k), `ui-plugin-market` | ~63k |
| Composer | `ui-commands`, `ui-attachment`, `ui-model-selection`, `ui-reference`, `ui-goal`, `file-upload` | ~20k |
| Tool/aprovação/plano | `ui-tool` (13k), `ui-approval`, `ui-plan`, `ui-user-questions` | ~23k |
| Domínios | `ui-jobs`, `ui-agent-team`, `ui-schedule` (19,5k), `ui-subagent`, `ui-deliverables`, `ui-theme`, `ui-shortcuts`, `ui-context-menu`, … | ~60k |
| Infra sem React | `store`, `connection` (6,4k), `modules`, `shortcuts`, `remote-connection` (9,1k) | ~45k |

## 2. Frame (3 colunas)

### 2.1 Geometria (`ui-layout/columns.ts`) — constantes exatas

- Sidebar: default **280px**, drag **264–420**, colapsada = **rail 56px**
  (ícones 24px, paddings 16). **<768px = drawer** sobre o conteúdo (foco
  preso, Escape/máscara fecham, foco restaurado). **<1024px auto-colapsa**;
  toggle manual abaixo disso re-expande sobre o centro.
- Rightbar: min **300px**, default **45%** do frame na 1ª abertura, máx **70%**;
  preferência persiste entre resizes/fechamentos.
- Centro: min **400px** protegido enquanto a rightbar tem track. Ordem de
  concessão: rightbar encolhe → perde o track → só então o centro encolhe;
  a sidebar nunca cede no modo normal.
- Fullscreen da rightbar: mantém o track reportado, esconde o handle, cobre o
  frame; saída restaura geometria com transições suprimidas.
- Drag handles: pointer capture + rAF throttle; hover-reveal por coluna.

### 2.2 Slots do frame

Grid `sidebar | centro | rightbar` + slots `shell.bottom`, `shell.overlay`,
`shell.leading`. O centro renderiza `renderSlot('main', …, { entryKey:
panelId ?? 'conversation' })` — **`activePanelId: string | null`**: null =
conversa; painéis globais (Settings, Plugins, Automation) substituem o centro
**mantendo a sessão viva**.

### 2.3 Sidebar esquerda (`ui-sidebar/SidebarRoot.tsx`) — ordem vertical

1. **Header**: brand row — mark (baleia) + nome + badge `version[-commit]`
   (clique copia). Rail colapsada mostra só a mark.
2. **New Session**: alvo = workspace explícito → workspace da sessão atual →
   mais recente; sem nenhum, página New Session em branco. Atalho visível em
   foco/hover.
3. **Painéis globais** (rows com ícone 16/18px, trailing slot, pin):
   Conversation + painéis registrados (Settings, Plugins, Automation…). Botão
   **More** com menu de ações não fixadas.
4. **`sidebar.workspaces`** (ui-workspace): navegador de workspaces com
   sessões; agrupado/árvore/flat; pin, arquivar (cinza, escondidos por padrão,
   filtro), busca global, ações por row (renomear, arquivar, deletar, abrir
   local, arquivos).
5. **Rodapé**: ação de rodapé + **Settings fixo**.

### 2.4 Rightbar (`ui-sidebar-right` + DockKit)

- **Superfície de docking por sessão**: layouts independentes persistidos
  (`dsh.sidebar-right.v1.<sessionId>`): tabs, seleção, split ratios, painéis
  flutuantes. Reload restaura antes de renderizar.
- Panes: 1 dockada ou 2 horizontais + flutuantes; undo em memória.
- Abas registradas (`ctx.sidebarRightTabs.register`: id, kind, patterns glob
  sobre `dsh-resource://…`, title, guide, keepMounted). Abertura:
  `openResource(address, { kind, replaceTab, revealIfOpened })`; dedup por
  (kind, contentId); **glow de ~600ms** no reveal (reduced-motion = estático).
- **Tipos embutidos**: Files (árvore), Terminal (reconexão por identidade),
  Browser, Document preview, Guide (página inicial com entry boxes), Changes
  review (diff por deliverable com navegação por índice).

### 2.5 Barras

Sem barra global na web; header da conversa é do painel central (título/status
da sessão, toggle do Session panel, toggle da rightbar). Sem rodapé fixo — o
composer é o "rodapé" da conversa.

## 3. Conversa (timeline)

### 3.1 Pipeline

`Session.follow()` → frame inicial (header + tail page + cursor) → eventos
lógicos → correlação em **Contexts de negócio** (event-registry) → **builders
por target** (chat e trajectory interpretam os mesmos eventos em paralelo) →
nós finais → render. Chunks ao vivo chegam por evento transiente
`assistant/live-chunk`; settlements duráveis embutem os streams compactos, então
reconnect e paginação reproduzem o mesmo estado.

### 3.2 Tipos de nó do log (`contract/records.ts`)

`user` (blocks text/image/…), `assistant` (blocks
`text|reasoning|image|tool-call|other`, usage, timing, `interrupted`),
`steering`, `context` (injeções), `model-retry`, `turn-error`,
`turn-max-tokens`, `tool-result` (com `subCalls`), `compaction`, `command`
(outcome success|error), `unknown`.

### 3.3 Render por item (`ui-chat`)

- **Nós finais**: message, assistant (streaming + settled), tool (árvore),
  command, compaction, turn-tail (deliverables, usage), turn-error,
  turn-max-tokens, model-retry, request-prompt, inbox, inherited-history,
  process-activity (agrupada), fallback, turn-navigation.
- **Agrupamento por exchange** (turno de abertura + seguintes); TurnNavigator;
  processo do turno colapsável (último turno aberto, antigos dobram; "Verbose"
  mantém tudo aberto).
- **Usuário**: texto + galeria de imagens, referências como chips, ações
  (copiar, branch).
- **Assistente**: markdown próprio (mdast) com menções de arquivo e imagens
  inline; ReasoningRow colapsável; streaming com highlight incremental de
  fences; baleia animada de "running"; scroll-follow.
- **Tool calls** (`ui-tool`): árvore root + subcalls recursivos; dispatch por
  wire-name em `tool.call.toolview`; fallback `GenericToolCard`. Cards: read,
  file-mutation (write/edit com diff + badge "NKB"), bash (exit code badge,
  contagem "Read file ×2"), search, web_fetch (URL clicável, causa de falha),
  todo, ask-question, office, source-code. Estados running/settled/failed/
  interrupted; >24 subcalls lista 20 + "Show more" dobrável (20→40→80).
- **Aprovações**: ApprovalCard/Panel com warning; atalhos allow/reject.
- **Perguntas**: ask_user_question com card anexado, espera temporizada,
  drafts, respostas atrasadas; plan-review approval.
- **Plano**: PlanCard/PlanPreview no fluxo; TodoPanel no composer com StateDot.
- **Compactação**: CompactionItem + CompactionCommandCard.
- **Fim de turno**: StatsPills/TurnUsagePanel (tokens), changed-files card
  (contagem + linhas ±, 4 rows antes do fold, hover 500ms abre preview do diff,
  row abre review na rightbar).
- **Erros**: turn-error, turn-max-tokens, model-retry como rows dedicadas;
  quota notice.
- **Ações por item**: copiar (toast), branch/fork, feedback, colapsar.
- **Paginação**: janela lógica por sessão; `page()` busca histórico antigo
  (`loadOlder/hasMore/loadingOlder`); gap repair.
- **Leitura**: read acknowledgements, badge de não-lidas por sessão na sidebar.
- **Aside da conversa** (ChatAside + ui-session-panel): painel flutuante com
  seções reordenáveis — Environment, Change requests, Subagents, Shared tasks
  (agent-team), Background jobs (output em streaming). Fold: 5 rows + "Show N
  more".

## 4. Composer

- **Editor**: Lexical (`ComposerContentEditable`), chips como decorator
  portals, QuoteNode, span-map modelo↔DOM, placeholder suprimido em IME.
- **Keymap** (prioridade CRITICAL): Enter = submit (comportamento
  configurável), Shift+Enter = newline, setas = recall de prompts antigos no
  draft vazio, Escape em camadas (overlay → popup → draft), espaço adjudicado
  a comandos, Tab desce diretório na menção, paste roteado (arquivos do
  clipboard).
- **Anexos**: rail de drafts, drop target, galeria de imagens históricas,
  lightbox, picker, limites de imagem com pré-checagem, retry de upload.
- **Menções `@`**: menu único arquivos + sessões (arquivos primeiro); path
  absoluto (`@path`, `@"path com espaços"`); diretório → `@dir/` editável;
  sessão → `@[label](dsh-session:…)`.
- **Slash commands**: `/` abre popup; três despachos — `popupSelect`
  (`/model`, `/permission`), `action`, `leadingInput`/`execute` (comandos do
  host); comando nunca degrada silenciosamente a prompt; chips de comando.
- **Modelo**: seat no composer + popup `/model`; diretório por provedor, por
  sessão, inclui subagentes.
- **Extras**: ContextMeter (ocupação de contexto), Goal strip, QueueDock (fila
  de prompts), PlanModeControl, stop button (duplo-Escape também), aviso de
  bloqueio, rascunhos por sessão, política de submissão.

## 5. Telas globais (painéis do slot `main` + rows na sidebar)

1. **Settings**: General (tema light/dark/system, fontes/tamanhos separados
   para texto/código/terminal, coding tools, developer tools, performance,
   transcript view, versão/canal de update), **Models** (maior página, 15,9k),
   Account (perfil, uso, top-up), Agent loop, Subagents, Session log, Web
   search, Shortcuts ("Edit shortcuts"). Formulários por schema do Host
   (`settings.describe`), writes atômicos, badge "Overridden" + reset.
2. **Plugins**: cards por plugin em grupos; gerencia bundles do perfil.
   **Marketplace**: busca em índices, instalar/atualizar; recomendações.
3. **Automation tasks** (agenda/lembretes).
4. **New Session** (herói em branco): logo, chip do workspace (basename + pai,
   `~` para home), composer já montado.
5. **Trajectory**: visão alternativa da mesma conversa — ledger de eventos por
   turno com overview de timing (no "view ring").
6. **Diálogos**: referência de atalhos (480×600, busca, gravador de teclas,
   Mod+/), stat dialog, confirmações.

## 6. UX / visual

- **Temas**: light/dark/system; tokens `--dsw-alias-*` (centenas: bg-base,
  bg-layer, card-fill, border-selected, brand-primary, button-*, code-diff-*,
  file-diff-*, chart-*, appearance-selected-*); terceiros registram overrides;
  bootstrap síncrono aplica paleta antes do shell.
- **Markdown próprio** (mdast, sem react-markdown): KaTeX, shiki com tema
  css-variables, diff-fence, file-links, imagens locais, `JsonBlock/JsonTree`,
  `DiffBlock`, `CodeBlock` com toolbar.
- **Virtualização**: não há virtualizador genérico — janela lógica +
  paginação + folds ("Show N more"). O gpUI pode superar com `uniform_list`.
- **Atalhos**: serviço por janela, defaults por plataforma, persistência,
  gravador físico. Comandos: `session.toggleRead`, `response.stop`,
  `sidebar.left.toggle`, `sidebar.right.toggle`, `settings.open`,
  `shortcuts.open`, `workspace.*`, `terminal.new`, `browser.new`,
  `approval.{allow,reject}`; composer: `fixed.{slash,send,newline,mention}`.
- **Sem command palette universal**: equivalentes = popup `/`, menus More,
  referência de atalhos pesquisável. Escape com arbitragem em camadas.
- **Primitivos**: Toast, HoverCard, ImageLightbox, FileTypeIcon,
  ConnectionIndicator, StateDot, DisclosureRow, FoldToggle, InlineEditor,
  Menu, Tooltip com keycaps, context menus por target kind.

## 7. Dados

- **Transporte**: HTTP POST unário (multipart para bytes) + **WebSocket
  `/api/remote.mux`** com logical streams; stream `$events` define gerações de
  conexão. Reconexão física ≠ lógica (cada stream reabre com baseline +
  incrementos). **Sem polling.** Waterfalls no Session Context trazem
  aprovações e ask_user_question.
- **Modelos client**: `ClientSessions → SessionManager → Session` (janela
  contígua de eventos, paging, follow, snapshot observável);
  `ctx.workspaces` (rows, ordem, archived/pinned); `job.list/follow`.
- **Stores de UI** (snapshot stores): layout (`activePanelId`, larguras),
  chat por sessão (disclosure de turnos, scroll), composer (menus, drafts,
  anexos, bloqueios), workspace (agrupamento, expansão, filtro de arquivados),
  rightbar (layout por sessão), session-panel (ordem de seções), tema,
  atalhos, deliverables (cache por sessão), comandos, context menus.

## 8. Estado atual do clone (`desktop/app`) e lacunas

**Fase 1 (integração), Fase 2 (reestruturação dsh) e Fase 3 (paridade profunda de UX) concluídas** —
a navegação de topo e a experiência interativa seguem o padrão dsh. Funcionando:
sessões (criar/selecionar/fixar/arquivar na sidebar com filtro de arquivadas e
densidade configurável), streaming SSE ao vivo (`live_text`), renderização
nativa de Markdown (`ui/markdown.rs`: headings, código com cópia e diff, listas,
citações, estilos inline e blocos `<think>` colapsáveis), eventos de tool call
com ícones especializados e resumo agrupado por turno (`tool_events` limpos ao
concluir o turno), herói New Session com chip do workspace e compositor integrado,
visão alternativa **Trajetória** no header de 76px, aprovação/recusa inline e
perguntas do agente inline, painel **Proxy** consolidado com tab strip no header
(Atividade, Telemetria, Recursos, Ferramentas, Perfis, Modelos, Logs,
Configurações, Orquestrador, Benchmarks e Harness), **Automação** (agenda),
**Plugins** (bundles reais de skills, MCP e tools), **Settings** (nav 212px:
Geral/Modelos/Proxy/Atalhos com controles reais de tema, densidade, Enter para
enviar, modo verbose e modo plano), dock direito unificado (44px) com navegador
real de **Arquivos** + busca + prévia de código, **Terminal** PTY em monospace,
**Plano**, **Aprovações** e **Entregáveis**, diálogo de atalhos (`Ctrl+/`) e
interrupção por duplo-Escape durante geração.

**Enum `Section` (padrão dsh)**: `Conversation` (padrão), `Proxy`,
`Automation`, `Plugins`, `Settings`.

**Módulos integrados**:
- `ui/sidebar.rs` — marca com monograma e badge de versão copiável, nova sessão
  (com dica de atalho), rows dos painéis globais (`Section::ALL`), navegador de
  sessões com busca, fixação/arquivamento e rodapé fixo com Atalhos e Configurações.
- `ui/conversation.rs` — timeline no slot central: header de 76px com abas
  `Conversa` | `Trajetória` e cronômetro ao vivo no chip de estado, largura útil
  expandida (até `1180px`, `20px` de padding), herói vazio com chip do workspace
  e stagger nos chips de sugestão, bolhas por papel, barra de trabalho em onda
  durante streaming com tokens/velocidade/TTFT, rodapé de telemetria por turno
  concluído, cartões de tool agrupáveis, aprovação e perguntas inline.
- `ui/markdown.rs` — renderizador nativo de Markdown e blocos `<think>` colapsáveis.
- `ui/rightbar.rs` e `ui/files.rs` — barra única DockKit (44px) com abas
  (Arquivos/Terminal/Plano/Aprovações/Entregáveis), navegador real do workspace
  com árvore, busca e prévia de código com numeração de linhas.
- `ui/composer.rs` — editor real (cursor piscante, navegação multilinha, histórico
  ↑/↓, undo, colar, envio configurável Enter/Ctrl+Enter), botão `+`, seletor de
  modelo, Modo Plano, `ContextMeter` com popover detalhado de janela de contexto,
  popup de comandos `/` e autocomplete de menções `@` sem latência de animação.
- `ui/motion.rs` — curvas Bézier cúbicas (`ease_out_emil`, `ease_drawer`,
  `ease_in_out_emil`, `stagger_progress`) e durações calibradas (< 300ms).
- `ui/shortcuts.rs` — modal pesquisável de atalhos (`Ctrl+/`) e catálogo reutilizado
  em Settings.
- `ui/views.rs` — painel Proxy (`ProxyTab` em `thread_local!`) com tab strip e
  painel Plugins conectado aos bundles do harness.
- `ui/settings.rs` — painel de preferências com tema Dark/Light, densidade, envio
  por Enter, modo verbose, modo plano, modelos, proxy e atalhos persistidos em
  `layout.json`.
- `app.rs` — roteamento do slot `main`, carga de arquivos do workspace, polling
  condicionado e atalhos globais (`Ctrl+N`, `Ctrl+B`, `Ctrl+J`, `Ctrl+,`,
  `Ctrl+K`, `Ctrl+/` e duplo `Esc`).

**Lacunas técnicas remanescentes**: virtualização genérica de mensagens longas (só
Logs usa `uniform_list`), paginação incremental de histórico de sessão no host,
transporte integral via WebSocket `/remote/events` substituindo o polling de 2s e
timestamps por mensagem em `HostMessage`.

## 9. Plano de paridade

**Fase 1 (concluída)** — sidebar, conversa, rightbar e composer implementados
e integrados ao shell.

**Fase 2 (concluída)** — reestruturação dsh: enum `Section` reduzido a
Conversa/Proxy/Automação/Plugins/Settings, painel Proxy com abas, Settings no
padrão `activePanelId`, tema persistido, atalho Ctrl/Cmd+N.

**Fase 3 (concluída)** — paridade profunda de UX: renderizador nativo de
Markdown e `<think>`, limpeza de `tool_events` por turno, herói com compositor e
chip do workspace, visão `Trajetória`, popups `/` e `@` no compositor, botão `+`
e Modo Plano, fixação/arquivamento de sessões, barra DockKit unificada com
navegador de arquivos e prévia de código, diálogo de atalhos `Ctrl+/`, Settings
interativas, Plugins reais e duplo-Escape para interromper geração.

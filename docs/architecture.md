# Arquitetura do Novidia

O **Novidia** opera com uma arquitetura **local-first** e **zero nuvem própria**: todo o estado de sessões, perfis, telemetria, aprovações e terminais permanece na sua máquina, e apenas o tráfego de inferência é enviado aos transportes da NVIDIA autorizados por você (Playground via Chromium/Playwright ou API oficial da NVIDIA).

## Visão geral

```text
  ┌─────────────────────┐   ┌─────────────────────┐   ┌─────────────────────┐
  │  Desktop Nativo     │   │  CLI Interativa TUI │   │  Dashboard Web SPA  │
  │  gpUI (novidia-app) │   │  bun run cli        │   │  Vite / Browser     │
  └──────────┬──────────┘   └──────────┬──────────┘   └──────────┬──────────┘
             │ HTTP + SSE + WS         │ HTTP + SSE + WS         │ HTTP + SSE
             └─────────────────────────┼─────────────────────────┘
                                       ▼
             ┌───────────────────────────────────────────────────┐
             │  Backend Local Unificado (http://127.0.0.1:8788)  │
             │  Supervisor + Núcleo Bun (src/http.ts + hub)      │
             │  ~/.novidia/backend.json                          │
             └───────────┬───────────────────────────┬───────────┘
                         │                           │
         ┌───────────────▼─────────────┐   ┌─────────▼─────────────────────┐
         │  Roteamento & Transportes   │   │  Harness Rust Compartilhado   │
         │  - Garçom Inteligente       │   │  novidia-host / novidia-runtime│
         │  - Vision Bridge            │   │  $NOVIDIA_HOME/host.json      │
         │  - Chromium Pool / API Key  │   │  Sessões, Tools, MCP, PTY     │
         └─────────────────────────────┘   └───────────────────────────────┘
```

## Backend local unificado (`http://127.0.0.1:8788`)

Ao iniciar `bun run backend` (ou `bun run playground serve` / `bun run novidia serve`), o Novidia sobe um supervisor local em `127.0.0.1:8788` à frente do núcleo HTTP e do hub de sincronização (`src/backend-hub.ts`).

- **Zero nuvem própria:** o servidor escuta exclusivamente em loopback (`127.0.0.1`) e aplica validação de cabeçalho `Host`, `Origin` e `Sec-Fetch-Site` contra DNS rebinding e requisições cross-site.
- **Descoberta local (`~/.novidia/backend.json`):** gravado atomicamente com permissão `0600` em `$NOVIDIA_HOME/backend.json` (padrão `~/.novidia/backend.json`). Contém `url`, `pid`, `host_url`, `host_connected`, `version` e `started_at`, permitindo que o app desktop gpUI, a CLI TUI e clientes externos descubram automaticamente a instância ativa.
- **Reinício sem queda (`restart`):** o supervisor valida os módulos e recompila o dashboard antes de tocar no tráfego. Com `bun run playground restart` (ou `SIGUSR2` / menu **Reiniciar**), ele drena requisições ativas, segura novas requisições na fila sem rejeitá-las, encerra o núcleo antigo (Chromium/Playwright/SQLite) e entrega as conexões pendentes ao novo núcleo. Com `--dashboard-only`, apenas a interface web é recompilada e recarregada na hora.

## Sincronização em tempo real (SSE + WebSocket)

Inspirado na arquitetura de eventos em tempo real do OpenCode, o hub (`src/backend-hub.ts`) conecta múltiplos clientes simultâneos (CLI TUI, desktop gpUI e dashboard web) ao mesmo estado:

- **Barramento SSE (`GET /api/events`):** mantém um buffer circular de até `1024` eventos com suporte a reconexão sem perda via `Last-Event-ID` (ou query `?lastEventId=` / `?last_event_id=`) e keepalive a cada `15s`. Emite snapshots diferenciais a cada `2s` (`backend.state`, `backend.resources`, `backend.telemetry`, `backend.orchestrator`, `backend.logs`), eventos de projetos (`project.changed`) e eventos repassados do harness Rust, como `agent.*`, `session.*`, `approval.*`, `question.*` e `schedule.*`. Quando o host identifica a conversa, o envelope inclui `sessionId` tanto em SSE quanto em WebSocket.
- **Barramento SSE (`GET /api/events`):** mantém um buffer circular de até `1024` eventos com suporte a reconexão sem perda via `Last-Event-ID` (ou query `?lastEventId=` / `?last_event_id=`) e keepalive a cada `15s`. Emite snapshots diferenciais a cada `2s` (`backend.state`, `backend.resources`, `backend.telemetry`, `backend.orchestrator`, `backend.logs`), eventos de projetos (`project.changed`) e eventos repassados do harness Rust, como `agent.*`, `session.*`, `approval.*`, `question.*` e `schedule.*`. O envelope dos eventos de sessão preserva `sessionId` tanto em SSE quanto em WebSocket, usado pela CLI/TUI para exibir a resposta na conversa correspondente.
- **WebSocket (`ws://127.0.0.1:8788/api/ws`):** recebe os mesmos snapshots em tempo real, responde `ping`/`pong` e gerencia sessões interativas de terminal PTY (`terminal.subscribe`, `terminal.unsubscribe`, `terminal.input`, `terminal.resize`, recebendo `terminal.output`, `terminal.ack` e `terminal.error`).

## Harness Rust compartilhado (`novidia-host` / `novidia-runtime`)

CLI e Desktop são dois frontends do mesmo harness Novidia. A CLI renderiza a TUI, e o Desktop renderiza a interface gpUI. Ambos enviam mensagens e decisões ao mesmo host local, onde o runtime monta o contexto, executa o loop do agente, aplica as aprovações e grava as sessões. A CLI chega ao host pelo hub local. O Desktop pode usar o hub ou acessar diretamente o mesmo host descoberto no arquivo de endpoint.

O Kimi Code é referência para a interface de terminal. Comportamentos de execução que precisem valer nas duas interfaces pertencem ao harness compartilhado.

O loop do agente permite até duas tentativas da mesma chamada de ferramenta por turno. Para shell, `bash` e `run_command` compartilham o limite por comando e diretório. Chamadas bloqueadas recebem um resultado que orienta o modelo a aproveitar a saída anterior ou mudar de abordagem. O turno encerra quando o modelo insiste por duas rodadas em que todas as chamadas são bloqueadas.

O motor de agente, sessões, ferramentas de workspace, aprovações, terminais PTY, MCP, compaction, skills e agendamentos vive no workspace Rust em [`desktop/`](../desktop/README.md) (veja detalhes dos crates em [`desktop/ARCHITECTURE.md`](../desktop/ARCHITECTURE.md)):

- **`novidia-host` (`desktop/crates/host`):** servidor Axum em `127.0.0.1` com credencial aleatória gerada em memória por processo (enviada via `x-novidia-host-token` ou `Authorization: Bearer`).
- **`novidia-runtime` (`desktop/crates/runtime`):** compõe os plugins `novidia-cordis`, `novidia-agent`, `novidia-llm`, `novidia-session`, `novidia-tools`, `novidia-mcp`, `novidia-terminal`, `novidia-ptc`, `novidia-deliverables`, `novidia-compaction` e `novidia-team`.
- **Descoberta do host (`$NOVIDIA_HOME/host.json`):** quando o `backend-hub` precisa encaminhar rotas `/api/sessions*`, `/api/approvals*`, `/api/terminals*` ou `/api/workspace/*`, ele descobre um host saudável via `NOVIDIA_HOST_URL` / `host.json` ou inicia automaticamente `novidia-app --internal-host` (ou o binário `novidia`) com watchdog de `stdin` anti-órfão.

## Motor de navegador e transportes NVIDIA

As chamadas de inferência chegam por endpoints compatíveis com OpenAI (`/v1/chat/completions`) e Anthropic (`/v1/messages`) e são atendidas por dois transportes intercambiáveis:

1. **Perfis do Playground (Playwright + Chromium):** todas as contas rodam em um único processo `chrome-headless-shell` compartilhado, com cada perfil isolado em seu próprio `BrowserContext` (cookies, storage, proxy e máscara de dispositivo próprios). Um pool de páginas pré-hidratadas reduz a latência de navegação.
2. **API oficial da NVIDIA (`--nvidia-api`):** utiliza chaves `NVIDIA_API_KEY*` exportadas ou lidas de `.playground/keys.env` contra `integrate.api.nvidia.com` e `ai.api.nvidia.com`.

Para saber mais:

- [Instalação e primeiros passos](installation.md)
- [Garçom Inteligente e Orquestrador](orchestrator.md)
- [Endpoints HTTP, SSE, WebSocket e Telemetria](api-and-telemetry.md)

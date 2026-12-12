# Novidia backend (Rust)

Backend em Rust do Novidia (proxy NVIDIA Playground/OpenAI-compatible):
port completo da antiga implementação TypeScript em `backend/`, que foi
removida — este é agora o único backend e o padrão de produção. Arquitetura
hexagonal espelhando os módulos antigos (um arquivo por responsabilidade),
desenvolvido com TDD e testes de paridade contra os goldens do TS.

## Como rodar

```sh
cargo test            # suíte completa (inclui Chromium real via CDP)
cargo run -- --help   # CLI (ajuda/models com saída idêntica à antiga TS)
cargo build --release # binário em target/release/novidia-backend
```

> Os testes CDP/shared-browser e o `serve --all-accounts` precisam de um
> Chromium: `CHROMIUM_PATH`, `chromium`/`google-chrome` no PATH ou o cache
> do Playwright (`~/.cache/ms-playwright`). Em CI isso vem de
> `bunx --bun playwright install chromium`.

## Layout instalado

O instalador (`install-cli.sh` / `install-desktop.sh`) distribui o backend
como um diretório montado a partir do asset da release
(`novidia-backend-<tag>-x86_64.tar.gz`):

```
~/.local/share/novidia/backend/
  bin/novidia-backend      # binário (renomeado na instalação)
  dashboard/dist/          # dashboard pré-compilado (Vite)
  brand/                   # assets de marca
  version.json             # escrita pelo instalador/auto-update
  .novidia-source          # revisão instalada (hash/tag)
  .playground/             # estado local (preservado entre updates)
```

O comando `novidia-backend` (wrapper em `~/.local/bin`) roda com
`NOVIDIA_BACKEND_DIR` apontando para essa pasta e o cwd nela — o estado
(`.playground/`) fica ao lado do binário. Do fonte (`--from-repo`), o
dashboard é compilado com Bun quando disponível; sem fonte/Bun, o
`dist/` pré-compilado é servido como está.

A autoatualização (`novidia-backend update`) baixa o asset da release,
preserva `.playground/` e troca a pasta atomicamente (recusa em checkout
git, como antes).

## Módulos portados e testados

| Módulo antigo (TS) | Rust | Testes |
| --- | --- | --- |
| `models.ts`, `model-metadata.ts` | `src/models.rs`, `src/model_metadata.rs` | goldens |
| `proxy/config.ts`, `proxy/failures.ts`, `proxy/sse.ts` | `src/proxy/{config,errors,sse}.rs` | ✓ |
| `proxy/protocol.ts` | `src/proxy/protocol/{request,completion,response,stream,errors}.rs` | goldens (ordem de chaves inclusa) |
| `proxy/context.ts`, `telemetry.ts`, `proxy/benchmarks.ts` | `src/proxy/context.rs`, `src/telemetry.rs`, `src/proxy/benchmarks.rs` | casos dos testes TS |
| `proxy/keys.ts` | `src/proxy/keys.rs` | ✓ (sync completo no http) |
| `proxy/gate.ts`, `proxy/flights.ts`, `proxy/live-chats.ts`, `proxy/generation.ts` | `src/proxy/{gate,flights,live_chats,generation}.rs` | ✓ |
| `proxy/orchestrator.ts` | `src/proxy/orchestrator/*` | ✓ (classify/garçom/circuito) |
| `proxy/vision.ts` | `src/proxy/vision/*` | ✓ (roteamento/cache/ponte) |
| `proxy/transports/nvidia-api.ts` | `src/proxy/transports/nvidia_api.rs` | servidor stub local |
| `proxy/transports/playground.ts` | `src/proxy/transports/playground.rs` | pool/TAP via CDP |
| `dashboard-state.ts` | `src/dashboard_state/*` | ✓ SQLite (mesmo schema) |
| `resources.ts` | `src/resources/*` | ✓ parsers + monitor real |
| `identity.ts` | `src/identity.rs` (+ options/script) | goldens (incl. `deviceScript` byte-idêntico) |
| `updater.ts` | `src/updater.rs` | ✓ (apply via asset de release) |
| `playground/account.ts`, `network.ts` | `src/playground/{account,network}.rs` | ✓ |
| `playground/page.ts`, `login-flow.ts`, `session.ts` | `src/playground/{page,login_flow,session}.rs` via CDP próprio (`src/playground/cdp/`) | CDP + shared-browser com Chromium real |
| `cli.ts` | `src/cli.rs` + `src/cli/*` | help/parsing idênticos; execução completa |
| `http.ts` | `src/http/*` | rotas OpenAI/Anthropic/dashboard, catálogo, rejeição cross-origin |
| `backend-hub.ts` | `src/backend_hub/{host,routes,ws}.rs` | descoberta via `backend.json`, SSE com replay por Last-Event-ID |
| `supervisor.ts` | `src/supervisor/*` | start/restart_all/restart_dashboard, dreno, validação prévia |

## Decisões de arquitetura

- **Hexagonal**: núcleo puro (protocolos, contexto, telemetria) não depende
  de IO; portas (`BrowserSourcePort`, `VisionInvoker`, `ImageFetcher`,
  `FetchLike`, `SpawnLike`) com adaptadores reqwest/CDP/rusqlite.
- **Chromium via CDP próprio** (`tokio-tungstenite`), sem Playwright: launch
  do binário resolvido como no TS (`CHROMIUM_PATH` → PATH → cache do
  Playwright), contextos isolados por conta, `storage-state.json` compatível.
- **`Json` ordenado** (`preserve_order`): a ordem de chaves das respostas
  reproduz a do TS (diferenças de `undefined` omitido foram preservadas).
- **Divergências conhecidas** (documentadas no código): hash interno de
  voos/cache (nunca exposto), estatísticas de heap do summary de recursos
  (o runtime Rust não tem heap JS; forma idêntica, heap=0 — a chave do
  payload continua `bun` por compatibilidade com clientes antigos),
  IndexedDB salvo é preservado para origens HTTP(S) válidas, mas não é
  restaurado via CDP. Para origens sem aba aberta o backend reutiliza o
  localStorage carregado do arquivo sem navegar novamente. Os campos
  `deviceScript` e bindings usam serialização JSON (contrato do CDP).
- **E2E contra o site real do Playground** (`build.nvidia.com`) depende de
  conta autenticada e não roda em CI; o caminho serve/restart/dashboard/hal
  é coberto por smoke local e pelos testes com Chromium real.

### Contagem de gerações

O campo `flights` no status do pool e no resumo de recursos conta gerações
em andamento. Respostas concluídas que ainda podem ser reutilizadas não
mantêm esse contador ativo. O campo `in_flight` de cada perfil conta os
slots ocupados no gate.

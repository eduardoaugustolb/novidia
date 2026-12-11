# Novidia backend (Rust)

Port em Rust de `backend/` (TypeScript/Bun), desenvolvido em pasta separada
com TDD e arquitetura hexagonal espelhando os módulos TS (um arquivo por
responsabilidade). **Esta versão não é o padrão de produção** e só passa a
sê-lo quando for 100% comprovada estável — o backend TS continua sendo a
referência.

## Como rodar

```sh
cargo test            # suíte completa (inclui Chromium real via CDP)
cargo run -- --help   # CLI (ajuda/models já têm saída byte-idêntica ao TS)
```

Paridade CLI verificada com `scripts/parity-cli.sh` (stdout, stderr e código
de saída iguais aos do TS em 30+ casos).

## O que já está portado e testado

| Módulo TS | Rust | Testes |
| --- | --- | --- |
| `models.ts`, `model-metadata.ts` | `src/models.rs`, `src/model_metadata.rs` | goldens do TS |
| `proxy/config.ts`, `proxy/failures.ts`, `proxy/sse.ts` | `src/proxy/{config,errors,sse}.rs` | ✓ |
| `proxy/protocol.ts` | `src/proxy/protocol/{request,completion,response,stream,errors}.rs` | goldens do TS (ordem de chaves inclusa) |
| `proxy/context.ts`, `telemetry.ts`, `proxy/benchmarks.ts` | `src/proxy/context.rs`, `src/telemetry.rs`, `src/proxy/benchmarks.rs` | casos dos testes TS |
| `proxy/keys.ts` (parse) | `src/proxy/keys.rs` | ✓ (sync completo no http) |
| `proxy/gate.ts` | `src/proxy/gate.rs` | ✓ |
| `proxy/flights.ts` | `src/proxy/flights.rs` | ✓ |
| `proxy/live-chats.ts` | `src/proxy/live_chats.rs` | ✓ |
| `proxy/generation.ts` | `src/proxy/generation.rs` | ✓ (timestamps, retries, GLM) |
| `proxy/orchestrator.ts` | `src/proxy/orchestrator/*` | ✓ (classify/garçom/circuito) |
| `proxy/vision.ts` | `src/proxy/vision/*` | ✓ (roteamento/cache/ponte) |
| `proxy/transports/nvidia-api.ts` | `src/proxy/transports/nvidia_api.rs` | servidor stub local |
| `proxy/transports/playground.ts` | `src/proxy/transports/playground.rs` | pool/TAP (requer site real p/ E2E) |
| `dashboard-state.ts` | `src/dashboard_state/*` | ✓ SQLite (mesmo schema) |
| `resources.ts` | `src/resources/*` | ✓ parsers + monitor real |
| `identity.ts` | `src/identity.rs` (+ options/script) | goldens (preset por conta, deviceScript byte-idêntico) |
| `updater.ts` | `src/updater.rs` | ✓ |
| `playground/account.ts`, `network.ts` | `src/playground/{account,network}.rs` | ✓ |
| `playground/page.ts`, `login-flow.ts`, `session.ts` | `src/playground/{page,login_flow,session}.rs` via CDP próprio (`src/playground/cdp/`) | CDP smoke com Chromium real |
| `cli.ts` (ajuda/parsing) | `src/cli.rs` | paridade byte-a-byte |

| `http.ts` | `src/http/{proxy,routes,actions,orchestrated,server,serve,settings,types}.rs` | ✓ integração (chat OpenAI/Claude/stream, orquestrador com failover, erros) |
| `backend-hub.ts` | `src/backend_hub/{mod,host,routes,ws}.rs` | ✓ (info/projetos/SSE comparados com o TS) |
| `supervisor.ts` | `src/supervisor/{mod,process}.rs` | ✓ restart gracioso E2E (geração #2) |
| `cli.ts` (execução) | `src/cli/{execute,dashboard,paths}.rs` | serve core/supervisor validados; ask/login/worker portados |

## O que falta

- E2E contra o site real do Playground (`build.nvidia.com`) com conta
  autenticada (geração via CDP, `ask`, login assistido/gravado) e paridade
  de respostas de geração byte a byte
- Só então promover o Rust a padrão (trocar `bun backend/cli.ts` por
  `backend-rust` nos scripts/instaladores, com migração do estado)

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
  (runtime Rust não tem heap JS; forma idêntica, heap=0), IndexedDB não é
  restaurada via CDP (merge de preservação mantido), `deviceScript` e
  bindings usam serialização JSON (contrato do CDP).

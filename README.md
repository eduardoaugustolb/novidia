<div align="center">

<img src="brand/engraving.png" alt="Novidia" width="220" />

# Novidia

**Workspace local-first de agentes de IA, CLI interativa e backend orquestrador multi-modelo para modelos NVIDIA — zero nuvem própria, sincronização em tempo real entre clientes.**

[![Rust](https://img.shields.io/badge/rust-%23000000.svg?style=for-the-badge&logo=rust&logoColor=white)](desktop/README.md)
[![TypeScript](https://img.shields.io/badge/typescript-%23007ACC.svg?style=for-the-badge&logo=typescript&logoColor=white)](tui/src/index.ts)
[![Bun](https://img.shields.io/badge/Bun-%23000000.svg?style=for-the-badge&logo=bun&logoColor=white)](package.json)
[![Linux](https://img.shields.io/badge/Linux-FCC624?style=for-the-badge&logo=linux&logoColor=black)](install-desktop.sh)
[![Playwright](https://img.shields.io/badge/Playwright-45ba4b?style=for-the-badge&logo=Playwright&logoColor=white)](docs/architecture.md)
[![SQLite](https://img.shields.io/badge/sqlite-%2307405e.svg?style=for-the-badge&logo=sqlite&logoColor=white)](docs/api-and-telemetry.md)
[![MIT](https://img.shields.io/badge/License-MIT-yellow.svg?style=for-the-badge)](LICENSE)

</div>

---

O **Novidia** unifica em uma única pilha local (`http://127.0.0.1:8788`) um proxy compatível com **OpenAI** e **Anthropic** (via Playwright/Chromium no NVIDIA Playground e chaves `NVIDIA_API_KEY*`), um **Garçom Inteligente** de roteamento multi-modelo com failover e ponte de visão, um **harness completo de agente em Rust** (`novidia-host` / `novidia-runtime`), uma **CLI interativa TUI** (`bun run cli`) e um **app desktop nativo em gpUI** (`novidia-app`).

> **Aviso:** projeto experimental sem vínculo com NVIDIA, OpenAI ou Anthropic. A interface do Playground pode mudar sem aviso. Use apenas com conta autorizada e respeite os termos e limites da plataforma.

## Visão Geral da Arquitetura

- **Backend local unificado (`http://127.0.0.1:8788`):** escuta exclusivamente em loopback, publica descoberta em `~/.novidia/backend.json` e mantém barramento em tempo real via SSE (`GET /api/events`) e WebSocket (`WS /api/ws`).
- **Três clientes sincronizados:** App Desktop nativo (`desktop/app` em gpUI), CLI interativa TUI (`bun run cli`) e Dashboard Web (`dashboard/`) compartilham sessões, pastas de projetos, aprovações, modos (`Normal`, `Accept Edits`, `YOLO`) e terminais PTY.
- **Zero nuvem própria:** histórico, telemetria e perfis ficam localmente em `.playground/` e `~/.novidia/`. Apenas prompts, ferramentas e imagens autorizadas trafegam pelos transportes NVIDIA selecionados.

## Garçom Inteligente (`"model": "orchestrator"`)

Quando o cliente solicita `"model": "orchestrator"`, o backend classifica a requisição em tempo real e seleciona o modelo ideal com fallback automático por EWMA e circuit breaker:

| Tier | Modelos padrão | Critério principal |
| --- | --- | --- |
| **Planning** | `z-ai/glm-5.3-flash`, `minimaxai/minimax-m3.1-flash` | `/plan`, arquitetura, explicações, revisões e fallback padrão |
| **Coding** | `thinkingmachines/inkling-2-small` | Tools de arquivo/shell recentes, diffs, blocos de código ou verbos de edição |
| **Extreme** | `moonshotai/kimi-k3.1-pro` | Contexto >= `48.000` chars, >= `16` mensagens, loops de erro ou depuração/auditoria complexa |

Modelos suportados diretamente: `moonshotai/kimi-k3.1-pro`, `minimaxai/minimax-m3.1-flash`, `z-ai/glm-5.3-flash`, `thinkingmachines/inkling-2-small` e `mistralai/mistral-large-4-1t-a52b` (além da ponte de visão com `google/paligemma` e `nvidia/nemotron-3-nano-omni-30b-a3b-reasoning`).

## Quick Start

### 1. Instalar dependências e autenticar

```sh
git clone https://github.com/eduardoaugustolb/novidia.git
cd novidia
bun install --frozen-lockfile
bunx --bun playwright install chromium
bun run playground login
```

### 2. Iniciar o backend unificado

```sh
bun run backend
```

O servidor sobe em `http://127.0.0.1:8788` com os endpoints `/v1/chat/completions`, `/v1/messages`, `/v1/models`, `/api.json`, `/api/*` e o dashboard web. Para usar todas as contas locais e chaves `NVIDIA_API_KEY*`:

```sh
bun run novidia serve --all-accounts --nvidia-api
```

### 3. Instalar clientes separadamente (com verificação automática do backend)

Cada cliente possui seu próprio instalador independente — ambos verificam se o backend local compartilhado (`~/.local/share/novidia/backend`) já está instalado e o baixam automaticamente apenas se ainda não existir:

```sh
# Instalar apenas o cliente CLI TUI (comandos: novidia e novidia-backend)
curl -fsSL https://raw.githubusercontent.com/eduardoaugustolb/novidia/main/install-cli.sh | bash

# Instalar apenas o App Desktop nativo gpUI (AppImage Linux x86_64)
curl -fsSL https://raw.githubusercontent.com/eduardoaugustolb/novidia/main/install-desktop.sh | bash
```

Ou rodar direto do repositório:

```sh
# Terminal TUI (Shift+Tab alterna modo, Ctrl+M escolhe modelo, /help lista comandos)
bun run cli

# Compilar e rodar o desktop diretamente do repositório
./run-app.sh
```

## Documentação

| Guia | Conteúdo |
| --- | --- |
| [Arquitetura](docs/architecture.md) | Backend local unificado, SSE/WebSocket, `~/.novidia/backend.json` e harness Rust |
| [Instalação](docs/installation.md) | Requisitos, login no Playground, `bun run backend`, CLI e AppImage/build desktop |
| [Garçom Inteligente e Visão](docs/orchestrator.md) | Modelos, classificação Planning/Coding/Extreme, EWMA, GLM budget e Vision Bridge |
| [Configuração e Rede](docs/configuration.md) | Variáveis `PLAYGROUND_*` / `NOVIDIA_*`, multi-conta, `keys.env`, flights e proxies |
| [API, Telemetria e Privacidade](docs/api-and-telemetry.md) | Endpoints HTTP/SSE/WS, `dashboard.sqlite`, árvore de recursos e garantias locais |
| [CLI TUI e App Desktop](docs/cli-and-desktop.md) | Atalhos, comandos `/slash`, pastas de projeto, aprovações, heatmap e `novidia acp` |
| [Auditoria DeepSeek Harness](docs/deepseek-harness-gap.md) | Paridade implementada vs. roadmap em relação ao `deepseek-harness` |
| [Benchmark Playground](docs/benchmark-playground.md) | Medições de latência com MiniMax M3.1 Flash (aba fria vs. aba pronta) |
| [Extensão de Navegador](docs/extensao-navegador.md) | Viabilidade e decisão sobre integração com o navegador principal |

Documentos complementares: [Design System](DESIGN.md) · [Workspace Rust](desktop/README.md) · [Arquitetura Rust](desktop/ARCHITECTURE.md) · [Contribuição](CONTRIBUTING.md) · [Segurança](SECURITY.md) · [Código de Conduta](CODE_OF_CONDUCT.md) · [Changelog](CHANGELOG.md).

## Testes

```sh
bun run quality       # documentação, harness, testes Bun e build do dashboard
bun run quality:docs  # apenas validação de documentação e links
```

## Licença

Distribuído sob a licença MIT. Consulte [LICENSE](LICENSE).

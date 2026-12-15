<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="brand/ivvo-dark.svg">
  <img src="brand/ivvo-light.svg" alt="Ivvo" width="280">
</picture>

# Ivvo

<sub><a href="README.md">English</a> · <b>Português (BR)</b></sub>

**Seu companheiro de código. Qualquer modelo.**

Um companheiro de programação e workspace local-first para modelos de IA: proxy compatível com OpenAI e Anthropic,<br>roteamento adaptativo entre modelos e três clientes sincronizados por um único backend local.

[Início rápido](#início-rápido) · [Documentação](docs/installation.pt-BR.md) · [Arquitetura](docs/architecture.pt-BR.md) · [English](README.md)

[![Rust](https://img.shields.io/badge/Rust-1.85%2B-093E39?style=flat-square&logo=rust&logoColor=A3EAD3)](backend/Cargo.toml) [![Linux](https://img.shields.io/badge/Linux-x86__64-093E39?style=flat-square&logo=linux&logoColor=A3EAD3)](install-desktop.sh) [![@withivvo](https://img.shields.io/badge/GitHub-%40withivvo-093E39?style=flat-square&logo=github&logoColor=A3EAD3)](https://github.com/withivvo) [![MIT](https://img.shields.io/badge/licen%C3%A7a-MIT-093E39?style=flat-square)](LICENSE)

</div>

## O que é

O Ivvo transforma uma sessão autorizada do [NVIDIA Playground](https://build.nvidia.com/) — ou as suas chaves da API NVIDIA — em um único endpoint local em `http://127.0.0.1:8788`, compatível com as APIs da OpenAI e da Anthropic.

Ao redor desse endpoint, ele reúne o que falta para trabalhar com esses modelos no dia a dia: roteamento adaptativo, um harness completo de agente de código e três clientes sincronizados. Histórico, aprovações, pastas de projeto e terminais ficam na sua máquina; somente as requisições de inferência saem dela.

## O que você recebe

| Recurso | Detalhes |
| --- | --- |
| **Duas APIs, uma porta** | `POST /v1/chat/completions`, `POST /v1/messages`, `GET /v1/models` e o catálogo `/api.json`, além do dashboard web — tudo em loopback. |
| **Roteamento do Garçom Inteligente** | Envie `"model": "orchestrator"` e cada turno é classificado como Planning, Coding ou Extreme, ranqueado por latência EWMA, protegido por circuit breaker e repetido em outro modelo antes de o cliente ver uma falha. |
| **Harness de agente em Rust** | Sessões, ferramentas de workspace, aprovações em linguagem natural, servidores MCP, skills, terminais PTY, compactação de contexto e agendamentos em `ivvo-host` / `ivvo-runtime`. |
| **Três clientes sincronizados** | Desktop nativo em gpUI, TUI em tela cheia e dashboard web compartilham sessões, pastas de projeto, modos de aprovação e terminais via SSE e WebSocket. |
| **Ponte de visão** | Imagens enviadas a modelos sem visão nativa são descritas antes por um modelo de visão; modelos com visão nativa, como o MiniMax M3.1 Flash, as recebem diretamente. |
| **Local por padrão** | O estado fica em `.playground/` e `~/.ivvo/`, a descoberta é atômica em `~/.ivvo/backend.json` e o backend rejeita requisições cross-origin e de DNS rebinding. |

## Arquitetura

```mermaid
flowchart TB
  subgraph clients["Clientes"]
    desktop["Desktop · gpUI"]
    tui["Terminal · TUI"]
    web["Dashboard web"]
  end

  hub["Backend local unificado<br/>127.0.0.1:8788<br/>HTTP · SSE · WebSocket"]

  subgraph routing["Roteamento e transportes"]
    api["API OpenAI + Anthropic"]
    waiter["Garçom Inteligente<br/>EWMA · circuit breaker"]
    vision["Ponte de visão"]
  end

  harness["Harness de agente em Rust<br/>sessões · ferramentas · MCP · PTY"]
  nvidia["NVIDIA<br/>Playground · chaves de API"]

  desktop & tui & web --> hub
  hub --> api --> waiter --> nvidia
  api --> vision --> nvidia
  hub <--> harness
```

O backend mantém um único processo do Chromium com um `BrowserContext` isolado por perfil do Playground, ou chama a API oficial da NVIDIA quando `--nvidia-api` está ativo. Um pool de páginas pré-hidratadas reduz o custo de navegação. Veja [Arquitetura](docs/architecture.pt-BR.md) para o envelope de eventos, a descoberta do host e o modelo de segurança.

## Início rápido

### 1. Instale as dependências

```sh
git clone https://github.com/eduardoaugustolb/ivvo.git
cd ivvo
cargo build --release --manifest-path backend/Cargo.toml
cargo build --release --manifest-path tui/Cargo.toml
bun install --frozen-lockfile   # só é necessário para compilar o dashboard web
bunx --bun playwright install chromium
```

Requer Rust 1.85+ (backend e TUI em Rust), [Bun](https://bun.sh/) `1.4.2` para o build do dashboard e os scripts de conveniência `bun run`, Chromium (do sistema ou gerenciado pelo Playwright) e uma conta autorizada no NVIDIA Playground e/ou chaves `NVIDIA_API_KEY*`.

### 2. Autentique e suba o backend

```sh
bun run playground login   # abre o Chromium; clique em Login e conclua o fluxo da NVIDIA
bun run backend            # compila o dashboard e serve http://127.0.0.1:8788
```

Para carregar todos os perfis locais e chaves da API NVIDIA:

```sh
bun run ivvo serve --all-accounts --nvidia-api
```

### 3. Escolha um cliente

```sh
bun run cli                # TUI interativa
./run-app.sh               # compila e abre o app desktop nativo (Rust)
```

O dashboard web já está disponível em `http://127.0.0.1:8788`. Você também pode apontar ferramentas existentes para o proxy:

```sh
curl http://127.0.0.1:8788/v1/chat/completions \
  -H 'Content-Type: application/json' \
  -d '{
    "model": "orchestrator",
    "messages": [{ "role": "user", "content": "Explique este repositório." }]
  }'
```

Use `http://127.0.0.1:8788/v1` como base URL da OpenAI, ou `http://127.0.0.1:8788` para clientes compatíveis com a Anthropic.

### Clientes pré-compilados

Cada instalador verifica o backend compartilhado em `~/.local/share/ivvo/backend` e só o baixa quando estiver ausente ou desatualizado:

```sh
# Somente a TUI (instala ivvo e ivvo-cli)
curl -fsSL https://raw.githubusercontent.com/eduardoaugustolb/ivvo/main/install-cli.sh | bash

# Somente o Desktop (AppImage, Linux x86_64)
curl -fsSL https://raw.githubusercontent.com/eduardoaugustolb/ivvo/main/install-desktop.sh | bash
```

## Roteamento de modelos

Quando o modelo solicitado é `orchestrator`, o Garçom Inteligente escolhe um tier e testa os modelos na ordem:

| Tier | Ordem de preferência | Escolhido quando |
| --- | --- | --- |
| **Planning** | `moonshotai/kimi-k3.1-pro` → `z-ai/glm-5.3-flash` → `minimaxai/minimax-m3.1-flash` | `/plan`, arquitetura, explicações, revisões e docs; fallback padrão |
| **Coding** | `thinkingmachines/inkling-2-mini` → `z-ai/glm-5.3-flash` → `minimaxai/minimax-m3.1-flash` | Ferramentas recentes de arquivo/shell, diffs, blocos de código, caminhos de arquivo ou verbos de implementação |
| **Extreme** | `moonshotai/kimi-k3.1-pro` → `z-ai/glm-5.3-flash` → `minimaxai/minimax-m3.1-flash` | Contexto ≥ 48.000 caracteres, ≥ 16 mensagens, loops de erro ou depuração/auditoria complexa |

Você pode ignorar a classificação informando um modelo diretamente (`moonshotai/kimi-k3.1-pro`, `z-ai/glm-5.3-flash`, `thinkingmachines/inkling-2-mini`, `minimaxai/minimax-m3.1-flash`) ou forçar um tier com o cabeçalho `x-ivvo-task-kind`. Rotas, pesos EWMA e timeouts são editáveis na aba **Orquestrador** do dashboard. Detalhes: [Orquestrador e visão](docs/orchestrator.pt-BR.md).

## Clientes

| Cliente | Como iniciar | Destaques |
| --- | --- | --- |
| **Desktop** | `./run-app.sh` ou `ivvo-app` após instalar o AppImage | gpUI nativo, colagem de imagens, cartões de aprovação, terminal PTY, heatmap de atividade, temas claro e escuro |
| **Terminal** | `bun run cli` ou `ivvo` após instalar a CLI | TUI em tela cheia, comandos `/slash`, autocomplete de `@arquivo` e `$skill`, seletor de modelos, `/plan` |
| **Web** | `http://127.0.0.1:8788` | Perfis, contas e chaves, ajuste do Garçom Inteligente, políticas de visão, telemetria |
| **IDE / ACP** | `ivvo acp` | Agent Client Protocol via stdio para editores compatíveis |
| **T3 Code** | `bun run t3:setup` | [Provedor ACP local para threads e worktrees](docs/cli-and-desktop.pt-BR.md#t3-code) |

O app desktop é Linux x86_64 (Wayland). O workspace Rust fica em [`desktop/`](desktop/README.pt-BR.md). Atalhos e comandos `/slash` estão em [CLI e desktop](docs/cli-and-desktop.pt-BR.md).

## Documentação

| Guia | Conteúdo |
| --- | --- |
| [Instalação](docs/installation.pt-BR.md) | Requisitos, login no Playground, instaladores, build do desktop, atualização automática |
| [Arquitetura](docs/architecture.pt-BR.md) | Backend unificado, hub SSE/WebSocket, descoberta do host, transportes de navegador |
| [Orquestrador e visão](docs/orchestrator.pt-BR.md) | Tiers de modelos, ranking EWMA, circuit breaker, orçamento do GLM, Vision Bridge |
| [Configuração](docs/configuration.pt-BR.md) | Variáveis `PLAYGROUND_*` / `IVVO_*`, multi-conta, `keys.env`, proxies |
| [API e telemetria](docs/api-and-telemetry.pt-BR.md) | Endpoints HTTP/SSE/WS, `dashboard.sqlite`, árvore de recursos, garantias de privacidade |
| [CLI e desktop](docs/cli-and-desktop.pt-BR.md) | Atalhos, comandos `/slash`, pastas de projeto, aprovações, ACP |
| [Auditoria do DeepSeek harness](docs/deepseek-harness-gap.pt-BR.md) | Paridade implementada vs. roadmap restante |
| [Benchmark do Playground](docs/benchmark-playground.pt-BR.md) | Medições de latência com MiniMax M3.1 Flash (aba fria vs. aba pronta) |
| [Extensão de navegador](docs/extensao-navegador.pt-BR.md) | Viabilidade e decisão sobre reutilizar o navegador principal |

Também: [Design system](DESIGN.pt-BR.md) · [Workspace Rust](desktop/README.pt-BR.md) · [Contribuição](CONTRIBUTING.pt-BR.md) · [Segurança](SECURITY.pt-BR.md) · [Código de conduta](CODE_OF_CONDUCT.pt-BR.md) · [Changelog](CHANGELOG.pt-BR.md).

## Desenvolvimento

```sh
bun run quality       # gate de docs, testes do harness, testes Rust (backend + TUI) e build do dashboard
bun run quality:docs  # apenas validação de documentação e links
```

Os commits seguem Conventional Commits. Os gates de `pre-commit`, `prepare-commit-msg` (trailer de coautoria do Ivvo) e `commit-msg` ficam em `.harness/hooks`; ative-os com `git config --local core.hooksPath .harness/hooks`. Consulte [CONTRIBUTING.pt-BR.md](CONTRIBUTING.pt-BR.md) para as regras de revisão e escopo.

## Privacidade e escopo

O Ivvo é um projeto experimental, sem vínculo com NVIDIA, OpenAI ou Anthropic. A interface do Playground pode mudar sem aviso. Use apenas com contas autorizadas e respeite os termos e limites da plataforma.

Não faça commit nem compartilhe `.playground/`, `storage-state.json`, `login-flow.json`, `account.json` ou `keys.env`: eles contêm cookies de sessão e, no fluxo de login gravado, os valores digitados. Veja [SECURITY.pt-BR.md](SECURITY.pt-BR.md) para a política completa e [API e telemetria](docs/api-and-telemetry.pt-BR.md#privacidade-e-segurança) para o que é armazenado e o que é enviado à NVIDIA.

## Licença

MIT. Consulte [LICENSE](LICENSE).

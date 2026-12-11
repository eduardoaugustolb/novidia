# NOVIDIA Harness em Rust (gpUI)

<sub><a href="README.md">English</a> · <b>Português (BR)</b></sub>

Clone do [deepseek-harness](https://github.com/deepseek-ai/deepseek-harness)
reescrito em Rust, com interface nativa [gpUI](https://gpui.rs/) — sem
Electron, sem navegador. A arquitetura, os contratos entre crates e o mapa de
cobertura dos pacotes do original estão em [`ARCHITECTURE.md`](ARCHITECTURE.md).

## Requisitos

- Rust 1.85+ (edition 2024)
- Linux com Wayland (o app usa gpUI) e `XDG_RUNTIME_DIR` configurado
- Para o modelo: o proxy NVIDIA local em `http://127.0.0.1:8788` (o playground
  web da raiz do repositório) ou qualquer endpoint compatível com OpenAI

## Compilar

```bash
cd desktop
cargo build --workspace
cargo build -p novidia-app        # app nativo (gpUI)
cargo build -p novidia-cli --bin novidia   # binário do harness
```

Para gerar um AppImage portátil localmente em `dist/novidia-app-x86_64.AppImage`:

```bash
./build-appimage.sh
```

Para instalar o AppImage publicado no GitHub Releases (com ícone e atalho `.desktop` em `~/.local/share/applications/novidia.desktop`):

```bash
curl -fsSL https://raw.githubusercontent.com/eduardoaugustolb/novidia/main/install-desktop.sh | bash
```

Ou a partir do repositório local (`./install-desktop.sh --from-file dist/novidia-app-x86_64.AppImage`). Use `--uninstall` para remover.

## Rodar

O executável `novidia-app` é um binário único multi-modo pronto para distribuição portátil (AppImage, `.tar.xz`, `.exe`): ao abrir a janela, ele detecta se já existe um host local saudável no perfil (`$NOVIDIA_HOME/host.json`) e, se não houver, inicia automaticamente um processo filho isolado via `--internal-host`, encerrando-o com segurança ao fechar a janela (com watchdog anti-órfão).

Na raiz do repositório, o atalho [`run-app.sh`](../run-app.sh) compila, sobe o proxy NVIDIA (se ainda não estiver ativo) e abre a janela:

```bash
./run-app.sh             # inicia proxy + app (host gerenciado automaticamente)
./run-app.sh --ui-only   # abre apenas novidia-app (que sobe/anexa o host local sozinho)
```

Para abrir apenas a interface compilada diretamente (como ocorre em AppImage, `.tar.xz` ou `.exe`):

```bash
WAYLAND_DISPLAY=wayland-1 XDG_RUNTIME_DIR=/run/user/$(id -u) ./target/debug/novidia-app
```

Para subir o host local manualmente em separado (`novidia serve`, ao qual a janela se anexa sem derrubá-lo ao fechar):

```bash
# sobe o host local (HTTP + SSE) e grava o endpoint em $NOVIDIA_HOME/host.json
NOVIDIA_HOME=/tmp/novidia-home \
  ./target/debug/novidia serve --port 8798 \
  --model moonshotai/kimi-k3.1-pro --base-url http://127.0.0.1:8788
```

O binário `novidia` também atende comandos de terminal e integração IDE via ACP:

```bash
novidia ask "explique este repositório" --model moonshotai/kimi-k3.1-pro
novidia acp
novidia profiles
novidia plugins list
novidia market list
novidia doctor
```

## Testes

```bash
cd desktop
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

## Estrutura

- `app/` — shell nativo gpUI (sessões, terminal, plano, aprovações, agenda,
  entregáveis, harness e as seções do dashboard do proxy NVIDIA)
- `crates/runtime/` — integração: monta o host real, o agent loop e as tools de
  cada sessão (jobs, skills, MCP, entregáveis, perguntas, workflow,
  agendamento, compactação)
- `crates/host/` — servidor local: sessões, eventos, aprovações, perguntas,
  planner, capabilities do harness, agenda e entregáveis
- `crates/agent/`, `crates/llm/`, `crates/session/`, `crates/tools/` — núcleo do
  agent loop, adapters de LLM, sessões e tools do workspace
- demais `crates/` — plugins do original portados um a um (mcp, browser, lsp,
  jobs, subagent, team, planner, skill, ptc, remote, compaction, schedule,
  deliverables, interaction, guard, context, session-query, storage, config,
  boot, telemetry, sdk, workspace)

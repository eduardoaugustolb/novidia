# Instalação e Primeiros Passos

<sub><a href="installation.md">English</a> · <b>Português (BR)</b></sub>

Este guia cobre os requisitos, a instalação a partir do código-fonte, a autenticação no NVIDIA Playground e a execução do backend unificado, da CLI interativa e do app desktop nativo gpUI.

## Requisitos

- **Rust `1.85+`** — o backend (`backend-rust/`), a TUI (`tui-rust/`) e o workspace desktop são Rust. Necessário para compilar da fonte; não necessário nos instaladores pré-compilados.
- **[Bun](https://bun.sh/) `1.4.2`** (mesma versão usada no CI) — apenas para compilar o dashboard web e rodar os scripts de conveniência `bun run`.
- **Chromium** instalado no sistema (via `CHROMIUM_PATH`, `PATH` ou cache do Playwright). O backend Rust o controla diretamente via CDP.
- Sessão **Linux com Wayland** (`XDG_RUNTIME_DIR` configurado) caso queira compilar ou rodar o aplicativo nativo gpUI (`novidia-app`).
- Conta com acesso autorizado ao [NVIDIA Playground](https://build.nvidia.com/) e/ou chaves `NVIDIA_API_KEY*`.

## Instalação do repositório

```sh
git clone https://github.com/eduardoaugustolb/novidia.git
cd novidia
cargo build --release --manifest-path backend-rust/Cargo.toml
cargo build --release --manifest-path tui-rust/Cargo.toml
bun install --frozen-lockfile   # apenas para o build do dashboard
bunx --bun playwright install chromium
```

Se já houver um Chromium instalado no sistema, aponte `CHROMIUM_PATH` para o executável quando necessário.

## Autenticação no Playground

Para usar perfis do Playground, faça o login interativo em um terminal:

```sh
bun run playground login
```

Clique em **Login** na janela do Chromium e conclua a autenticação na NVIDIA. A janela fecha automaticamente quando o Playground exibe o menu de perfil.

O primeiro login é **assistido e gravado**: cada clique e cada campo preenchido viram um fluxo em `.playground/accounts/<nome>/login-flow.json` (modo `0600`). Nas próximas renovações o `login` reproduz esse fluxo sozinho, com variação de tempo e posição dos cliques, sem pedir interação. Se a reprodução falhar (por exemplo, uma tela nova ou um código de verificação), o login assistido abre automaticamente e grava um fluxo novo.

```sh
bun run playground login --record            # ignora o fluxo antigo e grava um novo
bun run playground login --account equipe-a  # reproduz o fluxo gravado de equipe-a
```

- A sessão padrão fica salva em `.playground/storage-state.json` (ou em `.playground/accounts/<nome>/storage-state.json` para contas adicionais).
- O email da conta é extraído do cookie `__ngc_ui` e salvo em `.playground/accounts/<nome>/account.json` para aparecer na aba **Perfis** do dashboard.
- Perfis legados no subdiretório `nvidia-playground/` de cada conta são migrados automaticamente na primeira abertura.
- Use `PLAYGROUND_STATE_DIR` para mover o diretório de estado.

> **Aviso de segurança:** nunca compartilhe `.playground/` nem arquivos `storage-state.json`, `login-flow.json`, `account.json` ou `keys.env`. O `login-flow.json` guarda os valores digitados durante a gravação — inclusive a senha, quando ela foi digitada — e o `storage-state.json` guarda cookies de sessão. Os dois arquivos ficam com modo `0600`, mas continuam sendo credenciais locais.

Para autenticar contas adicionais:

```sh
bun run playground login --account equipe-a
bun run playground login --account equipe-b
```

Veja os tempos de carregamento e envio no [benchmark do Playground com MiniMax](benchmark-playground.pt-BR.md) e a análise sobre extensão de navegador em [docs/extensao-navegador.md](extensao-navegador.pt-BR.md).

## Subindo o backend local unificado

Inicie o servidor local (`http://127.0.0.1:8788`), que compila o dashboard com Vite e expõe os endpoints OpenAI/Anthropic, o dashboard web e o hub em tempo real:

```sh
bun run backend
```

Comandos equivalentes e opções úteis:

```sh
bun run novidia serve --all-accounts
bun run playground serve --all-accounts --nvidia-api
bun run playground ask "Explique o que este projeto faz"
bun run playground models
```

Consulte todos os comandos disponíveis com `bun run novidia --help` (ou `bun run playground --help`).

## Instaladores separados dos clientes (CLI e Desktop)

O Novidia oferece dois scripts independentes — [`install-cli.sh`](../install-cli.sh) e [`install-desktop.sh`](../install-desktop.sh) — para instalar cada cliente separadamente sem duplicar o backend local.

Antes de instalar o cliente escolhido, **ambos os scripts verificam automaticamente** se o backend compartilhado já existe em `~/.local/share/novidia/backend` (`$NOVIDIA_BACKEND_DIR`):

- Se o backend **já estiver instalado na mesma revisão** (commit, tag ou SHA da branch), o script o reutiliza sem baixar novamente.
- Se **ainda não estiver instalado ou estiver desatualizado**, o script baixa o backend Rust da release mais recente do GitHub (`novidia-backend-<tag>-x86_64.tar.gz`, SHA-256 verificado salvo `--skip-checksum`), compila o dashboard web quando compila da fonte, garante um binário Chromium disponível (exceto com `--skip-chromium`) e cria o comando auxiliar `~/.local/bin/novidia-backend`. Com `--branch` ou `--from-repo`, o backend é compilado da fonte com cargo. A instalação anterior é substituída no lugar e o diretório `.playground/` é preservado.

### Instalar o cliente CLI (`install-cli.sh`)

Instala a CLI interativa TUI em `~/.local/share/novidia/cli` e cria os comandos `~/.local/bin/novidia` e `~/.local/bin/novidia-cli` (além de `~/.local/bin/novidia-backend` caso o backend tenha sido baixado):

```sh
curl -fsSL https://raw.githubusercontent.com/eduardoaugustolb/novidia/main/install-cli.sh | bash
```

Opções úteis:

- `--update-backend`: força atualização do backend compartilhado mesmo quando a revisão instalada já é a mais recente.
- `--skip-backend`: instala apenas o cliente CLI sem verificar ou baixar o backend.
- `--skip-chromium`: não baixa o Chromium do Playwright durante o setup do backend.
- `--tag <tag>`: instala os assets de uma release específica.
- `--branch <branch>`: compila backend/CLI dessa branch com cargo.
- `--skip-checksum`: pula a verificação SHA-256 dos assets da release.
- `--from-repo <dir>`: instala a partir de um clone local (compila com cargo) em vez de baixar do GitHub.
- `--uninstall` / `--uninstall-all`: remove só a CLI (mantendo o backend para o Desktop) ou remove CLI + backend compartilhado.

### Instalar o cliente Desktop (`install-desktop.sh`)

Verifica/instala o backend compartilhado em `~/.local/share/novidia/backend`, baixa o AppImage oficial (`novidia-app-x86_64.AppImage`) das GitHub Releases, valida o SHA-256, instala em `~/.local/bin/novidia-app`, registra o ícone quadrado incluído no AppImage e cria o atalho `~/.local/share/applications/novidia.desktop` já apontando `NOVIDIA_BACKEND_DIR` para o backend compartilhado:

```sh
curl -fsSL https://raw.githubusercontent.com/eduardoaugustolb/novidia/main/install-desktop.sh | bash
```

Use `--from-file dist/novidia-app-x86_64.AppImage` para instalar uma build local, `--update-backend` / `--skip-backend` para controlar o backend compartilhado, ou `--uninstall` / `--uninstall-all` para remover só o Desktop ou Desktop + backend.

## Self-update (Backend, CLI e Desktop)

Todos os componentes suportam atualização automática a partir das GitHub Releases (`v0.MINOR.PATCH`):

- **Backend**: `bun run novidia update [--check] [--tag v0.x.y] [--force]` ou via API (`GET /api/update/status`, `POST /api/update/apply`). Controlado em segundo plano por `NOVIDIA_AUTO_UPDATE=off|check|apply` (padrão `check`, checagem a cada 6h).
- **CLI**: `novidia update [--check] [--backend]` ou o comando `/update [apply]` dentro da TUI.
- **Desktop (AppImage)**: verificação automática em segundo plano ao abrir e botão **Verificar / Atualizar** em **Configurações → Geral**.

> As releases são publicadas automaticamente no push para `main` pelo workflow `.github/workflows/release.yml` usando `scripts/next-version.ts`, sempre na faixa `v0.MINOR.PATCH` (nunca `1.x.x` ou superior).

## CLI interativa TUI (via repositório)

Com o repositório clonado localmente, execute a interface de terminal interativa:

```sh
bun run cli
```

Se o backend local (`http://127.0.0.1:8788`) ainda não estiver rodando, a CLI pode iniciá-lo automaticamente em segundo plano a partir do repositório ou de `~/.local/share/novidia/backend` (use `--no-spawn` para exigir uma instância já ativa). Também suporta execução direta (one-shot):

```sh
bun run cli --prompt "Resuma os arquivos em backend-rust/" --model orchestrator
```

Veja todos os atalhos e comandos `/slash` em [CLI TUI e App Desktop](cli-and-desktop.pt-BR.md).

## App Desktop nativo (build local em gpUI)

### Compilar e rodar localmente

A partir da raiz do repositório, use [`run-app.sh`](../run-app.sh):

```sh
./run-app.sh             # compila, garante o proxy/backend e abre o novidia-app
./run-app.sh --ui-only   # abre apenas o novidia-app
```

Ou compile manualmente dentro de `desktop/`:

```sh
cd desktop
cargo build --workspace
cargo build -p novidia-app
cargo build -p novidia-cli --bin novidia
./build-appimage.sh      # gera dist/novidia-app-x86_64.AppImage
```

O executável `novidia-app` detecta um backend/host saudável ou inicia seu próprio `--internal-host` isolado, encerrando-o com segurança ao fechar a janela.

## Binário Rust `novidia`

Após compilar `novidia-cli`, você também pode usar o binário Rust diretamente para subir o host standalone, rodar perguntas headless, inspecionar plugins ou conectar IDEs via ACP:

```sh
novidia serve --port 8798 --model moonshotai/kimi-k3.1-pro --base-url http://127.0.0.1:8788
novidia ask "Explique este repositório" --model moonshotai/kimi-k3.1-pro
novidia acp
novidia profiles
novidia plugins list
novidia market list
novidia doctor
```

Consulte também [`desktop/README.md`](../desktop/README.pt-BR.md) para detalhes do workspace Rust.

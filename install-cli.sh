#!/usr/bin/env bash
set -euo pipefail

DEFAULT_REPO="eduardoaugustolb/novidia"
REPO="${NOVIDIA_GITHUB_REPO:-$DEFAULT_REPO}"
TAG=""
BRANCH="${NOVIDIA_BRANCH:-main}"
FROM_REPO=""
SKIP_BACKEND=0
SKIP_CHROMIUM=0
UPDATE_BACKEND=0
UNINSTALL=0
UNINSTALL_ALL=0

BIN_DIR="${XDG_BIN_HOME:-$HOME/.local/bin}"
DATA_DIR="${XDG_DATA_HOME:-$HOME/.local/share}"
BACKEND_DIR="${NOVIDIA_BACKEND_DIR:-$DATA_DIR/novidia/backend}"
CLI_DIR="${NOVIDIA_CLI_DIR:-$DATA_DIR/novidia/cli}"

usage() {
  cat <<'EOF'
Uso: ./install-cli.sh [opções]

Instala o cliente CLI interativo (TUI) do Novidia em ~/.local/bin/novidia.
Antes de instalar a CLI, verifica se o backend local compartilhado
(~/.local/share/novidia/backend) já está instalado; caso não esteja, baixa e
configura o backend automaticamente.

Também pode ser executado diretamente via curl:
  curl -fsSL https://raw.githubusercontent.com/eduardoaugustolb/novidia/main/install-cli.sh | bash

Opções:
  --repo <owner/repo>     Repositório GitHub (padrão: eduardoaugustolb/novidia)
  --tag <tag>             Tag específica (padrão: branch main)
  --branch <branch>       Branch usada ao baixar os arquivos (padrão: main)
  --bin-dir <dir>         Pasta dos comandos instalados (padrão: ~/.local/bin)
  --backend-dir <dir>     Pasta do backend compartilhado (padrão: ~/.local/share/novidia/backend)
  --cli-dir <dir>         Pasta dos arquivos da CLI (padrão: ~/.local/share/novidia/cli)
  --from-repo <dir>       Instala a partir de um repositório local em vez de baixar
  --update-backend        Força reinstalação/atualização do backend compartilhado
  --skip-backend          Não verifica nem baixa o backend compartilhado
  --skip-chromium         Não executa 'playwright install chromium' ao instalar o backend
  --uninstall             Remove apenas o cliente CLI (preserva o backend compartilhado)
  --uninstall-all         Remove o cliente CLI e o backend compartilhado
  -h, --help              Exibe esta ajuda
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --repo)
      [[ $# -ge 2 ]] || { echo "Falta valor para --repo" >&2; exit 2; }
      REPO="$2"
      shift 2
      ;;
    --tag)
      [[ $# -ge 2 ]] || { echo "Falta valor para --tag" >&2; exit 2; }
      TAG="$2"
      shift 2
      ;;
    --branch)
      [[ $# -ge 2 ]] || { echo "Falta valor para --branch" >&2; exit 2; }
      BRANCH="$2"
      shift 2
      ;;
    --bin-dir)
      [[ $# -ge 2 ]] || { echo "Falta valor para --bin-dir" >&2; exit 2; }
      BIN_DIR="$2"
      shift 2
      ;;
    --backend-dir)
      [[ $# -ge 2 ]] || { echo "Falta valor para --backend-dir" >&2; exit 2; }
      BACKEND_DIR="$2"
      shift 2
      ;;
    --cli-dir)
      [[ $# -ge 2 ]] || { echo "Falta valor para --cli-dir" >&2; exit 2; }
      CLI_DIR="$2"
      shift 2
      ;;
    --from-repo)
      [[ $# -ge 2 ]] || { echo "Falta valor para --from-repo" >&2; exit 2; }
      FROM_REPO="$2"
      shift 2
      ;;
    --update-backend)
      UPDATE_BACKEND=1
      shift
      ;;
    --skip-backend)
      SKIP_BACKEND=1
      shift
      ;;
    --skip-chromium)
      SKIP_CHROMIUM=1
      shift
      ;;
    --uninstall)
      UNINSTALL=1
      shift
      ;;
    --uninstall-all)
      UNINSTALL=1
      UNINSTALL_ALL=1
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "Opção desconhecida: $1" >&2
      usage >&2
      exit 2
      ;;
  esac
done

CLI_BIN="$BIN_DIR/novidia"
CLI_ALIAS="$BIN_DIR/novidia-cli"
BACKEND_WRAPPER="$BIN_DIR/novidia-backend"

if [[ $UNINSTALL -eq 1 ]]; then
  echo "Removendo cliente CLI do Novidia..."
  rm -rf "$CLI_DIR" "$CLI_BIN" "$CLI_ALIAS"
  if [[ $UNINSTALL_ALL -eq 1 ]]; then
    echo "Removendo backend compartilhado em $BACKEND_DIR..."
    rm -rf "$BACKEND_DIR" "$BACKEND_WRAPPER"
  fi
  echo "Desinstalação concluída."
  exit 0
fi

download_file() {
  local url="$1"
  local dest="$2"
  if command -v curl >/dev/null 2>&1; then
    curl -fsSL -o "$dest" "$url"
  elif command -v wget >/dev/null 2>&1; then
    wget -qO "$dest" "$url"
  else
    echo "É necessário ter 'curl' ou 'wget' instalado para baixar arquivos." >&2
    exit 1
  fi
}

find_bun() {
  if [[ -n "${BUN_BIN:-}" && -x "${BUN_BIN}" ]]; then
    printf '%s\n' "$BUN_BIN"
    return 0
  fi
  if command -v bun >/dev/null 2>&1; then
    command -v bun
    return 0
  fi
  if [[ -x "$HOME/.bun/bin/bun" ]]; then
    printf '%s\n' "$HOME/.bun/bin/bun"
    return 0
  fi
  return 1
}

if ! BUN_BIN="$(find_bun)"; then
  echo "Bun não encontrado. Instale o Bun primeiro: curl -fsSL https://bun.sh/install | bash" >&2
  exit 1
fi

TMP_DIR="$(mktemp -d)"
cleanup() {
  rm -rf "$TMP_DIR"
}
trap cleanup EXIT

SRC_TREE=""
ensure_repo_tree() {
  if [[ -n "$SRC_TREE" && -d "$SRC_TREE" ]]; then
    return 0
  fi
  SRC_TREE="$TMP_DIR/repo"
  if [[ -n "$FROM_REPO" ]]; then
    [[ -d "$FROM_REPO" && -f "$FROM_REPO/tui/src/index.ts" ]] || {
      echo "Repositório local inválido em --from-repo: $FROM_REPO" >&2
      exit 1
    }
    echo "Usando repositório local: $FROM_REPO"
    mkdir -p "$SRC_TREE"
    tar --exclude='.git' --exclude='node_modules' --exclude='.playground' --exclude='desktop/target*' -C "$FROM_REPO" -cf - . | tar -C "$SRC_TREE" -xf -
    return 0
  fi

  local archive_url
  if [[ -n "$TAG" ]]; then
    archive_url="https://github.com/$REPO/archive/refs/tags/$TAG.tar.gz"
  else
    archive_url="https://github.com/$REPO/archive/refs/heads/$BRANCH.tar.gz"
  fi
  local archive_file="$TMP_DIR/novidia-src.tar.gz"
  echo "Baixando arquivos do Novidia de $archive_url..."
  download_file "$archive_url" "$archive_file"
  mkdir -p "$SRC_TREE"
  tar -xzf "$archive_file" -C "$SRC_TREE" --strip-components=1
}

backend_is_installed() {
  [[ -f "$BACKEND_DIR/package.json" && -d "$BACKEND_DIR/node_modules" ]] || return 1
  [[ -f "$BACKEND_DIR/backend/cli.ts" || -f "$BACKEND_DIR/src/cli.ts" ]]
}

# Entrada do servidor no layout instalado (novo: backend/cli.ts; legado: src/cli.ts).
backend_entry() {
  if [[ -f "$BACKEND_DIR/backend/cli.ts" ]]; then
    printf 'backend/cli.ts\n'
  else
    printf 'src/cli.ts\n'
  fi
}

backend_revision_file() {
  printf '%s/.novidia-source\n' "$BACKEND_DIR"
}

# Identifica a revisão que seria instalada sem baixar o código inteiro.
# - --from-repo: commit do clone local (com sufixo -dirty se houver mudanças)
# - --tag: nome da tag
# - branch: SHA do HEAD da branch na API do GitHub
source_revision() {
  if [[ -n "$FROM_REPO" ]]; then
    local sha
    sha="$(git -C "$FROM_REPO" rev-parse HEAD 2>/dev/null || true)"
    if [[ -z "$sha" ]]; then
      printf 'unknown\n'
    elif [[ -n "$(git -C "$FROM_REPO" status --porcelain 2>/dev/null)" ]]; then
      printf '%s-dirty\n' "$sha"
    else
      printf '%s\n' "$sha"
    fi
    return 0
  fi
  if [[ -n "$TAG" ]]; then
    printf 'tag:%s\n' "$TAG"
    return 0
  fi
  local api="https://api.github.com/repos/$REPO/commits/$BRANCH"
  local json=""
  if command -v curl >/dev/null 2>&1; then
    json="$(curl -fsSL --max-time 15 "$api" 2>/dev/null || true)"
  elif command -v wget >/dev/null 2>&1; then
    json="$(wget -qO- --timeout=15 "$api" 2>/dev/null || true)"
  fi
  local sha
  sha="$(printf '%s\n' "$json" | sed -n 's/.*"sha"[[:space:]]*:[[:space:]]*"\([0-9a-f]\{40\}\)".*/\1/p' | head -n 1)"
  if [[ -n "$sha" ]]; then
    printf '%s\n' "$sha"
  else
    printf 'unknown\n'
  fi
}

backend_is_current() {
  backend_is_installed || return 1
  local desired
  desired="$(source_revision)"
  [[ "$desired" != "unknown" ]] || return 1
  [[ -f "$(backend_revision_file)" ]] || return 1
  [[ "$(cat "$(backend_revision_file)")" == "$desired" ]]
}

write_backend_wrapper() {
  mkdir -p "$BIN_DIR"
  cat <<EOF > "$BACKEND_WRAPPER"
#!/usr/bin/env bash
set -euo pipefail
export NOVIDIA_BACKEND_DIR="$BACKEND_DIR"
BUN_EXEC="\${BUN_BIN:-$BUN_BIN}"
if [[ ! -x "\$BUN_EXEC" ]]; then
  BUN_EXEC="\$(command -v bun || echo "\$HOME/.bun/bin/bun")"
fi
cd "$BACKEND_DIR"
BACKEND_ENTRY="$(backend_entry)"
if [[ \$# -eq 0 ]]; then
  exec "\$BUN_EXEC" "\$BACKEND_ENTRY" serve --all-accounts
fi
exec "\$BUN_EXEC" "\$BACKEND_ENTRY" "\$@"
EOF
  chmod +x "$BACKEND_WRAPPER"
}

ensure_backend() {
  if [[ $SKIP_BACKEND -eq 1 ]]; then
    echo "Verificação do backend ignorada (--skip-backend)."
    return 0
  fi

  if [[ $UPDATE_BACKEND -eq 0 ]] && backend_is_current; then
    echo "Backend compartilhado já atualizado em $BACKEND_DIR (reutilizando)."
    if [[ ! -x "$BACKEND_WRAPPER" ]]; then
      write_backend_wrapper
    fi
    return 0
  fi

  local desired_revision
  desired_revision="$(source_revision)"

  if [[ $UPDATE_BACKEND -eq 1 ]]; then
    echo "Atualizando backend compartilhado em $BACKEND_DIR..."
  elif backend_is_installed; then
    echo "Backend compartilhado desatualizado em $BACKEND_DIR. Atualizando..."
  else
    echo "Backend compartilhado não encontrado. Baixando e instalando em $BACKEND_DIR..."
  fi

  ensure_repo_tree
  # Novo layout: backend/ + tui/; legado: src/.
  if [[ -f "$SRC_TREE/backend/cli.ts" ]]; then
    BACKEND_SRC_DIR="backend"
  elif [[ -f "$SRC_TREE/src/cli.ts" ]]; then
    BACKEND_SRC_DIR="src"
  else
    echo "Arquivos do backend ausentes na fonte baixada." >&2
    exit 1
  fi

  local stage_dir="$TMP_DIR/backend-stage"
  mkdir -p "$stage_dir"
  cp "$SRC_TREE/package.json" "$stage_dir/package.json"
  if [[ -f "$SRC_TREE/bun.lock" ]]; then
    cp "$SRC_TREE/bun.lock" "$stage_dir/bun.lock"
  fi
  cp -R "$SRC_TREE/$BACKEND_SRC_DIR" "$stage_dir/$BACKEND_SRC_DIR"
  if [[ -d "$SRC_TREE/tui" ]]; then
    cp -R "$SRC_TREE/tui" "$stage_dir/tui"
  fi
  if [[ -d "$SRC_TREE/dashboard" ]]; then
    cp -R "$SRC_TREE/dashboard" "$stage_dir/dashboard"
  fi
  if [[ -d "$SRC_TREE/brand" ]]; then
    cp -R "$SRC_TREE/brand" "$stage_dir/brand"
  fi

  echo "Instalando dependências do backend com Bun..."
  if [[ -f "$stage_dir/bun.lock" ]]; then
    (cd "$stage_dir" && "$BUN_BIN" install --frozen-lockfile)
  else
    (cd "$stage_dir" && "$BUN_BIN" install)
  fi

  if [[ -d "$stage_dir/dashboard" ]]; then
    echo "Compilando painel web do backend..."
    (cd "$stage_dir" && "$BUN_BIN" run dashboard:build)
  fi

  if [[ $SKIP_CHROMIUM -eq 0 && -z "${CHROMIUM_PATH:-}" ]]; then
    echo "Garantindo Chromium do Playwright..."
    (cd "$stage_dir" && "$BUN_BIN" x --bun playwright install chromium)
  fi

  mkdir -p "$(dirname "$BACKEND_DIR")"
  if [[ -d "$BACKEND_DIR/.playground" && ! -d "$stage_dir/.playground" ]]; then
    mv "$BACKEND_DIR/.playground" "$stage_dir/.playground"
  fi
  rm -rf "$BACKEND_DIR"
  mv "$stage_dir" "$BACKEND_DIR"
  printf '%s\n' "$desired_revision" > "$(backend_revision_file)"
  write_backend_wrapper
  echo "Backend instalado em $BACKEND_DIR (comando: $BACKEND_WRAPPER)."
}

ensure_backend

ensure_repo_tree
[[ -f "$SRC_TREE/tui/src/index.ts" ]] || {
  echo "Arquivos da CLI ausentes na fonte baixada." >&2
  exit 1
}

echo "Instalando cliente CLI em $CLI_DIR..."
CLI_STAGE="$TMP_DIR/cli-stage"
mkdir -p "$CLI_STAGE"
cp -R "$SRC_TREE/tui/src" "$CLI_STAGE/src"
if [[ -f "$SRC_TREE/brand/engraving.png" ]]; then
  mkdir -p "$CLI_STAGE/src/brand"
  cp "$SRC_TREE/brand/engraving.png" "$CLI_STAGE/src/brand/engraving.png"
fi
mkdir -p "$(dirname "$CLI_DIR")"
rm -rf "$CLI_DIR"
mv "$CLI_STAGE" "$CLI_DIR"

mkdir -p "$BIN_DIR"
cat <<EOF > "$CLI_BIN"
#!/usr/bin/env bash
set -euo pipefail
export NOVIDIA_BACKEND_DIR="\${NOVIDIA_BACKEND_DIR:-$BACKEND_DIR}"
BUN_EXEC="\${BUN_BIN:-$BUN_BIN}"
if [[ ! -x "\$BUN_EXEC" ]]; then
  BUN_EXEC="\$(command -v bun || echo "\$HOME/.bun/bin/bun")"
fi
exec "\$BUN_EXEC" "$CLI_DIR/src/index.ts" "\$@"
EOF
chmod +x "$CLI_BIN"
ln -sf "$CLI_BIN" "$CLI_ALIAS"

echo ""
echo "Cliente CLI do Novidia instalado com sucesso!"
echo "  Comando  : $CLI_BIN (alias: $CLI_ALIAS)"
echo "  CLI dir  : $CLI_DIR"
if [[ $SKIP_BACKEND -eq 0 ]]; then
  echo "  Backend  : $BACKEND_DIR ($BACKEND_WRAPPER)"
fi
case ":$PATH:" in
  *":$BIN_DIR:"*) ;;
  *)
    echo ""
    echo "Aviso: '$BIN_DIR' não está no seu PATH. Adicione 'export PATH=\"$BIN_DIR:\$PATH\"' ao seu shell."
    ;;
esac

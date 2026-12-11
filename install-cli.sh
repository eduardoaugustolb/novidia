#!/usr/bin/env bash
set -euo pipefail

DEFAULT_REPO="eduardoaugustolb/novidia"
REPO="${NOVIDIA_GITHUB_REPO:-$DEFAULT_REPO}"
TAG=""
BRANCH="${NOVIDIA_BRANCH:-main}"
BRANCH_SET=0
FROM_REPO=""
SKIP_BACKEND=0
SKIP_CHROMIUM=0
SKIP_CHECKSUM=0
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
O padrão é o backend e a CLI em Rust: quando disponível, baixa os assets da
release mais recente (novidia-backend-<tag>-x86_64.tar.gz e
novidia-cli-<tag>-x86_64.tar.gz); com --branch/--from-repo compila a fonte
com cargo. Antes de instalar a CLI, verifica se o backend local compartilhado
(~/.local/share/novidia/backend) já está instalado; caso não esteja, baixa e
configura o backend automaticamente.

Também pode ser executado diretamente via curl:
  curl -fsSL https://raw.githubusercontent.com/eduardoaugustolb/novidia/main/install-cli.sh | bash

Opções:
  --repo <owner/repo>     Repositório GitHub (padrão: eduardoaugustolb/novidia)
  --tag <tag>             Tag específica da release (padrão: release mais recente)
  --branch <branch>       Branch usada ao compilar a fonte (padrão: main; implica build)
  --bin-dir <dir>         Pasta dos comandos instalados (padrão: ~/.local/bin)
  --backend-dir <dir>     Pasta do backend compartilhado (padrão: ~/.local/share/novidia/backend)
  --cli-dir <dir>         Pasta dos arquivos da CLI (padrão: ~/.local/share/novidia/cli)
  --from-repo <dir>       Instala a partir de um repositório local (build com cargo)
  --update-backend        Força reinstalação/atualização do backend compartilhado
  --skip-backend          Não verifica nem baixa o backend compartilhado
  --skip-chromium         Não baixa o Chromium do Playwright ao instalar o backend
  --skip-checksum         Pula a verificação SHA-256 dos assets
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
      BRANCH_SET=1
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
    --skip-checksum)
      SKIP_CHECKSUM=1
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

find_cargo() {
  if [[ -n "${CARGO_BIN:-}" && -x "${CARGO_BIN}" ]]; then
    printf '%s\n' "$CARGO_BIN"
    return 0
  fi
  if command -v cargo >/dev/null 2>&1; then
    command -v cargo
    return 0
  fi
  if [[ -x "$HOME/.cargo/bin/cargo" ]]; then
    printf '%s\n' "$HOME/.cargo/bin/cargo"
    return 0
  fi
  return 1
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

# Modo de instalação: "asset" (release) ou "source" (build com cargo).
INSTALL_MODE="asset"
if [[ -n "$FROM_REPO" || $BRANCH_SET -eq 1 ]]; then
  INSTALL_MODE="source"
fi

# Stage no mesmo filesystem do destino: o .playground preservado
# entra por rename, sem copiar GBs de perfis do Chromium.
mkdir -p "$(dirname "$BACKEND_DIR")"
TMP_DIR="$(mktemp -d "$(dirname "$BACKEND_DIR")/.novidia-install.XXXXXX")"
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
    [[ -d "$FROM_REPO" && -f "$FROM_REPO/backend/Cargo.toml" ]] || {
      echo "Repositório local inválido em --from-repo: $FROM_REPO" >&2
      exit 1
    }
    echo "Usando repositório local: $FROM_REPO"
    mkdir -p "$SRC_TREE"
    tar --exclude='.git' --exclude='node_modules' --exclude='.playground' --exclude='*/target' -C "$FROM_REPO" -cf - . | tar -C "$SRC_TREE" -xf -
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

RESOLVED_TAG=""
resolve_release_tag() {
  if [[ -n "$RESOLVED_TAG" ]]; then
    printf '%s\n' "$RESOLVED_TAG"
    return 0
  fi
  if [[ -n "$TAG" ]]; then
    RESOLVED_TAG="$TAG"
    printf '%s\n' "$RESOLVED_TAG"
    return 0
  fi
  local api="https://api.github.com/repos/$REPO/releases/latest"
  local json=""
  if command -v curl >/dev/null 2>&1; then
    json="$(curl -fsSL --max-time 15 "$api" 2>/dev/null || true)"
  elif command -v wget >/dev/null 2>&1; then
    json="$(wget -qO- --timeout=15 "$api" 2>/dev/null || true)"
  fi
  local tag
  tag="$(printf '%s\n' "$json" | sed -n 's/.*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -n 1)"
  if [[ -z "$tag" ]]; then
    return 1
  fi
  RESOLVED_TAG="$tag"
  printf '%s\n' "$tag"
}

backend_asset_name() {
  printf 'novidia-backend-%s-x86_64.tar.gz\n' "$1"
}

cli_asset_name() {
  printf 'novidia-cli-%s-x86_64.tar.gz\n' "$1"
}

# Baixa um asset da release e verifica o SHA-256 (salvo --skip-checksum).
download_release_asset() {
  local tag="$1"
  local name="$2"
  local dest="$3"
  local url="https://github.com/$REPO/releases/download/$tag/$name"
  echo "Baixando $name de $url..."
  download_file "$url" "$dest"
  if [[ $SKIP_CHECKSUM -eq 0 ]]; then
    local sha_file="$dest.sha256"
    download_file "$url.sha256" "$sha_file"
    local expected actual
    expected="$(awk '{print $1}' "$sha_file" | head -n 1)"
    actual="$(sha256sum "$dest" | awk '{print $1}')"
    if [[ -z "$expected" || "$expected" != "$actual" ]]; then
      echo "Falha na verificação SHA-256 de $name! Esperado: $expected, obtido: $actual" >&2
      exit 1
    fi
    rm -f "$sha_file"
  fi
}

backend_is_installed() {
  [[ -x "$BACKEND_DIR/bin/novidia-backend" && -f "$BACKEND_DIR/dashboard/dist/index.html" ]]
}

backend_revision_file() {
  printf '%s/.novidia-source\n' "$BACKEND_DIR"
}

# Identifica a revisão que seria instalada sem baixar o código inteiro.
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
  if [[ "$INSTALL_MODE" == "asset" ]]; then
    local tag
    if tag="$(resolve_release_tag 2>/dev/null)"; then
      printf 'tag:%s\n' "$tag"
      return 0
    fi
    printf 'unknown\n'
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
cd "$BACKEND_DIR"
if [[ \$# -eq 0 ]]; then
  exec "$BACKEND_DIR/bin/novidia-backend" serve --all-accounts
fi
exec "$BACKEND_DIR/bin/novidia-backend" "\$@"
EOF
  chmod +x "$BACKEND_WRAPPER"
}

swap_backend_stage() {
  local stage_dir="$1"
  local desired_revision="$2"
  [[ -n "$stage_dir" && -x "$stage_dir/bin/novidia-backend" ]] || {
    echo "Stage do backend inválido ($stage_dir); instalação abortada sem tocar em $BACKEND_DIR." >&2
    exit 1
  }
  mkdir -p "$(dirname "$BACKEND_DIR")"
  if [[ -d "$BACKEND_DIR/.playground" && ! -d "$stage_dir/.playground" ]]; then
    mv "$BACKEND_DIR/.playground" "$stage_dir/.playground"
  fi
  rm -rf "$BACKEND_DIR"
  mv "$stage_dir" "$BACKEND_DIR"
  printf '%s\n' "$desired_revision" > "$(backend_revision_file)"
  write_backend_wrapper
}

ensure_chromium() {
  if [[ $SKIP_CHROMIUM -eq 1 ]]; then
    return 0
  fi
  if [[ -n "${CHROMIUM_PATH:-}" ]] && [[ -x "${CHROMIUM_PATH}" ]]; then
    return 0
  fi
  if command -v chromium >/dev/null 2>&1 || command -v chromium-browser >/dev/null 2>&1 || command -v google-chrome >/dev/null 2>&1; then
    return 0
  fi
  if [[ -d "$HOME/.cache/ms-playwright" ]]; then
    return 0
  fi
  local bun_bin=""
  if bun_bin="$(find_bun)"; then
    echo "Chromium não encontrado no PATH; baixando via Playwright (cache do usuário)..."
    (cd "$TMP_DIR" && "$bun_bin" x --bun playwright install chromium) || \
      echo "Aviso: não foi possível baixar o Chromium do Playwright. Instale o Chromium do sistema ou defina CHROMIUM_PATH." >&2
  else
    echo "Aviso: Chromium não encontrado no PATH e Bun indisponível para o Playwright. Instale o Chromium do sistema ou defina CHROMIUM_PATH." >&2
  fi
}

CARGO_TARGET_DIR_CACHE=""
cargo_release_binary() {
  # $1 = manifesto, $2 = nome do binário de saída em target/release.
  # Imprime o caminho absoluto do binário compilado.
  local manifest="$1"
  local name="$2"
  local cargo_bin
  cargo_bin="$(find_cargo)" || {
    echo "Cargo não encontrado. Instale o Rust: https://rustup.rs" >&2
    exit 1
  }
  if [[ -z "$CARGO_TARGET_DIR_CACHE" ]]; then
    CARGO_TARGET_DIR_CACHE="$TMP_DIR/cargo-target"
  fi
  echo "Compilando $name (release) com cargo..." >&2
  CARGO_TARGET_DIR="$CARGO_TARGET_DIR_CACHE" "$cargo_bin" build --release --manifest-path "$manifest" --quiet
  printf '%s/release/%s\n' "$CARGO_TARGET_DIR_CACHE" "$name"
}

build_dashboard_into() {
  # $1 = árvore-fonte, $2 = stage do backend. Best-effort: sem Bun ou sem
  # fonte, reaproveita dashboard/dist existente na fonte.
  local src="$1"
  local stage="$2"
  local bun_bin=""
  if bun_bin="$(find_bun)" && [[ -f "$src/package.json" && -d "$src/dashboard" ]]; then
    echo "Compilando painel web do backend..."
    local dash_stage="$TMP_DIR/dashboard-build"
    mkdir -p "$dash_stage"
    cp "$src/package.json" "$dash_stage/package.json"
    if [[ -f "$src/bun.lock" ]]; then
      cp "$src/bun.lock" "$dash_stage/bun.lock"
    fi
    cp -R "$src/dashboard" "$dash_stage/dashboard"
    if [[ -f "$dash_stage/bun.lock" ]]; then
      (cd "$dash_stage" && "$bun_bin" install --frozen-lockfile)
    else
      (cd "$dash_stage" && "$bun_bin" install)
    fi
    (cd "$dash_stage" && "$bun_bin" run dashboard:build)
    mkdir -p "$stage/dashboard"
    cp -R "$dash_stage/dashboard/dist" "$stage/dashboard/dist"
    return 0
  fi
  if [[ -f "$src/dashboard/dist/index.html" ]]; then
    mkdir -p "$stage/dashboard"
    cp -R "$src/dashboard/dist" "$stage/dashboard/dist"
    return 0
  fi
  echo "Aviso: painel web não compilado (Bun ou fonte ausentes); o backend servirá apenas a API." >&2
}

BACKEND_STAGE_DIR=""
build_backend_from_source() {
  local stage_dir="$TMP_DIR/backend-stage"
  mkdir -p "$stage_dir/bin"
  local backend_bin
  backend_bin="$(cargo_release_binary "$SRC_TREE/backend/Cargo.toml" novidia-backend)"
  cp "$backend_bin" "$stage_dir/bin/novidia-backend"
  chmod +x "$stage_dir/bin/novidia-backend"
  build_dashboard_into "$SRC_TREE" "$stage_dir"
  if [[ -d "$SRC_TREE/brand" ]]; then
    cp -R "$SRC_TREE/brand" "$stage_dir/brand"
  fi
  if [[ -f "$SRC_TREE/package.json" ]]; then
    local ver
    ver="$(sed -n 's/.*"version"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' "$SRC_TREE/package.json" | head -n 1)"
    if [[ -n "$ver" ]]; then
      printf '{"version":"%s"}\n' "$ver" > "$stage_dir/version.json"
    fi
  fi
  BACKEND_STAGE_DIR="$stage_dir"
}

ensure_backend() {
  if [[ $SKIP_BACKEND -eq 1 ]]; then
    echo "Verificação do backend ignorada (--skip-backend)."
    return 0
  fi

  if [[ $UPDATE_BACKEND -eq 0 ]] && backend_is_current; then
    echo "Backend compartilhado já atualizado em $BACKEND_DIR (reutilizando)."
    write_backend_wrapper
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

  local stage_dir=""
  if [[ "$INSTALL_MODE" == "asset" ]]; then
    local tag=""
    if tag="$(resolve_release_tag 2>/dev/null)"; then
      desired_revision="tag:$tag"
      local asset="$TMP_DIR/$(backend_asset_name "$tag")"
      download_release_asset "$tag" "$(backend_asset_name "$tag")" "$asset"
      stage_dir="$TMP_DIR/backend-stage"
      mkdir -p "$stage_dir"
      tar -xzf "$asset" -C "$stage_dir"
      # tolera um diretório de topo único dentro do tarball
      if [[ ! -x "$stage_dir/bin/novidia-backend" ]]; then
        local inner
        inner="$(find "$stage_dir" -maxdepth 2 -path '*/bin/novidia-backend' -type f | head -n 1 || true)"
        if [[ -n "$inner" ]]; then
          local inner_root
          inner_root="$(dirname "$(dirname "$inner")")"
          local moved="$TMP_DIR/backend-stage-inner"
          mv "$inner_root" "$moved"
          rm -rf "$stage_dir"
          mv "$moved" "$stage_dir"
        fi
      fi
      [[ -x "$stage_dir/bin/novidia-backend" ]] || {
        echo "Asset do backend inválido: bin/novidia-backend ausente." >&2
        exit 1
      }
    else
      echo "Não foi possível determinar a release mais recente; compilando a fonte (branch $BRANCH) com cargo..."
      INSTALL_MODE="source"
    fi
  fi

  if [[ "$INSTALL_MODE" == "source" ]]; then
    ensure_repo_tree
    [[ -f "$SRC_TREE/backend/Cargo.toml" ]] || {
      echo "Arquivos do backend Rust ausentes na fonte." >&2
      exit 1
    }
    build_backend_from_source
    stage_dir="$BACKEND_STAGE_DIR"
    if [[ -z "$desired_revision" || "$desired_revision" == "unknown" ]]; then
      desired_revision="source:$BRANCH"
    fi
  fi

  ensure_chromium
  swap_backend_stage "$stage_dir" "$desired_revision"
  echo "Backend instalado em $BACKEND_DIR (comando: $BACKEND_WRAPPER)."
}

ensure_backend

CLI_STAGE="$TMP_DIR/cli-stage"
mkdir -p "$CLI_STAGE/bin"

if [[ "$INSTALL_MODE" == "asset" && $SKIP_BACKEND -eq 0 ]]; then
  # Reaproveita a tag já resolvida para o backend.
  tag="$(resolve_release_tag 2>/dev/null || true)"
  if [[ -n "${tag:-}" ]]; then
    asset="$TMP_DIR/$(cli_asset_name "$tag")"
    download_release_asset "$tag" "$(cli_asset_name "$tag")" "$asset"
    mkdir -p "$CLI_STAGE/extract"
    tar -xzf "$asset" -C "$CLI_STAGE/extract"
    cli_bin_path="$(find "$CLI_STAGE/extract" -path '*/bin/novidia' -type f | head -n 1 || true)"
    [[ -n "$cli_bin_path" ]] || {
      echo "Asset da CLI inválido: bin/novidia ausente." >&2
      exit 1
    }
    cp "$cli_bin_path" "$CLI_STAGE/bin/novidia"
    chmod +x "$CLI_STAGE/bin/novidia"
  else
    INSTALL_MODE="source"
  fi
fi

if [[ "$INSTALL_MODE" == "source" || $SKIP_BACKEND -eq 1 ]]; then
  ensure_repo_tree
  [[ -f "$SRC_TREE/tui/Cargo.toml" ]] || {
    echo "Arquivos da CLI Rust ausentes na fonte." >&2
    exit 1
  }
  cli_bin_built="$(cargo_release_binary "$SRC_TREE/tui/Cargo.toml" novidia-tui)"
  cp "$cli_bin_built" "$CLI_STAGE/bin/novidia"
  chmod +x "$CLI_STAGE/bin/novidia"
  if [[ -d "$SRC_TREE/brand" ]]; then
    cp -R "$SRC_TREE/brand" "$CLI_STAGE/brand"
  fi
  if [[ -f "$SRC_TREE/package.json" ]]; then
    ver="$(sed -n 's/.*"version"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' "$SRC_TREE/package.json" | head -n 1)"
    if [[ -n "$ver" ]]; then
      printf '{"version":"%s"}\n' "$ver" > "$CLI_STAGE/version.json"
    fi
  fi
fi

echo "Instalando cliente CLI em $CLI_DIR..."
mkdir -p "$(dirname "$CLI_DIR")"
rm -rf "$CLI_DIR"
mv "$CLI_STAGE" "$CLI_DIR"

mkdir -p "$BIN_DIR"
cat <<EOF > "$CLI_BIN"
#!/usr/bin/env bash
set -euo pipefail
export NOVIDIA_BACKEND_DIR="\${NOVIDIA_BACKEND_DIR:-$BACKEND_DIR}"
export NOVIDIA_CLI_DIR="\${NOVIDIA_CLI_DIR:-$CLI_DIR}"
exec "$CLI_DIR/bin/novidia" "\$@"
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

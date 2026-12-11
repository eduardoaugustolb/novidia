#!/usr/bin/env bash
set -euo pipefail

DEFAULT_REPO="eduardoaugustolb/novidia"
REPO="${NOVIDIA_GITHUB_REPO:-$DEFAULT_REPO}"
ASSET_NAME="novidia-app-x86_64.AppImage"
TAG=""
BRANCH="${NOVIDIA_BRANCH:-main}"
FROM_FILE=""
FROM_REPO=""
SKIP_CHECKSUM=0
SKIP_BACKEND=0
SKIP_CHROMIUM=0
UPDATE_BACKEND=0
UNINSTALL=0
UNINSTALL_ALL=0

BIN_DIR="${XDG_BIN_HOME:-$HOME/.local/bin}"
DATA_DIR="${XDG_DATA_HOME:-$HOME/.local/share}"
BACKEND_DIR="${NOVIDIA_BACKEND_DIR:-$DATA_DIR/novidia/backend}"

usage() {
  cat <<'EOF'
Uso: ./install-desktop.sh [opções]

Instala o cliente Desktop nativo (AppImage) do Novidia. Antes de instalar,
verifica se o backend local compartilhado (~/.local/share/novidia/backend) já
está instalado; caso não esteja, baixa e configura o backend automaticamente.

Também pode ser executado diretamente via curl:
  curl -fsSL https://raw.githubusercontent.com/eduardoaugustolb/novidia/main/install-desktop.sh | bash

Opções:
  --repo <owner/repo>     Repositório GitHub (padrão: eduardoaugustolb/novidia)
  --tag <tag>             Tag específica da release/código (padrão: latest/main)
  --branch <branch>       Branch usada ao baixar o código do backend (padrão: main)
  --bin-dir <dir>         Pasta de instalação dos executáveis (padrão: ~/.local/bin)
  --backend-dir <dir>     Pasta do backend compartilhado (padrão: ~/.local/share/novidia/backend)
  --from-file <path>      Instala o AppImage a partir de um arquivo local
  --from-repo <dir>       Usa um repositório local como fonte do backend em vez de baixar
  --update-backend        Força reinstalação/atualização do backend compartilhado
  --skip-backend          Não verifica nem baixa o backend compartilhado
  --skip-chromium         Não executa 'playwright install chromium' ao instalar o backend
  --skip-checksum         Pula a verificação SHA-256 do AppImage
  --uninstall             Remove apenas o cliente Desktop (preserva o backend compartilhado)
  --uninstall-all         Remove o cliente Desktop e o backend compartilhado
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
    --from-file)
      [[ $# -ge 2 ]] || { echo "Falta valor para --from-file" >&2; exit 2; }
      FROM_FILE="$2"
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

APPIMAGE_DEST="$BIN_DIR/novidia-app.AppImage"
SYMLINK_DEST="$BIN_DIR/novidia-app"
BACKEND_WRAPPER="$BIN_DIR/novidia-backend"
APPLICATIONS_DIR="$DATA_DIR/applications"
DESKTOP_DEST="$APPLICATIONS_DIR/novidia.desktop"
ICON_DIR="$DATA_DIR/icons/hicolor/512x512/apps"
ICON_DEST="$ICON_DIR/novidia.png"

if [[ $UNINSTALL -eq 1 ]]; then
  echo "Removendo cliente Desktop do Novidia..."
  rm -f "$APPIMAGE_DEST" "$SYMLINK_DEST" "$DESKTOP_DEST" "$ICON_DEST"
  if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$APPLICATIONS_DIR" >/dev/null 2>&1 || true
  fi
  if [[ $UNINSTALL_ALL -eq 1 ]]; then
    echo "Removendo backend compartilhado em $BACKEND_DIR..."
    rm -rf "$BACKEND_DIR" "$BACKEND_WRAPPER"
  fi
  echo "Desinstalação concluída."
  exit 0
fi

ARCH="$(uname -m)"
if [[ "$ARCH" != "x86_64" ]]; then
  echo "Arquitetura não suportada para o AppImage pré-compilado: $ARCH (esperado: x86_64)." >&2
  exit 1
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
  local bun_bin="$1"
  mkdir -p "$BIN_DIR"
  cat <<EOF > "$BACKEND_WRAPPER"
#!/usr/bin/env bash
set -euo pipefail
export NOVIDIA_BACKEND_DIR="$BACKEND_DIR"
BUN_EXEC="\${BUN_BIN:-$bun_bin}"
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

TMP_DIR="$(mktemp -d)"
cleanup() {
  rm -rf "$TMP_DIR"
}
trap cleanup EXIT

fetch_repo_tree() {
  local out_dir="$1"
  if [[ -n "$FROM_REPO" ]]; then
  if [[ ! -d "$FROM_REPO" || ( ! -f "$FROM_REPO/backend/cli.ts" && ! -f "$FROM_REPO/src/cli.ts" ) ]]; then
      echo "Repositório local inválido em --from-repo: $FROM_REPO" >&2
      exit 1
  fi
    echo "Usando repositório local: $FROM_REPO"
    mkdir -p "$out_dir"
    tar --exclude='.git' --exclude='node_modules' --exclude='.playground' --exclude='desktop/target*' -C "$FROM_REPO" -cf - . | tar -C "$out_dir" -xf -
    return 0
  fi

  local archive_url
  if [[ -n "$TAG" ]]; then
    archive_url="https://github.com/$REPO/archive/refs/tags/$TAG.tar.gz"
  else
    archive_url="https://github.com/$REPO/archive/refs/heads/$BRANCH.tar.gz"
  fi
  local archive_file="$TMP_DIR/novidia-src.tar.gz"
  echo "Baixando código-fonte do backend de $archive_url..."
  download_file "$archive_url" "$archive_file"
  mkdir -p "$out_dir"
  tar -xzf "$archive_file" -C "$out_dir" --strip-components=1
}

ensure_backend() {
  if [[ $SKIP_BACKEND -eq 1 ]]; then
    echo "Verificação do backend ignorada (--skip-backend)."
    return 0
  fi

  local bun_bin=""
  if ! bun_bin="$(find_bun)"; then
    echo "Bun não encontrado. Instale o Bun primeiro: curl -fsSL https://bun.sh/install | bash" >&2
    exit 1
  fi

  if [[ $UPDATE_BACKEND -eq 0 ]] && backend_is_current; then
    echo "Backend compartilhado já atualizado em $BACKEND_DIR (reutilizando)."
    if [[ ! -x "$BACKEND_WRAPPER" ]]; then
      write_backend_wrapper "$bun_bin"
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

  local src_tree="$TMP_DIR/repo"
  fetch_repo_tree "$src_tree"

  local stage_dir="$TMP_DIR/backend-stage"
  mkdir -p "$stage_dir"
  cp "$src_tree/package.json" "$stage_dir/package.json"
  if [[ -f "$src_tree/bun.lock" ]]; then
    cp "$src_tree/bun.lock" "$stage_dir/bun.lock"
  fi
  # Novo layout: backend/ + tui/; legado: src/.
  local backend_src
  if [[ -f "$src_tree/backend/cli.ts" ]]; then
    backend_src="backend"
  elif [[ -f "$src_tree/src/cli.ts" ]]; then
    backend_src="src"
  else
    echo "Arquivos do backend ausentes na fonte baixada." >&2
    exit 1
  fi
  cp -R "$src_tree/$backend_src" "$stage_dir/$backend_src"
  if [[ -d "$src_tree/tui" ]]; then
    cp -R "$src_tree/tui" "$stage_dir/tui"
  fi
  if [[ -d "$src_tree/dashboard" ]]; then
    cp -R "$src_tree/dashboard" "$stage_dir/dashboard"
  fi
  if [[ -d "$src_tree/brand" ]]; then
    cp -R "$src_tree/brand" "$stage_dir/brand"
  fi

  echo "Instalando dependências do backend com Bun..."
  if [[ -f "$stage_dir/bun.lock" ]]; then
    (cd "$stage_dir" && "$bun_bin" install --frozen-lockfile)
  else
    (cd "$stage_dir" && "$bun_bin" install)
  fi

  if [[ -d "$stage_dir/dashboard" ]]; then
    echo "Compilando painel web do backend..."
    (cd "$stage_dir" && "$bun_bin" run dashboard:build)
  fi

  if [[ $SKIP_CHROMIUM -eq 0 && -z "${CHROMIUM_PATH:-}" ]]; then
    echo "Garantindo Chromium do Playwright..."
    (cd "$stage_dir" && "$bun_bin" x --bun playwright install chromium)
  fi

  mkdir -p "$(dirname "$BACKEND_DIR")"
  if [[ -d "$BACKEND_DIR/.playground" && ! -d "$stage_dir/.playground" ]]; then
    mv "$BACKEND_DIR/.playground" "$stage_dir/.playground"
  fi
  rm -rf "$BACKEND_DIR"
  mv "$stage_dir" "$BACKEND_DIR"
  printf '%s\n' "$desired_revision" > "$(backend_revision_file)"
  write_backend_wrapper "$bun_bin"
  echo "Backend instalado em $BACKEND_DIR (comando: $BACKEND_WRAPPER)."
}

ensure_backend

TMP_APPIMAGE="$TMP_DIR/$ASSET_NAME"
TMP_SHA="$TMP_DIR/$ASSET_NAME.sha256"

if [[ -n "$FROM_FILE" ]]; then
  [[ -f "$FROM_FILE" ]] || { echo "Arquivo não encontrado: $FROM_FILE" >&2; exit 1; }
  echo "Usando AppImage local: $FROM_FILE"
  cp "$FROM_FILE" "$TMP_APPIMAGE"
  if [[ -f "${FROM_FILE}.sha256" && $SKIP_CHECKSUM -eq 0 ]]; then
    cp "${FROM_FILE}.sha256" "$TMP_SHA"
  else
    SKIP_CHECKSUM=1
  fi
else
  if [[ -n "$TAG" ]]; then
    BASE_URL="https://github.com/$REPO/releases/download/$TAG"
  else
    BASE_URL="https://github.com/$REPO/releases/latest/download"
  fi
  echo "Baixando $ASSET_NAME de $BASE_URL..."
  download_file "$BASE_URL/$ASSET_NAME" "$TMP_APPIMAGE"
  if [[ $SKIP_CHECKSUM -eq 0 ]]; then
    echo "Baixando checksum SHA-256..."
    download_file "$BASE_URL/$ASSET_NAME.sha256" "$TMP_SHA"
  fi
fi

if [[ $SKIP_CHECKSUM -eq 0 ]]; then
  echo "Verificando integridade (SHA-256)..."
  EXPECTED_SHA="$(awk '{print $1}' "$TMP_SHA" | head -n 1)"
  ACTUAL_SHA="$(sha256sum "$TMP_APPIMAGE" | awk '{print $1}')"
  if [[ -z "$EXPECTED_SHA" || "$EXPECTED_SHA" != "$ACTUAL_SHA" ]]; then
    echo "Falha na verificação SHA-256! Esperado: $EXPECTED_SHA, obtido: $ACTUAL_SHA" >&2
    exit 1
  fi
fi

mkdir -p "$BIN_DIR" "$APPLICATIONS_DIR" "$ICON_DIR"

echo "Instalando AppImage em $APPIMAGE_DEST..."
mv "$TMP_APPIMAGE" "$APPIMAGE_DEST"
chmod +x "$APPIMAGE_DEST"
ln -sf "$APPIMAGE_DEST" "$SYMLINK_DEST"

echo "Instalando ícone em $ICON_DEST..."
SCRIPT_DIR=""
if [[ -n "${BASH_SOURCE[0]:-}" && -f "${BASH_SOURCE[0]}" ]]; then
  SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
fi

if (cd "$TMP_DIR" && "$APPIMAGE_DEST" --appimage-extract novidia.png >/dev/null 2>&1) && [[ -f "$TMP_DIR/squashfs-root/novidia.png" ]]; then
  cp "$TMP_DIR/squashfs-root/novidia.png" "$ICON_DEST"
elif [[ -n "$SCRIPT_DIR" && -f "$SCRIPT_DIR/brand/icon-512.png" ]]; then
  cp "$SCRIPT_DIR/brand/icon-512.png" "$ICON_DEST"
elif [[ -f "$BACKEND_DIR/brand/icon-512.png" ]]; then
  cp "$BACKEND_DIR/brand/icon-512.png" "$ICON_DEST"
else
  ICON_URL="https://raw.githubusercontent.com/$REPO/$BRANCH/brand/icon-512.png"
  download_file "$ICON_URL" "$ICON_DEST" || true
fi

echo "Criando entrada .desktop em $DESKTOP_DEST..."
cat <<EOF > "$DESKTOP_DEST"
[Desktop Entry]
Type=Application
Name=Novidia
Comment=Aplicativo desktop nativo do Novidia
Exec=env NOVIDIA_BACKEND_DIR=$BACKEND_DIR $APPIMAGE_DEST %U
Icon=$ICON_DEST
Categories=Development;Utility;
StartupWMClass=novidia
Terminal=false
EOF
chmod 644 "$DESKTOP_DEST"

if command -v desktop-file-validate >/dev/null 2>&1; then
  desktop-file-validate "$DESKTOP_DEST" || true
fi
if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database "$APPLICATIONS_DIR" >/dev/null 2>&1 || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
  gtk-update-icon-cache -f -t "$DATA_DIR/icons/hicolor" >/dev/null 2>&1 || true
fi

echo ""
echo "Cliente Desktop do Novidia instalado com sucesso!"
echo "  AppImage : $APPIMAGE_DEST"
echo "  Atalho   : $DESKTOP_DEST"
echo "  Ícone    : $ICON_DEST"
if [[ $SKIP_BACKEND -eq 0 ]]; then
  echo "  Backend  : $BACKEND_DIR ($BACKEND_WRAPPER)"
fi
case ":$PATH:" in
  *":$BIN_DIR:"*) ;;
  *)
    echo ""
    echo "Aviso: '$BIN_DIR' não está no seu PATH. Adicione-o ao seu shell ou abra pelo menu de aplicativos."
    ;;
esac

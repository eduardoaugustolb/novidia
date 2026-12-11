#!/usr/bin/env bash
set -euo pipefail

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
DESKTOP_DIR="$REPO_DIR/desktop"

UI_ONLY=0
NO_BUILD=0
PROXY_PORT="${PLAYGROUND_PORT:-8788}"
PROXY_URL="${PROXY_URL:-http://127.0.0.1:$PROXY_PORT}"
DEFAULT_MODEL="${NOVIDIA_MODEL:-moonshotai/kimi-k3.1-pro}"
NOVIDIA_HOME="${NOVIDIA_HOME:-${XDG_STATE_HOME:-$HOME/.local/state}/novidia}"

usage() {
  cat <<'EOF'
Uso: ./run-app.sh [opções]

Compila (se necessário), inicia o proxy NVIDIA caso não esteja em execução e
abre a interface nativa gpUI (novidia-app), que inicia e supervisiona
automaticamente o host local do harness em modo `--internal-host`.

Opções:
  --ui-only          Abre apenas o app gpUI sem iniciar o proxy NVIDIA
  --no-build         Pula o `cargo build` quando o binário já existe
  --model <modelo>   Modelo padrão repassado ao host gerenciado (NOVIDIA_MODEL)
  -h, --help         Exibe esta ajuda
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --ui-only)
      UI_ONLY=1
      shift
      ;;
    --no-build)
      NO_BUILD=1
      shift
      ;;
    --model)
      [[ $# -ge 2 ]] || { echo "Falta valor para --model" >&2; exit 2; }
      DEFAULT_MODEL="$2"
      shift 2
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

STARTED_PIDS=()

cleanup() {
  for pid in "${STARTED_PIDS[@]:-}"; do
    if [[ -n "$pid" ]] && kill -0 "$pid" 2>/dev/null; then
      kill "$pid" 2>/dev/null || true
      wait "$pid" 2>/dev/null || true
    fi
  done
}
trap cleanup EXIT INT TERM

http_ok() {
  local url="$1"
  if command -v curl >/dev/null 2>&1; then
    curl -fsS --max-time 1 "$url" >/dev/null 2>&1
    return $?
  elif command -v python3 >/dev/null 2>&1; then
    python3 -c "import urllib.request, sys; urllib.request.urlopen(sys.argv[1], timeout=1)" "$url" >/dev/null 2>&1
    return $?
  fi
  return 1
}

wait_for_http() {
  local url="$1"
  local label="$2"
  local attempts=0
  while [[ $attempts -lt 50 ]]; do
    if http_ok "$url"; then
      return 0
    fi
    sleep 0.2
    attempts=$((attempts + 1))
  done
  echo "Aviso: $label ainda não respondeu em $url (continuando mesmo assim)." >&2
  return 1
}

APP_BIN="$DESKTOP_DIR/target/debug/novidia-app"

if [[ $NO_BUILD -eq 0 ]] || [[ ! -x "$APP_BIN" ]]; then
  echo "Compilando novidia-app..."
  cargo build --manifest-path "$DESKTOP_DIR/Cargo.toml" -p novidia-app --bin novidia-app
fi

mkdir -p "$NOVIDIA_HOME"

if [[ $UI_ONLY -eq 0 ]]; then
  if ! http_ok "$PROXY_URL/v1/models"; then
    BACKEND_BIN="$REPO_DIR/backend-rust/target/debug/novidia-backend-rust"
    if [[ ! -x "$BACKEND_BIN" ]]; then
      BACKEND_BIN=""
      if command -v cargo >/dev/null 2>&1; then
        echo "Compilando backend Rust (debug)..."
        if cargo build --manifest-path "$REPO_DIR/backend-rust/Cargo.toml" >/dev/null 2>&1; then
          BACKEND_BIN="$REPO_DIR/backend-rust/target/debug/novidia-backend-rust"
        fi
      fi
    fi
    if [[ -x "$BACKEND_BIN" ]]; then
      echo "Iniciando proxy NVIDIA em $PROXY_URL (log: $NOVIDIA_HOME/proxy.log)..."
      (
        cd "$REPO_DIR"
        PLAYGROUND_PORT="$PROXY_PORT" "$BACKEND_BIN" serve
      ) >"$NOVIDIA_HOME/proxy.log" 2>&1 &
      STARTED_PIDS+=($!)
      wait_for_http "$PROXY_URL/v1/models" "proxy NVIDIA" || true
    else
      echo "Aviso: binário do backend Rust não encontrado e 'cargo' indisponível; pulando início automático do proxy." >&2
    fi
  else
    echo "Proxy NVIDIA já ativo em $PROXY_URL."
  fi
fi

if [[ -z "${XDG_RUNTIME_DIR:-}" ]]; then
  export XDG_RUNTIME_DIR="/run/user/$(id -u)"
fi

if [[ -z "${WAYLAND_DISPLAY:-}" ]] && [[ -d "$XDG_RUNTIME_DIR" ]]; then
  for sock in "$XDG_RUNTIME_DIR"/wayland-*; do
    if [[ -S "$sock" ]]; then
      export WAYLAND_DISPLAY="$(basename "$sock")"
      break
    fi
  done
fi

echo "Abrindo novidia-app (auto-start integrado do host local)..."
NOVIDIA_HOME="$NOVIDIA_HOME" NOVIDIA_MODEL="$DEFAULT_MODEL" PLAYGROUND_PORT="$PROXY_PORT" "$APP_BIN"

#!/usr/bin/env bash
set -euo pipefail

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
DESKTOP_DIR="$REPO_DIR/desktop"

UI_ONLY=0
NO_BUILD=0
HOST_PORT="${HOST_PORT:-8798}"
DEFAULT_MODEL="${NOVIDIA_MODEL:-moonshotai/kimi-k3.1-pro}"
PROXY_PORT="${PLAYGROUND_PORT:-8788}"
PROXY_URL="${PROXY_URL:-http://127.0.0.1:$PROXY_PORT}"
NOVIDIA_HOME="${NOVIDIA_HOME:-${XDG_STATE_HOME:-$HOME/.local/state}/novidia}"

usage() {
  cat <<'EOF'
Uso: ./run-app.sh [opções]

Compila (se necessário), inicia o proxy NVIDIA e o host local caso não estejam
em execução, e abre a interface nativa gpUI (novidia-app). Os processos iniciados
por este script são encerrados automaticamente ao fechar a janela.

Opções:
  --ui-only          Abre apenas o app gpUI sem iniciar proxy/host
  --no-build         Pula o `cargo build` quando os binários já existem
  --port <porta>     Porta do host local (padrão: 8798)
  --model <modelo>   Modelo padrão do host (padrão: moonshotai/kimi-k3.1-pro)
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
    --port)
      [[ $# -ge 2 ]] || { echo "Falta valor para --port" >&2; exit 2; }
      HOST_PORT="$2"
      shift 2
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
CLI_BIN="$DESKTOP_DIR/target/debug/novidia"

if [[ $NO_BUILD -eq 0 ]] || [[ ! -x "$APP_BIN" ]] || [[ $UI_ONLY -eq 0 && ! -x "$CLI_BIN" ]]; then
  echo "Compilando binários desktop..."
  if [[ $UI_ONLY -eq 1 ]]; then
    cargo build --manifest-path "$DESKTOP_DIR/Cargo.toml" -p novidia-app
  else
    cargo build --manifest-path "$DESKTOP_DIR/Cargo.toml" -p novidia-app -p novidia-cli --bin novidia-app --bin novidia
  fi
fi

mkdir -p "$NOVIDIA_HOME"

if [[ $UI_ONLY -eq 0 ]]; then
  if ! http_ok "$PROXY_URL/v1/models"; then
    if command -v bun >/dev/null 2>&1; then
      echo "Iniciando proxy NVIDIA em $PROXY_URL (log: $NOVIDIA_HOME/proxy.log)..."
      (
        cd "$REPO_DIR"
        PLAYGROUND_PORT="$PROXY_PORT" bun run playground serve
      ) >"$NOVIDIA_HOME/proxy.log" 2>&1 &
      STARTED_PIDS+=($!)
      wait_for_http "$PROXY_URL/v1/models" "proxy NVIDIA" || true
    else
      echo "Aviso: 'bun' não encontrado no PATH; pulando início automático do proxy." >&2
    fi
  else
    echo "Proxy NVIDIA já ativo em $PROXY_URL."
  fi

  HOST_URL="http://127.0.0.1:$HOST_PORT"
  if ! http_ok "$HOST_URL/health"; then
    echo "Iniciando host local em $HOST_URL (modelo: $DEFAULT_MODEL, log: $NOVIDIA_HOME/host.log)..."
    (
      cd "$REPO_DIR"
      NOVIDIA_HOME="$NOVIDIA_HOME" "$CLI_BIN" serve \
        --port "$HOST_PORT" \
        --model "$DEFAULT_MODEL" \
        --base-url "$PROXY_URL"
    ) >"$NOVIDIA_HOME/host.log" 2>&1 &
    STARTED_PIDS+=($!)
    wait_for_http "$HOST_URL/health" "host local" || true
  else
    echo "Host local já ativo em $HOST_URL."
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

echo "Abrindo novidia-app..."
NOVIDIA_HOME="$NOVIDIA_HOME" "$APP_BIN"

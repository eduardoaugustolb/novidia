#!/usr/bin/env bash
# Diff de paridade TS x Rust para a CLI (stdout, stderr e código de saída).
# Uso: a partir da raiz do repo:  backend-rust/scripts/parity-cli.sh [binario]
set -u
cd "$(dirname "$0")/../.." || exit 1
BIN="${1:-$PWD/backend-rust/target/debug/novidia-backend-rust}"
fail=0
for args in "" "--help" "-h" "help" "help serve" "serve --help" "ask --help" "login --help" \
  "logout --help" "rename --help" "restart --help" "models --help" "worker --help" "update --help" \
  "models" "models extra" "desconhecido" "serve --bogus" "ask --model" "ask --account" "ask" \
  "rename um" "rename a b c" "update --tag" "update --zzz" "serve --glm-min-output-tokens abc" \
  "serve --glm-min-output-tokens 0" "worker --model foo" "ask --model foo pergunta" "serve extra"; do
  bun backend/cli.ts $args > /tmp/ts.out 2> /tmp/ts.err; tsc=$?
  "$BIN" $args > /tmp/rs.out 2> /tmp/rs.err; rsc=$?
  if diff -q /tmp/ts.out /tmp/rs.out >/dev/null && diff -q /tmp/ts.err /tmp/rs.err >/dev/null && [ "$tsc" = "$rsc" ]; then
    echo "OK   [$args] exit=$tsc"
  else
    echo "DIFF [$args] ts=$tsc rs=$rsc"; fail=1
    diff /tmp/ts.out /tmp/rs.out | head -6
    diff /tmp/ts.err /tmp/rs.err | head -6
  fi
done
exit $fail

#!/usr/bin/env bash
# Smoke test du serveur fedivers, sans Docker : démarre le serveur, crée une identité,
# publie une note, lit l'outbox.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

PORT="${PORT:-18080}"
DATA="$(mktemp -d)"
KEY="$DATA/alice.key"
RELAY="http://127.0.0.1:$PORT"
ACTOR="$RELAY/users/alice"

export FEDIVERS_BASE_URL="$RELAY"
export FEDIVERS_DOMAIN="127.0.0.1:$PORT"
export FEDIVERS_BIND="127.0.0.1:$PORT"
export FEDIVERS_ALLOW_HTTP=1
export FEDIVERS_ALLOW_PRIVATE_NETWORK=1
export FEDIVERS_DATA_DIR="$DATA/server"

cleanup() {
  if [[ -n "${PID:-}" ]]; then
    kill "$PID" 2>/dev/null || true
    wait "$PID" 2>/dev/null || true
  fi
  rm -rf "$DATA"
}
trap cleanup EXIT

echo "→ démarrage du serveur sur $RELAY"
cargo run -q -p fedivers-server --bin fedivers &
PID=$!

for _ in $(seq 1 300); do
  if curl -fsS "$RELAY/health" >/dev/null 2>&1; then
    break
  fi
  sleep 0.2
done
curl -fsS "$RELAY/health" >/dev/null

CLI=(cargo run -q -p fedivers-server --bin fedivers --)

echo "→ génération de la clé"
"${CLI[@]}" keygen --out "$KEY" --force

echo "→ inscription"
"${CLI[@]}" register --relay "$RELAY" --username alice --key "$KEY"

echo "→ publication"
"${CLI[@]}" post --relay "$RELAY" --actor "$ACTOR" --key "$KEY" --content "Bonjour depuis fedivers"

echo "→ document d'acteur"
"${CLI[@]}" actor --relay "$RELAY" --username alice | head -40

echo "→ file inbox (doit être vide)"
"${CLI[@]}" inbox --relay "$RELAY" --actor "$ACTOR" --key "$KEY"

echo "→ health"
curl -fsS "$RELAY/health"
echo
echo "OK"

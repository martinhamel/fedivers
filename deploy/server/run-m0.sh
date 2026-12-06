#!/usr/bin/env bash
# Démarre (ou redémarre) le relais M0 en conteneur sur veloinfo.quebec.
# À exécuter en tant que fedora, membre du groupe docker.
set -euo pipefail

ENV_FILE="${ENV_FILE:-$HOME/fedivers/m0.env}"
IMAGE="${IMAGE:-fedivers-m0:latest}"
NAME="${NAME:-fedivers-m0}"
PORT="${PORT:-8443}"

if [[ ! -f "$ENV_FILE" ]]; then
  echo "fichier d'environnement absent : $ENV_FILE" >&2
  exit 1
fi

docker rm -f "$NAME" >/dev/null 2>&1 || true

docker run -d \
  --name "$NAME" \
  --restart unless-stopped \
  --read-only \
  --tmpfs /tmp \
  --security-opt no-new-privileges \
  --memory 256m \
  -v fedivers-m0-data:/data \
  -p "127.0.0.1:$PORT:$PORT" \
  --env-file "$ENV_FILE" \
  "$IMAGE"

echo "→ $NAME démarré sur 127.0.0.1:$PORT"
echo "→ logs : docker logs -f $NAME"

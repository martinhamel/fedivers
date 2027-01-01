#!/usr/bin/env bash
# Démarre (ou redémarre) le serveur fedivers en conteneur sur veloinfo.quebec.
# À exécuter en tant que fedora, membre du groupe docker.
set -euo pipefail

ENV_FILE="${ENV_FILE:-$HOME/fedivers/server.env}"
IMAGE="${IMAGE:-fedivers-server:latest}"
NAME="${NAME:-fedivers-server}"
PORT="${PORT:-8443}"
VOLUME="${VOLUME:-fedivers-data}"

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
  --memory 512m \
  -v "$VOLUME:/data" \
  -p "127.0.0.1:$PORT:$PORT" \
  --env-file "$ENV_FILE" \
  "$IMAGE"

echo "→ $NAME démarré sur 127.0.0.1:$PORT"
echo "→ logs : docker logs -f $NAME"

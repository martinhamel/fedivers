#!/usr/bin/env bash
# Démarre l'environnement Mastodon 4.7 + relais spike.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

if command -v docker >/dev/null 2>&1; then
  COMPOSE=(docker compose)
  export HOST_GATEWAY=host-gateway
elif command -v podman >/dev/null 2>&1; then
  COMPOSE=(podman compose)
  export HOST_GATEWAY=host.containers.internal
else
  echo "Docker ou Podman est requis." >&2
  exit 1
fi

COMPOSE_FILE="$ROOT/deploy/spike/docker-compose.yml"

"$ROOT/scripts/gen-dev-certs.sh"
"$ROOT/scripts/gen-mastodon-env.sh"

echo "→ téléchargement des images"
"${COMPOSE[@]}" -f "$COMPOSE_FILE" pull db redis web streaming sidekiq caddy

echo "→ base de données et Redis"
"${COMPOSE[@]}" -f "$COMPOSE_FILE" up -d db redis

for _ in $(seq 1 120); do
  if "${COMPOSE[@]}" -f "$COMPOSE_FILE" exec -T db pg_isready -U mastodon -d mastodon_production >/dev/null 2>&1 \
     && "${COMPOSE[@]}" -f "$COMPOSE_FILE" exec -T redis redis-cli ping >/dev/null 2>&1; then
    break
  fi
  sleep 1
done

echo "→ migrations Mastodon"
"${COMPOSE[@]}" -f "$COMPOSE_FILE" run --rm web bundle exec rails db:migrate

echo "→ démarrage de la pile"
"${COMPOSE[@]}" -f "$COMPOSE_FILE" up -d

echo "→ attente de Mastodon"
for _ in $(seq 1 120); do
  if curl -kfsS https://mastodon.test/health >/dev/null 2>&1; then
    break
  fi
  sleep 2
done

echo "→ création de bob@mastodon.test"
# Le mot de passe est généré aléatoirement et affiché ci-dessous.
"${COMPOSE[@]}" -f "$COMPOSE_FILE" run --rm web \
  bin/tootctl accounts create bob --email bob@mastodon.test --confirmed --role Owner || true

cat <<'EOF'

OK.

  Mastodon : https://mastodon.test  (bob@mastodon.test, mot de passe affiché ci-dessus)
  Relais   : https://relay.test

Pensez à ajouter « 127.0.0.1 mastodon.test relay.test » dans /etc/hosts.
Le certificat de dev est dans deploy/spike/certs/ca.pem.
EOF

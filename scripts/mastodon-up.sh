#!/usr/bin/env bash
# Démarre l'environnement de développement Mastodon 4.7 + serveur fedivers avec Compose.
# Podman est utilisé en priorité ; Docker Compose reste supporté.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

if command -v podman >/dev/null 2>&1 && podman compose version >/dev/null 2>&1; then
  COMPOSE=(podman compose)
elif command -v podman-compose >/dev/null 2>&1; then
  COMPOSE=(podman-compose)
elif command -v docker >/dev/null 2>&1; then
  COMPOSE=(docker compose)
else
  echo "Podman (recommandé) ou Docker est requis." >&2
  exit 1
fi

# Le 443 est géré par un ingress externe. Le compose n'expose que ce port
# interne, sur lequel l'ingress forwarde mastodon.test et relay.test.
export INTERNAL_HTTPS_PORT="${INTERNAL_HTTPS_PORT:-8443}"
export RELAY_DOMAIN="${RELAY_DOMAIN:-relay.test}"
export MASTODON_DOMAIN="${MASTODON_DOMAIN:-mastodon.test}"
export MASTODON_HOST="$MASTODON_DOMAIN"
export RELAY_HOST="$RELAY_DOMAIN"

COMPOSE_FILE="$ROOT/deploy/dev/compose.yaml"

if [[ -f "$ROOT/deploy/dev/.env.production" ]] \
   && ! grep -qx "LOCAL_DOMAIN=$MASTODON_HOST" "$ROOT/deploy/dev/.env.production"; then
  cat >&2 <<EOF
deploy/dev/.env.production existe avec un autre LOCAL_DOMAIN.
Pour repartir de zéro :

  "${COMPOSE[@]}" -f "$COMPOSE_FILE" down -v
  rm deploy/dev/.env.production

puis relancez ce script. (Les secrets de chiffrement Mastodon sont liés à ce
fichier : ne le supprimez pas si vous avez des données à conserver.)
EOF
  exit 1
fi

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

echo "→ rôles et acteur d'instance"
"${COMPOSE[@]}" -f "$COMPOSE_FILE" run --rm web bundle exec rails db:seed

echo "→ démarrage de la pile"
"${COMPOSE[@]}" -f "$COMPOSE_FILE" up -d

echo "→ attente de Mastodon"
for _ in $(seq 1 120); do
  if curl -kfsS --connect-to "$MASTODON_DOMAIN:443:127.0.0.1:$INTERNAL_HTTPS_PORT" "https://$MASTODON_DOMAIN/health" >/dev/null 2>&1; then
    break
  fi
  sleep 2
done

echo "→ création de bob"
# Le mot de passe est généré aléatoirement et affiché ci-dessous.
"${COMPOSE[@]}" -f "$COMPOSE_FILE" run --rm web \
  bin/tootctl accounts create bob --email bob@mailinator.com --confirmed --approve --role Owner || true

cat <<EOF

OK.

  Mastodon : https://$MASTODON_HOST  (utilisateur bob, mot de passe affiché ci-dessus)
  Relais   : https://$RELAY_HOST

Public (via votre ingress 443) :
  Mastodon : https://$MASTODON_DOMAIN
  Relais   : https://$RELAY_DOMAIN

Interne (diagnostic) :
  Mastodon : https://$MASTODON_DOMAIN:$INTERNAL_HTTPS_PORT
  Relais   : https://$RELAY_DOMAIN:$INTERNAL_HTTPS_PORT

Votre ingress doit forwarder $MASTODON_DOMAIN et $RELAY_DOMAIN (443)
vers 127.0.0.1:$INTERNAL_HTTPS_PORT (TLS passthrough ou re-encrypt).
Le certificat de dev est dans deploy/dev/certs/ca.pem.

Pour arrêter et tout supprimer :

  "${COMPOSE[@]}" -f "$COMPOSE_FILE" down -v
  rm deploy/dev/.env.production
EOF

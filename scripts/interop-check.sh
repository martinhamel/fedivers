#!/usr/bin/env bash
# Vérifie l'interop Mastodon 4.7 <-> serveur fedivers.
# Prérequis : ./scripts/mastodon-up.sh, puis :
#   BOB_PASSWORD=... ./scripts/interop-check.sh
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

COMPOSE_FILE="$ROOT/deploy/dev/compose.yaml"
CA="$ROOT/deploy/dev/certs/ca.pem"
KEY="${KEY:-/tmp/fedivers-alice.key}"
MASTODON_HOST="${MASTODON_HOST:-mastodon.test}"
RELAY_HOST="${RELAY_HOST:-relay.test}"
MASTODON_URL="https://$MASTODON_HOST"
RELAY_URL="https://$RELAY_HOST"
ACTOR="$RELAY_URL/users/alice"

if command -v podman >/dev/null 2>&1 && podman compose version >/dev/null 2>&1; then
  COMPOSE=(podman compose)
elif command -v podman-compose >/dev/null 2>&1; then
  COMPOSE=(podman-compose)
elif command -v docker >/dev/null 2>&1; then
  COMPOSE=(docker compose)
else
  echo "Podman ou Docker est requis." >&2
  exit 1
fi

if [[ ! -f "$CA" ]]; then
  echo "CA absente : $CA (lancez ./scripts/mastodon-up.sh)" >&2
  exit 1
fi

INTERNAL_HTTPS_PORT="${INTERNAL_HTTPS_PORT:-8443}"
MASTODON_DOMAIN="${MASTODON_HOST%%:*}"
RELAY_DOMAIN="${RELAY_HOST%%:*}"

# L'ingress 443 est externe. Pour les tests locaux, on connecte l'URL publique
# (https://mastodon.test, port 443) au port interne du compose.
CURL=(curl --cacert "$CA" --connect-to "$MASTODON_DOMAIN:443:127.0.0.1:$INTERNAL_HTTPS_PORT")
export FEDIVERS_RESOLVE="$RELAY_DOMAIN=127.0.0.1:$INTERNAL_HTTPS_PORT"
export FEDIVERS_CA_FILE="$CA"

if [[ -z "${BOB_PASSWORD:-}" ]]; then
  LOG="${LOG:-/tmp/opencode/mastodon-up.log}"
  if [[ -f "$LOG" ]]; then
    BOB_PASSWORD="$(grep -o 'New password: [0-9a-f]*' "$LOG" | tail -1 | awk '{print $3}')"
  fi
fi
if [[ -z "${BOB_PASSWORD:-}" ]]; then
  echo "BOB_PASSWORD manquant (mot de passe affiché par mastodon-up.sh)." >&2
  exit 1
fi

json_get() {
  python3 -c 'import json,sys
data=json.load(sys.stdin)
for part in sys.argv[1].split("."):
    data = data[int(part)] if isinstance(data, list) else data[part]
print(data)' "$1"
}

if [[ -x target/debug/fedivers ]]; then
  CLI=(target/debug/fedivers)
else
  CLI=(cargo run -q -p fedivers-server --bin fedivers --)
fi

echo "→ attente de Mastodon"
for _ in $(seq 1 120); do
  if "${CURL[@]}" -fsS "$MASTODON_URL/health" >/dev/null 2>&1; then
    break
  fi
  sleep 2
done
"${CURL[@]}" -fsS "$MASTODON_URL/health" >/dev/null

echo "→ création d'Alice sur le serveur"
"${CLI[@]}" keygen --out "$KEY" --force >/dev/null
"${CLI[@]}" register --relay "$RELAY_URL" --username alice --key "$KEY" >/dev/null

echo "→ jeton API Mastodon (via rails runner)"
token="$(
  "${COMPOSE[@]}" -f "$COMPOSE_FILE" run --rm web bin/rails runner '
u = User.find_by(email: "bob@mailinator.com") or abort("bob introuvable")
app = Doorkeeper::Application.find_or_create_by!(name: "fedivers interop") do |a|
  a.redirect_uri = "urn:ietf:wg:oauth:2.0:oob"
  a.scopes = "read write follow"
  a.confidential = true
end
token = Doorkeeper::AccessToken.create!(application: app, resource_owner_id: u.id, scopes: "read write follow")
puts "TOKEN=#{token.token}"
' 2>/dev/null | grep -o 'TOKEN=[A-Za-z0-9_-]*' | tail -1 | cut -d= -f2
)"
if [[ -z "$token" ]]; then
  echo "Impossible d'obtenir un jeton API Mastodon." >&2
  exit 1
fi

api() {
  "${CURL[@]}" -fsS -H "Authorization: Bearer $token" "$@"
}

echo "→ résolution de @alice@relay.test depuis Mastodon (WebFinger + acteur)"
search="$(api --get \
  --data-urlencode "q=@alice@relay.test" \
  --data-urlencode "resolve=true" \
  --data-urlencode "limit=5" \
  "$MASTODON_URL/api/v1/accounts/search")"
alice_id="$(json_get 0.id <<<"$search" 2>/dev/null || true)"
if [[ -z "$alice_id" ]]; then
  echo "Mastodon n'a pas résolu @alice@relay.test : $search" >&2
  exit 1
fi
echo "  acteur Mastodon : $alice_id"

echo "→ Follow de bob vers Alice"
api -X POST "$MASTODON_URL/api/v1/accounts/$alice_id/follow" >/dev/null
for _ in $(seq 1 30); do
  relationship="$(api --get --data-urlencode "id[]=$alice_id" "$MASTODON_URL/api/v1/accounts/relationships")"
  if grep -q '"following":true' <<<"$relationship"; then
    break
  fi
  sleep 1
done
grep -q '"following":true' <<<"$relationship" || {
  echo "Le Follow n'a pas été accepté : $relationship" >&2
  exit 1
}
echo "  Follow accepté"

echo "→ clés FEP-521a stockées par Mastodon"
keys="$("${COMPOSE[@]}" -f "$COMPOSE_FILE" exec -T db \
  psql -U mastodon -d mastodon_production -Atc \
  "select uri,type from keypairs where uri like '$RELAY_HOST%' order by uri;" 2>/dev/null || true)"
echo "$keys" | sed 's/^/  /'
grep -q "#identity" <<<"$keys" || {
  echo "Mastodon n'a pas stocké la clé Ed25519 #identity." >&2
  exit 1
}

echo "→ publication d'Alice"
"${CLI[@]}" post --relay "$RELAY_URL" --key "$KEY" --actor "$ACTOR" \
  --content "Bonjour depuis fedivers ($(date +%s))" >/dev/null

echo "→ attente du post dans le home timeline de bob"
status_id=""
for _ in $(seq 1 30); do
  timeline="$(api "$MASTODON_URL/api/v1/timelines/home?limit=20")"
  status_id="$(python3 -c 'import json,sys
data=json.load(sys.stdin)
for status in data:
    if "Bonjour depuis fedivers" in status.get("content", ""):
        print(status["id"])
        break' <<<"$timeline")"
  [[ -n "$status_id" ]] && break
  sleep 1
done
if [[ -z "$status_id" ]]; then
  echo "Le post d'Alice n'est pas arrivé sur Mastodon." >&2
  exit 1
fi
echo "  status Mastodon : $status_id"

echo "→ réponse de bob"
api -X POST "$MASTODON_URL/api/v1/statuses" \
  --data-urlencode "status=Reçu depuis Mastodon" \
  --data-urlencode "in_reply_to_id=$status_id" \
  --data-urlencode "visibility=public" >/dev/null

echo "→ attente de la réponse dans la file d'Alice"
found=0
for _ in $(seq 1 30); do
  inbox="$("${CLI[@]}" inbox --relay "$RELAY_URL" --actor "$ACTOR" --key "$KEY")"
  if grep -q "Reçu depuis Mastodon" <<<"$inbox"; then
    found=1
    break
  fi
  sleep 1
done
if [[ "$found" != "1" ]]; then
  echo "La réponse de Mastodon n'est pas arrivée dans la file d'Alice." >&2
  exit 1
fi

echo "→ audit des logs du serveur (aucune IP)"
server_logs="$("${COMPOSE[@]}" -f "$COMPOSE_FILE" logs server 2>/dev/null || true)"
if grep -Eq '([0-9]{1,3}\.){3}[0-9]{1,3}' <<<"$server_logs"; then
  echo "ATTENTION : une adresse IP apparaît dans les logs du serveur fedivers." >&2
  exit 1
fi

cat <<EOF

OK — interop validée.

  Follow Mastodon → serveur       ✅
  Post serveur → Mastodon         ✅
  Réponse Mastodon → file locale  ✅
  Clé Ed25519 #identity stockée   ✅
  Aucune IP dans les logs serveur ✅

Alice : $ACTOR
Clé   : $KEY
EOF

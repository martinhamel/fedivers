#!/usr/bin/env bash
# Génère deploy/dev/.env.production avec des secrets neufs et des clés VAPID.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DIR="$ROOT/deploy/dev"
TARGET="$DIR/.env.production"
TMP="$(mktemp)"
trap 'rm -f "$TMP" "$TMP.vapid"' EXIT

mastodon_host="${MASTODON_HOST:-mastodon.test}"

if [[ -f "$TARGET" ]]; then
  echo "$TARGET existe déjà (supprimez-le pour le régénérer)"
  exit 0
fi

need() {
  command -v "$1" >/dev/null 2>&1 || {
    echo "commande manquante : $1" >&2
    exit 1
  }
}
need openssl
need awk
need tr
need tail
need xxd
need base64

b64url() {
  base64 | tr -d '\n' | tr '+/' '-_' | tr -d '='
}

secret_key_base="$(openssl rand -hex 64)"
otp_secret="$(openssl rand -hex 64)"
deterministic_key="$(openssl rand -base64 32 | tr -d '\n')"
derivation_salt="$(openssl rand -base64 32 | tr -d '\n')"
primary_key="$(openssl rand -base64 32 | tr -d '\n')"

# VAPID : clé EC P-256, privée sur 32 octets, publique non compressée (65 octets).
openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256 -out "$TMP.vapid" >/dev/null 2>&1
vapid_private_hex="$(
  openssl ec -in "$TMP.vapid" -text -noout 2>/dev/null \
    | awk '/priv:/{flag=1;next}/pub:/{flag=0}flag' \
    | tr -d ' :\n'
)"
vapid_private="$(printf '%s' "$vapid_private_hex" | xxd -r -p | b64url)"
vapid_public="$(openssl ec -in "$TMP.vapid" -pubout -outform DER 2>/dev/null | tail -c 65 | b64url)"

cat > "$TARGET" <<EOF
LOCAL_DOMAIN=$mastodon_host
LOCAL_HTTPS=true
RAILS_ENV=production

REDIS_HOST=redis
REDIS_PORT=6379

DB_HOST=db
DB_USER=mastodon
DB_NAME=mastodon_production
DB_PASS=mastodon
DB_PORT=5432

ES_ENABLED=false

SECRET_KEY_BASE=$secret_key_base
OTP_SECRET=$otp_secret

ACTIVE_RECORD_ENCRYPTION_DETERMINISTIC_KEY=$deterministic_key
ACTIVE_RECORD_ENCRYPTION_KEY_DERIVATION_SALT=$derivation_salt
ACTIVE_RECORD_ENCRYPTION_PRIMARY_KEY=$primary_key

VAPID_PRIVATE_KEY=$vapid_private
VAPID_PUBLIC_KEY=$vapid_public

SMTP_SERVER=localhost
SMTP_PORT=25
SMTP_FROM_ADDRESS=notifications@mastodon.test

S3_ENABLED=false
IP_RETENTION_PERIOD=31556952
SESSION_RETENTION_PERIOD=31556952

SSL_CERT_FILE=/certs/ca-bundle.pem
NODE_EXTRA_CA_CERTS=/certs/ca-bundle.pem

ALLOWED_PRIVATE_ADDRESSES=10.0.0.0/8,172.16.0.0/12,192.168.0.0/16,169.254.0.0/16,127.0.0.1/32,::1/128

RAILS_SERVE_STATIC_FILES=true
WEB_CONCURRENCY=1
MAX_THREADS=5
EOF

chmod 600 "$TARGET"
echo "OK : $TARGET"

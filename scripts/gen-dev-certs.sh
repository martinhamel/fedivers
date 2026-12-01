#!/usr/bin/env bash
# Génère une CA locale et des certificats pour mastodon.test et relay.test.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DIR="$ROOT/deploy/spike/certs"
mkdir -p "$DIR"

if ! command -v openssl >/dev/null 2>&1; then
  echo "openssl est requis (nix shell nixpkgs#openssl, ou paquet système)." >&2
  exit 1
fi

bundle_ca() {
  local system_bundle=""
  for candidate in \
    /etc/ssl/certs/ca-certificates.crt \
    /etc/ssl/certs/ca-bundle.crt \
    /etc/pki/tls/certs/ca-bundle.crt
  do
    if [[ -f "$candidate" ]]; then
      system_bundle="$candidate"
      break
    fi
  done

  if [[ -n "$system_bundle" ]]; then
    cat "$system_bundle" "$DIR/ca.pem" > "$DIR/ca-bundle.pem"
  else
    cp "$DIR/ca.pem" "$DIR/ca-bundle.pem"
    echo "attention : bundle système introuvable, la CA locale remplace les CA publiques" >&2
  fi
}

if [[ -f "$DIR/ca.pem" && -f "$DIR/mastodon.test.pem" && -f "$DIR/relay.test.pem" ]]; then
  bundle_ca
  echo "certificats déjà présents dans $DIR"
  exit 0
fi

echo "→ CA locale"
openssl req -x509 -newkey rsa:2048 -sha256 -nodes -days 3650 \
  -keyout "$DIR/ca.key" -out "$DIR/ca.pem" \
  -subj "/CN=fedivers dev CA" \
  -addext "basicConstraints=critical,CA:TRUE" \
  -addext "keyUsage=critical,keyCertSign,cRLSign" >/dev/null 2>&1

for host in mastodon.test relay.test; do
  echo "→ certificat $host"
  openssl req -newkey rsa:2048 -sha256 -nodes \
    -keyout "$DIR/$host-key.pem" -out "$DIR/$host.csr" \
    -subj "/CN=$host" >/dev/null 2>&1

  cat > "$DIR/$host.ext" <<EOF
basicConstraints=critical,CA:FALSE
keyUsage=critical,digitalSignature,keyEncipherment
extendedKeyUsage=serverAuth
subjectAltName=DNS:$host
EOF

  openssl x509 -req -sha256 -days 825 \
    -in "$DIR/$host.csr" \
    -CA "$DIR/ca.pem" -CAkey "$DIR/ca.key" -CAcreateserial \
    -out "$DIR/$host.pem" -extfile "$DIR/$host.ext" >/dev/null 2>&1

  rm -f "$DIR/$host.csr" "$DIR/$host.ext"
done

chmod 600 "$DIR"/*.key
bundle_ca
echo "OK : $DIR"
echo "Pour faire confiance à la CA dans le navigateur : importer $DIR/ca.pem"

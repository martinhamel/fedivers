#!/usr/bin/env bash
# Obtient le certificat Let's Encrypt pour fedivers.veloinfo.quebec.
# À exécuter sur le serveur, une fois que le DNS pointe vers l'IP du serveur
# et que la conf nginx HTTP de bootstrap est installée/rechargée.
set -euo pipefail

DOMAIN="${DOMAIN:-fedivers.veloinfo.quebec}"
WEBROOT="${WEBROOT:-/usr/share/nginx/html}"

sudo certbot certonly --webroot -w "$WEBROOT" -d "$DOMAIN" \
  --non-interactive --agree-tos

echo "OK : certificat dans /etc/letsencrypt/live/$DOMAIN/"
echo "Installez ensuite deploy/server/nginx/$DOMAIN.conf puis rechargez nginx."

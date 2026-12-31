# fedivers — environnement de développement

Environnement local : **Mastodon 4.7** + le serveur fedivers, derrière Caddy avec
une CA de développement. Objectif : valider l'interop et reproduire les scénarios
Mastodon sans toucher à la production.

Le déploiement utilise le fichier **`compose.yaml`** (spécification Compose) avec
**Podman Compose par défaut**. Docker Compose reste supporté.

## Principe réseau

Le **port 443 public est géré à l'extérieur de l'application**. Le compose ne
publie qu'un port interne, `8443` par défaut (`INTERNAL_HTTPS_PORT`) :

```
Internet / navigateur
        │  https://mastodon.test (443)      https://relay.test (443)
        ▼
  ingress externe (Caddy, nginx, Traefik, tunnel…)
        │  forward 443 -> 127.0.0.1:8443 (TLS passthrough ou re-encrypt)
        ▼
  Caddy du compose (8443)
        ├── mastodon.test -> web:3000
        └── relay.test    -> server:8080
```

Conséquences :

- les URLs publiques sont **sans port** : `https://mastodon.test`,
  `https://relay.test` ;
- `LOCAL_DOMAIN=mastodon.test` et `FEDIVERS_BASE_URL=https://relay.test` : les
  documents ActivityPub ne contiennent jamais `:8443` ;
- l'ingress doit préserver le `Host` et le SNI (`mastodon.test` / `relay.test`).

## Prérequis

- Podman + `podman-compose` (recommandé), ou Docker Compose
- `openssl`
- pouvoir écrire dans `/etc/hosts` (ou un resolver local)
- un ingress 443 qui forwarde les deux domaines vers `127.0.0.1:8443`

```sh
echo "127.0.0.1 mastodon.test relay.test" | sudo tee -a /etc/hosts
```

## Démarrage

```sh
./scripts/mastodon-up.sh
```

Le script :

1. génère la CA et les certificats (`deploy/dev/certs/`) ;
2. génère `deploy/dev/.env.production` (secrets, clés VAPID) avec
   `LOCAL_DOMAIN=mastodon.test` (sans port) ;
3. lance Postgres, Redis, Mastodon (web, streaming, sidekiq), le serveur fedivers et
   Caddy sur `8443` ;
4. applique les migrations et les seeds (rôles), puis crée `bob` avec
   `--approve`.

Les URLs sont affichées à la fin. Pour changer le port interne :

```sh
INTERNAL_HTTPS_PORT=9443 ./scripts/mastodon-up.sh
```

Le certificat est signé par `deploy/dev/certs/ca.pem`. Pour éviter l'alerte du
navigateur, importez cette CA, ou utilisez `mkcert` à la place de
`scripts/gen-dev-certs.sh`.

> Le compose autorise la fédération vers les adresses privées
> (`ALLOWED_PRIVATE_ADDRESSES`) parce que `relay.test` pointe vers l'hôte via
> `host-gateway` (Podman : `169.254.1.2`). C'est strictement du développement.

> `.env.production` contient les clés de chiffrement de la base Mastodon. Ne le
> supprimez pas si vous avez des données à conserver.

## Sans ingress 443, pour les tests locaux

Le serveur et l'API Mastodon restent accessibles sur le port interne :

```sh
# URL publique, connexion forcée vers le port interne
export FEDIVERS_CA_FILE="$PWD/deploy/dev/certs/ca.pem"
export FEDIVERS_RESOLVE="relay.test=127.0.0.1:8443"
RELAY=https://relay.test
ACTOR=$RELAY/users/alice
```

En revanche, **Mastodon ne peut pas résoudre `@alice@relay.test` sans ingress
443** : il interroge WebFinger sur `https://relay.test/.well-known/webfinger`
(port 443). Pour les scénarios S1–S7, lancez l'ingress externe ou testez sur une
machine où 443 est disponible.

## Scénarios

```sh
# 0. vérification automatisée (Follow, post, réponse, clés FEP-521a, logs)
BOB_PASSWORD=... ./scripts/interop-check.sh

# 1. créer Alice sur le serveur
cargo run -p fedivers-server --bin fedivers -- keygen --out /tmp/alice.key --force
cargo run -p fedivers-server --bin fedivers -- register \
  --relay "$RELAY" --username alice --key /tmp/alice.key

# 2. suivre Alice depuis Mastodon
#    ouvrir https://mastodon.test, se connecter comme bob,
#    chercher @alice@relay.test

# 3. publier depuis Alice
cargo run -p fedivers-server --bin fedivers -- post \
  --relay "$RELAY" --key /tmp/alice.key \
  --actor "$ACTOR" --content "Bonjour Mastodon"

# 4. répondre depuis Mastodon, puis relire la file
cargo run -p fedivers-server --bin fedivers -- inbox \
  --relay "$RELAY" --key /tmp/alice.key --actor "$ACTOR"
```

Consigner les résultats dans `docs/interop-report.md`.

## Limites connues

- état persistant dans SQLite (`FEDIVERS_DATA_DIR`, volume `server_data`) ; un
  redémarrage conserve acteurs, abonnés, sessions et activités ; les challenges
  et le cache mémoire restent éphémères ;
- pas de PoW ni de quotas ; inscription ouverte ;
- pas encore de DM chiffrés ;
- `Move` est émis mais la migration des abonnés n'est pas orchestrée ;
- une seule clé de transport par acteur ;
- Mastodon 4.7 est requis pour la vérification FEP-8b32 ; les versions plus
  anciennes retombent sur la signature HTTP du serveur.

## Arrêt

```sh
podman compose -f deploy/dev/compose.yaml down -v
rm deploy/dev/.env.production
```

Avec Docker : `docker compose -f deploy/dev/compose.yaml down -v`.

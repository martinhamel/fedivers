# fedivers — spike M0

Environnement local : **Mastodon 4.7** + le relais spike, derrière Caddy avec une
CA de développement. Objectif : valider l'interop avant d'écrire le vrai relais.

## Prérequis

- Docker (ou Podman avec le provider Compose)
- `openssl`
- pouvoir écrire dans `/etc/hosts` (ou un resolveur local)

Ajouter les domaines de test :

```sh
echo "127.0.0.1 mastodon.test relay.test" | sudo tee -a /etc/hosts
```

Sous Linux, pour que le conteneur `web` joigne `relay.test` et inversement, le
`host-gateway` de Docker doit pointer vers l'hôte. C'est le cas par défaut avec
Docker Engine. Avec Podman, remplacer `host-gateway` par
`host.containers.internal` dans `docker-compose.yml`.

Si vous êtes en Podman rootless et que le port 443 est refusé :

```sh
sudo sysctl net.ipv4.ip_unprivileged_port_start=0
```

## Démarrage

```sh
./scripts/mastodon-up.sh
```

Le script :

1. génère la CA et les certificats (`deploy/spike/certs/`) ;
2. génère `deploy/spike/.env.production` (secrets, clés VAPID) ;
3. lance Postgres, Redis, Mastodon (web, streaming, sidekiq), le spike et Caddy ;
4. applique les migrations et crée l'utilisateur `bob@mastodon.test`
   (mot de passe généré et affiché par `tootctl`).

Comptes :

- Mastodon : `bob@mastodon.test` — http://mastodon.test (redirigé en HTTPS)
- Relais : `@alice@relay.test`

Le certificat est signé par `deploy/spike/certs/ca.pem`. Pour éviter l'alerte du
navigateur, importez cette CA dans votre magasin de confiance, ou utilisez
`mkcert` à la place de `scripts/gen-dev-certs.sh`.

> Le compose autorise explicitement la fédération vers les adresses privées
> (`ALLOWED_PRIVATE_ADDRESSES`) parce que `relay.test` pointe vers l'hôte via
> `host-gateway`. C'est strictement du développement : ne recopiez pas ce
> réglage en production.

## Scénarios

```sh
# 1. créer Alice sur le relais
cargo run -p fedivers-spike --bin fedivers-spike-cli -- keygen --out /tmp/alice.key --force
cargo run -p fedivers-spike --bin fedivers-spike-cli -- register \
  --relay https://relay.test --username alice --key /tmp/alice.key

# 2. suivre Alice depuis Mastodon
#    ouvrir https://mastodon.test, se connecter comme bob, chercher @alice@relay.test

# 3. publier depuis Alice
cargo run -p fedivers-spike --bin fedivers-spike-cli -- post \
  --relay https://relay.test --key /tmp/alice.key \
  --actor https://relay.test/users/alice --content "Bonjour Mastodon"

# 4. répondre depuis Mastodon, puis relire la file
cargo run -p fedivers-spike --bin fedivers-spike-cli -- inbox \
  --relay https://relay.test --key /tmp/alice.key \
  --actor https://relay.test/users/alice
```

Consigner les résultats dans `docs/interop-report.md`.

## Limites connues du spike

- état en mémoire : un redémarrage du relais perd acteurs, abonnés et files ;
- pas de PoW, pas de quotas, pas de médias, pas de pagination ;
- `Move` est émis mais la migration des abonnés n'est pas orchestrée ;
- une seule clé de transport par acteur, générée à la volée ;
- Mastodon 4.7 est requis pour la vérification FEP-8b32 ; les versions plus
  anciennes retombent sur la signature HTTP du relais.

## Arrêt

```sh
docker compose -f deploy/spike/docker-compose.yml down -v
```

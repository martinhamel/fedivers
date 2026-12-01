# fedivers

Un relais ActivityPub « à la chatmail » : les clés d'identité et l'archive vivent
dans l'application (PWA), le relais ne garde qu'une clé de transport et une file
d'attente éphémère.

Ce dépôt contient pour l'instant le jalon **M0** :

- `docs/PROTOCOL.md` — la spec de travail (identité, signatures, API, rétention) ;
- `spike/` — un relais jetable qui sert à valider l'interop Mastodon avant
  d'écrire le vrai relais ;
- `deploy/spike/` — un environnement local Mastodon 4.7 + relais, derrière Caddy.

## Ce que le spike démontre

1. WebFinger + acteur ActivityPub lisibles par Mastodon 4.7.
2. Signature HTTP du relais (RSA) **et** preuve de contenu du client
   (Ed25519 / FEP-8b32), les deux vérifiées par Mastodon 4.7.
3. `Follow` / `Accept`, `Create` / `Note`, réponses, `Delete`, `Move`.
4. Livraison sortante avec retries, vérification des signatures entrantes,
   anti-replay et protection SSRF.
5. Aucun log d'IP, aucune base de données : le spike est volontairement en
   mémoire et perd son état au redémarrage.

Le spike n'est **pas** le relais de production. Voir `docs/interop-report.md`
pour les résultats et les écarts.

## Démarrage rapide (spike seul)

Le plus simple :

```sh
./scripts/smoke.sh
```

À la main, en HTTP local (sans TLS) :

```sh
export SPIKE_BASE_URL=http://127.0.0.1:8080
export SPIKE_DOMAIN=127.0.0.1:8080
export SPIKE_ALLOW_HTTP=1
export SPIKE_ALLOW_PRIVATE_NETWORK=1
cargo run -p fedivers-spike --bin fedivers-spike
```

Dans un autre terminal :

```sh
# 1. générer une identité et la déclarer sur le relais
cargo run -p fedivers-spike --bin fedivers-spike-cli -- keygen --out /tmp/alice.key
cargo run -p fedivers-spike --bin fedivers-spike-cli -- register \
  --relay http://127.0.0.1:8080 --username alice --key /tmp/alice.key

# 2. publier
cargo run -p fedivers-spike --bin fedivers-spike-cli -- post \
  --relay http://127.0.0.1:8080 --key /tmp/alice.key \
  --actor http://127.0.0.1:8080/users/alice --content "Bonjour"

# 3. relire sa file
cargo run -p fedivers-spike --bin fedivers-spike-cli -- inbox \
  --relay http://127.0.0.1:8080 --key /tmp/alice.key \
  --actor http://127.0.0.1:8080/users/alice
```

Pour l'interop Mastodon, voir `deploy/spike/README.md`.

## Tests

```sh
cargo test
```

Les tests couvrent les preuves FEP-8b32 (aller-retour, altération, mauvaise
clé), les signatures HTTP, l'API et une livraison réelle vers une inbox mock.

## Suite

M1 : `fedivers-core` (types, JCS, preuves, HTTP Sig) partagé natif/WASM.
M2 : relais SQLite déployable. M3–M4 : client et PWA. M5 : DM chiffrés 1:1.

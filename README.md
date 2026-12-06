# fedivers

Un relais ActivityPub « à la chatmail » : les clés d'identité et l'archive vivent
dans l'application (PWA), le relais ne garde qu'une clé de transport et une file
d'attente éphémère.

Ce dépôt contient pour l'instant le jalon **M0** :

- `docs/PROTOCOL.md` — la spec de travail (identité, signatures, API, rétention) ;
- `docs/ARCHITECTURE.md` — l'arborescence et le rôle de chaque dossier ;
- `m0/` — le relais M0 (SQLite, fédération Mastodon) ;
- `crates/fedivers-core/` — clés, preuves FEP-8b32, signatures HTTP partagées ;
- `crates/fedivers-client/` — client Rust natif/WASM ;
- `crates/fedivers-web/` — PWA Leptos ; build dans `web-dist/` ;
- `deploy/m0/` — un environnement local Mastodon 4.7 + relais, derrière Caddy.

## Ce que le M0 démontre

1. WebFinger + acteur ActivityPub lisibles par Mastodon 4.7.
2. Signature HTTP du relais (RSA) **et** preuve de contenu du client
   (Ed25519 / FEP-8b32), les deux vérifiées par Mastodon 4.7.
3. `Follow` / `Accept`, `Create` / `Note`, réponses, `Delete`, `Move`.
4. Livraison sortante avec retries, vérification des signatures entrantes,
   anti-replay et protection SSRF.
5. Aucun log d'IP. Les acteurs, abonnés et activités sont persistés dans
   SQLite (WAL) et survivent aux redémarrages.

Le M0 n'est **pas** le relais de production. Voir `docs/interop-report.md`
pour les résultats et les écarts.

PWA déployée : <https://fedivers.veloinfo.quebec/app/> — onboarding,
import d'une clé existante, publication en **Markdown**, abonnements par
recherche, timeline d'accueil, **fils de discussion**, images/avatars et
**profil** (nom, description, avatar, image de fond), synchronisé entre
appareils via le relais.
Build : `./scripts/build-web.sh`.

La clé d'identité est conservée dans **IndexedDB**, sans phrase secrète,
comme Delta Chat : l'accès repose sur le verrouillage du navigateur et de
l'appareil. Un bouton d'export sauvegarde la clé, et un **code d'appairage à
usage unique** (valable 10 minutes) permet d'ouvrir la même identité sur un
autre appareil. Sans sauvegarde, vider les données du site rend le compte
inaccessible.

Les messages sont saisis en **Markdown** et convertis en HTML avant
publication (`pulldown-cmark`) ; le HTML distant est assaini (`ammonia`) avant
affichage. Les avatars et images de fond sont téléversés dans `/data/media`
(10 Mo max).

## Démarrage rapide (M0 seul)

Le plus simple :

```sh
./scripts/smoke.sh
```

À la main, en HTTP local (sans TLS) :

```sh
export M0_BASE_URL=http://127.0.0.1:8080
export M0_DOMAIN=127.0.0.1:8080
export M0_ALLOW_HTTP=1
export M0_ALLOW_PRIVATE_NETWORK=1
cargo run -p fedivers-m0 --bin fedivers-m0
```

Dans un autre terminal :

```sh
# 1. générer une identité et la déclarer sur le relais
cargo run -p fedivers-m0 --bin fedivers-m0-cli -- keygen --out /tmp/alice.key
cargo run -p fedivers-m0 --bin fedivers-m0-cli -- register \
  --relay http://127.0.0.1:8080 --username alice --key /tmp/alice.key

# 2. publier
cargo run -p fedivers-m0 --bin fedivers-m0-cli -- post \
  --relay http://127.0.0.1:8080 --key /tmp/alice.key \
  --actor http://127.0.0.1:8080/users/alice --content "Bonjour"

# 3. relire sa file
cargo run -p fedivers-m0 --bin fedivers-m0-cli -- inbox \
  --relay http://127.0.0.1:8080 --key /tmp/alice.key \
  --actor http://127.0.0.1:8080/users/alice
```

Pour l'interop Mastodon, voir `deploy/m0/README.md`.

## Tests

```sh
cargo test
```

Les tests couvrent les preuves FEP-8b32 (aller-retour, altération, mauvaise
clé), les signatures HTTP, l'API et une livraison réelle vers une inbox mock,
ainsi qu'une fédération entre deux relais. Une fois la pile Mastodon lancée,
`scripts/interop-check.sh` automatise le Follow, la publication, la réponse et
le contrôle des clés stockées par Mastodon.

## Suite

M1 : `fedivers-core` (types, JCS, preuves, HTTP Sig) partagé natif/WASM.
M2 : relais SQLite déployable. M3–M4 : client et PWA. M5 : DM chiffrés 1:1.

# Architecture

Ce document décrit l'état **M0** (spike d'interop au sens XP) et l'arborescence cible. Il
complète `docs/PROTOCOL.md`, qui est le contrat protocolaire.

## Vue d'ensemble

```
┌──────────────────────────┐          ┌───────────────────────────┐
│ PWA (M4, Rust/WASM)      │          │ Relais (M2, Rust/axum)     │
│ • clé Ed25519            │  HTTPS   │ • acteur AP + clé RSA      │
│ • archive IndexedDB      │ ───────► │ • inbox/outbox éphémères   │
│ • signe les objets       │ ◄─────── │ • vérifie et délivre       │
└──────────────────────────┘          └─────────────┬─────────────┘
                                                     │ ActivityPub
                                                     ▼
                                        ┌───────────────────────────┐
                                        │ Mastodon / autres relais   │
                                        └───────────────────────────┘
```

Deux signatures se superposent :

```
objet signé par Alice (Ed25519)  →  le relais vérifie  →  requête signée par le relais (RSA)  →  Mastodon
```

Le relais ne peut pas forger un post valide sans la clé de l'utilisateur. Il peut
seulement transporter, retarder ou censurer.

## Arborescence M0

```
fedivers/
├── Cargo.toml / Cargo.lock     workspace Rust (m0 + fedivers-core)
├── README.md                   point d'entrée
├── .env.example                variables du relais M0
├── .gitignore / .dockerignore
│
├── docs/
│   ├── PROTOCOL.md             contrat : identité, signatures, API, rétention
│   ├── ARCHITECTURE.md         ce document
│   └── interop-report.md       résultats des scénarios Mastodon
│
├── crates/
│   ├── fedivers-core/          cœur partagé relais + client
│   │   └── src/{keys,proof,httpsig}.rs
│   ├── fedivers-crypto/        appairage chiffré (Argon2id + XChaCha20)
│   ├── fedivers-client/        API client, identité, activités (natif/WASM)
│   └── fedivers-web/           PWA Leptos CSR
│
├── web-dist/                   statique PWA + pkg wasm (pkg ignoré)

├── m0/                         relais M0 + CLI de test
│   ├── Cargo.toml
│   ├── Dockerfile
│   ├── src/
│   │   ├── lib.rs              réexporte fedivers-core
│   │   ├── main.rs             binaire serveur + purge périodique
│   │   ├── config.rs           variables M0_*
│   │   ├── store.rs            cache mémoire hydraté depuis SQLite
│   │   ├── db.rs               persistance SQLite (acteurs, abonnés, activités)
│   │   ├── federation.rs       fetch, vérification, livraison
│   │   ├── routes.rs           surface HTTP ActivityPub + API client
│   │   └── bin/m0_cli.rs       simule la PWA
│   └── tests/
│       ├── api.rs              API locale + inbox mock
│       ├── inbound.rs          Follow entrant, anti-replay, altération
│       └── two_relays.rs       fédération entre deux relais
│
├── deploy/m0/                  laboratoire de dev, pas la production
│   ├── compose.yaml            Mastodon + Postgres + Redis + Caddy + m0
│   ├── Caddyfile               TLS et routage des deux domaines
│   ├── .env.production.example configuration Mastodon attendue
│   ├── README.md
│   └── certs/ + .env.production   générés, ignorés
│
└── scripts/
    ├── smoke.sh                M0 seul, sans conteneur
    ├── gen-dev-certs.sh        CA + certificats + bundle CA
    ├── gen-mastodon-env.sh     secrets, VAPID, LOCAL_DOMAIN
    ├── mastodon-up.sh          monte la pile Compose
    └── interop-check.sh        Follow → post → réponse → clés → logs
```

## Rôle de chaque dossier

### `docs/`

La spec et le compte rendu. `PROTOCOL.md` tranche les choix (clés, preuves,
endpoints, TTL, modèle de menace). `interop-report.md` est daté et liste ce qui
passe ou casse avec Mastodon.

### `crates/fedivers-core/`

Le cœur partagé entre le relais et le futur client/WASM :

- `keys.rs` : identité Ed25519, Multikey, clés de transport RSA (feature
  `transport`, désactivable pour le client) ;
- `proof.rs` : FEP-8b32 `eddsa-jcs-2022`, vecteurs officiels ;
- `httpsig.rs` : signature/vérification HTTP draft-cavage (RSA sous `transport`).

Vérification WASM :

```sh
cargo check -p fedivers-core --no-default-features --target wasm32-unknown-unknown
```

### `crates/fedivers-client/`, `fedivers-web/` et `fedivers-crypto/`

- `fedivers-crypto` : `seal`/`open` (Argon2id 32 MiB × 3, XChaCha20-Poly1305),
  utilisé pour le blob d'appairage entre appareils.
- `fedivers-client` : `Client::register_async`, `post`, `resolve`, `follow`,
  `search`, `thread`, `upload_media`, `update_profile`, `timeline`, `outbox`,
  `inbox`, auth challenge/session, signatures FEP-8b32. Compile en natif et en
  WASM (`reqwest`/fetch).
- `fedivers-web` : PWA Leptos CSR. Onboarding, import d'une clé existante,
  identité locale IndexedDB sans phrase secrète (modèle Delta Chat),
  appairage d'un second appareil par code éphémère, recherche de comptes,
  composition en Markdown, timeline d'accueil (posts locaux + outbox des
  comptes suivis), fils de discussion, images et avatars, profil éditable
  (nom, description Markdown, avatar, bannière), synchronisé au retour sur
  l'onglet et toutes les 60 s, export de clé, manifest + service worker.
- `web-dist/` : `index.html`, manifest, `sw.template.js`, icônes et `pkg/`
  généré par `wasm-pack` (ignoré par git). `build-web.sh` génère `sw.js` avec
  une version de cache dérivée du wasm.

Plusieurs appareils peuvent partager la même identité via un code
d'appairage : le premier client chiffre l'identité avec un code de 80 bits,
le relais ne stocke que le blob chiffré pendant 10 minutes, et le second
client le récupère une seule fois. Les deux clients ont ensuite leurs propres
jetons de session et voient les mêmes files côté relais.

Limites de la PWA : identité non chiffrée au repos (comme Delta Chat, elle
repose sur le verrouillage de l'appareil) ; exporter la clé avant de vider les
données du site. La timeline et les files vivent encore sur le relais, pas
d'archive locale synchronisée hors ligne. Timeline limitée à la première page
de chaque outbox suivie (cache relais 60 s), pas encore de désabonnement, de
médias ni de DM.

### `m0/`

Le relais et sa CLI. Il réexporte `fedivers-core` et garde le code spécifique :

| Module | Futur crate |
|---|---|
| `store.rs`, `db.rs`, `federation.rs`, `routes.rs` | `fedivers-relay` |
| `bin/m0_cli.rs` | `fedivers-client` + PWA |
| `tests/` | `fedivers-e2e` |

`store.rs` est le cache mémoire ; `db.rs` persiste acteurs, abonnés, following
et activités dans SQLite (WAL) sous `M0_DATA_DIR`. Au démarrage, le cache est
hydraté depuis la base. Seules les sessions et challenges restent éphémères.

### `deploy/m0/`

Un laboratoire d'interop, pas un déploiement de production :

- `compose.yaml` : `db`, `redis`, `web`, `streaming`, `sidekiq` (Mastodon),
  `m0` (le relais) et `caddy` (TLS) ;
- `Caddyfile` : termine TLS pour `mastodon.test` et `relay.test` ;
- `certs/` et `.env.production` : générés localement, jamais commités ;
- Podman Compose par défaut ; Docker Compose supporté. Le compose publie un
  port interne (`INTERNAL_HTTPS_PORT`, `8443` par défaut) ; le **443 public est
  terminé par un ingress externe** qui forwarde `mastodon.test` et `relay.test`
  vers `127.0.0.1:8443`. Les URLs publiques sont donc sans port (`https://relay.test`).

### `scripts/`

Outils de développement, pas du code produit :

- `smoke.sh` : M0 seul en HTTP, crée Alice, publie, relit la file ;
- `gen-dev-certs.sh` : CA, certificats, `ca-bundle.pem` (CA système + locale) ;
- `gen-mastodon-env.sh` : secrets Rails, Active Record, VAPID, `LOCAL_DOMAIN` ;
- `mastodon-up.sh` : détecte Podman/Docker, choisit le port, migre, crée `bob` ;
- `interop-check.sh` : résolution WebFinger, Follow, post, réponse, clés
  FEP-521a en base, absence d'IP dans les logs.

### Racine

`Cargo.toml` est le workspace (`members = ["m0"]` aujourd'hui). `target/` est
le cache de compilation. `.jj/` et `.git/` sont les métadonnées de version.

## Arborescence cible

```
crates/
  fedivers-core/     types ActivityStreams, JCS, preuves, HTTP Sig (WASM-safe)
  fedivers-crypto/   clés, coffre local, E2EE
  fedivers-client/   sync, IndexedDB, déduplication (WASM)
  fedivers-relay/    binaire axum + SQLite
  fedivers-web/      PWA Leptos
  fedivers-crypto/   appairage et sauvegardes chiffrées
  fedivers-cli/      admin : invitations, purge, stats
  fedivers-e2e/      interop Mastodon + tests bout en bout
deploy/
  dev/               Mastodon + relais (ce qu'on a aujourd'hui)
  relay/             déploiement production du relais
```

`m0/` n'est pas un prototype conservé à côté : c'est la maquette dont on
extrait les morceaux en M1/M2.

## Trajet d'une publication

1. La PWA (ou `m0_cli`) construit une `Note` et un `Create`.
2. Elle signe les deux avec la clé Ed25519 de l'utilisateur (FEP-8b32).
3. Elle `POST /api/outbox` sur le relais.
4. Le relais vérifie la preuve, stocke, puis signe la requête HTTP avec la clé
   RSA du relais.
5. Il livre aux inbox des abonnés ; Mastodon vérifie la signature HTTP **et** la
   preuve de contenu.
6. Une réponse revient dans l'inbox du relais ; le relais vérifie la signature
   HTTP de Mastodon.
7. Le client récupère la réponse via l'API et l'affiche.

## Où sont les secrets

| Secret | Emplacement | Le relais le voit ? |
|---|---|---|
| clé d'identité Ed25519 | application | non |
| clé de transport RSA | relais | oui (c'est la sienne) |
| archive des posts/DM | application | non pour les DM (E2EE à venir) |
| jetons de session | mémoire du relais | oui, éphémère |

C'est le modèle « Delta Chat » : l'identité et l'archive vivent dans
l'application, le relais n'est qu'un tampon protocolaire ActivityPub.

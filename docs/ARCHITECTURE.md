# Architecture

Ce document décrit l'organisation du projet fedivers (serveur + PWA,
client/serveur) et le rôle de chaque dossier. Il complète
`docs/PROTOCOL.md`, qui est le contrat protocolaire.

## Vue d'ensemble

```
┌──────────────────────────┐          ┌──────────────────────────────┐
│ PWA (Leptos/WASM)        │          │ Serveur fedivers (Rust/axum) │
│ • jeton de session       │  HTTPS   │ • acteur AP                  │
│ • pas de clé privée      │ ───────► │ • clés Ed25519 + RSA         │
│ • envoie les actions     │ ◄─────── │ • SQLite WAL persistant      │
└──────────────────────────┘          └──────────────┬───────────────┘
                                                     │ ActivityPub
                                                     ▼
                                        ┌───────────────────────────┐
                                        │ Mastodon / autres serveurs │
                                        └───────────────────────────┘
        Navigateur ──► nginx ──► page de profil HTML (statique)
                          └──────► /api/public/* + documents ActivityPub
```

La page de profil publique est une vue statique servie par nginx ; toutes les
données (publications, abonnés, contexte des discussions, aperçus Open Graph)
sont lues depuis le serveur et stockées dans sa base SQLite.

Deux signatures se superposent :

```
action authentifiée par la session  →  le serveur signe l'objet (Ed25519) et la requête HTTP (RSA)  →  Mastodon
```

Le serveur détient donc la clé d'identité Ed25519 du compte et peut agir en son
nom : c'est le compromis du modèle « compte serveur ». En contrepartie, les
données et les clés sont sauvegardées avec le serveur, et la connexion se fait
par lien courriel/DeltaChat sur n'importe quel appareil sans transfert de clé.

## Arborescence

```
fedivers/
├── Cargo.toml / Cargo.lock     workspace Rust
├── Dockerfile                  image du serveur (binaire fedivers)
├── README.md                   point d'entrée
├── .env.example                variables du serveur (FEDIVERS_*)
├── .gitignore / .dockerignore
│
├── docs/
│   ├── PROTOCOL.md             contrat : identité, signatures, API, rétention
│   ├── ARCHITECTURE.md         ce document
│   └── interop-report.md       résultats des scénarios Mastodon
│
├── crates/
│   ├── fedivers-core/          cœur partagé serveur + PWA (natif/WASM)
│   │   └── src/{keys,proof,httpsig,markdown,client}.rs
│   ├── fedivers-server/        serveur ActivityPub + API client/PWA
│   │   ├── Cargo.toml
│   │   ├── src/
│   │   │   ├── lib.rs          modules + démarrage du serveur HTTP
│   │   │   ├── main.rs         binaire `fedivers` (serveur par défaut)
│   │   │   ├── cli.rs          sous-commandes d'administration/test
│   │   │   ├── config.rs       variables FEDIVERS_*
│   │   │   ├── store.rs        cache mémoire hydraté depuis SQLite
│   │   │   ├── db.rs           persistance SQLite (WAL)
│   │   │   ├── federation.rs   fetch, vérification, livraison, cache objets
│   │   │   └── routes/
│   │   │       ├── mod.rs      routeur, erreurs, utilitaires partagés
│   │   │       ├── discovery.rs  WebFinger, NodeInfo, documents ActivityPub
│   │   │       ├── inbox.rs    fédération entrante (Follow, Undo, Create…)
│   │   │       ├── accounts.rs comptes, sessions, connexion courriel
│   │   │       ├── feed.rs     inbox/outbox, timeline, aperçus, enrichissement
│   │   │       ├── social.rs   recherche, réactions, profils, comptes liés
│   │   │       ├── pages.rs    fils, tags, API publique, page discussion
│   │   │       └── admin.rs    following interne, résolution, médias, création
│   │   ├── examples/fetch_signed.rs
│   │   └── tests/
│   │       ├── api.rs          API locale + inbox mock
│   │       ├── client.rs       tests du client partagé
│   │       ├── inbound.rs      Follow entrant, anti-replay, altération
│   │       └── two_relays.rs   fédération entre deux instances
│   └── fedivers-web/           PWA Leptos CSR
│       └── src/
│           ├── lib.rs          point d'entrée du crate
│           ├── app.rs          composant App et assemblage des vues
│           └── app/
│               ├── common.rs   imports, Session/Screen, état thread-local
│               ├── storage.rs  IndexedDB/session, presse-papiers
│               ├── helpers.rs  utilitaires comptes/HTML/affichage
│               ├── content.rs  rendu des messages, médias, aperçus de liens
│               ├── composer.rs images, suggestions et curseur du composeur
│               ├── actions.rs  recherche et suivi de comptes
│               ├── navigation.rs fils, profils, hashtags, liens
│               ├── email.rs    confirmation courriel/DeltaChat
│               ├── thread.rs   fils de discussion, PostMeta, réactions
│               ├── timeline.rs timeline, notifications, listes
│               ├── time.rs     dates relatives
│               └── css.rs      styles de la PWA
│
├── web-dist/                   statique PWA + pkg wasm (pkg ignoré)
│
├── deploy/dev/                 laboratoire de dev, pas la production
│   ├── compose.yaml            Mastodon + Postgres + Redis + Caddy + serveur
│   ├── Caddyfile               TLS et routage des deux domaines
│   ├── .env.production.example configuration Mastodon attendue
│   ├── README.md
│   └── certs/ + .env.production générés, ignorés
│
├── deploy/server/              déploiement réel fedivers.veloinfo.quebec
│   ├── run-server.sh           conteneur serveur, volume Docker
│   ├── server.env.example      variables de production (rétention longue)
│   ├── certbot.sh              certificat Let's Encrypt
│   ├── mailer.py               envoi courriel/DeltaChat de mail_outbox
│   └── nginx/
│       ├── fedivers.veloinfo.quebec.conf   TLS, PWA /, page de profil, API
│       ├── fedivers.veloinfo.quebec.http.conf  bootstrap ACME
│       ├── fedivers-index.html             page d'accueil
│       └── fedivers-profile.html           page de profil publique (JS)
│
└── scripts/
    ├── smoke.sh                serveur seul, sans conteneur
    ├── build-web.sh            build wasm + service worker versionné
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

Le cœur partagé entre le serveur et la PWA/WASM :

- `keys.rs` : identité Ed25519, Multikey, clés de transport RSA (feature
  `transport`, désactivable pour le client) ;
- `proof.rs` : FEP-8b32 `eddsa-jcs-2022`, vecteurs officiels ;
- `httpsig.rs` : signature/vérification HTTP draft-cavage (RSA sous `transport`) ;
- `markdown.rs` : rendu Markdown → HTML ;
- `client.rs` : client HTTP de l'API fedivers (`Client::from_session`,
  `register_server`, `post`, `resolve`, `follow`, `search`, `thread`,
  `upload_media`, `update_profile`, `timeline`, `outbox`, `inbox`). Compile en
  natif et en WASM (`reqwest`/fetch). L'ancien mode `Client::new` signé côté
  client existe encore pour la CLI et les tests.

Vérification WASM :

```sh
cargo check -p fedivers-core --no-default-features --target wasm32-unknown-unknown
```

### `crates/fedivers-web/`

PWA Leptos CSR. Onboarding, création de compte côté serveur, connexion par
lien courriel/DeltaChat, recherche de comptes, composition en Markdown avec
aperçu, timeline d'accueil (posts locaux, activités poussées dans l'inbox et rattrapage ponctuel des outbox suivies), listes thématiques, résumés
de discussions avec liens directs, fils de discussion, images et avatars,
profil éditable (nom, description Markdown, avatar, bannière), synchronisé au
retour sur l'onglet et toutes les 15 s, manifest + service worker. Le
navigateur ne stocke qu'un jeton de session et les clés temporaires
`localStorage` de la confirmation en cours.
- `web-dist/` : `index.html`, `confirm.html` (page de confirmation autonome),
  manifest, `sw.template.js`, icônes et `pkg/` généré par `wasm-pack` (ignoré
  par git). `build-web.sh` génère `sw.js` avec une version de cache dérivée du
  wasm.

Connexion multi-appareil : il n'y a plus d'identité à transférer. Un même
compte peut ouvrir une session sur plusieurs appareils via un lien
courriel/DeltaChat. Le message contient le lien et un code de confirmation.
`confirm.html` confirme auprès du serveur, écrit `{actor, token, ...}` dans
`localStorage` sous `fedivers-email-confirmed-<jeton>`, puis se ferme ; la
fenêtre d'origine (qui a enregistré `fedivers-email-pending` dans
`localStorage`) poll toutes les 600 ms et reprend la session. Sur un autre
appareil, le code du message est demandé par la page de confirmation.

Limites de la PWA : la timeline et les files vivent sur le serveur, pas
d'archive locale synchronisée hors ligne. La timeline est alimentée par le push
ActivityPub (inbox) et par un rattrapage ponctuel de l'outbox d'un compte suivi
(à l'abonnement, à l'ajout à une liste, au démarrage ou sur rafraîchissement
manuel) ; pas encore de DM.

### `crates/fedivers-server/`

Le serveur et son binaire `fedivers`. `main.rs` sans sous-commande démarre le
serveur HTTP ; `cli.rs` expose les sous-commandes d'administration/test
(`keygen`, `register`, `post`, `inbox`, `timeline`, `preview`, `profile`,
`thread`, `resolve`, `actor`, `follow`, `move`).

Les routes sont découpées par domaine dans `src/routes/` (voir
l'arborescence). `store.rs` est le cache mémoire ; `db.rs` persiste dans SQLite
(WAL) sous `FEDIVERS_DATA_DIR` :

| Table | Contenu |
|---|---|
| `actors` | acteurs locaux, profil, clé Ed25519 publique (`identity`), clé de signature privée serveur (`identity_secret`), clé RSA de transport |
| `followers`, `following` | abonnés/abonnements (actor ID, inbox, follow ID) |
| `activities` | activités outbox/inbox complètes (JSON) |
| `follower_profiles` | nom, handle et avatar des abonnés distants (enrichis à la demande) |
| `remote_objects` | cache des objets ActivityPub distants (contexte des fils, ancêtres) |
| `legacy_objects` | correspondance anciennes URLs importées → objets locaux |
| `link_previews` | aperçus Open Graph / Twitter Card mis en cache (y compris échecs) |
| `sessions` | jetons de session serveur (acteur, expiration) pour survivre aux redémarrages |
| `thread_cache` | fils assemblés et enrichis, TTL 7 jours, invalidés lors des nouvelles activités |
| `timeline_cache` | messages du fil d'accueil par acteur local et par auteur (`actor_id`), alimenté par le push et le backfill |
| `timeline_backfill` | comptes déjà rattrapés (une tentative par jour maximum) |
| `lists`, `list_accounts` | listes thématiques par acteur local et comptes associés |
| `mail_outbox` | courriels de confirmation en attente d'envoi |
| `message_fts`, `message_tags` | index de recherche plein texte et tags |

Au démarrage, le cache est hydraté depuis la base, y compris les sessions non
expirées. Les acteurs sans `identity_secret` sont migrés : le serveur cherche
`/data/{utilisateur}.identity.key` (doit correspondre à la clé publique
existante), sinon il génère une nouvelle paire Ed25519 et met à jour l'acteur.
Challenges, nonces, timeline et cache d'acteurs distants restent en mémoire ;
les médias sont dans `/data/media`.

### Page de profil publique

`deploy/server/nginx/fedivers-profile.html` est une page HTML/JS statique
servie par nginx sur `/users/{nom}` quand le navigateur demande `text/html`
(sans `application/activity+json` ni `application/ld+json`). Les clients
ActivityPub reçoivent toujours le document JSON du serveur. La page lit :

- `/users/{nom}` et `/users/{nom}/outbox` (documents ActivityPub) ;
- `/api/public/followers?username=…` — liste des abonnés enrichie depuis
  `follower_profiles` (les profils manquants sont récupérés et stockés) ;
- `/api/public/thread?id=…` — contexte/ancêtres d'un objet local ; le serveur
  met les objets distants en cache et rattache une réponse à une nouvelle via
  `legacy_objects` ou l'identifiant local parent ;
- `/api/public/preview?url=…` — lecture des balises Open Graph/Twitter et
  mise en cache dans `link_previews`.

La page regroupe les fils de discussion, rattache les discussions à leur
nouvelle quand c'est possible, affiche les abonnés au clic sur le compteur et
ajoute les aperçus de liens.

### `deploy/dev/`

Un laboratoire d'interop, pas un déploiement de production :

- `compose.yaml` : `db`, `redis`, `web`, `streaming`, `sidekiq` (Mastodon),
  `server` (le serveur fedivers) et `caddy` (TLS) ;
- `Caddyfile` : termine TLS pour `mastodon.test` et `relay.test` ;
- `certs/` et `.env.production` : générés localement, jamais commités ;
- Podman Compose par défaut ; Docker Compose supporté. Le compose publie un
  port interne (`INTERNAL_HTTPS_PORT`, `8443` par défaut) ; le **443 public est
  terminé par un ingress externe** qui forwarde `mastodon.test` et `relay.test`
  vers `127.0.0.1:8443`. Les URLs publiques sont donc sans port (`https://relay.test`).

### `deploy/server/`

Le déploiement réel sur `fedora@veloinfo.quebec` :

- `run-server.sh` : conteneur `fedivers-server` sur `127.0.0.1:8443`, volume
  Docker persistant `fedivers-data`, lecture seule ;
- `server.env.example` : variables `FEDIVERS_*` de production ;
- `mailer.py` : envoi des messages de `mail_outbox` via courriel/DeltaChat ;
- `certbot.sh` et `nginx/` : TLS, PWA `/`, page de profil, API.

### `scripts/`

Outils de développement, pas du code produit :

- `smoke.sh` : serveur seul en HTTP, crée Alice, publie, relit la file ;
- `gen-dev-certs.sh` : CA, certificats, `ca-bundle.pem` (CA système + locale) ;
- `gen-mastodon-env.sh` : secrets Rails, Active Record, VAPID, `LOCAL_DOMAIN` ;
- `mastodon-up.sh` : détecte Podman/Docker, choisit le port, migre, crée `bob` ;
- `interop-check.sh` : résolution WebFinger, Follow, post, réponse, clés
  FEP-521a en base, absence d'IP dans les logs ;
- `build-web.sh` : build `wasm-pack` de la PWA + service worker.

### Racine

`Cargo.toml` est le workspace (`fedivers-core`, `fedivers-server`,
`fedivers-web`). `target/` est le cache
de compilation. `.jj/` et `.git/` sont les métadonnées de version.
`Dockerfile` construit l'image de production du serveur.

## Trajet d'une publication

1. La PWA construit une `Note` et un `Create` (sans preuve) et les envoie avec
   `Authorization: Bearer <jeton de session>` sur `POST /api/outbox`.
2. Le serveur authentifie la session, vérifie que l'acteur correspond, signe
   l'activité et l'objet avec la clé Ed25519 du compte (FEP-8b32), puis signe
   la requête HTTP avec sa clé RSA de transport.
3. Il stocke l'activité et livre aux inbox des abonnés ; Mastodon vérifie la
   signature HTTP **et** la preuve de contenu.
4. Une réponse revient dans l'inbox du serveur ; le serveur vérifie la
   signature HTTP de Mastodon.
5. Le client récupère la réponse via l'API et l'affiche.

L'ancien mode (objet et activité signés par le client puis vérifiés par le
serveur) reste implémenté pour la CLI et les tests.

## Où sont les secrets

| Secret | Emplacement | Le serveur le voit ? |
|---|---|---|
| clé d'identité Ed25519 privée | serveur (table `actors.identity_secret`, migration `/data/{user}.identity.key`) | oui (c'est la sienne) |
| clé de transport RSA privée | serveur (`/data/{user}.transport.pem` + table `actors`) | oui (c'est la sienne) |
| posts publics et état de fédération | SQLite du serveur (`/data/relay.db`) | oui (contenu public) |
| DM chiffrés | application (E2EE à venir) | non pour le contenu (métadonnées visibles) |
| jetons de session | table `sessions` du serveur + navigateur (`localStorage`) | oui, 24 h, survit aux redémarrages |
| confirmation en cours | `localStorage` du navigateur (`fedivers-email-pending`, `fedivers-email-confirmed-<jeton>`) | non |

Le serveur détient les clés de signature des comptes et peut donc publier en
leur nom ; il conserve aussi toutes les données nécessaires à l'hébergement et
à la fédération. En cas de compromission du serveur, les comptes sont
compromis : sauvegarde et protection du serveur sont critiques.

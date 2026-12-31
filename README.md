# fedivers

Réseau social ActivityPub **client/serveur** : le serveur héberge les comptes,
leur profil et leurs clés de signature (Ed25519 d'identité et RSA de transport),
et la PWA s'y connecte avec un simple jeton de session. La connexion se fait
par lien de confirmation DeltaChat/courriel. Tout l'état du serveur est
**persisté dans SQLite (WAL)** : acteurs et clés, abonnés et abonnements,
activités outbox/inbox, profils d'abonnés distants, cache d'objets distants,
anciennes URLs importées et aperçus Open Graph.

Déploiement de production : <https://fedivers.veloinfo.quebec/app/>.

## Organisation du dépôt

- `docs/PROTOCOL.md` — la spec de travail (identité, signatures, API, rétention) ;
- `docs/ARCHITECTURE.md` — l'arborescence et le rôle de chaque dossier ;
- `docs/interop-report.md` — résultats et écarts d'interopérabilité Mastodon ;
- `crates/fedivers-server/` — le serveur (axum + SQLite, fédération Mastodon),
  binaire `fedivers` (serveur par défaut, sous-commandes d'administration) ;
- `crates/fedivers-core/` — clés, preuves FEP-8b32, signatures HTTP, Markdown
  et client Rust natif/WASM partagé ;
- `crates/fedivers-web/` — PWA Leptos ; build dans `web-dist/` ;
- `deploy/dev/` — environnement local Mastodon 4.7 + serveur, derrière Caddy ;
- `deploy/server/` — déploiement réel sur `fedivers.veloinfo.quebec`
  (`fedora@veloinfo.quebec`, nginx, page de profil publique, service Docker) ;
- `scripts/` — smoke test, certificats de dev, pile Mastodon et interop.

## Fonctionnalités

1. WebFinger + acteur ActivityPub lisibles par Mastodon 4.7.
2. Signature HTTP du serveur (RSA) **et** preuve de contenu Ed25519 /
   FEP-8b32 produite côté serveur, les deux vérifiées par Mastodon 4.7.
3. `Follow` / `Accept` / `Undo`, `Create` / `Note`, réponses, `Update` /
   `Delete`, `Move` ; `Like` et `Announce` reçus et stockés.
4. Livraison sortante avec retries, vérification des signatures entrantes,
   anti-replay et protection SSRF.
5. Aucun log d'IP. Les acteurs, abonnés, abonnements, activités et caches sont
   persistés dans SQLite (WAL) et survivent aux redémarrages.
6. API client (session par lien DeltaChat/courriel, outbox/inbox, timeline,
   fils, recherche, médias, profil, aperçus) et **API publique en lecture**
   pour la page de profil.
7. Page publique de profil :
   <https://fedivers.veloinfo.quebec/users/nouveautes> — publications,
   discussions regroupées et rattachées aux nouvelles, liste des abonnés
   cliquable, aperçus Open Graph lus par le serveur et mis en cache. Le même
   chemin sert le document ActivityPub JSON aux clients (négociation selon
   `Accept`).

PWA : <https://fedivers.veloinfo.quebec/app/> — création de compte côté
serveur, connexion par lien **DeltaChat/courriel**, publication en
**Markdown**, abonnements par recherche, timeline d'accueil, **fils de
discussion**, images/avatars et **profil** (nom, description, avatar, image de
fond), synchronisé entre appareils via le serveur.
Build : `./scripts/build-web.sh`.

Connexion : demande un lien depuis la PWA ; le message DeltaChat/courriel
contient le lien (`/app/confirm.html`) **et** un code de confirmation. La page
de confirmation valide le lien, écrit la confirmation (acteur + jeton de
session) dans `localStorage`, puis se ferme. La fenêtre d'origine poll
`localStorage` toutes les 600 ms et ouvre la session automatiquement ; sur un
autre appareil, le code du message débloque la confirmation. Aucune clé privée
n'est stockée dans le navigateur.

Les messages sont saisis en **Markdown** et convertis en HTML avant
publication (`pulldown-cmark`) ; le HTML distant est assaini (`ammonia`) avant
affichage. Les avatars et images de fond sont téléversés dans `/data/media`
(10 Mo max).

Le déploiement réel conserve par défaut une rétention très longue
(`FEDIVERS_RETENTION_SECS=3153600000`, 100 ans) dans `deploy/server/server.env` ;
le serveur lit aussi les balises Open Graph / Twitter Card des liens et les met
en cache dans SQLite (`link_previews`). Les abonnés distants sont enrichis
(nom, handle, avatar) dans `follower_profiles`, et les objets distants
nécessaires au contexte des fils sont conservés dans `remote_objects`.

## Démarrage rapide

Le plus simple :

```sh
./scripts/smoke.sh
```

À la main, en HTTP local (sans TLS) :

```sh
export FEDIVERS_BASE_URL=http://127.0.0.1:8080
export FEDIVERS_DOMAIN=127.0.0.1:8080
export FEDIVERS_ALLOW_HTTP=1
export FEDIVERS_ALLOW_PRIVATE_NETWORK=1
cargo run -p fedivers-server --bin fedivers
```

Dans un autre terminal :

```sh
# 1. générer une identité et la déclarer sur le serveur
cargo run -p fedivers-server --bin fedivers -- keygen --out /tmp/alice.key
cargo run -p fedivers-server --bin fedivers -- register \
  --relay http://127.0.0.1:8080 --username alice --key /tmp/alice.key

# 2. publier
cargo run -p fedivers-server --bin fedivers -- post \
  --relay http://127.0.0.1:8080 --key /tmp/alice.key \
  --actor http://127.0.0.1:8080/users/alice --content "Bonjour"

# 3. relire sa file
cargo run -p fedivers-server --bin fedivers -- inbox \
  --relay http://127.0.0.1:8080 --key /tmp/alice.key \
  --actor http://127.0.0.1:8080/users/alice
```

Le binaire `fedivers` démarre le serveur sans sous-commande (`fedivers` ou
`fedivers serve`). Les sous-commandes (`keygen`, `register`, `post`, `inbox`,
`timeline`, `preview`, `profile`, `thread`, `resolve`, `actor`, `follow`,
`move`) sont des outils d'administration/test.

Pour l'interop Mastodon en local, voir `deploy/dev/README.md`.
Pour la production, voir `deploy/server/README.md`.

## Configuration

Toutes les variables d'environnement du serveur utilisent le préfixe
`FEDIVERS_` (voir `.env.example`) : `FEDIVERS_DOMAIN`, `FEDIVERS_BASE_URL`,
`FEDIVERS_BIND`, `FEDIVERS_DATA_DIR`, `FEDIVERS_CA_FILE`,
`FEDIVERS_ALLOW_HTTP`, `FEDIVERS_ALLOW_PRIVATE_NETWORK`, `FEDIVERS_TLS_INSECURE`,
`FEDIVERS_DELIVERY_ATTEMPTS`, `FEDIVERS_DELIVERY_TIMEOUT_SECS`,
`FEDIVERS_RETENTION_SECS`. L'ancien préfixe `M0_` reste accepté en repli pour
les déploiements existants.

## Tests

```sh
cargo test --workspace
```

Les tests couvrent les preuves FEP-8b32 (aller-retour, altération, mauvaise
clé), les signatures HTTP, l'API (dont l'ancien mode signé par le client,
conservé pour la CLI et les tests), la livraison réelle vers une inbox mock et
une fédération entre deux instances du serveur. Une fois la pile Mastodon
lancée, `scripts/interop-check.sh` automatise le Follow, la publication, la
réponse et le contrôle des clés stockées par Mastodon.

Vérification WASM du cœur :

```sh
cargo check -p fedivers-core --no-default-features --target wasm32-unknown-unknown
```

## Suite

Le serveur, la PWA et le déploiement sont en place. Restent notamment : la
messagerie privée chiffrée 1:1, les quotas et la modération.

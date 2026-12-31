# Rapport d'interop — fedivers

Statut : compte rendu du déploiement réel et des tests locaux.

## Environnement

| Composant | Version | Notes |
|---|---|---|
| fedivers-server | 0.1.0 | commit : |
| Mastodon | 4.7.x | image : `ghcr.io/mastodon/mastodon:v4.7.0` |
| Caddy | 2.x | CA locale, `mastodon.test` / `relay.test` |
| Podman | 6.x | rootless, port interne 8443 |
| Ingress 443 | externe | forwarde `mastodon.test` / `relay.test` vers `127.0.0.1:8443` |
| Rust | 1.99 | |

## Déploiement réel — fedivers.veloinfo.quebec (2026-12-06)

| Élément | Valeur |
|---|---|
| Hôte | `fedora@veloinfo.quebec` (Fedora 38, nginx 1.26, Docker) |
| Serveur | `fedivers-server` sur `127.0.0.1:8443`, clé RSA persistée dans le volume `fedivers-server-data` |
| Ingress | nginx hôte, TLS Let's Encrypt pour `fedivers.veloinfo.quebec`, proxy 443 → 8443 |
| Acteur | `@alice@fedivers.veloinfo.quebec` |
| Abonné | `@MartinNHamel@mastodon.social` |
| Post | `https://mastodon.social/@alice@fedivers.veloinfo.quebec/117741117320584040` |
| Persistance | ✅ `docker restart` : acteur 200, `followers: 1`, outbox conservée, même clé |
| PWA Leptos/WASM | ✅ import d’Alice, timeline, publication → Mastodon `117741237128840085` |
| Identité locale PWA | ✅ création/import sans phrase secrète, session conservée après rechargement, export, suppression ; clé absente du `localStorage` |
| Timeline d’accueil | ✅ `alice` suit `@MartinNHamel@mastodon.social`, outbox distante récupérée et posts affichés dans la PWA |
| Résolution de suivi | ✅ `@MartinNHamel@mastodon.social`, `https://mastodon.social/@MartinNHamel` et `https://mastodon.social/users/MartinNHamel` → même acteur canonique |
| Recherche de comptes | ✅ recherche locale (`image_test`) et distante (`@MartinNHamel@mastodon.social`) avec avatar/nom |
| Fils de discussion | ✅ fil local de 3 messages, ancêtres et réponses, indentation par profondeur |
| Fil en production | ✅ réponse de `@MartinNHamel` avec son parent `@alice`, 2 messages dans la PWA |
| Page profil | ✅ clic sur une mention → profil `@alice` dans la PWA, URL `?profile=…`, retour navigateur |
| Ratio des images | ✅ image 800×400 rendue 630×315 (ratio 2:1 conservé) |
| Profil et médias | ✅ nom, bio Markdown, avatar et bannière téléversés, document acteur `icon`/`image` |
| Profil multi-appareil | ✅ profil modifié sur le client A, récupéré par le client B au retour sur l’onglet |
| Markdown | ✅ `**gras**` publié en `<strong>` et rendu dans la PWA |
| Appairage multi-appareil | ✅ deux navigateurs distincts, même `@alice` via code éphémère ; post du client B visible dans A après rechargement |

Deux problèmes réels ont été corrigés pendant ce déploiement :

1. **authorized fetch** : `mastodon.social` renvoie 401 aux GET d'acteurs non
   signés. Le serveur signe désormais ses GET avec la clé RSA de transport d'un
   acteur local (`httpsig::sign_get_request`).
2. **course sur `Undo`** : un `Undo` d'une ancienne demande de follow arrivait
   après un nouveau `Follow` et supprimait l'abonné. On compare désormais l'ID
   du `Follow` avant retrait.
3. **stabilité de clé** : la clé RSA de transport est persistée dans
   `FEDIVERS_DATA_DIR` (volume Docker), sinon chaque redémarrage invalidait le cache
   de clés de Mastodon.

## Scénarios

| # | Scénario | Résultat | Détails |
|---|---|---|---|
| S1 | Mastodon suit `@alice@…` | ✅ | Follow de `@MartinNHamel@mastodon.social` accepté ; `followers: 1` |
| S2 | Alice publie via `/api/outbox` signé | ✅ | `delivered: 1` ; status Mastodon public `117741117320584040` |
| S3 | Réponse depuis Mastodon | ☐ | à tester (répondre au post) |
| S4 | Preuve falsifiée | ✅ | tests unitaires : altération et mauvaise clé rejetées |
| S5 | Serveur B suit Alice | ✅ | test `two_relays.rs` (Follow/Accept, post public) |
| S6 | `Move` vers un acteur du même keypair | ☐ | abonnés migrés |
| S7 | Audit réseau | ✅ | nginx `access_log off` ; serveur : logs sans IP |

## Ce qui passe

-

## Ce qui casse / écarts

-

## Décisions figées

| Sujet | Décision | Justification |
|---|---|---|
| Clé de transport | | |
| Clé d'identité | | |
| `@context` des activités | | |
| Rétention | | |
| PoW | | |
| Format E2EE | | |

## Résultats locaux (2026-12-06)

| Vérification | Résultat |
|---|---|
| `cargo test` (16 unitaires + 4 API + 3 inbound + 1 fédération deux serveur) | ✅ |
| Vecteur officiel FEP-8b32 — signature | ✅ `proofValue` identique au vecteur |
| Vecteur officiel FEP-8b32 — vérification | ✅ |
| Fédération réelle entre deux serveur (Follow/Accept, post public via inbox partagée) | ✅ |
| Smoke CLI : keygen → register → post → actor → inbox | ✅ (`scripts/smoke.sh`) |
| Build release | ✅ |
| Interop Mastodon 4.7 réelle | 🟡 pile saine ; S1–S3 en attente de l’ingress 443 externe (voir ci-dessous) |

### Constats de lecture du code Mastodon 4.7

- `FetchRemoteKeyService` exige `https://www.w3.org/ns/cid/v1` dans le
  `@context` de l'acteur pour accepter un `Multikey`.
- `ProcessAccountService#fep_521a_public_keys` lit `assertionMethod`, vérifie
  `controller == actor.id` et stocke la clé Ed25519 sous le `uri` exact.
- `ObjectIntegrityProof#verify_eddsa_jcs_2022` hache `proofConfig` puis
  `document` (ordre confirmé), et remplace le `@context` du document par celui
  de la preuve.
- La clé doit être `usable?` et de type `ed25519`.
- `ALLOWED_PRIVATE_ADDRESSES` est nécessaire pour la fédération locale via
  `host-gateway` (le compose le configure). Sous Podman, `host-gateway` vaut
  `169.254.1.2` : il faut donc inclure `169.254.0.0/16`, sinon Mastodon lève
  `Mastodon::PrivateNetworkAddressError`.
- `tootctl accounts create` exige `--approve` (sinon l’API répond « pending
  approval ») et un email dont le domaine a un MX (sinon « email unreachable »).
  `db:seed` est nécessaire pour les rôles (`--role Owner`).

### Pile Podman rootless (port interne 8443)

La pile Mastodon 4.7 démarre correctement sous Podman rootless : `db`, `redis`,
`web`, `streaming`, `sidekiq`, `caddy` et `server` sont *healthy*. Le serveur répond
sur `https://relay.test:8443/health` (interne) et son WebFinger fonctionne sur
8443.

Sans l'ingress 443 externe, la résolution de `@alice@relay.test` par Mastodon
échoue :

```
depuis le conteneur web :
  https://relay.test:8443/health              -> 200
  https://relay.test/health                   -> connexion refusée (port 443)
  https://relay.test:8443/.well-known/...     -> 200
  https://relay.test/.well-known/...          -> connexion refusée (port 443)
```

Cause : Mastodon extrait le domaine de l'URI de l'acteur avec
`Addressable::URI#normalized_host`, qui **supprime le port**, puis interroge
`https://relay.test/.well-known/webfinger` sur le port 443 par défaut. Un
déploiement rootless sur 8443 ne peut donc pas être résolu par Mastodon.

Pour S1–S7, fournir l'ingress 443 externe (ou, à défaut, autoriser les ports
privilégiés et publier directement 443) :

```sh
sudo sysctl net.ipv4.ip_unprivileged_port_start=0
INTERNAL_HTTPS_PORT=443 ./scripts/mastodon-up.sh
```

### Points à valider avec Mastodon

- S1 à S7 ci-dessus.
- `Move` : `alsoKnownAs` croisés et migration des abonnés.
- Comportement des versions < 4.7 (repli sur la signature HTTP du serveur).
- **Ingress 443 externe** : le compose publie `8443` (interne) ; l'ingress doit
  forwarder `mastodon.test` et `relay.test` (443) vers `127.0.0.1:8443`. Sans
  lui, Mastodon interroge WebFinger sur `https://relay.test/.well-known/webfinger`
  (443) et ne peut pas résoudre `@alice@relay.test`.
- **RFC 9421** : Mastodon 4.7 tente d'abord Cavage, puis RFC 9421 si la réponse
  est 400/401. Le serveur le serveur ne vérifie que Cavage ; si Cavage échoue, le retry
  RFC 9421 sera refusé. À implémenter en M2, mais Cavage doit suffire.
- Le contexte `https://w3id.org/security/data-integrity/v2` n'est pas préchargé
  par Mastodon : il est récupéré via JSON-LD (redirection vers w3.org). La CA
  de dev doit donc laisser passer les CA publiques (`ca-bundle.pem`).

## Commandes de reproduction

```sh
cargo test
./scripts/smoke.sh
./scripts/mastodon-up.sh   # nécessite Docker/Podman + openssl
```


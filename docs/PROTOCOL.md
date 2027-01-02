# Protocole fedivers — spécification

Statut : **spécification de travail** implémentée par le serveur
(`crates/fedivers-server`) et la PWA (`crates/fedivers-web`). Les sections
marquées « à venir » décrivent les évolutions prévues.

## 1. Objectifs et non-objectifs

**Objectifs**

- Un compte ActivityPub standard, suivi par Mastodon et les autres serveurs du
  Fédivers, sans nouvelle communauté ni passerelle.
- Le compte et ses clés de signature vivent sur le serveur, qui conserve tout
  l'état public et les activités dans SQLite (WAL), sauvegardable et migrable.
- Inscription sans mot de passe ; la connexion se fait par lien de confirmation
  courriel/DeltaChat, sur n'importe quel appareil. Coût d'hébergement quasi nul.
- Messagerie privée chiffrée de bout en bout, y compris pour les médias.
- Zéro log d'IP, rétention configurable (`FEDIVERS_RETENTION_SECS` ; longue en
  production pour ne pas perdre les publications), pas d'indexation côté serveur.

**Non-objectifs (v1)**

- Plusieurs acteurs simultanés pour une même identité. ActivityPub ne le permet
  pas : un acteur = une URL = un domaine hôte. La mobilité se fait par `Move`.
- Un serveur entièrement sans état : la fédération exige une inbox joignable,
  une file de livraison et un cache de clés distantes.
- Le chiffrement des posts publics. Un post public est public : le serveur, les
  abonnés et leurs serveurs le lisent et le conservent.
- Un client natif. La PWA est la cible ; un shell Tauri réutilisera le même
  cœur Rust si nécessaire.

## 2. Modèle de menace

Le serveur peut :

- lire les posts publics, les adresses `to`/`cc`, les horaires et les tailles ;
- voir qui suit qui, et depuis quelle IP (même s'il ne la journalise pas) ;
- censurer, retarder ou supprimer des objets ;
- servir un document d'acteur falsifié à un serveur qui ne vérifie pas les
  preuves de contenu ;
- perdre son état (panne, purge, saisie).

Le serveur **peut désormais** :

- produire une preuve FEP-8b32 valide pour le compte (il détient la clé Ed25519
  privée dans `actors.identity_secret`) ;
- agir au nom du compte auprès des serveurs distants.

Le serveur ne peut toujours pas :

- lire les messages privés ou les médias chiffrés ;
- empêcher un serveur abonné de conserver une copie d'un post public ;
- empêcher l'utilisateur de demander une copie de ses données publiques.

Conséquences assumées :

- la confidentialité des messages privés repose sur l'E2EE, pas sur le serveur ;
- l'authenticité des posts publics est vérifiable par les serveurs qui
  implémentent FEP-8b32 (Mastodon ≥ 4.7) ; les plus anciens font confiance à la
  signature HTTP du serveur ;
- la perte du compte vient d'une perte/compromission du serveur ou d'un accès
  perdu à l'adresse courriel/DeltaChat associée, pas d'une clé locale ;
- le serveur doit être sauvegardé et protégé (ses clés signent pour les comptes).

## 3. Identité et clés

Chaque compte possède **deux clés, toutes deux détenues par le serveur** :

| Clé | Algorithme | Détenteur | Usage |
|---|---|---|---|
| identité | Ed25519 | le serveur | signer les objets et activités (FEP-8b32) |
| transport | RSA-2048, par acteur | le serveur | signer les requêtes HTTP (HTTP Signatures) |

- Pour un nouveau compte, le serveur génère la paire Ed25519 et la conserve
  dans la colonne `actors.identity_secret` (base64 de la graine de 32 octets),
  avec la clé publique dans `actors.identity`.
- Migration des comptes existants : au premier démarrage, si
  `identity_secret` est vide, le serveur lit `/data/{utilisateur}.identity.key`
  et vérifie que la clé dérivée correspond à la clé publique existante ; sinon
  il génère une nouvelle clé. Les comptes `martin_hamel`, `nouveautes` et
  `alice` ont conservé leur clé publique et leur identifiant, donc aucune
  donnée ni signature historique n'est perdue.
- La clé de transport est générée par le serveur à la création du compte et
  persistée dans `/data/{utilisateur}.transport.pem` et `actors.transport`.
- Rotation : l'ancienne clé d'identité peut rester listée dans
  `assertionMethod` avec une date d'expiration, le temps que les caches
  expirent.
- Sauvegarde : sauvegarder le volume `/data` (base SQLite + médias + clés)
  suffit désormais ; il n'y a plus de clé privée à exporter depuis le
  navigateur. Une sauvegarde chiffrée optionnelle reste possible.
- Le client ne stocke plus aucune clé privée : seulement un jeton de session
  (IndexedDB) et, pendant une confirmation, des clés `localStorage`.

Encodage Multikey (FEP-521a) : préfixe multicodec `0xed01`, puis la clé
publique, en base58btc préfixé `z` (ex. `z6Mk…`).

## 4. Acteur ActivityPub

`GET /users/{name}` renvoie `application/activity+json` :

```json
{
  "@context": [
    "https://www.w3.org/ns/activitystreams",
    "https://www.w3.org/ns/cid/v1"
  ],
  "id": "https://relay.example/users/alice",
  "type": "Person",
  "preferredUsername": "alice",
  "inbox": "https://relay.example/users/alice/inbox",
  "outbox": "https://relay.example/users/alice/outbox",
  "followers": "https://relay.example/users/alice/followers",
  "following": "https://relay.example/users/alice/following",
  "publicKey": {
    "id": "https://relay.example/users/alice#main-key",
    "owner": "https://relay.example/users/alice",
    "publicKeyPem": "-----BEGIN PUBLIC KEY-----…"
  },
  "assertionMethod": [
    {
      "id": "https://relay.example/users/alice#identity",
      "type": "Multikey",
      "controller": "https://relay.example/users/alice",
      "publicKeyMultibase": "z6Mk…"
    }
  ],
  "alsoKnownAs": [],
  "manuallyApprovesFollowers": false,
  "discoverable": true,
  "endpoints": {
    "sharedInbox": "https://relay.example/inbox"
  }
}
```

- WebFinger : `GET /.well-known/webfinger?resource=acct:alice@relay.example`
  renvoie un lien `self` de type `application/activity+json`.
- NodeInfo 2.1 : `/.well-known/nodeinfo` + `/nodeinfo/2.1` (version logicielle,
  usage, inscription ouverte ou non).
- Les collections `outbox`, `followers`, `following` sont des
  `OrderedCollection` non paginées en v1 (volumes faibles), paginées en M2.
- Un `Move` exige `alsoKnownAs` croisés entre l'ancien et le nouvel acteur.

## 5. Signature à deux étages

### 5.1 Transport — HTTP Signatures

Toutes les livraisons sortantes sont signées par la clé RSA de l'acteur :

```
Signature: keyId="https://relay.example/users/alice#main-key",
           algorithm="rsa-sha256",
           headers="(request-target) host date digest content-type",
           signature="…"
```

- `Digest: SHA-256=base64(sha256(body))`.
- `Date` au format RFC 7231, tolérance ±1 h en réception.
- En réception : parser l'en-tête, résoudre `keyId` (fragment retiré), récupérer
  l'acteur distant, vérifier la signature, vérifier le `Digest`, refuser un
  rejeu (empreinte de signature conservée 10 min), limiter la taille du corps.
- `keyId` d'un acteur distant : `publicKey.publicKeyPem` (RSA). Les clés
  Multikey RSA ne sont pas nécessaires en v1.

### 5.2 Contenu — preuves FEP-8b32

Chaque objet et chaque activité locale porte une preuve `eddsa-jcs-2022` :

```json
{
  "type": "DataIntegrityProof",
  "cryptosuite": "eddsa-jcs-2022",
  "verificationMethod": "https://relay.example/users/alice#identity",
  "proofPurpose": "assertionMethod",
  "created": "2026-12-06T12:00:00Z",
  "@context": ["https://www.w3.org/ns/activitystreams"],
  "proofValue": "z…"
}
```

Algorithme (identique à Mastodon 4.7) :

1. `proofConfig` = preuve sans `proofValue` ; si le document a un `@context`,
   la preuve reprend ce `@context` tel quel.
2. `proofHash = SHA-256(JCS(proofConfig))`.
3. `documentHash = SHA-256(JCS(document sans proof))`, après avoir remplacé le
   `@context` du document par celui de la preuve (le document doit commencer par
   ce contexte).
4. Signature Ed25519 sur `proofHash || documentHash`.
5. `proofValue = "z" + base58btc(signature)`.

Le serveur **refuse** une activité locale sans preuve valide. Il vérifie aussi la
preuve de l'objet embarqué (`Create.object`) quand elle est présente.

`@context` est toujours un tableau. Un `@context` sous forme de chaîne casse la
vérification côté Mastodon. Les activités et objets signés incluent
`https://w3id.org/security/data-integrity/v2` dans leur `@context` pour que le
terme `proof` soit défini en JSON-LD ; l'acteur, lui, garde
`https://www.w3.org/ns/cid/v1` pour `assertionMethod`.

## 6. Activités supportées

| Activité | Émission | Réception |
|---|---|---|
| `Follow` / `Accept` / `Undo` | oui | oui |
| `Create` / `Note` | oui | oui |
| `Update` / `Delete` | oui | oui |
| `Like` / `Announce` | oui | stockées |
| `Move` | oui | oui : migration des abonnés locaux si `alsoKnownAs` du compte cible contient l'ancien compte |
| `EncryptedMessage` | M5 | M5 |

Le champ `content` d'une `Note` est du HTML ActivityStreams. La PWA accepte
du Markdown à la saisie et le convertit en HTML avant signature ; les
clients qui recoivent la note n'ont donc rien à convertir.

Adressage public : `to` contient
`https://www.w3.org/ns/activitystreams#Public`, `cc` la collection
`followers`. Une réponse porte `inReplyTo` et reprend les destinataires du
parent.

Identifiants : `https://{domain}/objects/{ulid}` et
`https://{domain}/activities/{ulid}`. Les ULID sont générés par le client. Le
serveur refuse un identifiant hors de son domaine.

## 7. API client

Authentification sans mot de passe, côté compte serveur :

1. `POST /api/auth/email/request` `{ "address": "…" }` (adresse courriel,
   ou adresse DeltaChat / lien d'invitation `https://i.delta.chat/#…&a=adresse`) envoie
   un message contenant le lien `/confirm.html?email_login=<jeton>` **et**
   le code de confirmation à 6 chiffres.
2. La page de confirmation appelle `POST /api/auth/email/confirm` avec
   `{ "token": "…", "browser_token": "…" }` (ou `code` si autre appareil).
   Le serveur répond `{ email, actor, purpose, token, expiresAt }` : `token`
   est un jeton de session serveur de 24 h.
3. La page de confirmation écrit la réponse dans
   `localStorage["fedivers-email-confirmed-<jeton>"]`, efface
   `fedivers-email-pending`, puis se ferme. La fenêtre d'origine (qui a
   enregistré `fedivers-email-pending` à la demande) poll `localStorage` toutes
   les 600 ms, récupère `{actor, token, …}` et ouvre la session. Aucun
   WebSocket n'est utilisé.
4. `Authorization: Bearer {token}` authentifie tous les appels client
   (timeline, profil, médias, `POST /api/outbox`). `POST /api/outbox` accepte
   une activité non signée si le jeton appartient à l'acteur : le serveur signe
   alors l'activité (et l'objet `Note`/`Person`) avec la clé Ed25519 du compte,
   puis signe la requête HTTP avec la clé RSA.

L'ancien mode d'auth par challenge/session (`POST /api/auth/challenge`,
`POST /api/auth/session`) et les activités déjà signées côté client restent
acceptés pour la CLI et les tests ; la PWA ne les utilise plus.

| Endpoint | Rôle |
|---|---|
| `POST /api/accounts` | créer un acteur : `{username}` → le serveur génère la clé, renvoie `{actor, token, expiresAt}` (l'ancien corps signé avec `publicKeyMultibase` reste accepté pour tests/CLI) |
| `POST /api/outbox` | publier : avec `Authorization: Bearer`, le serveur signe l'activité ; sans jeton, l'ancienne preuve FEP-8b32 est vérifiée |
| `POST /api/auth/email/request` | demander un lien + code de connexion courriel/DeltaChat |
| `POST /api/auth/email/confirm` | confirmer le lien (ou le code) et obtenir une session serveur |
| `POST /api/email/link/request` | lier une adresse courriel/DeltaChat au compte connecté |
| `GET /api/inbox?since=…` | activités reçues (file non destructive, TTL) |
| `GET /api/outbox?since=…` | activités émises |
| `GET /api/timeline?list=<id>` | timeline d'accueil (ou d'une liste) : outbox locale + cache SQLite alimenté par le push ActivityPub et le rattrapage des outbox |
| `POST /api/timeline/refresh` | rafraîchissement manuel des outbox (tous les abonnements ou `{list_id}`) |
| `GET /api/lists`, `POST /api/lists` | lister / créer une liste thématique |
| `POST /api/lists/{id}/rename`, `POST /api/lists/{id}/delete` | renommer / supprimer une liste |
| `POST /api/lists/{id}/accounts/add`, `POST /api/lists/{id}/accounts/remove` | ajouter / retirer un compte d'une liste |
| `GET /api/thread?id=…` | fil complet d'un objet : ancêtres + objet + réponses |
| `GET /api/search?q=…` | recherche un compte par handle/URL ou nom local |
| `GET /api/profile?actor=…` | profil normalisé d'un acteur (nom, bio, avatar, bannière) |
| `GET /api/resolve?target=…` | résout un handle, une URL profil ou une URL d'acteur vers l'acteur canonique |
| `POST /api/media` | téléverse un avatar/bannière (10 Mo, PNG/JPEG/GIF/WebP) |
| `GET /media/{id}` | sert un média téléversé |
| `POST /api/pair/offer`, `GET /api/pair/{codeId}` | ancien appairage chiffré, conservé pour compatibilité mais retiré de la PWA |
| `GET /api/instance` | politique, rétention, quotas, difficulté PoW |
| `POST /api/media` | téléverser un avatar/bannière (10 Mo max) |
| `GET /api/events` | WebSocket/SSE (à venir) |

### 7.1 Profil et médias

Le profil est mis à jour par une activité `Update` signée dont l'objet `Person`
a le même `id` que l'acteur. Le serveur n'accepte que `name`, `summary`, `icon`
et `image` ; l'activité est stockée et livrée aux abonnés. Les médias sont
stockés dans `/data/media`, servis par `GET /media/{id}` avec un type déduit
des octets. Les URLs d'avatar et de bannière sont incluses dans le document
acteur (`icon`, `image`).

### 7.2 Suivi et résolution d'acteur

`POST /api/outbox` attend un `Follow` signé dont `object` est l'identifiant
canonique de l'acteur. La PWA accepte un handle (`@user@domaine`), une URL
profil (`https://instance/@user`) ou une URL d'acteur ; elle appelle d'abord
`GET /api/resolve` qui utilise WebFinger puis le document ActivityPub signé.
Le serveur résout aussi les anciennes entrées `following` non canoniques avant
de lire leur outbox.

### 7.3 Connexion multi-appareil

Il n'y a plus d'identité locale à transférer : le compte et ses clés sont sur
le serveur. Un même compte peut ouvrir une session sur plusieurs appareils avec
un lien courriel/DeltaChat.

1. La PWA appelle `POST /api/auth/email/request` et mémorise dans
   `localStorage["fedivers-email-pending"]` le jeton et le `browser_token`
   (le jeton est aussi passé dans l'URL du lien).
2. Le message contient le lien `/confirm.html?email_login=<jeton>` et le
   code de confirmation à 6 chiffres.
3. La page de confirmation (HTML/JS autonome, hors cache du service worker)
   envoie `POST /api/auth/email/confirm` avec le `browser_token` stocké dans
   `localStorage["fedivers-email-browser-<jeton>"]`. Sur un autre appareil,
   elle demande le code du message.
4. En cas de succès, elle écrit `{email, actor, purpose, token}` dans
   `localStorage["fedivers-email-confirmed-<jeton>"]`, retire la demande en
   attente et tente de fermer la fenêtre.
5. La fenêtre d'origine poll `localStorage` toutes les 600 ms ; dès que la clé
   de confirmation apparaît, elle enregistre la session en IndexedDB
   (identifiant d'acteur + jeton) et se déverrouille. La clé temporaire est
   supprimée.
6. La confirmation est idempotente pendant les 15 minutes du jeton : si la
   fenêtre d'origine a été rechargée ou la réponse interrompue, une nouvelle
   confirmation renvoie le même acteur et un nouveau jeton de session.

Les jetons de session durent 24 h et sont persistés dans la table `sessions`
(SQLite) pour survivre aux redémarrages du serveur ;
« Se déconnecter » supprime la session locale et l'entrée IndexedDB. Les
les endpoints `/api/pair/*` restent dans le code pour l'historique mais ne
sont plus utilisés par l'interface.

### 7.4 API publique du profil (lecture seule, sans jeton)

Ces endpoints alimentent la page de profil HTML publique servie par nginx sur
`GET /users/{name}`. Le même chemin renvoie le document ActivityPub JSON si
l'en-tête `Accept` contient `application/activity+json` ou
`application/ld+json` (même si `text/html;q=0.1` est aussi présent, comme le
fait Mastodon).

| Endpoint | Rôle |
|---|---|
| `GET /users/{name}` | Document acteur ActivityPub, ou page HTML si navigateur |
| `GET /users/{name}/outbox` | Publications publiques ActivityPub |
| `GET /users/{name}/followers` | Collection ActivityPub des abonnés |
| `GET /api/public/followers?username=…` | Abonnés enrichis (nom, handle, avatar) depuis `follower_profiles` ; les profils manquants sont récupérés à la demande et persistés |
| `GET /api/public/thread?id=…` | Contexte d'un objet local : ancêtres distants (`remote_objects`), `related` (nouvelle locale associée via `legacy_objects` ou identifiant local) |
| `GET /api/public/preview?url=…` | Lit les balises Open Graph / Twitter Card d'une URL et les met en cache dans `link_previews` (échecs compris) |

La page publique regroupe les discussions, les rattache aux nouvelles
auxquelles elles répondent, affiche la liste des abonnés au clic sur le
compteur et rend les aperçus de liens.

## 8. Serveur

- **Stockage** : SQLite en WAL, un seul binaire. Sont persistés : acteurs et
  clés de transport, abonnés, abonnements, activités outbox/inbox,
  `follower_profiles` (métadonnées des abonnés distants), `remote_objects`
  (cache des objets ActivityPub distants), `legacy_objects` (correspondance
  d'anciennes URLs importées vers les objets locaux) et `link_previews`
  (aperçus Open Graph). Les timelines et les listes thématiques sont persistées dans SQLite ; la timeline est alimentée par le push ActivityPub et un backfill ponctuel des outbox.
- **Rétention** : `FEDIVERS_RETENTION_SECS` configure la purge des activités
  (30 jours par défaut ; `3153600000`, 100 ans, est utilisé en production pour
  `fedivers.veloinfo.quebec`).
- **Quotas** : 50 Mo par acteur (v1), taille d'objet 1 Mo, médias 10 Mo, corps
  HTTP limité à 12 Mo par nginx sur le déploiement réel.
- **Purge** : tâche périodique, supprime objets expirés, médias orphelins,
  sessions et nonces expirés, entrées de rejeu.
- **Logs** : aucun IP, aucune URL d'inbox distante, aucun identifiant de
  session. Métriques agrégées uniquement (compteurs, tailles).
- **Modération** : le serveur héberge du contenu public, donc il a des
  obligations d'hébergeur (DSA). Prévoir : contact d'abus, signalement,
  blocklist de domaines, mode d'inscription `invite` ou `pow`, et une politique
  de rétention claire. C'est l'écart principal avec chatmail.
- **Suppression de compte** : `DELETE /api/account` signé, purge immédiate,
  envoi d'un `Delete` aux abonnés.

## 9. Fédération

- Livraison asynchrone, 3 tentatives avec backoff, pas de retry sur 4xx sauf
  429/408. `410 Gone` retire l'abonné.
- Une seule connexion concurrente par domaine, timeout 10 s, `User-Agent`
  identifiable.
- **SSRF** : HTTPS obligatoire en production, résolution DNS puis refus des
  adresses loopback/privées/link-local/multicast, taille de réponse limitée.
  En développement, `allow_private_network` et `allow_http` lèvent ces garde-fous.
- Cache des acteurs distants : 1 h, re-fetch en cas d'échec de signature.
- Blocage par domaine appliqué à l'entrée et à la sortie.
- `Digest` et `Date` obligatoires ; un corps sans `Digest` est refusé.

## 10. Messagerie privée (M5)

Objet opaque transporté comme n'importe quel `Create` :

```json
{
  "type": "EncryptedMessage",
  "id": "https://relay.example/objects/…",
  "attributedTo": "https://relay.example/users/alice",
  "to": ["https://other.example/users/bob"],
  "encoding": "mls+b64",
  "content": "…",
  "summary": "Message chiffré"
}
```

- 1:1 d'abord, MLS (`openmls`) pour préparer les groupes et le multi-appareil.
- Les KeyPackages sont publiés sur `GET /users/{name}/keys` (endpoint séparé,
  pas dans l'acteur pour ne pas polluer le JSON-LD).
- Les médias sont chiffrés avec une clé aléatoire ; le serveur ne voit que des
  octets opaques et une taille.
- Le serveur voit malgré tout l'expéditeur, les destinataires, l'heure et la
  taille. Aucun « sealed sender » en ActivityPub.

## 11. Portabilité

- **Move** : la paire de clés Ed25519 et la clé de transport sont transférées
  côté serveur vers le nouveau serveur, `alsoKnownAs` croisés et activité `Move`
  signée. Mastodon ≥ 4.2 migre les abonnés automatiquement.
- **Anciens posts** : leurs URLs restent celles de l'ancien serveur. Mastodon en
  garde une copie ; lors d'un import, le serveur peut enregistrer la
  correspondance ancienne URL → nouvel objet dans `legacy_objects` pour
  rattacher les réponses et le contexte. Un domaine personnel est la seule
  façon de les rendre réellement portables.
- **Sauvegardes** : le client peut déposer une archive chiffrée et les objets
  récents sur un serveur secondaire, promouvable par `Move`. Pas de publication
  simultanée.
- **Domaine personnel** (hors v1) : `alice.example` en DNS vers le serveur
  choisi ; l'URL de l'acteur devient indépendante du serveur.

## 12. PWA

- Leptos (CSR) + Trunk, service worker minimal pour le cache et le push.
- Page de profil publique séparée en HTML/JS statique
  (`deploy/server/nginx/fedivers-profile.html`), servie par nginx, qui lit
  l'API publique du serveur et l'outbox ActivityPub.
- IndexedDB : session courante (serveur, acteur, jeton), préférences et éventuel
  état local ; plus d'identité ni de clé privée. `localStorage` conserve
  temporairement `fedivers-email-browser-<jeton>`,
  `fedivers-email-pending` et `fedivers-email-confirmed-<jeton>` pour la
  confirmation multi-fenêtre.
- Synchronisation : deltas par serveur, déduplication par identifiant d'objet,
  tombstones pour les `Delete`, pas de CRDT (les objets AP sont immuables).
- Hors ligne : composition et mise en file ; envoi au retour du réseau.
- Notifications : Web Push (VAPID) envoyé par le serveur. iOS exige une PWA
  installée (16.4+). Le serveur voit l'heure et la taille des notifications.
- Limites : iOS peut évincer le stockage d'un site non installé ; l'UX doit
  pousser à l'installation. La connexion se refait par lien courriel/DeltaChat
  sans perdre les données du compte, qui restent sur le serveur.

## 13. Conformance et tests

- Vecteurs JCS (RFC 8785) et FEP-8b32 (`eddsa-jcs-2022`).
- Tests unitaires : preuve (aller-retour, altération, mauvaise clé, contexte),
  signature HTTP (RSA), parsing des en-têtes.
- Vecteur officiel FEP-8b32 : signature et vérification identiques au vecteur.
- Tests d'intégration : WebFinger, acteur, publication signée, livraison vers
  une inbox mock avec vérification de la signature.
- Fédération entre deux instances du serveur : Follow/Accept, post public livré
  à l'inbox partagée puis distribué aux abonnés locaux.
- Interop : Mastodon 4.7 en Docker, scénarios S1–S7 de
  `docs/interop-report.md`.
- CI : `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test`,
  `cargo build --target wasm32-unknown-unknown` pour le futur cœur client.

## 14. Déploiement

- Un binaire + SQLite + Caddy (TLS). `compose.yaml` fourni dans `deploy/dev/`
  (Podman Compose par défaut, Docker Compose supporté).
- Le **443 public est terminé par un ingress externe** (hors application) ; le
  serveur écoute sur un port interne (`8080`/`8443`) et `base_url` est l'URL
  publique sans port. En production, nginx sert aussi la page de profil
  publique et la PWA `/`, et transmet `/.well-known/webfinger`, `/users/*`,
  `/ap/*`, `/inbox`, `/media/*` et `/api/*` au serveur (avec négociation
  `Accept` pour `/users/{nom}`).
- Configuration par variables d'environnement, validée au démarrage.
- Migrations embarquées (`sqlx::migrate!`) à terme ; dans l'implémentation actuelle, le schéma SQLite est
  créé et complété au démarrage (`CREATE TABLE IF NOT EXISTS`, `ensure_column`).
- Sauvegarde : snapshot SQLite + miroir des médias content-addressed.
- Supervision : `/health`, compteurs agrégés, pas de données personnelles.

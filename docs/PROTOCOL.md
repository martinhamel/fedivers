# Protocole fedivers — spec de travail (M0)

Statut : **brouillon de travail**, validé par le jalon M0. Les sections
marquées « M0 » décrivent ce que le code de `m0/` implémente réellement ;
les autres sont des décisions à figer en M1/M2.

## 1. Objectifs et non-objectifs

**Objectifs**

- Un compte ActivityPub standard, suivi par Mastodon et les autres serveurs du
  Fédivers, sans nouvelle communauté ni passerelle.
- L'identité et l'archive appartiennent à l'application. Le relais est
  remplaçable, éphémère et sans état métier.
- Inscription sans email ni mot de passe, récupération impossible (modèle
  chatmail), coût d'hébergement quasi nul.
- Messagerie privée chiffrée de bout en bout, y compris pour les médias.
- Zéro log d'IP, rétention courte, pas d'indexation côté relais.

**Non-objectifs (v1)**

- Plusieurs acteurs simultanés pour une même identité. ActivityPub ne le permet
  pas : un acteur = une URL = un domaine hôte. La mobilité se fait par `Move`.
- Un serveur entièrement sans état : la fédération exige une inbox joignable,
  une file de livraison et un cache de clés distantes.
- Le chiffrement des posts publics. Un post public est public : le relais, les
  abonnés et leurs serveurs le lisent et le conservent.
- Un client natif. La PWA est la cible ; un shell Tauri réutilisera le même
  cœur Rust si nécessaire.

## 2. Modèle de menace

Le relais peut :

- lire les posts publics, les adresses `to`/`cc`, les horaires et les tailles ;
- voir qui suit qui, et depuis quelle IP (même s'il ne la journalise pas) ;
- censurer, retarder ou supprimer des objets ;
- servir un document d'acteur falsifié à un serveur qui ne vérifie pas les
  preuves de contenu ;
- perdre son état (panne, purge, saisie).

Le relais ne peut pas :

- produire une preuve FEP-8b32 valide sans la clé Ed25519 de l'utilisateur ;
- lire les messages privés ou les médias chiffrés ;
- empêcher un serveur abonné de conserver une copie d'un post public ;
- empêcher l'utilisateur de repartir avec ses clés et son archive.

Conséquences assumées :

- la confidentialité des messages privés repose sur l'E2EE, pas sur le relais ;
- l'authenticité des posts publics est vérifiable par les serveurs qui
  implémentent FEP-8b32 (Mastodon ≥ 4.7) ; les plus anciens font confiance à la
  signature HTTP du relais ;
- la perte de la clé d'identité = perte du compte. Aucune récupération.

## 3. Identité et clés

Chaque compte possède **deux clés** :

| Clé | Algorithme | Détenteur | Usage |
|---|---|---|---|
| identité | Ed25519 | l'application | signer les objets et activités (FEP-8b32) |
| transport | RSA-2048, par acteur | le relais | signer les requêtes HTTP (HTTP Signatures) |

- L'identité est générée dans le client (WASM). Elle ne transite jamais en
  clair vers le relais.
- La clé de transport est générée par le relais à la création du compte. Elle
  est stockée chiffrée au repos en production (le relais M0 la garde en mémoire).
- Rotation : l'ancienne clé d'identité reste listée dans `assertionMethod` avec
  une date d'expiration, le temps que les caches expirent. Une preuve peut être
  répudiée en retirant la clé.
- Sauvegarde : export de la clé en base64 (implémenté dans la PWA) ; une
  sauvegarde chiffrée optionnelle (Argon2id + XChaCha20-Poly1305) ou un QR code
  reste prévu. Le relais M0 utilise un fichier de 32 octets en base64 (outil de
  test uniquement).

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

Le relais **refuse** une activité locale sans preuve valide. Il vérifie aussi la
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
| `Move` | oui | stockée, migration manuelle en v1 |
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
relais refuse un identifiant hors de son domaine.

## 7. API client

Authentification sans mot de passe :

1. `POST /api/auth/challenge` `{ "actor": "…" }` → `{ "nonce": "…" }`.
2. `POST /api/auth/session` `{ "actor": "…", "nonce": "…", "signature": "…" }`
   où la signature Ed25519 couvre `fedivers-auth:{actor}:{nonce}` →
   `{ "token": "…", "expiresAt": "…" }`.
3. `Authorization: Bearer {token}` pour les lectures.

La publication ne dépend pas du jeton : `POST /api/outbox` exige une preuve
FEP-8b32 valide. Un jeton volé permet de lire la file, pas de publier.

| Endpoint | Rôle |
|---|---|
| `POST /api/accounts` | créer un acteur (preuve de possession de la clé + PoW en production) |
| `POST /api/outbox` | publier une activité signée |
| `GET /api/inbox?since=…` | activités reçues (file non destructive, TTL) |
| `GET /api/outbox?since=…` | activités émises |
| `GET /api/timeline` | timeline d'accueil : outbox locale + première page des outbox suivies (cache 60 s) |
| `GET /api/thread?id=…` | fil complet d'un objet : ancêtres + objet + réponses |
| `GET /api/search?q=…` | recherche un compte par handle/URL ou nom local |
| `GET /api/profile?actor=…` | profil normalisé d'un acteur (nom, bio, avatar, bannière) |
| `GET /api/resolve?target=…` | résout un handle, une URL profil ou une URL d'acteur vers l'acteur canonique |
| `POST /api/media` | téléverse un avatar/bannière (10 Mo, PNG/JPEG/GIF/WebP) |
| `GET /media/{id}` | sert un média téléversé |
| `POST /api/pair/offer` | déposer un blob d'identité chiffré pour un autre appareil (jeton requis) |
| `GET /api/pair/{codeId}` | récupérer l'offre une seule fois (valable 10 min) |
| `GET /api/instance` | politique, rétention, quotas, difficulté PoW |
| `POST /api/media` | téléverser un blob (M2) |
| `GET /api/events` | WebSocket/SSE (M2) |

### 7.1 Profil et médias

Le profil est mis à jour par une activité `Update` signée dont l'objet `Person`
a le même `id` que l'acteur. Le relais n'accepte que `name`, `summary`, `icon`
et `image` ; l'activité est stockée et livrée aux abonnés. Les médias sont
stockés dans `/data/media`, servis par `GET /media/{id}` avec un type déduit
des octets. Les URLs d'avatar et de bannière sont incluses dans le document
acteur (`icon`, `image`).

### 7.2 Suivi et résolution d'acteur

`POST /api/outbox` attend un `Follow` signé dont `object` est l'identifiant
canonique de l'acteur. La PWA accepte un handle (`@user@domaine`), une URL
profil (`https://instance/@user`) ou une URL d'acteur ; elle appelle d'abord
`GET /api/resolve` qui utilise WebFinger puis le document ActivityPub signé.
Le relais résout aussi les anciennes entrées `following` non canoniques avant
de lire leur outbox.

### 7.3 Appairage multi-appareil

Le premier appareil génère un code de 80 bits (16 caractères base32, affiché
par groupes de 4) et calcule `codeId = SHA-256(code)`. Il chiffre la session
(`relay`, `actor`, clé Ed25519) avec Argon2id + XChaCha20-Poly1305, puis dépose
`{codeId, salt, nonce, ciphertext}` avec son jeton. Le second appareil calcule
le même `codeId`, récupère le blob une seule fois et le déchiffre avec le code.

- Le relais ne voit ni le code ni la clé en clair.
- TTL : 10 minutes, usage unique ; les offres sont en mémoire (éphémères).
- Le code n'est pas une phrase secrète persistante : il sert uniquement au
  transfert et peut être oublié ensuite.
- Chaque appareil obtient ensuite son propre jeton de session ; le relais ne
  lie pas les appareils entre eux.

En production, `POST /api/accounts` exige une preuve de travail : trouver un
nonce tel que `SHA-256(challenge || nonce)` ait 20 zéros de tête. Le relais M0
l'omet (outil de test).

## 8. Relais

- **Stockage** : SQLite en WAL, un seul binaire. Acteurs, abonnés, abonnements
  et activités sont persistés ; les timelines distantes sont un cache mémoire
  de 60 s.
- **Rétention** : objets et files 30 jours par défaut ; médias 30 jours ;
  compte inactif supprimé après 90 jours avec préavis.
- **Quotas** : 50 Mo par acteur (v1), taille d'objet 1 Mo, corps HTTP 2 Mo (médias de profil 10 Mo).
- **Purge** : tâche périodique, supprime objets expirés, médias orphelins,
  sessions et nonces expirés, entrées de rejeu.
- **Logs** : aucun IP, aucune URL d'inbox distante, aucun identifiant de
  session. Métriques agrégées uniquement (compteurs, tailles).
- **Modération** : le relais héberge du contenu public, donc il a des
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
- Les médias sont chiffrés avec une clé aléatoire ; le relais ne voit que des
  octets opaques et une taille.
- Le relais voit malgré tout l'expéditeur, les destinataires, l'heure et la
  taille. Aucun « sealed sender » en ActivityPub.

## 11. Portabilité

- **Move** : même paire de clés sur le nouveau relais, `alsoKnownAs` croisés,
  activité `Move` signée. Mastodon ≥ 4.2 migre les abonnés automatiquement.
- **Anciens posts** : leurs URLs restent celles de l'ancien relais. Mastodon en
  garde une copie ; l'archive locale les conserve. Un domaine personnel est la
  seule façon de les rendre réellement portables.
- **Sauvegardes** : le client peut déposer une archive chiffrée et les objets
  récents sur un relais secondaire, promouvable par `Move`. Pas de publication
  simultanée.
- **Domaine personnel** (hors v1) : `alice.example` en DNS vers le relais
  choisi ; l'URL de l'acteur devient indépendante du relais.

## 12. PWA

- Leptos (CSR) + Trunk, service worker minimal pour le cache et le push.
- IndexedDB : identité locale, objets, timeline, contacts, curseurs par
  relais, file d'envoi, médias.
- Synchronisation : deltas par relais, déduplication par identifiant d'objet,
  tombstones pour les `Delete`, pas de CRDT (les objets AP sont immuables).
- Hors ligne : composition et mise en file ; envoi au retour du réseau.
- Notifications : Web Push (VAPID) envoyé par le relais. iOS exige une PWA
  installée (16.4+). Le relais voit l'heure et la taille des notifications.
- Limites : iOS peut évincer le stockage d'un site non installé ; l'UX doit
  pousser à l'installation et à l'export de sauvegarde.

## 13. Conformance et tests

- Vecteurs JCS (RFC 8785) et FEP-8b32 (`eddsa-jcs-2022`).
- Tests unitaires : preuve (aller-retour, altération, mauvaise clé, contexte),
  signature HTTP (RSA), parsing des en-têtes.
- Vecteur officiel FEP-8b32 : signature et vérification identiques au vecteur.
- Tests d'intégration : WebFinger, acteur, publication signée, livraison vers
  une inbox mock avec vérification de la signature.
- Fédération entre deux instances du relais : Follow/Accept, post public livré
  à l'inbox partagée puis distribué aux abonnés locaux.
- Interop : Mastodon 4.7 en Docker, scénarios S1–S7 de
  `docs/interop-report.md`.
- CI : `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test`,
  `cargo build --target wasm32-unknown-unknown` pour le futur cœur client.

## 14. Déploiement

- Un binaire + SQLite + Caddy (TLS). `compose.yaml` fourni pour le M0
  (Podman Compose par défaut, Docker Compose supporté).
- Le **443 public est terminé par un ingress externe** (hors application) ; le
  relais écoute sur un port interne (`8080`/`8443`) et `base_url` est l'URL
  publique sans port.
- Configuration par variables d'environnement, validée au démarrage.
- Migrations embarquées (`sqlx::migrate!`) en M2.
- Sauvegarde : snapshot SQLite + miroir des médias content-addressed.
- Supervision : `/health`, compteurs agrégés, pas de données personnelles.

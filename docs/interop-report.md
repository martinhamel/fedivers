# Rapport d'interop — M0

Statut : **à remplir** après exécution du spike.

## Environnement

| Composant | Version | Notes |
|---|---|---|
| fedivers-spike | 0.1.0 | commit : |
| Mastodon | 4.7.x | image : `ghcr.io/mastodon/mastodon:v4.7.0` |
| Caddy | 2.x | CA locale, `mastodon.test` / `relay.test` |
| Rust | 1.99 | |

## Scénarios

| # | Scénario | Résultat | Détails |
|---|---|---|---|
| S1 | Mastodon suit `@alice@relay.test` | ☐ | Follow reçu, Accept renvoyé, abonnement visible |
| S2 | Alice publie via `/api/outbox` signé | ☐ | post visible, preuve FEP-8b32 acceptée |
| S3 | Réponse depuis Mastodon | ☐ | activité dans la file inbox |
| S4 | Preuve falsifiée | ☐ | rejetée par le relais et par Mastodon |
| S5 | Relais B suit Alice | ☐ | livraison croisée entre deux relais |
| S6 | `Move` vers un acteur du même keypair | ☐ | abonnés migrés |
| S7 | Audit réseau | ☐ | aucun log d'IP, en-têtes conformes |

## Ce qui passe

-

## Ce qui casse / écarts

-

## Décisions figées après le spike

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
| `cargo test` (16 unitaires + 4 API + 3 inbound + 1 fédération deux relais) | ✅ |
| Vecteur officiel FEP-8b32 — signature | ✅ `proofValue` identique au vecteur |
| Vecteur officiel FEP-8b32 — vérification | ✅ |
| Fédération réelle entre deux relais (Follow/Accept, post public via inbox partagée) | ✅ |
| Smoke CLI : keygen → register → post → actor → inbox | ✅ (`scripts/smoke.sh`) |
| Build release | ✅ |
| Interop Mastodon 4.7 réelle | ⏳ à exécuter (Docker et openssl absents de l'environnement de développement) |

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
  `host-gateway` (le compose le configure).

### Points à valider avec Mastodon

- S1 à S7 ci-dessus.
- `Move` : `alsoKnownAs` croisés et migration des abonnés.
- Comportement des versions < 4.7 (repli sur la signature HTTP du relais).
- **RFC 9421** : Mastodon 4.7 tente d'abord Cavage, puis RFC 9421 si la réponse
  est 400/401. Le spike ne vérifie que Cavage ; si Cavage échoue, le retry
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


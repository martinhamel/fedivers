# Déploiement serveur — fedivers.veloinfo.quebec

Cible : `fedora@veloinfo.quebec` (Fedora 38, nginx 1.26, Docker, certbot,
`sudo` sans mot de passe).
Le serveur fedivers tourne dans un conteneur sur `127.0.0.1:8443`. Le nginx de l'hôte
termine le TLS sur `fedivers.veloinfo.quebec` et proxifie vers ce port.

```
Internet
   │ https://fedivers.veloinfo.quebec (443)
   ▼
nginx hôte (veloinfo.quebec, keycloak, matomo…)
   ├─ /users/{nom} (navigateur) ──► fedivers-profile.html (statique)
   ├─ / (PWA), /users/* (ActivityPub), /api/*, /ap/*, /inbox, /media/*
   │                                 └─ proxy_pass http://127.0.0.1:8443
   ▼
conteneur fedivers-server (SQLite WAL dans le volume fedivers-data)
```

Pourquoi **8443** : SELinux est en mode *enforcing* et `http_port_t` contient
`8443` (mais pas `8080`). Le booléen `httpd_can_network_connect` est aussi à
`on`, mais on reste sur un port explicitement autorisé.

## 1. Construire et transférer l'image

En local (Podman) :

```sh
podman build -f Dockerfile -t fedivers-server:latest .
podman save --format docker-archive fedivers-server:latest | \
  ssh fedora@veloinfo.quebec 'docker load && docker tag localhost/fedivers-server:latest fedivers-server:latest'
```

Remarque : `podman save` exporte le nom `localhost/fedivers-server:latest` ; il
faut le retaguer en `fedivers-server:latest` sur le serveur avant de lancer
`run-server.sh` (qui utilise `IMAGE=fedivers-server:latest`).

## 2. Environnement et démarrage

```sh
scp deploy/server/server.env.example fedora@veloinfo.quebec:~/fedivers/server.env
scp deploy/server/run-server.sh fedora@veloinfo.quebec:~/fedivers/
ssh fedora@veloinfo.quebec 'chmod +x ~/fedivers/run-server.sh && ~/fedivers/run-server.sh'
```

Vérification locale au serveur :

```sh
ssh fedora@veloinfo.quebec 'curl -fsS http://127.0.0.1:8443/health; echo'
```

Le conteneur est `--read-only` avec `--tmpfs /tmp` et `FEDIVERS_DATA_DIR=/data`.
SQLite écrit `/data/relay.db` dans le volume Docker `fedivers-data` :
acteurs, clés Ed25519 publiques (`identity`) et privées serveur
(`identity_secret`), clés RSA de transport, abonnés, following, activités
outbox/inbox, profils d'abonnés (`follower_profiles`), cache d'objets distants
(`remote_objects`), correspondances d'anciennes URLs (`legacy_objects`),
aperçus Open Graph (`link_previews`), sessions serveur (`sessions`) et cache
des discussions (`thread_cache`, TTL 7 jours). Un
`docker restart` conserve tout ; seuls les challenges et le cache mémoire des
timelines/acteurs distants sont éphémères. En production, `FEDIVERS_RETENTION_SECS=3153600000` (100
ans) dans `~/fedivers/server.env`.

Migration des comptes existants : au démarrage, si `actors.identity_secret`
est vide, le serveur cherche `/data/{utilisateur}.identity.key` (base64 de la
graine Ed25519) et vérifie qu'elle correspond à la clé publique `identity` ;
sinon il génère une nouvelle clé. Pour conserver la clé publique et les
signatures historiques de `martin_hamel`, `nouveautes` et `alice`, déposer
leurs fichiers dans le volume avant le premier démarrage du nouveau binaire :

```sh
cat ~/.fedivers/martin_hamel.key |   ssh fedora@veloinfo.quebec 'sudo tee /var/lib/docker/volumes/fedivers-data/_data/martin_hamel.identity.key >/dev/null'
```

(Idem pour `nouveautes.identity.key` et `alice.identity.key`.) Après migration,
la clé privée est dans SQLite ; les fichiers ne servent qu'à l'import initial.

## Persistance et sauvegarde

Le volume `fedivers-data` contient `/data/relay.db` (WAL), les médias dans
`/data/media` et les clés RSA de transport `*.transport.pem`. Vérification :

```sh
ssh fedora@veloinfo.quebec 'docker restart fedivers-server'
curl -fsS https://fedivers.veloinfo.quebec/users/alice/followers
curl -fsS https://fedivers.veloinfo.quebec/users/alice/outbox
```

Sauvegarde à froid :

```sh
ssh fedora@veloinfo.quebec \
  'docker run --rm -v fedivers-data:/data -v /home/fedora:/backup alpine \
     tar czf /backup/relay-data.tgz -C /data .'
```

## PWA `/`

Build local :

```sh
./scripts/build-web.sh
```

Déploiement du bundle (statique + `pkg/`) :

```sh
rsync -az web-dist/ fedora@veloinfo.quebec:~/fedivers/web/
ssh fedora@veloinfo.quebec '
  sudo rm -rf /usr/share/nginx/html/app &&
  sudo cp -a ~/fedivers/web /usr/share/nginx/html/app &&
  sudo restorecon -R /usr/share/nginx/html/app
'
```

Le vhost sert la PWA à la racine `/` et redirige l'ancienne URL `/app` (ainsi
que `/app/*`) vers `/` :

```nginx
location = /app { return 301 /$is_args$args; }
location ^~ /app/ { rewrite ^/app/(.*)$ /$1 permanent; }
location = / {
    root /usr/share/nginx/html/app;
    try_files /index.html =404;
}
location ^~ /pkg/ {
    root /usr/share/nginx/html/app;
    try_files $uri =404;
}
```

L'ancien service worker de scope `/app/` est remplacé par
`deploy/server/nginx/fedivers-app-kill-sw.js` (copié dans
`/usr/share/nginx/html/app-sw.js` via `location = /app/sw.js`) : il vide les
caches, redirige les onglets ouverts vers `/` et se désinscrit.

`/etc/nginx/mime.types` sert déjà `application/wasm`. Tests :

```sh
curl -sSI https://fedivers.veloinfo.quebec/ | head -3
curl -sSI https://fedivers.veloinfo.quebec/app/ | head -3
curl -sSI https://fedivers.veloinfo.quebec/pkg/fedivers_web_bg.wasm | head -3
```

PWA : <https://fedivers.veloinfo.quebec/>. Le compte et ses clés de
signature sont sur le serveur ; la PWA ne conserve qu'un jeton de session.
La connexion se fait par lien DeltaChat/courriel :

1. La PWA demande un lien (`POST /api/auth/email/request`) ; le message
   contient le lien `/confirm.html?email_login=<jeton>` **et** le code de
   confirmation à 6 chiffres. Les anciens liens `/app/confirm.html` et
   `/app/?email_login=…` redirigent vers les nouveaux chemins.
2. La page autonome `confirm.html` (servie depuis `/confirm.html`, ignorée
   par le cache du service worker) confirme auprès du serveur. Elle écrit
   `{email, actor, purpose, token}` dans
   `localStorage["fedivers-email-confirmed-<jeton>"]`, retire
   `fedivers-email-pending`, puis se ferme. Sur un autre appareil, elle demande
   le code du message.
3. La fenêtre d'origine (qui a mémorisé `fedivers-email-pending`) poll
   `localStorage` toutes les 600 ms et ouvre la session (acteur + jeton de
   24 h) ; aucune clé privée n'est stockée dans le navigateur et aucun
   WebSocket n'est utilisé.

Le champ « Rechercher un compte » accepte un handle (`@user@instance`), une
URL de profil ou un nom local ; le serveur résout l'acteur canonique avant
d'envoyer le `Follow`. Les avatars et bannières (10 Mo max) sont stockés dans
le volume `/data/media` et servis par nginx via `GET /media/…`. Le profil est
dans SQLite ; les autres appareils le rafraîchissent au focus et toutes les
15 s. « Se déconnecter » retire la session du navigateur ; le compte reste sur
le serveur et se reconnecte par un nouveau lien. Le build génère `sw.js` avec
une version de cache dérivée du wasm : ne pas éditer `sw.js` à la main.

## 3. nginx — bootstrap HTTP

Le `nginx.conf` de Fedora inclut `/etc/nginx/conf.d/*.conf`.

```sh
scp deploy/server/nginx/fedivers.veloinfo.quebec.http.conf \
  fedora@veloinfo.quebec:/tmp/fedivers.veloinfo.quebec.conf
ssh fedora@veloinfo.quebec '
  sudo cp /tmp/fedivers.veloinfo.quebec.conf /etc/nginx/conf.d/fedivers.veloinfo.quebec.conf &&
  sudo nginx -t && sudo systemctl reload nginx
'
```

Test HTTP sans DNS, en envoyant le `Host` :

```sh
ssh fedora@veloinfo.quebec \
  'curl -fsS -H "Host: fedivers.veloinfo.quebec" http://127.0.0.1/health; echo'
```

Le vhost a `access_log off` (le serveur ne journalise pas les IP ; on évite que
nginx le fasse à sa place).

### Page d'accueil

`/` sert désormais la PWA (voir plus haut) ; `/app` et `/app/*` redirigent vers
`/`. `deploy/server/nginx/fedivers-index.html` ne sert plus que de page de
secours pour la configuration HTTP de bootstrap ACME.

### Page publique de profil

`/users/{nom}` sert `fedivers-profile.html` aux navigateurs (si l'en-tête
`Accept` demande `text/html` sans `application/activity+json` ni
`application/ld+json`). Les clients ActivityPub reçoivent toujours le JSON du
serveur. La page lit l'acteur, son outbox, et les endpoints publics :

- `/api/public/followers?username=…` — abonnés enrichis depuis SQLite ;
- `/api/public/thread?id=…` — contexte/ancêtres des discussions, avec
  rattachement aux nouvelles locales via `legacy_objects` ;
- `/api/public/preview?url=…` — aperçus Open Graph/Twitter, mis en cache dans
  `link_previews`.

Installer la page et la conf nginx :

```sh
scp deploy/server/nginx/fedivers-profile.html \
    deploy/server/nginx/fedivers.veloinfo.quebec.conf \
    fedora@veloinfo.quebec:/tmp/
ssh fedora@veloinfo.quebec '
  sudo cp /tmp/fedivers-profile.html /usr/share/nginx/html/fedivers-profile.html &&
  sudo cp /tmp/fedivers.veloinfo.quebec.conf /etc/nginx/conf.d/fedivers.veloinfo.quebec.conf &&
  sudo nginx -t && sudo systemctl reload nginx
'
```

Vérification :

```sh
# navigateur : HTML
curl -sSI -H 'Accept: text/html' https://fedivers.veloinfo.quebec/users/nouveautes | head -3
# Mastodon / ActivityPub : JSON (même si text/html;q=0.1 est présent)
curl -sSI -H 'Accept: application/ld+json; profile="https://www.w3.org/ns/activitystreams", application/activity+json, text/html;q=0.1' \
  https://fedivers.veloinfo.quebec/users/nouveautes | head -3
```

## 4. DNS et certificat

Quand `fedivers.veloinfo.quebec` pointe vers l'IP du serveur :

```sh
getent hosts fedivers.veloinfo.quebec
```

Puis :

```sh
scp deploy/server/certbot.sh fedora@veloinfo.quebec:~/fedivers/
ssh fedora@veloinfo.quebec 'chmod +x ~/fedivers/certbot.sh && ~/fedivers/certbot.sh'
```

Le compte certbot existe déjà (sans email) ; le script utilise le webroot
`/usr/share/nginx/html`, servi par le bloc ACME de la conf HTTP. Le timer
`snap.certbot.renew.timer` renouvellera le certificat.

Installer ensuite la conf TLS :

```sh
scp deploy/server/nginx/fedivers.veloinfo.quebec.conf \
  fedora@veloinfo.quebec:/tmp/fedivers.veloinfo.quebec.conf
ssh fedora@veloinfo.quebec '
  sudo cp /tmp/fedivers.veloinfo.quebec.conf /etc/nginx/conf.d/fedivers.veloinfo.quebec.conf &&
  sudo nginx -t && sudo systemctl reload nginx
'
```

## 5. Créer l'acteur public

Depuis ta machine (le certificat public est déjà de confiance) :

```sh
cargo run -p fedivers-server --bin fedivers -- keygen \
  --out ~/.fedivers-alice.key
cargo run -p fedivers-server --bin fedivers -- register \
  --relay https://fedivers.veloinfo.quebec --username alice \
  --key ~/.fedivers-alice.key
```

Puis :

```sh
curl -fsS 'https://fedivers.veloinfo.quebec/.well-known/webfinger?resource=acct:alice@fedivers.veloinfo.quebec'
curl -fsS https://fedivers.veloinfo.quebec/users/alice
```

Suivre `@alice@fedivers.veloinfo.quebec` depuis Mastodon.

> **Sécurité** : l'inscription est ouverte et sans PoW. Pour un test public,
> on peut restreindre `POST /api/accounts` à ton IP dans nginx, ou accepter le
> risque. Le serveur ne journalise pas les IP ; nginx a `access_log off` sur ce
> vhost.

## Arrêt / mise à jour

```sh
ssh fedora@veloinfo.quebec 'docker restart fedivers-server'
ssh fedora@veloinfo.quebec 'docker logs --tail 50 fedivers-server'
```

Mise à jour de l'image : reconstruire en local, `podman save | ssh docker load`,
retaguer `localhost/fedivers-server:latest` en `fedivers-server:latest`, puis
`~/fedivers/run-server.sh` (il remplace le conteneur sans toucher au volume).
Mettre aussi à jour `fedivers-profile.html` si la page statique a changé.

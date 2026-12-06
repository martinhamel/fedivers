# Déploiement serveur — fedivers.veloinfo.quebec

Cible : `fedora@veloinfo.quebec` (Fedora 38, nginx 1.26, Docker, certbot,
`sudo` sans mot de passe).
Le relais M0 tourne dans un conteneur sur `127.0.0.1:8443`. Le nginx de l'hôte
termine le TLS sur `fedivers.veloinfo.quebec` et proxifie vers ce port.

```
Internet
   │ https://fedivers.veloinfo.quebec (443)
   ▼
nginx hôte (veloinfo.quebec, keycloak, matomo…)
   │ proxy_pass http://127.0.0.1:8443
   ▼
conteneur fedivers-m0 (M0, en mémoire)
```

Pourquoi **8443** : SELinux est en mode *enforcing* et `http_port_t` contient
`8443` (mais pas `8080`). Le booléen `httpd_can_network_connect` est aussi à
`on`, mais on reste sur un port explicitement autorisé.

## 1. Construire et transférer l'image

En local (Podman) :

```sh
podman build -f m0/Dockerfile -t fedivers-m0:latest .
podman save --format docker-archive fedivers-m0:latest | \
  ssh fedora@veloinfo.quebec 'docker load'
```

Si l'image existe déjà (`podman images | grep fedivers-m0_m0`) :

```sh
podman tag localhost/fedivers-m0_m0:latest fedivers-m0:latest
podman save --format docker-archive fedivers-m0:latest | \
  ssh fedora@veloinfo.quebec 'docker load'
```

## 2. Environnement et démarrage

```sh
scp deploy/server/m0.env.example fedora@veloinfo.quebec:~/fedivers/m0.env
scp deploy/server/run-m0.sh fedora@veloinfo.quebec:~/fedivers/
ssh fedora@veloinfo.quebec 'chmod +x ~/fedivers/run-m0.sh && ~/fedivers/run-m0.sh'
```

Vérification locale au serveur :

```sh
ssh fedora@veloinfo.quebec 'curl -fsS http://127.0.0.1:8443/health; echo'
```

Le conteneur est `--read-only` avec `--tmpfs /tmp` et `M0_DATA_DIR=/data`.
SQLite écrit `/data/relay.db` dans le volume Docker `fedivers-m0-data` :
acteurs, abonnés, following, outbox/inbox. Un `docker restart` conserve tout ;
seules les sessions et challenges sont éphémères.

## Persistance et sauvegarde

Le volume `fedivers-m0-data` contient `/data/relay.db` (WAL) et la clé RSA de
transport. Vérification :

```sh
ssh fedora@veloinfo.quebec 'docker restart fedivers-m0'
curl -fsS https://fedivers.veloinfo.quebec/users/alice/followers
curl -fsS https://fedivers.veloinfo.quebec/users/alice/outbox
```

Sauvegarde à froid :

```sh
ssh fedora@veloinfo.quebec \
  'docker run --rm -v fedivers-m0-data:/data -v /home/fedora:/backup alpine \
     tar czf /backup/relay-data.tgz -C /data .'
```

## PWA `/app/`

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

Le vhost contient déjà :

```nginx
location = /app { return 301 /app/; }
location /app/ {
    root /usr/share/nginx/html;
    try_files $uri $uri/ /app/index.html;
    access_log off;
}
```

`/etc/nginx/mime.types` sert déjà `application/wasm`. Tests :

```sh
curl -sSI https://fedivers.veloinfo.quebec/app/ | head -3
curl -sSI https://fedivers.veloinfo.quebec/app/pkg/fedivers_web_bg.wasm | head -3
```

PWA : <https://fedivers.veloinfo.quebec/app/>. L’onglet « J’ai déjà une
identité » permet d’importer une clé existante (celle d’Alice par exemple).
Le champ « Rechercher un compte » accepte un handle (`@user@instance`), une
URL de profil ou un nom local ; le relais résout l’acteur canonique avant
d’envoyer le `Follow`. Les avatars et bannières (10 Mo max) sont stockés dans le volume
`/data/media` et servis par nginx via `GET /media/…`. Le profil est dans
SQLite ; les autres appareils le rafraîchissent au focus et toutes les 60 s.
La clé est conservée dans IndexedDB sans phrase secrète (modèle Delta Chat) ;
le bouton « Exporter la clé » produit une sauvegarde. « Ajouter un appareil »
génère un code éphémère (10 min, usage unique) à saisir sur le second client.
Le build génère `sw.js` avec une version de cache dérivée du wasm : ne pas
éditer `sw.js` à la main.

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

Le vhost a `access_log off` (le relais ne journalise pas les IP ; on évite que
nginx le fasse à sa place).

### Page d'accueil

`/` sert `deploy/server/nginx/fedivers-index.html` (page statique minimale, sans
frontend). Le relais M0 n'a pas encore de client web : la PWA arrive en M4.
Mise à jour :

```sh
scp deploy/server/nginx/fedivers-index.html fedora@veloinfo.quebec:/tmp/
ssh fedora@veloinfo.quebec \
  'sudo cp /tmp/fedivers-index.html /usr/share/nginx/html/fedivers-index.html'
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
cargo run -p fedivers-m0 --bin fedivers-m0-cli -- keygen \
  --out ~/.fedivers-alice.key
cargo run -p fedivers-m0 --bin fedivers-m0-cli -- register \
  --relay https://fedivers.veloinfo.quebec --username alice \
  --key ~/.fedivers-alice.key
```

Puis :

```sh
curl -fsS 'https://fedivers.veloinfo.quebec/.well-known/webfinger?resource=acct:alice@fedivers.veloinfo.quebec'
curl -fsS https://fedivers.veloinfo.quebec/users/alice
```

Suivre `@alice@fedivers.veloinfo.quebec` depuis Mastodon.

> **Sécurité M0** : l'inscription est ouverte et sans PoW. Pour un test public,
> on peut restreindre `POST /api/accounts` à ton IP dans nginx, ou accepter le
> risque. Le relais ne journalise pas les IP ; nginx a `access_log off` sur ce
> vhost.

## Arrêt / mise à jour

```sh
ssh fedora@veloinfo.quebec 'docker restart fedivers-m0'
ssh fedora@veloinfo.quebec 'docker logs --tail 50 fedivers-m0'
```

Mise à jour de l'image : reconstruire en local, `podman save | ssh docker load`,
puis `~/fedivers/run-m0.sh` (il remplace le conteneur).

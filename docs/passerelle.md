# Passerelle mobile et proxy existant

Le fichier [live.yaml](../deploy/live.yaml) réunit trois services sous Linux. Le relais écoute sur la boucle locale au port 8787 pour la signalisation, la passerelle au port 8790 pour les conversations. Nginx termine TLS sur le port 8443. Les ports UDP restent les mêmes que pour [l’installation simple](exploitation.md). Ne lance pas Caddy en parallèle.

## Préparer le serveur

Dans `/opt/penelope-relay`, place les fichiers `live.yaml`, `nginx.conf`, `edge-cert.sh` et les binaires Linux `penelope-relay`, `companion` et `penelope-sync`. Les deux premiers proviennent de `cargo build --release --locked --bins` dans ce dépôt. Le troisième vient du [moteur](https://github.com/edouard-claude/penelope). Choisis des binaires adaptés à l’architecture du VPS.

- Renseigne `PUBLIC_IPV4` dans un fichier privé `.env` du répertoire de déploiement.
- Crée deux secrets indépendants dans `admin` et `mobile`, chacun avec 32 octets aléatoires encodés en hexadécimal et un mode 600. Le Mac les utilise pour la signalisation et l’enregistrement de l’appareil.
- Prépare le [journal NATS](https://github.com/edouard-claude/penelope/blob/main/docs/sync.md) et ses certificats. Délivre à la passerelle une identité NATS dédiée `gateway`. Le montage en lecture seule `/opt/penelope-sync/secrets/gateway` contient `gateway.crt`, `gateway.key` et `ca.crt`. Le fichier privé `sync.env` de mode 600 contient les affectations `PENELOPE_SYNC_KEY`, `PENELOPE_MAC_PUBLIC` et `PENELOPE_SYNC_LEGACY_THROUGH` du [guide de migration du moteur](https://github.com/edouard-claude/penelope/blob/main/docs/sync.md). Utilise la même borne de migration que sur le Mac et vérifie la clé publique du Mac hors bande. La clé privée de signature reste sur le Mac. N’y redéfinis pas les paramètres NATS. La passerelle ne requiert aucune clé OpenRouter.
- Crée le répertoire `tls`. Définis `RELAY_CERT_DIR` avec le chemin absolu du répertoire contenant `fullchain.pem` et `privkey.pem` pour ton domaine. Exécute `./edge-cert.sh` avant le premier démarrage et après chaque renouvellement, avec la même variable.

```sh
cd /opt/penelope-relay
docker compose -f live.yaml config --quiet
docker compose -f live.yaml up -d
```

## Séparation des accès

`/v1/device` enregistre une seule identité de téléphone. Un corps vide avec le jeton d’administration de la passerelle révoque cette identité. `/v1/sync` refuse les autres identités. Le service TURN ne monte ni la clé du journal ni le fichier d’enregistrement du téléphone.

Garde les clés, le volume de données et les certificats hors du dépôt. Pour contrôler la configuration, utilise `config --quiet` afin de ne pas afficher les valeurs développées.

## Migration depuis le certificat du worker

1. Configure les permissions de l’identité NATS `gateway` et son renouvellement côté moteur. Délivre le certificat avant de changer le montage. Le worker conserve son certificat `vps`.
2. Conserve le nom du projet Compose `penelope-relay` et le volume `penelope-relay_data`. Une seule instance de la passerelle doit monter ce volume. Il contient le fichier `/data/device` et la réplique SQLite `/data/ui.sqlite`. Vérifie ce montage avec `docker inspect --format '{{range .Mounts}}{{.Destination}} {{.Name}}{{println}}{{end}}' penelope-relay-companion-1`.
3. Recrée uniquement `companion` après avoir installé le binaire compatible de Sync. Vérifie une synchronisation en lecture depuis le téléphone. Le transport accepte une enveloppe de 98 304 octets au plus et transmet le corps tel quel au moteur. L’autorisation HTTP et la validation des signatures par le moteur sont distinctes.

Une nouvelle inscription de la même identité retourne 204. Une identité différente obtient 409 tant qu’une révocation explicite n’a pas été confirmée. En cas de 409, vérifie l’appareil associé avant toute révocation. Un état illisible ou mal formé bloque le démarrage. Ne supprime pas le volume pour contourner ce contrôle.

## Rotation des jetons du relais

Le jeton `admin` commande la signalisation et `mobile` l’inscription du téléphone. Planifie la rotation hors appel. Prépare deux valeurs indépendantes de 32 octets aléatoires en hexadécimal, dans des fichiers privés de mode 600. Ne place aucune valeur dans une ligne de commande ou l’historique du terminal.

- Prépare la même paire sur le Mac et sur le VPS via un canal authentifié. Garde les anciens fichiers en lieu privé pendant la vérification.
- Mets à jour les fichiers `relay/admin` et `relay/mobile` du répertoire PenelopeSync sur le Mac, ainsi que le jeton propriétaire de l’association mémorisée par Voix. Préserve la clé de l’appareil et le secret d’appairage.
- Sur le VPS, remplace les fichiers par renommage dans le même répertoire, puis lance `docker compose -f live.yaml up -d --no-deps --force-recreate relay companion`. Un simple redémarrage peut conserver le montage du fichier précédent.
- Relance Voix et vérifie la reconnexion ainsi que la consultation d’un fil existant. Le jeton du téléphone et les certificats NATS restent inchangés. En cas d’échec, rétablis les anciennes valeurs aux deux extrémités et recrée les deux conteneurs. Après vérification, supprime les copies transitoires.

## Surveillance

Les processus Rust comptent les réponses 401, 409, 429 et 503. Ils écrivent un cumul par code aux puissances de deux puis tous les 1 024 refus. Les compteurs repartent à zéro après redémarrage. Nginx journalise les refus 429 de son propre limiteur. Ces événements ne contiennent ni jeton, ni corps de requête, ni adresse IP. Le délai d’arrêt de 25 secondes laisse terminer les requêtes en cours, bornées à 14 secondes pour le sous-processus de synchronisation.

## Opération non confirmée

Un 503 ne confirme ni inscription ni révocation. Le Mac garde la même demande et
réessaie jusqu’au 204, ou demande une révocation explicite avec un corps vide.
Après écriture de l’intention, la passerelle suspend les synchronisations et
refuse toute inscription incompatible. Au redémarrage, la présence de
`device.pending` maintient la suspension, même si `device` contient encore
l’ancienne identité. Seule la confirmation durable lève cette suspension.
Ne jamais restaurer manuellement l’ancienne clé.

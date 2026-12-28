<img align="right" src="docs/assets/penelope.png" width="80" height="80" alt="">

# Pénélope Relay

[![CI](https://github.com/edouard-claude/penelope-relay/actions/workflows/ci.yml/badge.svg)](https://github.com/edouard-claude/penelope-relay/actions/workflows/ci.yml)
[![Licence MIT](https://img.shields.io/badge/licence-MIT-9876ff)](LICENSE)
[![Rust 2024](https://img.shields.io/badge/Rust-2024-272438)](Cargo.toml)

**Parler à Pénélope en 5G, même quand le Mac est derrière une box.**

Le Mac et l’iPhone se retrouvent grâce à un petit serveur Rust que tu héberges sur ton VPS. Ils essaient de communiquer directement. Si le réseau bloque ce trajet, TURN relaie les paquets WebRTC. Le Mac n’a besoin d’aucun port entrant ouvert sur Internet.

[Installer](#installation) · [Exploitation](docs/exploitation.md) · [Passerelle mobile](docs/passerelle.md) · [Sync](https://github.com/edouard-claude/penelope/blob/main/docs/sync.md) · [Moteur](https://github.com/edouard-claude/penelope) · [Apps Mac et iOS](https://github.com/edouard-claude/penelope-ui)

## Quel service héberger sur le VPS ?

Ce dépôt fournit deux binaires. Tu peux installer le relais seul pour la voix, puis ajouter la passerelle pour le chat partagé.

| Service | Rôle |
| --- | --- |
| [`penelope-relay`](docs/exploitation.md) | Met en relation les [apps Mac et iPhone](https://github.com/edouard-claude/penelope-ui) par signalisation WebRTC et STUN. TURN relaie les paquets si nécessaire. |
| [`companion`](docs/passerelle.md) | Expose la passerelle HTTPS du journal à l’iPhone. Elle utilise [`penelope-sync`](https://github.com/edouard-claude/penelope/tree/main/crates/penelope-sync), fourni par le [dépôt du moteur](https://github.com/edouard-claude/penelope). |

Pour le chat, [installe également NATS JetStream et les workers Sync](https://github.com/edouard-claude/penelope/blob/main/docs/sync.md#installation-du-vps). Le Mac répond en priorité. Le worker du VPS peut prendre le relais via OpenRouter pendant son absence. Le Mac relit les échanges à son retour.

## Du QR code au premier appel

1. Depuis le Mac, configure le relais dans Pénélope Voix et affiche le QR code.
2. Scanne-le sur l’iPhone dans les deux minutes. Le téléphone garde son identité pour les connexions suivantes.
3. Coupe le Wi-Fi de l’iPhone et lance une conversation. La signalisation retrouve le Mac, puis WebRTC choisit le trajet disponible.

| Composant | Rôle | Quand intervient-il ? |
| --- | --- | --- |
| [Signalisation WSS](src/main.rs) | Met en relation un Mac et un iPhone | Connexion et reconnexion |
| [STUN](src/media.rs) | Aide chaque appareil à découvrir son adresse publique | Recherche du trajet |
| [TURN](src/media.rs) | Relaie les paquets chiffrés | Trajet direct indisponible |
| [Passerelle mobile](src/bin/companion.rs) | Donne accès aux conversations partagées | Installation optionnelle avec Pénélope Sync |

## Installation

Prévois un VPS Linux, Docker Compose, OpenSSL, une IPv4 publique et un domaine pointant vers cette adresse. Ouvre **TCP 80 et 443**, **UDP 3478 et 49160–49223**. Remplace les deux valeurs d’exemple avant d’exécuter le script.

```sh
git clone https://github.com/edouard-claude/penelope-relay.git
cd penelope-relay
./deploy/configure.sh voix.example.org 203.0.113.10
docker compose --profile tls up -d --build
curl --fail https://voix.example.org/health
```

Une réponse `ok` confirme que le point d’entrée HTTPS répond. Le test d’appel depuis un autre réseau vérifie le trajet audio. Le script crée un fichier privé `.env` sans écraser une configuration existante. Transfère uniquement le domaine et la valeur de `PENELOPE_ADMIN` vers Pénélope Voix sur ton Mac.

Si un reverse proxy occupe déjà les ports 80 et 443, suis le [guide d’exploitation](docs/exploitation.md). Pour héberger aussi le journal partagé, consulte la [configuration avec passerelle](docs/passerelle.md).

## Ce qui passe par le VPS

Le relais voit les adresses réseau, les horaires et le volume du trafic. WebRTC chiffre les échanges entre appareils. La passerelle optionnelle accède aux conversations synchronisées et demande donc un niveau de confiance supplémentaire.

Le relais vocal requiert un Mac éveillé. Les réseaux qui bloquent UDP peuvent empêcher l’appel. Le traitement de secours des messages relève de [Pénélope Sync](https://github.com/edouard-claude/penelope/blob/main/docs/sync.md).

## Développer

```sh
cargo fmt --all --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

Le [guide de test](docs/exploitation.md#tests) décrit la recette avec les deux clients. Pour signaler un problème, retire des journaux les jetons, QR codes, adresses personnelles et en-têtes d’authentification.

## Licence

[MIT](LICENSE) · Edouard CLAUDE

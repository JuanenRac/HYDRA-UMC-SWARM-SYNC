<!-- =============================================================================
HYDRA-UMC-SWARM-SYNC - CRDT state reconciliation for the swarm
Copyright (C) JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
GPL-3.0-or-later - see LICENSE
============================================================================= -->

<p align="center">
  <img src="images/HYDRA_UMC_BANNER.svg" alt="HYDRA-UMC-SWARM-SYNC banner" width="100%">
</p>

# 🐝 HYDRA-UMC-SWARM-SYNC

<p align="center"><a href="README.md">🇺🇸 English</a> | <a href="README_spa.md">🇪🇸 Español</a> | 🇫🇷 <b>Français</b> | <a href="README_ita.md">🇮🇹 Italiano</a> | <a href="README_deu.md">🇩🇪 Deutsch</a> | <a href="README_zho.md">🇨🇳 简体中文</a> | <a href="README_jpn.md">🇯🇵 日本語</a> | <a href="README_por.md">🇵🇹 Português</a></p>

### 📡 Réconciliation d'état par CRDT & synchronisation multi-nœuds

<p align="center">
  <img src="https://img.shields.io/badge/License-GPL%203.0--or--later-blue.svg" alt="GPL 3.0 or later">
  <img src="https://img.shields.io/badge/Protocol-CRDT%20%2F%20Lamport-orange.svg" alt="Protocol">
  <img src="https://img.shields.io/badge/Tests-257%20passing-2ea44f.svg" alt="Tests">
  <img src="https://img.shields.io/badge/Version-0.2.4-0f6cbd.svg" alt="Version">
  <img src="https://img.shields.io/badge/Maturity-functional-0F6CBD.svg" alt="Maturity">
</p>

---

> **État de la sûreté et de la cybersécurité :** cet écosystème n'est pas un système de sécurité certifié. Il n'existe pas encore de chaîne d'E-STOP matérielle, ni de limites ou de verrouillages imposés par le firmware; des commandes de mouvement n'ont déplacé de vraies machines que sur une imprimante 3D et une machine de placement (pick and place), pas sur une CNC ni un laser, et aucun arrêt ici n'est une fonction de sécurité ; les images de firmware sont contrôlées par CRC-32 et une signature Ed25519, et une compilation de version refuse les clés de développement publiées (les chargeurs d'URTC derrière le relais n'utilisent plus de clé partagée : la carte principale vérifie un enregistrement Ed25519 contre une table de clés publiques, et une carte d'extension n'installe une image que si la carte principale lui a confirmé cette image exacte) ; TLS et TLS mutuel sont optionnels et désactivés par défaut ; aucune carte propre n'a encore été assemblée ni testée. Lisez la [base de sécurité](https://github.com/JuanenRac/HYDRA-UMC-DOCS/blob/main/docs/SECURITY_BASELINE.md) et le [modèle de menaces](https://github.com/JuanenRac/HYDRA-UMC-DOCS/blob/main/docs/THREAT_MODEL.md) avant de vous fier à une affirmation d'ici pour la sécurité d'une personne.

---

## 📋 En un coup d'œil

| | |
|---|---|
| Version | `0.2.4` |
| Maturité | Fonctionnel |
| Tests | 257 (`cargo test`) |
| Technologie | Rust / CRDT (LWW-Element-Map) / Lamport logical clock / JSON/HTTP |
| Cible | Le Raspberry Pi CM5 d'une cellule HYDRA-UMC |
| Sur matériel réel | Simulé seulement : testé avec des émulateurs, des doubles de test ou des simulateurs ; aucune exécution sur du matériel réel n'est consignée pour cette version |

**Aller à :** [Présentation](#-présentation) · [Architecture](#-architecture) · [Sécurité et protection](#-sécurité-et-protection) · [Configuration](#-configuration) · [Démarrage rapide](#-démarrage-rapide) · [Tests](#-tests) · [Dépannage](#-dépannage) · [Structure du dépôt](#-structure-du-dépôt) · [Projets liés](#-projets-liés)

## 🚦 État du projet

Chaque ligne est une partie de ce dépôt et le feu dit où elle en est aujourd'hui. Elle est écrite d'après ce que le dépôt peut montrer (tests, compilations, exécutions), pas d'après ce qui est prévu.

🟢 Fait et vérifié · 🟡 Fonctionne, avec des limites connues · 🟠 À moitié fait ou pas encore vérifié · 🔴 Pas fait ou ne fonctionne pas

| Domaine | État | Ce que cela veut dire ici |
|---|---|---|
| Logiciel | 🟡 | Fonctionne pour son usage principal ; la vérification d'honnêteté de ce README liste ce qui manque encore |
| Tests | 🟢 | 257 tests automatiques, exécutés à chaque modification |
| Matériel réel | 🟠 | Simulé seulement : testé avec des émulateurs, des doubles de test ou des simulateurs ; aucune exécution sur du matériel réel n'est consignée pour cette version |
| Interface et protocoles | 🟡 | Les routes ou les messages proposés sont documentés et testés avec un client ; tous les clients ne les ont pas encore utilisés |
| Intégration | 🟠 | Ses messages et ses routes sont vérifiés par rapport aux contrats partagés du SDK ; il n'a pas fonctionné avec l'équipement réel |
| Sécurité | 🟠 | Quelques protections existent (un jeton, des limites sur ce qu'il accepte) mais elles ne sont pas toutes couvertes par des tests ; personne hors du projet ne les a relues |
| Déploiement | 🟡 | Installé comme service sur le banc d'essai CM5 avec son installeur et son unité ; redémarré à chaque mise à jour |
| Exploitation | 🟡 | Offre /metrics au format texte de Prometheus avec un résumé de santé dès que le fichier de configuration l'active (désactivé par défaut) ; pas encore relié à un tableau de supervision |
| Mises à jour | 🟡 | Mis à jour par HYDRA-UMC-UPDATER (trains signés, sauvegardes et retour arrière testés sur un ordinateur) |
| Documentation | 🟢 | README en huit langues, vérifié par rapport au manifeste à chaque modification |

## 🎯 Présentation

**HYDRA-UMC-SWARM-SYNC** est la couche de réconciliation d'état de l'usine distribuée : un CRDT (une carte où la dernière écriture gagne, ordonnée par une horloge logique de Lamport) qui permet à chaque contrôleur de fusionner sa vue de l'essaim sans arbitre central. Une horloge globale synchronisée avec précision (PTP / IEEE 1588) est l'objectif à long terme et n'est pas implémentée : voir la feuille de route.

Démarrer et terminer les trajectoires de plusieurs bras à la même microseconde, ou réaliser un assemblage conjoint, demande cette horloge et reste du travail futur.

### Caractéristiques principales :
* ⏱️ **Horloge logique, pas encore de synchronisation PTP matérielle :** `src/lamport.rs` implémente une véritable horloge logique de Lamport, testée - la primitive d'ordonnancement dont le merge du CRDT ci-dessous a réellement besoin. La gigue sub-100 ns et l'horodatage matériel PTP (IEEE 1588) sont l'objectif final (voir ARCHITECTURE ci-dessous), pas quelque chose que ce crate mesure ou implémente aujourd'hui - il n'y a aucun code de NIC/minuterie matérielle nulle part dans ce dépôt, et le commentaire d'en-tête de `src/lamport.rs` le dit explicitement.
* 🔄 **Réconciliation d'état CRDT (réel aujourd'hui) :** le LWW-Element-Map de `src/crdt.rs` fusionne l'état de plusieurs cellules de façon déterministe - prouvé commutatif, associatif et idempotent par des property tests, pas un démarrage/arrêt synchronisé de commandes de trajectoire robot (cette orchestration vit dans HYDRA-UMC-ORCHESTRATOR/HYDRA-UMC-JOB-DISPATCHER, pas ici).
* 📡 **Pas encore d'horodatage matériel :** exploiter de vraies minuteries matérielles CM5/STM32 est un travail futur - ce crate est purement logiciel (un binaire Rust), sans aucun code touchant le matériel.
* 🛡️ **Merge CRDT résilient à la reconnexion (réel aujourd'hui) :** un vrai test de simulation à 4 cellules (`cargo test`) prouve que la convergence tient à travers plusieurs cycles de partition et de reconnexion partielle - il s'agit de résilience face à une cellule qui se déconnecte puis revient, pas d'une résilience mesurée face à la gigue/aux délais réels des paquets réseau, que ce crate n'instrumente pas.
* 🔍 **Visibilité réelle des conflits & preuve de convergence à l'échelle de l'essaim (v0) :** `merge_report()` renvoie un enregistrement réel, par clé, de chaque conflit d'écriture réel résolu pendant la réconciliation - quelle cellule a battu quelle autre, et avec quel horodatage. Un test simulé à 4 cellules prouve que la convergence tient sur plusieurs cycles de partition et de reconnexion partielle, pas seulement une fusion unique entre deux cellules.
* 💾 **Persistance réelle par nœud (`--state-file`) :** L'état CRDT propre du mode `serve` survit désormais à un vrai redémarrage du processus (`src/store.rs`) - chaque `POST /reconcile` fusionne dans l'état de ce nœud et le met à jour durablement au lieu de repartir de zéro à chaque appel - vérifié contre un vrai processus tué puis relancé, pas seulement des tests internes. Non configuré, le comportement original en mémoire seule est conservé. Voir `docs/CLI_REFERENCE.md`.
* 🔁 **Échange de l'état complet et client de gossip :** `GET /state?full=1` répond avec chaque entrée, son temps, son écrivain et sa génération, clés supprimées (pierres tombales) comprises, et `POST /merge` les accepte, si bien qu'un nœud peut être remis à jour depuis un autre quoi que chacun ait écrit et supprimé entre-temps ; une `Write` d'un scénario peut maintenant porter `"deleted": true`. Les entrées sont vérifiées avant de toucher la carte (taille, un temps au plus `--max-time-jump` en avance, une génération au plus `--max-generation-jump` en avance sur celle de la clé). Avec `--peer http://host:port` (à répéter pour chaque nœud) le nœud demande leur état à ses pairs tous les `--gossip-interval-ms` (au moins 1000) et, avec `--gossip-push`, envoie le sien ; les pairs partagent `SWARM_SYNC_SHARED_SECRET` et `GET /stats` rend compte de chacun. La génération est comparée avant le temps (une réplique qui a supprimé et recréé une clé plus souvent l'emporte sur une écriture simple plus tardive), et un conflit rapporté donne maintenant les deux générations. *(essayé entre nœuds d'une même machine ; jamais à travers une vraie partition)*
* 🧹 **Abandon des vieux tombstones (facultatif, désactivé par défaut) :** `--tombstone-retention-ms N` (au moins une minute) abandonne un tombstone lorsque sa suppression date de plus de N millisecondes, comptées depuis un `deletedAtMs` en heure murale qui voyage avec le tombstone (facultatif dans le format d'échange : les nœuds qui ne le connaissent pas l'ignorent, et une entrée sans lui est datée à l'arrivée). **Risque :** un nœud absent plus longtemps que la fenêtre et qui garde encore une clé supprimée la ressuscite en se reconnectant ; choisissez donc une fenêtre bien plus longue que la plus longue panne que vous acceptez. *(implémenté ; essayé entre nœuds sur une seule machine, jamais à travers une vraie partition)*
* 🔐 **Authentification par secret partagé réelle, optionnelle (`SWARM_SYNC_SHARED_SECRET`) :** non configurée, ce projet garde sa posture originale de confiance LAN - n'importe quel appelant peut faire `POST /reconcile` ou `GET /state`. Configurée (variable d'environnement uniquement, jamais un flag CLI - un secret partagé appartient à l'environnement/l'unité systemd, pas à une liste de processus), les deux routes exigent un `Authorization: Bearer <token>` correspondant, vérifié en temps constant. `GET /stats` reste ouvert dans les deux cas.
* 🧱 **Refuse d'être un nœud ouvert sur le réseau, et corps de requête bornés (v0) :** `serve` sur une adresse autre que loopback exige `SWARM_SYNC_SHARED_SECRET` (ou un `--allow-anonymous` explicite pour un laboratoire), car un nœud qui fusionne tout ce que lui envoie n'importe quelle machine du réseau laisse cette machine réécrire la vision que l'essaim a de lui-même ; les corps de requête de plus de 1 Mio sont refusés avec `413` avant d'être lus ; et le fichier d'état est forcé sur le disque avant de remplacer le précédent, de sorte qu'une coupure de courant ne puisse pas laisser un état tronqué ou vide. *(implémenté)*
* 📜 **Historique des conflits :** `GET /conflicts` liste les conflits que ce nœud a résolus (clé, écrivain gagnant, écrivain perdant et heure), le plus récent d'abord, jusqu'aux 200 derniers ou `?limit=N` ; `/stats` ne gardait que le dernier. Il demande le secret partagé quand il y en a un, comme `/state`.
* 🕰️ **Synchronisation d'horloge par logiciel (désactivée par défaut) :** avec la section `clock_sync` d'un fichier donné à `--clock-sync-config`, `GET /time` répond et chaque pair est sondé toutes les quelques secondes : le décalage et l'aller-retour tels que NTP les calcule (le décalage de la sonde au plus petit aller-retour de la fenêtre), la gigue et les sondes rejetées sont publiés dans `clock` de `GET /stats`, en microsecondes. C'est l'étape avant PTP : il n'y a pas d'horodatage matériel, la précision est donc celle du réseau.

## 🧩 Rôle dans HYDRA-UMC

**HYDRA-UMC-SWARM-SYNC** fusionne les vues de l'essaim que chaque cellule détient en un résultat qui ne dépend pas de l'ordre de la fusion : une carte « dernier écrivain gagne » avec une horloge logique de Lamport. Il fonctionne avec un fichier de scénario ou comme un petit nœud HTTP qui garde son état sur disque et peut dialoguer avec des pairs ; ce n'est pas une source de temps matérielle.

> **Plateforme :** là où ce README dit CM5, il s'agit du banc pilote qui fonctionne aujourd'hui ; la plateforme visée par HYDRA-UMC est un NVIDIA Jetson Orin NX 16 Go, une conception ni construite ni testée.

## 🏛️ Architecture

<p align="center">
  <img src="images/architecture.svg" alt="HYDRA-UMC-SWARM-SYNC architecture" width="100%">
</p>

<details>
<summary>Version texte du diagramme (Mermaid)</summary>

```mermaid
flowchart TD
    GM["Grandmaster Clock (Orchestrator Node)"] -.-> S1["HydraNode 1 (Esclave)"]
    GM -.-> S2["HydraNode 2 (Esclave)"]
    GM -.-> S3["HydraNode 3 (Esclave)"]
    S1 -.-> H745_1["STM32H757 Local Clock"]
    S2 -.-> H745_2["STM32H757 Local Clock"]
    S3 -.-> H745_3["STM32H757 Local Clock"]
```

</details>

### HIÉRARCHIE DE SYNCHRONISATION

> Les flèches pointillées sont prévues, pas implémentées : ce dépôt ne contient aucun code PTP.

### ARCHITECTURE & DÉCISIONS DE CONCEPTION

* **Pourquoi une synchronisation basée CRDT, pas une source de vérité unique.** Plusieurs cellules HYDRA-UMC peuvent fonctionner de façon semi-autonome et se reconnecter plus tard - une stratégie de fusion CRDT converge sans arbitre central décidant quel état 'gagne', ce qu'une approche naïve du dernier écrivain gagnant ne peut garantir face à une vraie partition réseau.
* **Pourquoi c'est une sœur, pas un sous-module, de HYDRA-UMC-ORCHESTRATOR.** La réconciliation d'état est une préoccupation continue de fond, indépendante de toute décision d'orchestration ponctuelle - la garder comme processus séparé signifie qu'un redémarrage de l'orchestrateur n'interrompt pas une fusion en cours.
* **Pourquoi la fusion CRDT est déjà réelle aujourd'hui mais pas la synchronisation matérielle PTP.** `src/crdt.rs` implémente un vrai LWW-Element-Map (carte à dernier écrivain gagnant), un CRDT basé sur l'état dont le `merge` est démontrablement commutatif, associatif et idempotent - pas seulement « semble converger » sur un exemple, voir les tests de propriétés de ce module lui-même. `src/lamport.rs` le soutient avec une véritable horloge logique de Lamport. Le PTP (IEEE 1588, horodatage matériel sub-100ns) est un problème fondamentalement différent et dépendant du matériel - il a besoin de vraies cartes réseau/horloges matérielles pour avoir un sens, et reste différé jusqu'à ce qu'il y ait du vrai matériel contre lequel le valider. Une horloge logique est ce dont la fusion CRDT a réellement besoin pour résoudre les conflits de façon déterministe, et cette partie est réelle et testée aujourd'hui.
* **Comment cela s'intègre dans le reste de l'écosystème.** Un service frère sous HYDRA-UMC-ORCHESTRATOR, aux côtés de HYDRA-UMC-PATH-PLANNER-3D, HYDRA-UMC-JOB-DISPATCHER et HYDRA-UMC-NODE-HEALING - maintient cohérente la vue que chaque cellule a de l'état de l'essaim, quelle que soit celle qui détient le rôle d'orchestrateur à un instant donné. (Rien ne l'appelle encore : cette intégration est prévue.)
* **Pourquoi `merge_report()` est une nouvelle méthode plutôt qu'un changement de ce que renvoie `merge()`.** `merge()` reste une boîte noire pure, bon marché et manifestement correcte - cette simplicité est ce qui la rend facile à faire confiance. `merge_report()` ajoute par-dessus une réelle visibilité des conflits pour un appelant (un opérateur, un outil de débogage) qui veut spécifiquement savoir ce qu'une réconciliation a écrasé, sans forcer chaque appelant du chemin critique `merge()` à payer pour cette comptabilité ou à la gérer.
* **Pourquoi les rapports de conflit montrent l'ordre des horodatages, pas un « happened-before » causal.** Une horloge de Lamport garantit qu'un véritable happens-before causal implique un horodatage antérieur - mais l'inverse n'est pas vrai : un horodatage antérieur ne prouve PAS que deux événements étaient causalement liés plutôt que simplement concurrents. `MergeConflict` est délibérément honnête et ne rapporte que ce qu'une horloge de Lamport peut réellement prouver (un ordre total cohérent), pas une affirmation de causalité qui nécessiterait une horloge vectorielle.

**État de robot typé.** Ce qu'un nœud réplique sous la clé `robot_state/<robot_id>` est un `RobotState` du SDK, pas une chaîne libre : avant de toucher la table (`POST /reconcile` et `POST /merge`), la valeur doit être du JSON, respecter le schéma embarqué (Draft 2020-12, formats vérifiés), porter le `robot_id` de la clé et un quaternion de pose de longueur 1 ; sinon la requête reçoit un `422`. Une suppression est toujours acceptée et toute autre clé reste non typée. Les missions ne sont pas encore typées.

## 🖼️ Captures d'écran

Capturées sur un banc d'essai avec des données d'exemple fictives et sans installation réelle derrière.

<p align="center">
  <img src="images/screenshots/reconcile.png" alt="Réconciliation des états" width="100%">
</p>

<p align="center"><em>Deux cellules ayant des vues différentes d'un même nœud sont fusionnées en un seul résultat, avec le conflit indiqué.</em></p>

## 🔒 Sécurité et protection

| Menace | Défense | Où |
|---|---|---|
| Une machine du réseau réécrit la vue que l'essaim a de lui-même | `serve` refuse d'écouter sur une adresse non locale sans `SWARM_SYNC_SHARED_SECRET` (code de sortie 2) ; `--allow-anonymous` est un choix de laboratoire explicite | `src/main.rs` |
| Une écriture datée près du maximum gagne tous les conflits pour toujours | Une requête peut avancer un temps d'au plus `--max-time-jump` au-delà du plus récent détenu, et une génération d'au plus `--max-generation-jump` (1000 par défaut) au-delà de celle de la clé | `src/entries.rs` |
| Une requête énorme ou lente paralyse le nœud | Un corps de plus de 1 MiB est refusé avec 413 avant que le programme ne le lise, 64 fils servent les requêtes, un corps a 15 secondes pour arriver et `/health` n’attend jamais ces fils | `src/server.rs` |
| Une coupure de courant laisse un fichier d'état tronqué | L'état est écrit dans un fichier temporaire, forcé sur disque puis renommé par-dessus le vrai | `src/store.rs` |

## ⚙️ Configuration

| Variable | Par défaut | Ce qu'elle définit |
|---|---|---|
| `--addr` | `127.0.0.1` | adresse du nœud HTTP |
| `--port` | `8112` | port du nœud HTTP |
| `--state-file` / `SWARM_SYNC_STATE_FILE` | aucun | fichier qui conserve l'état entre les exécutions |
| `SWARM_SYNC_SHARED_SECRET` | aucun | secret partagé qu'un nœud réseau exige des appelants et envoie aux pairs |
| `--strict-secret` | désactivé | avec un secret partagé de moins de 24 caractères le nœud avertit seulement au démarrage ; avec cette option il ne démarre pas (sortie 2) |
| `--max-time-jump` | `1000000` | jusqu'où une requête peut écrire au-delà du temps le plus récent |
| `--max-generation-jump` | `1000` | jusqu'où une entrée peut dépasser la génération de la clé |
| `--presence` | `delete-wins` | comment sont résolus une suppression et un ajout concurrent de la même clé : `delete-wins` ou `add-wins` (tous les nœuds d'un essaim doivent utiliser le même) |
| `--peer URL`, `--gossip-interval-ms`, `--gossip-push` | désactivé ; au moins 1000 ms entre deux tours, 10000 par défaut | pairs dont on demande l'état, la pause entre les tours et l'envoi en retour |

## 🚀 Démarrage rapide

Nécessite la chaîne d'outils Rust stable (édition 2021) avec `cargo`.

```bash
./build.sh  # Linux, macOS (build.bat on Windows)
./run.sh scenarios/example.json
./run.sh serve --port 8112 --state-file data/state.json
```

## 🧪 Tests

257 tests automatiques s'exécutent avec `cargo test`. Ils n'ont besoin ni de matériel ni de rien en dehors de cette machine.

La CI exécute `HYDRA_UMC_CI=1 python tools/ci_validate.py`, qui vérifie le manifeste, les documents, les huit README et les images.

## 🏗️ Compilation et publication

Une véritable fusion CRDT testée, pas seulement un squelette qui
compile : elle réconcilie un scénario JSON multi-cellules et affiche
l'état convergé.

```bash
# Windows
build.bat
run.bat scenarios/example.json

# Linux / macOS
./build.sh
./run.sh scenarios/example.json
```

`build.sh`/`build.bat` ne changent jamais la version (seule `python tools/hydra_project_tool.py bump` la fait monter) puis exécutent
`cargo build --release`. `run.sh`/`run.bat` exécutent directement le binaire
résultant, en transmettant tout argument (le chemin du scénario).

Un scénario est un fichier JSON avec un tableau `cells` - chaque cellule
a un `id` (pour la lisibilité), un `writer` (ID d'écrivain), et une liste
de `writes` (`{key, value, time}`, `time` étant un horodatage Lamport
explicite, rejoué plutôt que généré en direct - le même motif « entrée
explicite et déterministe » que le `seed` de
HYDRA-UMC-PATH-PLANNER-3D). Les écritures de chaque cellule sont pliées dans sa propre carte, puis la carte de chaque cellule est fusionnée de gauche à droite avec `merge_report()`, si bien que chaque conflit réel est consigné dans le résultat. Que la fusion donne le même état dans n'importe quel ordre est une propriété du CRDT lui-même, fixée par les tests de propriétés de `src/crdt.rs`, et n'est pas revérifié à chaque appel.

En l'exécutant sur `scenarios/example.json` (où `cell-a` et `cell-b` ont
toutes deux écrit sur `cell-a-node-2`), on voit la véritable résolution
du conflit, pas seulement le résultat final opaque :

```bash
./run.sh scenarios/example.json
```
```json
{
  "cells_merged": 2,
  "merged_state": { "...": "..." },
  "conflicts_resolved": 1,
  "conflicts": [
    { "key": "cell-a-node-2",
      "local_time": 2, "local_writer": 1, "local_value": "ok",
      "remote_time": 3, "remote_writer": 2, "remote_value": "unhealthy",
      "kept_remote": true }
  ],
  "next_local_time": 6
}
```

```bash
cargo test   # l'horloge de Lamport, et le CRDT lui-meme - avec des
             # verifications directes que merge est commutatif, associatif
             # et idempotent (pas seulement « semble correct » sur un
             # exemple), un test de depart de match deterministe pour des
             # ecritures veritablement concurrentes, le comportement
             # propre de detection de conflits de merge_report(), et une
             # simulation a 4 cellules prouvant la convergence sur
             # plusieurs cycles de partition et reconnexion partielle -
             # 257 tests au total
```

Le même appel à `reconcile()` est aussi accessible via une véritable API
JSON/HTTP (`src/server.rs`, `tiny_http`, bloquant, sans runtime async) au
lieu d'un fichier de scénario local - `run.sh serve [--addr ADDR] [--port PORT]`
la démarre (par défaut `127.0.0.1:8112`), exposant `POST /reconcile`
(le scénario dans le corps de la requête, même forme JSON) et
`GET /stats`. C'est ce que `systemd/hydra-umc-swarm-sync.service` exécute
sans supervision sur le CM5. L'usage complet, les codes de sortie et la
référence complète des routes sont dans
[`docs/CLI_REFERENCE.md`](docs/CLI_REFERENCE.md).

## 🩺 Dépannage

| Vous voyez | Parce que | Faites |
|---|---|---|
| `[swarm-sync] fatal: ...` + exit code 2 | Le port est pris, l'adresse n'est pas locale et il n'y a pas de secret, ou le fichier d'état existe mais est illisible | Lisez le message après `fatal:` ; définissez `SWARM_SYNC_SHARED_SECRET`, changez le port ou réparez le fichier |
| HTTP 413 | Le corps de la requête dépasse 1 MiB | Envoyez un scénario plus petit ou découpez-le |

## 📂 Structure du dépôt

<p align="center">
  <img src="images/repository-structure.svg" alt="Repository structure of HYDRA-UMC-SWARM-SYNC" width="100%">
</p>

<details>
<summary>Version texte de l'arborescence</summary>

```text
HYDRA-UMC-SWARM-SYNC/
├── src/                       code source
│   ├── main.rs                Point d'entrée CLI : charge un scénario, réconcilie, imprime le JSON
│   ├── lamport.rs             LamportClock - l'horloge logique derrière l'ordre du CRDT
│   ├── crdt.rs                LwwMap - le véritable CRDT : set/get/merge/snapshot
│   ├── entries.rs             Stamped entries: GET /state?full=1, POST /merge and their checks
│   ├── gossip.rs              Anti-entropy client: asks the peers for their state
│   ├── reconcile.rs           Réconciliation réelle, extraite pour que server.rs puisse aussi l'utiliser
│   ├── server.rs              Surface JSON/HTTP simple (tiny_http) - POST /reconcile sur le réseau
│   └── store.rs               Persistance réelle et optionnelle par nœud (--state-file) : un fichier d'état JSON résistant aux pannes
├── scenarios/                 scénarios d'exemple
├── tests/                     startup.rs : le binaire refuse de démarrer avec un fichier d'état illisible, un saut de temps maximal erroné ou des réglages de gossip inutilisables
├── vendor/                    tiny_http avec des limites à ce qu’un client retient
├── schemas/                   schémas JSON des contrats du SDK embarqués
├── docs/                      documents du projet
├── images/                    Bannière et captures du README
├── systemd/                   unité de service
├── tools/                     outils du projet et vérifications de la CI
├── .github/                   workflow de CI et modèles de tickets
├── Cargo.toml                 Manifeste du paquet Rust (nom, version, dépendances)
├── bump_version.py            Incrément de version type compteur kilométrique (exécuté seulement par la commande `bump` explicite)
├── bump_manifest_version.py   Synchronise la version de hydra-umc.project.json avec la version native (--sync)
├── CHANGELOG.md               ce qui a changé à chaque version
├── build-test.sh              vérification de build sans modification
├── build.sh                   construit et vérifie ; ne change jamais la version
├── hydra-umc.project.json     manifeste : version, maturité, famille
├── run.sh                     démarre le programme
└── test.sh                    lance les tests
```

</details>

## 🗺️ Feuille de route et limites connues

**Limites connues aujourd'hui**

* **Phase 1 :** Synchronisation déterministe d'essaim sur TSN et réduction de la gigue sub-ms.
* **Phase 2 :** Planification de trajectoires 3D avec évitement dynamique d'obstacles dans les cellules multi-robots.
* **Phase 3 :** Optimisation de la répartition des tâches multi-robots à l'aide de la disponibilité des ressources en temps réel.
* **Phase 4 :** Prise en charge de la synchronisation PTP sans fil sur Wi-Fi 6 (mode haute fiabilité) et validation de la précision inférieure à 100 ns.

## 🌍 Langues

Ce README et les documents du dépôt existent en huit langues : anglais, espagnol, allemand, français, italien, japonais, chinois et portugais (Portugal). Ils sont écrits ensemble et la CI vérifie que les huit fichiers ont les mêmes sections et les mêmes liens. Ce dépôt n'a ni écran ni catalogue de messages propre, il n'y a donc aucune chaîne d'interface à traduire.

## 🔗 Projets liés

Ce projet fait partie de l'écosystème robotique HYDRA-UMC du même auteur (JuanenRac / Electro Hobby 3D). Bon à savoir, car une demande pourrait en réalité concerner l'un de ceux-ci plutôt que ce dépôt.

**Projet Parent**
- **[HYDRA-UMC-ORCHESTRATOR](https://github.com/JuanenRac/HYDRA-UMC-ORCHESTRATOR)** — hub d'intégration avec un vrai contrat de rapport de santé gRPC/Protobuf et une machine à états de mission ; le parent dont ce dépôt est un service d'orchestration spécifique, au sein de sa propre couche de coordination d'essaim.

**Projets Frères** — les autres services d'orchestration de la propre couche de coordination d'essaim de HYDRA-UMC-ORCHESTRATOR
- **[HYDRA-UMC-PATH-PLANNER-3D](https://github.com/JuanenRac/HYDRA-UMC-PATH-PLANNER-3D)** — vrai planificateur de trajectoire 3D basé sur RRT, avec vraie validation des collisions obstacle/espace de travail.
- **[HYDRA-UMC-JOB-DISPATCHER](https://github.com/JuanenRac/HYDRA-UMC-JOB-DISPATCHER)** — vraie file de tâches basée sur la priorité avec déduplication, via une vraie API HTTP.
- **[HYDRA-UMC-NODE-HEALING](https://github.com/JuanenRac/HYDRA-UMC-NODE-HEALING)** — vrai chien de garde de santé de flotte basé sur gRPC, avec retry/backoff et détection d'incohérence d'identité.

**Fait Également Partie de l'Écosystème**

*Matériel & Plateforme de Base*
- **[HYDRA-UMC](https://github.com/JuanenRac/HYDRA-UMC)** — la conception de la carte mère du bras robotique : hôte NVIDIA Jetson Orin NX + STM32H757 double cœur (la CM5 reste le banc pilote), destinée à coordonner jusqu'à 8 bras-outils via CAN-OTA/SPI-OTA (firmware à un stade précoce ; aucune carte assemblée pour l'instant).
- **[HYDRA-UMC-OS](https://github.com/JuanenRac/HYDRA-UMC-OS)** — couche produit reproductible sur Raspberry Pi OS pour le CM5 : agent en lecture seule, config/profils validés, provisionnement WiFi de premier contact.
- **[HYDRA-UMC-SDK](https://github.com/JuanenRac/HYDRA-UMC-SDK)** — le contrat JSON-Schema partagé et la barrière logicielle de contrôle des jobs contre laquelle chaque bridge valide ses commandes (pas une fonction de sécurité certifiée).
- **[HYDRA-UMC-CONNECTOR-HUB](https://github.com/JuanenRac/HYDRA-UMC-CONNECTOR-HUB)** — registre déclaratif et validateur de manifestes d'adaptateur pour les connecteurs de machines externes ; étend la propre idée de contrat du SDK aux machines externes sans remplacer les projets de passerelle industrielle.

*Backend Central & Clients*
- **[HYDRA-UMC-SERVER](https://github.com/JuanenRac/HYDRA-UMC-SERVER)** — le vrai backend headless (REST/WebSocket) auquel parle réellement chaque client de contrôle.
- **[HYDRA-UMC-STUDIO](https://github.com/JuanenRac/HYDRA-UMC-STUDIO)** — tableau de bord de contrôle web avec visualisation 3D multi-robot en temps réel.
- **[HYDRA-UMC-SUITE](https://github.com/JuanenRac/HYDRA-UMC-SUITE)** — centre de commande d'essaim de bureau (PySide6) pour plusieurs serveurs à la fois, empaqueté en exécutable autonome.
- **[HYDRA-UMC-ANDROID-CONTROL](https://github.com/JuanenRac/HYDRA-UMC-ANDROID-CONTROL)** — application de contrôle Android native avec connexion biométrique et un compagnon Wear OS jumelé.
- **[HYDRA-UMC-IOS-CONTROL](https://github.com/JuanenRac/HYDRA-UMC-IOS-CONTROL)** — application de contrôle iOS/iPadOS (SwiftUI) avec synchronisation WebSocket en temps réel.
- **[HYDRA-UMC-DSI](https://github.com/JuanenRac/HYDRA-UMC-DSI)** — interface tactile native pour l'écran tactile DSI 7" embarqué, intégrée directement sur le CM5.
- **[HYDRA-UMC-EDITOR-URDF](https://github.com/JuanenRac/HYDRA-UMC-EDITOR-URDF)** — créateur/éditeur graphique de bureau pour URDF qui envoie les modèles terminés vers le propre catalogue de STUDIO.
- **[HYDRA-UMC-EDITOR-STL](https://github.com/JuanenRac/HYDRA-UMC-EDITOR-STL)** — éditeur de bureau de modèles STL, transformant/remplaçant/retirant/ajoutant de vraies pièces dans le même catalogue de modèles qu'édite aussi HYDRA-UMC-EDITOR-URDF.
- **[HYDRA-UMC-BRIDGE-AMR](https://github.com/JuanenRac/HYDRA-UMC-BRIDGE-AMR)** — frontière de coordination pour les flottes AGV/AMR via un éditeur MQTT VDA 5050 (testé uniquement contre une flotte émulée).
- **[HYDRA-UMC-BRIDGE-CNC](https://github.com/JuanenRac/HYDRA-UMC-BRIDGE-CNC)** — coordinateur haut niveau pour cellules CNC avec accès au statut/octets de contrôle GRBL (testé uniquement contre un émulateur).
- **[HYDRA-UMC-BRIDGE-DROIDS](https://github.com/JuanenRac/HYDRA-UMC-BRIDGE-DROIDS)** — frontière de coordination pour droïdes à pattes/humanoïdes, avec un émetteur de commandes Boston Dynamics Spot (testé uniquement contre un émulateur).
- **[HYDRA-UMC-BRIDGE-LASER](https://github.com/JuanenRac/HYDRA-UMC-BRIDGE-LASER)** — coordinateur de cellules laser lisant 3 signaux GPIO de clé/enceinte/verrouillage (testé uniquement contre une puce simulée ; il ne peut ni armer ni tirer un laser).
- **[HYDRA-UMC-BRIDGE-OPENPNP](https://github.com/JuanenRac/HYDRA-UMC-BRIDGE-OPENPNP)** — coordinateur haut niveau sûr pour le flux de cartes du pick-and-place OpenPnP.
- **[HYDRA-UMC-BRIDGE-PRINTER3D](https://github.com/JuanenRac/HYDRA-UMC-BRIDGE-PRINTER3D)** — frontière de coordination sûre pour imprimantes 3D Moonraker/Klipper, avec de vraies commandes de tâche contrôlées.
- **[HYDRA-UMC-BRIDGE-ROS2](https://github.com/JuanenRac/HYDRA-UMC-BRIDGE-ROS2)** — coordinateur avec un transport ROS 2 rclpy à importation paresseuse (pas encore exécuté contre une installation ROS 2).
- **[HYDRA-UMC-BRIDGE-UAV](https://github.com/JuanenRac/HYDRA-UMC-BRIDGE-UAV)** — frontière de coordination pour UAV équipés de caméra, avec un émetteur de commandes MAVLink (testé uniquement contre un émulateur).

*Plateforme d'Outils URTC*
- **[URTC](https://github.com/JuanenRac/URTC)** — firmware pour la carte physique Universal Robot Tool Controller, plus de 25 profils d'outil sur bus CAN.
- **[URTC-FLASHER](https://github.com/JuanenRac/URTC-FLASHER)** — outil de bureau à interface graphique pour flasher les cartes URTC, CAN-OTA plus SWD/JTAG puce complète.
- **[URTC-TESTER](https://github.com/JuanenRac/URTC-TESTER)** — outil de bureau de diagnostic CAN-bus en direct pour cartes URTC, un panneau par profil d'outil.
- **[URTC-WEB-STUDIO](https://github.com/JuanenRac/URTC-WEB-STUDIO)** — alternative basée navigateur à URTC-TESTER via la Web Serial API, sans installation locale.
- **[URTC-GATEWAY](https://github.com/JuanenRac/URTC-GATEWAY)** — passerelle devant le bus CAN d'URTC : liste d'identifiants autorisés, limite de débit et clé de session ; logiciel testé sur ordinateur, pas encore sur un bus réel.

*Nœud IA de Vision (Hailo-8)*
- **[HYDRA-UMC-VISION-NODE](https://github.com/JuanenRac/HYDRA-UMC-VISION-NODE)** — hub d'intégration pour le pipeline de vision Hailo-8, avec une vraie vérification de disponibilité matérielle par étape.
- **[HYDRA-UMC-DETECTION-HEF](https://github.com/JuanenRac/HYDRA-UMC-DETECTION-HEF)** — registre réel de modèles compilés avec vérification de chargement sécurisé par architecture Hailo/checksum.
- **[HYDRA-UMC-VISION-STREAMER](https://github.com/JuanenRac/HYDRA-UMC-VISION-STREAMER)** — générateur réel de pipeline GStreamer + config MediaMTX, avec une vraie frontière d'intégration HailoRT.
- **[HYDRA-UMC-VISUAL-SERVOING-API](https://github.com/JuanenRac/HYDRA-UMC-VISUAL-SERVOING-API)** — loi de correction Position-Based Visual Servoing avec autorisation conditionnée à l'état de zone ; pas encore d'estimation de pose par caméra.
- **[HYDRA-UMC-SAFETY-ZONES](https://github.com/JuanenRac/HYDRA-UMC-SAFETY-ZONES)** — logique v0 de violation de zone, de fraîcheur de calibration et de demande d'E-STOP qui lit les positions d'objets dans un fichier ; aucun détecteur ne l'alimente et aucun E-STOP physique n'y est encore relié.

*Nœud IA Cognitif (Hailo-10)*
- **[HYDRA-UMC-COGNITIVE-NODE](https://github.com/JuanenRac/HYDRA-UMC-COGNITIVE-NODE)** — hub d'intégration pour le pipeline cognitif Hailo-10 (orchestration LLM/VLA/voix).
- **[HYDRA-UMC-VLA-ENGINE](https://github.com/JuanenRac/HYDRA-UMC-VLA-ENGINE)** — vrai encodage/décodage de jetons d'action et génération de trajectoire pour un modèle Vision-Language-Action.
- **[HYDRA-UMC-VOICE-UI](https://github.com/JuanenRac/HYDRA-UMC-VOICE-UI)** — vrai front-end vocal (VAD + analyseur d'intention) avec un relais Watch borné et soumis à confirmation.
- **[HYDRA-UMC-SEMANTIC-PLANNER](https://github.com/JuanenRac/HYDRA-UMC-SEMANTIC-PLANNER)** — vraie décomposition de tâches basée sur des règles et récupération sémantique d'erreurs sur les codes d'erreur MCU.
- **[HYDRA-UMC-DOCS-QA](https://github.com/JuanenRac/HYDRA-UMC-DOCS-QA)** — vraie recherche documentaire TF-IDF (bibliothèque standard uniquement) sur les propres documents Markdown de cet écosystème.
- **[HYDRA-UMC-LOCAL-TECHNICIAN](https://github.com/JuanenRac/HYDRA-UMC-LOCAL-TECHNICIAN)** — technicien de maintenance IA local et à portes de politique pour l'écosystème lui-même - observe, diagnostique et propose des corrections ; les deux niveaux de risque les plus élevés ne sont délibérément pas encore implémentés.

*Jumeau Numérique & Simulation*
- **[HYDRA-UMC-TWIN](https://github.com/JuanenRac/HYDRA-UMC-TWIN)** — hub d'intégration pour le moteur de jumeau numérique, avec un vrai contrat de synchronisation par compatibilité de version.
- **[HYDRA-UMC-HIL-BRIDGE](https://github.com/JuanenRac/HYDRA-UMC-HIL-BRIDGE)** — routeur hardware-in-the-loop avec un verrouillage logiciel de collision entre simulation et matériel réel (testé sans matériel réel).
- **[HYDRA-UMC-PHYSICS-REPLICA](https://github.com/JuanenRac/HYDRA-UMC-PHYSICS-REPLICA)** — vraie cinématique directe et validation des limites articulaires sur un vrai sous-ensemble URDF.
- **[HYDRA-UMC-SYNTHETIC-DATA-GEN](https://github.com/JuanenRac/HYDRA-UMC-SYNTHETIC-DATA-GEN)** — vrai générateur procédural de scènes 2D avec export d'annotations YOLO/COCO.

*Données & Analytique*
- **[HYDRA-UMC-DATALAKE](https://github.com/JuanenRac/HYDRA-UMC-DATALAKE)** — vrai magasin de séries temporelles basé sur sqlite3, avec une vraie API HTTP d'ingestion/requête.
- **[HYDRA-UMC-ANOMALY-DETECTOR](https://github.com/JuanenRac/HYDRA-UMC-ANOMALY-DETECTOR)** — vrai détecteur d'anomalies FFT + ligne de base statistique, avec surveillance de dérive.
- **[HYDRA-UMC-PRODUCTION-REPORTS](https://github.com/JuanenRac/HYDRA-UMC-PRODUCTION-REPORTS)** — vrai calcul OEE/disponibilité sur l'historique de DATALAKE, avec export CSV reproductible.
- **[HYDRA-UMC-TELEMETRY-COLLECTOR](https://github.com/JuanenRac/HYDRA-UMC-TELEMETRY-COLLECTOR)** — vrai pipeline d'ingestion CAN/WebSocket vers DATALAKE, avec déduplication par séquence.

*Passerelle Industrielle*
- **[HYDRA-UMC-GATEWAY-INDUSTRIAL](https://github.com/JuanenRac/HYDRA-UMC-GATEWAY-INDUSTRIAL)** — hub d'intégration relayant vers les protocoles industriels, avec une vraie couche de liste blanche de commandes/contre-pression.
- **[HYDRA-UMC-OPCUA-SERVER](https://github.com/JuanenRac/HYDRA-UMC-OPCUA-SERVER)** — vrai espace d'adressage OPC-UA, vérifié avec une vraie session client du protocole binaire.
- **[HYDRA-UMC-MQTT-BROKER](https://github.com/JuanenRac/HYDRA-UMC-MQTT-BROKER)** — vrai broker MQTT avec authentification par client optionnelle et ACL de sujets.
- **[HYDRA-UMC-MTCONNECT-ADAPTER](https://github.com/JuanenRac/HYDRA-UMC-MTCONNECT-ADAPTER)** — vrais points de terminaison XML MTConnect `/probe` et `/current`, avec sortie en mode dégradé.

*Outils Complémentaires & Opérations de l'Écosystème*
- **[HYDRA-UMC-DASHBOARD-AI](https://github.com/JuanenRac/HYDRA-UMC-DASHBOARD-AI)** — panneaux Smart Summaries et Anomaly Highlighting sur DATALAKE/ANOMALY-DETECTOR, avec un repli statistique honnête.
- **[HYDRA-UMC-TOOL-CLI](https://github.com/JuanenRac/HYDRA-UMC-TOOL-CLI)** — CLI de flotte avec un vrai contrat de codes de sortie stable, un vrai client en direct de la propre API de HYDRA-UMC-SERVER.
- **[HYDRA-UMC-WATCH](https://github.com/JuanenRac/HYDRA-UMC-WATCH)** — application compagnon WearOS avec des motifs d'alerte haptique et un relais vocal vers le téléphone jumelé (pas encore exécutée sur une montre physique).
- **[URTC-SMART-RACK](https://github.com/JuanenRac/URTC-SMART-RACK)** — firmware pour un rack de montage de cartes avec décodage réel d'ID d'outil et logique de préchauffage Smart Idle.
- **[URTC-VISION-TOOL](https://github.com/JuanenRac/URTC-VISION-TOOL)** — firmware plus un vrai compagnon de vision Python pour une tête d'outil d'inspection thermique/RGB.
- **[HYDRA-UMC-UPDATER](https://github.com/JuanenRac/HYDRA-UMC-UPDATER)** — outil administratif de bureau qui découvre, clone et met à jour chaque dépôt de cet écosystème.
- **[HYDRA-UMC-OS-REBUILDER](https://github.com/JuanenRac/HYDRA-UMC-OS-REBUILDER)** — outil de bureau Windows/Linux qui construit une image de la CM5 prête à graver, préchargée avec les versions les plus actuelles de l'écosystème, avec une configuration de premier démarrage Wi-Fi/utilisateur/SSH façon Raspberry Pi Imager.
- **[HYDRA-UMC-OPS-AGENT](https://github.com/JuanenRac/HYDRA-UMC-OPS-AGENT)** — coordinateur d'incidents de maintenance : un rôle edge à faible privilège collecte un instantané d'inventaire/santé assaini, un rôle control-plane le rend en lecture seule et demande à un fournisseur d'IA de suggérer un diagnostic - n'applique jamais de correctif ni ne déploie rien.
- **[HYDRA-UMC-DEV-SERVER](https://github.com/JuanenRac/HYDRA-UMC-DEV-SERVER)** — hôte de développement reproductible (Raspberry Pi 5 / CM5) qui héberge le code source de l'écosystème et exécute des tâches de compilation/test délimitées via une file d'attente durable ; un rôle de développement dédié, explicitement distinct d'un CM5 opérationnel.

## 📚 Documentation

Où lire la suite :

* [Base de sécurité de l'écosystème](https://github.com/JuanenRac/HYDRA-UMC-DOCS/blob/main/docs/SECURITY_BASELINE.md)
* [Modèle de menaces de l'écosystème](https://github.com/JuanenRac/HYDRA-UMC-DOCS/blob/main/docs/THREAT_MODEL.md)
* [Journal des modifications de ce dépôt](CHANGELOG.md)
* [Licence de ce dépôt](LICENSE.md)

## 🤝 Contribuer et communauté

* Avant une pull request, exécutez `HYDRA_UMC_CI=1 py -3 tools/ci_validate.py` (ou `HYDRA_UMC_CI=1 python3 tools/ci_validate.py`) : il doit afficher `CI_VALIDATION=PASS`. N'exécutez pas `build.sh` ni `build.bat` pour cette vérification ; compiler n'est pas vérifier.
* Les huit README sont écrits à partir d'une source unique dans HYDRA-UMC-DOCS ; ne les modifiez pas à la main. Changez la source et réécrivez-les avec `tools/make_readmes.py`.
* N'affirmez pas dans un README ce qui n'a pas tourné : écrivez « simulé » ou « non essayé sur matériel » quand c'est la vérité.
* Voir [CONTRIBUTING.md](CONTRIBUTING.md), le [code de conduite](CODE_OF_CONDUCT.md), [SECURITY.md](SECURITY.md) et [SUPPORT.md](SUPPORT.md).

## 👤 AUTEUR

**JuanenRac (Electro Hobby 3D)** · electrohobby3d@gmail.com

## 📜 LICENCE

GPL-3.0-or-later - [LICENSE](LICENSE).

# Architecture de Musubi

## Vue d'ensemble

```
┌─────────────────────┐ ┌──────────────┐ ┌───────────────────────┐
│ musubi (GTK4/Adw)   │ │ musubictl    │ │ autre interface (Qt6, │
│ interface officielle│ │ ligne de cmd │ │ web…) via D-Bus       │
└─────────┬───────────┘ └──────┬───────┘ └──────────┬────────────┘
          │ musubi-client (Rust)│                    │
          ├─────────────────────┴────────────────────┤
          │ éléments « user » :                      │ éléments « system » :
          │ exécutés directement                     │ bus système, org.musubi.Manager1
          ▼                                          ▼
 ┌──────────────────────┐                ┌─────────────────────────────┐
 │ musubi-module-<id>   │◄── protocole ──│ musubid (root, à la demande)│
 │ (droits utilisateur) │   JSON lignes  │ polkit · tâches · historique│
 └──────────────────────┘                │ gestion des modules         │
                                         └─────────────┬───────────────┘
                                                       ▼
                                         ┌─────────────────────────────┐
                                         │ musubi-module-<id> (root)   │
                                         │ paquets · systemd · fichiers│
                                         └─────────────────────────────┘
```

## Crates

| Crate | Rôle | Dépendances notables |
| --- | --- | --- |
| `musubi-core` | Modèle commun : schéma déclaratif, protocole, manifestes, historique, profils, détection du système, lancement des modules | serde, toml |
| `musubi-sdk` | Boîte à outils des modules : déclaration, exécution du protocole, vérification, paquets, systemd, pare-feu, fichiers | musubi-core, anyhow |
| `musubid` | Moteur système D-Bus | zbus (async-io), musubi-core |
| `musubi-client` | Bibliothèque des interfaces : moteur + éléments personnels + historique fusionné | zbus |
| `musubictl` | Ligne de commande | musubi-client |
| `musubi-gtk` | Interface officielle (binaire `musubi`) | gtk4 0.11, libadwaita 0.9 (v1_5) |
| `modules/*` | Un exécutable par module | musubi-sdk |

Ni `musubi-core` ni `musubi-sdk` ne dépendent d'une interface graphique ou d'un bus.

## Modules : exécutables indépendants

Un module est un exécutable autonome (`musubi-module-<id>`) qui parle un protocole simple (voir [API.md](API.md)) et un manifeste TOML (nom, icône, couleur, catégorie). Conséquences :

- **installable seul** : la réserve (`share/musubi/store/<id>/`) contient chaque module ; le moteur copie ou retire l'exécutable et le manifeste ;
- **utilisable seul** : en ligne de commande (`musubi-module-tsunagu state --human`) ou dans sa propre fenêtre (`musubi --module tsunagu`) ;
- **isolé** : une panne de module n'affecte ni le moteur ni l'interface ; le moteur borne la durée des lectures ;
- **indépendant de l'interface** : le module décrit ses réglages (schéma), l'interface les dessine. Une interface Qt obtient tous les modules sans code spécifique.

Les applications existantes (GameShift, Hashi) sont intégrées par un manifeste `[app]` : Musubi les détecte (PATH, `~/Applications/*.AppImage`) et les lance.

## Schéma déclaratif

Un module déclare des **sections** contenant des **éléments** :

| Nature | Affichage | Valeur |
| --- | --- | --- |
| `toggle` | interrupteur | booléen |
| `choice` | liste déroulante (options statiques ou fournies par l'état) | chaîne |
| `number` | curseur | nombre borné |
| `text` | champ modifiable | chaîne |
| `action` | bouton, saisie éventuelle (texte, mot de passe, dossier, fichier), lignes de résultat | — |
| `info` | valeur en lecture seule | — |
| `list` | lignes, avec une action possible par ligne | — |

Chaque élément a un **niveau** (`standard`, `advanced`, `hidden`), un **contexte** (`system` : moteur root ; `user` : droits de l'utilisateur), des messages de confirmation et la liste des paquets concernés.

L'**état** est mesuré sur le système réel à chaque affichage : valeur, disponibilité et raison, détail (« En marche · port 22 »), santé (bon, alerte, erreur), options dynamiques, lignes.

## Cycle d'une modification

1. L'interface envoie `Apply(module, élément, valeur)` au moteur. Celui-ci répond immédiatement par un identifiant de tâche.
2. Le moteur demande l'autorisation à polkit (`org.musubi.configure`, `auth_admin_keep`) ; l'agent du bureau affiche le dialogue natif.
3. Le moteur sérialise les modifications (une à la fois : verrous des gestionnaires de paquets), lance le module en root, avec la valeur sur l'entrée standard (jamais dans `argv`, pour les mots de passe), l'utilisateur à l'origine de la demande (`MUSUBI_CALLER_UID`) et un dossier de sauvegarde propre à la tâche.
4. Le module mesure l'état initial, applique, **remesure** et compare : un réglage sans effet est un échec explicite.
5. Les événements de progression et le résultat sont émis par le signal `JobEvent`.
6. Le moteur enregistre l'entrée dans `/var/lib/musubi/history.jsonl` : valeur avant/après, modifications réalisées, sauvegardes de fichiers. Les saisies de mot de passe sont masquées.

L'annulation rejoue la valeur précédente par le même chemin, donc vérifiée de la même manière. Les paquets installés ne sont pas supprimés par une annulation (indiqué dans l'historique).

Les éléments `user` suivent le même cycle sans moteur ; leur historique est dans `~/.local/state/musubi/history.jsonl`. Le client fusionne les deux.

## Sécurité

- Le moteur root n'accepte que des modules installés dans ses dossiers (`libexec/musubi/modules`), jamais un chemin fourni par l'appelant.
- Environnement des modules système nettoyé (`PATH` fixe, pas de variables héritées). Les redirections de dossiers de développement (`MUSUBI_*_DIR`) sont ignorées hors mode `--session`.
- Toute écriture (réglage, action, gestion de modules) passe par polkit ; la lecture n'en demande pas.
- Les valeurs sont validées deux fois : schéma (type, bornes, options) et module (noms de services, chemins, noms de partage).
- Couleurs des manifestes filtrées avant d'entrer dans la feuille de style.
- Téléchargements (GE-Proton) : HTTPS GitHub uniquement, somme SHA-512 vérifiée avant décompression.

## Détection

`SystemInfo` lit uniquement des fichiers (`/etc/os-release`, `/proc`, `/sys`, `pci.ids`) : famille de distribution (Debian, Fedora, openSUSE, Arch), gestionnaire de paquets (y compris rpm-ostree pour les systèmes immuables), Flatpak, systemd, machine (DMI), type (bureau, portable, serveur, VM, conteneur), processeur, mémoire, cartes graphiques et pilotes, disques (NVMe/SSD/HDD), batterie, sessions graphiques installées. Le bureau courant vient de la session de l'utilisateur. La racine est injectable pour les tests.

## Interface GTK

- `AdwNavigationSplitView` : barre latérale (modules par catégorie, recherche, mode avancé), page de contenu ; repliée sous 720 px.
- Chaque page de module est générée depuis le schéma. Les lignes se mettent à jour en place après chaque modification (état remesuré).
- Identité visuelle : tuiles colorées par module, bandeaux en dégradé avec le kanji du module, pastilles d'état. Couleurs Adwaita sémantiques : thèmes clair et sombre.
- Notifications natives quand une opération longue se termine fenêtre inactive ; sélecteurs de fichiers natifs (portails).

## Intégration au bureau

- Menus contextuels « Partager sur le réseau (Musubi) » : Dolphin (servicemenu), Nemo (action), Nautilus (extension nautilus-python). Ils appellent `musubictl share`, qui affiche une notification.
- Lanceur `.desktop`, icône, politique polkit traduite.

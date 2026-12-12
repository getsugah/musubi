# Musubi (結び)

Centre de contrôle Linux. **Je coche, ça fonctionne. Je décoche, ça se désactive.**

Musubi rend accessibles les fonctions de Linux (partage réseau, accès à distance, impression, son, jeux, entretien) sans connaissances techniques, tout en laissant la main aux utilisateurs expérimentés : mode avancé, ligne de commande, API D-Bus documentée.

> État : 0.5.2. Paquets `.deb` (Debian 13, Ubuntu 24.04+) et `.rpm` (Fedora 44). Testé sur Debian 13 (paquet installé avec apt) et Fedora 44 (bureau GNOME).

![Vue d'ensemble : résumé de la machine, points à regarder et raccourcis](docs/captures/accueil.png)

| | |
| --- | --- |
| ![Sōbi : manettes, pilotes et écrans externes](docs/captures/appareils.png) | ![Jeux : Steam, Proton, ordonnanceur et préchargement](docs/captures/jeux.png) |
| ![Kudō : pilote de chaque composant](docs/captures/pilotes.png) | |

## Ce que Musubi fait vraiment

Musubi n'est pas une collection de raccourcis. Un interrupteur :

1. installe les paquets nécessaires (APT, DNF, Zypper, pacman), avec la progression affichée ;
2. active et démarre les services systemd ;
3. ouvre le pare-feu s'il y en a un (firewalld ou ufw) ;
4. **mesure l'état réel du système** et signale si le réglage n'a pas pris effet ;
5. enregistre la modification dans l'historique, avec la valeur précédente : un clic l'annule.

Les fichiers de configuration modifiés sont sauvegardés avant écriture (`/var/lib/musubi/backups`).

## Modules

| Module | Rôle | Exemples |
| --- | --- | --- |
| **Tsunagu** 繋ぐ | Réseau et partage | SSH, partage Windows (Samba), partage de dossiers depuis le gestionnaire de fichiers (clic droit, sans fermer la session), mot de passe de partage, ouverture et mémorisation des dossiers des autres ordinateurs, NFS, visibilité mDNS et Windows (wsdd), recherche des appareils du réseau, nom de l'ordinateur |
| **Inku** インク | Impression et numérisation | CUPS, ajout automatique des imprimantes réseau, ajout sans pilote (IPP Everywhere), imprimante par défaut, page de test, détection USB et pilotes selon la marque (HP, Epson, Brother, Canon, Samsung), pilotes génériques, scanners (eSCL/WSD), partage d'imprimantes |
| **Hibiki** 響 | Son | Sortie, micro, volume, sourdine, relance de PipeWire, fréquence adaptée au contenu, installation de la pile PipeWire |
| **Gaming** 遊 | Jeux | Steam (Flatpak), GE-Proton (somme de contrôle vérifiée), outils de compatibilité, GameMode, `vm.max_map_count`, split-lock, Vulkan, pilotes graphiques, architecture 32 bits (Debian) ; ordonnanceur du processeur (LAVD, BPFLAND via `scx_loader`, noyau avec sched_ext) ; préchargement en mémoire des jeux choisis à leur lancement (vmtouch) |
| **Mamori** 守り | Santé et entretien | Espace disque, mémoire, services en échec (redémarrage), erreurs du journal, mises à jour (recherche, installation, automatiques), réparation des installations interrompues, entretien des SSD, limite des journaux, nettoyage, rapport système ; mémoire : mémoire compressée (zram : taille, méthode), swappiness, `/tmp` en mémoire, dossier ultra-rapide en mémoire, Firefox en mémoire (profile-sync-daemon) |
| **Kura** 蔵 | Disques | Santé SMART en mots simples (usure, température, erreurs, données écrites, arrêts brutaux), test rapide avec avancement, montage automatique des disques de données au démarrage (sauvegarde de `/etc/fstab`, essai avant d'enregistrer), surveillance permanente (smartd) |
| **Kudō** 駆動 | Pilotes | Pilote utilisé par chaque composant avec un verdict (complet, générique, à régler), micrologiciels manquants relevés au démarrage, microcode du processeur ; pilotes proposés en priorité depuis les dépôts officiels, NVIDIA et Broadcom depuis les sections non libres de Debian ou RPM Fusion avec accord ; Secure Boot ; calcul sur la carte graphique (OpenCL adapté à la carte et à la distribution, vérifié par un vrai calcul ; prise en charge ROCm des cartes AMD, bibliothèques HIP) ; sources des logiciels : sections non libres de Debian et RPM Fusion libre ou non libre activables d'un clic, autres dépôts ajoutés listés |
| **Kadō** 稼働 | Services | Services en arrière-plan : état, mémoire utilisée, depuis quand, démarrage automatique ; démarrer, arrêter, redémarrer, lancer ou non au démarrage ; services vitaux protégés |
| **Sōbi** 装備 | Appareils | Ce que le bureau ne règle pas : manettes, volants et joysticks détectés (batterie, pilote, conseil), test des boutons et des axes, test des vibrations ; pilotes xpadneo (Xbox en Bluetooth) et xone (adaptateur sans fil Xbox) compilés avec DKMS depuis une version vérifiée ; règles d'accès des manettes ; écrans externes en DDC/CI (luminosité, contraste, volume, entrée). Pour la résolution, le Bluetooth ou la souris : un bouton ouvre les réglages du bureau |
| **Hajime** 始め | Démarrage | Tout le démarrage, du bouton au bureau. Durée étape par étape, ce qui retarde vraiment le démarrage (chaîne critique) et services les plus lents (hors tâches planifiées) ; écran de connexion, connexion automatique, ouverture de la session ; erreurs pendant le démarrage et fin du démarrage précédent (arrêt normal, brutal ou pendant la veille, causes traduites : carte graphique bloquée, mémoire pleine, surchauffe, disque, micrologiciel), journal conservé entre les démarrages ; menu GRUB : délai, système par défaut (premier ou dernier utilisé), autres systèmes (os-prober installé à la demande) ; redémarrer une fois sur une entrée de la carte mère (Windows, autre distribution) ou sur ses réglages ; options du noyau (démarrage silencieux, écran Plymouth, IOMMU, options libres vérifiées) ; noyaux installés et suppression des anciens (toujours deux gardés). Le nouveau menu est généré à part et vérifié avant d'être installé, sauvegardé et annulable |
| **Kaeru** 帰る | Sauvegarde | Sauvegarde quotidienne du dossier personnel sur un disque externe (sauvegardes datées, fichiers inchangés partagés), notification, ouverture d'une sauvegarde dans le gestionnaire de fichiers, restauration sans écraser les fichiers récents |
| **Hashi** 橋 | Transfert entre ordinateurs | Association des ordinateurs du réseau local (code à 4 chiffres), envoi de fichiers d'un clic droit (sous-menu « Envoyer à ▸ ordinateur » dans Nautilus, Dolphin et Nemo, tenu à jour automatiquement, sans fenêtre : notification au départ et à l'arrivée), dossiers partagés en lecture seule, dossier de réception, transferts, diagnostic du pare-feu. Chiffré (TLS 1.3, identités épinglées), sans compte ni cloud. Commande `hashi` incluse |
| **GameShift** | Application intégrée | Matériel, monitoring, performances CPU/GPU (application autonome existante) |

**Profils** : Quotidien, Jeux, Développement, Serveur. Chaque profil applique plusieurs réglages ; chacun reste annulable dans l'historique.

**Mode simple / avancé** : le mode simple affiche un résumé de la machine (à copier pour demander de l'aide) et de grandes tuiles ; les réglages techniques (politique SSH, NFS, qualité audio, split-lock…) n'apparaissent qu'en mode avancé. La page d'accueil se personnalise (ordre et choix des cartes).

## Installation

**Le plus simple** : ouvrir le paquet avec le gestionnaire de logiciels (double-clic), ou :

```bash
sudo apt install ./musubi_0.5.2-1_amd64.deb      # Debian 13, Ubuntu 24.04 et plus récents
sudo dnf install ./musubi-0.5.2-1.fc44.x86_64.rpm  # Fedora 44
```

Au premier lancement, un accueil présente Musubi et propose un profil. L'accueil est un panneau d'icônes par catégorie (à la YaST / Drakconf) : un clic ouvre le module en pleine largeur, « ← Tout voir » ou Échap ramène au panneau ; profils, historique, gestion des modules et mode avancé sont dans le menu ☰ ; taper au clavier lance la recherche.

**Depuis les sources** (développeurs) :

```bash
git clone https://github.com/getsugah/musubi.git && cd musubi
./install.sh                      # dépendances, compilation, installation dans /usr/local
./install.sh --modules tsunagu,inku   # seulement certains modules (les autres restent disponibles)
./install.sh --update             # mise à jour depuis Git en conservant la sélection de modules
./install.sh --uninstall          # désinstallation (historique conservé ; --purge pour tout supprimer)
```

Prérequis gérés par `install.sh` : GTK ≥ 4.12, libadwaita ≥ 1.5, polkit, D-Bus, Rust ≥ 1.92 (proposé via rustup si la distribution fournit une version trop ancienne). Distributions reconnues : familles Debian/Ubuntu, Fedora, openSUSE, Arch.

Construction des paquets : `packaging/build-packages.sh deb|rpm|all` (le `.rpm` se construit dans un conteneur Fedora si la machine n'est pas une Fedora).

Fichiers installés par `install.sh` : binaires dans `/usr/local/bin` et `/usr/local/libexec/musubi`, données dans `/usr/local/share/musubi`, moteur D-Bus (`/usr/share/dbus-1`), politique polkit (`/usr/share/polkit-1/actions`), service systemd (`/etc/systemd/system/musubid.service`), menus contextuels Dolphin, Nemo et Nautilus. La liste exacte est conservée dans `/var/lib/musubi/fichiers-installes`.

## Utilisation

```bash
musubi                          # centre de contrôle
musubi --module tsunagu         # un module seul, dans sa propre fenêtre
musubictl info                  # le système détecté
musubictl show tsunagu --all    # réglages et état réel
musubictl set tsunagu samba on  # « je coche, ça fonctionne »
musubictl run mamori check_updates
musubictl share ~/Musique       # partager un dossier sur le réseau local
musubictl history ; musubictl undo <id>
musubictl profile developpement
musubictl module install|remove|activer|désactiver <module>
```

Depuis un terminal sans session graphique (SSH), polkit ne peut pas demander de mot de passe : utilisez `sudo musubictl …`.

Chaque module est aussi un exécutable autonome : `sudo /usr/local/libexec/musubi/modules/musubi-module-mamori state --human`.

## Développement

```bash
cargo build --workspace && cargo test --workspace
# Moteur sur le bus de session, sans polkit ni root :
MUSUBI_DATA_DIR=$PWD/data MUSUBI_LIBEXEC_DIR=$PWD/target/debug target/debug/musubid --session &
MUSUBI_BUS=session MUSUBI_DATA_DIR=$PWD/data MUSUBI_LIBEXEC_DIR=$PWD/target/debug target/debug/musubictl show mamori
```

Captures pour la documentation : `MUSUBI_CAPTURE=page.png MUSUBI_CAPTURE_ROUTE=module:tsunagu musubi` (voir `crates/musubi-gtk/src/capture.rs`).

## Documentation

- [Architecture](docs/ARCHITECTURE.md) : moteur, modules, interfaces, sécurité.
- [API](docs/API.md) : interface D-Bus `org.musubi.Manager1` et protocole des modules, pour écrire une autre interface (Qt6…).
- [Écrire un module](docs/MODULES.md).
- [Feuille de route](docs/FEUILLE_DE_ROUTE.md).

## Licence

GPL-3.0-or-later. Les crates de Hashi (`crates/hashi*`) restent sous leur licence d'origine, GPL-3.0-only. Les illustrations des en-têtes (`data/illustrations/banners`) sont sous licence [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/deed.fr) (voir `data/illustrations/README.md`).

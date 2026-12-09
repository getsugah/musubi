# Feuille de route

## 0.1 — Fondations (fait)

- Modèle commun, protocole des modules, SDK, moteur D-Bus polkit, client, CLI, interface GTK4/libadwaita.
- Historique, annulation vérifiée, sauvegardes de fichiers, profils, modes standard et avancé, recherche.
- Gestion des modules (réserve locale : installer, désinstaller, masquer), module seul (`--module`).
- Modules Tsunagu, Inku, Hibiki, Gaming, Mamori ; GameShift et Hashi intégrés comme applications.
- `install.sh` (Debian, Fedora, openSUSE, Arch), menus contextuels Dolphin, Nemo et Nautilus.

## 0.2 — Pour tout le monde (fait)

- Paquets `.deb` et `.rpm` (désinstaller un module depuis Musubi le masque, les fichiers restent au gestionnaire de paquets).
- Accueil du premier lancement, rouvrable par « Découvrir Musubi ».
- Messages d'erreur en mots simples (installation en cours, pas d'Internet, logiciel introuvable, disque plein, installation interrompue).
- Partage de dossiers sans fermer la session.
- Kaeru : sauvegarde automatique sur disque externe, restauration.
- Tsunagu : dossiers des autres ordinateurs (ouvrir, mémoriser, oublier).

## 0.3 — Panneau et services (fait)

- Disposition en panneau (choix de l'utilisateur, maquette A) : grille d'icônes par catégorie, plus de colonne latérale, module en pleine largeur avec « ← Tout voir », menu ☰, recherche au clavier, page « Cet ordinateur ».
- Module Services (Kadō) : état, mémoire, ancienneté, démarrage automatique, actions, durée du démarrage, services vitaux protégés.

## 0.4 — Hashi intégré (fait)

- Le moteur de Hashi (crates `hashi-*`) fait partie de Musubi ; l'interface Slint disparaît au profit du module Hashi.
- Association avec code, ordinateurs de confiance, envoi de fichiers, dossiers partagés, transferts, diagnostic.
- Menu contextuel « Envoyer avec Hashi » (Nautilus, Dolphin, Nemo) : fenêtre `musubi --envoyer`.
- Nouvelle requête du moteur : demandes d'association en attente (retrouver un code après avoir fermé la page).

## Prochaines étapes

### Modules

- **Kaeru** : sauvegarde vers un NAS (SMB) et instantanés Btrfs/Snapper ; sauvegarde déclenchée au branchement du disque.
- **Tsunagu** : Wi-Fi et VPN via NetworkManager ; marque-pages réseau pour Dolphin (KDE).
- **Hashi** : parcourir et télécharger les dossiers partagés d'un ordinateur de confiance depuis Musubi (aujourd'hui : commande `hashi ls/get`).
- Dépôt APT/RPM pour les mises à jour automatiques de Musubi.
- **Inku** : ajout des imprimantes USB anciennes avec choix du pilote (PPD), file d'attente et annulation des impressions.
- **Hibiki** : profils de carte son, Bluetooth audio (codecs), égaliseur PipeWire (filter-chain).
- **Gaming** : RPM Fusion / dépôt contrib et i386 pour Steam natif (avec confirmation), MangoHud, gestion des versions de Proton par jeu.
- **Mamori** : SMART des disques, températures, rapport anonymisé enrichi, tâches planifiées.
- Modules transverses : paquets (logithèque légère), services, stockage (disques, montages), sécurité (pare-feu, mises à jour de sécurité), alimentation (profils, batterie).

### Plateforme

- Paquets `.deb` et `.rpm` par module (la réserve locale devient une source parmi d'autres : dépôt de paquets).
- Mises à jour de Musubi et des modules depuis l'interface.
- Traductions (gettext) : l'interface est aujourd'hui en français uniquement.
- Interface Qt6 de référence s'appuyant sur `org.musubi.Manager1`.
- Profils personnalisés (créés depuis l'interface) et export/import.
- Tests d'intégration en machines virtuelles Debian, Fedora, openSUSE et Arch.

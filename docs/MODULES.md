# Écrire un module Musubi

Un module Rust tient en un fichier grâce à `musubi-sdk`. Le SDK fournit le protocole, la validation des valeurs, la vérification après modification, les sauvegardes de fichiers et des aides pour les paquets, services et pare-feu.

## Squelette

```toml
# modules/exemple/Cargo.toml
[package]
name = "musubi-module-exemple"
version.workspace = true
edition.workspace = true

[dependencies]
musubi-sdk.workspace = true
```

```rust
use musubi_sdk::prelude::*;

fn main() {
    let mut m = Module::new("exemple");
    let mut s = m.section("base", "Réglages", "Une phrase d'explication facultative.");

    // Interrupteur système : paquet + service + pare-feu
    s.toggle("ssh", "Accès à distance", "Connexion sécurisée")
        .packages(&["openssh-server"])
        .confirm_off("Les sessions en cours seront coupées.")
        .probe(|cx| {
            let st = systemd::state("ssh.service");
            ItemState::value(st.is_active()).with_detail(systemd::describe(&st))
        })
        .apply(|cx, v| {
            if v.as_bool() == Some(true) {
                pkg::install(cx, &Packages::new(&["openssh-server"]).arch(&["openssh"]))?;
                systemd::enable_now(cx, "ssh.service")?;
                firewall::open(cx, &firewall::SSH)?;
                Ok("Activé.".into())
            } else {
                systemd::disable_now(cx, "ssh.service")?;
                firewall::close(cx, &firewall::SSH)?;
                Ok("Désactivé.".into())
            }
        });

    // Action personnelle avec saisie et résultats
    s.action("cherche", "Rechercher", "Exemple d'action", "Lancer")
        .user()
        .input(InputKind::Text, "Que chercher ?")
        .apply(|cx, v| {
            cx.progress("Recherche…");
            cx.set_rows(vec![Row::new(v.as_str().unwrap_or_default()).value("trouvé")]);
            Ok("Terminé.".into())
        });

    m.run();
}
```

Puis le manifeste `data/modules/exemple.toml` (voir [API.md](API.md#manifeste-de-module)) et l'ajout au workspace (automatique : `modules/*`).

## Règles

- **La sonde mesure le système réel**, jamais un fichier d'état propre au module. Après `apply`, le SDK remesure et signale un échec si la valeur ne correspond pas (`.no_verify()` pour les réglages asynchrones).
- **Indisponible plutôt que trompeur** : `ItemState::unavailable("Activez d'abord …")`. Un réglage déjà fait par la distribution : `.locked("Déjà réglé par la distribution.")`.
- **Messages en français**, courts, sans jargon. Le détail technique va dans l'erreur (`anyhow`), affichée sur demande.
- **Écrire les fichiers avec `files::write`** (sauvegarde, écriture atomique, historique) et préférer les fichiers dédiés (`/etc/…/conf.d/50-musubi.conf`) à la modification des fichiers de la distribution.
- **Noms de paquets par famille** : `Packages::new(&[…]).debian(&[…]).fedora(&[…]).suse(&[…]).arch(&[…])`.
- **Valider les entrées** (noms de services, chemins, noms de partage) avant de les passer à une commande.
- **Contexte** : `system` (par défaut, root via le moteur) ou `.user()` (session de l'utilisateur : son, dossiers personnels). Ne mélangez pas : un élément `user` ne doit pas exiger root.
- **Niveaux** : `.advanced()` pour les réglages techniques, `.hidden()` pour les actions appelées depuis une ligne de liste (`RowAction`).

## Tester

```bash
cargo test -p musubi-module-exemple
target/debug/musubi-module-exemple describe --human
sudo target/debug/musubi-module-exemple state --human
sudo target/debug/musubi-module-exemple set ssh on
```

Le SDK détecte le contexte (`sudo` → utilisateur d'origine via `SUDO_UID`).

## Module dans un autre langage

Le protocole est volontairement simple (arguments + lignes JSON) : un module peut être écrit en Python, en C++ ou en shell tant qu'il respecte [API.md](API.md#2-protocole-des-modules).

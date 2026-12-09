//! Jeux : Steam, Proton, Vulkan et réglages du noyau utiles aux jeux.

use musubi_sdk::prelude::*;
use std::path::{Path, PathBuf};
use std::time::Duration;

const MAP_COUNT_DROPIN: &str = "/etc/sysctl.d/80-musubi-max-map-count.conf";
const SPLIT_LOCK_DROPIN: &str = "/etc/sysctl.d/80-musubi-split-lock.conf";
const MAP_COUNT_GAMING: u64 = 2_147_483_642;
const MAP_COUNT_DEFAULT: u64 = 65_530;
const STEAM_FLATPAK: &str = "com.valvesoftware.Steam";
const GE_API: &str = "https://api.github.com/repos/GloriousEggroll/proton-ge-custom/releases/latest";

fn main() {
    let mut m = Module::new("gaming");
    steam(&mut m);
    proton(&mut m);
    tuning(&mut m);
    graphics(&mut m);
    m.run();
}

/* ───────────── Steam ───────────── */

fn steam_flatpak_installed() -> bool {
    cmd::exists("flatpak") && cmd::ok("flatpak", &["info", STEAM_FLATPAK])
}

fn steam(m: &mut Module) {
    let mut s = m.section("steam", "Steam", "");
    s.info("steam", "Steam").user().keywords(&["steam", "valve"]).probe(|_| {
        let native = cmd::exists("steam");
        let flat = steam_flatpak_installed();
        match (native, flat) {
            (true, true) => ItemState::value("Installé (paquet et Flatpak)").with_health(Health::Good),
            (true, false) => ItemState::value("Installé").with_health(Health::Good),
            (false, true) => ItemState::value("Installé (Flatpak)").with_health(Health::Good),
            _ => ItemState::value("Non installé"),
        }
    });

    s.action("install_steam", "Installer Steam", "Version Flatpak officielle, isolée du système", "Installer")
        .keywords(&["steam", "installer"])
        .confirm("Steam sera installé depuis Flathub, le dépôt Flatpak communautaire (ajouté au système s'il n'est pas déjà configuré).")
        .probe(|cx| {
            if cmd::exists("steam") || steam_flatpak_installed() {
                return ItemState::value(true).locked("Déjà installé").with_health(Health::Good);
            }
            if !cx.sys.flatpak {
                return ItemState::unavailable(match cx.family() {
                    Family::Debian => "Installez d'abord Flatpak, ou le paquet steam-installer (dépôt contrib et architecture i386).",
                    Family::Fedora => "Installez d'abord Flatpak, ou Steam depuis RPM Fusion.",
                    _ => "Installez d'abord Flatpak.",
                });
            }
            ItemState::default()
        })
        .apply(|cx, _| {
            cx.progress("Configuration de Flathub…");
            cmd::check(
                "flatpak",
                &["remote-add", "--if-not-exists", "flathub", "https://dl.flathub.org/repo/flathub.flatpakrepo"],
            )?;
            cx.progress("Téléchargement de Steam et de ses bibliothèques (plusieurs centaines de Mo)…");
            cmd::stream("flatpak", &["install", "-y", "--noninteractive", "flathub", STEAM_FLATPAK], &[], |l| {
                let l = l.trim();
                if !l.is_empty() && l.len() < 120 {
                    cx.progress(l.to_string());
                }
            })?;
            cx.record(Change::Other { description: "Steam (Flatpak) installé".into() });
            Ok("Steam est installé. Il apparaît dans le menu des applications.".into())
        });
}

/* ───────────── Proton ───────────── */

/// Dossiers où Steam cherche les outils de compatibilité.
fn compat_dirs() -> Vec<PathBuf> {
    let home = musubi_sdk::core::paths::home_dir();
    let roots = [
        home.join(".steam/root"),
        home.join(".local/share/Steam"),
        home.join(".var/app/com.valvesoftware.Steam/data/Steam"),
    ];
    let mut out: Vec<PathBuf> = Vec::new();
    for root in roots.into_iter().filter(|r| r.is_dir()) {
        // ~/.steam/root est souvent un lien vers ~/.local/share/Steam : dédoublonner
        let c = std::fs::canonicalize(&root).unwrap_or(root).join("compatibilitytools.d");
        if !out.contains(&c) {
            out.push(c);
        }
    }
    out
}

fn installed_tools() -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    for d in compat_dirs() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            if e.path().is_dir() {
                out.push((e.file_name().to_string_lossy().into_owned(), e.path()));
            }
        }
    }
    out.sort();
    out
}

fn proton(m: &mut Module) {
    let mut s = m.section(
        "proton",
        "Compatibilité Windows",
        "Proton fait tourner les jeux Windows. GE-Proton ajoute des correctifs pour certains jeux (vidéos, anti-triche, lanceurs).",
    );
    s.action("proton_ge", "GE-Proton", "Installe la dernière version publiée", "Installer")
        .user()
        .keywords(&["proton", "ge", "glorious eggroll", "wine"])
        .probe(|_| {
            if compat_dirs().is_empty() {
                return ItemState::unavailable("Lancez Steam une première fois pour créer son dossier.");
            }
            let ge: Vec<String> = installed_tools().into_iter().map(|(n, _)| n).filter(|n| n.starts_with("GE-Proton")).collect();
            match ge.last() {
                Some(v) => ItemState::default().with_detail(format!("Installé : {v}")).with_health(Health::Good),
                None => ItemState::default().with_detail("Non installé"),
            }
        })
        .apply(|cx, _| {
            let dirs = compat_dirs();
            let Some(target) = dirs.first() else { bail!("Dossier de Steam introuvable.") };
            cx.progress("Recherche de la dernière version…");
            let release = cmd::check("curl", &["-fsSL", "--max-time", "20", "-H", "Accept: application/vnd.github+json", GE_API])
                .context("Impossible de joindre GitHub")?;
            let (tag, tar_url, sum_url) = ge_assets(&release).ok_or_else(|| anyhow!("Réponse inattendue de GitHub."))?;
            if dirs.iter().any(|d| d.join(&tag).is_dir()) {
                return Ok(format!("{tag} est déjà installé."));
            }
            let tmp = std::env::temp_dir().join(format!("musubi-ge-{}", std::process::id()));
            std::fs::create_dir_all(&tmp)?;
            let archive = tmp.join(format!("{tag}.tar.gz"));
            cx.progress(format!("Téléchargement de {tag} (environ 500 Mo)…"));
            let res = (|| -> Result<()> {
                cmd::check("curl", &["-fsSL", "--max-time", "1800", "-o", &archive.to_string_lossy(), &tar_url])?;
                cx.progress("Vérification de l'intégrité…");
                let expected = cmd::check("curl", &["-fsSL", "--max-time", "30", &sum_url])?;
                let expected = expected.split_whitespace().next().unwrap_or_default().to_lowercase();
                let actual = cmd::check("sha512sum", &[&archive.to_string_lossy()])?;
                let actual = actual.split_whitespace().next().unwrap_or_default().to_lowercase();
                if expected.len() != 128 || expected != actual {
                    bail!("Somme de contrôle incorrecte : fichier corrompu ou modifié. Installation annulée.");
                }
                cx.progress("Décompression…");
                std::fs::create_dir_all(target)?;
                cmd::check("tar", &["-xzf", &archive.to_string_lossy(), "-C", &target.to_string_lossy()])?;
                Ok(())
            })();
            let _ = std::fs::remove_dir_all(&tmp);
            res?;
            cx.record(Change::Other { description: format!("{tag} installé dans {}", target.display()) });
            Ok(format!("{tag} installé. Redémarrez Steam, puis choisissez-le dans Propriétés → Compatibilité."))
        });

    s.list("tools", "Outils de compatibilité installés", "Aucun outil ajouté (Proton officiel inclus dans Steam)")
        .user()
        .probe(|_| {
            let rows = installed_tools()
                .into_iter()
                .map(|(name, path)| {
                    Row::new(&name).subtitle(path.parent().map(|p| p.display().to_string()).unwrap_or_default()).action(RowAction {
                        item: "remove_tool".into(),
                        label: "Supprimer".into(),
                        value: json!(name),
                        destructive: true,
                        input: None,
                    })
                })
                .collect();
            ItemState::default().with_rows(rows)
        });

    s.action("remove_tool", "Supprimer un outil de compatibilité", "Nom du dossier", "Supprimer")
        .user()
        .hidden()
        .destructive()
        .apply(|_, v| {
            let name = v.as_str().unwrap_or_default();
            if name.is_empty() || name.contains('/') || name.starts_with('.') {
                bail!("Nom invalide.");
            }
            let Some((_, path)) = installed_tools().into_iter().find(|(n, _)| n == name) else {
                bail!("{name} n'est pas installé.");
            };
            std::fs::remove_dir_all(&path)?;
            Ok(format!("{name} supprimé."))
        });
}

/// Extrait (version, archive, somme) de la réponse de l'API GitHub.
fn ge_assets(json: &str) -> Option<(String, String, String)> {
    let v: Value = serde_json::from_str(json).ok()?;
    let tag = v["tag_name"].as_str()?.to_string();
    if tag.contains('/') || tag.contains("..") {
        return None;
    }
    let assets = v["assets"].as_array()?;
    let url = |suffix: &str| {
        assets.iter().find_map(|a| {
            let name = a["name"].as_str()?;
            name.ends_with(suffix).then(|| a["browser_download_url"].as_str().map(String::from)).flatten()
        })
    };
    let tar = url(".tar.gz")?;
    let sum = url(".sha512sum")?;
    if !tar.starts_with("https://github.com/") || !sum.starts_with("https://github.com/") {
        return None;
    }
    Some((tag, tar, sum))
}

/* ───────────── Réglages ───────────── */

fn sysctl_u64(key: &str) -> Option<u64> {
    std::fs::read_to_string(format!("/proc/sys/{}", key.replace('.', "/"))).ok()?.trim().parse().ok()
}

fn tuning(m: &mut Module) {
    let mut s = m.section("tuning", "Réglages pour jouer", "");
    s.action("gamemode", "GameMode", "Donne la priorité au jeu en cours (processeur, carte graphique)", "Installer")
        .keywords(&["gamemode", "feral", "performance"])
        .probe(|cx| {
            if pkg::all_installed(cx, &Packages::new(&["gamemode"])) {
                ItemState::value(true)
                    .locked("Déjà installé")
                    .with_detail("Steam : ajoutez « gamemoderun %command% » aux options de lancement")
                    .with_health(Health::Good)
            } else {
                ItemState::value(false)
            }
        })
        .apply(|cx, _| {
            pkg::install(cx, &Packages::new(&["gamemode"]))?;
            Ok("GameMode installé. Dans Steam : Propriétés → Options de lancement → gamemoderun %command%".into())
        });

    s.toggle(
        "max_map_count",
        "Mémoire étendue pour les jeux récents",
        "Évite des plantages dans certains jeux (vm.max_map_count)",
    )
    .keywords(&["max_map_count", "sysctl", "plantage"])
    .probe(|_| {
        let Some(v) = sysctl_u64("vm.max_map_count") else { return ItemState::unavailable("Valeur illisible.") };
        let ours = Path::new(MAP_COUNT_DROPIN).exists();
        let on = v >= 1_048_576;
        let st = ItemState::value(on).with_detail(format!("Valeur actuelle : {v}"));
        if on && !ours { st.locked("Déjà réglé par la distribution.").with_health(Health::Good) } else { st }
    })
    .apply(|cx, v| {
        if v.as_bool() == Some(true) {
            files::write(cx, MAP_COUNT_DROPIN, &format!("# Géré par Musubi (Jeux)\nvm.max_map_count = {MAP_COUNT_GAMING}\n"), 0o644)?;
            cmd::check("sysctl", &["-q", &format!("vm.max_map_count={MAP_COUNT_GAMING}")])?;
            Ok("Réglage activé.".into())
        } else {
            files::remove(cx, MAP_COUNT_DROPIN)?;
            // Rétablit la valeur des autres fichiers sysctl, sinon la valeur du noyau
            cmd::check("sysctl", &["-q", &format!("vm.max_map_count={MAP_COUNT_DEFAULT}")])?;
            cmd::ok("sysctl", &["-q", "--system"]);
            Ok("Réglage désactivé.".into())
        }
    });

    s.toggle(
        "split_lock",
        "Ne pas ralentir les jeux mal optimisés",
        "Désactive la pénalité « split lock » du noyau, qui fait saccader certains jeux",
    )
    .advanced()
    .keywords(&["split lock", "saccades"])
    .probe(|_| match sysctl_u64("kernel.split_lock_mitigate") {
        None => ItemState::unavailable("Non concerné : processeur ou noyau sans cette protection."),
        Some(v) => ItemState::value(v == 0),
    })
    .apply(|cx, v| {
        if v.as_bool() == Some(true) {
            files::write(cx, SPLIT_LOCK_DROPIN, "# Géré par Musubi (Jeux)\nkernel.split_lock_mitigate = 0\n", 0o644)?;
            cmd::check("sysctl", &["-q", "kernel.split_lock_mitigate=0"])?;
        } else {
            files::remove(cx, SPLIT_LOCK_DROPIN)?;
            cmd::check("sysctl", &["-q", "kernel.split_lock_mitigate=1"])?;
        }
        Ok("Réglage appliqué.".into())
    });

    s.toggle("multiarch", "Programmes 32 bits", "Nécessaire à Steam installé en paquet Debian et à certains jeux")
        .advanced()
        .keywords(&["i386", "32 bits", "multiarch"])
        .probe(|cx| {
            if cx.package_manager() != PackageManager::Apt {
                return ItemState::unavailable("Géré automatiquement par cette distribution.");
            }
            let on = cmd::capture("dpkg", &["--print-foreign-architectures"]).is_some_and(|s| s.lines().any(|l| l.trim() == "i386"));
            ItemState::value(on)
        })
        .apply(|cx, v| {
            if v.as_bool() == Some(true) {
                cmd::check("dpkg", &["--add-architecture", "i386"])?;
                cx.progress("Mise à jour de la liste des paquets…");
                cmd::stream("apt-get", &["update", "-q"], &[], |_| {})?;
                cx.record(Change::Other { description: "Architecture i386 ajoutée".into() });
                Ok("Programmes 32 bits activés.".into())
            } else {
                let out = cmd::run("dpkg", &["--remove-architecture", "i386"])?;
                if !out.success() {
                    bail!("Des programmes 32 bits sont encore installés : désinstallez-les d'abord.");
                }
                cx.record(Change::Other { description: "Architecture i386 retirée".into() });
                Ok("Programmes 32 bits désactivés.".into())
            }
        });
}

/* ───────────── Graphismes ───────────── */

fn driver_note(driver: &str) -> (Health, &'static str) {
    match driver {
        "amdgpu" | "i915" | "xe" | "nvidia" => (Health::Good, "Pilote adapté aux jeux"),
        "nouveau" => (Health::Warning, "Pilote libre limité pour les jeux : préférez le pilote NVIDIA"),
        "radeon" => (Health::Warning, "Ancien pilote : Vulkan indisponible"),
        "virtio-pci" | "virtio_gpu" | "bochs-drm" | "vmwgfx" | "qxl" => (Health::Neutral, "Carte graphique virtuelle"),
        _ => (Health::Neutral, ""),
    }
}

fn graphics(m: &mut Module) {
    let mut s = m.section("graphics", "Carte graphique", "");
    s.list("gpus", "Cartes graphiques", "Aucune carte graphique détectée").probe(|cx| {
        let rows: Vec<Row> = cx
            .sys
            .gpus
            .iter()
            .map(|g| {
                let driver = g.driver.clone().unwrap_or_else(|| "aucun".into());
                let (health, note) = driver_note(&driver);
                let sub = if note.is_empty() { format!("Pilote {driver}") } else { format!("Pilote {driver} · {note}") };
                Row::new(format!("{} {}", g.vendor, g.name)).subtitle(sub).health(health)
            })
            .collect();
        ItemState::default().with_rows(rows)
    });

    s.info("vulkan", "Vulkan").keywords(&["vulkan", "dxvk", "vkd3d"]).probe(|_| {
        if !cmd::exists("vulkaninfo") {
            return ItemState::value("Non vérifié").with_detail("Installez les outils Vulkan pour vérifier");
        }
        let Some(out) = cmd::run_timeout("vulkaninfo", &["--summary"], Duration::from_secs(10)) else {
            return ItemState::value("Ne répond pas").with_health(Health::Warning);
        };
        let devices = vulkan_devices(&out.stdout);
        if devices.is_empty() {
            return ItemState::value("Indisponible").with_health(Health::Error).with_detail("Aucun pilote Vulkan : les jeux Proton ne fonctionneront pas");
        }
        let api = out.stdout.lines().find_map(|l| l.trim().strip_prefix("Vulkan Instance Version:")).map(|s| s.trim().to_string());
        ItemState::value(format!("Vulkan {}", api.unwrap_or_default()).trim().to_string())
            .with_health(Health::Good)
            .with_detail(devices.join(" · "))
    });

    s.action("vulkan_tools", "Outils Vulkan", "Permettent de vérifier la prise en charge de Vulkan", "Installer")
        .advanced()
        .probe(|cx| {
            if pkg::all_installed(cx, &vulkan_tools()) {
                ItemState::value(true).locked("Déjà installés")
            } else {
                ItemState::default()
            }
        })
        .apply(|cx, _| {
            pkg::install(cx, &vulkan_tools())?;
            Ok("Outils Vulkan installés.".into())
        });
}

fn vulkan_tools() -> Packages {
    Packages::new(&["vulkan-tools"])
}

fn vulkan_devices(summary: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for l in summary.lines() {
        if let Some(name) = l.trim().strip_prefix("deviceName") {
            let name = name.trim().trim_start_matches('=').trim().to_string();
            if !name.contains("llvmpipe") && !out.contains(&name) {
                out.push(name);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_release_parsing() {
        let json = r#"{"tag_name":"GE-Proton10-25","assets":[
            {"name":"GE-Proton10-25.sha512sum","browser_download_url":"https://github.com/G/p/releases/download/GE-Proton10-25/GE-Proton10-25.sha512sum"},
            {"name":"GE-Proton10-25.tar.gz","browser_download_url":"https://github.com/G/p/releases/download/GE-Proton10-25/GE-Proton10-25.tar.gz"}]}"#;
        let (tag, tar, sum) = ge_assets(json).unwrap();
        assert_eq!(tag, "GE-Proton10-25");
        assert!(tar.ends_with(".tar.gz") && sum.ends_with(".sha512sum"));
        assert!(ge_assets(&json.replace("https://github.com/", "http://evil/")).is_none());
        assert!(ge_assets(&json.replace("GE-Proton10-25\",\"assets", "../x\",\"assets")).is_none());
    }

    #[test]
    fn vulkan_summary() {
        let s = "Devices:\n========\nGPU0:\n\tdeviceName         = AMD Radeon RX 6800 XT (RADV NAVI21)\nGPU1:\n\tdeviceName         = llvmpipe (LLVM 19.1.7, 256 bits)\n";
        assert_eq!(vulkan_devices(s), ["AMD Radeon RX 6800 XT (RADV NAVI21)"]);
        assert_eq!(driver_note("nouveau").0, Health::Warning);
    }
}

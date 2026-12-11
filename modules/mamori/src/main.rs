//! Mamori (守り, « protection ») : santé, mises à jour et entretien du système.

use musubi_sdk::core::system::{SystemInfo, human_bytes, human_duration};
use musubi_sdk::prelude::*;
use std::path::Path;
use std::time::Duration;

mod memory;

const APT_AUTO: &str = "/etc/apt/apt.conf.d/20auto-upgrades";
const DNF_AUTO: &str = "/etc/dnf/automatic.conf";
const JOURNAL_DROPIN: &str = "/etc/systemd/journald.conf.d/50-musubi.conf";
const JOURNAL_DROPIN_TEXT: &str = "# Géré par Musubi (Mamori)\n[Journal]\nSystemMaxUse=500M\n";

fn main() {
    let mut m = Module::new("mamori");
    health(&mut m);
    updates(&mut m);
    upkeep(&mut m);
    cleanup(&mut m);
    memory::section(&mut m);
    m.run();
}

/* ───────────── Santé ───────────── */

/// (taille, disponible) du système de fichiers contenant `path`.
fn fs_usage(path: &str) -> Option<(u64, u64)> {
    let out = cmd::capture("df", &["-B1", "--output=size,avail", path])?;
    let line = out.lines().nth(1)?;
    let mut it = line.split_whitespace().map(|v| v.parse::<u64>().ok());
    Some((it.next()??, it.next()??))
}

fn failed_units() -> Vec<(String, String)> {
    cmd::capture("systemctl", &["--failed", "--plain", "--no-legend", "--no-pager"])
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            let unit = f.next()?.to_string();
            let desc = f.skip(3).collect::<Vec<_>>().join(" ");
            Some((unit, desc))
        })
        .collect()
}

fn valid_unit(name: &str) -> bool {
    !name.is_empty() && name.len() < 256 && name.chars().all(|c| c.is_ascii_alphanumeric() || "@._-:\\".contains(c))
}

fn health(m: &mut Module) {
    let mut s = m.section("health", "Santé du système", "");
    s.info("disk", "Espace disque (système)").keywords(&["disque", "espace", "stockage"]).probe(|_| {
        let Some((size, avail)) = fs_usage("/") else { return ItemState::unavailable("Mesure impossible.") };
        let ratio = avail as f64 / size.max(1) as f64;
        let st = ItemState::value(format!("{} libres sur {}", human_bytes(avail), human_bytes(size)));
        if ratio < 0.03 {
            st.with_health(Health::Error).with_detail("Disque presque plein : libérez de l'espace")
        } else if ratio < 0.10 {
            st.with_health(Health::Warning).with_detail("Moins de 10 % d'espace libre")
        } else {
            st.with_health(Health::Good)
        }
    });

    s.info("memory", "Mémoire").probe(|cx| {
        let total = cx.sys.memory_bytes;
        let avail = cx.sys.memory_available_bytes;
        if total == 0 {
            return ItemState::unavailable("Mesure impossible.");
        }
        ItemState::value(format!("{} disponibles sur {}", human_bytes(avail), human_bytes(total)))
            .with_health(if (avail as f64) < total as f64 * 0.1 { Health::Warning } else { Health::Good })
    });

    s.info("uptime", "Allumé depuis").probe(|cx| ItemState::value(human_duration(cx.sys.uptime_seconds)));

    s.list("failed", "Services en échec", "Aucun service en échec")
        .keywords(&["erreur", "service", "panne"])
        .probe(|_| {
            let rows: Vec<Row> = failed_units()
                .into_iter()
                .map(|(unit, desc)| {
                    Row::new(&unit).subtitle(desc).health(Health::Error).action(RowAction {
                        item: "restart_unit".into(),
                        label: "Redémarrer".into(),
                        value: json!(unit),
                        destructive: false,
                        input: None,
                    })
                })
                .collect();
            let st = ItemState::default();
            if rows.is_empty() {
                st.with_rows(rows).with_health(Health::Good)
            } else {
                st.with_detail(format!("{} service(s) en échec", rows.len())).with_health(Health::Error).with_rows(rows)
            }
        });

    s.info("errors", "Erreurs depuis le démarrage").advanced().probe(|_| {
        let Some(out) = cmd::run_timeout("journalctl", &["-p", "3", "-b", "-q", "--no-pager", "-o", "cat"], Duration::from_secs(10))
        else {
            return ItemState::unavailable("Lecture du journal impossible.");
        };
        let n = out.stdout.lines().count();
        ItemState::value(n as u64).with_detail(match n {
            0 => "Aucune erreur enregistrée".to_string(),
            n => format!("{n} message(s) d'erreur dans le journal"),
        })
    });

    s.action("restart_unit", "Redémarrer un service", "Nom du service", "Redémarrer")
        .hidden()
        .apply(|cx, v| {
            let unit = v.as_str().unwrap_or_default();
            if !valid_unit(unit) {
                bail!("Nom de service invalide.");
            }
            cmd::check("systemctl", &["reset-failed", "--", unit]).ok();
            systemd::restart(cx, unit)?;
            let st = systemd::state(unit);
            if st.is_failed() {
                bail!("{unit} est de nouveau en échec. Consultez « journalctl -u {unit} ».");
            }
            cx.record(Change::Other { description: format!("Service {unit} redémarré") });
            Ok(format!("{unit} redémarré."))
        });

    s.action("report", "Rapport système", "Fichier texte à joindre à une demande d'aide", "Créer")
        .user()
        .keywords(&["rapport", "diagnostic", "aide", "support"])
        .apply(|cx, _| {
            cx.progress("Rédaction du rapport…");
            let path = write_report(&cx.sys)?;
            cx.set_rows(vec![Row::new(path.clone()).subtitle("Aucune donnée n'a été envoyée : le fichier reste sur cet ordinateur.")]);
            Ok(format!("Rapport enregistré : {path}"))
        });
}

fn write_report(sys: &SystemInfo) -> Result<String> {
    let mut r = String::new();
    r.push_str("Rapport système Musubi\n======================\n\n");
    r.push_str(&format!("Distribution : {}\nNoyau : {}\n", sys.os.pretty_name, sys.kernel));
    r.push_str(&format!("Machine : {} {}\n", sys.vendor.as_deref().unwrap_or(""), sys.product.as_deref().unwrap_or("")));
    r.push_str(&format!("Processeur : {} ({} fils)\nMémoire : {}\n", sys.cpu, sys.cpu_threads, human_bytes(sys.memory_bytes)));
    for g in &sys.gpus {
        r.push_str(&format!("Carte graphique : {} {} (pilote {})\n", g.vendor, g.name, g.driver.as_deref().unwrap_or("?")));
    }
    for d in &sys.disks {
        r.push_str(&format!("Disque : {} {} {} {}\n", d.name, d.kind, human_bytes(d.size_bytes), d.model.as_deref().unwrap_or("")));
    }
    r.push_str(&format!("Bureau : {}\n", sys.current_desktop.as_deref().unwrap_or("?")));
    r.push_str(&format!("Session : {}\nAllumé depuis : {}\n", sys.session_type.as_deref().unwrap_or("?"), human_duration(sys.uptime_seconds)));
    if let Some((size, avail)) = fs_usage("/") {
        r.push_str(&format!("Espace libre (/) : {} sur {}\n", human_bytes(avail), human_bytes(size)));
    }
    r.push_str("\nServices en échec\n-----------------\n");
    let failed = failed_units();
    if failed.is_empty() {
        r.push_str("aucun\n");
    }
    for (u, d) in failed {
        r.push_str(&format!("{u}  {d}\n"));
    }
    r.push_str("\nDernières erreurs du journal (accessibles à l'utilisateur)\n-----------------------------------------------------------\n");
    let errors = cmd::run_timeout("journalctl", &["-p", "3", "-b", "-q", "--no-pager", "-n", "50"], Duration::from_secs(10))
        .map(|o| o.stdout)
        .unwrap_or_default();
    r.push_str(&anonymize(&errors, sys));
    let home = musubi_sdk::core::paths::home_dir();
    let path = home.join(format!("rapport-musubi-{}.txt", musubi_sdk::core::journal::now()));
    std::fs::write(&path, r)?;
    Ok(path.to_string_lossy().into_owned())
}

/// Remplace le nom de la machine et de l'utilisateur dans le rapport.
fn anonymize(text: &str, sys: &SystemInfo) -> String {
    let mut t = text.replace(&sys.hostname, "<machine>");
    if let Ok(user) = std::env::var("USER")
        && user.len() > 2 {
            t = t.replace(&user, "<utilisateur>");
        }
    t
}

/* ───────────── Mises à jour ───────────── */

fn list_updates(cx: &Ctx) -> Result<Vec<Row>> {
    let rows = match cx.package_manager() {
        PackageManager::Apt => {
            cx.progress("Mise à jour de la liste des paquets…");
            cmd::stream("apt-get", &["update", "-q"], &[], |_| {})?;
            let out = cmd::check("apt-get", &["-s", "-q", "upgrade", "--with-new-pkgs"])?;
            out.lines()
                .filter_map(|l| {
                    // Inst paquet [ancienne] (nouvelle dépôt [arch])
                    let rest = l.strip_prefix("Inst ")?;
                    let name = rest.split_whitespace().next()?.to_string();
                    let new = rest.split('(').nth(1)?.split_whitespace().next()?.to_string();
                    Some(Row::new(name).value(new))
                })
                .collect()
        }
        PackageManager::Dnf => {
            cx.progress("Recherche des mises à jour…");
            let out = cmd::run("dnf", &["-q", "check-update"])?;
            if out.code != 0 && out.code != 100 {
                bail!("dnf check-update a échoué : {}", out.stderr.trim());
            }
            out.stdout
                .lines()
                .filter(|l| !l.trim().is_empty() && !l.starts_with(' ') && !l.starts_with("Obsoleting"))
                .filter_map(|l| {
                    let mut f = l.split_whitespace();
                    let name = f.next()?;
                    let ver = f.next()?;
                    Some(Row::new(name.rsplit_once('.').map(|(n, _)| n).unwrap_or(name)).value(ver))
                })
                .collect()
        }
        PackageManager::Zypper => {
            cx.progress("Recherche des mises à jour…");
            cmd::check("zypper", &["-q", "refresh"])?;
            let out = cmd::check("zypper", &["-q", "list-updates"])?;
            out.lines()
                .filter(|l| l.starts_with("v "))
                .filter_map(|l| {
                    let f: Vec<&str> = l.split('|').map(str::trim).collect();
                    Some(Row::new(*f.get(2)?).value(*f.get(4)?))
                })
                .collect()
        }
        PackageManager::Pacman => {
            if !cmd::exists("checkupdates") {
                bail!("Installez pacman-contrib pour rechercher les mises à jour sans risque.");
            }
            let out = cmd::run("checkupdates", &[])?;
            out.stdout
                .lines()
                .filter_map(|l| {
                    let f: Vec<&str> = l.split_whitespace().collect();
                    Some(Row::new(*f.first()?).value(*f.get(3)?))
                })
                .collect()
        }
        PackageManager::RpmOstree => bail!("Système immuable : les mises à jour se font par image (rpm-ostree upgrade)."),
        PackageManager::Unknown => bail!("Gestionnaire de paquets non reconnu."),
    };
    Ok(rows)
}

fn install_updates(cx: &mut Ctx) -> Result<()> {
    match cx.package_manager() {
        PackageManager::Apt => {
            cx.progress("Mise à jour de la liste des paquets…");
            cmd::stream("apt-get", &["update", "-q"], &[], |_| {})?;
            cx.progress("Installation des mises à jour…");
            let progress = |line: &str| {
                let f: Vec<&str> = line.splitn(4, ':').collect();
                if f.len() == 4 && (f[0] == "pmstatus" || f[0] == "dlstatus")
                    && let Ok(p) = f[2].parse::<f64>() {
                        let base = if f[0] == "dlstatus" { 0.0 } else { 0.5 };
                        cx.progress_fraction(musubi_sdk::pkg::apt_message_fr(f[3].trim()), base + p / 200.0);
                    }
            };
            cmd::stream(
                "apt-get",
                &["-y", "-q", "-o", "APT::Status-Fd=1", "-o", "Dpkg::Options::=--force-confold", "upgrade", "--with-new-pkgs"],
                &[("DEBIAN_FRONTEND", "noninteractive")],
                progress,
            )?;
        }
        PackageManager::Dnf => {
            cx.progress("Installation des mises à jour…");
            cmd::stream("dnf", &["-y", "upgrade"], &[], |_| {})?;
        }
        PackageManager::Zypper => {
            cx.progress("Installation des mises à jour…");
            cmd::stream("zypper", &["--non-interactive", "update"], &[], |_| {})?;
        }
        PackageManager::Pacman => {
            cx.progress("Installation des mises à jour…");
            cmd::stream("pacman", &["-Syu", "--noconfirm"], &[], |_| {})?;
        }
        _ => bail!("Mise à jour non prise en charge sur ce système."),
    }
    cx.record(Change::Other { description: "Mises à jour installées".into() });
    Ok(())
}

fn reboot_required() -> bool {
    Path::new("/run/reboot-required").exists()
        || cmd::run("needs-restarting", &["-r"]).is_ok_and(|o| o.code == 1)
}

fn updates(m: &mut Module) {
    let mut s = m.section("updates", "Mises à jour", "");
    s.action("check_updates", "Mises à jour disponibles", "Interroge les dépôts de la distribution", "Rechercher")
        .keywords(&["mise à jour", "update", "upgrade"])
        .probe(|_| {
            let st = ItemState::default();
            if reboot_required() { st.with_detail("Redémarrage nécessaire pour terminer une mise à jour").with_health(Health::Warning) } else { st }
        })
        .apply(|cx, _| {
            let rows = list_updates(cx)?;
            let n = rows.len();
            cx.set_rows(rows);
            Ok(match n {
                0 => "Le système est à jour.".into(),
                1 => "1 mise à jour disponible.".into(),
                n => format!("{n} mises à jour disponibles."),
            })
        });

    s.action("repair", "Réparer les installations interrompues", "Termine une installation coupée (panne de courant, fenêtre fermée…)", "Réparer")
        .keywords(&["réparer", "dpkg", "interrompu", "cassé"])
        .probe(|cx| {
            if cx.package_manager() != PackageManager::Apt {
                return ItemState::unavailable("Non nécessaire sur cette distribution.");
            }
            // dpkg laisse des fichiers dans updates/ quand une opération a été coupée
            let interrupted = std::fs::read_dir("/var/lib/dpkg/updates").map(|r| r.count() > 0).unwrap_or(false);
            let broken = cmd::capture("dpkg", &["--audit"]).is_some_and(|o| !o.trim().is_empty());
            if interrupted || broken {
                ItemState::default().with_detail("Une installation est restée inachevée").with_health(Health::Warning)
            } else {
                ItemState::value(true).locked("Rien à réparer")
            }
        })
        .apply(|cx, _| {
            cx.progress("Fin des installations interrompues…");
            cmd::stream("dpkg", &["--configure", "-a", "--force-confold"], &[("DEBIAN_FRONTEND", "noninteractive")], |_| {})?;
            cx.progress("Réparation des dépendances…");
            cmd::stream("apt-get", &["-f", "install", "-y", "-q"], &[("DEBIAN_FRONTEND", "noninteractive")], |_| {})?;
            cx.record(Change::Other { description: "Installations interrompues terminées".into() });
            Ok("Le système de paquets est réparé.".into())
        });

    s.action("install_updates", "Installer les mises à jour", "Paquets de la distribution, sans supprimer de logiciel", "Mettre à jour")
        .confirm("Les mises à jour vont être téléchargées et installées. Évitez d'éteindre l'ordinateur pendant l'opération.")
        .apply(|cx, _| {
            install_updates(cx)?;
            Ok(if reboot_required() { "Mises à jour installées. Redémarrez pour les terminer.".into() } else { "Mises à jour installées.".into() })
        });

    s.toggle("auto_updates", "Mises à jour automatiques", "Installe chaque jour les correctifs de sécurité, en arrière-plan")
        .keywords(&["automatique", "sécurité", "unattended"])
        .probe(|cx| match cx.package_manager() {
            PackageManager::Apt => {
                if !pkg::all_installed(cx, &Packages::new(&["unattended-upgrades"])) {
                    return ItemState::value(false).with_detail("Sera installé à l'activation (unattended-upgrades)");
                }
                let v = cmd::capture("apt-config", &["dump", "APT::Periodic::Unattended-Upgrade"]).unwrap_or_default();
                ItemState::value(v.contains("\"1\""))
            }
            PackageManager::Dnf => {
                let timer = dnf_timer();
                let st = systemd::state(timer);
                let apply = files::read(DNF_AUTO)
                    .and_then(|t| musubi_sdk::files::ini::get(&t, "commands", "apply_updates"))
                    .is_some_and(|v| v == "yes" || v == "True" || v == "true");
                ItemState::value(st.is_enabled() && apply)
            }
            _ => ItemState::unavailable("Pas encore pris en charge sur cette distribution."),
        })
        .apply(|cx, v| {
            let on = v.as_bool() == Some(true);
            match cx.package_manager() {
                PackageManager::Apt => {
                    if on {
                        pkg::install(cx, &Packages::new(&["unattended-upgrades"]))?;
                    }
                    let flag = if on { "1" } else { "0" };
                    files::write(
                        cx,
                        APT_AUTO,
                        &format!("APT::Periodic::Update-Package-Lists \"{flag}\";\nAPT::Periodic::Unattended-Upgrade \"{flag}\";\n"),
                        0o644,
                    )?;
                    if on {
                        systemd::enable_now(cx, "apt-daily.timer")?;
                        systemd::enable_now(cx, "apt-daily-upgrade.timer")?;
                    }
                }
                PackageManager::Dnf => {
                    let dnf5 = Path::new("/usr/bin/dnf5").exists();
                    if on {
                        pkg::install(cx, &Packages::new(&[if dnf5 { "dnf5-plugin-automatic" } else { "dnf-automatic" }]))?;
                        let text = files::read(DNF_AUTO).unwrap_or_default();
                        let t = musubi_sdk::files::ini::set(&text, "commands", "apply_updates", Some("yes"));
                        files::write(cx, DNF_AUTO, &t, 0o644)?;
                        systemd::enable_now(cx, dnf_timer())?;
                    } else {
                        systemd::disable_now(cx, dnf_timer())?;
                    }
                }
                _ => bail!("Pas encore pris en charge sur cette distribution."),
            }
            Ok(if on { "Mises à jour automatiques activées." } else { "Mises à jour automatiques désactivées." }.into())
        });
}

fn dnf_timer() -> &'static str {
    if Path::new("/usr/bin/dnf5").exists() { "dnf5-automatic.timer" } else { "dnf-automatic.timer" }
}

/* ───────────── Entretien automatique ───────────── */

fn upkeep(m: &mut Module) {
    let mut s = m.section("upkeep", "Entretien automatique", "");
    s.toggle("fstrim", "Entretien des SSD", "Optimisation hebdomadaire (TRIM) qui préserve les performances")
        .keywords(&["ssd", "trim", "nvme"])
        .probe(|cx| {
            if cx.sys.disks.iter().all(|d| d.kind == "hdd") {
                return ItemState::unavailable("Aucun SSD détecté.");
            }
            let st = systemd::state("fstrim.timer");
            if !st.exists() {
                return ItemState::unavailable("fstrim.timer absent (util-linux).");
            }
            ItemState::value(st.is_enabled()).with_detail(if st.is_enabled() { "Chaque semaine" } else { "Désactivé" })
        })
        .apply(|cx, v| {
            if v.as_bool() == Some(true) {
                systemd::enable_now(cx, "fstrim.timer")?;
                Ok("Entretien des SSD activé.".into())
            } else {
                systemd::disable_now(cx, "fstrim.timer")?;
                Ok("Entretien des SSD désactivé.".into())
            }
        });

    s.toggle("journal_limit", "Limiter les journaux à 500 Mo", "Évite que les journaux système occupent des gigaoctets")
        .advanced()
        .keywords(&["journal", "logs", "journald"])
        .probe(|_| ItemState::value(files::read(JOURNAL_DROPIN).is_some_and(|t| t == JOURNAL_DROPIN_TEXT)))
        .apply(|cx, v| {
            if v.as_bool() == Some(true) {
                files::write(cx, JOURNAL_DROPIN, JOURNAL_DROPIN_TEXT, 0o644)?;
            } else {
                files::remove(cx, JOURNAL_DROPIN)?;
            }
            systemd::restart(cx, "systemd-journald.service")?;
            Ok("Limite des journaux mise à jour.".into())
        });
}

/* ───────────── Libérer de l'espace ───────────── */

fn dir_size(path: &str) -> Option<u64> {
    if !Path::new(path).exists() {
        return Some(0);
    }
    let out = cmd::run_timeout("du", &["-sb", path], Duration::from_secs(15))?;
    out.stdout.split_whitespace().next()?.parse().ok()
}

fn package_cache_dir(pm: PackageManager) -> Option<&'static str> {
    match pm {
        PackageManager::Apt => Some("/var/cache/apt/archives"),
        PackageManager::Dnf => Some(if Path::new("/var/cache/libdnf5").exists() { "/var/cache/libdnf5" } else { "/var/cache/dnf" }),
        PackageManager::Zypper => Some("/var/cache/zypp/packages"),
        PackageManager::Pacman => Some("/var/cache/pacman/pkg"),
        _ => None,
    }
}

fn journal_usage() -> Option<String> {
    // « Archived and active journals take up 1.2G in the file system. »
    let out = cmd::capture("journalctl", &["--disk-usage"])?;
    let v = out.split("take up ").nth(1)?.split_whitespace().next()?.to_string();
    Some(v.replace('G', " Go").replace('M', " Mo").replace('K', " Ko").replace('.', ","))
}

fn cleanup(m: &mut Module) {
    let mut s = m.section("cleanup", "Libérer de l'espace", "");
    s.action("clean_packages", "Paquets téléchargés", "Copies conservées après installation, inutiles ensuite", "Vider")
        .keywords(&["cache", "nettoyer", "espace"])
        .probe(|cx| {
            let Some(dir) = package_cache_dir(cx.package_manager()) else { return ItemState::unavailable("Non pris en charge.") };
            match dir_size(dir) {
                Some(n) if n < 1024 * 1024 => ItemState::value(n as f64).locked("Déjà vide"),
                Some(n) => ItemState::value(n as f64).with_detail(human_bytes(n)),
                None => ItemState::default(),
            }
        })
        .apply(|cx, _| {
            let before = package_cache_dir(cx.package_manager()).and_then(dir_size).unwrap_or(0);
            match cx.package_manager() {
                PackageManager::Apt => cmd::check("apt-get", &["clean"])?,
                PackageManager::Dnf => cmd::check("dnf", &["clean", "packages"])?,
                PackageManager::Zypper => cmd::check("zypper", &["clean", "--all"])?,
                PackageManager::Pacman => cmd::check("pacman", &["-Sc", "--noconfirm"])?,
                _ => bail!("Non pris en charge."),
            };
            let after = package_cache_dir(cx.package_manager()).and_then(dir_size).unwrap_or(0);
            Ok(format!("{} libérés.", human_bytes(before.saturating_sub(after))))
        });

    s.action("vacuum_journal", "Anciens journaux système", "Garde les 200 derniers Mo", "Réduire")
        .probe(|_| match journal_usage() {
            Some(u) => ItemState::default().with_detail(format!("Occupent {u}")),
            None => ItemState::default(),
        })
        .apply(|cx, _| {
            cmd::check("journalctl", &["--vacuum-size=200M"])?;
            cx.record(Change::Other { description: "Journaux système réduits à 200 Mo".into() });
            Ok(format!("Journaux réduits{}.", journal_usage().map(|u| format!(" : {u}")).unwrap_or_default()))
        });

    s.action("clean_thumbnails", "Miniatures d'images", "Recréées automatiquement au besoin", "Vider")
        .user()
        .probe(|_| {
            let dir = musubi_sdk::core::paths::home_dir().join(".cache/thumbnails");
            match dir_size(&dir.to_string_lossy()) {
                Some(n) if n < 1024 * 1024 => ItemState::value(n as f64).locked("Déjà vide"),
                Some(n) => ItemState::value(n as f64).with_detail(human_bytes(n)),
                None => ItemState::default(),
            }
        })
        .apply(|_, _| {
            let dir = musubi_sdk::core::paths::home_dir().join(".cache/thumbnails");
            let before = dir_size(&dir.to_string_lossy()).unwrap_or(0);
            if dir.is_dir() {
                for e in std::fs::read_dir(&dir)?.flatten() {
                    let p = e.path();
                    if p.is_dir() { std::fs::remove_dir_all(&p)? } else { std::fs::remove_file(&p)? }
                }
            }
            Ok(format!("{} libérés.", human_bytes(before)))
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unit_names_are_validated() {
        assert!(valid_unit("getty@tty1.service"));
        assert!(!valid_unit("x; rm -rf /"));
        assert!(!valid_unit(""));
    }
}

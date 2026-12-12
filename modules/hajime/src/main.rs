//! Hajime (始め, « le commencement ») : le démarrage de l'ordinateur.
//!
//! - durée du démarrage, étape par étape ;
//! - menu de démarrage (GRUB) : délai, système par défaut, autres systèmes (os-prober) ;
//! - redémarrer une fois sur une entrée de la carte mère (UEFI) ou sur ses réglages ;
//! - options du noyau, noyaux installés.
//!
//! Sécurité : toujours les outils de la distribution ; le nouveau menu est généré à part,
//! vérifié (grub-script-check), puis seulement installé, sauvegardé et annulable. Jamais de
//! réinstallation du chargeur, de la partition EFI ni d'un autre système.

mod efi;
mod grubcfg;
mod journal;
mod timing;

use musubi_sdk::core::system::human_bytes;
use musubi_sdk::prelude::*;
use std::path::{Path, PathBuf};

const DEFAULT: &str = "/etc/default/grub";
const TMP_CFG: &str = "/run/musubi-hajime-grub.cfg";

/* ───────────── Chargeur de démarrage ───────────── */

#[derive(Debug, Clone)]
struct Grub {
    cfg: PathBuf,
    mkconfig: &'static str,
    check: &'static str,
    /// Fedora : entrées BLS (/boot/loader/entries) qui portent les options du noyau.
    bls: bool,
}

fn grub() -> Option<Grub> {
    if !Path::new(DEFAULT).exists() {
        return None;
    }
    if cmd::exists("grub2-mkconfig") {
        let bls = std::fs::read_dir("/boot/loader/entries").map(|mut d| d.next().is_some()).unwrap_or(false);
        Some(Grub { cfg: "/boot/grub2/grub.cfg".into(), mkconfig: "grub2-mkconfig", check: "grub2-script-check", bls })
    } else if cmd::exists("grub-mkconfig") {
        Some(Grub { cfg: "/boot/grub/grub.cfg".into(), mkconfig: "grub-mkconfig", check: "grub-script-check", bls: false })
    } else {
        None
    }
}

fn loader_name() -> String {
    if grub().is_some() {
        "GRUB".into()
    } else if cmd::ok("bootctl", &["is-installed"]) {
        "systemd-boot".into()
    } else if Path::new("/boot/efi/EFI/refind").exists() {
        "rEFInd".into()
    } else if Path::new("/boot/limine.conf").exists() || Path::new("/boot/efi/limine.conf").exists() {
        "Limine".into()
    } else {
        "inconnu".into()
    }
}

fn no_grub() -> ItemState {
    ItemState::unavailable(format!("Chargeur {} : réglage pas encore pris en charge par Musubi (GRUB seulement).", loader_name()))
}

fn secure_boot() -> bool {
    let Ok(rd) = std::fs::read_dir("/sys/firmware/efi/efivars") else { return false };
    rd.flatten()
        .find(|e| e.file_name().to_string_lossy().starts_with("SecureBoot-"))
        .and_then(|e| std::fs::read(e.path()).ok())
        .is_some_and(|b| b.last() == Some(&1))
}

/// Un fichier de /etc/default/grub.d redéfinit-il cette variable ? (il aurait le dernier mot)
fn overridden(key: &str) -> Option<String> {
    let rd = std::fs::read_dir("/etc/default/grub.d").ok()?;
    rd.flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".cfg"))
        .find(|e| files::read(e.path()).is_some_and(|t| grubcfg::get(&t, key).is_some()))
        .map(|e| e.path().display().to_string())
}

fn default_text() -> String {
    files::read(DEFAULT).unwrap_or_default()
}

/// Génère le menu à part, le vérifie, puis l'installe (sauvegardé, annulable).
fn regenerate(cx: &mut Ctx, g: &Grub) -> Result<()> {
    cx.progress("Génération du menu de démarrage…");
    let _ = std::fs::remove_file(TMP_CFG);
    // La langue du système, sinon le menu généré par le moteur passe en anglais
    let lang = ["/etc/default/locale", "/etc/locale.conf"]
        .iter()
        .find_map(|f| files::read(f).and_then(|t| t.lines().find_map(|l| l.trim().strip_prefix("LANG=").map(|v| v.trim_matches('"').to_string()))))
        .filter(|l| l.chars().all(|c| c.is_ascii_alphanumeric() || "_.@-".contains(c)))
        .unwrap_or_else(|| "C.UTF-8".into());
    let mut out = String::new();
    let generated = cmd::stream(g.mkconfig, &["-o", TMP_CFG], &[("LANG", &lang), ("LANGUAGE", &lang)], |l| {
        out.push_str(l);
        out.push('\n');
    });
    let res = (|| -> Result<()> {
        generated.map_err(|e| e.context("Le menu de démarrage n'a pas pu être généré"))?;
        cx.progress("Vérification du menu…");
        cmd::check(g.check, &[TMP_CFG]).map_err(|e| e.context("Le menu généré contient une erreur"))?;
        let new = std::fs::read_to_string(TMP_CFG)?;
        if new.trim().is_empty() {
            bail!("Le menu généré est vide.");
        }
        let mode = std::fs::metadata(&g.cfg).map(|m| std::os::unix::fs::PermissionsExt::mode(&m.permissions()) & 0o777).unwrap_or(0o600);
        files::write(cx, &g.cfg, &new, mode)?;
        Ok(())
    })();
    let _ = std::fs::remove_file(TMP_CFG);
    res
}

/// Modifie /etc/default/grub puis régénère ; en cas d'échec, rien n'est changé.
fn change_default(cx: &mut Ctx, g: &Grub, edit: impl FnOnce(&str) -> String) -> Result<()> {
    let old = default_text();
    let new = edit(&old);
    if new == old {
        return Ok(());
    }
    files::write(cx, DEFAULT, &new, 0o644)?;
    if let Err(e) = regenerate(cx, g) {
        std::fs::write(DEFAULT, &old)?;
        return Err(e.context("Rien n'a été modifié"));
    }
    Ok(())
}

/* ───────────── Options du noyau ───────────── */

/// Variable qui porte les options modifiables : celles du démarrage normal sur Debian,
/// toutes les options sur Fedora (pas de mode de dépannage séparé).
fn cmdline_var(g: &Grub) -> &'static str {
    if g.bls { "GRUB_CMDLINE_LINUX" } else { "GRUB_CMDLINE_LINUX_DEFAULT" }
}

fn current_options(g: &Grub) -> String {
    grubcfg::get(&default_text(), cmdline_var(g)).unwrap_or_default()
}

/// Ajoute ou retire des options : /etc/default/grub (noyaux futurs) et, sur Fedora,
/// les entrées des noyaux déjà installés. Tout est sauvegardé et annulable.
fn change_options(cx: &mut Ctx, g: &Grub, add: &[&str], remove: &[&str]) -> Result<()> {
    let var = cmdline_var(g);
    change_default(cx, g, |t| {
        let cur = grubcfg::get(t, var).unwrap_or_default();
        grubcfg::set(t, var, Some(&grubcfg::edit_tokens(&cur, add, remove)))
    })?;
    if g.bls
        && let Ok(rd) = std::fs::read_dir("/boot/loader/entries")
    {
        for e in rd.flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".conf")) {
            if let Some(new) = files::read(e.path()).and_then(|t| grubcfg::bls_edit(&t, add, remove)) {
                files::write(cx, e.path(), &new, 0o644)?;
            }
        }
    }
    Ok(())
}

fn has_options(g: &Grub, opts: &[&str]) -> bool {
    let cur = grubcfg::tokens(&current_options(g));
    opts.iter().all(|o| cur.iter().any(|c| c == o))
}

fn splash_token(g: &Grub) -> &'static str {
    if g.bls { "rhgb" } else { "splash" }
}

fn iommu_tokens() -> &'static [&'static str] {
    let intel = files::read("/proc/cpuinfo").is_some_and(|c| c.contains("GenuineIntel"));
    if intel { &["intel_iommu=on", "iommu=pt"] } else { &["amd_iommu=on", "iommu=pt"] }
}

fn option_toggle(cx: &mut Ctx, v: &Value, opts: &[&str], label: &str) -> Result<String> {
    let g = grub().ok_or_else(|| anyhow!("Chargeur non pris en charge."))?;
    let on = v.as_bool() == Some(true);
    if on { change_options(cx, &g, opts, &[])? } else { change_options(cx, &g, &[], opts)? }
    Ok(format!("{label} {} : actif au prochain démarrage.", if on { "activé" } else { "désactivé" }))
}

/* ───────────── Noyaux installés ───────────── */

#[derive(Debug, Clone)]
struct Kernel {
    version: String,
    size: u64,
    running: bool,
    newest: bool,
    mtime: std::time::SystemTime,
}

fn kernels() -> Vec<Kernel> {
    let running = files::read("/proc/sys/kernel/osrelease").unwrap_or_default().trim().to_string();
    let mut v: Vec<Kernel> = std::fs::read_dir("/boot")
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| {
                    let n = e.file_name().to_string_lossy().into_owned();
                    let ver = n.strip_prefix("vmlinuz-")?.to_string();
                    if ver.contains("rescue") {
                        return None;
                    }
                    let meta = e.metadata().ok()?;
                    let mut size = meta.len();
                    for init in [format!("/boot/initrd.img-{ver}"), format!("/boot/initramfs-{ver}.img")] {
                        size += std::fs::metadata(init).map(|m| m.len()).unwrap_or(0);
                    }
                    Some(Kernel { running: ver == running, version: ver, size, newest: false, mtime: meta.modified().ok()? })
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort_by_key(|k| std::cmp::Reverse(k.mtime));
    if let Some(k) = v.first_mut() {
        k.newest = true;
    }
    v
}

fn removable(k: &Kernel, all: &[Kernel]) -> bool {
    !k.running && !k.newest && all.len() > 2
}

fn kernel_package(cx: &Ctx, ver: &str) -> Option<String> {
    match cx.family() {
        Family::Debian => cmd::capture("dpkg", &["-S", &format!("/boot/vmlinuz-{ver}")])
            .and_then(|o| o.split(':').next().map(|p| p.trim().to_string()))
            .filter(|p| p.starts_with("linux-image-")),
        Family::Fedora => Some(format!("kernel-core-{ver}")),
        _ => None,
    }
}

/* ───────────── Redémarrer une fois sur… ───────────── */

/// Redémarre dans 3 secondes, après la réponse à l'interface.
fn reboot_soon(extra: &[&str]) -> Result<()> {
    let mut args = vec!["--on-active=3", "--timer-property=AccuracySec=100ms", "systemctl", "reboot"];
    args.extend_from_slice(extra);
    cmd::check("systemd-run", &args)?;
    Ok(())
}

/* ───────────── Jusqu'au bureau et journal ───────────── */

/// Description lisible des unités systemd et déclenchement par une minuterie
/// (« fstrim.service » est lancé chaque semaine par fstrim.timer, pas par le démarrage).
fn unit_info(units: &[String]) -> std::collections::HashMap<String, (String, bool)> {
    let mut out = std::collections::HashMap::new();
    if units.is_empty() {
        return out;
    }
    let mut args = vec!["show", "-p", "Id", "-p", "Description", "-p", "TriggeredBy", "--"];
    args.extend(units.iter().map(String::as_str));
    let text = cmd::capture("systemctl", &args).unwrap_or_default();
    for block in text.split("\n\n") {
        let get = |k: &str| block.lines().find_map(|l| l.strip_prefix(k)).map(str::to_string);
        if let (Some(id), Some(d)) = (get("Id="), get("Description=")) {
            let timer = get("TriggeredBy=").is_some_and(|t| t.contains(".timer"));
            out.insert(id, (d, timer));
        }
    }
    out
}

fn descriptions(units: &[String]) -> std::collections::HashMap<String, String> {
    unit_info(units).into_iter().map(|(k, (d, _))| (k, d)).collect()
}

fn short_unit(u: &str) -> &str {
    u.trim_end_matches(".service")
}

fn display_manager() -> Option<(String, &'static str)> {
    let target = std::fs::read_link("/etc/systemd/system/display-manager.service").ok()?;
    let unit = target.file_name()?.to_string_lossy().into_owned();
    let name = match unit.trim_end_matches(".service") {
        "gdm" | "gdm3" => "GDM (GNOME)",
        "sddm" => "SDDM (KDE Plasma)",
        "lightdm" => "LightDM",
        "lxdm" => "LXDM",
        "ly" => "Ly",
        "greetd" => "greetd",
        _ => "écran de connexion",
    };
    Some((unit, name))
}

/// Utilisateur connecté automatiquement, d'après la configuration de l'écran de connexion.
fn autologin() -> Option<String> {
    for f in ["/etc/gdm3/daemon.conf", "/etc/gdm/custom.conf"] {
        if let Some(t) = files::read(f)
            && files::ini::get(&t, "daemon", "AutomaticLoginEnable").is_some_and(|v| v.eq_ignore_ascii_case("true"))
        {
            return files::ini::get(&t, "daemon", "AutomaticLogin");
        }
    }
    let mut sddm: Vec<String> = vec!["/etc/sddm.conf".into()];
    if let Ok(rd) = std::fs::read_dir("/etc/sddm.conf.d") {
        sddm.extend(rd.flatten().map(|e| e.path().display().to_string()));
    }
    for f in sddm {
        if let Some(u) = files::read(&f).and_then(|t| files::ini::get(&t, "Autologin", "User")).filter(|u| !u.is_empty()) {
            return Some(u);
        }
    }
    files::read("/etc/lightdm/lightdm.conf").and_then(|t| files::ini::get(&t, "Seat:*", "autologin-user")).filter(|u| !u.is_empty())
}

fn journal_kept() -> bool {
    Path::new("/var/log/journal").is_dir()
}

/// « il y a 3 h » pour des secondes depuis le démarrage.
fn after_boot(secs: f64) -> String {
    if secs < 120.0 {
        format!("{} après l'allumage", timing::fr(secs))
    } else {
        format!("{} après l'allumage", musubi_sdk::core::system::human_duration(secs as u64))
    }
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n { s.to_string() } else { format!("{}…", s.chars().take(n).collect::<String>()) }
}

/// Fin du démarrage précédent : (arrêt normal ?, arrêt pendant la veille ?, date de fin).
fn previous_end() -> Option<(bool, bool, String)> {
    let tail = cmd::run_timeout("journalctl", &["-b", "-1", "-n", "80", "--no-pager", "-q", "-o", "short-iso"], std::time::Duration::from_secs(15))?;
    if tail.code != 0 || tail.stdout.trim().is_empty() {
        return None;
    }
    let last = tail.stdout.lines().last().unwrap_or("").split_whitespace().next().unwrap_or("").to_string();
    // 2026-12-05T19:34:27+01:00 → 05/12 à 19:34
    let when = match (last.get(8..10), last.get(5..7), last.get(11..16)) {
        (Some(d), Some(mo), Some(h)) => format!("le {d}/{mo} à {h}"),
        _ => String::new(),
    };
    Some((journal::clean_shutdown(&tail.stdout), journal::died_asleep(&tail.stdout), when))
}

fn journal_entries(args: &[&str]) -> Vec<journal::Entry> {
    let mut a = vec!["--no-pager", "-q", "-o", "json"];
    a.extend_from_slice(args);
    cmd::run_timeout("journalctl", &a, std::time::Duration::from_secs(20)).map(|o| journal::parse_json(&o.stdout)).unwrap_or_default()
}

fn main() {
    let mut m = Module::new("hajime");

    /* Durée du démarrage */
    let mut s = m.section("timing", "Durée du démarrage", "De l'appui sur le bouton à l'écran de connexion, mesuré au dernier démarrage.");
    s.info("boot_time", "Durée du démarrage").keywords(&["démarrage", "boot", "lent", "durée"]).probe(|_| {
        let Some((parts, total)) = cmd::capture("systemd-analyze", &[]).and_then(|t| timing::parse(&t)) else {
            return ItemState::unavailable("Mesure indisponible (démarrage en cours ou systemd absent).");
        };
        let loader = parts.iter().find(|(l, _)| l == "loader").map(|(_, s)| *s).unwrap_or(0.0);
        let timeout = grubcfg::get(&default_text(), "GRUB_TIMEOUT").and_then(|t| t.parse::<f64>().ok()).unwrap_or(0.0);
        let st = ItemState::value(timing::fr(total)).with_health(Health::Good);
        if timeout >= 3.0 && loader >= timeout {
            st.with_detail(format!("Le menu attend {timeout:.0} secondes à chaque démarrage : à 1 seconde, vous gagnez {:.0} s (voir Menu de démarrage)", timeout - 1.0))
        } else {
            st.with_detail("Carte mère, menu, noyau et services : détail ci-dessous")
        }
    });
    s.list("boot_parts", "Étapes", "").probe(|_| {
        let Some((parts, total)) = cmd::capture("systemd-analyze", &[]).and_then(|t| timing::parse(&t)) else { return ItemState::default() };
        let rows = parts
            .into_iter()
            .map(|(stage, secs)| {
                let note = match stage.as_str() {
                    "firmware" => "Avant Linux : se règle dans la carte mère (démarrage rapide, périphériques testés)",
                    "loader" => "Temps passé dans le menu de démarrage, délai compris",
                    "kernel" => "Démarrage du noyau Linux",
                    "userspace" => "Services du système (détail dans Services)",
                    _ => "",
                };
                Row::new(timing::label_fr(&stage)).subtitle(note).value(timing::fr(secs)).meter(secs / total.max(0.001))
            })
            .collect();
        ItemState::default().with_rows(rows)
    });

    s.list("critical_chain", "Ce qui retarde vraiment le démarrage", "Mesure indisponible")
        .keywords(&["critical-chain", "lent", "retard", "chaîne"])
        .probe(|_| {
            let chain = timing::parse_chain(&cmd::capture("systemd-analyze", &["critical-chain", "--no-pager"]).unwrap_or_default());
            let slow: Vec<&timing::Link> = chain.iter().filter(|l| l.took.is_some_and(|t| t >= 0.05)).collect();
            let desc = descriptions(&slow.iter().map(|l| l.unit.clone()).collect::<Vec<_>>());
            let max = slow.iter().filter_map(|l| l.took).fold(0.0, f64::max);
            let rows = slow
                .iter()
                .map(|l| {
                    let took = l.took.unwrap_or(0.0);
                    let name = desc.get(&l.unit).cloned().unwrap_or_else(|| short_unit(&l.unit).to_string());
                    Row::new(name)
                        .subtitle(format!("{} · prêt {}", short_unit(&l.unit), after_boot(l.ready)))
                        .value(format!("+{}", timing::fr(took)))
                        .meter(took / max.max(0.001))
                        .health(if took >= 2.0 { Health::Warning } else { Health::Neutral })
                })
                .collect();
            ItemState::default().with_rows(rows).with_detail("Le démarrage attend ces étapes l'une après l'autre ; un service lent qui n'est pas dans cette chaîne ne retarde rien")
        });
    s.list("slowest", "Services les plus lents", "Mesure indisponible")
        .advanced()
        .keywords(&["blame", "lent", "services"])
        .probe(|_| {
            let blame = timing::parse_blame(&cmd::capture("systemd-analyze", &["blame", "--no-pager"]).unwrap_or_default());
            // Services et montages seulement : les « périphériques » (.device) mesurent
            // l'apparition d'un disque, pas un délai qu'on peut réduire
            let first: Vec<(f64, String)> = blame.into_iter().filter(|(_, u)| u.ends_with(".service") || u.ends_with(".mount")).take(30).collect();
            let info = unit_info(&first.iter().map(|(_, u)| u.clone()).collect::<Vec<_>>());
            // Hors démarrage : les tâches lancées plus tard par une minuterie (TRIM, mises à jour…)
            let rows = first
                .iter()
                .filter(|(_, u)| !info.get(u).is_some_and(|(_, timer)| *timer))
                .take(8)
                .map(|(t, u)| Row::new(info.get(u).map(|(d, _)| d.clone()).unwrap_or_else(|| short_unit(u).to_string())).subtitle(short_unit(u)).value(timing::fr(*t)))
                .collect();
            ItemState::default().with_rows(rows).with_detail("Temps de démarrage de chaque service, souvent en parallèle. Pour en arrêter ou en désactiver un : module Services")
        });

    /* Jusqu'au bureau */
    let mut s = m.section("session", "Jusqu'au bureau", "Après le démarrage du système : l'écran de connexion, puis l'ouverture de votre session.");
    s.info("login_screen", "Écran de connexion").keywords(&["gdm", "sddm", "lightdm", "connexion", "login"]).probe(|_| match display_manager() {
        Some((unit, name)) => {
            let ready = timing::parse_chain(&cmd::capture("systemd-analyze", &["critical-chain", "--no-pager", &unit]).unwrap_or_default())
                .into_iter()
                .find(|l| l.unit == unit)
                .map(|l| format!(" · affiché {}", after_boot(l.ready + l.took.unwrap_or(0.0))))
                .unwrap_or_default();
            ItemState::value(name).with_detail(format!("Service {}{ready}", short_unit(&unit))).with_health(Health::Good)
        }
        None => ItemState::value("Aucun").with_detail("Pas d'écran de connexion graphique : connexion en mode texte ou à distance"),
    });
    s.info("autologin", "Connexion automatique").keywords(&["autologin", "connexion automatique", "mot de passe"]).probe(|_| match autologin() {
        Some(u) => ItemState::value(format!("Activée pour {u}")).with_detail("Le bureau s'ouvre sans mot de passe. Se règle dans les paramètres du bureau (Utilisateurs)"),
        None => ItemState::value("Désactivée").with_detail("Le mot de passe est demandé à chaque démarrage. Se règle dans les paramètres du bureau (Utilisateurs)"),
    });
    s.info("session_time", "Ouverture de votre session").user().keywords(&["session", "bureau", "connexion"]).probe(|_| {
        match cmd::capture("systemd-analyze", &["--user"]).and_then(|t| timing::parse(&t)) {
            Some((_, total)) => ItemState::value(timing::fr(total)).with_detail("Démarrage de vos services personnels après la connexion (son, réseau, dossiers)"),
            None => ItemState::unavailable("Mesure indisponible pour cette session."),
        }
    });

    /* Erreurs du démarrage */
    let mut s = m.section("errors", "Erreurs du démarrage", "Ce qui s'est mal passé pendant ce démarrage, et comment s'est terminé le précédent.");
    s.info("previous_boot", "Fin du démarrage précédent").keywords(&["plantage", "crash", "figé", "arrêt brutal", "journal"]).probe(|_| {
        if !journal_kept() {
            return ItemState::unavailable("Le journal est effacé à chaque arrêt : impossible de savoir comment s'est terminé le démarrage précédent (voir ci-dessous).");
        }
        match previous_end() {
            None => ItemState::value("Aucun démarrage précédent enregistré"),
            Some((true, _, when)) => ItemState::value("Arrêt normal").with_detail(format!("Éteint ou redémarré normalement {when}")).with_health(Health::Good),
            Some((false, true, when)) => ItemState::value("Arrêt pendant la mise en veille")
                .with_detail(format!("L'ordinateur ne s'est pas réveillé de la veille ({when}) : coupure de courant, ou réveil qui a échoué"))
                .with_reason("Arrêt pendant la mise en veille")
                .with_health(Health::Warning),
            Some((false, false, when)) => ItemState::value("Arrêt brutal")
                .with_detail(format!("Le journal s'arrête net {when} : plantage, coupure de courant ou bouton maintenu. Causes reconnues ci-dessous"))
                .with_reason("Arrêt brutal au démarrage précédent")
                .with_health(Health::Warning),
        }
    });
    s.list("previous_causes", "Causes reconnues au démarrage précédent", "Aucune cause de plantage reconnue").keywords(&["carte graphique", "mémoire pleine", "surchauffe", "kernel panic"]).probe(|_| {
        if !journal_kept() {
            return ItemState::unavailable("Journal non conservé.");
        }
        let all = journal_entries(&["-b", "-1", "-k", "-n", "5000"]);
        let entries: Vec<journal::Entry> = journal_entries(&["-b", "-1", "-p", "4", "-n", "3000"]).into_iter().filter(|e| !journal::recovered(e, &all)).collect();
        let mut rows: Vec<Row> = Vec::new();
        let mut seen: Vec<&str> = Vec::new();
        for (e, n) in journal::dedup(entries) {
            let Some(why) = journal::explain(&e.message) else { continue };
            if why == "Un service n'a pas démarré" || journal::harmless(&e.message) || seen.contains(&why) {
                continue;
            }
            seen.push(why);
            let times = if n > 1 { format!(" · {n} fois") } else { String::new() };
            rows.push(Row::new(why).subtitle(format!("{} · {}{times}", truncate(&e.message, 110), after_boot(e.at))).health(Health::Warning));
        }
        ItemState::default().with_rows(rows)
    });
    s.list("boot_errors", "Erreurs pendant ce démarrage", "Aucune erreur pendant le démarrage").keywords(&["erreur", "journalctl", "démarrage"]).probe(|_| {
        let end = cmd::capture("systemd-analyze", &[]).and_then(|t| timing::parse(&t)).map(|(_, t)| t).unwrap_or(180.0) + 30.0;
        // Messages du noyau pendant le démarrage, toutes priorités : pour voir si une erreur
        // de micrologiciel a été suivie d'un chargement réussi (erreur passagère)
        let kernel: Vec<journal::Entry> = journal_entries(&["-b", "-k"]).into_iter().filter(|e| e.at <= end + 60.0).collect();
        let entries: Vec<journal::Entry> = journal_entries(&["-b", "-p", "3"])
            .into_iter()
            .filter(|e| e.at <= end && !journal::harmless(&e.message) && !journal::recovered(e, &kernel))
            .collect();
        let rows = journal::dedup(entries)
            .into_iter()
            .take(20)
            .map(|(e, n)| {
                let times = if n > 1 { format!(" · {n} fois") } else { String::new() };
                match journal::explain(&e.message) {
                    Some(why) => Row::new(why).subtitle(format!("{} · {}{times}", truncate(&e.message, 110), after_boot(e.at))).health(Health::Warning),
                    None => Row::new(truncate(&e.message, 120)).subtitle(format!("{} · {}{times}", e.source, after_boot(e.at))).health(Health::Neutral),
                }
            })
            .collect();
        ItemState::default().with_rows(rows).with_detail("Les erreurs après l'ouverture de la session sont dans Santé et entretien")
    });
    s.list("previous_errors", "Toutes les erreurs du démarrage précédent", "Aucune erreur").advanced().probe(|_| {
        if !journal_kept() {
            return ItemState::unavailable("Journal non conservé.");
        }
        let entries: Vec<journal::Entry> = journal_entries(&["-b", "-1", "-p", "3", "-n", "500"]).into_iter().filter(|e| !journal::harmless(&e.message)).collect();
        let mut d = journal::dedup(entries);
        let skip = d.len().saturating_sub(15);
        let rows = d.drain(skip..).map(|(e, n)| Row::new(truncate(&e.message, 120)).subtitle(format!("{} · {}{}", e.source, after_boot(e.at), if n > 1 { format!(" · {n} fois") } else { String::new() }))).collect();
        ItemState::default().with_rows(rows)
    });
    s.action("keep_journal", "Conserver le journal entre les démarrages", "Indispensable pour savoir pourquoi l'ordinateur a planté ou s'est éteint", "Conserver")
        .keywords(&["journal", "persistent", "journald"])
        .probe(|_| {
            if journal_kept() {
                ItemState::value(true).locked("Conservé").with_detail("Le journal des démarrages précédents est gardé sur le disque").with_health(Health::Good)
            } else {
                ItemState::default().with_detail("Le journal est effacé à chaque arrêt").with_health(Health::Warning)
            }
        })
        .apply(|cx, _| {
            std::fs::create_dir_all("/var/log/journal")?;
            cmd::check("systemd-tmpfiles", &["--create", "--prefix", "/var/log/journal"])?;
            cmd::check("journalctl", &["--flush"])?;
            cx.record(Change::Other { description: "Journal conservé entre les démarrages (/var/log/journal)".into() });
            Ok("Le journal est maintenant conservé : au prochain plantage, Musubi pourra en donner la cause.".into())
        });

    /* Menu de démarrage */
    let mut s = m.section("menu", "Menu de démarrage", "Ce que vous voyez juste après la carte mère : le choix du système à démarrer.");
    s.info("bootloader", "Mode de démarrage").keywords(&["grub", "uefi", "bios", "secure boot", "chargeur"]).probe(|_| {
        let mode = if efi::is_uefi() { "UEFI" } else { "ancien BIOS" };
        let sb = if !efi::is_uefi() { "" } else if secure_boot() { " · Secure Boot activé" } else { " · Secure Boot désactivé" };
        ItemState::value(format!("{} · {mode}{sb}", loader_name())).with_health(Health::Good)
    });
    s.list("entries", "Entrées du menu", "Menu illisible").keywords(&["menu", "entrées", "grub"]).probe(|_| {
        let Some(g) = grub() else { return no_grub() };
        let cfg = files::read(&g.cfg).unwrap_or_default();
        let default_saved = grubcfg::get(&default_text(), "GRUB_DEFAULT").as_deref() == Some("saved");
        // Fedora (BLS) : chaque noyau est un fichier de /boot/loader/entries, lu par GRUB au
        // démarrage ; grub.cfg ne contient alors que les entrées fixes (autres systèmes, UEFI)
        let mut rows: Vec<Row> = Vec::new();
        if g.bls {
            let mut bls: Vec<grubcfg::BlsEntry> = std::fs::read_dir("/boot/loader/entries")
                .map(|rd| {
                    rd.flatten()
                        .filter_map(|e| {
                            let n = e.file_name().to_string_lossy().into_owned();
                            let id = n.strip_suffix(".conf")?.to_string();
                            Some(grubcfg::parse_bls(&id, &files::read(e.path())?))
                        })
                        .collect()
                })
                .unwrap_or_default();
            bls.sort_by_key(|e| std::cmp::Reverse(grubcfg::version_key(&e.version)));
            let saved = ["/boot/grub2/grubenv", "/boot/efi/EFI/fedora/grubenv"].iter().find_map(|f| files::read(f).and_then(|t| grubcfg::saved_entry(&t)));
            let running = files::read("/proc/sys/kernel/osrelease").unwrap_or_default().trim().to_string();
            for (i, e) in bls.iter().enumerate() {
                let is_default = match &saved {
                    Some(sv) => sv == &e.id,
                    None => i == 0,
                };
                let mut r = Row::new(&e.title).subtitle(if e.version == running { "Noyau en cours" } else if e.title.to_lowercase().contains("rescue") { "Mode de secours" } else { "" });
                if is_default {
                    r = r.value("Par défaut").health(Health::Good);
                }
                rows.push(r);
            }
        }
        let fixed = grubcfg::menu_entries(&cfg)
            .into_iter()
            .enumerate()
            .map(|(i, (title, sub))| {
                let (t, sub_txt) = match title.as_str() {
                    "UEFI Firmware Settings" => ("Réglages de la carte mère (UEFI)".to_string(), "Entrée ajoutée par GRUB"),
                    _ if sub => (title.replace("Advanced options for", "Options avancées de"), "Autres noyaux et mode de dépannage"),
                    _ if title.contains("(on /dev/") => (title.clone(), "Autre système, trouvé par os-prober"),
                    _ => (title.clone(), ""),
                };
                let mut r = Row::new(t).subtitle(sub_txt);
                if i == 0 && !default_saved && !g.bls {
                    r = r.value("Par défaut").health(Health::Good);
                }
                r
            });
        rows.extend(fixed);
        ItemState::default().with_rows(rows)
    });
    s.toggle("os_prober", "Afficher les autres systèmes", "Ajoute au menu les autres systèmes installés (Windows, une autre distribution), trouvés par os-prober")
        .keywords(&["os-prober", "windows", "double démarrage", "dual boot", "autre système"])
        .confirm("Musubi installe os-prober si besoin. Pour reconnaître les autres systèmes, os-prober ouvre brièvement les autres disques en lecture seule, sans rien y écrire. Les systèmes « atomiques » (Bazzite, Silverblue) sont parfois mal reconnus : « Redémarrer une fois sur… » passe alors par la carte mère.")
        .probe(|cx| {
            let Some(g) = grub() else { return no_grub() };
            if let Some(f) = overridden("GRUB_DISABLE_OS_PROBER") {
                return ItemState::unavailable(format!("Réglé dans {f}."));
            }
            let installed = pkg::is_installed(cx.package_manager(), "os-prober");
            let on = installed && grubcfg::get(&default_text(), "GRUB_DISABLE_OS_PROBER").as_deref() == Some("false");
            let found = grubcfg::foreign_systems(&files::read(&g.cfg).unwrap_or_default());
            let st = ItemState::value(on);
            match (on, found.len()) {
                (true, 0) => st.with_detail("Actif · aucun autre système trouvé (voir « Redémarrer une fois sur… »)"),
                (true, n) => st.with_detail(format!("Actif · {n} autre{} système{} au menu", if n > 1 { "s" } else { "" }, if n > 1 { "s" } else { "" })).with_health(Health::Good),
                (false, _) => st.with_detail("Désactivé : seul ce système apparaît au menu"),
            }
        })
        .apply(|cx, v| {
            let g = grub().ok_or_else(|| anyhow!("Chargeur non pris en charge."))?;
            let on = v.as_bool() == Some(true);
            if on && !pkg::is_installed(cx.package_manager(), "os-prober") {
                pkg::install(cx, &Packages::new(&["os-prober"]))?;
            }
            change_default(cx, &g, |t| grubcfg::set(t, "GRUB_DISABLE_OS_PROBER", Some(if on { "false" } else { "true" })))?;
            let found = grubcfg::foreign_systems(&files::read(&g.cfg).unwrap_or_default());
            Ok(match (on, found.is_empty()) {
                (true, false) => format!("Ajouté{} au menu : {}.", if found.len() > 1 { "s" } else { "" }, found.join(", ")),
                (true, true) => "os-prober n'a trouvé aucun autre système : utilisez « Redémarrer une fois sur… ».".into(),
                (false, _) => "Les autres systèmes n'apparaissent plus au menu.".into(),
            })
        });
    s.number("timeout", "Délai avant de démarrer", "Temps laissé pour choisir un autre système. Échap ou Maj affichent le menu même à 1 seconde", 1.0, 30.0, 1.0, "s")
        .keywords(&["délai", "timeout", "grub", "rapide"])
        .probe(|_| {
            if grub().is_none() {
                return no_grub();
            }
            if let Some(f) = overridden("GRUB_TIMEOUT") {
                return ItemState::unavailable(format!("Réglé dans {f}."));
            }
            let t = grubcfg::get(&default_text(), "GRUB_TIMEOUT").and_then(|t| t.parse::<f64>().ok()).unwrap_or(5.0);
            ItemState::value(t)
        })
        .apply(|cx, v| {
            let g = grub().ok_or_else(|| anyhow!("Chargeur non pris en charge."))?;
            let n = v.as_f64().unwrap_or(5.0).clamp(1.0, 30.0).round() as u32;
            change_default(cx, &g, |t| grubcfg::set(t, "GRUB_TIMEOUT", Some(&n.to_string())))?;
            Ok(format!("Le menu attendra {n} seconde{}.", if n > 1 { "s" } else { "" }))
        });
    s.choice("default_entry", "Système démarré par défaut", "Le premier du menu, ou celui choisi la dernière fois", &[("premier", "Le premier du menu"), ("dernier", "Le dernier utilisé")])
        .keywords(&["défaut", "default", "grub", "dernier"])
        .probe(|_| {
            if grub().is_none() {
                return no_grub();
            }
            let t = default_text();
            let last = grubcfg::get(&t, "GRUB_SAVEDEFAULT").as_deref() == Some("true") && grubcfg::get(&t, "GRUB_DEFAULT").as_deref() == Some("saved");
            ItemState::value(if last { "dernier" } else { "premier" })
        })
        .apply(|cx, v| {
            let g = grub().ok_or_else(|| anyhow!("Chargeur non pris en charge."))?;
            let last = v.as_str() == Some("dernier");
            change_default(cx, &g, |t| {
                let t = grubcfg::set(t, "GRUB_SAVEDEFAULT", if last { Some("true") } else { None });
                // Fedora garde « saved » (noyau le plus récent) ; ailleurs, le premier du menu
                if last { grubcfg::set(&t, "GRUB_DEFAULT", Some("saved")) } else if g.bls { t } else { grubcfg::set(&t, "GRUB_DEFAULT", Some("0")) }
            })?;
            Ok(if last { "Le dernier système utilisé démarrera par défaut.".into() } else { "Le premier système du menu démarrera par défaut.".into() })
        });

    /* Redémarrer une fois sur… */
    let mut s = m.section("reboot", "Redémarrer une fois sur…", "Seulement au prochain démarrage ; ensuite tout redevient comme avant. Passe par la carte mère : rien n'est modifié sur les autres disques.");
    s.action("reboot_firmware", "Réglages de la carte mère (UEFI)", "Pour l'ordre de démarrage, la virtualisation, le profil mémoire (EXPO/XMP)", "Redémarrer")
        .keywords(&["bios", "uefi", "carte mère", "firmware", "expo", "xmp"])
        .confirm("L'ordinateur redémarre dans 3 secondes et ouvre les réglages de la carte mère. Enregistrez votre travail avant.")
        .no_verify()
        .probe(|_| if efi::is_uefi() { ItemState::default() } else { ItemState::unavailable("Démarrage en ancien BIOS : utilisez la touche indiquée par la carte mère (Suppr, F2…).") })
        .apply(|_, _| {
            reboot_soon(&["--firmware-setup"])?;
            Ok("Redémarrage vers les réglages de la carte mère…".into())
        });
    s.list("efi_entries", "Autres entrées de la carte mère", "Aucune autre entrée de démarrage").keywords(&["bazzite", "windows", "uefi", "redémarrer"]).probe(|_| {
        if !efi::is_uefi() {
            return ItemState::unavailable("Démarrage en ancien BIOS.");
        }
        let cur = efi::current();
        let rows = efi::entries()
            .into_iter()
            .filter(|e| e.active && Some(e.num) != cur)
            .map(|e| {
                Row::new(&e.name).subtitle(format!("Entrée Boot{:04X} de la carte mère", e.num)).action(RowAction {
                    item: "reboot_efi".into(),
                    label: "Redémarrer".into(),
                    value: json!(format!("{:04X}", e.num)),
                    destructive: true,
                    input: None,
                })
            })
            .collect();
        ItemState::default().with_rows(rows)
    });
    s.action("reboot_efi", "Redémarrer une fois sur une entrée", "Entrée", "Redémarrer").hidden().no_verify().apply(|cx, v| {
        let hex = v.as_str().unwrap_or_default();
        let num = u16::from_str_radix(hex, 16).map_err(|_| anyhow!("Entrée invalide."))?;
        let Some(e) = efi::entries().into_iter().find(|e| e.num == num && e.active) else { bail!("Entrée introuvable.") };
        if !cmd::exists("efibootmgr") {
            pkg::install(cx, &Packages::new(&["efibootmgr"]))?;
        }
        cmd::check("efibootmgr", &["-q", "-n", &format!("{num:04X}")])?;
        reboot_soon(&[])?;
        Ok(format!("Redémarrage sur {}…", e.name))
    });

    /* Options du noyau */
    let mut s = m.section("kernel_options", "Options du noyau", "Transmises à Linux au démarrage. Appliquées au prochain démarrage, annulables depuis l'historique.");
    s.info("current_cmdline", "Options actuelles").keywords(&["cmdline", "options", "noyau", "paramètres", "grub"]).probe(|_| {
        let running = files::read("/proc/cmdline").unwrap_or_default();
        // Sans le chemin du noyau ni l'identifiant du disque, illisibles et toujours présents
        let shown: Vec<&str> = running.split_whitespace().filter(|t| !t.starts_with("BOOT_IMAGE=") && !t.starts_with("root=")).collect();
        let pending = grub().map(|g| current_options(&g)).filter(|o| {
            let now: Vec<&str> = running.split_whitespace().collect();
            o.split_whitespace().any(|t| !now.contains(&t))
        });
        let st = ItemState::value(if shown.is_empty() { "aucune".to_string() } else { shown.join(" ") });
        match pending {
            Some(_) => st.with_detail("Des changements seront appliqués au prochain démarrage").with_health(Health::Warning),
            None => st.with_detail("Transmises au noyau au dernier démarrage. Pour en ajouter, en modifier ou en retirer : mode avancé (menu ☰), liste « Options en place »"),
        }
    });
    s.toggle("quiet", "Démarrage silencieux", "Masque le défilement des messages techniques (quiet)")
        .keywords(&["quiet", "messages", "noyau"])
        .probe(|_| match grub() {
            Some(g) => ItemState::value(has_options(&g, &["quiet"])),
            None => no_grub(),
        })
        .apply(|cx, v| option_toggle(cx, v, &["quiet"], "Démarrage silencieux"));
    s.toggle("splash", "Écran de démarrage animé", "Un logo à la place de l'écran noir, et le mot de passe du disque chiffré en grand (Plymouth)")
        .keywords(&["plymouth", "splash", "logo", "rhgb"])
        .probe(|_| match grub() {
            Some(g) => {
                let on = has_options(&g, &[splash_token(&g)]);
                let st = ItemState::value(on);
                if on && !cmd::exists("plymouth") { st.with_detail("Plymouth n'est pas installé : réactivez pour l'installer").with_health(Health::Warning) } else { st }
            }
            None => no_grub(),
        })
        .apply(|cx, v| {
            let g = grub().ok_or_else(|| anyhow!("Chargeur non pris en charge."))?;
            if v.as_bool() == Some(true) && !cmd::exists("plymouth") {
                cx.progress("Installation de l'écran de démarrage (Plymouth)…");
                pkg::install(cx, &Packages::new(&["plymouth"]).debian(&["plymouth", "plymouth-themes"]))?;
            }
            option_toggle(cx, v, &[splash_token(&g)], "Écran de démarrage animé")
        });
    s.toggle("iommu", "Virtualisation rapide (IOMMU)", "Pour donner une carte graphique ou un périphérique à une machine virtuelle. Activez aussi la virtualisation (SVM, VT-d) dans la carte mère")
        .advanced()
        .keywords(&["iommu", "vfio", "virtualisation", "passthrough", "machine virtuelle"])
        .probe(|_| match grub() {
            Some(g) => ItemState::value(has_options(&g, iommu_tokens())),
            None => no_grub(),
        })
        .apply(|cx, v| option_toggle(cx, v, iommu_tokens(), "Virtualisation rapide"));
    s.list("cmdline", "Options en place", "Aucune option").advanced().keywords(&["cmdline", "options", "noyau", "paramètres"]).probe(|_| {
        let Some(g) = grub() else { return no_grub() };
        let running = files::read("/proc/cmdline").unwrap_or_default();
        let rows = grubcfg::tokens(&current_options(&g))
            .into_iter()
            .map(|t| {
                let r = Row::new(&t);
                if grubcfg::protected(&t) {
                    r.subtitle("Indispensable au démarrage : non modifiable")
                } else {
                    r.subtitle(if running.split_whitespace().any(|x| x == t) { "Active" } else { "Active au prochain démarrage" })
                        .more_action(RowAction {
                            item: "replace_option".into(),
                            label: "Modifier".into(),
                            value: json!(t),
                            destructive: false,
                            input: Some(musubi_sdk::core::schema::Input { kind: InputKind::Text, prompt: format!("Remplacer « {t} » par") }),
                        })
                        .action(RowAction { item: "remove_option".into(), label: "Retirer".into(), value: json!(t), destructive: false, input: None })
                }
            })
            .collect();
        ItemState::default().with_rows(rows).with_detail(format!("Ligne actuelle : {}", running.trim()))
    });
    s.action("add_option", "Ajouter des options", "Une ou plusieurs, séparées par des espaces (par exemple amd_pstate=active). Vérifiées avant d'être appliquées", "Ajouter…")
        .advanced()
        .input(InputKind::Text, "Options du noyau à ajouter")
        .keywords(&["option", "noyau", "cmdline", "paramètre"])
        .probe(|_| if grub().is_some() { ItemState::default() } else { no_grub() })
        .apply(|cx, v| {
            let g = grub().ok_or_else(|| anyhow!("Chargeur non pris en charge."))?;
            let text = v.as_str().unwrap_or_default();
            let toks: Vec<&str> = text.split_whitespace().collect();
            if toks.is_empty() || toks.iter().any(|t| !grubcfg::valid_token(t)) {
                bail!("Option refusée : seulement lettres, chiffres et « _ . , : / + = - », et jamais une option indispensable (root, ro, rd.luks…).");
            }
            change_options(cx, &g, &toks, &[])?;
            let risky = toks.iter().any(|t| t.starts_with("mitigations=") || t.starts_with("nomodeset") || t.starts_with("init="));
            Ok(format!("{} ajouté{} : actif au prochain démarrage.{}", toks.join(" "), if toks.len() > 1 { "s" } else { "" }, if risky { " Attention : cette option réduit la sécurité ou l'affichage, retirez-la en cas de souci." } else { "" }))
        });
    s.action("replace_option", "Modifier une option", "Option", "Modifier").hidden().apply(|cx, v| {
        let g = grub().ok_or_else(|| anyhow!("Chargeur non pris en charge."))?;
        let old = v["target"].as_str().unwrap_or_default();
        let new: Vec<&str> = v["input"].as_str().unwrap_or_default().split_whitespace().collect();
        if grubcfg::protected(old) || !grubcfg::tokens(&current_options(&g)).iter().any(|x| x == old) {
            bail!("Cette option ne peut pas être modifiée.");
        }
        if new.is_empty() || new.iter().any(|t| !grubcfg::valid_token(t)) {
            bail!("Option refusée : seulement lettres, chiffres et « _ . , : / + = - », et jamais une option indispensable (root, ro, rd.luks…).");
        }
        change_options(cx, &g, &new, &[old])?;
        Ok(format!("{old} remplacé par {} : effet au prochain démarrage.", new.join(" ")))
    });
    s.action("remove_option", "Retirer une option", "Option", "Retirer").hidden().apply(|cx, v| {
        let g = grub().ok_or_else(|| anyhow!("Chargeur non pris en charge."))?;
        let t = v.as_str().unwrap_or_default();
        if grubcfg::protected(t) || !grubcfg::tokens(&current_options(&g)).iter().any(|x| x == t) {
            bail!("Cette option ne peut pas être retirée.");
        }
        change_options(cx, &g, &[], &[t])?;
        Ok(format!("{t} retiré : effet au prochain démarrage."))
    });

    /* Noyaux installés */
    let mut s = m.section("kernels", "Noyaux installés", "Les versions de Linux que l'ordinateur peut démarrer. Musubi garde toujours le noyau en cours et le plus récent.");
    s.list("kernels", "Noyaux", "Aucun noyau trouvé dans /boot").keywords(&["noyau", "kernel", "linux", "nettoyer", "boot"]).probe(|_| {
        let all = kernels();
        let rows = all
            .iter()
            .map(|k| {
                let what = match (k.running, k.newest) {
                    (true, true) => "En cours · le plus récent",
                    (true, false) => "En cours",
                    (false, true) => "Le plus récent : démarré au prochain redémarrage",
                    _ => "Ancien noyau, gardé pour revenir en arrière",
                };
                let r = Row::new(&k.version).subtitle(format!("{what} · {} dans /boot", human_bytes(k.size))).health(if k.running { Health::Good } else { Health::Neutral });
                if removable(k, &all) {
                    r.action(RowAction { item: "remove_kernel".into(), label: "Supprimer".into(), value: json!(k.version), destructive: true, input: None })
                } else {
                    r.value("Gardé")
                }
            })
            .collect();
        let st = ItemState::default().with_rows(rows);
        match cmd::capture("df", &["-B1", "--output=avail,target", "/boot"]).and_then(|t| t.lines().nth(1).map(str::to_string)) {
            Some(l) if l.trim().ends_with("/boot") => {
                let avail: u64 = l.split_whitespace().next().and_then(|v| v.parse().ok()).unwrap_or(0);
                st.with_detail(format!("Partition /boot : {} libres", human_bytes(avail))).with_health(if avail < 150 * 1024 * 1024 { Health::Warning } else { Health::Good })
            }
            _ => st,
        }
    });
    s.action("remove_kernel", "Supprimer un ancien noyau", "Version", "Supprimer").hidden().destructive().apply(|cx, v| {
        let ver = v.as_str().unwrap_or_default();
        let all = kernels();
        let Some(k) = all.iter().find(|k| k.version == ver) else { bail!("Noyau introuvable.") };
        if !removable(k, &all) {
            bail!("Ce noyau est gardé : c'est celui en cours, le plus récent, ou l'un des deux derniers.");
        }
        let Some(pk) = kernel_package(cx, ver) else { bail!("Paquet du noyau introuvable.") };
        pkg::remove(cx, &Packages::exact(vec![pk]))?;
        Ok(format!("Noyau {ver} supprimé."))
    });

    /* Sécurité du démarrage */
    let mut s = m.section("safety", "Sécurité du démarrage", "Ce que Musubi fait, et ne fait jamais, avec le démarrage.");
    s.list("rules", "Garanties", "").keywords(&["ne démarre plus", "dépannage", "secours", "réparer", "grub"]).probe(|_| {
        ItemState::default().with_rows(vec![
            Row::new("Vérifié avant d'être appliqué").subtitle("Le nouveau menu est généré à part par l'outil de votre distribution, puis contrôlé ; en cas d'erreur, rien n'est modifié").health(Health::Good),
            Row::new("Annulable").subtitle("L'ancienne configuration est sauvegardée et revient d'un clic depuis l'historique").health(Health::Good),
            Row::new("Jamais").subtitle("Réinstaller le chargeur, toucher à la partition EFI, modifier un autre système ou un autre disque").health(Health::Good),
            Row::new("Si l'ordinateur ne démarre plus").subtitle("Au menu (Échap ou Maj au démarrage), choisissez « Options avancées », puis l'ancien noyau ou le mode de dépannage, et annulez le dernier changement dans Musubi").health(Health::Neutral),
        ])
    });

    m.run();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn k(v: &str, running: bool, newest: bool) -> Kernel {
        Kernel { version: v.into(), size: 0, running, newest, mtime: std::time::SystemTime::UNIX_EPOCH }
    }

    #[test]
    fn kernels_kept() {
        let all = vec![k("6.13", false, true), k("6.12.2", true, false), k("6.12.1", false, false)];
        assert!(!removable(&all[0], &all), "le plus récent");
        assert!(!removable(&all[1], &all), "celui en cours");
        assert!(removable(&all[2], &all));
        let two = vec![k("6.13", false, true), k("6.12.1", false, false)];
        assert!(!removable(&two[1], &two), "toujours au moins deux noyaux");
    }
}

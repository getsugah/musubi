//! Kura (蔵, « la réserve ») : disques.
//!
//! - santé de chaque disque (SMART), en mots simples, avec alerte avant une panne ;
//! - montage au démarrage des disques de données (/etc/fstab, sauvegardé et annulable),
//!   les lignes écrites à la main ne sont jamais modifiées ;
//! - entretien : surveillance permanente (smartd), rappel du TRIM, test rapide.

mod disks;
mod smart;

use disks::{Disk, Part};
use musubi_sdk::core::system::human_bytes;
use musubi_sdk::prelude::*;
use std::collections::HashMap;
use std::path::Path;
use std::sync::OnceLock;

const FSTAB: &str = "/etc/fstab";

/// Santé SMART de chaque disque, lue une fois par commande du module.
fn health_of(d: &Disk) -> smart::Health {
    static CACHE: OnceLock<std::sync::Mutex<HashMap<String, smart::Health>>> = OnceLock::new();
    let map = CACHE.get_or_init(Default::default);
    if let Some(h) = map.lock().ok().and_then(|m| m.get(&d.name).cloned()) {
        return h;
    }
    let dev = format!("/dev/{}", d.name);
    let h = cmd::run_timeout("smartctl", &["-a", "-j", &dev], std::time::Duration::from_secs(15))
        .map(|o| smart::parse(&o.stdout))
        .unwrap_or_default();
    if let Ok(mut m) = map.lock() {
        m.insert(d.name.clone(), h.clone());
    }
    h
}

fn role(d: &Disk) -> String {
    if d.holds_system() {
        "disque système".into()
    } else if d.other_os() {
        "autre système installé".into()
    } else {
        let labels: Vec<String> = d.parts.iter().filter_map(|p| p.label.clone()).collect();
        if labels.is_empty() { "données".into() } else { format!("« {} »", labels.join(", ")) }
    }
}

fn smart_ready() -> bool {
    cmd::exists("smartctl") || Path::new("/usr/sbin/smartctl").exists()
}

fn disk_row(d: &Disk) -> Row {
    let title = format!("{} · {}", d.model, disks::size_label(d.size));
    let free = d.free().map(|f| format!("{} libres", human_bytes(f))).unwrap_or_else(|| "Non monté".into());
    if !smart_ready() {
        return Row::new(title).subtitle(format!("{} · {} · santé illisible : activez la surveillance (Entretien)", d.kind(), role(d))).value(free).health(Health::Neutral);
    }
    let h = health_of(d);
    let (health, verdict) = smart::verdict(&h);
    let details = smart::details(&h);
    let mut row = Row::new(title)
        .subtitle(format!("{} · {} · {verdict}{}", d.kind(), role(d), if details.is_empty() { String::new() } else { format!(" · {details}") }))
        .value(free)
        .health(health);
    if let Some(w) = h.wear {
        row = row.meter(w as f64 / 100.0);
    }
    if h.readable && !h.test_running {
        row = row.more_action(RowAction { item: "selftest".into(), label: "Test rapide".into(), value: json!(format!("/dev/{}", d.name)), destructive: false, input: None });
    }
    row
}

fn part_title(_d: &Disk, p: &Part) -> String {
    match &p.label {
        Some(l) => l.clone(),
        None => format!("Partition {} ({})", p.name, disks::size_label(p.size)),
    }
}

fn mount_row(d: &Disk, p: &Part, fstab: &str) -> Option<Row> {
    let uuid = p.uuid.clone()?;
    let fs = if p.fstype.starts_with("ntfs") { "NTFS".to_string() } else { p.fstype.clone() };
    let base = format!("{} · {fs}", d.model);
    let steam = if disks::has_steam_library(p) { " · bibliothèque Steam" } else { "" };
    let act = |item: &str, label: &str| RowAction { item: item.into(), label: label.into(), value: json!(uuid), destructive: false, input: None };
    match disks::mountable(d, p) {
        Err(why) => {
            // Seules les partitions de données parlent à l'utilisateur ; le reste est masqué
            if why.contains("Windows") {
                Some(Row::new(part_title(d, p)).subtitle(format!("{base} · {why}")).health(Health::Neutral))
            } else {
                None
            }
        }
        Ok(()) => Some(match disks::fstab_entry(fstab, &uuid) {
            Some((true, mp)) => Row::new(part_title(d, p))
                .subtitle(format!("{base} · monté au démarrage dans {mp}{steam}"))
                .health(Health::Good)
                .action(act("mount_off", "Ne plus monter au démarrage")),
            Some((false, mp)) => Row::new(part_title(d, p)).subtitle(format!("{base} · monté au démarrage dans {mp} (réglé à la main, Musubi n'y touche pas)")).health(Health::Good),
            None => {
                let now = match (p.mountpoints.first(), d.other_os()) {
                    (Some(m), _) => format!("monté pour cette session seulement ({m}) : il ne le sera plus après un redémarrage"),
                    (None, true) => "à monter seulement si vous avez besoin de ses fichiers".into(),
                    (None, false) => "pas monté au démarrage : Steam et vos raccourcis ne le trouvent pas tant que vous ne l'ouvrez pas".into(),
                };
                let other = if d.other_os() { " · disque d'un autre système" } else { "" };
                Row::new(part_title(d, p))
                    .subtitle(format!("{base}{other} · {now}{steam}"))
                    .health(if d.other_os() { Health::Neutral } else { Health::Warning })
                    .action(act("mount_on", "Monter au démarrage"))
            }
        }),
    }
}

fn valid_uuid(v: &Value) -> Result<String> {
    let u = v.as_str().unwrap_or_default();
    if u.is_empty() || u.len() > 64 || !u.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
        bail!("Identifiant de partition invalide.");
    }
    Ok(u.to_string())
}

fn find_part(uuid: &str) -> Result<(Disk, Part)> {
    for d in disks::disks() {
        if let Some(p) = d.parts.iter().find(|p| p.uuid.as_deref() == Some(uuid)) {
            return Ok((d.clone(), p.clone()));
        }
    }
    bail!("Cette partition n'est plus branchée.")
}

fn gid_of(uid: u32) -> u32 {
    files::read("/etc/passwd")
        .and_then(|t| {
            t.lines().find_map(|l| {
                let f: Vec<&str> = l.split(':').collect();
                (f.len() > 3 && f[2].parse::<u32>().ok() == Some(uid)).then(|| f[3].parse().ok()).flatten()
            })
        })
        .unwrap_or(uid)
}

fn ntfs3_available() -> bool {
    files::read("/proc/filesystems").is_some_and(|f| f.contains("ntfs3")) || cmd::ok("modinfo", &["-n", "ntfs3"])
}

fn mount_on(cx: &mut Ctx, v: &Value) -> Result<String> {
    let uuid = valid_uuid(v)?;
    let (disk, part) = find_part(&uuid)?;
    disks::mountable(&disk, &part).map_err(|e| anyhow!("{e}"))?;
    let old = files::read(FSTAB).unwrap_or_default();
    if disks::fstab_entry(&old, &uuid).is_some() {
        bail!("Cette partition est déjà dans la liste des montages au démarrage.");
    }
    let uid = cx.require_caller()?.uid;
    let gid = gid_of(uid);
    let ntfs3 = ntfs3_available();
    if part.fstype.starts_with("ntfs") && !ntfs3 {
        pkg::install(cx, &Packages::new(&["ntfs-3g"]))?;
    }
    // Monté par le bureau pour la session : libéré avant le montage définitif
    for m in &part.mountpoints {
        cmd::check("umount", &[m.as_str()]).map_err(|e| e.context("Le disque est utilisé : fermez les fichiers et programmes ouverts dessus, puis réessayez."))?;
    }
    let dir = disks::mount_dir(&part);
    std::fs::create_dir_all(&dir)?;
    let mut new = old.clone();
    if !new.is_empty() && !new.ends_with('\n') {
        new.push('\n');
    }
    new.push_str(&disks::fstab_line(&part, &dir, uid, gid, ntfs3));
    files::write(cx, FSTAB, &new, 0o644)?;
    let _ = cmd::run("systemctl", &["daemon-reload"]);
    if let Err(e) = cmd::check("mount", &[dir.as_str()]) {
        // Retour à l'état précédent
        files::write(cx, FSTAB, &old, 0o644)?;
        let _ = cmd::run("systemctl", &["daemon-reload"]);
        let _ = std::fs::remove_dir(&dir);
        return Err(e.context("Le disque n'a pas pu être monté : rien n'a été changé."));
    }
    Ok(format!("{} est monté dans {dir} et le sera à chaque démarrage.", part_title(&disk, &part)))
}

fn mount_off(cx: &mut Ctx, v: &Value) -> Result<String> {
    let uuid = valid_uuid(v)?;
    let old = files::read(FSTAB).unwrap_or_default();
    let Some((true, dir)) = disks::fstab_entry(&old, &uuid) else {
        bail!("Ce montage n'a pas été ajouté par Musubi : il n'est pas modifié ici.");
    };
    let busy = cmd::run("umount", &[dir.as_str()]).map(|o| !o.success() && !o.stderr.contains("not mounted")).unwrap_or(false);
    files::write(cx, FSTAB, &disks::fstab_remove(&old, &uuid), 0o644)?;
    let _ = cmd::run("systemctl", &["daemon-reload"]);
    if !busy {
        let _ = std::fs::remove_dir(&dir);
    }
    Ok(if busy {
        "Ce disque ne sera plus monté au démarrage (il reste ouvert jusqu'au prochain redémarrage : des fichiers sont utilisés).".into()
    } else {
        "Ce disque ne sera plus monté au démarrage.".into()
    })
}

fn read_smart(dev: &str) -> smart::Health {
    cmd::run_timeout("smartctl", &["-a", "-j", dev], std::time::Duration::from_secs(15)).map(|o| smart::parse(&o.stdout)).unwrap_or_default()
}

fn selftest(cx: &mut Ctx, v: &Value) -> Result<String> {
    let dev = v.as_str().unwrap_or_default();
    let name = dev.strip_prefix("/dev/").unwrap_or("");
    let ok = !name.is_empty() && name.len() < 16 && name.chars().all(|c| c.is_ascii_alphanumeric()) && (name.starts_with("nvme") || name.starts_with("sd") || name.starts_with("vd"));
    if !ok {
        bail!("Disque invalide.");
    }
    // Un test déjà en cours (lancé ailleurs) est attendu plutôt que relancé
    if !read_smart(dev).test_running {
        cmd::check("smartctl", &["-t", "short", dev]).map_err(|e| e.context("Ce disque n'accepte pas de test."))?;
    }
    cx.progress("Test en cours (environ 2 minutes, vos données ne sont pas touchées)…");
    let start = std::time::Instant::now();
    let mut seen_running = false;
    loop {
        std::thread::sleep(std::time::Duration::from_secs(3));
        let h = read_smart(dev);
        if h.test_running {
            seen_running = true;
            match h.test_progress {
                Some(p) if p > 0 => cx.progress(format!("Test en cours : {p} %…")),
                _ => cx.progress("Test en cours…"),
            }
        } else if seen_running || start.elapsed().as_secs() > 15 {
            return match h.last_test.as_deref() {
                Some("réussi") => Ok("Test réussi : le disque n'a détecté aucun problème.".into()),
                Some("interrompu") => bail!("Test interrompu (mise en veille ou forte activité du disque) : relancez-le plus tard."),
                Some(other) => bail!("Test : {other}. Sauvegardez vos données importantes de ce disque."),
                None => Ok("Test terminé, mais le disque ne fournit pas son résultat.".into()),
            };
        }
        if start.elapsed().as_secs() > 15 * 60 {
            bail!("Le test dure plus de 15 minutes : il continue dans le disque, son résultat apparaîtra dans la santé du disque.");
        }
    }
}

fn smartd_unit() -> Option<String> {
    musubi_sdk::systemd::first_existing(&["smartmontools.service", "smartd.service"])
}

fn main() {
    let mut m = Module::new("kura");

    let mut s = m.section("disks", "Mes disques", "Santé lue dans chaque disque (SMART) et espace libre.");
    s.info("health", "État des disques").keywords(&["santé", "smart", "panne", "usure"]).probe(|_| {
        if !smart_ready() {
            return ItemState::value("Santé non surveillée").with_detail("Activez « Surveillance permanente de la santé » dans Entretien.").with_health(Health::Neutral);
        }
        let mut worst = Health::Good;
        let mut notes = Vec::new();
        for d in disks::disks() {
            let (h, v) = smart::verdict(&health_of(&d));
            if matches!(h, Health::Error | Health::Warning) {
                notes.push(format!("{} : {}", d.model, v.to_lowercase()));
                if h == Health::Error || worst != Health::Error {
                    worst = h;
                }
            }
        }
        match worst {
            Health::Good => ItemState::value("Tous en bonne santé").with_health(Health::Good),
            h => ItemState::value(if h == Health::Error { "Un disque est en danger" } else { "Un disque à surveiller" })
                .with_detail(format!("{} : faites une sauvegarde de ce qu'il contient.", notes.join(" ; ")))
                .with_reason(notes.join(" ; "))
                .with_health(h),
        }
    });
    s.list("disks", "Disques installés", "Aucun disque détecté").keywords(&["disque", "ssd", "nvme", "température"]).probe(|_| {
        let rows: Vec<Row> = disks::disks().iter().map(disk_row).collect();
        let n = rows.len();
        ItemState::default().with_rows(rows).with_detail(format!("{n} disque{}", if n > 1 { "s" } else { "" }))
    });
    s.action("selftest", "Test rapide d'un disque", "Disque", "Lancer").hidden().apply(selftest);
    s.list("usage", "Écritures et arrêts brutaux", "Aucune donnée")
        .advanced()
        .keywords(&["usure", "écritures", "arrêt brutal", "tbw"])
        .probe(|_| {
            let rows: Vec<Row> = disks::disks()
                .iter()
                .filter_map(|d| {
                    let (text, h) = smart::usage(&health_of(d))?;
                    Some(Row::new(format!("{} · {}", d.model, disks::size_label(d.size))).subtitle(text).health(h))
                })
                .collect();
            ItemState::default()
                .with_rows(rows)
                .with_detail("L'usure d'un SSD dépend des données écrites, pas de son âge. Un arrêt brutal (bouton maintenu, coupure) peut abîmer des fichiers.")
        });

    let mut s = m.section("mount", "Montage au démarrage", "Disques de données disponibles dès l'ouverture de la session. Les clés USB et disques externes sont montés par le bureau quand on les branche.");
    s.list("mounts", "Disques de données", "Aucun disque de données à monter").keywords(&["montage", "fstab", "steam", "bibliothèque", "ntfs"]).probe(|_| {
        let fstab = files::read(FSTAB).unwrap_or_default();
        let rows: Vec<Row> = disks::disks().iter().flat_map(|d| d.parts.iter().filter_map(|p| mount_row(d, p, &fstab)).collect::<Vec<_>>()).collect();
        ItemState::default().with_rows(rows)
    });
    s.action("mount_on", "Monter au démarrage", "Partition", "Monter").hidden().apply(mount_on);
    s.action("mount_off", "Ne plus monter au démarrage", "Partition", "Retirer").hidden().apply(mount_off);

    let mut s = m.section("upkeep", "Entretien", "Garder les disques rapides et surveillés.");
    s.toggle("smartd", "Surveillance permanente de la santé", "Une alerte dès qu'un disque se dégrade, même Musubi fermé (smartd)")
        .keywords(&["smartd", "surveillance", "alerte"])
        .probe(|_| match smartd_unit() {
            Some(u) => {
                let st = musubi_sdk::systemd::state(&u);
                ItemState::value(st.is_enabled() && st.is_active()).with_detail(musubi_sdk::systemd::describe(&st))
            }
            None => ItemState::value(false).with_detail("Sera installé à l'activation (smartmontools)"),
        })
        .apply(|cx, v| {
            if v.as_bool() == Some(true) {
                pkg::install(cx, &Packages::new(&["smartmontools"]))?;
                let unit = smartd_unit().ok_or_else(|| anyhow!("Le service de surveillance est introuvable après l'installation."))?;
                musubi_sdk::systemd::enable_now(cx, &unit)?;
                Ok("Les disques sont surveillés en permanence.".into())
            } else {
                let unit = smartd_unit().ok_or_else(|| anyhow!("Service de surveillance introuvable."))?;
                musubi_sdk::systemd::disable_now(cx, &unit)?;
                Ok("Surveillance permanente arrêtée.".into())
            }
        });
    s.info("trim", "Entretien hebdomadaire des SSD (TRIM)").keywords(&["trim", "fstrim", "ssd"]).probe(|_| {
        let st = musubi_sdk::systemd::state("fstrim.timer");
        if st.is_enabled() {
            ItemState::value("Chaque semaine").with_detail("Réglé dans Mamori (Santé et entretien)").with_health(Health::Good)
        } else {
            ItemState::value("Désactivé").with_detail("À activer dans Mamori › Entretien des SSD").with_health(Health::Warning)
        }
    });
    m.run();
}

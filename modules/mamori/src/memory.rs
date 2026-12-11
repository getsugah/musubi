//! Rubrique « Mémoire » : mémoire compressée (zram), échange sur disque,
//! dossiers en mémoire (/tmp, dossier ultra-rapide) et Firefox en mémoire.

use musubi_sdk::core::system::human_bytes;
use musubi_sdk::prelude::*;
use std::path::{Path, PathBuf};

const ZRAM_CONF: &str = "/etc/systemd/zram-generator.conf";
const ZRAM_VENDOR_CONF: &str = "/usr/lib/systemd/zram-generator.conf";
const SWAPPINESS_DROPIN: &str = "/etc/sysctl.d/80-musubi-swappiness.conf";
const RAMDISK_UNIT: &str = "/etc/systemd/system/mnt-ramdisk.mount";
const RAMDISK_DIR: &str = "/mnt/ramdisk";
const GIB: u64 = 1024 * 1024 * 1024;

/* ───────────── Lectures (fonctions pures, testées) ───────────── */

/// Valeur en octets d'une ligne de /proc/meminfo.
pub fn meminfo(text: &str, key: &str) -> Option<u64> {
    text.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix(':')?.split_whitespace().next()?.parse::<u64>().ok()).map(|k| k * 1024)
}

/// mm_stat de zram : (données d'origine, données compressées).
pub fn mm_stat(text: &str) -> Option<(u64, u64)> {
    let mut it = text.split_whitespace().map(|v| v.parse::<u64>().ok());
    Some((it.next()??, it.next()??))
}

/// Algorithme actif dans « lz4 lz4hc [zstd] deflate ».
pub fn active_algorithm(text: &str) -> Option<String> {
    text.split_whitespace().find_map(|w| w.strip_prefix('[')?.strip_suffix(']').map(str::to_string))
}

#[derive(Debug, Clone, PartialEq)]
pub struct Swap {
    pub device: String,
    pub size: u64,
    pub used: u64,
    pub priority: i64,
}

/// Lignes de /proc/swaps (tailles en Kio).
pub fn parse_swaps(text: &str) -> Vec<Swap> {
    text.lines()
        .skip(1)
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            (f.len() >= 5).then(|| Swap {
                device: f[0].to_string(),
                size: f[2].parse::<u64>().unwrap_or(0) * 1024,
                used: f[3].parse::<u64>().unwrap_or(0) * 1024,
                priority: f[4].parse().unwrap_or(0),
            })
        })
        .collect()
}

/// Part de la mémoire réservée par une expression zram-size :
/// « ram / 4 » → 25, « min(ram / 2, 8192) » → 50, « ram * 0.3 » → 30.
pub fn size_percent(expr: &str) -> Option<u32> {
    let e: String = expr.chars().filter(|c| !c.is_whitespace()).collect();
    let rest = &e[e.find("ram")? + 3..];
    let num = |s: &str| s.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect::<String>().parse::<f64>().ok();
    let p = if let Some(r) = rest.strip_prefix('/') {
        100.0 / num(r)?
    } else if let Some(r) = rest.strip_prefix('*') {
        num(r)? * 100.0
    } else {
        100.0
    };
    (p > 0.0 && p <= 200.0).then(|| p.round() as u32)
}

/// Texte de la configuration de zram-generator active (/etc prioritaire).
fn zram_conf() -> (String, bool) {
    match files::read(ZRAM_CONF) {
        Some(t) => (t, true),
        None => (files::read(ZRAM_VENDOR_CONF).unwrap_or_default(), false),
    }
}

/// La configuration crée-t-elle zram0 ?
pub fn zram_configured(conf: &str) -> bool {
    files::ini::sections(conf).iter().any(|s| s == "zram0")
}

/// Active ou modifie zram0 dans une configuration (les autres lignes sont conservées).
pub fn zram_set(conf: &str, key: &str, value: &str) -> String {
    files::ini::set(conf, "zram0", key, Some(value))
}

/// Configuration qui désactive zram (le fichier de /etc remplace celui de la distribution).
pub const ZRAM_OFF: &str = "# Géré par Musubi (Mamori) : mémoire compressée désactivée.\n# Supprimez ce fichier pour revenir au réglage de la distribution.\n";

pub fn ramdisk_unit(size_gib: u64, uid: u32, gid: u32) -> String {
    format!(
        "# Géré par Musubi (Mamori) : dossier en mémoire, vidé à chaque arrêt.\n[Unit]\nDescription=Dossier ultra-rapide en mémoire (Musubi)\n\n[Mount]\nWhat=tmpfs\nWhere={RAMDISK_DIR}\nType=tmpfs\nOptions=size={size_gib}G,mode=0700,uid={uid},gid={gid},nosuid,nodev\n\n[Install]\nWantedBy=local-fs.target\n"
    )
}

/// Taille (Gio) d'un dossier en mémoire d'après son unité.
pub fn ramdisk_size(unit: &str) -> Option<u64> {
    unit.lines().find_map(|l| l.trim().strip_prefix("Options=")?.split(',').find_map(|o| o.strip_prefix("size=")?.strip_suffix('G')?.parse().ok()))
}

/// Remplace la taille dans l'unité, sans toucher au reste.
pub fn ramdisk_resize(unit: &str, size_gib: u64) -> String {
    let mut out = String::new();
    for l in unit.lines() {
        if let Some(opts) = l.trim().strip_prefix("Options=") {
            let o: Vec<String> = opts.split(',').map(|o| if o.starts_with("size=") { format!("size={size_gib}G") } else { o.to_string() }).collect();
            out.push_str(&format!("Options={}\n", o.join(",")));
        } else {
            out.push_str(l);
            out.push('\n');
        }
    }
    out
}

fn gib(b: u64) -> String {
    human_bytes(b)
}

fn read_num(p: &str) -> Option<u64> {
    files::read(p)?.trim().parse().ok()
}

fn total_ram() -> u64 {
    files::read("/proc/meminfo").and_then(|t| meminfo(&t, "MemTotal")).unwrap_or(0)
}

fn zram_active() -> bool {
    files::read("/proc/swaps").is_some_and(|t| parse_swaps(&t).iter().any(|s| s.device.contains("zram")))
}

fn fstab_has(path: &str) -> bool {
    files::read("/etc/fstab").is_some_and(|t| t.lines().any(|l| !l.trim_start().starts_with('#') && l.split_whitespace().nth(1) == Some(path)))
}

/* ───────────── Applications ───────────── */

/// Recharge la configuration de zram et l'applique tout de suite si c'est sans risque.
fn zram_reload(cx: &mut Ctx, on: bool) -> Result<String> {
    cmd::check("systemctl", &["daemon-reload"])?;
    // Vider la mémoire compressée remet ses données en mémoire vive : il faut la place
    let stored = files::read("/sys/block/zram0/mm_stat").and_then(|t| mm_stat(&t)).map(|(o, _)| o).unwrap_or(0);
    let avail = files::read("/proc/meminfo").and_then(|t| meminfo(&t, "MemAvailable")).unwrap_or(0);
    if zram_active() && stored > avail / 2 {
        return Ok("Changement enregistré : il sera appliqué au prochain démarrage (trop de données compressées pour le faire maintenant).".into());
    }
    cx.progress("Application à la mémoire compressée…");
    if Path::new("/sys/block/zram0").exists() {
        cmd::check("systemctl", &["stop", "dev-zram0.swap", "systemd-zram-setup@zram0.service"])?;
    }
    if on {
        cmd::check("systemctl", &["start", "dev-zram0.swap"]).context("La mémoire compressée n'a pas démarré")?;
    }
    Ok(String::new())
}

fn zram_package() -> Packages {
    Packages::new(&["zram-generator"]).debian(&["systemd-zram-generator"])
}

fn set_zram(cx: &mut Ctx, on: bool) -> Result<String> {
    let (conf, _) = zram_conf();
    if on {
        if !pkg::all_installed(cx, &zram_package()) {
            pkg::install(cx, &zram_package())?;
        }
        let (conf, _) = zram_conf();
        if !zram_configured(&conf) || files::ini::get(&conf, "zram0", "zram-size").is_none() {
            let base = if conf.trim().starts_with("# Géré par Musubi") { String::new() } else { conf };
            let new = zram_set(&zram_set(&base, "zram-size", "min(ram / 2, 8192)"), "compression-algorithm", "zstd");
            files::write(cx, ZRAM_CONF, &new, 0o644)?;
        }
    } else {
        if !zram_configured(&conf) && !zram_active() {
            return Ok("La mémoire compressée est déjà désactivée.".into());
        }
        files::write(cx, ZRAM_CONF, ZRAM_OFF, 0o644)?;
    }
    let note = zram_reload(cx, on)?;
    Ok(if !note.is_empty() {
        note
    } else if on {
        "Mémoire compressée activée.".into()
    } else {
        "Mémoire compressée désactivée.".into()
    })
}

fn set_zram_key(cx: &mut Ctx, key: &str, value: &str, done: &str) -> Result<String> {
    let (conf, _) = zram_conf();
    if !zram_configured(&conf) {
        bail!("Activez d'abord la mémoire compressée.");
    }
    files::write(cx, ZRAM_CONF, &zram_set(&conf, key, value), 0o644)?;
    let note = zram_reload(cx, true)?;
    Ok(if note.is_empty() { done.into() } else { note })
}

/// Profil Firefox utilisé par profile-sync-daemon : Ok(chemin) ou raison.
fn firefox_profile(home: &Path) -> std::result::Result<PathBuf, &'static str> {
    let classic = home.join(".mozilla/firefox");
    if classic.join("profiles.ini").exists() {
        return Ok(classic);
    }
    if home.join(".var/app/org.mozilla.firefox").exists() {
        return Err("Firefox Flatpak : son profil est isolé, profile-sync-daemon ne peut pas le prendre en charge.");
    }
    if home.join(".config/mozilla/firefox").exists() {
        return Err("Ce Firefox range son profil dans ~/.config/mozilla, que profile-sync-daemon ne sait pas encore gérer.");
    }
    Err("Aucun profil Firefox trouvé : lancez Firefox une première fois.")
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default()
}

fn firefox_running() -> bool {
    let uid = files::read("/proc/self/loginuid").unwrap_or_default();
    let mut args = vec!["-x", "firefox"];
    if !uid.trim().is_empty() && uid.trim() != "4294967295" {
        args = vec!["-u", uid.trim(), "-x", "firefox"];
    }
    cmd::ok("pgrep", &args) || cmd::ok("pgrep", &["-x", "firefox-bin"])
}

/* ───────────── Rubrique ───────────── */

pub fn section(m: &mut Module) {
    let ram = total_ram();
    let max_disk = (ram / GIB / 2).max(1) as f64;
    let mut s = m.section("memory", "Mémoire", "Mémoire compressée, échange sur disque et dossiers en mémoire.");

    s.list("usage", "Utilisation de la mémoire", "").keywords(&["mémoire", "ram", "zram", "swap", "échange"]).probe(|_| {
        let info = files::read("/proc/meminfo").unwrap_or_default();
        let (total, avail) = (meminfo(&info, "MemTotal").unwrap_or(0), meminfo(&info, "MemAvailable").unwrap_or(0));
        if total == 0 {
            return ItemState::unavailable("Mesure impossible.");
        }
        let cache = meminfo(&info, "Cached").unwrap_or(0) + meminfo(&info, "Buffers").unwrap_or(0);
        let used = total.saturating_sub(avail);
        let mut rows = vec![Row::new("Mémoire vive")
            .subtitle(format!("Cache des fichiers {} (libéré au besoin) · {} disponibles", gib(cache), gib(avail)))
            .value(format!("{} utilisés sur {}", gib(used), gib(total)))
            .meter(used as f64 / total as f64)
            .health(if avail < total / 10 { Health::Warning } else { Health::Good })];
        let swaps = parse_swaps(&files::read("/proc/swaps").unwrap_or_default());
        for sw in &swaps {
            let name = sw.device.rsplit('/').next().unwrap_or(&sw.device).to_string();
            if name.starts_with("zram") {
                let (orig, compr) = files::read(format!("/sys/block/{name}/mm_stat")).and_then(|t| mm_stat(&t)).unwrap_or((0, 0));
                let ratio = if compr > 0 && orig >= 1024 * 1024 { format!("× {:.1}", orig as f64 / compr as f64).replace('.', ",") } else { "vide".into() };
                rows.push(
                    Row::new("Contenu compressé")
                        .subtitle(if orig >= 1024 * 1024 {
                            format!("{} de données tiennent dans {} · {} réservés", gib(orig), gib(compr), gib(sw.size))
                        } else {
                            format!("Rien à compresser pour l'instant · {} réservés", gib(sw.size))
                        })
                        .value(ratio)
                        .meter(sw.used as f64 / sw.size.max(1) as f64)
                        .health(Health::Good),
                );
            } else {
                let first = swaps.iter().any(|z| z.device.contains("zram") && z.priority > sw.priority);
                rows.push(
                    Row::new(format!("Échange sur disque · {name}"))
                        .subtitle(format!("{}{}", gib(sw.size), if first { " · utilisé après la mémoire compressée" } else { "" }))
                        .value(format!("{} utilisés", gib(sw.used)))
                        .meter(sw.used as f64 / sw.size.max(1) as f64)
                        .health(Health::Neutral),
                );
            }
        }
        ItemState::default().with_rows(rows)
    });

    s.toggle("zram", "Mémoire compressée", "Recommandée : moins de blocages quand la mémoire est pleine, moins d'écritures sur le SSD")
        .keywords(&["zram", "compression", "swap", "mémoire"])
        .confirm_off("La mémoire compressée sera vidée : son contenu repasse en mémoire vive.")
        .probe(|_| {
            let on = zram_active();
            let (conf, _) = zram_conf();
            let st = ItemState::value(on);
            match (on, zram_configured(&conf)) {
                (true, true) => st.with_detail("Active, utilisée en priorité avant le disque").with_health(Health::Good),
                (true, false) => st.with_detail("Active · sera désactivée au prochain démarrage"),
                (false, true) => st.with_detail("Prévue : démarre au prochain démarrage"),
                (false, false) => st.with_detail("Désactivée"),
            }
        })
        .apply(|cx, v| set_zram(cx, v.as_bool() == Some(true)));

    s.number("zram_size", "Taille réservée", "Part de la mémoire vive que la compression peut occuper au plus", 10.0, 100.0, 5.0, "%")
        .advanced()
        .keywords(&["zram", "taille"])
        .probe(|_| {
            let (conf, _) = zram_conf();
            if !zram_configured(&conf) {
                return ItemState::unavailable("Activez d'abord la mémoire compressée.");
            }
            let expr = files::ini::get(&conf, "zram0", "zram-size").unwrap_or_else(|| "min(ram / 2, 4096)".into());
            let pct = size_percent(&expr).unwrap_or(50);
            let size = read_num("/sys/block/zram0/disksize").unwrap_or(0);
            let st = ItemState::value(pct as f64);
            if size > 0 { st.with_detail(format!("{} réservés en ce moment", gib(size))) } else { st }
        })
        .apply(|cx, v| {
            let pct = v.as_f64().unwrap_or(50.0).clamp(10.0, 100.0).round() as u32;
            let expr = if pct == 100 { "ram".to_string() } else { format!("ram * {}", pct as f64 / 100.0) };
            set_zram_key(cx, "zram-size", &expr, &format!("Taille réservée : {pct} % de la mémoire."))
        });

    s.choice("zram_algo", "Méthode de compression", "zstd compresse le mieux · lz4 est le plus rapide", &[("zstd", "zstd (recommandé)"), ("lz4", "lz4"), ("lzo-rle", "lzo-rle")])
        .advanced()
        .keywords(&["zram", "zstd", "lz4", "algorithme"])
        .probe(|_| {
            let (conf, _) = zram_conf();
            if !zram_configured(&conf) {
                return ItemState::unavailable("Activez d'abord la mémoire compressée.");
            }
            let live = files::read("/sys/block/zram0/comp_algorithm").and_then(|t| active_algorithm(&t));
            let set = files::ini::get(&conf, "zram0", "compression-algorithm").and_then(|a| a.split_whitespace().next().map(str::to_string));
            ItemState::value(set.or(live).unwrap_or_else(|| "lzo-rle".into()))
        })
        .apply(|cx, v| {
            let a = v.as_str().unwrap_or_default();
            if !["zstd", "lz4", "lzo-rle"].contains(&a) {
                bail!("Méthode inconnue.");
            }
            set_zram_key(cx, "compression-algorithm", a, &format!("Méthode de compression : {a}."))
        });

    s.number("swappiness", "Tendance à compresser (swappiness)", "Plus la valeur est haute, plus le système compresse tôt la mémoire inutilisée", 0.0, 200.0, 10.0, "")
        .advanced()
        .keywords(&["swappiness", "sysctl", "swap"])
        .probe(|_| {
            let Some(v) = read_num("/proc/sys/vm/swappiness") else { return ItemState::unavailable("Valeur illisible.") };
            let st = ItemState::value(v as f64);
            if zram_active() {
                st.with_detail("Avec la mémoire compressée, 100 à 180 est conseillé")
            } else {
                st.with_detail("Sans mémoire compressée, 60 est la valeur habituelle")
            }
        })
        .apply(|cx, v| {
            let n = v.as_f64().unwrap_or(60.0).clamp(0.0, 200.0).round() as u64;
            files::write(cx, SWAPPINESS_DROPIN, &format!("# Géré par Musubi (Mamori)\nvm.swappiness = {n}\n"), 0o644)?;
            cmd::check("sysctl", &["-q", "-w", &format!("vm.swappiness={n}")])?;
            Ok(format!("Tendance à compresser : {n}."))
        });

    s.toggle("tmp_ram", "Fichiers temporaires (/tmp) en mémoire", "Rapide et sans écriture sur le disque ; vidé à chaque arrêt")
        .keywords(&["tmp", "tmpfs", "temporaire"])
        .probe(|_| {
            if fstab_has("/tmp") {
                return ItemState::unavailable("Réglé à la main dans /etc/fstab.");
            }
            let st = systemd::state("tmp.mount");
            if !st.exists() && st.file_state != "masked" {
                return ItemState::unavailable("Non pris en charge par ce système.");
            }
            let planned = st.file_state != "masked";
            let now = cmd::capture("findmnt", &["-n", "-o", "FSTYPE,SIZE", "/tmp"]).unwrap_or_default();
            let mounted = now.starts_with("tmpfs");
            let st = ItemState::value(planned);
            if planned != mounted {
                st.with_detail("Changement appliqué au prochain démarrage")
            } else if mounted {
                st.with_detail(format!("Activé · {} au plus", now.split_whitespace().nth(1).unwrap_or("?").replace('G', " Gio").replace('.', ",")))
            } else {
                st.with_detail("Désactivé : /tmp est sur le disque")
            }
        })
        .apply(|cx, v| {
            let on = v.as_bool() == Some(true);
            cmd::check("systemctl", &[if on { "unmask" } else { "mask" }, "tmp.mount"])?;
            cx.record(Change::Other { description: format!("/tmp en mémoire {} (tmp.mount)", if on { "réactivé" } else { "désactivé" }) });
            Ok("Changement appliqué au prochain démarrage.".into())
        });

    s.toggle("ramdisk", "Dossier ultra-rapide", "/mnt/ramdisk : pour des fichiers temporaires, des compilations, des tests. Tout son contenu disparaît à l'arrêt.")
        .advanced()
        .keywords(&["ramdisk", "tmpfs", "dossier en mémoire"])
        .confirm("Le contenu de /mnt/ramdisk disparaît à chaque arrêt de l'ordinateur : n'y gardez rien d'important.")
        .confirm_off("Le contenu actuel de /mnt/ramdisk sera effacé.")
        .probe(|_| {
            let st = systemd::state("mnt-ramdisk.mount");
            if !Path::new(RAMDISK_UNIT).exists() {
                return if fstab_has(RAMDISK_DIR) { ItemState::unavailable("Réglé à la main dans /etc/fstab.") } else { ItemState::value(false).with_detail("Désactivé") };
            }
            let used = cmd::capture("df", &["-B1", "--output=used", RAMDISK_DIR]).and_then(|t| t.lines().nth(1)?.trim().parse::<u64>().ok());
            ItemState::value(st.is_active()).with_detail(match (st.is_active(), used) {
                (true, Some(u)) => format!("{} · {} utilisés · vidé à l'arrêt", RAMDISK_DIR, gib(u)),
                _ => "Prévu mais non monté".into(),
            })
        })
        .apply(move |cx, v| {
            if v.as_bool() == Some(true) {
                let who = cx.require_caller()?;
                let size = (total_ram() / GIB / 8).clamp(1, 4);
                files::write(cx, RAMDISK_UNIT, &ramdisk_unit(size, who.uid, gid_of(who.uid)), 0o644)?;
                cmd::check("systemctl", &["daemon-reload"])?;
                systemd::enable_now(cx, "mnt-ramdisk.mount")?;
                Ok(format!("Dossier ultra-rapide prêt : {RAMDISK_DIR} ({size} Gio au plus)."))
            } else {
                systemd::disable_now(cx, "mnt-ramdisk.mount")?;
                files::remove(cx, RAMDISK_UNIT)?;
                cmd::check("systemctl", &["daemon-reload"])?;
                Ok("Dossier ultra-rapide supprimé.".into())
            }
        });

    s.number("ramdisk_size", "Taille du dossier ultra-rapide", "Il ne prend de la mémoire que pour ce qu'il contient", 1.0, max_disk, 1.0, "Gio")
        .advanced()
        .keywords(&["ramdisk", "taille"])
        .probe(|_| match files::read(RAMDISK_UNIT).and_then(|u| ramdisk_size(&u)) {
            Some(n) => ItemState::value(n as f64),
            None => ItemState::unavailable("Activez d'abord le dossier ultra-rapide."),
        })
        .apply(move |cx, v| {
            let n = (v.as_f64().unwrap_or(1.0).round() as u64).clamp(1, max_disk as u64);
            let Some(unit) = files::read(RAMDISK_UNIT) else { bail!("Activez d'abord le dossier ultra-rapide.") };
            files::write(cx, RAMDISK_UNIT, &ramdisk_resize(&unit, n), 0o644)?;
            cmd::check("systemctl", &["daemon-reload"])?;
            if systemd::state("mnt-ramdisk.mount").is_active() {
                cmd::check("mount", &["-o", &format!("remount,size={n}G"), RAMDISK_DIR]).context("Le dossier contient plus de données que la nouvelle taille")?;
            }
            Ok(format!("Taille du dossier : {n} Gio."))
        });

    // Firefox en mémoire : l'outil s'installe pour tout le système, puis chacun l'active pour soi
    s.action("psd_install", "Outil « Firefox en mémoire »", "profile-sync-daemon, depuis les dépôts officiels", "Installer")
        .advanced()
        .keywords(&["firefox", "navigateur", "psd", "profile-sync-daemon"])
        .probe(|cx| {
            if pkg::is_installed(cx.package_manager(), "profile-sync-daemon") {
                ItemState::value(true).locked("Installé").with_detail("Prêt : activez « Firefox en mémoire » ci-dessous").with_health(Health::Good)
            } else {
                ItemState::default().with_detail("Nécessaire pour mettre Firefox en mémoire")
            }
        })
        .apply(|cx, _| {
            pkg::install(cx, &Packages::new(&["profile-sync-daemon"]))?;
            Ok("Outil installé : activez maintenant « Firefox en mémoire ».".into())
        });

    s.toggle("firefox_ram", "Firefox en mémoire", "Le profil (onglets, cache, historique) vit en mémoire et est recopié sur le disque chaque heure et à l'arrêt")
        .advanced()
        .user()
        .keywords(&["firefox", "navigateur", "psd", "profil"])
        .probe(|_| {
            if !cmd::exists("psd") {
                return ItemState::unavailable("Installez d'abord l'outil « Firefox en mémoire » ci-dessus.");
            }
            let profile = match firefox_profile(&home()) {
                Ok(p) => p,
                Err(why) => return ItemState::unavailable(why),
            };
            let on = cmd::ok("systemctl", &["--user", "is-enabled", "-q", "psd.service"]);
            let st = ItemState::value(on);
            if on {
                let size = cmd::capture("du", &["-sb", &profile.to_string_lossy()]).and_then(|t| t.split_whitespace().next()?.parse::<u64>().ok());
                st.with_detail(match size {
                    Some(b) => format!("Actif · profil de {} en mémoire", gib(b)),
                    None => "Actif".into(),
                })
                .with_health(Health::Good)
            } else {
                st.with_detail("Désactivé")
            }
        })
        .apply(|_, v| {
            let on = v.as_bool() == Some(true);
            if firefox_running() {
                bail!("Fermez Firefox d'abord : son profil doit être déplacé pendant qu'il est fermé.");
            }
            firefox_profile(&home()).map_err(|e| anyhow!(e))?;
            let verb = if on { "enable" } else { "disable" };
            cmd::check("systemctl", &["--user", verb, "--now", "psd.service"])?;
            Ok(if on { "Firefox en mémoire activé : relancez Firefox.".into() } else { "Firefox reprend son profil sur le disque.".into() })
        });
}

fn gid_of(uid: u32) -> u32 {
    files::read("/etc/passwd")
        .and_then(|t| t.lines().find_map(|l| {
            let f: Vec<&str> = l.split(':').collect();
            (f.len() > 3 && f[2].parse::<u32>().ok() == Some(uid)).then(|| f[3].parse().ok()).flatten()
        }))
        .unwrap_or(uid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_memory_and_swaps() {
        let mi = "MemTotal:       32783740 kB\nMemFree:         8361728 kB\nMemAvailable:   30392740 kB\n";
        assert_eq!(meminfo(mi, "MemTotal"), Some(32783740 * 1024));
        assert_eq!(meminfo(mi, "MemAvail"), None);
        assert_eq!(mm_stat("111026176 27376899 29433856 0 29442048 182 0 852 852"), Some((111026176, 27376899)));
        assert_eq!(active_algorithm("lz4 lz4hc [zstd] deflate \n").as_deref(), Some("zstd"));
        let sw = parse_swaps("Filename\t\t\t\tType\t\tSize\t\tUsed\t\tPriority\n/dev/zram0                              partition\t8195836\t\t115852\t\t100\n/dev/nvme0n1p3                          partition\t33470460\t0\t\t-2\n");
        assert_eq!(sw.len(), 2);
        assert_eq!((sw[0].size, sw[0].used, sw[0].priority), (8195836 * 1024, 115852 * 1024, 100));
        assert_eq!(sw[1].priority, -2);
    }

    #[test]
    fn zram_size_expressions() {
        assert_eq!(size_percent("min(ram / 4, 8192)"), Some(25));
        assert_eq!(size_percent("ram / 2"), Some(50));
        assert_eq!(size_percent("ram * 0.3"), Some(30));
        assert_eq!(size_percent("ram"), Some(100));
        assert_eq!(size_percent("4096"), None);
    }

    #[test]
    fn zram_config_keeps_user_lines() {
        let conf = "# Swap compressé en RAM : absorbe les pics des compilations parallèles.\n[zram0]\nzram-size = min(ram / 4, 8192)\ncompression-algorithm = zstd\nswap-priority = 100\n";
        assert!(zram_configured(conf));
        let n = zram_set(conf, "compression-algorithm", "lz4");
        assert!(n.starts_with("# Swap compressé"), "commentaire conservé");
        assert!(n.contains("compression-algorithm = lz4") && n.contains("swap-priority = 100"));
        assert!(!zram_configured(ZRAM_OFF));
        let fresh = zram_set(&zram_set("", "zram-size", "min(ram / 2, 8192)"), "compression-algorithm", "zstd");
        assert!(zram_configured(&fresh));
        assert_eq!(files::ini::get(&fresh, "zram0", "zram-size").as_deref(), Some("min(ram / 2, 8192)"));
    }

    #[test]
    fn ramdisk_unit_roundtrip() {
        let u = ramdisk_unit(4, 1000, 1000);
        assert!(u.contains("Where=/mnt/ramdisk") && u.contains("Options=size=4G,mode=0700,uid=1000,gid=1000,nosuid,nodev"));
        assert_eq!(ramdisk_size(&u), Some(4));
        let r = ramdisk_resize(&u, 8);
        assert_eq!(ramdisk_size(&r), Some(8));
        assert!(r.contains("uid=1000") && r.contains("WantedBy=local-fs.target"));
    }

    #[test]
    fn firefox_profile_detection() {
        let d = std::env::temp_dir().join(format!("musubi-ff-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        assert!(firefox_profile(&d).is_err());
        std::fs::create_dir_all(d.join(".var/app/org.mozilla.firefox")).unwrap();
        assert!(firefox_profile(&d).unwrap_err().contains("Flatpak"));
        std::fs::create_dir_all(d.join(".mozilla/firefox")).unwrap();
        std::fs::write(d.join(".mozilla/firefox/profiles.ini"), "[Profile0]\nPath=x.default\n").unwrap();
        assert_eq!(firefox_profile(&d).unwrap(), d.join(".mozilla/firefox"));
        let _ = std::fs::remove_dir_all(&d);
    }
}

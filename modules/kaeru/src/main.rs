//! Kaeru (帰る, « revenir ») : sauvegarde du dossier personnel sur un disque
//! externe, automatique, et restauration simple.
//!
//! Chaque sauvegarde est un dossier daté ordinaire, consultable avec le
//! gestionnaire de fichiers. Les fichiers inchangés sont partagés entre
//! sauvegardes par liens physiques (rsync --link-dest) : chaque sauvegarde est
//! complète mais n'occupe que la place des fichiers modifiés. Sur les disques
//! FAT/exFAT (sans liens physiques), une seule copie est tenue à jour.

use musubi_sdk::core::system::human_bytes;
use musubi_sdk::prelude::*;
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

const CONFIG: &str = "/etc/musubi/kaeru.json";
const STATUS: &str = "/var/lib/musubi/kaeru/status.json";
const SERVICE: &str = "/etc/systemd/system/musubi-kaeru.service";
const TIMER: &str = "/etc/systemd/system/musubi-kaeru.timer";
const ROOT_DIR: &str = "Musubi-Sauvegardes";
/// Une sauvegarde automatique au plus toutes les 20 h (le minuteur passe chaque heure).
const AUTO_INTERVAL: u64 = 20 * 3600;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Config {
    #[serde(default)]
    user: Option<String>,
    #[serde(default)]
    disk_uuid: Option<String>,
    #[serde(default)]
    folder: Option<String>,
    #[serde(default = "default_keep")]
    keep: usize,
    #[serde(default = "yes")]
    skip_cache: bool,
}

fn default_keep() -> usize {
    14
}
fn yes() -> bool {
    true
}

impl Default for Config {
    fn default() -> Self {
        Config { user: None, disk_uuid: None, folder: None, keep: default_keep(), skip_cache: true }
    }
}

fn config_path() -> PathBuf {
    std::env::var_os("MUSUBI_KAERU_CONFIG").map(PathBuf::from).unwrap_or_else(|| CONFIG.into())
}

fn status_path() -> PathBuf {
    std::env::var_os("MUSUBI_KAERU_STATUS").map(PathBuf::from).unwrap_or_else(|| STATUS.into())
}

fn load() -> Config {
    files::read(config_path()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn save(cx: &mut Ctx, c: &Config) -> Result<()> {
    files::write(cx, config_path(), &serde_json::to_string_pretty(c)?, 0o644)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Status {
    time: u64,
    ok: bool,
    message: String,
    #[serde(default)]
    last_success: u64,
}

fn load_status() -> Status {
    files::read(status_path()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn save_status(s: &Status) {
    let p = status_path();
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(p, serde_json::to_string_pretty(s).unwrap_or_default());
}

fn now() -> u64 {
    musubi_sdk::core::journal::now()
}

/* ───────────── Disques ───────────── */

#[derive(Debug, Clone, PartialEq)]
struct Mount {
    uuid: String,
    label: String,
    mountpoint: PathBuf,
    fstype: String,
    size: u64,
    avail: u64,
    removable: bool,
}

const SYSTEM_MOUNTS: &[&str] = &["/", "/boot", "/boot/efi", "/efi", "/home", "/var", "/usr", "/opt", "/srv", "/tmp", "/nix", "/gnu"];

fn parse_lsblk(json: &str) -> Vec<Mount> {
    fn walk(v: &Value, parent_model: &str, parent_rm: bool, out: &mut Vec<Mount>) {
        let model = v["model"].as_str().unwrap_or(parent_model).trim().to_string();
        let rm = v["rm"].as_bool().unwrap_or(false) || v["hotplug"].as_bool().unwrap_or(false) || parent_rm;
        if let (Some(mp), Some(uuid), Some(fs)) = (v["mountpoint"].as_str(), v["uuid"].as_str(), v["fstype"].as_str()) {
            let system = SYSTEM_MOUNTS.contains(&mp) || mp.starts_with("/boot") || mp.starts_with('[') || fs == "swap";
            if !system {
                let label = v["label"].as_str().map(str::to_string).filter(|s| !s.is_empty()).unwrap_or_else(|| {
                    if model.is_empty() { v["name"].as_str().unwrap_or("disque").to_string() } else { model.clone() }
                });
                out.push(Mount {
                    uuid: uuid.to_string(),
                    label,
                    mountpoint: PathBuf::from(mp),
                    fstype: fs.to_string(),
                    size: v["size"].as_u64().unwrap_or(0),
                    avail: v["fsavail"].as_u64().unwrap_or(0),
                    removable: rm,
                });
            }
        }
        for c in v["children"].as_array().into_iter().flatten() {
            walk(c, &model, rm, out);
        }
    }
    let mut out = Vec::new();
    if let Ok(v) = serde_json::from_str::<Value>(json) {
        for d in v["blockdevices"].as_array().into_iter().flatten() {
            walk(d, "", false, &mut out);
        }
    }
    out
}

fn mounts() -> Vec<Mount> {
    cmd::capture("lsblk", &["-J", "-b", "-o", "NAME,UUID,LABEL,MOUNTPOINT,FSTYPE,SIZE,FSAVAIL,RM,HOTPLUG,MODEL"])
        .map(|j| parse_lsblk(&j))
        .unwrap_or_default()
}

/// Les liens physiques (sauvegardes successives économes) sont-ils possibles ?
fn supports_links(fstype: &str) -> bool {
    !matches!(fstype, "vfat" | "exfat" | "msdos" | "fat" | "fat32")
}

#[derive(Debug, Clone)]
struct Destination {
    root: PathBuf,
    fstype: String,
    label: String,
}

/// Destination configurée, si elle est actuellement accessible.
fn destination(c: &Config) -> Option<Destination> {
    if let Some(uuid) = &c.disk_uuid {
        let m = mounts().into_iter().find(|m| &m.uuid == uuid)?;
        return Some(Destination { root: m.mountpoint, fstype: m.fstype, label: m.label });
    }
    let folder = PathBuf::from(c.folder.as_ref()?);
    if !folder.is_dir() {
        return None;
    }
    let fstype = cmd::capture("findmnt", &["-no", "FSTYPE", "-T", &folder.to_string_lossy()]).map(|s| s.trim().to_string()).unwrap_or_default();
    Some(Destination { label: folder.display().to_string(), root: folder, fstype })
}

fn hostname() -> String {
    files::read("/proc/sys/kernel/hostname").map(|s| s.trim().to_string()).unwrap_or_else(|| "ordinateur".into())
}

fn backup_dir(dest: &Destination, user: &str) -> PathBuf {
    dest.root.join(ROOT_DIR).join(hostname()).join(user)
}

/// Sauvegardes datées présentes (les plus anciennes d'abord).
fn snapshots(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.path().is_dir())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| is_stamp(n))
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

fn is_stamp(n: &str) -> bool {
    n.len() == 17 && n.as_bytes()[4] == b'-' && n.as_bytes()[10] == b'_' && n.chars().filter(|c| c.is_ascii_digit()).count() == 14
}

/// « 2026-12-08_210305 » → « 08/12/2026 à 21 h 03 »
fn stamp_label(s: &str) -> String {
    if !is_stamp(s) {
        return s.to_string();
    }
    format!("{}/{}/{} à {} h {}", &s[8..10], &s[5..7], &s[0..4], &s[11..13], &s[13..15])
}

fn stamp_now() -> String {
    cmd::capture("date", &["+%Y-%m-%d_%H%M%S"]).map(|s| s.trim().to_string()).unwrap_or_else(|| "0000-00-00_000000".into())
}

fn ago(ts: u64) -> String {
    musubi_sdk::core::journal::relative_time(ts)
}

/* ───────────── Sauvegarde ───────────── */

fn excludes(skip_cache: bool) -> Vec<&'static str> {
    let mut v = vec![
        // Jeux Steam : volumineux et retéléchargeables
        ".local/share/Steam/steamapps/common",
        ".local/share/Steam/steamapps/shadercache",
        ".var/app/com.valvesoftware.Steam/.local/share/Steam/steamapps/common",
        ".steam",
        // Systèmes de fichiers spéciaux et éléments temporaires
        ".gvfs",
        ".local/share/gvfs-metadata",
        ".dbus",
    ];
    if skip_cache {
        v.extend([".cache", ".local/share/Trash", ".var/app/*/cache", ".thumbnails", ".npm/_cacache", ".cargo/registry", ".rustup/toolchains", "**/target/debug", "**/target/release"]);
    }
    v
}

/// Lance rsync en suivant sa progression (lignes séparées par \r).
fn rsync(cx: &Ctx, args: &[String]) -> Result<i32> {
    let mut child = Command::new("rsync")
        .args(args)
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| anyhow!("rsync est introuvable ou ne démarre pas : {e}"))?;
    let stderr = child.stderr.take().expect("stderr");
    let err_thread = std::thread::spawn(move || std::io::read_to_string(stderr).unwrap_or_default());
    let mut out = child.stdout.take().expect("stdout");
    let mut buf = [0u8; 4096];
    let mut line = Vec::new();
    let mut last_pct = -1i64;
    loop {
        let n = out.read(&mut buf).unwrap_or(0);
        if n == 0 {
            break;
        }
        for &b in &buf[..n] {
            if b == b'\r' || b == b'\n' {
                let text = String::from_utf8_lossy(&line).to_string();
                line.clear();
                // « 1,234,567  45%  12.34MB/s  0:01:23 (xfr#12, to-chk=100/2000) »
                if let Some(pct) = text.split_whitespace().find_map(|w| w.strip_suffix('%').and_then(|p| p.parse::<i64>().ok()))
                    && pct != last_pct {
                        last_pct = pct;
                        cx.progress_fraction(format!("Copie des fichiers : {pct} %"), pct as f64 / 100.0);
                    }
            } else {
                line.push(b);
            }
        }
    }
    let status = child.wait()?;
    let err = err_thread.join().unwrap_or_default();
    let code = status.code().unwrap_or(-1);
    // 24 : fichiers disparus pendant la copie (normal sur un système actif)
    if code == 0 || code == 24 || code == 23 {
        return Ok(code);
    }
    let reason = cmd::plain_reason(&err).unwrap_or("La copie a échoué.");
    let tail: Vec<&str> = err.lines().filter(|l| !l.trim().is_empty()).collect();
    bail!("{reason}\nrsync (code {code}) : {}", tail[tail.len().saturating_sub(5)..].join("\n"))
}

fn user_home(user: &str) -> Result<PathBuf> {
    let text = files::read("/etc/passwd").unwrap_or_default();
    text.lines()
        .find_map(|l| {
            let f: Vec<&str> = l.split(':').collect();
            (f.len() >= 7 && f[0] == user).then(|| PathBuf::from(f[5]))
        })
        .ok_or_else(|| anyhow!("Utilisateur « {user} » introuvable."))
}

fn run_backup(cx: &mut Ctx, c: &Config) -> Result<String> {
    let user = c.user.clone().ok_or_else(|| anyhow!("Choisissez d'abord le disque de sauvegarde."))?;
    let dest = destination(c).ok_or_else(|| anyhow!("Le disque de sauvegarde n'est pas branché."))?;
    let home = user_home(&user)?;
    let dir = backup_dir(&dest, &user);
    std::fs::create_dir_all(&dir).map_err(|e| anyhow!("Impossible d'écrire sur le disque de sauvegarde : {e}"))?;
    cx.progress("Préparation de la sauvegarde…");

    let mut args: Vec<String> = vec!["--info=progress2".into(), "--no-inc-recursive".into(), "--delete".into(), "--delete-excluded".into()];
    for e in excludes(c.skip_cache) {
        // « **/x » : n'importe où ; sinon depuis la racine du dossier personnel
        args.push(if e.starts_with("**/") { format!("--exclude={e}") } else { format!("--exclude=/{e}") });
    }
    let src = format!("{}/", home.display());
    let message;
    if supports_links(&dest.fstype) {
        let previous = snapshots(&dir).last().cloned();
        let stamp = stamp_now();
        let partial = dir.join(format!("{stamp}.en-cours"));
        args.splice(0..0, ["-aH".to_string(), "--numeric-ids".to_string()]);
        if let Some(p) = &previous {
            args.push(format!("--link-dest={}", dir.join(p).display()));
        }
        args.push(src);
        args.push(format!("{}/", partial.display()));
        let code = rsync(cx, &args)?;
        std::fs::rename(&partial, dir.join(&stamp))?;
        // Nettoyage des sauvegardes interrompues et des plus anciennes
        if let Ok(rd) = std::fs::read_dir(&dir) {
            for e in rd.flatten() {
                if e.file_name().to_string_lossy().ends_with(".en-cours") {
                    let _ = std::fs::remove_dir_all(e.path());
                }
            }
        }
        let all = snapshots(&dir);
        let extra = all.len().saturating_sub(c.keep.max(1));
        for old in &all[..extra] {
            cx.progress(format!("Suppression de l'ancienne sauvegarde du {}…", stamp_label(old)));
            let _ = std::fs::remove_dir_all(dir.join(old));
        }
        message = if code == 0 {
            format!("Sauvegarde du {} terminée.", stamp_label(&stamp))
        } else {
            format!("Sauvegarde du {} terminée (quelques fichiers illisibles ou modifiés pendant la copie ont été ignorés).", stamp_label(&stamp))
        };
        cx.record(Change::Other { description: format!("Sauvegarde {} sur {}", stamp, dest.label) });
    } else {
        // FAT/exFAT : une seule copie, sans propriétaires ni liens
        args.splice(0..0, ["-rt".to_string(), "--modify-window=2".to_string()]);
        args.push(src);
        args.push(format!("{}/", dir.join("copie").display()));
        rsync(cx, &args)?;
        message = "Copie de sauvegarde mise à jour.".into();
        cx.record(Change::Other { description: format!("Copie de sauvegarde mise à jour sur {}", dest.label) });
    }
    Ok(message)
}

/// Notification de bureau à l'utilisateur (sauvegardes automatiques).
fn notify_user(user: &str, title: &str, body: &str) {
    let Some(uid) = files::read("/etc/passwd").and_then(|t| {
        t.lines().find_map(|l| {
            let f: Vec<&str> = l.split(':').collect();
            (f.len() > 2 && f[0] == user).then(|| f[2].to_string())
        })
    }) else {
        return;
    };
    let bus = format!("/run/user/{uid}/bus");
    if !Path::new(&bus).exists() {
        return;
    }
    let _ = cmd::run_timeout(
        "runuser",
        &[
            "-u", user, "--", "env", &format!("DBUS_SESSION_BUS_ADDRESS=unix:path={bus}"),
            "gdbus", "call", "--session", "--dest", "org.freedesktop.Notifications",
            "--object-path", "/org/freedesktop/Notifications", "--method", "org.freedesktop.Notifications.Notify",
            "Musubi", "0", "drive-harddisk-symbolic", title, body, "[]", "{}", "8000",
        ],
        Duration::from_secs(10),
    );
}

fn units(exe: &Path) -> (String, String) {
    (
        format!(
            "# Géré par Musubi (Kaeru)\n[Unit]\nDescription=Musubi : sauvegarde automatique\n\n[Service]\nType=oneshot\nExecStart={} run backup_scheduled\nNice=10\nIOSchedulingClass=idle\n",
            exe.display()
        ),
        "# Géré par Musubi (Kaeru)\n[Unit]\nDescription=Musubi : vérifie chaque heure si une sauvegarde est due\n\n[Timer]\nOnBootSec=10min\nOnCalendar=hourly\nPersistent=true\n\n[Install]\nWantedBy=timers.target\n".to_string(),
    )
}

/* ───────────── Module ───────────── */

fn main() {
    let mut m = Module::new("kaeru");
    let mut s = m.section(
        "backup",
        "Sauvegarde",
        "Copie de votre dossier personnel (documents, photos, musique, réglages des applications) sur un disque externe. Les jeux Steam ne sont pas copiés : ils se retéléchargent.",
    );

    s.choice("destination", "Disque de sauvegarde", "Clé USB ou disque dur branché sur l'ordinateur", &[])
        .keywords(&["disque", "usb", "externe", "sauvegarde"])
        .probe(|_| {
            let c = load();
            let mut options: Vec<ChoiceOption> = mounts()
                .into_iter()
                .map(|m| {
                    let kind = if m.removable { "externe" } else { "interne" };
                    ChoiceOption::new(format!("uuid:{}", m.uuid), format!("{} ({kind}, {} libres)", m.label, human_bytes(m.avail)))
                })
                .collect();
            let current = match (&c.disk_uuid, &c.folder) {
                (Some(u), _) => format!("uuid:{u}"),
                (None, Some(f)) => format!("dossier:{f}"),
                _ => String::new(),
            };
            if let Some(f) = &c.folder {
                options.push(ChoiceOption::new(format!("dossier:{f}"), format!("Dossier {f}")));
            }
            if !current.is_empty() && !options.iter().any(|o| o.value == current) {
                options.push(ChoiceOption::new(&current, "Disque choisi (débranché)"));
            }
            if options.is_empty() {
                return ItemState::unavailable("Branchez un disque externe (clé USB, disque dur), puis actualisez.");
            }
            let st = ItemState::value(current.clone()).with_options(options);
            match destination(&c) {
                Some(d) if !supports_links(&d.fstype) => {
                    st.with_detail(format!("Format {} : une seule copie, mise à jour à chaque sauvegarde", d.fstype))
                }
                Some(_) => st.with_detail("Branché").with_health(Health::Good),
                None if !current.is_empty() => st.with_detail("Débranché : la sauvegarde attend qu'il revienne").with_health(Health::Warning),
                None => st.with_detail("Aucun disque choisi"),
            }
        })
        .apply(|cx, v| {
            let user = cx.require_caller()?.name.clone();
            let v = v.as_str().unwrap_or_default();
            let mut c = load();
            if let Some(u) = v.strip_prefix("uuid:") {
                c.disk_uuid = Some(u.to_string());
                c.folder = None;
            } else if let Some(f) = v.strip_prefix("dossier:") {
                c.folder = Some(f.to_string());
                c.disk_uuid = None;
            }
            c.user = Some(user);
            save(cx, &c)?;
            Ok("Disque de sauvegarde choisi.".into())
        });

    s.toggle("auto", "Sauvegarde automatique", "Une fois par jour, dès que le disque est branché")
        .keywords(&["automatique", "quotidienne"])
        .probe(|_| {
            let c = load();
            if c.disk_uuid.is_none() && c.folder.is_none() {
                return ItemState::value(false).locked("Choisissez d'abord le disque de sauvegarde.");
            }
            let st = systemd::state("musubi-kaeru.timer");
            ItemState::value(st.is_enabled()).with_detail(if st.is_enabled() { "Chaque jour" } else { "Désactivée" })
        })
        .apply(|cx, v| {
            if v.as_bool() == Some(true) {
                let exe = std::env::current_exe()?;
                let (service, timer) = units(&exe);
                files::write(cx, SERVICE, &service, 0o644)?;
                files::write(cx, TIMER, &timer, 0o644)?;
                cmd::check("systemctl", &["daemon-reload"])?;
                systemd::enable_now(cx, "musubi-kaeru.timer")?;
                Ok("Sauvegarde automatique activée.".into())
            } else {
                systemd::disable_now(cx, "musubi-kaeru.timer")?;
                Ok("Sauvegarde automatique désactivée.".into())
            }
        });

    s.info("last", "Dernière sauvegarde").probe(|_| {
        let st = load_status();
        if st.last_success == 0 {
            return if st.time > 0 {
                ItemState::value("Aucune réussie").with_detail(st.message).with_health(Health::Error)
            } else {
                ItemState::value("Jamais")
            };
        }
        let age = now().saturating_sub(st.last_success);
        let mut s = ItemState::value(ago(st.last_success));
        if !st.ok {
            s = s.with_detail(format!("Dernière tentative en échec : {}", st.message)).with_health(Health::Error);
        } else if age > 7 * 86400 {
            s = s.with_detail("Plus d'une semaine : branchez le disque de sauvegarde").with_health(Health::Warning);
        } else {
            s = s.with_health(Health::Good);
        }
        s
    });

    s.action("backup_now", "Sauvegarder maintenant", "", "Sauvegarder")
        .keywords(&["sauvegarder", "copie"])
        .probe(|_| {
            let c = load();
            if c.disk_uuid.is_none() && c.folder.is_none() {
                return ItemState::unavailable("Choisissez d'abord le disque de sauvegarde.");
            }
            match destination(&c) {
                Some(d) => ItemState::default().with_detail(format!("Sur {}", d.label)),
                None => ItemState::unavailable("Le disque de sauvegarde n'est pas branché."),
            }
        })
        .apply(|cx, _| {
            let c = load();
            let res = run_backup(cx, &c);
            let mut st = load_status();
            st.time = now();
            match &res {
                Ok(m) => {
                    st.ok = true;
                    st.message = m.clone();
                    st.last_success = st.time;
                }
                Err(e) => {
                    st.ok = false;
                    st.message = e.to_string().lines().next().unwrap_or_default().to_string();
                }
            }
            save_status(&st);
            res
        });

    s.action("backup_scheduled", "Sauvegarde automatique", "Lancée par le minuteur", "Lancer")
        .hidden()
        .apply(|cx, _| {
            let c = load();
            let st = load_status();
            if now().saturating_sub(st.last_success) < AUTO_INTERVAL {
                return Ok("Sauvegarde récente : rien à faire.".into());
            }
            if destination(&c).is_none() {
                return Ok("Disque de sauvegarde absent : sauvegarde reportée.".into());
            }
            let res = run_backup(cx, &c);
            let mut st = load_status();
            st.time = now();
            let user = c.user.clone().unwrap_or_default();
            match &res {
                Ok(m) => {
                    st.ok = true;
                    st.message = m.clone();
                    st.last_success = st.time;
                    notify_user(&user, "Sauvegarde terminée", m);
                }
                Err(e) => {
                    st.ok = false;
                    st.message = e.to_string().lines().next().unwrap_or_default().to_string();
                    notify_user(&user, "Sauvegarde impossible", &st.message);
                }
            }
            save_status(&st);
            res
        });

    let mut s = m.section(
        "restore",
        "Retrouver des fichiers",
        "Ouvrez une sauvegarde pour y reprendre un fichier, comme dans n'importe quel dossier.",
    );
    s.list("snapshots", "Sauvegardes sur le disque", "Aucune sauvegarde sur ce disque")
        .probe(|_| {
            let c = load();
            let (Some(user), Some(dest)) = (c.user.clone(), destination(&c)) else {
                return ItemState::unavailable("Branchez le disque de sauvegarde pour voir son contenu.");
            };
            let dir = backup_dir(&dest, &user);
            let mut rows: Vec<Row> = snapshots(&dir)
                .into_iter()
                .rev()
                .map(|s| {
                    let path = dir.join(&s).display().to_string();
                    Row::new(stamp_label(&s)).subtitle(path.clone()).action(RowAction {
                        item: "open_folder".into(),
                        label: "Ouvrir".into(),
                        value: json!(path),
                        destructive: false,
                        input: None,
                    })
                })
                .collect();
            let copy = dir.join("copie");
            if copy.is_dir() {
                rows.push(Row::new("Copie à jour").subtitle(copy.display().to_string()).action(RowAction {
                    item: "open_folder".into(),
                    label: "Ouvrir".into(),
                    value: json!(copy.display().to_string()),
                    destructive: false,
                    input: None,
                }));
            }
            let free = mounts().into_iter().find(|m| Some(&m.uuid) == c.disk_uuid.as_ref()).map(|m| format!("{} libres sur le disque", human_bytes(m.avail)));
            let st = ItemState::default().with_rows(rows);
            match free {
                Some(f) => st.with_detail(f),
                None => st,
            }
        });

    s.action("open_folder", "Ouvrir une sauvegarde", "Chemin du dossier", "Ouvrir")
        .user()
        .hidden()
        .apply(|_, v| {
            let p = v.as_str().unwrap_or_default();
            if !p.contains(ROOT_DIR) || !Path::new(p).is_dir() {
                bail!("Dossier de sauvegarde introuvable (disque débranché ?).");
            }
            cmd::check("xdg-open", &[p])?;
            Ok("Sauvegarde ouverte dans le gestionnaire de fichiers.".into())
        });

    s.action(
        "restore_all",
        "Tout remettre en place",
        "Recopie la dernière sauvegarde dans votre dossier personnel : fichiers effacés ou abîmés rétablis, fichiers plus récents conservés",
        "Restaurer",
    )
    .advanced()
    .confirm("Les fichiers manquants seront recopiés depuis la dernière sauvegarde. Les fichiers modifiés depuis la sauvegarde ne seront pas écrasés.")
    .probe(|_| {
        let c = load();
        let (Some(user), Some(dest)) = (c.user.clone(), destination(&c)) else {
            return ItemState::unavailable("Branchez le disque de sauvegarde.");
        };
        let dir = backup_dir(&dest, &user);
        match snapshots(&dir).last() {
            Some(s) => ItemState::default().with_detail(format!("Sauvegarde du {}", stamp_label(s))),
            None if dir.join("copie").is_dir() => ItemState::default().with_detail("Copie à jour"),
            None => ItemState::unavailable("Aucune sauvegarde sur ce disque."),
        }
    })
    .apply(|cx, _| {
        let c = load();
        let user = c.user.clone().ok_or_else(|| anyhow!("Aucun utilisateur associé à la sauvegarde."))?;
        let dest = destination(&c).ok_or_else(|| anyhow!("Le disque de sauvegarde n'est pas branché."))?;
        let dir = backup_dir(&dest, &user);
        let src = match snapshots(&dir).last() {
            Some(s) => dir.join(s),
            None => dir.join("copie"),
        };
        let home = user_home(&user)?;
        let mut args: Vec<String> = vec!["-aH".into(), "--update".into(), "--info=progress2".into(), "--no-inc-recursive".into()];
        if !supports_links(&dest.fstype) {
            // Copie FAT/exFAT : rendre les fichiers à l'utilisateur
            args = vec!["-rt".into(), "--update".into(), "--info=progress2".into(), format!("--chown={user}:{user}")];
        }
        args.push(format!("{}/", src.display()));
        args.push(format!("{}/", home.display()));
        rsync(cx, &args)?;
        cx.record(Change::Other { description: format!("Fichiers restaurés depuis {}", src.display()) });
        Ok("Fichiers remis en place.".into())
    });

    let mut s = m.advanced_section("options", "Options", "");
    s.action("choose_folder", "Autre destination", "Un dossier quelconque, par exemple un partage réseau monté", "Choisir…")
        .input(InputKind::Folder, "Dossier de sauvegarde")
        .apply(|cx, v| {
            let f = v.as_str().unwrap_or_default();
            if !Path::new(f).is_dir() {
                bail!("Dossier introuvable : {f}");
            }
            let user = cx.require_caller()?.name.clone();
            let mut c = load();
            c.folder = Some(f.to_string());
            c.disk_uuid = None;
            c.user = Some(user);
            save(cx, &c)?;
            Ok(format!("Les sauvegardes iront dans {f}."))
        });
    s.number("keep", "Sauvegardes conservées", "Les plus anciennes sont supprimées au-delà", 3.0, 60.0, 1.0, "")
        .probe(|_| ItemState::value(load().keep as f64))
        .apply(|cx, v| {
            let mut c = load();
            c.keep = v.as_f64().unwrap_or(14.0).round() as usize;
            save(cx, &c)?;
            Ok(format!("{} sauvegardes seront conservées.", c.keep))
        });
    s.toggle("skip_cache", "Ignorer les fichiers temporaires", "Caches, corbeille, fichiers de compilation : plus rapide et plus léger")
        .probe(|_| ItemState::value(load().skip_cache))
        .apply(|cx, v| {
            let mut c = load();
            c.skip_cache = v.as_bool() == Some(true);
            save(cx, &c)?;
            Ok("Réglage enregistré.".into())
        });

    m.run();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lsblk_keeps_only_data_disks() {
        let json = r#"{"blockdevices":[
          {"name":"nvme0n1","model":"Samsung","rm":false,"hotplug":false,"children":[
            {"name":"nvme0n1p1","uuid":"AAAA","mountpoint":"/boot/efi","fstype":"vfat","size":1000,"fsavail":10},
            {"name":"nvme0n1p2","uuid":"BBBB","mountpoint":"/","fstype":"ext4","size":1000,"fsavail":10}]},
          {"name":"sda","model":"SanDisk Ultra","rm":true,"hotplug":true,"children":[
            {"name":"sda1","uuid":"CCCC","label":"","mountpoint":"/run/media/marie/CLE","fstype":"exfat","size":64000,"fsavail":32000}]},
          {"name":"zram0","uuid":"DDDD","mountpoint":"[SWAP]","fstype":"swap"}]}"#;
        let m = parse_lsblk(json);
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].label, "SanDisk Ultra");
        assert!(m[0].removable);
        assert!(!supports_links(&m[0].fstype));
        assert!(supports_links("ext4"));
    }

    #[test]
    fn stamps() {
        assert!(is_stamp("2026-12-08_210305"));
        assert!(!is_stamp("2026-12-08_210305.en-cours"));
        assert!(!is_stamp("copie"));
        assert_eq!(stamp_label("2026-12-08_210305"), "08/12/2026 à 21 h 03");
        let d = tempfile::tempdir().unwrap();
        for n in ["2026-12-09_080000", "2026-12-08_210305", "copie", "2026-12-10_080000.en-cours"] {
            std::fs::create_dir(d.path().join(n)).unwrap();
        }
        assert_eq!(snapshots(d.path()), ["2026-12-08_210305", "2026-12-09_080000"]);
    }
}

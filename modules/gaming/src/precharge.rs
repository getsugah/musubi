//! Préchargement des jeux en mémoire (vmtouch) : au lancement d'un jeu coché, ses fichiers
//! sont lus d'avance dans le cache de Linux. Rien n'est copié : le jeu écrit sur le disque.

use musubi_sdk::prelude::*;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

const GIB: u64 = 1024 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct Game {
    pub appid: String,
    pub name: String,
    pub size: u64,
    pub dir: PathBuf,
    pub shaders: PathBuf,
}

/// Valeur d'une clé dans un fichier VDF/ACF de Steam (« "clé"  "valeur" »).
pub fn vdf_values(text: &str, key: &str) -> Vec<String> {
    let q = format!("\"{key}\"");
    text.lines()
        .filter_map(|l| {
            let rest = l.trim().strip_prefix(&q)?;
            let v = rest.trim();
            v.strip_prefix('"')?.strip_suffix('"').map(|s| s.replace("\\\\", "\\"))
        })
        .collect()
}

/// Outils de Steam installés comme des jeux, à ne pas proposer.
fn is_tool(name: &str) -> bool {
    ["Proton", "Steam Linux Runtime", "Steamworks Common", "SteamVR"].iter().any(|p| name.starts_with(p))
}

pub fn parse_manifest(text: &str, steamapps: &Path) -> Option<Game> {
    let one = |k: &str| vdf_values(text, k).into_iter().next();
    let appid = one("appid")?;
    let name = one("name")?;
    if is_tool(&name) || !appid.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let installdir = one("installdir")?;
    if installdir.contains('/') || installdir.contains("..") {
        return None;
    }
    Some(Game {
        size: one("SizeOnDisk").and_then(|s| s.parse().ok()).unwrap_or(0),
        dir: steamapps.join("common").join(&installdir),
        shaders: steamapps.join("shadercache").join(&appid),
        appid,
        name,
    })
}

/// Dossiers steamapps de toutes les bibliothèques (Steam en paquet ou en Flatpak).
pub fn libraries() -> Vec<PathBuf> {
    let home = musubi_sdk::core::paths::home_dir();
    let roots = [home.join(".local/share/Steam"), home.join(".steam/root"), home.join(".var/app/com.valvesoftware.Steam/data/Steam"), home.join(".var/app/com.valvesoftware.Steam/.local/share/Steam")];
    let mut out: Vec<PathBuf> = Vec::new();
    let mut add = |p: PathBuf| {
        let p = std::fs::canonicalize(&p).unwrap_or(p);
        if p.is_dir() && !out.contains(&p) {
            out.push(p);
        }
    };
    for r in roots.iter().filter(|r| r.is_dir()) {
        add(r.join("steamapps"));
        for lib in vdf_values(&files::read(r.join("steamapps/libraryfolders.vdf")).unwrap_or_default(), "path") {
            add(PathBuf::from(lib).join("steamapps"));
        }
    }
    out
}

pub fn games() -> Vec<Game> {
    let mut out: Vec<Game> = Vec::new();
    for lib in libraries() {
        let Ok(rd) = std::fs::read_dir(&lib) else { continue };
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if n.starts_with("appmanifest_")
                && n.ends_with(".acf")
                && let Some(g) = files::read(e.path()).and_then(|t| parse_manifest(&t, &lib))
                && !out.iter().any(|o| o.appid == g.appid)
            {
                out.push(g);
            }
        }
    }
    out.sort_by_key(|g| g.name.to_lowercase());
    out
}

pub fn conf_path() -> PathBuf {
    musubi_sdk::core::paths::home_dir().join(".config/musubi/prechargement.conf")
}

pub fn chosen() -> Vec<String> {
    files::read(conf_path()).unwrap_or_default().lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty() && !l.starts_with('#')).collect()
}

pub fn set_chosen(appid: &str, on: bool) -> Result<()> {
    let mut list = chosen();
    list.retain(|a| a != appid);
    if on {
        list.push(appid.to_string());
    }
    let p = conf_path();
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(&p, format!("# Jeux préchargés en mémoire à leur lancement (Musubi)\n{}\n", list.join("\n")))?;
    Ok(())
}

pub fn total_ram() -> u64 {
    meminfo("MemTotal")
}

fn meminfo(key: &str) -> u64 {
    files::read("/proc/meminfo")
        .and_then(|t| t.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix(':')?.split_whitespace().next()?.parse::<u64>().ok()))
        .unwrap_or(0)
        * 1024
}

/// Ce qui sera préchargé : tout le jeu s'il tient largement en mémoire, sinon ses shaders.
pub fn plan(g: &Game, ram: u64) -> (bool, &'static str) {
    if g.size > 0 && g.size <= ram / 2 {
        (true, "le jeu et ses shaders")
    } else {
        (false, "ses shaders seulement (jeu trop gros pour la mémoire)")
    }
}

/// Jeux lancés en ce moment : identifiants trouvés dans « reaper SteamLaunch AppId=… ».
pub fn running_appids() -> Vec<String> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir("/proc") else { return out };
    for e in rd.flatten() {
        if !e.file_name().to_string_lossy().chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let Ok(raw) = std::fs::read(e.path().join("cmdline")) else { continue };
        if let Some(id) = appid_from_cmdline(&raw)
            && !out.contains(&id)
        {
            out.push(id);
        }
    }
    out
}

pub fn appid_from_cmdline(raw: &[u8]) -> Option<String> {
    let args: Vec<String> = raw.split(|b| *b == 0).map(|a| String::from_utf8_lossy(a).into_owned()).collect();
    if !args.iter().any(|a| a == "SteamLaunch") {
        return None;
    }
    args.iter().find_map(|a| a.strip_prefix("AppId=").filter(|v| !v.is_empty() && v.chars().all(|c| c.is_ascii_digit())).map(str::to_string))
}

fn notify(text: &str) {
    if cmd::exists("notify-send") {
        let _ = cmd::run("notify-send", &["-a", "Musubi", "-i", "input-gaming", "Préchargement en mémoire", text]);
    }
}

/// Boucle du service utilisateur : surveille le lancement des jeux cochés.
pub fn watch() {
    let mut running: HashMap<String, Option<std::process::Child>> = HashMap::new();
    loop {
        let now = running_appids();
        // Jeux terminés : on arrête un préchargement encore en cours
        running.retain(|id, child| {
            let alive = now.contains(id);
            if !alive && let Some(c) = child.as_mut() {
                let _ = c.kill();
                let _ = c.wait();
            }
            alive
        });
        let wanted = chosen();
        for id in now {
            if running.contains_key(&id) {
                continue;
            }
            let child = if wanted.contains(&id) { start(&id) } else { None };
            running.insert(id, child);
        }
        for c in running.values_mut().flatten() {
            let _ = c.try_wait();
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}

fn start(appid: &str) -> Option<std::process::Child> {
    let g = games().into_iter().find(|g| g.appid == appid)?;
    let (whole, what) = plan(&g, total_ram());
    let mut paths: Vec<String> = Vec::new();
    if whole && g.size < meminfo("MemAvailable").saturating_sub(4 * GIB) {
        paths.push(g.dir.to_string_lossy().into_owned());
    }
    if g.shaders.is_dir() {
        paths.push(g.shaders.to_string_lossy().into_owned());
    }
    if paths.is_empty() {
        eprintln!("{} : rien à précharger (mémoire libre insuffisante)", g.name);
        return None;
    }
    eprintln!("{} : préchargement ({what})", g.name);
    notify(&format!("{} : lecture de {} en mémoire", g.name, if paths.len() == 2 || whole { "ses fichiers" } else { "ses shaders" }));
    let mut c = std::process::Command::new("ionice");
    c.args(["-c2", "-n7", "vmtouch", "-t", "-q"]).args(&paths);
    c.spawn().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ACF: &str = "\"AppState\"\n{\n\t\"appid\"\t\t\"1465360\"\n\t\"Universe\"\t\t\"1\"\n\t\"name\"\t\t\"SnowRunner\"\n\t\"installdir\"\t\t\"SnowRunner\"\n\t\"SizeOnDisk\"\t\t\"75879629748\"\n}\n";

    #[test]
    fn reads_manifests_and_libraries() {
        let g = parse_manifest(ACF, Path::new("/home/x/Steam/steamapps")).unwrap();
        assert_eq!((g.appid.as_str(), g.name.as_str(), g.size), ("1465360", "SnowRunner", 75879629748));
        assert_eq!(g.dir, Path::new("/home/x/Steam/steamapps/common/SnowRunner"));
        assert_eq!(g.shaders, Path::new("/home/x/Steam/steamapps/shadercache/1465360"));
        let proton = ACF.replace("SnowRunner\"\n\t\"installdir", "Proton 9.0\"\n\t\"installdir");
        assert!(parse_manifest(&proton, Path::new("/s")).is_none(), "outil Steam ignoré");
        let lf = "\"libraryfolders\"\n{\n\t\"0\"\n\t{\n\t\t\"path\"\t\t\"/home/x/.local/share/Steam\"\n\t}\n\t\"1\"\n\t{\n\t\t\"path\"\t\t\"/home/x/Steam\"\n\t}\n}\n";
        assert_eq!(vdf_values(lf, "path"), vec!["/home/x/.local/share/Steam", "/home/x/Steam"]);
    }

    #[test]
    fn plan_depends_on_memory() {
        let g = parse_manifest(ACF, Path::new("/s")).unwrap();
        assert!(!plan(&g, 32 * GIB).0, "75 Go : shaders seulement avec 32 Go");
        assert!(plan(&g, 192 * GIB).0);
    }

    #[test]
    fn finds_launched_game() {
        let raw = b"/home/x/.local/share/Steam/ubuntu12_32/reaper\0SteamLaunch\0AppId=1465360\0--\0/path/proton\0waitforexitandrun\0";
        assert_eq!(appid_from_cmdline(raw).as_deref(), Some("1465360"));
        assert_eq!(appid_from_cmdline(b"bash\0-c\0AppId=12\0"), None);
    }
}

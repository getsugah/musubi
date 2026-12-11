//! Pilotes de manettes absents des distributions, compilés avec DKMS :
//! xpadneo (manettes Xbox en Bluetooth) et xone (adaptateur sans fil Xbox).
//!
//! Chaque pilote est figé sur une version publiée : l'étiquette est clonée,
//! puis l'empreinte du commit est vérifiée avant toute compilation.

use musubi_sdk::prelude::*;
use std::path::{Path, PathBuf};

pub struct Driver {
    pub id: &'static str,
    pub repo: &'static str,
    pub tag: &'static str,
    pub commit: &'static str,
    /// Nom du module DKMS.
    pub dkms: &'static str,
}

pub const XPADNEO: Driver = Driver {
    id: "xpadneo",
    repo: "https://github.com/atar-axis/xpadneo.git",
    tag: "v0.10.5",
    commit: "e8f103a77f777c2c54536dd947969cf228699c13",
    dkms: "hid-xpadneo",
};

pub const XONE: Driver = Driver {
    id: "xone",
    repo: "https://github.com/dlundqvist/xone.git",
    tag: "v0.5.8",
    commit: "f2aa9fe01103d7600553b505b298ff0bd47ff280",
    dkms: "xone",
};

const SRC_ROOT: &str = "/var/lib/musubi/sobi";
const XONE_BLACKLIST: &str = "/etc/modprobe.d/xone-blacklist.conf";

/// Micrologiciels de l'adaptateur Xbox (catalogue Windows Update), comme le script de xone.
const XONE_FIRMWARE: &[(&str, &str, &str, &str)] = &[
    (
        "02e6",
        "https://catalog.s.download.windowsupdate.com/d/msdownload/update/driver/drvs/2017/03/2ea9591b-f751-442c-80ce-8f4692cdc67b_6b555a3a288153cf04aec6e03cba360afe2fce34.cab",
        "FW_ACC_00U.bin",
        "080ce4091e53a4ef3e5fe29939f51fd91f46d6a88be6d67eb6e99a5723b3a223",
    ),
    (
        "02fe",
        "https://catalog.s.download.windowsupdate.com/c/msdownload/update/driver/drvs/2017/07/1cd6a87c-623f-4407-a52d-c31be49e925c_e19f60808bdcbfbd3c3df6be3e71ffc52e43261e.cab",
        "FW_ACC_00U.bin",
        "48084d9fa53b9bb04358f3bb127b7495dc8f7bb0b3ca1437bd24ef2b6eabdf66",
    ),
    (
        "02f9",
        "https://catalog.s.download.windowsupdate.com/c/msdownload/update/driver/drvs/2017/06/1dbd7cb4-53bc-4857-a5b0-5955c8acaf71_9081931e7d664429a93ffda0db41b7545b7ac257.cab",
        "FW_ACC_CL.bin",
        "0023a7bae02974834500c665a281e25b1ba52c9226c84989f9084fa5ce591d9b",
    ),
    (
        "091e",
        "https://catalog.s.download.windowsupdate.com/d/msdownload/update/driver/drvs/2017/08/aeff215c-3bc4-4d36-a3ea-e14bfa8fa9d2_e58550c4f74a27e51e5cb6868b10ff633fa77164.cab",
        "FW_ACC_BR.bin",
        "e2710daf81e7b36d35985348f68a81d18bc537a2b0c508ffdfde6ac3eae1bad7",
    ),
];

impl Driver {
    fn src(&self) -> PathBuf {
        Path::new(SRC_ROOT).join(self.id)
    }
    fn version(&self) -> &str {
        self.tag.trim_start_matches('v')
    }
}

/// `dkms status` : le module est-il installé pour le noyau courant ?
pub fn dkms_installed(text: &str, module: &str) -> bool {
    text.lines().any(|l| {
        let l = l.trim();
        (l.starts_with(&format!("{module}/")) || l.starts_with(&format!("{module},"))) && l.ends_with("installed")
    })
}

pub fn installed(d: &Driver) -> bool {
    cmd::capture("dkms", &["status", d.dkms]).is_some_and(|t| dkms_installed(&t, d.dkms))
}

/// Secure Boot activé : un module compilé localement ne se chargera pas sans signature.
pub fn secure_boot() -> bool {
    let Ok(rd) = std::fs::read_dir("/sys/firmware/efi/efivars") else { return false };
    rd.flatten()
        .find(|e| e.file_name().to_string_lossy().starts_with("SecureBoot-"))
        .and_then(|e| std::fs::read(e.path()).ok())
        .is_some_and(|b| b.last() == Some(&1))
}

pub fn probe(d: &Driver) -> ItemState {
    if installed(d) {
        return ItemState::value(true).with_health(Health::Good).with_detail(format!("Version {}", d.version()));
    }
    if secure_boot() {
        return ItemState::unavailable(
            "Secure Boot est activé : un pilote compilé sur cet ordinateur doit être signé pour se charger. Musubi ne le fait pas encore.",
        );
    }
    let module = d.dkms.replace('-', "_");
    if cmd::ok("modinfo", &["-n", &module]) {
        return ItemState::value(true).locked("Déjà installé par un autre moyen").with_health(Health::Good);
    }
    ItemState::value(false)
}

fn build_packages(cx: &Ctx, extra: &[(&str, &str)]) -> Packages {
    let release = files::read("/proc/sys/kernel/osrelease").unwrap_or_default().trim().to_string();
    let mut names = vec!["dkms".to_string(), "git".to_string()];
    match cx.family() {
        Family::Debian => names.push(format!("linux-headers-{release}")),
        Family::Fedora => names.push(format!("kernel-devel-{release}")),
        _ => {}
    }
    for (deb, rpm) in extra {
        names.push(if cx.family() == Family::Fedora { rpm } else { deb }.to_string());
    }
    Packages::exact(names)
}

/// Clone l'étiquette et vérifie le commit.
fn fetch(cx: &mut Ctx, d: &Driver) -> Result<PathBuf> {
    let dir = d.src();
    if dir.exists() {
        std::fs::remove_dir_all(&dir)?;
    }
    std::fs::create_dir_all(SRC_ROOT)?;
    cx.progress(format!("Téléchargement de {} {}…", d.id, d.tag));
    let path = dir.to_string_lossy().to_string();
    cmd::check("git", &["-c", "advice.detachedHead=false", "clone", "--quiet", "--depth", "1", "--branch", d.tag, d.repo, &path])
        .map_err(|e| e.context("Téléchargement impossible : vérifiez la connexion à Internet."))?;
    let head = cmd::capture("git", &["-C", &path, "rev-parse", "HEAD"]).unwrap_or_default();
    if head.trim() != d.commit {
        let _ = std::fs::remove_dir_all(&dir);
        bail!("Le code téléchargé de {} ne correspond pas à la version vérifiée : installation annulée par sécurité.", d.id);
    }
    Ok(dir)
}

fn stream_progress(cx: &mut Ctx, prog: &str, args: &[&str]) -> Result<()> {
    cmd::stream(prog, args, &[], |l| {
        let l = l.trim().trim_start_matches("* ");
        if !l.is_empty() && l.len() < 120 {
            cx.progress(l.to_string());
        }
    })
}

pub fn install_xpadneo(cx: &mut Ctx) -> Result<String> {
    let d = &XPADNEO;
    pkg::install(cx, &build_packages(cx, &[]))?;
    let dir = fetch(cx, d)?;
    cx.progress("Compilation du pilote (une à deux minutes)…");
    let script = dir.join("install.sh").to_string_lossy().to_string();
    stream_progress(cx, "bash", &[&script])?;
    if !installed(d) {
        bail!("Le pilote xpadneo n'a pas pu être compilé pour ce noyau.");
    }
    cx.record(Change::Other { description: format!("Pilote xpadneo {} installé (DKMS)", d.version()) });
    Ok("Pilote xpadneo installé. Reconnectez la manette Xbox en Bluetooth.".into())
}

pub fn remove_xpadneo(cx: &mut Ctx) -> Result<String> {
    let d = &XPADNEO;
    let dir = if d.src().join("uninstall.sh").exists() { d.src() } else { fetch(cx, d)? };
    cx.progress("Suppression du pilote xpadneo…");
    let script = dir.join("uninstall.sh").to_string_lossy().to_string();
    stream_progress(cx, "bash", &[&script])?;
    let _ = std::fs::remove_dir_all(&dir);
    cx.record(Change::Other { description: "Pilote xpadneo supprimé".into() });
    Ok("Pilote xpadneo supprimé : le pilote du noyau reprend la main.".into())
}

/// Remplace `#VERSION#` dans dkms.conf et les sources C, comme le script de xone.
pub fn stamp_version(dir: &Path, version: &str) -> Result<()> {
    for e in std::fs::read_dir(dir)?.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().to_string();
        if name == ".git" {
            continue;
        }
        if p.is_dir() {
            stamp_version(&p, version)?;
        } else if name == "dkms.conf" || name.ends_with(".c") {
            let s = std::fs::read_to_string(&p)?;
            if s.contains("#VERSION#") {
                std::fs::write(&p, s.replace("#VERSION#", version))?;
            }
        }
    }
    Ok(())
}

fn sha256(path: &Path) -> Option<String> {
    let out = cmd::capture("sha256sum", &[&path.to_string_lossy()])?;
    out.split_whitespace().next().map(str::to_string)
}

fn xone_firmware(cx: &mut Ctx) -> Result<()> {
    let tmp = Path::new(SRC_ROOT).join("firmware");
    std::fs::create_dir_all(&tmp)?;
    for (pid, url, file, hash) in XONE_FIRMWARE {
        let dest = PathBuf::from(format!("/lib/firmware/xone_dongle_{pid}.bin"));
        if dest.exists() {
            continue;
        }
        cx.progress(format!("Micrologiciel de l'adaptateur ({pid})…"));
        let cab = tmp.join("driver.cab");
        cmd::check("curl", &["-sSfL", "-o", &cab.to_string_lossy(), url])
            .map_err(|e| e.context("Téléchargement du micrologiciel impossible."))?;
        cmd::check("bsdtar", &["-xf", &cab.to_string_lossy(), "-C", &tmp.to_string_lossy(), file])?;
        let got = tmp.join(file);
        if sha256(&got).as_deref() != Some(*hash) {
            bail!("Le micrologiciel téléchargé ne correspond pas à l'empreinte attendue : installation annulée.");
        }
        std::fs::copy(&got, &dest)?;
        let _ = std::fs::remove_file(&got);
        let _ = std::fs::remove_file(&cab);
    }
    let _ = std::fs::remove_dir_all(&tmp);
    Ok(())
}

pub fn install_xone(cx: &mut Ctx) -> Result<String> {
    let d = &XONE;
    pkg::install(cx, &build_packages(cx, &[("curl", "curl"), ("libarchive-tools", "bsdtar")]))?;
    let dir = fetch(cx, d)?;
    let version = d.version();
    let usr_src = PathBuf::from(format!("/usr/src/xone-{version}"));
    if usr_src.exists() {
        let _ = cmd::run("dkms", &["remove", "-m", "xone", "-v", version, "--all"]);
        std::fs::remove_dir_all(&usr_src)?;
    }
    cmd::check("cp", &["-a", &dir.to_string_lossy(), &usr_src.to_string_lossy()])?;
    let _ = std::fs::remove_dir_all(usr_src.join(".git"));
    stamp_version(&usr_src, version)?;
    if files::read("/proc/version").is_some_and(|v| v.contains("clang")) {
        let conf = usr_src.join("dkms.conf");
        let mut s = std::fs::read_to_string(&conf)?;
        s.push_str("MAKE[0]=\"make V=1 LLVM=1 -C ${kernel_source_dir} M=${dkms_tree}/${PACKAGE_NAME}/${PACKAGE_VERSION}/build\"\n");
        std::fs::write(&conf, s)?;
    }
    cx.progress("Compilation du pilote (une à deux minutes)…");
    stream_progress(cx, "dkms", &["install", "-m", "xone", "-v", version, "--force"])?;
    if !installed(d) {
        bail!("Le pilote xone n'a pas pu être compilé pour ce noyau.");
    }
    files::write(cx, XONE_BLACKLIST, "blacklist xpad\nblacklist mt76x2u\n", 0o644)?;
    xone_firmware(cx)?;
    let _ = std::fs::remove_dir_all(&dir);
    cx.record(Change::Other { description: format!("Pilote xone {version} et micrologiciel de l'adaptateur installés (DKMS)") });
    Ok("Pilote xone installé. Débranchez puis rebranchez l'adaptateur Xbox (un redémarrage peut être nécessaire).".into())
}

pub fn remove_xone(cx: &mut Ctx) -> Result<String> {
    let version = XONE.version();
    cx.progress("Suppression du pilote xone…");
    let loaded: Vec<String> = files::read("/proc/modules")
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split_whitespace().next())
        .filter(|m| m.starts_with("xone_"))
        .map(str::to_string)
        .collect();
    if !loaded.is_empty() {
        let mut a = vec!["-r", "-a"];
        a.extend(loaded.iter().map(String::as_str));
        let _ = cmd::run("modprobe", &a);
    }
    let _ = cmd::run("dkms", &["remove", "-m", "xone", "-v", version, "--all"]);
    let usr_src = PathBuf::from(format!("/usr/src/xone-{version}"));
    if usr_src.exists() {
        std::fs::remove_dir_all(&usr_src)?;
    }
    if Path::new(XONE_BLACKLIST).exists() {
        files::remove(cx, XONE_BLACKLIST)?;
    }
    for (pid, ..) in XONE_FIRMWARE {
        let _ = std::fs::remove_file(format!("/lib/firmware/xone_dongle_{pid}.bin"));
    }
    cx.record(Change::Other { description: "Pilote xone supprimé".into() });
    Ok("Pilote xone supprimé.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dkms_status_formats() {
        // dkms 3.x et 2.x
        assert!(dkms_installed("hid-xpadneo/v0.10.5, 6.12.48+deb13-amd64, x86_64: installed\n", "hid-xpadneo"));
        assert!(dkms_installed("xone, 0.5.8, 6.8.0, x86_64: installed", "xone"));
        assert!(!dkms_installed("hid-xpadneo/v0.10.5: added\n", "hid-xpadneo"));
        assert!(!dkms_installed("xone-extra/1.0, 6.12, x86_64: installed", "xone"));
    }

    #[test]
    fn pinned_versions() {
        for d in [&XPADNEO, &XONE] {
            assert_eq!(d.commit.len(), 40);
            assert!(d.repo.starts_with("https://github.com/"));
        }
        assert_eq!(XONE.version(), "0.5.8");
        assert_eq!(XONE_FIRMWARE.len(), 4);
    }

    #[test]
    fn stamps_version_except_git() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("dkms.conf"), "PACKAGE_VERSION=\"#VERSION#\"\n").unwrap();
        std::fs::create_dir_all(d.path().join("driver")).unwrap();
        std::fs::write(d.path().join("driver/x.c"), "MODULE_VERSION(\"#VERSION#\");").unwrap();
        std::fs::create_dir_all(d.path().join(".git")).unwrap();
        std::fs::write(d.path().join(".git/x.c"), "#VERSION#").unwrap();
        stamp_version(d.path(), "0.5.8").unwrap();
        assert_eq!(std::fs::read_to_string(d.path().join("dkms.conf")).unwrap(), "PACKAGE_VERSION=\"0.5.8\"\n");
        assert!(std::fs::read_to_string(d.path().join("driver/x.c")).unwrap().contains("0.5.8"));
        assert_eq!(std::fs::read_to_string(d.path().join(".git/x.c")).unwrap(), "#VERSION#");
    }
}

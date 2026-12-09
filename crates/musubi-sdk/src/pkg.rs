//! Paquets : noms par famille de distribution, vérification et installation.

use crate::cmd;
use crate::module::Ctx;
use anyhow::{Result, bail};
use musubi_core::protocol::Change;
use musubi_core::system::{Family, PackageManager};
use std::collections::HashMap;
use std::time::{Duration, SystemTime};

/// Noms de paquets selon la famille de distribution.
#[derive(Debug, Clone, Default)]
pub struct Packages {
    default: Vec<String>,
    per_family: HashMap<Family, Vec<String>>,
}

fn owned(p: &[&str]) -> Vec<String> {
    p.iter().map(|s| s.to_string()).collect()
}

impl Packages {
    /// Mêmes noms partout, sauf exceptions déclarées ensuite.
    pub fn new(all: &[&str]) -> Self {
        Packages { default: owned(all), per_family: HashMap::new() }
    }
    /// Liste déjà résolue pour la distribution courante.
    pub fn exact(names: Vec<String>) -> Self {
        Packages { default: names, per_family: HashMap::new() }
    }
    pub fn debian(mut self, p: &[&str]) -> Self {
        self.per_family.insert(Family::Debian, owned(p));
        self
    }
    pub fn fedora(mut self, p: &[&str]) -> Self {
        self.per_family.insert(Family::Fedora, owned(p));
        self
    }
    pub fn suse(mut self, p: &[&str]) -> Self {
        self.per_family.insert(Family::Suse, owned(p));
        self
    }
    pub fn arch(mut self, p: &[&str]) -> Self {
        self.per_family.insert(Family::Arch, owned(p));
        self
    }
    pub fn resolve(&self, family: Family) -> Vec<String> {
        self.per_family.get(&family).unwrap_or(&self.default).clone()
    }
}

/// Le paquet est-il installé ?
pub fn is_installed(pm: PackageManager, name: &str) -> bool {
    match pm {
        PackageManager::Apt => cmd::capture("dpkg-query", &["-W", "-f=${db:Status-Status}", name])
            .is_some_and(|s| s.trim() == "installed"),
        PackageManager::Dnf | PackageManager::Zypper | PackageManager::RpmOstree => {
            cmd::ok("rpm", &["-q", "--quiet", "--whatprovides", name])
        }
        PackageManager::Pacman => cmd::ok("pacman", &["-Qq", name]),
        PackageManager::Unknown => false,
    }
}

pub fn missing(pm: PackageManager, names: &[String]) -> Vec<String> {
    names.iter().filter(|n| !is_installed(pm, n)).cloned().collect()
}

pub fn all_installed(cx: &Ctx, p: &Packages) -> bool {
    missing(cx.package_manager(), &p.resolve(cx.family())).is_empty()
}

fn apt_lists_stale() -> bool {
    let newest = ["/var/cache/apt/pkgcache.bin", "/var/lib/apt/lists"]
        .iter()
        .filter_map(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok())
        .max();
    match newest {
        Some(t) => SystemTime::now().duration_since(t).unwrap_or_default() > Duration::from_secs(24 * 3600),
        None => true,
    }
}

/// Installe les paquets manquants, avec suivi de l'avancement.
pub fn install(cx: &mut Ctx, p: &Packages) -> Result<Vec<String>> {
    let pm = cx.package_manager();
    let names = p.resolve(cx.family());
    let todo = missing(pm, &names);
    if todo.is_empty() {
        return Ok(todo);
    }
    let list = todo.join(", ");
    let args: Vec<&str> = todo.iter().map(String::as_str).collect();
    match pm {
        PackageManager::Apt => {
            if apt_lists_stale() {
                cx.progress("Mise à jour de la liste des paquets…");
                cmd::stream("apt-get", &["update", "-q"], &[], |_| {})?;
            }
            cx.progress(format!("Installation de {list}…"));
            let mut a = vec!["install", "-y", "-q", "-o", "APT::Status-Fd=1", "-o", "Dpkg::Options::=--force-confold"];
            a.extend(&args);
            let progress = |line: &str| {
                // dlstatus:pkg:pourcentage:message / pmstatus:pkg:pourcentage:message
                let mut f = line.splitn(4, ':');
                let (Some(kind), Some(_), Some(pct), Some(msg)) = (f.next(), f.next(), f.next(), f.next()) else {
                    return;
                };
                let Ok(pct) = pct.parse::<f64>() else { return };
                let (base, label) = match kind {
                    "dlstatus" => (0.0, "Téléchargement"),
                    "pmstatus" => (0.5, "Installation"),
                    _ => return,
                };
                cx.progress_fraction(format!("{label} : {}", apt_message_fr(msg.trim())), base + pct / 200.0);
            };
            cmd::stream("apt-get", &a, &[("DEBIAN_FRONTEND", "noninteractive")], progress)?;
        }
        PackageManager::Dnf => {
            cx.progress(format!("Installation de {list}…"));
            let mut a = vec!["install", "-y"];
            a.extend(&args);
            cmd::stream("dnf", &a, &[], |_| {})?;
        }
        PackageManager::Zypper => {
            cx.progress(format!("Installation de {list}…"));
            let mut a = vec!["--non-interactive", "install"];
            a.extend(&args);
            cmd::stream("zypper", &a, &[], |_| {})?;
        }
        PackageManager::Pacman => {
            cx.progress(format!("Installation de {list}…"));
            let mut a = vec!["-S", "--noconfirm", "--needed"];
            a.extend(&args);
            cmd::stream("pacman", &a, &[], |_| {})?;
        }
        PackageManager::RpmOstree => bail!(
            "Système immuable : installez {list} avec « rpm-ostree install {} » puis redémarrez.",
            todo.join(" ")
        ),
        PackageManager::Unknown => bail!("Gestionnaire de paquets non reconnu : installez {list} manuellement."),
    }
    let still = missing(pm, &todo);
    if !still.is_empty() {
        bail!("Installation incomplète : {} toujours absent(s).", still.join(", "));
    }
    cx.record(Change::PackagesInstalled { packages: todo.clone() });
    Ok(todo)
}

/// Traduit les messages d'état d'APT (émis en anglais avec la locale C).
pub fn apt_message_fr(msg: &str) -> String {
    let pkg = |rest: &str| rest.split(" (").next().unwrap_or(rest).trim().to_string();
    if let Some(r) = msg.strip_prefix("Retrieving file ") {
        return format!("fichier {}", r.replace(" of ", " sur "));
    }
    for (en, fr) in [
        ("Installing ", "installation de "),
        ("Preparing to configure ", "préparation de "),
        ("Configuring ", "configuration de "),
        ("Preparing ", "préparation de "),
        ("Unpacking ", "décompression de "),
        ("Removing ", "suppression de "),
    ] {
        if let Some(r) = msg.strip_prefix(en) {
            return format!("{fr}{}", pkg(r));
        }
    }
    if let Some(r) = msg.strip_prefix("Installed ") {
        return format!("{} installé", pkg(r));
    }
    msg.to_string()
}

/// Supprime des paquets (sans supprimer leurs dépendances automatiques).
pub fn remove(cx: &mut Ctx, p: &Packages) -> Result<()> {
    let pm = cx.package_manager();
    let present: Vec<String> = p.resolve(cx.family()).into_iter().filter(|n| is_installed(pm, n)).collect();
    if present.is_empty() {
        return Ok(());
    }
    cx.progress(format!("Suppression de {}…", present.join(", ")));
    let args: Vec<&str> = present.iter().map(String::as_str).collect();
    let (prog, mut a): (&str, Vec<&str>) = match pm {
        PackageManager::Apt => ("apt-get", vec!["remove", "-y", "-q"]),
        PackageManager::Dnf => ("dnf", vec!["remove", "-y", "--noautoremove"]),
        PackageManager::Zypper => ("zypper", vec!["--non-interactive", "remove"]),
        PackageManager::Pacman => ("pacman", vec!["-R", "--noconfirm"]),
        _ => bail!("Suppression de paquets non prise en charge sur ce système."),
    };
    a.extend(&args);
    cmd::stream(prog, &a, &[("DEBIAN_FRONTEND", "noninteractive")], |_| {})?;
    cx.record(Change::PackagesRemoved { packages: present });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_per_family() {
        let p = Packages::new(&["openssh-server"]).arch(&["openssh"]);
        assert_eq!(p.resolve(Family::Debian), ["openssh-server"]);
        assert_eq!(p.resolve(Family::Arch), ["openssh"]);
        assert_eq!(apt_message_fr("Retrieving file 5 of 12"), "fichier 5 sur 12");
        assert_eq!(apt_message_fr("Configuring ipp-usb (amd64)"), "configuration de ipp-usb");
        assert_eq!(apt_message_fr("Installed ipp-usb (amd64)"), "ipp-usb installé");
    }
}

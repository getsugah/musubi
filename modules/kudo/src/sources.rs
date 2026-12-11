//! Sources de logiciels : sections non libres de Debian, RPM Fusion pour Fedora.

use musubi_sdk::prelude::*;

pub const DEB822: &str = "/etc/apt/sources.list.d/debian.sources";
pub const LEGACY: &str = "/etc/apt/sources.list";

/// Composants Debian activés (deb822 et sources.list classique).
pub fn debian_components(deb822: &str, legacy: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for l in deb822.lines() {
        if let Some(c) = l.trim().strip_prefix("Components:") {
            out.extend(c.split_whitespace().map(str::to_string));
        }
    }
    for l in legacy.lines() {
        let t = l.trim();
        if t.starts_with("deb ") && t.contains("debian") {
            out.extend(t.split_whitespace().skip(3).map(str::to_string));
        }
    }
    out.sort();
    out.dedup();
    out
}

/// Ajoute des composants aux entrées Debian officielles (deb822).
pub fn add_deb822(text: &str, wanted: &[&str]) -> String {
    let mut out = String::new();
    let stanzas: Vec<&str> = text.split("\n\n").collect();
    for (i, st) in stanzas.iter().enumerate() {
        let is_debian = st.lines().any(|l| l.trim_start().starts_with("URIs:") && l.contains("debian"));
        let mut new = String::new();
        for l in st.lines() {
            if is_debian && let Some(c) = l.trim().strip_prefix("Components:") {
                let mut comps: Vec<&str> = c.split_whitespace().collect();
                for w in wanted {
                    if !comps.contains(w) {
                        comps.push(w);
                    }
                }
                new.push_str(&format!("Components: {}\n", comps.join(" ")));
            } else {
                new.push_str(l);
                new.push('\n');
            }
        }
        out.push_str(new.trim_end_matches('\n'));
        if i + 1 < stanzas.len() {
            out.push_str("\n\n");
        }
    }
    if text.ends_with('\n') && !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

/// Ajoute des composants aux lignes Debian officielles (sources.list classique).
pub fn add_legacy(text: &str, wanted: &[&str]) -> String {
    let mut out: Vec<String> = Vec::new();
    for l in text.lines() {
        let t = l.trim();
        if t.starts_with("deb") && !t.starts_with("#") && t.contains("debian") {
            let mut parts: Vec<&str> = t.split_whitespace().collect();
            for w in wanted {
                if parts.len() >= 3 && !parts[3..].contains(w) {
                    parts.push(w);
                }
            }
            out.push(parts.join(" "));
        } else {
            out.push(l.to_string());
        }
    }
    let mut s = out.join("\n");
    if text.ends_with('\n') {
        s.push('\n');
    }
    s
}

/// Active des composants Debian (sauvegardé, annulable) puis rafraîchit la liste des paquets.
pub fn enable_debian(cx: &mut Ctx, wanted: &[&str]) -> Result<()> {
    let deb822 = files::read(DEB822).unwrap_or_default();
    let legacy = files::read(LEGACY).unwrap_or_default();
    let have = debian_components(&deb822, &legacy);
    if wanted.iter().all(|w| have.iter().any(|h| h == w)) {
        return Ok(());
    }
    cx.progress("Activation des sections non libres de Debian…");
    if !deb822.is_empty() {
        files::write(cx, DEB822, &add_deb822(&deb822, wanted), 0o644)?;
    }
    if legacy.lines().any(|l| l.trim().starts_with("deb ")) {
        files::write(cx, LEGACY, &add_legacy(&legacy, wanted), 0o644)?;
    }
    cx.progress("Mise à jour de la liste des paquets…");
    cmd::check("apt-get", &["update", "-q"])?;
    Ok(())
}

pub fn rpmfusion_present() -> bool {
    std::path::Path::new("/etc/yum.repos.d/rpmfusion-nonfree.repo").exists()
}

/// Ajoute RPM Fusion (libre et non libre) à Fedora.
pub fn enable_rpmfusion(cx: &mut Ctx, version: &str) -> Result<()> {
    if rpmfusion_present() {
        return Ok(());
    }
    if version.is_empty() || !version.chars().all(|c| c.is_ascii_digit()) {
        bail!("Version de Fedora inconnue.");
    }
    cx.progress("Ajout du dépôt RPM Fusion…");
    let free = format!("https://mirrors.rpmfusion.org/free/fedora/rpmfusion-free-release-{version}.noarch.rpm");
    let nonfree = format!("https://mirrors.rpmfusion.org/nonfree/fedora/rpmfusion-nonfree-release-{version}.noarch.rpm");
    cmd::check("dnf", &["install", "-y", &free, &nonfree]).map_err(|e| e.context("Ajout de RPM Fusion impossible : vérifiez la connexion à Internet."))?;
    cx.record(Change::Other { description: "Dépôt RPM Fusion ajouté".into() });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEB: &str = "Types: deb deb-src\nURIs: https://deb.debian.org/debian\nSuites: trixie trixie-updates\nComponents: main non-free-firmware\nSigned-By: /usr/share/keyrings/debian-archive-keyring.gpg\n\nTypes: deb\nURIs: https://security.debian.org/debian-security\nSuites: trixie-security\nComponents: main non-free-firmware\nSigned-By: /usr/share/keyrings/debian-archive-keyring.gpg\n\nTypes: deb\nURIs: https://example.org/tiers\nSuites: stable\nComponents: main\n";

    #[test]
    fn deb822_components_added_to_debian_only() {
        assert_eq!(debian_components(DEB, ""), vec!["main", "non-free-firmware"]);
        let new = add_deb822(DEB, &["contrib", "non-free"]);
        assert_eq!(new.matches("Components: main non-free-firmware contrib non-free").count(), 2);
        assert!(new.contains("URIs: https://example.org/tiers\nSuites: stable\nComponents: main\n"), "dépôt tiers inchangé");
        assert_eq!(add_deb822(&new, &["contrib", "non-free"]), new, "idempotent");
    }

    #[test]
    fn legacy_lines_updated() {
        let l = "deb http://deb.debian.org/debian trixie main non-free-firmware\n# deb-src http://deb.debian.org/debian trixie main\ndeb http://autre.example/x stable main\n";
        let n = add_legacy(l, &["contrib", "non-free"]);
        assert!(n.starts_with("deb http://deb.debian.org/debian trixie main non-free-firmware contrib non-free\n# deb-src"));
        assert!(n.contains("deb http://autre.example/x stable main\n"));
        assert_eq!(debian_components("", &n), vec!["contrib", "main", "non-free", "non-free-firmware"]);
    }
}

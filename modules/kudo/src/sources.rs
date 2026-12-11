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

/// Ordre habituel des sections Debian ; les inconnues restent à la fin, dans leur ordre.
fn ordered(mut comps: Vec<&str>) -> Vec<&str> {
    const ORDER: [&str; 4] = ["main", "contrib", "non-free", "non-free-firmware"];
    comps.sort_by_key(|c| ORDER.iter().position(|o| o == c).unwrap_or(ORDER.len()));
    comps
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
                new.push_str(&format!("Components: {}\n", ordered(comps).join(" ")));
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
            let parts: Vec<&str> = t.split_whitespace().collect();
            // « deb [options] adresse suite sections… » : les sections suivent la suite
            let head = parts.iter().position(|p| p.contains("://")).map(|i| i + 2).unwrap_or(3).min(parts.len());
            let mut comps: Vec<&str> = parts[head..].to_vec();
            for w in wanted {
                if !comps.contains(w) {
                    comps.push(w);
                }
            }
            let mut all = parts[..head].to_vec();
            all.extend(ordered(comps));
            out.push(all.join(" "));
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

/// Retire des composants des entrées Debian officielles (deb822) ; « main » est toujours gardé.
pub fn remove_deb822(text: &str, unwanted: &[&str]) -> String {
    let mut out: Vec<String> = Vec::new();
    for st in text.split("\n\n") {
        let is_debian = st.lines().any(|l| l.trim_start().starts_with("URIs:") && l.contains("debian"));
        let lines: Vec<String> = st
            .lines()
            .map(|l| match l.trim().strip_prefix("Components:") {
                Some(c) if is_debian => {
                    let comps: Vec<&str> = c.split_whitespace().filter(|x| *x == "main" || !unwanted.contains(x)).collect();
                    format!("Components: {}", comps.join(" "))
                }
                _ => l.to_string(),
            })
            .collect();
        out.push(lines.join("\n"));
    }
    let mut s = out.join("\n\n");
    if text.ends_with('\n') && !s.ends_with('\n') {
        s.push('\n');
    }
    s
}

/// Retire des composants des lignes Debian officielles (sources.list classique).
pub fn remove_legacy(text: &str, unwanted: &[&str]) -> String {
    let mut out: Vec<String> = Vec::new();
    for l in text.lines() {
        let t = l.trim();
        if t.starts_with("deb") && t.contains("debian") {
            let parts: Vec<&str> = t.split_whitespace().enumerate().filter(|(i, x)| *i < 3 || *x == "main" || !unwanted.contains(x)).map(|(_, x)| x).collect();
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

/// Désactive des composants Debian (sauvegardé, annulable) puis rafraîchit la liste des paquets.
pub fn disable_debian(cx: &mut Ctx, unwanted: &[&str]) -> Result<()> {
    let deb822 = files::read(DEB822).unwrap_or_default();
    let legacy = files::read(LEGACY).unwrap_or_default();
    if !deb822.is_empty() {
        files::write(cx, DEB822, &remove_deb822(&deb822, unwanted), 0o644)?;
    }
    if legacy.lines().any(|l| l.trim().starts_with("deb ")) {
        files::write(cx, LEGACY, &remove_legacy(&legacy, unwanted), 0o644)?;
    }
    cx.progress("Mise à jour de la liste des paquets…");
    cmd::check("apt-get", &["update", "-q"])?;
    Ok(())
}

pub fn debian_has(c: &str) -> bool {
    debian_components(&files::read(DEB822).unwrap_or_default(), &files::read(LEGACY).unwrap_or_default()).iter().any(|x| x == c)
}

/* ───── RPM Fusion (Fedora) : « free » (libre) et « nonfree » (non libre) ───── */

fn repo_file(kind: &str, updates: bool) -> String {
    format!("/etc/yum.repos.d/rpmfusion-{kind}{}.repo", if updates { "-updates" } else { "" })
}

/// Le dépôt principal est-il présent et activé ?
pub fn rpmfusion_enabled(kind: &str) -> bool {
    files::read(repo_file(kind, false)).is_some_and(|t| files::ini::get(&t, &format!("rpmfusion-{kind}"), "enabled").as_deref() == Some("1"))
}

/// Active ou désactive un dépôt RPM Fusion déjà installé (fichiers sauvegardés, annulable).
fn rpmfusion_switch(cx: &mut Ctx, kind: &str, on: bool) -> Result<()> {
    for updates in [false, true] {
        let path = repo_file(kind, updates);
        let Some(text) = files::read(&path) else { continue };
        let section = format!("rpmfusion-{kind}{}", if updates { "-updates" } else { "" });
        files::write(cx, &path, &files::ini::set(&text, &section, "enabled", Some(if on { "1" } else { "0" })), 0o644)?;
    }
    Ok(())
}

/// Ajoute ou réactive RPM Fusion « free » ou « nonfree » (le non libre demande aussi le libre).
pub fn enable_rpmfusion_kind(cx: &mut Ctx, kind: &str, version: &str) -> Result<()> {
    let kinds: &[&str] = if kind == "nonfree" { &["free", "nonfree"] } else { &["free"] };
    for k in kinds {
        if rpmfusion_enabled(k) {
            continue;
        }
        if std::path::Path::new(&repo_file(k, false)).exists() {
            rpmfusion_switch(cx, k, true)?;
            continue;
        }
        if version.is_empty() || !version.chars().all(|c| c.is_ascii_digit()) {
            bail!("Version de Fedora inconnue.");
        }
        cx.progress(format!("Ajout du dépôt RPM Fusion ({})…", if *k == "free" { "libre" } else { "non libre" }));
        let url = format!("https://mirrors.rpmfusion.org/{k}/fedora/rpmfusion-{k}-release-{version}.noarch.rpm");
        cmd::check("dnf", &["install", "-y", &url]).map_err(|e| e.context("Ajout de RPM Fusion impossible : vérifiez la connexion à Internet."))?;
        cx.record(Change::Other { description: format!("Dépôt RPM Fusion {k} ajouté") });
    }
    Ok(())
}

pub fn disable_rpmfusion_kind(cx: &mut Ctx, kind: &str) -> Result<()> {
    rpmfusion_switch(cx, kind, false)?;
    if kind == "free" {
        // Le non libre dépend du libre
        rpmfusion_switch(cx, "nonfree", false)?;
    }
    Ok(())
}

/// Ajoute RPM Fusion (libre et non libre) à Fedora.
pub fn enable_rpmfusion(cx: &mut Ctx, version: &str) -> Result<()> {
    enable_rpmfusion_kind(cx, "nonfree", version)
}

/* ───── Autres dépôts ajoutés à la main ───── */

/// Dépôts activés hors distribution et hors RPM Fusion : (nom, fichier).
pub fn other_fedora_repos(files_text: &[(String, String)]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (file, text) in files_text {
        for sec in files::ini::sections(text) {
            // RPM Fusion principal : géré par ses propres interrupteurs ; ses mini-dépôts
            // (pilote NVIDIA, Steam proposés par Fedora) restent listés ici
            let rpmfusion_main = ["rpmfusion-free", "rpmfusion-free-updates", "rpmfusion-nonfree", "rpmfusion-nonfree-updates"].contains(&sec.as_str());
            let official = sec.starts_with("fedora") || sec.starts_with("updates") || rpmfusion_main;
            if official || files::ini::get(text, &sec, "enabled").as_deref() != Some("1") {
                continue;
            }
            let name = files::ini::get(text, &sec, "name").unwrap_or_else(|| sec.clone()).replace("$releasever", "").replace("  ", " ");
            out.push((name.trim().to_string(), file.clone()));
        }
    }
    out
}

/// Dépôts Debian ajoutés : (adresse, fichier), hors dépôts officiels de Debian.
pub fn other_debian_repos(files_text: &[(String, String)]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (file, text) in files_text {
        for l in text.lines() {
            let t = l.trim();
            let uri = if let Some(u) = t.strip_prefix("URIs:") {
                u.split_whitespace().next()
            } else if t.starts_with("deb ") {
                t.split_whitespace().find(|w| w.contains("://"))
            } else {
                None
            };
            if let Some(u) = uri
                && !u.contains("deb.debian.org")
                && !u.contains("security.debian.org")
                && !out.iter().any(|(x, _): &(String, String)| x == u)
            {
                out.push((u.to_string(), file.clone()));
            }
        }
    }
    out
}

pub fn read_dir_texts(dir: &str, exts: &[&str]) -> Vec<(String, String)> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut v: Vec<(String, String)> = rd
        .flatten()
        .filter(|e| exts.iter().any(|x| e.file_name().to_string_lossy().ends_with(x)))
        .filter_map(|e| Some((e.file_name().to_string_lossy().into_owned(), files::read(e.path())?)))
        .collect();
    v.sort();
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEB: &str = "Types: deb deb-src\nURIs: https://deb.debian.org/debian\nSuites: trixie trixie-updates\nComponents: main non-free-firmware\nSigned-By: /usr/share/keyrings/debian-archive-keyring.gpg\n\nTypes: deb\nURIs: https://security.debian.org/debian-security\nSuites: trixie-security\nComponents: main non-free-firmware\nSigned-By: /usr/share/keyrings/debian-archive-keyring.gpg\n\nTypes: deb\nURIs: https://example.org/tiers\nSuites: stable\nComponents: main\n";

    #[test]
    fn deb822_components_added_to_debian_only() {
        assert_eq!(debian_components(DEB, ""), vec!["main", "non-free-firmware"]);
        let new = add_deb822(DEB, &["contrib", "non-free"]);
        assert_eq!(new.matches("Components: main contrib non-free non-free-firmware").count(), 2, "ordre habituel de Debian");
        assert!(new.contains("URIs: https://example.org/tiers\nSuites: stable\nComponents: main\n"), "dépôt tiers inchangé");
        assert_eq!(add_deb822(&new, &["contrib", "non-free"]), new, "idempotent");
    }

    #[test]
    fn components_removed_but_main_kept() {
        let on = add_deb822(DEB, &["contrib", "non-free"]);
        let off = remove_deb822(&on, &["contrib", "non-free"]);
        assert_eq!(off, DEB, "retour exact au fichier d'origine");
        let full = DEB.replace("main non-free-firmware", "main contrib non-free non-free-firmware");
        assert_eq!(add_deb822(&remove_deb822(&full, &["contrib", "non-free"]), &["contrib", "non-free"]), full, "désactiver puis réactiver rend le fichier identique");
        assert_eq!(remove_deb822(DEB, &["main", "non-free-firmware"]).matches("Components: main\n").count(), 3, "main toujours gardé");
        let l = "deb http://deb.debian.org/debian trixie main contrib non-free non-free-firmware\ndeb http://autre.example/x stable main contrib\n";
        assert_eq!(remove_legacy(l, &["contrib", "non-free"]), "deb http://deb.debian.org/debian trixie main non-free-firmware\ndeb http://autre.example/x stable main contrib\n");
    }

    #[test]
    fn lists_other_repositories() {
        let fedora = vec![
            ("fedora.repo".to_string(), "[fedora]\nname=Fedora $releasever - $basearch\nenabled=1\n".to_string()),
            ("rpmfusion-free.repo".to_string(), "[rpmfusion-free]\nname=RPM Fusion\nenabled=1\n".to_string()),
            ("google-chrome.repo".to_string(), "[google-chrome]\nname=google-chrome\nenabled=1\n".to_string()),
            ("x.repo".to_string(), "[x]\nname=Désactivé\nenabled=0\n".to_string()),
            ("rpmfusion-nonfree-nvidia-driver.repo".to_string(), "[rpmfusion-nonfree-nvidia-driver]\nname=RPM Fusion for Fedora $releasever - Nonfree - NVIDIA Driver\nenabled=1\n".to_string()),
        ];
        let o = other_fedora_repos(&fedora);
        assert_eq!(o[0], ("google-chrome".to_string(), "google-chrome.repo".to_string()));
        assert_eq!(o[1].0, "RPM Fusion for Fedora - Nonfree - NVIDIA Driver", "mini-dépôt NVIDIA listé");
        assert_eq!(o.len(), 2);
        let debian = vec![
            ("debian.sources".to_string(), DEB.to_string()),
            ("vscode.list".to_string(), "deb [arch=amd64] https://packages.microsoft.com/repos/code stable main\n".to_string()),
        ];
        let o = other_debian_repos(&debian);
        assert!(o.iter().any(|(u, f)| u == "https://example.org/tiers" && f == "debian.sources"));
        assert!(o.iter().any(|(u, _)| u == "https://packages.microsoft.com/repos/code"));
        assert!(!o.iter().any(|(u, _)| u.contains("deb.debian.org")));
    }

    #[test]
    fn legacy_lines_updated() {
        let l = "deb http://deb.debian.org/debian trixie main non-free-firmware\n# deb-src http://deb.debian.org/debian trixie main\ndeb http://autre.example/x stable main\n";
        let n = add_legacy(l, &["contrib", "non-free"]);
        assert!(n.starts_with("deb http://deb.debian.org/debian trixie main contrib non-free non-free-firmware\n# deb-src"), "{n}");
        assert!(n.contains("deb http://autre.example/x stable main\n"));
        assert_eq!(debian_components("", &n), vec!["contrib", "main", "non-free", "non-free-firmware"]);
    }
}

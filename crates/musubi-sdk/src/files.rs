//! Fichiers de configuration : écriture atomique avec sauvegarde de
//! l'ancienne version, et édition de fichiers de type INI (smb.conf…).

use crate::module::Ctx;
use anyhow::{Context, Result};
use musubi_core::protocol::Change;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// Copie de sauvegarde d'un fichier existant dans le dossier de la transaction.
fn backup(cx: &Ctx, path: &Path) -> Result<Option<String>> {
    if !path.exists() {
        return Ok(None);
    }
    let dir = cx.backup_dir();
    std::fs::create_dir_all(dir).with_context(|| format!("Création de {}", dir.display()))?;
    let name = path.to_string_lossy().trim_start_matches('/').replace('/', "%");
    let mut dest = dir.join(&name);
    let mut n = 1;
    while dest.exists() {
        dest = dir.join(format!("{name}.{n}"));
        n += 1;
    }
    std::fs::copy(path, &dest).with_context(|| format!("Sauvegarde de {}", path.display()))?;
    Ok(Some(dest.to_string_lossy().into_owned()))
}

/// Écrit `content` dans `path` (atomique, mode donné), après sauvegarde.
/// Sans effet si le contenu est identique.
pub fn write(cx: &mut Ctx, path: impl AsRef<Path>, content: &str, mode: u32) -> Result<()> {
    let path = path.as_ref();
    if std::fs::read_to_string(path).is_ok_and(|old| old == content) {
        return Ok(());
    }
    let saved = backup(cx, path)?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("Création de {}", dir.display()))?;
    }
    let tmp = tmp_path(path);
    std::fs::write(&tmp, content).with_context(|| format!("Écriture de {}", path.display()))?;
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(mode))?;
    std::fs::rename(&tmp, path).with_context(|| format!("Remplacement de {}", path.display()))?;
    cx.record(Change::File { path: path.to_string_lossy().into_owned(), backup: saved });
    Ok(())
}

/// Supprime un fichier après sauvegarde. Sans effet s'il n'existe pas.
pub fn remove(cx: &mut Ctx, path: impl AsRef<Path>) -> Result<()> {
    let path = path.as_ref();
    if !path.exists() {
        return Ok(());
    }
    let saved = backup(cx, path)?;
    std::fs::remove_file(path).with_context(|| format!("Suppression de {}", path.display()))?;
    cx.record(Change::FileRemoved { path: path.to_string_lossy().into_owned(), backup: saved });
    Ok(())
}

fn tmp_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(".musubi-tmp");
    path.with_file_name(name)
}

pub fn read(path: impl AsRef<Path>) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

/// Édition minimale de fichiers INI en conservant commentaires et mise en forme.
pub mod ini {
    fn section_name(line: &str) -> Option<String> {
        let t = line.trim();
        t.strip_prefix('[').and_then(|s| s.strip_suffix(']')).map(|s| s.trim().to_lowercase())
    }

    fn key_of(line: &str) -> Option<String> {
        let t = line.trim();
        if t.starts_with('#') || t.starts_with(';') || t.starts_with('[') {
            return None;
        }
        t.split_once('=').map(|(k, _)| k.trim().to_lowercase())
    }

    /// Valeur d'une clé dans une section (insensible à la casse).
    pub fn get(text: &str, section: &str, key: &str) -> Option<String> {
        let (section, key) = (section.to_lowercase(), key.to_lowercase());
        let mut cur = String::new();
        for line in text.lines() {
            if let Some(s) = section_name(line) {
                cur = s;
            } else if cur == section && key_of(line).as_deref() == Some(key.as_str()) {
                return line.split_once('=').map(|(_, v)| v.trim().to_string());
            }
        }
        None
    }

    /// Fixe (ou supprime avec `None`) une clé ; crée la section au besoin.
    pub fn set(text: &str, section: &str, key: &str, value: Option<&str>) -> String {
        let (sec_l, key_l) = (section.to_lowercase(), key.to_lowercase());
        let mut out: Vec<String> = Vec::new();
        let mut cur = String::new();
        let mut done = false;
        let mut section_seen = false;
        let lines: Vec<&str> = text.lines().collect();
        for (i, line) in lines.iter().enumerate() {
            if let Some(s) = section_name(line) {
                cur = s;
                section_seen |= cur == sec_l;
                out.push(line.to_string());
                continue;
            }
            if cur == sec_l && key_of(line).as_deref() == Some(key_l.as_str()) {
                if !done {
                    if let Some(v) = value {
                        let indent: String = line.chars().take_while(|c| c.is_whitespace()).collect();
                        out.push(format!("{indent}{key} = {v}"));
                    }
                    done = true;
                }
                continue;
            }
            out.push(line.to_string());
            // fin de la section visée : insérer la clé avant la section suivante
            let next_is_section = lines.get(i + 1).is_some_and(|l| section_name(l).is_some());
            if cur == sec_l && !done && next_is_section {
                if let Some(v) = value {
                    // insérer avant les lignes vides finales de la section
                    let mut pos = out.len();
                    while pos > 0 && out[pos - 1].trim().is_empty() {
                        pos -= 1;
                    }
                    out.insert(pos, format!("   {key} = {v}"));
                }
                done = true;
            }
        }
        if !done
            && let Some(v) = value {
                if !section_seen {
                    if out.last().is_some_and(|l| !l.trim().is_empty()) {
                        out.push(String::new());
                    }
                    out.push(format!("[{section}]"));
                }
                out.push(format!("   {key} = {v}"));
            }
        let mut s = out.join("\n");
        s.push('\n');
        s
    }

    /// Noms des sections (en minuscules).
    pub fn sections(text: &str) -> Vec<String> {
        text.lines().filter_map(section_name).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ini_get_and_set() {
        let smb = "# commentaire\n[global]\n   workgroup = WORKGROUP\n\n[homes]\n   browseable = no\n";
        assert_eq!(ini::get(smb, "GLOBAL", "Workgroup").as_deref(), Some("WORKGROUP"));
        let s = ini::set(smb, "global", "usershare path", Some("/var/lib/samba/usershares"));
        assert_eq!(ini::get(&s, "global", "usershare path").as_deref(), Some("/var/lib/samba/usershares"));
        assert!(s.find("usershare path").unwrap() < s.find("[homes]").unwrap(), "{s}");
        let s = ini::set(&s, "global", "workgroup", Some("MAISON"));
        assert_eq!(ini::get(&s, "global", "workgroup").as_deref(), Some("MAISON"));
        let s = ini::set(&s, "global", "workgroup", None);
        assert_eq!(ini::get(&s, "global", "workgroup"), None);
        let s = ini::set(&s, "printers", "path", Some("/var/spool"));
        assert!(s.contains("[printers]\n   path = /var/spool"));
        assert!(s.starts_with("# commentaire"));
        assert_eq!(ini::sections(&s), ["global", "homes", "printers"]);
    }
}

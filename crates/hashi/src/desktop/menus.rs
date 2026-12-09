//! Menus « Envoyer à ▸ ordinateur » des gestionnaires de fichiers.
//!
//! Le moteur les régénère à chaque changement des ordinateurs de confiance :
//! - Dolphin : `~/.local/share/kio/servicemenus/hashi-envoyer.desktop` (sous-menu) ;
//! - Nemo : `~/.local/share/nemo/actions/hashi-envoyer-<id>.nemo_action` (une entrée par ordinateur) ;
//! - Nautilus : `~/.local/share/hashi/menu.json`, lu par l'extension de Musubi.
//!
//! Sans ordinateur de confiance, une seule entrée « Envoyer avec Hashi… »
//! ouvre la fenêtre de Musubi qui explique comment associer un ordinateur.

use hashi_core::control::TrustedSummary;
use std::path::{Path, PathBuf};

fn data_home() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|d| d.data_dir().to_path_buf())
}

fn dolphin_file(base: &Path) -> PathBuf {
    base.join("kio/servicemenus/hashi-envoyer.desktop")
}

fn nemo_dir(base: &Path) -> PathBuf {
    base.join("nemo/actions")
}

fn nautilus_file(base: &Path) -> PathBuf {
    base.join("hashi/menu.json")
}

/// Valeur sûre pour un fichier .desktop / .nemo_action (une ligne, sans caractère de contrôle).
fn clean(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).collect::<String>().replace(';', ",")
}

/// Identifiant d'action : lettres et chiffres seulement.
fn action_id(instance_id: &str) -> String {
    instance_id.chars().filter(|c| c.is_ascii_alphanumeric()).take(16).collect()
}

/// Identifiant d'instance (base32) : seuls les caractères alphanumériques passent dans `Exec=`.
fn safe_id(instance_id: &str) -> String {
    instance_id.chars().filter(|c| c.is_ascii_alphanumeric()).collect()
}

fn musubi_exe() -> String {
    ["/usr/bin/musubi", "/usr/local/bin/musubi"]
        .iter()
        .find(|p| Path::new(p).is_file())
        .map(|p| p.to_string())
        .unwrap_or_else(|| "musubi".into())
}

pub fn dolphin_entry(trusted: &[TrustedSummary], exe: &Path) -> String {
    let hashi = super::autostart::quote_exec(exe);
    let mut s = String::from("[Desktop Entry]\nType=Service\nMimeType=all/allfiles;inode/directory;\nX-KDE-Priority=TopLevel\n");
    if trusted.is_empty() {
        s.push_str(&format!(
            "Actions=hashi_fenetre\n\n[Desktop Action hashi_fenetre]\nName=Envoyer avec Hashi…\nIcon=document-send\nExec={} --envoyer %F\n",
            musubi_exe()
        ));
        return s;
    }
    let ids: Vec<String> = trusted.iter().map(|t| format!("hashi_{}", action_id(&t.instance_id))).collect();
    s.push_str(&format!("X-KDE-Submenu=Envoyer à\nActions={}\n", ids.join(";")));
    for (t, id) in trusted.iter().zip(&ids) {
        s.push_str(&format!(
            "\n[Desktop Action {id}]\nName={}\nIcon=computer\nExec={hashi} envoyer {} %F\n",
            clean(&t.name),
            safe_id(&t.instance_id)
        ));
    }
    s
}

pub fn nemo_entry(t: Option<&TrustedSummary>, exe: &Path) -> String {
    match t {
        Some(t) => format!(
            "[Nemo Action]\nName=Envoyer à {}\nComment=Envoyer avec Hashi à un ordinateur de confiance\nExec={} envoyer {} %F\nIcon-Name=document-send\nSelection=notnone\nExtensions=any;\n",
            clean(&t.name),
            super::autostart::quote_exec(exe),
            safe_id(&t.instance_id)
        ),
        None => format!(
            "[Nemo Action]\nName=Envoyer avec Hashi…\nComment=Envoyer à un ordinateur de confiance du réseau local\nExec={} --envoyer %F\nIcon-Name=document-send\nSelection=notnone\nExtensions=any;\n",
            musubi_exe()
        ),
    }
}

fn write(path: &Path, text: &str, mode: u32) -> Result<(), String> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{} : {e}", d.display()))?;
    }
    hashi_core::fsutil::write_atomic(path, text.as_bytes(), mode).map_err(|e| e.to_string())
}

fn remove_nemo(dir: &Path) {
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            if e.file_name().to_string_lossy().starts_with("hashi-envoyer") {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

/// Régénère les menus pour la liste d'ordinateurs de confiance donnée.
pub fn update(trusted: &[TrustedSummary]) -> Result<(), String> {
    let base = data_home().ok_or("dossier personnel introuvable")?;
    let exe = super::autostart::executable().ok_or("exécutable introuvable")?;
    let mut sorted = trusted.to_vec();
    sorted.sort_by_key(|a| a.name.to_lowercase());
    // Dolphin (KF6 exige un fichier exécutable)
    write(&dolphin_file(&base), &dolphin_entry(&sorted, &exe), 0o755)?;
    // Nemo
    let dir = nemo_dir(&base);
    remove_nemo(&dir);
    if sorted.is_empty() {
        write(&dir.join("hashi-envoyer.nemo_action"), &nemo_entry(None, &exe), 0o644)?;
    }
    for t in &sorted {
        write(&dir.join(format!("hashi-envoyer-{}.nemo_action", action_id(&t.instance_id))), &nemo_entry(Some(t), &exe), 0o644)?;
    }
    // Nautilus
    let list: Vec<serde_json::Value> = sorted.iter().map(|t| serde_json::json!({ "id": t.instance_id, "name": t.name })).collect();
    let json = serde_json::json!({ "hashi": exe.display().to_string(), "machines": list });
    write(&nautilus_file(&base), &json.to_string(), 0o644)?;
    Ok(())
}

/// Retire tous les menus (Hashi désactivé).
pub fn remove() {
    let Some(base) = data_home() else { return };
    let _ = std::fs::remove_file(dolphin_file(&base));
    remove_nemo(&nemo_dir(&base));
    let _ = std::fs::remove_file(nautilus_file(&base));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(id: &str, name: &str) -> TrustedSummary {
        TrustedSummary { instance_id: id.into(), name: name.into(), paired_at: 0, online: true }
    }

    #[test]
    fn dolphin_submenu_lists_machines() {
        let e = dolphin_entry(&[t("abcdef234567", "salon"), t("zzzz2222", "portable;\nmarie")], Path::new("/usr/bin/hashi"));
        assert!(e.contains("X-KDE-Submenu=Envoyer à"));
        assert!(e.contains("Actions=hashi_abcdef234567;hashi_zzzz2222"));
        assert!(e.contains("Name=salon\n"));
        assert!(e.contains("Name=portable,marie\n"), "nom nettoyé : {e}");
        assert!(e.contains("Exec=\"/usr/bin/hashi\" envoyer abcdef234567 %F"));
    }

    #[test]
    fn fallback_without_machines() {
        let e = dolphin_entry(&[], Path::new("/usr/bin/hashi"));
        assert!(e.contains("Envoyer avec Hashi…") && e.contains("--envoyer %F") && !e.contains("Submenu"));
        assert!(nemo_entry(None, Path::new("/x")).contains("--envoyer %F"));
        assert!(nemo_entry(Some(&t("id1", "salon")), Path::new("/x")).contains("Name=Envoyer à salon"));
    }
}

//! Manifeste d'un module (`<id>.toml`).
//!
//! Le manifeste décrit le module sans l'exécuter : nom, icône, couleur,
//! catégorie et exécutable. Deux natures existent :
//! - module natif : un exécutable qui parle le protocole Musubi (`[backend]`) ;
//! - application intégrée : une application autonome existante, lancée depuis
//!   Musubi (`[app]`), par exemple GameShift ou Hashi.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Backend {
    /// Nom ou chemin de l'exécutable du module.
    pub exec: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AppSpec {
    /// Commandes candidates (la première trouvée est lancée).
    pub exec: Vec<String>,
    /// Motifs de fichiers AppImage recherchés dans `~/Applications`, `~/.local/bin`…
    #[serde(default)]
    pub appimage: Vec<String>,
    #[serde(default)]
    pub homepage: Option<String>,
    /// Comment installer l'application si elle est absente.
    #[serde(default)]
    pub install_hint: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModuleManifest {
    pub id: String,
    pub name: String,
    /// Nom japonais (affiché discrètement dans l'en-tête).
    #[serde(default)]
    pub kanji: Option<String>,
    /// Intitulé fonctionnel (« Réseau et partage »).
    pub title: String,
    pub summary: String,
    #[serde(default)]
    pub description: Option<String>,
    /// Icône du thème (nom freedesktop).
    pub icon: String,
    /// Couleur d'accent (`#rrggbb`).
    pub color: String,
    pub category: String,
    #[serde(default = "default_order")]
    pub order: i32,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub keywords: Vec<String>,
    #[serde(default)]
    pub backend: Option<Backend>,
    #[serde(default)]
    pub app: Option<AppSpec>,
    /// Ce que le module montre sur la vue d'ensemble.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overview: Option<Overview>,
}

/// Résumé d'un module sur la vue d'ensemble : une carte, des raccourcis, une pastille d'état.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Overview {
    /// Titre de la carte (par défaut : l'intitulé du module).
    #[serde(default)]
    pub title: Option<String>,
    /// Sous-titre court de la carte (par défaut : le résumé du module).
    #[serde(default)]
    pub subtitle: Option<String>,
    /// Éléments affichés dans la carte, dans l'ordre.
    #[serde(default)]
    pub items: Vec<String>,
    /// Interrupteurs proposés dans les raccourcis.
    #[serde(default)]
    pub quick: Vec<String>,
    /// Élément dont la valeur apparaît dans la bande d'état.
    #[serde(default)]
    pub chip: Option<String>,
    /// Libellé court de la pastille (par défaut : l'intitulé du module).
    #[serde(default)]
    pub chip_label: Option<String>,
}

fn default_order() -> i32 {
    100
}

#[derive(Debug, Clone, PartialEq)]
pub enum ModuleKind<'a> {
    Native(&'a Backend),
    App(&'a AppSpec),
    Invalid,
}

impl ModuleManifest {
    pub fn kind(&self) -> ModuleKind<'_> {
        match (&self.backend, &self.app) {
            (Some(b), None) => ModuleKind::Native(b),
            (None, Some(a)) => ModuleKind::App(a),
            _ => ModuleKind::Invalid,
        }
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        let m: ModuleManifest = toml::from_str(text).map_err(|e| e.to_string())?;
        m.validate()?;
        Ok(m)
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Self::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn validate(&self) -> Result<(), String> {
        let id_ok = !self.id.is_empty()
            && self.id.len() <= 32
            && self.id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
        if !id_ok {
            return Err(format!("identifiant de module invalide : « {} »", self.id));
        }
        if matches!(self.kind(), ModuleKind::Invalid) {
            return Err("le manifeste doit contenir soit [backend], soit [app]".into());
        }
        if let Some(b) = &self.backend
            && (b.exec.is_empty() || b.exec.contains("..")) {
                return Err("exécutable de module invalide".into());
            }
        Ok(())
    }

    pub fn category_label(&self) -> &'static str {
        category_label(&self.category)
    }
}

/// Catégories connues, dans l'ordre d'affichage.
pub const CATEGORIES: &[(&str, &str)] = &[
    ("network", "Réseau et partage"),
    ("devices", "Périphériques"),
    ("gaming", "Jeux et performances"),
    ("system", "Système"),
    ("maintenance", "Maintenance"),
];

pub fn category_label(id: &str) -> &'static str {
    CATEGORIES.iter().find(|(c, _)| *c == id).map(|(_, l)| *l).unwrap_or("Autres")
}

pub fn category_rank(id: &str) -> usize {
    CATEGORIES.iter().position(|(c, _)| *c == id).unwrap_or(CATEGORIES.len())
}

/// Charge tous les manifestes `*.toml` d'un dossier, triés par catégorie puis ordre.
/// Les manifestes invalides sont renvoyés à part, avec leur erreur.
pub fn load_dir(dir: &Path) -> (Vec<ModuleManifest>, Vec<String>) {
    let mut found = Vec::new();
    let mut errors = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return (found, errors);
    };
    let mut paths: Vec<PathBuf> = rd
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "toml"))
        .collect();
    paths.sort();
    for p in paths {
        match ModuleManifest::load(&p) {
            Ok(m) => {
                if found.iter().any(|f: &ModuleManifest| f.id == m.id) {
                    errors.push(format!("{}: module « {} » déjà déclaré", p.display(), m.id));
                } else {
                    found.push(m);
                }
            }
            Err(e) => errors.push(e),
        }
    }
    sort_manifests(&mut found);
    (found, errors)
}

pub fn sort_manifests(list: &mut [ModuleManifest]) {
    list.sort_by(|a, b| {
        (category_rank(&a.category), a.order, &a.name).cmp(&(category_rank(&b.category), b.order, &b.name))
    });
}

/// Statut d'un module vu par le gestionnaire de modules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModuleStatus {
    /// Installé et affiché.
    Installed,
    /// Installé mais masqué par l'administrateur.
    Disabled,
    /// Présent dans la réserve, installable.
    Available,
}

/// Module listé par le moteur.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModuleEntry {
    pub manifest: ModuleManifest,
    pub status: ModuleStatus,
    /// Peut être réinstallé depuis la réserve après désinstallation.
    #[serde(default)]
    pub reinstallable: bool,
    /// Application intégrée : exécutable trouvé.
    #[serde(default)]
    pub app_path: Option<String>,
    /// Module natif : exécutable du module introuvable.
    #[serde(default)]
    pub broken: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    const NATIVE: &str = r##"
id = "tsunagu"
name = "Tsunagu"
kanji = "繋ぐ"
title = "Réseau et partage"
summary = "SSH, Samba, NFS"
icon = "network-workgroup-symbolic"
color = "#2f7fd8"
category = "network"
order = 10
[backend]
exec = "musubi-module-tsunagu"
"##;

    #[test]
    fn parses_native_manifest() {
        let m = ModuleManifest::parse(NATIVE).unwrap();
        assert!(matches!(m.kind(), ModuleKind::Native(b) if b.exec == "musubi-module-tsunagu"));
        assert_eq!(m.category_label(), "Réseau et partage");
    }

    #[test]
    fn rejects_bad_id_and_missing_kind() {
        let bad = NATIVE.replace("id = \"tsunagu\"", "id = \"../x\"");
        assert!(ModuleManifest::parse(&bad).is_err());
        let no_kind = NATIVE.replace("[backend]\nexec = \"musubi-module-tsunagu\"", "");
        assert!(ModuleManifest::parse(&no_kind).is_err());
    }

    #[test]
    fn load_dir_sorts_and_reports_duplicates() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.toml"), NATIVE).unwrap();
        std::fs::write(dir.path().join("b.toml"), NATIVE).unwrap();
        let other = NATIVE
            .replace("tsunagu", "mamori")
            .replace("category = \"network\"", "category = \"maintenance\"");
        std::fs::write(dir.path().join("c.toml"), other).unwrap();
        std::fs::write(dir.path().join("broken.toml"), "id = ").unwrap();
        let (found, errors) = load_dir(dir.path());
        assert_eq!(found.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["tsunagu", "mamori"]);
        assert_eq!(errors.len(), 2);
    }
}

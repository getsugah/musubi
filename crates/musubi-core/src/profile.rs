//! Profils d'utilisation : un ensemble de réglages appliqués ensemble.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProfileSetting {
    pub module: String,
    pub item: String,
    pub value: Value,
    /// Raison affichée à l'utilisateur.
    #[serde(default)]
    pub why: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub summary: String,
    pub icon: String,
    pub color: String,
    #[serde(default = "order")]
    pub order: i32,
    #[serde(default, rename = "set")]
    pub settings: Vec<ProfileSetting>,
}

fn order() -> i32 {
    100
}

impl Profile {
    pub fn parse(text: &str) -> Result<Self, String> {
        toml::from_str(text).map_err(|e| e.to_string())
    }
}

/// Charge les profils `*.toml` d'un dossier, triés par ordre.
pub fn load_dir(dir: &Path) -> (Vec<Profile>, Vec<String>) {
    let mut out = Vec::new();
    let mut errors = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for p in rd.filter_map(|e| e.ok().map(|e| e.path())) {
            if p.extension().is_none_or(|e| e != "toml") {
                continue;
            }
            match std::fs::read_to_string(&p).map_err(|e| e.to_string()).and_then(|t| Profile::parse(&t)) {
                Ok(pr) => out.push(pr),
                Err(e) => errors.push(format!("{}: {e}", p.display())),
            }
        }
    }
    out.sort_by(|a, b| (a.order, &a.name).cmp(&(b.order, &b.name)));
    (out, errors)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_profile() {
        let p = Profile::parse(
            r##"
id = "gaming"
name = "Jeux"
summary = "Pour jouer"
icon = "input-gaming-symbolic"
color = "#e0483e"
[[set]]
module = "gaming"
item = "max_map_count"
value = true
why = "Certains jeux en ont besoin"
"##,
        )
        .unwrap();
        assert_eq!(p.settings.len(), 1);
        assert_eq!(p.settings[0].value, Value::Bool(true));
    }
}

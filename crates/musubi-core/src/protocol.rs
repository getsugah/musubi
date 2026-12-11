//! Protocole entre le moteur (ou l'interface) et l'exécutable d'un module.
//!
//! Un module est un exécutable autonome. Il accepte les commandes :
//!
//! ```text
//! musubi-module-<id> describe                  → ModuleSchema (JSON)
//! musubi-module-<id> state [--scope S]         → ModuleState (JSON)
//! musubi-module-<id> apply <item> <valeur>     → événements (JSON, une ligne chacun)
//! musubi-module-<id> run <item> [valeur]       → événements (JSON, une ligne chacun)
//! ```
//!
//! Les événements `progress` précèdent un unique événement `result`.

use crate::schema::Row;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Modification effectivement réalisée sur le système.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Change {
    /// Paquets installés.
    PackagesInstalled { packages: Vec<String> },
    /// Paquets supprimés.
    PackagesRemoved { packages: Vec<String> },
    /// Service systemd activé ou désactivé.
    Unit { unit: String, enabled: bool, active: bool },
    /// Fichier écrit ; `backup` contient l'ancienne version (absent si le fichier n'existait pas).
    File { path: String, backup: Option<String> },
    /// Fichier supprimé ; `backup` permet de le restaurer.
    FileRemoved { path: String, backup: Option<String> },
    /// Règle de pare-feu ouverte ou fermée.
    Firewall { service: String, open: bool },
    /// Autre modification, décrite en clair.
    Other { description: String },
}

impl Change {
    /// Description courte en français pour l'historique.
    pub fn describe(&self) -> String {
        match self {
            Change::PackagesInstalled { packages } => format!("Paquets installés : {}", packages.join(", ")),
            Change::PackagesRemoved { packages } => format!("Paquets supprimés : {}", packages.join(", ")),
            Change::Unit { unit, enabled, active } => format!(
                "Service {unit} : {}, {}",
                if *enabled { "activé au démarrage" } else { "désactivé au démarrage" },
                if *active { "en marche" } else { "arrêté" }
            ),
            Change::File { path, .. } => format!("Fichier modifié : {path}"),
            Change::FileRemoved { path, .. } => format!("Fichier supprimé : {path}"),
            Change::Firewall { service, open } => {
                format!("Pare-feu : {service} {}", if *open { "autorisé" } else { "bloqué" })
            }
            Change::Other { description } => description.clone(),
        }
    }
}

/// Résultat d'un `apply` ou d'un `run`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Outcome {
    pub ok: bool,
    /// Message court affiché à l'utilisateur.
    pub message: String,
    /// Détails techniques (sortie d'erreur, commande échouée…).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Valeur avant la modification, pour l'annulation.
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub previous: Value,
    /// Valeur après la modification, vérifiée sur le système.
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub current: Value,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changes: Vec<Change>,
    /// Lignes renvoyées par une action (résultat de recherche, rapport…).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rows: Option<Vec<Row>>,
    /// Le schéma du module a changé : l'interface doit le relire.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reload: bool,
}

impl Outcome {
    pub fn success(message: impl Into<String>) -> Self {
        Self { ok: true, message: message.into(), ..Default::default() }
    }
    pub fn failure(message: impl Into<String>, detail: Option<String>) -> Self {
        Self { ok: false, message: message.into(), detail, ..Default::default() }
    }
}

/// Événement émis pendant l'exécution d'une commande.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Event {
    Progress {
        message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fraction: Option<f64>,
    },
    Result(Outcome),
}

impl Event {
    pub fn to_line(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{}".into())
    }
}

/// Décode une valeur saisie en ligne de commande : `on`/`off`, booléens,
/// nombres, JSON, sinon chaîne brute.
pub fn parse_cli_value(s: &str) -> Value {
    match s {
        "on" | "oui" | "true" | "yes" | "1" => return Value::Bool(true),
        "off" | "non" | "false" | "no" | "0" => return Value::Bool(false),
        _ => {}
    }
    if let Ok(v) = serde_json::from_str::<Value>(s) {
        return v;
    }
    Value::String(s.to_string())
}

/// Affiche une valeur pour un humain.
pub fn display_value(v: &Value) -> String {
    match v {
        Value::Null => "—".into(),
        Value::Bool(true) => "activé".into(),
        Value::Bool(false) => "désactivé".into(),
        Value::String(s) => s.clone(),
        Value::Number(n) => match n.as_f64() {
            Some(f) if f.fract() == 0.0 && f.abs() < 1e15 => format!("{}", f as i64),
            Some(f) => format!("{f}").replace('.', ","),
            None => n.to_string(),
        },
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_lines_roundtrip() {
        let e = Event::Progress { message: "Installation".into(), fraction: Some(0.5) };
        let back: Event = serde_json::from_str(&e.to_line()).unwrap();
        assert_eq!(back, e);

        let mut o = Outcome::success("SSH activé");
        o.previous = Value::Bool(false);
        o.changes.push(Change::Unit { unit: "ssh.service".into(), enabled: true, active: true });
        let r = Event::Result(o.clone());
        let line = r.to_line();
        assert!(line.contains("\"type\":\"result\""));
        assert_eq!(serde_json::from_str::<Event>(&line).unwrap(), Event::Result(o));
    }

    #[test]
    fn cli_values() {
        assert_eq!(parse_cli_value("on"), Value::Bool(true));
        assert_eq!(parse_cli_value("non"), Value::Bool(false));
        assert_eq!(parse_cli_value("42"), serde_json::json!(42));
        assert_eq!(parse_cli_value("/home/a b"), Value::String("/home/a b".into()));
        assert_eq!(display_value(&serde_json::json!(22601.0)), "22601");
        assert_eq!(display_value(&serde_json::json!(1.5)), "1,5");
    }
}

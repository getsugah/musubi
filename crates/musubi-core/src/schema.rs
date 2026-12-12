//! Schéma déclaratif d'un module.
//!
//! Un module décrit ses réglages sous forme de sections et d'éléments
//! (interrupteur, choix, valeur, action, information, liste). Les interfaces
//! les affichent sans connaître le module : « je coche, ça fonctionne ».

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// Niveau d'affichage : le mode standard masque les éléments avancés.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    #[default]
    Standard,
    Advanced,
    /// Jamais affiché seul : action appelée depuis une ligne de liste ou la ligne de commande.
    Hidden,
}

/// Contexte d'exécution d'un élément.
///
/// `System` : exécuté par le moteur `musubid` (root, autorisation polkit).
/// `User` : exécuté directement par l'interface, avec les droits de l'utilisateur
/// (session audio, dossiers personnels, préférences du bureau).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    #[default]
    System,
    User,
}

impl Scope {
    pub fn as_str(self) -> &'static str {
        match self {
            Scope::System => "system",
            Scope::User => "user",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "system" => Some(Scope::System),
            "user" => Some(Scope::User),
            _ => None,
        }
    }
}

/// Une option d'un choix.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChoiceOption {
    pub value: String,
    pub label: String,
}

impl ChoiceOption {
    pub fn new(value: impl Into<String>, label: impl Into<String>) -> Self {
        Self { value: value.into(), label: label.into() }
    }
}

/// Saisie demandée avant une action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InputKind {
    /// Texte libre.
    Text,
    /// Dossier choisi dans le sélecteur natif du bureau.
    Folder,
    /// Fichier choisi dans le sélecteur natif du bureau.
    File,
    /// Mot de passe (saisie masquée, jamais affiché ni journalisé).
    Password,
    /// Un ou plusieurs fichiers (sélecteur natif) ; valeur : tableau de chemins.
    Files,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Input {
    pub kind: InputKind,
    /// Question posée à l'utilisateur.
    pub prompt: String,
}

/// Nature d'un élément.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum ItemKind {
    /// Activé / désactivé. Valeur : booléen.
    Toggle,
    /// Une valeur parmi plusieurs. Valeur : chaîne. Les options peuvent être
    /// fournies dynamiquement par l'état (`ItemState::options`).
    Choice {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        options: Vec<ChoiceOption>,
    },
    /// Valeur numérique bornée. Valeur : nombre.
    Number {
        min: f64,
        max: f64,
        step: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unit: Option<String>,
    },
    /// Texte modifiable. Valeur : chaîne.
    Text {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        placeholder: Option<String>,
    },
    /// Action ponctuelle (bouton). Peut demander une saisie et renvoyer des lignes.
    Action {
        label: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        input: Option<Input>,
        /// Action destructrice : l'interface la présente en rouge et demande confirmation.
        #[serde(default)]
        destructive: bool,
    },
    /// Information en lecture seule (texte de l'état).
    Info,
    /// Liste de lignes en lecture seule, éventuellement avec une action par ligne.
    List {
        /// Texte affiché quand la liste est vide.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        empty: Option<String>,
    },
}

impl ItemKind {
    /// L'élément accepte-t-il une valeur via `apply` ?
    pub fn is_settable(&self) -> bool {
        matches!(
            self,
            ItemKind::Toggle | ItemKind::Choice { .. } | ItemKind::Number { .. } | ItemKind::Text { .. }
        )
    }

    pub fn is_action(&self) -> bool {
        matches!(self, ItemKind::Action { .. })
    }
}

/// Un réglage, une action ou une information.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    #[serde(flatten)]
    pub kind: ItemKind,
    #[serde(default)]
    pub level: Level,
    #[serde(default)]
    pub scope: Scope,
    /// Message de confirmation affiché avant de désactiver (interrupteur).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm_off: Option<String>,
    /// Message de confirmation affiché avant l'activation ou l'action.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm: Option<String>,
    /// Paquets que l'élément peut installer (information affichée en mode avancé).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub packages: Vec<String>,
    /// Mots-clés pour la recherche.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keywords: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Section {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default)]
    pub level: Level,
    pub items: Vec<Item>,
}

/// Schéma complet d'un module, renvoyé par `describe`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ModuleSchema {
    pub module: String,
    pub protocol: u32,
    pub sections: Vec<Section>,
}

impl ModuleSchema {
    pub fn items(&self) -> impl Iterator<Item = &Item> {
        self.sections.iter().flat_map(|s| s.items.iter())
    }

    pub fn item(&self, id: &str) -> Option<&Item> {
        self.items().find(|i| i.id == id)
    }
}

/// État de santé affiché à côté d'un élément.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Health {
    #[default]
    Neutral,
    Good,
    Warning,
    Error,
}

/// Action proposée sur une ligne de liste : appelle `apply`/`run` de `item`
/// avec `value`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RowAction {
    pub item: String,
    pub label: String,
    #[serde(default)]
    pub value: Value,
    #[serde(default)]
    pub destructive: bool,
    /// Saisie demandée avant l'action ; la valeur envoyée devient
    /// `{"target": value, "input": saisie}`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<Input>,
}

/// Ligne d'une liste ou d'un résultat d'action.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Row {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    #[serde(default)]
    pub health: Health,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<RowAction>,
    /// Actions supplémentaires (affichées avant l'action principale).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub more: Vec<RowAction>,
    /// Jauge de 0 à 1 affichée sous la ligne (usure d'un disque…).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meter: Option<f64>,
}

impl Row {
    pub fn new(title: impl Into<String>) -> Self {
        Self { title: title.into(), ..Default::default() }
    }
    pub fn subtitle(mut self, s: impl Into<String>) -> Self {
        self.subtitle = Some(s.into());
        self
    }
    pub fn meter(mut self, f: f64) -> Self {
        self.meter = Some(f.clamp(0.0, 1.0));
        self
    }
    pub fn value(mut self, s: impl Into<String>) -> Self {
        self.value = Some(s.into());
        self
    }
    pub fn health(mut self, h: Health) -> Self {
        self.health = h;
        self
    }
    pub fn action(mut self, a: RowAction) -> Self {
        self.action = Some(a);
        self
    }
    pub fn more_action(mut self, a: RowAction) -> Self {
        self.more.push(a);
        self
    }
}

/// État courant d'un élément, mesuré sur le système réel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ItemState {
    /// Valeur actuelle (booléen, chaîne, nombre) ou `null`.
    #[serde(default)]
    pub value: Value,
    /// L'élément peut-il être modifié ou lancé maintenant ?
    #[serde(default = "yes")]
    pub available: bool,
    /// Pourquoi l'élément est indisponible, ou remarque utile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Ligne d'état courte (« Actif · port 22 »).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default)]
    pub health: Health,
    /// Options dynamiques d'un choix.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<ChoiceOption>>,
    /// Lignes d'une liste ou d'une information détaillée.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rows: Option<Vec<Row>>,
}

fn yes() -> bool {
    true
}

impl Default for ItemState {
    fn default() -> Self {
        Self {
            value: Value::Null,
            available: true,
            reason: None,
            detail: None,
            health: Health::Neutral,
            options: None,
            rows: None,
        }
    }
}

impl ItemState {
    pub fn value(v: impl Into<Value>) -> Self {
        Self { value: v.into(), ..Default::default() }
    }
    /// Élément indisponible, avec la raison affichée à l'utilisateur.
    pub fn unavailable(reason: impl Into<String>) -> Self {
        Self { available: false, reason: Some(reason.into()), ..Default::default() }
    }
    pub fn with_detail(mut self, d: impl Into<String>) -> Self {
        self.detail = Some(d.into());
        self
    }
    pub fn with_reason(mut self, r: impl Into<String>) -> Self {
        self.reason = Some(r.into());
        self
    }
    pub fn with_health(mut self, h: Health) -> Self {
        self.health = h;
        self
    }
    pub fn with_options(mut self, o: Vec<ChoiceOption>) -> Self {
        self.options = Some(o);
        self
    }
    pub fn with_rows(mut self, r: Vec<Row>) -> Self {
        self.rows = Some(r);
        self
    }
    pub fn locked(mut self, reason: impl Into<String>) -> Self {
        self.available = false;
        self.reason = Some(reason.into());
        self
    }
    pub fn as_bool(&self) -> Option<bool> {
        self.value.as_bool()
    }
}

/// État de tous les éléments d'un module (pour un contexte donné).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ModuleState {
    pub module: String,
    pub items: BTreeMap<String, ItemState>,
}

impl ModuleState {
    /// Fusionne l'état d'un autre contexte (système + utilisateur).
    pub fn merge(&mut self, other: ModuleState) {
        self.items.extend(other.items);
    }
}

/// Adapte une valeur venue de la ligne de commande au type du réglage : « 1 » et « 0 »
/// y sont lus comme « activé » et « désactivé », ce qui ne convient pas à un nombre.
pub fn coerce_value(kind: &ItemKind, value: Value) -> Value {
    match (kind, &value) {
        (ItemKind::Number { .. }, Value::Bool(b)) => serde_json::json!(if *b { 1 } else { 0 }),
        (ItemKind::Number { .. }, Value::String(t)) => t.trim().replace(',', ".").parse::<f64>().map(|n| serde_json::json!(n)).unwrap_or(value),
        (ItemKind::Toggle, Value::Number(n)) if n.as_f64() == Some(1.0) || n.as_f64() == Some(0.0) => Value::Bool(n.as_f64() == Some(1.0)),
        (ItemKind::Text { .. } | ItemKind::Choice { .. }, Value::Bool(b)) => Value::String(if *b { "1" } else { "0" }.into()),
        (ItemKind::Text { .. } | ItemKind::Choice { .. }, Value::Number(n)) => Value::String(n.to_string()),
        _ => value,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn item_roundtrip_flattens_kind() {
        let item = Item {
            id: "ssh".into(),
            title: "SSH".into(),
            subtitle: None,
            kind: ItemKind::Toggle,
            level: Level::Standard,
            scope: Scope::System,
            confirm_off: Some("Coupe les sessions".into()),
            confirm: None,
            packages: vec!["openssh-server".into()],
            keywords: vec![],
        };
        let json = serde_json::to_value(&item).unwrap();
        assert_eq!(json["type"], "toggle");
        assert_eq!(json["scope"], "system");
        let back: Item = serde_json::from_value(json).unwrap();
        assert_eq!(back, item);
    }

    #[test]
    fn state_defaults_to_available() {
        let s: ItemState = serde_json::from_str(r#"{"value":true}"#).unwrap();
        assert!(s.available);
        assert_eq!(s.as_bool(), Some(true));
    }

    #[test]
    fn action_kind_serializes_input() {
        let k = ItemKind::Action {
            label: "Partager".into(),
            input: Some(Input { kind: InputKind::Folder, prompt: "Dossier".into() }),
            destructive: false,
        };
        let v = serde_json::to_value(&k).unwrap();
        assert_eq!(v["input"]["kind"], "folder");
        assert!(k.is_action() && !k.is_settable());
    }
}

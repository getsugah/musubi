//! Modèle commun de Musubi.
//!
//! Ce crate ne dépend d'aucune interface graphique ni d'aucun bus : il décrit
//! les modules (schéma déclaratif), le protocole entre le moteur et les modules,
//! l'historique des modifications, les profils et la détection du système.
//! Toute interface (GTK, Qt, terminal, web) s'appuie sur ces types.

pub mod journal;
pub mod manifest;
pub mod paths;
pub mod profile;
pub mod runner;
pub mod protocol;
pub mod schema;
pub mod system;

pub use manifest::{ModuleEntry, ModuleKind, ModuleManifest, ModuleStatus};
pub use protocol::{Change, Event, Outcome};
pub use schema::{
    ChoiceOption, Health, Input, InputKind, Item, ItemKind, ItemState, Level, ModuleSchema,
    ModuleState, Row, RowAction, Scope, Section,
};
pub use system::SystemInfo;

/// Version du protocole module ↔ moteur. Incrémentée à chaque rupture.
pub const PROTOCOL_VERSION: u32 = 1;

/// Nom D-Bus du moteur système.
pub const BUS_NAME: &str = "org.musubi.Manager1";
/// Chemin de l'objet principal du moteur.
pub const OBJECT_PATH: &str = "/org/musubi/Manager1";

/// Actions polkit déclarées par Musubi.
pub mod polkit {
    /// Modifier un réglage du système ou lancer une action d'un module.
    pub const CONFIGURE: &str = "org.musubi.configure";
    /// Installer, désinstaller, activer ou désactiver un module.
    pub const MANAGE_MODULES: &str = "org.musubi.manage-modules";
}

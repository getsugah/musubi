//! Boîte à outils pour écrire un module Musubi.
//!
//! Un module déclare ses réglages (interrupteurs, choix, actions…), une sonde
//! qui mesure l'état réel du système et une fonction d'application. Le SDK
//! fournit le protocole, la vérification après modification, les sauvegardes
//! de fichiers et des aides pour les paquets, services et pare-feu.
//!
//! ```no_run
//! use musubi_sdk::prelude::*;
//!
//! fn main() {
//!     let mut m = Module::new("exemple");
//!     let mut s = m.section("base", "Réglages", "");
//!     s.toggle("trim", "Entretien des SSD", "Une fois par semaine")
//!         .probe(|_| ItemState::value(systemd::state("fstrim.timer").is_enabled()))
//!         .apply(|cx, v| {
//!             if v.as_bool() == Some(true) { systemd::enable_now(cx, "fstrim.timer")?; }
//!             else { systemd::disable_now(cx, "fstrim.timer")?; }
//!             Ok("Fait".into())
//!         });
//!     m.run();
//! }
//! ```

pub mod cmd;
pub mod files;
pub mod firewall;
mod module;
pub mod pkg;
pub mod systemd;

pub use module::{Caller, Ctx, ItemDef, Module, SectionBuilder, is_root, passwd_user};
pub use musubi_core as core;

pub mod prelude {
    pub use crate::module::{Caller, Ctx, Module};
    pub use crate::pkg::Packages;
    pub use crate::{cmd, files, firewall, pkg, systemd};
    pub use anyhow::{Context as _, Result, anyhow, bail};
    pub use musubi_core::protocol::Change;
    pub use musubi_core::schema::{ChoiceOption, Health, InputKind, ItemState, Row, RowAction};
    pub use musubi_core::system::{Family, PackageManager};
    pub use serde_json::{Value, json};
}

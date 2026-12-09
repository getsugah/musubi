//! Services systemd.

use crate::cmd;
use crate::module::Ctx;
use anyhow::{Result, bail};
use musubi_core::protocol::Change;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UnitState {
    pub load: String,
    pub active: String,
    pub sub: String,
    pub file_state: String,
}

impl UnitState {
    pub fn exists(&self) -> bool {
        !self.load.is_empty() && self.load != "not-found"
    }
    pub fn is_active(&self) -> bool {
        self.active == "active" || self.active == "reloading" || self.active == "activating"
    }
    pub fn is_enabled(&self) -> bool {
        matches!(self.file_state.as_str(), "enabled" | "enabled-runtime" | "alias" | "static" | "indirect" | "generated")
    }
    pub fn is_failed(&self) -> bool {
        self.active == "failed"
    }
}

/// État d'une unité (une seule commande `systemctl show`).
pub fn state(unit: &str) -> UnitState {
    let Some(out) = cmd::capture(
        "systemctl",
        &["show", "--property=LoadState,ActiveState,SubState,UnitFileState", "--", unit],
    ) else {
        return UnitState::default();
    };
    let mut s = UnitState::default();
    for line in out.lines() {
        match line.split_once('=') {
            Some(("LoadState", v)) => s.load = v.into(),
            Some(("ActiveState", v)) => s.active = v.into(),
            Some(("SubState", v)) => s.sub = v.into(),
            Some(("UnitFileState", v)) => s.file_state = v.into(),
            _ => {}
        }
    }
    s
}

pub fn exists(unit: &str) -> bool {
    state(unit).exists()
}

/// Première unité existante parmi des noms qui varient selon la distribution.
pub fn first_existing(units: &[&str]) -> Option<String> {
    units.iter().find(|u| exists(u)).map(|u| u.to_string())
}

pub fn available() -> bool {
    std::path::Path::new("/run/systemd/system").exists()
}

/// Démarre l'unité et l'active au démarrage.
pub fn enable_now(cx: &mut Ctx, unit: &str) -> Result<()> {
    cx.progress(format!("Démarrage de {unit}…"));
    cmd::check("systemctl", &["enable", "--now", "--", unit])?;
    let st = state(unit);
    if !st.is_active() {
        let log = cmd::capture("journalctl", &["-u", unit, "-n", "8", "--no-pager", "-q"]).unwrap_or_default();
        bail!("Le service {unit} n'a pas démarré ({}).\n{log}", st.active);
    }
    cx.record(Change::Unit { unit: unit.into(), enabled: true, active: true });
    Ok(())
}

/// Arrête l'unité et la désactive au démarrage. Sans effet si elle n'existe pas.
pub fn disable_now(cx: &mut Ctx, unit: &str) -> Result<()> {
    let st = state(unit);
    if !st.exists() {
        return Ok(());
    }
    cx.progress(format!("Arrêt de {unit}…"));
    if st.file_state == "static" || st.file_state == "indirect" {
        cmd::check("systemctl", &["stop", "--", unit])?;
    } else {
        cmd::check("systemctl", &["disable", "--now", "--", unit])?;
    }
    cx.record(Change::Unit { unit: unit.into(), enabled: false, active: false });
    Ok(())
}

pub fn restart(cx: &Ctx, unit: &str) -> Result<()> {
    cx.progress(format!("Redémarrage de {unit}…"));
    cmd::check("systemctl", &["restart", "--", unit]).map(|_| ())
}

pub fn reload_or_restart(cx: &Ctx, unit: &str) -> Result<()> {
    cx.progress(format!("Rechargement de {unit}…"));
    cmd::check("systemctl", &["reload-or-restart", "--", unit]).map(|_| ())
}

/// Description française de l'état.
pub fn describe(st: &UnitState) -> String {
    if !st.exists() {
        return "Non installé".into();
    }
    let run = match st.active.as_str() {
        "active" => "En marche",
        "activating" => "Démarrage…",
        "failed" => "En échec",
        "inactive" => "Arrêté",
        other => other,
    };
    let boot = if st.is_enabled() { "démarre avec l'ordinateur" } else { "ne démarre pas avec l'ordinateur" };
    format!("{run} · {boot}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unit_state_logic() {
        let s = UnitState { load: "loaded".into(), active: "active".into(), sub: "running".into(), file_state: "enabled".into() };
        assert!(s.exists() && s.is_active() && s.is_enabled());
        assert_eq!(describe(&s), "En marche · démarre avec l'ordinateur");
        let missing = UnitState { load: "not-found".into(), ..Default::default() };
        assert!(!missing.exists());
        assert_eq!(describe(&missing), "Non installé");
    }
}

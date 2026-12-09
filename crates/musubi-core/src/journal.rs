//! Historique des modifications, pour consultation et annulation.
//!
//! Format : un objet JSON par ligne (`history.jsonl`). Le moteur système tient
//! l'historique des réglages système (`/var/lib/musubi`), l'interface celui des
//! réglages personnels (`~/.local/state/musubi`).

use crate::protocol::Change;
use crate::schema::Scope;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Nombre maximal d'entrées conservées.
pub const MAX_ENTRIES: usize = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Operation {
    Apply,
    Run,
    Undo,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub id: String,
    /// Horodatage Unix (secondes).
    pub time: u64,
    pub scope: Scope,
    /// Utilisateur à l'origine de la modification.
    #[serde(default)]
    pub user: Option<String>,
    pub module: String,
    pub item: String,
    /// Intitulé de l'élément au moment de la modification.
    pub title: String,
    pub operation: Operation,
    /// Regroupement (« Profil Gaming »…).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default)]
    pub value: Value,
    #[serde(default)]
    pub previous: Value,
    pub ok: bool,
    pub message: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changes: Vec<Change>,
    /// Entrée annulée par une entrée ultérieure.
    #[serde(default)]
    pub undone: bool,
    /// Pour une annulation : entrée annulée.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undo_of: Option<String>,
}

impl HistoryEntry {
    /// Peut-on annuler cette entrée ? (réglage réussi, valeur précédente connue)
    pub fn undoable(&self) -> bool {
        self.ok && !self.undone && self.operation != Operation::Run && !self.previous.is_null() && self.previous != self.value
    }
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Identifiant unique d'entrée.
pub fn new_id() -> String {
    let d = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    format!("{:x}{:05x}{:04x}", d.as_secs(), d.subsec_micros() & 0xfffff, std::process::id() & 0xffff)
}

/// Durée écoulée en français (« il y a 5 min »).
pub fn relative_time(ts: u64) -> String {
    let n = now();
    if ts > n {
        return "à l'instant".into();
    }
    let s = n - ts;
    match s {
        0..=59 => "à l'instant".into(),
        60..=3599 => format!("il y a {} min", s / 60),
        3600..=86399 => format!("il y a {} h", s / 3600),
        86400..=172799 => "hier".into(),
        _ => format!("il y a {} jours", s / 86400),
    }
}

pub struct Journal {
    path: PathBuf,
}

impl Journal {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn append(&self, entry: &HistoryEntry) -> std::io::Result<()> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&self.path)?;
        writeln!(f, "{}", serde_json::to_string(entry).map_err(std::io::Error::other)?)?;
        drop(f);
        if self.count() > MAX_ENTRIES + MAX_ENTRIES / 10 {
            let mut all = self.read_all();
            let skip = all.len().saturating_sub(MAX_ENTRIES);
            all.drain(..skip);
            self.rewrite(&all)?;
        }
        Ok(())
    }

    fn count(&self) -> usize {
        std::fs::read_to_string(&self.path).map(|t| t.lines().count()).unwrap_or(0)
    }

    /// Toutes les entrées, de la plus ancienne à la plus récente.
    /// Les lignes illisibles sont ignorées.
    pub fn read_all(&self) -> Vec<HistoryEntry> {
        std::fs::read_to_string(&self.path)
            .map(|t| t.lines().filter_map(|l| serde_json::from_str(l).ok()).collect())
            .unwrap_or_default()
    }

    /// Les `limit` entrées les plus récentes, la plus récente en premier.
    pub fn recent(&self, limit: usize) -> Vec<HistoryEntry> {
        let mut all = self.read_all();
        all.reverse();
        all.truncate(limit);
        all
    }

    pub fn get(&self, id: &str) -> Option<HistoryEntry> {
        self.read_all().into_iter().find(|e| e.id == id)
    }

    pub fn mark_undone(&self, id: &str) -> std::io::Result<()> {
        let mut all = self.read_all();
        for e in all.iter_mut().filter(|e| e.id == id) {
            e.undone = true;
        }
        self.rewrite(&all)
    }

    fn rewrite(&self, entries: &[HistoryEntry]) -> std::io::Result<()> {
        let tmp = self.path.with_extension("jsonl.tmp");
        let mut text = String::new();
        for e in entries {
            text.push_str(&serde_json::to_string(e).map_err(std::io::Error::other)?);
            text.push('\n');
        }
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, &self.path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, value: bool) -> HistoryEntry {
        HistoryEntry {
            id: id.into(),
            time: now(),
            scope: Scope::System,
            user: Some("marie".into()),
            module: "tsunagu".into(),
            item: "ssh".into(),
            title: "SSH".into(),
            operation: Operation::Apply,
            group: None,
            value: Value::Bool(value),
            previous: Value::Bool(!value),
            ok: true,
            message: "ok".into(),
            changes: vec![],
            undone: false,
            undo_of: None,
        }
    }

    #[test]
    fn append_read_and_undo() {
        let dir = tempfile::tempdir().unwrap();
        let j = Journal::new(dir.path().join("sub/history.jsonl"));
        j.append(&entry("a", true)).unwrap();
        j.append(&entry("b", false)).unwrap();
        let recent = j.recent(10);
        assert_eq!(recent.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["b", "a"]);
        assert!(recent[0].undoable());
        j.mark_undone("a").unwrap();
        assert!(!j.get("a").unwrap().undoable());
        assert!(j.get("b").unwrap().undoable());
    }

    #[test]
    fn journal_is_trimmed() {
        let dir = tempfile::tempdir().unwrap();
        let j = Journal::new(dir.path().join("h.jsonl"));
        for i in 0..(MAX_ENTRIES + MAX_ENTRIES / 10 + 2) {
            j.append(&entry(&i.to_string(), true)).unwrap();
        }
        assert!(j.read_all().len() <= MAX_ENTRIES + 1);
        assert_eq!(j.recent(1)[0].id, (MAX_ENTRIES + MAX_ENTRIES / 10 + 1).to_string());
    }

    #[test]
    fn ids_are_unique_enough() {
        let a = new_id();
        std::thread::sleep(std::time::Duration::from_micros(5));
        assert_ne!(a, new_id());
    }
}

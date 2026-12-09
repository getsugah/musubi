//! Bibliothèque cliente de Musubi.
//!
//! Point d'entrée unique pour toute interface (GTK, terminal, Qt via D-Bus) :
//! - réglages système : transmis au moteur `musubid` (bus système, polkit) ;
//! - réglages personnels : exécutés directement avec les droits de l'utilisateur ;
//! - historique fusionné, annulation, profils, applications intégrées.
//!
//! Sans moteur joignable, la lecture fonctionne en mode local (les modules sont
//! lancés avec les droits de l'utilisateur) ; seules les modifications système
//! sont alors impossibles.
//!
//! Les fonctions sont `async` et ne dépendent d'aucun exécuteur particulier
//! (boucle GLib, `zbus::block_on`…).

use futures_util::StreamExt;
use musubi_core::journal::{HistoryEntry, Journal, Operation, new_id, now};
use musubi_core::manifest::{self, AppSpec, ModuleEntry, ModuleKind, ModuleManifest, ModuleStatus};
use musubi_core::profile::{self, Profile};
use musubi_core::protocol::{Event, Outcome};
use musubi_core::runner::{self, Env};
use musubi_core::schema::{InputKind, ItemKind, ModuleSchema, ModuleState, Scope};
use musubi_core::system::SystemInfo;
use musubi_core::{BUS_NAME, OBJECT_PATH, paths};
use serde_json::Value;
use std::path::PathBuf;
use std::time::Duration;

pub use musubi_core;

#[zbus::proxy(interface = "org.musubi.Manager1", default_service = "org.musubi.Manager1", default_path = "/org/musubi/Manager1")]
pub trait Manager {
    fn version(&self) -> zbus::Result<String>;
    fn system_info(&self) -> zbus::Result<String>;
    fn list_modules(&self) -> zbus::Result<String>;
    fn describe(&self, module: &str) -> zbus::Result<String>;
    fn get_state(&self, module: &str) -> zbus::Result<String>;
    fn history(&self, limit: u32) -> zbus::Result<String>;
    fn apply(&self, module: &str, item: &str, value: &str, label: &str) -> zbus::Result<String>;
    fn run_action(&self, module: &str, item: &str, input: &str, label: &str) -> zbus::Result<String>;
    fn undo(&self, entry: &str) -> zbus::Result<String>;
    fn set_module_enabled(&self, module: &str, enabled: bool) -> zbus::Result<String>;
    fn install_module(&self, module: &str) -> zbus::Result<String>;
    fn remove_module(&self, module: &str) -> zbus::Result<String>;
    #[zbus(signal)]
    fn job_event(&self, job: &str, event: &str) -> zbus::Result<()>;
}

/// Opération sur un module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModuleOp {
    Enable,
    Disable,
    Install,
    Remove,
}

/// Erreur lisible par l'utilisateur.
#[derive(Debug, Clone)]
pub struct Error(pub String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

impl From<zbus::Error> for Error {
    fn from(e: zbus::Error) -> Self {
        match e {
            zbus::Error::MethodError(_, Some(msg), _) => Error(msg),
            zbus::Error::FDO(f) => Error(f.to_string()),
            other => Error(other.to_string()),
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// Exécute `f` dans un fil dédié (processus des modules) sans bloquer l'interface.
pub async fn off_thread<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = async_channel::bounded(1);
    std::thread::spawn(move || {
        let _ = tx.send_blocking(f());
    });
    rx.recv().await.expect("fil de travail interrompu")
}

#[derive(Clone)]
pub struct Musubi {
    proxy: Option<ManagerProxy<'static>>,
    daemon_error: Option<String>,
}

impl Musubi {
    /// Se connecte au moteur (bus système, ou bus de session si
    /// `MUSUBI_BUS=session`). Ne renvoie jamais d'erreur : sans moteur, le
    /// client passe en mode local.
    pub async fn connect() -> Self {
        let session = std::env::var("MUSUBI_BUS").is_ok_and(|v| v == "session");
        let res: zbus::Result<ManagerProxy<'static>> = async {
            let conn = if session { zbus::Connection::session().await? } else { zbus::Connection::system().await? };
            let proxy = ManagerProxy::builder(&conn).destination(BUS_NAME)?.path(OBJECT_PATH)?.build().await?;
            proxy.version().await?;
            Ok(proxy)
        }
        .await;
        match res {
            Ok(p) => Musubi { proxy: Some(p), daemon_error: None },
            Err(e) => Musubi { proxy: None, daemon_error: Some(Error::from(e).0) },
        }
    }

    /// Le moteur système est-il joignable ?
    pub fn connected(&self) -> bool {
        self.proxy.is_some()
    }

    /// Raison de l'absence du moteur.
    pub fn daemon_error(&self) -> Option<&str> {
        self.daemon_error.as_deref()
    }

    fn proxy(&self) -> Result<&ManagerProxy<'static>> {
        self.proxy.as_ref().ok_or_else(|| {
            Error(format!(
                "Le moteur système de Musubi est injoignable : les réglages système ne peuvent pas être modifiés.{}",
                self.daemon_error.as_ref().map(|e| format!(" ({e})")).unwrap_or_default()
            ))
        })
    }

    pub async fn daemon_version(&self) -> Option<String> {
        self.proxy.as_ref()?.version().await.ok()
    }

    /// Description du système, complétée par la session courante.
    pub async fn system_info(&self) -> SystemInfo {
        let mut info = match &self.proxy {
            Some(p) => match p.system_info().await.ok().and_then(|t| serde_json::from_str(&t).ok()) {
                Some(i) => i,
                None => off_thread(|| SystemInfo::detect_from(std::path::Path::new("/"))).await,
            },
            None => off_thread(|| SystemInfo::detect_from(std::path::Path::new("/"))).await,
        };
        info.detect_session();
        info
    }

    /// Modules installés et disponibles ; les applications intégrées sont
    /// recherchées dans la session de l'utilisateur.
    pub async fn modules(&self) -> Vec<ModuleEntry> {
        let mut list: Vec<ModuleEntry> = match &self.proxy {
            Some(p) => p.list_modules().await.ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default(),
            None => manifest::load_dir(&paths::modules_dir())
                .0
                .into_iter()
                .map(|m| ModuleEntry {
                    broken: match m.kind() {
                        ModuleKind::Native(b) if paths::find_backend(&b.exec).is_none() => Some(format!("Exécutable introuvable : {}", b.exec)),
                        _ => None,
                    },
                    manifest: m,
                    status: ModuleStatus::Installed,
                    reinstallable: false,
                    app_path: None,
                })
                .collect(),
        };
        for e in &mut list {
            if let ModuleKind::App(app) = e.manifest.kind() {
                e.app_path = find_app(app).map(|p| p.to_string_lossy().into_owned());
            }
        }
        list
    }

    fn backend(m: &ModuleManifest) -> Result<PathBuf> {
        match m.kind() {
            ModuleKind::Native(b) => paths::find_backend(&b.exec).ok_or_else(|| Error(format!("Exécutable du module introuvable : {}", b.exec))),
            _ => Err(Error(format!("{} est une application intégrée, pas un module de réglages.", m.name))),
        }
    }

    /// Schéma d'un module (lu directement dans l'exécutable du module).
    pub async fn describe(&self, m: &ModuleManifest) -> Result<ModuleSchema> {
        let local = Self::backend(m);
        match local {
            Ok(exec) => {
                let out = off_thread(move || runner::query(&exec, &["describe"], &user_env(), Duration::from_secs(10))).await.map_err(Error)?;
                serde_json::from_str(&out).map_err(|e| Error(format!("Schéma illisible : {e}")))
            }
            Err(e) => {
                let p = self.proxy.as_ref().ok_or(e)?;
                serde_json::from_str(&p.describe(&m.id).await?).map_err(|e| Error(format!("Schéma illisible : {e}")))
            }
        }
    }

    /// État complet d'un module : éléments système (moteur) et personnels (local),
    /// mesurés en parallèle.
    pub async fn state(&self, m: &ModuleManifest) -> Result<ModuleState> {
        let exec = Self::backend(m).ok();
        let user = {
            let exec = exec.clone();
            async move {
                match exec {
                    Some(exec) => off_thread(move || runner::query(&exec, &["state", "--scope", "user"], &user_env(), Duration::from_secs(30))).await,
                    None => Ok(String::new()),
                }
            }
        };
        let system = async {
            match &self.proxy {
                Some(p) => p.get_state(&m.id).await.map_err(|e| Error::from(e).0),
                None => match exec.clone() {
                    // Mode local : mesure avec les droits de l'utilisateur
                    Some(exec) => off_thread(move || runner::query(&exec, &["state", "--scope", "system"], &user_env(), Duration::from_secs(30))).await,
                    None => Err("Module introuvable".into()),
                },
            }
        };
        let (user, system) = futures_util::future::join(user, system).await;
        let mut state = ModuleState { module: m.id.clone(), ..Default::default() };
        let mut errors = Vec::new();
        for part in [system, user] {
            match part {
                Ok(t) if t.trim().is_empty() => {}
                Ok(t) => match serde_json::from_str::<ModuleState>(&t) {
                    Ok(s) => state.merge(s),
                    Err(e) => errors.push(format!("État illisible : {e}")),
                },
                Err(e) => errors.push(e),
            }
        }
        if state.items.is_empty() && !errors.is_empty() {
            return Err(Error(errors.join("\n")));
        }
        Ok(state)
    }

    /// Applique une valeur (ou lance une action) et suit l'avancement.
    #[allow(clippy::too_many_arguments)]
    pub async fn execute(
        &self,
        m: &ModuleManifest,
        schema: &ModuleSchema,
        item: &str,
        value: Value,
        action: bool,
        label: &str,
        on_progress: impl FnMut(&str, Option<f64>),
    ) -> Result<Outcome> {
        let def = schema.item(item).ok_or_else(|| Error(format!("Élément inconnu : {item}")))?;
        if def.scope == Scope::User {
            return self.execute_user(m, schema, item, value, action, label, None, on_progress).await;
        }
        let p = self.proxy()?;
        let input = value.to_string();
        let job_events = p.receive_job_event().await?;
        let job = if action { p.run_action(&m.id, item, &input, label).await? } else { p.apply(&m.id, item, &input, label).await? };
        Ok(follow(job_events, job, on_progress).await)
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_user(
        &self,
        m: &ModuleManifest,
        schema: &ModuleSchema,
        item: &str,
        value: Value,
        action: bool,
        label: &str,
        undo_of: Option<String>,
        mut on_progress: impl FnMut(&str, Option<f64>),
    ) -> Result<Outcome> {
        let def = schema.item(item).ok_or_else(|| Error(format!("Élément inconnu : {item}")))?.clone();
        let exec = Self::backend(m)?;
        let job_id = new_id();
        let backup = paths::user_state_dir().join("backups").join(&job_id);
        let env = Env { caller_uid: None, backup_dir: Some(backup.to_string_lossy().into_owned()), inherit: true };
        let input = match (&value, action) {
            (Value::Null, true) => None,
            (Value::String(s), true) => Some(s.clone()),
            (v, _) => Some(v.to_string()),
        };
        let verb = if action { "run" } else { "apply" };
        let item_s = item.to_string();
        let (tx, rx) = async_channel::unbounded::<Event>();
        let handle = off_thread(move || {
            let args: Vec<&str> = if input.is_some() { vec![verb, &item_s, "-"] } else { vec![verb, &item_s] };
            runner::execute(&exec, &args, input.as_deref(), &env, |e| {
                let _ = tx.send_blocking(e.clone());
            })
        });
        futures_util::pin_mut!(handle);
        let outcome = loop {
            let next = futures_util::future::select(Box::pin(rx.recv()), &mut handle).await;
            match next {
                futures_util::future::Either::Left((Ok(Event::Progress { message, fraction }), _)) => on_progress(&message, fraction),
                futures_util::future::Either::Left((Ok(_), _)) => {}
                // Canal fermé : le module a terminé, il ne reste que le résultat
                futures_util::future::Either::Left((Err(_), _)) => break (&mut handle).await,
                futures_util::future::Either::Right((o, _)) => break o,
            }
        };
        while let Ok(Event::Progress { message, fraction }) = rx.try_recv() {
            on_progress(&message, fraction);
        }
        let _ = std::fs::remove_dir(&backup);
        let secret = matches!(&def.kind, ItemKind::Action { input: Some(i), .. } if i.kind == InputKind::Password);
        let entry = HistoryEntry {
            id: job_id,
            time: now(),
            scope: Scope::User,
            user: std::env::var("USER").ok(),
            module: m.id.clone(),
            item: item.to_string(),
            title: def.title.clone(),
            operation: if undo_of.is_some() { Operation::Undo } else if action { Operation::Run } else { Operation::Apply },
            group: (!label.is_empty()).then(|| label.to_string()),
            value: if secret { Value::String("••••••".into()) } else { value },
            previous: outcome.previous.clone(),
            ok: outcome.ok,
            message: outcome.message.clone(),
            changes: outcome.changes.clone(),
            undone: false,
            undo_of,
        };
        let _ = user_journal().append(&entry);
        Ok(outcome)
    }

    /// Historique système et personnel fusionné, le plus récent en premier.
    pub async fn history(&self, limit: usize) -> Vec<HistoryEntry> {
        let mut all: Vec<HistoryEntry> = match &self.proxy {
            Some(p) => p.history(limit as u32).await.ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default(),
            None => vec![],
        };
        all.extend(user_journal().recent(limit));
        all.sort_by(|a, b| b.time.cmp(&a.time).then(b.id.cmp(&a.id)));
        all.truncate(limit);
        all
    }

    /// Annule une entrée de l'historique.
    pub async fn undo(&self, entry: &HistoryEntry, on_progress: impl FnMut(&str, Option<f64>)) -> Result<Outcome> {
        if !entry.undoable() {
            return Err(Error("Cette modification ne peut pas être annulée.".into()));
        }
        if entry.scope == Scope::User {
            let m = manifest::load_dir(&paths::modules_dir())
                .0
                .into_iter()
                .find(|m| m.id == entry.module)
                .ok_or_else(|| Error(format!("Module « {} » introuvable.", entry.module)))?;
            let schema = self.describe(&m).await?;
            let o = self
                .execute_user(&m, &schema, &entry.item, entry.previous.clone(), false, &format!("Annulation : {}", entry.title), Some(entry.id.clone()), on_progress)
                .await?;
            if o.ok {
                let _ = user_journal().mark_undone(&entry.id);
            }
            return Ok(o);
        }
        let p = self.proxy()?;
        let events = p.receive_job_event().await?;
        let job = p.undo(&entry.id).await?;
        Ok(follow(events, job, on_progress).await)
    }

    /// Installe, désinstalle, affiche ou masque un module.
    pub async fn module_op(&self, id: &str, op: ModuleOp) -> Result<Outcome> {
        let p = self.proxy()?;
        let events = p.receive_job_event().await?;
        let job = match op {
            ModuleOp::Enable => p.set_module_enabled(id, true).await?,
            ModuleOp::Disable => p.set_module_enabled(id, false).await?,
            ModuleOp::Install => p.install_module(id).await?,
            ModuleOp::Remove => p.remove_module(id).await?,
        };
        Ok(follow(events, job, |_, _| {}).await)
    }
}

/// Attend les événements d'une tâche du moteur jusqu'au résultat.
async fn follow(mut events: JobEventStream, job: String, mut on_progress: impl FnMut(&str, Option<f64>)) -> Outcome {
    while let Some(sig) = events.next().await {
        let Ok(args) = sig.args() else { continue };
        if args.job() != &job {
            continue;
        }
        match serde_json::from_str::<Event>(args.event()) {
            Ok(Event::Progress { message, fraction }) => on_progress(&message, fraction),
            Ok(Event::Result(o)) => return o,
            Err(_) => {}
        }
    }
    Outcome::failure("Connexion au moteur interrompue.", None)
}

fn user_env() -> Env {
    Env { caller_uid: None, backup_dir: None, inherit: true }
}

fn user_journal() -> Journal {
    Journal::new(paths::user_state_dir().join("history.jsonl"))
}

/// Profils d'utilisation fournis par Musubi.
pub fn profiles() -> Vec<Profile> {
    profile::load_dir(&paths::profiles_dir()).0
}

/// Cherche l'exécutable d'une application intégrée.
pub fn find_app(app: &AppSpec) -> Option<PathBuf> {
    if let Some(p) = app.exec.iter().find_map(|e| paths::which(e)) {
        return Some(p);
    }
    let home = paths::home_dir();
    let dirs = ["Applications", "AppImages", "Apps", ".local/bin", "bin", "Téléchargements", "Downloads"];
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    for d in dirs {
        let Ok(rd) = std::fs::read_dir(home.join(d)) else { continue };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if app.appimage.iter().any(|pat| glob_match(pat, &name)) {
                let t = e.metadata().and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH);
                if best.as_ref().is_none_or(|(bt, _)| t > *bt) {
                    best = Some((t, e.path()));
                }
            }
        }
    }
    best.map(|(_, p)| p)
}

/// Motif simple avec `*` (insensible à la casse).
pub fn glob_match(pattern: &str, name: &str) -> bool {
    let (p, n) = (pattern.to_lowercase(), name.to_lowercase());
    let parts: Vec<&str> = p.split('*').collect();
    if parts.len() == 1 {
        return p == n;
    }
    let mut pos = 0;
    for (i, part) in parts.iter().enumerate() {
        if part.is_empty() {
            continue;
        }
        if i == 0 {
            if !n.starts_with(part) {
                return false;
            }
            pos = part.len();
        } else if i == parts.len() - 1 {
            return n.len() >= pos + part.len() && n.ends_with(part);
        } else {
            match n[pos..].find(part) {
                Some(f) => pos += f + part.len(),
                None => return false,
            }
        }
    }
    true
}

/// Lance une application intégrée, détachée de Musubi.
pub fn launch_app(path: &str) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let p = std::path::Path::new(path);
    if p.metadata().is_ok_and(|m| m.permissions().mode() & 0o111 == 0) {
        return Err(Error(format!("{path} n'est pas exécutable (chmod +x).")));
    }
    std::process::Command::new(path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| Error(format!("Lancement impossible : {e}")))
}

/// Notification native du bureau (org.freedesktop.Notifications).
pub async fn notify(summary: &str, body: &str) -> Result<()> {
    let conn = zbus::Connection::session().await?;
    let hints: std::collections::HashMap<&str, zbus::zvariant::Value<'_>> = std::collections::HashMap::new();
    conn.call_method(
        Some("org.freedesktop.Notifications"),
        "/org/freedesktop/Notifications",
        Some("org.freedesktop.Notifications"),
        "Notify",
        &("Musubi", 0u32, "org.musubi.Musubi", summary, body, Vec::<&str>::new(), hints, 5000i32),
    )
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glob() {
        assert!(glob_match("GameShift*.AppImage", "GameShift-0.5.0-x86_64.AppImage"));
        assert!(glob_match("hashi*.appimage", "Hashi-0.1.0-x86_64.AppImage"));
        assert!(!glob_match("GameShift*.AppImage", "GameShift.tar.gz"));
        assert!(glob_match("*", "x"));
        assert!(glob_match("exact", "Exact"));
    }
}

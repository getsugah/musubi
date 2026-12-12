//! musubid : moteur système de Musubi.
//!
//! Service D-Bus `org.musubi.Manager1` sur le bus système, lancé à la demande
//! (activation D-Bus/systemd) et arrêté après inactivité. Il exécute les
//! éléments « système » des modules avec les droits root, après autorisation
//! polkit, tient l'historique et permet l'annulation. Les lectures ne
//! demandent aucune autorisation.
//!
//! `musubid --session` : mode développement sur le bus de session, sans polkit.

use musubi_core::runner as backend;
mod registry;

use musubi_core::journal::{HistoryEntry, Journal, Operation, new_id, now};
use musubi_core::protocol::{Event, Outcome};
use musubi_core::schema::{InputKind, ItemKind, ModuleSchema, Scope};
use musubi_core::system::SystemInfo;
use musubi_core::{BUS_NAME, OBJECT_PATH, polkit};
use registry::{Dirs, Registry};
use serde_json::Value;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};
use zbus::object_server::SignalEmitter;
use zbus::{Connection, fdo, interface, message::Header};

const VERSION: &str = env!("CARGO_PKG_VERSION");

struct Shared {
    session: bool,
    registry: Registry,
    /// Une seule modification à la fois (verrous des gestionnaires de paquets).
    job_lock: Mutex<()>,
    active_jobs: AtomicUsize,
    last_activity: Mutex<Instant>,
    schemas: Mutex<HashMap<String, (SystemTime, ModuleSchema)>>,
}

impl Shared {
    fn touch(&self) {
        *self.last_activity.lock().unwrap() = Instant::now();
    }

    fn journal(&self) -> Journal {
        Journal::new(self.registry.dirs.state.join("history.jsonl"))
    }

    fn env(&self, uid: Option<u32>, backup_dir: Option<String>) -> backend::Env {
        backend::Env { caller_uid: uid, backup_dir, inherit: self.session }
    }

    fn native(&self, module: &str) -> Result<(musubi_core::ModuleManifest, PathBuf), String> {
        let m = self.registry.find(module).ok_or_else(|| format!("Module « {module} » non installé."))?;
        if !self.registry.is_enabled(module) {
            return Err(format!("Le module {} est désactivé.", m.name));
        }
        let exec = self.registry.backend(&m).ok_or_else(|| format!("{} n'a pas d'exécutable de module.", m.name))?;
        Ok((m, exec))
    }

    /// Le schéma du module a changé (appareils détectés) : il sera relu.
    fn forget_schema(&self, module: &str) {
        self.schemas.lock().unwrap().remove(module);
    }

    fn schema(&self, module: &str) -> Result<ModuleSchema, String> {
        let (_, exec) = self.native(module)?;
        let mtime = exec.metadata().and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
        if let Some((t, s)) = self.schemas.lock().unwrap().get(module)
            && *t == mtime {
                return Ok(s.clone());
            }
        let out = backend::query(&exec, &["describe"], &self.env(None, None), Duration::from_secs(10))?;
        let schema: ModuleSchema = serde_json::from_str(&out).map_err(|e| format!("Schéma illisible : {e}"))?;
        self.schemas.lock().unwrap().insert(module.to_string(), (mtime, schema.clone()));
        Ok(schema)
    }
}

/// Exécute `f` dans un fil dédié sans bloquer le service D-Bus.
async fn off_thread<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = async_channel::bounded(1);
    std::thread::spawn(move || {
        let _ = tx.send_blocking(f());
    });
    rx.recv().await.expect("fil de travail interrompu")
}

fn sender_of(hdr: &Header<'_>) -> fdo::Result<String> {
    hdr.sender().map(|s| s.to_string()).ok_or_else(|| fdo::Error::AccessDenied("Expéditeur inconnu".into()))
}

async fn caller_uid(conn: &Connection, sender: &str) -> Option<u32> {
    let proxy = fdo::DBusProxy::new(conn).await.ok()?;
    let name = zbus::names::BusName::try_from(sender).ok()?;
    proxy.get_connection_unix_user(name).await.ok()
}

fn user_name(uid: u32) -> Option<String> {
    let text = std::fs::read_to_string("/etc/passwd").ok()?;
    text.lines().find_map(|l| {
        let f: Vec<&str> = l.split(':').collect();
        (f.len() > 2 && f[2].parse::<u32>().ok() == Some(uid)).then(|| f[0].to_string())
    })
}

/// Demande à polkit si l'expéditeur peut effectuer l'action (avec dialogue
/// d'authentification si nécessaire).
async fn authorize(conn: &Connection, sender: &str, action: &str) -> Result<(), String> {
    use zbus::zvariant::Value as V;
    let subject: (&str, HashMap<&str, V<'_>>) = ("system-bus-name", HashMap::from([("name", V::from(sender))]));
    let details: HashMap<&str, &str> = HashMap::new();
    let reply = conn
        .call_method(
            Some("org.freedesktop.PolicyKit1"),
            "/org/freedesktop/PolicyKit1/Authority",
            Some("org.freedesktop.PolicyKit1.Authority"),
            "CheckAuthorization",
            &(subject, action, details, 1u32, ""),
        )
        .await
        .map_err(|e| format!("polkit injoignable : {e}"))?;
    let (authorized, _challenge, _details): (bool, bool, HashMap<String, String>) =
        reply.body().deserialize().map_err(|e| format!("Réponse polkit illisible : {e}"))?;
    if authorized { Ok(()) } else { Err("Autorisation refusée ou annulée.".into()) }
}

enum Job {
    Apply { module: String, item: String, value: Value, label: String, action: bool },
    Undo { entry: String },
    SetEnabled { module: String, enabled: bool },
    Install { module: String },
    Remove { module: String },
}

impl Job {
    fn polkit_action(&self) -> &'static str {
        match self {
            Job::Apply { .. } | Job::Undo { .. } => polkit::CONFIGURE,
            _ => polkit::MANAGE_MODULES,
        }
    }
}

struct Manager {
    shared: Arc<Shared>,
}

impl Manager {
    fn spawn(&self, conn: &Connection, sender: String, job: Job) -> String {
        let id = new_id();
        let shared = self.shared.clone();
        let conn = conn.clone();
        let job_id = id.clone();
        shared.active_jobs.fetch_add(1, Ordering::SeqCst);
        shared.touch();
        std::thread::spawn(move || {
            let emitter = SignalEmitter::new(&conn, OBJECT_PATH).expect("chemin d'objet valide");
            let emit = |e: &Event| {
                let _ = zbus::block_on(Manager::job_event(&emitter, &job_id, &e.to_line()));
            };
            let uid = zbus::block_on(caller_uid(&conn, &sender));
            let auth = if shared.session { Ok(()) } else { zbus::block_on(authorize(&conn, &sender, job.polkit_action())) };
            let outcome = match auth {
                Err(e) => Outcome::failure(
                    e,
                    Some("Musubi demande le mot de passe d'un administrateur via polkit. Sans session graphique (SSH, console), aucun agent d'authentification ne peut le demander : utilisez « sudo musubictl … » ou lancez « pkttyagent » dans un autre terminal.".into()),
                ),
                Ok(()) => {
                    let guard = match shared.job_lock.try_lock() {
                        Ok(g) => g,
                        Err(_) => {
                            emit(&Event::Progress { message: "En attente de la fin d'une autre opération…".into(), fraction: None });
                            shared.job_lock.lock().unwrap_or_else(|p| p.into_inner())
                        }
                    };
                    let o = run_job(&shared, &job_id, job, uid, &emit);
                    drop(guard);
                    o
                }
            };
            emit(&Event::Result(outcome));
            shared.active_jobs.fetch_sub(1, Ordering::SeqCst);
            shared.touch();
        });
        id
    }
}

fn run_job(shared: &Shared, job_id: &str, job: Job, uid: Option<u32>, emit: &dyn Fn(&Event)) -> Outcome {
    let reg = &shared.registry;
    let module_op = |r: Result<String, String>| match r {
        Ok(m) => Outcome::success(m),
        Err(e) => Outcome::failure(e, None),
    };
    match job {
        Job::Apply { module, item, value, label, action } => {
            let group = (!label.is_empty()).then_some(label);
            apply(shared, job_id, &module, &item, value, action, uid, group, None, emit)
        }
        Job::Undo { entry } => {
            let journal = shared.journal();
            let Some(e) = journal.get(&entry) else { return Outcome::failure("Entrée d'historique introuvable.", None) };
            if !e.undoable() {
                return Outcome::failure("Cette modification ne peut pas être annulée.", None);
            }
            let o = apply(shared, job_id, &e.module, &e.item, e.previous.clone(), false, uid, Some(format!("Annulation : {}", e.title)), Some(e.id.clone()), emit);
            if o.ok {
                let _ = journal.mark_undone(&e.id);
            }
            o
        }
        Job::SetEnabled { module, enabled } => module_op(reg.set_enabled(&module, enabled)),
        Job::Install { module } => module_op(reg.install(&module)),
        Job::Remove { module } => {
            shared.schemas.lock().unwrap().remove(&module);
            module_op(reg.remove(&module))
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn apply(
    shared: &Shared,
    job_id: &str,
    module: &str,
    item: &str,
    value: Value,
    action: bool,
    uid: Option<u32>,
    group: Option<String>,
    undo_of: Option<String>,
    emit: &dyn Fn(&Event),
) -> Outcome {
    let (_, exec) = match shared.native(module) {
        Ok(x) => x,
        Err(e) => return Outcome::failure(e, None),
    };
    let mut schema = match shared.schema(module) {
        Ok(s) => s,
        Err(e) => return Outcome::failure(e, None),
    };
    if schema.item(item).is_none() {
        shared.forget_schema(module);
        schema = match shared.schema(module) {
            Ok(s) => s,
            Err(e) => return Outcome::failure(e, None),
        };
    }
    let Some(def) = schema.item(item).cloned() else {
        return Outcome::failure(format!("Élément inconnu : {item}"), None);
    };
    // « 1 » saisi en ligne de commande pour un nombre : enregistré comme 1, pas « activé »
    let value = if action { value } else { musubi_core::schema::coerce_value(&def.kind, value) };
    if def.scope == Scope::User {
        return Outcome::failure("Réglage personnel : il s'applique depuis la session de l'utilisateur, pas par le moteur système.", None);
    }
    let secret = matches!(&def.kind, ItemKind::Action { input: Some(i), .. } if i.kind == InputKind::Password);
    let backup_dir = shared.registry.dirs.state.join("backups").join(job_id);
    let env = shared.env(uid, Some(backup_dir.to_string_lossy().into_owned()));
    let verb = if action { "run" } else { "apply" };
    let input = match (&value, action) {
        (Value::Null, true) => None,
        (Value::String(s), true) => Some(s.clone()),
        (v, _) => Some(v.to_string()),
    };
    let args: Vec<&str> = if input.is_some() { vec![verb, item, "-"] } else { vec![verb, item] };
    let outcome = backend::execute(&exec, &args, input.as_deref(), &env, |e| emit(e));
    if outcome.reload {
        shared.forget_schema(module);
    }
    // Dossier de sauvegarde vide : inutile
    let _ = std::fs::remove_dir(&backup_dir);

    let entry = HistoryEntry {
        id: job_id.to_string(),
        time: now(),
        scope: Scope::System,
        user: uid.and_then(user_name),
        module: module.to_string(),
        item: item.to_string(),
        title: def.title.clone(),
        operation: if undo_of.is_some() { Operation::Undo } else if action { Operation::Run } else { Operation::Apply },
        group,
        value: if secret { Value::String("••••••".into()) } else { value },
        previous: outcome.previous.clone(),
        ok: outcome.ok,
        message: outcome.message.clone(),
        changes: outcome.changes.clone(),
        undone: false,
        undo_of,
    };
    if let Err(e) = shared.journal().append(&entry) {
        eprintln!("musubid : historique non enregistré : {e}");
    }
    outcome
}

#[interface(name = "org.musubi.Manager1")]
impl Manager {
    /// Version du moteur.
    async fn version(&self) -> String {
        self.shared.touch();
        VERSION.to_string()
    }

    /// Version du protocole des modules.
    #[zbus(property)]
    async fn protocol(&self) -> u32 {
        musubi_core::PROTOCOL_VERSION
    }

    /// Description du système (JSON `SystemInfo`).
    async fn system_info(&self) -> String {
        self.shared.touch();
        off_thread(|| serde_json::to_string(&SystemInfo::detect_from(std::path::Path::new("/"))).unwrap_or_default()).await
    }

    /// Modules installés et disponibles (JSON `[ModuleEntry]`).
    async fn list_modules(&self) -> String {
        self.shared.touch();
        serde_json::to_string(&self.shared.registry.entries()).unwrap_or_default()
    }

    /// Schéma d'un module (JSON `ModuleSchema`).
    async fn describe(&self, module: String) -> fdo::Result<String> {
        self.shared.touch();
        let shared = self.shared.clone();
        let s = off_thread(move || shared.schema(&module)).await.map_err(fdo::Error::Failed)?;
        Ok(serde_json::to_string(&s).unwrap_or_default())
    }

    /// État des éléments système d'un module (JSON `ModuleState`).
    async fn get_state(&self, module: String, #[zbus(header)] hdr: Header<'_>, #[zbus(connection)] conn: &Connection) -> fdo::Result<String> {
        self.shared.touch();
        let uid = match hdr.sender() {
            Some(s) => caller_uid(conn, s.as_str()).await,
            None => None,
        };
        let shared = self.shared.clone();
        off_thread(move || {
            let (_, exec) = shared.native(&module)?;
            backend::query(&exec, &["state", "--scope", "system"], &shared.env(uid, None), Duration::from_secs(30))
        })
        .await
        .map_err(fdo::Error::Failed)
    }

    /// Historique des modifications système, la plus récente en premier (JSON).
    async fn history(&self, limit: u32) -> String {
        self.shared.touch();
        serde_json::to_string(&self.shared.journal().recent(limit.clamp(1, 1000) as usize)).unwrap_or_default()
    }

    /// Applique une valeur (JSON) à un réglage. Renvoie l'identifiant de tâche ;
    /// l'avancement et le résultat arrivent par le signal `JobEvent`.
    async fn apply(
        &self,
        module: String,
        item: String,
        value: String,
        label: String,
        #[zbus(header)] hdr: Header<'_>,
        #[zbus(connection)] conn: &Connection,
    ) -> fdo::Result<String> {
        let value: Value = serde_json::from_str(&value).map_err(|e| fdo::Error::InvalidArgs(format!("Valeur JSON invalide : {e}")))?;
        Ok(self.spawn(conn, sender_of(&hdr)?, Job::Apply { module, item, value, label, action: false }))
    }

    /// Lance une action (saisie éventuelle en JSON, `null` sinon).
    async fn run_action(
        &self,
        module: String,
        item: String,
        input: String,
        label: String,
        #[zbus(header)] hdr: Header<'_>,
        #[zbus(connection)] conn: &Connection,
    ) -> fdo::Result<String> {
        let value: Value = serde_json::from_str(&input).map_err(|e| fdo::Error::InvalidArgs(format!("Saisie JSON invalide : {e}")))?;
        Ok(self.spawn(conn, sender_of(&hdr)?, Job::Apply { module, item, value, label, action: true }))
    }

    /// Annule une entrée de l'historique en rétablissant la valeur précédente.
    async fn undo(&self, entry: String, #[zbus(header)] hdr: Header<'_>, #[zbus(connection)] conn: &Connection) -> fdo::Result<String> {
        Ok(self.spawn(conn, sender_of(&hdr)?, Job::Undo { entry }))
    }

    /// Affiche ou masque un module installé.
    async fn set_module_enabled(
        &self,
        module: String,
        enabled: bool,
        #[zbus(header)] hdr: Header<'_>,
        #[zbus(connection)] conn: &Connection,
    ) -> fdo::Result<String> {
        Ok(self.spawn(conn, sender_of(&hdr)?, Job::SetEnabled { module, enabled }))
    }

    /// Installe un module depuis la réserve.
    async fn install_module(&self, module: String, #[zbus(header)] hdr: Header<'_>, #[zbus(connection)] conn: &Connection) -> fdo::Result<String> {
        Ok(self.spawn(conn, sender_of(&hdr)?, Job::Install { module }))
    }

    /// Désinstalle un module (il reste réinstallable depuis la réserve).
    async fn remove_module(&self, module: String, #[zbus(header)] hdr: Header<'_>, #[zbus(connection)] conn: &Connection) -> fdo::Result<String> {
        Ok(self.spawn(conn, sender_of(&hdr)?, Job::Remove { module }))
    }

    /// Avancement (`{"type":"progress",…}`) puis résultat (`{"type":"result",…}`) d'une tâche.
    #[zbus(signal)]
    async fn job_event(emitter: &SignalEmitter<'_>, job: &str, event: &str) -> zbus::Result<()>;
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--version") {
        println!("musubid {VERSION}");
        return;
    }
    let session = args.iter().any(|a| a == "--session");
    let idle: u64 = args
        .iter()
        .position(|a| a == "--idle-timeout")
        .and_then(|i| args.get(i + 1))
        .and_then(|v| v.parse().ok())
        .unwrap_or(300);

    let is_root = std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| s.lines().find(|l| l.starts_with("Uid:")).map(|l| l.split_whitespace().nth(2) == Some("0")))
        .unwrap_or(false);
    if !session && !is_root {
        eprintln!("musubid : le moteur système doit être lancé par root (ou avec --session en développement).");
        std::process::exit(1);
    }
    if !session {
        // Le moteur système ignore les redirections de dossiers prévues pour le développement.
        for v in ["MUSUBI_DATA_DIR", "MUSUBI_LIBEXEC_DIR", "MUSUBI_STATE_DIR", "MUSUBI_CONFIG_DIR"] {
            // SAFETY : programme mono-fil à ce stade.
            unsafe { std::env::remove_var(v) };
        }
    }
    let mut dirs = Dirs::installed();
    if session && std::env::var_os("MUSUBI_STATE_DIR").is_none() {
        dirs.state = musubi_core::paths::user_state_dir().join("dev-system");
    }
    if session && std::env::var_os("MUSUBI_CONFIG_DIR").is_none() {
        dirs.config = musubi_core::paths::user_config_dir().join("dev-system");
    }
    let shared = Arc::new(Shared {
        session,
        registry: Registry::new(dirs),
        job_lock: Mutex::new(()),
        active_jobs: AtomicUsize::new(0),
        last_activity: Mutex::new(Instant::now()),
        schemas: Mutex::new(HashMap::new()),
    });

    let manager = Manager { shared: shared.clone() };
    let conn = zbus::block_on(async {
        let builder = if session { zbus::connection::Builder::session()? } else { zbus::connection::Builder::system()? };
        builder.name(BUS_NAME)?.serve_at(OBJECT_PATH, manager)?.build().await
    });
    let _conn = match conn {
        Ok(c) => c,
        Err(e) => {
            eprintln!("musubid : connexion au bus impossible : {e}");
            std::process::exit(1);
        }
    };
    eprintln!(
        "musubid {VERSION} prêt sur le bus {} ({} module(s))",
        if session { "de session" } else { "système" },
        shared.registry.installed().len()
    );

    loop {
        std::thread::sleep(Duration::from_secs(5));
        if idle == 0 || shared.active_jobs.load(Ordering::SeqCst) > 0 {
            continue;
        }
        if shared.last_activity.lock().unwrap().elapsed() > Duration::from_secs(idle) {
            eprintln!("musubid : arrêt après {idle} s d'inactivité");
            break;
        }
    }
}

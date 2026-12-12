//! Définition d'un module et exécution du protocole.

use anyhow::{Result, bail};
use musubi_core::protocol::{Change, Event, Outcome, display_value};
use musubi_core::schema::*;
use musubi_core::system::{Family, PackageManager, SystemInfo};
use musubi_core::PROTOCOL_VERSION;
use serde_json::Value;
use std::io::{IsTerminal, Write};
use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::sync::Mutex;

pub type ProbeFn = Box<dyn Fn(&Ctx) -> ItemState + Send + Sync>;
pub type ApplyFn = Box<dyn Fn(&mut Ctx, &Value) -> Result<String> + Send + Sync>;

/// Utilisateur à l'origine de la demande.
#[derive(Debug, Clone)]
pub struct Caller {
    pub uid: u32,
    pub name: String,
    pub home: PathBuf,
}

/// Contexte transmis aux sondes et aux actions.
pub struct Ctx {
    pub sys: SystemInfo,
    pub scope: Scope,
    /// Utilisateur qui a fait la demande (renseigné par le moteur pour les
    /// éléments système, ou l'utilisateur courant pour les éléments personnels).
    pub caller: Option<Caller>,
    backup_dir: PathBuf,
    changes: Vec<Change>,
    rows: Option<Vec<Row>>,
    reload: bool,
    json: bool,
    out: Mutex<()>,
}

impl Ctx {
    fn new(scope: Scope, json: bool) -> Self {
        let caller = caller_from_env(scope);
        let backup_dir = std::env::var_os("MUSUBI_BACKUP_DIR").map(PathBuf::from).unwrap_or_else(|| {
            let base = if is_root() {
                musubi_core::paths::system_state_dir()
            } else {
                musubi_core::paths::user_state_dir()
            };
            base.join("backups").join(musubi_core::journal::new_id())
        });
        Ctx {
            sys: SystemInfo::detect(),
            scope,
            caller,
            backup_dir,
            changes: Vec::new(),
            rows: None,
            reload: false,
            json,
            out: Mutex::new(()),
        }
    }

    pub fn family(&self) -> Family {
        self.sys.family()
    }

    pub fn package_manager(&self) -> PackageManager {
        self.sys.package_manager()
    }

    /// Signale l'avancement à l'interface.
    pub fn progress(&self, message: impl Into<String>) {
        self.emit(&Event::Progress { message: message.into(), fraction: None });
    }

    pub fn progress_fraction(&self, message: impl Into<String>, fraction: f64) {
        self.emit(&Event::Progress { message: message.into(), fraction: Some(fraction.clamp(0.0, 1.0)) });
    }

    fn emit(&self, e: &Event) {
        let _g = self.out.lock();
        let mut out = std::io::stdout().lock();
        if self.json {
            let _ = writeln!(out, "{}", e.to_line());
        } else if let Event::Progress { message, fraction } = e {
            match fraction {
                Some(f) => {
                    let _ = writeln!(out, "  … {message} ({:.0} %)", f * 100.0);
                }
                None => {
                    let _ = writeln!(out, "  … {message}");
                }
            }
        }
        let _ = out.flush();
    }

    /// Enregistre une modification réalisée (historique, annulation).
    pub fn record(&mut self, change: Change) {
        self.changes.push(change);
    }

    /// Lignes renvoyées par une action.
    pub fn set_rows(&mut self, rows: Vec<Row>) {
        self.rows = Some(rows);
    }

    /// Le schéma du module a changé (appareils détectés) : l'interface le relira.
    pub fn request_reload(&mut self) {
        self.reload = true;
    }

    /// Dossier où sont conservées les versions précédentes des fichiers modifiés.
    pub fn backup_dir(&self) -> &PathBuf {
        &self.backup_dir
    }

    /// Utilisateur à l'origine de la demande, ou erreur explicite.
    pub fn require_caller(&self) -> Result<&Caller> {
        match &self.caller {
            Some(c) => Ok(c),
            None => bail!("Utilisateur à l'origine de la demande inconnu."),
        }
    }
}

pub fn is_root() -> bool {
    // getuid() sans dépendance : /proc/self/status
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("Uid:"))
                .and_then(|l| l.split_whitespace().nth(2).map(|v| v == "0"))
        })
        .unwrap_or(false)
}

fn current_uid() -> Option<u32> {
    std::fs::read_to_string("/proc/self/status")
        .ok()?
        .lines()
        .find(|l| l.starts_with("Uid:"))?
        .split_whitespace()
        .nth(1)?
        .parse()
        .ok()
}

/// Utilisateur décrit par `/etc/passwd`.
pub fn passwd_user(uid: u32) -> Option<Caller> {
    let text = std::fs::read_to_string("/etc/passwd").ok()?;
    text.lines().find_map(|l| {
        let f: Vec<&str> = l.split(':').collect();
        (f.len() >= 7 && f[2].parse::<u32>().ok() == Some(uid))
            .then(|| Caller { uid, name: f[0].to_string(), home: PathBuf::from(f[5]) })
    })
}

fn caller_from_env(scope: Scope) -> Option<Caller> {
    if let Some(uid) = std::env::var("MUSUBI_CALLER_UID").ok().and_then(|v| v.parse().ok()) {
        return passwd_user(uid);
    }
    if scope == Scope::User || !is_root() {
        return current_uid().and_then(passwd_user);
    }
    // sudo musubi-module-x … : utilisateur d'origine
    std::env::var("SUDO_UID").ok().and_then(|v| v.parse().ok()).and_then(passwd_user)
}

/// Définition d'un élément : schéma + sonde + action.
pub struct ItemDef {
    item: Item,
    probe: Option<ProbeFn>,
    apply: Option<ApplyFn>,
    verify: bool,
}

impl ItemDef {
    /// Mesure l'état réel de l'élément.
    pub fn probe(&mut self, f: impl Fn(&Ctx) -> ItemState + Send + Sync + 'static) -> &mut Self {
        self.probe = Some(Box::new(f));
        self
    }
    /// Applique une valeur (réglage) ou exécute l'action. Renvoie le message affiché.
    pub fn apply(&mut self, f: impl Fn(&mut Ctx, &Value) -> Result<String> + Send + Sync + 'static) -> &mut Self {
        self.apply = Some(Box::new(f));
        self
    }
    pub fn advanced(&mut self) -> &mut Self {
        self.item.level = Level::Advanced;
        self
    }
    /// Action appelée uniquement depuis une ligne de liste ou la ligne de commande.
    pub fn hidden(&mut self) -> &mut Self {
        self.item.level = Level::Hidden;
        self
    }
    /// Exécuté avec les droits de l'utilisateur, hors du moteur système.
    pub fn user(&mut self) -> &mut Self {
        self.item.scope = Scope::User;
        self
    }
    pub fn confirm_off(&mut self, msg: &str) -> &mut Self {
        self.item.confirm_off = Some(msg.into());
        self
    }
    pub fn confirm(&mut self, msg: &str) -> &mut Self {
        self.item.confirm = Some(msg.into());
        self
    }
    pub fn packages(&mut self, p: &[&str]) -> &mut Self {
        self.item.packages = p.iter().map(|s| s.to_string()).collect();
        self
    }
    pub fn keywords(&mut self, k: &[&str]) -> &mut Self {
        self.item.keywords = k.iter().map(|s| s.to_string()).collect();
        self
    }
    /// Action précédée d'une saisie.
    pub fn input(&mut self, kind: InputKind, prompt: &str) -> &mut Self {
        if let ItemKind::Action { input, .. } = &mut self.item.kind {
            *input = Some(Input { kind, prompt: prompt.into() });
        }
        self
    }
    pub fn destructive(&mut self) -> &mut Self {
        if let ItemKind::Action { destructive, .. } = &mut self.item.kind {
            *destructive = true;
        }
        self
    }
    /// Ne pas revérifier la valeur après application (réglage asynchrone).
    pub fn no_verify(&mut self) -> &mut Self {
        self.verify = false;
        self
    }
}

struct SectionDef {
    section: Section,
    items: Vec<ItemDef>,
}

pub struct SectionBuilder<'a> {
    def: &'a mut SectionDef,
}

impl SectionBuilder<'_> {
    fn push(&mut self, id: &str, title: &str, subtitle: Option<&str>, kind: ItemKind) -> &mut ItemDef {
        let level = self.def.section.level;
        self.def.items.push(ItemDef {
            item: Item {
                id: id.into(),
                title: title.into(),
                subtitle: subtitle.filter(|s| !s.is_empty()).map(Into::into),
                kind,
                level,
                scope: Scope::System,
                confirm_off: None,
                confirm: None,
                packages: vec![],
                keywords: vec![],
            },
            probe: None,
            apply: None,
            verify: true,
        });
        self.def.items.last_mut().expect("élément ajouté")
    }

    pub fn toggle(&mut self, id: &str, title: &str, subtitle: &str) -> &mut ItemDef {
        self.push(id, title, Some(subtitle), ItemKind::Toggle)
    }
    pub fn choice(&mut self, id: &str, title: &str, subtitle: &str, options: &[(&str, &str)]) -> &mut ItemDef {
        let options = options.iter().map(|(v, l)| ChoiceOption::new(*v, *l)).collect();
        self.push(id, title, Some(subtitle), ItemKind::Choice { options })
    }
    #[allow(clippy::too_many_arguments)]
    pub fn number(&mut self, id: &str, title: &str, subtitle: &str, min: f64, max: f64, step: f64, unit: &str) -> &mut ItemDef {
        let unit = (!unit.is_empty()).then(|| unit.to_string());
        self.push(id, title, Some(subtitle), ItemKind::Number { min, max, step, unit })
    }
    pub fn text(&mut self, id: &str, title: &str, subtitle: &str, placeholder: &str) -> &mut ItemDef {
        let placeholder = (!placeholder.is_empty()).then(|| placeholder.to_string());
        self.push(id, title, Some(subtitle), ItemKind::Text { placeholder })
    }
    pub fn action(&mut self, id: &str, title: &str, subtitle: &str, label: &str) -> &mut ItemDef {
        self.push(id, title, Some(subtitle), ItemKind::Action { label: label.into(), input: None, destructive: false })
    }
    pub fn info(&mut self, id: &str, title: &str) -> &mut ItemDef {
        self.push(id, title, None, ItemKind::Info)
    }
    pub fn list(&mut self, id: &str, title: &str, empty: &str) -> &mut ItemDef {
        let empty = (!empty.is_empty()).then(|| empty.to_string());
        self.push(id, title, None, ItemKind::List { empty })
    }
}

/// Un module Musubi.
pub struct Module {
    id: String,
    sections: Vec<SectionDef>,
}

impl Module {
    pub fn new(id: &str) -> Self {
        Module { id: id.into(), sections: Vec::new() }
    }

    pub fn section(&mut self, id: &str, title: &str, description: &str) -> SectionBuilder<'_> {
        self.section_at(id, title, description, Level::Standard)
    }

    /// Section entière réservée au mode avancé.
    pub fn advanced_section(&mut self, id: &str, title: &str, description: &str) -> SectionBuilder<'_> {
        self.section_at(id, title, description, Level::Advanced)
    }

    fn section_at(&mut self, id: &str, title: &str, description: &str, level: Level) -> SectionBuilder<'_> {
        self.sections.push(SectionDef {
            section: Section {
                id: id.into(),
                title: title.into(),
                description: (!description.is_empty()).then(|| description.into()),
                level,
                items: vec![],
            },
            items: vec![],
        });
        SectionBuilder { def: self.sections.last_mut().expect("section ajoutée") }
    }

    pub fn schema(&self) -> ModuleSchema {
        ModuleSchema {
            module: self.id.clone(),
            protocol: PROTOCOL_VERSION,
            sections: self
                .sections
                .iter()
                .map(|s| {
                    let mut sec = s.section.clone();
                    sec.items = s.items.iter().map(|i| i.item.clone()).collect();
                    sec
                })
                .collect(),
        }
    }

    fn items(&self) -> impl Iterator<Item = &ItemDef> {
        self.sections.iter().flat_map(|s| s.items.iter())
    }

    fn find(&self, id: &str) -> Option<&ItemDef> {
        self.items().find(|i| i.item.id == id)
    }

    /// Mesure l'état des éléments d'un contexte (en parallèle).
    pub fn state(&self, cx: &Ctx, scope: Option<Scope>, only: Option<&str>) -> ModuleState {
        let defs: Vec<&ItemDef> = self
            .items()
            .filter(|d| d.probe.is_some())
            .filter(|d| scope.is_none_or(|s| s == d.item.scope))
            .filter(|d| only.is_none_or(|o| o == d.item.id))
            .collect();
        let results: Vec<(String, ItemState)> = std::thread::scope(|s| {
            let handles: Vec<_> = defs
                .iter()
                .map(|d| s.spawn(move || (d.item.id.clone(), probe_safely(d, cx))))
                .collect();
            handles.into_iter().filter_map(|h| h.join().ok()).collect()
        });
        ModuleState { module: self.id.clone(), items: results.into_iter().collect() }
    }

    /// Applique une valeur à un réglage ou lance une action.
    pub fn execute(&self, cx: &mut Ctx, item: &str, value: Value, action: bool) -> Outcome {
        let Some(def) = self.find(item) else {
            return Outcome::failure(format!("Élément inconnu : {item}"), None);
        };
        let value = musubi_core::schema::coerce_value(&def.item.kind, value);
        let Some(apply) = &def.apply else {
            return Outcome::failure(format!("« {} » ne peut pas être modifié.", def.item.title), None);
        };
        if def.item.scope == Scope::System && !is_root() {
            return Outcome::failure(
                "Ce réglage nécessite les droits d'administration.",
                Some("Passez par Musubi (musubictl) ou lancez le module avec sudo.".into()),
            );
        }
        if action != def.item.kind.is_action() {
            return Outcome::failure(
                if action { "Cet élément n'est pas une action." } else { "Cet élément est une action : utilisez « run »." },
                None,
            );
        }

        let before = def.probe.as_ref().map(|_| probe_safely(def, cx));
        if !action {
            if let Err(e) = validate(&def.item.kind, &value, before.as_ref()) {
                return Outcome::failure(e, None);
            }
            // Déjà dans l'état demandé (même verrouillé par la distribution) : rien à faire
            if let Some(b) = &before
                && values_equal(&b.value, &value) {
                    let mut o = Outcome::success(format!("{} : déjà {}", def.item.title, display_value(&value)));
                    o.previous = b.value.clone();
                    o.current = b.value.clone();
                    return o;
                }
        }
        if let Some(b) = &before
            && !b.available {
                let why = b.reason.clone().unwrap_or_else(|| "Indisponible pour le moment.".into());
                return Outcome::failure(format!("« {} » est indisponible : {why}", def.item.title), None);
            }

        let res = std::panic::catch_unwind(AssertUnwindSafe(|| apply(cx, &value)));
        let mut outcome = match res {
            Ok(Ok(msg)) => Outcome::success(msg),
            Ok(Err(e)) => {
                let message = e.to_string().lines().next().unwrap_or("Échec").to_string();
                let full = format!("{e:#}");
                // Détail seulement s'il apporte quelque chose de plus que le message
                let detail = (full.trim() != message.trim()).then_some(full);
                Outcome::failure(message, detail)
            }
            Err(_) => Outcome::failure("Erreur interne du module.", None),
        };
        outcome.changes = std::mem::take(&mut cx.changes);
        outcome.rows = cx.rows.take();
        outcome.reload = std::mem::take(&mut cx.reload);
        if let Some(b) = before {
            outcome.previous = b.value;
        }

        // Vérification du fonctionnement réel
        if !action && outcome.ok && def.verify && def.probe.is_some() {
            let after = probe_safely(def, cx);
            outcome.current = after.value.clone();
            if !values_equal(&after.value, &value) {
                outcome.ok = false;
                outcome.detail = Some(format!(
                    "Valeur demandée : {}. Valeur constatée : {}.{}",
                    display_value(&value),
                    display_value(&after.value),
                    after.reason.map(|r| format!("\n{r}")).unwrap_or_default()
                ));
                outcome.message = format!("{} : la modification n'a pas pris effet.", def.item.title);
            }
        } else if !action && outcome.ok {
            outcome.current = value;
        }
        outcome
    }

    /// Point d'entrée : interprète la ligne de commande et quitte.
    pub fn run(self) -> ! {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let json = if args.iter().any(|a| a == "--json") {
            true
        } else if args.iter().any(|a| a == "--human") {
            false
        } else {
            std::env::var_os("MUSUBI_JSON").is_some() || !std::io::stdout().is_terminal()
        };
        let mut scope: Option<Scope> = None;
        let mut only: Option<String> = None;
        let mut positional = Vec::new();
        let mut it = args.iter();
        while let Some(a) = it.next() {
            match a.as_str() {
                "--json" | "--human" => {}
                "--scope" => scope = it.next().and_then(|s| Scope::parse(s)),
                "--item" => only = it.next().cloned(),
                _ => positional.push(a.clone()),
            }
        }
        let code = match positional.first().map(String::as_str) {
            Some("describe") => {
                let schema = self.schema();
                if json {
                    println!("{}", serde_json::to_string(&schema).unwrap_or_default());
                } else {
                    print_schema(&schema);
                }
                0
            }
            Some("state") => {
                let cx = Ctx::new(scope.unwrap_or(if is_root() { Scope::System } else { Scope::User }), json);
                let state = self.state(&cx, scope, only.as_deref());
                if json {
                    println!("{}", serde_json::to_string(&state).unwrap_or_default());
                } else {
                    print_state(&self.schema(), &state);
                }
                0
            }
            Some(cmd @ ("apply" | "set" | "run")) => {
                let action = cmd == "run";
                let Some(item) = positional.get(1) else {
                    eprintln!("Usage : {cmd} <élément> {}", if action { "[saisie]" } else { "<valeur>" });
                    std::process::exit(2);
                };
                // « - » : valeur lue sur l'entrée standard (mots de passe : jamais dans argv)
                let stdin_value;
                let raw = match positional.get(2) {
                    Some(v) if v == "-" => {
                        stdin_value = std::io::read_to_string(std::io::stdin()).unwrap_or_default();
                        Some(stdin_value.trim_end_matches('\n').to_string())
                    }
                    other => other.cloned(),
                };
                let value = match raw.as_ref() {
                    Some(v) if json && !action => serde_json::from_str(v).unwrap_or(Value::String(v.clone())),
                    // Saisie structurée (action de ligne avec saisie, plusieurs fichiers)
                    Some(v) if action && (v.starts_with('{') || v.starts_with('[')) => {
                        serde_json::from_str(v).unwrap_or_else(|_| Value::String(v.clone()))
                    }
                    Some(v) if action => Value::String(v.clone()),
                    Some(v) => musubi_core::protocol::parse_cli_value(v),
                    None if action => Value::Null,
                    None => {
                        eprintln!("Valeur manquante.");
                        std::process::exit(2);
                    }
                };
                let item_scope = self.find(item).map(|d| d.item.scope).unwrap_or_default();
                let mut cx = Ctx::new(item_scope, json);
                let outcome = self.execute(&mut cx, item, value, action);
                let ok = outcome.ok;
                if json {
                    println!("{}", Event::Result(outcome).to_line());
                } else {
                    print_outcome(&outcome);
                }
                if ok { 0 } else { 1 }
            }
            Some("version") => {
                println!("{} {}", self.id, env!("CARGO_PKG_VERSION"));
                0
            }
            _ => {
                eprintln!(
                    "Module Musubi « {id} »\n\n\
                     Usage :\n  musubi-module-{id} describe            réglages proposés\n  \
                     musubi-module-{id} state [--scope system|user] [--item ID]\n  \
                     musubi-module-{id} set <élément> <valeur>   (on/off, texte, nombre)\n  \
                     musubi-module-{id} run <élément> [saisie]   lancer une action\n\n\
                     Options : --json, --human",
                    id = self.id
                );
                2
            }
        };
        std::process::exit(code)
    }
}

fn probe_safely(def: &ItemDef, cx: &Ctx) -> ItemState {
    let Some(probe) = &def.probe else { return ItemState::default() };
    std::panic::catch_unwind(AssertUnwindSafe(|| probe(cx)))
        .unwrap_or_else(|_| ItemState::unavailable("Erreur interne lors de la mesure."))
}

fn values_equal(a: &Value, b: &Value) -> bool {
    match (a.as_f64(), b.as_f64()) {
        (Some(x), Some(y)) => (x - y).abs() < 1e-6,
        _ => a == b,
    }
}

fn validate(kind: &ItemKind, value: &Value, state: Option<&ItemState>) -> Result<(), String> {
    match kind {
        ItemKind::Toggle if !value.is_boolean() => Err("Valeur attendue : activé ou désactivé.".into()),
        ItemKind::Choice { options } => {
            let Some(v) = value.as_str() else { return Err("Valeur attendue : un choix.".into()) };
            let dynamic = state.and_then(|s| s.options.as_ref());
            let all = dynamic.unwrap_or(options);
            if !all.is_empty() && !all.iter().any(|o| o.value == v) {
                return Err(format!(
                    "Choix inconnu « {v} ». Choix possibles : {}",
                    all.iter().map(|o| o.value.as_str()).collect::<Vec<_>>().join(", ")
                ));
            }
            Ok(())
        }
        ItemKind::Number { min, max, .. } => match value.as_f64() {
            Some(n) if n >= *min && n <= *max => Ok(()),
            _ => Err(format!("Valeur attendue : un nombre entre {min} et {max}.")),
        },
        ItemKind::Text { .. } if !value.is_string() => Err("Valeur attendue : un texte.".into()),
        ItemKind::Info | ItemKind::List { .. } => Err("Cet élément est en lecture seule.".into()),
        _ => Ok(()),
    }
}

fn print_schema(schema: &ModuleSchema) {
    for s in &schema.sections {
        println!("{}{}", s.title, if s.level == Level::Advanced { "  (avancé)" } else { "" });
        for i in &s.items {
            let kind = match &i.kind {
                ItemKind::Toggle => "interrupteur".to_string(),
                ItemKind::Choice { .. } => "choix".into(),
                ItemKind::Number { .. } => "nombre".into(),
                ItemKind::Text { .. } => "texte".into(),
                ItemKind::Action { label, .. } => format!("action « {label} »"),
                ItemKind::Info => "information".into(),
                ItemKind::List { .. } => "liste".into(),
            };
            println!(
                "  {:<22} {}  [{kind}{}{}]",
                i.id,
                i.title,
                if i.scope == Scope::User { ", utilisateur" } else { "" },
                match i.level { Level::Advanced => ", avancé", Level::Hidden => ", caché", _ => "" }
            );
        }
    }
}

fn print_state(schema: &ModuleSchema, state: &ModuleState) {
    for s in &schema.sections {
        let items: Vec<&Item> = s.items.iter().filter(|i| state.items.contains_key(&i.id)).collect();
        if items.is_empty() {
            continue;
        }
        println!("{}", s.title);
        for i in items {
            let st = &state.items[&i.id];
            let mark = match st.health {
                Health::Good => "●",
                Health::Warning => "▲",
                Health::Error => "✖",
                Health::Neutral => "·",
            };
            let options = st.options.as_ref().or(match &i.kind {
                ItemKind::Choice { options } => Some(options),
                _ => None,
            });
            let value = match (st.value.as_str(), options) {
                (Some(v), Some(opts)) => opts.iter().find(|o| o.value == v).map(|o| o.label.clone()).unwrap_or_else(|| v.to_string()),
                _ if st.value.is_null() => String::new(),
                _ => display_value(&st.value),
            };
            println!(
                "  {mark} {:<34} {value}{}{}",
                i.title,
                st.detail.as_ref().map(|d| format!("  — {d}")).unwrap_or_default(),
                if st.available { String::new() } else { format!("  [{}]", st.reason.as_deref().unwrap_or("indisponible")) }
            );
            for r in st.rows.iter().flatten() {
                println!(
                    "      {}{}{}",
                    r.title,
                    r.value.as_ref().map(|v| format!(" : {v}")).unwrap_or_default(),
                    r.subtitle.as_ref().map(|v| format!("  ({v})")).unwrap_or_default()
                );
            }
        }
    }
}

fn print_outcome(o: &Outcome) {
    println!("{} {}", if o.ok { "✔" } else { "✖" }, o.message);
    if let Some(d) = &o.detail
        && !o.ok {
            for l in d.lines() {
                println!("    {l}");
            }
        }
    for c in &o.changes {
        println!("    • {}", c.describe());
    }
    for r in o.rows.iter().flatten() {
        println!(
            "    {}{}{}",
            r.title,
            r.value.as_ref().map(|v| format!(" : {v}")).unwrap_or_default(),
            r.subtitle.as_ref().map(|v| format!("  ({v})")).unwrap_or_default()
        );
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn coerces_cli_values() {
        let num = ItemKind::Number { min: 1.0, max: 30.0, step: 1.0, unit: None };
        assert_eq!(musubi_core::schema::coerce_value(&num, Value::Bool(true)), serde_json::json!(1));
        assert_eq!(musubi_core::schema::coerce_value(&num, Value::String("2,5".into())), serde_json::json!(2.5));
        assert_eq!(musubi_core::schema::coerce_value(&ItemKind::Toggle, serde_json::json!(0)), Value::Bool(false));
        assert_eq!(musubi_core::schema::coerce_value(&ItemKind::Text { placeholder: None }, serde_json::json!(42)), Value::String("42".into()));
    }

    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    fn ctx() -> Ctx {
        let mut cx = Ctx::new(Scope::User, true);
        cx.backup_dir = std::env::temp_dir();
        cx
    }

    fn module(flag: Arc<AtomicBool>, honest: bool) -> Module {
        let mut m = Module::new("test");
        let mut s = m.section("s", "Section", "");
        let f1 = flag.clone();
        let f2 = flag.clone();
        s.toggle("t", "Bascule", "")
            .user()
            .probe(move |_| ItemState::value(f1.load(Ordering::SeqCst)))
            .apply(move |_, v| {
                if honest {
                    f2.store(v.as_bool().unwrap(), Ordering::SeqCst);
                }
                Ok("fait".into())
            });
        s.choice("c", "Choix", "", &[("a", "A"), ("b", "B")])
            .user()
            .probe(|_| ItemState::value("a"))
            .apply(|_, _| Ok("ok".into()))
            .no_verify();
        s.action("go", "Action", "", "Lancer").user().apply(|cx, _| {
            cx.set_rows(vec![Row::new("ligne")]);
            Ok("lancé".into())
        });
        m
    }

    #[test]
    fn apply_records_previous_and_verifies() {
        let flag = Arc::new(AtomicBool::new(false));
        let m = module(flag.clone(), true);
        let mut cx = ctx();
        let o = m.execute(&mut cx, "t", Value::Bool(true), false);
        assert!(o.ok, "{o:?}");
        assert_eq!(o.previous, Value::Bool(false));
        assert_eq!(o.current, Value::Bool(true));
        // même valeur : rien à faire
        let o = m.execute(&mut cx, "t", Value::Bool(true), false);
        assert!(o.ok && o.message.contains("déjà"));
    }

    #[test]
    fn verification_detects_ineffective_changes() {
        let m = module(Arc::new(AtomicBool::new(false)), false);
        let o = m.execute(&mut ctx(), "t", Value::Bool(true), false);
        assert!(!o.ok);
        assert!(o.message.contains("pas pris effet"));
    }

    #[test]
    fn validation_and_actions() {
        let m = module(Arc::new(AtomicBool::new(false)), true);
        let mut cx = ctx();
        assert!(!m.execute(&mut cx, "c", Value::String("z".into()), false).ok);
        assert!(!m.execute(&mut cx, "t", Value::String("x".into()), false).ok);
        assert!(!m.execute(&mut cx, "go", Value::Null, false).ok, "une action passe par run");
        let o = m.execute(&mut cx, "go", Value::Null, true);
        assert!(o.ok);
        assert_eq!(o.rows.unwrap()[0].title, "ligne");
        assert!(!m.execute(&mut cx, "inconnu", Value::Null, true).ok);
    }

    #[test]
    fn state_filters_by_scope() {
        let m = module(Arc::new(AtomicBool::new(true)), true);
        let cx = ctx();
        assert_eq!(m.state(&cx, Some(Scope::User), None).items.len(), 2);
        assert!(m.state(&cx, Some(Scope::System), None).items.is_empty());
        assert_eq!(m.state(&cx, None, Some("c")).items.len(), 1);
        let schema = m.schema();
        assert_eq!(schema.items().count(), 3);
        assert_eq!(schema.item("t").unwrap().scope, Scope::User);
    }
}

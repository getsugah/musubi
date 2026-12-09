//! musubictl : Musubi en ligne de commande.

use musubi_client::{ModuleOp, Musubi};
use musubi_core::journal::relative_time;
use musubi_core::manifest::{ModuleEntry, ModuleKind, ModuleManifest, ModuleStatus};
use musubi_core::protocol::{Outcome, display_value, parse_cli_value};
use musubi_core::schema::{Health, ItemKind, Level, ModuleSchema, Scope};
use musubi_core::system::human_bytes;
use serde_json::Value;
use std::io::{IsTerminal, Write};

const HELP: &str = "musubictl — Musubi en ligne de commande

Usage :
  musubictl info                          description du système
  musubictl modules                       modules installés et disponibles
  musubictl show <module> [--all]         réglages d'un module et leur état
  musubictl set <module> <élément> <valeur>   modifier (on/off, texte, nombre)
  musubictl run <module> <action> [saisie]    lancer une action
  musubictl share <dossier>               partager un dossier sur le réseau local
  musubictl history [nombre]              dernières modifications
  musubictl undo <identifiant>            annuler une modification
  musubictl profiles                      profils d'utilisation
  musubictl profile <profil> [-y]         appliquer un profil
  musubictl module install|remove|enable|disable <module>

Options : --json (sortie JSON), -y (sans confirmation)";

fn main() {
    // Sortie coupée (« musubictl … | head ») : quitter sans erreur, comme les outils Unix
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let msg = info.payload().downcast_ref::<String>().map(String::as_str).unwrap_or_default();
        if msg.contains("Broken pipe") {
            std::process::exit(0);
        }
        default_hook(info);
    }));
    let args: Vec<String> = std::env::args().skip(1).collect();
    let json = args.iter().any(|a| a == "--json");
    let yes = args.iter().any(|a| a == "-y" || a == "--yes");
    let all = args.iter().any(|a| a == "--all");
    let pos: Vec<&str> = args.iter().map(String::as_str).filter(|a| !a.starts_with('-') || a.len() == 1).collect();
    let code = zbus::block_on(async {
        match pos.first().copied() {
            None | Some("help") => {
                println!("{HELP}");
                0
            }
            Some("version") => {
                println!("musubictl {}", env!("CARGO_PKG_VERSION"));
                let m = Musubi::connect().await;
                match m.daemon_version().await {
                    Some(v) => println!("musubid {v}"),
                    None => println!("musubid injoignable"),
                }
                0
            }
            Some(cmd) => {
                let m = Musubi::connect().await;
                match run(&m, cmd, &pos[1..], json, yes, all).await {
                    Ok(code) => code,
                    Err(e) => {
                        eprintln!("✖ {e}");
                        1
                    }
                }
            }
        }
    });
    std::process::exit(code);
}

type R = Result<i32, String>;

async fn find_module(m: &Musubi, id: &str) -> Result<ModuleManifest, String> {
    let list = m.modules().await;
    list.into_iter()
        .find(|e| e.manifest.id == id || e.manifest.name.eq_ignore_ascii_case(id))
        .map(|e| e.manifest)
        .ok_or_else(|| format!("Module inconnu : {id}. Voir « musubictl modules »."))
}

fn progress_printer() -> impl FnMut(&str, Option<f64>) {
    let tty = std::io::stderr().is_terminal();
    move |msg, frac| {
        if tty {
            let pct = frac.map(|f| format!(" {:>3.0} %", f * 100.0)).unwrap_or_default();
            eprint!("\r\x1b[2K  …{pct} {}", msg.chars().take(70).collect::<String>());
            let _ = std::io::stderr().flush();
        } else {
            eprintln!("  … {msg}");
        }
    }
}

fn print_outcome(o: &Outcome) {
    if std::io::stderr().is_terminal() {
        eprint!("\r\x1b[2K");
    }
    println!("{} {}", if o.ok { "✔" } else { "✖" }, o.message);
    if !o.ok
        && let Some(d) = &o.detail {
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
            r.value.as_ref().map(|v| format!("  {v}")).unwrap_or_default(),
            r.subtitle.as_ref().map(|s| format!("  — {s}")).unwrap_or_default()
        );
    }
}

fn confirm(question: &str) -> bool {
    print!("{question} [o/N] ");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).is_ok() && matches!(line.trim().to_lowercase().as_str(), "o" | "oui" | "y" | "yes")
}

async fn run(m: &Musubi, cmd: &str, a: &[&str], json: bool, yes: bool, all: bool) -> R {
    match cmd {
        "info" => info(m, json).await,
        "modules" => modules(m, json).await,
        "show" => show(m, a.first().ok_or("Module manquant.")?, json, all).await,
        "set" | "run" => {
            let (Some(module), Some(item)) = (a.first(), a.get(1)) else {
                return Err(format!("Usage : musubictl {cmd} <module> <élément> {}", if cmd == "set" { "<valeur>" } else { "[saisie]" }));
            };
            let action = cmd == "run";
            let value = match a.get(2) {
                Some(v) if action => Value::String(v.to_string()),
                Some(v) => parse_cli_value(v),
                None if action => Value::Null,
                None => return Err("Valeur manquante.".into()),
            };
            execute(m, module, item, value, action, "", yes).await
        }
        "share" => {
            let dir = a.first().ok_or("Dossier manquant.")?;
            let path = std::fs::canonicalize(dir).map_err(|e| format!("{dir} : {e}"))?;
            let manifest = find_module(m, "tsunagu").await?;
            let schema = m.describe(&manifest).await.map_err(|e| e.0)?;
            let o = m
                .execute(&manifest, &schema, "share_folder", Value::String(path.to_string_lossy().into()), true, "", |_, _| {})
                .await
                .map_err(|e| e.0)?;
            print_outcome(&o);
            // Lancé depuis un gestionnaire de fichiers : notification native
            if !std::io::stdout().is_terminal() {
                let title = if o.ok { "Dossier partagé" } else { "Partage impossible" };
                let _ = musubi_client::notify(title, &o.message).await;
            }
            Ok(if o.ok { 0 } else { 1 })
        }
        "history" => {
            let n = a.first().and_then(|v| v.parse().ok()).unwrap_or(20);
            let h = m.history(n).await;
            if json {
                println!("{}", serde_json::to_string_pretty(&h).unwrap_or_default());
                return Ok(0);
            }
            if h.is_empty() {
                println!("Aucune modification enregistrée.");
            }
            for e in h {
                let mark = if !e.ok { "✖" } else if e.undone { "↶" } else { "✔" };
                println!(
                    "{mark} {:<14} {:<10} {} → {}{}{}",
                    relative_time(e.time),
                    e.module,
                    e.title,
                    display_value(&e.value),
                    if e.scope == Scope::User { "  (personnel)" } else { "" },
                    if e.undoable() { format!("  [annulable : {}]", e.id) } else { String::new() }
                );
                if !e.ok {
                    println!("      {}", e.message);
                }
            }
            Ok(0)
        }
        "undo" => {
            let id = a.first().ok_or("Identifiant manquant (voir musubictl history).")?;
            let entry = m.history(1000).await.into_iter().find(|e| e.id == *id).ok_or("Entrée introuvable.")?;
            let o = m.undo(&entry, progress_printer()).await.map_err(|e| e.0)?;
            print_outcome(&o);
            Ok(if o.ok { 0 } else { 1 })
        }
        "profiles" => {
            for p in musubi_client::profiles() {
                println!("{:<14} {}\n               {}", p.id, p.name, p.summary);
                for s in &p.settings {
                    println!("                 • {}.{} = {}  {}", s.module, s.item, display_value(&s.value), s.why.as_deref().unwrap_or(""));
                }
            }
            Ok(0)
        }
        "profile" => {
            let id = a.first().ok_or("Profil manquant.")?;
            let p = musubi_client::profiles().into_iter().find(|p| p.id == *id).ok_or_else(|| format!("Profil inconnu : {id}"))?;
            println!("Profil « {} » : {}", p.name, p.summary);
            if !yes && !confirm("Appliquer ce profil ?") {
                return Ok(1);
            }
            let mut failures = 0;
            for s in &p.settings {
                let label = format!("Profil {}", p.name);
                match execute(m, &s.module, &s.item, s.value.clone(), false, &label, true).await {
                    Ok(0) => {}
                    _ => failures += 1,
                }
            }
            Ok(if failures == 0 { 0 } else { 1 })
        }
        "module" => {
            let (Some(op), Some(id)) = (a.first(), a.get(1)) else {
                return Err("Usage : musubictl module install|remove|enable|disable <module>".into());
            };
            let op = match *op {
                "install" | "installer" => ModuleOp::Install,
                "remove" | "désinstaller" | "uninstall" => ModuleOp::Remove,
                "enable" | "activer" => ModuleOp::Enable,
                "disable" | "désactiver" => ModuleOp::Disable,
                other => return Err(format!("Opération inconnue : {other}")),
            };
            let o = m.module_op(id, op).await.map_err(|e| e.0)?;
            print_outcome(&o);
            Ok(if o.ok { 0 } else { 1 })
        }
        other => Err(format!("Commande inconnue : {other}\n\n{HELP}")),
    }
}

async fn execute(m: &Musubi, module: &str, item: &str, value: Value, action: bool, label: &str, yes: bool) -> R {
    let manifest = find_module(m, module).await?;
    let schema = m.describe(&manifest).await.map_err(|e| e.0)?;
    let def = schema.item(item).ok_or_else(|| format!("Élément inconnu : {item}. Voir « musubictl show {module} --all »."))?;
    let question = match (&def.kind, value.as_bool()) {
        (ItemKind::Toggle, Some(false)) => def.confirm_off.clone(),
        _ => def.confirm.clone(),
    };
    if let Some(q) = question
        && !yes && std::io::stdin().is_terminal() && !confirm(&format!("{q}\nContinuer ?")) {
            return Ok(1);
        }
    let o = m.execute(&manifest, &schema, item, value, action, label, progress_printer()).await.map_err(|e| e.0)?;
    print_outcome(&o);
    Ok(if o.ok { 0 } else { 1 })
}

async fn info(m: &Musubi, json: bool) -> R {
    let s = m.system_info().await;
    if json {
        println!("{}", serde_json::to_string_pretty(&s).unwrap_or_default());
        return Ok(0);
    }
    println!("{}  ({})", s.os.pretty_name, s.form_factor_label());
    println!("  Nom             {}", s.hostname);
    if let (Some(v), Some(p)) = (&s.vendor, &s.product) {
        println!("  Machine         {v} {p}");
    }
    println!("  Famille         {} · paquets {}{}", s.family().label(), s.package_manager().label(), if s.immutable { " · système immuable" } else { "" });
    println!("  Noyau           {}", s.kernel);
    println!("  Processeur      {} ({} fils)", s.cpu, s.cpu_threads);
    println!("  Mémoire         {}", human_bytes(s.memory_bytes));
    for g in &s.gpus {
        println!("  Graphique       {} {} (pilote {})", g.vendor, g.name, g.driver.as_deref().unwrap_or("aucun"));
    }
    for d in &s.disks {
        println!("  Disque          {} {} {}{}", d.name, d.kind.to_uppercase(), human_bytes(d.size_bytes), d.model.as_ref().map(|m| format!(" ({m})")).unwrap_or_default());
    }
    println!("  Bureau          {}", s.current_desktop.as_deref().unwrap_or("aucune session graphique"));
    if !s.desktop_sessions.is_empty() {
        println!("  Sessions        {}", s.desktop_sessions.join(", "));
    }
    println!(
        "  Moteur Musubi   {}",
        if m.connected() { "joignable".to_string() } else { format!("injoignable — {}", m.daemon_error().unwrap_or("")) }
    );
    Ok(0)
}

async fn modules(m: &Musubi, json: bool) -> R {
    let list: Vec<ModuleEntry> = m.modules().await;
    if json {
        println!("{}", serde_json::to_string_pretty(&list).unwrap_or_default());
        return Ok(0);
    }
    for e in list {
        let status = match (e.status, e.manifest.kind()) {
            (ModuleStatus::Available, _) => "disponible".to_string(),
            (ModuleStatus::Disabled, _) => "masqué".to_string(),
            (_, ModuleKind::App(_)) => match &e.app_path {
                Some(p) => format!("application : {p}"),
                None => "application non trouvée".to_string(),
            },
            _ => match &e.broken {
                Some(b) => format!("en panne : {b}"),
                None => "installé".to_string(),
            },
        };
        println!("{:<10} {:<10} {:<28} {status}", e.manifest.id, e.manifest.name, e.manifest.title);
    }
    Ok(0)
}

async fn show(m: &Musubi, id: &str, json: bool, all: bool) -> R {
    let manifest = find_module(m, id).await?;
    let schema: ModuleSchema = m.describe(&manifest).await.map_err(|e| e.0)?;
    let state = m.state(&manifest).await.map_err(|e| e.0)?;
    if json {
        println!("{}", serde_json::json!({ "schema": schema, "state": state }));
        return Ok(0);
    }
    println!("{} — {}", manifest.name, manifest.title);
    for s in &schema.sections {
        if s.level == Level::Advanced && !all {
            continue;
        }
        let items: Vec<_> = s.items.iter().filter(|i| i.level != Level::Hidden && (all || i.level == Level::Standard)).collect();
        if items.is_empty() {
            continue;
        }
        println!("\n{}", s.title);
        for i in items {
            let st = state.items.get(&i.id);
            let health = st.map(|s| s.health).unwrap_or_default();
            let mark = match health {
                Health::Good => "●",
                Health::Warning => "▲",
                Health::Error => "✖",
                Health::Neutral => "·",
            };
            let value = st
                .map(|s| {
                    let options = s.options.as_ref().or(match &i.kind {
                        ItemKind::Choice { options } => Some(options),
                        _ => None,
                    });
                    match (s.value.as_str(), options) {
                        (Some(v), Some(o)) => o.iter().find(|o| o.value == v).map(|o| o.label.clone()).unwrap_or(v.to_string()),
                        _ if s.value.is_null() || i.kind.is_action() => String::new(),
                        _ => display_value(&s.value),
                    }
                })
                .unwrap_or_default();
            println!(
                "  {mark} {:<44} {value}  [{}]",
                i.title,
                i.id
            );
            if let Some(s) = st {
                if let Some(d) = &s.detail {
                    println!("      {d}");
                }
                if !s.available
                    && let Some(r) = &s.reason {
                        println!("      ({r})");
                    }
                for r in s.rows.iter().flatten() {
                    println!(
                        "      - {}{}{}",
                        r.title,
                        r.value.as_ref().map(|v| format!("  {v}")).unwrap_or_default(),
                        r.subtitle.as_ref().map(|v| format!("  — {v}")).unwrap_or_default()
                    );
                }
            }
        }
    }
    if !all {
        println!("\n(musubictl show {} --all : réglages avancés)", manifest.id);
    }
    Ok(0)
}

//! Hashi (橋, « pont ») dans Musubi : échanger des fichiers avec ses
//! ordinateurs de confiance, en pair à pair, chiffré, sans compte.
//!
//! Le moteur Hashi (`hashi --background`) tourne dans la session de
//! l'utilisateur ; ce module lui parle par son socket de contrôle (une
//! requête JSON par ligne). Tous les éléments sont personnels (`.user()`).

use hashi_core::control::{Inbound, PairingRequest, Request, Response, TransferKind, TransferState};
use musubi_sdk::core::system::human_bytes;
use musubi_sdk::prelude::*;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

fn socket() -> Option<PathBuf> {
    hashi_core::paths::Paths::from_env().ok().map(|p| p.control_socket())
}

/// Envoie une requête au moteur et lit la réponse (une ligne JSON).
fn ask(req: &Request, timeout: Duration) -> Result<Response> {
    let path = socket().ok_or_else(|| anyhow!("Dossier personnel introuvable."))?;
    let mut s = UnixStream::connect(&path).map_err(|_| anyhow!("Hashi n'est pas activé sur cet ordinateur."))?;
    s.set_read_timeout(Some(timeout))?;
    let mut line = serde_json::to_string(req)?;
    line.push('\n');
    s.write_all(line.as_bytes())?;
    let mut r = BufReader::new(s);
    loop {
        let mut buf = String::new();
        if r.read_line(&mut buf)? == 0 {
            bail!("Le moteur Hashi a fermé la connexion.");
        }
        match serde_json::from_str::<Response>(buf.trim())? {
            Response::Event(_) => continue,
            Response::Error { message } => bail!("{message}"),
            other => return Ok(other),
        }
    }
}

fn quick(req: Request) -> Result<Response> {
    ask(&req, Duration::from_secs(10))
}

fn running() -> bool {
    matches!(quick(Request::Status), Ok(Response::Status(_)))
}

fn off() -> ItemState {
    ItemState::unavailable("Activez d'abord Hashi (en haut de cette page).")
}

/* ───────────── Moteur et démarrage automatique ───────────── */

fn hashi_exe() -> Option<PathBuf> {
    ["/usr/bin/hashi", "/usr/local/bin/hashi"].iter().map(PathBuf::from).find(|p| p.is_file()).or_else(|| musubi_sdk::core::paths::which("hashi"))
}

fn autostart_file() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| musubi_sdk::core::paths::home_dir().join(".config"));
    base.join("autostart/hashi.desktop")
}

/// Même entrée que `hashi autostart on` (les deux restent cohérents).
fn autostart_entry(exe: &std::path::Path) -> String {
    let mut q = String::from("\"");
    for c in exe.display().to_string().chars() {
        match c {
            '"' | '`' | '$' | '\\' => {
                q.push('\\');
                q.push(c);
            }
            '%' => q.push_str("%%"),
            c => q.push(c),
        }
    }
    q.push('"');
    format!(
        "[Desktop Entry]\nType=Application\nName=Hashi\nComment=Partage de fichiers en réseau local (arrière-plan)\nExec={q} --background\nIcon=hashi\nTerminal=false\nX-GNOME-Autostart-enabled=true\n"
    )
}

fn start_engine() -> Result<()> {
    use std::os::unix::process::CommandExt;
    let exe = hashi_exe().ok_or_else(|| anyhow!("La commande hashi est introuvable : réinstallez Musubi."))?;
    std::process::Command::new(exe)
        .arg("--background")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .process_group(0)
        .spawn()?;
    for _ in 0..50 {
        std::thread::sleep(Duration::from_millis(100));
        if running() {
            return Ok(());
        }
    }
    bail!("Le moteur Hashi n'a pas démarré.");
}

/* ───────────── Mise en forme ───────────── */

fn pairing_row(p: &PairingRequest) -> Row {
    let target = json!({ "session": p.session });
    let text = if p.incoming {
        format!("{} souhaite s'associer à cet ordinateur. Vérifiez que son écran affiche le même code.", p.name)
    } else {
        format!("Vérifiez que {} affiche le même code, puis confirmez ici.", p.name)
    };
    Row::new(format!("{} · code {}", p.name, p.code))
        .subtitle(text)
        .health(Health::Warning)
        .more_action(RowAction { item: "pair_refuse".into(), label: "Refuser".into(), value: target.clone(), destructive: false, input: None })
        .action(RowAction { item: "pair_accept".into(), label: "Les codes sont identiques".into(), value: target, destructive: false, input: None })
}

fn transfer_state(s: TransferState) -> &'static str {
    match s {
        TransferState::Queued => "En attente",
        TransferState::Scanning => "Préparation",
        TransferState::Running => "En cours",
        TransferState::Done => "Terminé",
        TransferState::Failed => "Échec",
        TransferState::Cancelled => "Annulé",
    }
}

fn paths_of(v: &Value) -> Vec<String> {
    match v {
        Value::Array(a) => a.iter().filter_map(|x| x.as_str().map(String::from)).collect(),
        Value::String(s) => vec![s.clone()],
        _ => vec![],
    }
}

/* ───────────── Module ───────────── */

fn main() {
    let mut m = Module::new("hashi");

    let mut s = m.section("this", "Cet ordinateur", "");
    s.toggle("active", "Hashi", "Échanger des fichiers avec vos ordinateurs de confiance, chiffré, sans compte ni cloud")
        .user()
        .keywords(&["hashi", "envoyer", "recevoir", "transfert", "pair à pair"])
        .confirm_off("Les autres ordinateurs ne pourront plus vous envoyer de fichiers ni voir vos dossiers partagés.")
        .probe(|_| match quick(Request::Status) {
            Ok(Response::Status(st)) => ItemState::value(true)
                .with_detail(format!(
                    "Visible sous « {} » · {} ordinateur(s) de confiance · démarre avec la session{}",
                    st.hostname,
                    st.trusted_count,
                    if autostart_file().exists() { "" } else { " : non" }
                ))
                .with_health(Health::Good),
            _ => ItemState::value(false).with_detail("Désactivé"),
        })
        .apply(|cx, v| {
            let path = autostart_file();
            if v.as_bool() == Some(true) {
                let exe = hashi_exe().ok_or_else(|| anyhow!("La commande hashi est introuvable : réinstallez Musubi."))?;
                files::write(cx, &path, &autostart_entry(&exe), 0o644)?;
                if !running() {
                    cx.progress("Démarrage de Hashi…");
                    start_engine()?;
                }
                Ok("Hashi est activé : il démarrera aussi avec votre session.".into())
            } else {
                files::remove(cx, &path)?;
                // Plus de menus « Envoyer à » tant que Hashi est désactivé
                if let Some(exe) = hashi_exe() {
                    let _ = std::process::Command::new(exe)
                        .args(["menus", "off"])
                        .stdout(std::process::Stdio::null())
                        .stderr(std::process::Stdio::null())
                        .status();
                }
                let _ = quick(Request::Shutdown);
                for _ in 0..30 {
                    if !running() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                Ok("Hashi est désactivé.".into())
            }
        });

    s.action("inbox", "Fichiers reçus", "Rangés dans un dossier au nom de l'ordinateur qui les a envoyés", "Ouvrir")
        .user()
        .keywords(&["reçus", "réception"])
        .probe(|_| match quick(Request::Shares) {
            Ok(Response::Shares { inbox, .. }) => ItemState::default().with_detail(inbox),
            _ => off(),
        })
        .apply(|_, _| {
            let Ok(Response::Shares { inbox, .. }) = quick(Request::Shares) else { bail!("Hashi n'est pas activé.") };
            std::fs::create_dir_all(&inbox)?;
            cmd::check("xdg-open", &[&inbox])?;
            Ok("Dossier de réception ouvert.".into())
        });

    s.action("set_inbox", "Dossier de réception", "Où arrivent les fichiers envoyés par vos ordinateurs de confiance", "Changer…")
        .user()
        .advanced()
        .input(InputKind::Folder, "Nouveau dossier de réception")
        .apply(|_, v| {
            let path = v.as_str().unwrap_or_default().to_string();
            quick(Request::SetInbox { path: path.clone() })?;
            Ok(format!("Les fichiers reçus iront dans {path}."))
        });

    let mut s = m.section("machines", "Ordinateurs", "Associez une fois chaque ordinateur : un code à 4 chiffres s'affiche des deux côtés, il doit être identique.");
    s.list("requests", "Demandes d'association", "Aucune demande en attente")
        .user()
        .probe(|_| match quick(Request::PairingPending) {
            Ok(Response::Pairings { requests }) => {
                let rows: Vec<Row> = requests.iter().map(pairing_row).collect();
                let st = ItemState::default().with_rows(rows);
                if requests.is_empty() { st } else { st.with_health(Health::Warning) }
            }
            _ => off(),
        });

    s.list("trusted", "Ordinateurs de confiance", "Aucun ordinateur associé")
        .user()
        .keywords(&["confiance", "associés"])
        .probe(|_| match quick(Request::Trusted) {
            Ok(Response::Trusted { peers }) => {
                let rows = peers
                    .iter()
                    .map(|p| {
                        let row = Row::new(&p.name)
                            .subtitle(if p.online { "En ligne" } else { "Hors ligne" })
                            .health(if p.online { Health::Good } else { Health::Neutral })
                            .more_action(RowAction { item: "revoke".into(), label: "Retirer".into(), value: json!(p.instance_id), destructive: true, input: None });
                        if p.online {
                            row.action(RowAction {
                                item: "send".into(),
                                label: "Envoyer des fichiers…".into(),
                                value: json!(p.instance_id),
                                destructive: false,
                                input: Some(musubi_sdk::core::schema::Input { kind: InputKind::Files, prompt: format!("Fichiers à envoyer à {}", p.name) }),
                            })
                        } else {
                            row
                        }
                    })
                    .collect();
                ItemState::default().with_rows(rows)
            }
            _ => off(),
        });

    s.list("nearby", "Ordinateurs Hashi à proximité", "Aucun autre ordinateur Hashi sur le réseau local")
        .user()
        .keywords(&["associer", "appairer", "nouvel ordinateur"])
        .probe(|_| match quick(Request::Peers) {
            Ok(Response::Peers { peers }) => {
                let rows = peers
                    .iter()
                    .filter(|p| p.online && !p.trusted)
                    .map(|p| {
                        Row::new(&p.name)
                            .subtitle(p.addresses.first().cloned().unwrap_or_default())
                            .action(RowAction { item: "pair".into(), label: "Associer".into(), value: json!(p.instance_id), destructive: false, input: None })
                    })
                    .collect();
                ItemState::default().with_rows(rows)
            }
            _ => off(),
        });

    s.action("pair", "Associer un ordinateur", "Identifiant Hashi", "Associer").user().hidden().apply(|cx, v| {
        let id = v.as_str().unwrap_or_default().to_string();
        cx.progress("Contact de l'autre ordinateur…");
        match ask(&Request::Pair { instance_id: id }, Duration::from_secs(40))? {
            Response::Pairing(p) => {
                let msg = format!("Code {} : vérifiez que {} affiche le même code, puis confirmez.", p.code, p.name);
                cx.set_rows(vec![pairing_row(&p)]);
                Ok(msg)
            }
            _ => bail!("Réponse inattendue du moteur Hashi."),
        }
    });
    for (id, accept) in [("pair_accept", true), ("pair_refuse", false)] {
        s.action(id, if accept { "Confirmer l'association" } else { "Refuser l'association" }, "Session", "OK")
            .user()
            .hidden()
            .apply(move |_, v| {
                let session = v["session"].as_str().unwrap_or_default().to_string();
                quick(Request::PairRespond { session, accept })?;
                Ok(if accept {
                    "Association confirmée : elle sera terminée dès que l'autre ordinateur aura confirmé aussi.".into()
                } else {
                    "Association refusée.".into()
                })
            });
    }
    s.action("revoke", "Retirer un ordinateur de confiance", "Identifiant", "Retirer").user().hidden().destructive().apply(|_, v| {
        quick(Request::Revoke { instance_id: v.as_str().unwrap_or_default().into() })?;
        Ok("Cet ordinateur n'est plus de confiance : il n'a plus accès à rien ici.".into())
    });
    s.action("send", "Envoyer des fichiers", "Ordinateur et fichiers", "Envoyer").user().hidden().apply(|_, v| {
        let id = v["target"].as_str().unwrap_or_default().to_string();
        let paths = paths_of(&v["input"]);
        if paths.is_empty() {
            bail!("Aucun fichier choisi.");
        }
        let n = paths.len();
        quick(Request::Send { instance_id: id, paths })?;
        Ok(format!("Envoi de {n} élément(s) lancé : suivez-le dans « Transferts »."))
    });

    let mut s = m.section("sharing", "Mes dossiers partagés", "Vos ordinateurs de confiance peuvent parcourir ces dossiers (en lecture seule, sauf réglage contraire).");
    s.list("shares", "Dossiers partagés", "Aucun dossier partagé")
        .user()
        .probe(|_| match quick(Request::Shares) {
            Ok(Response::Shares { shares, .. }) => {
                let rows = shares
                    .iter()
                    .map(|sh| {
                        let mut row = Row::new(&sh.name)
                            .subtitle(sh.error.clone().unwrap_or_else(|| sh.path.clone()))
                            .value(if sh.writable { "Lecture et écriture" } else { "Lecture seule" })
                            .health(if sh.error.is_some() { Health::Error } else if sh.active { Health::Good } else { Health::Neutral });
                        row = row.action(RowAction { item: "share_remove".into(), label: "Ne plus partager".into(), value: json!(sh.id), destructive: true, input: None });
                        row
                    })
                    .collect();
                ItemState::default().with_rows(rows)
            }
            _ => off(),
        });
    s.action("share_add", "Partager un dossier", "Lecture seule : le contenu ne peut pas être modifié à distance", "Choisir…")
        .user()
        .input(InputKind::Folder, "Dossier à partager avec vos ordinateurs de confiance")
        .probe(|_| if running() { ItemState::default() } else { off() })
        .apply(|_, v| {
            let path = v.as_str().unwrap_or_default().to_string();
            quick(Request::ShareAdd { path: path.clone(), name: None, writable: false })?;
            Ok(format!("{path} est partagé avec vos ordinateurs de confiance."))
        });
    s.action("share_remove", "Ne plus partager", "Partage", "Retirer").user().hidden().destructive().apply(|_, v| {
        quick(Request::ShareRemove { id: v.as_str().unwrap_or_default().into() })?;
        Ok("Le dossier n'est plus partagé (son contenu n'est pas touché).".into())
    });

    let mut s = m.section("transfers", "Transferts", "");
    s.list("transfers", "Envois et réceptions", "Aucun transfert récent")
        .user()
        .probe(|_| match quick(Request::Transfers) {
            Ok(Response::Transfers { transfers }) => {
                let rows = transfers
                    .iter()
                    .map(|t| {
                        let dir = match t.kind {
                            TransferKind::Send | TransferKind::Upload => format!("Vers {}", t.peer_name),
                            TransferKind::Download => format!("Depuis {}", t.peer_name),
                        };
                        let progress = if t.bytes_total > 0 && !t.state.is_finished() {
                            format!("{} %", t.bytes_done * 100 / t.bytes_total)
                        } else {
                            human_bytes(t.bytes_total.max(t.bytes_done))
                        };
                        let mut row = Row::new(&t.label)
                            .subtitle(format!("{dir} · {}{}", transfer_state(t.state), t.error.as_ref().map(|e| format!(" : {e}")).unwrap_or_default()))
                            .value(progress)
                            .health(match t.state {
                                TransferState::Failed => Health::Error,
                                TransferState::Done => Health::Good,
                                _ => Health::Neutral,
                            });
                        if !t.state.is_finished() {
                            row = row.action(RowAction { item: "cancel".into(), label: "Annuler".into(), value: json!(t.id), destructive: true, input: None });
                        }
                        row
                    })
                    .collect();
                ItemState::default().with_rows(rows)
            }
            _ => off(),
        });
    s.action("cancel", "Annuler un transfert", "Numéro", "Annuler").user().hidden().destructive().apply(|_, v| {
        quick(Request::CancelTransfer { id: v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok())).unwrap_or(0) })?;
        Ok("Transfert annulé.".into())
    });

    let mut s = m.advanced_section("diag", "Diagnostic", "");
    s.action("diagnostic", "Réseau et pare-feu", "Vérifie que les autres ordinateurs peuvent joindre Hashi", "Vérifier")
        .user()
        .keywords(&["pare-feu", "bloqué", "diagnostic"])
        .probe(|_| if running() { ItemState::default() } else { off() })
        .apply(|cx, _| {
            cx.progress("Diagnostic du réseau…");
            let Response::Diagnostic(d) = ask(&Request::Diagnostic, Duration::from_secs(40))? else { bail!("Réponse inattendue du moteur Hashi.") };
            let mut rows = vec![Row::new("Pare-feu").subtitle(d.firewall.summary.clone()).health(match d.firewall.port_allowed {
                Some(true) => Health::Good,
                Some(false) => Health::Error,
                None => Health::Neutral,
            })];
            match &d.inbound {
                Inbound::Ok => rows.push(Row::new("Connexions entrantes").value("Fonctionnent").health(Health::Good)),
                Inbound::Blocked { peers } => rows.push(Row::new("Connexions entrantes bloquées").subtitle(format!("Visibles mais injoignables depuis : {}", peers.join(", "))).health(Health::Error)),
                Inbound::Unknown => rows.push(Row::new("Connexions entrantes").value("Non vérifiables (aucun autre ordinateur joignable)")),
            }
            if let Some(c) = &d.commands {
                for line in &c.add {
                    rows.push(Row::new(line).subtitle("Commande à lancer pour autoriser Hashi"));
                }
            }
            cx.set_rows(rows);
            Ok(if matches!(d.inbound, Inbound::Blocked { .. }) || d.firewall.port_allowed == Some(false) {
                "Le pare-feu bloque Hashi : voir la commande proposée.".into()
            } else {
                "Le réseau est prêt pour Hashi.".into()
            })
        });

    m.run();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn autostart_entry_matches_hashi() {
        let e = autostart_entry(std::path::Path::new("/usr/bin/hashi"));
        assert!(e.contains("Exec=\"/usr/bin/hashi\" --background"));
        assert_eq!(paths_of(&json!(["/a", "/b"])), ["/a", "/b"]);
        assert_eq!(paths_of(&json!("/a")), ["/a"]);
    }

    #[test]
    fn pairing_rows_offer_both_answers() {
        let r = pairing_row(&PairingRequest { session: "s1".into(), instance_id: "x".into(), name: "salon".into(), code: "1234".into(), incoming: true });
        assert_eq!(r.title, "salon · code 1234");
        assert_eq!(r.action.as_ref().unwrap().item, "pair_accept");
        assert_eq!(r.more[0].item, "pair_refuse");
        assert_eq!(r.action.as_ref().unwrap().value["session"], "s1");
    }
}

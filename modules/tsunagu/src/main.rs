//! Tsunagu (繋ぐ, « relier ») : réseau, accès à distance et partage de fichiers.

use musubi_sdk::prelude::*;
use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

const SSHD_DROPIN: &str = "/etc/ssh/sshd_config.d/05-musubi.conf";
const SMB_CONF: &str = "/etc/samba/smb.conf";
const USERSHARE_GROUP: &str = "sambashare";

fn main() {
    let mut m = Module::new("tsunagu");
    machine(&mut m);
    remote(&mut m);
    sharing(&mut m);
    discovery(&mut m);
    network_folders(&mut m);
    m.run();
}

/* ───────────── Cet ordinateur ───────────── */

fn machine(m: &mut Module) {
    let mut s = m.section("machine", "Cet ordinateur sur le réseau", "");
    s.text("hostname", "Nom de l'ordinateur", "Nom affiché sur le réseau local", "mon-ordinateur")
        .keywords(&["hostname", "nom"])
        .probe(|_| {
            let clean = |o: Option<String>| o.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
            let fixed = clean(cmd::capture("hostnamectl", &["--static"])).or_else(|| clean(files::read("/etc/hostname")));
            match fixed {
                Some(name) => ItemState::value(name.clone()).with_detail(format!("{}.local", name.split('.').next().unwrap_or(&name))),
                // Pas de nom permanent : nom provisoire fourni par le réseau (DHCP)
                None => match clean(files::read("/proc/sys/kernel/hostname")) {
                    Some(t) => ItemState::value(t).with_detail("Nom provisoire donné par le réseau : validez-le pour le garder"),
                    None => ItemState::default(),
                },
            }
        })
        .apply(|_, v| {
            let name = v.as_str().unwrap_or_default().trim().to_string();
            let valid = !name.is_empty()
                && name.len() <= 63
                && !name.starts_with('-')
                && !name.ends_with('-')
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
            if !valid {
                bail!("Nom invalide : lettres sans accent, chiffres et tirets uniquement (63 caractères au plus).");
            }
            cmd::check("hostnamectl", &["set-hostname", &name])?;
            Ok(format!("L'ordinateur s'appelle maintenant « {name} »."))
        });

    s.list("addresses", "Adresses réseau", "Aucune connexion réseau active")
        .probe(|_| ItemState::default().with_rows(addresses()));
}

fn addresses() -> Vec<Row> {
    let Some(out) = cmd::capture("ip", &["-j", "addr", "show", "up"]) else { return vec![] };
    let Ok(Value::Array(ifaces)) = serde_json::from_str::<Value>(&out) else { return vec![] };
    let mut rows = Vec::new();
    for i in ifaces {
        let name = i["ifname"].as_str().unwrap_or_default();
        if name == "lo" || name.starts_with("veth") || name.starts_with("docker") || name.starts_with("br-") {
            continue;
        }
        let kind = if name.starts_with("wl") {
            "Wi-Fi"
        } else if name.starts_with("en") || name.starts_with("eth") {
            "Câble Ethernet"
        } else if name.starts_with("tun") || name.starts_with("wg") || name.starts_with("tailscale") {
            "VPN"
        } else {
            "Interface"
        };
        for a in i["addr_info"].as_array().into_iter().flatten() {
            let (Some(fam), Some(ip)) = (a["family"].as_str(), a["local"].as_str()) else { continue };
            if fam == "inet6" && a["scope"].as_str() != Some("global") {
                continue;
            }
            rows.push(
                Row::new(ip)
                    .subtitle(format!("{kind} · {name}"))
                    .value(if fam == "inet" { "IPv4" } else { "IPv6" }),
            );
        }
    }
    rows
}

/* ───────────── Accès à distance (SSH) ───────────── */

fn ssh_packages() -> Packages {
    Packages::new(&["openssh-server"]).arch(&["openssh"])
}

fn ssh_unit(cx: &Ctx) -> &'static str {
    if cx.family() == Family::Debian { "ssh.service" } else { "sshd.service" }
}

fn ssh_running(cx: &Ctx) -> (bool, systemd::UnitState) {
    let st = systemd::state(ssh_unit(cx));
    let socket = systemd::state(&ssh_unit(cx).replace(".service", ".socket"));
    (st.is_active() || socket.is_active(), st)
}

/// Configuration effective du serveur SSH (`sshd -T`, root uniquement).
fn sshd_effective() -> Option<BTreeMap<String, String>> {
    let out = cmd::capture("sshd", &["-T"]).or_else(|| cmd::capture("/usr/sbin/sshd", &["-T"]))?;
    Some(
        out.lines()
            .filter_map(|l| l.split_once(' ').map(|(k, v)| (k.to_lowercase(), v.trim().to_string())))
            .collect(),
    )
}

/// Valeur effective, ou l'état « indisponible » à afficher tel quel.
#[allow(clippy::result_large_err)]
fn ssh_policy_probe(cx: &Ctx, key: &str) -> Result<String, ItemState> {
    if !pkg::all_installed(cx, &ssh_packages()) {
        return Err(ItemState::unavailable("Activez d'abord l'accès à distance (SSH)."));
    }
    let Some(cfg) = sshd_effective() else {
        return Err(ItemState::unavailable("Lecture de la configuration SSH impossible sans droits d'administration."));
    };
    cfg.get(key).cloned().ok_or_else(|| ItemState::unavailable("Paramètre absent de la configuration SSH."))
}

/// Écrit une directive dans le fichier de Musubi (prioritaire), vérifie la
/// configuration puis recharge le service. Restaure en cas d'erreur.
fn sshd_set(cx: &mut Ctx, key: &str, value: &str) -> Result<()> {
    let old = files::read(SSHD_DROPIN);
    let mut lines: Vec<String> = old
        .as_deref()
        .unwrap_or("# Géré par Musubi (Tsunagu). Prioritaire sur /etc/ssh/sshd_config.\n")
        .lines()
        .filter(|l| !l.trim().to_lowercase().starts_with(&key.to_lowercase()))
        .map(String::from)
        .collect();
    lines.push(format!("{key} {value}"));
    files::write(cx, SSHD_DROPIN, &(lines.join("\n") + "\n"), 0o644)?;
    if let Err(e) = cmd::check("sshd", &["-t"]) {
        match old {
            Some(t) => files::write(cx, SSHD_DROPIN, &t, 0o644)?,
            None => files::remove(cx, SSHD_DROPIN)?,
        }
        return Err(e.context("Configuration SSH refusée : modification annulée."));
    }
    let (running, _) = ssh_running(cx);
    if running {
        systemd::reload_or_restart(cx, ssh_unit(cx))?;
    }
    Ok(())
}

fn remote(m: &mut Module) {
    let mut s = m.section(
        "remote",
        "Accès à distance",
        "Se connecter à cet ordinateur depuis un autre, en ligne de commande (SSH) ou par transfert de fichiers (SFTP).",
    );
    s.toggle("ssh", "Accès à distance (SSH)", "Connexion sécurisée et transfert de fichiers SFTP")
        .packages(&["openssh-server"])
        .keywords(&["ssh", "sftp", "distance", "terminal"])
        .confirm_off("Les sessions SSH en cours seront coupées et cet ordinateur ne sera plus joignable à distance.")
        .probe(|cx| {
            if !pkg::all_installed(cx, &ssh_packages()) {
                return ItemState::value(false).with_detail("Non installé : sera installé à l'activation");
            }
            let (on, st) = ssh_running(cx);
            let mut detail = systemd::describe(&st);
            if on {
                detail = "En marche · port 22".to_string();
                if let Some(n) = firewall::note(&firewall::SSH) {
                    detail.push_str(&format!(" · {n}"));
                }
            }
            ItemState::value(on).with_detail(detail).with_health(if on { Health::Good } else { Health::Neutral })
        })
        .apply(|cx, v| {
            let unit = ssh_unit(cx);
            if v.as_bool() == Some(true) {
                pkg::install(cx, &ssh_packages())?;
                systemd::enable_now(cx, unit)?;
                firewall::open(cx, &firewall::SSH)?;
                Ok("Accès à distance activé.".into())
            } else {
                systemd::disable_now(cx, &unit.replace(".service", ".socket"))?;
                systemd::disable_now(cx, unit)?;
                firewall::close(cx, &firewall::SSH)?;
                Ok("Accès à distance désactivé.".into())
            }
        });

    s.toggle("ssh_password", "Connexion par mot de passe", "Désactivé : seules les clés SSH sont acceptées (plus sûr)")
        .advanced()
        .probe(|cx| match ssh_policy_probe(cx, "passwordauthentication") {
            Ok(v) => ItemState::value(v == "yes"),
            Err(st) => st,
        })
        .apply(|cx, v| {
            let on = v.as_bool() == Some(true);
            sshd_set(cx, "PasswordAuthentication", if on { "yes" } else { "no" })?;
            Ok(if on { "Connexion par mot de passe autorisée." } else { "Connexion par clé uniquement." }.into())
        });

    s.choice(
        "ssh_root",
        "Connexion du compte root",
        "Compte administrateur via SSH",
        &[("no", "Interdite"), ("prohibit-password", "Par clé uniquement"), ("yes", "Autorisée")],
    )
    .advanced()
    .probe(|cx| match ssh_policy_probe(cx, "permitrootlogin") {
        Ok(v) => ItemState::value(if v == "without-password" { "prohibit-password".to_string() } else { v }),
        Err(st) => st,
    })
    .apply(|cx, v| {
        sshd_set(cx, "PermitRootLogin", v.as_str().unwrap_or("no"))?;
        Ok("Règle de connexion root mise à jour.".into())
    });
}

/* ───────────── Partage de fichiers ───────────── */

fn samba_packages() -> Packages {
    Packages::new(&["samba"])
}

fn samba_unit(cx: &Ctx) -> &'static str {
    if cx.family() == Family::Debian { "smbd.service" } else { "smb.service" }
}

fn samba_active(cx: &Ctx) -> bool {
    pkg::all_installed(cx, &samba_packages()) && systemd::state(samba_unit(cx)).is_active()
}

fn testparm(param: &str) -> Option<String> {
    cmd::capture("testparm", &["-s", "--parameter-name", param])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn usershare_path() -> String {
    testparm("usershare path").unwrap_or_else(|| "/var/lib/samba/usershares".into())
}

fn in_group(user: &str, group: &str) -> bool {
    files::read("/etc/group").is_some_and(|t| {
        t.lines().any(|l| {
            let f: Vec<&str> = l.split(':').collect();
            f.len() >= 4 && f[0] == group && f[3].split(',').any(|u| u == user)
        })
    })
}

const MINIMAL_SMB_CONF: &str = "# Créé par Musubi (Tsunagu)\n[global]\n   workgroup = WORKGROUP\n   server string = %h\n   server role = standalone server\n   map to guest = bad user\n";

fn sharing(m: &mut Module) {
    let mut s = m.section(
        "sharing",
        "Partage de fichiers",
        "Rendre des dossiers accessibles aux autres ordinateurs du réseau local (Windows, macOS, Linux).",
    );
    s.toggle("samba", "Partage Windows (Samba)", "Compatible avec Windows, macOS, Linux, téléphones et téléviseurs")
        .packages(&["samba"])
        .keywords(&["smb", "cifs", "windows", "partage"])
        .confirm_off("Les autres ordinateurs ne pourront plus accéder aux dossiers partagés.")
        .probe(|cx| {
            if !pkg::all_installed(cx, &samba_packages()) {
                return ItemState::value(false).with_detail("Non installé : sera installé à l'activation");
            }
            let st = systemd::state(samba_unit(cx));
            let mut detail = systemd::describe(&st);
            if st.is_active()
                && let Some(n) = firewall::note(&firewall::SAMBA) {
                    detail.push_str(&format!(" · {n}"));
                }
            ItemState::value(st.is_active())
                .with_detail(detail)
                .with_health(if st.is_failed() { Health::Error } else if st.is_active() { Health::Good } else { Health::Neutral })
        })
        .apply(|cx, v| {
            if v.as_bool() == Some(true) {
                pkg::install(cx, &samba_packages())?;
                if !Path::new(SMB_CONF).exists() {
                    files::write(cx, SMB_CONF, MINIMAL_SMB_CONF, 0o644)?;
                }
                systemd::enable_now(cx, samba_unit(cx))?;
                firewall::open(cx, &firewall::SAMBA)?;
                Ok("Partage Windows activé.".into())
            } else {
                systemd::disable_now(cx, samba_unit(cx))?;
                if cx.family() == Family::Debian {
                    systemd::disable_now(cx, "nmbd.service")?;
                }
                firewall::close(cx, &firewall::SAMBA)?;
                Ok("Partage Windows désactivé.".into())
            }
        });

    s.toggle(
        "usershares",
        "Partager depuis le gestionnaire de fichiers",
        "Clic droit sur un dossier → Partager, sans droits d'administration",
    )
    .keywords(&["usershare", "nautilus", "dolphin", "clic droit"])
    .probe(|cx| {
        if !samba_active(cx) {
            return ItemState::unavailable("Activez d'abord le partage Windows (Samba).");
        }
        let max: u32 = testparm("usershare max shares").and_then(|v| v.parse().ok()).unwrap_or(0);
        let path = usershare_path();
        let member = cx.caller.as_ref().is_none_or(|c| in_group(&c.name, USERSHARE_GROUP));
        let on = max > 0 && Path::new(&path).is_dir() && member;
        let count = std::fs::read_dir(&path).map(|r| r.count()).unwrap_or(0);
        let st = ItemState::value(on);
        if on { st.with_detail(format!("{count} dossier(s) partagé(s) par les utilisateurs")) } else { st }
    })
    .apply(|cx, v| {
        let path = usershare_path();
        let text = files::read(SMB_CONF).unwrap_or_else(|| MINIMAL_SMB_CONF.into());
        if v.as_bool() == Some(true) {
            let caller = cx.require_caller()?.clone();
            if !cmd::ok("getent", &["group", USERSHARE_GROUP]) {
                cmd::check("groupadd", &["--system", USERSHARE_GROUP])?;
                cx.record(Change::Other { description: format!("Groupe {USERSHARE_GROUP} créé") });
            }
            std::fs::create_dir_all(&path)?;
            cmd::check("chown", &[&format!("root:{USERSHARE_GROUP}"), &path])?;
            cmd::check("chmod", &["1770", &path])?;
            let mut t = musubi_sdk::files::ini::set(&text, "global", "usershare path", Some(&path));
            t = musubi_sdk::files::ini::set(&t, "global", "usershare max shares", Some("100"));
            t = musubi_sdk::files::ini::set(&t, "global", "usershare allow guests", Some("yes"));
            t = musubi_sdk::files::ini::set(&t, "global", "usershare owner only", Some("yes"));
            files::write(cx, SMB_CONF, &t, 0o644)?;
            let was_member = in_group(&caller.name, USERSHARE_GROUP);
            if !was_member {
                cmd::check("usermod", &["-aG", USERSHARE_GROUP, &caller.name])?;
                cx.record(Change::Other { description: format!("{} ajouté au groupe {USERSHARE_GROUP}", caller.name) });
            }
            systemd::reload_or_restart(cx, samba_unit(cx))?;
            let _ = was_member;
            Ok("Partage depuis le gestionnaire de fichiers activé.".into())
        } else {
            let t = musubi_sdk::files::ini::set(&text, "global", "usershare max shares", Some("0"));
            files::write(cx, SMB_CONF, &t, 0o644)?;
            systemd::reload_or_restart(cx, samba_unit(cx))?;
            Ok("Partage depuis le gestionnaire de fichiers désactivé.".into())
        }
    });

    s.list("my_shares", "Mes dossiers partagés", "Aucun dossier partagé")
        .user()
        .probe(|_| {
            if !cmd::exists("net") {
                return ItemState::unavailable("Samba n'est pas installé.");
            }
            let Some(out) = net_usershare(&["info"]).ok().filter(cmd::Output::success).map(|o| o.stdout) else {
                return ItemState::default().with_rows(vec![]);
            };
            let rows = parse_usershares(&out)
                .into_iter()
                .map(|(name, path, guest)| {
                    Row::new(&name)
                        .subtitle(path)
                        .value(if guest { "Accès libre, lecture seule" } else { "Avec mot de passe" })
                        .action(RowAction { item: "unshare".into(), label: "Retirer".into(), value: json!(name), destructive: true, input: None })
                })
                .collect();
            ItemState::default().with_rows(rows)
        });

    s.action("share_folder", "Partager un dossier", "Accessible en lecture depuis les autres ordinateurs", "Choisir…")
        .user()
        .input(InputKind::Folder, "Dossier à partager")
        .keywords(&["partager", "dossier"])
        .probe(|cx| {
            if !cmd::exists("net") {
                return ItemState::unavailable("Activez d'abord le partage Windows (Samba).");
            }
            match &cx.caller {
                Some(c) if !in_group(&c.name, USERSHARE_GROUP) => {
                    ItemState::unavailable("Activez « Partager depuis le gestionnaire de fichiers ».")
                }
                _ => ItemState::default(),
            }
        })
        .apply(|_, v| {
            let path = v.as_str().unwrap_or_default();
            let p = Path::new(path);
            if !p.is_dir() {
                bail!("Dossier introuvable : {path}");
            }
            let base = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "partage".into());
            let name = share_name(&base);
            let out = net_usershare(&["add", &name, path, "Partagé avec Musubi", "Everyone:R", "guest_ok=y"])?;
            if !out.success() {
                let err = format!("{}{}", out.stdout, out.stderr);
                if err.contains("Permission denied") || err.contains("cannot open") {
                    bail!("Le partage depuis le gestionnaire de fichiers n'est pas autorisé pour votre compte : activez-le dans cette page.");
                }
                bail!("Partage impossible : {}", err.trim());
            }
            let readable = std::fs::metadata(p).map(|m| {
                use std::os::unix::fs::PermissionsExt;
                m.permissions().mode() & 0o005 == 0o005
            });
            let mut msg = format!("« {base} » est partagé sous le nom {name}.");
            if readable.is_ok_and(|r| !r) {
                msg.push_str(" Accès libre impossible : le dossier n'est lisible que par vous ; connectez-vous avec votre compte depuis l'autre ordinateur.");
            }
            Ok(msg)
        });

    s.action("unshare", "Retirer un partage", "Nom du partage", "Retirer")
        .user()
        .hidden()
        .destructive()
        .apply(|_, v| {
            let name = v.as_str().unwrap_or_default();
            let out = net_usershare(&["delete", name])?;
            if !out.success() {
                bail!("Retrait impossible : {}", format!("{}{}", out.stdout, out.stderr).trim());
            }
            Ok(format!("Le partage {name} est retiré."))
        });

    s.action("smb_password", "Mot de passe de partage", "Pour accéder à vos dossiers depuis un autre ordinateur", "Définir…")
        .input(InputKind::Password, "Nouveau mot de passe de partage")
        .advanced()
        .probe(|cx| {
            if !samba_active(cx) {
                return ItemState::unavailable("Activez d'abord le partage Windows (Samba).");
            }
            let Some(c) = &cx.caller else { return ItemState::default() };
            let known = cmd::capture("pdbedit", &["-L"]).is_some_and(|o| o.lines().any(|l| l.split(':').next() == Some(&c.name)));
            ItemState::default().with_detail(if known { format!("Défini pour {}", c.name) } else { format!("Pas encore défini pour {}", c.name) })
        })
        .apply(|cx, v| {
            let user = cx.require_caller()?.name.clone();
            let pw = v.as_str().unwrap_or_default();
            if pw.chars().count() < 6 {
                bail!("Mot de passe trop court (6 caractères minimum).");
            }
            let mut child = std::process::Command::new("smbpasswd")
                .args(["-s", "-a", &user])
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::piped())
                .spawn()?;
            {
                use std::io::Write;
                let mut stdin = child.stdin.take().ok_or_else(|| anyhow!("smbpasswd"))?;
                writeln!(stdin, "{pw}\n{pw}")?;
            }
            let out = child.wait_with_output()?;
            if !out.status.success() {
                bail!("smbpasswd a échoué : {}", String::from_utf8_lossy(&out.stderr).trim());
            }
            cmd::check("smbpasswd", &["-e", &user])?;
            cx.record(Change::Other { description: format!("Mot de passe de partage défini pour {user}") });
            Ok(format!("Mot de passe de partage défini pour {user}."))
        });

    s.list("shares", "Partages définis par l'administrateur", "Aucun partage dans smb.conf")
        .advanced()
        .probe(|cx| {
            if !pkg::all_installed(cx, &samba_packages()) {
                return ItemState::unavailable("Samba n'est pas installé.");
            }
            let text = files::read(SMB_CONF).unwrap_or_default();
            let rows = musubi_sdk::files::ini::sections(&text)
                .into_iter()
                .filter(|s| !matches!(s.as_str(), "global" | "printers" | "print$"))
                .map(|name| {
                    let path = musubi_sdk::files::ini::get(&text, &name, "path").unwrap_or_else(|| {
                        if name == "homes" { "Dossier personnel de chaque utilisateur".into() } else { String::new() }
                    });
                    let ro = musubi_sdk::files::ini::get(&text, &name, "read only")
                        .or_else(|| musubi_sdk::files::ini::get(&text, &name, "writable").map(|w| if w == "yes" { "no".into() } else { "yes".into() }))
                        .unwrap_or_else(|| "yes".into());
                    Row::new(&name).subtitle(path).value(if ro == "no" { "Lecture et écriture" } else { "Lecture seule" })
                })
                .collect();
            ItemState::default().with_rows(rows)
        });

    s.toggle("nfs", "Partage NFS", "Partage entre ordinateurs Linux (dossiers déclarés dans /etc/exports)")
        .advanced()
        .packages(&["nfs-kernel-server", "nfs-utils"])
        .keywords(&["nfs", "exports"])
        .confirm_off("Les ordinateurs qui utilisent ces partages NFS perdront l'accès.")
        .probe(|cx| {
            if !pkg::all_installed(cx, &nfs_packages()) {
                return ItemState::value(false).with_detail("Non installé : sera installé à l'activation");
            }
            let st = systemd::state("nfs-server.service");
            ItemState::value(st.is_active()).with_detail(systemd::describe(&st))
        })
        .apply(|cx, v| {
            if v.as_bool() == Some(true) {
                pkg::install(cx, &nfs_packages())?;
                systemd::enable_now(cx, "nfs-server.service")?;
                firewall::open(cx, &firewall::NFS)?;
                Ok("Partage NFS activé.".into())
            } else {
                systemd::disable_now(cx, "nfs-server.service")?;
                firewall::close(cx, &firewall::NFS)?;
                Ok("Partage NFS désactivé.".into())
            }
        });

    s.list("exports", "Dossiers exportés en NFS", "Aucun dossier exporté")
        .advanced()
        .probe(|_| {
            let mut text = files::read("/etc/exports").unwrap_or_default();
            if let Ok(rd) = std::fs::read_dir("/etc/exports.d") {
                for e in rd.flatten() {
                    text.push_str(&files::read(e.path()).unwrap_or_default());
                    text.push('\n');
                }
            }
            let rows = text
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty() && !l.starts_with('#'))
                .map(|l| {
                    let (path, clients) = l.split_once(char::is_whitespace).unwrap_or((l, ""));
                    Row::new(path).subtitle(clients.trim())
                })
                .collect();
            ItemState::default().with_rows(rows)
        });
}

fn nfs_packages() -> Packages {
    Packages::new(&["nfs-utils"]).debian(&["nfs-kernel-server"]).suse(&["nfs-kernel-server"])
}

fn current_groups_contain(group: &str) -> bool {
    let Some(gid) = files::read("/etc/group").and_then(|t| {
        t.lines().find_map(|l| {
            let f: Vec<&str> = l.split(':').collect();
            (f.len() >= 3 && f[0] == group).then(|| f[2].to_string())
        })
    }) else {
        return false;
    };
    files::read("/proc/self/status").is_some_and(|s| {
        s.lines()
            .find(|l| l.starts_with("Groups:"))
            .is_some_and(|l| l.split_whitespace().skip(1).any(|g| g == gid))
    })
}

/// `net usershare …` avec le groupe sambashare, même si la session ouverte
/// ne le connaît pas encore (ajout récent) : `sg` relit l'appartenance au
/// groupe, sans mot de passe pour un membre inscrit. Évite de fermer la session.
fn net_usershare(args: &[&str]) -> Result<cmd::Output> {
    let me = std::env::var("USER").unwrap_or_default();
    if !current_groups_contain(USERSHARE_GROUP) && in_group(&me, USERSHARE_GROUP) && cmd::exists("sg") {
        let line = std::iter::once("net").chain(std::iter::once("usershare")).chain(args.iter().copied()).map(shell_quote).collect::<Vec<_>>().join(" ");
        return cmd::run("sg", &[USERSHARE_GROUP, "-c", &line]);
    }
    let mut a = vec!["usershare"];
    a.extend_from_slice(args);
    cmd::run("net", &a)
}

/// Protège un argument pour un shell (`sg -c`).
fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

fn share_name(base: &str) -> String {
    let mut n: String = base
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .take(40)
        .collect();
    if n.is_empty() {
        n = "partage".into();
    }
    n
}

/// Analyse la sortie de `net usershare info` : (nom, chemin, accès invité).
fn parse_usershares(text: &str) -> Vec<(String, String, bool)> {
    let mut out = Vec::new();
    let mut cur: Option<(String, String, bool)> = None;
    for line in text.lines() {
        let l = line.trim();
        if let Some(name) = l.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            if let Some(c) = cur.take() {
                out.push(c);
            }
            cur = Some((name.to_string(), String::new(), false));
        } else if let (Some(c), Some((k, v))) = (cur.as_mut(), l.split_once('=')) {
            match k.trim() {
                "path" => c.1 = v.trim().to_string(),
                "guest_ok" => c.2 = v.trim() == "y",
                _ => {}
            }
        }
    }
    out.extend(cur);
    out
}

/* ───────────── Découverte du réseau ───────────── */

fn avahi_packages() -> Packages {
    Packages::new(&["avahi", "avahi-tools"]).debian(&["avahi-daemon", "avahi-utils"]).suse(&["avahi", "avahi-utils"]).arch(&["avahi"])
}

fn discovery(m: &mut Module) {
    let mut s = m.section(
        "discovery",
        "Découverte du réseau",
        "Trouver les autres appareils du réseau local et être trouvé par eux, sans saisir d'adresse.",
    );
    s.toggle("avahi", "Visible sur le réseau local", "Les autres appareils trouvent cet ordinateur sous le nom « nom.local »")
        .packages(&["avahi-daemon"])
        .keywords(&["mdns", "avahi", "bonjour", "zeroconf"])
        .probe(|cx| {
            if !pkg::all_installed(cx, &avahi_packages()) {
                return ItemState::value(false).with_detail("Non installé : sera installé à l'activation");
            }
            let st = systemd::state("avahi-daemon.service");
            ItemState::value(st.is_active()).with_detail(systemd::describe(&st))
        })
        .apply(|cx, v| {
            if v.as_bool() == Some(true) {
                pkg::install(cx, &avahi_packages())?;
                systemd::enable_now(cx, "avahi-daemon.service")?;
                firewall::open(cx, &firewall::MDNS)?;
                Ok("Cet ordinateur est visible sur le réseau local.".into())
            } else {
                systemd::disable_now(cx, "avahi-daemon.socket")?;
                systemd::disable_now(cx, "avahi-daemon.service")?;
                firewall::close(cx, &firewall::MDNS)?;
                Ok("Cet ordinateur n'est plus annoncé sur le réseau local.".into())
            }
        });

    s.toggle("wsdd", "Visible par Windows", "Apparaît dans « Réseau » de l'explorateur Windows")
        .packages(&["wsdd"])
        .keywords(&["windows", "wsdd", "voisinage"])
        .probe(|cx| {
            let pk = Packages::new(&["wsdd"]);
            if !pkg::all_installed(cx, &pk) {
                let st = ItemState::value(false).with_detail("Non installé : sera installé à l'activation");
                return if samba_active(cx) { st } else { st.with_reason("Utile avec le partage Windows (Samba).") };
            }
            let st = systemd::state("wsdd.service");
            ItemState::value(st.is_active()).with_detail(systemd::describe(&st))
        })
        .apply(|cx, v| {
            if v.as_bool() == Some(true) {
                pkg::install(cx, &Packages::new(&["wsdd"]))?;
                systemd::enable_now(cx, "wsdd.service")?;
                firewall::open(cx, &firewall::WSDD)?;
                Ok("Cet ordinateur apparaît dans le réseau Windows.".into())
            } else {
                systemd::disable_now(cx, "wsdd.service")?;
                firewall::close(cx, &firewall::WSDD)?;
                Ok("Cet ordinateur n'apparaît plus dans le réseau Windows.".into())
            }
        });

    s.action("scan", "Appareils du réseau local", "Ordinateurs, partages et imprimantes annoncés sur le réseau", "Rechercher")
        .user()
        .keywords(&["scanner", "réseau", "machines", "découvrir"])
        .probe(|_| {
            if cmd::exists("avahi-browse") {
                ItemState::default()
            } else {
                ItemState::unavailable("Activez « Visible sur le réseau local » pour pouvoir rechercher.")
            }
        })
        .apply(|cx, _| {
            cx.progress("Recherche des appareils du réseau local…");
            // -t : s'arrête une fois le cache parcouru ; borné au cas où le réseau ne répond pas
            let out = cmd::run_timeout("avahi-browse", &["-atrpk"], Duration::from_secs(6))
                .map(|o| o.stdout)
                .unwrap_or_default();
            let rows = parse_avahi(&out);
            let n = rows.len();
            cx.set_rows(rows);
            Ok(match n {
                0 => "Aucun appareil annoncé sur le réseau local.".into(),
                1 => "1 appareil trouvé.".into(),
                n => format!("{n} appareils trouvés."),
            })
        });
}

/// Regroupe les services annoncés par appareil.
fn parse_avahi(text: &str) -> Vec<Row> {
    let mut hosts: BTreeMap<String, (String, Vec<&'static str>)> = BTreeMap::new();
    for line in text.lines() {
        let f: Vec<&str> = line.split(';').collect();
        if f.len() < 9 || f[0] != "=" {
            continue;
        }
        let (proto, stype, host, addr) = (f[2], f[4], f[6], f[7]);
        let label = match stype {
            "_smb._tcp" => "Partage Windows",
            "_sftp-ssh._tcp" | "_ssh._tcp" => "SSH",
            "_nfs._tcp" => "NFS",
            "_ipp._tcp" | "_ipps._tcp" | "_printer._tcp" | "_pdl-datastream._tcp" => "Imprimante",
            "_uscan._tcp" | "_uscans._tcp" | "_scanner._tcp" => "Scanner",
            "_airplay._tcp" | "_raop._tcp" => "AirPlay",
            "_googlecast._tcp" => "Chromecast",
            "_hashi._tcp" => "Hashi",
            "_workstation._tcp" | "_device-info._tcp" => "Ordinateur",
            "_http._tcp" | "_https._tcp" => "Page web",
            _ => continue,
        };
        let host = host.trim_end_matches(".local").to_string();
        let e = hosts.entry(host).or_insert_with(|| (String::new(), Vec::new()));
        if e.0.is_empty() || (proto == "IPv4" && e.0.contains(':')) {
            e.0 = addr.to_string();
        }
        if !e.1.contains(&label) {
            e.1.push(label);
        }
    }
    hosts
        .into_iter()
        .map(|(host, (addr, services))| {
            // Ouvrir directement ses partages dans le gestionnaire de fichiers
            let uri = if services.contains(&"Partage Windows") {
                Some(format!("smb://{host}.local/"))
            } else if services.contains(&"SSH") {
                Some(format!("sftp://{host}.local/"))
            } else {
                None
            };
            let row = Row::new(&host).subtitle(services.join(" · ")).value(addr);
            match uri {
                Some(u) => row.action(RowAction { item: "open_network".into(), label: "Ouvrir".into(), value: json!(u), destructive: false, input: None }),
                None => row,
            }
        })
        .collect()
}

/* ───────────── Dossiers des autres ordinateurs ───────────── */

const NETWORK_SCHEMES: &[&str] = &["smb", "sftp", "ssh", "nfs", "ftp", "ftps", "dav", "davs", "afp"];

/// Marque-pages du gestionnaire de fichiers (GTK : Nautilus, Nemo, sélecteurs de fichiers).
fn bookmarks_path() -> std::path::PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| musubi_sdk::core::paths::home_dir().join(".config"));
    base.join("gtk-3.0/bookmarks")
}

fn read_bookmarks() -> Vec<(String, Option<String>)> {
    files::read(bookmarks_path())
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| match l.split_once(' ') {
            Some((u, n)) => (u.to_string(), Some(n.trim().to_string())),
            None => (l.trim().to_string(), None),
        })
        .collect()
}

fn scheme(uri: &str) -> &str {
    uri.split("://").next().unwrap_or_default()
}

/// Adresse saisie → URI : accepte « \\PC\partage », « PC/partage », « smb://… ».
fn normalize_uri(input: &str) -> Result<String> {
    let t = input.trim();
    if t.is_empty() {
        bail!("Indiquez l'adresse du dossier partagé.");
    }
    let uri = if let Some(rest) = t.strip_prefix("\\\\") {
        format!("smb://{}", rest.replace('\\', "/"))
    } else if t.contains("://") {
        t.to_string()
    } else {
        format!("smb://{}", t.trim_start_matches('/').replace('\\', "/"))
    };
    if !NETWORK_SCHEMES.contains(&scheme(&uri)) {
        bail!("Adresse non reconnue. Exemples : smb://ordinateur/partage, sftp://ordinateur/dossier, \\\\ordinateur\\partage");
    }
    if uri.chars().any(|c| c.is_control() || c == '"' || c == '\'') {
        bail!("Adresse invalide.");
    }
    // Les marque-pages séparent l'adresse du nom par une espace
    Ok(uri.replace(' ', "%20"))
}

/// « smb://pc/Musique » → « Musique sur pc »
fn network_label(uri: &str) -> String {
    let rest = uri.split("://").nth(1).unwrap_or(uri);
    let mut parts = rest.split('/').filter(|p| !p.is_empty());
    let host = parts.next().unwrap_or(rest).trim_end_matches(".local");
    let host = host.rsplit('@').next().unwrap_or(host);
    match parts.next_back() {
        Some(share) => format!("{} sur {host}", share.replace("%20", " ")),
        None => format!("Partages de {host}"),
    }
}

fn network_folders(m: &mut Module) {
    let mut s = m.section(
        "network_folders",
        "Dossiers des autres ordinateurs",
        "Ouvrez un dossier partagé par un autre ordinateur du réseau. Il reste ensuite dans la barre latérale du gestionnaire de fichiers.",
    );
    s.list("network_bookmarks", "Dossiers réseau mémorisés", "Aucun dossier réseau mémorisé")
        .user()
        .probe(|_| {
            let rows = read_bookmarks()
                .into_iter()
                .filter(|(u, _)| NETWORK_SCHEMES.contains(&scheme(u)))
                .map(|(u, n)| {
                    Row::new(n.unwrap_or_else(|| network_label(&u)))
                        .subtitle(u.replace("%20", " "))
                        .more_action(RowAction { item: "forget_network".into(), label: "Oublier".into(), value: json!(u), destructive: true, input: None })
                        .action(RowAction { item: "open_network".into(), label: "Ouvrir".into(), value: json!(u), destructive: false, input: None })
                })
                .collect();
            ItemState::default().with_rows(rows)
        });

    s.action("open_network", "Ouvrir un dossier réseau", "Adresse donnée par l'autre ordinateur", "Ouvrir…")
        .user()
        .input(InputKind::Text, "Adresse du dossier (exemples : smb://salon/Photos, \\\\salon\\Photos, sftp://serveur/dossier)")
        .keywords(&["monter", "réseau", "smb", "nas", "partage", "ouvrir"])
        .apply(|cx, v| {
            let uri = normalize_uri(v.as_str().unwrap_or_default())?;
            let mut marks = read_bookmarks();
            let known = marks.iter().any(|(u, _)| *u == uri);
            if !known {
                marks.push((uri.clone(), Some(network_label(&uri))));
                let text: String = marks.iter().map(|(u, n)| match n {
                    Some(n) => format!("{u} {n}\n"),
                    None => format!("{u}\n"),
                }).collect();
                files::write(cx, bookmarks_path(), &text, 0o644)?;
            }
            cmd::check("xdg-open", &[&uri]).map_err(|e| e.context("Le gestionnaire de fichiers n'a pas pu ouvrir ce dossier."))?;
            Ok(if known {
                format!("« {} » s'ouvre dans le gestionnaire de fichiers.", network_label(&uri))
            } else {
                format!("« {} » s'ouvre et reste dans la barre latérale du gestionnaire de fichiers.", network_label(&uri))
            })
        });

    s.action("forget_network", "Oublier un dossier réseau", "Adresse", "Oublier")
        .user()
        .hidden()
        .destructive()
        .apply(|cx, v| {
            let uri = v.as_str().unwrap_or_default().to_string();
            let marks: Vec<(String, Option<String>)> = read_bookmarks().into_iter().filter(|(u, _)| *u != uri).collect();
            let text: String = marks.iter().map(|(u, n)| match n {
                Some(n) => format!("{u} {n}\n"),
                None => format!("{u}\n"),
            }).collect();
            files::write(cx, bookmarks_path(), &text, 0o644)?;
            Ok(format!("« {} » est retiré des dossiers mémorisés.", network_label(&uri)))
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn avahi_output_grouped_by_host() {
        let text = "+;eth0;IPv4;bureau;_smb._tcp;local\n\
=;eth0;IPv4;bureau;_smb._tcp;local;bureau.local;192.168.1.50;445;\n\
=;eth0;IPv6;bureau;_smb._tcp;local;bureau.local;fe80::1;445;\n\
=;eth0;IPv4;bureau [aa:bb];_workstation._tcp;local;bureau.local;192.168.1.50;9;\n\
=;eth0;IPv4;HP LaserJet;_ipp._tcp;local;hp.local;192.168.1.20;631;\"txt\"\n\
=;eth0;IPv4;x;_unknown._tcp;local;x.local;1.2.3.4;1;\n";
        let rows = parse_avahi(text);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].title, "bureau");
        assert_eq!(rows[1].title, "hp");
        assert_eq!(rows[0].subtitle.as_deref(), Some("Partage Windows · Ordinateur"));
        assert_eq!(rows[0].value.as_deref(), Some("192.168.1.50"));
    }

    #[test]
    fn usershare_info_parsing() {
        let text = "[Musique]\npath=/home/a/Musique\ncomment=\nusershare_acl=Everyone:R,\nguest_ok=y\n[Docs]\npath=/home/a/Docs\nguest_ok=n\n";
        assert_eq!(
            parse_usershares(text),
            [("Musique".into(), "/home/a/Musique".into(), true), ("Docs".into(), "/home/a/Docs".into(), false)]
        );
        assert_eq!(share_name("Mes photos 2025"), "Mes_photos_2025");
        assert_eq!(normalize_uri("\\\\salon\\Photos de famille").unwrap(), "smb://salon/Photos%20de%20famille");
        assert_eq!(normalize_uri("salon/Musique").unwrap(), "smb://salon/Musique");
        assert_eq!(normalize_uri("sftp://serveur/home").unwrap(), "sftp://serveur/home");
        assert!(normalize_uri("http://site").is_err());
        assert!(normalize_uri("").is_err());
        assert_eq!(network_label("smb://salon.local/Photos%20de%20famille"), "Photos de famille sur salon");
        assert_eq!(network_label("smb://salon.local/"), "Partages de salon");
        assert_eq!(shell_quote("l'été"), "'l'\\''été'");
    }
}

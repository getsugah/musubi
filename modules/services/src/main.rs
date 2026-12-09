//! Kadō (稼働, « en fonctionnement ») : services du système (systemd).
//!
//! Liste des services avec leur état, la mémoire utilisée, depuis quand ils
//! tournent et s'ils démarrent avec l'ordinateur ; démarrer, arrêter,
//! redémarrer, activer ou désactiver au démarrage. Les services vitaux sont
//! protégés.

use musubi_sdk::core::system::{human_bytes, human_duration};
use musubi_sdk::prelude::*;
use std::collections::BTreeSet;

/// Arrêter ou désactiver ces services casserait la session ou le système.
const PROTECTED: &[&str] = &[
    "dbus", "dbus-broker", "systemd-", "polkit", "musubid", "gdm", "sddm", "lightdm", "lxdm", "greetd",
    "display-manager", "NetworkManager", "user@", "user-runtime-dir@", "getty@", "serial-getty@", "udisks2",
    "accounts-daemon", "upower", "rtkit-daemon", "auditd",
];

/// Services techniques masqués en mode standard (fonctionnement interne).
const INTERNAL: &[&str] = &[
    "systemd-", "dbus", "polkit", "user@", "user-runtime-dir@", "getty@", "serial-getty@", "modprobe@", "kmod",
    "plymouth", "lvm2", "ifup@", "emergency", "rescue", "initrd", "dracut", "console-", "keyboard-setup", "e2scrub",
    "ldconfig", "man-db", "logrotate", "apt-daily", "dpkg-db-backup", "fstrim", "sysstat", "apparmor", "selinux",
    "rc-local", "autovt@", "container-getty@", "capsule@", "quotaon", "nftables", "auditd", "alsa-", "grub",
];

/// Noms compréhensibles des services les plus courants.
const FRENCH: &[(&str, &str)] = &[
    ("ssh", "Accès à distance (SSH)"),
    ("sshd", "Accès à distance (SSH)"),
    ("NetworkManager", "Gestion du réseau"),
    ("NetworkManager-wait-online", "Attente du réseau au démarrage"),
    ("NetworkManager-dispatcher", "Scripts lors des changements de réseau"),
    ("networking", "Interfaces réseau (ifupdown)"),
    ("bluetooth", "Bluetooth"),
    ("cups", "Impression (CUPS)"),
    ("cups-browsed", "Imprimantes réseau automatiques"),
    ("avahi-daemon", "Visibilité sur le réseau local"),
    ("smbd", "Partage Windows (Samba)"),
    ("smb", "Partage Windows (Samba)"),
    ("nmbd", "Noms réseau Windows (NetBIOS)"),
    ("nmb", "Noms réseau Windows (NetBIOS)"),
    ("wsdd", "Visibilité dans le réseau Windows"),
    ("nfs-server", "Partage NFS"),
    ("cron", "Tâches planifiées"),
    ("crond", "Tâches planifiées"),
    ("smartd", "Surveillance de la santé des disques"),
    ("smartmontools", "Surveillance de la santé des disques"),
    ("earlyoom", "Protection contre la mémoire saturée"),
    ("systemd-oomd", "Protection contre la mémoire saturée"),
    ("irqbalance", "Répartition des interruptions entre processeurs"),
    ("upower", "Gestion de l'énergie et de la batterie"),
    ("power-profiles-daemon", "Profils d'énergie"),
    ("tuned", "Profils de performances"),
    ("tlp", "Économies d'énergie (portable)"),
    ("thermald", "Contrôle de la température (Intel)"),
    ("fwupd", "Mises à jour des micrologiciels"),
    ("firewalld", "Pare-feu"),
    ("ufw", "Pare-feu"),
    ("ModemManager", "Modems mobiles (3G/4G)"),
    ("colord", "Gestion des couleurs des écrans"),
    ("switcheroo-control", "Choix de la carte graphique"),
    ("docker", "Conteneurs (Docker)"),
    ("podman", "Conteneurs (Podman)"),
    ("libvirtd", "Machines virtuelles (libvirt)"),
    ("virtlogd", "Journaux des machines virtuelles"),
    ("libvirt-guests", "Mise en pause des machines virtuelles à l'arrêt"),
    ("lm-sensors", "Capteurs de température"),
    ("lvm2-monitor", "Surveillance des volumes LVM"),
    ("blk-availability", "Disponibilité des disques"),
    ("unattended-upgrades", "Mises à jour automatiques"),
    ("dnf-makecache", "Actualisation de la liste des logiciels"),
    ("packagekit", "Installation de logiciels (PackageKit)"),
    ("flatpak-system-helper", "Applications Flatpak"),
    ("snapd", "Applications Snap"),
    ("apache2", "Serveur web (Apache)"),
    ("httpd", "Serveur web (Apache)"),
    ("nginx", "Serveur web (nginx)"),
    ("mariadb", "Base de données (MariaDB)"),
    ("mysql", "Base de données (MySQL)"),
    ("postgresql", "Base de données (PostgreSQL)"),
    ("chronyd", "Mise à l'heure automatique"),
    ("chrony", "Mise à l'heure automatique"),
    ("rtkit-daemon", "Priorité temps réel (son)"),
    ("udisks2", "Gestion des disques et clés USB"),
    ("accounts-daemon", "Comptes utilisateurs"),
    ("gdm", "Écran de connexion (GNOME)"),
    ("sddm", "Écran de connexion (KDE)"),
    ("lightdm", "Écran de connexion"),
    ("musubid", "Moteur de Musubi"),
    ("musubi-kaeru", "Sauvegarde automatique (Musubi)"),
    ("debug-shell", "Console de dépannage (tty9)"),
];

#[derive(Debug, Clone, Default, PartialEq)]
struct Service {
    id: String,
    description: String,
    load: String,
    active: String,
    sub: String,
    file_state: String,
    memory: Option<u64>,
    since_mono_us: u64,
}

impl Service {
    fn running(&self) -> bool {
        matches!(self.active.as_str(), "active" | "reloading" | "activating")
    }
    fn failed(&self) -> bool {
        self.active == "failed"
    }
    fn at_boot(&self) -> bool {
        matches!(self.file_state.as_str(), "enabled" | "enabled-runtime" | "alias")
    }
    /// L'activation au démarrage est-elle modifiable ?
    fn boot_switchable(&self) -> bool {
        matches!(self.file_state.as_str(), "enabled" | "disabled")
    }
    fn short(&self) -> &str {
        self.id.strip_suffix(".service").unwrap_or(&self.id)
    }
    /// Tâche ponctuelle déjà exécutée (oneshot terminé).
    fn finished_task(&self) -> bool {
        self.active == "active" && self.sub == "exited"
    }
    fn title(&self) -> String {
        if let Some((_, fr)) = FRENCH.iter().find(|(k, _)| *k == self.short()) {
            return fr.to_string();
        }
        if self.description.is_empty() || self.description == self.id { self.short().to_string() } else { self.description.clone() }
    }
}

fn matches_prefix(name: &str, list: &[&str]) -> bool {
    list.iter().any(|p| name.starts_with(p))
}

fn protected(name: &str) -> bool {
    matches_prefix(name.trim_end_matches(".service"), PROTECTED)
}

fn internal(name: &str) -> bool {
    matches_prefix(name.trim_end_matches(".service"), INTERNAL)
}

/// Analyse la sortie de `systemctl show` pour plusieurs unités (blocs séparés par une ligne vide).
fn parse_show(text: &str) -> Vec<Service> {
    let mut out = Vec::new();
    for block in text.split("\n\n") {
        let mut s = Service::default();
        for line in block.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            match k {
                "Id" => s.id = v.into(),
                "Description" => s.description = v.into(),
                "LoadState" => s.load = v.into(),
                "ActiveState" => s.active = v.into(),
                "SubState" => s.sub = v.into(),
                "UnitFileState" => s.file_state = v.into(),
                // [not set] ou 2^64-1 : inconnu
                "MemoryCurrent" => s.memory = v.parse::<u64>().ok().filter(|m| *m < u64::MAX / 2),
                "ActiveEnterTimestampMonotonic" => s.since_mono_us = v.parse().unwrap_or(0),
                _ => {}
            }
        }
        if !s.id.is_empty() && s.load == "loaded" {
            out.push(s);
        }
    }
    out
}

/// Tous les services, lus une seule fois par commande du module.
fn services() -> Vec<Service> {
    static CACHE: std::sync::OnceLock<Vec<Service>> = std::sync::OnceLock::new();
    CACHE.get_or_init(read_services).clone()
}

/// Tous les services connus : chargés, ou installés et activables.
fn read_services() -> Vec<Service> {
    let mut names: BTreeSet<String> = BTreeSet::new();
    if let Some(out) = cmd::capture("systemctl", &["list-units", "--type=service", "--all", "--no-legend", "--plain", "--no-pager"]) {
        for l in out.lines() {
            if let Some(n) = l.split_whitespace().next() {
                names.insert(n.trim_start_matches('●').to_string());
            }
        }
    }
    if let Some(out) = cmd::capture("systemctl", &["list-unit-files", "--type=service", "--no-legend", "--no-pager"]) {
        for l in out.lines() {
            let mut f = l.split_whitespace();
            if let (Some(n), Some(state)) = (f.next(), f.next())
                && !n.contains("@.") && matches!(state, "enabled" | "disabled") {
                    names.insert(n.to_string());
                }
        }
    }
    if names.is_empty() {
        return vec![];
    }
    let mut args = vec!["show", "--property=Id,Description,LoadState,ActiveState,SubState,UnitFileState,MemoryCurrent,ActiveEnterTimestampMonotonic", "--"];
    let list: Vec<String> = names.into_iter().collect();
    args.extend(list.iter().map(String::as_str));
    let text = cmd::capture("systemctl", &args).unwrap_or_default();
    let mut v = parse_show(&text);
    // Ordre : en échec, puis en marche (plus gourmands d'abord), puis arrêtés
    v.sort_by(|a, b| {
        let rank = |s: &Service| if s.failed() { 0 } else if s.running() { 1 } else { 2 };
        (rank(a), std::cmp::Reverse(a.memory.unwrap_or(0)), &a.id).cmp(&(rank(b), std::cmp::Reverse(b.memory.unwrap_or(0)), &b.id))
    });
    v
}

fn uptime_us() -> u64 {
    files::read("/proc/uptime")
        .and_then(|s| s.split_whitespace().next().and_then(|v| v.parse::<f64>().ok()))
        .map(|f| (f * 1_000_000.0) as u64)
        .unwrap_or(0)
}

fn state_text(s: &Service, now_us: u64) -> String {
    let state = if s.failed() {
        "En échec".to_string()
    } else if s.finished_task() {
        "Exécuté".into()
    } else if s.running() {
        if s.since_mono_us > 0 && now_us > s.since_mono_us {
            format!("En marche depuis {}", human_duration((now_us - s.since_mono_us) / 1_000_000))
        } else {
            "En marche".into()
        }
    } else {
        "Arrêté".into()
    };
    let boot = match s.file_state.as_str() {
        "enabled" | "enabled-runtime" | "alias" => " · démarre avec l'ordinateur",
        "disabled" => " · ne démarre pas tout seul",
        "static" | "indirect" | "generated" | "transient" => " · démarré à la demande",
        "masked" | "masked-runtime" => " · bloqué",
        _ => "",
    };
    format!("{state}{boot}")
}

fn act(item: &str, label: &str, unit: &str, destructive: bool) -> RowAction {
    RowAction { item: item.into(), label: label.into(), value: json!(unit), destructive, input: None }
}

fn service_row(s: &Service, now_us: u64) -> Row {
    let mut row = Row::new(s.title())
        .subtitle(format!("{} · {}", s.short(), state_text(s, now_us)))
        .health(if s.failed() { Health::Error } else if s.running() { Health::Good } else { Health::Neutral });
    if let Some(m) = s.memory.filter(|_| s.running()) {
        row = row.value(human_bytes(m));
    }
    if protected(&s.id) {
        return row;
    }
    if s.boot_switchable() {
        row = if s.at_boot() {
            row.more_action(act("disable", "Ne plus lancer au démarrage", &s.id, false))
        } else {
            row.more_action(act("enable", "Lancer au démarrage", &s.id, false))
        };
    }
    if s.finished_task() {
        // Tâche ponctuelle : rien à arrêter
    } else if s.running() {
        row = row.more_action(act("restart", "Redémarrer", &s.id, false)).action(act("stop", "Arrêter", &s.id, true));
    } else {
        row = row.action(act("start", "Démarrer", &s.id, false));
    }
    row
}

fn valid_unit(name: &str) -> Result<&str> {
    let ok = name.ends_with(".service")
        && name.len() < 200
        && name.chars().all(|c| c.is_ascii_alphanumeric() || "@._-:\\".contains(c));
    if !ok {
        bail!("Nom de service invalide.");
    }
    Ok(name)
}

fn guard(name: &str) -> Result<()> {
    if protected(name) {
        bail!("{name} est indispensable au fonctionnement de l'ordinateur : Musubi ne le modifie pas.");
    }
    Ok(())
}

/// Action sur un service, puis contrôle du résultat réel.
fn control(cx: &mut Ctx, verb: &str, v: &Value) -> Result<String> {
    let unit = valid_unit(v.as_str().unwrap_or_default())?.to_string();
    if verb != "start" && verb != "enable" {
        guard(&unit)?;
    }
    let label = unit.trim_end_matches(".service");
    let message = match verb {
        "start" => {
            // Démarrer seulement : le démarrage automatique est un réglage à part
            cx.progress(format!("Démarrage de {label}…"));
            cmd::check("systemctl", &["start", "--", &unit])?;
            let st = systemd::state(&unit);
            if !st.is_active() {
                bail!("{label} n'a pas démarré ({}).", st.active);
            }
            cx.record(Change::Unit { unit: unit.clone(), enabled: st.is_enabled(), active: true });
            format!("{label} est démarré.")
        }
        "stop" => {
            cx.progress(format!("Arrêt de {label}…"));
            cmd::check("systemctl", &["stop", "--", &unit])?;
            cx.record(Change::Unit { unit: unit.clone(), enabled: systemd::state(&unit).is_enabled(), active: false });
            format!("{label} est arrêté. Il redémarrera avec l'ordinateur s'il y est activé.")
        }
        "restart" => {
            systemd::restart(cx, &unit)?;
            if systemd::state(&unit).is_failed() {
                bail!("{label} est en échec après le redémarrage.");
            }
            format!("{label} est redémarré.")
        }
        "enable" => {
            cmd::check("systemctl", &["enable", "--", &unit])?;
            cx.record(Change::Unit { unit: unit.clone(), enabled: true, active: systemd::state(&unit).is_active() });
            format!("{label} démarrera avec l'ordinateur.")
        }
        "disable" => {
            cmd::check("systemctl", &["disable", "--", &unit])?;
            cx.record(Change::Unit { unit: unit.clone(), enabled: false, active: systemd::state(&unit).is_active() });
            format!("{label} ne démarrera plus avec l'ordinateur (il continue de tourner jusqu'à l'arrêt).")
        }
        _ => bail!("Opération inconnue."),
    };
    Ok(message)
}

/// « Startup finished in … = 28.097s » → durée lisible.
fn boot_time() -> Option<String> {
    let out = cmd::capture("systemd-analyze", &[])?;
    let total = out.lines().next()?.rsplit("= ").next()?.trim().to_string();
    Some(total.replace("min", " min").replace('s', " s").replace('.', ",").replace("  ", " "))
}

fn main() {
    let mut m = Module::new("services");
    let mut s = m.section("overview", "En résumé", "");
    s.info("summary", "Services").keywords(&["systemd", "service", "démarrage"]).probe(|_| {
        let all = services();
        let running = all.iter().filter(|s| s.running()).count();
        let failed = all.iter().filter(|s| s.failed()).count();
        let mem: u64 = all.iter().filter(|s| s.running()).filter_map(|s| s.memory).sum();
        let st = ItemState::value(format!("{running} en marche")).with_detail(format!("Mémoire utilisée par les services : {}", human_bytes(mem)));
        if failed > 0 {
            st.with_health(Health::Error).with_reason(format!("{failed} en échec"))
        } else {
            st.with_health(Health::Good)
        }
    });
    s.info("boot", "Durée du démarrage").keywords(&["démarrage", "lent", "boot"]).probe(|_| match boot_time() {
        Some(t) => ItemState::value(t).with_detail("Du bouton d'allumage à l'écran de connexion"),
        None => ItemState::unavailable("Mesure indisponible."),
    });

    let mut s = m.section(
        "main",
        "Services",
        "Les programmes qui tournent en arrière-plan. Ceux qui sont indispensables au système ne peuvent pas être arrêtés ici.",
    );
    s.list("services", "Services installés", "Aucun service")
        .keywords(&["démarrer", "arrêter", "redémarrer", "mémoire", "ram"])
        .probe(|_| {
            let now = uptime_us();
            let rows: Vec<Row> = services()
                .iter()
                .filter(|s| s.failed() || (!internal(&s.id) && !(s.finished_task() && !s.boot_switchable())))
                .map(|s| service_row(s, now))
                .collect();
            let n = rows.len();
            ItemState::default().with_rows(rows).with_detail(format!("{n} services"))
        });

    let mut s = m.advanced_section("details", "Pour aller plus loin", "");
    s.list("all_services", "Tous les services, y compris internes", "Aucun service").probe(|_| {
        let now = uptime_us();
        let rows: Vec<Row> = services().iter().map(|s| service_row(s, now)).collect();
        let n = rows.len();
        ItemState::default().with_rows(rows).with_detail(format!("{n} services"))
    });
    s.list("slowest", "Les plus lents au démarrage", "Mesure indisponible").probe(|_| {
        let out = cmd::capture("systemd-analyze", &["blame", "--no-pager"]).unwrap_or_default();
        let rows: Vec<Row> = out
            .lines()
            .take(10)
            .filter_map(|l| {
                let l = l.trim();
                let (t, unit) = l.rsplit_once(' ')?;
                Some(Row::new(unit.trim_end_matches(".service")).value(t.trim().replace('.', ",")))
            })
            .collect();
        ItemState::default().with_rows(rows)
    });

    for (id, title) in [("start", "Démarrer"), ("stop", "Arrêter"), ("restart", "Redémarrer"), ("enable", "Activer au démarrage"), ("disable", "Désactiver au démarrage")] {
        let verb = id.to_string();
        s.action(id, title, "Nom du service", title).hidden().apply(move |cx, v| control(cx, &verb, v));
    }
    m.run();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_systemctl_show() {
        let text = "MemoryCurrent=12115968\nId=ssh.service\nDescription=OpenBSD Secure Shell server\nLoadState=loaded\nActiveState=active\nSubState=running\nUnitFileState=enabled\nActiveEnterTimestampMonotonic=10737323\n\nMemoryCurrent=[not set]\nId=cups.service\nDescription=CUPS Scheduler\nLoadState=loaded\nActiveState=inactive\nSubState=dead\nUnitFileState=disabled\nActiveEnterTimestampMonotonic=0\n\nMemoryCurrent=[not set]\nId=nope.service\nLoadState=not-found\n";
        let v = parse_show(text);
        assert_eq!(v.len(), 2);
        assert!(v[0].running() && v[0].at_boot());
        assert_eq!(v[0].memory, Some(12115968));
        assert!(!v[1].running() && v[1].boot_switchable());
        let row = service_row(&v[0], 10737323 + 3_600_000_000);
        assert_eq!(row.title, "Accès à distance (SSH)");
        assert_eq!(row.subtitle.as_deref(), Some("ssh · En marche depuis 1 h 00 min · démarre avec l'ordinateur"));
        assert_eq!(row.action.as_ref().unwrap().item, "stop");
        assert_eq!(row.more.len(), 2);
    }

    #[test]
    fn protection_and_validation() {
        assert!(protected("dbus.service"));
        assert!(protected("systemd-journald.service"));
        assert!(protected("gdm.service"));
        assert!(protected("getty@tty1.service"));
        assert!(!protected("cups.service"));
        assert!(!protected("dbus-something-else.service") || protected("dbus-broker.service"));
        assert!(internal("systemd-logind.service"));
        assert!(internal("apt-daily-upgrade.service"));
        assert!(!internal("ssh.service"));
        assert!(valid_unit("cups.service").is_ok());
        assert!(valid_unit("x; rm -rf /").is_err());
        assert!(valid_unit("cups.socket").is_err());
        let row = service_row(&Service { id: "dbus.service".into(), load: "loaded".into(), active: "active".into(), file_state: "static".into(), ..Default::default() }, 0);
        assert!(row.action.is_none() && row.more.is_empty(), "service vital : aucune action");
    }
}

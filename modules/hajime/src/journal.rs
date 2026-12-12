//! Journal du démarrage : erreurs pendant le démarrage, fin du démarrage précédent,
//! causes fréquentes de plantage traduites en mots simples. Fonctions pures, testées.

use serde_json::Value;

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub message: String,
    pub source: String,
    /// Secondes depuis le début du démarrage.
    pub at: f64,
}

/// Lignes de `journalctl -o json`.
pub fn parse_json(text: &str) -> Vec<Entry> {
    text.lines()
        .filter_map(|l| {
            let v: Value = serde_json::from_str(l).ok()?;
            let message = v["MESSAGE"].as_str()?.trim().to_string();
            if message.is_empty() {
                return None;
            }
            let source = v["SYSLOG_IDENTIFIER"].as_str().or_else(|| v["_COMM"].as_str()).unwrap_or("système").to_string();
            let at = v["__MONOTONIC_TIMESTAMP"].as_str().and_then(|t| t.parse::<f64>().ok()).unwrap_or(0.0) / 1_000_000.0;
            Some(Entry { message, source, at })
        })
        .collect()
}

/// Supprime les répétitions (même message), en gardant la première apparition.
pub fn dedup(entries: Vec<Entry>) -> Vec<(Entry, usize)> {
    let mut out: Vec<(Entry, usize)> = Vec::new();
    for e in entries {
        let key = normalize(&e.message);
        if let Some(x) = out.iter_mut().find(|(o, _)| normalize(&o.message) == key) {
            x.1 += 1;
        } else {
            out.push((e, 1));
        }
    }
    out
}

/// Message sans les nombres variables (adresses, numéros de processus).
fn normalize(m: &str) -> String {
    m.chars().map(|c| if c.is_ascii_digit() { '#' } else { c }).collect()
}

/// Cause connue d'un message, en mots simples.
pub fn explain(m: &str) -> Option<&'static str> {
    let l = m.to_lowercase();
    let has = |w: &str| l.contains(w);
    Some(if has("ring") && has("timeout") || has("gpu hang") || has("gpu reset") || has("gpu recovery") {
        "La carte graphique s'est bloquée, puis a été relancée par son pilote"
    } else if has("out of memory") || has("oom-kill") || has("oom_reaper") {
        "Mémoire pleine : le système a arrêté un programme pour se protéger"
    } else if has("kernel panic") {
        "Erreur grave du noyau Linux (kernel panic) : l'ordinateur s'est arrêté net"
    } else if has("soft lockup") || has("hard lockup") || has("blocked for more than") || has("rcu_sched self-detected stall") {
        "Le système s'est figé : un processeur ou une tâche est resté bloqué"
    } else if has("critical temperature") || has("temperature above threshold") || has("thermal shutdown") || has("overheat") {
        "Surchauffe : l'ordinateur s'est protégé"
    } else if has("machine check") || has("hardware error") || has("mce:") {
        "Erreur matérielle signalée par le processeur ou la mémoire"
    } else if has("i/o error") || has("blk_update_request") || (has("nvme") && has("timeout")) || has("ata") && has("failed command") {
        "Erreur de lecture ou d'écriture sur un disque (voir Disques)"
    } else if has("bluetooth") && (has("fw download") || has("firmware")) {
        "Le Bluetooth n'a pas pu charger son micrologiciel : il peut ne pas fonctionner (voir Pilotes)"
    } else if has("direct firmware load") || has("failed to load firmware") {
        "Micrologiciel manquant pour un composant (voir Pilotes)"
    } else if has("failed to start") {
        "Un service n'a pas démarré"
    } else {
        return None;
    })
}

/// Messages connus et sans conséquence, qu'on ne montre pas comme des erreurs.
pub fn harmless(m: &str) -> bool {
    let l = m.to_lowercase();
    [
        "watchdog did not stop",
        "unable to open /dev/kvm",
        "terminated by signal 15",
        "failed to load regulatory.db",
        "bluetooth: hci0: unexpected event",
        "tdx not supported",
        "overdrive is enabled",
        "no support for _prr acpi method",
        "ignoring duplicate name",
        "gkr-pam: unable to locate daemon control file",
        "steam is not running",
    ]
        .iter()
        .any(|p| l.contains(p))
}

/// « Bluetooth: hci0: … » → « Bluetooth: hci0: » ; « iwlwifi 0000:03:00.0: … » → « iwlwifi 0000:03:00.0: ».
fn device_prefix(m: &str) -> Option<String> {
    if let Some(rest) = m.strip_prefix("Bluetooth: ") {
        let dev = rest.split(':').next()?;
        return dev.starts_with("hci").then(|| format!("Bluetooth: {dev}:"));
    }
    let mut it = m.splitn(3, ' ');
    let (drv, dev) = (it.next()?, it.next()?);
    dev.ends_with(':').then(|| format!("{drv} {dev}"))
}

/// Erreur passagère : le même appareil a ensuite chargé son micrologiciel ou démarré.
/// (Les puces Bluetooth Intel échouent souvent au premier essai, puis réussissent.)
pub fn recovered(e: &Entry, all: &[Entry]) -> bool {
    let Some(prefix) = device_prefix(&e.message) else { return false };
    all.iter().any(|o| {
        let l = o.message.to_lowercase();
        o.at > e.at
            && o.message.starts_with(&prefix)
            && ["firmware loaded", "device booted", "loaded firmware version", "fseq status: success", "setup complete"].iter().any(|ok| l.contains(ok))
    })
}

/// Le démarrage précédent s'est-il terminé par un arrêt normal ? (dernières lignes du journal)
pub fn clean_shutdown(tail: &str) -> bool {
    let l = tail.to_lowercase();
    ["systemd-shutdown", "journal stopped", "reached target system power off", "reached target system reboot", "reboot: power down", "reboot: restarting system", "reached target shutdown"]
        .iter()
        .any(|p| l.contains(p))
}

/// Dernière mise en veille non suivie d'un réveil : arrêt pendant la veille.
pub fn died_asleep(tail: &str) -> bool {
    let l = tail.to_lowercase();
    let sleep = l.rfind("entering sleep state").or_else(|| l.rfind("reached target sleep"));
    let wake = l.rfind("system returned from sleep").or_else(|| l.rfind("pm: suspend exit")).or_else(|| l.rfind("stopped target sleep"));
    matches!((sleep, wake), (Some(s), w) if w.is_none_or(|w| w < s))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_json_and_dedups() {
        let j = r#"{"MESSAGE":"amdgpu 0000:0b:00.0: amdgpu: ring gfx_0.0.0 timeout, signaled seq=123","SYSLOG_IDENTIFIER":"kernel","__MONOTONIC_TIMESTAMP":"2500000"}
{"MESSAGE":"amdgpu 0000:0b:00.0: amdgpu: ring gfx_0.0.0 timeout, signaled seq=456","SYSLOG_IDENTIFIER":"kernel","__MONOTONIC_TIMESTAMP":"2600000"}
{"MESSAGE":[1,2,3],"__MONOTONIC_TIMESTAMP":"1"}
{"MESSAGE":"Failed to start foo.service - Foo.","SYSLOG_IDENTIFIER":"systemd","__MONOTONIC_TIMESTAMP":"3000000"}"#;
        let e = parse_json(j);
        assert_eq!(e.len(), 3, "message binaire ignoré");
        assert!((e[0].at - 2.5).abs() < 1e-9);
        let d = dedup(e);
        assert_eq!(d.len(), 2);
        assert_eq!(d[0].1, 2, "même message, numéros différents");
        assert_eq!(explain(&d[0].0.message), Some("La carte graphique s'est bloquée, puis a été relancée par son pilote"));
        assert_eq!(explain(&d[1].0.message), Some("Un service n'a pas démarré"));
    }

    #[test]
    fn recognizes_causes() {
        assert!(explain("Out of memory: Killed process 1234 (firefox)").unwrap().starts_with("Mémoire pleine"));
        assert!(explain("watchdog: BUG: soft lockup - CPU#3 stuck for 22s!").unwrap().contains("figé"));
        assert!(explain("nvme nvme0: I/O 12 QID 3 timeout, aborting").unwrap().contains("disque"));
        assert_eq!(explain("NetworkManager: dhcp4 lease renewed"), None);
        assert!(harmless("watchdog: watchdog0: watchdog did not stop!"));
        assert!(harmless("amdgpu: Overdrive is enabled, please disable it before reporting any bugs."));
        assert!(explain("Bluetooth: hci0: FW download error recovery failed (-19)").unwrap().contains("Bluetooth"));
    }

    #[test]
    fn intel_bluetooth_retry_is_not_a_problem() {
        // Journal réel d'une Intel AX210 : échec au premier essai, réussite au second
        let at = |t: f64, m: &str| Entry { message: m.into(), source: "kernel".into(), at: t };
        let all = vec![
            at(14.011, "Bluetooth: hci0: Found device firmware: intel/ibt-0041-0041.sfi"),
            at(14.016, "Bluetooth: hci0: FW download error recovery failed (-19)"),
            at(14.016, "Bluetooth: hci0: sending frame failed (-19)"),
            at(14.016, "Bluetooth: hci0: Failed to read MSFT supported features (-19)"),
            at(17.775, "Bluetooth: hci0: Firmware loaded in 2825722 usecs"),
            at(17.803, "Bluetooth: hci0: Device booted in 27310 usecs"),
        ];
        assert!(recovered(&all[1], &all) && recovered(&all[2], &all) && recovered(&all[3], &all));
        let failed = vec![all[1].clone(), at(20.0, "Bluetooth: hci1: Firmware loaded in 1 usecs")];
        assert!(!recovered(&failed[0], &failed), "réussite d'un autre adaptateur : l'erreur reste");
        assert!(!recovered(&at(1.0, "Out of memory: Killed process 12"), &all));
    }

    #[test]
    fn previous_boot_end() {
        let normal = "systemd-shutdown[1]: Sending SIGTERM to remaining processes...\nsystemd-journald[580]: Journal stopped\n";
        assert!(clean_shutdown(normal));
        let crash = "kernel: amdgpu: ring gfx timeout\nNetworkManager: dhcp4 renew\n";
        assert!(!clean_shutdown(crash));
        assert!(died_asleep("systemd-sleep: Entering sleep state 'suspend'...\nkernel: PM: suspend entry (deep)\n"));
        assert!(!died_asleep("systemd-sleep: Entering sleep state 'suspend'...\nkernel: PM: suspend exit\nsystemd-sleep: System returned from sleep operation\n"));
    }
}

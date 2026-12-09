//! Pare-feu : firewalld (Fedora, openSUSE) ou ufw (Ubuntu, Debian), sinon rien.

use crate::cmd;
use crate::module::Ctx;
use anyhow::Result;
use musubi_core::protocol::Change;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Firewall {
    Firewalld,
    Ufw,
    None,
}

impl Firewall {
    pub fn label(self) -> &'static str {
        match self {
            Firewall::Firewalld => "firewalld",
            Firewall::Ufw => "ufw",
            Firewall::None => "aucun",
        }
    }
}

/// Service réseau connu du pare-feu.
#[derive(Debug, Clone, Copy)]
pub struct FwService {
    pub label: &'static str,
    /// Nom du service firewalld.
    pub firewalld: &'static str,
    /// Ports pour ufw (`22/tcp`…).
    pub ports: &'static [&'static str],
}

pub const SSH: FwService = FwService { label: "SSH", firewalld: "ssh", ports: &["22/tcp"] };
pub const SAMBA: FwService =
    FwService { label: "Samba", firewalld: "samba", ports: &["137/udp", "138/udp", "139/tcp", "445/tcp"] };
pub const NFS: FwService =
    FwService { label: "NFS", firewalld: "nfs", ports: &["2049/tcp", "2049/udp", "111/tcp", "111/udp"] };
pub const MDNS: FwService = FwService { label: "mDNS", firewalld: "mdns", ports: &["5353/udp"] };
pub const WSDD: FwService = FwService { label: "WS-Discovery", firewalld: "ws-discovery", ports: &["3702/udp", "5357/tcp"] };
pub const IPP: FwService = FwService { label: "Impression partagée", firewalld: "ipp", ports: &["631/tcp"] };

/// Pare-feu actif sur la machine.
pub fn detect() -> Firewall {
    if cmd::exists("firewall-cmd") && cmd::capture("firewall-cmd", &["--state"]).is_some_and(|s| s.trim() == "running") {
        return Firewall::Firewalld;
    }
    if cmd::exists("ufw") && cmd::capture("ufw", &["status"]).is_some_and(|s| s.contains("Status: active")) {
        return Firewall::Ufw;
    }
    Firewall::None
}

/// Le service est-il autorisé ? `None` s'il n'y a pas de pare-feu actif
/// (ou si l'état n'est pas lisible sans droits).
pub fn is_open(fw: Firewall, svc: &FwService) -> Option<bool> {
    match fw {
        Firewall::Firewalld => {
            let o = cmd::run("firewall-cmd", &["--query-service", svc.firewalld]).ok()?;
            match o.code {
                0 => Some(true),
                1 => Some(false),
                _ => None,
            }
        }
        Firewall::Ufw => {
            let out = cmd::capture("ufw", &["status"])?;
            Some(svc.ports.iter().all(|p| out.lines().any(|l| l.starts_with(p) && l.contains("ALLOW"))))
        }
        Firewall::None => None,
    }
}

/// Autorise le service (permanent et immédiat). Sans effet sans pare-feu actif.
pub fn open(cx: &mut Ctx, svc: &FwService) -> Result<()> {
    let fw = detect();
    if is_open(fw, svc) != Some(false) {
        return Ok(());
    }
    cx.progress(format!("Ouverture du pare-feu pour {}…", svc.label));
    match fw {
        Firewall::Firewalld => {
            cmd::check("firewall-cmd", &["--permanent", "--add-service", svc.firewalld])?;
            cmd::check("firewall-cmd", &["--add-service", svc.firewalld])?;
        }
        Firewall::Ufw => {
            for p in svc.ports {
                cmd::check("ufw", &["allow", p])?;
            }
        }
        Firewall::None => return Ok(()),
    }
    cx.record(Change::Firewall { service: svc.label.into(), open: true });
    Ok(())
}

/// Retire l'autorisation du service.
pub fn close(cx: &mut Ctx, svc: &FwService) -> Result<()> {
    let fw = detect();
    if is_open(fw, svc) != Some(true) {
        return Ok(());
    }
    cx.progress(format!("Fermeture du pare-feu pour {}…", svc.label));
    match fw {
        Firewall::Firewalld => {
            cmd::check("firewall-cmd", &["--permanent", "--remove-service", svc.firewalld])?;
            cmd::check("firewall-cmd", &["--remove-service", svc.firewalld])?;
        }
        Firewall::Ufw => {
            for p in svc.ports {
                cmd::check("ufw", &["delete", "allow", p])?;
            }
        }
        Firewall::None => return Ok(()),
    }
    cx.record(Change::Firewall { service: svc.label.into(), open: false });
    Ok(())
}

/// Phrase d'état du pare-feu pour un service, à ajouter au détail.
pub fn note(svc: &FwService) -> Option<String> {
    let fw = detect();
    match is_open(fw, svc) {
        Some(true) => Some(format!("autorisé par {}", fw.label())),
        Some(false) => Some(format!("bloqué par {}", fw.label())),
        None => None,
    }
}

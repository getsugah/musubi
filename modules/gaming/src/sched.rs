//! Ordonnanceur du processeur (sched_ext) : LAVD, BPFLAND… via scx_loader.

use musubi_sdk::prelude::*;
use std::path::Path;
use std::time::Duration;

pub const LOADER_CONF: &str = "/etc/scx_loader/config.toml";
const LOADER: &str = "scx_loader.service";

pub const SCHEDULERS: &[(&str, &str)] = &[("normal", "Normal (celui de Linux)"), ("scx_lavd", "LAVD : jeux et réactivité"), ("scx_bpfland", "BPFLAND : bureau et multitâche")];
pub const MODES: &[(&str, &str)] = &[("Auto", "Automatique"), ("Gaming", "Jeux"), ("LowLatency", "Faible latence (son, streaming)"), ("PowerSave", "Économie d'énergie")];

pub fn supported() -> bool {
    Path::new("/sys/kernel/sched_ext/state").exists()
}

/// « lavd_1.1.5_x86_64_unknown_linux_gnu » → « scx_lavd ».
pub fn ops_to_sched(ops: &str) -> Option<String> {
    let name = ops.trim().split('_').next()?;
    (!name.is_empty()).then(|| format!("scx_{name}"))
}

/// Ordonnanceur sched_ext en marche, s'il y en a un.
pub fn current() -> Option<String> {
    if files::read("/sys/kernel/sched_ext/state")?.trim() != "enabled" {
        return None;
    }
    ops_to_sched(&files::read("/sys/kernel/sched_ext/root/ops")?)
}

/// (ordonnanceur, mode) d'une configuration de scx_loader.
pub fn parse_conf(text: &str) -> (Option<String>, Option<String>) {
    let get = |k: &str| {
        text.lines().find_map(|l| {
            let (key, v) = l.trim().split_once('=')?;
            (key.trim() == k).then(|| v.trim().trim_matches('"').to_string())
        })
    };
    (get("default_sched"), get("default_mode"))
}

pub fn conf(sched: &str, mode: &str) -> String {
    format!("# Géré par Musubi (Jeux) : ordonnanceur chargé à chaque démarrage par scx_loader.\ndefault_sched = \"{sched}\"\ndefault_mode = \"{mode}\"\n")
}

fn loader_active() -> bool {
    systemd::state(LOADER).is_active()
}

/// Ordonnanceurs lancés à la main (hors scx_loader) : (pid, nom).
pub fn manual() -> Vec<(u32, String)> {
    if loader_active() {
        return Vec::new();
    }
    let Ok(rd) = std::fs::read_dir("/proc") else { return Vec::new() };
    rd.flatten()
        .filter_map(|e| {
            let pid: u32 = e.file_name().to_string_lossy().parse().ok()?;
            let comm = files::read(e.path().join("comm"))?.trim().to_string();
            (comm.starts_with("scx_") && comm != "scx_loader").then_some((pid, comm))
        })
        .collect()
}

fn stop_manual(cx: &mut Ctx) -> Result<()> {
    let m = manual();
    if m.is_empty() {
        return Ok(());
    }
    cx.progress("Arrêt de l'ordonnanceur lancé à la main…");
    for (pid, _) in &m {
        let _ = cmd::run("kill", &["-INT", &pid.to_string()]);
    }
    wait_for(|| current().is_none());
    Ok(())
}

fn wait_for(f: impl Fn() -> bool) -> bool {
    for _ in 0..30 {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    f()
}

pub fn label(sched: &str) -> String {
    SCHEDULERS.iter().find(|(v, _)| *v == sched).map(|(_, l)| l.split(' ').next().unwrap_or(l).to_string()).unwrap_or_else(|| sched.trim_start_matches("scx_").to_uppercase())
}

pub fn probe_sched() -> ItemState {
    if !supported() {
        return ItemState::unavailable("Le noyau de ce système ne permet pas de changer d'ordonnanceur (fonction sched_ext absente, par exemple sur Debian 13). Fedora et Arch l'ont.");
    }
    let (wanted, _) = parse_conf(&files::read(LOADER_CONF).unwrap_or_default());
    let enabled = systemd::state(LOADER).is_enabled();
    match current() {
        Some(now) if !manual().is_empty() => ItemState::value(now.clone())
            .with_detail(format!("{} lancé à la main : il s'arrêtera au prochain redémarrage. Choisissez-le ici pour le garder.", label(&now)))
            .with_health(Health::Warning),
        Some(now) => ItemState::value(now.clone()).with_detail(format!("{} en marche, chargé à chaque démarrage", label(&now))).with_health(Health::Good),
        None if enabled && wanted.is_some() => ItemState::value("normal").with_detail("Ordonnanceur choisi mais arrêté : Linux a repris le sien (voir les journaux de scx_loader)").with_health(Health::Warning),
        None => ItemState::value("normal").with_detail("L'ordonnanceur de Linux, adapté à tous les usages"),
    }
}

pub fn apply_sched(cx: &mut Ctx, v: &Value) -> Result<String> {
    let sched = v.as_str().unwrap_or_default();
    if !SCHEDULERS.iter().any(|(s, _)| *s == sched) {
        bail!("Ordonnanceur inconnu.");
    }
    if !supported() {
        bail!("Ce noyau ne permet pas de changer d'ordonnanceur.");
    }
    if sched == "normal" {
        systemd::disable_now(cx, LOADER)?;
        stop_manual(cx)?;
        return Ok("Linux utilise de nouveau son ordonnanceur normal.".into());
    }
    if !cmd::exists("scx_loader") || !cmd::exists(sched) {
        pkg::install(cx, &Packages::new(&["scx-scheds", "scx-tools"]).arch(&["scx-scheds"]))?;
    }
    let (_, mode) = parse_conf(&files::read(LOADER_CONF).unwrap_or_default());
    let mode = mode.unwrap_or_else(|| "Gaming".into());
    files::write(cx, LOADER_CONF, &conf(sched, &mode), 0o644)?;
    stop_manual(cx)?;
    cx.progress(format!("Démarrage de {}…", label(sched)));
    cmd::check("systemctl", &["enable", LOADER])?;
    cmd::check("systemctl", &["restart", LOADER])?;
    cx.record(Change::Unit { unit: LOADER.into(), enabled: true, active: true });
    if !wait_for(|| current().as_deref() == Some(sched)) {
        let log = cmd::capture("journalctl", &["-u", LOADER, "-n", "6", "--no-pager", "-q"]).unwrap_or_default();
        bail!("{} n'a pas démarré : Linux garde son ordonnanceur normal.\n{log}", label(sched));
    }
    Ok(format!("{} en marche, et chargé à chaque démarrage.", label(sched)))
}

pub fn probe_mode() -> ItemState {
    if !supported() {
        return ItemState::unavailable("Non disponible avec ce noyau.");
    }
    let (sched, mode) = parse_conf(&files::read(LOADER_CONF).unwrap_or_default());
    if sched.is_none() || !systemd::state(LOADER).is_enabled() {
        return ItemState::unavailable("Choisissez d'abord LAVD ou BPFLAND.");
    }
    ItemState::value(mode.unwrap_or_else(|| "Auto".into()))
}

pub fn apply_mode(cx: &mut Ctx, v: &Value) -> Result<String> {
    let mode = v.as_str().unwrap_or_default();
    let Some((_, label_fr)) = MODES.iter().find(|(m, _)| *m == mode) else { bail!("Mode inconnu.") };
    let (sched, _) = parse_conf(&files::read(LOADER_CONF).unwrap_or_default());
    let Some(sched) = sched else { bail!("Choisissez d'abord LAVD ou BPFLAND.") };
    files::write(cx, LOADER_CONF, &conf(&sched, mode), 0o644)?;
    cmd::check("systemctl", &["restart", LOADER])?;
    Ok(format!("Mode : {label_fr}."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_scheduler_and_config() {
        assert_eq!(ops_to_sched("lavd_1.1.5_x86_64_unknown_linux_gnu\n").as_deref(), Some("scx_lavd"));
        assert_eq!(ops_to_sched("bpfland_1.0").as_deref(), Some("scx_bpfland"));
        let c = conf("scx_lavd", "Gaming");
        assert_eq!(parse_conf(&c), (Some("scx_lavd".into()), Some("Gaming".into())));
        assert_eq!(parse_conf("#default_sched = \"scx_cosmos\"\n"), (None, None), "lignes commentées ignorées");
        assert_eq!(label("scx_lavd"), "LAVD");
        assert_eq!(label("scx_rusty"), "RUSTY");
    }
}

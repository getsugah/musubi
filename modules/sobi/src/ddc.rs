//! Écrans externes en DDC/CI (ddcutil) : luminosité, contraste, volume et
//! entrée, réglés dans l'écran lui-même.
//!
//! La détection (lente, droits d'administration) est faite à la demande et
//! gardée dans un cache lisible par tous : l'interface, qui décrit le module
//! avec les droits de l'utilisateur, y trouve la liste des écrans.

use musubi_sdk::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Mutex;

pub const CACHE: &str = "/var/cache/musubi/sobi-ecrans.json";
pub const MODULES_LOAD: &str = "/etc/modules-load.d/musubi-i2c-dev.conf";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Display {
    pub bus: u32,
    pub connector: String,
    pub maker: String,
    pub model: String,
    /// Répond en DDC/CI.
    pub ok: bool,
    pub reason: Option<String>,
    /// Codes VCP disponibles (« 10 », « 12 », « 62 », « 60 »).
    pub features: Vec<String>,
    /// Entrées : (code hexadécimal « 0f », nom).
    pub inputs: Vec<(String, String)>,
    /// Maximum de chaque réglage continu.
    pub max: HashMap<String, i64>,
}

impl Display {
    pub fn title(&self) -> String {
        let m = if self.model.trim().is_empty() { "Écran".to_string() } else { self.model.clone() };
        let maker = self.maker.split(" - ").nth(1).unwrap_or(&self.maker).trim();
        let brand = maker.split_whitespace().next().unwrap_or("").to_lowercase();
        if brand.is_empty() || m.to_lowercase().contains(&brand) { m } else { format!("{m} ({maker})") }
    }
    pub fn has(&self, code: &str) -> bool {
        self.features.iter().any(|f| f.eq_ignore_ascii_case(code))
    }
    pub fn port(&self) -> String {
        // card0-DP-1 → DP-1 ; ddcutil 3 ne donne plus toujours la prise : la chercher dans /sys
        let c = if self.connector.is_empty() { connector_of_bus(self.bus).unwrap_or_default() } else { self.connector.clone() };
        c.split_once('-').map(|(_, p)| p.to_string()).unwrap_or(c)
    }

    /// « Branché sur DP-1 · » ou rien si la prise est inconnue.
    pub fn plugged(&self) -> String {
        let p = self.port();
        if p.is_empty() { String::new() } else { format!("Branché sur {p}") }
    }
}

/// Prise DRM (card0-DP-1…) reliée au bus i2c d'un écran.
fn connector_of_bus(bus: u32) -> Option<String> {
    let want = format!("i2c-{bus}");
    std::fs::read_dir("/sys/class/drm").ok()?.flatten().find_map(|e| {
        let name = e.file_name().to_string_lossy().into_owned();
        if !name.contains('-') {
            return None;
        }
        let p = e.path();
        let via_ddc = std::fs::read_link(p.join("ddc")).ok().and_then(|l| l.file_name().map(|f| f.to_string_lossy() == want)).unwrap_or(false);
        (via_ddc || p.join(&want).exists()).then_some(name)
    })
}

/// Analyse `ddcutil detect`.
pub fn parse_detect(text: &str) -> Vec<Display> {
    let mut out: Vec<Display> = Vec::new();
    for line in text.lines() {
        if !line.starts_with(' ') && !line.trim().is_empty() {
            let t = line.trim();
            if t.starts_with("Display ") || t.starts_with("Invalid display") || t.starts_with("Phantom display") {
                out.push(Display { ok: t.starts_with("Display "), ..Default::default() });
            }
            continue;
        }
        let Some(d) = out.last_mut() else { continue };
        let t = line.trim();
        let field = |k: &str| t.strip_prefix(k).map(|v| v.trim().to_string());
        if let Some(v) = field("I2C bus:") {
            d.bus = v.trim_start_matches("/dev/i2c-").parse().unwrap_or(0);
        } else if let Some(v) = field("DRM connector:") {
            d.connector = v;
        } else if let Some(v) = field("Mfg id:") {
            d.maker = v;
        } else if let Some(v) = field("Model:") {
            d.model = v;
        } else if t.contains("does not support DDC") || t.contains("DDC communication failed") || t.contains("unresponsive") {
            d.ok = false;
            d.reason.get_or_insert_with(|| "Ne répond pas en DDC/CI : activez l'option « DDC/CI » dans le menu de l'écran.".into());
        }
    }
    out.retain(|d| d.bus > 0);
    for d in out.iter_mut().filter(|d| !d.ok) {
        d.reason.get_or_insert_with(|| "Ne répond pas en DDC/CI.".into());
    }
    out
}

/// Analyse `ddcutil capabilities` : codes disponibles et entrées de l'écran.
pub fn parse_capabilities(text: &str) -> (Vec<String>, Vec<(String, String)>) {
    let mut features = Vec::new();
    let mut inputs = Vec::new();
    let mut in_input = false;
    for line in text.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("Feature:") {
            let code = rest.split_whitespace().next().unwrap_or("").to_lowercase();
            in_input = code == "60";
            features.push(code);
            continue;
        }
        if !in_input {
            continue;
        }
        if let Some(vals) = t.strip_prefix("Values:") {
            // Forme compacte : « Values: 0f 11 12 (interpretation unavailable) »
            for v in vals.split_whitespace().take_while(|w| !w.starts_with('(')) {
                if v.len() == 2 && v.chars().all(|c| c.is_ascii_hexdigit()) {
                    inputs.push((v.to_lowercase(), input_label(v, None)));
                }
            }
        } else if let Some((code, name)) = t.split_once(':') {
            let code = code.trim();
            if code.len() == 2 && code.chars().all(|c| c.is_ascii_hexdigit()) {
                inputs.push((code.to_lowercase(), input_label(code, Some(name.trim()))));
            }
        }
    }
    (features, inputs)
}

/// Noms d'entrées en français (codes MCCS).
pub fn input_label(code: &str, name: Option<&str>) -> String {
    let known = match code.to_lowercase().as_str() {
        "01" => "VGA 1",
        "02" => "VGA 2",
        "03" => "DVI 1",
        "04" => "DVI 2",
        "0f" => "DisplayPort 1",
        "10" => "DisplayPort 2",
        "11" => "HDMI 1",
        "12" => "HDMI 2",
        "13" => "HDMI 3",
        "1b" => "USB-C",
        _ => "",
    };
    if !known.is_empty() {
        return known.into();
    }
    name.filter(|n| !n.is_empty()).map(str::to_string).unwrap_or_else(|| format!("Entrée {code}"))
}

/// Analyse `ddcutil getvcp … --brief` : code → (valeur, maximum) ou valeur hexadécimale.
#[derive(Debug, Clone, PartialEq)]
pub enum Vcp {
    Continuous(i64, i64),
    Simple(String),
}

pub fn parse_getvcp(text: &str) -> HashMap<String, Vcp> {
    let mut out = HashMap::new();
    for line in text.lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() < 4 || f[0] != "VCP" {
            continue;
        }
        let code = f[1].to_lowercase();
        match f[2] {
            "C" if f.len() >= 5 => {
                if let (Ok(v), Ok(m)) = (f[3].parse(), f[4].parse()) {
                    out.insert(code, Vcp::Continuous(v, m));
                }
            }
            "SNC" | "CNC" => {
                out.insert(code, Vcp::Simple(f[3].trim_start_matches('x').to_lowercase()));
            }
            _ => {}
        }
    }
    out
}

pub fn read_cache() -> Vec<Display> {
    files::read(CACHE).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

pub fn available() -> bool {
    cmd::exists("ddcutil")
}

pub fn i2c_ready() -> bool {
    std::fs::read_dir("/dev").is_ok_and(|rd| rd.flatten().any(|e| e.file_name().to_string_lossy().starts_with("i2c-")))
}

/// Détection complète (droits d'administration) ; met le cache à jour.
pub fn detect(cx: &Ctx) -> Result<Vec<Display>> {
    if !i2c_ready() {
        let _ = cmd::run("modprobe", &["i2c-dev"]);
    }
    cx.progress("Recherche des écrans…");
    let out = cmd::run_timeout("ddcutil", &["detect"], std::time::Duration::from_secs(40))
        .ok_or_else(|| anyhow!("La recherche des écrans n'a pas abouti."))?;
    let mut displays = parse_detect(&format!("{}{}", out.stdout, out.stderr));
    for d in displays.iter_mut().filter(|d| d.ok) {
        cx.progress(format!("Lecture des réglages de {}…", d.title()));
        let bus = d.bus.to_string();
        if let Some(c) = cmd::run_timeout("ddcutil", &["--bus", &bus, "capabilities"], std::time::Duration::from_secs(20)) {
            (d.features, d.inputs) = parse_capabilities(&c.stdout);
        }
        if let Some(v) = cmd::run_timeout("ddcutil", &["--bus", &bus, "--brief", "getvcp", "10", "12", "62"], std::time::Duration::from_secs(20)) {
            for (code, val) in parse_getvcp(&v.stdout) {
                if let Vcp::Continuous(_, m) = val {
                    d.max.insert(code.clone(), m);
                    // Certains écrans répondent sans annoncer le réglage dans leurs capacités
                    if !d.has(&code) {
                        d.features.push(code);
                    }
                }
            }
        }
    }
    std::fs::create_dir_all("/var/cache/musubi")?;
    std::fs::write(CACHE, serde_json::to_string_pretty(&displays)?)?;
    Ok(displays)
}

/// Valeurs actuelles d'un écran, lues une seule fois par commande du module.
type Values = HashMap<String, Vcp>;

pub fn values(bus: u32) -> Option<Values> {
    static MEMO: Mutex<Option<HashMap<u32, Option<Values>>>> = Mutex::new(None);
    let mut g = MEMO.lock().ok()?;
    let map = g.get_or_insert_with(HashMap::new);
    map.entry(bus)
        .or_insert_with(|| {
            let b = bus.to_string();
            cmd::run_timeout("ddcutil", &["--bus", &b, "--brief", "getvcp", "10", "12", "62", "60"], std::time::Duration::from_secs(15))
                .filter(|o| o.success())
                .map(|o| parse_getvcp(&o.stdout))
        })
        .clone()
}

pub fn set(bus: u32, code: &str, value: &str, verify: bool) -> Result<()> {
    let b = bus.to_string();
    let mut args = vec!["--bus", b.as_str()];
    if !verify {
        args.push("--noverify");
    }
    args.extend(["setvcp", code, value]);
    cmd::check("ddcutil", &args).map_err(|e| e.context("L'écran n'a pas accepté le réglage."))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const DETECT: &str = "Display 1\n   I2C bus:  /dev/i2c-4\n   DRM connector:           card1-DP-1\n   EDID synopsis:\n      Mfg id:               DEL - Dell Inc.\n      Model:                DELL U2719D\n      Product code:         41150  (0xa0be)\n      Serial number:        ABC123\n   VCP version:         2.1\n\nInvalid display\n   I2C bus:  /dev/i2c-5\n   DRM connector:           card0-HDMI-A-1\n   EDID synopsis:\n      Mfg id:               HEC - Hitachi Engineering Company Ltd\n      Model:                HISENSE\n      Product code:         40921  (0x9fd9)\n   This monitor does not support DDC/CI. (I2C slave address x37 is unresponsive.)\n";

    #[test]
    fn parses_detect_with_incompatible_tv() {
        let d = parse_detect(DETECT);
        assert_eq!(d.len(), 2);
        assert!(d[0].ok);
        assert_eq!(d[0].bus, 4);
        assert_eq!(d[0].port(), "DP-1");
        assert_eq!(d[0].title(), "DELL U2719D", "fabricant déjà dans le modèle");
        assert!(!d[1].ok);
        assert_eq!(d[1].bus, 5);
        assert!(d[1].reason.as_deref().unwrap().contains("DDC/CI"));
        assert_eq!(d[1].title(), "HISENSE (Hitachi Engineering Company Ltd)");
    }

    #[test]
    fn parses_capabilities_both_forms() {
        let long = "Model: U2719D\nMCCS version: 2.1\nVCP Features:\n   Feature: 02 (New control value)\n   Feature: 10 (Brightness)\n   Feature: 12 (Contrast)\n   Feature: 60 (Input Source)\n      Values:\n         0f: DisplayPort-1\n         11: HDMI-1\n         1b: Manufacturer specific\n   Feature: 62 (Audio speaker volume)\n";
        let (f, i) = parse_capabilities(long);
        assert_eq!(f, vec!["02", "10", "12", "60", "62"]);
        assert_eq!(i, vec![("0f".into(), "DisplayPort 1".into()), ("11".into(), "HDMI 1".into()), ("1b".into(), "USB-C".into())]);
        let short = "   Feature: 60 (Input Source)\n      Values: 0f 11 12 (interpretation unavailable)\n   Feature: 10 (Brightness)\n";
        let (f, i) = parse_capabilities(short);
        assert_eq!(f, vec!["60", "10"]);
        assert_eq!(i.len(), 3);
        assert_eq!(i[2].1, "HDMI 2");
    }

    #[test]
    fn parses_getvcp_brief() {
        let v = parse_getvcp("VCP 10 C 50 100\nVCP 12 C 75 100\nVCP 62 ERR\nVCP 60 SNC x0f\n");
        assert_eq!(v.get("10"), Some(&Vcp::Continuous(50, 100)));
        assert_eq!(v.get("60"), Some(&Vcp::Simple("0f".into())));
        assert!(!v.contains_key("62"));
    }

    #[test]
    fn cache_roundtrip() {
        let d = parse_detect(DETECT);
        let s = serde_json::to_string(&d).unwrap();
        let back: Vec<Display> = serde_json::from_str(&s).unwrap();
        assert_eq!(back, d);
    }
}

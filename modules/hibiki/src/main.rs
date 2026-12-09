//! Hibiki (響, « résonance ») : son, PipeWire et périphériques audio.
//!
//! Les réglages de la session audio s'exécutent avec les droits de
//! l'utilisateur (`.user()`) ; seule l'installation de la pile audio passe par
//! le moteur système.

use musubi_sdk::prelude::*;
use std::path::PathBuf;

const RATE_CONF: &str = "pipewire/pipewire.conf.d/50-musubi-rates.conf";

fn main() {
    let mut m = Module::new("hibiki");
    devices(&mut m);
    quality(&mut m);
    stack(&mut m);
    m.run();
}

#[derive(Debug, Clone, PartialEq)]
struct Device {
    name: String,
    description: String,
}

/// Sorties (`sinks`) ou entrées (`sources`, hors moniteurs) de la session.
fn devices_of(kind: &str) -> Option<Vec<Device>> {
    if let Some(out) = cmd::capture("pactl", &["-f", "json", "list", kind])
        && let Ok(Value::Array(list)) = serde_json::from_str::<Value>(&out) {
            return Some(parse_devices(&list));
        }
    // pactl ancien : liste courte sans description
    let out = cmd::capture("pactl", &["list", "short", kind])?;
    Some(
        out.lines()
            .filter_map(|l| l.split('\t').nth(1))
            .filter(|n| !n.ends_with(".monitor"))
            .map(|n| Device { name: n.into(), description: n.into() })
            .collect(),
    )
}

fn parse_devices(list: &[Value]) -> Vec<Device> {
    list.iter()
        .filter_map(|d| {
            let name = d["name"].as_str()?.to_string();
            if name.ends_with(".monitor") {
                return None;
            }
            let description = d["description"].as_str().unwrap_or(&name).to_string();
            Some(Device { name, description })
        })
        .collect()
}

fn no_session() -> ItemState {
    ItemState::unavailable("Aucune session audio active : ouvrez une session graphique.")
}

fn default_of(kind: &str) -> Option<String> {
    cmd::capture("pactl", &[if kind == "sinks" { "get-default-sink" } else { "get-default-source" }]).map(|s| s.trim().to_string())
}

fn device_choice(kind: &'static str) -> impl Fn(&Ctx) -> ItemState + Send + Sync {
    move |_| {
        let Some(list) = devices_of(kind) else { return no_session() };
        if list.is_empty() {
            return ItemState::unavailable(if kind == "sinks" { "Aucune sortie audio détectée." } else { "Aucun micro détecté." });
        }
        let current = default_of(kind).unwrap_or_default();
        ItemState::value(current).with_options(list.iter().map(|d| ChoiceOption::new(&d.name, &d.description)).collect())
    }
}

/// Premier pourcentage d'une sortie `pactl get-sink-volume`.
fn parse_volume(text: &str) -> Option<f64> {
    text.split_whitespace().find_map(|w| w.strip_suffix('%').and_then(|n| n.parse::<f64>().ok()))
}

fn devices(m: &mut Module) {
    let mut s = m.section("devices", "Sortie et entrée", "");
    s.info("server", "Serveur audio").user().probe(|_| {
        let Some(info) = cmd::capture("pactl", &["info"]) else { return no_session() };
        let server = info
            .lines()
            .find_map(|l| l.strip_prefix("Server Name:"))
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        if let Some(v) = server.split("PipeWire ").nth(1) {
            ItemState::value(format!("PipeWire {}", v.trim_end_matches(')'))).with_health(Health::Good)
        } else {
            ItemState::value(server).with_detail("PipeWire est recommandé").with_health(Health::Warning)
        }
    });

    s.choice("output", "Sortie audio", "Haut-parleurs, casque ou écran", &[])
        .user()
        .keywords(&["haut-parleur", "casque", "hdmi", "sortie"])
        .probe(device_choice("sinks"))
        .apply(|_, v| {
            cmd::check("pactl", &["set-default-sink", v.as_str().unwrap_or_default()])?;
            Ok("Sortie audio changée.".into())
        });

    s.number("volume", "Volume", "Sortie audio par défaut", 0.0, 150.0, 5.0, "%")
        .user()
        .keywords(&["volume", "son"])
        .probe(|_| {
            let Some(out) = cmd::capture("pactl", &["get-sink-volume", "@DEFAULT_SINK@"]) else { return no_session() };
            match parse_volume(&out) {
                Some(v) => {
                    let st = ItemState::value(v);
                    if v > 100.0 { st.with_detail("Au-delà de 100 % : risque de saturation").with_health(Health::Warning) } else { st }
                }
                None => ItemState::unavailable("Volume illisible."),
            }
        })
        .apply(|_, v| {
            let n = v.as_f64().unwrap_or(50.0).round() as i64;
            cmd::check("pactl", &["set-sink-volume", "@DEFAULT_SINK@", &format!("{n}%")])?;
            Ok(format!("Volume réglé à {n} %."))
        });

    s.toggle("mute", "Couper le son", "")
        .user()
        .probe(|_| match cmd::capture("pactl", &["get-sink-mute", "@DEFAULT_SINK@"]) {
            Some(out) => ItemState::value(out.contains("yes")),
            None => no_session(),
        })
        .apply(|_, v| {
            let on = v.as_bool() == Some(true);
            cmd::check("pactl", &["set-sink-mute", "@DEFAULT_SINK@", if on { "1" } else { "0" }])?;
            Ok(if on { "Son coupé." } else { "Son rétabli." }.into())
        });

    s.choice("input", "Micro", "Entrée audio utilisée par défaut", &[])
        .user()
        .keywords(&["micro", "microphone", "entrée"])
        .probe(device_choice("sources"))
        .apply(|_, v| {
            cmd::check("pactl", &["set-default-source", v.as_str().unwrap_or_default()])?;
            Ok("Micro changé.".into())
        });

    s.action("restart_audio", "Le son ne fonctionne plus ?", "Relance la pile audio de la session (quelques secondes de silence)", "Relancer")
        .user()
        .keywords(&["réparer", "relancer", "pipewire"])
        .probe(|_| if cmd::ok("systemctl", &["--user", "is-system-running"]) || cmd::exists("pactl") && cmd::ok("pactl", &["info"]) {
            ItemState::default()
        } else {
            no_session()
        })
        .apply(|cx, _| {
            cx.progress("Relance de PipeWire…");
            cmd::check("systemctl", &["--user", "restart", "wireplumber", "pipewire", "pipewire-pulse"])?;
            Ok("Pile audio relancée.".into())
        });
}

fn rate_conf_path() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| musubi_sdk::core::paths::home_dir().join(".config"));
    base.join(RATE_CONF)
}

const RATE_CONF_TEXT: &str = "# Géré par Musubi (Hibiki) : fréquence adaptée au contenu\n\
context.properties = {\n    default.clock.allowed-rates = [ 44100 48000 88200 96000 ]\n}\n";

fn quality(m: &mut Module) {
    let mut s = m.advanced_section("quality", "Qualité audio", "");
    s.toggle(
        "adaptive_rate",
        "Fréquence adaptée au contenu",
        "Lit la musique en 44,1 kHz et les films en 48 kHz sans rééchantillonnage, si la carte son le permet",
    )
    .user()
    .keywords(&["44100", "48000", "bit-perfect", "fréquence", "échantillonnage"])
    .probe(|_| ItemState::value(rate_conf_path().is_file()))
    .apply(|cx, v| {
        let path = rate_conf_path();
        if v.as_bool() == Some(true) {
            files::write(cx, &path, RATE_CONF_TEXT, 0o644)?;
        } else {
            files::remove(cx, &path)?;
        }
        cx.progress("Relance de PipeWire…");
        if let Err(e) = cmd::check("systemctl", &["--user", "restart", "pipewire", "pipewire-pulse", "wireplumber"]) {
            return Ok(format!("Réglage enregistré ; il prendra effet à la prochaine session ({e})."));
        }
        Ok("Réglage appliqué.".into())
    });
}

fn stack_packages() -> Packages {
    Packages::new(&["pipewire-pulseaudio", "wireplumber", "pipewire-alsa"])
        .debian(&["pipewire-audio"])
        .arch(&["pipewire-pulse", "wireplumber", "pipewire-alsa"])
}

fn stack(m: &mut Module) {
    let mut s = m.advanced_section("stack", "Pile audio", "");
    s.action("pipewire", "PipeWire complet", "Serveur audio moderne, compatible PulseAudio, ALSA et JACK", "Installer")
        .packages(&["pipewire-audio"])
        .probe(|cx| {
            let missing = pkg::missing(cx.package_manager(), &stack_packages().resolve(cx.family()));
            if missing.is_empty() {
                ItemState::value(true).locked("Déjà installé").with_health(Health::Good)
            } else {
                ItemState::value(false).with_detail(format!("À installer : {}", missing.join(", "))).with_health(Health::Warning)
            }
        })
        .apply(|cx, _| {
            pkg::install(cx, &stack_packages())?;
            Ok("PipeWire installé. Fermez puis rouvrez votre session pour l'utiliser.".into())
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pactl_json_and_volume() {
        let list: Vec<Value> = serde_json::from_str(
            r#"[{"name":"alsa_output.pci.analog","description":"Audio interne"},{"name":"x.monitor","description":"m"}]"#,
        )
        .unwrap();
        assert_eq!(parse_devices(&list), [Device { name: "alsa_output.pci.analog".into(), description: "Audio interne".into() }]);
        assert_eq!(parse_volume("Volume: front-left: 42597 /  65% / -11.23 dB,   front-right: 42597 /  65% / -11.23 dB"), Some(65.0));
    }
}

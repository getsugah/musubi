//! Sōbi (装備, « équipement ») : ce que le bureau ne règle pas.
//!
//! Principe : ne jamais refaire ce que le bureau fait déjà (résolution,
//! fréquence, souris, clavier, association Bluetooth…) ; pour ces réglages,
//! un bouton ouvre les paramètres du bureau. Sōbi s'occupe du reste :
//! pilotes et test des manettes, volants, écrans externes en DDC/CI.

mod ddc;
mod drivers;
mod input;

use musubi_sdk::prelude::*;
use std::path::Path;

const STEAM_RULES: &[&str] = &[
    "/usr/lib/udev/rules.d/60-steam-input.rules",
    "/lib/udev/rules.d/60-steam-input.rules",
    "/etc/udev/rules.d/60-steam-input.rules",
];

fn main() {
    let mut m = Module::new("sobi");
    controllers(&mut m);
    driver_section(&mut m);
    displays(&mut m);
    desktop(&mut m);
    m.run();
}

fn controllers(m: &mut Module) {
    let mut s = m.section(
        "controllers",
        "Manettes, volants et joysticks",
        "Branchés ou connectés en Bluetooth. « Tester » affiche chaque bouton et chaque axe reconnus.",
    );
    s.list("connected", "Appareils de jeu", "Aucune manette, aucun volant ni joystick détecté")
        .user()
        .keywords(&["manette", "volant", "joystick", "hotas", "batterie", "xbox", "playstation", "dualsense", "8bitdo"])
        .probe(|_| {
            let kernel = input::kernel_version();
            let mut rows: Vec<Row> = input::devices().iter().map(|d| input::device_row(d, kernel)).collect();
            if input::xbox_adapter_present() {
                let ok = drivers::installed(&drivers::XONE);
                rows.push(
                    Row::new("Adaptateur sans fil Xbox")
                        .subtitle(if ok { "Pilote xone installé" } else { "Nécessite le pilote xone (section Pilotes)" })
                        .health(if ok { Health::Good } else { Health::Warning }),
                );
            }
            let n = rows.len();
            ItemState::default().with_rows(rows).with_detail(format!("{n} appareil{}", if n > 1 { "s" } else { "" }))
        });
    s.action("test", "Tester un appareil", "Appareil à tester", "Tester")
        .hidden()
        .user()
        .apply(|cx, v| {
            let p = input::valid_event_path(v)?;
            input::test_input(cx, &p, 10)
        });
    s.action("rumble", "Tester les vibrations", "Appareil", "Vibrer").hidden().user().apply(|_, v| {
        let p = input::valid_event_path(v)?;
        input::rumble(&p)
    });
}

fn steam_rules_present() -> bool {
    STEAM_RULES.iter().any(|p| Path::new(p).exists())
}

fn driver_section(m: &mut Module) {
    let mut s = m.section("drivers", "Pilotes", "Ce que les distributions ne fournissent pas toujours.");
    s.toggle(
        "udev_rules",
        "Reconnaître toutes les manettes",
        "Règles d'accès pour les manettes PlayStation, Nintendo, 8BitDo, Steam et les casques VR",
    )
    .keywords(&["udev", "steam-devices", "dualsense", "switch", "8bitdo", "steam controller"])
    .confirm_off("Certaines manettes risquent de ne plus être reconnues par Steam et les jeux.")
    .probe(|cx| {
        let pkg_on = pkg::all_installed(cx, &Packages::new(&["steam-devices"]));
        if !pkg_on && steam_rules_present() {
            return ItemState::value(true).locked("Déjà fournies (par Steam)").with_health(Health::Good);
        }
        ItemState::value(pkg_on)
    })
    .apply(|cx, v| {
        let p = Packages::new(&["steam-devices"]);
        if v.as_bool() == Some(true) {
            pkg::install(cx, &p)?;
            let _ = cmd::run("udevadm", &["control", "--reload-rules"]);
            let _ = cmd::run("udevadm", &["trigger", "--subsystem-match=hidraw", "--subsystem-match=input"]);
            Ok("Règles installées. Débranchez puis rebranchez la manette si elle n'est pas reconnue.".into())
        } else {
            pkg::remove(cx, &p)?;
            Ok("Règles retirées.".into())
        }
    });

    s.toggle(
        "xpadneo",
        "Manettes Xbox en Bluetooth (xpadneo)",
        "Vibrations, niveau de batterie et tous les boutons des manettes Xbox One et Series sans fil",
    )
    .keywords(&["xbox", "bluetooth", "xpadneo", "vibrations"])
    .confirm("Le pilote xpadneo sera téléchargé (version vérifiée) puis compilé pour ce noyau. Il sera recompilé automatiquement à chaque mise à jour du noyau.")
    .confirm_off("La manette Xbox reviendra au pilote du noyau (sans vibrations en Bluetooth).")
    .probe(|_| drivers::probe(&drivers::XPADNEO))
    .apply(|cx, v| if v.as_bool() == Some(true) { drivers::install_xpadneo(cx) } else { drivers::remove_xpadneo(cx) });

    s.toggle("xone", "Adaptateur sans fil Xbox (xone)", "Pour la clé USB sans fil Xbox et les manettes Xbox branchées en USB")
        .keywords(&["xbox", "adaptateur", "dongle", "xone", "sans fil"])
        .confirm(
            "Le pilote xone sera téléchargé (version vérifiée) et compilé. Le micrologiciel de l'adaptateur est téléchargé chez Microsoft et soumis à ses conditions d'utilisation.",
        )
        .confirm_off("L'adaptateur sans fil Xbox ne fonctionnera plus.")
        .probe(|_| drivers::probe(&drivers::XONE))
        .apply(|cx, v| if v.as_bool() == Some(true) { drivers::install_xone(cx) } else { drivers::remove_xone(cx) });
}

fn i2c_elsewhere() -> bool {
    let Ok(rd) = std::fs::read_dir("/etc/modules-load.d") else { return false };
    rd.flatten()
        .filter(|e| e.path() != Path::new(ddc::MODULES_LOAD))
        .any(|e| files::read(e.path()).is_some_and(|s| s.lines().any(|l| l.trim() == "i2c-dev" || l.trim() == "i2c_dev")))
        || files::read("/etc/modules").is_some_and(|s| s.lines().any(|l| l.trim() == "i2c-dev"))
}

fn displays(m: &mut Module) {
    let mut s = m.section(
        "displays",
        "Écrans externes",
        "Luminosité, contraste, volume et entrée réglés dans l'écran lui-même, sans ses boutons. La résolution et la fréquence restent dans les réglages du bureau.",
    );
    s.toggle("ddc", "Régler les écrans depuis l'ordinateur", "Communication DDC/CI avec les écrans branchés (ddcutil)")
        .keywords(&["ddc", "ddcutil", "luminosité", "écran", "moniteur"])
        .probe(|_| {
            let ours = Path::new(ddc::MODULES_LOAD).exists();
            if ddc::available() && !ours && i2c_elsewhere() {
                return ItemState::value(true).locked("Déjà configuré sur ce système").with_health(Health::Good);
            }
            ItemState::value(ddc::available() && ours)
        })
        .apply(|cx, v| {
            if v.as_bool() == Some(true) {
                pkg::install(cx, &Packages::new(&["ddcutil"]))?;
                files::write(cx, ddc::MODULES_LOAD, "# Musubi (Sōbi) : communication avec les écrans (DDC/CI)\ni2c-dev\n", 0o644)?;
                cmd::check("modprobe", &["i2c-dev"])?;
                let found = ddc::detect(cx)?;
                cx.request_reload();
                let ok = found.iter().filter(|d| d.ok).count();
                Ok(match ok {
                    0 => "Activé, mais aucun écran ne répond : activez l'option « DDC/CI » dans le menu de l'écran, puis « Rechercher les écrans ».".into(),
                    1 => "Activé : 1 écran réglable.".into(),
                    n => format!("Activé : {n} écrans réglables."),
                })
            } else {
                files::remove(cx, ddc::MODULES_LOAD)?;
                let _ = cmd::run("modprobe", &["-r", "i2c-dev"]);
                let _ = std::fs::remove_file(ddc::CACHE);
                cx.request_reload();
                Ok("Les écrans ne sont plus réglés depuis l'ordinateur (ddcutil reste installé).".into())
            }
        });
    s.action("search", "Rechercher les écrans", "À refaire après avoir branché un nouvel écran", "Rechercher")
        .keywords(&["écran", "moniteur", "détecter"])
        .probe(|_| if ddc::available() { ItemState::default() } else { ItemState::unavailable("Activez d'abord « Régler les écrans depuis l'ordinateur ».") })
        .apply(|cx, _| {
            let found = ddc::detect(cx)?;
            cx.request_reload();
            let ok = found.iter().filter(|d| d.ok).count();
            Ok(format!("{} écran{} trouvé{}, dont {ok} réglable{}.", found.len(), s_(found.len()), s_(found.len()), s_(ok)))
        });
    s.list("screens", "Écrans branchés", "Aucun écran recherché pour l'instant").keywords(&["écran", "moniteur"]).probe(|_| {
        let rows: Vec<Row> = ddc::read_cache()
            .iter()
            .map(|d| {
                let r = Row::new(d.title());
                if d.ok {
                    r.subtitle(join(&d.plugged(), "réglable depuis Musubi")).health(Health::Good)
                } else {
                    r.subtitle(join(&d.plugged(), &d.reason.clone().unwrap_or_default())).health(Health::Neutral)
                }
            })
            .collect();
        ItemState::default().with_rows(rows)
    });

    for d in ddc::read_cache().into_iter().filter(|d| d.ok) {
        display_section(m, d);
    }
}

/// « a · b », sans séparateur orphelin si l'un est vide.
fn join(a: &str, b: &str) -> String {
    [a, b].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(" · ")
}

fn s_(n: usize) -> &'static str {
    if n > 1 { "s" } else { "" }
}

fn display_section(m: &mut Module, d: ddc::Display) {
    let id = format!("ecran_{}", d.bus);
    let title = d.title();
    let mut s = m.section(&id, &title, &d.plugged());
    for (code, item, label, kw) in [
        ("10", "luminosite", "Luminosité", "luminosité"),
        ("12", "contraste", "Contraste", "contraste"),
        ("62", "volume", "Volume des haut-parleurs", "volume"),
    ] {
        if !d.has(code) {
            continue;
        }
        let bus = d.bus;
        let max = d.max.get(code).copied().unwrap_or(100).max(1);
        let name = title.clone();
        s.number(&format!("{id}_{item}"), label, "", 0.0, max as f64, 1.0, "")
            .keywords(&[kw, "écran", "ddc"])
            .probe(move |_| match ddc::values(bus).and_then(|v| v.get(code).cloned()) {
                Some(ddc::Vcp::Continuous(v, _)) => ItemState::value(v),
                _ => ItemState::unavailable("L'écran ne répond pas (éteint, en veille ou débranché ?)."),
            })
            .apply(move |cx, v| {
                let n = v.as_f64().unwrap_or(0.0).round() as i64;
                ddc::set(bus, code, &n.to_string(), true)?;
                cx.record(Change::Other { description: format!("{label} de {name} : {n}") });
                Ok(format!("{label} : {n}"))
            })
            .no_verify();
    }
    if d.has("60") && d.inputs.len() > 1 {
        let bus = d.bus;
        let opts: Vec<(String, String)> = d.inputs.clone();
        let refs: Vec<(&str, &str)> = opts.iter().map(|(c, l)| (c.as_str(), l.as_str())).collect();
        let name = title.clone();
        let labels = opts.clone();
        s.choice(&format!("{id}_entree"), "Entrée", "Change la source affichée (l'image de cet ordinateur peut disparaître)", &refs)
            .keywords(&["entrée", "source", "hdmi", "displayport", "écran"])
            .confirm("L'écran va afficher une autre source : pour revenir, utilisez les boutons de l'écran ou Musubi depuis un autre écran.")
            .probe(move |_| match ddc::values(bus).and_then(|v| v.get("60").cloned()) {
                Some(ddc::Vcp::Simple(c)) => ItemState::value(c),
                _ => ItemState::unavailable("L'écran ne répond pas (éteint, en veille ou débranché ?)."),
            })
            .apply(move |cx, v| {
                let code = v.as_str().unwrap_or_default().to_lowercase();
                let Some((_, label)) = labels.iter().find(|(c, _)| *c == code) else { bail!("Entrée inconnue.") };
                ddc::set(bus, "60", &format!("x{code}"), false)?;
                cx.record(Change::Other { description: format!("Entrée de {name} : {label}") });
                Ok(format!("Entrée : {label}"))
            })
            .no_verify();
    }
}

// ---- Réglages gérés par le bureau : Musubi ouvre simplement le bon panneau

#[derive(Clone, Copy)]
enum Panel {
    Display,
    Bluetooth,
    Mouse,
}

/// Commande qui ouvre le panneau du bureau courant, si elle existe.
fn panel_command(desktop: &str, panel: Panel) -> Option<(&'static str, Vec<&'static str>)> {
    let d = desktop.to_lowercase();
    let (prog, args): (&str, Vec<&str>) = if d.contains("gnome") || d.contains("unity") || d.contains("budgie") {
        ("gnome-control-center", vec![match panel {
            Panel::Display => "display",
            Panel::Bluetooth => "bluetooth",
            Panel::Mouse => "mouse",
        }])
    } else if d.contains("kde") {
        ("systemsettings", vec![match panel {
            Panel::Display => "kcm_kscreen",
            Panel::Bluetooth => "kcm_bluetooth",
            Panel::Mouse => "kcm_mouse",
        }])
    } else if d.contains("cinnamon") {
        ("cinnamon-settings", vec![match panel {
            Panel::Display => "display",
            Panel::Bluetooth => "bluetooth",
            Panel::Mouse => "mouse",
        }])
    } else if d.contains("xfce") {
        match panel {
            Panel::Display => ("xfce4-display-settings", vec![]),
            Panel::Bluetooth => ("blueman-manager", vec![]),
            Panel::Mouse => ("xfce4-mouse-settings", vec![]),
        }
    } else {
        return None;
    };
    Some((prog, args))
}

fn current_desktop() -> String {
    std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default()
}

fn open_panel(panel: Panel) -> Result<String> {
    let Some((prog, args)) = panel_command(&current_desktop(), panel).filter(|(p, _)| cmd::exists(p)) else {
        bail!("Les réglages de ce bureau n'ont pas pu être trouvés.");
    };
    std::process::Command::new(prog)
        .args(&args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| anyhow!("Impossible d'ouvrir les réglages du bureau : {e}"))?;
    Ok("Réglages du bureau ouverts.".into())
}

fn desktop(m: &mut Module) {
    let mut s = m.section(
        "desktop",
        "Réglés par le bureau",
        "Ces réglages appartiennent déjà au bureau : Musubi ouvre le bon panneau plutôt que de les dupliquer.",
    );
    for (id, title, sub, panel, kw) in [
        ("open_display", "Résolution, fréquence, HDR", "Disposition des écrans, échelle, fréquence et HDR", Panel::Display, &["résolution", "fréquence", "hdr", "vrr", "échelle"][..]),
        ("open_bluetooth", "Bluetooth", "Associer une manette, un casque ou une souris", Panel::Bluetooth, &["bluetooth", "associer", "appairer"][..]),
        ("open_mouse", "Souris et pavé tactile", "Vitesse, accélération, défilement", Panel::Mouse, &["souris", "pavé tactile", "accélération", "vitesse"][..]),
    ] {
        s.action(id, title, sub, "Ouvrir")
            .user()
            .keywords(kw)
            .probe(move |_| match panel_command(&current_desktop(), panel) {
                Some((p, _)) if cmd::exists(p) => ItemState::default(),
                _ => ItemState::unavailable("Utilisez les réglages de votre bureau."),
            })
            .apply(move |_, _| open_panel(panel));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_panels() {
        assert_eq!(panel_command("GNOME", Panel::Display), Some(("gnome-control-center", vec!["display"])));
        assert_eq!(panel_command("ubuntu:GNOME", Panel::Bluetooth).unwrap().1, vec!["bluetooth"]);
        assert_eq!(panel_command("KDE", Panel::Mouse), Some(("systemsettings", vec!["kcm_mouse"])));
        assert_eq!(panel_command("XFCE", Panel::Display).unwrap().0, "xfce4-display-settings");
        assert!(panel_command("Hyprland", Panel::Display).is_none());
    }
}

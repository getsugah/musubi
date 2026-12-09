//! Inku (インク, « encre ») : impression et numérisation.

use musubi_sdk::prelude::*;
use std::path::Path;
use std::time::Duration;

fn main() {
    let mut m = Module::new("inku");
    printing(&mut m);
    drivers(&mut m);
    scanning(&mut m);
    sharing(&mut m);
    m.run();
}

/* ───────────── Service d'impression ───────────── */

fn cups_packages() -> Packages {
    Packages::new(&["cups"])
}

fn cups_active() -> bool {
    systemd::state("cups.service").is_active() || systemd::state("cups.socket").is_active()
}

fn need_cups() -> Option<ItemState> {
    (!cups_active()).then(|| ItemState::unavailable("Activez d'abord le service d'impression."))
}

#[derive(Debug, Clone, PartialEq)]
struct Printer {
    name: String,
    uri: String,
    state: String,
    default: bool,
}

fn printers() -> Vec<Printer> {
    let default = cmd::capture("lpstat", &["-d"])
        .and_then(|s| s.split_once(':').map(|(_, n)| n.trim().to_string()))
        .unwrap_or_default();
    let devices = cmd::capture("lpstat", &["-v"]).unwrap_or_default();
    let states = cmd::capture("lpstat", &["-p"]).unwrap_or_default();
    parse_printers(&devices, &states, &default)
}

fn parse_printers(devices: &str, states: &str, default: &str) -> Vec<Printer> {
    devices
        .lines()
        .filter_map(|l| {
            // « device for NOM: uri »
            let rest = l.strip_prefix("device for ")?;
            let (name, uri) = rest.split_once(':')?;
            let name = name.trim().to_string();
            let state = states
                .lines()
                .find(|s| s.starts_with(&format!("printer {name} ")))
                .map(|s| {
                    if s.contains("disabled") {
                        "Désactivée"
                    } else if s.contains("printing") {
                        "Impression en cours"
                    } else {
                        "Prête"
                    }
                })
                .unwrap_or("État inconnu")
                .to_string();
            Some(Printer { default: name == default, name, uri: uri.trim().to_string(), state })
        })
        .collect()
}

fn connection_label(uri: &str) -> &'static str {
    match uri.split(':').next().unwrap_or_default() {
        "usb" => "USB",
        "ipp" | "ipps" | "http" | "https" | "dnssd" | "socket" | "lpd" | "smb" => "Réseau",
        "implicitclass" => "Réseau (détectée automatiquement)",
        "cups-pdf" => "Imprimante PDF",
        _ => "Autre",
    }
}

fn printing(m: &mut Module) {
    let mut s = m.section("printing", "Impression", "");
    s.toggle("cups", "Service d'impression", "Nécessaire pour imprimer (CUPS)")
        .packages(&["cups"])
        .keywords(&["cups", "imprimer", "imprimante"])
        .confirm_off("Plus aucune impression ne sera possible depuis cet ordinateur.")
        .probe(|cx| {
            if !pkg::all_installed(cx, &cups_packages()) {
                return ItemState::value(false).with_detail("Non installé : sera installé à l'activation");
            }
            let on = cups_active();
            let st = systemd::state("cups.service");
            let detail = if on && !st.is_active() { "Prêt (démarre à la demande)".to_string() } else { systemd::describe(&st) };
            ItemState::value(on).with_detail(detail).with_health(if on { Health::Good } else { Health::Neutral })
        })
        .apply(|cx, v| {
            if v.as_bool() == Some(true) {
                pkg::install(cx, &cups_packages())?;
                systemd::enable_now(cx, "cups.service")?;
                Ok("Service d'impression activé.".into())
            } else {
                for u in ["cups-browsed.service", "cups.path", "cups.socket", "cups.service"] {
                    systemd::disable_now(cx, u)?;
                }
                Ok("Service d'impression désactivé.".into())
            }
        });

    s.toggle(
        "browsed",
        "Ajouter les imprimantes réseau automatiquement",
        "Les imprimantes partagées du réseau local apparaissent d'elles-mêmes",
    )
    .packages(&["cups-browsed"])
    .keywords(&["réseau", "automatique", "airprint"])
    .probe(|cx| {
        if let Some(st) = need_cups() {
            return st;
        }
        if !pkg::all_installed(cx, &Packages::new(&["cups-browsed"])) {
            return ItemState::value(false).with_detail("Non installé : sera installé à l'activation");
        }
        let st = systemd::state("cups-browsed.service");
        ItemState::value(st.is_active()).with_detail(systemd::describe(&st))
    })
    .apply(|cx, v| {
        if v.as_bool() == Some(true) {
            pkg::install(cx, &Packages::new(&["cups-browsed"]))?;
            systemd::enable_now(cx, "cups-browsed.service")?;
            Ok("Les imprimantes réseau seront ajoutées automatiquement.".into())
        } else {
            systemd::disable_now(cx, "cups-browsed.service")?;
            Ok("Ajout automatique des imprimantes réseau désactivé.".into())
        }
    });

    s.list("printers", "Imprimantes installées", "Aucune imprimante installée")
        .user()
        .probe(|_| {
            if let Some(st) = need_cups() {
                return st;
            }
            let rows: Vec<Row> = printers()
                .into_iter()
                .map(|p| {
                    let state = if p.default { format!("{} · par défaut", p.state) } else { p.state.clone() };
                    Row::new(&p.name)
                        .subtitle(format!("{} · {}", connection_label(&p.uri), state))
                        .health(if p.state == "Désactivée" { Health::Warning } else { Health::Good })
                        .action(RowAction { item: "test_page".into(), label: "Page de test".into(), value: json!(p.name), destructive: false, input: None })
                })
                .collect();
            ItemState::default().with_rows(rows)
        });

    s.choice("default_printer", "Imprimante par défaut", "Utilisée quand aucune n'est choisie", &[])
        .probe(|_| {
            if let Some(st) = need_cups() {
                return st;
            }
            let list = printers();
            if list.is_empty() {
                return ItemState::unavailable("Aucune imprimante installée.");
            }
            let current = list.iter().find(|p| p.default).map(|p| p.name.clone()).unwrap_or_default();
            ItemState::value(current).with_options(list.iter().map(|p| ChoiceOption::new(&p.name, &p.name)).collect())
        })
        .apply(|_, v| {
            let name = v.as_str().unwrap_or_default();
            cmd::check("lpadmin", &["-d", name])?;
            Ok(format!("« {name} » est l'imprimante par défaut."))
        });

    s.action("discover", "Rechercher des imprimantes", "Imprimantes USB et réseau utilisables sans pilote", "Rechercher")
        .keywords(&["ajouter", "nouvelle imprimante"])
        .probe(|_| need_cups().unwrap_or_default())
        .apply(|cx, _| {
            cx.progress("Recherche des imprimantes (jusqu'à 10 secondes)…");
            let out = cmd::run_timeout("lpinfo", &["--timeout", "8", "-v"], Duration::from_secs(12))
                .map(|o| o.stdout)
                .unwrap_or_default();
            let installed: Vec<String> = printers().into_iter().map(|p| p.uri).collect();
            let rows: Vec<Row> = parse_lpinfo(&out)
                .into_iter()
                .map(|(uri, label)| {
                    let known = installed.contains(&uri);
                    let row = Row::new(&label).subtitle(format!("{} · {uri}", connection_label(&uri)));
                    if known {
                        row.value("Déjà installée").health(Health::Good)
                    } else {
                        row.action(RowAction { item: "add_printer".into(), label: "Ajouter".into(), value: json!(uri), destructive: false, input: None })
                    }
                })
                .collect();
            let n = rows.len();
            cx.set_rows(rows);
            Ok(if n == 0 { "Aucune imprimante trouvée. Vérifiez qu'elle est allumée et connectée.".into() } else { format!("{n} imprimante(s) trouvée(s).") })
        });

    s.action("add_printer", "Ajouter une imprimante", "Adresse de l'imprimante (URI)", "Ajouter")
        .hidden()
        .apply(|cx, v| {
            let uri = v.as_str().unwrap_or_default().trim();
            if uri.is_empty() || !uri.contains(':') {
                bail!("Adresse d'imprimante invalide.");
            }
            let name = printer_name(uri);
            cx.progress(format!("Ajout de {name} (mode sans pilote)…"));
            let out = cmd::run("lpadmin", &["-p", &name, "-E", "-v", uri, "-m", "everywhere"])?;
            if !out.success() {
                bail!(
                    "Cette imprimante ne fonctionne pas sans pilote. Installez les pilotes recommandés (section Pilotes), puis ajoutez-la depuis les paramètres d'impression du bureau.\n{}",
                    out.stderr.trim()
                );
            }
            if printers().iter().all(|p| !p.default) {
                let _ = cmd::run("lpadmin", &["-d", &name]);
            }
            cx.record(Change::Other { description: format!("Imprimante {name} ajoutée ({uri})") });
            Ok(format!("Imprimante « {name} » ajoutée."))
        });

    s.action("test_page", "Imprimer une page de test", "Nom de l'imprimante", "Imprimer")
        .user()
        .hidden()
        .apply(|_, v| {
            let name = v.as_str().unwrap_or_default();
            let page = ["/usr/share/cups/data/testprint", "/usr/share/cups/data/default-testpage.pdf"]
                .into_iter()
                .find(|p| Path::new(p).exists())
                .ok_or_else(|| anyhow!("Page de test de CUPS introuvable."))?;
            cmd::check("lp", &["-d", name, "-t", "Page de test Musubi", page])?;
            Ok(format!("Page de test envoyée à « {name} »."))
        });
}

/// `lpinfo -v` : garde les imprimantes réelles (avec adresse complète).
fn parse_lpinfo(text: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for l in text.lines() {
        let Some((class, uri)) = l.trim().split_once(' ') else { continue };
        let uri = uri.trim();
        if !matches!(class, "direct" | "network") || !uri.contains("://") || uri.ends_with("://") {
            continue;
        }
        let scheme = uri.split(':').next().unwrap_or_default();
        if matches!(scheme, "socket" | "lpd" | "http" | "https" | "beh" | "smb") && !uri.contains("dnssd") {
            continue;
        }
        let label = uri_label(uri);
        if !out.iter().any(|(_, l)| *l == label) {
            out.push((uri.to_string(), label));
        }
    }
    out
}

fn uri_label(uri: &str) -> String {
    let rest = uri.split("://").nth(1).unwrap_or(uri);
    let first = rest.split(['/', '?']).next().unwrap_or(rest);
    percent_decode(first).replace("._ipp._tcp.local", "").replace("._ipps._tcp.local", "").replace(".local", "")
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len()
            && let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        out.push(if b[i] == b'+' { b' ' } else { b[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn printer_name(uri: &str) -> String {
    let mut n: String = uri_label(uri)
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    while n.contains("__") {
        n = n.replace("__", "_");
    }
    let n = n.trim_matches('_').chars().take(40).collect::<String>();
    if n.is_empty() { "Imprimante".into() } else { n }
}

/* ───────────── Pilotes ───────────── */

#[derive(Debug, Clone, PartialEq)]
struct UsbDevice {
    brand: &'static str,
    product: String,
    printer: bool,
    scanner: bool,
}

fn brand(vendor: &str) -> Option<&'static str> {
    Some(match vendor {
        "03f0" => "HP",
        "04b8" => "Epson",
        "04f9" => "Brother",
        "04a9" => "Canon",
        "04e8" => "Samsung",
        "0924" => "Xerox",
        "043d" => "Lexmark",
        "0482" => "Kyocera",
        "04da" => "Panasonic",
        "413c" => "Dell",
        "05ca" => "Ricoh",
        _ => return None,
    })
}

/// Imprimantes et scanners USB connectés (lecture de /sys).
fn usb_devices(root: &Path) -> Vec<UsbDevice> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(root.join("sys/bus/usb/devices")) else { return out };
    for e in rd.flatten() {
        let dev = e.path();
        let Ok(vendor) = std::fs::read_to_string(dev.join("idVendor")) else { continue };
        let vendor = vendor.trim().to_lowercase();
        let mut printer = false;
        let mut scanner = false;
        if let Ok(ifaces) = std::fs::read_dir(&dev) {
            for i in ifaces.flatten() {
                if let Ok(c) = std::fs::read_to_string(i.path().join("bInterfaceClass")) {
                    match c.trim() {
                        "07" => printer = true,
                        "06" => scanner = true,
                        _ => {}
                    }
                }
            }
        }
        if !(printer || scanner) {
            continue;
        }
        let product = std::fs::read_to_string(dev.join("product")).map(|s| s.trim().to_string()).unwrap_or_default();
        out.push(UsbDevice { brand: brand(&vendor).unwrap_or("Autre marque"), product, printer, scanner });
    }
    out.sort_by(|a, b| (a.brand, &a.product).cmp(&(b.brand, &b.product)));
    out
}

fn brand_packages(brand: &str) -> Option<Packages> {
    Some(match brand {
        "HP" => Packages::new(&["hplip"]),
        "Epson" => Packages::new(&["epson-inkjet-printer-escpr"]).debian(&["printer-driver-escpr"]),
        "Brother" => Packages::new(&["printer-driver-brlaser"]).arch(&["brlaser"]).suse(&["brlaser"]),
        "Samsung" | "Xerox" => Packages::new(&["splix"]).debian(&["printer-driver-splix"]),
        "Canon" => Packages::new(&["gutenprint-cups"]).debian(&["printer-driver-gutenprint"]).arch(&["gutenprint"]).suse(&["gutenprint"]),
        _ => return None,
    })
}

fn generic_packages() -> Packages {
    Packages::new(&["gutenprint-cups", "foomatic-db", "ipp-usb"])
        .debian(&["printer-driver-gutenprint", "foomatic-db-compressed-ppds", "ipp-usb"])
        .arch(&["gutenprint", "foomatic-db", "ipp-usb"])
        .suse(&["gutenprint", "OpenPrintingPPDs", "ipp-usb"])
}

fn detected_brand_packages(cx: &Ctx) -> (Vec<&'static str>, Vec<String>) {
    let mut brands: Vec<&'static str> = usb_devices(Path::new("/")).into_iter().filter(|d| d.printer).map(|d| d.brand).collect();
    brands.dedup();
    let mut pk: Vec<String> = brands.iter().filter_map(|b| brand_packages(b)).flat_map(|p| p.resolve(cx.family())).collect();
    pk.dedup();
    (brands, pk)
}

fn drivers(m: &mut Module) {
    let mut s = m.section(
        "drivers",
        "Pilotes",
        "Les imprimantes récentes fonctionnent sans pilote. Les modèles plus anciens ont besoin de pilotes, installés ici en un clic.",
    );
    s.list("hardware", "Appareils USB détectés", "Aucune imprimante ni scanner branché en USB")
        .probe(|_| {
            let rows = usb_devices(Path::new("/"))
                .into_iter()
                .map(|d| {
                    let kind = match (d.printer, d.scanner) {
                        (true, true) => "Imprimante et scanner",
                        (true, false) => "Imprimante",
                        _ => "Scanner",
                    };
                    Row::new(format!("{} {}", d.brand, d.product).trim().to_string()).subtitle(kind)
                })
                .collect();
            ItemState::default().with_rows(rows)
        });

    s.action("drivers_brand", "Pilotes du fabricant", "Selon les imprimantes USB branchées", "Installer")
        .keywords(&["hp", "hplip", "epson", "brother", "canon", "pilote"])
        .probe(|cx| {
            let (brands, pk) = detected_brand_packages(cx);
            if brands.is_empty() {
                return ItemState::unavailable("Aucune imprimante USB détectée. Les imprimantes réseau récentes n'ont pas besoin de pilote.");
            }
            if pk.is_empty() {
                return ItemState::unavailable(format!("Pas de pilote libre connu pour {}.", brands.join(", ")));
            }
            let missing = pkg::missing(cx.package_manager(), &pk);
            if missing.is_empty() {
                ItemState::value(true).locked("Déjà installés").with_detail(format!("{} · {}", brands.join(", "), pk.join(", "))).with_health(Health::Good)
            } else {
                ItemState::value(false).with_detail(format!("{} : {}", brands.join(", "), missing.join(", ")))
            }
        })
        .apply(|cx, _| {
            let (brands, pk) = detected_brand_packages(cx);
            pkg::install(cx, &Packages::exact(pk))?;
            Ok(format!("Pilotes installés pour {}.", brands.join(", ")))
        });

    s.action("drivers_generic", "Pilotes génériques", "Gutenprint et Foomatic : des milliers de modèles anciens", "Installer")
        .keywords(&["gutenprint", "foomatic", "pilote"])
        .probe(|cx| {
            let p = generic_packages().resolve(cx.family());
            let missing = pkg::missing(cx.package_manager(), &p);
            if missing.is_empty() {
                ItemState::value(true).locked("Déjà installés").with_health(Health::Good)
            } else {
                ItemState::value(false).with_detail(format!("À installer : {}", missing.join(", ")))
            }
        })
        .apply(|cx, _| {
            pkg::install(cx, &generic_packages())?;
            Ok("Pilotes génériques installés.".into())
        });
}

/* ───────────── Numérisation ───────────── */

fn scan_packages() -> Packages {
    Packages::new(&["sane-backends", "sane-airscan", "ipp-usb"])
        .debian(&["sane-utils", "sane-airscan", "ipp-usb"])
        .arch(&["sane", "sane-airscan", "ipp-usb"])
}

fn scanning(m: &mut Module) {
    let mut s = m.section("scanning", "Numérisation", "");
    s.action("scan_support", "Prise en charge des scanners", "Scanners USB et réseau, y compris sans pilote (eSCL, WSD)", "Installer")
        .keywords(&["scanner", "sane", "numériser"])
        .probe(|cx| {
            let missing = pkg::missing(cx.package_manager(), &scan_packages().resolve(cx.family()));
            if missing.is_empty() {
                ItemState::value(true).locked("Déjà installée").with_health(Health::Good)
            } else {
                ItemState::value(false).with_detail(format!("À installer : {}", missing.join(", ")))
            }
        })
        .apply(|cx, _| {
            pkg::install(cx, &scan_packages())?;
            Ok("Prise en charge des scanners installée.".into())
        });

    s.action("find_scanners", "Scanners disponibles", "Recherche sur l'USB et le réseau local", "Rechercher")
        .user()
        .probe(|_| {
            if cmd::exists("scanimage") {
                ItemState::default()
            } else {
                ItemState::unavailable("Installez d'abord la prise en charge des scanners.")
            }
        })
        .apply(|cx, _| {
            cx.progress("Recherche des scanners (jusqu'à 20 secondes)…");
            let out = cmd::run_timeout("scanimage", &["-L"], Duration::from_secs(20)).map(|o| o.stdout).unwrap_or_default();
            let rows: Vec<Row> = out
                .lines()
                .filter_map(|l| {
                    // device `airscan:e0:HP' is a eSCL HP ip=… scanner
                    let rest = l.strip_prefix("device `")?;
                    let (dev, desc) = rest.split_once("' is a ")?;
                    Some(Row::new(desc.trim_end_matches(" scanner").trim()).subtitle(dev))
                })
                .collect();
            let n = rows.len();
            cx.set_rows(rows);
            Ok(if n == 0 { "Aucun scanner trouvé.".into() } else { format!("{n} scanner(s) trouvé(s).") })
        });
}

/* ───────────── Partage d'imprimantes ───────────── */

fn sharing(m: &mut Module) {
    let mut s = m.advanced_section("sharing", "Partage d'imprimantes", "");
    s.toggle("share_printers", "Partager mes imprimantes", "Les autres ordinateurs du réseau local peuvent imprimer ici")
        .keywords(&["partager", "imprimante", "réseau"])
        .probe(|_| {
            if let Some(st) = need_cups() {
                return st;
            }
            match cmd::capture("cupsctl", &[]) {
                Some(out) => ItemState::value(out.lines().any(|l| l.trim() == "_share_printers=1")),
                None => ItemState::unavailable("Lecture de la configuration d'impression impossible."),
            }
        })
        .apply(|cx, v| {
            if v.as_bool() == Some(true) {
                cmd::check("cupsctl", &["--share-printers"])?;
                firewall::open(cx, &firewall::IPP)?;
            } else {
                cmd::check("cupsctl", &["--no-share-printers"])?;
                firewall::close(cx, &firewall::IPP)?;
            }
            cx.record(Change::Other { description: format!("Partage des imprimantes : {}", if v.as_bool() == Some(true) { "activé" } else { "désactivé" }) });
            // cupsctl redémarre CUPS : laisser le service revenir
            std::thread::sleep(Duration::from_millis(800));
            Ok("Partage des imprimantes mis à jour.".into())
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lpstat_parsing() {
        let dev = "device for HP_LaserJet: ipp://hp.local/ipp/print\ndevice for PDF: cups-pdf:/\n";
        let st = "printer HP_LaserJet is idle.  enabled since Mon\nprinter PDF disabled since Mon -\n";
        let p = parse_printers(dev, st, "HP_LaserJet");
        assert_eq!(p.len(), 2);
        assert!(p[0].default && p[0].state == "Prête");
        assert_eq!(p[1].state, "Désactivée");
        assert_eq!(connection_label(&p[0].uri), "Réseau");
    }

    #[test]
    fn lpinfo_parsing_and_names() {
        let text = "network beh\nnetwork ipp\ndirect usb://HP/LaserJet%20M110w?serial=X\nnetwork dnssd://HP%20LaserJet%20M110w%20%5B1234%5D._ipp._tcp.local/?uuid=a\nnetwork socket\n";
        let p = parse_lpinfo(text);
        assert_eq!(p.len(), 2);
        assert_eq!(p[1].1, "HP LaserJet M110w [1234]");
        assert_eq!(printer_name(&p[1].0), "HP_LaserJet_M110w_1234");
    }

    #[test]
    fn usb_detection() {
        let d = tempfile_dir();
        let dev = d.join("sys/bus/usb/devices/1-2");
        std::fs::create_dir_all(dev.join("1-2:1.0")).unwrap();
        std::fs::write(dev.join("idVendor"), "03f0\n").unwrap();
        std::fs::write(dev.join("product"), "LaserJet M110w\n").unwrap();
        std::fs::write(dev.join("1-2:1.0/bInterfaceClass"), "07\n").unwrap();
        let found = usb_devices(&d);
        assert_eq!(found, [UsbDevice { brand: "HP", product: "LaserJet M110w".into(), printer: true, scanner: false }]);
        std::fs::remove_dir_all(d).unwrap();
    }

    fn tempfile_dir() -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("inku-test-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }
}

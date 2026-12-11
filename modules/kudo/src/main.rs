//! Kudō (駆動, « la mise en mouvement ») : pilotes et micrologiciels.
//!
//! - le pilote utilisé par chaque composant, avec un verdict en mots simples ;
//! - les micrologiciels manquants signalés par le noyau au démarrage ;
//! - des propositions seulement quand elles apportent quelque chose : micrologiciel,
//!   microcode du processeur (dépôts officiels), pilote NVIDIA ou Broadcom (sections
//!   non libres de Debian ou RPM Fusion, toujours après accord) ;
//! - l'origine des pilotes et l'état de Secure Boot.

mod detect;
mod sources;

use detect::{Component, Kind, Verdict};
use musubi_sdk::prelude::*;

/// Une proposition : identifiant, titre, explication, paquets, dépôt tiers ?, déjà fait ?
#[derive(Debug, Clone)]
struct Proposal {
    id: String,
    title: String,
    text: String,
    packages: Vec<String>,
    third_party: bool,
    done: bool,
}

fn components() -> Vec<Component> {
    static CACHE: std::sync::OnceLock<Vec<Component>> = std::sync::OnceLock::new();
    CACHE
        .get_or_init(|| {
            let mut v = detect::pci();
            v.extend(detect::usb());
            v
        })
        .clone()
}

fn missing() -> Vec<(String, String)> {
    static CACHE: std::sync::OnceLock<Vec<(String, String)>> = std::sync::OnceLock::new();
    CACHE.get_or_init(detect::missing_firmware).clone()
}

fn cpu_vendor() -> Option<&'static str> {
    let info = files::read("/proc/cpuinfo")?;
    let v = info.lines().find_map(|l| l.strip_prefix("vendor_id"))?;
    if v.contains("AuthenticAMD") {
        Some("AMD")
    } else if v.contains("GenuineIntel") {
        Some("Intel")
    } else {
        None
    }
}

fn cpu_name() -> String {
    files::read("/proc/cpuinfo")
        .and_then(|i| i.lines().find_map(|l| l.strip_prefix("model name").map(|v| v.trim_start_matches([' ', '\t', ':']).to_string())))
        .unwrap_or_else(|| "Processeur".into())
}

fn microcode_package(cx: &Ctx) -> Option<&'static str> {
    Some(match (cx.family(), cpu_vendor()?) {
        (Family::Debian, "AMD") => "amd64-microcode",
        (Family::Debian, _) => "intel-microcode",
        (Family::Fedora, "AMD") => "amd-ucode-firmware",
        (Family::Fedora, _) => "microcode_ctl",
        _ => return None,
    })
}

fn installed(cx: &Ctx, p: &str) -> bool {
    pkg::is_installed(cx.package_manager(), p)
}

fn kernel_headers(cx: &Ctx) -> String {
    let release = files::read("/proc/sys/kernel/osrelease").unwrap_or_default().trim().to_string();
    if cx.family() == Family::Fedora { format!("kernel-devel-{release}") } else { format!("linux-headers-{release}") }
}

/// Propositions utiles pour cette machine, d'après ce qui est détecté maintenant.
fn proposals(cx: &Ctx) -> Vec<Proposal> {
    let mut out = Vec::new();
    // Micrologiciels manquants : un paquet par famille de micrologiciels
    let mut seen = Vec::new();
    for (_, fw) in missing() {
        let p = detect::firmware_package(cx.family(), &fw);
        if seen.contains(&p) {
            continue;
        }
        seen.push(p);
        let done = installed(cx, p);
        out.push(Proposal {
            id: format!("fw:{p}"),
            title: format!("Micrologiciel manquant : {fw}"),
            text: if done { format!("Paquet {p} déjà installé : redémarrez pour le charger") } else { format!("Paquet {p} · fait démarrer le composant concerné") },
            packages: vec![p.to_string()],
            third_party: false,
            done,
        });
    }
    // Microcode du processeur
    if let Some(p) = microcode_package(cx) {
        let done = installed(cx, p) || (cx.family() == Family::Fedora && installed(cx, "linux-firmware") && cpu_vendor() == Some("AMD"));
        out.push(Proposal {
            id: "microcode".into(),
            title: "Microcode du processeur".into(),
            text: if done { format!("{p} · installé (correctifs de sécurité et de stabilité du processeur)") } else { format!("{p} · correctifs de sécurité et de stabilité du processeur") },
            packages: vec![p.to_string()],
            third_party: false,
            done,
        });
    }
    // NVIDIA sans le pilote du constructeur
    let comps = components();
    if comps.iter().any(|c| c.kind == Kind::Graphics && c.vendor_id == "10de") {
        let done = comps.iter().any(|c| c.kind == Kind::Graphics && c.driver.as_deref() == Some("nvidia"));
        let (packages, text) = match cx.family() {
            Family::Fedora => (vec!["akmod-nvidia".to_string(), "xorg-x11-drv-nvidia-cuda".to_string()], "Depuis RPM Fusion (dépôt tiers) · meilleur pour les jeux que le pilote libre nouveau"),
            _ => (vec!["nvidia-driver".to_string(), "firmware-misc-nonfree".to_string(), kernel_headers(cx)], "Depuis la section non libre de Debian · meilleur pour les jeux que le pilote libre nouveau"),
        };
        out.push(Proposal { id: "nvidia".into(), title: "Pilote NVIDIA du constructeur".into(), text: if done { "Installé et utilisé".into() } else { text.into() }, packages, third_party: true, done });
    }
    // Wi-Fi Broadcom mal pris en charge
    if comps.iter().any(|c| c.kind == Kind::Wifi && c.vendor_id == "14e4" && matches!(c.driver.as_deref(), None | Some("b43") | Some("bcma"))) {
        let packages = match cx.family() {
            Family::Fedora => vec!["akmod-wl".to_string()],
            _ => vec!["broadcom-sta-dkms".to_string(), kernel_headers(cx)],
        };
        out.push(Proposal { id: "broadcom".into(), title: "Pilote Wi-Fi Broadcom".into(), text: "Pilote du constructeur, plus stable que le pilote générique".into(), packages, third_party: true, done: false });
    }
    out
}

fn secure_boot() -> bool {
    let Ok(rd) = std::fs::read_dir("/sys/firmware/efi/efivars") else { return false };
    rd.flatten()
        .find(|e| e.file_name().to_string_lossy().starts_with("SecureBoot-"))
        .and_then(|e| std::fs::read(e.path()).ok())
        .is_some_and(|b| b.last() == Some(&1))
}

fn verdict_label(v: Verdict) -> &'static str {
    match v {
        Verdict::Complete => "Complet",
        Verdict::Generic => "Générique",
        Verdict::ToFix => "À régler",
        Verdict::None => "Aucun pilote",
    }
}

fn component_rows() -> Vec<Row> {
    let missing = missing();
    let mut rows = Vec::new();
    // Processeur : microcode chargé (révision) — vérifié par le noyau
    let rev = files::read("/proc/cpuinfo").and_then(|i| i.lines().find_map(|l| l.strip_prefix("microcode").map(|v| v.trim_start_matches([' ', '\t', ':']).to_string())));
    rows.push(
        Row::new(format!("Processeur · {}", cpu_name()))
            .subtitle(match &rev {
                Some(r) => format!("Microcode chargé (révision {r})"),
                None => "Microcode non signalé".into(),
            })
            .value("Complet")
            .health(Health::Good),
    );
    for c in components() {
        let (v, why) = detect::verdict(&c, &missing);
        let name = if c.vendor.is_empty() || c.name.starts_with(&c.vendor) { c.name.clone() } else { format!("{} {}", c.vendor, c.name) };
        rows.push(Row::new(format!("{} · {name}", c.kind.label())).subtitle(why).value(verdict_label(v)).health(match v {
            Verdict::Complete => Health::Good,
            Verdict::Generic => Health::Neutral,
            Verdict::ToFix => Health::Warning,
            Verdict::None => Health::Neutral,
        }));
    }
    rows
}

fn find_proposal(cx: &Ctx, v: &Value) -> Result<Proposal> {
    let id = v.as_str().unwrap_or_default();
    // Seules les propositions détectées maintenant peuvent être installées
    proposals(cx).into_iter().find(|p| p.id == id).ok_or_else(|| anyhow!("Cette proposition n'est plus d'actualité : actualisez la page."))
}

fn install(cx: &mut Ctx, v: &Value) -> Result<String> {
    let p = find_proposal(cx, v)?;
    if p.third_party {
        bail!("Ce pilote demande l'accord pour un dépôt tiers.");
    }
    if p.done {
        return Ok("Déjà installé.".into());
    }
    pkg::install(cx, &Packages::exact(p.packages.clone()))?;
    Ok(format!("{} installé. Redémarrez l'ordinateur pour qu'il soit pris en compte.", p.title))
}

fn install_third_party(cx: &mut Ctx, v: &Value) -> Result<String> {
    let p = find_proposal(cx, v)?;
    if !p.third_party {
        return install(cx, v);
    }
    if p.done {
        return Ok("Déjà installé.".into());
    }
    if secure_boot() {
        bail!("Secure Boot est activé : ce pilote doit être signé pour se charger, ce que Musubi ne fait pas encore. Désactivez Secure Boot ou suivez la documentation de votre distribution.");
    }
    match cx.family() {
        Family::Debian => sources::enable_debian(cx, &["contrib", "non-free", "non-free-firmware"])?,
        Family::Fedora => {
            let version = cx.sys.os.version_id.clone().unwrap_or_default();
            sources::enable_rpmfusion(cx, &version)?
        }
        _ => bail!("Installation automatique non prise en charge sur cette distribution."),
    }
    cx.progress("Installation du pilote (plusieurs minutes : il est compilé pour votre noyau)…");
    pkg::install(cx, &Packages::exact(p.packages.clone()))?;
    Ok(format!("{} installé. Redémarrez l'ordinateur pour l'utiliser.", p.title))
}

fn main() {
    let mut m = Module::new("kudo");

    let mut s = m.section("components", "Mes composants", "Le pilote que chaque composant utilise en ce moment.");
    s.info("summary", "État des pilotes").keywords(&["pilote", "driver", "firmware"]).probe(|cx| {
        let rows = component_rows();
        let to_fix = rows.iter().filter(|r| r.health == Health::Warning).count();
        let open: Vec<Proposal> = proposals(cx).into_iter().filter(|p| !p.done && !p.third_party).collect();
        if to_fix + open.len() == 0 {
            ItemState::value("Tous les composants ont leur pilote").with_health(Health::Good)
        } else {
            let first = rows.iter().find(|r| r.health == Health::Warning).map(|r| r.title.clone()).or_else(|| open.first().map(|p| p.title.clone())).unwrap_or_default();
            let n = to_fix.max(open.len());
            ItemState::value(format!("{n} point{} à régler", if n > 1 { "s" } else { "" }))
                .with_detail(format!("{first} : voir Propositions"))
                .with_reason(first)
                .with_health(Health::Warning)
        }
    });
    s.list("devices", "Composants", "Aucun composant détecté").keywords(&["carte graphique", "wi-fi", "bluetooth", "son", "webcam", "réseau"]).probe(|_| {
        let rows = component_rows();
        let n = rows.len();
        ItemState::default().with_rows(rows).with_detail(format!("{n} composants · Complet : le pilote fait tout ce que sait faire le composant ; Générique : fonctionne, certaines fonctions peuvent manquer"))
    });

    let mut s = m.section("proposals", "Propositions", "Seulement quand un pilote apporte vraiment quelque chose.");
    s.list("proposals", "Pilotes et micrologiciels proposés", "Rien à installer : tout est en ordre").keywords(&["installer", "nvidia", "microcode", "micrologiciel"]).probe(|cx| {
        let rows: Vec<Row> = proposals(cx)
            .into_iter()
            .map(|p| {
                let origin = if p.third_party {
                    if cx.family() == Family::Fedora { "RPM Fusion · dépôt tiers" } else { "Section non libre de Debian" }
                } else {
                    "Dépôt officiel"
                };
                let mut r = Row::new(p.title.clone()).subtitle(format!("{} · {origin}", p.text)).health(if p.done { Health::Good } else { Health::Warning });
                if p.done {
                    r = r.value("Installé");
                } else {
                    let item = if p.third_party { "install_extra" } else { "install" };
                    r = r.action(RowAction { item: item.into(), label: if p.third_party { "Installer…".into() } else { "Installer".into() }, value: json!(p.id), destructive: false, input: None });
                }
                r
            })
            .collect();
        ItemState::default().with_rows(rows)
    });
    s.action("install", "Installer un pilote", "Proposition", "Installer").hidden().apply(install);
    s.action("install_extra", "Installer un pilote d'un dépôt tiers", "Proposition", "Installer")
        .hidden()
        .confirm("Ce pilote vient de RPM Fusion (dépôt tiers de Fedora) ou de la section non libre de Debian : cette source sera ajoutée à vos sources de logiciels. Le pilote est compilé pour votre noyau, puis un redémarrage est nécessaire.")
        .apply(install_third_party);

    let mut s = m.section("sources", "D'où viennent les pilotes", "Vous savez toujours ce qui est installé et d'où.");
    s.list("origins", "Sources des pilotes", "").keywords(&["dépôt", "non-free", "rpm fusion", "secure boot"]).probe(|cx| {
        let mut rows = vec![Row::new(format!("Dépôts officiels de {}", cx.sys.os.name)).subtitle("Utilisés en priorité").value("Actifs").health(Health::Good)];
        match cx.family() {
            Family::Debian => {
                let c = sources::debian_components(&files::read(sources::DEB822).unwrap_or_default(), &files::read(sources::LEGACY).unwrap_or_default());
                let has = |x: &str| c.iter().any(|v| v == x);
                rows.push(Row::new("Micrologiciels non libres de Debian").subtitle("Section non-free-firmware : Wi-Fi, Bluetooth, cartes graphiques").value(if has("non-free-firmware") { "Activée" } else { "Désactivée" }).health(if has("non-free-firmware") { Health::Good } else { Health::Warning }));
                rows.push(Row::new("Logiciels non libres de Debian").subtitle("Sections contrib et non-free : ajoutées seulement avec votre accord, si un pilote en a besoin").value(if has("non-free") { "Activées" } else { "Non ajoutées" }).health(Health::Neutral));
            }
            Family::Fedora => {
                let on = sources::rpmfusion_present();
                rows.push(Row::new("RPM Fusion (dépôt tiers)").subtitle("Ajouté seulement avec votre accord, si un pilote en a besoin").value(if on { "Ajouté" } else { "Non ajouté" }).health(Health::Neutral));
            }
            _ => {}
        }
        rows.push(if secure_boot() {
            Row::new("Secure Boot activé").subtitle("Un pilote compilé sur cet ordinateur doit être signé pour se charger").health(Health::Warning)
        } else {
            Row::new("Secure Boot désactivé").subtitle("Les pilotes compilés sur cet ordinateur se chargent sans signature").health(Health::Neutral)
        });
        ItemState::default().with_rows(rows)
    });
    m.run();
}

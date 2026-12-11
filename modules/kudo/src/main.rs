//! Kudō (駆動, « la mise en mouvement ») : pilotes et micrologiciels.
//!
//! - le pilote utilisé par chaque composant, avec un verdict en mots simples ;
//! - les micrologiciels manquants signalés par le noyau au démarrage ;
//! - des propositions seulement quand elles apportent quelque chose : micrologiciel,
//!   microcode du processeur (dépôts officiels), pilote NVIDIA ou Broadcom (sections
//!   non libres de Debian ou RPM Fusion, toujours après accord) ;
//! - l'origine des pilotes et l'état de Secure Boot.

mod compute;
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

/// Distribution de cette machine, connue dès la description du module (réglages propres
/// à Debian ou à Fedora).
fn local_family() -> Family {
    let os = musubi_sdk::core::system::OsRelease::parse(&files::read("/etc/os-release").unwrap_or_default());
    let all: Vec<&str> = std::iter::once(os.id.as_str()).chain(os.id_like.iter().map(String::as_str)).collect();
    if all.iter().any(|i| *i == "fedora" || *i == "rhel") {
        Family::Fedora
    } else if all.iter().any(|i| *i == "debian" || *i == "ubuntu") {
        Family::Debian
    } else {
        Family::Other
    }
}

fn opencl_stack(cx: &Ctx) -> Option<compute::Stack> {
    compute::choose(&compute::graphics(&components()), &compute::amd_targets(), cx.family())
}

fn main() {
    // Test OpenCL lancé dans un processus à part par compute::verify
    if std::env::args().nth(1).as_deref() == Some("opencl-test") {
        compute::opencl_test();
        return;
    }
    let family = local_family();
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

    compute_section(&mut m);
    sources_section(&mut m, family);
    m.run();
}

/* ───────────── Calcul sur la carte graphique ───────────── */

fn compute_section(m: &mut Module) {
    let mut s = m.section(
        "compute",
        "Calcul sur la carte graphique",
        "Certains logiciels confient leurs calculs à la carte graphique pour aller bien plus vite : retouche photo (Darktable, GIMP), montage vidéo (DaVinci Resolve), tableurs, rendu 3D, calcul scientifique. Il leur faut un pilote de calcul, qu'aucune distribution n'installe d'office.",
    );

    s.toggle("opencl", "Calcul sur la carte graphique (OpenCL)", "Installe le pilote de calcul adapté à votre carte, puis vérifie par un vrai calcul")
        .keywords(&["opencl", "gpu", "calcul", "darktable", "davinci", "resolve", "rocm", "rusticl"])
        .confirm("Musubi installe le pilote OpenCL adapté à votre carte depuis les dépôts officiels, puis fait faire un petit calcul à la carte pour vérifier.")
        .probe(|cx| {
            let Some(stack) = opencl_stack(cx) else { return ItemState::unavailable("Aucune carte graphique compatible détectée.") };
            if stack == compute::Stack::Nvidia {
                let on = components().iter().any(|c| c.kind == Kind::Graphics && c.driver.as_deref() == Some("nvidia"));
                return ItemState::unavailable(if on { "Fourni par le pilote NVIDIA installé." } else { "Avec une carte NVIDIA, OpenCL vient avec le pilote du constructeur (voir Propositions)." });
            }
            let pk = compute::packages(stack, cx.family());
            let on = pkg::is_installed(cx.package_manager(), pk[0]);
            let st = ItemState::value(on);
            if !on {
                return st.with_detail(format!("Désactivé · Musubi installerait le {} ({})", stack.label(), pk[0]));
            }
            match compute::last_result() {
                Some((true, t)) => st.with_detail(format!("{} · vérifié : {t}", capitalize(stack.label()))).with_health(Health::Good),
                Some((false, t)) => st.with_detail(format!("{} installé, mais {t}", capitalize(stack.label()))).with_health(Health::Warning),
                None => st.with_detail(format!("{} installé · pas encore vérifié", capitalize(stack.label()))),
            }
        })
        .apply(|cx, v| {
            let Some(stack) = opencl_stack(cx) else { bail!("Aucune carte graphique compatible détectée.") };
            if v.as_bool() == Some(true) { compute::install(cx, stack) } else { compute::remove(cx, stack) }
        });

    s.action("opencl_check", "Vérifier le calcul sur la carte", "Fait additionner 4 millions de nombres à la carte et contrôle le résultat", "Vérifier")
        .keywords(&["opencl", "test", "gpu"])
        .no_verify()
        .apply(|cx, _| {
            cx.progress("Calcul en cours sur la carte…");
            let (ok, text) = compute::verify();
            if ok { Ok(format!("OpenCL fonctionne : {text}.")) } else { bail!("OpenCL ne fonctionne pas : {text}.") }
        });

    s.list("rocm", "Prise en charge par ROCm (cartes AMD)", "Pas de carte AMD vue par ROCm")
        .advanced()
        .keywords(&["rocm", "hip", "llama", "pytorch", "ia", "hsa_override_gfx_version"])
        .probe(|_| {
            let rows = compute::amd_targets()
                .into_iter()
                .map(|v| {
                    let gfx = compute::gfx_name(v);
                    match compute::rocm_support(v) {
                        compute::Rocm::Official => Row::new(format!("Carte {gfx}")).subtitle("Prise en charge officiellement par AMD : ROCm, PyTorch et llama.cpp en HIP fonctionnent tels quels").value("Officielle").health(Health::Good),
                        compute::Rocm::Workaround(o) => Row::new(format!("Carte {gfx}"))
                            .subtitle(format!("Hors liste officielle d'AMD. Les programmes ROCm (llama.cpp en HIP, PyTorch) marchent en général lancés avec HSA_OVERRIDE_GFX_VERSION={o}. OpenCL n'en a pas besoin."))
                            .value("Avec une astuce")
                            .health(Health::Neutral),
                        compute::Rocm::Unsupported => Row::new(format!("Carte {gfx}")).subtitle("Non prise en charge par ROCm : utilisez OpenCL ou Vulkan").value("Non").health(Health::Neutral),
                    }
                })
                .collect();
            ItemState::default().with_rows(rows)
        });

    s.action("hip", "Bibliothèques ROCm (HIP)", "Pour Blender (rendu sur la carte AMD) et les programmes compilés avec HIP, depuis les dépôts officiels", "Installer")
        .advanced()
        .keywords(&["hip", "rocm", "blender", "rocminfo"])
        .probe(|_| {
            if compute::amd_targets().is_empty() {
                return ItemState::unavailable("Pas de carte AMD vue par ROCm.");
            }
            if cmd::exists("rocminfo") {
                ItemState::value(true).locked("Installées").with_detail("rocminfo, rocm-smi et l'exécution HIP sont présents").with_health(Health::Good)
            } else {
                ItemState::default().with_detail("Quelques centaines de Mo")
            }
        })
        .apply(|cx, _| {
            pkg::install(cx, &Packages::new(&["rocm-hip", "rocminfo", "rocm-smi"]).debian(&["libamdhip64-5", "rocminfo", "rocm-smi"]))?;
            Ok("Bibliothèques ROCm installées.".into())
        });

    s.list("ai", "Pour l'intelligence artificielle", "")
        .advanced()
        .keywords(&["llama.cpp", "ollama", "pytorch", "ia", "vulkan", "stable diffusion"])
        .probe(|_| {
            ItemState::default().with_rows(vec![
                Row::new("llama.cpp, Ollama").subtitle("Le moteur Vulkan passe par le pilote graphique déjà installé : aucune astuce, sur toutes les cartes récentes").value("Vulkan conseillé"),
                Row::new("PyTorch, Stable Diffusion").subtitle("Les images officielles d'AMD (rocm/pytorch) dans un conteneur podman : à jour, sans rien installer sur le système").value("Conteneur conseillé"),
            ])
        });
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

/* ───────────── D'où viennent les logiciels ───────────── */

fn sources_section(m: &mut Module, family: Family) {
    let mut s = m.section("sources", "D'où viennent les logiciels", "Vous savez toujours ce qui est installé et d'où. Les dépôts officiels de votre distribution passent toujours en premier.");
    s.list("origins", "Sources des logiciels", "").keywords(&["dépôt", "secure boot", "sources"]).probe(|cx| {
        let mut rows = vec![Row::new(format!("Dépôts officiels de {}", cx.sys.os.name)).subtitle("Utilisés en priorité").value("Actifs").health(Health::Good)];
        rows.push(if secure_boot() {
            Row::new("Secure Boot activé").subtitle("Un pilote compilé sur cet ordinateur doit être signé pour se charger").health(Health::Warning)
        } else {
            Row::new("Secure Boot désactivé").subtitle("Les pilotes compilés sur cet ordinateur se chargent sans signature").health(Health::Neutral)
        });
        ItemState::default().with_rows(rows)
    });

    let off = "Les logiciels déjà installés depuis cette source restent en place, mais ne recevront plus de mises à jour.";
    match family {
        Family::Debian => {
            s.toggle("repo_firmware", "Micrologiciels non libres de Debian", "Section non-free-firmware : Wi-Fi, Bluetooth, cartes graphiques. Fournie par Debian, activée d'office depuis Debian 12")
                .keywords(&["non-free-firmware", "micrologiciel", "dépôt"])
                .confirm_off(off)
                .probe(|_| ItemState::value(sources::debian_has("non-free-firmware")))
                .apply(|cx, v| {
                    if v.as_bool() == Some(true) {
                        sources::enable_debian(cx, &["non-free-firmware"])?;
                        Ok("Micrologiciels non libres activés.".into())
                    } else {
                        sources::disable_debian(cx, &["non-free-firmware"])?;
                        Ok("Micrologiciels non libres désactivés.".into())
                    }
                });
            s.toggle("repo_nonfree", "Logiciels non libres de Debian", "Sections contrib et non-free : pilote NVIDIA, pilote Wi-Fi Broadcom, polices Microsoft… Fournies par Debian, mais avec des licences non libres")
                .keywords(&["non-free", "contrib", "nvidia", "dépôt"])
                .confirm("Ces sections sont fournies et signées par Debian, mais contiennent des logiciels non libres. Les mises à jour de sécurité y sont moins suivies que dans le reste de Debian.")
                .confirm_off(off)
                .probe(|_| ItemState::value(sources::debian_has("non-free") && sources::debian_has("contrib")))
                .apply(|cx, v| {
                    if v.as_bool() == Some(true) {
                        sources::enable_debian(cx, &["contrib", "non-free"])?;
                        Ok("Logiciels non libres de Debian activés.".into())
                    } else {
                        sources::disable_debian(cx, &["contrib", "non-free"])?;
                        Ok("Logiciels non libres de Debian désactivés.".into())
                    }
                });
        }
        Family::Fedora => {
            s.toggle("repo_rpmfusion_free", "RPM Fusion libre", "Dépôt tiers reconnu : codecs vidéo complets, lecteurs multimédias, émulateurs. Libre, mais exclu de Fedora pour des questions de brevets")
                .keywords(&["rpm fusion", "rpmfusion", "codecs", "dépôt"])
                .confirm("RPM Fusion est un dépôt tiers reconnu par la communauté Fedora, mais il n'est pas géré par Fedora. Sa clé de signature est installée avec lui.")
                .confirm_off(off)
                .probe(|_| ItemState::value(sources::rpmfusion_enabled("free")))
                .apply(|cx, v| {
                    if v.as_bool() == Some(true) {
                        let ver = cx.sys.os.version_id.clone().unwrap_or_default();
                        sources::enable_rpmfusion_kind(cx, "free", &ver)?;
                        Ok("RPM Fusion libre activé.".into())
                    } else {
                        sources::disable_rpmfusion_kind(cx, "free")?;
                        Ok("RPM Fusion libre désactivé (le non libre aussi, qui en dépend).".into())
                    }
                });
            s.toggle("repo_rpmfusion_nonfree", "RPM Fusion non libre", "Dépôt tiers reconnu : pilote NVIDIA, pilote Wi-Fi Broadcom, Steam, Discord… Logiciels non libres")
                .keywords(&["rpm fusion", "rpmfusion", "nonfree", "nvidia", "dépôt"])
                .confirm("RPM Fusion est un dépôt tiers reconnu par la communauté Fedora, mais il n'est pas géré par Fedora, et cette partie contient des logiciels non libres. RPM Fusion libre sera activé aussi.")
                .confirm_off(off)
                .probe(|_| ItemState::value(sources::rpmfusion_enabled("nonfree")))
                .apply(|cx, v| {
                    if v.as_bool() == Some(true) {
                        let ver = cx.sys.os.version_id.clone().unwrap_or_default();
                        sources::enable_rpmfusion_kind(cx, "nonfree", &ver)?;
                        Ok("RPM Fusion non libre activé.".into())
                    } else {
                        sources::disable_rpmfusion_kind(cx, "nonfree")?;
                        Ok("RPM Fusion non libre désactivé.".into())
                    }
                });
        }
        _ => {}
    }

    s.list("other_repos", "Autres sources ajoutées", "Aucune autre source : seulement les dépôts officiels")
        .keywords(&["dépôt", "copr", "ppa", "sources"])
        .probe(|cx| {
            let list = match cx.family() {
                Family::Fedora => sources::other_fedora_repos(&sources::read_dir_texts("/etc/yum.repos.d", &[".repo"])),
                Family::Debian => {
                    let mut t = sources::read_dir_texts("/etc/apt/sources.list.d", &[".list", ".sources"]);
                    if let Some(l) = files::read(sources::LEGACY) {
                        t.push(("sources.list".into(), l));
                    }
                    sources::other_debian_repos(&t)
                }
                _ => Vec::new(),
            };
            let rows = list
                .into_iter()
                .map(|(name, file)| Row::new(name).subtitle(format!("Ajoutée à la main ou par un logiciel · {file}")).health(Health::Neutral))
                .collect();
            ItemState::default().with_rows(rows)
        });
}

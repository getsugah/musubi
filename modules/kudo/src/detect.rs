//! Détection des composants, de leur pilote et des micrologiciels manquants.

use musubi_sdk::prelude::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Graphics,
    Ethernet,
    Wifi,
    Audio,
    Bluetooth,
    Webcam,
    Fingerprint,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Graphics => "Carte graphique",
            Kind::Ethernet => "Réseau filaire",
            Kind::Wifi => "Wi-Fi",
            Kind::Audio => "Son",
            Kind::Bluetooth => "Bluetooth",
            Kind::Webcam => "Webcam",
            Kind::Fingerprint => "Lecteur d'empreintes",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Component {
    pub kind: Kind,
    pub vendor_id: String,
    pub vendor: String,
    pub name: String,
    pub driver: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Complete,
    Generic,
    ToFix,
    None,
}

/// « Navi 22 [Radeon RX 6700 XT] [73df] » → « Radeon RX 6700 XT » ; retire l'identifiant final.
pub fn clean_name(s: &str) -> String {
    let s = s.trim();
    let s = match s.rfind(" [") {
        Some(i) if s[i + 2..].trim_end_matches(']').chars().all(|c| c.is_ascii_hexdigit()) => &s[..i],
        _ => s,
    };
    // Entre crochets : nom commercial des cartes graphiques (« Navi 22 [Radeon RX 6700 XT] »),
    // nom de code ailleurs (« AX210 [Typhoon Peak] ») : on garde alors le texte principal.
    match (s.find('['), s.rfind(']')) {
        (Some(a), Some(b)) if b > a + 1 => {
            let inner = &s[a + 1..b];
            if ["Radeon", "GeForce", "Quadro", "RTX", "Arc", "Iris", "UHD"].iter().any(|w| inner.contains(w)) {
                inner.to_string()
            } else {
                s[..a].trim().to_string()
            }
        }
        _ => s.to_string(),
    }
}

/// « Advanced Micro Devices, Inc. [AMD/ATI] [1002] » → « AMD » ; « Realtek Semiconductor Co., Ltd. » → « Realtek ».
pub fn short_vendor(s: &str) -> String {
    let c = clean_name(s);
    if c != s.trim() && !c.contains(' ') {
        return c.split('/').next().unwrap_or(&c).to_string();
    }
    let first = c.split([' ', ',']).next().unwrap_or(&c);
    match first {
        "Advanced" => "AMD".into(),
        "NVIDIA" | "Nvidia" => "NVIDIA".into(),
        other => other.to_string(),
    }
}

fn id_of(s: &str) -> String {
    s.trim().rsplit_once(" [").map(|(_, id)| id.trim_end_matches(']').to_lowercase()).unwrap_or_default()
}

/// Analyse `lspci -vmm -nn -k` : composants utiles à l'utilisateur.
pub fn parse_lspci(text: &str) -> Vec<Component> {
    let mut out = Vec::new();
    for block in text.split("\n\n") {
        let get = |k: &str| block.lines().find_map(|l| l.strip_prefix(&format!("{k}:\t"))).map(str::to_string);
        let (Some(class), Some(vendor), Some(device)) = (get("Class"), get("Vendor"), get("Device")) else { continue };
        let code = id_of(&class);
        let kind = match code.as_str() {
            c if c.starts_with("03") => Kind::Graphics,
            "0200" => Kind::Ethernet,
            "0280" => Kind::Wifi,
            "0403" | "0401" => Kind::Audio,
            "0d11" => Kind::Bluetooth,
            _ => continue,
        };
        out.push(Component { kind, vendor_id: id_of(&vendor), vendor: short_vendor(&vendor), name: clean_name(&device), driver: get("Driver") });
    }
    out
}

pub fn pci() -> Vec<Component> {
    cmd::capture("lspci", &["-vmm", "-nn", "-k"]).map(|t| parse_lspci(&t)).unwrap_or_default()
}

/// Lecteurs d'empreintes connus (fabricants).
const FINGERPRINT_VENDORS: &[&str] = &["27c6", "06cb", "138a", "08ff", "1c7a", "10a5"];

fn read(p: &std::path::Path) -> String {
    std::fs::read_to_string(p).unwrap_or_default().trim().to_string()
}

/// Périphériques USB utiles : Bluetooth, webcams, lecteurs d'empreintes (un par appareil).
pub fn usb() -> Vec<Component> {
    let mut out: Vec<Component> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let Ok(rd) = std::fs::read_dir("/sys/bus/usb/devices") else { return out };
    let mut ifaces: Vec<std::path::PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().contains(':'))).collect();
    ifaces.sort();
    for i in ifaces {
        let dev = i.parent().map(|p| p.to_path_buf()).unwrap_or_default();
        let dev = std::fs::canonicalize(i.join("..")).unwrap_or(dev);
        let class = read(&i.join("bInterfaceClass"));
        let sub = read(&i.join("bInterfaceSubClass"));
        let vendor_id = read(&dev.join("idVendor"));
        let kind = if class == "e0" && sub == "01" {
            Kind::Bluetooth
        } else if class == "0e" {
            Kind::Webcam
        } else if FINGERPRINT_VENDORS.contains(&vendor_id.as_str()) && class != "03" {
            Kind::Fingerprint
        } else {
            continue;
        };
        if !seen.insert(dev.clone()) {
            continue;
        }
        let driver = std::fs::read_link(i.join("driver")).ok().and_then(|l| l.file_name().map(|n| n.to_string_lossy().into_owned()));
        let product = read(&dev.join("product"));
        let maker = read(&dev.join("manufacturer"));
        let name = if product.is_empty() { format!("{vendor_id}:{}", read(&dev.join("idProduct"))) } else { product };
        out.push(Component { kind, vendor_id, vendor: maker.split_whitespace().next().unwrap_or("").to_string(), name, driver });
    }
    out
}

/// Micrologiciels que le noyau n'a pas trouvés : (pilote, chemin). Les essais suivis
/// d'un chargement réussi par le même pilote sont ignorés (plusieurs versions essayées).
pub fn parse_missing_firmware(log: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for l in log.lines() {
        let path = if let Some(r) = l.split("Direct firmware load for ").nth(1) {
            r.split_whitespace().next()
        } else if let Some(r) = l.split("firmware: failed to load ").nth(1) {
            r.split_whitespace().next()
        } else if let Some(r) = l.split("Unable to load firmware ").nth(1) {
            r.split_whitespace().next()
        } else {
            None
        };
        let Some(path) = path else { continue };
        if path.contains("regulatory.db") {
            continue;
        }
        let driver = l.split_whitespace().next().unwrap_or("").trim_end_matches(':').to_string();
        if !out.iter().any(|(_, p)| p == path) {
            out.push((driver, path.to_string()));
        }
    }
    // Une erreur n'est vraie que si le même pilote n'a pas réussi ensuite (nouvel essai,
    // autre version du micrologiciel) : les puces Intel échouent souvent au premier essai
    const OK: [&str; 5] = ["loaded firmware", "loaded fw", "firmware version", "firmware loaded", "device booted"];
    out.retain(|(drv, _)| {
        let d = drv.to_lowercase();
        !log.lines().any(|l| {
            let l = l.to_lowercase();
            l.starts_with(&d) && OK.iter().any(|ok| l.contains(ok))
        })
    });
    out
}

pub fn missing_firmware() -> Vec<(String, String)> {
    cmd::capture("journalctl", &["-k", "-b", "-o", "cat", "--no-pager"]).map(|t| parse_missing_firmware(&t)).unwrap_or_default()
}

/// Paquet qui fournit un micrologiciel, selon la distribution.
pub fn firmware_package(family: Family, path: &str) -> &'static str {
    let table: &[(&str, &str, &str)] = &[
        ("rtl_bt/", "firmware-realtek", "realtek-firmware"),
        ("rtl_nic/", "firmware-realtek", "realtek-firmware"),
        ("rtlwifi/", "firmware-realtek", "realtek-firmware"),
        ("rtw88/", "firmware-realtek", "realtek-firmware"),
        ("rtw89/", "firmware-realtek", "realtek-firmware"),
        ("iwlwifi", "firmware-iwlwifi", "iwlwifi-mvm-firmware"),
        ("amdgpu/", "firmware-amd-graphics", "amd-gpu-firmware"),
        ("radeon/", "firmware-amd-graphics", "amd-gpu-firmware"),
        ("i915/", "firmware-intel-graphics", "intel-gpu-firmware"),
        ("xe/", "firmware-intel-graphics", "intel-gpu-firmware"),
        ("intel/sof", "firmware-sof-signed", "alsa-sof-firmware"),
        ("brcm/", "firmware-brcm80211", "brcmfmac-firmware"),
        ("ath", "firmware-atheros", "atheros-firmware"),
        ("qca/", "firmware-atheros", "atheros-firmware"),
        ("mediatek/", "firmware-mediatek", "mt7xxx-firmware"),
        ("nvidia/", "firmware-nvidia-graphics", "nvidia-gpu-firmware"),
    ];
    let fedora = family == Family::Fedora;
    table
        .iter()
        .find(|(p, _, _)| path.starts_with(p))
        .map(|(_, deb, rpm)| if fedora { *rpm } else { *deb })
        .unwrap_or(if fedora { "linux-firmware" } else { "firmware-misc-nonfree" })
}

/// Verdict d'un composant et son explication.
pub fn verdict(c: &Component, missing: &[(String, String)]) -> (Verdict, String) {
    let Some(drv) = c.driver.as_deref() else {
        let why = match c.kind {
            Kind::Fingerprint => "Aucun pilote chargé : ce modèle reste inutilisé",
            Kind::Graphics if c.vendor_id == "10de" => "Aucun pilote : installez le pilote NVIDIA (voir Propositions)",
            _ => "Aucun pilote chargé : le composant ne fonctionne pas",
        };
        return (Verdict::None, why.into());
    };
    if let Some((_, fw)) = missing.iter().find(|(d, _)| d == drv || (c.kind == Kind::Bluetooth && (d == "bluetooth" || d.starts_with("hci")))) {
        return (Verdict::ToFix, format!("Pilote {drv} · micrologiciel manquant ({fw}) : le composant ne démarre pas"));
    }
    match (c.kind, drv) {
        (Kind::Graphics, "nouveau") => (Verdict::Generic, "Pilote libre nouveau : fonctionne, mais lent pour les jeux (voir Propositions)".into()),
        (Kind::Graphics, "nvidia") => (Verdict::Complete, "Pilote du constructeur (NVIDIA)".into()),
        (Kind::Graphics, "amdgpu") => (Verdict::Complete, "Pilote amdgpu (libre, développé par AMD)".into()),
        (Kind::Graphics, "i915") | (Kind::Graphics, "xe") => (Verdict::Complete, format!("Pilote {drv} (libre, développé par Intel)")),
        (Kind::Graphics, "simpledrm") | (Kind::Graphics, "vesafb") | (Kind::Graphics, "efifb") => {
            (Verdict::Generic, "Affichage de secours : pas d'accélération graphique".into())
        }
        (Kind::Wifi, "b43") | (Kind::Wifi, "bcma") => (Verdict::Generic, format!("Pilote {drv} : Wi-Fi Broadcom limité (voir Propositions)")),
        (Kind::Webcam, "uvcvideo") => (Verdict::Generic, "Pilote uvcvideo (standard des webcams)".into()),
        _ => (Verdict::Complete, format!("Pilote {drv} du noyau")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LSPCI: &str = "Slot:\t00:00.0\nClass:\tHost bridge [0600]\nVendor:\tAdvanced Micro Devices, Inc. [AMD] [1022]\nDevice:\tStarship/Matisse Root Complex [1480]\n\nSlot:\t05:00.0\nClass:\tEthernet controller [0200]\nVendor:\tRealtek Semiconductor Co., Ltd. [10ec]\nDevice:\tRTL8125 2.5GbE Controller [8125]\nDriver:\tr8169\n\nSlot:\t0b:00.0\nClass:\tVGA compatible controller [0300]\nVendor:\tAdvanced Micro Devices, Inc. [AMD/ATI] [1002]\nDevice:\tNavi 22 [Radeon RX 6700/6700 XT/6750 XT / 6800M/6850M XT] [73df]\nDriver:\tamdgpu\n\nSlot:\t01:00.0\nClass:\tVGA compatible controller [0300]\nVendor:\tNVIDIA Corporation [10de]\nDevice:\tAD104 [GeForce RTX 4070] [2786]\nDriver:\tnouveau\n\nSlot:\t03:00.0\nClass:\tNetwork controller [0280]\nVendor:\tIntel Corporation [8086]\nDevice:\tWi-Fi 6E(802.11ax) AX210/AX1675* 2x2 [Typhoon Peak] [2725]\nDriver:\tiwlwifi\n";

    #[test]
    fn reads_components() {
        let c = parse_lspci(LSPCI);
        assert_eq!(c.len(), 4, "le pont système est ignoré");
        assert_eq!((c[0].kind, c[0].vendor.as_str(), c[0].name.as_str()), (Kind::Ethernet, "Realtek", "RTL8125 2.5GbE Controller"));
        assert_eq!((c[1].vendor.as_str(), c[1].name.as_str()), ("AMD", "Radeon RX 6700/6700 XT/6750 XT / 6800M/6850M XT"));
        assert_eq!(c[2].vendor_id, "10de");
        assert_eq!(c[3].name, "Wi-Fi 6E(802.11ax) AX210/AX1675* 2x2");
        assert_eq!(clean_name("AD104 [GeForce RTX 4070] [2786]"), "GeForce RTX 4070");
        assert_eq!(verdict(&c[1], &[]).0, Verdict::Complete);
        assert_eq!(verdict(&c[2], &[]).0, Verdict::Generic, "nouveau : générique");
    }

    #[test]
    fn missing_firmware_ignores_retries_that_succeed() {
        let log = "iwlwifi 0000:03:00.0: Direct firmware load for iwlwifi-ty-a0-gf-a0-89.ucode failed with error -2\niwlwifi 0000:03:00.0: loaded firmware version 86.fb5c9aeb.0\nbluetooth hci0: Direct firmware load for rtl_bt/rtl8761bu_fw.bin failed with error -2\ncfg80211: failed to load regulatory.db\n";
        let m = parse_missing_firmware(log);
        assert_eq!(m, vec![("bluetooth".into(), "rtl_bt/rtl8761bu_fw.bin".into())]);
        assert_eq!(firmware_package(Family::Debian, &m[0].1), "firmware-realtek");
        assert_eq!(firmware_package(Family::Fedora, &m[0].1), "realtek-firmware");
        assert_eq!(firmware_package(Family::Fedora, "weird/x.bin"), "linux-firmware");
        let retry = "bluetooth hci0: Direct firmware load for intel/ibt-0041-0041.sfi failed with error -2\nBluetooth hci0: Firmware loaded in 2825722 usecs\n";
        assert!(parse_missing_firmware(retry).is_empty(), "réussi au second essai : pas une vraie erreur");
                let bt = Component { kind: Kind::Bluetooth, vendor_id: "0bda".into(), vendor: "Realtek".into(), name: "Bluetooth Radio".into(), driver: Some("btusb".into()) };
        assert_eq!(verdict(&bt, &m).0, Verdict::ToFix);
    }
}

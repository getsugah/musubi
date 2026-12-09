//! Détection de la distribution, du matériel et de l'environnement.
//!
//! Lecture seule de fichiers (`/etc/os-release`, `/proc`, `/sys`) : aucune
//! commande n'est lancée. La racine est injectable pour les tests.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Famille de distribution : détermine les noms de paquets et de services.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Family {
    Debian,
    Fedora,
    Suse,
    Arch,
    Other,
}

impl Family {
    pub fn label(self) -> &'static str {
        match self {
            Family::Debian => "Debian",
            Family::Fedora => "Fedora",
            Family::Suse => "openSUSE",
            Family::Arch => "Arch",
            Family::Other => "autre",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PackageManager {
    Apt,
    Dnf,
    Zypper,
    Pacman,
    RpmOstree,
    Unknown,
}

impl PackageManager {
    pub fn label(self) -> &'static str {
        match self {
            PackageManager::Apt => "APT",
            PackageManager::Dnf => "DNF",
            PackageManager::Zypper => "Zypper",
            PackageManager::Pacman => "pacman",
            PackageManager::RpmOstree => "rpm-ostree",
            PackageManager::Unknown => "inconnu",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct OsRelease {
    pub id: String,
    pub id_like: Vec<String>,
    pub name: String,
    pub pretty_name: String,
    pub version_id: Option<String>,
    pub version_codename: Option<String>,
    pub logo: Option<String>,
}

impl OsRelease {
    pub fn parse(text: &str) -> Self {
        let mut o = OsRelease::default();
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            let v = unquote(v.trim());
            match k.trim() {
                "ID" => o.id = v.to_lowercase(),
                "ID_LIKE" => o.id_like = v.split_whitespace().map(|s| s.to_lowercase()).collect(),
                "NAME" => o.name = v,
                "PRETTY_NAME" => o.pretty_name = v,
                "VERSION_ID" => o.version_id = Some(v),
                "VERSION_CODENAME" => o.version_codename = Some(v).filter(|s| !s.is_empty()),
                "LOGO" => o.logo = Some(v),
                _ => {}
            }
        }
        if o.pretty_name.is_empty() {
            o.pretty_name = if o.name.is_empty() { "Linux".into() } else { o.name.clone() };
        }
        o
    }

    pub fn family(&self) -> Family {
        let ids = std::iter::once(self.id.as_str()).chain(self.id_like.iter().map(String::as_str));
        for id in ids {
            match id {
                "debian" | "ubuntu" | "linuxmint" | "pop" | "raspbian" => return Family::Debian,
                "fedora" | "rhel" | "centos" | "rocky" | "almalinux" => return Family::Fedora,
                "suse" | "opensuse" | "opensuse-tumbleweed" | "opensuse-leap" | "sles" => return Family::Suse,
                "arch" | "manjaro" | "endeavouros" | "cachyos" => return Family::Arch,
                _ => {}
            }
        }
        Family::Other
    }
}

fn unquote(v: &str) -> String {
    let v = v.strip_prefix('"').and_then(|s| s.strip_suffix('"')).unwrap_or(v);
    let v = v.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')).unwrap_or(v);
    v.replace("\\\"", "\"")
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Gpu {
    pub vendor: String,
    pub name: String,
    pub driver: Option<String>,
    pub pci_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Disk {
    pub name: String,
    pub model: Option<String>,
    pub size_bytes: u64,
    /// `nvme`, `ssd`, `hdd`
    pub kind: String,
    pub removable: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SystemInfo {
    pub os: OsRelease,
    pub family: Option<Family>,
    pub package_manager: Option<PackageManager>,
    pub immutable: bool,
    pub flatpak: bool,
    pub systemd: bool,
    pub hostname: String,
    pub kernel: String,
    pub vendor: Option<String>,
    pub product: Option<String>,
    /// `desktop`, `laptop`, `server`, `vm`, `container`, `other`
    pub form_factor: String,
    pub virtualization: Option<String>,
    pub uefi: bool,
    pub cpu: String,
    pub cpu_threads: usize,
    pub memory_bytes: u64,
    pub memory_available_bytes: u64,
    pub gpus: Vec<Gpu>,
    pub disks: Vec<Disk>,
    pub battery: bool,
    pub uptime_seconds: u64,
    /// Sessions graphiques installées (noms lisibles).
    pub desktop_sessions: Vec<String>,
    /// Bureau courant (`XDG_CURRENT_DESKTOP`), renseigné côté utilisateur.
    pub current_desktop: Option<String>,
    /// Type de session (`wayland`, `x11`), renseigné côté utilisateur.
    pub session_type: Option<String>,
}

fn read(root: &Path, rel: &str) -> Option<String> {
    std::fs::read_to_string(root.join(rel.trim_start_matches('/'))).ok().map(|s| s.trim().to_string())
}

fn exists(root: &Path, rel: &str) -> bool {
    root.join(rel.trim_start_matches('/')).exists()
}

impl SystemInfo {
    /// Détection sur le système courant.
    pub fn detect() -> Self {
        let mut info = Self::detect_from(Path::new("/"));
        info.detect_session();
        info
    }

    /// Ajoute les informations de la session graphique (variables d'environnement).
    pub fn detect_session(&mut self) {
        self.current_desktop = std::env::var("XDG_CURRENT_DESKTOP").ok().filter(|s| !s.is_empty());
        self.session_type = std::env::var("XDG_SESSION_TYPE").ok().filter(|s| !s.is_empty());
    }

    pub fn detect_from(root: &Path) -> Self {
        let os = read(root, "etc/os-release")
            .or_else(|| read(root, "usr/lib/os-release"))
            .map(|t| OsRelease::parse(&t))
            .unwrap_or_default();
        let family = os.family();
        let immutable = exists(root, "run/ostree-booted");
        let package_manager = detect_package_manager(root, immutable);

        let (cpu, cpu_threads) = read(root, "proc/cpuinfo").map(|t| parse_cpuinfo(&t)).unwrap_or_default();
        let (memory_bytes, memory_available_bytes) =
            read(root, "proc/meminfo").map(|t| parse_meminfo(&t)).unwrap_or_default();
        let virtualization = detect_virtualization(root);
        let chassis = read(root, "sys/class/dmi/id/chassis_type").and_then(|s| s.parse::<u32>().ok());
        let form_factor = match (&virtualization, chassis) {
            (Some(v), _) if v == "container" => "container",
            (Some(_), _) => "vm",
            (None, Some(8 | 9 | 10 | 14 | 30 | 31 | 32)) => "laptop",
            (None, Some(17 | 23 | 28 | 29)) => "server",
            (None, Some(3..=7 | 13 | 15 | 16 | 24 | 35 | 36)) => "desktop",
            _ => "other",
        }
        .to_string();

        SystemInfo {
            family: Some(family),
            package_manager: Some(package_manager),
            immutable,
            flatpak: exists(root, "usr/bin/flatpak"),
            systemd: exists(root, "run/systemd/system"),
            hostname: read(root, "proc/sys/kernel/hostname")
                .or_else(|| read(root, "etc/hostname"))
                .unwrap_or_else(|| "linux".into()),
            kernel: read(root, "proc/sys/kernel/osrelease").unwrap_or_default(),
            vendor: read(root, "sys/class/dmi/id/sys_vendor").filter(|s| !is_placeholder(s)),
            product: read(root, "sys/class/dmi/id/product_name").filter(|s| !is_placeholder(s)),
            form_factor,
            virtualization,
            uefi: exists(root, "sys/firmware/efi"),
            cpu,
            cpu_threads,
            memory_bytes,
            memory_available_bytes,
            gpus: detect_gpus(root),
            disks: detect_disks(root),
            battery: detect_battery(root),
            uptime_seconds: read(root, "proc/uptime")
                .and_then(|s| s.split_whitespace().next().and_then(|v| v.parse::<f64>().ok()))
                .map(|f| f as u64)
                .unwrap_or(0),
            desktop_sessions: detect_sessions(root),
            current_desktop: None,
            session_type: None,
            os,
        }
    }

    pub fn family(&self) -> Family {
        self.family.unwrap_or(Family::Other)
    }

    pub fn package_manager(&self) -> PackageManager {
        self.package_manager.unwrap_or(PackageManager::Unknown)
    }

    /// Description courte de la machine (« Ordinateur de bureau », « Machine virtuelle »…).
    pub fn form_factor_label(&self) -> &'static str {
        match self.form_factor.as_str() {
            "desktop" => "Ordinateur de bureau",
            "laptop" => "Ordinateur portable",
            "server" => "Serveur",
            "vm" => "Machine virtuelle",
            "container" => "Conteneur",
            _ => "Ordinateur",
        }
    }
}

fn is_placeholder(s: &str) -> bool {
    let l = s.to_lowercase();
    s.is_empty() || l.contains("to be filled") || l.contains("default string") || l == "system product name" || l == "o.e.m."
}

fn detect_package_manager(root: &Path, immutable: bool) -> PackageManager {
    if immutable && exists(root, "usr/bin/rpm-ostree") {
        return PackageManager::RpmOstree;
    }
    if exists(root, "usr/bin/apt-get") {
        PackageManager::Apt
    } else if exists(root, "usr/bin/dnf") || exists(root, "usr/bin/dnf5") {
        PackageManager::Dnf
    } else if exists(root, "usr/bin/zypper") {
        PackageManager::Zypper
    } else if exists(root, "usr/bin/pacman") {
        PackageManager::Pacman
    } else {
        PackageManager::Unknown
    }
}

fn parse_cpuinfo(text: &str) -> (String, usize) {
    let mut model = String::new();
    let mut threads = 0;
    for line in text.lines() {
        let Some((k, v)) = line.split_once(':') else { continue };
        match k.trim() {
            "processor" => threads += 1,
            "model name" | "Model" | "cpu model" if model.is_empty() => model = v.trim().to_string(),
            _ => {}
        }
    }
    let model = model.split_whitespace().collect::<Vec<_>>().join(" ");
    (model, threads)
}

fn parse_meminfo(text: &str) -> (u64, u64) {
    let field = |name: &str| {
        text.lines()
            .find(|l| l.starts_with(name))
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|v| v.parse::<u64>().ok())
            .map(|kb| kb * 1024)
            .unwrap_or(0)
    };
    (field("MemTotal:"), field("MemAvailable:"))
}

fn detect_virtualization(root: &Path) -> Option<String> {
    if exists(root, "run/.containerenv") || exists(root, ".dockerenv") || exists(root, "run/systemd/container") {
        return Some("container".into());
    }
    let vendor = read(root, "sys/class/dmi/id/sys_vendor").unwrap_or_default().to_lowercase();
    let product = read(root, "sys/class/dmi/id/product_name").unwrap_or_default().to_lowercase();
    for (needle, name) in [
        ("qemu", "QEMU/KVM"),
        ("kvm", "QEMU/KVM"),
        ("vmware", "VMware"),
        ("virtualbox", "VirtualBox"),
        ("innotek", "VirtualBox"),
        ("microsoft corporation", "Hyper-V"),
        ("xen", "Xen"),
        ("parallels", "Parallels"),
    ] {
        if (vendor.contains(needle) || product.contains(needle))
            && !(needle == "microsoft corporation" && !product.contains("virtual"))
        {
            return Some(name.into());
        }
    }
    None
}

fn detect_battery(root: &Path) -> bool {
    let Ok(rd) = std::fs::read_dir(root.join("sys/class/power_supply")) else { return false };
    rd.filter_map(|e| e.ok())
        .any(|e| std::fs::read_to_string(e.path().join("type")).map(|t| t.trim() == "Battery").unwrap_or(false))
}

fn detect_sessions(root: &Path) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for dir in ["usr/share/wayland-sessions", "usr/share/xsessions"] {
        let Ok(rd) = std::fs::read_dir(root.join(dir)) else { continue };
        let mut paths: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|e| e.path())).collect();
        paths.sort();
        for p in paths {
            let Ok(t) = std::fs::read_to_string(&p) else { continue };
            if let Some(name) = t.lines().find_map(|l| l.strip_prefix("Name=")) {
                let name = name.trim().to_string();
                if !out.contains(&name) {
                    out.push(name);
                }
            }
        }
    }
    out
}

fn vendor_name(id: &str) -> &'static str {
    match id {
        "0x1002" => "AMD",
        "0x10de" => "NVIDIA",
        "0x8086" => "Intel",
        "0x1af4" => "Virtio",
        "0x15ad" => "VMware",
        "0x1234" => "QEMU",
        "0x80ee" => "VirtualBox",
        _ => "Inconnu",
    }
}

fn detect_gpus(root: &Path) -> Vec<Gpu> {
    let mut gpus = Vec::new();
    let Ok(rd) = std::fs::read_dir(root.join("sys/class/drm")) else { return gpus };
    let mut cards: Vec<PathBuf> = rd
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("card") && n[4..].chars().all(|c| c.is_ascii_digit()))
        })
        .collect();
    cards.sort();
    let pci_ids = ["usr/share/misc/pci.ids", "usr/share/hwdata/pci.ids", "usr/share/pci.ids"]
        .iter()
        .find_map(|p| std::fs::read_to_string(root.join(p)).ok());
    for card in cards {
        let dev = card.join("device");
        let (Ok(vendor), Ok(device)) =
            (std::fs::read_to_string(dev.join("vendor")), std::fs::read_to_string(dev.join("device")))
        else {
            continue;
        };
        let (vendor, device) = (vendor.trim().to_string(), device.trim().to_string());
        let pci_id = format!("{}:{}", vendor.trim_start_matches("0x"), device.trim_start_matches("0x"));
        if gpus.iter().any(|g: &Gpu| g.pci_id == pci_id) {
            continue;
        }
        let driver = std::fs::read_link(dev.join("driver"))
            .ok()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()));
        let name = pci_ids
            .as_deref()
            .and_then(|db| pci_lookup(db, &vendor[2.min(vendor.len())..], &device[2.min(device.len())..]))
            .unwrap_or_else(|| format!("Carte graphique {pci_id}"));
        gpus.push(Gpu { vendor: vendor_name(&vendor).into(), name, driver, pci_id });
    }
    gpus
}

/// Cherche le nom d'un périphérique dans la base `pci.ids`.
pub fn pci_lookup(db: &str, vendor: &str, device: &str) -> Option<String> {
    let vendor = vendor.to_lowercase();
    let device = device.to_lowercase();
    let mut in_vendor = false;
    for line in db.lines() {
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        if !line.starts_with('\t') {
            if in_vendor {
                return None;
            }
            in_vendor = line.get(..4).is_some_and(|v| v.eq_ignore_ascii_case(&vendor));
            continue;
        }
        if in_vendor && !line.starts_with("\t\t") {
            let l = &line[1..];
            if l.get(..4).is_some_and(|d| d.eq_ignore_ascii_case(&device)) {
                let name = l[4..].trim();
                // « Navi 21 [Radeon RX 6800/6800 XT / 6900 XT] » → partie commerciale si présente
                if let (Some(a), Some(b)) = (name.find('['), name.rfind(']'))
                    && a < b {
                        return Some(name[a + 1..b].trim().to_string());
                    }
                return Some(name.to_string());
            }
        }
    }
    None
}

fn detect_disks(root: &Path) -> Vec<Disk> {
    let mut disks = Vec::new();
    let Ok(rd) = std::fs::read_dir(root.join("sys/block")) else { return disks };
    let mut names: Vec<String> = rd.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    for name in names {
        if ["loop", "ram", "zram", "dm-", "md", "sr", "fd", "nbd"].iter().any(|p| name.starts_with(p)) {
            continue;
        }
        let base = format!("sys/block/{name}");
        let size_bytes = read(root, &format!("{base}/size")).and_then(|s| s.parse::<u64>().ok()).unwrap_or(0) * 512;
        if size_bytes == 0 {
            continue;
        }
        let rotational = read(root, &format!("{base}/queue/rotational")).as_deref() == Some("1");
        let kind = if name.starts_with("nvme") {
            "nvme"
        } else if rotational {
            "hdd"
        } else {
            "ssd"
        };
        disks.push(Disk {
            model: read(root, &format!("{base}/device/model")).filter(|s| !s.is_empty()),
            removable: read(root, &format!("{base}/removable")).as_deref() == Some("1"),
            size_bytes,
            kind: kind.into(),
            name,
        });
    }
    disks
}

/// Taille lisible en unités binaires françaises (« 31,2 Gio »).
pub fn human_bytes(b: u64) -> String {
    const UNITS: [&str; 6] = ["o", "Kio", "Mio", "Gio", "Tio", "Pio"];
    let mut v = b as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 || v >= 100.0 {
        format!("{:.0} {}", v, UNITS[u])
    } else {
        format!("{:.1} {}", v, UNITS[u]).replace('.', ",")
    }
}

/// Durée lisible (« 3 j 4 h », « 12 min »).
pub fn human_duration(secs: u64) -> String {
    let d = secs / 86400;
    let h = (secs % 86400) / 3600;
    let m = (secs % 3600) / 60;
    match (d, h) {
        (0, 0) => format!("{m} min"),
        (0, _) => format!("{h} h {m:02} min"),
        _ => format!("{d} j {h} h"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, rel: &str, text: &str) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    #[test]
    fn families() {
        let deb = OsRelease::parse("ID=debian\nPRETTY_NAME=\"Debian GNU/Linux 13 (trixie)\"\nVERSION_ID=\"13\"");
        assert_eq!(deb.family(), Family::Debian);
        assert_eq!(deb.pretty_name, "Debian GNU/Linux 13 (trixie)");
        assert_eq!(OsRelease::parse("ID=linuxmint\nID_LIKE=\"ubuntu debian\"").family(), Family::Debian);
        assert_eq!(OsRelease::parse("ID=fedora\nVERSION_ID=44").family(), Family::Fedora);
        assert_eq!(OsRelease::parse("ID=bazzite\nID_LIKE=\"fedora\"").family(), Family::Fedora);
        assert_eq!(OsRelease::parse("ID=\"opensuse-tumbleweed\"\nID_LIKE=\"opensuse suse\"").family(), Family::Suse);
        assert_eq!(OsRelease::parse("ID=cachyos\nID_LIKE=arch").family(), Family::Arch);
        assert_eq!(OsRelease::parse("ID=nixos").family(), Family::Other);
    }

    #[test]
    fn detect_from_fake_root() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        write(r, "etc/os-release", "ID=fedora\nNAME=Fedora Linux\nVERSION_ID=44\n");
        write(r, "usr/bin/dnf5", "");
        write(r, "proc/cpuinfo", "processor\t: 0\nmodel name\t: AMD  Ryzen 7 5800X\nprocessor\t: 1\nmodel name\t: AMD  Ryzen 7 5800X\n");
        write(r, "proc/meminfo", "MemTotal:       32768000 kB\nMemFree: 1 kB\nMemAvailable:   16384000 kB\n");
        write(r, "proc/sys/kernel/hostname", "salon\n");
        write(r, "sys/class/dmi/id/chassis_type", "3\n");
        write(r, "sys/block/nvme0n1/size", "1953525168\n");
        write(r, "sys/block/nvme0n1/queue/rotational", "0\n");
        write(r, "sys/block/loop0/size", "100\n");
        write(r, "sys/block/sda/size", "100\n");
        write(r, "sys/block/sda/queue/rotational", "1\n");
        write(r, "sys/class/drm/card0/device/vendor", "0x1002\n");
        write(r, "sys/class/drm/card0/device/device", "0x73bf\n");
        write(r, "sys/class/drm/card0-DP-1/status", "connected\n");
        write(r, "usr/share/hwdata/pci.ids", "1000  LSI\n\t0001  X\n1002  Advanced Micro Devices, Inc. [AMD/ATI]\n\t73bf  Navi 21 [Radeon RX 6800/6800 XT / 6900 XT]\n\t\t1002 0e3a  sub\n10de  NVIDIA\n");
        write(r, "usr/share/wayland-sessions/plasma.desktop", "[Desktop Entry]\nName=Plasma (Wayland)\n");
        write(r, "sys/class/power_supply/BAT0/type", "Battery\n");

        let i = SystemInfo::detect_from(r);
        assert_eq!(i.family(), Family::Fedora);
        assert_eq!(i.package_manager(), PackageManager::Dnf);
        assert_eq!(i.cpu, "AMD Ryzen 7 5800X");
        assert_eq!(i.cpu_threads, 2);
        assert_eq!(i.memory_bytes, 32768000 * 1024);
        assert_eq!(i.hostname, "salon");
        assert_eq!(i.form_factor, "desktop");
        assert_eq!(i.disks.iter().map(|d| (d.name.as_str(), d.kind.as_str())).collect::<Vec<_>>(), [("nvme0n1", "nvme"), ("sda", "hdd")]);
        assert_eq!(i.gpus.len(), 1);
        assert_eq!(i.gpus[0].name, "Radeon RX 6800/6800 XT / 6900 XT");
        assert_eq!(i.gpus[0].vendor, "AMD");
        assert_eq!(i.desktop_sessions, ["Plasma (Wayland)"]);
        assert!(i.battery);
    }

    #[test]
    fn virtual_machines_and_containers() {
        let d = tempfile::tempdir().unwrap();
        write(d.path(), "sys/class/dmi/id/sys_vendor", "QEMU\n");
        assert_eq!(SystemInfo::detect_from(d.path()).form_factor, "vm");
        write(d.path(), "run/.containerenv", "");
        assert_eq!(SystemInfo::detect_from(d.path()).virtualization.as_deref(), Some("container"));
    }

    #[test]
    fn human_units() {
        assert_eq!(human_bytes(512), "512 o");
        assert_eq!(human_bytes(32 * 1024 * 1024 * 1024), "32,0 Gio");
        assert_eq!(human_bytes(1000 * 1024 * 1024 * 1024), "1000 Gio");
        assert_eq!(human_duration(3 * 86400 + 4 * 3600), "3 j 4 h");
        assert_eq!(human_duration(125), "2 min");
    }
}

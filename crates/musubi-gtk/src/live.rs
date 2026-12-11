//! Mesures locales et légères pour la vue d'ensemble : processeur, mémoire,
//! température, réseau et disques. Lecture directe de /proc et /sys, sans
//! lancer de module ni passer par le moteur.

use std::collections::VecDeque;

/// Compteurs du processeur (ligne « cpu » de /proc/stat) : (inactif, total).
pub fn parse_cpu(stat: &str) -> Option<(u64, u64)> {
    let line = stat.lines().find(|l| l.starts_with("cpu "))?;
    let v: Vec<u64> = line.split_whitespace().skip(1).filter_map(|x| x.parse().ok()).collect();
    if v.len() < 4 {
        return None;
    }
    let idle = v[3] + v.get(4).copied().unwrap_or(0);
    Some((idle, v.iter().sum()))
}

/// Mémoire : (totale, disponible) en octets.
pub fn parse_mem(meminfo: &str) -> Option<(u64, u64)> {
    let get = |k: &str| {
        meminfo
            .lines()
            .find(|l| l.starts_with(k))
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|v| v.parse::<u64>().ok())
            .map(|kb| kb * 1024)
    };
    Some((get("MemTotal:")?, get("MemAvailable:")?))
}

/// Interface et passerelle de la route par défaut (/proc/net/route).
pub fn parse_default_route(route: &str) -> Option<(String, String)> {
    for l in route.lines().skip(1) {
        let f: Vec<&str> = l.split_whitespace().collect();
        if f.len() > 2 && f[1] == "00000000" {
            let gw = u32::from_str_radix(f[2], 16).ok()?.to_le_bytes();
            return Some((f[0].to_string(), format!("{}.{}.{}.{}", gw[0], gw[1], gw[2], gw[3])));
        }
    }
    None
}

/// Systèmes de fichiers qui ne sont pas des disques.
const PSEUDO: &[&str] = &["tmpfs", "devtmpfs", "efivarfs", "overlay", "squashfs", "proc", "sysfs", "ramfs", "fuse.portal", "vfat"];

#[derive(Debug, Clone, PartialEq)]
pub struct Mount {
    pub target: String,
    pub size: u64,
    pub avail: u64,
    pub removable: bool,
}

/// `df -B1 --output=fstype,size,avail,target` : disques montés utiles à l'utilisateur.
pub fn parse_df(text: &str) -> Vec<Mount> {
    let mut out: Vec<Mount> = Vec::new();
    for l in text.lines().skip(1) {
        let f: Vec<&str> = l.split_whitespace().collect();
        if f.len() < 4 || PSEUDO.contains(&f[0]) {
            continue;
        }
        let target = f[3..].join(" ");
        let removable = ["/media/", "/run/media/", "/mnt/"].iter().any(|p| target.starts_with(p));
        let useful = target == "/" || target == "/home" || removable;
        let (Ok(size), Ok(avail)) = (f[1].parse::<u64>(), f[2].parse::<u64>()) else { continue };
        if useful && size > 0 && !out.iter().any(|m| m.target == target) {
            out.push(Mount { target, size, avail, removable });
        }
    }
    out
}

/// Nom lisible d'un point de montage.
pub fn mount_label(m: &Mount) -> String {
    match m.target.as_str() {
        "/" => "Disque système".into(),
        "/home" => "Dossiers personnels".into(),
        t => t.rsplit('/').next().unwrap_or(t).to_string(),
    }
}

fn read(p: &str) -> String {
    std::fs::read_to_string(p).unwrap_or_default()
}

/// Température du processeur en °C (capteurs hwmon connus, sinon zone thermique).
pub fn cpu_temp() -> Option<f64> {
    let dirs: Vec<std::path::PathBuf> = std::fs::read_dir("/sys/class/hwmon").ok()?.flatten().map(|e| e.path()).collect();
    for wanted in ["k10temp", "zenpower", "coretemp", "cpu_thermal", "acpitz"] {
        for p in &dirs {
            let name = std::fs::read_to_string(p.join("name")).unwrap_or_default();
            if name.trim() == wanted
                && let Some(t) = std::fs::read_to_string(p.join("temp1_input")).ok().and_then(|s| s.trim().parse::<f64>().ok())
            {
                return Some(t / 1000.0);
            }
        }
    }
    read("/sys/class/thermal/thermal_zone0/temp").trim().parse::<f64>().ok().map(|t| t / 1000.0)
}

/// Échantillonneur : garde les mesures précédentes pour calculer des débits.
#[derive(Default)]
pub struct Sampler {
    cpu: Option<(u64, u64)>,
    net: Option<(u64, u64)>,
    pub iface: Option<String>,
    /// Historique du débit reçu et envoyé (octets/s).
    pub down: VecDeque<f64>,
    pub up: VecDeque<f64>,
}

#[derive(Debug, Clone, Default)]
pub struct Sample {
    pub cpu: Option<f64>,
    pub mem: Option<(u64, u64)>,
    pub temp: Option<f64>,
    pub down: f64,
    pub up: f64,
}

pub const HISTORY: usize = 60;

impl Sampler {
    /// Une mesure ; `secs` : temps écoulé depuis la précédente.
    pub fn sample(&mut self, secs: f64) -> Sample {
        let mut s = Sample::default();
        if let Some((idle, total)) = parse_cpu(&read("/proc/stat")) {
            if let Some((pi, pt)) = self.cpu
                && total > pt {
                    s.cpu = Some(100.0 * (1.0 - (idle - pi.min(idle)) as f64 / (total - pt) as f64));
                }
            self.cpu = Some((idle, total));
        }
        s.mem = parse_mem(&read("/proc/meminfo"));
        s.temp = cpu_temp();
        if self.iface.is_none() {
            self.iface = parse_default_route(&read("/proc/net/route")).map(|(i, _)| i);
        }
        if let Some(i) = &self.iface {
            let rx = read(&format!("/sys/class/net/{i}/statistics/rx_bytes")).trim().parse::<u64>().ok();
            let tx = read(&format!("/sys/class/net/{i}/statistics/tx_bytes")).trim().parse::<u64>().ok();
            if let (Some(rx), Some(tx)) = (rx, tx) {
                if let Some((prx, ptx)) = self.net
                    && secs > 0.0 {
                        s.down = rx.saturating_sub(prx) as f64 / secs;
                        s.up = tx.saturating_sub(ptx) as f64 / secs;
                    }
                self.net = Some((rx, tx));
            }
        }
        for (q, v) in [(&mut self.down, s.down), (&mut self.up, s.up)] {
            // Historique vide au démarrage : la courbe part de zéro sur toute la largeur
            while q.len() < HISTORY - 1 {
                q.push_back(0.0);
            }
            q.push_back(v);
            while q.len() > HISTORY {
                q.pop_front();
            }
        }
        s
    }
}

/// Informations fixes sur la connexion : interface, type, vitesse, IPv4, passerelle.
#[derive(Debug, Clone, Default)]
pub struct NetInfo {
    pub iface: String,
    pub wifi: bool,
    pub speed_mbps: Option<u64>,
    pub ipv4: Option<String>,
    pub gateway: Option<String>,
}

pub fn net_info() -> Option<NetInfo> {
    let (iface, gw) = parse_default_route(&read("/proc/net/route"))?;
    let wifi = std::path::Path::new(&format!("/sys/class/net/{iface}/wireless")).exists();
    let speed_mbps = read(&format!("/sys/class/net/{iface}/speed")).trim().parse::<i64>().ok().filter(|v| *v > 0).map(|v| v as u64);
    let ipv4 = std::process::Command::new("ip")
        .args(["-4", "-o", "addr", "show", "dev", &iface])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|t| t.split_whitespace().skip_while(|w| *w != "inet").nth(1).map(|a| a.split('/').next().unwrap_or(a).to_string()));
    Some(NetInfo { iface, wifi, speed_mbps, ipv4, gateway: Some(gw) })
}

pub fn mounts() -> Vec<Mount> {
    std::process::Command::new("df")
        .args(["-B1", "--output=fstype,size,avail,target"])
        .env("LC_ALL", "C")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|t| parse_df(&t))
        .unwrap_or_default()
}

/// Débit lisible : « 24,6 Mo/s », « 830 Ko/s ».
pub fn human_rate(bps: f64) -> String {
    if bps >= 1e6 {
        format!("{:.1} Mo/s", bps / 1e6).replace('.', ",")
    } else if bps >= 1e3 {
        format!("{:.0} Ko/s", bps / 1e3)
    } else {
        format!("{bps:.0} o/s")
    }
}

/// Activité du processeur en mots.
pub fn cpu_word(p: f64) -> &'static str {
    if p < 30.0 {
        "Calme"
    } else if p < 75.0 {
        "Occupé"
    } else {
        "Très occupé"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_proc_files() {
        assert_eq!(parse_cpu("cpu  100 0 50 800 50 0 0 0 0 0\ncpu0 1 2 3 4\n"), Some((850, 1000)));
        assert_eq!(parse_mem("MemTotal:       32768000 kB\nMemFree: 1 kB\nMemAvailable:   16384000 kB\n"), Some((32768000 * 1024, 16384000 * 1024)));
        let route = "Iface\tDestination\tGateway\tFlags\nenp3s0\t0001A8C0\t00000000\t0001\nenp3s0\t00000000\t0101A8C0\t0003\n";
        assert_eq!(parse_default_route(route), Some(("enp3s0".into(), "192.168.1.1".into())));
    }

    #[test]
    fn parses_df_keeps_useful_mounts() {
        let df = "Type Size Avail Mounted on\next4 1000000000000 620000000000 /\ntmpfs 100 100 /run\nvfat 500 400 /boot/efi\next4 1000000000000 412000000000 /media/marie/Backup\nexfat 32000000000 9000000000 /run/media/marie/PHOTOS 2\next4 50 10 /var/lib/docker\n";
        let m = parse_df(df);
        assert_eq!(m.len(), 3);
        assert_eq!(mount_label(&m[0]), "Disque système");
        assert!(m[1].removable);
        assert_eq!(mount_label(&m[2]), "PHOTOS 2");
    }

    #[test]
    fn words() {
        assert_eq!(human_rate(24_600_000.0), "24,6 Mo/s");
        assert_eq!(human_rate(830_000.0), "830 Ko/s");
        assert_eq!(cpu_word(12.0), "Calme");
        assert_eq!(cpu_word(90.0), "Très occupé");
    }
}

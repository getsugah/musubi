//! Disques et partitions (lsblk), lignes de /etc/fstab ajoutées par Musubi.

use musubi_sdk::prelude::*;
use std::path::Path;

/// Partitions système : jamais proposées au montage.
const SYSTEM_MOUNTS: &[&str] = &["/", "/boot", "/boot/efi", "/efi", "/home", "/var", "/usr", "/opt", "/srv", "/tmp", "[SWAP]"];
/// Types de partition GPT jamais proposés : EFI, Microsoft réservée, récupération Windows.
const SYSTEM_PARTTYPES: &[&str] = &[
    "c12a7328-f81f-11d2-ba4b-00a0c93ec93b",
    "e3c9e316-0b5c-4db8-817d-f92df00215ae",
    "de94bba4-06d1-4d40-a16a-bfd50179d6ac",
];
/// Systèmes de fichiers montables au démarrage.
const DATA_FS: &[&str] = &["ext4", "ext3", "btrfs", "xfs", "f2fs", "ntfs", "ntfs3", "exfat", "vfat"];

pub const MARK: &str = "# Musubi (Kura)";

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Part {
    pub name: String,
    pub fstype: String,
    pub label: Option<String>,
    pub uuid: Option<String>,
    pub mountpoints: Vec<String>,
    pub avail: Option<u64>,
    pub size: u64,
    pub parttype: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Disk {
    pub name: String,
    pub model: String,
    pub size: u64,
    pub rotational: bool,
    pub transport: String,
    pub removable: bool,
    pub parts: Vec<Part>,
}

impl Disk {
    pub fn kind(&self) -> &'static str {
        if self.transport == "nvme" {
            "SSD NVMe"
        } else if self.transport == "usb" {
            "Disque USB"
        } else if self.rotational {
            "Disque dur"
        } else {
            "SSD SATA"
        }
    }
    pub fn holds_system(&self) -> bool {
        self.parts.iter().any(|p| p.mountpoints.iter().any(|m| m == "/"))
    }
    /// Disque d'un autre système : il a sa propre partition EFI et ne porte pas le système courant.
    pub fn other_os(&self) -> bool {
        !self.holds_system() && self.parts.iter().any(|p| p.parttype.as_deref() == Some(SYSTEM_PARTTYPES[0]))
    }
    pub fn free(&self) -> Option<u64> {
        let v: Vec<u64> = self.parts.iter().filter(|p| !p.mountpoints.is_empty()).filter_map(|p| p.avail).collect();
        (!v.is_empty()).then(|| v.iter().sum())
    }
}

fn s(v: &Value, k: &str) -> Option<String> {
    v[k].as_str().map(str::to_string).filter(|x| !x.is_empty())
}

fn parse_part(v: &Value) -> Part {
    Part {
        name: s(v, "name").unwrap_or_default(),
        fstype: s(v, "fstype").unwrap_or_default(),
        label: s(v, "label"),
        uuid: s(v, "uuid"),
        mountpoints: v["mountpoints"].as_array().map(|a| a.iter().filter_map(|m| m.as_str().map(str::to_string)).collect()).unwrap_or_default(),
        avail: v["fsavail"].as_u64(),
        size: v["size"].as_u64().unwrap_or(0),
        parttype: s(v, "parttype").map(|t| t.to_lowercase()),
    }
}

/// `lsblk -J -b -o NAME,TYPE,SIZE,MODEL,ROTA,TRAN,RM,FSTYPE,LABEL,UUID,MOUNTPOINTS,FSAVAIL,PARTTYPE`
pub fn parse_lsblk(json: &str) -> Vec<Disk> {
    let Ok(d) = serde_json::from_str::<Value>(json) else { return vec![] };
    let mut out = Vec::new();
    for b in d["blockdevices"].as_array().into_iter().flatten() {
        let name = s(b, "name").unwrap_or_default();
        if b["type"].as_str() != Some("disk") || name.starts_with("zram") || name.starts_with("loop") || b["size"].as_u64().unwrap_or(0) == 0 {
            continue;
        }
        let mut parts: Vec<Part> = b["children"].as_array().into_iter().flatten().map(parse_part).collect();
        // Système de fichiers sur le disque entier (sans table de partitions)
        if parts.is_empty() && s(b, "fstype").is_some() {
            parts.push(parse_part(b));
        }
        out.push(Disk {
            name,
            model: s(b, "model").unwrap_or_else(|| "Disque".into()).trim().to_string(),
            size: b["size"].as_u64().unwrap_or(0),
            rotational: b["rota"].as_bool().unwrap_or(false),
            transport: s(b, "tran").unwrap_or_default(),
            removable: b["rm"].as_bool().unwrap_or(false),
            parts,
        });
    }
    out
}

pub fn disks() -> Vec<Disk> {
    static CACHE: std::sync::OnceLock<Vec<Disk>> = std::sync::OnceLock::new();
    CACHE
        .get_or_init(|| {
            cmd::capture("lsblk", &["-J", "-b", "-o", "NAME,TYPE,SIZE,MODEL,ROTA,TRAN,RM,FSTYPE,LABEL,UUID,MOUNTPOINTS,FSAVAIL,PARTTYPE"])
                .map(|j| parse_lsblk(&j))
                .unwrap_or_default()
        })
        .clone()
}

/// Taille « commerciale » : 1 To, 512 Go.
pub fn size_label(b: u64) -> String {
    let tb = b as f64 / 1e12;
    if tb >= 0.95 {
        let v = format!("{:.1}", tb);
        format!("{} To", v.trim_end_matches(".0").replace('.', ","))
    } else {
        format!("{:.0} Go", b as f64 / 1e9)
    }
}

/// Partition proposable au montage au démarrage ? (raison sinon)
pub fn mountable(disk: &Disk, p: &Part) -> Result<(), &'static str> {
    if !DATA_FS.contains(&p.fstype.as_str()) || p.uuid.is_none() {
        return Err("Type de partition non pris en charge");
    }
    if p.mountpoints.iter().any(|m| SYSTEM_MOUNTS.contains(&m.as_str())) {
        return Err("Partition du système");
    }
    if p.parttype.as_deref().is_some_and(|t| SYSTEM_PARTTYPES.contains(&t)) {
        return Err("Partition de démarrage ou de récupération");
    }
    if p.size < 1 << 30 {
        return Err("Trop petite pour des données");
    }
    let label = p.label.clone().unwrap_or_default().to_lowercase();
    if label.contains("boot") {
        return Err("Partition de démarrage");
    }
    if p.fstype.starts_with("ntfs") && (label.contains("windows") || label == "os" || label.contains("system") || label.contains("recovery")) {
        return Err("Partition système de Windows : Musubi n'y touche pas");
    }
    if disk.removable || disk.transport == "usb" {
        return Err("Disque amovible : le bureau le monte quand on le branche");
    }
    Ok(())
}

/// Ligne fstab gérée par Musubi pour cet UUID ; `Some(false)` : ligne écrite à la main.
pub fn fstab_entry(fstab: &str, uuid: &str) -> Option<(bool, String)> {
    let mut prev = "";
    for l in fstab.lines() {
        let t = l.trim();
        let mut f = t.split_whitespace();
        if !t.starts_with('#') && f.next().is_some_and(|src| src.eq_ignore_ascii_case(&format!("UUID={uuid}"))) {
            let mp = f.next().unwrap_or("").to_string();
            return Some((prev.trim().starts_with(MARK), mp));
        }
        prev = l;
    }
    None
}

/// Retire la ligne Musubi (et son commentaire) d'un fstab.
pub fn fstab_remove(fstab: &str, uuid: &str) -> String {
    let lines: Vec<&str> = fstab.lines().collect();
    let mut out: Vec<&str> = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        let is_entry = l.split_whitespace().next().is_some_and(|src| src.eq_ignore_ascii_case(&format!("UUID={uuid}")));
        let next_is_entry = lines.get(i + 1).is_some_and(|n| n.split_whitespace().next().is_some_and(|src| src.eq_ignore_ascii_case(&format!("UUID={uuid}"))));
        if is_entry || (l.trim().starts_with(MARK) && next_is_entry) {
            continue;
        }
        out.push(l);
    }
    let mut s = out.join("\n");
    s.push('\n');
    s
}

/// Nom de dossier de montage sûr : /mnt/<étiquette>.
pub fn mount_dir(p: &Part) -> String {
    let base: String = p
        .label
        .clone()
        .unwrap_or_default()
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect::<String>()
        .trim_matches('_')
        .to_string();
    let base = if base.is_empty() { format!("disque-{}", p.uuid.as_deref().unwrap_or("x").chars().take(8).collect::<String>()) } else { base };
    let mut dir = format!("/mnt/{base}");
    let mut n = 2;
    while Path::new(&dir).exists() && std::fs::read_dir(&dir).map(|mut d| d.next().is_some()).unwrap_or(true) {
        dir = format!("/mnt/{base}-{n}");
        n += 1;
    }
    dir
}

/// Type et options de montage selon le système de fichiers.
pub fn fstab_line(p: &Part, dir: &str, uid: u32, gid: u32, ntfs3: bool) -> String {
    let common = "nofail,x-systemd.device-timeout=10s,x-gvfs-show";
    let (fs, opts, pass) = match p.fstype.as_str() {
        "ntfs" | "ntfs3" => (if ntfs3 { "ntfs3" } else { "ntfs-3g" }, format!("uid={uid},gid={gid},umask=022,{common}"), 0),
        "exfat" | "vfat" => (p.fstype.as_str(), format!("uid={uid},gid={gid},umask=022,{common}"), 0),
        "ext4" | "ext3" => (p.fstype.as_str(), format!("defaults,{common}"), 2),
        other => (other, format!("defaults,{common}"), 0),
    };
    let title = p.label.clone().unwrap_or_else(|| "disque de données".into());
    format!("{MARK} : {title}\nUUID={}  {dir}  {fs}  {opts}  0  {pass}\n", p.uuid.as_deref().unwrap_or_default())
}

/// Bibliothèque Steam sur une partition montée ?
pub fn has_steam_library(p: &Part) -> bool {
    p.mountpoints.iter().any(|m| {
        ["SteamLibrary/steamapps", "steamapps", "Steam/steamapps", "Jeux/SteamLibrary/steamapps"].iter().any(|s| Path::new(m).join(s).is_dir())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const LSBLK: &str = r#"{"blockdevices":[
      {"name":"zram0","type":"disk","size":8392540160,"fstype":"swap","mountpoints":["[SWAP]"]},
      {"name":"nvme0n1","type":"disk","size":1000204886016,"model":"Samsung SSD 970 EVO Plus 1TB","rota":false,"tran":"nvme","rm":false,"children":[
        {"name":"nvme0n1p1","type":"part","size":536870912,"fstype":"vfat","uuid":"AAAA-BBBB","mountpoints":["/boot/efi"],"parttype":"c12a7328-f81f-11d2-ba4b-00a0c93ec93b"},
        {"name":"nvme0n1p2","type":"part","size":900000000000,"fstype":"ext4","uuid":"1111","mountpoints":["/"],"fsavail":359000000000}]},
      {"name":"nvme1n1","type":"disk","size":1000204886016,"model":"Lexar SSD EQ790 1TB","rota":false,"tran":"nvme","rm":false,"children":[
        {"name":"nvme1n1p1","type":"part","size":629145600,"fstype":"vfat","uuid":"CCCC","mountpoints":[null],"parttype":"c12a7328-f81f-11d2-ba4b-00a0c93ec93b"},
        {"name":"nvme1n1p3","type":"part","size":990000000000,"fstype":"btrfs","label":"bazzite","uuid":"2222","mountpoints":[null]}]},
      {"name":"sda","type":"disk","size":2000398934016,"model":"WDC WD20EZBX","rota":true,"tran":"sata","rm":false,"children":[
        {"name":"sda1","type":"part","size":2000000000000,"fstype":"ntfs","label":"Données","uuid":"3333","mountpoints":[null]},
        {"name":"sda2","type":"part","size":500000000,"fstype":"ntfs","label":"Recovery","uuid":"4444","mountpoints":[null],"parttype":"de94bba4-06d1-4d40-a16a-bfd50179d6ac"}]}]}"#;

    #[test]
    fn reads_disks_and_protects_system() {
        let d = parse_lsblk(LSBLK);
        assert_eq!(d.len(), 3, "zram ignoré");
        assert_eq!(d[0].kind(), "SSD NVMe");
        assert!(d[0].holds_system() && !d[0].other_os());
        assert!(d[1].other_os(), "disque Bazzite : autre système");
        assert_eq!(d[2].kind(), "Disque dur");
        assert_eq!(size_label(d[2].size), "2 To");
        assert_eq!(size_label(512_110_190_592), "512 Go");
        assert!(mountable(&d[0], &d[0].parts[1]).is_err(), "racine du système");
        assert!(mountable(&d[0], &d[0].parts[0]).is_err(), "partition EFI");
        assert!(mountable(&d[2], &d[2].parts[0]).is_ok(), "données NTFS");
        assert!(mountable(&d[2], &d[2].parts[1]).is_err(), "récupération Windows");
        let xboot = Part { fstype: "ext4".into(), label: Some("bazzite_xboot".into()), uuid: Some("5".into()), size: 1 << 31, ..Default::default() };
        assert!(mountable(&d[1], &xboot).is_err(), "partition de démarrage d'un autre système");
    }

    #[test]
    fn fstab_lines_added_and_removed() {
        let p = Part { fstype: "ntfs".into(), label: Some("Données".into()), uuid: Some("3333".into()), size: 1 << 40, ..Default::default() };
        let line = fstab_line(&p, "/mnt/Données", 1000, 1000, true);
        assert!(line.contains("UUID=3333  /mnt/Données  ntfs3  uid=1000,gid=1000,umask=022,nofail"));
        let base = "# /etc/fstab\nUUID=1111 / ext4 defaults 0 1\n";
        let with = format!("{base}{line}");
        assert_eq!(fstab_entry(&with, "3333"), Some((true, "/mnt/Données".into())));
        assert_eq!(fstab_entry(&with, "1111"), Some((false, "/".into())), "ligne écrite à la main");
        assert_eq!(fstab_remove(&with, "3333"), base);
        assert_eq!(fstab_entry(base, "3333"), None);
    }
}

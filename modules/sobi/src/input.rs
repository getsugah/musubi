//! Manettes, volants et joysticks : détection, batterie, pilote, test des
//! boutons et des axes, test des vibrations.
//!
//! Lecture seule de `/proc/bus/input/devices` et de sysfs ; le test lit
//! `/dev/input/eventN`, accessible à l'utilisateur de la session (règle udev
//! « uaccess » des manettes).

use musubi_sdk::prelude::*;
use std::collections::BTreeMap;
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Gamepad,
    Wheel,
    Joystick,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Device {
    pub name: String,
    pub bus: u16,
    pub vendor: u16,
    pub product: u16,
    /// Chemin sysfs (`/devices/…/input/inputN`).
    pub sysfs: String,
    /// `event5`
    pub event: Option<String>,
    pub joystick: bool,
    /// Annonce des boutons de manette ou de joystick (bitmap « B: KEY= »).
    pub game_buttons: bool,
}

impl Device {
    pub fn kind(&self) -> Kind {
        let n = self.name.to_lowercase();
        // Le nom d'abord : Thrustmaster range ses HOTAS (T.Flight) parmi les numéros de ses volants
        if saitek_x52(self.vendor, self.product)
            || ["joystick", "hotas", "throttle", "flight", "t.16000", "x52", "x56", "stick", "rudder"].iter().any(|w| n.contains(w))
        {
            Kind::Joystick
        } else if wheel_vendor(self.vendor, self.product)
            || ["wheel", "racing", "g29", "g920", "g923", "t300", "t248", "t150", "tmx", "fanatec", "moza", "simagic"].iter().any(|w| n.contains(w))
        {
            Kind::Wheel
        } else {
            Kind::Gamepad
        }
    }
    pub fn bluetooth(&self) -> bool {
        self.bus == 0x0005
    }
    pub fn event_path(&self) -> Option<String> {
        self.event.as_ref().map(|e| format!("/dev/input/{e}"))
    }
}

/// Saitek / Logitech X52 et X52 Pro.
fn saitek_x52(vendor: u16, product: u16) -> bool {
    vendor == 0x06a3 && matches!(product, 0x0255 | 0x075c | 0x0762)
}

/// Vraies manettes Xbox One / Series en Bluetooth (celles que gère xpadneo).
/// Les manettes compatibles (EasySMX, PowerA…) qui se disent « Xbox 360 » n'en font pas partie.
fn genuine_xbox_bluetooth(d: &Device) -> bool {
    d.vendor == 0x045e && d.bluetooth() && matches!(d.product, 0x02e0 | 0x02fd | 0x0b05 | 0x0b13 | 0x0b20 | 0x0b22)
}

/// Volants dont le constructeur fabrique surtout des volants.
fn wheel_vendor(vendor: u16, product: u16) -> bool {
    match vendor {
        0x0eb7 | 0x346e => true,                     // Fanatec, Moza
        0x044f => (0xb600..=0xb6ff).contains(&product), // Thrustmaster (volants)
        0x046d => logitech_wheel(product).is_some(),
        _ => false,
    }
}

/// Volants Logitech : nom et prise en charge par le noyau.
fn logitech_wheel(product: u16) -> Option<(&'static str, bool)> {
    Some(match product {
        0xc294 => ("Driving Force / Formula EX", true),
        0xc298 => ("Driving Force Pro", true),
        0xc299 => ("G25", true),
        0xc29a => ("Driving Force GT", true),
        0xc29b => ("G27", true),
        0xc24f => ("G29", true),
        0xc262 => ("G920", true),
        0xc266 | 0xc267 | 0xc26d | 0xc26e => ("G923", false),
        0xc272 => ("G PRO", false),
        _ => return None,
    })
}

/// Analyse `/proc/bus/input/devices`.
pub fn parse_devices(text: &str) -> Vec<Device> {
    let mut out = Vec::new();
    for block in text.split("\n\n") {
        let mut d = Device::default();
        for line in block.lines() {
            if let Some(rest) = line.strip_prefix("I: ") {
                for f in rest.split_whitespace() {
                    let Some((k, v)) = f.split_once('=') else { continue };
                    let v = u16::from_str_radix(v, 16).unwrap_or(0);
                    match k {
                        "Bus" => d.bus = v,
                        "Vendor" => d.vendor = v,
                        "Product" => d.product = v,
                        _ => {}
                    }
                }
            } else if let Some(n) = line.strip_prefix("N: Name=") {
                d.name = n.trim().trim_matches('"').to_string();
            } else if let Some(s) = line.strip_prefix("S: Sysfs=") {
                d.sysfs = s.trim().to_string();
            } else if let Some(k) = line.strip_prefix("B: KEY=") {
                d.game_buttons = has_game_buttons(k);
            } else if let Some(h) = line.strip_prefix("H: Handlers=") {
                for w in h.split_whitespace() {
                    if w.starts_with("event") {
                        d.event = Some(w.to_string());
                    } else if w.starts_with("js") {
                        d.joystick = true;
                    }
                }
            }
        }
        // Manettes : nœud « js » ; les pavés tactiles et capteurs de mouvement des manettes n'en ont pas
        if d.joystick && d.game_buttons && !d.name.is_empty() {
            out.push(d);
        }
    }
    out
}

/// Bitmap des touches (mots hexadécimaux de 64 bits, le plus fort en premier) :
/// boutons de joystick (0x120-0x12f), de manette (0x130-0x13e) ou supplémentaires (0x2c0-0x2e7).
pub fn has_game_buttons(bitmap: &str) -> bool {
    let words: Vec<u64> = bitmap.split_whitespace().rev().map(|w| u64::from_str_radix(w, 16).unwrap_or(0)).collect();
    let bit = |n: usize| words.get(n / 64).is_some_and(|w| w >> (n % 64) & 1 == 1);
    (0x120..=0x13e).chain(0x2c0..=0x2e7).any(bit)
}

pub fn devices() -> Vec<Device> {
    parse_devices(&files::read("/proc/bus/input/devices").unwrap_or_default())
}

/// Nom du pilote du noyau (`xpad`, `xpadneo`, `playstation`, `logitech`…).
pub fn driver(d: &Device) -> Option<String> {
    let link = std::fs::read_link(format!("/sys{}/device/driver", d.sysfs)).ok()?;
    Some(link.file_name()?.to_string_lossy().trim_start_matches("hid-").to_string())
}

/// Batterie : entrée `power_supply` rattachée au même appareil HID.
pub fn battery(d: &Device) -> Option<String> {
    let dev = std::fs::canonicalize(format!("/sys{}/device", d.sysfs)).ok()?;
    for e in std::fs::read_dir("/sys/class/power_supply").ok()?.flatten() {
        let Ok(parent) = std::fs::canonicalize(e.path().join("device")) else { continue };
        if parent == dev || dev.starts_with(&parent) || parent.starts_with(&dev) {
            let p = e.path();
            if let Some(c) = files::read(p.join("capacity")).and_then(|s| s.trim().parse::<u8>().ok()) {
                let charging = files::read(p.join("status")).is_some_and(|s| s.trim() == "Charging");
                return Some(format!("{c} %{}", if charging { " (en charge)" } else { "" }));
            }
            if let Some(level) = files::read(p.join("capacity_level")) {
                return Some(
                    match level.trim() {
                        "Full" => "pleine",
                        "High" => "bonne",
                        "Normal" => "moyenne",
                        "Low" => "faible",
                        "Critical" => "très faible",
                        _ => continue,
                    }
                    .into(),
                );
            }
        }
    }
    None
}

/// L'appareil accepte-t-il le retour de force / les vibrations ?
pub fn has_ff(d: &Device) -> bool {
    files::read(format!("/sys{}/capabilities/ff", d.sysfs)).is_some_and(|s| s.split_whitespace().any(|w| w != "0"))
}

/// Adaptateur sans fil Xbox branché (nécessite le pilote xone).
pub fn xbox_adapter_present() -> bool {
    let Ok(rd) = std::fs::read_dir("/sys/bus/usb/devices") else { return false };
    rd.flatten().any(|e| {
        let p = e.path();
        files::read(p.join("idVendor")).is_some_and(|v| v.trim() == "045e")
            && files::read(p.join("idProduct")).is_some_and(|v| matches!(v.trim(), "02e6" | "02fe" | "02f9" | "091e"))
    })
}

/// Conseil sur le pilote : (message, santé).
pub fn advice(d: &Device, drv: Option<&str>, kernel: (u32, u32)) -> (String, Health) {
    match d.kind() {
        Kind::Wheel => match d.vendor {
            0x046d => match logitech_wheel(d.product) {
                Some((_, true)) => ("Pris en charge par le noyau : retour de force et angle réglable".into(), Health::Good),
                Some((_, false)) => (
                    "Retour de force incomplet avec le pilote du noyau ; le pilote new-lg4ff le complète".into(),
                    Health::Warning,
                ),
                None => ("Volant Logitech reconnu".into(), Health::Neutral),
            },
            0x044f => ("Retour de force : pilote hid-tmff2 nécessaire (T300, T248, TX, TS-XW…)".into(), Health::Warning),
            0x0eb7 => ("Retour de force : pilote hid-fanatecff nécessaire".into(), Health::Warning),
            _ if kernel < (6, 15) => (
                "Retour de force standard : un noyau 6.15 ou plus récent le gère bien mieux".into(),
                Health::Warning,
            ),
            _ => ("Retour de force standard pris en charge par le noyau".into(), Health::Good),
        },
        Kind::Joystick if saitek_x52(d.vendor, d.product) => (
            "Reconnu ; l'écran et les voyants du X52 se règlent avec l'outil libx52".into(),
            Health::Good,
        ),
        Kind::Joystick => ("Reconnu ; les jeux et Steam règlent les axes".into(), Health::Good),
        Kind::Gamepad => {
            if genuine_xbox_bluetooth(d) && drv != Some("xpadneo") {
                (
                    "Manette Xbox en Bluetooth : le pilote xpadneo ajoute les vibrations et la batterie".into(),
                    Health::Warning,
                )
            } else {
                ("Reconnue et prête".into(), Health::Good)
            }
        }
    }
}

pub fn kernel_version() -> (u32, u32) {
    let r = files::read("/proc/sys/kernel/osrelease").unwrap_or_default();
    let mut it = r.trim().split(['.', '-']).map(|p| p.parse::<u32>().unwrap_or(0));
    (it.next().unwrap_or(0), it.next().unwrap_or(0))
}

fn kind_label(k: Kind) -> &'static str {
    match k {
        Kind::Gamepad => "Manette",
        Kind::Wheel => "Volant",
        Kind::Joystick => "Joystick",
    }
}

fn row_action(item: &str, label: &str, path: &str) -> RowAction {
    RowAction { item: item.into(), label: label.into(), value: json!(path), destructive: false, input: None }
}

pub fn device_row(d: &Device, kernel: (u32, u32)) -> Row {
    let drv = driver(d);
    let (msg, health) = advice(d, drv.as_deref(), kernel);
    let link = if d.bluetooth() { "Bluetooth" } else if d.bus == 0x0003 { "USB" } else { "connectée" };
    let mut sub = format!("{} · {link} · {msg}", kind_label(d.kind()));
    if let Some(drv) = &drv {
        sub.push_str(&format!(" · pilote {drv}"));
    }
    let mut row = Row::new(d.name.clone()).subtitle(sub).health(health);
    if let Some(b) = battery(d) {
        row = row.value(format!("Batterie {b}"));
    }
    if let Some(p) = d.event_path() {
        row = row.action(row_action("test", "Tester", &p));
        if has_ff(d) {
            row = row.more_action(row_action("rumble", if d.kind() == Kind::Wheel { "Tester le retour de force" } else { "Vibrer" }, &p));
        }
    }
    row
}

pub fn valid_event_path(v: &Value) -> Result<String> {
    let p = v.as_str().unwrap_or_default();
    let ok = p.strip_prefix("/dev/input/event").is_some_and(|n| !n.is_empty() && n.len() < 5 && n.chars().all(|c| c.is_ascii_digit()));
    if !ok {
        bail!("Appareil invalide.");
    }
    Ok(p.to_string())
}

// ---- Lecture des événements (struct input_event, x86_64 / aarch64 : 24 octets)

const EV_KEY: u16 = 0x01;
const EV_ABS: u16 = 0x03;
const EV_FF: u16 = 0x15;
const EVENT_SIZE: usize = 24;

fn decode(buf: &[u8]) -> (u16, u16, i32) {
    let t = u16::from_ne_bytes([buf[16], buf[17]]);
    let c = u16::from_ne_bytes([buf[18], buf[19]]);
    let v = i32::from_ne_bytes([buf[20], buf[21], buf[22], buf[23]]);
    (t, c, v)
}

fn encode(t: u16, c: u16, v: i32) -> [u8; EVENT_SIZE] {
    let mut b = [0u8; EVENT_SIZE];
    b[16..18].copy_from_slice(&t.to_ne_bytes());
    b[18..20].copy_from_slice(&c.to_ne_bytes());
    b[20..24].copy_from_slice(&v.to_ne_bytes());
    b
}

pub fn button_name(code: u16) -> String {
    match code {
        0x130 => "Bouton du bas (A / ✕)".into(),
        0x131 => "Bouton de droite (B / ○)".into(),
        0x133 => "Bouton du haut (Y / △)".into(),
        0x134 => "Bouton de gauche (X / □)".into(),
        0x136 => "Gâchette haute gauche (LB / L1)".into(),
        0x137 => "Gâchette haute droite (RB / R1)".into(),
        0x138 => "Gâchette gauche (LT / L2)".into(),
        0x139 => "Gâchette droite (RT / R2)".into(),
        0x13a => "Bouton Affichage / Select".into(),
        0x13b => "Bouton Menu / Start".into(),
        0x13c => "Bouton central".into(),
        0x13d => "Clic du stick gauche".into(),
        0x13e => "Clic du stick droit".into(),
        0x220 => "Croix : haut".into(),
        0x221 => "Croix : bas".into(),
        0x222 => "Croix : gauche".into(),
        0x223 => "Croix : droite".into(),
        0x120..=0x12f => format!("Bouton {}", code - 0x120 + 1),
        0x2c0..=0x2e7 => format!("Bouton {}", code - 0x2c0 + 17),
        _ => format!("Bouton 0x{code:x}"),
    }
}

pub fn axis_name(code: u16) -> String {
    match code {
        0x00 => "Axe X (stick gauche, volant)".into(),
        0x01 => "Axe Y (stick gauche)".into(),
        0x02 => "Axe Z (gâchette gauche, pédale)".into(),
        0x03 => "Axe RX (stick droit)".into(),
        0x04 => "Axe RY (stick droit)".into(),
        0x05 => "Axe RZ (gâchette droite, pédale)".into(),
        0x06 => "Manette des gaz".into(),
        0x07 => "Palonnier".into(),
        0x08 => "Volant".into(),
        0x09 => "Accélérateur".into(),
        0x0a => "Frein".into(),
        0x10 => "Croix : horizontal".into(),
        0x11 => "Croix : vertical".into(),
        _ => format!("Axe 0x{code:x}"),
    }
}

/// Lit les événements pendant `secs` secondes : boutons appuyés, amplitude de chaque axe.
pub fn test_input(cx: &mut Ctx, path: &str, secs: u64) -> Result<String> {
    let mut f = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .map_err(|e| anyhow!("Impossible de lire l'appareil : {e}. Débranchez-le puis rebranchez-le."))?;
    cx.progress(format!("Appuyez sur tous les boutons et bougez les sticks, pédales ou le volant ({secs} s)…"));
    let mut buttons: BTreeMap<u16, u32> = BTreeMap::new();
    let mut axes: BTreeMap<u16, (i32, i32)> = BTreeMap::new();
    let end = Instant::now() + Duration::from_secs(secs);
    let mut buf = [0u8; EVENT_SIZE * 64];
    while Instant::now() < end {
        match f.read(&mut buf) {
            Ok(n) if n >= EVENT_SIZE => {
                for ev in buf[..n - n % EVENT_SIZE].as_chunks::<EVENT_SIZE>().0 {
                    match decode(ev) {
                        (EV_KEY, code, 1) => {
                            *buttons.entry(code).or_default() += 1;
                            cx.progress(button_name(code));
                        }
                        (EV_ABS, code, v) => {
                            let e = axes.entry(code).or_insert((v, v));
                            e.0 = e.0.min(v);
                            e.1 = e.1.max(v);
                        }
                        _ => {}
                    }
                }
            }
            Ok(_) => std::thread::sleep(Duration::from_millis(15)),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(15)),
            Err(_) => bail!("L'appareil a été déconnecté pendant le test."),
        }
    }
    let mut rows: Vec<Row> = buttons
        .iter()
        .map(|(c, n)| Row::new(button_name(*c)).value(format!("{n} appui{}", if *n > 1 { "s" } else { "" })).health(Health::Good))
        .collect();
    rows.extend(
        axes.iter()
            .filter(|(_, (lo, hi))| lo != hi)
            .map(|(c, (lo, hi))| Row::new(axis_name(*c)).value(format!("{lo} → {hi}")).health(Health::Good)),
    );
    let (nb, na) = (buttons.len(), rows.len() - buttons.len());
    cx.set_rows(rows);
    Ok(if nb + na == 0 {
        "Aucun mouvement détecté : vérifiez que l'appareil est allumé et utilisé par cet ordinateur.".into()
    } else {
        format!("{nb} bouton{} et {na} axe{} détectés.", if nb > 1 { "s" } else { "" }, if na > 1 { "s" } else { "" })
    })
}

// ---- Vibrations (struct ff_effect, 48 octets sur 64 bits)

const FF_RUMBLE: u16 = 0x50;
const FF_EFFECT_SIZE: usize = 48;
/// _IOW('E', 0x80, struct ff_effect)
const EVIOCSFF: u64 = (1 << 30) | ((FF_EFFECT_SIZE as u64) << 16) | ((b'E' as u64) << 8) | 0x80;
/// _IOW('E', 0x81, int)
const EVIOCRMFF: u64 = (1 << 30) | (4 << 16) | ((b'E' as u64) << 8) | 0x81;

pub fn rumble_effect(ms: u16) -> [u8; FF_EFFECT_SIZE] {
    let mut e = [0u8; FF_EFFECT_SIZE];
    e[0..2].copy_from_slice(&FF_RUMBLE.to_ne_bytes());
    e[2..4].copy_from_slice(&(-1i16).to_ne_bytes()); // id : nouvel effet
    e[10..12].copy_from_slice(&ms.to_ne_bytes()); // replay.length
    e[16..18].copy_from_slice(&0xc000u16.to_ne_bytes()); // strong_magnitude
    e[18..20].copy_from_slice(&0x8000u16.to_ne_bytes()); // weak_magnitude
    e
}

pub fn rumble(path: &str) -> Result<String> {
    use std::io::Write;
    use std::os::fd::AsRawFd;
    let mut f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .map_err(|e| anyhow!("Impossible d'accéder à l'appareil : {e}."))?;
    let mut effect = rumble_effect(1000);
    // SAFETY : `effect` a la taille et la disposition de struct ff_effect, valide pendant l'appel.
    let r = unsafe { libc::ioctl(f.as_raw_fd(), EVIOCSFF as _, effect.as_mut_ptr()) };
    if r < 0 {
        bail!("Cet appareil refuse les vibrations ({}).", std::io::Error::last_os_error());
    }
    let id = i16::from_ne_bytes([effect[2], effect[3]]);
    f.write_all(&encode(EV_FF, id as u16, 1))?;
    std::thread::sleep(Duration::from_millis(1100));
    // SAFETY : identifiant d'effet passé par valeur.
    unsafe { libc::ioctl(f.as_raw_fd(), EVIOCRMFF as _, id as libc::c_int) };
    Ok("Vibration envoyée pendant une seconde.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "I: Bus=0003 Vendor=045e Product=0b12 Version=0511\nN: Name=\"Microsoft Xbox Series S|X Controller\"\nP: Phys=usb-0000:00:14.0-2/input0\nS: Sysfs=/devices/pci0000:00/0000:00:14.0/usb1/1-2/1-2:1.0/input/input20\nU: Uniq=\nH: Handlers=event18 js0 \nB: EV=20000b\nB: KEY=7cdb000000000000 0 0 0 0\n\nI: Bus=0005 Vendor=045e Product=0b13 Version=0517\nN: Name=\"Xbox Wireless Controller\"\nS: Sysfs=/devices/virtual/misc/uhid/0005:045E:0B13.0007/input/input25\nH: Handlers=event20 js1 \nB: KEY=7fff000000000000 0 0 0 0\n\nI: Bus=0003 Vendor=046d Product=c24f Version=0111\nN: Name=\"Logitech G29 Driving Force Racing Wheel\"\nS: Sysfs=/devices/x/input/input30\nH: Handlers=event21 js2 \nB: KEY=ffffff00000000 0 0 0 0\n\nI: Bus=0003 Vendor=044f Product=b10a Version=0100\nN: Name=\"Thrustmaster T.16000M\"\nS: Sysfs=/devices/y/input/input31\nH: Handlers=event22 js3 \nB: KEY=ffff00000000 0 0 0 0\n\nI: Bus=0019 Vendor=0000 Product=0001 Version=0000\nN: Name=\"Power Button\"\nS: Sysfs=/devices/LNXSYSTM:00/input/input0\nH: Handlers=kbd event0 \n";

    #[test]
    fn parses_input_devices() {
        let d = parse_devices(SAMPLE);
        assert_eq!(d.len(), 4, "le bouton d'alimentation n'est pas une manette");
        assert_eq!(d[0].vendor, 0x045e);
        assert_eq!(d[0].event_path().as_deref(), Some("/dev/input/event18"));
        assert_eq!(d[0].kind(), Kind::Gamepad);
        assert!(d[1].bluetooth());
        assert_eq!(d[2].kind(), Kind::Wheel);
        assert_eq!(d[3].kind(), Kind::Joystick);
        // HOTAS Thrustmaster rangés parmi les numéros des volants
        for (product, name) in [(0xb67b, "Thrustmaster T.Flight Hotas 4"), (0xb68d, "Thrustmaster T.Flight Hotas One")] {
            let h = Device { vendor: 0x044f, product, name: name.into(), ..Default::default() };
            assert_eq!(h.kind(), Kind::Joystick, "{name}");
        }
        // Manette compatible Xbox non officielle : manette ordinaire, rien à installer en USB
        let clone = Device { bus: 0x0003, vendor: 0x0e6f, product: 0x02a1, name: "PDP Xbox Wired Controller".into(), ..Default::default() };
        assert_eq!(clone.kind(), Kind::Gamepad);
        assert_eq!(advice(&clone, Some("xpad"), (6, 12)).1, Health::Good);
    }

    #[test]
    fn user_hardware_x52_pro_and_easysmx() {
        // X52 Pro, même sous un nom inattendu
        let x52 = Device { vendor: 0x06a3, product: 0x0762, name: "Saitek PLC Saitek Pro Flight X-52 Pro".into(), ..Default::default() };
        assert_eq!(x52.kind(), Kind::Joystick);
        assert!(advice(&x52, Some("generic"), (6, 12)).0.contains("libx52"));
        let x52_odd = Device { vendor: 0x06a3, product: 0x0762, name: "Device 06a3:0762".into(), ..Default::default() };
        assert_eq!(x52_odd.kind(), Kind::Joystick);
        // EasySMX en mode Xbox 360, par le dongle USB ou en Bluetooth : pas de conseil xpadneo
        for bus in [0x0003, 0x0005] {
            let pad = Device { bus, vendor: 0x045e, product: 0x028e, name: "Microsoft X-Box 360 pad".into(), ..Default::default() };
            assert_eq!(pad.kind(), Kind::Gamepad);
            assert_eq!(advice(&pad, Some("xpad"), (6, 12)).1, Health::Good, "bus {bus:#x}");
        }
    }

    #[test]
    fn keyboard_multi_axis_is_not_a_controller() {
        // Dongle du clavier RK S98 : nœud « js » sans aucun bouton de jeu
        let kb = "I: Bus=0003 Vendor=258a Product=0150 Version=0111\nN: Name=\"SINOWEALTH Gaming KB  System Multi Axis\"\nS: Sysfs=/devices/x/input/input13\nH: Handlers=event12 js0 \nB: PROP=0\nB: EV=1f\n";
        assert!(parse_devices(kb).is_empty());
        assert!(has_game_buttons("7cdb000000000000 0 0 0 0"));
        assert!(!has_game_buttons("1000000000007 ff9f207ac14057ff febeffdfffefffff fffffffffffffffe"), "clavier complet");
    }

    #[test]
    fn advice_per_device() {
        let d = parse_devices(SAMPLE);
        assert_eq!(advice(&d[0], Some("xpad"), (6, 12)).1, Health::Good);
        assert_eq!(advice(&d[1], Some("microsoft"), (6, 12)).1, Health::Warning, "Xbox en Bluetooth sans xpadneo");
        assert_eq!(advice(&d[1], Some("xpadneo"), (6, 12)).1, Health::Good);
        assert_eq!(advice(&d[2], Some("logitech"), (6, 12)).1, Health::Good, "G29 géré par le noyau");
        let tm = Device { vendor: 0x044f, product: 0xb66e, name: "Thrustmaster T300RS".into(), ..Default::default() };
        assert!(advice(&tm, None, (6, 12)).0.contains("hid-tmff2"));
        let moza = Device { vendor: 0x346e, product: 0x0004, name: "MOZA R5 Base".into(), ..Default::default() };
        assert_eq!(advice(&moza, None, (6, 12)).1, Health::Warning);
        assert_eq!(advice(&moza, None, (6, 16)).1, Health::Good);
    }

    #[test]
    fn event_codec_and_effect_layout() {
        let e = encode(EV_KEY, 0x130, 1);
        assert_eq!(decode(&e), (EV_KEY, 0x130, 1));
        assert_eq!(EVIOCSFF, 0x4030_4580);
        assert_eq!(EVIOCRMFF, 0x4004_4581);
        let r = rumble_effect(1000);
        assert_eq!(u16::from_ne_bytes([r[0], r[1]]), FF_RUMBLE);
        assert_eq!(i16::from_ne_bytes([r[2], r[3]]), -1);
        assert_eq!(u16::from_ne_bytes([r[10], r[11]]), 1000);
    }

    #[test]
    fn names_and_validation() {
        assert_eq!(button_name(0x130), "Bouton du bas (A / ✕)");
        assert_eq!(button_name(0x2c0), "Bouton 17");
        assert!(axis_name(0x0a).contains("Frein"));
        assert!(valid_event_path(&json!("/dev/input/event12")).is_ok());
        assert!(valid_event_path(&json!("/dev/input/../sda")).is_err());
        assert!(valid_event_path(&json!("/dev/input/event")).is_err());
    }
}

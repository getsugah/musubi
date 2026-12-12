//! Entrées de démarrage de la carte mère (UEFI), lues directement dans les variables EFI.

use std::path::Path;

const GUID: &str = "8be4df61-93ca-11d2-aa0d-00e098032b8c";
const VARS: &str = "/sys/firmware/efi/efivars";

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub num: u16,
    pub name: String,
    pub active: bool,
}

pub fn is_uefi() -> bool {
    Path::new("/sys/firmware/efi").exists()
}

fn var(name: &str) -> Option<Vec<u8>> {
    let b = std::fs::read(format!("{VARS}/{name}-{GUID}")).ok()?;
    // Les 4 premiers octets sont les attributs de la variable
    (b.len() > 4).then(|| b[4..].to_vec())
}

/// Analyse une variable Boot#### (EFI_LOAD_OPTION) : actif, description.
pub fn parse_load_option(data: &[u8]) -> Option<(bool, String)> {
    if data.len() < 8 {
        return None;
    }
    let attrs = u32::from_le_bytes(data[0..4].try_into().ok()?);
    let words: Vec<u16> = data[6..].as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).take_while(|w| *w != 0).collect();
    Some((attrs & 1 == 1, String::from_utf16_lossy(&words)))
}

pub fn entries() -> Vec<Entry> {
    let order: Vec<u16> = var("BootOrder").map(|b| b.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect()).unwrap_or_default();
    let mut nums: Vec<u16> = std::fs::read_dir(VARS)
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| {
                    let n = e.file_name().to_string_lossy().into_owned();
                    let hex = n.strip_prefix("Boot")?.split('-').next()?.to_string();
                    (hex.len() == 4).then(|| u16::from_str_radix(&hex, 16).ok()).flatten()
                })
                .collect()
        })
        .unwrap_or_default();
    // Dans l'ordre de démarrage de la carte mère, les autres ensuite
    nums.sort_by_key(|n| order.iter().position(|o| o == n).unwrap_or(usize::MAX));
    nums.into_iter()
        .filter_map(|num| {
            let (active, name) = parse_load_option(&var(&format!("Boot{num:04X}"))?)?;
            Some(Entry { num, name, active })
        })
        .collect()
}

pub fn current() -> Option<u16> {
    var("BootCurrent").and_then(|b| (b.len() >= 2).then(|| u16::from_le_bytes([b[0], b[1]])))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_load_option() {
        // attributs 1 (actif), longueur du chemin, « Bazzite » en UTF-16, fin, chemin
        let mut d = vec![1, 0, 0, 0, 4, 0];
        for c in "Bazzite".encode_utf16() {
            d.extend_from_slice(&c.to_le_bytes());
        }
        d.extend_from_slice(&[0, 0, 0x7f, 0xff, 4, 0]);
        assert_eq!(parse_load_option(&d), Some((true, "Bazzite".into())));
        d[0] = 0;
        assert!(!parse_load_option(&d).unwrap().0, "entrée désactivée");
        assert_eq!(parse_load_option(&[1, 0]), None);
    }
}

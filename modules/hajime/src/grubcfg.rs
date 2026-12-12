//! Configuration de GRUB : /etc/default/grub (syntaxe shell), options du noyau,
//! entrées du menu généré. Fonctions pures, testées.

/// Valeur d'une variable « CLE=valeur » ou « CLE="valeur" » (dernière définition active).
pub fn get(text: &str, key: &str) -> Option<String> {
    let pre = format!("{key}=");
    text.lines().filter_map(|l| l.trim().strip_prefix(&pre).map(unquote)).next_back()
}

fn unquote(v: &str) -> String {
    let v = v.trim();
    if v.len() >= 2 && ((v.starts_with('"') && v.ends_with('"')) || (v.starts_with('\'') && v.ends_with('\''))) {
        v[1..v.len() - 1].to_string()
    } else {
        v.to_string()
    }
}

/// Valeur entre guillemets si besoin.
fn quote(v: &str) -> String {
    if v.is_empty() || v.contains(char::is_whitespace) || v.contains('`') || v.contains('$') { format!("\"{v}\"") } else { v.to_string() }
}

/// Fixe une variable : remplace sa dernière définition active, ou l'ajoute à la fin.
/// `None` la commente (le réglage par défaut de GRUB reprend).
pub fn set(text: &str, key: &str, value: Option<&str>) -> String {
    let pre = format!("{key}=");
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let last = lines.iter().rposition(|l| l.trim().starts_with(&pre));
    match (last, value) {
        (Some(i), Some(v)) => lines[i] = format!("{key}={}", quote(v)),
        (Some(i), None) => lines[i] = format!("#{}", lines[i].trim()),
        (None, Some(v)) => lines.push(format!("{key}={}", quote(v))),
        (None, None) => {}
    }
    let mut s = lines.join("\n");
    s.push('\n');
    s
}

/// Options du noyau qu'on ne retire jamais : sans elles, le système ne démarre plus.
pub fn protected(token: &str) -> bool {
    let name = token.split('=').next().unwrap_or(token);
    ["root", "ro", "rw", "rootflags", "rootfstype", "resume", "cryptdevice", "BOOT_IMAGE", "initrd", "boot", "init"].contains(&name)
        || ["rd.luks", "rd.lvm", "rd.md", "rd.dm", "luks."].iter().any(|p| name.starts_with(p))
}

/// Une option saisie à la main est-elle acceptable ? (caractères sûrs, pas d'option vitale)
pub fn valid_token(t: &str) -> bool {
    !t.is_empty() && t.len() <= 200 && t.chars().all(|c| c.is_ascii_alphanumeric() || "_.,:/+=-".contains(c)) && !t.starts_with('-') && !protected(t)
}

pub fn tokens(cmdline: &str) -> Vec<String> {
    cmdline.split_whitespace().map(str::to_string).collect()
}

/// Ajoute ou retire des options d'une ligne de commande, sans doublon ni changement d'ordre.
pub fn edit_tokens(cmdline: &str, add: &[&str], remove: &[&str]) -> String {
    let mut t: Vec<String> = tokens(cmdline).into_iter().filter(|x| !remove.contains(&x.as_str())).collect();
    for a in add {
        if !t.iter().any(|x| x == a) {
            t.push(a.to_string());
        }
    }
    t.join(" ")
}

/// Entrées de premier niveau du menu GRUB : (titre, est un sous-menu).
pub fn menu_entries(cfg: &str) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    for l in cfg.lines() {
        let t = l.trim_start();
        if depth == 0 && (t.starts_with("menuentry ") || t.starts_with("submenu ")) {
            let sub = t.starts_with("submenu ");
            if let Some(title) = t.split('\'').nth(1) {
                out.push((title.to_string(), sub));
            }
        }
        if !t.starts_with('#') {
            depth += t.matches('{').count() as i32 - t.matches('}').count() as i32;
            depth = depth.max(0);
        }
    }
    out
}

/// Systèmes trouvés par os-prober dans le menu (« … (on /dev/nvme1n1p2) »).
pub fn foreign_systems(cfg: &str) -> Vec<String> {
    menu_entries(cfg).into_iter().filter(|(t, _)| t.contains("(on /dev/")).map(|(t, _)| t).collect()
}

/// Entrée BLS (Fedora) : identifiant (nom du fichier sans .conf), titre, version.
#[derive(Debug, Clone, PartialEq)]
pub struct BlsEntry {
    pub id: String,
    pub title: String,
    pub version: String,
}

pub fn parse_bls(id: &str, text: &str) -> BlsEntry {
    let get = |k: &str| text.lines().find_map(|l| l.strip_prefix(k).map(|v| v.trim().to_string())).unwrap_or_default();
    let version = get("version ");
    let title = Some(get("title ")).filter(|t| !t.is_empty()).unwrap_or_else(|| id.to_string());
    BlsEntry { id: id.to_string(), title, version }
}

/// Comparaison de versions comme GRUB : par morceaux numériques (« 7.10 » après « 7.9 »).
pub fn version_key(v: &str) -> Vec<(u64, String)> {
    let mut out = Vec::new();
    let mut num = String::new();
    let mut txt = String::new();
    for c in v.chars() {
        if c.is_ascii_digit() {
            if !txt.is_empty() {
                out.push((0, std::mem::take(&mut txt)));
            }
            num.push(c);
        } else {
            if !num.is_empty() {
                out.push((num.parse().unwrap_or(0), String::new()));
                num.clear();
            }
            txt.push(c);
        }
    }
    if !num.is_empty() {
        out.push((num.parse().unwrap_or(0), String::new()));
    }
    if !txt.is_empty() {
        out.push((0, txt));
    }
    out
}

/// « saved_entry=… » dans grubenv.
pub fn saved_entry(grubenv: &str) -> Option<String> {
    grubenv.lines().find_map(|l| l.strip_prefix("saved_entry=").map(str::to_string)).filter(|s| !s.is_empty())
}

/// Ligne « options » d'une entrée BLS (Fedora) modifiée.
pub fn bls_edit(entry: &str, add: &[&str], remove: &[&str]) -> Option<String> {
    let mut changed = false;
    let lines: Vec<String> = entry
        .lines()
        .map(|l| match l.strip_prefix("options ") {
            Some(o) if !o.contains('$') => {
                let n = edit_tokens(o, add, remove);
                changed |= n != o.trim();
                format!("options {n}")
            }
            _ => l.to_string(),
        })
        .collect();
    changed.then(|| {
        let mut s = lines.join("\n");
        s.push('\n');
        s
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEB: &str = "# If you change this file, run 'update-grub'\nGRUB_DEFAULT=0\nGRUB_TIMEOUT=5\nGRUB_DISTRIBUTOR=`( . /etc/os-release && echo ${NAME} )`\nGRUB_CMDLINE_LINUX_DEFAULT=\"quiet\"\nGRUB_CMDLINE_LINUX=\"\"\n#GRUB_DISABLE_OS_PROBER=false\n";

    #[test]
    fn reads_and_writes_variables() {
        assert_eq!(get(DEB, "GRUB_TIMEOUT").as_deref(), Some("5"));
        assert_eq!(get(DEB, "GRUB_CMDLINE_LINUX_DEFAULT").as_deref(), Some("quiet"));
        assert_eq!(get(DEB, "GRUB_DISABLE_OS_PROBER"), None, "ligne commentée ignorée");
        let t = set(DEB, "GRUB_TIMEOUT", Some("1"));
        assert!(t.contains("\nGRUB_TIMEOUT=1\n") && t.contains("GRUB_DISTRIBUTOR=`( . /etc/os-release"), "le reste intact");
        let t = set(&t, "GRUB_DISABLE_OS_PROBER", Some("false"));
        assert!(t.ends_with("#GRUB_DISABLE_OS_PROBER=false\nGRUB_DISABLE_OS_PROBER=false\n"));
        let t = set(&t, "GRUB_CMDLINE_LINUX_DEFAULT", Some("quiet splash"));
        assert!(t.contains("GRUB_CMDLINE_LINUX_DEFAULT=\"quiet splash\""));
        assert_eq!(set(DEB, "GRUB_TIMEOUT", Some("5")), DEB, "même valeur : fichier identique");
    }

    #[test]
    fn kernel_options() {
        assert_eq!(edit_tokens("quiet", &["splash"], &[]), "quiet splash");
        assert_eq!(edit_tokens("quiet splash", &["splash"], &["quiet"]), "splash");
        assert!(protected("root=UUID=x") && protected("rd.luks.uuid=abc") && protected("ro") && !protected("quiet"));
        assert!(valid_token("amd_pstate=active") && valid_token("iommu=pt"));
        assert!(!valid_token("root=/dev/sda1") && !valid_token("a;b") && !valid_token("$(x)") && !valid_token(""));
    }

    #[test]
    fn bls_entries() {
        let e = parse_bls("abc-7.3.3-200.fc44.x86_64", "title Fedora Linux (7.3.3-200.fc44.x86_64) 44 (Workstation Edition)\nversion 7.3.3-200.fc44.x86_64\nlinux /vmlinuz-7.3.3\noptions root=UUID=x ro rhgb quiet\n");
        assert_eq!(e.title, "Fedora Linux (7.3.3-200.fc44.x86_64) 44 (Workstation Edition)");
        assert_eq!(e.version, "7.3.3-200.fc44.x86_64");
        assert!(version_key("7.10.1-200.fc44") > version_key("7.9.12-200.fc44"), "7.10 après 7.9");
        assert!(version_key("7.3.3-200.fc44.x86_64") > version_key("7.2.13-200.fc44.x86_64"));
        assert_eq!(saved_entry("# GRUB Environment Block\nsaved_entry=abc-7.3.3-200.fc44.x86_64\nboot_success=1\n").as_deref(), Some("abc-7.3.3-200.fc44.x86_64"));
        assert_eq!(saved_entry("saved_entry=\n"), None);
    }

    #[test]
    fn menu_and_bls() {
        let cfg = "menuentry 'Debian GNU/Linux' --class debian {\n\tlinux /vmlinuz\n}\nsubmenu 'Advanced options for Debian GNU/Linux' $menuentry_id_option 'x' {\n\tmenuentry 'Debian, with Linux 6.12' {\n\t}\n}\nmenuentry 'Windows Boot Manager (on /dev/nvme1n1p1)' --class windows {\n}\nfwsetup\nmenuentry 'UEFI Firmware Settings' $menuentry_id_option 'uefi-firmware' {\n}\n";
        let e = menu_entries(cfg);
        assert_eq!(e.len(), 4, "les entrées du sous-menu ne sont pas au premier niveau");
        assert_eq!(e[1], ("Advanced options for Debian GNU/Linux".to_string(), true));
        assert_eq!(foreign_systems(cfg), vec!["Windows Boot Manager (on /dev/nvme1n1p1)"]);
        let bls = "title Fedora Linux (6.17.1)\nversion 6.17.1\nlinux /vmlinuz-6.17.1\noptions root=UUID=abc ro rd.luks.uuid=luks-1 rhgb quiet\n";
        let n = bls_edit(bls, &["iommu=pt"], &["rhgb"]).unwrap();
        assert!(n.contains("options root=UUID=abc ro rd.luks.uuid=luks-1 quiet iommu=pt\n"));
        assert_eq!(bls_edit(bls, &["quiet"], &[]), None, "rien à changer");
        assert_eq!(bls_edit("options $kernelopts\n", &["x"], &[]), None, "ancien format laissé à GRUB");
    }
}

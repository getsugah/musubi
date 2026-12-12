//! Durée du démarrage, d'après `systemd-analyze`.

/// « 1min 2.5s », « 345ms », « 11.777s » → secondes.
pub fn seconds(s: &str) -> Option<f64> {
    let mut total = 0.0;
    let mut any = false;
    for part in s.split_whitespace() {
        let (num, mult) = if let Some(v) = part.strip_suffix("ms") {
            (v, 0.001)
        } else if let Some(v) = part.strip_suffix("min") {
            (v, 60.0)
        } else if let Some(v) = part.strip_suffix("us") {
            (v, 0.000_001)
        } else if let Some(v) = part.strip_suffix('s') {
            (v, 1.0)
        } else {
            (part.strip_suffix('h')?, 3600.0)
        };
        total += num.parse::<f64>().ok()? * mult;
        any = true;
    }
    any.then_some(total)
}

/// « Startup finished in 11.777s (firmware) + 5.581s (loader) + … = 28.097s » →
/// [(étape, secondes)] et total.
pub fn parse(text: &str) -> Option<(Vec<(String, f64)>, f64)> {
    let line = text.lines().find(|l| l.starts_with("Startup finished in "))?;
    let body = line.strip_prefix("Startup finished in ")?;
    // « … = total », ou une seule étape sans total (« 181ms (userspace) » pour une session)
    let (parts, total) = match body.rsplit_once(" = ") {
        Some((p, t)) => (p, Some(t)),
        None => (body.trim(), None),
    };
    let mut out = Vec::new();
    for p in parts.split(" + ") {
        let (dur, label) = p.trim().rsplit_once(" (")?;
        out.push((label.trim_end_matches(')').to_string(), seconds(dur)?));
    }
    let total = match total {
        Some(t) => seconds(t.trim())?,
        None => out.iter().map(|(_, s)| s).sum(),
    };
    Some((out, total))
}

/// Maillon de la chaîne critique : unité, moment où elle est prête, durée propre.
#[derive(Debug, Clone, PartialEq)]
pub struct Link {
    pub unit: String,
    pub ready: f64,
    pub took: Option<f64>,
}

/// `systemd-analyze critical-chain` : « └─NetworkManager.service @3.302s +335ms ».
pub fn parse_chain(text: &str) -> Vec<Link> {
    text.lines()
        .filter_map(|l| {
            let t = l.trim_start_matches(|c: char| c.is_whitespace() || "└─│├".contains(c));
            let (unit, rest) = t.split_once(" @")?;
            let mut parts = rest.split(" +");
            let ready = seconds(parts.next()?.trim())?;
            let took = parts.next().and_then(|d| seconds(d.trim()));
            Some(Link { unit: unit.trim().to_string(), ready, took })
        })
        .collect()
}

/// `systemd-analyze blame` : (durée, unité).
pub fn parse_blame(text: &str) -> Vec<(f64, String)> {
    text.lines()
        .filter_map(|l| {
            let l = l.trim();
            let (t, unit) = l.rsplit_once(' ')?;
            Some((seconds(t.trim())?, unit.to_string()))
        })
        .collect()
}

pub fn label_fr(stage: &str) -> &'static str {
    match stage {
        "firmware" => "Carte mère (UEFI)",
        "loader" => "Menu de démarrage",
        "kernel" => "Noyau Linux",
        "initrd" => "Préparation (initrd)",
        "userspace" => "Services du système",
        _ => "Autre étape",
    }
}

pub fn fr(s: f64) -> String {
    format!("{s:.1} s").replace('.', ",")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_systemd_analyze() {
        let (parts, total) = parse("Startup finished in 11.777s (firmware) + 5.581s (loader) + 7.005s (kernel) + 3.732s (userspace) = 28.097s \ngraphical.target reached after 3.7s in userspace.\n").unwrap();
        assert_eq!(parts.len(), 4);
        assert_eq!(parts[1], ("loader".to_string(), 5.581));
        assert!((total - 28.097).abs() < 1e-9);
        let (p, t) = parse("Startup finished in 2.1s (kernel) + 1.2s (initrd) + 1min 3.5s (userspace) = 1min 6.8s").unwrap();
        assert_eq!(p[2], ("userspace".to_string(), 63.5));
        assert!((t - 66.8).abs() < 1e-9);
        assert!((seconds("345ms").unwrap() - 0.345).abs() < 1e-9);
        assert_eq!(fr(28.097), "28,1 s");
        assert!(parse("Bootup is not yet finished").is_none());
        let (p, t) = parse("Startup finished in 181ms (userspace) \n").unwrap();
        assert_eq!(p.len(), 1);
        assert!((t - 0.181).abs() < 1e-9, "session : une seule étape");
        let chain = parse_chain("The time when unit became active or started is printed after the \"@\" character.\n\nmulti-user.target @3.731s\n└─ssh.service @3.642s +89ms\n  └─network.target @3.637s\n    └─NetworkManager.service @3.302s +335ms\n");
        assert_eq!(chain.len(), 4);
        assert_eq!(chain[0], Link { unit: "multi-user.target".into(), ready: 3.731, took: None });
        assert_eq!(chain[3].unit, "NetworkManager.service");
        assert!((chain[3].took.unwrap() - 0.335).abs() < 1e-9);
        let blame = parse_blame("          1.234s NetworkManager-wait-online.service\n  345ms udisks2.service\n1min 2.001s plymouth-quit-wait.service\n");
        assert_eq!(blame.len(), 3);
        assert_eq!(blame[2].1, "plymouth-quit-wait.service");
        assert!((blame[2].0 - 62.001).abs() < 1e-9);
    }
}

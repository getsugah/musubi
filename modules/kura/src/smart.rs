//! Santé des disques lue par SMART (`smartctl -j`), traduite en mots simples.

use musubi_sdk::prelude::*;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Health {
    pub readable: bool,
    pub passed: bool,
    pub temperature: Option<i64>,
    pub hours: Option<i64>,
    /// Usure de 0 à 100 (SSD).
    pub wear: Option<i64>,
    /// NVMe : réserve disponible et seuil, erreurs de données, alerte critique.
    pub spare: Option<(i64, i64)>,
    pub media_errors: Option<i64>,
    pub critical: Option<i64>,
    /// ATA : secteurs remplacés, en attente, illisibles.
    pub reallocated: Option<i64>,
    pub pending: Option<i64>,
    pub uncorrectable: Option<i64>,
    pub last_test: Option<String>,
    pub test_running: bool,
    /// Avancement du test en cours, en pourcentage accompli.
    pub test_progress: Option<i64>,
    /// Octets écrits depuis la fabrication, allumages, arrêts brutaux.
    pub written: Option<u64>,
    pub power_cycles: Option<i64>,
    pub unsafe_shutdowns: Option<i64>,
}

fn attr(d: &Value, id: i64) -> Option<&Value> {
    d.pointer("/ata_smart_attributes/table")?.as_array()?.iter().find(|a| a["id"].as_i64() == Some(id))
}

fn test_result_fr(s: &str) -> String {
    let l = s.to_lowercase();
    if l.contains("without error") {
        "réussi".into()
    } else if l.contains("aborted") || l.contains("interrupted") {
        "interrompu".into()
    } else if l.contains("progress") {
        "en cours".into()
    } else {
        format!("échec ({s})")
    }
}

/// Analyse la sortie JSON de `smartctl -a -j`.
pub fn parse(json: &str) -> Health {
    let Ok(d) = serde_json::from_str::<Value>(json) else { return Health::default() };
    let mut h = Health { readable: d.get("smart_status").is_some(), passed: d.pointer("/smart_status/passed").and_then(Value::as_bool).unwrap_or(true), ..Default::default() };
    h.temperature = d.pointer("/temperature/current").and_then(Value::as_i64);
    h.hours = d.pointer("/power_on_time/hours").and_then(Value::as_i64);
    if let Some(n) = d.get("nvme_smart_health_information_log") {
        h.wear = n["percentage_used"].as_i64();
        h.spare = n["available_spare"].as_i64().zip(n["available_spare_threshold"].as_i64());
        h.media_errors = n["media_errors"].as_i64();
        h.critical = n["critical_warning"].as_i64();
        if let Some(t) = d.pointer("/nvme_self_test_log/table/0/self_test_result/string").and_then(Value::as_str) {
            h.last_test = Some(test_result_fr(t));
        }
        h.test_running = d.pointer("/nvme_self_test_log/current_self_test_operation/value").and_then(Value::as_i64).unwrap_or(0) != 0;
        h.test_progress = d.pointer("/nvme_self_test_log/current_self_test_completion_percent").and_then(Value::as_i64);
        // Unités de 1 000 blocs de 512 octets
        h.written = n["data_units_written"].as_u64().map(|u| u * 512_000);
        h.power_cycles = n["power_cycles"].as_i64();
        h.unsafe_shutdowns = n["unsafe_shutdowns"].as_i64();
    }
    if d.get("ata_smart_attributes").is_some() {
        let raw = |id| attr(&d, id).and_then(|a| a.pointer("/raw/value")).and_then(Value::as_i64);
        h.reallocated = raw(5);
        h.pending = raw(197);
        h.uncorrectable = raw(198);
        // Usure des SSD SATA : valeur normalisée (100 = neuf) des attributs habituels
        h.wear = [177, 231, 233, 202, 169]
            .iter()
            .find_map(|id| attr(&d, *id).and_then(|a| a["value"].as_i64()))
            .filter(|_| d["rotation_rate"].as_i64() == Some(0))
            .map(|v| (100 - v).clamp(0, 100));
        if let Some(t) = d.pointer("/ata_smart_self_test_log/standard/table/0/status/string").and_then(Value::as_str) {
            h.last_test = Some(test_result_fr(t));
        }
        h.test_running = d.pointer("/ata_smart_data/self_test/status/value").and_then(Value::as_i64).is_some_and(|v| (240..=255).contains(&v));
        h.test_progress = d.pointer("/ata_smart_data/self_test/status/remaining_percent").and_then(Value::as_i64).map(|r| 100 - r);
        h.power_cycles = raw(12);
        // Coupures d'alimentation inattendues (SSD : 174 ; disques durs : 192)
        h.unsafe_shutdowns = raw(174).or_else(|| raw(192));
        h.written = attr(&d, 241)
            .filter(|a| a["name"].as_str().is_some_and(|n| n.contains("LBAs_Written")))
            .and_then(|a| a.pointer("/raw/value")).and_then(Value::as_u64).map(|l| l * 512);
    }
    h
}

/// Verdict : santé et phrase courte.
pub fn verdict(h: &Health) -> (musubi_sdk::prelude::Health, String) {
    use musubi_sdk::prelude::Health as H;
    if !h.readable {
        return (H::Neutral, "Santé non lisible (boîtier USB ou disque virtuel)".into());
    }
    if !h.passed {
        return (H::Error, "Le disque annonce une panne : sauvegardez tout de suite".into());
    }
    if h.critical.is_some_and(|c| c != 0) {
        return (H::Error, "Alerte critique du disque : sauvegardez tout de suite".into());
    }
    if let Some((s, t)) = h.spare
        && s <= t {
            return (H::Error, "Réserve du SSD épuisée : remplacez-le bientôt".into());
        }
    if h.pending.is_some_and(|v| v > 0) || h.uncorrectable.is_some_and(|v| v > 0) {
        return (H::Error, "Des secteurs sont illisibles : sauvegardez ce disque".into());
    }
    if let Some(r) = h.reallocated.filter(|v| *v > 0) {
        return (H::Warning, format!("À surveiller : {r} secteur{} remplacé{}", if r > 1 { "s" } else { "" }, if r > 1 { "s" } else { "" }));
    }
    if h.media_errors.is_some_and(|v| v > 0) {
        return (H::Warning, "À surveiller : erreurs de lecture".into());
    }
    if h.wear.is_some_and(|w| w >= 90) {
        return (H::Warning, format!("Usé à {} % : prévoyez son remplacement", h.wear.unwrap_or(0)));
    }
    if h.temperature.is_some_and(|t| t >= 70) {
        return (H::Warning, "Trop chaud : vérifiez la ventilation".into());
    }
    (H::Good, "En bonne santé".into())
}

/// Détails mesurés : « usure 3 % · 41 °C · 2 340 h · dernier test réussi ».
pub fn details(h: &Health) -> String {
    let mut p = Vec::new();
    if let Some(w) = h.wear {
        p.push(format!("usure {w} %"));
    }
    if let Some(r) = h.reallocated.filter(|_| h.wear.is_none()) {
        p.push(format!("{r} secteur{} remplacé{}", if r > 1 { "s" } else { "" }, if r > 1 { "s" } else { "" }));
    }
    if let Some(t) = h.temperature {
        p.push(format!("{t} °C"));
    }
    if let Some(hrs) = h.hours {
        let s = hrs.to_string();
        let grouped: String = s.chars().rev().collect::<Vec<_>>().chunks(3).map(|c| c.iter().collect::<String>()).collect::<Vec<_>>().join("\u{202f}").chars().rev().collect();
        p.push(format!("{grouped} h d'utilisation"));
    }
    if h.test_running {
        p.push("test en cours".into());
    } else if let Some(t) = &h.last_test {
        p.push(format!("dernier test {t}"));
    }
    p.join(" · ")
}

/// Données écrites et arrêts brutaux : (texte, santé). Les arrêts brutaux fréquents abîment les fichiers.
pub fn usage(h: &Health) -> Option<(String, musubi_sdk::prelude::Health)> {
    use musubi_sdk::prelude::Health as H;
    let mut p = Vec::new();
    if let Some(w) = h.written {
        let tb = w as f64 / 1e12;
        p.push(if tb >= 1.0 { format!("{} To écrits", format!("{tb:.1}").replace('.', ",")) } else { format!("{:.0} Go écrits", w as f64 / 1e9) });
    }
    let mut health = H::Good;
    if let Some(u) = h.unsafe_shutdowns {
        match h.power_cycles.filter(|c| *c > 0) {
            Some(c) => {
                p.push(format!("{u} arrêt{} brutal{} sur {c} allumages", if u > 1 { "s" } else { "" }, if u > 1 { "s" } else { "" }).replace("brutals", "brutaux"));
                if c >= 10 && u * 4 > c {
                    // Information, pas alerte : certains matériels comptent aussi les redémarrages mal annoncés
                    health = H::Neutral;
                    p.push("arrêts brutaux fréquents : éteignez depuis le menu plutôt qu'avec le bouton".into());
                }
            }
            None => p.push(format!("{u} arrêts brutaux")),
        }
    }
    (!p.is_empty()).then(|| (p.join(" · "), health))
}

#[cfg(test)]
mod tests {
    use super::*;
    use musubi_sdk::prelude::Health as H;

    const NVME: &str = r#"{"smart_status":{"passed":true},"temperature":{"current":37},"power_on_time":{"hours":2340},
      "nvme_smart_health_information_log":{"critical_warning":0,"available_spare":100,"available_spare_threshold":10,"percentage_used":3,"media_errors":0},
      "nvme_self_test_log":{"current_self_test_operation":{"value":0},"table":[{"self_test_result":{"value":0,"string":"Completed without error"}}]}}"#;

    const HDD: &str = r#"{"smart_status":{"passed":true},"rotation_rate":7200,"temperature":{"current":34},"power_on_time":{"hours":31200},
      "ata_smart_attributes":{"table":[{"id":5,"value":100,"raw":{"value":8}},{"id":197,"value":200,"raw":{"value":0}},{"id":198,"value":200,"raw":{"value":0}}]},
      "ata_smart_self_test_log":{"standard":{"table":[{"status":{"string":"Completed without error","passed":true}}]}}}"#;

    const SATA_SSD: &str = r#"{"smart_status":{"passed":true},"rotation_rate":0,"temperature":{"current":36},
      "ata_smart_attributes":{"table":[{"id":5,"value":100,"raw":{"value":0}},{"id":202,"value":88,"raw":{"value":12}}]}}"#;

    #[test]
    fn nvme_in_good_health() {
        let h = parse(NVME);
        assert_eq!((h.wear, h.temperature, h.hours), (Some(3), Some(37), Some(2340)));
        assert_eq!(verdict(&h), (H::Good, "En bonne santé".into()));
        assert_eq!(details(&h), "usure 3 % · 37 °C · 2\u{202f}340 h d'utilisation · dernier test réussi");
    }

    #[test]
    fn writes_and_unsafe_shutdowns() {
        let j = NVME.replace("\"media_errors\":0", "\"media_errors\":0,\"data_units_written\":38671875,\"power_cycles\":59,\"unsafe_shutdowns\":24");
        let (t, h) = usage(&parse(&j)).unwrap();
        assert_eq!(t, "19,8 To écrits · 24 arrêts brutaux sur 59 allumages · arrêts brutaux fréquents : éteignez depuis le menu plutôt qu'avec le bouton");
        assert_eq!(h, H::Neutral);
        let calm = j.replace("\"unsafe_shutdowns\":24", "\"unsafe_shutdowns\":1");
        assert_eq!(usage(&parse(&calm)).unwrap().1, H::Good);
    }

    #[test]
    fn hard_disk_with_reallocated_sectors() {
        let h = parse(HDD);
        assert_eq!(h.reallocated, Some(8));
        assert_eq!(h.wear, None, "pas d'usure pour un disque dur");
        assert_eq!(verdict(&h), (H::Warning, "À surveiller : 8 secteurs remplacés".into()));
    }

    #[test]
    fn sata_ssd_wear_and_failures() {
        assert_eq!(parse(SATA_SSD).wear, Some(12));
        let failing = NVME.replace("\"passed\":true", "\"passed\":false");
        assert_eq!(verdict(&parse(&failing)).0, H::Error);
        let pending = HDD.replace("\"raw\":{\"value\":0}},{\"id\":198", "\"raw\":{\"value\":3}},{\"id\":198");
        assert_eq!(verdict(&parse(&pending)).0, H::Error);
        assert_eq!(verdict(&parse("{}")).0, H::Neutral, "SMART illisible");
    }
}

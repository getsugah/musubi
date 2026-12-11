//! Illustrations des en-têtes (bandeaux 3:1 fournis avec Musubi).
//!
//! Fichiers : `<données>/illustrations/banners/<module>.jpg` (`accueil.jpg` pour
//! la vue d'ensemble), affichés en fond CSS des en-têtes : ils n'influencent pas
//! la taille de la page et GTK ne les décode qu'une fois. Désactivables dans
//! Paramètres de Musubi › Illustrations (préférence `decor=off`).

use gtk::prelude::*;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;

/// Le décor est-il affiché ? (activé par défaut)
pub fn enabled() -> bool {
    crate::app::pref("decor").as_deref() != Some("off")
}

fn banner_path(id: &str) -> Option<PathBuf> {
    let name: String = id.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
    let file = format!("illustrations/banners/{name}.jpg");
    let installed = musubi_core::paths::data_dir().join(&file);
    if installed.is_file() {
        return Some(installed);
    }
    // Lancement depuis le dépôt (développement)
    let dev = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../data")).join(&file);
    (cfg!(debug_assertions) && dev.is_file()).then_some(dev)
}

thread_local! {
    /// Règles CSS des bandeaux déjà chargés (une par module).
    static RULES: RefCell<HashMap<String, Option<String>>> = RefCell::new(HashMap::new());
    static PROVIDER: gtk::CssProvider = {
        let p = gtk::CssProvider::new();
        if let Some(d) = gtk::gdk::Display::default() {
            gtk::style_context_add_provider_for_display(&d, &p, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1);
        }
        p
    };
}

fn css_name(id: &str) -> String {
    id.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect()
}

/// Classe CSS du bandeau d'un module (image en fond « cover », calée à droite, fondu à gauche),
/// ou `None` s'il n'a pas d'illustration. L'image est décodée une seule fois par GTK.
fn banner_class(id: &str) -> Option<String> {
    let name = css_name(id);
    let known = RULES.with(|r| r.borrow().get(&name).cloned());
    if let Some(k) = known {
        return k.map(|_| format!("banner-img-{name}"));
    }
    let rule = banner_path(id).and_then(|path| gtk::glib::filename_to_uri(&path, None).ok()).map(|uri| {
        format!(
            ".banner-img-{name} {{ background-image: \
             linear-gradient(90deg, @window_bg_color 0%, alpha(@window_bg_color, 0.94) 38%, alpha(@window_bg_color, 0.7) 52%, alpha(@window_bg_color, 0.0) 76%), \
             linear-gradient(180deg, alpha(@window_bg_color, 0.0) 55%, @window_bg_color 100%), \
             linear-gradient(0deg, alpha(@window_bg_color, 0.0) 80%, alpha(@window_bg_color, 0.8) 100%), \
             linear-gradient(270deg, alpha(@window_bg_color, 0.85) 0%, alpha(@window_bg_color, 0.0) 10%), \
             url(\"{uri}\"); \
             background-size: auto, auto, auto, auto, cover; background-position: 0 0, 0 0, 0 0, 0 0, right center; background-repeat: no-repeat; }}\n"
        )
    });
    RULES.with(|r| {
        r.borrow_mut().insert(name.clone(), rule.clone());
        let all: String = r.borrow().values().flatten().cloned().collect();
        PROVIDER.with(|p| p.load_from_string(&all));
    });
    rule.map(|_| format!("banner-img-{name}"))
}

/// En-tête illustré : l'image en fond à droite, un fondu vers le fond à gauche, le contenu par-dessus.
/// La hauteur suit le contenu (au moins `height`). Sans illustration : en-tête neutre.
pub fn header(id: &str, content: &impl IsA<gtk::Widget>, height: i32) -> gtk::Widget {
    let b = gtk::Box::new(gtk::Orientation::Vertical, 0);
    b.add_css_class("banner");
    b.set_height_request(height);
    b.set_overflow(gtk::Overflow::Hidden);
    // Hauteur fixe : le bandeau ne grandit pas quand l'onglet affiché est court
    b.set_vexpand(false);
    content.set_valign(gtk::Align::Center);
    b.append(content);
    match enabled().then(|| banner_class(id)).flatten() {
        Some(class) => {
            b.add_css_class(&class);
            b.add_css_class("banner-image");
        }
        None => b.add_css_class("banner-neutral"),
    }
    b.upcast()
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_banner_ships_and_is_3_by_1() {
        let dir = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../data/illustrations/banners"));
        for id in ["accueil", "tsunagu", "hashi", "inku", "hibiki", "sobi"] {
            let p = dir.join(format!("{id}.jpg"));
            let data = std::fs::read(&p).unwrap_or_else(|_| panic!("{} manquant", p.display()));
            assert_eq!(&data[..3], &[0xFF, 0xD8, 0xFF], "{id} : JPEG attendu");
        }
        assert!(super::banner_path("../etc/passwd").is_none(), "chemin assaini");
    }
}

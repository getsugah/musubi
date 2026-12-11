//! Composants visuels communs : tuiles, bandeaux, pastilles, cartes.

use adw::prelude::*;
use musubi_core::manifest::ModuleManifest;
use musubi_core::schema::Health;

/// Couleur `#rrggbb` validée (protège la feuille de style générée).
pub fn safe_color(c: &str) -> &str {
    let ok = c.len() == 7 && c.starts_with('#') && c[1..].chars().all(|x| x.is_ascii_hexdigit());
    if ok { c } else { "#6c6c80" }
}

fn darker(c: &str, f: f32) -> String {
    let c = safe_color(c);
    let p = |i: usize| (u8::from_str_radix(&c[i..i + 2], 16).unwrap_or(100) as f32 * f) as u8;
    format!("#{:02x}{:02x}{:02x}", p(1), p(3), p(5))
}

/// Règles de couleur propres à chaque module.
pub fn module_css(modules: &[ModuleManifest]) -> String {
    let mut css = String::new();
    for m in modules {
        let id: String = m.id.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
        let c = safe_color(&m.color);
        let d = darker(c, 0.62);
        css.push_str(&format!(
            ".mod-{id}.tile {{ background-image: linear-gradient(135deg, {c}, {d}); }}\n\
             .mod-{id}.hero {{ background-image: linear-gradient(120deg, {c} 0%, {d} 100%); }}\n\
             .mod-{id}.musubi-card.accent {{ border-top-color: {c}; }}\n\
             .mod-{id}.accent-text {{ color: {c}; }}\n\
             .mod-{id}.badge {{ background-color: alpha({c}, 0.22); color: mix({c}, white, 0.45); }}\n\
             .mod-{id}.side-item.selected {{ background-image: linear-gradient(90deg, alpha({c}, 0.55), alpha({c}, 0.18)); box-shadow: inset 0 0 0 1px alpha({c}, 0.5); }}\n\
             .mod-{id}.ov-quick.on {{ background-color: alpha({c}, 0.16); box-shadow: inset 0 0 0 1px alpha({c}, 0.45); }}\n"
        ));
    }
    css
}

/// Pastille ronde teintée de la couleur du module, icône colorée (cartes, raccourcis).
pub fn badge(icon: &str, color_class: &str) -> gtk::Widget {
    let img = gtk::Image::from_icon_name(icon);
    img.set_pixel_size(18);
    let b = gtk::Box::new(gtk::Orientation::Vertical, 0);
    img.set_vexpand(true);
    img.set_valign(gtk::Align::Center);
    b.append(&img);
    b.set_valign(gtk::Align::Center);
    b.set_halign(gtk::Align::Center);
    b.add_css_class("badge");
    b.add_css_class(color_class);
    b.upcast()
}

/// Libellé court, sur une ligne (titres, noms).
pub fn label(text: &str, classes: &[&str]) -> gtk::Label {
    let l = gtk::Label::builder().label(text).xalign(0.0).build();
    for c in classes {
        l.add_css_class(c);
    }
    l
}

/// Paragraphe : texte long, renvoyé à la ligne entre les mots.
pub fn para(text: &str, classes: &[&str]) -> gtk::Label {
    let l = label(text, classes);
    l.set_wrap(true);
    l.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    l
}

/// Tuile carrée colorée avec une icône symbolique blanche.
pub fn tile(icon: &str, color_class: &str, size: &str) -> gtk::Widget {
    let img = gtk::Image::from_icon_name(icon);
    img.set_pixel_size(match size {
        "big" => 40,
        "medium" => 24,
        _ => 17,
    });
    let b = gtk::Box::new(gtk::Orientation::Vertical, 0);
    b.set_valign(gtk::Align::Center);
    b.set_halign(gtk::Align::Center);
    img.set_vexpand(true);
    img.set_valign(gtk::Align::Center);
    b.append(&img);
    // L'image s'étend dans la tuile, mais la tuile ne doit pas étirer son parent
    b.set_vexpand(false);
    b.set_hexpand(false);
    b.add_css_class("tile");
    b.add_css_class(color_class);
    if !size.is_empty() {
        b.add_css_class(size);
    }
    b.upcast()
}

pub fn module_tile(m: &ModuleManifest, size: &str) -> gtk::Widget {
    tile(&m.icon, &format!("mod-{}", m.id), size)
}

pub fn chip(text: &str, health: Health) -> gtk::Label {
    let l = gtk::Label::new(Some(text));
    l.add_css_class("chip");
    match health {
        Health::Good => l.add_css_class("good"),
        Health::Warning => l.add_css_class("warning"),
        Health::Error => l.add_css_class("error"),
        Health::Neutral => {}
    }
    l.set_valign(gtk::Align::Center);
    l
}

/// Bandeau d'en-tête coloré (module ou accueil).
pub struct Hero {
    pub root: gtk::Box,
    pub chips: gtk::Box,
}

pub fn hero(icon: gtk::Widget, title: &str, subtitle: &str, text: &str, kanji: Option<&str>, class: &str) -> Hero {
    let root = gtk::Box::new(gtk::Orientation::Horizontal, 20);
    root.add_css_class("hero");
    root.add_css_class(class);
    root.append(&icon);
    let col = gtk::Box::new(gtk::Orientation::Vertical, 4);
    col.set_hexpand(true);
    col.set_valign(gtk::Align::Center);
    col.append(&label(title, &["hero-title"]));
    if !subtitle.is_empty() {
        col.append(&para(subtitle, &["hero-subtitle"]));
    }
    if !text.is_empty() {
        let t = para(text, &["hero-text"]);
        // Reste dans la partie lisible du bandeau (à gauche)
        t.set_max_width_chars(50);
        t.set_halign(gtk::Align::Start);
        col.append(&t);
    }
    let chips = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    chips.set_margin_top(6);
    col.append(&chips);
    root.append(&col);
    if let Some(k) = kanji {
        let kl = gtk::Label::new(Some(k));
        kl.add_css_class("hero-kanji");
        kl.set_valign(gtk::Align::Center);
        root.append(&kl);
    }
    Hero { root, chips }
}

pub fn module_hero(m: &ModuleManifest) -> Hero {
    let class = format!("mod-{}", m.id);
    let text = m.description.as_deref().unwrap_or(&m.summary);
    let inner = hero(module_tile(m, "big"), &m.name, &m.title, text, m.kanji.as_deref(), &class);
    // Illustration du module en fond (ou en-tête neutre), contenu par-dessus
    inner.root.remove_css_class("hero");
    inner.root.remove_css_class(&class);
    inner.root.add_css_class("hero-on-banner");
    let outer = gtk::Box::new(gtk::Orientation::Vertical, 0);
    outer.append(&crate::illustrations::header(&m.id, &inner.root, 150));
    Hero { root: outer, chips: inner.chips }
}

/// Icône d'état devant une ligne.
pub fn health_icon(h: Health) -> Option<gtk::Image> {
    let (icon, class) = match h {
        Health::Good => ("object-select-symbolic", "health-good"),
        Health::Warning => ("dialog-warning-symbolic", "health-warning"),
        Health::Error => ("dialog-error-symbolic", "health-error"),
        Health::Neutral => return None,
    };
    let i = gtk::Image::from_icon_name(icon);
    i.add_css_class(class);
    Some(i)
}

/// Contenu de page centré, défilant.
pub fn page_scroller(content: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    let clamp = adw::Clamp::builder().maximum_size(920).tightening_threshold(640).child(content).build();
    clamp.set_margin_top(18);
    clamp.set_margin_bottom(28);
    clamp.set_margin_start(16);
    clamp.set_margin_end(16);
    gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(&clamp).build()
}

pub fn loading(text: &str) -> gtk::Widget {
    let b = gtk::Box::new(gtk::Orientation::Vertical, 12);
    b.set_valign(gtk::Align::Center);
    b.set_halign(gtk::Align::Center);
    b.set_margin_top(48);
    b.set_margin_bottom(48);
    let sp = gtk::Spinner::new();
    sp.set_size_request(32, 32);
    sp.start();
    b.append(&sp);
    b.append(&gtk::Label::new(Some(text)));
    b.upcast()
}

pub fn error_page(title: &str, text: &str) -> gtk::Widget {
    adw::StatusPage::builder().icon_name("dialog-warning-symbolic").title(title).description(text).vexpand(true).build().upcast()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_are_sanitized() {
        assert_eq!(safe_color("#2f7fd8"), "#2f7fd8");
        assert_eq!(safe_color("red; } * {"), "#6c6c80");
        assert_eq!(darker("#ffffff", 0.5), "#7f7f7f");
    }
}

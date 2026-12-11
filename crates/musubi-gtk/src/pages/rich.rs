//! Blocs des pages riches de modules : bandeau illustré, onglets à icônes,
//! cartes lumineuses, chiffre clé, commande à copier, boutons en contour,
//! barre d'information.

use crate::illustrations;
use crate::widgets;
use adw::prelude::*;
use musubi_core::manifest::ModuleManifest;
use musubi_core::schema::Health;

pub struct Hero {
    pub root: gtk::Widget,
    pub pill: gtk::Box,
    pub pill_dot: gtk::Box,
    pub pill_title: gtk::Label,
    pub pill_sub: gtk::Label,
}

/// Bandeau : grande tuile du module, nom + kanji, description, état à droite ; Fuji en fond.
pub fn hero(m: &ModuleManifest, description: &str) -> Hero {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 18);
    row.set_margin_start(20);
    row.set_margin_end(20);
    row.set_valign(gtk::Align::Center);
    row.append(&widgets::module_tile(m, "big"));
    let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
    text.set_valign(gtk::Align::Center);
    text.set_hexpand(true);
    let title = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    title.append(&widgets::label(&m.name, &["rich-title"]));
    if let Some(k) = &m.kanji {
        title.append(&widgets::label(k, &["rich-kanji"]));
    }
    text.append(&title);
    let d = widgets::para(description, &["rich-desc"]);
    d.set_max_width_chars(50);
    text.append(&d);
    row.append(&text);

    let pill = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    pill.add_css_class("rich-pill");
    pill.set_valign(gtk::Align::Center);
    let pill_dot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    pill_dot.add_css_class("rich-pill-dot");
    pill_dot.set_valign(gtk::Align::Center);
    pill.append(&pill_dot);
    let pt = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let pill_title = widgets::label("…", &["rich-pill-title"]);
    let pill_sub = widgets::label("", &["ov-line-sub"]);
    pill_sub.set_ellipsize(gtk::pango::EllipsizeMode::End);
    pill_sub.set_max_width_chars(30);
    pt.append(&pill_title);
    pt.append(&pill_sub);
    pill.append(&pt);
    pill.set_visible(false);
    row.append(&pill);
    let root = illustrations::header(&m.id, &row, 150);
    root.add_css_class("rich-hero");
    Hero { root, pill, pill_dot, pill_title, pill_sub }
}

impl Hero {
    pub fn set_status(&self, h: Health, title: &str, sub: &str) {
        self.pill.set_visible(true);
        for c in ["good", "warning", "error"] {
            self.pill_dot.remove_css_class(c);
        }
        self.pill_dot.add_css_class(match h {
            Health::Error => "error",
            Health::Warning => "warning",
            _ => "good",
        });
        self.pill_title.set_text(title);
        self.pill_sub.set_text(sub);
    }
}

/// Largeur offerte par la fenêtre à un widget : celle de la zone qui défile autour de lui,
/// moins les marges. Ne dépend pas du contenu (sinon il ne pourrait jamais rétrécir).
pub fn available_width(w: &impl IsA<gtk::Widget>, margins: i32) -> i32 {
    w.ancestor(gtk::ScrolledWindow::static_type()).map(|s| s.width() - margins).filter(|v| *v > 0).unwrap_or(0)
}

/// Cartes sur deux colonnes si la fenêtre est assez large, une sinon ; suit le redimensionnement.
pub fn responsive_columns(fb: &gtk::FlowBox, threshold: i32) {
    fb.set_valign(gtk::Align::Start);
    let set = move |fb: &gtk::FlowBox| {
        let w = available_width(fb, 32);
        let per = if w == 0 || w >= threshold { 2 } else { 1 };
        if fb.min_children_per_line() != per {
            fb.set_min_children_per_line(per);
        }
    };
    set(fb);
    let wf = fb.downgrade();
    gtk::glib::timeout_add_local(std::time::Duration::from_millis(300), move || {
        let Some(fb) = wf.upgrade() else { return gtk::glib::ControlFlow::Break };
        set(&fb);
        gtk::glib::ControlFlow::Continue
    });
}

/// Onglets à icônes, sur toute la largeur.
pub fn tabs(list: &[(&str, &str)]) -> (gtk::Box, Vec<gtk::ToggleButton>) {
    let bx = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    bx.add_css_class("rich-tabs");
    let mut out: Vec<gtk::ToggleButton> = Vec::new();
    for (icon, label) in list {
        let c = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        c.set_halign(gtk::Align::Center);
        c.append(&gtk::Image::from_icon_name(icon));
        let l = widgets::label(label, &[]);
        l.set_ellipsize(gtk::pango::EllipsizeMode::End);
        c.append(&l);
        let b = gtk::ToggleButton::builder().child(&c).hexpand(true).build();
        b.add_css_class("rich-tab");
        if let Some(first) = out.first() {
            b.set_group(Some(first));
        }
        bx.append(&b);
        out.push(b);
    }
    if let Some(f) = out.first() {
        f.set_active(true);
    }
    (bx, out)
}

/// Carte lumineuse : icône, titre, sous-titre, puis le corps.
pub fn card(icon: &str, title: &str, sub: &str) -> (gtk::Box, gtk::Box) {
    let card = gtk::Box::new(gtk::Orientation::Vertical, 10);
    card.add_css_class("rich-card");
    let head = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    let i = gtk::Image::from_icon_name(icon);
    i.set_pixel_size(30);
    i.add_css_class("rich-card-icon");
    head.append(&i);
    let t = gtk::Box::new(gtk::Orientation::Vertical, 0);
    t.set_hexpand(true);
    t.append(&widgets::label(title, &["rich-card-title"]));
    if !sub.is_empty() {
        t.append(&widgets::para(sub, &["ov-card-sub"]));
    }
    head.append(&t);
    card.append(&head);
    let body = gtk::Box::new(gtk::Orientation::Vertical, 8);
    card.append(&body);
    (card, body)
}

/// Ajoute un widget à droite de l'en-tête d'une carte (lien « Ouvrir un dossier… »).
pub fn card_head_end(card: &gtk::Box, w: &impl IsA<gtk::Widget>) {
    if let Some(head) = card.first_child().and_then(|h| h.downcast::<gtk::Box>().ok()) {
        w.set_valign(gtk::Align::Center);
        head.append(w);
    }
}

pub fn rows() -> gtk::Box {
    let b = gtk::Box::new(gtk::Orientation::Vertical, 0);
    b.add_css_class("ov-rows");
    b
}

/// Champ de commande en police fixe, avec bouton « Copier ».
pub fn command(cmd: &str) -> gtk::Box {
    let bx = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    bx.add_css_class("rich-cmd");
    let l = widgets::label(cmd, &["rich-cmd-text"]);
    l.set_hexpand(true);
    l.set_selectable(true);
    l.set_ellipsize(gtk::pango::EllipsizeMode::End);
    bx.append(&l);
    let b = gtk::Button::from_icon_name("edit-copy-symbolic");
    b.set_tooltip_text(Some("Copier"));
    b.add_css_class("flat");
    let text = cmd.to_string();
    b.connect_clicked(move |b| {
        b.clipboard().set_text(&text);
        b.set_icon_name("object-select-symbolic");
    });
    bx.append(&b);
    bx
}

/// Bouton en contour, sur toute la largeur.
pub fn outline(icon: &str, label: &str) -> gtk::Button {
    let c = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    c.set_halign(gtk::Align::Center);
    c.append(&gtk::Image::from_icon_name(icon));
    c.append(&gtk::Label::new(Some(label)));
    let b = gtk::Button::builder().child(&c).build();
    b.add_css_class("rich-outline");
    b
}

/// Barre d'information en bas de page.
pub fn info_bar(text: &str, action: &str) -> (gtk::Box, gtk::Button) {
    let bx = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    bx.add_css_class("rich-info");
    bx.append(&gtk::Image::from_icon_name("dialog-information-symbolic"));
    let l = widgets::para(text, &[]);
    l.set_hexpand(true);
    bx.append(&l);
    let c = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    c.append(&gtk::Label::new(Some(action)));
    c.append(&gtk::Image::from_icon_name("adw-external-link-symbolic"));
    let b = gtk::Button::builder().child(&c).build();
    b.add_css_class("flat");
    bx.append(&b);
    (bx, b)
}

/// Ouvre un panneau des réglages du bureau (réseau, écrans…), si le bureau est connu.
pub fn open_desktop_panel(gnome: &str, kde: &str) {
    let d = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default().to_lowercase();
    let (prog, arg) = if d.contains("kde") { ("systemsettings", kde) } else { ("gnome-control-center", gnome) };
    let _ = std::process::Command::new(prog).arg(arg).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn();
}

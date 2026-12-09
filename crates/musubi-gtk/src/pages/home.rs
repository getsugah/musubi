//! Accueil en panneau (à la YaST / Drakconf) : grille d'icônes par catégorie.

use crate::app::{App, Route};
use crate::widgets;
use adw::prelude::*;
use gtk::glib;
use musubi_core::manifest::{self, ModuleManifest};
use musubi_core::schema::Health;
use musubi_core::system::{SystemInfo, human_bytes, human_duration};
use std::rc::Rc;

/// Une tuile de la grille : grosse icône, intitulé clair, nom du module en petit.
fn tile_button(name: &str, icon: gtk::Widget, title: &str, sub: &str, tooltip: &str) -> gtk::Button {
    let col = gtk::Box::new(gtk::Orientation::Vertical, 6);
    icon.set_halign(gtk::Align::Center);
    col.append(&icon);
    let t = widgets::para(title, &["tile-title"]);
    t.set_xalign(0.5);
    t.set_justify(gtk::Justification::Center);
    t.set_max_width_chars(14);
    t.set_width_chars(14);
    t.set_lines(2);
    col.append(&t);
    if !sub.is_empty() {
        let s = widgets::label(sub, &["tile-sub"]);
        s.set_xalign(0.5);
        col.append(&s);
    }
    let b = gtk::Button::builder().child(&col).tooltip_text(tooltip).build();
    b.set_widget_name(name);
    b.add_css_class("flat");
    b.add_css_class("home-tile");
    b.set_valign(gtk::Align::Start);
    b
}

/// Blocs de catégories rangés côte à côte : tout tient à l'écran sans défiler.
fn blocks() -> gtk::FlowBox {
    gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .homogeneous(false)
        .min_children_per_line(1)
        .max_children_per_line(8)
        .column_spacing(22)
        .row_spacing(10)
        .valign(gtk::Align::Start)
        .build()
}

pub fn build(app: &Rc<App>) -> gtk::Widget {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 14);
    let logo = gtk::Image::from_icon_name("org.musubi.Musubi");
    logo.set_pixel_size(64);
    let hero = widgets::hero(logo.upcast(), "Bonjour !", "", "Choisissez ce que vous voulez régler.", Some("結"), "hero-musubi");
    hero.root.add_css_class("hero-compact");
    root.append(&hero.root);

    if !app.client.connected() {
        let banner = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        banner.add_css_class("offline-banner");
        banner.append(&gtk::Image::from_icon_name("dialog-warning-symbolic"));
        banner.append(&widgets::para(
            &format!("Le moteur système de Musubi est injoignable : consultation seule. {}", app.client.daemon_error().unwrap_or_default()),
            &[],
        ));
        root.append(&banner);
    }

    // Alertes (remplies quand l'état est connu)
    let alerts = gtk::Box::new(gtk::Orientation::Vertical, 6);
    root.append(&alerts);

    // Grille par catégorie
    let mut mods = app.visible_modules();
    manifest::sort_manifests(&mut mods);
    let mut cats: Vec<String> = mods.iter().map(|m| m.category.clone()).collect();
    cats.dedup();
    if !cats.iter().any(|c| c == "system") {
        cats.push("system".into());
        cats.sort_by_key(|c| manifest::category_rank(c));
    }
    let all = blocks();
    for cat in cats {
        let block = gtk::Box::new(gtk::Orientation::Vertical, 4);
        block.add_css_class("grid-block");
        block.append(&widgets::label(&manifest::category_label(&cat).to_uppercase(), &["grid-category"]));
        let g = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        if cat == "system" {
            let me = Rc::downgrade(app);
            let b = tile_button("tuile-ordinateur", widgets::tile("computer-symbolic", "tile-musubi", "big"), "Cet ordinateur", "Matériel et système", "Processeur, mémoire, disques, carte graphique");
            b.connect_clicked(move |_| {
                if let Some(a) = me.upgrade() {
                    a.navigate(Route::Machine);
                }
            });
            g.append(&b);
        }
        for m in mods.iter().filter(|m| m.category == cat) {
            g.append(&module_tile(app, m));
        }
        block.append(&g);
        all.insert(&block, -1);
    }
    root.append(&all);

    let more = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    more.set_halign(gtk::Align::Center);
    more.set_margin_top(6);
    for (label, route) in [("Profils d'utilisation", Route::Profiles), ("Historique des modifications", Route::History)] {
        let b = gtk::Button::builder().label(label).build();
        b.add_css_class("pill");
        let me = Rc::downgrade(app);
        b.connect_clicked(move |_| {
            if let Some(a) = me.upgrade() {
                a.navigate(route.clone());
            }
        });
        more.append(&b);
    }
    root.append(&more);

    // État : système, santé (Mamori), sauvegarde (Kaeru)
    let app_c = app.clone();
    let hero_text = hero.chips.clone();
    glib::spawn_future_local(async move {
        let info = app_c.system_info().await;
        hero_text.append(&widgets::chip(&format!("{} · {}", info.hostname, info.os.pretty_name), Health::Neutral));
        let mut problems = 0;
        if let Some(m) = app_c.manifest("mamori")
            && let Ok(st) = app_c.client.state(&m).await {
                for (id, label) in [("failed", "Services en échec"), ("disk", "Espace disque")] {
                    let Some(i) = st.items.get(id) else { continue };
                    if matches!(i.health, Health::Warning | Health::Error) {
                        problems += 1;
                        let text = format!("{label} : {}", i.detail.clone().unwrap_or_else(|| musubi_core::protocol::display_value(&i.value)));
                        alerts.append(&alert_row(&app_c, &text, i.health, "mamori"));
                    }
                }
            }
        if let Some(m) = app_c.manifest("kaeru")
            && let Ok(st) = app_c.client.state(&m).await
                && let Some(i) = st.items.get("last").filter(|i| matches!(i.health, Health::Warning | Health::Error)) {
                    problems += 1;
                    let text = format!("Sauvegarde : {}", i.detail.clone().unwrap_or_else(|| musubi_core::protocol::display_value(&i.value)));
                    alerts.append(&alert_row(&app_c, &text, i.health, "kaeru"));
                }
        hero_text.append(&if problems == 0 {
            widgets::chip("Tout va bien", Health::Good)
        } else {
            widgets::chip(&format!("{problems} point(s) à regarder"), Health::Warning)
        });
    });

    widgets::page_scroller(&root).upcast()
}

fn alert_row(app: &Rc<App>, text: &str, health: Health, module: &str) -> gtk::Widget {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    row.add_css_class("home-alert");
    if health == Health::Error {
        row.add_css_class("error");
    }
    if let Some(i) = widgets::health_icon(health) {
        row.append(&i);
    }
    let l = widgets::para(text, &[]);
    l.set_hexpand(true);
    row.append(&l);
    let b = gtk::Button::builder().label("Voir").valign(gtk::Align::Center).build();
    let me = Rc::downgrade(app);
    let id = module.to_string();
    b.connect_clicked(move |_| {
        if let Some(a) = me.upgrade() {
            a.navigate(Route::Module(id.clone()));
        }
    });
    row.append(&b);
    row.upcast()
}

fn module_tile(app: &Rc<App>, m: &ModuleManifest) -> gtk::Widget {
    let b = tile_button(&format!("tuile-{}", m.id), widgets::module_tile(m, "big"), &m.title, &m.name, &m.summary);
    let me = Rc::downgrade(app);
    let id = m.id.clone();
    b.connect_clicked(move |_| {
        crate::app::debug(&format!("accueil : tuile « {id} » cliquée"));
        if let Some(a) = me.upgrade() {
            a.navigate(Route::Module(id.clone()));
        }
    });
    b.upcast()
}

/* ───────────── Cet ordinateur ───────────── */

pub fn machine_page(app: &Rc<App>) -> gtk::Widget {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 22);
    let hero = widgets::hero(
        widgets::tile("computer-symbolic", "tile-musubi", "big"),
        "Cet ordinateur",
        "Matériel et système",
        "Ce que Musubi a détecté : utile pour demander de l'aide ou vérifier une pièce.",
        Some("機"),
        "hero-musubi",
    );
    root.append(&hero.root);
    let body = adw::Bin::new();
    body.set_child(Some(&widgets::loading("Détection du matériel…")));
    root.append(&body);
    let app_c = app.clone();
    glib::spawn_future_local(async move {
        let info = app_c.system_info().await;
        body.set_child(Some(&machine_cards(&app_c, &info)));
    });
    widgets::page_scroller(&root).upcast()
}

fn kv(grid: &gtk::Grid, row: i32, k: &str, v: &str) {
    let kl = widgets::label(k, &["card-label"]);
    kl.set_valign(gtk::Align::Start);
    let vl = widgets::para(v, &["card-value"]);
    vl.set_selectable(true);
    vl.set_hexpand(true);
    grid.attach(&kl, 0, row, 1, 1);
    grid.attach(&vl, 1, row, 1, 1);
}

fn card(title: &str, icon: &str) -> (gtk::Box, gtk::Grid) {
    let c = gtk::Box::new(gtk::Orientation::Vertical, 12);
    c.add_css_class("musubi-card");
    c.add_css_class("home-card");
    c.set_hexpand(true);
    let h = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    h.append(&widgets::tile(icon, "tile-musubi", "medium"));
    h.append(&widgets::label(title, &["card-title"]));
    c.append(&h);
    let g = gtk::Grid::builder().column_spacing(14).row_spacing(6).build();
    c.append(&g);
    (c, g)
}

fn machine_cards(app: &Rc<App>, s: &SystemInfo) -> gtk::Widget {
    let flow = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .homogeneous(true)
        .min_children_per_line(1)
        .max_children_per_line(2)
        .column_spacing(14)
        .row_spacing(14)
        .build();

    let (c, g) = card("Cet ordinateur", "computer-symbolic");
    let mut r = 0;
    let mut add = |k: &str, v: &str| {
        kv(&g, r, k, v);
        r += 1;
    };
    add("Nom", &s.hostname);
    if let (Some(v), Some(p)) = (&s.vendor, &s.product) {
        add("Modèle", &format!("{v} {p}"));
    }
    add("Type", s.form_factor_label());
    add("Système", &s.os.pretty_name);
    add("Noyau", &s.kernel);
    add("Allumé depuis", &human_duration(s.uptime_seconds));
    flow.insert(&c, -1);

    let (c, g) = card("Matériel", "applications-engineering-symbolic");
    let mut r = 0;
    let mut add = |k: &str, v: &str| {
        kv(&g, r, k, v);
        r += 1;
    };
    add("Processeur", &format!("{} · {} fils", s.cpu, s.cpu_threads));
    add("Mémoire", &format!("{} ({} disponibles)", human_bytes(s.memory_bytes), human_bytes(s.memory_available_bytes)));
    for gpu in &s.gpus {
        add("Graphique", &format!("{} {}", gpu.vendor, gpu.name));
    }
    for d in s.disks.iter().filter(|d| !d.removable) {
        add("Disque", &format!("{} {}{}", d.kind.to_uppercase(), human_bytes(d.size_bytes), d.model.as_ref().map(|m| format!(" · {m}")).unwrap_or_default()));
    }
    flow.insert(&c, -1);

    let (c, g) = card("Environnement", "preferences-desktop-display-symbolic");
    let mut r = 0;
    let mut add = |k: &str, v: &str| {
        kv(&g, r, k, v);
        r += 1;
    };
    add("Bureau", s.current_desktop.as_deref().unwrap_or("—"));
    add("Session", s.session_type.as_deref().map(|t| if t == "wayland" { "Wayland" } else if t == "x11" { "X11" } else { t }).unwrap_or("—"));
    add("Famille", s.family().label());
    add("Paquets", &format!("{}{}{}", s.package_manager().label(), if s.flatpak { " · Flatpak" } else { "" }, if s.immutable { " · système immuable" } else { "" }));
    add("Démarrage", if s.uefi { "UEFI" } else { "BIOS" });
    flow.insert(&c, -1);

    if let Some(m) = app.manifest("mamori") {
        let (c, g) = card("Santé", "security-high-symbolic");
        kv(&g, 0, "État", "Analyse…");
        flow.insert(&c, -1);
        let app = app.clone();
        glib::spawn_future_local(async move {
            while let Some(ch) = g.first_child() {
                g.remove(&ch);
            }
            match app.client.state(&m).await {
                Ok(st) => {
                    let mut r = 0;
                    for (id, title) in [("disk", "Espace disque"), ("failed", "Services"), ("memory", "Mémoire")] {
                        let Some(i) = st.items.get(id) else { continue };
                        let text = match id {
                            "failed" => i.detail.clone().unwrap_or_else(|| "Aucun service en échec".into()),
                            _ => musubi_core::protocol::display_value(&i.value),
                        };
                        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                        if let Some(ic) = widgets::health_icon(i.health) {
                            row.append(&ic);
                        }
                        row.append(&widgets::para(&text, &["card-value"]));
                        g.attach(&widgets::label(title, &["card-label"]), 0, r, 1, 1);
                        g.attach(&row, 1, r, 1, 1);
                        r += 1;
                    }
                }
                Err(e) => kv(&g, 0, "État", &e.0),
            }
        });
    }
    flow.upcast()
}

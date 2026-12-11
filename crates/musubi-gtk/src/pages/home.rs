//! Page « Cet ordinateur » : matériel et système en détail.

use crate::app::App;
use crate::widgets;
use adw::prelude::*;
use gtk::glib;
use musubi_core::system::{SystemInfo, human_bytes, human_duration};
use std::rc::Rc;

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
    add("Processeur", &format!("{} · {} threads", s.cpu, s.cpu_threads));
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

//! Gestion des modules : installer, désinstaller, afficher, masquer.

use crate::app::{App, Route};
use crate::widgets;
use adw::prelude::*;
use gtk::glib;
use musubi_client::ModuleOp;
use musubi_core::manifest::{ModuleEntry, ModuleKind, ModuleStatus};
use musubi_core::schema::Health;
use std::rc::Rc;

pub fn build(app: &Rc<App>) -> gtk::Widget {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 22);
    let hero = widgets::hero(
        widgets::tile("application-x-addon-symbolic", "tile-musubi", "big"),
        "Modules",
        "Composer son centre de contrôle",
        "Chaque module est indépendant : installez seulement ce dont vous avez besoin. Désinstaller un module ne défait pas les réglages déjà appliqués.",
        Some("組"),
        "hero-musubi",
    );
    root.append(&hero.root);
    if !app.client.connected() {
        root.append(&widgets::para("Moteur système injoignable : la gestion des modules est indisponible.", &["offline-banner"]));
    }
    let group = adw::PreferencesGroup::new();
    for e in app.modules.borrow().iter() {
        group.add(&entry_row(app, e));
    }
    root.append(&group);
    widgets::page_scroller(&root).upcast()
}

fn entry_row(app: &Rc<App>, e: &ModuleEntry) -> adw::ActionRow {
    let m = &e.manifest;
    let row = adw::ActionRow::builder().title(m.name.as_str()).subtitle(format!("{} — {}", m.title, m.summary)).use_markup(false).build();
    row.add_prefix(&widgets::module_tile(m, "medium"));
    let is_app = matches!(m.kind(), ModuleKind::App(_));
    let (text, health) = match (e.status, is_app, &e.broken, &e.app_path) {
        (ModuleStatus::Available, _, _, _) => ("Disponible", Health::Neutral),
        (ModuleStatus::Disabled, _, _, _) => ("Masqué", Health::Neutral),
        (_, _, Some(_), _) => ("En panne", Health::Error),
        (_, true, _, Some(_)) => ("Application trouvée", Health::Good),
        (_, true, _, None) => ("Application absente", Health::Warning),
        _ => ("Installé", Health::Good),
    };
    row.add_suffix(&widgets::chip(text, health));
    if let Some(b) = &e.broken {
        row.set_tooltip_text(Some(b));
    }
    let connected = app.client.connected();
    let op_button = |label: &str, op: ModuleOp, destructive: bool| {
        let b = gtk::Button::builder().label(label).valign(gtk::Align::Center).sensitive(connected).build();
        if destructive {
            b.add_css_class("destructive-action");
        }
        let app = app.clone();
        let (id, name) = (m.id.clone(), m.name.clone());
        b.connect_clicked(move |b| {
            let (app, id, name, b) = (app.clone(), id.clone(), name.clone(), b.clone());
            glib::spawn_future_local(async move {
                if op == ModuleOp::Remove
                    && !app
                        .confirm(
                            &format!("Désinstaller {name} ?"),
                            "Le module disparaît de Musubi. Les réglages qu'il a appliqués restent en place ; vous pourrez le réinstaller depuis cette page.",
                            "Désinstaller",
                            true,
                        )
                        .await
                {
                    return;
                }
                b.set_sensitive(false);
                let o = match app.client.module_op(&id, op).await {
                    Ok(o) => o,
                    Err(e) => musubi_core::Outcome::failure(e.0, None),
                };
                app.report(&o);
                app.schemas.borrow_mut().remove(&id);
                app.reload_modules().await;
                app.navigate(Route::Modules);
            });
        });
        b
    };
    match e.status {
        ModuleStatus::Available => row.add_suffix(&op_button("Installer", ModuleOp::Install, false)),
        ModuleStatus::Disabled => row.add_suffix(&op_button("Afficher", ModuleOp::Enable, false)),
        ModuleStatus::Installed => {
            row.add_suffix(&op_button("Masquer", ModuleOp::Disable, false));
            if e.reinstallable {
                row.add_suffix(&op_button("Désinstaller", ModuleOp::Remove, true));
            }
        }
    }
    row
}

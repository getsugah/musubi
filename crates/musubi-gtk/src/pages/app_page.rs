//! Page d'une application intégrée (GameShift, Hashi…).

use crate::app::App;
use crate::widgets;
use adw::prelude::*;
use musubi_core::manifest::{ModuleEntry, ModuleKind};
use musubi_core::schema::Health;
use std::rc::Rc;

pub fn build(app: &Rc<App>, e: &ModuleEntry) -> gtk::Widget {
    let m = &e.manifest;
    let root = gtk::Box::new(gtk::Orientation::Vertical, 22);
    let hero = widgets::module_hero(m);
    hero.chips.append(&widgets::chip("Application intégrée", Health::Neutral));
    match &e.app_path {
        Some(_) => hero.chips.append(&widgets::chip("Installée", Health::Good)),
        None => hero.chips.append(&widgets::chip("Non trouvée", Health::Warning)),
    }
    root.append(&hero.root);

    let group = adw::PreferencesGroup::new();
    let row = adw::ActionRow::builder().title(m.name.as_str()).use_markup(false).build();
    let ModuleKind::App(spec) = m.kind() else { return root.upcast() };
    match &e.app_path {
        Some(path) => {
            row.set_subtitle(path);
            let b = gtk::Button::builder().label("Ouvrir").valign(gtk::Align::Center).build();
            b.add_css_class("suggested-action");
            b.add_css_class("pill");
            let path = path.clone();
            let me = Rc::downgrade(app);
            let name = m.name.clone();
            b.connect_clicked(move |_| {
                let Some(a) = me.upgrade() else { return };
                match musubi_client::launch_app(&path) {
                    Ok(()) => a.toast(&format!("{name} démarre…")),
                    Err(e) => a.toast(&e.0),
                }
            });
            row.add_suffix(&b);
        }
        None => {
            row.set_subtitle(spec.install_hint.as_deref().unwrap_or("Application introuvable sur cet ordinateur."));
            if let Some(i) = widgets::health_icon(Health::Warning) {
                row.add_prefix(&i);
            }
        }
    }
    group.add(&row);
    if let Some(home) = &spec.homepage {
        let r = adw::ActionRow::builder().title("Site du projet").subtitle(home.as_str()).use_markup(false).build();
        group.add(&r);
    }
    root.append(&group);
    let note = widgets::para(
        &format!("{} est une application autonome : elle s'ouvre dans sa propre fenêtre. Musubi la trouve dans le PATH ou dans ~/Applications.", m.name),
        &["dim-label"],
    );
    root.append(&note);
    widgets::page_scroller(&root).upcast()
}

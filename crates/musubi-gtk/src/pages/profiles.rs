//! Profils d'utilisation : plusieurs réglages appliqués en une fois.

use crate::app::App;
use crate::widgets;
use adw::prelude::*;
use gtk::glib;
use musubi_core::profile::Profile;
use musubi_core::protocol::display_value;
use std::rc::Rc;

pub fn build(app: &Rc<App>) -> gtk::Widget {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 22);
    let hero = widgets::hero(
        widgets::tile("starred-symbolic", "tile-musubi", "big"),
        "Profils",
        "Préparer l'ordinateur pour un usage",
        "Un profil active d'un coup les réglages utiles. Chaque modification reste visible et annulable dans l'historique.",
        Some("型"),
        "hero-musubi",
    );
    root.append(&hero.root);
    for p in musubi_client::profiles() {
        root.append(&profile_card(app, p));
    }
    widgets::page_scroller(&root).upcast()
}

fn profile_card(app: &Rc<App>, p: Profile) -> gtk::Widget {
    let card = gtk::Box::new(gtk::Orientation::Vertical, 12);
    card.add_css_class("profile-card");
    let head = gtk::Box::new(gtk::Orientation::Horizontal, 14);
    let tile_class = format!("profile-{}", p.id);
    let tile = widgets::tile(&p.icon, &tile_class, "medium");
    head.append(&tile);
    let col = gtk::Box::new(gtk::Orientation::Vertical, 2);
    col.set_hexpand(true);
    col.append(&widgets::label(&p.name, &["card-title"]));
    col.append(&widgets::para(&p.summary, &["card-label"]));
    head.append(&col);
    let apply = gtk::Button::builder().label("Appliquer").valign(gtk::Align::Center).build();
    apply.add_css_class("suggested-action");
    apply.add_css_class("pill");
    head.append(&apply);
    card.append(&head);

    // Couleur du profil
    let css = gtk::CssProvider::new();
    css.load_from_string(&format!(".{tile_class}.tile {{ background-color: {}; }}", widgets::safe_color(&p.color)));
    if let Some(d) = gtk::gdk::Display::default() {
        gtk::style_context_add_provider_for_display(&d, &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    }

    let list = gtk::ListBox::new();
    list.add_css_class("boxed-list");
    list.set_selection_mode(gtk::SelectionMode::None);
    let mut status_icons = Vec::new();
    for s in &p.settings {
        let module = app.manifest(&s.module);
        let title = app
            .schemas
            .borrow()
            .get(&s.module)
            .and_then(|sc| sc.item(&s.item).map(|i| i.title.clone()))
            .unwrap_or_else(|| s.item.clone());
        let row = adw::ActionRow::builder()
            .title(format!("{title} : {}", display_value(&s.value)))
            .subtitle(s.why.clone().unwrap_or_default())
            .use_markup(false)
            .build();
        match &module {
            Some(m) => row.add_prefix(&widgets::module_tile(m, "")),
            None => {
                row.set_subtitle(&format!("Module {} non installé : ignoré", s.module));
                row.set_sensitive(false);
            }
        }
        if let Some(m) = module.clone().filter(|_| title == s.item) {
            let (app, row, item, value) = (app.clone(), row.clone(), s.item.clone(), s.value.clone());
            glib::spawn_future_local(async move {
                if let Some(t) = app.schema(&m).await.ok().and_then(|sc| sc.item(&item).map(|i| i.title.clone())) {
                    row.set_title(&format!("{t} : {}", display_value(&value)));
                }
            });
        }
        let st = gtk::Image::new();
        row.add_suffix(&st);
        status_icons.push(st);
        list.append(&row);
    }
    card.append(&list);

    let app = app.clone();
    apply.connect_clicked(move |b| {
        let (app, p, b, icons) = (app.clone(), p.clone(), b.clone(), status_icons.clone());
        glib::spawn_future_local(async move {
            if !app
                .confirm(
                    &format!("Appliquer le profil « {} » ?", p.name),
                    &format!("{} réglage(s) vont être modifiés si nécessaire. Vous pourrez les annuler un par un dans l'historique.", p.settings.len()),
                    "Appliquer",
                    false,
                )
                .await
            {
                return;
            }
            b.set_sensitive(false);
            let label = format!("Profil {}", p.name);
            let mut ok = 0;
            let mut failed = 0;
            for (s, icon) in p.settings.iter().zip(icons.iter()) {
                let Some(m) = app.manifest(&s.module) else { continue };
                icon.set_icon_name(Some("content-loading-symbolic"));
                let schema = match app.schema(&m).await {
                    Ok(sc) => sc,
                    Err(_) => {
                        failed += 1;
                        icon.set_icon_name(Some("dialog-error-symbolic"));
                        continue;
                    }
                };
                let o = match app.client.execute(&m, &schema, &s.item, s.value.clone(), false, &label, |_, _| {}).await {
                    Ok(o) => o,
                    Err(e) => musubi_core::Outcome::failure(e.0, None),
                };
                if o.ok {
                    ok += 1;
                    icon.set_icon_name(Some("object-select-symbolic"));
                    icon.add_css_class("health-good");
                } else {
                    failed += 1;
                    icon.set_icon_name(Some("dialog-error-symbolic"));
                    icon.add_css_class("health-error");
                    icon.set_tooltip_text(Some(&o.message));
                }
            }
            b.set_sensitive(true);
            let msg = if failed == 0 {
                musubi_core::Outcome::success(format!("Profil « {} » appliqué ({ok} réglage(s)).", p.name))
            } else {
                musubi_core::Outcome::failure(format!("Profil « {} » : {failed} réglage(s) en échec (survolez l'icône rouge).", p.name), None)
            };
            app.report(&msg);
        });
    });
    card.upcast()
}

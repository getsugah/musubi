//! Historique des modifications, avec annulation.

use crate::app::{App, Route};
use crate::widgets;
use adw::prelude::*;
use gtk::glib;
use musubi_core::journal::{HistoryEntry, Operation, relative_time};
use musubi_core::protocol::display_value;
use musubi_core::schema::{Health, Scope};
use std::rc::Rc;

pub fn build(app: &Rc<App>) -> gtk::Widget {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 22);
    let hero = widgets::hero(
        widgets::tile("document-open-recent-symbolic", "tile-musubi", "big"),
        "Historique",
        "Tout ce que Musubi a modifié",
        "Chaque réglage peut être annulé : Musubi rétablit la valeur précédente et vérifie le résultat.",
        Some("歴"),
        "hero-musubi",
    );
    root.append(&hero.root);
    let body = adw::Bin::new();
    body.set_child(Some(&widgets::loading("Lecture de l'historique…")));
    root.append(&body);
    let app = app.clone();
    glib::spawn_future_local(async move {
        let entries = app.client.history(200).await;
        if entries.is_empty() {
            body.set_child(Some(
                &adw::StatusPage::builder()
                    .icon_name("document-open-recent-symbolic")
                    .title("Aucune modification")
                    .description("Les réglages modifiés avec Musubi apparaîtront ici.")
                    .build(),
            ));
            return;
        }
        let list = gtk::ListBox::new();
        list.add_css_class("boxed-list");
        list.set_selection_mode(gtk::SelectionMode::None);
        for e in entries {
            list.append(&entry_row(&app, e));
        }
        body.set_child(Some(&list));
    });
    widgets::page_scroller(&root).upcast()
}

fn entry_row(app: &Rc<App>, e: HistoryEntry) -> adw::ActionRow {
    let module = app.manifest(&e.module);
    let verb = match e.operation {
        Operation::Run => format!("{} : lancé", e.title),
        Operation::Undo => format!("Annulation — {} : {}", e.title, display_value(&e.value)),
        Operation::Apply => format!("{} : {}", e.title, display_value(&e.value)),
    };
    let mut sub = vec![relative_time(e.time), module.as_ref().map(|m| m.name.clone()).unwrap_or(e.module.clone())];
    if e.scope == Scope::User {
        sub.push("réglage personnel".into());
    }
    if let Some(g) = e.group.as_ref().filter(|_| e.operation != Operation::Undo) {
        sub.push(g.clone());
    }
    if !e.ok {
        sub.push(e.message.clone());
    }
    let row = adw::ActionRow::builder().title(verb).subtitle(sub.join(" · ")).use_markup(false).build();
    if let Some(m) = &module {
        row.add_prefix(&widgets::module_tile(m, ""));
    }
    if !e.changes.is_empty() {
        row.set_tooltip_text(Some(&e.changes.iter().map(|c| c.describe()).collect::<Vec<_>>().join("\n")));
    }
    let status = if !e.ok {
        widgets::chip("Échec", Health::Error)
    } else if e.undone {
        widgets::chip("Annulé", Health::Neutral)
    } else {
        widgets::chip("Appliqué", Health::Good)
    };
    row.add_suffix(&status);
    if e.undoable() {
        let b = gtk::Button::builder().icon_name("edit-undo-symbolic").tooltip_text("Annuler cette modification").valign(gtk::Align::Center).build();
        b.add_css_class("flat");
        let app = app.clone();
        b.connect_clicked(move |b| {
            let (app, e, b) = (app.clone(), e.clone(), b.clone());
            glib::spawn_future_local(async move {
                if !app
                    .confirm(
                        "Annuler cette modification ?",
                        &format!("« {} » reviendra à : {}.", e.title, display_value(&e.previous)),
                        "Annuler la modification",
                        false,
                    )
                    .await
                {
                    return;
                }
                b.set_sensitive(false);
                let o = match app.client.undo(&e, |_, _| {}).await {
                    Ok(o) => o,
                    Err(err) => musubi_core::Outcome::failure(err.0, None),
                };
                app.report(&o);
                app.navigate(Route::History);
            });
        });
        row.add_suffix(&b);
    }
    row
}

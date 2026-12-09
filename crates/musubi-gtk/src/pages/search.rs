//! Recherche dans les modules et leurs réglages.

use crate::app::{App, Route};
use crate::widgets;
use adw::prelude::*;
use musubi_core::schema::Level;
use std::rc::Rc;

fn norm(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .map(|c| match c {
            'à' | 'â' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'î' | 'ï' => 'i',
            'ô' | 'ö' => 'o',
            'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            c => c,
        })
        .collect()
}

pub fn build(app: &Rc<App>, query: &str) -> gtk::Widget {
    let q = norm(query);
    let root = gtk::Box::new(gtk::Orientation::Vertical, 18);
    let list = gtk::ListBox::new();
    list.add_css_class("boxed-list");
    list.set_selection_mode(gtk::SelectionMode::None);
    let mut n = 0;
    for m in app.visible_modules() {
        let module_hit = [&m.name, &m.title, &m.summary].iter().any(|t| norm(t).contains(&q)) || m.keywords.iter().any(|k| norm(k).contains(&q));
        let mut hits: Vec<(String, String, bool)> = Vec::new();
        if let Some(schema) = app.schemas.borrow().get(&m.id) {
            for item in schema.items().filter(|i| i.level != Level::Hidden) {
                let hay = format!("{} {} {}", item.title, item.subtitle.clone().unwrap_or_default(), item.keywords.join(" "));
                if norm(&hay).contains(&q) {
                    hits.push((item.title.clone(), item.subtitle.clone().unwrap_or_default(), item.level == Level::Advanced));
                }
            }
        }
        if !module_hit && hits.is_empty() {
            continue;
        }
        let mut rows = vec![(m.name.clone(), m.title.clone(), false)];
        rows.extend(hits);
        for (title, sub, advanced) in rows {
            let row = adw::ActionRow::builder().title(title).subtitle(if advanced { format!("{sub} (mode avancé)") } else { sub }).use_markup(false).activatable(true).build();
            row.add_prefix(&widgets::module_tile(&m, ""));
            row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
            let me = Rc::downgrade(app);
            let id = m.id.clone();
            row.connect_activated(move |_| {
                if let Some(a) = me.upgrade() {
                    if advanced && !a.advanced.get() {
                        a.toast("Ce réglage s'affiche en mode avancé : menu ☰ → Mode avancé.");
                    }
                    a.navigate(Route::Module(id.clone()));
                }
            });
            list.append(&row);
            n += 1;
        }
    }
    if n == 0 {
        root.append(
            &adw::StatusPage::builder()
                .icon_name("edit-find-symbolic")
                .title("Aucun résultat")
                .description(format!("Rien ne correspond à « {query} »."))
                .build(),
        );
    } else {
        root.append(&widgets::label(&format!("Résultats pour « {query} »"), &["section-title"]));
        root.append(&list);
    }
    let missing: Vec<_> = app
        .visible_modules()
        .into_iter()
        .filter(|m| matches!(m.kind(), musubi_core::manifest::ModuleKind::Native(_)) && !app.schemas.borrow().contains_key(&m.id))
        .collect();
    if !missing.is_empty() {
        let app = app.clone();
        let query = query.to_string();
        gtk::glib::spawn_future_local(async move {
            for m in &missing {
                let _ = app.schema(m).await;
            }
            if app.current_route() == Route::Search(query.clone()) {
                app.navigate(Route::Search(query));
            }
        });
    }
    widgets::page_scroller(&root).upcast()
}

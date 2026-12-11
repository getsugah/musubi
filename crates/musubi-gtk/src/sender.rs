//! Fenêtre « Envoyer avec Hashi » ouverte depuis le menu contextuel du
//! gestionnaire de fichiers : `musubi --envoyer <fichiers…>`.

use crate::widgets;
use adw::prelude::*;
use gtk::glib;
use musubi_client::Musubi;
use musubi_core::manifest::ModuleManifest;
use musubi_core::schema::{ModuleSchema, Row};
use serde_json::json;
use std::rc::Rc;
use std::time::Duration;

struct Sender {
    client: Musubi,
    manifest: ModuleManifest,
    schema: ModuleSchema,
    paths: Vec<String>,
    window: adw::ApplicationWindow,
    body: adw::Bin,
    app: adw::Application,
}

fn summary(paths: &[String]) -> String {
    let names: Vec<String> = paths
        .iter()
        .map(|p| std::path::Path::new(p).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.clone()))
        .collect();
    match names.len() {
        0 => "Aucun élément".into(),
        1 => format!("« {} »", names[0]),
        n if n <= 3 => format!("{} éléments : {}", n, names.join(", ")),
        n => format!("{} éléments : {}, {}…", n, names[0], names[1]),
    }
}

pub fn run(paths: Vec<String>) -> glib::ExitCode {
    let application = adw::Application::builder()
        .application_id("org.musubi.Musubi.Envoyer")
        .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
        .build();
    application.connect_startup(|_| {
        let css = gtk::CssProvider::new();
        css.load_from_string(include_str!("style.css"));
        if let Some(display) = gtk::gdk::Display::default() {
            gtk::style_context_add_provider_for_display(&display, &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
            // Palette de Musubi : au-dessus d'un thème personnel (gtk.css)
            crate::palette::install();
        }
    });
    application.connect_activate(move |application| {
        let window = adw::ApplicationWindow::builder()
            .application(application)
            .title("Envoyer avec Hashi")
            .icon_name("org.musubi.Musubi")
            .default_width(460)
            .default_height(520)
            .build();
        let tv = adw::ToolbarView::new();
        tv.add_top_bar(&adw::HeaderBar::new());
        let body = adw::Bin::new();
        body.set_child(Some(&widgets::loading("Recherche de vos ordinateurs…")));
        tv.set_content(Some(&body));
        window.set_content(Some(&tv));
        window.present();
        // Captures pour la documentation (quel que soit l'état de Hashi)
        if let Ok(path) = std::env::var("MUSUBI_CAPTURE") {
            let (w, app) = (window.clone(), application.clone());
            glib::timeout_add_local_once(Duration::from_millis(4000), move || {
                match crate::capture::save(&w, &path) {
                    Ok(()) => eprintln!("capture enregistrée : {path}"),
                    Err(e) => eprintln!("capture impossible : {e}"),
                }
                app.quit();
            });
        }
        let (paths, application) = (paths.clone(), application.clone());
        let hold = application.hold();
        glib::spawn_future_local(async move {
            let client = Musubi::connect().await;
            let manifest = client.modules().await.into_iter().map(|e| e.manifest).find(|m| m.id == "hashi");
            let Some(manifest) = manifest else {
                body.set_child(Some(&widgets::error_page("Hashi n'est pas installé", "Installez le module Hashi depuis Musubi → menu → Gérer les modules.")));
                drop(hold);
                return;
            };
            let schema = match client.describe(&manifest).await {
                Ok(s) => s,
                Err(e) => {
                    body.set_child(Some(&widgets::error_page("Hashi indisponible", &e.0)));
                    drop(hold);
                    return;
                }
            };
            let s = Rc::new(Sender { client, manifest, schema, paths, window, body, app: application });
            // La fenêtre garde l'envoi en vie jusqu'à sa fermeture
            let keep = s.clone();
            s.window.connect_destroy(move |_| {
                let _ = &keep;
            });
            drop(hold);
            s.show_machines().await;
        });
    });
    application.run_with_args(&["musubi"])
}

impl Sender {
    fn page(&self, content: &impl IsA<gtk::Widget>) {
        let col = gtk::Box::new(gtk::Orientation::Vertical, 14);
        col.set_margin_top(12);
        col.set_margin_bottom(18);
        col.set_margin_start(18);
        col.set_margin_end(18);
        let head = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        head.append(&widgets::tile("send-to-symbolic", "mod-hashi-send", "medium"));
        let t = gtk::Box::new(gtk::Orientation::Vertical, 2);
        t.append(&widgets::label("Envoyer", &["card-title"]));
        t.append(&widgets::para(&summary(&self.paths), &["card-label"]));
        head.append(&t);
        col.append(&head);
        col.append(content);
        let sc = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(&col).build();
        self.body.set_child(Some(&sc));
    }

    async fn show_machines(self: &Rc<Self>) {
        let state = match self.client.state(&self.manifest).await {
            Ok(s) => s,
            Err(e) => {
                self.page(&widgets::para(&e.0, &[]));
                return;
            }
        };
        let active = state.items.get("active").and_then(|s| s.as_bool()).unwrap_or(false);
        if !active {
            let b = gtk::Box::new(gtk::Orientation::Vertical, 12);
            b.append(&widgets::para("Hashi n'est pas activé sur cet ordinateur.", &[]));
            let on = gtk::Button::builder().label("Activer Hashi").halign(gtk::Align::Start).build();
            on.add_css_class("suggested-action");
            on.add_css_class("pill");
            let me = self.clone();
            on.connect_clicked(move |btn| {
                btn.set_sensitive(false);
                let me = me.clone();
                glib::spawn_future_local(async move {
                    let _ = me.client.execute(&me.manifest, &me.schema, "active", json!(true), false, "", |_, _| {}).await;
                    me.show_machines().await;
                });
            });
            b.append(&on);
            self.page(&b);
            return;
        }
        let rows: Vec<Row> = state
            .items
            .get("trusted")
            .and_then(|s| s.rows.clone())
            .unwrap_or_default();
        if rows.is_empty() {
            let b = gtk::Box::new(gtk::Orientation::Vertical, 12);
            b.append(&widgets::para(
                "Aucun ordinateur de confiance pour l'instant. Associez d'abord un ordinateur : Musubi → Transfert entre ordinateurs → Ordinateurs Hashi à proximité.",
                &[],
            ));
            let open = gtk::Button::builder().label("Ouvrir Musubi").halign(gtk::Align::Start).build();
            open.add_css_class("pill");
            open.connect_clicked(|_| {
                let _ = std::process::Command::new("musubi").args(["--module", "hashi"]).spawn();
            });
            b.append(&open);
            self.page(&b);
            return;
        }
        let list = gtk::ListBox::new();
        list.add_css_class("boxed-list");
        list.set_selection_mode(gtk::SelectionMode::None);
        for r in rows {
            let row = adw::ActionRow::builder().title(r.title.as_str()).subtitle(r.subtitle.clone().unwrap_or_default()).use_markup(false).build();
            row.add_prefix(&gtk::Image::from_icon_name("computer-symbolic"));
            match r.action.as_ref().filter(|a| a.item == "send") {
                Some(a) => {
                    let b = gtk::Button::builder().label("Envoyer").valign(gtk::Align::Center).build();
                    b.add_css_class("suggested-action");
                    let (me, target, name) = (self.clone(), a.value.clone(), r.title.clone());
                    b.connect_clicked(move |_| {
                        let (me, target, name) = (me.clone(), target.clone(), name.clone());
                        glib::spawn_future_local(async move { me.send(target, name).await });
                    });
                    row.add_suffix(&b);
                }
                None => row.set_sensitive(false),
            }
            list.append(&row);
        }
        let b = gtk::Box::new(gtk::Orientation::Vertical, 8);
        b.append(&widgets::label("À quel ordinateur ?", &["section-title"]));
        b.append(&list);
        self.page(&b);
    }

    async fn send(self: &Rc<Self>, target: serde_json::Value, name: String) {
        let status = gtk::Box::new(gtk::Orientation::Vertical, 12);
        let line = widgets::para(&format!("Envoi vers {name}…"), &["card-value"]);
        let bar = gtk::ProgressBar::builder().show_text(true).build();
        status.append(&line);
        status.append(&bar);
        self.page(&status);
        let value = json!({ "target": target, "input": self.paths });
        let o = match self.client.execute(&self.manifest, &self.schema, "send", value, true, "", |_, _| {}).await {
            Ok(o) => o,
            Err(e) => musubi_core::Outcome::failure(e.0, None),
        };
        if !o.ok {
            line.set_text(&o.message);
            return;
        }
        // Suivi : transfert le plus récent vers cet ordinateur
        let wanted = format!("Vers {name}");
        for _ in 0..3600 {
            glib::timeout_future(Duration::from_millis(700)).await;
            let Ok(st) = self.client.state(&self.manifest).await else { continue };
            let Some(row) = st.items.get("transfers").and_then(|s| s.rows.clone()).and_then(|r| r.into_iter().find(|r| r.subtitle.as_deref().is_some_and(|s| s.starts_with(&wanted)))) else {
                continue;
            };
            let sub = row.subtitle.clone().unwrap_or_default();
            let value = row.value.clone().unwrap_or_default();
            if let Some(p) = value.strip_suffix(" %").and_then(|p| p.trim().parse::<f64>().ok()) {
                bar.set_fraction(p / 100.0);
                bar.set_text(Some(&value));
            }
            if sub.contains("Terminé") || sub.contains("Échec") || sub.contains("Annulé") {
                let ok = sub.contains("Terminé");
                let msg = if ok { format!("Envoyé à {name}.") } else { sub.clone() };
                line.set_text(&msg);
                if ok {
                    bar.set_fraction(1.0);
                    bar.set_text(Some("100 %"));
                }
                let n = gtk::gio::Notification::new(if ok { "Fichiers envoyés" } else { "Envoi impossible" });
                n.set_body(Some(&format!("{} → {name}", summary(&self.paths))));
                self.app.send_notification(None, &n);
                if ok {
                    glib::timeout_future(Duration::from_millis(1500)).await;
                    self.window.close();
                }
                return;
            }
        }
    }
}

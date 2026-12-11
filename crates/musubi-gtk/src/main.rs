//! Musubi : interface GTK4/libadwaita du centre de contrôle.
//!
//! `musubi` ouvre le centre de contrôle ; `musubi --module <id>` ouvre un
//! module seul dans sa propre fenêtre (utilisation autonome).

mod app;
mod live;
mod sidebar;
mod capture;
mod illustrations;
mod pages;
mod palette;
mod sender;
mod widgets;

use adw::prelude::*;
use gtk::glib;

fn main() -> glib::ExitCode {
    let args: Vec<String> = std::env::args().collect();
    let standalone = args.iter().position(|a| a == "--module").and_then(|i| args.get(i + 1)).cloned();
    // Menu contextuel « Envoyer avec Hashi »
    if let Some(i) = args.iter().position(|a| a == "--envoyer" || a == "--send") {
        let paths: Vec<String> = args[i + 1..]
            .iter()
            .map(|p| std::fs::canonicalize(p).map(|c| c.to_string_lossy().into_owned()).unwrap_or_else(|_| p.clone()))
            .collect();
        return sender::run(paths);
    }
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("Usage : musubi [--module <identifiant>] | --envoyer <fichiers…>\n\nSans argument : centre de contrôle complet.\n--module tsunagu : ouvre seulement ce module.");
        return glib::ExitCode::SUCCESS;
    }
    if args.iter().any(|a| a == "--version") {
        println!("musubi {}", env!("CARGO_PKG_VERSION"));
        return glib::ExitCode::SUCCESS;
    }
    // Une instance par module autonome, une pour le centre complet.
    let app_id = match &standalone {
        Some(id) => format!("org.musubi.Musubi.Module.{}", id.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>()),
        None => "org.musubi.Musubi".to_string(),
    };
    // Mode capture : instance indépendante (ne réutilise pas une fenêtre déjà ouverte)
    let capture = std::env::var_os("MUSUBI_CAPTURE").is_some();
    let application = adw::Application::builder()
        .application_id(if capture { format!("{app_id}.Capture") } else { app_id })
        .flags(if capture { gtk::gio::ApplicationFlags::NON_UNIQUE } else { gtk::gio::ApplicationFlags::empty() })
        .build();
    application.connect_startup(|_| {
        let css = gtk::CssProvider::new();
        css.load_from_string(include_str!("style.css"));
        if let Some(display) = gtk::gdk::Display::default() {
            gtk::style_context_add_provider_for_display(&display, &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
            // Palette de Musubi : au-dessus d'un thème personnel (gtk.css)
            crate::palette::install();
            // Icône de Musubi lancée depuis le dépôt (développement uniquement)
            if cfg!(debug_assertions) {
                gtk::IconTheme::for_display(&display).add_search_path(concat!(env!("CARGO_MANIFEST_DIR"), "/../../data/icons"));
            }
        }
    });
    application.connect_activate(move |application| {
        if let Some(w) = application.active_window() {
            w.present();
            return;
        }
        let application = application.clone();
        let standalone = standalone.clone();
        // Sans fenêtre, GApplication quitterait pendant la connexion au moteur
        let hold = application.hold();
        glib::spawn_future_local(async move {
            let client = musubi_client::Musubi::connect().await;
            let app = app::App::new(&application, client, standalone);
            // La fenêtre garde l'application en vie : les gestionnaires n'en tiennent
            // qu'une référence faible, qui serait invalide une fois ce démarrage terminé.
            let keep = app.clone();
            app.window.connect_destroy(move |_| {
                let _ = &keep;
            });
            app.window.present();
            drop(hold);
            app.load().await;
            capture::schedule(&app);
        });
    });
    // Les arguments sont analysés ici : GApplication ne reçoit que le nom du programme.
    application.run_with_args(&args[..1])
}

//! Captures d'écran pour la documentation, sans interaction simulée.
//!
//! `MUSUBI_CAPTURE=page.png musubi` affiche la page voulue
//! (`MUSUBI_CAPTURE_ROUTE` : `accueil`, `module:<id>`, `profils`, `historique`,
//! `modules`, `recherche:<texte>`), attend que l'état soit mesuré, enregistre
//! la fenêtre en PNG puis quitte.

use crate::app::{App, Route};
use adw::prelude::*;
use gtk::{gdk, glib, graphene};
use std::rc::Rc;
use std::time::Duration;

pub fn route_from_env() -> Option<Route> {
    let r = std::env::var("MUSUBI_CAPTURE_ROUTE").ok().filter(|r| !r.is_empty())?;
    Some(match r.split_once(':') {
        Some(("module", id)) => Route::Module(id.into()),
        Some(("recherche", q)) => Route::Search(q.into()),
        _ if r == "ordinateur" => Route::Machine,
        _ => match r.as_str() {
            "profils" => Route::Profiles,
            "historique" => Route::History,
            "modules" => Route::Modules,
            _ => Route::Home,
        },
    })
}

/// Programme la capture si `MUSUBI_CAPTURE` est défini.
pub fn schedule(app: &Rc<App>) {
    let Ok(path) = std::env::var("MUSUBI_CAPTURE") else { return };
    // Sans horloge d'affichage (Broadway), les animations resteraient figées à leur début
    if let Some(s) = gtk::Settings::default() {
        s.set_gtk_enable_animations(false);
    }
    match std::env::var("MUSUBI_CAPTURE_THEME").as_deref() {
        Ok("light") => adw::StyleManager::default().set_color_scheme(adw::ColorScheme::ForceLight),
        Ok("dark") => adw::StyleManager::default().set_color_scheme(adw::ColorScheme::ForceDark),
        _ => {}
    }
    // Taille de fenêtre imposée (« 760x700 ») pour vérifier les mises en page étroites
    if let Some((w, h)) = std::env::var("MUSUBI_CAPTURE_SIZE").ok().and_then(|v| {
        let (w, h) = v.split_once('x')?;
        Some((w.parse::<i32>().ok()?, h.parse::<i32>().ok()?))
    }) {
        app.window.set_default_size(w, h);
    }
    let route = std::env::var("MUSUBI_CAPTURE_ROUTE").unwrap_or_default();
    if let Some(n) = route.strip_prefix("bienvenue") {
        // Les dialogues échappent au rendu interne : l'accueil est affiché comme une page
        let page = n.trim_start_matches(':').parse().unwrap_or(0);
        app.show_widget("Bienvenue", &crate::pages::welcome::as_page(app, page));
    } else if let Some(r) = route_from_env() {
        app.navigate(r);
    }
    // Reproduit un clic dans la barre latérale (après chargement complet)
    if let Ok(id) = std::env::var("MUSUBI_CAPTURE_ACTIVATE") {
        // Référence faible : la capture ne doit pas garder l'application en vie à sa place
        let weak = Rc::downgrade(app);
        glib::timeout_add_local_once(Duration::from_millis(800), move || {
            let Some(app) = weak.upgrade() else {
                eprintln!("activation de « {id} » : application déjà libérée");
                return;
            };
            let ok = app.click_home_tile(&id);
            eprintln!("clic sur la tuile « {id} » : {} ; page courante : {:?}", if ok { "tuile trouvée" } else { "tuile introuvable" }, app.current_route());
        });
    }
    let delay: u64 = std::env::var("MUSUBI_CAPTURE_DELAY").ok().and_then(|v| v.parse().ok()).unwrap_or(3000);
    let weak = Rc::downgrade(app);
    glib::timeout_add_local_once(Duration::from_millis(delay), move || {
        let Some(app) = weak.upgrade() else {
            eprintln!("capture impossible : application déjà libérée");
            return;
        };
        let res = if std::env::var_os("MUSUBI_CAPTURE_FULL").is_some() { save_page(&app, &path) } else { save(&app.window, &path) };
        match res {
            Ok(()) => eprintln!("capture enregistrée : {path}"),
            Err(e) => eprintln!("capture impossible : {e}"),
        }
        app.application.quit();
    });
}

pub fn save(window: &adw::ApplicationWindow, path: &str) -> Result<(), String> {
    let (w, h) = (window.width(), window.height());
    let paintable = gtk::WidgetPaintable::new(Some(window));
    let snapshot = gtk::Snapshot::new();
    paintable.snapshot(&snapshot, w as f64, h as f64);
    // Dialogue ouvert (accueil, confirmation) : dessiné par-dessus, à sa position
    if let Some(dialog) = window.visible_dialog() {
        // Conteneur du dialogue : ancêtre le plus haut sous la fenêtre
        let mut top: gtk::Widget = dialog.upcast();
        while let Some(p) = top.parent() {
            if p == *window.upcast_ref::<gtk::Widget>() {
                break;
            }
            top = p;
        }
        if let Some(b) = top.compute_bounds(window) {
            snapshot.save();
            snapshot.translate(&graphene::Point::new(b.x(), b.y()));
            gtk::WidgetPaintable::new(Some(&top)).snapshot(&snapshot, b.width() as f64, b.height() as f64);
            snapshot.restore();
        }
    }
    let node = snapshot.to_node().ok_or_else(|| format!("fenêtre vide ({w}×{h}, visible : {}, mappée : {})", window.is_visible(), window.is_mapped()))?;
    let renderer = window.renderer().ok_or("aucun moteur de rendu")?;
    let texture: gdk::Texture = renderer.render_texture(&node, Some(&graphene::Rect::new(0.0, 0.0, w as f32, h as f32)));
    texture.save_to_png(path).map_err(|e| e.to_string())
}

/// Page entière (au-delà de la hauteur de la fenêtre) : contenu du défilement.
fn save_page(app: &App, path: &str) -> Result<(), String> {
    fn find_scroller(w: &gtk::Widget) -> Option<gtk::ScrolledWindow> {
        if let Some(sc) = w.downcast_ref::<gtk::ScrolledWindow>() {
            return Some(sc.clone());
        }
        let mut c = w.first_child();
        while let Some(ch) = c {
            if let Some(f) = find_scroller(&ch) {
                return Some(f);
            }
            c = ch.next_sibling();
        }
        None
    }
    let page = app.content_widget().ok_or("page vide")?;
    let target = find_scroller(&page).and_then(|sc| sc.child().and_then(|v| v.first_child()).or(sc.child()));
    let target = target.ok_or("aucune zone défilante")?;
    let (w, h) = (target.width(), target.height());
    let paintable = gtk::WidgetPaintable::new(Some(&target));
    let snapshot = gtk::Snapshot::new();
    let dark = adw::StyleManager::default().is_dark();
    let bg = if dark { gdk::RGBA::new(0.13, 0.13, 0.15, 1.0) } else { gdk::RGBA::new(0.98, 0.98, 0.98, 1.0) };
    let rect = graphene::Rect::new(0.0, 0.0, w as f32, h as f32);
    snapshot.append_color(&bg, &rect);
    paintable.snapshot(&snapshot, w as f64, h as f64);
    let node = snapshot.to_node().ok_or("page vide")?;
    let renderer = app.window.renderer().ok_or("aucun moteur de rendu")?;
    renderer.render_texture(&node, Some(&rect)).save_to_png(path).map_err(|e| e.to_string())
}

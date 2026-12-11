//! Accueil du premier lancement : ce que fait Musubi, en mots simples.

use crate::app::{App, Route};
use crate::widgets;
use adw::prelude::*;
use std::rc::Rc;

fn page(top: gtk::Widget, title: &str, text: &str) -> gtk::Box {
    let b = gtk::Box::new(gtk::Orientation::Vertical, 14);
    b.set_margin_top(18);
    b.set_margin_bottom(18);
    b.set_margin_start(28);
    b.set_margin_end(28);
    b.set_hexpand(true);
    b.set_vexpand(true);
    top.set_halign(gtk::Align::Center);
    b.append(&top);
    let t = widgets::para(title, &["welcome-title"]);
    t.set_xalign(0.5);
    t.set_justify(gtk::Justification::Center);
    b.append(&t);
    if !text.is_empty() {
        let p = widgets::para(text, &["welcome-text"]);
        p.set_xalign(0.5);
        p.set_justify(gtk::Justification::Center);
        b.append(&p);
    }
    b
}

fn point(icon: &str, title: &str, text: &str) -> gtk::Widget {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 14);
    row.append(&widgets::tile(icon, "tile-musubi", "medium"));
    let col = gtk::Box::new(gtk::Orientation::Vertical, 2);
    col.set_valign(gtk::Align::Center);
    col.append(&widgets::para(title, &["card-title"]));
    col.append(&widgets::para(text, &["card-label"]));
    row.append(&col);
    row.upcast()
}

/// Affiche l'accueil par-dessus la fenêtre principale.
pub fn show(app: &Rc<App>) {
    let dialog = adw::Dialog::builder().title("Bienvenue").content_width(660).content_height(600).build();
    let d = dialog.clone();
    let tv = content(app, Rc::new(move || {
        d.close();
    }));
    dialog.set_child(Some(&tv));
    dialog.connect_closed(|_| crate::app::set_pref("accueil", "vu"));
    dialog.present(Some(&app.window));
}

/// Contenu de l'accueil sous forme de page (captures pour la documentation).
pub fn as_page(app: &Rc<App>, page_index: u32) -> gtk::Widget {
    let tv = content(app, Rc::new(|| {}));
    if let Some(c) = tv.content().and_downcast::<adw::Carousel>() {
        // Capture d'une page précise : les pages précédentes sont retirées
        for _ in 0..page_index.min(c.n_pages().saturating_sub(1)) {
            c.remove(&c.nth_page(0));
        }
    }
    tv.upcast()
}

fn content(app: &Rc<App>, close: Rc<dyn Fn()>) -> adw::ToolbarView {
    let carousel = adw::Carousel::builder().hexpand(true).vexpand(true).allow_scroll_wheel(false).build();

    // 1. Ce que c'est
    let logo = gtk::Image::from_icon_name("org.musubi.Musubi");
    logo.set_pixel_size(112);
    let p1 = page(
        logo.upcast(),
        "Bienvenue dans Musubi",
        "Musubi rassemble au même endroit les réglages de votre ordinateur : partager des dossiers, imprimer, \
         régler le son, jouer, garder le système en bonne santé.\n\n\
         Le principe est simple : vous activez une option, Musubi s'occupe du reste. Il installe ce qui manque, \
         configure, puis vérifie que tout fonctionne vraiment.",
    );
    let kanji = widgets::para("結び — « le lien »", &["dim-label"]);
    kanji.set_xalign(0.5);
    p1.append(&kanji);
    carousel.append(&p1);

    // 1 bis. Simple ou complet
    let pm = page(
        widgets::tile("view-grid-symbolic", "tile-musubi", "big"),
        "Comment voulez-vous voir Musubi ?",
        "Vous pourrez changer d'avis à tout moment dans Paramètres de Musubi.",
    );
    let modes = gtk::Box::new(gtk::Orientation::Vertical, 10);
    modes.set_margin_top(6);
    let car = carousel.clone();
    for (simple, icon, title, text) in [
        (true, "starred-symbolic", "Mode simple", "De grosses icônes, l'essentiel en un coup d'œil et un résumé de l'ordinateur à donner si vous demandez de l'aide."),
        (false, "applications-system-symbolic", "Mode avancé", "Le tableau de bord complet : mesures en direct, raccourcis, toutes les cartes et les réglages techniques."),
    ] {
        let b = gtk::Button::new();
        b.add_css_class("welcome-mode");
        let r = gtk::Box::new(gtk::Orientation::Horizontal, 14);
        let i = gtk::Image::from_icon_name(icon);
        i.set_pixel_size(32);
        r.append(&i);
        let col = gtk::Box::new(gtk::Orientation::Vertical, 2);
        col.append(&widgets::label(title, &["card-title"]));
        col.append(&widgets::para(text, &["card-label"]));
        r.append(&col);
        b.set_child(Some(&r));
        let (app, car) = (app.clone(), car.clone());
        b.connect_clicked(move |_| {
            app.set_simple(simple);
            let i = car.position().round() as u32;
            if i + 1 < car.n_pages() {
                car.scroll_to(&car.nth_page(i + 1), true);
            }
        });
        modes.append(&b);
    }
    pm.append(&modes);
    carousel.append(&pm);

    // 2. Les modules installés
    let p2 = page(widgets::tile("view-grid-symbolic", "tile-musubi", "big"), "Ce que vous trouverez", "");
    let list = gtk::Box::new(gtk::Orientation::Vertical, 10);
    list.set_margin_top(6);
    for m in app.visible_modules() {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        row.append(&widgets::module_tile(&m, ""));
        let col = gtk::Box::new(gtk::Orientation::Vertical, 0);
        col.append(&widgets::label(&format!("{} — {}", m.name, m.title), &["card-title"]));
        col.append(&widgets::para(&m.summary, &["card-label"]));
        row.append(&col);
        list.append(&row);
    }
    let sc = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(&list).build();
    p2.append(&sc);
    carousel.append(&p2);

    // 3. Sans risque
    let p3 = page(widgets::tile("object-select-symbolic", "tile-musubi", "big"), "Vous gardez la main", "");
    let points = gtk::Box::new(gtk::Orientation::Vertical, 16);
    points.set_margin_top(6);
    points.append(&point("object-select-symbolic", "Chaque réglage est vérifié", "Si quelque chose ne fonctionne pas, Musubi vous le dit clairement, avec la raison."));
    points.append(&point("edit-undo-symbolic", "Tout peut être annulé", "L'historique garde chaque modification : un clic suffit pour revenir en arrière."));
    points.append(&point("dialog-password-symbolic", "Votre mot de passe protège le système", "Il est demandé avant un changement important, jamais pour simplement regarder."));
    points.append(&point("preferences-other-symbolic", "Les réglages techniques restent discrets", "Ils n'apparaissent qu'en mode avancé, à activer dans le menu ☰."));
    p3.append(&points);
    carousel.append(&p3);

    // 4. Pour commencer
    let p4 = page(
        widgets::tile("starred-symbolic", "tile-musubi", "big"),
        "Par où commencer ?",
        "Un profil prépare l'ordinateur pour un usage en quelques clics. La liste des réglages s'affiche avant toute modification.",
    );
    let choices = gtk::Box::new(gtk::Orientation::Vertical, 8);
    choices.set_margin_top(6);
    for p in musubi_client::profiles() {
        let b = gtk::Button::new();
        let r = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        let icon = gtk::Image::from_icon_name(&p.icon);
        icon.set_pixel_size(22);
        r.append(&icon);
        let col = gtk::Box::new(gtk::Orientation::Vertical, 0);
        col.append(&widgets::label(&p.name, &["card-title"]));
        col.append(&widgets::para(&p.summary, &["card-label"]));
        r.append(&col);
        b.set_child(Some(&r));
        let (app, close) = (app.clone(), close.clone());
        b.connect_clicked(move |_| {
            close();
            app.navigate(Route::Profiles);
        });
        choices.append(&b);
    }
    let explore = gtk::Button::builder().label("Je préfère explorer par moi-même").halign(gtk::Align::Center).build();
    explore.add_css_class("flat");
    let c = close.clone();
    explore.connect_clicked(move |_| c());
    choices.append(&explore);
    p4.append(&choices);
    carousel.append(&p4);

    // Navigation
    let back = gtk::Button::builder().icon_name("go-previous-symbolic").tooltip_text("Précédent").sensitive(false).build();
    back.add_css_class("circular");
    let next = gtk::Button::builder().label("Suivant").build();
    next.add_css_class("suggested-action");
    next.add_css_class("pill");
    let dots = adw::CarouselIndicatorDots::builder().carousel(&carousel).hexpand(true).build();
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    bar.set_margin_top(10);
    bar.set_margin_bottom(14);
    bar.set_margin_start(18);
    bar.set_margin_end(18);
    bar.append(&back);
    bar.append(&dots);
    bar.append(&next);

    let (c, d) = (carousel.clone(), close.clone());
    next.connect_clicked(move |_| {
        let i = c.position().round() as u32;
        if i + 1 >= c.n_pages() {
            d();
        } else {
            c.scroll_to(&c.nth_page(i + 1), true);
        }
    });
    let c = carousel.clone();
    back.connect_clicked(move |_| {
        let i = c.position().round() as u32;
        if i > 0 {
            c.scroll_to(&c.nth_page(i - 1), true);
        }
    });
    let (b, n) = (back.clone(), next.clone());
    carousel.connect_page_changed(move |c, i| {
        b.set_sensitive(i > 0);
        n.set_label(if i + 1 >= c.n_pages() { "Terminer" } else { "Suivant" });
    });

    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&adw::HeaderBar::new());
    tv.set_content(Some(&carousel));
    tv.add_bottom_bar(&bar);
    tv
}

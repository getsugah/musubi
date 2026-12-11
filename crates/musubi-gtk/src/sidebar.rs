//! Colonne latérale : un bouton par module (icône, intitulé, point d'état),
//! puis « Vue d'ensemble », « Paramètres de Musubi » et « Replier le panneau ».
//! Elle se replie automatiquement en fenêtre étroite.

use crate::app::{App, Route};
use crate::widgets;
use adw::prelude::*;
use musubi_core::schema::Health;
use std::rc::Rc;

fn item(icon: gtk::Widget, title: &str, sub: Option<&str>) -> (gtk::Button, gtk::Box) {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    row.append(&icon);
    let text = gtk::Box::new(gtk::Orientation::Vertical, 0);
    text.set_valign(gtk::Align::Center);
    text.set_hexpand(true);
    text.append(&widgets::label(title, &["side-title"]));
    if let Some(s) = sub {
        let l = widgets::label(s, &["side-sub"]);
        l.set_ellipsize(gtk::pango::EllipsizeMode::End);
        text.append(&l);
    }
    row.append(&text);
    let dot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    dot.add_css_class("side-dot");
    dot.set_valign(gtk::Align::Center);
    dot.set_visible(false);
    row.append(&dot);
    let b = gtk::Button::builder().child(&row).build();
    b.add_css_class("flat");
    b.add_css_class("side-item");
    (b, dot)
}

fn plain_icon(name: &str) -> gtk::Widget {
    let i = gtk::Image::from_icon_name(name);
    i.set_pixel_size(18);
    i.add_css_class("side-icon");
    i.upcast()
}

/// Construit la colonne (les modules sont ajoutés par `fill`).
pub fn build(app: &Rc<App>, menu: &gtk::gio::Menu) -> gtk::Widget {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.add_css_class("side");

    let brand = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    brand.add_css_class("side-brand");
    let logo = gtk::Image::from_icon_name("org.musubi.Musubi");
    logo.set_pixel_size(36);
    brand.append(&logo);
    let bt = gtk::Box::new(gtk::Orientation::Vertical, 0);
    bt.set_valign(gtk::Align::Center);
    bt.append(&widgets::label("Musubi", &["musubi-brand"]));
    bt.append(&widgets::label("Centre de configuration Linux", &["side-sub"]));
    brand.append(&bt);
    root.append(&brand);

    let scroll = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(&app.side_list).build();
    app.side_list.add_css_class("side-list");
    root.append(&scroll);

    let bottom = gtk::Box::new(gtk::Orientation::Vertical, 2);
    bottom.add_css_class("side-bottom");
    let (home, _) = item(plain_icon("go-home-symbolic"), "Vue d'ensemble", None);
    home.set_widget_name("side-home");
    let me = Rc::downgrade(app);
    home.connect_clicked(move |_| {
        if let Some(a) = me.upgrade() {
            a.navigate(Route::Home);
        }
    });
    bottom.append(&home);
    *app.side_home.borrow_mut() = Some(home);

    let settings = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    settings.append(&plain_icon("preferences-system-symbolic"));
    settings.append(&widgets::label("Paramètres de Musubi", &["side-title"]));
    let mb = gtk::MenuButton::builder().child(&settings).menu_model(menu).direction(gtk::ArrowType::Up).build();
    mb.add_css_class("flat");
    mb.add_css_class("side-item");
    bottom.append(&mb);

    let (fold, _) = item(plain_icon("sidebar-show-symbolic"), "Replier le panneau", None);
    let me = Rc::downgrade(app);
    fold.connect_clicked(move |_| {
        if let Some(a) = me.upgrade() {
            a.split.set_show_sidebar(false);
        }
    });
    bottom.append(&fold);
    let version = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    version.add_css_class("side-version");
    let vd = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    vd.add_css_class("ov-dot");
    vd.add_css_class(if app.client.connected() { "good" } else { "warning" });
    vd.set_valign(gtk::Align::Center);
    version.append(&vd);
    version.append(&widgets::label(&format!("Musubi v{}", env!("CARGO_PKG_VERSION")), &["side-sub"]));
    bottom.append(&version);
    root.append(&bottom);
    root.upcast()
}

/// Remplit la liste des modules (au démarrage et après un changement de modules).
pub fn fill(app: &Rc<App>) {
    while let Some(c) = app.side_list.first_child() {
        app.side_list.remove(&c);
    }
    let mut map = app.side_buttons.borrow_mut();
    map.clear();
    for m in app.visible_modules() {
        let (b, dot) = if crate::app::simple_mode() {
            let sub = match &m.kanji {
                Some(k) => format!("{} {k}", m.name),
                None => m.name.clone(),
            };
            item(plain_icon(&m.icon), &m.title, Some(&sub))
        } else {
            item(plain_icon(&m.icon), &m.name, Some(&m.title))
        };
        b.add_css_class(&format!("mod-{}", m.id));
        b.set_widget_name(&format!("tuile-{}", m.id));
        b.set_tooltip_text(Some(&m.summary));
        let me = Rc::downgrade(app);
        let id = m.id.clone();
        b.connect_clicked(move |_| {
            if let Some(a) = me.upgrade() {
                a.navigate(Route::Module(id.clone()));
            }
        });
        app.side_list.append(&b);
        map.insert(m.id.clone(), (b, dot));
    }
    drop(map);
    for (id, h) in app.health.borrow().iter() {
        show_health(app, id, *h);
    }
    select(app, &app.current_route());
}

/// Met en évidence l'entrée de la page affichée.
pub fn select(app: &App, route: &Route) {
    let current = match route {
        Route::Module(id) => Some(id.as_str()),
        _ => None,
    };
    for (id, (b, _)) in app.side_buttons.borrow().iter() {
        if Some(id.as_str()) == current {
            b.add_css_class("selected");
        } else {
            b.remove_css_class("selected");
        }
    }
    if let Some(h) = app.side_home.borrow().as_ref() {
        if *route == Route::Home {
            h.add_css_class("selected");
        } else {
            h.remove_css_class("selected");
        }
    }
}

/// Point d'état d'un module : orange ou rouge seulement quand il y a quelque chose à voir.
pub fn show_health(app: &App, id: &str, h: Health) {
    let map = app.side_buttons.borrow();
    let Some((_, dot)) = map.get(id) else { return };
    dot.remove_css_class("warning");
    dot.remove_css_class("error");
    match h {
        Health::Error => dot.add_css_class("error"),
        Health::Warning => dot.add_css_class("warning"),
        _ => {}
    }
    dot.set_visible(matches!(h, Health::Error | Health::Warning));
}

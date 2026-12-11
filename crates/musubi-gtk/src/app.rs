//! Fenêtre principale, navigation et services communs aux pages.
//!
//! Disposition : colonne latérale des modules (repliable) et vue d'ensemble
//! en cartes. Profils, historique et modules sont dans « Paramètres de Musubi ».

use crate::pages;
use crate::widgets;
use adw::prelude::*;
use musubi_client::Musubi;
use musubi_core::manifest::{self, ModuleEntry, ModuleKind, ModuleManifest, ModuleStatus};
use musubi_core::protocol::Outcome;
use musubi_core::schema::{Health, ModuleSchema};
use musubi_core::system::SystemInfo;
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    Home,
    Machine,
    Module(String),
    Profiles,
    History,
    Modules,
    Search(String),
}

pub struct App {
    pub application: adw::Application,
    pub window: adw::ApplicationWindow,
    pub toasts: adw::ToastOverlay,
    pub client: Musubi,
    pub modules: RefCell<Vec<ModuleEntry>>,
    pub schemas: RefCell<HashMap<String, ModuleSchema>>,
    /// Dernier état mesuré de chaque module (vue d'ensemble affichée sans attendre).
    pub states: RefCell<HashMap<String, musubi_core::schema::ModuleState>>,
    pub sysinfo: RefCell<Option<SystemInfo>>,
    pub advanced: Cell<bool>,
    standalone: Option<String>,
    title: adw::WindowTitle,
    back: gtk::Button,
    search: gtk::SearchEntry,
    content: adw::Bin,
    current: RefCell<Route>,
    before_search: RefCell<Route>,
    module_css: gtk::CssProvider,
    advanced_action: gtk::gio::SimpleAction,
    /// Colonne latérale et contenu (centre complet uniquement).
    pub split: adw::OverlaySplitView,
    pub side_list: gtk::Box,
    pub side_buttons: RefCell<HashMap<String, (gtk::Button, gtk::Box)>>,
    pub side_home: RefCell<Option<gtk::Button>>,
    /// État de chaque module (point de la colonne), connu après la vue d'ensemble.
    pub health: RefCell<HashMap<String, Health>>,
}

/// Journal de diagnostic (variable MUSUBI_DEBUG).
pub fn debug(msg: &str) {
    if std::env::var_os("MUSUBI_DEBUG").is_some() {
        eprintln!("[musubi] {msg}");
    }
}

fn config_path() -> std::path::PathBuf {
    musubi_core::paths::user_config_dir().join("interface.conf")
}

/// Préférence de l'interface (`clé=valeur` dans interface.conf).
pub fn pref(key: &str) -> Option<String> {
    let text = std::fs::read_to_string(config_path()).ok()?;
    text.lines().find_map(|l| l.trim().strip_prefix(&format!("{key}=")).map(str::to_string))
}

/// Interface simple (débutant) : par défaut, tant que « Mode avancé » n'a pas été choisi.
pub fn simple_mode() -> bool {
    pref("mode").as_deref() != Some("complet")
}

pub fn set_pref(key: &str, value: &str) {
    let p = config_path();
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let mut lines: Vec<String> = std::fs::read_to_string(&p)
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.trim().starts_with(&format!("{key}=")))
        .map(String::from)
        .collect();
    lines.push(format!("{key}={value}"));
    let _ = std::fs::write(p, lines.join("\n") + "\n");
}

fn load_advanced() -> bool {
    pref("avance").as_deref() == Some("oui")
}

fn save_advanced(v: bool) {
    set_pref("avance", if v { "oui" } else { "non" });
}

/// Cherche un widget par son nom dans une arborescence.
pub fn find_named(root: &gtk::Widget, name: &str) -> Option<gtk::Widget> {
    if root.widget_name() == name {
        return Some(root.clone());
    }
    let mut child = root.first_child();
    while let Some(c) = child {
        if let Some(found) = find_named(&c, name) {
            return Some(found);
        }
        child = c.next_sibling();
    }
    None
}

impl App {
    pub fn new(application: &adw::Application, client: Musubi, standalone: Option<String>) -> Rc<Self> {
        let window = adw::ApplicationWindow::builder()
            .application(application)
            .title("Musubi")
            .icon_name("org.musubi.Musubi")
            .default_width(if standalone.is_some() { 820 } else { 1280 })
            .default_height(780)
            .width_request(360)
            .height_request(480)
            .build();
        let module_css = gtk::CssProvider::new();
        if let Some(display) = gtk::gdk::Display::default() {
            gtk::style_context_add_provider_for_display(&display, &module_css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
        }
        let advanced = load_advanced();
        let back_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        back_box.append(&gtk::Image::from_icon_name("go-previous-symbolic"));
        back_box.append(&gtk::Label::new(Some("Tout voir")));
        let back = gtk::Button::builder().child(&back_box).tooltip_text("Retour à tous les réglages (Échap)").visible(false).build();
        let app = Rc::new(App {
            application: application.clone(),
            window,
            toasts: adw::ToastOverlay::new(),
            client,
            modules: RefCell::new(Vec::new()),
            schemas: RefCell::new(HashMap::new()),
            states: RefCell::new(HashMap::new()),
            sysinfo: RefCell::new(None),
            advanced: Cell::new(advanced),
            standalone,
            title: adw::WindowTitle::new("Musubi", ""),
            back,
            search: gtk::SearchEntry::builder().placeholder_text("Rechercher un réglage, un module, un appareil…").hexpand(true).build(),
            content: adw::Bin::new(),
            current: RefCell::new(Route::Home),
            before_search: RefCell::new(Route::Home),
            module_css,
            advanced_action: gtk::gio::SimpleAction::new_stateful("advanced", None, &advanced.to_variant()),
            split: adw::OverlaySplitView::builder().min_sidebar_width(220.0).max_sidebar_width(260.0).sidebar_width_fraction(0.2).build(),
            side_list: gtk::Box::new(gtk::Orientation::Vertical, 2),
            side_buttons: RefCell::new(HashMap::new()),
            side_home: RefCell::new(None),
            health: RefCell::new(HashMap::new()),
        });
        app.build_window();
        app
    }

    fn build_window(self: &Rc<Self>) {
        let tv = adw::ToolbarView::new();
        let header = adw::HeaderBar::new();
        header.set_title_widget(Some(&self.title));

        let me = Rc::downgrade(self);
        self.back.connect_clicked(move |_| {
            if let Some(app) = me.upgrade() {
                app.navigate(Route::Home);
            }
        });
        let menu = self.menu_model();
        if self.standalone.is_some() {
            header.pack_start(&self.back);
            header.pack_start(&self.advanced_toggle());
            header.pack_end(&gtk::MenuButton::builder().icon_name("open-menu-symbolic").menu_model(&menu).tooltip_text("Menu").primary(true).build());
        } else {
            let side = gtk::ToggleButton::builder().icon_name("sidebar-show-symbolic").tooltip_text("Afficher le panneau des modules").build();
            self.split.bind_property("show-sidebar", &side, "active").bidirectional().sync_create().build();
            header.pack_start(&side);
        }
        let refresh = gtk::Button::from_icon_name("view-refresh-symbolic");
        refresh.set_tooltip_text(Some("Actualiser"));
        let me = Rc::downgrade(self);
        refresh.connect_clicked(move |_| {
            if let Some(app) = me.upgrade() {
                app.refresh();
            }
        });
        header.pack_end(&refresh);

        if self.standalone.is_none() {
            let clamp = adw::Clamp::builder().maximum_size(560).tightening_threshold(400).child(&self.search).hexpand(true).build();
            header.set_title_widget(Some(&clamp));
            // Taper au clavier remplit la recherche
            self.search.set_key_capture_widget(Some(&self.window));
            let me = Rc::downgrade(self);
            self.search.connect_search_changed(move |e| {
                let Some(app) = me.upgrade() else { return };
                let q = e.text().trim().to_string();
                if q.is_empty() {
                    let back = app.before_search.borrow().clone();
                    if matches!(*app.current.borrow(), Route::Search(_)) {
                        app.navigate(back);
                    }
                } else {
                    if !matches!(*app.current.borrow(), Route::Search(_)) {
                        *app.before_search.borrow_mut() = app.current.borrow().clone();
                    }
                    app.navigate(Route::Search(q));
                }
            });
            tv.add_top_bar(&header);

            // Échap : retour à tous les réglages ; Ctrl+F : recherche
            let keys = gtk::EventControllerKey::new();
            let me = Rc::downgrade(self);
            keys.connect_key_pressed(move |_, key, _, state| {
                let Some(app) = me.upgrade() else { return gtk::glib::Propagation::Proceed };
                if key == gtk::gdk::Key::Escape && app.search.text().is_empty() && *app.current.borrow() != Route::Home {
                    app.navigate(Route::Home);
                    return gtk::glib::Propagation::Stop;
                }
                if key == gtk::gdk::Key::f && state.contains(gtk::gdk::ModifierType::CONTROL_MASK) {
                    app.search.grab_focus();
                    return gtk::glib::Propagation::Stop;
                }
                gtk::glib::Propagation::Proceed
            });
            self.window.add_controller(keys);
        } else {
            tv.add_top_bar(&header);
        }

        tv.set_content(Some(&self.content));
        if self.standalone.is_some() {
            self.toasts.set_child(Some(&tv));
        } else {
            self.split.set_sidebar(Some(&crate::sidebar::build(self, &menu)));
            self.split.set_content(Some(&tv));
            self.toasts.set_child(Some(&self.split));
            // Fenêtre étroite : la colonne passe en surimpression
            if let Ok(cond) = adw::BreakpointCondition::parse("max-width: 760sp") {
                let bp = adw::Breakpoint::new(cond);
                bp.add_setter(&self.split, "collapsed", Some(&true.to_value()));
                self.window.add_breakpoint(bp);
            }
        }
        self.window.set_content(Some(&self.toasts));
    }

    fn advanced_toggle(self: &Rc<Self>) -> gtk::ToggleButton {
        let t = gtk::ToggleButton::builder().label("Avancé").active(self.advanced.get()).tooltip_text("Afficher tous les réglages").build();
        let me = Rc::downgrade(self);
        t.connect_toggled(move |t| {
            if let Some(app) = me.upgrade() {
                app.set_advanced(t.is_active());
            }
        });
        t
    }

    fn add_action(self: &Rc<Self>, name: &str, f: impl Fn(&Rc<App>) + 'static) {
        let a = gtk::gio::SimpleAction::new(name, None);
        let me = Rc::downgrade(self);
        a.connect_activate(move |_, _| {
            if let Some(app) = me.upgrade() {
                f(&app);
            }
        });
        self.application.add_action(&a);
    }

    fn menu_model(self: &Rc<Self>) -> gtk::gio::Menu {
        let menu = gtk::gio::Menu::new();
        if self.standalone.is_none() {
            let places = gtk::gio::Menu::new();
            places.append(Some("Profils d'utilisation"), Some("app.profiles"));
            places.append(Some("Historique des modifications"), Some("app.history"));
            places.append(Some("Gérer les modules"), Some("app.modules"));
            menu.append_section(None, &places);
            let mode = gtk::gio::Menu::new();
            mode.append(Some("Mode avancé"), Some("app.advanced"));
            mode.append(Some("Illustrations"), Some("app.decor"));
            mode.append(Some("Interface simple"), Some("app.simple"));
            menu.append_section(None, &mode);
        }
        let help = gtk::gio::Menu::new();
        if self.standalone.is_none() {
            help.append(Some("Découvrir Musubi"), Some("app.welcome"));
        }
        help.append(Some("À propos de Musubi"), Some("app.about"));
        menu.append_section(None, &help);

        self.add_action("profiles", |app| app.navigate(Route::Profiles));
        self.add_action("history", |app| app.navigate(Route::History));
        self.add_action("modules", |app| app.navigate(Route::Modules));
        self.add_action("welcome", pages::welcome::show);
        self.add_action("about", |app| app.show_about());
        let me = Rc::downgrade(self);
        self.advanced_action.connect_activate(move |a, _| {
            let v = !a.state().and_then(|s| s.get::<bool>()).unwrap_or(false);
            if let Some(app) = me.upgrade() {
                app.set_advanced(v);
            }
        });
        self.application.add_action(&self.advanced_action);
        let decor = gtk::gio::SimpleAction::new_stateful("decor", None, &crate::illustrations::enabled().to_variant());
        let me = Rc::downgrade(self);
        decor.connect_activate(move |a, _| {
            let v = !a.state().and_then(|s| s.get::<bool>()).unwrap_or(true);
            a.set_state(&v.to_variant());
            set_pref("decor", if v { "on" } else { "off" });
            if let Some(app) = me.upgrade() {
                app.refresh();
            }
        });
        self.application.add_action(&decor);
        let simple = gtk::gio::SimpleAction::new_stateful("simple", None, &simple_mode().to_variant());
        let me = Rc::downgrade(self);
        simple.connect_activate(move |a, _| {
            let v = !a.state().and_then(|s| s.get::<bool>()).unwrap_or(true);
            a.set_state(&v.to_variant());
            if let Some(app) = me.upgrade() {
                app.set_simple(v);
            }
        });
        self.application.add_action(&simple);
        menu
    }

    fn show_about(&self) {
        let about = adw::AboutDialog::builder()
            .application_name("Musubi")
            .application_icon("org.musubi.Musubi")
            .version(env!("CARGO_PKG_VERSION"))
            .comments("Centre de contrôle Linux.\nJe coche, ça fonctionne. Je décoche, ça se désactive.")
            .license_type(gtk::License::Gpl30)
            .developer_name("Projet Musubi")
            .build();
        let engine = if self.client.connected() { "Moteur système : connecté".to_string() } else { "Moteur système : injoignable (lecture seule)".to_string() };
        about.set_debug_info(&engine);
        about.present(Some(&self.window));
    }

    fn set_advanced(self: &Rc<Self>, v: bool) {
        self.advanced_action.set_state(&v.to_variant());
        if self.advanced.get() == v {
            return;
        }
        self.advanced.set(v);
        save_advanced(v);
        self.toast(if v { "Mode avancé : tous les réglages sont affichés." } else { "Mode standard : les réglages techniques sont masqués." });
        self.refresh();
    }

    /// Charge les modules puis affiche la page initiale.
    pub async fn load(self: &Rc<Self>) {
        self.content.set_child(Some(&widgets::loading("Chargement…")));
        self.reload_modules().await;
        match self.standalone.clone() {
            Some(id) => {
                if self.manifest(&id).is_none() {
                    self.content.set_child(Some(&widgets::error_page("Module introuvable", &format!("Aucun module « {id} » n'est installé."))));
                    return;
                }
                self.navigate(Route::Module(id));
            }
            None => {
                self.navigate(Route::Home);
                // Premier lancement : présentation (pas pendant une capture automatique)
                if pref("accueil").is_none() && std::env::var_os("MUSUBI_CAPTURE").is_none() {
                    pages::welcome::show(self);
                }
            }
        }
        // Schémas en arrière-plan, pour la recherche
        let me = self.clone();
        gtk::glib::spawn_future_local(async move {
            let natives: Vec<ModuleManifest> = me.visible_modules().into_iter().filter(|m| matches!(m.kind(), ModuleKind::Native(_))).collect();
            for m in natives {
                let _ = me.schema(&m).await;
            }
        });
    }

    pub async fn reload_modules(self: &Rc<Self>) {
        let list = self.client.modules().await;
        let manifests: Vec<ModuleManifest> = list.iter().map(|e| e.manifest.clone()).collect();
        self.module_css.load_from_string(&widgets::module_css(&manifests));
        *self.modules.borrow_mut() = list;
        if self.standalone.is_none() {
            crate::sidebar::fill(self);
        }
    }

    /// Bascule entre l'interface simple et l'interface complète.
    pub fn set_simple(self: &Rc<Self>, v: bool) {
        set_pref("mode", if v { "simple" } else { "complet" });
        // Simple : réglages techniques masqués ; avancé : tout est visible
        if self.advanced.get() == v {
            self.advanced.set(!v);
            save_advanced(!v);
            self.advanced_action.set_state(&(!v).to_variant());
        }
        if let Some(a) = self.application.lookup_action("simple").and_downcast::<gtk::gio::SimpleAction>() {
            a.set_state(&v.to_variant());
        }
        if self.standalone.is_none() {
            crate::sidebar::fill(self);
        }
        self.refresh();
    }

    /// État d'un module (point de la colonne latérale).
    pub fn set_health(&self, id: &str, h: Health) {
        self.health.borrow_mut().insert(id.to_string(), h);
        crate::sidebar::show_health(self, id, h);
    }

    /// Modules installés et affichés.
    pub fn visible_modules(&self) -> Vec<ModuleManifest> {
        let mut v: Vec<ModuleManifest> =
            self.modules.borrow().iter().filter(|e| e.status == ModuleStatus::Installed).map(|e| e.manifest.clone()).collect();
        manifest::sort_manifests(&mut v);
        v
    }

    pub fn manifest(&self, id: &str) -> Option<ModuleManifest> {
        self.modules.borrow().iter().find(|e| e.manifest.id == id).map(|e| e.manifest.clone())
    }

    pub fn entry(&self, id: &str) -> Option<ModuleEntry> {
        self.modules.borrow().iter().find(|e| e.manifest.id == id).cloned()
    }

    pub async fn schema(&self, m: &ModuleManifest) -> Result<ModuleSchema, String> {
        if let Some(s) = self.schemas.borrow().get(&m.id) {
            return Ok(s.clone());
        }
        let s = self.client.describe(m).await.map_err(|e| e.0)?;
        self.schemas.borrow_mut().insert(m.id.clone(), s.clone());
        Ok(s)
    }

    /// Description de la machine (détectée une fois).
    pub async fn system_info(&self) -> SystemInfo {
        let cached = self.sysinfo.borrow().clone();
        match cached {
            Some(i) => i,
            None => {
                let i = self.client.system_info().await;
                *self.sysinfo.borrow_mut() = Some(i.clone());
                i
            }
        }
    }

    pub fn navigate(self: &Rc<Self>, route: Route) {
        debug(&format!("navigation vers {route:?}"));
        *self.current.borrow_mut() = route.clone();
        let (title, subtitle, widget) = match &route {
            Route::Home => ("Vue d'ensemble".to_string(), String::new(), pages::overview::build(self)),
            Route::Machine => ("Cet ordinateur".into(), String::new(), pages::home::machine_page(self)),
            Route::Module(id) => match self.entry(id) {
                Some(e) if matches!(e.manifest.kind(), ModuleKind::App(_)) => {
                    (e.manifest.title.clone(), e.manifest.name.clone(), pages::app_page::build(self, &e))
                }
                Some(e) if e.manifest.id == "tsunagu" => (e.manifest.title.clone(), e.manifest.name.clone(), pages::tsunagu::build(self, &e.manifest)),
                Some(e) => (e.manifest.title.clone(), e.manifest.name.clone(), pages::rich_module::build(self, &e.manifest)),
                None => ("Module".into(), String::new(), widgets::error_page("Module introuvable", id)),
            },
            Route::Profiles => ("Profils d'utilisation".into(), String::new(), pages::profiles::build(self)),
            Route::History => ("Historique".into(), String::new(), pages::history::build(self)),
            Route::Modules => ("Modules".into(), String::new(), pages::modules::build(self)),
            Route::Search(q) => ("Recherche".into(), String::new(), pages::search::build(self, q)),
        };
        self.title.set_title(&title);
        self.title.set_subtitle(&subtitle);
        self.content.set_child(Some(&widget));
        if self.standalone.is_none() {
            crate::sidebar::select(self, &route);
            // Fenêtre étroite : la colonne se referme après un choix
            if self.split.is_collapsed() {
                self.split.set_show_sidebar(false);
            }
            // Quitter la recherche quand on ouvre un résultat
            if !matches!(route, Route::Search(_)) && !self.search.text().is_empty() {
                self.search.set_text("");
            }
        } else {
            self.window.set_title(Some(&format!("{title} — Musubi")));
        }
    }

    /// Affiche un contenu arbitraire (captures).
    pub fn show_widget(&self, title: &str, w: &impl IsA<gtk::Widget>) {
        self.title.set_title(title);
        self.content.set_child(Some(w));
    }

    /// Reconstruit la page courante (après un changement de mode ou de modules).
    pub fn refresh(self: &Rc<Self>) {
        let r = self.current.borrow().clone();
        self.navigate(r);
    }

    /// Clique sur la tuile d'un module de l'accueil, comme l'utilisateur (captures, tests).
    pub fn click_home_tile(&self, id: &str) -> bool {
        let Some(page) = self.content.child() else { return false };
        match find_named(&page, &format!("tuile-{id}")).and_then(|w| w.downcast::<gtk::Button>().ok()) {
            Some(b) => {
                b.emit_clicked();
                true
            }
            None => false,
        }
    }

    pub fn current_route(&self) -> Route {
        self.current.borrow().clone()
    }

    /// Widget de la page affichée (captures).
    pub fn content_widget(&self) -> Option<gtk::Widget> {
        self.content.child()
    }

    pub fn toast(&self, text: &str) {
        let t = adw::Toast::builder().title(text).timeout(4).build();
        self.toasts.add_toast(t);
    }

    /// Résultat d'une opération longue, dans une fenêtre qui reste ouverte.
    pub fn report_dialog(&self, o: &Outcome) {
        let heading = if o.ok { "Terminé" } else { "Échec" };
        let body = match (&o.detail, o.ok) {
            (Some(d), false) if !d.is_empty() => format!("{}\n\n{d}", o.message),
            _ => o.message.clone(),
        };
        let d = adw::AlertDialog::new(Some(heading), Some(&body));
        d.add_response("ok", "Fermer");
        d.set_default_response(Some("ok"));
        d.set_close_response("ok");
        d.present(Some(&self.window));
    }

    /// Affiche le résultat d'une opération : message bref, détails à la demande.
    pub fn report(self: &Rc<Self>, o: &Outcome) {
        let t = adw::Toast::builder().title(o.message.as_str()).timeout(if o.ok { 4 } else { 8 }).build();
        if !o.ok && o.detail.is_some() {
            t.set_button_label(Some("Détails"));
            let me = Rc::downgrade(self);
            let o = o.clone();
            t.connect_button_clicked(move |_| {
                if let Some(app) = me.upgrade() {
                    app.show_details(&o);
                }
            });
        }
        self.toasts.add_toast(t);
        if !self.window.is_active() {
            let n = gtk::gio::Notification::new(if o.ok { "Musubi : terminé" } else { "Musubi : échec" });
            n.set_body(Some(&o.message));
            self.application.send_notification(Some("musubi-job"), &n);
        }
    }

    /// Lignes renvoyées par une action (résultat d'un test…).
    pub fn show_rows(&self, heading: &str, o: &Outcome) {
        let d = adw::AlertDialog::new(Some(heading), Some(&o.message));
        let list = gtk::ListBox::new();
        list.add_css_class("boxed-list");
        list.set_selection_mode(gtk::SelectionMode::None);
        for r in o.rows.iter().flatten() {
            let row = adw::ActionRow::builder().title(r.title.as_str()).use_markup(false).build();
            if let Some(s) = &r.subtitle {
                row.set_subtitle(s);
            }
            if let Some(v) = &r.value {
                let l = gtk::Label::new(Some(v));
                l.add_css_class("dim-label");
                row.add_suffix(&l);
            }
            list.append(&row);
        }
        let sc = gtk::ScrolledWindow::builder().child(&list).min_content_height(160).max_content_height(420).propagate_natural_height(true).build();
        d.set_extra_child(Some(&sc));
        d.add_response("close", "Fermer");
        d.present(Some(&self.window));
    }

    pub fn show_details(&self, o: &Outcome) {
        let d = adw::AlertDialog::new(Some(&o.message), None);
        let text = gtk::TextView::builder().editable(false).monospace(true).wrap_mode(gtk::WrapMode::WordChar).build();
        let mut body = o.detail.clone().unwrap_or_default();
        for c in &o.changes {
            body.push_str(&format!("\n• {}", c.describe()));
        }
        text.buffer().set_text(body.trim());
        let sc = gtk::ScrolledWindow::builder().child(&text).min_content_height(160).max_content_height(360).propagate_natural_height(true).build();
        d.set_extra_child(Some(&sc));
        d.add_response("close", "Fermer");
        d.present(Some(&self.window));
    }

    /// Demande confirmation ; `destructive` colore le bouton en rouge.
    pub async fn confirm(&self, heading: &str, body: &str, action: &str, destructive: bool) -> bool {
        let d = adw::AlertDialog::new(Some(heading), Some(body));
        d.add_responses(&[("cancel", "Annuler"), ("ok", action)]);
        d.set_response_appearance("ok", if destructive { adw::ResponseAppearance::Destructive } else { adw::ResponseAppearance::Suggested });
        d.set_default_response(Some("cancel"));
        d.set_close_response("cancel");
        d.choose_future(Some(&self.window)).await == "ok"
    }

    /// Demande une saisie (texte ou mot de passe).
    pub async fn ask_text(&self, heading: &str, prompt: &str, password: bool) -> Option<String> {
        let d = adw::AlertDialog::new(Some(heading), Some(prompt));
        let entry: gtk::Widget = if password {
            gtk::PasswordEntry::builder().show_peek_icon(true).activates_default(true).build().upcast()
        } else {
            gtk::Entry::builder().activates_default(true).build().upcast()
        };
        d.set_extra_child(Some(&entry));
        d.add_responses(&[("cancel", "Annuler"), ("ok", "Valider")]);
        d.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
        d.set_default_response(Some("ok"));
        d.set_close_response("cancel");
        if d.choose_future(Some(&self.window)).await != "ok" {
            return None;
        }
        let text = if let Some(e) = entry.downcast_ref::<gtk::PasswordEntry>() { e.text().to_string() } else { entry.downcast_ref::<gtk::Entry>().map(|e| e.text().to_string()).unwrap_or_default() };
        (!text.is_empty()).then_some(text)
    }

    pub async fn choose_folder(&self, title: &str) -> Option<String> {
        let d = gtk::FileDialog::builder().title(title).modal(true).build();
        d.select_folder_future(Some(&self.window)).await.ok().and_then(|f| f.path()).map(|p| p.to_string_lossy().into_owned())
    }

    pub async fn choose_files(&self, title: &str) -> Option<Vec<String>> {
        let d = gtk::FileDialog::builder().title(title).modal(true).build();
        let list = d.open_multiple_future(Some(&self.window)).await.ok()?;
        let paths: Vec<String> = (0..list.n_items())
            .filter_map(|i| list.item(i).and_downcast::<gtk::gio::File>())
            .filter_map(|f| f.path())
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        (!paths.is_empty()).then_some(paths)
    }

    /// Saisie demandée par une action ; `None` si l'utilisateur annule.
    pub async fn ask_input(&self, title: &str, input: &musubi_core::schema::Input) -> Option<Value> {
        use musubi_core::schema::InputKind;
        match input.kind {
            InputKind::Folder => self.choose_folder(&input.prompt).await.map(Value::String),
            InputKind::File => self.choose_file(&input.prompt).await.map(Value::String),
            InputKind::Files => self.choose_files(&input.prompt).await.map(|v| serde_json::json!(v)),
            InputKind::Text => self.ask_text(title, &input.prompt, false).await.map(Value::String),
            InputKind::Password => self.ask_text(title, &input.prompt, true).await.map(Value::String),
        }
    }

    pub async fn choose_file(&self, title: &str) -> Option<String> {
        let d = gtk::FileDialog::builder().title(title).modal(true).build();
        d.open_future(Some(&self.window)).await.ok().and_then(|f| f.path()).map(|p| p.to_string_lossy().into_owned())
    }

    /// Exécute un réglage ou une action et affiche le résultat.
    #[allow(clippy::too_many_arguments)]
    pub async fn execute(
        self: &Rc<Self>,
        m: &ModuleManifest,
        schema: &ModuleSchema,
        item: &str,
        value: Value,
        action: bool,
        label: &str,
        on_progress: impl FnMut(&str, Option<f64>),
    ) -> Outcome {
        let started = std::time::Instant::now();
        let o = match self.client.execute(m, schema, item, value, action, label, on_progress).await {
            Ok(o) => o,
            Err(e) => Outcome::failure(e.0, None),
        };
        if started.elapsed() > std::time::Duration::from_secs(10) {
            // Opération longue (test de disque, installation…) : l'utilisateur a pu
            // s'éloigner, le résultat reste affiché jusqu'à ce qu'il le ferme.
            self.report_dialog(&o);
        } else {
            self.report(&o);
        }
        o
    }
}

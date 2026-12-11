//! Page riche de Tsunagu (réseau et partage) : bandeau illustré, onglets,
//! cartes Connectivité, Accès distant, Partage de fichiers, Visibilité réseau,
//! Dossiers réseau, et renvoi vers les réglages réseau du bureau.

use super::overview::{clear, draw_spark, line};
use super::rich;
use crate::app::App;
use crate::live::{self, Sampler};
use crate::widgets;
use adw::prelude::*;
use gtk::glib;
use musubi_core::manifest::ModuleManifest;
use musubi_core::protocol::display_value;
use musubi_core::schema::{Health, Item, ItemKind, ItemState, Level, ModuleSchema, ModuleState, Row};
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

const TABS: &[(&str, &str)] = &[
    ("view-grid-symbolic", "Vue d'ensemble"),
    ("folder-symbolic", "Partages"),
    ("utilities-terminal-symbolic", "Accès distant"),
    ("computer-symbolic", "Appareils"),
    ("preferences-system-symbolic", "Réglages avancés"),
];

struct Page {
    app: Rc<App>,
    m: ModuleManifest,
    schema: RefCell<Option<ModuleSchema>>,
    state: RefCell<ModuleState>,
    content: gtk::Box,
    tab: Cell<usize>,
    buttons: Vec<gtk::ToggleButton>,
    hero: rich::Hero,
    devices: RefCell<Option<Vec<Row>>>,
    scanning: Cell<bool>,
    sampler: Rc<RefCell<Sampler>>,
}

pub fn build(app: &Rc<App>, m: &ModuleManifest) -> gtk::Widget {
    // En-tête fixe : bandeau et onglets restent en place, seul le contenu défile
    let header = gtk::Box::new(gtk::Orientation::Vertical, 12);
    header.add_css_class("rich-fixed-header");
    header.set_margin_top(12);
    header.set_margin_start(16);
    header.set_margin_end(16);
    header.set_margin_bottom(4);
    let root = gtk::Box::new(gtk::Orientation::Vertical, 12);
    root.set_margin_top(8);
    root.set_margin_bottom(18);
    root.set_margin_start(16);
    root.set_margin_end(16);
    let hero = rich::hero(m, "Réseau et partage · gestion des accès, des partages et de la visibilité sur le réseau local.");
    header.append(&hero.root);
    let (tabbar, buttons) = rich::tabs(TABS);
    header.append(&tabbar);
    let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
    root.append(&content);
    let (info, info_btn) = rich::info_bar("Wi-Fi, VPN, DNS et adresse IP sont gérés par les réglages du bureau.", "Ouvrir les paramètres réseau");
    info_btn.connect_clicked(|_| rich::open_desktop_panel("network", "kcm_networkmanagement"));
    root.append(&info);

    let page = Rc::new(Page {
        app: app.clone(),
        m: m.clone(),
        schema: RefCell::new(app.schemas.borrow().get(&m.id).cloned()),
        state: RefCell::new(app.states.borrow().get(&m.id).cloned().unwrap_or_default()),
        content,
        tab: Cell::new(0),
        buttons: buttons.clone(),
        hero,
        devices: RefCell::new(None),
        scanning: Cell::new(false),
        sampler: Rc::new(RefCell::new(Sampler::default())),
    });
    for (i, b) in buttons.iter().enumerate() {
        let w = Rc::downgrade(&page);
        b.connect_toggled(move |b| {
            if b.is_active()
                && let Some(p) = w.upgrade() {
                    p.tab.set(i);
                    p.render();
                }
        });
    }
    page.render();
    // Captures de contrôle : onglet choisi d'emblée
    if let Some(n) = std::env::var("MUSUBI_CAPTURE_TAB").ok().and_then(|v| v.parse::<usize>().ok()) {
        let p = page.clone();
        glib::timeout_add_local_once(Duration::from_millis(2500), move || p.go_tab(n));
    }
    let p = page.clone();
    glib::spawn_future_local(async move {
        p.reload().await;
        p.scan(false);
    });
    // Mesures du réseau ; ce minuteur garde la page en vie tant qu'elle est affichée
    let weak_root = root.downgrade();
    let keep = page.clone();
    glib::timeout_add_local(Duration::from_millis(2000), move || {
        if weak_root.upgrade().is_none() {
            return glib::ControlFlow::Break;
        }
        keep.sampler.borrow_mut().sample(2.0);
        glib::ControlFlow::Continue
    });
    let scroll = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(&root).build();
    let page_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
    page_box.append(&header);
    page_box.append(&scroll);
    page_box.upcast()
}

impl Page {
    /// Change d'onglet en activant son bouton (surbrillance et contenu restent d'accord).
    fn go_tab(&self, i: usize) {
        if let Some(b) = self.buttons.get(i) {
            b.set_active(true);
        }
    }

    fn st(&self, id: &str) -> Option<ItemState> {
        self.state.borrow().items.get(id).cloned()
    }
    fn it(&self, id: &str) -> Option<Item> {
        self.schema.borrow().as_ref().and_then(|s| s.item(id).cloned())
    }
    fn on(&self, id: &str) -> bool {
        self.st(id).is_some_and(|s| s.value.as_bool() == Some(true))
    }

    async fn reload(self: &Rc<Self>) {
        if self.schema.borrow().is_none()
            && let Ok(s) = self.app.schema(&self.m).await {
                *self.schema.borrow_mut() = Some(s);
            }
        if let Ok(st) = self.app.client.state(&self.m).await {
            self.app.states.borrow_mut().insert(self.m.id.clone(), st.clone());
            *self.state.borrow_mut() = st;
        }
        self.update_hero();
        self.render();
    }

    fn update_hero(&self) {
        match live::net_info() {
            Some(n) => {
                let kind = if n.wifi { "Wi-Fi" } else { "Ethernet" };
                let speed = n.speed_mbps.map(|s| if s >= 1000 { format!(" · {} Gbit/s", s / 1000) } else { format!(" · {s} Mbit/s") }).unwrap_or_default();
                self.hero.set_status(Health::Good, "En ligne", &format!("{kind}{speed} · {}", n.ipv4.unwrap_or_default()));
            }
            None => self.hero.set_status(Health::Error, "Hors ligne", "Aucune connexion réseau"),
        }
    }

    /// Exécute un réglage ou une action, puis relit l'état.
    fn run(self: &Rc<Self>, id: &str, value: Value, action: bool) {
        let p = self.clone();
        let id = id.to_string();
        glib::spawn_future_local(async move {
            let schema = p.schema.borrow().clone();
            let Some(schema) = schema else { return };
            let o = p.app.execute(&p.m, &schema, &id, value, action, "", |_, _| {}).await;
            if id == "scan" {
                *p.devices.borrow_mut() = o.rows.clone();
            } else if o.rows.as_ref().is_some_and(|r| !r.is_empty()) {
                p.app.show_rows(&id, &o);
            }
            p.reload().await;
        });
    }

    /// Recherche des appareils du réseau (une fois automatiquement, puis à la demande).
    fn scan(self: &Rc<Self>, force: bool) {
        if self.scanning.get() || (!force && self.devices.borrow().is_some()) || self.it("scan").is_none() {
            return;
        }
        self.scanning.set(true);
        self.render();
        let p = self.clone();
        glib::spawn_future_local(async move {
            let schema = p.schema.borrow().clone();
            if let Some(schema) = schema
                && let Ok(o) = p.app.client.execute(&p.m, &schema, "scan", Value::Null, true, "", |_, _| {}).await {
                    *p.devices.borrow_mut() = Some(o.rows.unwrap_or_default());
                }
            p.scanning.set(false);
            p.render();
        });
    }

    fn switch(self: &Rc<Self>, id: &str) -> Option<gtk::Widget> {
        let st = self.st(id)?;
        let it = self.it(id)?;
        let sw = gtk::Switch::builder().active(st.value.as_bool() == Some(true)).sensitive(st.available).valign(gtk::Align::Center).build();
        let p = self.clone();
        let guard = Rc::new(Cell::new(false));
        sw.connect_active_notify(move |sw| {
            if guard.get() {
                return;
            }
            let want = sw.is_active();
            let (p, sw, guard, it) = (p.clone(), sw.clone(), guard.clone(), it.clone());
            glib::spawn_future_local(async move {
                let q = if want { it.confirm.clone() } else { it.confirm_off.clone() };
                if let Some(q) = q {
                    let verb = if want { "Activer" } else { "Désactiver" };
                    if !p.app.confirm(&format!("{verb} « {} » ?", it.title), &q, verb, !want).await {
                        guard.set(true);
                        sw.set_active(!want);
                        guard.set(false);
                        return;
                    }
                }
                sw.set_sensitive(false);
                p.run(&it.id, Value::Bool(want), false);
            });
        });
        Some(sw.upcast())
    }

    /// Ligne générique d'un élément du module (onglets détaillés).
    fn item_row(self: &Rc<Self>, id: &str) -> Option<gtk::Widget> {
        let it = self.it(id)?;
        let st = self.st(id)?;
        if it.level == Level::Hidden {
            return None;
        }
        let sub = st.detail.clone().or_else(|| (!st.available).then(|| st.reason.clone()).flatten()).or_else(|| it.subtitle.clone());
        let h = Some(st.health);
        let w: gtk::Widget = match &it.kind {
            ItemKind::Toggle => line(h, &it.title, sub.as_deref(), None, self.switch(id), None).upcast(),
            ItemKind::Choice { options } => {
                let opts = st.options.clone().unwrap_or_else(|| options.clone());
                let labels: Vec<&str> = opts.iter().map(|o| o.label.as_str()).collect();
                let dd = gtk::DropDown::from_strings(&labels);
                let cur = st.value.as_str().and_then(|v| opts.iter().position(|o| o.value == v)).unwrap_or(0);
                dd.set_selected(cur as u32);
                dd.set_sensitive(st.available);
                let (p, id2) = (self.clone(), id.to_string());
                dd.connect_selected_notify(move |dd| {
                    if let Some(o) = opts.get(dd.selected() as usize)
                        && dd.selected() as usize != cur {
                            p.run(&id2, Value::String(o.value.clone()), false);
                        }
                });
                line(h, &it.title, sub.as_deref(), None, Some(dd.upcast()), None).upcast()
            }
            ItemKind::Text { .. } => {
                let b = gtk::Button::builder().label("Modifier").sensitive(st.available).build();
                let (p, it2) = (self.clone(), it.clone());
                b.connect_clicked(move |_| {
                    let (p, it2) = (p.clone(), it2.clone());
                    glib::spawn_future_local(async move {
                        if let Some(v) = p.app.ask_text(&it2.title, it2.subtitle.as_deref().unwrap_or(""), false).await {
                            p.run(&it2.id, Value::String(v), false);
                        }
                    });
                });
                line(h, &it.title, sub.as_deref(), Some(&display_value(&st.value)), Some(b.upcast()), None).upcast()
            }
            ItemKind::Action { label, input, destructive } => {
                let b = gtk::Button::builder().label(label.as_str()).sensitive(st.available).build();
                if *destructive {
                    b.add_css_class("destructive-action");
                }
                let (p, it2, input) = (self.clone(), it.clone(), input.clone());
                b.connect_clicked(move |_| {
                    let (p, it2, input) = (p.clone(), it2.clone(), input.clone());
                    glib::spawn_future_local(async move {
                        let value = match &input {
                            Some(i) => match p.app.ask_input(&it2.title, i).await {
                                Some(v) => v,
                                None => return,
                            },
                            None => Value::Null,
                        };
                        if let Some(q) = &it2.confirm
                            && !p.app.confirm(&format!("{} ?", it2.title), q, "Continuer", false).await {
                                return;
                            }
                        p.run(&it2.id, value, true);
                    });
                });
                line(h, &it.title, sub.as_deref(), None, Some(b.upcast()), None).upcast()
            }
            ItemKind::Info | ItemKind::Number { .. } => {
                let v = if st.value.is_null() { String::new() } else { display_value(&st.value) };
                line(h, &it.title, sub.as_deref(), Some(&v), None, None).upcast()
            }
            ItemKind::List { empty } => {
                let bx = gtk::Box::new(gtk::Orientation::Vertical, 0);
                let rows = st.rows.clone().unwrap_or_default();
                if rows.is_empty() {
                    bx.append(&line(Some(st.health), &it.title, Some(st.detail.as_deref().or(empty.as_deref()).unwrap_or("Aucun")), None, None, None));
                }
                for r in rows {
                    bx.append(&self.list_row(&r));
                }
                bx.upcast()
            }
        };
        if it.level == Level::Advanced {
            w.add_css_class("rich-adv");
        }
        Some(w)
    }

    /// Ligne d'une liste, avec ses boutons d'action.
    fn list_row(self: &Rc<Self>, r: &Row) -> gtk::Box {
        let ctl = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        for a in r.more.iter().chain(r.action.iter()) {
            let b = gtk::Button::builder().label(a.label.as_str()).build();
            if a.destructive {
                b.add_css_class("destructive-action");
            }
            let (p, a) = (self.clone(), a.clone());
            b.connect_clicked(move |_| {
                let (p, a) = (p.clone(), a.clone());
                glib::spawn_future_local(async move {
                    let value = match &a.input {
                        Some(i) => match p.app.ask_input(&a.label, i).await {
                            Some(v) => serde_json::json!({ "target": a.value, "input": v }),
                            None => return,
                        },
                        None => a.value.clone(),
                    };
                    let action = p.it(&a.item).is_some_and(|i| i.kind.is_action());
                    p.run(&a.item, value, action);
                });
            });
            ctl.append(&b);
        }
        let has = ctl.first_child().is_some();
        line(Some(r.health), &r.title, r.subtitle.as_deref(), r.value.as_deref(), has.then(|| ctl.upcast()), None)
    }

    fn render(self: &Rc<Self>) {
        clear(&self.content);
        if self.schema.borrow().is_none() {
            self.content.append(&widgets::loading("Lecture de l'état du réseau…"));
            return;
        }
        match self.tab.get() {
            0 => self.overview_tab(),
            1 => self.generic_tab(&[("folder-symbolic", "Partage de fichiers", "Vos dossiers visibles par les autres ordinateurs", &["samba", "usershares", "my_shares", "share_folder", "smb_password"])]),
            2 => self.generic_tab(&[("utilities-terminal-symbolic", "Accès distant (SSH)", "Se connecter à cet ordinateur depuis un autre", &["ssh", "ssh_password", "ssh_root"])]),
            3 => self.devices_tab(),
            _ => self.generic_tab(&[
                ("computer-symbolic", "Cet ordinateur", "Nom et adresses sur le réseau", &["hostname", "addresses"]),
                ("folder-symbolic", "Partages avancés", "Samba et NFS", &["shares", "nfs", "exports"]),
                ("utilities-terminal-symbolic", "Sécurité SSH", "Comment on peut se connecter", &["ssh_password", "ssh_root"]),
            ]),
        }
    }

    fn two_columns(&self, cards: Vec<gtk::Box>) {
        let fb = gtk::FlowBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .homogeneous(true)
            .min_children_per_line(1)
            .max_children_per_line(2)
            .column_spacing(12)
            .row_spacing(12)
            .build();
        for c in cards {
            fb.append(&c);
        }
        // Deux colonnes dès que la fenêtre le permet
        rich::responsive_columns(&fb, 760);
        self.content.append(&fb);
    }

    fn generic_tab(self: &Rc<Self>, groups: &[(&str, &str, &str, &[&str])]) {
        let mut cards = Vec::new();
        for (icon, title, sub, ids) in groups {
            let (card, body) = rich::card(icon, title, sub);
            let rows = rich::rows();
            for id in *ids {
                if let Some(w) = self.item_row(id) {
                    rows.append(&w);
                }
            }
            if rows.first_child().is_none() {
                continue;
            }
            body.append(&rows);
            cards.push(card);
        }
        if cards.len() == 1 {
            self.content.append(&cards[0]);
        } else {
            self.two_columns(cards);
        }
    }

    fn overview_tab(self: &Rc<Self>) {
        let mut cards = vec![self.connectivity_card(), self.remote_card(), self.sharing_card(), self.visibility_card()];
        cards.retain(|c| c.first_child().is_some());
        self.two_columns(cards);
        self.content.append(&self.folders_card());
    }

    fn connectivity_card(self: &Rc<Self>) -> gtk::Box {
        let info = live::net_info();
        let sub = match &info {
            Some(n) => format!("Connexion {} · {}", if n.wifi { "Wi-Fi" } else { "Ethernet" }, n.iface),
            None => "Aucune connexion".into(),
        };
        let (card, body) = rich::card("network-wired-symbolic", "Connectivité", &sub);
        let speed = info.as_ref().and_then(|n| n.speed_mbps).map(|s| if s >= 1000 { format!("{} Gbit/s", s / 1000) } else { format!("{s} Mbit/s") });
        body.append(&widgets::label(speed.as_deref().unwrap_or("—"), &["rich-metric"]));
        let area = gtk::DrawingArea::builder().content_height(74).hexpand(true).build();
        let s = self.sampler.clone();
        area.set_draw_func(move |_, cr, w, h| draw_spark(cr, w as f64, h as f64, &s.borrow()));
        body.append(&area);
        let rates = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        rates.set_homogeneous(true);
        let down = widgets::label("↓ —", &["ov-rate-down", "rich-rate"]);
        let up = widgets::label("↑ —", &["ov-rate-up", "rich-rate"]);
        down.set_xalign(0.5);
        up.set_xalign(0.5);
        rates.append(&down);
        rates.append(&up);
        body.append(&rates);
        let addr = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        addr.add_css_class("rich-kv");
        let k = widgets::label("Adresse locale", &[]);
        k.set_hexpand(true);
        k.set_ellipsize(gtk::pango::EllipsizeMode::End);
        addr.append(&k);
        addr.append(&widgets::label(info.as_ref().and_then(|n| n.ipv4.clone()).as_deref().unwrap_or("—"), &["rich-kv-value"]));
        body.append(&addr);
        let (s, wa) = (self.sampler.clone(), area.downgrade());
        glib::timeout_add_local(Duration::from_millis(2000), move || {
            let Some(a) = wa.upgrade() else { return glib::ControlFlow::Break };
            let s = s.borrow();
            down.set_text(&format!("↓ {}", live::human_rate(s.down.back().copied().unwrap_or(0.0))));
            up.set_text(&format!("↑ {}", live::human_rate(s.up.back().copied().unwrap_or(0.0))));
            a.queue_draw();
            glib::ControlFlow::Continue
        });
        card
    }

    fn remote_card(self: &Rc<Self>) -> gtk::Box {
        let (card, body) = rich::card("utilities-terminal-symbolic", "Accès distant", "Connexion à cet ordinateur depuis un autre.");
        let rows = rich::rows();
        if let Some(st) = self.st("ssh") {
            rows.append(&line(Some(st.health), "Serveur SSH", st.detail.as_deref(), None, self.switch("ssh"), None));
        }
        body.append(&rows);
        if self.on("ssh") {
            let user = std::env::var("USER").unwrap_or_else(|_| "utilisateur".into());
            let ip = live::net_info().and_then(|n| n.ipv4).unwrap_or_else(|| "adresse".into());
            body.append(&widgets::label("Commande de connexion", &["ov-line-sub"]));
            body.append(&rich::command(&format!("ssh {user}@{ip}")));
        }
        let host = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        host.add_css_class("rich-kv");
        let k = widgets::label("Nom de l'ordinateur", &[]);
        k.set_hexpand(true);
        k.set_ellipsize(gtk::pango::EllipsizeMode::End);
        host.append(&k);
        let name = self.st("hostname").map(|s| display_value(&s.value)).unwrap_or_default();
        let v = widgets::label(&name, &["rich-kv-value"]);
        v.set_ellipsize(gtk::pango::EllipsizeMode::End);
        host.append(&v);
        let cfg = gtk::Button::builder().label("Configurer").build();
        cfg.add_css_class("rich-outline");
        let w = Rc::downgrade(self);
        cfg.connect_clicked(move |_| {
            if let Some(p) = w.upgrade() {
                p.go_tab(4);
            }
        });
        host.append(&cfg);
        body.append(&host);
        card
    }

    fn sharing_card(self: &Rc<Self>) -> gtk::Box {
        let (card, body) = rich::card("folder-remote-symbolic", "Partage de fichiers", "Partages sur le réseau local (Samba).");
        let rows = rich::rows();
        let shares = self.st("my_shares").and_then(|s| s.rows).unwrap_or_default();
        if let Some(st) = self.st("samba") {
            let n = shares.len();
            let count = format!("{n} dossier{} partagé{}", if n > 1 { "s" } else { "" }, if n > 1 { "s" } else { "" });
            rows.append(&line(Some(st.health), "Samba", Some(st.detail.as_deref().unwrap_or("")), Some(&count), self.switch("samba"), None));
        }
        for r in shares.iter().take(4) {
            let icon = gtk::Image::from_icon_name("folder-symbolic");
            let row = line(None, &r.title, r.subtitle.as_deref(), r.value.as_deref(), None, None);
            row.prepend(&icon);
            rows.append(&row);
        }
        body.append(&rows);
        if let Some(it) = self.it("share_folder") {
            let b = rich::outline("list-add-symbolic", "Partager un dossier");
            let (p, input) = (self.clone(), match &it.kind {
                ItemKind::Action { input, .. } => input.clone(),
                _ => None,
            });
            b.connect_clicked(move |_| {
                let (p, input) = (p.clone(), input.clone());
                glib::spawn_future_local(async move {
                    let v = match &input {
                        Some(i) => match p.app.ask_input("Partager un dossier", i).await {
                            Some(v) => v,
                            None => return,
                        },
                        None => Value::Null,
                    };
                    p.run("share_folder", v, true);
                });
            });
            body.append(&b);
        }
        card
    }

    fn device_icon(r: &Row) -> &'static str {
        let s = format!("{} {}", r.title, r.subtitle.clone().unwrap_or_default()).to_lowercase();
        if s.contains("imprim") || s.contains("ipp") || s.contains("print") {
            "printer-symbolic"
        } else if s.contains("télé") || s.contains("tv") || s.contains("cast") {
            "video-display-symbolic"
        } else if s.contains("ordinateur") || s.contains("partage") || s.contains("ssh") || s.contains("workstation") {
            "computer-symbolic"
        } else {
            "network-server-symbolic"
        }
    }

    fn visibility_card(self: &Rc<Self>) -> gtk::Box {
        let (card, body) = rich::card("network-workgroup-symbolic", "Visibilité réseau", "Découverte et visibilité des appareils.");
        let rows = rich::rows();
        for (id, title) in [("avahi", "Mac et Linux"), ("wsdd", "PC Windows")] {
            if let Some(st) = self.st(id) {
                rows.append(&line(Some(st.health), title, st.detail.as_deref(), None, self.switch(id), None));
            }
        }
        body.append(&rows);
        let icons = gtk::Box::new(gtk::Orientation::Horizontal, 14);
        icons.add_css_class("rich-devices");
        let devices = self.devices.borrow().clone();
        match &devices {
            Some(d) if !d.is_empty() => {
                for r in d.iter().take(6) {
                    let i = gtk::Image::from_icon_name(Self::device_icon(r));
                    i.set_pixel_size(24);
                    i.set_tooltip_text(Some(&r.title));
                    icons.append(&i);
                }
                let c = widgets::label(&format!("{} appareil{} détecté{}", d.len(), if d.len() > 1 { "s" } else { "" }, if d.len() > 1 { "s" } else { "" }), &[]);
                c.set_hexpand(true);
                c.set_xalign(1.0);
                icons.append(&c);
            }
            _ => icons.append(&widgets::label(if self.scanning.get() { "Recherche des appareils…" } else { "Aucun appareil détecté pour l'instant" }, &["ov-line-sub"])),
        }
        body.append(&icons);
        let b = rich::outline("system-search-symbolic", "Explorer le réseau");
        let w = Rc::downgrade(self);
        b.connect_clicked(move |_| {
            if let Some(p) = w.upgrade() {
                p.scan(true);
                p.go_tab(3);
            }
        });
        body.append(&b);
        card
    }

    fn folders_card(self: &Rc<Self>) -> gtk::Box {
        let (card, body) = rich::card("folder-remote-symbolic", "Dossiers réseau", "Accès rapides vers les partages d'autres ordinateurs.");
        if let Some(it) = self.it("open_network") {
            let link = gtk::Button::builder().build();
            let c = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            c.append(&gtk::Image::from_icon_name("folder-open-symbolic"));
            c.append(&gtk::Label::new(Some("Ouvrir un dossier…")));
            link.set_child(Some(&c));
            link.add_css_class("flat");
            let (p, input) = (self.clone(), match &it.kind {
                ItemKind::Action { input, .. } => input.clone(),
                _ => None,
            });
            link.connect_clicked(move |_| {
                let (p, input) = (p.clone(), input.clone());
                glib::spawn_future_local(async move {
                    let v = match &input {
                        Some(i) => match p.app.ask_input("Ouvrir un dossier réseau", i).await {
                            Some(v) => v,
                            None => return,
                        },
                        None => Value::Null,
                    };
                    p.run("open_network", v, true);
                });
            });
            rich::card_head_end(&card, &link);
        }
        let marks = self.st("network_bookmarks").and_then(|s| s.rows).unwrap_or_default();
        let fb = gtk::FlowBox::builder().selection_mode(gtk::SelectionMode::None).homogeneous(true).min_children_per_line(1).max_children_per_line(4).column_spacing(10).row_spacing(10).build();
        for r in &marks {
            let tile = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            tile.add_css_class("rich-tile");
            let i = gtk::Image::from_icon_name("folder-remote-symbolic");
            i.set_pixel_size(28);
            tile.append(&i);
            let t = gtk::Box::new(gtk::Orientation::Vertical, 0);
            t.set_hexpand(true);
            t.append(&widgets::label(&r.title, &["ov-line-title"]));
            if let Some(s) = &r.subtitle {
                let l = widgets::label(s, &["ov-line-sub"]);
                l.set_ellipsize(gtk::pango::EllipsizeMode::End);
                t.append(&l);
            }
            tile.append(&t);
            if let Some(a) = r.action.clone().or_else(|| r.more.first().cloned()) {
                let b = gtk::Button::from_icon_name("adw-external-link-symbolic");
                b.set_tooltip_text(Some(&a.label));
                b.add_css_class("flat");
                let p = self.clone();
                b.connect_clicked(move |_| {
                    let action = p.it(&a.item).is_some_and(|i| i.kind.is_action());
                    p.run(&a.item, a.value.clone(), action);
                });
                tile.append(&b);
            }
            fb.append(&tile);
        }
        if marks.is_empty() {
            body.append(&line(None, "Aucun dossier mémorisé", Some("Ouvrez le dossier partagé d'un autre ordinateur : il sera ajouté ici."), None, None, None));
        } else {
            body.append(&fb);
        }
        card
    }

    fn devices_tab(self: &Rc<Self>) {
        let (card, body) = rich::card("computer-symbolic", "Appareils du réseau", "Ordinateurs, imprimantes et téléviseurs trouvés sur le réseau local.");
        let rows = rich::rows();
        let devices = self.devices.borrow().clone().unwrap_or_default();
        if devices.is_empty() {
            rows.append(&line(None, if self.scanning.get() { "Recherche en cours…" } else { "Aucun appareil trouvé" }, None, None, None, None));
        }
        for r in &devices {
            let row = self.list_row(r);
            let i = gtk::Image::from_icon_name(Self::device_icon(r));
            row.prepend(&i);
            rows.append(&row);
        }
        body.append(&rows);
        let b = rich::outline("view-refresh-symbolic", "Rechercher à nouveau");
        let w = Rc::downgrade(self);
        b.connect_clicked(move |_| {
            if let Some(p) = w.upgrade() {
                p.scan(true);
            }
        });
        body.append(&b);
        self.content.append(&card);
        self.content.append(&self.folders_card());
    }
}

//! Page riche automatique d'un module, dans le style de Tsunagu :
//! bandeau illustré + état, onglets (Vue d'ensemble, une rubrique par onglet,
//! Réglages avancés), cartes lumineuses sur deux colonnes.
//!
//! Construite à partir du schéma que le module déclare : aucun module n'a à
//! être modifié. Les pages sur mesure (Tsunagu) restent possibles à côté.

use super::overview::{clear, line};
use super::rich;
use crate::app::App;
use crate::widgets;
use adw::prelude::*;
use gtk::glib;
use musubi_core::manifest::ModuleManifest;
use musubi_core::protocol::display_value;
use musubi_core::schema::{Health, Item, ItemKind, Level, ModuleSchema, ModuleState, Row, Section};
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

/// Nombre de réglages d'une rubrique montrés sur la vue d'ensemble.
const PREVIEW: usize = 4;

struct Page {
    app: Rc<App>,
    m: ModuleManifest,
    schema: RefCell<Option<ModuleSchema>>,
    state: RefCell<ModuleState>,
    content: gtk::Box,
    tabbar: gtk::Box,
    buttons: RefCell<Vec<gtk::ToggleButton>>,
    tab: Cell<usize>,
    hero: rich::Hero,
    built_tabs: RefCell<Vec<String>>,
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
    let description = m.description.clone().unwrap_or_else(|| m.summary.clone());
    let hero = rich::hero(m, &format!("{} · {description}", m.title));
    header.append(&hero.root);
    let tabbar = gtk::Box::new(gtk::Orientation::Vertical, 0);
    header.append(&tabbar);
    let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
    root.append(&content);

    let page = Rc::new(Page {
        app: app.clone(),
        m: m.clone(),
        schema: RefCell::new(app.schemas.borrow().get(&m.id).cloned()),
        state: RefCell::new(app.states.borrow().get(&m.id).cloned().unwrap_or_default()),
        content,
        tabbar,
        buttons: RefCell::new(Vec::new()),
        tab: Cell::new(0),
        hero,
        built_tabs: RefCell::new(Vec::new()),
    });
    page.rebuild();
    // Captures de contrôle : onglet choisi d'emblée
    if let Some(n) = std::env::var("MUSUBI_CAPTURE_TAB").ok().and_then(|v| v.parse::<usize>().ok()) {
        let p = page.clone();
        glib::timeout_add_local_once(Duration::from_millis(2500), move || p.go_tab(n));
    }
    let p = page.clone();
    glib::spawn_future_local(async move {
        p.reload().await;
    });
    // Garde la page en vie tant qu'elle est affichée (contrôles, actions en cours)
    let weak_root = root.downgrade();
    let keep = page.clone();
    glib::timeout_add_local(Duration::from_secs(5), move || {
        let _ = &keep;
        if weak_root.upgrade().is_none() { glib::ControlFlow::Break } else { glib::ControlFlow::Continue }
    });
    let scroll = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(&root).build();
    let page_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
    page_box.append(&header);
    page_box.append(&scroll);
    page_box.upcast()
}

/// Icône d'une rubrique d'après son nom.
fn section_icon(s: &Section) -> &'static str {
    let t = format!("{} {}", s.id, s.title).to_lowercase();
    let map: &[(&[&str], &str)] = &[
        (&["durée du démarrage"], "preferences-system-time-symbolic"),
        (&["sécurité du démarrage"], "security-high-symbolic"),
        (&["menu de démarrage"], "view-list-symbolic"),
        (&["redémarrer une fois"], "system-reboot-symbolic"),
        (&["options du noyau"], "document-properties-symbolic"),
        (&["noyaux installés"], "application-x-firmware-symbolic"),
        (&["memory", "mémoire"], "media-flash-symbolic"),
        (&["processeur", "performance"], "power-profile-performance-symbolic"),
        (&["composant"], "application-x-firmware-symbolic"),
        (&["proposition"], "folder-download-symbolic"),
        (&["viennent", "sources"], "security-high-symbolic"),
        (&["montage", "mount"], "drive-removable-media-symbolic"),
        (&["disque", "disk"], "drive-harddisk-symbolic"),
        (&["partag", "share"], "folder-remote-symbolic"),
        (&["distan", "remote", "ssh"], "utilities-terminal-symbolic"),
        (&["impri", "print"], "printer-symbolic"),
        (&["scan", "numéris"], "scanner-symbolic"),
        (&["pilote", "driver"], "system-software-install-symbolic"),
        (&["manette", "controller", "joystick", "volant"], "input-gaming-symbolic"),
        (&["écran", "display", "screen"], "video-display-symbolic"),
        (&["mise", "update"], "software-update-available-symbolic"),
        (&["sauvegard", "backup", "restaur", "retrouver"], "drive-harddisk-symbolic"),
        (&["son", "audio", "sortie", "qualité", "pipewire", "stack"], "audio-speakers-symbolic"),
        (&["santé", "health"], "applications-system-symbolic"),
        (&["nettoy", "clean", "entretien", "upkeep"], "edit-clear-all-symbolic"),
        (&["service"], "system-run-symbolic"),
        (&["steam", "jeu", "proton", "tuning"], "input-gaming-symbolic"),
        (&["graphi", "gpu", "vulkan"], "video-display-symbolic"),
        (&["ordinateur", "machine", "this"], "computer-symbolic"),
        (&["bureau", "desktop"], "preferences-desktop-display-symbolic"),
        (&["transfert"], "folder-download-symbolic"),
        (&["visib", "discovery", "réseau"], "network-workgroup-symbolic"),
    ];
    for (keys, icon) in map {
        if keys.iter().any(|k| t.contains(k)) {
            return icon;
        }
    }
    "preferences-system-symbolic"
}

impl Page {
    fn st(&self, id: &str) -> Option<musubi_core::schema::ItemState> {
        self.state.borrow().items.get(id).cloned()
    }
    fn it(&self, id: &str) -> Option<Item> {
        self.schema.borrow().as_ref().and_then(|s| s.item(id).cloned())
    }

    /// Rubriques de la page : (section, réglages standard, réglages avancés).
    fn sections(&self) -> Vec<(Section, Vec<Item>, Vec<Item>)> {
        let Some(schema) = self.schema.borrow().clone() else { return vec![] };
        schema
            .sections
            .iter()
            .filter(|s| s.level != Level::Hidden)
            .map(|s| {
                let visible = |i: &&Item| i.level != Level::Hidden && self.st(&i.id).is_some_and(|st| st.available || !st.value.is_null() || st.rows.is_some() || st.reason.is_some());
                // Mode avancé : chaque réglage avancé reste dans sa rubrique (titre en couleur),
                // au lieu d'un onglet « Réglages avancés » séparé où on ne le cherche pas
                if self.app.advanced.get() {
                    let all: Vec<Item> = s.items.iter().filter(visible).cloned().collect();
                    return (s.clone(), all, vec![]);
                }
                let std: Vec<Item> = if s.level == Level::Standard { s.items.iter().filter(visible).filter(|i| i.level == Level::Standard).cloned().collect() } else { vec![] };
                let adv: Vec<Item> = s.items.iter().filter(visible).filter(|i| s.level == Level::Advanced || i.level == Level::Advanced).cloned().collect();
                (s.clone(), std, adv)
            })
            .filter(|(_, a, b)| !a.is_empty() || !b.is_empty())
            .collect()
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
        self.rebuild();
    }

    /// État global du module dans la pastille du bandeau.
    fn update_hero(&self) {
        let st = self.state.borrow();
        let issues: Vec<Health> = st.items.values().map(|s| s.health).filter(|h| matches!(h, Health::Error | Health::Warning)).collect();
        if st.items.is_empty() {
            return;
        }
        let worst = if issues.contains(&Health::Error) { Health::Error } else if issues.is_empty() { Health::Good } else { Health::Warning };
        let (title, sub) = match worst {
            Health::Good => ("Tout va bien".to_string(), self.m.title.clone()),
            _ => (
                if worst == Health::Error { "À réparer".into() } else { "À regarder".into() },
                format!("{} point{} à voir", issues.len(), if issues.len() > 1 { "s" } else { "" }),
            ),
        };
        self.hero.set_status(worst, &title, &sub);
        self.app.set_health(&self.m.id, worst);
    }

    /// Onglets (reconstruits si les rubriques changent), puis le contenu de l'onglet courant.
    fn rebuild(self: &Rc<Self>) {
        self.update_hero();
        let sections = self.sections();
        let has_adv = !crate::app::simple_mode() && sections.iter().any(|(_, _, a)| !a.is_empty());
        let mut names: Vec<(String, String)> = vec![("view-grid-symbolic".into(), "Vue d'ensemble".into())];
        for (s, std, _) in &sections {
            if !std.is_empty() {
                names.push((section_icon(s).into(), s.title.clone()));
            }
        }
        if has_adv {
            names.push(("preferences-system-symbolic".into(), "Réglages avancés".into()));
        }
        let keys: Vec<String> = names.iter().map(|n| n.1.clone()).collect();
        if *self.built_tabs.borrow() != keys {
            clear(&self.tabbar);
            let list: Vec<(&str, &str)> = names.iter().map(|(i, l)| (i.as_str(), l.as_str())).collect();
            let (bar, buttons) = rich::tabs(&list);
            if self.tab.get() >= buttons.len() {
                self.tab.set(0);
            }
            buttons[self.tab.get()].set_active(true);
            for (i, b) in buttons.iter().enumerate() {
                let w = Rc::downgrade(self);
                b.connect_toggled(move |b| {
                    if b.is_active()
                        && let Some(p) = w.upgrade() {
                            p.tab.set(i);
                            p.render();
                        }
                });
            }
            // Une seule rubrique : pas besoin d'onglets
            bar.set_visible(buttons.len() > 2 || has_adv);
            self.tabbar.append(&bar);
            *self.buttons.borrow_mut() = buttons;
            *self.built_tabs.borrow_mut() = keys;
        }
        self.render();
    }

    fn go_tab(self: &Rc<Self>, i: usize) {
        if let Some(b) = self.buttons.borrow().get(i) {
            b.set_active(true);
        }
    }

    fn render(self: &Rc<Self>) {
        clear(&self.content);
        if self.schema.borrow().is_none() {
            self.content.append(&widgets::loading("Lecture de l'état…"));
            return;
        }
        let sections = self.sections();
        let std_sections: Vec<&(Section, Vec<Item>, Vec<Item>)> = sections.iter().filter(|(_, s, _)| !s.is_empty()).collect();
        let tab = self.tab.get();
        if tab == 0 {
            // Vue d'ensemble : une carte par rubrique, ses premiers réglages
            let mut cards = Vec::new();
            for (n, (s, std, _)) in std_sections.iter().enumerate() {
                let (card, body) = rich::card(section_icon(s), &s.title, s.description.as_deref().unwrap_or(""));
                let rows = rich::rows();
                for it in std.iter().take(PREVIEW) {
                    if let Some(w) = self.item_row(it, true) {
                        rows.append(&w);
                    }
                }
                body.append(&rows);
                if std.len() > PREVIEW {
                    let more = rich::outline("go-next-symbolic", &format!("Voir tout ({})", std.len()));
                    let w = Rc::downgrade(self);
                    more.connect_clicked(move |_| {
                        if let Some(p) = w.upgrade() {
                            p.go_tab(n + 1);
                        }
                    });
                    body.append(&more);
                }
                cards.push(card);
            }
            if std_sections.is_empty() {
                self.content.append(&line(None, "Tous les réglages de ce module sont avancés", Some("Ouvrez l'onglet « Réglages avancés »."), None, None, None));
            }
            self.columns(cards);
        } else if tab <= std_sections.len() {
            let (s, std, _) = std_sections[tab - 1];
            let (card, body) = rich::card(section_icon(s), &s.title, s.description.as_deref().unwrap_or(""));
            let rows = rich::rows();
            for it in std {
                if let Some(w) = self.item_row(it, false) {
                    rows.append(&w);
                }
            }
            body.append(&rows);
            self.content.append(&card);
        } else {
            let mut cards = Vec::new();
            for (s, _, adv) in sections.iter().filter(|(_, _, a)| !a.is_empty()) {
                let (card, body) = rich::card(section_icon(s), &s.title, "Réglages techniques");
                let rows = rich::rows();
                for it in adv {
                    if let Some(w) = self.item_row(it, false) {
                        rows.append(&w);
                    }
                }
                body.append(&rows);
                cards.push(card);
            }
            self.columns(cards);
        }
    }

    fn columns(&self, cards: Vec<gtk::Box>) {
        if cards.len() == 1 {
            self.content.append(&cards[0]);
            return;
        }
        let fb = gtk::FlowBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .homogeneous(true)
            .min_children_per_line(1)
            .max_children_per_line(2)
            .column_spacing(12)
            .row_spacing(12)
            .valign(gtk::Align::Start)
            .build();
        rich::responsive_columns(&fb, 760);
        for c in cards {
            c.set_valign(gtk::Align::Fill);
            fb.append(&c);
        }
        self.content.append(&fb);
    }

    /// Exécute un réglage ou une action, montre ses résultats, puis relit l'état.
    fn run(self: &Rc<Self>, id: &str, value: Value, action: bool, progress: Option<gtk::Label>) {
        let p = self.clone();
        let id = id.to_string();
        glib::spawn_future_local(async move {
            let schema = p.schema.borrow().clone();
            let Some(schema) = schema else { return };
            let o = p
                .app
                .execute(&p.m, &schema, &id, value, action, "", move |msg, f| {
                    if let Some(l) = &progress {
                        l.set_visible(true);
                        l.set_text(&match f {
                            Some(f) => format!("{msg} ({:.0} %)", f * 100.0),
                            None => msg.to_string(),
                        });
                    }
                })
                .await;
            if o.rows.as_ref().is_some_and(|r| !r.is_empty()) {
                let title = p.it(&id).map(|i| i.title).unwrap_or(id);
                p.app.show_rows(&title, &o);
            }
            if o.reload {
                // Le module a changé son schéma (appareil détecté…)
                p.app.schemas.borrow_mut().remove(&p.m.id);
                *p.schema.borrow_mut() = None;
                p.built_tabs.borrow_mut().clear();
            }
            p.reload().await;
        });
    }

    fn switch(self: &Rc<Self>, it: &Item, on: bool, sensitive: bool) -> gtk::Widget {
        let sw = gtk::Switch::builder().active(on).sensitive(sensitive).valign(gtk::Align::Center).build();
        let p = self.clone();
        let guard = Rc::new(Cell::new(false));
        let it = it.clone();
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
                p.run(&it.id, Value::Bool(want), false, None);
            });
        });
        sw.upcast()
    }

    /// Ligne d'un réglage ; `compact` (vue d'ensemble) : listes limitées à 3 lignes.
    fn item_row(self: &Rc<Self>, it: &Item, compact: bool) -> Option<gtk::Widget> {
        let st = self.st(&it.id)?;
        let sub = st.detail.clone().or_else(|| (!st.available).then(|| st.reason.clone()).flatten()).or_else(|| it.subtitle.clone());
        let h = Some(st.health);
        let w: gtk::Widget = match &it.kind {
            ItemKind::Toggle => line(h, &it.title, sub.as_deref(), None, Some(self.switch(it, st.value.as_bool() == Some(true), st.available)), None).upcast(),
            ItemKind::Number { min, max, step, unit } => {
                let sc = gtk::Scale::with_range(gtk::Orientation::Horizontal, *min, *max, step.max(0.01));
                sc.set_value(st.value.as_f64().unwrap_or(*min));
                sc.set_width_request(150);
                sc.set_draw_value(false);
                sc.set_sensitive(st.available);
                let unit = unit.clone();
                let fmt = move |v: f64| format!("{v}{}", unit.as_deref().map(|u| format!(" {u}")).unwrap_or_default());
                let val = widgets::label(&fmt(st.value.as_f64().unwrap_or(*min)), &["ov-line-value"]);
                let bx = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                bx.append(&sc);
                bx.append(&val);
                let pending: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
                let (p, id) = (self.clone(), it.id.clone());
                sc.connect_value_changed(move |sc| {
                    let v = sc.value().round();
                    val.set_text(&fmt(v));
                    if let Some(s) = pending.borrow_mut().take() {
                        s.remove();
                    }
                    let (p, id, p2) = (p.clone(), id.clone(), pending.clone());
                    *pending.borrow_mut() = Some(glib::timeout_add_local_once(Duration::from_millis(450), move || {
                        p2.borrow_mut().take();
                        p.run(&id, serde_json::json!(v), false, None);
                    }));
                });
                line(h, &it.title, sub.as_deref(), None, Some(bx.upcast()), None).upcast()
            }
            ItemKind::Choice { options } => {
                let opts = st.options.clone().unwrap_or_else(|| options.clone());
                let labels: Vec<&str> = opts.iter().map(|o| o.label.as_str()).collect();
                let dd = gtk::DropDown::from_strings(&labels);
                let cur = st.value.as_str().and_then(|v| opts.iter().position(|o| o.value == v));
                dd.set_selected(cur.map(|c| c as u32).unwrap_or(gtk::INVALID_LIST_POSITION));
                dd.set_sensitive(st.available && !opts.is_empty());
                let (p, it2) = (self.clone(), it.clone());
                dd.connect_selected_notify(move |dd| {
                    let i = dd.selected() as usize;
                    if Some(i) != cur
                        && let Some(o) = opts.get(i) {
                            let (p, it2, v) = (p.clone(), it2.clone(), o.value.clone());
                            glib::spawn_future_local(async move {
                                if let Some(q) = &it2.confirm
                                    && !p.app.confirm(&format!("{} ?", it2.title), q, "Modifier", false).await {
                                        p.rebuild();
                                        return;
                                    }
                                p.run(&it2.id, Value::String(v), false, None);
                            });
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
                            p.run(&it2.id, Value::String(v), false, None);
                        }
                    });
                });
                line(h, &it.title, sub.as_deref(), Some(&display_value(&st.value)), Some(b.upcast()), None).upcast()
            }
            ItemKind::Action { label, input, destructive } => {
                let done = !st.available && st.value.as_bool() == Some(true);
                let b = gtk::Button::builder().label(if done { st.reason.as_deref().unwrap_or("Fait") } else { label.as_str() }).sensitive(st.available).build();
                if *destructive {
                    b.add_css_class("destructive-action");
                }
                let progress = widgets::label("", &["ov-line-sub", "rich-progress"]);
                progress.set_visible(false);
                progress.set_ellipsize(gtk::pango::EllipsizeMode::End);
                let (p, it2, input, destructive, prog) = (self.clone(), it.clone(), input.clone(), *destructive, progress.clone());
                b.connect_clicked(move |b| {
                    let (p, it2, input, b, prog) = (p.clone(), it2.clone(), input.clone(), b.clone(), prog.clone());
                    glib::spawn_future_local(async move {
                        let value = match &input {
                            Some(i) => match p.app.ask_input(&it2.title, i).await {
                                Some(v) => v,
                                None => return,
                            },
                            None => Value::Null,
                        };
                        let q = it2.confirm.clone().or_else(|| destructive.then(|| "Cette opération ne peut pas être annulée.".to_string()));
                        if let Some(q) = q
                            && !p.app.confirm(&format!("{} ?", it2.title), &q, "Continuer", destructive).await {
                                return;
                            }
                        b.set_sensitive(false);
                        p.run(&it2.id, value, true, Some(prog));
                    });
                });
                let row = line(h, &it.title, if done { st.detail.as_deref() } else { sub.as_deref() }, None, Some(b.upcast()), None);
                let bx = gtk::Box::new(gtk::Orientation::Vertical, 0);
                bx.append(&row);
                progress.set_margin_start(28);
                progress.set_margin_bottom(6);
                bx.append(&progress);
                bx.upcast()
            }
            ItemKind::Info => {
                let v = if st.value.is_null() { String::new() } else { display_value(&st.value) };
                let s = if st.available { st.detail.clone() } else { st.reason.clone() };
                line(h, &it.title, s.as_deref(), Some(&v), None, None).upcast()
            }
            ItemKind::List { empty } => {
                let bx = gtk::Box::new(gtk::Orientation::Vertical, 0);
                let rows = st.rows.clone().unwrap_or_default();
                if rows.is_empty() {
                    let text = st.detail.clone().or_else(|| (!st.available).then(|| st.reason.clone()).flatten()).or_else(|| empty.clone()).unwrap_or_else(|| "Aucun".into());
                    bx.append(&line(Some(st.health), &it.title, Some(&text), None, None, None));
                } else {
                    let head = line(None, &it.title, st.detail.as_deref(), Some(&rows.len().to_string()), None, None);
                    head.add_css_class("rich-list-head");
                    bx.append(&head);
                    let limit = if compact { 3 } else { usize::MAX };
                    for r in rows.iter().take(limit) {
                        bx.append(&self.list_row(r));
                    }
                    if compact && rows.len() > 3 {
                        let n = rows.len() - 3;
                        bx.append(&line(None, &format!("… et {n} autre{}", if n > 1 { "s" } else { "" }), None, None, None, None));
                    }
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
        // Avancement d'une action lancée depuis la ligne (test de disque…)
        let progress = widgets::label("", &["ov-line-sub", "rich-progress"]);
        progress.set_visible(false);
        progress.set_ellipsize(gtk::pango::EllipsizeMode::End);
        progress.set_xalign(0.0);
        progress.set_margin_start(28);
        progress.set_margin_bottom(6);
        for a in r.more.iter().chain(r.action.iter()) {
            let b = gtk::Button::builder().label(a.label.as_str()).build();
            if a.destructive {
                b.add_css_class("destructive-action");
            }
            let (p, a, title, prog) = (self.clone(), a.clone(), r.title.clone(), progress.clone());
            b.connect_clicked(move |b| {
                let (p, a, title, prog, b) = (p.clone(), a.clone(), title.clone(), prog.clone(), b.clone());
                glib::spawn_future_local(async move {
                    if a.destructive
                        && !p.app.confirm(&format!("{} « {title} » ?", a.label), "Cette opération ne peut pas être annulée depuis l'historique.", &a.label, true).await {
                            return;
                        }
                    let value = match &a.input {
                        Some(i) => match p.app.ask_input(&a.label, i).await {
                            Some(v) => serde_json::json!({ "target": a.value, "input": v }),
                            None => return,
                        },
                        None => a.value.clone(),
                    };
                    let action = p.it(&a.item).is_some_and(|i| i.kind.is_action());
                    b.set_sensitive(false);
                    prog.set_visible(true);
                    prog.set_text("Démarrage…");
                    p.run(&a.item, value, action, Some(prog));
                });
            });
            ctl.append(&b);
        }
        let has = ctl.first_child().is_some();
        let row = line(Some(r.health), &r.title, r.subtitle.as_deref(), r.value.as_deref(), has.then(|| ctl.upcast()), None);
        row.add_css_class("rich-list-row");
        if let Some(m) = r.meter {
            // Jauge sous le texte (usure d'un disque…)
            let bar = gtk::LevelBar::builder().min_value(0.0).max_value(1.0).value(m).build();
            bar.add_offset_value("low", 0.7);
            bar.add_offset_value("high", 0.9);
            bar.add_offset_value("full", 1.0);
            bar.add_css_class("rich-meter");
            if r.health == Health::Warning || r.health == Health::Error {
                bar.add_css_class("warning");
            }
            let col = gtk::Box::new(gtk::Orientation::Vertical, 2);
            col.append(&row);
            bar.set_margin_start(28);
            bar.set_margin_end(10);
            bar.set_margin_bottom(8);
            col.append(&bar);
            col.append(&progress);
            let out = gtk::Box::new(gtk::Orientation::Vertical, 0);
            out.append(&col);
            return out;
        }
        let out = gtk::Box::new(gtk::Orientation::Vertical, 0);
        out.append(&row);
        out.append(&progress);
        out
    }
}

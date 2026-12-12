//! Vue d'ensemble : un aperçu du système qu'on comprend d'un coup d'œil.
//!
//! - en-tête (salutation) et bande de conseils ;
//! - bande d'état : une pastille par domaine ;
//! - raccourcis : les interrupteurs du quotidien ;
//! - cartes en colonnes « maçonnées » (leur nombre suit la largeur) :
//!   « À réparer », Réseau, Mon ordinateur, Stockage, puis une carte par module
//!   (section `[overview]` de son manifeste).
//!
//! Réseau, processeur, mémoire et température sont lus localement toutes les
//! 2 secondes (/proc, /sys), sans lancer de module.

use crate::app::{App, Route};
use crate::live::{self, Sampler};
use crate::widgets;
use adw::prelude::*;
use gtk::glib;
use musubi_core::manifest::{ModuleKind, ModuleManifest, Overview};
use musubi_core::protocol::display_value;
use musubi_core::schema::{Health, Item, ItemKind, ItemState, Level, ModuleSchema, ModuleState};
use musubi_core::system::{SystemInfo, human_bytes, human_duration};
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::{Rc, Weak};
use std::time::Duration;

const COL_WIDTH: i32 = 360;
const GAP: i32 = 12;

/* ───────────── Colonnes maçonnées ───────────── */

const ORDER_KEY: &str = "vue-ordre";
const HIDDEN_KEY: &str = "vue-masquees";
/// Carte toujours en tête, jamais masquée.
const REPAIR: &str = "repair";

/// Cartes réparties dans N colonnes : chaque carte va dans la colonne la moins haute.
/// Chacun peut réordonner ou masquer les cartes (« Personnaliser ») ; le choix est mémorisé.
struct Masonry {
    root: gtk::Box,
    /// (clé, titre, carte enveloppée)
    cards: RefCell<Vec<(String, String, gtk::Widget)>>,
    bars: RefCell<Vec<gtk::Widget>>,
    n: Cell<usize>,
    order: RefCell<Vec<String>>,
    hidden: RefCell<Vec<String>>,
    editing: Cell<bool>,
    on_change: RefCell<Option<Box<dyn Fn()>>>,
}

fn pref_list(key: &str) -> Vec<String> {
    crate::app::pref(key).unwrap_or_default().split(',').filter(|s| !s.is_empty()).map(str::to_string).collect()
}

impl Masonry {
    fn new() -> Rc<Self> {
        let root = gtk::Box::new(gtk::Orientation::Horizontal, GAP);
        root.set_homogeneous(true);
        root.set_valign(gtk::Align::Start);
        Rc::new(Masonry {
            root,
            cards: RefCell::new(Vec::new()),
            bars: RefCell::new(Vec::new()),
            n: Cell::new(0),
            order: RefCell::new(pref_list(ORDER_KEY)),
            hidden: RefCell::new(pref_list(HIDDEN_KEY)),
            editing: Cell::new(false),
            on_change: RefCell::new(None),
        })
    }

    /// Enveloppe la carte avec ses boutons d'édition (◀ ▶ ✕), visibles en mode « Personnaliser ».
    fn wrap(self: &Rc<Self>, key: &str, w: &gtk::Widget) -> gtk::Widget {
        let ov = gtk::Overlay::new();
        ov.set_child(Some(w));
        if key == REPAIR {
            return ov.upcast();
        }
        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        bar.add_css_class("ov-edit-bar");
        bar.set_halign(gtk::Align::End);
        bar.set_valign(gtk::Align::Start);
        bar.set_margin_top(8);
        bar.set_margin_end(8);
        for (icon, tip, action) in [
            ("go-previous-symbolic", "Avancer la carte", -1i32),
            ("go-next-symbolic", "Reculer la carte", 1),
            ("window-close-symbolic", "Masquer la carte", 0),
        ] {
            let b = gtk::Button::from_icon_name(icon);
            b.set_tooltip_text(Some(tip));
            b.add_css_class("circular");
            b.add_css_class("osd");
            let (wm, k) = (Rc::downgrade(self), key.to_string());
            b.connect_clicked(move |_| {
                let Some(m) = wm.upgrade() else { return };
                if action == 0 { m.hide(&k) } else { m.move_card(&k, action) }
            });
            bar.append(&b);
        }
        bar.set_visible(self.editing.get());
        ov.add_overlay(&bar);
        self.bars.borrow_mut().push(bar.upcast());
        ov.upcast()
    }

    fn push(self: &Rc<Self>, key: &str, title: &str, w: &impl IsA<gtk::Widget>) {
        let wrapped = self.wrap(key, w.upcast_ref());
        self.cards.borrow_mut().push((key.to_string(), title.to_string(), wrapped));
        self.layout();
        self.changed();
    }

    fn remove_key(&self, key: &str) {
        self.cards.borrow_mut().retain(|c| c.0 != key);
        self.layout();
    }

    /// Cartes affichées, dans l'ordre choisi (« À regarder » toujours en tête).
    fn visible_ordered(&self) -> Vec<(String, gtk::Widget)> {
        let order = self.order.borrow();
        let hidden = self.hidden.borrow();
        let mut v: Vec<(usize, usize, String, gtk::Widget)> = self
            .cards
            .borrow()
            .iter()
            .enumerate()
            .filter(|(_, c)| c.0 == REPAIR || !hidden.contains(&c.0))
            .map(|(i, c)| {
                let rank = if c.0 == REPAIR { 0 } else { order.iter().position(|o| *o == c.0).map(|p| p + 1).unwrap_or(10_000 + i) };
                (rank, i, c.0.clone(), c.2.clone())
            })
            .collect();
        v.sort_by_key(|x| (x.0, x.1));
        v.into_iter().map(|x| (x.2, x.3)).collect()
    }

    fn columns_for(width: i32) -> usize {
        ((width + GAP) / (COL_WIDTH + GAP)).clamp(1, 4) as usize
    }

    /// Recalcule la répartition (largeur changée, carte ajoutée, déplacée ou modifiée).
    fn layout(&self) {
        let width = super::rich::available_width(&self.root, 32);
        let n = if width > 0 { Self::columns_for(width) } else { self.n.get().max(2) };
        self.n.set(n);
        while let Some(col) = self.root.first_child() {
            if let Ok(b) = col.clone().downcast::<gtk::Box>() {
                while let Some(c) = b.first_child() {
                    b.remove(&c);
                }
            }
            self.root.remove(&col);
        }
        let cols: Vec<gtk::Box> = (0..n)
            .map(|_| {
                let c = gtk::Box::new(gtk::Orientation::Vertical, GAP);
                c.set_valign(gtk::Align::Start);
                self.root.append(&c);
                c
            })
            .collect();
        let col_w = if width > 0 { (width - GAP * (n as i32 - 1)) / n as i32 } else { COL_WIDTH };
        let mut heights = vec![0; n];
        for (_, card) in self.visible_ordered() {
            let (_, nat, _, _) = card.measure(gtk::Orientation::Vertical, col_w.max(200));
            let i = (0..n).min_by_key(|i| heights[*i]).unwrap_or(0);
            cols[i].append(&card);
            heights[i] += nat + GAP;
        }
    }

    fn save(&self) {
        crate::app::set_pref(ORDER_KEY, &self.order.borrow().join(","));
        crate::app::set_pref(HIDDEN_KEY, &self.hidden.borrow().join(","));
    }

    fn changed(&self) {
        if let Some(f) = self.on_change.borrow().as_ref() {
            f();
        }
    }

    fn move_card(&self, key: &str, delta: i32) {
        let mut keys: Vec<String> = self.visible_ordered().into_iter().map(|c| c.0).filter(|k| k != REPAIR).collect();
        let Some(i) = keys.iter().position(|k| k == key) else { return };
        let j = i as i32 + delta;
        if j < 0 || j >= keys.len() as i32 {
            return;
        }
        keys.swap(i, j as usize);
        // Les cartes masquées gardent leur place relative à la suite
        let rest: Vec<String> = self.order.borrow().iter().filter(|k| !keys.contains(k)).cloned().collect();
        keys.extend(rest);
        *self.order.borrow_mut() = keys;
        self.save();
        self.layout();
    }

    fn hide(&self, key: &str) {
        if key != REPAIR && !self.hidden.borrow().iter().any(|k| k == key) {
            self.hidden.borrow_mut().push(key.to_string());
            self.save();
            self.layout();
            self.changed();
        }
    }

    fn show(&self, key: &str) {
        self.hidden.borrow_mut().retain(|k| k != key);
        self.save();
        self.layout();
        self.changed();
    }

    fn reset(&self) {
        self.order.borrow_mut().clear();
        self.hidden.borrow_mut().clear();
        self.save();
        self.layout();
        self.changed();
    }

    fn set_editing(&self, on: bool) {
        self.editing.set(on);
        for b in self.bars.borrow().iter() {
            b.set_visible(on);
        }
        if on { self.root.add_css_class("editing") } else { self.root.remove_css_class("editing") }
        self.changed();
    }

    /// Cartes masquées : (clé, titre).
    fn hidden_cards(&self) -> Vec<(String, String)> {
        let hidden = self.hidden.borrow();
        self.cards.borrow().iter().filter(|c| hidden.contains(&c.0)).map(|c| (c.0.clone(), c.1.clone())).collect()
    }
}

/* ───────────── Éléments communs ───────────── */

fn card_frame(icon: gtk::Widget, title: &str, sub: &str) -> (gtk::Box, gtk::Box, gtk::Label) {
    let card = gtk::Box::new(gtk::Orientation::Vertical, 10);
    card.add_css_class("ov-card");
    let head = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    head.append(&icon);
    let t = gtk::Box::new(gtk::Orientation::Vertical, 0);
    t.set_hexpand(true);
    t.set_valign(gtk::Align::Center);
    t.append(&widgets::label(title, &["ov-card-title"]));
    let s = widgets::para(sub, &["ov-card-sub"]);
    t.append(&s);
    head.append(&t);
    card.append(&head);
    let rows = gtk::Box::new(gtk::Orientation::Vertical, 0);
    rows.add_css_class("ov-rows");
    card.append(&rows);
    (card, rows, s)
}

fn round_icon(name: &str, class: &str) -> gtk::Widget {
    widgets::badge(name, class)
}

pub(crate) fn dot(h: Health) -> gtk::Widget {
    let d = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    d.add_css_class("ov-dot");
    d.add_css_class(match h {
        Health::Good => "good",
        Health::Warning => "warning",
        Health::Error => "error",
        _ => "neutral",
    });
    d.set_valign(gtk::Align::Center);
    d.upcast()
}

/// Ligne : point d'état · libellé (+ précision) · valeur · contrôle · ›.
pub(crate) fn line(h: Option<Health>, title: &str, sub: Option<&str>, value: Option<&str>, control: Option<gtk::Widget>, go: Option<(Weak<App>, Route)>) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    row.add_css_class("ov-line");
    if let Some(h) = h {
        row.append(&dot(h));
    }
    let t = gtk::Box::new(gtk::Orientation::Vertical, 0);
    t.set_hexpand(true);
    t.set_valign(gtk::Align::Center);
    let tl = widgets::para(title, &["ov-line-title"]);
    tl.set_lines(2);
    tl.set_ellipsize(gtk::pango::EllipsizeMode::End);
    t.append(&tl);
    // Valeur longue (« 334 Gio libres sur 929 Gio ») : sous le titre plutôt qu'à côté
    let long = value.is_some_and(|v| v.chars().count() > 16);
    let merged;
    let sub = if long {
        merged = match sub.filter(|s| !s.is_empty()) {
            Some(s) => format!("{} · {s}", value.unwrap_or_default()),
            None => value.unwrap_or_default().to_string(),
        };
        Some(merged.as_str())
    } else {
        sub
    };
    let value = if long { None } else { value };
    if let Some(s) = sub.filter(|s| !s.is_empty()) {
        let sl = widgets::para(s, &["ov-line-sub"]);
        sl.set_lines(2);
        sl.set_ellipsize(gtk::pango::EllipsizeMode::End);
        t.append(&sl);
    }
    row.append(&t);
    if let Some(v) = value.filter(|v| !v.is_empty()) {
        let vl = widgets::label(v, &["ov-line-value"]);
        vl.set_valign(gtk::Align::Center);
        vl.set_ellipsize(gtk::pango::EllipsizeMode::End);
        vl.set_max_width_chars(16);
        row.append(&vl);
    }
    if let Some(c) = control {
        c.set_valign(gtk::Align::Center);
        row.append(&c);
    }
    if let Some((app, route)) = go {
        let chev = gtk::Image::from_icon_name("go-next-symbolic");
        chev.add_css_class("ov-chevron");
        row.append(&chev);
        row.add_css_class("clickable");
        let click = gtk::GestureClick::new();
        click.connect_released(move |g, _, _, _| {
            // Un clic sur un contrôle de la ligne ne doit pas ouvrir le module
            if let Some(w) = g.widget()
                && let Some(picked) = w.pick(g.point(None).map(|p| p.0).unwrap_or(0.0), g.point(None).map(|p| p.1).unwrap_or(0.0), gtk::PickFlags::DEFAULT)
                && picked.ancestor(gtk::Switch::static_type()).is_some()
                    | picked.ancestor(gtk::Button::static_type()).is_some()
                    | picked.ancestor(gtk::Scale::static_type()).is_some()
                    | picked.is::<gtk::Switch>()
            {
                return;
            }
            if let Some(a) = app.upgrade() {
                a.navigate(route.clone());
            }
        });
        row.add_controller(click);
    }
    row
}

pub(crate) fn clear(b: &gtk::Box) {
    while let Some(c) = b.first_child() {
        b.remove(&c);
    }
}

/* ───────────── Page ───────────── */

/// Un module résumé sur la vue d'ensemble.
struct ModCard {
    m: ModuleManifest,
    spec: Overview,
    rows: gtk::Box,
}

struct Ov {
    app: Weak<App>,
    masonry: Rc<Masonry>,
    chips: gtk::FlowBox,
    quick: gtk::FlowBox,
    quick_title: gtk::Label,
    tipbar: gtk::Box,
    tip_text: gtk::Label,
    tip_btn: gtk::Button,
    tip_count: gtk::Label,
    tips: RefCell<Vec<(String, String, String)>>,
    tip_i: Cell<usize>,
    repair: RefCell<Option<gtk::Widget>>,
    data: RefCell<BTreeMap<usize, (ModuleManifest, ModuleSchema, ModuleState)>>,
    cards: RefCell<Vec<Rc<ModCard>>>,
    net_ok: Cell<Option<bool>>,
    mounts: RefCell<Vec<live::Mount>>,
    /// Interface simple : résumé de la machine, grosses tuiles, « À regarder ».
    simple: bool,
    tiles: gtk::FlowBox,
    alerts: gtk::Box,
}

pub fn build(app: &Rc<App>) -> gtk::Widget {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 12);
    root.add_css_class("overview");
    root.set_valign(gtk::Align::Start);
    root.set_margin_top(14);
    root.set_margin_bottom(20);
    root.set_margin_start(16);
    root.set_margin_end(16);

    if !app.client.connected() {
        let banner = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        banner.add_css_class("offline-banner");
        banner.append(&gtk::Image::from_icon_name("dialog-warning-symbolic"));
        banner.append(&widgets::para(
            &format!("Le moteur système de Musubi est injoignable : consultation seule. {}", app.client.daemon_error().unwrap_or_default()),
            &[],
        ));
        root.append(&banner);
    }

    // En-tête : le bandeau des conseils, sur toute la largeur
    let head = gtk::Box::new(gtk::Orientation::Horizontal, 16);
    let tipbar = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    tipbar.add_css_class("ov-tipbar");
    tipbar.set_hexpand(true);
    tipbar.set_valign(gtk::Align::Center);
    tipbar.set_visible(false);
    let bulb = gtk::Image::from_icon_name("dialog-information-symbolic");
    bulb.add_css_class("ov-tip-icon");
    tipbar.append(&bulb);
    let tip_text = widgets::para("", &["ov-tip-text"]);
    tip_text.set_hexpand(true);
    tipbar.append(&tip_text);
    let tip_btn = gtk::Button::builder().valign(gtk::Align::Center).build();
    tip_btn.add_css_class("suggested-action");
    tipbar.append(&tip_btn);
    let prev = gtk::Button::from_icon_name("go-previous-symbolic");
    let next = gtk::Button::from_icon_name("go-next-symbolic");
    for b in [&prev, &next] {
        b.add_css_class("flat");
        b.add_css_class("circular");
        b.set_valign(gtk::Align::Center);
    }
    prev.set_tooltip_text(Some("Conseil précédent"));
    next.set_tooltip_text(Some("Conseil suivant"));
    let tip_count = widgets::label("", &["ov-card-sub"]);
    tipbar.append(&prev);
    tipbar.append(&tip_count);
    tipbar.append(&next);
    let tip_clamp = adw::Clamp::builder().maximum_size(680).tightening_threshold(680).child(&tipbar).halign(gtk::Align::Start).valign(gtk::Align::End).build();
    tip_clamp.set_margin_start(16);
    tip_clamp.set_margin_bottom(14);
    tip_clamp.set_margin_end(16);
    head.append(&crate::illustrations::header("accueil", &tip_clamp, 150));
    head.set_hexpand(true);
    if let Some(b) = head.first_child() {
        b.set_hexpand(true);
    }
    root.append(&head);
    let simple = crate::app::simple_mode();
    // Mode simple : « À regarder », résumé de la machine, grosses tuiles
    let alerts = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let tiles = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .homogeneous(true)
        .min_children_per_line(2)
        .max_children_per_line(5)
        .column_spacing(12)
        .row_spacing(12)
        .valign(gtk::Align::Start)
        .build();
    if simple {
        per_line_by_width(&tiles, 230, 2, 5);
        root.append(&alerts);
        root.append(&machine_summary(app));
        root.append(&widgets::label("Que voulez-vous faire ?", &["simple-section"]));
        root.append(&tiles);
    }

    // Bande d'état
    let chips = gtk::FlowBox::builder().selection_mode(gtk::SelectionMode::None).max_children_per_line(12).column_spacing(6).row_spacing(6).valign(gtk::Align::Start).vexpand(false).build();
    chips.add_css_class("ov-chips");
    chips.set_visible(!simple);
    root.append(&chips);

    // Raccourcis
    let quick_title = widgets::label("Raccourcis", &["ov-section"]);
    quick_title.set_visible(false);
    root.append(&quick_title);
    let quick = gtk::FlowBox::builder()
        .valign(gtk::Align::Start)
        .vexpand(false)
        .selection_mode(gtk::SelectionMode::None)
        .homogeneous(true)
        .min_children_per_line(1)
        .max_children_per_line(6)
        .column_spacing(8)
        .row_spacing(8)
        .build();
    quick.set_visible(!simple);
    root.append(&quick);

    let masonry = Masonry::new();
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let cards_title = widgets::label("Cartes", &["ov-section"]);
    cards_title.set_hexpand(true);
    bar.append(&cards_title);
    let edit = gtk::ToggleButton::builder().label("Personnaliser").tooltip_text("Choisir les cartes affichées et leur ordre").build();
    edit.add_css_class("flat");
    bar.append(&edit);
    bar.set_visible(!simple);
    root.append(&bar);
    let edit_panel = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    edit_panel.add_css_class("ov-edit-panel");
    edit_panel.set_visible(false);
    let hidden_box = gtk::FlowBox::builder().selection_mode(gtk::SelectionMode::None).max_children_per_line(10).column_spacing(6).row_spacing(6).hexpand(true).build();
    edit_panel.append(&hidden_box);
    let reset = gtk::Button::builder().label("Disposition par défaut").valign(gtk::Align::Center).build();
    reset.add_css_class("flat");
    edit_panel.append(&reset);
    root.append(&edit_panel);
    root.append(&masonry.root);
    {
        let wm = Rc::downgrade(&masonry);
        edit.connect_toggled(move |b| {
            b.set_label(if b.is_active() { "Terminé" } else { "Personnaliser" });
            if let Some(m) = wm.upgrade() {
                m.set_editing(b.is_active());
            }
        });
        // Captures de contrôle : mode « Personnaliser » ouvert d'emblée
        if std::env::var_os("MUSUBI_CAPTURE_EDIT").is_some() {
            edit.set_active(true);
        }
        let wm = Rc::downgrade(&masonry);
        reset.connect_clicked(move |_| {
            if let Some(m) = wm.upgrade() {
                m.reset();
            }
        });
        // Bande des cartes masquées, tenue à jour
        let (wm, panel, hb) = (Rc::downgrade(&masonry), edit_panel.downgrade(), hidden_box.downgrade());
        *masonry.on_change.borrow_mut() = Some(Box::new(move || {
            let (Some(m), Some(panel), Some(hb)) = (wm.upgrade(), panel.upgrade(), hb.upgrade()) else { return };
            panel.set_visible(m.editing.get());
            hb.remove_all();
            let hidden = m.hidden_cards();
            if hidden.is_empty() {
                hb.append(&widgets::label("Toutes les cartes sont affichées. ✕ sur une carte pour la masquer, ◀ ▶ pour la déplacer.", &["ov-line-sub"]));
            } else {
                hb.append(&widgets::label("Cartes masquées :", &["ov-line-sub"]));
            }
            for (key, title) in hidden {
                let b = gtk::Button::builder().label(format!("+ {title}")).build();
                b.add_css_class("pill");
                b.add_css_class("ov-add");
                let wm2 = Rc::downgrade(&m);
                b.connect_clicked(move |_| {
                    if let Some(m) = wm2.upgrade() {
                        m.show(&key);
                    }
                });
                hb.append(&b);
            }
        }));
    }

    let ov = Rc::new(Ov {
        app: Rc::downgrade(app),
        masonry: masonry.clone(),
        chips,
        quick,
        quick_title,
        tipbar,
        tip_text,
        tip_btn: tip_btn.clone(),
        tip_count,
        tips: RefCell::new(Vec::new()),
        tip_i: Cell::new(0),
        repair: RefCell::new(None),
        data: RefCell::new(BTreeMap::new()),
        cards: RefCell::new(Vec::new()),
        net_ok: Cell::new(None),
        mounts: RefCell::new(Vec::new()),
        simple,
        tiles,
        alerts,
    });
    for (b, step) in [(&prev, -1i32), (&next, 1)] {
        let w = Rc::downgrade(&ov);
        b.connect_clicked(move |_| {
            if let Some(ov) = w.upgrade() {
                let n = ov.tips.borrow().len().max(1) as i32;
                ov.tip_i.set(((ov.tip_i.get() as i32 + step).rem_euclid(n)) as usize);
                ov.render_tip();
            }
        });
    }
    let w = Rc::downgrade(&ov);
    tip_btn.connect_clicked(move |_| {
        let Some(ov) = w.upgrade() else { return };
        let target = ov.tips.borrow().get(ov.tip_i.get()).map(|t| t.2.clone());
        if let (Some(id), Some(app)) = (target, ov.app.upgrade()) {
            app.navigate(Route::Module(id));
        }
    });

    // Cartes locales
    let sampler = Rc::new(RefCell::new(Sampler::default()));
    let net = network_card(app, &ov, &sampler);
    if !simple {
        masonry.push("net", "Réseau", &net);
    }
    let (pc, pc_live) = computer_card(app);
    if !simple {
        masonry.push("pc", "Mon ordinateur", &pc);
    }
    let disks = storage_card(&ov);
    if !simple {
        masonry.push("disk", "Stockage", &disks);
    }

    // Une carte par module
    for (i, m) in app.visible_modules().into_iter().enumerate() {
        let Some(spec) = m.overview.clone() else { continue };
        if !matches!(m.kind(), ModuleKind::Native(_)) || spec.items.is_empty() {
            continue;
        }
        let title = spec.title.clone().unwrap_or_else(|| m.title.clone());
        let subtitle = spec.subtitle.clone().unwrap_or_else(|| m.summary.clone());
        let (card, rows, _) = card_frame(widgets::badge(&m.icon, &format!("mod-{}", m.id)), &title, &subtitle);
        if let Some(h) = card.first_child() {
            h.add_css_class("ov-card-head");
        }
        let mc = Rc::new(ModCard { m: m.clone(), spec, rows: rows.clone() });
        let cached_schema = app.schemas.borrow().get(&m.id).cloned();
        let cached_state = app.states.borrow().get(&m.id).cloned();
        match (cached_schema, cached_state) {
            (Some(schema), Some(state)) => {
                ov.data.borrow_mut().insert(i, (m.clone(), schema.clone(), state.clone()));
                fill_card(app, &ov, &mc, &schema, &state, i);
            }
            _ => rows.append(&line(None, "Chargement…", None, None, None, None)),
        }
        // Titre cliquable : ouvre le module
        let head_click = gtk::GestureClick::new();
        let wa = Rc::downgrade(app);
        let id = m.id.clone();
        head_click.connect_released(move |_, _, _, _| {
            if let Some(a) = wa.upgrade() {
                a.navigate(Route::Module(id.clone()));
            }
        });
        if let Some(h) = card.first_child() {
            h.add_controller(head_click);
        }
        if !simple {
            masonry.push(&m.id, &title, &card);
        }
        ov.cards.borrow_mut().push(mc.clone());
        let (ovc, app_c) = (ov.clone(), app.clone());
        glib::spawn_future_local(async move {
            load_module(&app_c, &ovc, &mc, i).await;
        });
    }

    if !ov.data.borrow().is_empty() {
        ov.after_data(app);
    }

    // Mesures en direct et largeur des colonnes
    // Ce minuteur garde la page en vie (cartes, interrupteurs) tant qu'elle est affichée
    let weak_root = root.downgrade();
    let wm = Rc::downgrade(&masonry);
    let keep = ov.clone();
    glib::timeout_add_local(Duration::from_millis(2000), move || {
        let ov = &keep;
        if weak_root.upgrade().is_none() {
            return glib::ControlFlow::Break;
        }
        let s = sampler.borrow_mut().sample(2.0);
        pc_live(&s);
        ov.refresh_net_chip(&sampler.borrow());
        glib::ControlFlow::Continue
    });
    let weak_root = masonry.root.downgrade();
    let wq = ov.quick.downgrade();
    glib::timeout_add_local(Duration::from_millis(300), move || {
        let (Some(r), Some(m), Some(q)) = (weak_root.upgrade(), wm.upgrade(), wq.upgrade()) else { return glib::ControlFlow::Break };
        let w = super::rich::available_width(&r, 32);
        if w > 0 && Masonry::columns_for(w) != m.n.get() {
            m.layout();
        }
        // Raccourcis : un tous les 210 px environ (4 à 6 par ligne sur un écran de bureau)
        let per_line = ((w + 8) / 218).clamp(1, 6) as u32;
        if w > 0 && q.min_children_per_line() != per_line {
            q.set_min_children_per_line(per_line);
            q.set_max_children_per_line(per_line);
        }
        glib::ControlFlow::Continue
    });

    gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(&root).build().upcast()
}

/* ───────────── Cartes locales ───────────── */

fn network_card(app: &Rc<App>, ov: &Rc<Ov>, sampler: &Rc<RefCell<Sampler>>) -> gtk::Widget {
    let (card, rows, sub) = card_frame(round_icon("network-wired-symbolic", "mod-tsunagu"), "Réseau", "Connexion et débit");
    let info = live::net_info();
    ov.net_ok.set(Some(info.is_some()));
    let go = Some((Rc::downgrade(app), Route::Module("tsunagu".into())));
    match &info {
        Some(n) => {
            let kind = if n.wifi { "Wi-Fi" } else { "Câble (Ethernet)" };
            rows.append(&line(Some(Health::Good), "Connexion active", Some(&format!("{kind} · {}", n.iface)), None, None, go));
            // Trois infos côte à côte, puis le débit et la courbe sur toute la largeur
            let facts = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            facts.set_homogeneous(true);
            for (k, v) in [
                ("Adresse IP", n.ipv4.clone()),
                ("Vitesse", n.speed_mbps.map(|s| if s >= 1000 { format!("{} Gbit/s", s / 1000) } else { format!("{s} Mbit/s") })),
                ("Passerelle", n.gateway.clone()),
            ] {
                let Some(v) = v else { continue };
                let f = gtk::Box::new(gtk::Orientation::Vertical, 0);
                f.add_css_class("ov-fact");
                f.append(&widgets::label(k, &["ov-line-sub"]));
                let vl = widgets::label(&v, &["ov-fact-value"]);
                vl.set_ellipsize(gtk::pango::EllipsizeMode::End);
                f.append(&vl);
                facts.append(&f);
            }
            card.append(&facts);
            let rates = gtk::Box::new(gtk::Orientation::Vertical, 2);
            rates.add_css_class("ov-rates");
            let lbl = gtk::Box::new(gtk::Orientation::Horizontal, 14);
            let title = widgets::label("Débit", &["ov-line-title"]);
            title.set_hexpand(true);
            lbl.append(&title);
            let down = widgets::label("↓ —", &["ov-rate-down"]);
            let up = widgets::label("↑ —", &["ov-rate-up"]);
            lbl.append(&down);
            lbl.append(&up);
            rates.append(&lbl);
            let area = gtk::DrawingArea::builder().content_height(64).hexpand(true).build();
            let s2 = sampler.clone();
            area.set_draw_func(move |_, cr, w, h| draw_spark(cr, w as f64, h as f64, &s2.borrow()));
            rates.append(&area);
            card.append(&rates);
            // Rafraîchissement des débits avec les autres mesures
            let s3 = sampler.clone();
            let wa = area.downgrade();
            glib::timeout_add_local(Duration::from_millis(2000), move || {
                let Some(a) = wa.upgrade() else { return glib::ControlFlow::Break };
                let s = s3.borrow();
                down.set_text(&format!("↓ {}", live::human_rate(s.down.back().copied().unwrap_or(0.0))));
                up.set_text(&format!("↑ {}", live::human_rate(s.up.back().copied().unwrap_or(0.0))));
                a.queue_draw();
                glib::ControlFlow::Continue
            });
        }
        None => {
            sub.set_text("Pas de connexion");
            rows.append(&line(Some(Health::Error), "Aucune connexion réseau", Some("Vérifiez le câble ou le Wi-Fi."), None, None, go));
        }
    }
    card.upcast()
}

pub(crate) fn draw_spark(cr: &gtk::cairo::Context, w: f64, h: f64, s: &Sampler) {
    let max = s.down.iter().chain(s.up.iter()).cloned().fold(50_000.0_f64, f64::max) * 1.15;
    let n = live::HISTORY as f64 - 1.0;
    let pts = |q: &std::collections::VecDeque<f64>| -> Vec<(f64, f64)> {
        let off = live::HISTORY - q.len();
        q.iter().enumerate().map(|(i, v)| ((i + off) as f64 / n * w, h - 2.0 - v / max * (h - 4.0))).collect()
    };
    for (q, (r, g, b), fill) in [(&s.down, (0.55, 0.42, 0.94), true), (&s.up, (0.25, 0.75, 0.44), false)] {
        let p = pts(q);
        if p.len() < 2 {
            continue;
        }
        cr.move_to(p[0].0, p[0].1);
        for (x, y) in &p[1..] {
            cr.line_to(*x, *y);
        }
        cr.set_source_rgba(r, g, b, 1.0);
        cr.set_line_width(2.0);
        if fill {
            let _ = cr.stroke_preserve();
            cr.line_to(p.last().unwrap().0, h);
            cr.line_to(p[0].0, h);
            cr.close_path();
            cr.set_source_rgba(r, g, b, 0.18);
            let _ = cr.fill();
        } else {
            let _ = cr.stroke();
        }
    }
}

type LiveFn = Box<dyn Fn(&live::Sample)>;

fn computer_card(app: &Rc<App>) -> (gtk::Widget, LiveFn) {
    let (card, rows, sub) = card_frame(round_icon("computer-symbolic", "badge-musubi"), "Mon ordinateur", "Matériel et système");
    let go = || Some((Rc::downgrade(app), Route::Machine));
    let sys = line(None, "Système", Some("…"), None, None, go());
    rows.append(&sys);
    let cpu_v = widgets::label("—", &["ov-line-value"]);
    let cpu = line(None, "Processeur", Some("…"), None, Some(cpu_v.clone().upcast()), go());
    rows.append(&cpu);
    let gpu = line(None, "Carte graphique", Some("…"), None, None, go());
    rows.append(&gpu);
    let mem_v = widgets::label("—", &["ov-line-value"]);
    let mem_bar = gtk::LevelBar::builder().min_value(0.0).max_value(1.0).width_request(90).valign(gtk::Align::Center).build();
    let mb = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    mb.append(&mem_bar);
    mb.append(&mem_v);
    rows.append(&line(None, "Mémoire", None, None, Some(mb.upcast()), go()));
    let temp_v = widgets::label("—", &["ov-line-value"]);
    let temp = line(None, "Température", Some("Processeur"), None, Some(temp_v.clone().upcast()), go());
    temp.set_visible(false);
    rows.append(&temp);

    let app_c = app.clone();
    glib::spawn_future_local(async move {
        let i: SystemInfo = app_c.system_info().await;
        let set_sub = |row: &gtk::Box, text: &str| {
            if let Some(l) = row.first_child().and_then(|t| t.last_child()).and_then(|l| l.downcast::<gtk::Label>().ok()) {
                l.set_text(text);
            }
        };
        let desktop = i.current_desktop.clone().unwrap_or_default();
        set_sub(&sys, &format!("{}{} · noyau {}", i.os.pretty_name, if desktop.is_empty() { String::new() } else { format!(" · {desktop}") }, i.kernel));
        set_sub(&cpu, &format!("{} · {} threads", i.cpu, i.cpu_threads));
        match i.gpus.first() {
            Some(g) => set_sub(&gpu, &format!("{}{}", g.name, g.driver.as_ref().map(|d| format!(" · pilote {d}")).unwrap_or_default())),
            None => gpu.set_visible(false),
        }
        sub.set_text(&format!("« {} » · allumé depuis {}", i.hostname, human_duration(i.uptime_seconds)));
    });

    let update: LiveFn = Box::new(move |s: &live::Sample| {
        if let Some(p) = s.cpu {
            cpu_v.set_text(&format!("{} · {:.0} %", live::cpu_word(p), p));
        }
        if let Some((total, avail)) = s.mem {
            let used = total.saturating_sub(avail);
            mem_bar.set_value(used as f64 / total.max(1) as f64);
            mem_v.set_text(&format!("{} sur {}", human_bytes(used), human_bytes(total)));
        }
        if let Some(t) = s.temp {
            temp.set_visible(true);
            temp_v.set_text(&format!("{} ({t:.0} °C)", if t < 70.0 { "Normale" } else if t < 85.0 { "Chaude" } else { "Très chaude" }));
        }
    });
    (card.upcast(), update)
}

fn storage_card(ov: &Rc<Ov>) -> gtk::Widget {
    let (card, rows, _) = card_frame(round_icon("drive-harddisk-symbolic", "mod-kaeru"), "Stockage", "Disques et clés branchés");
    let mounts = live::mounts();
    for m in &mounts {
        let used = 1.0 - m.avail as f64 / m.size.max(1) as f64;
        let row = gtk::Box::new(gtk::Orientation::Vertical, 4);
        row.add_css_class("ov-line");
        let top = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let t = widgets::label(&live::mount_label(m), &["ov-line-title"]);
        t.set_hexpand(true);
        top.append(&t);
        top.append(&widgets::label(&format!("{} libres sur {}", human_bytes(m.avail), human_bytes(m.size)), &["ov-line-value"]));
        if m.removable {
            let b = gtk::Button::builder().label("Éjecter").build();
            b.add_css_class("flat");
            let target = m.target.clone();
            let card_w = card.downgrade();
            let row_w = row.downgrade();
            b.connect_clicked(move |_| eject(&target, card_w.clone(), row_w.clone()));
            top.append(&b);
        }
        row.append(&top);
        let bar = gtk::LevelBar::builder().min_value(0.0).max_value(1.0).value(used).build();
        // Rouge au-delà de 90 % : les seuils par défaut d'Adwaita suivent la valeur
        bar.add_offset_value("low", 0.75);
        bar.add_offset_value("high", 0.9);
        bar.add_offset_value("full", 1.0);
        bar.add_css_class("ov-disk");
        row.append(&bar);
        rows.append(&row);
    }
    if mounts.is_empty() {
        rows.append(&line(None, "Aucun disque lisible", None, None, None, None));
    }
    *ov.mounts.borrow_mut() = mounts;
    card.upcast()
}

/// Éjecte une clé ou un disque externe (GIO, comme le gestionnaire de fichiers).
fn eject(target: &str, _card: glib::WeakRef<gtk::Box>, row: glib::WeakRef<gtk::Box>) {
    use gtk::gio;
    let monitor = gio::VolumeMonitor::get();
    let Some(m) = monitor.mounts().into_iter().find(|m| m.root().path().is_some_and(|p| p.to_string_lossy() == target)) else { return };
    let done = move |r: Result<(), glib::Error>| {
        if r.is_ok()
            && let Some(row) = row.upgrade() {
                row.set_visible(false);
            }
    };
    if m.can_eject() {
        m.eject_with_operation(gio::MountUnmountFlags::NONE, None::<&gio::MountOperation>, None::<&gio::Cancellable>, done);
    } else {
        m.unmount_with_operation(gio::MountUnmountFlags::NONE, None::<&gio::MountOperation>, None::<&gio::Cancellable>, done);
    }
}

/* ───────────── Cartes des modules ───────────── */

async fn load_module(app: &Rc<App>, ov: &Rc<Ov>, mc: &Rc<ModCard>, order: usize) {
    let schema = match app.schema(&mc.m).await {
        Ok(s) => s,
        Err(e) => {
            clear(&mc.rows);
            mc.rows.append(&line(Some(Health::Error), "Module indisponible", Some(&e), None, None, None));
            return;
        }
    };
    let state = app.client.state(&mc.m).await.unwrap_or_default();
    app.states.borrow_mut().insert(mc.m.id.clone(), state.clone());
    ov.data.borrow_mut().insert(order, (mc.m.clone(), schema.clone(), state.clone()));
    fill_card(app, ov, mc, &schema, &state, order);
    ov.masonry.layout();
    ov.after_data(app);
    // Seconde répartition une fois les textes placés (hauteurs exactes)
    let wm = Rc::downgrade(&ov.masonry);
    glib::timeout_add_local_once(Duration::from_millis(120), move || {
        if let Some(m) = wm.upgrade() {
            m.layout();
        }
    });
}

fn visible(app: &App, it: &Item) -> bool {
    match it.level {
        Level::Hidden => false,
        Level::Advanced => app.advanced.get(),
        Level::Standard => true,
    }
}

fn fill_card(app: &Rc<App>, ov: &Rc<Ov>, mc: &Rc<ModCard>, schema: &ModuleSchema, state: &ModuleState, order: usize) {
    clear(&mc.rows);
    let mut worst = Health::Good;
    for id in &mc.spec.items {
        let (Some(it), Some(st)) = (schema.item(id), state.items.get(id)) else { continue };
        if !visible(app, it) {
            continue;
        }
        if matches!(st.health, Health::Error) || (matches!(st.health, Health::Warning) && worst != Health::Error) {
            worst = st.health;
        }
        if let Some(w) = item_widget(app, ov, mc, it, st, order) {
            mc.rows.append(&w);
        }
    }
    if mc.rows.first_child().is_none() {
        mc.rows.append(&line(None, "Rien à signaler", None, None, None, Some((Rc::downgrade(app), Route::Module(mc.m.id.clone())))));
    }
    app.set_health(&mc.m.id, worst);
}

fn option_label(it: &Item, st: &ItemState, v: &Value) -> String {
    let code = v.as_str().unwrap_or_default();
    let from_state = st.options.as_ref().and_then(|o| o.iter().find(|x| x.value == code).map(|x| x.label.clone()));
    let from_schema = match &it.kind {
        ItemKind::Choice { options } => options.iter().find(|x| x.value == code).map(|x| x.label.clone()),
        _ => None,
    };
    from_state.or(from_schema).unwrap_or_else(|| display_value(v))
}

/// Ligne d'un élément de module, avec le contrôle adapté à son type.
fn item_widget(app: &Rc<App>, ov: &Rc<Ov>, mc: &Rc<ModCard>, it: &Item, st: &ItemState, order: usize) -> Option<gtk::Widget> {
    let go = Some((Rc::downgrade(app), Route::Module(mc.m.id.clone())));
    let sub = st.detail.clone().or_else(|| (!st.available).then(|| st.reason.clone()).flatten()).or_else(|| it.subtitle.clone());
    let h = Some(st.health);
    let w: gtk::Box = match &it.kind {
        ItemKind::Toggle => {
            let sw = gtk::Switch::builder().active(st.value.as_bool() == Some(true)).sensitive(st.available).build();
            connect_toggle(app, ov, mc, it, &sw, order);
            line(h, &it.title, sub.as_deref(), None, Some(sw.upcast()), go)
        }
        ItemKind::Number { min, max, step, unit } => {
            let sc = gtk::Scale::with_range(gtk::Orientation::Horizontal, *min, *max, step.max(0.01));
            sc.set_value(st.value.as_f64().unwrap_or(*min));
            sc.set_width_request(130);
            sc.set_draw_value(false);
            sc.set_sensitive(st.available);
            let val = widgets::label(&format!("{}{}", display_value(&st.value), unit.as_deref().map(|u| format!(" {u}")).unwrap_or_default()), &["ov-line-value"]);
            let bx = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            bx.append(&sc);
            bx.append(&val);
            connect_number(app, ov, mc, it, &sc, &val, unit.clone(), order);
            line(h, &it.title, sub.as_deref(), None, Some(bx.upcast()), go)
        }
        ItemKind::Action { label, input, destructive } => {
            if input.is_some() {
                return None;
            }
            let done = !st.available && st.value.as_bool() == Some(true);
            let b = gtk::Button::builder().label(if done { st.reason.as_deref().unwrap_or("Fait") } else { label.as_str() }).sensitive(st.available).build();
            if *destructive {
                b.add_css_class("destructive-action");
            }
            connect_action(app, ov, mc, it, &b, order);
            let s = if done { st.detail.clone() } else { sub };
            line(h, &it.title, s.as_deref(), None, Some(b.upcast()), go)
        }
        ItemKind::Choice { .. } => {
            let v = option_label(it, st, &st.value);
            line(h, &it.title, st.detail.as_deref(), Some(&v), None, go)
        }
        ItemKind::Info | ItemKind::Text { .. } => {
            let v = if st.value.is_null() { String::new() } else { display_value(&st.value) };
            let s = if st.available { st.detail.clone() } else { st.reason.clone() };
            line(h, &it.title, s.as_deref(), Some(&v), None, go)
        }
        ItemKind::List { empty } => {
            let rows = st.rows.clone().unwrap_or_default();
            let bx = gtk::Box::new(gtk::Orientation::Vertical, 0);
            if rows.is_empty() {
                let text = st.detail.clone().or_else(|| empty.clone()).unwrap_or_else(|| "Aucun".into());
                bx.append(&line(h, &it.title, Some(&text), None, None, go));
            } else {
                for r in rows.iter().take(3) {
                    bx.append(&line(Some(r.health), &r.title, r.subtitle.as_deref(), r.value.as_deref(), None, go.clone()));
                }
                if rows.len() > 3 {
                    let n = rows.len() - 3;
                    bx.append(&line(None, &format!("{n} autre{}", if n > 1 { "s" } else { "" }), None, None, None, go));
                }
            }
            return Some(bx.upcast());
        }
    };
    Some(w.upcast())
}

async fn confirm(app: &App, it: &Item, want: bool) -> bool {
    let question = if want { it.confirm.clone() } else { it.confirm_off.clone() };
    match question {
        Some(q) => {
            let verb = if want { "Activer" } else { "Désactiver" };
            app.confirm(&format!("{verb} « {} » ?", it.title), &q, verb, !want).await
        }
        None => true,
    }
}

/// Après une modification : relit l'état du module et redessine sa carte.
fn reload(app: &Rc<App>, ov: &Rc<Ov>, mc: &Rc<ModCard>, order: usize) {
    let (app, ov, mc) = (app.clone(), ov.clone(), mc.clone());
    glib::spawn_future_local(async move {
        load_module(&app, &ov, &mc, order).await;
    });
}

fn connect_toggle(app: &Rc<App>, ov: &Rc<Ov>, mc: &Rc<ModCard>, it: &Item, sw: &gtk::Switch, order: usize) {
    let guard = Rc::new(Cell::new(false));
    let (wa, wo, mc, it) = (Rc::downgrade(app), Rc::downgrade(ov), mc.clone(), it.clone());
    sw.connect_active_notify(move |sw| {
        if guard.get() {
            return;
        }
        let (Some(app), Some(ov)) = (wa.upgrade(), wo.upgrade()) else { return };
        let want = sw.is_active();
        let (sw, guard, mc, it) = (sw.clone(), guard.clone(), mc.clone(), it.clone());
        glib::spawn_future_local(async move {
            if !confirm(&app, &it, want).await {
                guard.set(true);
                sw.set_active(!want);
                guard.set(false);
                return;
            }
            sw.set_sensitive(false);
            let schema = ov.data.borrow().get(&order).map(|d| d.1.clone());
            if let Some(schema) = schema {
                app.execute(&mc.m, &schema, &it.id, Value::Bool(want), false, "", |_, _| {}).await;
            }
            reload(&app, &ov, &mc, order);
        });
    });
}

#[allow(clippy::too_many_arguments)]
fn connect_number(app: &Rc<App>, ov: &Rc<Ov>, mc: &Rc<ModCard>, it: &Item, sc: &gtk::Scale, val: &gtk::Label, unit: Option<String>, order: usize) {
    let pending: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
    let (wa, wo, mc, it, val) = (Rc::downgrade(app), Rc::downgrade(ov), mc.clone(), it.clone(), val.clone());
    sc.connect_value_changed(move |sc| {
        let v = sc.value().round();
        val.set_text(&format!("{v}{}", unit.as_deref().map(|u| format!(" {u}")).unwrap_or_default()));
        if let Some(id) = pending.borrow_mut().take() {
            id.remove();
        }
        let (wa, wo, mc, it, p2) = (wa.clone(), wo.clone(), mc.clone(), it.clone(), pending.clone());
        // Appliqué quand le curseur s'arrête
        let id = glib::timeout_add_local_once(Duration::from_millis(450), move || {
            p2.borrow_mut().take();
            let (Some(app), Some(ov)) = (wa.upgrade(), wo.upgrade()) else { return };
            let schema = ov.data.borrow().get(&order).map(|d| d.1.clone());
            let Some(schema) = schema else { return };
            glib::spawn_future_local(async move {
                app.execute(&mc.m, &schema, &it.id, serde_json::json!(v), false, "", |_, _| {}).await;
            });
        });
        *pending.borrow_mut() = Some(id);
    });
}

fn connect_action(app: &Rc<App>, ov: &Rc<Ov>, mc: &Rc<ModCard>, it: &Item, b: &gtk::Button, order: usize) {
    let (wa, wo, mc, it) = (Rc::downgrade(app), Rc::downgrade(ov), mc.clone(), it.clone());
    b.connect_clicked(move |b| {
        let (Some(app), Some(ov)) = (wa.upgrade(), wo.upgrade()) else { return };
        let (b, mc, it) = (b.clone(), mc.clone(), it.clone());
        glib::spawn_future_local(async move {
            let destructive = matches!(it.kind, ItemKind::Action { destructive: true, .. });
            let question = it.confirm.clone().or_else(|| destructive.then(|| "Cette opération ne peut pas être annulée.".to_string()));
            if let Some(q) = question
                && !app.confirm(&format!("{} ?", it.title), &q, "Continuer", destructive).await {
                    return;
                }
            b.set_sensitive(false);
            let schema = ov.data.borrow().get(&order).map(|d| d.1.clone());
            if let Some(schema) = schema {
                app.execute(&mc.m, &schema, &it.id, Value::Null, true, "", |_, _| {}).await;
            }
            reload(&app, &ov, &mc, order);
        });
    });
}

/* ───────────── Mode simple ───────────── */

fn form_factor_fr(f: &str) -> &'static str {
    match f {
        "laptop" => "Ordinateur portable",
        "desktop" => "Ordinateur de bureau",
        "server" => "Serveur",
        "vm" => "Machine virtuelle",
        "container" => "Conteneur",
        _ => "Ordinateur",
    }
}

/// Résumé de la machine, à donner quand on demande de l'aide (copiable).
fn machine_summary(app: &Rc<App>) -> gtk::Widget {
    let (card, body) = super::rich::card("computer-symbolic", "Mon ordinateur", "Les informations à donner si vous demandez de l'aide.");
    card.add_css_class("simple-machine");
    let grid = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .homogeneous(true)
        .min_children_per_line(1)
        .max_children_per_line(3)
        .column_spacing(10)
        .row_spacing(10)
        .build();
    body.append(&grid);
    per_line_by_width(&grid, 290, 1, 3);
    let copy = super::rich::outline("edit-copy-symbolic", "Copier le résumé");
    copy.set_halign(gtk::Align::Start);
    body.append(&copy);
    let text: Rc<RefCell<String>> = Rc::new(RefCell::new(String::new()));
    let t2 = text.clone();
    copy.connect_clicked(move |b| {
        b.clipboard().set_text(&t2.borrow());
        if let Some(l) = b.child().and_then(|c| c.last_child()).and_downcast::<gtk::Label>() {
            l.set_text("Résumé copié : collez-le dans votre demande d'aide");
        }
    });
    let app_c = app.clone();
    glib::spawn_future_local(async move {
        let i = app_c.system_info().await;
        let desktop = match (&i.current_desktop, &i.session_type) {
            (Some(d), Some(s)) => format!("{d} ({s})"),
            (Some(d), None) => d.clone(),
            _ => "Inconnu".into(),
        };
        let model = match (&i.vendor, &i.product) {
            (Some(v), Some(p)) => format!("{v} {p}"),
            (None, Some(p)) => p.clone(),
            _ => form_factor_fr(&i.form_factor).to_string(),
        };
        let disk = live::mounts()
            .into_iter()
            .find(|m| m.target == "/")
            .map(|m| format!("{} libres sur {}", human_bytes(m.avail), human_bytes(m.size)))
            .unwrap_or_else(|| "—".into());
        let gpu = i.gpus.first().map(|g| g.name.clone()).unwrap_or_else(|| "—".into());
        let facts: Vec<(&str, &str, String)> = vec![
            ("Système", "system-software-install-symbolic", i.os.pretty_name.clone()),
            ("Bureau", "preferences-desktop-display-symbolic", desktop),
            ("Ordinateur", "computer-symbolic", format!("{model} · {}", form_factor_fr(&i.form_factor))),
            ("Processeur", "applications-system-symbolic", format!("{} · {} threads", i.cpu, i.cpu_threads)),
            ("Mémoire", "media-flash-symbolic", human_bytes(i.memory_bytes)),
            ("Carte graphique", "video-display-symbolic", gpu),
            ("Espace disque", "drive-harddisk-symbolic", disk),
            ("Noyau Linux", "preferences-system-symbolic", i.kernel.clone()),
            ("Nom de l'ordinateur", "network-workgroup-symbolic", i.hostname.clone()),
        ];
        let mut summary = String::from("Mon ordinateur (résumé Musubi)\n");
        for (k, icon, v) in &facts {
            let f = gtk::Box::new(gtk::Orientation::Horizontal, 10);
            f.add_css_class("simple-fact");
            let im = gtk::Image::from_icon_name(icon);
            im.set_pixel_size(20);
            im.add_css_class("rich-card-icon");
            f.append(&im);
            let col = gtk::Box::new(gtk::Orientation::Vertical, 0);
            col.append(&widgets::label(k, &["ov-line-sub"]));
            let vl = widgets::para(v, &["ov-line-title"]);
            vl.set_lines(2);
            vl.set_ellipsize(gtk::pango::EllipsizeMode::End);
            col.append(&vl);
            f.append(&col);
            grid.append(&f);
            summary.push_str(&format!("- {k} : {v}\n"));
        }
        summary.push_str(&format!("- Musubi : {}\n", env!("CARGO_PKG_VERSION")));
        *text.borrow_mut() = summary;
    });
    card.upcast()
}

/// Nombre d'éléments par ligne d'après la largeur de la fenêtre (suit le redimensionnement).
fn per_line_by_width(fb: &gtk::FlowBox, item_width: i32, min: u32, max: u32) {
    let set = move |fb: &gtk::FlowBox| {
        let w = super::rich::available_width(fb, 32);
        if w > 0 {
            let n = ((w / item_width) as u32).clamp(min, max);
            if fb.min_children_per_line() != n || fb.max_children_per_line() != n {
                fb.set_min_children_per_line(n);
                fb.set_max_children_per_line(n);
            }
        }
    };
    set(fb);
    let wf = fb.downgrade();
    glib::timeout_add_local(Duration::from_millis(300), move || {
        let Some(fb) = wf.upgrade() else { return glib::ControlFlow::Break };
        set(&fb);
        glib::ControlFlow::Continue
    });
}

/// Grosse tuile du mode simple : icône du module, titre en mots simples, état en une phrase.
fn simple_tile(app: &Rc<App>, m: &ModuleManifest, title: &str, state: &str, h: Health, tab: Option<usize>) -> gtk::Widget {
    let col = gtk::Box::new(gtk::Orientation::Vertical, 8);
    col.set_halign(gtk::Align::Center);
    col.append(&widgets::module_tile(m, "medium"));
    let t = widgets::para(title, &["simple-tile-title"]);
    t.set_xalign(0.5);
    t.set_justify(gtk::Justification::Center);
    col.append(&t);
    let s = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    s.set_halign(gtk::Align::Center);
    s.append(&dot(h));
    let sl = widgets::label(state, &["ov-line-sub"]);
    sl.set_ellipsize(gtk::pango::EllipsizeMode::End);
    sl.set_max_width_chars(22);
    s.append(&sl);
    col.append(&s);
    let b = gtk::Button::builder().child(&col).build();
    b.add_css_class("simple-tile");
    b.add_css_class(&format!("mod-{}", m.id));
    b.set_widget_name(&format!("simple-{}", m.id));
    let (wa, id) = (Rc::downgrade(app), m.id.clone());
    b.connect_clicked(move |_| {
        if let Some(a) = wa.upgrade() {
            a.navigate(Route::Module(id.clone()));
        }
        let _ = tab;
    });
    b.upcast()
}

impl Ov {
    fn item_of(&self, module: &str, item: &str) -> Option<(Item, ItemState)> {
        let data = self.data.borrow();
        let (_, schema, state) = data.values().find(|d| d.0.id == module)?;
        Some((schema.item(item)?.clone(), state.items.get(item)?.clone()))
    }

    /// Tuiles du mode simple, avec l'état de chaque domaine en une phrase.
    fn render_tiles(&self, app: &Rc<App>) {
        self.tiles.remove_all();
        let health = |module: &str, item: &str| self.item_of(module, item).map(|(_, s)| s.health).unwrap_or(Health::Neutral);
        let list_text = |module: &str, item: &str, none: &str| -> String {
            match self.item_of(module, item) {
                Some((_, s)) => match s.rows.as_ref().map(|r| r.len()).unwrap_or(0) {
                    0 => none.to_string(),
                    1 => s.rows.as_ref().and_then(|r| r.first()).map(|r| r.title.clone()).unwrap_or_default(),
                    n => format!("{n} éléments"),
                },
                None => "—".into(),
            }
        };
        let on_off = |module: &str, item: &str, on: &str, off: &str| -> String {
            match self.item_of(module, item) {
                Some((_, s)) if s.value.as_bool() == Some(true) => on.into(),
                Some(_) => off.into(),
                None => "—".into(),
            }
        };
        let value = |module: &str, item: &str| -> String {
            match self.item_of(module, item) {
                Some((it, s)) => match &it.kind {
                    ItemKind::Choice { .. } => option_label(&it, &s, &s.value),
                    _ if s.value.is_null() => s.detail.clone().unwrap_or_else(|| "—".into()),
                    _ => display_value(&s.value),
                },
                None => "—".into(),
            }
        };
        let net = self.net_ok.get().unwrap_or(false);
        let tiles: Vec<(&str, &str, String, Health)> = vec![
            ("tsunagu", "Internet et réseau", if net { "Connecté".into() } else { "Pas de connexion".into() }, if net { Health::Good } else { Health::Error }),
            ("inku", "Imprimer et numériser", list_text("inku", "printers", "Aucune imprimante"), health("inku", "printers")),
            ("hibiki", "Son", value("hibiki", "output"), health("hibiki", "output")),
            ("kaeru", "Sauvegarde", value("kaeru", "last"), health("kaeru", "last")),
            ("kura", "Disques", value("kura", "health"), health("kura", "health")),
            ("kudo", "Pilotes", value("kudo", "summary"), health("kudo", "summary")),
            ("mamori", "Mises à jour et entretien", on_off("mamori", "auto_updates", "Mises à jour automatiques", "Mises à jour à activer"), health("mamori", "auto_updates")),
            ("hashi", "Envoyer à un autre ordinateur", list_text("hashi", "trusted", "Aucun ordinateur associé"), health("hashi", "trusted")),
            ("sobi", "Manettes et écrans", self.item_of("sobi", "connected").and_then(|(_, s)| s.detail).unwrap_or_else(|| "—".into()), health("sobi", "connected")),
            ("gaming", "Jeux", value("gaming", "steam"), health("gaming", "steam")),
            ("services", "Programmes en arrière-plan", value("services", "summary"), health("services", "summary")),
        ];
        for (id, title, state, h) in tiles {
            let Some(m) = app.manifest(id) else { continue };
            if !app.visible_modules().iter().any(|v| v.id == id) {
                continue;
            }
            let (state, h) = if state.is_empty() || state == "—" {
                ("Ouvrir".to_string(), Health::Neutral)
            } else if h == Health::Neutral {
                (state, Health::Good)
            } else {
                (state, h)
            };
            self.tiles.append(&simple_tile(app, &m, title, &state, h, None));
        }
        // Applications intégrées (GameShift…)
        for m in app.visible_modules().into_iter().filter(|m| matches!(m.kind(), ModuleKind::App(_))) {
            let title = m.title.clone();
            self.tiles.append(&simple_tile(app, &m, &title, &m.name.clone(), Health::Neutral, None));
        }
    }
}

/* ───────────── Pastilles, raccourcis, « À réparer », conseils ───────────── */

impl Ov {
    /// Recalcule tout ce qui dépend de l'ensemble des modules.
    fn after_data(self: &Rc<Self>, app: &Rc<App>) {
        if self.simple {
            self.render_tiles(app);
        } else {
            self.render_chips(app);
            self.render_quick(app);
        }
        self.render_repair(app);
        self.compute_tips();
    }

    fn chip_button(&self, app: &Rc<App>, h: Health, label: &str, value: &str, route: Route) -> gtk::Widget {
        let bx = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        bx.append(&dot(h));
        bx.append(&widgets::label(label, &["ov-chip-label"]));
        let v = widgets::label(value, &["ov-chip-value"]);
        v.set_ellipsize(gtk::pango::EllipsizeMode::End);
        v.set_max_width_chars(24);
        bx.append(&v);
        let b = gtk::Button::builder().child(&bx).build();
        b.add_css_class("ov-chip");
        match h {
            Health::Error => b.add_css_class("error"),
            Health::Warning => b.add_css_class("warning"),
            _ => {}
        }
        let wa = Rc::downgrade(app);
        b.connect_clicked(move |_| {
            if let Some(a) = wa.upgrade() {
                a.navigate(route.clone());
            }
        });
        b.upcast()
    }

    fn render_chips(&self, app: &Rc<App>) {
        self.chips.remove_all();
        let ok = self.net_ok.get().unwrap_or(false);
        self.chips.append(&self.chip_button(app, if ok { Health::Good } else { Health::Error }, "Internet", if ok { "Connecté" } else { "Déconnecté" }, Route::Module("tsunagu".into())));
        for (m, schema, state) in self.data.borrow().values() {
            let Some(spec) = &m.overview else { continue };
            let Some(cid) = &spec.chip else { continue };
            let (Some(it), Some(st)) = (schema.item(cid), state.items.get(cid)) else { continue };
            let value = match &it.kind {
                ItemKind::Choice { .. } => option_label(it, st, &st.value),
                ItemKind::List { empty } => match st.rows.as_ref().map(|r| r.len()).unwrap_or(0) {
                    0 => empty.clone().unwrap_or_else(|| "Aucun".into()),
                    1 => st.rows.as_ref().and_then(|r| r.first()).map(|r| r.title.clone()).unwrap_or_default(),
                    n => st.detail.clone().unwrap_or_else(|| n.to_string()),
                },
                ItemKind::Action { .. } => st.detail.clone().or_else(|| st.reason.clone()).unwrap_or_default(),
                _ => {
                    if st.value.is_null() {
                        st.detail.clone().unwrap_or_default()
                    } else {
                        display_value(&st.value)
                    }
                }
            };
            // Pas de pastille sans information (« — », session audio absente…)
            if value.is_empty() || value == "—" || !st.available && st.value.is_null() {
                continue;
            }
            let label = spec.chip_label.clone().unwrap_or_else(|| m.title.clone());
            self.chips.append(&self.chip_button(app, st.health, &label, &value, Route::Module(m.id.clone())));
        }
    }

    fn refresh_net_chip(&self, s: &Sampler) {
        let ok = s.iface.is_some();
        if self.net_ok.get() != Some(ok) {
            self.net_ok.set(Some(ok));
            if let Some(app) = self.app.upgrade() {
                if self.simple { self.render_tiles(&app) } else { self.render_chips(&app) }
            }
        }
    }

    fn render_quick(self: &Rc<Self>, app: &Rc<App>) {
        self.quick.remove_all();
        let cards = self.cards.borrow().clone();
        let mut n = 0;
        for (order, (m, schema, state)) in self.data.borrow().iter() {
            let Some(mc) = cards.iter().find(|c| c.m.id == m.id).cloned() else { continue };
            for id in &mc.spec.quick {
                let (Some(it), Some(st)) = (schema.item(id), state.items.get(id)) else { continue };
                if !matches!(it.kind, ItemKind::Toggle) || !st.available || !visible(app, it) {
                    continue;
                }
                let bx = gtk::Box::new(gtk::Orientation::Horizontal, 10);
                bx.add_css_class("ov-quick");
                bx.add_css_class(&format!("mod-{}", m.id));
                let on = st.value.as_bool() == Some(true);
                if on {
                    bx.add_css_class("on");
                }
                bx.append(&widgets::badge(&m.icon, &format!("mod-{}", m.id)));
                let t = gtk::Box::new(gtk::Orientation::Vertical, 0);
                t.set_hexpand(true);
                t.set_valign(gtk::Align::Center);
                // Largeur naturelle limitée : 4 à 6 raccourcis par ligne, comme sur la maquette
                let tl = widgets::para(&it.title, &["ov-line-title"]);
                tl.set_lines(2);
                tl.set_ellipsize(gtk::pango::EllipsizeMode::End);
                tl.set_max_width_chars(19);
                tl.set_tooltip_text(Some(&it.title));
                t.append(&tl);
                let ml = widgets::label(&m.name, &["ov-line-sub"]);
                ml.set_max_width_chars(16);
                ml.set_ellipsize(gtk::pango::EllipsizeMode::End);
                t.append(&ml);
                bx.append(&t);
                let sw = gtk::Switch::builder().active(on).valign(gtk::Align::Center).build();
                connect_toggle(app, self, &mc, it, &sw, *order);
                bx.append(&sw);
                self.quick.append(&bx);
                n += 1;
            }
        }
        self.quick_title.set_visible(n > 0);
    }

    fn render_repair(&self, app: &Rc<App>) {
        if self.repair.borrow_mut().take().is_some() {
            if self.simple {
                clear(&self.alerts);
            } else {
                self.masonry.remove_key(REPAIR);
            }
        }
        let mut problems: Vec<(String, String, Option<String>, Health)> = Vec::new();
        for (m, schema, state) in self.data.borrow().values() {
            for (id, st) in &state.items {
                if !matches!(st.health, Health::Error | Health::Warning) {
                    continue;
                }
                let Some(it) = schema.item(id) else { continue };
                if !visible(app, it) {
                    continue;
                }
                let why = st.reason.clone().or_else(|| st.detail.clone());
                problems.push((m.id.clone(), it.title.clone(), why, st.health));
            }
        }
        if problems.is_empty() {
            return;
        }
        problems.sort_by_key(|p| if p.3 == Health::Error { 0 } else { 1 });
        let (card, rows, sub) = card_frame(round_icon("dialog-warning-symbolic", "badge-error"), "À regarder", "Ce qui ne fonctionne pas comme prévu");
        card.add_css_class("ov-repair");
        sub.set_text(&format!("{} point{} à voir", problems.len(), if problems.len() > 1 { "s" } else { "" }));
        for (id, title, why, h) in problems.iter().take(5) {
            let b = gtk::Button::builder().label("Voir").build();
            let wa = Rc::downgrade(app);
            let id2 = id.clone();
            b.connect_clicked(move |_| {
                if let Some(a) = wa.upgrade() {
                    a.navigate(Route::Module(id2.clone()));
                }
            });
            rows.append(&line(Some(*h), title, why.as_deref(), None, Some(b.upcast()), None));
        }
        let w: gtk::Widget = card.upcast();
        if self.simple {
            self.alerts.append(&w);
        } else {
            self.masonry.push(REPAIR, "À regarder", &w);
        }
        *self.repair.borrow_mut() = Some(w);
    }

    /// Conseils tirés de l'état réel (jamais de suppositions).
    fn compute_tips(&self) {
        let mut tips: Vec<(String, String, String)> = Vec::new();
        let get = |module: &str, item: &str| -> Option<ItemState> {
            self.data.borrow().values().find(|d| d.0.id == module).and_then(|d| d.2.items.get(item).cloned())
        };
        let off = |module: &str, item: &str| get(module, item).is_some_and(|s| s.available && s.value.as_bool() == Some(false));
        let on = |module: &str, item: &str| get(module, item).is_some_and(|s| s.value.as_bool() == Some(true));
        if off("kaeru", "auto") {
            tips.push(("La sauvegarde automatique n'est pas activée : vos fichiers ne sont copiés nulle part.".into(), "Sauvegarde".into(), "kaeru".into()));
        }
        if off("mamori", "auto_updates") {
            tips.push(("Les correctifs de sécurité ne s'installent pas tout seuls.".into(), "Mises à jour".into(), "mamori".into()));
        }
        if on("tsunagu", "samba") && off("tsunagu", "wsdd") {
            tips.push(("Vos dossiers partagés n'apparaissent pas dans le réseau des PC Windows.".into(), "Rendre visible".into(), "tsunagu".into()));
        }
        for m in self.mounts.borrow().iter() {
            if m.size > 0 && (m.avail as f64) < m.size as f64 * 0.1 {
                tips.push((format!("{} est presque plein ({} libres).", live::mount_label(m), human_bytes(m.avail)), "Faire de la place".into(), "mamori".into()));
            }
        }
        if get("gaming", "gamemode").is_some_and(|s| s.available && s.value.as_bool() == Some(false)) && get("gaming", "steam").is_some_and(|s| s.health == Health::Good) {
            tips.push(("GameMode n'est pas installé : il donne la priorité au jeu en cours.".into(), "Jeux".into(), "gaming".into()));
        }
        if self.tip_i.get() >= tips.len() {
            self.tip_i.set(0);
        }
        *self.tips.borrow_mut() = tips;
        self.render_tip();
    }

    fn render_tip(&self) {
        let tips = self.tips.borrow();
        let Some((text, action, _)) = tips.get(self.tip_i.get()) else {
            self.tipbar.set_visible(false);
            return;
        };
        self.tipbar.set_visible(true);
        self.tip_text.set_markup(&format!("<b>Conseil</b>  {}", glib::markup_escape_text(text)));
        self.tip_btn.set_label(action);
        self.tip_count.set_text(&format!("{}/{}", self.tip_i.get() + 1, tips.len()));
        let several = tips.len() > 1;
        if let Some(p) = self.tip_count.prev_sibling() {
            p.set_visible(several);
        }
        if let Some(n) = self.tip_count.next_sibling() {
            n.set_visible(several);
        }
        self.tip_count.set_visible(several);
    }
}

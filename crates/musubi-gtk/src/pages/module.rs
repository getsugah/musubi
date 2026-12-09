//! Page d'un module natif, construite à partir de son schéma.

use crate::app::App;
use crate::widgets;
use adw::prelude::*;
use gtk::glib;
use musubi_core::manifest::ModuleManifest;
use musubi_core::protocol::display_value;
use musubi_core::schema::*;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

type Updater = Rc<dyn Fn(&ItemState)>;

pub struct Page {
    app: Rc<App>,
    m: ModuleManifest,
    schema: ModuleSchema,
    updaters: RefCell<HashMap<String, Updater>>,
    chips: gtk::Box,
    refreshing: Cell<bool>,
}

pub fn build(app: &Rc<App>, m: &ModuleManifest) -> gtk::Widget {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 20);
    let hero = widgets::module_hero(m);
    root.append(&hero.root);
    if !app.client.connected() {
        let banner = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        banner.add_css_class("offline-banner");
        banner.append(&gtk::Image::from_icon_name("dialog-warning-symbolic"));
        banner.append(&widgets::para(
            "Moteur système injoignable : les réglages système sont affichés en lecture seule. Installez Musubi avec install.sh pour les modifier.",
            &[],
        ));
        root.append(&banner);
    }
    let body = adw::Bin::new();
    body.set_child(Some(&widgets::loading("Mesure de l'état du système…")));
    root.append(&body);

    let app = app.clone();
    let m = m.clone();
    let chips = hero.chips.clone();
    glib::spawn_future_local(async move {
        let schema = match app.schema(&m).await {
            Ok(s) => s,
            Err(e) => {
                body.set_child(Some(&widgets::error_page("Module indisponible", &e)));
                return;
            }
        };
        let page = Rc::new(Page { app: app.clone(), m, schema, updaters: RefCell::new(HashMap::new()), chips, refreshing: Cell::new(false) });
        body.set_child(Some(&page.render()));
        page.refresh_state().await;
    });
    widgets::page_scroller(&root).upcast()
}

fn visible(app: &App, level: Level) -> bool {
    match level {
        Level::Standard => true,
        Level::Advanced => app.advanced.get(),
        Level::Hidden => false,
    }
}

fn subtitle_of(item: &Item, st: &ItemState) -> String {
    if !st.available
        && let Some(r) = &st.reason {
            return match &st.detail {
                Some(d) if st.value.as_bool() == Some(true) || st.value.is_string() => format!("{d} — {r}"),
                _ => r.clone(),
            };
        }
    match (&st.detail, &item.subtitle) {
        (Some(d), _) => d.clone(),
        (None, Some(s)) => s.clone(),
        _ => String::new(),
    }
}

fn base_row(item: &Item) -> (adw::ActionRow, gtk::Image) {
    let row = adw::ActionRow::builder().title(item.title.as_str()).use_markup(false).build();
    if let Some(s) = &item.subtitle {
        row.set_subtitle(s);
    }
    if !item.packages.is_empty() {
        row.set_tooltip_text(Some(&format!("Paquets concernés : {}", item.packages.join(", "))));
    }
    (row, gtk::Image::new())
}

/// Lignes qui acceptent une icône en préfixe.
trait Prefixed {
    fn put(&self, w: &gtk::Image);
    fn take(&self, w: &gtk::Image);
}

impl Prefixed for adw::ActionRow {
    fn put(&self, w: &gtk::Image) {
        self.add_prefix(w);
    }
    fn take(&self, w: &gtk::Image) {
        self.remove(w);
    }
}

impl Prefixed for adw::ExpanderRow {
    fn put(&self, w: &gtk::Image) {
        self.add_prefix(w);
    }
    fn take(&self, w: &gtk::Image) {
        self.remove(w);
    }
}

/// Icône d'état : ajoutée seulement si nécessaire (sinon les titres seraient décalés).
fn set_health(row: &impl Prefixed, icon: &gtk::Image, h: Health) {
    for c in ["health-good", "health-warning", "health-error"] {
        icon.remove_css_class(c);
    }
    match widgets::health_icon(h) {
        Some(i) => {
            icon.set_icon_name(i.icon_name().as_deref());
            for c in i.css_classes() {
                icon.add_css_class(&c);
            }
            if icon.parent().is_none() {
                row.put(icon);
            }
        }
        None => {
            if icon.parent().is_some() {
                row.take(icon);
            }
        }
    }
}

impl Page {
    fn render(self: &Rc<Self>) -> gtk::Widget {
        let col = gtk::Box::new(gtk::Orientation::Vertical, 22);
        for section in &self.schema.sections {
            if !visible(&self.app, section.level) {
                continue;
            }
            let items: Vec<&Item> = section.items.iter().filter(|i| visible(&self.app, i.level)).collect();
            if items.is_empty() {
                continue;
            }
            let group = adw::PreferencesGroup::builder().title(glib::markup_escape_text(&section.title).as_str()).build();
            if let Some(d) = &section.description {
                group.set_description(Some(glib::markup_escape_text(d).as_str()));
            }
            for item in items {
                let (widget, updater) = self.item_widget(item);
                group.add(&widget);
                self.updaters.borrow_mut().insert(item.id.clone(), updater);
            }
            col.append(&group);
        }
        if !self.app.advanced.get() && self.schema.items().any(|i| i.level == Level::Advanced) {
            let hint = widgets::para("D'autres réglages sont disponibles en mode avancé (menu ☰).", &["dim-label"]);
            hint.set_halign(gtk::Align::Center);
            col.append(&hint);
        }
        col.upcast()
    }

    /// Mesure l'état réel et met à jour toutes les lignes.
    pub async fn refresh_state(self: &Rc<Self>) {
        if self.refreshing.replace(true) {
            return;
        }
        let res = self.app.client.state(&self.m).await;
        self.refreshing.set(false);
        let state = match res {
            Ok(s) => s,
            Err(e) => {
                self.app.toast(&format!("Mesure impossible : {e}"));
                return;
            }
        };
        for (id, up) in self.updaters.borrow().iter() {
            let st = state.items.get(id).cloned().unwrap_or_default();
            up(&st);
        }
        self.update_chips(&state);
    }

    fn update_chips(&self, state: &ModuleState) {
        while let Some(c) = self.chips.first_child() {
            self.chips.remove(&c);
        }
        let toggles_on = self
            .schema
            .sections
            .iter()
            .filter(|sec| visible(&self.app, sec.level))
            .flat_map(|sec| sec.items.iter())
            .filter(|i| visible(&self.app, i.level))
            .filter(|i| matches!(i.kind, ItemKind::Toggle))
            .filter(|i| state.items.get(&i.id).and_then(|s| s.as_bool()) == Some(true))
            .count();
        if toggles_on > 0 {
            self.chips.append(&widgets::chip(&format!("{toggles_on} activé{}", if toggles_on > 1 { "s" } else { "" }), Health::Neutral));
        }
        // Seuls les éléments affichés comptent (le mode standard masque l'avancé)
        let shown: Vec<&ItemState> = self
            .schema
            .sections
            .iter()
            .filter(|sec| visible(&self.app, sec.level))
            .flat_map(|sec| sec.items.iter())
            .filter(|i| visible(&self.app, i.level))
            .filter_map(|i| state.items.get(&i.id))
            .collect();
        let errors = shown.iter().filter(|s| s.health == Health::Error).count();
        let warnings = shown.iter().filter(|s| s.health == Health::Warning).count();
        if errors > 0 {
            self.chips.append(&widgets::chip(&format!("{errors} problème{}", if errors > 1 { "s" } else { "" }), Health::Error));
        }
        if warnings > 0 {
            self.chips.append(&widgets::chip(&format!("{warnings} alerte{}", if warnings > 1 { "s" } else { "" }), Health::Warning));
        }
        if errors == 0 && warnings == 0 {
            self.chips.append(&widgets::chip("Tout va bien", Health::Good));
        }
        if !self.app.client.connected() {
            self.chips.append(&widgets::chip("Lecture seule", Health::Warning));
        }
    }

    fn item_widget(self: &Rc<Self>, item: &Item) -> (gtk::Widget, Updater) {
        match &item.kind {
            ItemKind::Toggle => self.toggle(item),
            ItemKind::Choice { options } => self.choice(item, options.clone()),
            ItemKind::Number { min, max, step, unit } => self.number(item, *min, *max, *step, unit.clone()),
            ItemKind::Text { placeholder } => self.text(item, placeholder.clone()),
            ItemKind::Action { label, input, destructive } => self.action(item, label, input.clone(), *destructive),
            ItemKind::Info => self.info(item),
            ItemKind::List { empty } => self.list(item, empty.clone()),
        }
    }

    /// Applique une valeur puis remesure l'état réel.
    async fn apply(self: &Rc<Self>, item: &Item, value: Value, action: bool, progress: impl FnMut(&str, Option<f64>)) -> bool {
        let o = self.app.execute(&self.m, &self.schema, &item.id, value, action, "", progress).await;
        self.refresh_state().await;
        o.ok
    }

    fn toggle(self: &Rc<Self>, item: &Item) -> (gtk::Widget, Updater) {
        let (row, icon) = base_row(item);
        let sw = gtk::Switch::builder().valign(gtk::Align::Center).sensitive(false).build();
        let spinner = gtk::Spinner::new();
        spinner.set_visible(false);
        row.add_suffix(&spinner);
        row.add_suffix(&sw);
        row.set_activatable_widget(Some(&sw));
        let programmatic = Rc::new(Cell::new(false));
        let last = Rc::new(RefCell::new(ItemState::default()));

        let page = self.clone();
        let it = item.clone();
        let (row_c, sp_c, prog_c, last_c) = (row.clone(), spinner.clone(), programmatic.clone(), last.clone());
        sw.connect_state_set(move |sw, want| {
            if prog_c.get() {
                return glib::Propagation::Proceed;
            }
            let (page, it, row, sp, sw, prog, last) = (page.clone(), it.clone(), row_c.clone(), sp_c.clone(), sw.clone(), prog_c.clone(), last_c.clone());
            glib::spawn_future_local(async move {
                let question = if want { it.confirm.clone() } else { it.confirm_off.clone() };
                if let Some(q) = question {
                    let verb = if want { "Activer" } else { "Désactiver" };
                    if !page.app.confirm(&format!("{verb} « {} » ?", it.title), &q, verb, !want).await {
                        prog.set(true);
                        sw.set_active(!want);
                        sw.set_state(!want);
                        prog.set(false);
                        return;
                    }
                }
                sw.set_sensitive(false);
                sp.set_visible(true);
                sp.start();
                row.set_subtitle(if want { "Activation…" } else { "Désactivation…" });
                row.add_css_class("row-progress");
                let r = row.clone();
                page.apply(&it, Value::Bool(want), false, move |msg, _| r.set_subtitle(msg)).await;
                row.remove_css_class("row-progress");
                sp.stop();
                sp.set_visible(false);
                // l'état réel a été remis par refresh_state ; si la mesure a échoué, revenir à l'état connu
                if !sw.is_sensitive() {
                    let st = last.borrow().clone();
                    prog.set(true);
                    let b = st.as_bool().unwrap_or(false);
                    sw.set_active(b);
                    sw.set_state(b);
                    prog.set(false);
                    sw.set_sensitive(st.available);
                    row.set_subtitle(&subtitle_of(&it, &st));
                }
            });
            glib::Propagation::Stop
        });


        let it = item.clone();
        let row_u = row.clone();
        let up: Updater = Rc::new(move |st: &ItemState| {
            *last.borrow_mut() = st.clone();
            programmatic.set(true);
            let b = st.as_bool().unwrap_or(false);
            sw.set_active(b);
            sw.set_state(b);
            programmatic.set(false);
            sw.set_sensitive(st.available);
            row_u.set_subtitle(&subtitle_of(&it, st));
            set_health(&row_u, &icon, st.health);
        });
        (row.upcast(), up)
    }

    fn choice(self: &Rc<Self>, item: &Item, static_options: Vec<ChoiceOption>) -> (gtk::Widget, Updater) {
        let row = adw::ComboRow::builder().title(item.title.as_str()).use_markup(false).sensitive(false).build();
        if let Some(s) = &item.subtitle {
            row.set_subtitle(s);
        }
        let options: Rc<RefCell<Vec<ChoiceOption>>> = Rc::new(RefCell::new(Vec::new()));
        let programmatic = Rc::new(Cell::new(false));
        let page = self.clone();
        let it = item.clone();
        let (opts_c, prog_c) = (options.clone(), programmatic.clone());
        row.connect_selected_notify(move |row| {
            if prog_c.get() {
                return;
            }
            let Some(opt) = opts_c.borrow().get(row.selected() as usize).cloned() else { return };
            let (page, it, row) = (page.clone(), it.clone(), row.clone());
            glib::spawn_future_local(async move {
                row.set_sensitive(false);
                row.set_subtitle("Application…");
                let r = row.clone();
                page.apply(&it, Value::String(opt.value), false, move |msg, _| r.set_subtitle(msg)).await;
            });
        });
        let it = item.clone();
        let row_u = row.clone();
        let up: Updater = Rc::new(move |st: &ItemState| {
            let opts = st.options.clone().unwrap_or_else(|| static_options.clone());
            programmatic.set(true);
            let labels: Vec<&str> = opts.iter().map(|o| o.label.as_str()).collect();
            row_u.set_model(Some(&gtk::StringList::new(&labels)));
            let current = st.value.as_str().unwrap_or_default();
            match opts.iter().position(|o| o.value == current) {
                Some(i) => row_u.set_selected(i as u32),
                None => row_u.set_selected(gtk::INVALID_LIST_POSITION),
            }
            let empty = opts.is_empty();
            *options.borrow_mut() = opts;
            programmatic.set(false);
            row_u.set_sensitive(st.available && !empty);
            row_u.set_subtitle(&subtitle_of(&it, st));
        });
        (row.upcast(), up)
    }

    fn number(self: &Rc<Self>, item: &Item, min: f64, max: f64, step: f64, unit: Option<String>) -> (gtk::Widget, Updater) {
        let (row, icon) = base_row(item);
        let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, min, max, step);
        scale.set_size_request(200, -1);
        scale.set_draw_value(false);
        scale.set_valign(gtk::Align::Center);
        scale.set_sensitive(false);
        let unit = unit.unwrap_or_default();
        let value = gtk::Label::new(None);
        value.add_css_class("value-label");
        value.set_width_chars(6);
        value.set_xalign(1.0);
        row.add_suffix(&scale);
        row.add_suffix(&value);
        let programmatic = Rc::new(Cell::new(false));
        let generation = Rc::new(Cell::new(0u32));
        let page = self.clone();
        let it = item.clone();
        let (prog_c, value_c, unit_c) = (programmatic.clone(), value.clone(), unit.clone());
        scale.connect_value_changed(move |sc| {
            let v = (sc.value() / step).round() * step;
            value_c.set_text(format!("{} {unit_c}", display_value(&json!(v))).trim());
            if prog_c.get() {
                return;
            }
            // Application 400 ms après le dernier mouvement
            let g = generation.get().wrapping_add(1);
            generation.set(g);
            let (gen_c, page, it) = (generation.clone(), page.clone(), it.clone());
            glib::timeout_add_local_once(std::time::Duration::from_millis(400), move || {
                if gen_c.get() != g {
                    return;
                }
                glib::spawn_future_local(async move {
                    page.apply(&it, json!(v), false, |_, _| {}).await;
                });
            });
        });
        let it = item.clone();
        let row_u = row.clone();
        let up: Updater = Rc::new(move |st: &ItemState| {
            programmatic.set(true);
            if let Some(v) = st.value.as_f64() {
                scale.set_value(v);
                value.set_text(format!("{} {unit}", display_value(&st.value)).trim());
            }
            programmatic.set(false);
            scale.set_sensitive(st.available && st.value.is_number());
            row_u.set_subtitle(&subtitle_of(&it, st));
            set_health(&row_u, &icon, st.health);
        });
        (row.upcast(), up)
    }

    fn text(self: &Rc<Self>, item: &Item, placeholder: Option<String>) -> (gtk::Widget, Updater) {
        let row = adw::EntryRow::builder().title(item.title.as_str()).use_markup(false).show_apply_button(true).sensitive(false).build();
        if let Some(p) = placeholder {
            row.set_tooltip_text(Some(&format!("Exemple : {p}")));
        }
        let page = self.clone();
        let it = item.clone();
        row.connect_apply(move |row| {
            let text = row.text().trim().to_string();
            let (page, it, row) = (page.clone(), it.clone(), row.clone());
            glib::spawn_future_local(async move {
                if let Some(q) = &it.confirm
                    && !page.app.confirm(&it.title, q, "Modifier", false).await {
                        return;
                    }
                row.set_sensitive(false);
                page.apply(&it, Value::String(text), false, |_, _| {}).await;
            });
        });
        let row_u = row.clone();
        let up: Updater = Rc::new(move |st: &ItemState| {
            if !row_u.has_focus() {
                row_u.set_text(st.value.as_str().unwrap_or_default());
            }
            row_u.set_sensitive(st.available);
            if let Some(d) = &st.detail {
                row_u.set_tooltip_text(Some(d));
            }
        });
        (row.upcast(), up)
    }

    fn info(self: &Rc<Self>, item: &Item) -> (gtk::Widget, Updater) {
        let (row, icon) = base_row(item);
        let value = gtk::Label::builder().xalign(1.0).ellipsize(gtk::pango::EllipsizeMode::End).max_width_chars(40).build();
        value.add_css_class("value-label");
        value.set_selectable(true);
        row.add_suffix(&value);
        let it = item.clone();
        let row_u = row.clone();
        let up: Updater = Rc::new(move |st: &ItemState| {
            value.set_text(&if st.value.is_null() { String::new() } else { display_value(&st.value) });
            row_u.set_subtitle(&subtitle_of(&it, st));
            set_health(&row_u, &icon, st.health);
        });
        (row.upcast(), up)
    }

    fn data_row(self: &Rc<Self>, r: &Row) -> adw::ActionRow {
        let row = adw::ActionRow::builder().title(r.title.as_str()).use_markup(false).build();
        row.set_title_selectable(true);
        if let Some(s) = &r.subtitle {
            row.set_subtitle(s);
        }
        if let Some(i) = widgets::health_icon(r.health) {
            row.add_prefix(&i);
        }
        if let Some(v) = &r.value {
            let l = gtk::Label::new(Some(v));
            l.add_css_class("value-label");
            l.set_selectable(true);
            row.add_suffix(&l);
        }
        for a in r.more.iter().chain(r.action.iter()) {
            let b = gtk::Button::builder().label(a.label.as_str()).valign(gtk::Align::Center).build();
            if a.destructive {
                b.add_css_class("destructive-action");
            }
            let page = self.clone();
            let (a, title) = (a.clone(), r.title.clone());
            b.connect_clicked(move |b| {
                let (page, a, title, b) = (page.clone(), a.clone(), title.clone(), b.clone());
                glib::spawn_future_local(async move {
                    let Some(def) = page.schema.item(&a.item).cloned() else { return };
                    if a.destructive
                        && !page
                            .app
                            .confirm(&format!("{} « {title} » ?", a.label), "Cette opération ne peut pas être annulée depuis l'historique.", &a.label, true)
                            .await
                    {
                        return;
                    }
                    let value = match &a.input {
                        None => a.value.clone(),
                        Some(i) => match page.app.ask_input(&a.label, i).await {
                            Some(v) => serde_json::json!({ "target": a.value, "input": v }),
                            None => return,
                        },
                    };
                    b.set_sensitive(false);
                    let action = def.kind.is_action();
                    page.apply(&def, value, action, |_, _| {}).await;
                    b.set_sensitive(true);
                });
            });
            row.add_suffix(&b);
        }
        row
    }

    fn list(self: &Rc<Self>, item: &Item, empty: Option<String>) -> (gtk::Widget, Updater) {
        let row = adw::ExpanderRow::builder().title(item.title.as_str()).use_markup(false).build();
        row.add_css_class("musubi-expander");
        let icon = gtk::Image::new();
        let count = gtk::Label::new(None);
        count.add_css_class("chip");
        count.set_valign(gtk::Align::Center);
        count.set_visible(false);
        row.add_suffix(&count);
        let children: Rc<RefCell<Vec<adw::ActionRow>>> = Rc::new(RefCell::new(Vec::new()));
        let first = Rc::new(Cell::new(true));
        let page = self.clone();
        let it = item.clone();
        let row_u = row.clone();
        let up: Updater = Rc::new(move |st: &ItemState| {
            for c in children.borrow_mut().drain(..) {
                row_u.remove(&c);
            }
            let rows = st.rows.clone().unwrap_or_default();
            for r in &rows {
                let w = page.data_row(r);
                row_u.add_row(&w);
                children.borrow_mut().push(w);
            }
            let n = rows.len();
            count.set_text(&n.to_string());
            count.set_visible(n > 0);
            row_u.set_enable_expansion(n > 0);
            if n > 0 { row_u.add_css_class("has-rows") } else { row_u.remove_css_class("has-rows") }
            if first.replace(false) {
                row_u.set_expanded((1..=50).contains(&n));
            }
            let sub = if !st.available {
                st.reason.clone().unwrap_or_default()
            } else if n == 0 {
                empty.clone().unwrap_or_else(|| "Aucun élément".into())
            } else {
                st.detail.clone().or(it.subtitle.clone()).unwrap_or_default()
            };
            row_u.set_subtitle(&sub);
            set_health(&row_u, &icon, st.health);
        });
        (row.upcast(), up)
    }

    fn action(self: &Rc<Self>, item: &Item, label: &str, input: Option<Input>, destructive: bool) -> (gtk::Widget, Updater) {
        let row = adw::ExpanderRow::builder().title(item.title.as_str()).use_markup(false).enable_expansion(false).build();
        row.add_css_class("musubi-expander");
        if let Some(s) = &item.subtitle {
            row.set_subtitle(s);
        }
        let icon = gtk::Image::new();
        let spinner = gtk::Spinner::new();
        spinner.set_visible(false);
        row.add_suffix(&spinner);
        let button = gtk::Button::builder().label(label).valign(gtk::Align::Center).sensitive(false).build();
        if destructive {
            button.add_css_class("destructive-action");
        }
        row.add_suffix(&button);
        let busy = Rc::new(Cell::new(false));
        let results: Rc<RefCell<Vec<adw::ActionRow>>> = Rc::new(RefCell::new(Vec::new()));
        let page = self.clone();
        let it = item.clone();
        let (row_c, sp_c, res_c, busy_c) = (row.clone(), spinner.clone(), results.clone(), busy.clone());
        button.connect_clicked(move |b| {
            let (page, it, row, sp, res, b, input, busy) =
                (page.clone(), it.clone(), row_c.clone(), sp_c.clone(), res_c.clone(), b.clone(), input.clone(), busy_c.clone());
            glib::spawn_future_local(async move {
                let value = match &input {
                    None => Value::Null,
                    Some(i) => match page.app.ask_input(&it.title, i).await {
                        Some(v) => v,
                        None => return,
                    },
                };
                let question = it.confirm.clone().or_else(|| destructive.then(|| "Cette opération ne peut pas être annulée.".to_string()));
                if let Some(q) = question
                    && !page.app.confirm(&format!("{} ?", it.title), &q, "Continuer", destructive).await {
                        return;
                    }
                busy.set(true);
                b.set_sensitive(false);
                sp.set_visible(true);
                sp.start();
                row.add_css_class("row-progress");
                let r = row.clone();
                let o = page
                    .app
                    .execute(&page.m, &page.schema, &it.id, value, true, "", move |msg, f| {
                        r.set_subtitle(&match f {
                            Some(f) => format!("{msg} ({:.0} %)", f * 100.0),
                            None => msg.to_string(),
                        })
                    })
                    .await;
                row.remove_css_class("row-progress");
                sp.stop();
                sp.set_visible(false);
                for c in res.borrow_mut().drain(..) {
                    row.remove(&c);
                }
                if let Some(rows) = &o.rows {
                    for r in rows {
                        let w = page.data_row(r);
                        row.add_row(&w);
                        res.borrow_mut().push(w);
                    }
                }
                let has = !res.borrow().is_empty();
                row.set_enable_expansion(has);
                row.set_expanded(has);
                if has { row.add_css_class("has-rows") } else { row.remove_css_class("has-rows") }
                busy.set(false);
                page.refresh_state().await;
                row.set_subtitle(&o.message);
            });
        });
        let it = item.clone();
        let row_u = row.clone();
        let label = label.to_string();
        let up: Updater = Rc::new(move |st: &ItemState| {
            if busy.get() {
                return;
            }
            button.set_sensitive(st.available);
            let done = !st.available && st.value.as_bool() == Some(true);
            // action déjà réalisée (pilotes installés…) : le bouton le dit
            button.set_label(if done { st.reason.as_deref().unwrap_or("Fait") } else { &label });
            if !row_u.enables_expansion() {
                row_u.set_subtitle(&subtitle_of(&it, st));
            }
            set_health(&row_u, &icon, st.health);
        });
        (row.upcast(), up)
    }
}

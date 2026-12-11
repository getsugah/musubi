//! Palette propre à Musubi, claire ou sombre selon le thème actif, à la place
//! des gris d'Adwaita. Chargée au-dessus d'un thème personnel (gtk.css) pour
//! garder l'identité de Musubi, et rechargée quand le thème change.


/// (couleur nommée, clair, sombre)
const COLORS: &[(&str, &str, &str)] = &[
    ("accent_bg_color", "#7b5de8", "#8b6cf0"),
    ("accent_fg_color", "#ffffff", "#ffffff"),
    ("accent_color", "#6244d4", "#b9a2ff"),
    ("window_bg_color", "#f5f3fb", "#141120"),
    ("window_fg_color", "#1d1930", "#ecebf2"),
    ("view_bg_color", "#f5f3fb", "#141120"),
    ("view_fg_color", "#1d1930", "#ecebf2"),
    ("headerbar_bg_color", "#f5f3fb", "#141120"),
    ("headerbar_fg_color", "#1d1930", "#ecebf2"),
    ("headerbar_backdrop_color", "#f5f3fb", "#141120"),
    ("sidebar_bg_color", "#ece7f8", "#100d1a"),
    ("sidebar_fg_color", "#1d1930", "#ecebf2"),
    ("sidebar_backdrop_color", "#ece7f8", "#100d1a"),
    ("card_bg_color", "#ffffff", "#1c1830"),
    ("card_fg_color", "#1d1930", "#ecebf2"),
    ("popover_bg_color", "#ffffff", "#211c36"),
    ("popover_fg_color", "#1d1930", "#ecebf2"),
    ("dialog_bg_color", "#ffffff", "#211c36"),
    ("dialog_fg_color", "#1d1930", "#ecebf2"),
    ("success_color", "#1f9d55", "#3fbf6f"),
    ("warning_color", "#c07a00", "#e7a93b"),
    ("error_color", "#d4363f", "#e5564e"),
];

/// Feuille de style de la palette (couleurs nommées et variables de libadwaita 1.6+).
pub fn css(dark: bool) -> String {
    let mut s = String::new();
    for (name, light, dk) in COLORS {
        s.push_str(&format!("@define-color {name} {};\n", if dark { dk } else { light }));
    }
    s.push_str(":root {\n");
    for (name, light, dk) in COLORS {
        s.push_str(&format!("  --{}: {};\n", name.replace('_', "-"), if dark { dk } else { light }));
    }
    s.push_str("}\n");
    // Petites touches de vie
    s.push_str(
        ".ov-hello { color: @accent_color; }\n\
         .side-brand .musubi-brand { color: @accent_color; }\n\
         .ov-card { background-image: linear-gradient(160deg, alpha(@accent_bg_color, 0.07), transparent 55%); }\n",
    );
    s
}

/// Installe la palette pour tout l'affichage et la suit quand le thème change.
pub fn install() {
    let Some(display) = gtk::gdk::Display::default() else { return };
    let provider = gtk::CssProvider::new();
    let sm = adw::StyleManager::default();
    provider.load_from_string(&css(sm.is_dark()));
    gtk::style_context_add_provider_for_display(&display, &provider, gtk::STYLE_PROVIDER_PRIORITY_USER + 1);
    sm.connect_dark_notify(move |sm| provider.load_from_string(&css(sm.is_dark())));
}

#[cfg(test)]
mod tests {
    #[test]
    fn both_palettes_define_every_color() {
        for dark in [false, true] {
            let c = super::css(dark);
            assert_eq!(c.matches("@define-color").count(), super::COLORS.len());
            assert!(c.contains("--accent-bg-color:"));
        }
        assert!(super::css(true).contains("window_bg_color #141120"));
    }
}

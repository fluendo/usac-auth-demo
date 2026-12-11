const CSS: &str = r#"
window { background-color: #f3f6fa; color: #1b2430; }

.header { background-color: #ffffff; border-bottom: 1px solid #e3e9f0; padding: 10px 24px; }
.brand-mark { font-size: 15px; font-weight: 800; color: #1b2430; }
.brand-accent { font-size: 16px; font-weight: 800; color: #1a63f4; }
.brand-sep { background-color: #dde4ec; min-width: 1px; min-height: 22px; }
.header-title { font-size: 11px; font-weight: 700; color: #8b96a6; letter-spacing: 1.5px; }
.live-dot { background-color: #1a63f4; border-radius: 99px; min-width: 8px; min-height: 8px; }
.live-label { font-size: 11px; font-weight: 700; color: #7b8794; }

.eyebrow { font-size: 11px; font-weight: 700; color: #8b96a6; }
.h1 { font-size: 30px; font-weight: 800; }
.subtitle { font-size: 13px; color: #7b8794; }
.chip { font-size: 11px; font-weight: 700; color: #4a5566; background-color: #ffffff; border: 1px solid #e3e9f0; border-radius: 99px; padding: 3px 10px; }
.chip-blue { color: #1a63f4; background-color: #eef4ff; border-color: #d6e4ff; }

.card { background-color: #ffffff; border: 1px solid #e3e9f0; border-radius: 12px; padding: 14px 16px; }
.panel { background-color: #ffffff; border: 1px solid #e0e0e0; border-radius: 12px; padding: 12px; }
.card-tight { padding: 10px 16px; }
.card-title { font-size: 18px; font-weight: 800; }
.section-label { font-size: 11px; font-weight: 700; color: #8b96a6; }
.muted { color: #7b8794; font-size: 12px; }
.value { font-size: 13px; color: #1b2430; }
.value-dim { color: #9aa5b4; }
.loaded { font-size: 11px; font-weight: 700; color: #1f8c59; }
.loaded-bad { color: #d64545; }

.entry { border-radius: 8px; padding: 4px 10px; min-height: 0; }
.suggested { background-image: none; background-color: #1a63f4; color: #ffffff; border-radius: 8px; font-weight: 700; padding: 4px 14px; min-height: 0; }
.compact { min-height: 0; padding: 4px 14px; }
.suggested:hover { background-color: #1557d6; }
.flat { background-image: none; background-color: transparent; border: none; padding: 4px; border-radius: 6px; }
.flat:hover { background-color: #eef2f7; }
.flat:active { background-color: #e2e9f2; }
button:hover { background-color: #eef2f7; }
button:active { background-color: #e2e9f2; }
.play-toggle { border-radius: 99px; min-width: 34px; min-height: 34px; }
.overlay-play { border-radius: 99px; min-width: 62px; min-height: 62px; background-image: none; background-color: rgba(255,255,255,0.92); border: none; color: #1b2430; }

.video-area { background-color: #0b1f2a; border-radius: 10px; }
.video-chip { font-size: 10px; font-weight: 700; color: #ffffff; background-color: rgba(10,20,30,0.55); border-radius: 4px; padding: 2px 6px; }
.time { font-size: 11px; color: #7b8794; font-family: monospace; }

.pill { font-size: 11px; font-weight: 800; border-radius: 99px; padding: 3px 10px; }
.pill-ok { background-color: #e9f8f0; color: #1f8c59; }
.pill-bad { background-color: #fdeeee; color: #d64545; }
.pill-wait { background-color: #eef1f5; color: #7b8794; }
.pill-blue { background-color: #eef4ff; color: #1a63f4; }

.results-title { font-size: 20px; font-weight: bold; color: #111827; margin-bottom: 14px; }
.result-card { background-color: #ffffff; border: 1px solid #e5e7eb; border-radius: 10px; padding: 12px; }
.card-ok { background-color: #f0fdf4; border-color: #bbf7d0; }
.card-fail { background-color: #fef2f2; border-color: #fecaca; }
.card-wait { background-color: #f9fafb; border-color: #e5e7eb; }
.status-title { font-size: 14px; font-weight: bold; color: #111827; }
.detail-key { font-size: 12px; color: #8a919c; }
.detail-val { font-size: 13px; color: #111827; }
.uuid-val { font-family: monospace; font-size: 11px; color: #111827; }
.solid-pill { font-size: 10px; font-weight: 600; color: #ffffff; border-radius: 6px; padding: 2px 8px; }
.solid-ok { background-color: #3bb278; }
.solid-fail { background-color: #dc2626; }
.solid-wait { background-color: #9ca3af; }

.tamper-label { font-size: 13px; color: #1b2430; }
.settings-gear { color: #7b8794; padding: 0; min-width: 0; min-height: 0; border: none; background: none; background-color: transparent; background-image: none; box-shadow: none; }
.settings-gear > button { font-size: 13px; color: #7b8794; padding: 0; min-width: 0; min-height: 0; border: none; border-radius: 0; background: none; background-color: transparent; background-image: none; box-shadow: none; }
.settings-gear > button:hover { color: #4b5563; background: none; background-color: transparent; background-image: none; box-shadow: none; }
.settings-gear arrow { -gtk-icon-source: none; }
.settings-entry { min-width: 52px; font-size: 12px; }
.tamper-switch { background-color: #eef1f5; border: 1px solid #d8dde5; border-radius: 5px; padding: 0; }
.tamper-seg { background-image: none; background-color: transparent; border: none; box-shadow: none; border-radius: 4px; font-size: 11px; font-weight: 600; color: #7b8794; min-width: 59px; min-height: 23px; padding: 0 8px; }
.tamper-seg:hover { background-color: #e4e9f0; }
.tamper-off.selected { background-color: #ffffff; color: #1b2430; border: 1px solid #d8dde5; font-weight: 700; }
.tamper-on.selected { background-color: #d64545; color: #ffffff; border: 1px solid #d64545; font-weight: 700; }

.chip-ok { background-color: #f2fbf7; border: 1px solid #c9efdc; border-radius: 8px; padding: 6px 10px; }
.chip-bad { background-color: #fef5f5; border: 1px solid #f6cdcd; border-radius: 8px; padding: 6px 10px; }
.chip-range { font-size: 10px; color: #7b8794; font-family: monospace; }
.chip-status { font-size: 12px; font-weight: 700; }
.chip-status-ok { color: #1f8c59; }
.chip-status-bad { color: #d64545; }
.legend-symbol { font-size: 13px; }
.legend-playback { color: #1a63f4; }
.legend-auth { color: #1f8c59; }
.legend-text { font-size: 11px; color: #7b8794; }

scale trough highlight { background-color: #1a63f4; }
"#;

pub fn load_styles() {
    let css = gtk::CssProvider::new();
    css.load_from_data(CSS);

    gtk::style_context_add_provider_for_display(
        &gdk::Display::default().expect("no display"),
        &css,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );

    if let Some(settings) = gtk::Settings::default() {
        settings.set_gtk_icon_theme_name(Some("Adwaita"));
    }
}

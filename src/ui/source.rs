use gtk::prelude::*;
use std::path::Path;

pub struct SourceCard {
    pub root: gtk::Box,
    pub entry: gtk::Entry,
    pub browse: gtk::Button,
    pub load: gtk::Button,
    pub loaded: gtk::Label,
    pub meta: gtk::Label,
}

impl SourceCard {
    pub fn new(media_dir: &Path) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 6);
        root.set_css_classes(&["card", "card-tight"]);

        let eyebrow = gtk::Label::builder()
            .label("SOURCE FILE")
            .css_classes(["section-label"])
            .xalign(0.0)
            .build();

        let loaded = gtk::Label::builder()
            .label("No file")
            .css_classes(["loaded"])
            .halign(gtk::Align::End)
            .build();

        let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        header.append(&eyebrow);
        header.append(&loaded);
        loaded.set_hexpand(true);
        loaded.set_halign(gtk::Align::End);

        let icon = gtk::Image::from_icon_name("x-office-document-symbolic");
        icon.set_pixel_size(18);

        let entry = gtk::Entry::builder()
            .placeholder_text(format!("Choose a video from {}", media_dir.display()))
            .hexpand(true)
            .css_classes(["entry"])
            .build();

        let browse = gtk::Button::builder()
            .label("Browse…")
            .css_classes(["compact"])
            .build();
        let load = gtk::Button::builder()
            .label("Load file")
            .css_classes(["suggested"])
            .build();

        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        row.append(&icon);
        row.append(&entry);
        row.append(&browse);
        row.append(&load);

        let meta = gtk::Label::builder()
            .label("Select a recorded file with USAC audio and H.265 video.")
            .css_classes(["muted"])
            .xalign(0.0)
            .wrap(true)
            .lines(1)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .build();

        root.append(&header);
        root.append(&row);
        root.append(&meta);

        Self {
            root,
            entry,
            browse,
            load,
            loaded,
            meta,
        }
    }

    pub fn set_loaded(&self, path: &Path) {
        self.entry.set_text(&path.display().to_string());
        self.loaded.set_text("✓ Loaded");
        self.loaded.set_css_classes(&["loaded"]);
    }

    pub fn set_error(&self, message: &str) {
        self.loaded.set_text("✗ Failed");
        self.loaded.set_css_classes(&["loaded", "loaded-bad"]);
        self.meta.set_text(message);
        self.meta.set_css_classes(&["muted", "loaded-bad"]);
        self.meta.set_tooltip_text(Some(message));
    }

    pub fn clear_message(&self) {
        self.meta.set_css_classes(&["muted"]);
        self.meta.set_tooltip_text(None);
    }
}

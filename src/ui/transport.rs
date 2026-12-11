use gtk::prelude::*;

pub struct Transport {
    pub root: gtk::Box,
    pub video_box: gtk::Box,
    pub play: gtk::ToggleButton,
    pub seek: gtk::Scale,
    pub current: gtk::Label,
    pub duration: gtk::Label,
    pub volume: gtk::Scale,
    pub mute: gtk::Button,
    pub fullscreen: gtk::Button,
    pub reload: gtk::Button,
    pub overlay_play: gtk::Button,
    pub video_chip: gtk::Label,
    pub audio_chip: gtk::Label,
}

impl Transport {
    pub fn new() -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 10);
        root.add_css_class("card");

        let video_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
        video_box.add_css_class("video-area");
        video_box.set_size_request(-1, 218);
        video_box.set_hexpand(true);
        video_box.set_vexpand(true);

        let video_chip = gtk::Label::builder()
            .label("waiting")
            .css_classes(["video-chip"])
            .build();
        let audio_chip = gtk::Label::builder()
            .label("waiting")
            .css_classes(["video-chip"])
            .build();
        let chips = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        chips.set_halign(gtk::Align::Start);
        chips.set_valign(gtk::Align::Start);
        chips.set_margin_top(10);
        chips.set_margin_start(10);
        chips.append(&video_chip);
        chips.append(&audio_chip);

        let overlay_play = gtk::Button::builder()
            .icon_name("media-playback-start-symbolic")
            .css_classes(["overlay-play"])
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .tooltip_text("Play")
            .build();

        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&video_box));
        overlay.add_overlay(&chips);
        overlay.add_overlay(&overlay_play);
        overlay.set_vexpand(true);

        let play = gtk::ToggleButton::builder()
            .icon_name("media-playback-start-symbolic")
            .css_classes(["flat", "play-toggle"])
            .tooltip_text("Play / pause")
            .active(false)
            .build();

        let reload = gtk::Button::builder()
            .icon_name("view-refresh-symbolic")
            .css_classes(["flat"])
            .tooltip_text("Reload file")
            .build();

        let current = gtk::Label::builder()
            .label("00:00")
            .css_classes(["time"])
            .build();

        let seek = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 1.0, 0.001);
        seek.set_draw_value(false);
        seek.set_hexpand(true);
        seek.set_tooltip_text(Some("Seek"));

        let duration = gtk::Label::builder()
            .label("00:00")
            .css_classes(["time"])
            .build();

        let mute = gtk::Button::builder()
            .icon_name("audio-volume-high-symbolic")
            .css_classes(["flat"])
            .tooltip_text("Mute")
            .build();

        let volume = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 1.0, 0.01);
        volume.set_draw_value(false);
        volume.set_size_request(90, -1);
        volume.set_value(0.8);
        volume.set_tooltip_text(Some("Volume"));

        let fullscreen = gtk::Button::builder()
            .icon_name("view-fullscreen-symbolic")
            .css_classes(["flat"])
            .tooltip_text("Fullscreen")
            .build();

        let controls = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        controls.append(&play);
        controls.append(&reload);
        controls.append(&current);
        controls.append(&seek);
        controls.append(&duration);
        controls.append(&mute);
        controls.append(&volume);
        controls.append(&fullscreen);

        let eyebrow = gtk::Label::builder()
            .label("MEDIA PLAYER")
            .css_classes(["section-label"])
            .xalign(0.0)
            .build();

        root.append(&eyebrow);
        root.append(&overlay);
        root.append(&controls);

        Self {
            root,
            video_box,
            play,
            seek,
            current,
            duration,
            volume,
            mute,
            fullscreen,
            reload,
            overlay_play,
            video_chip,
            audio_chip,
        }
    }

    pub fn set_video(&self, paintable: &gdk::Paintable) {
        while let Some(child) = self.video_box.first_child() {
            self.video_box.remove(&child);
        }
        let picture = gtk::Picture::new();
        picture.set_paintable(Some(paintable));
        picture.set_can_shrink(true);
        picture.set_content_fit(gtk::ContentFit::Contain);
        picture.set_hexpand(true);
        picture.set_vexpand(true);
        self.video_box.append(&picture);
    }

    pub fn clear_video(&self) {
        while let Some(child) = self.video_box.first_child() {
            self.video_box.remove(&child);
        }
    }

    pub fn set_playing(&self, playing: bool) {
        self.play.set_active(playing);
        self.play.set_icon_name(if playing {
            "media-playback-pause-symbolic"
        } else {
            "media-playback-start-symbolic"
        });
        self.overlay_play.set_visible(!playing);
    }
}

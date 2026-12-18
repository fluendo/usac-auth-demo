use std::cell::{Cell, RefCell};

use gtk::prelude::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tone {
    Ok,
    Fail,
    Wait,
}

impl Tone {
    /// Verifier status strings: "valid" / "invalid", plus the older
    /// "ok" / "bad" spelling. Anything else (empty included) is still waiting.
    fn from_state(state: &str) -> Self {
        match state {
            "ok" | "valid" => Tone::Ok,
            "bad" | "fail" | "invalid" => Tone::Fail,
            _ => Tone::Wait,
        }
    }

    fn class(self) -> &'static str {
        match self {
            Tone::Ok => "ok",
            Tone::Fail => "fail",
            Tone::Wait => "wait",
        }
    }
}

struct Header {
    title: gtk::Label,
}

impl Header {
    fn new(title: &str) -> Self {
        Self {
            title: title_label(title),
        }
    }

    fn set(&self, title: &str) {
        set_if_changed(&self.title, title);
    }
}

struct StreamCard {
    root: gtk::Box,
    header: Header,
    own_pill: gtk::Label,
    c2pa_pill: gtk::Label,
    name: &'static str,
    own_label: &'static str,
    fail_word: &'static str,
    own: Cell<Tone>,
    c2pa: Cell<Tone>,
    detail: RefCell<String>,
}

impl StreamCard {
    fn new(name: &'static str, own_label: &'static str, fail_word: &'static str) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 8);
        root.set_css_classes(&["result-card", "card-wait"]);

        let header = Header::new(&format!("{name}: Waiting…"));

        let own_pill = solid_pill("", Tone::Wait);
        let c2pa_pill = solid_pill("C2PA Waiting…", Tone::Wait);
        let pills = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        pills.set_halign(gtk::Align::Start);
        pills.append(&own_pill);
        pills.append(&c2pa_pill);

        root.append(&header.title);
        root.append(&pills);

        let card = Self {
            root,
            header,
            own_pill,
            c2pa_pill,
            name,
            own_label,
            fail_word,
            own: Cell::new(Tone::Wait),
            c2pa: Cell::new(Tone::Wait),
            detail: RefCell::new("Waiting for segments".to_string()),
        };
        card.render();
        card
    }

    /// One verifier result: each pill comes from its own status, the
    /// certificate and error go to the tooltip together with `note`.
    fn show_result(
        &self,
        own_status: &str,
        c2pa_status: &str,
        certificate: &str,
        error: &str,
        note: &str,
    ) {
        self.own.set(Tone::from_state(own_status));
        self.c2pa.set(Tone::from_state(c2pa_status));

        let mut lines = vec![
            format!("mediaauth: {}", or_wait(own_status)),
            format!("c2pa: {}", or_wait(c2pa_status)),
        ];
        if !certificate.is_empty() {
            lines.push(format!("certificate: {certificate}"));
        }
        if !error.is_empty() {
            lines.push(error.to_string());
        }
        if !note.is_empty() {
            lines.push(note.to_string());
        }
        self.detail.replace(lines.join("\n"));
        self.render();
    }

    fn reset(&self) {
        self.own.set(Tone::Wait);
        self.c2pa.set(Tone::Wait);
        self.detail.replace("Waiting for segments".to_string());
        self.render();
    }

    fn render(&self) {
        let (own, c2pa) = (self.own.get(), self.c2pa.get());
        // Green only when both checks agree; red if either fails.
        let combined = match (own, c2pa) {
            (Tone::Fail, _) | (_, Tone::Fail) => Tone::Fail,
            (Tone::Ok, Tone::Ok) => Tone::Ok,
            _ => Tone::Wait,
        };

        let verdict = match combined {
            Tone::Ok => "Authentic",
            Tone::Fail => self.fail_word,
            Tone::Wait => "Waiting…",
        };
        self.header.set(&format!("{}: {verdict}", self.name));
        self.root
            .set_css_classes(&["result-card", &format!("card-{}", combined.class())]);
        self.root.set_tooltip_text(Some(&self.detail.borrow()));

        set_pill(&self.own_pill, self.own_label, own, self.fail_word);
        set_pill(&self.c2pa_pill, "C2PA", c2pa, "Invalid");
    }
}

/// Cross-stream content UUID comparison: both streams must report the same UUID.
struct UidCard {
    root: gtk::Box,
    header: Header,
    video: gtk::Label,
    audio: gtk::Label,
    uids: RefCell<[Option<String>; 2]>,
}

impl UidCard {
    fn new() -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 8);
        root.set_css_classes(&["result-card", "card-wait"]);

        let header = Header::new("Content UUID: Waiting…");

        let video = uuid_value();
        let audio = uuid_value();
        let grid = gtk::Grid::builder()
            .row_spacing(4)
            .column_spacing(8)
            .build();
        add_detail(&grid, 0, "VIDEO", &video);
        add_detail(&grid, 1, "AUDIO", &audio);

        root.append(&header.title);
        root.append(&grid);

        let card = Self {
            root,
            header,
            video,
            audio,
            uids: RefCell::new([None, None]),
        };
        card.render();
        card
    }

    fn set(&self, video: bool, uid: &str) {
        if uid.is_empty() {
            return;
        }
        let slot = usize::from(!video);
        self.uids.borrow_mut()[slot] = Some(uid.to_string());
        self.render();
    }

    fn reset(&self) {
        *self.uids.borrow_mut() = [None, None];
        self.render();
    }

    fn render(&self) {
        let uids = self.uids.borrow();
        set_uuid_value(&self.video, uids[0].as_deref());
        set_uuid_value(&self.audio, uids[1].as_deref());

        // The audio message reports a canonical UUID, the DSC one a 32-char
        // hex string, so compare them without dashes or case.
        let tone = match (&uids[0], &uids[1]) {
            (Some(video), Some(audio)) if normalise_uuid(video) == normalise_uuid(audio) => {
                Tone::Ok
            }
            (Some(_), Some(_)) => Tone::Fail,
            _ => Tone::Wait,
        };
        let verdict = match tone {
            Tone::Ok => "Match",
            Tone::Fail => "Mismatch",
            Tone::Wait => "Waiting…",
        };
        self.header.set(&format!("Content UUID: {verdict}"));
        self.root
            .set_css_classes(&["result-card", &format!("card-{}", tone.class())]);
    }
}

/// One manifest block: an eyebrow label above its TITLE / SOURCE / SIGNED-BY rows.
/// The card around it belongs to the provenance section, which holds both streams.
struct ManifestGroup {
    root: gtk::Box,
    title: gtk::Label,
    source: gtk::Label,
    signer: gtk::Label,
}

impl ManifestGroup {
    fn new(eyebrow: &str) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 6);
        root.set_valign(gtk::Align::Start);

        let eyebrow = gtk::Label::builder()
            .label(eyebrow)
            .css_classes(["section-label"])
            .xalign(0.0)
            .build();

        let title = value_label();
        let source = value_label();
        let signer = value_label();

        let grid = gtk::Grid::builder()
            .row_spacing(4)
            .column_spacing(8)
            .build();
        add_detail(&grid, 0, "TITLE", &title);
        add_detail(&grid, 1, "SOURCE", &source);
        add_detail(&grid, 2, "SIGNED-BY", &signer);

        root.append(&eyebrow);
        root.append(&grid);

        Self {
            root,
            title,
            source,
            signer,
        }
    }

    fn set(&self, title: &str, source: &str, signer: &str) {
        set_if_changed(&self.title, title);
        set_if_changed(&self.source, source);
        set_if_changed(&self.signer, signer);
    }

    fn reset(&self) {
        for label in [&self.title, &self.source, &self.signer] {
            label.set_text("—");
            label.set_tooltip_text(None);
        }
    }
}

pub struct Authenticity {
    pub root: gtk::Box,
    audio: StreamCard,
    video: StreamCard,
    uid: UidCard,
    video_manifest: ManifestGroup,
    audio_manifest: ManifestGroup,
}

impl Authenticity {
    pub fn new() -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 8);
        root.add_css_class("panel");
        root.set_hexpand(true);
        root.set_vexpand(true);
        root.set_valign(gtk::Align::Fill);

        let heading = gtk::Label::builder()
            .label("AUTHENTICITY")
            .css_classes(["section-label"])
            .halign(gtk::Align::Start)
            .xalign(0.0)
            .build();

        let video = StreamCard::new("Video", "DSC", "Unauthentic");
        let audio = StreamCard::new("Audio", "MediaAuth", "Unauthentic");
        let uid = UidCard::new();

        let video_manifest = ManifestGroup::new("VIDEO");
        let audio_manifest = ManifestGroup::new("AUDIO");

        let provenance_card = gtk::Box::new(gtk::Orientation::Vertical, 10);
        provenance_card.set_css_classes(&["result-card"]);
        provenance_card.append(&video_manifest.root);
        provenance_card.append(&audio_manifest.root);

        let provenance = gtk::Box::new(gtk::Orientation::Vertical, 6);
        provenance.set_valign(gtk::Align::Start);
        provenance.append(&heading_label("PROVENANCE"));
        provenance.append(&provenance_card);

        // Eyebrow plus the three status cards stay one unit; only the gaps between
        // the units below absorb the pane's extra height.
        let top = gtk::Box::new(gtk::Orientation::Vertical, 8);
        top.set_valign(gtk::Align::Start);
        top.append(&heading);
        top.append(&video.root);
        top.append(&audio.root);
        top.append(&uid.root);

        root.append(&top);
        root.append(&spacer());
        root.append(&provenance);

        Self {
            root,
            audio,
            video,
            uid,
            video_manifest,
            audio_manifest,
        }
    }

    pub fn reset(&self) {
        self.video_manifest.reset();
        self.audio_manifest.reset();
        self.audio.reset();
        self.video.reset();
        self.uid.reset();
    }

    pub fn show_audio_result(
        &self,
        own_status: &str,
        c2pa_status: &str,
        certificate: &str,
        error: &str,
        note: &str,
    ) {
        self.audio
            .show_result(own_status, c2pa_status, certificate, error, note);
    }

    pub fn show_video_result(
        &self,
        own_status: &str,
        c2pa_status: &str,
        certificate: &str,
        error: &str,
    ) {
        self.video
            .show_result(own_status, c2pa_status, certificate, error, "");
    }

    pub fn show_audio_manifest(&self, title: &str, source: &str, signer: &str) {
        self.audio_manifest
            .set(&or_dash(title), &or_dash(source), &or_dash(signer));
    }

    pub fn show_video_manifest(&self, title: &str, source: &str, signer: &str) {
        self.video_manifest
            .set(&or_dash(title), &or_dash(source), &or_dash(signer));
    }

    pub fn show_audio_uid(&self, uid: &str) {
        self.uid.set(false, uid);
    }

    pub fn show_video_uid(&self, uid: &str) {
        self.uid.set(true, uid);
    }
}

/// Absorbs spare vertical space so the pane's units flex apart instead of
/// pooling the extra height below the last card.
fn normalise_uuid(value: &str) -> String {
    value
        .chars()
        .filter(|c| *c != '-')
        .flat_map(char::to_lowercase)
        .collect()
}

fn or_dash(value: &str) -> String {
    if value.trim().is_empty() {
        "—".to_string()
    } else {
        value.to_string()
    }
}

fn heading_label(text: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .css_classes(["section-label"])
        .halign(gtk::Align::Start)
        .xalign(0.0)
        .build()
}

fn spacer() -> gtk::Box {
    let spacer = gtk::Box::new(gtk::Orientation::Vertical, 0);
    spacer.set_vexpand(true);
    spacer.set_hexpand(false);
    spacer
}

fn solid_pill(text: &str, tone: Tone) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .css_classes(["solid-pill", &format!("solid-{}", tone.class())])
        .halign(gtk::Align::Start)
        .build()
}

fn set_pill(label: &gtk::Label, prefix: &str, tone: Tone, fail_word: &str) {
    let word = match tone {
        Tone::Ok => "Verified",
        Tone::Fail => fail_word,
        Tone::Wait => "Waiting…",
    };
    set_if_changed(label, &format!("{prefix} {word}"));
    label.set_css_classes(&["solid-pill", &format!("solid-{}", tone.class())]);
}

fn title_label(text: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .css_classes(["status-title"])
        .halign(gtk::Align::Start)
        .hexpand(true)
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .build()
}

fn value_label() -> gtk::Label {
    gtk::Label::builder()
        .label("—")
        .css_classes(["detail-val"])
        .halign(gtk::Align::Start)
        .hexpand(true)
        .xalign(0.0)
        .max_width_chars(24)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .build()
}

fn uuid_value() -> gtk::Label {
    gtk::Label::builder()
        .label("—")
        .css_classes(["uuid-val"])
        .halign(gtk::Align::Start)
        .hexpand(true)
        .xalign(0.0)
        .max_width_chars(26)
        .ellipsize(gtk::pango::EllipsizeMode::Middle)
        .build()
}

fn set_uuid_value(label: &gtk::Label, uid: Option<&str>) {
    match uid {
        Some(uid) => {
            set_if_changed(label, uid);
        }
        None => {
            set_if_changed(label, "—");
            label.set_tooltip_text(None);
        }
    }
}

fn add_detail(grid: &gtk::Grid, row: i32, key: &str, value: &gtk::Label) {
    let key = gtk::Label::builder()
        .label(key)
        .css_classes(["detail-key"])
        .halign(gtk::Align::Start)
        .valign(gtk::Align::Start)
        .build();
    grid.attach(&key, 0, row, 1, 1);
    grid.attach(value, 1, row, 1, 1);
}

fn set_if_changed(label: &gtk::Label, text: &str) {
    if label.text() != text {
        label.set_text(text);
        label.set_tooltip_text(Some(text));
    }
}

fn or_wait(status: &str) -> &str {
    if status.is_empty() {
        "waiting"
    } else {
        status
    }
}

use gtk::prelude::*;

/// Embedded wordmark, scaled to `height` px with its aspect preserved.
/// Embedded rather than loaded from disk: the working directory differs between
/// developer mode (`/devel`) and the baked binary (`/root/usac-demo`).
fn brand_logo(bytes: &'static [u8], height: i32) -> gtk::Picture {
    let texture = gdk::Texture::from_bytes(&glib::Bytes::from_static(bytes))
        .expect("embedded brand logo is a valid texture");
    let width = (texture.width() as f64 * height as f64 / texture.height() as f64).round() as i32;
    let picture = gtk::Picture::for_paintable(&texture);
    picture.set_content_fit(gtk::ContentFit::Contain);
    picture.set_size_request(width, height);
    picture
}

pub fn build_header(settings: &gtk::MenuButton) -> gtk::CenterBox {
    let header = gtk::CenterBox::new();
    header.add_css_class("header");

    let left = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    let fraunhofer = brand_logo(
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/logo-hhi-128.png"
        )),
        28,
    );
    let sep = gtk::Box::new(gtk::Orientation::Vertical, 0);
    sep.add_css_class("brand-sep");
    sep.set_size_request(1, 22);
    let fluendo = brand_logo(
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/logo-fluendo-128.png"
        )),
        34,
    );
    left.append(&fraunhofer);
    left.append(&sep);
    left.append(&fluendo);

    let title = gtk::Label::builder()
        .label("MEDIA AUTHENTICITY DEMO")
        .css_classes(["header-title"])
        .build();

    let right = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let dot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    dot.add_css_class("live-dot");
    dot.set_size_request(8, 8);
    let label = gtk::Label::builder()
        .label("PLAYER")
        .css_classes(["live-label"])
        .build();
    right.append(&dot);
    right.append(&label);
    right.append(settings);

    header.set_start_widget(Some(&left));
    header.set_center_widget(Some(&title));
    header.set_end_widget(Some(&right));
    header
}

use std::sync::LazyLock;

pub static USAC: LazyLock<gst::DebugCategory> = LazyLock::new(|| {
    gst::DebugCategory::new("usac", gst::DebugColorFlags::empty(), Some("USAC demo"))
});

pub static AUTH: LazyLock<gst::DebugCategory> = LazyLock::new(|| {
    gst::DebugCategory::new(
        "usac-auth",
        gst::DebugColorFlags::empty(),
        Some("USAC verification results"),
    )
});

pub static CONTROL: LazyLock<gst::DebugCategory> = LazyLock::new(|| {
    gst::DebugCategory::new(
        "usac-control",
        gst::DebugColorFlags::empty(),
        Some("Control FIFO"),
    )
});

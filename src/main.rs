mod cert;
mod control;
mod files;
mod gst;
mod persistence;
mod ui;

use anyhow::Result;
use clap::Parser;
use gtk::prelude::*;
use std::path::PathBuf;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};

pub static USAC: LazyLock<::gst::DebugCategory> = LazyLock::new(|| {
    ::gst::DebugCategory::new("usac", ::gst::DebugColorFlags::empty(), Some("USAC demo"))
});

pub static AUTH: LazyLock<::gst::DebugCategory> = LazyLock::new(|| {
    ::gst::DebugCategory::new(
        "usac-auth",
        ::gst::DebugColorFlags::empty(),
        Some("USAC verification results"),
    )
});

pub static CONTROL: LazyLock<::gst::DebugCategory> = LazyLock::new(|| {
    ::gst::DebugCategory::new(
        "usac-control",
        ::gst::DebugColorFlags::empty(),
        Some("Control FIFO"),
    )
});

/// Set by SIGINT/SIGTERM; the GTK tick closes the window so the normal
/// close path runs (including FIFO cleanup).
pub static SHUTDOWN: AtomicBool = AtomicBool::new(false);

extern "C" fn on_shutdown_signal(_: libc::c_int) {
    SHUTDOWN.store(true, Ordering::SeqCst);
}

#[derive(Parser, Debug)]
#[command(
    name = "usac-auth-demo",
    version,
    about = "USAC media authenticity demo"
)]
pub struct Args {
    /// Recorded media file to open at startup
    #[arg(long, env = "USAC_FILE")]
    pub file: Option<PathBuf>,

    /// V4L2 camera device for the live debug mode
    #[arg(long, env = "USAC_VIDEO_DEVICE", conflicts_with = "file")]
    pub device: Option<String>,

    /// PulseAudio source for the live debug mode
    #[arg(long, env = "USAC_AUDIO_DEVICE", default_value = "default")]
    pub audio_device: String,

    /// Instance name used for the control FIFO (default: <hostname>-<pid>)
    #[arg(long, env = "USAC_INSTANCE")]
    pub instance: Option<String>,

    /// Control FIFO path (default: /run/usac/<instance>.fifo)
    #[arg(long, env = "USAC_CONTROL_FIFO")]
    pub control: Option<PathBuf>,

    /// Directory the file picker opens in
    #[arg(long, env = "USAC_MEDIA_DIR")]
    pub media_dir: Option<PathBuf>,

    /// Start with audio tampering armed
    #[arg(long, env = "USAC_TAMPER")]
    pub tamper: bool,

    /// Minimum timeline viewport width in seconds (grows with the window)
    #[arg(long, env = "USAC_TIMELINE_WINDOW")]
    pub timeline_window: Option<f64>,

    /// Player state file (default: <control dir>/player.state)
    #[arg(long, env = "USAC_STATE_FILE")]
    pub state_file: Option<PathBuf>,

    /// Certificate directory holding ca.crt, provider.crt, provider.key
    #[arg(long, env = "USAC_CERTS_DIR", default_value = "/tmp/usac-certs-any")]
    pub certs_dir: PathBuf,

    /// Generate/validate the certificates, print their paths and exit
    #[arg(long)]
    pub prepare_certs: bool,
}

impl Args {
    pub fn media_dir(&self) -> PathBuf {
        self.media_dir
            .clone()
            .unwrap_or_else(|| PathBuf::from("./media"))
    }
}

fn main() -> Result<()> {
    // Parse first: --prepare-certs must exit before GTK/GStreamer init.
    let args = Args::parse();
    let certs = cert::prepare(&args.certs_dir)?;

    if args.prepare_certs {
        println!("{}", certs.ca_cert.display());
        println!("{}", certs.cert.display());
        println!("{}", certs.private_key.display());
        return Ok(());
    }

    unsafe {
        for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGQUIT, libc::SIGHUP] {
            libc::signal(
                signal,
                on_shutdown_signal as *const () as libc::sighandler_t,
            );
        }
    }

    ::gst::init()?;
    ::gst::info!(
        AUTH,
        "certificates in {} (ca.crt, provider.crt, provider.key)",
        certs.dir.display()
    );

    let control = control::start(&args)?;
    let state = persistence::PlayerState::load(&args, &control)?;

    let app = gtk::Application::builder()
        .application_id("com.fluendo.UsacAuthDemo")
        .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
        .build();

    app.connect_startup(|_| ui::styles::load_styles());

    let control = std::cell::RefCell::new(Some(control));
    let state = std::cell::RefCell::new(Some(state));
    app.connect_activate(move |app| {
        if let (Some(control), Some(state)) =
            (control.borrow_mut().take(), state.borrow_mut().take())
        {
            ui::app::run(app, &args, control, state);
        }
    });

    // GTK would otherwise try to parse our clap options and reject them.
    app.run_with_args(&[] as &[&str]);
    Ok(())
}

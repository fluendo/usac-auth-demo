mod args;
mod categories;
mod cert;
mod control;
mod gst;
mod persistence;
mod ui;

use anyhow::Result;
use clap::Parser;
use gtk::prelude::*;

fn main() -> Result<()> {
    // Parse first: --prepare-certs must exit before GTK/GStreamer init.
    let args = args::Args::parse();
    let certs = cert::prepare(&args.certs_dir)?;

    if args.prepare_certs {
        println!("{}", certs.ca_cert.display());
        println!("{}", certs.cert.display());
        println!("{}", certs.private_key.display());
        return Ok(());
    }

    ::gst::init()?;
    ::gst::info!(
        categories::AUTH,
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

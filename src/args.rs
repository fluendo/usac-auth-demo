use clap::Parser;
use std::path::PathBuf;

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

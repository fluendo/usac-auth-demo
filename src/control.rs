//! The app's non-GUI control surface.
//!
//! Every playback and visual action the window offers must also be reachable
//! without a mouse, so agents, scripts and the recorder can drive a running
//! player. Each instance exposes its own FIFO (`<control dir>/<instance>.fifo`,
//! see `default_path`); a reader thread here turns each line into a [`Command`]
//! and hands it over the channel that `ui::app` drains on the GTK main thread,
//! where the command becomes the same state change the corresponding widget
//! performs.
//!
//! Range checks live next to the parser so a bad `cap 2.0` is rejected here and
//! never reaches the UI. Replies go out through the normal log, not the pipe.

use anyhow::{Context, Result};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

use crate::persistence::{
    LEVEL_BAR_GAP_RANGE, LEVEL_BAR_MS_RANGE, LEVEL_CAP_RANGE, LEVEL_GAIN_RANGE,
};
use crate::{Args, CONTROL};

/// The graph option a `restore` command names.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Setting {
    Gain,
    Bar,
    Gap,
    Cap,
    Autoplay,
}

impl Setting {
    pub fn name(self) -> &'static str {
        match self {
            Self::Gain => "gain",
            Self::Bar => "bar",
            Self::Gap => "gap",
            Self::Cap => "cap",
            Self::Autoplay => "autoplay",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    Tamper(bool),
    ToggleTamper,
    Play,
    Pause,
    Seek(f64),
    Mute(bool),
    ToggleMute,
    Volume(f64),
    Gain(f64),
    Bar(f64),
    Gap(f64),
    Cap(f64),
    Autoplay(bool),
    Restore(Option<Setting>),
    Save,
    Open(PathBuf),
    Status,
    Unknown(String),
}

impl Command {
    pub fn parse(line: &str) -> Self {
        let mut words = line.split_whitespace();
        let Some(head) = words.next() else {
            return Self::Unknown(String::new());
        };
        match head.to_ascii_lowercase().as_str() {
            "tamper" => match words.next().map(str::to_ascii_lowercase).as_deref() {
                Some("on") => Self::Tamper(true),
                Some("off") => Self::Tamper(false),
                Some("toggle") | None => Self::ToggleTamper,
                Some(_) => Self::Unknown(line.to_string()),
            },
            "mute" => match words.next().map(str::to_ascii_lowercase).as_deref() {
                Some("on") => Self::Mute(true),
                Some("off") => Self::Mute(false),
                Some("toggle") | None => Self::ToggleMute,
                Some(_) => Self::Unknown(line.to_string()),
            },
            "volume" => match words.next().and_then(|s| s.parse::<f64>().ok()) {
                Some(value) if value.is_finite() && (0.0..=1.0).contains(&value) => {
                    Self::Volume(value)
                }
                _ => Self::Unknown(line.to_string()),
            },
            "play" => Self::Play,
            "pause" => Self::Pause,
            "seek" => match words.next().and_then(|s| s.parse::<f64>().ok()) {
                Some(secs) if secs.is_finite() && secs >= 0.0 => Self::Seek(secs),
                _ => Self::Unknown(line.to_string()),
            },
            "open" => {
                let rest = line.trim()[head.len()..].trim();
                if rest.is_empty() {
                    Self::Unknown(line.to_string())
                } else {
                    Self::Open(PathBuf::from(rest))
                }
            }
            "status" => Self::Status,
            "gain" => ranged(&mut words, LEVEL_GAIN_RANGE)
                .map_or_else(|| Self::Unknown(line.to_string()), Self::Gain),
            "bar" => ranged(&mut words, LEVEL_BAR_MS_RANGE)
                .map_or_else(|| Self::Unknown(line.to_string()), Self::Bar),
            "gap" => ranged(&mut words, LEVEL_BAR_GAP_RANGE)
                .map_or_else(|| Self::Unknown(line.to_string()), Self::Gap),
            "cap" => ranged(&mut words, LEVEL_CAP_RANGE)
                .map_or_else(|| Self::Unknown(line.to_string()), Self::Cap),
            "autoplay" => match words.next().map(str::to_ascii_lowercase).as_deref() {
                Some("on") => Self::Autoplay(true),
                Some("off") => Self::Autoplay(false),
                _ => Self::Unknown(line.to_string()),
            },
            "restore" => match words.next().map(str::to_ascii_lowercase).as_deref() {
                Some("gain") => Self::Restore(Some(Setting::Gain)),
                Some("bar") => Self::Restore(Some(Setting::Bar)),
                Some("gap") => Self::Restore(Some(Setting::Gap)),
                Some("cap") => Self::Restore(Some(Setting::Cap)),
                Some("autoplay") => Self::Restore(Some(Setting::Autoplay)),
                Some("all") => Self::Restore(None),
                _ => Self::Unknown(line.to_string()),
            },
            "save" => Self::Save,
            _ => Self::Unknown(line.to_string()),
        }
    }

    pub fn label(&self) -> String {
        match self {
            Self::Tamper(on) => format!("tamper {}", if *on { "on" } else { "off" }),
            Self::ToggleTamper => "tamper toggle".to_string(),
            Self::Play => "play".to_string(),
            Self::Pause => "pause".to_string(),
            Self::Seek(secs) => format!("seek {secs}"),
            Self::Mute(on) => format!("mute {}", if *on { "on" } else { "off" }),
            Self::ToggleMute => "mute toggle".to_string(),
            Self::Volume(value) => format!("volume {value}"),
            Self::Gain(value) => format!("gain {value}"),
            Self::Bar(value) => format!("bar {value}"),
            Self::Gap(value) => format!("gap {value}"),
            Self::Cap(value) => format!("cap {value}"),
            Self::Autoplay(on) => format!("autoplay {}", if *on { "on" } else { "off" }),
            Self::Restore(Some(setting)) => format!("restore {}", setting.name()),
            Self::Restore(None) => "restore all".to_string(),
            Self::Save => "save".to_string(),
            Self::Open(path) => format!("open {}", path.display()),
            Self::Status => "status".to_string(),
            Self::Unknown(raw) => format!("unknown `{raw}`"),
        }
    }
}

/// Parses the next word as a finite number inside `range`.
fn ranged(words: &mut std::str::SplitWhitespace, range: (f64, f64)) -> Option<f64> {
    let value = words.next()?.parse::<f64>().ok()?;
    (value.is_finite() && (range.0..=range.1).contains(&value)).then_some(value)
}

pub struct Control {
    pub instance: String,
    pub path: PathBuf,
    pub state_dir: PathBuf,
    pub rx: Receiver<Command>,
}

impl Control {
    /// Remove this instance's FIFO. The reader thread exits with the process.
    pub fn remove_fifo(&self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        self.remove_fifo();
    }
}

pub fn start(args: &Args) -> Result<Control> {
    let instance = args
        .instance
        .clone()
        .unwrap_or_else(|| format!("{}-{}", gst::glib::host_name(), std::process::id()));
    let custom = args.control.is_some();
    let path = args
        .control
        .clone()
        .unwrap_or_else(|| default_path(&instance));
    let state_dir = if custom {
        path.parent().unwrap_or_else(|| Path::new("."))
    } else {
        path.parent()
            .and_then(Path::parent)
            .unwrap_or_else(|| Path::new("."))
    }
    .to_path_buf();

    create_fifo(&path)?;
    gst::info!(
        CONTROL,
        "listening on {} (instance {})",
        path.display(),
        instance
    );

    let (tx, rx) = mpsc::channel();
    let reader_path = path.clone();
    thread::Builder::new()
        .name("usac-control".into())
        .spawn(move || read_loop(&reader_path, tx))
        .context("spawning control reader")?;

    Ok(Control {
        instance,
        path,
        state_dir,
        rx,
    })
}

fn default_path(instance: &str) -> PathBuf {
    if let Some(dir) = std::env::var_os("USAC_CONTROL_DIR") {
        return PathBuf::from(dir).join(format!("{instance}.fifo"));
    }

    // Prefer the container runtime dir; fall back to the repo mount on the host.
    let run_dir = Path::new("/run/usac/control");
    if run_dir.is_dir() || std::fs::create_dir_all(run_dir).is_ok() {
        run_dir.join(format!("{instance}.fifo"))
    } else {
        PathBuf::from(".run/control").join(format!("{instance}.fifo"))
    }
}

fn create_fifo(path: &Path) -> Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating control dir {}", parent.display()))?;
    }

    let c_path = std::ffi::CString::new(path.as_os_str().as_encoded_bytes())
        .with_context(|| format!("control path {}", path.display()))?;

    // SAFETY: c_path is a valid NUL-terminated path for the lifetime of the call.
    let rc = unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) };
    if rc != 0 {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() != Some(libc::EEXIST) {
            return Err(err).with_context(|| format!("creating fifo {}", path.display()));
        }
    }

    // mkfifo applies the umask. The fifo lives on a bind mount created by the
    // container, so leave it world-writable or the host user cannot use it.
    unsafe { libc::chmod(c_path.as_ptr(), 0o666) };
    Ok(())
}

fn read_loop(path: &Path, tx: Sender<Command>) {
    loop {
        let file = match std::fs::File::open(path) {
            Ok(file) => file,
            Err(err) => {
                gst::warning!(CONTROL, "opening {}: {err}", path.display());
                thread::sleep(Duration::from_millis(500));
                continue;
            }
        };

        // Blocks until a writer opens the FIFO, then reads until it closes.
        for line in BufReader::new(file).lines() {
            match line {
                Ok(line) if !line.trim().is_empty() => {
                    let command = Command::parse(line.trim());
                    if tx.send(command).is_err() {
                        return;
                    }
                }
                Ok(_) => (),
                Err(err) => {
                    gst::warning!(CONTROL, "reading {}: {err}", path.display());
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Command, Setting};

    #[test]
    fn drop_removes_only_the_instance_fifo() {
        let dir = std::env::temp_dir().join(format!("usac-control-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("instance.fifo");
        super::create_fifo(&path).unwrap();
        let (_tx, rx) = std::sync::mpsc::channel();
        let control = super::Control {
            instance: "test".into(),
            path: path.clone(),
            state_dir: dir.clone(),
            rx,
        };
        drop(control);
        assert!(!path.exists());
        assert!(dir.is_dir());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_commands() {
        assert_eq!(Command::parse("tamper on"), Command::Tamper(true));
        assert_eq!(Command::parse("TAMPER OFF"), Command::Tamper(false));
        assert_eq!(Command::parse("tamper"), Command::ToggleTamper);
        assert_eq!(Command::parse("play"), Command::Play);
        assert_eq!(Command::parse("pause"), Command::Pause);
        assert_eq!(Command::parse("seek 12.5"), Command::Seek(12.5));
        assert_eq!(Command::parse("mute on"), Command::Mute(true));
        assert_eq!(Command::parse("mute off"), Command::Mute(false));
        assert_eq!(Command::parse("mute"), Command::ToggleMute);
        assert_eq!(Command::parse("volume 0.25"), Command::Volume(0.25));
        assert_eq!(
            Command::parse("open /devel/media/a b.mp4"),
            Command::Open("/devel/media/a b.mp4".into())
        );
        assert_eq!(Command::parse("status"), Command::Status);
        assert!(matches!(Command::parse("seek -1"), Command::Unknown(_)));
        assert!(matches!(Command::parse("bogus"), Command::Unknown(_)));
    }

    #[test]
    fn parses_graph_commands() {
        assert_eq!(Command::parse("gain 12.5"), Command::Gain(12.5));
        assert_eq!(Command::parse("bar 80"), Command::Bar(80.0));
        assert_eq!(Command::parse("gap 0"), Command::Gap(0.0));
        assert_eq!(Command::parse("cap 0.75"), Command::Cap(0.75));
        assert_eq!(Command::parse("cap 0"), Command::Cap(0.0));
        assert_eq!(Command::parse("cap 1"), Command::Cap(1.0));
        assert_eq!(Command::parse("autoplay off"), Command::Autoplay(false));
        assert_eq!(Command::parse("AUTOPLAY ON"), Command::Autoplay(true));
        assert_eq!(Command::parse("save"), Command::Save);
    }

    #[test]
    fn rejects_out_of_range_graph_commands() {
        for line in [
            "gain 0.4",
            "gain 51",
            "gain inf",
            "bar 0.5",
            "bar 201",
            "gap -1",
            "gap 61",
            "cap -0.1",
            "cap 1.5",
            "gain",
            "bar abc",
            "autoplay maybe",
            "autoplay",
        ] {
            assert!(
                matches!(Command::parse(line), Command::Unknown(_)),
                "{line} should be rejected"
            );
        }
    }

    #[test]
    fn parses_restore_commands() {
        assert_eq!(
            Command::parse("restore gain"),
            Command::Restore(Some(Setting::Gain))
        );
        assert_eq!(
            Command::parse("restore bar"),
            Command::Restore(Some(Setting::Bar))
        );
        assert_eq!(
            Command::parse("restore gap"),
            Command::Restore(Some(Setting::Gap))
        );
        assert_eq!(
            Command::parse("restore cap"),
            Command::Restore(Some(Setting::Cap))
        );
        assert_eq!(
            Command::parse("restore autoplay"),
            Command::Restore(Some(Setting::Autoplay))
        );
        assert_eq!(Command::parse("restore all"), Command::Restore(None));
        assert!(matches!(
            Command::parse("restore volume"),
            Command::Unknown(_)
        ));
        assert!(matches!(Command::parse("restore"), Command::Unknown(_)));
    }

    #[test]
    fn labels_new_commands() {
        assert_eq!(Command::Gain(12.5).label(), "gain 12.5");
        assert_eq!(Command::Bar(80.0).label(), "bar 80");
        assert_eq!(Command::Gap(20.0).label(), "gap 20");
        assert_eq!(Command::Cap(0.6).label(), "cap 0.6");
        assert_eq!(Command::Autoplay(false).label(), "autoplay off");
        assert_eq!(Command::Restore(Some(Setting::Cap)).label(), "restore cap");
        assert_eq!(Command::Restore(None).label(), "restore all");
        assert_eq!(Command::Save.label(), "save");
    }
}

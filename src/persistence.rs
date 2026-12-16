//! Session persistence: a new run starts where the previous one stopped
//! instead of back at the defaults.
//!
//! `player.state` holds two kinds of values:
//!
//! - session state, written as it changes: `volume` and `muted` — the things a
//!   user expects to still be there after closing the window;
//! - visual tuning, written only on request (`Save` in the gear menu, or `save`
//!   over the control FIFO): the `level_*` options, so a tweak can be previewed
//!   and thrown away without touching the file.

use anyhow::{Context, Result};
use std::path::PathBuf;

use crate::Args;
use crate::control::Control;

/// Defaults when `player.state` is missing or partial, and what the gear
/// menu's restore buttons put back.
const DEFAULT_VOLUME: f64 = 0.8;
const DEFAULT_TIMELINE_WINDOW: f64 = 10.0;
pub const DEFAULT_LEVEL_BAR_MS: f64 = 50.0;
pub const DEFAULT_LEVEL_GAIN: f64 = 10.0;
pub const DEFAULT_LEVEL_BAR_GAP: f64 = 20.0;
pub const DEFAULT_LEVEL_CAP: f64 = 0.6;
pub const DEFAULT_AUTOPLAY: bool = true;

/// Bounds shared by the GUI sliders and the control FIFO. `load` keeps
/// clamping to the historical (looser) bounds below.
pub const LEVEL_GAIN_RANGE: (f64, f64) = (0.5, 50.0);
pub const LEVEL_BAR_MS_RANGE: (f64, f64) = (1.0, 200.0);
pub const LEVEL_BAR_GAP_RANGE: (f64, f64) = (0.0, 60.0);
pub const LEVEL_CAP_RANGE: (f64, f64) = (0.0, 1.0);

/// The GUI-graph options, kept apart from the rest so they are only written
/// when the user saves them explicitly.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GraphValues {
    pub gain: f64,
    pub bar_ms: f64,
    pub bar_gap: f64,
    pub cap: f64,
    pub autoplay: bool,
}

impl Default for GraphValues {
    fn default() -> Self {
        Self {
            gain: DEFAULT_LEVEL_GAIN,
            bar_ms: DEFAULT_LEVEL_BAR_MS,
            bar_gap: DEFAULT_LEVEL_BAR_GAP,
            cap: DEFAULT_LEVEL_CAP,
            autoplay: DEFAULT_AUTOPLAY,
        }
    }
}

pub struct PlayerState {
    pub path: PathBuf,
    pub muted: bool,
    pub volume: f64,
    pub timeline_window: f64,
    pub level_bar_ms: f64,
    pub level_gain: f64,
    pub level_bar_gap: f64,
    pub level_cap: f64,
    pub autoplay: bool,
    pub last_file: Option<PathBuf>,
}

impl Default for PlayerState {
    fn default() -> Self {
        Self {
            path: PathBuf::new(),
            muted: false,
            volume: DEFAULT_VOLUME,
            timeline_window: DEFAULT_TIMELINE_WINDOW,
            level_bar_ms: DEFAULT_LEVEL_BAR_MS,
            level_gain: DEFAULT_LEVEL_GAIN,
            level_bar_gap: DEFAULT_LEVEL_BAR_GAP,
            level_cap: DEFAULT_LEVEL_CAP,
            autoplay: DEFAULT_AUTOPLAY,
            last_file: None,
        }
    }
}

impl PlayerState {
    pub fn load(args: &Args, control: &Control) -> Result<Self> {
        let path = args.state_file.clone().unwrap_or_else(|| {
            let name = args.instance.as_deref().unwrap_or("player");
            control.state_dir.join(format!("{name}.state"))
        });

        let mut state = Self {
            path,
            ..Self::default()
        };

        if let Ok(text) = std::fs::read_to_string(&state.path) {
            for line in text.lines() {
                let line = line.trim();
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                let Some((key, value)) = line.split_once('=') else {
                    continue;
                };
                match key.trim() {
                    "muted" => state.muted = value.trim().parse().unwrap_or(state.muted),
                    "volume" => state.volume = value.trim().parse().unwrap_or(state.volume),
                    "timeline_window" => {
                        state.timeline_window =
                            value.trim().parse().unwrap_or(state.timeline_window);
                    }
                    "level_bar_ms" => {
                        state.level_bar_ms = value.trim().parse().unwrap_or(state.level_bar_ms);
                    }
                    "level_gain" => {
                        state.level_gain = value.trim().parse().unwrap_or(state.level_gain);
                    }
                    "level_bar_gap" => {
                        state.level_bar_gap = value.trim().parse().unwrap_or(state.level_bar_gap);
                    }
                    "level_cap" => {
                        state.level_cap = value.trim().parse().unwrap_or(state.level_cap);
                    }
                    "autoplay" => {
                        state.autoplay = value.trim().parse().unwrap_or(state.autoplay);
                    }
                    "file" => {
                        let path = value.trim();
                        if !path.is_empty() {
                            state.last_file = Some(PathBuf::from(path));
                        }
                    }
                    _ => (),
                }
            }
        }

        state.volume = state.volume.clamp(0.0, 1.0);
        state.timeline_window = state.timeline_window.max(0.5);
        state.level_bar_ms = state.level_bar_ms.max(1.0);
        state.level_gain = state
            .level_gain
            .clamp(LEVEL_GAIN_RANGE.0, LEVEL_GAIN_RANGE.1);
        state.level_bar_gap = state
            .level_bar_gap
            .clamp(LEVEL_BAR_GAP_RANGE.0, LEVEL_BAR_GAP_RANGE.1);
        state.level_cap = state.level_cap.clamp(LEVEL_CAP_RANGE.0, LEVEL_CAP_RANGE.1);

        if let Some(value) = args.timeline_window {
            state.timeline_window = value.max(0.5);
        }

        state.save().context("writing player state")?;
        gst::info!(
            crate::CONTROL,
            "state {} volume={} gain={} bar={}",
            state.path.display(),
            state.volume,
            state.level_gain,
            state.level_bar_ms
        );
        Ok(state)
    }

    pub fn graph(&self) -> GraphValues {
        GraphValues {
            gain: self.level_gain,
            bar_ms: self.level_bar_ms,
            bar_gap: self.level_bar_gap,
            cap: self.level_cap,
            autoplay: self.autoplay,
        }
    }

    pub fn set_graph(&mut self, graph: GraphValues) {
        self.level_gain = graph.gain;
        self.level_bar_ms = graph.bar_ms;
        self.level_bar_gap = graph.bar_gap;
        self.level_cap = graph.cap;
        self.autoplay = graph.autoplay;
    }

    /// Writes the stored values as they are.
    pub fn save(&self) -> Result<()> {
        self.write(self.graph())
    }

    /// Writes `graph` over the stored graph values, leaving the rest of the
    /// state alone. Used by the settings popover's Save button.
    pub fn save_graph(&self, graph: GraphValues) -> Result<()> {
        self.write(graph)
    }

    fn write(&self, graph: GraphValues) -> Result<()> {
        if let Some(parent) = self.path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }

        let file = self
            .last_file
            .as_ref()
            .map(|path| format!("file={}\n", path.display()))
            .unwrap_or_default();
        let text = format!(
            "# USAC player state\n\
             {file}\
             muted={}\n\
             volume={}\n\
             timeline_window={}\n\
             level_bar_ms={}\n\
             level_gain={}\n\
             level_bar_gap={}\n\
             level_cap={}\n\
             autoplay={}\n",
            self.muted,
            self.volume,
            self.timeline_window,
            graph.bar_ms,
            graph.gain,
            graph.bar_gap,
            graph.cap,
            graph.autoplay
        );
        std::fs::write(&self.path, text)?;
        // The container writes this file as root on a bind mount; keep it
        // editable from the host.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&self.path, std::fs::Permissions::from_mode(0o666));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{GraphValues, PlayerState};
    use std::path::PathBuf;

    fn temp_state(name: &str) -> PlayerState {
        let path = std::env::temp_dir().join(format!(
            "usac-state-test-{}-{name}.state",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        PlayerState {
            path,
            ..PlayerState::default()
        }
    }

    #[test]
    fn unsaved_graph_values_are_not_written() {
        let state = temp_state("unsaved");
        state.save().unwrap();
        let text = std::fs::read_to_string(&state.path).unwrap();
        assert!(text.contains("level_gain=10"), "{text}");
        assert!(!text.contains("level_gain=45"), "{text}");
    }

    #[test]
    fn explicit_save_writes_graph_values() {
        let state = temp_state("explicit");
        let graph = GraphValues {
            gain: 25.0,
            bar_ms: 90.0,
            bar_gap: 5.0,
            cap: 0.9,
            autoplay: false,
        };
        state.save_graph(graph).unwrap();
        let text = std::fs::read_to_string(&state.path).unwrap();
        for expected in [
            "level_gain=25",
            "level_bar_ms=90",
            "level_bar_gap=5",
            "level_cap=0.9",
            "autoplay=false",
        ] {
            assert!(text.contains(expected), "{expected} missing from {text}");
        }
    }

    #[test]
    fn last_file_is_written() {
        let mut state = temp_state("last-file");
        state.last_file = Some(PathBuf::from("/usac/media/example.mp4"));
        state.save().unwrap();
        let text = std::fs::read_to_string(&state.path).unwrap();
        assert!(text.contains("file=/usac/media/example.mp4"), "{text}");
    }

    #[test]
    fn volume_save_keeps_unsaved_graph_out_of_the_file() {
        let mut state = temp_state("volume");
        // The widgets hold 45 while the stored (loaded) graph stays at the default.
        let unsaved = GraphValues {
            gain: 45.0,
            ..state.graph()
        };
        state.volume = 0.3;
        state.save().unwrap();
        let text = std::fs::read_to_string(&state.path).unwrap();
        assert!(text.contains("volume=0.3"), "{text}");
        assert!(text.contains("level_gain=10"), "{text}");
        assert!(
            !text.contains(&format!("level_gain={}", unsaved.gain)),
            "{text}"
        );
    }
}

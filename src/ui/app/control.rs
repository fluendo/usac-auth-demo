use gtk::prelude::*;

use super::PlayerUi;
use crate::CONTROL;
use crate::control::Command;
use crate::ui::panes::timeline::fmt_time;

impl PlayerUi {
    pub(super) fn drain_control(&self) {
        use std::sync::mpsc::TryRecvError;

        loop {
            match self.control.rx.try_recv() {
                Ok(Command::Unknown(raw)) => {
                    gst::warning!(CONTROL, "{}: unknown command `{raw}`", self.instance);
                }
                Ok(command) => {
                    gst::info!(CONTROL, "{}: {}", self.instance, command.label());
                    self.apply_command(command);
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => break,
            }
        }
    }

    pub(super) fn apply_command(&self, command: Command) {
        match command {
            Command::Tamper(on) => self.apply_tamper(on),
            Command::ToggleTamper => self.apply_tamper(!self.tamper.active()),
            Command::Play => self.set_playing(true),
            Command::Pause => self.set_playing(false),
            Command::Seek(secs) => self.pending_seek.set(Some(secs)),
            Command::Mute(on) => self.set_muted(on),
            Command::ToggleMute => self.set_muted(!self.muted.get()),
            Command::Volume(value) => self.set_volume(value),
            Command::Gain(value) => self.timeline.gain_scale().set_value(value),
            Command::Bar(value) => self.timeline.bar_scale().set_value(value),
            Command::Gap(value) => self.timeline.bar_gap_scale().set_value(value),
            Command::Cap(value) => self.timeline.level_cap_scale().set_value(value),
            Command::Autoplay(on) => self.timeline.autoplay_check().set_active(on),
            Command::Restore(setting) => self.restore_graph(setting),
            Command::Save => self.save_graph(),
            Command::Open(path) => self.open_path(path),
            Command::Status => self.log_status(),
            Command::Unknown(_) => (),
        }
    }

    pub(super) fn log_status(&self) {
        let (verified, total) = self.timeline.counts();
        let file = self
            .current_path
            .borrow()
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| "none".to_string());
        let playing = self
            .pipeline
            .borrow()
            .as_ref()
            .map(|pipeline| pipeline.is_playing())
            .unwrap_or(false);
        let video_fps = self
            .pipeline
            .borrow()
            .as_ref()
            .map(|pipeline| pipeline.video_fps())
            .unwrap_or(0.0);

        let graph = self.graph_values();
        let dirty = graph != self.saved_graph.get();
        let (head_ms, frontier_ms, green_end_ms) = self.timeline.render_ms();

        gst::info!(
            CONTROL,
            "{}: status control={} file={} position={} position_ms={} head_ms={} frontier_ms={} green_end_ms={} seq_ms={} stride_ms={} auth_offset_ms={} last_pts_ms={} clock_lead_ms={} level_age_ms={} playing={} tamper={} volume={:.2} muted={} gain={} bar={} gap={} cap={} autoplay={} dirty={} verified={}/{} fps={:.0} vfps={:.1}",
            self.instance,
            self.control.path.display(),
            file,
            fmt_time(self.playhead.position_ns()),
            self.playhead.position_ns() / 1_000_000,
            head_ms,
            frontier_ms,
            green_end_ms,
            self.timeline.seq_ns() / 1_000_000,
            self.timeline.stride_ns() / 1_000_000,
            self.timeline.auth_offset_ns() / 1_000_000,
            self.playhead.last_pts_ns() / 1_000_000,
            self.playhead.clock_lead_ns() / 1_000_000,
            self.playhead.last_level_age_ms(),
            playing,
            self.tamper.active(),
            self.player.volume.value(),
            self.muted.get(),
            graph.gain,
            graph.bar_ms,
            graph.bar_gap,
            graph.cap,
            graph.autoplay,
            dirty,
            verified,
            total,
            self.fps.get(),
            video_fps
        );
    }
}

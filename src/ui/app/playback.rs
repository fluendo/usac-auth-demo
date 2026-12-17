use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::prelude::*;

use super::{PlayerUi, SEEK_THROTTLE};
use crate::files::human_size;
use crate::gst::pipeline::Pipeline;
use crate::ui::panes::timeline::fmt_time;
use crate::{CONTROL, USAC};

impl PlayerUi {
    pub(super) fn animate(&self) {
        // A lost EOS (rapid seek landing on the end of the file) leaves the
        // pipeline parked at the end with no events. If audio levels stop
        // while playing, restart the file the same way EOS does.
        let playing = self
            .pipeline
            .borrow()
            .as_ref()
            .map(|pipeline| pipeline.is_playing())
            .unwrap_or(false);
        if playing
            && self
                .pipeline
                .borrow()
                .as_ref()
                .is_some_and(|pipeline| !pipeline.is_seeking())
            && self.playhead.levels_seen()
            && self.playhead.level_stalled(Duration::from_millis(3000))
        {
            self.playhead.touch_level();
            let path = self.current_path.borrow().clone();
            if let Some(path) = path {
                gst::warning!(USAC, "playback stalled, reopening {}", path.display());
                self.reset_timeline();
                self.open_file(path, true);
                return;
            }
        }
        self.frames.set(self.frames.get() + 1);
        let elapsed = self.fps_since.get().elapsed();
        if elapsed >= Duration::from_secs(1) {
            self.fps
                .set(self.frames.get() as f64 / elapsed.as_secs_f64());
            self.frames.set(0);
            self.fps_since.set(Instant::now());
        }
        let Some(position) = self.animated_position_ns() else {
            return;
        };
        if position.abs_diff(self.playhead.position_ns()) < 1_000_000 {
            // Keep display-only easing (auth head, glows) alive while paused.
            self.timeline.set_position(position);
            return;
        }
        self.update_position(position);
    }

    pub(in crate::ui) fn animated_position_ns(&self) -> Option<u64> {
        let pipeline = self.pipeline.borrow();
        let pipeline = pipeline.as_ref()?;
        self.playhead.animated_position_ns(pipeline)
    }

    pub(super) fn apply_tamper(&self, on: bool) {
        if self.tamper.active() == on {
            self.timeline.tamper().set_state(on);
            return;
        }

        // Tamper from the media position the user sees now; the probe decides
        // per access unit by PTS, so buffered-ahead audio is handled correctly.
        let position = self
            .animated_position_ns()
            .unwrap_or_else(|| self.playhead.position_ns());
        self.tamper.arm_at(on, position);

        self.timeline.tamper().set_state(on);
        self.timeline.add_tamper_event(position);

        gst::info!(
            CONTROL,
            "{}: tamper {}",
            self.instance,
            if on { "on" } else { "off" }
        );
    }

    pub(in crate::ui) fn set_playing(&self, playing: bool) {
        let position = self
            .animated_position_ns()
            .unwrap_or_else(|| self.playhead.position_ns());
        self.playhead.set_position(position);

        self.updating_play.set(true);
        self.player.set_playing(playing);
        self.updating_play.set(false);

        if let Some(pipeline) = self.pipeline.borrow().as_ref() {
            let result = if playing {
                pipeline.play()
            } else {
                pipeline.pause()
            };
            if let Err(err) = result {
                gst::warning!(USAC, "state change failed: {err}");
            }
        }
    }

    pub(super) fn flush_pending_seek(&self) {
        let Some(secs) = self.pending_seek.take() else {
            return;
        };
        if self.last_seek.get().elapsed() < SEEK_THROTTLE {
            self.pending_seek.set(Some(secs));
            return;
        }
        self.seek(secs);
    }

    pub(super) fn seek(&self, secs: f64) {
        self.last_seek.set(Instant::now());
        self.playhead.touch_level();
        if let Some(pipeline) = self.pipeline.borrow().as_ref()
            && let Err(err) = pipeline.seek(secs)
        {
            gst::warning!(USAC, "seek failed: {err}");
            return;
        }

        // The timeline is reset on the first level after the seek: key-unit
        // seeking lands on a keyframe, not on the requested time.
        let ns = gst::ClockTime::from_seconds_f64(secs.max(0.0)).nseconds();
        self.timeline.seek_started();
        self.playhead.seek(ns);
        self.last_ui_text
            .set(Instant::now() - Duration::from_secs(1));
        self.player.current.set_text(&fmt_time(ns));
        gst::info!(USAC, "seek to {:.2}s", secs);
    }

    pub(super) fn open_path(&self, path: PathBuf) {
        self.open_file(path, false);
    }

    /// `keep_seq`: reopening the same file (loop, stall recovery) keeps the
    /// sequence length learned in the previous pass, so the auth head is known
    /// from the first frame.
    pub(in crate::ui) fn open_file(&self, path: PathBuf, keep_seq: bool) {
        self.close_pipeline();
        if !keep_seq {
            self.timeline.forget_seq();
        }
        self.reset_timeline();
        self.source.clear_message();
        self.source.loaded.set_text("Loading…");
        self.source.loaded.set_css_classes(&["loaded"]);
        *self.current_path.borrow_mut() = Some(path.clone());

        match Pipeline::new_file(&path, self.tamper.clone(), &self.certs_dir) {
            Ok(pipeline) => {
                self.attach_pipeline(pipeline, &path);
                self.source.set_loaded(&path);
                self.state.borrow_mut().last_file = Some(path.clone());
                self.state_dirty.set(true);
                gst::info!(USAC, "opened {}", path.display());
            }
            Err(err) => {
                gst::error!(USAC, "opening {}: {err}", path.display());
                self.source.set_error(&err.to_string());
                *self.current_path.borrow_mut() = None;
            }
        }
    }

    pub(super) fn open_device(&self, device: String) {
        self.close_pipeline();
        self.reset_timeline();
        self.source.clear_message();
        self.current_path.borrow_mut().take();

        match Pipeline::new_live(&device, &self.audio_device) {
            Ok(pipeline) => {
                self.attach_pipeline(pipeline, PathBuf::from(&device).as_path());
                self.source.entry.set_text(&format!("{device} (live)"));
                self.source.loaded.set_text("LIVE");
                self.source.loaded.set_css_classes(&["loaded"]);
                self.source.meta.set_text(&format!(
                    "Live camera {device} · microphone {}",
                    self.audio_device
                ));
                self.player.seek.set_sensitive(false);
                gst::info!(USAC, "opened live device {device}");
            }
            Err(err) => {
                gst::error!(USAC, "opening {device}: {err}");
                self.source.set_error(&err.to_string());
            }
        }
    }

    pub(super) fn attach_pipeline(&self, pipeline: Pipeline, path: &std::path::Path) {
        if let Some(paintable) = pipeline.paintable() {
            self.player.set_video(&paintable);
        }
        pipeline.set_volume(self.player.volume.value());
        pipeline.set_mute(self.muted.get());
        *self.pipeline.borrow_mut() = Some(pipeline);
        let autoplay = self.state.borrow().autoplay;
        self.set_playing(autoplay);
        self.meta_dirty.set(true);
        self.source.set_loaded(path);
    }

    pub(in crate::ui) fn close_pipeline(&self) {
        let pipeline = self.pipeline.borrow_mut().take();
        if let Some(pipeline) = pipeline {
            pipeline.stop();
        }
        self.set_playing(false);
    }

    pub(in crate::ui) fn reset_timeline(&self) {
        self.playhead.reset();
        self.pending_seek.set(None);
        self.timeline.reset(0);
        self.authenticity.reset();
        self.player.seek.set_sensitive(true);
        self.player.current.set_text("00:00");
        self.player.duration.set_text("00:00");
        self.player.video_chip.set_text("H.265");
        self.player.audio_chip.set_text("USAC");
        self.updating_seek.set(true);
        self.player.seek.set_value(0.0);
        self.updating_seek.set(false);
    }

    pub(in crate::ui) fn set_duration(&self, duration_ns: u64) {
        if !self.playhead.set_duration(duration_ns) {
            return;
        }
        self.player.duration.set_text(&fmt_time(duration_ns));
        self.meta_dirty.set(true);
    }

    pub(super) fn update_position(&self, position_ns: u64) {
        let previous = self.playhead.advance_position(position_ns);
        self.timeline.set_position(position_ns);

        // Text and slider do not need frame rate; heads still do.
        let jump = position_ns.abs_diff(previous) > 500_000_000;
        if !jump && self.last_ui_text.get().elapsed() < Duration::from_millis(100) {
            return;
        }
        self.last_ui_text.set(Instant::now());

        self.player.current.set_text(&fmt_time(position_ns));
        let duration = self.playhead.duration_ns();
        if duration > 0 {
            self.updating_seek.set(true);
            self.player
                .seek
                .set_value((position_ns as f64 / duration as f64).clamp(0.0, 1.0));
            self.updating_seek.set(false);
        }
    }

    pub(super) fn refresh_meta(&self) {
        let path = self.current_path.borrow().clone();
        let Some(path) = path else {
            return;
        };
        let mut parts = vec![
            path.file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_else(|| path.display().to_string()),
        ];

        if let Ok(meta) = std::fs::metadata(&path) {
            parts.push(human_size(meta.len()));
        }

        let duration = self.playhead.duration_ns();
        if duration > 0 {
            parts.push(fmt_time(duration));
        }

        if let Some(pipeline) = self.pipeline.borrow().as_ref() {
            if let Some((width, height)) = pipeline.video_size() {
                parts.push(format!("{width}x{height}"));
                self.player.video_chip.set_text(&format!("H.265 {height}p"));
            }
            if let Some(rate) = pipeline.audio_rate() {
                parts.push(format!("{} kHz", rate / 1000));
                self.player
                    .audio_chip
                    .set_text(&format!("USAC · {} kHz", rate / 1000));
            }
        }

        self.source.meta.set_text(&parts.join(" · "));
    }

    pub(super) fn choose_file(self: &Rc<Self>) {
        let _ = std::fs::create_dir_all(&self.media_dir);

        let dialog = gtk::FileDialog::new();
        dialog.set_title("Select a video file");

        let filter = gtk::FileFilter::new();
        filter.set_name(Some("Video files"));
        for suffix in ["mp4", "m4v", "mkv", "webm", "mov", "avi"] {
            filter.add_suffix(suffix);
        }
        let filters = gtk::gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&filter);
        dialog.set_filters(Some(&filters));
        dialog.set_default_filter(Some(&filter));
        dialog.set_initial_folder(Some(&gtk::gio::File::for_path(&self.media_dir)));

        let ui = self.clone();
        dialog.open(
            Some(&self.window),
            None::<&gtk::gio::Cancellable>,
            move |result| {
                if let Ok(file) = result
                    && let Some(path) = file.path()
                {
                    ui.open_path(path);
                }
            },
        );
    }
}

//! GStreamer bus structures and player events -> UI state.
//!
//! Everything here receives raw `gst::Structure`s from the player; widget
//! construction and drawing live in the sibling modules.

use std::time::{Duration, Instant};

use super::PlayerUi;
use crate::categories::{AUTH, USAC};
use crate::gst::player::PlayerEvent;
use crate::ui::timeline::fmt_time;

impl PlayerUi {
    pub(super) fn handle_event(&self, event: PlayerEvent) {
        match event {
            PlayerEvent::AudioUuid(st) => {
                self.provenance.update_audio_uuid(&st);
            }
            PlayerEvent::Audio(st) => self.update_audio(&st),
            PlayerEvent::Video(st) => self.update_video(&st),
            PlayerEvent::Level(st) => self.update_level(&st),
            PlayerEvent::Prerolled {
                has_video,
                duration,
            } => {
                let file_open = self.current_path.borrow().is_some();
                if !has_video && file_open {
                    self.close_player();
                    self.source
                        .set_error("This file has no video stream. Pick a video file.");
                    *self.current_path.borrow_mut() = None;
                    return;
                }
                if let Some(duration) = duration {
                    self.set_duration(duration.nseconds());
                }
                self.meta_dirty.set(true);
            }
            PlayerEvent::Eos => {
                let live = self
                    .player
                    .borrow()
                    .as_ref()
                    .map(|player| player.is_live())
                    .unwrap_or(false);
                if live {
                    gst::info!(USAC, "end of stream");
                    self.set_playing(false);
                    return;
                }

                // Loop by reopening: a fresh pipeline restarts the verifiers
                // and the video sink, which a seek does not. autoplay, volume,
                // mute and tamper are reapplied by attach_player.
                let path = self.current_path.borrow().clone();
                match path {
                    Some(path) => {
                        gst::info!(USAC, "end of stream, reopening {}", path.display());
                        self.reset_timeline();
                        self.open_file(path, true);
                    }
                    None => {
                        gst::info!(USAC, "end of stream");
                        self.set_playing(false);
                    }
                }
            }
            PlayerEvent::Error(err) => {
                gst::error!(USAC, "playback error: {err}");
                self.close_player();
                *self.current_path.borrow_mut() = None;
                self.timeline.forget_seq();
                self.transport.current.set_text("00:00");
                let message = if err.contains("not-negotiated") || err.contains("only USAC (42)") {
                    "Unsupported media: this demo only plays H.265 video with USAC audio"
                        .to_string()
                } else {
                    err
                };
                self.source.set_error(&message);
            }
        }
    }

    fn update_audio(&self, st: &gst::Structure) {
        let (Ok(start_ns), Ok(end_ns)) = (st.get::<u64>("start-pts"), st.get::<u64>("end-pts"))
        else {
            return;
        };
        if end_ns <= start_ns {
            return;
        }
        self.meta_dirty.set(true);

        // A verdict can be posted after the pass that produced it was replaced
        // (loop restart, seek). Drop anything that does not belong to the
        // current pass instead of adding stale spans.
        let now = self
            .animated_position_ns()
            .unwrap_or_else(|| self.last_position_ns.get());
        if end_ns.abs_diff(now) > 2_000_000_000 {
            gst::debug!(
                USAC,
                "dropping stale segment end_ms={} playhead_ms={}",
                end_ns / 1_000_000,
                now / 1_000_000
            );
            return;
        }

        let status = st.get::<String>("mediaauth-status").unwrap_or_default();
        let verified = status == "valid";
        let tampered = !verified && !status.is_empty();
        self.timeline
            .add_segment(start_ns, end_ns, verified, tampered);
        let (verified_count, total) = self.timeline.counts();
        let note = match self.timeline.last_tampered_range() {
            Some((start, end)) if tampered => format!(
                "{} - {} · {verified_count} of {total} verified",
                fmt_time(start),
                fmt_time(end)
            ),
            _ => format!("{verified_count} of {total} segments verified"),
        };
        let start_ms = start_ns / 1_000_000;
        let end_ms = end_ns / 1_000_000;
        let playhead_ms = self.last_position_ns.get() / 1_000_000;
        gst::info!(
            AUTH,
            "segment stream=audio start_ms={start_ms} end_ms={end_ms} playhead_ms={playhead_ms} latency_ms={} seq_ms={} mediaauth={} c2pa={}",
            playhead_ms as i64 - end_ms as i64,
            self.timeline.seq_ns() / 1_000_000,
            status,
            st.get::<String>("c2pa-status").unwrap_or_default()
        );
        self.provenance.update_audio(st, &note);
    }

    fn update_video(&self, st: &gst::Structure) {
        self.meta_dirty.set(true);
        gst::info!(
            AUTH,
            "segment stream=video dsc={} c2pa={} cert={} error={}",
            st.get::<String>("dsc-status").unwrap_or_default(),
            st.get::<String>("c2pa-status").unwrap_or_default(),
            st.get::<String>("certificate-status").unwrap_or_default(),
            st.get::<String>("error").unwrap_or_default()
        );
        self.provenance.update_video(st);
    }

    fn update_level(&self, st: &gst::Structure) {
        let Ok(rms) = st.get::<gst::glib::ValueArray>("rms") else {
            return;
        };
        let Some(db) = rms.get(0).and_then(|value| value.get::<f64>().ok()) else {
            return;
        };
        let pts_ns = st.get::<u64>("timestamp").unwrap_or(0);

        // Drop level messages queued before a seek/restart.
        if let Some((target, at)) = self.awaiting_level.get() {
            if at.elapsed() >= Duration::from_secs(2) {
                self.awaiting_level.set(None);
            } else if pts_ns.abs_diff(target) > 500_000_000 {
                return;
            } else {
                self.awaiting_level.set(None);
                self.anchor(pts_ns);
            }
        }

        let amp = if db <= -60.0 {
            0.0
        } else {
            10f64.powf(db / 20.0)
        };
        // The first buffer of a pass starts the clock at its own pts:
        // the decoder delivers the first sequence as a burst ahead of
        // what is audible, so anchoring on the wall clock from here
        // keeps the playhead on the audible position.
        if !self.levels_seen.get() {
            self.anchor(pts_ns);
        }
        self.levels_seen.set(true);
        self.last_level_at.set(Instant::now());
        self.timeline.push_level(pts_ns, amp);

        // Audio PTS is the clock: the wall clock carries the head
        // between buffers. If audio runs ahead, follow it; if it falls
        // behind, hold the head (never step backwards) until it
        // catches up.
        let current = self
            .animated_position_ns()
            .unwrap_or_else(|| self.last_position_ns.get());
        let drift = pts_ns as i64 - current as i64;
        // A forward correction only counts once the anchor has aged:
        // a fresh burst of pre-decoded buffers is not audible yet.
        if drift > 250_000_000 && self.anchor_at.get().elapsed() > Duration::from_secs(1) {
            self.anchor(pts_ns);
        } else if drift < -250_000_000 {
            // Audio fell behind (its startup burst is buffered ahead
            // of what is audible). Never move the playhead backwards:
            // hold it still until the audio catches up.
            let excess = Duration::from_nanos((current - pts_ns) as u64);
            self.anchor_pts_ns.set(current);
            self.anchor_at.set(Instant::now() + excess);
        }
    }
}

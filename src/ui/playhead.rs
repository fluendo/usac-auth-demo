use std::cell::Cell;
use std::time::{Duration, Instant};

use crate::gst::pipeline::Pipeline;

/// Playback clock: audio PTS anchors the media position, the wall clock
/// smooths between level messages, and the anchor holds steady across seeks.
pub struct Playhead {
    duration_ns: Cell<u64>,
    position_ns: Cell<u64>,
    levels_seen: Cell<bool>,
    anchor_pts_ns: Cell<u64>,
    anchor_at: Cell<Instant>,
    awaiting_level: Cell<Option<(u64, Instant)>>,
    last_pts_ns: Cell<Option<u64>>,
    last_level_at: Cell<Instant>,
}

impl Playhead {
    pub fn new() -> Self {
        Self {
            duration_ns: Cell::new(0),
            position_ns: Cell::new(0),
            levels_seen: Cell::new(false),
            anchor_pts_ns: Cell::new(0),
            anchor_at: Cell::new(Instant::now()),
            awaiting_level: Cell::new(None),
            last_pts_ns: Cell::new(None),
            last_level_at: Cell::new(Instant::now() - Duration::from_secs(1)),
        }
    }

    pub fn duration_ns(&self) -> u64 {
        self.duration_ns.get()
    }

    pub fn set_duration(&self, duration_ns: u64) -> bool {
        duration_ns != 0 && self.duration_ns.replace(duration_ns) != duration_ns
    }

    pub fn position_ns(&self) -> u64 {
        self.position_ns.get()
    }

    pub fn advance_position(&self, position_ns: u64) -> u64 {
        self.position_ns.replace(position_ns)
    }

    pub fn set_position(&self, position_ns: u64) {
        self.anchor(position_ns);
    }

    pub fn last_pts_ns(&self) -> u64 {
        self.last_pts_ns.get().unwrap_or(0)
    }

    pub fn clock_lead_ns(&self) -> i64 {
        self.position_ns.get() as i64 - self.last_pts_ns() as i64
    }

    pub fn last_level_age_ms(&self) -> u64 {
        self.last_level_at.get().elapsed().as_millis() as u64
    }

    pub fn levels_seen(&self) -> bool {
        self.levels_seen.get()
    }

    pub fn level_stalled(&self, timeout: Duration) -> bool {
        self.last_level_at.get().elapsed() > timeout
    }

    pub fn touch_level(&self) {
        self.last_level_at.set(Instant::now());
    }

    pub fn reset(&self) {
        self.duration_ns.set(0);
        self.anchor(0);
        self.awaiting_level.set(Some((0, Instant::now())));
        self.last_pts_ns.set(None);
        self.levels_seen.set(false);
    }

    pub fn seek(&self, position_ns: u64) {
        self.anchor(position_ns);
        self.awaiting_level.set(Some((position_ns, Instant::now())));
        self.last_pts_ns.set(None);
    }

    pub fn anchor(&self, position_ns: u64) {
        self.anchor_pts_ns.set(position_ns);
        self.anchor_at.set(Instant::now());
        self.position_ns.set(position_ns);
    }

    /// Audio PTS is the clock. Interpolate at most 100 ms past the last
    /// message: enough to smooth buffer steps, not enough to run away when
    /// messages are delayed, so the head never snaps backwards.
    pub fn animated_position_ns(&self, pipeline: &Pipeline) -> Option<u64> {
        if !pipeline.is_playing() {
            return Some(self.position_ns.get());
        }

        // Query only for files without audio.
        if !self.levels_seen.get() {
            return pipeline
                .position()
                .map(|position| position.nseconds())
                .or(Some(self.position_ns.get()));
        }

        Some(self.clock_position())
    }

    fn clock_position(&self) -> u64 {
        // Interpolate at most 100 ms past the newest level message. A stalled
        // sink must not keep the displayed head running into unplayed media.
        let elapsed = self.anchor_at.get().elapsed().as_nanos() as u64;
        let since_level = self.last_level_at.get().elapsed().as_nanos() as u64;
        let allowed = elapsed.saturating_sub(since_level.saturating_sub(100_000_000));
        let mut position = self.anchor_pts_ns.get().saturating_add(allowed);
        if let Some(last_pts) = self.last_pts_ns.get() {
            position = position.min(last_pts.saturating_add(100_000_000));
        }
        let duration = self.duration_ns.get();
        if duration > 0 {
            position = position.min(duration);
        }
        position
    }

    /// Feed one audio `level` PTS into the clock. Returns false when the
    /// level belongs to a pass replaced by a seek/restart.
    pub fn on_level(&self, pts_ns: u64) -> bool {
        // Drop level messages queued before a seek/restart.
        if let Some((target, at)) = self.awaiting_level.get() {
            if at.elapsed() >= Duration::from_secs(2) {
                self.awaiting_level.set(None);
            } else if pts_ns.abs_diff(target) > 2_000_000_000 {
                return false;
            } else {
                self.awaiting_level.set(None);
                self.anchor(pts_ns);
            }
        }

        // The first buffer of a pass starts the clock at its own pts:
        // the decoder delivers the first sequence as a burst ahead of
        // what is audible, so anchoring on the wall clock from here
        // keeps the playhead on the audible position.
        if !self.levels_seen.get() {
            self.anchor(pts_ns);
        }
        self.levels_seen.set(true);

        // Audio PTS is the clock: the wall clock carries the head
        // between buffers. If audio runs ahead, follow it; if it falls
        // behind, hold the head (never step backwards) until it
        // catches up.
        let current = self.clock_position();
        self.last_level_at.set(Instant::now());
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
        self.last_pts_ns.set(Some(pts_ns));
        true
    }
}

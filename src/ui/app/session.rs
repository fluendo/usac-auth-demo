use std::time::Instant;

use gtk::prelude::*;

use super::PlayerUi;
use crate::control::Setting;
use crate::persistence::{
    DEFAULT_AUTOPLAY, DEFAULT_LEVEL_BAR_GAP, DEFAULT_LEVEL_BAR_MS, DEFAULT_LEVEL_CAP,
    DEFAULT_LEVEL_GAIN, GraphValues,
};
use crate::{CONTROL, USAC};

impl PlayerUi {
    pub(super) fn apply_volume(&self, value: f64) {
        let value = value.clamp(0.0, 1.0);
        // Never feed the sink exact silence: some Pulse/PipeWire setups stall
        // the stream and jump on resume. -60 dB is inaudible but keeps samples.
        let applied = if value <= 0.0 { 0.001 } else { value };
        if let Some(pipeline) = self.pipeline.borrow().as_ref() {
            pipeline.set_volume(applied);
        }
        self.updating_volume.set(true);
        self.player.volume.set_value(value);
        self.updating_volume.set(false);
    }

    pub(super) fn set_volume(&self, value: f64) {
        let value = value.clamp(0.0, 1.0);
        self.volume_before_mute.set(value);
        self.apply_volume(value);

        let mut state = self.state.borrow_mut();
        state.volume = value;
        if self.muted.get() && value > 0.0 {
            self.muted.set(false);
            state.muted = false;
            if let Some(pipeline) = self.pipeline.borrow().as_ref() {
                pipeline.set_mute(false);
            }
            self.update_mute_button(false);
        }
        drop(state);
        self.state_dirty.set(true);
    }

    pub(super) fn set_muted(&self, muted: bool) {
        if muted {
            let current = self.player.volume.value();
            if current > 0.0 {
                self.volume_before_mute.set(current);
            }
        }
        if let Some(pipeline) = self.pipeline.borrow().as_ref() {
            pipeline.set_mute(muted);
        }
        if !muted {
            self.apply_volume(self.volume_before_mute.get());
        }

        // The bar mirrors the mute so it is visible while debugging.
        self.updating_volume.set(true);
        self.player.volume.set_value(if muted {
            0.0
        } else {
            self.volume_before_mute.get()
        });
        self.updating_volume.set(false);

        self.muted.set(muted);
        self.update_mute_button(muted);
        self.state.borrow_mut().muted = muted;
        self.save_state();
    }

    pub(super) fn save_state(&self) {
        self.state_dirty.set(false);
        self.last_state_save.set(Instant::now());
        if let Err(err) = self.state.borrow().save() {
            gst::warning!(USAC, "saving state: {err}");
        }
    }

    pub(super) fn graph_values(&self) -> GraphValues {
        GraphValues {
            gain: self.timeline.gain_scale().value(),
            bar_ms: self.timeline.bar_scale().value(),
            bar_gap: self.timeline.bar_gap_scale().value(),
            cap: self.timeline.level_cap_scale().value(),
            autoplay: self.timeline.autoplay_check().is_active(),
        }
    }

    /// The popover's Save button is only sensitive while the widgets differ
    /// from what is on disk.
    pub(super) fn refresh_graph_save(&self) {
        let dirty = self.graph_values() != self.saved_graph.get();
        self.timeline.settings_save_button().set_sensitive(dirty);
    }

    pub(super) fn save_graph(&self) {
        let graph = self.graph_values();
        if let Err(err) = self.state.borrow().save_graph(graph) {
            gst::warning!(USAC, "saving graph settings: {err}");
            return;
        }
        self.state.borrow_mut().set_graph(graph);
        self.saved_graph.set(graph);
        self.refresh_graph_save();
        gst::info!(
            CONTROL,
            "{}: saved graph gain={} bar={} gap={} cap={} autoplay={}",
            self.instance,
            graph.gain,
            graph.bar_ms,
            graph.bar_gap,
            graph.cap,
            graph.autoplay
        );
    }

    pub(super) fn restore_graph(&self, setting: Option<Setting>) {
        let wanted = |candidate: Setting| setting.is_none() || setting == Some(candidate);
        if wanted(Setting::Gain) {
            self.timeline.gain_scale().set_value(DEFAULT_LEVEL_GAIN);
        }
        if wanted(Setting::Bar) {
            self.timeline.bar_scale().set_value(DEFAULT_LEVEL_BAR_MS);
        }
        if wanted(Setting::Gap) {
            self.timeline
                .bar_gap_scale()
                .set_value(DEFAULT_LEVEL_BAR_GAP);
        }
        if wanted(Setting::Cap) {
            self.timeline.level_cap_scale().set_value(DEFAULT_LEVEL_CAP);
        }
        if wanted(Setting::Autoplay) {
            self.timeline.autoplay_check().set_active(DEFAULT_AUTOPLAY);
        }
    }

    pub(super) fn update_mute_button(&self, muted: bool) {
        self.player.mute.set_icon_name(if muted {
            "audio-volume-muted-symbolic"
        } else {
            "audio-volume-high-symbolic"
        });
        self.player
            .mute
            .set_tooltip_text(Some(if muted { "Unmute" } else { "Mute" }));
    }
}

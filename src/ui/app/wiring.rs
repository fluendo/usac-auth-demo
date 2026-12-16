use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;

use super::PlayerUi;
use crate::USAC;

impl PlayerUi {
    pub(super) fn wire(self: Rc<Self>) {
        self.source.browse.connect_clicked({
            let ui = self.clone();
            move |_| ui.choose_file()
        });

        self.source.load.connect_clicked({
            let ui = self.clone();
            move |_| {
                let path = ui.source.entry.text().trim().to_string();
                if path.is_empty() {
                    ui.source.set_error("Choose a media file first");
                } else {
                    ui.open_path(PathBuf::from(path));
                }
            }
        });

        self.source.entry.connect_activate({
            let ui = self.clone();
            move |_| {
                let path = ui.source.entry.text().trim().to_string();
                if !path.is_empty() {
                    ui.open_path(PathBuf::from(path));
                }
            }
        });

        self.player.play.connect_toggled({
            let ui = self.clone();
            move |button| {
                if ui.updating_play.get() {
                    return;
                }
                ui.set_playing(button.is_active());
            }
        });

        self.player.overlay_play.connect_clicked({
            let ui = self.clone();
            move |_| ui.set_playing(true)
        });

        self.player.reload.connect_clicked({
            let ui = self.clone();
            move |_| {
                let path = ui.current_path.borrow().clone();
                if let Some(path) = path {
                    ui.open_path(path);
                }
            }
        });

        self.player.seek.connect_value_changed({
            let ui = self.clone();
            move |scale| {
                if ui.updating_seek.get() || ui.playhead.duration_ns() == 0 {
                    return;
                }
                let secs = scale.value() * ui.playhead.duration_ns() as f64 / 1e9;
                ui.pending_seek.set(Some(secs));
            }
        });

        self.player.mute.connect_clicked({
            let ui = self.clone();
            move |_| ui.set_muted(!ui.muted.get())
        });

        self.timeline.gain_scale().connect_value_changed({
            let ui = self.clone();
            move |scale| {
                let gain = scale.value();
                ui.timeline.set_gain(gain);
                log_settled("gain", gain);
                ui.refresh_graph_save();
            }
        });

        self.timeline.bar_scale().connect_value_changed({
            let ui = self.clone();
            move |scale| {
                let ms = scale.value();
                ui.timeline
                    .set_bar_width(gst::ClockTime::from_seconds_f64(ms / 1000.0).nseconds());
                log_settled("bar width", ms);
                ui.refresh_graph_save();
            }
        });

        self.timeline.bar_gap_scale().connect_value_changed({
            let ui = self.clone();
            move |scale| {
                let gap = scale.value();
                ui.timeline.set_bar_gap(gap);
                log_settled("bar gap", gap);
                ui.refresh_graph_save();
            }
        });

        self.timeline.level_cap_scale().connect_value_changed({
            let ui = self.clone();
            move |scale| {
                let cap = scale.value();
                ui.timeline.set_cap(cap);
                log_settled("level cap", cap);
                ui.refresh_graph_save();
            }
        });

        self.timeline.autoplay_check().connect_toggled({
            let ui = self.clone();
            move |check| {
                gst::info!(USAC, "autoplay changed to {}", check.is_active());
                ui.refresh_graph_save();
            }
        });

        self.timeline.settings_save_button().connect_clicked({
            let ui = self.clone();
            move |_| ui.save_graph()
        });

        self.player.volume.connect_value_changed({
            let ui = self.clone();
            move |scale| {
                if ui.updating_volume.get() {
                    return;
                }
                ui.set_volume(scale.value());
            }
        });

        self.player.fullscreen.connect_clicked({
            let ui = self.clone();
            move |button| {
                if ui.window.is_fullscreen() {
                    ui.window.unfullscreen();
                    button.set_icon_name("view-fullscreen-symbolic");
                } else {
                    ui.window.fullscreen();
                    button.set_icon_name("view-restore-symbolic");
                }
            }
        });

        self.timeline.tamper().off_button().connect_clicked({
            let ui = self.clone();
            move |_| ui.apply_tamper(false)
        });
        self.timeline.tamper().on_button().connect_clicked({
            let ui = self.clone();
            move |_| ui.apply_tamper(true)
        });

        self.window.connect_close_request({
            let ui = self.clone();
            move |_| {
                ui.close_pipeline();
                if ui.state_dirty.get() {
                    ui.save_state();
                }
                ui.control.remove_fifo();
                glib::Propagation::Proceed
            }
        });
    }
}

/// One log line per settled slider change: the timeout only fires for the
/// newest generation, so dragging emits nothing until the value stops moving.
fn log_settled(key: &'static str, value: f64) {
    thread_local! {
        static GENERATIONS: RefCell<HashMap<&'static str, u64>> = RefCell::new(HashMap::new());
    }

    let generation = GENERATIONS.with(|gens| {
        let mut gens = gens.borrow_mut();
        let generation = gens.entry(key).or_insert(0);
        *generation += 1;
        *generation
    });

    glib::timeout_add_local_once(Duration::from_millis(400), move || {
        let settled = GENERATIONS.with(|gens| gens.borrow().get(key).copied() == Some(generation));
        if settled {
            let line = match key {
                "bar width" => format!("bar width changed to {value} ms"),
                "bar gap" => format!("bar gap changed to {value}%"),
                _ => format!("{key} changed to {value}"),
            };
            gst::info!(USAC, "{line}");
        }
    });
}

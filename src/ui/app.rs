use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::prelude::*;

use crate::args::Args;
use crate::categories::{CONTROL, USAC};
use crate::control::{Command, Control, Setting};
use crate::gst::fakeauth::TamperState;
use crate::gst::messages::Stream;
use crate::gst::player::{Player, PlayerEvent};
use crate::persistence::{
    DEFAULT_AUTOPLAY, DEFAULT_LEVEL_BAR_GAP, DEFAULT_LEVEL_BAR_MS, DEFAULT_LEVEL_CAP,
    DEFAULT_LEVEL_GAIN, GraphValues, PlayerState,
};
use crate::ui::provenance::Provenance;
use crate::ui::source::SourceCard;
use crate::ui::timeline::{Segment, Timeline, fmt_time};
use crate::ui::transport::Transport;

const SEEK_THROTTLE: Duration = Duration::from_millis(200);

pub struct PlayerUi {
    window: gtk::ApplicationWindow,
    player: RefCell<Option<Player>>,
    transport: Transport,
    source: SourceCard,
    provenance: Provenance,
    timeline: Timeline,
    tamper: TamperState,
    control: Control,
    instance: String,
    media_dir: PathBuf,
    audio_device: String,
    current_path: RefCell<Option<PathBuf>>,
    duration_ns: Cell<u64>,
    last_position_ns: Cell<u64>,
    levels_seen: Cell<bool>,
    anchor_pts_ns: Cell<u64>,
    anchor_at: Cell<Instant>,
    last_ui_text: Cell<Instant>,
    awaiting_level: Cell<Option<(u64, Instant)>>,
    pending_seek: Cell<Option<f64>>,
    last_seek: Cell<Instant>,
    updating_seek: Cell<bool>,
    updating_play: Cell<bool>,
    meta_dirty: Cell<bool>,
    muted: Cell<bool>,
    volume_before_mute: Cell<f64>,
    updating_volume: Cell<bool>,
    last_level_at: Cell<Instant>,
    /// Graph values as last loaded or explicitly saved; the popover's Save
    /// button is sensitive only while the widgets differ from these.
    saved_graph: Cell<GraphValues>,
    frames: Cell<u32>,
    fps_since: Cell<Instant>,
    fps: Cell<f64>,
    state: RefCell<PlayerState>,
    state_dirty: Cell<bool>,
    last_state_save: Cell<Instant>,
}

pub fn run(app: &gtk::Application, args: &Args, control: Control, state: PlayerState) {
    let window = gtk::ApplicationWindow::new(app);
    window.set_title(Some("USAC Media Authenticity - Player"));
    window.set_default_size(836, 920);

    let media_dir = args.media_dir();
    let transport = Transport::new();
    let source = SourceCard::new(&media_dir);
    let provenance = Provenance::new();
    let timeline = Timeline::new(
        gst::ClockTime::from_seconds_f64(state.timeline_window.max(0.5)).nseconds(),
        gst::ClockTime::from_seconds_f64(state.level_bar_ms.max(1.0) / 1000.0).nseconds(),
    );
    let initial_muted = state.muted;
    let initial_volume = state.volume;
    let initial_gain = state.level_gain;
    let initial_bar_ms = state.level_bar_ms;
    let initial_gap = state.level_bar_gap;
    let initial_cap = state.level_cap;
    let initial_autoplay = state.autoplay;
    timeline.gain_scale().set_value(initial_gain);
    timeline.bar_scale().set_value(initial_bar_ms);
    timeline.bar_gap_scale().set_value(initial_gap);
    timeline.level_cap_scale().set_value(initial_cap);
    timeline.autoplay_check().set_active(initial_autoplay);
    timeline.set_bar_gap(initial_gap);
    // Gain and cap are display transforms: apply them before the first frame.
    timeline.set_gain(initial_gain);
    timeline.set_cap(initial_cap);
    gst::debug!(USAC, "initial gain={} bar={}", initial_gain, initial_bar_ms);
    transport
        .volume
        .set_value(if initial_muted { 0.0 } else { initial_volume });

    let content = gtk::Box::new(gtk::Orientation::Vertical, 18);
    content.set_margin_start(16);
    content.set_margin_end(16);
    content.set_margin_top(14);
    content.set_margin_bottom(14);
    content.set_spacing(10);

    let main = gtk::Box::new(gtk::Orientation::Horizontal, 16);
    main.set_vexpand(true);
    transport.root.set_hexpand(true);
    main.append(&transport.root);
    main.append(&provenance.root);

    content.append(&source.root);
    content.append(&main);
    content.append(timeline.widget());

    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.append(&build_header(timeline.settings_button()));
    content.set_vexpand(true);
    root.append(&content);
    window.set_child(Some(&root));

    let saved_graph = state.graph();
    let instance = control.instance.clone();
    let ui = Rc::new(PlayerUi {
        window,
        player: RefCell::new(None),
        transport,
        source,
        provenance,
        timeline,
        tamper: TamperState::default(),
        control,
        instance,
        media_dir,
        audio_device: args.audio_device.clone(),
        current_path: RefCell::new(None),
        duration_ns: Cell::new(0),
        last_position_ns: Cell::new(0),
        levels_seen: Cell::new(false),
        anchor_pts_ns: Cell::new(0),
        anchor_at: Cell::new(Instant::now()),
        last_ui_text: Cell::new(Instant::now() - Duration::from_secs(1)),
        awaiting_level: Cell::new(None),
        pending_seek: Cell::new(None),
        last_seek: Cell::new(Instant::now() - SEEK_THROTTLE),
        updating_seek: Cell::new(false),
        updating_play: Cell::new(false),
        meta_dirty: Cell::new(false),
        muted: Cell::new(initial_muted),
        volume_before_mute: Cell::new(initial_volume),
        updating_volume: Cell::new(false),
        last_level_at: Cell::new(Instant::now() - Duration::from_secs(1)),
        saved_graph: Cell::new(saved_graph),
        frames: Cell::new(0),
        fps_since: Cell::new(Instant::now()),
        fps: Cell::new(0.0),
        state: RefCell::new(state),
        state_dirty: Cell::new(false),
        last_state_save: Cell::new(Instant::now()),
    });

    ui.clone().wire();
    ui.window.present();
    ui.timeline.gain_scale().set_value(initial_gain);
    ui.timeline.bar_scale().set_value(initial_bar_ms);
    ui.timeline.bar_gap_scale().set_value(initial_gap);
    ui.timeline.level_cap_scale().set_value(initial_cap);
    ui.timeline.autoplay_check().set_active(initial_autoplay);
    ui.update_mute_button(initial_muted);

    if args.tamper {
        ui.apply_tamper(true);
    }
    if let Some(file) = &args.file {
        ui.open_path(file.clone());
    } else if let Some(device) = &args.device {
        ui.open_device(device.clone());
    } else if let Some(file) = first_video(&ui.media_dir) {
        gst::info!(USAC, "opening default file {}", file.display());
        ui.open_path(file);
    }

    ui.start_tick();
}

impl PlayerUi {
    fn wire(self: Rc<Self>) {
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

        self.transport.play.connect_toggled({
            let ui = self.clone();
            move |button| {
                if ui.updating_play.get() {
                    return;
                }
                ui.set_playing(button.is_active());
            }
        });

        self.transport.overlay_play.connect_clicked({
            let ui = self.clone();
            move |_| ui.set_playing(true)
        });

        self.transport.reload.connect_clicked({
            let ui = self.clone();
            move |_| {
                let path = ui.current_path.borrow().clone();
                if let Some(path) = path {
                    ui.open_path(path);
                }
            }
        });

        self.transport.seek.connect_value_changed({
            let ui = self.clone();
            move |scale| {
                if ui.updating_seek.get() || ui.duration_ns.get() == 0 {
                    return;
                }
                let secs = scale.value() * ui.duration_ns.get() as f64 / 1e9;
                ui.pending_seek.set(Some(secs));
            }
        });

        self.transport.mute.connect_clicked({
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

        self.transport.volume.connect_value_changed({
            let ui = self.clone();
            move |scale| {
                if ui.updating_volume.get() {
                    return;
                }
                ui.set_volume(scale.value());
            }
        });

        self.transport.fullscreen.connect_clicked({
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
                ui.close_player();
                glib::Propagation::Proceed
            }
        });
    }

    fn start_tick(self: &Rc<Self>) {
        // Heads animate on the frame clock; bus/control work stays on a timer.
        let ui = self.clone();
        self.window.add_tick_callback(move |_, _| {
            ui.animate();
            glib::ControlFlow::Continue
        });

        let ui = self.clone();
        glib::timeout_add_local(Duration::from_millis(16), move || {
            ui.poll();
            glib::ControlFlow::Continue
        });
    }

    fn poll(&self) {
        self.drain_control();
        self.flush_pending_seek();

        let events = {
            let player = self.player.borrow();
            player
                .as_ref()
                .map(|player| player.pop_events())
                .unwrap_or_default()
        };
        for event in events {
            self.handle_event(event);
        }

        let state = {
            let player = self.player.borrow();
            player
                .as_ref()
                .map(|player| (player.duration(), player.is_live()))
        };
        if let Some((duration, live)) = state {
            if let Some(duration) = duration {
                self.set_duration(duration.nseconds());
            }
            if live {
                self.transport.current.set_text("LIVE");
                self.transport.duration.set_text("LIVE");
            }
        }

        if self.meta_dirty.replace(false) {
            self.refresh_meta();
        }

        if self.state_dirty.get()
            && self.last_state_save.get().elapsed() >= Duration::from_millis(500)
        {
            self.save_state();
        }
    }

    fn animate(&self) {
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
        if position.abs_diff(self.last_position_ns.get()) < 1_000_000 {
            return;
        }
        self.update_position(position);
    }

    /// Audio PTS is the clock. Interpolate at most 100 ms past the last
    /// message: enough to smooth buffer steps, not enough to run away when
    /// messages are delayed, so the head never snaps backwards.
    fn animated_position_ns(&self) -> Option<u64> {
        let player = self.player.borrow();
        let player = player.as_ref()?;

        if !player.is_playing() {
            return Some(self.last_position_ns.get());
        }

        // Query only for files without audio.
        if !self.levels_seen.get() {
            return player
                .position()
                .map(|position| position.nseconds())
                .or(Some(self.last_position_ns.get()));
        }

        let elapsed = self.anchor_at.get().elapsed().as_nanos() as u64;
        let mut position = self.anchor_pts_ns.get().saturating_add(elapsed);
        let duration = self.duration_ns.get();
        if duration > 0 {
            position = position.min(duration);
        }
        Some(position)
    }

    fn anchor(&self, position_ns: u64) {
        self.anchor_pts_ns.set(position_ns);
        self.anchor_at.set(Instant::now());
        self.last_position_ns.set(position_ns);
    }

    fn apply_volume(&self, value: f64) {
        let value = value.clamp(0.0, 1.0);
        // Never feed the sink exact silence: some Pulse/PipeWire setups stall
        // the stream and jump on resume. -60 dB is inaudible but keeps samples.
        let applied = if value <= 0.0 { 0.001 } else { value };
        if let Some(player) = self.player.borrow().as_ref() {
            player.set_volume(applied);
        }
        self.updating_volume.set(true);
        self.transport.volume.set_value(value);
        self.updating_volume.set(false);
    }

    fn set_volume(&self, value: f64) {
        let value = value.clamp(0.0, 1.0);
        self.volume_before_mute.set(value);
        self.apply_volume(value);

        let mut state = self.state.borrow_mut();
        state.volume = value;
        if self.muted.get() && value > 0.0 {
            self.muted.set(false);
            state.muted = false;
            if let Some(player) = self.player.borrow().as_ref() {
                player.set_mute(false);
            }
            self.update_mute_button(false);
        }
        drop(state);
        self.state_dirty.set(true);
    }

    fn set_muted(&self, muted: bool) {
        if muted {
            let current = self.transport.volume.value();
            if current > 0.0 {
                self.volume_before_mute.set(current);
            }
        }
        if let Some(player) = self.player.borrow().as_ref() {
            player.set_mute(muted);
        }
        if !muted {
            self.apply_volume(self.volume_before_mute.get());
        }

        // The bar mirrors the mute so it is visible while debugging.
        self.updating_volume.set(true);
        self.transport.volume.set_value(if muted {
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

    fn save_state(&self) {
        self.state_dirty.set(false);
        self.last_state_save.set(Instant::now());
        if let Err(err) = self.state.borrow().save() {
            gst::warning!(USAC, "saving state: {err}");
        }
    }

    fn graph_values(&self) -> GraphValues {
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
    fn refresh_graph_save(&self) {
        let dirty = self.graph_values() != self.saved_graph.get();
        self.timeline.settings_save_button().set_sensitive(dirty);
    }

    fn save_graph(&self) {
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

    fn restore_graph(&self, setting: Option<Setting>) {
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

    fn update_mute_button(&self, muted: bool) {
        self.transport.mute.set_icon_name(if muted {
            "audio-volume-muted-symbolic"
        } else {
            "audio-volume-high-symbolic"
        });
        self.transport
            .mute
            .set_tooltip_text(Some(if muted { "Unmute" } else { "Mute" }));
    }

    fn drain_control(&self) {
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

    fn apply_command(&self, command: Command) {
        match command {
            Command::Tamper(on) => self.apply_tamper(on),
            Command::ToggleTamper => self.apply_tamper(!self.tamper.active()),
            Command::Play => self.set_playing(true),
            Command::Pause => self.set_playing(false),
            Command::Seek(secs) => self.seek(secs),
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

    fn apply_tamper(&self, on: bool) {
        if self.tamper.active() == on {
            self.timeline.tamper().set_state(on);
            return;
        }

        if let Some(player) = self.player.borrow().as_ref() {
            player.set_tamper(on);
        } else {
            self.tamper.set(on);
        }

        self.timeline.tamper().set_state(on);
        self.timeline.add_tamper_event(self.last_position_ns.get());

        gst::info!(
            CONTROL,
            "{}: tamper {}",
            self.instance,
            if on { "on" } else { "off" }
        );
    }

    fn set_playing(&self, playing: bool) {
        let position = self
            .animated_position_ns()
            .unwrap_or_else(|| self.last_position_ns.get());
        self.anchor(position);

        self.updating_play.set(true);
        self.transport.set_playing(playing);
        self.updating_play.set(false);

        if let Some(player) = self.player.borrow().as_ref() {
            let result = if playing {
                player.play()
            } else {
                player.pause()
            };
            if let Err(err) = result {
                gst::warning!(USAC, "state change failed: {err}");
            }
        }
    }

    fn flush_pending_seek(&self) {
        let Some(secs) = self.pending_seek.take() else {
            return;
        };
        if self.last_seek.get().elapsed() < SEEK_THROTTLE {
            self.pending_seek.set(Some(secs));
            return;
        }
        self.seek(secs);
    }

    fn seek(&self, secs: f64) {
        self.last_seek.set(Instant::now());
        self.last_level_at
            .set(Instant::now() - Duration::from_secs(1));
        if let Some(player) = self.player.borrow().as_ref()
            && let Err(err) = player.seek(secs)
        {
            gst::warning!(USAC, "seek failed: {err}");
            return;
        }

        let ns = gst::ClockTime::from_seconds_f64(secs.max(0.0)).nseconds();
        self.timeline.reset(ns);
        self.provenance.reset();
        self.last_position_ns.set(ns);
        self.anchor(ns);
        self.awaiting_level.set(Some((ns, Instant::now())));
        self.last_ui_text
            .set(Instant::now() - Duration::from_secs(1));
        self.transport.current.set_text(&fmt_time(ns));
        gst::info!(USAC, "seek to {:.2}s", secs);
    }

    fn open_path(&self, path: PathBuf) {
        self.close_player();
        self.reset_timeline();
        self.source.clear_message();
        self.source.loaded.set_text("Loading…");
        self.source.loaded.set_css_classes(&["loaded"]);
        *self.current_path.borrow_mut() = Some(path.clone());

        match Player::new_file(&path, self.tamper.clone()) {
            Ok(player) => {
                self.attach_player(player, &path);
                self.source.set_loaded(&path);
                gst::info!(USAC, "opened {}", path.display());
            }
            Err(err) => {
                gst::error!(USAC, "opening {}: {err}", path.display());
                self.source.set_error(&err.to_string());
                *self.current_path.borrow_mut() = None;
            }
        }
    }

    fn open_device(&self, device: String) {
        self.close_player();
        self.reset_timeline();
        self.source.clear_message();
        self.current_path.borrow_mut().take();

        match Player::new_live(&device, &self.audio_device, self.tamper.clone()) {
            Ok(player) => {
                self.attach_player(player, PathBuf::from(&device).as_path());
                self.source.entry.set_text(&format!("{device} (live)"));
                self.source.loaded.set_text("LIVE");
                self.source.loaded.set_css_classes(&["loaded"]);
                self.source.meta.set_text(&format!(
                    "Live camera {device} · microphone {}",
                    self.audio_device
                ));
                self.transport.seek.set_sensitive(false);
                gst::info!(USAC, "opened live device {device}");
            }
            Err(err) => {
                gst::error!(USAC, "opening {device}: {err}");
                self.source.set_error(&err.to_string());
            }
        }
    }

    fn attach_player(&self, player: Player, path: &std::path::Path) {
        if let Some(paintable) = player.paintable() {
            self.transport.set_video(&paintable);
        }
        player.set_volume(self.transport.volume.value());
        player.set_mute(self.muted.get());
        *self.player.borrow_mut() = Some(player);
        let autoplay = self.state.borrow().autoplay;
        self.set_playing(autoplay);
        self.meta_dirty.set(true);
        self.source.set_loaded(path);
    }

    fn close_player(&self) {
        let player = self.player.borrow_mut().take();
        if let Some(player) = player {
            player.stop();
        }
        self.set_playing(false);
        self.transport.clear_video();
    }

    fn reset_timeline(&self) {
        self.duration_ns.set(0);
        self.last_position_ns.set(0);
        self.anchor(0);
        self.awaiting_level.set(Some((0, Instant::now())));
        self.levels_seen.set(false);
        self.pending_seek.set(None);
        self.timeline.reset(0);
        self.provenance.reset();
        self.transport.seek.set_sensitive(true);
        self.transport.current.set_text("00:00");
        self.transport.duration.set_text("00:00");
        self.transport.video_chip.set_text("H.265");
        self.transport.audio_chip.set_text("USAC");
        self.updating_seek.set(true);
        self.transport.seek.set_value(0.0);
        self.updating_seek.set(false);
    }

    fn set_duration(&self, duration_ns: u64) {
        if duration_ns == 0 || self.duration_ns.replace(duration_ns) == duration_ns {
            return;
        }
        self.transport.duration.set_text(&fmt_time(duration_ns));
        self.meta_dirty.set(true);
    }

    fn update_position(&self, position_ns: u64) {
        let previous = self.last_position_ns.replace(position_ns);
        self.timeline.set_position(position_ns);

        // Text and slider do not need frame rate; heads still do.
        let jump = position_ns.abs_diff(previous) > 500_000_000;
        if !jump && self.last_ui_text.get().elapsed() < Duration::from_millis(100) {
            return;
        }
        self.last_ui_text.set(Instant::now());

        self.transport.current.set_text(&fmt_time(position_ns));
        let duration = self.duration_ns.get();
        if duration > 0 {
            self.updating_seek.set(true);
            self.transport
                .seek
                .set_value((position_ns as f64 / duration as f64).clamp(0.0, 1.0));
            self.updating_seek.set(false);
        }
    }

    fn handle_event(&self, event: PlayerEvent) {
        match event {
            PlayerEvent::Segment(result) => {
                self.meta_dirty.set(true);
                self.provenance.set_c2pa(result.c2pa_status == "valid");
                self.provenance.set_uid(result.stream, &result.content_uid);
                if !result.title.is_empty() {
                    self.provenance
                        .set_manifest(&result.title, &result.source, &result.signer);
                }

                match result.stream {
                    Stream::Audio => {
                        self.timeline.add_segment(Segment {
                            start_ns: result.start.nseconds(),
                            end_ns: result.end.nseconds(),
                            verified: result.verified,
                            tampered: result.tampered,
                        });
                        let (verified, total) = self.timeline.counts();
                        if result.tampered {
                            let range = self
                                .timeline
                                .last_tampered_range()
                                .map(|(start, end)| {
                                    format!(
                                        "{} - {} · {} of {} verified",
                                        fmt_time(start),
                                        fmt_time(end),
                                        verified,
                                        total
                                    )
                                })
                                .unwrap_or_else(|| format!("{verified} of {total} verified"));
                            self.provenance.set_audio("bad", &range);
                        } else {
                            self.provenance.set_audio(
                                if verified == total { "ok" } else { "wait" },
                                &format!("{verified} of {total} segments verified"),
                            );
                        }
                    }
                    Stream::Video => {
                        if result.verified {
                            self.provenance.set_video("ok", "Signed H.265 video");
                        } else {
                            self.provenance.set_video("bad", "Signature check failed");
                        }
                    }
                }
            }
            PlayerEvent::Level { pts_ns, rms } => {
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

                let amp = if rms <= -60.0 {
                    0.0
                } else {
                    10f64.powf(rms / 20.0)
                };
                self.levels_seen.set(true);
                self.timeline.push_level(pts_ns, amp);

                // Anchor only forward, and only on a real drift: the wall
                // clock carries the head between audio buffers, so it never
                // steps backwards or wobbles on every level message.
                let current = self
                    .animated_position_ns()
                    .unwrap_or_else(|| self.last_position_ns.get());
                if pts_ns > current + 100_000_000 {
                    self.anchor(pts_ns);
                }
            }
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
                } else {
                    gst::info!(USAC, "end of stream, looping");
                    self.seek(0.0);
                    self.set_playing(true);
                }
            }
            PlayerEvent::Error(err) => {
                gst::error!(USAC, "playback error: {err}");
                self.close_player();
                self.source.set_error(&format!("Playback error: {err}"));
            }
        }
    }

    fn refresh_meta(&self) {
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

        let duration = self.duration_ns.get();
        if duration > 0 {
            parts.push(fmt_time(duration));
        }

        if let Some(player) = self.player.borrow().as_ref() {
            if let Some((width, height)) = player.video_size() {
                parts.push(format!("{width}x{height}"));
                self.transport
                    .video_chip
                    .set_text(&format!("H.265 {height}p"));
            }
            if let Some(rate) = player.audio_rate() {
                parts.push(format!("{} kHz", rate / 1000));
                self.transport
                    .audio_chip
                    .set_text(&format!("USAC · {} kHz", rate / 1000));
            }
        }

        self.source.meta.set_text(&parts.join(" · "));
    }

    fn log_status(&self) {
        let (verified, total) = self.timeline.counts();
        let file = self
            .current_path
            .borrow()
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| "none".to_string());
        let playing = self
            .player
            .borrow()
            .as_ref()
            .map(|player| player.is_playing())
            .unwrap_or(false);

        let graph = self.graph_values();
        let dirty = graph != self.saved_graph.get();

        gst::info!(
            CONTROL,
            "{}: status control={} file={} position={} position_ms={} playing={} tamper={} volume={:.2} muted={} gain={} bar={} gap={} cap={} autoplay={} dirty={} verified={}/{} fps={:.0}",
            self.instance,
            self.control.path.display(),
            file,
            fmt_time(self.last_position_ns.get()),
            self.last_position_ns.get() / 1_000_000,
            playing,
            self.tamper.active(),
            self.transport.volume.value(),
            self.muted.get(),
            graph.gain,
            graph.bar_ms,
            graph.bar_gap,
            graph.cap,
            graph.autoplay,
            dirty,
            verified,
            total,
            self.fps.get()
        );
    }

    fn choose_file(self: &Rc<Self>) {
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

/// Embedded wordmark, scaled to `height` px with its aspect preserved.
/// Embedded rather than loaded from disk: the working directory differs between
/// developer mode (`/devel`) and the baked binary (`/root/usac-demo`).
fn brand_logo(bytes: &'static [u8], height: i32) -> gtk::Picture {
    let texture = gdk::Texture::from_bytes(&glib::Bytes::from_static(bytes))
        .expect("embedded brand logo is a valid texture");
    let width = (texture.width() as f64 * height as f64 / texture.height() as f64).round() as i32;
    let picture = gtk::Picture::for_paintable(&texture);
    picture.set_content_fit(gtk::ContentFit::Contain);
    picture.set_size_request(width, height);
    picture
}

fn build_header(settings: &gtk::MenuButton) -> gtk::CenterBox {
    let header = gtk::CenterBox::new();
    header.add_css_class("header");

    let left = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    let fraunhofer = brand_logo(
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/logo-hhi-128.png"
        )),
        28,
    );
    let sep = gtk::Box::new(gtk::Orientation::Vertical, 0);
    sep.add_css_class("brand-sep");
    sep.set_size_request(1, 22);
    let fluendo = brand_logo(
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/logo-fluendo-128.png"
        )),
        34,
    );
    left.append(&fraunhofer);
    left.append(&sep);
    left.append(&fluendo);

    let title = gtk::Label::builder()
        .label("MEDIA AUTHENTICITY DEMO")
        .css_classes(["header-title"])
        .build();

    let right = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let dot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    dot.add_css_class("live-dot");
    dot.set_size_request(8, 8);
    let label = gtk::Label::builder()
        .label("PLAYER")
        .css_classes(["live-label"])
        .build();
    right.append(&dot);
    right.append(&label);
    right.append(settings);

    header.set_start_widget(Some(&left));
    header.set_center_widget(Some(&title));
    header.set_end_widget(Some(&right));
    header
}

const VIDEO_SUFFIXES: [&str; 6] = ["mp4", "m4v", "mkv", "webm", "mov", "avi"];

/// Newest video in the media dir, so `docker compose up` starts with something loaded.
fn first_video(dir: &Path) -> Option<PathBuf> {
    let mut videos: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .and_then(|extension| extension.to_str())
                    .is_some_and(|extension| {
                        VIDEO_SUFFIXES
                            .iter()
                            .any(|suffix| extension.eq_ignore_ascii_case(suffix))
                    })
        })
        .map(|path| {
            let modified = std::fs::metadata(&path)
                .and_then(|meta| meta.modified())
                .unwrap_or(std::time::UNIX_EPOCH);
            (modified, path)
        })
        .collect();

    videos.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));
    videos.into_iter().next().map(|(_, path)| path)
}

fn human_size(bytes: u64) -> String {
    const MB: u64 = 1024 * 1024;
    if bytes >= MB {
        format!("{:.0} MB", bytes as f64 / MB as f64)
    } else {
        format!("{:.0} KB", bytes as f64 / 1024.0)
    }
}

#[cfg(test)]
mod tests {
    use super::first_video;

    #[test]
    fn ignores_non_video_files() {
        let dir = std::env::temp_dir().join(format!("usac-first-video-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("notes.txt"), b"x").unwrap();
        std::fs::write(dir.join("cover.jpg"), b"x").unwrap();
        std::fs::write(dir.join("clip.MKV"), b"x").unwrap();

        assert_eq!(first_video(&dir), Some(dir.join("clip.MKV")));

        let _ = std::fs::remove_dir_all(&dir);
    }
}

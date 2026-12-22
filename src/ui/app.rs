use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use gtk::prelude::*;

use crate::control::Control;
use crate::files::first_video;
use crate::gst::pipeline::Pipeline;
use crate::gst::tamper::TamperState;
use crate::persistence::{GraphValues, PlayerState};
use crate::ui::gst_events;
use crate::ui::panes::authenticity::Authenticity;
use crate::ui::panes::header::build_header;
use crate::ui::panes::player::Player;
use crate::ui::panes::source::Source;
use crate::ui::panes::timeline::Timeline;
use crate::ui::playhead::Playhead;
use crate::{Args, USAC};

const SEEK_THROTTLE: Duration = Duration::from_millis(200);

mod control;
mod playback;
mod session;
mod wiring;

pub struct PlayerUi {
    window: gtk::ApplicationWindow,
    pub(super) pipeline: RefCell<Option<Pipeline>>,
    pub(super) player: Player,
    pub(super) source: Source,
    pub(super) authenticity: Authenticity,
    pub(super) timeline: Timeline,
    tamper: TamperState,
    control: Control,
    instance: String,
    media_dir: PathBuf,
    audio_device: String,
    certs_dir: PathBuf,
    pub(super) current_path: RefCell<Option<PathBuf>>,
    pub(super) playhead: Playhead,
    /// Audio verdicts the verifier produced ahead of the playhead, in arrival
    /// order, held until the playhead reaches their end.
    pub(super) pending_audio: RefCell<std::collections::VecDeque<(u64, gst::Structure)>>,
    last_ui_text: Cell<Instant>,
    pending_seek: Cell<Option<f64>>,
    last_seek: Cell<Instant>,
    last_seek_target: Cell<Option<f64>>,
    pub(super) seek_nudged: Cell<bool>,
    /// Set once the behind-the-target fallback was tried for this seek.
    pub(super) seek_fallback_used: Cell<bool>,
    /// Whether a full video substream has verified since the last
    /// discontinuity. Until it has, an `invalid` DSC verdict belongs to the
    /// fragment the seek or resume left behind, not to the file.
    pub(super) video_settled: Cell<bool>,
    /// Invalid fragment verdicts still accepted as unverifiable for this
    /// discontinuity; bounds the suppression if a stream never verifies.
    pub(super) video_fragment_left: Cell<u8>,
    /// A seek to apply once the rebuilt pipeline is playing again.
    pub(super) resume_seek: Cell<Option<f64>>,
    updating_seek: Cell<bool>,
    updating_play: Cell<bool>,
    pub(super) meta_dirty: Cell<bool>,
    muted: Cell<bool>,
    volume_before_mute: Cell<f64>,
    updating_volume: Cell<bool>,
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
    let last_file = state.last_file.clone();
    let player = Player::new();
    let source = Source::new(&media_dir);
    let authenticity = Authenticity::new();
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
    player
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
    player.root.set_hexpand(true);
    main.append(&player.root);
    // A scrolled window never propagates its child's width, so the pane stays a
    // fixed third of the row whatever the auth cards say. Height still does:
    // taller content makes the app taller.
    let pane = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_width(false)
        .propagate_natural_height(true)
        .vexpand(true)
        .child(&authenticity.root)
        .build();
    pane.add_css_class("pane-scroll");
    main.append(&pane);

    let sized = pane.clone();
    main.add_tick_callback(move |main, _| {
        let width = (main.width() / 3).max(1);
        if sized.width_request() != width {
            sized.set_size_request(width, -1);
        }
        glib::ControlFlow::Continue
    });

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
        pipeline: RefCell::new(None),
        player,
        source,
        authenticity,
        timeline,
        tamper: TamperState::default(),
        control,
        instance,
        media_dir,
        audio_device: args.audio_device.clone(),
        certs_dir: args.certs_dir.clone(),
        current_path: RefCell::new(None),
        playhead: Playhead::new(),
        pending_audio: RefCell::new(std::collections::VecDeque::new()),
        last_ui_text: Cell::new(Instant::now() - Duration::from_secs(1)),
        pending_seek: Cell::new(None),
        last_seek: Cell::new(Instant::now() - SEEK_THROTTLE),
        last_seek_target: Cell::new(None),
        seek_nudged: Cell::new(false),
        seek_fallback_used: Cell::new(false),
        video_settled: Cell::new(false),
        video_fragment_left: Cell::new(0),
        resume_seek: Cell::new(None),
        updating_seek: Cell::new(false),
        updating_play: Cell::new(false),
        meta_dirty: Cell::new(false),
        muted: Cell::new(initial_muted),
        volume_before_mute: Cell::new(initial_volume),
        updating_volume: Cell::new(false),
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
    } else if let Some(file) = last_file.filter(|path| path.is_file()) {
        gst::info!(USAC, "opening last file {}", file.display());
        ui.open_path(file);
    } else if let Some(file) = first_video(&ui.media_dir) {
        gst::info!(USAC, "opening default file {}", file.display());
        ui.open_path(file);
    }

    ui.start_tick();
}

impl PlayerUi {
    fn start_tick(self: &Rc<Self>) {
        // Heads animate on the frame clock; bus/control work stays on a timer.
        let ui = self.clone();
        self.window.add_tick_callback(move |_, _| {
            if crate::SHUTDOWN.swap(false, Ordering::SeqCst) {
                ui.window.close();
                return glib::ControlFlow::Break;
            }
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
        self.watch_stall();
        if let Some(secs) = self.resume_seek.get()
            && self
                .pipeline
                .borrow()
                .as_ref()
                .is_some_and(|pipeline| pipeline.is_playing())
        {
            self.resume_seek.set(None);
            self.seek(secs);
        }

        let events = {
            let pipeline = self.pipeline.borrow();
            pipeline
                .as_ref()
                .map(|pipeline| pipeline.pop_events())
                .unwrap_or_default()
        };
        for event in events {
            gst_events::handle_event(self, event);
        }

        let state = {
            let pipeline = self.pipeline.borrow();
            pipeline
                .as_ref()
                .map(|pipeline| (pipeline.duration(), pipeline.is_live()))
        };
        if let Some((duration, live)) = state {
            if let Some(duration) = duration {
                self.set_duration(duration.nseconds());
            }
            if live {
                self.player.current.set_text("LIVE");
                self.player.duration.set_text("LIVE");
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
}

use std::cell::{Cell, RefCell};
use std::f64::consts::{FRAC_PI_2, PI};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::cairo::{Context, FontSlant, FontWeight};
use gtk::prelude::*;

use crate::USAC;
use crate::persistence::{
    DEFAULT_LEVEL_BAR_GAP, DEFAULT_LEVEL_BAR_MS, DEFAULT_LEVEL_CAP, DEFAULT_LEVEL_GAIN,
};

/// The viewport is fixed-width; the playback head sits near its right edge.
/// The authentication head is one segment behind playback.
const TRAIL_NS: u64 = 500_000_000;
const AXIS_STEP_NS: u64 = 2_000_000_000;
const RULER_LINE_Y: f64 = 21.0;
const GLOW_MS: f64 = 700.0;
/// Horizontal time density. Wider windows show more seconds instead of
/// scrolling faster.
const PX_PER_SECOND: f64 = 128.0;
/// Keep enough history that widening the window can reveal older bars.
const KEEP_NS: u64 = 60_000_000_000;
/// The sliver the signer leaves between one sequence's end and the next
/// sequence's start: ~20 ms in practice, with room to spare. A wider gap means
/// a sequence was never reported, not that the signer got slower.
const SEQUENCE_GAP_NS: u64 = 100_000_000;

/// Workaround: the auth head and its legend are parked until the timeline
/// model settles. Flip to `false` to bring them back.
const DISABLE_AUTH_HEAD: bool = true;

const PLAYBACK_COLOR: (f64, f64, f64) = (0.10, 0.39, 0.96);
const AUTH_COLOR: (f64, f64, f64) = (0.12, 0.55, 0.35);

#[derive(Debug, Clone, Copy)]
struct Segment {
    pub start_ns: u64,
    pub end_ns: u64,
    pub verified: bool,
    pub tampered: bool,
    /// Not a verdict: a stretch the verifier never opened a sequence for.
    pub unverifiable: bool,
}

#[derive(Clone, Copy)]
struct TamperEvent {
    pts_ns: u64,
}

#[derive(Clone, Copy)]
struct Bar {
    pts_ns: u64,
    /// Raw normalised level; gain and cap are applied when drawing.
    amp: f64,
}

struct TimelineData {
    window_ns: u64,
    bar_ns: u64,
    bar_gap: f64,
    gain: f64,
    cap: f64,
    position_ns: u64,
    pass_start_ns: u64,
    bars: Vec<Bar>,
    segments: Vec<Segment>,
    verified_total: usize,
    segment_total: usize,
    last_tampered: Option<(u64, u64)>,
    tamper_events: Vec<TamperEvent>,
    glows: Vec<(u64, Instant)>,
    /// Sequence width learned from the first verifier message; survives
    /// reset/seek/loop of the same file.
    learned_seq_ns: u64,
    /// The verifier reported a run of access units with no sequence open. After
    /// a seek that is the fragment between the landing keyframe and the next
    /// sequence start, which never gets a verdict of its own. Survives the
    /// reset that the landing triggers.
    orphan_pending: bool,
    /// Start the verifier reported for that fragment, when it carries one.
    orphan_start_ns: Option<u64>,
}

pub struct TamperControl {
    root: gtk::Box,
    off: gtk::Button,
    on: gtk::Button,
}

impl TamperControl {
    fn new() -> Self {
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        root.add_css_class("tamper-switch");

        let off = gtk::Button::builder()
            .label("Off")
            .css_classes(["tamper-seg", "tamper-off", "selected"])
            .build();
        let on = gtk::Button::builder()
            .label("On")
            .css_classes(["tamper-seg", "tamper-on"])
            .build();
        root.append(&off);
        root.append(&on);

        Self { root, off, on }
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }

    pub fn off_button(&self) -> &gtk::Button {
        &self.off
    }

    pub fn on_button(&self) -> &gtk::Button {
        &self.on
    }

    pub fn set_state(&self, on: bool) {
        self.off.set_css_classes(if on {
            &["tamper-seg", "tamper-off"]
        } else {
            &["tamper-seg", "tamper-off", "selected"]
        });
        self.on.set_css_classes(if on {
            &["tamper-seg", "tamper-on", "selected"]
        } else {
            &["tamper-seg", "tamper-on"]
        });
    }
}

pub struct Timeline {
    data: Rc<RefCell<TimelineData>>,
    area: gtk::DrawingArea,
    tamper: TamperControl,
    gain_scale: gtk::Scale,
    bar_scale: gtk::Scale,
    bar_gap_scale: gtk::Scale,
    level_cap_scale: gtk::Scale,
    autoplay_check: gtk::CheckButton,
    settings_save: gtk::Button,
    settings: gtk::MenuButton,
    root: gtk::Box,
}

impl Timeline {
    pub fn new(window_ns: u64, bar_ns: u64) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 10);
        root.add_css_class("card");

        let eyebrow = gtk::Label::builder()
            .label("USAC TIMELINE")
            .css_classes(["section-label"])
            .xalign(0.0)
            .build();

        let tamper = TamperControl::new();
        tamper.set_state(false);
        let tamper_label = gtk::Label::builder()
            .label("Tamper audio")
            .css_classes(["tamper-label"])
            .build();
        let tamper_group = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        tamper_group.append(&tamper_label);
        tamper_group.append(tamper.widget());
        tamper_group.set_valign(gtk::Align::Center);

        let gain_scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 1.0, 30.0, 0.5);
        gain_scale.set_value(10.0);
        gain_scale.set_draw_value(false);
        gain_scale.set_hexpand(true);
        gain_scale.set_size_request(150, -1);
        let bar_scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 10.0, 200.0, 5.0);
        bar_scale.set_value(bar_ns as f64 / 1_000_000.0);
        bar_scale.set_draw_value(false);
        bar_scale.set_hexpand(true);
        bar_scale.set_size_request(150, -1);
        let bar_gap_scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 60.0, 1.0);
        bar_gap_scale.set_value(20.0);
        bar_gap_scale.set_draw_value(false);
        bar_gap_scale.set_hexpand(true);
        bar_gap_scale.set_size_request(150, -1);
        let level_cap_scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 1.0, 0.01);
        level_cap_scale.set_value(0.6);
        level_cap_scale.set_draw_value(false);
        level_cap_scale.set_hexpand(true);
        level_cap_scale.set_size_request(150, -1);
        let autoplay_check = gtk::CheckButton::builder()
            .label("Play media on startup")
            .active(true)
            .build();

        let gain_entry = gtk::Entry::builder()
            .text(format!("{:.1}", gain_scale.value()))
            .width_chars(6)
            .css_classes(["settings-entry"])
            .build();
        let bar_entry = gtk::Entry::builder()
            .text(format!("{:.0}", bar_scale.value()))
            .width_chars(6)
            .css_classes(["settings-entry"])
            .build();
        let gap_entry = gtk::Entry::builder()
            .text(format!("{:.0}", bar_gap_scale.value()))
            .width_chars(6)
            .css_classes(["settings-entry"])
            .build();
        let cap_entry = gtk::Entry::builder()
            .text(format!("{:.2}", level_cap_scale.value()))
            .width_chars(6)
            .css_classes(["settings-entry"])
            .build();
        bind_scale_entry(&gain_scale, &gain_entry, 1);
        bind_scale_entry(&bar_scale, &bar_entry, 0);
        bind_scale_entry(&bar_gap_scale, &gap_entry, 0);
        bind_scale_entry(&level_cap_scale, &cap_entry, 2);

        let settings_box = gtk::Box::new(gtk::Orientation::Vertical, 8);
        settings_box.set_margin_top(10);
        settings_box.set_margin_bottom(10);
        settings_box.set_margin_start(12);
        settings_box.set_margin_end(12);
        settings_box.append(&scale_row(
            "Gain",
            &gain_scale,
            &gain_entry,
            DEFAULT_LEVEL_GAIN,
        ));
        settings_box.append(&scale_row(
            "Bar width (ms)",
            &bar_scale,
            &bar_entry,
            DEFAULT_LEVEL_BAR_MS,
        ));
        settings_box.append(&scale_row(
            "Bar gap (%)",
            &bar_gap_scale,
            &gap_entry,
            DEFAULT_LEVEL_BAR_GAP,
        ));
        settings_box.append(&scale_row(
            "Level cap",
            &level_cap_scale,
            &cap_entry,
            DEFAULT_LEVEL_CAP,
        ));
        settings_box.append(&autoplay_check);

        let settings_save = gtk::Button::builder()
            .label("Save")
            .css_classes(["suggested"])
            .halign(gtk::Align::End)
            .sensitive(false)
            .tooltip_text("Save the graph options to player.state")
            .build();
        settings_box.append(&settings_save);

        let settings_popover = gtk::Popover::new();
        settings_popover.set_child(Some(&settings_box));
        let settings = gtk::MenuButton::builder()
            .label("⚙")
            .always_show_arrow(false)
            .css_classes(["settings-gear"])
            .tooltip_text("Timeline settings")
            .build();
        settings.set_popover(Some(&settings_popover));

        let top = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        top.append(&eyebrow);
        top.append(&tamper_group);
        tamper_group.set_hexpand(true);
        tamper_group.set_halign(gtk::Align::End);

        let legend = gtk::Box::new(gtk::Orientation::Horizontal, 14);
        legend.set_halign(gtk::Align::End);
        legend.set_margin_top(2);
        legend.set_visible(!DISABLE_AUTH_HEAD);
        legend.append(&head_legend(
            "●",
            "legend-auth",
            "Authentication head",
            "Authentication head: the verification frontier, one segment behind the player head.",
        ));
        legend.append(&head_legend(
            "●",
            "legend-playback",
            "Player head",
            "Player head: the current playback position. The timeline scrolls underneath it.",
        ));

        let data = Rc::new(RefCell::new(TimelineData {
            window_ns: window_ns.max(1),
            bar_ns: bar_ns.max(1),
            bar_gap: 0.2,
            gain: DEFAULT_LEVEL_GAIN,
            cap: DEFAULT_LEVEL_CAP,
            position_ns: 0,
            pass_start_ns: 0,
            bars: Vec::new(),
            segments: Vec::new(),
            verified_total: 0,
            segment_total: 0,
            last_tampered: None,
            tamper_events: Vec::new(),
            glows: Vec::new(),
            learned_seq_ns: 0,
            orphan_pending: false,
            orphan_start_ns: None,
        }));

        let area = gtk::DrawingArea::new();
        area.set_content_height(172);
        area.set_hexpand(true);
        area.set_draw_func({
            let data = data.clone();
            move |_area, cr, width, height| draw(cr, width, height, &data)
        });

        root.append(&top);
        root.append(&area);
        root.append(&legend);

        Self {
            data,
            area,
            tamper,
            gain_scale,
            bar_scale,
            bar_gap_scale,
            level_cap_scale,
            autoplay_check,
            settings_save,
            settings,
            root,
        }
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }

    pub fn tamper(&self) -> &TamperControl {
        &self.tamper
    }

    pub fn gain_scale(&self) -> &gtk::Scale {
        &self.gain_scale
    }

    pub fn bar_scale(&self) -> &gtk::Scale {
        &self.bar_scale
    }

    pub fn bar_gap_scale(&self) -> &gtk::Scale {
        &self.bar_gap_scale
    }

    pub fn level_cap_scale(&self) -> &gtk::Scale {
        &self.level_cap_scale
    }

    pub fn autoplay_check(&self) -> &gtk::CheckButton {
        &self.autoplay_check
    }

    pub fn set_gain(&self, gain: f64) {
        self.data.borrow_mut().gain = gain;
        self.area.queue_draw();
    }

    pub fn set_cap(&self, cap: f64) {
        self.data.borrow_mut().cap = cap;
        self.area.queue_draw();
    }

    pub fn set_bar_gap(&self, gap_percent: f64) {
        self.data.borrow_mut().bar_gap = (gap_percent / 100.0).clamp(0.0, 0.8);
        self.area.queue_draw();
    }

    pub fn settings_button(&self) -> &gtk::MenuButton {
        &self.settings
    }

    pub fn settings_save_button(&self) -> &gtk::Button {
        &self.settings_save
    }

    /// Re-bucket the stored waveform instead of dropping it, so a width change
    /// keeps the history on screen.
    pub fn set_bar_width(&self, bar_ns: u64) {
        self.data.borrow_mut().bar_ns = bar_ns.max(1);
        self.area.queue_draw();
    }

    /// Forget the waveform and verdicts; the window restarts around
    /// `position_ns`, which is what a seek does.
    pub fn reset(&self, position_ns: u64) {
        {
            let mut data = self.data.borrow_mut();
            gst::debug!(
                USAC,
                "timeline reset at {} ms ({} bars, {} segments dropped)",
                position_ns / 1_000_000,
                data.bars.len(),
                data.segments.len()
            );
            data.bars.clear();
            data.segments.clear();
            data.verified_total = 0;
            data.segment_total = 0;
            data.last_tampered = None;
            data.tamper_events.clear();
            data.glows.clear();
            data.position_ns = position_ns;
            data.pass_start_ns = position_ns;
        }
        self.area.queue_draw();
    }

    pub fn set_position(&self, position_ns: u64) {
        {
            let mut data = self.data.borrow_mut();
            data.position_ns = position_ns;
            data.segments
                .retain(|segment| segment.end_ns + KEEP_NS >= position_ns);
        }
        self.area.queue_draw();
    }

    pub fn push_level(&self, pts_ns: u64, amp: f64) {
        // A flush seek leaves level messages from before the landing in flight.
        // They would draw bars no verdict can ever cover, so drop them.
        if pts_ns < self.data.borrow().pass_start_ns {
            return;
        }
        gst::trace!(
            USAC,
            "bar {} ms amp {amp:.3} (pass start {} ms)",
            pts_ns / 1_000_000,
            self.data.borrow().pass_start_ns / 1_000_000
        );
        {
            let mut data = self.data.borrow_mut();
            push_bar(&mut data.bars, pts_ns, amp);
            let cutoff = pts_ns.saturating_sub(KEEP_NS);
            data.bars.retain(|bar| bar.pts_ns >= cutoff);
        }
        self.area.queue_draw();
    }

    pub fn add_tamper_event(&self, pts_ns: u64) {
        {
            let mut data = self.data.borrow_mut();
            data.tamper_events.push(TamperEvent { pts_ns });
            if data.tamper_events.len() > 50 {
                data.tamper_events.remove(0);
            }
        }
        self.area.queue_draw();
    }

    /// Verdicts live on the same media-PTS time base as the level bars and the
    /// playhead (no arrival anchor): the verifier's publication lag is real and
    /// variable, so shifting chips by the playhead at arrival put them ahead of
    /// the bars they colour and made the frontier lie.
    pub fn add_segment(&self, start_ns: u64, end_ns: u64, verified: bool, tampered: bool) {
        // A verdict that starts before the pass began was produced for the pass
        // that the seek replaced; it must not be drawn, nor consume the orphan
        // notice of this one.
        if end_ns <= start_ns || start_ns < self.data.borrow().pass_start_ns {
            gst::debug!(
                USAC,
                "segment {}..{} ms dropped (pass start {} ms)",
                start_ns / 1_000_000,
                end_ns / 1_000_000,
                self.data.borrow().pass_start_ns / 1_000_000
            );
            return;
        }
        let segment = Segment {
            start_ns,
            end_ns,
            verified,
            tampered,
            unverifiable: false,
        };
        {
            let mut data = self.data.borrow_mut();
            // The fragment carries no verdict: draw it as unverifiable from the
            // span the verifier reported, or from the landing when an older
            // verifier did not carry one. It must not teach the width.
            if std::mem::take(&mut data.orphan_pending) {
                let start = data.orphan_start_ns.take();
                match orphan_span(start, data.pass_start_ns, start_ns) {
                    Some((from, to)) => {
                        gst::debug!(
                            USAC,
                            "orphan fragment {}..{} ms (verifier start {} ms, pass start {} ms)",
                            from / 1_000_000,
                            to / 1_000_000,
                            start.unwrap_or(0) / 1_000_000,
                            data.pass_start_ns / 1_000_000
                        );
                        data.segments.push(Segment {
                            start_ns: from,
                            end_ns: to,
                            verified: false,
                            tampered: true,
                            unverifiable: true,
                        });
                        data.segments.sort_by_key(|segment| segment.start_ns);
                        data.segment_total += 1;
                        data.last_tampered = Some((from, to));
                    }
                    None => gst::debug!(
                        USAC,
                        "orphan fragment empty (verifier start {} ms, pass start {} ms, next {} ms)",
                        start.unwrap_or(0) / 1_000_000,
                        data.pass_start_ns / 1_000_000,
                        start_ns / 1_000_000
                    ),
                }
            }
            if data.segments.iter().any(|existing| {
                existing.start_ns == segment.start_ns && existing.end_ns == segment.end_ns
            }) {
                gst::debug!(
                    USAC,
                    "segment {}..{} ms already known",
                    start_ns / 1_000_000,
                    end_ns / 1_000_000
                );
                return;
            }
            gst::debug!(
                USAC,
                "segment {}..{} ms verified={verified} tampered={tampered}",
                start_ns / 1_000_000,
                end_ns / 1_000_000
            );
            Self::insert_segment(&mut data, segment);
        }
        self.area.queue_draw();
    }

    /// The verifier saw access units with no sequence open: remember that the
    /// stretch before the next verdict has no verdict of its own. `start_ns`
    /// is the span start the verifier reported, when it carries one.
    pub fn note_orphan(&self, start_ns: Option<u64>) {
        let mut data = self.data.borrow_mut();
        data.orphan_pending = true;
        data.orphan_start_ns = start_ns;
    }

    /// A new seek starts: any fragment noticed by the previous one is stale.
    pub fn seek_started(&self) {
        let mut data = self.data.borrow_mut();
        data.orphan_pending = false;
        data.orphan_start_ns = None;
    }

    fn insert_segment(data: &mut TimelineData, segment: Segment) {
        if data.segments.iter().any(|existing| {
            existing.start_ns == segment.start_ns && existing.end_ns == segment.end_ns
        }) {
            return;
        }
        data.segments.push(segment);
        data.segments.sort_by_key(|segment| segment.start_ns);
        data.segment_total += 1;
        if segment.verified {
            data.verified_total += 1;
        } else if segment.tampered {
            data.last_tampered = Some((segment.start_ns, segment.end_ns));
        }

        // Only the predicted chips and the parked auth head use these two
        // numbers; every verdict chip draws itself from its own start and end.
        let span = segment.end_ns.saturating_sub(segment.start_ns);

        if span > 0 {
            data.learned_seq_ns = average(data.learned_seq_ns, span);
        }

        data.glows
            .retain(|(_, at)| at.elapsed() < Duration::from_secs(5));
        data.glows.push((segment.end_ns, Instant::now()));
    }

    /// Learned sequence length in nanoseconds (longest reported span), the
    /// fallback before any verdict, and the step of the pending chip grid.
    pub fn seq_ns(&self) -> u64 {
        self.data.borrow().learned_seq_ns
    }

    pub fn auth_offset_ns(&self) -> u64 {
        self.data.borrow().learned_seq_ns
    }

    /// Forget the learned sequence length (a different file is opened).
    pub fn forget_seq(&self) {
        let mut data = self.data.borrow_mut();
        data.learned_seq_ns = 0;
    }

    /// What the frame actually draws, in ms: (auth head, end of the newest
    /// verified audio segment, end of the green bar region).
    pub fn render_ms(&self) -> (u64, u64, u64) {
        let data = self.data.borrow();
        let head = effective_seq(&data)
            .map(|width| head_ns(data.position_ns, width))
            .unwrap_or(0);
        let snapped = snapped_segments(&data.segments);
        let green_end = green_end_ns(&data.bars, &snapped, data.bar_ns).min(data.position_ns);
        let frontier = verified_end_ns(&data.segments);
        (
            head / 1_000_000,
            frontier / 1_000_000,
            green_end / 1_000_000,
        )
    }

    pub fn counts(&self) -> (usize, usize) {
        let data = self.data.borrow();
        (data.verified_total, data.segment_total)
    }

    pub fn last_tampered_range(&self) -> Option<(u64, u64)> {
        self.data.borrow().last_tampered
    }
}

fn scale_row(label: &str, scale: &gtk::Scale, entry: &gtk::Entry, default: f64) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Vertical, 2);
    let label = gtk::Label::builder()
        .label(label)
        .css_classes(["section-label"])
        .xalign(0.0)
        .build();
    let controls = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    controls.append(scale);
    controls.append(entry);
    controls.append(&restore_button("Restore default", {
        let scale = scale.clone();
        move || scale.set_value(default)
    }));
    row.append(&label);
    row.append(&controls);
    row
}

/// Small undo button that sets one graph option back to its default. The
/// scale/check handlers in app.rs pick the change up from there.
fn restore_button(tooltip: &str, restore: impl Fn() + 'static) -> gtk::Button {
    let button = gtk::Button::builder()
        .icon_name("edit-undo-symbolic")
        .css_classes(["flat"])
        .tooltip_text(tooltip)
        .build();
    button.connect_clicked(move |_| restore());
    button
}

fn bind_scale_entry(scale: &gtk::Scale, entry: &gtk::Entry, decimals: usize) {
    let syncing = Rc::new(Cell::new(false));

    scale.connect_value_changed({
        let entry = entry.clone();
        let syncing = syncing.clone();
        move |scale| {
            if syncing.get() {
                return;
            }
            syncing.set(true);
            entry.set_text(&format!("{:.*}", decimals, scale.value()));
            syncing.set(false);
        }
    });

    entry.connect_changed({
        let scale = scale.clone();
        let syncing = syncing.clone();
        move |entry| {
            if syncing.get() {
                return;
            }
            if let Ok(value) = entry.text().trim().parse::<f64>() {
                syncing.set(true);
                scale.set_value(value);
                syncing.set(false);
            }
        }
    });
}

fn head_legend(symbol: &str, class: &str, text: &str, tooltip: &str) -> gtk::Box {
    let item = gtk::Box::new(gtk::Orientation::Horizontal, 5);
    item.set_tooltip_text(Some(tooltip));

    let symbol = gtk::Label::new(Some(symbol));
    symbol.add_css_class("legend-symbol");
    symbol.add_css_class(class);
    let label = gtk::Label::new(Some(text));
    label.add_css_class("legend-text");
    label.set_xalign(0.0);

    item.append(&symbol);
    item.append(&label);
    item
}

pub fn fmt_time(ns: u64) -> String {
    let total = ns / 1_000_000_000;
    let (hours, minutes, seconds) = (total / 3600, (total / 60) % 60, total % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}

/// Same clock with hundredths: a sequence is only ~2 s long, so the fractions
/// inside it are what a verdict card has to show.
pub fn fmt_time_cs(ns: u64) -> String {
    let total = ns / 1_000_000_000;
    let hundredths = (ns / 10_000_000) % 100;
    let (hours, minutes, seconds) = (total / 3600, (total / 60) % 60, total % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}.{hundredths:02}")
    } else {
        format!("{minutes:02}:{seconds:02}.{hundredths:02}")
    }
}

/// Authentication head: one learned sequence behind the playhead, continuous
/// on media PTS. The verifier publishes a verdict one sequence after its
/// media end, so at arrival (`position == end + seq_ns`) this lands on the
/// newest verified chip's right edge; it starts at 0 and holds a constant
/// `-seq_ns` offset.
fn head_ns(position_ns: u64, seq_ns: u64) -> u64 {
    position_ns.saturating_sub(seq_ns)
}

/// Leans 20% towards the newest sample so a wrong one washes out.
fn average(current: u64, sample: u64) -> u64 {
    if current == 0 {
        sample
    } else {
        (current as f64 + (sample as f64 - current as f64) * 0.2).round() as u64
    }
}

/// End of the newest segment drawn green (verified), i.e. the right edge of
/// the last verified chip. Coincides with `head_ns` when a verdict arrives.
fn verified_end_ns(segments: &[Segment]) -> u64 {
    segments
        .iter()
        .map(|segment| segment.end_ns)
        .max()
        .unwrap_or(0)
}

/// End of the green bar region as drawn: the last bar bucket covered by a
/// verified segment. Can trail `verified_end_ns` while level bars are missing.
fn green_end_ns(bars: &[Bar], segments: &[Segment], bar_ns: u64) -> u64 {
    aggregate(bars, bar_ns)
        .iter()
        .filter(|bar| verdict_at(segments, bar.pts_ns + bar_ns / 2) == Some(true))
        .map(|bar| bar.pts_ns + bar_ns)
        .max()
        .unwrap_or(0)
}

/// Segment spans with the small inter-sequence gaps (< 100 ms) closed by
/// extending the earlier segment's end to the next segment's start.
fn snapped_segments(segments: &[Segment]) -> Vec<Segment> {
    let mut snapped = segments.to_vec();
    for index in 0..snapped.len().saturating_sub(1) {
        let next_start = snapped[index + 1].start_ns;
        let end = snapped[index].end_ns;
        if next_start > end && next_start - end < SEQUENCE_GAP_NS {
            snapped[index].end_ns = next_start;
        }
    }
    snapped
}

/// The fragment the verifier reports with no sequence open runs from the span
/// start it carries, or from the pass start when an older verifier does not
/// carry one, to where the next verdict starts.
fn orphan_span(
    orphan_start_ns: Option<u64>,
    pass_start_ns: u64,
    next_start_ns: u64,
) -> Option<(u64, u64)> {
    let from = orphan_start_ns.unwrap_or(pass_start_ns);
    (next_start_ns > from).then_some((from, next_start_ns))
}

/// A verdict chip is due once the playhead has reached the edge it covers. A
/// chip whose end is still in the future is not drawn at all.
fn chip_due(visual_end_ns: u64, position_ns: u64) -> bool {
    visual_end_ns <= position_ns
}

/// Sequence length used for the auth head: the learned span, if any.
fn effective_seq(data: &TimelineData) -> Option<u64> {
    (data.learned_seq_ns > 0).then_some(data.learned_seq_ns)
}

#[cfg(test)]
fn seq_len(segments: &[Segment]) -> Option<u64> {
    segments
        .iter()
        .map(|segment| segment.end_ns.saturating_sub(segment.start_ns))
        .max()
        .filter(|len| *len > 0)
}

/// One decimal below a second, whole seconds above: "-0.6s" / "-2s".
fn lag_label(seq_ns: u64) -> String {
    if seq_ns < 1_000_000_000 {
        format!("-{:.1}s", seq_ns as f64 / 1_000_000_000.0)
    } else {
        format!("-{}s", seq_ns / 1_000_000_000)
    }
}

fn view_ns_for(width: f64, configured_ns: u64) -> u64 {
    let by_width = (width / PX_PER_SECOND * 1_000_000_000.0) as u64;
    configured_ns.max(by_width).max(1)
}

fn draw(cr: &Context, width: i32, height: i32, data: &Rc<RefCell<TimelineData>>) {
    let data = data.borrow();
    let width = width as f64;
    let height = height as f64;

    let label_h = 28.0;
    let chips_h = 46.0;
    let axis_h = 18.0;
    let wave_top = label_h;
    let wave_h = (height - label_h - axis_h - chips_h - 8.0).max(1.0);
    let chip_top = wave_top + wave_h + axis_h + 8.0;
    let mid = wave_top + wave_h / 2.0;

    let position = data.position_ns as i64;
    let view_ns = view_ns_for(width, data.window_ns) as i64;
    // Verdicts are facts from the verifier; the auth head is display-only.
    // Its lag starts at zero and eases to the learned sequence width.
    let seq_opt = effective_seq(&data);
    let auth = seq_opt.map(|width| head_ns(data.position_ns, width));
    let auth_ns = auth.unwrap_or(0) as i64;
    let shown = data.segments.clone();
    let snapped = snapped_segments(&data.segments);
    // Sequence spans leave a ~20 ms hole between neighbours. Attribute it to
    // the earlier sequence when colouring bars (same rule as the chips), so
    // the verified region has no grey slivers inside it.
    let span_ns = view_ns + 2 * TRAIL_NS as i64;
    let window_start = position - (view_ns + TRAIL_NS as i64);
    let window_end = position + TRAIL_NS as i64;
    let x_raw = |ns: i64| ((ns - window_start) as f64 / span_ns as f64) * width;
    let x_of = |ns: i64| x_raw(ns).clamp(0.0, width);
    // The player head is the present: nothing in the future is drawn.
    let playback_x = x_of(position);

    // Both arms of every verdict chip: one at each edge, so a card is tied to
    // the waveform on either side. Neighbours share an edge after snapping, so
    // the x positions are deduplicated. A chip that is not due yet keeps its
    // end connector back as well.
    let mut connectors: Vec<f64> = snapped
        .iter()
        .filter(|segment| {
            segment.end_ns as i64 > window_start && (segment.start_ns as i64) < window_end
        })
        .flat_map(|segment| [segment.start_ns, segment.end_ns])
        .filter(|ns| *ns as i64 <= position)
        .map(|ns| x_of(ns as i64))
        .collect();
    connectors.sort_by(|a, b| a.total_cmp(b));
    connectors.dedup_by(|a, b| (*a - *b).abs() < 0.5);

    // Short connectors behind the bars: they run from the chips row's top edge
    // up through the axis gap and stop level with the axis ticks, so the
    // waveform itself stays clean.
    let boundary_top = wave_top + wave_h + 2.0;
    let boundary_bottom = chip_top; // draw_chip fills at exactly `top`
    let _ = cr.save();
    cr.rectangle(0.0, boundary_top, width, boundary_bottom - boundary_top);
    let _ = cr.clip();
    cr.set_source_rgba(0.847, 0.871, 0.910, 0.9);
    cr.set_line_width(1.0);
    for x in connectors {
        cr.move_to(x, boundary_top);
        cr.line_to(x, boundary_bottom);
    }
    let _ = cr.stroke();
    let _ = cr.restore();

    let _ = cr.save();
    cr.rectangle(0.0, wave_top, width, wave_h);
    let _ = cr.clip();

    // A failed stretch keeps a faint red wash behind its bars; the bars
    // themselves already carry the verdict colour. Snapped spans are used so
    // the wash of neighbouring sequences meets instead of leaving a sliver.
    // The wash stops at the player head like the bars do.
    for segment in &snapped {
        if !segment.tampered
            || segment.end_ns as i64 <= window_start
            || segment.start_ns as i64 >= window_end
            || segment.start_ns as i64 > position
        {
            continue;
        }
        let x1 = x_raw(segment.start_ns as i64);
        let x2 = x_raw(segment.end_ns as i64).min(playback_x);
        cr.set_source_rgba(0.85, 0.27, 0.27, 0.08);
        cr.rectangle(x1, wave_top, (x2 - x1).max(1.0), wave_h);
        let _ = cr.fill();
    }

    cr.set_source_rgba(0.78, 0.82, 0.87, 0.6);
    cr.set_line_width(1.0);
    cr.move_to(0.0, mid);
    cr.line_to(width, mid);
    let _ = cr.stroke();

    let auth_x = x_of(auth_ns);
    let bucket_px = (data.bar_ns as f64 / span_ns as f64) * width;
    let fill = (1.0 - data.bar_gap).clamp(0.05, 1.0);
    let bar_width = (bucket_px * fill).clamp(1.0, (bucket_px * 0.98).max(1.0));
    let buckets = aggregate(&data.bars, data.bar_ns);
    // One fill per verdict colour instead of one per bar.
    for (color, wanted) in [
        ((0.23, 0.70, 0.47), Some(true)),
        ((0.86, 0.46, 0.46), Some(false)),
        ((0.62, 0.66, 0.72), None),
    ] {
        cr.set_source_rgb(color.0, color.1, color.2);
        for bar in &buckets {
            if verdict_at(&snapped, bar.pts_ns + data.bar_ns / 2) != wanted {
                continue;
            }
            let x = x_raw((bar.pts_ns + data.bar_ns / 2) as i64);
            let left = x - bar_width / 2.0;
            // The player head is the present: never draw a bar ahead of it.
            // Keep the half bucket that straddles the head.
            if left >= playback_x {
                continue;
            }
            let right = (x + bar_width / 2.0).min(playback_x).max(left + 1.0);
            let amplitude = bar_half_height(draw_amp(bar.amp, data.gain, data.cap), wave_h);
            cr.rectangle(left, mid - amplitude, right - left, amplitude * 2.0);
        }
        let _ = cr.fill();
    }

    let _ = cr.restore();

    // Head lines run from the ruler markers down through the waveform. They
    // are stroked before the ruler text so the -2s / 0 labels stay on top.
    if auth.is_some() && !DISABLE_AUTH_HEAD {
        cr.set_source_rgba(AUTH_COLOR.0, AUTH_COLOR.1, AUTH_COLOR.2, 0.55);
        cr.set_line_width(1.0);
        cr.move_to(auth_x, RULER_LINE_Y);
        cr.line_to(auth_x, wave_top + wave_h);
        let _ = cr.stroke();
    }

    cr.set_source_rgba(PLAYBACK_COLOR.0, PLAYBACK_COLOR.1, PLAYBACK_COLOR.2, 0.55);
    cr.set_line_width(1.0);
    cr.move_to(playback_x, RULER_LINE_Y);
    cr.line_to(playback_x, wave_top + wave_h);
    let _ = cr.stroke();

    draw_relative_ruler(
        cr,
        width,
        position,
        window_start,
        span_ns,
        auth_x,
        seq_opt,
        playback_x,
    );

    // Tamper ON/OFF: a small red arrow head tangent to the ruler.
    cr.set_source_rgba(0.84, 0.27, 0.27, 1.0);
    for event in &data.tamper_events {
        let x = x_raw(event.pts_ns as i64);
        if !(0.0..=width).contains(&x) {
            continue;
        }
        cr.move_to(x - 3.0, RULER_LINE_Y);
        cr.line_to(x + 3.0, RULER_LINE_Y);
        cr.line_to(x, RULER_LINE_Y + 6.0);
        cr.close_path();
        let _ = cr.fill();
    }

    // Time axis.
    let _ = cr.save();
    cr.rectangle(0.0, wave_top + wave_h, width, axis_h);
    let _ = cr.clip();

    cr.select_font_face("Sans", FontSlant::Normal, FontWeight::Normal);
    cr.set_font_size(10.0);
    cr.set_source_rgb(0.62, 0.66, 0.72);
    let step = AXIS_STEP_NS as i64;
    // Start one step before the window so ticks scroll in/out instead of
    // appearing at the edge already in place.
    let mut ns = ((window_start - step).div_euclid(step) * step).max(0);
    while ns <= window_end + step {
        let x = x_raw(ns);
        cr.move_to(x, wave_top + wave_h + 2.0);
        cr.line_to(x, wave_top + wave_h + 5.0);
        let _ = cr.stroke();

        let label = fmt_time(ns as u64);
        let approx_width = label.len() as f64 * 5.5;
        cr.move_to(x - approx_width / 2.0, wave_top + wave_h + axis_h - 2.0);
        let _ = cr.show_text(&label);
        ns += step;
    }
    let _ = cr.restore();

    draw_period_chips(
        cr,
        width,
        chip_top,
        chips_h,
        &shown,
        window_start,
        window_end,
        data.position_ns,
        &data.glows,
        &x_raw,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_period_chips(
    cr: &Context,
    width: f64,
    top: f64,
    height: f64,
    segments: &[Segment],
    window_start: i64,
    window_end: i64,
    position_ns: u64,
    glows: &[(u64, Instant)],
    x_of: &impl Fn(i64) -> f64,
) {
    let _ = cr.save();
    cr.rectangle(0.0, top - 1.0, width, height + 2.0);
    let _ = cr.clip();

    for (index, segment) in segments.iter().enumerate() {
        if segment.end_ns as i64 <= window_start || (segment.start_ns as i64) >= window_end {
            continue;
        }

        let (background, border, status_color, status) = if segment.verified {
            (
                (0.95, 0.99, 0.97),
                (0.72, 0.92, 0.82),
                (0.12, 0.55, 0.35),
                "Authentic",
            )
        } else if segment.unverifiable {
            (
                (1.0, 0.96, 0.96),
                (0.96, 0.80, 0.80),
                (0.84, 0.19, 0.19),
                "Unverifiable",
            )
        } else if segment.tampered {
            (
                (1.0, 0.96, 0.96),
                (0.96, 0.80, 0.80),
                (0.84, 0.19, 0.19),
                "Unauthentic",
            )
        } else {
            (
                (0.965, 0.970, 0.975),
                (0.885, 0.900, 0.920),
                (0.66, 0.70, 0.75),
                "Invalid",
            )
        };

        let x1 = x_of(segment.start_ns as i64);
        // Sequence spans leave a ~20 ms sliver between neighbours; snap the
        // chip edge to the next segment so the row reads as contiguous while
        // the label keeps the verifier's real timestamps.
        let next_start = segments
            .get(index + 1)
            .map(|next| next.start_ns)
            .filter(|next| *next > segment.end_ns);
        // A failed sequence stops where verification failed: its span runs to
        // the next sequence, so the chip keeps the width of its neighbours.
        let visual_end = match next_start {
            Some(next) if !segment.verified || next - segment.end_ns < SEQUENCE_GAP_NS => next,
            _ => segment.end_ns,
        };
        // The verifier runs ahead of the audio the playhead has reached, so a
        // fresh verdict covers a stretch that has not been heard yet. Defer the
        // whole chip until its right edge is due: clipping it at the head made
        // the last chip grow on every redraw.
        if !chip_due(visual_end, position_ns) {
            continue;
        }
        let x2 = x_of(visual_end as i64);
        let (x1, x2) = if x2 < x1 { (x2, x1) } else { (x1, x2) };

        let glow = glow_alpha(glows, segment.end_ns);

        draw_chip(
            cr,
            x1,
            x2,
            top,
            height,
            background,
            border,
            &format!(
                "{} - {}",
                fmt_time_cs(segment.start_ns),
                fmt_time_cs(if segment.verified {
                    segment.end_ns
                } else {
                    visual_end
                })
            ),
            status,
            status_color,
            true,
            glow,
        );
    }

    let _ = cr.restore();
}

#[allow(clippy::too_many_arguments)]
fn draw_chip(
    cr: &Context,
    x1: f64,
    x2: f64,
    top: f64,
    height: f64,
    background: (f64, f64, f64),
    border: (f64, f64, f64),
    range: &str,
    status: &str,
    status_color: (f64, f64, f64),
    emphatic: bool,
    glow: f64,
) {
    let chip_width = (x2 - x1).max(2.0);
    rounded_rect(cr, x1 + 1.0, top, chip_width - 2.0, height, 6.0);
    cr.set_source_rgb(background.0, background.1, background.2);
    let _ = cr.fill();

    if glow > 0.0 {
        rounded_rect(cr, x1 + 1.0, top, chip_width - 2.0, height, 6.0);
        cr.set_source_rgba(status_color.0, status_color.1, status_color.2, 0.30 * glow);
        let _ = cr.fill();
    }

    rounded_rect(cr, x1 + 1.0, top, chip_width - 2.0, height, 6.0);
    cr.set_source_rgb(border.0, border.1, border.2);
    cr.set_line_width(1.0);
    let _ = cr.stroke();

    let _ = cr.save();
    cr.rectangle(x1 + 2.0, top, (chip_width - 4.0).max(0.0), height);
    let _ = cr.clip();
    cr.select_font_face("Sans", FontSlant::Normal, FontWeight::Normal);
    cr.set_font_size(9.0);
    cr.set_source_rgb(0.48, 0.53, 0.60);
    cr.move_to(x1 + 8.0, top + 14.0);
    let _ = cr.show_text(range);

    if !status.is_empty() {
        cr.select_font_face(
            "Sans",
            FontSlant::Normal,
            if emphatic {
                FontWeight::Bold
            } else {
                FontWeight::Normal
            },
        );
        cr.set_font_size(10.0);
        cr.set_source_rgb(status_color.0, status_color.1, status_color.2);
        cr.move_to(x1 + 8.0, top + 31.0);
        let _ = cr.show_text(status);
    }
    let _ = cr.restore();
}

/// Bar height fraction. Bars store the raw level, so gain and cap are applied
/// here at draw time and a slider change is previewable without losing history.
/// Gain scales the level (saturating at 1.0); cap is a ceiling on the height.
fn draw_amp(raw: f64, gain: f64, cap: f64) -> f64 {
    let level = (raw * gain).clamp(0.0, 1.0);
    level.min(cap.clamp(0.0, 1.0))
}

/// Pixel half-height of a bar: the wave band's half height, not an absolute y.
fn bar_half_height(amp: f64, wave_h: f64) -> f64 {
    amp * (wave_h / 2.0 - 3.0).max(0.0)
}

/// Keep every sample at its own pts; ordinary messages never share a
/// timestamp, so this only collapses exact duplicates.
fn push_bar(bars: &mut Vec<Bar>, pts_ns: u64, amp: f64) {
    if let Some(last) = bars.last_mut()
        && last.pts_ns == pts_ns
    {
        last.amp = last.amp.max(amp);
        return;
    }
    bars.push(Bar { pts_ns, amp });
}

/// One bar per `bar_ns` bucket, keeping the peak amp of each. Samples are
/// stored raw and in order, so this is a single pass at paint time and the
/// stored data is never re-quantised.
fn aggregate(samples: &[Bar], bar_ns: u64) -> Vec<Bar> {
    let mut buckets: Vec<Bar> = Vec::with_capacity(samples.len());
    for sample in samples {
        let bucket = sample.pts_ns / bar_ns * bar_ns;
        match buckets.last_mut() {
            Some(last) if last.pts_ns == bucket => last.amp = last.amp.max(sample.amp),
            _ => buckets.push(Bar {
                pts_ns: bucket,
                amp: sample.amp,
            }),
        }
    }
    buckets
}

fn glow_alpha(glows: &[(u64, Instant)], end_ns: u64) -> f64 {
    glows
        .iter()
        .rev()
        .find(|(key, _)| *key == end_ns)
        .map(|(_, at)| 1.0 - (at.elapsed().as_secs_f64() * 1000.0 / GLOW_MS))
        .unwrap_or(0.0)
        .clamp(0.0, 1.0)
}

fn rounded_rect(cr: &Context, x: f64, y: f64, width: f64, height: f64, radius: f64) {
    let radius = radius.min(width / 2.0).min(height / 2.0);
    cr.new_sub_path();
    cr.arc(x + width - radius, y + radius, radius, -FRAC_PI_2, 0.0);
    cr.arc(
        x + width - radius,
        y + height - radius,
        radius,
        0.0,
        FRAC_PI_2,
    );
    cr.arc(x + radius, y + height - radius, radius, FRAC_PI_2, PI);
    cr.arc(x + radius, y + radius, radius, PI, 3.0 * FRAC_PI_2);
    cr.close_path();
}

fn draw_relative_ruler(
    cr: &Context,
    width: f64,
    position: i64,
    window_start: i64,
    span_ns: i64,
    auth_x: f64,
    known_seq_ns: Option<u64>,
    playback_x: f64,
) {
    let x_of = |ns: i64| ((ns - window_start) as f64 / span_ns as f64) * width;
    let line_y = RULER_LINE_Y;

    cr.set_source_rgba(0.78, 0.82, 0.87, 0.7);
    cr.set_line_width(1.0);
    cr.move_to(0.0, line_y);
    cr.line_to(width, line_y);
    let _ = cr.stroke();

    cr.select_font_face("Sans", FontSlant::Normal, FontWeight::Normal);
    cr.set_font_size(9.0);

    // Head marker label: fixed `-seq_ns` text, only once the real sequence
    // length is known. Grid labels that would touch it or the playhead "0"
    // label are dropped, not shifted, so nothing overlaps.
    let lag = known_seq_ns.filter(|_| !DISABLE_AUTH_HEAD).map(|seq_ns| {
        let text = lag_label(seq_ns);
        let width_px = text.len() as f64 * 5.0;
        let x = (auth_x - width_px / 2.0).clamp(0.0, (width - width_px).max(0.0));
        (text, x, width_px)
    });
    let zero_width = 5.0;
    let zero_x = (playback_x - zero_width / 2.0).clamp(0.0, (width - zero_width).max(0.0));
    // Only a real overlap hides a grid label: the -2s tick sits close to the
    // playhead by design and must stay visible.
    let clear_of_markers = |lx: f64, lw: f64| {
        let clear_of_zero = lx + lw + 4.0 <= zero_x || zero_x + zero_width + 4.0 <= lx;
        let clear_of_lag = lag
            .as_ref()
            .is_none_or(|(_, mx, mw)| lx + lw + 4.0 <= *mx || *mx + *mw + 4.0 <= lx);
        clear_of_zero && clear_of_lag
    };

    let step = AXIS_STEP_NS as i64;
    let mut k = 0i64;
    while k * step <= span_ns - 2 * TRAIL_NS as i64 {
        let rel = -k * step;
        let x = x_of(position + rel);
        if (0.0..=width).contains(&x) {
            let is_playback = rel == 0;
            let color = if is_playback {
                PLAYBACK_COLOR
            } else {
                (0.62, 0.66, 0.72)
            };
            cr.set_source_rgb(color.0, color.1, color.2);
            cr.move_to(x, line_y);
            cr.line_to(x, line_y + 4.0);
            let _ = cr.stroke();

            let label = if is_playback {
                "0".to_string()
            } else {
                format!("-{}s", -rel / 1_000_000_000)
            };
            let label_width = label.len() as f64 * 5.0;
            let lx = (x - label_width / 2.0).clamp(0.0, (width - label_width).max(0.0));
            if is_playback || clear_of_markers(lx, label_width) {
                cr.move_to(lx, 11.0);
                let _ = cr.show_text(&label);
            }
        }
        k += 1;
    }

    // Authentication head marker on the relative ruler; it only appears once
    // the verifier has reported the fixed sequence length.
    cr.set_source_rgb(AUTH_COLOR.0, AUTH_COLOR.1, AUTH_COLOR.2);
    if let Some((text, x, _)) = &lag
        && !DISABLE_AUTH_HEAD
    {
        cr.move_to(*x, 11.0);
        let _ = cr.show_text(text);
        cr.arc(auth_x, line_y - 2.0, 3.0, 0.0, std::f64::consts::TAU);
        let _ = cr.fill();
    }

    // Playback head is 0 on this ruler.
    cr.set_source_rgb(PLAYBACK_COLOR.0, PLAYBACK_COLOR.1, PLAYBACK_COLOR.2);
    cr.arc(playback_x, line_y - 2.0, 2.5, 0.0, std::f64::consts::TAU);
    let _ = cr.fill();
}

#[cfg(test)]
mod tests {
    use super::{
        Bar, Segment, aggregate, bar_half_height, chip_due, draw_amp, green_end_ns, head_ns,
        lag_label, orphan_span, push_bar, seq_len, verified_end_ns,
    };

    fn segment(start_ns: u64, end_ns: u64) -> Segment {
        Segment {
            start_ns,
            end_ns,
            verified: true,
            tampered: false,
            unverifiable: false,
        }
    }

    fn tampered(start_ns: u64, end_ns: u64) -> Segment {
        Segment {
            start_ns,
            end_ns,
            verified: false,
            tampered: true,
            unverifiable: false,
        }
    }

    #[test]
    fn sequence_length_is_the_longest_span() {
        assert_eq!(seq_len(&[]), None);
        // A zero-width span is not a usable length.
        assert_eq!(seq_len(&[segment(1_000_000_000, 1_000_000_000)]), None);
        // A partial trailing span must not shrink the nominal length.
        assert_eq!(
            seq_len(&[
                segment(0, 618_000_000),
                segment(640_000_000, 1_258_000_000),
                segment(5_760_000_000, 5_994_000_000)
            ]),
            Some(618_000_000)
        );
    }

    #[test]
    fn orphan_span_prefers_the_verifier_start() {
        // The verifier's start is authoritative even when the pass landed later.
        assert_eq!(
            orphan_span(Some(21_994_000_000), 22_000_000_000, 23_040_000_000),
            Some((21_994_000_000, 23_040_000_000))
        );
        // Older verifiers carry no span: fall back to the pass start.
        assert_eq!(
            orphan_span(None, 22_000_000_000, 23_040_000_000),
            Some((22_000_000_000, 23_040_000_000))
        );
        // Empty fragments are not drawn.
        assert_eq!(orphan_span(Some(5), 0, 5), None);
    }

    #[test]
    fn chip_is_deferred_until_the_playhead_reaches_its_end() {
        // A verdict that ends ahead of the playhead is not drawn yet.
        assert!(!chip_due(2_000, 1_999));
        // It appears exactly when the playhead reaches its right edge.
        assert!(chip_due(2_000, 2_000));
        assert!(chip_due(2_000, 3_000));
    }

    #[test]
    fn lag_label_switches_precision_at_one_second() {
        assert_eq!(lag_label(618_000_000), "-0.6s");
        assert_eq!(lag_label(2_000_000_000), "-2s");
        assert_eq!(lag_label(1_500_000_000), "-1s");
    }

    #[test]
    fn head_is_one_sequence_behind_the_playhead() {
        let segments = [
            segment(0, 618_000_000),
            segment(640_000_000, 1_258_000_000),
            segment(1_280_000_000, 1_898_000_000),
        ];
        let seq_ns = seq_len(&segments).unwrap();
        assert_eq!(seq_ns, 618_000_000);

        // Continuous from zero, clamped before the first sequence completes.
        assert_eq!(head_ns(0, seq_ns), 0);
        assert_eq!(head_ns(300_000_000, seq_ns), 0);
        assert_eq!(head_ns(3_151_000_000, seq_ns), 2_533_000_000);
        assert_eq!(head_ns(4_900_000_000, seq_ns), 4_282_000_000);

        // Measured arrival: playhead = end + latency, one sequence after its
        // end, so the head lands exactly on the newest verified chip's edge.
        let position = 1_898_000_000 + 618_000_000;
        assert_eq!(head_ns(position, seq_ns), verified_end_ns(&segments));

        // The reported frontier advances even when a sequence fails; the
        // verdict colour carries the failure.
        let with_bad = [
            segments[0],
            segments[1],
            tampered(1_280_000_000, 1_898_000_000),
        ];
        assert_eq!(verified_end_ns(&with_bad), 1_898_000_000);
    }

    #[test]
    fn green_bar_end_stops_where_level_bars_stop() {
        let segments = [segment(0, 618_000_000)];
        let bars: Vec<Bar> = (0..5)
            .map(|i| Bar {
                pts_ns: i * 100_000_000,
                amp: 0.5,
            })
            .collect();
        // Bars cover 0..500ms of a 0..618ms verdict: green ends at 500ms, not 618ms.
        assert_eq!(green_end_ns(&bars, &segments, 100_000_000), 500_000_000);
        assert_eq!(green_end_ns(&[], &segments, 100_000_000), 0);
    }

    #[test]
    fn samples_keep_their_own_pts() {
        let mut bars: Vec<Bar> = Vec::new();
        push_bar(&mut bars, 10_000_000, 0.2);
        push_bar(&mut bars, 20_000_000, 0.5);
        push_bar(&mut bars, 20_000_000, 0.7);
        assert_eq!(bars.len(), 2);
        assert_eq!(bars[0].pts_ns, 10_000_000);
        assert_eq!(bars[0].amp, 0.2);
        assert_eq!(bars[1].pts_ns, 20_000_000);
        assert_eq!(bars[1].amp, 0.7);
    }

    #[test]
    fn draw_aggregates_into_aligned_buckets_keeping_peaks() {
        let samples = vec![
            Bar {
                pts_ns: 3_000_000,
                amp: 0.2,
            },
            Bar {
                pts_ns: 7_000_000,
                amp: 0.8,
            },
            Bar {
                pts_ns: 12_000_000,
                amp: 0.4,
            },
        ];
        let bars = aggregate(&samples, 10_000_000);
        assert_eq!(bars.len(), 2);
        assert_eq!(bars[0].pts_ns, 0);
        assert_eq!(bars[0].amp, 0.8);
        assert_eq!(bars[1].pts_ns, 10_000_000);
        assert_eq!(bars[1].amp, 0.4);
        assert!(bars.iter().all(|bar| bar.pts_ns % 10_000_000 == 0));
    }

    /// The same raw samples must land at the same time under any width: each
    /// sample stays inside a bucket that starts at or before it and within one
    /// bucket of it, so nothing drifts left when the width changes.
    #[test]
    fn widths_only_regroup_samples_without_moving_them() {
        let samples = vec![
            Bar {
                pts_ns: 3_000_000,
                amp: 0.2,
            },
            Bar {
                pts_ns: 17_000_000,
                amp: 0.9,
            },
            Bar {
                pts_ns: 31_000_000,
                amp: 0.5,
            },
        ];

        for width in [5_000_000, 10_000_000, 40_000_000] {
            let bars = aggregate(&samples, width);
            for sample in &samples {
                let bucket = bars
                    .iter()
                    .find(|bar| sample.pts_ns >= bar.pts_ns && sample.pts_ns < bar.pts_ns + width)
                    .expect("every sample owns a bucket");
                assert_eq!(bucket.pts_ns % width, 0);
                assert_eq!(bucket.pts_ns, sample.pts_ns / width * width);
            }
            assert!(
                bars.windows(2)
                    .all(|pair| pair[0].pts_ns + width <= pair[1].pts_ns)
            );
        }
    }

    #[test]
    fn bar_height_uses_the_wave_half_height() {
        assert_eq!(bar_half_height(1.0, 100.0), 47.0);
        assert_eq!(bar_half_height(0.6, 100.0), 28.2);
        assert_eq!(bar_half_height(0.0, 100.0), 0.0);
    }

    #[test]
    fn cap_is_a_ceiling_not_a_scale() {
        assert_eq!(draw_amp(1.0, 1.0, 0.0), 0.0);
        assert_eq!(draw_amp(1.0, 1.0, 1.0), 1.0);
        // Taller than the cap: truncated.
        assert_eq!(draw_amp(1.0, 1.0, 0.5), 0.5);
        // Below the cap: untouched.
        assert_eq!(draw_amp(0.2, 1.0, 0.5), 0.2);
        // Gain above 1 saturates at 1.0 before the ceiling applies.
        assert_eq!(draw_amp(1.0, 10.0, 0.6), 0.6);
        assert_eq!(draw_amp(0.05, 2.0, 1.0), 0.1);
    }
}

fn verdict_at(segments: &[Segment], pts_ns: u64) -> Option<bool> {
    segments
        .iter()
        .find(|segment| pts_ns >= segment.start_ns && pts_ns < segment.end_ns)
        .and_then(|segment| {
            if segment.verified {
                Some(true)
            } else if segment.tampered {
                Some(false)
            } else {
                None
            }
        })
}

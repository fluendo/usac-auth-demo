use anyhow::{Context, Result};
use gdk::prelude::*;
use gst::prelude::*;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::gst::fakeauth::{self, TamperState};
use crate::gst::messages::{SegmentResult, Stream};

pub enum PlayerEvent {
    Segment(SegmentResult),
    Level {
        pts_ns: u64,
        rms: f64,
    },
    Prerolled {
        has_video: bool,
        duration: Option<gst::ClockTime>,
    },
    Eos,
    Error(String),
}

pub struct Player {
    pipeline: gst::Pipeline,
    playbin: Option<gst::Element>,
    video_sink: gst::Element,
    volume: gst::Element,
    audio_sink: gst::Element,
    audio_pad: Option<gst::Pad>,
    video_seen: Arc<AtomicBool>,
    tamper: TamperState,
    live: bool,
}

impl Player {
    pub fn new_file(path: &Path, tamper: TamperState) -> Result<Self> {
        anyhow::ensure!(path.is_file(), "{} is not a file", path.display());

        let playbin = gst::ElementFactory::make("playbin3")
            .build()
            .context("playbin3 is not available")?;
        let uri = gst::glib::filename_to_uri(path, None)
            .with_context(|| format!("building uri for {}", path.display()))?;
        playbin.set_property("uri", uri.as_str());

        let (audio_bin, audio_pad, volume, audio_sink) = build_audio_bin(tamper.clone())?;
        playbin.set_property("audio-sink", &audio_bin);

        let video_sink = gst::ElementFactory::make("gtk4paintablesink")
            .build()
            .context("gtk4paintablesink is not available (gst-plugin-gtk4)")?;
        playbin.set_property("video-sink", &video_sink);

        let video_seen = Arc::new(AtomicBool::new(false));
        if let Some(pad) = video_sink.static_pad("sink") {
            fakeauth::attach(&pad, Stream::Video, TamperState::default());
            watch_video(&pad, video_seen.clone());
        } else {
            gst::warning!(crate::categories::USAC, "video sink has no sink pad");
        }

        let pipeline = gst::Pipeline::new();
        pipeline.add(&playbin)?;

        Ok(Self {
            pipeline,
            playbin: Some(playbin),
            video_sink,
            volume,
            audio_sink,
            audio_pad: Some(audio_pad),
            video_seen,
            tamper,
            live: false,
        })
    }

    pub fn new_live(device: &str, audio_device: &str, tamper: TamperState) -> Result<Self> {
        let pipeline = gst::Pipeline::new();

        let v4l2src = make("v4l2src")?;
        v4l2src.set_property("device", device);
        let decode = make("decodebin")?;
        let videoconvert = make("videoconvert")?;
        let video_sink = make("gtk4paintablesink")?;

        let audio_src = make("pulsesrc")?;
        audio_src.set_property("device", audio_device);
        let (identity, audio_chain, middle, volume, audio_sink) = build_audio_chain()?;

        for element in [&v4l2src, &decode, &videoconvert, &video_sink, &audio_src] {
            pipeline.add(element)?;
        }
        pipeline.add(&identity)?;
        for element in &audio_chain {
            pipeline.add(element)?;
        }
        pipeline.add(&audio_sink)?;

        gst::Element::link_many([&v4l2src, &decode])?;
        gst::Element::link_many([&audio_src, &identity])?;
        gst::Element::link_many([
            &identity,
            &middle[0],
            &middle[1],
            &middle[2],
            &volume,
            &audio_sink,
        ])?;

        let convert = videoconvert.clone();
        decode.connect_pad_added(move |_, pad| {
            let is_video = pad
                .current_caps()
                .map(|caps| caps.to_string().starts_with("video/"))
                .unwrap_or(false);
            if is_video && let Some(sink) = convert.static_pad("sink") {
                let _ = pad.link(&sink);
            }
        });
        gst::Element::link_many([&videoconvert, &video_sink])?;

        let audio_pad = identity.static_pad("sink").context("audio identity pad")?;
        fakeauth::attach(&audio_pad, Stream::Audio, tamper.clone());
        if let Some(pad) = video_sink.static_pad("sink") {
            fakeauth::attach(&pad, Stream::Video, TamperState::default());
        }

        Ok(Self {
            pipeline,
            playbin: None,
            video_sink,
            volume,
            audio_sink: audio_sink.clone(),
            audio_pad: Some(audio_pad),
            video_seen: Arc::new(AtomicBool::new(true)),
            tamper,
            live: true,
        })
    }

    pub fn paintable(&self) -> Option<gdk::Paintable> {
        self.video_sink
            .property::<Option<gdk::Paintable>>("paintable")
    }

    pub fn play(&self) -> Result<()> {
        self.pipeline.set_state(gst::State::Playing)?;
        Ok(())
    }

    pub fn pause(&self) -> Result<()> {
        self.pipeline.set_state(gst::State::Paused)?;
        Ok(())
    }

    pub fn is_playing(&self) -> bool {
        self.pipeline.current_state() == gst::State::Playing
    }

    pub fn is_live(&self) -> bool {
        self.live
    }

    pub fn position(&self) -> Option<gst::ClockTime> {
        self.playbin.as_ref()?.query_position::<gst::ClockTime>()
    }

    pub fn duration(&self) -> Option<gst::ClockTime> {
        self.playbin.as_ref()?.query_duration::<gst::ClockTime>()
    }

    pub fn seek(&self, secs: f64) -> Result<()> {
        let Some(playbin) = &self.playbin else {
            return Ok(());
        };
        let target = gst::ClockTime::from_seconds_f64(secs.max(0.0));
        let position = self
            .duration()
            .map_or(target, |duration| target.min(duration));
        playbin.seek_simple(gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE, position)?;
        Ok(())
    }

    pub fn set_volume(&self, volume: f64) {
        self.volume.set_property("volume", volume.clamp(0.0, 1.0));
    }

    pub fn set_mute(&self, mute: bool) {
        if self.audio_sink.find_property("mute").is_some() {
            self.audio_sink.set_property("mute", mute);
        }
    }

    pub fn set_tamper(&self, on: bool) {
        self.tamper.set(on);
    }

    pub fn audio_rate(&self) -> Option<u32> {
        let caps = self.audio_pad.as_ref()?.current_caps()?;
        caps.structure(0)
            .and_then(|st| st.get::<i32>("rate").ok())
            .map(|rate| rate as u32)
    }

    pub fn video_size(&self) -> Option<(i32, i32)> {
        let paintable = self.paintable()?;
        let (width, height) = (paintable.intrinsic_width(), paintable.intrinsic_height());
        (width > 0 && height > 0).then_some((width, height))
    }

    pub fn pop_events(&self) -> Vec<PlayerEvent> {
        let mut events = Vec::new();
        let Some(bus) = self.pipeline.bus() else {
            return events;
        };

        while let Some(message) = bus.pop() {
            match message.view() {
                gst::MessageView::Eos(..) => events.push(PlayerEvent::Eos),
                gst::MessageView::Error(err) => events.push(PlayerEvent::Error(format!(
                    "{} ({})",
                    err.error(),
                    err.debug().unwrap_or_default()
                ))),
                gst::MessageView::AsyncDone(..) => {
                    if let Some(playbin) = &self.playbin {
                        events.push(PlayerEvent::Prerolled {
                            has_video: self.video_seen.load(Ordering::SeqCst),
                            duration: playbin.query_duration::<gst::ClockTime>(),
                        });
                    }
                }
                gst::MessageView::Element(element) => {
                    let Some(st) = element.structure().map(|st| st.to_owned()) else {
                        continue;
                    };
                    if let Some(segment) = SegmentResult::from_structure(&st) {
                        events.push(PlayerEvent::Segment(segment));
                    } else if st.name() == "level"
                        && let Some(rms) = st.get::<gst::glib::ValueArray>("rms").ok()
                        && let Some(db) = rms.get(0).and_then(|value| value.get::<f64>().ok())
                    {
                        events.push(PlayerEvent::Level {
                            pts_ns: st.get::<u64>("timestamp").unwrap_or(0),
                            rms: db,
                        });
                    }
                }
                _ => (),
            }
        }

        events
    }

    pub fn stop(&self) {
        let _ = self.pipeline.set_state(gst::State::Null);
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop();
    }
}

fn watch_video(pad: &gst::Pad, seen: Arc<AtomicBool>) {
    pad.add_probe(gst::PadProbeType::BUFFER, move |_, _| {
        seen.store(true, Ordering::SeqCst);
        gst::PadProbeReturn::Ok
    });
}

fn make(name: &str) -> Result<gst::Element> {
    gst::ElementFactory::make(name)
        .build()
        .with_context(|| format!("{name} is not available"))
}

fn make_level() -> Result<gst::Element> {
    let level = make("level")?;
    level.set_property("interval", 16_666_667u64);
    level.set_property("post-messages", true);
    Ok(level)
}

/// Audio sink bin used by playbin3: probe point -> conversion -> level -> volume -> sink.
///
/// The volume element sits after `level` so the volume bar never changes the
/// visualization, as required by the demo.
fn build_audio_bin(
    tamper: TamperState,
) -> Result<(gst::Bin, gst::Pad, gst::Element, gst::Element)> {
    let (identity, chain, middle, volume, sink) = build_audio_chain()?;

    let bin = gst::Bin::new();
    for element in std::iter::once(&identity).chain(&chain) {
        bin.add(element)?;
    }
    bin.add(&sink)?;

    gst::Element::link_many([
        &identity, &middle[0], &middle[1], &middle[2], &volume, &sink,
    ])?;

    let sink_pad = identity
        .static_pad("sink")
        .context("audio identity sink pad")?;
    fakeauth::attach(&sink_pad, Stream::Audio, tamper);
    let ghost = gst::GhostPad::with_target(&sink_pad)?;
    bin.add_pad(&ghost)?;

    Ok((bin, sink_pad, volume, sink))
}

/// Returns (identity probe point, all chain elements, conversion/level trio, volume, sink).
#[allow(clippy::type_complexity)]
fn build_audio_chain() -> Result<(
    gst::Element,
    Vec<gst::Element>,
    [gst::Element; 3],
    gst::Element,
    gst::Element,
)> {
    let identity = gst::ElementFactory::make("identity")
        .name("fakeaudiomediaauthverifier")
        .build()
        .context("identity is not available")?;
    let convert = make("audioconvert")?;
    let resample = make("audioresample")?;
    let level = make_level()?;
    let volume = make("volume")?;
    let sink = make("pulsesink")?;

    let chain = vec![
        convert.clone(),
        resample.clone(),
        level.clone(),
        volume.clone(),
    ];

    Ok((identity, chain, [convert, resample, level], volume, sink))
}

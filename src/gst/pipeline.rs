use anyhow::{Context, Result};
use gdk::prelude::*;
use gst::prelude::*;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::gst::tamper::{self, TamperState};
use crate::{AUTH, USAC};

const AUDIO_VERIFIER: &str = "audiomediaauthverifier";
const VIDEO_VERIFIER: &str = "dscverifier";

const FILE_PIPELINE: &str = r#"
    filesrc name=src
        ! qtdemux name=demux
    demux.video_0
        ! queue max-size-buffers=0 max-size-bytes=0 max-size-time=2000000000
        ! h265parse
        ! video/x-h265,alignment=au
        ! dscverifier name=dscverifier
        ! avdec_h265
        ! videoconvert
        ! gtk4paintablesink name=video_sink
    demux.audio_0
        ! queue max-size-buffers=0 max-size-bytes=0 max-size-time=0
        ! audiomediaauthverifier name=audiomediaauthverifier
        ! fdkaacdec
        ! audioconvert name=audio_convert
        ! audioresample
        ! level name=audio_level interval=16666667 post-messages=true
        ! volume name=volume
        ! pulsesink name=audio_sink
"#;

const LIVE_PIPELINE: &str = r#"
    v4l2src name=camera
        ! decodebin
        ! videoconvert
        ! gtk4paintablesink name=video_sink
    pulsesrc name=audio_src
        ! audioconvert name=audio_convert
        ! audioresample
        ! level name=audio_level interval=16666667 post-messages=true
        ! volume name=volume
        ! pulsesink name=audio_sink
"#;

/// Bus messages posted by `audiomediaauthverifier` (gst-plugin-audiomediaauth).
const AUDIO_VERIFICATION: &str = "audiomediaauth-verification-result";
const AUDIO_C2PA_VERIFICATION: &str = "audiomediaauth-c2pa-verification-result";

/// Bus messages posted by `dscverifier` (gst-plugin-dsc).
const DSC_VERIFICATION: &str = "dsc-verification-result";
const DSC_C2PA_VERIFICATION: &str = "dsc-c2pa-verification-result";

pub enum PipelineEvent {
    AudioUuid(gst::Structure),
    Audio(gst::Structure),
    Video(gst::Structure),
    Level(gst::Structure),
    Prerolled {
        has_video: bool,
        duration: Option<gst::ClockTime>,
    },
    Eos,
    Error(String),
}

pub struct Pipeline {
    pipeline: gst::Pipeline,
    video_sink: gst::Element,
    volume: gst::Element,
    audio_sink: gst::Element,
    audio_pad: Option<gst::Pad>,
    video_seen: Arc<AtomicBool>,
    /// Frames delivered to the video sink, for the real presented fps.
    video_rate: Arc<Mutex<VideoRate>>,
    live: bool,
    /// Target of the last flushing seek, reported until the pipeline catches up.
    seek_target: Mutex<Option<gst::ClockTime>>,
    /// Play requested before the pipeline could preroll; the transition to
    /// PLAYING happens once preroll completes or a branch is attached.
    wants_playing: Arc<AtomicBool>,
    prerolled: AtomicBool,
}

impl Pipeline {
    /// Fixed `filesrc ! qtdemux` pipeline with H.265 video and USAC audio.
    ///
    /// playbin3 is not used: its `audio-filter`/`video-filter` sit after the
    /// decoder, while the verifiers need the compressed bitstream.
    pub fn new_file(path: &Path, tamper: TamperState, certs: &Path) -> Result<Self> {
        tamper.reset_pass();
        anyhow::ensure!(path.is_file(), "{} is not a file", path.display());

        let pipeline = build(FILE_PIPELINE)?;
        pipeline
            .by_name("src")
            .context("filesrc missing from pipeline")?
            .set_property("location", path.to_string_lossy().as_ref());

        let audio_verifier = setup_verifier(&pipeline, AUDIO_VERIFIER, certs)?;
        setup_verifier(&pipeline, VIDEO_VERIFIER, certs)?;
        // Tamper point: before the verifier, so the signature check fails.
        let verifier_sink = audio_verifier
            .static_pad("sink")
            .context("verifier sink pad")?;
        tamper::attach_tamper(&verifier_sink, tamper);

        let video_sink = pipeline
            .by_name("video_sink")
            .context("video_sink missing from pipeline")?;
        let volume = pipeline
            .by_name("volume")
            .context("volume missing from pipeline")?;
        let audio_sink = pipeline
            .by_name("audio_sink")
            .context("audio_sink missing from pipeline")?;
        let audio_pad = pipeline
            .by_name("audio_convert")
            .context("audio_convert missing from pipeline")?
            .static_pad("src");

        let video_seen = Arc::new(AtomicBool::new(false));
        let video_rate = Arc::new(Mutex::new(VideoRate::default()));
        if let Some(pad) = video_sink.static_pad("sink") {
            watch_video(&pad, video_seen.clone(), video_rate.clone());
        }

        gst::info!(
            AUTH,
            "usac-auth: file -> filesrc ! qtdemux, audio ! queue ! {AUDIO_VERIFIER} ! fdkaacdec, \
             video ! queue ! h265parse ! {VIDEO_VERIFIER} ! avdec_h265 ! videoconvert"
        );

        pipeline.set_state(gst::State::Paused)?;

        Ok(Self {
            pipeline,
            video_sink,
            volume,
            audio_sink,
            audio_pad,
            video_seen,
            video_rate,
            live: false,
            seek_target: Mutex::new(None),
            wants_playing: Arc::new(AtomicBool::new(false)),
            prerolled: AtomicBool::new(false),
        })
    }

    /// Live debug mode: no verifiers, verdicts stay undefined.
    pub fn new_live(device: &str, audio_device: &str) -> Result<Self> {
        let pipeline = build(LIVE_PIPELINE)?;
        pipeline
            .by_name("camera")
            .context("camera missing from pipeline")?
            .set_property("device", device);
        pipeline
            .by_name("audio_src")
            .context("audio_src missing from pipeline")?
            .set_property("device", audio_device);

        let video_sink = pipeline
            .by_name("video_sink")
            .context("video_sink missing from pipeline")?;
        let volume = pipeline
            .by_name("volume")
            .context("volume missing from pipeline")?;
        let audio_sink = pipeline
            .by_name("audio_sink")
            .context("audio_sink missing from pipeline")?;
        let audio_pad = pipeline
            .by_name("audio_convert")
            .context("audio_convert missing from pipeline")?
            .static_pad("src");

        let video_rate = Arc::new(Mutex::new(VideoRate::default()));
        if let Some(pad) = video_sink.static_pad("sink") {
            watch_video(&pad, Arc::new(AtomicBool::new(true)), video_rate.clone());
        }

        pipeline.set_state(gst::State::Paused)?;

        Ok(Self {
            pipeline,
            video_sink,
            volume,
            audio_sink,
            audio_pad,
            video_seen: Arc::new(AtomicBool::new(true)),
            video_rate,
            live: true,
            seek_target: Mutex::new(None),
            wants_playing: Arc::new(AtomicBool::new(false)),
            prerolled: AtomicBool::new(false),
        })
    }

    pub fn paintable(&self) -> Option<gdk::Paintable> {
        self.video_sink
            .property::<Option<gdk::Paintable>>("paintable")
    }

    /// Ask for playback. The pipeline only leaves PAUSED once it has prerolled,
    /// otherwise pads added during the async state change stall it.
    pub fn play(&self) -> Result<()> {
        self.wants_playing.store(true, Ordering::SeqCst);
        if self.prerolled.load(Ordering::SeqCst) {
            self.pipeline.set_state(gst::State::Playing)?;
        } else {
            gst::info!(
                AUTH,
                "usac-auth: play requested before preroll, starting on async-done (state={})",
                self.state()
            );
        }
        Ok(())
    }

    pub fn pause(&self) -> Result<()> {
        self.wants_playing.store(false, Ordering::SeqCst);
        self.pipeline.set_state(gst::State::Paused)?;
        Ok(())
    }

    /// Current/pending pipeline state, for the status log.
    pub fn state(&self) -> String {
        format!(
            "{}/{}",
            self.pipeline.current_state(),
            self.pipeline.pending_state()
        )
    }

    pub fn is_playing(&self) -> bool {
        // Paused with PLAYING pending is still the async transition to playing;
        // reporting it as paused makes the UI flicker on start and resume.
        matches!(self.pipeline.current_state(), gst::State::Playing)
            || (matches!(self.pipeline.current_state(), gst::State::Paused)
                && matches!(self.pipeline.pending_state(), gst::State::Playing))
    }

    /// True while playback was asked for, whatever state the pipeline is in.
    pub fn wants_playing(&self) -> bool {
        self.wants_playing.load(Ordering::SeqCst)
    }

    pub fn is_live(&self) -> bool {
        self.live
    }

    pub fn position(&self) -> Option<gst::ClockTime> {
        if self.live {
            return None;
        }

        let target = *self.seek_target.lock().unwrap();
        let position = self.pipeline.query_position::<gst::ClockTime>();
        let Some(target) = target else {
            return position;
        };

        // Right after a flushing seek the sinks still report the old (or zero)
        // position until data flows again; report the target until they catch up.
        let caught_up = position.is_some_and(|position| {
            position >= target && position - target < gst::ClockTime::from_mseconds(500)
        });
        if caught_up {
            *self.seek_target.lock().unwrap() = None;
            position
        } else {
            Some(target)
        }
    }

    pub fn seek_target_ns(&self) -> Option<u64> {
        self.seek_target
            .lock()
            .unwrap()
            .map(|target| target.nseconds())
    }

    pub fn clear_seek_target(&self) {
        *self.seek_target.lock().unwrap() = None;
    }

    pub fn duration(&self) -> Option<gst::ClockTime> {
        if self.live {
            return None;
        }
        self.pipeline.query_duration()
    }

    pub fn seek(&self, secs: f64) -> Result<()> {
        let target = gst::ClockTime::from_seconds_f64(secs.max(0.0));
        let target = self
            .duration()
            .map_or(target, |duration| target.min(duration));
        self.pipeline.seek_simple(
            gst::SeekFlags::FLUSH | gst::SeekFlags::KEY_UNIT | gst::SeekFlags::SNAP_BEFORE,
            target,
        )?;
        *self.seek_target.lock().unwrap() = Some(target);
        // A flush seek can park an async pipeline in PAUSED; ask for the state
        // playback wants again.
        self.resume_wanted();
        Ok(())
    }

    /// Ask for the state playback wants. The initial transition may have
    /// completed before the branches existed, and a bin does not retry it.
    /// Re-assert the state playback wants; a flush seek can park the pipeline.
    pub fn resume_wanted(&self) {
        let target = if self.wants_playing.load(Ordering::SeqCst) {
            gst::State::Playing
        } else {
            gst::State::Paused
        };
        if let Err(error) = self.pipeline.set_state(target) {
            gst::warning!(USAC, "usac-auth: resume {target:?} failed: {error}");
        }
    }

    pub fn set_volume(&self, volume: f64) {
        self.volume.set_property("volume", volume.clamp(0.0, 1.0));
    }

    pub fn set_mute(&self, mute: bool) {
        if self.audio_sink.find_property("mute").is_some() {
            self.audio_sink.set_property("mute", mute);
        }
    }

    pub fn audio_rate(&self) -> Option<u32> {
        let caps = self.audio_pad.as_ref()?.current_caps()?;
        caps.structure(0)
            .and_then(|st| st.get::<i32>("rate").ok())
            .map(|rate| rate as u32)
    }

    /// Frames per second arriving at the video sink (not the UI redraw rate).
    pub fn video_fps(&self) -> f64 {
        self.video_rate.lock().unwrap().fps()
    }

    pub fn video_size(&self) -> Option<(i32, i32)> {
        let paintable = self.paintable()?;
        let (width, height) = (paintable.intrinsic_width(), paintable.intrinsic_height());
        (width > 0 && height > 0).then_some((width, height))
    }

    pub fn pop_events(&self) -> Vec<PipelineEvent> {
        let mut events = Vec::new();
        let Some(bus) = self.pipeline.bus() else {
            return events;
        };

        while let Some(message) = bus.pop() {
            match message.view() {
                gst::MessageView::Eos(..) => events.push(PipelineEvent::Eos),
                gst::MessageView::Error(err) => {
                    let debug = err.debug().unwrap_or_default().trim().to_string();
                    let text = if debug.is_empty() {
                        err.error().to_string()
                    } else {
                        format!("{} ({debug})", err.error())
                    };
                    events.push(PipelineEvent::Error(text));
                }
                gst::MessageView::AsyncDone(..) => {
                    let prerolled = matches!(
                        self.pipeline.current_state(),
                        gst::State::Paused | gst::State::Playing
                    );
                    self.prerolled.store(prerolled, Ordering::SeqCst);
                    let wants_playing = self.wants_playing.load(Ordering::SeqCst);
                    gst::info!(
                        AUTH,
                        "usac-auth: async-done prerolled={prerolled} wants-playing={wants_playing} state={}",
                        self.state()
                    );
                    if prerolled && wants_playing {
                        if let Err(error) = self.pipeline.set_state(gst::State::Playing) {
                            events.push(PipelineEvent::Error(format!("playing: {error}")));
                        }
                    }
                    events.push(PipelineEvent::Prerolled {
                        has_video: self.video_seen.load(Ordering::SeqCst),
                        duration: self.duration(),
                    });
                }
                gst::MessageView::Element(element) => {
                    let Some(st) = element.structure().map(|st| st.to_owned()) else {
                        continue;
                    };
                    if let Some(event) = element_event(st) {
                        events.push(event);
                    }
                }
                _ => (),
            }
        }

        events
    }

    pub fn stop(&self) {
        self.wants_playing.store(false, Ordering::SeqCst);
        self.prerolled.store(false, Ordering::SeqCst);
        let _ = self.pipeline.set_state(gst::State::Null);
    }
}

impl Drop for Pipeline {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Video frames that reached the presentation sink, as a rate over >= 1 s.
#[derive(Default)]
struct VideoRate {
    frames: u64,
    since: Option<Instant>,
    fps: f64,
}

impl VideoRate {
    fn tick(&mut self) {
        self.since.get_or_insert_with(Instant::now);
        self.frames += 1;
    }

    fn fps(&mut self) -> f64 {
        let Some(since) = self.since else {
            return 0.0;
        };
        let elapsed = since.elapsed().as_secs_f64();
        if elapsed >= 1.0 {
            self.fps = self.frames as f64 / elapsed;
            self.frames = 0;
            self.since = Some(Instant::now());
        }
        self.fps
    }
}

fn element_event(st: gst::Structure) -> Option<PipelineEvent> {
    match st.name().as_str() {
        AUDIO_VERIFICATION => Some(PipelineEvent::AudioUuid(st)),
        AUDIO_C2PA_VERIFICATION => Some(PipelineEvent::Audio(st)),
        DSC_C2PA_VERIFICATION => Some(PipelineEvent::Video(st)),
        // Signature-only video result: its C2PA sibling carries the same
        // verdict plus the manifest data.
        DSC_VERIFICATION => None,
        "level" => Some(PipelineEvent::Level(st)),
        _ => None,
    }
}

fn build(desc: &str) -> Result<gst::Pipeline> {
    gst::parse::launch(desc)?
        .downcast::<gst::Pipeline>()
        .map_err(|_| anyhow::anyhow!("Parsed pipeline description is not a pipeline"))
}

fn setup_verifier(pipeline: &gst::Pipeline, name: &str, certs: &Path) -> Result<gst::Element> {
    let element = pipeline
        .by_name(name)
        .with_context(|| format!("{name} missing from pipeline"))?;

    let trust_store = certs.to_string_lossy().into_owned();
    for property in ["trust-store-path", "key-store-path"] {
        if element.find_property(property).is_some() {
            element.set_property(property, trust_store.as_str());
        }
    }
    // A tampered demo must keep playing: report, do not fail the stream.
    for property in ["fail-on-verification-error", "fail-on-c2pa-error", "buffer"] {
        if element.find_property(property).is_some() {
            element.set_property(property, false);
        }
    }
    // The signed AUs are not decodable as-is; the local verifier patch can
    // strip the extension on the way out (patch/gst-plugins-rs/).
    if name == AUDIO_VERIFIER && element.find_property("strip-auth").is_some() {
        element.set_property("strip-auth", true);
    }

    gst::info!(
        AUTH,
        "usac-auth: {name} verifying against trust store {trust_store}"
    );
    Ok(element)
}

fn watch_video(pad: &gst::Pad, seen: Arc<AtomicBool>, rate: Arc<Mutex<VideoRate>>) {
    pad.add_probe(gst::PadProbeType::BUFFER, move |_, _| {
        seen.store(true, Ordering::SeqCst);
        rate.lock().unwrap().tick();
        gst::PadProbeReturn::Ok
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn element_event_classifies_bus_structures() {
        gst::init().unwrap();
        let audio = gst::Structure::builder(AUDIO_C2PA_VERIFICATION).build();
        assert!(matches!(
            element_event(audio),
            Some(PipelineEvent::Audio(_))
        ));
        let uid = gst::Structure::builder(AUDIO_VERIFICATION).build();
        assert!(matches!(
            element_event(uid),
            Some(PipelineEvent::AudioUuid(_))
        ));
        let video = gst::Structure::builder(DSC_C2PA_VERIFICATION).build();
        assert!(matches!(
            element_event(video),
            Some(PipelineEvent::Video(_))
        ));
        let signature = gst::Structure::builder(DSC_VERIFICATION).build();
        assert!(element_event(signature).is_none());
        let level = gst::Structure::builder("level").build();
        assert!(matches!(
            element_event(level),
            Some(PipelineEvent::Level(_))
        ));
        let unrelated = gst::Structure::builder("qtdemux-stats").build();
        assert!(element_event(unrelated).is_none());
    }

    #[test]
    fn video_rate_counts_frames_over_a_window() {
        let mut rate = VideoRate {
            frames: 0,
            since: Some(Instant::now() - Duration::from_secs(2)),
            fps: 0.0,
        };
        for _ in 0..60 {
            rate.tick();
        }
        let fps = rate.fps();
        assert!((29.0..=31.0).contains(&fps), "fps={fps}");
        assert_eq!(rate.frames, 0);
    }

    #[test]
    fn video_rate_is_zero_before_the_first_window() {
        let mut rate = VideoRate::default();
        assert_eq!(rate.fps(), 0.0);
        rate.tick();
        assert_eq!(rate.fps(), 0.0);
    }
}

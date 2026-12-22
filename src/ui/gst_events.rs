//! GStreamer bus structures and pipeline events -> UI state.
//!
//! Everything here receives raw `gst::Structure`s from the pipeline; widget
//! construction and drawing live in the sibling modules.

use crate::gst::pipeline::PipelineEvent;
use crate::ui::app::PlayerUi;
use crate::ui::panes::timeline::fmt_time;
use crate::{AUTH, USAC};

pub(super) fn handle_event(ui: &PlayerUi, event: PipelineEvent) {
    match event {
        PipelineEvent::AudioUuid(st) => {
            let uid = first_field(&st, &["content-uuid", "content-uid"]);
            if !uid.is_empty() {
                ui.authenticity.show_audio_uid(&uid);
            }
        }
        PipelineEvent::Audio(st) => update_audio(ui, &st),
        PipelineEvent::Video(st) => update_video(ui, &st),
        PipelineEvent::Level(st) => update_level(ui, &st),
        PipelineEvent::Prerolled {
            has_video,
            duration,
        } => {
            let file_open = ui.current_path.borrow().is_some();
            if !has_video && file_open {
                ui.close_pipeline();
                ui.source
                    .set_error("This file has no video stream. Pick a video file.");
                *ui.current_path.borrow_mut() = None;
                return;
            }
            if let Some(duration) = duration {
                ui.set_duration(duration.nseconds());
            }
            ui.meta_dirty.set(true);
        }
        PipelineEvent::Eos => {
            let live = ui
                .pipeline
                .borrow()
                .as_ref()
                .map(|pipeline| pipeline.is_live())
                .unwrap_or(false);
            if live {
                gst::info!(USAC, "end of stream");
                ui.set_playing(false);
                return;
            }

            // Loop by reopening: a fresh pipeline restarts the verifiers
            // and the video sink, which a seek does not. autoplay, volume,
            // mute and tamper are reapplied by attach_pipeline.
            let path = ui.current_path.borrow().clone();
            match path {
                Some(path) => {
                    gst::info!(USAC, "end of stream, reopening {}", path.display());
                    ui.reset_timeline();
                    ui.open_file(path, true);
                }
                None => {
                    gst::info!(USAC, "end of stream");
                    ui.set_playing(false);
                }
            }
        }
        PipelineEvent::Error(err) => {
            gst::error!(USAC, "playback error: {err}");
            ui.close_pipeline();
            *ui.current_path.borrow_mut() = None;
            ui.timeline.forget_seq();
            ui.player.current.set_text("00:00");
            let message = if err.contains("not-negotiated") || err.contains("only USAC (42)") {
                "Unsupported media: this demo only plays H.265 video with USAC audio".to_string()
            } else {
                err
            };
            ui.source.set_error(&message);
        }
    }
}

fn update_audio(ui: &PlayerUi, st: &gst::Structure) {
    // The verifier runs ahead of the audio the playhead has reached. Hold the
    // verdict until the playhead gets to its end, so a chip never covers a
    // stretch the listener has not heard yet. The verdict itself still arrives
    // when the verifier finishes the sequence; only its use is deferred.
    if let Ok(end_ns) = st.get::<u64>("end-pts")
        && end_ns > ui.playhead.position_ns()
    {
        ui.pending_audio
            .borrow_mut()
            .push_back((end_ns, st.clone()));
        return;
    }
    apply_audio(ui, st);
}

pub(super) fn apply_audio(ui: &PlayerUi, st: &gst::Structure) {
    ui.meta_dirty.set(true);

    let status = str_field(st, "mediaauth-status");
    let c2pa_status = str_field(st, "c2pa-status");
    let verified = matches!(status.as_str(), "valid" | "ok");
    let invalid = matches!(status.as_str(), "invalid" | "bad" | "fail");
    let unverifiable = matches!(status.as_str(), "unverifiable" | "no-auth");
    // A failed USAC signature is tampering when the C2PA side does not
    // explain the failure (no manifest, or the media hash mismatches).
    let tampered = invalid
        && matches!(
            c2pa_status.as_str(),
            "valid" | "not-present" | "c2pa-valid-hash-mismatch"
        );

    // The verifier reports access units with no sequence open: the fragment a
    // keyframe seek leaves behind. The patched verifier reports its start-pts
    // and a status of its own; an older one only flags it invalid without a
    // span, so fall back to the pass start.
    if unverifiable {
        let start = st.get::<u64>("start-pts").ok();
        gst::debug!(
            USAC,
            "orphan notice at {} ms{}",
            start
                .map(|ns| ns / 1_000_000)
                .unwrap_or_else(|| ui.playhead.position_ns() / 1_000_000),
            if start.is_some() {
                ""
            } else {
                " (no span, using the pass start)"
            }
        );
        ui.timeline.note_orphan(start);
    } else if invalid && st.get::<u64>("start-pts").is_err() {
        gst::debug!(
            USAC,
            "orphan notice at playhead {} ms (no span, using the pass start)",
            ui.playhead.position_ns() / 1_000_000
        );
        ui.timeline.note_orphan(None);
    }

    let mut note = String::new();
    if let (Ok(start_ns), Ok(end_ns)) = (st.get::<u64>("start-pts"), st.get::<u64>("end-pts"))
        && end_ns > start_ns
    {
        // A verdict can be posted after the pass that produced it was replaced
        // (loop restart, seek). Drop anything that does not belong to the
        // current pass instead of adding stale spans.
        let now = ui
            .animated_position_ns()
            .unwrap_or_else(|| ui.playhead.position_ns());
        if end_ns.saturating_add(250_000_000) < now {
            gst::debug!(
                USAC,
                "dropping stale segment end_ms={} playhead_ms={}",
                end_ns / 1_000_000,
                now / 1_000_000
            );
            return;
        }
        if verified || invalid {
            ui.timeline
                .add_segment(start_ns, end_ns, verified, tampered);
            let (verified_count, total) = ui.timeline.counts();
            note = match ui.timeline.last_tampered_range() {
                Some((start, end)) if tampered => format!(
                    "{} - {} · {verified_count} of {total} verified",
                    fmt_time(start),
                    fmt_time(end)
                ),
                _ => format!("{verified_count} of {total} segments verified"),
            };
            let start_ms = start_ns / 1_000_000;
            let end_ms = end_ns / 1_000_000;
            let playhead_ms = ui.playhead.position_ns() / 1_000_000;
            gst::info!(
                AUTH,
                "segment stream=audio start_ms={start_ms} end_ms={end_ms} playhead_ms={playhead_ms} latency_ms={} seq_ms={} mediaauth={} c2pa={}",
                playhead_ms as i64 - end_ms as i64,
                ui.timeline.seq_ns() / 1_000_000,
                status,
                c2pa_status
            );
        }
    }

    let uid = first_field(st, &["content-uuid", "content-uid"]);
    if !uid.is_empty() {
        ui.authenticity.show_audio_uid(&uid);
    }
    ui.authenticity.show_audio_result(
        &status,
        &c2pa_status,
        &str_field(st, "certificate-status"),
        &str_field(st, "error"),
        &note,
    );
    ui.authenticity.show_audio_manifest(
        &str_field(st, "c2pa-manifest-title"),
        &source_field(st),
        &str_field(st, "c2pa-signer"),
    );
}

fn update_video(ui: &PlayerUi, st: &gst::Structure) {
    ui.meta_dirty.set(true);
    let status = str_field(st, "dsc-status");
    let c2pa_status = str_field(st, "c2pa-status");
    let verified = matches!(status.as_str(), "valid" | "ok");
    if verified {
        ui.video_settled.set(true);
    }
    // A keyframe seek or a resume lands in the middle of a DSC substream. The
    // verifier cannot cover that fragment with its signature, so an `invalid`
    // verdict here is not a verdict on the file: audio already reports its
    // fragment as unverifiable, and the video card must not turn red for it.
    let invalid = matches!(status.as_str(), "invalid" | "bad" | "fail");
    if invalid
        && matches!(c2pa_status.as_str(), "valid" | "ok")
        && !ui.video_settled.get()
        && ui.video_fragment_left.get() > 0
    {
        ui.video_fragment_left
            .set(ui.video_fragment_left.get() - 1);
        gst::debug!(
            USAC,
            "video fragment after a discontinuity is unverifiable, not invalid"
        );
        return;
    }

    gst::info!(
        AUTH,
        "segment stream=video dsc={} c2pa={} cert={} error={}",
        status,
        c2pa_status,
        str_field(st, "certificate-status"),
        str_field(st, "error")
    );
    let uid = first_field(st, &["content-uuid", "content-uid"]);
    if !uid.is_empty() {
        ui.authenticity.show_video_uid(&uid);
    }
    ui.authenticity.show_video_result(
        &status,
        &c2pa_status,
        &str_field(st, "certificate-status"),
        &str_field(st, "error"),
    );
    ui.authenticity.show_video_manifest(
        &str_field(st, "c2pa-manifest-title"),
        &source_field(st),
        &str_field(st, "c2pa-signer"),
    );
}

fn update_level(ui: &PlayerUi, st: &gst::Structure) {
    let Ok(rms) = st.get::<gst::glib::ValueArray>("rms") else {
        return;
    };
    let Some(db) = rms.get(0).and_then(|value| value.get::<f64>().ok()) else {
        return;
    };
    let Some(pts_ns) = st
        .get::<u64>("timestamp")
        .ok()
        .filter(|pts| *pts != u64::MAX)
    else {
        return;
    };
    if !ui.playhead.on_level(pts_ns) {
        return;
    }
    ui.seek_nudged.set(false);
    ui.seek_fallback_used.set(false);
    // Start the new pass where playback actually resumed, not where it was
    // asked to: a key-unit seek lands on an earlier keyframe.
    if let Some(pipeline) = ui.pipeline.borrow().as_ref()
        && pipeline.seek_target_ns().is_some()
    {
        gst::debug!(
            USAC,
            "seek landed at {} ms (target cleared)",
            pts_ns / 1_000_000
        );
        pipeline.clear_seek_target();
        ui.timeline.reset(pts_ns);
        ui.authenticity.reset();
    }
    let amp = if db <= -60.0 {
        0.0
    } else {
        10f64.powf(db / 20.0)
    };
    ui.timeline.push_level(pts_ns, amp);
}

fn str_field(st: &gst::Structure, name: &str) -> String {
    st.get::<String>(name).unwrap_or_default()
}

fn first_field(st: &gst::Structure, names: &[&str]) -> String {
    for name in names {
        let value = str_field(st, name);
        if !value.is_empty() && value != "[]" && value != "{}" {
            return value;
        }
    }
    String::new()
}

fn source_field(st: &gst::Structure) -> String {
    first_field(
        st,
        &["c2pa-provenance", "dsci-key-source-uri", "auth-source-uri"],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_field_skips_empty_spellings_and_falls_back() {
        gst::init().unwrap();
        let st = gst::Structure::builder("test")
            .field("c2pa-provenance", "[]")
            .field("dsci-key-source-uri", "{}")
            .field("auth-source-uri", "https://source.example")
            .build();
        assert_eq!(source_field(&st), "https://source.example");
    }
}

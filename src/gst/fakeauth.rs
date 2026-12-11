use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use gst::prelude::*;

use crate::categories::AUTH;
use crate::gst::messages::{MESSAGE_NAME, Stream};

/// Fake segment length. Long enough to look like the mockup's verification
/// periods, short enough to get a few verdicts from a demo clip.
pub const SEGMENT_LEN_NS: u64 = 2_000_000_000;
pub const SEGMENT_LEN: gst::ClockTime = gst::ClockTime::from_nseconds(SEGMENT_LEN_NS);

const FAKE_TITLE: &str = "USAC authenticity demo";
const FAKE_SOURCE: &str = "Fraunhofer HHI camera";
const FAKE_SIGNER: &str = "Fluendo Demo Signer";
/// Both streams of the demo clip carry the same content UID.
const FAKE_CONTENT_UID: &str = "3f8a1c4d9b2e4f6a8c0d1e2f3a4b5c6d";

/// Process-wide tamper switch, read by the audio verifier probe.
#[derive(Clone, Default)]
pub struct TamperState {
    armed: Arc<AtomicBool>,
}

impl TamperState {
    pub fn set(&self, on: bool) {
        self.armed.store(on, Ordering::SeqCst);
    }

    pub fn active(&self) -> bool {
        self.armed.load(Ordering::SeqCst)
    }

    fn tampers(&self) -> bool {
        self.active()
    }
}

struct Segmenter {
    stream: Stream,
    len_ns: u64,
    current_start: Option<u64>,
    last_pts: Option<u64>,
    tamper: TamperState,
}

impl Segmenter {
    fn push(&mut self, pts_ns: u64, pad: &gst::Pad) {
        let Some(start) = self.current_start else {
            self.current_start = Some(pts_ns);
            self.last_pts = Some(pts_ns);
            return;
        };

        if pts_ns + self.len_ns < start {
            // Seek backwards: drop the stale segment instead of posting garbage.
            self.current_start = Some(pts_ns);
            self.last_pts = Some(pts_ns);
            return;
        }

        let (finished, next_start) = advance(start, pts_ns, self.len_ns);
        for (segment_start, segment_end) in finished {
            self.post(pad, segment_start, segment_end);
        }

        self.current_start = Some(next_start);
        self.last_pts = Some(pts_ns);
    }

    fn flush(&mut self, pad: &gst::Pad) {
        if let (Some(start), Some(last)) = (self.current_start, self.last_pts)
            && last > start
        {
            self.post(pad, start, last);
        }
        self.current_start = None;
        self.last_pts = None;
    }

    /// A seek starts a new segment: line the next verdict up with its position
    /// instead of sweeping everything from the old segment start.
    fn resync(&mut self, pts_ns: u64) {
        self.current_start = Some(pts_ns);
        self.last_pts = Some(pts_ns);
    }

    fn post(&self, pad: &gst::Pad, start_ns: u64, end_ns: u64) {
        let Some(element) = pad.parent_element() else {
            return;
        };

        let tampered = self.tamper.tampers();
        let verified = !tampered;
        let structure = gst::Structure::builder(MESSAGE_NAME)
            .field("stream", self.stream.as_str())
            .field("start-pts", start_ns)
            .field("end-pts", end_ns)
            .field("verified", verified)
            .field("tampered", tampered)
            .field("c2pa-status", "valid")
            .field("content-uid", FAKE_CONTENT_UID)
            .field("c2pa-manifest-title", FAKE_TITLE)
            .field("c2pa-provenance", FAKE_SOURCE)
            .field("c2pa-signer", FAKE_SIGNER)
            .build();

        gst::info!(
            AUTH,
            "{} segment {}..{} verified={} tampered={}",
            self.stream.as_str(),
            gst::ClockTime::from_nseconds(start_ns),
            gst::ClockTime::from_nseconds(end_ns),
            verified,
            tampered
        );

        let _ = element.post_message(gst::message::Element::new(structure));
    }
}

/// Segments fully covered by `pts_ns`, plus the start of the in-progress one.
fn advance(start_ns: u64, pts_ns: u64, len_ns: u64) -> (Vec<(u64, u64)>, u64) {
    let mut finished = Vec::new();
    let mut start = start_ns;
    while pts_ns >= start + len_ns {
        finished.push((start, start + len_ns));
        start += len_ns;
    }
    (finished, start)
}

/// Attach a probe that turns buffers into fake per-segment verification results.
pub fn attach(pad: &gst::Pad, stream: Stream, tamper: TamperState) -> Option<gst::PadProbeId> {
    let segmenter = Arc::new(Mutex::new(Segmenter {
        stream,
        len_ns: SEGMENT_LEN.nseconds(),
        current_start: None,
        last_pts: None,
        tamper,
    }));

    pad.add_probe(
        gst::PadProbeType::BUFFER | gst::PadProbeType::EVENT_DOWNSTREAM,
        move |pad, info| {
            let mut segmenter = segmenter.lock().unwrap();
            if let Some(buffer) = info.buffer() {
                if let Some(pts) = buffer.pts() {
                    segmenter.push(pts.nseconds(), pad);
                }
            } else if let Some(event) = info.event() {
                match event.view() {
                    gst::EventView::Eos(..) => segmenter.flush(pad),
                    gst::EventView::Segment(segment) => {
                        let start: Option<gst::ClockTime> =
                            segment.segment().start().try_into().ok().flatten();
                        if let Some(start) = start {
                            segmenter.resync(start.nseconds());
                        }
                    }
                    gst::EventView::FlushStop(..) => {
                        segmenter.current_start = None;
                        segmenter.last_pts = None;
                    }
                    _ => (),
                }
            }
            gst::PadProbeReturn::Ok
        },
    )
}

#[cfg(test)]
mod tests {
    use super::advance;

    #[test]
    fn advances_on_full_segments() {
        let len = 30_000_000_000;
        assert_eq!(advance(0, 29_000_000_000, len), (vec![], 0));
        assert_eq!(
            advance(0, 75_000_000_000, len),
            (vec![(0, len), (len, 2 * len)], 2 * len)
        );
        assert_eq!(
            advance(5_000_000_000, 5_000_000_001, len),
            (vec![], 5_000_000_000)
        );
    }

    #[test]
    fn tamper_is_a_process_flag() {
        let tamper = super::TamperState::default();
        assert!(!tamper.tampers());
        tamper.set(true);
        assert!(tamper.tampers());
        tamper.set(false);
        assert!(!tamper.tampers());
    }
}

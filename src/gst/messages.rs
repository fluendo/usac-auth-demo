/// Bus message posted once per verified media segment.
///
/// The fake verifier emits these today; the real USAC verifier will map its
/// per-segment results into the same shape, so the UI never sees pipeline
/// internals.
pub const MESSAGE_NAME: &str = "usac-segment-result";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stream {
    Audio,
    Video,
}

impl Stream {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Audio => "audio",
            Self::Video => "video",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        match value {
            "audio" => Some(Self::Audio),
            "video" => Some(Self::Video),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct SegmentResult {
    pub stream: Stream,
    pub start: gst::ClockTime,
    pub end: gst::ClockTime,
    pub verified: bool,
    pub tampered: bool,
    pub c2pa_status: String,
    pub content_uid: String,
    pub title: String,
    pub source: String,
    pub signer: String,
}

impl SegmentResult {
    pub fn from_structure(st: &gst::Structure) -> Option<Self> {
        if st.name() != MESSAGE_NAME {
            return None;
        }

        let stream = Stream::parse(&st.get::<String>("stream").ok()?)?;
        let start_ns = st.get::<u64>("start-pts").ok()?;
        let end_ns = st.get::<u64>("end-pts").ok()?;

        Some(Self {
            stream,
            start: gst::ClockTime::from_nseconds(start_ns),
            end: gst::ClockTime::from_nseconds(end_ns),
            verified: st.get::<bool>("verified").unwrap_or(false),
            tampered: st.get::<bool>("tampered").unwrap_or(false),
            c2pa_status: st.get::<String>("c2pa-status").unwrap_or_default(),
            content_uid: st.get::<String>("content-uid").unwrap_or_default(),
            title: st.get::<String>("c2pa-manifest-title").unwrap_or_default(),
            source: st.get::<String>("c2pa-provenance").unwrap_or_default(),
            signer: st.get::<String>("c2pa-signer").unwrap_or_default(),
        })
    }
}

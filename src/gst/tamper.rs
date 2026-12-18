use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use gst::prelude::*;

/// Process-wide tamper switch, read by the audio verifier probe.
///
/// Tampering is decided per access unit by its PTS, not by when the probe sees
/// the buffer: the pipeline decodes ahead of the playhead, so a wall-clock
/// switch would invalidate sequences noticeably after (or before) the moment
/// the user pressed the button. Arming at position T marks `[T, …)` and
/// disarming closes the span at the current position.
#[derive(Clone, Default)]
pub struct TamperState {
    armed: Arc<AtomicBool>,
    /// Tampered spans `(start, end)` in current-pass PTS; `None` is still open.
    ranges: Arc<Mutex<Vec<(u64, Option<u64>)>>>,
}

impl TamperState {
    pub fn active(&self) -> bool {
        self.armed.load(Ordering::SeqCst)
    }

    /// Arm (`on`) or disarm at the media position `pts_ns`.
    pub fn arm_at(&self, on: bool, pts_ns: u64) {
        let mut ranges = self.ranges.lock().unwrap();
        if on {
            if !self.armed.swap(true, Ordering::SeqCst) {
                ranges.push((pts_ns, None));
            }
        } else if self.armed.swap(false, Ordering::SeqCst)
            && let Some(last) = ranges.last_mut()
        {
            last.1 = Some(pts_ns);
        }
    }

    /// A new pipeline or pass starts: timestamps restart at zero, so the spans
    /// restart too; if still armed, the new pass is tampered from its start.
    pub fn reset_pass(&self) {
        let mut ranges = self.ranges.lock().unwrap();
        ranges.clear();
        if self.active() {
            ranges.push((0, None));
        }
    }

    /// True when an access unit at `pts_ns` falls inside a tampered span.
    pub fn tampers_at(&self, pts_ns: u64) -> bool {
        self.ranges
            .lock()
            .unwrap()
            .iter()
            .any(|(start, end)| pts_ns >= *start && end.is_none_or(|end| pts_ns < end))
    }
}

/// Attach a probe that corrupts access units while tampering is armed.
pub fn attach_tamper(pad: &gst::Pad, tamper: TamperState) -> Option<gst::PadProbeId> {
    pad.add_probe(gst::PadProbeType::BUFFER, move |_, info| {
        if let Some(buffer) = info.buffer_mut()
            && let Some(pts) = buffer.pts()
            && tamper.tampers_at(pts.nseconds())
        {
            let _ = tamper_buffer(buffer);
        }
        gst::PadProbeReturn::Ok
    })
}

fn tamper_buffer(buffer: &mut gst::Buffer) -> bool {
    // `None` when the buffer is shared upstream: skip rather than copy.
    let Some(buffer) = buffer.get_mut() else {
        return false;
    };
    let Ok(mut map) = buffer.map_writable() else {
        return false;
    };
    let Some(last) = map.len().checked_sub(1) else {
        return false;
    };
    // Payload length: 8 bits after the three flag bits (1+1+1); a value of 255
    // escapes to 16 more bits and the real length is 255 + escaped - 2.
    // Payload starts at bit 11 (short) or bit 27 (escaped); pick a byte well
    // inside it, away from the length field and from the frame that follows.
    let extension_byte = (map.len() >= 4 && map[0] & 0x40 != 0 && map[0] & 0x20 == 0)
        .then(|| {
            let short = (((map[0] & 0x1f) as usize) << 3) | ((map[1] >> 5) as usize);
            if short == 255 {
                let add = (((map[1] & 0x1f) as usize) << 11)
                    | ((map[2] as usize) << 3)
                    | ((map[3] >> 5) as usize);
                let len = 255 + add - 2;
                (len >= 4).then_some(len + 2)
            } else {
                (short >= 2).then_some(short)
            }
        })
        .flatten()
        .filter(|index| *index < last)
        .unwrap_or(last);
    map[extension_byte] ^= 0x5a;
    true
}

#[cfg(test)]
mod tests {
    #[test]
    fn tamper_ranges_follow_the_arming_position() {
        let tamper = super::TamperState::default();
        assert!(!tamper.tampers_at(0));
        tamper.arm_at(true, 1_000);
        assert!(tamper.active());
        assert!(!tamper.tampers_at(999));
        assert!(tamper.tampers_at(1_000));
        tamper.arm_at(false, 2_000);
        assert!(!tamper.active());
        // In-flight buffers up to the disarm position still count as tampered.
        assert!(tamper.tampers_at(1_999));
        assert!(!tamper.tampers_at(2_000));
        // Re-arming opens a second span.
        tamper.arm_at(true, 3_000);
        assert!(!tamper.tampers_at(2_500));
        assert!(tamper.tampers_at(3_000));
        // A new pass starts at zero and, still armed, tampers from the start.
        tamper.reset_pass();
        assert!(tamper.tampers_at(0));
        assert!(tamper.tampers_at(5_000));
        // Disarmed, a new pass has no tampered span.
        tamper.arm_at(false, 5_000);
        tamper.reset_pass();
        assert!(!tamper.tampers_at(0));
    }

    #[test]
    fn tampering_flips_the_last_byte() {
        gst::init().unwrap();
        let mut buffer = gst::Buffer::from_slice([1u8, 2, 3, 4]);
        assert!(super::tamper_buffer(&mut buffer));
        let map = buffer.map_readable().unwrap();
        assert_eq!(&map[..], &[1, 2, 3, 4 ^ 0x5a]);
    }
}

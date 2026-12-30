//! Count GIF image descriptors without allocating or decompressing their
//! sub-blocks. This is only a timeline hint. A partial last frame still
//! belongs to the real decoder's normal error handling.
use super::*;

pub(super) fn gif_count(bytes: &[u8], cancel: &Cancellation) -> Option<u32> {
    fn table(packed: u8) -> usize {
        if packed & 0x80 == 0 {
            0
        } else {
            6 << (packed & 7)
        }
    }
    if !matches!(bytes.get(..6)?, b"GIF87a" | b"GIF89a") {
        return None;
    }
    let mut at = 13 + table(*bytes.get(10)?);
    let mut count = 0;
    let mut blocks = 0_u32;
    loop {
        cancel.check().ok()?;
        match *bytes.get(at)? {
            0x3b => return (count > 0).then_some(count),
            0x21 => at += 2,
            0x2c => {
                count += 1;
                if count > MAX_FRAMES_PER_TRAVERSAL {
                    return None;
                }
                at += 11 + table(*bytes.get(at + 9)?);
            }
            _ => return None,
        }
        loop {
            let n = usize::from(*bytes.get(at)?);
            at += 1 + n;
            blocks += 1;
            // A pathological chain of empty extension blocks must not
            // delay initial display. Missing hints only hide the slider.
            if blocks > 1_000_000 {
                return None;
            }
            if n == 0 {
                break;
            }
        }
    }
}

impl FrameStream {
    /// Rebuild disposal and composition from this immutable snapshot. Seeking
    /// never retains intermediate display buffers and always pauses on target.
    pub fn seek(&mut self, frame: u32) -> Result<AnimationFrame> {
        self.cancel.check()?;
        if frame == 0
            || frame
                > self
                    .source
                    .frame_count
                    .unwrap_or(MAX_FRAMES_PER_TRAVERSAL)
                    .min(MAX_FRAMES_PER_TRAVERSAL)
        {
            return Err(ToolError::Invalid("超出动图帧范围".into()));
        }
        if self.frame_index != 0 || self.ended {
            self.decoder = self.source.decoder(&self.cancel)?;
            self.traversal = 1;
            self.ended = false;
            self.elapsed = Duration::ZERO;
            self.frame_index = 0;
        }
        while self.frame_index + 1 < frame {
            self.cancel.check()?;
            let (_, delay) = self
                .decoder
                .next(true, &self.cancel)?
                .ok_or_else(|| ToolError::Invalid("动画未包含此帧".into()))?;
            self.elapsed = self.elapsed.saturating_add(normalize_delay(delay).0);
            self.frame_index += 1;
        }
        self.next_frame()?
            .filter(|f| f.traversal == 1 && f.frame_index == frame)
            .ok_or_else(|| ToolError::Invalid("动画未包含此帧".into()))
    }
}
impl PlaybackClock {
    pub fn set_speed(&mut self, percent: u32, now: Instant) {
        let old = self.speed;
        self.speed = percent.clamp(25, 400);
        if let Some(deadline) = self.deadline {
            let remain = deadline.saturating_duration_since(now);
            self.deadline = now.checked_add(remain.saturating_mul(old) / self.speed);
        }
    }
    pub fn speed(&self) -> u32 {
        self.speed
    }
    pub(super) fn scaled_delay(&self) -> Duration {
        self.delay.saturating_mul(100) / self.speed
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn playback_rate_rescales_remaining_time_and_respects_pause() {
        let mut clock = PlaybackClock::new(Duration::from_millis(100));
        let now = Instant::now();
        clock.resume(now);
        let middle = now + Duration::from_millis(40);
        clock.set_speed(200, middle);
        assert_eq!(clock.wake_after(middle), Some(Duration::from_millis(30)));
        clock.pause();
        clock.set_speed(10, middle);
        assert_eq!(clock.speed(), 25);
        assert!(!clock.is_playing());
        clock.resume(now);
        assert_eq!(clock.wake_after(now), Some(Duration::from_millis(400)));
    }
    #[test]
    fn partial_subblocks_have_no_timeline_and_never_panic() {
        let bytes=b"GIF89a\x01\x00\x01\x00\x00\x00\x00\x21\xf9\x04\x00\x00\x00\x00\x00\x2c\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02\x44\x01\x00\x3b";
        let cancel = Cancellation::default();
        for n in 0..bytes.len() {
            assert_eq!(gif_count(&bytes[..n], &cancel), None);
        }
        assert_eq!(gif_count(bytes, &cancel), Some(1));
    }
}

//! What happens to the sound between the decoder and the speakers: equalizer, speed (without
//! changing the pitch) and the fade at the start and end of each song.
//!
//! The settings live in [`Effects`], shared with the UI thread; the audio thread reads them
//! while it plays, so changes are heard right away.

use rodio::source::SeekError;
use rodio::{ChannelCount, SampleRate, Source};
use std::collections::VecDeque;
use std::f32::consts::PI;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::Duration;

/// Equalizer bands, in Hz (the same ten as the Kotlin app and most music players).
pub const BANDS_HZ: [f32; 10] = [
    32.0, 64.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0,
];
/// Band gains are limited to ±12 dB.
pub const MAX_GAIN_DB: f32 = 12.0;
/// Speeds outside 0.5x–2x sound bad and nobody uses them.
pub const MIN_SPEED: f32 = 0.5;
pub const MAX_SPEED: f32 = 2.0;
/// How long the start of a song takes to reach full volume when fading is on.
const FADE_IN: Duration = Duration::from_millis(800);
/// How long a song takes to go silent when the user skips it ("Transición suave al saltar").
pub(crate) const SKIP_FADE: Duration = Duration::from_millis(350);

/// Sound settings, changed from any thread and heard right away.
pub struct Effects {
    eq_enabled: AtomicBool,
    gains: [AtomicU32; 10],
    /// Bumped on every equalizer change so the audio thread recomputes its filters.
    eq_version: AtomicU32,
    speed: AtomicU32,
    fade_ms: AtomicU32,
    /// Length of the song playing, to fade out before its end. 0 = unknown.
    duration_ms: AtomicU64,
    /// Where the song is, in song time (not wall time: at 2x it moves twice as fast).
    position_ms: AtomicU64,
    /// Skipped songs fade out instead of being cut.
    smooth_skip: AtomicBool,
    /// Songs opened so far; each one gets the next number.
    opened: AtomicU64,
    /// Songs up to this number were skipped: they fade out and end.
    left: AtomicU64,
}

impl Default for Effects {
    fn default() -> Self {
        Effects {
            eq_enabled: AtomicBool::new(false),
            gains: Default::default(),
            eq_version: AtomicU32::new(0),
            speed: AtomicU32::new(1.0f32.to_bits()),
            fade_ms: AtomicU32::new(0),
            duration_ms: AtomicU64::new(0),
            position_ms: AtomicU64::new(0),
            smooth_skip: AtomicBool::new(false),
            opened: AtomicU64::new(0),
            left: AtomicU64::new(0),
        }
    }
}

impl Effects {
    /// Turns the equalizer on or off and sets its ten gains (dB).
    pub fn set_equalizer(&self, enabled: bool, gains: &[f32]) {
        for (slot, gain) in self.gains.iter().zip(gains) {
            let gain = gain.clamp(-MAX_GAIN_DB, MAX_GAIN_DB);
            slot.store(gain.to_bits(), Ordering::Relaxed);
        }
        self.eq_enabled.store(enabled, Ordering::Relaxed);
        self.eq_version.fetch_add(1, Ordering::Release);
    }

    /// 0.5 to 2.0; the pitch stays the same.
    pub fn set_speed(&self, speed: f32) {
        let speed = speed.clamp(MIN_SPEED, MAX_SPEED);
        self.speed.store(speed.to_bits(), Ordering::Relaxed);
    }

    pub fn speed(&self) -> f32 {
        f32::from_bits(self.speed.load(Ordering::Relaxed))
    }

    /// Fades each song out over its last `seconds` and in over its first moment. 0 = off.
    pub fn set_fade(&self, seconds: u32) {
        self.fade_ms
            .store(seconds.min(15) * 1000, Ordering::Relaxed);
    }

    /// Skipping a song fades it out quickly instead of cutting it.
    pub fn set_smooth_skip(&self, on: bool) {
        self.smooth_skip.store(on, Ordering::Relaxed);
    }

    pub(crate) fn smooth_skip(&self) -> bool {
        self.smooth_skip.load(Ordering::Relaxed)
    }

    /// Makes every song opened so far fade out and end.
    pub(crate) fn leave(&self) {
        self.left
            .store(self.opened.load(Ordering::Relaxed), Ordering::Relaxed);
    }

    pub(crate) fn set_duration(&self, duration: Option<Duration>) {
        let ms = duration.map_or(0, |d| d.as_millis() as u64);
        self.duration_ms.store(ms, Ordering::Relaxed);
    }

    pub(crate) fn set_position(&self, position: Duration) {
        self.position_ms
            .store(position.as_millis() as u64, Ordering::Relaxed);
    }

    pub fn position(&self) -> Duration {
        Duration::from_millis(self.position_ms.load(Ordering::Relaxed))
    }

    fn gains(&self) -> [f32; 10] {
        std::array::from_fn(|i| f32::from_bits(self.gains[i].load(Ordering::Relaxed)))
    }

    /// Volume factor for the fade at `position` (0..1).
    fn fade_factor(&self, position_ms: u64) -> f32 {
        let fade = self.fade_ms.load(Ordering::Relaxed) as u64;
        let total = self.duration_ms.load(Ordering::Relaxed);
        if fade == 0 || total <= 2000 {
            return 1.0;
        }
        let fade = fade.min(total / 2);
        let remaining = total.saturating_sub(position_ms);
        if remaining <= fade {
            remaining as f32 / fade as f32
        } else if position_ms < FADE_IN.as_millis() as u64 {
            position_ms as f32 / FADE_IN.as_millis() as f32
        } else {
            1.0
        }
    }
}

/// One peaking filter (RBJ audio EQ cookbook), Direct Form I, for one channel.
#[derive(Clone, Copy, Default)]
struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    x1: f32,
    x2: f32,
    y1: f32,
    y2: f32,
}

impl Biquad {
    /// About one octave wide, like a graphic equalizer's band.
    const Q: f32 = 1.41;

    fn peaking(frequency: f32, gain_db: f32, sample_rate: f32) -> Option<Self> {
        if gain_db.abs() < 0.01 || frequency >= sample_rate * 0.45 {
            return None;
        }
        let a = 10f32.powf(gain_db / 40.0);
        let w0 = 2.0 * PI * frequency / sample_rate;
        let alpha = w0.sin() / (2.0 * Self::Q);
        let cos = w0.cos();
        let a0 = 1.0 + alpha / a;
        Some(Biquad {
            b0: (1.0 + alpha * a) / a0,
            b1: -2.0 * cos / a0,
            b2: (1.0 - alpha * a) / a0,
            a1: -2.0 * cos / a0,
            a2: (1.0 - alpha / a) / a0,
            ..Default::default()
        })
    }

    /// Same response, keeping the filter's memory (so a change mid-song doesn't click).
    fn retune(&mut self, other: &Biquad) {
        self.b0 = other.b0;
        self.b1 = other.b1;
        self.b2 = other.b2;
        self.a1 = other.a1;
        self.a2 = other.a2;
    }

    fn process(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.b1 * self.x1 + self.b2 * self.x2
            - self.a1 * self.y1
            - self.a2 * self.y2;
        self.x2 = self.x1;
        self.x1 = x;
        self.y2 = self.y1;
        self.y1 = y;
        y
    }
}

/// The ten bands for every channel, plus some headroom so boosts don't clip.
struct Equalizer {
    version: u32,
    /// `filters[channel]` = the active bands, in order.
    filters: Vec<Vec<(usize, Biquad)>>,
    preamp: f32,
}

impl Equalizer {
    fn new(channels: usize) -> Self {
        Equalizer {
            version: u32::MAX,
            filters: vec![Vec::new(); channels],
            preamp: 1.0,
        }
    }

    fn update(&mut self, effects: &Effects, sample_rate: f32) {
        let version = effects.eq_version.load(Ordering::Acquire);
        if version == self.version {
            return;
        }
        self.version = version;
        let enabled = effects.eq_enabled.load(Ordering::Relaxed);
        let gains = effects.gains();
        let wanted: Vec<(usize, Biquad)> = if enabled {
            BANDS_HZ
                .iter()
                .zip(gains)
                .enumerate()
                .filter_map(|(i, (&f, g))| Some((i, Biquad::peaking(f, g, sample_rate)?)))
                .collect()
        } else {
            Vec::new()
        };
        // Half the biggest boost as headroom: enough for real music, not much quieter.
        let boost = if enabled {
            gains.iter().copied().fold(0.0f32, f32::max)
        } else {
            0.0
        };
        self.preamp = 10f32.powf(-boost / 2.0 / 20.0);
        for channel in &mut self.filters {
            let kept: Vec<(usize, Biquad)> = wanted
                .iter()
                .map(|(band, fresh)| {
                    let mut filter = channel
                        .iter()
                        .find(|(b, _)| b == band)
                        .map_or(*fresh, |(_, old)| *old);
                    filter.retune(fresh);
                    (*band, filter)
                })
                .collect();
            *channel = kept;
        }
    }

    fn process(&mut self, channel: usize, sample: f32) -> f32 {
        let filters = &mut self.filters[channel];
        if filters.is_empty() {
            return sample;
        }
        let mut x = sample * self.preamp;
        for (_, filter) in filters.iter_mut() {
            x = filter.process(x);
        }
        x
    }
}

/// Changes speed without changing pitch (WSOLA: overlapping slices of the song, each one
/// shifted a little so its waveform lines up with the previous one).
struct Stretch {
    channels: usize,
    /// Slice length and the step between output slices, in frames.
    window: usize,
    hop: usize,
    /// How far a slice may move to line up, in frames.
    tolerance: usize,
    /// Song frames not used yet; `input[0]` is frame `input_start` of the song.
    input: VecDeque<f32>,
    input_start: usize,
    /// Song frame where the next slice should start, ideally.
    ideal: f64,
    /// Where the last slice started (`None` before the first).
    previous: Option<usize>,
    /// Second half of the last slice, still to be added to the next one.
    tail: Vec<f32>,
    weights: Vec<f32>,
    ended: bool,
}

impl Stretch {
    fn new(channels: usize, sample_rate: u32, start_frame: usize) -> Self {
        let window = ((sample_rate as usize * 40) / 1000).max(64) & !1;
        let hop = window / 2;
        // Periodic Hann: two of them half a window apart add up to exactly 1.
        let weights = (0..window)
            .map(|i| 0.5 - 0.5 * (2.0 * PI * i as f32 / window as f32).cos())
            .collect();
        Stretch {
            channels,
            window,
            hop,
            tolerance: (sample_rate as usize * 10) / 1000,
            input: VecDeque::new(),
            input_start: start_frame,
            ideal: start_frame as f64,
            previous: None,
            tail: vec![0.0; hop * channels],
            weights,
            ended: false,
        }
    }

    fn frames_buffered(&self) -> usize {
        self.input.len() / self.channels
    }

    /// Mono value of song frame `frame` (must be buffered).
    fn mono(&self, frame: usize) -> f32 {
        let at = (frame - self.input_start) * self.channels;
        (0..self.channels).map(|c| self.input[at + c]).sum::<f32>()
    }

    /// Frames of song needed past `input_start` to make the next slice.
    fn needed(&self) -> usize {
        let target = self.ideal as usize + self.tolerance + self.window;
        let natural = self.previous.map_or(0, |p| p + self.hop + self.window);
        target.max(natural).saturating_sub(self.input_start)
    }

    /// Makes `hop` output frames into `out`, reading the song from `next`. False at the end.
    fn produce(
        &mut self,
        speed: f32,
        next: &mut dyn FnMut() -> Option<f32>,
        out: &mut VecDeque<f32>,
    ) -> bool {
        while !self.ended && self.frames_buffered() < self.needed() {
            for _ in 0..self.channels {
                match next() {
                    Some(sample) => self.input.push_back(sample),
                    None => {
                        self.ended = true;
                        break;
                    }
                }
            }
        }
        if self.ended {
            // Whole frames only, then pad so the last slice can be made.
            let whole = self.frames_buffered() * self.channels;
            self.input.truncate(whole);
        }
        let available = self.input_start + self.frames_buffered();
        let target = self.ideal as usize;
        if target >= available {
            return false;
        }
        let start = match self.previous {
            Some(previous) => self.best_start(previous + self.hop, target, available),
            None => target,
        };
        let mut slice = vec![0.0f32; self.window * self.channels];
        for i in 0..self.window {
            let frame = start + i;
            if frame >= available {
                break;
            }
            let at = (frame - self.input_start) * self.channels;
            for c in 0..self.channels {
                slice[i * self.channels + c] = self.input[at + c] * self.weights[i];
            }
        }
        let half = self.hop * self.channels;
        for (i, sample) in slice[..half].iter().enumerate() {
            out.push_back(self.tail[i] + sample);
        }
        self.tail.copy_from_slice(&slice[half..]);
        self.previous = Some(start);
        self.ideal += self.hop as f64 * speed as f64;
        // Forget what no future slice can use.
        let keep_from = (self.ideal as usize)
            .saturating_sub(self.tolerance)
            .min(start + self.hop);
        let drop = keep_from
            .saturating_sub(self.input_start)
            .min(self.frames_buffered());
        self.input.drain(..drop * self.channels);
        self.input_start += drop;
        true
    }

    /// The start near `target` whose waveform best continues the slice that would naturally
    /// follow the last one (starting at `natural`).
    fn best_start(&self, natural: usize, target: usize, available: usize) -> usize {
        let overlap = self.hop;
        let low = target.saturating_sub(self.tolerance).max(self.input_start);
        let high = (target + self.tolerance).min(available.saturating_sub(overlap));
        if natural + overlap > available || low > high {
            return target.max(self.input_start);
        }
        let reference: Vec<f32> = (0..overlap)
            .step_by(4)
            .map(|k| self.mono(natural + k))
            .collect();
        let mut best = (target.clamp(low, high), f32::MIN);
        for candidate in (low..=high).step_by(2) {
            let score: f32 = reference
                .iter()
                .enumerate()
                .map(|(i, r)| r * self.mono(candidate + i * 4))
                .sum();
            if score > best.1 {
                best = (candidate, score);
            }
        }
        best.0
    }
}

/// The decoder's sound with the effects applied.
pub struct Fx<S: Source> {
    inner: S,
    effects: Arc<Effects>,
    channels: usize,
    sample_rate: u32,
    equalizer: Equalizer,
    /// Song frames read from the decoder (at speed 1) or reached by the stretcher.
    frame: usize,
    channel: usize,
    /// Channel of the next sample handed to the player.
    out_channel: usize,
    stretch: Option<Stretch>,
    stretched: VecDeque<f32>,
    /// Samples until the settings are read again (they change rarely).
    countdown: usize,
    speed: f32,
    fade: f32,
    /// This song's number (see [`Effects::leave`]).
    id: u64,
    /// Samples left of the fade after being skipped.
    leaving: Option<usize>,
}

impl<S: Source> Fx<S> {
    pub fn new(inner: S, effects: Arc<Effects>, start: Duration) -> Self {
        let channels = inner.channels().get() as usize;
        let sample_rate = inner.sample_rate().get();
        let frame = (start.as_secs_f64() * sample_rate as f64) as usize;
        effects.set_position(start);
        let id = effects.opened.fetch_add(1, Ordering::Relaxed) + 1;
        Fx {
            inner,
            equalizer: Equalizer::new(channels),
            effects,
            channels,
            sample_rate,
            frame,
            channel: 0,
            out_channel: 0,
            stretch: None,
            stretched: VecDeque::new(),
            countdown: 0,
            speed: 1.0,
            fade: 1.0,
            id,
            leaving: None,
        }
    }

    /// Samples in the fade of a skipped song.
    fn skip_samples(&self) -> usize {
        self.sample_rate as usize * SKIP_FADE.as_millis() as usize / 1000 * self.channels
    }

    fn song_position(&self) -> Duration {
        Duration::from_secs_f64(self.frame as f64 / self.sample_rate as f64)
    }

    /// Reads the settings about every 10 ms of sound.
    fn refresh(&mut self) {
        self.countdown = (self.sample_rate as usize / 100).max(1) * self.channels;
        if self.id <= self.effects.left.load(Ordering::Relaxed) {
            // Skipped: the position and length already belong to the next song.
            if self.leaving.is_none() {
                self.leaving = Some(self.skip_samples());
            }
            return;
        }
        self.equalizer
            .update(&self.effects, self.sample_rate as f32);
        let position = self.song_position();
        self.effects.set_position(position);
        self.fade = self.effects.fade_factor(position.as_millis() as u64);
        let speed = self.effects.speed();
        if (speed - self.speed).abs() > 0.001 {
            self.speed = speed;
            // Start stretching from where the song is; at 1x go back to the plain sound.
            self.stretch = None;
            self.stretched.clear();
            self.channel = 0;
        }
        if (self.speed - 1.0).abs() > 0.001 && self.stretch.is_none() {
            self.stretch = Some(Stretch::new(self.channels, self.sample_rate, self.frame));
        }
    }

    fn next_raw(&mut self) -> Option<f32> {
        let Some(stretch) = &mut self.stretch else {
            let sample = self.inner.next()?;
            self.channel += 1;
            if self.channel == self.channels {
                self.channel = 0;
                self.frame += 1;
            }
            return Some(sample);
        };
        if self.stretched.is_empty() {
            let inner = &mut self.inner;
            if !stretch.produce(self.speed, &mut || inner.next(), &mut self.stretched) {
                return None;
            }
            self.frame = stretch.ideal as usize;
        }
        self.stretched.pop_front()
    }
}

impl<S: Source> Iterator for Fx<S> {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        if self.countdown == 0 && self.out_channel == 0 {
            self.refresh();
        }
        self.countdown = self.countdown.saturating_sub(1);
        let leaving = match &mut self.leaving {
            None => 1.0,
            Some(0) => return None,
            Some(left) => {
                *left -= 1;
                *left as f32 / self.skip_samples() as f32
            }
        };
        let sample = self.next_raw()?;
        let channel = self.out_channel;
        self.out_channel = (channel + 1) % self.channels;
        let sample = self.equalizer.process(channel, sample) * self.fade * leaving;
        Some(sample.clamp(-1.0, 1.0))
    }
}

impl<S: Source> Source for Fx<S> {
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> ChannelCount {
        self.inner.channels()
    }

    fn sample_rate(&self) -> SampleRate {
        self.inner.sample_rate()
    }

    fn total_duration(&self) -> Option<Duration> {
        self.inner.total_duration()
    }

    fn try_seek(&mut self, position: Duration) -> Result<(), SeekError> {
        self.inner.try_seek(position)?;
        self.frame = (position.as_secs_f64() * self.sample_rate as f64) as usize;
        self.channel = 0;
        self.out_channel = 0;
        self.stretch = None;
        self.stretched.clear();
        self.speed = 1.0;
        self.countdown = 0;
        self.effects.set_position(position);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rodio::buffer::SamplesBuffer;
    use std::num::NonZero;

    const RATE: u32 = 48_000;

    fn sine(hz: f32, seconds: f32, channels: u16) -> SamplesBuffer {
        let frames = (RATE as f32 * seconds) as usize;
        let samples: Vec<f32> = (0..frames)
            .flat_map(|i| {
                let v = (2.0 * PI * hz * i as f32 / RATE as f32).sin() * 0.5;
                std::iter::repeat_n(v, channels as usize)
            })
            .collect();
        SamplesBuffer::new(
            NonZero::new(channels).unwrap(),
            NonZero::new(RATE).unwrap(),
            samples,
        )
    }

    /// Times the first channel crosses zero going up, per second of output.
    fn pitch(samples: &[f32], channels: usize) -> f32 {
        let mono: Vec<f32> = samples.iter().step_by(channels).copied().collect();
        // Skip the start, where the first slice fades in.
        let mono = &mono[RATE as usize / 10..];
        let ups = mono
            .windows(2)
            .filter(|w| w[0] < 0.0 && w[1] >= 0.0)
            .count();
        ups as f32 / (mono.len() as f32 / RATE as f32)
    }

    #[test]
    fn plain_settings_leave_the_sound_alone() {
        let effects = Arc::new(Effects::default());
        let input: Vec<f32> = sine(440.0, 0.5, 2).collect();
        let output: Vec<f32> = Fx::new(sine(440.0, 0.5, 2), effects, Duration::ZERO).collect();
        assert_eq!(input, output);
    }

    #[test]
    fn faster_keeps_the_pitch_and_shortens_the_song() {
        for speed in [0.5f32, 1.5, 2.0] {
            let effects = Arc::new(Effects::default());
            effects.set_speed(speed);
            let output: Vec<f32> =
                Fx::new(sine(440.0, 2.0, 2), effects.clone(), Duration::ZERO).collect();
            let seconds = output.len() as f32 / 2.0 / RATE as f32;
            assert!(
                (seconds - 2.0 / speed).abs() < 0.1,
                "{speed}x lasted {seconds} s"
            );
            let hz = pitch(&output, 2);
            assert!((hz - 440.0).abs() < 15.0, "{speed}x sounded at {hz} Hz");
            assert!(effects.position() >= Duration::from_millis(1900));
        }
    }

    #[test]
    fn a_bass_boost_makes_bass_louder_and_leaves_treble() {
        let peak = |hz: f32, gains: [f32; 10]| {
            let effects = Arc::new(Effects::default());
            effects.set_equalizer(true, &gains);
            let out: Vec<f32> = Fx::new(sine(hz, 0.5, 1), effects, Duration::ZERO).collect();
            out[RATE as usize / 4..]
                .iter()
                .fold(0.0f32, |m, s| m.max(s.abs()))
        };
        let boost = [6.0, 6.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        assert!(peak(50.0, boost) > 0.5 * 1.4, "bass {}", peak(50.0, boost));
        assert!((peak(4000.0, boost) - 0.5 * 10f32.powf(-3.0 / 20.0)).abs() < 0.05);
    }

    #[test]
    fn songs_fade_in_and_out() {
        let effects = Arc::new(Effects::default());
        effects.set_fade(1);
        effects.set_duration(Some(Duration::from_secs(4)));
        let out: Vec<f32> = Fx::new(sine(440.0, 4.0, 1), effects, Duration::ZERO).collect();
        let peak = |from: f32, to: f32| {
            out[(from * RATE as f32) as usize..(to * RATE as f32) as usize]
                .iter()
                .fold(0.0f32, |m, s| m.max(s.abs()))
        };
        assert!(peak(0.0, 0.1) < 0.1);
        assert!(peak(1.5, 2.5) > 0.45);
        assert!(peak(3.9, 4.0) < 0.1);
    }

    #[test]
    fn a_skipped_song_fades_out_and_ends() {
        let effects = Arc::new(Effects::default());
        let mut song = Fx::new(sine(440.0, 4.0, 2), effects.clone(), Duration::ZERO);
        let before = song.by_ref().take(RATE as usize).count();
        assert_eq!(before, RATE as usize);
        effects.leave();
        // The next song is not affected.
        let next = Fx::new(sine(440.0, 1.0, 2), effects.clone(), Duration::ZERO);
        let rest: Vec<f32> = song.collect();
        let seconds = rest.len() as f32 / 2.0 / RATE as f32;
        assert!((0.34..0.38).contains(&seconds), "faded for {seconds} s");
        let end = &rest[rest.len() - 200..];
        assert!(end.iter().all(|s| s.abs() < 0.01));
        assert_eq!(next.count(), RATE as usize * 2);
    }
}

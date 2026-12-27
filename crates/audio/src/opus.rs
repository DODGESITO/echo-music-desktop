//! Opus audio in a WebM file, the way YouTube serves its best sound.

use crate::buffer::{StreamBuffer, StreamReader};
use opus_pure::OpusDecoder;
use rodio::source::SeekError;
use rodio::{ChannelCount, SampleRate, Source};
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::Arc;
use std::time::Duration;
use symphonia_core::errors::Error;
use symphonia_core::formats::{FormatReader, Packet, SeekMode, SeekTo};
use symphonia_core::io::{MediaSource, MediaSourceStream};
use symphonia_core::units::{Time, TimeBase};
use symphonia_format_mkv::MkvReader;

/// Opus always decodes at 48 kHz.
const RATE: u32 = 48_000;
const CHANNELS: usize = 2;
/// Longest Opus packet: 120 ms.
const MAX_FRAME: usize = RATE as usize * 120 / 1000;
/// Sound decoded before the wanted spot and thrown away, so the decoder has settled by then.
const PRE_ROLL: Duration = Duration::from_millis(80);
/// First bytes of a WebM (Matroska) file.
const WEBM_MAGIC: [u8; 4] = [0x1A, 0x45, 0xDF, 0xA3];

struct Media {
    reader: StreamReader,
    seekable: bool,
    len: u64,
}

impl Read for Media {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        self.reader.read(out)
    }
}

impl Seek for Media {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.reader.seek(to)
    }
}

impl MediaSource for Media {
    fn is_seekable(&self) -> bool {
        self.seekable
    }

    fn byte_len(&self) -> Option<u64> {
        Some(self.len)
    }
}

/// True if the file starts like a WebM. Waits for its first bytes.
pub(crate) fn is_webm(buffer: &StreamBuffer) -> bool {
    let mut head = [0u8; 4];
    buffer.reader().read_exact(&mut head).is_ok() && head == WEBM_MAGIC
}

pub(crate) struct OpusSource {
    format: MkvReader,
    track: u32,
    time_base: TimeBase,
    decoder: OpusDecoder,
    /// Decoded samples of the current packet, and the next one to hand out.
    pcm: Vec<f32>,
    next: usize,
    /// Samples per channel still to throw away (the codec's start-up, or up to a seek's spot).
    skip: usize,
    /// Packet read while seeking, to be decoded first.
    pending: Option<Packet>,
    total: Option<Duration>,
}

impl OpusSource {
    pub fn new(buffer: &StreamBuffer, seekable: bool) -> Result<Self, String> {
        let media = Media {
            reader: buffer.reader(),
            seekable,
            len: buffer.total_len(),
        };
        let stream = MediaSourceStream::new(Box::new(media), Default::default());
        let format = MkvReader::try_new(stream, &Default::default()).map_err(|e| e.to_string())?;
        let track = format.default_track().ok_or("no audio track")?;
        let params = &track.codec_params;
        let head = params.extra_data.as_deref().unwrap_or_default();
        if !head.starts_with(b"OpusHead") {
            return Err("the WebM file is not Opus".into());
        }
        let pre_skip = match head.get(10..12) {
            Some(b) => u16::from_le_bytes([b[0], b[1]]) as usize,
            None => 0,
        };
        let time_base = params.time_base.unwrap_or(TimeBase::new(1, 1000));
        let total = params.n_frames.map(|n| {
            let t = time_base.calc_time(n);
            Duration::from_secs_f64(t.seconds as f64 + t.frac)
        });
        Ok(OpusSource {
            track: track.id,
            time_base,
            decoder: OpusDecoder::new(RATE as i32, CHANNELS).map_err(|e| e.to_string())?,
            pcm: Vec::new(),
            next: 0,
            skip: pre_skip,
            pending: None,
            total,
            format,
        })
    }

    fn next_packet(&mut self) -> Option<Packet> {
        if let Some(packet) = self.pending.take() {
            return Some(packet);
        }
        loop {
            match self.format.next_packet() {
                Ok(packet) if packet.track_id() == self.track => return Some(packet),
                Ok(_) => {}
                Err(Error::IoError(e)) if e.kind() == io::ErrorKind::UnexpectedEof => return None,
                Err(error) => {
                    log::info!("webm ended: {error}");
                    return None;
                }
            }
        }
    }

    /// Decodes the next packet that has sound to play. False at the end of the song.
    fn refill(&mut self) -> bool {
        loop {
            let Some(packet) = self.next_packet() else {
                return false;
            };
            self.pcm.resize(MAX_FRAME * CHANNELS, 0.0);
            let frames = match self.decoder.decode(packet.buf(), MAX_FRAME, &mut self.pcm) {
                Ok(frames) => frames,
                Err(error) => {
                    log::info!("opus packet skipped: {error}");
                    continue;
                }
            };
            self.pcm.truncate(frames * CHANNELS);
            let skipped = self.skip.min(frames);
            self.skip -= skipped;
            self.next = skipped * CHANNELS;
            if self.next < self.pcm.len() {
                return true;
            }
        }
    }

    fn seek_to(&mut self, position: Duration) -> Result<(), Error> {
        let from = position.saturating_sub(PRE_ROLL);
        self.format.seek(
            SeekMode::Accurate,
            SeekTo::Time {
                time: Time::from(from),
                track_id: Some(self.track),
            },
        )?;
        self.decoder = OpusDecoder::new(RATE as i32, CHANNELS)
            .map_err(|_| Error::DecodeError("opus decoder"))?;
        self.pcm.clear();
        self.next = 0;
        self.pending = None;
        self.skip = 0;
        // The packet really reached says how much sound comes before the wanted spot.
        if let Some(packet) = self.next_packet() {
            let at = self.time_base.calc_time(packet.ts());
            let gap = position.as_secs_f64() - (at.seconds as f64 + at.frac);
            self.skip = (gap.max(0.0) * RATE as f64) as usize;
            self.pending = Some(packet);
        }
        Ok(())
    }
}

impl Iterator for OpusSource {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        if self.next >= self.pcm.len() && !self.refill() {
            return None;
        }
        let sample = self.pcm[self.next];
        self.next += 1;
        Some(sample)
    }
}

impl Source for OpusSource {
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> ChannelCount {
        ChannelCount::new(CHANNELS as u16).unwrap()
    }

    fn sample_rate(&self) -> SampleRate {
        SampleRate::new(RATE).unwrap()
    }

    fn total_duration(&self) -> Option<Duration> {
        self.total
    }

    fn try_seek(&mut self, position: Duration) -> Result<(), SeekError> {
        self.seek_to(position)
            .map_err(|e| SeekError::Other(Arc::new(e)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Format;
    use std::path::Path;

    /// Average loudness of 50 ms windows, one every 10 ms (wide enough that a few ms between
    /// the two versions do not matter).
    fn envelope(samples: &[f32], rate: usize) -> Vec<f32> {
        let power: Vec<f32> = samples
            .chunks(rate / 100 * CHANNELS)
            .map(|c| c.iter().map(|s| s * s).sum::<f32>() / c.len() as f32)
            .collect();
        power
            .windows(5)
            .map(|w| (w.iter().sum::<f32>() / 5.0).sqrt())
            .collect()
    }

    /// `ECHO_TEST_SONG=folder` with song.webm and song.m4a, the same song in both formats.
    #[test]
    #[ignore = "needs a song in both formats"]
    fn sounds_like_the_aac_version_and_seeks_exactly() {
        let dir = std::env::var("ECHO_TEST_SONG").unwrap();
        let open = |name: &str| {
            let path = Path::new(&dir).join(name);
            let buffer = StreamBuffer::from_file(path.clone()).unwrap();
            buffer.wait_complete().unwrap();
            (buffer, Format::of(&path))
        };
        let (webm, format) = open("song.webm");
        assert!(is_webm(&webm));
        let started = std::time::Instant::now();
        let opus: Vec<f32> = format.decoder(&webm, false).unwrap().collect();
        println!("decoded in {:?}", started.elapsed());
        let (m4a, format) = open("song.m4a");
        let aac = format.decoder(&m4a, false).unwrap();
        let aac_rate = aac.sample_rate().get() as usize;
        let aac: Vec<f32> = aac.collect();
        let (a, b) = (envelope(&opus, RATE as usize), envelope(&aac, aac_rate));
        println!("{} and {} pieces", a.len(), b.len());
        assert!(a.len().abs_diff(b.len()) <= 15);
        let n = a.len().min(b.len()) - 20;
        let mean = |v: &[f32]| v[..n].iter().sum::<f32>() / n as f32;
        let (ma, mb) = (mean(&a), mean(&b));
        // AAC starts with a few hundredths of silence, so it runs a little late.
        let (late, likeness) = (0..20)
            .map(|late| {
                let (mut top, mut va, mut vb) = (0.0, 0.0, 0.0);
                for i in 0..n {
                    let (x, y) = (a[i] - ma, b[i + late] - mb);
                    top += x * y;
                    va += x * x;
                    vb += y * y;
                }
                (late, top / (va * vb).sqrt())
            })
            .max_by(|x, y| x.1.total_cmp(&y.1))
            .unwrap();
        println!("likeness {likeness} with AAC {late}0 ms late, loudness {ma} and {mb}");
        assert!(likeness > 0.97 && late < 10 && (ma / mb - 1.0).abs() < 0.05);

        for at in [0.5, 60.0, 123.456] {
            let mut source = OpusSource::new(&webm, true).unwrap();
            source.seek_to(Duration::from_secs_f64(at)).unwrap();
            let part: Vec<f32> = source.take(RATE as usize * CHANNELS).collect();
            // Where in the whole song that second really is.
            let error = |shift: i64| -> f32 {
                let from = ((at * RATE as f64) as i64 + shift) as usize * CHANNELS;
                part.iter()
                    .zip(&opus[from..])
                    .step_by(7)
                    .map(|(x, y)| (x - y).abs())
                    .sum()
            };
            let best = (-2400..=2400)
                .step_by(8)
                .min_by(|x, y| error(*x).total_cmp(&error(*y)))
                .unwrap();
            println!("jump to {at} s: off by {} ms", best as f64 / 48.0);
            assert!(best.abs() < RATE as i64 / 50);
        }
    }
}

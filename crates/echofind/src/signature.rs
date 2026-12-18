//! Shazam audio signature of 16 kHz mono audio, ported from the phone app's
//! `ShazamSignatureGenerator`: FFT peaks in four frequency bands, encoded in Shazam's format.

use base64::Engine;
use std::f64::consts::PI;

const FFT_SIZE: usize = 2048;
const FFT_OUT: usize = FFT_SIZE / 2 + 1;
const MAX_PEAKS: usize = 255;
const MAX_SECONDS: f64 = 12.0;
const RING: usize = 256;
const SAMPLE_RATE: usize = 16_000;

struct Peak {
    pass: i32,
    magnitude: i32,
    bin: i32,
}

/// The signature as a `data:` URI, ready for [`crate::shazam::recognize`].
pub fn from_samples(pcm: &[i16]) -> String {
    let mut state = State::new();
    state.process(pcm);
    state.encode()
}

fn ring(i: isize) -> usize {
    i.rem_euclid(RING as isize) as usize
}

struct State {
    hanning: Vec<f64>,
    samples: Vec<i32>,
    samples_pos: usize,
    ffts: Vec<Vec<f64>>,
    fft_pos: usize,
    spreads: Vec<Vec<f64>>,
    spread_pos: usize,
    spread_written: i32,
    num_samples: usize,
    bands: [Vec<Peak>; 4],
    total_peaks: usize,
}

impl State {
    fn new() -> Self {
        State {
            hanning: (0..FFT_SIZE)
                .map(|i| 0.5 * (1.0 - (2.0 * PI * (i + 1) as f64 / 2049.0).cos()))
                .collect(),
            samples: vec![0; FFT_SIZE],
            samples_pos: 0,
            ffts: vec![vec![0.0; FFT_OUT]; RING],
            fft_pos: 0,
            spreads: vec![vec![0.0; FFT_OUT]; RING],
            spread_pos: 0,
            spread_written: 0,
            num_samples: 0,
            bands: Default::default(),
            total_peaks: 0,
        }
    }

    fn process(&mut self, pcm: &[i16]) {
        for chunk in pcm.as_chunks::<128>().0 {
            let elapsed = self.num_samples as f64 / SAMPLE_RATE as f64;
            if elapsed >= MAX_SECONDS && self.total_peaks >= MAX_PEAKS {
                break;
            }
            self.num_samples += 128;
            for s in chunk {
                self.samples[self.samples_pos] = i32::from(*s);
                self.samples_pos = (self.samples_pos + 1) % FFT_SIZE;
            }
            self.do_fft();
            self.spread();
            if self.spread_written >= 47 {
                self.recognize_peaks();
            }
        }
    }

    fn do_fft(&mut self) {
        let windowed: Vec<f64> = (0..FFT_SIZE)
            .map(|i| f64::from(self.samples[(self.samples_pos + i) % FFT_SIZE]) * self.hanning[i])
            .collect();
        self.ffts[self.fft_pos] = rfft_power(&windowed);
        self.fft_pos = (self.fft_pos + 1) % RING;
    }

    fn spread(&mut self) {
        let last = ring(self.fft_pos as isize - 1);
        let mut spread = self.ffts[last].clone();
        for pos in 0..FFT_OUT - 2 {
            spread[pos] = spread[pos].max(spread[pos + 1]).max(spread[pos + 2]);
        }
        for (pos, value) in spread.iter().enumerate() {
            let mut max = *value;
            for offset in [-1isize, -3, -6] {
                let idx = ring(self.spread_pos as isize + offset);
                let old = self.spreads[idx][pos];
                if old > max {
                    max = old;
                }
                self.spreads[idx][pos] = max;
            }
        }
        self.spreads[self.spread_pos] = spread;
        self.spread_pos = (self.spread_pos + 1) % RING;
        self.spread_written += 1;
    }

    fn recognize_peaks(&mut self) {
        const OTHER: [isize; 14] = [
            -53, -45, 165, 172, 179, 186, 193, 200, 214, 221, 228, 235, 242, 249,
        ];
        let fft = &self.ffts[ring(self.fft_pos as isize - 46)];
        let spread49 = &self.spreads[ring(self.spread_pos as isize - 49)];
        let floor = 1.0 / 64.0;
        let magnitude = |v: f64| v.max(floor).ln() * 1477.3 + 6144.0;
        for bin in 10..FFT_OUT - 8 {
            let value = fft[bin];
            if value < floor || value < spread49[bin] {
                continue;
            }
            let mut neighbor = 0.0f64;
            for off in [-10isize, -7, -4, -3, 1, 2, 5, 8] {
                neighbor = neighbor.max(spread49[(bin as isize + off) as usize]);
            }
            if value <= neighbor {
                continue;
            }
            let mut other = neighbor;
            for off in OTHER {
                other = other.max(self.spreads[ring(self.spread_pos as isize + off)][bin - 1]);
            }
            if value <= other {
                continue;
            }
            let peak = magnitude(value);
            let before = magnitude(fft[bin - 1]);
            let after = magnitude(fft[bin + 1]);
            let variation1 = peak * 2.0 - before - after;
            let variation2 = (after - before) * 32.0 / variation1;
            let corrected = bin as f64 * 64.0 + variation2;
            let hz = corrected * (16000.0 / 2.0 / 1024.0 / 64.0);
            let band = match hz {
                h if h < 250.0 => continue,
                h if h < 520.0 => 0,
                h if h < 1450.0 => 1,
                h if h < 3500.0 => 2,
                h if h <= 5500.0 => 3,
                _ => continue,
            };
            self.bands[band].push(Peak {
                pass: self.spread_written - 46,
                magnitude: peak as i32,
                bin: corrected as i32,
            });
            self.total_peaks += 1;
        }
    }

    fn encode(&self) -> String {
        let mut contents: Vec<u8> = Vec::new();
        for (band, peaks) in self.bands.iter().enumerate() {
            if peaks.is_empty() {
                continue;
            }
            let mut buf: Vec<u8> = Vec::new();
            let mut previous = 0i32;
            for p in peaks {
                if p.pass - previous >= 255 {
                    buf.push(0xff);
                    buf.extend_from_slice(&p.pass.to_le_bytes());
                    previous = p.pass;
                }
                buf.push((p.pass - previous) as u8);
                buf.extend_from_slice(&(p.magnitude as u16).to_le_bytes());
                buf.extend_from_slice(&(p.bin as u16).to_le_bytes());
                previous = p.pass;
            }
            contents.extend_from_slice(&(0x6003_0040u32 + band as u32).to_le_bytes());
            contents.extend_from_slice(&(buf.len() as u32).to_le_bytes());
            let pad = (4 - buf.len() % 4) % 4;
            contents.extend_from_slice(&buf);
            contents.extend(std::iter::repeat_n(0u8, pad));
        }
        let samples_and_offset = (self.num_samples as f64 + SAMPLE_RATE as f64 * 0.24) as u32;
        let header: [u32; 12] = [
            0xcafe_2580,
            0,
            contents.len() as u32 + 8,
            0x9411_9c00,
            0,
            0,
            0,
            3 << 27,
            0,
            0,
            samples_and_offset,
            (15 << 19) + 0x40000,
        ];
        let mut full: Vec<u8> = header.iter().flat_map(|v| v.to_le_bytes()).collect();
        full.extend_from_slice(&0x4000_0000u32.to_le_bytes());
        full.extend_from_slice(&(contents.len() as u32 + 8).to_le_bytes());
        full.extend_from_slice(&contents);
        let crc = crc32(&full[8..]);
        full[4..8].copy_from_slice(&crc.to_le_bytes());
        format!(
            "data:audio/vnd.shazam.sig;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(&full)
        )
    }
}

/// Power spectrum of a real 2048-sample window (radix-2 FFT), scaled like the Kotlin code.
fn rfft_power(input: &[f64]) -> Vec<f64> {
    let n = input.len();
    let mut re = input.to_vec();
    let mut im = vec![0.0; n];
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let half = len / 2;
        let angle = -PI / half as f64;
        let (base_re, base_im) = (angle.cos(), angle.sin());
        for start in (0..n).step_by(len) {
            let (mut w_re, mut w_im) = (1.0, 0.0);
            for k in 0..half {
                let (u, v) = (start + k, start + k + half);
                let odd_re = re[v] * w_re - im[v] * w_im;
                let odd_im = re[v] * w_im + im[v] * w_re;
                let (even_re, even_im) = (re[u], im[u]);
                re[u] = even_re + odd_re;
                im[u] = even_im + odd_im;
                re[v] = even_re - odd_re;
                im[v] = even_im - odd_im;
                let next = w_re * base_re - w_im * base_im;
                w_im = w_re * base_im + w_im * base_re;
                w_re = next;
            }
        }
        len <<= 1;
    }
    let scale = 1.0 / f64::from(1u32 << 17);
    (0..FFT_OUT)
        .map(|i| ((re[i] * re[i] + im[i] * im[i]) * scale).max(1e-10))
        .collect()
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for byte in data {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_matches_the_standard() {
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
    }

    #[test]
    fn fft_finds_a_pure_tone() {
        // 1000 Hz at 16 kHz lands in bin 1000 / (16000 / 2048) = 128.
        let tone: Vec<f64> = (0..FFT_SIZE)
            .map(|i| (2.0 * PI * 1000.0 * i as f64 / 16000.0).sin() * 10000.0)
            .collect();
        let power = rfft_power(&tone);
        let top = (0..FFT_OUT)
            .max_by(|a, b| power[*a].total_cmp(&power[*b]))
            .unwrap();
        assert_eq!(top, 128);
    }

    #[test]
    fn signature_has_shazam_header_and_peaks() {
        // Three seconds of changing tones, so peaks show up in several bands.
        let pcm: Vec<i16> = (0..48_000)
            .map(|i| {
                let t = i as f64 / 16000.0;
                let f = 300.0 + 2000.0 * ((i / 4000) % 4) as f64;
                ((2.0 * PI * f * t).sin() * 8000.0 + (2.0 * PI * 3000.0 * t).sin() * 3000.0) as i16
            })
            .collect();
        let uri = from_samples(&pcm);
        let data = base64::engine::general_purpose::STANDARD
            .decode(
                uri.strip_prefix("data:audio/vnd.shazam.sig;base64,")
                    .unwrap(),
            )
            .unwrap();
        assert_eq!(
            u32::from_le_bytes(data[0..4].try_into().unwrap()),
            0xcafe_2580
        );
        assert_eq!(
            u32::from_le_bytes(data[4..8].try_into().unwrap()),
            crc32(&data[8..])
        );
        assert!(data.len() > 56, "no peaks: {}", data.len());
    }
}

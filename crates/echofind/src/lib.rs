//! Echo Find: what song is playing near the microphone (Kotlin `EchoFindService`, the phone's
//! Shazam signature generator and Shazam client).

pub mod record;
pub mod shazam;
pub mod signature;

/// Sample rate of the recording the signature is made from.
pub const SAMPLE_RATE: u32 = 16_000;
/// How long to listen.
pub const RECORD_SECS: u32 = 10;

/// Loudness of a recording (0–32767). Near zero means the microphone heard silence.
pub fn rms(samples: &[i16]) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum: f64 = samples.iter().map(|s| f64::from(*s) * f64::from(*s)).sum();
    (sum / samples.len() as f64).sqrt()
}

//! Records the default microphone and converts it to 16 kHz mono (Kotlin `EchoFindService.record`).

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Records `secs` seconds. `progress(0..=1)` is called a few times a second; `cancelled` stops
/// early with an error.
pub fn record(
    secs: u32,
    cancelled: &AtomicBool,
    mut progress: impl FnMut(f32),
) -> Result<Vec<i16>, String> {
    let device = cpal::default_host()
        .default_input_device()
        .ok_or("No se encontró un micrófono. Conecta uno y vuelve a intentarlo.")?;
    let supported = device
        .default_input_config()
        .map_err(|e| format!("No se pudo usar el micrófono: {e}"))?;
    let channels = usize::from(supported.channels().max(1));
    let rate = supported.sample_rate();
    let format = supported.sample_format();
    let config = supported.config();
    let mono: Arc<Mutex<Vec<f32>>> = Arc::new(Mutex::new(Vec::new()));
    let failed: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));

    fn push<T: Copy>(
        out: &Mutex<Vec<f32>>,
        data: &[T],
        channels: usize,
        to_f32: impl Fn(T) -> f32,
    ) {
        let mut out = out.lock().unwrap();
        for frame in data.chunks(channels) {
            out.push(frame.iter().map(|s| to_f32(*s)).sum::<f32>() / frame.len() as f32);
        }
    }
    let on_error = {
        let failed = failed.clone();
        move |e: cpal::Error| *failed.lock().unwrap() = Some(e.to_string())
    };
    let sink = mono.clone();
    let stream = match format {
        cpal::SampleFormat::F32 => device.build_input_stream(
            config,
            move |d: &[f32], _: &_| push(&sink, d, channels, |s| s),
            on_error,
            None,
        ),
        cpal::SampleFormat::I16 => device.build_input_stream(
            config,
            move |d: &[i16], _: &_| push(&sink, d, channels, |s| f32::from(s) / 32768.0),
            on_error,
            None,
        ),
        cpal::SampleFormat::I32 => device.build_input_stream(
            config,
            move |d: &[i32], _: &_| push(&sink, d, channels, |s| s as f32 / 2_147_483_648.0),
            on_error,
            None,
        ),
        cpal::SampleFormat::U16 => device.build_input_stream(
            config,
            move |d: &[u16], _: &_| {
                push(&sink, d, channels, |s| (f32::from(s) - 32768.0) / 32768.0)
            },
            on_error,
            None,
        ),
        other => {
            return Err(format!(
                "El micrófono usa un formato no compatible ({other:?})."
            ));
        }
    }
    .map_err(|e| format!("No se pudo usar el micrófono: {e}"))?;
    stream
        .play()
        .map_err(|e| format!("No se pudo usar el micrófono: {e}"))?;

    let wanted = rate as usize * secs as usize;
    let started = Instant::now();
    let limit = Duration::from_secs(u64::from(secs) + 5);
    loop {
        std::thread::sleep(Duration::from_millis(200));
        if cancelled.load(Ordering::SeqCst) {
            return Err("Cancelado.".into());
        }
        if let Some(e) = failed.lock().unwrap().take() {
            return Err(format!("El micrófono dejó de funcionar: {e}"));
        }
        let have = mono.lock().unwrap().len();
        progress((have as f32 / wanted as f32).min(1.0));
        if have >= wanted {
            break;
        }
        if started.elapsed() > limit {
            if have == 0 {
                return Err("El micrófono no envía sonido. Revisa que Windows permita usarlo a las apps de escritorio (Configuración → Privacidad y seguridad → Micrófono).".into());
            }
            break;
        }
    }
    drop(stream);
    let samples = std::mem::take(&mut *mono.lock().unwrap());
    Ok(to_16k(&samples, rate))
}

/// Linear resampling to 16 kHz and conversion to 16-bit.
pub fn to_16k(mono: &[f32], rate: u32) -> Vec<i16> {
    let ratio = rate as f64 / f64::from(crate::SAMPLE_RATE);
    let frames = mono.len();
    if frames == 0 {
        return Vec::new();
    }
    let out_len = (frames as f64 / ratio) as usize;
    (0..out_len)
        .map(|i| {
            let src = i as f64 * ratio;
            let a = (src as usize).min(frames - 1);
            let b = (a + 1).min(frames - 1);
            let t = (src - a as f64) as f32;
            let v = mono[a] * (1.0 - t) + mono[b] * t;
            (v.clamp(-1.0, 1.0) * 32767.0) as i16
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn resamples_to_16k() {
        let one_second = vec![0.5f32; 48_000];
        let out = super::to_16k(&one_second, 48_000);
        assert_eq!(out.len(), 16_000);
        assert_eq!(out[100], 16383);
        assert_eq!(super::to_16k(&vec![0.0; 16_000], 16_000).len(), 16_000);
    }
}

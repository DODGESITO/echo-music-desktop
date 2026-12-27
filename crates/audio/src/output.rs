//! The devices sound can come out of.

use cpal::ErrorKind;
use cpal::traits::{DeviceTrait, HostTrait};
use rodio::{DeviceSinkBuilder, MixerDeviceSink};

#[derive(Clone, Debug, PartialEq)]
pub struct OutputDevice {
    /// Stays the same between runs, to remember the choice.
    pub id: String,
    /// As Windows shows it, for example "Altavoces (Realtek Audio)".
    pub name: String,
}

/// The output devices connected now. Takes a moment: call it from a worker thread.
pub fn outputs() -> Vec<OutputDevice> {
    let devices = match cpal::default_host().output_devices() {
        Ok(devices) => devices,
        Err(error) => {
            log::warn!("audio devices: {error}");
            return Vec::new();
        }
    };
    devices
        .filter_map(|d| {
            Some(OutputDevice {
                id: d.id().ok()?.to_string(),
                name: d.description().ok()?.name().to_string(),
            })
        })
        .collect()
}

/// Opens the device with this id, or the default one if it is `None` or not connected.
/// `lost` is called if a chosen device goes away (the default one follows Windows by itself).
pub(crate) fn open(
    id: Option<&str>,
    lost: impl Fn() + Send + 'static,
) -> Result<MixerDeviceSink, String> {
    let chosen = id.and_then(|id| {
        cpal::default_host()
            .output_devices()
            .ok()?
            .find(|d| d.id().is_ok_and(|i| i.to_string() == id))
    });
    if let Some(device) = chosen {
        let opened = DeviceSinkBuilder::from_device(device).and_then(|builder| {
            builder
                .with_error_callback(move |error: cpal::Error| {
                    if matches!(
                        error.kind(),
                        ErrorKind::DeviceNotAvailable | ErrorKind::StreamInvalidated
                    ) {
                        lost();
                    }
                })
                .open_stream()
        });
        match opened {
            Ok(sink) => return Ok(sink),
            Err(error) => log::warn!("chosen audio device: {error}"),
        }
    }
    DeviceSinkBuilder::open_default_sink().map_err(|e| e.to_string())
}

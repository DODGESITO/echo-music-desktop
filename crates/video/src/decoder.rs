//! Video frames with Windows' own decoder (Media Foundation), so no extra library is needed:
//! H.264 MP4 files, also fragmented ones like YouTube's and Apple's.

use std::path::Path;
use std::time::Duration;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::{
    PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0, PropVariantToUInt64,
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::System::Variant::VT_I8;
use windows::core::{GUID, HSTRING};

/// One picture: RGBA rows, top to bottom, `width * 4` bytes each.
pub struct Frame {
    pub time: Duration,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

pub struct Decoder {
    reader: IMFSourceReader,
    /// Size of the picture (the decoder's buffers can be a bit bigger, padded to 16).
    width: u32,
    height: u32,
    buffer_height: u32,
    stride: i32,
    pub duration: Option<Duration>,
}

// The reader is used from one thread at a time (moved into the playback thread).
unsafe impl Send for Decoder {}

const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;

fn started() -> windows::core::Result<()> {
    use std::sync::OnceLock;
    static STARTED: OnceLock<bool> = OnceLock::new();
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let ok = *STARTED.get_or_init(|| unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL).is_ok() });
    if ok {
        Ok(())
    } else {
        Err(windows::core::Error::from(
            windows::Win32::Foundation::E_FAIL,
        ))
    }
}

impl Decoder {
    pub fn open(path: &Path) -> Result<Self, String> {
        Self::open_inner(path).map_err(|e| format!("no se pudo abrir el video: {}", e.message()))
    }

    fn open_inner(path: &Path) -> windows::core::Result<Self> {
        started()?;
        unsafe {
            let mut attributes = None;
            MFCreateAttributes(&mut attributes, 2)?;
            let attributes = attributes
                .ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?;
            // Converts the decoder's output to RGB32 for us.
            attributes.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)?;
            let url = HSTRING::from(path.as_os_str());
            let reader = MFCreateSourceReaderFromURL(&url, &attributes)?;
            reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
            reader.SetStreamSelection(VIDEO, true)?;
            let wanted = MFCreateMediaType()?;
            wanted.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            wanted.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
            reader.SetCurrentMediaType(VIDEO, None, &wanted)?;
            let actual = reader.GetCurrentMediaType(VIDEO)?;
            let size = actual.GetUINT64(&MF_MT_FRAME_SIZE)?;
            let (width, height) = ((size >> 32) as u32, size as u32);
            let stride = actual
                .GetUINT32(&MF_MT_DEFAULT_STRIDE)
                .map(|s| s as i32)
                .unwrap_or(width as i32 * 4);
            let duration = reader
                .GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)
                .ok()
                .and_then(|v| PropVariantToUInt64(&v).ok())
                .map(|t| Duration::from_nanos(t * 100));
            Ok(Decoder {
                reader,
                width,
                height,
                buffer_height: height,
                stride,
                duration,
            })
        }
    }

    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Next picture; `None` at the end.
    pub fn next_frame(&mut self) -> Result<Option<Frame>, String> {
        loop {
            let mut flags = 0u32;
            let mut time = 0i64;
            let mut sample = None;
            unsafe {
                self.reader
                    .ReadSample(
                        VIDEO,
                        0,
                        None,
                        Some(&mut flags),
                        Some(&mut time),
                        Some(&mut sample),
                    )
                    .map_err(|e| e.message().to_string())?;
            }
            if flags & MF_SOURCE_READERF_ERROR.0 as u32 != 0 {
                return Err("error al leer el video".into());
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                return Ok(None);
            }
            if flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32 != 0 {
                self.refresh_size().map_err(|e| e.message().to_string())?;
            }
            let Some(sample) = sample else { continue };
            let rgba = unsafe { self.copy(&sample) }.map_err(|e| e.message().to_string())?;
            return Ok(Some(Frame {
                time: Duration::from_nanos(time.max(0) as u64 * 100),
                width: self.width,
                height: self.height,
                rgba,
            }));
        }
    }

    fn refresh_size(&mut self) -> windows::core::Result<()> {
        unsafe {
            let actual = self.reader.GetCurrentMediaType(VIDEO)?;
            let size = actual.GetUINT64(&MF_MT_FRAME_SIZE)?;
            let buffer_width = (size >> 32) as u32;
            self.buffer_height = size as u32;
            self.stride = actual
                .GetUINT32(&MF_MT_DEFAULT_STRIDE)
                .map(|s| s as i32)
                .unwrap_or(buffer_width as i32 * 4);
            self.width = self.width.min(buffer_width);
            self.height = self.height.min(self.buffer_height);
        }
        Ok(())
    }

    unsafe fn copy(&self, sample: &IMFSample) -> windows::core::Result<Vec<u8>> {
        unsafe {
            let buffer = sample.ConvertToContiguousBuffer()?;
            let mut data = std::ptr::null_mut();
            let mut len = 0u32;
            buffer.Lock(&mut data, None, Some(&mut len))?;
            let row = self.width as usize * 4;
            let rows = self.height as usize;
            let stride = self.stride.unsigned_abs() as usize;
            let mut out = vec![0u8; row * rows];
            let src = std::slice::from_raw_parts(data, len as usize);
            for y in 0..rows {
                // A negative stride means the picture is stored bottom-up.
                let from = if self.stride < 0 {
                    self.buffer_height as usize - 1 - y
                } else {
                    y
                } * stride;
                if let Some(line) = src.get(from..from + row) {
                    out[y * row..(y + 1) * row].copy_from_slice(line);
                }
            }
            buffer.Unlock()?;
            // RGB32 is BGRA in memory with an undefined alpha byte.
            for px in out.as_chunks_mut::<4>().0 {
                px.swap(0, 2);
                px[3] = 255;
            }
            Ok(out)
        }
    }

    /// Jumps near `position` (to the key frame before it).
    pub fn seek(&mut self, position: Duration) -> Result<(), String> {
        let value = PROPVARIANT {
            Anonymous: PROPVARIANT_0 {
                Anonymous: std::mem::ManuallyDrop::new(PROPVARIANT_0_0 {
                    vt: VT_I8,
                    Anonymous: PROPVARIANT_0_0_0 {
                        hVal: (position.as_nanos() / 100) as i64,
                    },
                    ..Default::default()
                }),
            },
        };
        unsafe { self.reader.SetCurrentPosition(&GUID::zeroed(), &value) }
            .map_err(|e| e.message().to_string())
    }
}

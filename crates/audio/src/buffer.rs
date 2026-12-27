//! In-memory buffer that a background thread fills from the network while the decoder reads it.

use std::io::{self, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

/// Bytes asked for in each HTTP range request. YouTube throttles single huge requests,
/// so the file is fetched in pieces.
const CHUNK_BYTES: u64 = 1024 * 1024;
const CHUNK_TRIES: u32 = 3;

/// What the downloader needs to fetch one audio file.
#[derive(Clone, Debug)]
pub struct StreamRequest {
    pub url: String,
    /// Extra headers (User-Agent, Origin, Referer) the stream host expects.
    pub headers: Vec<(String, String)>,
    /// Full size in bytes.
    pub content_length: u64,
    /// Length of the song, used for the progress bar (the stream itself may not say).
    pub duration: Option<Duration>,
    /// Where to start (to resume a song); `None` plays from the beginning.
    pub start_at: Option<Duration>,
}

#[derive(Default)]
struct State {
    bytes: Vec<u8>,
    total: u64,
    done: bool,
    error: Option<String>,
}

/// Shared download buffer. Cloning gives another handle to the same data.
#[derive(Clone)]
pub struct StreamBuffer {
    inner: Arc<Inner>,
}

struct Inner {
    state: Mutex<State>,
    changed: Condvar,
    cancelled: AtomicBool,
}

impl StreamBuffer {
    /// Starts downloading `request` on a new thread and returns at once.
    pub fn start(agent: ureq::Agent, request: StreamRequest) -> Self {
        let buffer = StreamBuffer {
            inner: Arc::new(Inner {
                state: Mutex::new(State {
                    bytes: Vec::with_capacity(request.content_length as usize),
                    total: request.content_length,
                    ..State::default()
                }),
                changed: Condvar::new(),
                cancelled: AtomicBool::new(false),
            }),
        };
        let worker = buffer.clone();
        thread::Builder::new()
            .name("audio-download".into())
            .spawn(move || worker.download(agent, request))
            .expect("spawn download thread");
        buffer
    }

    /// Reads a file from disk on a new thread; playback can start before it is all read.
    pub fn from_file(path: std::path::PathBuf) -> io::Result<Self> {
        let total = std::fs::metadata(&path)?.len();
        let buffer = StreamBuffer {
            inner: Arc::new(Inner {
                state: Mutex::new(State {
                    bytes: Vec::with_capacity(total as usize),
                    total,
                    ..State::default()
                }),
                changed: Condvar::new(),
                cancelled: AtomicBool::new(false),
            }),
        };
        let worker = buffer.clone();
        thread::Builder::new()
            .name("audio-file".into())
            .spawn(move || worker.read_file(&path))?;
        Ok(buffer)
    }

    fn read_file(&self, path: &std::path::Path) {
        let result = std::fs::File::open(path).and_then(|mut file| {
            let mut chunk = vec![0u8; 256 * 1024];
            loop {
                if self.is_cancelled() {
                    return Ok(());
                }
                let read = file.read(&mut chunk)?;
                if read == 0 {
                    return Ok(());
                }
                self.inner
                    .state
                    .lock()
                    .unwrap()
                    .bytes
                    .extend_from_slice(&chunk[..read]);
                self.inner.changed.notify_all();
            }
        });
        let mut state = self.inner.state.lock().unwrap();
        match result {
            Ok(()) => {
                state.total = state.bytes.len() as u64;
                state.done = true;
            }
            Err(error) => state.error = Some(error.to_string()),
        }
        drop(state);
        self.inner.changed.notify_all();
    }

    /// Stops the download and wakes any reader, which then gets an error.
    pub fn cancel(&self) {
        self.inner.cancelled.store(true, Ordering::SeqCst);
        self.inner.changed.notify_all();
    }

    pub fn is_cancelled(&self) -> bool {
        self.inner.cancelled.load(Ordering::SeqCst)
    }

    pub fn total_len(&self) -> u64 {
        self.inner.state.lock().unwrap().total
    }

    /// Blocks until every byte has arrived. Fails if the download failed or was cancelled.
    pub fn wait_complete(&self) -> io::Result<()> {
        let mut state = self.inner.state.lock().unwrap();
        loop {
            if self.is_cancelled() {
                return Err(cancelled());
            }
            if let Some(error) = &state.error {
                return Err(io::Error::other(error.clone()));
            }
            if state.done {
                return Ok(());
            }
            state = self.inner.changed.wait(state).unwrap();
        }
    }

    /// Bytes received so far.
    pub fn received(&self) -> u64 {
        self.inner.state.lock().unwrap().bytes.len() as u64
    }

    /// Waits for the whole file and writes it to `path` (through a temporary file, so a
    /// failure never leaves half a song). Returns its size.
    pub fn save_to(&self, path: &std::path::Path) -> io::Result<u64> {
        self.wait_complete()?;
        let partial = path.with_extension("part");
        {
            let state = self.inner.state.lock().unwrap();
            std::fs::write(&partial, &state.bytes)?;
        }
        std::fs::rename(&partial, path)?;
        Ok(std::fs::metadata(path)?.len())
    }

    /// A reader positioned at the start of the file.
    pub fn reader(&self) -> StreamReader {
        StreamReader {
            buffer: self.clone(),
            pos: 0,
        }
    }

    fn download(&self, agent: ureq::Agent, request: StreamRequest) {
        let total = request.content_length;
        let mut start = 0u64;
        while start < total {
            if self.is_cancelled() {
                return;
            }
            let end = (start + CHUNK_BYTES).min(total) - 1;
            match fetch_range(&agent, &request, start, end) {
                Ok(chunk) if !chunk.is_empty() => {
                    start += chunk.len() as u64;
                    let mut state = self.inner.state.lock().unwrap();
                    state.bytes.extend_from_slice(&chunk);
                    drop(state);
                    self.inner.changed.notify_all();
                }
                Ok(_) => {
                    self.fail("the stream ended early".into());
                    return;
                }
                Err(error) => {
                    self.fail(error);
                    return;
                }
            }
        }
        self.inner.state.lock().unwrap().done = true;
        self.inner.changed.notify_all();
    }

    fn fail(&self, error: String) {
        log::warn!("audio download failed: {error}");
        self.inner.state.lock().unwrap().error = Some(error);
        self.inner.changed.notify_all();
    }

    /// Copies bytes at `pos` into `out`, waiting for them to arrive. Returns 0 at end of file.
    fn read_at(&self, pos: u64, out: &mut [u8]) -> io::Result<usize> {
        let mut state = self.inner.state.lock().unwrap();
        loop {
            if pos >= state.total {
                return Ok(0);
            }
            let have = state.bytes.len() as u64;
            if pos < have {
                let from = pos as usize;
                let n = out.len().min(state.bytes.len() - from);
                out[..n].copy_from_slice(&state.bytes[from..from + n]);
                return Ok(n);
            }
            // Checked after the bytes already here: a skipped song fades out with them.
            if self.is_cancelled() {
                return Err(cancelled());
            }
            if let Some(error) = &state.error {
                return Err(io::Error::other(error.clone()));
            }
            state = self.inner.changed.wait(state).unwrap();
        }
    }
}

fn cancelled() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, "playback changed")
}

fn fetch_range(
    agent: &ureq::Agent,
    request: &StreamRequest,
    start: u64,
    end: u64,
) -> Result<Vec<u8>, String> {
    let mut last_error = String::new();
    for attempt in 0..CHUNK_TRIES {
        if attempt > 0 {
            thread::sleep(Duration::from_millis(500 * u64::from(attempt)));
        }
        let mut call = agent
            .get(&request.url)
            .header("Range", format!("bytes={start}-{end}"));
        for (name, value) in &request.headers {
            call = call.header(name, value);
        }
        match call.call() {
            Ok(mut response) => {
                let status = response.status().as_u16();
                if status != 200 && status != 206 {
                    last_error = format!("HTTP {status}");
                    // 4xx other than 429 will not fix itself by retrying.
                    if (400..500).contains(&status) && status != 429 {
                        break;
                    }
                    continue;
                }
                match response
                    .body_mut()
                    .with_config()
                    .limit(CHUNK_BYTES * 2)
                    .read_to_vec()
                {
                    Ok(bytes) => return Ok(bytes),
                    Err(error) => last_error = error.to_string(),
                }
            }
            Err(error) => last_error = error.to_string(),
        }
    }
    Err(last_error)
}

/// `Read + Seek` view over a [`StreamBuffer`], as the decoder needs.
pub struct StreamReader {
    buffer: StreamBuffer,
    pos: u64,
}

impl Read for StreamReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        let n = self.buffer.read_at(self.pos, out)?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for StreamReader {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let total = self.buffer.total_len() as i64;
        let target = match to {
            SeekFrom::Start(p) => p as i64,
            SeekFrom::End(d) => total + d,
            SeekFrom::Current(d) => self.pos as i64 + d,
        };
        if target < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "seek before start",
            ));
        }
        self.pos = target as u64;
        Ok(self.pos)
    }
}

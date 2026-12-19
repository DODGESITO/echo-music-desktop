//! Whole-file downloads in 1 MB pieces, 4 at a time (like the audio player's ranges).

use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

const CHUNK: u64 = 1024 * 1024;

fn piece(
    agent: &ureq::Agent,
    url: &str,
    headers: &[(String, String)],
    from: u64,
    total: Option<u64>,
) -> Result<(Vec<u8>, u64), String> {
    let end = total.map_or(from + CHUNK, |t| (from + CHUNK).min(t)) - 1;
    let mut request = agent
        .get(url)
        .header("Range", format!("bytes={from}-{end}"));
    for (name, value) in headers {
        request = request.header(name, value);
    }
    let mut response = request.call().map_err(|e| e.to_string())?;
    let status = response.status().as_u16();
    if status != 200 && status != 206 {
        return Err(format!("HTTP {status}"));
    }
    let total = response
        .headers()
        .get("content-range")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.rsplit('/').next())
        .and_then(|v| v.parse().ok());
    let mut body = Vec::new();
    response
        .body_mut()
        .with_config()
        .limit(CHUNK * 2)
        .reader()
        .read_to_end(&mut body)
        .map_err(|e| e.to_string())?;
    let total = total.unwrap_or(body.len() as u64);
    Ok((body, total))
}

/// Downloads `url` to `target` (through a `.part` file), reporting progress 0..1.
pub fn to_file(
    agent: &ureq::Agent,
    url: &str,
    headers: &[(String, String)],
    target: &Path,
    progress: impl Fn(f32) + Sync,
) -> Result<(), String> {
    let part = target.with_extension("part");
    let (first, total) = piece(agent, url, headers, 0, None)?;
    let mut file = File::create(&part).map_err(|e| e.to_string())?;
    file.set_len(total).map_err(|e| e.to_string())?;
    file.write_all(&first).map_err(|e| e.to_string())?;
    let done = AtomicU64::new(first.len() as u64);
    progress(done.load(Ordering::Relaxed) as f32 / total.max(1) as f32);
    let offsets: Vec<u64> = (first.len() as u64..total)
        .step_by(CHUNK as usize)
        .collect();
    let next = AtomicU64::new(0);
    let file = Mutex::new(file);
    let failed = Mutex::new(None::<String>);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed) as usize;
                    let Some(&from) = offsets.get(i) else { break };
                    if failed.lock().unwrap().is_some() {
                        break;
                    }
                    match piece(agent, url, headers, from, Some(total)) {
                        Ok((bytes, _)) => {
                            let mut f = file.lock().unwrap();
                            let written = f
                                .seek(SeekFrom::Start(from))
                                .and_then(|_| f.write_all(&bytes));
                            if let Err(e) = written {
                                *failed.lock().unwrap() = Some(e.to_string());
                            }
                            let now = done.fetch_add(bytes.len() as u64, Ordering::Relaxed)
                                + bytes.len() as u64;
                            progress(now as f32 / total.max(1) as f32);
                        }
                        Err(e) => *failed.lock().unwrap() = Some(e),
                    }
                }
            });
        }
    });
    if let Some(e) = failed.into_inner().unwrap() {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    drop(file);
    let _ = std::fs::remove_file(target);
    std::fs::rename(&part, target).map_err(|e| e.to_string())
}

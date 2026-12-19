//! Fragmented MP4 (moov + moof/mdat pieces: YouTube's video-only files, Apple's canvases) to a
//! regular MP4 (one moov with the full sample table + one mdat), which Windows can seek in.
//! Samples are copied as they are. Single-track files. Port of the Kotlin `Fmp4Remuxer`.

struct Box {
    kind: [u8; 4],
    payload: Vec<u8>,
    children: Option<Vec<Box>>,
}

impl Box {
    fn leaf(kind: &[u8; 4], payload: Vec<u8>) -> Self {
        Box {
            kind: *kind,
            payload,
            children: None,
        }
    }

    fn child(&self, kind: &[u8; 4]) -> Option<&Box> {
        self.children.as_ref()?.iter().find(|b| &b.kind == kind)
    }

    fn child_mut(&mut self, kind: &[u8; 4]) -> Option<&mut Box> {
        self.children.as_mut()?.iter_mut().find(|b| &b.kind == kind)
    }

    fn write(&self, out: &mut Vec<u8>) {
        let start = out.len();
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&self.kind);
        match &self.children {
            Some(children) => children.iter().for_each(|c| c.write(out)),
            None => out.extend_from_slice(&self.payload),
        }
        let size = (out.len() - start) as u32;
        out[start..start + 4].copy_from_slice(&size.to_be_bytes());
    }
}

const CONTAINERS: [&[u8; 4]; 10] = [
    b"moov", b"trak", b"mdia", b"minf", b"stbl", b"dinf", b"mvex", b"edts", b"moof", b"traf",
];

fn u32_at(b: &[u8], at: usize) -> u32 {
    b.get(at..at + 4)
        .map_or(0, |s| u32::from_be_bytes(s.try_into().unwrap()))
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    b.get(at..at + 8)
        .map_or(0, |s| u64::from_be_bytes(s.try_into().unwrap()))
}

/// Boxes between `from` and `to`, with where each starts.
fn parse(data: &[u8], from: usize, to: usize, top: bool) -> Vec<(Box, usize)> {
    let mut list = Vec::new();
    let mut pos = from;
    while pos + 8 <= to {
        let mut size = u32_at(data, pos) as u64;
        let kind: [u8; 4] = data[pos + 4..pos + 8].try_into().unwrap();
        let mut header = 8;
        if size == 1 {
            size = u64_at(data, pos + 8);
            header = 16;
        }
        if size == 0 {
            size = (to - pos) as u64;
        }
        if size < header as u64 || pos as u64 + size > to as u64 {
            break;
        }
        let (body, end) = (pos + header, pos + size as usize);
        let item = if CONTAINERS.contains(&&kind) {
            Box {
                kind,
                payload: Vec::new(),
                children: Some(
                    parse(data, body, end, false)
                        .into_iter()
                        .map(|e| e.0)
                        .collect(),
                ),
            }
        } else if top && &kind == b"mdat" {
            // Sample data is read straight from the input.
            Box::leaf(&kind, Vec::new())
        } else {
            Box::leaf(&kind, data[body..end].to_vec())
        };
        list.push((item, pos));
        pos = end;
    }
    list
}

struct Sample {
    offset: usize,
    size: usize,
    duration: u32,
    sync: bool,
    cto: i32,
}

fn full(kind: &[u8; 4], body: impl FnOnce(&mut Vec<u8>)) -> Box {
    let mut b = vec![0u8; 4];
    body(&mut b);
    Box::leaf(kind, b)
}

fn put(b: &mut Vec<u8>, v: u32) {
    b.extend_from_slice(&v.to_be_bytes());
}

fn runs<T: PartialEq + Copy>(values: impl Iterator<Item = T>) -> Vec<(u32, T)> {
    let mut runs: Vec<(u32, T)> = Vec::new();
    for v in values {
        match runs.last_mut() {
            Some(last) if last.1 == v => last.0 += 1,
            _ => runs.push((1, v)),
        }
    }
    runs
}

pub fn is_fragmented(data: &[u8]) -> bool {
    let head = &data[..data.len().min(8192)];
    head.windows(4).any(|w| w == b"mvex" || w == b"moof")
}

pub fn remux(input: &[u8]) -> Result<Vec<u8>, String> {
    let top = parse(input, 0, input.len(), true);
    let ftyp = top
        .iter()
        .find(|e| &e.0.kind == b"ftyp")
        .map(|e| e.0.payload.clone())
        .unwrap_or_default();
    let mut moov = Box::leaf(b"none", Vec::new());
    // Re-parse moov to own it.
    for (b, start) in &top {
        if &b.kind == b"moov" {
            let size = u32_at(input, *start) as usize;
            moov = parse(input, *start, start + size, false)
                .into_iter()
                .next()
                .ok_or("no moov")?
                .0;
        }
    }
    if &moov.kind != b"moov" {
        return Err("no es un MP4 (sin moov)".into());
    }
    let trex = moov
        .child(b"mvex")
        .and_then(|m| m.child(b"trex"))
        .map(|t| t.payload.clone())
        .unwrap_or_default();
    let (trex_duration, trex_size, trex_flags) =
        (u32_at(&trex, 12), u32_at(&trex, 16), u32_at(&trex, 20));

    let mut samples = Vec::new();
    for (moof, moof_start) in top.iter().filter(|e| &e.0.kind == b"moof") {
        for traf in moof
            .children
            .iter()
            .flatten()
            .filter(|b| &b.kind == b"traf")
        {
            let Some(tfhd) = traf.child(b"tfhd").map(|b| &b.payload) else {
                continue;
            };
            let tf_flags = u32_at(tfhd, 0) & 0xFF_FFFF;
            let mut p = 8;
            let mut base = *moof_start;
            if tf_flags & 0x1 != 0 {
                base = u64_at(tfhd, p) as usize;
                p += 8;
            }
            if tf_flags & 0x2 != 0 {
                p += 4;
            }
            let (mut def_duration, mut def_size, mut def_flags) =
                (trex_duration, trex_size, trex_flags);
            if tf_flags & 0x8 != 0 {
                def_duration = u32_at(tfhd, p);
                p += 4;
            }
            if tf_flags & 0x10 != 0 {
                def_size = u32_at(tfhd, p);
                p += 4;
            }
            if tf_flags & 0x20 != 0 {
                def_flags = u32_at(tfhd, p);
            }
            for trun in traf
                .children
                .iter()
                .flatten()
                .filter(|b| &b.kind == b"trun")
            {
                let t = &trun.payload;
                let tr_flags = u32_at(t, 0) & 0xFF_FFFF;
                let count = u32_at(t, 4);
                let mut q = 8;
                let mut data_offset = 0i32;
                if tr_flags & 0x1 != 0 {
                    data_offset = u32_at(t, q) as i32;
                    q += 4;
                }
                let mut first_flags = None;
                if tr_flags & 0x4 != 0 {
                    first_flags = Some(u32_at(t, q));
                    q += 4;
                }
                let mut cursor = (base as i64 + data_offset as i64) as usize;
                for i in 0..count {
                    let mut take = |on: bool, default: u32| {
                        if on {
                            q += 4;
                            u32_at(t, q - 4)
                        } else {
                            default
                        }
                    };
                    let duration = take(tr_flags & 0x100 != 0, def_duration);
                    let size = take(tr_flags & 0x200 != 0, def_size) as usize;
                    let flags_default = if i == 0 {
                        first_flags.unwrap_or(def_flags)
                    } else {
                        def_flags
                    };
                    let flags = take(tr_flags & 0x400 != 0, flags_default);
                    let cto = take(tr_flags & 0x800 != 0, 0) as i32;
                    samples.push(Sample {
                        offset: cursor,
                        size,
                        duration,
                        sync: flags & 0x10000 == 0,
                        cto,
                    });
                    cursor += size;
                }
            }
        }
    }
    if samples.is_empty() {
        return Err("el video no tiene fragmentos".into());
    }
    let mut mdat = Vec::with_capacity(samples.iter().map(|s| s.size).sum());
    for s in &samples {
        mdat.extend_from_slice(
            input
                .get(s.offset..s.offset + s.size)
                .ok_or("muestra fuera del archivo")?,
        );
    }

    let media_duration: u64 = samples.iter().map(|s| s.duration as u64).sum();
    let movie_timescale = moov
        .child(b"mvhd")
        .map(|b| timescale(&b.payload))
        .unwrap_or(1000);
    let trak = moov.child_mut(b"trak").ok_or("sin pista")?;
    let mdia = trak.child_mut(b"mdia").ok_or("sin mdia")?;
    let mdhd = mdia.child_mut(b"mdhd").ok_or("sin mdhd")?;
    let media_timescale = timescale(&mdhd.payload).max(1);
    set_duration(&mut mdhd.payload, media_duration, 16, 24);
    let stbl = mdia
        .child_mut(b"minf")
        .and_then(|m| m.child_mut(b"stbl"))
        .ok_or("sin stbl")?;
    let stsd = stbl
        .children
        .as_mut()
        .and_then(|c| {
            c.iter()
                .position(|b| &b.kind == b"stsd")
                .map(|i| c.remove(i))
        })
        .ok_or("sin stsd")?;
    let mut table = vec![stsd];
    table.push(full(b"stts", |b| {
        let r = runs(samples.iter().map(|s| s.duration));
        put(b, r.len() as u32);
        for (n, d) in r {
            put(b, n);
            put(b, d);
        }
    }));
    if samples.iter().any(|s| s.cto != 0) {
        // Shifted to be >= 0 (classic ctts v0): at most a frame later, invisible.
        let shift = -samples.iter().map(|s| s.cto).min().unwrap_or(0).min(0);
        table.push(full(b"ctts", |b| {
            let r = runs(samples.iter().map(|s| s.cto + shift));
            put(b, r.len() as u32);
            for (n, c) in r {
                put(b, n);
                put(b, c as u32);
            }
        }));
    }
    table.push(full(b"stss", |b| {
        let mut sync: Vec<u32> = (0..samples.len())
            .filter(|&i| samples[i].sync)
            .map(|i| i as u32 + 1)
            .collect();
        if sync.is_empty() {
            sync.push(1);
        }
        put(b, sync.len() as u32);
        sync.iter().for_each(|&s| put(b, s));
    }));
    table.push(full(b"stsc", |b| {
        for v in [1, 1, samples.len() as u32, 1] {
            put(b, v);
        }
    }));
    table.push(full(b"stsz", |b| {
        put(b, 0);
        put(b, samples.len() as u32);
        samples.iter().for_each(|s| put(b, s.size as u32));
    }));
    table.push(full(b"co64", |b| {
        put(b, 1);
        b.extend_from_slice(&0u64.to_be_bytes());
    }));
    stbl.children = Some(table);
    let movie_duration = media_duration * movie_timescale / media_timescale;
    if let Some(tkhd) = trak.child_mut(b"tkhd") {
        set_duration(&mut tkhd.payload, movie_duration, 20, 28);
    }
    if let Some(children) = trak.children.as_mut() {
        children.retain(|b| &b.kind != b"edts");
    }
    if let Some(mvhd) = moov.child_mut(b"mvhd") {
        set_duration(&mut mvhd.payload, movie_duration, 16, 24);
    }
    if let Some(children) = moov.children.as_mut() {
        children.retain(|b| &b.kind != b"mvex");
    }

    let mut out = Vec::with_capacity(mdat.len() + (1 << 20));
    Box::leaf(
        b"ftyp",
        if ftyp.is_empty() {
            b"isom\0\0\x02\0isomiso2avc1mp41".to_vec()
        } else {
            ftyp
        },
    )
    .write(&mut out);
    let moov_at = out.len();
    moov.write(&mut out);
    // The chunk offset is where the samples start: right after the mdat header (16 bytes, 64-bit size).
    let data_start = out.len() as u64 + 16;
    let co64 = out[moov_at..]
        .windows(4)
        .position(|w| w == b"co64")
        .ok_or("sin co64")?
        + moov_at;
    out[co64 + 12..co64 + 20].copy_from_slice(&data_start.to_be_bytes());
    out.extend_from_slice(&1u32.to_be_bytes());
    out.extend_from_slice(b"mdat");
    out.extend_from_slice(&(16 + mdat.len() as u64).to_be_bytes());
    out.extend_from_slice(&mdat);
    Ok(out)
}

/// mdhd/mvhd timescale: version 0 has 32-bit times, version 1 64-bit.
fn timescale(payload: &[u8]) -> u64 {
    if payload.first() == Some(&1) {
        u32_at(payload, 20) as u64
    } else {
        u32_at(payload, 12) as u64
    }
}

fn set_duration(payload: &mut [u8], duration: u64, v0_at: usize, v1_at: usize) {
    if payload.first() == Some(&1) {
        if let Some(s) = payload.get_mut(v1_at..v1_at + 8) {
            s.copy_from_slice(&duration.to_be_bytes());
        }
    } else if let Some(s) = payload.get_mut(v0_at..v0_at + 4) {
        s.copy_from_slice(&(duration as u32).to_be_bytes());
    }
}

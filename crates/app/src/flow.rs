//! Music Flow (port of the Kotlin `recommend/MusicFlow.kt`): an endless feed to discover music,
//! one song at a time. It is made of radios of what you play and like, filtered and ranked so
//! the same artist doesn't repeat. The visible song plays; scrolling moves to the next one.

use crate::{App, AppWindow, later, saved_to_song, show_queue, show_toast, start_current};
use std::collections::{HashSet, VecDeque};
use std::thread;
use std::time::{Duration, Instant};
use ytmusic::Song;

const INITIAL_TARGET: usize = 12;
const PREFETCH_THRESHOLD: usize = 4;
const MAX_FETCHES_PER_LOAD: u32 = 3;
const MAX_FEED_SIZE: usize = 300;
const SEEDS_PER_BATCH: usize = 2;
const SEED_LIMIT: usize = 6;
/// Songs of the history left out with "Ocultar reproducidas recientemente".
const RECENT_EXCLUSION_LIMIT: usize = 30;
const LIKED_POOL: usize = 40;
const ARTIST_SPACING: usize = 2;
const LIKED_ARTIST_BOOST: f32 = 1.0;
const LESS_LIKE_PENALTY: f32 = 2.5;
const POSITION_DECAY: f32 = 0.02;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Source {
    /// The song that was playing when the Flow started (its first page).
    Current,
    NowPlaying,
    History,
    Liked,
    Catalog,
    Offline,
}

impl Source {
    fn weight(self) -> f32 {
        match self {
            Source::Current | Source::NowPlaying => 0.0,
            Source::History => 0.6,
            Source::Liked => 0.8,
            Source::Catalog => 0.2,
            Source::Offline => 0.4,
        }
    }
}

#[derive(Clone, Debug)]
pub struct FlowItem {
    pub song: Song,
    pub source: Source,
}

impl FlowItem {
    fn artist_key(&self) -> Option<String> {
        self.song
            .artist_id
            .clone()
            .or_else(|| self.song.artists.first().map(|a| a.to_lowercase()))
    }
}

/// Same key as the phone app: catches the same song uploaded twice.
pub fn track_key(song: &Song) -> String {
    format!("{}|{}", song.title.trim(), song.artists_text().trim()).to_lowercase()
}

/// Scores by source, liked artists and "less like this", then reorders so the same main artist
/// is never within [`ARTIST_SPACING`] songs of itself (also across the end of the feed).
pub fn rank(
    candidates: Vec<FlowItem>,
    tail_artists: &[Option<String>],
    liked_artists: &HashSet<String>,
    less_like: &HashSet<String>,
) -> Vec<FlowItem> {
    let mut scored: Vec<(FlowItem, f32)> = candidates
        .into_iter()
        .enumerate()
        .map(|(i, item)| {
            let mut score = item.source.weight() - i as f32 * POSITION_DECAY;
            if let Some(artist) = item.artist_key() {
                if liked_artists.contains(&artist) {
                    score += LIKED_ARTIST_BOOST;
                }
                if less_like.contains(&artist) {
                    score -= LESS_LIKE_PENALTY;
                }
            }
            (item, score)
        })
        .collect();
    // Stable: equal scores keep their order.
    scored.sort_by(|a, b| b.1.total_cmp(&a.1));
    let mut pool: Vec<FlowItem> = scored.into_iter().map(|(i, _)| i).collect();
    let skip = tail_artists.len().saturating_sub(ARTIST_SPACING);
    let mut recent: VecDeque<Option<String>> = tail_artists[skip..].iter().cloned().collect();
    let mut result = Vec::with_capacity(pool.len());
    while !pool.is_empty() {
        let pick = pool
            .iter()
            .position(|i| {
                let a = i.artist_key();
                a.is_none() || !recent.contains(&a)
            })
            .unwrap_or(0);
        let item = pool.remove(pick);
        recent.push_back(item.artist_key());
        while recent.len() > ARTIST_SPACING {
            recent.pop_front();
        }
        result.push(item);
    }
    result
}

/// Takes one from each list in turn.
fn interleave<T>(lists: Vec<Vec<T>>) -> Vec<T> {
    let mut iters: Vec<_> = lists.into_iter().map(Vec::into_iter).collect();
    let mut out = Vec::new();
    loop {
        let before = out.len();
        for it in iters.iter_mut() {
            if let Some(x) = it.next() {
                out.push(x);
            }
        }
        if out.len() == before {
            return out;
        }
    }
}

/// Small time-seeded shuffle (the liked pool is picked at random, like Kotlin's `shuffled`).
fn shuffle<T>(items: &mut [T]) {
    let mut x = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0x9E37_79B9_7F4A_7C15, |d| d.as_nanos() as u64)
        | 1;
    for i in (1..items.len()).rev() {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        items.swap(i, (x % (i as u64 + 1)) as usize);
    }
}

#[derive(Default)]
pub struct Flow {
    items: Vec<FlowItem>,
    selected: usize,
    started: bool,
    loading: bool,
    /// Fetches left in this load (a load stops at 3 tries without new songs).
    fetches: u32,
    error: String,
    offline: bool,
    exhausted: bool,
    generation: u64,
    seeds: VecDeque<(Song, Source)>,
    used_seeds: HashSet<String>,
    needs_catalog: bool,
    seen_ids: HashSet<String>,
    seen_keys: HashSet<String>,
    hidden: HashSet<String>,
    less_like: HashSet<String>,
    liked_artists: HashSet<String>,
    last_move: Option<Instant>,
    /// What played before Music Flow took the queue over ("Restaurar la cola anterior").
    before: Option<(Vec<Song>, usize, Duration)>,
}

// ---- Opening and loading ----

/// The Music Flow page was opened.
pub fn open(app: &mut App, ui: &AppWindow) {
    if !app.flow.started {
        reset(app, ui);
    } else {
        follow_queue(app);
        show(app, ui);
    }
}

/// "Empezar un nuevo Flow" (or the first time).
pub fn reset(app: &mut App, ui: &AppWindow) {
    let generation = app.flow.generation + 1;
    let hidden = std::mem::take(&mut app.flow.hidden);
    let less_like = std::mem::take(&mut app.flow.less_like);
    let before = app.flow.before.take();
    app.flow = Flow {
        generation,
        started: true,
        hidden,
        less_like,
        before,
        ..Flow::default()
    };
    let now = app.queue.current().cloned();
    let (history, favorites) = app
        .library
        .as_ref()
        .map(|l| (l.history().to_vec(), l.favorites().to_vec()))
        .unwrap_or_default();
    let hide_recent = app.prefs.flag(store::Flag::FlowHideRecent);
    let f = &mut app.flow;
    // "Ocultar reproducidas recientemente": the last 30 songs heard never show up.
    if hide_recent {
        f.seen_ids.extend(
            history
                .iter()
                .take(RECENT_EXCLUSION_LIMIT)
                .map(|s| s.id.clone()),
        );
    }
    f.liked_artists = favorites
        .iter()
        .map(saved_to_song)
        .filter_map(|s| {
            FlowItem {
                song: s,
                source: Source::Liked,
            }
            .artist_key()
        })
        .collect();
    if let Some(song) = now.filter(|s| !s.video_id.starts_with("local:")) {
        f.seen_ids.insert(song.video_id.clone());
        f.seen_keys.insert(track_key(&song));
        f.seeds.push_back((song.clone(), Source::NowPlaying));
        f.items.push(FlowItem {
            song,
            source: Source::Current,
        });
    }
    let recent: Vec<(Song, Source)> = history
        .iter()
        .take(SEED_LIMIT)
        .map(|s| (saved_to_song(s), Source::History))
        .collect();
    let mut pool: Vec<_> = favorites.iter().take(LIKED_POOL).collect();
    shuffle(&mut pool);
    let liked: Vec<(Song, Source)> = pool
        .into_iter()
        .take(SEED_LIMIT)
        .map(|s| (saved_to_song(s), Source::Liked))
        .collect();
    for seed in interleave(vec![recent, liked]) {
        if !seed.0.video_id.starts_with("local:")
            && !f.seeds.iter().any(|s| s.0.video_id == seed.0.video_id)
        {
            f.seeds.push_back(seed);
        }
    }
    f.needs_catalog = f.seeds.is_empty();
    f.fetches = MAX_FETCHES_PER_LOAD;
    fetch(app, ui);
    show(app, ui);
}

/// More songs when the visible one is near the end of the feed.
fn load_more(app: &mut App, ui: &AppWindow) {
    let f = &mut app.flow;
    if f.loading || f.exhausted || f.offline || f.items.len() >= MAX_FEED_SIZE {
        return;
    }
    f.fetches = MAX_FETCHES_PER_LOAD;
    fetch(app, ui);
}

/// One round: the radios of the next two seeds.
fn fetch(app: &mut App, _ui: &AppWindow) {
    let f = &mut app.flow;
    if f.loading || f.fetches == 0 {
        return;
    }
    // Out of seeds: the songs of the feed itself seed the next radios.
    if f.seeds.is_empty() && !f.needs_catalog {
        let next: Vec<(Song, Source)> = f
            .items
            .iter()
            .rev()
            .filter(|i| !f.used_seeds.contains(&i.song.video_id))
            .take(SEEDS_PER_BATCH * 2)
            .map(|i| (i.song.clone(), i.source))
            .collect();
        f.seeds.extend(next);
    }
    let mut batch = Vec::new();
    while batch.len() < SEEDS_PER_BATCH {
        let Some(seed) = f.seeds.pop_front() else {
            break;
        };
        if f.used_seeds.insert(seed.0.video_id.clone()) {
            batch.push(seed);
        }
    }
    let catalog = std::mem::take(&mut f.needs_catalog);
    if batch.is_empty() && !catalog {
        f.exhausted = true;
        return;
    }
    f.fetches -= 1;
    f.loading = true;
    let (yt, generation) = (app.yt.clone(), f.generation);
    thread::spawn(move || {
        let mut batch = batch;
        let mut extra = Vec::new();
        let mut failed = None;
        if catalog {
            match yt.home() {
                Ok(page) => {
                    let songs: Vec<Song> = page
                        .shelves
                        .iter()
                        .flat_map(|s| s.items.iter())
                        .filter_map(|i| i.song.clone())
                        .collect();
                    let mut seeds = songs.into_iter().map(|s| (s, Source::Catalog));
                    batch.extend(seeds.by_ref().take(SEEDS_PER_BATCH));
                    extra.extend(seeds.take(SEED_LIMIT - SEEDS_PER_BATCH));
                }
                Err(e) => failed = Some(e.to_string()),
            }
        }
        let mut radios = Vec::new();
        for (seed, source) in &batch {
            match yt.radio(&seed.video_id) {
                Ok(songs) => radios.push((*source, songs)),
                Err(e) => failed = Some(e.to_string()),
            }
        }
        later(move |app, ui| {
            if app.flow.generation != generation {
                return;
            }
            app.flow.loading = false;
            app.flow.seeds.extend(extra);
            fetched(app, ui, radios, failed);
        });
    });
}

fn fetched(
    app: &mut App,
    ui: &AppWindow,
    radios: Vec<(Source, Vec<Song>)>,
    failed: Option<String>,
) {
    let got_any = !radios.is_empty();
    let lists = radios
        .into_iter()
        .map(|(source, songs)| {
            crate::blocks::filter_songs(app, songs, false)
                .into_iter()
                .map(|song| FlowItem { song, source })
                .collect()
        })
        .collect();
    let added = append(app, interleave(lists));
    if !got_any && let Some(error) = failed {
        log::warn!("music flow: {error}");
        if app.flow.items.len() <= 1 {
            append_offline(app, ui);
        }
        if app.flow.items.is_empty() {
            app.flow.error = if looks_offline(&error) {
                "Estás sin conexión. Conéctate a internet para descubrir música nueva."
            } else {
                "No se pudieron cargar las sugerencias."
            }
            .into();
        }
        show(app, ui);
        return;
    }
    let f = &app.flow;
    let wanted = if f.started && f.items.len() < INITIAL_TARGET {
        true
    } else {
        added == 0
    };
    if wanted && f.fetches > 0 && !f.exhausted {
        fetch(app, ui);
    }
    if app.flow.items.is_empty() && !app.flow.loading {
        app.flow.error =
            "Aún no hay nada que descubrir. Escucha algunas canciones o vuelve a intentarlo."
                .into();
    }
    // The first songs arrived: play the visible one.
    if app.flow.items.len() == added && added > 0 {
        select(app, ui, 0);
    }
    show(app, ui);
}

/// Filters, ranks and appends; returns how many songs were added.
fn append(app: &mut App, raw: Vec<FlowItem>) -> usize {
    let f = &mut app.flow;
    let room = MAX_FEED_SIZE.saturating_sub(f.items.len());
    let mut batch_ids = HashSet::new();
    let mut batch_keys = HashSet::new();
    let candidates: Vec<FlowItem> = raw
        .into_iter()
        .filter(|i| {
            let key = track_key(&i.song);
            !i.song.video_id.is_empty()
                && !i.song.unavailable
                && !f.seen_ids.contains(&i.song.video_id)
                && !f.seen_keys.contains(&key)
                && !f.hidden.contains(&i.song.video_id)
                && batch_ids.insert(i.song.video_id.clone())
                && batch_keys.insert(key)
        })
        .collect();
    let tail: Vec<Option<String>> = f
        .items
        .iter()
        .rev()
        .take(ARTIST_SPACING)
        .rev()
        .map(FlowItem::artist_key)
        .collect();
    let ranked: Vec<FlowItem> = rank(candidates, &tail, &f.liked_artists, &f.less_like)
        .into_iter()
        .take(room)
        .collect();
    for item in &ranked {
        f.seen_ids.insert(item.song.video_id.clone());
        f.seen_keys.insert(track_key(&item.song));
    }
    let added = ranked.len();
    if added > 0 {
        f.error.clear();
    }
    let owns = owns_queue(app);
    if owns {
        app.queue.append(ranked.iter().map(|i| i.song.clone()));
    }
    app.flow.items.extend(ranked);
    added
}

/// No internet: the downloaded songs, so the Flow still plays something.
fn append_offline(app: &mut App, ui: &AppWindow) {
    let mut songs: Vec<FlowItem> = app
        .downloads
        .as_ref()
        .map(|d| d.songs())
        .unwrap_or_default()
        .into_iter()
        .map(|d| FlowItem {
            song: Song {
                video_id: d.id,
                title: d.title,
                artists: vec![d.artist],
                thumbnail: Some(d.thumbnail).filter(|t| !t.is_empty()),
                duration: d.duration.map(Duration::from_secs),
                ..Song::default()
            },
            source: Source::Offline,
        })
        .collect();
    shuffle(&mut songs);
    let before = app.flow.items.len();
    let added = append(app, songs);
    if added > 0 {
        app.flow.offline = true;
        app.flow.exhausted = true;
        if before == 0 {
            select(app, ui, 0);
        }
    }
}

// ---- Moving through the feed ----

/// True while the queue is this Flow's songs (so moving just jumps inside it).
fn owns_queue(app: &App) -> bool {
    let queue = app.queue.songs();
    !queue.is_empty()
        && !app.queue.is_shuffled()
        && queue.len() <= app.flow.items.len()
        && queue
            .iter()
            .zip(&app.flow.items)
            .all(|(q, f)| q.video_id == f.song.video_id)
}

/// Shows `index` and plays it ("Reproducción automática"; off, it plays on the play button).
fn select(app: &mut App, ui: &AppWindow, index: usize) {
    if !app.prefs.flag(store::Flag::FlowAutoplay) {
        if index < app.flow.items.len() {
            app.flow.selected = index;
            if app.flow.items.len() - index <= PREFETCH_THRESHOLD {
                load_more(app, ui);
            }
            show(app, ui);
        }
        return;
    }
    play_selected(app, ui, index);
}

/// Plays `index` of the Flow.
pub fn play_selected(app: &mut App, ui: &AppWindow, index: usize) {
    let Some(item) = app.flow.items.get(index).cloned() else {
        return;
    };
    app.flow.selected = index;
    if app.flow.items.len() - index <= PREFETCH_THRESHOLD {
        load_more(app, ui);
    }
    if app
        .queue
        .current()
        .is_some_and(|s| s.video_id == item.song.video_id)
    {
        show(app, ui);
        return;
    }
    if owns_queue(app) && app.queue.jump(index) {
        show_queue(app, ui);
        start_current(app, ui, None);
    } else {
        // Music Flow takes the queue over: keep what was there to give it back later.
        if app.flow.before.is_none()
            && let Some(index) = app.queue.index()
        {
            let position = app.engine.status().position;
            app.flow.before = Some((app.queue.songs().to_vec(), index, position));
        }
        let songs: Vec<Song> = app.flow.items.iter().map(|i| i.song.clone()).collect();
        app.queue.set(songs, index, false);
        app.autoplay = false;
        app.radio_loading = None;
        app.resume = None;
        show_queue(app, ui);
        start_current(app, ui, None);
    }
    show(app, ui);
}

/// Previous or next song (buttons, wheel and arrow keys). Fast wheels move one song at a time.
pub fn step(app: &mut App, ui: &AppWindow, delta: i32) {
    if app
        .flow
        .last_move
        .is_some_and(|t| t.elapsed() < Duration::from_millis(350))
    {
        return;
    }
    app.flow.last_move = Some(Instant::now());
    let target = app.flow.selected as i64 + delta as i64;
    let len = app.flow.items.len();
    // Past the last song, once nothing more comes: Kotlin's "Has llegado al final" page.
    if target as usize == len && len > 0 && app.flow.exhausted && !app.flow.loading {
        app.flow.selected = len;
        show(app, ui);
        return;
    }
    if target < 0 || target as usize >= len {
        if delta > 0 {
            load_more(app, ui);
        }
        return;
    }
    select(app, ui, target as usize);
}

/// "Avance automático" off: the Flow stops at the end of each song.
pub fn stops_at_song_end(app: &App) -> bool {
    app.flow.started && owns_queue(app) && !app.prefs.flag(store::Flag::FlowAutoNext)
}

/// The queue moved on by itself (a song ended): the Flow follows.
fn follow_queue(app: &mut App) {
    if owns_queue(app)
        && let Some(index) = app.queue.index()
    {
        app.flow.selected = index;
    }
}

/// Called when another song starts.
pub fn song_changed(app: &mut App, ui: &AppWindow) {
    if !app.flow.started || ui.get_page() != crate::Page::Flow {
        return;
    }
    let before = app.flow.selected;
    follow_queue(app);
    if app.flow.selected != before && app.flow.items.len() - app.flow.selected <= PREFETCH_THRESHOLD
    {
        load_more(app, ui);
    }
    show(app, ui);
}

/// A failed request that means there is no internet (not a YouTube error).
fn looks_offline(error: &str) -> bool {
    let e = error.to_lowercase();
    [
        "connect",
        "conex",
        "dns",
        "resolve",
        "timed out",
        "tiempo",
        "network",
        "red ",
    ]
    .iter()
    .any(|w| e.contains(w))
}

/// "Cerrar Music Flow": back to where the user was.
fn close(app: &mut App, ui: &AppWindow) {
    match app.back.pop() {
        Some(view) if view != crate::View::Page(crate::Page::Flow) => {
            crate::open_view(app, ui, view, false);
        }
        _ => crate::open_view(app, ui, crate::View::Page(crate::Page::Home), false),
    }
}

/// "Restaurar la cola anterior": what played before Music Flow, where it was left.
fn restore(app: &mut App, ui: &AppWindow) {
    let Some((songs, index, position)) = app.flow.before.take() else {
        return;
    };
    app.queue.set(songs, index, false);
    app.autoplay = false;
    app.radio_loading = None;
    show_queue(app, ui);
    start_current(app, ui, Some(position));
    show_toast(ui, "Cola anterior restaurada".into());
    show(app, ui);
}

/// Buttons beside the song and on the top bar.
pub fn action(app: &mut App, ui: &AppWindow, action: &str) {
    match action {
        "close" => return close(app, ui),
        "restore" => return restore(app, ui),
        _ => {}
    }
    let Some(item) = app.flow.items.get(app.flow.selected).cloned() else {
        if action == "restart" {
            reset(app, ui);
        }
        return;
    };
    let is_current = app
        .queue
        .current()
        .is_some_and(|s| s.video_id == item.song.video_id);
    match action {
        // Once this call ends: the button takes the app state too, and taking it twice at the
        // same time closed the app.
        "play" if is_current => crate::desktop::after(ui, |ui| ui.invoke_toggle_play()),
        "play" => {
            let index = app.flow.selected;
            app.flow.selected = usize::MAX;
            play_selected(app, ui, index);
        }
        "like" => {
            if !is_current {
                let index = app.flow.selected;
                select(app, ui, index);
            }
            crate::toggle_like(app, ui);
        }
        // "No me interesa": never again in this Flow, and on to the next one.
        "hide" => {
            app.flow.hidden.insert(item.song.video_id.clone());
            show_toast(ui, "Gracias, Flow se ajustará".into());
            app.flow.last_move = None;
            step(app, ui, 1);
        }
        // "Menos como esto": that artist goes to the back from now on.
        "less" => {
            if let Some(artist) = item.artist_key() {
                app.flow.less_like.insert(artist);
            }
            show_toast(ui, "Gracias, Flow se ajustará".into());
        }
        // "No recomendar nunca más": a "No me gusta" for good (radios and Inicio too).
        "never" => {
            app.flow.hidden.insert(item.song.video_id.clone());
            crate::blocks::dislike(app, ui, &item.song);
            if !is_current {
                show_toast(ui, format!("No volverás a ver \"{}\"", item.song.title));
            }
            app.flow.last_move = None;
            step(app, ui, 1);
        }
        "add" => {
            crate::menu::add_to_playlist(app, ui, item.song);
            return;
        }
        "artist" => {
            if let Some(id) = item.song.artist_id.clone() {
                crate::open_view(
                    app,
                    ui,
                    crate::View::Detail(crate::Target::Artist(id)),
                    true,
                );
            }
            return;
        }
        "radio" => {
            close(app, ui);
            crate::play_songs(app, ui, vec![item.song], 0, true);
            return;
        }
        "restart" => reset(app, ui),
        _ => {}
    }
    show(app, ui);
}

pub fn show(app: &App, ui: &AppWindow) {
    let f = &app.flow;
    let item = f.items.get(f.selected);
    ui.set_flow_has_item(item.is_some());
    if let Some(item) = item {
        let song = &item.song;
        ui.set_flow_title(song.title.as_str().into());
        ui.set_flow_artist(song.artists_text().into());
        ui.set_flow_cover(
            song.thumbnail
                .as_deref()
                .map(|t| ytmusic::resize_thumbnail(t, 720))
                .unwrap_or_default()
                .into(),
        );
        ui.set_flow_backdrop(
            song.thumbnail
                .as_deref()
                .map(crate::art::blurred_url)
                .unwrap_or_default()
                .into(),
        );
        ui.set_flow_duration(
            song.duration
                .map(crate::format_time)
                .unwrap_or_default()
                .into(),
        );
        ui.set_flow_liked(
            app.library
                .as_ref()
                .is_some_and(|l| l.is_favorite(&song.video_id)),
        );
        let current = app
            .queue
            .current()
            .is_some_and(|s| s.video_id == song.video_id);
        ui.set_flow_is_current(current);
    }
    let at_end = !f.items.is_empty() && f.selected == f.items.len();
    // The end page counts as one more page once nothing else comes.
    let pages = f.items.len() + usize::from(f.exhausted && !f.loading && !f.items.is_empty());
    ui.set_flow_can_prev(f.selected > 0 && !f.items.is_empty());
    ui.set_flow_can_next(f.selected + 1 < pages);
    let status = if item.is_some() || at_end {
        String::new()
    } else if !f.error.is_empty() {
        f.error.clone()
    } else {
        "Aún no hay nada que descubrir. Escucha algunas canciones o vuelve a intentarlo."
            .to_string()
    };
    ui.set_flow_status(status.into());
    // Kotlin: "Buscando música para ti…" while the first songs load.
    ui.set_flow_loading((f.loading || !f.started) && f.items.len() <= 1 && !at_end);
    ui.set_flow_loading_more(f.loading && f.items.len() > 1);
    ui.set_flow_end(at_end);
    ui.set_flow_offline(f.offline);
    ui.set_flow_can_restore(f.before.is_some());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, artist: &str, source: Source) -> FlowItem {
        FlowItem {
            song: Song {
                video_id: id.into(),
                title: id.into(),
                artists: vec![artist.into()],
                ..Song::default()
            },
            source,
        }
    }

    #[test]
    fn same_artist_is_spread_out() {
        let items = vec![
            item("1", "A", Source::History),
            item("2", "A", Source::History),
            item("3", "A", Source::History),
            item("4", "B", Source::History),
            item("5", "C", Source::History),
        ];
        let ranked = rank(items, &[], &HashSet::new(), &HashSet::new());
        let ids: Vec<&str> = ranked.iter().map(|i| i.song.video_id.as_str()).collect();
        assert_eq!(ids, ["1", "4", "5", "2", "3"]);
    }

    #[test]
    fn liked_artists_first_and_less_like_last() {
        let items = vec![
            item("x", "X", Source::Catalog),
            item("l", "Loved", Source::Catalog),
            item("m", "Meh", Source::Liked),
        ];
        let liked = HashSet::from(["loved".to_string()]);
        let less = HashSet::from(["meh".to_string()]);
        let ranked = rank(items, &[], &liked, &less);
        let ids: Vec<&str> = ranked.iter().map(|i| i.song.video_id.as_str()).collect();
        assert_eq!(ids, ["l", "x", "m"]);
    }

    #[test]
    fn interleaves_lists() {
        assert_eq!(
            interleave(vec![vec![1, 2, 3], vec![10], vec![20, 21]]),
            [1, 10, 20, 2, 21, 3]
        );
    }
}

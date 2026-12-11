//! Lyrics drawer: fetches the playing song's lyrics when the drawer is open and follows the
//! playback position. Port of the Kotlin lyrics panel.

use crate::{App, AppWindow, LyricRow, later, show_toast};
use lyrics::{Lyrics, Provider, Request};
use slint::{ModelRc, SharedString, VecModel};
use std::rc::Rc;
use std::thread;
use std::time::Duration;
use ytmusic::Song;

#[derive(Default)]
pub struct LyricsState {
    pub open: bool,
    /// Song the shown lyrics (or the search in progress) belong to.
    song_id: String,
    lyrics: Option<Lyrics>,
    current: i32,
    /// Bumped on every new search, so late answers for another song are ignored.
    token: u64,
}

pub fn init(ui: &AppWindow) {
    let names: Vec<SharedString> = Provider::ALL.iter().map(|p| p.name().into()).collect();
    ui.set_lyric_providers(ModelRc::new(VecModel::from(names)));
}

fn request(song: &Song) -> Request {
    Request {
        video_id: song.video_id.clone(),
        title: song.title.clone(),
        artist: song.artists.join(", "),
        album: song.album.clone(),
        duration_secs: song.duration.map_or(0, |d| d.as_secs() as u32),
    }
}

pub fn shown(app: &mut App, ui: &AppWindow, open: bool) {
    app.lyrics.open = open;
    if open {
        load(app, ui);
    }
}

/// Called when another song starts.
pub fn song_changed(app: &mut App, ui: &AppWindow) {
    if app.lyrics.open {
        load(app, ui);
    }
}

fn load(app: &mut App, ui: &AppWindow) {
    let Some(song) = app.queue.current().cloned() else {
        clear(app, ui, "Nada sonando.");
        return;
    };
    if app.lyrics.song_id == song.video_id {
        return;
    }
    app.lyrics.song_id = song.video_id.clone();
    clear(app, ui, "Buscando la letra…");
    app.lyrics.token += 1;
    let token = app.lyrics.token;
    let client = app.lyrics_client.clone();
    thread::spawn(move || {
        let found = client.fetch(&request(&song));
        later(move |app, ui| {
            if app.lyrics.token != token {
                return;
            }
            match found {
                Some(lyrics) => show(app, ui, lyrics),
                None => clear(app, ui, "No encontramos la letra de esta canción."),
            }
        });
    });
}

fn clear(app: &mut App, ui: &AppWindow, status: &str) {
    app.lyrics.lyrics = None;
    app.lyrics.current = -1;
    ui.set_lyric_lines(ModelRc::default());
    ui.set_lyric_current(-1);
    ui.set_lyric_synced(false);
    ui.set_lyric_provider("".into());
    ui.set_lyric_status(status.into());
}

fn show(app: &mut App, ui: &AppWindow, lyrics: Lyrics) {
    let rows: Vec<LyricRow> = lyrics
        .lines
        .iter()
        .map(|l| LyricRow {
            text: l.text.as_str().into(),
            sub: SharedString::default(),
            time_ms: l.time_ms.clamp(-1, i32::MAX as i64) as i32,
            background: l.background,
            second_voice: l.agent.as_deref().is_some_and(|a| a == "v2"),
        })
        .collect();
    ui.set_lyric_lines(ModelRc::from(Rc::new(VecModel::from(rows))));
    ui.set_lyric_synced(lyrics.synced);
    ui.set_lyric_provider(lyrics.provider.name().into());
    ui.set_lyric_status(
        if lyrics.synced {
            ""
        } else {
            "Esta letra no va sincronizada con la canción."
        }
        .into(),
    );
    app.lyrics.current = -1;
    ui.set_lyric_current(-1);
    app.lyrics.lyrics = Some(lyrics);
    follow(app, ui, app.engine.status().position);
}

/// Highlights the line sung at `position` (called from the status timer).
pub fn follow(app: &mut App, ui: &AppWindow, position: Duration) {
    if !app.lyrics.open {
        return;
    }
    let Some(lyrics) = &app.lyrics.lyrics else {
        return;
    };
    // A little early, so the line lights up as it is sung rather than after.
    let at = position.as_millis() as i64 + 150;
    let current = lyrics.line_at(at).map_or(-1, |i| i as i32);
    if current != app.lyrics.current {
        app.lyrics.current = current;
        ui.set_lyric_current(current);
    }
}

pub fn seek(app: &mut App, ms: i32) {
    if ms >= 0 && app.resume.is_none() {
        app.engine.seek(Duration::from_millis(ms as u64));
    }
}

pub fn pick_provider(app: &mut App, ui: &AppWindow, index: i32) {
    let Some(provider) = Provider::ALL.get(index as usize).copied() else {
        return;
    };
    let Some(song) = app.queue.current().cloned() else {
        return;
    };
    ui.set_lyric_status(format!("Buscando en {}…", provider.name()).into());
    app.lyrics.token += 1;
    let token = app.lyrics.token;
    let client = app.lyrics_client.clone();
    thread::spawn(move || {
        let req = request(&song);
        let found = client.fetch_from(provider, &req);
        if let Some(l) = &found {
            client.remember(&req, l.clone());
        }
        later(move |app, ui| {
            if app.lyrics.token != token {
                return;
            }
            match found {
                Some(lyrics) => show(app, ui, lyrics),
                None => {
                    let had = app.lyrics.lyrics.as_ref().is_some_and(|l| l.synced);
                    ui.set_lyric_status(
                        if had {
                            ""
                        } else {
                            "No encontramos la letra de esta canción."
                        }
                        .into(),
                    );
                    show_toast(
                        ui,
                        format!("{} no tiene la letra de esta canción.", provider.name()),
                    );
                }
            }
        });
    });
}

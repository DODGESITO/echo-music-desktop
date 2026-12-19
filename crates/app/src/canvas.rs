//! Canvas: the short looping video some songs have as cover (Spotify with your account, else
//! Apple Music), shown in the expanded player. Port of the Kotlin `CanvasService`.

use crate::{App, later, video_view};
use video::player::{Player, Timing};
use ytmusic::Song;

pub fn start(app: &mut App, song: &Song) {
    let generation = video_view::generation(app);
    let song = song.clone();
    let agent = app.agent.clone();
    let cache = app.dir.join("canvas_cache");
    let spotify = crate::spotify_view::client(app);
    std::thread::spawn(move || {
        let artist = song.artists.join(", ");
        let spotify_url = spotify.and_then(|s| match s.canvas_for(&song.title, &artist) {
            Ok(url) => url,
            Err(e) => {
                log::info!("Spotify Canvas: {e}");
                None
            }
        });
        let Some(path) = video::canvas::file_for(&agent, &cache, spotify_url, &song) else {
            return;
        };
        later(move |app, _| {
            if video_view::generation(app) != generation {
                return;
            }
            let on_frame = video_view::frame_sink(generation, |ui, image| {
                ui.set_np_canvas(image);
                ui.set_np_has_canvas(true);
            });
            let player = Player::start(path, Timing::Loop, on_frame, |_| {});
            video_view::set_canvas_player(app, player);
        });
    });
}

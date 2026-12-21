//! Favorite and download marks shown on every song row (the heart, the download check and the
//! download spinner of the Kotlin `SongListItem`). They are kept apart from `App` so the rows can
//! ask while Slint draws, even if `App` is in use.

use crate::{App, AppWindow, Marks};
use slint::ComponentHandle;
use std::cell::RefCell;
use std::collections::HashSet;

#[derive(Default)]
struct State {
    favorites: HashSet<String>,
    downloaded: HashSet<String>,
    downloading: HashSet<String>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

fn has(id: &str, pick: fn(&State) -> &HashSet<String>) -> bool {
    !id.is_empty() && STATE.with(|s| s.try_borrow().is_ok_and(|s| pick(&s).contains(id)))
}

pub fn init(ui: &AppWindow) {
    let marks = ui.global::<Marks>();
    marks.on_favorite(|id, _| has(id.as_str(), |s| &s.favorites));
    marks.on_downloaded(|id, _| has(id.as_str(), |s| &s.downloaded));
    marks.on_downloading(|id, _| has(id.as_str(), |s| &s.downloading));
}

/// Reads the marks again from the library and the downloads, and redraws the rows if they changed.
pub fn refresh(app: &App, ui: &AppWindow) {
    let favorites: HashSet<String> = app
        .library
        .as_ref()
        .map(|l| l.favorites().iter().map(|s| s.id.clone()).collect())
        .unwrap_or_default();
    let downloaded: HashSet<String> = crate::offline::downloaded_songs(app)
        .into_iter()
        .map(|s| s.video_id)
        .collect();
    let downloading = app.downloading.clone();
    let changed = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let changed =
            s.favorites != favorites || s.downloaded != downloaded || s.downloading != downloading;
        *s = State {
            favorites,
            downloaded,
            downloading,
        };
        changed
    });
    if changed {
        let marks = ui.global::<Marks>();
        marks.set_revision(marks.get_revision().wrapping_add(1));
    }
}

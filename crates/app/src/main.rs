// No console window in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod account;
mod ai;
mod appearance;
mod art;
mod backup;
mod blocks;
mod canvas;
mod comments_view;
mod connect;
mod desktop;
mod echofind_view;
mod flow;
mod login;
mod lyrics_view;
mod marks;
mod menu;
mod offline;
mod playlist_edit;
mod queue;
mod scrobble;
mod settings_view;
mod sound;
mod sponsor;
mod spotify_view;
mod together_view;
mod updates;
mod video_view;

use audio::{AudioEngine, PlaybackState, StreamRequest};
use queue::Queue;
use slint::{
    Color, ComponentHandle, Model, ModelRc, SharedString, Timer, TimerMode, VecModel, Weak,
};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;
use std::time::Duration;
use store::{
    Flag, Library, Playlists, Preferences, RepeatMode, SavedSong, SessionArtist, SessionSong,
};
use ytmusic::{Item, ItemKind, Shelf, Song, YtMusic, http_agent};

slint::include_modules!();

const TOAST_TIME: Duration = Duration::from_secs(4);
/// How often the queue and position are saved while playing.
const SESSION_SAVE_EVERY: Duration = Duration::from_secs(15);
/// Pages remembered by the back button.
const BACK_LIMIT: usize = 30;
const SHELF_COLUMN_ROWS: usize = 4;
const UNAVAILABLE: &str = "Esta canción no está disponible en tu país.";
/// Unplayable songs skipped in a row before giving up (so a dead queue doesn't spin).
const MAX_SKIPS: u32 = 5;

/// Where the user is. Detail pages are fetched again when going back to them.
#[derive(Clone, Debug, PartialEq)]
enum View {
    Page(Page),
    Detail(Target),
}

#[derive(Clone, Debug, PartialEq)]
enum Target {
    Album(String),
    Playlist(String),
    Artist(String),
    Category {
        params: String,
        title: String,
    },
    /// A playlist saved in Biblioteca, by id.
    Saved(String),
}

/// UI-thread state. Worker threads only touch `yt` and `engine` and send results back with
/// `slint::invoke_from_event_loop`.
struct App {
    ui: Weak<AppWindow>,
    yt: Arc<YtMusic>,
    engine: Arc<AudioEngine>,
    agent: ureq::Agent,
    dir: PathBuf,
    /// `None` if the file exists but could not be read: then nothing is written over it.
    library: Option<Library>,
    playlists: Option<Playlists>,
    prefs: Preferences,
    prefs_dirty: bool,
    equalizer: store::EqualizerSettings,
    /// Loudness YouTube reported for the song playing (for normalization).
    loudness: Option<f64>,
    sleep: Option<sound::Sleep>,
    /// Audio devices found when Ajustes was opened.
    outputs: Vec<audio::OutputDevice>,
    /// Windows was told not to sleep because music is playing.
    #[cfg(windows)]
    awake: bool,
    /// Song whose best part is being looked for.
    best_part: Option<String>,
    sponsor: sponsor::Sponsor,
    /// `None` if the file could not be read (then nothing is written over it).
    downloads: Option<store::Downloads>,
    local: Option<store::LocalLibrary>,
    /// Songs being downloaded, by video id.
    downloading: HashSet<String>,
    /// Playlist being downloaded song by song ("Descargar playlist").
    playlist_download: Option<playlist_edit::PlaylistDownload>,
    /// Cover of the open playlist as YouTube gave it (kept when saving it to the library).
    detail_thumbnail: Option<String>,
    /// Looking for music files on this PC.
    scanning: bool,
    /// Asking YouTube for the names of files called by video id.
    naming_files: bool,
    scrobble: scrobble::Tracker,
    scrobble_settings: store::ScrobbleSettings,
    /// Last.fm token waiting for the user to approve Echo Music in the browser.
    lastfm_token: Option<String>,
    stats: Option<store::Stats>,
    blocks: Option<store::ContentBlocks>,
    connect: connect::Connect,

    queue: Queue,
    repeat: RepeatMode,
    shuffle: bool,
    /// The queue is a radio or a single song: keep it going with related songs at the end.
    autoplay: bool,
    /// "Radio Infinita (Automix)" and "Resplandor Ambiental": on until turned off, like Kotlin.
    automix: bool,
    ambient_glow: bool,
    #[cfg(windows)]
    headphones: desktop::headphones::Paused,
    radio_loading: Option<String>,
    /// Saved position to resume from when the restored song is first played.
    resume: Option<Duration>,
    ended_token: Option<u64>,
    error_token: Option<u64>,
    /// Where the current song was started, and whether its address was already asked for again.
    started_at: Option<Duration>,
    reloaded: bool,
    /// Unplayable songs skipped since the last one that played.
    skipped: u32,

    /// Song lists the UI can play by name ("search", "detail", "home/2", ...).
    lists: HashMap<String, Vec<Song>>,
    /// Songs shown as cards, by video id.
    card_songs: HashMap<String, Song>,
    playlist_ids: Vec<String>,

    view: View,
    back: Vec<View>,
    search_generation: u64,
    detail_generation: u64,
    home_loaded: bool,
    explore_loaded: bool,

    /// Signed-in YouTube Music account.
    account: Option<store::Account>,
    /// Browser sign-in window in progress.
    login: Option<login::Login>,
    syncing: bool,
    account_library: account::AccountLibrary,

    lyrics_client: Arc<lyrics::LyricsClient>,
    lyrics: lyrics_view::LyricsState,
    comments: comments_view::CommentsState,
    flow: flow::Flow,
    spotify: spotify_view::State,
    echofind: echofind_view::State,
    together: together_view::State,
    np: video_view::State,
    update: updates::State,

    /// Song the open "⋯" menu is about.
    menu: Option<menu::MenuTarget>,
    /// Playlist ids in the "add to playlist" window, in order.
    picker_ids: Vec<String>,
    /// Songs the playlist window adds all at once ("Guardar cola en una playlist").
    picker_batch: Vec<Song>,

    /// Tray, media panel and other Windows integration.
    desktop: desktop::Desktop,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Runs `f` with the app state. Never call it from inside another `with_app`.
fn with_app<R>(f: impl FnOnce(&mut App, &AppWindow) -> R) -> Option<R> {
    APP.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let app = borrow.as_mut()?;
        let ui = app.ui.upgrade()?;
        Some(f(app, &ui))
    })
}

/// Runs `f` on the UI thread with the app state (from worker threads).
fn later(f: impl FnOnce(&mut App, &AppWindow) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || {
        with_app(f);
    });
}

fn main() {
    let start_hidden = std::env::args().any(|a| a == desktop::startup::MINIMIZED_ARG);
    // Already open (maybe hidden in the tray): show that one instead of opening a second copy.
    let only_copy = desktop::single::acquire(!start_hidden, || {
        let _ = slint::invoke_from_event_loop(|| {
            with_app(desktop::show_window);
        });
    });
    if !only_copy {
        return;
    }
    // The mini player and island are created as quiet popups (see desktop::native).
    #[cfg(windows)]
    if let Err(e) = slint::BackendSelector::new()
        .backend_name("winit".into())
        .with_winit_window_attributes_hook(desktop::native::adjust_attributes)
        .select()
    {
        log::warn!("window backend: {e}");
    }
    let agent = http_agent();
    let engine = match AudioEngine::new(agent.clone()) {
        Ok(engine) => Arc::new(engine),
        Err(error) => {
            eprintln!("Echo Music: {error}");
            std::process::exit(1);
        }
    };
    let dir = store::data_dir();
    let prefs = Preferences::load(&dir).unwrap_or_else(|e| {
        log::warn!("preferences: {e}");
        Preferences::load(&std::env::temp_dir().join("echo-music-none")).expect("empty preferences")
    });
    let yt = Arc::new(YtMusic::new(agent.clone(), blocks::content_locale(&prefs)));
    if updates::install_pending_on_start(&prefs, start_hidden) {
        return;
    }
    let library = Library::load(&dir)
        .map_err(|e| log::warn!("library: {e}"))
        .ok();
    let playlists = Playlists::load(&dir)
        .map_err(|e| log::warn!("playlists: {e}"))
        .ok();
    let downloads = store::Downloads::load(&dir)
        .map_err(|e| log::warn!("downloads: {e}"))
        .ok();
    let local = store::LocalLibrary::load(&dir)
        .map_err(|e| log::warn!("local library: {e}"))
        .ok();
    let scrobble_settings = prefs.scrobble();
    let connect = connect::Connect::new(&dir);
    let stats = store::Stats::load(&dir)
        .map_err(|e| log::warn!("stats: {e}"))
        .ok();
    let blocks = store::ContentBlocks::load(&dir)
        .map_err(|e| log::warn!("blocked: {e}"))
        .ok();

    let ui = AppWindow::new().expect("create window");
    art::init(&ui, agent.clone());
    marks::init(&ui);
    #[cfg(windows)]
    desktop::headphones::start();
    let (accent, background) = appearance::saved(&prefs);
    appearance::set(accent, background);
    appearance::theme_window!("main", ui);
    ui.set_ap_accent(accent as i32);
    ui.set_ap_background(background as i32);
    ui.set_volume(prefs.volume());
    engine.set_volume(prefs.volume());
    ui.set_shuffle(prefs.shuffle());
    ui.set_repeat(repeat_number(prefs.repeat_mode()));
    let (width, height) = prefs.window_size();

    APP.with(|cell| {
        *cell.borrow_mut() = Some(App {
            ui: ui.as_weak(),
            yt: yt.clone(),
            engine: engine.clone(),
            agent: agent.clone(),
            dir,
            library,
            playlists,
            repeat: prefs.repeat_mode(),
            shuffle: prefs.shuffle(),
            prefs,
            prefs_dirty: false,
            equalizer: store::EqualizerSettings::default(),
            loudness: None,
            sleep: None,
            outputs: Vec::new(),
            #[cfg(windows)]
            awake: false,
            best_part: None,
            sponsor: sponsor::Sponsor::default(),
            downloads,
            local,
            downloading: HashSet::new(),
            playlist_download: None,
            detail_thumbnail: None,
            scanning: false,
            naming_files: false,
            scrobble: scrobble::Tracker::default(),
            scrobble_settings,
            lastfm_token: None,
            stats,
            blocks,
            connect,
            queue: Queue::default(),
            autoplay: false,
            automix: true,
            ambient_glow: true,
            #[cfg(windows)]
            headphones: Default::default(),
            radio_loading: None,
            resume: None,
            ended_token: None,
            error_token: None,
            started_at: None,
            reloaded: false,
            skipped: 0,
            lists: HashMap::new(),
            card_songs: HashMap::new(),
            playlist_ids: Vec::new(),
            view: View::Page(Page::Home),
            back: Vec::new(),
            search_generation: 0,
            detail_generation: 0,
            home_loaded: false,
            explore_loaded: false,
            account: None,
            login: None,
            syncing: false,
            account_library: Default::default(),
            lyrics_client: lyrics::LyricsClient::new(yt.clone()),
            lyrics: Default::default(),
            comments: Default::default(),
            flow: Default::default(),
            spotify: Default::default(),
            echofind: Default::default(),
            together: Default::default(),
            np: Default::default(),
            update: Default::default(),
            menu: None,
            picker_ids: Vec::new(),
            picker_batch: Vec::new(),
            desktop: Default::default(),
        })
    });

    wire_callbacks(&ui);
    with_app(|app, ui| {
        restore_session(app, ui);
        account::init(app, ui);
        spotify_view::init(app);
        // Test hook: ECHO_MUSIC_SPOTIFY_LINK imports that public playlist on start.
        if let Ok(link) = std::env::var("ECHO_MUSIC_SPOTIFY_LINK") {
            spotify_view::import_link(app, ui, &link);
        }
        // Test hook: ECHO_MUSIC_TOGETHER_JOIN="CODE" joins that room on start.
        if let Ok(code) = std::env::var("ECHO_MUSIC_TOGETHER_JOIN") {
            together_view::open(app, ui);
            together_view::join(app, ui, &code);
        }
        lyrics_view::init(app, ui);
        show_home_top(app, ui);
        load_home(app, ui);
    });
    let _status_timer = start_status_timer(&ui);
    // Test hook: ECHO_MUSIC_SNAPSHOT=<file.png> saves what the window shows after
    // ECHO_MUSIC_SNAPSHOT_DELAY seconds (12 by default) and quits. Works without a screen.
    // ECHO_MUSIC_SIZE=<width>x<height> sets the window size first (logical pixels).
    if let Some((w, h)) = std::env::var("ECHO_MUSIC_SIZE")
        .ok()
        .and_then(|s| s.split_once('x').map(|(w, h)| (w.parse(), h.parse())))
        .and_then(|(w, h)| Some((w.ok()?, h.ok()?)))
    {
        // After the saved window size is restored.
        let weak = ui.as_weak();
        slint::Timer::single_shot(Duration::from_secs(3), move || {
            if let Some(ui) = weak.upgrade() {
                ui.window().set_size(slint::LogicalSize::new(w, h));
            }
        });
    }
    let _snapshot_timer = std::env::var_os("ECHO_MUSIC_SNAPSHOT").map(|path| {
        let delay = std::env::var("ECHO_MUSIC_SNAPSHOT_DELAY")
            .ok()
            .and_then(|d| d.parse().ok())
            .unwrap_or(12);
        let weak = ui.as_weak();
        let timer = slint::Timer::default();
        timer.start(
            slint::TimerMode::SingleShot,
            Duration::from_secs(delay),
            move || {
                if let Some(ui) = weak.upgrade() {
                    save_snapshot(&ui, std::path::Path::new(&path));
                }
                let _ = slint::quit_event_loop();
                std::process::exit(0);
            },
        );
        timer
    });
    let _session_timer = start_session_timer();
    // Test hook: ECHO_MUSIC_DEMO="query" searches and plays the first result on start.
    if let Ok(query) = std::env::var("ECHO_MUSIC_DEMO") {
        run_demo(&ui, query);
    }
    // Test hooks: ECHO_MUSIC_LYRICS=1 / ECHO_MUSIC_COMMENTS=1 / ECHO_MUSIC_QUEUE=1 open the
    // expanded player on that tab.
    for (var, tab) in [
        ("ECHO_MUSIC_QUEUE", 0),
        ("ECHO_MUSIC_LYRICS", 1),
        ("ECHO_MUSIC_COMMENTS", 2),
    ] {
        if std::env::var_os(var).is_some() {
            ui.invoke_open_np_tab(tab);
        }
    }
    // Test hook: ECHO_MUSIC_OPEN="album:ID" (or artist:, playlist:, saved:, page:explore,
    // flow:play+like, player:toggle+best-part, page:settings, page:library/N, dialog:eq|echofind|wrapped|ai|spotify|login|newlist|together) opens that page on start.
    if let Ok(spec) = std::env::var("ECHO_MUSIC_OPEN") {
        with_app(|app, ui| open_spec(app, ui, &spec));
    }
    if !start_hidden {
        ui.show().expect("show window");
    }
    // Set after showing: before that, the window system picks its own first size.
    ui.window().set_size(slint::LogicalSize::new(
        width.clamp(900, 3840) as f32,
        height.clamp(600, 2160) as f32,
    ));
    with_app(sound::init);
    with_app(|app, ui| {
        scrobble::show_settings(app, ui);
        blocks::show_settings(app, ui);
        settings_view::show(app, ui);
        offline::scan_on_start(app, ui);
        connect::init(app, ui);
    });
    with_app(|app, ui| desktop::init(app, ui, !start_hidden));
    with_app(updates::init);
    // Keeps running with the window hidden in the tray, until "Salir".
    slint::run_event_loop_until_quit().expect("run event loop");

    with_app(|app, _| {
        together_view::shutdown(app);
        save_session(app);
        save_prefs(app);
        if let Some(login) = app.login.take() {
            login.cancel();
        }
        updates::on_exit(app);
    });
}

fn wire_callbacks(ui: &AppWindow) {
    ui.on_upd_check_now(|| {
        with_app(|app, ui| updates::check(app, ui, true));
    });
    ui.on_upd_restart(|| {
        with_app(|app, _| updates::restart_now(app));
    });
    ui.on_upd_banner_action(|action| {
        with_app(|app, ui| updates::banner_action(app, ui, &action));
    });
    ui.on_upd_open_page(|| {
        with_app(|app, _| updates::open_page(app));
    });
    ui.on_upd_options_changed(|| {
        with_app(updates::options_changed);
    });
    ui.on_system_options_changed(|| {
        with_app(desktop::options_changed);
    });
    ui.on_shortcut(|name| {
        with_app(|app, ui| desktop::shortcut(app, ui, &name));
    });
    ui.on_library_action(|action, x, y| {
        with_app(|app, ui| menu::library_action(app, ui, &action, x, y));
    });
    ui.on_now_action(|action, x, y| {
        with_app(|app, ui| menu::now_action(app, ui, &action, x, y));
    });
    ui.on_song_menu(|key, index, x, y| {
        with_app(|app, ui| menu::open(app, ui, &key, index.max(0) as usize, x, y));
    });
    ui.on_detail_action(|action| {
        with_app(|app, ui| playlist_edit::action(app, ui, &action));
    });
    ui.on_rename_confirm(|name| {
        with_app(|app, ui| playlist_edit::rename(app, ui, &name));
    });
    ui.on_song_action(|key, index, action| {
        with_app(|app, ui| menu::row_action(app, ui, &key, index.max(0) as usize, &action));
    });
    ui.on_audio_options_changed(|| {
        with_app(sound::options_changed);
    });
    ui.on_appearance_changed(|| {
        with_app(|app, ui| {
            let accent = ui
                .get_ap_accent()
                .clamp(0, appearance::ACCENTS.len() as i32 - 1) as usize;
            let background =
                ui.get_ap_background()
                    .clamp(0, appearance::BACKGROUNDS.len() as i32 - 1) as usize;
            appearance::set(accent, background);
            app.prefs.set_theme(
                appearance::ACCENTS[accent].0,
                appearance::BACKGROUNDS[background].0,
            );
            app.prefs_dirty = true;
        });
    });
    ui.on_show_equalizer(|| {
        with_app(sound::show_equalizer);
    });
    ui.on_eq_toggled(|on| {
        with_app(|app, ui| sound::eq_toggled(app, ui, on));
    });
    ui.on_eq_preset_picked(|name| {
        with_app(|app, ui| sound::eq_preset(app, ui, &name));
    });
    ui.on_eq_band_moved(|band, gain| {
        with_app(|app, ui| sound::eq_band(app, ui, band.max(0) as usize, gain));
    });
    ui.on_sleep_menu(|x, y| {
        with_app(|app, ui| sound::open_sleep_menu(app, ui, x, y));
    });
    ui.on_listenbrainz_save(|token| {
        with_app(|app, ui| scrobble::listenbrainz_save(app, ui, token.to_string()));
    });
    ui.on_lastfm_save_keys(|key, secret| {
        with_app(|app, ui| {
            scrobble::lastfm_save_keys(app, ui, key.to_string(), secret.to_string())
        });
    });
    ui.on_lastfm_connect(|| {
        with_app(scrobble::lastfm_connect);
    });
    ui.on_lastfm_finish(|| {
        with_app(scrobble::lastfm_finish);
    });
    ui.on_lastfm_disconnect(|| {
        with_app(scrobble::lastfm_disconnect);
    });
    ui.on_show_wrapped(|| {
        with_app(scrobble::show_wrapped);
    });
    ui.on_wrapped_reset(|| {
        with_app(scrobble::reset_stats);
    });
    ui.on_playback_options_changed(|| {
        with_app(settings_view::options_changed);
    });
    ui.on_together_auto_changed(|| {
        with_app(settings_view::together_auto_changed);
    });
    ui.on_settings_action(|action| {
        with_app(|app, ui| settings_view::action(app, ui, &action));
    });
    ui.on_sleep_set(|action| {
        with_app(|app, ui| sound::sleep_action(app, ui, &action));
    });
    ui.on_content_options_changed(|| {
        with_app(blocks::options_changed);
    });
    ui.on_unblock_artist(|index| {
        with_app(|app, ui| blocks::unblock_artist(app, ui, index.max(0) as usize));
    });
    ui.on_undislike(|index| {
        with_app(|app, ui| blocks::undislike(app, ui, index.max(0) as usize));
    });
    ui.on_cn_toggled(|on| {
        with_app(|app, ui| connect::set_enabled(app, ui, on));
    });
    ui.on_cn_share_toggled(|on| {
        with_app(|app, ui| connect::set_share_account(app, ui, on));
    });
    ui.on_cn_pair(|index| {
        with_app(|app, ui| connect::start_pairing(app, ui, index.max(0) as usize));
    });
    ui.on_cn_cancel_pairing(|| {
        with_app(connect::cancel_pairing);
    });
    ui.on_cn_submit_code(|code| {
        with_app(|app, ui| connect::submit_incoming_code(app, ui, code.to_string()));
    });
    ui.on_cn_dismiss_incoming(|| {
        with_app(connect::dismiss_incoming);
    });
    ui.on_cn_unpair(|| {
        with_app(connect::unpair);
    });
    ui.on_cn_sync(|| {
        with_app(connect::sync_now);
    });
    ui.on_cn_send_to_phone(|| {
        with_app(connect::play_on_phone);
    });
    ui.on_cn_play_here(|| {
        with_app(connect::play_here);
    });
    ui.on_cn_remote(|action| {
        with_app(|app, ui| connect::remote_action(app, ui, &action));
    });
    ui.on_backup_export(|| {
        with_app(backup::export);
    });
    ui.on_backup_import(|| {
        with_app(backup::import);
    });
    ui.on_local_add_folder(|| {
        let owner = with_app(|_, ui| desktop::hwnd(ui.window())).flatten();
        thread::spawn(move || {
            if let Some(folder) = desktop::folder::pick(owner, "Elige una carpeta con música") {
                later(move |app, ui| offline::add_folder(app, ui, folder));
            }
        });
    });
    ui.on_local_rescan(|| {
        with_app(offline::scan);
    });
    ui.on_local_remove_folder(|index| {
        with_app(|app, ui| offline::remove_folder(app, ui, index.max(0) as usize));
    });
    ui.on_local_use_music_dir(|| {
        with_app(|app, ui| {
            if let Some(dir) = offline::music_dir() {
                offline::add_folder(app, ui, dir);
            }
        });
    });
    ui.on_local_search(|_| {
        with_app(show_library);
    });
    ui.on_explore_refresh(|| {
        with_app(load_explore);
    });
    ui.on_local_shuffle(|| {
        with_app(offline::shuffle_play);
    });
    ui.on_menu_action(|action| {
        with_app(|app, ui| menu::action(app, ui, &action));
    });
    ui.on_picker_pick(|index| {
        with_app(|app, ui| menu::pick(app, ui, index.max(0) as usize));
    });
    ui.on_picker_create(|title| {
        with_app(|app, ui| menu::create(app, ui, &title));
    });
    ui.on_ai_start(|mode, text, count| {
        with_app(|app, ui| ai::start(app, ui, mode, text.to_string(), count));
    });
    ui.on_flow_step(|delta| {
        with_app(|app, ui| flow::step(app, ui, delta));
    });
    ui.on_output_picked(|index| {
        with_app(|app, ui| settings_view::output_picked(app, ui, index));
    });
    ui.on_lyric_move(|ms| {
        with_app(|app, ui| lyrics_view::move_lines(app, ui, ms));
    });
    ui.on_flow_action(|action| {
        with_app(|app, ui| flow::action(app, ui, &action));
    });
    ui.on_np_show(|| {
        with_app(video_view::show);
    });
    ui.on_np_close(|| {
        with_app(video_view::close);
    });
    ui.on_np_toggle_video(|| {
        with_app(video_view::toggle_video);
    });
    ui.on_lt_show(|| {
        with_app(together_view::open);
    });
    ui.on_lt_close(|| {
        with_app(|_, ui| ui.set_lt_open(false));
    });
    ui.on_lt_create(|| {
        with_app(together_view::create);
    });
    ui.on_lt_join(|code| {
        with_app(|app, ui| together_view::join(app, ui, &code));
    });
    ui.on_lt_leave(|| {
        with_app(together_view::leave);
    });
    ui.on_lt_resync(|| {
        with_app(together_view::resync);
    });
    ui.on_lt_answer(|id, accept| {
        with_app(|app, ui| together_view::answer(app, ui, &id, accept));
    });
    ui.on_lt_make_host(|id| {
        with_app(|app, ui| together_view::make_host(app, ui, &id));
    });
    ui.on_lt_kick(|id| {
        with_app(|app, ui| together_view::kick(app, ui, &id));
    });
    ui.on_lt_send_chat(|text| {
        with_app(|app, ui| together_view::send_chat(app, ui, &text));
    });
    ui.on_lt_settings_changed(|| {
        with_app(together_view::settings_changed);
    });
    ui.on_ef_show(|| {
        with_app(echofind_view::open);
    });
    ui.on_ef_start(|| {
        with_app(echofind_view::start);
    });
    ui.on_ef_close(|| {
        with_app(echofind_view::close);
    });
    ui.on_ef_play_found(|| {
        with_app(echofind_view::play_found);
    });
    ui.on_ef_search_found(|| {
        with_app(echofind_view::search_found);
    });
    ui.on_ef_play_history(|i| {
        with_app(|app, ui| echofind_view::play_history(app, ui, i as usize));
    });
    ui.on_ef_remove_history(|i| {
        with_app(|app, ui| echofind_view::remove_history(app, ui, i as usize));
    });
    ui.on_ef_search_history(|i| {
        with_app(|app, ui| echofind_view::search_history(app, ui, i as usize));
    });
    ui.on_sp_sign_in(|| {
        with_app(spotify_view::sign_in);
    });
    ui.on_sp_cancel(|| {
        with_app(spotify_view::cancel);
    });
    ui.on_sp_sign_out(|| {
        with_app(spotify_view::sign_out);
    });
    ui.on_sp_reload(|| {
        with_app(spotify_view::reload);
    });
    ui.on_sp_open(|i| {
        with_app(|app, ui| spotify_view::open(app, ui, i as usize, false));
    });
    ui.on_sp_refresh(|i| {
        with_app(|app, ui| spotify_view::open(app, ui, i as usize, true));
    });
    ui.on_sp_import(|text| {
        with_app(|app, ui| spotify_view::import_link(app, ui, &text));
    });
    ui.on_comments_shown(|open| {
        with_app(|app, ui| comments_view::shown(app, ui, open));
    });
    ui.on_comment_action(|i| {
        with_app(|app, ui| comments_view::action(app, ui, i.max(0) as usize));
    });
    ui.on_comment_load_more(|| {
        with_app(comments_view::load_more);
    });
    ui.on_lyrics_shown(|open| {
        with_app(|app, ui| lyrics_view::shown(app, ui, open));
    });
    ui.on_lyric_seek(|ms| {
        with_app(|app, _| lyrics_view::seek(app, ms));
    });
    ui.on_lyric_pick_provider(|i| {
        with_app(|app, ui| lyrics_view::pick_provider(app, ui, i));
    });
    ui.on_lyric_toggle_translate(|| {
        with_app(lyrics_view::toggle_translate);
    });
    ui.on_lyric_toggle_romanize(|| {
        with_app(lyrics_view::toggle_romanize);
    });
    ui.on_lyrics_options_changed(|| {
        with_app(lyrics_view::options_changed);
    });
    ui.on_save_translation(|service, language, model, key| {
        with_app(|app, ui| {
            lyrics_view::save_translation(app, ui, service, &language, &model, &key)
        });
    });
    ui.on_clear_translation_key(|| {
        with_app(lyrics_view::clear_translation_key);
    });
    ui.on_login_browser(|| {
        with_app(account::login_browser);
    });
    ui.on_login_cancel(|| {
        with_app(account::cancel_login);
    });
    ui.on_login_cookie(|cookie| {
        with_app(|app, ui| account::connect(app, ui, cookie.to_string()));
    });
    ui.on_logout(|| {
        with_app(account::logout);
    });
    ui.on_sync_now(|| {
        with_app(account::sync);
    });
    ui.on_library_reload(|| {
        with_app(|app, ui| {
            account::load_library(app, true);
            show_library(app, ui);
        });
    });
    ui.on_search(|query| {
        with_app(|app, ui| search(app, ui, query.trim().to_string()));
    });
    ui.on_play_list(|key, index| {
        with_app(|app, ui| play_list(app, ui, &key, index.max(0) as usize));
    });
    ui.on_open_card(|card| {
        with_app(|app, ui| open_card(app, ui, &card));
    });
    ui.on_play_playlist_card(|index| {
        with_app(|app, ui| play_saved_playlist(app, ui, index.max(0) as usize));
    });
    ui.on_download_playlist_card(|index| {
        with_app(|app, ui| {
            if let Some(id) = app.playlist_ids.get(index.max(0) as usize).cloned() {
                playlist_edit::download_saved(app, ui, &id);
            }
        });
    });
    ui.on_open_playlist(|index| {
        with_app(|app, ui| {
            if let Some(id) = app.playlist_ids.get(index.max(0) as usize).cloned() {
                open_view(app, ui, View::Detail(Target::Saved(id)), true);
            }
        });
    });
    ui.on_page_shown(|page| {
        with_app(|app, ui| page_shown(app, ui, page));
    });
    ui.on_go_back(|| {
        with_app(|app, ui| {
            if let Some(view) = app.back.pop() {
                open_view(app, ui, view, false);
            }
        });
    });
    ui.on_retry(|| {
        with_app(|app, ui| match app.view.clone() {
            View::Page(Page::Explore) => load_explore(app, ui),
            View::Detail(target) => load_detail(app, ui, target),
            _ => load_home(app, ui),
        });
    });
    ui.on_play_detail(|shuffle| {
        with_app(|app, ui| {
            set_shuffle(app, ui, shuffle);
            let songs = app.lists.get("detail").cloned().unwrap_or_default();
            let first = songs.iter().position(|s| !s.unavailable).unwrap_or(0);
            play_songs(app, ui, songs, first, false);
        });
    });
    ui.on_detail_radio(|| {
        with_app(|app, ui| {
            let seed = app
                .lists
                .get("detail")
                .and_then(|s| s.iter().find(|s| !s.unavailable));
            if let Some(seed) = seed.cloned() {
                play_songs(app, ui, vec![seed], 0, true);
            }
        });
    });
    ui.on_library_tab_changed(|_| {
        with_app(show_library);
    });
    ui.on_toggle_play(|| {
        with_app(|app, ui| {
            // The user decided: a later reconnection of the headphones must not resume alone.
            #[cfg(windows)]
            app.headphones.forget();
            let status = app.engine.status();
            match status.state {
                // Nothing loaded yet (restored session, error or end): start the current song.
                PlaybackState::Idle | PlaybackState::Ended if app.queue.current().is_some() => {
                    let resume = app.resume.take();
                    start_current(app, ui, resume);
                }
                _ => app.engine.toggle(),
            }
        });
    });
    ui.on_previous(|| {
        with_app(|app, ui| {
            let status = app.engine.status();
            match app.queue.previous_index() {
                // Like most players: "previous" first restarts the current song.
                _ if status.position > Duration::from_secs(3) => app.engine.seek(Duration::ZERO),
                Some(i) => {
                    app.queue.jump(i);
                    start_current(app, ui, None);
                }
                None => app.engine.seek(Duration::ZERO),
            }
        });
    });
    ui.on_next(|| {
        with_app(play_next);
    });
    ui.on_seek(|fraction| {
        with_app(|app, ui| {
            let fraction = fraction.clamp(0.0, 1.0);
            if app.resume.is_some() {
                // Restored song not loaded yet: move the saved spot.
                if let Some(duration) = app.queue.current().and_then(|s| s.duration) {
                    let position = duration.mul_f32(fraction);
                    app.resume = Some(position);
                    ui.set_progress(fraction);
                    ui.set_position_text(format_time(position).into());
                }
            } else if let Some(duration) = app.engine.status().duration {
                app.engine.seek(duration.mul_f32(fraction));
            }
        });
    });
    ui.on_volume_changed(|v| {
        with_app(|app, _| {
            app.engine.set_volume(v);
            app.prefs.set_volume(v);
            app.prefs_dirty = true;
        });
    });
    ui.on_toggle_like(|| {
        with_app(toggle_like);
    });
    ui.on_toggle_shuffle(|| {
        with_app(|app, ui| {
            let on = !app.shuffle;
            set_shuffle(app, ui, on);
            app.queue.set_shuffle(on);
            show_queue(app, ui);
        });
    });
    ui.on_cycle_repeat(|| {
        with_app(|app, ui| {
            app.repeat = app.repeat.next();
            app.prefs.set_repeat_mode(app.repeat);
            save_prefs(app);
            ui.set_repeat(repeat_number(app.repeat));
            update_controls(app, ui);
        });
    });
    ui.on_format_time(|fraction| {
        with_app(|app, _| {
            let duration = app
                .engine
                .status()
                .duration
                .or_else(|| app.queue.current().and_then(|s| s.duration))
                .unwrap_or_default();
            format_time(duration.mul_f32(fraction.clamp(0.0, 1.0)))
        })
        .unwrap_or_default()
        .into()
    });
}

// ---- Navigation ----

fn open_view(app: &mut App, ui: &AppWindow, view: View, remember: bool) {
    if remember && app.view != view {
        app.back.push(app.view.clone());
        if app.back.len() > BACK_LIMIT {
            app.back.remove(0);
        }
    }
    app.view = view.clone();
    ui.set_can_back(!app.back.is_empty());
    match view {
        View::Page(page) => {
            ui.set_page(page);
            refresh_page(app, ui, page);
        }
        View::Detail(target) => {
            ui.set_page(Page::Detail);
            load_detail(app, ui, target);
        }
    }
}

/// The page changed in the UI (sidebar or search box).
fn page_shown(app: &mut App, ui: &AppWindow, page: Page) {
    let same = match &app.view {
        View::Page(p) => *p == page,
        View::Detail(_) => page == Page::Detail,
    };
    if !same {
        open_view(app, ui, View::Page(page), true);
    }
}

/// The greeting and "Escuchado recientemente" of Home.
fn show_home_top(app: &mut App, ui: &AppWindow) {
    ui.set_greeting(
        match desktop::native::hour() {
            5..=11 => "Buenos días",
            12..=18 => "Buenas tardes",
            _ => "Buenas noches",
        }
        .into(),
    );
    let recent: Vec<Song> = app
        .library
        .as_ref()
        .map(|l| l.history().iter().take(8).map(saved_to_song).collect())
        .unwrap_or_default();
    ui.set_recent(rows(&recent));
    app.lists.insert("recent".into(), recent);
}

fn refresh_page(app: &mut App, ui: &AppWindow, page: Page) {
    if page == Page::Home {
        show_home_top(app, ui);
    }
    match page {
        Page::Home if !app.home_loaded => load_home(app, ui),
        Page::Explore if !app.explore_loaded => load_explore(app, ui),
        Page::Library => show_library(app, ui),
        Page::Flow => flow::open(app, ui),
        Page::Settings => settings_view::show(app, ui),
        _ => {}
    }
}

fn open_card(app: &mut App, ui: &AppWindow, card: &CardData) {
    let id = card.id.to_string();
    let target = match card.kind {
        0 => {
            if let Some(song) = app.card_songs.get(&id).cloned() {
                play_songs(app, ui, vec![song], 0, true);
            }
            return;
        }
        1 => Target::Album(id),
        2 => {
            let saved = format!("yt_{}", id.trim_start_matches("VL"));
            if app
                .playlists
                .as_ref()
                .is_some_and(|p| p.get(&saved).is_some())
            {
                Target::Saved(saved)
            } else {
                Target::Playlist(id)
            }
        }
        3 => Target::Artist(id),
        4 => Target::Category {
            params: card.params.to_string(),
            title: card.title.to_string(),
        },
        _ => Target::Saved(id),
    };
    open_view(app, ui, View::Detail(target), true);
}

fn open_spec(app: &mut App, ui: &AppWindow, spec: &str) {
    let (kind, id) = spec.split_once(':').unwrap_or((spec, ""));
    let view = match kind {
        "album" => View::Detail(Target::Album(id.into())),
        "artist" => View::Detail(Target::Artist(id.into())),
        "playlist" => View::Detail(Target::Playlist(id.into())),
        "saved" => View::Detail(Target::Saved(id.into())),
        // Only shows the window: Echo Find never starts listening from here.
        "dialog" => {
            match id {
                "eq" => sound::show_equalizer(app, ui),
                "echofind" => echofind_view::open(app, ui),
                "wrapped" => scrobble::show_wrapped(app, ui),
                "ai" => ui.set_ai_mode(0),
                "spotify" => spotify_view::open_import(app, ui),
                "login" => ui.set_login_open(true),
                "newlist" => menu::action(app, ui, "lib-new-empty"),
                "together" => together_view::open(app, ui),
                "player" => ui.set_np_open(true),
                "player-lyrics" => desktop::after(ui, |ui| ui.invoke_open_np_tab(1)),
                "update" => updates::preview_banner(app, ui),
                _ => {}
            }
            return;
        }
        // Opens Music Flow and presses its buttons one by one, as clicks do ("flow:play+like").
        "flow" => {
            press_flow_buttons(ui, id);
            View::Page(Page::Flow)
        }
        // Plays the current song in the expanded player and presses its buttons one by one.
        "player" => {
            press_player_buttons(ui, id);
            desktop::after(ui, |ui| ui.invoke_open_np_tab(0));
            return;
        }
        "page" => {
            if let Some(tab) = id.strip_prefix("library") {
                ui.set_library_tab(tab.trim_start_matches('/').parse().unwrap_or(0));
            }
            if let Some(tab) = id.strip_prefix("settings/") {
                ui.set_settings_tab(tab.parse().unwrap_or(0));
            }
            View::Page(match id {
                "explore" => Page::Explore,
                "flow" => Page::Flow,
                id if id.starts_with("settings") => Page::Settings,
                id if id.starts_with("library") => Page::Library,
                _ => Page::Home,
            })
        }
        _ => return,
    };
    open_view(app, ui, view, true);
}

/// Test hook: once the Flow's song plays, one button every two seconds.
fn press_flow_buttons(ui: &AppWindow, names: &str) {
    let mut names: std::collections::VecDeque<String> =
        names.split('+').map(str::to_string).collect();
    let weak = ui.as_weak();
    let timer = Timer::default();
    timer.start(TimerMode::Repeated, Duration::from_secs(2), move || {
        let Some(ui) = weak.upgrade() else { return };
        let state = || {
            format!(
                "\"{}\" current={} playing={}",
                ui.get_flow_title(),
                ui.get_flow_is_current(),
                ui.get_playing()
            )
        };
        if !ui.get_flow_has_item() {
            return;
        }
        eprintln!("flow test: {}", state());
        if let Some(name) = names.pop_front() {
            eprintln!("flow test: press {name}");
            match name.as_str() {
                "next" => ui.invoke_flow_step(1),
                "previous" => ui.invoke_flow_step(-1),
                name => ui.invoke_flow_action(name.into()),
            }
        }
    });
    // Leaked on purpose: lives for the whole run.
    std::mem::forget(timer);
}

/// Test hook ("player:lyrics+toggle+best-part+move=500+output=1"): one button every 3 seconds.
fn press_player_buttons(ui: &AppWindow, names: &str) {
    let mut names: std::collections::VecDeque<String> =
        names.split('+').map(str::to_string).collect();
    let weak = ui.as_weak();
    let timer = Timer::default();
    timer.start(TimerMode::Repeated, Duration::from_secs(3), move || {
        let Some(ui) = weak.upgrade() else { return };
        let engine = with_app(|app, _| app.engine.status());
        eprintln!(
            "player test: \"{}\" {} {:?} format={} line={} offset={} translated={} toast={}",
            ui.get_now().title,
            ui.get_position_text(),
            engine.map(|s| (s.state, s.error)),
            ui.get_format_text(),
            ui.get_lyric_current(),
            ui.get_lyric_offset(),
            ui.get_lyric_translate_on(),
            ui.get_toast(),
        );
        if ui.get_loading() {
            return;
        }
        let Some(name) = names.pop_front() else {
            return;
        };
        eprintln!("player test: press {name}");
        let (name, value) = name.split_once('=').unwrap_or((name.as_str(), ""));
        let value: i32 = value.parse().unwrap_or(0);
        match name {
            "toggle" => ui.invoke_toggle_play(),
            "next" => ui.invoke_next(),
            "lyrics" => ui.invoke_open_np_tab(1),
            "translate" => ui.invoke_lyric_toggle_translate(),
            "move" => ui.invoke_lyric_move(value),
            "output" => ui.invoke_output_picked(value),
            "seek" => ui.invoke_seek(value as f32 / 100.0),
            name => ui.invoke_now_action(name.into(), 0.0, 0.0),
        }
    });
    // Leaked on purpose: lives for the whole run.
    std::mem::forget(timer);
}

// ---- Pages ----

fn search(app: &mut App, ui: &AppWindow, query: String) {
    if query.is_empty() {
        return;
    }
    if app.view != View::Page(Page::Search) {
        open_view(app, ui, View::Page(Page::Search), true);
    }
    app.search_generation += 1;
    let generation = app.search_generation;
    ui.set_results_title(format!("Resultados para \u{201c}{query}\u{201d}").into());
    ui.set_results(ModelRc::default());
    ui.set_search_message(SharedString::new());
    ui.set_searching(true);

    let yt = app.yt.clone();
    thread::spawn(move || {
        let result = yt.search_songs(&query);
        later(move |app, ui| {
            if app.search_generation != generation {
                return;
            }
            ui.set_searching(false);
            match result {
                Ok(songs) => {
                    let songs = blocks::filter_songs(app, songs, true);
                    if songs.is_empty() {
                        ui.set_search_message("No se encontraron canciones.".into());
                    }
                    ui.set_results(rows(&songs));
                    app.lists.insert("search".into(), songs);
                }
                Err(error) => {
                    log::warn!("search failed: {error}");
                    ui.set_search_message(
                        network_message(&error, "No se pudo buscar. Intenta de nuevo.").into(),
                    );
                }
            }
        });
    });
}

fn load_home(app: &mut App, ui: &AppWindow) {
    ui.set_home_loading(true);
    ui.set_home_message(SharedString::new());
    let yt = app.yt.clone();
    thread::spawn(move || {
        let result = yt.home();
        later(move |app, ui| {
            ui.set_home_loading(false);
            match result {
                Ok(page) => {
                    app.home_loaded = true;
                    ui.set_home(shelves(app, "home", &page.shelves));
                }
                Err(error) => {
                    log::warn!("home failed: {error}");
                    ui.set_home_message(
                        network_message(&error, "No se pudo cargar el inicio.").into(),
                    );
                }
            }
        });
    });
}

/// Content filters or locale changed: Inicio and Explorar load again, and so does the search.
fn reload_content(app: &mut App, ui: &AppWindow) {
    app.home_loaded = false;
    app.explore_loaded = false;
    load_home(app, ui);
    let query = ui.get_query().to_string();
    if !query.trim().is_empty() {
        search(app, ui, query);
    }
}

/// Explorar → Descubrir like Kotlin's DiscoverPane: "Lanzamientos nuevos", the charts and the
/// moods and genres as chips. The three load at once; each part is left out if it fails.
fn load_explore(app: &mut App, ui: &AppWindow) {
    if ui.get_explore_loading() {
        return;
    }
    ui.set_explore_loading(true);
    ui.set_explore_message(SharedString::new());
    let yt = app.yt.clone();
    thread::spawn(move || {
        let (releases, charts, moods) = thread::scope(|s| {
            let releases = s.spawn(|| yt.new_releases());
            let charts = s.spawn(|| yt.charts());
            let moods = s.spawn(|| yt.moods_and_genres());
            (
                releases.join().unwrap_or(Ok(Vec::new())),
                charts.join().unwrap_or(Ok(Vec::new())),
                moods.join().unwrap_or(Ok(Default::default())),
            )
        });
        later(move |app, ui| {
            ui.set_explore_loading(false);
            let mut list = Vec::new();
            let mut failed = 0;
            match releases {
                Ok(items) if !items.is_empty() => list.push(Shelf {
                    title: "Lanzamientos nuevos".into(),
                    items,
                }),
                Ok(_) => {}
                Err(e) => {
                    log::warn!("new releases: {e}");
                    failed += 1;
                }
            }
            match charts {
                Ok(charts) => list.extend(charts),
                Err(e) => {
                    log::warn!("charts: {e}");
                    failed += 1;
                }
            }
            match moods {
                Ok(page) => list.extend(page.shelves),
                Err(e) => {
                    log::warn!("moods: {e}");
                    failed += 1;
                }
            }
            if list.is_empty() {
                ui.set_explore(ModelRc::default());
                ui.set_explore_message(
                    if failed > 0 {
                        "No se pudo cargar Descubrir"
                    } else {
                        "Descubrir no tiene nada que mostrar ahora."
                    }
                    .into(),
                );
                return;
            }
            app.explore_loaded = true;
            ui.set_explore(shelves(app, "explore", &list));
        });
    });
}

fn load_detail(app: &mut App, ui: &AppWindow, target: Target) {
    app.detail_generation += 1;
    let generation = app.detail_generation;
    ui.set_detail_message(SharedString::new());
    ui.set_detail_songs(ModelRc::default());
    ui.set_detail_shelves(ModelRc::default());
    ui.set_detail_is_category(matches!(target, Target::Category { .. }));
    app.lists.remove("detail");
    app.detail_thumbnail = None;
    ui.set_detail_sorting(false);
    playlist_edit::show_header(app, ui);

    // Saved playlists with their songs are shown from the file, no network needed.
    let mut remote = target.clone();
    if let Target::Saved(id) = &target {
        let Some(playlist) = app.playlists.as_ref().and_then(|p| p.get(id)).cloned() else {
            ui.set_detail_loading(false);
            ui.set_detail_message("Esta playlist ya no existe.".into());
            return;
        };
        if !playlist.saved_songs.is_empty() || playlist.source_type == "LOCAL" {
            let songs: Vec<Song> = playlist.saved_songs.iter().map(saved_to_song).collect();
            ui.set_detail(DetailData {
                kind: 5,
                label: "PLAYLIST".into(),
                title: playlist.title.as_str().into(),
                subtitle: playlist.author.as_str().into(),
                second: songs_count(songs.len()).into(),
                description: SharedString::new(),
                art_url: playlist
                    .cover()
                    .map(|u| art::url(u, art::HEADER_PX))
                    .unwrap_or_default()
                    .into(),
            });
            ui.set_detail_songs(rows(&songs));
            ui.set_detail_songs_title(SharedString::new());
            app.lists.insert("detail".into(), songs);
            app.detail_thumbnail = playlist.thumbnail_url.clone();
            ui.set_detail_loading(false);
            playlist_edit::show_header(app, ui);
            return;
        }
        // Synced YouTube playlists are saved as "yt_<playlist id>".
        remote = Target::Playlist(id.trim_start_matches("yt_").to_string());
    }

    ui.set_detail_loading(true);
    let yt = app.yt.clone();
    thread::spawn(move || {
        let result = match &remote {
            Target::Album(id) => yt.album(id),
            Target::Playlist(id) | Target::Saved(id) => yt.playlist(id),
            // In podcast episodes the "artist" is the show itself.
            Target::Artist(id) if id.starts_with(ytmusic::SHOW_PREFIX) => yt.playlist(id),
            Target::Artist(id) => yt.artist(id),
            Target::Category { params, .. } => yt.category(params),
        };
        later(move |app, ui| {
            if app.detail_generation != generation {
                return;
            }
            ui.set_detail_loading(false);
            let page = match result {
                Ok(page) => page,
                Err(error) => {
                    log::warn!("detail {remote:?} failed: {error}");
                    ui.set_detail_message(
                        network_message(&error, "No se pudo abrir esta página.").into(),
                    );
                    return;
                }
            };
            let (kind, label) = match &remote {
                Target::Album(_) if page.subtitle.starts_with("Sencillo") => (1, "SENCILLO"),
                Target::Album(_) => (1, "ÁLBUM"),
                Target::Artist(id) | Target::Playlist(id)
                    if id.starts_with(ytmusic::SHOW_PREFIX) =>
                {
                    (2, "PODCAST")
                }
                Target::Artist(_) => (3, "ARTISTA"),
                _ => (2, "PLAYLIST"),
            };
            let title = match &remote {
                Target::Category { title, .. } if page.title.is_empty() => title.clone(),
                _ => page.title.clone(),
            };
            let subtitle = [page.author.as_str(), page.subtitle.as_str()]
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" • ");
            ui.set_detail(DetailData {
                kind,
                label: label.into(),
                title: title.into(),
                subtitle: subtitle.into(),
                second: page.second_subtitle.as_str().into(),
                description: short(&page.description, 280).into(),
                art_url: page
                    .thumbnail
                    .as_deref()
                    .map(|u| art::url(u, art::HEADER_PX))
                    .unwrap_or_default()
                    .into(),
            });
            ui.set_detail_songs_title(if page.songs_title.is_empty() {
                "Canciones".into()
            } else {
                page.songs_title.as_str().into()
            });
            // On an album page every row would repeat the album's name.
            let shown: Vec<Song> = if matches!(remote, Target::Album(_)) {
                page.songs
                    .iter()
                    .map(|s| Song {
                        album: None,
                        ..s.clone()
                    })
                    .collect()
            } else {
                page.songs.clone()
            };
            ui.set_detail_songs(rows(&shown));
            ui.set_detail_shelves(shelves(app, "detail", &page.shelves));
            if !matches!(&remote, Target::Saved(_)) || app.detail_thumbnail.is_none() {
                app.detail_thumbnail = page.thumbnail.clone();
            }
            app.lists.insert("detail".into(), page.songs);
            playlist_edit::show_header(app, ui);
        });
    });
}

fn show_library(app: &mut App, ui: &AppWindow) {
    marks::refresh(app, ui);
    playlist_edit::show_header(app, ui);
    let tab = ui.get_library_tab();
    // The numbers next to each tab, like the Kotlin library.
    let (favorites, history) = app
        .library
        .as_ref()
        .map_or((0, 0), |l| (l.favorites().len(), l.history().len()));
    let playlists = app.playlists.as_ref().map_or(0, |p| p.list().len());
    let counts = [
        favorites,
        history,
        playlists,
        offline::downloaded_songs(app).len(),
        offline::local_songs(app).len(),
        0,
        app.account_library.albums.len(),
        app.account_library.artists.len(),
    ];
    ui.set_library_counts(ModelRc::new(VecModel::from(
        counts.map(|n| n as i32).to_vec(),
    )));
    if tab == 5 {
        spotify_view::show(app, ui);
        return;
    }
    if tab == 6 || tab == 7 {
        account::load_library(app, false);
        let lib = &app.account_library;
        let items = if tab == 6 {
            lib.albums.clone()
        } else {
            lib.artists.clone()
        };
        let state = if app.account.is_none() {
            0
        } else if lib.loading && items.is_empty() {
            1
        } else {
            2
        };
        ui.set_library_cards_state(state);
        ui.set_library_cards_loading(lib.loading);
        let cards: Vec<CardData> = items.iter().map(|it| card(app, it)).collect();
        ui.set_library_cards(ModelRc::new(VecModel::from(cards)));
        return;
    }
    if tab == 2 {
        let list = app
            .playlists
            .as_ref()
            .map(|p| p.list().to_vec())
            .unwrap_or_default();
        app.playlist_ids = list.iter().map(|p| p.id.clone()).collect();
        let playlist_rows: Vec<SongRow> = list
            .iter()
            .map(|p| SongRow {
                video_id: SharedString::new(),
                title: p.title.as_str().into(),
                subtitle: format!(
                    "{} • {}",
                    songs_count(p.saved_songs.len()),
                    source_name(&p.source_type)
                )
                .into(),
                duration: SharedString::new(),
                art_url: p
                    .cover()
                    .map(|u| art::url(u, art::ROW_PX))
                    .unwrap_or_default()
                    .into(),
                explicit: false,
                unavailable: false,
                has_artist: false,
            })
            .collect();
        ui.set_library_playlists(ModelRc::new(VecModel::from(playlist_rows)));
        refresh_playlist_cards(app, ui);
        return;
    }
    let songs: Vec<Song> = match tab {
        3 => offline::downloaded_songs(app),
        4 => offline::filter_local(offline::local_songs(app), &ui.get_local_query()),
        _ => app
            .library
            .as_ref()
            .map(|l| {
                let list = if tab == 0 { l.favorites() } else { l.history() };
                list.iter().map(saved_to_song).collect()
            })
            .unwrap_or_default(),
    };
    ui.set_library_summary(
        match tab {
            3 => offline::downloads_summary(app),
            _ => String::new(),
        }
        .into(),
    );
    if tab == 4 {
        offline::show_local(app, ui);
    }
    ui.set_library_songs(rows(&songs));
    app.lists.insert("library".into(), songs);
}

// ---- Playback ----

/// Download state of each Biblioteca playlist card (-1: the playlist has no songs).
fn refresh_playlist_cards(app: &App, ui: &AppWindow) {
    let Some(lists) = app.playlists.as_ref() else {
        return;
    };
    let states: Vec<i32> = app
        .playlist_ids
        .iter()
        .map(|id| match lists.get(id) {
            Some(p) if !p.saved_songs.is_empty() => playlist_edit::card_download_state(app, p),
            _ => -1,
        })
        .collect();
    ui.set_library_playlist_states(ModelRc::new(VecModel::from(states)));
}

/// The play button on a Biblioteca playlist card.
fn play_saved_playlist(app: &mut App, ui: &AppWindow, index: usize) {
    let Some(p) = app
        .playlist_ids
        .get(index)
        .and_then(|id| app.playlists.as_ref()?.get(id))
        .cloned()
    else {
        return;
    };
    let songs: Vec<Song> = p.saved_songs.iter().map(saved_to_song).collect();
    if !songs.is_empty() {
        play_songs(app, ui, songs, 0, false);
    }
}

fn play_list(app: &mut App, ui: &AppWindow, key: &str, index: usize) {
    if key == "queue" {
        if app.queue.jump(index) {
            start_current(app, ui, None);
        }
        return;
    }
    let Some(songs) = app.lists.get(key).cloned() else {
        return;
    };
    // A search result plays its own radio, like YouTube Music.
    if key == "search" {
        if let Some(song) = songs.get(index).cloned() {
            play_songs(app, ui, vec![song], 0, true);
        }
        return;
    }
    let single = songs.len() == 1;
    play_songs(app, ui, songs, index, single);
}

fn play_songs(app: &mut App, ui: &AppWindow, songs: Vec<Song>, start: usize, autoplay: bool) {
    if songs.get(start).is_some_and(|s| s.unavailable) {
        show_toast(ui, UNAVAILABLE.into());
        return;
    }
    let (songs, start) = drop_unavailable(songs, start);
    if songs.is_empty() {
        return;
    }
    app.queue.set(songs, start, app.shuffle);
    app.autoplay = autoplay;
    app.radio_loading = None;
    app.resume = None;
    show_queue(app, ui);
    start_current(app, ui, None);
}

/// Shows the current song and starts loading its stream (from `resume` if given).
fn start_current(app: &mut App, ui: &AppWindow, resume: Option<Duration>) {
    let Some(song) = app.queue.current().cloned() else {
        return;
    };
    app.resume = None;
    now_changed(app, ui, &song);
    ui.set_progress(0.0);
    ui.set_position_text(format_time(resume.unwrap_or_default()).into());

    if !app.prefs.pause_history()
        && let Some(library) = app.library.as_mut()
        && let Err(e) = library.add_history(song_to_saved(&song))
    {
        log::warn!("history: {e}");
    }
    if ui.get_page() == Page::Library && ui.get_library_tab() == 1 {
        show_library(app, ui);
    }
    if ui.get_page() == Page::Home {
        show_home_top(app, ui);
    }
    save_session_at(app, resume.unwrap_or_default());
    maybe_extend_radio(app);

    sponsor::load(app, &song.video_id);
    app.started_at = resume;
    app.reloaded = false;
    load_song(app, ui, song, resume);
}

/// Looks for the sound of `song` and plays it from `resume`.
fn load_song(app: &mut App, ui: &AppWindow, song: Song, resume: Option<Duration>) {
    ui.set_format_text(SharedString::new());
    let token = app.engine.prepare(song.duration);
    if let Some(path) = offline::file_for(app, &song.video_id) {
        app.loudness = None;
        let (normalize, preset) = sound::gain_settings(app);
        app.engine
            .set_gain(sound::gain_for(None, normalize, &preset));
        let size = std::fs::metadata(&path).map_or(0, |m| m.len());
        let kind = path
            .extension()
            .map(|e| e.to_string_lossy().to_uppercase())
            .unwrap_or_default();
        ui.set_format_text(format_label(&kind, size, song.duration).into());
        app.engine.load_file(token, &path, song.duration, resume);
        return;
    }
    if store::is_local(&song.video_id) {
        app.engine.fail(
            token,
            "El archivo de esta canción ya no está en tu PC.".into(),
        );
        return;
    }
    let (yt, engine) = (app.yt.clone(), app.engine.clone());
    let (normalize, loudness_preset) = sound::gain_settings(app);
    let quality = settings_view::audio_quality(app);
    thread::spawn(move || {
        let result = yt.resolve_audio(&song.video_id, quality, |_, wait| {
            later(move |_, ui| {
                show_toast(
                    ui,
                    format!(
                        "YouTube está ocupado, reintentando en {} s…",
                        wait.as_secs()
                    ),
                )
            });
        });
        match result {
            Ok(stream) => {
                log::info!("{}: stream from {}", song.video_id, stream.source);
                let loudness = stream.loudness_db;
                if engine.current_token() == token {
                    engine.set_gain(sound::gain_for(loudness, normalize, &loudness_preset));
                    let label = format_label(
                        stream.codec,
                        stream.content_length,
                        stream.duration.or(song.duration),
                    );
                    later(move |app, ui| {
                        if app.engine.current_token() == token {
                            app.loudness = loudness;
                            ui.set_format_text(label.into());
                        }
                    });
                }
                engine.load(
                    token,
                    StreamRequest {
                        url: stream.url,
                        headers: stream.headers,
                        content_length: stream.content_length,
                        duration: stream.duration.or(song.duration),
                        start_at: resume,
                    },
                );
            }
            Err(error) => {
                log::warn!("{}: {error}", song.video_id);
                let message = match &error {
                    ytmusic::Error::Unplayable(reason) => {
                        format!("No se puede reproducir esta canción: {reason}")
                    }
                    e if e.is_temporary() => {
                        "YouTube está ocupado. Intenta de nuevo en un momento.".to_string()
                    }
                    _ => "No se pudo cargar la canción.".to_string(),
                };
                // The error check in `tick` skips to the next song when the setting is on.
                engine.fail(token, message);
            }
        }
    });
}

/// "OPUS · 144 kbps": what is playing and its real average bitrate (when it can be told).
fn format_label(codec: &str, bytes: u64, duration: Option<Duration>) -> String {
    let codec = codec.to_uppercase();
    match duration.map(|d| d.as_secs_f64()).filter(|s| *s >= 1.0) {
        Some(seconds) if bytes > 0 => {
            format!(
                "{codec} · {:.0} kbps",
                bytes as f64 * 8.0 / 1000.0 / seconds
            )
        }
        _ => codec,
    }
}

/// "Mejor parte": jumps to the most replayed moment of the song, or to its first chorus.
fn jump_to_best_part(app: &mut App, ui: &AppWindow) {
    let Some(song) = app.queue.current().cloned() else {
        return;
    };
    if app.best_part.is_some() || app.resume.is_some() {
        if app.resume.is_some() {
            show_toast(ui, "Reproduce la canción primero.".into());
        }
        return;
    }
    app.best_part = Some(song.video_id.clone());
    ui.set_best_part_loading(true);
    let (yt, lyrics) = (app.yt.clone(), app.lyrics_client.clone());
    let duration = app.engine.status().duration.or(song.duration);
    thread::spawn(move || {
        let heat = if store::is_local(&song.video_id) {
            None
        } else {
            yt.heatmap(&song.video_id).unwrap_or_else(|e| {
                log::info!("{}: heatmap: {e}", song.video_id);
                None
            })
        };
        let lines = lyrics_view::synced_lines(&lyrics, &song);
        let found = ytmusic::BestPart::find(heat.as_ref(), &lines, duration);
        later(move |app, ui| {
            app.best_part = None;
            ui.set_best_part_loading(false);
            if app.queue.current().map(|s| &s.video_id) != Some(&song.video_id) {
                return;
            }
            let Some(found) = found else {
                show_toast(
                    ui,
                    "No hay datos para saber la mejor parte de esta canción.".into(),
                );
                return;
            };
            app.engine.seek(found.start());
            show_toast(
                ui,
                match found {
                    ytmusic::BestPart::Replayed(_) => "La parte más repetida en YouTube",
                    ytmusic::BestPart::Chorus(_) => "El primer coro, según la letra",
                }
                .into(),
            );
        });
    });
}

/// Player bar, like button and the "now playing" marks in lists.
fn show_now(app: &App, ui: &AppWindow, song: &Song) {
    ui.set_now(song_row(song));
    ui.set_has_song(true);
    ui.set_now_index(app.queue.index().map_or(-1, |i| i as i32));
    ui.set_duration_text(song.duration.map(format_time).unwrap_or_default().into());
    ui.set_liked(
        app.library
            .as_ref()
            .is_some_and(|l| l.is_favorite(&song.video_id)),
    );
    ui.global::<Player>()
        .set_now_id(song.video_id.as_str().into());
    update_controls(app, ui);
}

/// [`show_now`] for a song that just started: also refreshes the lyrics drawer.
fn now_changed(app: &mut App, ui: &AppWindow, song: &Song) {
    show_now(app, ui, song);
    lyrics_view::song_changed(app, ui);
    comments_view::song_changed(app, ui);
    flow::song_changed(app, ui);
    video_view::song_changed(app, ui);
}

fn update_controls(app: &App, ui: &AppWindow) {
    ui.set_can_previous(app.queue.current().is_some());
    ui.set_can_next(
        app.queue
            .next_index(next_button_repeat(app.repeat))
            .is_some(),
    );
}

/// Plays `songs` from `index` at `position` (Echo Connect), or only loads them, paused.
fn play_queue_at(
    app: &mut App,
    ui: &AppWindow,
    songs: Vec<Song>,
    index: usize,
    position: Duration,
    play: bool,
) {
    app.queue.set(songs, index, false);
    app.autoplay = true;
    app.radio_loading = None;
    show_queue(app, ui);
    if play {
        start_current(app, ui, Some(position).filter(|p| !p.is_zero()));
        return;
    }
    app.engine.pause();
    if let Some(song) = app.queue.current().cloned() {
        app.resume = Some(position);
        now_changed(app, ui, &song);
        ui.set_position_text(format_time(position).into());
    }
}

/// The "next" button: the next song of the queue, if there is one.
fn play_next(app: &mut App, ui: &AppWindow) {
    if let Some(i) = app.queue.next_index(next_button_repeat(app.repeat)) {
        app.queue.jump(i);
        start_current(app, ui, None);
    }
}

fn show_queue(app: &App, ui: &AppWindow) {
    ui.set_queue(rows(app.queue.songs()));
    ui.set_now_index(app.queue.index().map_or(-1, |i| i as i32));
    update_controls(app, ui);
}

/// With autoplay and "Radio Infinita (Automix)" on, fetches the current song's radio when the queue is about to run out.
fn maybe_extend_radio(app: &mut App) {
    if !app.autoplay || !app.automix {
        return;
    }
    let Some(index) = app.queue.index() else {
        return;
    };
    if index + 2 < app.queue.songs().len() {
        return;
    }
    let Some(seed) = app.queue.current().map(|s| s.video_id.clone()) else {
        return;
    };
    if app.radio_loading.as_deref() == Some(seed.as_str()) {
        return;
    }
    app.radio_loading = Some(seed.clone());
    let yt = app.yt.clone();
    thread::spawn(move || {
        let result = yt.radio(&seed);
        later(move |app, ui| {
            if app.radio_loading.as_deref() != Some(seed.as_str()) {
                return;
            }
            match result {
                Ok(songs) => {
                    let songs = blocks::filter_songs(app, songs, false);
                    let added = app.queue.append(songs);
                    log::info!("radio for {seed}: {added} songs added");
                    show_queue(app, ui);
                }
                Err(error) => {
                    log::warn!("radio for {seed}: {error}");
                    app.radio_loading = None;
                }
            }
        });
    });
}

/// Moves on to the next song after one that can't be loaded or played ("Saltar canción si
/// falla"), like the Kotlin app.
fn skip_unplayable(app: &mut App, ui: &AppWindow, token: u64) {
    if app.engine.current_token() != token || app.skipped >= MAX_SKIPS {
        return;
    }
    let current = app.queue.index();
    if let Some(i) = app.queue.next_index(next_button_repeat(app.repeat))
        && Some(i) != current
    {
        app.skipped += 1;
        app.queue.jump(i);
        start_current(app, ui, None);
    }
}

fn handle_ended(app: &mut App, ui: &AppWindow) {
    if flow::stops_at_song_end(app) {
        return;
    }
    if app.repeat == RepeatMode::One {
        start_current(app, ui, None);
        return;
    }
    if let Some(i) = app.queue.next_index(app.repeat) {
        app.queue.jump(i);
        start_current(app, ui, None);
    }
}

fn set_shuffle(app: &mut App, ui: &AppWindow, on: bool) {
    app.shuffle = on;
    app.prefs.set_shuffle(on);
    save_prefs(app);
    ui.set_shuffle(on);
}

fn toggle_like(app: &mut App, ui: &AppWindow) {
    let Some(song) = app.queue.current().cloned() else {
        return;
    };
    let Some(library) = app.library.as_mut() else {
        show_toast(
            ui,
            "No se pudo leer tu biblioteca, así que no se guardan cambios.".into(),
        );
        return;
    };
    match library.toggle_favorite(song_to_saved(&song)) {
        Ok(liked) => {
            ui.set_liked(liked);
            show_toast(
                ui,
                if liked {
                    "Añadida a favoritos"
                } else {
                    "Quitada de favoritos"
                }
                .into(),
            );
        }
        Err(e) => {
            log::warn!("favorites: {e}");
            show_toast(ui, "No se pudo guardar el favorito.".into());
        }
    }
    if ui.get_page() == Page::Library && ui.get_library_tab() == 0 {
        show_library(app, ui);
    }
}

// ---- Session and preferences ----

fn restore_session(app: &mut App, ui: &AppWindow) {
    let Some(session) = store::load_session(&app.dir) else {
        return;
    };
    let songs: Vec<Song> = session.queue.iter().map(session_to_song).collect();
    app.queue.restore(songs, session.current_index as usize);
    let Some(song) = app.queue.current().cloned() else {
        return;
    };
    let position = Duration::from_millis(session.position_ms.max(0) as u64);
    app.resume = Some(position);
    show_queue(app, ui);
    now_changed(app, ui, &song);
    ui.set_position_text(format_time(position).into());
    if let Some(duration) = song.duration.filter(|d| !d.is_zero()) {
        ui.set_progress((position.as_secs_f32() / duration.as_secs_f32()).min(1.0));
    }
}

fn save_session(app: &App) {
    let position = match app.resume {
        Some(resume) => resume,
        None => app.engine.status().position,
    };
    save_session_at(app, position);
}

fn save_session_at(app: &App, position: Duration) {
    let queue: Vec<SessionSong> = app.queue.songs().iter().map(song_to_session).collect();
    let index = app.queue.index().unwrap_or(0);
    if let Err(e) = store::save_session(&app.dir, &queue, index, position.as_millis() as i64) {
        log::warn!("session: {e}");
    }
}

fn save_prefs(app: &mut App) {
    if let Err(e) = app.prefs.save() {
        log::warn!("preferences: {e}");
    }
    app.prefs_dirty = false;
}

fn start_session_timer() -> Timer {
    let timer = Timer::default();
    timer.start(TimerMode::Repeated, SESSION_SAVE_EVERY, || {
        with_app(|app, _| {
            if app.engine.status().state == PlaybackState::Playing {
                save_session(app);
            }
            if app.prefs_dirty {
                save_prefs(app);
            }
        });
    });
    timer
}

// ---- Status polling ----

/// Polls the audio engine a few times per second to update the player bar.
fn start_status_timer(ui: &AppWindow) -> Timer {
    let timer = Timer::default();
    let weak = ui.as_weak();
    timer.start(TimerMode::Repeated, Duration::from_millis(200), move || {
        if weak.upgrade().is_some() {
            with_app(poll_status);
        }
    });
    timer
}

fn poll_status(app: &mut App, ui: &AppWindow) {
    let status = app.engine.status();
    let playing = status.state == PlaybackState::Playing;
    if playing {
        app.skipped = 0;
    }
    ui.set_playing(playing);
    ui.global::<Player>().set_playing(playing);
    ui.set_loading(status.state == PlaybackState::Loading);
    together_view::tick(app, &status);
    video_view::tick(app, &status);
    desktop::sync(app, ui);
    #[cfg(windows)]
    {
        let awake = playing && app.prefs.flag(Flag::KeepAwake);
        if awake != app.awake {
            app.awake = awake;
            desktop::native::keep_awake(awake);
        }
    }
    sound::tick(app, ui);
    // A restored song shows its saved spot until it is played.
    if app.resume.is_some() {
        return;
    }
    let duration = status.duration.unwrap_or_default();
    let position = status.position.min(duration);
    ui.set_progress(if duration.is_zero() {
        0.0
    } else {
        position.as_secs_f32() / duration.as_secs_f32()
    });
    ui.set_position_text(format_time(position).into());
    lyrics_view::follow(app, ui, status.position);
    let flow_lyrics = ui.get_page() == Page::Flow && app.prefs.flag(Flag::FlowLyrics);
    lyrics_view::flow_tick(app, ui, flow_lyrics, status.position);
    if playing {
        sponsor::check(app, ui, status.position, duration);
    }
    scrobble::tick(app, status.position, duration, playing);
    if !duration.is_zero() {
        ui.set_duration_text(format_time(duration).into());
    }

    let token = app.engine.current_token();
    if let Some(error) = status.error
        && app.error_token != Some(token)
    {
        app.error_token = Some(token);
        // Now and then YouTube refuses an address it just gave: a new one works.
        if error.contains("HTTP 403")
            && !app.reloaded
            && let Some(song) = app.queue.current().cloned()
        {
            app.reloaded = true;
            let position = Some(status.position).filter(|p| !p.is_zero());
            let resume = position.or(app.started_at);
            load_song(app, ui, song, resume);
            return;
        }
        show_toast(ui, error);
        if app.prefs.flag(Flag::AutoSkipOnError) {
            skip_unplayable(app, ui, token);
        }
    }
    if status.state == PlaybackState::Ended && app.ended_token != Some(token) {
        app.ended_token = Some(token);
        scrobble::song_ended(app, duration);
        if !sound::stop_at_song_end(app, ui) {
            handle_ended(app, ui);
        }
    }
}

/// Searches `query` and plays the first result once the results arrive (see `ECHO_MUSIC_DEMO`).
fn run_demo(ui: &AppWindow, query: String) {
    ui.set_query(query.as_str().into());
    with_app(|app, ui| search(app, ui, query));
    let weak = ui.as_weak();
    let timer = Timer::default();
    let mut started = false;
    timer.start(TimerMode::Repeated, Duration::from_millis(250), move || {
        if let Some(ui) = weak.upgrade()
            && !started
            && !ui.get_searching()
            && ui.get_results().row_count() > 0
        {
            started = true;
            ui.invoke_play_list("search".into(), 0);
            // Test hook: ECHO_MUSIC_MENU=1 opens the first result's menu, =picker the playlist window,
            // =download downloads it.
            if let Ok(menu) = std::env::var("ECHO_MUSIC_MENU") {
                ui.invoke_song_menu("search".into(), 0, 900.0, 160.0);
                if menu == "download" {
                    ui.invoke_menu_action("download".into());
                    ui.set_menu_open(false);
                }
                if menu == "picker" {
                    ui.invoke_menu_action("playlist".into());
                    ui.set_menu_open(false);
                }
            }
        }
    });
    // Leaked on purpose: lives for the whole run.
    std::mem::forget(timer);
}

fn show_toast(ui: &AppWindow, text: String) {
    let text: SharedString = text.into();
    ui.set_toast(text.clone());
    let weak = ui.as_weak();
    Timer::single_shot(TOAST_TIME, move || {
        if let Some(ui) = weak.upgrade()
            && ui.get_toast() == text
        {
            ui.set_toast(SharedString::new());
        }
    });
}

// ---- Conversions ----

fn rows(songs: &[Song]) -> ModelRc<SongRow> {
    ModelRc::new(VecModel::from(
        songs.iter().map(song_row).collect::<Vec<_>>(),
    ))
}

fn song_row(song: &Song) -> SongRow {
    let mut subtitle = song.artists_text();
    if let Some(album) = song.album.as_deref().filter(|a| *a != song.title) {
        subtitle = if subtitle.is_empty() {
            album.to_string()
        } else {
            format!("{subtitle} • {album}")
        };
    }
    SongRow {
        video_id: song.video_id.as_str().into(),
        title: song.title.as_str().into(),
        subtitle: subtitle.into(),
        duration: song.duration.map(format_time).unwrap_or_default().into(),
        art_url: song
            .thumbnail
            .as_deref()
            .map(|u| art::url(u, art::ROW_PX))
            .unwrap_or_default()
            .into(),
        explicit: song.explicit,
        unavailable: song.unavailable,
        has_artist: song.artist_id.is_some(),
    }
}

/// Turns page shelves into UI shelves and remembers their songs under `prefix/index`.
fn shelves(app: &mut App, prefix: &str, list: &[Shelf]) -> ModelRc<ShelfData> {
    let key_prefix = format!("{prefix}/");
    app.lists.retain(|k, _| !k.starts_with(&key_prefix));
    let mut out = Vec::new();
    // Inicio and Explorar hide what the user blocked; artist and album pages show everything.
    let filter = prefix != "detail";
    for (i, shelf) in list.iter().enumerate() {
        let items = if filter {
            blocks::filter_items(app, &shelf.items)
        } else {
            shelf.items.clone()
        };
        if items.is_empty() {
            continue;
        }
        // Like the Kotlin app, Inicio and Explorar show every shelf as cards; artist pages
        // keep their songs as a list.
        if shelf.is_song_list() && !filter {
            let songs: Vec<Song> = items.iter().filter_map(|it| it.song.clone()).collect();
            let columns: Vec<SongColumn> = songs
                .chunks(SHELF_COLUMN_ROWS)
                .enumerate()
                .map(|(c, chunk)| SongColumn {
                    first: (c * SHELF_COLUMN_ROWS) as i32,
                    rows: rows(chunk),
                })
                .collect();
            app.lists.insert(format!("{key_prefix}{i}"), songs);
            out.push(ShelfData {
                title: shelf.title.as_str().into(),
                is_songs: true,
                chips: false,
                refresh: false,
                cards: ModelRc::default(),
                columns: ModelRc::new(VecModel::from(columns)),
            });
        } else {
            let cards: Vec<CardData> = items.iter().map(|it| card(app, it)).collect();
            out.push(ShelfData {
                title: shelf.title.as_str().into(),
                is_songs: false,
                chips: items.iter().all(|it| it.kind == ItemKind::Category),
                refresh: prefix == "explore" && i == 0 && shelf.title == "Lanzamientos nuevos",
                cards: ModelRc::new(VecModel::from(cards)),
                columns: ModelRc::default(),
            });
        }
    }
    ModelRc::new(VecModel::from(out))
}

fn card(app: &mut App, item: &Item) -> CardData {
    let kind = match item.kind {
        ItemKind::Song => 0,
        ItemKind::Album => 1,
        ItemKind::Playlist => 2,
        ItemKind::Artist => 3,
        ItemKind::Category => 4,
    };
    if let Some(song) = &item.song {
        app.card_songs.insert(song.video_id.clone(), song.clone());
    }
    CardData {
        kind,
        id: item.id.as_str().into(),
        params: item.params.as_deref().unwrap_or_default().into(),
        title: item.title.as_str().into(),
        subtitle: item.subtitle.as_str().into(),
        art_url: item
            .thumbnail
            .as_deref()
            .map(|u| art::url(u, art::CARD_PX))
            .unwrap_or_default()
            .into(),
        color: Color::from_argb_encoded(item.color.unwrap_or(0xFF3A_3A3A) | 0xFF00_0000),
    }
}

fn song_to_saved(song: &Song) -> SavedSong {
    SavedSong::new(
        &song.video_id,
        &song.title,
        &song.artists,
        song.thumbnail.as_deref(),
        song.duration.map(|d| d.as_secs()),
    )
}

fn saved_to_song(saved: &SavedSong) -> Song {
    Song {
        video_id: saved.id.clone(),
        title: saved.title.clone(),
        artists: saved
            .artist
            .split(", ")
            .filter(|a| !a.is_empty())
            .map(str::to_string)
            .collect(),
        thumbnail: Some(saved.thumbnail.clone()).filter(|t| !t.is_empty()),
        duration: saved
            .duration
            .filter(|d| *d > 0)
            .map(|d| Duration::from_secs(d as u64)),
        ..Song::default()
    }
}

fn song_to_session(song: &Song) -> SessionSong {
    SessionSong {
        id: song.video_id.clone(),
        title: song.title.clone(),
        artists: song
            .artists
            .iter()
            .enumerate()
            .map(|(i, name)| SessionArtist {
                name: name.clone(),
                id: if i == 0 { song.artist_id.clone() } else { None },
            })
            .collect(),
        album_name: song.album.clone(),
        album_id: song.album_id.clone(),
        thumbnail: song.thumbnail.clone().unwrap_or_default(),
        duration: song.duration.map(|d| d.as_secs() as i64),
        explicit: song.explicit,
    }
}

fn session_to_song(s: &SessionSong) -> Song {
    Song {
        video_id: s.id.clone(),
        title: s.title.clone(),
        artists: s.artists.iter().map(|a| a.name.clone()).collect(),
        artist_id: s.artists.first().and_then(|a| a.id.clone()),
        album: s.album_name.clone(),
        album_id: s.album_id.clone(),
        duration: s
            .duration
            .filter(|d| *d > 0)
            .map(|d| Duration::from_secs(d as u64)),
        thumbnail: Some(s.thumbnail.clone()).filter(|t| !t.is_empty()),
        explicit: s.explicit,
        unavailable: false,
        video: false,
    }
}

/// The next button wraps around with any repeat mode on (repeat one only loops on its own).
fn next_button_repeat(mode: RepeatMode) -> RepeatMode {
    if mode == RepeatMode::Off {
        RepeatMode::Off
    } else {
        RepeatMode::All
    }
}

/// Leaves out songs YouTube greys out (they can't be played) and keeps `start` on the same song.
fn drop_unavailable(songs: Vec<Song>, start: usize) -> (Vec<Song>, usize) {
    let before = songs.iter().take(start).filter(|s| s.unavailable).count();
    let songs: Vec<Song> = songs.into_iter().filter(|s| !s.unavailable).collect();
    (songs, start.saturating_sub(before))
}

fn repeat_number(mode: RepeatMode) -> i32 {
    match mode {
        RepeatMode::Off => 0,
        RepeatMode::All => 1,
        RepeatMode::One => 2,
    }
}

fn songs_count(n: usize) -> String {
    if n == 1 {
        "1 canción".into()
    } else {
        format!("{n} canciones")
    }
}

fn source_name(source: &str) -> &'static str {
    match source {
        "YOUTUBE_MUSIC" => "YouTube Music",
        "SPOTIFY" => "Spotify",
        "PODCAST" => "Podcast",
        _ => "Local",
    }
}

fn network_message(error: &ytmusic::Error, fallback: &str) -> String {
    if error.is_temporary() {
        "No hay conexión con YouTube Music. Revisa tu internet e intenta de nuevo.".into()
    } else {
        fallback.into()
    }
}

/// First `max` characters, cut at a word and marked with "…".
fn short(text: &str, max: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= max {
        return text.to_string();
    }
    let cut: String = text.chars().take(max).collect();
    let cut = cut.rsplit_once(' ').map_or(cut.as_str(), |(head, _)| head);
    format!("{cut}…")
}

fn format_time(d: Duration) -> String {
    let s = d.as_secs();
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// Saves the window's pixels to a PNG (the ECHO_MUSIC_SNAPSHOT test hook).
fn save_snapshot(ui: &AppWindow, path: &std::path::Path) {
    let Ok(shot) = ui.window().take_snapshot() else {
        log::warn!("snapshot failed");
        return;
    };
    let (width, height) = (shot.width(), shot.height());
    let bytes: Vec<u8> = shot.as_bytes().to_vec();
    if let Some(image) = image::RgbaImage::from_raw(width, height, bytes)
        && let Err(e) = image.save(path)
    {
        log::warn!("snapshot: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_times() {
        assert_eq!(format_time(Duration::from_secs(0)), "0:00");
        assert_eq!(format_time(Duration::from_secs(205)), "3:25");
        assert_eq!(format_time(Duration::from_secs(3723)), "1:02:03");
    }

    #[test]
    fn unavailable_songs_are_left_out() {
        let song = |id: &str, unavailable| Song {
            video_id: id.into(),
            unavailable,
            ..Song::default()
        };
        let list = vec![
            song("a", true),
            song("b", false),
            song("c", true),
            song("d", false),
        ];
        let (kept, start) = drop_unavailable(list, 3);
        assert_eq!(
            kept.iter().map(|s| s.video_id.as_str()).collect::<Vec<_>>(),
            ["b", "d"]
        );
        assert_eq!(kept[start].video_id, "d");
    }

    #[test]
    fn shortens_at_a_word() {
        assert_eq!(short("hola mundo bonito", 12), "hola mundo…");
        assert_eq!(short("corto", 12), "corto");
    }

    #[test]
    fn saved_and_session_round_trip() {
        let song = Song {
            video_id: "v".into(),
            title: "T".into(),
            artists: vec!["A".into(), "B".into()],
            duration: Some(Duration::from_secs(90)),
            thumbnail: Some("t".into()),
            ..Song::default()
        };
        let back = saved_to_song(&song_to_saved(&song));
        assert_eq!(back.artists, song.artists);
        assert_eq!(back.duration, song.duration);
        assert_eq!(session_to_song(&song_to_session(&song)), song);
    }
}

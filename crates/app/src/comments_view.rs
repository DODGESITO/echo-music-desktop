//! The YouTube comments of the song playing, in a panel beside the music (like the lyrics).

use crate::{App, AppWindow, CommentItem, later};
use slint::{ModelRc, VecModel};
use std::collections::HashMap;
use std::thread;
use ytmusic::Comment;

/// Replies of one comment that the user opened.
#[derive(Default)]
struct Thread {
    items: Vec<Comment>,
    next: Option<String>,
    loading: bool,
    failed: bool,
}

/// What a click on a row of the list does.
#[derive(Clone)]
enum Action {
    None,
    /// Shows or hides the replies of this comment.
    Toggle(String),
    /// Loads more replies of this comment.
    MoreReplies(String),
}

#[derive(Default)]
pub struct CommentsState {
    open: bool,
    video_id: String,
    comments: Vec<Comment>,
    next: Option<String>,
    loading: bool,
    message: String,
    replies: HashMap<String, Thread>,
    actions: Vec<Action>,
}

pub fn shown(app: &mut App, ui: &AppWindow, open: bool) {
    app.comments.open = open;
    if open {
        load(app, ui);
    }
}

/// Called when another song starts.
pub fn song_changed(app: &mut App, ui: &AppWindow) {
    if app.comments.open {
        load(app, ui);
    }
}

fn load(app: &mut App, ui: &AppWindow) {
    let Some(id) = app.queue.current().map(|s| s.video_id.clone()) else {
        return;
    };
    let c = &mut app.comments;
    // Already shown (a failed load is tried again).
    if c.video_id == id && (c.loading || !c.comments.is_empty() || c.message.is_empty()) {
        return;
    }
    *c = CommentsState {
        open: true,
        video_id: id.clone(),
        ..CommentsState::default()
    };
    if id.starts_with("local:") {
        c.message = "Las canciones de este PC no tienen comentarios.".into();
        show(app, ui);
        return;
    }
    c.loading = true;
    let yt = app.yt.clone();
    thread::spawn(move || {
        let result = yt.comments(&id);
        later(move |app, ui| {
            let c = &mut app.comments;
            if c.video_id != id {
                return;
            }
            c.loading = false;
            match result {
                Ok(page) => {
                    c.comments = page.comments;
                    c.next = page.next;
                    if c.comments.is_empty() {
                        c.message = "Esta canción no tiene comentarios.".into();
                    }
                }
                Err(e) => {
                    log::warn!("comments: {e}");
                    c.message = "No se pudieron cargar los comentarios.".into();
                }
            }
            show(app, ui);
        });
    });
    show(app, ui);
}

pub fn load_more(app: &mut App, ui: &AppWindow) {
    let c = &mut app.comments;
    let Some(token) = c.next.clone() else {
        return;
    };
    if c.loading {
        return;
    }
    c.loading = true;
    let (yt, id) = (app.yt.clone(), c.video_id.clone());
    thread::spawn(move || {
        let result = yt.comments_more(&token);
        later(move |app, ui| {
            let c = &mut app.comments;
            if c.video_id != id {
                return;
            }
            c.loading = false;
            match result {
                Ok(page) => {
                    for comment in page.comments {
                        if !c.comments.iter().any(|x| x.id == comment.id) {
                            c.comments.push(comment);
                        }
                    }
                    c.next = page.next;
                }
                Err(e) => log::warn!("comments: {e}"),
            }
            show(app, ui);
        });
    });
    show(app, ui);
}

/// A click on "Ver respuestas", "Ocultar respuestas" or "Cargar más respuestas".
pub fn action(app: &mut App, ui: &AppWindow, index: usize) {
    let Some(action) = app.comments.actions.get(index).cloned() else {
        return;
    };
    let id = match action {
        Action::None => return,
        Action::Toggle(id) => {
            if app.comments.replies.remove(&id).is_some() {
                show(app, ui);
                return;
            }
            id
        }
        Action::MoreReplies(id) => id,
    };
    let c = &mut app.comments;
    let thread = c.replies.entry(id.clone()).or_default();
    if thread.loading {
        return;
    }
    let token = if thread.items.is_empty() {
        c.comments
            .iter()
            .find(|x| x.id == id)
            .and_then(|x| x.reply_token.clone())
    } else {
        thread.next.clone()
    };
    let Some(token) = token else {
        return;
    };
    thread.loading = true;
    thread.failed = false;
    let (yt, video) = (app.yt.clone(), c.video_id.clone());
    thread::spawn(move || {
        let result = yt.comments_more(&token);
        later(move |app, ui| {
            if app.comments.video_id != video {
                return;
            }
            let Some(thread) = app.comments.replies.get_mut(&id) else {
                return;
            };
            thread.loading = false;
            match result {
                Ok(page) => {
                    thread
                        .items
                        .extend(page.comments.into_iter().filter(|r| r.id != id));
                    thread.next = page.next;
                }
                Err(e) => {
                    log::warn!("replies: {e}");
                    thread.failed = true;
                }
            }
            show(app, ui);
        });
    });
    show(app, ui);
}

fn meta(c: &Comment) -> String {
    match (c.published.is_empty(), c.likes.is_empty()) {
        (_, true) => c.published.clone(),
        (true, false) => format!("{} me gusta", c.likes),
        (false, false) => format!("{}  ·  {} me gusta", c.published, c.likes),
    }
}

fn row(c: &Comment, reply: bool, action: String) -> CommentItem {
    CommentItem {
        reply,
        author: c.author.as_str().into(),
        avatar: c.avatar.as_str().into(),
        text: c.text.as_str().into(),
        meta: meta(c).into(),
        action: action.into(),
        link_only: false,
    }
}

fn link(text: &str) -> CommentItem {
    CommentItem {
        reply: true,
        action: text.into(),
        link_only: true,
        ..CommentItem::default()
    }
}

pub fn show(app: &mut App, ui: &AppWindow) {
    let c = &mut app.comments;
    let mut items = Vec::new();
    let mut actions = Vec::new();
    for comment in &c.comments {
        let thread = c.replies.get(&comment.id);
        let label = match (thread, comment.reply_count) {
            (Some(_), _) => "Ocultar respuestas".to_string(),
            (None, 0) => String::new(),
            (None, 1) => "Ver 1 respuesta".to_string(),
            (None, n) => format!("Ver {n} respuestas"),
        };
        let label = if comment.reply_token.is_some() {
            label
        } else {
            String::new()
        };
        items.push(row(comment, false, label));
        actions.push(Action::Toggle(comment.id.clone()));
        let Some(thread) = thread else { continue };
        for reply in &thread.items {
            items.push(row(reply, true, String::new()));
            actions.push(Action::None);
        }
        if thread.loading {
            items.push(link("Cargando…"));
            actions.push(Action::None);
        } else if thread.failed && thread.items.is_empty() {
            items.push(link("No se pudieron cargar las respuestas."));
            actions.push(Action::None);
        } else if thread.next.is_some() {
            items.push(link("Cargar más respuestas"));
            actions.push(Action::MoreReplies(comment.id.clone()));
        }
    }
    c.actions = actions;
    let status = if !c.comments.is_empty() {
        String::new()
    } else if c.loading {
        "Cargando comentarios…".to_string()
    } else if c.message.is_empty() {
        "Esta canción no tiene comentarios.".to_string()
    } else {
        c.message.clone()
    };
    ui.set_comment_status(status.into());
    ui.set_comment_more(c.next.is_some());
    ui.set_comment_loading(c.loading);
    ui.set_comment_items(ModelRc::new(VecModel::from(items)));
}

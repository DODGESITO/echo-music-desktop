//! Synced lyrics for Echo Music: asks every provider at once and keeps the best answer by
//! priority (the first provider with synced lyrics, else the first with plain lyrics).
//! Port of the Kotlin `LyricsService`.

mod clean;
mod model;
mod parse;
mod providers;
pub mod romanize;
pub mod translate;
mod ttml;

pub use model::{LyricLine, LyricWord, Lyrics, Provider, Request};
pub use parse::parse;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};
use ytmusic::YtMusic;

/// Time each provider gets before it counts as "no lyrics".
const PROVIDER_TIMEOUT: Duration = Duration::from_secs(9);
const CACHE_SIZE: usize = 60;

pub struct LyricsClient {
    agent: ureq::Agent,
    yt: Arc<YtMusic>,
    cache: Mutex<VecDeque<(String, Lyrics)>>,
}

impl LyricsClient {
    pub fn new(yt: Arc<YtMusic>) -> Arc<Self> {
        let agent = ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(4)))
            .timeout_global(Some(PROVIDER_TIMEOUT))
            .http_status_as_error(false)
            .tls_config(
                ureq::tls::TlsConfig::builder()
                    .provider(ureq::tls::TlsProvider::NativeTls)
                    .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                    .build(),
            )
            .build()
            .into();
        Arc::new(LyricsClient {
            agent,
            yt,
            cache: Mutex::new(VecDeque::new()),
        })
    }

    fn cached(&self, key: &str) -> Option<Lyrics> {
        let mut cache = self.cache.lock().unwrap();
        let at = cache.iter().position(|(k, _)| k == key)?;
        let entry = cache.remove(at)?;
        let lyrics = entry.1.clone();
        cache.push_back(entry);
        Some(lyrics)
    }

    /// Keeps lyrics for this song (also used when the user picks another provider by hand).
    pub fn remember(&self, request: &Request, lyrics: Lyrics) {
        let key = request.cache_key();
        let mut cache = self.cache.lock().unwrap();
        cache.retain(|(k, _)| *k != key);
        cache.push_back((key, lyrics));
        while cache.len() > CACHE_SIZE {
            cache.pop_front();
        }
    }

    /// Best lyrics for the song, or `None` when no provider has them. Blocks up to ~9 s.
    pub fn fetch(self: &Arc<Self>, request: &Request) -> Option<Lyrics> {
        if let Some(hit) = self.cached(&request.cache_key()) {
            return Some(hit);
        }
        let order = Provider::ALL;
        let (tx, rx) = mpsc::channel();
        for (index, provider) in order.iter().copied().enumerate() {
            let (tx, client, request) = (tx.clone(), self.clone(), request.clone());
            thread::spawn(move || {
                let _ = tx.send((index, client.fetch_raw(provider, &request)));
            });
        }
        drop(tx);
        let deadline = Instant::now() + PROVIDER_TIMEOUT + Duration::from_millis(500);
        let mut answers: Vec<Option<Option<Lyrics>>> = vec![None; order.len()];
        let pick = |answers: &[Option<Option<Lyrics>>], all_in: bool| -> Option<Option<Lyrics>> {
            let mut plain = None;
            for answer in answers {
                match answer {
                    None if !all_in => return None, // a better provider may still answer
                    Some(Some(l)) if l.synced => return Some(Some(l.clone())),
                    Some(Some(l)) if plain.is_none() => plain = Some(l.clone()),
                    _ => {}
                }
            }
            if all_in || answers.iter().all(Option::is_some) {
                Some(plain)
            } else {
                None
            }
        };
        let result = loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match rx.recv_timeout(left) {
                Ok((index, lyrics)) => {
                    answers[index] = Some(lyrics);
                    if let Some(found) = pick(&answers, false) {
                        break found;
                    }
                }
                // Time is up or every provider answered.
                Err(_) => break pick(&answers, true).flatten(),
            }
        };
        if let Some(lyrics) = &result {
            self.remember(request, lyrics.clone());
        }
        result
    }

    /// Lyrics from one provider (when the user picks another source).
    pub fn fetch_from(&self, provider: Provider, request: &Request) -> Option<Lyrics> {
        self.fetch_raw(provider, request)
    }

    fn fetch_raw(&self, provider: Provider, r: &Request) -> Option<Lyrics> {
        let started = Instant::now();
        let raw = match provider {
            Provider::YoulyPlus => providers::youly_plus(&self.agent, r),
            Provider::Paxsenix => providers::paxsenix(&self.agent, r),
            Provider::BetterLyrics => providers::better_lyrics(&self.agent, r),
            Provider::SimpMusic => providers::simp_music(&self.agent, r),
            Provider::Lrclib => providers::lrclib(&self.agent, r),
            Provider::KuGou => providers::kugou(&self.agent, r),
            Provider::YouTube if r.video_id.is_empty() => None,
            Provider::YouTube => self.yt.lyrics_text(&r.video_id).ok().flatten(),
        };
        let lyrics = raw
            .filter(|t| !t.trim().is_empty())
            .map(|t| parse(&t, provider))
            .filter(|l| !l.lines.is_empty());
        log::debug!(
            "lyrics {}: {} in {:?}",
            provider.name(),
            match &lyrics {
                Some(l) if l.synced => "synced",
                Some(_) => "plain",
                None => "none",
            },
            started.elapsed()
        );
        lyrics
    }
}

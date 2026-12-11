//! The play queue: order, current song, shuffle and repeat.

use store::RepeatMode;
use ytmusic::Song;

#[derive(Default)]
pub struct Queue {
    songs: Vec<Song>,
    index: Option<usize>,
    /// Order before shuffling; `Some` while shuffle is on.
    original: Option<Vec<Song>>,
    seed: u64,
}

impl Queue {
    pub fn songs(&self) -> &[Song] {
        &self.songs
    }

    pub fn index(&self) -> Option<usize> {
        self.index
    }

    pub fn current(&self) -> Option<&Song> {
        self.index.and_then(|i| self.songs.get(i))
    }

    pub fn is_shuffled(&self) -> bool {
        self.original.is_some()
    }

    /// Replaces the queue with `songs`, starting at `start`. With shuffle on, the chosen song
    /// plays first and the rest follow in random order.
    pub fn set(&mut self, songs: Vec<Song>, start: usize, shuffle: bool) {
        let start = start.min(songs.len().saturating_sub(1));
        self.original = None;
        self.songs = songs;
        self.index = (!self.songs.is_empty()).then_some(start);
        if shuffle {
            self.shuffle_on();
        }
    }

    /// Restores a saved queue as it was (no reshuffle).
    pub fn restore(&mut self, songs: Vec<Song>, index: usize) {
        self.original = None;
        self.index = (index < songs.len()).then_some(index);
        self.songs = songs;
    }

    pub fn jump(&mut self, index: usize) -> bool {
        if index < self.songs.len() {
            self.index = Some(index);
            true
        } else {
            false
        }
    }

    /// Index of the song after the current one; wraps around only with repeat all.
    /// (Repeat one is handled by the caller replaying the current song.)
    pub fn next_index(&self, repeat: RepeatMode) -> Option<usize> {
        let i = self.index?;
        if i + 1 < self.songs.len() {
            Some(i + 1)
        } else if repeat == RepeatMode::All && !self.songs.is_empty() {
            Some(0)
        } else {
            None
        }
    }

    pub fn previous_index(&self) -> Option<usize> {
        self.index.filter(|&i| i > 0).map(|i| i - 1)
    }

    /// Adds songs that are not in the queue yet. Returns how many were added.
    pub fn append(&mut self, songs: impl IntoIterator<Item = Song>) -> usize {
        let mut added = 0;
        for song in songs {
            if self.songs.iter().any(|s| s.video_id == song.video_id) {
                continue;
            }
            if let Some(original) = &mut self.original {
                original.push(song.clone());
            }
            self.songs.push(song);
            added += 1;
        }
        added
    }

    /// Puts `song` right after the current one (moving it if it is already queued).
    pub fn insert_next(&mut self, song: Song) {
        let Some(current) = self.index else {
            self.songs = vec![song];
            self.index = Some(0);
            return;
        };
        if self.songs[current].video_id == song.video_id {
            return;
        }
        let mut at = current + 1;
        if let Some(old) = self.songs.iter().position(|s| s.video_id == song.video_id) {
            self.songs.remove(old);
            if old < current {
                self.index = Some(current - 1);
                at -= 1;
            }
        }
        if let Some(original) = &mut self.original
            && !original.iter().any(|s| s.video_id == song.video_id)
        {
            original.push(song.clone());
        }
        self.songs.insert(at.min(self.songs.len()), song);
    }

    /// Removes a song that is not the one playing. Returns false if it can't be removed.
    pub fn remove(&mut self, index: usize) -> bool {
        let Some(current) = self.index else {
            return false;
        };
        if index == current || index >= self.songs.len() {
            return false;
        }
        let song = self.songs.remove(index);
        if index < current {
            self.index = Some(current - 1);
        }
        if let Some(original) = &mut self.original {
            original.retain(|s| s.video_id != song.video_id);
        }
        true
    }

    pub fn set_shuffle(&mut self, on: bool) {
        match (on, self.is_shuffled()) {
            (true, false) => self.shuffle_on(),
            (false, true) => {
                let original = self.original.take().unwrap_or_default();
                let current_id = self.current().map(|s| s.video_id.clone());
                self.index = current_id
                    .and_then(|id| original.iter().position(|s| s.video_id == id))
                    .or(if original.is_empty() { None } else { Some(0) });
                self.songs = original;
            }
            _ => {}
        }
    }

    /// Current song first, then the others in random order.
    fn shuffle_on(&mut self) {
        self.original = Some(self.songs.clone());
        let Some(i) = self.index else { return };
        let current = self.songs.remove(i);
        let mut rest = std::mem::take(&mut self.songs);
        self.shuffle_slice(&mut rest);
        self.songs = std::iter::once(current).chain(rest).collect();
        self.index = Some(0);
    }

    fn shuffle_slice(&mut self, items: &mut [Song]) {
        if self.seed == 0 {
            self.seed = store::now_millis() as u64 | 1;
        }
        // Fisher–Yates with xorshift; good enough to mix songs.
        for i in (1..items.len()).rev() {
            self.seed ^= self.seed << 13;
            self.seed ^= self.seed >> 7;
            self.seed ^= self.seed << 17;
            let j = (self.seed % (i as u64 + 1)) as usize;
            items.swap(i, j);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn songs(n: usize) -> Vec<Song> {
        (0..n)
            .map(|i| Song {
                video_id: format!("v{i}"),
                ..Song::default()
            })
            .collect()
    }

    fn song(id: &str) -> Song {
        Song {
            video_id: id.into(),
            ..Song::default()
        }
    }

    fn ids(q: &Queue) -> Vec<&str> {
        q.songs().iter().map(|s| s.video_id.as_str()).collect()
    }

    #[test]
    fn next_and_repeat() {
        let mut q = Queue::default();
        q.set(songs(3), 1, false);
        assert_eq!(q.current().unwrap().video_id, "v1");
        assert_eq!(q.next_index(RepeatMode::Off), Some(2));
        q.jump(2);
        assert_eq!(q.next_index(RepeatMode::Off), None);
        assert_eq!(q.next_index(RepeatMode::All), Some(0));
        assert_eq!(q.previous_index(), Some(1));
    }

    #[test]
    fn shuffle_keeps_current_first_and_restores_order() {
        let mut q = Queue::default();
        q.set(songs(20), 5, true);
        assert_eq!(q.current().unwrap().video_id, "v5");
        assert_eq!(q.index(), Some(0));
        let mut sorted: Vec<&str> = ids(&q);
        sorted.sort();
        assert_eq!(sorted.len(), 20);
        q.jump(3);
        let playing = q.current().unwrap().video_id.clone();
        q.set_shuffle(false);
        assert_eq!(
            ids(&q),
            ids(&{
                let mut plain = Queue::default();
                plain.set(songs(20), 0, false);
                plain
            })
        );
        assert_eq!(q.current().unwrap().video_id, playing);
    }

    #[test]
    fn append_skips_duplicates_and_keeps_original_in_sync() {
        let mut q = Queue::default();
        q.set(songs(2), 0, false);
        q.set_shuffle(true);
        let mut more = songs(4);
        more.drain(..1);
        assert_eq!(q.append(more), 2);
        q.set_shuffle(false);
        assert_eq!(ids(&q), vec!["v0", "v1", "v2", "v3"]);
    }

    #[test]
    fn insert_next_and_remove() {
        let mut q = Queue::default();
        q.set(vec![song("a"), song("b"), song("c")], 1, false);
        q.insert_next(song("a"));
        assert_eq!(ids(&q), ["b", "a", "c"]);
        assert_eq!(q.current().unwrap().video_id, "b");
        q.insert_next(song("d"));
        assert_eq!(ids(&q), ["b", "d", "a", "c"]);
        assert!(!q.remove(0));
        assert!(q.remove(3));
        assert_eq!(ids(&q), ["b", "d", "a"]);
    }
}

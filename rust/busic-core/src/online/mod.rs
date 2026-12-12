pub mod direct;
pub mod netease;
pub mod netease_crypto;
pub mod qqmusic;

use std::collections::HashSet;
use std::thread;

use crate::lyrics::OnlineLyricsProvider;
use crate::lyrics::parser::NeteaseLyricRawResult;
use crate::model::{AudioTrack, QqMusicLyric, TrackSource};
use crate::online::netease::NeteaseClient;

#[derive(Debug, Clone)]
pub struct OnlineSongSearchResult {
    pub tracks: Vec<AudioTrack>,
    pub unavailable: Vec<TrackSource>,
}

/// Concurrently queries NetEase Cloud Music and QQ Music and interleaves the results.
pub fn search_online_songs(query: &str, limit: usize) -> OnlineSongSearchResult {
    let q1 = query.to_string();
    let q2 = query.to_string();
    let ncm_handle =
        thread::spawn(move || NeteaseClient::global().search_songs(&q1, limit, 0).ok());
    let qq_handle = thread::spawn(move || qqmusic::search_songs(&q2, limit).ok());

    let ncm_songs = ncm_handle.join().ok().flatten();
    let qq_songs = qq_handle.join().ok().flatten();

    let mut unavailable = Vec::new();
    if ncm_songs.is_none() {
        unavailable.push(TrackSource::Netease);
    }
    if qq_songs.is_none() {
        unavailable.push(TrackSource::QqMusic);
    }

    let mut seen = HashSet::new();
    let first: Vec<AudioTrack> = ncm_songs
        .unwrap_or_default()
        .into_iter()
        .filter(|t| seen.insert(t.id.clone()))
        .collect();
    let second = qq_songs.unwrap_or_default();

    let max_len = first.len().max(second.len());
    let mut tracks = Vec::with_capacity(first.len() + second.len());
    for i in 0..max_len {
        if let Some(t) = first.get(i) {
            tracks.push(t.clone());
        }
        if let Some(t) = second.get(i) {
            tracks.push(t.clone());
        }
    }
    OnlineSongSearchResult {
        tracks,
        unavailable,
    }
}

pub struct DefaultOnlineLyricsProvider;

impl OnlineLyricsProvider for DefaultOnlineLyricsProvider {
    fn fetch_netease_lyric(&self, song_id: i64) -> Result<NeteaseLyricRawResult, String> {
        NeteaseClient::global().fetch_lyric(song_id)
    }

    fn search_netease_songs(&self, query: &str, limit: usize) -> Result<Vec<AudioTrack>, String> {
        NeteaseClient::global().search_songs(query, limit, 0)
    }

    fn fetch_qq_lyric(&self, song_id: i64) -> Result<QqMusicLyric, String> {
        qqmusic::fetch_lyrics(song_id)
    }
}

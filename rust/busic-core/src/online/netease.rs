use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};

use rand::RngExt;
use serde_json::{Map, Value, json};

use crate::http::{extract_set_cookies, shared_agent};
use crate::lyrics::parser::NeteaseLyricRawResult;
use crate::model::{
    AudioTrack, NeteaseAccount, NeteaseAlbumMeta, NeteasePlaylistMeta, NeteaseQuality, TrackSource,
};
use crate::online::netease_crypto::{
    self, XeapiOptions, XeapiPublicKey, encode_anonymous_username, form_encode, percent_encode,
    random_digits, random_hex,
};
use crate::persistence::now_epoch_ms;

const DOMAIN: &str = "https://music.163.com";
const API_DOMAIN: &str = "https://interface.music.163.com";
const EAPI_DOMAIN: &str = "https://interfacepc.music.163.com";
const XEAPI_DOMAIN: &str = "https://interface3.music.163.com";

const PC_OS: &str = "pc";
const PC_APPVER: &str = "3.1.29.205117";
const PC_OSVER: &str = "Microsoft-Windows-10-Professional-build-19045-64bit";
const PC_CHANNEL: &str = "netease";

const UA_WEAPI_PC: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36 Edg/124.0.0.0";
const UA_API_PC: &str = "Mozilla/5.0 (Windows NT 10.0; WOW64) AppleWebKit/537.36 (KHTML, like Gecko) Safari/537.36 Chrome/91.0.4472.164 NeteaseMusicDesktop/3.1.29.205117";
const UA_API_ANDROID: &str = "NeteaseMusic/9.5.61.260802021928(9005061);Dalvik/2.1.0 (Linux; U; Android 12; HBN-AL00 Build/cd737a2.0)";

const SONG_DETAIL_BATCH: usize = 400;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NeteaseQrState {
    Waiting,
    Scanned,
    Expired,
    Confirmed,
}

#[derive(Debug, Clone)]
pub struct NeteaseQrKeyResult {
    pub key: String,
    pub qr_url: String,
}

#[derive(Debug, Clone)]
pub struct NeteaseQrCheckResult {
    pub code: i32,
    pub state: NeteaseQrState,
    pub nickname: Option<String>,
    pub avatar_url: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct NeteaseSongUrlResult {
    pub url: Option<String>,
    pub bitrate: i32,
    pub audio_type: String,
    pub level: String,
    pub is_trial: bool,
    pub expires_at_ms: i64,
    pub error_message: Option<String>,
}

#[derive(Debug, Clone, Copy)]
enum CryptoMode {
    Eapi,
    Weapi,
    Xeapi,
}

struct RawResponse {
    body: Value,
    set_cookies: Vec<String>,
}

struct NeteaseState {
    cookies: HashMap<String, String>,
    device_id: String,
    cached_nmtid: String,
    nmtid_retries_left: i32,
    xeapi_public_key: Option<XeapiPublicKey>,
    xeapi_session_id: String,
    xeapi_session_key: String,
    preferred_quality: NeteaseQuality,
    stream_url_cache: HashMap<String, NeteaseSongUrlResult>,
    wnmcid: String,
}

impl NeteaseState {
    fn new() -> Self {
        let mut rng = rand::rng();
        let letters = b"abcdefghijklmnopqrstuvwxyz";
        let prefix: String = (0..6)
            .map(|_| letters[rng.random_range(0..letters.len())] as char)
            .collect();
        let wnmcid = format!("{prefix}.{}.01.0", now_epoch_ms());
        Self {
            cookies: HashMap::new(),
            device_id: random_hex(26, true),
            cached_nmtid: String::new(),
            nmtid_retries_left: 3,
            xeapi_public_key: None,
            xeapi_session_id: String::new(),
            xeapi_session_key: String::new(),
            preferred_quality: NeteaseQuality::Exhigh,
            stream_url_cache: HashMap::new(),
            wnmcid,
        }
    }
}

pub struct NeteaseClient {
    state: Mutex<NeteaseState>,
    anon_lock: Mutex<()>,
    xeapi_key_lock: Mutex<()>,
}

impl NeteaseClient {
    pub fn global() -> &'static Self {
        static INSTANCE: OnceLock<NeteaseClient> = OnceLock::new();
        INSTANCE.get_or_init(|| Self {
            state: Mutex::new(NeteaseState::new()),
            anon_lock: Mutex::new(()),
            xeapi_key_lock: Mutex::new(()),
        })
    }

    pub fn update_preferred_quality(&self, quality: NeteaseQuality) {
        self.state.lock().unwrap().preferred_quality = quality;
    }

    pub fn preferred_quality(&self) -> NeteaseQuality {
        self.state.lock().unwrap().preferred_quality
    }

    pub fn restore_cookies(&self, saved: &HashMap<String, String>) {
        let mut s = self.state.lock().unwrap();
        s.cookies = saved.clone();
        if let Some(dev) = saved.get("deviceId").filter(|v| !v.trim().is_empty()) {
            s.device_id = dev.clone();
        }
        if let Some(nmtid) = saved.get("NMTID").filter(|v| !v.trim().is_empty()) {
            s.cached_nmtid = nmtid.clone();
        }
    }

    pub fn export_cookies(&self) -> HashMap<String, String> {
        self.state.lock().unwrap().cookies.clone()
    }

    pub fn has_user_session(&self) -> bool {
        self.state
            .lock()
            .unwrap()
            .cookies
            .get("MUSIC_U")
            .is_some_and(|v| !v.trim().is_empty())
    }

    pub fn clear_session(&self) {
        let mut s = self.state.lock().unwrap();
        s.cookies.clear();
        s.cached_nmtid.clear();
        s.nmtid_retries_left = 3;
        s.xeapi_public_key = None;
        s.xeapi_session_id.clear();
        s.xeapi_session_key.clear();
        s.stream_url_cache.clear();
    }

    fn merge_set_cookies(&self, set_cookies: &[String], extra: &[(&str, &str)]) {
        let mut s = self.state.lock().unwrap();
        let mut changed = false;
        for raw in set_cookies {
            let first = raw.split(';').next().unwrap_or("");
            if let Some((k, v)) = first.split_once('=') {
                let k = k.trim();
                let v = v.trim();
                if !k.is_empty() {
                    if k == "NMTID" && !v.is_empty() {
                        s.cached_nmtid = v.to_string();
                    }
                    if s.cookies.get(k).map(String::as_str) != Some(v) {
                        s.cookies.insert(k.to_string(), v.to_string());
                        changed = true;
                    }
                }
            }
        }
        for &(k, v) in extra {
            if !k.is_empty() && !v.is_empty() && s.cookies.get(k).map(String::as_str) != Some(v) {
                s.cookies.insert(k.to_string(), v.to_string());
                changed = true;
            }
        }
        if changed {
            let dev = s.device_id.clone();
            s.cookies.insert("deviceId".to_string(), dev);
        }
    }

    // ===== Login Protocol =====

    pub fn create_qr_key(&self) -> Result<NeteaseQrKeyResult, String> {
        let res = self.send_request(
            "/api/login/qrcode/unikey",
            &json!({"type": 3}),
            CryptoMode::Eapi,
            &[],
        )?;
        let unikey = res
            .body
            .get("unikey")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                res.body
                    .get("data")
                    .and_then(|d| d.get("unikey"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
            });
        let Some(unikey) = unikey else {
            let msg = res
                .body
                .get("message")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or("Failed to get NetEase login QR code");
            return Err(msg.to_string());
        };
        Ok(NeteaseQrKeyResult {
            key: unikey.to_string(),
            qr_url: format!("https://music.163.com/login?codekey={unikey}"),
        })
    }

    pub fn check_qr_status(&self, key: &str) -> Result<NeteaseQrCheckResult, String> {
        let res = self.send_request(
            "/api/login/qrcode/client/login",
            &json!({"key": key, "type": 3}),
            CryptoMode::Eapi,
            &[],
        )?;
        let code = res.body.get("code").and_then(Value::as_i64).unwrap_or(801) as i32;
        let state = match code {
            800 => NeteaseQrState::Expired,
            802 => NeteaseQrState::Scanned,
            803 => NeteaseQrState::Confirmed,
            _ => NeteaseQrState::Waiting,
        };
        if code == 803 {
            self.merge_set_cookies(&res.set_cookies, &[]);
            self.state.lock().unwrap().stream_url_cache.clear();
            let _ = self.upload_device_name();
        }
        Ok(NeteaseQrCheckResult {
            code,
            state,
            nickname: res
                .body
                .get("nickname")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string),
            avatar_url: res
                .body
                .get("avatarUrl")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string),
        })
    }

    pub fn login_with_cookie(&self, raw_cookie: &str) -> Result<NeteaseAccount, String> {
        let parsed = parse_cookie_string(raw_cookie);
        if parsed.get("MUSIC_U").is_none_or(|v| v.trim().is_empty()) {
            return Err("Cookie is missing the MUSIC_U field".to_string());
        }
        let previous = self.export_cookies();
        {
            let mut s = self.state.lock().unwrap();
            s.cookies = parsed.clone();
            s.cookies.insert("os".to_string(), PC_OS.to_string());
            s.cookies
                .insert("appver".to_string(), PC_APPVER.to_string());
            s.cookies.insert("osver".to_string(), PC_OSVER.to_string());
            s.cookies
                .insert("channel".to_string(), PC_CHANNEL.to_string());
            let dev = parsed
                .get("deviceId")
                .filter(|v| !v.trim().is_empty())
                .cloned()
                .unwrap_or_else(|| s.device_id.clone());
            s.cookies.insert("deviceId".to_string(), dev);
        }
        match self.fetch_login_status() {
            Ok(Some(account)) => {
                self.state.lock().unwrap().stream_url_cache.clear();
                let _ = self.upload_device_name();
                Ok(account)
            }
            _ => {
                self.state.lock().unwrap().cookies = previous;
                Err("Cookie is invalid or expired. Please obtain a new one.".to_string())
            }
        }
    }

    pub fn fetch_login_status(&self) -> Result<Option<NeteaseAccount>, String> {
        let res = self.send_request(
            "/api/w/nuser/account/get",
            &json!({}),
            CryptoMode::Weapi,
            &[],
        )?;
        if res.body.get("code").and_then(Value::as_i64).unwrap_or(200) != 200 {
            return Ok(None);
        }
        let root = res
            .body
            .get("data")
            .filter(|v| v.is_object())
            .unwrap_or(&res.body);
        let Some(account_obj) = root.get("account").and_then(Value::as_object) else {
            return Ok(None);
        };
        if account_obj
            .get("anonimousUser")
            .and_then(Value::as_bool)
            .unwrap_or(false)
            || account_obj
                .get("anonimous")
                .and_then(Value::as_bool)
                .unwrap_or(false)
        {
            return Ok(None);
        }
        let Some(profile) = root.get("profile").and_then(Value::as_object) else {
            return Ok(None);
        };
        let user_id = profile.get("userId").and_then(Value::as_i64).unwrap_or(0);
        let nickname = profile
            .get("nickname")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        if user_id <= 0 || nickname.is_empty() {
            return Ok(None);
        }
        Ok(Some(NeteaseAccount {
            user_id,
            nickname,
            avatar_url: with_pic_size(profile.get("avatarUrl").and_then(Value::as_str), 200),
            vip_type: profile.get("vipType").and_then(Value::as_i64).unwrap_or(0) as i32,
        }))
    }

    pub fn refresh_login(&self) -> bool {
        if let Ok(res) = self.send_request(
            "/api/login/token/refresh",
            &json!({}),
            CryptoMode::Eapi,
            &[],
        ) {
            if res.body.get("code").and_then(Value::as_i64) == Some(200)
                && !res.set_cookies.is_empty()
            {
                self.merge_set_cookies(&res.set_cookies, &[]);
                return true;
            }
        }
        false
    }

    pub fn logout(&self) {
        let _ = self.send_request("/api/logout", &json!({}), CryptoMode::Eapi, &[]);
        self.clear_session();
    }

    fn upload_device_name(&self) -> Result<(), String> {
        let _ = self.send_request(
            "/api/deviceinfo/center/upload",
            &json!({"deviceName": "Busic (Rust)"}),
            CryptoMode::Eapi,
            &[],
        )?;
        Ok(())
    }

    pub fn ensure_anonymous_session(&self) {
        {
            let s = self.state.lock().unwrap();
            if s.cookies
                .get("MUSIC_U")
                .is_some_and(|v| !v.trim().is_empty())
                || s.cookies
                    .get("MUSIC_A")
                    .is_some_and(|v| !v.trim().is_empty())
            {
                return;
            }
        }
        let _guard = self.anon_lock.lock().unwrap();
        let dev = {
            let mut s = self.state.lock().unwrap();
            if s.cookies
                .get("MUSIC_U")
                .is_some_and(|v| !v.trim().is_empty())
                || s.cookies
                    .get("MUSIC_A")
                    .is_some_and(|v| !v.trim().is_empty())
            {
                return;
            }
            s.device_id = random_hex(26, true);
            s.device_id.clone()
        };
        let username = encode_anonymous_username(&dev);
        if let Ok(res) = self.send_request(
            "/api/register/anonimous",
            &json!({"username": username}),
            CryptoMode::Xeapi,
            &[],
        ) {
            let token = res.body.get("token").and_then(Value::as_str).unwrap_or("");
            let mut extra = vec![("deviceId", dev.as_str())];
            if !token.is_empty() {
                extra.push(("MUSIC_A", token));
            }
            self.merge_set_cookies(&res.set_cookies, &extra);
        }
    }

    // ===== Library, Playlists, Daily, Like, Search, Lyrics =====

    pub fn fetch_user_playlists(&self, uid: i64) -> Result<Vec<NeteasePlaylistMeta>, String> {
        let res = self.send_request(
            "/api/user/playlist",
            &json!({"uid": uid, "limit": 1000, "offset": 0, "includeVideo": true}),
            CryptoMode::Weapi,
            &[],
        )?;
        ensure_ok(&res.body)?;
        let Some(arr) = res.body.get("playlist").and_then(Value::as_array) else {
            return Ok(Vec::new());
        };
        let mut out = Vec::with_capacity(arr.len());
        for (i, item) in arr.iter().enumerate() {
            let id = item.get("id").and_then(Value::as_i64).unwrap_or(0);
            if id <= 0 {
                continue;
            }
            let special_type = item.get("specialType").and_then(Value::as_i64).unwrap_or(0);
            let creator = item.get("creator").and_then(Value::as_object);
            let creator_name = creator
                .and_then(|c| c.get("nickname"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let creator_id = creator
                .and_then(|c| c.get("userId"))
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let name = item
                .get("name")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("NetEase Playlist")
                .to_string();
            out.push(NeteasePlaylistMeta {
                id,
                name,
                cover_url: with_pic_size(item.get("coverImgUrl").and_then(Value::as_str), 300),
                track_count: item.get("trackCount").and_then(Value::as_i64).unwrap_or(0) as i32,
                creator_name,
                is_liked_playlist: special_type == 5 || i == 0,
                is_created_by_user: creator_id == uid || creator_id == 0,
            });
        }
        Ok(out)
    }

    pub fn fetch_playlist_tracks(
        &self,
        playlist_id: i64,
        name_hint: &str,
    ) -> Result<Vec<AudioTrack>, String> {
        self.ensure_anonymous_session();
        let res = self.send_request(
            "/api/v6/playlist/detail",
            &json!({"id": playlist_id, "n": 100000, "s": 8}),
            CryptoMode::Eapi,
            &[],
        )?;
        ensure_ok(&res.body)?;
        let Some(pl) = res.body.get("playlist").and_then(Value::as_object) else {
            return Ok(Vec::new());
        };
        let fallback_name = if name_hint.trim().is_empty() {
            "NetEase Playlist"
        } else {
            name_hint
        };
        let folder_name = pl
            .get("name")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(fallback_name);
        let source_id = format!("ncm_pl_{playlist_id}");
        let initial = parse_songs_array(
            pl.get("tracks").and_then(Value::as_array),
            folder_name,
            &source_id,
        );

        let have_ids: HashSet<i64> = initial.iter().filter_map(|t| t.netease_song_id).collect();
        let mut missing_ids = Vec::new();
        if let Some(track_ids) = pl.get("trackIds").and_then(Value::as_array) {
            for item in track_ids {
                if let Some(tid) = item.get("id").and_then(Value::as_i64) {
                    if tid > 0 && !have_ids.contains(&tid) {
                        missing_ids.push(tid);
                    }
                }
            }
        }
        if missing_ids.is_empty() {
            return Ok(initial);
        }

        let mut all = initial;
        let capped = &missing_ids[..missing_ids.len().min(1200)];
        for chunk in capped.chunks(SONG_DETAIL_BATCH) {
            if let Ok(batch) = self.fetch_songs_by_ids(chunk, folder_name, &source_id) {
                all.extend(batch);
            }
        }
        Ok(all)
    }

    pub fn fetch_songs_by_ids(
        &self,
        song_ids: &[i64],
        folder_name: &str,
        source_id: &str,
    ) -> Result<Vec<AudioTrack>, String> {
        if song_ids.is_empty() {
            return Ok(Vec::new());
        }
        self.ensure_anonymous_session();
        let c_array = format!(
            "[{}]",
            song_ids
                .iter()
                .map(|id| format!("{{\"id\":{id}}}"))
                .collect::<Vec<_>>()
                .join(",")
        );
        let res = self.send_request(
            "/api/v3/song/detail",
            &json!({"c": c_array}),
            CryptoMode::Eapi,
            &[],
        )?;
        ensure_ok(&res.body)?;
        let folder = if folder_name.trim().is_empty() {
            "NetEase Cloud Music"
        } else {
            folder_name
        };
        Ok(parse_songs_array(
            res.body.get("songs").and_then(Value::as_array),
            folder,
            source_id,
        ))
    }

    pub fn fetch_daily_recommend_songs(&self) -> Result<Vec<AudioTrack>, String> {
        let res = self.send_request(
            "/api/v3/discovery/recommend/songs",
            &json!({}),
            CryptoMode::Weapi,
            &[("os", "ios")],
        )?;
        ensure_ok(&res.body)?;
        let daily_arr = res
            .body
            .get("data")
            .and_then(|d| d.get("dailySongs"))
            .or_else(|| res.body.get("recommend"))
            .and_then(Value::as_array);
        Ok(parse_songs_array(daily_arr, "Daily Picks", "ncm_daily"))
    }

    pub fn fetch_like_list(&self, uid: i64) -> Result<HashSet<i64>, String> {
        let res = self.send_request(
            "/api/song/like/get",
            &json!({"uid": uid}),
            CryptoMode::Eapi,
            &[],
        )?;
        ensure_ok(&res.body)?;
        let ids = res
            .body
            .get("ids")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_i64)
                    .filter(|&id| id > 0)
                    .collect()
            })
            .unwrap_or_default();
        Ok(ids)
    }

    pub fn toggle_like_song(&self, song_id: i64, like: bool) -> bool {
        let res = self.send_request(
            "/api/radio/like",
            &json!({
                "alg": "itembased",
                "trackId": song_id.to_string(),
                "like": like,
                "time": "3"
            }),
            CryptoMode::Weapi,
            &[],
        );
        res.map(|r| r.body.get("code").and_then(Value::as_i64) == Some(200))
            .unwrap_or(false)
    }

    pub fn search_songs(
        &self,
        keywords: &str,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<AudioTrack>, String> {
        let q = keywords.trim();
        if q.is_empty() {
            return Ok(Vec::new());
        }
        self.ensure_anonymous_session();
        let res = self.send_request(
            "/api/cloudsearch/pc",
            &json!({
                "s": q,
                "type": 1,
                "limit": limit,
                "offset": offset,
                "total": true
            }),
            CryptoMode::Eapi,
            &[],
        )?;
        ensure_ok(&res.body)?;
        let songs = res
            .body
            .get("result")
            .and_then(|r| r.get("songs"))
            .and_then(Value::as_array);
        Ok(parse_songs_array(songs, "NetEase Search", "ncm_search"))
    }

    pub fn fetch_lyric(&self, song_id: i64) -> Result<NeteaseLyricRawResult, String> {
        self.ensure_anonymous_session();
        let new_data = json!({
            "id": song_id, "cp": false,
            "tv": 0, "lv": 0, "rv": 0, "kv": 0,
            "yv": 0, "ytv": 0, "yrv": 0
        });
        if let Ok(res) = self.send_request("/api/song/lyric/new", &new_data, CryptoMode::Eapi, &[])
        {
            if ensure_ok(&res.body).is_ok() {
                let parsed = parse_lyric_response(song_id, &res.body);
                if parsed.has_any_lyric() || parsed.is_pure_music {
                    return Ok(parsed);
                }
            }
        }
        let fallback_data = json!({
            "id": song_id,
            "lv": -1, "kv": -1, "tv": -1, "rv": -1,
            "yv": -1, "ytv": -1, "yrv": -1
        });
        let res = self.send_request("/api/song/lyric", &fallback_data, CryptoMode::Weapi, &[])?;
        ensure_ok(&res.body)?;
        Ok(parse_lyric_response(song_id, &res.body))
    }

    pub fn fetch_recommend_playlists(
        &self,
        limit: usize,
    ) -> Result<Vec<NeteasePlaylistMeta>, String> {
        if self.has_user_session() {
            if let Ok(res) = self.send_request(
                "/api/v1/discovery/recommend/resource",
                &json!({}),
                CryptoMode::Weapi,
                &[],
            ) {
                if res.body.get("code").and_then(Value::as_i64) == Some(200) {
                    let list = parse_recommend_playlists(
                        res.body.get("recommend").and_then(Value::as_array),
                        limit,
                    );
                    if !list.is_empty() {
                        return Ok(list);
                    }
                }
            }
        }
        self.ensure_anonymous_session();
        let res = self.send_request(
            "/api/personalized/playlist",
            &json!({"limit": limit, "total": true, "n": 1000}),
            CryptoMode::Weapi,
            &[],
        )?;
        ensure_ok(&res.body)?;
        Ok(parse_recommend_playlists(
            res.body.get("result").and_then(Value::as_array),
            limit,
        ))
    }

    pub fn fetch_home_albums(&self, limit: usize) -> Result<Vec<NeteaseAlbumMeta>, String> {
        let mut collected = Vec::with_capacity(limit);
        let mut seen = HashSet::new();

        if self.has_user_session() {
            if let Ok(res) = self.send_request(
                "/api/album/sublist",
                &json!({"limit": limit, "offset": 0, "total": true}),
                CryptoMode::Weapi,
                &[],
            ) {
                if res.body.get("code").and_then(Value::as_i64) == Some(200) {
                    for al in
                        parse_albums_array(res.body.get("data").and_then(Value::as_array), "Saved")
                    {
                        if collected.len() < limit && seen.insert(al.id) {
                            collected.push(al);
                        }
                    }
                }
            }
        }

        if collected.len() < limit {
            self.ensure_anonymous_session();
            if let Ok(res) = self.send_request(
                "/api/album/new",
                &json!({"area": "ALL", "offset": 0, "total": true, "limit": limit}),
                CryptoMode::Weapi,
                &[],
            ) {
                if res.body.get("code").and_then(Value::as_i64) == Some(200) {
                    for al in
                        parse_albums_array(res.body.get("albums").and_then(Value::as_array), "New")
                    {
                        if collected.len() < limit && seen.insert(al.id) {
                            collected.push(al);
                        }
                    }
                }
            }
        }
        Ok(collected)
    }

    pub fn fetch_album_tracks(
        &self,
        album_id: i64,
        title_hint: &str,
    ) -> Result<Vec<AudioTrack>, String> {
        self.ensure_anonymous_session();
        let res = self.send_request(
            &format!("/api/v1/album/{album_id}"),
            &json!({}),
            CryptoMode::Weapi,
            &[],
        )?;
        ensure_ok(&res.body)?;
        let album_obj = res.body.get("album");
        let fallback_name = if title_hint.trim().is_empty() {
            "NetEase Album"
        } else {
            title_hint
        };
        let album_name = album_obj
            .and_then(|a| a.get("name"))
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(fallback_name);
        let fallback_cover = with_pic_size(
            album_obj
                .and_then(|a| a.get("picUrl"))
                .and_then(Value::as_str),
            400,
        );
        let mut tracks = parse_songs_array(
            res.body.get("songs").and_then(Value::as_array),
            album_name,
            &format!("ncm_album_{album_id}"),
        );
        if let Some(cover) = fallback_cover {
            for t in &mut tracks {
                if t.album_art_uri.is_none() {
                    t.album_art_uri = Some(cover.clone());
                }
            }
        }
        Ok(tracks)
    }

    pub fn invalidate_song_url_cache(&self, song_id: i64) {
        let prefix = format!("{song_id}_");
        self.state
            .lock()
            .unwrap()
            .stream_url_cache
            .retain(|k, _| !k.starts_with(&prefix));
    }

    pub fn resolve_song_url(
        &self,
        song_id: i64,
        quality: Option<NeteaseQuality>,
    ) -> NeteaseSongUrlResult {
        let q = quality.unwrap_or_else(|| self.preferred_quality());
        let cache_key = format!("{song_id}_{}", q.api_level());
        let now = now_epoch_ms();
        if let Some(cached) = self
            .state
            .lock()
            .unwrap()
            .stream_url_cache
            .get(&cache_key)
            .cloned()
        {
            if cached.url.is_some() && cached.expires_at_ms - 60_000 > now {
                return cached;
            }
        }

        self.ensure_anonymous_session();
        let requested_at = now_epoch_ms();
        let data = json!({
            "ids": format!("[{song_id}]"),
            "level": q.api_level(),
            "encodeType": "flac"
        });

        let item = self
            .send_request(
                "/api/song/enhance/player/url/v1",
                &data,
                CryptoMode::Xeapi,
                &[],
            )
            .ok()
            .and_then(|r| r.body.get("data")?.as_array()?.first().cloned())
            .or_else(|| {
                self.send_request(
                    "/api/song/enhance/player/url/v1",
                    &data,
                    CryptoMode::Eapi,
                    &[],
                )
                .ok()
                .and_then(|r| r.body.get("data")?.as_array()?.first().cloned())
            });

        let result = parse_song_url_item(item.as_ref(), requested_at);
        if result.url.is_some() {
            self.state
                .lock()
                .unwrap()
                .stream_url_cache
                .insert(cache_key, result.clone());
            return result;
        }

        if q != NeteaseQuality::Exhigh && q != NeteaseQuality::Standard {
            let fb_data = json!({
                "ids": format!("[{song_id}]"),
                "level": NeteaseQuality::Exhigh.api_level(),
                "encodeType": "mp3"
            });
            let fb_item = self
                .send_request(
                    "/api/song/enhance/player/url/v1",
                    &fb_data,
                    CryptoMode::Xeapi,
                    &[],
                )
                .ok()
                .and_then(|r| r.body.get("data")?.as_array()?.first().cloned())
                .or_else(|| {
                    self.send_request(
                        "/api/song/enhance/player/url/v1",
                        &fb_data,
                        CryptoMode::Eapi,
                        &[],
                    )
                    .ok()
                    .and_then(|r| r.body.get("data")?.as_array()?.first().cloned())
                });
            let fb_result = parse_song_url_item(fb_item.as_ref(), now_epoch_ms());
            if fb_result.url.is_some() {
                self.state
                    .lock()
                    .unwrap()
                    .stream_url_cache
                    .insert(cache_key, fb_result.clone());
                return fb_result;
            }
        }
        result
    }

    // ===== Core Request Engine =====

    fn send_request(
        &self,
        uri: &str,
        data: &Value,
        crypto: CryptoMode,
        cookie_override: &[(&str, &str)],
    ) -> Result<RawResponse, String> {
        let mut last_err = String::new();
        for attempt in 1..=2 {
            let cookies = self.build_processed_cookies(crypto, cookie_override);
            let csrf = cookies.get("__csrf").cloned().unwrap_or_default();
            let mut headers: Vec<(String, String)> = Vec::new();
            let target_url: String;
            let form_fields: Vec<(String, String)>;
            let need_decrypt: bool;

            match crypto {
                CryptoMode::Weapi => {
                    headers.push(("Referer".to_string(), DOMAIN.to_string()));
                    headers.push(("User-Agent".to_string(), UA_WEAPI_PC.to_string()));
                    headers.push(("Cookie".to_string(), serialize_cookies(&cookies)));
                    let mut payload = data.as_object().cloned().unwrap_or_default();
                    payload.insert("csrf_token".to_string(), json!(csrf));
                    form_fields = netease_crypto::weapi(&Value::Object(payload))
                        .into_iter()
                        .collect();
                    target_url = format!("{DOMAIN}/weapi/{}", uri.trim_start_matches("/api/"));
                    need_decrypt = false;
                }
                CryptoMode::Eapi => {
                    let dev_id = self.state.lock().unwrap().device_id.clone();
                    let mut eapi_header = Map::new();
                    eapi_header.insert(
                        "osver".to_string(),
                        json!(cookies.get("osver").map(String::as_str).unwrap_or(PC_OSVER)),
                    );
                    eapi_header.insert(
                        "deviceId".to_string(),
                        json!(
                            cookies
                                .get("deviceId")
                                .map(String::as_str)
                                .unwrap_or(&dev_id)
                        ),
                    );
                    eapi_header.insert(
                        "os".to_string(),
                        json!(cookies.get("os").map(String::as_str).unwrap_or(PC_OS)),
                    );
                    eapi_header.insert(
                        "appver".to_string(),
                        json!(
                            cookies
                                .get("appver")
                                .map(String::as_str)
                                .unwrap_or(PC_APPVER)
                        ),
                    );
                    eapi_header.insert(
                        "versioncode".to_string(),
                        json!(
                            cookies
                                .get("versioncode")
                                .map(String::as_str)
                                .unwrap_or("140")
                        ),
                    );
                    eapi_header.insert("mobilename".to_string(), json!(""));
                    eapi_header.insert(
                        "buildver".to_string(),
                        json!((now_epoch_ms() / 1000).to_string()),
                    );
                    eapi_header.insert("resolution".to_string(), json!("1920x1080"));
                    eapi_header.insert("__csrf".to_string(), json!(csrf));
                    eapi_header.insert(
                        "channel".to_string(),
                        json!(
                            cookies
                                .get("channel")
                                .map(String::as_str)
                                .unwrap_or(PC_CHANNEL)
                        ),
                    );
                    eapi_header.insert("requestId".to_string(), json!(generate_request_id()));
                    for key in ["MUSIC_U", "MUSIC_A", "NMTID"] {
                        if let Some(v) = cookies.get(key).filter(|s| !s.is_empty()) {
                            eapi_header.insert(key.to_string(), json!(v));
                        }
                    }
                    headers.push((
                        "Cookie".to_string(),
                        serialize_json_as_cookies(&eapi_header),
                    ));
                    headers.push(("User-Agent".to_string(), UA_API_PC.to_string()));
                    let mut payload = data.as_object().cloned().unwrap_or_default();
                    payload.insert("e_r".to_string(), json!(false));
                    payload.insert("header".to_string(), Value::Object(eapi_header));
                    form_fields = netease_crypto::eapi(uri, &Value::Object(payload))
                        .into_iter()
                        .collect();
                    target_url = format!("{EAPI_DOMAIN}/eapi/{}", uri.trim_start_matches("/api/"));
                    need_decrypt = false;
                }
                CryptoMode::Xeapi => {
                    let public_key = self.ensure_xeapi_public_key()?;
                    let (dev_id, sess_id, sess_key) = {
                        let s = self.state.lock().unwrap();
                        (
                            cookies
                                .get("deviceId")
                                .cloned()
                                .unwrap_or_else(|| s.device_id.clone()),
                            s.xeapi_session_id.clone(),
                            s.xeapi_session_key.clone(),
                        )
                    };
                    let xeapi_os = "android";
                    let xeapi_appver = "9.1.65";
                    let xeapi_osver = "16";
                    let xeapi_buildver = (now_epoch_ms() / 1000).to_string();

                    headers.push(("User-Agent".to_string(), UA_API_ANDROID.to_string()));
                    headers.push(("X-Client-Enc-State".to_string(), "ENCRYPTED".to_string()));
                    headers.push(("x-aeapi".to_string(), "true".to_string()));
                    headers.push(("x-deviceid".to_string(), dev_id.clone()));
                    headers.push(("x-os".to_string(), xeapi_os.to_string()));
                    headers.push(("x-osver".to_string(), xeapi_osver.to_string()));
                    headers.push(("x-appver".to_string(), xeapi_appver.to_string()));
                    headers.push(("x-sdeviceid".to_string(), dev_id.clone()));
                    headers.push(("x-buildver".to_string(), xeapi_buildver.clone()));
                    if let Some(mu) = cookies.get("MUSIC_U").filter(|s| !s.is_empty()) {
                        headers.push(("x-music-u".to_string(), mu.clone()));
                    }
                    let mut xcookies = cookies.clone();
                    xcookies.insert("os".to_string(), xeapi_os.to_string());
                    xcookies.insert("osver".to_string(), xeapi_osver.to_string());
                    xcookies.insert("appver".to_string(), xeapi_appver.to_string());
                    xcookies.insert("buildver".to_string(), xeapi_buildver);
                    xcookies.insert("sDeviceId".to_string(), dev_id);
                    headers.push(("Cookie".to_string(), serialize_cookies(&xcookies)));

                    let mut string_data = Vec::new();
                    if let Some(obj) = data.as_object() {
                        for (k, v) in obj {
                            if k != "e_r" {
                                let sv = match v {
                                    Value::String(s) => s.clone(),
                                    Value::Null => String::new(),
                                    other => other.to_string(),
                                };
                                string_data.push((k.clone(), sv));
                            }
                        }
                    }
                    let encrypted = netease_crypto::xeapi(
                        uri,
                        &string_data,
                        &XeapiOptions {
                            public_key_state: public_key,
                            session_id: sess_id,
                            session_key: sess_key,
                            os: xeapi_os.to_string(),
                            method: "POST".to_string(),
                            content_type: "application/x-www-form-urlencoded;charset=utf-8"
                                .to_string(),
                        },
                    )?;
                    form_fields = vec![
                        ("C".to_string(), encrypted.c),
                        ("S".to_string(), encrypted.s),
                        ("R".to_string(), encrypted.r),
                    ];
                    target_url =
                        format!("{XEAPI_DOMAIN}/xeapi/{}", uri.trim_start_matches("/api/"));
                    need_decrypt = true;
                }
            }

            let post_body = form_encode(&form_fields);
            let mut req = shared_agent()
                .post(&target_url)
                .header("Content-Type", "application/x-www-form-urlencoded");
            for (k, v) in &headers {
                req = req.header(k.as_str(), v.as_str());
            }

            match req.send(post_body.as_bytes()) {
                Ok(resp) => {
                    let http_status = resp.status().as_u16() as i64;
                    let set_cookies = extract_set_cookies(&resp);
                    if matches!(crypto, CryptoMode::Eapi) {
                        let mut s = self.state.lock().unwrap();
                        if s.cached_nmtid.is_empty() && s.nmtid_retries_left > 0 {
                            s.nmtid_retries_left -= 1;
                            for c in &set_cookies {
                                for part in c.split(';') {
                                    if let Some(val) = part.trim().strip_prefix("NMTID=") {
                                        if !val.is_empty() {
                                            s.cached_nmtid = val.to_string();
                                            s.cookies.insert("NMTID".to_string(), val.to_string());
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if matches!(crypto, CryptoMode::Xeapi) {
                        let ssid = resp
                            .headers()
                            .get("x-encr-ssid")
                            .and_then(|v| v.to_str().ok());
                        let sskey = resp
                            .headers()
                            .get("x-encr-sskey")
                            .and_then(|v| v.to_str().ok());
                        if let (Some(id), Some(key)) = (ssid, sskey) {
                            if !id.is_empty() && !key.is_empty() {
                                let mut s = self.state.lock().unwrap();
                                s.xeapi_session_id = id.to_string();
                                s.xeapi_session_key = key.to_string();
                            }
                        }
                    }

                    let raw_bytes = resp.into_body().read_to_vec().unwrap_or_default();
                    let body = if raw_bytes.is_empty() {
                        json!({"code": http_status})
                    } else if need_decrypt {
                        netease_crypto::xeapi_res_decrypt(&raw_bytes).unwrap_or_else(|_| {
                            serde_json::from_slice(&raw_bytes)
                                .unwrap_or_else(|_| json!({"code": http_status}))
                        })
                    } else {
                        serde_json::from_slice(&raw_bytes)
                            .unwrap_or_else(|_| json!({"code": http_status}))
                    };
                    return Ok(RawResponse { body, set_cookies });
                }
                Err(e) => {
                    last_err = e.to_string();
                    if matches!(crypto, CryptoMode::Xeapi) && attempt == 1 {
                        let mut s = self.state.lock().unwrap();
                        s.xeapi_public_key = None;
                        s.xeapi_session_id.clear();
                        s.xeapi_session_key.clear();
                    }
                }
            }
        }
        Err(format!("NetEase request failed: {last_err}"))
    }

    fn ensure_xeapi_public_key(&self) -> Result<XeapiPublicKey, String> {
        if let Some(pk) = self.state.lock().unwrap().xeapi_public_key.clone() {
            return Ok(pk);
        }
        let _guard = self.xeapi_key_lock.lock().unwrap();
        if let Some(pk) = self.state.lock().unwrap().xeapi_public_key.clone() {
            return Ok(pk);
        }
        let dev_id = self.state.lock().unwrap().device_id.clone();
        let nonce = random_digits(16);
        let timestamp = now_epoch_ms().to_string();
        let form = vec![
            ("appVersion".to_string(), "9.5.61".to_string()),
            ("currentKeyVersion".to_string(), String::new()),
            ("deviceId".to_string(), dev_id.clone()),
            ("nonce".to_string(), nonce.clone()),
            ("os".to_string(), "android".to_string()),
            ("requestType".to_string(), "active".to_string()),
            (
                "signature".to_string(),
                netease_crypto::xeapi_sign(&timestamp, &nonce),
            ),
            ("t1".to_string(), String::new()),
            ("t2".to_string(), String::new()),
            ("timestamp".to_string(), timestamp),
            ("uid".to_string(), String::new()),
        ];
        let body = form_encode(&form);
        let resp = shared_agent()
            .post(&format!("{API_DOMAIN}/api/bsr/sk/get"))
            .header("User-Agent", UA_API_ANDROID)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .header("Cookie", &format!("deviceId={}", percent_encode(&dev_id)))
            .send(body.as_bytes())
            .map_err(|e| format!("Fetch xeapi public key failed: {e}"))?;
        let text = resp
            .into_body()
            .read_to_string()
            .map_err(|e| e.to_string())?;
        let json: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        let encrypted_data = json
            .get("data")
            .and_then(|d| d.get("encryptedData"))
            .and_then(Value::as_str)
            .unwrap_or("");
        if json.get("code").and_then(Value::as_i64) != Some(200) || encrypted_data.is_empty() {
            return Err("Failed to fetch xeapi public key".to_string());
        }
        let decrypted = netease_crypto::xeapi_decrypt_public_key(encrypted_data)?;
        if decrypted.sk.is_empty() {
            return Err("xeapi public key missing sk".to_string());
        }
        self.state.lock().unwrap().xeapi_public_key = Some(decrypted.clone());
        Ok(decrypted)
    }

    fn build_processed_cookies(
        &self,
        crypto: CryptoMode,
        override_pairs: &[(&str, &str)],
    ) -> HashMap<String, String> {
        let s = self.state.lock().unwrap();
        let mut out = s.cookies.clone();
        for &(k, v) in override_pairs {
            out.insert(k.to_string(), v.to_string());
        }
        let nuid = out
            .get("_ntes_nuid")
            .cloned()
            .unwrap_or_else(|| random_hex(16, false));
        out.entry("__remember_me".to_string())
            .or_insert_with(|| "true".to_string());
        out.entry("ntes_kaola_ad".to_string())
            .or_insert_with(|| "1".to_string());
        out.entry("_ntes_nuid".to_string())
            .or_insert_with(|| nuid.clone());
        out.entry("_ntes_nnid".to_string())
            .or_insert_with(|| format!("{nuid},{}", now_epoch_ms()));
        out.entry("WNMCID".to_string())
            .or_insert_with(|| s.wnmcid.clone());
        out.entry("WEVNSM".to_string())
            .or_insert_with(|| "1.0.0".to_string());
        out.entry("os".to_string())
            .or_insert_with(|| PC_OS.to_string());
        out.entry("appver".to_string())
            .or_insert_with(|| PC_APPVER.to_string());
        out.entry("osver".to_string())
            .or_insert_with(|| PC_OSVER.to_string());
        out.entry("channel".to_string())
            .or_insert_with(|| PC_CHANNEL.to_string());
        out.entry("deviceId".to_string())
            .or_insert_with(|| s.device_id.clone());

        if out.get("NMTID").is_none_or(|v| v.trim().is_empty()) {
            if !s.cached_nmtid.is_empty() {
                out.insert("NMTID".to_string(), s.cached_nmtid.clone());
            } else if s.nmtid_retries_left <= 0 || !matches!(crypto, CryptoMode::Eapi) {
                out.insert("NMTID".to_string(), format!("00O{}", random_hex(19, false)));
            }
        }
        out
    }
}

fn generate_request_id() -> String {
    let mut rng = rand::rng();
    let r: u32 = rng.random_range(0..1000);
    format!("{}_{r:04}", now_epoch_ms())
}

fn serialize_cookies(cookies: &HashMap<String, String>) -> String {
    cookies
        .iter()
        .map(|(k, v)| format!("{}={}", percent_encode(k), percent_encode(v)))
        .collect::<Vec<_>>()
        .join("; ")
}

fn serialize_json_as_cookies(obj: &Map<String, Value>) -> String {
    obj.iter()
        .map(|(k, v)| {
            let s = match v {
                Value::String(st) => st.clone(),
                Value::Null => String::new(),
                other => other.to_string(),
            };
            format!("{}={}", percent_encode(k), percent_encode(&s))
        })
        .collect::<Vec<_>>()
        .join("; ")
}

fn parse_cookie_string(raw: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let normalized = raw.replace(['\n', '\r'], ";");
    for part in normalized.split(';') {
        if let Some((k, v)) = part.split_once('=') {
            let k = k.trim();
            let v = v.trim();
            if !k.is_empty()
                && !k.eq_ignore_ascii_case("Path")
                && !k.eq_ignore_ascii_case("Domain")
                && !k.eq_ignore_ascii_case("Expires")
                && !k.eq_ignore_ascii_case("Max-Age")
                && !k.eq_ignore_ascii_case("SameSite")
            {
                out.insert(k.to_string(), v.to_string());
            }
        }
    }
    out
}

fn with_pic_size(url: Option<&str>, size: u32) -> Option<String> {
    let raw = url?.trim();
    if raw.is_empty() {
        return None;
    }
    let https = if let Some(rest) = raw.strip_prefix("http://") {
        format!("https://{rest}")
    } else {
        raw.to_string()
    };
    if https.contains("?param=") {
        Some(https)
    } else {
        Some(format!("{https}?param={size}y{size}"))
    }
}

fn ensure_ok(body: &Value) -> Result<(), String> {
    let code = body.get("code").and_then(Value::as_i64).unwrap_or(200);
    if code != 200 {
        let msg = body
            .get("message")
            .or_else(|| body.get("msg"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .unwrap_or_else(|| format!("NetEase API error ({code})"));
        return Err(msg);
    }
    Ok(())
}

fn parse_lyric_response(song_id: i64, body: &Value) -> NeteaseLyricRawResult {
    let field = |k: &str| {
        body.get(k)
            .and_then(|o| o.get("lyric"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    let pure_music = body
        .get("pureMusic")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        || body
            .get("nolyric")
            .and_then(Value::as_bool)
            .unwrap_or(false);
    NeteaseLyricRawResult {
        song_id,
        lrc: field("lrc"),
        tlyric: field("tlyric"),
        romalrc: field("romalrc"),
        yrc: field("yrc"),
        ytlrc: field("ytlrc"),
        yromalrc: field("yromalrc"),
        is_pure_music: pure_music,
    }
}

fn parse_recommend_playlists(arr: Option<&Vec<Value>>, limit: usize) -> Vec<NeteasePlaylistMeta> {
    let Some(arr) = arr else { return Vec::new() };
    let mut out = Vec::with_capacity(arr.len().min(limit));
    for item in arr {
        if out.len() >= limit {
            break;
        }
        let id = item.get("id").and_then(Value::as_i64).unwrap_or(0);
        if id <= 0 {
            continue;
        }
        let cover = item
            .get("picUrl")
            .or_else(|| item.get("coverImgUrl"))
            .and_then(Value::as_str);
        let creator = item
            .get("creator")
            .and_then(|c| c.get("nickname"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let copywriter = item
            .get("copywriter")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("Recommended Playlist")
            .to_string();
        out.push(NeteasePlaylistMeta {
            id,
            name,
            cover_url: with_pic_size(cover, 360),
            track_count: item.get("trackCount").and_then(Value::as_i64).unwrap_or(0) as i32,
            creator_name: if creator.is_empty() {
                copywriter.to_string()
            } else {
                creator.to_string()
            },
            is_liked_playlist: false,
            is_created_by_user: false,
        });
    }
    out
}

fn parse_albums_array(arr: Option<&Vec<Value>>, badge: &str) -> Vec<NeteaseAlbumMeta> {
    let Some(arr) = arr else { return Vec::new() };
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let id = item.get("id").and_then(Value::as_i64).unwrap_or(0);
        if id <= 0 {
            continue;
        }
        let artists: Vec<&str> = item
            .get("artists")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.get("name").and_then(Value::as_str).map(str::trim))
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let single_artist = item
            .get("artist")
            .and_then(|a| a.get("name"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let artist = if !artists.is_empty() {
            artists.join(" / ")
        } else if !single_artist.is_empty() {
            single_artist.to_string()
        } else {
            "Unknown Artist".to_string()
        };
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("Unknown Album")
            .to_string();
        out.push(NeteaseAlbumMeta {
            id,
            name,
            artist,
            cover_url: with_pic_size(item.get("picUrl").and_then(Value::as_str), 360),
            track_count: item.get("size").and_then(Value::as_i64).unwrap_or(0) as i32,
            badge: badge.to_string(),
        });
    }
    out
}

fn parse_song_url_item(item: Option<&Value>, requested_at: i64) -> NeteaseSongUrlResult {
    let Some(item) = item else {
        return NeteaseSongUrlResult {
            error_message: Some("Failed to get NetEase stream URL".to_string()),
            ..Default::default()
        };
    };
    if let Some(raw_url) = item
        .get("url")
        .and_then(Value::as_str)
        .filter(|u| u.starts_with("http"))
    {
        let expi_sec = item
            .get("expi")
            .and_then(Value::as_i64)
            .unwrap_or(1200)
            .max(180);
        return NeteaseSongUrlResult {
            url: Some(raw_url.to_string()),
            bitrate: item.get("br").and_then(Value::as_i64).unwrap_or(0) as i32,
            audio_type: item
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            level: item
                .get("level")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            is_trial: item.get("freeTrialInfo").is_some_and(|v| !v.is_null()),
            expires_at_ms: requested_at + expi_sec * 1000,
            error_message: None,
        };
    }
    let fee = item.get("fee").and_then(Value::as_i64).unwrap_or(0);
    let msg = if fee == 1 || fee == 4 {
        "Requires NetEase VIP or digital album purchase"
    } else {
        "Track is unavailable due to copyright restrictions"
    };
    NeteaseSongUrlResult {
        error_message: Some(msg.to_string()),
        ..Default::default()
    }
}

fn parse_songs_array(
    arr: Option<&Vec<Value>>,
    folder_name: &str,
    source_id: &str,
) -> Vec<AudioTrack> {
    let Some(arr) = arr else { return Vec::new() };
    let now_sec = now_epoch_ms() / 1000;
    let mut out = Vec::with_capacity(arr.len());
    for (i, song) in arr.iter().enumerate() {
        let song_id = song.get("id").and_then(Value::as_i64).unwrap_or(0);
        if song_id <= 0 {
            continue;
        }
        let title = song
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Unknown Track")
            .to_string();
        let artists_arr = song
            .get("ar")
            .or_else(|| song.get("artists"))
            .and_then(Value::as_array);
        let artist_names: Vec<&str> = artists_arr
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.get("name").and_then(Value::as_str).map(str::trim))
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let artist = if artist_names.is_empty() {
            "Unknown Artist".to_string()
        } else {
            artist_names.join(" / ")
        };
        let album_obj = song.get("al").or_else(|| song.get("album"));
        let album = album_obj
            .and_then(|a| a.get("name"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Unknown Album")
            .to_string();
        let cover_url = with_pic_size(
            album_obj
                .and_then(|a| a.get("picUrl"))
                .and_then(Value::as_str),
            400,
        );
        let duration_ms = song
            .get("dt")
            .or_else(|| song.get("duration"))
            .and_then(Value::as_i64)
            .unwrap_or(0)
            .max(0);
        let has_hr = song.get("hr").is_some_and(|v| !v.is_null());
        let has_sq = song.get("sq").is_some_and(|v| !v.is_null());
        let fee = song.get("fee").and_then(Value::as_i64).unwrap_or(0);
        let badge = if has_hr {
            "Hi-Res"
        } else if has_sq {
            "SQ"
        } else if fee == 1 {
            "VIP"
        } else {
            "HQ"
        };

        out.push(AudioTrack {
            id: format!("ncm_{song_id}"),
            title,
            artist,
            album,
            uri: format!("netease://song/{song_id}"),
            album_art_uri: cover_url,
            duration_ms,
            folder_name: folder_name.to_string(),
            folder_path: format!("netease://{source_id}"),
            format_badge: badge.to_string(),
            is_lossless: has_hr || has_sq,
            is_hi_res: has_hr,
            source: TrackSource::Netease,
            source_id: Some(source_id.to_string()),
            netease_song_id: Some(song_id),
            date_added_sec: now_sec - (i as i64),
            file_path: None,
        });
    }
    out
}

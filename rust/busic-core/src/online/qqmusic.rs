use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use base64::Engine as _;
use rand::RngExt;
use regex::Regex;
use serde_json::{Value, json};
use sha1::{Digest as _, Sha1};
use url::Url;

use crate::http::{extract_cookie_map, long_poll_agent, no_redirect_agent};
use crate::lyrics::qrc_decoder::decode_qrc;
use crate::model::{
    AudioTrack, QqMusicAccount, QqMusicLoginMethod, QqMusicLyric, QqMusicPlaylist, QqMusicSession,
    TrackSource,
};
use crate::online::netease_crypto::{bytes_to_hex_lower, percent_encode, random_hex};
use crate::persistence::now_epoch_ms;

const PTLOGIN: &str = "https://ssl.ptlogin2.qq.com";
const PTLOGIN_REFERER: &str = "https://xui.ptlogin2.qq.com/";
const WECHAT_SITE: &str = "https://open.weixin.qq.com";
const WECHAT_APP_ID: &str = "wx48db31d50e334801";
const MUSICU: &str = "https://u.y.qq.com/cgi-bin/musicu.fcg";
const MUSIC_REFERER: &str = "https://y.qq.com";
const WEB_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36";
const MUSIC_AGENT: &str = "QQMusic 14090008(android 15)";

#[derive(Debug, Clone)]
pub struct QqMusicQrCode {
    pub method: QqMusicLoginMethod,
    pub key: String,
    pub image_bytes: Vec<u8>,
}

#[derive(Debug, Clone)]
pub enum QqMusicQrCheck {
    Waiting,
    Scanned,
    Expired,
    Canceled,
    Confirmed(QqMusicSession),
}

fn re_qq_arg() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"'((?:\\.|[^'\\])*)'").unwrap())
}

fn re_wx_uuid() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"uuid=([a-zA-Z0-9_-]+)").unwrap())
}

fn re_wx_status() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"window\.wx_errcode\s*=\s*(\d+)").unwrap())
}

fn re_wx_code() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"window\.wx_code\s*=\s*'([^']*)'").unwrap())
}

fn re_music_id() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"^[A-Za-z0-9]+$").unwrap())
}

struct HttpResp {
    body: Vec<u8>,
    cookies: HashMap<String, String>,
    location: Option<String>,
}

impl HttpResp {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

pub fn create_qr(method: QqMusicLoginMethod) -> Result<QqMusicQrCode, String> {
    match method {
        QqMusicLoginMethod::Qq => {
            let mut rng = rand::rng();
            let t: f64 = rng.random();
            let url = format!(
                "{PTLOGIN}/ptqrshow?appid=716027609&e=2&l=M&s=3&d=72&v=4&t={t}&daid=383&pt_3rd_aid=100497308"
            );
            let resp = http_request(
                &url,
                Some(PTLOGIN_REFERER),
                &HashMap::new(),
                WEB_AGENT,
                None,
                None,
                false,
                false,
                None,
            )?;
            let key = resp
                .cookies
                .get("qrsig")
                .cloned()
                .ok_or_else(|| "Missing QQ QR key".to_string())?;
            Ok(QqMusicQrCode {
                method,
                key,
                image_bytes: resp.body,
            })
        }
        QqMusicLoginMethod::Wechat => {
            let query = form_qs(&[
                ("appid", WECHAT_APP_ID),
                ("redirect_uri", &redirect_uri(method)),
                ("response_type", "code"),
                ("scope", "snsapi_login"),
                ("state", "STATE"),
                (
                    "href",
                    "https://y.qq.com/mediastyle/music_v17/src/css/popup_wechat.css#wechat_redirect",
                ),
            ]);
            let page = http_request(
                &format!("{WECHAT_SITE}/connect/qrconnect?{query}"),
                None,
                &HashMap::new(),
                WEB_AGENT,
                None,
                None,
                false,
                false,
                None,
            )?;
            let text = page.text();
            let key = re_wx_uuid()
                .captures(&text)
                .map(|c| c[1].to_string())
                .ok_or_else(|| "Missing WeChat QR key".to_string())?;
            let img = http_request(
                &format!("{WECHAT_SITE}/connect/qrcode/{key}"),
                Some(&format!("{WECHAT_SITE}/connect/qrconnect")),
                &HashMap::new(),
                WEB_AGENT,
                None,
                None,
                false,
                false,
                None,
            )?;
            Ok(QqMusicQrCode {
                method,
                key,
                image_bytes: img.body,
            })
        }
    }
}

pub fn check_qr(qr: &QqMusicQrCode) -> Result<QqMusicQrCheck, String> {
    match qr.method {
        QqMusicLoginMethod::Qq => check_qq(&qr.key),
        QqMusicLoginMethod::Wechat => check_wechat(&qr.key),
    }
}

fn check_qq(key: &str) -> Result<QqMusicQrCheck, String> {
    let ptqrtoken = hash33(key, 0).to_string();
    let action = format!("0-0-{}", now_epoch_ms());
    let query = form_qs(&[
        ("u1", "https://graph.qq.com/oauth2.0/login_jump"),
        ("ptqrtoken", &ptqrtoken),
        ("ptredirect", "0"),
        ("h", "1"),
        ("t", "1"),
        ("g", "1"),
        ("from_ui", "1"),
        ("ptlang", "2052"),
        ("action", &action),
        ("js_ver", "20102616"),
        ("js_type", "1"),
        ("pt_uistyle", "40"),
        ("aid", "716027609"),
        ("daid", "383"),
        ("pt_3rd_aid", "100497308"),
        ("has_onekey", "1"),
    ]);
    let mut qr_cookie = HashMap::new();
    qr_cookie.insert("qrsig".to_string(), key.to_string());
    let resp = http_request(
        &format!("{PTLOGIN}/ptqrlogin?{query}"),
        Some(PTLOGIN_REFERER),
        &qr_cookie,
        WEB_AGENT,
        None,
        None,
        false,
        false,
        None,
    )?;
    let callback = resp.text();
    let trimmed = callback.trim();
    if !trimmed.starts_with("ptuiCB(") {
        return Err("Invalid QQ QR status response".to_string());
    }
    let args: Vec<String> = re_qq_arg()
        .captures_iter(trimmed)
        .map(|c| c[1].to_string())
        .collect();
    match args.first().map(String::as_str) {
        Some("66") => Ok(QqMusicQrCheck::Waiting),
        Some("67") => Ok(QqMusicQrCheck::Scanned),
        Some("65") => Ok(QqMusicQrCheck::Expired),
        Some("68") => Ok(QqMusicQrCheck::Canceled),
        Some("0") => {
            let jump_str = args.get(2).map(String::as_str).unwrap_or("");
            let jump = Url::parse(jump_str).map_err(|_| "Invalid QQ jump URL".to_string())?;
            let mut merged = qr_cookie;
            merged.extend(resp.cookies);
            let code = authorize_qq(&jump, &merged)?;
            let qq_id = jump
                .query_pairs()
                .find(|(k, _)| k == "uin")
                .map(|(_, v)| v.into_owned());
            let scanned_nick = args.get(5).map(|s| s.replace("\\'", "'"));
            let session = exchange_code(
                QqMusicLoginMethod::Qq,
                &code,
                qq_id.as_deref(),
                scanned_nick.as_deref(),
            )?;
            Ok(QqMusicQrCheck::Confirmed(session))
        }
        _ => Err("Unexpected QQ QR status".to_string()),
    }
}

fn authorize_qq(jump: &Url, qr_cookies: &HashMap<String, String>) -> Result<String, String> {
    let host = jump.host_str().unwrap_or("").to_ascii_lowercase();
    let valid_host = host == "ptlogin2.graph.qq.com"
        || host.ends_with(".ptlogin2.graph.qq.com")
        || host == "ptlogin2.qq.com"
        || host.ends_with(".ptlogin2.qq.com");
    if jump.scheme() != "https" || !valid_host || jump.path() != "/check_sig" {
        return Err("Invalid QQ authorization redirect".to_string());
    }

    let verified = http_request(
        jump.as_str(),
        Some(PTLOGIN_REFERER),
        qr_cookies,
        WEB_AGENT,
        None,
        None,
        true,
        false,
        None,
    )?;
    let mut cookies = qr_cookies.clone();
    cookies.extend(verified.cookies);
    let session_key = cookies
        .get("p_skey")
        .or_else(|| cookies.get("p_sKey"))
        .or_else(|| cookies.get("skey"))
        .or_else(|| cookies.get("pskey"))
        .cloned()
        .ok_or_else(|| "Missing QQ authorization session".to_string())?;

    let state = random_hex(16, false);
    let ui = random_hex(16, false);
    let gtk = hash33(&session_key, 5381).to_string();
    let auth_time = now_epoch_ms().to_string();
    let redir = redirect_uri(QqMusicLoginMethod::Qq);
    let payload = form_qs(&[
        ("response_type", "code"),
        ("client_id", "100497308"),
        ("redirect_uri", &redir),
        ("scope", "get_user_info,get_app_friends"),
        ("state", &state),
        ("switch", ""),
        ("from_ptlogin", "1"),
        ("src", "1"),
        ("update_auth", "1"),
        ("openapi", "1010_1030"),
        ("g_tk", &gtk),
        ("auth_time", &auth_time),
        ("ui", &ui),
    ]);

    let auth = http_request(
        "https://graph.qq.com/oauth2.0/authorize",
        Some(PTLOGIN_REFERER),
        &cookies,
        WEB_AGENT,
        Some("application/x-www-form-urlencoded"),
        Some(&payload),
        true,
        false,
        None,
    )?;
    let loc = auth
        .location
        .ok_or_else(|| "Missing QQ authorization redirect".to_string())?;
    let redirect = Url::parse(&loc).map_err(|_| "Invalid QQ redirect URL".to_string())?;
    let got_state = redirect
        .query_pairs()
        .find(|(k, _)| k == "state")
        .map(|(_, v)| v.into_owned());
    if redirect.scheme() != "https"
        || redirect.host_str() != Some("y.qq.com")
        || redirect.path() != "/portal/wx_redirect.html"
        || got_state.as_deref() != Some(state.as_str())
    {
        return Err("Invalid QQ authorization response".to_string());
    }
    redirect
        .query_pairs()
        .find(|(k, _)| k == "code")
        .map(|(_, v)| v.into_owned())
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| "Missing QQ authorization code".to_string())
}

fn check_wechat(key: &str) -> Result<QqMusicQrCheck, String> {
    let url = format!(
        "https://lp.open.weixin.qq.com/connect/l/qrconnect?uuid={key}&_={}",
        now_epoch_ms()
    );
    let resp = http_request(
        &url,
        Some(&format!("{WECHAT_SITE}/")),
        &HashMap::new(),
        WEB_AGENT,
        None,
        None,
        false,
        true,
        None,
    )?;
    let text = resp.text();
    let status = re_wx_status().captures(&text).map(|c| c[1].to_string());
    match status.as_deref() {
        Some("408") => Ok(QqMusicQrCheck::Waiting),
        Some("404") => Ok(QqMusicQrCheck::Scanned),
        Some("402") => Ok(QqMusicQrCheck::Expired),
        Some("403") => Ok(QqMusicQrCheck::Canceled),
        Some("405") => {
            let code = re_wx_code()
                .captures(&text)
                .map(|c| c[1].to_string())
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| "Missing WeChat authorization code".to_string())?;
            let session = exchange_code(QqMusicLoginMethod::Wechat, &code, None, None)?;
            Ok(QqMusicQrCheck::Confirmed(session))
        }
        _ => Err("Invalid WeChat QR status response".to_string()),
    }
}

fn exchange_code(
    method: QqMusicLoginMethod,
    code: &str,
    qq_id: Option<&str>,
    scanned_nickname: Option<&str>,
) -> Result<QqMusicSession, String> {
    let login = match method {
        QqMusicLoginMethod::Qq => music_request(
            Some(method),
            "QQConnectLogin.LoginServer",
            "QQLogin",
            json!({"code": code}),
            "0",
            None,
            false,
        )?,
        QqMusicLoginMethod::Wechat => music_request(
            Some(method),
            "music.login.LoginServer",
            "Login",
            json!({"code": code, "strAppid": WECHAT_APP_ID}),
            "0",
            None,
            false,
        )?,
    };
    let candidates = [
        json_field(&login, "str_musicid"),
        json_field(&login, "musicid"),
        qq_id.map(ToString::to_string),
    ];
    let id = candidates
        .into_iter()
        .flatten()
        .map(|s| s.trim_start_matches('o').to_string())
        .find(|s| s != "0" && !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        .ok_or_else(|| "Missing QQ Music account ID".to_string())?;
    let music_key =
        json_field(&login, "musickey").ok_or_else(|| "Missing QQ Music key".to_string())?;
    let nickname = json_field(&login, "nick").or_else(|| json_field(&login, "nickname"));
    let avatar = normalize_avatar(
        json_field(&login, "logo")
            .or_else(|| json_field(&login, "avatarUrl"))
            .as_deref(),
    );
    let profile = if nickname.is_none() || avatar.is_none() {
        fetch_profile(method, &id, &music_key)
    } else {
        None
    };
    let final_nick = nickname
        .or_else(|| profile.as_ref().and_then(|p| json_field(p, "nick")))
        .or_else(|| profile.as_ref().and_then(|p| json_field(p, "nickname")))
        .or_else(|| profile.as_ref().and_then(|p| json_field(p, "name")))
        .or_else(|| {
            scanned_nickname
                .filter(|s| !s.trim().is_empty())
                .map(ToString::to_string)
        })
        .unwrap_or_else(|| id.clone());
    let final_avatar = avatar
        .or_else(|| {
            profile
                .as_ref()
                .and_then(|p| normalize_avatar(json_field(p, "logo").as_deref()))
        })
        .or_else(|| {
            qq_id
                .map(|s| s.trim_start_matches('o'))
                .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
                .map(|uin| format!("https://q.qlogo.cn/headimg_dl?dst_uin={uin}&spec=100"))
        });

    let created_at = login
        .get("musickeyCreateTime")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let lifetime = login
        .get("keyExpiresIn")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let expires_at_ms = if created_at > 0 && lifetime > 0 {
        let created_ms = if created_at < 100_000_000_000 {
            created_at * 1000
        } else {
            created_at
        };
        Some(created_ms + lifetime * 1000)
    } else {
        None
    };
    Ok(QqMusicSession {
        account: QqMusicAccount {
            id,
            nickname: final_nick,
            avatar_url: final_avatar,
        },
        music_key,
        method,
        expires_at_ms,
        encrypted_uin: json_field(&login, "encryptUin"),
    })
}

fn fetch_profile(method: QqMusicLoginMethod, id: &str, key: &str) -> Option<Value> {
    music_request(
        Some(method),
        "music.UserInfo.userInfoServer",
        "GetLoginUserInfo",
        json!({}),
        id,
        Some(key),
        false,
    )
    .ok()
    .and_then(|v| v.get("info").cloned())
}

// ===== Catalog & Library API =====

pub fn search_songs(query: &str, limit: usize) -> Result<Vec<AudioTrack>, String> {
    let mut rng = rand::rng();
    let part1: u128 = (rng.random_range(1u64..21) as u128) << 54;
    let part2: u128 = (rng.random_range(0u64..4_194_305) as u128) << 32;
    let part3: u128 = (now_epoch_ms().max(0) as u128) % 86_400_000;
    let search_id = (part1 + part2 + part3).to_string();

    let params = json!({
        "search_id": search_id,
        "remoteplace": "search.android.keyboard",
        "query": query,
        "page_num": 1,
        "num_per_page": limit,
        "search_type": 0,
        "highlight": 0,
        "nqc_flag": 0,
        "page_id": 1,
        "grp": 1
    });
    let result = music_request(
        None,
        "music.search.SearchCgiService",
        "DoSearchForQQMusicLite",
        params,
        "0",
        None,
        true,
    )?;
    let Some(items) = result
        .get("body")
        .and_then(|b| b.get("item_song"))
        .and_then(Value::as_array)
    else {
        return Ok(Vec::new());
    };
    let mut seen = HashSet::new();
    let mut tracks = Vec::new();
    for item in items {
        if let Some(t) = parse_song(item) {
            if seen.insert(t.id.clone()) {
                tracks.push(t);
            }
        }
    }
    Ok(tracks)
}

/// Fetches full metadata for a single QQ Music track by its `songmid` (used to self-heal
/// legacy playlist/favorite IDs that were persisted before track snapshots were stored).
pub fn fetch_song_by_mid(
    song_mid: &str,
    session: Option<&QqMusicSession>,
) -> Result<Option<AudioTrack>, String> {
    if !re_music_id().is_match(song_mid) {
        return Ok(None);
    }
    let result = music_request(
        session.map(|s| s.method),
        "music.pf_song_detail_svr",
        "get_song_detail_yqq",
        json!({ "song_mid": song_mid }),
        session.map(|s| s.account.id.as_str()).unwrap_or("0"),
        session.map(|s| s.music_key.as_str()),
        false,
    )?;
    let node = result.get("track_info").unwrap_or(&result);
    Ok(parse_song(node))
}

pub fn resolve_song_url(
    uri_str: &str,
    session: Option<&QqMusicSession>,
) -> Result<Option<String>, String> {
    let parsed = Url::parse(uri_str).map_err(|e| e.to_string())?;
    let mid = parsed
        .path_segments()
        .and_then(|mut s| s.next_back())
        .filter(|s| re_music_id().is_match(s))
        .ok_or_else(|| "Invalid QQ song mid".to_string())?
        .to_string();
    let media_mid = parsed
        .query_pairs()
        .find(|(k, _)| k == "mediaMid")
        .map(|(_, v)| v.into_owned())
        .filter(|s| re_music_id().is_match(s));
    let raw_type = parsed
        .query_pairs()
        .find(|(k, _)| k == "type")
        .and_then(|(_, v)| v.parse::<i32>().ok())
        .unwrap_or(0);
    let song_type = if raw_type == 1 { 0 } else { raw_type };

    let account_id = session.map(|s| s.account.id.as_str()).unwrap_or("");
    let music_key = session.map(|s| s.music_key.as_str());
    let gtk = hash33(music_key.unwrap_or(""), 5381);

    let comm = json!({
        "uin": account_id, "format": "json", "ct": 24, "cv": 4747474,
        "platform": "yqq.json", "chid": "0", "g_tk": gtk, "g_tk_new_20200303": gtk,
        "inCharset": "utf-8", "outCharset": "utf-8", "notice": 0, "needNewCode": 1
    });
    let candidates = [("M800", "mp3"), ("M500", "mp3"), ("C400", "m4a")];
    let filenames: Vec<String> = candidates
        .iter()
        .map(|(prefix, ext)| {
            let core = media_mid
                .as_deref()
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("{mid}{mid}"));
            format!("{prefix}{core}.{ext}")
        })
        .collect();
    let songmids: Vec<&str> = filenames.iter().map(|_| mid.as_str()).collect();
    let songtypes: Vec<i32> = filenames.iter().map(|_| song_type).collect();
    let guid = random_hex(16, false);

    let payload = json!({
        "comm": comm,
        "req_0": {
            "module": "music.vkey.GetVkey",
            "method": "UrlGetVkey",
            "param": {
                "guid": guid,
                "songmid": songmids,
                "filename": filenames,
                "songtype": songtypes,
                "uin": account_id,
                "ctx": 0
            }
        }
    });
    let root = post_music(
        &payload,
        &music_cookies(account_id, music_key, session.map(|s| s.method)),
        false,
        true,
    )?;
    let req0 = root.get("req_0");
    if root.get("code").and_then(Value::as_i64) != Some(0)
        || req0.and_then(|r| r.get("code")).and_then(Value::as_i64) != Some(0)
    {
        return Ok(None);
    }
    let Some(data) = req0.and_then(|r| r.get("data")) else {
        return Ok(None);
    };
    let server = data
        .get("sip")
        .and_then(Value::as_array)
        .and_then(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .find(|s| s.starts_with("https://"))
        })
        .unwrap_or("https://isure.stream.qqmusic.qq.com/");
    let streams = data
        .get("midurlinfo")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let path = filenames.iter().find_map(|fname| {
        streams.iter().find_map(|s| {
            if s.get("filename").and_then(Value::as_str) == Some(fname.as_str()) {
                s.get("purl")
                    .and_then(Value::as_str)
                    .filter(|p| !p.trim().is_empty())
                    .map(ToString::to_string)
            } else {
                None
            }
        })
    });
    let Some(path) = path else {
        return Ok(None);
    };
    let final_url = if path.starts_with("https://") {
        path
    } else if let Some(rest) = path.strip_prefix("http://") {
        format!("https://{rest}")
    } else {
        format!(
            "{}/{}",
            server.trim_end_matches('/'),
            path.trim_start_matches('/')
        )
    };
    Ok(Some(final_url))
}

pub fn fetch_lyrics(song_id: i64) -> Result<QqMusicLyric, String> {
    let params = json!({
        "songID": song_id, "songName": "", "singerName": "", "albumName": "",
        "crypt": 1, "ct": 19, "cv": 2111, "interval": 0, "type": 0,
        "lrc_t": 0, "qrc": 1, "qrc_t": 0, "trans": 1, "trans_t": 0,
        "roma": 1, "roma_t": 0
    });
    let data = music_request(
        None,
        "music.musichallSong.PlayLyricInfo",
        "GetPlayLyricInfo",
        params,
        "0",
        None,
        false,
    )?;
    let lyric_raw = data.get("lyric").and_then(Value::as_str).unwrap_or("");
    let trans_raw = data.get("trans").and_then(Value::as_str).unwrap_or("");
    let roma_raw = data.get("roma").and_then(Value::as_str).unwrap_or("");
    Ok(QqMusicLyric {
        text: decode_qrc(lyric_raw)?,
        translation: decode_qrc(trans_raw).unwrap_or_default(),
        romaji: decode_qrc(roma_raw).unwrap_or_default(),
    })
}

pub fn playlists(session: &QqMusicSession) -> Result<Vec<QqMusicPlaylist>, String> {
    let data = account_request(
        session,
        "PlaylistBaseRead",
        "GetPlaylistByUin",
        json!({"uin": session.account.id}),
    )?;
    let arr = data
        .get("v_playlist")
        .and_then(Value::as_array)
        .ok_or_else(|| "Missing QQ Music playlists".to_string())?;
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for item in arr {
        let dir = item
            .get("dirId")
            .or_else(|| item.get("dirid"))
            .and_then(Value::as_i64)
            .unwrap_or(0) as i32;
        if dir <= 0 || !seen.insert(dir) {
            continue;
        }
        let id = item
            .get("tid")
            .or_else(|| item.get("id"))
            .or_else(|| item.get("dissid"))
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let name = ["dirName", "title", "name", "dissname"]
            .iter()
            .find_map(|k| {
                item.get(*k)
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
            })
            .unwrap_or("")
            .to_string();
        let count = item
            .get("songNum")
            .or_else(|| item.get("songnum"))
            .and_then(Value::as_i64)
            .unwrap_or(0) as i32;
        out.push(QqMusicPlaylist {
            directory_id: dir,
            id,
            name,
            count,
        });
    }
    Ok(out)
}

pub fn playlist_tracks(
    session: &QqMusicSession,
    playlist: &QqMusicPlaylist,
) -> Result<Vec<AudioTrack>, String> {
    let mut tracks: Vec<AudioTrack> = Vec::new();
    let mut seen = HashSet::new();
    let mut offset = 0usize;
    loop {
        let mut params = json!({
            "disstid": playlist.id,
            "dirid": playlist.directory_id,
            "song_begin": offset,
            "song_num": 100,
            "tag": false,
            "userinfo": true,
            "orderlist": true,
            "onlysonglist": false
        });
        if playlist.id == 0 && playlist.is_liked() {
            if let Some(enc) = session.encrypted_uin.as_deref() {
                params["enc_host_uin"] = json!(enc);
            }
        }
        let data = music_request(
            Some(session.method),
            "music.srfDissInfo.DissInfo",
            "CgiGetDiss",
            params,
            &session.account.id,
            Some(&session.music_key),
            false,
        )?;
        if data.get("code").and_then(Value::as_i64).unwrap_or(0) != 0
            || data.get("subcode").and_then(Value::as_i64).unwrap_or(0) != 0
        {
            return Err("QQ Music playlist unavailable".to_string());
        }
        let page = data
            .get("songlist")
            .and_then(Value::as_array)
            .ok_or_else(|| "Missing QQ Music playlist tracks".to_string())?;
        for item in page {
            if let Some(t) = parse_song(item) {
                if seen.insert(t.id.clone()) {
                    tracks.push(t);
                }
            }
        }
        offset += page.len();
        let has_more = data.get("hasmore").and_then(Value::as_i64).unwrap_or(0) != 0
            || data
                .get("hasmore")
                .and_then(Value::as_bool)
                .unwrap_or(false);
        let total = data
            .get("total_song_num")
            .and_then(Value::as_u64)
            .map(|n| n as usize)
            .unwrap_or(offset);
        if page.is_empty() || (!has_more && offset >= total) {
            break;
        }
    }
    Ok(tracks)
}

pub fn create_playlist(session: &QqMusicSession, name: &str) -> Result<QqMusicPlaylist, String> {
    let data = account_request(
        session,
        "PlaylistBaseWrite",
        "AddPlaylist",
        json!({"dirName": name}),
    )?;
    let result = data.get("result");
    let dir_id = result
        .and_then(|r| r.get("dirId"))
        .and_then(Value::as_i64)
        .unwrap_or(0) as i32;
    if data.get("retCode").and_then(Value::as_i64).unwrap_or(-1) != 0 || dir_id <= 0 {
        return Err("Could not create QQ Music playlist".to_string());
    }
    let tid = result
        .and_then(|r| r.get("tid"))
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let dir_name = result
        .and_then(|r| r.get("dirName"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(name)
        .to_string();
    Ok(QqMusicPlaylist {
        directory_id: dir_id,
        id: tid,
        name: dir_name,
        count: 0,
    })
}

pub fn edit_playlist(
    session: &QqMusicSession,
    playlist: &QqMusicPlaylist,
    track: &AudioTrack,
    add: bool,
) -> Result<(), String> {
    let song_id = track
        .qq_music_song_id()
        .ok_or_else(|| "Missing QQ Music song ID".to_string())?;
    let original = Url::parse(&track.uri)
        .ok()
        .and_then(|u| {
            u.query_pairs()
                .find(|(k, _)| k == "type")
                .and_then(|(_, v)| v.parse::<i32>().ok())
        })
        .unwrap_or(0);
    let song_type = match original {
        0 | 1 => 0,
        5 | 111 | 112 | 113 => original,
        _ => 1,
    };
    let params = json!({
        "dirId": playlist.directory_id,
        "tid": playlist.id,
        "bFmtUtf8": true,
        "v_songInfo": [{"songId": song_id, "songType": song_type}]
    });
    let res = account_request(
        session,
        "PlaylistDetailWrite",
        if add { "AddSonglist" } else { "DelSonglist" },
        params,
    )?;
    if res.get("retCode").and_then(Value::as_i64).unwrap_or(-1) != 0 {
        return Err("Could not update QQ Music playlist".to_string());
    }
    Ok(())
}

fn account_request(
    session: &QqMusicSession,
    module: &str,
    method: &str,
    params: Value,
) -> Result<Value, String> {
    music_request(
        Some(session.method),
        &format!("music.musicasset.{module}"),
        method,
        params,
        &session.account.id,
        Some(&session.music_key),
        false,
    )
}

fn music_request(
    method: Option<QqMusicLoginMethod>,
    module: &str,
    operation: &str,
    params: Value,
    id: &str,
    key: Option<&str>,
    search: bool,
) -> Result<Value, String> {
    let mut comm = json!({
        "ct": 11, "cv": 14090008, "v": 14090008, "chid": "10003505",
        "os_ver": "15", "phonetype": "24122RKC7C", "tmeAppID": "qqmusic",
        "nettype": "NETWORK_WIFI", "udid": "0", "OpenUDID": "0", "QIMEI36": "0",
        "uin": id
    });
    if let Some(m) = method {
        comm["tmeLoginType"] = json!(m.login_type());
    }
    if let Some(k) = key {
        comm["qq"] = json!(id);
        comm["authst"] = json!(k);
    }
    if search {
        comm["tmeAppID"] = json!("qqmusiclight");
        comm["cv"] = json!("1003006");
        comm["v"] = json!("1003006");
    }
    let payload = json!({
        "comm": comm,
        "request": {
            "module": module,
            "method": operation,
            "param": params
        }
    });
    let root = post_music(&payload, &music_cookies(id, key, method), search, false)?;
    let req_obj = root.get("request");
    let root_code = root.get("code").and_then(Value::as_i64).unwrap_or(-1);
    let code = if root_code != 0 {
        root_code
    } else {
        req_obj
            .and_then(|r| r.get("code"))
            .and_then(Value::as_i64)
            .unwrap_or(-1)
    };
    if code != 0 {
        return Err(format!("QQ Music API error ({code})"));
    }
    req_obj
        .and_then(|r| r.get("data"))
        .cloned()
        .ok_or_else(|| "Missing QQ Music response data".to_string())
}

fn post_music(
    payload: &Value,
    cookies: &HashMap<String, String>,
    search: bool,
    web: bool,
) -> Result<Value, String> {
    let body = payload.to_string();
    let endpoint = if search {
        format!(
            "https://u.y.qq.com/cgi-bin/musics.fcg?sign={}",
            sign_search_payload(&body)
        )
    } else {
        MUSICU.to_string()
    };
    let resp = http_request(
        &endpoint,
        Some(&format!("{MUSIC_REFERER}/")),
        cookies,
        if web { WEB_AGENT } else { MUSIC_AGENT },
        Some("application/json"),
        Some(&body),
        false,
        false,
        if web { Some(MUSIC_REFERER) } else { None },
    )?;
    serde_json::from_str(&resp.text()).map_err(|e| format!("Invalid QQ Music JSON: {e}"))
}

fn music_cookies(
    id: &str,
    key: Option<&str>,
    method: Option<QqMusicLoginMethod>,
) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let (Some(k), Some(m)) = (key, method) else {
        map.insert("tmeLoginType".to_string(), "-1".to_string());
        return map;
    };
    map.insert("uin".to_string(), id.to_string());
    map.insert("qm_str_musicid".to_string(), id.to_string());
    map.insert("qm_keyst".to_string(), k.to_string());
    map.insert("qqmusic_key".to_string(), k.to_string());
    map.insert("tmeLoginType".to_string(), m.login_type().to_string());
    if m == QqMusicLoginMethod::Wechat {
        map.insert("wxuin".to_string(), id.to_string());
    }
    map
}

pub fn sign_search_payload(body: &str) -> String {
    let digest = Sha1::digest(body.as_bytes());
    let hash = bytes_to_hex_lower(&digest);
    let hbytes = hash.as_bytes();
    let prefix_idx = [23, 14, 6, 36, 16, 7, 19];
    let suffix_idx = [16, 1, 32, 12, 19, 27, 8, 5];
    let prefix: String = prefix_idx.iter().map(|&i| hbytes[i] as char).collect();
    let suffix: String = suffix_idx.iter().map(|&i| hbytes[i] as char).collect();
    let mask: [u8; 20] = [
        89, 39, 179, 150, 218, 82, 58, 252, 177, 52, 186, 123, 120, 64, 242, 133, 143, 161, 121,
        179,
    ];
    let mut xored = [0u8; 20];
    for i in 0..20 {
        xored[i] = mask[i] ^ digest[i];
    }
    let middle = base64::engine::general_purpose::STANDARD_NO_PAD
        .encode(xored)
        .replace(['/', '+'], "");
    format!("zzc{prefix}{middle}{suffix}").to_ascii_lowercase()
}

pub fn hash33(value: &str, seed: i32) -> i32 {
    let mut hash = seed;
    for unit in value.encode_utf16() {
        hash = hash.wrapping_mul(33).wrapping_add(unit as i32);
    }
    hash & i32::MAX
}

fn parse_song(raw: &Value) -> Option<AudioTrack> {
    let song = raw
        .get("songInfo")
        .or_else(|| raw.get("songinfo"))
        .unwrap_or(raw);
    let mid = song
        .get("mid")
        .or_else(|| song.get("songmid"))
        .and_then(Value::as_str)
        .filter(|s| re_music_id().is_match(s))?;
    let title = song
        .get("title")
        .or_else(|| song.get("name"))
        .or_else(|| song.get("songname"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())?;
    let album = song.get("album");
    let album_mid = album
        .and_then(|a| a.get("mid").or_else(|| a.get("pmid")))
        .or_else(|| song.get("albummid"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let media_mid = song
        .get("file")
        .and_then(|f| f.get("media_mid"))
        .or_else(|| song.get("strMediaMid"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let song_type = song
        .get("type")
        .or_else(|| song.get("songtype"))
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let uri = format!(
        "qqmusic://song/{mid}?mediaMid={}&type={song_type}",
        percent_encode(media_mid)
    );
    let artist = song
        .get("singer")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|s| s.get("name").and_then(Value::as_str))
                .filter(|s| !s.trim().is_empty())
                .collect::<Vec<_>>()
                .join(" / ")
        })
        .unwrap_or_default();
    let album_name = album
        .and_then(|a| a.get("title").or_else(|| a.get("name")))
        .or_else(|| song.get("albumname"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let album_art = if re_music_id().is_match(album_mid) {
        Some(format!(
            "https://y.gtimg.cn/music/photo_new/T002R300x300M000{album_mid}.jpg"
        ))
    } else {
        None
    };
    let song_id = song
        .get("id")
        .or_else(|| song.get("songid"))
        .and_then(Value::as_i64)
        .filter(|&id| id > 0)
        .map(|id| id.to_string());

    Some(AudioTrack {
        id: format!("qq_{mid}"),
        title: title.to_string(),
        artist,
        album: album_name,
        uri,
        album_art_uri: album_art,
        duration_ms: song.get("interval").and_then(Value::as_i64).unwrap_or(0) * 1000,
        folder_name: String::new(),
        folder_path: String::new(),
        format_badge: "QQ".to_string(),
        is_lossless: false,
        is_hi_res: false,
        source: TrackSource::QqMusic,
        source_id: song_id,
        netease_song_id: None,
        date_added_sec: 0,
        file_path: None,
    })
}

#[allow(clippy::too_many_arguments)]
fn http_request(
    url: &str,
    referer: Option<&str>,
    cookies: &HashMap<String, String>,
    agent_ua: &str,
    content_type: Option<&str>,
    payload: Option<&str>,
    expect_redirect: bool,
    long_poll: bool,
    origin: Option<&str>,
) -> Result<HttpResp, String> {
    let agent = if long_poll {
        long_poll_agent()
    } else {
        no_redirect_agent()
    };
    let cookie_header = if cookies.is_empty() {
        None
    } else {
        Some(
            cookies
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join("; "),
        )
    };

    let resp = if let Some(body) = payload {
        let mut req = agent.post(url).header("User-Agent", agent_ua);
        if let Some(r) = referer {
            req = req.header("Referer", r);
        }
        if let Some(o) = origin {
            req = req.header("Origin", o);
        }
        if let Some(c) = cookie_header.as_deref() {
            req = req.header("Cookie", c);
        }
        if let Some(ct) = content_type {
            req = req.header("Content-Type", ct);
        }
        req.send(body.as_bytes())
            .map_err(|e| format!("QQ Music HTTP error: {e}"))?
    } else {
        let mut req = agent.get(url).header("User-Agent", agent_ua);
        if let Some(r) = referer {
            req = req.header("Referer", r);
        }
        if let Some(o) = origin {
            req = req.header("Origin", o);
        }
        if let Some(c) = cookie_header.as_deref() {
            req = req.header("Cookie", c);
        }
        req.call()
            .map_err(|e| format!("QQ Music HTTP error: {e}"))?
    };

    let status = resp.status().as_u16();
    if !(200..=299).contains(&status) && !(expect_redirect && (300..=399).contains(&status)) {
        return Err(format!("QQ Music HTTP {status}"));
    }
    let set_cookies = extract_cookie_map(&resp);
    let location = resp
        .headers()
        .get("location")
        .and_then(|v| v.to_str().ok())
        .map(ToString::to_string);
    let body = if expect_redirect {
        Vec::new()
    } else {
        resp.into_body().read_to_vec().unwrap_or_default()
    };
    Ok(HttpResp {
        body,
        cookies: set_cookies,
        location,
    })
}

fn redirect_uri(method: QqMusicLoginMethod) -> String {
    let login_type = if method == QqMusicLoginMethod::Qq {
        1
    } else {
        2
    };
    format!("{MUSIC_REFERER}/portal/wx_redirect.html?login_type={login_type}&surl={MUSIC_REFERER}/")
}

fn form_qs(fields: &[(&str, &str)]) -> String {
    fields
        .iter()
        .map(|(k, v)| format!("{k}={}", percent_encode(v)))
        .collect::<Vec<_>>()
        .join("&")
}

fn json_field(obj: &Value, name: &str) -> Option<String> {
    let v = obj.get(name)?;
    if v.is_null() {
        return None;
    }
    match v {
        Value::String(s) if !s.trim().is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn normalize_avatar(value: Option<&str>) -> Option<String> {
    let v = value?;
    if v.starts_with("https://") {
        Some(v.to_string())
    } else if let Some(rest) = v.strip_prefix("http://") {
        Some(format!("https://{rest}"))
    } else if v.starts_with("//") {
        Some(format!("https:{v}"))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash33_and_search_sign_produce_valid_format() {
        assert_eq!(hash33("test", 5381), 2090756197);
        let sig = sign_search_payload("{\"comm\":{}}");
        assert!(sig.starts_with("zzc"));
        assert!(!sig.contains('/'));
        assert!(!sig.contains('+'));
    }
}

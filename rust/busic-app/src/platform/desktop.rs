use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use busic_core::model::{AudioTrack, TrackSource};

use super::{
    MediaNotificationState, PermissionKind, PlatformBridge, SharedPlatform, SystemDynamicPalette,
};

pub struct DesktopPlatform {
    files_dir: PathBuf,
    cache_dir: PathBuf,
}

impl DesktopPlatform {
    pub fn new() -> SharedPlatform {
        let base = std::env::var_os("APPDATA")
            .or_else(|| std::env::var_os("XDG_DATA_HOME"))
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
            .unwrap_or_else(|| std::env::temp_dir())
            .join("Busic");
        let files_dir = base.join("files");
        let cache_dir = base.join("cache");
        let _ = std::fs::create_dir_all(&files_dir);
        let _ = std::fs::create_dir_all(&cache_dir);
        Arc::new(Self {
            files_dir,
            cache_dir,
        })
    }
}

impl PlatformBridge for DesktopPlatform {
    fn files_dir(&self) -> PathBuf {
        self.files_dir.clone()
    }

    fn cache_dir(&self) -> PathBuf {
        self.cache_dir.clone()
    }

    fn system_locale_tag(&self) -> String {
        std::env::var("LANG")
            .or_else(|_| std::env::var("LC_ALL"))
            .unwrap_or_else(|_| "zh-CN".to_string())
    }

    fn is_system_dark_mode(&self) -> bool {
        false
    }

    fn system_dynamic_palette(&self) -> Option<SystemDynamicPalette> {
        None
    }

    fn safe_insets_px(&self) -> (i32, i32, i32, i32, i32) {
        (0, 0, 0, 0, 0)
    }

    fn has_permission(&self, _kind: PermissionKind) -> bool {
        true
    }

    fn request_permission(&self, _kind: PermissionKind) {}

    fn open_app_settings(&self) {}

    fn scan_local_audio(&self) -> Vec<AudioTrack> {
        let mut tracks = Vec::new();
        let mut roots = Vec::new();
        if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
            roots.push(PathBuf::from(home).join("Music"));
        }
        for root in roots {
            if root.is_dir() {
                scan_dir_recursive(&root, &mut tracks, 0);
            }
        }
        tracks
    }

    fn open_content_file(&self, uri: &str) -> Result<File, String> {
        let path = uri.strip_prefix("file://").unwrap_or(uri);
        File::open(path).map_err(|e| format!("Failed to open {path}: {e}"))
    }

    fn read_embedded_artwork(&self, _uri: &str) -> Option<Vec<u8>> {
        None
    }

    fn load_breeze_model_bytes(&self) -> Result<Vec<u8>, String> {
        let candidates = [
            PathBuf::from("app/src/main/assets/sing/mss-model.onnx"),
            PathBuf::from("assets/sing/mss-model.onnx"),
            self.files_dir.join("sing/mss-model.onnx"),
        ];
        for path in candidates {
            if path.is_file() {
                return std::fs::read(&path)
                    .map_err(|e| format!("Failed reading {}: {e}", path.display()));
            }
        }
        Err("Breeze ONNX model file not found on desktop".to_string())
    }

    fn save_qr_to_gallery(&self, png_bytes: &[u8], prefix: &str) -> Option<String> {
        let path = self.cache_dir.join(format!("{prefix}.png"));
        std::fs::write(&path, png_bytes).ok()?;
        Some(path.to_string_lossy().to_string())
    }

    fn delete_saved_qr(&self, uri: &str) {
        let _ = std::fs::remove_file(uri);
    }

    fn launch_package(&self, _package_name: &str) -> bool {
        false
    }

    fn open_url(&self, url: &str) -> bool {
        #[cfg(target_os = "windows")]
        {
            std::process::Command::new("cmd")
                .args(["/C", "start", "", url])
                .spawn()
                .is_ok()
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = url;
            false
        }
    }

    fn copy_to_clipboard(&self, _text: &str) {}

    fn get_clipboard_text(&self) -> Option<String> {
        None
    }

    fn set_soft_keyboard(&self, _visible: bool) {}

    fn open_ime(&self, _text: &str, _is_search: bool) {}

    fn sync_ime_text(&self, _text: &str) {}

    fn set_light_status_bar(&self, _light_bg: bool) {}

    fn notify_first_frame_presented(&self) {}

    fn sync_media_notification(&self, _state: &MediaNotificationState) {}

    fn stop_media_notification(&self) {}

    fn move_task_to_back(&self) {}
}

fn scan_dir_recursive(dir: &Path, out: &mut Vec<AudioTrack>, depth: usize) {
    if depth > 4 || out.len() >= 2000 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            scan_dir_recursive(&path, out, depth + 1);
            continue;
        }
        let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
            continue;
        };
        if !matches!(
            ext.to_ascii_lowercase().as_str(),
            "mp3" | "flac" | "m4a" | "wav" | "ogg" | "aac" | "opus"
        ) {
            continue;
        }
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Unknown")
            .to_string();
        let folder_path = path
            .parent()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();
        let folder_name = path
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|s| s.to_str())
            .unwrap_or("Music")
            .to_string();
        let full = path.to_string_lossy().to_string();
        let (artist, title) = if let Some((a, t)) = stem.split_once(" - ") {
            (a.trim().to_string(), t.trim().to_string())
        } else {
            ("未知艺术家".to_string(), stem)
        };
        let upper_ext = ext.to_ascii_uppercase();
        let is_lossless = matches!(upper_ext.as_str(), "FLAC" | "WAV" | "ALAC");
        out.push(AudioTrack {
            id: format!("local_desk_{}", out.len() + 1),
            title,
            artist,
            album: folder_name.clone(),
            duration_ms: 0,
            uri: full.clone(),
            file_path: Some(full),
            folder_name,
            folder_path,
            date_added_sec: 0,
            album_art_uri: None,
            source: TrackSource::Local,
            source_id: None,
            netease_song_id: None,
            format_badge: upper_ext,
            is_lossless,
            is_hi_res: false,
        });
    }
}

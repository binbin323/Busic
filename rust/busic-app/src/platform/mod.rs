use std::fs::File;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use busic_core::model::AudioTrack;
use serde::Deserialize;

#[cfg(target_os = "android")]
pub mod android;
#[cfg(not(target_os = "android"))]
pub mod desktop;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SafeInsets {
    pub top: f32,
    pub bottom: f32,
    pub left: f32,
    pub right: f32,
    pub ime_bottom: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum PermissionKind {
    Audio = 1,
    Bluetooth = 2,
    Notification = 3,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PlatformEvent {
    MediaPlayPause,
    MediaPlay,
    MediaPause,
    MediaNext,
    MediaPrev,
    MediaSeek(i64),
    AudioNoisy,
    AudioFocusLoss,
    PermissionUpdated,
    OpenNowPlayingIntent,
    AppResumed,
    AppStopped,
    SystemThemeChanged,
    BackPressed,
    ImeTextChanged {
        text: String,
        sel_start: i32,
        sel_end: i32,
        dismissed: bool,
    },
    ImeAction(i32),
    ImeVisibilityChanged(bool),
    InsetsChangedPx {
        top: i32,
        bottom: i32,
        left: i32,
        right: i32,
        ime_bottom: i32,
    },
}

static EVENT_QUEUE: OnceLock<Mutex<Vec<PlatformEvent>>> = OnceLock::new();
static REPAINT_CTX: Mutex<Option<egui::Context>> = Mutex::new(None);

/// Registers the active `egui::Context` so background threads and Android UI-thread JNI
/// callbacks (IME text input, back button, media buttons, insets) wake the render loop immediately.
pub fn register_repaint_context(ctx: egui::Context) {
    if let Ok(mut guard) = REPAINT_CTX.lock() {
        *guard = Some(ctx);
    }
}

/// Immediately wakes the `winit` / `eframe` event loop from any thread (e.g. Android UI thread).
pub fn request_ui_repaint() {
    let ctx = REPAINT_CTX.lock().ok().and_then(|g| g.clone());
    if let Some(ctx) = ctx {
        ctx.request_repaint();
    }
}

pub fn push_platform_event(event: PlatformEvent) {
    let q = EVENT_QUEUE.get_or_init(|| Mutex::new(Vec::new()));
    if let Ok(mut guard) = q.lock() {
        guard.push(event);
    }
    request_ui_repaint();
}

pub fn drain_platform_events() -> Vec<PlatformEvent> {
    let q = EVENT_QUEUE.get_or_init(|| Mutex::new(Vec::new()));
    if let Ok(mut guard) = q.lock() {
        std::mem::take(&mut *guard)
    } else {
        Vec::new()
    }
}

#[derive(Debug, Clone)]
pub struct MediaNotificationState {
    pub track_id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub artwork_path: String,
    pub artwork_uri: String,
    pub track_uri: String,
    pub is_playing: bool,
    pub is_buffering: bool,
    pub position_ms: i64,
    pub duration_ms: i64,
    pub pause_on_noisy: bool,
    pub handle_audio_focus: bool,
    pub seq: u64,
    pub allow_start_service: bool,
}

/// Raw 24-bit RGB (`0xRRGGBB`) Material Design 3 dynamic color tokens supplied by the OS
/// (e.g. Android 14+ Monet wallpaper dynamic color `android.R.color.system_*`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemMd3Scheme {
    pub surface: u32,
    pub surface_container_lowest: u32,
    pub surface_container_low: u32,
    pub surface_container: u32,
    pub surface_container_high: u32,
    pub surface_container_highest: u32,
    pub on_surface: u32,
    pub on_surface_variant: u32,
    pub outline: u32,
    pub outline_variant: u32,
    pub primary: u32,
    pub on_primary: u32,
    pub primary_container: u32,
    pub on_primary_container: u32,
    pub secondary: u32,
    pub on_secondary: u32,
    pub secondary_container: u32,
    pub on_secondary_container: u32,
    pub tertiary: u32,
    pub on_tertiary: u32,
    pub tertiary_container: u32,
    pub on_tertiary_container: u32,
    pub error: u32,
    pub error_container: u32,
    pub on_error_container: u32,
    pub inverse_surface: u32,
    pub inverse_on_surface: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemDynamicPalette {
    pub light: SystemMd3Scheme,
    pub dark: SystemMd3Scheme,
}

pub trait PlatformBridge: Send + Sync {
    fn files_dir(&self) -> PathBuf;
    fn cache_dir(&self) -> PathBuf;
    fn system_locale_tag(&self) -> String;
    fn is_system_dark_mode(&self) -> bool;
    fn system_dynamic_palette(&self) -> Option<SystemDynamicPalette>;
    fn safe_insets_px(&self) -> (i32, i32, i32, i32, i32);

    fn has_permission(&self, kind: PermissionKind) -> bool;
    fn request_permission(&self, kind: PermissionKind);
    fn open_app_settings(&self);

    fn scan_local_audio(&self) -> Vec<AudioTrack>;
    fn open_content_file(&self, uri: &str) -> Result<File, String>;
    fn read_embedded_artwork(&self, uri: &str) -> Option<Vec<u8>>;
    fn load_asset_bytes(&self, rel_path: &str) -> Result<Vec<u8>, String>;
    fn load_breeze_model_bytes(&self) -> Result<Vec<u8>, String> {
        self.load_asset_bytes("sing/mss-model.onnx")
    }

    fn save_qr_to_gallery(&self, png_bytes: &[u8], prefix: &str) -> Option<String>;
    fn delete_saved_qr(&self, uri: &str);
    fn launch_package(&self, package_name: &str) -> bool;
    fn open_url(&self, url: &str) -> bool;
    fn copy_to_clipboard(&self, text: &str);
    fn get_clipboard_text(&self) -> Option<String>;
    fn set_soft_keyboard(&self, visible: bool);
    fn open_ime(&self, text: &str, is_search: bool);
    fn sync_ime_text(&self, text: &str);
    fn set_light_status_bar(&self, light_bg: bool);
    fn notify_first_frame_presented(&self);

    fn sync_media_notification(&self, state: &MediaNotificationState);
    fn stop_media_notification(&self);
    fn move_task_to_back(&self);
}

pub type SharedPlatform = Arc<dyn PlatformBridge>;

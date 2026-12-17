use std::ffi::CString;
use std::fs::File;
use std::io::Read;
use std::os::fd::{FromRawFd, OwnedFd};
use std::path::PathBuf;
use std::sync::Arc;

use android_activity::AndroidApp;
use busic_core::model::AudioTrack;
use jni::objects::{JByteArray, JClass, JObject, JString, JValue};
use jni::refs::Global;
use jni::sys::{jboolean, jint, jlong};
use jni::{EnvUnowned, JavaVM, jni_sig, jni_str};

use super::{
    MediaNotificationState, PermissionKind, PlatformBridge, PlatformEvent, SharedPlatform,
    SystemDynamicPalette, push_platform_event,
};

pub struct AndroidPlatform {
    app: AndroidApp,
    files_dir: PathBuf,
    cache_dir: PathBuf,
}

impl AndroidPlatform {
    pub fn new(app: AndroidApp) -> SharedPlatform {
        let mut p = Self {
            app,
            files_dir: PathBuf::from("/data/user/0/cn.bin.busic/files"),
            cache_dir: PathBuf::from("/data/user/0/cn.bin.busic/cache"),
        };
        if let Some(dir) = p.call_string_method(jni_str!("getFilesDirPath")) {
            if !dir.is_empty() {
                p.files_dir = PathBuf::from(dir);
            }
        }
        if let Some(dir) = p.call_string_method(jni_str!("getCacheDirPath")) {
            if !dir.is_empty() {
                p.cache_dir = PathBuf::from(dir);
            }
        }
        Arc::new(p)
    }

    fn with_activity<T>(
        &self,
        f: impl FnOnce(&mut jni::Env<'_>, &JObject<'_>) -> jni::errors::Result<T>,
    ) -> Option<T> {
        let vm = unsafe { JavaVM::from_raw(self.app.vm_as_ptr().cast()) };
        let raw_activity = self.app.activity_as_ptr() as jni::sys::jobject;
        if raw_activity.is_null() {
            return None;
        }
        match vm.attach_current_thread(|env| -> jni::errors::Result<T> {
            let activity = unsafe { env.as_cast_raw::<Global<JObject>>(&raw_activity)? };
            f(env, activity.as_ref())
        }) {
            Ok(val) => Some(val),
            Err(err) => {
                log::warn!("JNI call failed: {err:?}");
                None
            }
        }
    }

    fn call_string_method(&self, name: &jni::strings::JNIStr) -> Option<String> {
        self.with_activity(|env, act| {
            let res = env.call_method(act, name, jni_sig!("()Ljava/lang/String;"), &[])?;
            let obj = res.l()?;
            if obj.is_null() {
                return Ok(None);
            }
            let jstr = env.cast_local::<JString>(obj)?;
            Ok(Some(jstr.to_string()))
        })
        .flatten()
    }

    fn call_bool_method(&self, name: &jni::strings::JNIStr) -> bool {
        self.with_activity(|env, act| {
            let res = env.call_method(act, name, jni_sig!("()Z"), &[])?;
            res.z()
        })
        .unwrap_or(false)
    }
}

impl PlatformBridge for AndroidPlatform {
    fn files_dir(&self) -> PathBuf {
        self.files_dir.clone()
    }

    fn cache_dir(&self) -> PathBuf {
        self.cache_dir.clone()
    }

    fn system_locale_tag(&self) -> String {
        self.call_string_method(jni_str!("getSystemLocaleTag"))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "zh-CN".to_string())
    }

    fn is_system_dark_mode(&self) -> bool {
        self.call_bool_method(jni_str!("isSystemDarkMode"))
    }

    fn system_dynamic_palette(&self) -> Option<SystemDynamicPalette> {
        let json = self
            .call_string_method(jni_str!("getSystemDynamicColorsJson"))
            .filter(|s| !s.is_empty())?;
        match serde_json::from_str::<SystemDynamicPalette>(&json) {
            Ok(palette) => Some(palette),
            Err(err) => {
                log::warn!("Failed to parse Android MD3 dynamic colors JSON: {err}");
                None
            }
        }
    }

    fn safe_insets_px(&self) -> (i32, i32, i32, i32, i32) {
        let Some(raw) = self.call_string_method(jni_str!("getSafeInsetsPx")) else {
            return (0, 0, 0, 0, 0);
        };
        let parts: Vec<i32> = raw
            .split(',')
            .filter_map(|p| p.trim().parse::<i32>().ok())
            .collect();
        if parts.len() >= 5 {
            (parts[0], parts[1], parts[2], parts[3], parts[4])
        } else if parts.len() == 4 {
            (parts[0], parts[1], parts[2], parts[3], 0)
        } else {
            (0, 0, 0, 0, 0)
        }
    }

    fn has_permission(&self, kind: PermissionKind) -> bool {
        self.with_activity(|env, act| {
            let res = env.call_method(
                act,
                jni_str!("hasPermissionKind"),
                jni_sig!("(I)Z"),
                &[JValue::Int(kind as jint)],
            )?;
            res.z()
        })
        .unwrap_or(false)
    }

    fn request_permission(&self, kind: PermissionKind) {
        let _ = self.with_activity(|env, act| {
            env.call_method(
                act,
                jni_str!("requestPermissionKind"),
                jni_sig!("(I)V"),
                &[JValue::Int(kind as jint)],
            )?;
            Ok(())
        });
    }

    fn open_app_settings(&self) {
        let _ = self.with_activity(|env, act| {
            env.call_method(act, jni_str!("openAppSettings"), jni_sig!("()V"), &[])?;
            Ok(())
        });
    }

    fn scan_local_audio(&self) -> Vec<AudioTrack> {
        let Some(json) = self.call_string_method(jni_str!("scanLocalAudioJson")) else {
            return Vec::new();
        };
        serde_json::from_str::<Vec<AudioTrack>>(&json).unwrap_or_else(|e| {
            log::warn!("Failed to parse MediaStore audio JSON: {e}");
            Vec::new()
        })
    }

    fn open_content_file(&self, uri: &str) -> Result<File, String> {
        let fd = self
            .with_activity(|env, act| {
                let juri = env.new_string(uri)?;
                let res = env.call_method(
                    act,
                    jni_str!("openContentFd"),
                    jni_sig!("(Ljava/lang/String;)I"),
                    &[JValue::Object(&juri)],
                )?;
                res.i()
            })
            .unwrap_or(-1);
        if fd < 0 {
            return Err(format!("Failed to open Android content URI: {uri}"));
        }
        let owned = unsafe { OwnedFd::from_raw_fd(fd) };
        Ok(File::from(owned))
    }

    fn read_embedded_artwork(&self, uri: &str) -> Option<Vec<u8>> {
        self.with_activity(|env, act| {
            let juri = env.new_string(uri)?;
            let res = env.call_method(
                act,
                jni_str!("readEmbeddedArtwork"),
                jni_sig!("(Ljava/lang/String;)[B"),
                &[JValue::Object(&juri)],
            )?;
            let obj = res.l()?;
            if obj.is_null() {
                return Ok(None);
            }
            let arr = env.cast_local::<JByteArray>(obj)?;
            let bytes = env.convert_byte_array(&arr)?;
            if bytes.is_empty() {
                Ok(None)
            } else {
                Ok(Some(bytes))
            }
        })
        .flatten()
    }

    fn load_asset_bytes(&self, rel_path: &str) -> Result<Vec<u8>, String> {
        let assets = self.app.asset_manager();
        let path = CString::new(rel_path).map_err(|e| e.to_string())?;
        let mut asset = assets
            .open(&path)
            .ok_or_else(|| format!("Missing APK asset {rel_path}"))?;
        let mut bytes = Vec::with_capacity(asset.length());
        asset
            .read_to_end(&mut bytes)
            .map_err(|e| format!("Failed to read {rel_path}: {e}"))?;
        Ok(bytes)
    }

    fn save_qr_to_gallery(&self, png_bytes: &[u8], prefix: &str) -> Option<String> {
        self.with_activity(|env, act| {
            let arr = env.byte_array_from_slice(png_bytes)?;
            let jprefix = env.new_string(prefix)?;
            let res = env.call_method(
                act,
                jni_str!("saveQrToGallery"),
                jni_sig!("([BLjava/lang/String;)Ljava/lang/String;"),
                &[JValue::Object(&arr), JValue::Object(&jprefix)],
            )?;
            let obj = res.l()?;
            if obj.is_null() {
                return Ok(None);
            }
            let jstr = env.cast_local::<JString>(obj)?;
            let s = jstr.to_string();
            if s.is_empty() { Ok(None) } else { Ok(Some(s)) }
        })
        .flatten()
    }

    fn delete_saved_qr(&self, uri: &str) {
        let _ = self.with_activity(|env, act| {
            let juri = env.new_string(uri)?;
            env.call_method(
                act,
                jni_str!("deleteSavedQr"),
                jni_sig!("(Ljava/lang/String;)V"),
                &[JValue::Object(&juri)],
            )?;
            Ok(())
        });
    }

    fn launch_package(&self, package_name: &str) -> bool {
        self.with_activity(|env, act| {
            let jpkg = env.new_string(package_name)?;
            let res = env.call_method(
                act,
                jni_str!("launchPackage"),
                jni_sig!("(Ljava/lang/String;)Z"),
                &[JValue::Object(&jpkg)],
            )?;
            res.z()
        })
        .unwrap_or(false)
    }

    fn open_url(&self, url: &str) -> bool {
        self.with_activity(|env, act| {
            let jurl = env.new_string(url)?;
            let res = env.call_method(
                act,
                jni_str!("openUrl"),
                jni_sig!("(Ljava/lang/String;)Z"),
                &[JValue::Object(&jurl)],
            )?;
            res.z()
        })
        .unwrap_or(false)
    }

    fn copy_to_clipboard(&self, text: &str) {
        let _ = self.with_activity(|env, act| {
            let jtxt = env.new_string(text)?;
            env.call_method(
                act,
                jni_str!("copyToClipboard"),
                jni_sig!("(Ljava/lang/String;)V"),
                &[JValue::Object(&jtxt)],
            )?;
            Ok(())
        });
    }

    fn get_clipboard_text(&self) -> Option<String> {
        self.call_string_method(jni_str!("getClipboardText"))
            .filter(|s| !s.is_empty())
    }

    fn set_soft_keyboard(&self, visible: bool) {
        if visible {
            self.app.show_soft_input(false);
        } else {
            self.app.hide_soft_input(false);
        }
    }

    fn open_ime(&self, text: &str, is_search: bool) {
        let _ = self.with_activity(|env, act| {
            let jtxt = env.new_string(text)?;
            env.call_method(
                act,
                jni_str!("prepareIme"),
                jni_sig!("(Ljava/lang/String;Z)V"),
                &[JValue::Object(&jtxt), JValue::Bool(is_search)],
            )?;
            Ok(())
        });
        self.app.show_soft_input(false);
    }

    fn sync_ime_text(&self, text: &str) {
        let _ = self.with_activity(|env, act| {
            let jtxt = env.new_string(text)?;
            env.call_method(
                act,
                jni_str!("syncImeText"),
                jni_sig!("(Ljava/lang/String;)V"),
                &[JValue::Object(&jtxt)],
            )?;
            Ok(())
        });
    }

    fn set_light_status_bar(&self, light_bg: bool) {
        let _ = self.with_activity(|env, act| {
            env.call_method(
                act,
                jni_str!("setLightStatusBar"),
                jni_sig!("(Z)V"),
                &[JValue::Bool(light_bg)],
            )?;
            Ok(())
        });
    }

    fn notify_first_frame_presented(&self) {
        let _ = self.with_activity(|env, act| {
            env.call_method(act, jni_str!("onFirstFramePresented"), jni_sig!("()V"), &[])?;
            Ok(())
        });
    }

    fn sync_media_notification(&self, state: &MediaNotificationState) {
        let _ = self.with_activity(|env, act| {
            let jtrack_id = env.new_string(&state.track_id)?;
            let jtitle = env.new_string(&state.title)?;
            let jartist = env.new_string(&state.artist)?;
            let jalbum = env.new_string(&state.album)?;
            let jart_path = env.new_string(&state.artwork_path)?;
            let jart_uri = env.new_string(&state.artwork_uri)?;
            let jtrack_uri = env.new_string(&state.track_uri)?;
            env.call_method(
                act,
                jni_str!("syncMediaNotification"),
                jni_sig!("(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;ZZJJZZJZ)V"),
                &[
                    JValue::Object(&jtrack_id),
                    JValue::Object(&jtitle),
                    JValue::Object(&jartist),
                    JValue::Object(&jalbum),
                    JValue::Object(&jart_path),
                    JValue::Object(&jart_uri),
                    JValue::Object(&jtrack_uri),
                    JValue::Bool(state.is_playing),
                    JValue::Bool(state.is_buffering),
                    JValue::Long(state.position_ms as jlong),
                    JValue::Long(state.duration_ms as jlong),
                    JValue::Bool(state.pause_on_noisy),
                    JValue::Bool(state.handle_audio_focus),
                    JValue::Long(state.seq as jlong),
                    JValue::Bool(state.allow_start_service),
                ],
            )?;
            Ok(())
        });
    }

    fn stop_media_notification(&self) {
        let _ = self.with_activity(|env, act| {
            env.call_method(act, jni_str!("stopMediaNotification"), jni_sig!("()V"), &[])?;
            Ok(())
        });
    }

    fn move_task_to_back(&self) {
        let _ = self.with_activity(|env, act| {
            env.call_method(act, jni_str!("moveTaskToBackNative"), jni_sig!("()V"), &[])?;
            Ok(())
        });
    }
}

// ===== JNI callbacks invoked by BusicActivity & BusicMediaService =====

#[unsafe(no_mangle)]
pub extern "system" fn Java_cn_bin_busic_BusicMediaService_nativeOnMediaAction(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    action: jint,
) {
    let evt = match action {
        1 => PlatformEvent::MediaPlay,
        2 => PlatformEvent::MediaPause,
        3 => PlatformEvent::MediaPlayPause,
        4 => PlatformEvent::MediaNext,
        5 => PlatformEvent::MediaPrev,
        _ => return,
    };
    push_platform_event(evt);
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_cn_bin_busic_BusicMediaService_nativeOnMediaSeek(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    pos_ms: jlong,
) {
    push_platform_event(PlatformEvent::MediaSeek(pos_ms as i64));
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_cn_bin_busic_BusicMediaService_nativeOnAudioNoisy(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
) {
    push_platform_event(PlatformEvent::AudioNoisy);
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_cn_bin_busic_BusicMediaService_nativeOnAudioFocusLoss(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
) {
    push_platform_event(PlatformEvent::AudioFocusLoss);
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_cn_bin_busic_BusicActivity_nativeOnPermissionResult(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
) {
    push_platform_event(PlatformEvent::PermissionUpdated);
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_cn_bin_busic_BusicActivity_nativeOnOpenNowPlaying(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
) {
    push_platform_event(PlatformEvent::OpenNowPlayingIntent);
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_cn_bin_busic_BusicActivity_nativeOnInsetsChanged(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    top: jint,
    bottom: jint,
    left: jint,
    right: jint,
    ime_bottom: jint,
) {
    push_platform_event(PlatformEvent::InsetsChangedPx {
        top: top as i32,
        bottom: bottom as i32,
        left: left as i32,
        right: right as i32,
        ime_bottom: ime_bottom as i32,
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_cn_bin_busic_BusicActivity_nativeOnAppLifecycle(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    resumed: jboolean,
) {
    if resumed {
        push_platform_event(PlatformEvent::AppResumed);
    } else {
        push_platform_event(PlatformEvent::AppStopped);
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_cn_bin_busic_BusicActivity_nativeOnBackPressed(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
) {
    push_platform_event(PlatformEvent::BackPressed);
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_cn_bin_busic_BusicActivity_nativeOnThemeChanged(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
) {
    push_platform_event(PlatformEvent::SystemThemeChanged);
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_cn_bin_busic_BusicActivity_nativeOnImeTextChanged<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    text: JString<'local>,
    sel_start: jint,
    sel_end: jint,
    dismissed: jboolean,
) {
    let text_str = env
        .with_env(|e| -> jni::errors::Result<String> { text.try_to_string(e) })
        .resolve::<jni::errors::LogErrorAndDefault>();
    push_platform_event(PlatformEvent::ImeTextChanged {
        text: text_str,
        sel_start: sel_start as i32,
        sel_end: sel_end as i32,
        dismissed,
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_cn_bin_busic_BusicActivity_nativeOnImeAction(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    action: jint,
) {
    push_platform_event(PlatformEvent::ImeAction(action as i32));
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_cn_bin_busic_BusicActivity_nativeOnImeVisibilityChanged(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    visible: jboolean,
) {
    push_platform_event(PlatformEvent::ImeVisibilityChanged(visible));
}

# Busic (Pure Rust Edition)

Busic 是一款使用 **纯 Rust 原生架构** 构建的 Android 本地音乐播放器。UI 渲染、多格式音频解码、逐字歌词引擎、Breeze 端侧实时人声分轨、持久化与扩展音源均由 Rust 实现，仅保留极薄的 Android Kotlin 宿主壳用于对接系统生命周期、MediaStore 与系统媒体通知。

## 界面截图

<table>
  <tr>
    <th>首页</th>
    <th>本地曲库</th>
    <th>全屏播放</th>
    <th>人声分轨</th>
  </tr>
  <tr>
    <td><img src="docs/screenshots/home.png" alt="Busic 首页的本地音乐入口和迷你播放器" width="176"></td>
    <td><img src="docs/screenshots/library.png" alt="Busic 本地曲库的歌曲列表" width="176"></td>
    <td><img src="docs/screenshots/now-playing.png" alt="Busic 展示专辑封面和播放队列入口的全屏播放页" width="176"></td>
    <td><img src="docs/screenshots/stem-mixer.png" alt="Busic 播放页的人声与伴奏分轨面板" width="176"></td>
  </tr>
</table>

## 架构概览

```text
rust/
├── busic-core   # 数据模型、中英双语 i18n、原子 JSON 持久化、多格式逐字歌词引擎与直链音源客户端
├── busic-audio  # Symphonia 多格式解码器、Android AAudio / 桌面 cpal 输出、Breeze STFT/Sinc/ONNX 实时分轨引擎
└── busic-app    # egui + eframe (OpenGL ES 3 / GameActivity) 全套原生界面、异步封面缓存与 Android JNI 桥接
app/
└── src/main/
    ├── java/cn/bin/busic/
    │   ├── BusicActivity.kt     # 精简 GameActivity 宿主（权限、MediaStore、WindowInsets、ContentResolver FD）
    │   └── BusicMediaService.kt # 系统 MediaSession 前台服务（锁屏媒体卡片、音频焦点、拔出耳机自动暂停）
    └── assets/sing/mss-model.onnx # 内置 Breeze 端侧四轨人声分离模型
```

## 核心功能

- **本地曲库**　通过 Android MediaStore 扫描设备音频，按歌曲、专辑和文件夹浏览。支持 FLAC、WAV、MP3、M4A、OGG、AAC、ALAC 等格式，以及收藏、自建歌单与最近播放。
- **多格式逐字歌词**　内置零依赖 FLAC/MP3/MP4 内嵌歌词读取器与 LRC、Enhanced LRC、YRC、KRC、LYS、TTML 解析器，支持逐字卡拉 OK 扫描高亮、二重唱对齐、和声行、双语翻译/罗马音与在线搜索匹配。
- **Breeze 端侧实时人声分轨**　在 Rust 中完整实现 2048 点周期 Hann STFT/ISTFT、32 抽头 256 相位 Sinc 重采样与 `ort` ONNX Runtime 动态推理，播放页可实时在纯人声、原声与纯伴奏间丝滑调节。
- **播放管理与扩展音源**　支持断电/重开进度恢复、后台系统媒体控件、定时关闭，并支持添加自定义音频直链、M3U 与 JSON 歌单地址。

## 从源码构建

### 环境要求

- Rust 工具链（`rustup target add aarch64-linux-android`）与 `cargo-ndk`
- JDK 21、Android SDK（API 34–37.2）与 Android NDK

### 运行 Rust 单元测试

```bash
cargo test --workspace
```

### 运行桌面预览（Windows / Linux / macOS）

```bash
cargo run -p busic-app --bin busic-desktop
```

### 构建 Android APK

Windows PowerShell 一键构建：

```powershell
.\scripts\build-android.ps1          # Debug APK (arm64-v8a)
.\scripts\build-android.ps1 -Release # Release APK (arm64-v8a)
```

或直接使用 Gradle（会自动触发 `cargo ndk` 编译 `libbusic.so`）：

```bash
./gradlew :app:assembleDebug
```

输出 APK 位于 `app/build/outputs/apk/release/Busic_v<版本号>.apk`（Debug 为 `app/build/outputs/apk/debug/Busic_v<版本号>-debug.apk`）。如需同时包含 `x86_64` 模拟器架构，可附加 `-PincludeX86_64=true`（或 `-IncludeX86_64`）。

## 致谢

- 网易云音乐 API 协议参考：[NeteaseCloudMusicApiEnhanced](https://github.com/neteasecloudmusicapienhanced/api-enhanced)
- QQ 音乐接口与歌单读写参考：[SPlayer-Next](https://github.com/SPlayer-Dev/SPlayer-Next)、[QQMusicApi](https://github.com/L-1124/QQMusicApi)
- Rust 原生生态：[egui / eframe](https://github.com/emilk/egui)、[Symphonia](https://github.com/pdeljanov/Symphonia)、[ort](https://github.com/pykeio/ort)、[android-activity](https://github.com/rust-mobile/android-activity)

## 免责声明

本项目仅供个人学习与研究使用，禁止用于商业及非法用途。部分功能依赖第三方 API，使用者须自行确保其使用符合相关法律法规及服务协议。对于因使用本项目而产生的任何直接或间接后果，作者不承担任何责任。

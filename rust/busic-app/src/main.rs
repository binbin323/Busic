#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(not(target_os = "android"))]
fn main() -> eframe::Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let platform = busic::platform::desktop::DesktopPlatform::new();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Busic")
            .with_inner_size([412.0, 915.0])
            .with_min_inner_size([360.0, 640.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Busic",
        options,
        Box::new(move |cc| Ok(Box::new(busic::BusicApp::new(cc, platform)))),
    )
}

#[cfg(target_os = "android")]
fn main() {}

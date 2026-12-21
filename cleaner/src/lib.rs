//! BlackOut Cleaner: debloats a Google TV, finds privacy problems, blocks ads OS-wide
//! and installs BlackOut Launcher, all from the TV itself, driven by the remote.

pub mod adb;
pub mod adbkey;
pub mod catalog;
pub mod dns;
pub mod launcher;
pub mod scan;
pub mod ui;
pub mod worker;

use std::sync::{Arc, OnceLock};

/// Starts the worker thread and runs the UI until the window closes.
pub fn run(
    mut options: eframe::NativeOptions,
    adb_addr: String,
    data_dir: std::path::PathBuf,
    launcher_apk: Option<Vec<u8>>,
) -> eframe::Result {
    // The worker starts before the window exists, so it wakes the UI through a slot
    // that's filled in once egui's context is created.
    let ctx_slot: Arc<OnceLock<egui::Context>> = Arc::new(OnceLock::new());
    let wake_slot = Arc::clone(&ctx_slot);
    let apk = launcher_apk.map(Arc::new);
    let platform = worker::Platform {
        adb_addr,
        data_dir,
        launcher_apk: Arc::new(move || apk.as_ref().map(|a| a.to_vec())),
        wake: Arc::new(move || {
            if let Some(ctx) = wake_slot.get() {
                ctx.request_repaint();
            }
        }),
    };
    options.renderer = eframe::Renderer::Glow;
    eframe::run_native(
        "BlackOut Cleaner",
        options,
        Box::new(move |cc| {
            let _ = ctx_slot.set(cc.egui_ctx.clone());
            let w = worker::start(platform);
            Ok(Box::new(ui::CleanerApp::new(cc, w)))
        }),
    )
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(app: winit::platform::android::activity::AndroidApp) {
    use std::io::Read;

    android_logger::init_once(
        android_logger::Config::default()
            .with_max_level(log::LevelFilter::Info)
            .with_tag("BlackOutCleaner"),
    );
    let data_dir = app
        .internal_data_path()
        .unwrap_or_else(|| "/data/data/dev.blackhome.cleaner/files".into());
    // The launcher APK is tiny (about 16 KB), so it's read once up front.
    let launcher_apk = app.asset_manager().open(c"BlackOutLauncher.apk").and_then(|mut a| {
        let mut bytes = Vec::new();
        a.read_to_end(&mut bytes).ok().map(|_| bytes)
    });
    let options = eframe::NativeOptions { android_app: Some(app), ..Default::default() };
    if let Err(e) = run(options, "127.0.0.1:5555".into(), data_dir, launcher_apk) {
        log::error!("UI stopped: {e}");
    }
}

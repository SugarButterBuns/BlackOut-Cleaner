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

use std::sync::Arc;

/// Starts the worker thread and runs the UI until the window closes.
pub fn run(
    mut options: eframe::NativeOptions,
    adb_addr: String,
    data_dir: std::path::PathBuf,
    launcher_apk: Option<Vec<u8>>,
) -> eframe::Result {
    options.renderer = eframe::Renderer::Glow;
    eframe::run_native(
        "BlackOut Cleaner",
        options,
        // Runs once the window and egui's context exist, so the worker can be handed a
        // context to wake the UI with.
        Box::new(move |cc| {
            let ctx = cc.egui_ctx.clone();
            let w = worker::start(worker::Platform {
                adb_addr,
                data_dir,
                launcher_apk: launcher_apk.map(Arc::from),
                wake: Arc::new(move || ctx.request_repaint()),
            });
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
    // Release builds abort on a panic and Android throws stderr away, so without this
    // a crash would leave nothing in logcat to say why.
    std::panic::set_hook(Box::new(|info| log::error!("panic: {info}")));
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

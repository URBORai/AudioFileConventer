#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod engine;
mod file_utils;
mod settings;
mod win_utils;

use app::ConverterApp;
use eframe::egui;
use win_utils::SingletonGuard;

fn load_app_icon() -> Option<egui::IconData> {
    let bytes = include_bytes!("../assets/icon.ico");
    let img = image::load_from_memory(bytes).ok()?.to_rgba8();
    let (width, height) = img.dimensions();
    Some(egui::IconData {
        rgba: img.into_raw(),
        width,
        height,
    })
}

fn main() -> eframe::Result<()> {
    let singleton = match SingletonGuard::acquire() {
        Ok(guard) => guard,
        Err(msg) => {
            rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Error)
                .set_title("錯誤")
                .set_description(&msg)
                .show();
            return Ok(());
        }
    };

    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1000.0, 700.0])
        .with_min_inner_size([950.0, 600.0])
        .with_drag_and_drop(true);

    if let Some(icon) = load_app_icon() {
        viewport = viewport.with_icon(icon);
    }

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "長輩專用影音轉檔神器 (極度防呆版)",
        options,
        Box::new(|cc| Ok(Box::new(ConverterApp::new(cc, singleton)))),
    )
}

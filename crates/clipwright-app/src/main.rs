//! Clipwright: a free, open-source desktop video editor for Linux.

mod app;
mod audio;

use eframe::egui;

fn main() -> eframe::Result {
    // Video files named on the command line are imported and placed on the timeline.
    let files: Vec<std::path::PathBuf> = std::env::args_os().skip(1).map(Into::into).collect();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Clipwright")
            .with_inner_size([1280.0, 820.0])
            .with_min_inner_size([960.0, 600.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Clipwright",
        options,
        Box::new(|cc| {
            app::apply_theme(&cc.egui_ctx);
            let mut app = app::ClipwrightApp::new();
            app.open_on_start(files);
            Ok(Box::new(app))
        }),
    )
}

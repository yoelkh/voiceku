#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(feature = "egui-ui")]
mod ui_egui;
#[cfg(not(feature = "egui-ui"))]
mod ui_native;

fn main() {
    #[cfg(feature = "egui-ui")]
    ui_egui::run();
    #[cfg(not(feature = "egui-ui"))]
    ui_native::run();
}

//! UI egui opsional (cargo feature `egui-ui`). Lebih kaya, tapi memakai konteks
//! OpenGL (~130 MB RAM); UI native adalah default yang hemat.

use eframe::egui;
use std::time::Duration;
use voice_changer::core::{AUTO, Core, NONE};
use voice_changer::audio::DeviceInfo;
use voice_changer::params::{ENGINE_PSOLA, ENGINE_VOCODER, presets};

struct App {
    core: Core,
    in_meter: f32,
    out_meter: f32,
    dsp_max: f32,
}

fn device_combo(ui: &mut egui::Ui, id: &str, label: &str, sel: &mut String, devs: &[DeviceInfo], allow_none: bool) -> bool {
    let before = sel.clone();
    ui.label(label);
    let shown = if sel.is_empty() { AUTO.to_string() } else { sel.clone() };
    egui::ComboBox::from_id_salt(id).width(280.0).selected_text(shown).show_ui(ui, |ui| {
        ui.selectable_value(sel, String::new(), AUTO);
        if allow_none {
            ui.selectable_value(sel, NONE.to_string(), NONE);
        }
        for d in devs {
            ui.selectable_value(sel, d.name.clone(), &d.name);
        }
    });
    ui.end_row();
    *sel != before
}

fn meter(ui: &mut egui::Ui, label: &str, v: f32) {
    ui.horizontal(|ui| {
        ui.label(label);
        let db = 20.0 * v.max(1e-5).log10();
        ui.add(egui::ProgressBar::new(((db + 60.0) / 60.0).clamp(0.0, 1.0)).desired_width(300.0).text(format!("{db:.0} dB")));
    });
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let minimized = ctx.input(|i| i.viewport().minimized.unwrap_or(false));
        let (mut restart, mut refresh) = (false, false);
        let mut preset = None;
        let core = &mut self.core;

        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.heading("Voice Changer");
                    ui.add_space(12.0);
                    let label = if core.cfg.settings.enabled { "● AKTIF" } else { "○ BYPASS" };
                    ui.toggle_value(&mut core.cfg.settings.enabled, label);
                    ui.checkbox(&mut core.cfg.monitor_on, "Monitor");
                });
                ui.separator();
                egui::Grid::new("dev").num_columns(2).show(ui, |ui| {
                    restart |= device_combo(ui, "mic", "Mikrofon", &mut core.cfg.mic, &core.ins, false);
                    restart |= device_combo(ui, "cable", "Virtual mic", &mut core.cfg.cable, &core.outs, true);
                    restart |= device_combo(ui, "mon", "Monitor", &mut core.cfg.monitor, &core.outs, true);
                });
                ui.horizontal(|ui| {
                    restart |= ui.checkbox(&mut core.cfg.low_latency, "Latensi rendah").changed();
                    restart |= ui.checkbox(&mut core.cfg.raw_capture, "Mic RAW").changed();
                    restart |= ui.checkbox(&mut core.cfg.exclusive_monitor, "Monitor eksklusif").changed();
                    refresh = ui.button("⟳ Perangkat").clicked();
                });
                if core.cable_missing() {
                    ui.colored_label(egui::Color32::from_rgb(220, 160, 60), "VB-Audio Cable tidak terdeteksi: suara belum bisa dipakai sebagai mikrofon di aplikasi lain.");
                }
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    for (name, p) in presets() {
                        if ui.button(name).clicked() {
                            preset = Some(p);
                        }
                    }
                });
                ui.separator();
                let s = &mut core.cfg.settings;
                ui.spacing_mut().slider_width = 220.0;
                ui.add(egui::Slider::new(&mut s.pitch, -12.0..=12.0).step_by(0.5).text("Pitch (semitone)"));
                ui.add(egui::Slider::new(&mut s.formant, -12.0..=12.0).step_by(0.5).text("Formant (semitone)"));
                ui.horizontal(|ui| {
                    ui.label("Mesin:");
                    ui.selectable_value(&mut s.engine, ENGINE_PSOLA, "PSOLA (tercepat)");
                    ui.selectable_value(&mut s.engine, ENGINE_VOCODER, "Vocoder (21 ms)");
                });
                ui.add(egui::Slider::new(&mut s.gate_db, -80.0..=-20.0).text("Noise gate (dB)"));
                ui.add(egui::Slider::new(&mut s.in_gain_db, -24.0..=24.0).text("Gain masuk (dB)"));
                ui.add(egui::Slider::new(&mut s.out_gain_db, -24.0..=24.0).text("Gain keluar (dB)"));
                egui::CollapsingHeader::new("Efek").show(ui, |ui| {
                    ui.add(egui::Slider::new(&mut s.monotone_hz, 0.0..=300.0).text("Robot: nada tetap (Hz, 0 = mati)"));
                    ui.add(egui::Slider::new(&mut s.ring_mix, 0.0..=1.0).text("Ring mod"));
                    ui.add(egui::Slider::new(&mut s.ring_hz, 10.0..=1000.0).logarithmic(true).text("Ring mod (Hz)"));
                    ui.add(egui::Slider::new(&mut s.radio_mix, 0.0..=1.0).text("Radio"));
                    ui.add(egui::Slider::new(&mut s.echo_mix, 0.0..=1.0).text("Echo"));
                    ui.add(egui::Slider::new(&mut s.echo_ms, 20.0..=800.0).text("Echo jeda (ms)"));
                    ui.add(egui::Slider::new(&mut s.echo_fb, 0.0..=0.9).text("Echo feedback"));
                });
                ui.separator();
                self.in_meter = (self.in_meter * 0.8).max(core.stats.in_peak.take());
                self.out_meter = (self.out_meter * 0.8).max(core.stats.out_peak.take());
                self.dsp_max = (self.dsp_max * 0.98).max(core.stats.dsp_max_us.take());
                meter(ui, "Masuk ", self.in_meter);
                meter(ui, "Keluar", self.out_meter);
                ui.small(core.stats_text(self.dsp_max));
                ui.add(egui::Slider::new(&mut core.cfg.safety_us, 0..=10000).text("Margin buffer (µs)"));
                let st = core.status();
                if !st.is_empty() {
                    ui.colored_label(egui::Color32::from_rgb(230, 90, 90), st);
                }
            });
        });

        if let Some(p) = preset {
            core.apply_preset(&p);
        }
        core.apply();
        if refresh {
            core.refresh_devices();
            restart = true;
        }
        if restart {
            core.restart();
        }
        if !ctx.input(|i| i.pointer.any_down()) {
            core.save_if_changed();
        }
        // Hemat CPU: meter 20 fps hanya saat jendela terlihat; berhenti saat diminimalkan.
        if !minimized {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
    }
}

pub fn run() {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([470.0, 700.0]).with_min_inner_size([420.0, 320.0]),
        ..Default::default()
    };
    let _ = eframe::run_native("Voice Changer", options, Box::new(|_cc| Ok(Box::new(App { core: Core::new(), in_meter: 0.0, out_meter: 0.0, dsp_max: 0.0 }))));
}

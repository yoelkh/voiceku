//! Logika aplikasi yang dipakai bersama oleh UI native dan UI egui.

use crate::audio::{self, DeviceInfo, Engine, EngineConfig};
use crate::config::Config;
use crate::params::{Params, Settings, Stats, StreamStats};
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;

pub const AUTO: &str = "(otomatis)";
pub const NONE: &str = "(mati)";

pub struct Core {
    pub cfg: Config,
    saved: Config,
    pub params: Arc<Params>,
    pub stats: Arc<Stats>,
    engine: Option<Engine>,
    pub ins: Vec<DeviceInfo>,
    pub outs: Vec<DeviceInfo>,
}

impl Core {
    pub fn new() -> Self {
        let cfg = Config::load();
        let mut c = Self {
            saved: cfg.clone(),
            params: Arc::new(Params::new(&cfg.settings)),
            cfg,
            stats: Arc::new(Stats::new()),
            engine: None,
            ins: vec![],
            outs: vec![],
        };
        c.refresh_devices();
        c.restart();
        c
    }

    pub fn refresh_devices(&mut self) {
        self.ins = audio::list_devices(true).unwrap_or_default();
        self.outs = audio::list_devices(false).unwrap_or_default();
    }

    pub fn cable_missing(&self) -> bool {
        self.cfg.cable.is_empty() && audio::find_cable(&self.outs).is_none()
    }

    fn engine_config(&self) -> EngineConfig {
        let by_name = |devs: &[DeviceInfo], name: &str| devs.iter().find(|d| d.name == name).map(|d| d.id.clone());
        EngineConfig {
            capture_id: by_name(&self.ins, &self.cfg.mic),
            cable_id: match self.cfg.cable.as_str() {
                NONE => None,
                "" => audio::find_cable(&self.outs).map(|d| d.id.clone()),
                n => by_name(&self.outs, n),
            },
            monitor_id: match self.cfg.monitor.as_str() {
                NONE => None,
                "" => audio::default_device(false).map(|d| d.id),
                n => by_name(&self.outs, n),
            },
            low_latency: self.cfg.low_latency,
            raw_capture: self.cfg.raw_capture,
            capture_period_us: self.cfg.capture_period_us,
            exclusive_cable: self.cfg.exclusive_cable,
            exclusive_monitor: self.cfg.exclusive_monitor,
        }
    }

    /// Hentikan lalu mulai ulang mesin audio (dipanggil saat perangkat/mode berubah).
    pub fn restart(&mut self) {
        self.engine = None;
        self.apply();
        self.engine = Some(Engine::start(self.engine_config(), self.params.clone(), self.stats.clone()));
    }

    /// Kirim nilai parameter terkini ke thread audio.
    pub fn apply(&self) {
        self.params.store(&self.cfg.settings);
        self.params.monitor.store(self.cfg.monitor_on, Relaxed);
        self.params.safety_us.store(self.cfg.safety_us, Relaxed);
    }

    pub fn save_if_changed(&mut self) {
        if self.cfg != self.saved {
            self.cfg.save();
            self.saved = self.cfg.clone();
        }
    }

    /// Terapkan preset tanpa mengubah gain, gate, mesin, dan status aktif.
    pub fn apply_preset(&mut self, p: &Settings) {
        let keep = self.cfg.settings;
        self.cfg.settings = Settings { enabled: keep.enabled, engine: keep.engine, in_gain_db: keep.in_gain_db, out_gain_db: keep.out_gain_db, gate_db: keep.gate_db, ..*p };
    }

    pub fn status(&self) -> String {
        self.engine.as_ref().map(|e| e.status.lock().unwrap().clone()).unwrap_or_default()
    }

    fn stream_text(name: &str, s: &StreamStats, cap_ms: f32, algo_ms: f32) -> String {
        let mode = s.mode.load(Relaxed);
        if mode == audio::MODE_OFF {
            return format!("{name}: mati");
        }
        let sr = s.sample_rate.load(Relaxed).max(1) as f32;
        let per = s.period_frames.load(Relaxed) as f32 / sr * 1e3;
        let pad = s.padding.get() / sr * 1e3;
        format!(
            "{name}: {} · periode {per:.1} ms · buffer {pad:.1} ms · xrun {} · total ≈ {:.1} ms",
            audio::mode_name(mode),
            s.xruns.load(Relaxed),
            cap_ms + algo_ms + pad + s.stream_latency_us.load(Relaxed) as f32 / 1e3
        )
    }

    /// Teks statistik (4 baris). `dsp_max_us` dikelola pemanggil.
    pub fn stats_text(&self, dsp_max_us: f32) -> String {
        let cap = &self.stats.capture;
        let sr = cap.sample_rate.load(Relaxed).max(1) as f32;
        let cap_ms = cap.period_frames.load(Relaxed) as f32 / sr * 1e3;
        let algo_ms = self.stats.algo_latency.get() / sr * 1e3;
        format!(
            "Mic: {} · {sr:.0} Hz · periode {cap_ms:.1} ms\nDSP: algoritma {algo_ms:.1} ms · beban {:.2}% · blok terlama {dsp_max_us:.0} µs · f0 {:.0} Hz\n{}\n{}",
            audio::mode_name(cap.mode.load(Relaxed)),
            self.stats.dsp_load.get() * 100.0,
            self.stats.pitch_hz.get(),
            Self::stream_text("Virtual mic", &self.stats.cable, cap_ms, algo_ms),
            Self::stream_text("Monitor", &self.stats.monitor, cap_ms, algo_ms),
        )
    }
}

impl Default for Core {
    fn default() -> Self {
        Self::new()
    }
}

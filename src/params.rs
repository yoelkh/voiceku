//! Parameter bersama GUI <-> thread audio. Semuanya atomik: tidak ada lock di jalur audio.

use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

pub struct AtomicF32(AtomicU32);

impl AtomicF32 {
    pub const fn new(v: f32) -> Self {
        Self(AtomicU32::new(v.to_bits()))
    }
    #[inline]
    pub fn get(&self) -> f32 {
        f32::from_bits(self.0.load(Relaxed))
    }
    #[inline]
    pub fn set(&self, v: f32) {
        self.0.store(v.to_bits(), Relaxed)
    }
    /// Simpan nilai maksimum (dipakai meter puncak).
    #[inline]
    pub fn max(&self, v: f32) {
        if v > self.get() {
            self.set(v)
        }
    }
    #[inline]
    pub fn take(&self) -> f32 {
        f32::from_bits(self.0.swap(0f32.to_bits(), Relaxed))
    }
}

pub const ENGINE_PSOLA: u32 = 0;
pub const ENGINE_VOCODER: u32 = 1;

/// Nilai parameter polos (snapshot). Juga format preset di TOML.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub enabled: bool,
    /// Semitone, -12..+12
    pub pitch: f32,
    /// Semitone, -12..+12
    pub formant: f32,
    /// 0 = PSOLA (latensi terendah), 1 = phase vocoder
    pub engine: u32,
    /// Hz; 0 = mati. Nada tetap (suara robot monoton).
    pub monotone_hz: f32,
    pub in_gain_db: f32,
    pub out_gain_db: f32,
    /// dBFS; <= -80 = mati
    pub gate_db: f32,
    pub ring_mix: f32,
    pub ring_hz: f32,
    pub radio_mix: f32,
    pub echo_mix: f32,
    pub echo_ms: f32,
    pub echo_fb: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: true,
            pitch: 0.0,
            formant: 0.0,
            engine: ENGINE_PSOLA,
            monotone_hz: 0.0,
            in_gain_db: 0.0,
            out_gain_db: 0.0,
            gate_db: -80.0,
            ring_mix: 0.0,
            ring_hz: 60.0,
            radio_mix: 0.0,
            echo_mix: 0.0,
            echo_ms: 180.0,
            echo_fb: 0.35,
        }
    }
}

pub fn presets() -> Vec<(&'static str, Settings)> {
    let d = Settings::default();
    vec![
        ("Normal", d),
        ("Suara Berat", Settings { pitch: -4.0, formant: -2.5, ..d }),
        ("Suara Tinggi", Settings { pitch: 4.0, formant: 2.0, ..d }),
        ("Chipmunk", Settings { pitch: 9.0, formant: 6.0, ..d }),
        ("Raksasa", Settings { pitch: -8.0, formant: -5.0, ..d }),
        ("Robot", Settings { monotone_hz: 110.0, ring_mix: 0.35, ring_hz: 55.0, ..d }),
        ("Radio", Settings { radio_mix: 1.0, ..d }),
        ("Gua", Settings { pitch: -2.0, echo_mix: 0.45, echo_ms: 240.0, echo_fb: 0.5, ..d }),
    ]
}

/// Versi atomik dari `Settings`.
pub struct Params {
    enabled: AtomicBool,
    pitch: AtomicF32,
    formant: AtomicF32,
    engine: AtomicU32,
    monotone_hz: AtomicF32,
    in_gain_db: AtomicF32,
    out_gain_db: AtomicF32,
    gate_db: AtomicF32,
    ring_mix: AtomicF32,
    ring_hz: AtomicF32,
    radio_mix: AtomicF32,
    echo_mix: AtomicF32,
    echo_ms: AtomicF32,
    echo_fb: AtomicF32,
    /// Monitor ke headphone aktif?
    pub monitor: AtomicBool,
    /// Margin keamanan padding output (mikrodetik) di atas minimum terukur.
    pub safety_us: AtomicU32,
}

impl Params {
    pub fn new(s: &Settings) -> Self {
        let p = Self {
            enabled: AtomicBool::new(true),
            pitch: AtomicF32::new(0.0),
            formant: AtomicF32::new(0.0),
            engine: AtomicU32::new(0),
            monotone_hz: AtomicF32::new(0.0),
            in_gain_db: AtomicF32::new(0.0),
            out_gain_db: AtomicF32::new(0.0),
            gate_db: AtomicF32::new(-80.0),
            ring_mix: AtomicF32::new(0.0),
            ring_hz: AtomicF32::new(60.0),
            radio_mix: AtomicF32::new(0.0),
            echo_mix: AtomicF32::new(0.0),
            echo_ms: AtomicF32::new(180.0),
            echo_fb: AtomicF32::new(0.35),
            monitor: AtomicBool::new(true),
            safety_us: AtomicU32::new(2000),
        };
        p.store(s);
        p
    }

    pub fn store(&self, s: &Settings) {
        self.enabled.store(s.enabled, Relaxed);
        self.pitch.set(s.pitch);
        self.formant.set(s.formant);
        self.engine.store(s.engine, Relaxed);
        self.monotone_hz.set(s.monotone_hz);
        self.in_gain_db.set(s.in_gain_db);
        self.out_gain_db.set(s.out_gain_db);
        self.gate_db.set(s.gate_db);
        self.ring_mix.set(s.ring_mix);
        self.ring_hz.set(s.ring_hz);
        self.radio_mix.set(s.radio_mix);
        self.echo_mix.set(s.echo_mix);
        self.echo_ms.set(s.echo_ms);
        self.echo_fb.set(s.echo_fb);
    }

    #[inline]
    pub fn load(&self) -> Settings {
        Settings {
            enabled: self.enabled.load(Relaxed),
            pitch: self.pitch.get(),
            formant: self.formant.get(),
            engine: self.engine.load(Relaxed),
            monotone_hz: self.monotone_hz.get(),
            in_gain_db: self.in_gain_db.get(),
            out_gain_db: self.out_gain_db.get(),
            gate_db: self.gate_db.get(),
            ring_mix: self.ring_mix.get(),
            ring_hz: self.ring_hz.get(),
            radio_mix: self.radio_mix.get(),
            echo_mix: self.echo_mix.get(),
            echo_ms: self.echo_ms.get(),
            echo_fb: self.echo_fb.get(),
        }
    }
}

/// Statistik satu stream WASAPI (diisi thread audio, dibaca GUI).
pub struct StreamStats {
    /// 0 = mati, 1 = low-latency (IAudioClient3), 2 = shared standar, 3 = exclusive
    pub mode: AtomicU32,
    pub sample_rate: AtomicU32,
    pub channels: AtomicU32,
    pub period_frames: AtomicU32,
    pub buffer_frames: AtomicU32,
    /// Latensi stream yang dilaporkan WASAPI (mikrodetik)
    pub stream_latency_us: AtomicU32,
    pub xruns: AtomicU32,
    /// Padding minimum pada jendela 1 detik terakhir (frame)
    pub ring_fill: AtomicF32,
    /// Padding rata-rata di buffer endpoint (frame)
    pub padding: AtomicF32,
}

impl StreamStats {
    pub const fn new() -> Self {
        Self {
            mode: AtomicU32::new(0),
            sample_rate: AtomicU32::new(0),
            channels: AtomicU32::new(0),
            period_frames: AtomicU32::new(0),
            buffer_frames: AtomicU32::new(0),
            stream_latency_us: AtomicU32::new(0),
            xruns: AtomicU32::new(0),
            ring_fill: AtomicF32::new(0.0),
            padding: AtomicF32::new(0.0),
        }
    }
}

impl Default for StreamStats {
    fn default() -> Self {
        Self::new()
    }
}

pub struct Stats {
    pub in_peak: AtomicF32,
    pub out_peak: AtomicF32,
    /// Beban DSP: waktu proses / waktu audio (0..1), rata-rata bergerak
    pub dsp_load: AtomicF32,
    /// Waktu proses blok terburuk (mikrodetik) sejak terakhir dibaca
    pub dsp_max_us: AtomicF32,
    /// Jeda terpanjang antar paket mic (mikrodetik) sejak terakhir dibaca; jauh di atas periode = stall
    pub max_gap_us: AtomicF32,
    /// Latensi algoritmik saat ini (sampel pada sample rate capture)
    pub algo_latency: AtomicF32,
    pub pitch_hz: AtomicF32,
    pub capture: StreamStats,
    pub cable: StreamStats,
    pub monitor: StreamStats,
}

impl Stats {
    pub const fn new() -> Self {
        Self {
            in_peak: AtomicF32::new(0.0),
            out_peak: AtomicF32::new(0.0),
            dsp_load: AtomicF32::new(0.0),
            dsp_max_us: AtomicF32::new(0.0),
            max_gap_us: AtomicF32::new(0.0),
            algo_latency: AtomicF32::new(0.0),
            pitch_hz: AtomicF32::new(0.0),
            capture: StreamStats::new(),
            cable: StreamStats::new(),
            monitor: StreamStats::new(),
        }
    }
}

impl Default for Stats {
    fn default() -> Self {
        Self::new()
    }
}

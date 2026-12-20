//! Rantai DSP. Tidak ada alokasi setelah `Chain::new`.

pub mod fx;
pub mod pitch_detect;
pub mod psola;
pub mod vocoder;

use crate::params::{ENGINE_VOCODER, Settings};
use fx::{Echo, Gate, Limiter, Radio, RingMod, db_to_lin};

/// Antarmuka mesin suara (pitch/formant). Mesin AI nantinya mengimplementasikan ini
/// di balik cargo feature `ai`.
pub trait VoiceEngine {
    fn process(&mut self, buf: &mut [f32], ratio: f32, formant: f32);
    fn latency(&self) -> f32;
    fn reset(&mut self);
}

impl VoiceEngine for psola::Psola {
    fn process(&mut self, buf: &mut [f32], ratio: f32, formant: f32) {
        psola::Psola::process(self, buf, ratio, formant, 0.0)
    }
    fn latency(&self) -> f32 {
        psola::Psola::latency(self)
    }
    fn reset(&mut self) {
        psola::Psola::reset(self)
    }
}

impl VoiceEngine for vocoder::Vocoder {
    fn process(&mut self, buf: &mut [f32], ratio: f32, formant: f32) {
        vocoder::Vocoder::process(self, buf, ratio, formant)
    }
    fn latency(&self) -> f32 {
        vocoder::Vocoder::latency(self)
    }
    fn reset(&mut self) {
        vocoder::Vocoder::reset(self)
    }
}

#[inline]
fn st_to_ratio(st: f32) -> f32 {
    (st * (std::f32::consts::LN_2 / 12.0)).exp()
}

fn ramp_gain(buf: &mut [f32], cur: &mut f32, target: f32) {
    if (*cur - target).abs() < 1e-6 {
        if target != 1.0 {
            for x in buf.iter_mut() {
                *x *= target;
            }
        }
        *cur = target;
        return;
    }
    let step = (target - *cur) / buf.len() as f32;
    let mut g = *cur;
    for x in buf.iter_mut() {
        g += step;
        *x *= g;
    }
    *cur = target;
}

#[derive(PartialEq, Clone, Copy)]
enum Stage {
    Off,
    Psola,
    Vocoder,
}

pub struct Chain {
    sr: f32,
    gate: Gate,
    psola: psola::Psola,
    vocoder: vocoder::Vocoder,
    ring: RingMod,
    radio: Radio,
    radio_on: bool,
    echo: Echo,
    limiter: Limiter,
    in_gain: f32,
    out_gain: f32,
    stage: Stage,
    /// Latensi algoritmik saat ini (sampel)
    pub latency: f32,
    pub pitch_hz: f32,
}

impl Chain {
    pub fn new(sr: f32) -> Self {
        Self {
            sr,
            gate: Gate::new(sr),
            psola: psola::Psola::new(sr),
            vocoder: vocoder::Vocoder::new(sr),
            ring: RingMod::new(sr),
            radio: Radio::new(sr),
            radio_on: false,
            echo: Echo::new(sr),
            limiter: Limiter::new(sr),
            in_gain: 1.0,
            out_gain: 1.0,
            stage: Stage::Off,
            latency: 0.0,
            pitch_hz: 0.0,
        }
    }

    /// Paksa OS meng-commit semua halaman buffer internal (dipanggil sekali sebelum
    /// streaming) dengan melewatkan 1,5 detik senyap ke kedua mesin dan echo.
    pub fn prefault(&mut self) {
        let s = Settings { pitch: 1.0, echo_mix: 0.1, ..Settings::default() };
        let mut z = [0.0f32; 256];
        for engine in [ENGINE_VOCODER, crate::params::ENGINE_PSOLA] {
            for _ in 0..(self.sr as usize * 3 / 2 / 256) {
                z.fill(0.0);
                self.process(&mut z, &Settings { engine, ..s });
            }
        }
        self.stage = Stage::Off;
        self.latency = 0.0;
    }

    pub fn process(&mut self, buf: &mut [f32], s: &Settings) {
        if buf.is_empty() {
            return;
        }
        if !s.enabled {
            self.latency = 0.0;
            self.stage = Stage::Off;
            return;
        }
        ramp_gain(buf, &mut self.in_gain, db_to_lin(s.in_gain_db));
        self.gate.process(buf, s.gate_db);

        let mono = s.monotone_hz > 0.0;
        let want = if mono {
            Stage::Psola
        } else if s.pitch == 0.0 && s.formant == 0.0 {
            Stage::Off
        } else if s.engine == ENGINE_VOCODER {
            Stage::Vocoder
        } else {
            Stage::Psola
        };
        if want != self.stage {
            match want {
                Stage::Psola => self.psola.reset(),
                Stage::Vocoder => self.vocoder.reset(),
                Stage::Off => {}
            }
            self.stage = want;
        }
        let ratio = st_to_ratio(s.pitch.clamp(-12.0, 12.0));
        let formant = st_to_ratio(s.formant.clamp(-12.0, 12.0));
        match self.stage {
            Stage::Psola => {
                let mp = if mono { self.sr / s.monotone_hz.clamp(40.0, 600.0) } else { 0.0 };
                self.psola.process(buf, ratio, formant, mp);
                self.latency = self.psola.latency();
                self.pitch_hz = if self.psola.det.voiced { self.sr / self.psola.det.period } else { 0.0 };
            }
            Stage::Vocoder => {
                self.vocoder.process(buf, ratio, formant);
                self.latency = self.vocoder.latency();
                self.pitch_hz = 0.0;
            }
            Stage::Off => {
                self.latency = 0.0;
                self.pitch_hz = 0.0;
            }
        }

        if s.ring_mix > 0.0 {
            self.ring.process(buf, s.ring_hz, s.ring_mix.min(1.0));
        }
        if s.radio_mix > 0.0 {
            if !self.radio_on {
                self.radio.reset();
                self.radio_on = true;
            }
            self.radio.process(buf, s.radio_mix.min(1.0));
        } else {
            self.radio_on = false;
        }
        self.echo.process(buf, s.echo_ms, s.echo_fb, s.echo_mix.min(1.0));
        ramp_gain(buf, &mut self.out_gain, db_to_lin(s.out_gain_db));
        self.limiter.process(buf);
    }
}

//! Efek tanpa latensi: gate, ring modulator, radio, echo, limiter, biquad.

use std::f32::consts::TAU;

#[inline]
pub fn db_to_lin(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

#[inline]
fn coef(sr: f32, ms: f32) -> f32 {
    (-1.0 / (sr * ms * 0.001)).exp()
}

#[derive(Clone, Copy, Default)]
pub struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
}

impl Biquad {
    pub fn lowpass(sr: f32, fc: f32, q: f32) -> Self {
        let w = TAU * fc / sr;
        let (s, c) = w.sin_cos();
        let al = s / (2.0 * q);
        let a0 = 1.0 + al;
        Self { b0: (1.0 - c) / 2.0 / a0, b1: (1.0 - c) / a0, b2: (1.0 - c) / 2.0 / a0, a1: -2.0 * c / a0, a2: (1.0 - al) / a0, z1: 0.0, z2: 0.0 }
    }
    pub fn highpass(sr: f32, fc: f32, q: f32) -> Self {
        let w = TAU * fc / sr;
        let (s, c) = w.sin_cos();
        let al = s / (2.0 * q);
        let a0 = 1.0 + al;
        Self { b0: (1.0 + c) / 2.0 / a0, b1: -(1.0 + c) / a0, b2: (1.0 + c) / 2.0 / a0, a1: -2.0 * c / a0, a2: (1.0 - al) / a0, z1: 0.0, z2: 0.0 }
    }
    #[inline]
    pub fn tick(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
    pub fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }
}

pub struct Gate {
    env: f32,
    gain: f32,
    open: bool,
    env_rel: f32,
    att: f32,
    rel: f32,
}

impl Gate {
    pub fn new(sr: f32) -> Self {
        Self { env: 0.0, gain: 1.0, open: true, env_rel: coef(sr, 40.0), att: 1.0 - coef(sr, 1.0), rel: 1.0 - coef(sr, 80.0) }
    }
    pub fn process(&mut self, buf: &mut [f32], thr_db: f32) {
        if thr_db <= -79.9 {
            self.gain = 1.0;
            self.open = true;
            return;
        }
        let thr = db_to_lin(thr_db);
        let close = thr * 0.5;
        for x in buf {
            let a = x.abs();
            self.env = a.max(self.env * self.env_rel);
            if self.env > thr {
                self.open = true;
            } else if self.env < close {
                self.open = false;
            }
            let (t, k) = if self.open { (1.0, self.att) } else { (0.0, self.rel) };
            self.gain += (t - self.gain) * k;
            *x *= self.gain;
        }
    }
}

pub struct RingMod {
    sr: f32,
    c: f32,
    s: f32,
}

impl RingMod {
    pub fn new(sr: f32) -> Self {
        Self { sr, c: 1.0, s: 0.0 }
    }
    /// Osilator rotasi (2 perkalian/sampel, tanpa sin() per sampel).
    pub fn process(&mut self, buf: &mut [f32], hz: f32, mix: f32) {
        let (sd, cd) = (TAU * hz / self.sr).sin_cos();
        let (mut c, mut s) = (self.c, self.s);
        let dry = 1.0 - mix;
        for x in buf.iter_mut() {
            *x *= dry + mix * s;
            let nc = c * cd - s * sd;
            s = s * cd + c * sd;
            c = nc;
        }
        // Renormalisasi sekali per blok agar amplitudo tidak melayang.
        let k = 1.5 - 0.5 * (c * c + s * s);
        self.c = c * k;
        self.s = s * k;
    }
}

/// tanh cepat (Padé 3/2, dijepit); cukup akurat untuk distorsi.
#[inline]
fn fast_tanh(x: f32) -> f32 {
    let x = x.clamp(-3.0, 3.0);
    let x2 = x * x;
    x * (27.0 + x2) / (27.0 + 9.0 * x2)
}

pub struct Radio {
    hp: [Biquad; 2],
    lp: [Biquad; 2],
}

impl Radio {
    pub fn new(sr: f32) -> Self {
        Self { hp: [Biquad::highpass(sr, 400.0, 0.707); 2], lp: [Biquad::lowpass(sr, 3200.0, 0.707); 2] }
    }
    pub fn reset(&mut self) {
        self.hp.iter_mut().chain(self.lp.iter_mut()).for_each(|b| b.reset());
    }
    pub fn process(&mut self, buf: &mut [f32], mix: f32) {
        for x in buf {
            let mut y = *x;
            y = self.hp[0].tick(y);
            y = self.hp[1].tick(y);
            y = fast_tanh(y * 6.0) * 0.5;
            y = self.lp[0].tick(y);
            y = self.lp[1].tick(y);
            *x += mix * (y - *x);
        }
    }
}

pub struct Echo {
    sr: f32,
    buf: Vec<f32>,
    pos: usize,
    active: bool,
}

impl Echo {
    pub fn new(sr: f32) -> Self {
        Self { sr, buf: vec![0.0; (sr as usize).next_power_of_two()], pos: 0, active: false }
    }
    pub fn process(&mut self, buf: &mut [f32], ms: f32, fb: f32, mix: f32) {
        if mix <= 0.0 {
            if self.active {
                self.buf.fill(0.0);
                self.active = false;
            }
            return;
        }
        self.active = true;
        let mask = self.buf.len() - 1;
        let d = ((ms * 0.001 * self.sr) as usize).clamp(1, mask);
        let fb = fb.clamp(0.0, 0.9);
        for x in buf {
            let delayed = self.buf[(self.pos + self.buf.len() - d) & mask];
            self.buf[self.pos] = *x + delayed * fb;
            self.pos = (self.pos + 1) & mask;
            *x += delayed * mix;
        }
    }
}

/// Limiter tanpa lookahead: attack seketika, jadi tidak pernah melewati ambang.
pub struct Limiter {
    env: f32,
    rel: f32,
}

impl Limiter {
    pub fn new(sr: f32) -> Self {
        Self { env: 0.0, rel: coef(sr, 60.0) }
    }
    pub fn process(&mut self, buf: &mut [f32]) {
        const THR: f32 = 0.97;
        // Jalur cepat: blok di bawah ambang -> cukup perbarui envelope.
        let peak = buf.iter().fold(0f32, |a, &x| a.max(x.abs()));
        if peak <= THR && self.env <= THR {
            self.env = peak.max(self.env * self.rel);
            return;
        }
        for x in buf {
            let a = x.abs();
            self.env = a.max(self.env * self.rel);
            if self.env > THR {
                *x *= THR / self.env;
            }
        }
    }
}

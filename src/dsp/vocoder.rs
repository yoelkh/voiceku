//! Phase vocoder latensi rendah dengan envelope cepstral (formant terjaga / digeser).
//! Mesin pembanding untuk PSOLA; latensi = N sampel (~21 ms pada 48 kHz).
//! FFT lebih pendek tidak mampu memisahkan harmonik suara rendah, jadi ini batas praktisnya.

use realfft::num_complex::Complex;
use realfft::{ComplexToReal, RealFftPlanner, RealToComplex};
use std::f32::consts::{PI, TAU};
use std::sync::Arc;

const OVERLAP: usize = 8;

pub struct Vocoder {
    n: usize,
    hop: usize,
    r2c: Arc<dyn RealToComplex<f32>>,
    c2r: Arc<dyn ComplexToReal<f32>>,
    window: Vec<f32>,
    inbuf: Vec<f32>,
    outacc: Vec<f32>,
    fill: usize,
    time: Vec<f32>,
    spec: Vec<Complex<f32>>,
    spec2: Vec<Complex<f32>>,
    scratch_f: Vec<Complex<f32>>,
    scratch_i: Vec<Complex<f32>>,
    last_phase: Vec<f32>,
    sum_phase: Vec<f32>,
    mag: Vec<f32>,
    freq: Vec<f32>,
    env: Vec<f32>,
    syn_mag: Vec<f32>,
    syn_freq: Vec<f32>,
    lifter: usize,
}

impl Vocoder {
    pub fn new(sr: f32) -> Self {
        let n = ((sr * 0.0213) as usize).next_power_of_two();
        let hop = n / OVERLAP;
        let mut planner = RealFftPlanner::<f32>::new();
        let r2c = planner.plan_fft_forward(n);
        let c2r = planner.plan_fft_inverse(n);
        let bins = n / 2 + 1;
        let window = (0..n).map(|i| 0.5 - 0.5 * (TAU * i as f32 / n as f32).cos()).collect();
        Self {
            n,
            hop,
            scratch_f: r2c.make_scratch_vec(),
            scratch_i: c2r.make_scratch_vec(),
            r2c,
            c2r,
            window,
            inbuf: vec![0.0; n],
            outacc: vec![0.0; n],
            fill: 0,
            time: vec![0.0; n],
            spec: vec![Complex::default(); bins],
            spec2: vec![Complex::default(); bins],
            last_phase: vec![0.0; bins],
            sum_phase: vec![0.0; bins],
            mag: vec![0.0; bins],
            freq: vec![0.0; bins],
            env: vec![0.0; bins],
            syn_mag: vec![0.0; bins],
            syn_freq: vec![0.0; bins],
            // Quefrency cutoff ~1.25 ms: memisahkan envelope dari harmonik sampai f0 ~800 Hz
            lifter: ((sr * 0.00125) as usize).clamp(8, n / 4),
        }
    }

    pub fn latency(&self) -> f32 {
        self.n as f32
    }

    pub fn reset(&mut self) {
        self.inbuf.fill(0.0);
        self.outacc.fill(0.0);
        self.last_phase.fill(0.0);
        self.sum_phase.fill(0.0);
        self.fill = 0;
    }

    pub fn process(&mut self, buf: &mut [f32], ratio: f32, formant: f32) {
        let (n, hop) = (self.n, self.hop);
        let mut i = 0;
        while i < buf.len() {
            let m = (hop - self.fill).min(buf.len() - i);
            let base = n - hop + self.fill;
            for k in 0..m {
                let x = buf[i + k];
                self.inbuf[base + k] = x;
                buf[i + k] = self.outacc[self.fill + k];
            }
            self.fill += m;
            i += m;
            if self.fill == hop {
                self.fill = 0;
                self.outacc.copy_within(hop.., 0);
                self.outacc[n - hop..].fill(0.0);
                self.frame(ratio, formant);
                self.inbuf.copy_within(hop.., 0);
            }
        }
    }

    fn frame(&mut self, ratio: f32, formant: f32) {
        let (n, hop) = (self.n, self.hop);
        let bins = n / 2 + 1;
        for ((t, &x), &w) in self.time.iter_mut().zip(&self.inbuf).zip(&self.window) {
            *t = x * w;
        }
        let _ = self.r2c.process_with_scratch(&mut self.time, &mut self.spec, &mut self.scratch_f);

        let expect = TAU * hop as f32 / n as f32;
        for k in 0..bins {
            let c = self.spec[k];
            let mag = (c.re * c.re + c.im * c.im).sqrt();
            let ph = c.im.atan2(c.re);
            let mut d = ph - self.last_phase[k] - k as f32 * expect;
            self.last_phase[k] = ph;
            d -= TAU * (d / TAU).round();
            self.mag[k] = mag;
            self.freq[k] = k as f32 + d / expect;
            self.spec2[k] = Complex::new((mag + 1e-9).ln(), 0.0);
        }

        // Envelope spektral lewat cepstrum yang di-lifter.
        let _ = self.c2r.process_with_scratch(&mut self.spec2, &mut self.time, &mut self.scratch_i);
        let q = self.lifter;
        self.time[q + 1..n - q].fill(0.0);
        let _ = self.r2c.process_with_scratch(&mut self.time, &mut self.spec2, &mut self.scratch_f);
        let inv_n = 1.0 / n as f32;
        for k in 0..bins {
            self.env[k] = (self.spec2[k].re * inv_n).exp();
        }

        self.syn_mag.fill(0.0);
        self.syn_freq.fill(0.0);
        for k in 0..bins {
            let j = (k as f32 * ratio + 0.5) as usize;
            if j < bins {
                self.syn_mag[j] += self.mag[k] / self.env[k];
                self.syn_freq[j] = self.freq[k] * ratio;
            }
        }

        let inv_f = 1.0 / formant;
        for j in 0..bins {
            // Envelope yang digeser: env'(j) = env(j / formant)
            let src = j as f32 * inv_f;
            let i0 = src as usize;
            let e = if i0 + 1 < bins {
                let fr = src - i0 as f32;
                self.env[i0] + fr * (self.env[i0 + 1] - self.env[i0])
            } else {
                self.env[bins - 1] * 0.25
            };
            let mag = self.syn_mag[j] * e;
            let mut ph = self.sum_phase[j] + expect * self.syn_freq[j];
            ph -= TAU * ((ph + PI) / TAU).floor();
            self.sum_phase[j] = ph;
            let (s, c) = ph.sin_cos();
            self.spec[j] = Complex::new(mag * c, mag * s);
        }
        self.spec[0].im = 0.0;
        self.spec[bins - 1].im = 0.0;
        let _ = self.c2r.process_with_scratch(&mut self.spec, &mut self.time, &mut self.scratch_i);
        // Σ hann² dengan overlap 8 = 3; FFT balik tidak ternormalisasi (×N).
        let scale = 1.0 / (3.0 * n as f32);
        for ((o, &y), &w) in self.outacc.iter_mut().zip(&self.time).zip(&self.window) {
            *o += y * w * scale;
        }
    }
}

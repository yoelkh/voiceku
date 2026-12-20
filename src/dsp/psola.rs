//! Pitch/formant shifter domain-waktu pitch-sinkron (PSOLA gaya Lent).
//!
//! Grain = 2 periode ber-jendela Hann, dipancarkan ulang dengan jarak P/ratio.
//! Formant terjaga karena bentuk grain tidak berubah; formant digeser dengan
//! membaca grain pada kecepatan `formant`.
//!
//! Latensi: grain boleh membaca sampel yang "baru tiba" selama ia dipancarkan,
//! sehingga jeda input->output hanya 0..1 periode pitch (rata-rata P/2),
//! bukan 2 periode seperti PSOLA naif.

use super::pitch_detect::PitchDetector;

const MAX_GRAINS: usize = 16;

#[derive(Clone, Copy, Default)]
struct Grain {
    base: u64,
    off: f32,
    step: f32,
    remaining: u32,
    c: f32,
    s: f32,
    cd: f32,
    sd: f32,
    gain: f32,
}

pub struct Psola {
    hist: Vec<f32>, // 2*size, dicerminkan
    size: usize,
    mask: usize,
    w: u64,
    pub det: PitchDetector,
    grains: [Grain; MAX_GRAINS],
    n_active: usize,
    mark: f64,
    countdown: f32,
    unvoiced_period: f32,
    min_p: f32,
    max_p: f32,
    /// Jeda input->output grain terakhir (sampel)
    pub last_delay: f32,
}

impl Psola {
    pub fn new(sr: f32) -> Self {
        let size = ((sr * 0.17) as usize).next_power_of_two();
        Self {
            hist: vec![0.0; size * 2],
            size,
            mask: size - 1,
            w: 0,
            det: PitchDetector::new(sr),
            grains: [Grain::default(); MAX_GRAINS],
            n_active: 0,
            mark: 0.0,
            countdown: 0.0,
            unvoiced_period: sr / 200.0,
            min_p: sr / 520.0,
            max_p: sr / 65.0,
            last_delay: 0.0,
        }
    }

    pub fn reset(&mut self) {
        self.hist.fill(0.0);
        self.det.reset();
        self.n_active = 0;
        self.countdown = 0.0;
        self.mark = self.w as f64;
    }

    /// Perkiraan latensi rata-rata (sampel).
    pub fn latency(&self) -> f32 {
        let p = if self.det.voiced { self.det.period } else { self.unvoiced_period };
        0.5 * p
    }

    fn spawn(&mut self, ratio: f32, formant: f32, mono_period: f32) {
        let voiced = self.det.voiced;
        let p = if voiced { self.det.period } else { self.unvoiced_period }.clamp(self.min_p, self.max_p);
        let f = formant;
        let spacing = if mono_period > 0.0 {
            mono_period
        } else if voiced {
            p / ratio
        } else {
            p / f
        }
        .max(8.0);
        // Waktu spawn ideal jatuh `late` sampel sebelum sekarang (akurasi sub-sampel).
        let late = (-self.countdown).clamp(0.0, 1.0);
        self.countdown += spacing;
        if self.n_active == MAX_GRAINS {
            return;
        }
        let lg = (2.0 * p / f).max(16.0);
        let pd = p as f64;
        // Pusat grain paling akhir yang masih kausal (lihat penurunan di komentar modul).
        let limit = self.w as f64 + pd + (2.0 * pd * (1.0 / f as f64 - 1.0)).min(0.0) - 4.0;
        if (limit - self.mark).abs() > 8.0 * pd {
            self.mark = limit;
        }
        while self.mark + pd <= limit {
            self.mark += pd;
        }
        while self.mark > limit {
            self.mark -= pd;
        }
        let start = (self.mark - pd).max(0.0);
        let base = start.floor();
        self.last_delay = (self.w as f64 - start) as f32;
        let delta = std::f32::consts::TAU / lg;
        let r_eff = p / spacing;
        let (s0, c0) = (delta * late).sin_cos();
        self.grains[self.n_active] = Grain {
            base: base as u64,
            off: (start - base) as f32 + late * f,
            step: f,
            remaining: (lg - late).ceil().max(1.0) as u32,
            c: c0,
            s: s0,
            cd: delta.cos(),
            sd: delta.sin(),
            gain: (f / r_eff).sqrt().min(2.0),
        };
        self.n_active += 1;
    }

    /// `ratio`: faktor pitch, `formant`: faktor formant, `mono_period`: >0 = nada tetap (sampel).
    pub fn process(&mut self, buf: &mut [f32], ratio: f32, formant: f32, mono_period: f32) {
        let len = buf.len();
        let mut i = 0;
        let (size, mask) = (self.size, self.mask);
        while i < len {
            if self.countdown <= 0.0 {
                self.spawn(ratio, formant, mono_period);
            }
            let seg = (self.countdown.ceil() as usize).clamp(1, len - i);
            let out = &mut buf[i..i + seg];
            let w0 = self.w as usize;
            for (k, &x) in out.iter().enumerate() {
                let idx = (w0 + k) & mask;
                self.hist[idx] = x;
                self.hist[idx + size] = x;
            }
            self.det.push_slice(out);
            self.w += seg as u64;
            out.fill(0.0);

            let mut gi = 0;
            while gi < self.n_active {
                let g = &mut self.grains[gi];
                let m = seg.min(g.remaining as usize);
                let (mut c, mut s) = (g.c, g.s);
                let (cd, sd, gain) = (g.cd, g.sd, g.gain);
                if g.step == 1.0 && g.off == 0.0 {
                    let st = (g.base as usize) & mask;
                    let src = &self.hist[st..st + m];
                    for (o, &x) in out[..m].iter_mut().zip(src) {
                        *o += (0.5 - 0.5 * c) * gain * x;
                        let nc = c * cd - s * sd;
                        s = s * cd + c * sd;
                        c = nc;
                    }
                    g.base += m as u64;
                } else {
                    let base = g.base as usize + size - 1;
                    let mut off = g.off;
                    let step = g.step;
                    for o in out[..m].iter_mut() {
                        let ip = off as usize;
                        let fr = off - ip as f32;
                        let j = (base + ip) & mask;
                        // SAFETY: j <= mask = size-1, jadi j+3 < 2*size = hist.len()
                        let y: &[f32; 4] = unsafe { &*(self.hist.as_ptr().add(j) as *const [f32; 4]) };
                        // Catmull-Rom
                        let a0 = -0.5 * y[0] + 1.5 * y[1] - 1.5 * y[2] + 0.5 * y[3];
                        let a1 = y[0] - 2.5 * y[1] + 2.0 * y[2] - 0.5 * y[3];
                        let a2 = -0.5 * y[0] + 0.5 * y[2];
                        let x = ((a0 * fr + a1) * fr + a2) * fr + y[1];
                        *o += (0.5 - 0.5 * c) * gain * x;
                        let nc = c * cd - s * sd;
                        s = s * cd + c * sd;
                        c = nc;
                        off += step;
                    }
                    g.off = off;
                }
                g.c = c;
                g.s = s;
                g.remaining -= m as u32;
                if g.remaining == 0 {
                    self.n_active -= 1;
                    self.grains[gi] = self.grains[self.n_active];
                } else {
                    gi += 1;
                }
            }
            self.countdown -= seg as f32;
            i += seg;
        }
    }
}

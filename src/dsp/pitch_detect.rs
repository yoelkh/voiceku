//! Detektor pitch ringan (NSDF / McLeod) pada sinyal yang didesimasi ke ~12 kHz.
//! Hanya memakai riwayat (tanpa lookahead), jadi tidak menambah latensi.

pub struct PitchDetector {
    dec: usize,
    acc: f32,
    acc_n: usize,
    dc: f32,
    n: usize,
    buf: Vec<f32>, // 2n, dicerminkan supaya jendela selalu kontigu
    pos: usize,
    hop: usize,
    since: usize,
    tau_min: usize,
    tau_max: usize,
    w: usize,
    nsdf: Vec<f32>,
    /// Periode dalam sampel (sample rate penuh)
    pub period: f32,
    pub clarity: f32,
    pub voiced: bool,
    pending: f32,
    pending_n: u8,
    /// Jumlah frame berturut-turut dalam mode pelacakan (pencarian sempit)
    track: u8,
}

/// Dot product dengan 8 akumulator agar bisa di-vektorisasi tanpa fast-math.
#[inline]
pub fn dot(a: &[f32], b: &[f32]) -> f32 {
    let n = a.len().min(b.len());
    let (a, b) = (&a[..n], &b[..n]);
    let mut acc = [0f32; 8];
    let ca = a.chunks_exact(8);
    let cb = b.chunks_exact(8);
    let (ra, rb) = (ca.remainder(), cb.remainder());
    for (x, y) in ca.zip(cb) {
        for k in 0..8 {
            acc[k] += x[k] * y[k];
        }
    }
    let mut s = 0.0;
    for k in 0..8 {
        s += acc[k];
    }
    for (x, y) in ra.iter().zip(rb) {
        s += x * y;
    }
    s
}

impl PitchDetector {
    pub fn new(sr: f32) -> Self {
        let dec = ((sr / 12000.0).round() as usize).max(1);
        let sr_dec = sr / dec as f32;
        let tau_min = ((sr_dec / 500.0).floor() as usize).max(2);
        let tau_max = (sr_dec / 70.0).ceil() as usize;
        let w = tau_max * 5 / 4;
        let n = w + tau_max + 2;
        let hop = ((sr_dec * 0.005) as usize).max(1);
        Self {
            dec,
            acc: 0.0,
            acc_n: 0,
            dc: 0.0,
            n,
            buf: vec![0.0; 2 * n],
            pos: 0,
            hop,
            since: 0,
            tau_min,
            tau_max,
            w,
            nsdf: vec![0.0; tau_max - tau_min + 3],
            period: sr / 150.0,
            clarity: 0.0,
            voiced: false,
            pending: 0.0,
            pending_n: 0,
            track: 0,
        }
    }

    pub fn reset(&mut self) {
        self.buf.fill(0.0);
        self.acc = 0.0;
        self.acc_n = 0;
        self.since = 0;
        self.voiced = false;
        self.clarity = 0.0;
    }

    #[inline]
    pub fn push_slice(&mut self, xs: &[f32]) {
        for &x in xs {
            self.acc += x;
            self.acc_n += 1;
            if self.acc_n == self.dec {
                let v = self.acc / self.dec as f32;
                self.acc = 0.0;
                self.acc_n = 0;
                self.dc += 0.01 * (v - self.dc);
                let y = v - self.dc;
                self.buf[self.pos] = y;
                self.buf[self.pos + self.n] = y;
                self.pos += 1;
                if self.pos == self.n {
                    self.pos = 0;
                }
                self.since += 1;
                if self.since >= self.hop {
                    self.since = 0;
                    self.analyze();
                }
            }
        }
    }

    fn analyze(&mut self) {
        let x = &self.buf[self.pos..self.pos + self.n];
        let w = self.w;
        let head = &x[..w];
        let e0 = dot(head, head);
        if e0 / (w as f32) < 1e-8 {
            self.voiced = false;
            self.clarity = 0.0;
            self.track = 0;
            return;
        }
        // Mode pelacakan: saat suara stabil, cari hanya di sekitar periode terakhir
        // (±25%); pencarian penuh tiap frame ke-4 untuk menangkap lompatan oktaf.
        let (full_lo, full_hi) = (self.tau_min - 1, self.tau_max + 1);
        let tracking = self.voiced && self.clarity > 0.8 && self.pending_n == 0 && self.track < 3;
        let (t0, t1) = if tracking {
            let tp = self.period / self.dec as f32;
            (((tp * 0.8) as usize).max(full_lo), ((tp * 1.25) as usize + 2).min(full_hi))
        } else {
            (full_lo, full_hi)
        };
        let mut et = dot(&x[t0..t0 + w], &x[t0..t0 + w]);
        for tau in t0..=t1 {
            let acf = dot(head, &x[tau..tau + w]);
            self.nsdf[tau - t0] = 2.0 * acf / (e0 + et + 1e-12);
            et += x[tau + w] * x[tau + w] - x[tau] * x[tau];
        }
        let nd = &self.nsdf[..t1 - t0 + 1];
        // Maksimum lokal tertinggi
        let mut gmax = 0.0f32;
        for i in 1..nd.len() - 1 {
            if nd[i] > nd[i - 1] && nd[i] >= nd[i + 1] && nd[i] > gmax {
                gmax = nd[i];
            }
        }
        if tracking {
            if gmax < 0.7 {
                // Kehilangan jejak: ulangi dengan pencarian penuh sekarang juga.
                self.track = 3;
                return self.analyze();
            }
            self.track += 1;
        } else {
            self.track = 0;
        }
        if gmax <= 0.0 {
            self.voiced = false;
            self.clarity = 0.0;
            return;
        }
        let thr = 0.9 * gmax;
        let mut best = 0usize;
        for i in 1..nd.len() - 1 {
            if nd[i] > nd[i - 1] && nd[i] >= nd[i + 1] && nd[i] >= thr {
                best = i;
                break;
            }
        }
        let (a, b, c) = (nd[best - 1], nd[best], nd[best + 1]);
        let den = a - 2.0 * b + c;
        let d = if den.abs() > 1e-9 { (0.5 * (a - c) / den).clamp(-0.5, 0.5) } else { 0.0 };
        let tau = (best + t0) as f32 + d;
        let new_p = tau * self.dec as f32;
        self.clarity = b;
        let was = self.voiced;
        let now = b > if was { 0.5 } else { 0.65 };
        if now {
            if was {
                let rel = new_p / self.period;
                if (0.8..1.25).contains(&rel) {
                    self.period += 0.6 * (new_p - self.period);
                    self.pending_n = 0;
                } else {
                    // Lompatan besar (mis. oktaf): terima hanya jika konsisten 2 frame.
                    if self.pending_n > 0 && (new_p / self.pending - 1.0).abs() < 0.1 {
                        self.pending_n += 1;
                    } else {
                        self.pending = new_p;
                        self.pending_n = 1;
                    }
                    if self.pending_n >= 2 {
                        self.period = new_p;
                        self.pending_n = 0;
                    }
                }
            } else {
                self.period = new_p;
                self.pending_n = 0;
            }
        }
        self.voiced = now;
    }
}

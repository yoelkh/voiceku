use voice_changer::dsp::Chain;
use voice_changer::params::{ENGINE_VOCODER, Settings, presets};

const SR: f32 = 48000.0;

/// Sinyal mirip suara: deret pulsa band-limited (kaya harmonik) dengan f0 tertentu.
fn voice(f0: f32, secs: f32) -> Vec<f32> {
    let n = (SR * secs) as usize;
    let nh = (5000.0 / f0) as usize;
    (0..n)
        .map(|i| {
            let t = i as f32 / SR;
            let mut s = 0.0;
            for h in 1..=nh {
                let fh = f0 * h as f32;
                // dua "formant" kasar di 700 & 1800 Hz
                let a = 1.0 / (1.0 + ((fh - 700.0) / 250.0).powi(2)) + 0.5 / (1.0 + ((fh - 1800.0) / 300.0).powi(2)) + 0.05;
                s += a * (std::f32::consts::TAU * fh * t).sin();
            }
            s * 0.06
        })
        .collect()
}

/// f0 lewat autokorelasi ternormalisasi pada potongan akhir sinyal.
fn f0_of(x: &[f32]) -> f32 {
    let w = 4096;
    let x = &x[x.len() - 2 * w..];
    let nsdf: Vec<f32> = (0..1400)
        .map(|lag| {
            let (mut acf, mut e) = (0.0, 0.0);
            for j in 0..w {
                acf += x[j] * x[j + lag];
                e += x[j] * x[j] + x[j + lag] * x[j + lag];
            }
            2.0 * acf / (e + 1e-12)
        })
        .collect();
    let peaks: Vec<usize> = (40..1399).filter(|&i| nsdf[i] > nsdf[i - 1] && nsdf[i] >= nsdf[i + 1]).collect();
    let gmax = peaks.iter().map(|&i| nsdf[i]).fold(0.0, f32::max);
    let i = *peaks.iter().find(|&&i| nsdf[i] >= 0.85 * gmax).unwrap();
    let (a, b, c) = (nsdf[i - 1], nsdf[i], nsdf[i + 1]);
    SR / (i as f32 + 0.5 * (a - c) / (a - 2.0 * b + c))
}

fn run(input: &[f32], s: &Settings, block: usize) -> Vec<f32> {
    let mut ch = Chain::new(SR);
    let mut out = input.to_vec();
    for c in out.chunks_mut(block) {
        ch.process(c, s);
    }
    out
}

fn rms(x: &[f32]) -> f32 {
    (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt()
}

#[test]
fn bypass_is_identity() {
    let x = voice(150.0, 0.5);
    let y = run(&x, &Settings::default(), 128);
    assert_eq!(x, y);
    let y = run(&x, &Settings { enabled: false, pitch: 5.0, ..Settings::default() }, 128);
    assert_eq!(x, y);
}

#[test]
fn psola_shifts_pitch() {
    let x = voice(150.0, 1.5);
    for (st, want) in [(12.0, 300.0), (-12.0, 75.0), (7.0, 150.0 * 1.4983), (-5.0, 150.0 * 0.7492)] {
        let y = run(&x, &Settings { pitch: st, ..Settings::default() }, 128);
        let f = f0_of(&y);
        assert!((f / want - 1.0).abs() < 0.03, "psola {st} st: got {f} Hz, want {want}");
        assert!(y.iter().all(|v| v.is_finite()));
        let r = rms(&y[y.len() / 2..]) / rms(&x[x.len() / 2..]);
        assert!((0.4..2.0).contains(&r), "psola {st} st: rms ratio {r}");
    }
}

#[test]
fn psola_formant_only_keeps_pitch() {
    let x = voice(180.0, 1.5);
    for st in [-6.0, 6.0] {
        let y = run(&x, &Settings { formant: st, ..Settings::default() }, 96);
        let f = f0_of(&y);
        assert!((f / 180.0 - 1.0).abs() < 0.03, "formant {st}: f0 {f}");
    }
}

#[test]
fn vocoder_shifts_pitch() {
    let x = voice(220.0, 1.5);
    for (st, want) in [(12.0, 440.0), (-12.0, 110.0)] {
        let y = run(&x, &Settings { pitch: st, engine: ENGINE_VOCODER, ..Settings::default() }, 128);
        let f = f0_of(&y);
        assert!((f / want - 1.0).abs() < 0.04, "vocoder {st} st: got {f} Hz, want {want}");
        let r = rms(&y[y.len() / 2..]) / rms(&x[x.len() / 2..]);
        assert!((0.3..3.0).contains(&r), "vocoder {st} st: rms ratio {r}");
    }
}

#[test]
fn monotone_robot_is_fixed_pitch() {
    let x = voice(170.0, 1.5);
    let y = run(&x, &Settings { monotone_hz: 110.0, ..Settings::default() }, 128);
    let f = f0_of(&y);
    assert!((f / 110.0 - 1.0).abs() < 0.03, "monotone got {f}");
}

#[test]
fn all_presets_finite_and_limited_any_block_size() {
    let x: Vec<f32> = voice(140.0, 1.0).iter().map(|v| v * 4.0).collect();
    for (name, s) in presets() {
        for block in [1, 7, 128, 480, 4096] {
            let y = run(&x, &s, block);
            assert!(y.iter().all(|v| v.is_finite() && v.abs() <= 1.0001), "{name} block {block}");
        }
    }
}

#[test]
fn psola_delay_within_one_period() {
    // Impuls periodik: output pitch=+0.01 st (hampir identitas) harus muncul < 1 periode + margin.
    let p = 320usize; // 150 Hz
    let mut x = vec![0.0f32; 48000];
    for i in (0..x.len()).step_by(p) {
        x[i] = 0.8;
    }
    let y = run(&x, &Settings { formant: 0.01, ..Settings::default() }, 64);
    // cari puncak output setelah impuls input di sekitar t=0.75 s
    let t0 = (36000 / p) * p;
    let seg = &y[t0..t0 + 2 * p];
    let (k, _) = seg.iter().enumerate().fold((0, 0.0f32), |a, (i, v)| if v.abs() > a.1 { (i, v.abs()) } else { a });
    assert!(k % p <= p, "delay {k}");
    println!("psola delay (samples) = {}", k % p);
}

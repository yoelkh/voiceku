//! Benchmark DSP: waktu memproses 1 detik audio 48 kHz dalam blok 96 sampel (2 ms).
//! Real-time factor = 1 s / waktu; beban CPU = waktu / 1 s.

use criterion::{Criterion, criterion_group, criterion_main};
use std::hint::black_box;
use voice_changer::dsp::Chain;
use voice_changer::params::{ENGINE_VOCODER, Settings, presets};

const SR: f32 = 48000.0;

fn voice(f0: f32, n: usize) -> Vec<f32> {
    let nh = (5000.0 / f0) as usize;
    (0..n)
        .map(|i| {
            let t = i as f32 / SR;
            (1..=nh).map(|h| (std::f32::consts::TAU * f0 * h as f32 * t).sin() / h as f32).sum::<f32>() * 0.1
        })
        .collect()
}

fn bench(c: &mut Criterion) {
    let input = voice(140.0, 48000);
    let d = Settings::default();
    let robot = presets().into_iter().find(|p| p.0 == "Robot").unwrap().1;
    let cases: Vec<(&str, Settings)> = vec![
        ("bypass", d),
        ("psola_pitch+5", Settings { pitch: 5.0, ..d }),
        ("psola_pitch-5_formant-3", Settings { pitch: -5.0, formant: -3.0, ..d }),
        ("psola_pitch+12_formant+6", Settings { pitch: 12.0, formant: 6.0, ..d }),
        ("vocoder_pitch+5", Settings { pitch: 5.0, engine: ENGINE_VOCODER, ..d }),
        ("robot", robot),
        ("semua_efek", Settings { pitch: 4.0, formant: 2.0, gate_db: -50.0, ring_mix: 0.3, radio_mix: 0.5, echo_mix: 0.3, in_gain_db: 3.0, out_gain_db: -3.0, ..d }),
    ];
    let mut g = c.benchmark_group("1s_audio");
    g.sample_size(30);
    for (name, s) in cases {
        let mut chain = Chain::new(SR);
        let mut buf = input.clone();
        g.bench_function(name, |b| {
            b.iter(|| {
                buf.copy_from_slice(&input);
                for blk in buf.chunks_mut(96) {
                    chain.process(blk, black_box(&s));
                }
                black_box(buf[100])
            })
        });
    }
    g.finish();
}

criterion_group!(benches, bench);
criterion_main!(benches);

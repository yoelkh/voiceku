//! Alat ukur tanpa GUI: daftar perangkat, jalankan mesin, cetak statistik latensi/CPU.
//!   vc-probe list
//!   vc-probe render IN.wav OUT.wav [--preset NAMA] [--pitch ST] [--formant ST] [--vocoder]
//!   vc-probe run [--secs N] [--in SUBSTR] [--cable SUBSTR] [--mon SUBSTR] [--no-lowlat] [--no-raw]
//!                [--pitch ST] [--formant ST] [--vocoder] [--safety US] [--preset NAMA]

use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};
use voice_changer::audio::{self, Engine, EngineConfig};
use voice_changer::params::{ENGINE_VOCODER, Params, Settings, Stats, StreamStats, presets};

fn arg(args: &[String], key: &str) -> Option<String> {
    args.iter().position(|a| a == key).and_then(|i| args.get(i + 1).cloned())
}

fn pick(devs: &[audio::DeviceInfo], sub: &str) -> Option<String> {
    let sub = sub.to_lowercase();
    devs.iter().find(|d| d.name.to_lowercase().contains(&sub)).map(|d| d.id.clone())
}

fn mode(m: u32) -> &'static str {
    audio::mode_name(m)
}

fn stream_line(name: &str, s: &StreamStats) -> String {
    let sr = s.sample_rate.load(Relaxed).max(1) as f32;
    let per = s.period_frames.load(Relaxed);
    format!(
        "{name}: {} {} Hz {} ch, periode {} fr ({:.2} ms), buffer {} fr, stream-latency {:.2} ms",
        mode(s.mode.load(Relaxed)),
        sr,
        s.channels.load(Relaxed),
        per,
        per as f32 / sr * 1e3,
        s.buffer_frames.load(Relaxed),
        s.stream_latency_us.load(Relaxed) as f32 / 1e3
    )
}

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(|s| s.as_str()) == Some("render") {
        return render(&args);
    }
    let ins = audio::list_devices(true)?;
    let outs = audio::list_devices(false)?;
    if args.get(1).map(|s| s.as_str()) != Some("run") {
        for (label, devs, cap) in [("INPUT", &ins, true), ("OUTPUT", &outs, false)] {
            println!("== {label} ==");
            for d in devs {
                match audio::probe_periods(&d.id, cap) {
                    Ok(p) => println!(
                        "  {}\n      {} Hz {} ch {}-bit{} | periode default {} / min {} / maks {} / fundamental {} frame ({:.2} ms min)",
                        d.name,
                        p.sr,
                        p.ch,
                        p.bits,
                        if p.float { " float" } else { "" },
                        p.default_frames,
                        p.min_frames,
                        p.max_frames,
                        p.fundamental_frames,
                        p.min_frames as f32 / p.sr as f32 * 1e3
                    ),
                    Err(e) => println!("  {}\n      (gagal probe: {e})", d.name),
                }
            }
        }
        println!("default in : {:?}", audio::default_device(true).map(|d| d.name));
        println!("default out: {:?}", audio::default_device(false).map(|d| d.name));
        println!("VB-Cable   : {:?}", audio::find_cable(&outs).map(|d| &d.name));
        return Ok(());
    }

    let secs: u64 = arg(&args, "--secs").and_then(|s| s.parse().ok()).unwrap_or(10);
    let s = settings_from(&args)?;
    let params = Arc::new(Params::new(&s));
    if let Some(v) = arg(&args, "--safety") {
        params.safety_us.store(v.parse()?, Relaxed);
    }
    let stats = Arc::new(Stats::new());
    let cfg = EngineConfig {
        capture_id: arg(&args, "--in").and_then(|n| pick(&ins, &n)),
        cable_id: match arg(&args, "--cable") {
            Some(n) => pick(&outs, &n),
            None => audio::find_cable(&outs).map(|d| d.id.clone()),
        },
        monitor_id: match arg(&args, "--mon") {
            Some(n) if n == "none" => None,
            Some(n) => pick(&outs, &n),
            None => audio::default_device(false).map(|d| d.id),
        },
        low_latency: !args.iter().any(|a| a == "--no-lowlat"),
        raw_capture: !args.iter().any(|a| a == "--no-raw"),
        capture_period_us: arg(&args, "--period").and_then(|s| s.parse::<u32>().ok()).map(|f| f * 1000 / 48).unwrap_or(0),
        exclusive_cable: !args.iter().any(|a| a == "--no-excl-cable"),
        exclusive_monitor: args.iter().any(|a| a == "--excl-mon"),
    };
    let quiet = args.iter().any(|a| a == "--quiet");
    let hz = cycles_per_sec();
    let c0 = process_cycles();
    let engine = Engine::start(cfg, params.clone(), stats.clone());
    std::thread::sleep(Duration::from_millis(600));
    println!("{}", stream_line("capture", &stats.capture));
    println!("{}", stream_line("cable  ", &stats.cable));
    println!("{}", stream_line("monitor", &stats.monitor));
    let st = engine.status.lock().unwrap().clone();
    if !st.is_empty() {
        println!("status: {st}");
    }
    let t0 = Instant::now();
    let mut max_us_all = 0f32;
    let mut max_gap_all = 0f32;
    while t0.elapsed().as_secs() < secs && engine.running.load(Relaxed) {
        std::thread::sleep(Duration::from_secs(1));
        let mx = stats.dsp_max_us.take();
        max_us_all = max_us_all.max(mx);
        let gap = stats.max_gap_us.take();
        max_gap_all = max_gap_all.max(gap);
        let line = |s: &StreamStats| {
            let sr = s.sample_rate.load(Relaxed).max(1) as f32;
            format!("pad avg {:.2} ms min {:.2} ms xrun {}", s.padding.get() / sr * 1e3, s.ring_fill.get() / sr * 1e3, s.xruns.load(Relaxed))
        };
        if quiet {
            continue;
        }
        println!(
            "t={:>3}s in {:.3} out {:.3} | gap {:.0} us | dsp load {:.3}% max {:.0} us | algo {:.2} ms f0 {:.0} Hz | cable[{}] mon[{}] cap-disc {}",
            t0.elapsed().as_secs(),
            stats.in_peak.take(),
            stats.out_peak.take(),
            gap,
            stats.dsp_load.get() * 100.0,
            mx,
            stats.algo_latency.get() / stats.capture.sample_rate.load(Relaxed).max(1) as f32 * 1e3,
            stats.pitch_hz.get(),
            line(&stats.cable),
            line(&stats.monitor),
            stats.capture.xruns.load(Relaxed),
        );
    }
    let st = engine.status.lock().unwrap().clone();
    if !st.is_empty() {
        println!("status: {st}");
    }
    let el = t0.elapsed().as_secs_f64();
    let cpu = (process_cycles() - c0) as f64 / hz / (el + 0.6) * 100.0;
    let sr = stats.capture.sample_rate.load(Relaxed).max(1) as f32;
    println!(
        "RINGKASAN: cpu proses {cpu:.3}% satu core | gap maks {max_gap_all:.0} us | dsp load {:.3}% | dsp max {max_us_all:.0} us | cable pad {:.2} ms xrun {} | mon pad {:.2} ms xrun {} | cap-disc {}",
        stats.dsp_load.get() * 100.0,
        stats.cable.padding.get() / stats.cable.sample_rate.load(Relaxed).max(1) as f32 * 1e3,
        stats.cable.xruns.load(Relaxed),
        stats.monitor.padding.get() / stats.monitor.sample_rate.load(Relaxed).max(1) as f32 * 1e3,
        stats.monitor.xruns.load(Relaxed),
        stats.capture.xruns.load(Relaxed),
    );
    let _ = sr;
    Ok(())
}

fn process_cycles() -> u64 {
    use windows::Win32::System::Threading::GetCurrentProcess;
    use windows::Win32::System::WindowsProgramming::QueryProcessCycleTime;
    let mut c = 0u64;
    unsafe {
        let _ = QueryProcessCycleTime(GetCurrentProcess(), &mut c);
    }
    c
}

/// Kalibrasi: siklus CPU per detik (busy loop 100 ms pada thread ini).
fn cycles_per_sec() -> f64 {
    use windows::Win32::System::Threading::GetCurrentThread;
    use windows::Win32::System::WindowsProgramming::QueryThreadCycleTime;
    let read = || {
        let mut c = 0u64;
        unsafe {
            let _ = QueryThreadCycleTime(GetCurrentThread(), &mut c);
        }
        c
    };
    let t = Instant::now();
    let a = read();
    let mut x = 0u64;
    while t.elapsed() < Duration::from_millis(100) {
        x = x.wrapping_add(1);
        std::hint::black_box(x);
    }
    (read() - a) as f64 / t.elapsed().as_secs_f64()
}

fn settings_from(args: &[String]) -> anyhow::Result<Settings> {
    let mut s = Settings::default();
    if let Some(name) = arg(args, "--preset") {
        if let Some((_, p)) = presets().into_iter().find(|(n, _)| n.eq_ignore_ascii_case(&name)) {
            s = p;
        }
    }
    if let Some(v) = arg(args, "--pitch") {
        s.pitch = v.parse()?;
    }
    if let Some(v) = arg(args, "--formant") {
        s.formant = v.parse()?;
    }
    if args.iter().any(|a| a == "--vocoder") {
        s.engine = ENGINE_VOCODER;
    }
    Ok(s)
}

/// Proses file WAV secara offline (blok 96 sampel, sama seperti jalur live) untuk menilai kualitas suara.
fn render(args: &[String]) -> anyhow::Result<()> {
    let (inp, outp) = match (args.get(2), args.get(3)) {
        (Some(a), Some(b)) => (a, b),
        _ => anyhow::bail!("pakai: vc-probe render IN.wav OUT.wav [--preset NAMA] [--pitch ST] [--formant ST]"),
    };
    let s = settings_from(args)?;
    let mut rd = hound::WavReader::open(inp)?;
    let spec = rd.spec();
    let ch = spec.channels as usize;
    let all: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => rd.samples::<f32>().collect::<Result<_, _>>()?,
        hound::SampleFormat::Int => {
            let k = 1.0 / (1i64 << (spec.bits_per_sample - 1)) as f32;
            rd.samples::<i32>().map(|v| v.map(|v| v as f32 * k)).collect::<Result<_, _>>()?
        }
    };
    let mut mono: Vec<f32> = all.chunks_exact(ch).map(|f| f.iter().sum::<f32>() / ch as f32).collect();
    let mut chain = voice_changer::dsp::Chain::new(spec.sample_rate as f32);
    let t = Instant::now();
    for blk in mono.chunks_mut(96) {
        chain.process(blk, &s);
    }
    let dt = t.elapsed().as_secs_f64();
    let mut wr = hound::WavWriter::create(outp, hound::WavSpec { channels: 1, sample_rate: spec.sample_rate, bits_per_sample: 16, sample_format: hound::SampleFormat::Int })?;
    for x in &mono {
        wr.write_sample((x.clamp(-1.0, 1.0) * 32767.0) as i16)?;
    }
    wr.finalize()?;
    let secs = mono.len() as f64 / spec.sample_rate as f64;
    println!("{secs:.1} s audio diproses dalam {:.1} ms ({:.0}x real-time) -> {outp}", dt * 1e3, secs / dt);
    Ok(())
}

<p align="center">
  <img src="docs/assets/banner.svg" alt="VoiceKu: a real-time voice changer for Windows built for minimal latency and resource use" width="100%">
</p>

<p align="center">
  <img alt="Platform" src="https://img.shields.io/badge/platform-Windows%2010%20%2F%2011-0078d4?logo=windows11&logoColor=white">
  <img alt="Rust" src="https://img.shields.io/badge/core-Rust-dea584?logo=rust&logoColor=black">
  <img alt="Audio" src="https://img.shields.io/badge/audio-WASAPI%20direct-8b5cf6">
  <img alt="Size" src="https://img.shields.io/badge/exe-1.4%20MB-2ea44f">
  <img alt="License" src="https://img.shields.io/badge/license-MIT-blue">
</p>

<p align="center">
  <b>English</b> · <a href="README.id.md">Bahasa Indonesia</a>
</p>

---

VoiceKu is a **live voice changer for Windows** written in Rust. It was built around two goals: the lowest latency the audio driver allows, and as little CPU and memory as possible. It changes pitch and formant in real time, adds robot, radio and echo effects, and sends the result to a virtual microphone (for Discord, Zoom, games) and to your headphones.

There is no AI model in the default build: everything is classic DSP, so it runs on any PC without a GPU.

## Highlights

- **Pitch and formant, independently.** A low-latency PSOLA engine delays the voice by 0 to 1 pitch period (about 2 to 5 ms). Formants are preserved and can be shifted separately.
- **Zero-latency effects.** Noise gate, ring modulator (robot), band-limited distortion (radio), echo and a limiter add no delay at all.
- **Eight presets.** Normal, Deep, High, Chipmunk, Giant, Robot, Radio, Cave. (The UI is in Indonesian.)
- **Two outputs.** A virtual microphone through VB-Audio Virtual Cable, and an optional headphone monitor.
- **Native Win32 UI.** No GPU context, no web view. The window stops its timer when minimized.
- **Measuring tool included.** `vc-probe` prints driver periods, CPU, buffer levels and dropouts per second, and renders WAV files offline.

## Measured

Measured on one Windows 11 laptop with Realtek audio at 48 kHz. Full log (Indonesian): [docs/BENCHMARKS.id.md](docs/BENCHMARKS.id.md).

| Metric | Result |
|---|---|
| Memory, UI + audio engine | 15 to 18 MB working set, about 3 MB private |
| CPU, whole app | 1.05 % of one core with the window visible, 0.58 % minimized |
| Executable | 1.4 MB |
| Microphone period | 1 ms available, 2 ms by default |
| Pitch / formant delay (PSOLA) | 0 to 1 pitch period, about 2 to 3 ms on average |
| Other effects | 0 samples |
| Output buffer | about 7 ms in shared mode, 2.2 ms in exclusive mode |
| Estimated mic to headphones | about 11 ms by default, about 6 ms with an exclusive monitor |
| DSP cost, all effects on | 1.37 ms per second of audio (about 730x real time) |

The latency figures cover what the app controls. They do not include the converters and the Windows mixer downstream, which need a physical loopback to measure.

## Install

1. Download `voice-changer.exe` from [Releases](../../releases).
2. To use the changed voice in other apps, install **VB-Audio Virtual Cable** yourself. VoiceKu picks "CABLE Input" automatically; in Discord, Zoom or your game choose **"CABLE Output"** as the microphone.
3. Run the app, pick your microphone and headphones, then choose a preset or move the Pitch and Formant sliders.

Use headphones for monitoring. Speakers will feed back into the microphone.

## Settings that affect latency

| Setting | Effect |
|---|---|
| Mic period (1 to 10 ms) | Smaller means lower latency and slightly more CPU (more wake-ups). |
| Low latency | Uses `IAudioClient3` with the driver's minimum period instead of 10 ms. |
| RAW mic | Bypasses Windows' own microphone effects. |
| Exclusive monitor | About 2 ms of output buffer instead of about 7 ms. **Other apps cannot play sound on that device** while it is on. |
| Buffer margin | Reserve against scheduling hiccups. Grows automatically after a dropout, then shrinks slowly. |
| Engine: PSOLA / Vocoder | PSOLA: 0 to 1 pitch period. Vocoder: 21 ms, kept as a comparison and for music. |

## How it works

```
Microphone (WASAPI event-driven, MMCSS "Pro Audio")
  └─ DSP on the same thread
       ├─ written straight into the virtual-mic endpoint buffer
       └─ written straight into the monitor endpoint buffer
UI ── atomics ──> parameters        audio thread ── atomics ──> meters & stats
```

- **One audio thread, no ring buffer.** The only buffering is the padding inside the output endpoint. A drift controller keeps the minimum padding at the chosen margin by inserting or dropping one sample at a time, interpolated over 64 to 256 samples. With no correction pending, the output path is bit-exact.
- **No allocation, lock or I/O on the audio path.** A test with a counting allocator enforces it.
- **Low-latency PSOLA** ([src/dsp/psola.rs](src/dsp/psola.rs)): two-period grains that may read samples arriving while the grain is being played, placed with sub-sample accuracy.
- **Pitch detector** ([src/dsp/pitch_detect.rs](src/dsp/pitch_detect.rs)): NSDF on a 12 kHz copy of the signal, history only (no lookahead), with a narrow tracking search while the voice is stable.
- **AI slot.** The `VoiceEngine` trait in [src/dsp/mod.rs](src/dsp/mod.rs) and an empty `ai` cargo feature are reserved for a future RVC/ONNX engine. The default build carries no AI dependency.

## Build from source

```powershell
cargo build --release                       # voice-changer.exe (UI) and vc-probe.exe
cargo build --release --features egui-ui    # optional egui UI; its OpenGL context costs about 130 MB of RAM
cargo test --release                        # DSP tests + zero-allocation test
cargo bench                                 # DSP benchmarks (criterion)
```

The build targets `x86-64-v3` (AVX2/FMA). If the linker fails with a path error, the project path is too long for MSVC: set `CARGO_TARGET_DIR` to a short folder.

```
vc-probe list                                   # devices and the driver's minimum periods
vc-probe run --secs 30 --pitch 5 --period 96    # run the engine, print CPU / latency / dropouts per second
vc-probe run --period 48 --excl-mon             # 1 ms mic + exclusive monitor
vc-probe render in.wav out.wav --preset Robot   # process a file to judge the sound
```

## Project status

Version 0.1, an early preview. Known limits, stated plainly:

- **Dropouts under system stalls.** On the test laptop, 10-minute runs at the default 2 ms period had between 1 and 7 dropouts. The cause is not the DSP (the longest block took 0.7 ms): the audio thread is occasionally not scheduled for 13 to 40 ms, which is more than the shared-mode output buffer can hold. A longer mic period does not fix stalls that large.
- **The virtual-mic path is untested.** VB-Audio Cable was not installed on the test machine. It uses the same code as the monitor path.
- **Sound quality has only been checked numerically** (pitch, level, no NaN), not by a listening test.
- The optional egui UI has not been rebuilt since the UI logic was refactored.

Reports from other machines are welcome, especially `vc-probe list` output and dropout counts.

## License

[MIT](LICENSE)

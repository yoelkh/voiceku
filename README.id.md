<p align="center">
  <img src="docs/assets/banner.svg" alt="VoiceKu: pengubah suara real-time untuk Windows dengan latensi dan pemakaian resource minimal" width="100%">
</p>

<p align="center">
  <img alt="Platform" src="https://img.shields.io/badge/platform-Windows%2010%20%2F%2011-0078d4?logo=windows11&logoColor=white">
  <img alt="Rust" src="https://img.shields.io/badge/core-Rust-dea584?logo=rust&logoColor=black">
  <img alt="Audio" src="https://img.shields.io/badge/audio-WASAPI%20langsung-8b5cf6">
  <img alt="Ukuran" src="https://img.shields.io/badge/exe-1.4%20MB-2ea44f">
  <img alt="Lisensi" src="https://img.shields.io/badge/license-MIT-blue">
</p>

<p align="center">
  <a href="README.md">English</a> · <b>Bahasa Indonesia</b>
</p>

---

VoiceKu adalah **pengubah suara live untuk Windows** yang ditulis dengan Rust. Aplikasi ini dibangun dengan dua tujuan: latensi serendah yang diizinkan driver audio, serta pemakaian CPU dan memori sekecil mungkin. Ia mengubah pitch dan formant secara real-time, menambah efek robot, radio, dan echo, lalu mengirim hasilnya ke mikrofon virtual (untuk Discord, Zoom, game) dan ke headphone Anda.

Build default tidak memakai model AI: semuanya DSP klasik, jadi berjalan di PC mana pun tanpa GPU.

## Fitur utama

- **Pitch dan formant terpisah.** Mesin PSOLA latensi rendah menunda suara 0 sampai 1 periode pitch (sekitar 2 sampai 5 ms). Formant terjaga dan bisa digeser sendiri.
- **Efek tanpa latensi.** Noise gate, ring modulator (robot), distorsi pita sempit (radio), echo, dan limiter tidak menambah jeda sama sekali.
- **Delapan preset.** Normal, Suara Berat, Suara Tinggi, Chipmunk, Raksasa, Robot, Radio, Gua.
- **Dua output.** Mikrofon virtual lewat VB-Audio Virtual Cable, dan monitor headphone opsional.
- **UI native Win32.** Tanpa konteks GPU, tanpa web view. Timer jendela berhenti saat diminimalkan.
- **Alat ukur disertakan.** `vc-probe` mencetak periode driver, CPU, isi buffer, dan suara putus per detik, serta memproses file WAV secara offline.

## Hasil terukur

Diukur di satu laptop Windows 11 dengan audio Realtek pada 48 kHz. Catatan lengkap: [docs/BENCHMARKS.id.md](docs/BENCHMARKS.id.md).

| Metrik | Hasil |
|---|---|
| Memori, UI + mesin audio | 15 sampai 18 MB working set, sekitar 3 MB privat |
| CPU, seluruh aplikasi | 1,05 % satu core saat jendela terlihat, 0,58 % saat diminimalkan |
| Ukuran exe | 1,4 MB |
| Periode mikrofon | 1 ms tersedia, default 2 ms |
| Jeda pitch / formant (PSOLA) | 0 sampai 1 periode pitch, rata-rata sekitar 2 sampai 3 ms |
| Efek lain | 0 sampel |
| Buffer output | sekitar 7 ms mode shared, 2,2 ms mode eksklusif |
| Perkiraan mic ke headphone | sekitar 11 ms default, sekitar 6 ms dengan monitor eksklusif |
| Biaya DSP, semua efek aktif | 1,37 ms per detik audio (sekitar 730x real-time) |

Angka latensi mencakup bagian yang dikendalikan aplikasi. Konverter dan mixer Windows di hilir tidak termasuk; itu butuh loopback fisik untuk diukur.

## Pasang

1. Unduh `voice-changer.exe` dari [Releases](../../releases).
2. Agar suara bisa dipakai di aplikasi lain, pasang **VB-Audio Virtual Cable** sendiri. VoiceKu otomatis memakai "CABLE Input"; di Discord, Zoom, atau game pilih **"CABLE Output"** sebagai mikrofon.
3. Jalankan aplikasi, pilih mikrofon dan headphone, lalu pilih preset atau geser Pitch dan Formant.

Pakai headphone untuk monitor. Speaker akan menimbulkan feedback.

## Pengaturan yang memengaruhi latensi

| Pengaturan | Efek |
|---|---|
| Periode mic (1 sampai 10 ms) | Lebih kecil berarti latensi lebih rendah dan CPU sedikit naik (lebih banyak wake-up). |
| Latensi rendah | Memakai `IAudioClient3` dengan periode minimum driver, bukan 10 ms. |
| Mic RAW | Melewati efek mikrofon bawaan Windows. |
| Monitor eksklusif | Buffer output sekitar 2 ms, bukan sekitar 7 ms. **Aplikasi lain tidak bisa bersuara di perangkat itu** selama aktif. |
| Margin buffer | Cadangan terhadap gangguan penjadwalan. Naik otomatis setelah suara putus, lalu turun pelan. |
| Mesin: PSOLA / Vocoder | PSOLA: 0 sampai 1 periode pitch. Vocoder: 21 ms, untuk pembanding dan musik. |

## Cara kerja

```
Mikrofon (WASAPI event-driven, MMCSS "Pro Audio")
  └─ DSP di thread yang sama
       ├─ tulis langsung ke buffer endpoint mikrofon virtual
       └─ tulis langsung ke buffer endpoint monitor
UI ── atomics ──> parameter        thread audio ── atomics ──> meter & statistik
```

- **Satu thread audio, tanpa ring buffer.** Satu-satunya penyangga adalah padding di buffer endpoint output. Pengendali drift menjaga padding minimum pada margin yang dipilih dengan menyisip atau membuang satu sampel, diinterpolasi selama 64 sampai 256 sampel. Tanpa koreksi, jalur output bit-exact.
- **Tanpa alokasi, lock, atau I/O di jalur audio.** Dijaga oleh tes dengan allocator penghitung.
- **PSOLA latensi rendah** ([src/dsp/psola.rs](src/dsp/psola.rs)): grain dua periode yang boleh membaca sampel yang tiba saat grain sedang diputar, dengan penempatan akurat sub-sampel.
- **Detektor pitch** ([src/dsp/pitch_detect.rs](src/dsp/pitch_detect.rs)): NSDF pada salinan sinyal 12 kHz, hanya memakai riwayat (tanpa lookahead), dengan pencarian sempit saat suara stabil.
- **Slot AI.** Trait `VoiceEngine` di [src/dsp/mod.rs](src/dsp/mod.rs) dan cargo feature `ai` yang masih kosong disiapkan untuk mesin RVC/ONNX nanti. Build default tidak membawa dependensi AI.

## Build dari source

```powershell
cargo build --release                       # voice-changer.exe (UI) dan vc-probe.exe
cargo build --release --features egui-ui    # UI egui opsional; konteks OpenGL-nya memakan sekitar 130 MB RAM
cargo test --release                        # tes DSP + tes nol-alokasi
cargo bench                                 # benchmark DSP (criterion)
```

Build menargetkan `x86-64-v3` (AVX2/FMA). Bila linker gagal dengan error path, path proyek terlalu panjang untuk MSVC: arahkan `CARGO_TARGET_DIR` ke folder yang pendek.

```
vc-probe list                                   # perangkat dan periode minimum driver
vc-probe run --secs 30 --pitch 5 --period 96    # jalankan mesin, cetak CPU / latensi / suara putus per detik
vc-probe run --period 48 --excl-mon             # mic 1 ms + monitor eksklusif
vc-probe render in.wav out.wav --preset Robot   # proses file untuk menilai suaranya
```

## Status proyek

Versi 0.1, pratinjau awal. Keterbatasan yang diketahui:

- **Suara putus saat sistem tersendat.** Di laptop uji, uji 10 menit pada periode default 2 ms menghasilkan 1 sampai 7 kali suara putus. Penyebabnya bukan DSP (blok terlama 0,7 ms): thread audio sesekali tidak dijadwalkan selama 13 sampai 40 ms, lebih besar daripada kapasitas buffer output mode shared. Periode mic yang lebih panjang tidak menutup stall sebesar itu.
- **Jalur mikrofon virtual belum diuji.** VB-Audio Cable tidak terpasang di mesin uji. Kodenya sama dengan jalur monitor.
- **Kualitas suara baru diperiksa secara numerik** (pitch, level, tanpa NaN), belum dengan uji dengar.
- UI egui opsional belum di-build ulang sejak logika UI dirombak.

Laporan dari mesin lain sangat membantu, terutama keluaran `vc-probe list` dan jumlah suara putus.

## Lisensi

[MIT](LICENSE)

# Hasil pengukuran

Mesin uji: Windows 11 (10.0.26300), mic & headphone Realtek(R) Audio, 48 kHz.
VB-Audio Cable **tidak terpasang** di mesin uji, jadi jalur virtual mic belum diukur; angka output di bawah
adalah jalur monitor (headphone). Kodenya sama untuk kedua output.

Cara ukur: CPU proses memakai cycle counter (`QueryProcessCycleTime`), bukan sampling tick;
DSP memakai criterion; padding output dibaca dari WASAPI tiap paket. Semua bisa diulang dengan `vc-probe`.

## Kemampuan driver (`vc-probe list`)

| Perangkat | Periode minimum |
|---|---|
| Microphone (Realtek) — shared low-latency | 48 frame = **1,0 ms** |
| Headphones / Speakers (Realtek) — shared | 480 frame = 10 ms (batas driver; `IAudioClient3` tidak bisa lebih kecil) |
| Headphones (Realtek) — eksklusif | 144 frame = **3,0 ms** |

## Resource

| | UI egui (awal) | UI native (sekarang) | Mesin audio saja |
|---|---|---|---|
| Working set | 135,7 MB | **17,7 MB** | 11,3 MB |
| Private bytes | 125,6 MB | **2,9 MB** | 2,2 MB |
| Ukuran .exe | 6,4 MB | **1,4 MB** | 1,2 MB |

CPU proses mesin audio (% dari **satu** core, PSOLA pitch +5, monitor shared):

| Periode mic | CPU |
|---|---|
| 1 ms | 1,10 % |
| 2 ms (default) | 0,76–0,94 % |
| 3 ms | 0,84 % |
| 10 ms | 0,57–0,76 % |

Biaya didominasi wake-up thread (±1000/detik pada 1 ms), bukan DSP. Output eksklusif lebih mahal karena
tiap penulisan memanggil driver: 4,1 % pada mic 1 ms, 2,0 % pada mic 3 ms.

## DSP (criterion, waktu memproses 1 detik audio, blok 96 sampel)

| Kasus | Awal | Iterasi 1 | Iterasi 2 | Real-time factor |
|---|---|---|---|---|
| Bypass | 181 µs | 23,0 µs | 16,4 µs | 61 000× |
| PSOLA pitch +5 | 1,47 ms | 0,99 ms | 0,90 ms | 1 110× |
| PSOLA pitch −5, formant −3 | 1,24 ms | 0,78 ms | 0,70 ms | 1 430× |
| PSOLA pitch +12, formant +6 | 1,51 ms | 1,04 ms | 0,93 ms | 1 080× |
| Robot (nada tetap + ring mod) | 1,45 ms | 0,83 ms | 0,73 ms | 1 370× |
| Semua efek sekaligus | 2,96 ms | 2,04 ms | 1,37 ms | 730× |
| Vocoder pitch +5 | 9,65 ms | 9,47 ms | 8,61 ms | 116× |

- Iterasi 1: detektor pitch mode pelacakan, osilator rotasi (tanpa `sin` per sampel), tanh cepat, jalur cepat limiter.
- Iterasi 2: `target-cpu=x86-64-v3` (AVX2/FMA) dan pembacaan grain tanpa bounds-check.
- Iterasi 3 (tingkat proses): satu panggilan COM lebih sedikit per wake-up → CPU proses 1,118 % → 1,10 % (< 5 %, dianggap konvergen).
- Dicoba dan dibuang: mengukur padding tiap N paket di mode eksklusif (tidak mengurangi CPU).

Saat berjalan live, beban DSP terukur 0,3–0,4 % dari waktu nyata (cache dingin dan frekuensi CPU rendah
sehabis tidur), blok terlama biasanya 50–100 µs.

## Latensi

Komponen yang berada di bawah kendali aplikasi:

| Komponen | Nilai |
|---|---|
| Paket mic | 1–2 ms per paket (rata-rata menunggu setengahnya) |
| Efek non-pitch (gate, ring, radio, echo, limiter) | 0 sampel |
| PSOLA pitch/formant | 0..1 periode pitch, rata-rata P/2: ±3,3 ms pada suara 150 Hz, ±2,3 ms pada 220 Hz |
| Vocoder | 21,3 ms |
| Resampler/pengendali drift | 2 sampel (0,04 ms) |
| Buffer output, shared 10 ms | rata-rata 6,6–7,5 ms (lantai teoretis: margin + ½ periode perangkat) |
| Buffer output, eksklusif 3 ms | rata-rata **2,2 ms** |

Perkiraan total mic → headphone (PSOLA aktif, suara 150 Hz):

| Mode | Total |
|---|---|
| Default (mic 2 ms, monitor shared) | ±11 ms |
| Monitor eksklusif, mic 1 ms | ±6 ms |

Angka ini **tidak** mencakup latensi ADC/DAC dan mixer Windows di hilir buffer kita; itu hanya bisa diukur
dengan loopback fisik, yang tidak tersedia di mesin uji. Awalnya ada ring buffer + thread render terpisah
dalam rancangan; itu dihapus (arsitektur satu-thread) sehingga tidak ada penyangga kedua.

## CPU aplikasi lengkap (UI native + mesin audio, default mic 2 ms)

| Keadaan jendela | CPU (satu core) |
|---|---|
| Terlihat (meter 15 fps) | 1,05 % |
| Diminimalkan (timer UI mati) | 0,58 % |

Progress bar bertema Windows diganti meter gambar-sendiri karena animasinya terus menggambar ulang
(1,27 % → 1,05 % saat terlihat).

## Stabilitas (uji 10 menit, mic 2 ms, PSOLA +5, monitor shared)

| Uji | xrun output | Diskontinuitas capture | Jeda antar paket terpanjang |
|---|---|---|---|
| 10 menit ke-1 | 1 | 2 | (belum diukur) |
| 10 menit ke-2 | 3 | 8 | **26 ms** (p99 per detik 5 ms, median 2,2 ms) |
| 60 detik setelah perbaikan | 0 | 0 | 3,3 ms |
| 10 menit ke-3 setelah perbaikan, **mic 1 ms** | 22 | 84 | **38 ms** |
| 10 menit ke-4 setelah perbaikan, mic 2 ms | 7 | 26 | **40 ms** (13 dari 600 detik punya jeda > 5 ms) |

Uji ke-3 dan ke-4 dijalankan saat mesin lebih sibuk (aplikasi lain terbuka, power plan Balanced): stall
13–40 ms muncul tiap ±10–50 detik. Buffer endpoint shared hanya 22 ms dan margin maksimum ±9 ms, jadi stall
di atas itu pasti memutus suara, berapa pun periode mic-nya. Perbaikan batas margin tidak mengurangi xrun;
ia hanya mencegah pengendali mengejar target mustahil.

**Kriteria "10 menit tanpa xrun" tidak tercapai di mesin uji pada periode 2 ms.** Penyebabnya bukan DSP
(blok terlama 0,3 ms): thread audio, yang sudah berprioritas MMCSS "Pro Audio", sesekali tidak dijadwalkan
selama 6–26 ms. Stall sebesar itu berasal dari sistem (driver/DPC) dan hanya bisa ditutup dengan buffer
sebesar stall itu sendiri, yaitu dengan mengorbankan latensi.

Yang dilakukan aplikasi:
- Margin otomatis: begitu terjadi xrun, margin langsung dinaikkan sebesar stall yang teramati lalu turun
  pelan (±1 ms per 8 menit). Pada uji ke-2, stall 13 ms dan 11 ms berikutnya tidak lagi memutus suara.
- Perbaikan setelah uji ke-2: margin dibatasi pada kapasitas buffer endpoint. Sebelumnya margin bisa
  melebihi buffer shared (22 ms) dan pengendali mengejar target mustahil; itu kemungkinan penyebab 1 dari 3 xrun (dugaan, belum dibuktikan).
  Uji 10 menit ke-3 dan ke-4 (di atas) dijalankan dengan perbaikan ini.
- Memori di-*pre-fault* sebelum streaming.

Untuk mesin dengan stall seperti ini, pilih periode mic 5–10 ms dan/atau naikkan "Margin buffer".

## Belum diverifikasi

- Jalur virtual mic (butuh VB-Audio Cable terpasang).
- Kualitas suara dengan telinga: hanya diuji secara numerik (pitch, RMS, tanpa NaN). Coba
  `vc-probe render in.wav out.wav --preset ...` dengan rekaman suara sendiri.
- Tampilan meter gambar-sendiri: tangkapan layar gagal (layar hitam) setelah perubahan itu; kontrolnya
  terverifikasi ada dan terlihat secara terprogram, tapi belum dilihat mata.
- Latensi ujung-ke-ujung akustik (butuh loopback fisik).

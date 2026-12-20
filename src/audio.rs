//! Mesin audio WASAPI satu-thread.
//!
//! Capture (event-driven) -> DSP -> langsung ditulis ke buffer endpoint output
//! (virtual mic + monitor) dari thread yang sama. Tidak ada ring buffer maupun
//! thread render: satu-satunya penyangga adalah padding di buffer endpoint, yang
//! dijaga sekecil mungkin oleh pengendali drift (sisip/buang sampel halus).

use crate::dsp::Chain;
use crate::params::{Params, Stats, StreamStats};
use anyhow::{Context, Result, anyhow, bail};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Instant;
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Threading::{AvSetMmThreadCharacteristicsW, CreateEventW, WaitForSingleObject};
use windows::core::{GUID, HSTRING, w};

const WAVE_FORMAT_PCM_TAG: u16 = 1;
const WAVE_FORMAT_FLOAT_TAG: u16 = 3;
const WAVE_FORMAT_EXT_TAG: u16 = 0xFFFE;
const SUBTYPE_PCM: GUID = GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71);
const SUBTYPE_FLOAT: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);

pub const MODE_OFF: u32 = 0;
pub const MODE_LOWLAT: u32 = 1;
pub const MODE_SHARED: u32 = 2;
pub const MODE_EXCLUSIVE: u32 = 3;

pub fn mode_name(m: u32) -> &'static str {
    match m {
        MODE_LOWLAT => "low-latency",
        MODE_SHARED => "shared",
        MODE_EXCLUSIVE => "eksklusif",
        _ => "mati",
    }
}

#[derive(Clone, Debug)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct EngineConfig {
    /// None = perangkat default
    pub capture_id: Option<String>,
    /// Virtual mic (mis. "CABLE Input"); None = tidak dipakai
    pub cable_id: Option<String>,
    /// Monitor headphone; None = tidak dipakai
    pub monitor_id: Option<String>,
    /// Coba IAudioClient3 dengan periode minimum
    pub low_latency: bool,
    /// Mode RAW: lewati efek sistem (APO) pada mic -> latensi lebih kecil
    pub raw_capture: bool,
    /// Periode capture yang diminta (mikrodetik); 0 = minimum driver
    pub capture_period_us: u32,
    /// Coba mode eksklusif untuk output (fallback otomatis ke shared)
    pub exclusive_cable: bool,
    pub exclusive_monitor: bool,
}

struct ComGuard;
impl ComGuard {
    fn new() -> Self {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        ComGuard
    }
}
impl Drop for ComGuard {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}

fn enumerator() -> Result<IMMDeviceEnumerator> {
    unsafe { Ok(CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?) }
}

fn device_name(dev: &IMMDevice) -> String {
    unsafe {
        dev.OpenPropertyStore(STGM_READ)
            .and_then(|s| s.GetValue(&PKEY_Device_FriendlyName))
            .map(|v| v.to_string())
            .unwrap_or_else(|_| "?".into())
    }
}

pub fn list_devices(capture: bool) -> Result<Vec<DeviceInfo>> {
    let _com = ComGuard::new();
    unsafe {
        let en = enumerator()?;
        let col = en.EnumAudioEndpoints(if capture { eCapture } else { eRender }, DEVICE_STATE_ACTIVE)?;
        let mut out = Vec::new();
        for i in 0..col.GetCount()? {
            let dev = col.Item(i)?;
            let id = dev.GetId()?;
            let ids = id.to_string().unwrap_or_default();
            CoTaskMemFree(Some(id.0 as _));
            out.push(DeviceInfo { id: ids, name: device_name(&dev) });
        }
        Ok(out)
    }
}

pub fn default_device(capture: bool) -> Option<DeviceInfo> {
    let _com = ComGuard::new();
    unsafe {
        let en = enumerator().ok()?;
        let dev = en.GetDefaultAudioEndpoint(if capture { eCapture } else { eRender }, eConsole).ok()?;
        let id = dev.GetId().ok()?;
        let ids = id.to_string().unwrap_or_default();
        CoTaskMemFree(Some(id.0 as _));
        Some(DeviceInfo { id: ids, name: device_name(&dev) })
    }
}

/// Cari perangkat output VB-Audio Cable ("CABLE Input").
pub fn find_cable(devs: &[DeviceInfo]) -> Option<&DeviceInfo> {
    devs.iter().find(|d| d.name.to_lowercase().contains("cable input"))
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum SampleKind {
    F32,
    I16,
    I24,
    I32,
}

struct Stream {
    client: IAudioClient3,
    event: HANDLE,
    sr: u32,
    ch: usize,
    kind: SampleKind,
    period: u32,
    buffer: u32,
    mode: u32,
    latency_us: u32,
}

impl Drop for Stream {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
            if !self.event.is_invalid() {
                let _ = CloseHandle(self.event);
            }
        }
    }
}

/// Info periode untuk `vc-probe list`.
pub struct PeriodInfo {
    pub sr: u32,
    pub ch: u16,
    pub bits: u16,
    pub float: bool,
    pub default_frames: u32,
    pub fundamental_frames: u32,
    pub min_frames: u32,
    pub max_frames: u32,
}

pub fn probe_periods(id: &str, capture: bool) -> Result<PeriodInfo> {
    let _com = ComGuard::new();
    unsafe {
        let en = enumerator()?;
        let dev = en.GetDevice(&HSTRING::from(id))?;
        let _ = capture;
        let client: IAudioClient3 = dev.Activate(CLSCTX_ALL, None)?;
        let fmt = client.GetMixFormat()?;
        let f = *fmt;
        let kind = sample_kind(fmt);
        let (mut d, mut fu, mut mi, mut ma) = (0, 0, 0, 0);
        let r = client.GetSharedModeEnginePeriod(fmt, &mut d, &mut fu, &mut mi, &mut ma);
        CoTaskMemFree(Some(fmt as _));
        r?;
        Ok(PeriodInfo {
            sr: f.nSamplesPerSec,
            ch: f.nChannels,
            bits: f.wBitsPerSample,
            float: kind == Some(SampleKind::F32),
            default_frames: d,
            fundamental_frames: fu,
            min_frames: mi,
            max_frames: ma,
        })
    }
}

unsafe fn sample_kind(fmt: *const WAVEFORMATEX) -> Option<SampleKind> {
    unsafe {
        let f = *fmt;
        let bits = f.wBitsPerSample;
        let tag = f.wFormatTag;
        let (is_float, is_pcm) = if tag == WAVE_FORMAT_EXT_TAG {
            let ext = fmt as *const WAVEFORMATEXTENSIBLE;
            let sub = std::ptr::read_unaligned(std::ptr::addr_of!((*ext).SubFormat));
            (sub == SUBTYPE_FLOAT, sub == SUBTYPE_PCM)
        } else {
            (tag == WAVE_FORMAT_FLOAT_TAG, tag == WAVE_FORMAT_PCM_TAG)
        };
        match (is_float, is_pcm, bits) {
            (true, _, 32) => Some(SampleKind::F32),
            (_, true, 16) => Some(SampleKind::I16),
            (_, true, 24) => Some(SampleKind::I24),
            (_, true, 32) => Some(SampleKind::I32),
            _ => None,
        }
    }
}

/// Buka output dalam mode eksklusif (push, tanpa event). Hardware mengonsumsi buffer
/// dalam potongan periode minimum driver, jadi penyangga bisa jauh lebih kecil dari
/// 10 ms milik mixer shared-mode.
unsafe fn try_exclusive(dev: &IMMDevice, sr_pref: u32) -> Result<Stream> {
    unsafe {
        let probe: IAudioClient3 = dev.Activate(CLSCTX_ALL, None)?;
        let mix = probe.GetMixFormat()?;
        let m = *mix;
        CoTaskMemFree(Some(mix as _));
        let ch = m.nChannels.clamp(1, 2);
        let mut found = None;
        let mut rates = vec![sr_pref, m.nSamplesPerSec, 48000, 44100];
        rates.dedup();
        'outer: for sr in rates {
            for (bits, valid, float) in [(32u16, 32u16, true), (32, 24, false), (24, 24, false), (16, 16, false), (32, 32, false)] {
                let block = ch * bits / 8;
                let fmt = WAVEFORMATEXTENSIBLE {
                    Format: WAVEFORMATEX { wFormatTag: WAVE_FORMAT_EXT_TAG, nChannels: ch, nSamplesPerSec: sr, nAvgBytesPerSec: sr * block as u32, nBlockAlign: block, wBitsPerSample: bits, cbSize: 22 },
                    Samples: WAVEFORMATEXTENSIBLE_0 { wValidBitsPerSample: valid },
                    dwChannelMask: if ch == 2 { 3 } else { 4 },
                    SubFormat: if float { SUBTYPE_FLOAT } else { SUBTYPE_PCM },
                };
                if probe.IsFormatSupported(AUDCLNT_SHAREMODE_EXCLUSIVE, &fmt as *const _ as *const WAVEFORMATEX, None).is_ok() {
                    found = Some(fmt);
                    break 'outer;
                }
            }
        }
        let fmt = found.ok_or_else(|| anyhow!("tidak ada format eksklusif yang didukung"))?;
        let pf = &fmt as *const _ as *const WAVEFORMATEX;
        let sr = fmt.Format.nSamplesPerSec;
        let (mut def, mut min) = (0i64, 0i64);
        probe.GetDevicePeriod(Some(&mut def), Some(&mut min))?;
        drop(probe);
        let mut dur = (min * 2).max(200_000);
        for _ in 0..2 {
            let client: IAudioClient3 = dev.Activate(CLSCTX_ALL, None)?;
            match client.Initialize(AUDCLNT_SHAREMODE_EXCLUSIVE, 0, dur, min, pf, None) {
                Ok(()) => {
                    let buffer = client.GetBufferSize()?;
                    let latency_us = (client.GetStreamLatency().unwrap_or(0) / 10) as u32;
                    return Ok(Stream {
                        client,
                        event: HANDLE::default(),
                        sr,
                        ch: fmt.Format.nChannels as usize,
                        kind: sample_kind(pf).ok_or_else(|| anyhow!("format eksklusif tak dikenal"))?,
                        period: ((min as f64 * sr as f64 / 1e7).round() as u32).max(1),
                        buffer,
                        mode: MODE_EXCLUSIVE,
                        latency_us,
                    });
                }
                Err(e) if e.code() == AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED => {
                    let n = client.GetBufferSize()?;
                    dur = (1e7 * n as f64 / sr as f64 + 0.5) as i64;
                }
                Err(e) => return Err(e.into()),
            }
        }
        bail!("buffer eksklusif tidak bisa disejajarkan")
    }
}

fn open_stream(id: Option<&str>, capture: bool, low_latency: bool, raw: bool, event_driven: bool, want_period_us: u32, exclusive_sr: Option<u32>) -> Result<Stream> {
    unsafe {
        let en = enumerator()?;
        let dev = match id {
            Some(id) => en.GetDevice(&HSTRING::from(id)).context("perangkat tidak ditemukan")?,
            None => en.GetDefaultAudioEndpoint(if capture { eCapture } else { eRender }, eConsole).context("tidak ada perangkat default")?,
        };
        let flags = if event_driven { AUDCLNT_STREAMFLAGS_EVENTCALLBACK } else { 0 };
        if let Some(sr) = exclusive_sr {
            // Gagal eksklusif (dipakai aplikasi lain / dilarang) -> lanjut ke mode shared.
            if let Ok(s) = try_exclusive(&dev, sr) {
                return Ok(s);
            }
        }
        let mut attempt = if low_latency { 0 } else { 2 };
        loop {
            // attempt 0: low-latency + RAW (jika diminta), 1: low-latency, 2: shared standar
            let client: IAudioClient3 = dev.Activate(CLSCTX_ALL, None)?;
            let fmt = client.GetMixFormat()?;
            let f = *fmt;
            let kind = sample_kind(fmt);
            let res: Result<(u32, u32)> = (|| {
                let kind = kind.ok_or_else(|| anyhow!("format mix tidak didukung"))?;
                let _ = kind;
                if attempt == 0 && raw {
                    let props = AudioClientProperties {
                        cbSize: size_of::<AudioClientProperties>() as u32,
                        bIsOffload: false.into(),
                        eCategory: AudioCategory_Other,
                        Options: AUDCLNT_STREAMOPTIONS_RAW,
                    };
                    client.SetClientProperties(&props)?;
                }
                if attempt < 2 {
                    let (mut d, mut fu, mut mi, mut ma) = (0, 0, 0, 0);
                    client.GetSharedModeEnginePeriod(fmt, &mut d, &mut fu, &mut mi, &mut ma)?;
                    let mut per = mi;
                    let want_period = (want_period_us as u64 * f.nSamplesPerSec as u64 / 1_000_000) as u32;
                    if want_period > mi && fu > 0 {
                        // kelipatan periode fundamental terdekat, dalam [min, maks]
                        per = (want_period.div_ceil(fu) * fu).clamp(mi, ma);
                    }
                    client.InitializeSharedAudioStream(flags, per, fmt, None)?;
                    Ok((MODE_LOWLAT, per))
                } else {
                    client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 0, 0, fmt, None)?;
                    let mut def = 0i64;
                    client.GetDevicePeriod(Some(&mut def), None)?;
                    Ok((MODE_SHARED, (def as f64 * f.nSamplesPerSec as f64 / 1e7).round() as u32))
                }
            })();
            CoTaskMemFree(Some(fmt as _));
            match res {
                Ok((mode, period)) => {
                    let event = if event_driven {
                        let ev = CreateEventW(None, false, false, None)?;
                        client.SetEventHandle(ev)?;
                        ev
                    } else {
                        HANDLE::default()
                    };
                    let buffer = client.GetBufferSize()?;
                    let latency_us = (client.GetStreamLatency().unwrap_or(0) / 10) as u32;
                    return Ok(Stream { client, event, sr: f.nSamplesPerSec, ch: f.nChannels as usize, kind: kind.unwrap(), period, buffer, mode, latency_us });
                }
                Err(e) => {
                    if attempt >= 2 {
                        return Err(e);
                    }
                    attempt += if attempt == 0 && !raw { 2 } else { 1 };
                }
            }
        }
    }
}

fn publish(st: &StreamStats, s: &Stream) {
    st.mode.store(s.mode, Relaxed);
    st.sample_rate.store(s.sr, Relaxed);
    st.channels.store(s.ch as u32, Relaxed);
    st.period_frames.store(s.period, Relaxed);
    st.buffer_frames.store(s.buffer, Relaxed);
    st.stream_latency_us.store(s.latency_us, Relaxed);
    st.xruns.store(0, Relaxed);
}

/// Satu output: resampler + pengendali padding.
struct Output {
    s: Stream,
    rc: IAudioRenderClient,
    ratio0: f32,
    hist: [f32; 4],
    frac: f32,
    step: f32,
    seg_left: u32,
    slip: i32,
    primed: bool,
    min_pad: u32,
    win: u32,
    win_len: u32,
    pad_ema: f32,
    tmp: Vec<f32>,
    auto_extra: u32,
    in_period_out: u32,
    decay: u32,
}

impl Output {
    fn new(id: Option<&str>, low_latency: bool, exclusive: bool, sr_in: u32, in_period: u32, max_in: usize) -> Result<Self> {
        let s = open_stream(id, false, low_latency, false, false, 0, exclusive.then_some(sr_in))?;
        let rc: IAudioRenderClient = unsafe { s.client.GetService()? };
        unsafe { s.client.Start()? };
        let ratio0 = sr_in as f32 / s.sr as f32;
        let cap = (max_in as f32 / ratio0 * 1.1) as usize + 64;
        Ok(Self {
            in_period_out: (in_period as f32 / ratio0).ceil() as u32,
            s,
            rc,
            ratio0,
            hist: [0.0; 4],
            frac: 1.0,
            step: ratio0,
            seg_left: 0,
            slip: 0,
            primed: false,
            min_pad: u32::MAX,
            win: 0,
            win_len: sr_in,
            pad_ema: 0.0,
            tmp: vec![1.0; cap],
            auto_extra: 0,
            decay: 0,
        })
    }

    unsafe fn put(&self, data: &[f32]) -> Result<()> {
        unsafe {
            let n = data.len();
            if n == 0 {
                return Ok(());
            }
            let p = self.rc.GetBuffer(n as u32)?;
            let ch = self.s.ch;
            match self.s.kind {
                SampleKind::F32 => {
                    let dst = std::slice::from_raw_parts_mut(p as *mut f32, n * ch);
                    if ch == 2 {
                        for (d, &x) in dst.chunks_exact_mut(2).zip(data) {
                            d[0] = x;
                            d[1] = x;
                        }
                    } else {
                        for (d, &x) in dst.chunks_exact_mut(ch).zip(data) {
                            d.fill(0.0);
                            d[0] = x;
                            if ch > 1 {
                                d[1] = x;
                            }
                        }
                    }
                }
                SampleKind::I16 => {
                    let dst = std::slice::from_raw_parts_mut(p as *mut i16, n * ch);
                    for (d, &x) in dst.chunks_exact_mut(ch).zip(data) {
                        let v = (x.clamp(-1.0, 1.0) * 32767.0) as i16;
                        d.fill(0);
                        d[0] = v;
                        if ch > 1 {
                            d[1] = v;
                        }
                    }
                }
                SampleKind::I24 => {
                    let dst = std::slice::from_raw_parts_mut(p, n * ch * 3);
                    for (d, &x) in dst.chunks_exact_mut(ch * 3).zip(data) {
                        let v = ((x.clamp(-1.0, 1.0) * 8388607.0) as i32).to_le_bytes();
                        d.fill(0);
                        d[..3].copy_from_slice(&v[..3]);
                        if ch > 1 {
                            d[3..6].copy_from_slice(&v[..3]);
                        }
                    }
                }
                SampleKind::I32 => {
                    let dst = std::slice::from_raw_parts_mut(p as *mut i32, n * ch);
                    for (d, &x) in dst.chunks_exact_mut(ch).zip(data) {
                        let v = (x.clamp(-1.0, 1.0) as f64 * 2147483647.0) as i32;
                        d.fill(0);
                        d[0] = v;
                        if ch > 1 {
                            d[1] = v;
                        }
                    }
                }
            }
            self.rc.ReleaseBuffer(n as u32, 0)?;
            Ok(())
        }
    }

    unsafe fn silence(&self, n: u32) -> Result<()> {
        unsafe {
            if n == 0 {
                return Ok(());
            }
            self.rc.GetBuffer(n)?;
            self.rc.ReleaseBuffer(n, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)?;
            Ok(())
        }
    }

    /// Resample `input` ke `self.tmp`; kembalikan jumlah frame output.
    /// Pada rasio 1 tanpa slip, hasilnya bit-exact (hanya tertunda 2 sampel).
    fn resample(&mut self, input: &[f32]) -> usize {
        let cap = self.tmp.len();
        let (mut n, mut i) = (0, 0);
        loop {
            while self.frac >= 1.0 {
                if i >= input.len() {
                    return n;
                }
                self.hist = [self.hist[1], self.hist[2], self.hist[3], input[i]];
                i += 1;
                self.frac -= 1.0;
            }
            if n >= cap {
                return n;
            }
            if self.seg_left == 0 {
                if self.slip != 0 {
                    // Satu segmen = tepat 1 sampel input ditambah/dibuang secara halus.
                    let k: u32 = if self.slip.abs() > 48 { 64 } else { 256 };
                    let dir = self.slip.signum();
                    self.slip -= dir;
                    self.step = self.ratio0 * (1.0 + dir as f32 / k as f32);
                    self.seg_left = k;
                } else {
                    self.step = self.ratio0;
                }
            }
            let y = &self.hist;
            let fr = self.frac;
            self.tmp[n] = if fr == 0.0 {
                y[1]
            } else {
                let a0 = -0.5 * y[0] + 1.5 * y[1] - 1.5 * y[2] + 0.5 * y[3];
                let a1 = y[0] - 2.5 * y[1] + 2.0 * y[2] - 0.5 * y[3];
                let a2 = -0.5 * y[0] + 0.5 * y[2];
                ((a0 * fr + a1) * fr + a2) * fr + y[1]
            };
            n += 1;
            self.frac += self.step;
            if self.seg_left > 0 {
                self.seg_left -= 1;
            }
        }
    }

    fn write(&mut self, input: &[f32], safety_us: u32, gap_us: u32, st: &StreamStats, active: bool) -> Result<()> {
        unsafe {
            if !active {
                self.primed = false;
                return Ok(());
            }
            let period = self.s.period;
            // Margin tidak boleh melebihi yang muat di buffer endpoint (sisakan ruang satu
            // periode perangkat + satu paket mic), kalau tidak pengendali mengejar target mustahil.
            let room = self.s.buffer.saturating_sub(period + 2 * self.in_period_out + period / 8 + 16);
            self.auto_extra = self.auto_extra.min(room);
            let safety = ((safety_us as u64 * self.s.sr as u64 / 1_000_000) as u32 + self.auto_extra).min(room);
            let mut pad = self.s.client.GetCurrentPadding()?;
            if !self.primed {
                let target = (safety + self.in_period_out + period).min(self.s.buffer / 2);
                if pad < target {
                    self.silence(target - pad)?;
                    pad = target;
                }
                self.primed = true;
                self.min_pad = u32::MAX;
                self.win = 0;
                self.slip = 0;
            } else if pad == 0 {
                st.xruns.fetch_add(1, Relaxed);
                // Naikkan margin otomatis sedikit setiap kali kehabisan data.
                // Margin otomatis: minimal +1 ms, atau langsung sebesar stall yang baru teramati
                // (jeda antar paket mic), maks 20 ms. Meluruh sangat pelan saat stabil.
                let stall = (gap_us as u64 * self.s.sr as u64 / 1_000_000) as u32;
                self.auto_extra = (self.auto_extra + self.s.sr / 1000).max(stall.saturating_sub(self.in_period_out)).min(self.s.sr / 50);
                let add = (safety + period).min(self.s.buffer / 2);
                self.silence(add)?;
                pad = add;
                self.min_pad = u32::MAX;
                self.win = 0;
                self.slip = 0;
            }
            self.pad_ema += 0.02 * (pad as f32 - self.pad_ema);
            st.padding.set(self.pad_ema);

            let tol = (period / 8).max(8);
            // Terlalu penuh (mis. setelah macet): buang paket ini.
            if pad > safety + 4 * (self.in_period_out + period) + tol {
                self.min_pad = u32::MAX;
                self.win = 0;
                return Ok(());
            }
            let n_out = self.resample(input);
            let avail = (self.s.buffer - pad.min(self.s.buffer)) as usize;
            let n = n_out.min(avail);
            self.put(&self.tmp[..n])?;

            if self.slip == 0 && self.seg_left == 0 {
                self.min_pad = self.min_pad.min(pad);
                self.win += input.len() as u32;
                if self.win >= self.win_len {
                    let err = self.min_pad as i32 - safety as i32;
                    if err > tol as i32 {
                        // padding berlebih -> konsumsi input lebih cepat (buang sampel halus)
                        self.slip = err - tol as i32 / 2;
                    } else if err < 0 {
                        self.slip = err - tol as i32 / 2;
                    }
                    st.ring_fill.set(self.min_pad as f32);
                    self.min_pad = u32::MAX;
                    self.win = 0;
                    // Stabil: kembalikan margin otomatis sangat pelan (~1 ms per 8 menit).
                    self.decay += 1;
                    if self.decay >= 10 {
                        self.decay = 0;
                        self.auto_extra = self.auto_extra.saturating_sub(1);
                    }
                }
            } else {
                self.min_pad = u32::MAX;
                self.win = 0;
            }
            Ok(())
        }
    }
}

pub struct Engine {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    /// Pesan kesalahan / peringatan terakhir dari thread audio
    pub status: Arc<Mutex<String>>,
    pub running: Arc<AtomicBool>,
}

impl Engine {
    pub fn start(cfg: EngineConfig, params: Arc<Params>, stats: Arc<Stats>) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let status = Arc::new(Mutex::new(String::new()));
        let running = Arc::new(AtomicBool::new(true));
        let (stop2, status2, running2) = (stop.clone(), status.clone(), running.clone());
        let thread = std::thread::Builder::new()
            .name("audio".into())
            .spawn(move || {
                if let Err(e) = audio_thread(&cfg, &params, &stats, &stop2, &status2) {
                    *status2.lock().unwrap() = format!("Audio berhenti: {e:#}");
                }
                for s in [&stats.capture, &stats.cable, &stats.monitor] {
                    s.mode.store(MODE_OFF, Relaxed);
                }
                running2.store(false, Relaxed);
            })
            .expect("spawn audio thread");
        Self { stop, thread: Some(thread), status, running }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Naikkan thread ke kelas MMCSS "Pro Audio". Mengembalikan false bila gagal.
fn set_realtime() -> bool {
    let ok = unsafe {
        let mut idx = 0u32;
        AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut idx).is_ok()
    };
    // Matikan denormal (FTZ | DAZ) agar ekor filter tidak membebani CPU.
    #[cfg(target_arch = "x86_64")]
    #[allow(deprecated)]
    unsafe {
        use std::arch::x86_64::{_mm_getcsr, _mm_setcsr};
        _mm_setcsr(_mm_getcsr() | 0x8040);
    }
    ok
}

fn audio_thread(cfg: &EngineConfig, params: &Params, stats: &Stats, stop: &AtomicBool, status: &Mutex<String>) -> Result<()> {
    let _com = ComGuard::new();
    let cap_s = open_stream(cfg.capture_id.as_deref(), true, cfg.low_latency, cfg.raw_capture, true, cfg.capture_period_us, None).context("membuka mikrofon")?;
    let cap: IAudioCaptureClient = unsafe { cap_s.client.GetService()? };
    publish(&stats.capture, &cap_s);
    let max_in = (cap_s.buffer as usize).max(cap_s.sr as usize / 10) * 2;
    let mut mono = vec![0f32; max_in];
    let mut chain = Chain::new(cap_s.sr as f32);
    // Sentuh semua memori sekarang supaya tidak ada page fault di jalur real-time.
    chain.prefault();
    mono.fill(1.0);
    mono.fill(0.0);

    let mut warn = String::new();
    let mut open_out = |id: &Option<String>, excl: bool, st: &StreamStats, what: &str| -> Option<Output> {
        let id = id.as_deref()?;
        match Output::new(Some(id), cfg.low_latency, excl, cap_s.sr, cap_s.period, max_in) {
            Ok(o) => {
                publish(st, &o.s);
                Some(o)
            }
            Err(e) => {
                warn.push_str(&format!("{what}: {e:#}\n"));
                None
            }
        }
    };
    let mut cable = open_out(&cfg.cable_id, cfg.exclusive_cable, &stats.cable, "Virtual mic");
    let mut monitor = open_out(&cfg.monitor_id, cfg.exclusive_monitor, &stats.monitor, "Monitor");
    if !set_realtime() {
        warn.push_str("Prioritas real-time (MMCSS) tidak tersedia; suara bisa putus saat CPU sibuk.
");
    }
    *status.lock().unwrap() = warn;

    unsafe { cap_s.client.Start()? };
    let sr = cap_s.sr as f32;
    let ch = cap_s.ch;
    let mut load = 0f32;
    let mut last_packet = Instant::now();

    while !stop.load(Relaxed) {
        if unsafe { WaitForSingleObject(cap_s.event, 200) } != WAIT_OBJECT_0 {
            continue;
        }
        loop {
            // GetBuffer langsung (n == 0 berarti kosong): hemat satu panggilan COM per wake-up.
            let mut data = std::ptr::null_mut();
            let mut n = 0u32;
            let mut flags = 0u32;
            unsafe { cap.GetBuffer(&mut data, &mut n, &mut flags, None, None)? };
            if n == 0 {
                break;
            }
            let n = (n as usize).min(mono.len());
            let buf = &mut mono[..n];
            if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                buf.fill(0.0);
            } else {
                unsafe {
                    match cap_s.kind {
                        SampleKind::F32 => {
                            let src = std::slice::from_raw_parts(data as *const f32, n * ch);
                            match ch {
                                1 => buf.copy_from_slice(src),
                                _ => {
                                    for (o, f) in buf.iter_mut().zip(src.chunks_exact(ch)) {
                                        *o = 0.5 * (f[0] + f[1]);
                                    }
                                }
                            }
                        }
                        SampleKind::I16 => {
                            let src = std::slice::from_raw_parts(data as *const i16, n * ch);
                            for (o, f) in buf.iter_mut().zip(src.chunks_exact(ch)) {
                                *o = f[0] as f32 / 32768.0;
                            }
                        }
                        SampleKind::I24 => {
                            let src = std::slice::from_raw_parts(data as *const u8, n * ch * 3);
                            for (o, f) in buf.iter_mut().zip(src.chunks_exact(ch * 3)) {
                                *o = (i32::from_le_bytes([0, f[0], f[1], f[2]]) >> 8) as f32 / 8388608.0;
                            }
                        }
                        SampleKind::I32 => {
                            let src = std::slice::from_raw_parts(data as *const i32, n * ch);
                            for (o, f) in buf.iter_mut().zip(src.chunks_exact(ch)) {
                                *o = f[0] as f32 / 2147483648.0;
                            }
                        }
                    }
                }
            }
            unsafe { cap.ReleaseBuffer(n as u32)? };
            if flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0 {
                stats.capture.xruns.fetch_add(1, Relaxed);
            }

            let peak_in = buf.iter().fold(0f32, |a, &x| a.max(x.abs()));
            stats.in_peak.max(peak_in);

            let t0 = Instant::now();
            let gap_us = t0.duration_since(last_packet).as_micros().min(u32::MAX as u128) as u32;
            last_packet = t0;
            stats.max_gap_us.max(gap_us as f32);
            let s = params.load();
            chain.process(buf, &s);
            let dt = t0.elapsed().as_secs_f32();

            let peak_out = buf.iter().fold(0f32, |a, &x| a.max(x.abs()));
            stats.out_peak.max(peak_out);
            load += 0.05 * (dt / (n as f32 / sr) - load);
            stats.dsp_load.set(load);
            stats.dsp_max_us.max(dt * 1e6);
            stats.algo_latency.set(chain.latency);
            stats.pitch_hz.set(chain.pitch_hz);

            let safety = params.safety_us.load(Relaxed);
            if let Some(o) = cable.as_mut() {
                if let Err(e) = o.write(buf, safety, gap_us, &stats.cable, true) {
                    *status.lock().unwrap() = format!("Virtual mic terputus: {e:#}");
                    stats.cable.mode.store(MODE_OFF, Relaxed);
                    cable = None;
                }
            }
            if let Some(o) = monitor.as_mut() {
                if let Err(e) = o.write(buf, safety, gap_us, &stats.monitor, params.monitor.load(Relaxed)) {
                    *status.lock().unwrap() = format!("Monitor terputus: {e:#}");
                    stats.monitor.mode.store(MODE_OFF, Relaxed);
                    monitor = None;
                }
            }
        }
    }
    if cable.is_none() && monitor.is_none() && cfg.cable_id.is_some() {
        bail!("tidak ada output yang aktif");
    }
    Ok(())
}

//! UI native Win32 (kontrol bawaan Windows): tanpa GPU, RAM beberapa MB,
//! CPU ~0% saat diam. Meter diperbarui 20x/detik hanya saat jendela terlihat.

use voice_changer::audio::DeviceInfo;
use voice_changer::config::Config;
use voice_changer::core::{AUTO, Core, NONE};
use voice_changer::params::{ENGINE_PSOLA, ENGINE_VOCODER, presets};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{COLOR_BTNFACE, CreateFontW, CreateSolidBrush, FillRect, GetSysColorBrush, HBRUSH, HFONT, InvalidateRect};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_SYSTEM_AWARE, GetDpiForSystem, SetProcessDpiAwarenessContext};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

const ID_ENABLED: usize = 100;
const ID_MONITOR: usize = 101;
const ID_LOWLAT: usize = 102;
const ID_RAW: usize = 103;
const ID_REFRESH: usize = 104;
const ID_PSOLA: usize = 105;
const ID_VOC: usize = 106;
const ID_EXCL_MON: usize = 107;
const ID_COMBO: usize = 110; // 110..112
const ID_PRESET: usize = 200;
const ID_PERIOD: usize = 113;
const ID_METER: usize = 120; // 120..121
const TIMER_ID: usize = 1;
/// Pilihan periode mic: (label, mikrodetik). Lebih kecil = latensi lebih rendah, CPU sedikit naik.
const PERIODS: [(&str, u32); 5] = [("1 ms (ultra)", 1000), ("2 ms", 2000), ("3 ms", 3000), ("5 ms", 5000), ("10 ms (hemat)", 10000)];

struct SliderDef {
    label: &'static str,
    min: i32,
    max: i32,
    /// nilai = posisi * scale
    scale: f32,
    decimals: usize,
    get: fn(&Config) -> f32,
    set: fn(&mut Config, f32),
}

const SLIDERS: [SliderDef; 13] = [
    SliderDef { label: "Pitch (semitone)", min: -24, max: 24, scale: 0.5, decimals: 1, get: |c| c.settings.pitch, set: |c, v| c.settings.pitch = v },
    SliderDef { label: "Formant (semitone)", min: -24, max: 24, scale: 0.5, decimals: 1, get: |c| c.settings.formant, set: |c, v| c.settings.formant = v },
    SliderDef { label: "Noise gate (dB)", min: -80, max: -20, scale: 1.0, decimals: 0, get: |c| c.settings.gate_db, set: |c, v| c.settings.gate_db = v },
    SliderDef { label: "Gain masuk (dB)", min: -24, max: 24, scale: 1.0, decimals: 0, get: |c| c.settings.in_gain_db, set: |c, v| c.settings.in_gain_db = v },
    SliderDef { label: "Gain keluar (dB)", min: -24, max: 24, scale: 1.0, decimals: 0, get: |c| c.settings.out_gain_db, set: |c, v| c.settings.out_gain_db = v },
    SliderDef { label: "Margin buffer (ms)", min: 0, max: 100, scale: 0.1, decimals: 1, get: |c| c.safety_us as f32 / 1000.0, set: |c, v| c.safety_us = (v * 1000.0).round() as u32 },
    SliderDef { label: "Robot: nada tetap (Hz)", min: 0, max: 60, scale: 5.0, decimals: 0, get: |c| c.settings.monotone_hz, set: |c, v| c.settings.monotone_hz = v },
    SliderDef { label: "Ring mod", min: 0, max: 100, scale: 0.01, decimals: 2, get: |c| c.settings.ring_mix, set: |c, v| c.settings.ring_mix = v },
    SliderDef { label: "Ring mod (Hz)", min: 1, max: 100, scale: 10.0, decimals: 0, get: |c| c.settings.ring_hz, set: |c, v| c.settings.ring_hz = v },
    SliderDef { label: "Radio", min: 0, max: 100, scale: 0.01, decimals: 2, get: |c| c.settings.radio_mix, set: |c, v| c.settings.radio_mix = v },
    SliderDef { label: "Echo", min: 0, max: 100, scale: 0.01, decimals: 2, get: |c| c.settings.echo_mix, set: |c, v| c.settings.echo_mix = v },
    SliderDef { label: "Echo jeda (ms)", min: 2, max: 80, scale: 10.0, decimals: 0, get: |c| c.settings.echo_ms, set: |c, v| c.settings.echo_ms = v },
    SliderDef { label: "Echo feedback", min: 0, max: 90, scale: 0.01, decimals: 2, get: |c| c.settings.echo_fb, set: |c, v| c.settings.echo_fb = v },
];

struct Ui {
    core: Core,
    hwnd: HWND,
    font: HFONT,
    hinst: HINSTANCE,
    dpi: i32,
    combos: [HWND; 3],
    period: HWND,
    tracks: Vec<HWND>,
    values: Vec<HWND>,
    chk: [HWND; 5], // enabled, monitor, lowlat, raw, excl-mon
    radios: [HWND; 2],
    meters: [HWND; 2],
    brush_on: HBRUSH,
    brush_off: HBRUSH,
    stats: HWND,
    status: HWND,
    in_m: f32,
    out_m: f32,
    dsp_max: f32,
    tick: u32,
    last_pos: [i32; 2],
    last_stats: String,
    last_status: String,
}

unsafe fn send(h: HWND, msg: u32, w: usize, l: isize) -> isize {
    unsafe { SendMessageW(h, msg, Some(WPARAM(w)), Some(LPARAM(l))).0 }
}

impl Ui {
    fn s(&self, v: i32) -> i32 {
        v * self.dpi / 96
    }

    unsafe fn child(&self, class: PCWSTR, text: &str, style: u32, x: i32, y: i32, w: i32, h: i32, id: usize) -> HWND {
        unsafe {
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class,
                &HSTRING::from(text),
                WS_CHILD | WS_VISIBLE | WINDOW_STYLE(style),
                self.s(x),
                self.s(y),
                self.s(w),
                self.s(h),
                Some(self.hwnd),
                Some(HMENU(id as *mut _)),
                Some(self.hinst),
                None,
            )
            .unwrap_or_default();
            send(hwnd, WM_SETFONT, self.font.0 as usize, 1);
            hwnd
        }
    }

    unsafe fn build(&mut self) {
        unsafe {
            const BTN: PCWSTR = w!("BUTTON");
            const STATIC: PCWSTR = w!("STATIC");
            let chk = (BS_AUTOCHECKBOX as u32) | WS_TABSTOP.0;
            let (lx, rx) = (12, 404); // kolom kiri & kanan
            let mut y = 10;
            self.chk[0] = self.child(BTN, "Ubah suara aktif", chk, lx, y, 150, 22, ID_ENABLED);
            self.chk[1] = self.child(BTN, "Monitor ke headphone", chk, lx + 160, y, 170, 22, ID_MONITOR);
            y += 30;
            for (i, label) in ["Mikrofon", "Virtual mic", "Monitor"].iter().enumerate() {
                self.child(STATIC, label, 0, lx, y + 3, 76, 20, 0);
                self.combos[i] = self.child(w!("COMBOBOX"), "", (CBS_DROPDOWNLIST as u32) | WS_VSCROLL.0 | WS_TABSTOP.0, lx + 80, y, 296, 300, ID_COMBO + i);
                y += 28;
            }
            self.child(STATIC, "Periode mic", 0, lx, y + 3, 76, 20, 0);
            self.period = self.child(w!("COMBOBOX"), "", (CBS_DROPDOWNLIST as u32) | WS_TABSTOP.0, lx + 80, y, 130, 200, ID_PERIOD);
            for (label, _) in PERIODS {
                let hs = HSTRING::from(label);
                send(self.period, CB_ADDSTRING, 0, hs.as_ptr() as isize);
            }
            y += 28;
            self.chk[2] = self.child(BTN, "Latensi rendah", chk, lx, y, 110, 22, ID_LOWLAT);
            self.chk[3] = self.child(BTN, "Mic RAW", chk, lx + 114, y, 76, 22, ID_RAW);
            self.chk[4] = self.child(BTN, "Monitor eksklusif", chk, lx + 192, y, 122, 22, ID_EXCL_MON);
            self.child(BTN, "Segarkan", WS_TABSTOP.0, lx + 316, y - 1, 60, 24, ID_REFRESH);
            y += 32;
            for (i, (name, _)) in presets().iter().enumerate() {
                let (col, row) = ((i % 4) as i32, (i / 4) as i32);
                self.child(BTN, name, WS_TABSTOP.0, lx + col * 95, y + row * 28, 91, 25, ID_PRESET + i);
            }
            y += 62;
            self.child(STATIC, "Mesin:", 0, lx, y + 2, 50, 20, 0);
            let radio = (BS_AUTORADIOBUTTON as u32) | WS_TABSTOP.0;
            self.radios[0] = self.child(BTN, "PSOLA (tercepat)", radio | WS_GROUP.0, lx + 54, y, 130, 22, ID_PSOLA);
            self.radios[1] = self.child(BTN, "Vocoder (21 ms)", radio, lx + 190, y, 130, 22, ID_VOC);
            y += 30;
            let left_top = y;

            let slider = |ui: &mut Ui, i: usize, x: i32, y: i32| {
                let d = &SLIDERS[i];
                ui.child(STATIC, d.label, 0, x, y + 3, 132, 20, 0);
                let t = ui.child(w!("msctls_trackbar32"), "", (TBS_HORZ | TBS_NOTICKS) as u32 | WS_TABSTOP.0, x + 132, y, 196, 24, 0);
                send(t, TBM_SETRANGEMIN, 0, d.min as isize);
                send(t, TBM_SETRANGEMAX, 1, d.max as isize);
                send(t, TBM_SETPAGESIZE, 0, ((d.max - d.min) / 10).max(1) as isize);
                let v = ui.child(STATIC, "", 0, x + 332, y + 3, 44, 20, 0);
                ui.tracks.push(t);
                ui.values.push(v);
            };
            for i in 0..6 {
                slider(self, i, lx, left_top + i as i32 * 27);
            }
            for i in 6..13 {
                slider(self, i, rx, 10 + (i - 6) as i32 * 27);
            }
            let mut ry = 10 + 7 * 27 + 8;
            for (i, label) in ["Masuk", "Keluar"].iter().enumerate() {
                self.child(STATIC, label, 0, rx, ry + 1, 46, 18, 0);
                // Meter digambar sendiri (dua FillRect): progress bar bertema punya animasi kilau
                // yang terus-menerus menggambar ulang dan membuang CPU.
                self.meters[i] = self.child(STATIC, "", 0x0D /* SS_OWNERDRAW */, rx + 50, ry, 326, 16, ID_METER + i);
                ry += 22;
            }
            ry += 4;
            self.stats = self.child(STATIC, "", 0, rx, ry, 380, 96, 0);
            ry += 98;
            self.status = self.child(STATIC, "", 0, rx, ry, 380, 50, 0);
        }
    }

    unsafe fn fill_combo(h: HWND, devs: &[DeviceInfo], allow_none: bool, sel: &str) {
        unsafe {
            send(h, CB_RESETCONTENT, 0, 0);
            let add = |s: &str| {
                let hs = HSTRING::from(s);
                send(h, CB_ADDSTRING, 0, hs.as_ptr() as isize);
            };
            add(AUTO);
            if allow_none {
                add(NONE);
            }
            for d in devs {
                add(&d.name);
            }
            let base = if allow_none { 2 } else { 1 };
            let idx = match sel {
                "" => 0,
                NONE if allow_none => 1,
                n => devs.iter().position(|d| d.name == n).map(|i| i + base).unwrap_or(0),
            };
            send(h, CB_SETCURSEL, idx, 0);
        }
    }

    /// Samakan semua kontrol dengan `cfg`.
    unsafe fn sync(&mut self) {
        unsafe {
            let c = &self.core.cfg;
            Self::fill_combo(self.combos[0], &self.core.ins, false, &c.mic);
            Self::fill_combo(self.combos[1], &self.core.outs, true, &c.cable);
            Self::fill_combo(self.combos[2], &self.core.outs, true, &c.monitor);
            let pi = PERIODS.iter().position(|p| p.1 >= c.capture_period_us).unwrap_or(0);
            send(self.period, CB_SETCURSEL, pi, 0);
            for (h, on) in self.chk.iter().zip([c.settings.enabled, c.monitor_on, c.low_latency, c.raw_capture, c.exclusive_monitor]) {
                send(*h, BM_SETCHECK, on as usize, 0);
            }
            send(self.radios[0], BM_SETCHECK, (c.settings.engine == ENGINE_PSOLA) as usize, 0);
            send(self.radios[1], BM_SETCHECK, (c.settings.engine == ENGINE_VOCODER) as usize, 0);
            for i in 0..SLIDERS.len() {
                let d = &SLIDERS[i];
                let pos = ((d.get)(c) / d.scale).round() as i32;
                send(self.tracks[i], TBM_SETPOS, 1, pos.clamp(d.min, d.max) as isize);
                self.show_value(i);
            }
        }
    }

    unsafe fn show_value(&self, i: usize) {
        unsafe {
            let d = &SLIDERS[i];
            let v = (d.get)(&self.core.cfg);
            let _ = SetWindowTextW(self.values[i], &HSTRING::from(format!("{v:.*}", d.decimals)));
        }
    }

    unsafe fn combo_choice(h: HWND, devs: &[DeviceInfo], allow_none: bool) -> String {
        unsafe {
            let idx = send(h, CB_GETCURSEL, 0, 0).max(0) as usize;
            let base = if allow_none { 2 } else { 1 };
            match idx {
                0 => String::new(),
                1 if allow_none => NONE.to_string(),
                i => devs.get(i - base).map(|d| d.name.clone()).unwrap_or_default(),
            }
        }
    }

    unsafe fn on_command(&mut self, id: usize, code: u32) {
        unsafe {
            let checked = |h: HWND| send(h, BM_GETCHECK, 0, 0) == 1;
            let mut restart = false;
            match id {
                ID_ENABLED => self.core.cfg.settings.enabled = checked(self.chk[0]),
                ID_MONITOR => self.core.cfg.monitor_on = checked(self.chk[1]),
                ID_LOWLAT => {
                    self.core.cfg.low_latency = checked(self.chk[2]);
                    restart = true;
                }
                ID_RAW => {
                    self.core.cfg.raw_capture = checked(self.chk[3]);
                    restart = true;
                }
                ID_EXCL_MON => {
                    self.core.cfg.exclusive_monitor = checked(self.chk[4]);
                    restart = true;
                }
                ID_REFRESH => {
                    self.core.refresh_devices();
                    self.sync();
                    restart = true;
                }
                ID_PERIOD => {
                    if code != CBN_SELCHANGE {
                        return;
                    }
                    let i = send(self.period, CB_GETCURSEL, 0, 0).clamp(0, PERIODS.len() as isize - 1) as usize;
                    self.core.cfg.capture_period_us = PERIODS[i].1;
                    restart = true;
                }
                ID_PSOLA => self.core.cfg.settings.engine = ENGINE_PSOLA,
                ID_VOC => self.core.cfg.settings.engine = ENGINE_VOCODER,
                _ if (ID_COMBO..ID_COMBO + 3).contains(&id) => {
                    if code != CBN_SELCHANGE {
                        return;
                    }
                    let i = id - ID_COMBO;
                    let devs = if i == 0 { &self.core.ins } else { &self.core.outs };
                    let v = Self::combo_choice(self.combos[i], devs, i != 0);
                    match i {
                        0 => self.core.cfg.mic = v,
                        1 => self.core.cfg.cable = v,
                        _ => self.core.cfg.monitor = v,
                    }
                    restart = true;
                }
                _ if (ID_PRESET..ID_PRESET + 32).contains(&id) => {
                    if let Some((_, p)) = presets().get(id - ID_PRESET) {
                        self.core.apply_preset(p);
                        self.sync();
                    }
                }
                _ => return,
            }
            self.core.apply();
            if restart {
                self.core.restart();
            }
            self.core.save_if_changed();
        }
    }

    unsafe fn on_scroll(&mut self, track: HWND) {
        unsafe {
            if let Some(i) = self.tracks.iter().position(|&t| t == track) {
                let pos = send(track, WM_USER, 0, 0) as i32;
                (SLIDERS[i].set)(&mut self.core.cfg, pos as f32 * SLIDERS[i].scale);
                self.show_value(i);
                self.core.apply();
            }
        }
    }

    unsafe fn on_timer(&mut self) {
        unsafe {
            let st = self.core.stats.clone();
            self.in_m = (self.in_m * 0.7).max(st.in_peak.take());
            self.out_m = (self.out_m * 0.7).max(st.out_peak.take());
            self.dsp_max = (self.dsp_max * 0.97).max(st.dsp_max_us.take());
            for (i, v) in [self.in_m, self.out_m].into_iter().enumerate() {
                let pos = ((20.0 * v.max(1e-5).log10() + 60.0) * 10.0).clamp(0.0, 600.0) as i32;
                if pos != self.last_pos[i] {
                    self.last_pos[i] = pos;
                    let _ = InvalidateRect(Some(self.meters[i]), None, false);
                }
            }
            self.tick += 1;
            if self.tick % 8 == 0 {
                let t = self.core.stats_text(self.dsp_max);
                if t != self.last_stats {
                    let _ = SetWindowTextW(self.stats, &HSTRING::from(&t));
                    self.last_stats = t;
                }
                let mut s = self.core.status();
                if s.is_empty() && self.core.cable_missing() {
                    s = "VB-Audio Cable tidak terdeteksi: pasang agar suara bisa dipakai sebagai mikrofon di aplikasi lain (pilih \"CABLE Output\" di sana).".into();
                }
                if s != self.last_status {
                    let _ = SetWindowTextW(self.status, &HSTRING::from(&s));
                    self.last_status = s;
                }
            }
            if self.tick % 40 == 0 {
                self.core.save_if_changed();
            }
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let ui = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Ui;
        if !ui.is_null() {
            let ui = &mut *ui;
            match msg {
                WM_COMMAND => {
                    ui.on_command(wp.0 & 0xFFFF, ((wp.0 >> 16) & 0xFFFF) as u32);
                    return LRESULT(0);
                }
                WM_HSCROLL => {
                    ui.on_scroll(HWND(lp.0 as *mut _));
                    if (wp.0 & 0xFFFF) as u32 == TB_ENDTRACK as u32 {
                        ui.core.save_if_changed();
                    }
                    return LRESULT(0);
                }
                WM_DRAWITEM => {
                    let dis = &*(lp.0 as *const DRAWITEMSTRUCT);
                    let i = (dis.CtlID as usize).wrapping_sub(ID_METER);
                    if i < 2 {
                        let rc = dis.rcItem;
                        let split = rc.left + (rc.right - rc.left) * ui.last_pos[i].clamp(0, 600) / 600;
                        FillRect(dis.hDC, &RECT { right: split, ..rc }, ui.brush_on);
                        FillRect(dis.hDC, &RECT { left: split, ..rc }, ui.brush_off);
                        return LRESULT(1);
                    }
                }
                WM_TIMER => {
                    ui.on_timer();
                    return LRESULT(0);
                }
                WM_SIZE => {
                    // Saat diminimalkan: hentikan timer -> UI benar-benar 0% CPU.
                    if wp.0 as u32 == SIZE_MINIMIZED {
                        let _ = KillTimer(Some(hwnd), TIMER_ID);
                    } else {
                        SetTimer(Some(hwnd), TIMER_ID, 66, None);
                    }
                }
                WM_DESTROY => {
                    ui.core.save_if_changed();
                    PostQuitMessage(0);
                    return LRESULT(0);
                }
                _ => {}
            }
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

pub fn run() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_SYSTEM_AWARE);
        let dpi = GetDpiForSystem() as i32;
        let icc = INITCOMMONCONTROLSEX { dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32, dwICC: ICC_BAR_CLASSES | ICC_STANDARD_CLASSES };
        let _ = InitCommonControlsEx(&icc);
        let hinst: HINSTANCE = GetModuleHandleW(None).map(|h| h.into()).unwrap_or_default();
        let class = w!("VoiceChangerWnd");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinst,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: GetSysColorBrush(COLOR_BTNFACE),
            lpszClassName: class,
            ..Default::default()
        };
        RegisterClassW(&wc);
        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
        let mut rc = RECT { left: 0, top: 0, right: 796 * dpi / 96, bottom: 452 * dpi / 96 };
        let _ = AdjustWindowRectEx(&mut rc, style, false, WINDOW_EX_STYLE(0));
        let hwnd = CreateWindowExW(WINDOW_EX_STYLE(0), class, w!("Voice Changer"), style, CW_USEDEFAULT, CW_USEDEFAULT, rc.right - rc.left, rc.bottom - rc.top, None, None, Some(hinst), None)
            .expect("gagal membuat jendela");
        let font = CreateFontW(-(9 * dpi / 72), 0, 0, 0, 400, 0, 0, 0, Default::default(), Default::default(), Default::default(), Default::default(), 0, w!("Segoe UI"));
        let ui = Box::into_raw(Box::new(Ui {
            core: Core::new(),
            hwnd,
            font,
            hinst,
            dpi,
            combos: [HWND::default(); 3],
            period: HWND::default(),
            tracks: vec![],
            values: vec![],
            chk: [HWND::default(); 5],
            radios: [HWND::default(); 2],
            meters: [HWND::default(); 2],
            brush_on: CreateSolidBrush(COLORREF(0x0040A838)),
            brush_off: CreateSolidBrush(COLORREF(0x00D0D0D0)),
            stats: HWND::default(),
            status: HWND::default(),
            in_m: 0.0,
            out_m: 0.0,
            dsp_max: 0.0,
            tick: 0,
            last_pos: [-1; 2],
            last_stats: String::new(),
            last_status: String::new(),
        }));
        (*ui).build();
        (*ui).sync();
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, ui as isize);
        SetTimer(Some(hwnd), TIMER_ID, 66, None);
        let _ = ShowWindow(hwnd, SW_SHOW);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if !IsDialogMessageW(hwnd, &msg).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        drop(Box::from_raw(ui));
    }
}

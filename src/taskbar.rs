use windows::Win32::{
    Foundation::HWND,
    Graphics::Gdi::{
        CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
        DIB_RGB_COLORS,
    },
    System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER},
    UI::{
        Shell::{
            ITaskbarList3, TaskbarList, TBPF_NOPROGRESS, TBPF_NORMAL, TBPF_PAUSED, THBF_ENABLED,
            THB_FLAGS, THB_ICON, THB_TOOLTIP, THUMBBUTTON, THUMBBUTTONMASK,
        },
        WindowsAndMessaging::{CreateIconIndirect, DestroyIcon, HICON, ICONINFO},
    },
};

pub const BTN_PREV: u32 = 1001;
pub const BTN_TOGGLE: u32 = 1002;
pub const BTN_NEXT: u32 = 1003;
pub const THBN_CLICKED: u16 = 0x1800;

#[derive(Clone, Copy)]
enum Glyph {
    Prev,
    Play,
    Pause,
    Next,
}

fn fill_tip(dst: &mut [u16; 260], s: &str) {
    dst.fill(0);
    for (slot, ch) in dst.iter_mut().zip(s.encode_utf16().take(259)) {
        *slot = ch;
    }
}

fn create_glyph_icon(glyph: Glyph) -> Option<HICON> {
    const SZ: usize = 24;
    let mut pixels = vec![0u32; SZ * SZ];

    let in_glyph = |fx: f32, fy: f32| -> bool {
        match glyph {
            Glyph::Play => {
                if !(4.5..=19.5).contains(&fy) || !(6.5..=19.5).contains(&fx) {
                    return false;
                }
                let dy = (fy - 12.0).abs();
                fx <= 19.2 - dy * 1.55
            }
            Glyph::Pause => {
                (5.0..=19.0).contains(&fy)
                    && ((6.0..=9.8).contains(&fx) || (14.2..=18.0).contains(&fx))
            }
            Glyph::Prev => {
                let bar = (5.0..=19.0).contains(&fy) && (4.5..=7.2).contains(&fx);
                let tri = (5.0..=19.0).contains(&fy)
                    && (9.2..=19.0).contains(&fx)
                    && fx >= 9.2 + (fy - 12.0).abs() * 1.35;
                bar || tri
            }
            Glyph::Next => {
                let bar = (5.0..=19.0).contains(&fy) && (16.8..=19.5).contains(&fx);
                let tri = (5.0..=19.0).contains(&fy)
                    && (5.0..=14.8).contains(&fx)
                    && fx <= 14.8 - (fy - 12.0).abs() * 1.35;
                bar || tri
            }
        }
    };

    for y in 0..SZ {
        for x in 0..SZ {
            let mut hits = 0u32;
            for sy in 0..4 {
                for sx in 0..4 {
                    let fx = x as f32 + (sx as f32 + 0.5) * 0.25;
                    let fy = y as f32 + (sy as f32 + 0.5) * 0.25;
                    if in_glyph(fx, fy) {
                        hits += 1;
                    }
                }
            }
            if hits > 0 {
                let a = ((hits * 255 + 8) / 16).min(255);
                // Premultiplied BGRA for crisp alpha taskbar icons
                pixels[y * SZ + x] = (a << 24) | (a << 16) | (a << 8) | a;
            }
        }
    }

    unsafe {
        let mut bi: BITMAPINFO = std::mem::zeroed();
        bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = SZ as i32;
        bi.bmiHeader.biHeight = -(SZ as i32);
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        bi.bmiHeader.biCompression = BI_RGB.0;
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let hbm_color = CreateDIBSection(None, &bi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        if bits.is_null() {
            let _ = DeleteObject(hbm_color.into());
            return None;
        }
        std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits.cast::<u32>(), SZ * SZ);
        let hbm_mask = CreateBitmap(SZ as i32, SZ as i32, 1, 1, None);
        let ii = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: hbm_mask,
            hbmColor: hbm_color,
        };
        let icon = CreateIconIndirect(&ii).ok();
        let _ = DeleteObject(hbm_color.into());
        let _ = DeleteObject(hbm_mask.into());
        icon
    }
}

pub struct Taskbar {
    list: Option<ITaskbarList3>,
    ic_prev: Option<HICON>,
    ic_play: Option<HICON>,
    ic_pause: Option<HICON>,
    ic_next: Option<HICON>,
    added: bool,
    last_playing: Option<bool>,
}

impl Taskbar {
    pub fn new() -> Self {
        Self {
            list: None,
            ic_prev: None,
            ic_play: None,
            ic_pause: None,
            ic_next: None,
            added: false,
            last_playing: None,
        }
    }

    pub fn init(&mut self, hwnd_raw: windows_sys::Win32::Foundation::HWND, playing: bool) {
        let hwnd = HWND(hwnd_raw);
        if self.list.is_none() {
            let created: windows::core::Result<ITaskbarList3> =
                unsafe { CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER) };
            let Ok(list) = created else {
                return;
            };
            if unsafe { list.HrInit() }.is_err() {
                return;
            }
            self.list = Some(list);
        }
        if self.ic_prev.is_none() {
            self.ic_prev = create_glyph_icon(Glyph::Prev);
            self.ic_play = create_glyph_icon(Glyph::Play);
            self.ic_pause = create_glyph_icon(Glyph::Pause);
            self.ic_next = create_glyph_icon(Glyph::Next);
        }
        let Some(list) = &self.list else {
            return;
        };
        let mask: THUMBBUTTONMASK = THB_ICON | THB_TOOLTIP | THB_FLAGS;
        let mut prev = THUMBBUTTON {
            dwMask: mask,
            iId: BTN_PREV,
            hIcon: self.ic_prev.unwrap_or_default(),
            dwFlags: THBF_ENABLED,
            ..Default::default()
        };
        fill_tip(&mut prev.szTip, "Предыдущий");

        let mut toggle = THUMBBUTTON {
            dwMask: mask,
            iId: BTN_TOGGLE,
            hIcon: if playing {
                self.ic_pause.unwrap_or_default()
            } else {
                self.ic_play.unwrap_or_default()
            },
            dwFlags: THBF_ENABLED,
            ..Default::default()
        };
        fill_tip(
            &mut toggle.szTip,
            if playing {
                "Пауза"
            } else {
                "Воспроизвести"
            },
        );

        let mut next = THUMBBUTTON {
            dwMask: mask,
            iId: BTN_NEXT,
            hIcon: self.ic_next.unwrap_or_default(),
            dwFlags: THBF_ENABLED,
            ..Default::default()
        };
        fill_tip(&mut next.szTip, "Следующий");

        let btns = [prev, toggle, next];
        let ok = unsafe {
            if self.added {
                list.ThumbBarUpdateButtons(hwnd, &btns).is_ok()
            } else {
                list.ThumbBarAddButtons(hwnd, &btns).is_ok()
            }
        };
        if ok {
            self.added = true;
            self.last_playing = Some(playing);
        }
    }

    pub fn sync(
        &mut self,
        hwnd_raw: windows_sys::Win32::Foundation::HWND,
        has_track: bool,
        playing: bool,
        pos: f64,
        duration: f64,
    ) {
        let Some(list) = &self.list else {
            return;
        };
        let hwnd = HWND(hwnd_raw);
        if self.added && self.last_playing != Some(playing) {
            let mut toggle = THUMBBUTTON {
                dwMask: THB_ICON | THB_TOOLTIP | THB_FLAGS,
                iId: BTN_TOGGLE,
                hIcon: if playing {
                    self.ic_pause.unwrap_or_default()
                } else {
                    self.ic_play.unwrap_or_default()
                },
                dwFlags: THBF_ENABLED,
                ..Default::default()
            };
            fill_tip(
                &mut toggle.szTip,
                if playing {
                    "Пауза"
                } else {
                    "Воспроизвести"
                },
            );
            if unsafe { list.ThumbBarUpdateButtons(hwnd, &[toggle]) }.is_ok() {
                self.last_playing = Some(playing);
            }
        }
        unsafe {
            if !has_track || duration <= 0.0 {
                let _ = list.SetProgressState(hwnd, TBPF_NOPROGRESS);
            } else {
                let _ =
                    list.SetProgressState(hwnd, if playing { TBPF_NORMAL } else { TBPF_PAUSED });
                let total = (duration * 1000.0).max(1.0) as u64;
                let cur = (pos.max(0.0) * 1000.0).min(total as f64) as u64;
                let _ = list.SetProgressValue(hwnd, cur, total);
            }
        }
    }
}

impl Drop for Taskbar {
    fn drop(&mut self) {
        unsafe {
            for ic in [
                self.ic_prev.take(),
                self.ic_play.take(),
                self.ic_pause.take(),
                self.ic_next.take(),
            ]
            .into_iter()
            .flatten()
            {
                let _ = DestroyIcon(ic);
            }
        }
    }
}

use crate::{
    app::{Action, App, AuthStage, AuthTab, Modal, Page},
    auth::{AUTH_CARD_H, AUTH_CARD_W, DECK_H, MODAL_H, MODAL_W, SIDEBAR_W},
    lyrics,
    queue::RepeatMode,
    settings::{self, Palette, Theme},
    stats,
    vk::Section,
    wide,
};
use std::{ptr::null_mut, sync::OnceLock};
use windows_sys::Win32::{Foundation::*, Graphics::Gdi::*};

static APP_ICON_BYTES: &[u8] = include_bytes!("../assets/vka.ico");

fn app_logo() -> Option<&'static (u32, u32, Vec<u8>)> {
    static LOGO: OnceLock<Option<(u32, u32, Vec<u8>)>> = OnceLock::new();
    LOGO.get_or_init(|| {
        if APP_ICON_BYTES.len() < 6 {
            return None;
        }
        let count = u16::from_le_bytes([APP_ICON_BYTES[4], APP_ICON_BYTES[5]]) as usize;
        let mut best: Option<(u32, usize, usize)> = None;
        for i in 0..count {
            let off = 6 + i * 16;
            if off + 16 > APP_ICON_BYTES.len() {
                break;
            }
            let w = if APP_ICON_BYTES[off] == 0 {
                256
            } else {
                APP_ICON_BYTES[off] as u32
            };
            let sz =
                u32::from_le_bytes(APP_ICON_BYTES[off + 8..off + 12].try_into().ok()?) as usize;
            let data_off =
                u32::from_le_bytes(APP_ICON_BYTES[off + 12..off + 16].try_into().ok()?) as usize;
            if data_off + sz <= APP_ICON_BYTES.len()
                && APP_ICON_BYTES[data_off..data_off + sz].starts_with(b"\x89PNG")
                && best.is_none_or(|(bw, _, _)| w > bw)
            {
                best = Some((w, data_off, sz));
            }
        }
        let (_, data_off, sz) = best?;
        let img = image::load_from_memory(&APP_ICON_BYTES[data_off..data_off + sz])
            .ok()?
            .into_rgba8();
        let (w, h) = img.dimensions();
        Some((w, h, img.into_raw()))
    })
    .as_ref()
}

fn color_ref(c: u32) -> u32 {
    ((c & 255) << 16) | (c & 65280) | (c >> 16)
}

fn blend_px(dst: u32, src: u32, alpha: f32) -> u32 {
    let a = alpha.clamp(0.0, 1.0);
    if a <= 0.001 {
        return dst;
    }
    if a >= 0.999 {
        return src;
    }
    let inv = 1.0 - a;
    let sr = ((src >> 16) & 0xFF) as f32;
    let sg = ((src >> 8) & 0xFF) as f32;
    let sb = (src & 0xFF) as f32;
    let dr = ((dst >> 16) & 0xFF) as f32;
    let dg = ((dst >> 8) & 0xFF) as f32;
    let db = (dst & 0xFF) as f32;
    let r = (sr * sr * a + dr * dr * inv).sqrt().min(255.0) as u32;
    let g = (sg * sg * a + dg * dg * inv).sqrt().min(255.0) as u32;
    let b = (sb * sb * a + db * db * inv).sqrt().min(255.0) as u32;
    (r << 16) | (g << 8) | b
}

#[inline]
fn sdf_alpha(dist: f32) -> f32 {
    let t = ((0.55 - dist) / 1.1).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub fn time(s: f64) -> String {
    let t = s.max(0.0) as u64;
    format!("{}:{:02}", t / 60, t % 60)
}

struct Canvas {
    dc: HDC,
    pixels: *mut u32,
    pw: i32,
    ph: i32,
    scale: f64,
    clip: RECT,
    clip_logical: RECT,
    p: Palette,
    hits: Vec<(RECT, Action)>,
    hover: Option<Action>,
}

#[allow(clippy::too_many_arguments)]
impl Canvas {
    fn sp(&self, v: i32) -> i32 {
        (v as f64 * self.scale).round() as i32
    }

    fn spf(&self, v: f32) -> f32 {
        v * self.scale as f32
    }

    fn set_clip(&mut self, x: i32, y: i32, w: i32, h: i32) {
        self.clip_logical = RECT {
            left: x,
            top: y,
            right: x + w,
            bottom: y + h,
        };
        let l = self.sp(x).clamp(0, self.pw);
        let t = self.sp(y).clamp(0, self.ph);
        let r = self.sp(x + w).clamp(0, self.pw);
        let b = self.sp(y + h).clamp(0, self.ph);
        self.clip = RECT {
            left: l,
            top: t,
            right: r,
            bottom: b,
        };
        unsafe {
            let rgn = CreateRectRgn(l, t, r, b);
            SelectClipRgn(self.dc, rgn);
            DeleteObject(rgn);
        }
    }

    fn reset_clip(&mut self, w: i32, h: i32) {
        self.clip_logical = RECT {
            left: 0,
            top: 0,
            right: w,
            bottom: h,
        };
        self.clip = RECT {
            left: 0,
            top: 0,
            right: self.pw,
            bottom: self.ph,
        };
        unsafe {
            SelectClipRgn(self.dc, null_mut());
        }
    }

    fn aa_round_rect(
        &self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        r: f32,
        fill_c: u32,
        border_c: Option<u32>,
    ) {
        if w <= 0 || h <= 0 {
            return;
        }
        unsafe {
            GdiFlush();
        }
        let x0 = x as f32 * self.scale as f32;
        let y0 = y as f32 * self.scale as f32;
        let fw = w as f32 * self.scale as f32;
        let fh = h as f32 * self.scale as f32;
        let rad = self.spf(r).min(fw * 0.5).min(fh * 0.5).max(0.0);
        let hw = fw * 0.5;
        let hh = fh * 0.5;
        let cx = x0 + hw;
        let cy = y0 + hh;

        let min_x = (x0.floor() as i32 - 1).max(self.clip.left);
        let max_x = ((x0 + fw).ceil() as i32 + 1).min(self.clip.right);
        let min_y = (y0.floor() as i32 - 1).max(self.clip.top);
        let max_y = ((y0 + fh).ceil() as i32 + 1).min(self.clip.bottom);

        let bw = 1.0f32.max(self.scale as f32 * 0.85);
        for py in min_y..max_y {
            let dy = ((py as f32 + 0.5) - cy).abs() - (hh - rad);
            let row = (py as usize) * (self.pw as usize);
            for px in min_x..max_x {
                let dx = ((px as f32 + 0.5) - cx).abs() - (hw - rad);
                let ox = dx.max(0.0);
                let oy = dy.max(0.0);
                let dist = (ox * ox + oy * oy).sqrt() + dx.max(dy).min(0.0) - rad;
                let outer_a = sdf_alpha(dist);
                if outer_a <= 0.001 {
                    continue;
                }
                let out_c = if let Some(bc) = border_c {
                    let inner_a = sdf_alpha(dist + bw);
                    blend_px(bc, fill_c, inner_a)
                } else {
                    fill_c
                };
                unsafe {
                    let p = self.pixels.add(row + px as usize);
                    *p = blend_px(*p, out_c, outer_a);
                }
            }
        }
    }

    fn aa_circle(&self, x: i32, y: i32, d: i32, fill_c: u32) {
        if d <= 0 {
            return;
        }
        let r = d as f32 * 0.5;
        self.aa_round_rect(x, y, d, d, r, fill_c, None);
    }

    fn fill(&self, x: i32, y: i32, w: i32, h: i32, r: i32, c: u32) {
        if w <= 0 || h <= 0 {
            return;
        }
        if r == 0 {
            unsafe {
                GdiFlush();
            }
            let min_x = self.sp(x).max(self.clip.left);
            let max_x = self.sp(x + w).min(self.clip.right);
            let min_y = self.sp(y).max(self.clip.top);
            let max_y = self.sp(y + h).min(self.clip.bottom);
            for py in min_y..max_y {
                let row = (py as usize) * (self.pw as usize);
                for px in min_x..max_x {
                    unsafe {
                        *self.pixels.add(row + px as usize) = c;
                    }
                }
            }
        } else if r < 0 {
            self.aa_circle(x, y, w.min(h), c);
        } else {
            self.aa_round_rect(x, y, w, h, r as f32, c, None);
        }
    }

    fn box_framed(&self, x: i32, y: i32, w: i32, h: i32, r: i32, bg: u32, stroke: u32) {
        let rad = if r < 0 {
            w.min(h) as f32 * 0.5
        } else {
            r as f32
        };
        self.aa_round_rect(x, y, w, h, rad, bg, Some(stroke));
    }

    fn hline(&self, x: i32, y: i32, w: i32, c: u32) {
        unsafe {
            GdiFlush();
        }
        let min_x = self.sp(x).max(self.clip.left);
        let max_x = self.sp(x + w).min(self.clip.right);
        let py = self.sp(y);
        if py < self.clip.top || py >= self.clip.bottom {
            return;
        }
        let row = (py as usize) * (self.pw as usize);
        for px in min_x..max_x {
            unsafe {
                *self.pixels.add(row + px as usize) = c;
            }
        }
    }

    fn vline(&self, x: i32, y: i32, h: i32, c: u32) {
        unsafe {
            GdiFlush();
        }
        let px = self.sp(x);
        if px < self.clip.left || px >= self.clip.right {
            return;
        }
        let min_y = self.sp(y).max(self.clip.top);
        let max_y = self.sp(y + h).min(self.clip.bottom);
        for py in min_y..max_y {
            unsafe {
                *self
                    .pixels
                    .add((py as usize) * (self.pw as usize) + px as usize) = c;
            }
        }
    }

    fn label(
        &self,
        s: &str,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        size: i32,
        c: u32,
        weight: i32,
        align: u32,
        icons: bool,
    ) {
        unsafe {
            let name = wide(if icons {
                "Segoe Fluent Icons"
            } else {
                "Segoe UI"
            });
            let fsize = (size as f64 * self.scale).round().max(8.0) as i32;
            let quality = if icons { 4 } else { 6 };
            let f = CreateFontW(
                -fsize,
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                1,
                4,
                0,
                quality,
                0,
                name.as_ptr(),
            );
            let old = SelectObject(self.dc, f);
            let mut rect = RECT {
                left: self.sp(x),
                top: self.sp(y),
                right: self.sp(x + w),
                bottom: self.sp(y + h),
            };
            SetTextColor(self.dc, color_ref(c));
            let text = wide(s);
            DrawTextW(
                self.dc,
                text.as_ptr(),
                -1,
                &mut rect,
                DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX | align,
            );
            SelectObject(self.dc, old);
            DeleteObject(f);
        }
    }

    fn text(&self, s: &str, x: i32, y: i32, w: i32, h: i32, size: i32, c: u32, weight: i32) {
        self.label(s, x, y, w, h, size, c, weight, DT_LEFT, false);
    }

    fn text_center(&self, s: &str, x: i32, y: i32, w: i32, h: i32, size: i32, c: u32, weight: i32) {
        self.label(s, x, y, w, h, size, c, weight, DT_CENTER, false);
    }

    fn text_right(&self, s: &str, x: i32, y: i32, w: i32, h: i32, size: i32, c: u32, weight: i32) {
        self.label(s, x, y, w, h, size, c, weight, DT_RIGHT, false);
    }

    fn text_width(&self, s: &str, size: i32, weight: i32) -> i32 {
        if s.is_empty() {
            return 0;
        }
        unsafe {
            let name = wide("Segoe UI");
            let fsize = (size as f64 * self.scale).round().max(8.0) as i32;
            let f = CreateFontW(
                -fsize,
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                1,
                4,
                0,
                6,
                0,
                name.as_ptr(),
            );
            let old = SelectObject(self.dc, f);
            let mut rect = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            let text = wide(s);
            DrawTextW(
                self.dc,
                text.as_ptr(),
                -1,
                &mut rect,
                DT_SINGLELINE | DT_NOPREFIX | DT_CALCRECT,
            );
            SelectObject(self.dc, old);
            DeleteObject(f);
            ((rect.right - rect.left) as f64 / self.scale).ceil() as i32
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn title_with_subtitle(
        &self,
        title: &str,
        subtitle: &str,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        size: i32,
        title_c: u32,
        weight: i32,
    ) {
        let sub = subtitle.trim();
        if sub.is_empty() {
            self.text(title, x, y, w, h, size, title_c, weight);
            return;
        }
        let gap = 6;
        let max_sub_w = (w * 2 / 5).max(40);
        let sub_w = self.text_width(sub, size - 1, 400).min(max_sub_w);
        let title_w = self.text_width(title, size, weight);
        let avail_title_w = (w - sub_w - gap).max(48);
        let draw_title_w = title_w.min(avail_title_w);
        self.text(title, x, y, draw_title_w, h, size, title_c, weight);
        let sub_x = x + draw_title_w + gap;
        let rem_w = (x + w - sub_x).max(0);
        if rem_w > 12 {
            self.text(sub, sub_x, y, rem_w, h, size - 1, self.p.muted, 400);
        }
    }

    fn text_wrap(&self, s: &str, x: i32, y: i32, w: i32, h: i32, size: i32, c: u32, weight: i32) {
        unsafe {
            let name = wide("Segoe UI");
            let fsize = (size as f64 * self.scale).round().max(8.0) as i32;
            let f = CreateFontW(
                -fsize,
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                1,
                4,
                0,
                6,
                0,
                name.as_ptr(),
            );
            let old = SelectObject(self.dc, f);
            let mut rect = RECT {
                left: self.sp(x),
                top: self.sp(y),
                right: self.sp(x + w),
                bottom: self.sp(y + h),
            };
            SetTextColor(self.dc, color_ref(c));
            let text = wide(s);
            DrawTextW(
                self.dc,
                text.as_ptr(),
                -1,
                &mut rect,
                DT_LEFT | DT_TOP | DT_WORDBREAK | DT_NOPREFIX,
            );
            SelectObject(self.dc, old);
            DeleteObject(f);
        }
    }

    fn icon(&self, s: &str, x: i32, y: i32, n: i32, size: i32, c: u32) {
        self.label(s, x, y, n, n, size, c, 400, DT_CENTER, true);
    }

    fn hit(&mut self, a: Action, x: i32, y: i32, w: i32, h: i32) {
        let l = x.max(self.clip_logical.left);
        let t = y.max(self.clip_logical.top);
        let r = (x + w).min(self.clip_logical.right);
        let b = (y + h).min(self.clip_logical.bottom);
        if r > l && b > t {
            self.hits.push((
                RECT {
                    left: l,
                    top: t,
                    right: r,
                    bottom: b,
                },
                a,
            ));
        }
    }

    fn btn(&mut self, a: Action, label: &str, x: i32, y: i32, w: i32, h: i32, primary: bool) {
        let hot = self.hover == Some(a);
        if primary {
            let bg = if hot { self.p.text } else { self.p.accent };
            self.fill(x, y, w, h, 8, bg);
            self.text_center(label, x, y, w, h, 14, self.p.accent_fg, 600);
        } else {
            let bg = if hot {
                self.p.surface_hi
            } else {
                self.p.surface
            };
            self.box_framed(x, y, w, h, 8, bg, self.p.border);
            self.text_center(
                label,
                x,
                y,
                w,
                h,
                14,
                if hot { self.p.text } else { self.p.muted },
                500,
            );
        }
        self.hit(a, x, y, w, h);
    }

    fn icon_btn(&mut self, a: Action, glyph: &str, x: i32, y: i32, n: i32, size: i32, c: u32) {
        let hot = self.hover == Some(a);
        if hot {
            self.fill(x, y, n, n, 7, self.p.surface_hi);
        }
        self.icon(glyph, x, y, n, size, if hot { self.p.text } else { c });
        self.hit(a, x, y, n, n);
    }

    fn checkbox(&mut self, a: Action, checked: bool, label: &str, x: i32, y: i32, w: i32) {
        let hot = self.hover == Some(a);
        if checked {
            self.fill(x, y + 6, 16, 16, 4, self.p.accent);
            self.icon("\u{e73e}", x, y + 6, 16, 10, self.p.accent_fg);
        } else {
            self.box_framed(x, y + 6, 16, 16, 4, self.p.surface_hi, self.p.border);
        }
        self.text(
            label,
            x + 25,
            y,
            w - 25,
            28,
            13,
            if hot || checked {
                self.p.text
            } else {
                self.p.muted
            },
            400,
        );
        self.hit(a, x, y, w, 28);
    }

    fn toggle(&mut self, a: Action, on: bool, x: i32, y: i32) {
        let w = 40;
        let h = 22;
        if on {
            self.fill(x, y, w, h, 11, self.p.accent);
            self.aa_circle(x + 21, y + 3, 16, self.p.accent_fg);
        } else {
            self.box_framed(x, y, w, h, 11, self.p.surface_hi, self.p.border);
            self.aa_circle(x + 3, y + 3, 16, self.p.faint);
        }
        self.hit(a, x - 4, y - 4, w + 8, h + 8);
    }

    fn photo_rounded(&self, bgra: &[u8], x: i32, y: i32, size: i32, radius: f32) {
        const SRC: usize = 128;
        if size <= 0 || bgra.len() != SRC * SRC * 4 {
            return;
        }
        unsafe {
            GdiFlush();
        }
        let x0 = x as f32 * self.scale as f32;
        let y0 = y as f32 * self.scale as f32;
        let fw = size as f32 * self.scale as f32;
        let rad = self.spf(radius).min(fw * 0.5).max(0.0);
        let half = fw * 0.5;
        let cx = x0 + half;
        let cy = y0 + half;

        let min_x = (x0.floor() as i32 - 1).max(self.clip.left);
        let max_x = ((x0 + fw).ceil() as i32 + 1).min(self.clip.right);
        let min_y = (y0.floor() as i32 - 1).max(self.clip.top);
        let max_y = ((y0 + fw).ceil() as i32 + 1).min(self.clip.bottom);

        let sample = |u: f32, v: f32| -> (f32, f32, f32) {
            let sx = u.clamp(0.0, (SRC - 1) as f32);
            let sy = v.clamp(0.0, (SRC - 1) as f32);
            let x0 = sx.floor() as usize;
            let y0 = sy.floor() as usize;
            let x1 = (x0 + 1).min(SRC - 1);
            let y1 = (y0 + 1).min(SRC - 1);
            let fx = sx - x0 as f32;
            let fy = sy - y0 as f32;
            let i00 = (y0 * SRC + x0) * 4;
            let i10 = (y0 * SRC + x1) * 4;
            let i01 = (y1 * SRC + x0) * 4;
            let i11 = (y1 * SRC + x1) * 4;
            let w00 = (1.0 - fx) * (1.0 - fy);
            let w10 = fx * (1.0 - fy);
            let w01 = (1.0 - fx) * fy;
            let w11 = fx * fy;
            let b = bgra[i00] as f32 * w00
                + bgra[i10] as f32 * w10
                + bgra[i01] as f32 * w01
                + bgra[i11] as f32 * w11;
            let g = bgra[i00 + 1] as f32 * w00
                + bgra[i10 + 1] as f32 * w10
                + bgra[i01 + 1] as f32 * w01
                + bgra[i11 + 1] as f32 * w11;
            let r = bgra[i00 + 2] as f32 * w00
                + bgra[i10 + 2] as f32 * w10
                + bgra[i01 + 2] as f32 * w01
                + bgra[i11 + 2] as f32 * w11;
            (r, g, b)
        };

        for py in min_y..max_y {
            let dy = ((py as f32 + 0.5) - cy).abs() - (half - rad);
            let row = (py as usize) * (self.pw as usize);
            let v1 = ((py as f32 + 0.25) - y0) / fw * (SRC as f32) - 0.5;
            let v2 = ((py as f32 + 0.75) - y0) / fw * (SRC as f32) - 0.5;
            for px in min_x..max_x {
                let dx = ((px as f32 + 0.5) - cx).abs() - (half - rad);
                let ox = dx.max(0.0);
                let oy = dy.max(0.0);
                let dist = (ox * ox + oy * oy).sqrt() + dx.max(dy).min(0.0) - rad;
                let a = sdf_alpha(dist);
                if a <= 0.001 {
                    continue;
                }
                let u1 = ((px as f32 + 0.25) - x0) / fw * (SRC as f32) - 0.5;
                let u2 = ((px as f32 + 0.75) - x0) / fw * (SRC as f32) - 0.5;
                let (r1, g1, b1) = sample(u1, v1);
                let (r2, g2, b2) = sample(u2, v1);
                let (r3, g3, b3) = sample(u1, v2);
                let (r4, g4, b4) = sample(u2, v2);
                let r = ((r1 + r2 + r3 + r4) * 0.25 + 0.5) as u32;
                let g = ((g1 + g2 + g3 + g4) * 0.25 + 0.5) as u32;
                let b = ((b1 + b2 + b3 + b4) * 0.25 + 0.5) as u32;
                let c = ((r.min(255)) << 16) | ((g.min(255)) << 8) | b.min(255);
                unsafe {
                    let dst = self.pixels.add(row + px as usize);
                    *dst = blend_px(*dst, c, a);
                }
            }
        }
    }

    fn photo_circle(&self, bgra: &[u8], x: i32, y: i32, size: i32) {
        self.photo_rounded(bgra, x, y, size, size as f32 * 0.5);
    }

    fn photo_rgba(&self, rgba: &[u8], src_w: u32, src_h: u32, x: i32, y: i32, w: i32, h: i32) {
        if src_w == 0
            || src_h == 0
            || w <= 0
            || h <= 0
            || rgba.len() != (src_w * src_h * 4) as usize
        {
            return;
        }
        unsafe {
            GdiFlush();
        }
        let x0 = self.sp(x);
        let y0 = self.sp(y);
        let dw = self.sp(w).max(1);
        let dh = self.sp(h).max(1);
        let min_x = x0.max(self.clip.left);
        let max_x = (x0 + dw).min(self.clip.right);
        let min_y = y0.max(self.clip.top);
        let max_y = (y0 + dh).min(self.clip.bottom);

        let sample = |u: f32, v: f32| -> (f32, f32, f32, f32) {
            let sx = u.clamp(0.0, (src_w - 1) as f32);
            let sy = v.clamp(0.0, (src_h - 1) as f32);
            let sx0 = sx.floor() as usize;
            let sy0 = sy.floor() as usize;
            let sx1 = (sx0 + 1).min(src_w as usize - 1);
            let sy1 = (sy0 + 1).min(src_h as usize - 1);
            let fx = sx - sx0 as f32;
            let fy = sy - sy0 as f32;
            let i00 = (sy0 * src_w as usize + sx0) * 4;
            let i10 = (sy0 * src_w as usize + sx1) * 4;
            let i01 = (sy1 * src_w as usize + sx0) * 4;
            let i11 = (sy1 * src_w as usize + sx1) * 4;
            let w00 = (1.0 - fx) * (1.0 - fy);
            let w10 = fx * (1.0 - fy);
            let w01 = (1.0 - fx) * fy;
            let w11 = fx * fy;
            let a = (rgba[i00 + 3] as f32 * w00
                + rgba[i10 + 3] as f32 * w10
                + rgba[i01 + 3] as f32 * w01
                + rgba[i11 + 3] as f32 * w11)
                / 255.0;
            let r = rgba[i00] as f32 * w00
                + rgba[i10] as f32 * w10
                + rgba[i01] as f32 * w01
                + rgba[i11] as f32 * w11;
            let g = rgba[i00 + 1] as f32 * w00
                + rgba[i10 + 1] as f32 * w10
                + rgba[i01 + 1] as f32 * w01
                + rgba[i11 + 1] as f32 * w11;
            let b = rgba[i00 + 2] as f32 * w00
                + rgba[i10 + 2] as f32 * w10
                + rgba[i01 + 2] as f32 * w01
                + rgba[i11 + 2] as f32 * w11;
            (r, g, b, a)
        };

        for py in min_y..max_y {
            let v1 = ((py - y0) as f32 + 0.25) / (dh as f32) * (src_h as f32) - 0.5;
            let v2 = ((py - y0) as f32 + 0.75) / (dh as f32) * (src_h as f32) - 0.5;
            let row = (py as usize) * (self.pw as usize);
            for px in min_x..max_x {
                let u1 = ((px - x0) as f32 + 0.25) / (dw as f32) * (src_w as f32) - 0.5;
                let u2 = ((px - x0) as f32 + 0.75) / (dw as f32) * (src_w as f32) - 0.5;
                let (r1, g1, b1, a1) = sample(u1, v1);
                let (r2, g2, b2, a2) = sample(u2, v1);
                let (r3, g3, b3, a3) = sample(u1, v2);
                let (r4, g4, b4, a4) = sample(u2, v2);
                let a = (a1 + a2 + a3 + a4) * 0.25;
                if a <= 0.002 {
                    continue;
                }
                let r = ((r1 + r2 + r3 + r4) * 0.25 + 0.5) as u32;
                let g = ((g1 + g2 + g3 + g4) * 0.25 + 0.5) as u32;
                let b = ((b1 + b2 + b3 + b4) * 0.25 + 0.5) as u32;
                let src = ((r.min(255)) << 16) | ((g.min(255)) << 8) | b.min(255);
                unsafe {
                    let dst = self.pixels.add(row + px as usize);
                    *dst = blend_px(*dst, src, a);
                }
            }
        }
    }

    fn dim_rect(&self, x: i32, y: i32, w: i32, h: i32, c: u32, alpha: f32) {
        unsafe {
            GdiFlush();
        }
        let min_x = self.sp(x).max(self.clip.left);
        let max_x = self.sp(x + w).min(self.clip.right);
        let min_y = self.sp(y).max(self.clip.top);
        let max_y = self.sp(y + h).min(self.clip.bottom);
        for py in min_y..max_y {
            let row = (py as usize) * (self.pw as usize);
            for px in min_x..max_x {
                unsafe {
                    let p = self.pixels.add(row + px as usize);
                    *p = blend_px(*p, c, alpha);
                }
            }
        }
    }

    fn draw_app_icon(&self, x: i32, y: i32, size: i32) {
        if let Some((iw, ih, rgba)) = app_logo() {
            self.photo_rgba(rgba, *iw, *ih, x, y, size, size);
        } else {
            self.fill(x, y, size, size, (size / 4).max(6), 0x080808);
            self.icon("\u{e8d6}", x, y, size, size / 2, 0xF5F5F5);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn photo_rect(&self, data: &[u8], src_w: u32, src_h: u32, x: i32, y: i32, w: i32, h: i32) {
        if src_w == 0 || src_h == 0 || data.len() != (src_w * src_h * 4) as usize {
            return;
        }
        unsafe {
            GdiFlush();
            let mut info: BITMAPINFO = std::mem::zeroed();
            let head = &mut info.bmiHeader;
            head.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            head.biWidth = src_w as i32;
            head.biHeight = -(src_h as i32);
            head.biPlanes = 1;
            head.biBitCount = 32;
            SetStretchBltMode(self.dc, HALFTONE);
            StretchDIBits(
                self.dc,
                self.sp(x),
                self.sp(y),
                self.sp(w),
                self.sp(h),
                0,
                0,
                src_w as i32,
                src_h as i32,
                data.as_ptr().cast(),
                &info,
                DIB_RGB_COLORS,
                SRCCOPY,
            );
        }
    }

    fn sidebar(&mut self, a: &App) {
        let h = a.h - DECK_H;
        self.fill(0, 0, SIDEBAR_W, h, 0, self.p.sidebar);
        self.vline(SIDEBAR_W - 1, 0, h, self.p.border_soft);

        self.draw_app_icon(18, 18, 34);
        self.text("VKA", 62, 16, 120, 22, 17, self.p.text, 700);
        self.text("vkaudio", 62, 36, 120, 16, 11, self.p.faint, 400);

        let mut y = 74;
        self.text("МУЗЫКА", 20, y, 160, 18, 10, self.p.faint, 700);
        y += 22;
        for (page, icon, title) in [
            (Page::VkMine, "\u{ec4f}", "Моя музыка"),
            (Page::VkPlaylists, "\u{e93c}", "Плейлисты"),
            (Page::VkForYou, "\u{e8b8}", "Для вас"),
            (Page::VkFriends, "\u{e716}", "Друзья"),
            (Page::VkSearch, "\u{e721}", "Поиск"),
        ] {
            self.nav_item(page, icon, title, y, a.page == page);
            y += 34;
        }

        y += 14;
        self.text("ЛОКАЛЬНО", 20, y, 160, 18, 10, self.p.faint, 700);
        y += 22;
        for (page, icon, title) in [
            (Page::Local, "\u{e8f1}", "Медиатека"),
            (Page::Liked, "\u{eb51}", "Избранное"),
            (Page::Stats, "\u{e9d9}", "Статистика"),
        ] {
            self.nav_item(page, icon, title, y, a.page == page);
            y += 34;
        }

        y += 14;
        self.text("СИСТЕМА", 20, y, 160, 18, 10, self.p.faint, 700);
        y += 22;
        self.nav_item(
            Page::Settings,
            "\u{e713}",
            "Настройки",
            y,
            a.page == Page::Settings,
        );

        let card_y = h - 66;
        self.hline(16, card_y - 10, SIDEBAR_W - 32, self.p.border_soft);
        if let Some(acc) = &a.account {
            let hot = self.hover == Some(Action::Page(Page::Settings));
            if hot {
                self.fill(10, card_y, SIDEBAR_W - 20, 50, 9, self.p.surface_hi);
            }
            if let Some(img) = a.images.get(&acc.photo).filter(|b| !b.is_empty()) {
                self.photo_circle(img, 18, card_y + 9, 32);
            } else {
                let initial = acc
                    .name
                    .chars()
                    .next()
                    .map(|c| c.to_uppercase().to_string())
                    .unwrap_or_else(|| "V".into());
                self.aa_circle(18, card_y + 9, 32, self.p.surface_hi);
                self.text_center(&initial, 18, card_y + 9, 32, 32, 13, self.p.text, 600);
            }
            self.text(
                &acc.name,
                58,
                card_y + 9,
                SIDEBAR_W - 76,
                32,
                13,
                self.p.text,
                600,
            );
            self.hit(Action::Page(Page::Settings), 10, card_y, SIDEBAR_W - 20, 50);
        } else {
            let hot = self.hover == Some(Action::Page(Page::VkMine));
            let bg = if hot {
                self.p.surface_hi
            } else {
                self.p.surface
            };
            self.box_framed(14, card_y + 4, SIDEBAR_W - 28, 42, 9, bg, self.p.border);
            self.icon("\u{e77b}", 22, card_y + 9, 32, 14, self.p.muted);
            self.text(
                "Войти в VK",
                56,
                card_y + 4,
                SIDEBAR_W - 80,
                42,
                13,
                self.p.text,
                500,
            );
            self.hit(
                Action::Page(Page::VkMine),
                14,
                card_y + 4,
                SIDEBAR_W - 28,
                42,
            );
        }
    }

    fn nav_item(&mut self, page: Page, icon: &str, title: &str, y: i32, active: bool) {
        let act = Action::Page(page);
        let hot = self.hover == Some(act);
        if active {
            self.fill(10, y, SIDEBAR_W - 20, 32, 7, self.p.surface_hi);
            self.fill(10, y + 7, 3, 18, 2, self.p.accent);
        } else if hot {
            self.fill(10, y, SIDEBAR_W - 20, 32, 7, self.p.surface);
        }
        let fg = if active || hot {
            self.p.text
        } else {
            self.p.muted
        };
        self.icon(icon, 20, y + 2, 28, 14, fg);
        self.text(
            title,
            52,
            y,
            SIDEBAR_W - 68,
            32,
            13,
            fg,
            if active { 600 } else { 400 },
        );
        self.hit(act, 10, y, SIDEBAR_W - 20, 32);
    }

    fn auth_view(&mut self, a: &App) {
        let (cx, cy) = crate::auth::auth_card_origin(a.w, a.h);
        self.box_framed(
            cx,
            cy,
            AUTH_CARD_W,
            AUTH_CARD_H,
            14,
            self.p.surface,
            self.p.border,
        );

        let tab_y = cy + 20;
        let seg_x = cx + 24;
        let seg_w = AUTH_CARD_W - 48;
        self.box_framed(seg_x, tab_y, seg_w, 36, 9, self.p.bg, self.p.border_soft);
        let tw = (seg_w - 8) / 2;
        for (idx, (tab, title)) in [(AuthTab::Phone, "По номеру"), (AuthTab::Qr, "QR-код")]
            .into_iter()
            .enumerate()
        {
            let tx = seg_x + 4 + idx as i32 * tw;
            let active = a.auth_tab == tab;
            let hot = self.hover == Some(Action::AuthTab(tab));
            if active {
                self.fill(tx, tab_y + 4, tw, 28, 6, self.p.surface_hi);
            } else if hot {
                self.fill(tx, tab_y + 4, tw, 28, 6, self.p.surface);
            }
            self.text_center(
                title,
                tx,
                tab_y + 4,
                tw,
                28,
                13,
                if active { self.p.text } else { self.p.muted },
                if active { 600 } else { 400 },
            );
            self.hit(Action::AuthTab(tab), tx, tab_y + 4, tw, 28);
        }

        match &a.auth_stage {
            AuthStage::Methods(session) => {
                let lx = cx + 36;
                let lw = AUTH_CARD_W - 72;
                self.text(
                    "Способ подтверждения",
                    lx,
                    cy + 74,
                    lw,
                    30,
                    21,
                    self.p.text,
                    700,
                );
                let sub = format!("Аккаунт: {}", session.login);
                self.text(&sub, lx, cy + 104, lw, 20, 12, self.p.muted, 400);

                let mut my = cy + 134;
                let qr_hot = self.hover == Some(Action::SwitchToQrFromMethods);
                self.box_framed(
                    lx,
                    my,
                    lw,
                    44,
                    9,
                    if qr_hot { self.p.surface_hi } else { self.p.bg },
                    self.p.border_soft,
                );
                self.icon("\u{ed14}", lx + 10, my + 6, 32, 16, self.p.text);
                self.text("QR-код", lx + 48, my + 5, lw - 84, 18, 13, self.p.text, 600);
                self.text(
                    "Отсканировать в приложении VK",
                    lx + 48,
                    my + 22,
                    lw - 84,
                    16,
                    11,
                    self.p.muted,
                    400,
                );
                self.text_right("›", lx + lw - 28, my, 18, 44, 18, self.p.muted, 400);
                self.hit(Action::SwitchToQrFromMethods, lx, my, lw, 44);
                my += 50;

                for (idx, m) in session.methods.iter().take(4).enumerate() {
                    let act = Action::PickMethod(idx);
                    let hot = self.hover == Some(act);
                    self.box_framed(
                        lx,
                        my,
                        lw,
                        44,
                        9,
                        if hot { self.p.surface_hi } else { self.p.bg },
                        self.p.border_soft,
                    );
                    self.icon(m.icon(), lx + 10, my + 6, 32, 15, self.p.text);
                    self.text(
                        m.title(),
                        lx + 48,
                        my + 5,
                        lw - 84,
                        18,
                        13,
                        self.p.text,
                        600,
                    );
                    self.text(
                        &m.subtitle(),
                        lx + 48,
                        my + 22,
                        lw - 84,
                        16,
                        11,
                        self.p.muted,
                        400,
                    );
                    self.text_right("›", lx + lw - 28, my, 18, 44, 18, self.p.muted, 400);
                    self.hit(act, lx, my, lw, 44);
                    my += 50;
                }

                self.btn(
                    Action::CancelAuthStage,
                    "Изменить номер",
                    lx,
                    cy + 382,
                    148,
                    32,
                    false,
                );
                if !a.status.is_empty() {
                    self.text(
                        &a.status,
                        lx + 160,
                        cy + 382,
                        lw - 160,
                        32,
                        12,
                        self.p.text,
                        400,
                    );
                }
                return;
            }
            AuthStage::Captcha { challenge, .. } => {
                let lx = cx + 44;
                let lw = AUTH_CARD_W - 88;
                if challenge.is_not_robot() {
                    self.text("Проверка VK", lx, cy + 78, lw, 32, 22, self.p.text, 700);
                    self.text_wrap(
                        "VK требует интерактивную проверку «Я не робот» в браузере. Пройдите её — если браузер не передаст код автоматически, вставьте ссылку или success_token ниже.",
                        lx,
                        cy + 114,
                        lw,
                        48,
                        12,
                        self.p.muted,
                        400,
                    );
                    self.btn(
                        Action::OpenCaptchaBrowser,
                        "Открыть проверку VK",
                        lx,
                        cy + 174,
                        216,
                        38,
                        true,
                    );
                    self.text(
                        "Или вставьте success_token / URL:",
                        lx,
                        cy + 218,
                        lw,
                        18,
                        11,
                        self.p.faint,
                        400,
                    );
                    self.box_framed(lx, cy + 236, lw, 38, 8, self.p.surface_hi, self.p.border);
                } else {
                    self.text(
                        "Проверка безопасности",
                        lx,
                        cy + 78,
                        lw,
                        32,
                        22,
                        self.p.text,
                        700,
                    );
                    self.text(
                        "Введите символы с картинки ниже",
                        lx,
                        cy + 112,
                        lw,
                        20,
                        13,
                        self.p.muted,
                        400,
                    );
                    let img_w = 208;
                    let img_h = 80;
                    self.box_framed(lx, cy + 142, img_w, img_h, 8, 0xFFFFFF, self.p.border);
                    if let Some((iw, ih, raw)) = &challenge.img {
                        self.photo_rect(raw, *iw, *ih, lx, cy + 142, img_w, img_h);
                    } else {
                        self.text_center(
                            "Нет картинки",
                            lx,
                            cy + 142,
                            img_w,
                            img_h,
                            12,
                            self.p.faint,
                            400,
                        );
                    }
                    self.box_framed(lx, cy + 236, lw, 38, 8, self.p.surface_hi, self.p.border);
                }
                self.btn(
                    Action::LoginSubmit,
                    if a.busy {
                        "Проверка…"
                    } else {
                        "Подтвердить"
                    },
                    lx + lw - 148,
                    cy + 290,
                    148,
                    36,
                    !challenge.is_not_robot(),
                );
                self.btn(
                    Action::CancelAuthStage,
                    "Назад",
                    lx,
                    cy + 290,
                    120,
                    36,
                    false,
                );
                if !a.status.is_empty() {
                    self.text_wrap(&a.status, lx, cy + 340, lw, 56, 12, self.p.text, 400);
                }
                return;
            }
            AuthStage::QrCode
            | AuthStage::OtpCode { .. }
            | AuthStage::PasswordInput { .. }
            | AuthStage::TwoFactor { .. } => {
                let lx = cx + 44;
                let lw = AUTH_CARD_W - 88;
                let (heading, sub, btn_label, submit_act, back_label, back_act) =
                    match &a.auth_stage {
                        AuthStage::QrCode => (
                            "Код с телефона",
                            "Введите 6-значный код, показанный в приложении VK.".to_string(),
                            "Подтвердить",
                            Action::SubmitQrCode,
                            "Назад",
                            Action::CancelAuthStage,
                        ),
                        AuthStage::OtpCode { method, info, .. } => (
                            method.title(),
                            if !info.is_empty() {
                                info.clone()
                            } else {
                                method.subtitle()
                            },
                            if a.busy {
                                "Проверка…"
                            } else {
                                "Подтвердить"
                            },
                            Action::LoginSubmit,
                            "Другой способ",
                            Action::BackToMethods,
                        ),
                        AuthStage::PasswordInput { session } => (
                            "Введите пароль",
                            format!("Для аккаунта {}", session.login),
                            if a.busy {
                                "Проверка…"
                            } else {
                                "Войти"
                            },
                            Action::LoginSubmit,
                            "Другой способ",
                            Action::BackToMethods,
                        ),
                        AuthStage::TwoFactor { mask, .. } => (
                            "Подтверждение входа",
                            if mask.is_empty() {
                                "Введите код из приложения или SMS.".to_string()
                            } else {
                                mask.clone()
                            },
                            if a.busy {
                                "Проверка…"
                            } else {
                                "Подтвердить"
                            },
                            Action::LoginSubmit,
                            "Другой способ",
                            Action::BackToMethods,
                        ),
                        _ => unreachable!(),
                    };
                self.text(heading, lx, cy + 86, lw, 34, 24, self.p.text, 700);
                self.text(&sub, lx, cy + 124, lw, 22, 13, self.p.muted, 400);
                self.box_framed(lx, cy + 168, lw, 38, 8, self.p.surface_hi, self.p.border);
                self.checkbox(
                    Action::Remember,
                    a.remember,
                    "Запомнить на этом ПК",
                    lx,
                    cy + 224,
                    220,
                );
                self.btn(
                    submit_act,
                    btn_label,
                    lx + lw - 148,
                    cy + 222,
                    148,
                    36,
                    true,
                );
                self.btn(back_act, back_label, lx, cy + 270, 140, 34, false);
                if !a.status.is_empty() {
                    self.text_wrap(&a.status, lx, cy + 322, lw, 68, 12, self.p.text, 400);
                }
                return;
            }
            AuthStage::Normal => {}
        }

        match a.auth_tab {
            AuthTab::Phone => {
                let lx = cx + 44;
                let lw = AUTH_CARD_W - 88;
                self.text("Вход по номеру", lx, cy + 86, lw, 32, 23, self.p.text, 700);
                self.text(
                    "Введите телефон или email — дальше выберите способ подтверждения",
                    lx,
                    cy + 122,
                    lw,
                    22,
                    13,
                    self.p.muted,
                    400,
                );
                self.box_framed(lx, cy + 166, lw, 38, 8, self.p.surface_hi, self.p.border);
                self.checkbox(
                    Action::Remember,
                    a.remember,
                    "Запомнить на этом ПК",
                    lx,
                    cy + 226,
                    230,
                );
                self.btn(
                    Action::LoginSubmit,
                    if a.busy {
                        "Проверка…"
                    } else {
                        "Продолжить"
                    },
                    lx + lw - 156,
                    cy + 222,
                    156,
                    36,
                    true,
                );
                let hint = if a.status.is_empty() {
                    "Поддерживаются уведомления VK, SMS, звонок-сброс, коды и пароль."
                } else {
                    &a.status
                };
                self.text_wrap(
                    hint,
                    lx,
                    cy + 286,
                    lw,
                    80,
                    12,
                    if a.status.is_empty() {
                        self.p.faint
                    } else {
                        self.p.text
                    },
                    400,
                );
            }
            AuthTab::Qr => {
                let qr_box = 224;
                let qx = cx + 36;
                let qy = cy + 104;
                if let Some(q) = &a.challenge {
                    let n = q.code.size();
                    let cell = (qr_box - 24) / n;
                    let draw = n * cell;
                    let ox = qx + (qr_box - draw) / 2;
                    let oy = qy + (qr_box - draw) / 2;
                    self.fill(qx, qy, qr_box, qr_box, 10, 0xFFFFFF);
                    for j in 0..n {
                        for i in 0..n {
                            if q.code.get_module(i, j) {
                                self.fill(ox + i * cell, oy + j * cell, cell, cell, 0, 0x000000);
                            }
                        }
                    }
                } else {
                    self.box_framed(qx, qy, qr_box, qr_box, 10, self.p.bg, self.p.border);
                    self.text_center(
                        if a.status.is_empty() {
                            "Загрузка…"
                        } else {
                            "QR-код"
                        },
                        qx,
                        qy,
                        qr_box,
                        qr_box,
                        14,
                        self.p.muted,
                        400,
                    );
                }

                let rx = qx + qr_box + 34;
                let rw = cx + AUTH_CARD_W - rx - 32;
                self.text("Вход по QR-коду", rx, qy + 4, rw, 34, 23, self.p.text, 700);
                self.text(
                    "1. Откройте приложение VK на телефоне",
                    rx,
                    qy + 50,
                    rw,
                    22,
                    13,
                    self.p.muted,
                    400,
                );
                self.text(
                    "2. Наведите камеру на код слева",
                    rx,
                    qy + 74,
                    rw,
                    22,
                    13,
                    self.p.muted,
                    400,
                );
                self.text(
                    "3. Подтвердите вход на этом ПК",
                    rx,
                    qy + 98,
                    rw,
                    22,
                    13,
                    self.p.muted,
                    400,
                );
                self.checkbox(
                    Action::Remember,
                    a.remember,
                    "Запомнить на этом ПК",
                    rx,
                    qy + 134,
                    rw,
                );
                self.btn(
                    Action::NewQr,
                    if a.challenge.is_none() {
                        "Показать QR"
                    } else {
                        "Обновить"
                    },
                    rx,
                    qy + 174,
                    136,
                    36,
                    true,
                );
                let note = if !a.status.is_empty() {
                    a.status.clone()
                } else if let Some(q) = &a.challenge {
                    format!("Код действует ещё {} с", q.remaining())
                } else {
                    String::new()
                };
                self.text_wrap(&note, rx, qy + 224, rw, 56, 12, self.p.muted, 400);
            }
        }
    }

    fn header(&mut self, a: &App) {
        let left = SIDEBAR_W + 28;
        let right = a.w - 24;
        let no_search = matches!(a.page, Page::Settings | Page::Stats);
        let header_h = if no_search { 96 } else { a.top() };
        self.fill(SIDEBAR_W, 0, a.w - SIDEBAR_W, header_h, 0, self.p.bg);

        let has_back = a.page.is_vk()
            && matches!(
                a.section,
                Section::Album { .. } | Section::FriendAudio { .. } | Section::Similar { .. }
            );

        let title = match a.page {
            Page::Settings => "Настройки".to_string(),
            Page::Stats => "Статистика".to_string(),
            Page::Local => "Медиатека".to_string(),
            Page::Liked => "Избранное".to_string(),
            Page::VkSearch => "Поиск VK".to_string(),
            _ => a.section.title().to_string(),
        };

        let mut tx = left;
        if has_back {
            self.icon_btn(Action::Back, "\u{e72b}", left - 4, 24, 34, 15, self.p.text);
            tx += 38;
        }
        let title_w = (right - tx - if no_search { 140 } else { 270 }).max(160);
        self.text(&title, tx, 20, title_w, 38, 26, self.p.text, 700);

        let subtitle = match a.page {
            Page::Settings => "Оформление, поведение и данные приложения".to_string(),
            Page::Stats => format!(
                "Локальная история прослушиваний · {}",
                stats::format_duration_human(a.stats.total_listen_secs)
            ),
            Page::Local => format!("Локальных треков: {}", a.shown.len()),
            Page::Liked => format!("В избранном: {}", a.shown.len()),
            Page::VkSearch => {
                if a.api.is_empty() {
                    "Найдите трек или исполнителя во ВКонтакте".into()
                } else if let Some(total) = a.total.filter(|&t| t > a.api.len()) {
                    format!("Найдено: {} из {total}", a.api.len())
                } else {
                    format!("Найдено: {}", a.api.len())
                }
            }
            _ => {
                if let Some(total) = a.total.filter(|&t| t > a.api.len()) {
                    if a.bg_loading {
                        format!("Загружено: {} из {total}…", a.api.len())
                    } else {
                        format!("Загружено: {} из {total}", a.api.len())
                    }
                } else if a.bg_loading {
                    format!("Загружено: {}…", a.api.len())
                } else {
                    format!("Загружено: {}", a.api.len())
                }
            }
        };
        self.text(&subtitle, tx, 58, title_w, 20, 12, self.p.muted, 400);

        if a.page == Page::Stats && (a.stats.total_plays > 0 || a.stats.total_listen_secs > 0) {
            self.btn(
                Action::ResetStats,
                "Сбросить",
                right - 104,
                30,
                104,
                32,
                false,
            );
        }

        if !no_search {
            let search_w = 248;
            let search_x = right - search_w;
            let search_y = 22;
            let bg = if a.search {
                self.p.surface_hi
            } else {
                self.p.surface
            };
            let stroke = if a.search {
                self.p.muted
            } else {
                self.p.border
            };
            self.box_framed(search_x, search_y, search_w, 34, 8, bg, stroke);
            self.icon("\u{e721}", search_x + 4, search_y + 1, 32, 13, self.p.muted);
            let hint = if a.page == Page::VkSearch {
                "Поиск в VK · Enter"
            } else {
                "Фильтр по списку"
            };
            let label = if a.query.is_empty() && !a.search {
                hint.to_string()
            } else {
                format!("{}{}", a.query, if a.search { "│" } else { "" })
            };
            self.text(
                &label,
                search_x + 36,
                search_y,
                search_w - 66,
                34,
                13,
                if a.search || !a.query.is_empty() {
                    self.p.text
                } else {
                    self.p.faint
                },
                400,
            );
            self.hit(Action::Search, search_x, search_y, search_w, 34);
            if !a.query.is_empty() {
                self.icon_btn(
                    Action::Clear,
                    "\u{e711}",
                    search_x + search_w - 30,
                    search_y + 3,
                    28,
                    11,
                    self.p.muted,
                );
            }

            let mut ax = left;
            if a.page.is_vk() {
                if !matches!(a.section, Section::Playlists | Section::Friends) && !a.api.is_empty()
                {
                    self.btn(Action::PlayAll, "Слушать", ax, 82, 98, 28, true);
                    ax += 108;
                }
                if a.section == Section::Playlists {
                    self.btn(
                        Action::OpenCreatePlaylist,
                        "Создать плейлист",
                        ax,
                        82,
                        152,
                        28,
                        true,
                    );
                    ax += 162;
                }
                if let Section::Album { owner, id, .. } = a.section {
                    if a.account.as_ref().is_some_and(|acc| acc.id == owner) {
                        self.btn(
                            Action::OpenRenamePlaylist(owner, id),
                            "Переименовать",
                            ax,
                            82,
                            126,
                            28,
                            false,
                        );
                        ax += 134;
                        self.btn(
                            Action::OpenDeletePlaylist(owner, id),
                            "Удалить",
                            ax,
                            82,
                            84,
                            28,
                            false,
                        );
                        ax += 92;
                    }
                }
                if a.page != Page::VkSearch || !a.query.trim().is_empty() {
                    self.btn(Action::Refresh, "Обновить", ax, 82, 94, 28, false);
                    ax += 104;
                }
            } else {
                self.btn(Action::Add, "Добавить файлы", ax, 82, 134, 28, true);
                ax += 144;
                if !a.shown.is_empty() {
                    self.btn(Action::Export, "Экспорт M3U", ax, 82, 114, 28, false);
                    ax += 124;
                }
            }
            if !a.status.is_empty() {
                self.text(
                    &a.status,
                    ax + 4,
                    82,
                    (right - ax - 12).max(120),
                    28,
                    12,
                    self.p.muted,
                    400,
                );
            }
        }
        self.hline(left, header_h - 1, right - left, self.p.border_soft);
    }

    fn settings_page(&mut self, a: &App) {
        let left = SIDEBAR_W + 28;
        let card_w = (a.w - left - 32).min(680);
        let mut y = 112 - a.settings_scroll;

        y = self.section_heading("АККАУНТ VK", left, y);
        self.box_framed(left, y, card_w, 72, 10, self.p.surface, self.p.border);
        if let Some(acc) = &a.account {
            let initial = acc
                .name
                .chars()
                .next()
                .map(|c| c.to_uppercase().to_string())
                .unwrap_or_else(|| "V".into());
            self.aa_circle(left + 16, y + 16, 40, self.p.surface_hi);
            if let Some(img) = a.images.get(&acc.photo).filter(|b| !b.is_empty()) {
                self.photo_circle(img, left + 16, y + 16, 40);
            } else {
                self.text_center(&initial, left + 16, y + 16, 40, 40, 16, self.p.text, 600);
            }
            self.text(
                &acc.name,
                left + 68,
                y + 15,
                card_w - 200,
                22,
                15,
                self.p.text,
                600,
            );
            let meta = format!(
                "ID {} · {}",
                acc.id,
                if a.saved {
                    "вход сохранён в Windows"
                } else {
                    "только эта сессия"
                }
            );
            self.text(
                &meta,
                left + 68,
                y + 37,
                card_w - 200,
                18,
                12,
                self.p.muted,
                400,
            );
            self.btn(
                Action::Logout,
                "Выйти",
                left + card_w - 108,
                y + 20,
                92,
                32,
                false,
            );
        } else {
            self.text(
                "Аккаунт не подключён",
                left + 18,
                y + 15,
                card_w - 160,
                22,
                14,
                self.p.text,
                600,
            );
            self.text(
                "Войдите через QR-код или логин и пароль",
                left + 18,
                y + 37,
                card_w - 160,
                18,
                12,
                self.p.muted,
                400,
            );
            self.btn(
                Action::Page(Page::VkMine),
                "Войти",
                left + card_w - 108,
                y + 20,
                92,
                32,
                true,
            );
        }
        y += 92;

        y = self.section_heading("ВНЕШНИЙ ВИД", left, y);
        self.box_framed(left, y, card_w, 152, 10, self.p.surface, self.p.border);
        self.text(
            "Тема оформления",
            left + 18,
            y + 16,
            200,
            28,
            14,
            self.p.text,
            500,
        );
        let mut tx = left + card_w - 336;
        for theme in [Theme::Graphite, Theme::Obsidian, Theme::Paper, Theme::Light] {
            let active = a.settings.theme == theme;
            self.btn(
                Action::SetTheme(theme),
                theme.title(),
                tx,
                y + 15,
                76,
                28,
                active,
            );
            tx += 81;
        }
        self.hline(left + 18, y + 54, card_w - 36, self.p.border_soft);
        self.settings_toggle_row(
            left,
            y + 56,
            card_w,
            "Компактный список треков",
            a.settings.compact_rows,
            Action::ToggleCompact,
        );
        self.hline(left + 18, y + 102, card_w - 36, self.p.border_soft);
        self.settings_toggle_row(
            left,
            y + 104,
            card_w,
            "Отмечать прослушанные треки",
            a.settings.highlight_played,
            Action::ToggleHighlightPlayed,
        );
        y += 172;

        y = self.section_heading("ВОСПРОИЗВЕДЕНИЕ И ПОВЕДЕНИЕ", left, y);
        self.box_framed(left, y, card_w, 480, 10, self.p.surface, self.p.border);
        self.text(
            "Шаг перемотки стрелками",
            left + 18,
            y + 13,
            280,
            28,
            14,
            self.p.text,
            500,
        );
        let step_label = format!("{} сек", a.settings.seek_step_secs);
        self.btn(
            Action::CycleSeekStep,
            &step_label,
            left + card_w - 102,
            y + 13,
            84,
            28,
            false,
        );
        self.hline(left + 18, y + 50, card_w - 36, self.p.border_soft);
        self.text(
            "Скорость воспроизведения",
            left + 18,
            y + 61,
            280,
            28,
            14,
            self.p.text,
            500,
        );
        let (sbx, sbw) = a.settings_speed_bar_rect();
        self.speed_progress_bar(a, Action::SpeedBarSettings, sbx, y + 61, sbw, 28);
        self.hline(left + 18, y + 98, card_w - 36, self.p.border_soft);
        self.settings_toggle_row(
            left,
            y + 100,
            card_w,
            "Нормализация громкости (ReplayGain)",
            a.settings.normalize_volume,
            Action::ToggleNormalize,
        );
        self.hline(left + 18, y + 146, card_w - 36, self.p.border_soft);
        self.settings_toggle_row(
            left,
            y + 148,
            card_w,
            "Трансляция текущего трека в статус VK",
            a.settings.vk_broadcast,
            Action::ToggleVkBroadcast,
        );
        self.hline(left + 18, y + 194, card_w - 36, self.p.border_soft);
        self.settings_toggle_row(
            left,
            y + 196,
            card_w,
            "Discord Rich Presence (статус в Discord)",
            a.settings.discord_rpc,
            Action::ToggleDiscordRpc,
        );
        self.hline(left + 18, y + 242, card_w - 36, self.p.border_soft);
        self.settings_toggle_row(
            left,
            y + 244,
            card_w,
            "Сворачивать в трей при закрытии окна",
            a.settings.hide_to_tray_on_close,
            Action::ToggleHideToTray,
        );
        self.hline(left + 18, y + 290, card_w - 36, self.p.border_soft);
        self.settings_toggle_row(
            left,
            y + 292,
            card_w,
            "Запускать вместе с Windows",
            a.settings.autostart,
            Action::ToggleAutostart,
        );
        self.hline(left + 18, y + 338, card_w - 36, self.p.border_soft);
        self.settings_toggle_row(
            left,
            y + 340,
            card_w,
            "Восстанавливать последний локальный трек",
            a.settings.restore_last_track,
            Action::ToggleRestoreLast,
        );
        self.hline(left + 18, y + 386, card_w - 36, self.p.border_soft);
        self.settings_toggle_row(
            left,
            y + 388,
            card_w,
            "Автосохранение треков в медиатеку",
            a.settings.auto_save_tracks,
            Action::ToggleAutoSave,
        );
        self.hline(left + 18, y + 434, card_w - 36, self.p.border_soft);
        self.settings_toggle_row(
            left,
            y + 436,
            card_w,
            "Автопроверка и установка обновлений",
            a.settings.auto_update,
            Action::ToggleAutoUpdate,
        );
        y += 500;

        y = self.section_heading("ДАННЫЕ И О ПРОГРАММЕ", left, y);
        self.box_framed(left, y, card_w, 168, 10, self.p.surface, self.p.border);
        let about = format!("VKA {}  ·  Rust / Win32 / GDI", env!("CARGO_PKG_VERSION"));
        self.text(&about, left + 18, y + 15, 300, 22, 14, self.p.text, 600);
        let info_line = if !a.update_status.is_empty() {
            &a.update_status
        } else if !a.status.is_empty() {
            &a.status
        } else {
            "Без браузера и WebView. Данные: %LOCALAPPDATA%\\VKA."
        };
        self.text(
            info_line,
            left + 18,
            y + 38,
            (card_w - 374).max(160),
            18,
            12,
            self.p.muted,
            400,
        );
        self.btn(
            Action::CheckUpdates,
            if a.update_busy {
                "Проверка…"
            } else {
                "Обновления"
            },
            left + card_w - 352,
            y + 20,
            106,
            32,
            false,
        );
        self.btn(
            Action::ClearCache,
            "Очистить кэш",
            left + card_w - 240,
            y + 20,
            110,
            32,
            false,
        );
        self.btn(
            Action::OpenDataFolder,
            "Папка данных",
            left + card_w - 124,
            y + 20,
            108,
            32,
            false,
        );
        self.hline(left + 18, y + 72, card_w - 36, self.p.border_soft);
        self.text(
            "Нравится VKA? Поставьте звёздочку на GitHub ★",
            left + 18,
            y + 83,
            card_w - 160,
            28,
            13,
            self.p.text,
            500,
        );
        self.btn(
            Action::OpenGithubRepo,
            "GitHub ★",
            left + card_w - 124,
            y + 82,
            108,
            28,
            true,
        );
        self.hline(left + 18, y + 120, card_w - 36, self.p.border_soft);
        self.text(
            "Нашли проблему? Оставьте issue на GitHub",
            left + 18,
            y + 131,
            card_w - 160,
            28,
            13,
            self.p.muted,
            400,
        );
        self.btn(
            Action::OpenGithubIssues,
            "Оставить issue",
            left + card_w - 134,
            y + 130,
            118,
            28,
            false,
        );

        let max_scroll = a.settings_max_scroll();
        if max_scroll > 0 {
            let track_y = 100;
            let track_h = (a.h - DECK_H - track_y - 8).max(40);
            let content_h = (track_h + max_scroll).max(1);
            let thumb_h = (track_h * track_h / content_h).max(28);
            let thumb_y = track_y + (track_h - thumb_h) * a.settings_scroll / max_scroll;
            let hot = self.hover == Some(Action::ScrollSettings)
                || a.dragging == Some(Action::ScrollSettings);
            let bar_w = if hot { 6 } else { 4 };
            self.fill(
                a.w - 4 - bar_w,
                thumb_y,
                bar_w,
                thumb_h,
                bar_w / 2,
                if hot { self.p.muted } else { self.p.faint },
            );
            self.hit(Action::ScrollSettings, a.w - 18, track_y, 18, track_h);
        }
    }

    fn section_heading(&self, label: &str, x: i32, y: i32) -> i32 {
        self.text(label, x + 2, y, 360, 18, 10, self.p.faint, 700);
        y + 24
    }

    fn settings_toggle_row(
        &mut self,
        left: i32,
        y: i32,
        card_w: i32,
        label: &str,
        on: bool,
        act: Action,
    ) {
        self.text(
            label,
            left + 18,
            y + 10,
            card_w - 90,
            26,
            14,
            self.p.text,
            400,
        );
        self.toggle(act, on, left + card_w - 58, y + 12);
    }

    fn tracks_list(&mut self, a: &App) {
        let left = SIDEBAR_W + 20;
        let width = a.w - left - 18;
        let rh = a.row_h();
        let art_sz = if a.settings.compact_rows { 32 } else { 38 };
        let art_off = (rh - art_sz) / 2;

        if a.library.tracks.is_empty() && a.page == Page::Local {
            let cy = (a.top() + a.h - DECK_H) / 2 - 40;
            self.text_center(
                "Медиатека пуста",
                SIDEBAR_W,
                cy,
                a.w - SIDEBAR_W,
                34,
                22,
                self.p.text,
                700,
            );
            self.text_center(
                "Перетащите аудиофайлы, папку или M3U сюда",
                SIDEBAR_W,
                cy + 36,
                a.w - SIDEBAR_W,
                24,
                14,
                self.p.muted,
                400,
            );
            let bx = SIDEBAR_W + (a.w - SIDEBAR_W - 170) / 2;
            self.btn(Action::Add, "Выбрать файлы", bx, cy + 74, 170, 36, true);
            return;
        }

        if a.busy && a.shown.is_empty() {
            for row in 0..a.rows().min(10) {
                let y = a.top() + row as i32 * rh + 4;
                let ax = left + 10;
                let ay = y + art_off - 2;
                let shift = (row as i32 % 3) * 38;
                let w1 = (width / 3 - shift).clamp(110, 290);
                let w2 = (width / 5 + (row as i32 % 2) * 32).clamp(80, 180);
                self.fill(ax, ay, art_sz, art_sz, 6, self.p.surface);
                let ty = y + (rh - 4 - 28) / 2;
                self.fill(ax + art_sz + 14, ty, w1, 11, 5, self.p.surface_hi);
                self.fill(ax + art_sz + 14, ty + 18, w2, 9, 4, self.p.surface);
                self.fill(
                    left + width - 64,
                    y + (rh - 14) / 2,
                    36,
                    9,
                    4,
                    self.p.surface,
                );
            }
            return;
        }

        if a.shown.is_empty() {
            let msg = if a.busy {
                "Загрузка…"
            } else if a.page == Page::Liked && a.query.is_empty() {
                "Отмечайте треки сердцем, чтобы они появились здесь"
            } else if a.page == Page::VkSearch && a.query.trim().is_empty() {
                "Введите запрос в поле поиска сверху и нажмите Enter"
            } else {
                "Ничего не найдено"
            };
            self.text_center(
                msg,
                SIDEBAR_W,
                a.top() + 36,
                a.w - SIDEBAR_W,
                48,
                15,
                self.p.muted,
                400,
            );
            return;
        }

        let list_total = a.list_total();
        for row in 0..a.rows() {
            let idx = a.offset + row;
            if idx >= list_total {
                break;
            }
            let y = a.top() + row as i32 * rh + 4;
            let ax = left + 10;
            let ay = y + art_off - 2;
            let Some(&i) = a.shown.get(idx) else {
                let shift = (row as i32 % 3) * 38;
                let w1 = (width / 3 - shift).clamp(110, 290);
                let w2 = (width / 5 + (row as i32 % 2) * 32).clamp(80, 180);
                self.fill(ax, ay, art_sz, art_sz, 6, self.p.surface);
                let ty = y + (rh - 4 - 28) / 2;
                self.fill(ax + art_sz + 14, ty, w1, 11, 5, self.p.surface_hi);
                self.fill(ax + art_sz + 14, ty + 18, w2, 9, 4, self.p.surface);
                self.fill(
                    left + width - 64,
                    y + (rh - 14) / 2,
                    36,
                    9,
                    4,
                    self.p.surface,
                );
                continue;
            };
            let Some(t) = a.visible_tracks().get(i) else {
                continue;
            };
            let selected = a.selected(i);
            let hot = self.hover == Some(Action::Play(i));
            let is_played = a.settings.highlight_played && a.played.contains(&t.path);

            if selected {
                self.fill(left, y, width, rh - 4, 8, self.p.row_active);
            } else if hot {
                self.fill(left, y, width, rh - 4, 8, self.p.surface);
            }
            self.hit(Action::Play(i), left, y, width, rh - 4);
            if let Some(b) = a
                .images
                .get(&t.art)
                .filter(|b| !b.is_empty() && !selected && !hot)
            {
                self.photo_rounded(b, ax, ay, art_sz, 6.0);
            } else if selected && a.playing {
                self.fill(ax, ay, art_sz, art_sz, 6, self.p.surface_hi);
                if hot {
                    self.icon("\u{e769}", ax, ay, art_sz, 13, self.p.text);
                } else {
                    let bx = ax + art_sz / 2 - 6;
                    let base = ay + art_sz / 2 + 6;
                    self.fill(bx, base - 9, 3, 9, 1, self.p.accent);
                    self.fill(bx + 5, base - 13, 3, 13, 1, self.p.accent);
                    self.fill(bx + 10, base - 6, 3, 6, 1, self.p.accent);
                }
            } else if selected || hot {
                self.fill(ax, ay, art_sz, art_sz, 6, self.p.surface_hi);
                self.icon("\u{e768}", ax, ay, art_sz, 13, self.p.text);
            } else {
                self.box_framed(
                    ax,
                    ay,
                    art_sz,
                    art_sz,
                    6,
                    self.p.surface,
                    self.p.border_soft,
                );
                self.text_center(
                    &(row + a.offset + 1).to_string(),
                    ax,
                    ay,
                    art_sz,
                    art_sz,
                    12,
                    self.p.faint,
                    400,
                );
            }

            let text_x = ax + art_sz + 14;
            let text_w = (width - art_sz - 200).max(120);
            let title_c = if selected {
                self.p.text
            } else if is_played {
                self.p.muted
            } else {
                self.p.text
            };
            let title_y = y + (rh - 4 - 36) / 2;
            self.title_with_subtitle(
                &t.title,
                &t.subtitle,
                text_x,
                title_y,
                text_w,
                20,
                14,
                title_c,
                if selected { 700 } else { 500 },
            );
            self.text(
                &t.artist,
                text_x,
                title_y + 18,
                text_w,
                18,
                12,
                self.p.muted,
                400,
            );

            if t.album.is_some() {
                self.text_right(
                    "Открыть  ›",
                    left + width - 110,
                    y,
                    96,
                    rh - 4,
                    12,
                    self.p.muted,
                    600,
                );
            } else if t.remote() && t.stream.is_empty() {
                self.text_right(
                    "Недоступно",
                    left + width - 120,
                    y,
                    104,
                    rh - 4,
                    12,
                    self.p.faint,
                    400,
                );
            } else {
                self.text_right(
                    &time(t.seconds as f64),
                    left + width - 146,
                    y,
                    52,
                    rh - 4,
                    12,
                    self.p.muted,
                    400,
                );
                if t.remote() {
                    if a.section != Section::Mine {
                        let added = a.added_vk.contains(&t.path);
                        self.icon_btn(
                            Action::AddVkTrack(i),
                            if added { "\u{e73e}" } else { "\u{e710}" },
                            left + width - 48,
                            y + (rh - 4 - 32) / 2,
                            32,
                            13,
                            if added { self.p.text } else { self.p.muted },
                        );
                    } else {
                        self.icon_btn(
                            Action::DeleteVkTrack(i),
                            "\u{e74d}",
                            left + width - 48,
                            y + (rh - 4 - 32) / 2,
                            32,
                            13,
                            self.p.faint,
                        );
                    }
                } else {
                    let liked = a.library.liked.contains(&t.path);
                    self.icon_btn(
                        Action::Like(i),
                        if liked { "\u{eb52}" } else { "\u{eb51}" },
                        left + width - 80,
                        y + (rh - 4 - 32) / 2,
                        32,
                        13,
                        if liked { self.p.text } else { self.p.faint },
                    );
                    self.icon_btn(
                        Action::Remove(i),
                        "\u{e711}",
                        left + width - 44,
                        y + (rh - 4 - 32) / 2,
                        32,
                        11,
                        self.p.faint,
                    );
                }
            }
        }

        if list_total > a.rows() {
            let track_y = a.top() + 4;
            let total_h = (a.rows() as i32 * rh).max(40);
            let max = list_total as i32;
            let thumb_h = (total_h * a.rows() as i32 / max).max(28);
            let max_off = (max - a.rows() as i32).max(1);
            let thumb_y = track_y + (total_h - thumb_h) * a.offset as i32 / max_off;
            let hot =
                self.hover == Some(Action::ScrollTrack) || a.dragging == Some(Action::ScrollTrack);
            let bar_w = if hot { 6 } else { 4 };
            self.fill(
                a.w - 4 - bar_w,
                thumb_y,
                bar_w,
                thumb_h,
                bar_w / 2,
                if hot { self.p.muted } else { self.p.faint },
            );
            self.hit(Action::ScrollTrack, a.w - 18, track_y, 18, total_h);
        }
    }

    fn stats_page(&mut self, a: &App) {
        let left = SIDEBAR_W + 28;
        let card_w = (a.w - left - 32).min(760);

        if a.stats.total_plays == 0 && a.stats.total_listen_secs == 0 {
            let cy = (96 + a.h - DECK_H) / 2 - 28;
            self.text_center(
                "Пока нет статистики",
                SIDEBAR_W,
                cy,
                a.w - SIDEBAR_W,
                32,
                20,
                self.p.text,
                700,
            );
            self.text_center(
                "Послушайте несколько треков — здесь появятся топ треков, артистов и история",
                SIDEBAR_W + 40,
                cy + 36,
                a.w - SIDEBAR_W - 80,
                24,
                13,
                self.p.muted,
                400,
            );
            return;
        }

        let mut y = 112 - a.stats_scroll;
        let top_artists = a.stats.top_artists(8);
        let fav_artist = top_artists
            .first()
            .map(|(n, _, _)| n.as_str())
            .unwrap_or("—");

        // 4 KPI summary cards
        let gap = 10;
        let kpi_w = (card_w - gap * 3) / 4;
        let kpis = [
            ("ПРОСЛУШИВАНИЙ", a.stats.total_plays.to_string()),
            (
                "ВРЕМЯ",
                stats::format_duration_human(a.stats.total_listen_secs),
            ),
            ("УНИКАЛЬНЫХ ТРЕКОВ", a.stats.tracks.len().to_string()),
            ("ЛЮБИМЫЙ АРТИСТ", fav_artist.to_string()),
        ];
        for (idx, (label, val)) in kpis.iter().enumerate() {
            let kx = left + idx as i32 * (kpi_w + gap);
            self.box_framed(kx, y, kpi_w, 74, 10, self.p.surface, self.p.border);
            self.text(
                label,
                kx + 14,
                y + 12,
                kpi_w - 28,
                16,
                10,
                self.p.faint,
                700,
            );
            self.text(val, kx + 14, y + 34, kpi_w - 28, 28, 17, self.p.text, 700);
        }
        y += 96;

        let top_tracks = a.stats.top_tracks(10);
        if !top_tracks.is_empty() {
            y = self.section_heading("ТОП ТРЕКОВ", left, y);
            let h = top_tracks.len() as i32 * 40 + 8;
            self.box_framed(left, y, card_w, h, 10, self.p.surface, self.p.border);
            let max_plays = top_tracks[0].plays.max(1) as f64;
            for (idx, st) in top_tracks.iter().enumerate() {
                let ry = y + 4 + idx as i32 * 40;
                if idx > 0 {
                    self.hline(left + 16, ry, card_w - 32, self.p.border_soft);
                }
                self.text_center(
                    &(idx + 1).to_string(),
                    left + 10,
                    ry + 4,
                    26,
                    32,
                    12,
                    self.p.faint,
                    600,
                );
                let label = format!("{} — {}", st.artist, st.title);
                self.text(
                    &label,
                    left + 40,
                    ry + 4,
                    card_w - 220,
                    32,
                    13,
                    self.p.text,
                    500,
                );
                let bar_x = left + card_w - 170;
                let bar_w = 92;
                let fill_w = ((st.plays as f64 / max_plays) * bar_w as f64)
                    .round()
                    .clamp(4.0, bar_w as f64) as i32;
                self.fill(bar_x, ry + 17, bar_w, 6, 3, self.p.surface_hi);
                self.fill(bar_x, ry + 17, fill_w, 6, 3, self.p.accent);
                self.text_right(
                    &format!("{}×", st.plays),
                    left + card_w - 72,
                    ry + 4,
                    56,
                    32,
                    12,
                    self.p.muted,
                    600,
                );
            }
            y += h + 22;
        }

        if !top_artists.is_empty() {
            y = self.section_heading("ТОП ИСПОЛНИТЕЛЕЙ", left, y);
            let h = top_artists.len() as i32 * 38 + 8;
            self.box_framed(left, y, card_w, h, 10, self.p.surface, self.p.border);
            let max_plays = top_artists[0].1;
            let max_secs = top_artists
                .iter()
                .map(|(_, _, s)| *s)
                .max()
                .unwrap_or(1)
                .max(1);
            for (idx, (artist, plays, secs)) in top_artists.iter().enumerate() {
                let ry = y + 4 + idx as i32 * 38;
                if idx > 0 {
                    self.hline(left + 16, ry, card_w - 32, self.p.border_soft);
                }
                self.text_center(
                    &(idx + 1).to_string(),
                    left + 10,
                    ry + 3,
                    26,
                    32,
                    12,
                    self.p.faint,
                    600,
                );
                self.text(
                    artist,
                    left + 40,
                    ry + 3,
                    card_w - 270,
                    32,
                    13,
                    self.p.text,
                    500,
                );
                let bar_x = left + card_w - 220;
                let bar_w = 88;
                let ratio = if max_plays > 0 {
                    *plays as f64 / max_plays as f64
                } else {
                    *secs as f64 / max_secs as f64
                };
                let fill_w = (ratio * bar_w as f64).round().clamp(4.0, bar_w as f64) as i32;
                self.fill(bar_x, ry + 16, bar_w, 6, 3, self.p.surface_hi);
                self.fill(bar_x, ry + 16, fill_w, 6, 3, self.p.accent);
                let meta = format!("{plays}× · {}", stats::format_duration_human(*secs));
                self.text_right(
                    &meta,
                    left + card_w - 126,
                    ry + 3,
                    110,
                    32,
                    11,
                    self.p.muted,
                    400,
                );
            }
            y += h + 22;
        }

        if !a.stats.recent.is_empty() {
            y = self.section_heading("НЕДАВНО ПРОСЛУШАННЫЕ", left, y);
            let count = a.stats.recent.len().min(15);
            let h = count as i32 * 36 + 8;
            self.box_framed(left, y, card_w, h, 10, self.p.surface, self.p.border);
            for (idx, r) in a.stats.recent.iter().take(count).enumerate() {
                let ry = y + 4 + idx as i32 * 36;
                if idx > 0 {
                    self.hline(left + 16, ry, card_w - 32, self.p.border_soft);
                }
                self.text(
                    &r.title,
                    left + 18,
                    ry + 2,
                    card_w / 2 - 20,
                    32,
                    13,
                    self.p.text,
                    500,
                );
                self.text_right(
                    &r.artist,
                    left + card_w / 2,
                    ry + 2,
                    card_w / 2 - 18,
                    32,
                    12,
                    self.p.muted,
                    400,
                );
            }
        }

        let max_scroll = a.stats_max_scroll();
        if max_scroll > 0 {
            let track_y = 100;
            let track_h = (a.h - DECK_H - track_y - 8).max(40);
            let content_h = (track_h + max_scroll).max(1);
            let thumb_h = (track_h * track_h / content_h).max(28);
            let thumb_y = track_y + (track_h - thumb_h) * a.stats_scroll / max_scroll;
            let hot =
                self.hover == Some(Action::ScrollStats) || a.dragging == Some(Action::ScrollStats);
            let bar_w = if hot { 6 } else { 4 };
            self.fill(
                a.w - 4 - bar_w,
                thumb_y,
                bar_w,
                thumb_h,
                bar_w / 2,
                if hot { self.p.muted } else { self.p.faint },
            );
            self.hit(Action::ScrollStats, a.w - 18, track_y, 18, track_h);
        }
    }

    fn lyrics_overlay(&mut self, a: &App) {
        let x = SIDEBAR_W;
        let w = a.w - SIDEBAR_W;
        let h = a.h - DECK_H;
        self.fill(x, 0, w, h, 0, self.p.bg);

        let left = x + 32;
        let right = a.w - 28;
        let heading = a
            .lyrics_data
            .as_ref()
            .map(|l| l.title.as_str())
            .or_else(|| a.track().map(|t| t.title.as_str()))
            .unwrap_or("Текст песни");
        let artist = a
            .lyrics_data
            .as_ref()
            .map(|l| l.artist.as_str())
            .or_else(|| a.track().map(|t| t.artist.as_str()))
            .unwrap_or("");
        self.text(
            heading,
            left,
            20,
            right - left - 180,
            34,
            22,
            self.p.text,
            700,
        );
        let sub = if let Some(l) = &a.lyrics_data {
            format!("{artist}  ·  {}", l.source)
        } else {
            artist.to_string()
        };
        self.text(
            &sub,
            left,
            54,
            right - left - 180,
            20,
            12,
            self.p.muted,
            400,
        );
        if a.account.is_some()
            && a.track()
                .is_some_and(|t| crate::vk::parse_vk_ids(&t.path).is_some())
        {
            self.btn(
                Action::SimilarCurrent,
                "Похожие",
                right - 134,
                26,
                90,
                30,
                false,
            );
        }
        self.icon_btn(
            Action::ToggleLyrics,
            "\u{e711}",
            right - 34,
            24,
            34,
            13,
            self.p.muted,
        );
        self.hline(left, 86, right - left, self.p.border_soft);

        if a.lyrics_loading {
            self.text_center(
                "Ищу текст песни…",
                x,
                h / 2 - 20,
                w,
                32,
                15,
                self.p.muted,
                400,
            );
            return;
        }
        if !a.lyrics_error.is_empty() {
            self.text_center(
                &a.lyrics_error,
                x + 32,
                h / 2 - 20,
                w - 64,
                32,
                15,
                self.p.muted,
                400,
            );
            return;
        }
        let Some(l) = &a.lyrics_data else {
            return;
        };

        let same_track = a.track().is_some_and(|t| t.path == l.track_path);
        let active_idx = if l.synced && same_track {
            lyrics::active_line(&l.lines, a.pos)
        } else {
            None
        };

        let view_y = 92;
        let view_h = (h - view_y - 10).max(40);
        let scroll = if let (Some(idx), true) = (active_idx, a.lyrics_scroll == 0) {
            (idx as i32 * 32 - view_h / 2 + 32).clamp(0, a.lyrics_max_scroll())
        } else {
            a.lyrics_scroll
        };

        self.set_clip(x, view_y, w, view_h);
        let mut ly = view_y + 18 - scroll;
        for (idx, line) in l.lines.iter().enumerate() {
            if ly + 36 >= view_y && ly <= view_y + view_h {
                let is_active = active_idx == Some(idx);
                let text = if line.text.is_empty() {
                    "·"
                } else {
                    line.text.as_str()
                };
                self.text(
                    text,
                    left,
                    ly,
                    right - left - 18,
                    30,
                    if is_active { 18 } else { 15 },
                    if is_active {
                        self.p.text
                    } else if active_idx.is_some() {
                        self.p.muted
                    } else {
                        self.p.text
                    },
                    if is_active { 700 } else { 400 },
                );
            }
            ly += 32;
        }
        self.reset_clip(a.w, a.h);

        let max_scroll = a.lyrics_max_scroll();
        if max_scroll > 0 {
            let track_h = view_h.max(40);
            let content_h = (track_h + max_scroll).max(1);
            let thumb_h = (track_h * track_h / content_h).max(28);
            let thumb_y = view_y + (track_h - thumb_h) * scroll / max_scroll;
            let hot = self.hover == Some(Action::ScrollLyrics)
                || a.dragging == Some(Action::ScrollLyrics);
            let bar_w = if hot { 6 } else { 4 };
            self.fill(
                a.w - 4 - bar_w,
                thumb_y,
                bar_w,
                thumb_h,
                bar_w / 2,
                if hot { self.p.muted } else { self.p.faint },
            );
            self.hit(Action::ScrollLyrics, a.w - 18, view_y, 18, track_h);
        }
    }

    fn modal_overlay(&mut self, a: &App) {
        if a.modal == Modal::None {
            return;
        }
        let dim_a = if self.p.is_light { 0.30 } else { 0.48 };
        self.dim_rect(0, 0, a.w, a.h, 0x000000, dim_a);
        let (mx, my) = crate::auth::modal_origin(a.w, a.h);
        self.box_framed(mx, my, MODAL_W, MODAL_H, 12, self.p.surface, self.p.border);

        match &a.modal {
            Modal::None => {}
            Modal::CreatePlaylist => {
                self.text(
                    "Новый плейлист",
                    mx + 24,
                    my + 20,
                    MODAL_W - 48,
                    28,
                    18,
                    self.p.text,
                    700,
                );
                self.text(
                    "Название плейлиста в VK:",
                    mx + 24,
                    my + 50,
                    MODAL_W - 48,
                    20,
                    12,
                    self.p.muted,
                    400,
                );
                self.box_framed(
                    mx + 24,
                    my + 74,
                    MODAL_W - 48,
                    38,
                    8,
                    self.p.surface_hi,
                    self.p.border,
                );
                self.btn(
                    Action::ModalCancel,
                    "Отмена",
                    mx + MODAL_W - 226,
                    my + 132,
                    96,
                    34,
                    false,
                );
                self.btn(
                    Action::ModalConfirm,
                    "Создать",
                    mx + MODAL_W - 122,
                    my + 132,
                    98,
                    34,
                    true,
                );
            }
            Modal::RenamePlaylist { .. } => {
                self.text(
                    "Переименовать плейлист",
                    mx + 24,
                    my + 20,
                    MODAL_W - 48,
                    28,
                    18,
                    self.p.text,
                    700,
                );
                self.text(
                    "Новое название:",
                    mx + 24,
                    my + 50,
                    MODAL_W - 48,
                    20,
                    12,
                    self.p.muted,
                    400,
                );
                self.box_framed(
                    mx + 24,
                    my + 74,
                    MODAL_W - 48,
                    38,
                    8,
                    self.p.surface_hi,
                    self.p.border,
                );
                self.btn(
                    Action::ModalCancel,
                    "Отмена",
                    mx + MODAL_W - 236,
                    my + 132,
                    96,
                    34,
                    false,
                );
                self.btn(
                    Action::ModalConfirm,
                    "Сохранить",
                    mx + MODAL_W - 132,
                    my + 132,
                    108,
                    34,
                    true,
                );
            }
            Modal::ConfirmDeletePlaylist { name, .. } => {
                self.text(
                    "Удалить плейлист?",
                    mx + 24,
                    my + 22,
                    MODAL_W - 48,
                    28,
                    18,
                    self.p.text,
                    700,
                );
                let msg =
                    format!("Плейлист «{name}» будет удалён из VK. Это действие нельзя отменить.");
                self.text_wrap(
                    &msg,
                    mx + 24,
                    my + 60,
                    MODAL_W - 48,
                    54,
                    13,
                    self.p.muted,
                    400,
                );
                self.btn(
                    Action::ModalCancel,
                    "Отмена",
                    mx + MODAL_W - 226,
                    my + 132,
                    96,
                    34,
                    false,
                );
                self.btn(
                    Action::ModalConfirm,
                    "Удалить",
                    mx + MODAL_W - 122,
                    my + 132,
                    98,
                    34,
                    true,
                );
            }
        }
    }

    fn speed_progress_bar(&mut self, a: &App, act: Action, x: i32, y: i32, w: i32, h: i32) {
        let dragging = a.dragging == Some(act);
        let hot = self.hover == Some(act) || dragging;
        let rate = a.displayed_speed();
        let ratio = settings::rate_ratio(rate);
        let non_default = (rate - 1.0).abs() > 0.01;

        self.box_framed(
            x,
            y,
            w,
            h,
            7,
            self.p.surface,
            if hot { self.p.muted } else { self.p.border },
        );

        let inner_w = (w - 2).max(1);
        let fill_w = (ratio * inner_w as f64).round() as i32;
        if fill_w > 0 {
            let fill_alpha = if self.p.is_light {
                if dragging {
                    0.28
                } else if non_default || hot {
                    0.20
                } else {
                    0.13
                }
            } else if dragging {
                0.22
            } else if non_default || hot {
                0.15
            } else {
                0.10
            };
            let fill_c = blend_px(self.p.surface, self.p.accent, fill_alpha);
            self.fill(x + 1, y + 1, fill_w.min(inner_w), h - 2, 6, fill_c);
        }

        // Subtle marker at 1.0x position (3/7 of bar)
        let norm_x = x + 1 + (settings::rate_ratio(1.0) * inner_w as f64).round() as i32;
        self.vline(norm_x, y + h - 5, 3, self.p.faint);

        // Crisp drag edge indicator when hovered or dragging
        if hot {
            let edge_x = (x + 1 + fill_w).clamp(x + 2, x + w - 3);
            self.fill(edge_x - 1, y + 3, 2, h - 6, 1, self.p.accent);
        }

        let lbl = settings::format_rate(rate);
        self.text_center(
            &lbl,
            x,
            y,
            w,
            h,
            12,
            if hot || non_default {
                self.p.text
            } else {
                self.p.muted
            },
            600,
        );
        self.hit(act, x, y, w, h);
    }

    fn deck(&mut self, a: &App) {
        let y = a.h - DECK_H;
        self.fill(0, y, a.w, DECK_H, 0, self.p.sidebar);
        self.hline(0, y, a.w, self.p.border);

        let art_x = 18;
        let art_y = y + 16;
        let art_sz = 56;
        if let Some(data) = a
            .cover
            .as_ref()
            .or_else(|| a.track().and_then(|t| a.images.get(&t.art)))
            .filter(|b| !b.is_empty())
        {
            self.photo_rounded(data, art_x, art_y, art_sz, 8.0);
        } else {
            self.draw_app_icon(art_x, art_y, art_sz);
        }

        let t = a.track();
        let (bar_x, bar_w) = a.seek_bar_rect();
        let info_w = (bar_x - 142).max(80);
        self.title_with_subtitle(
            t.map(|t| t.title.as_str()).unwrap_or("Ничего не играет"),
            t.map(|t| t.subtitle.as_str()).unwrap_or(""),
            86,
            y + 24,
            info_w,
            22,
            14,
            self.p.text,
            600,
        );
        self.text(
            t.map(|t| t.artist.as_str()).unwrap_or("VKA · VKAudio"),
            86,
            y + 46,
            info_w,
            18,
            12,
            self.p.muted,
            400,
        );

        let cx = bar_x + bar_w / 2;
        self.icon_btn(
            Action::Shuffle,
            "\u{e8b1}",
            cx - 118,
            y + 15,
            32,
            14,
            if a.order.is_shuffled() {
                self.p.text
            } else {
                self.p.faint
            },
        );
        self.icon_btn(
            Action::Prev,
            "\u{e892}",
            cx - 72,
            y + 13,
            36,
            16,
            self.p.text,
        );
        let play_hot = self.hover == Some(Action::Toggle);
        self.aa_circle(
            cx - 20,
            y + 11,
            40,
            if play_hot { self.p.text } else { self.p.accent },
        );
        self.icon(
            if a.playing { "\u{e769}" } else { "\u{e768}" },
            cx - 20,
            y + 11,
            40,
            17,
            self.p.accent_fg,
        );
        self.hit(Action::Toggle, cx - 20, y + 11, 40, 40);
        self.icon_btn(
            Action::Next,
            "\u{e893}",
            cx + 36,
            y + 13,
            36,
            16,
            self.p.text,
        );
        self.icon_btn(
            Action::Repeat,
            if a.order.repeat() == RepeatMode::One {
                "\u{e8ed}"
            } else {
                "\u{e8ee}"
            },
            cx + 86,
            y + 15,
            32,
            14,
            if a.order.repeat() != RepeatMode::Off {
                self.p.text
            } else {
                self.p.faint
            },
        );

        let by = y + 63;
        self.text_right(
            &time(a.pos),
            bar_x - 48,
            by - 7,
            40,
            18,
            11,
            self.p.muted,
            400,
        );
        let ratio = if a.duration > 0.0 {
            (a.pos / a.duration).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let fill_w = (ratio * bar_w as f64) as i32;
        self.fill(bar_x, by, bar_w, 3, 2, self.p.border);
        if fill_w > 0 {
            self.fill(bar_x, by, fill_w, 3, 2, self.p.accent);
        }
        if self.hover == Some(Action::Seek) || a.duration > 0.0 {
            self.aa_circle(bar_x + fill_w - 5, by - 3, 10, self.p.text);
        }
        self.hit(Action::Seek, bar_x, by - 9, bar_w, 22);
        self.text(
            &time(a.duration),
            bar_x + bar_w + 8,
            by - 7,
            44,
            18,
            11,
            self.p.muted,
            400,
        );

        let (vx, vw) = a.vol_bar_rect();
        let (sx, sw) = a.speed_bar_rect();
        if a.account.is_some() {
            self.icon_btn(
                Action::ToggleVkBroadcast,
                "\u{e93e}",
                sx - 66,
                y + 28,
                30,
                14,
                if a.settings.vk_broadcast {
                    self.p.text
                } else {
                    self.p.faint
                },
            );
        }
        self.icon_btn(
            Action::ToggleLyrics,
            "\u{e8a5}",
            sx - 34,
            y + 28,
            30,
            14,
            if a.lyrics_open {
                self.p.text
            } else {
                self.p.muted
            },
        );
        self.speed_progress_bar(a, Action::SpeedBar, sx, y + 30, sw, 26);

        self.icon_btn(
            Action::Mute,
            if a.volume == 0 {
                "\u{e74f}"
            } else if a.volume < 40 {
                "\u{e993}"
            } else {
                "\u{e767}"
            },
            vx - 32,
            y + 28,
            30,
            15,
            self.p.muted,
        );
        let vy = y + 43;
        let vfill = (a.volume as f64 / 100.0 * vw as f64) as i32;
        self.fill(vx, vy, vw, 3, 2, self.p.border);
        if vfill > 0 {
            self.fill(vx, vy, vfill, 3, 2, self.p.accent);
        }
        if self.hover == Some(Action::Volume) {
            self.aa_circle(vx + vfill - 5, vy - 3, 10, self.p.text);
        }
        self.hit(Action::Volume, vx, vy - 9, vw, 22);
        self.text_right(
            &format!("{}%", a.volume),
            vx + vw + 4,
            y + 34,
            38,
            20,
            11,
            self.p.muted,
            400,
        );
    }

    fn content(&mut self, a: &App) {
        self.fill(0, 0, a.w, a.h, 0, self.p.bg);
        if a.lyrics_open {
            self.sidebar(a);
            self.lyrics_overlay(a);
        } else if a.page.is_vk() && a.account.is_none() {
            self.sidebar(a);
            self.auth_view(a);
        } else if a.page == Page::Settings {
            self.set_clip(SIDEBAR_W, 96, a.w - SIDEBAR_W, (a.h - DECK_H - 96).max(0));
            self.settings_page(a);
            self.reset_clip(a.w, a.h);
            self.header(a);
            self.sidebar(a);
        } else if a.page == Page::Stats {
            self.set_clip(SIDEBAR_W, 96, a.w - SIDEBAR_W, (a.h - DECK_H - 96).max(0));
            self.stats_page(a);
            self.reset_clip(a.w, a.h);
            self.header(a);
            self.sidebar(a);
        } else {
            self.sidebar(a);
            self.header(a);
            self.tracks_list(a);
        }
        self.deck(a);
        if a.modal != Modal::None {
            self.hits.clear();
            self.modal_overlay(a);
        }
    }
}

pub fn paint(a: &mut App, dc: HDC) {
    unsafe {
        let pw = a.px(a.w).max(1);
        let ph = a.px(a.h).max(1);
        let mut info: BITMAPINFO = std::mem::zeroed();
        info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = pw;
        info.bmiHeader.biHeight = -ph;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        info.bmiHeader.biCompression = BI_RGB;
        let mut bits: *mut std::ffi::c_void = null_mut();
        let buf = CreateCompatibleDC(dc);
        let bmp = CreateDIBSection(buf, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if bmp.is_null() || bits.is_null() {
            DeleteDC(buf);
            return;
        }
        let old = SelectObject(buf, bmp);
        SetBkMode(buf, TRANSPARENT as i32);
        SetMapMode(buf, MM_TEXT);
        let mut c = Canvas {
            dc: buf,
            pixels: bits.cast::<u32>(),
            pw,
            ph,
            scale: a.scale,
            clip: RECT {
                left: 0,
                top: 0,
                right: pw,
                bottom: ph,
            },
            clip_logical: RECT {
                left: 0,
                top: 0,
                right: a.w,
                bottom: a.h,
            },
            p: a.settings.theme.palette(),
            hits: vec![],
            hover: a.hover,
        };
        c.content(a);
        a.hits = c.hits;
        GdiFlush();
        BitBlt(dc, 0, 0, pw, ph, buf, 0, 0, SRCCOPY);
        SelectObject(buf, old);
        DeleteObject(bmp);
        DeleteDC(buf);
    }
}

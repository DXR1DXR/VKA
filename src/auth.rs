use crate::{
    app::{AuthStage, AuthTab},
    *,
};
use windows_sys::Win32::Security::Credentials::*;

const NAME: &str = "VKA/Audio/User";

pub const SIDEBAR_W: i32 = 224;
pub const DECK_H: i32 = 88;
pub const AUTH_CARD_W: i32 = 640;
pub const AUTH_CARD_H: i32 = 430;

pub fn auth_card_origin(w: i32, h: i32) -> (i32, i32) {
    let area_w = (w - SIDEBAR_W).max(AUTH_CARD_W + 32);
    let area_h = (h - DECK_H).max(AUTH_CARD_H + 32);
    (
        SIDEBAR_W + (area_w - AUTH_CARD_W) / 2,
        (area_h - AUTH_CARD_H) / 2,
    )
}

pub fn stored() -> Option<(String, Option<i64>)> {
    unsafe {
        let mut ptr = null_mut();
        if CredReadW(wide(NAME).as_ptr(), CRED_TYPE_GENERIC, 0, &mut ptr) == 0 || ptr.is_null() {
            return None;
        }
        let c = &*ptr;
        let token = if c.CredentialBlob.is_null() || c.CredentialBlobSize > 2048 {
            None
        } else {
            let bytes = std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize);
            std::str::from_utf8(bytes)
                .ok()
                .filter(|s| vk::valid_token(s))
                .map(String::from)
        };
        let uid = if !c.UserName.is_null() {
            let mut len = 0usize;
            while len < 64 && *c.UserName.add(len) != 0 {
                len += 1;
            }
            let s = String::from_utf16_lossy(std::slice::from_raw_parts(c.UserName, len));
            s.trim().parse::<i64>().ok().filter(|&x| x > 0)
        } else {
            None
        };
        CredFree(ptr.cast());
        token.map(|t| (t, uid))
    }
}

pub fn remember(a: &vk::Account) -> bool {
    unsafe {
        let mut target = wide(NAME);
        let mut user = wide(&a.id.to_string());
        let mut c: CREDENTIALW = zeroed();
        c.Type = CRED_TYPE_GENERIC;
        c.Persist = CRED_PERSIST_LOCAL_MACHINE;
        c.TargetName = target.as_mut_ptr();
        c.UserName = user.as_mut_ptr();
        c.CredentialBlob = a.token.as_ptr().cast_mut();
        c.CredentialBlobSize = a.token.len() as u32;
        CredWriteW(&c, 0) != 0
    }
}

pub fn forget() -> bool {
    unsafe {
        CredDeleteW(wide(NAME).as_ptr(), CRED_TYPE_GENERIC, 0) != 0
            || GetLastError() == ERROR_NOT_FOUND
    }
}

pub fn create_edit(h: HWND, password: bool, scale: f64) -> HWND {
    unsafe {
        let mut style = WS_CHILD | WS_TABSTOP | ES_AUTOHSCROLL as u32;
        if password {
            style |= ES_PASSWORD as u32;
        }
        let e = CreateWindowExW(
            0,
            wide("EDIT").as_ptr(),
            null(),
            style,
            0,
            0,
            0,
            0,
            h,
            null_mut(),
            GetModuleHandleW(null()),
            null(),
        );
        if !e.is_null() {
            SendMessageW(e, 0x00C5, 2048, 0);
            update_font(e, scale);
            SendMessageW(e, 0x00D3, 3, 0);
        }
        e
    }
}

pub fn update_font(e: HWND, scale: f64) {
    if e.is_null() {
        return;
    }
    unsafe {
        let size = (15.0 * scale).round() as i32;
        let f = CreateFontW(
            -size,
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            1,
            0,
            0,
            5,
            0,
            wide("Segoe UI").as_ptr(),
        );
        if !f.is_null() {
            SendMessageW(e, WM_SETFONT, f as usize, 1);
        }
    }
}

pub fn clear(e: HWND) {
    if e.is_null() {
        return;
    }
    unsafe {
        SetWindowTextW(e, wide("").as_ptr());
        SendMessageW(e, 0x00CD, 0, 0);
    }
}

pub fn read(e: HWND) -> String {
    if e.is_null() {
        return String::new();
    }
    unsafe {
        let mut buf = [0u16; 2049];
        let len = GetWindowTextW(e, buf.as_mut_ptr(), 2049).max(0) as usize;
        let value = String::from_utf16_lossy(&buf[..len]).trim().to_string();
        buf.fill(0);
        clear(e);
        value
    }
}

fn place(e: HWND, a: &App, x: i32, y: i32, w: i32, h: i32) {
    unsafe {
        MoveWindow(e, a.px(x), a.px(y), a.px(w), a.px(h), 1);
        ShowWindow(e, SW_SHOWNA);
    }
}

fn hide(e: HWND) {
    unsafe {
        if !e.is_null() && IsWindowVisible(e) != 0 {
            clear(e);
            ShowWindow(e, SW_HIDE);
        }
    }
}

pub fn focus(e: HWND) {
    if e.is_null() {
        return;
    }
    unsafe {
        ShowWindow(e, SW_SHOW);
        SetFocus(e);
        SendMessageW(e, 0x00B1, usize::MAX, -1);
    }
}

pub fn layout(a: &App) {
    let show_auth = a.page.is_vk() && a.account.is_none();
    if !show_auth {
        hide(a.edit_primary);
        hide(a.edit_secret);
        return;
    }
    let (cx, cy) = auth_card_origin(a.w, a.h);
    let box_x = cx + 44;
    let box_w = AUTH_CARD_W - 88;
    let inner_x = box_x + 12;
    let inner_w = box_w - 24;
    match (&a.auth_stage, a.auth_tab) {
        (AuthStage::Normal, AuthTab::Phone) => {
            if !a.edit_primary.is_null() {
                place(a.edit_primary, a, inner_x, cy + 166 + 9, inner_w, 20);
            }
            hide(a.edit_secret);
        }
        (AuthStage::QrCode, _)
        | (AuthStage::OtpCode { .. }, _)
        | (AuthStage::TwoFactor { .. }, _) => {
            if !a.edit_primary.is_null() {
                place(a.edit_primary, a, inner_x, cy + 168 + 9, inner_w, 20);
            }
            hide(a.edit_secret);
        }
        (AuthStage::Captcha { .. }, _) => {
            if !a.edit_primary.is_null() {
                place(a.edit_primary, a, inner_x, cy + 236 + 9, inner_w, 20);
            }
            hide(a.edit_secret);
        }
        (AuthStage::PasswordInput { .. }, _) => {
            hide(a.edit_primary);
            if !a.edit_secret.is_null() {
                place(a.edit_secret, a, inner_x, cy + 168 + 9, inner_w, 20);
            }
        }
        (AuthStage::Methods(_), _) | (AuthStage::Normal, AuthTab::Qr) => {
            hide(a.edit_primary);
            hide(a.edit_secret);
        }
    }
}

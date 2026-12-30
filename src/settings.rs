use serde::{Deserialize, Serialize};
use std::{fs, io, os::windows::process::CommandExt, process::Command};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Theme {
    #[default]
    Graphite,
    Obsidian,
    Paper,
    Light,
}

#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub bg: u32,
    pub sidebar: u32,
    pub surface: u32,
    pub surface_hi: u32,
    pub row_active: u32,
    pub border: u32,
    pub border_soft: u32,
    pub text: u32,
    pub muted: u32,
    pub faint: u32,
    pub accent: u32,
    pub accent_fg: u32,
    pub is_light: bool,
}

impl Theme {
    pub fn title(self) -> &'static str {
        match self {
            Self::Graphite => "Графит",
            Self::Obsidian => "Обсидиан",
            Self::Paper => "Пепел",
            Self::Light => "Светлая",
        }
    }

    pub fn palette(self) -> Palette {
        match self {
            Self::Graphite => Palette {
                bg: 0x111111,
                sidebar: 0x0C0C0C,
                surface: 0x181818,
                surface_hi: 0x222222,
                row_active: 0x262626,
                border: 0x272727,
                border_soft: 0x1E1E1E,
                text: 0xF2F2F2,
                muted: 0x9A9A9A,
                faint: 0x5E5E5E,
                accent: 0xEBEBEB,
                accent_fg: 0x111111,
                is_light: false,
            },
            Self::Obsidian => Palette {
                bg: 0x080808,
                sidebar: 0x040404,
                surface: 0x111111,
                surface_hi: 0x1B1B1B,
                row_active: 0x202020,
                border: 0x222222,
                border_soft: 0x161616,
                text: 0xF5F5F5,
                muted: 0x969696,
                faint: 0x585858,
                accent: 0xF5F5F5,
                accent_fg: 0x080808,
                is_light: false,
            },
            Self::Paper => Palette {
                bg: 0x232325,
                sidebar: 0x1C1C1E,
                surface: 0x2B2B2E,
                surface_hi: 0x353538,
                row_active: 0x3C3C40,
                border: 0x424246,
                border_soft: 0x333336,
                text: 0xEDEDEF,
                muted: 0xA6A6AA,
                faint: 0x757579,
                accent: 0xE5E5E7,
                accent_fg: 0x1C1C1E,
                is_light: false,
            },
            Self::Light => Palette {
                bg: 0xF5F5F7,
                sidebar: 0xEBEBEF,
                surface: 0xFFFFFF,
                surface_hi: 0xE6E6EC,
                row_active: 0xDCDCE4,
                border: 0xD0D0D8,
                border_soft: 0xE2E2E8,
                text: 0x161618,
                muted: 0x5C5C64,
                faint: 0x8A8A94,
                accent: 0x1A1A1D,
                accent_fg: 0xF8F8FA,
                is_light: true,
            },
        }
    }
}

pub const PLAYBACK_RATES: [f64; 8] = [0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0];

pub fn snap_rate(ratio: f64) -> f64 {
    let idx = (ratio.clamp(0.0, 1.0) * (PLAYBACK_RATES.len() - 1) as f64).round() as usize;
    PLAYBACK_RATES[idx.min(PLAYBACK_RATES.len() - 1)]
}

pub fn rate_ratio(rate: f64) -> f64 {
    ((rate - 0.25) / 1.75).clamp(0.0, 1.0)
}

pub fn format_rate(rate: f64) -> String {
    let q = (rate * 4.0).round() as i32;
    match q {
        1 => "0.25×".into(),
        2 => "0.5×".into(),
        3 => "0.75×".into(),
        4 => "1×".into(),
        5 => "1.25×".into(),
        6 => "1.5×".into(),
        7 => "1.75×".into(),
        8 => "2×".into(),
        _ => format!("{rate:.2}×"),
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: Theme,
    pub compact_rows: bool,
    pub hide_to_tray_on_close: bool,
    pub autostart: bool,
    pub seek_step_secs: u32,
    pub highlight_played: bool,
    pub restore_last_track: bool,
    pub auto_save_tracks: bool,
    pub auto_update: bool,
    pub normalize_volume: bool,
    pub vk_broadcast: bool,
    pub discord_rpc: bool,
    pub discord_client_id: String,
    pub playback_rate: f64,
    pub device_id: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: Theme::Graphite,
            compact_rows: false,
            hide_to_tray_on_close: false,
            autostart: false,
            seek_step_secs: 5,
            highlight_played: true,
            restore_last_track: true,
            auto_save_tracks: false,
            auto_update: true,
            normalize_volume: false,
            vk_broadcast: false,
            discord_rpc: true,
            discord_client_id: String::new(),
            playback_rate: 1.0,
            device_id: String::new(),
        }
    }
}

pub fn generate_device_id() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos() as u64;
    let pid = std::process::id() as u64;
    let mut x = nanos ^ pid.rotate_left(17) ^ 0x9E37_79B9_7F4A_7C15;
    x ^= x >> 30;
    x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 31;
    format!("{x:016x}")
}

impl Settings {
    pub fn load() -> Self {
        let path = crate::library::home().join("settings.json");
        let mut s: Self = fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        if !matches!(s.seek_step_secs, 5 | 10 | 15) {
            s.seek_step_secs = 5;
        }
        if !PLAYBACK_RATES
            .iter()
            .any(|&r| (r - s.playback_rate).abs() < 0.01)
        {
            s.playback_rate = 1.0;
        }
        if s.device_id.len() < 8 {
            s.device_id = generate_device_id();
            let _ = s.save();
        }
        s
    }

    pub fn save(&self) -> io::Result<()> {
        let dir = crate::library::home();
        fs::create_dir_all(&dir)?;
        let tmp = dir.join(format!("settings.{}.tmp", std::process::id()));
        fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        fs::rename(tmp, dir.join("settings.json"))
    }
}

pub fn open_data_folder() {
    let dir = crate::library::home();
    let _ = fs::create_dir_all(&dir);
    let _ = Command::new("explorer.exe").arg(dir).spawn();
}

pub fn open_url(url: &str) {
    if url.starts_with("https://github.com/DXR1DXR/VKA") {
        let _ = Command::new("explorer.exe").arg(url).spawn();
    }
}

pub fn reveal_in_explorer(path: &str) {
    if std::path::Path::new(path).exists() {
        let _ = Command::new("explorer.exe")
            .args(["/select,", path])
            .spawn();
    }
}

pub fn apply_autostart(enabled: bool) -> bool {
    let key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
    if enabled {
        let Ok(exe) = std::env::current_exe() else {
            return false;
        };
        let value = format!("\"{}\"", exe.to_string_lossy());
        Command::new("reg.exe")
            .args(["add", key, "/v", "VKA", "/t", "REG_SZ", "/d", &value, "/f"])
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .is_ok_and(|s| s.success())
    } else {
        Command::new("reg.exe")
            .args(["delete", key, "/v", "VKA", "/f"])
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_roundtrip() {
        let mut s = Settings::default();
        assert_eq!(s.theme, Theme::Graphite);
        assert_eq!(s.seek_step_secs, 5);
        assert!(s.highlight_played);
        assert!(s.restore_last_track);
        assert!(!s.compact_rows);
        assert!(!s.hide_to_tray_on_close);
        assert!(!s.autostart);
        assert!(!s.auto_save_tracks);
        assert!(s.auto_update);
        s.theme = Theme::Paper;
        s.seek_step_secs = 15;
        s.compact_rows = true;
        s.auto_save_tracks = true;
        s.auto_update = false;
        s.device_id = generate_device_id();
        let json = serde_json::to_string(&s).unwrap();
        let back: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(back.theme, Theme::Paper);
        assert_eq!(back.seek_step_secs, 15);
        assert!(back.compact_rows);
        assert!(back.auto_save_tracks);
        assert!(!back.auto_update);
        assert_eq!(back.device_id.len(), 16);
        assert!(back.device_id.chars().all(|c| c.is_ascii_hexdigit()));
    }
}

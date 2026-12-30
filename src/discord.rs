use serde_json::json;
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    sync::mpsc::{channel, Sender},
    time::{SystemTime, UNIX_EPOCH},
};

/// Public "VK Music" Discord Application ID (overridable via settings.json -> discord_client_id).
pub const DEFAULT_CLIENT_ID: &str = "543726720289734656";

#[derive(Clone, Debug, PartialEq)]
pub struct Activity {
    pub title: String,
    pub artist: String,
    pub art_url: String,
    pub playing: bool,
    pub pos_secs: f64,
    pub duration_secs: f64,
    pub rate: f64,
}

enum Msg {
    Set(Option<Activity>),
    Configure { enabled: bool, client_id: String },
    Shutdown,
}

pub struct DiscordRpc {
    tx: Sender<Msg>,
    enabled: bool,
    last_key: Option<(String, String, bool, u32, u64)>,
}

fn send_frame(pipe: &mut File, opcode: u32, payload: &str) -> std::io::Result<()> {
    let bytes = payload.as_bytes();
    let mut header = [0u8; 8];
    header[0..4].copy_from_slice(&opcode.to_le_bytes());
    header[4..8].copy_from_slice(&(bytes.len() as u32).to_le_bytes());
    pipe.write_all(&header)?;
    pipe.write_all(bytes)?;
    pipe.flush()
}

fn read_frame(pipe: &mut File) -> std::io::Result<(u32, String)> {
    let mut header = [0u8; 8];
    pipe.read_exact(&mut header)?;
    let opcode = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
    let len = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
    if len > 256 * 1024 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "Discord IPC frame too large",
        ));
    }
    let mut body = vec![0u8; len];
    pipe.read_exact(&mut body)?;
    Ok((opcode, String::from_utf8_lossy(&body).into_owned()))
}

enum ConnectResult {
    Connected(File),
    InvalidClientId,
    Unavailable,
}

fn connect(client_id: &str) -> ConnectResult {
    let id = if client_id.trim().is_empty() {
        DEFAULT_CLIENT_ID
    } else {
        client_id.trim()
    };
    if !id.chars().all(|c| c.is_ascii_digit()) || id.len() < 16 {
        return ConnectResult::InvalidClientId;
    }
    for slot in 0..10 {
        let path = format!(r"\\.\pipe\discord-ipc-{slot}");
        let Ok(mut pipe) = OpenOptions::new().read(true).write(true).open(&path) else {
            continue;
        };
        let hs = json!({ "v": 1, "client_id": id }).to_string();
        if send_frame(&mut pipe, 0, &hs).is_ok() {
            if let Ok((op, body)) = read_frame(&mut pipe) {
                if op == 1 {
                    return ConnectResult::Connected(pipe);
                }
                if op == 2 && body.contains("4000") {
                    return ConnectResult::InvalidClientId;
                }
            }
        }
    }
    ConnectResult::Unavailable
}

fn safe_field(s: &str, fallback: &str, max_chars: usize) -> String {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return fallback.to_string();
    }
    let mut out = if trimmed.chars().count() <= max_chars {
        trimmed.to_string()
    } else {
        let mut t: String = trimmed.chars().take(max_chars.saturating_sub(1)).collect();
        t.push('…');
        t
    };
    // Discord IPC requires details/state to be at least 2 characters long
    while out.chars().count() < 2 {
        out.push(' ');
    }
    out
}

fn build_activity_json(act: Option<&Activity>, nonce: u64) -> String {
    let pid = std::process::id();
    let payload = if let Some(a) = act {
        let details = safe_field(&a.title, "VKA", 120);
        let artist = safe_field(&a.artist, "VKA · VKAudio", 110);
        let state_text = if a.playing {
            artist
        } else {
            format!("{artist} (пауза)")
        };
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let rate = a.rate.clamp(0.25, 2.0);
        let mut assets = json!({
            "large_text": "VKA · VKAudio"
        });
        if a.art_url.starts_with("https://") && a.art_url.len() <= 256 {
            assets["large_image"] = json!(a.art_url);
        }
        let mut activity = json!({
            "type": 2,
            "details": details,
            "state": state_text,
            "assets": assets
        });
        if a.playing && a.duration_secs > 1.0 {
            let elapsed_real = (a.pos_secs.max(0.0) / rate).round() as u64;
            let total_real = (a.duration_secs.max(1.0) / rate).round().max(1.0) as u64;
            let start = now.saturating_sub(elapsed_real);
            let end = start.saturating_add(total_real);
            activity["timestamps"] = json!({ "start": start, "end": end });
        }
        json!({
            "cmd": "SET_ACTIVITY",
            "args": { "pid": pid, "activity": activity },
            "nonce": format!("vka-{nonce}")
        })
    } else {
        json!({
            "cmd": "SET_ACTIVITY",
            "args": { "pid": pid, "activity": null },
            "nonce": format!("vka-{nonce}")
        })
    };
    payload.to_string()
}

impl DiscordRpc {
    pub fn start(enabled: bool, client_id: String) -> Self {
        let (tx, rx) = channel::<Msg>();
        std::thread::spawn(move || {
            let mut pipe: Option<File> = None;
            let mut active = enabled;
            let mut cid = client_id;
            let mut invalid_cid = false;
            let mut nonce: u64 = 1;
            let mut last_attempt = std::time::Instant::now()
                .checked_sub(std::time::Duration::from_secs(30))
                .unwrap_or_else(std::time::Instant::now);

            while let Ok(msg) = rx.recv() {
                match msg {
                    Msg::Shutdown => {
                        if let Some(p) = &mut pipe {
                            let _ = send_frame(p, 1, &build_activity_json(None, nonce));
                        }
                        break;
                    }
                    Msg::Configure {
                        enabled: next_en,
                        client_id: next_cid,
                    } => {
                        let cid_changed = next_cid != cid;
                        active = next_en;
                        cid = next_cid;
                        if cid_changed {
                            invalid_cid = false;
                        }
                        if !active || cid_changed {
                            if let Some(p) = &mut pipe {
                                nonce += 1;
                                let _ = send_frame(p, 1, &build_activity_json(None, nonce));
                            }
                            pipe = None;
                        }
                    }
                    Msg::Set(act) => {
                        if !active || invalid_cid {
                            continue;
                        }
                        if pipe.is_none() {
                            if act.is_none() {
                                continue;
                            }
                            if last_attempt.elapsed().as_secs() < 5 {
                                continue;
                            }
                            last_attempt = std::time::Instant::now();
                            match connect(&cid) {
                                ConnectResult::Connected(f) => pipe = Some(f),
                                ConnectResult::InvalidClientId => {
                                    invalid_cid = true;
                                    continue;
                                }
                                ConnectResult::Unavailable => continue,
                            }
                        }
                        if let Some(p) = &mut pipe {
                            nonce += 1;
                            let body = build_activity_json(act.as_ref(), nonce);
                            if send_frame(p, 1, &body).is_err() || read_frame(p).is_err() {
                                pipe = None;
                            }
                        }
                    }
                }
            }
        });
        Self {
            tx,
            enabled,
            last_key: None,
        }
    }

    pub fn configure(&mut self, enabled: bool, client_id: String) {
        self.enabled = enabled;
        self.last_key = None;
        let _ = self.tx.send(Msg::Configure { enabled, client_id });
    }

    pub fn update(&mut self, act: Option<Activity>) {
        if !self.enabled {
            return;
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let key = act.as_ref().map(|a| {
            let rate = a.rate.clamp(0.25, 2.0);
            let rate_q = (rate * 100.0).round() as u32;
            let expected_start = now.saturating_sub((a.pos_secs.max(0.0) / rate).round() as u64);
            // Bucket expected_start by 4s so normal playback doesn't re-send, but seeks do immediately
            (
                a.title.clone(),
                a.artist.clone(),
                a.playing,
                rate_q,
                expected_start / 4,
            )
        });
        if key == self.last_key {
            return;
        }
        self.last_key = key;
        let _ = self.tx.send(Msg::Set(act));
    }

    pub fn clear(&mut self) {
        self.last_key = None;
        let _ = self.tx.send(Msg::Set(None));
    }

    pub fn shutdown(&mut self) {
        let _ = self.tx.send(Msg::Shutdown);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_listening_activity_payload() {
        let act = Activity {
            title: "Звезда по имени Солнце".into(),
            artist: "Кино".into(),
            art_url: "https://example.com/cover.jpg".into(),
            playing: true,
            pos_secs: 30.0,
            duration_secs: 225.0,
            rate: 1.0,
        };
        let s = build_activity_json(Some(&act), 7);
        let v: serde_json::Value = serde_json::from_str(&s).unwrap();
        assert_eq!(v["cmd"], "SET_ACTIVITY");
        assert_eq!(v["args"]["activity"]["type"], 2);
        assert_eq!(v["args"]["activity"]["details"], "Звезда по имени Солнце");
        assert_eq!(v["args"]["activity"]["state"], "Кино");
        assert_eq!(
            v["args"]["activity"]["assets"]["large_image"],
            "https://example.com/cover.jpg"
        );
        assert!(v["args"]["activity"]["timestamps"]["end"].is_u64());
    }

    #[test]
    fn pads_single_char_fields_and_clears() {
        assert!(safe_field("A", "VKA", 120).chars().count() >= 2);
        let s = build_activity_json(None, 8);
        let v: serde_json::Value = serde_json::from_str(&s).unwrap();
        assert!(v["args"]["activity"].is_null());
    }
}

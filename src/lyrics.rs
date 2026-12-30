use crate::{library::Track, vk};
use serde_json::Value;
use std::sync::OnceLock;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

#[derive(Clone, Debug, PartialEq)]
pub struct LyricLine {
    pub time_secs: Option<f64>,
    pub text: String,
}

#[derive(Clone, Debug)]
pub struct Lyrics {
    pub track_path: String,
    pub title: String,
    pub artist: String,
    pub lines: Vec<LyricLine>,
    pub synced: bool,
    pub source: String,
}

fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::config::Config::builder()
            .tls_config(
                TlsConfig::builder()
                    .provider(TlsProvider::NativeTls)
                    .root_certs(RootCerts::PlatformVerifier)
                    .build(),
            )
            .max_redirects(3)
            .http_status_as_error(false)
            .timeout_global(Some(std::time::Duration::from_secs(12)))
            .build()
            .new_agent()
    })
}

fn parse_timestamp(tag: &str) -> Option<f64> {
    let (m_str, s_str) = tag.split_once(':')?;
    let mins: f64 = m_str.trim().parse().ok()?;
    let secs: f64 = s_str.trim().parse().ok()?;
    if mins.is_finite() && secs.is_finite() && mins >= 0.0 && secs >= 0.0 {
        Some(mins * 60.0 + secs)
    } else {
        None
    }
}

pub fn parse_lrc(raw: &str) -> Vec<LyricLine> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let mut rest = line.trim();
        let mut times = Vec::new();
        while let Some(after_open) = rest.strip_prefix('[') {
            let Some(end) = after_open.find(']') else {
                break;
            };
            let tag = &after_open[..end];
            if let Some(t) = parse_timestamp(tag) {
                times.push(t);
            }
            rest = after_open[end + 1..].trim_start();
        }
        let text = rest.trim().to_string();
        if !times.is_empty() {
            for t in times {
                out.push(LyricLine {
                    time_secs: Some(t),
                    text: text.clone(),
                });
            }
        }
    }
    out.sort_by(|a, b| {
        a.time_secs
            .unwrap_or(0.0)
            .partial_cmp(&b.time_secs.unwrap_or(0.0))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    out
}

pub fn parse_plain(raw: &str) -> Vec<LyricLine> {
    raw.lines()
        .map(|l| LyricLine {
            time_secs: None,
            text: l.trim_end().to_string(),
        })
        .collect()
}

pub fn active_line(lines: &[LyricLine], pos_secs: f64) -> Option<usize> {
    let mut found = None;
    for (idx, line) in lines.iter().enumerate() {
        if let Some(t) = line.time_secs {
            if t <= pos_secs + 0.15 {
                found = Some(idx);
            } else {
                break;
            }
        }
    }
    found
}

fn fetch_lrclib(track: &Track) -> Option<(Vec<LyricLine>, bool)> {
    let ua = format!(
        "VKA/{} (https://github.com/DXR1DXR/VKA)",
        env!("CARGO_PKG_VERSION")
    );
    let mut url = url::Url::parse("https://lrclib.net/api/get").ok()?;
    {
        let mut q = url.query_pairs_mut();
        q.append_pair("artist_name", track.artist.trim());
        q.append_pair("track_name", track.title.trim());
        if track.seconds > 0 {
            q.append_pair("duration", &track.seconds.to_string());
        }
    }
    if let Ok(mut resp) = agent().get(url.as_str()).header("User-Agent", &ua).call() {
        if resp.status().as_u16() == 200 {
            if let Ok(v) = resp.body_mut().read_json::<Value>() {
                if let Some(res) = extract_lrclib_entry(&v) {
                    return Some(res);
                }
            }
        }
    }

    let mut search_url = url::Url::parse("https://lrclib.net/api/search").ok()?;
    let query = format!("{} {}", track.artist.trim(), track.title.trim());
    search_url.query_pairs_mut().append_pair("q", query.trim());
    let mut resp = agent()
        .get(search_url.as_str())
        .header("User-Agent", &ua)
        .call()
        .ok()?;
    if resp.status().as_u16() != 200 {
        return None;
    }
    let arr: Value = resp.body_mut().read_json().ok()?;
    for item in arr.as_array()? {
        if let Some(res) = extract_lrclib_entry(item) {
            return Some(res);
        }
    }
    None
}

fn extract_lrclib_entry(v: &Value) -> Option<(Vec<LyricLine>, bool)> {
    if let Some(synced) = v["syncedLyrics"].as_str().map(str::trim) {
        if !synced.is_empty() {
            let lines = parse_lrc(synced);
            if !lines.is_empty() {
                return Some((lines, true));
            }
        }
    }
    if let Some(plain) = v["plainLyrics"].as_str().map(str::trim) {
        if !plain.is_empty() {
            let lines = parse_plain(plain);
            if !lines.is_empty() {
                return Some((lines, false));
            }
        }
    }
    None
}

pub fn fetch(account: Option<&vk::Account>, track: &Track) -> Result<Lyrics, String> {
    if let Some((lines, synced)) = fetch_lrclib(track) {
        if synced {
            return Ok(Lyrics {
                track_path: track.path.clone(),
                title: track.title.clone(),
                artist: track.artist.clone(),
                lines,
                synced: true,
                source: "LRCLIB (синхр.)".into(),
            });
        }
        if let (Some(acc), id) = (account, track.lyrics_id) {
            if id > 0 {
                if let Ok(text) = vk::get_lyrics(acc, id) {
                    return Ok(Lyrics {
                        track_path: track.path.clone(),
                        title: track.title.clone(),
                        artist: track.artist.clone(),
                        lines: parse_plain(&text),
                        synced: false,
                        source: "VK".into(),
                    });
                }
            }
        }
        return Ok(Lyrics {
            track_path: track.path.clone(),
            title: track.title.clone(),
            artist: track.artist.clone(),
            lines,
            synced: false,
            source: "LRCLIB".into(),
        });
    }

    if let (Some(acc), id) = (account, track.lyrics_id) {
        if id > 0 {
            if let Ok(text) = vk::get_lyrics(acc, id) {
                return Ok(Lyrics {
                    track_path: track.path.clone(),
                    title: track.title.clone(),
                    artist: track.artist.clone(),
                    lines: parse_plain(&text),
                    synced: false,
                    source: "VK".into(),
                });
            }
        }
    }

    Err("Текст песни не найден".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_synced_lrc_and_finds_active_line() {
        let lrc = "[00:05.50]Первая строка\n[00:12.00][01:02.25]Припев\n[ar:Artist]";
        let lines = parse_lrc(lrc);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].text, "Первая строка");
        assert_eq!(lines[1].text, "Припев");
        assert_eq!(lines[2].text, "Припев");
        assert_eq!(active_line(&lines, 2.0), None);
        assert_eq!(active_line(&lines, 6.0), Some(0));
        assert_eq!(active_line(&lines, 15.0), Some(1));
        assert_eq!(active_line(&lines, 65.0), Some(2));
    }
}

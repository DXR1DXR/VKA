use lofty::{prelude::*, probe::Probe};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct Track {
    pub path: String,
    pub title: String,
    #[serde(default)]
    pub subtitle: String,
    pub artist: String,
    pub seconds: u64,
    #[serde(default)]
    pub gain_db: Option<f32>,
    #[serde(skip)]
    pub has_lyrics: bool,
    #[serde(skip)]
    pub stream: String,
    #[serde(skip)]
    pub art: String,
    #[serde(skip)]
    pub album: Option<crate::vk::Section>,
}
impl Track {
    pub fn remote(&self) -> bool {
        self.path.starts_with("vk:")
    }
    pub fn label(&self) -> String {
        if self.subtitle.trim().is_empty() {
            format!("{} — {}", self.artist, self.title)
        } else {
            format!("{} — {} ({})", self.artist, self.title, self.subtitle)
        }
    }
}
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Library {
    pub tracks: Vec<Track>,
    pub liked: HashSet<String>,
    pub saved_cache: HashMap<String, String>,
    pub volume: Option<u8>,
    pub last: String,
}
pub fn home() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .expect("LOCALAPPDATA")
        .join("VKA")
}
pub fn saved_dir() -> PathBuf {
    home().join("saved")
}
pub fn sanitize_filename(s: &str) -> String {
    let cleaned: String = s
        .chars()
        .map(|c| {
            if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = cleaned.trim().trim_end_matches(['.', ' ']);
    let capped: String = trimmed.chars().take(100).collect();
    let final_s = capped.trim().trim_end_matches(['.', ' ']);
    if final_s.is_empty() {
        "track".to_string()
    } else {
        final_s.to_string()
    }
}
impl Library {
    pub fn load() -> io::Result<Self> {
        let file = home().join("library.json");
        if !file.try_exists()? {
            return Ok(Self::default());
        }
        Ok(serde_json::from_slice(&fs::read(file)?)?)
    }
    pub fn save(&self) -> io::Result<()> {
        let d = home();
        fs::create_dir_all(&d)?;
        let tmp = d.join(format!("library.{}.tmp", std::process::id()));
        fs::write(&tmp, serde_json::to_vec(self)?)?;
        fs::rename(tmp, d.join("library.json"))
    }
    pub fn add(&mut self, tracks: Vec<Track>) {
        let mut seen: HashSet<String> = self.tracks.iter().map(|t| t.path.to_lowercase()).collect();
        self.tracks.extend(
            tracks
                .into_iter()
                .filter(|t| seen.insert(t.path.to_lowercase())),
        );
    }
    pub fn select(&self, liked: bool, query: &str) -> Vec<usize> {
        let q = query.trim().to_lowercase();
        self.tracks
            .iter()
            .enumerate()
            .filter(|(_, t)| {
                (!liked || self.liked.contains(&t.path))
                    && (q.is_empty() || t.label().to_lowercase().contains(&q))
            })
            .map(|(i, _)| i)
            .collect()
    }
}
pub fn read(paths: Vec<PathBuf>) -> Vec<Track> {
    let mut files = vec![];
    for p in paths {
        if p.is_dir() {
            if let Ok(entries) = fs::read_dir(p) {
                let mut list: Vec<_> = entries.flatten().map(|e| e.path()).collect();
                list.sort();
                files.extend(list)
            }
        } else if matches!(ext(&p).as_str(), "m3u8" | "m3u") {
            if let Ok(s) = fs::read_to_string(&p) {
                let parent = p.parent().unwrap_or(Path::new("."));
                files.extend(
                    s.trim_start_matches('\u{feff}')
                        .lines()
                        .map(str::trim)
                        .filter(|s| {
                            !s.is_empty()
                                && !s.starts_with('#')
                                && !s.contains("://")
                                && !s.starts_with("\\\\")
                                && !s.starts_with("//")
                        })
                        .map(|s| parent.join(s)),
                );
            }
        } else {
            files.push(p)
        }
    }
    files
        .into_iter()
        .filter(|p| {
            matches!(
                ext(p).as_str(),
                "mp3" | "aac" | "m4a" | "flac" | "wav" | "wma" | "ogg" | "opus" | "ts"
            ) && p.is_file()
        })
        .map(|p| {
            let mut t = Track {
                path: p.to_string_lossy().to_string(),
                title: p
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_string(),
                artist: "Неизвестный исполнитель".into(),
                ..Default::default()
            };
            if let Some(tagged) = probe(&p) {
                t.seconds = tagged.properties().duration().as_secs();
                if let Some(tag) = tagged.primary_tag().or_else(|| tagged.first_tag()) {
                    if let Some(x) = tag.title() {
                        t.title = x.to_string()
                    }
                    if let Some(x) = tag.artist() {
                        t.artist = x.to_string()
                    }
                    t.gain_db = extract_gain_db(tag);
                }
            }
            t
        })
        .collect()
}
fn ext(p: &Path) -> String {
    p.extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase()
}
fn probe(p: &Path) -> Option<lofty::file::TaggedFile> {
    Probe::open(p).ok()?.guess_file_type().ok()?.read().ok()
}

pub fn parse_gain_str(raw: &str) -> Option<f32> {
    let s = raw.trim();
    let token = s.split_whitespace().next().unwrap_or(s);
    let cleaned = token.trim_end_matches(|c: char| !c.is_ascii_digit() && c != '.' && c != '-');
    let val = cleaned.parse::<f32>().ok()?;
    val.is_finite().then(|| val.clamp(-24.0, 24.0))
}

fn extract_gain_db(tag: &lofty::tag::Tag) -> Option<f32> {
    for item in tag.items() {
        let Some(text) = item.value().text() else {
            continue;
        };
        let key_str = format!("{:?}", item.key()).to_ascii_uppercase();
        if key_str.contains("REPLAYGAIN_TRACK_GAIN") {
            if let Some(db) = parse_gain_str(text) {
                return Some(db);
            }
        }
        if key_str.contains("R128_TRACK_GAIN") {
            if let Ok(q78) = text.trim().parse::<i32>() {
                // Opus R128 is Q7.8 dB relative to -23 LUFS; shift +5 dB toward -18 LUFS ReplayGain target
                return Some(((q78 as f32) / 256.0 + 5.0).clamp(-24.0, 24.0));
            }
        }
        if key_str.contains("ITUNNORM") {
            let mut vals = text
                .split_whitespace()
                .filter_map(|hex| u32::from_str_radix(hex, 16).ok());
            if let (Some(a), Some(b)) = (vals.next(), vals.next()) {
                let peak = a.max(b);
                if peak > 0 {
                    let db = -10.0 * ((peak as f32) / 1000.0).log10();
                    if db.is_finite() {
                        return Some(db.clamp(-24.0, 24.0));
                    }
                }
            }
        }
    }
    None
}
pub fn artwork(path: &str) -> Option<Vec<u8>> {
    let file = probe(Path::new(path))?;
    let tag = file.primary_tag().or_else(|| file.first_tag())?;
    let pic = tag.pictures().first()?;
    if pic.data().len() > 12_000_000 {
        return None;
    }
    decode(pic.data())
}
pub fn decode(data: &[u8]) -> Option<Vec<u8>> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(data))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(96 * 1024 * 1024);
    limits.max_image_width = Some(6000);
    limits.max_image_height = Some(6000);
    reader.limits(limits);
    let mut data = reader
        .decode()
        .ok()?
        .resize_to_fill(128, 128, image::imageops::FilterType::Triangle)
        .into_rgba8()
        .into_raw();
    for px in data.as_chunks_mut::<4>().0 {
        px.swap(0, 2)
    }
    Some(data)
}
pub fn decode_rect(data: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(data))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(16 * 1024 * 1024);
    limits.max_image_width = Some(1024);
    limits.max_image_height = Some(1024);
    reader.limits(limits);
    let rgba = reader.decode().ok()?.into_rgba8();
    let (w, h) = rgba.dimensions();
    let mut raw = rgba.into_raw();
    for px in raw.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
    Some((w, h, raw))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn library_search() {
        let mut l = Library::default();
        let t = Track {
            title: "Звёзды".into(),
            path: "C:\\DIR\\music.mp3".into(),
            artist: "Луна".into(),
            ..Default::default()
        };
        l.add(vec![t.clone(), t.clone()]);
        assert_eq!(l.select(false, "  ЗвЁ "), [0]);
        assert!(l.select(true, "").is_empty());
        l.liked.insert(t.path);
        assert_eq!(l.select(true, "лУна"), [0]);
    }
    #[test]
    fn sanitize_filename_works() {
        assert_eq!(sanitize_filename("Artist: A/B*C?"), "Artist_ A_B_C_");
        assert_eq!(sanitize_filename("  ...  "), "track");
        assert_eq!(
            sanitize_filename("Normal Name (slowed)"),
            "Normal Name (slowed)"
        );
        assert_eq!(sanitize_filename("trailing...  "), "trailing");
        let long = "a".repeat(150);
        assert_eq!(sanitize_filename(&long).len(), 100);
    }
    #[test]
    fn stream_is_private() {
        let t = Track {
            stream: "signed-stream".into(),
            ..Default::default()
        };
        assert!(!serde_json::to_string(&t).unwrap().contains("signed-stream"));
    }
}
#[cfg(test)]
mod playlist_tests {
    use super::*;
    #[test]
    fn m3u_relative_and_unicode() {
        let path = std::env::temp_dir().join(format!("vka-list-{}", std::process::id()));
        fs::create_dir_all(&path).unwrap();
        let song = path.join("Музыка.mp3");
        let list = path.join("test.m3u8");
        fs::write(&song, []).unwrap();
        fs::write(
            &list,
            "\u{feff}#EXTM3U\n#EXTINF:3,Song\nМузыка.mp3\nhttps://example.org/a.mp3\nbad.txt",
        )
        .unwrap();
        let items = read(vec![list.clone()]);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "Музыка");
        fs::remove_file(song).unwrap();
        fs::remove_file(list).unwrap();
        fs::remove_dir(path).unwrap()
    }
}

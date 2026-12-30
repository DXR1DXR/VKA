use crate::library::Track;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs, io,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct TrackStat {
    pub path: String,
    pub title: String,
    pub artist: String,
    pub plays: u64,
    pub listen_secs: u64,
    pub last_played_unix: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RecentPlay {
    pub path: String,
    pub title: String,
    pub artist: String,
    pub played_unix: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Stats {
    pub total_plays: u64,
    pub total_listen_secs: u64,
    pub tracks: HashMap<String, TrackStat>,
    pub recent: Vec<RecentPlay>,
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub fn format_duration_human(secs: u64) -> String {
    if secs < 60 {
        return format!("{secs} сек");
    }
    let mins = secs / 60;
    if mins < 60 {
        return format!("{mins} мин");
    }
    let hours = mins / 60;
    let rem_mins = mins % 60;
    if rem_mins == 0 {
        format!("{hours} ч")
    } else {
        format!("{hours} ч {rem_mins} мин")
    }
}

impl Stats {
    pub fn load() -> Self {
        let path = crate::library::home().join("stats.json");
        fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> io::Result<()> {
        let dir = crate::library::home();
        fs::create_dir_all(&dir)?;
        let tmp = dir.join(format!("stats.{}.tmp", std::process::id()));
        fs::write(&tmp, serde_json::to_vec(self)?)?;
        fs::rename(tmp, dir.join("stats.json"))
    }

    pub fn reset(&mut self) {
        self.total_plays = 0;
        self.total_listen_secs = 0;
        self.tracks.clear();
        self.recent.clear();
    }

    pub fn record_play(&mut self, t: &Track) {
        let ts = now_unix();
        self.total_plays += 1;
        let entry = self
            .tracks
            .entry(t.path.clone())
            .or_insert_with(|| TrackStat {
                path: t.path.clone(),
                title: t.title.clone(),
                artist: t.artist.clone(),
                plays: 0,
                listen_secs: 0,
                last_played_unix: ts,
            });
        entry.title = t.title.clone();
        entry.artist = t.artist.clone();
        entry.plays += 1;
        entry.last_played_unix = ts;

        self.recent.retain(|r| r.path != t.path);
        self.recent.insert(
            0,
            RecentPlay {
                path: t.path.clone(),
                title: t.title.clone(),
                artist: t.artist.clone(),
                played_unix: ts,
            },
        );
        if self.recent.len() > 60 {
            self.recent.truncate(60);
        }
    }

    pub fn add_listen_secs(&mut self, t: &Track, secs: u64) {
        if secs == 0 {
            return;
        }
        self.total_listen_secs += secs;
        let entry = self
            .tracks
            .entry(t.path.clone())
            .or_insert_with(|| TrackStat {
                path: t.path.clone(),
                title: t.title.clone(),
                artist: t.artist.clone(),
                plays: 0,
                listen_secs: 0,
                last_played_unix: now_unix(),
            });
        entry.title = t.title.clone();
        entry.artist = t.artist.clone();
        entry.listen_secs += secs;
    }

    pub fn top_tracks(&self, limit: usize) -> Vec<&TrackStat> {
        let mut list: Vec<&TrackStat> = self.tracks.values().filter(|s| s.plays > 0).collect();
        list.sort_by(|a, b| {
            b.plays
                .cmp(&a.plays)
                .then_with(|| b.listen_secs.cmp(&a.listen_secs))
                .then_with(|| b.last_played_unix.cmp(&a.last_played_unix))
        });
        list.truncate(limit);
        list
    }

    pub fn top_artists(&self, limit: usize) -> Vec<(String, u64, u64)> {
        let mut map: HashMap<String, (u64, u64)> = HashMap::new();
        for t in self.tracks.values() {
            if t.plays == 0 && t.listen_secs == 0 {
                continue;
            }
            let name = t.artist.trim();
            if name.is_empty() {
                continue;
            }
            let entry = map.entry(name.to_string()).or_default();
            entry.0 += t.plays;
            entry.1 += t.listen_secs;
        }
        let mut list: Vec<(String, u64, u64)> = map
            .into_iter()
            .map(|(artist, (plays, secs))| (artist, plays, secs))
            .collect();
        list.sort_by(|a, b| {
            b.1.cmp(&a.1)
                .then_with(|| b.2.cmp(&a.2))
                .then_with(|| a.0.cmp(&b.0))
        });
        list.truncate(limit);
        list
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stats_aggregates_top_tracks_and_artists() {
        let mut st = Stats::default();
        let t1 = Track {
            path: "vk:1_1".into(),
            title: "Song A".into(),
            artist: "Artist X".into(),
            ..Default::default()
        };
        let t2 = Track {
            path: "vk:1_2".into(),
            title: "Song B".into(),
            artist: "Artist X".into(),
            ..Default::default()
        };
        let t3 = Track {
            path: "vk:1_3".into(),
            title: "Song C".into(),
            artist: "Artist Y".into(),
            ..Default::default()
        };
        st.record_play(&t1);
        st.record_play(&t1);
        st.record_play(&t2);
        st.record_play(&t3);
        st.add_listen_secs(&t1, 180);
        assert_eq!(st.total_plays, 4);
        assert_eq!(st.total_listen_secs, 180);
        assert_eq!(st.top_tracks(2)[0].title, "Song A");
        let artists = st.top_artists(2);
        assert_eq!(artists[0].0, "Artist X");
        assert_eq!(artists[0].1, 3);
        assert_eq!(format_duration_human(3665), "1 ч 1 мин");
    }
}

use crate::{
    library::{artwork, Track},
    varispeed::VarispeedPlayer,
};
use std::sync::mpsc::{channel, Receiver, Sender};
use windows::{
    core::{IInspectable, Result, HSTRING},
    Foundation::{TimeSpan, TypedEventHandler, Uri},
    Media::{
        Core::MediaSource,
        Playback::{MediaPlaybackState, MediaPlayer, MediaPlayerFailedEventArgs},
        Streaming::Adaptive::{AdaptiveMediaSource, AdaptiveMediaSourceCreationStatus},
    },
    Storage::StorageFile,
    Web::Http::HttpClient,
};
use windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW;

pub enum Command {
    Open(usize, Box<Track>, u8, f64, bool),
    Toggle,
    Seek(f64),
    Volume(u8),
    Rate(f64),
    Normalize(bool),
    Poll,
    Stop,
}

/// Computes effective WinRT MediaPlayer volume (0.0..=1.0).
/// When volume normalization is enabled, applies a -6 dB reference headroom
/// so quiet tracks with positive ReplayGain can be lifted cleanly without clipping,
/// while untagged tracks use a consistent -3 dB estimate (typical modern mastering).
pub fn effective_volume(vol: u8, normalize: bool, gain_db: Option<f32>) -> f64 {
    let base = (vol.min(100) as f64) / 100.0;
    if !normalize {
        return base;
    }
    let track_gain = gain_db.unwrap_or(-3.0).clamp(-12.0, 6.0) as f64;
    let linear = 10.0_f64.powf((track_gain - 6.0) / 20.0);
    (base * linear).clamp(0.0, 1.0)
}

pub enum Event {
    Position(f64, f64, bool),
    Cover(Vec<u8>),
    Next,
    Previous,
    StateChanged,
    End,
    Error(String),
}

pub struct Audio {
    pub tx: Sender<Command>,
    pub rx: Receiver<(usize, Event)>,
}

fn emit(tx: &Sender<(usize, Event)>, hwnd: usize, id: usize, e: Event) {
    if tx.send((id, e)).is_ok() {
        unsafe {
            PostMessageW(hwnd as _, crate::AUDIO, 0, 0);
        }
    }
}

fn is_adaptive(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.contains(".m3u8") || lower.contains(".mpd") || lower.contains("hls")
}

fn open_remote(url: &str) -> std::result::Result<MediaSource, String> {
    let uri = Uri::CreateUri(&HSTRING::from(url)).map_err(|e| format!("URI: {e}"))?;
    if is_adaptive(url) {
        let client = HttpClient::new().map_err(|e| format!("HTTP: {e}"))?;
        if let Ok(headers) = client.DefaultRequestHeaders() {
            if let Ok(ua) = headers.UserAgent() {
                let _ = ua.TryParseAdd(&HSTRING::from(crate::vk::USER_AGENT));
            }
        }
        let op = AdaptiveMediaSource::CreateFromUriWithDownloaderAsync(&uri, &client)
            .map_err(|e| format!("HLS init: {e}"))?;
        let res = op.get().map_err(|e| format!("HLS load: {e}"))?;
        let status = res.Status().map_err(|e| format!("HLS status: {e}"))?;
        if status != AdaptiveMediaSourceCreationStatus::Success {
            let ext = res
                .ExtendedError()
                .ok()
                .map(|hr| format!(" (0x{:08x})", hr.0))
                .unwrap_or_default();
            return Err(format!("HLS {:?}{ext}", status));
        }
        let ams = res.MediaSource().map_err(|e| format!("HLS source: {e}"))?;
        return MediaSource::CreateFromAdaptiveMediaSource(&ams)
            .map_err(|e| format!("MediaSource: {e}"));
    }
    MediaSource::CreateFromUri(&uri).map_err(|e| format!("MediaSource: {e}"))
}

fn open(
    hwnd: usize,
    id: usize,
    t: &Track,
    vol: u8,
    rate: f64,
    normalize: bool,
    tx: &Sender<(usize, Event)>,
) -> std::result::Result<MediaPlayer, String> {
    let source = if t.remote() {
        open_remote(&t.stream)?
    } else {
        let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(&t.path))
            .map_err(|e| format!("Файл: {e}"))?
            .get()
            .map_err(|e| format!("Файл: {e}"))?;
        MediaSource::CreateFromStorageFile(&file).map_err(|e| format!("MediaSource: {e}"))?
    };
    let player = MediaPlayer::new().map_err(|e| format!("MediaPlayer: {e}"))?;
    let _ = player.SetVolume(0.0);
    let ended = tx.clone();
    let _ = player.MediaEnded(&TypedEventHandler::<MediaPlayer, IInspectable>::new(
        move |_, _| {
            emit(&ended, hwnd, id, Event::End);
            Ok(())
        },
    ));
    let failed = tx.clone();
    let _ = player.MediaFailed(
        &TypedEventHandler::<MediaPlayer, MediaPlayerFailedEventArgs>::new(move |_, args| {
            let detail = if let Some(a) = args.as_ref() {
                let code = a
                    .ExtendedErrorCode()
                    .ok()
                    .map(|hr| format!(" 0x{:08x}", hr.0))
                    .unwrap_or_default();
                let kind = a.Error().map(|e| format!("{e:?}")).unwrap_or_default();
                let msg = a.ErrorMessage().map(|s| s.to_string()).unwrap_or_default();
                if msg.is_empty() {
                    format!("{kind}{code}")
                } else {
                    format!("{kind}{code}: {msg}")
                }
            } else {
                "MediaFailed".into()
            };
            emit(&failed, hwnd, id, Event::Error(detail));
            Ok(())
        }),
    );
    let state = tx.clone();
    if let Ok(session) = player.PlaybackSession() {
        let _ = session.PlaybackStateChanged(&TypedEventHandler::new(move |_, _| {
            emit(&state, hwnd, id, Event::StateChanged);
            Ok(())
        }));
    }
    let _ = bind_controls(&player, hwnd, id, tx);
    player
        .SetSource(&source)
        .map_err(|e| format!("SetSource: {e}"))?;
    let _ = player.SetVolume(effective_volume(vol, normalize, t.gain_db));
    if let Ok(session) = player.PlaybackSession() {
        let _ = session.SetPlaybackRate(rate.clamp(0.25, 2.0));
    }
    player.Play().map_err(|e| format!("Play: {e}"))?;
    Ok(player)
}

fn bind_controls(
    p: &MediaPlayer,
    hwnd: usize,
    id: usize,
    tx: &Sender<(usize, Event)>,
) -> Result<()> {
    use windows::Media::Playback::{
        MediaCommandEnablingRule as Rule, MediaPlaybackCommandManager as Manager,
        MediaPlaybackCommandManagerNextReceivedEventArgs as NextArgs,
        MediaPlaybackCommandManagerPreviousReceivedEventArgs as PrevArgs,
    };
    let controls = p.CommandManager()?;
    controls.NextBehavior()?.SetEnablingRule(Rule::Always)?;
    controls.PreviousBehavior()?.SetEnablingRule(Rule::Always)?;
    let next = tx.clone();
    controls.NextReceived(&TypedEventHandler::<Manager, NextArgs>::new(
        move |_, args| {
            if let Some(args) = args.as_ref() {
                args.SetHandled(true)?;
            }
            emit(&next, hwnd, id, Event::Next);
            Ok(())
        },
    ))?;
    let prev = tx.clone();
    controls.PreviousReceived(&TypedEventHandler::<Manager, PrevArgs>::new(
        move |_, args| {
            if let Some(args) = args.as_ref() {
                args.SetHandled(true)?;
            }
            emit(&prev, hwnd, id, Event::Previous);
            Ok(())
        },
    ))?;
    Ok(())
}

#[derive(Clone, Copy)]
struct VolState {
    vol: u8,
    normalize: bool,
    gain_db: Option<f32>,
}

enum Backend {
    Media(MediaPlayer),
    Varispeed(VarispeedPlayer),
}

impl Backend {
    fn close(self) {
        match self {
            Self::Media(old) => {
                let _ = old.SetVolume(0.0);
                let _ = old.Pause();
                let _ = old.Close();
            }
            Self::Varispeed(vp) => vp.close(),
        }
    }
}

fn apply_media(
    p: &MediaPlayer,
    cmd: Command,
    tx: &Sender<(usize, Event)>,
    hwnd: usize,
    id: usize,
    vs: &mut VolState,
) -> Result<()> {
    let session = p.PlaybackSession()?;
    let playing = session.PlaybackState()? == MediaPlaybackState::Playing;
    let duration = session.NaturalDuration()?.Duration.max(0);
    match cmd {
        Command::Volume(v) => {
            vs.vol = v;
            p.SetVolume(effective_volume(vs.vol, vs.normalize, vs.gain_db))?;
        }
        Command::Normalize(norm) => {
            vs.normalize = norm;
            p.SetVolume(effective_volume(vs.vol, vs.normalize, vs.gain_db))?;
        }
        Command::Rate(r) => {
            session.SetPlaybackRate(r.clamp(0.25, 2.0))?;
        }
        Command::Toggle => {
            if playing {
                p.Pause()?;
            } else {
                p.Play()?;
            }
        }
        Command::Seek(r) => {
            if duration > 0 {
                session.SetPosition(TimeSpan {
                    Duration: (duration as f64 * r.clamp(0.0, 1.0)) as i64,
                })?;
            }
        }
        Command::Poll => emit(
            tx,
            hwnd,
            id,
            Event::Position(
                session.Position()?.Duration as f64 / 1e7,
                duration as f64 / 1e7,
                playing,
            ),
        ),
        _ => {}
    }
    Ok(())
}

impl Audio {
    pub fn start(hwnd: usize) -> Self {
        let (tx, cmds) = channel();
        let (events, rx) = channel();
        std::thread::spawn(move || {
            unsafe {
                windows_sys::Win32::System::Com::CoInitializeEx(std::ptr::null(), 0);
            }
            let mut backend: Option<Backend> = None;
            let mut current_track: Option<Track> = None;
            let mut id = 0;
            let mut vs = VolState {
                vol: 72,
                normalize: false,
                gain_db: None,
            };
            for cmd in cmds {
                if matches!(cmd, Command::Open(..) | Command::Stop) {
                    if let Some(old) = backend.take() {
                        old.close();
                    }
                    if matches!(cmd, Command::Stop) {
                        current_track = None;
                    }
                }
                match cmd {
                    Command::Open(n, t, v, r, norm) => {
                        id = n;
                        let rate_state = r.clamp(0.25, 2.0);
                        vs = VolState {
                            vol: v,
                            normalize: norm,
                            gain_db: t.gain_db,
                        };
                        current_track = Some((*t).clone());
                        if !t.remote() {
                            if let Some(bytes) = artwork(&t.path) {
                                emit(&events, hwnd, id, Event::Cover(bytes));
                            }
                        }
                        if (rate_state - 1.0).abs() < 0.01 {
                            match open(hwnd, n, &t, v, 1.0, norm, &events) {
                                Ok(p) => backend = Some(Backend::Media(p)),
                                Err(e) => emit(&events, hwnd, id, Event::Error(e)),
                            }
                        } else {
                            let vp = VarispeedPlayer::open(
                                hwnd,
                                n,
                                (*t).clone(),
                                v,
                                rate_state,
                                norm,
                                0.0,
                                true,
                                events.clone(),
                            );
                            backend = Some(Backend::Varispeed(vp));
                        }
                    }
                    Command::Rate(new_r) => {
                        let rate_state = new_r.clamp(0.25, 2.0);
                        match backend.take() {
                            Some(Backend::Varispeed(vp)) => {
                                vp.set_rate(rate_state);
                                backend = Some(Backend::Varispeed(vp));
                            }
                            Some(Backend::Media(mp)) => {
                                if (rate_state - 1.0).abs() >= 0.01 {
                                    let (cur_pos, was_playing) = mp
                                        .PlaybackSession()
                                        .ok()
                                        .map(|s| {
                                            let p = s
                                                .Position()
                                                .map(|ts| ts.Duration as f64 / 1e7)
                                                .unwrap_or(0.0);
                                            let pl = s
                                                .PlaybackState()
                                                .is_ok_and(|st| st == MediaPlaybackState::Playing);
                                            (p, pl)
                                        })
                                        .unwrap_or((0.0, true));
                                    Backend::Media(mp).close();
                                    if let Some(t) = current_track.clone() {
                                        let vp = VarispeedPlayer::open(
                                            hwnd,
                                            id,
                                            t,
                                            vs.vol,
                                            rate_state,
                                            vs.normalize,
                                            cur_pos,
                                            was_playing,
                                            events.clone(),
                                        );
                                        backend = Some(Backend::Varispeed(vp));
                                    }
                                } else {
                                    backend = Some(Backend::Media(mp));
                                }
                            }
                            None => {}
                        }
                    }
                    Command::Stop => {}
                    other => match &backend {
                        Some(Backend::Media(p)) => {
                            if let Err(e) = apply_media(p, other, &events, hwnd, id, &mut vs) {
                                emit(&events, hwnd, id, Event::Error(format!("{e}")));
                            }
                        }
                        Some(Backend::Varispeed(vp)) => match other {
                            Command::Volume(v) => {
                                vs.vol = v;
                                vp.set_volume(vs.vol, vs.normalize, vs.gain_db);
                            }
                            Command::Normalize(norm) => {
                                vs.normalize = norm;
                                vp.set_volume(vs.vol, vs.normalize, vs.gain_db);
                            }
                            Command::Toggle => {
                                vp.toggle();
                                emit(&events, hwnd, id, Event::StateChanged);
                            }
                            Command::Seek(r) => vp.seek_ratio(r),
                            Command::Poll => {
                                let (pos, dur, pl) = vp.position();
                                emit(&events, hwnd, id, Event::Position(pos, dur, pl));
                            }
                            _ => {}
                        },
                        None => match other {
                            Command::Normalize(norm) => vs.normalize = norm,
                            Command::Volume(v) => vs.vol = v,
                            _ => {}
                        },
                    },
                }
            }
            if let Some(old) = backend {
                old.close();
            }
            unsafe {
                windows_sys::Win32::System::Com::CoUninitialize();
            }
        });
        Self { tx, rx }
    }

    pub fn send(&self, c: Command) {
        let _ = self.tx.send(c);
    }
}

#[cfg(test)]
mod playback_tests {
    use super::*;

    #[test]
    fn volume_normalization_math() {
        assert!((effective_volume(80, false, Some(-9.0)) - 0.80).abs() < 1e-6);
        let loud = effective_volume(100, true, Some(-9.0));
        let normal = effective_volume(100, true, Some(-3.0));
        let quiet = effective_volume(100, true, Some(6.0));
        assert!(loud < normal && normal < quiet);
        assert!((quiet - 1.0).abs() < 1e-6);
        assert_eq!(effective_volume(0, true, Some(6.0)), 0.0);
    }

    #[test]
    fn adaptive_detection() {
        assert!(is_adaptive(
            "https://psv4.vkuseraudio.net/index.m3u8?extra=1"
        ));
        assert!(is_adaptive("https://psv4.vkuseraudio.net/stream.mpd"));
        assert!(!is_adaptive("https://cs1.mycdn.me/track.mp3"));
    }

    #[test]
    fn silence_plays_and_finishes() {
        let file = std::env::temp_dir().join(format!("vka-silence-{}.wav", std::process::id()));
        let mut wav = Vec::from(*b"RIFF");
        wav.extend(16036_u32.to_le_bytes());
        wav.extend(b"WAVEfmt ");
        wav.extend(16_u32.to_le_bytes());
        wav.extend(1_u16.to_le_bytes());
        wav.extend(1_u16.to_le_bytes());
        wav.extend(16000_u32.to_le_bytes());
        wav.extend(32000_u32.to_le_bytes());
        wav.extend(2_u16.to_le_bytes());
        wav.extend(16_u16.to_le_bytes());
        wav.extend(b"data");
        wav.extend(16000_u32.to_le_bytes());
        wav.resize(16044, 0);
        std::fs::write(&file, wav).unwrap();
        let p = Audio::start(0);
        p.send(Command::Open(
            42,
            Box::new(Track {
                path: file.to_string_lossy().to_string(),
                ..Default::default()
            }),
            0,
            1.0,
            false,
        ));
        let mut ended = false;
        for _ in 0..30 {
            if let Ok((42, e)) = p.rx.recv_timeout(std::time::Duration::from_millis(300)) {
                match e {
                    Event::End => {
                        ended = true;
                        break;
                    }
                    Event::Error(_) => break,
                    _ => {}
                }
            }
        }
        p.send(Command::Stop);
        drop(p);
        for _ in 0..10 {
            if std::fs::remove_file(&file).is_ok() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(ended);
    }
}

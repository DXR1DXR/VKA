use crate::library::{artwork, Track};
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
    Open(usize, Box<Track>, u8),
    Toggle,
    Seek(f64),
    Volume(u8),
    Poll,
    Stop,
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
    let _ = player.SetVolume(vol as f64 / 100.0);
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

fn apply(
    p: &MediaPlayer,
    cmd: Command,
    tx: &Sender<(usize, Event)>,
    hwnd: usize,
    id: usize,
) -> Result<()> {
    let session = p.PlaybackSession()?;
    let playing = session.PlaybackState()? == MediaPlaybackState::Playing;
    let duration = session.NaturalDuration()?.Duration.max(0);
    match cmd {
        Command::Volume(v) => p.SetVolume(v as f64 / 100.0)?,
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
            let mut player: Option<MediaPlayer> = None;
            let mut id = 0;
            for cmd in cmds {
                if matches!(cmd, Command::Open(..) | Command::Stop) {
                    if let Some(old) = player.take() {
                        let _ = old.SetVolume(0.0);
                        let _ = old.Pause();
                        let _ = old.Close();
                    }
                }
                if let Command::Open(n, t, v) = cmd {
                    id = n;
                    match open(hwnd, n, &t, v, &events) {
                        Ok(p) => {
                            player = Some(p);
                            if !t.remote() {
                                if let Some(bytes) = artwork(&t.path) {
                                    emit(&events, hwnd, id, Event::Cover(bytes));
                                }
                            }
                        }
                        Err(e) => emit(&events, hwnd, id, Event::Error(e)),
                    }
                } else if let Some(p) = &player {
                    if let Err(e) = apply(p, cmd, &events, hwnd, id) {
                        emit(&events, hwnd, id, Event::Error(format!("{e}")));
                    }
                }
            }
            if let Some(p) = player {
                let _ = p.Close();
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

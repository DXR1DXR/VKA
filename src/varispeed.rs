use crate::{
    library::Track,
    player::{effective_volume, Event},
    vk,
};
use std::{
    collections::VecDeque,
    fs,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::Sender,
        Arc, OnceLock,
    },
    thread::JoinHandle,
    time::Duration,
};
use windows::{
    core::{GUID, HSTRING},
    Win32::{
        Media::{
            Audio::{
                eMultimedia, eRender, IAudioClient, IAudioRenderClient, IMMDeviceEnumerator,
                MMDeviceEnumerator, AUDCLNT_SHAREMODE_SHARED, WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
                WAVE_FORMAT_PCM,
            },
            MediaFoundation::{
                IMFMediaType, IMFSourceReader, MFAudioFormat_Float, MFCreateMediaType,
                MFCreateSourceReaderFromURL, MFMediaType_Audio, MFStartup, MFSTARTUP_NOSOCKET,
                MF_MT_AUDIO_BITS_PER_SAMPLE, MF_MT_AUDIO_NUM_CHANNELS,
                MF_MT_AUDIO_SAMPLES_PER_SECOND, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_PD_DURATION,
                MF_SOURCE_READERF_ENDOFSTREAM, MF_SOURCE_READER_ALL_STREAMS,
                MF_SOURCE_READER_FIRST_AUDIO_STREAM, MF_SOURCE_READER_MEDIASOURCE, MF_VERSION,
            },
        },
        System::{
            Com::StructuredStorage::PROPVARIANT,
            Com::{
                CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
                CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
            },
        },
    },
};
use windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW;

const WAVE_FORMAT_IEEE_FLOAT_TAG: u16 = 3;
const WAVE_FORMAT_EXTENSIBLE_TAG: u16 = 0xFFFE;
const KSDATAFORMAT_SUBTYPE_IEEE_FLOAT: GUID =
    GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);

fn ensure_mf_started() -> Result<(), String> {
    static MF_INIT: OnceLock<Result<(), String>> = OnceLock::new();
    MF_INIT
        .get_or_init(|| {
            unsafe { MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET) }
                .map_err(|e| format!("MFStartup: {e}"))
        })
        .clone()
}

fn rate_cache_dir() -> PathBuf {
    std::env::temp_dir().join("vka-varispeed")
}

fn cleanup_old_cache(dir: &PathBuf) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            if !p.is_file() {
                return None;
            }
            let mtime = e.metadata().ok()?.modified().ok()?;
            Some((mtime, p))
        })
        .collect();
    if files.len() <= 8 {
        return;
    }
    files.sort_by_key(|(t, _)| *t);
    for (_, p) in files.iter().take(files.len() - 8) {
        let _ = fs::remove_file(p);
    }
}

fn resolve_local_source(track: &Track) -> Result<String, String> {
    if !track.remote() {
        return Ok(track.path.clone());
    }
    let dir = rate_cache_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("Cache dir: {e}"))?;
    let owner_tag = track
        .path
        .strip_prefix("vk:")
        .unwrap_or(&track.path)
        .replace(':', "_");
    let artist_clean = crate::library::sanitize_filename(&track.artist);
    let title_clean = crate::library::sanitize_filename(&track.title);
    let stem = format!("{artist_clean} - {title_clean} ({owner_tag})");
    for ext in ["ts", "mp3", "m4a", "aac", "ogg", "opus", "flac"] {
        let candidate = dir.join(format!("{stem}.{ext}"));
        if candidate.is_file() {
            return Ok(candidate.to_string_lossy().to_string());
        }
    }
    cleanup_old_cache(&dir);
    let downloaded = vk::download_track(track, &dir)?;
    Ok(downloaded.to_string_lossy().to_string())
}

#[inline]
pub fn catmull_rom(y0: f32, y1: f32, y2: f32, y3: f32, t: f32) -> f32 {
    let t2 = t * t;
    let t3 = t2 * t;
    0.5 * ((2.0 * y1)
        + (-y0 + y2) * t
        + (2.0 * y0 - 5.0 * y1 + 4.0 * y2 - y3) * t2
        + (-y0 + 3.0 * y1 - 3.0 * y2 + y3) * t3)
}

struct MfDecoder {
    reader: IMFSourceReader,
    sample_rate: u32,
    channels: u32,
    duration_secs: f64,
    eof: bool,
}

impl MfDecoder {
    fn open(path: &str) -> Result<Self, String> {
        ensure_mf_started()?;
        let url = HSTRING::from(path);
        let reader = unsafe { MFCreateSourceReaderFromURL(&url, None) }
            .map_err(|e| format!("SourceReader: {e}"))?;
        unsafe {
            let _ = reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false);
            reader
                .SetStreamSelection(MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32, true)
                .map_err(|e| format!("SelectAudio: {e}"))?;

            let req: IMFMediaType = MFCreateMediaType().map_err(|e| format!("MediaType: {e}"))?;
            req.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)
                .map_err(|e| format!("MajorType: {e}"))?;
            req.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float)
                .map_err(|e| format!("SubType: {e}"))?;
            req.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 32)
                .map_err(|e| format!("Bits: {e}"))?;
            let _ = req.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2);
            reader
                .SetCurrentMediaType(MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32, None, &req)
                .map_err(|e| format!("SetMediaType: {e}"))?;

            let actual = reader
                .GetCurrentMediaType(MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32)
                .map_err(|e| format!("GetMediaType: {e}"))?;
            let sample_rate = actual
                .GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)
                .unwrap_or(44100)
                .max(8000);
            let channels = actual
                .GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)
                .unwrap_or(2)
                .max(1);

            let duration_secs = reader
                .GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)
                .ok()
                .and_then(|pv| i64::try_from(&pv).ok())
                .map(|d| (d.max(0) as f64) / 1e7)
                .unwrap_or(0.0);

            Ok(Self {
                reader,
                sample_rate,
                channels,
                duration_secs,
                eof: false,
            })
        }
    }

    fn seek(&mut self, secs: f64) {
        let hns = (secs.max(0.0) * 1e7) as i64;
        let pv = PROPVARIANT::from(hns);
        unsafe {
            let _ = self.reader.SetCurrentPosition(&GUID::zeroed(), &pv);
        }
        self.eof = false;
    }

    fn read_chunk(&mut self, buf: &mut VecDeque<(f32, f32)>) -> Result<bool, String> {
        if self.eof {
            return Ok(false);
        }
        let mut flags = 0u32;
        let mut sample = None;
        unsafe {
            self.reader
                .ReadSample(
                    MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32,
                    0,
                    None,
                    Some(&mut flags),
                    None,
                    Some(&mut sample),
                )
                .map_err(|e| format!("ReadSample: {e}"))?;
        }
        if (flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32) != 0 {
            self.eof = true;
        }
        let Some(sample) = sample else {
            return Ok(!self.eof);
        };
        unsafe {
            let media_buf = sample
                .ConvertToContiguousBuffer()
                .map_err(|e| format!("Buffer: {e}"))?;
            let mut ptr = std::ptr::null_mut();
            let mut len = 0u32;
            media_buf
                .Lock(&mut ptr, None, Some(&mut len))
                .map_err(|e| format!("Lock: {e}"))?;
            let ch = self.channels as usize;
            let float_count = (len as usize) / 4;
            if !ptr.is_null() && float_count >= ch {
                let floats = std::slice::from_raw_parts(ptr as *const f32, float_count);
                let frames = float_count / ch;
                buf.reserve(frames);
                if ch == 1 {
                    for &s in &floats[..frames] {
                        buf.push_back((s, s));
                    }
                } else {
                    for f in 0..frames {
                        buf.push_back((floats[f * ch], floats[f * ch + 1]));
                    }
                }
            }
            let _ = media_buf.Unlock();
        }
        Ok(!self.eof || !buf.is_empty())
    }
}

struct Shared {
    playing: AtomicBool,
    stop: AtomicBool,
    rate_bits: AtomicU64,
    vol_bits: AtomicU64,
    pos_bits: AtomicU64,
    dur_bits: AtomicU64,
    seek_bits: AtomicU64,
    seek_pending: AtomicBool,
}

impl Shared {
    fn load_f64(a: &AtomicU64) -> f64 {
        f64::from_bits(a.load(Ordering::Relaxed))
    }
    fn store_f64(a: &AtomicU64, v: f64) {
        a.store(v.to_bits(), Ordering::Relaxed);
    }
}

pub struct VarispeedPlayer {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

struct OutFormat {
    sample_rate: u32,
    channels: usize,
    is_float: bool,
    bits: u16,
}

unsafe fn parse_mix_format(pwfx: *const WAVEFORMATEX) -> OutFormat {
    let wfx = &*pwfx;
    let mut is_float = wfx.wFormatTag == WAVE_FORMAT_IEEE_FLOAT_TAG;
    if wfx.wFormatTag == WAVE_FORMAT_EXTENSIBLE_TAG {
        let ext = &*(pwfx as *const WAVEFORMATEXTENSIBLE);
        let sub = ext.SubFormat;
        is_float = sub == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;
    }
    OutFormat {
        sample_rate: wfx.nSamplesPerSec.max(8000),
        channels: (wfx.nChannels as usize).max(1),
        is_float,
        bits: wfx.wBitsPerSample,
    }
}

fn emit_evt(tx: &Sender<(usize, Event)>, hwnd: usize, id: usize, e: Event) {
    if tx.send((id, e)).is_ok() && hwnd != 0 {
        unsafe {
            PostMessageW(hwnd as _, crate::AUDIO, 0, 0);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_audio_loop(
    shared: Arc<Shared>,
    track: Track,
    start_pos: f64,
    hwnd: usize,
    id: usize,
    tx: Sender<(usize, Event)>,
) {
    let com_ok = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() };
    let res = run_audio_inner(&shared, &track, start_pos, hwnd, id, &tx);
    if let Err(e) = res {
        if !shared.stop.load(Ordering::Relaxed) {
            emit_evt(&tx, hwnd, id, Event::Error(e));
        }
    }
    if com_ok {
        unsafe { CoUninitialize() };
    }
}

fn run_audio_inner(
    shared: &Shared,
    track: &Track,
    start_pos: f64,
    hwnd: usize,
    id: usize,
    tx: &Sender<(usize, Event)>,
) -> Result<(), String> {
    let local_path = resolve_local_source(track)?;
    if shared.stop.load(Ordering::Relaxed) {
        return Ok(());
    }
    let mut dec = MfDecoder::open(&local_path)?;
    let dur = if dec.duration_secs > 0.0 {
        dec.duration_secs
    } else {
        track.seconds as f64
    };
    Shared::store_f64(&shared.dur_bits, dur);

    let mut cur_src_pos = start_pos.max(0.0);
    if cur_src_pos > 0.1 {
        dec.seek(cur_src_pos);
    }
    Shared::store_f64(&shared.pos_bits, cur_src_pos);

    let (client, render, out_fmt, buf_frames) = unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| format!("WASAPI enum: {e}"))?;
        let device = enumerator
            .GetDefaultAudioEndpoint(eRender, eMultimedia)
            .map_err(|e| format!("Audio endpoint: {e}"))?;
        let client: IAudioClient = device
            .Activate(CLSCTX_INPROC_SERVER, None)
            .map_err(|e| format!("AudioClient: {e}"))?;
        let pwfx = client
            .GetMixFormat()
            .map_err(|e| format!("MixFormat: {e}"))?;
        let out_fmt = parse_mix_format(pwfx);
        let init_res = client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            0,
            600_000, // 60 ms buffer
            0,
            pwfx,
            None,
        );
        CoTaskMemFree(Some(pwfx.cast()));
        init_res.map_err(|e| format!("AudioClient init: {e}"))?;
        let buf_frames = client
            .GetBufferSize()
            .map_err(|e| format!("BufferSize: {e}"))?;
        let render: IAudioRenderClient = client
            .GetService()
            .map_err(|e| format!("RenderClient: {e}"))?;
        client
            .Start()
            .map_err(|e| format!("AudioClient start: {e}"))?;
        (client, render, out_fmt, buf_frames)
    };

    let mut pcm: VecDeque<(f32, f32)> = VecDeque::with_capacity(16384);
    let mut frac_pos: f64 = 1.0; // start at index 1 so [0, 1, 2, 3] are available for Catmull-Rom
    pcm.push_back((0.0, 0.0));

    let mut cur_vol = Shared::load_f64(&shared.vol_bits) as f32;
    let mut cur_rate = Shared::load_f64(&shared.rate_bits).clamp(0.25, 2.0);
    let src_sr = dec.sample_rate as f64;
    let out_sr = out_fmt.sample_rate as f64;

    emit_evt(tx, hwnd, id, Event::StateChanged);

    let mut ended = false;
    while !shared.stop.load(Ordering::Relaxed) {
        if shared.seek_pending.swap(false, Ordering::AcqRel) {
            let target_s = Shared::load_f64(&shared.seek_bits).clamp(0.0, dur.max(0.0));
            dec.seek(target_s);
            pcm.clear();
            pcm.push_back((0.0, 0.0));
            frac_pos = 1.0;
            cur_src_pos = target_s;
            Shared::store_f64(&shared.pos_bits, cur_src_pos);
        }

        let padding = unsafe { client.GetCurrentPadding().unwrap_or(0) };
        let avail = buf_frames.saturating_sub(padding);
        if avail < (out_fmt.sample_rate / 120).max(64) {
            std::thread::sleep(Duration::from_millis(8));
            continue;
        }

        let playing = shared.playing.load(Ordering::Relaxed);
        let target_vol = if playing {
            Shared::load_f64(&shared.vol_bits) as f32
        } else {
            0.0
        };
        let target_rate = Shared::load_f64(&shared.rate_bits).clamp(0.25, 2.0);

        // Pre-fill enough PCM frames ahead for smooth Catmull-Rom interpolation
        if playing {
            let needed = ((avail as f64) * (src_sr / out_sr) * target_rate.max(cur_rate)).ceil()
                as usize
                + 16;
            while pcm.len() < needed && !dec.eof {
                if !dec.read_chunk(&mut pcm)? {
                    break;
                }
            }
        }

        let data_ptr = unsafe {
            render
                .GetBuffer(avail)
                .map_err(|e| format!("Render GetBuffer: {e}"))?
        };

        let ch = out_fmt.channels;
        for f in 0..avail as usize {
            cur_vol += (target_vol - cur_vol) * 0.008;
            cur_rate += (target_rate - cur_rate) * 0.004;

            let (l, r) = if playing {
                let idx = frac_pos.floor() as usize;
                if idx + 2 >= pcm.len() {
                    if dec.eof {
                        ended = true;
                        (0.0, 0.0)
                    } else {
                        (0.0, 0.0)
                    }
                } else {
                    let t = (frac_pos - idx as f64) as f32;
                    let s0 = pcm[idx.saturating_sub(1)];
                    let s1 = pcm[idx];
                    let s2 = pcm[idx + 1];
                    let s3 = pcm[(idx + 2).min(pcm.len() - 1)];
                    let l = catmull_rom(s0.0, s1.0, s2.0, s3.0, t) * cur_vol;
                    let r = catmull_rom(s0.1, s1.1, s2.1, s3.1, t) * cur_vol;
                    let step = (src_sr / out_sr) * cur_rate;
                    frac_pos += step;
                    cur_src_pos += step / src_sr;
                    (l.clamp(-1.0, 1.0), r.clamp(-1.0, 1.0))
                }
            } else {
                (0.0, 0.0)
            };

            unsafe {
                if out_fmt.is_float && out_fmt.bits == 32 {
                    let out =
                        std::slice::from_raw_parts_mut(data_ptr as *mut f32, (avail as usize) * ch);
                    let base = f * ch;
                    out[base] = l;
                    if ch >= 2 {
                        out[base + 1] = r;
                        for extra in 2..ch {
                            out[base + extra] = 0.0;
                        }
                    }
                } else if !out_fmt.is_float && out_fmt.bits == 16 {
                    let out =
                        std::slice::from_raw_parts_mut(data_ptr as *mut i16, (avail as usize) * ch);
                    let base = f * ch;
                    out[base] = (l * 32767.0) as i16;
                    if ch >= 2 {
                        out[base + 1] = (r * 32767.0) as i16;
                        for extra in 2..ch {
                            out[base + extra] = 0;
                        }
                    }
                } else if out_fmt.bits == WAVE_FORMAT_PCM as u16 {
                    // Fallback silence for exotic formats
                }
            }
        }

        unsafe {
            let _ = render.ReleaseBuffer(avail, 0);
        }

        // Discard already consumed PCM samples (keeping 1 history sample before floor(frac_pos))
        let drop_n = (frac_pos.floor() as usize).saturating_sub(1);
        if drop_n > 0 && drop_n < pcm.len() {
            pcm.drain(..drop_n);
            frac_pos -= drop_n as f64;
        }
        Shared::store_f64(&shared.pos_bits, cur_src_pos.min(dur.max(cur_src_pos)));

        if ended {
            shared.playing.store(false, Ordering::Relaxed);
            emit_evt(tx, hwnd, id, Event::End);
            break;
        }
    }

    unsafe {
        let _ = client.Stop();
    }
    Ok(())
}

impl VarispeedPlayer {
    #[allow(clippy::too_many_arguments)]
    pub fn open(
        hwnd: usize,
        id: usize,
        track: Track,
        vol: u8,
        rate: f64,
        normalize: bool,
        start_pos: f64,
        start_playing: bool,
        tx: Sender<(usize, Event)>,
    ) -> Self {
        let eff_vol = effective_volume(vol, normalize, track.gain_db);
        let shared = Arc::new(Shared {
            playing: AtomicBool::new(start_playing),
            stop: AtomicBool::new(false),
            rate_bits: AtomicU64::new(rate.clamp(0.25, 2.0).to_bits()),
            vol_bits: AtomicU64::new(eff_vol.to_bits()),
            pos_bits: AtomicU64::new(start_pos.max(0.0).to_bits()),
            dur_bits: AtomicU64::new((track.seconds as f64).to_bits()),
            seek_bits: AtomicU64::new(0.0_f64.to_bits()),
            seek_pending: AtomicBool::new(false),
        });
        let s2 = shared.clone();
        let thread = std::thread::spawn(move || {
            run_audio_loop(s2, track, start_pos, hwnd, id, tx);
        });
        Self {
            shared,
            thread: Some(thread),
        }
    }

    pub fn set_volume(&self, vol: u8, normalize: bool, gain_db: Option<f32>) {
        Shared::store_f64(
            &self.shared.vol_bits,
            effective_volume(vol, normalize, gain_db),
        );
    }

    pub fn set_rate(&self, rate: f64) {
        Shared::store_f64(&self.shared.rate_bits, rate.clamp(0.25, 2.0));
    }

    pub fn toggle(&self) {
        let was = self.shared.playing.load(Ordering::Relaxed);
        self.shared.playing.store(!was, Ordering::Relaxed);
    }

    pub fn seek_ratio(&self, r: f64) {
        let dur = Shared::load_f64(&self.shared.dur_bits);
        if dur > 0.0 {
            Shared::store_f64(&self.shared.seek_bits, dur * r.clamp(0.0, 1.0));
            self.shared.seek_pending.store(true, Ordering::Release);
        }
    }

    pub fn position(&self) -> (f64, f64, bool) {
        (
            Shared::load_f64(&self.shared.pos_bits),
            Shared::load_f64(&self.shared.dur_bits),
            self.shared.playing.load(Ordering::Relaxed),
        )
    }

    pub fn close(mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for VarispeedPlayer {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catmull_rom_interpolates_smoothly() {
        let mid = catmull_rom(0.0, 0.5, 1.0, 0.5, 0.5);
        assert!(mid > 0.7 && mid < 0.9, "mid={mid}");
        assert!((catmull_rom(0.0, 0.25, 0.75, 1.0, 0.0) - 0.25).abs() < 1e-6);
        assert!((catmull_rom(0.0, 0.25, 0.75, 1.0, 1.0) - 0.75).abs() < 1e-6);
    }

    #[test]
    fn varispeed_decodes_wav_at_quarter_speed() {
        let file = std::env::temp_dir().join(format!("vka-vs-test-{}.wav", std::process::id()));
        // 0.2s 16kHz 16-bit mono silence WAV
        let n_samples = 3200u32;
        let data_bytes = n_samples * 2;
        let mut wav = Vec::from(*b"RIFF");
        wav.extend((36 + data_bytes).to_le_bytes());
        wav.extend(b"WAVEfmt ");
        wav.extend(16_u32.to_le_bytes());
        wav.extend(1_u16.to_le_bytes());
        wav.extend(1_u16.to_le_bytes());
        wav.extend(16000_u32.to_le_bytes());
        wav.extend(32000_u32.to_le_bytes());
        wav.extend(2_u16.to_le_bytes());
        wav.extend(16_u16.to_le_bytes());
        wav.extend(b"data");
        wav.extend(data_bytes.to_le_bytes());
        wav.resize((44 + data_bytes) as usize, 0);
        fs::write(&file, wav).unwrap();

        let (tx, rx) = std::sync::mpsc::channel();
        let vp = VarispeedPlayer::open(
            0,
            7,
            Track {
                path: file.to_string_lossy().to_string(),
                ..Default::default()
            },
            0,
            0.25,
            false,
            0.0,
            true,
            tx,
        );
        let mut ended = false;
        let mut err = None;
        for _ in 0..40 {
            if let Ok((7, e)) = rx.recv_timeout(Duration::from_millis(100)) {
                match e {
                    Event::End => {
                        ended = true;
                        break;
                    }
                    Event::Error(m) => {
                        err = Some(m);
                        break;
                    }
                    _ => {}
                }
            }
        }
        vp.close();
        let _ = fs::remove_file(&file);
        assert!(err.is_none(), "varispeed error: {err:?}");
        assert!(
            ended,
            "expected 0.2s WAV at 0.25x (~0.8s) to finish cleanly"
        );
    }
}

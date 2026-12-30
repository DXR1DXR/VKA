#![windows_subsystem = "windows"]
mod app;
mod auth;
mod captcha_view;
mod discord;
mod library;
mod lyrics;
mod player;
mod qr;
mod queue;
mod settings;
mod stats;
mod taskbar;
mod ui;
mod updater;
mod varispeed;
mod vk;
use app::{Action, App, Modal, Page};
use player::Command;
use std::{
    cell::RefCell,
    mem::{size_of, zeroed},
    path::PathBuf,
    ptr::{null, null_mut},
    sync::atomic::{AtomicU32, Ordering},
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::{Dwm::DwmSetWindowAttribute, Gdi::*},
    System::{
        Com::*,
        DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData},
        LibraryLoader::GetModuleHandleW,
        Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE},
    },
    UI::{
        Controls::Dialogs::*, HiDpi::*, Input::KeyboardAndMouse::*, Shell::*,
        WindowsAndMessaging::*,
    },
};

const AUDIO: u32 = WM_APP + 1;
const BATCH: u32 = WM_APP + 2;
const OPEN_FILE: u32 = WM_APP + 3;
const SAVE_FILE: u32 = WM_APP + 4;
const TRAY: u32 = WM_APP + 6;
const CLASS: &str = "VKA.Desktop.1";
static TASKBAR_CREATED_MSG: AtomicU32 = AtomicU32::new(0);

pub fn copy_to_clipboard(h: usize, text: &str) -> bool {
    unsafe {
        if OpenClipboard(h as HWND) == 0 {
            return false;
        }
        EmptyClipboard();
        let w = wide(text);
        let bytes = w.len() * 2;
        let mem = GlobalAlloc(GMEM_MOVEABLE, bytes);
        if mem.is_null() {
            CloseClipboard();
            return false;
        }
        let ptr = GlobalLock(mem) as *mut u16;
        if ptr.is_null() {
            CloseClipboard();
            return false;
        }
        std::ptr::copy_nonoverlapping(w.as_ptr(), ptr, w.len());
        GlobalUnlock(mem);
        let ok = !SetClipboardData(13, mem).is_null();
        CloseClipboard();
        ok
    }
}

thread_local! {
    static STATE: RefCell<Option<App>> = const { RefCell::new(None) };
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn post(h: HWND, msg: u32, w: usize, l: isize) {
    unsafe {
        PostMessageW(h, msg, w, l);
    }
}

fn change(f: impl FnOnce(&mut App)) {
    STATE.with(|slot| {
        if let Ok(mut cell) = slot.try_borrow_mut() {
            if let Some(a) = cell.as_mut() {
                f(a)
            }
        }
    })
}

fn refresh(h: HWND) {
    unsafe {
        InvalidateRect(h, null(), 0);
    }
}

fn alert(h: HWND, s: &str) {
    unsafe {
        MessageBoxW(
            h,
            wide(s).as_ptr(),
            wide("VKA").as_ptr(),
            MB_OK | MB_ICONWARNING,
        );
    }
}

fn tray(h: HWND, icon: HICON, op: u32) -> bool {
    unsafe {
        let mut d: NOTIFYICONDATAW = zeroed();
        d.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        d.hWnd = h;
        d.uID = 1;
        d.uFlags = NIF_ICON | NIF_TIP | NIF_MESSAGE;
        d.uCallbackMessage = TRAY;
        d.hIcon = icon;
        let s = wide("VKA • VKAudio");
        d.szTip[..s.len()].copy_from_slice(&s);
        Shell_NotifyIconW(op, &d) != 0
    }
}

fn choose(h: HWND, save: bool) -> Vec<PathBuf> {
    unsafe {
        let mut buf = vec![0u16; 65536];
        let filter = wide(if save {
            "Плейлист UTF-8\0*.m3u8\0"
        } else {
            "Музыка и плейлисты\0*.mp3;*.flac;*.wav;*.wma;*.aac;*.m4a;*.ogg;*.opus;*.m3u;*.m3u8\0"
        });
        let ext = wide("m3u8");
        let mut o: OPENFILENAMEW = zeroed();
        o.lStructSize = size_of::<OPENFILENAMEW>() as u32;
        o.hwndOwner = h;
        o.lpstrFilter = filter.as_ptr();
        o.nFilterIndex = 1;
        o.lpstrFile = buf.as_mut_ptr();
        o.nMaxFile = buf.len() as u32;
        o.lpstrDefExt = if save { ext.as_ptr() } else { null() };
        o.Flags = OFN_EXPLORER
            | OFN_NOCHANGEDIR
            | OFN_PATHMUSTEXIST
            | if save {
                OFN_OVERWRITEPROMPT
            } else {
                OFN_ALLOWMULTISELECT | OFN_FILEMUSTEXIST
            };
        if (if save {
            GetSaveFileNameW(&mut o)
        } else {
            GetOpenFileNameW(&mut o)
        }) == 0
        {
            return vec![];
        }
        let mut parts = buf
            .split(|&v| v == 0)
            .take_while(|v| !v.is_empty())
            .map(|v| PathBuf::from(String::from_utf16_lossy(v)));
        let Some(first) = parts.next() else {
            return vec![];
        };
        let files: Vec<_> = parts.map(|p| first.join(p)).collect();
        if files.is_empty() {
            vec![first]
        } else {
            files
        }
    }
}

fn restore(h: HWND) {
    unsafe {
        ShowWindow(h, SW_RESTORE);
        SetForegroundWindow(h);
    }
}

fn rgb_ref(c: u32) -> u32 {
    ((c & 255) << 16) | (c & 65280) | (c >> 16)
}

fn key(a: &mut App, key: u16) {
    if a.modal != Modal::None {
        if key == VK_ESCAPE {
            a.act(Action::ModalCancel, 0);
        } else if key == VK_RETURN {
            a.act(Action::ModalConfirm, 0);
        }
        return;
    }
    let ctrl = unsafe { GetKeyState(VK_CONTROL.into()) < 0 };
    if ctrl {
        match key {
            VK_O => a.act(Action::Add, 0),
            VK_F => {
                a.lyrics_open = false;
                if a.page.is_vk() && a.account.is_some() {
                    a.go(Page::VkSearch);
                } else {
                    a.search = true;
                }
            }
            VK_S if !a.page.is_vk() && !matches!(a.page, Page::Settings | Page::Stats) => {
                a.act(Action::Export, 0)
            }
            _ => {}
        }
        return;
    }
    if a.search {
        match key {
            VK_ESCAPE => {
                a.search = false;
                a.query.clear();
                a.filter();
            }
            VK_BACK => {
                a.query.pop();
                if a.page != Page::VkSearch {
                    a.filter();
                }
            }
            VK_RETURN => {
                a.search = false;
                if a.page == Page::VkSearch {
                    a.fetch();
                } else if let Some(&i) = a.shown.first() {
                    a.act(Action::Play(i), 0);
                }
            }
            _ => {}
        }
        return;
    }
    let step = a.settings.seek_step_secs as f64;
    match key {
        VK_SPACE => a.act(Action::Toggle, 0),
        VK_LEFT | VK_RIGHT if a.duration > 0.0 => a.audio.send(Command::Seek(
            (a.pos + if key == VK_LEFT { -step } else { step }) / a.duration,
        )),
        VK_UP | VK_DOWN => {
            a.volume = (a.volume as i32 + if key == VK_UP { 5 } else { -5 }).clamp(0, 100) as u8;
            if a.volume > 0 {
                a.muted_prev_vol = None;
            }
            a.audio.send(Command::Volume(a.volume));
        }
        VK_ESCAPE => {
            if a.lyrics_open {
                a.lyrics_open = false;
            } else {
                a.query.clear();
                a.filter();
            }
        }
        _ => {}
    }
}

unsafe fn show_track_context_menu(h: HWND, x: i32, y: i32) {
    let mut snapshot = None;
    change(|a| {
        let Some(row_idx) = a.row_at(x, y) else {
            return;
        };
        let Some(t) = a.visible_tracks().get(row_idx).cloned() else {
            return;
        };
        let is_selected = a.selected(row_idx);
        let playing = a.playing;
        let is_vk_mine = a.section == vk::Section::Mine;
        let my_uid = a.account.as_ref().map(|acc| acc.id);
        let liked = a.library.liked.contains(&t.path);
        let has_saved = !t.remote() || a.library.saved_cache.contains_key(&t.path);
        let playlists = a.my_playlists.clone();
        snapshot = Some((
            row_idx,
            t,
            is_selected,
            playing,
            is_vk_mine,
            my_uid,
            liked,
            has_saved,
            playlists,
        ));
    });
    let Some((row_idx, t, is_selected, playing, is_vk_mine, my_uid, liked, has_saved, playlists)) =
        snapshot
    else {
        return;
    };

    let menu = CreatePopupMenu();
    let mut sub_pl: HMENU = null_mut();
    const ID_PLAY: usize = 101;
    const ID_PLAY_NEXT: usize = 102;
    const ID_ADD_VK: usize = 103;
    const ID_DEL_VK: usize = 104;
    const ID_SIMILAR: usize = 105;
    const ID_LYRICS: usize = 106;
    const ID_LIKE: usize = 107;
    const ID_REMOVE_LOCAL: usize = 108;
    const ID_REVEAL: usize = 109;
    const ID_COPY: usize = 110;
    const ID_PL_RENAME: usize = 111;
    const ID_PL_DELETE: usize = 112;
    const ID_PL_ADD_BASE: usize = 1000;

    if let Some(vk::Section::Album { owner, .. }) = &t.album {
        AppendMenuW(menu, MF_STRING, ID_PLAY, wide("Открыть плейлист").as_ptr());
        if my_uid == Some(*owner) {
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
            AppendMenuW(
                menu,
                MF_STRING,
                ID_PL_RENAME,
                wide("Переименовать…").as_ptr(),
            );
            AppendMenuW(
                menu,
                MF_STRING,
                ID_PL_DELETE,
                wide("Удалить плейлист").as_ptr(),
            );
        }
    } else if t.album.is_some() {
        AppendMenuW(menu, MF_STRING, ID_PLAY, wide("Открыть").as_ptr());
    } else {
        let play_lbl = if is_selected && playing {
            "Пауза"
        } else {
            "Воспроизвести"
        };
        AppendMenuW(menu, MF_STRING, ID_PLAY, wide(play_lbl).as_ptr());
        AppendMenuW(
            menu,
            MF_STRING,
            ID_PLAY_NEXT,
            wide("Играть следующим").as_ptr(),
        );
        AppendMenuW(menu, MF_SEPARATOR, 0, null());

        if t.remote() {
            if is_vk_mine {
                AppendMenuW(
                    menu,
                    MF_STRING,
                    ID_DEL_VK,
                    wide("Удалить из «Моей музыки»").as_ptr(),
                );
            } else {
                AppendMenuW(
                    menu,
                    MF_STRING,
                    ID_ADD_VK,
                    wide("Добавить в «Мою музыку»").as_ptr(),
                );
            }
            if !playlists.is_empty() {
                sub_pl = CreatePopupMenu();
                for (idx, (_, _, name)) in playlists.iter().take(40).enumerate() {
                    AppendMenuW(sub_pl, MF_STRING, ID_PL_ADD_BASE + idx, wide(name).as_ptr());
                }
                AppendMenuW(
                    menu,
                    MF_POPUP,
                    sub_pl as usize,
                    wide("Добавить в плейлист").as_ptr(),
                );
            }
            AppendMenuW(
                menu,
                MF_STRING,
                ID_SIMILAR,
                wide("Похожие треки (радио)").as_ptr(),
            );
        } else {
            AppendMenuW(
                menu,
                MF_STRING,
                ID_LIKE,
                wide(if liked {
                    "Убрать из избранного"
                } else {
                    "В избранное"
                })
                .as_ptr(),
            );
            AppendMenuW(
                menu,
                MF_STRING,
                ID_REMOVE_LOCAL,
                wide("Удалить из медиатеки").as_ptr(),
            );
        }

        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        AppendMenuW(menu, MF_STRING, ID_LYRICS, wide("Текст песни").as_ptr());
        AppendMenuW(
            menu,
            MF_STRING,
            ID_COPY,
            wide("Копировать название").as_ptr(),
        );
        if has_saved {
            AppendMenuW(
                menu,
                MF_STRING,
                ID_REVEAL,
                wide("Показать в проводнике").as_ptr(),
            );
        }
    }

    let mut pt: POINT = zeroed();
    GetCursorPos(&mut pt);
    SetForegroundWindow(h);
    let cmd = TrackPopupMenu(
        menu,
        TPM_RETURNCMD | TPM_RIGHTBUTTON,
        pt.x,
        pt.y,
        0,
        h,
        null(),
    ) as usize;
    if !sub_pl.is_null() {
        DestroyMenu(sub_pl);
    }
    DestroyMenu(menu);

    match cmd {
        ID_PLAY => change(|a| a.act(Action::Play(row_idx), 0)),
        ID_PLAY_NEXT => change(|a| a.act(Action::PlayNext(row_idx), 0)),
        ID_ADD_VK => change(|a| a.act(Action::AddVkTrack(row_idx), 0)),
        ID_DEL_VK => change(|a| a.act(Action::DeleteVkTrack(row_idx), 0)),
        ID_SIMILAR => change(|a| a.act(Action::SimilarTracks(row_idx), 0)),
        ID_LYRICS => change(|a| a.act(Action::OpenTrackLyrics(row_idx), 0)),
        ID_LIKE => change(|a| a.act(Action::Like(row_idx), 0)),
        ID_REMOVE_LOCAL => change(|a| a.act(Action::Remove(row_idx), 0)),
        ID_REVEAL => change(|a| a.reveal_track_file(row_idx)),
        ID_COPY => change(|a| a.copy_track_title(row_idx)),
        ID_PL_RENAME => {
            if let Some(vk::Section::Album {
                owner, id, name, ..
            }) = t.album
            {
                change(|a| a.open_playlist_rename(owner, id, name));
            }
        }
        ID_PL_DELETE => {
            if let Some(vk::Section::Album {
                owner, id, name, ..
            }) = t.album
            {
                change(|a| a.open_playlist_delete(owner, id, name));
            }
        }
        c if c >= ID_PL_ADD_BASE => {
            if let Some((pl_o, pl_id, _)) = playlists.get(c - ID_PL_ADD_BASE) {
                let (o, id) = (*pl_o, *pl_id);
                change(|a| a.act(Action::AddTrackToPlaylist(row_idx, o, id), 0));
            }
        }
        _ => {}
    }
    refresh(h);
}

unsafe extern "system" fn window(h: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    let tb_msg = TASKBAR_CREATED_MSG.load(Ordering::Relaxed);
    if tb_msg != 0 && msg == tb_msg {
        change(|a| a.taskbar.init(h, a.playing));
        return 0;
    }
    match msg {
        WM_COMMAND => {
            let code = ((wp >> 16) & 0xFFFF) as u16;
            let id = (wp & 0xFFFF) as u32;
            if code == taskbar::THBN_CLICKED {
                change(|a| {
                    match id {
                        taskbar::BTN_PREV => a.act(Action::Prev, 0),
                        taskbar::BTN_TOGGLE => a.act(Action::Toggle, 0),
                        taskbar::BTN_NEXT => a.act(Action::Next, 0),
                        _ => {}
                    }
                    a.tick();
                });
                refresh(h);
                return 0;
            }
            return DefWindowProcW(h, msg, wp, lp);
        }
        WM_GETMINMAXINFO => {
            let m = &mut *(lp as *mut MINMAXINFO);
            let dpi = GetDpiForWindow(h) as i32;
            m.ptMinTrackSize = POINT {
                x: 920 * dpi / 96,
                y: 620 * dpi / 96,
            };
        }
        WM_DPICHANGED => {
            let r = *(lp as *const RECT);
            change(|a| {
                a.scale = (wp & 65535) as f64 / 96.0;
                auth::update_font(a.edit_primary, a.scale);
                auth::update_font(a.edit_secret, a.scale);
            });
            SetWindowPos(
                h,
                null_mut(),
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        WM_SHOWWINDOW => {
            if wp != 0 {
                post(h, WM_TIMER, 1, 0);
            } else {
                KillTimer(h, 1);
            }
            return DefWindowProcW(h, msg, wp, lp);
        }
        WM_SIZE => {
            change(|a| {
                let mut r = zeroed();
                GetClientRect(h, &mut r);
                if r.right > 0 && r.bottom > 0 {
                    a.w = (r.right as f64 / a.scale).ceil() as i32;
                    a.h = (r.bottom as f64 / a.scale).ceil() as i32;
                    a.offset = a.offset.min(a.max_offset());
                    a.maybe_lazy_load();
                }
                auth::layout(a);
                a.pictures();
                a.tick();
            });
            refresh(h);
        }
        WM_CTLCOLOREDIT => {
            let dc = wp as HDC;
            let mut text = 0xF2F2F2;
            let mut bg = 0x1F1F1F;
            change(|a| {
                let p = a.settings.theme.palette();
                text = p.text;
                bg = p.surface_hi;
            });
            SetTextColor(dc, rgb_ref(text));
            SetBkColor(dc, rgb_ref(bg));
            SetDCBrushColor(dc, rgb_ref(bg));
            return GetStockObject(DC_BRUSH) as isize;
        }
        WM_ERASEBKGND => return 1,
        WM_PAINT => {
            let mut p = zeroed();
            let dc = BeginPaint(h, &mut p);
            change(|a| {
                if a.w > 0 && a.h > 0 {
                    ui::paint(a, dc);
                }
            });
            EndPaint(h, &p);
        }
        WM_TIMER if wp == 2 => change(|a| a.poll_qr()),
        WM_TIMER => change(|a| a.audio.send(Command::Poll)),
        AUDIO | BATCH => {
            change(|a| {
                if msg == AUDIO {
                    a.events();
                } else {
                    a.results();
                }
                a.tick();
            });
            if IsWindowVisible(h) != 0 && IsIconic(h) == 0 {
                refresh(h);
            }
        }
        WM_MOUSEMOVE | WM_LBUTTONDOWN => {
            if msg == WM_LBUTTONDOWN {
                SetFocus(h);
            }
            let mut capture = false;
            change(|a| {
                let x = ((lp as i16) as f64 / a.scale) as i32;
                let y = ((lp >> 16) as i16 as f64 / a.scale) as i32;
                if msg == WM_MOUSEMOVE {
                    if let Some(drag) = a.dragging {
                        if wp & 1 != 0 {
                            a.act_drag(drag, x, y);
                            refresh(h);
                            return;
                        } else {
                            a.dragging = None;
                            if matches!(drag, Action::SpeedBar | Action::SpeedBarSettings) {
                                a.commit_speed_preview();
                            }
                        }
                    }
                }
                let hit = a.hit(x, y);
                if hit.is_some() {
                    SetCursor(LoadCursorW(null_mut(), IDC_HAND));
                }
                if a.hover != hit {
                    a.hover = hit;
                    refresh(h);
                }
                if msg == WM_LBUTTONDOWN {
                    if !matches!(hit, Some(Action::Search | Action::Clear)) {
                        a.search = false;
                    }
                    if let Some(act) = hit {
                        if matches!(
                            act,
                            Action::Seek
                                | Action::Volume
                                | Action::SpeedBar
                                | Action::SpeedBarSettings
                                | Action::ScrollTrack
                                | Action::ScrollSettings
                                | Action::ScrollStats
                                | Action::ScrollLyrics
                        ) {
                            a.dragging = Some(act);
                            capture = true;
                            a.act_drag(act, x, y);
                        } else {
                            a.act(act, x);
                        }
                    }
                    a.tick();
                    refresh(h);
                }
            });
            if capture {
                SetCapture(h);
            }
        }
        WM_LBUTTONUP => {
            let mut had = false;
            change(|a| {
                if let Some(drag) = a.dragging.take() {
                    had = true;
                    if matches!(drag, Action::SpeedBar | Action::SpeedBarSettings) {
                        a.commit_speed_preview();
                    }
                }
            });
            if had {
                ReleaseCapture();
                refresh(h);
            }
        }
        WM_RBUTTONUP => {
            let mut scale = 1.0;
            let mut reset_speed = false;
            change(|a| {
                scale = a.scale;
                let x = ((lp as i16) as f64 / scale) as i32;
                let y = ((lp >> 16) as i16 as f64 / scale) as i32;
                if matches!(
                    a.hit(x, y),
                    Some(Action::SpeedBar | Action::SpeedBarSettings)
                ) {
                    a.reset_speed();
                    reset_speed = true;
                }
            });
            if reset_speed {
                refresh(h);
                return 0;
            }
            let x = ((lp as i16) as f64 / scale) as i32;
            let y = ((lp >> 16) as i16 as f64 / scale) as i32;
            show_track_context_menu(h, x, y);
        }
        WM_MOUSEWHEEL => {
            change(|a| {
                let up = (wp >> 16) as i16 > 0;
                if a.modal != Modal::None {
                    return;
                }
                if a.lyrics_open {
                    let delta = if up { -48 } else { 48 };
                    let max_scroll = a.lyrics_max_scroll();
                    a.lyrics_scroll = (a.lyrics_scroll + delta).clamp(0, max_scroll);
                } else if a.page == Page::Settings {
                    let delta = if up { -48 } else { 48 };
                    let max_scroll = a.settings_max_scroll();
                    a.settings_scroll = (a.settings_scroll + delta).clamp(0, max_scroll);
                } else if a.page == Page::Stats {
                    let delta = if up { -48 } else { 48 };
                    let max_scroll = a.stats_max_scroll();
                    a.stats_scroll = (a.stats_scroll + delta).clamp(0, max_scroll);
                } else {
                    a.offset = if up {
                        a.offset.saturating_sub(3)
                    } else {
                        (a.offset + 3).min(a.max_offset())
                    };
                    a.maybe_lazy_load();
                    a.pictures();
                }
            });
            refresh(h);
        }
        WM_KEYDOWN => {
            if matches!(
                wp as u16,
                VK_MEDIA_PLAY_PAUSE | VK_MEDIA_NEXT_TRACK | VK_MEDIA_PREV_TRACK
            ) {
                return DefWindowProcW(h, msg, wp, lp);
            }
            change(|a| {
                if !a.page.is_vk() || a.account.is_some() {
                    key(a, wp as u16);
                }
            });
            refresh(h);
        }
        WM_CHAR => {
            change(|a| {
                if a.search && a.query.len() < 200 {
                    if let Some(c) = char::from_u32(wp as u32).filter(|c| !c.is_control()) {
                        a.query.push(c);
                        if a.page != Page::VkSearch {
                            a.filter();
                        }
                    }
                }
            });
            refresh(h);
        }
        WM_APPCOMMAND => {
            let cmd = (lp >> 16) & 0xfff;
            if matches!(cmd, 11 | 12 | 14) {
                change(|a| match cmd {
                    11 => a.smart_next(true),
                    12 => a.smart_prev(true),
                    _ => a.smart_toggle(true),
                });
                refresh(h);
                return 1;
            }
            return DefWindowProcW(h, msg, wp, lp);
        }
        WM_DROPFILES => {
            let drop = wp as HDROP;
            let n = DragQueryFileW(drop, u32::MAX, null_mut(), 0);
            let mut paths = Vec::new();
            for i in 0..n {
                let len = DragQueryFileW(drop, i, null_mut(), 0);
                let mut b = vec![0u16; len as usize + 1];
                DragQueryFileW(drop, i, b.as_mut_ptr(), len + 1);
                paths.push(PathBuf::from(String::from_utf16_lossy(&b[..len as usize])));
            }
            DragFinish(drop);
            change(|a| a.import(paths));
            refresh(h);
        }
        OPEN_FILE => {
            let files = choose(h, false);
            change(|a| a.import(files));
            refresh(h);
        }
        SAVE_FILE => {
            let mut tracks = vec![];
            change(|a| {
                if !a.page.is_vk() && a.page != Page::Settings {
                    tracks = a
                        .shown
                        .iter()
                        .filter_map(|&i| a.library.tracks.get(i).map(|t| t.path.clone()))
                        .collect();
                }
            });
            if !tracks.is_empty() {
                if let Some(path) = choose(h, true).first() {
                    if !matches!(
                        path.extension().and_then(|e| e.to_str()),
                        Some("m3u8" | "m3u")
                    ) || std::fs::write(path, format!("#EXTM3U\r\n{}\r\n", tracks.join("\r\n")))
                        .is_err()
                    {
                        alert(
                            h,
                            "Не удалось сохранить плейлист. Выберите имя с расширением .m3u8.",
                        );
                    }
                }
            }
        }
        TRAY => match lp as u32 {
            WM_LBUTTONUP => restore(h),
            WM_RBUTTONUP => {
                let mut now_label: Option<String> = None;
                let mut is_playing = false;
                change(|a| {
                    now_label = a.track().map(|t| t.label());
                    is_playing = a.playing;
                });
                let menu = CreatePopupMenu();
                let mut p = zeroed();
                GetCursorPos(&mut p);
                if let Some(lbl) = now_label {
                    let short: String = if lbl.chars().count() > 42 {
                        let mut s: String = lbl.chars().take(41).collect();
                        s.push('…');
                        s
                    } else {
                        lbl
                    };
                    AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, wide(&short).as_ptr());
                    AppendMenuW(menu, MF_SEPARATOR, 0, null());
                }
                AppendMenuW(menu, MF_STRING, 1, wide("Открыть VKA").as_ptr());
                AppendMenuW(menu, MF_SEPARATOR, 0, null());
                AppendMenuW(
                    menu,
                    MF_STRING,
                    2,
                    wide(if is_playing {
                        "Пауза"
                    } else {
                        "Воспроизвести"
                    })
                    .as_ptr(),
                );
                AppendMenuW(menu, MF_STRING, 5, wide("Предыдущий").as_ptr());
                AppendMenuW(menu, MF_STRING, 3, wide("Следующий").as_ptr());
                AppendMenuW(menu, MF_SEPARATOR, 0, null());
                AppendMenuW(menu, MF_STRING, 4, wide("Выход").as_ptr());
                SetForegroundWindow(h);
                let cmd = TrackPopupMenu(
                    menu,
                    TPM_RETURNCMD | TPM_RIGHTBUTTON,
                    p.x,
                    p.y,
                    0,
                    h,
                    null(),
                );
                DestroyMenu(menu);
                match cmd {
                    1 => restore(h),
                    2 => change(|a| a.act(Action::Toggle, 0)),
                    3 => change(|a| a.act(Action::Next, 0)),
                    5 => change(|a| a.act(Action::Prev, 0)),
                    4 => {
                        change(|a| a.force_exit = true);
                        post(h, WM_CLOSE, 0, 0);
                    }
                    _ => {}
                }
                refresh(h);
            }
            _ => {}
        },
        WM_CLOSE => {
            let mut hide_instead = false;
            change(|a| {
                if a.settings.hide_to_tray_on_close && a.tray_ok && !a.force_exit {
                    hide_instead = true;
                } else {
                    a.sync_vk_broadcast(true);
                    a.discord.shutdown();
                    a.save();
                    let _ = a.settings.save();
                    auth::clear(a.edit_primary);
                    auth::clear(a.edit_secret);
                    a.audio.send(Command::Stop);
                }
            });
            if hide_instead {
                ShowWindow(h, SW_HIDE);
            } else {
                DestroyWindow(h);
            }
        }
        WM_DESTROY => {
            tray(h, null_mut(), NIM_DELETE);
            PostQuitMessage(0);
        }
        _ => return DefWindowProcW(h, msg, wp, lp),
    }
    0
}

fn main() {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let cls = wide(CLASS);
        let previous = FindWindowW(cls.as_ptr(), null());
        if !previous.is_null() {
            restore(previous);
            return;
        }
        if CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) < 0 {
            return;
        }
        let instance = GetModuleHandleW(null());
        TASKBAR_CREATED_MSG.store(
            RegisterWindowMessageW(wide("TaskbarButtonCreated").as_ptr()),
            Ordering::Relaxed,
        );
        let icon_big = LoadImageW(
            instance,
            std::ptr::without_provenance(1),
            IMAGE_ICON,
            32,
            32,
            0,
        ) as HICON;
        let icon_small = LoadImageW(
            instance,
            std::ptr::without_provenance(1),
            IMAGE_ICON,
            16,
            16,
            0,
        ) as HICON;
        let icon = if !icon_big.is_null() {
            icon_big
        } else {
            LoadIconW(instance, std::ptr::without_provenance(1))
        };
        let wc = WNDCLASSW {
            hInstance: instance,
            lpfnWndProc: Some(window),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hIcon: icon,
            lpszClassName: cls.as_ptr(),
            ..zeroed()
        };
        RegisterClassW(&wc);
        let dpi = GetDpiForSystem() as i32;
        let w = (1120 * dpi / 96).min(GetSystemMetrics(SM_CXSCREEN) - 32);
        let height = (740 * dpi / 96).min(GetSystemMetrics(SM_CYSCREEN) - 64);
        let h = CreateWindowExW(
            0,
            cls.as_ptr(),
            wide("VKA  ·  VKAudio").as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            (GetSystemMetrics(SM_CXSCREEN) - w) / 2,
            (GetSystemMetrics(SM_CYSCREEN) - height) / 2,
            w,
            height,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if h.is_null() {
            alert(h, "Не удалось открыть VKA");
            return;
        }
        if !icon_small.is_null() {
            SendMessageW(h, WM_SETICON, ICON_SMALL as usize, icon_small as isize);
        }
        if !icon_big.is_null() {
            SendMessageW(h, WM_SETICON, ICON_BIG as usize, icon_big as isize);
        }
        let mut a = App::new(h);
        let dark: i32 = if a.settings.theme.palette().is_light {
            0
        } else {
            1
        };
        DwmSetWindowAttribute(h, 20, (&dark as *const i32).cast(), 4);
        let files = std::env::args_os()
            .skip(1)
            .map(PathBuf::from)
            .collect::<Vec<_>>();
        let edit_primary = a.edit_primary;
        let edit_secret = a.edit_secret;
        if !files.is_empty() {
            a.go(Page::Local);
            a.import(files);
        } else if let Some((stored, uid)) = auth::stored() {
            a.saved = true;
            a.remember = true;
            a.sign_in(
                stored.token,
                uid,
                stored.refresh_token,
                stored.exchange_token,
                true,
            );
        }

        STATE.with(|s| *s.borrow_mut() = Some(a));
        let tray_ok = tray(
            h,
            if !icon_small.is_null() {
                icon_small
            } else {
                icon
            },
            NIM_ADD,
        );
        change(|a| a.tray_ok = tray_ok);
        DragAcceptFiles(h, 1);
        ShowWindow(h, SW_SHOW);
        change(|a| {
            a.taskbar.init(h, a.playing);
            auth::layout(a);
            if a.account.is_none() && a.page.is_vk() && !a.busy {
                a.maybe_auto_qr();
            }
            if a.settings.auto_update {
                a.check_updates(false);
            }
        });
        UpdateWindow(h);
        let mut msg = zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            if (msg.hwnd == edit_primary || msg.hwnd == edit_secret) && msg.message == WM_KEYDOWN {
                if msg.wParam == VK_RETURN as usize {
                    change(|a| {
                        if a.modal != Modal::None {
                            a.act(Action::ModalConfirm, 0);
                        } else {
                            a.act(Action::LoginSubmit, 0);
                        }
                    });
                    refresh(h);
                    continue;
                }
                if msg.wParam == VK_ESCAPE as usize {
                    let mut closed_modal = false;
                    change(|a| {
                        if a.modal != Modal::None {
                            a.act(Action::ModalCancel, 0);
                            closed_modal = true;
                        }
                    });
                    if closed_modal {
                        refresh(h);
                        continue;
                    }
                }
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        STATE.with(|s| s.borrow_mut().take());
        CoUninitialize();
    }
}

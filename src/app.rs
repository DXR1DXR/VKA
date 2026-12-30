use crate::{
    discord::{Activity, DiscordRpc},
    library::{Library, Track},
    lyrics::Lyrics,
    player::{Audio, Command, Event},
    queue::{PlayQueue, RepeatMode},
    settings::{self, Settings, Theme},
    stats::Stats,
    taskbar::Taskbar,
    vk, *,
};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{
        mpsc::{channel, Receiver, Sender},
        Arc,
    },
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Page {
    VkMine,
    VkPlaylists,
    VkForYou,
    VkFriends,
    VkSearch,
    Local,
    Liked,
    Stats,
    Settings,
}

impl Page {
    pub fn is_vk(self) -> bool {
        matches!(
            self,
            Self::VkMine | Self::VkPlaylists | Self::VkForYou | Self::VkFriends | Self::VkSearch
        )
    }

    pub fn section(self, query: &str) -> vk::Section {
        match self {
            Self::VkMine => vk::Section::Mine,
            Self::VkPlaylists => vk::Section::Playlists,
            Self::VkForYou => vk::Section::ForYou,
            Self::VkFriends => vk::Section::Friends,
            Self::VkSearch => vk::Section::Search(query.trim().to_owned()),
            _ => vk::Section::Mine,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum AuthTab {
    Phone,
    Qr,
}

#[derive(Clone, PartialEq, Eq)]
pub enum AuthStage {
    Normal,
    QrCode,
    Methods(vk::AuthSession),
    OtpCode {
        session: vk::AuthSession,
        method: vk::VerificationMethod,
        info: String,
    },
    PasswordInput {
        session: vk::AuthSession,
    },
    TwoFactor {
        session: vk::AuthSession,
        password: String,
        mask: String,
    },
    Captcha {
        login: String,
        session: Option<vk::AuthSession>,
        password: Option<String>,
        code: Option<String>,
        challenge: vk::CaptchaChallenge,
    },
}

#[derive(Clone, PartialEq, Eq)]
pub enum Modal {
    None,
    CreatePlaylist,
    RenamePlaylist {
        owner: i64,
        id: i64,
        current_name: String,
    },
    ConfirmDeletePlaylist {
        owner: i64,
        id: i64,
        name: String,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Page(Page),
    Back,
    Add,
    Toggle,
    Prev,
    Next,
    Shuffle,
    Repeat,
    Mute,
    Like(usize),
    Play(usize),
    PlayNext(usize),
    Remove(usize),
    AddVkTrack(usize),
    DeleteVkTrack(usize),
    SimilarTracks(usize),
    SimilarCurrent,
    ToggleLyrics,
    OpenTrackLyrics(usize),
    ScrollLyrics,
    SpeedBar,
    SpeedBarSettings,
    ToggleNormalize,
    ToggleVkBroadcast,
    ToggleDiscordRpc,
    OpenCreatePlaylist,
    OpenRenamePlaylist(i64, i64),
    OpenDeletePlaylist(i64, i64),
    ModalConfirm,
    ModalCancel,
    AddTrackToPlaylist(usize, i64, i64),
    ResetStats,
    ScrollStats,
    OpenGithubRepo,
    OpenGithubIssues,
    Seek,
    Volume,
    ScrollTrack,
    ScrollSettings,
    Search,
    Clear,
    AuthTab(AuthTab),
    NewQr,
    SubmitQrCode,
    LoginSubmit,
    OpenCaptchaBrowser,
    PickMethod(usize),
    SwitchToQrFromMethods,
    CancelAuthStage,
    BackToMethods,
    Remember,
    Logout,
    PlayAll,
    Refresh,
    Export,
    SetTheme(Theme),
    ToggleCompact,
    ToggleHideToTray,
    ToggleAutostart,
    CycleSeekStep,
    ToggleHighlightPlayed,
    ToggleRestoreLast,
    ToggleAutoSave,
    ToggleAutoUpdate,
    CheckUpdates,
    OpenDataFolder,
    ClearCache,
}

enum Reply {
    QrStart(u64, Result<qr::Challenge, String>),
    QrCheck(u64, Result<qr::State, String>),
    QrValidate(u64, Result<bool, String>),
    Local(Vec<Track>),
    Auth(Result<vk::Account, String>, bool),
    AuthRefreshed(Result<vk::Account, String>),
    PhoneValidated(String, Result<vk::PhoneAuthOutcome, String>),
    CaptchaToken(u64, Result<String, String>),
    OtpSent(
        vk::AuthSession,
        vk::VerificationMethod,
        Result<(String, String), String>,
    ),
    OtpVerified(vk::AuthSession, Result<vk::OtpOutcome, String>, bool),
    PasswordAuth(
        Result<vk::LoginOutcome, String>,
        vk::AuthSession,
        String,
        bool,
    ),
    List(u64, vk::Section, usize, Result<vk::Items, String>),
    QueueList(u64, vk::Section, usize, Result<vk::Items, String>),
    Added(String, Result<(), String>),
    Deleted(String, Result<(), String>),
    Broadcast(Result<(), String>),
    LyricsLoaded(u64, Result<Lyrics, String>),
    MyPlaylists(Result<Vec<(i64, i64, String)>, String>),
    PlaylistCreated(String, Result<i64, String>),
    PlaylistEdited(i64, i64, String, Result<(), String>),
    PlaylistDeleted(i64, i64, Result<(), String>),
    AddedToPlaylist(String, Result<(), String>),
    Picture(String, Option<Vec<u8>>),
    TrackSaved(String, Track, Result<PathBuf, String>),
    UpdateCheck(bool, Result<Option<updater::ReleaseInfo>, String>),
    UpdateReady(Result<(), String>),
}

pub struct App {
    pub hwnd: HWND,
    pub w: i32,
    pub h: i32,
    pub scale: f64,
    pub page: Page,
    pub settings: Settings,
    pub edit_primary: HWND,
    pub edit_secret: HWND,
    pub auth_tab: AuthTab,
    pub auth_stage: AuthStage,
    pub remember: bool,
    pub saved: bool,
    pub challenge: Option<Arc<qr::Challenge>>,
    qr_id: u64,
    captcha_gen: u64,
    pending: bool,
    pub account: Option<Arc<vk::Account>>,
    pub section: vk::Section,
    pub more: bool,
    pub total: Option<usize>,
    pub bg_loading: bool,
    pub images: HashMap<String, Vec<u8>>,
    requests: HashSet<String>,
    active: Vec<Track>,
    active_section: Option<vk::Section>,
    active_more: bool,
    active_total: Option<usize>,
    active_gen: u64,
    active_loading: bool,
    pending_auto_next: bool,
    pub library: Library,
    pub shown: Vec<usize>,
    pub query: String,
    pub search: bool,
    pub offset: usize,
    pub settings_scroll: i32,
    pub stats_scroll: i32,
    pub lyrics_scroll: i32,
    pub dragging: Option<Action>,
    pub speed_preview: Option<f64>,
    load_gen: u64,
    cache: HashMap<String, (Vec<Track>, bool, Option<usize>)>,
    last_media_key: Option<std::time::Instant>,
    pub now: Option<usize>,
    pub audio: Audio,
    pub taskbar: Taskbar,
    pub discord: DiscordRpc,
    pub stats: Stats,
    pub modal: Modal,
    pub my_playlists: Vec<(i64, i64, String)>,
    pub lyrics_open: bool,
    pub lyrics_loading: bool,
    pub lyrics_data: Option<Lyrics>,
    pub lyrics_error: String,
    lyrics_gen: u64,
    last_broadcast_audio: Option<String>,
    last_pos_for_stats: f64,
    accum_listen_secs: f64,
    counted_play_gen: usize,
    stats_dirty_secs: u64,
    pub playing: bool,
    pub pos: f64,
    pub duration: f64,
    pub cover: Option<Vec<u8>>,
    pub volume: u8,
    pub muted_prev_vol: Option<u8>,
    pub status: String,
    pub order: PlayQueue,
    pub hits: Vec<(RECT, Action)>,
    pub hover: Option<Action>,
    pub busy: bool,
    pub tray_ok: bool,
    pub force_exit: bool,
    pub played: HashSet<String>,
    pub added_vk: HashSet<String>,
    saving: HashSet<String>,
    pub update_busy: bool,
    pub update_status: String,
    refreshing_auth: bool,
    pending_refresh_list: Option<(vk::Section, usize)>,
    pending_refresh_queue: bool,
    generation: usize,
    playlist: Vec<usize>,
    pub api: Vec<Track>,
    pub from_api: bool,
    sender: Sender<Reply>,
    receiver: Receiver<Reply>,
    readonly: bool,
}

impl App {
    pub fn new(hwnd: HWND) -> Self {
        let (sender, receiver) = channel();
        let data = Library::load();
        let readonly = data.is_err();
        let library = data.unwrap_or_default();
        let settings = Settings::load();
        let discord = DiscordRpc::start(settings.discord_rpc, settings.discord_client_id.clone());
        let stats = Stats::load();
        let s = unsafe { windows_sys::Win32::UI::HiDpi::GetDpiForWindow(hwnd) } as f64 / 96.0;
        let volume = library.volume.unwrap_or(72).min(100);
        Self {
            hwnd,
            w: 0,
            h: 0,
            scale: s,
            page: Page::VkMine,
            settings,
            edit_primary: auth::create_edit(hwnd, false, s),
            edit_secret: auth::create_edit(hwnd, true, s),
            auth_tab: AuthTab::Phone,
            auth_stage: AuthStage::Normal,
            remember: true,
            saved: false,
            challenge: None,
            qr_id: 0,
            captcha_gen: 0,
            pending: false,
            account: None,
            section: vk::Section::Mine,
            more: false,
            total: None,
            bg_loading: false,
            images: Default::default(),
            requests: Default::default(),
            active: vec![],
            active_section: None,
            active_more: false,
            active_total: None,
            active_gen: 0,
            active_loading: false,
            pending_auto_next: false,
            library,
            shown: vec![],
            query: String::new(),
            search: false,
            offset: 0,
            settings_scroll: 0,
            stats_scroll: 0,
            lyrics_scroll: 0,
            dragging: None,
            speed_preview: None,
            load_gen: 0,
            cache: Default::default(),
            last_media_key: None,
            now: None,
            audio: Audio::start(hwnd as usize),
            taskbar: Taskbar::new(),
            discord,
            stats,
            modal: Modal::None,
            my_playlists: vec![],
            lyrics_open: false,
            lyrics_loading: false,
            lyrics_data: None,
            lyrics_error: String::new(),
            lyrics_gen: 0,
            last_broadcast_audio: None,
            last_pos_for_stats: 0.0,
            accum_listen_secs: 0.0,
            counted_play_gen: 0,
            stats_dirty_secs: 0,
            playing: false,
            pos: 0.0,
            duration: 0.0,
            cover: None,
            volume,
            muted_prev_vol: None,
            status: if readonly {
                "Ошибка чтения library.json. Сохранение отключено.".into()
            } else {
                String::new()
            },
            order: PlayQueue::new(0, 1),
            hits: vec![],
            hover: None,
            busy: false,
            tray_ok: false,
            force_exit: false,
            played: HashSet::new(),
            added_vk: HashSet::new(),
            saving: HashSet::new(),
            update_busy: false,
            update_status: String::new(),
            refreshing_auth: false,
            pending_refresh_list: None,
            pending_refresh_queue: false,
            generation: 0,
            playlist: vec![],
            api: vec![],
            from_api: false,
            sender,
            receiver,
            readonly,
        }
    }

    pub fn save(&mut self) {
        self.library.volume = Some(self.volume);
        if !self.readonly && self.library.save().is_err() {
            self.status = "Не удалось сохранить медиатеку".into();
        }
        let _ = self.stats.save();
    }

    pub fn px(&self, n: i32) -> i32 {
        (n as f64 * self.scale).round() as i32
    }

    pub fn row_h(&self) -> i32 {
        if self.settings.compact_rows {
            46
        } else {
            56
        }
    }

    pub fn top(&self) -> i32 {
        118
    }

    pub fn rows(&self) -> usize {
        ((self.h - self.top() - auth::DECK_H - 10) / self.row_h()).max(1) as usize
    }

    pub fn visible_tracks(&self) -> &[Track] {
        if self.page.is_vk() {
            &self.api
        } else {
            &self.library.tracks
        }
    }

    pub fn track(&self) -> Option<&Track> {
        let i = self.now?;
        if self.from_api {
            self.active.get(i)
        } else {
            self.library.tracks.get(i)
        }
    }

    pub fn settings_max_scroll(&self) -> i32 {
        (1176 - (self.h - auth::DECK_H)).max(0)
    }

    pub fn stats_max_scroll(&self) -> i32 {
        let top_tracks = self.stats.top_tracks(10).len() as i32;
        let top_artists = self.stats.top_artists(8).len() as i32;
        let recent = self.stats.recent.len().min(15) as i32;
        let content_h = 112
            + 104
            + if top_tracks > 0 {
                44 + top_tracks * 40
            } else {
                0
            }
            + if top_artists > 0 {
                44 + top_artists * 38
            } else {
                0
            }
            + if recent > 0 { 44 + recent * 36 } else { 0 }
            + 40;
        (content_h - (self.h - auth::DECK_H)).max(0)
    }

    pub fn lyrics_max_scroll(&self) -> i32 {
        let lines = self
            .lyrics_data
            .as_ref()
            .map(|l| l.lines.len() as i32)
            .unwrap_or(0);
        let content_h = lines * 32 + 80;
        let view_h = (self.h - auth::DECK_H - 92).max(100);
        (content_h - view_h).max(0)
    }

    pub fn row_at(&self, x: i32, y: i32) -> Option<usize> {
        if self.lyrics_open
            || self.modal != Modal::None
            || matches!(self.page, Page::Settings | Page::Stats)
            || (self.page.is_vk() && self.account.is_none())
        {
            return None;
        }
        let left = auth::SIDEBAR_W + 20;
        let right = self.w - 18;
        if x < left || x >= right || y < self.top() + 4 || y >= self.h - auth::DECK_H {
            return None;
        }
        let row = ((y - self.top() - 4) / self.row_h()) as usize;
        let idx = self.offset + row;
        self.shown.get(idx).copied()
    }

    pub fn list_total(&self) -> usize {
        if self.page.is_vk() && (self.page == Page::VkSearch || self.query.trim().is_empty()) {
            self.total.unwrap_or(self.shown.len()).max(self.shown.len())
        } else {
            self.shown.len()
        }
    }

    pub fn max_offset(&self) -> usize {
        self.list_total().saturating_sub(self.rows())
    }

    pub fn maybe_lazy_load(&mut self) {
        if !self.page.is_vk()
            || self.account.is_none()
            || !self.more
            || self.busy
            || self.bg_loading
        {
            return;
        }
        if self.page != Page::VkSearch && !self.query.trim().is_empty() {
            return;
        }
        if self.section.is_deterministic() || self.offset + self.rows() + 8 >= self.shown.len() {
            self.load_bg_next();
        }
    }

    fn fetch_paced(
        account: &vk::Account,
        section: &vk::Section,
        offset: usize,
        device_id: &str,
        delay_ms: u64,
    ) -> Result<vk::Items, String> {
        if delay_ms > 0 {
            std::thread::sleep(std::time::Duration::from_millis(delay_ms));
        }
        let mut attempt = 0;
        loop {
            let res = vk::fetch(account, section, offset, device_id);
            match &res {
                Err(msg) if msg.contains("VK 6") && attempt < 2 => {
                    attempt += 1;
                    std::thread::sleep(std::time::Duration::from_millis(1200 * attempt));
                }
                _ => return res,
            }
        }
    }

    fn load_bg_next(&mut self) {
        let Some(account) = self.account.clone() else {
            return;
        };
        if !self.more || self.busy || self.bg_loading {
            return;
        }
        let section = self.section.clone();
        let gen = self.load_gen;
        let offset = self.api.len();
        let device_id = self.settings.device_id.clone();
        let urgent = self.pending_auto_next || self.offset + self.rows() + 8 >= self.shown.len();
        let delay_ms = if urgent { 0 } else { 250 };
        self.bg_loading = true;
        let tx = self.sender.clone();
        let h = self.hwnd as usize;
        std::thread::spawn(move || {
            let data = Self::fetch_paced(&account, &section, offset, &device_id, delay_ms);
            let _ = tx.send(Reply::List(gen, section, offset, data));
            post(h as _, BATCH, 0, 0);
        });
    }

    pub fn check_updates(&mut self, manual: bool) {
        if self.update_busy {
            return;
        }
        self.update_busy = true;
        if manual {
            self.update_status = "Проверяю обновления…".into();
        }
        let tx = self.sender.clone();
        let h = self.hwnd as usize;
        std::thread::spawn(move || {
            let res = updater::check_latest();
            let _ = tx.send(Reply::UpdateCheck(manual, res));
            post(h as _, BATCH, 0, 0);
        });
    }

    pub fn filter(&mut self) {
        self.shown = if self.page.is_vk() {
            let q = self.query.trim().to_lowercase();
            if self.page == Page::VkSearch || q.is_empty() {
                (0..self.api.len()).collect()
            } else {
                self.api
                    .iter()
                    .enumerate()
                    .filter(|(_, t)| t.label().to_lowercase().contains(&q))
                    .map(|(i, _)| i)
                    .collect()
            }
        } else {
            self.library.select(self.page == Page::Liked, &self.query)
        };
        self.offset = 0;
    }

    pub fn import(&mut self, paths: Vec<PathBuf>) {
        if self.busy || paths.is_empty() {
            return;
        }
        self.status = "Читаю аудиофайлы…".into();
        self.busy = true;
        let tx = self.sender.clone();
        let h = self.hwnd as usize;
        std::thread::spawn(move || {
            let _ = tx.send(Reply::Local(library::read(paths)));
            post(h as _, BATCH, 0, 0);
        });
    }

    pub fn sign_in(
        &mut self,
        token: String,
        user_id: Option<i64>,
        refresh_token: Option<String>,
        exchange_token: Option<String>,
        remember: bool,
    ) {
        if self.busy {
            return;
        }
        if !vk::valid_token(&token) {
            self.status = "Введите токен доступа VK, а не пароль или ссылку.".into();
            return;
        }
        self.busy = true;
        self.status = "Проверяю профиль VK…".into();
        let tx = self.sender.clone();
        let h = self.hwnd as usize;
        let device_id = self.settings.device_id.clone();
        std::thread::spawn(move || {
            let _ = tx.send(Reply::Auth(
                vk::verify_or_refresh(token, user_id, refresh_token, exchange_token, &device_id),
                remember,
            ));
            post(h as _, BATCH, 0, 0);
        });
    }

    fn submit_phone_step(&mut self) {
        if self.busy {
            return;
        }
        let remember = self.remember;
        let device_id = self.settings.device_id.clone();
        match self.auth_stage.clone() {
            AuthStage::Normal => {
                let login = auth::read(self.edit_primary);
                if login.is_empty() {
                    self.status = "Введите телефон или email".into();
                    return;
                }
                self.busy = true;
                self.status = "Проверяю аккаунт VK…".into();
                let tx = self.sender.clone();
                let h = self.hwnd as usize;
                let login_for_reply = login.clone();
                std::thread::spawn(move || {
                    let res = vk::start_phone_auth(&login, &device_id, None, None);
                    let _ = tx.send(Reply::PhoneValidated(login_for_reply, res));
                    post(h as _, BATCH, 0, 0);
                });
            }
            AuthStage::OtpCode {
                session, method, ..
            } => {
                let code = auth::read(self.edit_primary);
                if code.is_empty() {
                    self.status = "Введите код подтверждения".into();
                    return;
                }
                self.busy = true;
                self.status = "Проверяю код…".into();
                let tx = self.sender.clone();
                let h = self.hwnd as usize;
                std::thread::spawn(move || {
                    let res = vk::verify_otp(&session, &method.name, &code, &device_id);
                    let _ = tx.send(Reply::OtpVerified(session, res, remember));
                    post(h as _, BATCH, 0, 0);
                });
            }
            AuthStage::PasswordInput { session } => {
                let password = auth::read(self.edit_secret);
                if password.is_empty() {
                    self.status = "Введите пароль".into();
                    return;
                }
                self.busy = true;
                self.status = "Выполняю вход…".into();
                let tx = self.sender.clone();
                let h = self.hwnd as usize;
                std::thread::spawn(move || {
                    let res = vk::login_password(
                        &session.login,
                        &password,
                        None,
                        Some(&session.sid),
                        Some(&session.anon),
                        &device_id,
                        None,
                    );
                    let _ = tx.send(Reply::PasswordAuth(res, session, password, remember));
                    post(h as _, BATCH, 0, 0);
                });
            }
            AuthStage::TwoFactor {
                session, password, ..
            } => {
                let code = auth::read(self.edit_primary);
                if code.is_empty() {
                    self.status = "Введите код подтверждения".into();
                    return;
                }
                self.busy = true;
                self.status = "Проверяю код…".into();
                let tx = self.sender.clone();
                let h = self.hwnd as usize;
                std::thread::spawn(move || {
                    let res = vk::login_password(
                        &session.login,
                        &password,
                        Some(&code),
                        Some(&session.sid),
                        Some(&session.anon),
                        &device_id,
                        None,
                    );
                    let _ = tx.send(Reply::PasswordAuth(res, session, password, remember));
                    post(h as _, BATCH, 0, 0);
                });
            }
            AuthStage::Captcha {
                login,
                session,
                password,
                code,
                challenge,
            } => {
                let raw_input = auth::read(self.edit_primary);
                if raw_input.is_empty() {
                    self.status = if challenge.is_not_robot() {
                        "Пройдите проверку в браузере или вставьте success_token".into()
                    } else {
                        "Введите код с картинки".into()
                    };
                    return;
                }
                let is_not_robot = challenge.is_not_robot();
                let key = if is_not_robot {
                    vk::extract_success_token(&raw_input)
                } else {
                    raw_input
                };
                self.submit_captcha_answer(
                    login,
                    session,
                    password,
                    code,
                    challenge,
                    key,
                    is_not_robot,
                );
            }
            AuthStage::QrCode | AuthStage::Methods(_) => {}
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn submit_captcha_answer(
        &mut self,
        login: String,
        session: Option<vk::AuthSession>,
        password: Option<String>,
        code: Option<String>,
        challenge: vk::CaptchaChallenge,
        key: String,
        is_success_token: bool,
    ) {
        self.captcha_gen = self.captcha_gen.wrapping_add(1);
        self.busy = true;
        self.status = "Проверяю подтверждение VK…".into();
        let remember = self.remember;
        let device_id = self.settings.device_id.clone();
        let tx = self.sender.clone();
        let h = self.hwnd as usize;
        if let (Some(sess), Some(pass)) = (session, password) {
            std::thread::spawn(move || {
                let res = vk::login_password(
                    &sess.login,
                    &pass,
                    code.as_deref(),
                    Some(&sess.sid),
                    Some(&sess.anon),
                    &device_id,
                    Some((
                        &challenge.sid,
                        &key,
                        &challenge.remixstlid,
                        is_success_token,
                    )),
                );
                let _ = tx.send(Reply::PasswordAuth(res, sess, pass, remember));
                post(h as _, BATCH, 0, 0);
            });
        } else {
            let login_for_reply = login.clone();
            std::thread::spawn(move || {
                let res = vk::start_phone_auth(
                    &login,
                    &device_id,
                    Some((
                        &challenge.sid,
                        &key,
                        &challenge.remixstlid,
                        is_success_token,
                    )),
                    Some(&challenge.anon),
                );
                let _ = tx.send(Reply::PhoneValidated(login_for_reply, res));
                post(h as _, BATCH, 0, 0);
            });
        }
    }

    fn open_captcha_browser(&mut self) {
        let AuthStage::Captcha { challenge, .. } = &self.auth_stage else {
            return;
        };
        if !vk::allowed_captcha_redirect(&challenge.redirect_uri) {
            self.status = "Недопустимая ссылка проверки VK".into();
            return;
        }
        let redirect_uri = challenge.redirect_uri.clone();
        self.captcha_gen = self.captcha_gen.wrapping_add(1);
        let gen = self.captcha_gen;
        self.status = "Открыто окно проверки VK. Пройдите её…".into();
        let tx = self.sender.clone();
        let h = self.hwnd as usize;
        std::thread::spawn(move || {
            let res = captcha_view::show(&redirect_uri);
            let _ = tx.send(Reply::CaptchaToken(gen, res));
            post(h as _, BATCH, 0, 0);
        });
    }

    fn pick_method(&mut self, index: usize) {
        if self.busy {
            return;
        }
        let AuthStage::Methods(session) = self.auth_stage.clone() else {
            return;
        };
        let Some(method) = session.methods.get(index).cloned() else {
            return;
        };
        if method.name == "password" {
            self.auth_stage = AuthStage::PasswordInput { session };
            self.status.clear();
            auth::layout(self);
            auth::focus(self.edit_secret);
            return;
        }
        self.busy = true;
        self.status = "Запрашиваю код подтверждения…".into();
        let device_id = self.settings.device_id.clone();
        let tx = self.sender.clone();
        let h = self.hwnd as usize;
        std::thread::spawn(move || {
            let res = vk::send_otp(&session, &method.name, &device_id);
            let _ = tx.send(Reply::OtpSent(session, method, res));
            post(h as _, BATCH, 0, 0);
        });
    }

    fn submit_qr_code(&mut self) {
        if self.pending {
            return;
        }
        let Some(c) = self.challenge.clone() else {
            return;
        };
        let code = auth::read(self.edit_primary);
        if code.is_empty() {
            self.status = "Введите 6-значный код с телефона".into();
            return;
        }
        self.pending = true;
        self.status = "Проверяю код…".into();
        let tx = self.sender.clone();
        let h = self.hwnd as usize;
        let id = self.qr_id;
        std::thread::spawn(move || {
            let _ = tx.send(Reply::QrValidate(id, c.validate_code(&code)));
            post(h as _, BATCH, 0, 0);
        });
    }

    fn cache_key(section: &vk::Section) -> Option<String> {
        match section {
            vk::Section::Mine => Some("mine".into()),
            vk::Section::ForYou => Some("foryou".into()),
            vk::Section::Playlists => Some("playlists".into()),
            vk::Section::Friends => Some("friends".into()),
            vk::Section::Album { owner, id, .. } => Some(format!("album:{owner}_{id}")),
            vk::Section::FriendAudio { id, .. } => Some(format!("friend:{id}")),
            vk::Section::Similar { .. } | vk::Section::Search(_) => None,
        }
    }

    pub fn fetch(&mut self) {
        let section = match self.page {
            Page::VkSearch => {
                let q = self.query.trim();
                if q.is_empty() {
                    self.api.clear();
                    self.shown.clear();
                    self.more = false;
                    self.section = vk::Section::Search(String::new());
                    self.status = "Введите запрос и нажмите Enter".into();
                    return;
                }
                vk::Section::Search(q.to_owned())
            }
            p => p.section(&self.query),
        };
        self.load(section, false);
    }

    pub fn load(&mut self, section: vk::Section, append: bool) {
        self.load_opts(section, append, true);
    }

    pub fn load_opts(&mut self, section: vk::Section, append: bool, force: bool) {
        let Some(account) = self.account.clone() else {
            return;
        };
        if !matches!(section, vk::Section::Search(_)) && !append {
            self.query.clear();
        }
        if !append && !force {
            if let Some(key) = Self::cache_key(&section) {
                if let Some((tracks, more, total)) = self.cache.get(&key).cloned() {
                    self.load_gen += 1;
                    self.busy = false;
                    self.bg_loading = false;
                    self.section = section;
                    self.api = tracks;
                    self.more = more;
                    self.total = total;
                    self.offset = 0;
                    self.filter();
                    self.status = if self.api.is_empty() {
                        "Здесь пока пусто".into()
                    } else {
                        String::new()
                    };
                    self.pictures();
                    if self.section.is_deterministic() && self.more {
                        self.load_bg_next();
                    }
                    return;
                }
            }
        }
        self.load_gen += 1;
        let gen = self.load_gen;
        let offset = if append { self.api.len() } else { 0 };
        if !append {
            self.api.clear();
            self.shown.clear();
            self.more = false;
            self.total = None;
            self.offset = 0;
            self.busy = true;
            self.bg_loading = false;
        } else {
            self.bg_loading = true;
        }
        self.section = section.clone();
        let device_id = self.settings.device_id.clone();
        self.status = if append && self.api.is_empty() {
            "Загрузка…".into()
        } else {
            String::new()
        };
        let tx = self.sender.clone();
        let h = self.hwnd as usize;
        std::thread::spawn(move || {
            let data = Self::fetch_paced(&account, &section, offset, &device_id, 0);
            let _ = tx.send(Reply::List(gen, section, offset, data));
            post(h as _, BATCH, 0, 0);
        });
    }

    pub fn pictures(&mut self) {
        let mut urls = vec![];
        if let Some(acc) = &self.account {
            if !acc.photo.is_empty()
                && !self.images.contains_key(&acc.photo)
                && self.requests.insert(acc.photo.clone())
            {
                urls.push(acc.photo.clone());
            }
        }
        if self.page.is_vk() && self.account.is_some() {
            for i in self.shown.iter().skip(self.offset).take(self.rows()) {
                let Some(t) = self.api.get(*i) else { continue };
                if self.requests.len() >= 5 {
                    break;
                }
                if !t.art.is_empty()
                    && !self.images.contains_key(&t.art)
                    && self.requests.insert(t.art.clone())
                {
                    urls.push(t.art.clone());
                }
            }
        }
        for url in urls {
            let tx = self.sender.clone();
            let h = self.hwnd as usize;
            std::thread::spawn(move || {
                let bytes = vk::art(&url);
                let _ = tx.send(Reply::Picture(url, bytes));
                post(h as _, BATCH, 0, 0);
            });
        }
    }

    fn cancel_qr(&mut self) {
        self.challenge = None;
        self.qr_id += 1;
        self.pending = false;
        unsafe {
            KillTimer(self.hwnd, 2);
        }
    }

    pub fn maybe_auto_qr(&mut self) {
        if self.page.is_vk()
            && self.account.is_none()
            && self.auth_tab == AuthTab::Qr
            && self.auth_stage == AuthStage::Normal
            && self.challenge.is_none()
            && !self.pending
            && !self.busy
        {
            self.begin_qr();
        }
    }

    fn begin_qr(&mut self) {
        if self.busy || self.pending {
            return;
        }
        self.cancel_qr();
        self.auth_stage = AuthStage::Normal;
        self.pending = true;
        self.status = "Получаю QR-код…".into();
        let device_id = self.settings.device_id.clone();
        let tx = self.sender.clone();
        let h = self.hwnd as usize;
        let id = self.qr_id;
        std::thread::spawn(move || {
            let _ = tx.send(Reply::QrStart(id, qr::Challenge::begin(&device_id)));
            post(h as _, BATCH, 0, 0);
        });
    }

    pub fn poll_qr(&mut self) {
        if self.pending {
            return;
        }
        let Some(c) = self.challenge.clone() else {
            return;
        };
        self.pending = true;
        let tx = self.sender.clone();
        let h = self.hwnd as usize;
        let id = self.qr_id;
        std::thread::spawn(move || {
            let _ = tx.send(Reply::QrCheck(id, c.check()));
            post(h as _, BATCH, 0, 0);
        });
    }

    fn apply_theme_dwm(&self) {
        let dark: i32 = if self.settings.theme.palette().is_light {
            0
        } else {
            1
        };
        unsafe {
            DwmSetWindowAttribute(self.hwnd, 20, (&dark as *const i32).cast(), 4);
        }
    }

    fn finish_login(&mut self, a: vk::Account, remember: bool) {
        let failed = if remember {
            !auth::remember(&a)
        } else {
            !auth::forget()
        };
        self.saved = remember && !failed;
        self.account = Some(Arc::new(a));
        self.auth_stage = AuthStage::Normal;
        self.cache.clear();
        self.my_playlists.clear();
        self.status.clear();
        self.pictures();
        self.fetch_my_playlists_bg();
        if failed {
            self.status = "Не удалось обновить сохранённый вход".into();
        } else if self.page.is_vk() {
            self.fetch();
        }
    }

    pub fn fetch_my_playlists_bg(&self) {
        let Some(acc) = self.account.clone() else {
            return;
        };
        let uid = acc.id;
        let device_id = self.settings.device_id.clone();
        let tx = self.sender.clone();
        let h = self.hwnd as usize;
        std::thread::spawn(move || {
            let res = vk::fetch(&acc, &vk::Section::Playlists, 0, &device_id).map(|items| {
                items
                    .tracks
                    .into_iter()
                    .filter_map(|t| match t.album {
                        Some(vk::Section::Album {
                            owner, id, name, ..
                        }) if owner == uid => Some((owner, id, name)),
                        _ => None,
                    })
                    .collect()
            });
            let _ = tx.send(Reply::MyPlaylists(res));
            post(h as _, BATCH, 0, 0);
        });
    }

    fn try_refresh_auth(
        &mut self,
        retry_list: Option<(vk::Section, usize)>,
        retry_queue: bool,
    ) -> bool {
        let Some(acc) = self.account.clone() else {
            return false;
        };
        if acc.refresh_token.is_none() && acc.exchange_token.is_none() {
            return false;
        }
        if let Some(item) = retry_list {
            self.pending_refresh_list = Some(item);
        }
        if retry_queue {
            self.pending_refresh_queue = true;
        }
        if self.refreshing_auth {
            return true;
        }
        self.refreshing_auth = true;
        let device_id = self.settings.device_id.clone();
        let tx = self.sender.clone();
        let h = self.hwnd as usize;
        let id = Some(acc.id);
        let rt = acc.refresh_token.clone();
        let et = acc.exchange_token.clone();
        std::thread::spawn(move || {
            let res = vk::refresh_session(rt.as_deref(), et.as_deref(), &device_id).and_then(
                |(new_token, next_rt)| {
                    let mut next_acc = vk::verify_with_id(new_token, id)?;
                    next_acc.refresh_token = next_rt;
                    next_acc.exchange_token =
                        et.or_else(|| vk::fetch_exchange_token(&next_acc.token));
                    Ok(next_acc)
                },
            );
            let _ = tx.send(Reply::AuthRefreshed(res));
            post(h as _, BATCH, 0, 0);
        });
        true
    }

    pub fn results(&mut self) {
        while let Ok(reply) = self.receiver.try_recv() {
            match reply {
                Reply::Picture(url, bytes) => {
                    self.requests.remove(&url);
                    let relevant = self.account.as_ref().is_some_and(|a| a.photo == url)
                        || self.api.iter().any(|t| t.art == url);
                    if relevant {
                        if self.images.len() >= 192 {
                            let avatar = self.account.as_ref().and_then(|a| {
                                self.images
                                    .get(&a.photo)
                                    .map(|b| (a.photo.clone(), b.clone()))
                            });
                            self.images.clear();
                            if let Some((k, v)) = avatar {
                                self.images.insert(k, v);
                            }
                        }
                        self.images.insert(url, bytes.unwrap_or_default());
                    }
                }
                Reply::Added(path, res) => match res {
                    Ok(()) => {
                        self.added_vk.insert(path);
                        self.cache.remove("mine");
                        self.status = "Трек добавлен в «Мою музыку»".into();
                    }
                    Err(e) => {
                        if vk::is_expired_token_err(&e) && self.try_refresh_auth(None, false) {
                            self.status = "Обновляю сессию VK…".into();
                        } else {
                            self.status = e;
                        }
                    }
                },
                Reply::Deleted(path, res) => match res {
                    Ok(()) => {
                        self.added_vk.remove(&path);
                        self.cache.remove("mine");
                        if self.section == vk::Section::Mine {
                            let prev_len = self.api.len();
                            self.api.retain(|t| t.path != path);
                            if self.api.len() < prev_len {
                                if let Some(total) = &mut self.total {
                                    *total = total.saturating_sub(1);
                                }
                                let prev_off = self.offset;
                                self.filter();
                                self.offset = prev_off.min(self.max_offset());
                            }
                        }
                        self.status = "Трек удалён из «Моей музыки»".into();
                    }
                    Err(e) => {
                        if vk::is_expired_token_err(&e) && self.try_refresh_auth(None, false) {
                            self.status = "Обновляю сессию VK…".into();
                        } else {
                            self.status = e;
                        }
                    }
                },
                Reply::Broadcast(res) => {
                    if let Err(e) = res {
                        if vk::is_expired_token_err(&e) {
                            let _ = self.try_refresh_auth(None, false);
                        }
                    }
                }
                Reply::LyricsLoaded(gen, _) if gen != self.lyrics_gen => {}
                Reply::LyricsLoaded(_, res) => {
                    self.lyrics_loading = false;
                    match res {
                        Ok(l) => {
                            self.lyrics_data = Some(l);
                            self.lyrics_error.clear();
                            self.lyrics_scroll = 0;
                        }
                        Err(e) => {
                            self.lyrics_data = None;
                            self.lyrics_error = e;
                        }
                    }
                }
                Reply::MyPlaylists(Ok(list)) => {
                    self.my_playlists = list;
                }
                Reply::MyPlaylists(Err(_)) => {}
                Reply::PlaylistCreated(title, res) => match res {
                    Ok(_) => {
                        self.cache.remove("playlists");
                        self.fetch_my_playlists_bg();
                        self.status = format!("Плейлист «{title}» создан");
                        if self.section == vk::Section::Playlists {
                            self.load(vk::Section::Playlists, false);
                        }
                    }
                    Err(e) => self.status = e,
                },
                Reply::PlaylistEdited(owner, id, title, res) => match res {
                    Ok(()) => {
                        self.cache.remove("playlists");
                        self.cache.remove(&format!("album:{owner}_{id}"));
                        if let vk::Section::Album {
                            owner: cur_o,
                            id: cur_id,
                            name,
                            ..
                        } = &mut self.section
                        {
                            if *cur_o == owner && *cur_id == id {
                                *name = title.clone();
                            }
                        }
                        self.fetch_my_playlists_bg();
                        self.status = format!("Плейлист переименован в «{title}»");
                        if self.section == vk::Section::Playlists {
                            self.load(vk::Section::Playlists, false);
                        }
                    }
                    Err(e) => self.status = e,
                },
                Reply::PlaylistDeleted(owner, id, res) => match res {
                    Ok(()) => {
                        self.cache.remove("playlists");
                        self.cache.remove(&format!("album:{owner}_{id}"));
                        self.my_playlists
                            .retain(|(o, pid, _)| !(*o == owner && *pid == id));
                        self.status = "Плейлист удалён".into();
                        if matches!(
                            self.section,
                            vk::Section::Playlists | vk::Section::Album { .. }
                        ) {
                            self.load(vk::Section::Playlists, false);
                        }
                    }
                    Err(e) => self.status = e,
                },
                Reply::AddedToPlaylist(name, res) => match res {
                    Ok(()) => {
                        self.cache.remove("playlists");
                        self.status = format!("Добавлено в плейлист «{name}»");
                    }
                    Err(e) => self.status = e,
                },
                Reply::QrStart(id, _) | Reply::QrCheck(id, _) | Reply::QrValidate(id, _)
                    if id != self.qr_id => {}
                Reply::QrStart(_, Ok(c)) => {
                    self.challenge = Some(Arc::new(c));
                    self.pending = false;
                    self.status.clear();
                    unsafe {
                        SetTimer(self.hwnd, 2, 2000, None);
                    }
                }
                Reply::QrStart(_, Err(e)) | Reply::QrCheck(_, Err(e)) => {
                    self.cancel_qr();
                    self.auth_stage = AuthStage::Normal;
                    self.status = e;
                }
                Reply::QrValidate(_, Ok(true)) => {
                    self.pending = false;
                    self.auth_stage = AuthStage::Normal;
                    self.status = "Код принят. Завершаем вход…".into();
                    self.poll_qr();
                }
                Reply::QrValidate(_, Ok(false)) => {
                    self.pending = false;
                    self.status = "Неверный код. Попробуйте ещё раз".into();
                }
                Reply::QrValidate(_, Err(e)) => {
                    self.pending = false;
                    self.status = e;
                }
                Reply::QrCheck(_, Ok(qr::State::Ready(a))) => {
                    self.cancel_qr();
                    self.busy = false;
                    self.finish_login(a, self.remember);
                }
                Reply::QrCheck(_, Ok(qr::State::NeedCode)) => {
                    self.pending = false;
                    if self.auth_stage != AuthStage::QrCode {
                        self.auth_stage = AuthStage::QrCode;
                        self.status = "Введите код из приложения VK на телефоне".into();
                        auth::layout(self);
                        auth::focus(self.edit_primary);
                    }
                }
                Reply::QrCheck(_, Ok(qr::State::Confirm)) => {
                    self.pending = false;
                    self.status = "Подтвердите вход в приложении VK".into();
                }
                Reply::QrCheck(_, Ok(qr::State::Waiting)) => {
                    self.pending = false;
                }
                Reply::Auth(Ok(a), remember) => {
                    self.busy = false;
                    self.refreshing_auth = false;
                    self.finish_login(a, remember);
                }
                Reply::Auth(Err(e), _) => {
                    self.busy = false;
                    self.refreshing_auth = false;
                    self.status = e;
                }
                Reply::AuthRefreshed(Ok(a)) => {
                    self.refreshing_auth = false;
                    if self.saved && !auth::remember(&a) {
                        self.saved = false;
                    }
                    self.account = Some(Arc::new(a));
                    self.status.clear();
                    let retry_list = self.pending_refresh_list.take();
                    let retry_queue = std::mem::take(&mut self.pending_refresh_queue);
                    if let Some((section, offset)) = retry_list {
                        self.load_opts(section, offset > 0, true);
                    }
                    if retry_queue {
                        self.maybe_prefetch_queue();
                    }
                }
                Reply::AuthRefreshed(Err(e)) => {
                    self.refreshing_auth = false;
                    self.pending_refresh_list = None;
                    self.pending_refresh_queue = false;
                    self.status = e;
                    if self.pending_auto_next {
                        self.pending_auto_next = false;
                        self.playing = false;
                        self.pos = 0.0;
                        self.audio.send(Command::Seek(0.0));
                        self.audio.send(Command::Poll);
                    }
                }
                Reply::PhoneValidated(_, Ok(vk::PhoneAuthOutcome::Ready(session))) => {
                    self.busy = false;
                    self.status.clear();
                    self.auth_stage = AuthStage::Methods(session);
                    auth::layout(self);
                }
                Reply::PhoneValidated(login, Ok(vk::PhoneAuthOutcome::NeedCaptcha(challenge))) => {
                    self.busy = false;
                    self.status = if challenge.is_not_robot() {
                        "Нажмите «Открыть проверку VK», пройдите её в браузере.".into()
                    } else if challenge.img.is_some() {
                        "Введите символы с картинки".into()
                    } else {
                        "Не удалось загрузить капчу. Попробуйте ещё раз или вход по QR-коду.".into()
                    };
                    self.auth_stage = AuthStage::Captcha {
                        login,
                        session: None,
                        password: None,
                        code: None,
                        challenge,
                    };
                    auth::layout(self);
                    auth::focus(self.edit_primary);
                }
                Reply::CaptchaToken(gen, _) if gen != self.captcha_gen => {}
                Reply::CaptchaToken(_, Ok(token)) => {
                    if let AuthStage::Captcha {
                        login,
                        session,
                        password,
                        code,
                        challenge,
                    } = self.auth_stage.clone()
                    {
                        self.submit_captcha_answer(
                            login, session, password, code, challenge, token, true,
                        );
                    }
                }
                Reply::CaptchaToken(_, Err(e)) => {
                    self.status = e;
                }
                Reply::PhoneValidated(_, Err(e)) => {
                    self.busy = false;
                    self.status = e;
                }
                Reply::OtpSent(mut session, method, Ok((new_sid, info))) => {
                    self.busy = false;
                    session.sid = new_sid;
                    self.status.clear();
                    self.auth_stage = AuthStage::OtpCode {
                        session,
                        method,
                        info,
                    };
                    auth::layout(self);
                    auth::focus(self.edit_primary);
                }
                Reply::OtpSent(_, _, Err(e)) => {
                    self.busy = false;
                    self.status = e;
                }
                Reply::OtpVerified(_, Ok(vk::OtpOutcome::Ready(a)), remember) => {
                    self.busy = false;
                    self.finish_login(a, remember);
                }
                Reply::OtpVerified(mut session, Ok(vk::OtpOutcome::NeedPassword { sid }), _) => {
                    self.busy = false;
                    session.sid = sid;
                    self.status.clear();
                    self.auth_stage = AuthStage::PasswordInput { session };
                    auth::layout(self);
                    auth::focus(self.edit_secret);
                }
                Reply::OtpVerified(_, Err(e), _) => {
                    self.busy = false;
                    self.status = e;
                }
                Reply::PasswordAuth(Ok(vk::LoginOutcome::Ready(a)), _, _, remember) => {
                    self.busy = false;
                    self.finish_login(a, remember);
                }
                Reply::PasswordAuth(
                    Ok(vk::LoginOutcome::Need2Fa { mask }),
                    session,
                    password,
                    _,
                ) => {
                    self.busy = false;
                    self.auth_stage = AuthStage::TwoFactor {
                        session,
                        password,
                        mask: mask.clone(),
                    };
                    self.status = if mask.is_empty() {
                        "Введите код двухфакторной аутентификации".into()
                    } else {
                        format!("Введите код подтверждения ({mask})")
                    };
                    auth::layout(self);
                    auth::focus(self.edit_primary);
                }
                Reply::PasswordAuth(
                    Ok(vk::LoginOutcome::NeedCaptcha(challenge)),
                    session,
                    password,
                    _,
                ) => {
                    self.busy = false;
                    self.status = if challenge.is_not_robot() {
                        "Нажмите «Открыть проверку VK», пройдите её в браузере.".into()
                    } else if challenge.img.is_some() {
                        "Введите символы с картинки".into()
                    } else {
                        "Не удалось загрузить капчу. Попробуйте ещё раз или вход по QR-коду.".into()
                    };
                    let login = session.login.clone();
                    self.auth_stage = AuthStage::Captcha {
                        login,
                        session: Some(session),
                        password: Some(password),
                        code: None,
                        challenge,
                    };
                    auth::layout(self);
                    auth::focus(self.edit_primary);
                }
                Reply::PasswordAuth(Err(e), _, _, _) => {
                    self.busy = false;
                    self.status = e;
                }
                Reply::TrackSaved(vk_path, orig, res) => {
                    self.saving.remove(&vk_path);
                    match res {
                        Ok(local_path) => {
                            let local_str = local_path.to_string_lossy().to_string();
                            self.library.saved_cache.insert(vk_path, local_str.clone());
                            self.library.add(vec![Track {
                                path: local_str,
                                title: orig.title,
                                subtitle: orig.subtitle,
                                artist: orig.artist,
                                seconds: orig.seconds,
                                gain_db: orig.gain_db,
                                has_lyrics: orig.has_lyrics,
                                stream: String::new(),
                                art: String::new(),
                                album: None,
                            }]);
                            self.save();
                            if matches!(self.page, Page::Local | Page::Liked) {
                                let prev = self.offset;
                                self.filter();
                                self.offset =
                                    prev.min(self.shown.len().saturating_sub(self.rows()));
                            }
                            self.status = "Трек сохранён в медиатеку".into();
                        }
                        Err(e) => {
                            self.status = format!("Автосохранение: {e}");
                        }
                    }
                }
                Reply::UpdateCheck(manual, res) => match res {
                    Ok(Some(info)) => {
                        self.update_status =
                            format!("Найдено обновление {} — скачиваю…", info.version);
                        if self.settings.auto_update || manual {
                            let tx = self.sender.clone();
                            let h = self.hwnd as usize;
                            std::thread::spawn(move || {
                                let install_res = updater::download_and_install(&info);
                                let _ = tx.send(Reply::UpdateReady(install_res));
                                post(h as _, BATCH, 0, 0);
                            });
                        } else {
                            self.update_busy = false;
                        }
                    }
                    Ok(None) => {
                        self.update_busy = false;
                        if manual {
                            self.update_status = format!(
                                "Установлена актуальная версия ({})",
                                updater::CURRENT_VERSION
                            );
                        }
                    }
                    Err(e) => {
                        self.update_busy = false;
                        if manual {
                            self.update_status = e;
                        }
                    }
                },
                Reply::UpdateReady(res) => {
                    self.update_busy = false;
                    match res {
                        Ok(()) => {
                            self.update_status = "Перезапуск для установки обновления…".into();
                            self.force_exit = true;
                            post(self.hwnd, WM_CLOSE, 0, 0);
                        }
                        Err(e) => {
                            self.update_status = e;
                        }
                    }
                }
                Reply::List(gen, _, _, _) if gen != self.load_gen => {}
                Reply::List(_, section, offset, Err(e)) => {
                    self.busy = false;
                    self.bg_loading = false;
                    if vk::is_expired_token_err(&e)
                        && self.try_refresh_auth(Some((section, offset)), false)
                    {
                        self.status = "Обновляю сессию VK…".into();
                        continue;
                    }
                    if offset == 0 || self.pending_auto_next {
                        self.status = e;
                    }
                    if self.pending_auto_next {
                        self.pending_auto_next = false;
                        self.playing = false;
                        self.pos = 0.0;
                        self.audio.send(Command::Seek(0.0));
                        self.audio.send(Command::Poll);
                    }
                }
                Reply::List(_, section, offset, Ok(data)) => {
                    self.busy = false;
                    self.bg_loading = false;
                    let prev_offset = self.offset;
                    if offset == 0 {
                        self.api.clear();
                        self.offset = 0;
                        self.total = data.total;
                    } else if data.total.is_some() {
                        self.total = data.total;
                    }
                    self.section = section.clone();
                    let has_more = data.more && !(offset > 0 && data.tracks.is_empty());
                    self.more = has_more;
                    if offset > 0 && self.from_api && self.active_section.as_ref() == Some(&section)
                    {
                        self.extend_active_queue(offset, &data.tracks, has_more, data.total);
                    }
                    self.api.extend(data.tracks);
                    if section == vk::Section::Playlists {
                        if let Some(acc) = &self.account {
                            let uid = acc.id;
                            self.my_playlists = self
                                .api
                                .iter()
                                .filter_map(|t| match &t.album {
                                    Some(vk::Section::Album {
                                        owner, id, name, ..
                                    }) if *owner == uid => Some((*owner, *id, name.clone())),
                                    _ => None,
                                })
                                .collect();
                        }
                    }
                    if let Some(key) = Self::cache_key(&section) {
                        self.cache
                            .insert(key, (self.api.clone(), self.more, self.total));
                    }
                    self.status = if self.api.is_empty() {
                        if matches!(self.section, vk::Section::Similar { .. }) {
                            "Для этого трека VK не нашёл похожих".into()
                        } else {
                            "Здесь пока пусто".into()
                        }
                    } else if !matches!(self.section, vk::Section::Playlists | vk::Section::Friends)
                        && self.api.iter().all(|t| t.stream.is_empty())
                    {
                        "VK не выдал ссылки на воспроизведение".into()
                    } else {
                        String::new()
                    };
                    if self.page.is_vk() {
                        self.filter();
                        if offset > 0 {
                            self.offset = prev_offset.min(self.max_offset());
                        }
                    }
                    if self.pending_auto_next {
                        self.finish_pending_auto_next();
                    }
                    if self.page.is_vk()
                        && self.section == section
                        && self.section.is_deterministic()
                        && self.more
                    {
                        self.load_bg_next();
                    }
                }
                Reply::QueueList(gen, _, _, _) if gen != self.active_gen => {}
                Reply::QueueList(_, _, _, Err(e)) => {
                    self.active_loading = false;
                    if vk::is_expired_token_err(&e) && self.try_refresh_auth(None, true) {
                        self.status = "Обновляю сессию VK…".into();
                        continue;
                    }
                    if self.pending_auto_next {
                        self.pending_auto_next = false;
                        self.playing = false;
                        self.pos = 0.0;
                        self.status = e;
                        self.audio.send(Command::Seek(0.0));
                        self.audio.send(Command::Poll);
                    }
                }
                Reply::QueueList(_, section, offset, Ok(data)) => {
                    self.active_loading = false;
                    let has_more = data.more && !(offset > 0 && data.tracks.is_empty());
                    self.extend_active_queue(offset, &data.tracks, has_more, data.total);
                    if let Some(key) = Self::cache_key(&section) {
                        if let Some((cached_tracks, cached_more, cached_total)) =
                            self.cache.get_mut(&key)
                        {
                            if cached_tracks.len() == offset {
                                cached_tracks.extend(data.tracks.iter().cloned());
                                *cached_more = has_more;
                                if data.total.is_some() {
                                    *cached_total = data.total;
                                }
                            }
                        }
                    }
                    if self.page.is_vk() && self.section == section && self.api.len() == offset {
                        let prev_offset = self.offset;
                        self.api.extend(data.tracks);
                        self.more = has_more;
                        if data.total.is_some() {
                            self.total = data.total;
                        }
                        self.filter();
                        self.offset = prev_offset.min(self.max_offset());
                    }
                    if self.pending_auto_next {
                        self.finish_pending_auto_next();
                    } else if section.is_deterministic()
                        && self.active_more
                        && self.account.is_some()
                    {
                        self.maybe_prefetch_queue();
                    }
                }
                Reply::Local(list) => {
                    self.busy = false;
                    let n = self.library.tracks.len();
                    self.library.add(list);
                    self.go(Page::Local);
                    self.status = format!("Добавлено: {}", self.library.tracks.len() - n);
                    self.save();
                }
            }
        }
        auth::layout(self);
        self.pictures();
    }

    fn reset_queue(&mut self, i: usize) {
        self.playlist = self
            .shown
            .iter()
            .copied()
            .filter(|&j| {
                self.visible_tracks()
                    .get(j)
                    .is_some_and(|t| t.album.is_none() && (!t.remote() || !t.stream.is_empty()))
            })
            .collect();
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos() as u64;
        let mut order = PlayQueue::new(self.playlist.len(), seed);
        if let Some(j) = self.playlist.iter().position(|v| *v == i) {
            order.jump_to(j);
        }
        order.set_repeat(self.order.repeat());
        order.set_shuffle(self.order.is_shuffled());
        self.order = order;
        self.from_api = self.page.is_vk();
        self.active_gen = self.active_gen.wrapping_add(1);
        self.active_loading = false;
        self.pending_auto_next = false;
        if self.from_api {
            self.active = self.api.clone();
            self.active_section = Some(self.section.clone());
            self.active_more = self.more;
            self.active_total = self.total;
        } else {
            self.active.clear();
            self.active_section = None;
            self.active_more = false;
            self.active_total = None;
        }
    }

    fn extend_active_queue(
        &mut self,
        offset: usize,
        tracks: &[Track],
        more: bool,
        total: Option<usize>,
    ) {
        if self.active.len() != offset {
            return;
        }
        let base = self.active.len();
        self.active.extend(tracks.iter().cloned());
        let added: Vec<usize> = tracks
            .iter()
            .enumerate()
            .filter(|(_, t)| t.album.is_none() && (!t.remote() || !t.stream.is_empty()))
            .map(|(idx, _)| base + idx)
            .collect();
        let added_count = added.len();
        self.playlist.extend(added);
        self.order.extend(added_count);
        self.active_more = more && !tracks.is_empty();
        if total.is_some() {
            self.active_total = total;
        }
    }

    fn maybe_prefetch_queue(&mut self) {
        if !self.from_api || !self.active_more || self.active_loading {
            return;
        }
        let Some(section) = self.active_section.clone() else {
            return;
        };
        let Some(account) = self.account.clone() else {
            return;
        };
        if !section.is_deterministic() && !self.pending_auto_next && self.order.remaining() > 5 {
            return;
        }
        let same_view = self.page.is_vk()
            && self.section == section
            && self.api.len() == self.active.len()
            && (self.page == Page::VkSearch || self.query.trim().is_empty());
        if same_view {
            if !self.busy && !self.bg_loading {
                self.load_bg_next();
            }
            return;
        }
        self.active_loading = true;
        let gen = self.active_gen;
        let offset = self.active.len();
        let device_id = self.settings.device_id.clone();
        let delay_ms = if self.pending_auto_next { 0 } else { 250 };
        let tx = self.sender.clone();
        let h = self.hwnd as usize;
        std::thread::spawn(move || {
            let data = Self::fetch_paced(&account, &section, offset, &device_id, delay_ms);
            let _ = tx.send(Reply::QueueList(gen, section, offset, data));
            post(h as _, BATCH, 0, 0);
        });
    }

    fn finish_pending_auto_next(&mut self) {
        if let Some(p) = self.order.advance() {
            self.pending_auto_next = false;
            self.start(self.playlist[p]);
        } else if self.active_more && self.account.is_some() {
            self.maybe_prefetch_queue();
        } else {
            self.pending_auto_next = false;
            self.playing = false;
            self.pos = 0.0;
            self.audio.send(Command::Seek(0.0));
            self.audio.send(Command::Poll);
        }
    }

    fn stop(&mut self) {
        self.generation += 1;
        self.audio.send(Command::Stop);
        self.now = None;
        self.cover = None;
        self.pos = 0.0;
        self.duration = 0.0;
        self.playing = false;
        self.last_pos_for_stats = 0.0;
        self.accum_listen_secs = 0.0;
        self.playlist.clear();
        self.order = PlayQueue::new(0, 1);
        self.from_api = false;
        self.active.clear();
        self.active_section = None;
        self.active_more = false;
        self.active_total = None;
        self.active_gen = self.active_gen.wrapping_add(1);
        self.active_loading = false;
        self.pending_auto_next = false;
        self.sync_external_status();
    }

    pub fn sync_external_status(&mut self) {
        let track = self.track().cloned();
        self.taskbar.sync(
            self.hwnd,
            track.is_some(),
            self.playing,
            self.pos,
            self.duration,
        );
        if let Some(t) = &track {
            self.discord.update(Some(Activity {
                title: t.title.clone(),
                artist: t.artist.clone(),
                art_url: t.art.clone(),
                playing: self.playing,
                pos_secs: self.pos,
                duration_secs: if self.duration > 0.0 {
                    self.duration
                } else {
                    t.seconds as f64
                },
                rate: self.settings.playback_rate,
            }));
        } else {
            self.discord.clear();
        }
        self.sync_vk_broadcast(false);
    }

    pub fn sync_vk_broadcast(&mut self, force_clear: bool) {
        let desired = if !force_clear && self.settings.vk_broadcast && self.playing {
            self.track()
                .and_then(|t| vk::parse_vk_ids(&t.path).map(|(owner, id)| format!("{owner}_{id}")))
        } else {
            None
        };
        if desired == self.last_broadcast_audio {
            return;
        }
        let Some(acc) = self.account.clone() else {
            self.last_broadcast_audio = None;
            return;
        };
        self.last_broadcast_audio = desired.clone();
        let tx = self.sender.clone();
        let h = self.hwnd as usize;
        std::thread::spawn(move || {
            let res = vk::set_broadcast(&acc, desired.as_deref());
            let _ = tx.send(Reply::Broadcast(res));
            post(h as _, BATCH, 0, 0);
        });
    }

    pub fn open_lyrics_for(&mut self, track: Track) {
        self.lyrics_open = true;
        self.lyrics_loading = true;
        self.lyrics_error.clear();
        self.lyrics_scroll = 0;
        self.lyrics_data = None;
        self.lyrics_gen = self.lyrics_gen.wrapping_add(1);
        let gen = self.lyrics_gen;
        let acc = self.account.clone();
        let tx = self.sender.clone();
        let h = self.hwnd as usize;
        std::thread::spawn(move || {
            let res = lyrics::fetch(acc.as_deref(), &track);
            let _ = tx.send(Reply::LyricsLoaded(gen, res));
            post(h as _, BATCH, 0, 0);
        });
    }

    pub fn play_next(&mut self, i: usize) {
        let Some(t) = self.visible_tracks().get(i).cloned() else {
            return;
        };
        if t.album.is_some() || (t.remote() && t.stream.is_empty()) {
            return;
        }
        if self.now.is_none() || self.order.is_empty() {
            self.choose(i);
            return;
        }
        if self.page.is_vk() == self.from_api {
            let target_idx = if self.from_api {
                if self.active.get(i).is_some_and(|x| x.path == t.path) {
                    i
                } else {
                    self.active.push(t.clone());
                    self.active.len() - 1
                }
            } else {
                i
            };
            let pos_in_pl = if let Some(p) = self.playlist.iter().position(|&x| x == target_idx) {
                p
            } else {
                self.playlist.push(target_idx);
                self.playlist.len() - 1
            };
            self.order.insert_next(pos_in_pl);
            self.status = format!("Следующим: {}", t.title);
        } else if self.from_api {
            self.active.push(t.clone());
            let target_idx = self.active.len() - 1;
            self.playlist.push(target_idx);
            self.order.insert_next(self.playlist.len() - 1);
            self.status = format!("Следующим: {}", t.title);
        } else {
            // Queue is local, track is VK: switch active queue to contain current + next
            if let Some(cur) = self.track().cloned() {
                self.active = vec![cur, t.clone()];
                self.from_api = true;
                self.active_section = None;
                self.active_more = false;
                self.playlist = vec![0, 1];
                self.order = PlayQueue::new(2, self.generation as u64);
                self.now = Some(0);
                self.status = format!("Следующим: {}", t.title);
            }
        }
    }

    pub fn copy_track_title(&mut self, i: usize) {
        let Some(t) = self.visible_tracks().get(i) else {
            return;
        };
        let text = t.label();
        if crate::copy_to_clipboard(self.hwnd as usize, &text) {
            self.status = "Название скопировано".into();
        }
    }

    pub fn reveal_track_file(&mut self, i: usize) {
        let Some(t) = self.visible_tracks().get(i) else {
            return;
        };
        if !t.remote() {
            settings::reveal_in_explorer(&t.path);
        } else if let Some(local) = self.library.saved_cache.get(&t.path) {
            settings::reveal_in_explorer(local);
        }
    }

    pub fn open_playlist_rename(&mut self, owner: i64, id: i64, current_name: String) {
        self.modal = Modal::RenamePlaylist {
            owner,
            id,
            current_name: current_name.clone(),
        };
        auth::layout(self);
        auth::set_text(self.edit_primary, &current_name);
        auth::focus(self.edit_primary);
    }

    pub fn open_playlist_delete(&mut self, owner: i64, id: i64, name: String) {
        self.modal = Modal::ConfirmDeletePlaylist { owner, id, name };
        auth::layout(self);
    }

    fn record_play_once(&mut self) {
        if self.counted_play_gen == self.generation {
            return;
        }
        if let Some(t) = self.track().cloned() {
            self.counted_play_gen = self.generation;
            self.stats.record_play(&t);
            let _ = self.stats.save();
        }
    }

    fn start(&mut self, index: usize) {
        self.pending_auto_next = false;
        self.now = Some(index);
        let Some(t) = self.track().cloned() else {
            self.stop();
            return;
        };
        self.pos = 0.0;
        self.duration = t.seconds as f64;
        self.last_pos_for_stats = 0.0;
        self.accum_listen_secs = 0.0;
        self.cover = None;
        self.status.clear();
        let mut open_track = t.clone();
        if self.from_api {
            if let Some(local_path) = self.library.saved_cache.get(&t.path).cloned() {
                if std::path::Path::new(&local_path).is_file() {
                    open_track.path = local_path;
                    open_track.stream.clear();
                } else {
                    self.library.saved_cache.remove(&t.path);
                }
            }
            if open_track.remote() && t.stream.is_empty() {
                self.stop();
                self.status = "VK не выдал ссылку на трек".into();
                return;
            }
            self.cover = self.images.get(&t.art).filter(|b| !b.is_empty()).cloned();
            if open_track.remote()
                && self.settings.auto_save_tracks
                && !t.stream.is_empty()
                && self.saving.insert(t.path.clone())
            {
                let orig = t.clone();
                let vk_path = t.path.clone();
                let dest_dir = library::saved_dir();
                let tx = self.sender.clone();
                let h = self.hwnd as usize;
                std::thread::spawn(move || {
                    let res = vk::download_track(&orig, &dest_dir);
                    let _ = tx.send(Reply::TrackSaved(vk_path, orig, res));
                    post(h as _, BATCH, 0, 0);
                });
            }
        }
        if !self.from_api {
            self.library.last = t.path.clone();
        }
        self.generation += 1;
        self.audio.send(Command::Open(
            self.generation,
            Box::new(open_track),
            self.volume,
            self.settings.playback_rate,
            self.settings.normalize_volume,
        ));
        if self.lyrics_open {
            self.open_lyrics_for(t);
        }
        self.sync_external_status();
        self.maybe_prefetch_queue();
    }

    fn step(&mut self, back: bool, automatic: bool) {
        if self.order.is_empty() {
            if let Some(&i) = self.shown.first() {
                self.choose(i);
            }
            return;
        }
        let repeat = self.order.repeat();
        if !automatic && repeat == RepeatMode::One {
            self.order.set_repeat(RepeatMode::All);
        }
        let next = if back {
            self.order.prev()
        } else {
            self.order.advance()
        };
        self.order.set_repeat(repeat);
        if let Some(p) = next {
            self.start(self.playlist[p]);
        } else if !back && self.from_api && self.active_more && self.account.is_some() {
            self.pending_auto_next = true;
            self.status = "Загрузка следующих треков…".into();
            self.maybe_prefetch_queue();
        } else if automatic {
            self.playing = false;
            self.pos = 0.0;
            self.audio.send(Command::Seek(0.0));
            self.audio.send(Command::Poll);
        } else {
            let p = if back { self.order.len() - 1 } else { 0 };
            let i = self.playlist[p];
            self.order.jump_to(p);
            self.start(i);
        }
    }

    fn media_debounced(&mut self) -> bool {
        let now = std::time::Instant::now();
        if self
            .last_media_key
            .is_some_and(|prev| now.duration_since(prev).as_millis() < 260)
        {
            return true;
        }
        self.last_media_key = Some(now);
        false
    }

    pub fn smart_prev(&mut self, from_media_key: bool) {
        if from_media_key && self.media_debounced() {
            return;
        }
        if self.now.is_some() && self.pos > 3.5 {
            self.pos = 0.0;
            self.audio.send(Command::Seek(0.0));
            self.audio.send(Command::Poll);
        } else {
            self.step(true, false);
        }
    }

    pub fn smart_next(&mut self, from_media_key: bool) {
        if from_media_key && self.media_debounced() {
            return;
        }
        self.step(false, false);
    }

    pub fn smart_toggle(&mut self, from_media_key: bool) {
        if from_media_key && self.media_debounced() {
            return;
        }
        self.act(Action::Toggle, 0);
    }

    pub fn events(&mut self) {
        while let Ok((n, e)) = self.audio.rx.try_recv() {
            if n != self.generation {
                continue;
            }
            match e {
                Event::StateChanged => self.audio.send(Command::Poll),
                Event::Next => self.smart_next(true),
                Event::Previous => self.smart_prev(true),
                Event::Position(p, d, b) => {
                    if b && p > self.last_pos_for_stats {
                        let delta = p - self.last_pos_for_stats;
                        if delta < 5.0 {
                            self.accum_listen_secs += delta;
                            let whole = self.accum_listen_secs.floor() as u64;
                            if whole >= 1 {
                                self.accum_listen_secs -= whole as f64;
                                if let Some(t) = self.track().cloned() {
                                    self.stats.add_listen_secs(&t, whole);
                                    self.stats_dirty_secs += whole;
                                    if self.stats_dirty_secs >= 30 {
                                        self.stats_dirty_secs = 0;
                                        let _ = self.stats.save();
                                    }
                                }
                            }
                            if p >= 10.0 {
                                self.record_play_once();
                            }
                        }
                    }
                    self.last_pos_for_stats = p;
                    self.pos = p;
                    if d > 0.0 {
                        self.duration = d;
                    }
                    self.playing = b;
                    self.sync_external_status();
                }
                Event::Cover(bytes) => self.cover = Some(bytes),
                Event::End => {
                    self.record_play_once();
                    if let Some(t) = self.track() {
                        self.played.insert(t.path.clone());
                    }
                    self.step(false, true);
                }
                Event::Error(reason) => {
                    self.stop();
                    self.status = if reason.is_empty() {
                        "Не удалось воспроизвести.".into()
                    } else {
                        format!("Ошибка: {reason}")
                    };
                }
            }
        }
    }

    pub fn go(&mut self, page: Page) {
        let leaving_auth = self.page.is_vk() && !page.is_vk();
        if leaving_auth {
            self.cancel_qr();
            self.auth_stage = AuthStage::Normal;
        }
        self.lyrics_open = false;
        self.modal = Modal::None;
        self.page = page;
        self.offset = 0;
        self.settings_scroll = 0;
        self.stats_scroll = 0;
        if page != Page::VkSearch {
            self.query.clear();
        }
        self.search = page == Page::VkSearch && self.account.is_some();
        self.status.clear();
        if page.is_vk() {
            if self.account.is_some() {
                if page == Page::VkSearch {
                    self.load_gen += 1;
                    self.busy = false;
                    self.bg_loading = false;
                    self.api.clear();
                    self.shown.clear();
                    self.more = false;
                    self.total = None;
                    self.section = vk::Section::Search(String::new());
                } else {
                    self.load_opts(page.section(&self.query), false, false);
                }
            } else {
                self.load_gen += 1;
                self.busy = false;
                self.bg_loading = false;
                self.api.clear();
                self.shown.clear();
                self.total = None;
                self.maybe_auto_qr();
            }
        } else {
            self.load_gen += 1;
            self.busy = false;
            self.bg_loading = false;
            self.filter();
        }
        auth::layout(self);
        if page == Page::Local
            && self.settings.restore_last_track
            && self.now.is_none()
            && self.order.is_empty()
        {
            if let Some(i) = self
                .library
                .tracks
                .iter()
                .position(|t| t.path == self.library.last)
            {
                self.reset_queue(i);
            }
        }
        self.pictures();
    }

    pub fn selected(&self, i: usize) -> bool {
        self.track()
            .zip(self.visible_tracks().get(i))
            .is_some_and(|(x, y)| x.path == y.path && y.album.is_none())
    }

    fn choose(&mut self, i: usize) {
        let Some(t) = self.visible_tracks().get(i) else {
            return;
        };
        if let Some(album) = t.album.clone() {
            self.load(album, false);
            return;
        }
        if self.selected(i) {
            self.audio.send(Command::Toggle);
            return;
        }
        if t.remote() && t.stream.is_empty() {
            self.status = "У этой записи нет доступного потока".into();
            return;
        }
        self.reset_queue(i);
        self.start(i);
    }

    pub fn hit(&self, x: i32, y: i32) -> Option<Action> {
        self.hits
            .iter()
            .rev()
            .find(|(r, _)| x >= r.left && x < r.right && y >= r.top && y < r.bottom)
            .map(|(_, a)| *a)
    }

    pub fn seek_bar_rect(&self) -> (i32, i32) {
        let left_info_right = (self.w / 4).clamp(210, 300);
        let right_controls_left = self.w - 322;
        let span_start = left_info_right + 52;
        let span_end = right_controls_left - 56;
        let avail = (span_end - span_start).max(140);
        let bar_w = avail.min(400);
        (span_start + (avail - bar_w) / 2, bar_w)
    }

    pub fn vol_bar_rect(&self) -> (i32, i32) {
        let bar_w = 72;
        (self.w - 126, bar_w)
    }

    pub fn speed_bar_rect(&self) -> (i32, i32) {
        let (vx, _) = self.vol_bar_rect();
        (vx - 124, 86)
    }

    pub fn settings_speed_bar_rect(&self) -> (i32, i32) {
        let left = auth::SIDEBAR_W + 28;
        let card_w = (self.w - left - 32).min(680);
        (left + card_w - 198, 180)
    }

    pub fn displayed_speed(&self) -> f64 {
        self.speed_preview.unwrap_or(self.settings.playback_rate)
    }

    pub fn commit_speed_preview(&mut self) {
        if let Some(rate) = self.speed_preview.take() {
            if (self.settings.playback_rate - rate).abs() > 0.001 {
                self.settings.playback_rate = rate;
                let _ = self.settings.save();
                self.audio.send(Command::Rate(rate));
                self.sync_external_status();
            }
        }
    }

    pub fn reset_speed(&mut self) {
        self.speed_preview = None;
        if (self.settings.playback_rate - 1.0).abs() > 0.001 {
            self.settings.playback_rate = 1.0;
            let _ = self.settings.save();
            self.audio.send(Command::Rate(1.0));
            self.sync_external_status();
        }
    }

    pub fn act_drag(&mut self, a: Action, x: i32, y: i32) {
        match a {
            Action::Seek => {
                let (bx, bw) = self.seek_bar_rect();
                let r = ((x - bx) as f64 / bw as f64).clamp(0.0, 1.0);
                if self.duration > 0.0 {
                    self.pos = self.duration * r;
                    self.last_pos_for_stats = self.pos;
                }
                self.audio.send(Command::Seek(r));
                self.audio.send(Command::Poll);
            }
            Action::Volume => {
                let (vx, vw) = self.vol_bar_rect();
                let v = (((x - vx) as f64 / vw as f64) * 100.0)
                    .round()
                    .clamp(0.0, 100.0) as u8;
                self.volume = v;
                if v > 0 {
                    self.muted_prev_vol = None;
                }
                self.audio.send(Command::Volume(self.volume));
            }
            Action::ScrollTrack => {
                let max_off = self.max_offset();
                if max_off > 0 {
                    let top = self.top() + 4;
                    let total_h = (self.rows() as i32 * self.row_h()).max(40);
                    let r = ((y - top) as f64 / total_h as f64).clamp(0.0, 1.0);
                    self.offset = (r * max_off as f64).round() as usize;
                    self.maybe_lazy_load();
                    self.pictures();
                }
            }
            Action::ScrollSettings => {
                let max_scroll = self.settings_max_scroll();
                if max_scroll > 0 {
                    let top = 100;
                    let total_h = (self.h - auth::DECK_H - top - 8).max(40);
                    let r = ((y - top) as f64 / total_h as f64).clamp(0.0, 1.0);
                    self.settings_scroll = (r * max_scroll as f64).round() as i32;
                }
            }
            Action::ScrollStats => {
                let max_scroll = self.stats_max_scroll();
                if max_scroll > 0 {
                    let top = 100;
                    let total_h = (self.h - auth::DECK_H - top - 8).max(40);
                    let r = ((y - top) as f64 / total_h as f64).clamp(0.0, 1.0);
                    self.stats_scroll = (r * max_scroll as f64).round() as i32;
                }
            }
            Action::ScrollLyrics => {
                let max_scroll = self.lyrics_max_scroll();
                if max_scroll > 0 {
                    let top = 92;
                    let total_h = (self.h - auth::DECK_H - top - 12).max(40);
                    let r = ((y - top) as f64 / total_h as f64).clamp(0.0, 1.0);
                    self.lyrics_scroll = (r * max_scroll as f64).round() as i32;
                }
            }
            Action::SpeedBar => {
                let (sx, sw) = self.speed_bar_rect();
                let r = ((x - sx) as f64 / sw.max(1) as f64).clamp(0.0, 1.0);
                self.speed_preview = Some(settings::snap_rate(r));
            }
            Action::SpeedBarSettings => {
                let (sx, sw) = self.settings_speed_bar_rect();
                let r = ((x - sx) as f64 / sw.max(1) as f64).clamp(0.0, 1.0);
                self.speed_preview = Some(settings::snap_rate(r));
            }
            _ => {}
        }
    }

    pub fn act(&mut self, a: Action, x: i32) {
        use Action::*;
        if !matches!(a, Search | Clear) {
            self.search = false;
        }
        match a {
            Page(p) => self.go(p),
            Back => match self.section {
                vk::Section::Album { .. } => self.load_opts(vk::Section::Playlists, false, false),
                vk::Section::FriendAudio { .. } => {
                    self.load_opts(vk::Section::Friends, false, false)
                }
                _ => self.load_opts(self.page.section(&self.query), false, false),
            },
            Add => post(self.hwnd, OPEN_FILE, 0, 0),
            Export => post(self.hwnd, SAVE_FILE, 0, 0),
            AuthTab(tab) => {
                if !self.busy && self.auth_tab != tab {
                    self.cancel_qr();
                    self.auth_stage = AuthStage::Normal;
                    self.auth_tab = tab;
                    self.status.clear();
                    auth::layout(self);
                    match tab {
                        crate::app::AuthTab::Qr => self.begin_qr(),
                        crate::app::AuthTab::Phone => unsafe {
                            SetFocus(self.edit_primary);
                        },
                    }
                }
            }
            NewQr => self.begin_qr(),
            SubmitQrCode => self.submit_qr_code(),
            PickMethod(i) => self.pick_method(i),
            SwitchToQrFromMethods => {
                if !self.busy {
                    self.cancel_qr();
                    self.auth_stage = AuthStage::Normal;
                    self.auth_tab = crate::app::AuthTab::Qr;
                    self.status.clear();
                    auth::layout(self);
                    self.begin_qr();
                }
            }
            BackToMethods => {
                let maybe_session = match self.auth_stage.clone() {
                    AuthStage::OtpCode { session, .. }
                    | AuthStage::PasswordInput { session }
                    | AuthStage::TwoFactor { session, .. } => Some(session),
                    _ => None,
                };
                if let Some(session) = maybe_session {
                    self.auth_stage = AuthStage::Methods(session);
                    self.status.clear();
                    auth::layout(self);
                } else {
                    self.auth_stage = AuthStage::Normal;
                    self.status.clear();
                    auth::layout(self);
                }
            }
            CancelAuthStage => {
                self.auth_stage = AuthStage::Normal;
                self.status.clear();
                auth::layout(self);
                if self.auth_tab == crate::app::AuthTab::Qr && self.challenge.is_none() {
                    self.begin_qr();
                } else if self.auth_tab == crate::app::AuthTab::Phone {
                    auth::focus(self.edit_primary);
                }
            }
            LoginSubmit => match self.auth_tab {
                crate::app::AuthTab::Phone => self.submit_phone_step(),
                crate::app::AuthTab::Qr => {
                    if self.auth_stage == AuthStage::QrCode {
                        self.submit_qr_code();
                    }
                }
            },
            OpenCaptchaBrowser => self.open_captcha_browser(),
            Remember => self.remember = !self.remember,
            Logout => {
                if !self.busy {
                    self.sync_vk_broadcast(true);
                    if self.from_api {
                        self.stop();
                    }
                    self.api.clear();
                    self.images.clear();
                    self.cache.clear();
                    self.added_vk.clear();
                    self.my_playlists.clear();
                    self.account = None;
                    self.auth_tab = crate::app::AuthTab::Phone;
                    self.auth_stage = AuthStage::Normal;
                    self.cancel_qr();
                    self.remember = true;
                    self.more = false;
                    self.total = None;
                    self.bg_loading = false;
                    self.refreshing_auth = false;
                    self.pending_refresh_list = None;
                    self.pending_refresh_queue = false;
                    self.section = vk::Section::Mine;
                    self.saved = !auth::forget();
                    self.go(crate::app::Page::VkMine);
                    if self.saved {
                        self.status = "Не удалось удалить токен из диспетчера Windows".into();
                    }
                }
            }
            Refresh => self.load(self.section.clone(), false),
            PlayAll => {
                if let Some(i) = self.shown.iter().copied().find(|&i| {
                    self.visible_tracks()
                        .get(i)
                        .is_some_and(|t| t.album.is_none() && (!t.remote() || !t.stream.is_empty()))
                }) {
                    self.choose(i);
                }
            }
            AddVkTrack(i) => {
                let (Some(acc), Some(t)) = (self.account.clone(), self.api.get(i).cloned()) else {
                    return;
                };
                if let Some((owner_id, audio_id)) = vk::parse_vk_ids(&t.path) {
                    let tx = self.sender.clone();
                    let h = self.hwnd as usize;
                    let path = t.path.clone();
                    std::thread::spawn(move || {
                        let res = vk::add_audio(&acc, owner_id, audio_id).map(|_| ());
                        let _ = tx.send(Reply::Added(path, res));
                        post(h as _, BATCH, 0, 0);
                    });
                }
            }
            DeleteVkTrack(i) => {
                let (Some(acc), Some(t)) = (self.account.clone(), self.api.get(i).cloned()) else {
                    return;
                };
                if let Some((owner_id, audio_id)) = vk::parse_vk_ids(&t.path) {
                    let tx = self.sender.clone();
                    let h = self.hwnd as usize;
                    let path = t.path.clone();
                    std::thread::spawn(move || {
                        let res = vk::delete_audio(&acc, owner_id, audio_id);
                        let _ = tx.send(Reply::Deleted(path, res));
                        post(h as _, BATCH, 0, 0);
                    });
                }
            }
            PlayNext(i) => self.play_next(i),
            SimilarTracks(i) => {
                let Some(t) = self.api.get(i).cloned() else {
                    return;
                };
                if let Some((owner, id)) = vk::parse_vk_ids(&t.path) {
                    self.lyrics_open = false;
                    let section = vk::Section::Similar {
                        target: format!("{owner}_{id}"),
                        title: format!("Похожие: {}", t.title),
                    };
                    self.load(section, false);
                }
            }
            SimilarCurrent => {
                if self.account.is_none() {
                    return;
                }
                if let Some(t) = self.track().cloned() {
                    if let Some((owner, id)) = vk::parse_vk_ids(&t.path) {
                        self.lyrics_open = false;
                        self.page = crate::app::Page::VkForYou;
                        let section = vk::Section::Similar {
                            target: format!("{owner}_{id}"),
                            title: format!("Похожие: {}", t.title),
                        };
                        self.load(section, false);
                    }
                }
            }
            ToggleLyrics => {
                if self.lyrics_open {
                    self.lyrics_open = false;
                } else if let Some(t) = self.track().cloned() {
                    if self
                        .lyrics_data
                        .as_ref()
                        .is_some_and(|l| l.track_path == t.path)
                    {
                        self.lyrics_open = true;
                    } else {
                        self.open_lyrics_for(t);
                    }
                } else {
                    self.status = "Включите трек, чтобы посмотреть текст".into();
                }
            }
            OpenTrackLyrics(i) => {
                if let Some(t) = self.visible_tracks().get(i).cloned() {
                    if t.album.is_none() {
                        self.open_lyrics_for(t);
                    }
                }
            }
            SpeedBar | SpeedBarSettings => {}
            ToggleNormalize => {
                self.settings.normalize_volume = !self.settings.normalize_volume;
                let _ = self.settings.save();
                self.audio
                    .send(Command::Normalize(self.settings.normalize_volume));
            }
            ToggleVkBroadcast => {
                self.settings.vk_broadcast = !self.settings.vk_broadcast;
                let _ = self.settings.save();
                self.sync_vk_broadcast(!self.settings.vk_broadcast);
                self.status = if self.settings.vk_broadcast {
                    "Трансляция в статус VK включена".into()
                } else {
                    "Трансляция в статус VK выключена".into()
                };
            }
            ToggleDiscordRpc => {
                self.settings.discord_rpc = !self.settings.discord_rpc;
                let _ = self.settings.save();
                self.discord.configure(
                    self.settings.discord_rpc,
                    self.settings.discord_client_id.clone(),
                );
                self.sync_external_status();
            }
            OpenCreatePlaylist => {
                if self.account.is_some() {
                    self.modal = Modal::CreatePlaylist;
                    auth::layout(self);
                    auth::clear(self.edit_primary);
                    auth::focus(self.edit_primary);
                }
            }
            OpenRenamePlaylist(owner, id) => {
                let current_name = if let vk::Section::Album {
                    owner: cur_o,
                    id: cur_id,
                    name,
                    ..
                } = &self.section
                {
                    if *cur_o == owner && *cur_id == id {
                        name.clone()
                    } else {
                        String::new()
                    }
                } else {
                    self.my_playlists
                        .iter()
                        .find(|(o, pid, _)| *o == owner && *pid == id)
                        .map(|(_, _, n)| n.clone())
                        .unwrap_or_default()
                };
                self.open_playlist_rename(owner, id, current_name);
            }
            OpenDeletePlaylist(owner, id) => {
                let name = if let vk::Section::Album {
                    owner: cur_o,
                    id: cur_id,
                    name,
                    ..
                } = &self.section
                {
                    if *cur_o == owner && *cur_id == id {
                        name.clone()
                    } else {
                        String::new()
                    }
                } else {
                    self.my_playlists
                        .iter()
                        .find(|(o, pid, _)| *o == owner && *pid == id)
                        .map(|(_, _, n)| n.clone())
                        .unwrap_or_default()
                };
                self.open_playlist_delete(owner, id, name);
            }
            ModalCancel => {
                self.modal = Modal::None;
                auth::layout(self);
            }
            ModalConfirm => {
                let Some(acc) = self.account.clone() else {
                    self.modal = Modal::None;
                    auth::layout(self);
                    return;
                };
                let modal = std::mem::replace(&mut self.modal, Modal::None);
                match modal {
                    Modal::None => {}
                    Modal::CreatePlaylist => {
                        let title = auth::read(self.edit_primary);
                        auth::layout(self);
                        if title.is_empty() {
                            self.status = "Введите название плейлиста".into();
                            return;
                        }
                        self.status = "Создаю плейлист…".into();
                        let tx = self.sender.clone();
                        let h = self.hwnd as usize;
                        let name_copy = title.clone();
                        std::thread::spawn(move || {
                            let res = vk::create_playlist(&acc, &title);
                            let _ = tx.send(Reply::PlaylistCreated(name_copy, res));
                            post(h as _, BATCH, 0, 0);
                        });
                    }
                    Modal::RenamePlaylist { owner, id, .. } => {
                        let title = auth::read(self.edit_primary);
                        auth::layout(self);
                        if title.is_empty() {
                            self.status = "Введите название плейлиста".into();
                            return;
                        }
                        self.status = "Переименовываю плейлист…".into();
                        let tx = self.sender.clone();
                        let h = self.hwnd as usize;
                        let name_copy = title.clone();
                        std::thread::spawn(move || {
                            let res = vk::edit_playlist(&acc, owner, id, &title);
                            let _ = tx.send(Reply::PlaylistEdited(owner, id, name_copy, res));
                            post(h as _, BATCH, 0, 0);
                        });
                    }
                    Modal::ConfirmDeletePlaylist { owner, id, .. } => {
                        auth::layout(self);
                        self.status = "Удаляю плейлист…".into();
                        let tx = self.sender.clone();
                        let h = self.hwnd as usize;
                        std::thread::spawn(move || {
                            let res = vk::delete_playlist(&acc, owner, id);
                            let _ = tx.send(Reply::PlaylistDeleted(owner, id, res));
                            post(h as _, BATCH, 0, 0);
                        });
                    }
                }
            }
            AddTrackToPlaylist(track_idx, pl_owner, pl_id) => {
                let (Some(acc), Some(t)) = (self.account.clone(), self.api.get(track_idx).cloned())
                else {
                    return;
                };
                if let Some((owner_id, audio_id)) = vk::parse_vk_ids(&t.path) {
                    let pl_name = self
                        .my_playlists
                        .iter()
                        .find(|(o, id, _)| *o == pl_owner && *id == pl_id)
                        .map(|(_, _, n)| n.clone())
                        .unwrap_or_else(|| "плейлист".into());
                    let audio_str = format!("{owner_id}_{audio_id}");
                    let tx = self.sender.clone();
                    let h = self.hwnd as usize;
                    std::thread::spawn(move || {
                        let res = vk::add_to_playlist(&acc, pl_owner, pl_id, &audio_str);
                        let _ = tx.send(Reply::AddedToPlaylist(pl_name, res));
                        post(h as _, BATCH, 0, 0);
                    });
                }
            }
            ResetStats => {
                self.stats.reset();
                self.stats_scroll = 0;
                let _ = self.stats.save();
                self.status = "Статистика сброшена".into();
            }
            OpenGithubRepo => settings::open_url("https://github.com/DXR1DXR/VKA"),
            OpenGithubIssues => settings::open_url("https://github.com/DXR1DXR/VKA/issues"),
            Toggle => {
                if self.now.is_some() {
                    self.audio.send(Command::Toggle);
                } else if let Some(p) = self.order.current() {
                    self.start(self.playlist[p]);
                } else {
                    self.step(false, false);
                }
            }
            Next => self.smart_next(false),
            Prev => self.smart_prev(false),
            Shuffle => {
                let next = !self.order.is_shuffled();
                self.order.set_shuffle(next);
                if next {
                    self.maybe_prefetch_queue();
                }
            }
            Repeat => self.order.set_repeat(match self.order.repeat() {
                RepeatMode::Off => RepeatMode::All,
                RepeatMode::All => RepeatMode::One,
                RepeatMode::One => RepeatMode::Off,
            }),
            Mute => {
                if self.volume > 0 {
                    self.muted_prev_vol = Some(self.volume);
                    self.volume = 0;
                } else {
                    self.volume = self.muted_prev_vol.take().unwrap_or(70);
                }
                self.audio.send(Command::Volume(self.volume));
            }
            Play(i) => self.choose(i),
            Like(i) => {
                if let Some(t) = self.library.tracks.get(i) {
                    if !self.library.liked.remove(&t.path) {
                        self.library.liked.insert(t.path.clone());
                    }
                    if self.page == crate::app::Page::Liked {
                        self.filter();
                    }
                    self.save();
                }
            }
            Remove(i) => {
                if i < self.library.tracks.len() {
                    if !self.from_api {
                        if self.now == Some(i) {
                            self.stop();
                        } else {
                            let n = self.now.map(|p| if p > i { p - 1 } else { p });
                            self.playlist.retain(|p| *p != i);
                            for p in &mut self.playlist {
                                if *p > i {
                                    *p -= 1;
                                }
                            }
                            let mut queue =
                                PlayQueue::new(self.playlist.len(), self.generation as u64);
                            if let Some(current) = n {
                                if let Some(index) =
                                    self.playlist.iter().position(|p| *p == current)
                                {
                                    queue.jump_to(index);
                                }
                            }
                            queue.set_repeat(self.order.repeat());
                            queue.set_shuffle(self.order.is_shuffled());
                            self.order = queue;
                            self.now = n;
                        }
                    }
                    let t = self.library.tracks.remove(i);
                    self.library.liked.remove(&t.path);
                    self.filter();
                    self.save();
                }
            }
            Seek | Volume => self.act_drag(a, x, 0),
            ScrollTrack | ScrollSettings | ScrollStats | ScrollLyrics => {}
            Search => self.search = true,
            Clear => {
                self.query.clear();
                self.filter();
            }
            SetTheme(theme) => {
                self.settings.theme = theme;
                let _ = self.settings.save();
                self.apply_theme_dwm();
                unsafe {
                    InvalidateRect(self.edit_primary, null(), 1);
                    InvalidateRect(self.edit_secret, null(), 1);
                }
            }
            ToggleCompact => {
                self.settings.compact_rows = !self.settings.compact_rows;
                let _ = self.settings.save();
            }
            ToggleHideToTray => {
                self.settings.hide_to_tray_on_close = !self.settings.hide_to_tray_on_close;
                let _ = self.settings.save();
            }
            ToggleAutostart => {
                let next = !self.settings.autostart;
                if settings::apply_autostart(next) {
                    self.settings.autostart = next;
                    let _ = self.settings.save();
                } else {
                    self.status = "Не удалось изменить автозапуск".into();
                }
            }
            CycleSeekStep => {
                self.settings.seek_step_secs = match self.settings.seek_step_secs {
                    5 => 10,
                    10 => 15,
                    _ => 5,
                };
                let _ = self.settings.save();
            }
            ToggleHighlightPlayed => {
                self.settings.highlight_played = !self.settings.highlight_played;
                let _ = self.settings.save();
            }
            ToggleRestoreLast => {
                self.settings.restore_last_track = !self.settings.restore_last_track;
                let _ = self.settings.save();
            }
            ToggleAutoSave => {
                self.settings.auto_save_tracks = !self.settings.auto_save_tracks;
                let _ = self.settings.save();
            }
            ToggleAutoUpdate => {
                self.settings.auto_update = !self.settings.auto_update;
                let _ = self.settings.save();
            }
            CheckUpdates => self.check_updates(true),
            OpenDataFolder => settings::open_data_folder(),
            ClearCache => {
                self.images.clear();
                self.requests.clear();
                self.status = "Кэш обложек очищен".into();
                self.pictures();
            }
        }
    }

    pub fn tick(&self) {
        unsafe {
            KillTimer(self.hwnd, 1);
            if self.playing && IsWindowVisible(self.hwnd) != 0 && IsIconic(self.hwnd) == 0 {
                SetTimer(self.hwnd, 1, 500, None);
            }
        }
    }
}

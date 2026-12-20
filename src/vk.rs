use crate::library::Track;
use serde_json::Value;
use std::sync::OnceLock;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

pub const APP_ID: &str = "2274003";
pub const CLIENT_SECRET: &str = "hHbZxrka2uZ6jB1inYsH";
pub const API_VERSION: &str = "5.291";
pub const QR_API_VERSION: &str = "5.280";
pub const USER_AGENT: &str =
    "VKAndroidApp/8.154-99999 (Android 14; SDK 34; arm64-v8a; SM-A546B; ru; 1080x2340)";

#[derive(Clone, Debug, PartialEq, Default)]
pub enum Section {
    #[default]
    Mine,
    ForYou,
    Playlists,
    Friends,
    FriendAudio {
        id: i64,
        name: String,
    },
    Album {
        owner: i64,
        id: i64,
        key: String,
        name: String,
    },
    Search(String),
}

impl Section {
    pub fn title(&self) -> &str {
        match self {
            Self::Mine => "Моя музыка",
            Self::ForYou => "Для вас",
            Self::Playlists => "Плейлисты",
            Self::Friends => "Друзья",
            Self::FriendAudio { name, .. } => name,
            Self::Album { name, .. } => name,
            Self::Search(_) => "Поиск",
        }
    }
}

pub struct Account {
    pub id: i64,
    pub name: String,
    pub token: String,
    pub photo: String,
}

pub enum LoginOutcome {
    Ready(Account),
    Need2Fa { mask: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerificationMethod {
    pub name: String,
    pub info: String,
    pub priority: i64,
}

impl VerificationMethod {
    pub fn title(&self) -> &'static str {
        match self.name.as_str() {
            "push" => "Уведомление VK",
            "sms" => "SMS-сообщение",
            "callreset" => "Звонок-сброс",
            "email" => "Почта",
            "codegen" => "Приложение для кодов",
            "reserve_code" => "Резервный код",
            "password" => "Пароль",
            _ => "Код подтверждения",
        }
    }

    pub fn subtitle(&self) -> String {
        if !self.info.is_empty() {
            return self.info.clone();
        }
        match self.name.as_str() {
            "push" => "Отправим код в приложение VK",
            "sms" => "Получить код по SMS",
            "callreset" => "Последний код входящего звонка",
            "email" => "Код придёт на привязанную почту",
            "codegen" => "Код из приложения-аутентификатора",
            "reserve_code" => "Один из сохранённых резервных кодов",
            "password" => "Войти с помощью пароля",
            _ => "Подтвердить вход кодом",
        }
        .to_string()
    }

    pub fn icon(&self) -> &'static str {
        match self.name.as_str() {
            "push" => "\u{e7e7}",
            "sms" => "\u{e8bd}",
            "callreset" => "\u{e717}",
            "email" => "\u{e715}",
            "codegen" => "\u{e72e}",
            "reserve_code" => "\u{e8d7}",
            "password" => "\u{e72e}",
            _ => "\u{e8d7}",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthSession {
    pub login: String,
    pub anon: String,
    pub sid: String,
    pub methods: Vec<VerificationMethod>,
}

pub enum OtpOutcome {
    Ready(Account),
    NeedPassword { sid: String },
}

pub struct Items {
    pub tracks: Vec<Track>,
    pub more: bool,
}

pub(crate) fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::config::Config::builder()
            .tls_config(
                TlsConfig::builder()
                    .provider(TlsProvider::NativeTls)
                    .root_certs(RootCerts::PlatformVerifier)
                    .build(),
            )
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(std::time::Duration::from_secs(18)))
            .build()
            .new_agent()
    })
}

pub(crate) fn vk_post(url: &str, form: &[(&str, &str)]) -> Result<Value, String> {
    agent()
        .post(url)
        .header("User-Agent", USER_AGENT)
        .header("X-VK-Android-Client", "new")
        .header("Referer", "https://id.vk.ru/")
        .header("Origin", "https://id.vk.ru")
        .send_form(form.iter().copied())
        .map_err(|_| "Нет ответа от API VK. Проверьте соединение".to_string())?
        .body_mut()
        .read_json()
        .map_err(|_| "Не удалось прочитать ответ VK".to_string())
}

pub(crate) fn error(value: Value) -> Result<Value, String> {
    if let Some(e) = value.get("error") {
        let n = e["error_code"].as_i64().unwrap_or(-1);
        let msg = match n {
            5 => "Недействительный токен. Войдите заново",
            6 => "Слишком много запросов. Повторите позже",
            14 | 17 => "VK требует подтверждение аккаунта",
            7 | 15 | 201 | 270 => "У приложения нет прав на этот раздел",
            100 => "VK отклонил параметры запроса",
            _ => e["error_msg"].as_str().unwrap_or("Метод недоступен"),
        };
        return Err(format!("{msg} · VK {n}"));
    }
    value
        .get("response")
        .cloned()
        .ok_or_else(|| "Неизвестный ответ VK".into())
}

fn call(token: &str, method: &str, params: &[(&str, String)]) -> Result<Value, String> {
    let mut args = vec![("access_token", token), ("v", API_VERSION), ("lang", "ru")];
    args.extend(params.iter().map(|(k, v)| (*k, v.as_str())));
    let result = vk_post(&format!("https://api.vk.ru/method/{method}"), &args)?;
    error(result)
}

pub fn get_anonym_token(device_id: &str, version: &str) -> Result<String, String> {
    let form = [
        ("client_id", APP_ID),
        ("api_id", APP_ID),
        ("client_secret", CLIENT_SECRET),
        ("device_id", device_id),
        ("https", "1"),
        ("lang", "ru"),
        ("v", version),
    ];
    let val = vk_post("https://api.vk.ru/oauth/get_anonym_token", &form)?;
    if let Some(err) = val.get("error") {
        let msg = err["error_msg"]
            .as_str()
            .or_else(|| val["error_description"].as_str())
            .or_else(|| err.as_str())
            .unwrap_or("Не удалось получить анонимный токен");
        return Err(msg.to_string());
    }
    let payload = val.get("response").unwrap_or(&val);
    payload["token"]
        .as_str()
        .or_else(|| payload["anonymous_token"].as_str())
        .or_else(|| val["token"].as_str())
        .or_else(|| val["anonymous_token"].as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| "VK не выдал анонимный токен".to_string())
}

pub fn valid_token(s: &str) -> bool {
    (24..=2048).contains(&s.len())
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-.~+=".contains(&c))
}

pub fn verify_with_id(token: String, user_id: Option<i64>) -> Result<Account, String> {
    if !valid_token(&token) {
        return Err("Нужен токен доступа VK. Пароль и ссылки не подходят.".into());
    }
    let mut user_obj = None;
    if let Some(uid) = user_id.filter(|&x| x > 0) {
        if let Ok(v) = call(
            &token,
            "users.get",
            &[
                ("user_ids", uid.to_string()),
                ("fields", "photo_100,photo_200".into()),
            ],
        ) {
            if let Some(u) = v.as_array().and_then(|a| a.first()) {
                user_obj = Some(u.clone());
            }
        }
    }
    if user_obj.is_none() {
        let v = call(
            &token,
            "users.get",
            &[("fields", "photo_100,photo_200".into())],
        );
        if let Ok(val) = v {
            if let Some(u) = val.as_array().and_then(|a| a.first()) {
                user_obj = Some(u.clone());
            }
        } else if user_id.is_none() {
            return Err(v.unwrap_err());
        }
    }
    if let Some(u) = user_obj {
        let id = u["id"]
            .as_i64()
            .filter(|&x| x > 0)
            .or(user_id.filter(|&x| x > 0))
            .ok_or("VK не подтвердил профиль")?;
        let name = format!(
            "{} {}",
            u["first_name"].as_str().unwrap_or("VK"),
            u["last_name"].as_str().unwrap_or_default()
        )
        .trim()
        .to_string();
        let photo = u["photo_200"]
            .as_str()
            .or_else(|| u["photo_100"].as_str())
            .filter(|s| cdn(s))
            .unwrap_or_default()
            .to_string();
        return Ok(Account {
            id,
            name,
            token,
            photo,
        });
    }
    let info = call(&token, "account.getProfileInfo", &[])?;
    let id = info["id"]
        .as_i64()
        .filter(|&x| x > 0)
        .or(user_id.filter(|&x| x > 0))
        .ok_or("VK не подтвердил профиль")?;
    let name = format!(
        "{} {}",
        info["first_name"].as_str().unwrap_or("VK"),
        info["last_name"].as_str().unwrap_or_default()
    )
    .trim()
    .to_string();
    let photo = info["photo_200"]
        .as_str()
        .filter(|s| cdn(s))
        .unwrap_or_default()
        .to_string();
    Ok(Account {
        id,
        name,
        token,
        photo,
    })
}

fn parse_login_error(obj: &Value) -> Result<Option<LoginOutcome>, String> {
    if obj
        .get("access_token")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.is_empty())
    {
        return Ok(None);
    }
    match obj["error"].as_str().unwrap_or("") {
        "need_validation" => {
            let mask = obj["phone_mask"].as_str().unwrap_or_default().to_string();
            Ok(Some(LoginOutcome::Need2Fa { mask }))
        }
        "need_captcha" => Err("VK запросил капчу. Попробуйте вход по QR-коду.".into()),
        "invalid_client" => Err("Неверный логин или пароль".into()),
        _ => {
            let msg = obj["error_description"]
                .as_str()
                .or_else(|| obj["error_msg"].as_str())
                .or_else(|| obj["error"]["error_msg"].as_str())
                .unwrap_or("Неверный логин, пароль или код");
            Err(msg.to_string())
        }
    }
}

fn parse_methods(v: &Value) -> Vec<VerificationMethod> {
    let mut methods: Vec<VerificationMethod> = v["methods"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| {
            let name = m["name"].as_str().unwrap_or("").trim().to_ascii_lowercase();
            if name.is_empty() || name == "passkey" {
                return None;
            }
            let info = m["info"].as_str().unwrap_or("").trim().to_string();
            let priority = m["priority"].as_i64().unwrap_or(100);
            Some(VerificationMethod {
                name,
                info,
                priority,
            })
        })
        .collect();
    methods.sort_by_key(|m| m.priority);
    if methods.is_empty() {
        methods.push(VerificationMethod {
            name: "password".into(),
            info: String::new(),
            priority: 99,
        });
    }
    methods
}

pub fn start_phone_auth(login: &str, device_id: &str) -> Result<AuthSession, String> {
    let login = login.trim();
    if login.is_empty() {
        return Err("Введите телефон или email".into());
    }
    let anon = get_anonym_token(device_id, API_VERSION)?;
    let form = [
        ("login", login),
        ("force_password", "0"),
        (
            "supported_ways",
            "push,sms,callreset,reserve_code,codegen,email,password",
        ),
        ("flow_type", "auth_without_password"),
        ("api_id", APP_ID),
        ("passkey_supported", "0"),
        ("access_token", anon.as_str()),
        ("device_id", device_id),
        ("v", API_VERSION),
        ("lang", "ru"),
    ];
    let resp = error(vk_post(
        "https://api.vk.ru/method/auth.validateAccount",
        &form,
    )?)?;
    let sid = resp["sid"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("VK не вернул идентификатор сессии")?
        .to_string();
    let methods_url = format!(
        "https://api.vk.ru/method/ecosystem.getVerificationMethods?v={API_VERSION}&client_id={APP_ID}"
    );
    let methods = vk_post(
        &methods_url,
        &[
            ("sid", sid.as_str()),
            ("device_id", device_id),
            ("anonymous_token", anon.as_str()),
        ],
    )
    .and_then(error)
    .map(|v| parse_methods(&v))
    .unwrap_or_else(|_| {
        vec![VerificationMethod {
            name: "password".into(),
            info: String::new(),
            priority: 99,
        }]
    });
    Ok(AuthSession {
        login: login.to_string(),
        anon,
        sid,
        methods,
    })
}

pub fn send_otp(
    session: &AuthSession,
    method: &str,
    device_id: &str,
) -> Result<(String, String), String> {
    let rpc = match method {
        "sms" => "ecosystem.sendOtpSms",
        "push" => "ecosystem.sendOtpPush",
        "callreset" => "ecosystem.sendOtpCallReset",
        "email" => {
            let form = [
                ("sid", session.sid.as_str()),
                ("api_id", APP_ID),
                ("access_token", session.anon.as_str()),
                ("device_id", device_id),
                ("v", API_VERSION),
                ("lang", "ru"),
            ];
            if let Ok(Ok(v)) =
                vk_post("https://api.vk.ru/method/ecosystem.sendOtpEmail", &form).map(error)
            {
                let sid = v["sid"].as_str().unwrap_or(&session.sid).to_string();
                let info = v["info"].as_str().unwrap_or("").to_string();
                return Ok((sid, info));
            }
            return Ok((session.sid.clone(), String::new()));
        }
        _ => return Ok((session.sid.clone(), String::new())),
    };
    let form = [
        ("sid", session.sid.as_str()),
        ("api_id", APP_ID),
        ("access_token", session.anon.as_str()),
        ("device_id", device_id),
        ("v", API_VERSION),
        ("lang", "ru"),
    ];
    let v = error(vk_post(&format!("https://api.vk.ru/method/{rpc}"), &form)?)?;
    let sid = v["sid"].as_str().unwrap_or(&session.sid).to_string();
    let info = v["info"].as_str().unwrap_or("").to_string();
    Ok((sid, info))
}

fn complete_without_password(
    login: &str,
    sid: &str,
    anon: &str,
    device_id: &str,
) -> Result<Account, String> {
    let form = [
        ("grant_type", "without_password"),
        ("username", login),
        ("sid", sid),
        ("flow_type", "auth_without_password"),
        ("2fa_supported", "1"),
        ("vk_connect_auth", "1"),
        ("libverify_support", "0"),
        ("scope", "all"),
        ("device_id", device_id),
        ("device_os", "android"),
        ("client_id", APP_ID),
        ("api_id", APP_ID),
        ("client_secret", CLIENT_SECRET),
        ("https", "1"),
        ("lang", "ru"),
        ("v", API_VERSION),
        ("anonymous_token", anon),
    ];
    let obj = vk_post("https://api.vk.ru/oauth/token", &form)?;
    if parse_login_error(&obj)?.is_some() {
        return Err("VK требует дополнительное подтверждение".into());
    }
    let token = obj["access_token"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("VK не вернул токен доступа")?;
    let uid = obj["user_id"].as_i64();
    verify_with_id(token.to_string(), uid)
}

pub fn verify_otp(
    session: &AuthSession,
    method: &str,
    code: &str,
    device_id: &str,
) -> Result<OtpOutcome, String> {
    let code = code.trim();
    if code.is_empty() {
        return Err("Введите код подтверждения".into());
    }
    let form = [
        ("sid", session.sid.as_str()),
        ("api_id", APP_ID),
        ("verification_method", method),
        ("code", code),
        ("access_token", session.anon.as_str()),
        ("device_id", device_id),
        ("v", API_VERSION),
        ("lang", "ru"),
    ];
    let v = error(vk_post(
        "https://api.vk.ru/method/ecosystem.checkOtp",
        &form,
    )?)?;
    let new_sid = v["sid"].as_str().unwrap_or(&session.sid).to_string();
    let can_skip = v["can_skip_password"].as_bool().unwrap_or(false);
    if can_skip {
        let acc = complete_without_password(&session.login, &new_sid, &session.anon, device_id)?;
        Ok(OtpOutcome::Ready(acc))
    } else {
        Ok(OtpOutcome::NeedPassword { sid: new_sid })
    }
}

pub fn login_password(
    login: &str,
    password: &str,
    code: Option<&str>,
    sid: Option<&str>,
    anon_override: Option<&str>,
    device_id: &str,
) -> Result<LoginOutcome, String> {
    let login = login.trim();
    if login.is_empty() || password.is_empty() {
        return Err("Введите логин и пароль".into());
    }
    let owned_anon;
    let anon = match anon_override {
        Some(a) if !a.is_empty() => a,
        _ => {
            owned_anon = get_anonym_token(device_id, API_VERSION)?;
            owned_anon.as_str()
        }
    };
    let mut form = vec![
        ("grant_type", "password"),
        ("username", login),
        ("password", password),
        ("scope", "all"),
        ("device_id", device_id),
        ("device_os", "android"),
        ("client_id", APP_ID),
        ("api_id", APP_ID),
        ("client_secret", CLIENT_SECRET),
        ("https", "1"),
        ("lang", "ru"),
        ("v", API_VERSION),
        ("anonymous_token", anon),
        ("flow_type", "tg_flow"),
        ("2fa_supported", "1"),
        ("vk_connect_auth", "1"),
        ("libverify_support", "0"),
    ];
    if let Some(s) = sid.filter(|s| !s.is_empty()) {
        form.push(("sid", s));
    }
    if let Some(c) = code.map(str::trim).filter(|s| !s.is_empty()) {
        form.push(("code", c));
    }
    let obj = vk_post("https://api.vk.ru/oauth/token", &form)?;
    if let Some(outcome) = parse_login_error(&obj)? {
        return Ok(outcome);
    }
    let token = obj["access_token"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("VK не вернул токен доступа")?;
    let uid = obj["user_id"].as_i64();
    let account = verify_with_id(token.to_string(), uid)?;
    Ok(LoginOutcome::Ready(account))
}

fn cdn(s: &str) -> bool {
    let Ok(url) = url::Url::parse(s) else {
        return false;
    };
    url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.host_str().is_some_and(|host| {
            [
                "vkuseraudio.net",
                "vkuseraudio.ru",
                "vkuseraudio.com",
                "useraudio.net",
                "vk-cdn.net",
                "vk-cdn.ru",
                "userapi.com",
                "vkuser.net",
                "vkuserphoto.ru",
                "vkuserlive.net",
                "vk-cdn.com",
                "vkuservideo.net",
                "vkupload.ru",
                "vkuserphoto.net",
                "vkuserphoto.com",
                "mycdn.me",
                "okcdn.ru",
                "vk-portal.net",
                "vk.me",
            ]
            .iter()
            .any(|d| host == *d || host.ends_with(&format!(".{d}")))
                || [".vk.com", ".vk.ru"].iter().any(|suffix| {
                    host.strip_suffix(suffix).is_some_and(|s| {
                        s.starts_with("audio")
                            || s.starts_with("cs")
                            || s.starts_with("sun")
                            || s.starts_with("psv")
                            || s.starts_with("vkuseraudio")
                    })
                })
                || (matches!(host, "vk.com" | "vk.ru") && url.path().starts_with("/images/"))
        })
}

fn pick_stream(item: &Value) -> String {
    if let Some(streams) = item["audio_streams"].as_array() {
        for kind in ["mp3", "aac", "flac", "hls_range", "hls_ts", "dash"] {
            if let Some(url) = streams.iter().find_map(|s| {
                (s["type"].as_str() == Some(kind))
                    .then(|| s["url"].as_str())
                    .flatten()
                    .filter(|u| cdn(u))
            }) {
                return url.to_string();
            }
        }
        if let Some(url) = streams
            .iter()
            .filter_map(|s| s["url"].as_str())
            .find(|u| cdn(u))
        {
            return url.to_string();
        }
    }
    item["url"]
        .as_str()
        .filter(|s| cdn(s))
        .unwrap_or_default()
        .to_string()
}

fn parse(v: &Value, albums: bool, offset: usize) -> Result<Items, String> {
    let items = v["items"]
        .as_array()
        .or_else(|| v.as_array())
        .ok_or("Неподдерживаемый формат списка VK")?;
    let mut tracks = Vec::new();
    for item in items {
        let (Some(owner), Some(id)) = (item["owner_id"].as_i64(), item["id"].as_i64()) else {
            continue;
        };
        let title = item["title"].as_str().unwrap_or("Без названия").to_string();
        let artist = if albums {
            format!("Треков: {}", item["count"].as_u64().unwrap_or(0))
        } else {
            item["artist"].as_str().unwrap_or("VK").to_string()
        };
        let image = if albums {
            &item["photo"]
        } else {
            &item["album"]["thumb"]
        };
        let art = [
            "photo_270",
            "photo_135",
            "photo_300",
            "photo_600",
            "photo_68",
        ]
        .into_iter()
        .filter_map(|k| image[k].as_str())
        .find(|s| cdn(s))
        .unwrap_or_default();
        let stream = if albums {
            String::new()
        } else {
            pick_stream(item)
        };
        let album = albums.then(|| Section::Album {
            owner,
            id,
            key: item["access_key"].as_str().unwrap_or_default().into(),
            name: title.clone(),
        });
        tracks.push(Track {
            path: format!("vk:{owner}_{id}"),
            title,
            artist,
            seconds: item["duration"].as_u64().unwrap_or_default(),
            stream,
            art: art.into(),
            album,
        });
    }
    let more = !items.is_empty()
        && v["count"]
            .as_u64()
            .map_or(items.len() >= 100, |n| n as usize > offset + items.len());
    Ok(Items { tracks, more })
}

fn parse_friends(v: &Value, offset: usize) -> Result<Items, String> {
    let items = v["items"]
        .as_array()
        .ok_or("Неподдерживаемый формат списка друзей")?;
    let mut tracks = Vec::new();
    for item in items {
        let Some(id) = item["id"].as_i64().filter(|&x| x > 0) else {
            continue;
        };
        let name = format!(
            "{} {}",
            item["first_name"].as_str().unwrap_or("Друг"),
            item["last_name"].as_str().unwrap_or_default()
        )
        .trim()
        .to_string();
        let art = item["photo_100"]
            .as_str()
            .filter(|s| cdn(s))
            .unwrap_or_default();
        let online = item["online"].as_i64() == Some(1);
        tracks.push(Track {
            path: format!("vk:friend_{id}"),
            title: name.clone(),
            artist: if online {
                "В сети".into()
            } else {
                "Друг VK".into()
            },
            seconds: 0,
            stream: String::new(),
            art: art.into(),
            album: Some(Section::FriendAudio { id, name }),
        });
    }
    let more = !items.is_empty()
        && v["count"]
            .as_u64()
            .map_or(items.len() >= 100, |n| n as usize > offset + items.len());
    Ok(Items { tracks, more })
}

pub fn fetch(
    account: &Account,
    section: &Section,
    offset: usize,
    device_id: &str,
) -> Result<Items, String> {
    let mut args = vec![("count", "100".into()), ("offset", offset.to_string())];
    if !device_id.is_empty() {
        args.push(("device_id", device_id.to_string()));
    }
    if *section == Section::Friends {
        args.push(("fields", "photo_100,online".into()));
        args.push(("order", "hints".into()));
        return parse_friends(&call(&account.token, "friends.get", &args)?, offset);
    }
    let method = match section {
        Section::Mine => {
            args.push(("owner_id", account.id.to_string()));
            "audio.get"
        }
        Section::ForYou => {
            args.push(("user_id", account.id.to_string()));
            "audio.getRecommendations"
        }
        Section::Playlists => {
            args.push(("owner_id", account.id.to_string()));
            "audio.getPlaylists"
        }
        Section::FriendAudio { id, .. } => {
            args.push(("owner_id", id.to_string()));
            "audio.get"
        }
        Section::Album { owner, id, key, .. } => {
            args.push(("owner_id", owner.to_string()));
            args.push(("album_id", id.to_string()));
            if !key.is_empty() {
                args.push(("access_key", key.clone()));
            }
            "audio.get"
        }
        Section::Search(q) => {
            args.push(("q", q.clone()));
            "audio.search"
        }
        Section::Friends => unreachable!(),
    };
    parse(
        &call(&account.token, method, &args)?,
        *section == Section::Playlists,
        offset,
    )
}

pub fn add_audio(account: &Account, owner_id: i64, audio_id: i64) -> Result<(), String> {
    call(
        &account.token,
        "audio.add",
        &[
            ("owner_id", owner_id.to_string()),
            ("audio_id", audio_id.to_string()),
        ],
    )?;
    Ok(())
}

pub fn art(url: &str) -> Option<Vec<u8>> {
    if !cdn(url) {
        return None;
    }
    let bytes = agent()
        .get(url)
        .header("User-Agent", USER_AGENT)
        .call()
        .ok()?
        .body_mut()
        .with_config()
        .limit(4_000_000)
        .read_to_vec()
        .ok()?;
    crate::library::decode(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn media_only() {
        assert!(cdn("https://psv4.vkuseraudio.net/a"));
        for s in [
            "https://vk.com/audio",
            "https://vk.ru/",
            "https://vkuseraudio.ru.fake.invalid",
            "http://vkuseraudio.ru",
            "file:///c:/",
            "https://vkuseraudio.net@evil.example",
            "https://evilvk.com",
        ] {
            assert!(!cdn(s))
        }
    }

    #[test]
    fn stream_selection_and_cdn() {
        assert!(cdn("https://cs1-2v4.mycdn.me/audio/track.mp3"));
        let item = json!({
            "url": "",
            "audio_streams": [
                {"type": "hls_ts", "url": "https://psv4.vkuseraudio.net/index.m3u8"},
                {"type": "mp3", "url": "https://cs1-2v4.mycdn.me/audio/track.mp3"}
            ]
        });
        assert_eq!(
            pick_stream(&item),
            "https://cs1-2v4.mycdn.me/audio/track.mp3"
        );
        let fallback = json!({"url": "https://psv4.vkuseraudio.net/a.mp3"});
        assert_eq!(pick_stream(&fallback), "https://psv4.vkuseraudio.net/a.mp3");
    }

    #[test]
    fn response() {
        assert!(error(json!({"error":{"error_code":15}}))
            .unwrap_err()
            .contains("прав"));
        let ok = json!({"count":4,"items":[{"url":"https://psv4.vkuseraudio.net/a","owner_id":-2,"id":1},{"url":"","id":1,"owner_id":1}]});
        let parsed = parse(&ok, false, 0).unwrap();
        assert!(parsed.more);
        assert_eq!(parsed.tracks[0].path, "vk:-2_1");
        assert!(!parsed.tracks[0].stream.is_empty());
        assert!(parsed.tracks[1].stream.is_empty());
        assert!(parse(&ok, true, 2).unwrap().tracks[0].album.is_some());
    }

    #[test]
    fn friends_parse() {
        let data = json!({
            "count": 1,
            "items": [{
                "id": 42,
                "first_name": "Иван",
                "last_name": "Петров",
                "online": 1,
                "photo_100": "https://sun9-1.userapi.com/avatar.jpg"
            }]
        });
        let parsed = parse_friends(&data, 0).unwrap();
        assert_eq!(parsed.tracks.len(), 1);
        assert_eq!(parsed.tracks[0].title, "Иван Петров");
        assert_eq!(parsed.tracks[0].artist, "В сети");
        assert!(matches!(
            parsed.tracks[0].album,
            Some(Section::FriendAudio { id: 42, .. })
        ));
    }

    #[test]
    fn token_shape() {
        assert!(!valid_token("https://vk.com/login?token=12345678"));
        assert!(!valid_token("hi"));
        assert!(valid_token("vk1.a.abcdefghijklmnopqrstuvwxyz"));
    }

    #[test]
    fn methods_filter_and_sort() {
        let data = json!({
            "methods": [
                {"name": "sms", "info": "+7 *** 37", "priority": 20},
                {"name": "passkey", "info": "", "priority": 1},
                {"name": "push", "info": "", "priority": 10},
                {"name": "", "info": "", "priority": 5}
            ]
        });
        let methods = parse_methods(&data);
        assert_eq!(methods.len(), 2);
        assert_eq!(methods[0].name, "push");
        assert_eq!(methods[1].name, "sms");
        assert_eq!(methods[1].info, "+7 *** 37");
        let empty = parse_methods(&json!({"methods": []}));
        assert_eq!(empty.len(), 1);
        assert_eq!(empty[0].name, "password");
    }

    #[test]
    fn login_errors_parse() {
        let v2fa = json!({"error": "need_validation", "phone_mask": "+7 *** *** 12 34"});
        assert!(matches!(
            parse_login_error(&v2fa),
            Ok(Some(LoginOutcome::Need2Fa { mask })) if mask == "+7 *** *** 12 34"
        ));
        let invalid = json!({"error": "invalid_client", "error_description": "Username or password is incorrect"});
        assert!(matches!(
            parse_login_error(&invalid),
            Err(msg) if msg.contains("логин")
        ));
        let captcha = json!({"error": "need_captcha"});
        assert!(matches!(
            parse_login_error(&captcha),
            Err(msg) if msg.contains("капчу")
        ));
        let ok = json!({"access_token": "abc", "user_id": 1});
        assert!(matches!(parse_login_error(&ok), Ok(None)));
    }
}

use crate::library::Track;
use serde_json::Value;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::OnceLock,
};
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

pub const APP_ID: &str = "2274003";
pub const CLIENT_SECRET: &str = "hHbZxrka2uZ6jB1inYsH";
pub const API_VERSION: &str = "5.291";
pub const USER_AGENT: &str =
    "VKAndroidApp/8.154-99999 (Android 12; SDK 32; arm64-v8a; Pixel 6; ru; 2960x1440)";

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
    Similar {
        target: String,
        title: String,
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
            Self::Similar { title, .. } => title,
            Self::Search(_) => "Поиск",
        }
    }

    pub fn is_deterministic(&self) -> bool {
        matches!(
            self,
            Self::Mine
                | Self::Playlists
                | Self::Friends
                | Self::FriendAudio { .. }
                | Self::Album { .. }
        )
    }
}

pub struct Account {
    pub id: i64,
    pub name: String,
    pub token: String,
    pub photo: String,
    pub refresh_token: Option<String>,
    pub exchange_token: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CaptchaChallenge {
    pub sid: String,
    pub img_url: String,
    pub img: Option<(u32, u32, Vec<u8>)>,
    pub redirect_uri: String,
    pub remixstlid: String,
    pub anon: String,
}

impl CaptchaChallenge {
    pub fn is_not_robot(&self) -> bool {
        !self.redirect_uri.is_empty() && self.img.is_none()
    }
}

pub fn extract_success_token(input: &str) -> String {
    let s = input.trim();
    if let Ok(u) = url::Url::parse(s) {
        for (k, v) in u.query_pairs() {
            if k == "success_token" && !v.is_empty() {
                return v.to_string();
            }
        }
        if let Some(frag) = u.fragment() {
            for part in frag.split('&') {
                if let Some(v) = part.strip_prefix("success_token=") {
                    if !v.is_empty() {
                        return v.to_string();
                    }
                }
            }
        }
    }
    if let Some(pos) = s.find("success_token=") {
        let rest = &s[pos + "success_token=".len()..];
        let end = rest.find(['&', '#', ' ', '\r', '\n']).unwrap_or(rest.len());
        if end > 0 {
            return rest[..end].to_string();
        }
    }
    s.to_string()
}

pub fn allowed_captcha_redirect(s: &str) -> bool {
    let Ok(url) = url::Url::parse(s) else {
        return false;
    };
    url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url
            .host_str()
            .is_some_and(|h| matches!(h, "id.vk.ru" | "id.vk.com" | "vk.ru" | "vk.com"))
}

pub enum LoginOutcome {
    Ready(Account),
    Need2Fa { mask: String },
    NeedCaptcha(CaptchaChallenge),
}

pub enum PhoneAuthOutcome {
    Ready(AuthSession),
    NeedCaptcha(CaptchaChallenge),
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
    pub total: Option<usize>,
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
    vk_post_with_cookie(url, form, None)
}

pub(crate) fn vk_post_with_cookie(
    url: &str,
    form: &[(&str, &str)],
    cookie: Option<&str>,
) -> Result<Value, String> {
    let mut req = agent()
        .post(url)
        .header("User-Agent", USER_AGENT)
        .header("X-VK-Android-Client", "new")
        .header("Referer", "https://id.vk.ru/")
        .header("Origin", "https://id.vk.ru")
        .header("Sec-Fetch-Mode", "cors")
        .header("Sec-Fetch-Dest", "empty")
        .header("Sec-Fetch-Site", "same-site")
        .header("Sec-Ch-Ua-Platform", "\"Android\"")
        .header("Sec-Ch-Ua-Mobile", "?1")
        .header(
            "Sec-Ch-Ua",
            "\"Google Chrome\";v=\"117\", \"Not;A=Brand\";v=\"8\", \"Chromium\";v=\"117\"",
        )
        .header("X-Quic", "1");
    if let Some(c) = cookie.filter(|s| !s.is_empty()) {
        req = req.header("Cookie", c);
    }
    req.send_form(form.iter().copied())
        .map_err(|_| "Нет ответа от API VK. Проверьте соединение".to_string())?
        .body_mut()
        .read_json()
        .map_err(|_| "Не удалось прочитать ответ VK".to_string())
}

pub(crate) fn error(value: Value) -> Result<Value, String> {
    if let Some(e) = value.get("error") {
        let n = e["error_code"].as_i64().unwrap_or(-1);
        let sub = e["error_subcode"].as_i64();
        let text = e["error_text"].as_str().filter(|s| !s.is_empty());
        let msg = match n {
            5 => "Недействительный токен. Войдите заново",
            1117 => "Срок действия токена истёк",
            6 => "Слишком много запросов. Повторите позже",
            14 => "VK запросил капчу",
            17 => "VK требует подтверждение аккаунта",
            7 | 15 | 201 | 270 => "У приложения нет прав на этот раздел",
            100 => "VK отклонил параметры запроса",
            _ => text
                .or_else(|| e["error_msg"].as_str())
                .unwrap_or("Метод недоступен"),
        };
        let suffix = match sub {
            Some(s) => format!("VK {n}/{s}"),
            None => format!("VK {n}"),
        };
        return Err(format!("{msg} · {suffix}"));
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

pub fn is_expired_token_err(msg: &str) -> bool {
    msg.ends_with("VK 5")
        || msg.contains("VK 5/")
        || msg.ends_with("VK 1117")
        || msg.contains("VK 1117/")
}

pub fn fetch_exchange_token(token: &str) -> Option<String> {
    let v = call(
        token,
        "execute.getUserInfo",
        &[
            ("func_v", "30".into()),
            ("androidVersion", "32".into()),
            ("androidManufacturer", "VKA".into()),
            ("androidModel", "VKA".into()),
            ("needExchangeToken", "1".into()),
        ],
    )
    .ok()?;
    v["exchange_token"]
        .as_str()
        .or_else(|| v["profile"]["exchange_token"].as_str())
        .filter(|s| valid_token(s))
        .map(str::to_owned)
}

fn parse_refreshed_token(v: &Value) -> Option<String> {
    let first = v["success"].as_array()?.first()?;
    first["access_token"]["token"]
        .as_str()
        .or_else(|| first["access_token"].as_str())
        .filter(|s| valid_token(s))
        .map(str::to_owned)
}

pub fn refresh_with_exchange(exchange_token: &str) -> Result<String, String> {
    let v = error(vk_post(
        "https://api.vk.ru/method/auth.refreshTokens",
        &[
            ("exchange_tokens", exchange_token),
            ("scope", "all"),
            ("initiator", "expired_token"),
            ("active_index", "0"),
            ("api_id", APP_ID),
            ("client_id", APP_ID),
            ("client_secret", CLIENT_SECRET),
            ("v", API_VERSION),
            ("lang", "ru"),
        ],
    )?)?;
    parse_refreshed_token(&v).ok_or_else(|| "VK не вернул новый токен доступа".into())
}

pub fn refresh_with_oauth(
    refresh_token: &str,
    device_id: &str,
) -> Result<(String, Option<String>), String> {
    let obj = vk_post(
        "https://api.vk.ru/oauth/token",
        &[
            ("device_id", device_id),
            ("device_os", "android"),
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token),
            ("client_id", APP_ID),
            ("client_secret", CLIENT_SECRET),
            ("v", API_VERSION),
            ("lang", "ru"),
        ],
    )?;
    if let Some(err) = obj.get("error") {
        let msg = obj["error_description"]
            .as_str()
            .or_else(|| err["error_msg"].as_str())
            .or_else(|| err.as_str())
            .unwrap_or("Не удалось обновить токен VK");
        return Err(msg.to_string());
    }
    let token = obj["access_token"]
        .as_str()
        .filter(|s| valid_token(s))
        .map(str::to_owned)
        .ok_or_else(|| "VK не вернул новый токен доступа".to_string())?;
    let next_refresh = obj["refresh_token"]
        .as_str()
        .filter(|s| valid_token(s))
        .map(str::to_owned);
    Ok((token, next_refresh))
}

pub fn refresh_session(
    refresh_token: Option<&str>,
    exchange_token: Option<&str>,
    device_id: &str,
) -> Result<(String, Option<String>), String> {
    if let Some(et) = exchange_token.filter(|s| valid_token(s)) {
        if let Ok(new_token) = refresh_with_exchange(et) {
            return Ok((new_token, refresh_token.map(str::to_owned)));
        }
    }
    if let Some(rt) = refresh_token.filter(|s| valid_token(s)) {
        let (new_token, next_rt) = refresh_with_oauth(rt, device_id)?;
        return Ok((new_token, next_rt.or_else(|| Some(rt.to_owned()))));
    }
    Err("Недействительный токен. Войдите заново · VK 5".into())
}

pub fn verify_or_refresh(
    token: String,
    user_id: Option<i64>,
    refresh_token: Option<String>,
    exchange_token: Option<String>,
    device_id: &str,
) -> Result<Account, String> {
    match verify_with_id(token, user_id) {
        Ok(mut acc) => {
            acc.refresh_token = refresh_token;
            acc.exchange_token = exchange_token.or_else(|| fetch_exchange_token(&acc.token));
            Ok(acc)
        }
        Err(e) if is_expired_token_err(&e) => {
            let (new_token, next_rt) = refresh_session(
                refresh_token.as_deref(),
                exchange_token.as_deref(),
                device_id,
            )?;
            let mut acc = verify_with_id(new_token, user_id)?;
            acc.refresh_token = next_rt;
            acc.exchange_token = exchange_token.or_else(|| fetch_exchange_token(&acc.token));
            Ok(acc)
        }
        Err(e) => Err(e),
    }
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
            refresh_token: None,
            exchange_token: None,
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
        refresh_token: None,
        exchange_token: None,
    })
}

fn captcha_url_allowed(s: &str) -> bool {
    let Ok(url) = url::Url::parse(s) else {
        return false;
    };
    url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && (cdn(s)
            || url.host_str().is_some_and(|h| {
                matches!(h, "vk.ru" | "vk.com" | "api.vk.ru" | "api.vk.com")
                    && url.path().starts_with("/captcha.php")
            }))
}

pub fn fetch_captcha(url: &str) -> Option<(u32, u32, Vec<u8>)> {
    if !captcha_url_allowed(url) {
        return None;
    }
    let bytes = agent()
        .get(url)
        .header("User-Agent", USER_AGENT)
        .call()
        .ok()?
        .body_mut()
        .with_config()
        .limit(2_000_000)
        .read_to_vec()
        .ok()?;
    crate::library::decode_rect(&bytes)
}

fn extract_captcha(e: &Value, anon: &str) -> Option<CaptchaChallenge> {
    let sid = e["captcha_sid"]
        .as_str()
        .map(str::to_owned)
        .or_else(|| e["captcha_sid"].as_u64().map(|n| n.to_string()))
        .filter(|s| !s.is_empty())?;
    let redirect_uri = e["redirect_uri"]
        .as_str()
        .filter(|s| allowed_captcha_redirect(s))
        .unwrap_or_default()
        .to_string();
    let remixstlid = e["remixstlid"]
        .as_str()
        .map(str::to_owned)
        .or_else(|| e["remixstlid"].as_i64().map(|n| n.to_string()))
        .or_else(|| e["remixstlid"].as_u64().map(|n| n.to_string()))
        .unwrap_or_default();
    let img_url = e["captcha_img"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or_default()
        .to_string();
    let img = if !img_url.is_empty() && redirect_uri.is_empty() {
        fetch_captcha(&img_url)
    } else {
        None
    };
    Some(CaptchaChallenge {
        sid,
        img_url,
        img,
        redirect_uri,
        remixstlid,
        anon: anon.to_string(),
    })
}

fn parse_login_error(obj: &Value, anon: &str) -> Result<Option<LoginOutcome>, String> {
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
        "need_captcha" => {
            if let Some(ch) = extract_captcha(obj, anon) {
                Ok(Some(LoginOutcome::NeedCaptcha(ch)))
            } else {
                Err("VK запросил капчу. Попробуйте вход по QR-коду.".into())
            }
        }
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

pub fn start_phone_auth(
    login: &str,
    device_id: &str,
    captcha: Option<(&str, &str, &str, bool)>,
    anon_override: Option<&str>,
) -> Result<PhoneAuthOutcome, String> {
    let login = login.trim();
    if login.is_empty() {
        return Err("Введите телефон или email".into());
    }
    let anon = match anon_override.filter(|s| !s.is_empty()) {
        Some(a) => a.to_string(),
        None => get_anonym_token(device_id, API_VERSION)?,
    };
    let mut form = vec![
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
    let cookie_val;
    let mut cookie_opt = None;
    if let Some((sid, key, remixstlid, is_success_token)) = captcha {
        form.push(("captcha_sid", sid));
        if is_success_token {
            form.push(("success_token", key));
        } else {
            form.push(("captcha_key", key));
            form.push(("confirm", "1"));
        }
        if !remixstlid.is_empty() {
            cookie_val = format!("remixstlid={remixstlid}");
            cookie_opt = Some(cookie_val.as_str());
        }
    }
    let raw = vk_post_with_cookie(
        "https://api.vk.ru/method/auth.validateAccount",
        &form,
        cookie_opt,
    )?;
    if let Some(e) = raw.get("error") {
        if e["error_code"].as_i64() == Some(14) {
            if let Some(ch) = extract_captcha(e, &anon) {
                return Ok(PhoneAuthOutcome::NeedCaptcha(ch));
            }
        }
    }
    let resp = error(raw)?;
    let sid = resp["sid"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("VK не вернул идентификатор сессии")?
        .to_string();
    let methods = vk_post(
        "https://api.vk.ru/method/ecosystem.getVerificationMethods",
        &[
            ("sid", sid.as_str()),
            ("api_id", APP_ID),
            ("access_token", anon.as_str()),
            ("device_id", device_id),
            ("v", API_VERSION),
            ("lang", "ru"),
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
    Ok(PhoneAuthOutcome::Ready(AuthSession {
        login: login.to_string(),
        anon,
        sid,
        methods,
    }))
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
    if parse_login_error(&obj, anon)?.is_some() {
        return Err("VK требует дополнительное подтверждение".into());
    }
    let token = obj["access_token"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("VK не вернул токен доступа")?;
    let uid = obj["user_id"].as_i64();
    let mut acc = verify_with_id(token.to_string(), uid)?;
    acc.refresh_token = obj["refresh_token"]
        .as_str()
        .filter(|s| valid_token(s))
        .map(str::to_owned);
    acc.exchange_token = fetch_exchange_token(&acc.token);
    Ok(acc)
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
    captcha: Option<(&str, &str, &str, bool)>,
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
        ("supported_ways", "push,email"),
        ("device_id", device_id),
        ("device_os", "android"),
        ("api_id", APP_ID),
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
    let cookie_val;
    let mut cookie_opt = None;
    if let Some((csid, ckey, remixstlid, is_success_token)) = captcha {
        form.push(("captcha_sid", csid));
        if is_success_token {
            form.push(("success_token", ckey));
        } else {
            form.push(("captcha_key", ckey));
        }
        if !remixstlid.is_empty() {
            cookie_val = format!("remixstlid={remixstlid}");
            cookie_opt = Some(cookie_val.as_str());
        }
    }
    let obj = vk_post_with_cookie("https://api.vk.ru/oauth/token", &form, cookie_opt)?;
    if let Some(outcome) = parse_login_error(&obj, anon)? {
        return Ok(outcome);
    }
    let token = obj["access_token"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("VK не вернул токен доступа")?;
    let uid = obj["user_id"].as_i64();
    let mut account = verify_with_id(token.to_string(), uid)?;
    account.refresh_token = obj["refresh_token"]
        .as_str()
        .filter(|s| valid_token(s))
        .map(str::to_owned);
    account.exchange_token = fetch_exchange_token(&account.token);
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
        let subtitle = if albums {
            String::new()
        } else {
            item["subtitle"]
                .as_str()
                .unwrap_or_default()
                .trim()
                .to_string()
        };
        let artist = if albums {
            format!("Треков: {}", item["count"].as_u64().unwrap_or(0))
        } else {
            item["artist"].as_str().unwrap_or("VK").to_string()
        };
        let image = if albums {
            &item["photo"]
        } else if item["album"]["thumb"].is_object() {
            &item["album"]["thumb"]
        } else {
            &item["thumb"]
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
            subtitle,
            artist,
            seconds: item["duration"].as_u64().unwrap_or_default(),
            gain_db: None,
            has_lyrics: !albums && item["has_lyrics"].as_bool().unwrap_or(false),
            stream,
            art: art.into(),
            album,
        });
    }
    let total = v["count"].as_u64().map(|n| n as usize);
    let more = !items.is_empty() && total.map_or(items.len() >= 100, |n| n > offset + items.len());
    Ok(Items {
        tracks,
        more,
        total,
    })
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
            subtitle: String::new(),
            artist: if online {
                "В сети".into()
            } else {
                "Друг VK".into()
            },
            seconds: 0,
            gain_db: None,
            has_lyrics: false,
            stream: String::new(),
            art: art.into(),
            album: Some(Section::FriendAudio { id, name }),
        });
    }
    let total = v["count"].as_u64().map(|n| n as usize);
    let more = !items.is_empty() && total.map_or(items.len() >= 100, |n| n > offset + items.len());
    Ok(Items {
        tracks,
        more,
        total,
    })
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
        Section::Similar { target, .. } => {
            args.push(("target_audio", target.clone()));
            "audio.getRecommendations"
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

pub fn parse_vk_ids(path: &str) -> Option<(i64, i64)> {
    let ids = path.strip_prefix("vk:")?;
    let (o, id) = ids.split_once('_')?;
    Some((o.parse::<i64>().ok()?, id.parse::<i64>().ok()?))
}

pub fn add_audio(account: &Account, owner_id: i64, audio_id: i64) -> Result<i64, String> {
    let v = call(
        &account.token,
        "audio.add",
        &[
            ("owner_id", owner_id.to_string()),
            ("audio_id", audio_id.to_string()),
        ],
    )?;
    Ok(v.as_i64()
        .or_else(|| v["items"][0]["new_audio_id"].as_i64())
        .or_else(|| v["audio_id"].as_i64())
        .unwrap_or(0))
}

pub fn delete_audio(account: &Account, owner_id: i64, audio_id: i64) -> Result<(), String> {
    call(
        &account.token,
        "audio.delete",
        &[
            ("owner_id", owner_id.to_string()),
            ("audio_id", audio_id.to_string()),
        ],
    )?;
    Ok(())
}

pub fn set_broadcast(account: &Account, audio: Option<&str>) -> Result<(), String> {
    let mut args = vec![];
    if let Some(a) = audio {
        args.push(("audio", a.to_string()));
    }
    call(&account.token, "audio.setBroadcast", &args)?;
    Ok(())
}

pub fn get_lyrics(
    account: &Account,
    owner_id: i64,
    audio_id: i64,
) -> Result<(Vec<crate::lyrics::LyricLine>, bool), String> {
    let v = call(
        &account.token,
        "audio.getLyrics",
        &[("audio_id", format!("{owner_id}_{audio_id}"))],
    )?;
    if let Some(ts) = v["lyrics"]["timestamps"].as_array() {
        let mut lines = Vec::new();
        for item in ts {
            let line = item["line"].as_str().unwrap_or_default().trim().to_string();
            let begin = item["begin"].as_f64().map(|ms| ms / 1000.0);
            lines.push(crate::lyrics::LyricLine {
                time_secs: begin,
                text: line,
            });
        }
        if !lines.is_empty() {
            return Ok((lines, true));
        }
    }
    if let Some(arr) = v["lyrics"]["text"].as_array() {
        let lines: Vec<_> = arr
            .iter()
            .filter_map(|x| x.as_str())
            .map(|s| crate::lyrics::LyricLine {
                time_secs: None,
                text: s.trim_end().to_string(),
            })
            .collect();
        if !lines.is_empty() {
            return Ok((lines, false));
        }
    }
    if let Some(text) = v["text"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
        return Ok((crate::lyrics::parse_plain(text), false));
    }
    Err("Текст пуст".into())
}

pub fn create_playlist(account: &Account, title: &str) -> Result<i64, String> {
    let trimmed = title.trim();
    if trimmed.is_empty() {
        return Err("Введите название плейлиста".into());
    }
    let v = call(
        &account.token,
        "audio.createPlaylist",
        &[
            ("owner_id", account.id.to_string()),
            ("title", trimmed.to_string()),
        ],
    )?;
    v["id"]
        .as_i64()
        .ok_or_else(|| "VK не вернул ID плейлиста".into())
}

pub fn edit_playlist(
    account: &Account,
    owner_id: i64,
    playlist_id: i64,
    title: &str,
) -> Result<(), String> {
    let trimmed = title.trim();
    if trimmed.is_empty() {
        return Err("Введите название плейлиста".into());
    }
    call(
        &account.token,
        "audio.editPlaylist",
        &[
            ("owner_id", owner_id.to_string()),
            ("playlist_id", playlist_id.to_string()),
            ("title", trimmed.to_string()),
        ],
    )?;
    Ok(())
}

pub fn delete_playlist(account: &Account, owner_id: i64, playlist_id: i64) -> Result<(), String> {
    call(
        &account.token,
        "audio.deletePlaylist",
        &[
            ("owner_id", owner_id.to_string()),
            ("playlist_id", playlist_id.to_string()),
        ],
    )?;
    Ok(())
}

pub fn add_to_playlist(
    account: &Account,
    owner_id: i64,
    playlist_id: i64,
    audio_id_str: &str,
) -> Result<(), String> {
    call(
        &account.token,
        "audio.addToPlaylist",
        &[
            ("owner_id", owner_id.to_string()),
            ("playlist_id", playlist_id.to_string()),
            ("audio_ids", audio_id_str.to_string()),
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

fn download_agent() -> &'static ureq::Agent {
    static DL_AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    DL_AGENT.get_or_init(|| {
        ureq::config::Config::builder()
            .tls_config(
                TlsConfig::builder()
                    .provider(TlsProvider::NativeTls)
                    .root_certs(RootCerts::PlatformVerifier)
                    .build(),
            )
            .max_redirects(5)
            .http_status_as_error(true)
            .timeout_global(Some(std::time::Duration::from_secs(120)))
            .build()
            .new_agent()
    })
}

fn fetch_bytes(url: &str, limit: u64) -> Result<Vec<u8>, String> {
    if !cdn(url) {
        return Err("Недопустимый источник аудио".into());
    }
    download_agent()
        .get(url)
        .header("User-Agent", USER_AGENT)
        .call()
        .map_err(|e| format!("Ошибка загрузки: {e}"))?
        .body_mut()
        .with_config()
        .limit(limit)
        .read_to_vec()
        .map_err(|e| format!("Ошибка чтения потока: {e}"))
}

fn resolve_m3u_url(base: &str, line: &str) -> Option<String> {
    let base_url = url::Url::parse(base).ok()?;
    let resolved = base_url.join(line.trim()).ok()?;
    let s = resolved.to_string();
    cdn(&s).then_some(s)
}

fn parse_attr(line: &str, key: &str) -> Option<String> {
    let needle = format!("{key}=");
    let start = line.find(&needle)? + needle.len();
    let rest = &line[start..];
    if let Some(quoted) = rest.strip_prefix('"') {
        let end = quoted.find('"')?;
        Some(quoted[..end].to_string())
    } else {
        let end = rest.find(',').unwrap_or(rest.len());
        Some(rest[..end].trim().to_string())
    }
}

fn parse_hex_iv(hex: &str) -> Option<[u8; 16]> {
    let s = hex
        .trim()
        .strip_prefix("0x")
        .or_else(|| hex.trim().strip_prefix("0X"))
        .unwrap_or(hex.trim());
    if s.len() != 32 {
        return None;
    }
    let mut out = [0u8; 16];
    for (i, slot) in out.iter_mut().enumerate() {
        *slot = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

fn direct_ext(url_str: &str) -> &'static str {
    let path = url::Url::parse(url_str)
        .map(|u| u.path().to_ascii_lowercase())
        .unwrap_or_default();
    if path.ends_with(".aac") {
        "aac"
    } else if path.ends_with(".m4a") {
        "m4a"
    } else if path.ends_with(".flac") {
        "flac"
    } else if path.ends_with(".ogg") {
        "ogg"
    } else if path.ends_with(".opus") {
        "opus"
    } else {
        "mp3"
    }
}

pub fn download_track(track: &Track, dest_dir: &Path) -> Result<PathBuf, String> {
    if !cdn(&track.stream) {
        return Err("Нет допустимой ссылки на аудио".into());
    }
    fs::create_dir_all(dest_dir).map_err(|e| format!("Не удалось создать папку: {e}"))?;
    let owner_tag = track
        .path
        .strip_prefix("vk:")
        .unwrap_or(&track.path)
        .replace(':', "_");
    let artist_clean = crate::library::sanitize_filename(&track.artist);
    let title_clean = crate::library::sanitize_filename(&track.title);
    let stem = format!("{artist_clean} - {title_clean} ({owner_tag})");

    let lower = track.stream.to_ascii_lowercase();
    if lower.contains(".mpd") {
        return Err("Сохранение DASH-потоков не поддерживается".into());
    }
    if lower.contains(".m3u8") {
        let dest = dest_dir.join(format!("{stem}.ts"));
        let tmp = dest_dir.join(format!("{stem}.ts.tmp"));
        let res = download_hls(&track.stream, &tmp);
        if let Err(e) = res {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        fs::rename(&tmp, &dest).map_err(|e| format!("Не удалось сохранить файл: {e}"))?;
        return Ok(dest);
    }

    let ext = direct_ext(&track.stream);
    let dest = dest_dir.join(format!("{stem}.{ext}"));
    let tmp = dest_dir.join(format!("{stem}.{ext}.tmp"));
    let bytes = fetch_bytes(&track.stream, 128 * 1024 * 1024)?;
    fs::write(&tmp, bytes).map_err(|e| format!("Не удалось записать файл: {e}"))?;
    fs::rename(&tmp, &dest).map_err(|e| format!("Не удалось сохранить файл: {e}"))?;
    Ok(dest)
}

fn download_hls(playlist_url: &str, out_tmp: &Path) -> Result<(), String> {
    let mut current_url = playlist_url.to_string();
    let mut text = String::from_utf8(fetch_bytes(&current_url, 4 * 1024 * 1024)?)
        .map_err(|_| "Некорректный плейлист HLS".to_string())?;

    // If master playlist, pick first variant stream URL
    if text.contains("#EXT-X-STREAM-INF") {
        let mut take_next = false;
        let mut variant = None;
        for line in text.lines().map(str::trim) {
            if line.starts_with("#EXT-X-STREAM-INF") {
                take_next = true;
            } else if take_next && !line.is_empty() && !line.starts_with('#') {
                variant = resolve_m3u_url(&current_url, line);
                break;
            }
        }
        let v_url = variant.ok_or("Не найден поток в плейлисте HLS")?;
        current_url = v_url;
        text = String::from_utf8(fetch_bytes(&current_url, 4 * 1024 * 1024)?)
            .map_err(|_| "Некорректный вариант HLS".to_string())?;
    }

    let mut file = fs::File::create(out_tmp).map_err(|e| format!("Ошибка создания файла: {e}"))?;
    let mut aes_key: Option<[u8; 16]> = None;
    let mut aes_iv: Option<[u8; 16]> = None;
    let mut key_cache: Vec<(String, [u8; 16])> = Vec::new();
    let mut seq: u128 = 0;
    let mut wrote_any = false;

    for line in text.lines().map(str::trim) {
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix("#EXT-X-MEDIA-SEQUENCE:") {
            seq = rest.trim().parse::<u128>().unwrap_or(0);
            continue;
        }
        if line.starts_with("#EXT-X-KEY:") {
            let method = parse_attr(line, "METHOD").unwrap_or_else(|| "NONE".into());
            match method.as_str() {
                "NONE" => {
                    aes_key = None;
                    aes_iv = None;
                }
                "AES-128" => {
                    let uri = parse_attr(line, "URI").ok_or("Нет URI ключа HLS")?;
                    let key_url =
                        resolve_m3u_url(&current_url, &uri).ok_or("Недопустимый URL ключа HLS")?;
                    let k = if let Some((_, cached)) = key_cache.iter().find(|(u, _)| u == &key_url)
                    {
                        *cached
                    } else {
                        let kb = fetch_bytes(&key_url, 1024)?;
                        if kb.len() != 16 {
                            return Err("Неверная длина ключа HLS".into());
                        }
                        let mut arr = [0u8; 16];
                        arr.copy_from_slice(&kb);
                        key_cache.push((key_url, arr));
                        arr
                    };
                    aes_key = Some(k);
                    aes_iv = parse_attr(line, "IV").and_then(|s| parse_hex_iv(&s));
                }
                other => return Err(format!("Шифрование HLS {other} не поддерживается")),
            }
            continue;
        }
        if line.starts_with('#') {
            continue;
        }
        let seg_url = resolve_m3u_url(&current_url, line).ok_or("Недопустимый URL сегмента HLS")?;
        let mut data = fetch_bytes(&seg_url, 32 * 1024 * 1024)?;
        if let Some(key) = aes_key {
            let iv = aes_iv.unwrap_or_else(|| seq.to_be_bytes());
            data = aes128_cbc_decrypt(&key, &iv, &data)?;
        }
        file.write_all(&data)
            .map_err(|e| format!("Ошибка записи сегмента: {e}"))?;
        wrote_any = true;
        seq += 1;
    }

    if !wrote_any {
        return Err("Плейлист HLS пуст".into());
    }
    Ok(())
}

// Pure-Rust AES-128-CBC decryption for HLS AES-128 segments (FIPS 197)
const SBOX: [u8; 256] = [
    0x63, 0x7c, 0x77, 0x7b, 0xf2, 0x6b, 0x6f, 0xc5, 0x30, 0x01, 0x67, 0x2b, 0xfe, 0xd7, 0xab, 0x76,
    0xca, 0x82, 0xc9, 0x7d, 0xfa, 0x59, 0x47, 0xf0, 0xad, 0xd4, 0xa2, 0xaf, 0x9c, 0xa4, 0x72, 0xc0,
    0xb7, 0xfd, 0x93, 0x26, 0x36, 0x3f, 0xf7, 0xcc, 0x34, 0xa5, 0xe5, 0xf1, 0x71, 0xd8, 0x31, 0x15,
    0x04, 0xc7, 0x23, 0xc3, 0x18, 0x96, 0x05, 0x9a, 0x07, 0x12, 0x80, 0xe2, 0xeb, 0x27, 0xb2, 0x75,
    0x09, 0x83, 0x2c, 0x1a, 0x1b, 0x6e, 0x5a, 0xa0, 0x52, 0x3b, 0xd6, 0xb3, 0x29, 0xe3, 0x2f, 0x84,
    0x53, 0xd1, 0x00, 0xed, 0x20, 0xfc, 0xb1, 0x5b, 0x6a, 0xcb, 0xbe, 0x39, 0x4a, 0x4c, 0x58, 0xcf,
    0xd0, 0xef, 0xaa, 0xfb, 0x43, 0x4d, 0x33, 0x85, 0x45, 0xf9, 0x02, 0x7f, 0x50, 0x3c, 0x9f, 0xa8,
    0x51, 0xa3, 0x40, 0x8f, 0x92, 0x9d, 0x38, 0xf5, 0xbc, 0xb6, 0xda, 0x21, 0x10, 0xff, 0xf3, 0xd2,
    0xcd, 0x0c, 0x13, 0xec, 0x5f, 0x97, 0x44, 0x17, 0xc4, 0xa7, 0x7e, 0x3d, 0x64, 0x5d, 0x19, 0x73,
    0x60, 0x81, 0x4f, 0xdc, 0x22, 0x2a, 0x90, 0x88, 0x46, 0xee, 0xb8, 0x14, 0xde, 0x5e, 0x0b, 0xdb,
    0xe0, 0x32, 0x3a, 0x0a, 0x49, 0x06, 0x24, 0x5c, 0xc2, 0xd3, 0xac, 0x62, 0x91, 0x95, 0xe4, 0x79,
    0xe7, 0xc8, 0x37, 0x6d, 0x8d, 0xd5, 0x4e, 0xa9, 0x6c, 0x56, 0xf4, 0xea, 0x65, 0x7a, 0xae, 0x08,
    0xba, 0x78, 0x25, 0x2e, 0x1c, 0xa6, 0xb4, 0xc6, 0xe8, 0xdd, 0x74, 0x1f, 0x4b, 0xbd, 0x8b, 0x8a,
    0x70, 0x3e, 0xb5, 0x66, 0x48, 0x03, 0xf6, 0x0e, 0x61, 0x35, 0x57, 0xb9, 0x86, 0xc1, 0x1d, 0x9e,
    0xe1, 0xf8, 0x98, 0x11, 0x69, 0xd9, 0x8e, 0x94, 0x9b, 0x1e, 0x87, 0xe9, 0xce, 0x55, 0x28, 0xdf,
    0x8c, 0xa1, 0x89, 0x0d, 0xbf, 0xe6, 0x42, 0x68, 0x41, 0x99, 0x2d, 0x0f, 0xb0, 0x54, 0xbb, 0x16,
];

const INV_SBOX: [u8; 256] = [
    0x52, 0x09, 0x6a, 0xd5, 0x30, 0x36, 0xa5, 0x38, 0xbf, 0x40, 0xa3, 0x9e, 0x81, 0xf3, 0xd7, 0xfb,
    0x7c, 0xe3, 0x39, 0x82, 0x9b, 0x2f, 0xff, 0x87, 0x34, 0x8e, 0x43, 0x44, 0xc4, 0xde, 0xe9, 0xcb,
    0x54, 0x7b, 0x94, 0x32, 0xa6, 0xc2, 0x23, 0x3d, 0xee, 0x4c, 0x95, 0x0b, 0x42, 0xfa, 0xc3, 0x4e,
    0x08, 0x2e, 0xa1, 0x66, 0x28, 0xd9, 0x24, 0xb2, 0x76, 0x5b, 0xa2, 0x49, 0x6d, 0x8b, 0xd1, 0x25,
    0x72, 0xf8, 0xf6, 0x64, 0x86, 0x68, 0x98, 0x16, 0xd4, 0xa4, 0x5c, 0xcc, 0x5d, 0x65, 0xb6, 0x92,
    0x6c, 0x70, 0x48, 0x50, 0xfd, 0xed, 0xb9, 0xda, 0x5e, 0x15, 0x46, 0x57, 0xa7, 0x8d, 0x9d, 0x84,
    0x90, 0xd8, 0xab, 0x00, 0x8c, 0xbc, 0xd3, 0x0a, 0xf7, 0xe4, 0x58, 0x05, 0xb8, 0xb3, 0x45, 0x06,
    0xd0, 0x2c, 0x1e, 0x8f, 0xca, 0x3f, 0x0f, 0x02, 0xc1, 0xaf, 0xbd, 0x03, 0x01, 0x13, 0x8a, 0x6b,
    0x3a, 0x91, 0x11, 0x41, 0x4f, 0x67, 0xdc, 0xea, 0x97, 0xf2, 0xcf, 0xce, 0xf0, 0xb4, 0xe6, 0x73,
    0x96, 0xac, 0x74, 0x22, 0xe7, 0xad, 0x35, 0x85, 0xe2, 0xf9, 0x37, 0xe8, 0x1c, 0x75, 0xdf, 0x6e,
    0x47, 0xf1, 0x1a, 0x71, 0x1d, 0x29, 0xc5, 0x89, 0x6f, 0xb7, 0x62, 0x0e, 0xaa, 0x18, 0xbe, 0x1b,
    0xfc, 0x56, 0x3e, 0x4b, 0xc6, 0xd2, 0x79, 0x20, 0x9a, 0xdb, 0xc0, 0xfe, 0x78, 0xcd, 0x5a, 0xf4,
    0x1f, 0xdd, 0xa8, 0x33, 0x88, 0x07, 0xc7, 0x31, 0xb1, 0x12, 0x10, 0x59, 0x27, 0x80, 0xec, 0x5f,
    0x60, 0x51, 0x7f, 0xa9, 0x19, 0xb5, 0x4a, 0x0d, 0x2d, 0xe5, 0x7a, 0x9f, 0x93, 0xc9, 0x9c, 0xef,
    0xa0, 0xe0, 0x3b, 0x4d, 0xae, 0x2a, 0xf5, 0xb0, 0xc8, 0xeb, 0xbb, 0x3c, 0x83, 0x53, 0x99, 0x61,
    0x17, 0x2b, 0x04, 0x7e, 0xba, 0x77, 0xd6, 0x26, 0xe1, 0x69, 0x14, 0x63, 0x55, 0x21, 0x0c, 0x7d,
];

const RCON: [u8; 10] = [0x01, 0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x80, 0x1b, 0x36];

fn gmul(mut a: u8, mut b: u8) -> u8 {
    let mut p = 0u8;
    for _ in 0..8 {
        if b & 1 != 0 {
            p ^= a;
        }
        let hi = a & 0x80;
        a <<= 1;
        if hi != 0 {
            a ^= 0x1b;
        }
        b >>= 1;
    }
    p
}

fn aes128_expand_key(key: &[u8; 16]) -> [[u8; 16]; 11] {
    let mut rk = [[0u8; 16]; 11];
    rk[0] = *key;
    for r in 1..=10 {
        let prev = rk[r - 1];
        let mut t = [prev[13], prev[14], prev[15], prev[12]];
        for b in &mut t {
            *b = SBOX[*b as usize];
        }
        t[0] ^= RCON[r - 1];
        let mut cur = [0u8; 16];
        for i in 0..4 {
            cur[i] = prev[i] ^ t[i];
        }
        for i in 4..16 {
            cur[i] = prev[i] ^ cur[i - 4];
        }
        rk[r] = cur;
    }
    rk
}

fn aes128_decrypt_block(rk: &[[u8; 16]; 11], block: &[u8; 16]) -> [u8; 16] {
    let mut s = *block;
    for i in 0..16 {
        s[i] ^= rk[10][i];
    }
    for r in (1..=9).rev() {
        // InvShiftRows
        let t = s;
        s[1] = t[13];
        s[5] = t[1];
        s[9] = t[5];
        s[13] = t[9];
        s[2] = t[10];
        s[6] = t[14];
        s[10] = t[2];
        s[14] = t[6];
        s[3] = t[7];
        s[7] = t[11];
        s[11] = t[15];
        s[15] = t[3];
        // InvSubBytes + AddRoundKey
        for i in 0..16 {
            s[i] = INV_SBOX[s[i] as usize] ^ rk[r][i];
        }
        // InvMixColumns
        for col in 0..4 {
            let i = col * 4;
            let (a0, a1, a2, a3) = (s[i], s[i + 1], s[i + 2], s[i + 3]);
            s[i] = gmul(a0, 14) ^ gmul(a1, 11) ^ gmul(a2, 13) ^ gmul(a3, 9);
            s[i + 1] = gmul(a0, 9) ^ gmul(a1, 14) ^ gmul(a2, 11) ^ gmul(a3, 13);
            s[i + 2] = gmul(a0, 13) ^ gmul(a1, 9) ^ gmul(a2, 14) ^ gmul(a3, 11);
            s[i + 3] = gmul(a0, 11) ^ gmul(a1, 13) ^ gmul(a2, 9) ^ gmul(a3, 14);
        }
    }
    let t = s;
    s[1] = t[13];
    s[5] = t[1];
    s[9] = t[5];
    s[13] = t[9];
    s[2] = t[10];
    s[6] = t[14];
    s[10] = t[2];
    s[14] = t[6];
    s[3] = t[7];
    s[7] = t[11];
    s[11] = t[15];
    s[15] = t[3];
    for i in 0..16 {
        s[i] = INV_SBOX[s[i] as usize] ^ rk[0][i];
    }
    s
}

fn aes128_cbc_decrypt(key: &[u8; 16], iv: &[u8; 16], data: &[u8]) -> Result<Vec<u8>, String> {
    if data.is_empty() || !data.len().is_multiple_of(16) {
        return Err("Некорректный размер зашифрованного сегмента".into());
    }
    let rk = aes128_expand_key(key);
    let mut out = Vec::with_capacity(data.len());
    let mut prev = *iv;
    for block in data.as_chunks::<16>().0 {
        let dec = aes128_decrypt_block(&rk, block);
        for i in 0..16 {
            out.push(dec[i] ^ prev[i]);
        }
        prev = *block;
    }
    if let Some(&pad) = out.last() {
        let n = pad as usize;
        if (1..=16).contains(&n) && out.len() >= n && out[out.len() - n..].iter().all(|&b| b == pad)
        {
            out.truncate(out.len() - n);
        }
    }
    Ok(out)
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
    fn subtitle_parsing() {
        let ok = json!({
            "count": 2,
            "items": [
                {"owner_id": 1, "id": 10, "title": "Track", "subtitle": " slowed ", "artist": "Artist", "url": "https://psv4.vkuseraudio.net/a.mp3"},
                {"owner_id": 1, "id": 11, "title": "Plain", "artist": "Artist", "url": "https://psv4.vkuseraudio.net/b.mp3"}
            ]
        });
        let parsed = parse(&ok, false, 0).unwrap();
        assert_eq!(parsed.tracks[0].subtitle, "slowed");
        assert_eq!(parsed.tracks[1].subtitle, "");
        assert_eq!(parsed.tracks[0].label(), "Artist — Track (slowed)");
        assert_eq!(parsed.tracks[1].label(), "Artist — Plain");
    }

    #[test]
    fn aes128_fips_vector() {
        // FIPS 197 Appendix B test vector
        let key: [u8; 16] = [
            0x2b, 0x7e, 0x15, 0x16, 0x28, 0xae, 0xd2, 0xa6, 0xab, 0xf7, 0x15, 0x88, 0x09, 0xcf,
            0x4f, 0x3c,
        ];
        let pt: [u8; 16] = [
            0x32, 0x43, 0xf6, 0xa8, 0x88, 0x5a, 0x30, 0x8d, 0x31, 0x31, 0x98, 0xa2, 0xe0, 0x37,
            0x07, 0x34,
        ];
        let ct: [u8; 16] = [
            0x39, 0x25, 0x84, 0x1d, 0x02, 0xdc, 0x09, 0xfb, 0xdc, 0x11, 0x85, 0x97, 0x19, 0x6a,
            0x0b, 0x32,
        ];
        let rk = aes128_expand_key(&key);
        assert_eq!(aes128_decrypt_block(&rk, &ct), pt);
        let iv = [0u8; 16];
        let dec = aes128_cbc_decrypt(&key, &iv, &ct).unwrap();
        assert_eq!(dec, pt);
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
    fn expired_and_refresh_parse() {
        assert!(is_expired_token_err(
            "Недействительный токен. Войдите заново · VK 5"
        ));
        assert!(is_expired_token_err(
            "Недействительный токен. Войдите заново · VK 5/111"
        ));
        assert!(is_expired_token_err("Срок действия токена истёк · VK 1117"));
        assert!(is_expired_token_err(
            "Срок действия токена истёк · VK 1117/100"
        ));
        assert!(!is_expired_token_err("Ошибка · VK 50"));
        assert!(!is_expired_token_err("Ошибка · VK 11170"));
        assert!(!is_expired_token_err("Ошибка · VK 15/1133"));

        let nested = json!({
            "success": [{
                "access_token": {
                    "token": "vk1.a.aaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                }
            }]
        });
        assert_eq!(
            parse_refreshed_token(&nested).as_deref(),
            Some("vk1.a.aaaaaaaaaaaaaaaaaaaaaaaaaaaa")
        );

        let flat = json!({
            "success": [{
                "access_token": "vk1.a.bbbbbbbbbbbbbbbbbbbbbbbbbbbb"
            }]
        });
        assert_eq!(
            parse_refreshed_token(&flat).as_deref(),
            Some("vk1.a.bbbbbbbbbbbbbbbbbbbbbbbbbbbb")
        );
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
            parse_login_error(&v2fa, ""),
            Ok(Some(LoginOutcome::Need2Fa { mask })) if mask == "+7 *** *** 12 34"
        ));
        let invalid = json!({"error": "invalid_client", "error_description": "Username or password is incorrect"});
        assert!(matches!(
            parse_login_error(&invalid, ""),
            Err(msg) if msg.contains("логин")
        ));
        let captcha = json!({"error": "need_captcha"});
        assert!(matches!(
            parse_login_error(&captcha, ""),
            Err(msg) if msg.contains("капчу")
        ));
        let ok = json!({"access_token": "abc", "user_id": 1});
        assert!(matches!(parse_login_error(&ok, ""), Ok(None)));
    }

    #[test]
    #[ignore]
    fn live_session_full_suite() {
        let settings = crate::settings::Settings::load();
        let (stored, uid) =
            crate::auth::stored().expect("No stored VK session in Windows Credential Manager");
        let acc = verify_or_refresh(
            stored.token,
            uid,
            stored.refresh_token,
            stored.exchange_token,
            &settings.device_id,
        )
        .expect("VK verify_or_refresh failed");
        println!("[OK] Auth verified (uid > 0: {})", acc.id > 0);

        let mine = fetch(&acc, &Section::Mine, 0, &settings.device_id).expect("Mine fetch failed");
        let with_stream = mine.tracks.iter().filter(|t| !t.stream.is_empty()).count();
        let with_art = mine.tracks.iter().filter(|t| !t.art.is_empty()).count();
        let with_lyrics = mine.tracks.iter().filter(|t| t.has_lyrics).count();
        println!(
            "[OK] Mine: {} tracks (total {:?}, stream={}, art={}, has_lyrics={})",
            mine.tracks.len(),
            mine.total,
            with_stream,
            with_art,
            with_lyrics
        );
        assert!(!mine.tracks.is_empty(), "Mine should not be empty");

        let playlists = fetch(&acc, &Section::Playlists, 0, &settings.device_id)
            .expect("Playlists fetch failed");
        println!("[OK] Playlists: {} items", playlists.tracks.len());

        let for_you =
            fetch(&acc, &Section::ForYou, 0, &settings.device_id).expect("ForYou fetch failed");
        println!("[OK] ForYou: {} items", for_you.tracks.len());

        let friends =
            fetch(&acc, &Section::Friends, 0, &settings.device_id).expect("Friends fetch failed");
        println!("[OK] Friends: {} items", friends.tracks.len());

        let search = fetch(
            &acc,
            &Section::Search("Кино Группа крови".into()),
            0,
            &settings.device_id,
        )
        .expect("Search failed");
        println!("[OK] Search: {} tracks", search.tracks.len());
        assert!(!search.tracks.is_empty());

        let st = search.tracks.first().unwrap();
        let (so, sid) = parse_vk_ids(&st.path).unwrap();
        let starget = format!("{so}_{sid}");

        let sim = fetch(
            &acc,
            &Section::Similar {
                target: starget.clone(),
                title: format!("Похожие: {}", st.title),
            },
            0,
            &settings.device_id,
        )
        .expect("Similar fetch failed");
        println!("[OK] Similar (target_audio): {} tracks", sim.tracks.len());
        assert!(!sim.tracks.is_empty());

        // Native VK audio.getLyrics
        let (vk_lines, vk_synced) = get_lyrics(&acc, so, sid).expect("VK audio.getLyrics failed");
        println!(
            "[OK] VK audio.getLyrics: lines={}, synced={}",
            vk_lines.len(),
            vk_synced
        );
        assert!(!vk_lines.is_empty());

        // Combined lyrics::fetch (VK + LRCLIB synced)
        let fetched_lyrics = crate::lyrics::fetch(Some(&acc), st).expect("lyrics::fetch failed");
        println!(
            "[OK] lyrics::fetch: source={}, synced={}, lines={}",
            fetched_lyrics.source,
            fetched_lyrics.synced,
            fetched_lyrics.lines.len()
        );

        // Broadcast set + clear
        set_broadcast(&acc, Some(&starget)).expect("Broadcast set failed");
        set_broadcast(&acc, None).expect("Broadcast clear failed");
        println!("[OK] Broadcast set & clear succeeded");

        // Playlist CRUD lifecycle (create -> rename -> add track -> fetch -> delete)
        let pl_id = create_playlist(&acc, "VKA LiveTest Temp").expect("create_playlist failed");
        let edit_res = edit_playlist(&acc, acc.id, pl_id, "VKA LiveTest Renamed");
        let add_pl_res = add_to_playlist(&acc, acc.id, pl_id, &starget);
        let pl_items = fetch(
            &acc,
            &Section::Album {
                owner: acc.id,
                id: pl_id,
                key: String::new(),
                name: "VKA LiveTest Renamed".into(),
            },
            0,
            &settings.device_id,
        );
        let del_pl_res = delete_playlist(&acc, acc.id, pl_id);
        edit_res.expect("edit_playlist failed");
        add_pl_res.expect("add_to_playlist failed");
        assert_eq!(pl_items.expect("fetch playlist failed").tracks.len(), 1);
        del_pl_res.expect("delete_playlist failed");
        println!("[OK] Playlist lifecycle (create/rename/add/fetch/delete) passed");

        // Add + Delete audio (self-cleaning)
        let added_id = add_audio(&acc, so, sid).expect("add_audio failed");
        assert!(
            added_id > 0,
            "Expected positive new_audio_id from audio.add"
        );
        delete_audio(&acc, acc.id, added_id).expect("delete_audio failed");
        println!("[OK] add_audio + delete_audio passed (new_audio_id={added_id})");
    }
}

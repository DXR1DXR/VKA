use crate::vk;
use qrcodegen::{QrCode, QrCodeEcc};
use serde_json::Value;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const NETWORK: &str = "Ошибка соединения с VK ID";
const QR_API_VERSION: &str = "5.280";
const WEB_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/122.0.0.0 Safari/537.36";

pub struct Challenge {
    anon: String,
    hash: String,
    id: String,
    expires: Instant,
    pub code: QrCode,
}

pub enum State {
    Waiting,
    Confirm,
    NeedCode,
    Ready(vk::Account),
}

fn field(v: &Value, key: &str) -> Result<String, String> {
    v[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| "VK ID не вернул данные для входа".to_owned())
}

fn endpoint(method: &str) -> String {
    format!(
        "https://api.vk.ru/method/auth.{method}?v={QR_API_VERSION}&client_id={}",
        vk::APP_ID
    )
}

fn api(method: &str, args: &[(&str, &str)]) -> Result<Value, String> {
    vk::error(vk::vk_post(&endpoint(method), args)?)
}

fn api_web(method: &str, args: &[(&str, &str)]) -> Result<Value, String> {
    let v = vk::agent()
        .post(&endpoint(method))
        .header("User-Agent", WEB_UA)
        .header("Origin", "https://id.vk.ru")
        .send_form(args.iter().copied())
        .map_err(|_| NETWORK.to_string())?
        .body_mut()
        .read_json()
        .map_err(|_| NETWORK.to_string())?;
    vk::error(v)
}

fn allowed_next_step_url(s: &str) -> bool {
    let Ok(u) = url::Url::parse(s) else {
        return false;
    };
    u.scheme() == "https"
        && u.port().is_none()
        && u.username().is_empty()
        && u.password().is_none()
        && u.host_str().is_some_and(|h| {
            matches!(h, "login.vk.ru" | "login.vk.com" | "vk.ru" | "vk.com")
                || h.ends_with(".vk.ru")
                || h.ends_with(".vk.com")
        })
}

fn encode(s: &str) -> Result<QrCode, String> {
    let u = url::Url::parse(s).map_err(|_| "Неверная ссылка VK ID")?;
    if u.scheme() != "https"
        || !matches!(u.host_str(), Some("qr.vk.ru" | "qr.vk.com"))
        || u.port().is_some()
        || u.password().is_some()
        || !u.username().is_empty()
    {
        return Err("Неверный адрес QR-кода".into());
    }
    QrCode::encode_text(s, QrCodeEcc::Medium).map_err(|_| "Слишком длинная ссылка VK ID".into())
}

impl Challenge {
    pub fn begin(device_id: &str) -> Result<Self, String> {
        let anon = vk::get_anonym_token(device_id, QR_API_VERSION)?;
        let v = api_web(
            "getAuthCode",
            &[
                ("device_name", "VKA for Windows"),
                ("force_regenerate", "1"),
                ("auth_code_flow", "0"),
                ("anonymous_token", &anon),
                ("verification_hash", ""),
                ("is_switcher_flow", ""),
                ("access_token", ""),
            ],
        )?;
        let link = v["auth_url"]
            .as_str()
            .filter(|s| !s.is_empty())
            .or_else(|| v["qr_code_url"].as_str().filter(|s| !s.is_empty()))
            .ok_or("VK ID не вернул ссылку для QR-кода")?;
        let code = encode(link)?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let raw = v["expires_in"].as_u64().unwrap_or(180);
        let ttl = if raw > 1_000_000 {
            raw.saturating_sub(now)
        } else {
            raw
        };
        let id = v["auth_id"]
            .as_str()
            .map(str::to_owned)
            .or_else(|| v["auth_id"].as_u64().map(|n| n.to_string()))
            .ok_or("VK ID не выдал номер сессии")?;
        Ok(Self {
            anon,
            hash: field(&v, "auth_hash")?,
            id,
            expires: Instant::now() + Duration::from_secs(ttl.clamp(30, 300)),
            code,
        })
    }

    pub fn remaining(&self) -> u64 {
        self.expires
            .saturating_duration_since(Instant::now())
            .as_secs()
    }

    pub fn validate_code(&self, code: &str) -> Result<bool, String> {
        let trimmed = code.trim();
        if trimmed.is_empty() {
            return Ok(false);
        }
        let v = api(
            "validateAuthCode",
            &[
                ("auth_hash", &self.hash),
                ("validation_code", trimmed),
                ("access_token", &self.anon),
            ],
        )?;
        Ok(v["status"].as_i64() == Some(0))
    }

    pub fn check(&self) -> Result<State, String> {
        if self.remaining() == 0 {
            return Err("Срок действия кода истёк".into());
        }
        let v = api(
            "checkAuthCode",
            &[
                ("auth_hash", &self.hash),
                ("web_auth", "1"),
                ("anonymous_token", &self.anon),
            ],
        )?;
        match v["status"].as_i64() {
            Some(0 | 200) => Ok(State::Waiting),
            Some(1) => Ok(State::Confirm),
            Some(5) => Ok(State::NeedCode),
            Some(2) => {
                if v["need_password"] == true || v["is_partial"] == true {
                    return Err("VK требует дополнительную проверку".into());
                }
                let proof = field(&v, "super_app_token")?;
                let uuid = v["uuid"].as_str().unwrap_or(&self.id);
                let result: Value = vk::agent()
                    .post("https://login.vk.ru/?act=connect_code_auth")
                    .header("User-Agent", WEB_UA)
                    .header("Origin", "https://id.vk.ru")
                    .send_form([
                        ("token", proof.as_str()),
                        ("uuid", uuid),
                        ("version", "1"),
                        ("app_id", vk::APP_ID),
                        ("flow_start_state", ""),
                        ("is_external_carousel", ""),
                        ("oauth_version", ""),
                        ("sid", ""),
                        ("oauth_force_hash", "0"),
                        ("is_registration", "0"),
                        ("oauth_response_type", ""),
                        ("vkid_oauth_hash", ""),
                        ("is_oauth_migrated_flow", "0"),
                        ("oauth_state", ""),
                        ("to", "aHR0cHM6Ly92ay5jb20="),
                    ])
                    .map_err(|_| NETWORK)?
                    .body_mut()
                    .read_json()
                    .map_err(|_| NETWORK)?;
                if let Some(next_url) = result["data"]["next_step_url"]
                    .as_str()
                    .filter(|s| allowed_next_step_url(s))
                {
                    let _ = vk::agent()
                        .get(next_url)
                        .header("User-Agent", WEB_UA)
                        .call();
                }
                let token = result["data"]["access_token"]
                    .as_str()
                    .or_else(|| result["access_token"].as_str())
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        let msg = result["error_info"]
                            .as_str()
                            .or_else(|| result["error_code"].as_str())
                            .unwrap_or("VK ID не вернул токен доступа");
                        msg.to_string()
                    })?
                    .to_string();
                let uid = v["user_id"].as_i64().filter(|&x| x > 0);
                let mut user = vk::verify_with_id(token, uid)?;
                if let Some(expected) = uid {
                    if user.id != expected {
                        return Err("Профиль не совпадает с подтверждением".into());
                    }
                }
                user.exchange_token = vk::fetch_exchange_token(&user.token);
                Ok(State::Ready(user))
            }
            Some(4) => Err("Срок действия кода истёк".into()),
            _ => Err("VK ID отклонил вход".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn official_links_only() {
        assert!(encode("https://qr.vk.ru/test").is_ok());
        for url in [
            "http://qr.vk.ru/test",
            "https://qr.vk.ru.fake.invalid/",
            "https://qr.vk.ru@invalid.example/",
        ] {
            assert!(encode(url).is_err())
        }
    }

    #[test]
    #[ignore]
    fn live_waiting() {
        let c = Challenge::begin("0123456789abcdef").unwrap();
        assert!(c.remaining() > 0);
        assert!(matches!(c.check().unwrap(), State::Waiting));
    }
}

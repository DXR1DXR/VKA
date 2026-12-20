use serde_json::Value;
use std::{
    env, fs, os::windows::process::CommandExt, path::PathBuf, process::Command, sync::OnceLock,
};
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const RELEASES_API: &str = "https://api.github.com/repos/DXR1DXR/VKA/releases/latest";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub version: String,
    pub setup_url: Option<String>,
    pub exe_url: Option<String>,
}

fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::config::Config::builder()
            .tls_config(
                TlsConfig::builder()
                    .provider(TlsProvider::NativeTls)
                    .root_certs(RootCerts::PlatformVerifier)
                    .build(),
            )
            .max_redirects(5)
            .http_status_as_error(false)
            .timeout_global(Some(std::time::Duration::from_secs(60)))
            .build()
            .new_agent()
    })
}

pub fn parse_version(tag: &str) -> Option<(u32, u32, u32)> {
    let clean = tag.trim().trim_start_matches(['v', 'V']);
    let mut parts = clean.split('.');
    let major = parts.next()?.parse::<u32>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u32>().ok()?;
    let patch_raw = parts.next().unwrap_or("0");
    let patch_digits: String = patch_raw
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    let patch = if patch_digits.is_empty() {
        0
    } else {
        patch_digits.parse::<u32>().ok()?
    };
    Some((major, minor, patch))
}

pub fn is_newer(remote: &str, current: &str) -> bool {
    match (parse_version(remote), parse_version(current)) {
        (Some(r), Some(c)) => r > c,
        _ => false,
    }
}

pub fn allowed_url(s: &str) -> bool {
    let Ok(url) = url::Url::parse(s) else {
        return false;
    };
    url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url
            .host_str()
            .is_some_and(|host| host == "github.com" || host.ends_with(".githubusercontent.com"))
}

pub fn check_latest() -> Result<Option<ReleaseInfo>, String> {
    let ua = format!("VKA/{CURRENT_VERSION}");
    let mut resp = agent()
        .get(RELEASES_API)
        .header("User-Agent", &ua)
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|_| "Не удалось проверить обновления".to_string())?;
    let status = resp.status().as_u16();
    if status == 404 {
        return Ok(None);
    }
    if !(200..300).contains(&status) {
        return Err(format!("Ошибка сервера обновлений ({status})"));
    }
    let val: Value = resp
        .body_mut()
        .read_json()
        .map_err(|_| "Некорректный ответ сервера обновлений".to_string())?;
    let tag = val["tag_name"].as_str().unwrap_or_default().trim();
    if !is_newer(tag, CURRENT_VERSION) {
        return Ok(None);
    }
    let mut setup_url = None;
    let mut exe_url = None;
    if let Some(assets) = val["assets"].as_array() {
        for a in assets {
            let name = a["name"].as_str().unwrap_or_default();
            let dl = a["browser_download_url"].as_str().unwrap_or_default();
            if !allowed_url(dl) {
                continue;
            }
            if name.to_ascii_lowercase().ends_with("-setup.exe") && setup_url.is_none() {
                setup_url = Some(dl.to_string());
            } else if name.eq_ignore_ascii_case("VKA.exe") && exe_url.is_none() {
                exe_url = Some(dl.to_string());
            }
        }
    }
    if setup_url.is_none() && exe_url.is_none() {
        return Err("В релизе не найдены файлы для установки".into());
    }
    Ok(Some(ReleaseInfo {
        version: tag.trim_start_matches(['v', 'V']).to_string(),
        setup_url,
        exe_url,
    }))
}

fn download_file(url: &str, dest: &PathBuf) -> Result<(), String> {
    if !allowed_url(url) {
        return Err("Недопустимый адрес загрузки обновления".into());
    }
    let ua = format!("VKA/{CURRENT_VERSION}");
    let mut resp = agent()
        .get(url)
        .header("User-Agent", &ua)
        .call()
        .map_err(|_| "Не удалось скачать обновление".to_string())?;
    if !(200..300).contains(&resp.status().as_u16()) {
        return Err(format!(
            "Ошибка загрузки обновления ({})",
            resp.status().as_u16()
        ));
    }
    let bytes = resp
        .body_mut()
        .with_config()
        .limit(64 * 1024 * 1024)
        .read_to_vec()
        .map_err(|_| "Ошибка чтения файла обновления".to_string())?;
    let tmp = dest.with_extension("tmp");
    fs::write(&tmp, bytes).map_err(|e| format!("Не удалось записать обновление: {e}"))?;
    fs::rename(&tmp, dest).map_err(|e| format!("Не удалось сохранить обновление: {e}"))?;
    Ok(())
}

fn is_installed_copy(exe: &std::path::Path) -> bool {
    let Some(local) = env::var_os("LOCALAPPDATA").map(PathBuf::from) else {
        return false;
    };
    let installed_dir = local.join("Programs").join("VKA");
    exe.parent().is_some_and(|p| {
        p.to_string_lossy()
            .eq_ignore_ascii_case(&installed_dir.to_string_lossy())
    })
}

fn escape_ps(s: &str) -> String {
    s.replace('\'', "''")
}

pub fn download_and_install(info: &ReleaseInfo) -> Result<(), String> {
    let current_exe = env::current_exe().map_err(|_| "Не удалось определить путь к VKA.exe")?;
    let use_setup =
        (is_installed_copy(&current_exe) && info.setup_url.is_some()) || info.exe_url.is_none();

    if use_setup {
        let url = info
            .setup_url
            .as_deref()
            .ok_or("Не найдена ссылка на установщик")?;
        let dest = env::temp_dir().join(format!("VKA-update-{}.exe", info.version));
        download_file(url, &dest)?;
        Command::new(&dest)
            .arg("--silent")
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| format!("Не удалось запустить установщик: {e}"))?;
        return Ok(());
    }

    let url = info
        .exe_url
        .as_deref()
        .ok_or("Не найдена ссылка на VKA.exe")?;
    let exe_dir = current_exe
        .parent()
        .ok_or("Не удалось определить папку приложения")?;
    let update_exe = exe_dir.join("VKA.update.exe");
    download_file(url, &update_exe)?;
    let pid = std::process::id();
    let script = format!(
        "Wait-Process -Id {pid} -ErrorAction SilentlyContinue; \
         Start-Sleep -Milliseconds 300; \
         for ($i = 0; $i -lt 12; $i++) {{ \
             try {{ Move-Item -LiteralPath '{}' -Destination '{}' -Force; break }} \
             catch {{ Start-Sleep -Milliseconds 250 }} \
         }}; \
         Start-Process -FilePath '{}'",
        escape_ps(&update_exe.to_string_lossy()),
        escape_ps(&current_exe.to_string_lossy()),
        escape_ps(&current_exe.to_string_lossy()),
    );
    Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            &script,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("Не удалось запустить обновление: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_comparison() {
        assert_eq!(parse_version("v0.2.0"), Some((0, 2, 0)));
        assert_eq!(parse_version("v0.1"), Some((0, 1, 0)));
        assert_eq!(parse_version("1.2.3-beta"), Some((1, 2, 3)));
        assert_eq!(parse_version("invalid"), None);
        assert!(is_newer("v0.2.0", "0.1.0"));
        assert!(is_newer("v1.0", "0.9.9"));
        assert!(!is_newer("v0.2.0", "0.2.0"));
        assert!(!is_newer("v0.1.9", "0.2.0"));
    }

    #[test]
    fn url_allowlist() {
        assert!(allowed_url(
            "https://github.com/DXR1DXR/VKA/releases/download/v0.2.0/VKA-0.2.0-Setup.exe"
        ));
        assert!(allowed_url(
            "https://objects.githubusercontent.com/github-production-release-asset/123/456"
        ));
        assert!(!allowed_url("http://github.com/DXR1DXR/VKA/releases"));
        assert!(!allowed_url("https://evil.example/VKA.exe"));
        assert!(!allowed_url("https://github.com.evil.example/VKA.exe"));
    }
}

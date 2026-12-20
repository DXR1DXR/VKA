#![windows_subsystem = "windows"]

use std::{
    env, fs,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
    ptr::null_mut,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    MessageBoxW, IDOK, IDYES, MB_ICONERROR, MB_ICONINFORMATION, MB_OK, MB_OKCANCEL, MB_YESNO,
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const PAYLOAD: &[u8] = include_bytes!("../dist/VKA.exe");
const VERSION: &str = env!("CARGO_PKG_VERSION");
const PUBLISHER: &str = "Alexei Kolobanov";
const UNINSTALL_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\VKA";
const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn msgbox(text: &str, flags: u32) -> i32 {
    unsafe {
        MessageBoxW(
            null_mut(),
            wide(text).as_ptr(),
            wide("Установка VKA").as_ptr(),
            flags,
        )
    }
}

fn install_dir() -> PathBuf {
    let base = env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Program Files"));
    base.join("Programs").join("VKA")
}

fn stop_running() {
    let _ = Command::new("taskkill.exe")
        .args(["/IM", "VKA.exe", "/F"])
        .creation_flags(CREATE_NO_WINDOW)
        .status();
    std::thread::sleep(std::time::Duration::from_millis(250));
}

fn ps_hidden(script: &str) -> bool {
    Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            script,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .is_ok_and(|s| s.success())
}

fn escape_ps(s: &str) -> String {
    s.replace('\'', "''")
}

fn create_shortcuts(exe_path: &Path, dir: &Path) -> bool {
    let exe = escape_ps(&exe_path.to_string_lossy());
    let work = escape_ps(&dir.to_string_lossy());
    let script = format!(
        "$ws = New-Object -ComObject WScript.Shell; \
         foreach ($folder in @([Environment]::GetFolderPath('Desktop'), [Environment]::GetFolderPath('Programs'))) {{ \
             $lnk = $ws.CreateShortcut((Join-Path $folder 'VKA.lnk')); \
             $lnk.TargetPath = '{exe}'; \
             $lnk.WorkingDirectory = '{work}'; \
             $lnk.IconLocation = '{exe},0'; \
             $lnk.Description = 'VKA — аудиоплеер для VK и локальной музыки'; \
             $lnk.Save() \
         }}"
    );
    ps_hidden(&script)
}

fn remove_shortcuts() {
    let script = "\
        foreach ($folder in @([Environment]::GetFolderPath('Desktop'), [Environment]::GetFolderPath('Programs'))) { \
            $p = Join-Path $folder 'VKA.lnk'; \
            if (Test-Path -LiteralPath $p) { Remove-Item -LiteralPath $p -Force } \
        }";
    let _ = ps_hidden(script);
}

fn reg_add(key: &str, name: &str, kind: &str, data: &str) {
    let _ = Command::new("reg.exe")
        .args(["add", key, "/v", name, "/t", kind, "/d", data, "/f"])
        .creation_flags(CREATE_NO_WINDOW)
        .status();
}

fn reg_delete_key(key: &str) {
    let _ = Command::new("reg.exe")
        .args(["delete", key, "/f"])
        .creation_flags(CREATE_NO_WINDOW)
        .status();
}

fn register_uninstall(exe_path: &Path, uninst_path: &Path, dir: &Path) {
    reg_add(UNINSTALL_KEY, "DisplayName", "REG_SZ", "VKA");
    reg_add(UNINSTALL_KEY, "DisplayVersion", "REG_SZ", VERSION);
    reg_add(UNINSTALL_KEY, "Publisher", "REG_SZ", PUBLISHER);
    reg_add(
        UNINSTALL_KEY,
        "InstallLocation",
        "REG_SZ",
        &dir.to_string_lossy(),
    );
    reg_add(
        UNINSTALL_KEY,
        "DisplayIcon",
        "REG_SZ",
        &format!("{},0", exe_path.to_string_lossy()),
    );
    reg_add(
        UNINSTALL_KEY,
        "UninstallString",
        "REG_SZ",
        &format!("\"{}\" --uninstall", uninst_path.to_string_lossy()),
    );
    reg_add(UNINSTALL_KEY, "NoModify", "REG_DWORD", "1");
    reg_add(UNINSTALL_KEY, "NoRepair", "REG_DWORD", "1");
}

fn run_uninstall() {
    let answer = msgbox(
        "Удалить VKA с этого компьютера?\n\nВаша медиатека и настройки сохранятся в %LOCALAPPDATA%\\VKA.",
        MB_YESNO | MB_ICONINFORMATION,
    );
    if answer != IDYES {
        return;
    }
    stop_running();
    remove_shortcuts();
    reg_delete_key(UNINSTALL_KEY);
    let _ = Command::new("reg.exe")
        .args(["delete", RUN_KEY, "/v", "VKA", "/f"])
        .creation_flags(CREATE_NO_WINDOW)
        .status();
    let dir = install_dir();
    let _ = fs::remove_file(dir.join("VKA.exe"));
    let _ = msgbox("VKA удалён с компьютера.", MB_OK | MB_ICONINFORMATION);
}

fn main() {
    if env::args().any(|a| a.eq_ignore_ascii_case("--uninstall")) {
        run_uninstall();
        return;
    }
    let silent = env::args().any(|a| a.eq_ignore_ascii_case("--silent"));

    let dir = install_dir();
    if !silent {
        let prompt = format!(
            "Установить VKA {VERSION}?\n\nПапка: {}\nБудут созданы ярлыки на рабочем столе и в меню «Пуск» (поиск Windows).",
            dir.to_string_lossy()
        );
        if msgbox(&prompt, MB_OKCANCEL | MB_ICONINFORMATION) != IDOK {
            return;
        }
    }

    stop_running();

    if let Err(e) = fs::create_dir_all(&dir) {
        if !silent {
            msgbox(
                &format!("Не удалось создать папку установки:\n{e}"),
                MB_OK | MB_ICONERROR,
            );
        }
        return;
    }

    let exe_path = dir.join("VKA.exe");
    let mut write_err = None;
    for attempt in 0..12 {
        match fs::write(&exe_path, PAYLOAD) {
            Ok(()) => {
                write_err = None;
                break;
            }
            Err(e) => {
                write_err = Some(e);
                if attempt + 1 < 12 {
                    std::thread::sleep(std::time::Duration::from_millis(250));
                }
            }
        }
    }
    if let Some(e) = write_err {
        if !silent {
            msgbox(
                &format!("Не удалось скопировать VKA.exe:\n{e}"),
                MB_OK | MB_ICONERROR,
            );
        }
        return;
    }

    let uninst_path = dir.join("uninstall.exe");
    if let Ok(self_exe) = env::current_exe() {
        if self_exe != uninst_path {
            let _ = fs::copy(&self_exe, &uninst_path);
        }
    }

    let shortcuts_ok = create_shortcuts(&exe_path, &dir);
    register_uninstall(&exe_path, &uninst_path, &dir);

    if silent {
        let _ = Command::new(&exe_path).current_dir(&dir).spawn();
    } else {
        let done_text = if shortcuts_ok {
            format!("VKA {VERSION} установлен!\n\nЗапустить сейчас?")
        } else {
            format!("VKA {VERSION} установлен, но не удалось создать ярлыки.\n\nЗапустить сейчас?")
        };
        if msgbox(&done_text, MB_YESNO | MB_ICONINFORMATION) == IDYES {
            let _ = Command::new(&exe_path).current_dir(&dir).spawn();
        }
    }
}

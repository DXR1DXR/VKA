use crate::{library, vk, wide};
use std::{
    cell::RefCell,
    mem::zeroed,
    ptr::{null, null_mut},
    sync::{Arc, Mutex},
};
use webview2_com::{
    CreateCoreWebView2ControllerCompletedHandler, CreateCoreWebView2EnvironmentCompletedHandler,
    Microsoft::Web::WebView2::Win32::*, WebMessageReceivedEventHandler,
};
use windows::core::{HSTRING, PWSTR};
use windows::Win32::Foundation::HWND as WinHwnd;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows_sys::Win32::{
    Foundation::*, Graphics::Dwm::DwmSetWindowAttribute, System::LibraryLoader::GetModuleHandleW,
    UI::WindowsAndMessaging::*,
};

const CAPTCHA_CLASS: &str = "VKA.Captcha.WebView2.1";
const WM_CAPTCHA_DONE: u32 = WM_APP + 20;

const HOOK_SCRIPT: &str = r#"
(() => {
  if (window.__vkaHooked) return;
  window.__vkaHooked = true;

  function findToken(v) {
    if (!v) return null;
    if (typeof v === "string") {
      try {
        const j = JSON.parse(v);
        const t = findToken(j);
        if (t) return t;
      } catch (_) {}
      const m = v.match(/success_token["']?\s*[:=]\s*["']?([^"',&\s}]+)/i);
      if (m && m[1]) return decodeURIComponent(m[1]);
      return null;
    }
    if (typeof v === "object") {
      if (typeof v.success_token === "string" && v.success_token) return v.success_token;
      if (v.response && typeof v.response.success_token === "string" && v.response.success_token) return v.response.success_token;
      if (v.params && typeof v.params.success_token === "string" && v.params.success_token) return v.params.success_token;
      if (v.detail && typeof v.detail.success_token === "string" && v.detail.success_token) return v.detail.success_token;
      if (v.data && typeof v.data.success_token === "string" && v.data.success_token) return v.data.success_token;
    }
    return null;
  }

  function emitToken(tok) {
    if (!tok || typeof tok !== "string") return;
    try {
      window.chrome.webview.postMessage(JSON.stringify({ success_token: tok }));
    } catch (_) {}
  }

  const origFetch = window.fetch;
  if (typeof origFetch === "function") {
    window.fetch = async function(...args) {
      const res = await origFetch.apply(this, args);
      try {
        const clone = res.clone();
        const url = (clone.url || "").toLowerCase();
        if (url.includes("captchanotrobot") || url.includes("captcha")) {
          const text = await clone.text();
          const tok = findToken(text);
          if (tok) emitToken(tok);
        }
      } catch (_) {}
      return res;
    };
  }

  const origOpen = XMLHttpRequest.prototype.open;
  const origSend = XMLHttpRequest.prototype.send;
  XMLHttpRequest.prototype.open = function(method, url, ...rest) {
    this.__vkaUrl = String(url || "").toLowerCase();
    return origOpen.call(this, method, url, ...rest);
  };
  XMLHttpRequest.prototype.send = function(...args) {
    this.addEventListener("load", function() {
      try {
        if (this.__vkaUrl && (this.__vkaUrl.includes("captchanotrobot") || this.__vkaUrl.includes("captcha"))) {
          const tok = findToken(this.responseText);
          if (tok) emitToken(tok);
        }
      } catch (_) {}
    });
    return origSend.apply(this, args);
  };

  window.addEventListener("message", (ev) => {
    const tok = findToken(ev.data);
    if (tok) emitToken(tok);
  });

  if (window.parent && window.parent !== window) {
    try {
      const origPM = window.parent.postMessage.bind(window.parent);
      window.parent.postMessage = function(msg, target) {
        const tok = findToken(msg);
        if (tok) emitToken(tok);
        return origPM(msg, target);
      };
    } catch (_) {}
  }

  // Provide minimal bridges some VK widgets call inside embedded WebViews
  window.AndroidBridge = window.AndroidBridge || {
    VKWebAppCaptchaPassed: (data) => emitToken(findToken(data)),
    onResult: (data) => emitToken(findToken(data)),
  };
})();
"#;

struct ViewState {
    controller: Option<ICoreWebView2Controller>,
}

thread_local! {
    static VIEW: RefCell<Option<ViewState>> = const { RefCell::new(None) };
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_SIZE => {
            VIEW.with(|cell| {
                if let Some(st) = cell.borrow().as_ref() {
                    if let Some(ctrl) = &st.controller {
                        let mut rc: RECT = zeroed();
                        GetClientRect(hwnd, &mut rc);
                        let _ = ctrl.SetBounds(windows::Win32::Foundation::RECT {
                            left: rc.left,
                            top: rc.top,
                            right: rc.right,
                            bottom: rc.bottom,
                        });
                    }
                }
            });
            0
        }
        WM_CLOSE | WM_CAPTCHA_DONE => {
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            VIEW.with(|cell| {
                if let Some(mut st) = cell.borrow_mut().take() {
                    if let Some(ctrl) = st.controller.take() {
                        let _ = ctrl.Close();
                    }
                }
            });
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

pub fn show(redirect_uri: &str) -> Result<String, String> {
    if !vk::allowed_captcha_redirect(redirect_uri) {
        return Err("Недопустимая ссылка проверки VK".into());
    }

    let token_slot: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let url_owned = redirect_uri.to_string();
    let user_data = library::home().join("webview2");
    let _ = std::fs::create_dir_all(&user_data);

    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let hinst = GetModuleHandleW(null());
        let class_name = wide(CAPTCHA_CLASS);
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinst,
            lpszClassName: class_name.as_ptr(),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hIcon: LoadIconW(hinst, std::ptr::without_provenance(1)),
            ..zeroed()
        };
        RegisterClassW(&wc);

        let title = wide("Проверка VK");
        let w = 460;
        let h = 680;
        let sx = GetSystemMetrics(SM_CXSCREEN);
        let sy = GetSystemMetrics(SM_CYSCREEN);
        let hwnd = CreateWindowExW(
            0,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_VISIBLE,
            ((sx - w) / 2).max(20),
            ((sy - h) / 2).max(20),
            w,
            h,
            null_mut(),
            null_mut(),
            hinst,
            null(),
        );
        if hwnd.is_null() {
            CoUninitialize();
            return Err("Не удалось открыть окно WebView2".into());
        }
        let dark: i32 = 1;
        DwmSetWindowAttribute(hwnd, 20, (&dark as *const i32).cast(), 4);

        VIEW.with(|cell| {
            *cell.borrow_mut() = Some(ViewState { controller: None });
        });

        let hwnd_raw = hwnd as usize;
        let data_folder = HSTRING::from(user_data.to_string_lossy().as_ref());
        let token_for_cb = token_slot.clone();

        let env_res = CreateCoreWebView2EnvironmentWithOptions(
            PWSTR::null(),
            &data_folder,
            None,
            &CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(move |hr, env| {
                hr?;
                let Some(env) = env else {
                    return Ok(());
                };
                let url_for_nav = url_owned.clone();
                let token_inner = token_for_cb.clone();
                let parent = WinHwnd(hwnd_raw as *mut _);
                env.CreateCoreWebView2Controller(
                    parent,
                    &CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
                        move |hr, ctrl| {
                            hr?;
                            let Some(ctrl) = ctrl else {
                                return Ok(());
                            };
                            let mut rc: RECT = zeroed();
                            GetClientRect(hwnd_raw as HWND, &mut rc);
                            let _ = ctrl.SetBounds(windows::Win32::Foundation::RECT {
                                left: rc.left,
                                top: rc.top,
                                right: rc.right,
                                bottom: rc.bottom,
                            });
                            let _ = ctrl.SetIsVisible(true);

                            let webview = ctrl.CoreWebView2()?;
                            let _ = webview.AddScriptToExecuteOnDocumentCreated(
                                &HSTRING::from(HOOK_SCRIPT),
                                None,
                            );

                            let mut tok_token = 0i64;
                            let token_msg = token_inner.clone();
                            let _ = webview.add_WebMessageReceived(
                                &WebMessageReceivedEventHandler::create(Box::new(
                                    move |_wv, args| {
                                        let Some(args) = args else {
                                            return Ok(());
                                        };
                                        let mut raw = PWSTR::null();
                                        if args.TryGetWebMessageAsString(&mut raw).is_ok()
                                            && !raw.is_null()
                                        {
                                            let s = raw.to_string().unwrap_or_default();
                                            windows::Win32::System::Com::CoTaskMemFree(Some(
                                                raw.0.cast(),
                                            ));
                                            let extracted = if let Ok(v) =
                                                serde_json::from_str::<serde_json::Value>(&s)
                                            {
                                                v["success_token"]
                                                    .as_str()
                                                    .map(str::to_owned)
                                                    .unwrap_or_default()
                                            } else {
                                                vk::extract_success_token(&s)
                                            };
                                            if !extracted.is_empty() && extracted != s {
                                                if let Ok(mut g) = token_msg.lock() {
                                                    *g = Some(extracted);
                                                }
                                                PostMessageW(
                                                    hwnd_raw as HWND,
                                                    WM_CAPTCHA_DONE,
                                                    0,
                                                    0,
                                                );
                                            }
                                        }
                                        Ok(())
                                    },
                                )),
                                &mut tok_token,
                            );

                            let _ = webview.Navigate(&HSTRING::from(url_for_nav.as_str()));

                            VIEW.with(|cell| {
                                if let Some(st) = cell.borrow_mut().as_mut() {
                                    st.controller = Some(ctrl);
                                }
                            });
                            Ok(())
                        },
                    )),
                )
            })),
        );

        if env_res.is_err() {
            DestroyWindow(hwnd);
            CoUninitialize();
            return Err("WebView2 Runtime недоступен".into());
        }

        let mut msg: MSG = zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        CoUninitialize();
    }

    token_slot
        .lock()
        .ok()
        .and_then(|mut g| g.take())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Окно проверки VK закрыто".to_string())
}

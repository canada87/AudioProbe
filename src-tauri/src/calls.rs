//! Call detection: every 2 s, which processes are capturing from any microphone right now (active
//! WASAPI capture sessions). A watched app among them (Teams, Zoom, a browser…) = a call is on.
//! The registry "recent apps" keys from SPEC.md stopped updating on recent Windows builds, so not those.
//! The title comes from that process's windows.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM};
use windows::Win32::Media::Audio::{
    AudioSessionStateActive, DEVICE_STATE_ACTIVE, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator,
    MMDeviceEnumerator, eCapture,
};
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetForegroundWindow, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
};
use windows::core::{BOOL, Interface, PWSTR};

use crate::settings::get_settings;

#[derive(Debug, Clone)]
pub struct MicUser {
    pub pid: u32,
    pub exe: String, // full path, "" if the process cannot be opened
    #[cfg_attr(not(test), allow(dead_code))] // printed by the probe test
    pub session: String,
}

/// The call in progress: the watched keyword it matched and the process, for the window title.
#[derive(Clone, Serialize)]
pub struct Call {
    pub app: String,
    #[serde(skip)]
    pid: u32,
}

#[derive(Default, Clone)]
pub struct Calls(Arc<Mutex<Option<Call>>>);

impl Calls {
    /// App and window title of the call in progress, for a recording that starts now.
    pub fn current(&self) -> (Option<String>, Option<String>) {
        match self.0.lock().unwrap().clone() {
            Some(c) => (Some(c.app), title_of(c.pid)),
            None => (None, None),
        }
    }
}

fn exe_path(pid: u32) -> String {
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return String::new() };
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
        CloseHandle(h).ok();
        if ok { String::from_utf16_lossy(&buf[..len as usize]) } else { String::new() }
    }
}

/// Processes with an active capture session on any enabled microphone. COM must be initialised on this thread.
pub fn mic_users() -> windows::core::Result<Vec<MicUser>> {
    let mut out = vec![];
    unsafe {
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let devs = en.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)?;
        for i in 0..devs.GetCount()? {
            let mgr: IAudioSessionManager2 = devs.Item(i)?.Activate(CLSCTX_ALL, None)?;
            let sessions = mgr.GetSessionEnumerator()?;
            for j in 0..sessions.GetCount()? {
                let ctl = sessions.GetSession(j)?;
                if ctl.GetState()? != AudioSessionStateActive {
                    continue;
                }
                let ctl2: IAudioSessionControl2 = ctl.cast()?;
                let pid = ctl2.GetProcessId().unwrap_or(0);
                let session = match ctl2.GetSessionIdentifier() {
                    Ok(p) => {
                        let s = p.to_string().unwrap_or_default();
                        CoTaskMemFree(Some(p.0 as _));
                        s
                    }
                    Err(_) => String::new(),
                };
                out.push(MicUser { pid, exe: exe_path(pid), session });
            }
        }
    }
    Ok(out)
}

/// First watched keyword (in list order) found in the exe name of a process using the mic, ourselves excluded.
pub fn watched(users: &[MicUser], apps: &[String], own_pid: u32) -> Option<Call> {
    apps.iter().map(|a| a.trim().to_lowercase()).filter(|a| !a.is_empty()).find_map(|app| {
        users
            .iter()
            .filter(|u| u.pid != own_pid)
            .find(|u| {
                let name = u.exe.rsplit(['\\', '/']).next().unwrap_or("").to_lowercase();
                name.contains(&app)
            })
            .map(|u| Call { app: app.clone(), pid: u.pid })
    })
}

/// Visible, titled top-level windows of every process running this exe: the process holding the mic
/// is often not the one owning the window (Teams: two ms-teams.exe).
fn windows_of(exe: &str) -> Vec<(HWND, String)> {
    unsafe extern "system" fn each(hwnd: HWND, lp: LPARAM) -> BOOL {
        let (exe, out) = unsafe { &mut *(lp.0 as *mut (&str, Vec<(HWND, String)>)) };
        let mut owner = 0;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut owner)) };
        if unsafe { IsWindowVisible(hwnd) }.as_bool() && exe_path(owner) == *exe {
            let mut buf = [0u16; 512];
            let n = unsafe { GetWindowTextW(hwnd, &mut buf) } as usize;
            if n > 0 {
                out.push((hwnd, String::from_utf16_lossy(&buf[..n])));
            }
        }
        true.into()
    }
    if exe.is_empty() {
        return vec![];
    }
    let mut acc = (exe, Vec::new());
    unsafe { EnumWindows(Some(each), LPARAM(&mut acc as *mut _ as isize)).ok() };
    acc.1
}

/// The call window's title: the app's window in front if there is one, else its first one.
fn title_of(pid: u32) -> Option<String> {
    let wins = windows_of(&exe_path(pid));
    let front = unsafe { GetForegroundWindow() };
    let (_, t) = wins.iter().find(|(h, _)| *h == front).or(wins.first())?;
    Some(clean_title(t)).filter(|t| !t.is_empty())
}

/// Drops the app name the window adds ("… | Microsoft Teams", "… - Google Chrome").
pub fn clean_title(t: &str) -> String {
    let t: String = t.chars().filter(|c| *c != '\u{200b}').collect(); // Edge puts a zero-width space in its name
    let mut t = t.trim().to_string();
    // Teams: "Meeting | Organisation | user@mail | Microsoft Teams" → only the meeting name.
    if t.to_lowercase().ends_with("| microsoft teams") {
        return t.split(" | ").next().unwrap_or("").trim().to_string();
    }
    for suffix in [ " - Microsoft Teams", " - Google Chrome", " - Microsoft Edge", " — Mozilla Firefox",
        " - Mozilla Firefox", " - Zen Browser", " — Zen Browser", " - Zoom", " - Webex",
    ] {
        if t.to_lowercase().ends_with(&suffix.to_lowercase()) {
            t.truncate(t.len() - suffix.len());
        }
    }
    t.trim().to_string()
}

/// Polls every 2 s and emits `call` ({app} or null). Never acts on it:
/// the overlay proposes, the user decides.
pub fn start(app: AppHandle, calls: Calls) {
    std::thread::spawn(move || {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok().ok() };
        let me = std::process::id();
        loop {
            let s = get_settings(app.clone());
            let now = if s.call_detection {
                mic_users().ok().and_then(|u| watched(&u, &s.call_apps, me))
            } else {
                None
            };
            // Every tick, not only on change: a window that loads late still learns about a call in progress.
            app.emit("call", now.clone()).ok();
            *calls.0.lock().unwrap() = now;
            std::thread::sleep(Duration::from_secs(2));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(pid: u32, exe: &str) -> MicUser {
        MicUser { pid, exe: exe.into(), session: String::new() }
    }

    #[test]
    fn watched_follows_list_order_and_skips_us() {
        let apps: Vec<String> = ["teams", "chrome"].map(String::from).into();
        let users = [
            user(1, r"C:\Program Files\Google\Chrome\Application\chrome.exe"),
            user(2, r"C:\Program Files\WindowsApps\MSTeams_1\ms-teams.exe"),
            user(3, r"C:\x\audioprobe.exe"),
        ];
        assert_eq!(watched(&users, &apps, 3).unwrap().app, "teams");
        assert_eq!(watched(&users[..1], &apps, 3).unwrap().app, "chrome");
        assert!(watched(&users[2..], &["audioprobe".into()], 3).is_none());
    }

    #[test]
    fn titles_lose_the_app_name() {
        assert_eq!(clean_title("Sprint review | Microsoft Teams"), "Sprint review");
        assert_eq!(clean_title("test 4 | SeSa S.p.A | a.b@x.com | Microsoft Teams"), "test 4");
        assert_eq!(clean_title("Meet - abc-defg-hij - Microsoft\u{200b} Edge"), "Meet - abc-defg-hij");
        assert_eq!(clean_title("Zoom Meeting"), "Zoom Meeting");
    }

    /// Run during a call: `cargo test print_mic_sessions -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn print_mic_sessions() {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap() };
        for u in mic_users().unwrap() {
            println!("pid {} exe {}\n  session {}", u.pid, u.exe, u.session);
            for (_, t) in windows_of(&u.exe) {
                println!("  window: {t}");
            }
            println!("  title: {:?}", title_of(u.pid));
        }
    }
}

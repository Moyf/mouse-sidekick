use std::{
    fs,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    ptr::{null, null_mut},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::HWND,
    Graphics::Gdi::{BITMAP, DeleteObject, GetBitmapBits, GetObjectW, HBITMAP},
    UI::HiDpi::{
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForSystem, GetDpiForWindow,
        SetProcessDpiAwarenessContext,
    },
    UI::WindowsAndMessaging::*,
};

const WINDOW_CLASS: &str = "TinyHandWindowsPrototype";
const LEGACY_PREFS: &str = r#"{
  "hide_cursor":true, "size":18,
  "shortcuts":[{"id":4,"chord":"Ctrl+Alt+Esc"},{"id":6,"chord":"Ctrl+Alt+C"},{"id":1,"chord":"Ctrl+Alt+Shift+F24"}]
}"#;

#[derive(Debug, PartialEq)]
struct Bitmap {
    layout: (i32, i32, i32, u16, u16),
    bytes: Vec<u8>,
}

fn bitmap(handle: HBITMAP) -> Option<Bitmap> {
    if handle.is_null() {
        return None;
    }
    unsafe {
        let mut info: BITMAP = std::mem::zeroed();
        let info_size = std::mem::size_of::<BITMAP>() as i32;
        let success = GetObjectW(handle, info_size, (&mut info as *mut BITMAP).cast());
        let mut bytes = vec![0; (info.bmWidthBytes * info.bmHeight) as usize];
        let copied = GetBitmapBits(handle, bytes.len() as i32, bytes.as_mut_ptr().cast());
        DeleteObject(handle);
        assert_eq!(
            success, info_size,
            "could not read cursor bitmap dimensions"
        );
        assert_eq!(copied as usize, bytes.len(), "could not read cursor bitmap");
        Some(Bitmap {
            layout: (
                info.bmWidth,
                info.bmHeight,
                info.bmWidthBytes,
                info.bmPlanes,
                info.bmBitsPixel,
            ),
            bytes,
        })
    }
}

#[derive(Debug, PartialEq)]
struct Cursor {
    hotspot: (u32, u32),
    mask: Option<Bitmap>,
    color: Option<Bitmap>,
}

#[derive(Debug, PartialEq)]
struct SystemAppearance {
    system_dpi: u32,
    cursor_size: (i32, i32),
    cursors: Vec<Cursor>,
    preferences: Vec<(bool, Vec<u8>)>,
}

fn appearance() -> SystemAppearance {
    let cursors = [
        IDC_ARROW,
        IDC_IBEAM,
        IDC_CROSS,
        IDC_HAND,
        IDC_SIZENWSE,
        IDC_NO,
    ]
    .into_iter()
    .map(|id| unsafe {
        let mut info: ICONINFO = std::mem::zeroed();
        assert_ne!(GetIconInfo(LoadCursorW(null_mut(), id), &mut info), 0);
        Cursor {
            hotspot: (info.xHotspot, info.yHotspot),
            mask: bitmap(info.hbmMask),
            color: bitmap(info.hbmColor),
        }
    })
    .collect();
    let preferences = [
        r"HKCU\Control Panel\Cursors",
        r"HKCU\Software\Microsoft\Accessibility",
        r"HKCU\Software\Microsoft\Windows\CurrentVersion\Themes",
    ]
    .into_iter()
    .map(|key| {
        let query = Command::new("reg.exe")
            .args(["query", key])
            .output()
            .unwrap();
        (query.status.success(), query.stdout)
    })
    .collect();
    SystemAppearance {
        system_dpi: unsafe { GetDpiForSystem() },
        cursor_size: unsafe { (GetSystemMetrics(SM_CXCURSOR), GetSystemMetrics(SM_CYCURSOR)) },
        cursors,
        preferences,
    }
}

fn unchanged(before: &SystemAppearance, phase: &str) {
    let after = appearance();
    assert_eq!(
        before.system_dpi, after.system_dpi,
        "system DPI changed: {phase}"
    );
    assert!(
        before.cursor_size == after.cursor_size,
        "cursor size changed: {phase}"
    );
    assert!(
        before.cursors == after.cursors,
        "cursor dimensions, hotspots or images changed: {phase}"
    );
    assert!(
        before.preferences == after.preferences,
        "Windows appearance settings changed: {phase}"
    );
}

struct App(Child);

impl Drop for App {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_none() {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

fn eventually(test: impl FnMut() -> bool) {
    let mut test = test;
    let deadline = Instant::now() + Duration::from_secs(15);
    while !test() {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for Mouse Sidekick"
        );
        thread::sleep(Duration::from_millis(50));
    }
}

fn send(hwnd: HWND, msg: u32, parameter: usize) {
    assert_ne!(unsafe { PostMessageW(hwnd, msg, parameter, 0) }, 0);
}

fn check_lifecycle(exe: &Path, profile: &Path, legacy: bool) {
    let settings_dir = profile.join("TinyHandWindows");
    fs::create_dir_all(&settings_dir).unwrap();
    let settings = settings_dir.join("settings.json");
    if legacy {
        fs::write(&settings, LEGACY_PREFS).unwrap();
    }
    let class: Vec<u16> = WINDOW_CLASS.encode_utf16().chain([0]).collect();
    assert!(
        unsafe { FindWindowW(class.as_ptr(), null()) }.is_null(),
        "close any running overlay before testing"
    );
    let before = appearance();
    let mut app = App(Command::new(exe)
        .env("LOCALAPPDATA", profile)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap());
    let mut hwnd = null_mut();
    eventually(|| {
        hwnd = unsafe { FindWindowW(class.as_ptr(), null()) };
        let mut pid = 0;
        !hwnd.is_null()
            && unsafe {
                GetWindowThreadProcessId(hwnd, &mut pid);
                pid == app.0.id() && IsWindowVisible(hwnd) != 0
            }
    });
    unchanged(&before, "startup");
    assert_ne!(unsafe { GetDpiForWindow(hwnd) }, 0);
    if legacy {
        send(hwnd, WM_APP + 2, 25); // Settings
        eventually(|| fs::read_to_string(&settings).is_ok_and(|value| value != LEGACY_PREFS));
        let prefs: serde_json::Value =
            serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
        assert!(prefs.get("hide_cursor").is_none());
        assert_eq!(prefs["size"], 18);
        let shortcuts = prefs["shortcuts"].as_array().unwrap();
        assert!(shortcuts.iter().all(|s| s["enabled"] == false));
        assert!(shortcuts.iter().all(|s| s["id"] != 6));
        assert_eq!(shortcuts[0]["chord"], "Ctrl+Alt+Shift+F24");
        assert_eq!(prefs["double_shift_blocks_clicks"], false);
        unchanged(&before, "opening Settings with legacy preferences");
        send(hwnd, WM_POWERBROADCAST, PBT_APMSUSPEND as usize);
    } else {
        send(hwnd, WM_WTSSESSION_CHANGE, 7); // WTS_SESSION_LOCK
    }
    eventually(|| unsafe { IsWindowVisible(hwnd) == 0 });
    unchanged(&before, "suspending the overlay");
    send(hwnd, WM_CLOSE, 0);
    eventually(|| {
        app.0
            .try_wait()
            .unwrap()
            .is_some_and(|status| status.success())
    });
    unchanged(&before, "normal shutdown");
}

#[test]
fn overlay_does_not_reconfigure_system_cursors() {
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let exe = std::env::var_os("MOUSE_SIDEKICK_TEST_EXE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_mouse-sidekick")));
    // Reject a build with the previous mutation API before exercising it on
    // the live desktop. All observations below are read-only Win32 calls.
    let binary = fs::read(&exe).unwrap();
    assert!(
        !binary
            .windows(b"SetSystemCursor\0".len())
            .any(|bytes| bytes == b"SetSystemCursor\0")
    );
    let base = std::env::temp_dir().join(format!("mouse-sidekick-test-{}", std::process::id()));
    check_lifecycle(&exe, &base.join("default"), false);
    check_lifecycle(&exe, &base.join("legacy"), true);
    let before = appearance();
    for arg in ["--cursor-helper", "--restore-cursor"] {
        let result = Command::new(&exe).arg(arg).output().unwrap();
        assert!(!result.status.success());
    }
    unchanged(&before, "obsolete helper and restore commands");
}

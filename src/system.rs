use crate::config::Shortcut;
use std::{collections::HashSet, error::Error, ptr::null_mut};
use windows_sys::Win32::{Foundation::*, System::Registry::*, UI::Input::KeyboardAndMouse::*};

pub fn parse_chord(chord: &str) -> Result<(u32, u32), String> {
    let mut modifiers = MOD_NOREPEAT;
    let mut key = None;
    for part in chord.split('+').map(str::trim) {
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => modifiers |= MOD_CONTROL,
            "alt" => modifiers |= MOD_ALT,
            "shift" => modifiers |= MOD_SHIFT,
            "win" => modifiers |= MOD_WIN,
            "esc" | "escape" => {
                if key.replace(VK_ESCAPE as u32).is_some() {
                    return Err("Only one key per chord".into());
                }
            }
            value => {
                let code = if value.len() == 1 && value.as_bytes()[0].is_ascii_alphanumeric() {
                    value.as_bytes()[0].to_ascii_uppercase() as u32
                } else if let Some(number) = value
                    .strip_prefix('f')
                    .and_then(|v| v.parse::<u32>().ok())
                    .filter(|n| (1..=24).contains(n))
                {
                    VK_F1 as u32 + number - 1
                } else {
                    return Err(format!("Unknown shortcut key: {part}"));
                };
                if key.replace(code).is_some() {
                    return Err("Only one key per chord".into());
                }
            }
        }
    }
    if modifiers == MOD_NOREPEAT {
        return Err("Use at least one modifier to avoid accidental activation".into());
    }
    Ok((modifiers, key.ok_or("Missing shortcut key")?))
}

const SAFETY_STOP: i32 = 4;

pub struct Hotkeys {
    hwnd: HWND,
    registered: Vec<Shortcut>,
}

impl Hotkeys {
    pub fn start(hwnd: HWND, shortcuts: &[Shortcut]) -> (Self, Vec<String>) {
        let mut hotkeys = Self { hwnd, registered: Vec::new() };
        let mut skipped = Vec::new();
        for shortcut in shortcuts.iter().filter(|s| s.enabled && s.id != SAFETY_STOP) {
            if hotkeys.register(shortcut).is_err() {
                skipped.push(shortcut.chord.clone());
            }
        }
        (hotkeys, skipped)
    }

    fn register(&mut self, shortcut: &Shortcut) -> Result<(), Box<dyn Error>> {
        let (modifiers, key) = parse_chord(&shortcut.chord)?;
        if unsafe { RegisterHotKey(self.hwnd, shortcut.id, modifiers, key) } == 0 {
            return Err(format!("Shortcut unavailable: {}", shortcut.chord).into());
        }
        self.registered.push(shortcut.clone());
        Ok(())
    }

    fn release(&mut self, id: i32) {
        if let Some(index) = self.registered.iter().position(|s| s.id == id) {
            unsafe { UnregisterHotKey(self.hwnd, id) };
            self.registered.swap_remove(index);
        }
    }

    pub fn contains(&self, id: i32) -> bool {
        self.registered.iter().any(|s| s.id == id)
    }

    pub fn begin_blocking(&mut self, shortcuts: &[Shortcut]) -> Result<(), Box<dyn Error>> {
        if let Some(shortcut) = shortcuts.iter().find(|s| s.id == SAFETY_STOP && s.enabled) {
            self.register(shortcut)?;
        }
        Ok(())
    }

    pub fn end_blocking(&mut self) {
        self.release(SAFETY_STOP);
    }

    pub fn replace(&mut self, shortcuts: &[Shortcut]) -> Result<(), Box<dyn Error>> {
        let mut chords = HashSet::new();
        for shortcut in shortcuts.iter().filter(|s| s.enabled) {
            if !chords.insert(parse_chord(&shortcut.chord)?) {
                return Err("Duplicate enabled shortcut chords".into());
            }
        }
        let safety_active = self.contains(SAFETY_STOP);
        let desired: Vec<_> = shortcuts.iter()
            .filter(|s| s.enabled && (s.id != SAFETY_STOP || safety_active))
            .collect();
        let released: Vec<_> = self.registered.iter()
            .filter(|s| !desired.contains(s))
            .cloned()
            .collect();
        for shortcut in &released {
            self.release(shortcut.id);
        }
        let mut added = Vec::new();
        for shortcut in desired {
            if !self.contains(shortcut.id) {
                if let Err(error) = self.register(shortcut) {
                    for id in added {
                        self.release(id);
                    }
                    let mut failed = Vec::new();
                    for previous in &released {
                        if let Err(restore_error) = self.register(previous) {
                            failed.push(restore_error.to_string());
                        }
                    }
                    if !failed.is_empty() {
                        return Err(format!("{error}; rollback: {}", failed.join("; ")).into());
                    }
                    return Err(error);
                }
                added.push(shortcut.id);
            }
        }
        Ok(())
    }
}

impl Drop for Hotkeys {
    fn drop(&mut self) {
        for shortcut in &self.registered {
            unsafe { UnregisterHotKey(self.hwnd, shortcut.id) };
        }
    }
}

pub fn launch_at_login(enabled: bool) -> Result<(), Box<dyn Error>> {
    unsafe {
        let mut key = null_mut();
        let path = crate::wide("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
        let result = RegOpenKeyExW(HKEY_CURRENT_USER, path.as_ptr(), 0, KEY_SET_VALUE, &mut key);
        if result != 0 {
            return Err(std::io::Error::from_raw_os_error(result as i32).into());
        }
        let name = crate::wide("TinyHandWindows");
        let result = if enabled {
            let command = crate::wide(&format!("\"{}\"", std::env::current_exe()?.display()));
            RegSetValueExW(
                key,
                name.as_ptr(),
                0,
                REG_SZ,
                command.as_ptr().cast(),
                (command.len() * 2) as u32,
            )
        } else {
            let result = RegDeleteValueW(key, name.as_ptr());
            if result == 2 { 0 } else { result }
        };
        RegCloseKey(key);
        if result != 0 {
            return Err(std::io::Error::from_raw_os_error(result as i32).into());
        }
    }
    crate::config::CONFIG
        .lock()
        .unwrap()
        .as_mut()
        .unwrap()
        .launch_at_login = enabled;
    crate::config::save()
}

pub fn delete_current() -> Result<(), Box<dyn Error>> {
    delete_image(crate::STYLE.load(std::sync::atomic::Ordering::Relaxed))
}
pub fn delete_image(index: usize) -> Result<(), Box<dyn Error>> {
    use std::sync::atomic::Ordering;
    let start = crate::catalog::HANDS.len() + 1;
    if index < start {
        return Err("Built-in styles cannot be deleted".into());
    }
    let file = crate::config::CONFIG
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .custom_images
        .get(index - start)
        .ok_or("Missing custom image")?
        .file
        .clone();
    let path = crate::config::directory().join(&file);
    // A stale entry whose file is already gone must still be removable,
    // otherwise the config is wedged forever.
    if path.exists() {
        let root = crate::config::directory().join("custom").canonicalize()?;
        let full = path.canonicalize()?;
        if !full.starts_with(&root) || !full.is_file() {
            return Err("Refusing to delete outside imported custom directory".into());
        }
        unsafe {
            use windows_sys::Win32::UI::Shell::*;
            let mut from = crate::wide(&path.to_string_lossy());
            from.push(0);
            let mut operation: SHFILEOPSTRUCTW = std::mem::zeroed();
            operation.wFunc = FO_DELETE;
            operation.pFrom = from.as_ptr();
            operation.fFlags =
                (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT) as u16;
            if SHFileOperationW(&mut operation) != 0 || operation.fAnyOperationsAborted != 0 {
                return Err("Could not move imported image to Recycle Bin".into());
            }
        }
    }
    let mut guard = crate::config::CONFIG.lock().unwrap();
    let prefs = guard.as_mut().unwrap();
    prefs.custom_images.remove(index - start);
    remap_after_delete(&mut prefs.favorites, index);
    let selected = crate::STYLE.load(Ordering::Relaxed);
    crate::STYLE.store(
        if selected == index {
            crate::catalog::default_style()
        } else if selected > index {
            selected - 1
        } else {
            selected
        },
        Ordering::Relaxed,
    );
    drop(guard);
    crate::config::save()
}

fn remap_after_delete(favorites: &mut Vec<usize>, deleted: usize) {
    favorites.retain(|i| *i != deleted);
    for i in favorites {
        if *i > deleted {
            *i -= 1;
        }
    }
}
/// A borderless foreground window covering its whole monitor means an
/// exclusive/borderless-fullscreen game or an F11 browser: pause the overlay.
pub fn fullscreen_foreground() -> bool {
    use windows_sys::Win32::{
        Foundation::{HWND, RECT},
        Graphics::Gdi::{
            GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
        },
        System::Threading::GetCurrentProcessId,
        UI::WindowsAndMessaging::{
            GetClassNameW, GetForegroundWindow, GetWindowLongW, GetWindowRect,
            GetWindowThreadProcessId, GWL_STYLE, IsWindowVisible, WS_CAPTION,
        },
    };
    unsafe {
        let hwnd: HWND = GetForegroundWindow();
        if hwnd.is_null() {
            return false;
        }
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == GetCurrentProcessId() {
            return false;
        }
        let mut class = [0u16; 64];
        let len = GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32);
        let name = String::from_utf16_lossy(&class[..len.max(0) as usize]);
        if matches!(
            name.as_str(),
            "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "#32768"
        ) {
            return false;
        }
        if IsWindowVisible(hwnd) == 0 {
            return false;
        }
        // Maximized ordinary windows keep WS_CAPTION (hidden but styled);
        // borderless fullscreen does not.
        if GetWindowLongW(hwnd, GWL_STYLE) as u32 & WS_CAPTION != 0 {
            return false;
        }
        let mut rect: RECT = std::mem::zeroed();
        if GetWindowRect(hwnd, &mut rect) == 0 {
            return false;
        }
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut info) == 0 {
            return false;
        }
        rect.left <= info.rcMonitor.left
            && rect.top <= info.rcMonitor.top
            && rect.right >= info.rcMonitor.right
            && rect.bottom >= info.rcMonitor.bottom
    }
}

/// Windows-safe display name: no path separators or forbidden characters,
/// no trailing dots/spaces, bounded length, never a reserved DOS device name.
pub fn sanitize_name(raw: &str) -> Result<String, Box<dyn Error>> {
    let cleaned: String = raw
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' | '.' => ' ',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    let name = cleaned.trim().trim_end_matches(['.', ' ']).trim().to_string();
    if name.is_empty() || name.chars().count() > 60 {
        return Err("Name must be 1-60 visible characters".into());
    }
    const RESERVED: [&str; 22] = [
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7",
        "COM8", "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    if RESERVED.contains(&name.to_uppercase().as_str()) {
        return Err("Name conflicts with a reserved device name".into());
    }
    Ok(name)
}

/// Rename an imported pointer: display name plus the on-disk copy, keeping
/// the original extension and avoiding collisions inside custom/.
pub fn rename_image(index: usize, raw: &str) -> Result<(), Box<dyn Error>> {
    let name = sanitize_name(raw)?;
    let start = crate::catalog::HANDS.len() + 1;
    if index < start {
        return Err("Built-in styles cannot be renamed".into());
    }
    let base = crate::config::directory();
    let mut guard = crate::config::CONFIG.lock().unwrap();
    let prefs = guard.as_mut().unwrap();
    let record = prefs
        .custom_images
        .get_mut(index - start)
        .ok_or("Missing custom image")?;
    let old_path = base.join(&record.file);
    if old_path.exists() {
        let extension = old_path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("png")
            .to_ascii_lowercase();
        let stem: String = name.chars().take(40).collect();
        let mut candidate = format!("custom/{stem}.{extension}");
        let mut attempt = 2;
        while attempt < 99 {
            let target = base.join(&candidate);
            let same_file = std::fs::canonicalize(&target)
                .ok()
                .and_then(|t| old_path.canonicalize().ok().map(|o| t == o))
                .unwrap_or(false);
            if !target.exists() || same_file {
                break;
            }
            candidate = format!("custom/{stem}-{attempt}.{extension}");
            attempt += 1;
        }
        let target = base.join(&candidate);
        if target != old_path {
            std::fs::rename(&old_path, &target)?;
            record.file = candidate;
        }
    }
    record.name = name;
    drop(guard);
    crate::config::save()
}

pub fn move_favorite(up: bool) -> Result<(), Box<dyn Error>> {
    let current = crate::STYLE.load(std::sync::atomic::Ordering::Relaxed);
    let mut guard = crate::config::CONFIG.lock().unwrap();
    let favorites = &mut guard.as_mut().unwrap().favorites;
    if let Some(index) = favorites.iter().position(|i| *i == current) {
        let target = if up {
            index.saturating_sub(1)
        } else {
            (index + 1).min(favorites.len() - 1)
        };
        favorites.swap(index, target);
    }
    drop(guard);
    crate::config::save()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotkeys_reserve_only_enabled_chords_and_rollback_conflicts() {
        let chord = |id, chord: &str, enabled| Shortcut { id, chord: chord.into(), enabled };
        let free = chord(1, "Ctrl+Alt+Shift+F23", false);
        let conflicting = chord(1, "Ctrl+Alt+Shift+F22", true);
        let safety = chord(SAFETY_STOP, "Ctrl+Alt+Shift+F21", true);
        let (mut hotkeys, skipped) = Hotkeys::start(null_mut(), &[free.clone(), safety.clone()]);
        assert!(skipped.is_empty());

        let (mut other, skipped) = Hotkeys::start(null_mut(), &[
            chord(50, &free.chord, true),
            chord(51, &conflicting.chord, true),
            chord(52, &safety.chord, true),
        ]);
        assert!(skipped.is_empty(), "disabled and idle safety chords remain free");
        assert!(hotkeys.begin_blocking(&[safety.clone()]).is_err());
        other.release(52);
        hotkeys.begin_blocking(&[safety]).unwrap();
        assert!(hotkeys.contains(SAFETY_STOP));
        hotkeys.end_blocking();
        assert!(!hotkeys.contains(SAFETY_STOP));

        other.release(50);
        hotkeys.replace(&[chord(1, &free.chord, true)]).unwrap();
        assert!(hotkeys.replace(&[conflicting]).is_err());
        assert!(hotkeys.contains(1));
        assert!(other.register(&chord(50, &free.chord, true)).is_err());
        hotkeys.replace(&[free.clone()]).unwrap();
        assert!(!hotkeys.contains(1));
        other.register(&chord(50, &free.chord, true)).unwrap();
    }
    #[test]
    fn shortcut_parser_requires_modifier_and_one_key() {
        assert_eq!(
            parse_chord("Ctrl+Alt+Esc").unwrap(),
            (MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, VK_ESCAPE as u32)
        );
        assert!(parse_chord("Esc").is_err());
        assert!(parse_chord("Ctrl+A+B").is_err());
        assert!(parse_chord("Shift+F12").is_ok());
    }
    #[test]
    fn renamed_files_stay_windows_safe() {
        assert_eq!(
            sanitize_name("My hand <v2>: cool?").unwrap(),
            "My hand  v2   cool"
        );
        assert_eq!(sanitize_name("  spaced. ").unwrap(), "spaced");
        assert_eq!(sanitize_name("我的小手").unwrap(), "我的小手");
        assert!(sanitize_name("   ").is_err());
        assert!(sanitize_name("..").is_err());
        assert!(sanitize_name("con").is_err());
        assert!(sanitize_name(&"x".repeat(61)).is_err());
        assert_eq!(sanitize_name(&"x".repeat(60)).unwrap(), "x".repeat(60));
    }
    #[test]
    fn deleted_custom_index_remaps_favorites() {
        let mut values = vec![1, 37, 38, 39];
        remap_after_delete(&mut values, 38);
        assert_eq!(values, vec![1, 37, 38]);
    }
}

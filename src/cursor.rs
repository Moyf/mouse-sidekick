//! The helper owns original cursor copies and restores them when its stdin pipe
//! closes, including when the GUI process is terminated rather than unwound.
use std::{
    error::Error,
    io::{BufRead, BufReader, Write},
    os::windows::process::CommandExt,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    ptr::null_mut,
};
use windows_sys::Win32::{
    Graphics::Gdi::*, System::Threading::CREATE_NO_WINDOW, UI::WindowsAndMessaging::*,
};

pub fn fingerprint() -> Result<u64, Box<dyn Error>> {
    use std::hash::{Hash, Hasher};
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    unsafe {
        let mut info: ICONINFO = std::mem::zeroed();
        let cursor = LoadCursorW(null_mut(), 32512usize as *const u16);
        if GetIconInfo(cursor, &mut info) == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        for bitmap in [info.hbmMask, info.hbmColor] {
            if bitmap.is_null() {
                continue;
            }
            let mut object: BITMAP = std::mem::zeroed();
            GetObjectW(
                bitmap,
                std::mem::size_of::<BITMAP>() as i32,
                (&mut object as *mut BITMAP).cast(),
            );
            let size = (object.bmWidthBytes * object.bmHeight) as usize;
            let mut bytes = vec![0u8; size];
            GetBitmapBits(bitmap, size as i32, bytes.as_mut_ptr().cast());
            bytes.hash(&mut hash);
            DeleteObject(bitmap);
        }
    }
    Ok(hash.finish())
}

pub fn self_test(crash: bool) -> Result<(), Box<dyn Error>> {
    let before = fingerprint()?;
    let mut guard = CursorGuard::start();
    guard.set_hidden(true)?;
    if fingerprint()? == before {
        return Err("Cursor pixels did not change".into());
    }
    if crash {
        std::process::exit(0);
    }
    guard.set_hidden(false)?;
    if fingerprint()? != before {
        return Err("Original cursor was not restored exactly".into());
    }
    println!("PASS: helper hid system cursor and restored original cursor pixels exactly.");
    Ok(())
}

const IDS: [u32; 14] = [
    32512, 32513, 32514, 32515, 32516, 32642, 32643, 32644, 32645, 32646, 32648, 32649, 32650,
    32651,
];

pub fn restore_scheme() -> bool {
    unsafe { SystemParametersInfoW(SPI_SETCURSORS, 0, null_mut(), 0) != 0 }
}

struct Originals(Vec<(u32, HCURSOR)>);
impl Originals {
    fn capture() -> Result<Self, Box<dyn Error>> {
        let mut originals = Self(Vec::new());
        for id in IDS {
            unsafe {
                let shared = LoadCursorW(null_mut(), id as usize as *const u16);
                let copy = CopyIcon(shared);
                if copy.is_null() {
                    return Err(std::io::Error::last_os_error().into());
                }
                originals.0.push((id, copy));
            }
        }
        Ok(originals)
    }
    fn show(&self) -> bool {
        let mut ok = true;
        for &(id, original) in &self.0 {
            unsafe {
                let copy = CopyIcon(original);
                if copy.is_null() {
                    ok = false;
                    continue;
                }
                // SetSystemCursor takes ownership of copy, not the backup.
                if SetSystemCursor(copy, id) == 0 {
                    DestroyCursor(copy);
                    ok = false;
                }
            }
        }
        if !ok {
            restore_scheme();
        }
        ok
    }
    fn hide(&self) -> bool {
        let and_mask = [255u8; 128];
        let xor_mask = [0u8; 128];
        for &(id, _) in &self.0 {
            unsafe {
                let blank = CreateCursor(
                    null_mut(),
                    0,
                    0,
                    32,
                    32,
                    and_mask.as_ptr().cast(),
                    xor_mask.as_ptr().cast(),
                );
                if blank.is_null() {
                    self.show();
                    return false;
                }
                if SetSystemCursor(blank, id) == 0 {
                    DestroyCursor(blank);
                    self.show();
                    return false;
                }
            }
        }
        true
    }
}
impl Drop for Originals {
    fn drop(&mut self) {
        self.show();
        for &(_, cursor) in &self.0 {
            unsafe {
                DestroyCursor(cursor);
            }
        }
    }
}

pub fn helper() -> Result<(), Box<dyn Error>> {
    let originals = Originals::capture()?;
    writeln!(std::io::stdout(), "ready")?;
    std::io::stdout().flush()?;
    for line in std::io::stdin().lock().lines() {
        let line = line?;
        let ok = match line.as_str() {
            "hide" => originals.hide(),
            "show" => originals.show(),
            "quit" => break,
            _ => false,
        };
        writeln!(std::io::stdout(), "{}", if ok { "ok" } else { "error" })?;
        std::io::stdout().flush()?;
    }
    // Drop restores on normal quit, broken pipe, and EOF after parent crash.
    Ok(())
}

pub struct CursorGuard {
    child: Option<Child>,
    input: Option<ChildStdin>,
    output: Option<BufReader<ChildStdout>>,
    hidden: bool,
}
impl CursorGuard {
    /// Start the restore helper. When it cannot be started (spawn failure,
    /// missing console pipes) the guard degrades to a no-op that keeps the
    /// system cursor visible — cursor hiding is optional, so this must not
    /// abort startup.
    pub fn start() -> Self {
        match Self::spawn() {
            Ok(guard) => guard,
            Err(error) => {
                println!("Cursor hiding unavailable ({error}); system cursor stays visible");
                let _ = restore_scheme();
                Self::disabled()
            }
        }
    }
    fn disabled() -> Self {
        Self {
            child: None,
            input: None,
            output: None,
            hidden: false,
        }
    }
    fn spawn() -> Result<Self, Box<dyn Error>> {
        let mut child = Command::new(std::env::current_exe()?)
            .arg("--cursor-helper")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()?;
        let input = child.stdin.take().ok_or("Missing helper stdin")?;
        let output = BufReader::new(child.stdout.take().ok_or("Missing helper stdout")?);
        let mut guard = Self {
            child: Some(child),
            input: Some(input),
            output: Some(output),
            hidden: false,
        };
        let mut ready = String::new();
        guard
            .output
            .as_mut()
            .ok_or("Missing helper stdout")?
            .read_line(&mut ready)?;
        if ready.trim() != "ready" {
            return Err("Cursor restore helper failed to start".into());
        }
        Ok(guard)
    }
    pub fn set_hidden(&mut self, hidden: bool) -> Result<(), Box<dyn Error>> {
        if self.hidden == hidden {
            return Ok(());
        }
        if self.child.is_none() {
            // Disabled guard: hiding is unavailable, showing is a no-op.
            if hidden {
                return Err("Cursor hiding unavailable".into());
            }
            self.hidden = false;
            return Ok(());
        }
        let input = self.input.as_mut().ok_or("Helper stopped")?;
        writeln!(input, "{}", if hidden { "hide" } else { "show" })?;
        input.flush()?;
        let mut response = String::new();
        self.output
            .as_mut()
            .ok_or("Helper stopped")?
            .read_line(&mut response)?;
        if response.trim() != "ok" {
            restore_scheme();
            self.hidden = false;
            return Err("Cursor helper failed; restored Windows cursor scheme".into());
        }
        self.hidden = hidden;
        Ok(())
    }
}
impl Drop for CursorGuard {
    fn drop(&mut self) {
        if self.set_hidden(false).is_err() {
            restore_scheme();
        }
        if let Some(mut input) = self.input.take() {
            let _ = writeln!(input, "quit");
        }
        if let Some(mut child) = self.child.take() {
            let _ = child.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_guard_hides_is_error_and_shows_is_noop() {
        // The degraded guard (helper unavailable) must refuse to hide the
        // cursor — staying visible is the safe side — while show requests
        // succeed so the loop never dead-ends.
        let mut guard = CursorGuard::disabled();
        assert!(guard.set_hidden(true).is_err());
        assert!(!guard.hidden);
        guard.set_hidden(false).unwrap();
        assert!(!guard.hidden);
    }
}

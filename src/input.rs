use std::{
    error::Error,
    ptr::{null, null_mut},
    sync::mpsc,
    thread::{self, JoinHandle},
};
use windows_sys::Win32::{
    System::{LibraryLoader::GetModuleHandleW, Threading::GetCurrentThreadId},
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

unsafe extern "system" fn keyboard_hook(code: i32, wp: usize, lp: isize) -> isize {
    unsafe {
        if code == HC_ACTION as i32 && crate::ACTIVE.load(std::sync::atomic::Ordering::Relaxed) {
            let info = &*(lp as *const KBDLLHOOKSTRUCT);
            let down = matches!(wp as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
            let up = matches!(wp as u32, WM_KEYUP | WM_SYSKEYUP);
            if info.vkCode == VK_LMENU as u32 || info.vkCode == VK_RMENU as u32 {
                if down {
                    crate::TEMP_PASS.store(true, std::sync::atomic::Ordering::Relaxed);
                }
                if up {
                    crate::TEMP_PASS.store(false, std::sync::atomic::Ordering::Relaxed);
                }
            }
            if info.vkCode == VK_LSHIFT as u32 || info.vkCode == VK_RSHIFT as u32 {
                // State is confined to this dedicated hook thread.
                SHIFT_STATE.with(|state| {
                    let mut state = state.borrow_mut();
                    state.key(down, up, std::time::Instant::now());
                });
            } else if down {
                SHIFT_STATE.with(|state| state.borrow_mut().cancel());
            }
        }
        CallNextHookEx(std::ptr::null_mut(), code, wp, lp)
    }
}

#[derive(Default)]
struct ShiftState {
    pressed: Option<std::time::Instant>,
    last: Option<std::time::Instant>,
    interrupted: bool,
}
impl ShiftState {
    fn cancel(&mut self) {
        self.interrupted = true;
        self.last = None;
    }
    fn key(&mut self, down: bool, up: bool, now: std::time::Instant) {
        if down && self.pressed.is_none() {
            self.pressed = Some(now);
            self.interrupted = false;
        }
        if up && let Some(start) = self.pressed.take() {
            if !self.interrupted && now.duration_since(start).as_millis() < 300 {
                if self
                    .last
                    .is_some_and(|last| now.duration_since(last).as_millis() < 350)
                {
                    crate::BLOCK.fetch_xor(true, std::sync::atomic::Ordering::Relaxed);
                    self.last = None;
                } else {
                    self.last = Some(now);
                }
            } else {
                self.last = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn double_shift_toggles_but_shift_typing_does_not() {
        use std::sync::atomic::Ordering;
        crate::BLOCK.store(false, Ordering::Relaxed);
        let now = std::time::Instant::now();
        let mut state = ShiftState::default();
        state.key(true, false, now);
        state.key(false, true, now + std::time::Duration::from_millis(50));
        state.key(true, false, now + std::time::Duration::from_millis(150));
        state.key(false, true, now + std::time::Duration::from_millis(200));
        assert!(crate::BLOCK.load(Ordering::Relaxed));
        state.key(true, false, now + std::time::Duration::from_millis(250));
        state.cancel();
        state.key(false, true, now + std::time::Duration::from_millis(300));
        assert!(crate::BLOCK.load(Ordering::Relaxed));
        crate::BLOCK.store(false, Ordering::Relaxed);
    }
}
thread_local! { static SHIFT_STATE: std::cell::RefCell<ShiftState> = std::cell::RefCell::new(ShiftState::default()); }

/// Windows delivers WH_MOUSE_LL callbacks on the installing thread. Never put
/// rendering, audio, or helper IPC on this thread: it delays global mouse input.
pub struct InputThread {
    id: u32,
    thread: Option<JoinHandle<()>>,
}
impl InputThread {
    pub fn start() -> Result<Self, Box<dyn Error>> {
        let (send, receive) = mpsc::sync_channel(1);
        let thread = thread::Builder::new()
            .name("Mouse Sidekick mouse input".into())
            .spawn(move || unsafe {
                let mut msg: MSG = std::mem::zeroed();
                PeekMessageW(&mut msg, null_mut(), 0, 0, PM_NOREMOVE);
                let hook = SetWindowsHookExW(
                    WH_MOUSE_LL,
                    Some(crate::mouse_hook),
                    GetModuleHandleW(null()),
                    0,
                );
                if hook.is_null() {
                    let _ = send.send(Err(std::io::Error::last_os_error()));
                    return;
                }
                let keyboard = SetWindowsHookExW(
                    WH_KEYBOARD_LL,
                    Some(keyboard_hook),
                    GetModuleHandleW(null()),
                    0,
                );
                if keyboard.is_null() {
                    UnhookWindowsHookEx(hook);
                    let _ = send.send(Err(std::io::Error::last_os_error()));
                    return;
                }
                if send.send(Ok(GetCurrentThreadId())).is_err() {
                    UnhookWindowsHookEx(hook);
                    UnhookWindowsHookEx(keyboard);
                    return;
                }
                while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                UnhookWindowsHookEx(hook);
                UnhookWindowsHookEx(keyboard);
            })?;
        let id = receive.recv()??;
        Ok(Self {
            id,
            thread: Some(thread),
        })
    }
}
impl Drop for InputThread {
    fn drop(&mut self) {
        unsafe {
            PostThreadMessageW(self.id, WM_QUIT, 0, 0);
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

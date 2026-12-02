use std::{
    error::Error,
    ptr::{null, null_mut},
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::Instant,
};
use windows_sys::Win32::{
    Foundation::HWND,
    System::{LibraryLoader::GetModuleHandleW, Threading::GetCurrentThreadId},
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

pub const SHIFT_TOGGLE: u32 = WM_APP + 4;
pub const BLOCK_STOPPED: u32 = WM_APP + 5;
static SHIFT_MODE: AtomicUsize = AtomicUsize::new(0);

pub fn set_shift_enabled(enabled: bool) {
    let bit = usize::from(enabled);
    let _ = SHIFT_MODE.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |mode| {
        ((mode & 1) != bit).then_some(mode.wrapping_add(2) & !1 | bit)
    });
}

pub fn accepts_shift_event(mode: usize) -> bool {
    mode & 1 != 0 && SHIFT_MODE.load(Ordering::Relaxed) == mode
}

unsafe extern "system" fn keyboard_hook(code: i32, wp: usize, lp: isize) -> isize {
    unsafe {
        if code == HC_ACTION as i32 {
            let info = &*(lp as *const KBDLLHOOKSTRUCT);
            let down = matches!(wp as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
            let up = matches!(wp as u32, WM_KEYUP | WM_SYSKEYUP);
            let physical = info.flags & (LLKHF_INJECTED | LLKHF_LOWER_IL_INJECTED) == 0;
            if physical
                && down
                && info.vkCode == VK_ESCAPE as u32
                && crate::BLOCK.swap(false, Ordering::Relaxed)
            {
                INPUT_WINDOW.with(|window| PostMessageW(window.get(), BLOCK_STOPPED, 0, 0));
            }
            if info.vkCode == VK_LMENU as u32 || info.vkCode == VK_RMENU as u32 {
                if down {
                    crate::TEMP_PASS.store(true, Ordering::Relaxed);
                }
                if up {
                    crate::TEMP_PASS.store(false, Ordering::Relaxed);
                }
            }
            let available = physical && crate::can_block_clicks();
            let mode = if available {
                SHIFT_MODE.load(Ordering::Relaxed)
            } else {
                0
            };
            let shift = info.vkCode == VK_LSHIFT as u32 || info.vkCode == VK_RSHIFT as u32;
            if SHIFT_STATE.with(|state| {
                state
                    .borrow_mut()
                    .key(mode, shift, down, up, Instant::now())
            }) {
                INPUT_WINDOW.with(|window| PostMessageW(window.get(), SHIFT_TOGGLE, mode, 0));
            }
        }
        CallNextHookEx(std::ptr::null_mut(), code, wp, lp)
    }
}

#[derive(Default)]
struct ShiftState {
    mode: usize,
    pressed: Option<std::time::Instant>,
    last: Option<std::time::Instant>,
    interrupted: bool,
}
impl ShiftState {
    fn key(&mut self, mode: usize, shift: bool, down: bool, up: bool, now: Instant) -> bool {
        if mode != self.mode {
            *self = Self {
                mode,
                ..Self::default()
            };
        }
        if mode & 1 == 0 {
            return false;
        }
        if !shift {
            if down {
                self.interrupted = true;
                self.last = None;
            }
            return false;
        }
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
                    self.last = None;
                    return true;
                } else {
                    self.last = Some(now);
                }
            } else {
                self.last = None;
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    #[test]
    fn double_shift_requires_opt_in_and_resets_after_disable() {
        let now = std::time::Instant::now();
        let mut state = ShiftState::default();
        let mut tap = |mode, at| {
            state.key(mode, true, true, false, now + Duration::from_millis(at));
            state.key(
                mode,
                true,
                false,
                true,
                now + Duration::from_millis(at + 40),
            )
        };
        assert!(!tap(0, 0));
        assert!(!tap(0, 100));
        assert!(!tap(3, 200));
        assert!(!tap(7, 300)); // A different enabled generation after disable/re-enable.
        assert!(tap(7, 400));
    }

    #[test]
    fn shift_typing_is_not_a_toggle() {
        let now = Instant::now();
        let mut state = ShiftState::default();
        state.key(3, true, true, false, now);
        state.key(3, false, true, false, now + Duration::from_millis(10));
        assert!(!state.key(3, true, false, true, now + Duration::from_millis(20)));
        state.key(3, true, true, false, now + Duration::from_millis(30));
        assert!(!state.key(3, true, false, true, now + Duration::from_millis(40)));
    }
}
thread_local! {
    static SHIFT_STATE: std::cell::RefCell<ShiftState> = std::cell::RefCell::new(ShiftState::default());
    static INPUT_WINDOW: std::cell::Cell<HWND> = const { std::cell::Cell::new(null_mut()) };
}

/// Windows delivers WH_MOUSE_LL callbacks on the installing thread. Never put
/// rendering, audio, or helper IPC on this thread: it delays global mouse input.
pub struct InputThread {
    id: u32,
    thread: Option<JoinHandle<()>>,
}
impl InputThread {
    pub fn start(hwnd: HWND) -> Result<Self, Box<dyn Error>> {
        let (send, receive) = mpsc::sync_channel(1);
        let hwnd = hwnd as usize;
        let thread = thread::Builder::new()
            .name("Mouse Sidekick mouse input".into())
            .spawn(move || unsafe {
                INPUT_WINDOW.with(|window| window.set(hwnd as HWND));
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

use crate::wide;
use std::{
    error::Error,
    ptr::{null, null_mut},
    sync::Mutex,
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Controls::{DRAWITEMSTRUCT, ODS_FOCUS, ODS_SELECTED},
        WindowsAndMessaging::*,
    },
};

static BOUNDS: Mutex<Option<RECT>> = Mutex::new(None);
// Hallmark · component: native toolbar · theme: compact charcoal
// Pre-emit critique: Philosophy 4, Hierarchy 4, Execution 4, Specificity 4, Restraint 5, Variety 4.
const PAPER: u32 = 0x002a2524;
const SURFACE: u32 = 0x003a3432;
const ACCENT: u32 = 0x00966355;
const INK: u32 = 0x00f4efed;
const BORDER: u32 = 0x0058504d;
const FONT: &str = "Segoe UI";
const ITEMS: [(usize, &str, i32, i32); 12] = [
    (9, "<", 8, 30),
    (28, "Pointer", 38, 138),
    (10, ">", 176, 30),
    (12, "☆", 212, 34),
    (2, "Pass", 252, 76),
    (22, "L: thock", 334, 104),
    (23, "R: inherit", 438, 104),
    (24, "30%", 548, 54),
    (5, "♪", 608, 34),
    (25, "Settings", 648, 76),
    (11, "—", 730, 30),
    (7, "Hide", 766, 54),
];
pub fn contains(p: POINT) -> bool {
    BOUNDS
        .try_lock()
        .map(|r| {
            r.is_some_and(|r| p.x >= r.left && p.x < r.right && p.y >= r.top && p.y < r.bottom)
        })
        .unwrap_or(false)
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_MOUSEACTIVATE => MA_NOACTIVATE as isize,
            WM_COMMAND => {
                let owner = GetWindow(hwnd, GW_OWNER);
                let id = wp & 0xffff;
                if id == 2 {
                    PostMessageW(owner, crate::input::BLOCK_STOPPED, 0, 0);
                } else {
                    PostMessageW(owner, crate::tray::COMMAND, id, 0);
                }
                0
            }
            WM_CONTEXTMENU => {
                let owner = GetWindow(hwnd, GW_OWNER);
                PostMessageW(owner, crate::tray::COMMAND, 21, 0);
                0
            }
            WM_DRAWITEM => {
                let draw = &*(lp as *const DRAWITEMSTRUCT);
                let font = SendMessageW(draw.hwndItem, WM_GETFONT, 0, 0) as HFONT;
                let old_font = if font.is_null() {
                    null_mut()
                } else {
                    SelectObject(draw.hDC, font)
                };
                let selected = draw.itemState & ODS_SELECTED != 0;
                let brush = CreateSolidBrush(if selected { ACCENT } else { SURFACE });
                FillRect(draw.hDC, &draw.rcItem, brush);
                DeleteObject(brush);
                let pen = CreatePen(PS_SOLID, 1, BORDER);
                let old = SelectObject(draw.hDC, pen);
                let hollow = SelectObject(draw.hDC, GetStockObject(HOLLOW_BRUSH));
                RoundRect(
                    draw.hDC,
                    draw.rcItem.left,
                    draw.rcItem.top,
                    draw.rcItem.right,
                    draw.rcItem.bottom,
                    8,
                    8,
                );
                SelectObject(draw.hDC, hollow);
                SelectObject(draw.hDC, old);
                DeleteObject(pen);
                let mut text = [0u16; 128];
                let len = GetWindowTextW(draw.hwndItem, text.as_mut_ptr(), text.len() as i32);
                SetTextColor(draw.hDC, INK);
                SetBkMode(draw.hDC, TRANSPARENT as i32);
                let mut rect = draw.rcItem;
                rect.left += 5;
                rect.right -= 5;
                if draw.CtlID == 20 {
                    let icon = GetPropW(hwnd, wide("pointer-thumb").as_ptr()) as HICON;
                    if !icon.is_null() {
                        let side = (rect.bottom - rect.top - 4).max(16);
                        DrawIconEx(
                            draw.hDC,
                            rect.left,
                            rect.top + 2,
                            icon,
                            side,
                            side,
                            0,
                            null_mut(),
                            DI_NORMAL,
                        );
                        rect.left += side + 4;
                    }
                }
                let font = SendMessageW(draw.hwndItem, WM_GETFONT, 0, 0) as HFONT;
                if !font.is_null() {
                    SelectObject(draw.hDC, font);
                }
                DrawTextW(
                    draw.hDC,
                    text.as_ptr(),
                    len,
                    &mut rect,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                );
                if draw.itemState & ODS_FOCUS != 0 {
                    DrawFocusRect(draw.hDC, &draw.rcItem);
                }
                if !old_font.is_null() {
                    SelectObject(draw.hDC, old_font);
                }
                1
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

pub struct Toolbar {
    hwnd: HWND,
    buttons: Vec<HWND>,
    font: HFONT,
    icon: HICON,
    rect: RECT,
    visible: bool,
    state: std::cell::RefCell<String>,
}
impl Toolbar {
    /// Create the bottom toolbar. Window creation must not abort the whole
    /// pointer on failure (desktop-heap exhaustion, session weirdness): a
    /// degraded toolbar keeps null handles and every subsequent call no-ops
    /// through the OS silently.
    pub fn new(owner: HWND) -> Self {
        unsafe {
            let class = wide("TinyHandToolbar");
            let instance = GetModuleHandleW(null());
            let wc = WNDCLASSW {
                lpfnWndProc: Some(proc),
                hInstance: instance,
                lpszClassName: class.as_ptr(),
                hbrBackground: CreateSolidBrush(PAPER),
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                ..std::mem::zeroed()
            };
            RegisterClassW(&wc);
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                class.as_ptr(),
                wide("Mouse Sidekick toolbar").as_ptr(),
                WS_POPUP | WS_BORDER,
                0,
                0,
                832,
                52,
                owner,
                null_mut(),
                instance,
                null(),
            );
            if hwnd.is_null() {
                println!("Toolbar window unavailable; continuing without it");
                return Self {
                    hwnd: null_mut(),
                    buttons: ITEMS.iter().map(|_| null_mut()).collect(),
                    font: null_mut(),
                    icon: null_mut(),
                    rect: std::mem::zeroed(),
                    visible: false,
                    state: std::cell::RefCell::new(String::new()),
                };
            }
            let mut buttons = Vec::new();
            let font = CreateFontW(
                -15,
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                DEFAULT_CHARSET as u32,
                0,
                0,
                CLEARTYPE_QUALITY as u32,
                0,
                wide(FONT).as_ptr(),
            );
            for (id, label, x, width) in ITEMS {
                let button = CreateWindowExW(
                    WS_EX_NOACTIVATE,
                    wide("BUTTON").as_ptr(),
                    wide(label).as_ptr(),
                    WS_CHILD | WS_VISIBLE | BS_OWNERDRAW as u32,
                    x,
                    10,
                    width,
                    32,
                    hwnd,
                    id as HMENU,
                    instance,
                    null(),
                );
                SendMessageW(button, WM_SETFONT, font as usize, 1);
                buttons.push(button);
            }
            Self {
                hwnd,
                buttons,
                font,
                icon: null_mut(),
                rect: std::mem::zeroed(),
                visible: false,
                state: std::cell::RefCell::new(String::new()),
            }
        }
    }
    pub fn set_icon(&mut self, image: &tiny_skia::Pixmap) -> Result<(), Box<dyn Error>> {
        unsafe {
            if self.hwnd.is_null() {
                return Ok(());
            }
            let icon = crate::tray::make_icon(image)?;
            SetPropW(self.hwnd, wide("pointer-thumb").as_ptr(), icon);
            if !self.icon.is_null() {
                DestroyIcon(self.icon);
            }
            self.icon = icon;
            InvalidateRect(self.buttons[1], null(), 1);
        }
        Ok(())
    }
    pub fn place(&mut self, work: RECT, visible: bool) {
        unsafe {
            let scale =
                crate::windows_dpi(self.hwnd).min((work.right - work.left - 16) as f32 / 832.0);
            let width = (832.0 * scale) as i32;
            let height = (52.0 * scale) as i32;
            let rect = RECT {
                left: work.left + (work.right - work.left - width) / 2,
                top: work.bottom - height - (12.0 * scale) as i32,
                right: work.left + (work.right - work.left + width) / 2,
                bottom: work.bottom - (12.0 * scale) as i32,
            };
            if self.rect.left != rect.left
                || self.rect.top != rect.top
                || self.rect.right != rect.right
            {
                SetWindowPos(
                    self.hwnd,
                    HWND_TOPMOST,
                    rect.left,
                    rect.top,
                    width,
                    height,
                    SWP_NOACTIVATE,
                );
                for (i, button) in self.buttons.iter().enumerate() {
                    SetWindowPos(
                        *button,
                        null_mut(),
                        (ITEMS[i].2 as f32 * scale) as i32,
                        (10.0 * scale) as i32,
                        (ITEMS[i].3 as f32 * scale) as i32,
                        (32.0 * scale) as i32,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
                self.rect = rect;
                let new_font = CreateFontW(
                    -(15.0 * scale) as i32,
                    0,
                    0,
                    0,
                    400,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET as u32,
                    0,
                    0,
                    CLEARTYPE_QUALITY as u32,
                    0,
                    wide(FONT).as_ptr(),
                );
                if !new_font.is_null() {
                    for button in &self.buttons {
                        SendMessageW(*button, WM_SETFONT, new_font as usize, 1);
                    }
                    DeleteObject(self.font);
                    self.font = new_font;
                }
            }
            if self.visible != visible {
                ShowWindow(self.hwnd, if visible { SW_SHOWNOACTIVATE } else { SW_HIDE });
                self.visible = visible;
            }
            if let Ok(mut bounds) = BOUNDS.lock() {
                *bounds = if visible { Some(rect) } else { None };
            }
        }
    }
    pub fn update(&self) {
        use std::sync::atomic::Ordering;
        let labels = [
            (
                1,
                crate::catalog::style_name(crate::STYLE.load(Ordering::Relaxed)),
            ),
            (
                3,
                if crate::config::favorites().contains(&crate::STYLE.load(Ordering::Relaxed)) {
                    "★".into()
                } else {
                    "☆".into()
                },
            ),
            (
                4,
                crate::lang::s(
                    if crate::BLOCK.load(Ordering::Relaxed) {
                        "Stop"
                    } else {
                        "Pass"
                    },
                    if crate::BLOCK.load(Ordering::Relaxed) {
                        "停止拦截"
                    } else {
                        "穿透"
                    },
                ),
            ),
            (
                5,
                crate::lang::s(
                    format!(
                        "L: {}",
                        crate::catalog::sound_name(crate::SOUND_INDEX.load(Ordering::Relaxed))
                    ),
                    format!(
                        "左：{}",
                        crate::catalog::sound_name(crate::SOUND_INDEX.load(Ordering::Relaxed))
                    ),
                ),
            ),
            (
                6,
                if crate::RIGHT_SOUND.load(Ordering::Relaxed) == usize::MAX {
                    crate::lang::s("R: inherit", "右：跟随左键")
                } else {
                    crate::lang::s(
                        format!(
                            "R: {}",
                            crate::catalog::sound_name(crate::RIGHT_SOUND.load(Ordering::Relaxed))
                        ),
                        format!(
                            "右：{}",
                            crate::catalog::sound_name(crate::RIGHT_SOUND.load(Ordering::Relaxed))
                        ),
                    )
                },
            ),
            (7, format!("{}%", crate::VOLUME.load(Ordering::Relaxed))),
            (
                8,
                crate::lang::s(
                    if crate::SOUND.load(Ordering::Relaxed) {
                        "♪"
                    } else {
                        "Mute"
                    },
                    if crate::SOUND.load(Ordering::Relaxed) {
                        "♪"
                    } else {
                        "静音"
                    },
                ),
            ),
            (9, crate::lang::s("Settings", "设置")),
            (11, crate::lang::s("Hide", "隐藏")),
        ];
        let state = format!("{labels:?}{}", crate::lang::current());
        if *self.state.borrow() == state {
            return;
        }
        unsafe {
            for (index, text) in labels {
                SetWindowTextW(self.buttons[index], wide(&text).as_ptr());
                InvalidateRect(self.buttons[index], null(), 1);
            }
        }
        *self.state.borrow_mut() = state;
    }
}
impl Drop for Toolbar {
    fn drop(&mut self) {
        if let Ok(mut bounds) = BOUNDS.lock() {
            *bounds = None;
        }
        unsafe {
            DestroyWindow(self.hwnd);
            DeleteObject(self.font);
            if !self.icon.is_null() {
                DestroyIcon(self.icon);
            }
        }
    }
}

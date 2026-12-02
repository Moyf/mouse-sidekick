use crate::{ACTIVE, BLOCK, HIDE_CURSOR, SOUND, SUSPENDED, wide};
use std::sync::Mutex;
use std::sync::atomic::Ordering;
use std::{
    error::Error,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    UI::{Shell::*, WindowsAndMessaging::*},
};

pub const CALLBACK: u32 = WM_APP + 1;
pub const COMMAND: u32 = WM_APP + 2;
pub const CANCEL_MENU: u32 = WM_APP + 3;
static MENU_OWNER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// A no-activate overlay is not a conventional menu owner. Explicitly cancel
/// its modal menu on outside button-down, while leaving the click untouched.
pub fn cancel_on_outside_click(point: POINT) {
    let owner = MENU_OWNER.load(Ordering::Relaxed);
    if owner == 0 {
        return;
    }
    unsafe {
        // A reasserted topmost pointer can cover a menu visually; hit-testing
        // that pointer must not make a real menu click look like an outside click.
        let class = wide("#32768");
        let mut after = null_mut();
        let mut native_menu = false;
        loop {
            let window = FindWindowExW(null_mut(), after, class.as_ptr(), null());
            if window.is_null() {
                break;
            }
            let mut rect: RECT = std::mem::zeroed();
            if IsWindowVisible(window) != 0
                && GetWindowRect(window, &mut rect) != 0
                && point.x >= rect.left
                && point.x < rect.right
                && point.y >= rect.top
                && point.y < rect.bottom
            {
                native_menu = true;
                break;
            }
            after = window;
        }
        if !native_menu {
            PostMessageW(owner as HWND, CANCEL_MENU, 0, 0);
        }
    }
}
static TASKBARS: Mutex<Vec<RECT>> = Mutex::new(Vec::new());

pub struct Tray {
    hwnd: HWND,
    icon: HICON,
    pub restart_message: u32,
}
impl Tray {
    pub fn set_icon(&mut self, hand: &tiny_skia::Pixmap) -> Result<(), Box<dyn Error>> {
        let icon = unsafe { make_icon(hand)? };
        let old = self.icon;
        self.icon = icon;
        self.update();
        unsafe {
            DestroyIcon(old);
        }
        Ok(())
    }
    pub fn new(hwnd: HWND, hand: &tiny_skia::Pixmap) -> Result<Self, Box<dyn Error>> {
        unsafe {
            let icon = make_icon(hand)?;
            let tray = Self {
                hwnd,
                icon,
                restart_message: RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()),
            };
            // At login the taskbar may not exist yet, and Explorer can be
            // restarting; retry for a few seconds before giving up. Giving
            // up is non-fatal: Shell_NotifyIconW calls below simply fail
            // and the next TaskbarCreated message re-adds the icon.
            for attempt in 0..5 {
                if Shell_NotifyIconW(NIM_ADD, &tray.data()) != 0 {
                    break;
                }
                if attempt < 4 {
                    std::thread::sleep(std::time::Duration::from_millis(750));
                } else {
                    println!("Notification-area icon unavailable for now; will retry on taskbar recreation");
                }
            }
            Ok(tray)
        }
    }
    fn data(&self) -> NOTIFYICONDATAW {
        let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        data.hWnd = self.hwnd;
        data.uID = 1;
        data.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
        data.hIcon = self.icon;
        data.uCallbackMessage = CALLBACK;
        let tip = wide(&format!(
            "TinyHand | {} | {} | sound {} | cursor {}",
            if ACTIVE.load(Ordering::Relaxed) {
                "ON"
            } else {
                "OFF"
            },
            if BLOCK.load(Ordering::Relaxed) {
                "block"
            } else {
                "pass-through"
            },
            if SOUND.load(Ordering::Relaxed) {
                "on"
            } else {
                "off"
            },
            if HIDE_CURSOR.load(Ordering::Relaxed) {
                "hidden"
            } else {
                "visible"
            }
        ));
        let count = tip.len().min(data.szTip.len() - 1);
        data.szTip[..count].copy_from_slice(&tip[..count]);
        data
    }
    /// (Re-)add the icon after the taskbar was recreated. Failures are
    /// non-fatal: the next TaskbarCreated message retries automatically.
    pub fn add(&self) {
        unsafe {
            if Shell_NotifyIconW(NIM_ADD, &self.data()) == 0 {
                println!("Could not re-add the notification-area icon; will retry");
            }
        }
    }
    pub fn update(&self) {
        unsafe {
            Shell_NotifyIconW(NIM_MODIFY, &self.data());
        }
    }
    /// Balloon tip above the notification-area icon, for non-fatal startup
    /// notices (e.g. hotkeys owned by another program).
    pub fn notify(&self, title: &str, message: &str) {
        unsafe {
            let mut data: NOTIFYICONDATAW = std::mem::zeroed();
            data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            data.hWnd = self.hwnd;
            data.uID = 1;
            data.uFlags = NIF_INFO;
            let title = wide(title);
            let count = title.len().min(data.szInfoTitle.len() - 1);
            data.szInfoTitle[..count].copy_from_slice(&title[..count]);
            let message = wide(message);
            let count = message.len().min(data.szInfo.len() - 1);
            data.szInfo[..count].copy_from_slice(&message[..count]);
            data.dwInfoFlags = NIIF_WARNING;
            Shell_NotifyIconW(NIM_MODIFY, &data);
        }
    }
    pub fn menu_section(&self, section: usize) -> u32 {
        // Toolbar buttons ask for a dedicated submenu (styles / favorites /
        // sounds / right-click sound / volume); anything else falls back to
        // the full tray menu.
        if !matches!(section, 20..=24) {
            return self.quick_menu();
        }
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return 0;
            }
            for (id, text, checked) in [
                (
                    1,
                    crate::lang::s("Show hand  (Ctrl+Alt+H)", "显示小手  (Ctrl+Alt+H)"),
                    ACTIVE.load(Ordering::Relaxed),
                ),
                (
                    2,
                    crate::lang::s("Block clicks  (Ctrl+Alt+B)", "拦截点击  (Ctrl+Alt+B)"),
                    BLOCK.load(Ordering::Relaxed),
                ),
                (
                    5,
                    crate::lang::s("Tap sound  (Ctrl+Alt+S)", "敲击音效  (Ctrl+Alt+S)"),
                    SOUND.load(Ordering::Relaxed),
                ),
                (
                    11,
                    crate::lang::s("Show toolbar  (Ctrl+Alt+T)", "显示工具栏  (Ctrl+Alt+T)"),
                    crate::SHOW_TOOLBAR.load(Ordering::Relaxed),
                ),
                (
                    6,
                    crate::lang::s(
                        "Hide system cursor  (Ctrl+Alt+C)",
                        "隐藏系统鼠标  (Ctrl+Alt+C)",
                    ),
                    HIDE_CURSOR.load(Ordering::Relaxed),
                ),
            ] {
                AppendMenuW(
                    menu,
                    MF_STRING | if checked { MF_CHECKED } else { 0 },
                    id,
                    wide(&text).as_ptr(),
                );
            }
            let styles = CreatePopupMenu();
            AppendMenuW(
                menu,
                MF_STRING,
                25,
                wide(&crate::lang::s("Settings...", "设置...")).as_ptr(),
            );
            AppendMenuW(
                menu,
                MF_STRING,
                20,
                wide(&crate::lang::s(
                    "Styles — thumbnail gallery...",
                    "样式 — 缩略图画廊...",
                ))
                .as_ptr(),
            );
            AppendMenuW(
                menu,
                MF_STRING,
                21,
                wide(&crate::lang::s(
                    "Favorites — reorder...",
                    "收藏 — 排序...",
                ))
                .as_ptr(),
            );
            AppendMenuW(
                menu,
                MF_STRING,
                33,
                wide(&crate::lang::s(
                    "Edit custom pointer hotspot / rod...",
                    "编辑自定义贴图热点 / 杆子...",
                ))
                .as_ptr(),
            );
            AppendMenuW(
                menu,
                MF_STRING,
                34,
                wide(&crate::lang::s(
                    "Delete current custom pointer...",
                    "删除当前自定义贴图...",
                ))
                .as_ptr(),
            );
            AppendMenuW(
                menu,
                MF_STRING
                    | if crate::ALWAYS_ON_TOP.load(Ordering::Relaxed) {
                        MF_CHECKED
                    } else {
                        0
                    },
                17,
                wide(&crate::lang::s("Always on top", "始终置顶")).as_ptr(),
            );
            if crate::ALWAYS_ON_TOP.load(Ordering::Relaxed) {
                AppendMenuW(
                    menu,
                    MF_STRING
                        | if crate::AGGRESSIVE_TOPMOST.load(Ordering::Relaxed) {
                            MF_CHECKED
                        } else {
                            0
                        },
                    36,
                    wide(&crate::lang::s(
                        "Aggressive re-top every 100 ms",
                        "强力置顶(每 100 ms)",
                    ))
                    .as_ptr(),
                );
            }
            for index in 0..crate::catalog::style_count() {
                AppendMenuW(
                    styles,
                    MF_STRING
                        | if crate::STYLE.load(Ordering::Relaxed) == index {
                            MF_CHECKED
                        } else {
                            0
                        },
                    1000 + index,
                    wide(&crate::catalog::style_name(index)).as_ptr(),
                );
            }
            AppendMenuW(
                menu,
                MF_POPUP,
                styles as usize,
                wide(&crate::lang::s("Pointer style", "指针样式")).as_ptr(),
            );
            let sounds = CreatePopupMenu();
            for index in 0..crate::catalog::sound_count() {
                AppendMenuW(
                    sounds,
                    MF_STRING
                        | if crate::SOUND_INDEX.load(Ordering::Relaxed) == index {
                            MF_CHECKED
                        } else {
                            0
                        },
                    2000 + index,
                    wide(&crate::catalog::sound_name(index)).as_ptr(),
                );
            }
            AppendMenuW(
                menu,
                MF_POPUP,
                sounds as usize,
                wide(&crate::lang::s("Tap sound choice", "敲击音效选择")).as_ptr(),
            );
            let favorites = CreatePopupMenu();
            for index in crate::config::favorites() {
                AppendMenuW(
                    favorites,
                    MF_STRING,
                    1000 + index,
                    wide(&crate::catalog::style_name(index)).as_ptr(),
                );
            }
            AppendMenuW(
                favorites,
                MF_STRING,
                12,
                wide(&crate::lang::s(
                    "Favorite / unfavorite current",
                    "收藏 / 取消收藏当前样式",
                ))
                .as_ptr(),
            );
            AppendMenuW(
                menu,
                MF_POPUP,
                favorites as usize,
                wide(&crate::lang::s("Favorites", "收藏")).as_ptr(),
            );
            let right = CreatePopupMenu();
            AppendMenuW(
                right,
                MF_STRING
                    | if crate::RIGHT_SOUND.load(Ordering::Relaxed) == usize::MAX {
                        MF_CHECKED
                    } else {
                        0
                    },
                399,
                wide(&crate::lang::s("Inherit left sound", "跟随左键音效")).as_ptr(),
            );
            for index in 0..crate::catalog::sound_count() {
                AppendMenuW(
                    right,
                    MF_STRING
                        | if crate::RIGHT_SOUND.load(Ordering::Relaxed) == index {
                            MF_CHECKED
                        } else {
                            0
                        },
                    3000 + index,
                    wide(&crate::catalog::sound_name(index)).as_ptr(),
                );
            }
            AppendMenuW(
                menu,
                MF_POPUP,
                right as usize,
                wide(&crate::lang::s("Right-click sound", "右键音效")).as_ptr(),
            );
            let size = CreatePopupMenu();
            for percent in 8..=20 {
                AppendMenuW(
                    size,
                    MF_STRING
                        | if crate::POINTER_SIZE.load(Ordering::Relaxed) == percent {
                            MF_CHECKED
                        } else {
                            0
                        },
                    500 + (percent - 8) as usize,
                    wide(&crate::lang::s(
                        format!("{percent}% of screen height"),
                        format!("屏幕高度的 {percent}%"),
                    ))
                    .as_ptr(),
                );
            }
            AppendMenuW(
                menu,
                MF_POPUP,
                size as usize,
                wide(&crate::lang::s("Pointer size", "指针大小")).as_ptr(),
            );
            AppendMenuW(
                menu,
                MF_STRING
                    | if crate::SHADOW.load(Ordering::Relaxed) {
                        MF_CHECKED
                    } else {
                        0
                    },
                15,
                wide(&crate::lang::s("Hand shadow", "手部阴影")).as_ptr(),
            );
            AppendMenuW(
                menu,
                MF_STRING,
                13,
                wide(&crate::lang::s(
                    "Import custom pointer image...",
                    "导入自定义贴图...",
                ))
                .as_ptr(),
            );
            AppendMenuW(
                menu,
                MF_STRING,
                14,
                wide(&crate::lang::s(
                    "Import custom sound audio...",
                    "导入自定义音效...",
                ))
                .as_ptr(),
            );
            AppendMenuW(
                menu,
                MF_STRING,
                16,
                wide(&crate::lang::s("Open configuration folder", "打开配置文件夹")).as_ptr(),
            );
            let volume = CreatePopupMenu();
            for index in 0..=10 {
                AppendMenuW(
                    volume,
                    MF_STRING
                        | if crate::VOLUME.load(Ordering::Relaxed) == index * 10 {
                            MF_CHECKED
                        } else {
                            0
                        },
                    300 + index as usize,
                    wide(&format!("{}%", index * 10)).as_ptr(),
                );
            }
            AppendMenuW(
                menu,
                MF_POPUP,
                volume as usize,
                wide(&crate::lang::s("Volume (default 30%)", "音量(默认 30%)")).as_ptr(),
            );
            let language = CreatePopupMenu();
            AppendMenuW(
                language,
                MF_STRING
                    | if crate::lang::current() == crate::lang::EN {
                        MF_CHECKED
                    } else {
                        0
                    },
                4300,
                wide("English").as_ptr(),
            );
            AppendMenuW(
                language,
                MF_STRING
                    | if crate::lang::current() == crate::lang::ZH {
                        MF_CHECKED
                    } else {
                        0
                    },
                4301,
                wide("中文").as_ptr(),
            );
            AppendMenuW(
                menu,
                MF_POPUP,
                language as usize,
                wide(&crate::lang::s("Language", "语言")).as_ptr(),
            );
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
            AppendMenuW(
                menu,
                MF_STRING,
                7,
                wide(&crate::lang::s(
                    "Restore cursor + stop presentation  (Ctrl+Alt+Esc)",
                    "恢复鼠标 + 停止演示  (Ctrl+Alt+Esc)",
                ))
                .as_ptr(),
            );
            AppendMenuW(
                menu,
                MF_STRING,
                3,
                wide(&crate::lang::s("Exit  (Ctrl+Alt+Q)", "退出  (Ctrl+Alt+Q)")).as_ptr(),
            );
            // Dedicated toolbar choices use their actual submenu directly.
            let popup = match section {
                20 => styles,
                21 => favorites,
                22 => sounds,
                23 => right,
                24 => volume,
                _ => menu,
            };
            let mut point: POINT = std::mem::zeroed();
            GetCursorPos(&mut point);
            SUSPENDED.store(true, Ordering::Relaxed);
            MENU_OWNER.store(self.hwnd as usize, Ordering::Relaxed);
            SetForegroundWindow(self.hwnd);
            let command = TrackPopupMenuEx(
                popup,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
                point.x,
                point.y,
                self.hwnd,
                null(),
            ) as u32;
            PostMessageW(self.hwnd, WM_NULL, 0, 0);
            MENU_OWNER.store(0, Ordering::Relaxed);
            SUSPENDED.store(false, Ordering::Relaxed);
            DestroyMenu(menu);
            command
        }
    }
    fn quick_menu(&self) -> u32 {
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return 0;
            }
            let shortcuts = crate::config::CONFIG
                .lock()
                .unwrap()
                .as_ref()
                .map(|p| p.shortcuts.clone())
                .unwrap_or_default();
            for (id, label, checked) in [
                (
                    1,
                    crate::lang::s("Show pointer", "显示指针"),
                    ACTIVE.load(Ordering::Relaxed),
                ),
                (
                    2,
                    crate::lang::s("Block clicks", "拦截点击"),
                    BLOCK.load(Ordering::Relaxed),
                ),
                (
                    5,
                    crate::lang::s("Tap sound", "敲击音效"),
                    SOUND.load(Ordering::Relaxed),
                ),
                (
                    11,
                    crate::lang::s("Show toolbar", "显示工具栏"),
                    crate::SHOW_TOOLBAR.load(Ordering::Relaxed),
                ),
            ] {
                let chord = shortcuts
                    .iter()
                    .find(|s| s.id == id)
                    .map(|s| format!("\t{}", s.chord))
                    .unwrap_or_default();
                AppendMenuW(
                    menu,
                    MF_STRING | if checked { MF_CHECKED } else { 0 },
                    id as usize,
                    wide(&format!("{label}{chord}")).as_ptr(),
                );
            }
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
            for (id, label) in [
                (20, crate::lang::s("Styles…", "样式…")),
                (21, crate::lang::s("Favorites…", "收藏…")),
                (25, crate::lang::s("Settings…", "设置…")),
            ] {
                AppendMenuW(menu, MF_STRING, id, wide(&label).as_ptr());
            }
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
            AppendMenuW(
                menu,
                MF_STRING,
                7,
                wide(&crate::lang::s("Restore cursor + stop", "恢复鼠标 + 停止")).as_ptr(),
            );
            AppendMenuW(
                menu,
                MF_STRING,
                3,
                wide(&crate::lang::s("Exit", "退出")).as_ptr(),
            );
            let mut point: POINT = std::mem::zeroed();
            GetCursorPos(&mut point);
            SUSPENDED.store(true, Ordering::Relaxed);
            MENU_OWNER.store(self.hwnd as usize, Ordering::Relaxed);
            SetForegroundWindow(self.hwnd);
            let command = TrackPopupMenuEx(
                menu,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
                point.x,
                point.y,
                self.hwnd,
                null(),
            ) as u32;
            PostMessageW(self.hwnd, WM_NULL, 0, 0);
            MENU_OWNER.store(0, Ordering::Relaxed);
            SUSPENDED.store(false, Ordering::Relaxed);
            DestroyMenu(menu);
            command
        }
    }
}
impl Drop for Tray {
    fn drop(&mut self) {
        unsafe {
            Shell_NotifyIconW(NIM_DELETE, &self.data());
            DestroyIcon(self.icon);
        }
    }
}

pub(crate) unsafe fn make_icon(hand: &tiny_skia::Pixmap) -> Result<HICON, Box<dyn Error>> {
    unsafe { make_icon_size(hand, 32) }
}
pub(crate) unsafe fn make_icon_size(
    hand: &tiny_skia::Pixmap,
    size: u32,
) -> Result<HICON, Box<dyn Error>> {
    use tiny_skia::{FilterQuality, Pixmap, PixmapPaint, Transform};
    let mut image = Pixmap::new(size, size).ok_or("Icon allocation failed")?;
    // Remove transparent source margins before fitting the hand into the icon.
    let mut bounds = (hand.width(), hand.height(), 0, 0);
    for y in 0..hand.height() {
        for x in 0..hand.width() {
            if hand.data()[((y * hand.width() + x) * 4 + 3) as usize] > 16 {
                bounds.0 = bounds.0.min(x);
                bounds.1 = bounds.1.min(y);
                bounds.2 = bounds.2.max(x);
                bounds.3 = bounds.3.max(y);
            }
        }
    }
    let crop = tiny_skia::IntRect::from_xywh(
        bounds.0 as i32,
        bounds.1 as i32,
        bounds.2 - bounds.0 + 1,
        bounds.3 - bounds.1 + 1,
    )
    .ok_or("Empty tray image")?;
    let cropped = hand.clone_rect(crop).ok_or("Tray crop failed")?;
    let hand = &cropped;
    let scale = (size - 1) as f32 / hand.width().max(hand.height()) as f32;
    let transform = Transform::from_row(
        scale,
        0.0,
        0.0,
        scale,
        (size as f32 - hand.width() as f32 * scale) / 2.0,
        (size as f32 - hand.height() as f32 * scale) / 2.0,
    );
    image.draw_pixmap(
        0,
        0,
        hand.as_ref(),
        &PixmapPaint {
            quality: FilterQuality::Bicubic,
            ..Default::default()
        },
        transform,
        None,
    );
    for p in image.data_mut().chunks_exact_mut(4) {
        p.swap(0, 2);
    }
    unsafe {
        let mut info: BITMAPINFO = std::mem::zeroed();
        info.bmiHeader = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size as i32,
            biHeight: -(size as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..std::mem::zeroed()
        };
        let mut bits = null_mut();
        let color = CreateDIBSection(null_mut(), &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if color.is_null() {
            return Err("Tray icon bitmap failed".into());
        }
        std::ptr::copy_nonoverlapping(image.data().as_ptr(), bits.cast::<u8>(), image.data().len());
        let mask_bytes = vec![0u8; (size.div_ceil(32) * 4 * size) as usize];
        let mask = CreateBitmap(size as i32, size as i32, 1, 1, mask_bytes.as_ptr().cast());
        let icon_info = ICONINFO {
            fIcon: 1,
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask,
            hbmColor: color,
        };
        let icon = CreateIconIndirect(&icon_info);
        DeleteObject(color);
        DeleteObject(mask);
        if icon.is_null() {
            return Err("Tray icon creation failed".into());
        }
        Ok(icon)
    }
}

/// Allow taskbar/tray interaction even when presentation blocks desktop clicks.
pub fn over_taskbar(point: POINT) -> bool {
    TASKBARS
        .try_lock()
        .map(|rects| {
            rects.iter().any(|r| {
                point.x >= r.left && point.x < r.right && point.y >= r.top && point.y < r.bottom
            })
        })
        .unwrap_or(false)
}

pub fn refresh_taskbars() {
    let mut rects = Vec::new();
    unsafe {
        for name in ["Shell_TrayWnd", "Shell_SecondaryTrayWnd"] {
            let class = wide(name);
            let mut after = null_mut();
            loop {
                let hwnd = FindWindowExW(null_mut(), after, class.as_ptr(), null());
                if hwnd.is_null() {
                    break;
                }
                let mut rect: RECT = std::mem::zeroed();
                if GetWindowRect(hwnd, &mut rect) != 0 {
                    rects.push(rect);
                }
                after = hwnd;
            }
        }
    }
    if let Ok(mut cached) = TASKBARS.lock() {
        *cached = rects;
    }
}

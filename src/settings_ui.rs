use crate::{
    config::Preferences,
    lang,
    ui_host::{Reply, Request},
};
use eframe::egui::{self, Color32, RichText, Vec2};
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Write},
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};

/// Built-in CJK UI fonts (Windows). The list only surfaces fonts that exist
/// on the machine.
const FONT_CHOICES: &[(&str, &str)] = &[
    ("微软雅黑", "C:/Windows/Fonts/msyh.ttc"),
    ("等线", "C:/Windows/Fonts/Deng.ttf"),
    ("黑体", "C:/Windows/Fonts/simhei.ttf"),
    ("宋体", "C:/Windows/Fonts/simsun.ttc"),
];

/// Load the chosen CJK font and put it first in both families so the whole
/// UI (Latin and CJK alike) renders with it; missing files fall back to
/// the egui defaults untouched.
fn apply_font(ctx: &egui::Context, font_name: &str) {
    let path = FONT_CHOICES
        .iter()
        .find(|(n, _)| *n == font_name)
        .map(|(_, p)| *p)
        .unwrap_or("C:/Windows/Fonts/msyh.ttc");
    let Ok(bytes) = std::fs::read(path) else {
        return;
    };
    let mut fonts = egui::FontDefinitions::default();
    fonts
        .font_data
        .insert("cjk".into(), egui::FontData::from_owned(bytes).into());
    if let Some(family) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
        family.insert(0, "cjk".into());
    }
    if let Some(family) = fonts.families.get_mut(&egui::FontFamily::Monospace) {
        family.push("cjk".into());
    }
    ctx.set_fonts(fonts);
}

/// Chinese-friendly text sizes: dense CJK glyphs read better a notch or two
/// larger than the Latin-centric egui defaults.
fn apply_text_scale(style: &mut egui::Style) {
    style.text_styles = [
        (
            egui::TextStyle::Heading,
            egui::FontId::proportional(20.0),
        ),
        (egui::TextStyle::Body, egui::FontId::proportional(14.5)),
        (egui::TextStyle::Button, egui::FontId::proportional(14.5)),
        (egui::TextStyle::Small, egui::FontId::proportional(11.5)),
        (egui::TextStyle::Monospace, egui::FontId::monospace(13.0)),
    ]
    .into();
}

/// What the pending request is: replies to Apply-like requests carry the
/// authoritative preferences (the UI must adopt them), while replies to
/// fire-and-forget commands (preview sounds) must not — adopting them would
/// discard unsaved edits the user just made.
#[derive(Clone, Copy, PartialEq)]
enum PendingKind {
    AdoptPrefs,
    KeepLocal,
}

pub fn run(section: usize) -> Result<(), Box<dyn std::error::Error>> {
    let prefs = crate::config::initialize()?;
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([940.0, 700.0])
            .with_min_inner_size([700.0, 520.0]),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    eframe::run_native(
        &lang::s("Mouse Sidekick · Settings", "鼠标小跟班 · 设置"),
        options,
        Box::new(move |cc| Ok(Box::new(App::new(cc, prefs, section)))),
    )?;
    Ok(())
}

struct App {
    prefs: Preferences,
    page: usize,
    favorites_only: bool,
    search: String,
    textures: HashMap<usize, egui::TextureHandle>,
    replies: Receiver<Option<Reply>>,
    error: Option<String>,
    notice: String,
    pending: Option<PendingKind>,
    confirm: Option<usize>,
    delete_target: Option<usize>,
    rename_target: Option<usize>,
    rename_text: String,
    pointer_dirty: Option<Instant>,
    editor_dirty: Option<Instant>,
    sounds_dirty: Option<Instant>,
    drag: Option<usize>,
    anchor_mode: bool,
}
impl App {
    fn new(cc: &eframe::CreationContext<'_>, prefs: Preferences, section: usize) -> Self {
        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = Color32::from_rgb(29, 30, 34);
        visuals.window_fill = Color32::from_rgb(34, 35, 40);
        visuals.selection.bg_fill = Color32::from_rgb(105, 79, 162);
        visuals.widgets.inactive.bg_fill = Color32::from_rgb(44, 46, 53);
        cc.egui_ctx.set_visuals(visuals);
        apply_font(&cc.egui_ctx, &prefs.font);
        let mut style = (*cc.egui_ctx.style()).clone();
        style.spacing.item_spacing = Vec2::new(12.0, 10.0);
        style.spacing.button_padding = Vec2::new(12.0, 8.0);
        apply_text_scale(&mut style);
        cc.egui_ctx.set_style(style);
        let (send, replies) = mpsc::channel();
        let ctx = cc.egui_ctx.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(std::io::stdin())
                .lines()
                .map_while(Result::ok)
            {
                if let Ok(reply) = serde_json::from_str(&line) {
                    let _ = send.send(Some(reply));
                    ctx.request_repaint();
                }
            }
            let _ = send.send(None);
            ctx.request_repaint();
        });
        Self {
            prefs,
            page: if section == 20 || section == 21 {
                1
            } else if section == 33 {
                4
            } else {
                0
            },
            favorites_only: section == 21,
            search: String::new(),
            textures: HashMap::new(),
            replies,
            error: None,
            notice: String::new(),
            pending: None,
            confirm: None,
            delete_target: None,
            rename_target: None,
            rename_text: String::new(),
            pointer_dirty: None,
            editor_dirty: None,
            sounds_dirty: None,
            drag: None,
            anchor_mode: false,
        }
    }
    fn send(&mut self, request: Request) {
        if self.pending.is_some() {
            return;
        }
        let kind = match request {
            Request::Command(_) => PendingKind::KeepLocal,
            _ => PendingKind::AdoptPrefs,
        };
        let result = serde_json::to_string(&request)
            .map_err(|e| e.to_string())
            .and_then(|json| {
                let mut stdout = std::io::stdout().lock();
                writeln!(stdout, "{json}")
                    .and_then(|_| stdout.flush())
                    .map_err(|e| e.to_string())
            });
        match result {
            Ok(()) => {
                self.pending = Some(kind);
                self.error = None;
            }
            Err(error) => self.error = Some(error),
        }
    }
    fn texture(&mut self, ctx: &egui::Context, index: usize) -> Option<egui::TextureHandle> {
        if let Some(texture) = self.textures.get(&index) {
            return Some(texture.clone());
        }
        let image = if index == crate::catalog::HANDS.len() {
            let (mut image, _) =
                crate::laser_render(windows_sys::Win32::Foundation::POINT { x: 0, y: 0 }, 0.0)?;
            for pixel in image.data_mut().chunks_exact_mut(4) {
                pixel.swap(0, 2);
            }
            image
        } else {
            let asset = crate::Asset::load_style(index).ok()?;
            asset.preview_pixmap().clone()
        };
        let color = egui::ColorImage::from_rgba_premultiplied(
            [image.width() as usize, image.height() as usize],
            image.data(),
        );
        let texture = ctx.load_texture(
            format!("pointer-{index}"),
            color,
            egui::TextureOptions::LINEAR,
        );
        self.textures.insert(index, texture.clone());
        Some(texture)
    }
    fn heading(ui: &mut egui::Ui, title: &str, subtitle: &str) {
        ui.heading(RichText::new(title).size(27.0));
        ui.label(RichText::new(subtitle).color(Color32::from_gray(160)));
        ui.add_space(14.0);
    }
    fn pointer(&mut self, ui: &mut egui::Ui) {
        Self::heading(
            ui,
            &lang::s("Pointer", "指针"),
            &lang::s(
                "Tune the hand without changing your desktop cursor scheme.",
                "调整小手样式，不影响系统鼠标方案。",
            ),
        );
        // Pointer edits apply live: any changed field schedules an Apply.
        let before = (
            self.prefs.size,
            self.prefs.shadow,
            self.prefs.shadow_strength,
            self.prefs.shadow_softness,
            self.prefs.shadow_distance,
            self.prefs.always_on_top,
            self.prefs.aggressive_topmost,
            self.prefs.toolbar,
            self.prefs.settings_transparent,
            self.prefs.settings_opacity,
        );
        ui.horizontal(|ui| {
            if let Some(texture) = self.texture(ui.ctx(), self.prefs.style) {
                ui.add(egui::Image::new(&texture).fit_to_exact_size(Vec2::new(180.0, 200.0)));
            }
            ui.vertical(|ui| {
                ui.label(RichText::new(crate::catalog::style_name(self.prefs.style)).size(20.0));
                ui.add(
                    egui::Slider::new(&mut self.prefs.size, 8..=20)
                        .text(lang::s("Size · % of screen height", "大小 · 屏幕高度百分比")),
                );
                ui.checkbox(
                    &mut self.prefs.shadow,
                    lang::s("Dynamic lift shadow", "动态抬起阴影"),
                );
                ui.add_enabled_ui(self.prefs.shadow, |ui| {
                    ui.add(
                        egui::Slider::new(&mut self.prefs.shadow_strength, 0..=70)
                            .text(lang::s("Shadow opacity %", "阴影不透明度 %")),
                    );
                    ui.add(
                        egui::Slider::new(&mut self.prefs.shadow_softness, 1..=12)
                            .text(lang::s("Softness · px", "柔化 · 像素")),
                    );
                    ui.add(
                        egui::Slider::new(&mut self.prefs.shadow_distance, 0..=20)
                            .text(lang::s("Lift distance · px", "抬起距离 · 像素")),
                    );
                    if ui
                        .button(lang::s(
                            "Original-inspired defaults",
                            "还原推荐默认值",
                        ))
                        .clicked()
                    {
                        self.prefs.shadow_strength = 26;
                        self.prefs.shadow_softness = 8;
                        self.prefs.shadow_distance = 12;
                    }
                });
                ui.checkbox(
                    &mut self.prefs.always_on_top,
                    lang::s("Always on top", "始终置顶"),
                );
                ui.add_enabled_ui(self.prefs.always_on_top, |ui| {
                    ui.checkbox(
                        &mut self.prefs.aggressive_topmost,
                        lang::s(
                            "Re-top every 100 ms (covers menus, taskbar)",
                            "强力置顶(每 100ms 都刷新置顶，用来盖过菜单等)",
                        ),
                    );
                });
                ui.checkbox(
                    &mut self.prefs.settings_transparent,
                    lang::s(
                        "Semi-transparent while Settings is open",
                        "设置窗口打开时指针半透明",
                    ),
                );
                if self.prefs.settings_transparent {
                    ui.add(
                        egui::Slider::new(&mut self.prefs.settings_opacity, 20..=90).text(lang::s(
                            "Pointer opacity while previewing · %",
                            "预览时指针不透明度 · %",
                        )),
                    );
                }
                ui.checkbox(
                    &mut self.prefs.toolbar,
                    lang::s("Show bottom toolbar", "显示底部工具栏"),
                );
            });
        });
        ui.add_space(20.0);
        if before
            != (
                self.prefs.size,
                self.prefs.shadow,
                self.prefs.shadow_strength,
                self.prefs.shadow_softness,
                self.prefs.shadow_distance,
                self.prefs.always_on_top,
                self.prefs.aggressive_topmost,
                self.prefs.toolbar,
                self.prefs.settings_transparent,
                self.prefs.settings_opacity,
            )
        {
            self.pointer_dirty = Some(Instant::now());
        }
        if ui
            .button(lang::s(
                "Stop presentation",
                "停止演示",
            ))
            .clicked()
        {
            self.send(Request::Command(7));
        }
    }
    fn styles(&mut self, ui: &mut egui::Ui) {
        Self::heading(
            ui,
            &lang::s("Styles", "样式"),
            &lang::s(
                "Choose a thumbnail. Favorites can be dragged into your preferred order.",
                "点击缩略图选择。收藏可拖拽排序。",
            ),
        );
        ui.horizontal(|ui| {
            ui.checkbox(
                &mut self.favorites_only,
                lang::s("Favorites only", "只看收藏"),
            );
            ui.text_edit_singleline(&mut self.search);
        });
        let indices: Vec<_> = if self.favorites_only {
            self.prefs.favorites.clone()
        } else {
            (0..crate::catalog::style_count()).collect()
        };
        let indices: Vec<_> = indices
            .into_iter()
            .filter(|i| {
                crate::catalog::style_name(*i)
                    .to_lowercase()
                    .contains(&self.search.to_lowercase())
            })
            .collect();
        let columns = (ui.available_width() / 150.0).floor().max(1.0) as usize;
        egui::ScrollArea::vertical().show(ui, |ui| {
            egui::Grid::new("styles-grid")
                .spacing(Vec2::new(12.0, 14.0))
                .show(ui, |ui| {
                    for (position, index) in indices.into_iter().enumerate() {
                        ui.vertical(|ui| {
                            let texture = self.texture(ui.ctx(), index);
                            let selected = self.prefs.style == index;
                            let response = if let Some(texture) = texture {
                                ui.add(
                                    egui::Button::image(
                                        egui::Image::new(&texture)
                                            .fit_to_exact_size(Vec2::new(108.0, 108.0)),
                                    )
                                    .selected(selected)
                                    .sense(egui::Sense::click_and_drag()),
                                )
                            } else {
                                ui.button(lang::s("Unavailable", "不可用"))
                            };
                            if response.clicked() {
                                self.prefs.style = index;
                                self.send(Request::Apply(self.prefs.clone()));
                            }
                            if index > crate::catalog::HANDS.len() {
                                response.context_menu(|ui| {
                                    if ui
                                        .button(lang::s(
                                            "Edit hotspot / rod…",
                                            "编辑热点 / 杆子…",
                                        ))
                                        .clicked()
                                    {
                                        self.prefs.style = index;
                                        self.page = 4;
                                        ui.close();
                                    }
                                    if ui.button(lang::s("Rename…", "重命名…")).clicked() {
                                        self.rename_target = Some(index);
                                        self.rename_text = crate::catalog::style_name(index);
                                        ui.close();
                                    }
                                    if ui
                                        .button(lang::s(
                                            "Delete imported copy…",
                                            "删除导入副本…",
                                        ))
                                        .clicked()
                                    {
                                        self.delete_target = Some(index);
                                        self.confirm = Some(34);
                                        ui.close();
                                    }
                                });
                            }
                            if response.drag_started() {
                                self.drag = Some(index);
                            }
                            if self.favorites_only
                                && response.hovered()
                                && ui.input(|i| i.pointer.any_released())
                                && let Some(source) = self.drag.take()
                                && let (Some(from), Some(to)) = (
                                    self.prefs.favorites.iter().position(|i| *i == source),
                                    self.prefs.favorites.iter().position(|i| *i == index),
                                )
                            {
                                let item = self.prefs.favorites.remove(from);
                                self.prefs.favorites.insert(to, item);
                                self.send(Request::Apply(self.prefs.clone()));
                            }
                            ui.label(crate::catalog::style_name(index));
                            let favorite = self.prefs.favorites.contains(&index);
                            if ui
                                .small_button(if favorite {
                                    lang::s("★ Favorite", "★ 已收藏")
                                } else {
                                    lang::s("☆ Favorite", "☆ 收藏")
                                })
                                .clicked()
                            {
                                if favorite {
                                    self.prefs.favorites.retain(|i| *i != index);
                                } else {
                                    self.prefs.favorites.push(index);
                                }
                                self.send(Request::Apply(self.prefs.clone()));
                            }
                        });
                        if (position + 1) % columns == 0 {
                            ui.end_row();
                        }
                    }
                });
        });
    }
    fn sound_combo(ui: &mut egui::Ui, label: String, index: &mut Option<usize>, inherit: bool) {
        egui::ComboBox::from_label(label)
            .selected_text(
                index
                    .map(crate::catalog::sound_name)
                    .unwrap_or_else(|| lang::s("Inherit left", "跟随左键")),
            )
            .show_ui(ui, |ui| {
                if inherit {
                    ui.selectable_value(index, None, lang::s("Inherit left", "跟随左键"));
                }
                for i in 0..crate::catalog::sound_count() {
                    ui.selectable_value(index, Some(i), crate::catalog::sound_name(i));
                }
            });
    }
    fn sounds(&mut self, ui: &mut egui::Ui) {
        Self::heading(
            ui,
            &lang::s("Sounds", "音效"),
            &lang::s(
                "Independent left and right clicks. Volume only affects Mouse Sidekick.",
                "左右键音效独立。音量只影响鼠标小跟班。",
            ),
        );
        // Sound choices apply live (debounced) like the pointer page.
        let before = (
            self.prefs.sound,
            self.prefs.right_sound,
            self.prefs.sound_enabled,
            self.prefs.volume,
        );
        ui.checkbox(
            &mut self.prefs.sound_enabled,
            lang::s("Play tap sounds", "播放敲击音效"),
        );
        let mut left = Some(self.prefs.sound);
        Self::sound_combo(ui, lang::s("Left click", "左键"), &mut left, false);
        self.prefs.sound = left.unwrap_or(self.prefs.sound);
        Self::sound_combo(
            ui,
            lang::s("Right click", "右键"),
            &mut self.prefs.right_sound,
            true,
        );
        ui.add(
            egui::Slider::new(&mut self.prefs.volume, 0..=100).text(lang::s("Volume %", "音量 %")),
        );
        if (self.prefs.sound, self.prefs.right_sound, self.prefs.sound_enabled, self.prefs.volume)
            != before
        {
            self.sounds_dirty = Some(Instant::now());
        }
        if ui
            .button(lang::s("Apply sound settings", "应用音效设置"))
            .clicked()
        {
            self.sounds_dirty = None;
            self.send(Request::Apply(self.prefs.clone()));
        }
        ui.horizontal(|ui| {
            if ui.button(lang::s("Preview left", "试听左键")).clicked() {
                self.send(Request::Command(2000 + self.prefs.sound));
            }
            if ui.button(lang::s("Preview right", "试听右键")).clicked() {
                self.send(Request::Command(
                    3000 + self.prefs.right_sound.unwrap_or(self.prefs.sound),
                ));
            }
        });
    }
    fn system(&mut self, ui: &mut egui::Ui) {
        Self::heading(
            ui,
            &lang::s("System", "系统"),
            &lang::s(
                "Shortcuts are off by default. Enable only the ones you want, then apply.",
                "快捷键默认关闭。开启需要的项目后，点击应用。",
            ),
        );
        ui.checkbox(
            &mut self.prefs.launch_at_login,
            lang::s("Launch at Windows login", "开机自启动"),
        );
        egui::ComboBox::from_label(lang::s("Language", "语言"))
            .selected_text(if lang::current() == lang::ZH {
                "中文".to_string()
            } else {
                "English".to_string()
            })
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(lang::from_tag(&self.prefs.language) == lang::EN, "English")
                    .clicked()
                {
                    self.prefs.language = "en".into();
                    lang::set(lang::EN);
                }
                if ui
                    .selectable_label(lang::from_tag(&self.prefs.language) == lang::ZH, "中文")
                    .clicked()
                {
                    self.prefs.language = "zh".into();
                    lang::set(lang::ZH);
                }
            });
        ui.add_space(12.0);
        // UI font: applies immediately in this process, persisted via Apply.
        egui::ComboBox::from_label(lang::s("UI font", "界面字体"))
            .selected_text(self.prefs.font.clone())
            .show_ui(ui, |ui| {
                for (name, path) in FONT_CHOICES {
                    if !std::path::Path::new(path).exists() {
                        continue;
                    }
                    if ui
                        .selectable_label(self.prefs.font == *name, *name)
                        .clicked()
                    {
                        self.prefs.font = (*name).to_string();
                        apply_font(ui.ctx(), name);
                    }
                }
            });
        egui::Grid::new("shortcuts")
            .num_columns(3)
            .min_col_width(105.0)
            .show(ui, |ui| {
                for shortcut in &mut self.prefs.shortcuts {
                    let name = match shortcut.id {
                        1 => lang::s("Show / hide", "显示 / 隐藏"),
                        2 => lang::s("Block clicks", "拦截点击"),
                        3 => lang::s("Exit", "退出"),
                        4 => lang::s("Safety stop (while blocking)", "安全停止（仅拦截时）"),
                        5 => lang::s("Sound", "音效"),
                        _ => lang::s("Toolbar", "工具栏"),
                    };
                    ui.label(name);
                    let width = (ui.available_width() - 95.0).clamp(130.0, 300.0);
                    ui.add_sized(
                        [width, 30.0],
                        egui::TextEdit::singleline(&mut shortcut.chord),
                    );
                    ui.checkbox(&mut shortcut.enabled, lang::s("Enabled", "启用"));
                    ui.end_row();
                }
            });
        ui.label(lang::s(
            "Ctrl / Alt / Shift / Win + letter, digit, F1–F24 or Esc. A modifier is required.",
            "Ctrl / Alt / Shift / Win + 字母、数字、F1–F24 或 Esc。必须带修饰键。",
        ));
        ui.checkbox(
            &mut self.prefs.double_shift_blocks_clicks,
            lang::s("Double-tap Shift to toggle click blocking", "双击 Shift 切换鼠标拦截"),
        );
        ui.label(lang::s(
            "Optional; turning this on does not block clicks. Starting click blocking always asks for confirmation. Esc stops blocking without reserving a shortcut.",
            "可选；启用该手势不会立刻拦截。开始拦截前仍会询问确认。拦截中按 Esc 可立即退出，不预占快捷键。",
        ));
        if ui
            .button(lang::s("Apply system settings", "应用系统设置"))
            .clicked()
        {
            self.send(Request::Apply(self.prefs.clone()));
        }
        ui.separator();
        if ui
            .button(lang::s("Open configuration folder", "打开配置文件夹"))
            .clicked()
        {
            crate::import::open_folder();
        }
        if ui.button(lang::s("Reset settings…", "重置设置…")).clicked() {
            self.confirm = Some(35);
        }
    }
    fn custom(&mut self, ui: &mut egui::Ui) {
        Self::heading(
            ui,
            &lang::s("Custom pointer", "自定义贴图"),
            &lang::s(
                "Edit the trimmed image. Yellow: hotspot · blue: rod attachment.",
                "编辑裁剪后的图片。黄色：热点 · 蓝色：杆子连接点。",
            ),
        );
        ui.horizontal(|ui| {
            if ui.button(lang::s("Import image…", "导入图片…")).clicked()
                && let Some(path) = crate::import::choose(std::ptr::null_mut(), false)
            {
                self.send(Request::Import {
                    path: path.to_string_lossy().into(),
                    sound: false,
                });
            }
            if ui.button(lang::s("Import audio…", "导入音频…")).clicked()
                && let Some(path) = crate::import::choose(std::ptr::null_mut(), true)
            {
                self.send(Request::Import {
                    path: path.to_string_lossy().into(),
                    sound: true,
                });
            }
        });
        let start = crate::catalog::HANDS.len() + 1;
        // Snapshot before the dropdown: switching the selected image must be
        // caught by the change detector so the pointer switches live too.
        let snapshot_before = self.editor_snapshot();
        egui::ComboBox::from_label(lang::s("Imported image", "已导入图片"))
            .selected_text(crate::catalog::style_name(self.prefs.style))
            .show_ui(ui, |ui| {
                for i in start..crate::catalog::style_count() {
                    ui.selectable_value(&mut self.prefs.style, i, crate::catalog::style_name(i));
                }
            });
        if self.prefs.style < start || self.prefs.style >= start + self.prefs.custom_images.len() {
            self.check_editor_changed(snapshot_before);
            ui.label(lang::s(
                "Select or import a custom image to edit its hotspot and attachment.",
                "选择或导入自定义图片后，才能编辑热点和连接点。",
            ));
            return;
        }
        let index = self.prefs.style - start;
        let texture = self.texture(ui.ctx(), self.prefs.style);
        ui.horizontal(|ui| {
            if let Some(texture) = texture {
                let ratio = texture.size_vec2().x / texture.size_vec2().y;
                let size = if ratio > 1.0 {
                    Vec2::new(310.0, 310.0 / ratio)
                } else {
                    Vec2::new(310.0 * ratio, 310.0)
                };
                let response = ui.add(
                    egui::Image::new(&texture)
                        .fit_to_exact_size(size)
                        .sense(egui::Sense::click_and_drag()),
                );
                if (response.clicked() || response.dragged())
                    && let Some(point) = response.interact_pointer_pos()
                {
                    let relative = (point - response.rect.min) / response.rect.size();
                    let value = [relative.x.clamp(0.0, 1.0), relative.y.clamp(0.0, 1.0)];
                    // Clicking near an existing marker grabs that marker
                    // (switching the editing target) instead of dropping a
                    // new point where the click happened.
                    let editor = &self.prefs.custom_images[index].editor;
                    let hs_px = response.rect.min
                        + Vec2::new(editor.hotspot[0], editor.hotspot[1])
                            * response.rect.size();
                    let an_px = response.rect.min
                        + Vec2::new(editor.anchor[0], editor.anchor[1]) * response.rect.size();
                    let d_hs = point.distance(hs_px);
                    let d_an = point.distance(an_px);
                    const GRAB_RADIUS: f32 = 16.0;
                    if d_an <= GRAB_RADIUS && d_an <= d_hs {
                        self.anchor_mode = true;
                        self.prefs.custom_images[index].editor.anchor = value;
                    } else if d_hs <= GRAB_RADIUS {
                        self.anchor_mode = false;
                        self.prefs.custom_images[index].editor.hotspot = value;
                    } else if self.anchor_mode {
                        self.prefs.custom_images[index].editor.anchor = value;
                    } else {
                        self.prefs.custom_images[index].editor.hotspot = value;
                    }
                }
                for (point, color) in [
                    (
                        self.prefs.custom_images[index].editor.hotspot,
                        Color32::YELLOW,
                    ),
                    (
                        self.prefs.custom_images[index].editor.anchor,
                        Color32::LIGHT_BLUE,
                    ),
                ] {
                    let p =
                        response.rect.min + Vec2::new(point[0], point[1]) * response.rect.size();
                    ui.painter().circle_stroke(p, 7.0, (2.0, color));
                }
            }
            ui.vertical(|ui| {
                ui.selectable_value(
                    &mut self.anchor_mode,
                    false,
                    lang::s("Place hotspot", "放置热点"),
                );
                ui.selectable_value(
                    &mut self.anchor_mode,
                    true,
                    lang::s("Place rod attachment", "放置杆子连接点"),
                );
                let editor = &mut self.prefs.custom_images[index].editor;
                ui.checkbox(&mut editor.rod, lang::s("Add rod to image", "为贴图添加杆子"));
                ui.add(
                    egui::Slider::new(&mut editor.hotspot[0], 0.0..=1.0)
                        .text(lang::s("Hotspot X", "热点 X")),
                );
                ui.add(
                    egui::Slider::new(&mut editor.hotspot[1], 0.0..=1.0)
                        .text(lang::s("Hotspot Y", "热点 Y")),
                );
                ui.add(
                    egui::Slider::new(&mut editor.anchor[0], 0.0..=1.0)
                        .text(lang::s("Attachment X", "连接点 X")),
                );
                ui.add(
                    egui::Slider::new(&mut editor.anchor[1], 0.0..=1.0)
                        .text(lang::s("Attachment Y", "连接点 Y")),
                );
                ui.add_space(6.0);
                ui.checkbox(&mut editor.outline, lang::s("Outline the image", "给贴图描边"));
                if editor.outline {
                    ui.horizontal(|ui| {
                        ui.strong(lang::s("Outline color", "描边颜色"));
                        ui.color_edit_button_srgb(&mut editor.outline_color);
                    });
                    ui.add(
                        egui::Slider::new(&mut editor.outline_width, 0.5..=8.0).text(lang::s(
                            "Outline width · % of image height",
                            "描边粗细 · 贴图高度%",
                        )),
                    );
                }
                ui.add_space(6.0);
                // Rod shape: cane (native arm), vertical rod, or lanyard.
                let mut mode = editor.rod_mode;
                egui::ComboBox::from_label(lang::s("Rod shape", "杆子形态"))
                    .selected_text(match mode {
                        crate::config::RodMode::Cane => {
                            lang::s("Cane · from bottom", "教鞭 · 屏底伸出")
                        }
                        crate::config::RodMode::Vertical => {
                            lang::s("Vertical rod", "垂直竖杆")
                        }
                        crate::config::RodMode::Lanyard => {
                            lang::s("Lanyard · swings from top", "挂绳 · 从上往下晃")
                        }
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut mode,
                            crate::config::RodMode::Cane,
                            lang::s("Cane · from bottom", "教鞭 · 屏底伸出"),
                        );
                        ui.selectable_value(
                            &mut mode,
                            crate::config::RodMode::Vertical,
                            lang::s("Vertical rod", "垂直竖杆"),
                        );
                        ui.selectable_value(
                            &mut mode,
                            crate::config::RodMode::Lanyard,
                            lang::s("Lanyard · swings from top", "挂绳 · 从上往下晃"),
                        );
                    });
                editor.rod_mode = mode;
                ui.add_enabled_ui(
                    editor.rod_mode == crate::config::RodMode::Cane,
                    |ui| {
                        ui.checkbox(
                            &mut editor.rotate,
                            lang::s(
                                "Rotate with aim (like built-in hands)",
                                "跟随瞄准旋转(同默认指针)",
                            ),
                        );
                    },
                );
                ui.checkbox(
                    &mut editor.wobble,
                    lang::s(
                        "Wobble after movement (pivot: attachment)",
                        "移动后物理晃动(支点：连接点)",
                    ),
                );
                if editor.wobble {
                    ui.add(
                        egui::Slider::new(&mut editor.wobble_amplitude, 0..=300)
                            .text(lang::s("Wobble amplitude · %", "晃动幅度 · %")),
                    );
                }
                ui.add_space(6.0);
                if editor.rod && editor.rod_mode != crate::config::RodMode::Lanyard {
                    ui.label(
                        RichText::new(lang::s(
                            "The rod replaces everything beyond the attachment (blue) — place it where the hand ends and the rod should begin.",
                            "连接点(蓝圈)以外的贴图部分会被杆子替代——把连接点放在「手结束、杆开始」的位置。",
                        ))
                        .small()
                        .color(Color32::from_gray(150)),
                    );
                }
                if editor.rod_mode == crate::config::RodMode::Lanyard {
                    ui.add(
                        egui::Slider::new(&mut editor.cord_scale, 0.1..=2.0)
                            .text(lang::s("Cord thickness · ×", "绳子粗细 · 倍")),
                    );
                    ui.label(
                        RichText::new(lang::s(
                            "Lanyard hangs from the top edge down to the hotspot (yellow, on the mouse); the cord and image swing together.",
                            "挂绳从屏幕顶垂到热点(黄圈，跟随鼠标)；晃动时绳与贴图会一起摆动。",
                        ))
                        .small()
                        .color(Color32::from_gray(150)),
                    );
                }
                let mut selected = editor.rod_style;
                egui::ComboBox::from_label(lang::s("Rod texture", "杆子纹理"))
                    .selected_text(if crate::catalog::HANDS.get(selected).is_some() {
                        crate::catalog::HANDS[selected].0.into()
                    } else {
                        lang::s("Solid color", "纯色")
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut selected,
                            crate::config::PLAIN_ROD,
                            lang::s("Solid color", "纯色"),
                        );
                        // Only the curated, visually distinct rod styles are
                        // offered — most built-in hands share near-identical
                        // shafts.
                        for idx in crate::catalog::rod_style_choices() {
                            ui.selectable_value(
                                &mut selected,
                                idx,
                                crate::catalog::HANDS[idx].0.to_string(),
                            );
                        }
                    });
                if selected != editor.rod_style {
                    // The legacy solid-rod default would tint a texture
                    // almost black; switch to the neutral white on first use.
                    if editor.rod_color == [50, 48, 52] {
                        editor.rod_color = [255, 255, 255];
                    }
                    editor.rod_style = selected;
                }
                ui.horizontal(|ui| {
                    ui.strong(lang::s("Rod color", "杆子颜色"));
                    ui.color_edit_button_srgb(&mut editor.rod_color);
                    if ui
                        .small_button(lang::s("Natural", "原色"))
                        .clicked()
                    {
                        editor.rod_color = [255, 255, 255];
                    }
                });
                ui.label(
                    RichText::new(lang::s(
                        "Solid rods are filled with the color; textured rods are tinted by it (white = original).",
                        "纯色杆用该颜色填充；纹理杆用它染色(白色 = 原色)。",
                    ))
                    .small()
                    .color(Color32::from_gray(150)),
                );
            });
        });
        if ui
            .button(lang::s("Save pointer and use it", "保存并使用该贴图"))
            .clicked()
        {
            self.editor_dirty = None;
            self.send(Request::Apply(self.prefs.clone()));
        }
        if ui
            .button(lang::s("Delete imported copy…", "删除导入副本…"))
            .clicked()
        {
            self.delete_target = Some(self.prefs.style);
            self.confirm = Some(34);
        }
        self.check_editor_changed(snapshot_before);
    }

    /// Full editor state of the custom-assets page (style selection plus every
    /// pointer editor) for before/after change detection.
    fn editor_snapshot(&self) -> (usize, Vec<crate::config::PointerEditor>) {
        (
            self.prefs.style,
            self.prefs
                .custom_images
                .iter()
                .map(|f| f.editor.clone())
                .collect(),
        )
    }

    fn check_editor_changed(&mut self, before: (usize, Vec<crate::config::PointerEditor>)) {
        if self.editor_snapshot() != before {
            self.editor_dirty = Some(Instant::now());
        }
    }
}
impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        while let Ok(reply) = self.replies.try_recv() {
            match reply {
                None => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                Some(reply) => {
                    // Only Apply-like requests carry authoritative
                    // preferences: adopting them after a fire-and-forget
                    // command (e.g. sound preview) would revert unsaved
                    // edits, making dropdowns "jump back".
                    let adopt = self.pending == Some(PendingKind::AdoptPrefs);
                    self.pending = None;
                    self.error = reply.error;
                    self.notice = if self.error.is_none() {
                        lang::s("Saved", "已保存")
                    } else {
                        String::new()
                    };
                    if adopt {
                        self.prefs = reply.preferences.clone();
                        *crate::config::CONFIG.lock().unwrap() = Some(reply.preferences);
                        self.textures.clear();
                    }
                }
            }
        }
        // Pointer page edits apply live, debounced so a slider drag results in
        // one Apply shortly after the drag settles. Custom-pointer edits use
        // the same mechanism so previewing rod / rotate / wobble needs no
        // explicit save or settings restart.
        if self.pending.is_none() {
            if let Some(edited_at) = self.pointer_dirty
                && edited_at.elapsed() >= Duration::from_millis(300)
            {
                self.pointer_dirty = None;
                self.send(Request::Apply(self.prefs.clone()));
            }
            if let Some(edited_at) = self.editor_dirty
                && edited_at.elapsed() >= Duration::from_millis(300)
            {
                self.editor_dirty = None;
                self.send(Request::Apply(self.prefs.clone()));
            }
            if let Some(edited_at) = self.sounds_dirty
                && edited_at.elapsed() >= Duration::from_millis(300)
            {
                self.sounds_dirty = None;
                self.send(Request::Apply(self.prefs.clone()));
            }
        }
        egui::SidePanel::left("navigation")
            .exact_width(174.0)
            .show(ctx, |ui| {
                ui.add_space(18.0);
                ui.heading("Mouse Sidekick");
                ui.label(
                    RichText::new("DESKTOP POINTER")
                        .size(10.0)
                        .color(Color32::from_gray(140)),
                );
                ui.add_space(24.0);
                for (page, label) in [
                    (0, lang::s("Pointer", "指针")),
                    (1, lang::s("Styles & favorites", "样式与收藏")),
                    (2, lang::s("Sounds", "音效")),
                    (3, lang::s("System", "系统")),
                    (4, lang::s("Custom assets", "自定义素材")),
                ] {
                    if ui.selectable_label(self.page == page, label).clicked() {
                        self.page = page;
                    }
                }
                ui.add_space(28.0);
                ui.label(
                    RichText::new(lang::s(
                        "Settings use GPU UI.\nPointer rendering remains separate.",
                        "设置页使用 GPU UI。\n小手渲染保持独立。",
                    ))
                    .small()
                    .color(Color32::from_gray(130)),
                );
            });
        egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
            ui.horizontal(|ui| {
                if self.pending.is_some() {
                    ui.spinner();
                    ui.label(lang::s("Applying…", "应用中…"));
                } else if let Some(error) = &self.error {
                    ui.colored_label(Color32::LIGHT_RED, error);
                } else {
                    ui.label(&self.notice);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(lang::s("Close", "关闭")).clicked() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                });
            });
        });
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.add_space(18.0);
            egui::ScrollArea::vertical()
                .id_salt("settings-content")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.add_enabled_ui(self.pending.is_none(), |ui| match self.page {
                        0 => self.pointer(ui),
                        1 => self.styles(ui),
                        2 => self.sounds(ui),
                        3 => self.system(ui),
                        _ => self.custom(ui),
                    });
                });
        });
        if let Some(index) = self.rename_target {
            egui::Window::new(lang::s("Rename imported pointer", "重命名导入贴图"))
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.label(lang::s(
                        "Both the list entry and the imported file are renamed.",
                        "列表条目和导入的文件都会改名。",
                    ));
                    ui.text_edit_singleline(&mut self.rename_text);
                    ui.add_enabled_ui(self.pending.is_none(), |ui| {
                        ui.horizontal(|ui| {
                            if ui.button(lang::s("Rename", "重命名")).clicked() {
                                self.send(Request::Rename {
                                    index,
                                    name: self.rename_text.clone(),
                                });
                                self.rename_target = None;
                            }
                            if ui.button(lang::s("Cancel", "取消")).clicked() {
                                self.rename_target = None;
                            }
                        });
                    });
                });
        }
        if let Some(command) = self.confirm {
            egui::Window::new(if command==34{lang::s("Delete imported copy?", "删除导入副本？")}else{lang::s("Reset settings?", "重置设置？")}).collapsible(false).resizable(false).show(ctx,|ui|{
                ui.label(if command==34{lang::s("Only Mouse Sidekick's imported copy goes to Recycle Bin. Your original file is untouched.","只有鼠标小跟班导入的副本会进回收站，你的原始文件不受影响。")}else{lang::s("Imported files stay. Preferences and favorites reset.","导入的文件保留。偏好与收藏重置。")});
                ui.add_enabled_ui(self.pending.is_none(), |ui| { ui.horizontal(|ui| {
                    if ui.button(lang::s("Confirm","确认")).clicked(){self.confirm=None;
                        if command==34 {if let Some(index)=self.delete_target.take(){self.send(Request::DeleteImage(index));}}
                        else{self.send(Request::Command(command));}
                    }
                    if ui.button(lang::s("Cancel","取消")).clicked(){self.confirm=None;self.delete_target=None;}
                }); });
            });
        }
        ctx.request_repaint_after(Duration::from_millis(250));
    }
}

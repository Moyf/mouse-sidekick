use serde::{Deserialize, Serialize};
use std::{
    error::Error,
    path::PathBuf,
    sync::{Mutex, atomic::AtomicBool, atomic::Ordering},
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CustomFile {
    pub name: String,
    pub file: String,
    #[serde(default)]
    pub editor: PointerEditor,
}

/// Rod shape for custom pointers. All modes work with both the plain
/// colored rod and any borrowed built-in texture.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum RodMode {
    /// Native cane: from the off-screen bottom grip toward the attachment
    /// point, tilting with the pointer like the built-in hands' arm.
    #[default]
    Cane,
    /// Straight vertical rod whose x tracks the mouse; the image sits on
    /// top of the rod at the attachment point.
    Vertical,
    /// Vertical cord hanging from the top screen edge down to the hotspot;
    /// the image dangles under its hotspot and swings from above.
    Lanyard,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PointerEditor {
    pub hotspot: [f32; 2],
    pub anchor: [f32; 2],
    pub rod: bool,
    pub rod_mode: RodMode,
    /// `PLAIN_ROD` draws a solid rod in `rod_color`; any other valid index
    /// reuses that built-in hand's original rod texture (tinted by color).
    pub rod_style: usize,
    pub rod_color: [u8; 3],
    /// Align the anchor→hotspot axis with the grip→mouse line, like the
    /// built-in hands continue their arm. Cane mode only.
    pub rotate: bool,
    /// Damped spring swing around the rod attachment after movement.
    /// Lanyard mode pivots under the hotspot instead.
    pub wobble: bool,
    /// Lanyard cord thickness relative to the natural rod thickness.
    pub cord_scale: f32,
    /// Wobble swing amplitude in percent of the natural tilt (100 = default).
    pub wobble_amplitude: u32,
    /// Draw a colored outline around the custom image (sticker style).
    pub outline: bool,
    /// Outline color (straight RGB).
    pub outline_color: [u8; 3],
    /// Outline width as percent of the image height (0.5–8).
    pub outline_width: f32,
}
impl Default for PointerEditor {
    fn default() -> Self {
        Self {
            hotspot: [0.5, 0.0],
            anchor: [0.5, 1.0],
            rod: false,
            rod_mode: RodMode::default(),
            rod_style: PLAIN_ROD,
            rod_color: default_rod_color(),
            rotate: false,
            wobble: false,
            cord_scale: 0.4,
            wobble_amplitude: 100,
            outline: false,
            outline_color: [255, 255, 255],
            outline_width: 2.0,
        }
    }
}

/// Sentinel `rod_style` meaning "plain solid-color rod".
pub const PLAIN_ROD: usize = usize::MAX;

fn default_rod_color() -> [u8; 3] {
    [50, 48, 52]
}

pub fn valid_rod_style(style: usize) -> bool {
    style == PLAIN_ROD || style < crate::catalog::HANDS.len()
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Eq)]
pub struct Shortcut {
    pub id: i32,
    pub chord: String,
    #[serde(default)]
    pub enabled: bool,
}
pub fn default_shortcuts() -> Vec<Shortcut> {
    [
        (1, "Ctrl+Alt+H"),
        (2, "Ctrl+Alt+B"),
        (3, "Ctrl+Alt+Q"),
        (4, "Ctrl+Alt+Esc"),
        (5, "Ctrl+Alt+S"),
        (11, "Ctrl+Alt+T"),
    ]
    .into_iter()
    .map(|(id, chord)| Shortcut {
        id,
        chord: chord.into(),
        enabled: false,
    })
    .collect()
}

fn deserialize_shortcuts<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<Shortcut>, D::Error> {
    let stored = Vec::<Shortcut>::deserialize(deserializer)?;
    // Drop retired IDs (including the former cursor-hiding shortcut) and
    // fill missing actions without enabling any shortcut.
    Ok(default_shortcuts().into_iter().map(|default| {
        stored.iter().find(|s| s.id == default.id).cloned().unwrap_or(default)
    }).collect())
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub version: u32,
    pub style: usize,
    pub sound: usize,
    pub right_sound: Option<usize>,
    pub sound_enabled: bool,
    pub volume: u32,
    pub toolbar: bool,
    pub size: u32,
    pub shadow: bool,
    pub shadow_strength: u32,
    pub shadow_softness: u32,
    pub shadow_distance: u32,
    pub always_on_top: bool,
    pub aggressive_topmost: bool,
    pub language: String,
    pub favorites: Vec<usize>,
    pub custom_images: Vec<CustomFile>,
    pub custom_sounds: Vec<CustomFile>,
    #[serde(deserialize_with = "deserialize_shortcuts")]
    pub shortcuts: Vec<Shortcut>,
    pub double_shift_blocks_clicks: bool,
    pub launch_at_login: bool,
    /// Dim the pointer while the Settings window is open (live preview
    /// without blocking the view).
    pub settings_transparent: bool,
    /// Pointer opacity in percent while Settings is open (20–90).
    pub settings_opacity: u32,
    /// UI font for the Settings window (built-in CJK font name).
    pub font: String,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            version: 1,
            style: crate::catalog::default_style(),
            sound: crate::catalog::SOUNDS
                .iter()
                .position(|s| s.0 == "thock")
                .unwrap_or(0),
            right_sound: None,
            sound_enabled: true,
            volume: 30,
            toolbar: true,
            size: 13,
            shadow: true,
            shadow_strength: 26,
            shadow_softness: 8,
            shadow_distance: 12,
            always_on_top: true,
            aggressive_topmost: false,
            language: crate::lang::tag(crate::lang::detect()).into(),
            favorites: vec![crate::catalog::default_style()],
            custom_images: Vec::new(),
            custom_sounds: Vec::new(),
            shortcuts: default_shortcuts(),
            double_shift_blocks_clicks: false,
            launch_at_login: false,
            settings_transparent: false,
            settings_opacity: 50,
            font: "微软雅黑".into(),
        }
    }
}
pub static CONFIG: Mutex<Option<Preferences>> = Mutex::new(None);

pub fn directory() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("TinyHandWindows")
}

/// Set when startup fell back to defaults because settings.json could not
/// be parsed; the main process surfaces this as a tray balloon once the
/// icon exists. The corrupt file itself is preserved as
/// settings.corrupt.json for manual recovery.
pub static CORRUPT_FALLBACK: AtomicBool = AtomicBool::new(false);

/// Parse settings.json, falling back to defaults when it cannot be parsed.
/// The unreadable file is preserved as `settings.corrupt.json` for manual
/// recovery; the bool reports whether that fallback happened.
fn read_settings(path: &std::path::Path) -> Result<(Preferences, bool), Box<dyn Error>> {
    if path.exists() {
        match serde_json::from_slice::<Preferences>(&std::fs::read(path)?) {
            Ok(prefs) => Ok((prefs, false)),
            Err(error) => {
                let backup = path.with_extension("corrupt.json");
                let _ = std::fs::rename(path, &backup);
                println!(
                    "settings.json is invalid ({error}); kept a copy at {} and started with defaults",
                    backup.display()
                );
                Ok((Preferences::default(), true))
            }
        }
    } else {
        Ok((Preferences::default(), false))
    }
}

pub fn initialize() -> Result<Preferences, Box<dyn Error>> {
    let path = directory().join("settings.json");
    let (mut prefs, corrupt) = read_settings(&path)?;
    if corrupt {
        CORRUPT_FALLBACK.store(true, Ordering::Relaxed);
    }
    let base = directory();
    for name in prune_missing(&mut prefs, &base) {
        println!("Removed stale custom entry (file missing): {name}");
    }
    crate::lang::set(crate::lang::from_tag(&prefs.language));
    prefs.language = crate::lang::tag(crate::lang::current()).into();
    prefs.size = prefs.size.clamp(8, 20);
    prefs.volume = prefs.volume.min(100);
    prefs.shadow_strength = prefs.shadow_strength.min(70);
    prefs.shadow_softness = prefs.shadow_softness.clamp(1, 12);
    prefs.shadow_distance = prefs.shadow_distance.min(20);
    for record in &mut prefs.custom_images {
        if !record.editor.cord_scale.is_finite() {
            record.editor.cord_scale = 0.4;
        }
        record.editor.cord_scale = record.editor.cord_scale.clamp(0.1, 2.0);
        record.editor.wobble_amplitude = record.editor.wobble_amplitude.min(300);
        if !record.editor.outline_width.is_finite() {
            record.editor.outline_width = 2.0;
        }
        record.editor.outline_width = record.editor.outline_width.clamp(0.5, 8.0);
    }
    let hand_count = crate::catalog::HANDS.len() + 1 + prefs.custom_images.len();
    let sound_count = crate::catalog::SOUNDS.len() + prefs.custom_sounds.len();
    if prefs.style >= hand_count {
        prefs.style = crate::catalog::default_style();
    }
    if prefs.sound >= sound_count {
        prefs.sound = Preferences::default().sound;
    }
    if prefs.right_sound.is_some_and(|i| i >= sound_count) {
        prefs.right_sound = None;
    }
    prefs.favorites.retain(|i| *i < hand_count);
    for record in &mut prefs.custom_images {
        for point in [&mut record.editor.hotspot, &mut record.editor.anchor] {
            for coordinate in point {
                *coordinate = if coordinate.is_finite() {
                    coordinate.clamp(0.0, 1.0)
                } else {
                    0.5
                };
            }
        }
        if !valid_rod_style(record.editor.rod_style) {
            record.editor.rod_style = PLAIN_ROD;
        }
    }
    *CONFIG.lock().unwrap() = Some(prefs.clone());
    crate::STYLE.store(prefs.style, Ordering::Relaxed);
    crate::SOUND_INDEX.store(prefs.sound, Ordering::Relaxed);
    crate::RIGHT_SOUND.store(prefs.right_sound.unwrap_or(usize::MAX), Ordering::Relaxed);
    crate::SOUND.store(prefs.sound_enabled, Ordering::Relaxed);
    crate::VOLUME.store(prefs.volume, Ordering::Relaxed);
    crate::SHOW_TOOLBAR.store(prefs.toolbar, Ordering::Relaxed);
    crate::POINTER_SIZE.store(prefs.size, Ordering::Relaxed);
    crate::SHADOW.store(prefs.shadow, Ordering::Relaxed);
    crate::SHADOW_STRENGTH.store(prefs.shadow_strength, Ordering::Relaxed);
    crate::SHADOW_SOFTNESS.store(prefs.shadow_softness, Ordering::Relaxed);
    crate::SHADOW_DISTANCE.store(prefs.shadow_distance, Ordering::Relaxed);
    crate::ALWAYS_ON_TOP.store(prefs.always_on_top, Ordering::Relaxed);
    crate::AGGRESSIVE_TOPMOST.store(prefs.aggressive_topmost, Ordering::Relaxed);
    crate::SETTINGS_SEMI.store(prefs.settings_transparent, Ordering::Relaxed);
    crate::SETTINGS_OPACITY.store(prefs.settings_opacity.clamp(20, 90), Ordering::Relaxed);
    Ok(prefs)
}

pub fn save() -> Result<(), Box<dyn Error>> {
    let mut guard = CONFIG.lock().unwrap();
    let prefs = guard.as_mut().ok_or("Config not initialized")?;
    prefs.style = crate::STYLE.load(Ordering::Relaxed);
    prefs.sound = crate::SOUND_INDEX.load(Ordering::Relaxed);
    let right = crate::RIGHT_SOUND.load(Ordering::Relaxed);
    prefs.right_sound = if right == usize::MAX {
        None
    } else {
        Some(right)
    };
    prefs.sound_enabled = crate::SOUND.load(Ordering::Relaxed);
    prefs.volume = crate::VOLUME.load(Ordering::Relaxed);
    prefs.toolbar = crate::SHOW_TOOLBAR.load(Ordering::Relaxed);
    prefs.size = crate::POINTER_SIZE.load(Ordering::Relaxed);
    prefs.shadow = crate::SHADOW.load(Ordering::Relaxed);
    prefs.shadow_strength = crate::SHADOW_STRENGTH.load(Ordering::Relaxed);
    prefs.shadow_softness = crate::SHADOW_SOFTNESS.load(Ordering::Relaxed);
    prefs.shadow_distance = crate::SHADOW_DISTANCE.load(Ordering::Relaxed);
    prefs.always_on_top = crate::ALWAYS_ON_TOP.load(Ordering::Relaxed);
    prefs.aggressive_topmost = crate::AGGRESSIVE_TOPMOST.load(Ordering::Relaxed);
    std::fs::create_dir_all(directory())?;
    let path = directory().join("settings.json");
    let tmp = directory().join("settings.json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(prefs)?)?;
    // Windows MoveFileEx is atomic replacement on the same volume.
    unsafe extern "system" {
        fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
    }
    let from = crate::wide(&tmp.to_string_lossy());
    let to = crate::wide(&path.to_string_lossy());
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 1 | 8) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}

/// Apply UI edits only after all validation, retaining imported asset ownership
/// in the presentation process rather than trusting arbitrary UI file paths.
pub fn apply(
    hotkeys: &mut crate::system::Hotkeys,
    mut proposed: Preferences,
) -> Result<(), Box<dyn Error>> {
    if !(8..=20).contains(&proposed.size) || proposed.volume > 100 {
        return Err("Invalid size or volume".into());
    }
    if proposed.shadow_strength > 70
        || !(1..=12).contains(&proposed.shadow_softness)
        || proposed.shadow_distance > 20
    {
        return Err("Invalid shadow settings".into());
    }
    for file in &proposed.custom_images {
        if !file.editor.cord_scale.is_finite()
            || !(0.1..=2.0).contains(&file.editor.cord_scale)
            || file.editor.wobble_amplitude > 300
            || !file.editor.outline_width.is_finite()
            || !(0.5..=8.0).contains(&file.editor.outline_width)
        {
            return Err("Invalid cord, wobble or outline settings".into());
        }
    }
    let old = CONFIG.lock().unwrap().as_ref().unwrap().clone();
    if proposed.style >= crate::catalog::style_count()
        || proposed.sound >= crate::catalog::sound_count()
        || proposed
            .right_sound
            .is_some_and(|i| i >= crate::catalog::sound_count())
    {
        return Err("Unavailable style or sound".into());
    }
    let ids: std::collections::HashSet<_> = proposed.shortcuts.iter().map(|s| s.id).collect();
    let expected: std::collections::HashSet<_> = default_shortcuts().iter().map(|s| s.id).collect();
    if ids != expected || proposed.shortcuts.len() != expected.len() {
        return Err("All shortcut actions must be configured exactly once".into());
    }
    for file in &proposed.custom_images {
        for value in file.editor.hotspot.into_iter().chain(file.editor.anchor) {
            if !value.is_finite() || !(0.0..=1.0).contains(&value) {
                return Err("Invalid hotspot or attachment".into());
            }
        }
        if !valid_rod_style(file.editor.rod_style) {
            return Err("Invalid rod style".into());
        }
    }
    if old.shortcuts != proposed.shortcuts {
        hotkeys.replace(&proposed.shortcuts)?;
    }
    if old.launch_at_login != proposed.launch_at_login
        && let Err(error) = crate::system::launch_at_login(proposed.launch_at_login)
    {
        if old.shortcuts != proposed.shortcuts {
            let _ = hotkeys.replace(&old.shortcuts);
        }
        return Err(error);
    }
    let edits = proposed.custom_images;
    proposed.custom_images = old.custom_images;
    for file in &mut proposed.custom_images {
        if let Some(edit) = edits.iter().find(|e| e.file == file.file) {
            file.editor = edit.editor.clone();
        }
    }
    proposed.custom_sounds = old.custom_sounds;
    proposed
        .favorites
        .retain(|i| *i < crate::catalog::style_count());
    let mut seen = std::collections::HashSet::new();
    proposed.favorites.retain(|i| seen.insert(*i));
    crate::STYLE.store(proposed.style, Ordering::Relaxed);
    crate::SOUND_INDEX.store(proposed.sound, Ordering::Relaxed);
    crate::RIGHT_SOUND.store(
        proposed.right_sound.unwrap_or(usize::MAX),
        Ordering::Relaxed,
    );
    crate::SOUND.store(proposed.sound_enabled, Ordering::Relaxed);
    crate::VOLUME.store(proposed.volume, Ordering::Relaxed);
    crate::SHOW_TOOLBAR.store(proposed.toolbar, Ordering::Relaxed);
    crate::POINTER_SIZE.store(proposed.size, Ordering::Relaxed);
    crate::SHADOW.store(proposed.shadow, Ordering::Relaxed);
    crate::SHADOW_STRENGTH.store(proposed.shadow_strength, Ordering::Relaxed);
    crate::SHADOW_SOFTNESS.store(proposed.shadow_softness, Ordering::Relaxed);
    crate::SHADOW_DISTANCE.store(proposed.shadow_distance, Ordering::Relaxed);
    crate::ALWAYS_ON_TOP.store(proposed.always_on_top, Ordering::Relaxed);
    crate::AGGRESSIVE_TOPMOST.store(
        proposed.aggressive_topmost && proposed.always_on_top,
        Ordering::Relaxed,
    );
    crate::SETTINGS_SEMI.store(proposed.settings_transparent, Ordering::Relaxed);
    crate::SETTINGS_OPACITY.store(proposed.settings_opacity.clamp(20, 90), Ordering::Relaxed);
    crate::lang::set(crate::lang::from_tag(&proposed.language));
    proposed.language = crate::lang::tag(crate::lang::current()).into();
    crate::input::set_shift_enabled(proposed.double_shift_blocks_clicks);
    *CONFIG.lock().unwrap() = Some(proposed);
    save()
}

pub fn favorites() -> Vec<usize> {
    CONFIG
        .lock()
        .unwrap()
        .as_ref()
        .map(|p| p.favorites.clone())
        .unwrap_or_default()
}

/// Drop imported files that no longer exist on disk so a stale entry can
/// never wedge the style indices; every dependent index is remapped.
pub fn prune_missing(prefs: &mut Preferences, base: &std::path::Path) -> Vec<String> {
    let mut dropped = Vec::new();
    let image_start = crate::catalog::HANDS.len() + 1;
    let mut index = image_start;
    while index < image_start + prefs.custom_images.len() {
        if base.join(&prefs.custom_images[index - image_start].file).is_file() {
            index += 1;
            continue;
        }
        let name = prefs.custom_images.remove(index - image_start).name;
        dropped.push(name);
        prefs.style = if prefs.style == index {
            crate::catalog::default_style()
        } else if prefs.style > index {
            prefs.style - 1
        } else {
            prefs.style
        };
        prefs.favorites.retain(|i| *i != index);
        for favorite in &mut prefs.favorites {
            if *favorite > index {
                *favorite -= 1;
            }
        }
    }
    let sound_start = crate::catalog::SOUNDS.len();
    let mut index = sound_start;
    while index < sound_start + prefs.custom_sounds.len() {
        if base.join(&prefs.custom_sounds[index - sound_start].file).is_file() {
            index += 1;
            continue;
        }
        let name = prefs.custom_sounds.remove(index - sound_start).name;
        dropped.push(name);
        if prefs.sound == index {
            prefs.sound = Preferences::default().sound;
        } else if prefs.sound > index {
            prefs.sound -= 1;
        }
        match prefs.right_sound {
            Some(i) if i == index => prefs.right_sound = None,
            Some(i) if i > index => prefs.right_sound = Some(i - 1),
            _ => {}
        }
    }
    dropped
}
pub fn toggle_favorite(index: usize) {
    let mut guard = CONFIG.lock().unwrap();
    if let Some(p) = guard.as_mut() {
        if p.favorites.contains(&index) {
            p.favorites.retain(|i| *i != index);
        } else {
            p.favorites.push(index);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn corrupt_settings_fall_back_to_defaults_with_backup() {
        let dir = std::env::temp_dir().join(format!(
            "tinyhand-config-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        // Missing file: plain defaults, no fallback.
        assert!(!read_settings(&path).unwrap().1);
        // Corrupt file: defaults + the original bytes preserved elsewhere.
        std::fs::write(&path, b"{ not json at all").unwrap();
        let (prefs, corrupt) = read_settings(&path).unwrap();
        assert!(corrupt);
        assert_eq!(prefs, Preferences::default());
        let backup = path.with_extension("corrupt.json");
        assert_eq!(
            std::fs::read(&backup).unwrap(),
            b"{ not json at all".to_vec()
        );
        assert!(!path.exists(), "original name must be free for re-saves");
        // Valid file parses normally without touching the backup.
        std::fs::write(&path, b"{\"version\":2}").unwrap();
        let (prefs, corrupt) = read_settings(&path).unwrap();
        assert!(!corrupt);
        assert_eq!(prefs.version, 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }
    #[test]
    fn preferences_roundtrip_and_old_defaults() {
        let mut p = Preferences {
            right_sound: Some(3),
            size: 18,
            toolbar: false,
            aggressive_topmost: true,
            ..Default::default()
        };
        p.custom_images.push(CustomFile {
            name: "My pointer".into(),
            file: "custom/one.png".into(),
            editor: PointerEditor {
                rod: true,
                rod_style: 4,
                rod_color: [200, 120, 40],
                rotate: true,
                wobble: true,
                ..Default::default()
            },
        });
        let back: Preferences = serde_json::from_slice(&serde_json::to_vec(&p).unwrap()).unwrap();
        assert_eq!(back.right_sound, Some(3));
        assert_eq!(back.size, 18);
        assert!(!back.toolbar);
        assert!(back.aggressive_topmost);
        assert_eq!(back.custom_images[0].name, "My pointer");
        assert_eq!(back.custom_images[0].editor.rod_style, 4);
        assert_eq!(back.custom_images[0].editor.rod_color, [200, 120, 40]);
        assert!(back.custom_images[0].editor.rotate);
        assert!(back.custom_images[0].editor.wobble);
        let old: Preferences = serde_json::from_str("{}").unwrap();
        assert_eq!(old.volume, 30);
        assert_eq!(old.right_sound, None);
        assert!(old.always_on_top);
        assert!(!old.aggressive_topmost);
        // Pre-0.7 editor JSON (hotspot/anchor/rod only) keeps rod defaults.
        let legacy: Preferences =
            serde_json::from_str(r#"{"custom_images":[{"name":"n","file":"custom/a.png","editor":{"rod":true}}]}"#)
                .unwrap();
        assert_eq!(legacy.custom_images[0].editor.rod_style, PLAIN_ROD);
        assert_eq!(legacy.custom_images[0].editor.rod_color, [50, 48, 52]);
        assert!(!legacy.custom_images[0].editor.rotate);
        assert!(!legacy.custom_images[0].editor.wobble);
    }
    #[test]
    fn missing_custom_files_are_pruned_and_indices_remapped() {
        let dir = std::env::temp_dir().join(format!(
            "tinyhand-prune-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_micros()
        ));
        std::fs::create_dir_all(dir.join("custom")).unwrap();
        std::fs::write(dir.join("custom/keep.png"), b"png").unwrap();
        let mut p = Preferences::default();
        let image_start = crate::catalog::HANDS.len() + 1;
        let sound_start = crate::catalog::SOUNDS.len();
        p.custom_images = vec![
            CustomFile {
                name: "gone".into(),
                file: "custom/gone.png".into(),
                editor: Default::default(),
            },
            CustomFile {
                name: "keep".into(),
                file: "custom/keep.png".into(),
                editor: Default::default(),
            },
        ];
        p.style = image_start + 1;
        p.favorites = vec![image_start, image_start + 1];
        p.custom_sounds = vec![CustomFile {
            name: "gone.wav".into(),
            file: "custom/gone.wav".into(),
            editor: Default::default(),
        }];
        p.sound = sound_start;
        p.right_sound = Some(sound_start);
        let dropped = prune_missing(&mut p, &dir);
        assert_eq!(dropped, vec!["gone".to_string(), "gone.wav".to_string()]);
        assert_eq!(p.custom_images.len(), 1);
        assert_eq!(p.custom_images[0].name, "keep");
        assert_eq!(p.style, image_start);
        assert_eq!(p.favorites, vec![image_start]);
        assert!(p.custom_sounds.is_empty());
        assert_eq!(p.sound, Preferences::default().sound);
        assert_eq!(p.right_sound, None);
    }
}

use std::error::Error;
use windows_sys::Win32::{Foundation::HWND, UI::Controls::Dialogs::*};

pub fn choose(owner: HWND, sound: bool) -> Option<std::path::PathBuf> {
    let mut file = [0u16; 32768];
    let filter: Vec<u16> = if sound {
        format!(
            "{}\0*.wav;*.mp3;*.flac;*.ogg;*.oga;*.m4a;*.aif;*.aiff\0\0",
            crate::lang::s("Audio files", "音频文件")
        )
    } else {
        format!(
            "{}\0*.png;*.jpg;*.jpeg;*.bmp;*.gif;*.webp;*.ico;*.tif;*.tiff;*.tga\0\0",
            crate::lang::s("Image files", "图片文件")
        )
    }
    .encode_utf16()
    .collect();
    let mut dialog: OPENFILENAMEW = unsafe { std::mem::zeroed() };
    dialog.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
    dialog.hwndOwner = owner;
    dialog.lpstrFilter = filter.as_ptr();
    dialog.lpstrFile = file.as_mut_ptr();
    dialog.nMaxFile = file.len() as u32;
    dialog.Flags = OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR | OFN_EXPLORER;
    if unsafe { GetOpenFileNameW(&mut dialog) } == 0 {
        return None;
    }
    let length = file.iter().position(|v| *v == 0).unwrap_or(file.len());
    Some(std::path::PathBuf::from(String::from_utf16_lossy(
        &file[..length],
    )))
}

pub fn add(owner: HWND, sound: bool) -> Result<Option<usize>, Box<dyn Error>> {
    let Some(path) = choose(owner, sound) else {
        return Ok(None);
    };
    Ok(Some(add_path(&path, sound)?))
}

pub fn add_path(path: &std::path::Path, sound: bool) -> Result<usize, Box<dyn Error>> {
    let metadata = std::fs::metadata(path)?;
    if metadata.len() > 20 * 1024 * 1024 {
        return Err(crate::lang::s("Import limit: 20 MB per file", "导入限制：单个文件 20 MB").into());
    }
    let bytes = std::fs::read(path)?;
    // Images are normalized once at import (trimmed, downscaled, PNG); audio
    // keeps its original bytes because decoding is content-probed.
    let stored = if sound {
        let decoded = crate::audio::decode(&bytes)?;
        if decoded.duration_seconds() > 10.0 {
            return Err(crate::lang::s(
                "Tap sound must be 10 seconds or shorter",
                "敲击音效不能超过 10 秒",
            )
            .into());
        }
        bytes
    } else {
        crate::Asset::normalize_image(&bytes)?
    };
    let extension = if sound {
        path.extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .filter(|e| e.len() <= 5 && e.chars().all(|c| c.is_ascii_alphanumeric()))
            .unwrap_or_else(|| "wav".into())
    } else {
        "png".into()
    };
    let name = path
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_nanos();
    let relative = format!("custom/{stamp}.{extension}");
    let directory = crate::config::directory();
    std::fs::create_dir_all(directory.join("custom"))?;
    std::fs::write(directory.join(&relative), stored)?;
    let index = {
        let mut config = crate::config::CONFIG.lock().unwrap();
        let prefs = config.as_mut().ok_or("Config not initialized")?;
        let record = crate::config::CustomFile {
            name,
            file: relative,
            editor: Default::default(),
        };
        if sound {
            prefs.custom_sounds.push(record);
            crate::catalog::SOUNDS.len() + prefs.custom_sounds.len() - 1
        } else {
            prefs.custom_images.push(record);
            crate::catalog::HANDS.len() + prefs.custom_images.len()
        }
    };
    crate::config::save()?;
    Ok(index)
}

pub fn open_folder() {
    let _ = std::process::Command::new("explorer.exe")
        .arg(crate::config::directory())
        .spawn();
}

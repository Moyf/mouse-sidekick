include!(concat!(env!("OUT_DIR"), "/catalog.rs"));

pub fn style_name(index: usize) -> String {
    if let Some(h) = HANDS.get(index) {
        return h.0.into();
    }
    if index == HANDS.len() {
        return "laser".into();
    }
    crate::config::CONFIG
        .lock()
        .unwrap()
        .as_ref()
        .and_then(|p| p.custom_images.get(index - HANDS.len() - 1))
        .map(|f| f.name.clone())
        .unwrap_or_else(|| "Unavailable image".into())
}
pub fn style_count() -> usize {
    HANDS.len()
        + 1
        + crate::config::CONFIG
            .lock()
            .unwrap()
            .as_ref()
            .map(|p| p.custom_images.len())
            .unwrap_or(0)
}
pub fn sound_count() -> usize {
    SOUNDS.len()
        + crate::config::CONFIG
            .lock()
            .unwrap()
            .as_ref()
            .map(|p| p.custom_sounds.len())
            .unwrap_or(0)
}
pub fn sound_name(index: usize) -> String {
    if index == usize::MAX {
        return "Inherit left".into();
    }
    if let Some(s) = SOUNDS.get(index) {
        return s.0.into();
    }
    crate::config::CONFIG
        .lock()
        .unwrap()
        .as_ref()
        .and_then(|p| p.custom_sounds.get(index - SOUNDS.len()))
        .map(|f| f.name.clone())
        .unwrap_or_else(|| "Unavailable sound".into())
}
pub fn sound_bytes(index: usize) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    if let Some(s) = SOUNDS.get(index) {
        return Ok(s.1.to_vec());
    }
    let path = crate::config::CONFIG
        .lock()
        .unwrap()
        .as_ref()
        .and_then(|p| p.custom_sounds.get(index - SOUNDS.len()))
        .map(|f| f.file.clone())
        .ok_or("Missing custom sound")?;
    Ok(std::fs::read(crate::config::directory().join(path))?)
}
pub fn default_style() -> usize {
    HANDS.iter().position(|h| h.0 == "lavender").unwrap_or(0)
}

/// Curated rod styles offered for custom pointers: most built-in hands
/// share near-identical shafts, so only visually distinct rods are listed.
/// Names resolve at runtime (missing assets are skipped gracefully).
pub fn rod_style_choices() -> Vec<usize> {
    let names = ["astro", "cookie", "leaf", "neon", "plush", "robot"];
    names
        .iter()
        .filter_map(|name| HANDS.iter().position(|(n, _)| n == name))
        .collect()
}

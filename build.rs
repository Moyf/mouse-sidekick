use std::{env, fs, path::PathBuf};

fn main() {
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let assets = root.join("assets");
    println!("cargo:rerun-if-changed=assets");
    let mut files: Vec<_> = fs::read_dir(&assets)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    files.sort();
    let mut code = String::new();
    for (constant, prefix, extension) in [("HANDS", "hand_", "png"), ("SOUNDS", "tap_", "wav")] {
        code.push_str(&format!("pub const {constant}: &[(&str, &[u8])] = &[\n"));
        for path in &files {
            let name = path.file_stem().unwrap().to_str().unwrap();
            if path.extension().and_then(|e| e.to_str()) == Some(extension)
                && name.starts_with(prefix)
            {
                // Forward slashes keep generated source portable across Windows paths.
                code.push_str(&format!(
                    "({:?}, include_bytes!({:?})),\n",
                    &name[prefix.len()..],
                    path.to_str().unwrap().replace('\\', "/")
                ));
            }
        }
        code.push_str("];\n");
    }
    fs::write(
        PathBuf::from(env::var("OUT_DIR").unwrap()).join("catalog.rs"),
        code,
    )
    .unwrap();

    // Embed the application icon into the EXE resources (Explorer + taskbar).
    // app.ico is generated once from the default hand via `--export-icon`.
    let icon = assets.join("app.ico");
    if icon.exists() {
        let mut resource = winres::WindowsResource::new();
        resource.set_icon(icon.to_str().unwrap());
        resource.set("ProductName", "Mouse Sidekick");
        resource.set("FileDescription", "Mouse Sidekick");
        resource
            .compile()
            .expect("Mouse Sidekick resource compilation failed");
    }
}

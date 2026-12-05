use std::path::PathBuf;

fn main() {
    for path in [
        "icons/icon.ico",
        "icons/icon.png",
        "icons/32x32.png",
        "icons/128x128.png",
        "icons/128x128@2x.png",
        "tauri.conf.json",
        "../frontend/dist",
        "../frontend/dist/index.html",
    ] {
        println!("cargo:rerun-if-changed={path}");
    }
    #[cfg(windows)]
    winfsp::build::winfsp_link_delayload();
    copy_tdlib_dlls_to_target();
    tauri_build::build();
}

fn copy_tdlib_dlls_to_target() {
    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let workspace_root = manifest_dir.parent().unwrap().parent().unwrap().parent().unwrap();
    let tdlib_bin = workspace_root.join(".tdlib").join("windows-x86_64").join("bin");
    if !tdlib_bin.exists() {
        return;
    }

    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    // Walk up to the `build` folder so we work across both flat and hashed build-dir Cargo layouts.
    let Some(target_profile_dir) = out_dir
        .ancestors()
        .find(|p| p.file_name().and_then(|n| n.to_str()) == Some("build"))
        .and_then(|b| b.parent())
    else {
        return;
    };

    for dll in [
        "tdjson.dll",
        "libcrypto-3-x64.dll",
        "libssl-3-x64.dll",
        "zlib1.dll",
        "legacy.dll",
    ] {
        let src = tdlib_bin.join(dll);
        if src.exists() {
            let dst = target_profile_dir.join(dll);
            let _ = std::fs::copy(&src, &dst);
        }
    }
}

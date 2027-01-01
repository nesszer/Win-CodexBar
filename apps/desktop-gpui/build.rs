//! Windows exe resources: the app icon and a version block, which tauri-build
//! wrote for the Tauri shell. gpui's own build script adds the manifest.

use std::{env, fs, path::Path};

fn main() {
    let manifest_dir = env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");
    let root = Path::new(&manifest_dir).join("../..");
    let icon = root.join("rust/icons/icon.ico");
    let app_manifest = root.join("rust/app/Cargo.toml");
    println!("cargo:rerun-if-changed={}", icon.display());
    println!("cargo:rerun-if-changed={}", app_manifest.display());
    println!("cargo:rerun-if-changed=build.rs");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    // The release version is the codexbar crate's, as in the Tauri config.
    let app_toml = fs::read_to_string(&app_manifest).expect("read rust/app/Cargo.toml");
    let version = app_toml
        .lines()
        .find_map(|line| {
            let value = line
                .strip_prefix("version")?
                .trim_start()
                .strip_prefix('=')?;
            Some(value.trim().trim_matches('"').to_string())
        })
        .expect("version in rust/app/Cargo.toml");
    let mut parts = version
        .split(['.', '-', '+'])
        .map(|p| p.parse::<u16>().unwrap_or(0));
    let (major, minor, patch) = (
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
    );

    let icon_path = icon
        .canonicalize()
        .expect("rust/icons/icon.ico")
        .display()
        .to_string()
        .replace('\\', "/");
    // Without the pragma, rc.exe reads this UTF-8 file in the system code page
    // and can't find the icon when its path has non-ASCII characters.
    let rc = format!(
        r#"#pragma code_page(65001)
1 ICON "{icon_path}"
1 VERSIONINFO
FILEVERSION {major},{minor},{patch},0
PRODUCTVERSION {major},{minor},{patch},0
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "CompanyName", "CodexBar"
      VALUE "FileDescription", "CodexBar Desktop"
      VALUE "FileVersion", "{version}"
      VALUE "InternalName", "codexbar"
      VALUE "OriginalFilename", "codexbar.exe"
      VALUE "ProductName", "CodexBar Desktop"
      VALUE "ProductVersion", "{version}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#
    );
    let out = Path::new(&env::var("OUT_DIR").expect("OUT_DIR")).join("codexbar-gpui.rc");
    fs::write(&out, rc).expect("write codexbar-gpui.rc");
    embed_resource::compile(&out, embed_resource::NONE)
        .manifest_optional()
        .expect("compile codexbar-gpui.rc");
}

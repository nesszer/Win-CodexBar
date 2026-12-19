//! The Windows system accent colour, read from the current user's registry.
//! Shared by the Tauri shell and the GPUI app.

/// The accent as 0xRRGGBB, or None when Windows has no accent value or off Windows.
pub fn system_accent_color() -> Option<u32> {
    system_accent_abgr().map(abgr_to_rgb)
}

#[cfg(windows)]
fn system_accent_abgr() -> Option<u32> {
    use winreg::RegKey;
    use winreg::enums::HKEY_CURRENT_USER;

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    [
        (
            r"Software\Microsoft\Windows\CurrentVersion\Explorer\Accent",
            "AccentColorMenu",
        ),
        (r"Software\Microsoft\Windows\DWM", "AccentColor"),
    ]
    .into_iter()
    .find_map(|(path, name)| hkcu.open_subkey(path).ok()?.get_value::<u32, _>(name).ok())
}

#[cfg(not(windows))]
fn system_accent_abgr() -> Option<u32> {
    None
}

/// Windows stores accent colors as 0xAABBGGRR.
fn abgr_to_rgb(value: u32) -> u32 {
    let [r, g, b, _] = value.to_le_bytes();
    u32::from_be_bytes([0, r, g, b])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accent_registry_dword_reads_as_abgr() {
        assert_eq!(abgr_to_rgb(0xffd4_7800), 0x0078d4);
        assert_eq!(abgr_to_rgb(0xff00_b9ff), 0xffb900);
    }
}

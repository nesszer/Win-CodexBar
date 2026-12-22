//! Tauri command for the Windows 11 tray icon visibility status.
//!
//! The registry logic lives in `codexbar::tray::visibility`; this module only
//! exposes the status DTO to the frontend.

use codexbar::tray::visibility::{
    PromotionStateSafe, TrayVisibilitySupport, current_state, support_status,
};

/// DTO serialized to the frontend.
#[derive(Debug, serde::Serialize, ts_rs::TS)]
#[ts(export, export_to = "../../src/types/generated/")]
#[serde(rename_all = "camelCase")]
pub struct TrayVisibilityStatusDto {
    pub support: TrayVisibilitySupport,
    pub state: PromotionStateSafe,
}

#[tauri::command]
pub fn tray_visibility_status() -> TrayVisibilityStatusDto {
    let support = support_status();
    let state = if matches!(support, TrayVisibilitySupport::Supported) {
        match current_state() {
            Ok(s) => PromotionStateSafe::from(s),
            Err(_) => PromotionStateSafe::Unknown,
        }
    } else {
        PromotionStateSafe::Unknown
    };
    TrayVisibilityStatusDto { support, state }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dto_serializes_support_and_state() {
        let dto = TrayVisibilityStatusDto {
            support: TrayVisibilitySupport::UnsupportedOs,
            state: PromotionStateSafe::Unknown,
        };
        let json = serde_json::to_string(&dto).unwrap();
        assert!(json.contains("\"unsupportedOs\""));
        assert!(json.contains("\"unknown\""));
    }
}

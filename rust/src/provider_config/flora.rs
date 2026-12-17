//! FLORA workspace ID shape.

pub(crate) fn is_workspace_id(value: &str) -> bool {
    value
        .strip_prefix("ws_")
        .is_some_and(|id| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_alphanumeric()))
}

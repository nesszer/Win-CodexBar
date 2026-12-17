//! Vercel team ID shape.

/// Shape accepted for a Vercel team ID or slug. Also used when saving the
/// Team ID setting, so an invalid value is rejected before any request.
pub(crate) fn is_team_id(value: &str) -> bool {
    value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

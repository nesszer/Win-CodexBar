//! sub2api base URL validation.

use reqwest::Url;

use crate::core::ProviderError;

/// Validate a sub2api base URL: HTTPS or loopback HTTP, no userinfo/query/fragment.
pub(crate) fn validated_sub2api_base_url(raw: &str) -> Result<Url, ProviderError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ProviderError::Other(
            "sub2api base URL must use HTTPS, or loopback HTTP for local development, without embedded credentials."
                .into(),
        ));
    }
    let lower = trimmed.to_ascii_lowercase();
    if ["%2f", "%5c", "%3f", "%23", "%40", "%3a"]
        .iter()
        .any(|encoded| lower.contains(encoded))
    {
        return Err(ProviderError::Other(
            "sub2api base URL must not contain encoded host delimiters".into(),
        ));
    }

    let url = Url::parse(trimmed).map_err(|e| {
        ProviderError::Other(format!(
            "Missing or invalid sub2api base URL ({e}). Add one in Settings or set SUB2API_BASE_URL."
        ))
    })?;

    let host = url
        .host_str()
        .ok_or_else(|| ProviderError::Other("sub2api base URL must include a host".into()))?;

    let scheme_ok = match url.scheme() {
        "https" => true,
        "http" => is_loopback_host(host),
        _ => false,
    };

    if !scheme_ok
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || host.contains('%')
        || host.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(ProviderError::Other(
            "sub2api base URL must use HTTPS, or loopback HTTP for local development, without embedded credentials."
                .into(),
        ));
    }

    Ok(url)
}

fn is_loopback_host(host: &str) -> bool {
    let normalized = host.trim_end_matches('.').to_ascii_lowercase();
    if normalized == "localhost" {
        return true;
    }
    let ip_candidate = normalized
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
        .unwrap_or(&normalized);
    match ip_candidate.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(ip)) => ip.is_loopback(),
        Ok(std::net::IpAddr::V6(ip)) => ip.is_loopback(),
        Err(_) => false,
    }
}

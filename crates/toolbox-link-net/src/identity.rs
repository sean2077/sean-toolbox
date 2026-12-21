//! Stable machine/device identity helpers.

pub const MAX_DEVICE_ID_BYTES: usize = 64;

/// Validate a device identifier: ASCII `[a-zA-Z0-9_-]{1,64}`.
pub fn validate_device_id(id: &str) -> Result<(), String> {
    if id.is_empty() || id.len() > MAX_DEVICE_ID_BYTES {
        return Err(format!(
            "device_id length must be 1..={MAX_DEVICE_ID_BYTES}"
        ));
    }
    if !id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(format!(
            "device_id '{id}' may only contain ASCII letters, digits, '-' and '_'"
        ));
    }
    Ok(())
}

/// Turn an arbitrary hostname into a valid `device_id`.
pub fn sanitize_device_id(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(MAX_DEVICE_ID_BYTES));
    for ch in raw.chars() {
        if out.len() >= MAX_DEVICE_ID_BYTES {
            break;
        }
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            out.push(ch.to_ascii_lowercase());
        } else if (ch == '.' || ch.is_whitespace()) && !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        "sean-toolbox".into()
    } else {
        out
    }
}

/// Resolve the OS hostname for display and default device naming.
pub fn local_host_name() -> String {
    let from_env = |key: &str| {
        std::env::var(key)
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    };
    if let Some(name) = from_env("HOSTNAME").or_else(|| from_env("COMPUTERNAME")) {
        return name;
    }
    #[cfg(unix)]
    if let Some(name) = unix_hostname() {
        return name;
    }
    "sean-toolbox".into()
}

/// Default stable `device_id` derived from the local hostname.
pub fn default_device_id() -> String {
    sanitize_device_id(&local_host_name())
}

#[cfg(unix)]
fn unix_hostname() -> Option<String> {
    let mut buffer = [0u8; 256];
    let rc = unsafe { libc::gethostname(buffer.as_mut_ptr().cast(), buffer.len()) };
    if rc != 0 {
        return None;
    }
    let end = buffer.iter().position(|&b| b == 0).unwrap_or(buffer.len());
    let name = std::str::from_utf8(&buffer[..end]).ok()?.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_id_validation_accepts_safe_ascii_and_rejects_traversal() {
        assert!(validate_device_id("u26").is_ok());
        assert!(validate_device_id("sean-win_11").is_ok());
        assert!(validate_device_id("").is_err());
        assert!(validate_device_id("../etc").is_err());
        assert!(validate_device_id("a b").is_err());
        assert!(validate_device_id(&"a".repeat(65)).is_err());
    }

    #[test]
    fn sanitize_produces_valid_id() {
        assert_eq!(sanitize_device_id("Sean.Local "), "sean-local");
        assert_eq!(sanitize_device_id("!!!"), "sean-toolbox");
        assert!(validate_device_id(&default_device_id()).is_ok());
    }
}

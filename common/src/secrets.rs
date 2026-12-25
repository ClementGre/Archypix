//! What a deployment may use as a secret. Each service calls this for its own at start-up.

/// 16 random bytes in base64, or 12 in hex.
const MIN_LEN: usize = 24;
/// Left in place by someone who copied an example file.
const PLACEHOLDERS: [&str; 3] = ["change-me", "changeme", "replace-me"];

/// Check the secret set by the variable `name`; the error says how to fix it.
pub fn check_secret(name: &str, value: &str) -> Result<(), String> {
    let lower = value.to_lowercase();
    let problem = if value.trim().is_empty() {
        "is empty".to_string()
    } else if PLACEHOLDERS.iter().any(|p| lower.contains(p)) {
        "still has its example value".to_string()
    } else if value.chars().count() < MIN_LEN {
        format!("is too short (at least {MIN_LEN} characters)")
    } else {
        return Ok(());
    };
    Err(format!(
        "{name} {problem}. Generate one with `openssl rand -hex 32` and set the same value on every \
         service that shares it."
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_weak_secrets_and_names_the_variable() {
        for weak in ["", "   ", "devsecret", "change-me-in-production-please!!", "ChangeMe-0123456789-0123456789"] {
            let err = check_secret("JWT_SECRET", weak).unwrap_err();
            assert!(err.starts_with("JWT_SECRET ") && err.contains("openssl rand -hex 32"), "{err}");
        }
        assert!(check_secret("JWT_SECRET", &"0123456789abcdef".repeat(4)).is_ok());
        assert!(check_secret("JWT_SECRET", "q83vEjRWeJCrze8SNFZ4kA==").is_ok());
    }
}

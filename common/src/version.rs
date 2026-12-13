/// `"1.0.0 (a1b2c3d)"`: a crate version plus the build commit (`GIT_SHA` at build time), if known.
pub fn build_version(crate_version: &str) -> String {
    match option_env!("GIT_SHA").filter(|s| !s.is_empty()) {
        Some(sha) => format!("{crate_version} ({})", &sha[..sha.len().min(12)]),
        None => crate_version.to_string(),
    }
}

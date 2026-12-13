//! Demo-mode read-only gate, default deny (feature 42 §4).

use archypix_common::error::AppError;
use axum::body::Body;
use axum::extract::{OriginalUri, Request};
use axum::http::Method;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

/// POSTs that only read. `*` matches one path segment.
const READ_ONLY_POSTS: &[&str] = &[
    "/api/auth/login",
    "/api/auth/refresh",
    "/api/auth/logout",
    "/api/authenticated/pictures/aggregate",
    "/api/public/shares/*/unlock",
    "/api/public/shares/*/aggregate",
];

/// Writes that are let through only with `"dry_run": true` in their JSON body.
const DRY_RUN_CAPABLE: &[(&str, &str)] = &[
    ("POST", "/api/authenticated/pictures/trash"),
    ("POST", "/api/authenticated/pictures/restore"),
    ("PATCH", "/api/authenticated/pictures/creator"),
    ("PATCH", "/api/authenticated/pictures/exif"),
    ("PATCH", "/api/authenticated/tags"),
];

const MAX_DRY_RUN_BODY: usize = 1 << 20;

pub fn refusal() -> AppError {
    AppError::Custom(403, serde_json::json!({ "error": "demo_read_only" }))
}

pub async fn demo_gate(req: Request, next: Next) -> Response {
    let method = req.method().clone();
    // `nest` strips its prefix from the URI; the original keeps the full path.
    let path = req
        .extensions()
        .get::<OriginalUri>()
        .map_or(req.uri(), |o| &o.0)
        .path()
        .to_owned();
    if is_reading_method(&method) || path.starts_with("/api/worker/") {
        return next.run(req).await;
    }
    if method == Method::POST && READ_ONLY_POSTS.iter().any(|p| matches(p, &path)) {
        return next.run(req).await;
    }
    if DRY_RUN_CAPABLE
        .iter()
        .any(|(m, p)| method.as_str() == *m && path == *p)
    {
        let (parts, body) = req.into_parts();
        let Ok(bytes) = axum::body::to_bytes(body, MAX_DRY_RUN_BODY).await else {
            return refusal().into_response();
        };
        let dry_run = serde_json::from_slice::<serde_json::Value>(&bytes)
            .ok()
            .and_then(|v| v.get("dry_run").and_then(|d| d.as_bool()))
            .unwrap_or(false);
        if dry_run {
            return next.run(Request::from_parts(parts, Body::from(bytes))).await;
        }
    }
    refusal().into_response()
}

fn is_reading_method(m: &Method) -> bool {
    matches!(*m, Method::GET | Method::HEAD | Method::OPTIONS) || m.as_str() == "PROPFIND"
}

fn matches(pattern: &str, path: &str) -> bool {
    let (mut p, mut s) = (pattern.split('/'), path.split('/'));
    loop {
        match (p.next(), s.next()) {
            (None, None) => return true,
            (Some("*"), Some(seg)) if !seg.is_empty() => {}
            (Some(a), Some(b)) if a == b => {}
            _ => return false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::matches;

    #[test]
    fn pattern_matches_one_segment() {
        assert!(matches("/api/public/shares/*/unlock", "/api/public/shares/abc/unlock"));
        assert!(!matches("/api/public/shares/*/unlock", "/api/public/shares//unlock"));
        assert!(!matches("/api/public/shares/*/unlock", "/api/public/shares/a/b/unlock"));
        assert!(!matches("/api/auth/login", "/api/auth/login/x"));
    }
}

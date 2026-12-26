//! First setup (feature 43 §5): a one-time link, printed at start-up, whose holder creates an administrator.

use crate::domain::user::User;
use crate::infra::settings::{self, AdminSetup, keys};
use crate::repository::user::UserRepository;
use crate::services::users::{self, NewUser};
use crate::state::AppState;
use archypix_common::error::AppError;
use archypix_common::settings::Settings;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest, Sha256};

/// SHA-256 of the pending token, in memory only.
pub type PendingSetup = tokio::sync::Mutex<Option<[u8; 32]>>;

fn digest(token: &str) -> [u8; 32] {
    Sha256::digest(token).into()
}

/// Draw the token of this run, if a link is due.
pub async fn draw(state: &AppState) -> Result<Option<String>, AppError> {
    let due = !settings::demo_mode(&state.settings)
        && match state.settings.get(keys::ADMIN_SETUP) {
            AdminSetup::Auto => !UserRepository::any(&state.db).await?,
            AdminSetup::Force => true,
            AdminSetup::Off => false,
        };
    if !due {
        return Ok(None);
    }
    let token = URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>());
    *state.setup.lock().await = Some(digest(&token));
    Ok(Some(token))
}

/// What the server prints for `token`.
pub fn message(settings: &Settings, token: &str) -> String {
    let intro = match settings.get(keys::ADMIN_SETUP) {
        AdminSetup::Force => {
            "ADMIN_SETUP=force: this link creates a new administrator. Unset the variable once done."
        }
        _ => "This server has no account yet. Open this link to create its administrator:",
    };
    let link = format!(
        "/setup#server={}&token={token}",
        settings::public_base_url(settings)
    );
    let (front, hint) = match settings::front_url(settings) {
        Some(front) => (front, ""),
        None => (String::new(), "Open it on your web app, whose address is not known here (FRONT_URL).\n"),
    };
    format!("\n{intro}\n\n    {front}{link}\n\n{hint}It works once. Restarting the server replaces it.\n")
}

/// Whether the login page should send visitors to the server's logs.
pub async fn is_pending(state: &AppState) -> Result<bool, AppError> {
    if state.settings.get(keys::ADMIN_SETUP) != AdminSetup::Auto || state.setup.lock().await.is_none() {
        return Ok(false);
    }
    let taken = UserRepository::any(&state.db).await?;
    if taken {
        account_exists(state).await;
    }
    Ok(!taken)
}

/// An account ends the link for good, even if it is deleted later. `force` is for servers that have some.
pub async fn account_exists(state: &AppState) {
    if state.settings.get(keys::ADMIN_SETUP) != AdminSetup::Force {
        *state.setup.lock().await = None;
    }
}

/// Create the administrator `new` for the holder of `token`. The lock is held throughout: one claim at a time.
pub async fn claim(state: &AppState, token: &str, new: NewUser<'_>) -> Result<User, AppError> {
    let mut pending = state.setup.lock().await;
    let Some(expected) = *pending else {
        return Err(users::gone());
    };
    if digest(token) != expected {
        return Err(AppError::Forbidden("Wrong setup token".to_string()));
    }
    let new = NewUser {
        is_admin: true,
        first_user_only: state.settings.get(keys::ADMIN_SETUP) != AdminSetup::Force,
        ..new
    };
    let created = async {
        if new.first_user_only && UserRepository::any(&state.db).await? {
            return Err(users::gone());
        }
        new.validate()?;
        state.resolver.reserve_username(new.username).await?;
        users::create_user(&state.db, new).await
    }
    .await;
    // Any other failure keeps the token, for another try.
    if matches!(created, Ok(_) | Err(AppError::Custom(410, _))) {
        *pending = None;
    }
    let user = created?;
    drop(pending);
    tracing::info!(username = %user.username, "administrator created with the setup link");
    users::welcome(state, user.id).await;
    Ok(user)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infra::settings::test_settings_with;

    #[test]
    fn the_link_opens_the_web_app() {
        let link = |env: &[(&str, &str)]| message(&test_settings_with(env), "tok");
        let end = "/setup#server=http://backend.test.com&token=tok\n";
        let origins = ("CORS_ORIGINS", "*,https://app.test.com");
        assert!(link(&[origins]).contains(&format!("    https://app.test.com{end}")));
        let front = ("FRONT_URL", "https://test.com/photos/");
        assert!(link(&[origins, front]).contains(&format!("    https://test.com/photos{end}")));
        assert!(link(&[("CORS_ORIGINS", "*")]).contains(&format!("    {end}")));
        assert!(link(&[("ADMIN_SETUP", "force")]).contains("ADMIN_SETUP=force"));
    }
}

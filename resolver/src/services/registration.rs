//! Registration-mode enforcement + invite redemption for the resolver's `/api/public/register`
//! (feature 23 §6). In resolver mode the resolver is authoritative; the backend accepts every
//! forwarded signup. Shares the mode/invite domain logic with the standalone backend via
//! `common::registration`.

use crate::config::{Config, setting_keys as sk};
use crate::repository;
use archypix_common::error::AppError;
use archypix_common::registration::{Invite, RegistrationError, authorize_registration};
use chrono::Utc;
use sqlx::PgPool;

fn map_err(e: RegistrationError) -> AppError {
    AppError::BadRequest(e.to_string())
}

/// Whether the current mode lets this signup through, and the invite it would use.
pub async fn check(
    db: &PgPool,
    config: &Config,
    code: Option<&str>,
) -> Result<Option<Invite>, AppError> {
    let code = code.map(str::trim).filter(|c| !c.is_empty());
    let invite = match code {
        Some(c) => repository::get_invite(db, c).await?,
        None => None,
    };
    let mode = config.get(sk::REGISTRATION_MODE);
    let invite = authorize_registration(mode, invite.as_ref(), code.is_some(), Utc::now());
    Ok(invite.map_err(map_err)?.cloned())
}

/// Use the invite of [`check`], atomically: another signup may have taken its last use since.
pub async fn redeem(
    db: &PgPool,
    config: &Config,
    invite: Option<&Invite>,
) -> Result<Option<Invite>, AppError> {
    let used = match invite {
        Some(invite) => repository::redeem_invite(db, &invite.code).await?,
        None => None,
    };
    if used.is_none() && config.get(sk::REGISTRATION_MODE).requires_invite() {
        return Err(map_err(RegistrationError::InviteExhausted));
    }
    Ok(used)
}

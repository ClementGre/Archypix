use super::listing::truthful_cache_ttl;
use super::*;
use crate::clients::federation::{FederationClient, RemotePresign};
use crate::domain::picture::Picture;
use crate::infra::redis::{Cache, RedisKey};
use crate::infra::s3::Storage;
use crate::infra::settings::keys;
use crate::repository::picture::PictureRepository;
use crate::repository::share_announcement::ShareAnnouncementRepository;
use crate::repository::tag::TagRepository;
use crate::services::users::find_local_user_id;
use archypix_common::error::AppError;
use archypix_common::settings::Settings;
use archypix_common::transfer::PeerRead;
use sqlx::PgPool;
use tracing::trace;
use uuid::Uuid;

#[tracing::instrument(skip(db, cache, storage, settings, federation), fields(user_id = %local_user_id, picture_id = %picture_id))]
pub async fn presign_picture_variant(
    db: &PgPool,
    cache: &dyn Cache,
    storage: &dyn Storage,
    settings: &Settings,
    federation: &FederationClient,
    local_user_id: Uuid,
    picture_id: Uuid,
    variant: PictureVariant,
) -> Result<Option<String>, AppError> {
    let pic = PictureRepository::find_by_id(db, picture_id)
        .await?
        .ok_or(AppError::NotFound)?;

    if pic.local_user_id != local_user_id {
        return Err(AppError::NotFound);
    }

    presign_variant_for_picture(db, cache, storage, settings, federation, &pic, variant).await
}

/// Presign one already-authorized picture at `variant` for a client. Shared by the authenticated
/// `presign_picture_variant` (ownership-gated) and the public-share presign (coverage-gated) — the
/// caller does the authorization, this does the S3 work + cache. Returns `None` for a thumbnail variant
/// that doesn't exist yet.
#[tracing::instrument(skip(db, cache, storage, settings, federation, pic), fields(picture_id = %pic.id))]
pub async fn presign_variant_for_picture(
    db: &PgPool,
    cache: &dyn Cache,
    storage: &dyn Storage,
    settings: &Settings,
    federation: &FederationClient,
    pic: &Picture,
    variant: PictureVariant,
) -> Result<Option<String>, AppError> {
    if !variant_exists(pic, variant) {
        return Ok(None);
    }

    // Single cache check for all picture types (owned, same-backend share, cross-instance share).
    let key = RedisKey::PictureUrl(pic.id, variant.as_str());
    if let Some(url) = cache.get_str(key).await? {
        trace!("presign cache hit");
        return Ok(Some(url));
    }

    // The remote expiry (if any) bounds the cache lifetime (§10).
    let (url, remote_expires_at) = match locate_bytes(db, cache, settings, pic).await? {
        PictureBytes::Local(owner_id, id) => {
            let at = variant.locate(settings, owner_id, id);
            (storage.presign_get(&at.bucket, &at.key).await?, None)
        }
        PictureBytes::Remote(token) => {
            let remote = presign_at_owner(federation, pic, token, variant).await?;
            (remote.url, remote.expires_at)
        }
    };

    let ttl = settings
        .get(keys::S3_PRESIGN_TTL_SECS)
        .saturating_sub(settings.get(keys::S3_PRESIGN_CACHE_MARGIN_SECS));
    let cache_ttl = truthful_cache_ttl(ttl, remote_expires_at);
    if cache_ttl > 0 {
        let key = RedisKey::PictureUrl(pic.id, variant.as_str());
        cache.set_str_ex(key, &url, cache_ttl).await?;
    }
    Ok(Some(url))
}

/// A URL for a worker to read, and the rules it must follow when another instance named that URL.
#[derive(Debug)]
pub struct WorkerRead {
    pub url: String,
    pub peer: Option<PeerRead>,
}

/// [`presign_variant_for_picture`] for a worker: own storage through `S3_WORKERS_ENDPOINT`, no cache.
#[tracing::instrument(skip(db, cache, storage, settings, federation, pic), fields(picture_id = %pic.id))]
pub async fn presign_for_worker(
    db: &PgPool,
    cache: &dyn Cache,
    storage: &dyn Storage,
    settings: &Settings,
    federation: &FederationClient,
    pic: &Picture,
    variant: PictureVariant,
) -> Result<Option<WorkerRead>, AppError> {
    if !variant_exists(pic, variant) {
        return Ok(None);
    }
    Ok(Some(match locate_bytes(db, cache, settings, pic).await? {
        PictureBytes::Local(owner_id, id) => {
            let at = variant.locate(settings, owner_id, id);
            WorkerRead { url: storage.presign_get_worker(&at.bucket, &at.key).await?, peer: None }
        }
        PictureBytes::Remote(token) => {
            let remote = presign_at_owner(federation, pic, token, variant).await?;
            federation.outbound().check(&remote.url).await?;
            WorkerRead {
                url: remote.url,
                peer: Some(PeerRead {
                    allowed_networks: settings.get(keys::FEDERATION_ALLOWED_PRIVATE_NETWORKS),
                    https_only: settings.get(keys::FEDERATION_USE_HTTPS),
                }),
            }
        }
    }))
}

/// No thumbnail to presign (pending, or a non-thumbnailable format) → the client shows a file-type
/// placeholder. The `original` always exists.
fn variant_exists(pic: &Picture, variant: PictureVariant) -> bool {
    !variant.is_thumbnail() || pic.thumbnails_generated_at.is_some()
}

/// Ask the owner's backend, authorised by the picture's own token. A transient owner-unreachable
/// failure surfaces as `503` (§3.3), distinct from "no thumbnail exists", so the frontend can retry.
async fn presign_at_owner(
    federation: &FederationClient,
    pic: &Picture,
    token: Uuid,
    variant: PictureVariant,
) -> Result<RemotePresign, AppError> {
    federation
        .presign_remote_pictures(
            pic.owner_username.as_deref().unwrap_or_default(),
            pic.owner_instance_domain.as_deref().unwrap_or_default(),
            &[(token, variant.as_str())],
        )
        .await?
        .remove(&token)
        .ok_or_else(|| {
            AppError::InternalServerError(format!(
                "Remote backend did not return presigned URL for picture {}",
                pic.id
            ))
        })
}

/// Where a picture's bytes are read from.
pub(super) enum PictureBytes {
    /// This backend's storage, as this picture of this user.
    Local(Uuid, Uuid),
    /// The owner's backend, which presigns against this token.
    Remote(Uuid),
}

/// Locate `pic`'s bytes. A received row only names its owner; the grant is the token, checked here
/// for an owner on this backend and by the owner's backend otherwise. `401` without one.
pub(super) async fn locate_bytes(
    db: &PgPool,
    cache: &dyn Cache,
    settings: &Settings,
    pic: &Picture,
) -> Result<PictureBytes, AppError> {
    if pic.is_owned() {
        return Ok(PictureBytes::Local(pic.local_user_id, pic.id));
    }
    let no_grant =
        || AppError::Unauthorized(format!("No active presign token for picture {}", pic.id));
    // The resolver setup allows multiple backends per global domain; the lookup is cached.
    let owner_is_local = find_local_user_id(
        cache,
        db,
        settings,
        pic.owner_username.as_deref().unwrap_or_default(),
        pic.owner_instance_domain.as_deref().unwrap_or_default(),
    )
    .await?
    .is_some();
    if owner_is_local {
        let (owner_id, original_id) =
            ShareAnnouncementRepository::find_granted_originals(db, &[pic.id])
                .await?
                .remove(&pic.id)
                .ok_or_else(no_grant)?;
        return Ok(PictureBytes::Local(owner_id, original_id));
    }
    TagRepository::find_active_picture_token(db, pic.id)
        .await?
        .map(PictureBytes::Remote)
        .ok_or_else(no_grant)
}

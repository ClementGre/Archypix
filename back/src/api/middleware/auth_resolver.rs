use super::bearer_token;
use crate::domain::auth::{JwtClaims, TokenType};
use crate::infra::settings::keys;
use crate::state::AppState;
use archypix_common::error::AppError;
use axum::extract::FromRequestParts;
use axum::http::request::Parts;

/// Guard for the backend's `/api/resolver/*` provisioning endpoints: the backend-signed
/// `ResolverDelegation` token the resolver got from the last heartbeat (feature 23 §3.3). The shared
/// resolver secret is not accepted: every other backend of the fleet holds it.
#[derive(Clone, Debug)]
pub struct AuthResolver {
    pub claims: JwtClaims,
}

impl FromRequestParts<AppState> for AuthResolver {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        if !state.settings.get(keys::USE_RESOLVER) {
            return Err(AppError::Unauthorized(
                "Resolver is disabled on this backend. Set USE_RESOLVER=true and RESOLVER_JWT_SECRET to enable it.".to_string(),
            ));
        }

        let token = bearer_token(&parts.headers)?;

        let claims = state
            .jwt
            .decode(&token, &state.settings.get(keys::BACK_DOMAIN))?;
        if claims.token_type != TokenType::ResolverDelegation {
            return Err(AppError::Unauthorized(
                "Invalid token type for resolver access".to_string(),
            ));
        }
        Ok(AuthResolver { claims })
    }
}

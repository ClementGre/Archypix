//! The key a backend proves its identity to the resolver with (feature 23 §3.1). Every backend of a
//! fleet holds the shared secret; this one is its own, and the resolver only ever sees the public half.

use crate::auth::AuthError;
use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};
use chrono::Utc;
use jsonwebtoken::errors::{Error, ErrorKind};
use jsonwebtoken::{Algorithm, DecodingKey, EncodingKey, Header, Validation, decode, encode};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const PROOF_HEADER: &str = "x-archypix-backend-proof";
const TTL_SECS: i64 = 300;

#[derive(Clone)]
pub struct BackendKey {
    private: EncodingKey,
    public: String,
}

#[derive(Serialize, Deserialize)]
pub struct Proof {
    /// The signing backend's domain.
    pub iss: String,
    aud: String,
    exp: i64,
    /// Public key (hex) this very token verifies with. Trusting it is up to whoever knows the backend.
    pub key: String,
}

impl BackendKey {
    /// Derived from the backend's `JWT_SECRET`: nothing to store or configure.
    pub fn derive(jwt_secret: &str) -> Result<Self, AuthError> {
        let invalid = || AuthError::Encode(Error::from(ErrorKind::InvalidEddsaKey));
        let seed = Sha256::new()
            .chain_update(b"archypix-resolver-push:")
            .chain_update(jwt_secret)
            .finalize();
        let key = Ed25519KeyPair::from_seed_unchecked(&seed).map_err(|_| invalid())?;
        let der = key.to_pkcs8().map_err(|_| invalid())?;
        Ok(Self {
            private: EncodingKey::from_ed_der(der.as_ref()),
            public: hex(key.public_key().as_ref()),
        })
    }

    pub fn prove(&self, back_domain: &str, global_domain: &str) -> Result<String, AuthError> {
        let proof = Proof {
            iss: back_domain.to_string(),
            aud: global_domain.to_string(),
            exp: Utc::now().timestamp() + TTL_SECS,
            key: self.public.clone(),
        };
        encode(&Header::new(Algorithm::EdDSA), &proof, &self.private).map_err(AuthError::Encode)
    }
}

/// Check that `token` is signed by the key it names, for `global_domain`.
pub fn verify_proof(token: &str, global_domain: &str) -> Result<Proof, AuthError> {
    let claimed = jsonwebtoken::dangerous::insecure_decode::<Proof>(token).map_err(AuthError::Verify)?;
    let key = unhex(&claimed.claims.key)
        .ok_or_else(|| AuthError::Verify(Error::from(ErrorKind::InvalidEddsaKey)))?;
    let mut validation = Validation::new(Algorithm::EdDSA);
    validation.set_audience(&[global_domain]);
    decode::<Proof>(token, &DecodingKey::from_ed_der(&key), &validation)
        .map(|d| d.claims)
        .map_err(AuthError::Verify)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    let pairs = s.as_bytes().chunks(2);
    pairs.map(|p| u8::from_str_radix(std::str::from_utf8(p).ok()?, 16).ok()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_proof_verifies_with_the_key_it_names() {
        let key = BackendKey::derive("secret-one").unwrap();
        let token = key.prove("b1.example.com", "example.com").unwrap();
        let proof = verify_proof(&token, "example.com").unwrap();
        assert_eq!((proof.iss.as_str(), &proof.key), ("b1.example.com", &key.public));
        assert_eq!(BackendKey::derive("secret-one").unwrap().public, key.public);
        assert_ne!(BackendKey::derive("secret-two").unwrap().public, key.public);
        assert!(verify_proof(&token, "other.com").is_err());
    }

    /// Resolvers remember these keys: the same secret must give the same one in every version.
    #[test]
    fn the_key_of_a_secret_never_changes() {
        for (secret, public) in [
            (
                "secret-one",
                "4d4ae84cbec670c8214fbd372982d26b31b42a50036bf31574fb29c3f00e6643",
            ),
            (
                "0123456789abcdef0123456789abcdef",
                "e1479c4f7f07f59416f7330d33a12ac09e4e29da68406dc1eec4fd625aac5f09",
            ),
        ] {
            assert_eq!(BackendKey::derive(secret).unwrap().public, public);
        }
    }

    /// Naming another backend's key does not make its signature.
    #[test]
    fn another_backends_key_cannot_be_claimed() {
        let victim = BackendKey::derive("secret-one").unwrap();
        let mut thief = BackendKey::derive("secret-two").unwrap();
        thief.public = victim.public;
        let token = thief.prove("b1.example.com", "example.com").unwrap();
        assert!(verify_proof(&token, "example.com").is_err());
    }
}

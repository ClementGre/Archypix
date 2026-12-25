//! Resolver background routines (feature 23 §8.3), on the shared `common::routine` framework.
//!
//! - [`StaleBackendPrune`] marks a backend unreachable once its stored delegation token is past
//!   expiry (threshold = the delegation TTL).
//! - [`InviteCleanup`] deletes expired / fully-consumed invites.
//! - [`MappingReconcile`] reconciles `username → backend` mappings against each backend's authoritative
//!   user list (feature 24) — fixing drift the push protocol misses (deleted / moved users).

use crate::clients::BackendClient;
use crate::config::{Config, setting_keys as sk};
use crate::repository::{self, Mapping};
use archypix_common::routine::Routine;
use chrono::{DateTime, TimeDelta, Utc};
use sqlx::PgPool;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::Duration;
use tracing::{info, warn};

pub struct StaleBackendPrune {
    pub db: PgPool,
    pub config: Config,
}

#[async_trait::async_trait]
impl Routine for StaleBackendPrune {
    type Input = ();
    type Key = ();
    fn name(&self) -> &'static str {
        "stale_backend_prune"
    }
    fn key(_: &()) {}
    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(
            self.config.get(sk::STALE_PRUNE_INTERVAL_SECS),
        ))
    }
    fn run_on_startup(&self) -> bool {
        true
    }
    async fn run(&self, _: ()) -> anyhow::Result<()> {
        let n = repository::prune_stale(&self.db).await?;
        if n > 0 {
            info!(
                pruned = n,
                "stale-backend prune: marked backends unreachable"
            );
        }
        Ok(())
    }
}

pub struct InviteCleanup {
    pub db: PgPool,
    pub config: Config,
}

#[async_trait::async_trait]
impl Routine for InviteCleanup {
    type Input = ();
    type Key = ();
    fn name(&self) -> &'static str {
        "invite_cleanup"
    }
    fn key(_: &()) {}
    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(
            self.config.get(sk::INVITE_CLEANUP_INTERVAL_SECS),
        ))
    }
    async fn run(&self, _: ()) -> anyhow::Result<()> {
        let n = repository::cleanup_invites(&self.db).await?;
        if n > 0 {
            info!(
                deleted = n,
                "invite cleanup: removed expired/exhausted invites"
            );
        }
        Ok(())
    }
}

/// Reconcile `username → backend` mappings with each **reachable** backend's user list, which catches the
/// deletions and moves no push reports. A backend cannot take a name by listing it: see [`plan`].
///
/// Cache coherence is left to the moka TTL.
pub struct MappingReconcile {
    pub db: PgPool,
    pub config: Config,
    pub backends: BackendClient,
}

#[async_trait::async_trait]
impl Routine for MappingReconcile {
    type Input = ();
    type Key = ();
    fn name(&self) -> &'static str {
        "mapping_reconcile"
    }
    fn key(_: &()) {}
    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(
            self.config.get(sk::MAPPING_RECONCILE_INTERVAL_SECS),
        ))
    }
    fn run_on_startup(&self) -> bool {
        true
    }

    async fn run(&self, _: ()) -> anyhow::Result<()> {
        let started = Utc::now();
        let backends = repository::list_backends(&self.db).await?;

        // Query each reachable backend's authoritative usernames. A backend we fail to reach is simply
        // not part of this pass (its mappings are left untouched).
        let mut per_backend: HashMap<String, HashSet<String>> = HashMap::new();
        for b in backends.iter().filter(|b| b.reachable) {
            match self.backends.get_json(&b.back_domain, "/api/admin/users").await {
                Ok(serde_json::Value::Array(arr)) => {
                    let users: HashSet<String> = arr
                        .iter()
                        .filter_map(|u| u.get("username").and_then(|v| v.as_str()).map(String::from))
                        .collect();
                    per_backend.insert(b.back_domain.clone(), users);
                }
                Ok(_) => warn!(back_domain = %b.back_domain, "mapping reconcile: unexpected /users shape"),
                Err(e) => warn!(back_domain = %b.back_domain, error = %e, "mapping reconcile: user list fetch failed, skipping"),
            }
        }
        if per_backend.is_empty() {
            return Ok(());
        }

        let current = repository::list_mappings(&self.db).await?;
        let settled = started - TimeDelta::minutes(SIGNUP_GRACE_MINUTES);
        let plan = plan(&current, &per_backend, settled);
        for name in &plan.contested {
            warn!(username = %name, "mapping reconcile: several backends claim this name, mapping none");
        }
        for (username, back_domain) in &plan.set {
            repository::upsert_mapping(&self.db, username, back_domain).await?;
        }
        let removed = repository::delete_mappings(&self.db, &plan.remove).await?;
        if !plan.set.is_empty() || removed > 0 {
            info!(set = plan.set.len(), removed, "mapping reconcile: adjusted user mappings");
        }
        Ok(())
    }
}

/// A name is reserved before its account exists: leave a new mapping alone for this long.
const SIGNUP_GRACE_MINUTES: i64 = 10;

#[derive(Debug, Default, PartialEq)]
struct Plan {
    set: Vec<(String, String)>,
    remove: Vec<String>,
    contested: Vec<String>,
}

/// The mapped backend keeps a name while it lists it, could not be queried, or was mapped after
/// `settled`. A name it no longer has, or that nobody had, goes to the only backend that lists it.
fn plan(
    current: &[Mapping],
    listed: &HashMap<String, HashSet<String>>,
    settled: DateTime<Utc>,
) -> Plan {
    let mut claims: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (backend, users) in listed {
        for user in users {
            claims.entry(user).or_default().push(backend);
        }
    }
    let mut plan = Plan::default();
    for m in current {
        let gone = listed.get(&m.back_domain).is_some_and(|users| !users.contains(&m.username));
        if !gone || m.updated_at > settled {
            claims.remove(m.username.as_str());
        } else if claims.get(m.username.as_str()).is_none_or(|c| c.len() > 1) {
            plan.remove.push(m.username.clone());
        }
    }
    for (user, backends) in claims {
        match backends[..] {
            [backend] => plan.set.push((user.to_string(), backend.to_string())),
            _ => plan.contested.push(user.to_string()),
        }
    }
    plan
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_backend_cannot_take_a_name_by_listing_it() {
        let now = Utc::now();
        let mapped = |username: &str, back_domain: &str, minutes: i64| Mapping {
            username: username.to_string(),
            back_domain: back_domain.to_string(),
            updated_at: now - TimeDelta::minutes(minutes),
        };
        let current = [
            mapped("kept", "a", 60),
            mapped("offline", "down", 60),
            mapped("signing-up", "a", 0),
            mapped("moved", "a", 60),
            mapped("deleted", "a", 60),
            mapped("disputed", "a", 60),
        ];
        let users = |names: &[&str]| names.iter().map(|n| n.to_string()).collect();
        let listed = HashMap::from([
            ("a".to_string(), users(&["kept"])),
            ("b".to_string(), users(&["kept", "offline", "signing-up", "moved", "new", "both", "disputed"])),
            ("c".to_string(), users(&["both", "disputed"])),
        ]);
        let set = |n: &str| (n.to_string(), "b".to_string());
        assert_eq!(
            plan(&current, &listed, now - TimeDelta::minutes(10)),
            Plan {
                set: vec![set("moved"), set("new")],
                remove: vec!["deleted".to_string(), "disputed".to_string()],
                contested: vec!["both".to_string(), "disputed".to_string()],
            }
        );
    }
}

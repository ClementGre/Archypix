//! The pipeline announcing to a remote backend: the grant exists before the peer is told of it, and a
//! failed delivery leaves nothing behind (features/02 §4).

use crate::common::{self, federation::seed_backend_url};

use archypix_back::domain::share::ShareStatus;
use archypix_back::infra::redis::{Cache, RedisKey};
use archypix_back::infra::settings::test_settings_with;
use archypix_back::repository::share::{IncomingShareRepository, OutgoingShareRepository};
use archypix_back::repository::share_announcement::ShareAnnouncementRepository;
use archypix_back::routines::RoutineHandle;
use archypix_back::services::federation::receive_pictures_announcement;
use archypix_common::settings::Settings;
use axum::Json;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

pub(crate) static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

/// Alice, on this backend, shares `Shared` with bob@b.test, whose backend is a stub. The stub answers
/// `500` while `down`, logs the messages it takes, and re-shares every picture to carol, on Alice's
/// backend, before it answers.
struct Setup {
    db: PgPool,
    settings: Arc<Settings>,
    cache: Arc<common::InMemoryCache>,
    alice: Uuid,
    carol: Uuid,
    share: Uuid,
    down: Arc<AtomicBool>,
    /// Alice ends her share this way while the stub holds her announcement.
    ends: Arc<Mutex<Option<ShareStatus>>>,
    taken: Arc<Mutex<Vec<Value>>>,
}

impl Setup {
    async fn new(db: &PgPool, future: bool) -> Self {
        let settings =
            test_settings_with(&[("GLOBAL_DOMAIN", "a.test"), ("PIPELINE_RETRY_BACKOFF_SECS", "0")]);
        let cache = Arc::new(common::InMemoryCache::new());
        let alice = common::seed_user(db, "alice", "p").await;
        let carol = common::seed_user(db, "carol", "p").await;
        let share = OutgoingShareRepository::create(
            db, alice, "Shared", "Test share", None, "bob", "b.test", true, false, future, None,
        )
        .await
        .unwrap()
        .id;
        OutgoingShareRepository::set_status(db, share, ShareStatus::PendingFirstAnnouncement)
            .await
            .unwrap();
        let bobs_share = Uuid::new_v4();
        let incoming = IncomingShareRepository::create(
            db, carol, "bob", "b.test", "Test share", None, bobs_share, true, false, true, None, None,
        )
        .await
        .unwrap();
        IncomingShareRepository::set_status(db, incoming.id, ShareStatus::Active).await.unwrap();

        let down = Arc::new(AtomicBool::new(false));
        let ends = Arc::new(Mutex::new(None));
        let taken = Arc::new(Mutex::new(Vec::new()));
        let peer = {
            let (db, settings, cache) = (db.clone(), settings.clone(), cache.clone());
            let (down, ends, taken) = (down.clone(), ends.clone(), taken.clone());
            move |Json(msg): Json<Value>| async move {
                let end = ends.lock().unwrap().take();
                if let Some(status) = end {
                    OutgoingShareRepository::set_status(&db, share, status).await.unwrap();
                    ShareAnnouncementRepository::delete_all_for_share(&db, share).await.unwrap();
                }
                if down.load(Ordering::SeqCst) {
                    return StatusCode::INTERNAL_SERVER_ERROR.into_response();
                }
                taken.lock().unwrap().push(msg.clone());
                if msg["type"] != "pictures_announce" {
                    return Json(json!({ "type": "ack" })).into_response();
                }
                let pictures = serde_json::from_value(msg["pictures"].clone()).unwrap();
                let registered = receive_pictures_announcement(
                    &db, cache.as_ref(), &settings, &RoutineHandle::disconnected(), "b.test", "bob",
                    "b.test", bobs_share, "Shared", pictures,
                )
                .await
                .unwrap();
                Json(json!({ "type": "pictures_announce", "registered": registered })).into_response()
            }
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let app = axum::Router::new().fallback(peer);
        tokio::spawn(async move { axum::serve(listener, app).await });
        let token = json!({ "token": "t", "expires_at": 4_000_000_000_i64 }).to_string();
        cache.set_str_ex(RedisKey::FederationToken("b.test"), &token, 3600).await.unwrap();
        let setup = Self {
            db: db.clone(), settings, cache, alice, carol, share, down, ends, taken,
        };
        seed_backend_url(&setup.cache, "bob", "b.test", &url).await;
        setup
    }

    async fn run(&self) {
        // The client drops a peer's URL after a failure, and there is no resolver here.
        let url = self.cache.get_str(RedisKey::FederationBackend("bob", "b.test")).await.unwrap();
        archypix_back::routines::pipeline::run_once_for_user(
            &self.db,
            &common::federation::make_client(&self.settings, &self.cache),
            self.cache.as_ref(),
            &self.settings,
            &RoutineHandle::disconnected(),
            self.alice,
        )
        .await
        .unwrap();
        seed_backend_url(&self.cache, "bob", "b.test", &url.unwrap()).await;
    }

    async fn tracking(&self) -> Vec<(Uuid, Uuid, bool)> {
        ShareAnnouncementRepository::tracking_for_share(&self.db, self.share, None)
            .await
            .unwrap()
            .into_iter()
            .map(|(picture, token, at)| (picture, token, at.is_some()))
            .collect()
    }

    async fn status(&self) -> ShareStatus {
        let shares = OutgoingShareRepository::list_by_owner(&self.db, self.alice).await.unwrap();
        shares[0].status.clone()
    }
}

/// Bob re-shares to Carol, on Alice's backend, before he has answered Alice.
#[sqlx::test(migrator = "MIGRATOR")]
async fn a_reshare_back_to_the_owners_backend_is_granted_at_once(db: PgPool) {
    let s = Setup::new(&db, true).await;
    common::seed_picture_with_tag(&db, s.alice, "Shared").await;
    s.run().await;
    assert_eq!(common::count_received_pictures(&db, s.carol).await, 1);

    // The active share's incremental pass too.
    common::seed_picture_with_tag(&db, s.alice, "Shared").await;
    s.run().await;
    assert_eq!(common::count_received_pictures(&db, s.carol).await, 2);
    assert_eq!(s.status().await, ShareStatus::Active);
    assert!(s.tracking().await.iter().all(|(_, _, announced)| *announced));
    let taken = s.taken.lock().unwrap().len();
    s.run().await;
    assert_eq!(s.taken.lock().unwrap().len(), taken, "nothing is announced twice");
}

/// An undelivered picture is announced again with the token already recorded, `future = false` included.
#[sqlx::test(migrator = "MIGRATOR")]
async fn a_failed_announce_is_retried_with_the_same_token(db: PgPool) {
    for future in [true, false] {
        sqlx::query("TRUNCATE users CASCADE").execute(&db).await.unwrap();
        let s = Setup::new(&db, future).await;
        let picture = common::seed_picture_with_tag(&db, s.alice, "Shared").await;
        s.down.store(true, Ordering::SeqCst);
        s.run().await;
        let pending = s.tracking().await;
        assert_eq!(pending.len(), 1);
        assert_eq!((pending[0].0, pending[0].2), (picture, false));
        assert_eq!(s.status().await, ShareStatus::PendingFirstAnnouncement);

        s.down.store(false, Ordering::SeqCst);
        s.run().await;
        assert_eq!(s.tracking().await, [(picture, pending[0].1, true)]);
        let sent = s.taken.lock().unwrap()[0]["pictures"][0]["picture_token"].clone();
        assert_eq!(sent, json!(pending[0].1));
        assert_eq!(s.status().await, ShareStatus::Active);
    }
}

/// A picture that leaves the share before it could be delivered loses its grant.
#[sqlx::test(migrator = "MIGRATOR")]
async fn an_undelivered_picture_can_leave_the_share(db: PgPool) {
    let s = Setup::new(&db, false).await;
    let picture = common::seed_picture_with_tag(&db, s.alice, "Shared").await;
    s.down.store(true, Ordering::SeqCst);
    s.run().await;
    sqlx::query("DELETE FROM tags WHERE picture_id = $1").bind(picture).execute(&db).await.unwrap();
    s.run().await;
    assert_eq!(s.tracking().await.len(), 1, "kept until the peer has been told");

    s.down.store(false, Ordering::SeqCst);
    s.run().await;
    assert!(s.tracking().await.is_empty());
    assert_eq!(s.taken.lock().unwrap()[0]["type"], "pictures_unannounce");
    assert_eq!(s.status().await, ShareStatus::Active);
    assert_eq!(common::count_received_pictures(&db, s.carol).await, 0);
}

/// A share ended while its announcement is on its way stays ended, whatever the peer answers, and its
/// tokens open nothing.
#[sqlx::test(migrator = "MIGRATOR")]
async fn an_announcement_in_flight_does_not_revive_an_ended_share(db: PgPool) {
    for status in [ShareStatus::Revoked, ShareStatus::Tombstoned] {
        for (first, answered) in [(true, true), (true, false), (false, true), (false, false)] {
            sqlx::query("TRUNCATE users CASCADE").execute(&db).await.unwrap();
            let s = Setup::new(&db, true).await;
            if !first {
                common::seed_picture_with_tag(&db, s.alice, "Shared").await;
                s.run().await;
                assert_eq!(s.status().await, ShareStatus::Active);
            }
            common::seed_picture_with_tag(&db, s.alice, "Shared").await;
            s.down.store(!answered, Ordering::SeqCst);
            *s.ends.lock().unwrap() = Some(status.clone());
            s.run().await;
            assert!(s.ends.lock().unwrap().is_none(), "the announcement was sent");
            assert_eq!(s.status().await, status);
            assert!(s.tracking().await.is_empty());

            s.down.store(false, Ordering::SeqCst);
            let taken = s.taken.lock().unwrap().len();
            s.run().await;
            assert_eq!(s.taken.lock().unwrap().len(), taken, "nothing more is announced");
        }
    }
}

/// Should a token row outlive its share, it opens nothing.
#[sqlx::test(migrator = "MIGRATOR")]
async fn the_tokens_of_an_ended_share_open_nothing(db: PgPool) {
    let s = Setup::new(&db, true).await;
    let picture = common::seed_picture_with_tag(&db, s.alice, "Shared").await;
    s.run().await;
    let token = s.tracking().await[0].1;
    let opens = async || {
        let found = ShareAnnouncementRepository::find_picture_by_token(&db, token).await.unwrap();
        let batch = ShareAnnouncementRepository::find_pictures_by_tokens(&db, &[token]).await.unwrap();
        let named = ShareAnnouncementRepository::is_granted(&db, token, s.alice, &picture.to_string())
            .await
            .unwrap();
        let received: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM pictures WHERE local_user_id = $1")
            .bind(s.carol)
            .fetch_all(&db)
            .await
            .unwrap();
        let originals = ShareAnnouncementRepository::find_granted_originals(&db, &received);
        [found.is_some(), !batch.is_empty(), named, !originals.await.unwrap().is_empty()]
    };
    assert_eq!(opens().await, [true; 4]);
    OutgoingShareRepository::set_status(&db, s.share, ShareStatus::Revoked).await.unwrap();
    assert_eq!(s.tracking().await.len(), 1);
    assert_eq!(opens().await, [false; 4]);
    OutgoingShareRepository::set_status(&db, s.share, ShareStatus::Active).await.unwrap();
    assert_eq!(s.status().await, ShareStatus::Revoked);
}

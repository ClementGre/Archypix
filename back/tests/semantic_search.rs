//! Semantic search (feature 40 phase 9): `semantic` / `similar_to` with `sort=semantic_near` on
//! `GET /pictures`, its composition with filters and selections, and the `similar_to` rule leaf.
//! Stub text and image vectors: a picture embedded as `text_vector(p)` is nearest to the query `p`.

mod common;

use archypix_back::domain::grouping::concepts::prompt_score;
use archypix_back::domain::hierarchy::TagPredicate;
use archypix_back::domain::tag::TagPath;
use archypix_back::repository::picture::{
    PictureListFilter, PictureRepository, PictureSortField, ResolvedSelection, SemanticNear,
};
use archypix_back::repository::tag::TagRepository;
use axum::http::StatusCode;
use common::{mix, text_vector};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

fn ids(page: &Value) -> Vec<Uuid> {
    page["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap().parse().unwrap())
        .collect()
}

fn scores(page: &Value) -> Vec<f64> {
    page["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["score"].as_f64().unwrap())
        .collect()
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

struct Library {
    user: Uuid,
    near: Uuid,
    mid: Uuid,
    far: Uuid,
    unanalysed: Uuid,
}

/// Three analysed pictures at decreasing similarity to "dog on a beach", plus an unanalysed one.
async fn library(db: &PgPool) -> Library {
    let user = common::seed_user(db, "alice", "pass").await;
    let q = text_vector("dog on a beach");
    let near =
        common::seed_analysed_picture(db, user, "near", mix(&q, &text_vector("n"), 0.1)).await;
    let mid = common::seed_analysed_picture(db, user, "mid", mix(&q, &text_vector("m"), 0.5)).await;
    let far = common::seed_analysed_picture(db, user, "far", text_vector("forest")).await;
    let unanalysed = common::seed_thumbnailed_picture(db, user, "none").await;
    Library {
        user,
        near,
        mid,
        far,
        unanalysed,
    }
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn semantic_ranks_nearest_first_and_excludes_unanalysed(db: PgPool) {
    let l = library(&db).await;
    let api = common::Api::new(&db, "alice", l.user);
    let (s, page) = api
        .call(
            "GET",
            "/pictures?semantic=dog%20on%20a%20beach&sort=semantic_near&order=asc".into(),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{page}");
    assert_eq!(ids(&page), [l.near, l.mid, l.far], "order is ignored");
    assert_eq!(page["total"], 3);
    let q = text_vector("dog on a beach");
    let expected = prompt_score(&q, &mix(&q, &text_vector("n"), 0.1)) as f64;
    assert!(
        (scores(&page)[0] - expected).abs() < 1e-3,
        "the concept_score value"
    );
    assert!(scores(&page).windows(2).all(|w| w[0] >= w[1]));

    // Without the sort, no score and every row.
    let (_, page) = api.call("GET", "/pictures".into(), None).await;
    assert!(ids(&page).contains(&l.unanalysed));
    assert!(page["items"][0].get("score").is_none());
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn semantic_composes_with_a_tag_filter(db: PgPool) {
    let l = library(&db).await;
    TagRepository::batch_assign(&db, l.user, &[l.mid, l.far, l.unanalysed], &["Trip".into()])
        .await
        .unwrap();
    let api = common::Api::new(&db, "alice", l.user);
    let (s, page) = api
        .call(
            "GET",
            "/pictures?semantic=dog%20on%20a%20beach&sort=semantic_near&include_tags=Trip&page_size=1&page=2"
                .into(),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{page}");
    assert_eq!(ids(&page), [l.far], "the second page of [mid, far]");
    assert_eq!(page["total"], 2);
}

/// The analysed arm sits in the shared filters, so a count and a selection agree with the list.
#[sqlx::test(migrator = "MIGRATOR")]
async fn semantic_filter_counts_and_selects_like_the_list(db: PgPool) {
    let l = library(&db).await;
    TagRepository::batch_assign(&db, l.user, &[l.mid, l.far, l.unanalysed], &["Trip".into()])
        .await
        .unwrap();
    let filter = PictureListFilter {
        page: 1,
        page_size: 50,
        sort: PictureSortField::SemanticNear,
        semantic: Some(SemanticNear::Text(text_vector("dog on a beach"))),
        predicate: Some(TagPredicate {
            include: vec![TagPath::parse("Trip", false).unwrap()],
            ..TagPredicate::all()
        }),
        ..Default::default()
    };
    let (items, total) = PictureRepository::list(&db, l.user, &filter).await.unwrap();
    assert_eq!(
        items.iter().map(|p| p.id).collect::<Vec<_>>(),
        [l.mid, l.far]
    );
    assert_eq!(total, 2);
    assert_eq!(
        PictureRepository::count(&db, l.user, &filter)
            .await
            .unwrap(),
        2
    );
    let sel = ResolvedSelection {
        filter: Some(filter),
        include_ids: vec![l.near],
        exclude_ids: vec![l.far],
    };
    assert_eq!(
        PictureRepository::count_selection(&db, l.user, &sel)
            .await
            .unwrap(),
        2,
        "(mid ∪ near) \\ far"
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn similar_to_ranks_by_the_reference_picture(db: PgPool) {
    let l = library(&db).await;
    let api = common::Api::new(&db, "alice", l.user);
    let (s, page) = api
        .call(
            "GET",
            format!("/pictures?similar_to={}&sort=semantic_near", l.mid),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{page}");
    assert_eq!(
        ids(&page),
        [l.mid, l.near, l.far],
        "the reference itself first"
    );
    assert!(
        (scores(&page)[0] - 1.0).abs() < 1e-2,
        "the similar_to value"
    );

    let (s, _) = api
        .call(
            "GET",
            format!("/pictures?similar_to={}&sort=semantic_near", l.unanalysed),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::CONFLICT);
    let bob = common::seed_user(&db, "bob", "pass").await;
    let theirs = common::seed_analysed_picture(&db, bob, "bob", text_vector("x")).await;
    let (s, _) = api
        .call(
            "GET",
            format!("/pictures?similar_to={theirs}&sort=semantic_near"),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn semantic_params_and_sort_go_together(db: PgPool) {
    let l = library(&db).await;
    let api = common::Api::new(&db, "alice", l.user);
    for uri in [
        "/pictures?sort=semantic_near".to_string(),
        "/pictures?semantic=dog".to_string(),
        format!("/pictures?similar_to={}&sort=captured_at", l.near),
        format!(
            "/pictures?semantic=dog&similar_to={}&sort=semantic_near",
            l.near
        ),
        "/pictures?semantic=%20&sort=semantic_near".to_string(),
    ] {
        let (s, _) = api.call("GET", uri.clone(), None).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{uri}");
    }
}

async fn tags_of(db: &PgPool, picture: Uuid) -> Vec<String> {
    sqlx::query_scalar("SELECT tag_path::text FROM tags WHERE picture_id = $1 ORDER BY 1")
        .bind(picture)
        .fetch_all(db)
        .await
        .unwrap()
}

/// The leaf matches on its threshold; a reference must be the user's and analysed at save; a
/// reference that loses its analysis blocks the service, which keeps its tags.
#[sqlx::test(migrator = "MIGRATOR")]
async fn similar_to_rule_leaf(db: PgPool) {
    let l = library(&db).await;
    let api = common::Api::new(&db, "alice", l.user);
    let rule = |reference: Uuid| {
        json!({"service_type": "rule", "config": {"rules": [{
            "predicate": {"similar_to": {"picture_id": reference, "min": 0.9}},
            "assign_tag": "Like.Near"
        }]}})
    };
    let (s, _) = api
        .call("POST", "/tagging-services".into(), Some(rule(l.unanalysed)))
        .await;
    assert_eq!(s, StatusCode::CONFLICT, "a reference must be analysed");
    let (s, _) = api
        .call(
            "POST",
            "/tagging-services".into(),
            Some(rule(Uuid::new_v4())),
        )
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, svc) = api
        .call("POST", "/tagging-services".into(), Some(rule(l.near)))
        .await;
    assert_eq!(s, StatusCode::OK, "{svc}");

    let q = text_vector("dog on a beach");
    let near = mix(&q, &text_vector("n"), 0.1);
    let close = mix(&near, &text_vector("c"), 0.05);
    assert!(dot(&near, &close) > 0.9 && dot(&near, &mix(&q, &text_vector("m"), 0.5)) < 0.9);
    let close = common::seed_analysed_picture(&db, l.user, "close", close).await;
    common::run_pipeline(&db, l.user).await;
    for (p, tagged) in [
        (l.near, true),
        (close, true),
        (l.mid, false),
        (l.far, false),
        (l.unanalysed, false),
    ] {
        assert_eq!(tags_of(&db, p).await == ["Like.Near"], tagged, "{p}");
    }

    // The reference is purged: the rule fails closed and keeps its tags.
    sqlx::query("DELETE FROM pictures WHERE id = $1")
        .bind(l.near)
        .execute(&db)
        .await
        .unwrap();
    sqlx::query("UPDATE pictures SET last_pipeline_run_at = NULL WHERE local_user_id = $1")
        .bind(l.user)
        .execute(&db)
        .await
        .unwrap();
    common::run_pipeline(&db, l.user).await;
    assert_eq!(tags_of(&db, close).await, ["Like.Near"]);
    let error: Option<String> =
        sqlx::query_scalar("SELECT last_error_msg FROM tagging_services WHERE id = $1::text::uuid")
            .bind(svc["id"].as_str().unwrap())
            .fetch_one(&db)
            .await
            .unwrap();
    assert!(error.is_some_and(|e| e.contains("similar_to")));
}

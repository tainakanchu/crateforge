//! 操作履歴 (#126) の API テスト: API 経由の書き込みが source=api で 1 リクエスト 1 件として
//! 記録されること、`/api/activity*` の一覧・詳細・Undo。

use super::*;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::{json, Value};
use tower::ServiceExt;

const LAN_TOKEN: &str = "lan-token";

fn setup() -> (tempfile::TempDir, Router) {
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::Database::open(dir.path()).unwrap();
    for (tid, name) in [(1, "One"), (2, "Two"), (3, "Three")] {
        db.conn
            .execute(
                "INSERT INTO tracks (track_id, persistent_id, name, artist, genre, year, rating, file_exists)
                 VALUES (?1, printf('%016X', ?1), ?2, 'A', 'House', 2000, 60, 1)",
                rusqlite::params![tid, name],
            )
            .unwrap();
    }
    let tokens = crate::devices::ValidTokens::default();
    tokens.insert(LAN_TOKEN.to_string());
    let app = router(ApiState::new(
        crate::app_ctx::AppCtx::for_test(dir.path()),
        ApiServices {
            tokens,
            ..Default::default()
        },
    ));
    (dir, app)
}

async fn send(
    app: &Router,
    method: &str,
    uri: &str,
    body: Option<Value>,
    lan: bool,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if lan {
        builder = builder.header("X-API-Token", LAN_TOKEN);
    }
    let mut request = match body {
        Some(b) => builder
            .header("content-type", "application/json")
            .body(Body::from(b.to_string()))
            .unwrap(),
        None => builder.body(Body::empty()).unwrap(),
    };
    if lan {
        request
            .extensions_mut()
            .insert(axum::extract::ConnectInfo(SocketAddr::from((
                [192, 168, 1, 50],
                54321,
            ))));
    }
    let resp = app.clone().oneshot(request).await.unwrap();
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, value)
}

async fn req(app: &Router, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
    send(app, method, uri, body, false).await
}

async fn items(app: &Router) -> Vec<Value> {
    let (status, body) = req(app, "GET", "/api/activity", None).await;
    assert_eq!(status, StatusCode::OK);
    body["items"].as_array().unwrap().clone()
}

fn db(dir: &tempfile::TempDir) -> crate::db::Database {
    crate::db::Database::open(dir.path()).unwrap()
}

// covers: activity.oneEntryPerOperation, activity.undoIsFinal
#[tokio::test]
async fn api_writes_are_recorded_one_entry_per_request() {
    let (dir, app) = setup();

    let (s, _) = req(
        &app,
        "PATCH",
        "/api/tracks/1",
        Some(json!({ "name": "Uno" })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let (s, _) = req(
        &app,
        "PATCH",
        "/api/tracks",
        Some(json!({ "trackIds": [1, 2, 3], "edit": { "year": 1999 } })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let (s, _) = req(
        &app,
        "PATCH",
        "/api/tracks/batch",
        Some(json!([
            { "trackId": 1, "edit": { "bpm": 120 } },
            { "trackId": 2, "edit": { "bpm": 124 } }
        ])),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let (s, _) = req(
        &app,
        "POST",
        "/api/tracks/1/rating",
        Some(json!({ "rating": 100 })),
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, _) = req(
        &app,
        "POST",
        "/api/tracks/tags/add",
        Some(json!({ "trackIds": [1, 2], "tag": "Taiwan" })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let (s, _) = req(
        &app,
        "POST",
        "/api/tracks/genre-tags/add",
        Some(json!({ "trackIds": [3], "tag": "Techno" })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);

    let list = items(&app).await;
    let kinds: Vec<(&str, i64)> = list
        .iter()
        .map(|a| {
            (
                a["kind"].as_str().unwrap(),
                a["itemCount"].as_i64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        kinds,
        vec![
            ("genre_tags", 1),
            ("tags", 2),
            ("rating", 1),
            ("track_edit", 2),
            ("track_edit", 3),
            ("track_edit", 1),
        ]
    );
    for a in &list {
        assert_eq!(a["source"], "api");
        assert_eq!(a["undoState"], "available");
    }
    assert_eq!(list[1]["summary"], "2 曲: タグ「Taiwan」を追加");

    // 一括 PATCH の Undo で 3 曲とも戻る。
    let bulk_id = list[4]["id"].as_i64().unwrap();
    let (s, body) = req(&app, "POST", &format!("/api/activity/{bulk_id}/undo"), None).await;
    assert_eq!(s, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "undone");
    assert_eq!(body["reverted"], 3);
    assert_eq!(body["activity"]["kind"], "undo");
    assert_eq!(body["activity"]["undoOf"], bulk_id);
    for id in 1..=3 {
        assert_eq!(
            db(&dir).get_track_by_track_id(id).unwrap().unwrap().year,
            Some(2000)
        );
    }
    // 二度目は 409。
    let (s, _) = req(&app, "POST", &format!("/api/activity/{bulk_id}/undo"), None).await;
    assert_eq!(s, StatusCode::CONFLICT);
    let (s, _) = req(&app, "POST", "/api/activity/99999/undo", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

// covers: activity.recordsOnlyActualChanges, activity.conflictRejectsByDefault
#[tokio::test]
async fn detail_conflict_and_partial_undo() {
    let (dir, app) = setup();
    req(
        &app,
        "PATCH",
        "/api/tracks/1",
        Some(json!({ "name": "Uno", "year": 2010 })),
    )
    .await;
    let id = items(&app).await[0]["id"].as_i64().unwrap();

    let (s, d) = req(&app, "GET", &format!("/api/activity/{id}"), None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        d["changes"][0],
        json!({ "target": "Uno", "field": "name", "before": "One", "after": "Uno" })
    );
    let (s, _) = req(&app, "GET", "/api/activity/424242", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);

    // あとから名前だけ変えた → 既定は 409 + 衝突一覧、何も書かない。
    req(
        &app,
        "PATCH",
        "/api/tracks/1",
        Some(json!({ "name": "Ichi" })),
    )
    .await;
    let (s, body) = req(&app, "POST", &format!("/api/activity/{id}/undo"), None).await;
    assert_eq!(s, StatusCode::CONFLICT);
    assert_eq!(body["revertable"], 1);
    assert_eq!(
        body["conflicts"],
        json!([{ "target": "Uno", "field": "name", "expected": "Uno", "current": "Ichi", "reason": "changed" }])
    );
    assert_eq!(
        db(&dir).get_track_by_track_id(1).unwrap().unwrap().year,
        Some(2010)
    );

    // partial: 年だけ戻す。
    let (s, body) = req(
        &app,
        "POST",
        &format!("/api/activity/{id}/undo"),
        Some(json!({ "partial": true })),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{body}");
    assert_eq!(
        (body["reverted"].as_i64(), body["skipped"].as_i64()),
        (Some(1), Some(1))
    );
    let t = db(&dir).get_track_by_track_id(1).unwrap().unwrap();
    assert_eq!((t.name.as_deref(), t.year), (Some("Ichi"), Some(2000)));
}

// covers: activity.playlistChangesUndo
#[tokio::test]
async fn playlist_api_ops_are_recorded_and_undone() {
    let (dir, app) = setup();
    let (s, created) = req(
        &app,
        "POST",
        "/api/playlists",
        Some(json!({ "name": "Set" })),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED);
    let pid = created["playlistId"].as_i64().unwrap();
    req(
        &app,
        "POST",
        &format!("/api/playlists/{pid}/tracks"),
        Some(json!({ "trackIds": [1, 2, 3] })),
    )
    .await;
    req(
        &app,
        "DELETE",
        &format!("/api/playlists/{pid}/tracks/2"),
        None,
    )
    .await;
    req(
        &app,
        "PUT",
        &format!("/api/playlists/{pid}/tracks"),
        Some(json!({ "trackIds": [3, 2] })),
    )
    .await;
    req(
        &app,
        "PATCH",
        &format!("/api/playlists/{pid}"),
        Some(json!({ "name": "Set 2" })),
    )
    .await;
    req(&app, "DELETE", &format!("/api/playlists/{pid}"), None).await;

    let list = items(&app).await;
    let summaries: Vec<&str> = list
        .iter()
        .map(|a| a["summary"].as_str().unwrap())
        .collect();
    assert_eq!(
        summaries,
        vec![
            "プレイリスト「Set 2」を削除",
            "プレイリスト名「Set」→「Set 2」",
            "「Set」の曲を置き換え",
            "「Set」から 1 曲を削除",
            "「Set」に 3 曲を追加",
            "プレイリスト「Set」を作成",
        ]
    );

    // 削除 → 名前変更 → 全置換 の順に戻す。
    for a in &list[..3] {
        let id = a["id"].as_i64().unwrap();
        let (s, body) = req(&app, "POST", &format!("/api/activity/{id}/undo"), None).await;
        assert_eq!(s, StatusCode::OK, "{} {body}", a["summary"]);
    }
    let d = db(&dir);
    let persistent_id = created["persistentId"].as_str().unwrap();
    let p = d
        .get_playlist_by_persistent_id(persistent_id)
        .unwrap()
        .unwrap();
    assert_eq!(p.name, "Set");
    assert_eq!(
        d.get_static_playlist_track_ids(p.playlist_id).unwrap(),
        vec![1, 3]
    );
}

/// LAN からは一覧・詳細は読めるが、Undo は 403 (PATCH /api/tracks と同じくループバック専用)。
// covers: activity.lanCannotUndo
#[tokio::test]
async fn lan_can_read_but_not_undo() {
    let (_dir, app) = setup();
    req(
        &app,
        "POST",
        "/api/tracks/1/rating",
        Some(json!({ "rating": 100 })),
    )
    .await;
    let id = items(&app).await[0]["id"].as_i64().unwrap();
    let (s, body) = send(&app, "GET", "/api/activity", None, true).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(body["items"].as_array().unwrap().len(), 1);
    let (s, _) = send(&app, "GET", &format!("/api/activity/{id}"), None, true).await;
    assert_eq!(s, StatusCode::OK);
    let (s, _) = send(
        &app,
        "POST",
        &format!("/api/activity/{id}/undo"),
        None,
        true,
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
}

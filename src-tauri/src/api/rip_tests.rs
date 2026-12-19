//! CD 取り込み API (#88) のテスト: 本文の検証、走っている間の 409、状態の形、認証。
//! 実機のドライブは使わない (取り込みの開始は `rip::begin_rip` にドライブ一覧を渡して確かめる)。

use super::*;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::{json, Value};
use tower::ServiceExt;

use crate::devices::DeviceRole;
use crate::models::{EncodeFormat, RipProgress, RipRequest};
use crate::rip_job::{RipJobSource, CANCELLED_MSG};

const REMOTE_TOKEN: &str = "remote-token";
const SYNC_TOKEN: &str = "sync-token";

fn setup() -> (tempfile::TempDir, ApiState, Router) {
    let dir = tempfile::tempdir().unwrap();
    crate::db::Database::open(dir.path()).unwrap();
    let tokens = crate::devices::ValidTokens::default();
    tokens.insert_with_role(REMOTE_TOKEN.to_string(), DeviceRole::Remote);
    tokens.insert_with_role(SYNC_TOKEN.to_string(), DeviceRole::Sync);
    let state = ApiState::new(
        crate::app_ctx::AppCtx::for_test(dir.path()),
        ApiServices {
            tokens,
            ..Default::default()
        },
    );
    let app = router(state.clone());
    (dir, state, app)
}

async fn send(
    app: &Router,
    method: &str,
    uri: &str,
    body: Option<Value>,
    lan_token: Option<&str>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(t) = lan_token {
        builder = builder.header("X-API-Token", t);
    }
    let mut request = match body {
        Some(b) => builder
            .header("content-type", "application/json")
            .body(Body::from(b.to_string()))
            .unwrap(),
        None => builder.body(Body::empty()).unwrap(),
    };
    if lan_token.is_some() {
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
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn request(tracks: Vec<usize>) -> RipRequest {
    RipRequest {
        device: String::new(),
        output_dir: None,
        format: EncodeFormat::Flac,
        tracks,
        release: None,
        add_to_library: true,
        track_actions: Vec::new(),
    }
}

#[tokio::test]
async fn status_is_idle_before_any_rip() {
    let (_dir, _state, app) = setup();
    let (status, body) = send(&app, "GET", "/api/rip", None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["state"], "idle");
    assert!(body["jobId"].is_null());
    assert_eq!(body["tracks"], json!([]));
    // GET は LAN の remote ロールでも読める。
    let (status, _) = send(&app, "GET", "/api/rip", None, Some(REMOTE_TOKEN)).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn invalid_bodies_are_rejected_with_400() {
    let (_dir, _state, app) = setup();
    let cases = [
        json!({ "tracks": [0] }),
        json!({ "tracks": [100] }),
        json!({ "tracks": [1, 1] }),
        json!({ "tracks": [] }),
        json!({ "tracks": [1], "format": "ogg" }),
        json!({ "tracks": [1], "trackActions": [{ "position": 1, "action": "replace" }] }),
        json!({ "tracks": [1], "trackActions": [{ "position": 1, "action": "skip" }] }),
        json!({ "tracks": [1], "outputDir": "relative/dir" }),
        json!({ "tracks": [1], "device": "/dev/sr0\n" }),
    ];
    for body in cases {
        let (status, resp) = send(&app, "POST", "/api/rip", Some(body.clone()), None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body} -> {resp}");
        assert!(resp["error"].is_string());
    }
    // JSON として読めない本文も 400。
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/rip")
                .body(Body::from("{not json"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn lan_write_needs_sync_role_and_output_dir_is_local_only() {
    let (_dir, _state, app) = setup();
    let body = json!({ "tracks": [0] });
    // remote ロールは書き込み不可。
    let (status, _) = send(
        &app,
        "POST",
        "/api/rip",
        Some(body.clone()),
        Some(REMOTE_TOKEN),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = send(&app, "POST", "/api/rip/cancel", None, Some(REMOTE_TOKEN)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // sync ロールは認証を通る (本文の誤りで 400)。
    let (status, _) = send(&app, "POST", "/api/rip", Some(body), Some(SYNC_TOKEN)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    // 出力先の指定は LAN からは受け付けない。
    let abs = std::env::temp_dir().to_string_lossy().to_string();
    let (status, _) = send(
        &app,
        "POST",
        "/api/rip",
        Some(json!({ "tracks": [1], "outputDir": abs })),
        Some(SYNC_TOKEN),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn returns_409_while_a_desktop_rip_is_running() {
    let (_dir, state, app) = setup();
    let job = state
        .ctx
        .rip_jobs
        .try_begin(
            RipJobSource::Desktop,
            &request(vec![1, 2]),
            state.ctx.events.clone(),
        )
        .unwrap();
    let (status, body) = send(
        &app,
        "POST",
        "/api/rip",
        Some(json!({ "tracks": [1] })),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["job"]["state"], "running");
    assert_eq!(body["job"]["source"], "desktop");
    job.finish(&Ok(()));
    let (_, body) = send(&app, "GET", "/api/rip", None, None).await;
    assert_eq!(body["state"], "done");
}

#[tokio::test]
async fn begin_rip_validates_device_and_library_root() {
    let (_dir, state, _app) = setup();
    let drives = vec!["/dev/sr0".to_string()];
    // 一覧に無いデバイス。
    let mut req = request(vec![1]);
    req.device = "/etc/passwd".into();
    let err = rip::begin_rip(&state, req, &drives, "/dev/cdrom")
        .err()
        .unwrap();
    assert_eq!(err.0, StatusCode::BAD_REQUEST);
    // ライブラリのルートが無く、出力先も無い。
    let err = rip::begin_rip(&state, request(vec![1]), &drives, "/dev/cdrom")
        .err()
        .unwrap();
    assert_eq!(err.0, StatusCode::BAD_REQUEST);
    assert!(err.1.contains("library root"));
}

#[tokio::test]
async fn api_job_lifecycle_status_and_cancel() {
    let (dir, state, app) = setup();
    let lib = dir.path().join("lib");
    crate::db::Database::open(dir.path())
        .unwrap()
        .set_state("library_root", &lib.to_string_lossy())
        .unwrap();
    let drives = vec!["/dev/sr0".to_string(), "/dev/sr1".to_string()];

    // 中止できるジョブが無ければ 409。
    let (status, _) = send(&app, "POST", "/api/rip/cancel", None, None).await;
    assert_eq!(status, StatusCode::CONFLICT);

    // デバイス未指定は先頭のドライブ。
    let (req, job) = rip::begin_rip(&state, request(vec![1, 2]), &drives, "/dev/cdrom").unwrap();
    assert_eq!(req.device, "/dev/sr0");

    // 走っている間は 2 件目を断る (API から始めたジョブでも)。
    let err = rip::begin_rip(&state, request(vec![1]), &drives, "/dev/cdrom")
        .err()
        .unwrap();
    assert_eq!(err.0, StatusCode::CONFLICT);

    job.record(&RipProgress::Start { total: 2 });
    job.record(&RipProgress::TrackStart {
        index: 0,
        total: 2,
        label: "A - One".into(),
    });
    job.record(&RipProgress::TrackDone {
        index: 0,
        output_path: "/m/A/01 - One.flac".into(),
    });
    job.track_imported(7);
    job.record(&RipProgress::TrackStart {
        index: 1,
        total: 2,
        label: "A - Two".into(),
    });

    let (status, body) = send(&app, "GET", "/api/rip", None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["state"], "running");
    assert_eq!(body["source"], "api");
    assert_eq!(body["device"], "/dev/sr0");
    assert_eq!(body["format"], "flac");
    assert_eq!(body["total"], 2);
    assert_eq!(body["current"], 2);
    assert_eq!(body["tracks"][0]["state"], "done");
    assert_eq!(body["tracks"][0]["outputPath"], "/m/A/01 - One.flac");
    assert_eq!(body["tracks"][1]["state"], "ripping");
    assert_eq!(body["tracks"][1]["label"], "A - Two");
    assert_eq!(body["importedTrackIds"], json!([7]));

    let mut rx = state.ctx.events.subscribe();
    let (status, body) = send(&app, "POST", "/api/rip/cancel", None, None).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(body["cancelRequested"], true);
    assert!(job.is_cancelled());
    job.finish(&Err(CANCELLED_MSG.to_string()));

    let (_, body) = send(&app, "GET", "/api/rip", None, None).await;
    assert_eq!(body["state"], "cancelled");
    assert_eq!(body["tracks"][0]["state"], "done");
    assert_eq!(body["tracks"][1]["state"], "cancelled");
    assert_eq!(body["error"], CANCELLED_MSG);
    // API から始めたジョブの中止・失敗は SSE にも `rip-progress` の error で流れる。
    let ev = rx.try_recv().unwrap();
    assert_eq!(ev.event, "rip-progress");
    assert_eq!(ev.data["kind"], "error");

    // 終わったら次を始められる。
    assert!(rip::begin_rip(&state, request(vec![1]), &drives, "/dev/cdrom").is_ok());
}

#[cfg(not(feature = "desktop"))]
#[tokio::test]
async fn server_build_reports_ripping_unavailable() {
    let (_dir, _state, app) = setup();
    let (status, _) = send(&app, "GET", "/api/disc/drives", None, None).await;
    assert_eq!(status, StatusCode::NOT_IMPLEMENTED);
    let (status, _) = send(
        &app,
        "POST",
        "/api/rip",
        Some(json!({ "tracks": [1] })),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_IMPLEMENTED);
}

#[test]
fn resolve_device_only_accepts_listed_or_default_drives() {
    let drives = vec!["E:".to_string()];
    assert_eq!(rip::resolve_device("", &drives, "D:").unwrap(), "E:");
    assert_eq!(rip::resolve_device("D:", &drives, "D:").unwrap(), "D:");
    assert_eq!(rip::resolve_device("", &[], "D:").unwrap(), "D:");
    assert!(rip::resolve_device("F:", &drives, "D:").is_err());
    assert!(rip::resolve_device("", &[], "").is_err());
}

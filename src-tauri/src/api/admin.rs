//! 管理用 API (`/api/admin/*`) と管理用シークレット (`admin-token`) (#88 P1a)。
//!
//! ヘッドレス起動には承認ダイアログを出す画面が無いので、ペアリングの承認を
//! `crateforge pair approve <CODE>` (この PC 上の CLI) から行えるようにする。CLI は起動中の
//! サーバーの `POST /api/admin/pair/approve` を叩く (承認は起動中プロセスのメモリにある
//! ペアリングセッションに対して行うものなので、DB を直接書き換えても意味が無い)。
//!
//! ## なぜ loopback だけで信頼しないのか
//! `auth_guard` はループバックからの接続を無条件で通す。しかし #278 の調査で分かったとおり、
//! `tailscale serve` や cloudflared のように「外から来た接続を localhost へ転送する」トンネルを
//! 使うと、外部からのリクエストも接続元が 127.0.0.1 に見える。ループバックだけを条件にすると、
//! トンネル越しに誰でもペアリングを承認して LAN トークンを手に入れられてしまう。
//!
//! そこで管理 API は、次の **すべて** を満たすときだけ受け付ける:
//! 1. 接続元がループバックで、Host / Origin もこの PC 自身を指している
//!    (`is_same_machine_request`。ブラウザ経由の DNS リバインディング対策)。
//! 2. ヘッダ `X-Crateforge-Admin` が `<app_data_dir>/admin-token` の中身と一致する。
//!    このファイルを読めること = この PC のユーザーとしてファイルを読めること、を条件にする。
//!    トンネルの向こうの相手はファイルを読めないので通らない。

use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use axum::extract::{Json as ExtractJson, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;

use super::error::ApiError;
use super::ApiState;

/// 管理用シークレットのファイル名 (`<app_data_dir>/admin-token`)。
pub const ADMIN_TOKEN_FILE: &str = "admin-token";
/// 管理用シークレットを載せるヘッダ。
pub const ADMIN_HEADER: &str = "X-Crateforge-Admin";

/// `admin-token` のパス。
pub fn admin_token_path(app_data_dir: &Path) -> PathBuf {
    app_data_dir.join(ADMIN_TOKEN_FILE)
}

/// 管理用シークレットを読む。無い・空・読めないときは `None` (管理 API はすべて拒否になる)。
pub fn read_admin_token(app_data_dir: &Path) -> Option<String> {
    let s = std::fs::read_to_string(admin_token_path(app_data_dir)).ok()?;
    let s = s.trim();
    (!s.is_empty()).then(|| s.to_string())
}

/// 管理用シークレットが無ければランダム値で作り、中身を返す。API サーバーを起動するたびに
/// (デスクトップ・ヘッドレスとも) 呼ぶ。既にあれば作り直さない (起動ごとに変わると、
/// 起動中のサーバーと CLI が読む値がずれることがあるため)。
///
/// unix ではファイルを 0600 (本人だけが読める) で作る。既存ファイルの権限も 0600 に直す。
/// Windows はユーザーのプロファイル下 (`%APPDATA%`) の既定の ACL のままにする
/// (他ユーザーからは読めない)。
pub fn ensure_admin_token(app_data_dir: &Path) -> std::io::Result<String> {
    std::fs::create_dir_all(app_data_dir)?;
    let path = admin_token_path(app_data_dir);
    if let Some(existing) = read_admin_token(app_data_dir) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        }
        return Ok(existing);
    }
    let token = crate::devices::gen_token();
    // 空ファイル (書き込み途中で落ちた残骸) なら上書きする。新規作成時は最初から 0600 で開く
    // (作ってから chmod すると、その間だけ他ユーザーが読める窓ができるため)。
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    {
        use std::io::Write;
        let mut f = opts.open(&path)?;
        f.write_all(token.as_bytes())?;
        f.sync_all()?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(token)
}

/// 定数時間の比較 (一致するまでの時間からシークレットを 1 文字ずつ当てられないように)。
/// 長さが違うときはすぐ false を返す (長さはトークンの形式から分かるので隠す必要が無い)。
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    // 最適化で早期終了に変えられないよう black_box を通す。
    std::hint::black_box(diff) == 0
}

/// `/api/admin/*` の認可ミドルウェア。`auth_guard` (ループバック無条件通過) の内側で、
/// 管理 API のルートにだけ掛ける。条件はモジュールコメントのとおり。
///
/// - 接続元が分からない (`ConnectInfo` が無い) ときも拒否する。実サーバーは必ず
///   `into_make_service_with_connect_info` で動くので、無いのは想定外の経路 = 閉じる側に倒す。
/// - LAN / Host・Origin の偽装 → 403、シークレットが無い・違う → 401。
pub(crate) async fn admin_guard(
    State(state): State<ApiState>,
    req: axum::http::Request<axum::body::Body>,
    next: axum::middleware::Next,
) -> Response {
    let peer_is_loopback = req
        .extensions()
        .get::<axum::extract::ConnectInfo<SocketAddr>>()
        .is_some_and(|ci| ci.0.ip().is_loopback());
    if !peer_is_loopback || !super::is_same_machine_request(&req) {
        return StatusCode::FORBIDDEN.into_response();
    }
    // 毎回ファイルから読む: 起動中にファイルを消せば管理 API を止められ、作り直せば
    // 新しい値に追従する。管理 API は呼ばれる頻度が低いので読み込みの負担は無視できる。
    let Some(expected) = read_admin_token(state.app_data_dir()) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let provided = req
        .headers()
        .get(ADMIN_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .unwrap_or("");
    if provided.is_empty() || !constant_time_eq(provided.as_bytes(), expected.as_bytes()) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    next.run(req).await
}

/// `POST /api/admin/pair/approve` のボディ。`role` を省略すると `remote`。
#[derive(serde::Deserialize)]
pub struct AdminApproveBody {
    pub code: String,
    #[serde(default)]
    pub role: Option<crate::devices::DeviceRole>,
}

/// `POST /api/admin/pair/approve` — コードで指定したペアリング要求を承認する。
/// デスクトップの承認ダイアログ (`approve_pairing`) と同じ処理 ([`crate::pairing::approve`])。
/// - 承認できた → 200 `{ "approved": true }`
/// - コードが見つからない / 期限切れ / 承認済み → 404 `{ "approved": false, "error": ... }`
pub async fn approve_pairing(
    State(state): State<ApiState>,
    ExtractJson(body): ExtractJson<AdminApproveBody>,
) -> Result<Response, ApiError> {
    let role = body.role.unwrap_or_default();
    let worker = state.clone();
    let code = body.code;
    // DB への永続化を伴うので blocking プールで行う。
    let approved = super::run_blocking(move || {
        crate::pairing::approve(
            worker.app_data_dir(),
            &worker.pairings,
            &worker.tokens,
            &code,
            role,
        )
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e))
    })
    .await?;
    if approved {
        Ok(Json(json!({ "approved": true })).into_response())
    } else {
        Ok((
            StatusCode::NOT_FOUND,
            Json(json!({
                "approved": false,
                "error": "pairing code not found or expired",
            })),
        )
            .into_response())
    }
}

/// `GET /api/admin/pair/pending` — 未承認・有効期限内のペアリング要求の一覧。
/// デスクトップの `list_pending_pairings` と同じ内容 (`code` / `ageSecs` / `deviceName` / `platform`)。
pub async fn pending_pairings(State(state): State<ApiState>) -> Json<serde_json::Value> {
    Json(json!(state.pairings.pending_list()))
}

/// `POST /api/admin/library/relocate` のボディ。`dryRun` を省略するとプレビュー (書き換えない) にする
/// (ライブラリ全体を書き換える操作なので、書き換えるときは `dryRun: false` を明示させる)。
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelocateBody {
    pub from: String,
    pub to: String,
    #[serde(default)]
    pub dry_run: Option<bool>,
}

/// `POST /api/admin/library/relocate` — パスの一括付け替え (#88)。`from` の下にある曲の場所を
/// `to` の下へ書き換える (ファイルは動かさない)。応答は [`crate::library::relocate::RelocateReport`]。
/// ライブラリ全体を書き換えるので、ペアリングの承認と同じく管理 API (この PC + 管理用シークレット) に置く。
/// 入力の誤り (空・相対パス・付け替え元と先が同じ) は 400。
pub async fn relocate_library(
    State(state): State<ApiState>,
    ExtractJson(body): ExtractJson<RelocateBody>,
) -> Result<Json<crate::library::relocate::RelocateReport>, ApiError> {
    let dry_run = body.dry_run.unwrap_or(true);
    let worker = state.clone();
    // 数万曲の stat (付け替え先にファイルがあるか) を伴うので blocking プールで行う。
    let report = super::run_blocking(move || {
        let db = worker.db()?;
        if dry_run {
            let plan = crate::library::relocate::plan(&db, &body.from, &body.to, None)?;
            return Ok(plan.report(true, 0));
        }
        let mut journal =
            crate::library::activity::Journal::new(crate::library::activity::Source::Api, None);
        let report = journal.relocate_paths(&db, &body.from, &body.to)?;
        worker.record_activity(&db, journal);
        Ok(report)
    })
    .await?;
    if report.updated > 0 {
        state.notify_artwork_changed();
    }
    Ok(Json(report))
}

/// `GET /api/admin/library/relocate/suggestions` — 付け替え元の候補
/// (リンク切れの曲に多いフォルダと曲数。`[{prefix, count}]`)。
pub async fn relocate_suggestions(
    State(state): State<ApiState>,
) -> Result<Json<Vec<crate::library::relocate::Suggestion>>, ApiError> {
    let worker = state.clone();
    let out = super::run_blocking(move || {
        let db = worker.db()?;
        Ok(crate::library::relocate::suggestions(
            &db,
            crate::library::relocate::SUGGESTION_LIMIT,
        )?)
    })
    .await?;
    Ok(Json(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constant_time_eq_basics() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"abcd"));
        assert!(constant_time_eq(b"", b""));
    }

    #[test]
    fn ensure_admin_token_creates_once_and_keeps_value() {
        let dir = tempfile::tempdir().unwrap();
        assert!(read_admin_token(dir.path()).is_none());
        let first = ensure_admin_token(dir.path()).unwrap();
        assert_eq!(first.len(), 48);
        // 2 回目は作り直さない。
        assert_eq!(ensure_admin_token(dir.path()).unwrap(), first);
        assert_eq!(
            read_admin_token(dir.path()).as_deref(),
            Some(first.as_str())
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(admin_token_path(dir.path()))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    use axum::body::Body;
    use axum::extract::ConnectInfo;
    use axum::http::Request;
    use serde_json::Value;
    use tower::ServiceExt; // oneshot

    const LOOPBACK: ([u8; 4], u16) = ([127, 0, 0, 1], 50000);
    const LAN: ([u8; 4], u16) = ([192, 168, 1, 50], 54321);

    /// 一時ディレクトリの DB と管理用シークレットで Router を組む。
    fn setup() -> (tempfile::TempDir, ApiState, String) {
        let dir = tempfile::tempdir().unwrap();
        crate::db::Database::open(dir.path()).unwrap();
        let secret = ensure_admin_token(dir.path()).unwrap();
        let state = ApiState::new(
            crate::app_ctx::AppCtx::for_test(dir.path()),
            crate::api::ApiServices::default(),
        );
        (dir, state, secret)
    }

    /// 1 リクエストを流す。`peer` は接続元 (`None` なら ConnectInfo を付けない)。
    async fn send(
        state: &ApiState,
        method: &str,
        uri: &str,
        peer: Option<([u8; 4], u16)>,
        headers: &[(&str, &str)],
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut b = Request::builder().method(method).uri(uri);
        for (k, v) in headers {
            b = b.header(*k, *v);
        }
        let mut req = match body {
            Some(v) => b
                .header("content-type", "application/json")
                .body(Body::from(v.to_string()))
                .unwrap(),
            None => b.body(Body::empty()).unwrap(),
        };
        if let Some(p) = peer {
            req.extensions_mut()
                .insert(ConnectInfo(std::net::SocketAddr::from(p)));
        }
        let resp = crate::api::router(state.clone())
            .oneshot(req)
            .await
            .unwrap();
        let status = resp.status();
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    // covers: relocate.apiIsAdminOnlyAndPreviewsByDefault
    #[tokio::test]
    async fn admin_requires_loopback_same_machine_and_secret() {
        let (_dir, state, secret) = setup();
        let ok = [(ADMIN_HEADER, secret.as_str())];
        let uri = "/api/admin/pair/pending";

        // ループバック + 正しいシークレット → 200。
        let (st, body) = send(&state, "GET", uri, Some(LOOPBACK), &ok, None).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(body, serde_json::json!([]));
        // Host が localhost でも通る。
        let with_host = [(ADMIN_HEADER, secret.as_str()), ("host", "localhost:8787")];
        let (st, _) = send(&state, "GET", uri, Some(LOOPBACK), &with_host, None).await;
        assert_eq!(st, StatusCode::OK);

        // シークレットなし / 違うシークレット → 401。
        let (st, _) = send(&state, "GET", uri, Some(LOOPBACK), &[], None).await;
        assert_eq!(st, StatusCode::UNAUTHORIZED);
        let bad = [(ADMIN_HEADER, "0".repeat(48))];
        let bad: Vec<(&str, &str)> = bad.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let (st, _) = send(&state, "GET", uri, Some(LOOPBACK), &bad, None).await;
        assert_eq!(st, StatusCode::UNAUTHORIZED);

        // LAN からは正しいシークレットでも 403 (トークンも関係ない)。
        let (st, _) = send(&state, "GET", uri, Some(LAN), &ok, None).await;
        assert_eq!(st, StatusCode::FORBIDDEN);
        let (st, _) = send(
            &state,
            "POST",
            "/api/admin/pair/approve",
            Some(LAN),
            &ok,
            Some(serde_json::json!({ "code": "ABCDEF" })),
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        // Host / Origin の偽装 (DNS リバインディング) → 403。
        let spoof_host = [
            (ADMIN_HEADER, secret.as_str()),
            ("host", "evil.example:8787"),
        ];
        let (st, _) = send(&state, "GET", uri, Some(LOOPBACK), &spoof_host, None).await;
        assert_eq!(st, StatusCode::FORBIDDEN);
        let spoof_origin = [
            (ADMIN_HEADER, secret.as_str()),
            ("origin", "http://evil.example"),
        ];
        let (st, _) = send(&state, "GET", uri, Some(LOOPBACK), &spoof_origin, None).await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        // 接続元が分からないときは閉じる側に倒す。
        let (st, _) = send(&state, "GET", uri, None, &ok, None).await;
        assert_eq!(st, StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn admin_rejects_when_token_file_missing() {
        let (dir, state, secret) = setup();
        std::fs::remove_file(admin_token_path(dir.path())).unwrap();
        let ok = [(ADMIN_HEADER, secret.as_str())];
        let (st, _) = send(
            &state,
            "GET",
            "/api/admin/pair/pending",
            Some(LOOPBACK),
            &ok,
            None,
        )
        .await;
        assert_eq!(st, StatusCode::UNAUTHORIZED);
    }

    /// pair/start → admin approve → pair/poll でトークン → そのトークンで LAN の GET が通る。
    #[tokio::test]
    async fn admin_approve_flow_issues_working_token() {
        let (dir, state, secret) = setup();
        let ok = [(ADMIN_HEADER, secret.as_str())];

        // 1. 端末がペアリングを始める (LAN・トークン無しで叩ける public パス)。
        let (st, start) = send(
            &state,
            "POST",
            "/api/pair/start",
            Some(LAN),
            &[],
            Some(serde_json::json!({ "deviceName": "Pixel", "platform": "android" })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let session = start["session"].as_str().unwrap().to_string();
        let code = start["code"].as_str().unwrap().to_string();

        // 承認前の一覧に出る。
        let (_, pending) = send(
            &state,
            "GET",
            "/api/admin/pair/pending",
            Some(LOOPBACK),
            &ok,
            None,
        )
        .await;
        assert_eq!(pending[0]["code"], code.as_str());
        assert_eq!(pending[0]["deviceName"], "Pixel");

        // 2. 管理 API で承認 (小文字でも通る)。
        let (st, body) = send(
            &state,
            "POST",
            "/api/admin/pair/approve",
            Some(LOOPBACK),
            &ok,
            Some(serde_json::json!({ "code": code.to_lowercase() })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(body["approved"], true);

        // 二重承認・知らないコードは 404。
        let (st, body) = send(
            &state,
            "POST",
            "/api/admin/pair/approve",
            Some(LOOPBACK),
            &ok,
            Some(serde_json::json!({ "code": code })),
        )
        .await;
        assert_eq!(st, StatusCode::NOT_FOUND);
        assert_eq!(body["approved"], false);

        // 3. poll でトークンを受け取る。
        let (st, poll) = send(
            &state,
            "GET",
            &format!("/api/pair/poll?session={session}"),
            Some(LAN),
            &[],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(poll["status"], "approved");
        let token = poll["token"].as_str().unwrap().to_string();

        // 4. そのトークンで LAN の GET が通る。
        let (st, _) = send(
            &state,
            "GET",
            "/api/tracks",
            Some(LAN),
            &[("X-API-Token", token.as_str())],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        // 5. 承認していないトークンは 401。
        let (st, _) = send(
            &state,
            "GET",
            "/api/tracks",
            Some(LAN),
            &[("X-API-Token", "f".repeat(48).as_str())],
            None,
        )
        .await;
        assert_eq!(st, StatusCode::UNAUTHORIZED);

        // DB にも永続化され、ロールは既定の remote。
        let db = crate::db::Database::open(dir.path()).unwrap();
        let devices = crate::devices::load_devices(&db);
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].role, crate::devices::DeviceRole::Remote);
    }

    #[tokio::test]
    async fn admin_approve_with_sync_role() {
        let (dir, state, secret) = setup();
        let ok = [(ADMIN_HEADER, secret.as_str())];
        let (code, _) = {
            let (s, c) = state.pairings.create_session(None, None);
            (c, s)
        };
        let (st, _) = send(
            &state,
            "POST",
            "/api/admin/pair/approve",
            Some(LOOPBACK),
            &ok,
            Some(serde_json::json!({ "code": code, "role": "sync" })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let db = crate::db::Database::open(dir.path()).unwrap();
        assert_eq!(
            crate::devices::load_devices(&db)[0].role,
            crate::devices::DeviceRole::Sync
        );
    }

    #[test]
    fn ensure_admin_token_replaces_empty_file() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(admin_token_path(dir.path()), "  \n").unwrap();
        let token = ensure_admin_token(dir.path()).unwrap();
        assert_eq!(token.len(), 48);
        assert_eq!(read_admin_token(dir.path()).unwrap(), token);
    }

    // covers: relocate.rejectsInvalidPrefixes, relocate.previewReportsWithoutWriting
    // covers: relocate.apiIsAdminOnlyAndPreviewsByDefault
    #[tokio::test]
    async fn relocate_is_admin_only_and_defaults_to_dry_run() {
        let (dir, state, secret) = setup();
        {
            let db = crate::db::Database::open(dir.path()).unwrap();
            db.conn
                .execute(
                    "INSERT INTO tracks (track_id, name, location_path, file_exists)
                     VALUES (1, 'a', 'D:\\Music\\x\\a.mp3', 0)",
                    [],
                )
                .unwrap();
        }
        let ok = [(ADMIN_HEADER, secret.as_str())];
        let uri = "/api/admin/library/relocate";
        let body = serde_json::json!({ "from": "D:\\Music", "to": "/srv/music" });

        // 管理用シークレットが無い・LAN からは通らない。
        let (st, _) = send(&state, "POST", uri, Some(LOOPBACK), &[], Some(body.clone())).await;
        assert_eq!(st, StatusCode::UNAUTHORIZED);
        let (st, _) = send(&state, "POST", uri, Some(LAN), &ok, Some(body.clone())).await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        // dryRun 省略はプレビュー。
        let (st, r) = send(&state, "POST", uri, Some(LOOPBACK), &ok, Some(body.clone())).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(r["dryRun"], true);
        assert_eq!(r["matched"], 1);
        assert_eq!(r["updated"], 0);
        assert_eq!(r["samples"][0]["to"], "/srv/music/x/a.mp3");

        let (st, s) = send(
            &state,
            "GET",
            "/api/admin/library/relocate/suggestions",
            Some(LOOPBACK),
            &ok,
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(s[0]["prefix"], "D:\\Music\\x");
        assert_eq!(s[0]["count"], 1);

        let mut apply = body.clone();
        apply["dryRun"] = false.into();
        let (st, r) = send(&state, "POST", uri, Some(LOOPBACK), &ok, Some(apply)).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(r["updated"], 1);
        let db = crate::db::Database::open(dir.path()).unwrap();
        assert_eq!(
            db.get_track_by_track_id(1)
                .unwrap()
                .unwrap()
                .location_path
                .as_deref(),
            Some("/srv/music/x/a.mp3")
        );

        // 入力の誤りは 400。
        let bad = serde_json::json!({ "from": "relative", "to": "/x", "dryRun": true });
        let (st, _) = send(&state, "POST", uri, Some(LOOPBACK), &ok, Some(bad)).await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
    }
}

//! アプリ内蔵 HTTP API サーバー (axum, 127.0.0.1 のみで待受)。
//!
//! AI エージェント等の外部ツールがライブラリ (曲・プレイリスト・解析結果) を
//! 読み書きできるようにするためのローカル API。Tauri コマンド層とは独立し、
//! 既存の `commands/*` には手を入れず、必要なロジックだけハンドラ側に複製している。
//!
//! ## 構成
//! - [`ApiState`]   : [`AppCtx`] (ディレクトリ・イベントの送り先) と共有物を持つ。
//!   ハンドラ毎に `Database::open` する。`AppHandle` には直接依存しない (#88)。
//! - [`events`]     : `GET /api/events` (SSE)。
//! - [`error`]      : `ApiError` (status + message) と `IntoResponse`。
//! - [`handlers`]   : 各エンドポイントの実装。
//! - [`router`]     : ルート定義。
//! - [`start`] / [`ServerControl`] : bind + serve の spawn とグレースフル停止。

pub(crate) mod admin;
pub mod error;
pub(crate) mod events;
pub(crate) mod handlers;
pub(crate) mod notify;
#[cfg(feature = "desktop")]
pub(crate) mod remote;
pub(crate) mod rip;

/// サーバー専用ビルド (`--no-default-features`、#88) の `/api/remote/*`。再生エンジンが無いので、
/// デスクトップ版と同じ名前のハンドラがすべて [`ApiState::desktop`] の 503 を返す
/// (ボディは読まない)。ルートの登録・認証の掛かり方はデスクトップ版と同じ。
#[cfg(not(feature = "desktop"))]
pub(crate) mod remote {
    use axum::extract::State;
    use axum::http::StatusCode;

    use super::error::ApiError;
    use super::ApiState;

    macro_rules! unavailable {
        ($($name:ident),* $(,)?) => {
            $(
                pub async fn $name(State(state): State<ApiState>) -> Result<StatusCode, ApiError> {
                    // DesktopServices は作れない型なので、ここは常に 503。
                    state.desktop().map(|d| match *d {})
                }
            )*
        };
    }

    unavailable!(
        remote_get_queue,
        remote_get_state,
        remote_play,
        remote_pause,
        remote_resume,
        remote_stop,
        remote_next,
        remote_prev,
        remote_seek,
        remote_set_queue,
        remote_play_at,
        remote_volume,
        remote_shuffle,
        remote_repeat,
    );
}

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use axum::routing::{delete, get, post};
use axum::Router;

use error::ApiError;

pub use crate::app_ctx::AppCtx;

/// デスクトップ起動のときだけ使えるサービス (#88)。
/// リモート再生 (`/api/remote/*`) は再生エンジン・Cast の切り替え・キュー操作の Tauri コマンドを
/// そのまま呼ぶので `AppHandle` と managed state が要る。ヘッドレス (Tauri を起動しない) では
/// `ApiState::desktop` を `None` にし、これらのエンドポイントは 503 を返す ([`ApiState::desktop`])。
#[cfg(feature = "desktop")]
#[derive(Clone)]
pub struct DesktopServices {
    pub app: tauri::AppHandle,
}

/// サーバー専用ビルド (`--no-default-features`) では値を作れない型にする。`desktop` は常に `None`
/// になり、デスクトップ専用のエンドポイントは 503 を返す。
#[cfg(not(feature = "desktop"))]
#[derive(Clone)]
pub enum DesktopServices {}

/// [`start`] / [`ApiState::new`] に渡す、コンテキスト以外の共有物。
/// 承認・失効やチケット発行を即時に反映するため、どれも Tauri コマンド側と Arc を共有する。
#[derive(Clone, Default)]
pub struct ApiServices {
    pub tokens: crate::devices::ValidTokens,
    pub pairings: crate::pairing::PairingRegistry,
    pub cast_tickets: crate::cast::media_ticket::MediaTickets,
    /// `library-changed` の間引きの状態。サーバーを立て直しても引き継ぐので外から渡す。
    pub library_coalescer: notify::SharedCoalescer,
    /// 解析ワーカ (`POST /api/tracks/analyze` の投入先)。無ければ 503。
    pub analyzer: Option<crate::analyzer::Analyzer>,
    /// DJ アシスト (#280) の今の曲。無ければ `GET /api/now-playing` は「今の曲なし」。
    pub now_playing: Option<crate::now_playing::NowPlayingService>,
    /// デスクトップ専用のサービス。ヘッドレスでは `None`。
    pub desktop: Option<DesktopServices>,
}

/// ハンドラ間で共有する状態。リクエスト毎に新しい `Database` を開く
/// (rusqlite + WAL なので接続共有は不要)。
/// `AppHandle` には直接依存しない (#88)。ディレクトリとイベントの送り先は [`AppCtx`] から取り、
/// デスクトップ専用の機能だけ [`ApiState::desktop`] 経由で使う。
#[derive(Clone)]
pub struct ApiState {
    /// ディレクトリ (DB の置き場など) と、書き込み後の通知の送り先 (`ctx.events`)。
    /// デスクトップでは通知は WebView と `GET /api/events` の購読者の両方へ届く。
    pub ctx: AppCtx,
    /// LAN アクセスの有効トークン集合 (legacy 共有トークン + デバイス別トークン)。
    /// `Arc` を Tauri コマンドと共有し、承認/失効は再起動を待たず即時反映される。
    /// 空集合 = LAN 無効またはトークン未生成 (LAN 認証は FORBIDDEN)。
    pub tokens: crate::devices::ValidTokens,
    /// デバイスペアリング レジストリ。axum ハンドラと Tauri コマンドで Arc を共有する。
    pub pairings: crate::pairing::PairingRegistry,
    /// Cast Receiver 用の Media Ticket (`/api/cast/media/{ticket}` の認可)。
    /// Tauri の managed state と `Arc` を共有し、Cast Coordinator が発行・失効させる。
    pub cast_tickets: crate::cast::media_ticket::MediaTickets,
    /// `?notify=false` の書き込みで送らずにおいた `library-changed` (まとめた内容)。
    /// `POST /api/library/notify` でまとめて送ってクリアする。
    pub held_changes: notify::HeldChanges,
    /// `library-changed` の間引きの状態 ([`notify`])。
    pub library_coalescer: notify::SharedCoalescer,
    /// 解析ワーカ。テストや解析を持たない構成では `None` (投入 API は 503)。
    pub analyzer: Option<crate::analyzer::Analyzer>,
    /// DJ アシストの今の曲。`None` なら `GET /api/now-playing` は「今の曲なし」。
    pub now_playing: Option<crate::now_playing::NowPlayingService>,
    /// デスクトップ専用のサービス (リモート再生など)。ヘッドレス / テストでは `None`。
    pub desktop: Option<DesktopServices>,
    /// このサーバー (1 回の [`start`]) の停止合図。[`ServerControl::stop`] が cancel し、
    /// axum のグレースフル停止と、開いている `GET /api/events` (SSE) の終了の両方に使う。
    /// SSE は送り手 (EventSink) がプロセスと同じだけ生きるので、これで閉じないと
    /// グレースフル停止が応答ボディの終わりを待ち続ける。
    pub shutdown: tokio_util::sync::CancellationToken,
}

impl ApiState {
    /// コンテキストと共有物から状態を組み立てる。`held_changes` はサーバーごとに空から始める
    /// (従来どおり)。
    pub fn new(ctx: AppCtx, services: ApiServices) -> Self {
        let ApiServices {
            tokens,
            pairings,
            cast_tickets,
            library_coalescer,
            analyzer,
            now_playing,
            desktop,
        } = services;
        ApiState {
            ctx,
            tokens,
            pairings,
            cast_tickets,
            held_changes: Default::default(),
            shutdown: Default::default(),
            library_coalescer,
            analyzer,
            now_playing,
            desktop,
        }
    }

    /// DB (`library.db`) の置き場。
    pub(crate) fn app_data_dir(&self) -> &std::path::Path {
        &self.ctx.app_data_dir
    }

    /// デスクトップ専用のサービスを取り出す。ヘッドレスでは 503 にする
    /// (サーバー機に音声出力・再生エンジンが無いのは「一時的に使えない」ではなく構成の問題だが、
    /// クライアントが「この機能は無い」と判別できるよう 404 ではなく 503 で返す)。
    pub(crate) fn desktop(&self) -> Result<&DesktopServices, ApiError> {
        self.desktop.as_ref().ok_or_else(|| {
            ApiError::new(
                axum::http::StatusCode::SERVICE_UNAVAILABLE,
                "remote playback is not available in server mode",
            )
        })
    }

    /// このリクエストのために DB を開く。失敗は 500 にマップする。
    fn db(&self) -> Result<crate::db::Database, ApiError> {
        // 外部クライアントの問い合わせで、デスクトップの一覧の ID 列キャッシュを追い出さない。
        crate::db::Database::open(self.app_data_dir())
            .map(crate::db::Database::bypass_list_cache)
            .map_err(|e| {
                ApiError::new(axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
            })
    }

    /// API 経由の変更を操作履歴に記録し (出所 = api)、WebView へ `activity-recorded` を送る (#126)。
    /// 記録の失敗は書き込みの失敗にしない。
    pub(crate) fn record_activity(
        &self,
        db: &crate::db::Database,
        journal: crate::library::activity::Journal,
    ) {
        if let Some(recorded) = journal.commit(db) {
            // WebView (あれば) と `GET /api/events` の購読者へ。
            self.ctx.events.emit("activity-recorded", recorded);
        }
    }

    /// 書き込み後に WebView へ「ライブラリが変わった」と通知する。
    /// 連続した書き込みでは窓の間の通知を 1 回にまとめる ([`notify`] モジュール)。
    /// 送り先は `ctx.events` (WebView が無ければ SSE の購読者にだけ流れる)。emit 失敗は無視。
    /// `?notify=false` のリクエスト中は送らずに [`ApiState::held_changes`] へためる。
    pub(crate) fn notify_library_changed(&self, playlist_id: Option<i64>) {
        self.notify_change(notify::LibraryChange {
            playlist_id,
            artwork_changed: false,
        });
    }

    /// 実ファイルの埋め込みアートワークが変わりうる書き込み後の通知。
    /// `library-changed` に `artworkChanged: true` を載せ、WebView 側は
    /// このときだけアートワーク epoch を進めて `<img>` を取り直す
    /// (無印の `library-changed` では取り直さない #213)。
    /// `notify_library_changed` と同じく間引き、まとめた通知では `artworkChanged` を OR する。
    pub(crate) fn notify_artwork_changed(&self) {
        self.notify_change(notify::LibraryChange {
            playlist_id: None,
            artwork_changed: true,
        });
    }

    /// 通知の共通部。`?notify=false` のリクエスト中ならためるだけ、そうでなければ間引いて送る。
    fn notify_change(&self, change: notify::LibraryChange) {
        if notify::notify_suppressed() {
            notify::hold(&self.held_changes, change);
            return;
        }
        notify::notify(&self.ctx.events, &self.library_coalescer, change);
    }

    /// ためておいた通知をまとめて 1 回送り、クリアする。ためた分が無ければ何もしない。
    /// 送った (ためた分があった) 内容を返す。
    pub(crate) fn flush_held_changes(&self) -> Option<notify::LibraryChange> {
        let change = notify::take_held(&self.held_changes)?;
        notify::notify(&self.ctx.events, &self.library_coalescer, change);
        Some(change)
    }

    /// ペアリング要求が来たことを WebView へ通知する (承認ポップアップ表示用)。
    /// `notify_library_changed` と同じ `ctx.events` 経路で送る。emit 失敗は無視。
    /// SSE (`GET /api/events`) ではセッション ID とコードを含むので、この PC 自身からの
    /// 接続にだけ流す ([`events::is_loopback_only_event`])。
    pub(crate) fn notify_pairing_requested(
        &self,
        session: &str,
        code: &str,
        device_name: Option<&str>,
        platform: Option<&str>,
        age_secs: u64,
    ) {
        self.ctx.events.emit(
            "pairing-requested",
            serde_json::json!({
                "session": session,
                "code": code,
                "deviceName": device_name,
                "platform": platform,
                "ageSecs": age_secs,
            }),
        );
    }
}

/// SQLite やファイル I/O を伴う処理を tokio のブロッキング用スレッドで実行する。
/// axum のハンドラは Tauri と共有の非同期ランタイムで動くので、重い同期処理をそのまま
/// 走らせると `artwork://` や非同期の Tauri コマンドまで待たされる (API 連打で UI が固まる)。
/// DB は閉じ込めた処理の中で開くこと (`Database` はスレッドをまたいで持ち回さない)。
pub(crate) async fn run_blocking<T, F>(f: F) -> Result<T, ApiError>
where
    F: FnOnce() -> Result<T, ApiError> + Send + 'static,
    T: Send + 'static,
{
    tokio::task::spawn_blocking(f).await.map_err(|e| {
        ApiError::new(
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            format!("blocking task failed: {e}"),
        )
    })?
}

/// ウェブプレイヤー HTML (LAN 向け簡易プレイヤー)。
pub async fn serve_webplayer() -> axum::response::Html<&'static str> {
    axum::response::Html(include_str!("webplayer.html"))
}

/// PWA manifest を配信する。
pub async fn serve_manifest() -> impl axum::response::IntoResponse {
    const MANIFEST: &str = r##"{"name":"Crateforge","short_name":"Crateforge","start_url":"/","scope":"/","display":"standalone","background_color":"#141618","theme_color":"#6CA1B5","icons":[{"src":"/icon-192.png","sizes":"192x192","type":"image/png","purpose":"any"},{"src":"/icon-512.png","sizes":"512x512","type":"image/png","purpose":"any maskable"}]}"##;
    ([("content-type", "application/manifest+json")], MANIFEST)
}

/// 512x512 アイコン (PWA)。
pub async fn serve_icon_512() -> impl axum::response::IntoResponse {
    static BYTES: &[u8] = include_bytes!("../../icons/icon.png");
    ([("content-type", "image/png")], BYTES)
}

/// 192x192 アイコン (PWA, 実体は 256x256 だがブラウザが縮小)。
pub async fn serve_icon_192() -> impl axum::response::IntoResponse {
    static BYTES: &[u8] = include_bytes!("../../icons/256x256.png");
    ([("content-type", "image/png")], BYTES)
}

/// Apple Touch アイコン (iOS ホーム画面)。
pub async fn serve_apple_touch_icon() -> impl axum::response::IntoResponse {
    static BYTES: &[u8] = include_bytes!("../../icons/icon.png");
    ([("content-type", "image/png")], BYTES)
}

/// Favicon (ブラウザタブ用。64x64 PNG を返す)。
pub async fn serve_favicon() -> impl axum::response::IntoResponse {
    static BYTES: &[u8] = include_bytes!("../../icons/64x64.png");
    ([("content-type", "image/png")], BYTES)
}

/// LAN アクセスでもトークン不要な "public" パス判定。
/// これらはライブラリデータを含まないため安全。
/// PWA インストール・起動に必要な最小限のリソース + ペアリングエンドポイントを公開する。
pub(crate) fn is_public_path(path: &str) -> bool {
    matches!(
        path,
        "/" | "/manifest.webmanifest"
            | "/apple-touch-icon.png"
            | "/icon-192.png"
            | "/icon-512.png"
            | "/favicon.ico"
            | "/api/pair/start"
            | "/api/pair/poll"
    )
}

/// LAN からは一切受け付けない (ループバック専用の) パスか。
fn is_loopback_only_path(path: &str) -> bool {
    path == "/api/convert-replace"
        || path.starts_with("/api/convert-replace/")
        // 取り込みはこの PC のパスを読んでライブラリへ足すので LAN からは受け付けない。
        || path == "/api/import"
        || path == "/api/import/plan"
        // 管理 API (ペアリングの承認など)。LAN からはどのトークンでも受け付けない。ループバックでも
        // `admin::admin_guard` が管理用シークレットを必ず確かめる (トンネル経由の対策、#278)。
        || path == "/api/admin"
        || path.starts_with("/api/admin/")
}

/// `host[:port]` (Host ヘッダ / URI の authority) がこの PC 自身を指す名前か
/// (`127.0.0.0/8`・`localhost`・`[::1]`。ポートは任意)。
fn is_loopback_authority(authority: &str) -> bool {
    let authority = authority.trim();
    let host = if let Some(rest) = authority.strip_prefix('[') {
        // IPv6 リテラル: `[::1]` / `[::1]:8080`
        let Some((addr, after)) = rest.split_once(']') else {
            return false;
        };
        if !(after.is_empty() || is_port_suffix(after)) {
            return false;
        }
        return addr
            .parse::<std::net::Ipv6Addr>()
            .is_ok_and(|ip| ip.is_loopback());
    } else {
        match authority.rsplit_once(':') {
            Some((h, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => h,
            Some(_) => return false,
            None => authority,
        }
    };
    let host = host.strip_suffix('.').unwrap_or(host);
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::Ipv4Addr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// `:<数字>` か。
fn is_port_suffix(s: &str) -> bool {
    s.strip_prefix(':')
        .is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

/// Origin ヘッダがこの PC 自身のオリジン (`http(s)://<ループバックの名前>[:port]`) か。
fn is_loopback_origin(origin: &str) -> bool {
    let origin = origin.trim();
    let rest = ["http://", "https://"].iter().find_map(|scheme| {
        origin
            .get(..scheme.len())
            .filter(|p| p.eq_ignore_ascii_case(scheme))
            .map(|_| &origin[scheme.len()..])
    });
    rest.is_some_and(|authority| !authority.contains('/') && is_loopback_authority(authority))
}

/// ループバック専用パスへのリクエストが、ブラウザ経由の DNS リバインディング / 他サイトからの
/// 送信でないことを確かめる。接続元が 127.0.0.1 でも、悪意のあるページが自分のドメインを
/// 127.0.0.1 に向け直せばブラウザはこの API へ届くので、接続元の IP だけでは足りない。
/// - Host (HTTP/2 では URI の authority) がループバックの名前でなければ拒否。
///   Host が無いリクエスト (HTTP/1.0・プロセス内のテスト) はブラウザからではないので通す。
/// - Origin が付いていて、ループバックのオリジンでなければ拒否 (`null` も拒否)。
fn is_same_machine_request<B>(req: &axum::http::Request<B>) -> bool {
    use axum::http::header::{HOST, ORIGIN};
    let headers = req.headers();
    if headers.get_all(HOST).iter().count() > 1 || headers.get_all(ORIGIN).iter().count() > 1 {
        return false;
    }
    let host_ok = match headers.get(HOST) {
        Some(v) => v.to_str().is_ok_and(is_loopback_authority),
        None => req
            .uri()
            .authority()
            .is_none_or(|a| is_loopback_authority(a.as_str())),
    };
    let origin_ok = match headers.get(ORIGIN) {
        Some(v) => v.to_str().is_ok_and(is_loopback_origin),
        None => true,
    };
    host_ok && origin_ok
}

/// `/api/cast/media/{ticket}` 形式 (区切りを含まない 1 セグメント) か判定する。
fn is_cast_media_path(path: &str) -> bool {
    path.strip_prefix("/api/cast/media/")
        .is_some_and(|t| !t.is_empty() && !t.contains('/'))
}

/// `/api/tracks/{id}/rating` 形式（レーティング更新の最小権限エンドポイント）か判定する。
/// `{id}` は 1 文字以上の数字のみ。これ以外の `/api/tracks/...` パスは含めない。
fn is_rating_path(path: &str) -> bool {
    let Some(rest) = path.strip_prefix("/api/tracks/") else {
        return false;
    };
    let Some(id) = rest.strip_suffix("/rating") else {
        return false;
    };
    !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())
}

/// `/api/tracks/{id}/artwork` 形式（アートワーク設定の書き込みエンドポイント）か判定する。
/// `{id}` は 1 文字以上の数字のみ。
fn is_artwork_path(path: &str) -> bool {
    let Some(rest) = path.strip_prefix("/api/tracks/") else {
        return false;
    };
    let Some(id) = rest.strip_suffix("/artwork") else {
        return false;
    };
    !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())
}

fn is_numeric_id(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit())
}

/// `/api/tracks/upload/{uploadId}` の raw body endpoint。uploadId は PID と同形式。
fn is_track_upload_body_path(path: &str) -> bool {
    let Some(upload_id) = path.strip_prefix("/api/tracks/upload/") else {
        return false;
    };
    upload_id.len() == 16
        && upload_id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'A'..=b'F').contains(&byte))
}

/// sync 役割にだけ追加許可する LAN 書き込みパスを厳密に判定する。
fn is_sync_write(method: &axum::http::Method, path: &str) -> bool {
    use axum::http::Method;

    if method == Method::POST
        && matches!(
            path,
            "/api/tracks/genre-tags/add"
                | "/api/tracks/genre-tags/remove"
                | "/api/tracks/tags/add"
                | "/api/tracks/tags/remove"
                | "/api/tracks/upload"
                | "/api/analysis"
                | "/api/playlists"
                // CD 取り込みはライブラリへファイルと曲を足すので、ライブラリの書き込みと同じ扱い。
                | "/api/rip"
                | "/api/rip/cancel"
        )
    {
        return true;
    }

    if method == Method::PATCH {
        if let Some(track_id) = path.strip_prefix("/api/tracks/") {
            return is_numeric_id(track_id);
        }
    }

    if method == Method::PUT && is_track_upload_body_path(path) {
        return true;
    }

    let Some(rest) = path.strip_prefix("/api/playlists/") else {
        return false;
    };
    let segments: Vec<&str> = rest.split('/').collect();
    match segments.as_slice() {
        [playlist_id] if method == Method::PATCH || method == Method::DELETE => {
            is_numeric_id(playlist_id)
        }
        [playlist_id, "tracks"] if method == Method::POST || method == Method::PUT => {
            is_numeric_id(playlist_id)
        }
        [playlist_id, "tracks", track_id] if method == Method::DELETE => {
            is_numeric_id(playlist_id) && is_numeric_id(track_id)
        }
        _ => false,
    }
}

// ────────────────────── ペアリングエンドポイント ──────────────────────────

/// `POST /api/pair/start` の本文の上限 (バイト)。端末名とプラットフォームだけなので小さくてよい。
/// トークン無しで叩けるので、大きな本文でメモリやログを膨らませられないようにする。
pub(crate) const PAIR_START_BODY_LIMIT: usize = 4 * 1024;
/// 端末名・プラットフォームの最大文字数 (超えた分は切る)。ログ・標準出力・通知・承認画面に出る。
pub(crate) const PAIR_LABEL_MAX_CHARS: usize = 64;
/// 承認待ちのセッションがこれ以上あれば、新しいペアリング要求を 429 で断る
/// (トークン無しで叩けるので、要求の連打でログや通知を埋められないようにする)。
pub(crate) const PAIR_PENDING_LIMIT: usize = 20;

/// クライアントが申告した端末名・プラットフォームを整える: 制御文字を落とし、前後の空白を除き、
/// [`PAIR_LABEL_MAX_CHARS`] 文字で切る。空になれば `None`。
pub(crate) fn sanitize_pair_label(s: Option<String>) -> Option<String> {
    let cleaned: String = s?
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .chars()
        .take(PAIR_LABEL_MAX_CHARS)
        .collect();
    let cleaned = cleaned.trim_end().to_string();
    (!cleaned.is_empty()).then_some(cleaned)
}

/// POST /api/pair/start のリクエストボディ (全フィールド任意・後方互換)。
/// 本文なし・不正 JSON でも `Default` で全 None にフォールバックする。
#[derive(serde::Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct PairStartBody {
    device_name: Option<String>,
    platform: Option<String>,
}

/// POST /api/pair/start — ペアリングセッションを開始する。
/// リクエストボディ (任意): `{ "deviceName"?: String, "platform"?: String }`。
/// 本文なし (既存出荷クライアント) でも 200 を返す。生の `String` で受け、非空なら
/// JSON として解釈し、空 / パース失敗なら全 None にフォールバックする
/// (`Json` 抽出子は必須化されてしまうため使わない)。
/// レスポンス: `{ "session": String, "code": String }`
/// 併せて `pairing-requested` イベントを発火し、デスクトップに承認ポップアップを促す。
/// 本文は [`PAIR_START_BODY_LIMIT`] まで (超えると 413)、端末名・プラットフォームは
/// [`sanitize_pair_label`] で整え、承認待ちが [`PAIR_PENDING_LIMIT`] 件以上なら 429。
pub(crate) async fn pair_start(
    axum::extract::State(state): axum::extract::State<ApiState>,
    body: String,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    if state.pairings.pending_count() >= PAIR_PENDING_LIMIT {
        return (
            axum::http::StatusCode::TOO_MANY_REQUESTS,
            axum::Json(serde_json::json!({ "error": "too many pending pairing requests" })),
        )
            .into_response();
    }
    // 非空のときだけ JSON 解釈する。空 / 失敗時は全 None。
    let parsed: PairStartBody = if body.trim().is_empty() {
        PairStartBody::default()
    } else {
        serde_json::from_str(&body).unwrap_or_default()
    };
    let device_name = sanitize_pair_label(parsed.device_name);
    let platform = sanitize_pair_label(parsed.platform);

    let (session, code) = state
        .pairings
        .create_session(device_name.clone(), platform.clone());

    // セッション生成直後なので ageSecs は 0。
    state.notify_pairing_requested(
        &session,
        &code,
        device_name.as_deref(),
        platform.as_deref(),
        0,
    );

    axum::Json(serde_json::json!({ "session": session, "code": code })).into_response()
}

/// GET /api/pair/poll?session=<id> — ペアリング結果をポーリングする。
/// レスポンス:
///   - `{ "status": "pending" }` — 未承認。
///   - `{ "status": "approved", "token": String }` — 承認済み。
///   - 404 `{ "error": "not found" }` — セッション不明 / 有効期限切れ。
pub(crate) async fn pair_poll(
    axum::extract::State(state): axum::extract::State<ApiState>,
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let session = match params.get("session") {
        Some(s) => s.clone(),
        None => {
            return (
                axum::http::StatusCode::BAD_REQUEST,
                axum::Json(serde_json::json!({ "error": "missing session parameter" })),
            )
                .into_response();
        }
    };
    match state.pairings.poll(&session) {
        None => (
            axum::http::StatusCode::NOT_FOUND,
            axum::Json(serde_json::json!({ "status": "expired" })),
        )
            .into_response(),
        Some((false, _)) => axum::Json(serde_json::json!({ "status": "pending" })).into_response(),
        Some((true, token)) => {
            axum::Json(serde_json::json!({ "status": "approved", "token": token })).into_response()
        }
    }
}

/// 認証に失敗した LAN リクエストへの 401。どのサーバーが断ったかを `X-Crateforge-Server-Id` で返す
/// (クライアントが「アドレスが別の Crateforge に変わった」= 別サーバーの 401 と、自分のトークンの失効を
/// 区別するため。serverId は mDNS の TXT で LAN に既に出している値なので、新たに明かす情報ではない)。
fn unauthorized_response(state: &ApiState) -> axum::response::Response {
    use axum::response::IntoResponse;
    let mut resp = axum::http::StatusCode::UNAUTHORIZED.into_response();
    if let Some(id) = crate::server_identity::cached_server_id(state.app_data_dir()) {
        if let Ok(v) = axum::http::HeaderValue::from_str(&id) {
            resp.headers_mut().insert(SERVER_ID_HEADER, v);
        }
    }
    resp
}

/// 401 応答に載せる serverId のヘッダ名。
pub(crate) const SERVER_ID_HEADER: &str = "x-crateforge-server-id";

/// LAN からのリクエストを認証するミドルウェア。
/// - ループバック (127.x, ::1) は無条件通過。
/// - public パス (PWA 資産) はトークン不要で通過。
/// - それ以外は token クエリパラメータまたは X-API-Token ヘッダを照合する。
/// - remote は従来どおり GET、lookup POST (lookup / analysis lookup / by-ids)、/api/remote/*、
///   rating/artwork のみ許可。
/// - sync は同期に必要な曲メタデータ・プレイリスト書き込みも追加で許可。
/// リクエストが提示した LAN トークン (`?token=` を優先し、無ければ `X-API-Token` ヘッダ)。
/// `auth_guard` と、接続中にトークンの失効を確かめ直す SSE (`events`) が使う。
pub(crate) fn provided_token<B>(req: &axum::http::Request<B>) -> Option<String> {
    let query_token = req.uri().query().and_then(|q| {
        q.split('&').find_map(|part| {
            let mut kv = part.splitn(2, '=');
            let key = kv.next()?;
            let val = kv.next()?;
            if key == "token" {
                Some(val.to_string())
            } else {
                None
            }
        })
    });
    query_token.or_else(|| {
        req.headers()
            .get("X-API-Token")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string())
    })
}

async fn auth_guard(
    axum::extract::State(state): axum::extract::State<ApiState>,
    req: axum::http::Request<axum::body::Body>,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use axum::http::StatusCode;
    use axum::response::IntoResponse;

    let peer_ip = req
        .extensions()
        .get::<axum::extract::ConnectInfo<SocketAddr>>()
        .map(|ci| ci.0.ip())
        .unwrap_or_else(|| std::net::IpAddr::V4(std::net::Ipv4Addr::new(127, 0, 0, 1)));

    if peer_ip.is_loopback() {
        // ループバック専用パスは、接続元だけでなく Host / Origin もこの PC 自身のものに限る
        // (DNS リバインディング対策。ほかのパスの扱いは変えない)。
        if is_loopback_only_path(req.uri().path()) && !is_same_machine_request(&req) {
            return StatusCode::FORBIDDEN.into_response();
        }
        return next.run(req).await;
    }

    // LAN リクエスト: public パスはトークン不要で通す。
    let uri = req.uri().clone();
    let path = uri.path().to_string();
    // 変換して置き換えはライブラリのファイルを移動・削除し、取り込みはこの PC のパスを読むので、
    // LAN からはどのトークン・ロールでも (状態の取得も含めて) 受け付けない。
    if is_loopback_only_path(&path) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if is_public_path(&path) {
        return next.run(req).await;
    }

    // Cast Receiver の音源取得は LAN トークンを持たないので、このパスの GET/HEAD に限り
    // トークン検証を飛ばす。代わりにハンドラ (`handlers::cast_media`) が Media Ticket を必ず検証する。
    // 他メソッドはここを通さず従来どおりトークン検証へ進める (→ 401/403)。
    if is_cast_media_path(&path)
        && (req.method() == axum::http::Method::GET || req.method() == axum::http::Method::HEAD)
    {
        return next.run(req).await;
    }

    // LAN リクエスト: トークンを検証する。
    // 有効トークン集合 (legacy 共有トークン + デバイス別トークン) が空 = トークン
    // 未設定なので、従来どおり FORBIDDEN とする。
    if state.tokens.is_empty() {
        return StatusCode::FORBIDDEN.into_response();
    }

    // 提示されたトークンが有効集合に含まれるか。これにより共有トークンと
    // デバイス別トークンのどちらでも認証できる (後方互換)。
    let provided = provided_token(&req);
    let role = provided.as_deref().and_then(|t| state.tokens.role_for(t));

    if role.is_none() {
        return unauthorized_response(&state);
    }

    // LAN からの書き込みは原則 /api/remote/* と GET のみ許可する。
    // federation lookup / by-ids は POST だが DB を変更しない読み取り API なので例外として許可する。
    // 例外: `POST /api/tracks/{id}/rating`・`POST /api/tracks/tags/{add,remove}` と
    // `PUT`/`DELETE /api/tracks/{id}/artwork` を許可する。
    // rating / first-class tags は DB のみ（ファイルタグには触れない）で、モバイルの
    // リスニング中トリアージ用。artwork は実ファイルの埋め込みカバーを差し替える
    // （ユーザー判断で LAN 設定を許可）。メタデータ編集（`PATCH /api/tracks/{id}`）や
    // ジャンル一括書き込み・プレイリスト編集は引き続き remote から拒否する。
    let method = req.method().clone();
    let is_read_only_method = method == axum::http::Method::GET;
    // `/api/tracks/by-ids` も ID → Track の読み取り専用 lookup (モバイルのリモート画面が
    // キューの曲名を引くのに使う)。DB を変更しないので lookup と同列に許可する (#B2)。
    let is_read_only_lookup = method == axum::http::Method::POST
        && matches!(
            path.as_str(),
            "/api/tracks/lookup" | "/api/analysis/lookup" | "/api/tracks/by-ids"
        );
    let is_remote_path = path.starts_with("/api/remote");
    let is_rating_write = method == axum::http::Method::POST && is_rating_path(&path);
    // first-class Tags (Genre とは独立) は DB のみなので remote からも許可する (#125)。
    let is_tag_write = method == axum::http::Method::POST
        && matches!(
            path.as_str(),
            "/api/tracks/tags/add" | "/api/tracks/tags/remove"
        );
    // アートワーク設定 (PUT)・削除 (DELETE) も LAN から token 認証つきで許可する。
    // rating と違い実ファイル(音源)のタグを書き換えるが、ユーザー判断で LAN 設定を許可している。
    let is_artwork_write = (method == axum::http::Method::PUT
        || method == axum::http::Method::DELETE)
        && is_artwork_path(&path);
    let is_sync_write =
        role == Some(crate::devices::DeviceRole::Sync) && is_sync_write(&method, &path);

    if !is_read_only_method
        && !is_read_only_lookup
        && !is_remote_path
        && !is_rating_write
        && !is_tag_write
        && !is_artwork_write
        && !is_sync_write
    {
        return StatusCode::FORBIDDEN.into_response();
    }

    next.run(req).await
}

/// gzip 圧縮する JSON 応答の最小サイズ。小さい応答は圧縮しても得が無い。
const GZIP_MIN_BYTES: usize = 1024;

/// `Accept-Encoding` ヘッダ値が gzip を受け付けるか (`gzip` / `x-gzip` / `*`、`q=0` は拒否)。
pub(crate) fn accepts_gzip(header: &str) -> bool {
    header.split(',').any(|item| {
        let mut parts = item.split(';');
        let coding = parts.next().unwrap_or("").trim().to_ascii_lowercase();
        if !matches!(coding.as_str(), "gzip" | "x-gzip" | "*") {
            return false;
        }
        // q=0 (明示的に拒否) 以外なら可。
        !parts.any(|p| {
            let p = p.trim();
            p.strip_prefix("q=")
                .or_else(|| p.strip_prefix("Q="))
                .and_then(|q| q.trim().parse::<f32>().ok())
                .is_some_and(|q| q <= 0.0)
        })
    })
}

/// JSON 応答を gzip 圧縮するミドルウェア (#B10)。
/// モバイルは全曲一覧 (`/api/tracks?limit=100000`) を一括で取るため、数万曲だと数十 MB の
/// JSON になる。JSON は圧縮率が高い (概ね 1/8〜1/10) ので LAN 転送時間を大きく減らせる。
/// - `Accept-Encoding` に gzip があり、`Content-Type: application/json` で、未エンコードかつ
///   `GZIP_MIN_BYTES` 以上の応答だけを圧縮する。音声ストリーム・画像・HTML は触らない
///   (Range 応答や chunked ストリーミングを壊さないため)。
/// - RN の fetch (iOS NSURLSession / Android OkHttp) は透過的に展開する。
async fn gzip_json(
    req: axum::http::Request<axum::body::Body>,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use axum::http::header::{
        HeaderValue, ACCEPT_ENCODING, CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_TYPE, VARY,
    };
    use axum::response::IntoResponse;

    let wants_gzip = req
        .headers()
        .get_all(ACCEPT_ENCODING)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .any(accepts_gzip);
    let resp = next.run(req).await;
    if !wants_gzip || resp.headers().contains_key(CONTENT_ENCODING) {
        return resp;
    }
    let is_json = resp
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| {
            ct.trim_start()
                .to_ascii_lowercase()
                .starts_with("application/json")
        });
    if !is_json {
        return resp;
    }

    let (mut parts, body) = resp.into_parts();
    // axum::Json の応答は既にメモリ上にあるので、全量を読み出しても追加のメモリ負担は小さい。
    let bytes = match axum::body::to_bytes(body, usize::MAX).await {
        Ok(b) => b,
        Err(_) => return axum::http::StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    };
    if bytes.len() < GZIP_MIN_BYTES {
        return axum::response::Response::from_parts(parts, axum::body::Body::from(bytes));
    }
    // 大きい応答の圧縮は CPU を食うので blocking プールで行う。
    let compressed = tokio::task::spawn_blocking(move || {
        use std::io::Write;
        let mut enc = flate2::write::GzEncoder::new(
            Vec::with_capacity(bytes.len() / 4),
            flate2::Compression::fast(),
        );
        enc.write_all(&bytes)
            .and_then(|_| enc.finish())
            .map_err(|_| bytes)
    })
    .await;
    match compressed {
        Ok(Ok(gz)) => {
            parts
                .headers
                .insert(CONTENT_ENCODING, HeaderValue::from_static("gzip"));
            parts.headers.remove(CONTENT_LENGTH);
            parts
                .headers
                .append(VARY, HeaderValue::from_static("accept-encoding"));
            axum::response::Response::from_parts(parts, axum::body::Body::from(gz))
        }
        // 圧縮失敗時は元の本文をそのまま返す。
        Ok(Err(orig)) => axum::response::Response::from_parts(parts, axum::body::Body::from(orig)),
        Err(_) => axum::http::StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

/// アートワーク設定 (PUT artwork) のリクエストボディ上限 (20 MiB)。
/// axum 既定の 2 MiB ではカバー画像が入りきらないことがあるため引き上げる。
const ARTWORK_MAX_BYTES: usize = 20 * 1024 * 1024;

/// `/api` 以下の全ルートを束ねた Router を返す。
pub fn router(state: ApiState) -> Router {
    Router::new()
        // ウェブプレイヤー
        .route("/", get(serve_webplayer))
        // PWA 資産 (public: トークン不要)
        .route("/manifest.webmanifest", get(serve_manifest))
        .route("/icon-512.png", get(serve_icon_512))
        .route("/icon-192.png", get(serve_icon_192))
        .route("/apple-touch-icon.png", get(serve_apple_touch_icon))
        .route("/favicon.ico", get(serve_favicon))
        // 読み取り
        .route("/api/health", get(handlers::health))
        // EventSink のイベントを SSE で流す (#88)。認証は auth_guard に従う (GET なので
        // LAN からもトークンがあれば読める)。ペアリング要求だけはループバックにしか流さない。
        .route("/api/events", get(events::stream_events))
        .route("/api/now-playing", get(handlers::get_now_playing))
        .route(
            "/api/tracks",
            get(handlers::list_tracks).patch(handlers::patch_tracks_bulk),
        )
        .route("/api/tracks/by-ids", post(handlers::tracks_by_ids))
        .route("/api/tracks/lookup", post(handlers::tracks_lookup))
        // 曲ごとに違う編集をまとめて適用する。静的セグメントなので `/api/tracks/{trackId}` より優先。
        // LAN からは書き込み許可リストに入れていないため 403 (ループバック専用)。
        .route(
            "/api/tracks/batch",
            axum::routing::patch(handlers::patch_tracks_batch),
        )
        // `?notify=false` でためた library-changed をまとめて 1 回送る (ループバック専用)。
        .route("/api/library/notify", post(handlers::flush_library_notify))
        // 解析キュー投入 (この PC で解析を走らせる)。静的セグメントなので
        // `/api/tracks/{trackId}` より優先解決される。`POST /api/analysis` (結果アップロード) とは別物。
        // LAN からは書き込み許可リストに入れていないため 403 (ループバック専用)。
        .route("/api/tracks/analyze", post(handlers::analyze_tracks))
        .route("/api/analysis/lookup", post(handlers::analysis_lookup))
        .route("/api/analysis/status", get(handlers::get_analysis_status))
        .route(
            "/api/analysis",
            post(handlers::upload_analyses).layer(axum::extract::DefaultBodyLimit::max(
                handlers::ANALYSIS_UPLOAD_MAX_BYTES,
            )),
        )
        // GET と PATCH を 1 つの MethodRouter に合流させる (axum 0.8 は同一パスを
        // 別 .route で重ねると panic するため)。PATCH ハンドラは下の「書き込み」節参照。
        .route(
            "/api/tracks/{trackId}",
            get(handlers::get_track).patch(handlers::patch_track),
        )
        .route(
            "/api/tracks/{trackId}/rating",
            post(handlers::set_track_rating),
        )
        .route(
            "/api/tracks/{trackId}/analysis",
            get(handlers::get_track_analysis),
        )
        .route(
            "/api/tracks/{trackId}/similar",
            get(handlers::get_similar_tracks),
        )
        .route("/api/tracks/{trackId}/stream", get(handlers::stream_track))
        .route(
            "/api/tracks/{trackId}/artwork",
            get(handlers::stream_artwork)
                .put(handlers::set_track_artwork)
                .delete(handlers::delete_track_artwork)
                .layer(axum::extract::DefaultBodyLimit::max(ARTWORK_MAX_BYTES)),
        )
        // 操作履歴 (#126)。一覧・詳細は GET なので LAN からも読める。Undo (POST) は
        // LAN の書き込み許可リストに入れていないためループバック専用 (PATCH /api/tracks と同じ)。
        .route("/api/activity", get(handlers::list_activity))
        .route("/api/activity/{id}", get(handlers::get_activity))
        .route("/api/activity/{id}/undo", post(handlers::undo_activity))
        .route("/api/stats", get(handlers::get_stats))
        .route("/api/genres", get(handlers::get_genres))
        .route("/api/tags", get(handlers::get_tags))
        .route("/api/albums", get(handlers::get_albums))
        .route("/api/artists", get(handlers::get_artists))
        .route(
            "/api/playlists",
            get(handlers::list_playlists).post(handlers::create_playlist),
        )
        .route(
            "/api/playlists/{playlistId}",
            get(handlers::get_playlist)
                .patch(handlers::patch_playlist)
                .delete(handlers::delete_playlist),
        )
        .route(
            "/api/playlists/{playlistId}/size-estimate",
            get(handlers::playlist_size_estimate),
        )
        .route(
            "/api/playlists/{playlistId}/tracks",
            get(handlers::playlist_tracks)
                .post(handlers::add_tracks)
                .put(handlers::replace_playlist_tracks),
        )
        // 書き込み
        .route(
            "/api/playlists/{playlistId}/tracks/{trackId}",
            delete(handlers::remove_track),
        )
        // 曲メタデータ書き込み。静的セグメント genre-tags / tags は動的 {trackId} と
        // 衝突しない (axum 0.8 は静的セグメントを優先解決する)。
        .route("/api/tracks/genre-tags/add", post(handlers::add_genre_tags))
        .route(
            "/api/tracks/genre-tags/remove",
            post(handlers::remove_genre_tags),
        )
        .route("/api/tracks/tags/add", post(handlers::add_track_tags))
        .route("/api/tracks/tags/remove", post(handlers::remove_track_tags))
        .route("/api/tracks/{trackId}/tags", get(handlers::get_track_tags))
        .route("/api/tracks/upload", post(handlers::prepare_track_upload))
        .route(
            "/api/tracks/upload/{uploadId}",
            axum::routing::put(handlers::upload_track_body).layer(
                axum::extract::DefaultBodyLimit::max(
                    handlers::TRACK_UPLOAD_MAX_BYTES as usize + 1024 * 1024,
                ),
            ),
        )
        // ペアリング (public: トークン不要)
        .route(
            "/api/pair/start",
            post(pair_start).layer(axum::extract::DefaultBodyLimit::max(PAIR_START_BODY_LIMIT)),
        )
        .route("/api/pair/poll", get(pair_poll))
        // 管理 API (#88)。ヘッドレス起動でペアリングを承認する `crateforge pair approve` が叩く。
        // auth_guard でループバック専用 (LAN は 403) にしたうえで、このルートだけに掛ける
        // admin_guard が「ループバック + Host/Origin + 管理用シークレット」をすべて確かめる。
        .route(
            "/api/admin/pair/approve",
            post(admin::approve_pairing).route_layer(axum::middleware::from_fn_with_state(
                state.clone(),
                admin::admin_guard,
            )),
        )
        .route(
            "/api/admin/library/relocate",
            post(admin::relocate_library).route_layer(axum::middleware::from_fn_with_state(
                state.clone(),
                admin::admin_guard,
            )),
        )
        .route(
            "/api/admin/library/relocate/suggestions",
            get(admin::relocate_suggestions).route_layer(axum::middleware::from_fn_with_state(
                state.clone(),
                admin::admin_guard,
            )),
        )
        .route(
            "/api/admin/pair/pending",
            get(admin::pending_pairings).route_layer(axum::middleware::from_fn_with_state(
                state.clone(),
                admin::admin_guard,
            )),
        )
        // リモートコントロール
        .route("/api/remote/queue", get(remote::remote_get_queue))
        .route("/api/remote/state", get(remote::remote_get_state))
        .route("/api/remote/play", post(remote::remote_play))
        .route("/api/remote/pause", post(remote::remote_pause))
        .route("/api/remote/resume", post(remote::remote_resume))
        .route("/api/remote/stop", post(remote::remote_stop))
        .route("/api/remote/next", post(remote::remote_next))
        .route("/api/remote/prev", post(remote::remote_prev))
        .route("/api/remote/seek", post(remote::remote_seek))
        .route("/api/remote/set-queue", post(remote::remote_set_queue))
        .route("/api/remote/play-at", post(remote::remote_play_at))
        .route("/api/remote/volume", post(remote::remote_volume))
        .route("/api/remote/shuffle", post(remote::remote_shuffle))
        .route("/api/remote/repeat", post(remote::remote_repeat))
        // 変換して置き換え (バックグラウンドジョブ)。ファイルを移動・削除するので
        // auth_guard でループバック専用にしている (LAN はロール・トークンに関係なく 403)。
        .route(
            "/api/convert-replace",
            post(handlers::start_convert_replace),
        )
        .route(
            "/api/convert-replace/{jobId}",
            get(handlers::get_convert_replace_job),
        )
        // ファイル / フォルダの取り込み。この PC のパスを読むので
        // auth_guard でループバック専用にしている (LAN はロール・トークンに関係なく 403)。
        .route("/api/import/plan", post(handlers::plan_import))
        .route("/api/import", post(handlers::import_tracks))
        // CD 取り込み (#88)。POST は LAN からは sync ロールだけ (is_sync_write)。
        .route("/api/disc/drives", get(rip::list_drives))
        .route("/api/disc", get(rip::get_disc))
        .route("/api/disc/lookup", get(rip::lookup_disc))
        .route("/api/rip", get(rip::get_rip).post(rip::start_rip))
        .route("/api/rip/cancel", post(rip::cancel_rip))
        // Cast Receiver 向け音源配信 (Media Ticket で認可。GET は HEAD も受ける)
        .route("/api/cast/media/{ticket}", get(handlers::cast_media))
        // 認証ミドルウェアを全ルートに適用 (with_state の前に route_layer)。
        .route_layer(axum::middleware::from_fn_with_state(
            state.clone(),
            auth_guard,
        ))
        // `?notify=false` (書き込み後の library-changed を送らずにためる) をリクエスト中だけ有効にする。
        .route_layer(axum::middleware::from_fn(notify::notify_option))
        // JSON 応答の gzip 圧縮 (認証の外側。401/403 は空ボディなので素通り)。
        .layer(axum::middleware::from_fn(gzip_json))
        .with_state(state)
}

/// 起動中サーバーのハンドル。`stop` で graceful shutdown を発火する。
pub struct ServerControl {
    /// 実際に bind したアドレス (port 0 やフォールバック時に解決済みの値を知るため)。
    /// `get_api_server_status` がここから実 bind ポートを読み出し、url / lan_urls /
    /// port 表示を実際のポートに合わせる (フォールバックしても QR が正しいポートを指す)。
    pub addr: SocketAddr,
    /// 停止合図 ([`ApiState::shutdown`] と同じもの)。cancel でグレースフル停止を始め、
    /// 開いている SSE も閉じる。
    shutdown: tokio_util::sync::CancellationToken,
    /// serve タスクのハンドル。`stop` でタスク終了を待ち合わせる (ポート解放の同期)。
    handle: crate::rt::JoinHandle<()>,
    /// LAN 公開時の mDNS 広告 (None = LAN 無効 / 広告失敗)。
    /// `ServerControl` が drop されると `MdnsAdvertiser` の `Drop` が走り、
    /// ネットワークから広告を取り下げる (停止に追従)。
    #[allow(dead_code)]
    mdns: Option<crate::mdns::MdnsAdvertiser>,
    /// 実 bind ポートを書いたファイル (`<app_data_dir>/server-port`)。停止時に消す。
    /// ヘッドレス (`RunMode::Server`) のときだけ書く (デスクトップは書かない。下の `start` を参照)。
    port_file: Option<PathBuf>,
}

/// 起動中のサーバーの実 bind ポートを書くファイル名 (`<app_data_dir>/server-port`)。
/// `crateforge pair` (CLI) が接続先を知るために読む。設定のポートが使用中でフォールバックしたときや、
/// `--port` で設定を上書きして起動したときは、DB の設定値と実ポートが食い違うため。
///
/// `--server` (ヘッドレス・トレイ常駐 = `RunMode::Server`) のときだけ書く。`--server` なしのデスクトップ版は終了時に `stop` を通らないことがあり
/// (古い値が残る)、同じデータフォルダでヘッドレスと同時に動くとヘッドレスの値を上書きしてしまうため。
/// プロセスが強制終了されて古い値が残ったときは、CLI が設定のポートへ繋ぎ直す (`cli::pair_ports`)。
pub const SERVER_PORT_FILE: &str = "server-port";

/// `server-port` を読む (無い・壊れていれば `None`)。
pub fn read_server_port(app_data_dir: &std::path::Path) -> Option<u16> {
    std::fs::read_to_string(app_data_dir.join(SERVER_PORT_FILE))
        .ok()?
        .trim()
        .parse()
        .ok()
}

impl ServerControl {
    /// 広告中なら、新しいサーバー名で mDNS 広告を張り直す (LAN 無効 / 広告なしなら何もしない)。
    /// 古い広告を先に取り下げてから登録する。失敗は warn ログのみ (非致命)。
    pub fn readvertise(&mut self, identity: &crate::mdns::AdvertIdentity) {
        if self.mdns.take().is_none() {
            return;
        }
        match crate::mdns::MdnsAdvertiser::start(self.addr.port(), identity) {
            Ok(adv) => self.mdns = Some(adv),
            Err(e) => crate::logging::write_line(
                "warn",
                &format!("mDNS re-advertise failed (non-fatal): {e}"),
            ),
        }
    }

    /// グレースフル停止を要求し、serve タスクの終了を待ってから戻る。
    /// これにより `stop()` から戻った時点でリスナー (ポート) が解放済みになり、
    /// 直後の `start()` が "address in use" で race しなくなる。
    /// 最大 3 秒待ち、終わらなければ abort して即座に解放する。
    pub fn stop(self) {
        self.stop_within(Duration::from_secs(3));
    }

    /// [`stop`](Self::stop) の待ち時間を指定する版。アプリの終了時のように、すぐプロセスが
    /// 終わるのでポートの解放を長く待たなくてよいときに短くする。
    pub fn stop_within(self, timeout: Duration) {
        // 実ポートのファイルは、自分が書いた値のままのときだけ消す (後から起動した別の
        // サーバーが書き換えていたら残す)。
        if let Some(path) = &self.port_file {
            let ours = self.addr.port().to_string();
            if std::fs::read_to_string(path).is_ok_and(|s| s.trim() == ours) {
                let _ = std::fs::remove_file(path);
            }
        }
        // グレースフル停止を要求する。同じ合図で SSE (`/api/events`) のストリームも終わるので、
        // 購読中のクライアントがいてもグレースフル停止が応答ボディを待って詰まらない。
        self.shutdown.cancel();
        // serve タスクの終了を待つ。タイムアウトしたら abort して即解放する。
        // JoinHandle は Unpin かつ Future なので `&mut handle` を await でき、
        // タイムアウト時 (Err) にも handle 本体が残るので abort を呼べる。
        let mut handle = self.handle;
        crate::rt::block_on(async move {
            if tokio::time::timeout(timeout, &mut handle).await.is_err() {
                // 時間内に終わらなければ abort してポートを即解放する。
                handle.abort();
            }
        });
    }
}

/// `port` で bind して serve を Tauri のランタイムに spawn する。
/// `lan=true` のときは `0.0.0.0` で待受し LAN に公開する (既定は `127.0.0.1`)。
/// bind 失敗 (ポート使用中など) は同期的にエラーを返すので、呼び出し側で
/// ユーザーへ通知できる。serve 自体は非同期に走る。
///
/// `AppHandle` は受け取らない (#88)。デスクトップ専用の機能は `services.desktop` で渡す
/// (ヘッドレスでは `None`)。
pub fn start(
    ctx: AppCtx,
    port: u16,
    lan: bool,
    services: ApiServices,
) -> Result<ServerControl, String> {
    let app_data_dir = ctx.app_data_dir.clone();
    let writes_port_file = ctx.mode() == crate::app_ctx::RunMode::Server;
    let tokens = services.tokens.clone();
    let ip = if lan { [0, 0, 0, 0] } else { [127, 0, 0, 1] };
    // bind は同期的に確定させたいので block_on で待つ (crate::rt。デスクトップでは tauri の tokio)。
    // SO_REUSEADDR (unix では SO_REUSEPORT も) を立てて bind することで、直前の
    // ソケットが TIME_WAIT/teardown 中でも再 bind できるようにする。それでも
    // 失敗する場合 (使用中 / Windows の予約ポート範囲) は候補ポートへフォールバックする。
    let listener = crate::rt::block_on(async move { bind_with_fallback(ip, port).await })
        .map_err(|e| format!("bind 127.0.0.1:{port} failed: {e}"))?;
    let local = listener.local_addr().map_err(|e| e.to_string())?;

    // 起動のたびに DB を単一の真実の源として有効トークン集合を同期する
    // (legacy `api_token` + 全デバイストークン)。失効/再生成/初回トークン生成は
    // すべて DB へ書かれているため、ここで再構築すれば再起動後も整合する。
    // DB を開けないのは致命ではない (既存の集合のまま続行) ので warn に留める。
    match crate::db::Database::open(&app_data_dir) {
        Ok(db) => {
            crate::devices::reload_valid_tokens(&db, &tokens);
            // 前回の異常終了で残った upload の一時ファイル・metadata を掃除する。
            handlers::gc_upload_artifacts(
                &app_data_dir,
                db.organize_root().map(PathBuf::from).as_deref(),
            );
        }
        Err(e) => crate::logging::write_line(
            "warn",
            &format!("valid token reload skipped (db open failed): {e}"),
        ),
    }

    // mDNS TXT 用の識別情報 (LAN 公開時のみ)。DB が読めなければ広告しない。
    let advert_identity = if lan {
        crate::mdns::AdvertIdentity::load(&app_data_dir)
    } else {
        None
    };
    // 管理用シークレット (`/api/admin/*` と `crateforge pair` 用) が無ければ作る (#88)。
    // 失敗しても API サーバー自体は動かす (管理 API がすべて 401 になるだけ)。
    if let Err(e) = admin::ensure_admin_token(&app_data_dir) {
        crate::logging::write_line("warn", &format!("admin token create failed: {e}"));
    }
    // CLI が接続先を知るための実ポート (ヘッドレスのときだけ。SERVER_PORT_FILE を参照)。
    // 書けなくても致命ではない (CLI は DB の設定を見る)。
    let port_file = if writes_port_file {
        let path = app_data_dir.join(SERVER_PORT_FILE);
        match std::fs::write(&path, local.port().to_string()) {
            Ok(()) => Some(path),
            Err(e) => {
                crate::logging::write_line("warn", &format!("server-port write failed: {e}"));
                None
            }
        }
    } else {
        None
    };

    // Media Ticket は呼び出し側が managed state と共有するものを渡す
    // (未登録の構成では空のレジストリ = 全拒否)。
    let state = ApiState::new(ctx, services);
    let shutdown = state.shutdown.clone();
    let graceful = shutdown.clone();
    let svc = router(state).into_make_service_with_connect_info::<SocketAddr>();
    let handle = crate::rt::spawn(async move {
        let _ = axum::serve(listener, svc)
            .with_graceful_shutdown(graceful.cancelled_owned())
            .await;
    });

    // LAN 公開時のみ mDNS で広告する。広告はベストエフォートで、失敗しても
    // サーバー稼働は止めない (warn ログのみ)。実 bind ポート (local.port()) を
    // 広告するので、フォールバックでポートがズレても正しい値が伝わる。
    let mdns = if lan {
        match advert_identity {
            Some(identity) => match crate::mdns::MdnsAdvertiser::start(local.port(), &identity) {
                Ok(adv) => Some(adv),
                Err(e) => {
                    crate::logging::write_line(
                        "warn",
                        &format!("mDNS advertise failed (non-fatal): {e}"),
                    );
                    None
                }
            },
            None => {
                crate::logging::write_line(
                    "warn",
                    "mDNS advertise skipped (server identity unavailable)",
                );
                None
            }
        }
    } else {
        None
    };

    Ok(ServerControl {
        addr: local,
        shutdown,
        handle,
        mdns,
        port_file,
    })
}

/// 希望ポートで bind を試み、失敗したら候補ポート列へフォールバックする。
///
/// 候補列: `[requested_port, 9797, 18787, 28787, 38787, 0]`。先頭が希望ポート、
/// 続いて散らばった固定候補、最後に `0` (= OS が空きポートを自動割当)。
/// 候補を隣接させず散らすのは、Windows の予約ポート範囲が連続するため
/// 8788 など隣接ポートも同じ範囲で弾かれやすいから。`requested_port` と重複する
/// 固定候補はスキップする。`0` は予約範囲から割り当てられないため最終手段として確実。
///
/// 各候補について [`bind_reuse`] を試し:
/// - `Ok` → そのリスナーを返す。実 bind ポートが希望ポートと異なれば warn ログに残す。
/// - `Err` (`AddrInUse` / `PermissionDenied` / その他いずれも) → 次候補へ進み last_err を保持。
///
/// 全候補が失敗したら last_err を返す (`0` がある限り通常ここには来ない)。
async fn bind_with_fallback(
    ip: [u8; 4],
    requested_port: u16,
) -> std::io::Result<tokio::net::TcpListener> {
    // 候補列: 希望 → 散らした固定候補 → 0 (OS 自動割当)。
    // requested_port と重複する固定候補はスキップする (先頭で既に試すため)。
    let mut candidates: Vec<u16> = vec![requested_port];
    for &cand in &[9797u16, 18787, 28787, 38787, 0] {
        if cand != requested_port {
            candidates.push(cand);
        }
    }

    let mut last_err: Option<std::io::Error> = None;
    for cand in candidates {
        let addr = SocketAddr::from((ip, cand));
        match bind_reuse(addr).await {
            Ok(listener) => {
                let bound_port = listener.local_addr()?.port();
                if bound_port != requested_port {
                    crate::logging::write_line(
                        "warn",
                        &format!(
                            "API port {requested_port} unavailable; bound fallback port {bound_port}"
                        ),
                    );
                }
                return Ok(listener);
            }
            // 使用中 (AddrInUse) や権限拒否 (PermissionDenied = Windows の予約ポート
            // 範囲) はもちろん、それ以外のエラーも堅牢性を優先して次候補へ進める
            // (候補が尽きたら last_err を返す)。
            Err(e) => {
                last_err = Some(e);
            }
        }
    }

    Err(last_err.unwrap_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::AddrInUse,
            "no candidate port could be bound",
        )
    }))
}

/// SO_REUSEADDR を設定して bind し、tokio リスナーへ変換する。
/// `AddrInUse` のときだけ最大 10 回 (各 100ms) リトライする (直前ソケットの teardown 待ち)。
/// それ以外のエラーは即座に返す。
///
/// SO_REUSEPORT は立てない (D7): 立てると別プロセス (2 つ目の Crateforge) が同じポートに
/// 同時 bind でき、カーネルがリクエストを両者に振り分けてしまう。SO_REUSEADDR だけなら
/// 待ち受け中のポートとは衝突 (AddrInUse) し、TIME_WAIT の残る再起動時の再 bind は通る。
/// Windows の SO_REUSEADDR は「使用中ポートの横取り」を許す意味になるため立てない
/// (Windows は TIME_WAIT が待ち受けポートの再 bind を妨げない)。
async fn bind_reuse(addr: SocketAddr) -> std::io::Result<tokio::net::TcpListener> {
    use socket2::{Domain, Protocol, Socket, Type};

    let domain = if addr.is_ipv6() {
        Domain::IPV6
    } else {
        Domain::IPV4
    };

    let mut last_err: Option<std::io::Error> = None;
    for attempt in 0..10 {
        let socket = Socket::new(domain, Type::STREAM, Some(Protocol::TCP))?;
        #[cfg(not(windows))]
        socket.set_reuse_address(true)?;
        // 非ブロッキングにしてから tokio へ渡す (from_std の前提)。
        socket.set_nonblocking(true)?;

        match socket.bind(&addr.into()) {
            Ok(()) => {
                socket.listen(1024)?;
                let std_listener: std::net::TcpListener = socket.into();
                return tokio::net::TcpListener::from_std(std_listener);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
                // 直前のソケットがまだ解放されきっていない。少し待って再試行する。
                last_err = Some(e);
                if attempt + 1 < 10 {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }
            Err(e) => return Err(e),
        }
    }
    Err(last_err
        .unwrap_or_else(|| std::io::Error::new(std::io::ErrorKind::AddrInUse, "address in use")))
}

#[cfg(test)]
mod activity_tests;

#[cfg(test)]
mod rip_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use serde_json::{json, Value};
    use tower::ServiceExt; // for `oneshot`

    /// テスト用にファイルベースの一時 DB を作り、(tempdir, Router) を返す。
    /// tempdir は drop されると消えるので呼び出し側で生かしておくこと。
    fn setup() -> (tempfile::TempDir, Router) {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::Database::open(dir.path()).unwrap();
        seed(&db);
        let app = router(ApiState {
            ctx: crate::app_ctx::AppCtx::for_test(dir.path()),
            library_coalescer: Default::default(),
            analyzer: None,
            now_playing: None,
            desktop: None,
            tokens: crate::devices::ValidTokens::default(),
            pairings: crate::pairing::PairingRegistry::default(),
            cast_tickets: Default::default(),
            held_changes: Default::default(),
            shutdown: Default::default(),
        });
        (dir, app)
    }

    /// 複数曲 + プレイリスト + 一部に解析結果を投入する。
    /// rating は 0-100 スケール (star4 = 80) で入れる。
    fn seed(db: &crate::db::Database) {
        let rows = [
            // (track_id, name, artist, album, genre, year, rating)
            (1, "Sunrise", "Alpha", "Dawn", "House", 2019, 80),
            (2, "Midnight", "Beta", "Night", "Techno", 2020, 100),
            (3, "Afternoon", "Gamma", "Day", "DeepHouse", 2018, 60),
            (4, "Evening", "Delta", "Dusk", "Trance", 2021, 40),
            (5, "Noon", "Epsilon", "Bright", "Ambient", 2017, 0),
        ];
        for (tid, name, artist, album, genre, year, rating) in rows {
            db.conn
                .execute(
                    "INSERT INTO tracks
                        (track_id, persistent_id, name, artist, album, genre, year, rating,
                         total_time_ms, file_exists)
                     VALUES (?1, printf('%016X', ?1), ?2, ?3, ?4, ?5, ?6, ?7, 200000, 1)",
                    rusqlite::params![tid, name, artist, album, genre, year, rating],
                )
                .unwrap();
        }

        // プレイリスト 1 件 (空)。書き込みフローのテストでここに足す。
        db.conn
            .execute(
                "INSERT INTO playlists (playlist_id, name, is_folder, is_smart, is_user_created)
                 VALUES (100, 'My List', 0, 0, 1)",
                [],
            )
            .unwrap();
        db.conn
            .execute(
                "INSERT INTO playlist_tracks (playlist_id, track_id, sort_index) VALUES (100, 1, 0)",
                [],
            )
            .unwrap();

        // track 1, 2 に解析結果を投入 (track 3-5 は未解析)。
        // vector は JSON 文字列、bpm/key/energy も埋めて similar の有意味なケースを作る。
        insert_analysis(db, 1, 128.0, "8A", 0.7, "[0.0, 0.0]");
        insert_analysis(db, 2, 128.0, "8A", 0.7, "[0.1, 0.0]");
    }

    fn insert_analysis(
        db: &crate::db::Database,
        track_id: i64,
        bpm: f64,
        key: &str,
        energy: f64,
        vector_json: &str,
    ) {
        db.conn
            .execute(
                "INSERT INTO track_analysis
                    (persistent_id, track_id, version, analyzed_at, bpm, key_camelot, key_name,
                     energy, loudness_lufs, replaygain_db, vector, peaks)
                 SELECT persistent_id, track_id, 2, '2026-01-01T00:00:00Z',
                        ?2, ?3, NULL, ?4, NULL, NULL, ?5, '[0.25, 0.75]'
                 FROM tracks WHERE track_id = ?1",
                rusqlite::params![track_id, bpm, key, energy, vector_json],
            )
            .unwrap();
    }

    /// 1 リクエストを Router に流し、(status, body の JSON) を返す。
    /// body が空 (204 等) のときは `Value::Null` を返す。
    async fn req(app: Router, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        req_with_headers(app, method, uri, &[], body).await
    }

    /// `req` に任意のリクエストヘッダー (例: `If-Match`) を足した版。
    async fn req_with_headers(
        app: Router,
        method: &str,
        uri: &str,
        headers: &[(&str, &str)],
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut builder = Request::builder().method(method).uri(uri);
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }
        let request = match body {
            Some(b) => {
                builder = builder.header("content-type", "application/json");
                builder.body(Body::from(b.to_string())).unwrap()
            }
            None => builder.body(Body::empty()).unwrap(),
        };
        let resp = app.oneshot(request).await.unwrap();
        let status = resp.status();
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        let value = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        };
        (status, value)
    }

    async fn raw_req(
        app: Router,
        method: &str,
        uri: &str,
        body: &'static [u8],
    ) -> (StatusCode, Value) {
        let request = Request::builder()
            .method(method)
            .uri(uri)
            .header("content-type", "application/octet-stream")
            .body(Body::from(body))
            .unwrap();
        let response = app.oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        (status, value)
    }

    fn upload_metadata(persistent_id: &str, file_size: u64) -> Value {
        json!({
            "persistentId": persistent_id,
            "name": "Slave Song",
            "artist": "Slave Artist",
            "albumArtist": "Slave Album Artist",
            "album": "Slave Album",
            "genre": "House",
            "year": 2026,
            "bpm": 128,
            "comments": "uploaded",
            "trackNumber": 3,
            "trackCount": 9,
            "discNumber": 1,
            "discCount": 1,
            "compilation": false,
            "rating": 80,
            "totalTimeMs": 123456,
            "fileName": "slave.flac",
            "fileSize": file_size,
        })
    }

    /// 非ループバックの LAN リクエストを流す。`token=None` はトークン未提示。
    async fn lan_req(
        app: Router,
        token: Option<&str>,
        method: &str,
        uri: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        use axum::extract::ConnectInfo;

        let mut builder = Request::builder().method(method).uri(uri);
        if let Some(token) = token {
            builder = builder.header("X-API-Token", token);
        }
        let mut request = match body {
            Some(body) => builder
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
            None => builder.body(Body::empty()).unwrap(),
        };
        request
            .extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([192, 168, 1, 50], 54321))));
        let response = app.oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let value = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        };
        (status, value)
    }

    // ===== ケース 1: health =====
    #[tokio::test]
    async fn case01_health_reports_track_count() {
        let (dir, app) = setup();
        let (status, body) = req(app.clone(), "GET", "/api/health", None).await;
        assert_eq!(status, StatusCode::OK);
        // 未設定時の既定名はホスト名 (mDNS のインスタンス名と同じ)。
        assert_eq!(body["name"], crate::server_identity::default_server_name());
        assert_eq!(body["trackCount"], 5);
        assert!(body["version"].is_string());
        let server_id = body["serverId"].as_str().unwrap();
        assert_eq!(server_id.len(), 16);
        assert!(server_id.bytes().all(|byte| byte.is_ascii_hexdigit()));

        // 2 回目も app_state に保存された同じ ID を返す。
        let (_, second) = req(app.clone(), "GET", "/api/health", None).await;
        assert_eq!(second["serverId"], body["serverId"]);

        // server_name が設定されていれば既定名より優先する。
        crate::db::Database::open(dir.path())
            .unwrap()
            .set_state("server_name", "Studio Master")
            .unwrap();
        let (_, named) = req(app.clone(), "GET", "/api/health", None).await;
        assert_eq!(named["name"], "Studio Master");

        // 空文字にクリアすると既定名 (ホスト名) に戻る。
        crate::server_identity::save_server_name(
            &crate::db::Database::open(dir.path()).unwrap(),
            "  ",
        )
        .unwrap();
        let (_, cleared) = req(app, "GET", "/api/health", None).await;
        assert_eq!(
            cleared["name"],
            crate::server_identity::default_server_name()
        );
    }

    // ===== ケース 2: 全件 / limit / offset =====
    #[tokio::test]
    async fn case02_tracks_limit_and_offset() {
        let (_dir, app) = setup();

        let (status, body) = req(app.clone(), "GET", "/api/tracks", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body.as_array().unwrap().len(), 5);

        let (_, one) = req(app.clone(), "GET", "/api/tracks?limit=1", None).await;
        assert_eq!(one.as_array().unwrap().len(), 1);

        // 既定ソートは name 昇順。offset でズレることを track_id の差で確認。
        let (_, all) = req(app.clone(), "GET", "/api/tracks", None).await;
        let (_, off) = req(app, "GET", "/api/tracks?offset=2", None).await;
        assert_eq!(off.as_array().unwrap().len(), 3);
        // offset=2 の先頭は全件の 3 番目と一致する。
        assert_eq!(off[0]["trackId"], all[2]["trackId"]);
    }

    // ===== ケース 3: テキスト検索 =====
    #[tokio::test]
    async fn case03_tracks_text_query() {
        let (_dir, app) = setup();
        let (status, body) = req(app, "GET", "/api/tracks?q=Midnight", None).await;
        assert_eq!(status, StatusCode::OK);
        let arr = body.as_array().unwrap();
        assert_eq!(arr.len(), 1);
        assert_eq!(arr[0]["trackId"], 2);
    }

    // ===== ケース 4: ratingMin (0-100 スケール, star4 = 80) =====
    #[tokio::test]
    async fn case04_tracks_rating_min() {
        let (_dir, app) = setup();
        let (status, body) = req(app, "GET", "/api/tracks?ratingMin=80", None).await;
        assert_eq!(status, StatusCode::OK);
        let arr = body.as_array().unwrap();
        // rating >= 80 は track 1 (80) と 2 (100)。
        let ids: Vec<i64> = arr.iter().map(|t| t["trackId"].as_i64().unwrap()).collect();
        assert_eq!(ids.len(), 2);
        assert!(ids.contains(&1));
        assert!(ids.contains(&2));
    }

    // ===== ケース 5: genre はタグ単位の完全一致 (docs/genre/design.md §3) =====
    #[tokio::test]
    async fn case05_tracks_genre() {
        let (dir, app) = setup();
        let ids_of = |body: &Value| -> Vec<i64> {
            body.as_array()
                .unwrap()
                .iter()
                .map(|t| t["trackId"].as_i64().unwrap())
                .collect()
        };

        // seed: 1 = "House", 3 = "DeepHouse"。House タグを持つのは 1 だけ (大小無視)。
        for uri in ["/api/tracks?genre=House", "/api/tracks?genre=house"] {
            let (status, body) = req(app.clone(), "GET", uri, None).await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(ids_of(&body), vec![1], "{uri}");
        }
        let (_, body) = req(app.clone(), "GET", "/api/tracks?genre=DeepHouse", None).await;
        assert_eq!(ids_of(&body), vec![3]);

        // 値に空白を含めると全タグ必須。
        {
            let db = crate::db::Database::open(dir.path()).unwrap();
            db.conn
                .execute(
                    "UPDATE tracks SET genre = 'House Techno' WHERE track_id = 4",
                    [],
                )
                .unwrap();
        }
        let (_, body) = req(
            app.clone(),
            "GET",
            "/api/tracks?genre=House&sort=trackNumber",
            None,
        )
        .await;
        let mut ids = ids_of(&body);
        ids.sort();
        assert_eq!(ids, vec![1, 4]);
        let (_, body) = req(app.clone(), "GET", "/api/tracks?genre=Techno%20House", None).await;
        assert_eq!(ids_of(&body), vec![4]);

        // q / ほかの構造化フィルタ / offset・limit との組み合わせ。
        let (_, body) = req(
            app.clone(),
            "GET",
            "/api/tracks?genre=House&q=Sunrise",
            None,
        )
        .await;
        assert_eq!(ids_of(&body), vec![1]);
        let (_, body) = req(
            app.clone(),
            "GET",
            "/api/tracks?genre=House&ratingMin=60",
            None,
        )
        .await;
        assert_eq!(ids_of(&body), vec![1]);
        let (_, all) = req(app.clone(), "GET", "/api/tracks?genre=House", None).await;
        let (_, page) = req(
            app.clone(),
            "GET",
            "/api/tracks?genre=House&offset=1&limit=1",
            None,
        )
        .await;
        assert_eq!(ids_of(&page), ids_of(&all)[1..2].to_vec());

        // タグを含まない値は絞り込まない (全曲)。
        let (_, everything) = req(app.clone(), "GET", "/api/tracks", None).await;
        let (_, blank) = req(app.clone(), "GET", "/api/tracks?genre=", None).await;
        assert_eq!(ids_of(&blank), ids_of(&everything));

        // 空の genre= は「指定なし」なので、q だけのときの 1000 件上限も外さない。
        {
            let db = crate::db::Database::open(dir.path()).unwrap();
            let tx = db.conn.unchecked_transaction().unwrap();
            for i in 0..1100 {
                tx.execute(
                    "INSERT INTO tracks (track_id, name, file_exists) VALUES (?1, ?2, 1)",
                    rusqlite::params![10_000 + i, format!("Bulk {i}")],
                )
                .unwrap();
            }
            tx.commit().unwrap();
        }
        let (_, capped) = req(app.clone(), "GET", "/api/tracks?q=Bulk", None).await;
        assert_eq!(capped.as_array().unwrap().len(), 1000);
        for uri in [
            "/api/tracks?q=Bulk&genre=",
            "/api/tracks?q=Bulk&genre=%20%20",
        ] {
            let (_, body) = req(app.clone(), "GET", uri, None).await;
            assert_eq!(body.as_array().unwrap().len(), 1000, "{uri}");
        }
    }

    // ===== 追加: album 部分一致フィルタ =====
    #[tokio::test]
    async fn case_tracks_album_filter() {
        let (_dir, app) = setup();
        // album に "Da" を含むのは "Dawn" (track 1) と "Day" (track 3)。大小無視。
        let (status, body) = req(app, "GET", "/api/tracks?album=da", None).await;
        assert_eq!(status, StatusCode::OK);
        let arr = body.as_array().unwrap();
        let ids: Vec<i64> = arr.iter().map(|t| t["trackId"].as_i64().unwrap()).collect();
        assert_eq!(ids.len(), 2);
        assert!(ids.contains(&1) && ids.contains(&3));
    }

    // ===== ケース 6: year 範囲 =====
    #[tokio::test]
    async fn case06_tracks_year_range() {
        let (_dir, app) = setup();
        let (status, body) = req(app, "GET", "/api/tracks?yearFrom=2018&yearTo=2020", None).await;
        assert_eq!(status, StatusCode::OK);
        let arr = body.as_array().unwrap();
        // 2018,2019,2020 の 3 件 (track 1,2,3)。
        let ids: Vec<i64> = arr.iter().map(|t| t["trackId"].as_i64().unwrap()).collect();
        assert_eq!(ids.len(), 3);
        assert!(ids.contains(&1) && ids.contains(&2) && ids.contains(&3));
    }

    // ===== ケース 7: 単体取得 + 404 =====
    #[tokio::test]
    async fn case07_get_track_and_404() {
        let (_dir, app) = setup();

        let (status, body) = req(app.clone(), "GET", "/api/tracks/2", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["trackId"], 2);
        assert_eq!(body["name"], "Midnight");

        let (status, body) = req(app, "GET", "/api/tracks/9999", None).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(body["error"], "track not found");
    }

    // ===== ケース 8: by-ids =====
    #[tokio::test]
    async fn case08_tracks_by_ids() {
        let (_dir, app) = setup();
        let (status, body) = req(
            app,
            "POST",
            "/api/tracks/by-ids",
            Some(json!({ "trackIds": [3, 1] })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let arr = body.as_array().unwrap();
        // 入力順を保つ: 3 が先、1 が後。存在しない ID はスキップ。
        assert_eq!(arr.len(), 2);
        assert_eq!(arr[0]["trackId"], 3);
        assert_eq!(arr[1]["trackId"], 1);
    }

    // ===== federation: persistent ID で Track をまとめて解決 =====
    #[tokio::test]
    async fn case_tracks_lookup_omits_missing_persistent_ids() {
        let (_dir, app) = setup();
        let (status, body) = req(
            app,
            "POST",
            "/api/tracks/lookup",
            Some(json!({
                "persistentIds": [
                    "0000000000000003",
                    "FFFFFFFFFFFFFFFF",
                    "0000000000000001"
                ]
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let tracks = body.as_array().unwrap();
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[0]["persistentId"], "0000000000000003");
        assert_eq!(tracks[1]["persistentId"], "0000000000000001");
    }

    // ===== ケース 9: analysis (未解析なら null) =====
    #[tokio::test]
    async fn case09_track_analysis_null_path() {
        let (_dir, app) = setup();

        // track 3 は未解析 → null (200)。
        let (status, body) = req(app.clone(), "GET", "/api/tracks/3/analysis", None).await;
        assert_eq!(status, StatusCode::OK);
        assert!(body.is_null());

        // track 1 は解析済み → オブジェクト。
        let (status, body) = req(app, "GET", "/api/tracks/1/analysis", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["trackId"], 1);
        assert_eq!(body["bpm"], 128.0);
        assert_eq!(body["keyCamelot"], "8A");
    }

    /// keyCamelot / keyName は、手動の上書き > ファイルのキー > 解析値 の順で最初にあるキー。
    /// 同期用の lookup は解析値のまま返す。
    #[tokio::test]
    async fn case09_track_analysis_returns_the_effective_key() {
        let (dir, app) = setup();
        for (column, value, name) in [
            ("key_camelot_file", "5A", "C minor"),
            ("key_camelot_user", "2A", "D# minor"),
        ] {
            crate::db::Database::open(dir.path())
                .unwrap()
                .conn
                .execute(
                    &format!("UPDATE tracks SET {column} = ?1 WHERE track_id = 1"),
                    [value],
                )
                .unwrap();
            let (_, body) = req(app.clone(), "GET", "/api/tracks/1/analysis", None).await;
            assert_eq!(body["keyCamelot"], value);
            assert_eq!(body["keyName"], name);
            let ids = json!({ "persistentIds": ["0000000000000001"] });
            let (_, body) = req(app.clone(), "POST", "/api/analysis/lookup", Some(ids)).await;
            assert_eq!(body[0]["keyCamelot"], "8A");
        }
    }

    // ===== federation: analysis lookup の peaks 選択 =====
    #[tokio::test]
    async fn case_analysis_lookup_respects_include_peaks() {
        let (_dir, app) = setup();
        let request_ids = json!({
            "persistentIds": ["0000000000000002", "FFFFFFFFFFFFFFFF"]
        });
        let (status, without_peaks) = req(
            app.clone(),
            "POST",
            "/api/analysis/lookup",
            Some(request_ids.clone()),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let analyses = without_peaks.as_array().unwrap();
        assert_eq!(analyses.len(), 1);
        assert_eq!(analyses[0]["persistentId"], "0000000000000002");
        assert!(analyses[0].get("peaks").is_none());

        let (status, with_peaks) = req(
            app,
            "POST",
            "/api/analysis/lookup",
            Some(json!({
                "persistentIds": ["0000000000000002"],
                "includePeaks": true
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(with_peaks[0]["peaks"], json!([0.25, 0.75]));
    }

    // ===== 追加: similar (解析済みの有意味なケース) =====
    #[tokio::test]
    async fn case09b_similar_returns_ranked_hits() {
        let (_dir, app) = setup();

        // track 1 (vector [0,0]) に最も近いのは track 2 (vector [0.1,0])。
        let (status, body) = req(app.clone(), "GET", "/api/tracks/1/similar", None).await;
        assert_eq!(status, StatusCode::OK);
        let arr = body.as_array().unwrap();
        assert_eq!(arr.len(), 1);
        assert_eq!(arr[0]["track"]["trackId"], 2);
        assert!(arr[0]["distance"].as_f64().unwrap() > 0.0);

        // 未解析曲 (track 3) は空配列。
        let (status, body) = req(app, "GET", "/api/tracks/3/similar", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body.as_array().unwrap().len(), 0);
    }

    // ===== 追加: similar の結果が導入前の手順・Tauri 側 (similar_hits) と一致する (#213) =====
    #[tokio::test]
    async fn case09c_similar_matches_reference_and_tauri() {
        use crate::analyzer::similarity::{rank_similar, SimilarOpts};
        let (dir, app) = setup();
        {
            let db = crate::db::Database::open(dir.path()).unwrap();
            // 未解析だった 3〜5 も解析 (同距離のタイ・BPM / energy / Key の違い・Key 上書きを含む)。
            insert_analysis(&db, 3, 130.0, "9A", 0.2, "[0.1, 0.0]");
            insert_analysis(&db, 4, 90.0, "3B", 0.9, "[0.05, 0.05]");
            insert_analysis(&db, 5, 127.0, "8B", 0.65, "[0.3, 0.1]");
            db.conn
                .execute_batch(
                    "UPDATE tracks SET key_camelot_user = '2A' WHERE track_id = 5;
                     UPDATE tracks SET bpm = 125 WHERE track_id = 3;
                     INSERT INTO track_analysis (persistent_id, track_id, version, analyzed_at,
                        bpm, key_camelot, energy, vector)
                     VALUES ('ORPHAN', NULL, 2, 't', 128, '8A', 0.7, '[0.0, 0.01]'),
                            ('GONE', 77, 2, 't', 128, '8A', 0.7, '[0.0, 0.02]');",
                )
                .unwrap();
        }
        let reference = |db: &crate::db::Database, tid: i64, opts: &SimilarOpts, limit: usize| {
            let base = match db.get_analysis(tid).unwrap() {
                Some(b) if !b.vector.is_empty() => b,
                _ => return Vec::new(),
            };
            let all = db.get_all_analysis().unwrap();
            let mut out = Vec::new();
            for (t, d) in rank_similar(&base, &all, opts, limit) {
                if let Ok(Some(track)) = db.get_track_by_track_id(t) {
                    out.push((track.track_id, d));
                }
            }
            out
        };
        let queries: [(&str, SimilarOpts, usize); 6] = [
            ("", SimilarOpts::default(), 25),
            ("?limit=2", SimilarOpts::default(), 2),
            (
                "?keyCompatible=true",
                SimilarOpts {
                    key_compatible: true,
                    ..Default::default()
                },
                25,
            ),
            (
                "?bpmTol=0.05&limit=10",
                SimilarOpts {
                    bpm_tol: Some(0.05),
                    ..Default::default()
                },
                10,
            ),
            (
                "?energyTol=0.1",
                SimilarOpts {
                    energy_tol: Some(0.1),
                    ..Default::default()
                },
                25,
            ),
            (
                "?keyCompatible=1&bpmTol=0.1&energyTol=0.3&limit=3",
                SimilarOpts {
                    bpm_tol: Some(0.1),
                    key_compatible: true,
                    energy_tol: Some(0.3),
                },
                3,
            ),
        ];
        for tid in [1, 2, 3, 4, 5, 77, 999] {
            for (q, opts, limit) in &queries {
                let db = crate::db::Database::open(dir.path()).unwrap();
                let want = reference(&db, tid, opts, *limit);
                // HTTP の JSON を経由した距離と比べるので、参照側も同じ直列化 → 解析を通す
                // (serde_json の f64 の読み込みは最下位桁がずれうる)。
                let via_json = |v: &[(i64, f64)]| -> Vec<(i64, f64)> {
                    v.iter()
                        .map(|(t, d)| {
                            (
                                *t,
                                serde_json::from_str(&serde_json::to_string(d).unwrap()).unwrap(),
                            )
                        })
                        .collect()
                };
                let tauri: Vec<(i64, f64)> =
                    crate::library::similar::similar_hits(&db, tid, opts, *limit)
                        .unwrap()
                        .iter()
                        .map(|h| (h.track.track_id, h.distance))
                        .collect();
                assert_eq!(tauri, want, "tauri tid={tid} q={q}");
                // API 経由で 2 回 (2 回目はキャッシュから) 呼んでも同じ。
                for round in 0..2 {
                    let (status, body) = req(
                        app.clone(),
                        "GET",
                        &format!("/api/tracks/{tid}/similar{q}"),
                        None,
                    )
                    .await;
                    assert_eq!(status, StatusCode::OK);
                    let got: Vec<(i64, f64)> = body
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|h| {
                            (
                                h["track"]["trackId"].as_i64().unwrap(),
                                h["distance"].as_f64().unwrap(),
                            )
                        })
                        .collect();
                    assert_eq!(got, via_json(&want), "api tid={tid} q={q} round={round}");
                }
            }
        }
        // 解析を更新すると API の結果も変わる (キャッシュが古いまま残らない)。
        {
            let db = crate::db::Database::open(dir.path()).unwrap();
            db.conn
                .execute(
                    "UPDATE track_analysis SET vector = '[0.0, 0.0]' WHERE track_id = 5",
                    [],
                )
                .unwrap();
        }
        let (_, body) = req(app, "GET", "/api/tracks/1/similar?limit=1", None).await;
        assert_eq!(body[0]["track"]["trackId"], 5);
        assert_eq!(body[0]["distance"].as_f64().unwrap(), 0.0);
    }

    // ===== D3: プレイリスト曲 / similar も実効 BPM。ただし同期の取り寄せにはタグ値のまま =====
    #[tokio::test]
    async fn case_playlist_tracks_effective_bpm_is_sync_safe() {
        use axum::extract::ConnectInfo;

        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::Database::open(dir.path()).unwrap();
        seed(&db);
        // track 1 (プレイリスト 100 所属) はタグ BPM 無し・解析 BPM 128。
        let tokens = crate::devices::ValidTokens::default();
        tokens.insert("remote-token".into());
        tokens.insert_with_role("sync-token".into(), crate::devices::DeviceRole::Sync);
        let app = router(ApiState {
            ctx: crate::app_ctx::AppCtx::for_test(dir.path()),
            library_coalescer: Default::default(),
            analyzer: None,
            now_playing: None,
            desktop: None,
            tokens,
            pairings: crate::pairing::PairingRegistry::default(),
            cast_tickets: Default::default(),
            held_changes: Default::default(),
            shutdown: Default::default(),
        });

        // (uri, user-agent, LAN トークン) → 1 曲目の bpm
        async fn first_bpm(
            app: &Router,
            uri: &str,
            ua: Option<&str>,
            lan_token: Option<&str>,
        ) -> Value {
            let mut b = Request::builder().method("GET").uri(uri);
            if let Some(ua) = ua {
                b = b.header("user-agent", ua);
            }
            if let Some(t) = lan_token {
                b = b.header("X-API-Token", t);
            }
            let mut request = b.body(Body::empty()).unwrap();
            if lan_token.is_some() {
                request
                    .extensions_mut()
                    .insert(ConnectInfo(SocketAddr::from(([192, 168, 1, 50], 54321))));
            }
            let resp = app.clone().oneshot(request).await.unwrap();
            assert_eq!(resp.status(), StatusCode::OK);
            let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
                .await
                .unwrap();
            let v: Value = serde_json::from_slice(&bytes).unwrap();
            v[0]["bpm"].clone()
        }
        let uri = "/api/playlists/100/tracks";
        let ua = Some("Crateforge-Mobile okhttp/4.12");

        // 表示クライアント (UA あり) は実効 BPM。
        assert_eq!(first_bpm(&app, uri, ua, None).await, json!(128));
        assert_eq!(
            first_bpm(&app, uri, ua, Some("remote-token")).await,
            json!(128)
        );
        // 現行の同期クライアントは effectiveBpm=false を付ける → タグ値 (null)。
        assert_eq!(
            first_bpm(
                &app,
                &format!("{uri}?limit=500&offset=0&effectiveBpm=false"),
                ua,
                None
            )
            .await,
            Value::Null
        );
        // sync ロールのトークン → タグ値。
        assert_eq!(
            first_bpm(&app, uri, ua, Some("sync-token")).await,
            Value::Null
        );
        // User-Agent の有無では判定しない (UA 無しでも明示しなければ実効 BPM)。
        assert_eq!(
            first_bpm(&app, uri, None, Some("remote-token")).await,
            json!(128)
        );
        assert_eq!(first_bpm(&app, uri, None, None).await, json!(128));
        assert_eq!(
            first_bpm(&app, &format!("{uri}?effectiveBpm=false"), None, None).await,
            Value::Null
        );

        // DB のタグ値は変わらない。
        let db = crate::db::Database::open(dir.path()).unwrap();
        assert_eq!(db.get_track_by_track_id(1).unwrap().unwrap().bpm, None);

        // similar の曲も実効 BPM (track 2 もタグ無し・解析 128)。
        let (status, body) = req(app.clone(), "GET", "/api/tracks/1/similar", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body[0]["track"]["trackId"], 2);
        assert_eq!(body[0]["track"]["bpm"], 128);
    }

    // ===== 実効 BPM: 曲を返す全 API が同じ規則 (既定は実効、effectiveBpm=false でタグ値) =====
    #[tokio::test]
    async fn case_all_track_endpoints_share_effective_bpm_rule() {
        use axum::extract::ConnectInfo;

        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::Database::open(dir.path()).unwrap();
        seed(&db);
        // track 1 / 2: タグ BPM 無し・解析 BPM 128。
        let tokens = crate::devices::ValidTokens::default();
        tokens.insert_with_role("sync-token".into(), crate::devices::DeviceRole::Sync);
        let app = router(ApiState {
            ctx: crate::app_ctx::AppCtx::for_test(dir.path()),
            library_coalescer: Default::default(),
            analyzer: None,
            now_playing: None,
            desktop: None,
            tokens,
            pairings: crate::pairing::PairingRegistry::default(),
            cast_tickets: Default::default(),
            held_changes: Default::default(),
            shutdown: Default::default(),
        });

        // UA も付けない素の要求 (User-Agent では判定しないことの確認を兼ねる)。
        async fn call(
            app: &Router,
            method: &str,
            uri: &str,
            body: Option<Value>,
            lan_token: Option<&str>,
        ) -> Value {
            let mut b = Request::builder().method(method).uri(uri);
            if let Some(t) = lan_token {
                b = b.header("X-API-Token", t);
            }
            let mut request = match body {
                Some(v) => b
                    .header("content-type", "application/json")
                    .body(Body::from(v.to_string()))
                    .unwrap(),
                None => b.body(Body::empty()).unwrap(),
            };
            if lan_token.is_some() {
                request
                    .extensions_mut()
                    .insert(ConnectInfo(SocketAddr::from(([192, 168, 1, 50], 54321))));
            }
            let resp = app.clone().oneshot(request).await.unwrap();
            assert_eq!(resp.status(), StatusCode::OK, "{method} {uri}");
            let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
                .await
                .unwrap();
            serde_json::from_slice(&bytes).unwrap()
        }
        fn bpm_of(v: &Value, track_id: i64) -> Value {
            let arr = v.as_array().expect("array");
            arr.iter()
                .find(|t| t["trackId"] == track_id)
                .map(|t| t["bpm"].clone())
                .expect("track present")
        }

        for (suffix, want) in [("", json!(128)), ("effectiveBpm=false", Value::Null)] {
            let q = |path: &str| {
                if suffix.is_empty() {
                    path.to_string()
                } else if path.contains('?') {
                    format!("{path}&{suffix}")
                } else {
                    format!("{path}?{suffix}")
                }
            };
            // 一覧 (全件経路 / q 指定で DB に委譲する経路)。
            let v = call(&app, "GET", &q("/api/tracks"), None, None).await;
            assert_eq!(bpm_of(&v, 1), want, "list");
            let v = call(&app, "GET", &q("/api/tracks?q=Sunrise"), None, None).await;
            assert_eq!(bpm_of(&v, 1), want, "search");
            // アルバム詳細 (albumExact) も一覧と同じ経路。
            let v = call(
                &app,
                "GET",
                &q("/api/tracks?album=Dawn&albumExact=true"),
                None,
                None,
            )
            .await;
            assert_eq!(bpm_of(&v, 1), want, "album detail");
            // 1 曲。
            let v = call(&app, "GET", &q("/api/tracks/1"), None, None).await;
            assert_eq!(v["bpm"], want, "get");
            // by-ids / lookup (POST)。
            let v = call(
                &app,
                "POST",
                &q("/api/tracks/by-ids"),
                Some(json!({"trackIds": [1]})),
                None,
            )
            .await;
            assert_eq!(bpm_of(&v, 1), want, "by-ids");
            let v = call(
                &app,
                "POST",
                &q("/api/tracks/lookup"),
                Some(json!({"persistentIds": ["0000000000000001"]})),
                None,
            )
            .await;
            assert_eq!(bpm_of(&v, 1), want, "lookup");
            // プレイリスト曲。
            let v = call(&app, "GET", &q("/api/playlists/100/tracks"), None, None).await;
            assert_eq!(bpm_of(&v, 1), want, "playlist tracks");
            // similar (基準 2 → 1 がヒット)。
            let v = call(&app, "GET", &q("/api/tracks/2/similar"), None, None).await;
            assert_eq!(v[0]["track"]["trackId"], 1);
            assert_eq!(v[0]["track"]["bpm"], want, "similar");
            // PATCH の応答。
            let v = call(
                &app,
                "PATCH",
                &q("/api/tracks/1"),
                Some(json!({"comments": "x"})),
                None,
            )
            .await;
            assert_eq!(v["track"]["bpm"], want, "patch response");
        }

        // sync ロールのトークンは明示しなくてもタグ値。
        let v = call(&app, "GET", "/api/tracks/1", None, Some("sync-token")).await;
        assert_eq!(v["bpm"], Value::Null);
        let v = call(
            &app,
            "POST",
            "/api/tracks/lookup",
            Some(json!({"persistentIds": ["0000000000000001"]})),
            Some("sync-token"),
        )
        .await;
        assert_eq!(bpm_of(&v, 1), Value::Null);

        // DB のタグ値は変わらない。
        let db = crate::db::Database::open(dir.path()).unwrap();
        assert_eq!(db.get_track_by_track_id(1).unwrap().unwrap().bpm, None);
    }

    // ===== 不明なアーティスト / アルバム: 空文字で返し、空の値で詳細を引ける =====
    #[tokio::test]
    async fn case_unknown_artist_and_album_are_empty_strings() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::Database::open(dir.path()).unwrap();
        seed(&db);
        // タグの無い曲 (artist / album_artist / album が NULL・空)。
        db.conn
            .execute_batch(
                "INSERT INTO tracks (track_id, persistent_id, name, artist, album_artist, album, file_exists)
                 VALUES (90, '000000000000005A', 'Untagged 1', NULL, NULL, NULL, 1),
                        (91, '000000000000005B', 'Untagged 2', '', '', '  ', 1);",
            )
            .unwrap();
        let app = router(ApiState {
            ctx: crate::app_ctx::AppCtx::for_test(dir.path()),
            library_coalescer: Default::default(),
            analyzer: None,
            now_playing: None,
            desktop: None,
            tokens: crate::devices::ValidTokens::default(),
            pairings: crate::pairing::PairingRegistry::default(),
            cast_tickets: Default::default(),
            held_changes: Default::default(),
            shutdown: Default::default(),
        });

        // /api/artists: 不明は artist: "" の 1 件で末尾 ("Unknown Artist" などの文字列は埋めない)。
        let (status, body) = req(app.clone(), "GET", "/api/artists", None).await;
        assert_eq!(status, StatusCode::OK);
        let arr = body.as_array().unwrap();
        let last = arr.last().unwrap();
        assert_eq!(last["artist"], "");
        assert_eq!(last["trackCount"], 2);
        assert!(!arr.iter().any(|a| a["artist"] == "Unknown Artist"));
        // ?artist= (空) で同じ曲が引ける。
        let (_, body) = req(app.clone(), "GET", "/api/tracks?artist=", None).await;
        let mut ids: Vec<i64> = body
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["trackId"].as_i64().unwrap())
            .collect();
        ids.sort();
        assert_eq!(ids, vec![90, 91]);

        // /api/albums: 不明は album: "" の 1 件で末尾。
        let (status, body) = req(app.clone(), "GET", "/api/albums", None).await;
        assert_eq!(status, StatusCode::OK);
        let arr = body.as_array().unwrap();
        let last = arr.last().unwrap();
        assert_eq!(last["album"], "");
        assert_eq!(last["trackCount"], 2);
        // ?album=&albumExact=true (空) で album が NULL / 空白のみの曲が引ける。
        let (_, body) = req(
            app.clone(),
            "GET",
            "/api/tracks?album=&albumExact=true",
            None,
        )
        .await;
        let mut ids: Vec<i64> = body
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["trackId"].as_i64().unwrap())
            .collect();
        ids.sort();
        assert_eq!(ids, vec![90, 91]);
        // 応答の曲は artist / album を空のまま返す (フォルダ名などで埋めない)。
        let (_, t) = req(app, "GET", "/api/tracks/90", None).await;
        assert_eq!(t["artist"], Value::Null);
        assert_eq!(t["album"], Value::Null);
    }

    // ===== 不明なアルバム (#281): アーティストごと / フォルダごとに分け、albumKey で引ける =====
    #[tokio::test]
    async fn case_unknown_album_split_by_artist_and_folder() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::Database::open(dir.path()).unwrap();
        seed(&db);
        db.conn
            .execute_batch(
                r"INSERT INTO tracks (track_id, persistent_id, name, artist, album_artist, album, location_path, file_exists)
                 VALUES (90, '000000000000005A', 'A1', 'Aoi', NULL, NULL, '/m/aoi/1.mp3', 1),
                        (91, '000000000000005B', 'A2', 'aoi', '', '  ', '/m/aoi/2.mp3', 1),
                        (92, '000000000000005C', 'K1', 'Kumo', NULL, '', '/m/kumo/1.mp3', 1),
                        (93, '000000000000005D', 'F1', NULL, NULL, NULL, 'C:\Rips\Disc\1.mp3', 1),
                        (94, '000000000000005E', 'F2', '', NULL, '', 'c:/rips/DISC/2.mp3', 1),
                        (95, '000000000000005F', 'F3', NULL, NULL, NULL, 'C:\Rips\Other\1.mp3', 1);",
            )
            .unwrap();
        let app = router(ApiState {
            ctx: crate::app_ctx::AppCtx::for_test(dir.path()),
            library_coalescer: Default::default(),
            analyzer: None,
            now_playing: None,
            desktop: None,
            tokens: crate::devices::ValidTokens::default(),
            pairings: crate::pairing::PairingRegistry::default(),
            cast_tickets: Default::default(),
            held_changes: Default::default(),
            shutdown: Default::default(),
        });
        let ids = |body: &Value| -> Vec<i64> {
            let mut ids: Vec<i64> = body
                .as_array()
                .unwrap()
                .iter()
                .map(|t| t["trackId"].as_i64().unwrap())
                .collect();
            ids.sort();
            ids
        };

        let (status, body) = req(app.clone(), "GET", "/api/albums", None).await;
        assert_eq!(status, StatusCode::OK);
        let unknown: Vec<&Value> = body
            .as_array()
            .unwrap()
            .iter()
            .filter(|a| a["album"] == "")
            .collect();
        let keys: Vec<&str> = unknown
            .iter()
            .map(|a| a["albumKey"].as_str().unwrap())
            .collect();
        assert_eq!(
            keys,
            vec![
                "unka:aoi",
                "unka:kumo",
                "unkd:c:/rips/disc",
                "unkd:c:/rips/other"
            ]
        );
        assert_eq!(unknown[0]["trackCount"], 2);
        assert_eq!(unknown[1]["albumArtist"], "Kumo");
        assert_eq!(unknown[2]["albumArtist"], Value::Null);
        assert_eq!(unknown[2]["folderPath"], r"C:\Rips\Disc");
        assert_eq!(unknown[2]["trackCount"], 2);
        // 名前のあるアルバムには albumKey は付かない (album 名で引く従来の契約のまま)。
        let named = body
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["album"] != "")
            .unwrap();
        assert!(named.get("albumKey").is_none());
        // 不明なアルバムは末尾にまとまる。
        assert!(body
            .as_array()
            .unwrap()
            .iter()
            .rev()
            .take(4)
            .all(|a| a["album"] == ""));

        // albumKey でその行の曲だけ (album / albumExact は見ない)。
        let (status, body) = req(app.clone(), "GET", "/api/tracks?albumKey=unka%3Aaoi", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(ids(&body), vec![90, 91]);
        let (_, body) = req(
            app.clone(),
            "GET",
            "/api/tracks?album=&albumExact=true&albumKey=unkd%3Ac%3A%2Frips%2Fdisc",
            None,
        )
        .await;
        assert_eq!(ids(&body), vec![93, 94]);
        // キーの大文字小文字は問わない。q と併用するとその中で検索する。
        let (_, body) = req(
            app.clone(),
            "GET",
            "/api/tracks?albumKey=unka%3AAoi&q=A2",
            None,
        )
        .await;
        assert_eq!(ids(&body), vec![91]);

        // 古いクライアント: album=&albumExact=true は従来どおり不明なアルバムの曲を全部返す。
        let (_, body) = req(app, "GET", "/api/tracks?album=&albumExact=true", None).await;
        assert_eq!(ids(&body), vec![90, 91, 92, 93, 94, 95]);
    }

    // ===== 追加: analyzed フィルタ =====
    #[tokio::test]
    async fn case_tracks_analyzed_filter() {
        let (_dir, app) = setup();

        let (_, analyzed) = req(app.clone(), "GET", "/api/tracks?analyzed=true", None).await;
        let ids: Vec<i64> = analyzed
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["trackId"].as_i64().unwrap())
            .collect();
        assert_eq!(ids.len(), 2);
        assert!(ids.contains(&1) && ids.contains(&2));

        let (_, unanalyzed) = req(app, "GET", "/api/tracks?analyzed=false", None).await;
        assert_eq!(unanalyzed.as_array().unwrap().len(), 3);
    }

    /// `?analyzed=` の判定は「track_id の付いた解析行があるか」のまま (version・ベクトルの空は見ない)。
    /// 解析キャッシュ経由になっても、解析の追加・削除がすぐ反映される (#296)。
    #[tokio::test]
    async fn case_tracks_analyzed_filter_edge_cases_and_updates() {
        let (dir, app) = setup();
        {
            let db = crate::db::Database::open(dir.path()).unwrap();
            db.conn
                .execute_batch(
                    // 3: ベクトル空・旧バージョンでも解析済み扱い。孤児 (track_id NULL) は数えない。
                    "INSERT INTO track_analysis (persistent_id, track_id, version, analyzed_at, vector)
                     SELECT persistent_id, 3, 1, 't', '[]' FROM tracks WHERE track_id = 3;
                     INSERT INTO track_analysis (persistent_id, track_id, version, analyzed_at, vector)
                     VALUES ('ORPHAN', NULL, 2, 't', '[0.1]');",
                )
                .unwrap();
        }
        let ids = |v: &Value| {
            let mut ids: Vec<i64> = v
                .as_array()
                .unwrap()
                .iter()
                .map(|t| t["trackId"].as_i64().unwrap())
                .collect();
            ids.sort_unstable();
            ids
        };
        // 参照: 以前と同じ定義を SQL で直接。
        let reference = |analyzed: bool| {
            let db = crate::db::Database::open(dir.path()).unwrap();
            let mut stmt = db
                .conn
                .prepare(
                    "SELECT track_id FROM tracks WHERE (track_id IN
                       (SELECT track_id FROM track_analysis WHERE track_id IS NOT NULL)) = ?1
                     ORDER BY track_id",
                )
                .unwrap();
            stmt.query_map([analyzed], |r| r.get::<_, i64>(0))
                .unwrap()
                .collect::<Result<Vec<i64>, _>>()
                .unwrap()
        };
        for round in 0..2 {
            let (_, t) = req(app.clone(), "GET", "/api/tracks?analyzed=true", None).await;
            assert_eq!(ids(&t), vec![1, 2, 3], "round={round}");
            assert_eq!(ids(&t), reference(true));
            let (_, f) = req(app.clone(), "GET", "/api/tracks?analyzed=false", None).await;
            assert_eq!(ids(&f), vec![4, 5], "round={round}");
            assert_eq!(ids(&f), reference(false));
        }
        // 他の絞り込みとの組み合わせ。
        let (_, t) = req(
            app.clone(),
            "GET",
            "/api/tracks?analyzed=true&ratingMin=80",
            None,
        )
        .await;
        assert_eq!(ids(&t), vec![1, 2]);
        // 解析の追加 / 削除がすぐ反映される。
        {
            let db = crate::db::Database::open(dir.path()).unwrap();
            insert_analysis(&db, 4, 120.0, "8A", 0.5, "[0.3, 0.3]");
            db.conn
                .execute("DELETE FROM track_analysis WHERE track_id = 1", [])
                .unwrap();
        }
        let (_, t) = req(app.clone(), "GET", "/api/tracks?analyzed=true", None).await;
        assert_eq!(ids(&t), vec![2, 3, 4]);
        assert_eq!(ids(&t), reference(true));
        let (_, f) = req(app, "GET", "/api/tracks?analyzed=false", None).await;
        assert_eq!(ids(&f), vec![1, 5]);
    }

    // ===== ケース 10: stats =====
    #[tokio::test]
    async fn case10_stats() {
        let (_dir, app) = setup();
        let (status, body) = req(app, "GET", "/api/stats", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["trackCount"], 5);
        // is_folder=0 のプレイリストが 1 件。
        assert_eq!(body["playlistCount"], 1);
        assert_eq!(body["totalTimeMs"], 5 * 200000);
    }

    // ===== ケース 11: genres =====
    #[tokio::test]
    async fn case11_genres() {
        let (_dir, app) = setup();
        let (status, body) = req(app, "GET", "/api/genres", None).await;
        assert_eq!(status, StatusCode::OK);
        // genre は空白区切りタグ集合としてバラされる (複数語は "DeepHouse" のように 1 タグで書く規約)。
        let arr = body.as_array().unwrap();
        assert!(!arr.is_empty());
        let tags: Vec<&str> = arr.iter().map(|g| g["tag"].as_str().unwrap()).collect();
        assert!(tags.contains(&"House"));
    }

    // ===== ケース: albums (distinct アルバム一覧) =====
    #[tokio::test]
    async fn case_albums() {
        let (_dir, app) = setup();
        let (status, body) = req(app, "GET", "/api/albums", None).await;
        assert_eq!(status, StatusCode::OK);
        let arr = body.as_array().unwrap();
        // seed の 5 曲はすべて別 album → distinct 5 件。
        assert_eq!(arr.len(), 5);
        // album 名 (NOCASE) 昇順: Bright, Dawn, Day, Dusk, Night。
        let albums: Vec<&str> = arr.iter().map(|a| a["album"].as_str().unwrap()).collect();
        assert_eq!(albums, vec!["Bright", "Dawn", "Day", "Dusk", "Night"]);
        // 各アルバム 1 曲。sampleTrackId / trackCount のキー (camelCase) が出ること。
        let dawn = arr.iter().find(|a| a["album"] == "Dawn").unwrap();
        assert_eq!(dawn["trackCount"], 1);
        assert_eq!(dawn["sampleTrackId"], 1);
    }

    // ===== ケース: artists (grouping=artist 既定) =====
    #[tokio::test]
    async fn case_artists_default_grouping() {
        let (_dir, app) = setup();
        let (status, body) = req(app, "GET", "/api/artists", None).await;
        assert_eq!(status, StatusCode::OK);
        let arr = body.as_array().unwrap();
        // seed の 5 曲は別アーティスト (Alpha..Epsilon) → distinct 5 件。
        assert_eq!(arr.len(), 5);
        // 表示名 (NOCASE) 昇順。
        let names: Vec<&str> = arr.iter().map(|a| a["artist"].as_str().unwrap()).collect();
        assert_eq!(names, vec!["Alpha", "Beta", "Delta", "Epsilon", "Gamma"]);
        // 代表曲 / 件数 (camelCase キー) が出る。Alpha = track 1。
        let alpha = arr.iter().find(|a| a["artist"] == "Alpha").unwrap();
        assert_eq!(alpha["trackCount"], 1);
        assert_eq!(alpha["sampleTrackId"], 1);
    }

    // ===== ケース: artists (grouping=albumArtist) =====
    #[tokio::test]
    async fn case_artists_album_artist_grouping() {
        let (_dir, app) = setup();
        // seed は album_artist を持たないので、grouping=albumArtist では
        // album_artist(空) → artist にフォールバックし、結果は grouping=artist と同じ表示名集合になる。
        let (status, body) = req(app, "GET", "/api/artists?grouping=albumArtist", None).await;
        assert_eq!(status, StatusCode::OK);
        let names: Vec<String> = body
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a["artist"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(names, vec!["Alpha", "Beta", "Delta", "Epsilon", "Gamma"]);
    }

    // ===== ケース: tracks の artist フィルタ (表示名完全一致) =====
    #[tokio::test]
    async fn case_tracks_artist_filter() {
        let (_dir, app) = setup();
        let (status, body) = req(app.clone(), "GET", "/api/tracks?artist=Beta", None).await;
        assert_eq!(status, StatusCode::OK);
        let arr = body.as_array().unwrap();
        // artist=Beta は track 2 のみ。
        assert_eq!(arr.len(), 1);
        assert_eq!(arr[0]["trackId"], 2);

        // 部分一致ではなく完全一致なので "Bet" ではヒットしない。
        let (_, none) = req(app, "GET", "/api/tracks?artist=Bet", None).await;
        assert_eq!(none.as_array().unwrap().len(), 0);
    }

    // ===== ケース 12: playlists =====
    #[tokio::test]
    async fn case12_playlists() {
        let (_dir, app) = setup();
        let (status, body) = req(app, "GET", "/api/playlists", None).await;
        assert_eq!(status, StatusCode::OK);
        let arr = body.as_array().unwrap();
        assert_eq!(arr.len(), 1);
        assert_eq!(arr[0]["playlistId"], 100);
        assert_eq!(arr[0]["name"], "My List");
        assert_eq!(arr[0]["trackCount"], 1);
    }

    // ===== ケース 13: 書き込みフロー (作成 → 追加 → 反映 → 削除 → 反映) =====
    #[tokio::test]
    async fn case13_write_flow() {
        let (_dir, app) = setup();

        // 1. 作成 → 201 + Playlist。
        let (status, created) = req(
            app.clone(),
            "POST",
            "/api/playlists",
            Some(json!({ "name": "Set 1" })),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(created["name"], "Set 1");
        assert_eq!(created["isUserCreated"], true);
        let pid = created["playlistId"].as_i64().unwrap();

        // 2. 曲を追加 → { added: 2 }。
        let uri = format!("/api/playlists/{pid}/tracks");
        let (status, added) = req(
            app.clone(),
            "POST",
            &uri,
            Some(json!({ "trackIds": [2, 3] })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(added["added"], 2);

        // 3. GET で反映確認。
        let (status, tracks) = req(app.clone(), "GET", &uri, None).await;
        assert_eq!(status, StatusCode::OK);
        let ids: Vec<i64> = tracks
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["trackId"].as_i64().unwrap())
            .collect();
        assert_eq!(ids.len(), 2);
        assert!(ids.contains(&2) && ids.contains(&3));

        // 4. DELETE で 1 件外す → 204。
        let del_uri = format!("/api/playlists/{pid}/tracks/2");
        let (status, _) = req(app.clone(), "DELETE", &del_uri, None).await;
        assert_eq!(status, StatusCode::NO_CONTENT);

        // 5. 反映確認: track 3 のみ残る。
        let (status, tracks) = req(app, "GET", &uri, None).await;
        assert_eq!(status, StatusCode::OK);
        let arr = tracks.as_array().unwrap();
        assert_eq!(arr.len(), 1);
        assert_eq!(arr[0]["trackId"], 3);
    }

    #[tokio::test]
    async fn supplied_playlist_pid_is_idempotent_and_strictly_validated() {
        let (_dir, app) = setup();
        let body = json!({
            "name": "Federated List",
            "persistentId": "AAAABBBBCCCCDDDD"
        });

        let (status, first) = req(app.clone(), "POST", "/api/playlists", Some(body.clone())).await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(first["persistentId"], "AAAABBBBCCCCDDDD");

        let (status, second) = req(app.clone(), "POST", "/api/playlists", Some(body)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(second["playlistId"], first["playlistId"]);

        let (status, error) = req(
            app.clone(),
            "POST",
            "/api/playlists",
            Some(json!({ "name": "Bad", "persistentId": "aaaabbbbccccdddd" })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(error["error"].as_str().unwrap().contains("16桁"));

        let (_, playlists) = req(app, "GET", "/api/playlists", None).await;
        assert_eq!(
            playlists
                .as_array()
                .unwrap()
                .iter()
                .filter(|playlist| playlist["persistentId"] == "AAAABBBBCCCCDDDD")
                .count(),
            1
        );
    }

    // ===== プレイリスト全置換: 入力順・重複を保持し、不正 ID は全体をロールバック =====
    #[tokio::test]
    async fn case_replace_playlist_tracks_is_ordered_and_atomic() {
        let (_dir, app) = setup();

        let (status, _) = req(
            app.clone(),
            "PUT",
            "/api/playlists/100/tracks",
            Some(json!({ "trackIds": [3, 2, 3] })),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);

        let (_, tracks) = req(app.clone(), "GET", "/api/playlists/100/tracks", None).await;
        let ids: Vec<i64> = tracks
            .as_array()
            .unwrap()
            .iter()
            .map(|track| track["trackId"].as_i64().unwrap())
            .collect();
        assert_eq!(ids, vec![3, 2, 3]);

        // DELETE 後に 4 を挿入し、9999 で失敗する経路でもトランザクション全体が戻る。
        let (status, body) = req(
            app.clone(),
            "PUT",
            "/api/playlists/100/tracks",
            Some(json!({ "trackIds": [4, 9999] })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["error"], "track not found: 9999");

        let (_, tracks) = req(app, "GET", "/api/playlists/100/tracks", None).await;
        let ids: Vec<i64> = tracks
            .as_array()
            .unwrap()
            .iter()
            .map(|track| track["trackId"].as_i64().unwrap())
            .collect();
        assert_eq!(ids, vec![3, 2, 3], "失敗前の所属と順序を維持する");
    }

    // ===== 追加: 一時再生曲 (負の trackId) はプレイリストに入らない (GUI と同じ) =====
    #[tokio::test]
    async fn case_add_tracks_skips_transient_ids() {
        let (_dir, app) = setup();
        let uri = "/api/playlists/100/tracks";
        let (_, before) = req(app.clone(), "GET", "/api/playlists", None).await;
        let count = |v: &Value| {
            v.as_array()
                .unwrap()
                .iter()
                .find(|p| p["playlistId"] == 100)
                .unwrap()["trackCount"]
                .as_i64()
                .unwrap()
        };

        let (status, body) = req(
            app.clone(),
            "POST",
            uri,
            Some(json!({ "trackIds": [-1, 2, -3] })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["added"], 1, "負の ID は数えない");

        let (_, after) = req(app.clone(), "GET", "/api/playlists", None).await;
        assert_eq!(
            count(&after),
            count(&before) + 1,
            "見えない行が件数を増やさない"
        );

        // 負の ID だけなら何も足さない。
        let (status, body) = req(app, "POST", uri, Some(json!({ "trackIds": [-1] }))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["added"], 0);
    }

    // ===== ケース 14: 不正な JSON ボディ → 4xx =====
    #[tokio::test]
    async fn case14_invalid_json_body() {
        let (_dir, app) = setup();

        // 壊れた JSON を直接送る (req ヘルパは整形済みしか送れないので手で組む)。
        let request = Request::builder()
            .method("POST")
            .uri("/api/tracks/by-ids")
            .header("content-type", "application/json")
            .body(Body::from("{ this is not json "))
            .unwrap();
        let resp = app.clone().oneshot(request).await.unwrap();
        assert!(
            resp.status().is_client_error(),
            "broken json should be 4xx, got {}",
            resp.status()
        );

        // 型が合わない (trackIds が数値配列でない) → これも 4xx。
        let (status, _) = req(
            app,
            "POST",
            "/api/tracks/by-ids",
            Some(json!({ "trackIds": "nope" })),
        )
        .await;
        assert!(status.is_client_error());
    }

    // ===== 追加: playlist tracks のソート/limit がクエリで効く =====
    #[tokio::test]
    async fn case_playlist_tracks_query() {
        let (_dir, app) = setup();
        // seed のプレイリスト 100 には track 1 が入っている。
        let (status, body) = req(app, "GET", "/api/playlists/100/tracks?limit=10", None).await;
        assert_eq!(status, StatusCode::OK);
        let arr = body.as_array().unwrap();
        assert_eq!(arr.len(), 1);
        assert_eq!(arr[0]["trackId"], 1);
    }

    // ===== federation: playlist 実ファイル容量見積もり =====
    #[tokio::test]
    async fn case_playlist_size_estimate_counts_bytes_and_missing_files() {
        let (dir, app) = setup();
        let real_path = dir.path().join("present-track.bin");
        std::fs::write(&real_path, b"1234567").unwrap();
        let missing_path = dir.path().join("missing-track.bin");
        let real_path = real_path.to_string_lossy().into_owned();
        let missing_path = missing_path.to_string_lossy().into_owned();
        let db = crate::db::Database::open(dir.path()).unwrap();
        db.conn
            .execute(
                "UPDATE tracks SET location_path = ?1 WHERE track_id = 1",
                [&real_path],
            )
            .unwrap();
        db.conn
            .execute(
                "UPDATE tracks SET location_path = ?1 WHERE track_id = 2",
                [&missing_path],
            )
            .unwrap();
        db.conn
            .execute(
                "INSERT INTO playlist_tracks (playlist_id, track_id, sort_index)
                 VALUES (100, 2, 1)",
                [],
            )
            .unwrap();

        let (status, body) = req(app, "GET", "/api/playlists/100/size-estimate", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["trackCount"], 2);
        assert_eq!(body["totalBytes"], 7);
        assert_eq!(body["missingFiles"], 1);
    }

    // ===== メタデータ書き込み: ジャンルタグ追記 (#39-1) =====
    #[tokio::test]
    async fn case_genre_tag_add() {
        let (_dir, app) = setup();
        let (status, body) = req(
            app.clone(),
            "POST",
            "/api/tracks/genre-tags/add",
            Some(json!({ "trackIds": [1], "tag": "台語" })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["updated"], 1);

        // GET で genre に台語が追記されていること (元の House は残す)。
        let (status, track) = req(app, "GET", "/api/tracks/1", None).await;
        assert_eq!(status, StatusCode::OK);
        let genre = track["genre"].as_str().unwrap();
        assert!(genre.contains("台語"), "genre should contain 台語: {genre}");
        assert!(genre.contains("House"), "genre should keep House: {genre}");
    }

    // ===== メタデータ書き込み: 重複 add は 1 回のまま (#39-2) =====
    #[tokio::test]
    async fn case_genre_tag_add_dedup() {
        let (_dir, app) = setup();
        let add = |a: Router| async move {
            req(
                a,
                "POST",
                "/api/tracks/genre-tags/add",
                Some(json!({ "trackIds": [1], "tag": "台語" })),
            )
            .await
        };
        let (s1, _) = add(app.clone()).await;
        assert_eq!(s1, StatusCode::OK);
        let (s2, _) = add(app.clone()).await;
        assert_eq!(s2, StatusCode::OK);

        let (_, track) = req(app, "GET", "/api/tracks/1", None).await;
        let genre = track["genre"].as_str().unwrap();
        let occurrences = genre.matches("台語").count();
        assert_eq!(occurrences, 1, "台語 should appear once: {genre}");
    }

    // ===== メタデータ書き込み: 複数曲一括 add (#39-3) =====
    #[tokio::test]
    async fn case_genre_tag_add_bulk() {
        let (_dir, app) = setup();
        let (status, body) = req(
            app.clone(),
            "POST",
            "/api/tracks/genre-tags/add",
            Some(json!({ "trackIds": [1, 2], "tag": "#fav" })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["updated"], 2);

        for id in [1, 2] {
            let (_, track) = req(app.clone(), "GET", &format!("/api/tracks/{id}"), None).await;
            let genre = track["genre"].as_str().unwrap();
            assert!(
                genre.contains("#fav"),
                "track {id} genre missing #fav: {genre}"
            );
        }
    }

    // ===== メタデータ書き込み: タグ除去 (#39-4) =====
    #[tokio::test]
    async fn case_genre_tag_remove() {
        let (_dir, app) = setup();
        // 先に付ける。
        let (status, _) = req(
            app.clone(),
            "POST",
            "/api/tracks/genre-tags/add",
            Some(json!({ "trackIds": [1], "tag": "台語" })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        // 除去。
        let (status, body) = req(
            app.clone(),
            "POST",
            "/api/tracks/genre-tags/remove",
            Some(json!({ "trackIds": [1], "tag": "台語" })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["updated"], 1);

        let (_, track) = req(app, "GET", "/api/tracks/1", None).await;
        let genre = track["genre"].as_str().unwrap();
        assert!(!genre.contains("台語"), "台語 should be removed: {genre}");
        assert!(genre.contains("House"), "House should remain: {genre}");
    }

    // ===== メタデータ書き込み: 空タグは 400 (#39-5) =====
    #[tokio::test]
    async fn case_genre_tag_empty_is_400() {
        let (_dir, app) = setup();
        let (status, _) = req(
            app.clone(),
            "POST",
            "/api/tracks/genre-tags/add",
            Some(json!({ "trackIds": [1], "tag": " " })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        // remove も対称に 400。
        let (status, _) = req(
            app,
            "POST",
            "/api/tracks/genre-tags/remove",
            Some(json!({ "trackIds": [1], "tag": " " })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    // ===== メタデータ書き込み: PATCH で genre 置換 (#39-6) =====
    #[tokio::test]
    async fn case_patch_genre() {
        let (_dir, app) = setup();
        let (status, patched) = req(
            app.clone(),
            "PATCH",
            "/api/tracks/1",
            Some(json!({ "genre": "Disco Funk" })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(patched["track"]["genre"], "Disco Funk");
        // テストのトラックは location_path 無し → ファイル書き込みは試みず失敗 0。
        assert_eq!(patched["fileWriteFailed"], false);

        // GET でも反映。
        let (_, track) = req(app, "GET", "/api/tracks/1", None).await;
        assert_eq!(track["genre"], "Disco Funk");
    }

    /// `setup` と同じだが、`held_changes` を見るために ApiState も返す。
    fn setup_with_state() -> (tempfile::TempDir, Router, ApiState) {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::Database::open(dir.path()).unwrap();
        seed(&db);
        let state = ApiState {
            ctx: crate::app_ctx::AppCtx::for_test(dir.path()),
            library_coalescer: Default::default(),
            analyzer: None,
            now_playing: None,
            desktop: None,
            tokens: crate::devices::ValidTokens::default(),
            pairings: crate::pairing::PairingRegistry::default(),
            cast_tickets: Default::default(),
            held_changes: Default::default(),
            shutdown: Default::default(),
        };
        (dir, router(state.clone()), state)
    }

    // ===== 通知の保留: ?notify=false の書き込みはためるだけ、POST /api/library/notify でまとめて送る =====
    #[tokio::test]
    async fn case_notify_false_holds_until_flush() {
        let (_dir, app, state) = setup_with_state();
        let held = || *state.held_changes.lock().unwrap();

        // 既定 (オプションなし) はためない (間引いてすぐ送る経路)。
        let (status, _) = req(
            app.clone(),
            "PATCH",
            "/api/tracks/1",
            Some(json!({ "comments": "a" })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(held(), None);

        // ?notify=false はためる。書き込み自体は通常どおり反映される。
        let (status, _) = req(
            app.clone(),
            "PATCH",
            "/api/tracks/1?notify=false",
            Some(json!({ "comments": "b" })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            held(),
            Some(notify::LibraryChange {
                playlist_id: None,
                artwork_changed: false
            })
        );
        let (_, track) = req(app.clone(), "GET", "/api/tracks/1", None).await;
        assert_eq!(track["comments"], "b");

        // 一括 PATCH (他のクエリと併用) もためる。
        let (status, _) = req(
            app.clone(),
            "PATCH",
            "/api/tracks?effectiveBpm=false&notify=false",
            Some(json!({ "trackIds": [2], "edit": { "comments": "c" } })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        // まとめて送るとクリアされる。2 回目は送るものが無い。
        let (status, body) = req(app.clone(), "POST", "/api/library/notify", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, json!({ "notified": true, "artworkChanged": false }));
        assert_eq!(held(), None);
        let (_, body) = req(app.clone(), "POST", "/api/library/notify", None).await;
        assert_eq!(body, json!({ "notified": false, "artworkChanged": false }));

        // アートワーク変更をためると artworkChanged が残る (ファイル無しの曲は 404 なのでフラグを直接ためて確認)。
        notify::hold(
            &state.held_changes,
            notify::LibraryChange {
                playlist_id: None,
                artwork_changed: true,
            },
        );
        let (status, _) = req(
            app.clone(),
            "PATCH",
            "/api/tracks/3?notify=false",
            Some(json!({ "comments": "d" })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (_, body) = req(app, "POST", "/api/library/notify", None).await;
        assert_eq!(body, json!({ "notified": true, "artworkChanged": true }));
    }

    // ===== 曲ごとに違う編集の一括 PATCH /api/tracks/batch =====
    #[tokio::test]
    async fn case_patch_tracks_batch() {
        let (_dir, app, state) = setup_with_state();
        let (status, body) = req(
            app.clone(),
            "PATCH",
            "/api/tracks/batch?notify=false",
            Some(json!([
                { "trackId": 1, "edit": { "name": "One" } },
                { "trackId": 99999, "edit": { "name": "Missing" } },
                { "trackId": 2, "edit": { "comments": "x" }, "expect": { "name": "Not Midnight" } },
                { "trackId": 3, "edit": { "genre": "Disco" }, "expect": { "persistentId": "0000000000000003" } },
            ])),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["updated"], 2);
        let results = body["results"].as_array().unwrap();
        assert_eq!(results.len(), 4);
        assert_eq!(results[0]["trackId"], 1);
        assert_eq!(results[0]["status"], 200);
        assert_eq!(results[0]["fileWriteFailed"], false);
        assert_eq!(results[0]["relocateFailed"], false);
        assert!(results[0].get("error").is_none());
        assert_eq!(results[1]["status"], 404);
        assert_eq!(results[1]["error"], "track not found");
        assert_eq!(results[2]["status"], 409);
        assert_eq!(results[3]["status"], 200);

        // 各曲に別々の値が入り、409 の曲は書き換わらない。
        let (_, t1) = req(app.clone(), "GET", "/api/tracks/1", None).await;
        assert_eq!(t1["name"], "One");
        let (_, t2) = req(app.clone(), "GET", "/api/tracks/2", None).await;
        assert_eq!(t2["name"], "Midnight");
        assert!(t2["comments"].is_null());
        let (_, t3) = req(app.clone(), "GET", "/api/tracks/3", None).await;
        assert_eq!(t3["genre"], "Disco");

        // 通知は 1 回分だけためている。
        assert!(state.held_changes.lock().unwrap().is_some());

        // 1 件でも入力に誤りがあれば、どの曲にも書かずに 400 (index 付き)。
        let (status, body) = req(
            app.clone(),
            "PATCH",
            "/api/tracks/batch",
            Some(json!([
                { "trackId": 4, "edit": { "name": "Four" } },
                { "trackId": 5, "edit": { "keyCamelotUser": "13Z" } },
            ])),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["index"], 1);
        let (_, t4) = req(app.clone(), "GET", "/api/tracks/4", None).await;
        assert_eq!(t4["name"], "Evening");

        // 空配列は何もしない。
        let (status, body) = req(app, "PATCH", "/api/tracks/batch", Some(json!([]))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, json!({ "updated": 0, "results": [] }));
    }

    // ===== メタデータ書き込み: 不正な Camelot キーは 400 (以前は 500) で、何も書き換えない =====
    #[tokio::test]
    async fn case_patch_invalid_key_is_400() {
        let (dir, app) = setup();
        let edit = json!({ "name": "Renamed", "keyCamelotUser": "13Z" });

        let (status, body) = req(app.clone(), "PATCH", "/api/tracks/1", Some(edit.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["error"], "invalid Camelot key: 13Z");

        // 一括でも同じ。
        let (status, _) = req(
            app.clone(),
            "PATCH",
            "/api/tracks",
            Some(json!({ "trackIds": [1, 2], "edit": edit })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        // 対象の曲が無くても入力の誤りが先 (404 ではなく 400)。trackIds が空の一括も 400。
        let (status, _) = req(
            app.clone(),
            "PATCH",
            "/api/tracks/99999",
            Some(edit.clone()),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let (status, _) = req(
            app.clone(),
            "PATCH",
            "/api/tracks",
            Some(json!({ "trackIds": [], "edit": edit })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        // 同じリクエストの他の項目 (name) も書かれていない。
        let db = crate::db::Database::open(dir.path()).unwrap();
        for id in [1, 2] {
            let t = db.get_track_by_track_id(id).unwrap().unwrap();
            assert_ne!(t.name.as_deref(), Some("Renamed"));
            assert_eq!(t.key_camelot_user, None);
        }

        // 正しいキーは従来どおり正規化して保存される。
        let (status, body) = req(
            app,
            "PATCH",
            "/api/tracks/1",
            Some(json!({ "keyCamelotUser": "08a" })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["track"]["keyCamelotUser"], "8A");
    }

    // ===== メタデータ書き込み: 範囲外の rating は 400、rating だけの PATCH は dateModified を進めない =====
    #[tokio::test]
    async fn case_patch_rating_range_and_date_modified() {
        let (dir, app) = setup();
        {
            let db = crate::db::Database::open(dir.path()).unwrap();
            db.conn
                .execute(
                    "UPDATE tracks SET date_modified = '2020-01-01T00:00:00Z' WHERE track_id IN (1, 2)",
                    [],
                )
                .unwrap();
        }

        for bad in [-1, 101, 250] {
            let edit = json!({ "name": "Renamed", "rating": bad });
            let (status, body) =
                req(app.clone(), "PATCH", "/api/tracks/1", Some(edit.clone())).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "rating {bad}");
            assert_eq!(
                body["error"],
                format!("rating must be between 0 and 100: {bad}")
            );
            // 一括も、trackIds が空でも 400。
            for ids in [json!([1, 2]), json!([])] {
                let (status, _) = req(
                    app.clone(),
                    "PATCH",
                    "/api/tracks",
                    Some(json!({ "trackIds": ids, "edit": edit })),
                )
                .await;
                assert_eq!(status, StatusCode::BAD_REQUEST, "bulk rating {bad}");
            }
        }
        // 何も書かれていない (seed: track 1 は rating 80)。
        let (_, track) = req(app.clone(), "GET", "/api/tracks/1", None).await;
        assert_eq!(track["name"], "Sunrise");
        assert_eq!(track["rating"], 80);

        // rating だけの PATCH: 値は入り、dateModified は進まない (単体・一括とも)。
        let (status, body) = req(
            app.clone(),
            "PATCH",
            "/api/tracks/1",
            Some(json!({ "rating": 100 })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["track"]["rating"], 100);
        assert_eq!(body["track"]["dateModified"], "2020-01-01T00:00:00Z");
        let (status, _) = req(
            app.clone(),
            "PATCH",
            "/api/tracks",
            Some(json!({ "trackIds": [2], "edit": { "rating": 0 } })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (_, track) = req(app.clone(), "GET", "/api/tracks/2", None).await;
        assert_eq!(track["rating"], 0);
        assert_eq!(track["dateModified"], "2020-01-01T00:00:00Z");

        // POST .../rating は従来どおり範囲外を収める。
        let (status, _) = req(
            app.clone(),
            "POST",
            "/api/tracks/1/rating",
            Some(json!({ "rating": 250 })),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (_, track) = req(app, "GET", "/api/tracks/1", None).await;
        assert_eq!(track["rating"], 100);
        assert_eq!(track["dateModified"], "2020-01-01T00:00:00Z");
    }

    // ===== メタデータ書き込み: 整理先が設定されていれば PATCH でも移動 + リネーム =====
    // GUI の update_track と同じく、編集後のメタデータで整理先へ移動し、
    // レスポンスの locationPath / locationRaw も新パスになる。単体・一括の両方を確認する。
    #[tokio::test]
    async fn case_patch_relocates_when_organize_root_set() {
        let (dir, app) = setup();
        let root = dir.path().join("Music");
        let src_dir = root.join("Unknown Artist").join("Unknown Album");
        std::fs::create_dir_all(&src_dir).unwrap();
        let src1 = src_dir.join("01 Track 01.mp3");
        let src2 = src_dir.join("02 Track 02.mp3");
        std::fs::write(&src1, b"dummy").unwrap();
        std::fs::write(&src2, b"dummy").unwrap();
        {
            let db = crate::db::Database::open(dir.path()).unwrap();
            db.set_state("library_root", &root.to_string_lossy())
                .unwrap();
            for (id, p) in [(1, &src1), (2, &src2)] {
                let p = p.to_string_lossy().to_string();
                let url = crate::itunes_xml::writer::path_to_file_url(&p);
                db.set_track_location(id, &p, &url).unwrap();
            }
        }

        // 単体 PATCH。
        let edit = json!({
            "name": "Song",
            "albumArtist": "Artist",
            "album": "Album",
            "trackNumber": 3
        });
        let (status, patched) = req(app.clone(), "PATCH", "/api/tracks/1", Some(edit)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(patched["relocateFailed"], false);
        let expected1 = root.join("Artist").join("Album").join("03 Song.mp3");
        assert!(expected1.exists());
        assert!(!src1.exists());
        assert_eq!(
            patched["track"]["locationPath"],
            expected1.to_string_lossy().to_string()
        );
        assert_eq!(
            patched["track"]["locationRaw"],
            crate::itunes_xml::writer::path_to_file_url(&expected1.to_string_lossy())
        );

        // 一括 PATCH。
        let (status, body) = req(
            app,
            "PATCH",
            "/api/tracks",
            Some(json!({ "trackIds": [2], "edit": { "albumArtist": "Artist", "album": "Album" } })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["relocateFailed"], json!([]));
        // name は seed の "Midnight"、トラック番号なし。
        assert!(root
            .join("Artist")
            .join("Album")
            .join("Midnight.mp3")
            .exists());
        assert!(!src2.exists());
    }

    // ===== trackId 取り違え防止 =====

    /// seed に加え、行 id (`tracks.id`) と trackId が食い違う曲 (trackId 900) を足した app を返す。
    /// 返り値の 3 つ目はその曲の行 id。
    fn setup_aliased() -> (tempfile::TempDir, Router, i64) {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::Database::open(dir.path()).unwrap();
        seed(&db);
        db.conn
            .execute(
                "INSERT INTO tracks (track_id, persistent_id, name, artist, album, file_exists)
                 VALUES (900, '0000000000000384', 'Aliased', 'Zeta', 'Far', 1)",
                [],
            )
            .unwrap();
        let row_id: i64 = db
            .conn
            .query_row("SELECT id FROM tracks WHERE track_id = 900", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_ne!(row_id, 900, "fixture: 行 id と trackId は異なる");
        let app = router(ApiState {
            ctx: crate::app_ctx::AppCtx::for_test(dir.path()),
            library_coalescer: Default::default(),
            analyzer: None,
            now_playing: None,
            desktop: None,
            tokens: crate::devices::ValidTokens::default(),
            pairings: crate::pairing::PairingRegistry::default(),
            cast_tickets: Default::default(),
            held_changes: Default::default(),
            shutdown: Default::default(),
        });
        (dir, app, row_id)
    }

    /// JSON の `id` は行 id ではなく trackId の別名 (非推奨) として出る。
    #[tokio::test]
    async fn case_track_json_id_is_track_id_alias() {
        let (_dir, app, row_id) = setup_aliased();

        let (status, body) = req(app.clone(), "GET", "/api/tracks", None).await;
        assert_eq!(status, StatusCode::OK);
        let arr = body.as_array().unwrap();
        assert!(arr.iter().any(|t| t["trackId"] == 900));
        for t in arr {
            assert_eq!(t["id"], t["trackId"], "GET /api/tracks: id == trackId");
        }

        let (status, t) = req(app.clone(), "GET", "/api/tracks/900", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(t["trackId"], 900);
        assert_eq!(t["id"], 900);
        assert_ne!(t["id"], row_id);

        let (status, body) = req(
            app,
            "POST",
            "/api/tracks/by-ids",
            Some(json!({ "trackIds": [900, 1] })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let arr = body.as_array().unwrap();
        assert_eq!(arr.len(), 2);
        assert_eq!(arr[0]["id"], 900);
        assert_eq!(arr[1]["id"], 1);
    }

    /// `If-Match: <persistentId>`: 一致 (引用符あり・小文字でも) なら 200、不一致なら 409 で無変更。
    #[tokio::test]
    async fn case_patch_if_match_guard() {
        let (_dir, app, _) = setup_aliased();

        // 不一致 → 409。実際の曲情報を返し、DB は変わらない。
        let (status, body) = req_with_headers(
            app.clone(),
            "PATCH",
            "/api/tracks/900",
            &[("If-Match", "0000000000000001")],
            Some(json!({ "genre": "Wrong" })),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert!(body["error"].as_str().unwrap().contains("If-Match"));
        assert_eq!(body["track"]["trackId"], 900);
        assert_eq!(body["track"]["persistentId"], "0000000000000384");
        assert_eq!(body["track"]["name"], "Aliased");
        assert_eq!(body["track"]["artist"], "Zeta");
        assert_eq!(body["track"]["album"], "Far");
        let (_, t) = req(app.clone(), "GET", "/api/tracks/900", None).await;
        assert_eq!(t["genre"], Value::Null, "409 では書き込まない");

        // 一致 → 200。
        let (status, body) = req_with_headers(
            app.clone(),
            "PATCH",
            "/api/tracks/900",
            &[("If-Match", "0000000000000384")],
            Some(json!({ "genre": "House" })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["track"]["genre"], "House");

        // 引用符つき・小文字 hex も一致として扱う。
        let (status, body) = req_with_headers(
            app.clone(),
            "PATCH",
            "/api/tracks/900",
            &[("If-Match", "\"0000000000000384\"")],
            Some(json!({ "genre": "Disco" })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["track"]["genre"], "Disco");
        let (status, _) = req_with_headers(
            app.clone(),
            "PATCH",
            "/api/tracks/1",
            &[("If-Match", "\"000000000000000a\"")],
            Some(json!({ "genre": "X" })),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        let (status, _) = req_with_headers(
            app.clone(),
            "PATCH",
            "/api/tracks/10",
            &[("If-Match", "000000000000000a")],
            Some(json!({ "genre": "X" })),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "trackId 10 は存在しない");

        // 空の If-Match (空白・引用符だけ) は 400。persistentId の無い曲に黙って一致させない。
        for empty in ["\"\"", "  ", "\" \""] {
            let (status, body) = req_with_headers(
                app.clone(),
                "PATCH",
                "/api/tracks/1",
                &[("If-Match", empty)],
                Some(json!({ "genre": "X" })),
            )
            .await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "If-Match: {empty:?}");
            assert_eq!(body["error"], "invalid If-Match header");
        }
        let (_, t) = req(app, "GET", "/api/tracks/1", None).await;
        assert_eq!(t["genre"], "House");
    }

    /// ボディの `expect`: 一致なら 200、不一致なら 409 で無変更。`expect` 自体はフィールドとして
    /// 書かれず、平置きの double_option (`"year": null` でクリア) も従来どおり効く。
    #[tokio::test]
    async fn case_patch_expect_guard() {
        let (dir, app, _) = setup_aliased();

        // name 不一致 → 409、無変更。
        let (status, body) = req(
            app.clone(),
            "PATCH",
            "/api/tracks/1",
            Some(json!({ "genre": "Wrong", "year": null, "expect": { "name": "Midnight" } })),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert!(body["error"].as_str().unwrap().contains("expect.name"));
        assert_eq!(body["track"]["trackId"], 1);
        assert_eq!(body["track"]["name"], "Sunrise");
        let (_, t) = req(app.clone(), "GET", "/api/tracks/1", None).await;
        assert_eq!(t["genre"], "House");
        assert_eq!(t["year"], 2019);

        // persistentId / artist / album の不一致も 409。null の album は "" として比較する。
        let (status, _) = req(
            app.clone(),
            "PATCH",
            "/api/tracks/1",
            Some(json!({ "genre": "Wrong", "expect": { "persistentId": "0000000000000002" } })),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        let (status, _) = req(
            app.clone(),
            "PATCH",
            "/api/tracks/1",
            Some(json!({ "genre": "Wrong", "expect": { "name": "Sunrise", "artist": "Beta" } })),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);

        // 空の expect.persistentId は 400。
        let (status, body) = req(
            app.clone(),
            "PATCH",
            "/api/tracks/1",
            Some(json!({ "genre": "Wrong", "expect": { "persistentId": "" } })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["error"], "invalid expect.persistentId");
        let (_, t) = req(app.clone(), "GET", "/api/tracks/1", None).await;
        assert_eq!(t["genre"], "House");

        // expect.persistentId は大文字小文字を区別しない (If-Match と同じ)。
        let (status, _) = req(
            app.clone(),
            "PATCH",
            "/api/tracks/900",
            Some(json!({ "comments": "pid", "expect": { "persistentId": "0000000000000384" } })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        {
            let db = crate::db::Database::open(dir.path()).unwrap();
            db.conn
                .execute(
                    "UPDATE tracks SET persistent_id = '00000000000003AB' WHERE track_id = 900",
                    [],
                )
                .unwrap();
        }
        let (status, _) = req(
            app.clone(),
            "PATCH",
            "/api/tracks/900",
            Some(json!({ "comments": "lower", "expect": { "persistentId": "00000000000003ab" } })),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::OK,
            "小文字の expect.persistentId でも一致"
        );

        // 一致 → 200。year: null は平置きのままクリアとして効き、expect は書かれない。
        let (status, body) = req(
            app.clone(),
            "PATCH",
            "/api/tracks/1",
            Some(json!({
                "genre": "Disco",
                "year": null,
                "expect": {
                    "persistentId": "0000000000000001",
                    "name": "Sunrise",
                    "artist": "Alpha",
                    "album": "Dawn"
                }
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["track"]["genre"], "Disco");
        assert_eq!(body["track"]["year"], Value::Null);
        assert!(body["track"].get("expect").is_none());
        let (_, t) = req(app.clone(), "GET", "/api/tracks/1", None).await;
        assert_eq!(t["genre"], "Disco");
        assert_eq!(t["year"], Value::Null);
        assert_eq!(t["name"], "Sunrise", "expect.name が name として書かれない");

        // album が NULL の曲は expect.album = "" で一致し、元の値では一致しない。
        {
            let db = crate::db::Database::open(dir.path()).unwrap();
            db.conn
                .execute("UPDATE tracks SET album = NULL WHERE track_id = 1", [])
                .unwrap();
        }
        let (status, _) = req(
            app.clone(),
            "PATCH",
            "/api/tracks/1",
            Some(json!({ "comments": "ng", "expect": { "album": "Dawn" } })),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        let (status, body) = req(
            app,
            "PATCH",
            "/api/tracks/1",
            Some(json!({ "comments": "ok", "expect": { "album": "" } })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["track"]["comments"], "ok");
    }

    /// PUT / DELETE artwork も `If-Match` が食い違えば 409 で、ファイルに触れない。
    #[tokio::test]
    async fn case_artwork_if_match_guard() {
        let (dir, app, _) = setup_aliased();
        let file = dir.path().join("aliased.mp3");
        std::fs::write(&file, b"not really audio").unwrap();
        {
            let db = crate::db::Database::open(dir.path()).unwrap();
            let p = file.to_string_lossy().to_string();
            let url = crate::itunes_xml::writer::path_to_file_url(&p);
            db.set_track_location(900, &p, &url).unwrap();
        }

        let request = Request::builder()
            .method("PUT")
            .uri("/api/tracks/900/artwork")
            .header("content-type", "image/png")
            .header("If-Match", "0000000000000001")
            .body(Body::from(vec![0x89u8, b'P', b'N', b'G']))
            .unwrap();
        let resp = app.clone().oneshot(request).await.unwrap();
        assert_eq!(resp.status(), StatusCode::CONFLICT);
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["track"]["trackId"], 900);
        assert_eq!(body["track"]["persistentId"], "0000000000000384");

        let (status, body) = req_with_headers(
            app,
            "DELETE",
            "/api/tracks/900/artwork",
            &[("If-Match", "\"0000000000000001\"")],
            None,
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(body["track"]["name"], "Aliased");

        assert_eq!(std::fs::read(&file).unwrap(), b"not really audio");
    }

    /// 一括 PATCH は `persistentIds` でも対象を指定できる。未知の PID は notFound (文字列)。
    /// `trackIds` と `persistentIds` は両方・どちらも無しなら 400。
    #[tokio::test]
    async fn case_bulk_patch_by_persistent_ids() {
        let (_dir, app, _) = setup_aliased();
        let (status, body) = req(
            app.clone(),
            "PATCH",
            "/api/tracks",
            Some(json!({
                "persistentIds": ["0000000000000384", "0000000000000002", "FFFFFFFFFFFFFFFF"],
                "edit": { "genre": "Bulk" }
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["updated"], 2);
        assert_eq!(body["notFound"], json!(["FFFFFFFFFFFFFFFF"]));
        assert_eq!(body["fileWriteFailed"], json!([]));
        assert_eq!(body["relocateFailed"], json!([]));
        for tid in [900, 2] {
            let (_, t) = req(app.clone(), "GET", &format!("/api/tracks/{tid}"), None).await;
            assert_eq!(t["genre"], "Bulk", "trackId {tid}");
        }
        // 指定していない曲は変わらない。
        let (_, t) = req(app.clone(), "GET", "/api/tracks/1", None).await;
        assert_eq!(t["genre"], "House");

        // 従来の trackIds も引き続き使える (notFound は数値)。
        let (status, body) = req(
            app.clone(),
            "PATCH",
            "/api/tracks",
            Some(json!({ "trackIds": [3, 999], "edit": { "genre": "Ids" } })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["updated"], 1);
        assert_eq!(body["notFound"], json!([999]));

        // 両方 / どちらも無し → 400。
        let (status, _) = req(
            app.clone(),
            "PATCH",
            "/api/tracks",
            Some(json!({
                "trackIds": [1],
                "persistentIds": ["0000000000000001"],
                "edit": { "genre": "X" }
            })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let (status, _) = req(
            app.clone(),
            "PATCH",
            "/api/tracks",
            Some(json!({ "edit": { "genre": "X" } })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let (_, t) = req(app, "GET", "/api/tracks/1", None).await;
        assert_eq!(t["genre"], "House");
    }

    // ===== メタデータ書き込み: PATCH で rating 置換 (#39-7) =====
    #[tokio::test]
    async fn case_patch_rating() {
        let (_dir, app) = setup();
        let (status, patched) = req(
            app,
            "PATCH",
            "/api/tracks/1",
            Some(json!({ "rating": 100 })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(patched["track"]["rating"], 100);
    }

    // ===== レーティング専用エンドポイント: POST /api/tracks/{id}/rating (DB のみ) =====
    #[tokio::test]
    async fn case_set_rating_endpoint() {
        let (_dir, app) = setup();
        let (status, _) = req(
            app.clone(),
            "POST",
            "/api/tracks/1/rating",
            Some(json!({ "rating": 80 })),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (_, track) = req(app, "GET", "/api/tracks/1", None).await;
        assert_eq!(track["rating"], 80);
    }

    /// 半星 (#172): 10 刻みの値 (70 = 3.5 星) はそのまま保存され、範囲外は 0-100 に丸める。
    #[tokio::test]
    async fn case_set_rating_half_star() {
        let (_dir, app) = setup();
        let (status, _) = req(
            app.clone(),
            "POST",
            "/api/tracks/1/rating",
            Some(json!({ "rating": 70 })),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (_, track) = req(app.clone(), "GET", "/api/tracks/1", None).await;
        assert_eq!(track["rating"], 70);
        let (_, _) = req(
            app.clone(),
            "POST",
            "/api/tracks/1/rating",
            Some(json!({ "rating": 150 })),
        )
        .await;
        let (_, track) = req(app, "GET", "/api/tracks/1", None).await;
        assert_eq!(track["rating"], 100);
    }

    #[test]
    fn is_rating_path_matches_only_rating_subpath() {
        assert!(is_rating_path("/api/tracks/1/rating"));
        assert!(is_rating_path("/api/tracks/123/rating"));
        assert!(!is_rating_path("/api/tracks/1")); // 単一トラック (メタ PATCH 対象) は許可しない
        assert!(!is_rating_path("/api/tracks/abc/rating")); // id が数字でない
        assert!(!is_rating_path("/api/tracks//rating")); // id 空
        assert!(!is_rating_path("/api/tracks/1/ratings")); // 末尾不一致
        assert!(!is_rating_path("/api/tracks")); // 一括
    }

    // ===== メタデータ書き込み: PATCH は他フィールドを据え置く (#39-8) =====
    #[tokio::test]
    async fn case_patch_keeps_other_fields() {
        let (_dir, app) = setup();
        // 事前の name を控える。
        let (_, before) = req(app.clone(), "GET", "/api/tracks/1", None).await;
        let name_before = before["name"].clone();

        let (status, patched) = req(
            app.clone(),
            "PATCH",
            "/api/tracks/1",
            Some(json!({ "genre": "Disco Funk" })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        // name は不変。
        assert_eq!(patched["track"]["name"], name_before);

        let (_, after) = req(app, "GET", "/api/tracks/1", None).await;
        assert_eq!(after["name"], name_before);
        assert_eq!(after["genre"], "Disco Funk");
    }

    // ===== メタデータ書き込み: 存在しない id への PATCH は 404 (#39-9) =====
    #[tokio::test]
    async fn case_patch_missing_is_404() {
        let (_dir, app) = setup();
        let (status, body) = req(
            app,
            "PATCH",
            "/api/tracks/9999",
            Some(json!({ "genre": "Whatever" })),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(body["error"], "track not found");
    }

    // ===== メタデータ書き込み: PATCH /api/tracks 一括適用 (#41) =====
    #[tokio::test]
    async fn case_patch_tracks_bulk() {
        let (_dir, app) = setup();
        // 複数 trackId に rating / compilation を一括適用。9999 は存在しない。
        let (status, body) = req(
            app.clone(),
            "PATCH",
            "/api/tracks",
            Some(json!({
                "trackIds": [1, 2, 9999],
                "edit": { "rating": 100, "compilation": true }
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        // 1, 2 は更新、9999 は notFound。location_path 無しなので書き込み失敗は空。
        assert_eq!(body["updated"], 2);
        assert_eq!(body["fileWriteFailed"], json!([]));
        assert_eq!(body["notFound"], json!([9999]));

        // 各曲が実際に更新されている。
        for id in [1, 2] {
            let (_, track) = req(app.clone(), "GET", &format!("/api/tracks/{id}"), None).await;
            assert_eq!(track["rating"], 100, "track {id} rating");
            assert_eq!(track["compilation"], true, "track {id} compilation");
        }
    }

    // ===== メタデータ書き込み: PATCH 一括で composer/comments を DB 反映 (#41-A) =====
    #[tokio::test]
    async fn case_patch_tracks_bulk_composer_comments() {
        let (_dir, app) = setup();
        let (status, body) = req(
            app.clone(),
            "PATCH",
            "/api/tracks",
            Some(json!({
                "trackIds": [3],
                "edit": { "composer": "Tatsuro", "comments": "warm-up" }
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["updated"], 1);

        let (_, track) = req(app, "GET", "/api/tracks/3", None).await;
        assert_eq!(track["composer"], "Tatsuro");
        assert_eq!(track["comments"], "warm-up");
    }

    // ===== メタデータ書き込み: PATCH 単体で disabled / playCount を DB 反映 (#41-B) =====
    #[tokio::test]
    async fn case_patch_disabled_play_count() {
        let (_dir, app) = setup();
        let (status, patched) = req(
            app.clone(),
            "PATCH",
            "/api/tracks/1",
            Some(json!({ "disabled": true, "playCount": 5, "skipCount": 2 })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(patched["track"]["disabled"], true);
        assert_eq!(patched["track"]["playCount"], 5);
        assert_eq!(patched["track"]["skipCount"], 2);

        // playCount を null で明示クリアできる。
        let (status, patched) = req(
            app,
            "PATCH",
            "/api/tracks/1",
            Some(json!({ "playCount": null })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(patched["track"]["playCount"].is_null());
    }

    // ===== ケース: GET /api/playlists/{playlistId} — メタ取得 =====
    #[tokio::test]
    async fn case_get_playlist_meta() {
        let (_dir, app) = setup();
        let (status, body) = req(app, "GET", "/api/playlists/100", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["playlistId"], 100);
        assert_eq!(body["name"], "My List");
        // プレーンなプレイリストは smartCriteria が null。
        assert!(body["smartCriteria"].is_null());
    }

    // ===== ケース: GET /api/playlists/{playlistId} — スマート条件付き =====
    #[tokio::test]
    async fn case_get_playlist_smart_criteria() {
        use crate::models::{SmartCriteria, SmartOp, SmartRule};

        let (dir, app) = setup();
        // seed のプレイリスト 100 にスマート条件をセットする。
        let db = crate::db::Database::open(dir.path()).unwrap();
        let criteria = SmartCriteria {
            match_all: true,
            rules: vec![SmartRule {
                field: "genre".into(),
                op: SmartOp::Contains,
                value: "House".into(),
            }],
            groups: vec![],
            limit: None,
            sort_by: None,
            sort_desc: false,
            then_by: Vec::new(),
        };
        db.set_smart_criteria(100, &criteria).unwrap();

        let (status, body) = req(app, "GET", "/api/playlists/100", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["smartCriteria"]["matchAll"], true);
        let rules = body["smartCriteria"]["rules"].as_array().unwrap();
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0]["field"], "genre");
        assert_eq!(rules[0]["value"], "House");
    }

    // ===== ケース: スマートプレイリストの曲目編集 (追加・削除・全置換) → 409 =====
    #[tokio::test]
    async fn case_smart_playlist_tracks_write_is_conflict() {
        use crate::models::{SmartCriteria, SmartOp, SmartRule};

        let (dir, app) = setup();
        let db = crate::db::Database::open(dir.path()).unwrap();
        db.set_smart_criteria(
            100,
            &SmartCriteria {
                match_all: true,
                rules: vec![SmartRule {
                    field: "genre".into(),
                    op: SmartOp::Contains,
                    value: "House".into(),
                }],
                groups: vec![],
                limit: None,
                sort_by: None,
                sort_desc: false,
                then_by: Vec::new(),
            },
        )
        .unwrap();
        let before = db.get_static_playlist_track_ids(100).unwrap();

        for (method, uri, body) in [
            (
                "PUT",
                "/api/playlists/100/tracks",
                Some(json!({ "trackIds": [3, 2] })),
            ),
            (
                "POST",
                "/api/playlists/100/tracks",
                Some(json!({ "trackIds": [4] })),
            ),
            ("DELETE", "/api/playlists/100/tracks/1", None),
        ] {
            let (status, resp) = req(app.clone(), method, uri, body).await;
            assert_eq!(status, StatusCode::CONFLICT, "{method} {uri}");
            assert_eq!(
                resp["error"],
                crate::db::playlists::SMART_PLAYLIST_EDIT_ERROR,
                "{method} {uri}"
            );
        }
        // 保存行は一切変わらない。
        assert_eq!(db.get_static_playlist_track_ids(100).unwrap(), before);
    }

    // ===== ケース: GET /api/playlists/{playlistId} — 存在しない → 404 =====
    #[tokio::test]
    async fn case_get_playlist_missing_404() {
        let (_dir, app) = setup();
        let (status, body) = req(app, "GET", "/api/playlists/999999", None).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(body["error"], "playlist not found");
    }

    // ===== ケース: 新規 remote エンドポイント (volume/shuffle/repeat) の登録 =====
    // テスト用 Router はデスクトップのサービス (AppHandle) を持たないので、各ハンドラは
    // 503 (remote playback is not available in server mode) を返す。
    // ここでは 404 (未登録) ではなく到達できる (登録済み) ことを確認する。
    // 以前は「no app handle」で 500 だったが、#88 でヘッドレス構成を正式な状態として 503 に
    // そろえた。本番 (デスクトップ) は常にサービスを持つので、本番で到達する挙動は変わらない。
    #[tokio::test]
    async fn case_remote_volume_shuffle_repeat_registered() {
        let (_dir, app) = setup();

        let (s1, _) = req(
            app.clone(),
            "POST",
            "/api/remote/volume",
            Some(json!({ "volume": 0.5 })),
        )
        .await;
        assert_eq!(s1, StatusCode::SERVICE_UNAVAILABLE);

        let (s2, _) = req(
            app.clone(),
            "POST",
            "/api/remote/shuffle",
            Some(json!({ "on": true })),
        )
        .await;
        assert_eq!(s2, StatusCode::SERVICE_UNAVAILABLE);

        let (s3, _) = req(
            app,
            "POST",
            "/api/remote/repeat",
            Some(json!({ "mode": "all" })),
        )
        .await;
        assert_eq!(s3, StatusCode::SERVICE_UNAVAILABLE);
    }

    // ===== is_public_path ヘルパのユニットテスト =====
    #[test]
    fn test_is_public_path() {
        // public であるべきパス
        assert!(is_public_path("/"));
        assert!(is_public_path("/manifest.webmanifest"));
        assert!(is_public_path("/apple-touch-icon.png"));
        assert!(is_public_path("/icon-192.png"));
        assert!(is_public_path("/icon-512.png"));
        assert!(is_public_path("/favicon.ico"));
        // ペアリングエンドポイントも public
        assert!(is_public_path("/api/pair/start"));
        assert!(is_public_path("/api/pair/poll"));
        // public でないパス (データ系 / 未知)
        assert!(!is_public_path("/api/tracks"));
        assert!(!is_public_path("/api/health"));
        assert!(!is_public_path("/api/remote/state"));
        assert!(!is_public_path("/icon-192.png/extra"));
    }

    // ===== is_browser_native ヘルパのユニットテスト =====
    #[test]
    fn test_is_browser_native() {
        assert!(handlers::is_browser_native("mp3"));
        assert!(handlers::is_browser_native("m4a"));
        assert!(!handlers::is_browser_native("aif"));
        assert!(!handlers::is_browser_native("aiff"));
        assert!(!handlers::is_browser_native("alac"));
    }

    // ===== bind_with_fallback: 空きポート (0) を希望すると非 0 の実ポートで bind =====
    #[tokio::test]
    async fn test_bind_with_fallback_port_zero_resolves_nonzero() {
        let listener = bind_with_fallback([127, 0, 0, 1], 0)
            .await
            .expect("port 0 should always bind to an OS-assigned port");
        let port = listener.local_addr().unwrap().port();
        assert_ne!(port, 0, "OS-assigned port must be non-zero");
    }

    // ===== bind_with_fallback: 希望ポートが空いていればそのポートで bind =====
    #[tokio::test]
    async fn test_bind_with_fallback_uses_requested_when_free() {
        // まず OS に空きポートを 1 つ確保させ、そのポート番号を控えてから解放する。
        // (解放直後は SO_REUSEADDR で再 bind できるため、希望ポートとして使える。)
        let probe = bind_with_fallback([127, 0, 0, 1], 0).await.unwrap();
        let free_port = probe.local_addr().unwrap().port();
        drop(probe);

        let listener = bind_with_fallback([127, 0, 0, 1], free_port)
            .await
            .expect("a free requested port should bind directly");
        assert_eq!(
            listener.local_addr().unwrap().port(),
            free_port,
            "should bind the requested port, not fall back"
        );
    }

    // ===== bind_with_fallback: 希望ポートが埋まっていれば別ポートへフォールバック =====
    // D7: 以前は SO_REUSEPORT を立てていたため、別インスタンスが同じポートに同時 bind でき、
    // リクエストが 2 プロセスに振り分けられていた。使用中なら必ず別ポートへ逃げること。
    #[tokio::test]
    async fn test_bind_with_fallback_falls_back_when_busy() {
        let probe = bind_with_fallback([127, 0, 0, 1], 0).await.unwrap();
        let busy_port = probe.local_addr().unwrap().port();
        // `probe` を生かしたまま同じポートを希望する。
        let second = bind_with_fallback([127, 0, 0, 1], busy_port)
            .await
            .expect("fallback (incl. port 0) must always yield a listener");
        let bound = second.local_addr().unwrap().port();
        assert_ne!(bound, 0, "bound port must be a real port");
        assert_ne!(bound, busy_port, "使用中のポートへ二重 bind してはいけない");
        drop(probe);
        drop(second);
    }

    // ===== D7: 待ち受けを閉じた直後 (サーバー再起動) は同じポートで再 bind できる =====
    // 接続が残って TIME_WAIT になっても、SO_REUSEADDR により希望ポートを取り直せる。
    #[tokio::test]
    async fn test_bind_reuse_rebinds_after_close_with_lingering_connection() {
        let first = bind_with_fallback([127, 0, 0, 1], 0).await.unwrap();
        let port = first.local_addr().unwrap().port();
        // 接続を 1 本張ってサーバー側から閉じ、TIME_WAIT を残す。
        let client = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        let (server_side, _) = first.accept().await.unwrap();
        drop(server_side);
        drop(first);
        drop(client);
        let again = bind_with_fallback([127, 0, 0, 1], port).await.unwrap();
        assert_eq!(again.local_addr().unwrap().port(), port);
    }

    // ===== トークン照合ロジックのユニットテスト =====
    #[test]
    fn test_token_matching_logic() {
        let tok = "abc123";
        let header_val = "abc123";
        assert_eq!(tok, header_val);
        assert_ne!(tok, "wrong");
    }

    /// LAN (非ループバック) からのリクエストを、有効トークン集合で認証する。
    /// 集合に含まれるトークン (共有/デバイス別いずれも) は 200、含まれないものは 401、
    /// 集合が空なら 403 (= トークン未設定)。ループバックは常に素通し。
    #[tokio::test]
    async fn case_lan_auth_uses_valid_token_set() {
        use axum::extract::ConnectInfo;

        // 集合に「デバイス別トークン」を 1 つだけ入れた状態を作る。
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::Database::open(dir.path()).unwrap();
        seed(&db);
        let tokens = crate::devices::ValidTokens::default();
        tokens.insert("devtok".into());
        let app = router(ApiState {
            ctx: crate::app_ctx::AppCtx::for_test(dir.path()),
            library_coalescer: Default::default(),
            analyzer: None,
            now_playing: None,
            desktop: None,
            tokens,
            pairings: crate::pairing::PairingRegistry::default(),
            cast_tickets: Default::default(),
            held_changes: Default::default(),
            shutdown: Default::default(),
        });

        let lan_ip = SocketAddr::from(([192, 168, 1, 50], 54321));
        let with_lan = |mut r: Request<Body>| {
            r.extensions_mut().insert(ConnectInfo(lan_ip));
            r
        };

        // 1. 集合に含まれるトークン → 200。
        let ok = with_lan(
            Request::builder()
                .method("GET")
                .uri("/api/health")
                .header("X-API-Token", "devtok")
                .body(Body::empty())
                .unwrap(),
        );
        let resp = app.clone().oneshot(ok).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);

        // 2. クエリパラメータ経由でも同じく 200。
        let ok_q = with_lan(
            Request::builder()
                .method("GET")
                .uri("/api/health?token=devtok")
                .body(Body::empty())
                .unwrap(),
        );
        let resp = app.clone().oneshot(ok_q).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);

        // 3. 集合に無いトークン → 401。
        let bad = with_lan(
            Request::builder()
                .method("GET")
                .uri("/api/health")
                .header("X-API-Token", "wrong")
                .body(Body::empty())
                .unwrap(),
        );
        let resp = app.clone().oneshot(bad).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        // 401 には断ったサーバーの serverId を載せる（health と同じ値）。
        let expected_id = crate::server_identity::ensure_server_id(&db).unwrap();
        assert_eq!(
            resp.headers()
                .get(SERVER_ID_HEADER)
                .and_then(|v| v.to_str().ok()),
            Some(expected_id.as_str())
        );

        // 4. 読み取り専用 lookup POST は、有効トークン付き LAN から許可する。
        let lookup = with_lan(
            Request::builder()
                .method("POST")
                .uri("/api/tracks/lookup")
                .header("X-API-Token", "devtok")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({ "persistentIds": ["0000000000000001"] }).to_string(),
                ))
                .unwrap(),
        );
        let resp = app.clone().oneshot(lookup).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);

        // 5. by-ids も読み取り専用 lookup なので有効トークン付き LAN から 200 (#B2)。
        let by_ids = with_lan(
            Request::builder()
                .method("POST")
                .uri("/api/tracks/by-ids")
                .header("X-API-Token", "devtok")
                .header("content-type", "application/json")
                .body(Body::from(json!({ "trackIds": [1] }).to_string()))
                .unwrap(),
        );
        let resp = app.clone().oneshot(by_ids).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);

        // 5b. lookup 以外の一般 POST (プレイリスト作成) は、同じ有効トークンでも引き続き 403。
        let unrelated_post = with_lan(
            Request::builder()
                .method("POST")
                .uri("/api/playlists")
                .header("X-API-Token", "devtok")
                .header("content-type", "application/json")
                .body(Body::from(json!({ "name": "x" }).to_string()))
                .unwrap(),
        );
        let resp = app.clone().oneshot(unrelated_post).await.unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);

        // 6. ループバックからはトークン不要で 200 (後方互換)。
        let loopback = Request::builder()
            .method("GET")
            .uri("/api/health")
            .body(Body::empty())
            .unwrap();
        let resp = app.oneshot(loopback).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
    }

    /// remote/sync の権限差、未提示トークン、ループバック例外をまとめて固定する。
    #[tokio::test]
    async fn case_lan_device_role_matrix() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::Database::open(dir.path()).unwrap();
        seed(&db);
        let tokens = crate::devices::ValidTokens::default();
        tokens.insert("remote-token".into());
        tokens.insert_with_role("sync-token".into(), crate::devices::DeviceRole::Sync);
        let app = router(ApiState {
            ctx: crate::app_ctx::AppCtx::for_test(dir.path()),
            library_coalescer: Default::default(),
            analyzer: None,
            now_playing: None,
            desktop: None,
            tokens,
            pairings: crate::pairing::PairingRegistry::default(),
            cast_tickets: Default::default(),
            held_changes: Default::default(),
            shutdown: Default::default(),
        });

        // remote は rating・first-class tags・artwork に到達できる。
        let (status, _) = lan_req(
            app.clone(),
            Some("remote-token"),
            "POST",
            "/api/tracks/1/rating",
            Some(json!({ "rating": 60 })),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (status, _) = lan_req(
            app.clone(),
            Some("remote-token"),
            "POST",
            "/api/tracks/tags/add",
            Some(json!({ "trackIds": [1], "tag": "review:later" })),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::OK,
            "remote から first-class tags を書ける"
        );
        let (status, _) = lan_req(
            app.clone(),
            Some("remote-token"),
            "DELETE",
            "/api/tracks/1/artwork",
            None,
        )
        .await;
        assert_eq!(
            status,
            StatusCode::NOT_FOUND,
            "auth guard は artwork を通す"
        );

        // remote では sync 専用書き込みがすべて 403 のまま。
        let remote_cases = [
            ("PATCH", "/api/tracks/1", Some(json!({ "genre": "X" }))),
            (
                "POST",
                "/api/tracks/genre-tags/add",
                Some(json!({ "trackIds": [1], "tag": "X" })),
            ),
            (
                "POST",
                "/api/tracks/genre-tags/remove",
                Some(json!({ "trackIds": [1], "tag": "X" })),
            ),
            ("POST", "/api/playlists", Some(json!({ "name": "X" }))),
            (
                "POST",
                "/api/playlists/100/tracks",
                Some(json!({ "trackIds": [2] })),
            ),
            ("DELETE", "/api/playlists/100/tracks/1", None),
            ("PATCH", "/api/playlists/100", Some(json!({ "name": "X" }))),
            ("DELETE", "/api/playlists/100", None),
            (
                "PUT",
                "/api/playlists/100/tracks",
                Some(json!({ "trackIds": [2] })),
            ),
        ];
        for (method, uri, body) in remote_cases {
            let (status, _) = lan_req(app.clone(), Some("remote-token"), method, uri, body).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}");
        }

        // sync は曲メタデータと既存・新規のプレイリスト書き込みへ到達できる。
        let (status, _) = lan_req(
            app.clone(),
            Some("sync-token"),
            "PATCH",
            "/api/tracks/1",
            Some(json!({ "genre": "Sync Genre" })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = lan_req(
            app.clone(),
            Some("sync-token"),
            "POST",
            "/api/tracks/genre-tags/add",
            Some(json!({ "trackIds": [1], "tag": "Sync" })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = lan_req(
            app.clone(),
            Some("sync-token"),
            "POST",
            "/api/tracks/genre-tags/remove",
            Some(json!({ "trackIds": [1], "tag": "Sync" })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (status, created) = lan_req(
            app.clone(),
            Some("sync-token"),
            "POST",
            "/api/playlists",
            Some(json!({ "name": "Sync List" })),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let created_id = created["playlistId"].as_i64().unwrap();
        let (status, _) = lan_req(
            app.clone(),
            Some("sync-token"),
            "POST",
            "/api/playlists/100/tracks",
            Some(json!({ "trackIds": [2] })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = lan_req(
            app.clone(),
            Some("sync-token"),
            "DELETE",
            "/api/playlists/100/tracks/1",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (status, _) = lan_req(
            app.clone(),
            Some("sync-token"),
            "PATCH",
            "/api/playlists/100",
            Some(json!({ "name": "Renamed by sync" })),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (status, playlist) = req(app.clone(), "GET", "/api/playlists/100", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(playlist["name"], "Renamed by sync");
        let (status, _) = lan_req(
            app.clone(),
            Some("sync-token"),
            "PUT",
            "/api/playlists/100/tracks",
            Some(json!({ "trackIds": [3, 2] })),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (_, tracks) = req(app.clone(), "GET", "/api/playlists/100/tracks", None).await;
        let track_ids: Vec<i64> = tracks
            .as_array()
            .unwrap()
            .iter()
            .map(|track| track["trackId"].as_i64().unwrap())
            .collect();
        assert_eq!(track_ids, vec![3, 2]);
        let (status, _) = lan_req(
            app.clone(),
            Some("sync-token"),
            "DELETE",
            &format!("/api/playlists/{created_id}"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (status, _) = req(
            app.clone(),
            "GET",
            &format!("/api/playlists/{created_id}"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        // 有効トークンが存在する状態で未提示なら従来どおり 401。
        let (status, _) = lan_req(app.clone(), None, "GET", "/api/health", None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let (status, _) = lan_req(
            app.clone(),
            None,
            "PATCH",
            "/api/tracks/1",
            Some(json!({ "genre": "No token" })),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);

        // ループバックは役割・トークンに関係なく従来どおり書き込み可能。
        let (status, _) = req(
            app,
            "PATCH",
            "/api/tracks/1",
            Some(json!({ "genre": "Loopback" })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
    }

    /// 有効トークン集合が空なら、LAN からのデータアクセスは 403 (FORBIDDEN)。
    #[tokio::test]
    async fn case_lan_auth_empty_set_is_forbidden() {
        use axum::extract::ConnectInfo;

        let (_dir, app) = setup(); // setup は空集合の ValidTokens を使う。
        let lan_ip = SocketAddr::from(([10, 0, 0, 2], 40000));
        let mut req = Request::builder()
            .method("GET")
            .uri("/api/health")
            .header("X-API-Token", "anything")
            .body(Body::empty())
            .unwrap();
        req.extensions_mut().insert(ConnectInfo(lan_ip));
        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn federation_upload_lands_is_idempotent_and_validates_requests() {
        let (dir, app) = setup();
        let library_root = dir.path().join("master-library");
        let db = crate::db::Database::open(dir.path()).unwrap();
        db.set_state("library_root", &library_root.to_string_lossy())
            .unwrap();
        db.set_state("organize_enabled", "1").unwrap();
        drop(db);

        let pid = "AAAABBBBCCCCDDDD";
        let audio = b"fLaC-slave-audio";
        let (status, ready) = req(
            app.clone(),
            "POST",
            "/api/tracks/upload",
            Some(upload_metadata(pid, audio.len() as u64)),
        )
        .await;
        assert_eq!(status, StatusCode::ACCEPTED);
        assert_eq!(ready["uploadId"], pid);
        let (status, track) = raw_req(
            app.clone(),
            "PUT",
            &format!("/api/tracks/upload/{pid}"),
            audio,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(track["persistentId"], pid);
        assert_eq!(track["name"], "Slave Song");
        assert_eq!(track["albumArtist"], "Slave Album Artist");
        assert_eq!(track["comments"], "uploaded");
        assert_eq!(track["rating"], 80);
        let landed = std::path::PathBuf::from(track["locationPath"].as_str().unwrap());
        assert!(landed.starts_with(&library_root));
        assert_eq!(std::fs::read(&landed).unwrap(), audio);

        // 同じ PID の metadata retry は既存 DTO を返し、既存ファイルを変更しない。
        let mut changed = upload_metadata(pid, audio.len() as u64);
        changed["name"] = json!("Must Not Replace");
        let (status, existing) =
            req(app.clone(), "POST", "/api/tracks/upload", Some(changed)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(existing["name"], "Slave Song");
        assert_eq!(std::fs::read(&landed).unwrap(), audio);

        // DB 行だけ残って実ファイルが消えた場合は、同じ track_id のまま修復する。
        let original_track_id = track["trackId"].as_i64().unwrap();
        std::fs::remove_file(&landed).unwrap();
        let (status, ready) = req(
            app.clone(),
            "POST",
            "/api/tracks/upload",
            Some(upload_metadata(pid, audio.len() as u64)),
        )
        .await;
        assert_eq!(status, StatusCode::ACCEPTED);
        assert_eq!(ready["uploadId"], pid);
        let (status, repaired) = raw_req(
            app.clone(),
            "PUT",
            &format!("/api/tracks/upload/{pid}"),
            audio,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(repaired["trackId"], original_track_id);
        let repaired_path = std::path::PathBuf::from(repaired["locationPath"].as_str().unwrap());
        assert!(repaired_path.starts_with(&library_root));
        assert_eq!(std::fs::read(&repaired_path).unwrap(), audio);

        // dot-only の remote artist/album/title は root 内の安全な要素へ置換される。
        for (dot_pid, artist) in [("AAAABBBBCCCC0001", "."), ("AAAABBBBCCCC0002", "..")] {
            let mut dot_metadata = upload_metadata(dot_pid, audio.len() as u64);
            dot_metadata["name"] = json!("..");
            dot_metadata["artist"] = json!(artist);
            dot_metadata["albumArtist"] = Value::Null;
            dot_metadata["album"] = json!("..");
            let (status, _) = req(
                app.clone(),
                "POST",
                "/api/tracks/upload",
                Some(dot_metadata),
            )
            .await;
            assert_eq!(status, StatusCode::ACCEPTED);
            let (status, dot_track) = raw_req(
                app.clone(),
                "PUT",
                &format!("/api/tracks/upload/{dot_pid}"),
                audio,
            )
            .await;
            assert_eq!(status, StatusCode::CREATED);
            let dot_path = std::path::PathBuf::from(dot_track["locationPath"].as_str().unwrap());
            assert!(dot_path
                .canonicalize()
                .unwrap()
                .starts_with(library_root.canonicalize().unwrap()));
            assert_eq!(
                dot_path
                    .parent()
                    .unwrap()
                    .file_name()
                    .unwrap()
                    .to_string_lossy(),
                "_"
            );
            assert_eq!(
                dot_path
                    .parent()
                    .unwrap()
                    .parent()
                    .unwrap()
                    .file_name()
                    .unwrap()
                    .to_string_lossy(),
                "_"
            );
        }

        let (status, _) = req(
            app.clone(),
            "POST",
            "/api/tracks/upload",
            Some(upload_metadata("not-a-pid", 1)),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        let mismatch_pid = "AAAABBBBCCCCEEEE";
        let (status, _) = req(
            app.clone(),
            "POST",
            "/api/tracks/upload",
            Some(upload_metadata(mismatch_pid, 99)),
        )
        .await;
        assert_eq!(status, StatusCode::ACCEPTED);
        let (status, _) = raw_req(
            app,
            "PUT",
            &format!("/api/tracks/upload/{mismatch_pid}"),
            b"short",
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(!library_root
            .join("Slave Album Artist/Slave Album/03 Slave Song (2).flac")
            .exists());
        let db = crate::db::Database::open(dir.path()).unwrap();
        assert!(db
            .get_tracks_by_persistent_ids(&[mismatch_pid.to_string()])
            .unwrap()
            .is_empty());
    }

    /// 送り元がファイルから読んだキーは、正規形にして新しい曲へ入れる。項目が無い旧版のクライアントと、Camelot と
    /// して読めない値は、キー無しで受け付ける。
    #[tokio::test]
    async fn federation_upload_stores_the_file_key() {
        let (_dir, app) = setup();
        let audio = b"fLaC-slave-audio";
        for (pid, sent, stored) in [
            ("AAAABBBBCCCC0001", Some("5A"), json!("5A")),
            ("AAAABBBBCCCC0002", Some("05a"), json!("5A")),
            ("AAAABBBBCCCC0003", Some("8A/9A"), Value::Null),
            ("AAAABBBBCCCC0004", None, Value::Null),
        ] {
            let mut metadata = upload_metadata(pid, audio.len() as u64);
            if let Some(key) = sent {
                metadata["keyCamelotFile"] = json!(key);
            }
            let (status, _) = req(app.clone(), "POST", "/api/tracks/upload", Some(metadata)).await;
            assert_eq!(status, StatusCode::ACCEPTED);
            let uri = format!("/api/tracks/upload/{pid}");
            let (status, track) = raw_req(app.clone(), "PUT", &uri, audio).await;
            assert_eq!(status, StatusCode::CREATED);
            assert_eq!(track["keyCamelotFile"], stored, "{sent:?}");
        }
    }

    /// persistent_id は送り出した端末の中でしか一意でないため、母艦の別の曲を
    /// 乗っ取らないようメタデータ照合で弾く。真の修復（同じ曲・母艦のファイル欠損）は通す。
    #[tokio::test]
    async fn federation_upload_rejects_persistent_id_collisions() {
        let (dir, app) = setup();
        let library_root = dir.path().join("master-library");
        let db = crate::db::Database::open(dir.path()).unwrap();
        db.set_state("library_root", &library_root.to_string_lossy())
            .unwrap();
        db.set_state("organize_enabled", "1").unwrap();
        drop(db);

        let pid = "AAAABBBBCCCC1234";
        let audio = b"fLaC-original-audio";
        let (status, _) = req(
            app.clone(),
            "POST",
            "/api/tracks/upload",
            Some(upload_metadata(pid, audio.len() as u64)),
        )
        .await;
        assert_eq!(status, StatusCode::ACCEPTED);
        let (status, track) = raw_req(
            app.clone(),
            "PUT",
            &format!("/api/tracks/upload/{pid}"),
            audio,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let landed = std::path::PathBuf::from(track["locationPath"].as_str().unwrap());
        let track_id = track["trackId"].as_i64().unwrap();
        // 公開できた metadata は残さない。
        assert!(!dir
            .path()
            .join(".sync-uploads")
            .join(format!("{pid}.json"))
            .exists());

        // 同じ PID・別メタデータ・別サイズは、母艦の実体を触らずに 409 で拒否する。
        let mut colliding = upload_metadata(pid, (audio.len() + 7) as u64);
        colliding["name"] = json!("Someone Else Song");
        colliding["artist"] = json!("Someone Else");
        let (status, _) = req(app.clone(), "POST", "/api/tracks/upload", Some(colliding)).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(std::fs::read(&landed).unwrap(), audio);

        // 同じ曲なら、母艦のファイルが消えていても修復できる。
        std::fs::remove_file(&landed).unwrap();
        let (status, _) = req(
            app.clone(),
            "POST",
            "/api/tracks/upload",
            Some(upload_metadata(pid, audio.len() as u64)),
        )
        .await;
        assert_eq!(status, StatusCode::ACCEPTED);
        // 受理後に母艦側が別の曲へ書き換わっていたら、着地させずに拒否する。
        let (status, _) = req(
            app.clone(),
            "PATCH",
            &format!("/api/tracks/{track_id}"),
            Some(json!({ "name": "Rewritten", "artist": "Rewritten Artist" })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = raw_req(
            app.clone(),
            "PUT",
            &format!("/api/tracks/upload/{pid}"),
            audio,
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        let db = crate::db::Database::open(dir.path()).unwrap();
        assert_eq!(
            db.get_track_by_track_id(track_id)
                .unwrap()
                .unwrap()
                .location_path
                .as_deref(),
            landed.to_str()
        );
        assert!(!landed.exists());
        drop(db);

        // 名前を戻せば同じ track_id のまま修復が成立する。
        let (status, _) = req(
            app.clone(),
            "PATCH",
            &format!("/api/tracks/{track_id}"),
            Some(json!({ "name": "Slave Song", "artist": "Slave Artist" })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (status, repaired) = raw_req(
            app.clone(),
            "PUT",
            &format!("/api/tracks/upload/{pid}"),
            audio,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(repaired["trackId"], track_id);
        assert_eq!(
            std::fs::read(repaired["locationPath"].as_str().unwrap()).unwrap(),
            audio
        );
        assert!(!dir
            .path()
            .join(".sync-uploads")
            .join(format!("{pid}.json"))
            .exists());
    }

    /// 十分に古い staging の `.part` と孤児 metadata だけを掃除する。
    #[tokio::test]
    async fn upload_artifact_gc_removes_only_stale_leftovers() {
        let dir = tempfile::tempdir().unwrap();
        let organize_root = dir.path().join("library");
        let pending = dir.path().join(".sync-uploads");
        let staging = organize_root.join(".sync-upload-staging");
        std::fs::create_dir_all(&pending).unwrap();
        std::fs::create_dir_all(&staging).unwrap();
        let stale = pending.join("AAAABBBBCCCCDDDD.json");
        let fresh = pending.join("EEEEFFFF00001111.json");
        let stale_part = staging.join(".crateforge-upload-dead.part");
        let fresh_part = staging.join(".crateforge-upload-live.part");
        for path in [&stale, &fresh, &stale_part, &fresh_part] {
            std::fs::write(path, b"{}").unwrap();
        }
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(48 * 60 * 60);
        for path in [&stale, &stale_part] {
            std::fs::OpenOptions::new()
                .write(true)
                .open(path)
                .unwrap()
                .set_times(std::fs::FileTimes::new().set_modified(old))
                .unwrap();
        }

        handlers::gc_upload_artifacts(dir.path(), Some(&organize_root));

        assert!(!stale.exists());
        assert!(!stale_part.exists());
        assert!(fresh.exists());
        assert!(fresh_part.exists());
    }

    #[tokio::test]
    async fn federation_upload_is_sync_role_only() {
        let dir = tempfile::tempdir().unwrap();
        let tokens = crate::devices::ValidTokens::default();
        tokens.insert("remote-token".to_string());
        tokens.insert_with_role("sync-token".to_string(), crate::devices::DeviceRole::Sync);
        let app = router(ApiState {
            ctx: crate::app_ctx::AppCtx::for_test(dir.path()),
            library_coalescer: Default::default(),
            analyzer: None,
            now_playing: None,
            desktop: None,
            tokens,
            pairings: crate::pairing::PairingRegistry::default(),
            cast_tickets: Default::default(),
            held_changes: Default::default(),
            shutdown: Default::default(),
        });
        let body = Some(upload_metadata("1111222233334444", 1));
        let (status, _) = lan_req(
            app.clone(),
            Some("remote-token"),
            "POST",
            "/api/tracks/upload",
            body.clone(),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _) =
            lan_req(app, Some("sync-token"), "POST", "/api/tracks/upload", body).await;
        assert_eq!(status, StatusCode::ACCEPTED);
    }

    #[tokio::test]
    async fn federation_analysis_upload_applies_version_rules_per_item() {
        let (dir, app) = setup();
        let db = crate::db::Database::open(dir.path()).unwrap();
        db.conn
            .execute(
                "UPDATE track_analysis SET version=3 WHERE persistent_id='0000000000000002'",
                [],
            )
            .unwrap();
        db.conn
            .execute(
                "INSERT INTO track_analysis (persistent_id, track_id, version, analyzed_at, bpm)
                 VALUES ('0000000000000004', 4, 1, '2025-01-01T00:00:00Z', 90.0)",
                [],
            )
            .unwrap();
        drop(db);
        let row = |pid: &str, version: i64, bpm: f64| {
            json!({
                "persistentId": pid,
                "version": version,
                "analyzedAt": "2026-07-22T00:00:00Z",
                "bpm": bpm,
                "keyCamelot": "8A",
                "keyName": "A minor",
                "energy": 0.75,
                "loudnessLufs": -9.0,
                "replaygainDb": -5.0,
                "vector": [0.1, 0.2],
                "peaks": [0.25, 0.75]
            })
        };
        let (status, results) = req(
            app,
            "POST",
            "/api/analysis",
            Some(json!([
                row("0000000000000001", 2, 130.0),
                row("0000000000000002", 2, 131.0),
                row("0000000000000003", 1, 132.0),
                row("FFFFFFFFFFFFFFFF", 2, 133.0),
                row("0000000000000004", 2, 134.0)
            ])),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(results[0]["status"], "upserted");
        assert_eq!(results[1]["status"], "skipped");
        assert_eq!(results[2]["status"], "rejected");
        assert_eq!(results[3]["status"], "rejected");
        assert_eq!(results[4]["status"], "upserted");
        let db = crate::db::Database::open(dir.path()).unwrap();
        assert_eq!(db.get_analysis(1).unwrap().unwrap().bpm, Some(130.0));
        assert_eq!(db.get_analysis(2).unwrap().unwrap().version, 3);
        assert!(db.get_analysis(3).unwrap().is_none());
        assert_eq!(db.get_analysis(4).unwrap().unwrap().bpm, Some(134.0));
    }

    #[tokio::test]
    async fn federation_analysis_equal_version_requires_strictly_newer_timestamp() {
        let (dir, app) = setup();
        let row = |analyzed_at: &str, bpm: f64| {
            json!({
                "persistentId": "0000000000000001",
                "version": 2,
                "analyzedAt": analyzed_at,
                "bpm": bpm,
                "keyCamelot": "8A",
                "keyName": "A minor",
                "energy": 0.75,
                "loudnessLufs": -9.0,
                "replaygainDb": -5.0,
                "vector": [0.1, 0.2],
                "peaks": [0.25, 0.75]
            })
        };
        let (status, results) = req(
            app,
            "POST",
            "/api/analysis",
            Some(json!([
                row("2025-12-31T23:59:59Z", 120.0),
                row("2026-01-01T00:00:00Z", 121.0),
                row("not-a-timestamp", 122.0),
                row("2026-01-01T00:00:00.001Z", 130.0),
                row("2026-01-01T00:00:00.001Z", 131.0)
            ])),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(results[0]["status"], "skipped");
        assert_eq!(results[1]["status"], "skipped");
        assert_eq!(results[2]["status"], "skipped");
        assert_eq!(results[3]["status"], "upserted");
        assert_eq!(results[4]["status"], "skipped");
        let db = crate::db::Database::open(dir.path()).unwrap();
        let analysis = db.get_analysis(1).unwrap().unwrap();
        assert_eq!(analysis.analyzed_at, "2026-01-01T00:00:00.001Z");
        assert_eq!(analysis.bpm, Some(130.0));
    }

    // ===== 解析キュー投入 / 進捗 =====

    /// 解析ワーカを持たない ApiState (API 単体起動) では投入先が無いので 503。
    /// 静的ルート `/api/tracks/analyze` が `/api/tracks/{trackId}` に吸われないことも兼ねて確認する。
    #[tokio::test]
    async fn case_analyze_tracks_without_app_is_503() {
        let (_dir, app) = setup();
        let (status, body) = req(
            app,
            "POST",
            "/api/tracks/analyze",
            Some(json!({ "trackIds": [3, 4], "force": false })),
        )
        .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert!(body["error"].as_str().unwrap().contains("analyzer"));
    }

    /// ボディ検証 (空 / 上限超過) はワーカ有無より先に 400 を返す。
    #[tokio::test]
    async fn case_analyze_tracks_validates_body_before_503() {
        let (_dir, app) = setup();
        let (status, body) = req(
            app.clone(),
            "POST",
            "/api/tracks/analyze",
            Some(json!({ "trackIds": [] })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["error"], "trackIds is empty");

        let too_many: Vec<i64> = (1..=(handlers::ANALYZE_MAX_IDS as i64 + 1)).collect();
        let (status, _) = req(
            app.clone(),
            "POST",
            "/api/tracks/analyze",
            Some(json!({ "trackIds": too_many })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        // 重複は排除してから上限判定する (同じ ID を大量に並べても 400 にならない)。
        let dup = vec![3i64; handlers::ANALYZE_MAX_IDS + 1];
        let (status, _) = req(
            app,
            "POST",
            "/api/tracks/analyze",
            Some(json!({ "trackIds": dup })),
        )
        .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    }

    /// 振り分け: 不明 / 解析済み / ファイル無し / 投入対象。force で解析済みも投入対象になる。
    #[test]
    fn case_plan_analysis_partitions_ids() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::Database::open(dir.path()).unwrap();
        seed(&db);
        let audio = dir.path().join("a.mp3");
        std::fs::write(&audio, b"x").unwrap();
        // track 1 (解析済み) と 3 (未解析) だけ実ファイルあり。4・5 はパス無し。
        for tid in [1, 3] {
            db.conn
                .execute(
                    "UPDATE tracks SET location_path = ?1 WHERE track_id = ?2",
                    rusqlite::params![audio.to_string_lossy(), tid],
                )
                .unwrap();
        }

        let plan = handlers::plan_analysis(&db, &[999, 1, 2, 3, 4], false).unwrap();
        assert_eq!(plan.queue, vec![3]);
        assert_eq!(plan.already_analyzed, 2);
        assert_eq!(plan.missing_file, vec![4]);
        assert_eq!(plan.unknown, vec![999]);

        let forced = handlers::plan_analysis(&db, &[1, 2, 3], true).unwrap();
        assert_eq!(forced.queue, vec![1, 3]);
        assert_eq!(forced.already_analyzed, 0);
        assert_eq!(forced.missing_file, vec![2]);
    }

    /// `GET /api/analysis/status` は get_analysis_status と同じ DB 集計を返す。
    /// 旧バージョンの解析は未解析扱い、ファイル欠落曲は母数から外れる。解析ワーカを持たないので pending は null。
    #[tokio::test]
    async fn case_analysis_status_counts_current_version() {
        let (dir, app) = setup();
        let (status, body) = req(app.clone(), "GET", "/api/analysis/status", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["analyzed"], 2);
        assert_eq!(body["total"], 5);
        assert!(body["pending"].is_null());

        let db = crate::db::Database::open(dir.path()).unwrap();
        insert_analysis(&db, 3, 120.0, "1A", 0.5, "[0.5, 0.5]");
        db.conn
            .execute(
                "UPDATE track_analysis SET version = 1 WHERE track_id = 2",
                [],
            )
            .unwrap();
        db.conn
            .execute("UPDATE tracks SET file_exists = 0 WHERE track_id = 5", [])
            .unwrap();
        let (status, body) = req(app, "GET", "/api/analysis/status", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["analyzed"], 2, "track 1, 3 (track 2 は旧バージョン)");
        assert_eq!(body["total"], 4);
    }

    /// 解析投入は LAN の書き込み許可リスト外 (remote / sync とも 403)。進捗の GET は読める。
    #[tokio::test]
    async fn case_analyze_tracks_forbidden_from_lan() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::Database::open(dir.path()).unwrap();
        seed(&db);
        let tokens = crate::devices::ValidTokens::default();
        tokens.insert("remote-token".into());
        tokens.insert_with_role("sync-token".into(), crate::devices::DeviceRole::Sync);
        let app = router(ApiState {
            ctx: crate::app_ctx::AppCtx::for_test(dir.path()),
            library_coalescer: Default::default(),
            analyzer: None,
            now_playing: None,
            desktop: None,
            tokens,
            pairings: crate::pairing::PairingRegistry::default(),
            cast_tickets: Default::default(),
            held_changes: Default::default(),
            shutdown: Default::default(),
        });

        for token in ["remote-token", "sync-token"] {
            let (status, _) = lan_req(
                app.clone(),
                Some(token),
                "POST",
                "/api/tracks/analyze",
                Some(json!({ "trackIds": [3] })),
            )
            .await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{token}");
        }

        let (status, body) = lan_req(
            app,
            Some("remote-token"),
            "GET",
            "/api/analysis/status",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["analyzed"], 2);
    }

    /// Cast 用 Media Ticket: LAN トークン無しで GET/HEAD/Range が通るが、
    /// チケット検証は必須で、他の API への権限にはならない。
    #[tokio::test]
    async fn cast_media_ticket_scoped_access() {
        use axum::extract::ConnectInfo;
        use std::time::{Duration, Instant};

        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::Database::open(dir.path()).unwrap();
        seed(&db);
        let audio: Vec<u8> = (0..1000u32).map(|i| (i % 251) as u8).collect();
        let mp3 = dir.path().join("song.mp3");
        let flac = dir.path().join("song.flac");
        std::fs::write(&mp3, &audio).unwrap();
        std::fs::write(&flac, b"fLaC").unwrap();
        for (id, p) in [(1, &mp3), (2, &flac)] {
            db.conn
                .execute(
                    "UPDATE tracks SET location_path = ?1 WHERE track_id = ?2",
                    rusqlite::params![p.to_string_lossy(), id],
                )
                .unwrap();
        }
        let tokens = crate::devices::ValidTokens::default();
        tokens.insert("remote-token".into());
        let tickets = crate::cast::media_ticket::MediaTickets::default();
        let app = router(ApiState {
            ctx: crate::app_ctx::AppCtx::for_test(dir.path()),
            library_coalescer: Default::default(),
            analyzer: None,
            now_playing: None,
            desktop: None,
            tokens,
            pairings: crate::pairing::PairingRegistry::default(),
            cast_tickets: tickets.clone(),
            held_changes: Default::default(),
            shutdown: Default::default(),
        });

        async fn send(
            app: &Router,
            method: &str,
            uri: &str,
            range: Option<&str>,
        ) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
            let mut b = Request::builder().method(method).uri(uri);
            if let Some(r) = range {
                b = b.header("Range", r);
            }
            let mut req = b.body(Body::empty()).unwrap();
            req.extensions_mut()
                .insert(ConnectInfo(SocketAddr::from(([192, 168, 1, 77], 40000))));
            let resp = app.clone().oneshot(req).await.unwrap();
            let status = resp.status();
            let headers = resp.headers().clone();
            let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
                .await
                .unwrap()
                .to_vec();
            (status, headers, body)
        }

        let t1 = tickets.issue(1, 1, 200_000);
        let uri = format!("/api/cast/media/{t1}");

        // 1. GET: トークン無しで原本を返す。
        let (status, headers, body) = send(&app, "GET", &uri, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, audio);
        assert_eq!(headers["content-type"], "audio/mpeg");
        assert_eq!(headers["access-control-allow-origin"], "*");
        assert_eq!(headers["accept-ranges"], "bytes");

        // 2. HEAD: 本文なし・長さだけ。
        let (status, headers, body) = send(&app, "HEAD", &uri, None).await;
        assert_eq!(status, StatusCode::OK);
        assert!(body.is_empty());
        assert_eq!(headers["content-length"], "1000");

        // 3. Range → 206 + Content-Range。チケットは消費されない。
        let (status, headers, body) = send(&app, "GET", &uri, Some("bytes=10-19")).await;
        assert_eq!(status, StatusCode::PARTIAL_CONTENT);
        assert_eq!(headers["content-range"], "bytes 10-19/1000");
        assert_eq!(body, &audio[10..20]);

        // 4. 未知・不正形式・失効・期限切れはすべて 404 (区別しない)。
        let unknown = format!("/api/cast/media/{}", "0".repeat(64));
        assert_eq!(
            send(&app, "GET", &unknown, None).await.0,
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            send(&app, "GET", "/api/cast/media/not-a-ticket", None)
                .await
                .0,
            StatusCode::NOT_FOUND
        );
        let revoked = tickets.issue(1, 2, 200_000);
        tickets.revoke(&revoked);
        assert_eq!(
            send(&app, "GET", &format!("/api/cast/media/{revoked}"), None)
                .await
                .0,
            StatusCode::NOT_FOUND
        );
        if let Some(past) = Instant::now().checked_sub(Duration::from_secs(4 * 3600)) {
            let expired = tickets.issue_at(1, 3, 60_000, past);
            assert_eq!(
                send(&app, "GET", &format!("/api/cast/media/{expired}"), None)
                    .await
                    .0,
                StatusCode::NOT_FOUND
            );
        }

        // 5. チケットは発行された曲にしか効かない: 曲 2 (FLAC) は未対応形式、曲 3 はファイル無し。
        let t2 = tickets.issue(2, 1, 0);
        assert_eq!(
            send(&app, "GET", &format!("/api/cast/media/{t2}"), None)
                .await
                .0,
            StatusCode::UNSUPPORTED_MEDIA_TYPE
        );
        let t3 = tickets.issue(3, 1, 0);
        assert_eq!(
            send(&app, "GET", &format!("/api/cast/media/{t3}"), None)
                .await
                .0,
            StatusCode::NOT_FOUND
        );

        // 6. GET/HEAD 以外はトークン検証へ回り、拒否される。
        let (status, _, _) = send(&app, "POST", &uri, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let (status, _, _) = send(&app, "DELETE", &uri, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);

        // 7. チケットは他 API の認証にならない。
        assert_eq!(
            send(&app, "GET", "/api/tracks", None).await.0,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            send(&app, "GET", &format!("/api/tracks?token={t1}"), None)
                .await
                .0,
            StatusCode::UNAUTHORIZED
        );
        // 空チケットはどのルートにも一致しない (認証を素通りする経路にはならない)。
        assert_eq!(
            send(&app, "GET", "/api/cast/media/", None).await.0,
            StatusCode::NOT_FOUND
        );

        // 8. 通常の LAN トークン認証は従来どおり。
        let (status, _) = lan_req(
            app.clone(),
            Some("remote-token"),
            "GET",
            "/api/health",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
    }

    // ===== Round 1 (#B1/#B2/#B3/#B4/#B5/#B10) =====

    /// #B1: stream のクエリ真偽値は 1/0/true/false を受ける (旧モバイルは native=1 を送っていた)。
    /// クエリ文字列 → StreamQuery のデシリアライズ契約を固定する。
    #[test]
    fn stream_query_accepts_lenient_bools() {
        use axum::extract::Query;
        use handlers::StreamQuery;
        let parse = |q: &str| -> Result<StreamQuery, String> {
            let uri: axum::http::Uri = format!("/api/tracks/1/stream?{q}").parse().unwrap();
            Query::<StreamQuery>::try_from_uri(&uri)
                .map(|Query(v)| v)
                .map_err(|e| e.to_string())
        };
        for (q, native, original) in [
            ("native=1", Some(true), None),
            ("native=0", Some(false), None),
            ("native=true", Some(true), None),
            ("native=false", Some(false), None),
            ("native=TRUE&original=1", Some(true), Some(true)),
            ("original=1&native=1&token=abc", Some(true), Some(true)),
            ("original=0", None, Some(false)),
            ("native=", None, None),
            ("fmt=aac&br=192", None, None),
            ("", None, None),
        ] {
            let parsed = parse(q).unwrap_or_else(|e| panic!("{q}: {e}"));
            assert_eq!(parsed.native, native, "{q}");
            assert_eq!(parsed.original, original, "{q}");
        }
        assert!(parse("native=maybe").is_err());
        assert!(parse("original=2").is_err());
    }

    /// #B1: ルーター経由でも native=1 / original=1 は 400 にならない (曲にファイルが無いので 404)。
    #[tokio::test]
    async fn stream_route_accepts_numeric_bool_query() {
        let (_dir, app) = setup();
        for q in [
            "native=1",
            "original=1&native=1",
            "native=true",
            "original=false",
        ] {
            let (status, _) = req(
                app.clone(),
                "GET",
                &format!("/api/tracks/1/stream?{q}"),
                None,
            )
            .await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{q}");
        }
        let (status, _) = req(app, "GET", "/api/tracks/1/stream?native=maybe", None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    /// #B1: 他の真偽値クエリ (analyzed / keyCompatible) も 1/0 を受ける。
    #[tokio::test]
    async fn tracks_query_accepts_numeric_bool() {
        let (_dir, app) = setup();
        let (status, body) = req(app.clone(), "GET", "/api/tracks?analyzed=1", None).await;
        assert_eq!(status, StatusCode::OK);
        let mut ids: Vec<i64> = body
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["trackId"].as_i64().unwrap())
            .collect();
        ids.sort();
        assert_eq!(ids, vec![1, 2]);
        let (status, body) = req(app.clone(), "GET", "/api/tracks?analyzed=0", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body.as_array().unwrap().len(), 3);
        let (status, _) = req(app, "GET", "/api/tracks/1/similar?keyCompatible=1", None).await;
        assert_eq!(status, StatusCode::OK);
    }

    /// #B2: by-ids は有効トークン付き LAN から読める (入力順で返す)。トークン無しは 401。
    #[tokio::test]
    async fn by_ids_allowed_from_lan_with_token() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::Database::open(dir.path()).unwrap();
        seed(&db);
        let tokens = crate::devices::ValidTokens::default();
        tokens.insert("remote-token".into());
        let app = router(ApiState {
            ctx: crate::app_ctx::AppCtx::for_test(dir.path()),
            library_coalescer: Default::default(),
            analyzer: None,
            now_playing: None,
            desktop: None,
            tokens,
            pairings: crate::pairing::PairingRegistry::default(),
            cast_tickets: Default::default(),
            held_changes: Default::default(),
            shutdown: Default::default(),
        });
        let (status, body) = lan_req(
            app.clone(),
            Some("remote-token"),
            "POST",
            "/api/tracks/by-ids",
            Some(json!({ "trackIds": [3, 1] })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let ids: Vec<i64> = body
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["trackId"].as_i64().unwrap())
            .collect();
        assert_eq!(ids, vec![3, 1]);

        let (status, _) = lan_req(
            app,
            None,
            "POST",
            "/api/tracks/by-ids",
            Some(json!({ "trackIds": [1] })),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }

    /// #B3: 停止後の resume はキューの現在位置 (無ければ先頭) から再生し直す。
    #[cfg(feature = "desktop")]
    #[test]
    fn resume_after_stop_plays_from_queue_position() {
        use remote::{plan_resume, ResumePlan};
        // 一時停止中 (曲が読み込まれている) は通常の resume。
        assert_eq!(plan_resume(Some(42), Some(1), 3), ResumePlan::Resume);
        // 停止中 (曲なし) はキュー位置から再生。
        assert_eq!(plan_resume(None, Some(1), 3), ResumePlan::PlayQueueAt(1));
        // 位置が無ければ先頭から。
        assert_eq!(plan_resume(None, None, 3), ResumePlan::PlayQueueAt(0));
        // キュー縮小で位置が範囲外なら先頭へ。
        assert_eq!(plan_resume(None, Some(5), 3), ResumePlan::PlayQueueAt(0));
        // キューが空なら何もしない。
        assert_eq!(plan_resume(None, None, 0), ResumePlan::Nothing);
    }

    /// #B3: play-at は /api/remote 配下なので LAN からトークン付きで認証を通る
    /// (テストの ApiState はデスクトップのサービスを持たないので 503 = ハンドラまで到達。
    /// 以前は「no app handle」の 500 だった。本番は常にサービスを持つので本番の挙動は変わらない、#88)。
    /// トークン無しは 401、壊れたボディは 4xx。
    #[tokio::test]
    async fn play_at_route_is_remote_allowed() {
        let dir = tempfile::tempdir().unwrap();
        let tokens = crate::devices::ValidTokens::default();
        tokens.insert("remote-token".into());
        let app = router(ApiState {
            ctx: crate::app_ctx::AppCtx::for_test(dir.path()),
            library_coalescer: Default::default(),
            analyzer: None,
            now_playing: None,
            desktop: None,
            tokens,
            pairings: crate::pairing::PairingRegistry::default(),
            cast_tickets: Default::default(),
            held_changes: Default::default(),
            shutdown: Default::default(),
        });
        let (status, _) = lan_req(
            app.clone(),
            Some("remote-token"),
            "POST",
            "/api/remote/play-at",
            Some(json!({ "index": 1 })),
        )
        .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        let (status, _) = lan_req(
            app.clone(),
            None,
            "POST",
            "/api/remote/play-at",
            Some(json!({ "index": 1 })),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let (status, _) = lan_req(
            app.clone(),
            Some("remote-token"),
            "POST",
            "/api/remote/play-at",
            Some(json!({ "index": -1 })),
        )
        .await;
        // デスクトップ版はボディを先に検証する (4xx)。サーバー専用ビルドの 503 スタブはボディを読まない。
        #[cfg(feature = "desktop")]
        assert!(status.is_client_error(), "{status}");
        #[cfg(not(feature = "desktop"))]
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        // set-queue の play フラグは省略可 (後方互換) かつ受理される。
        let (status, _) = lan_req(
            app,
            Some("remote-token"),
            "POST",
            "/api/remote/set-queue",
            Some(json!({ "trackIds": [1, 2], "startIndex": 1, "play": true })),
        )
        .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    }

    /// #B4: プレイリスト一覧・単体のスマートプレイリストの trackCount はライブ評価の件数。
    #[tokio::test]
    async fn smart_playlist_track_count_in_list() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::Database::open(dir.path()).unwrap();
        seed(&db);
        // genre に "house" を含む曲 = 1 (House) と 3 (DeepHouse)。
        let criteria: crate::models::SmartCriteria = serde_json::from_value(json!({
            "matchAll": true,
            "rules": [{ "field": "genre", "op": "contains", "value": "house" }],
            "limit": null,
            "sortBy": null,
        }))
        .unwrap();
        let smart = db.create_smart_playlist("Houseish", &criteria).unwrap();
        let app = router(ApiState {
            ctx: crate::app_ctx::AppCtx::for_test(dir.path()),
            library_coalescer: Default::default(),
            analyzer: None,
            now_playing: None,
            desktop: None,
            tokens: crate::devices::ValidTokens::default(),
            pairings: crate::pairing::PairingRegistry::default(),
            cast_tickets: Default::default(),
            held_changes: Default::default(),
            shutdown: Default::default(),
        });

        let (status, body) = req(app.clone(), "GET", "/api/playlists", None).await;
        assert_eq!(status, StatusCode::OK);
        let list = body.as_array().unwrap();
        let find = |id: i64| {
            list.iter()
                .find(|p| p["playlistId"].as_i64() == Some(id))
                .unwrap()
                .clone()
        };
        assert_eq!(find(smart.playlist_id)["trackCount"], 2);
        assert_eq!(find(smart.playlist_id)["isSmart"], true);
        // 通常プレイリストは従来どおり静的行数。
        assert_eq!(find(100)["trackCount"], 1);

        let (status, body) = req(
            app,
            "GET",
            &format!("/api/playlists/{}", smart.playlist_id),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["trackCount"], 2);
    }

    /// #B5: albumExact=true は album を完全一致で絞る (部分一致で別アルバムを含めない)。
    #[tokio::test]
    async fn tracks_album_exact_filter() {
        let (dir, app) = setup();
        let db = crate::db::Database::open(dir.path()).unwrap();
        db.conn
            .execute(
                "INSERT INTO tracks (track_id, persistent_id, name, artist, album, total_time_ms, file_exists)
                 VALUES (6, 'X6', 'Remix', 'Alpha', 'Dawn (Remixes)', 1000, 1)",
                [],
            )
            .unwrap();
        let ids = |body: &Value| -> Vec<i64> {
            let mut v: Vec<i64> = body
                .as_array()
                .unwrap()
                .iter()
                .map(|t| t["trackId"].as_i64().unwrap())
                .collect();
            v.sort();
            v
        };
        let (_, body) = req(app.clone(), "GET", "/api/tracks?album=Dawn", None).await;
        assert_eq!(ids(&body), vec![1, 6]);
        let (_, body) = req(
            app.clone(),
            "GET",
            "/api/tracks?album=Dawn&albumExact=true",
            None,
        )
        .await;
        assert_eq!(ids(&body), vec![1]);
        let (_, body) = req(app, "GET", "/api/tracks?album=Dawn&albumExact=1", None).await;
        assert_eq!(ids(&body), vec![1]);
    }

    /// #B10: Accept-Encoding: gzip のとき大きい JSON 応答は gzip で返り、展開すると同じ JSON。
    #[tokio::test]
    async fn json_responses_are_gzipped_when_accepted() {
        use std::io::Read;
        let (_dir, app) = setup();
        let plain = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/tracks")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert!(plain.headers().get("content-encoding").is_none());
        let plain_bytes = axum::body::to_bytes(plain.into_body(), usize::MAX)
            .await
            .unwrap();
        assert!(
            plain_bytes.len() >= GZIP_MIN_BYTES,
            "fixture should be large enough"
        );

        let gz = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/tracks")
                    .header("accept-encoding", "br;q=1.0, gzip;q=0.8")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(gz.status(), StatusCode::OK);
        assert_eq!(gz.headers()["content-encoding"], "gzip");
        let gz_bytes = axum::body::to_bytes(gz.into_body(), usize::MAX)
            .await
            .unwrap();
        let mut out = Vec::new();
        flate2::read::GzDecoder::new(&gz_bytes[..])
            .read_to_end(&mut out)
            .unwrap();
        assert_eq!(out, plain_bytes.to_vec());

        // 小さい応答 (health) は圧縮しない。
        let small = app
            .oneshot(
                Request::builder()
                    .uri("/api/health")
                    .header("accept-encoding", "gzip")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert!(small.headers().get("content-encoding").is_none());
    }

    #[test]
    fn accepts_gzip_parses_header() {
        assert!(accepts_gzip("gzip"));
        assert!(accepts_gzip("gzip, deflate, br"));
        assert!(accepts_gzip("br;q=1.0, GZIP;q=0.5"));
        assert!(accepts_gzip("*"));
        assert!(!accepts_gzip("gzip;q=0"));
        assert!(!accepts_gzip("br, deflate"));
        assert!(!accepts_gzip(""));
        assert!(!accepts_gzip("identity"));
    }

    // ===== 変換して置き換え =====

    fn ffmpeg_on_path() -> bool {
        std::process::Command::new("ffmpeg")
            .arg("-version")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    }

    /// ジョブが終わるまで GET でポーリングして最終状態を返す。
    async fn wait_convert_job(app: &Router, job_id: &str) -> Value {
        for _ in 0..600 {
            let (status, body) = req(
                app.clone(),
                "GET",
                &format!("/api/convert-replace/{job_id}"),
                None,
            )
            .await;
            assert_eq!(status, StatusCode::OK);
            if matches!(body["state"].as_str(), Some("done" | "failed")) {
                return body;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        panic!("convert-replace job did not finish");
    }

    #[tokio::test]
    async fn case_convert_replace_is_loopback_only() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::Database::open(dir.path()).unwrap();
        seed(&db);
        let tokens = crate::devices::ValidTokens::default();
        tokens.insert("remote-token".into());
        tokens.insert_with_role("sync-token".into(), crate::devices::DeviceRole::Sync);
        let app = router(ApiState {
            ctx: crate::app_ctx::AppCtx::for_test(dir.path()),
            library_coalescer: Default::default(),
            analyzer: None,
            now_playing: None,
            desktop: None,
            tokens,
            pairings: crate::pairing::PairingRegistry::default(),
            cast_tickets: Default::default(),
            held_changes: Default::default(),
            shutdown: Default::default(),
        });
        let body =
            json!({ "trackIds": [1], "format": "mp3", "bitrateKbps": 320, "original": "trash" });
        for token in [
            None,
            Some("remote-token"),
            Some("sync-token"),
            Some("bogus"),
        ] {
            let (status, _) = lan_req(
                app.clone(),
                token,
                "POST",
                "/api/convert-replace",
                Some(body.clone()),
            )
            .await;
            assert_eq!(
                status,
                StatusCode::FORBIDDEN,
                "POST from LAN with {token:?}"
            );
            let (status, _) =
                lan_req(app.clone(), token, "GET", "/api/convert-replace/abc", None).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "GET from LAN with {token:?}");
        }
        assert!(!is_loopback_only_path("/api/convert"));
        assert!(is_loopback_only_path("/api/convert-replace/x"));
    }

    #[tokio::test]
    async fn case_convert_replace_validates_input() {
        let (_dir, app) = setup();
        let (status, _) = req(
            app.clone(),
            "POST",
            "/api/convert-replace",
            Some(json!({ "trackIds": [] })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let (status, _) = req(
            app.clone(),
            "POST",
            "/api/convert-replace",
            Some(json!({ "trackIds": [1], "original": "delete" })),
        )
        .await;
        assert!(
            status.is_client_error(),
            "unknown original is rejected: {status}"
        );
        let (status, _) = req(
            app.clone(),
            "POST",
            "/api/convert-replace",
            Some(json!({ "trackIds": [1], "bitrateKbps": 9999 })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let (status, _) = req(app, "GET", "/api/convert-replace/nope", None).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn case_convert_replace_job_end_to_end() {
        if !ffmpeg_on_path() {
            crate::elog!("skip: ffmpeg not found");
            return;
        }
        let (dir, app) = setup();
        // track 6: 実ファイル (FLAC) のある曲。track 1 はファイルの場所が無い。
        let flac = dir.path().join("Music/Artist/Album/01 Song.flac");
        std::fs::create_dir_all(flac.parent().unwrap()).unwrap();
        let st = std::process::Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
            ])
            .args([
                "sine=frequency=440:duration=2:sample_rate=44100",
                "-c:a",
                "flac",
            ])
            .arg(&flac)
            .status()
            .unwrap();
        assert!(st.success());
        let db = crate::db::Database::open(dir.path()).unwrap();
        let p = flac.to_string_lossy().to_string();
        db.conn
            .execute(
                "INSERT INTO tracks (track_id, persistent_id, name, rating, total_time_ms,
                                     location_path, file_exists, codec)
                 VALUES (6, 'FFFF000000000006', 'Song', 80, 2000, ?1, 1, 'FLAC')",
                [&p],
            )
            .unwrap();
        drop(db);

        let (status, body) = req(
            app.clone(),
            "POST",
            "/api/convert-replace",
            Some(json!({ "trackIds": [6, 1, 6], "original": "replaced" })),
        )
        .await;
        assert_eq!(status, StatusCode::ACCEPTED);
        assert_eq!(body["total"], 2, "duplicate ids are collapsed");
        let job = wait_convert_job(&app, body["jobId"].as_str().unwrap()).await;
        assert_eq!(job["state"], "done");
        assert_eq!(job["counts"], json!({ "ok": 1, "skipped": 0, "failed": 1 }));
        assert_eq!(job["options"]["format"], "mp3");
        let ok = &job["results"][0];
        assert_eq!(ok["trackId"], 6);
        assert_eq!(ok["status"], "ok");
        assert_eq!(ok["sourceCodec"], "FLAC");
        assert_eq!(ok["sourceLossless"], true);
        assert_eq!(ok["warnings"], json!([]));
        assert_eq!(ok["original"]["kind"], "moved");
        let new_path = ok["newLocationPath"].as_str().unwrap().to_string();
        assert!(new_path.ends_with("01 Song.mp3"));
        assert!(!flac.exists());
        let failed = &job["results"][1];
        assert_eq!(failed["status"], "failed");
        assert_eq!(failed["reason"], "no_file");

        // 同じ曲 (id / rating) のまま、場所とコーデックだけが変わる。
        let (status, t) = req(app.clone(), "GET", "/api/tracks/6", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(t["locationPath"], json!(new_path));
        assert_eq!(t["codec"], "MP3");
        assert_eq!(t["rating"], 80);

        // もう一度 MP3 320 へ → 何もしない (skipped)。
        let (_, body) = req(
            app.clone(),
            "POST",
            "/api/convert-replace",
            Some(json!({ "trackIds": [6], "format": "mp3", "bitrateKbps": 320 })),
        )
        .await;
        let job = wait_convert_job(&app, body["jobId"].as_str().unwrap()).await;
        assert_eq!(job["results"][0]["status"], "skipped");
        assert_eq!(job["results"][0]["reason"], "already_target_format");
        assert!(std::path::Path::new(&new_path).is_file());
    }

    // ===== 取り込み API: POST /api/import/plan, POST /api/import (ループバック専用) =====

    /// タグ付きの短い WAV を作る。
    fn import_test_wav(path: &std::path::Path, title: &str, artist: &str, album: &str) {
        crate::library_match::replace::tests::write_wav(path, 12);
        crate::organizer::write_tags(
            path,
            &crate::organizer::TagWrite {
                title: Some(title),
                artist: Some(artist),
                album: Some(album),
                ..Default::default()
            },
        )
        .unwrap();
    }

    #[tokio::test]
    async fn case_import_is_loopback_only() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::Database::open(dir.path()).unwrap();
        seed(&db);
        let tokens = crate::devices::ValidTokens::default();
        tokens.insert("remote-token".into());
        tokens.insert_with_role("sync-token".into(), crate::devices::DeviceRole::Sync);
        let app = router(ApiState {
            ctx: crate::app_ctx::AppCtx::for_test(dir.path()),
            library_coalescer: Default::default(),
            analyzer: None,
            now_playing: None,
            desktop: None,
            tokens,
            pairings: crate::pairing::PairingRegistry::default(),
            cast_tickets: Default::default(),
            held_changes: Default::default(),
            shutdown: Default::default(),
        });
        let body = json!({ "paths": [dir.path().to_string_lossy()] });
        for token in [
            None,
            Some("remote-token"),
            Some("sync-token"),
            Some("bogus"),
        ] {
            for uri in ["/api/import", "/api/import/plan"] {
                let (status, _) =
                    lan_req(app.clone(), token, "POST", uri, Some(body.clone())).await;
                assert_eq!(
                    status,
                    StatusCode::FORBIDDEN,
                    "{uri} from LAN with {token:?}"
                );
            }
        }
        assert!(is_loopback_only_path("/api/import"));
        assert!(is_loopback_only_path("/api/import/plan"));
        assert!(!is_loopback_only_path("/api/imports"));
    }

    /// ループバック専用パスは、接続元がこの PC でも Host / Origin が外のものなら 403
    /// (DNS リバインディング対策)。ほかのパスは Host / Origin を見ない。
    #[tokio::test]
    async fn case_loopback_only_paths_reject_foreign_host_and_origin() {
        let (dir, app) = setup();
        let body = json!({ "paths": [dir.path().to_string_lossy()] });
        let post = |headers: Vec<(&'static str, &'static str)>, uri: &'static str| {
            let (app, body) = (app.clone(), body.clone());
            async move {
                req_with_headers(app, "POST", uri, &headers, Some(body))
                    .await
                    .0
            }
        };
        for uri in ["/api/import/plan", "/api/import"] {
            // 外の名前の Host (リバインディング) / 外のオリジンは拒否。
            for headers in [
                vec![("host", "evil.example:8080")],
                vec![("host", "evil.example")],
                vec![("host", "192.168.1.10:8080")],
                vec![("host", "127.0.0.1.evil.example")],
                vec![("host", "localhost.evil.example:80")],
                vec![
                    ("host", "127.0.0.1:8080"),
                    ("origin", "https://evil.example"),
                ],
                vec![("host", "localhost:8080"), ("origin", "null")],
                vec![("origin", "http://evil.example")],
            ] {
                assert_eq!(
                    post(headers.clone(), uri).await,
                    StatusCode::FORBIDDEN,
                    "{uri} {headers:?}"
                );
            }
            // この PC 自身の名前は通す (Host 無しも)。
            for headers in [
                vec![],
                vec![("host", "127.0.0.1:8080")],
                vec![("host", "127.0.0.1")],
                vec![("host", "LocalHost:8080")],
                vec![("host", "[::1]:8080")],
                vec![
                    ("host", "localhost:8080"),
                    ("origin", "http://localhost:8080"),
                ],
                vec![
                    ("host", "127.0.0.1:8080"),
                    ("origin", "http://127.0.0.1:5173"),
                ],
                vec![("host", "[::1]:8080"), ("origin", "http://[::1]:8080")],
            ] {
                assert_eq!(
                    post(headers.clone(), uri).await,
                    StatusCode::OK,
                    "{uri} {headers:?}"
                );
            }
        }
        // convert-replace も同じ (状態の取得: 無いジョブは 404、外の Host は 403)。
        let get = |headers: Vec<(&'static str, &'static str)>| {
            let app = app.clone();
            async move {
                req_with_headers(app, "GET", "/api/convert-replace/nope", &headers, None)
                    .await
                    .0
            }
        };
        assert_eq!(
            get(vec![("host", "evil.example")]).await,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            get(vec![("host", "127.0.0.1:8080")]).await,
            StatusCode::NOT_FOUND
        );
        // ほかのパスは従来どおり。
        let (status, _) = req_with_headers(
            app.clone(),
            "GET",
            "/api/health",
            &[("host", "evil.example"), ("origin", "https://evil.example")],
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        assert!(is_loopback_authority("127.0.0.1"));
        assert!(is_loopback_authority("127.5.6.7:1"));
        assert!(is_loopback_authority("localhost."));
        assert!(is_loopback_authority("[::1]"));
        assert!(!is_loopback_authority(""));
        assert!(!is_loopback_authority("[::1]x"));
        assert!(!is_loopback_authority("[::2]:80"));
        assert!(!is_loopback_authority("localhost:"));
        assert!(!is_loopback_authority("user@localhost"));
        assert!(!is_loopback_origin("http://localhost:80/path"));
        assert!(!is_loopback_origin("ftp://localhost"));
        assert!(!is_loopback_origin("tauri://localhost"));
        assert!(is_loopback_origin("HTTP://localhost"));
    }

    #[tokio::test]
    async fn case_import_validates_input() {
        let (dir, app) = setup();
        let existing = dir.path().to_string_lossy().to_string();
        let missing = dir.path().join("nope").to_string_lossy().to_string();
        for uri in ["/api/import", "/api/import/plan"] {
            for body in [
                json!({ "paths": [] }),
                json!({ "paths": ["relative/dir"] }),
                json!({ "paths": [missing] }),
            ] {
                let (status, _) = req(app.clone(), "POST", uri, Some(body.clone())).await;
                assert_eq!(status, StatusCode::BAD_REQUEST, "{uri} {body}");
            }
        }
        // paths と items はどちらか一方。
        let (status, _) = req(app.clone(), "POST", "/api/import", Some(json!({}))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let (status, _) = req(
            app.clone(),
            "POST",
            "/api/import",
            Some(json!({ "paths": [existing], "items": [] })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        // items: 空・相対パス・置き換え先なしの replace は 400。
        for items in [
            json!([]),
            json!([{ "path": "a.wav", "action": "import" }]),
            json!([{ "path": missing, "action": "replace" }]),
        ] {
            let (status, _) = req(
                app.clone(),
                "POST",
                "/api/import",
                Some(json!({ "items": items })),
            )
            .await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{items}");
        }
    }

    #[tokio::test]
    async fn case_import_plan_and_import_paths() {
        let (dir, app) = setup();
        let inbox = dir.path().join("incoming");
        let a = inbox.join("Album/01 One.wav");
        let b = inbox.join("Album/02 Two.wav");
        import_test_wav(&a, "One", "Importer", "Fresh");
        import_test_wav(&b, "Two", "Importer", "Fresh");
        std::fs::write(inbox.join("Album/cover.jpg"), b"x").unwrap();
        let paths = json!([inbox.to_string_lossy()]);

        // 計画: 2 曲とも新規。何も書き込まない。
        let (status, plan) = req(
            app.clone(),
            "POST",
            "/api/import/plan",
            Some(json!({ "paths": paths })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(plan["total"], 2);
        assert_eq!(
            plan["counts"],
            json!({ "new": 2, "duplicate": 0, "samePath": 0, "broken": 0 })
        );
        assert_eq!(plan["items"][0]["suggestedAction"], "import");
        assert_eq!(plan["items"][0]["skipReason"], Value::Null);
        let (_, before) = req(app.clone(), "GET", "/api/tracks?artist=Importer", None).await;
        assert_eq!(before.as_array().unwrap().len(), 0, "plan must not import");

        // 取り込み。
        let (status, out) = req(
            app.clone(),
            "POST",
            "/api/import",
            Some(json!({ "paths": paths })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(out["imported"], 2);
        assert_eq!(out["skipped"], 0);
        assert_eq!(out["failed"], 0);
        assert_eq!(out["planSkipped"], json!([]));
        assert!(out["results"][0]["trackId"].is_i64());
        let (_, after) = req(app.clone(), "GET", "/api/tracks?artist=Importer", None).await;
        assert_eq!(after.as_array().unwrap().len(), 2);

        // 同じパスをもう一度 → 2 件ともスキップ (same_path)。
        let (_, again) = req(
            app.clone(),
            "POST",
            "/api/import",
            Some(json!({ "paths": paths })),
        )
        .await;
        assert_eq!(again["imported"], 0);
        assert_eq!(again["skipped"], 2);
        assert_eq!(again["planSkipped"][0]["reason"], "same_path");

        // 別の場所にある同じ曲 → 既定はスキップ (duplicate)、duplicates=import なら取り込む。
        let copy = dir.path().join("elsewhere/One copy.wav");
        import_test_wav(&copy, "One", "Importer", "Fresh");
        let copy_paths = json!([copy.to_string_lossy()]);
        let (_, plan) = req(
            app.clone(),
            "POST",
            "/api/import/plan",
            Some(json!({ "paths": copy_paths })),
        )
        .await;
        assert_eq!(plan["counts"]["duplicate"], 1);
        assert_eq!(plan["items"][0]["suggestedAction"], "skip");
        assert_eq!(plan["items"][0]["skipReason"], "duplicate");
        let (_, skipped) = req(
            app.clone(),
            "POST",
            "/api/import",
            Some(json!({ "paths": copy_paths })),
        )
        .await;
        assert_eq!(skipped["imported"], 0);
        assert_eq!(skipped["planSkipped"][0]["reason"], "duplicate");
        assert_eq!(
            skipped["planSkipped"][0]["trackIds"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        let (_, forced) = req(
            app.clone(),
            "POST",
            "/api/import",
            Some(json!({ "paths": copy_paths, "duplicates": "import" })),
        )
        .await;
        assert_eq!(forced["imported"], 1);
        let (_, after) = req(app.clone(), "GET", "/api/tracks?artist=Importer", None).await;
        assert_eq!(after.as_array().unwrap().len(), 3);
    }

    /// HTTP の取り込みでも、タグのアルバムアーティストが入る。
    #[tokio::test]
    async fn case_import_reads_album_artist_tag() {
        let (dir, app) = setup();
        let f = dir.path().join("in/comp.wav");
        crate::importer::tests::comp_wav(&f, "Song", "Guest", Some("Various Artists"));
        let (status, out) = req(
            app.clone(),
            "POST",
            "/api/import",
            Some(json!({ "paths": [f.to_string_lossy()] })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(out["imported"], 1);
        let (_, tracks) = req(app.clone(), "GET", "/api/tracks?artist=Guest", None).await;
        assert_eq!(tracks[0]["albumArtist"], "Various Artists");
    }

    #[tokio::test]
    async fn case_import_items_follow_instructions() {
        let (dir, app) = setup();
        let a = dir.path().join("in/a.wav");
        let b = dir.path().join("in/b.wav");
        import_test_wav(&a, "Keep", "Importer", "Items");
        import_test_wav(&b, "Drop", "Importer", "Items");
        let gone = dir.path().join("in/none.wav");
        let (status, out) = req(
            app.clone(),
            "POST",
            "/api/import",
            Some(json!({ "items": [
                { "path": a.to_string_lossy(), "action": "import" },
                { "path": b.to_string_lossy(), "action": "skip" },
                { "path": gone.to_string_lossy(), "action": "import" },
            ] })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            (
                &out["imported"],
                &out["skipped"],
                &out["replaced"],
                &out["failed"]
            ),
            (&json!(1), &json!(1), &json!(0), &json!(1))
        );
        assert_eq!(out["results"][2]["ok"], false);
        assert!(out.get("planSkipped").is_none());
        let (_, after) = req(app, "GET", "/api/tracks?artist=Importer", None).await;
        let names: Vec<&str> = after
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, vec!["Keep"]);
    }

    // ===== #88 P0: AppHandle 無し (AppCtx / EventSink) で動くこと =====

    /// ヘッドレス構成の ApiState。`with_analyzer` なら解析ワーカも持たせる。
    fn headless_state(dir: &std::path::Path, with_analyzer: bool) -> ApiState {
        let ctx = crate::app_ctx::AppCtx::for_test(dir);
        let analyzer = with_analyzer.then(|| crate::analyzer::Analyzer::new(ctx.clone()));
        ApiState::new(
            ctx,
            ApiServices {
                analyzer,
                ..Default::default()
            },
        )
    }

    fn seeded_dir() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::Database::open(dir.path()).unwrap();
        seed(&db);
        dir
    }

    /// SSE の本文から、最初の `event:` を含むフレームを (event 名, data の JSON) で返す。
    /// keep-alive のコメント行 (`:` 始まり) は読み飛ばす。2 秒で来なければ panic。
    async fn next_sse_event(
        stream: &mut (impl futures_util::Stream<Item = Result<bytes::Bytes, axum::Error>> + Unpin),
    ) -> (String, Value) {
        use futures_util::StreamExt;
        let mut buf = String::new();
        loop {
            let chunk = tokio::time::timeout(Duration::from_secs(2), stream.next())
                .await
                .expect("SSE event did not arrive in time")
                .expect("SSE stream ended")
                .unwrap();
            buf.push_str(std::str::from_utf8(&chunk).unwrap());
            while let Some(end) = buf.find("\n\n") {
                let frame: String = buf[..end].to_string();
                buf.drain(..end + 2);
                let mut name = None;
                let mut data = String::new();
                for line in frame.lines() {
                    if let Some(v) = line.strip_prefix("event:") {
                        name = Some(v.trim().to_string());
                    } else if let Some(v) = line.strip_prefix("data:") {
                        data.push_str(v.trim());
                    }
                }
                if let Some(name) = name {
                    return (name, serde_json::from_str(&data).unwrap());
                }
            }
        }
    }

    /// 一覧 / 検索 / 統計の GET が AppHandle 無しで動く。
    #[tokio::test]
    async fn headless_read_endpoints_work() {
        let dir = seeded_dir();
        let app = router(headless_state(dir.path(), false));
        for uri in [
            "/api/tracks",
            "/api/tracks?q=Sunrise",
            "/api/stats",
            "/api/playlists",
            "/api/genres",
            "/api/tracks/1",
            "/api/analysis/status",
            "/api/now-playing",
        ] {
            let (status, body) = req(app.clone(), "GET", uri, None).await;
            assert_eq!(status, StatusCode::OK, "{uri}: {body}");
        }
    }

    /// 書き込み (rating) の後、EventSink から `library-changed` が受け取れる。
    #[tokio::test]
    async fn headless_write_emits_library_changed() {
        let dir = seeded_dir();
        let state = headless_state(dir.path(), false);
        let mut rx = state.ctx.events.subscribe();
        let app = router(state);
        let (status, _) = req(
            app,
            "POST",
            "/api/tracks/1/rating",
            Some(json!({ "rating": 60 })),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        // 間引きの窓に入っても 500ms 後には届く。操作履歴の記録 (`activity-recorded`, #126) が先に来る。
        let mut seen = Vec::new();
        let ev = loop {
            let ev = tokio::time::timeout(Duration::from_secs(2), rx.recv())
                .await
                .unwrap()
                .unwrap();
            if ev.event == "library-changed" {
                break ev;
            }
            seen.push(ev.event);
        };
        assert_eq!(seen, vec!["activity-recorded".to_string()]);
        assert_eq!(
            ev.data,
            json!({ "playlistId": null, "artworkChanged": false })
        );
    }

    /// `/api/health` に mode / pid / capabilities が載り、既存フィールドも残る。
    #[tokio::test]
    async fn health_reports_mode_pid_and_capabilities() {
        let dir = seeded_dir();
        let (status, body) = req(
            router(headless_state(dir.path(), false)),
            "GET",
            "/api/health",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(body["trackCount"], 5);
        assert!(body["serverId"].is_string());
        assert!(body["name"].is_string());
        assert_eq!(body["mode"], "server");
        assert_eq!(body["pid"], std::process::id());
        assert_eq!(body["capabilities"]["remotePlayback"], false);
        assert_eq!(body["capabilities"]["analysis"], false);
        assert_eq!(body["capabilities"]["transcode"], true);

        let (_, body) = req(
            router(headless_state(dir.path(), true)),
            "GET",
            "/api/health",
            None,
        )
        .await;
        assert_eq!(body["capabilities"]["analysis"], true);
    }

    /// デスクトップのサービスが無いと `/api/remote/*` は 503。
    #[tokio::test]
    async fn remote_endpoints_are_503_without_desktop() {
        let dir = seeded_dir();
        let app = router(headless_state(dir.path(), false));
        for (method, uri, body) in [
            ("GET", "/api/remote/state", None),
            ("GET", "/api/remote/queue", None),
            ("POST", "/api/remote/play", Some(json!({ "trackId": 1 }))),
            ("POST", "/api/remote/pause", None),
            ("POST", "/api/remote/next", None),
            (
                "POST",
                "/api/remote/set-queue",
                Some(json!({ "trackIds": [1] })),
            ),
        ] {
            let (status, resp) = req(app.clone(), method, uri, body).await;
            assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{uri}");
            assert_eq!(
                resp["error"], "remote playback is not available in server mode",
                "{uri}"
            );
        }
    }

    /// 解析ワーカを持つ ApiState では解析の投入を受け付ける (実際の解析は待たない)。
    #[tokio::test]
    async fn analyze_is_accepted_with_analyzer() {
        let dir = seeded_dir();
        let app = router(headless_state(dir.path(), true));
        let (status, body) = req(
            app,
            "POST",
            "/api/tracks/analyze",
            Some(json!({ "trackIds": [3, 4] })),
        )
        .await;
        assert_eq!(status, StatusCode::ACCEPTED, "{body}");
        // テストの曲には実ファイルが無いので、投入はされずファイル無しとして返る。
        assert_eq!(body["missingFileTrackIds"], json!([3, 4]));
    }

    /// `GET /api/events` は SSE のヘッダで応答し、EventSink のイベントを流す。
    #[tokio::test]
    async fn events_endpoint_streams_sse() {
        let dir = seeded_dir();
        let state = headless_state(dir.path(), false);
        let events = state.ctx.events.clone();
        let resp = router(state)
            .oneshot(
                Request::builder()
                    .uri("/api/events")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert!(resp.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/event-stream"));
        let mut stream = resp.into_body().into_data_stream();
        events.emit(
            "library-changed",
            json!({ "playlistId": 7, "artworkChanged": false }),
        );
        let (name, data) = next_sse_event(&mut stream).await;
        assert_eq!(name, "library-changed");
        assert_eq!(data["playlistId"], 7);
        // ループバックにはペアリング要求も流す。
        events.emit(
            "pairing-requested",
            json!({ "session": "s", "code": "123456" }),
        );
        let (name, data) = next_sse_event(&mut stream).await;
        assert_eq!(name, "pairing-requested");
        assert_eq!(data["code"], "123456");
    }

    /// LAN の接続にはペアリング要求 (セッション ID とコードを含む) を流さない。
    /// トークンが無ければそもそも 401。
    #[tokio::test]
    async fn events_endpoint_hides_pairing_from_lan() {
        use axum::extract::ConnectInfo;
        let dir = seeded_dir();
        let state = headless_state(dir.path(), false);
        state.tokens.insert("lan-token".into());
        let events = state.ctx.events.clone();
        let app = router(state);

        let lan_request = |token: Option<&str>| {
            let mut builder = Request::builder().uri("/api/events");
            if let Some(t) = token {
                builder = builder.header("X-API-Token", t);
            }
            let mut r = builder.body(Body::empty()).unwrap();
            r.extensions_mut()
                .insert(ConnectInfo(SocketAddr::from(([192, 168, 1, 50], 54321))));
            r
        };
        let resp = app.clone().oneshot(lan_request(None)).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

        let resp = app.oneshot(lan_request(Some("lan-token"))).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let mut stream = resp.into_body().into_data_stream();
        events.emit(
            "pairing-requested",
            json!({ "session": "s", "code": "123456" }),
        );
        events.emit(
            "library-changed",
            json!({ "playlistId": null, "artworkChanged": false }),
        );
        let (name, _) = next_sse_event(&mut stream).await;
        assert_eq!(name, "library-changed");
    }

    /// SSE の本文が `within` のうちに終わることを確かめる。終わるまでに `event:` を含む
    /// フレームが来たら (= 閉じるべき接続にイベントを送った) panic。keep-alive は読み飛ばす。
    async fn expect_sse_end(
        stream: &mut (impl futures_util::Stream<Item = Result<bytes::Bytes, axum::Error>> + Unpin),
        within: Duration,
    ) {
        use futures_util::StreamExt;
        loop {
            match tokio::time::timeout(within, stream.next()).await {
                Ok(None) => return,
                Ok(Some(Ok(chunk))) => {
                    let text = std::str::from_utf8(&chunk).unwrap();
                    assert!(!text.contains("event:"), "unexpected SSE event: {text}");
                }
                Ok(Some(Err(e))) => panic!("SSE body error: {e}"),
                Err(_) => panic!("SSE stream did not end in time"),
            }
        }
    }

    /// サーバーの停止合図 (`ApiState::shutdown`) で開いている SSE が終わる。
    #[tokio::test]
    async fn events_stream_ends_on_shutdown() {
        let dir = seeded_dir();
        let state = headless_state(dir.path(), false);
        let events = state.ctx.events.clone();
        let shutdown = state.shutdown.clone();
        let resp = router(state)
            .oneshot(
                Request::builder()
                    .uri("/api/events")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let mut stream = resp.into_body().into_data_stream();
        events.emit("library-changed", json!({ "playlistId": 1 }));
        let (name, _) = next_sse_event(&mut stream).await;
        assert_eq!(name, "library-changed");

        shutdown.cancel();
        expect_sse_end(&mut stream, Duration::from_secs(1)).await;
    }

    fn lan_events_request(token: &str) -> Request<Body> {
        use axum::extract::ConnectInfo;
        let mut r = Request::builder()
            .uri("/api/events")
            .header("X-API-Token", token)
            .body(Body::empty())
            .unwrap();
        r.extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([192, 168, 1, 50], 54321))));
        r
    }

    /// LAN の接続は、トークンが失効した (端末の失効・トークンの再生成) 後のイベントを受け取らず、
    /// そこでストリームが終わる。ほかのトークンの接続は続く。
    #[tokio::test]
    async fn events_stream_ends_when_lan_token_revoked() {
        let dir = seeded_dir();
        let state = headless_state(dir.path(), false);
        state.tokens.insert("revoked".into());
        state.tokens.insert("kept".into());
        let tokens = state.tokens.clone();
        let events = state.ctx.events.clone();
        let app = router(state);

        let resp = app
            .clone()
            .oneshot(lan_events_request("revoked"))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let mut revoked = resp.into_body().into_data_stream();
        let resp = app.oneshot(lan_events_request("kept")).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let mut kept = resp.into_body().into_data_stream();

        tokens.remove("revoked");
        events.emit("library-changed", json!({ "playlistId": 2 }));
        expect_sse_end(&mut revoked, Duration::from_secs(1)).await;
        let (name, data) = next_sse_event(&mut kept).await;
        assert_eq!(name, "library-changed");
        assert_eq!(data["playlistId"], 2);
    }

    /// イベントが流れなくても、失効した LAN トークンの接続は定期の確認で閉じる。
    #[tokio::test(start_paused = true)]
    async fn events_stream_ends_on_recheck_after_revoke() {
        let dir = seeded_dir();
        let state = headless_state(dir.path(), false);
        state.tokens.insert("revoked".into());
        let tokens = state.tokens.clone();
        let resp = router(state)
            .oneshot(lan_events_request("revoked"))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let mut stream = resp.into_body().into_data_stream();
        tokens.remove("revoked");
        // 時計は止めてあり、待つ間だけ自動で進む (確認の間隔より長く待つ)。
        expect_sse_end(&mut stream, Duration::from_secs(30)).await;
    }

    /// SSE の購読者がいても `ServerControl::stop` はすぐ戻り (グレースフル停止のタイムアウト
    /// 3 秒を待たない)、クライアント側の接続も閉じる。
    #[test]
    fn stop_returns_promptly_with_sse_client_connected() {
        use std::io::{Read, Write};
        use std::sync::mpsc;
        use std::time::Instant;

        let dir = seeded_dir();
        let ctx = crate::app_ctx::AppCtx::for_test(dir.path());
        let events = ctx.events.clone();
        let ctrl = start(ctx, 0, false, ApiServices::default()).expect("start");
        let addr = ctrl.addr;

        // ブロッキングの TCP で SSE を読み続けるクライアント。最初のイベントを受け取ったら
        // `got_event`、接続が閉じたら (EOF / エラー) `closed` を送る。
        let (got_event_tx, got_event_rx) = mpsc::channel::<()>();
        let (closed_tx, closed_rx) = mpsc::channel::<()>();
        let client = std::thread::spawn(move || {
            let mut sock = std::net::TcpStream::connect(addr).unwrap();
            sock.set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            write!(
                sock,
                "GET /api/events HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAccept: text/event-stream\r\n\r\n",
                addr.port()
            )
            .unwrap();
            let mut seen = String::new();
            let mut notified = false;
            let mut buf = [0u8; 4096];
            loop {
                match sock.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        seen.push_str(&String::from_utf8_lossy(&buf[..n]));
                        if !notified && seen.contains("event: library-changed") {
                            notified = true;
                            let _ = got_event_tx.send(());
                        }
                    }
                }
            }
            let _ = closed_tx.send(());
        });

        // 購読が始まるまではイベントが捨てられるので、届くまで送り直す。
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            events.emit("library-changed", json!({ "playlistId": null }));
            if got_event_rx
                .recv_timeout(Duration::from_millis(100))
                .is_ok()
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "SSE client never received an event"
            );
        }

        let started = Instant::now();
        ctrl.stop();
        let elapsed = started.elapsed();
        assert!(
            elapsed < Duration::from_millis(1500),
            "stop() took {elapsed:?} with an SSE client connected"
        );
        closed_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("SSE connection was not closed after stop()");
        client.join().unwrap();
    }

    /// `server-port` はヘッドレス (`RunMode::Server`) のサーバーだけが書き、`stop` で消す。
    /// デスクトップ版は書かない (終了時に stop を通らず古い値が残る・ヘッドレスの値を上書きするため)。
    #[test]
    fn server_port_file_is_written_only_in_server_mode() {
        let dir = tempfile::tempdir().unwrap();
        let port_file = dir.path().join(SERVER_PORT_FILE);

        let ctrl = start(
            crate::app_ctx::AppCtx::for_test(dir.path()),
            0,
            false,
            ApiServices::default(),
        )
        .expect("start (server)");
        assert_eq!(read_server_port(dir.path()), Some(ctrl.addr.port()));
        ctrl.stop();
        assert!(!port_file.exists(), "server-port should be removed on stop");

        let ctx = crate::app_ctx::AppCtx::headless(
            dir.path().to_path_buf(),
            dir.path().join("local"),
            dir.path().join("cache"),
            None,
            crate::app_ctx::RunMode::Desktop,
        );
        let ctrl = start(ctx, 0, false, ApiServices::default()).expect("start (desktop)");
        assert!(!port_file.exists(), "desktop must not write server-port");
        ctrl.stop();
    }

    /// `POST /api/pair/start` はトークン無しで叩けるので、本文の大きさ・端末名の長さ・承認待ちの
    /// 数を抑える (ログ・標準出力・通知を埋められないように)。
    #[tokio::test]
    async fn pair_start_limits_body_labels_and_pending_count() {
        let dir = seeded_dir();
        let state = headless_state(dir.path(), false);
        let pairings = state.pairings.clone();
        let app = router(state);

        // 大きすぎる本文は 413 (セッションを作らない)。
        let huge = json!({ "deviceName": "x".repeat(PAIR_START_BODY_LIMIT * 2) });
        let (status, _) = req(app.clone(), "POST", "/api/pair/start", Some(huge)).await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
        assert_eq!(pairings.pending_count(), 0);

        // 制御文字は落とし、長い名前は切る。
        let long = format!("Evil\n\u{1b}[31m{}", "y".repeat(500));
        let body = json!({ "deviceName": long, "platform": "  ios  " });
        let (status, _) = req(app.clone(), "POST", "/api/pair/start", Some(body)).await;
        assert_eq!(status, StatusCode::OK);
        let pending = pairings.pending_list();
        let name = pending[0].device_name.clone().unwrap();
        assert!(name.chars().all(|c| !c.is_control()), "{name:?}");
        assert_eq!(name.chars().count(), PAIR_LABEL_MAX_CHARS);
        assert!(name.starts_with("Evil[31m"), "{name:?}");
        assert_eq!(pending[0].platform.as_deref(), Some("ios"));

        // 承認待ちが上限に達したら 429。
        for _ in 1..PAIR_PENDING_LIMIT {
            let (status, _) = req(app.clone(), "POST", "/api/pair/start", None).await;
            assert_eq!(status, StatusCode::OK);
        }
        let (status, _) = req(app, "POST", "/api/pair/start", None).await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(pairings.pending_count(), PAIR_PENDING_LIMIT);
    }

    #[test]
    fn pair_labels_are_sanitized() {
        assert_eq!(sanitize_pair_label(None), None);
        assert_eq!(sanitize_pair_label(Some(" \n\t ".into())), None);
        assert_eq!(
            sanitize_pair_label(Some("Pixel\r\n 9 ".into())).as_deref(),
            Some("Pixel 9")
        );
    }

    #[test]
    fn pairing_event_is_loopback_only() {
        assert!(events::is_loopback_only_event("pairing-requested"));
        assert!(!events::is_loopback_only_event("library-changed"));
        assert!(!events::is_loopback_only_event("analysis-progress"));
    }
}

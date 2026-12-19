//! `tauri::AppHandle` に依存しない実行コンテキスト (#88 P0)。
//!
//! API サーバー・解析ワーカー・ペアリング・CD 取り込みなどは、これまで `AppHandle` から
//! ディレクトリを引き、`app.emit` で WebView へ通知していた。ヘッドレス (Tauri を起動しない、
//! GTK を初期化しない) サーバーからも同じ処理を呼べるように、必要なものだけを [`AppCtx`] に
//! まとめる。
//!
//! - ディレクトリは起動時に 1 回だけ Tauri の path API から解決して持ち回る
//!   (デスクトップでは [`AppCtx::from_app`]、ヘッドレス / テストでは [`AppCtx::headless`])。
//! - イベントは [`EventSink`] へ送る。`AppHandle` があれば従来どおり `app.emit` し、
//!   同時に broadcast チャンネルへも流す (`GET /api/events` の SSE がこれを購読する)。

use std::ops::Deref;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use serde::Serialize;

/// 起動モード。デスクトップ起動は [`RunMode::Desktop`]、`--server` のヘッドレス実行は [`RunMode::Server`]。
/// `GET /api/health` の `mode` に載る。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunMode {
    /// 通常のデスクトップ起動 (WebView あり)。
    Desktop,
    /// ヘッドレスのサーバー単体起動 (`crateforge --server`)。
    Server,
}

/// SSE (`GET /api/events`) へ流す 1 件のイベント。`event` は Tauri のイベント名と同じ。
#[derive(Debug, Clone, Serialize)]
pub struct ServerEvent {
    pub event: String,
    pub data: serde_json::Value,
}

/// broadcast の容量。SSE の購読者がこれ以上遅れると `Lagged` になり、古い分は読み飛ばす。
/// 解析の進捗 (1 曲 1 件) が連続しても数秒分は溜められる量にしておく。
const EVENT_CHANNEL_CAPACITY: usize = 256;

/// イベントの送り先。Tauri の WebView (あれば) と broadcast の両方へ流す。
/// `Clone` は Arc の複製だけで安い。
#[derive(Clone)]
pub struct EventSink {
    inner: Arc<EventSinkInner>,
}

struct EventSinkInner {
    /// デスクトップ起動のときだけ持つ。ヘッドレス / テストでは `None` (WebView へは送らない)。
    /// サーバー専用ビルド (`desktop` feature 無し) にはフィールドごと無い。
    #[cfg(feature = "desktop")]
    app: Option<tauri::AppHandle>,
    tx: tokio::sync::broadcast::Sender<ServerEvent>,
}

impl EventSink {
    /// WebView へは送らず、broadcast だけに流す送り先 (ヘッドレス / テスト用)。
    // P0 ではテストからのみ使う。P1 のヘッドレス起動 (Tauri を起動しない) から使う。
    #[allow(dead_code)]
    pub fn headless() -> Self {
        #[cfg(feature = "desktop")]
        return Self::build(None);
        #[cfg(not(feature = "desktop"))]
        Self::build()
    }

    /// `app.emit` と broadcast の両方へ流す送り先 (デスクトップ用)。
    #[cfg(feature = "desktop")]
    pub fn with_app(app: tauri::AppHandle) -> Self {
        Self::build(Some(app))
    }

    #[cfg(feature = "desktop")]
    fn build(app: Option<tauri::AppHandle>) -> Self {
        let (tx, _) = tokio::sync::broadcast::channel(EVENT_CHANNEL_CAPACITY);
        Self {
            inner: Arc::new(EventSinkInner { app, tx }),
        }
    }

    #[cfg(not(feature = "desktop"))]
    fn build() -> Self {
        let (tx, _) = tokio::sync::broadcast::channel(EVENT_CHANNEL_CAPACITY);
        Self {
            inner: Arc::new(EventSinkInner { tx }),
        }
    }

    /// イベントを送る。WebView 側のイベント名・ペイロードは `app.emit` と完全に同じ。
    /// 送信失敗 (WebView が無い・購読者がいない) はどちらも無視する
    /// (従来の `let _ = app.emit(..)` と同じ扱い)。
    pub fn emit<S: Serialize + Clone>(&self, name: &str, payload: S) {
        // 購読者がいないときは JSON 化の手間も省く (解析進捗など高頻度のイベントがあるため)。
        if self.inner.tx.receiver_count() > 0 {
            if let Ok(data) = serde_json::to_value(&payload) {
                let _ = self.inner.tx.send(ServerEvent {
                    event: name.to_string(),
                    data,
                });
            }
        }
        #[cfg(feature = "desktop")]
        if let Some(app) = &self.inner.app {
            use tauri::Emitter; // v2 では emit は Emitter トレイト経由。
            let _ = app.emit(name, payload);
        }
    }

    /// broadcast を購読する。購読前に送られたイベントは届かない。
    pub fn subscribe(&self) -> tokio::sync::broadcast::Receiver<ServerEvent> {
        self.inner.tx.subscribe()
    }
}

/// `AppHandle` 無しで動く処理が必要とするもの一式。`Clone` は Arc の複製だけ。
/// フィールドは `Deref` 経由で `ctx.app_data_dir` のように読める。
#[derive(Clone)]
pub struct AppCtx {
    inner: Arc<AppCtxInner>,
}

pub struct AppCtxInner {
    /// DB (`library.db`) などの置き場。Tauri の `app_data_dir()`。
    pub app_data_dir: PathBuf,
    /// ffmpeg の自動取得先などの置き場。Tauri の `app_local_data_dir()`。
    pub app_local_data_dir: PathBuf,
    /// サムネイルのディスクキャッシュなどの置き場。Tauri の `app_cache_dir()`。
    pub app_cache_dir: PathBuf,
    /// 同梱リソースの置き場 (旧バージョンの ffmpeg.exe など)。解決できなければ `None`。
    /// 今のところ読むのは Windows の ffmpeg 探索だけ。
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    pub resource_dir: Option<PathBuf>,
    pub events: EventSink,
    /// CD 取り込みのジョブ状態と「同時に 1 件だけ」のガード。デスクトップの `rip_cd` と
    /// `POST /api/rip` で共有する (#88)。
    pub rip_jobs: crate::rip_job::RipJobs,
    /// 起動モード ([`AppCtx::mode`] で読む)。通常のデスクトップ起動のプロセスへ `crateforge --server` が
    /// 転送されたときだけ、`Desktop` から `Server` へ切り替わる (#324。[`AppCtx::set_mode`])。
    server_mode: AtomicBool,
}

impl Deref for AppCtx {
    type Target = AppCtxInner;
    fn deref(&self) -> &AppCtxInner {
        &self.inner
    }
}

impl AppCtx {
    /// デスクトップ起動用。Tauri の path API から各ディレクトリを取り、イベントは
    /// `app.emit` と broadcast の両方へ流す。既存コードが `app.path().xxx_dir()` で
    /// 毎回引いていたのと同じ値になる (path API は起動中に変わらない)。
    #[cfg(feature = "desktop")]
    pub fn from_app(app: &tauri::AppHandle) -> Result<Self, String> {
        use tauri::Manager;
        let path = app.path();
        let app_data_dir = path
            .app_data_dir()
            .map_err(|e| format!("Failed to get app data dir: {e}"))?;
        let app_local_data_dir = path
            .app_local_data_dir()
            .map_err(|e| format!("Failed to get app local data dir: {e}"))?;
        let app_cache_dir = path
            .app_cache_dir()
            .map_err(|e| format!("Failed to get app cache dir: {e}"))?;
        let resource_dir = path.resource_dir().ok();
        Ok(Self::build(
            app_data_dir,
            app_local_data_dir,
            app_cache_dir,
            resource_dir,
            EventSink::with_app(app.clone()),
            RunMode::Desktop,
        ))
    }

    /// デスクトップ (通常起動・トレイ常駐) 用。`dirs` (`--data-dir`) があればディレクトリは
    /// それを使い、無ければ [`AppCtx::from_app`] と同じく Tauri の path API から取る。
    /// イベントは `app.emit` と broadcast の両方へ流す。
    #[cfg(feature = "desktop")]
    pub fn for_desktop(
        app: &tauri::AppHandle,
        dirs: Option<&crate::server_mode::AppDirs>,
        mode: RunMode,
    ) -> Result<Self, String> {
        use tauri::Manager;
        let Some(d) = dirs else {
            let base = Self::from_app(app)?;
            return Ok(Self::build(
                base.app_data_dir.clone(),
                base.app_local_data_dir.clone(),
                base.app_cache_dir.clone(),
                base.resource_dir.clone(),
                base.events.clone(),
                mode,
            ));
        };
        Ok(Self::build(
            d.data.clone(),
            d.local_data.clone(),
            d.cache.clone(),
            app.path().resource_dir().ok(),
            EventSink::with_app(app.clone()),
            mode,
        ))
    }

    /// managed state の `AppCtx` を返す (setup で manage 済み)。万一まだ無ければ作る。
    /// Tauri コマンドなど `AppHandle` しか持たない呼び出し側から使う。
    #[cfg(feature = "desktop")]
    pub fn of(app: &tauri::AppHandle) -> Result<Self, String> {
        use tauri::Manager;
        match app.try_state::<AppCtx>() {
            Some(ctx) => Ok(ctx.inner().clone()),
            None => Self::from_app(app),
        }
    }

    /// ヘッドレス (Tauri を起動しない) / テスト用。イベントは broadcast にだけ流す。
    // P0 ではテストからのみ使う。P1 のヘッドレス起動から使う。
    #[allow(dead_code)]
    pub fn headless(
        app_data_dir: PathBuf,
        app_local_data_dir: PathBuf,
        app_cache_dir: PathBuf,
        resource_dir: Option<PathBuf>,
        mode: RunMode,
    ) -> Self {
        Self::build(
            app_data_dir,
            app_local_data_dir,
            app_cache_dir,
            resource_dir,
            EventSink::headless(),
            mode,
        )
    }

    fn build(
        app_data_dir: PathBuf,
        app_local_data_dir: PathBuf,
        app_cache_dir: PathBuf,
        resource_dir: Option<PathBuf>,
        events: EventSink,
        mode: RunMode,
    ) -> Self {
        Self {
            inner: Arc::new(AppCtxInner {
                app_data_dir,
                app_local_data_dir,
                app_cache_dir,
                resource_dir,
                events,
                rip_jobs: Default::default(),
                server_mode: AtomicBool::new(mode == RunMode::Server),
            }),
        }
    }

    /// 起動モード (`GET /api/health` の `mode`。`Server` なら API サーバーは `server-port` を書く)。
    pub fn mode(&self) -> RunMode {
        if self.inner.server_mode.load(Ordering::SeqCst) {
            RunMode::Server
        } else {
            RunMode::Desktop
        }
    }

    /// 起動モードを切り替える。通常のデスクトップ起動のプロセスがサーバー役に切り替わるとき
    /// (`crateforge --server` が転送されてきたとき、#324) にだけ使う。clone 済みの `AppCtx` にも効く。
    #[cfg_attr(not(feature = "desktop"), allow(dead_code))]
    pub fn set_mode(&self, mode: RunMode) {
        self.inner
            .server_mode
            .store(mode == RunMode::Server, Ordering::SeqCst);
    }

    /// テスト用: `dir` を app_data_dir にし、ほかのディレクトリはその下に置く。
    /// mode は `Server` (デスクトップのサービスを持たない構成なので)。
    #[cfg(test)]
    pub fn for_test(dir: &std::path::Path) -> Self {
        Self::headless(
            dir.to_path_buf(),
            dir.join("local"),
            dir.join("cache"),
            None,
            RunMode::Server,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_mode_serializes_lowercase() {
        assert_eq!(serde_json::to_value(RunMode::Desktop).unwrap(), "desktop");
        assert_eq!(serde_json::to_value(RunMode::Server).unwrap(), "server");
    }

    #[test]
    fn mode_can_switch_to_server_and_is_shared_by_clones() {
        let dir = std::env::temp_dir();
        let ctx = AppCtx::headless(dir.clone(), dir.clone(), dir, None, RunMode::Desktop);
        let clone = ctx.clone();
        assert_eq!(ctx.mode(), RunMode::Desktop);
        ctx.set_mode(RunMode::Server);
        assert_eq!(clone.mode(), RunMode::Server);
    }

    #[test]
    fn emit_without_subscribers_is_noop() {
        // 購読者がいなくてもエラーにも panic にもならない。
        let sink = EventSink::headless();
        sink.emit("library-changed", serde_json::json!({ "playlistId": null }));
    }

    #[test]
    fn subscriber_receives_event_name_and_payload() {
        let sink = EventSink::headless();
        let mut rx = sink.subscribe();
        sink.emit(
            "analysis-progress",
            serde_json::json!({ "kind": "start", "total": 3 }),
        );
        let ev = rx.try_recv().unwrap();
        assert_eq!(ev.event, "analysis-progress");
        assert_eq!(ev.data["total"], 3);
        // clone した送り先も同じチャンネルへ流す。
        sink.clone().emit("x", 1);
        assert_eq!(rx.try_recv().unwrap().event, "x");
    }
}

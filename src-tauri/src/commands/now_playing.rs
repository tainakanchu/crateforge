//! DJ アシスト (#280) のコマンドとミニ画面 (2 つ目のウィンドウ)。

use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};

use crate::now_playing::suggest::{SuggestOpts, SuggestResult};
use crate::now_playing::{NowPlayingService, Snapshot};

/// ミニ画面のウィンドウラベル (`capabilities/assist.json` と `src/main.tsx` が参照する)。
pub const ASSIST_WINDOW: &str = "assist";

#[tauri::command]
pub fn now_playing_get_state(svc: tauri::State<'_, NowPlayingService>) -> Snapshot {
    svc.snapshot()
}

/// Icecast 受信のオン/オフとポートを変える (保存して待ち受けを作り直す)。
#[tauri::command(async)]
pub fn now_playing_set_icecast(
    svc: tauri::State<'_, NowPlayingService>,
    enabled: bool,
    port: u16,
) -> Result<Snapshot, String> {
    svc.configure_icecast(enabled, port)
}

/// 手動で今の曲を選ぶ。
#[tauri::command(async)]
pub fn now_playing_set_manual(
    svc: tauri::State<'_, NowPlayingService>,
    track_id: i64,
) -> Result<Snapshot, String> {
    svc.set_manual(track_id)
}

/// 今の曲の特定を選び直す (候補が複数のとき)。
#[tauri::command(async)]
pub fn now_playing_choose(
    svc: tauri::State<'_, NowPlayingService>,
    track_id: i64,
) -> Result<Snapshot, String> {
    svc.choose(track_id)
}

/// 履歴 (このセッションでかけた曲) を消す。
#[tauri::command]
pub fn now_playing_reset_session(svc: tauri::State<'_, NowPlayingService>) -> Snapshot {
    svc.reset_session()
}

/// 今の曲の次にかけられそうな曲。
#[tauri::command(async)]
pub fn now_playing_suggest(
    svc: tauri::State<'_, NowPlayingService>,
    opts: Option<SuggestOpts>,
) -> Result<SuggestResult, String> {
    svc.suggestions(&opts.unwrap_or_default())
}

/// ミニ画面を開く (開いていれば前面に出す)。小さい・枠なし・常に手前。
#[tauri::command]
pub async fn open_assist_window(app: AppHandle) -> Result<(), String> {
    if let Some(w) = app.get_webview_window(ASSIST_WINDOW) {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        return Ok(());
    }
    WebviewWindowBuilder::new(&app, ASSIST_WINDOW, WebviewUrl::App("index.html".into()))
        .title("Crateforge DJ アシスト")
        .inner_size(380.0, 600.0)
        .min_inner_size(280.0, 260.0)
        .resizable(true)
        .decorations(false)
        .always_on_top(true)
        .build()
        .map_err(|e| e.to_string())?;
    Ok(())
}

//! 設定「閉じたときにトレイに残す」(#324)。値は `app_state` の `close_to_tray` (既定オン)。

use tauri::AppHandle;

use crate::commands::library::open_db;
use crate::desktop_mode::{self, CloseToTrayStatus};

/// 設定と、今トレイアイコンが出ているか・サーバー役か (サーバー役は設定に関係なく残る)。
#[tauri::command]
pub fn get_close_to_tray(app: AppHandle) -> CloseToTrayStatus {
    desktop_mode::close_to_tray_status(&app)
}

/// 設定を保存し、すぐ反映する (通常起動ではトレイアイコンを出す / 消す)。
/// 同期コマンドはメインスレッドで動くので、トレイアイコンの作成もここで行える。
#[tauri::command]
pub fn set_close_to_tray(app: AppHandle, enabled: bool) -> Result<CloseToTrayStatus, String> {
    let db = open_db(&app)?;
    db.set_state(
        desktop_mode::KEY_CLOSE_TO_TRAY,
        if enabled { "true" } else { "false" },
    )
    .map_err(|e| e.to_string())?;
    desktop_mode::apply_close_to_tray(&app, enabled);
    Ok(desktop_mode::close_to_tray_status(&app))
}

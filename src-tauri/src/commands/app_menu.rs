//! macOS のメニューバー (`crate::app_menu`) とフロントの受け渡し。

use tauri::AppHandle;

/// フロントが `menu-command` の購読を始めたときに 1 回呼ぶ。ウィンドウが開く前に選ばれていた
/// コマンドの id を返す (無ければ `null`)。
#[tauri::command]
pub fn take_pending_menu_command(app: AppHandle) -> Option<&'static str> {
    crate::app_menu::frontend_ready(&app)
}

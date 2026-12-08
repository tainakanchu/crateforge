//! ログイン時の自動起動 (`crateforge --server`) の設定 (#88)。本体は `crate::autostart`。

/// ログイン時にサーバーとして起動するよう登録されているか。
#[tauri::command]
pub fn get_autostart() -> Result<bool, String> {
    crate::autostart::is_enabled()
}

/// ログイン時の自動起動を登録 / 解除し、反映後の状態を返す。
#[tauri::command]
pub fn set_autostart(enabled: bool) -> Result<bool, String> {
    crate::autostart::set_enabled(enabled)?;
    crate::autostart::is_enabled()
}

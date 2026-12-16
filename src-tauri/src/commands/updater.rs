use tauri::AppHandle;

use crate::updater;

#[tauri::command]
pub async fn check_for_update() -> Result<updater::UpdateInfo, String> {
    updater::check_for_update().await
}

/// アップデートを取得して適用する。
/// インストーラなら起動し、ポータブル zip なら exe を差し替えて再起動し、
/// 現プロセスを終了して新しい exe へ入れ替える。
#[tauri::command]
pub async fn download_and_run_update(app: AppHandle, url: String) -> Result<String, String> {
    let out = updater::download_and_run(&url).await?;
    // ポータブル: 新しいプロセスは起動済み (このプロセスが終わるのを待ってから動く)。
    // インストーラ: 実行ファイルを置き換えられるよう、このプロセスを終える。閉じたらトレイに残る
    // 設定 (#324) では、ウィンドウを閉じてもプロセスが終わらないため。
    // どちらも API サーバーを止めてから終了する (`desktop_mode::quit`)。
    crate::desktop_mode::quit(&app);
    Ok(out)
}

/// アプリを完全に終了する (API サーバーを止めてから)。「閉じるときに更新」でインストーラを
/// 起動したあとに呼ぶ。トレイ常駐ではウィンドウを閉じてもプロセスが残り、インストーラが
/// 実行ファイルを置き換えられないため。
#[tauri::command]
pub fn quit_app(app: AppHandle) {
    crate::desktop_mode::quit(&app);
}

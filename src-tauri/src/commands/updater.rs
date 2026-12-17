use tauri::AppHandle;

use crate::updater;

#[tauri::command]
pub async fn check_for_update() -> Result<updater::UpdateInfo, String> {
    updater::check_for_update().await
}

/// アップデートを取得して適用する。
/// インストーラなら起動し、その場差し替え (Windows の portable zip・macOS の .app.zip・
/// Linux の AppImage) なら差し替えて新しいプロセスを起動し、現プロセスを終了して入れ替える。
///
/// `sha256` は `UpdateInfo::downloadSha256`。macOS / Linux のその場差し替えでは必須 (一致しなければ
/// 適用しない)。省略できるのは、引数を渡さない古いフロントとの互換のため (Windows は従来どおり)。
#[tauri::command]
pub async fn download_and_run_update(
    app: AppHandle,
    url: String,
    sha256: Option<String>,
) -> Result<String, String> {
    let out = updater::download_and_run(&url, sha256.as_deref()).await?;
    // その場差し替え: 新しいプロセスは起動済み (このプロセスが終わるのを待ってから動く。
    // macOS は待ってから `open -n` するシェル)。このプロセスが終わらないと先へ進まないので必ず終える。
    // インストーラ: 実行ファイルを置き換えられるよう、このプロセスを終える。閉じたらトレイに残る
    // 設定 (#324) では、ウィンドウを閉じてもプロセスが終わらないため。
    // どちらも API サーバーを止めてから終了する (`desktop_mode::quit`)。
    crate::desktop_mode::quit(&app);
    Ok(out)
}

/// アプリを完全に終了する (API サーバーを止めてから)。「閉じるときに更新」で更新を
/// 適用したあとに呼ぶ。トレイ常駐ではウィンドウを閉じてもプロセスが残り、インストーラが
/// 実行ファイルを置き換えられないため。
#[tauri::command]
pub fn quit_app(app: AppHandle) {
    crate::desktop_mode::quit(&app);
}

//! ログイン時の自動起動 (#88)。ON にすると、OS のログイン時に `crateforge --server`
//! (表示のある環境ではトレイ常駐) を起動する。既定は OFF (オプトイン)。
//!
//! `tauri-plugin-autostart` ではなく `auto-launch` クレートを直接使う。プラグインは `AppHandle`
//! (Tauri の App) が要るので、Tauri を起動しない CLI (`crateforge autostart enable|disable|status`)
//! から使えないため。プラグインも中身は同じ `auto-launch` で、依存はほぼ変わらない。
//!
//! 登録先:
//! - Windows: `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` (このユーザーだけ。管理者権限は要らない)
//! - macOS: `~/Library/LaunchAgents/<名前>.plist` (LaunchAgent)
//! - Linux: `~/.config/autostart/<名前>.desktop` (XDG autostart。デスクトップ環境のログインで起動)
//!
//! 起動するのは登録したときの実行ファイル (`current_exe`)。Windows のポータブル版の自己更新は
//! 同じパスの exe を差し替えるので、登録はそのまま使える。AppImage は `$APPIMAGE` (AppImage 自体の
//! パス) を登録する (`current_exe` はマウント先の一時パスで、次回のログイン時には無いため)。

use auto_launch::{
    AutoLaunch, AutoLaunchBuilder, LinuxLaunchMode, MacOSLaunchMode, WindowsEnableMode,
};

use crate::cli::AutostartAction;

/// 登録名 (Windows のレジストリの値の名前・macOS の plist・Linux の .desktop のファイル名)。
const APP_NAME: &str = "Crateforge";

/// ログイン時の起動に付ける引数。トレイ常駐 (表示が無ければヘッドレス) のサーバーとして起動する。
pub const AUTOSTART_ARGS: &[&str] = &["--server"];

/// 登録する実行ファイルのパス。AppImage は `$APPIMAGE`、それ以外は `current_exe`。
fn app_path() -> Result<String, String> {
    // 別の AppImage から引き継いだ `$APPIMAGE` を登録しないよう、自分の AppImage か確かめる。
    if let Some(appimage) = crate::relaunch::own_appimage() {
        return Ok(appimage.to_string_lossy().into_owned());
    }
    std::env::current_exe()
        .map(|p| p.to_string_lossy().into_owned())
        .map_err(|e| format!("cannot determine the executable path: {e}"))
}

fn builder(app_path: &str) -> AutoLaunchBuilder {
    let mut b = AutoLaunchBuilder::new();
    b.set_app_name(APP_NAME)
        .set_app_path(app_path)
        .set_args(AUTOSTART_ARGS)
        .set_windows_enable_mode(WindowsEnableMode::CurrentUser)
        .set_macos_launch_mode(MacOSLaunchMode::LaunchAgent)
        .set_linux_launch_mode(LinuxLaunchMode::XdgAutostart);
    b
}

fn launcher() -> Result<AutoLaunch, String> {
    builder(&app_path()?).build().map_err(|e| e.to_string())
}

/// ログイン時の自動起動が登録されているか。
pub fn is_enabled() -> Result<bool, String> {
    launcher()?.is_enabled().map_err(|e| e.to_string())
}

/// ログイン時の自動起動を登録 / 解除する。登録は今の実行ファイルのパスで上書きする。
pub fn set_enabled(enabled: bool) -> Result<(), String> {
    let l = launcher()?;
    if enabled {
        l.enable().map_err(|e| e.to_string())
    } else if l.is_enabled().map_err(|e| e.to_string())? {
        l.disable().map_err(|e| e.to_string())
    } else {
        Ok(())
    }
}

/// `crateforge autostart enable|disable|status`。終了コードは 0 (成功) / 1 (失敗)。
pub fn run_cli(action: AutostartAction) -> i32 {
    let result = match action {
        AutostartAction::Enable => set_enabled(true).map(|()| "enabled"),
        AutostartAction::Disable => set_enabled(false).map(|()| "disabled"),
        AutostartAction::Status => is_enabled().map(|on| if on { "enabled" } else { "disabled" }),
    };
    match result {
        Ok(state) => {
            println!("autostart: {state}");
            0
        }
        Err(e) => {
            crate::elog!("crateforge: autostart: {e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registers_server_mode() {
        assert_eq!(AUTOSTART_ARGS, &["--server"]);
        // ビルダーに渡した引数と名前・パスがそのまま登録内容になる (登録はしない)。
        let l = builder("/opt/crateforge/crateforge").build().unwrap();
        assert_eq!(l.get_app_name(), APP_NAME);
        assert_eq!(l.get_args(), &["--server".to_string()]);
        assert!(l.get_app_path().ends_with("crateforge"));
    }
}

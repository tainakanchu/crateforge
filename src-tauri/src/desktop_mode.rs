//! デスクトップ (Tauri) の起動のしかた: 通常起動とトレイ常駐 (#88 P1b)。
//!
//! - 通常起動: setup でメインウィンドウ (label `main`) を作る。閉じたら終了 (従来どおり)。
//! - トレイ常駐 (`crateforge --server` を表示のある環境で起動): ウィンドウを作らず、トレイアイコンを出す。
//!   API サーバーは設定の「有効」に関係なく起動し、`AppCtx` の mode は `Server`。ウィンドウを
//!   閉じても (WebView は破棄して) プロセスは残る。トレイの「終了」で API サーバーを止めて終わる。
//! - どちらも 2 回目の起動 (single-instance) は既存のプロセスへ転送される。`--server` 付きなら
//!   何もしない、それ以外ならメインウィンドウを開く (無ければ作る)。
//!
//! メインウィンドウの属性は `tauri.conf.json` の `app.windows` (label `main`、`create: false`) に置き、
//! Tauri の自動生成と同じ `WebviewWindowBuilder::from_config` で作る (通常起動の見た目を変えないため)。

use std::path::PathBuf;
use std::sync::Mutex;

use tauri::{AppHandle, Manager, WebviewWindow, WebviewWindowBuilder};

use crate::cli::{DesktopLaunch, ServerArgs};
use crate::server_mode::AppDirs;

/// メインウィンドウの label。capabilities (`default.json`) の `windows` と一致させる。
pub const MAIN_WINDOW: &str = "main";

/// 起動のしかた (managed state)。
pub struct LaunchState {
    /// トレイ常駐モードなら `--server` のオプション。通常起動は `None`。
    pub server: Option<ServerArgs>,
    /// `--data-dir` を解決したディレクトリ。無ければ Tauri の path API の場所。
    pub data_dirs: Option<AppDirs>,
}

impl LaunchState {
    pub fn from_launch(launch: DesktopLaunch) -> Result<Self, String> {
        let data_dirs = match launch.data_dir.as_deref() {
            Some(dir) => Some(crate::server_mode::resolve_dirs(Some(dir))?),
            None => None,
        };
        Ok(Self {
            server: launch.server,
            data_dirs,
        })
    }

    pub fn is_tray(&self) -> bool {
        self.server.is_some()
    }

    /// `--data-dir` で起動したときの window-state の保存先 (絶対パス)。プラグインは
    /// `app_config_dir().join(filename)` に保存するので、絶対パスを渡すとそこに置かれる。
    pub fn window_state_file(&self) -> Option<PathBuf> {
        self.data_dirs
            .as_ref()
            .map(|d| d.data.join(".window-state.json"))
    }
}

/// setup を最後まで終えた印 (managed state)。`server.lock` が取れずに起動を止めたときは無い。
/// 終了時の保存 (再生キューなど) は、これがあるときだけ行う (空の状態で上書きしないため)。
pub struct SetupDone;

/// 起動中ずっと持っておく `server.lock` (managed state)。プロセスが終われば OS が離す。
pub struct DataDirLock(#[allow(dead_code)] pub std::fs::File);

/// トレイアイコン (managed state。持っておくだけ)。
pub struct Tray(#[allow(dead_code)] pub tauri::tray::TrayIcon);

/// 最後のウィンドウが閉じた (`RunEvent::ExitRequested`) ときに終了を止めるか。
/// トレイ常駐では、ウィンドウを閉じただけ (`code` が `None`) ならプロセスを残す。
/// `app.exit(n)` (トレイの「終了」など) は `code` が `Some` なので止めない。通常起動は従来どおり止めない。
pub fn should_prevent_exit(tray: bool, code: Option<i32>) -> bool {
    tray && code.is_none()
}

/// 2 回目の起動 (single-instance で転送された argv) への対応。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecondInstance {
    /// `--server` 付き: サーバーは既に動いているので何もしない。
    Ignore,
    /// メインウィンドウを開き (無ければ作り)、「このアプリで開く」のファイルを受け取る。
    OpenWindow,
}

/// 2 回目の起動の argv (`argv[0]` は実行ファイル) を振り分ける。
pub fn classify_second_instance(argv: &[String]) -> SecondInstance {
    if argv.iter().skip(1).any(|a| a == "--server") {
        SecondInstance::Ignore
    } else {
        SecondInstance::OpenWindow
    }
}

/// メインウィンドウを作る (`tauri.conf.json` の label `main` の設定で)。
pub fn create_main_window(app: &AppHandle) -> Result<WebviewWindow, String> {
    let cfg = app
        .config()
        .app
        .windows
        .iter()
        .find(|w| w.label == MAIN_WINDOW)
        .cloned()
        .ok_or_else(|| "tauri.conf.json has no \"main\" window".to_string())?;
    let mut builder = WebviewWindowBuilder::from_config(app, &cfg).map_err(|e| e.to_string())?;
    // `--data-dir` で起動したときは、WebView のデータ (localStorage など) もその下に置く。
    if let Some(dirs) = app
        .try_state::<LaunchState>()
        .and_then(|s| s.data_dirs.clone())
    {
        builder = builder.data_directory(dirs.data.join("webview"));
    }
    let window = builder.build().map_err(|e| e.to_string())?;
    // Windows の SMTC はメインウィンドウの HWND に結び付くので、ウィンドウを作り直したら初期化し直す。
    #[cfg(target_os = "windows")]
    if app.try_state::<SetupDone>().is_some() && !crate::smtc::is_initialized(app) {
        if let Err(e) = crate::smtc::init(app) {
            crate::logging::write_line("warn", &format!("SMTC init failed (non-fatal): {e}"));
        }
    }
    Ok(window)
}

/// メインウィンドウを前面に出す。無ければ作る (トレイ常駐で閉じたあと・ウィンドウ無しで起動したとき)。
pub fn show_main_window(app: &AppHandle) {
    let window = match app.get_webview_window(MAIN_WINDOW) {
        Some(w) => w,
        None => match create_main_window(app) {
            Ok(w) => w,
            Err(e) => {
                crate::logging::write_line("error", &format!("cannot open the main window: {e}"));
                crate::elog!("crateforge: cannot open the main window: {e}");
                return;
            }
        },
    };
    let _ = window.unminimize();
    let _ = window.show();
    let _ = window.set_focus();
}

/// メインウィンドウが破棄されたとき (トレイ常駐で閉じたとき)。次に開くウィンドウのフロントが
/// 「このアプリで開く」のファイルをマウント時に取り出せるよう、受け取りの状態を戻す。
pub fn on_main_window_destroyed(app: &AppHandle) {
    if let Some(p) = app.try_state::<crate::open_with::PendingOpen>() {
        p.frontend_gone();
    }
    #[cfg(target_os = "windows")]
    crate::smtc::shutdown(app);
}

/// トレイの「終了」: API サーバーを止めてから終了する。`ServerControl::stop` は最大 3 秒待つので、
/// イベントループ (メインスレッド) を止めないよう別スレッドで行う。
pub fn quit(app: &AppHandle) {
    let app = app.clone();
    std::thread::spawn(move || {
        let ctrl = app
            .try_state::<Mutex<Option<crate::api::ServerControl>>>()
            .and_then(|s| s.lock().ok().and_then(|mut g| g.take()));
        if let Some(c) = ctrl {
            c.stop();
        }
        crate::logging::write_line("info", "server mode (tray) stopped from the tray menu");
        app.exit(0);
    });
}

/// トレイアイコンを作る。メニューは「ウィンドウを開く」「終了」。左クリックでもウィンドウを開く
/// (Linux の AppIndicator はクリックを通知しないのでメニューから)。
fn build_tray(app: &AppHandle) -> Result<tauri::tray::TrayIcon, String> {
    use tauri::menu::{Menu, MenuItem};
    use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

    let open = MenuItem::with_id(app, "open", "ウィンドウを開く", true, None::<&str>)
        .map_err(|e| e.to_string())?;
    let quit_item =
        MenuItem::with_id(app, "quit", "終了", true, None::<&str>).map_err(|e| e.to_string())?;
    let menu = Menu::with_items(app, &[&open, &quit_item]).map_err(|e| e.to_string())?;
    let mut builder = TrayIconBuilder::with_id("crateforge")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .tooltip("Crateforge（サーバー）")
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => show_main_window(app),
            "quit" => quit(app),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main_window(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app).map_err(|e| e.to_string())
}

/// トレイアイコンを出す。失敗してもサーバーは続ける (ログに残す)。Linux では AppIndicator の
/// ライブラリが無いと tray-icon が panic するので、それも失敗として扱う。
pub fn install_tray(app: &AppHandle) {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| build_tray(app)))
        .unwrap_or_else(|_| Err("tray icon creation panicked".into()));
    match result {
        Ok(tray) => {
            crate::logging::write_line("info", "tray icon created");
            app.manage(Tray(tray));
        }
        Err(e) => {
            let msg = format!(
                "cannot create the tray icon ({e}); the server keeps running. Open the window by starting crateforge again, or stop it with Ctrl+C"
            );
            crate::logging::write_line("warn", &msg);
            crate::elog!("crateforge: {msg}");
        }
    }
}

/// トレイ常駐のペアリング要求の知らせ方: 標準出力とログには常に (ヘッドレスと同じ行) 出し、
/// メインウィンドウが無いときは OS 通知も出す (ウィンドウがあればフロントの承認ダイアログが出る)。
/// 通知を出せなければ、標準出力とログだけになる。
pub fn spawn_pairing_notifier(app: &AppHandle, ctx: &crate::app_ctx::AppCtx) {
    let mut events = ctx.events.subscribe();
    let app = app.clone();
    crate::rt::spawn(async move {
        use tokio::sync::broadcast::error::RecvError;
        loop {
            match events.recv().await {
                Ok(ev) if ev.event == "pairing-requested" => {
                    let line = crate::server_mode::pairing_request_line(&ev.data);
                    crate::logging::write_line("info", &line);
                    crate::server_mode::say(&line);
                    if app.get_webview_window(MAIN_WINDOW).is_none() {
                        notify_pairing(&app, &ev.data);
                    }
                }
                Ok(_) | Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => break,
            }
        }
    });
}

fn notify_pairing(app: &AppHandle, data: &serde_json::Value) {
    use tauri_plugin_notification::NotificationExt;
    let code = data["code"].as_str().unwrap_or("");
    let device = data["deviceName"]
        .as_str()
        .filter(|d| !d.trim().is_empty())
        .unwrap_or("不明な端末");
    // 端末名は相手の申告なので、制御文字を落として短くする。
    let device: String = device
        .chars()
        .filter(|c| !c.is_control())
        .take(40)
        .collect();
    let body = format!(
        "「{device}」が接続しようとしています（コード {code}）。トレイの「ウィンドウを開く」か crateforge pair approve {code} で承認します。"
    );
    if let Err(e) = app
        .notification()
        .builder()
        .title("Crateforge: ペアリングの要求")
        .body(body)
        .show()
    {
        crate::logging::write_line("warn", &format!("pairing notification failed: {e}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(a: &[&str]) -> Vec<String> {
        std::iter::once("crateforge")
            .chain(a.iter().copied())
            .map(String::from)
            .collect()
    }

    #[test]
    fn exit_on_close_only_in_normal_mode() {
        // 通常起動: 最後のウィンドウを閉じたら終了 (従来どおり)。
        assert!(!should_prevent_exit(false, None));
        assert!(!should_prevent_exit(false, Some(0)));
        // トレイ常駐: 閉じただけなら残る。app.exit (トレイの「終了」) は止めない。
        assert!(should_prevent_exit(true, None));
        assert!(!should_prevent_exit(true, Some(0)));
        assert!(!should_prevent_exit(true, Some(1)));
    }

    #[test]
    fn second_instance_routing() {
        use SecondInstance::*;
        assert_eq!(classify_second_instance(&argv(&[])), OpenWindow);
        assert_eq!(classify_second_instance(&argv(&["/m/a.flac"])), OpenWindow);
        assert_eq!(
            classify_second_instance(&argv(&["--data-dir", "/tmp/cf"])),
            OpenWindow
        );
        assert_eq!(classify_second_instance(&argv(&["--server"])), Ignore);
        assert_eq!(
            classify_second_instance(&argv(&["--port", "0", "--server", "--lan"])),
            Ignore
        );
        // argv[0] は実行ファイル (名前が --server でも見ない)。
        assert_eq!(
            classify_second_instance(&["--server".to_string()]),
            OpenWindow
        );
    }

    #[test]
    fn main_window_config_is_unchanged() {
        // 通常起動の見た目を変えないよう、メインウィンドウの属性を固定する。Tauri の自動生成は止めて
        // (`create: false`)、setup / 2 回目の起動 / トレイから `from_config` で作る。
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let windows = conf["app"]["windows"].as_array().unwrap();
        assert_eq!(windows.len(), 1);
        let w = &windows[0];
        assert_eq!(w["label"], MAIN_WINDOW);
        assert_eq!(w["create"], false);
        assert_eq!(w["title"], "Crateforge");
        assert_eq!(w["width"], 1280);
        assert_eq!(w["height"], 800);
        assert_eq!(w["minWidth"], 1024);
        assert_eq!(w["minHeight"], 600);
        // capabilities (default.json) はこの label を前提にしている。
        let cap: serde_json::Value =
            serde_json::from_str(include_str!("../capabilities/default.json")).unwrap();
        assert_eq!(cap["windows"][0], MAIN_WINDOW);
    }

    #[test]
    fn data_dir_lock_excludes_headless_server() {
        // デスクトップとヘッドレスは同じ server.lock を取る: 片方が持っていればもう片方は取れない。
        let dir = tempfile::tempdir().unwrap();
        let desktop = crate::server_mode::acquire_lock(dir.path()).unwrap();
        assert!(desktop.is_some());
        assert!(crate::server_mode::acquire_lock(dir.path())
            .unwrap()
            .is_none());
        drop(desktop);
        assert!(crate::server_mode::acquire_lock(dir.path())
            .unwrap()
            .is_some());
    }
}

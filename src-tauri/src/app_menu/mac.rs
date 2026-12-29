//! メニューバーを作り、選ばれた項目を実行する (macOS)。

use std::sync::Mutex;

use tauri::menu::{
    AboutMetadata, IsMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu, HELP_SUBMENU_ID,
    WINDOW_SUBMENU_ID,
};
use tauri::{AppHandle, Emitter, Manager, Wry};

use super::logic::{self, CommandGate, CommandItem, MenuAction};
use crate::commands::now_playing::{open_assist_window, ASSIST_WINDOW};
use crate::desktop_mode::{show_main_window, SetupDone, MAIN_WINDOW};
use crate::smtc::{NowPlaying, LABEL_NEXT, LABEL_PREVIOUS};

/// フロントへ渡すイベント名 (payload: コマンドの id)。
const MENU_COMMAND_EVENT: &str = "menu-command";

const USER_GUIDE_URL: &str = "https://tainakanchu.github.io/crateforge/docs/";

/// メニューバーのうち、あとから書き換える項目と、フロントへの受け渡し (managed state)。
#[derive(Default)]
pub struct AppMenu {
    items: Mutex<Option<LiveItems>>,
    gate: Mutex<CommandGate>,
}

#[derive(Clone)]
struct LiveItems {
    toggle: MenuItem<Wry>,
    /// メインウィンドウがあるあいだだけ選べる項目 (シャッフル・リピート)。
    modes: Vec<MenuItem<Wry>>,
}

/// メニューバーを作る (`Builder::menu`。起動時に 1 回、メインスレッドで呼ばれる)。
/// 作れなければログに残し、Tauri の既定のメニューにする (コピー・貼り付けに要るので、無しにはしない)。
pub fn build(app: &AppHandle) -> tauri::Result<Menu<Wry>> {
    build_menu(app).or_else(|e| {
        crate::elog!("crateforge: cannot build the menu bar, using the default one: {e}");
        Menu::default(app)
    })
}

fn build_menu(app: &AppHandle) -> tauri::Result<Menu<Wry>> {
    let command = |i: &CommandItem, enabled: bool| {
        MenuItem::with_id(app, i.id(), i.label, enabled, i.accelerator)
    };
    let action = |id: &str, label: &str, accelerator: Option<&str>| {
        MenuItem::with_id(app, id, label, true, accelerator)
    };
    let separator = || PredefinedMenuItem::separator(app);
    // 区切り線で分けた項目を、メニューの末尾に足す。`leading` なら先頭にも区切り線を入れる。
    let append_groups =
        |menu: &Submenu<Wry>, groups: &[&[CommandItem]], leading: bool| -> tauri::Result<()> {
            for (n, group) in groups.iter().enumerate() {
                if leading || n > 0 {
                    menu.append(&separator()?)?;
                }
                for i in *group {
                    menu.append(&command(i, true)?)?;
                }
            }
            Ok(())
        };
    let submenu = |id: &str, label: &str, items: &[&dyn IsMenuItem<Wry>]| {
        Submenu::with_id_and_items(app, id, label, true, items)
    };

    let info = app.package_info();
    let about = AboutMetadata {
        name: Some(info.name.clone()),
        version: Some(info.version.to_string()),
        copyright: app.config().bundle.copyright.clone(),
        ..Default::default()
    };
    // 先頭のメニューの見出しは、ここの文字ではなくアプリ名 (CFBundleName) になる。
    let app_menu = submenu(
        "menubar:app",
        "Crateforge",
        &[
            &PredefinedMenuItem::about(app, Some("Crateforge について"), Some(about))?,
            &separator()?,
            &command(&logic::SETTINGS, true)?,
            &separator()?,
            &PredefinedMenuItem::services(app, Some("サービス"))?,
            &separator()?,
            &PredefinedMenuItem::hide(app, Some("Crateforge を隠す"))?,
            &PredefinedMenuItem::hide_others(app, Some("ほかを隠す"))?,
            &PredefinedMenuItem::show_all(app, Some("すべてを表示"))?,
            &separator()?,
            &PredefinedMenuItem::quit(app, Some("Crateforge を終了"))?,
        ],
    )?;

    let file = submenu("menubar:file", "ファイル", &[])?;
    append_groups(&file, logic::FILE, false)?;
    file.append(&separator()?)?;
    file.append(&action(
        logic::ID_CLOSE_WINDOW,
        "ウィンドウを閉じる",
        Some("CmdOrCtrl+w"),
    )?)?;

    let edit = submenu(
        "menubar:edit",
        "編集",
        &[
            &PredefinedMenuItem::undo(app, Some("取り消す"))?,
            &PredefinedMenuItem::redo(app, Some("やり直す"))?,
            &separator()?,
            &PredefinedMenuItem::cut(app, Some("カット"))?,
            &PredefinedMenuItem::copy(app, Some("コピー"))?,
            &PredefinedMenuItem::paste(app, Some("ペースト"))?,
            &PredefinedMenuItem::select_all(app, Some("すべてを選択"))?,
        ],
    )?;
    append_groups(&edit, logic::EDIT, true)?;

    let toggle = action(
        logic::ID_TOGGLE,
        crate::smtc::now_playing(app).toggle_label(),
        None,
    )?;
    let modes = logic::PLAYBACK_MODES
        .iter()
        .map(|i| command(i, false))
        .collect::<tauri::Result<Vec<_>>>()?;
    let playback = submenu(
        "menubar:playback",
        "再生",
        &[
            &toggle,
            &action(logic::ID_PREVIOUS, LABEL_PREVIOUS, None)?,
            &action(logic::ID_NEXT, LABEL_NEXT, None)?,
            &separator()?,
        ],
    )?;
    for item in &modes {
        playback.append(item)?;
    }

    let view = submenu("menubar:view", "表示", &[])?;
    append_groups(&view, logic::VIEW, false)?;
    view.append(&separator()?)?;
    view.append(&PredefinedMenuItem::fullscreen(
        app,
        Some("フルスクリーンにする"),
    )?)?;

    // この 2 つの id のメニューは、Tauri が OS の「ウィンドウ」「ヘルプ」として登録する。
    let window = submenu(
        WINDOW_SUBMENU_ID,
        "ウィンドウ",
        &[
            &PredefinedMenuItem::minimize(app, Some("しまう"))?,
            &PredefinedMenuItem::maximize(app, Some("拡大 / 縮小"))?,
            &separator()?,
            &action(logic::ID_MAIN_WINDOW, "メインウィンドウを表示", None)?,
            &action(logic::ID_ASSIST_WINDOW, "DJ アシストを開く", None)?,
            &separator()?,
            &PredefinedMenuItem::bring_all_to_front(app, Some("すべてを手前に移動"))?,
        ],
    )?;
    let help = submenu(
        HELP_SUBMENU_ID,
        "ヘルプ",
        &[
            &action(logic::ID_USER_GUIDE, "Crateforge ユーザーガイド", None)?,
            &command(&logic::HELP, true)?,
        ],
    )?;

    let menu = Menu::with_items(
        app,
        &[&app_menu, &file, &edit, &playback, &view, &window, &help],
    )?;
    if let Some(state) = app.try_state::<AppMenu>() {
        *state.items.lock().unwrap_or_else(|e| e.into_inner()) = Some(LiveItems { toggle, modes });
    }
    Ok(menu)
}

/// 項目を取り出す。ロックを離してから書き換える (OS を呼ぶあいだロックを握らない)。
fn live_items(app: &AppHandle) -> Option<LiveItems> {
    let state = app.try_state::<AppMenu>()?;
    let items = state.items.lock().unwrap_or_else(|e| e.into_inner());
    items.clone()
}

/// 「再生」/「一時停止」を合わせる。メインスレッドで呼ぶ。
pub fn update(app: &AppHandle, np: &NowPlaying) {
    if let Some(items) = live_items(app) {
        let _ = items.toggle.set_text(np.toggle_label());
    }
}

/// メインウィンドウができた / 無くなった。
pub fn set_main_window_open(app: &AppHandle, open: bool) {
    if !open {
        if let Some(state) = app.try_state::<AppMenu>() {
            state
                .gate
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .frontend_gone();
        }
    }
    if let Some(items) = live_items(app) {
        for item in &items.modes {
            let _ = item.set_enabled(open);
        }
    }
}

/// フロントが `menu-command` の購読を始めた。それより前に選ばれたコマンドを返す。
pub fn frontend_ready(app: &AppHandle) -> Option<&'static str> {
    app.try_state::<AppMenu>()?
        .gate
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .frontend_ready()
}

/// メニューバーの項目が選ばれたとき (メインスレッド)。メニューバーの項目でなければ `false`。
pub fn on_menu_event(app: &AppHandle, id: &str) -> bool {
    if !logic::is_menu_bar_id(id) {
        return false;
    }
    // ヘッドレスのサーバーが動いていて起動を止めたとき (エラーのダイアログだけ出ている) は何も初期化して
    // いないので、ウィンドウを開かない。
    if app.try_state::<SetupDone>().is_none() {
        return true;
    }
    match logic::action_for_id(id) {
        Some(MenuAction::Media(action)) => crate::smtc::dispatch(app, action),
        Some(MenuAction::Command {
            command,
            show_window,
        }) => run_command(app, command, show_window),
        Some(MenuAction::CloseWindow) => close_key_window(app),
        Some(MenuAction::ShowMainWindow) => show_main_window(app),
        Some(MenuAction::OpenAssist) => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                if let Err(e) = open_assist_window(app).await {
                    crate::logging::write_line("error", &format!("cannot open DJ assist: {e}"));
                }
            });
        }
        Some(MenuAction::OpenUserGuide) => open_user_guide(),
        None => {}
    }
    true
}

fn run_command(app: &AppHandle, command: &'static str, show_window: bool) {
    if show_window {
        show_main_window(app);
    }
    // ウィンドウを作れなかったときに溜めると、次に開いたときに突然動いてしまう。
    if app.get_webview_window(MAIN_WINDOW).is_none() {
        return;
    }
    let Some(state) = app.try_state::<AppMenu>() else {
        return;
    };
    let ready = state
        .gate
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .offer(command);
    if let Some(command) = ready {
        let _ = app.emit_to(MAIN_WINDOW, MENU_COMMAND_EVENT, command);
    }
}

/// 「ウィンドウを閉じる」(Cmd+W): 手前のウィンドウを、赤いボタンと同じ経路で閉じる。
/// DJ アシストは枠が無く、OS の標準の項目 (`performClose:`) では閉じられず警告音が鳴るだけなので、
/// Tauri から閉じる。
fn close_key_window(app: &AppHandle) {
    if let Some(assist) = app.get_webview_window(ASSIST_WINDOW) {
        if assist.is_focused().unwrap_or(false) {
            let _ = assist.close();
            return;
        }
    }
    crate::mac_native::guard("close window", (), || {
        let Some(mtm) = objc2_foundation::MainThreadMarker::new() else {
            return;
        };
        let ns_app = objc2_app_kit::NSApplication::sharedApplication(mtm);
        if let Some(window) = ns_app.keyWindow() {
            window.performClose(None);
        }
    });
}

fn open_user_guide() {
    // `open` はすぐ終わるが、終了を待つ (ゾンビにしない) ため別スレッドで。
    std::thread::spawn(|| {
        let opened = std::process::Command::new("/usr/bin/open")
            .arg(USER_GUIDE_URL)
            .status();
        if !opened.is_ok_and(|s| s.success()) {
            crate::logging::write_line("warn", "cannot open the user guide");
        }
    });
}

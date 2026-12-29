//! macOS のメニューバー (画面の上端の「ファイル」「編集」…)。Windows / Linux には無い。
//!
//! - 再生の操作は OS のメディアコントロールと同じキュー (`smtc::dispatch`) で処理する
//!   (ウィンドウが無くても動く)。
//! - 画面の操作は、メインウィンドウを前面に出してから (無ければ作って) フロントのコマンド
//!   (`src/commands/`) を実行する。フロントの準備ができるまでは溜める ([`logic::CommandGate`])。
//! - 終了 (Cmd+Q)・隠す・コピーなどは OS の標準の項目 (Predefined) を使う。編集メニューの
//!   コピー・貼り付けは、WKWebView の文字入力が使うので外せない。

#[cfg(any(target_os = "macos", test))]
mod logic;
#[cfg(target_os = "macos")]
mod mac;

#[cfg(target_os = "macos")]
pub use mac::{build, frontend_ready, on_menu_event, set_main_window_open, update, AppMenu};

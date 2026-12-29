//! macOS の Dock のアイコンのメニュー (右クリック / 長押し)。OS の項目 (オプション・終了など) の上に、
//! 今の曲 (選べない) と「再生」/「一時停止」「前の曲」「次の曲」を出す。
//!
//! 操作は OS のメディアコントロールと同じキュー (`smtc::dispatch`) で処理する。best-effort で、
//! 付けられなくてもログに残すだけ (Dock のメニューが OS の項目だけになる)。

#[cfg(any(target_os = "macos", test))]
mod logic;
#[cfg(target_os = "macos")]
mod mac;

#[cfg(target_os = "macos")]
pub use mac::{install, log_status};

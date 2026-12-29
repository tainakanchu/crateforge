//! Windows のタスクバーのボタン (アイコンにマウスを乗せると出るプレビューの下の
//! 前の曲 / 再生・一時停止 / 次の曲)。
//!
//! ボタンはメインウィンドウのタスクバーボタンに付くので、ウィンドウがあるあいだだけ出る
//! (閉じてトレイに残っているあいだは、トレイのメニューとメディアキーで操作する)。
//! 操作は OS のメディアコントロールと同じキュー (`smtc::dispatch`) で処理する。
//!
//! すべて best-effort: 失敗してもログに残すだけで、ウィンドウは普通に開く。
//!
//! OS に触れない部分 (ボタンの対応・絵柄) はどの OS でもテストできるよう分けてある。

#[cfg(any(target_os = "windows", test))]
mod glyph;
#[cfg(any(target_os = "windows", test))]
mod logic;
#[cfg(target_os = "windows")]
mod win;

#[cfg(target_os = "windows")]
pub use win::{attach, update};

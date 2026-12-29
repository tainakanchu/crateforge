//! AppleScript から再生を操作し、今の曲を読む (macOS)。用語は `macos/Crateforge.sdef` にあり、
//! Apple の「ミュージック」と同じ書き方で使える。
//!
//! App Intents (ショートカット App の専用アクション) は使わない: Apple が発行した証明書 (Team ID) で
//! 署名したアプリでないと登録されないため。ショートカットからは「AppleScript を実行」で呼ぶ。

#[cfg(any(target_os = "macos", test))]
mod logic;
#[cfg(target_os = "macos")]
mod mac;

#[cfg(target_os = "macos")]
pub use mac::register;

//! macOS の Objective-C を直接呼ぶところの共通部分。

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::OnceLock;

use tauri::AppHandle;

/// Objective-C から呼ばれる側 (引数でアプリを受け取れない) が使う。
static APP: OnceLock<AppHandle> = OnceLock::new();

/// Tauri のアプリを作ったら 1 回呼ぶ。
pub fn set_app(app: &AppHandle) {
    let _ = APP.set(app.clone());
}

pub fn app() -> Option<&'static AppHandle> {
    APP.get()
}

/// `body` を動かし、Rust の panic と Objective-C の例外をここで止める。どちらも Objective-C 側へ
/// 巻き戻してはいけない (アプリごと落ちる)。止めたらログに残して `fallback` を返す。
pub fn guard<R>(what: &str, fallback: R, body: impl FnOnce() -> R) -> R {
    // 内側が Objective-C の例外、外側が Rust の panic (objc2 の `catch` は panic を素通しする)。
    match catch_unwind(AssertUnwindSafe(|| {
        objc2::exception::catch(AssertUnwindSafe(body))
    })) {
        Ok(Ok(value)) => value,
        Ok(Err(exception)) => {
            let reason = exception.map_or_else(|| "nil".to_string(), |e| e.to_string());
            crate::logging::write_line("warn", &format!("{what}: Objective-C exception: {reason}"));
            fallback
        }
        Err(_) => {
            // 内容は panic フックがログに書いている。
            crate::logging::write_line("warn", &format!("{what}: panicked"));
            fallback
        }
    }
}

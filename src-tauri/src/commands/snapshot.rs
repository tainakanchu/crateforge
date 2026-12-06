//! ライブラリのスナップショット書き出しコマンド (#274)。
//!
//! 形式・書き出し・同期の本体は [`crate::library_snapshot`]。

use std::path::PathBuf;

use tauri::AppHandle;

use crate::commands::library::open_db;
use crate::library_snapshot::{self, SnapshotResult, SnapshotSync};

/// ライブラリのスナップショットを `root` へ書き出し、`sync` ("none" | "git") で同期する。
/// `auto` のときは前回の試行 (失敗も含む) から 30 分未満、または別の書き出しの実行中ならスキップして
/// `skipped: true` を返す。
#[tauri::command(async)]
pub fn export_library_snapshot(
    app: AppHandle,
    root: String,
    sync: String,
    auto: bool,
) -> Result<SnapshotResult, String> {
    let sync = SnapshotSync::parse(&sync)?;
    let db = open_db(&app)?;
    library_snapshot::export(&db, &PathBuf::from(root), sync, auto)
}

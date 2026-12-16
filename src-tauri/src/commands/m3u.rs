//! M3U / M3U8 プレイリストの取り込みと書き出し (#290)。処理の本体は `crate::m3u`。

use std::path::Path;

use serde::Serialize;
use tauri::AppHandle;

use crate::commands::activity;
use crate::commands::library::open_db;
use crate::m3u::library::{self as m3u_library, ExportReport, FailedEntry};
use crate::m3u::parser;
use crate::m3u::writer::PathMode;
use crate::models::Playlist;

/// `import_m3u_playlist` の結果。
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct M3uImportReport {
    /// 作ったプレイリスト。入れる曲が 1 曲も無ければ作らない (None)。
    pub playlist: Option<Playlist>,
    /// ファイルの曲の行の数 (URL を除く)。
    pub entries: usize,
    /// ライブラリにあった曲の数。
    pub matched: usize,
    /// 新たにライブラリへ取り込んだ曲の数。
    pub imported: usize,
    /// 見つからなかった曲のパス。
    pub missing: Vec<String>,
    /// 取り込めなかった曲 (対応していない形式・読めないファイル)。
    pub failed: Vec<FailedEntry>,
    /// 取り込まなかった URL (http / https など)。
    pub skipped_urls: Vec<String>,
    /// 判定した文字コード。
    pub encoding: String,
}

/// M3U / M3U8 から新しいプレイリストを作る。ライブラリに無い曲は (ファイルがあれば) 取り込む。
/// プレイリストの名前はファイルの `#PLAYLIST:`、無ければファイル名 (拡張子なし)。
/// 操作履歴には「プレイリストの作成」1 件として残す (取り消すとプレイリストを消す。取り込んだ曲は残る)。
#[tauri::command(async)]
pub fn import_m3u_playlist(
    app: AppHandle,
    path: String,
    activity_group: Option<String>,
) -> Result<M3uImportReport, String> {
    let file = Path::new(&path);
    let parsed = parser::parse_file(file)?;
    if parsed.entries.is_empty() && parsed.skipped_urls.is_empty() {
        return Err("プレイリストに曲がありません".to_string());
    }
    let db = open_db(&app)?;
    let resolved = m3u_library::resolve_entries(&db, &parsed)?;

    let playlist = if resolved.track_ids.is_empty() {
        None
    } else {
        let name = parsed
            .name
            .clone()
            .or_else(|| file.file_stem().map(|s| s.to_string_lossy().into_owned()))
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| "M3U".to_string());
        // 作成と曲の追加を 1 件の記録にまとめる (同じ group で合流させる)。
        let group = activity_group
            .filter(|g| !g.trim().is_empty())
            .unwrap_or_else(|| format!("m3u-{}", chrono::Utc::now().timestamp_micros()));
        let created = db
            .create_playlist(&name, None, false)
            .map_err(|e| e.to_string())?;
        let mut journal = activity::journal(Some(group.clone()));
        journal.created_playlist(&db, &created);
        activity::commit(&app, &db, journal);
        let mut journal = activity::journal(Some(group));
        journal
            .playlist_tracks(&db, created.playlist_id, || {
                db.add_tracks_to_playlist(created.playlist_id, &resolved.track_ids)
            })
            .map_err(|e| e.to_string())?;
        activity::commit(&app, &db, journal);
        db.get_playlist(created.playlist_id)
            .map_err(|e| e.to_string())?
            .or(Some(created))
    };

    Ok(M3uImportReport {
        playlist,
        entries: parsed.entries.len(),
        matched: resolved.matched,
        imported: resolved.imported,
        missing: resolved.missing,
        failed: resolved.failed,
        skipped_urls: parsed.skipped_urls,
        encoding: parsed.encoding.to_string(),
    })
}

/// プレイリスト (スマートはいまの評価結果) を M3U8 (UTF-8) で書き出す。
/// `relative_paths` が true なら書き出し先フォルダからの相対パス (別ドライブの曲だけ絶対パス)。
#[tauri::command(async)]
pub fn export_playlist_m3u(
    app: AppHandle,
    playlist_id: i64,
    output_path: String,
    relative_paths: bool,
) -> Result<ExportReport, String> {
    let db = open_db(&app)?;
    let mode = if relative_paths {
        PathMode::Relative
    } else {
        PathMode::Absolute
    };
    m3u_library::export_playlist(&db, playlist_id, &output_path, mode)
}

use base64::Engine;
use tauri::AppHandle;

use crate::artwork;
use crate::commands::activity;
use crate::commands::library::open_db;
use crate::db::Database;

/// 指定トラック群のカバーアートを `data` で差し替える。成功件数を返す。
/// 操作履歴には Undo 不可として記録する (画像は保存しない)。
fn apply(app: &AppHandle, db: &Database, track_ids: &[i64], data: Vec<u8>, group: Option<String>) -> usize {
    let mut done: Vec<i64> = Vec::new();
    for id in track_ids {
        if let Ok(Some(t)) = db.get_track_by_track_id(*id) {
            if let Some(path) = t.location_path {
                if !path.is_empty() && artwork::set_picture(&path, data.clone()).is_ok() {
                    done.push(*id);
                }
            }
        }
    }
    let mut journal = activity::journal(group);
    journal.artwork_changed(db, &done, false);
    activity::commit(app, db, journal);
    done.len()
}

/// base64 画像データ (クリップボードからの PNG など) をカバーアートに設定する。
#[tauri::command]
pub fn set_artwork_from_data(
    app: AppHandle,
    track_ids: Vec<i64>,
    data_base64: String,
    activity_group: Option<String>,
) -> Result<usize, String> {
    let db = open_db(&app)?;
    let data = base64::engine::general_purpose::STANDARD
        .decode(data_base64.as_bytes())
        .map_err(|e| format!("Invalid image data: {}", e))?;
    Ok(apply(&app, &db, &track_ids, data, activity_group))
}

/// 画像ファイルを読み込んでカバーアートに設定する。
#[tauri::command]
pub fn set_artwork_from_file(
    app: AppHandle,
    track_ids: Vec<i64>,
    path: String,
    activity_group: Option<String>,
) -> Result<usize, String> {
    let db = open_db(&app)?;
    let data = std::fs::read(&path).map_err(|e| format!("Reading image failed: {}", e))?;
    Ok(apply(&app, &db, &track_ids, data, activity_group))
}

/// 指定トラック群のカバーアートを削除する。成功件数を返す。
#[tauri::command]
pub fn remove_artwork(
    app: AppHandle,
    track_ids: Vec<i64>,
    activity_group: Option<String>,
) -> Result<usize, String> {
    let db = open_db(&app)?;
    let mut done: Vec<i64> = Vec::new();
    for id in &track_ids {
        if let Ok(Some(t)) = db.get_track_by_track_id(*id) {
            if let Some(path) = t.location_path {
                if !path.is_empty() && artwork::remove_cover(&path).is_ok() {
                    done.push(*id);
                }
            }
        }
    }
    let mut journal = activity::journal(activity_group);
    journal.artwork_changed(&db, &done, true);
    activity::commit(&app, &db, journal);
    Ok(done.len())
}

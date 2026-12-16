use base64::Engine;
use tauri::AppHandle;

use crate::artwork;
use crate::commands::activity;
use crate::commands::library::open_db;
use crate::db::Database;

/// 指定トラック群のファイルにカバーアートを書き込み、成功した track_id を返す。
/// 書き込み後のファイルサイズは file_size_bytes に追従させる (#291)。
/// 操作履歴への記録は呼び出し側 (`apply`) が行う。
fn write_artwork(db: &Database, track_ids: &[i64], data: Vec<u8>) -> Vec<i64> {
    let mut done: Vec<i64> = Vec::new();
    for id in track_ids {
        if let Ok(Some(t)) = db.get_track_by_track_id(*id) {
            if let Some(path) = t.location_path {
                if !path.is_empty() && artwork::set_picture(&path, data.clone()).is_ok() {
                    let _ = db.record_file_size_after_write(*id, &path);
                    done.push(*id);
                }
            }
        }
    }
    done
}

/// 指定トラック群のカバーアートを `data` で差し替える。成功件数を返す。
/// 操作履歴には Undo 不可として記録する (画像は保存しない)。
fn apply(
    app: &AppHandle,
    db: &Database,
    track_ids: &[i64],
    data: Vec<u8>,
    group: Option<String>,
) -> usize {
    let done = write_artwork(db, track_ids, data);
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
                    let _ = db.record_file_size_after_write(*id, &path);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::itunes_xml::writer::path_to_file_url;

    /// #291: アートワークを差し替えてサイズが変わっても file_size_bytes が追従し、
    /// 次の技術情報の一括再読み取りで不一致扱いにならない。
    #[test]
    fn artwork_write_keeps_file_size_in_sync() {
        let tmp = tempfile::TempDir::new().unwrap();
        let wav = tmp.path().join("song.wav");
        crate::metadata::tech::write_test_wav(&wav);
        let path = wav.to_string_lossy().to_string();
        let db = Database::open_memory().unwrap();
        let id = db
            .add_imported_track(
                Some("Song"),
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                &path,
                &path_to_file_url(&path),
            )
            .unwrap();
        crate::importer::refresh_missing_tech_meta(&db, |_, _| {}).unwrap();
        let before = std::fs::metadata(&wav).unwrap().len();

        let img = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            8,
            8,
            image::Rgb([10, 20, 30]),
        ));
        let jpeg = artwork::encode_image(&img, artwork::ThumbFormat::Jpeg(90))
            .unwrap()
            .0;
        assert_eq!(write_artwork(&db, &[id], jpeg), vec![id]);
        let after = std::fs::metadata(&wav).unwrap().len();
        assert_ne!(before, after, "アートワーク埋め込みでサイズが変わる前提");
        let t = db.get_track_by_track_id(id).unwrap().unwrap();
        assert_eq!(t.file_size_bytes, Some(after as i64));

        let s = crate::importer::refresh_missing_tech_meta(&db, |_, _| {}).unwrap();
        assert_eq!((s.total, s.checked, s.unchecked), (0, 1, 0));
    }
}

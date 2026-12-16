use tauri::AppHandle;

use crate::commands::activity;
use crate::commands::library::open_db;
use crate::library::playlists as playlist_edit;
use crate::models::{Playlist, SmartCriteria, Track};

// 読み取りのみ。ライブラリ変更のたびに呼ばれるのでメインスレッドで実行しない。
#[tauri::command(async)]
pub fn get_playlists(app: AppHandle) -> Result<Vec<Playlist>, String> {
    let db = open_db(&app)?;
    db.get_playlists().map_err(|e| e.to_string())
}

// ===== Smart playlists =====

#[tauri::command]
pub fn create_smart_playlist(
    app: AppHandle,
    name: String,
    criteria: SmartCriteria,
    activity_group: Option<String>,
) -> Result<Playlist, String> {
    let db = open_db(&app)?;
    let playlist = db
        .create_smart_playlist(&name, &criteria)
        .map_err(|e| e.to_string())?;
    let mut journal = activity::journal(activity_group);
    journal.created_playlist(&db, &playlist);
    activity::commit(&app, &db, journal);
    Ok(playlist)
}

/// 検索クエリ (検索欄 + 絞り込みチップ) を、同じ曲に一致するスマートプレイリスト条件にする (#127)。
/// 同じ意味にできないトークンがあれば `criteria` は null で、`unsupported` にトークンと理由が入る。
/// DB は読まない (変換は構文だけで決まる)。作成は `create_smart_playlist` で行う。
#[tauri::command]
pub fn search_to_smart_criteria(query: String) -> crate::search_query::SearchToSmart {
    crate::search_query::to_smart_criteria(&query)
}

#[tauri::command]
pub fn update_smart_criteria(
    app: AppHandle,
    playlist_id: i64,
    criteria: SmartCriteria,
    activity_group: Option<String>,
) -> Result<(), String> {
    let db = open_db(&app)?;
    let mut journal = activity::journal(activity_group);
    journal
        .set_smart_criteria(&db, playlist_id, &criteria)
        .map_err(|e| e.to_string())?;
    activity::commit(&app, &db, journal);
    Ok(())
}

#[tauri::command]
pub fn get_smart_criteria(
    app: AppHandle,
    playlist_id: i64,
) -> Result<Option<SmartCriteria>, String> {
    let db = open_db(&app)?;
    db.get_smart_criteria(playlist_id)
        .map_err(|e| e.to_string())
}

/// 既存ライブラリ向け: iTunes XML (複数可・先頭優先) のスマートプレイリスト条件を、
/// `Playlist Persistent ID` が一致するプレイリストへ復元する。曲・プレイリスト自体は取り込まない。
/// `overwrite` が false なら既に条件があるプレイリストは変更しない。あわせて曲の Grouping を
/// (DB 側が空の曲だけ) XML の値で埋める。
#[tauri::command(async)]
pub fn restore_itunes_smart_playlists(
    app: AppHandle,
    paths: Vec<String>,
    overwrite: bool,
) -> Result<crate::itunes_xml::smart_restore::SmartRestoreReport, String> {
    let db = open_db(&app)?;
    crate::itunes_xml::smart_restore::restore_from_files(&db, &paths, overwrite)
}

#[tauri::command(async)]
pub fn get_smart_playlist_tracks(
    app: AppHandle,
    playlist_id: i64,
    limit: Option<i64>,
    offset: Option<i64>,
    sort_field: Option<String>,
    sort_order: Option<String>,
    query: Option<String>,
) -> Result<Vec<Track>, String> {
    let db = open_db(&app)?;
    db.get_smart_playlist_tracks_filtered(
        playlist_id,
        query.as_deref(),
        limit.unwrap_or(500),
        offset.unwrap_or(0),
        sort_field.as_deref(),
        sort_order.as_deref(),
    )
    .map_err(|e| e.to_string())
}

#[tauri::command(async)]
pub fn get_playlist_tracks(
    app: AppHandle,
    playlist_id: i64,
    limit: Option<i64>,
    offset: Option<i64>,
    sort_field: Option<String>,
    sort_order: Option<String>,
    query: Option<String>,
) -> Result<Vec<Track>, String> {
    let db = open_db(&app)?;
    db.get_playlist_tracks_filtered(
        playlist_id,
        query.as_deref(),
        limit.unwrap_or(500),
        offset.unwrap_or(0),
        sort_field.as_deref(),
        sort_order.as_deref(),
    )
    .map_err(|e| e.to_string())
}

/// プレイリスト (スマート含む) の一覧の件数。`get_playlist_tracks` /
/// `get_smart_playlist_tracks` の全ページぶん (`query` はプレイリスト内検索)。
#[tauri::command(async)]
pub fn count_playlist_tracks(
    app: AppHandle,
    playlist_id: i64,
    query: Option<String>,
) -> Result<i64, String> {
    let db = open_db(&app)?;
    db.count_playlist_tracks_filtered(playlist_id, query.as_deref())
        .map_err(|e| e.to_string())
}

/// プレイリスト (スマート含む) の一覧の track_id を表示順で全件返す。
/// `sort_field` を省くと通常プレイリストは手動順 (sort_index)、スマートは criteria の並び。
/// `only` を渡すと、そのうち一覧に入っている ID だけを表示順で返す (`get_track_ids` と同じ)。
#[tauri::command(async)]
pub fn get_playlist_track_ids(
    app: AppHandle,
    playlist_id: i64,
    query: Option<String>,
    sort_field: Option<String>,
    sort_order: Option<String>,
    only: Option<Vec<i64>>,
) -> Result<Vec<i64>, String> {
    let db = open_db(&app)?;
    db.get_playlist_track_ids_filtered(
        playlist_id,
        query.as_deref(),
        sort_field.as_deref(),
        sort_order.as_deref(),
    )
    .map(|ids| crate::commands::library::only_ids(ids, only))
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn create_playlist(
    app: AppHandle,
    name: String,
    parent_persistent_id: Option<String>,
    is_folder: Option<bool>,
    activity_group: Option<String>,
) -> Result<Playlist, String> {
    let db = open_db(&app)?;
    let playlist = db
        .create_playlist(
            &name,
            parent_persistent_id.as_deref(),
            is_folder.unwrap_or(false),
        )
        .map_err(|e| e.to_string())?;
    let mut journal = activity::journal(activity_group);
    journal.created_playlist(&db, &playlist);
    activity::commit(&app, &db, journal);
    Ok(playlist)
}

#[tauri::command]
pub fn rename_playlist(
    app: AppHandle,
    playlist_id: i64,
    name: String,
    activity_group: Option<String>,
) -> Result<(), String> {
    let db = open_db(&app)?;
    let mut journal = activity::journal(activity_group);
    journal
        .rename_playlist(&db, playlist_id, &name)
        .map_err(|e| e.to_string())?;
    activity::commit(&app, &db, journal);
    Ok(())
}

/// プレイリストの実際の曲数 (スマートはライブ評価、フォルダは子孫の和集合)。
// 読み取りのみ。ライブラリ変更のたびに呼ばれるのでメインスレッドで実行しない。
#[tauri::command(async)]
pub fn get_playlist_track_count(app: AppHandle, playlist_id: i64) -> Result<usize, String> {
    let db = open_db(&app)?;
    db.playlist_member_count(playlist_id)
        .map_err(|e| e.to_string())
}

/// 全スマートプレイリストのライブ評価件数 (サイドバーの件数表示用。D9)。
/// 一覧 (`get_playlists`) とは別に非同期で取り、一覧の表示を待たせない。
#[tauri::command]
pub async fn get_smart_playlist_counts(
    app: AppHandle,
) -> Result<std::collections::HashMap<i64, usize>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let db = open_db(&app)?;
        db.smart_playlist_counts()
            .map(|v| v.into_iter().collect())
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("smart count task panicked: {e}"))?
}

/// `with_contents` が true ならフォルダの中身 (子孫プレイリスト) ごと削除する。
/// false / 省略なら中身は残し、削除したフォルダの親へ繰り上げる。
#[tauri::command]
pub fn delete_playlist(
    app: AppHandle,
    playlist_id: i64,
    with_contents: Option<bool>,
    activity_group: Option<String>,
) -> Result<(), String> {
    let db = open_db(&app)?;
    let mut journal = activity::journal(activity_group);
    journal
        .delete_playlist(&db, playlist_id, with_contents.unwrap_or(false))
        .map_err(|e| e.to_string())?;
    activity::commit(&app, &db, journal);
    Ok(())
}

#[tauri::command]
pub fn add_tracks_to_playlist(
    app: AppHandle,
    playlist_id: i64,
    track_ids: Vec<i64>,
    activity_group: Option<String>,
) -> Result<usize, String> {
    let db = open_db(&app)?;
    let mut journal = activity::journal(activity_group);
    // ライブラリ外の一時再生曲 (負の ID) の除外は add_tracks が行う。
    let added = journal
        .playlist_tracks(&db, playlist_id, || {
            playlist_edit::add_tracks(&db, playlist_id, &track_ids)
        })
        .map_err(|e| e.to_string())?;
    activity::commit(&app, &db, journal);
    Ok(added)
}

#[tauri::command]
pub fn remove_track_from_playlist(
    app: AppHandle,
    playlist_id: i64,
    track_id: i64,
    activity_group: Option<String>,
) -> Result<(), String> {
    let db = open_db(&app)?;
    let mut journal = activity::journal(activity_group);
    journal
        .playlist_tracks(&db, playlist_id, || {
            playlist_edit::remove_track(&db, playlist_id, track_id)
        })
        .map_err(|e| e.to_string())?;
    activity::commit(&app, &db, journal);
    Ok(())
}

/// 選択中の複数曲をまとめてプレイリストから外す (1 トランザクション)。外した行数を返す。
#[tauri::command]
pub fn remove_tracks_from_playlist(
    app: AppHandle,
    playlist_id: i64,
    track_ids: Vec<i64>,
    activity_group: Option<String>,
) -> Result<usize, String> {
    let db = open_db(&app)?;
    let mut journal = activity::journal(activity_group);
    let removed = journal
        .playlist_tracks(&db, playlist_id, || {
            playlist_edit::remove_tracks(&db, playlist_id, &track_ids)
        })
        .map_err(|e| e.to_string())?;
    activity::commit(&app, &db, journal);
    Ok(removed)
}

#[tauri::command]
pub fn reorder_playlist_tracks(
    app: AppHandle,
    playlist_id: i64,
    base_track_ids: Vec<i64>,
    ordered_track_ids: Vec<i64>,
    activity_group: Option<String>,
) -> Result<playlist_edit::ReorderOutcome, String> {
    let db = open_db(&app)?;
    let mut journal = activity::journal(activity_group);
    let outcome = journal
        .playlist_tracks(&db, playlist_id, || {
            playlist_edit::reorder_tracks_from(
                &db,
                playlist_id,
                &base_track_ids,
                &ordered_track_ids,
            )
        })
        .map_err(|e| e.to_string())?;
    activity::commit(&app, &db, journal);
    Ok(outcome)
}

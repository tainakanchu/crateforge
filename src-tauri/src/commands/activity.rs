//! 操作履歴と Undo のコマンド (#126)。手順は [`crate::library::activity`]。

use tauri::{AppHandle, Emitter};

use crate::commands::library::open_db;
use crate::library::activity::{
    self, ActivityDetail, ActivitySummary, Journal, Recorded, Source, UndoOutcome,
};

/// GUI のコマンドで使う Journal (出所 = desktop)。
pub(crate) fn journal(group: Option<String>) -> Journal {
    Journal::new(Source::Desktop, group)
}

/// 記録したことを WebView へ知らせる (`activity-recorded`)。フロントはこれでトーストを出す。
/// 送り先は `AppCtx` の EventSink (WebView と `GET /api/events` の購読者の両方)。
pub(crate) fn emit_recorded(app: &AppHandle, recorded: Option<Recorded>) {
    if let Some(r) = recorded {
        match crate::app_ctx::AppCtx::of(app) {
            Ok(ctx) => ctx.events.emit("activity-recorded", r),
            Err(_) => {
                let _ = app.emit("activity-recorded", r);
            }
        }
    }
}

/// Journal を記録して知らせる。
/// 記録したか (記録の通知 = トーストを出したか) を返す。変更が無ければ記録しない。
pub(crate) fn commit(app: &AppHandle, db: &crate::db::Database, journal: Journal) -> bool {
    let recorded = journal.commit(db);
    let any = recorded.is_some();
    emit_recorded(app, recorded);
    any
}

#[tauri::command(async)]
pub fn list_activity(
    app: AppHandle,
    limit: Option<i64>,
    before_id: Option<i64>,
) -> Result<Vec<ActivitySummary>, String> {
    let db = open_db(&app)?;
    activity::list(&db, limit.unwrap_or(50), before_id).map_err(|e| e.to_string())
}

/// このアプリ (desktop) の戻せる最新の記録。無ければ null。
/// `exclude` の記録は飛ばす (「元に戻す」で衝突し続けている記録)。
#[tauri::command(async)]
pub fn latest_undoable_activity(
    app: AppHandle,
    exclude: Option<Vec<i64>>,
) -> Result<Option<ActivitySummary>, String> {
    let db = open_db(&app)?;
    activity::latest_undoable(&db, Source::Desktop, &exclude.unwrap_or_default())
        .map_err(|e| e.to_string())
}

#[tauri::command(async)]
pub fn get_activity(app: AppHandle, id: i64) -> Result<Option<ActivityDetail>, String> {
    let db = open_db(&app)?;
    activity::detail(&db, id).map_err(|e| e.to_string())
}

/// 記録を取り消す。衝突があれば何もせず `status: "conflict"` を返す (`partial` で衝突しない分だけ戻す)。
#[tauri::command(async)]
pub fn undo_activity(
    app: AppHandle,
    id: i64,
    partial: Option<bool>,
) -> Result<UndoOutcome, String> {
    let db = open_db(&app)?;
    let outcome = activity::undo(&db, id, partial.unwrap_or(false), Source::Desktop)
        .map_err(|e| e.to_string())?;
    if let UndoOutcome::Undone {
        activity: a,
        analysis_track_ids,
        ..
    } = &outcome
    {
        emit_recorded(&app, Some(activity::recorded_of(a, analysis_track_ids)));
        use tauri::Manager;
        let ctx = crate::app_ctx::AppCtx::of(&app)?;
        let coalescer = app
            .try_state::<crate::api::notify::SharedCoalescer>()
            .map(|c| c.inner().clone())
            .unwrap_or_default();
        crate::api::notify::notify(
            &ctx.events,
            &coalescer,
            crate::api::notify::LibraryChange {
                playlist_id: None,
                artwork_changed: false,
            },
        );
    }
    Ok(outcome)
}

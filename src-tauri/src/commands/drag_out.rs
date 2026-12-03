//! 曲のドラッグアウトのコマンド (docs/drag-out/design.md §5)。
//!
//! - `start_track_drag`: 準備をワーカーへ投げて **すぐ戻る**。状態 (`Started` / `NotStarted` / `Missing` / `Ended`) は
//!   Channel で知らせる。パスは JS から受け取らず、trackId から Rust が引く (任意のパスを渡せるコマンドにしない)。
//! - `is_drag_active`: JS の見張り用。ドラッグ中かどうかは Rust の `ACTIVE` が正。

use std::path::PathBuf;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};

use tauri::ipc::Channel;
use tauri::{AppHandle, Manager, Window};

use crate::db::Database;
use crate::drag_out::paths::{classify, dedup_ids, Entry, Resolved, Resolver, FILE_DRAG_MAX};
use crate::drag_out::{
    ActiveGuard, DragImage, DragJob, DragOutEvent, EndNotifier, EventSink, MissingFlags,
};

/// Channel への送り口: 1 本の転送スレッドから `Channel::send` する (= メインスレッド以外から。
/// 送る順もこのキューの順に固定される)。全部の送り手が落ちるとスレッドも終わる。
fn spawn_forwarder(ch: Channel<DragOutEvent>) -> EventSink {
    let (tx, rx) = mpsc::channel::<DragOutEvent>();
    let spawned = std::thread::Builder::new()
        .name("drag-out-events".into())
        .spawn(move || {
            for ev in rx {
                let _ = ch.send(ev);
            }
        });
    if let Err(e) = spawned {
        crate::logging::write_line("warn", &format!("drag-out: forwarder thread: {e}"));
    }
    tx
}

/// trackId 列 (表示順) から OS に渡すファイルを決める。1 回のクエリで引数の順に読み、
/// ファイルが上限に達したら残りは読まない。ファイルにはアクセスしない。
/// 一時再生曲 (負の ID) は `transient` でパスを引く。
pub(crate) fn resolve_drag_files(
    db: &Database,
    track_ids: &[i64],
    transient: impl Fn(i64) -> Option<String>,
) -> rusqlite::Result<Resolved> {
    let ids = dedup_ids(track_ids);
    let mut resolver = Resolver::new(FILE_DRAG_MAX);
    let accepted = db.for_each_drag_location(&ids, |id, path, exists| {
        let entry = if crate::transient::is_transient_id(id) {
            match transient(id) {
                Some(p) => classify(Some(&p), None),
                None => Entry::NoPath,
            }
        } else {
            classify(path.as_deref(), exists)
        };
        resolver.push(entry)
    })?;
    Ok(resolver.finish(ids.len().saturating_sub(accepted)))
}

#[tauri::command]
pub fn is_drag_active() -> bool {
    crate::drag_out::is_active()
}

/// JS の見張り用: OS に渡したまま終わっていないドラッグの id (無ければ null)。`force_end_drag` に渡す。
#[tauri::command]
pub fn active_drag_id() -> Option<u64> {
    crate::drag_out::active_drag_id()
}

/// OS が終わりを知らせないまま残ったドラッグを `Ended(cancel)` で終える (design §16.5)。
/// JS は「ドラッグ中ではありえない」証拠があるときだけ呼ぶ。終えたら true。
#[tauri::command]
pub fn force_end_drag(id: u64) -> bool {
    let ended = crate::drag_out::force_end(id);
    if ended {
        crate::logging::write_line("warn", "drag-out: force-ended a drag the OS never finished");
    }
    ended
}

#[tauri::command]
pub async fn start_track_drag(
    app: AppHandle,
    window: Window,
    track_ids: Vec<i64>,
    image_png: Option<Vec<u8>>,
    on_event: Channel<DragOutEvent>,
) -> Result<(), String> {
    let sink = spawn_forwarder(on_event);
    let Some(guard) = ActiveGuard::try_acquire() else {
        let _ = sink.send(DragOutEvent::NotStarted {
            reason: "busy",
            message: None,
        });
        return Ok(());
    };
    let end = EndNotifier::new(guard, sink.clone());
    let spawned = std::thread::Builder::new()
        .name("drag-out-prepare".into())
        .spawn(move || prepare_and_start(app, window, track_ids, image_png, sink, end));
    if let Err(e) = spawned {
        // クロージャごと落ちるので、EndNotifier の Drop が ACTIVE を戻して cancel を送る。
        crate::logging::write_line("warn", &format!("drag-out: prepare thread: {e}"));
    }
    Ok(())
}

fn prepare_and_start(
    app: AppHandle,
    window: Window,
    track_ids: Vec<i64>,
    image_png: Option<Vec<u8>>,
    sink: EventSink,
    mut end: EndNotifier,
) {
    let resolved = {
        let db = match crate::commands::library::open_db(&app) {
            Ok(db) => db,
            Err(e) => return end.not_started("error", Some(e)),
        };
        let transient = app.state::<crate::transient::TransientTracks>();
        match resolve_drag_files(&db, &track_ids, |id| transient.get(id).map(|t| t.path)) {
            Ok(r) => r,
            Err(e) => return end.not_started("error", Some(e.to_string())),
        }
    };
    if resolved.files.is_empty() {
        return end.not_started("noLocalFiles", None);
    }
    let files = resolved.files;
    let hdrop = if cfg!(target_os = "windows") {
        crate::drag_out::paths::build_dropfiles(&files)
    } else {
        Vec::new()
    };
    let image = DragImage::prepare(image_png);
    let missing: MissingFlags = Arc::new(Mutex::new(None));
    let _ = sink.send(DragOutEvent::Started {
        file_count: u32::try_from(files.len()).unwrap_or(u32::MAX),
        no_path: resolved.no_path,
        over_cap: resolved.over_cap,
        known_missing: resolved.known_missing,
    });

    // 実在確認は別スレッドで (開始を待たせない。期限なし)。DB の file_exists は書き換えない。
    spawn_missing_check(files.clone(), missing.clone(), sink.clone());

    let job = DragJob {
        files,
        hdrop,
        image,
        missing,
        end,
    };
    dispatch(&app, window, job);
}

fn spawn_missing_check(files: Vec<PathBuf>, flags: MissingFlags, sink: EventSink) {
    let _ = std::thread::Builder::new()
        .name("drag-out-check".into())
        .spawn(move || {
            let result: Vec<bool> = files.iter().map(|p| !p.is_file()).collect();
            let count = result.iter().filter(|m| **m).count();
            if let Ok(mut g) = flags.lock() {
                *g = Some(result);
            }
            let _ = sink.send(DragOutEvent::Missing {
                count: u32::try_from(count).unwrap_or(u32::MAX),
            });
        });
}

#[cfg(target_os = "windows")]
fn dispatch(_app: &AppHandle, _window: Window, job: DragJob) {
    // tao のハンドラの外 (メッセージ専用ウィンドウの wndproc) で DoDragDrop する。
    if let Err((mut job, e)) = crate::drag_out::windows::start(job) {
        job.end.not_started("error", Some(e));
    }
}

#[cfg(target_os = "macos")]
fn dispatch(app: &AppHandle, window: Window, job: DragJob) {
    // beginDraggingSession はすぐ戻るので、tao のハンドラの中で呼んでよい。
    // 失敗したらクロージャごと落ち、EndNotifier の Drop が ACTIVE を戻す。
    let r = app.run_on_main_thread(move || {
        let mut job = job;
        match window.ns_view() {
            Ok(view) => crate::drag_out::macos::start(view, job),
            Err(e) => job.end.not_started("error", Some(e.to_string())),
        }
    });
    if let Err(e) = r {
        crate::logging::write_line("warn", &format!("drag-out: run_on_main_thread: {e}"));
    }
}

#[cfg(any(
    target_os = "linux",
    target_os = "dragonfly",
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "openbsd"
))]
fn dispatch(app: &AppHandle, window: Window, job: DragJob) {
    let r = app.run_on_main_thread(move || {
        let mut job = job;
        match window.gtk_window() {
            Ok(w) => crate::drag_out::gtk::start(w, job),
            Err(e) => job.end.not_started("error", Some(e.to_string())),
        }
    });
    if let Err(e) = r {
        crate::logging::write_line("warn", &format!("drag-out: run_on_main_thread: {e}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db_with(rows: &[(i64, Option<&str>, Option<i64>)]) -> Database {
        let db = Database::open_memory().unwrap();
        for (id, path, exists) in rows {
            db.conn
                .execute(
                    "INSERT INTO tracks (track_id, name, location_path, file_exists) VALUES (?1, 'x', ?2, ?3)",
                    rusqlite::params![id, path, exists],
                )
                .unwrap();
        }
        db
    }

    #[cfg(unix)]
    #[test]
    fn resolves_in_argument_order_from_db() {
        let db = db_with(&[
            (1, Some("/m/a.mp3"), Some(1)),
            (2, Some("/m/b.mp3"), Some(0)),
            (3, None, None),
            (4, Some("https://stream/x"), Some(1)),
            (5, Some("/m/a.mp3"), Some(1)), // 同じファイルを指す別の曲
            (6, Some("/not/here.mp3"), Some(1)),
        ]);
        let r = resolve_drag_files(&db, &[6, 5, 4, 3, 2, 1, 99, 6], |_| None).unwrap();
        assert_eq!(
            r.files,
            vec![PathBuf::from("/not/here.mp3"), PathBuf::from("/m/a.mp3")]
        );
        assert_eq!(r.no_path, 3, "URL / NULL / DB に無い ID");
        assert_eq!(r.known_missing, 1);
        assert_eq!(r.over_cap, 0);
    }

    #[cfg(unix)]
    #[test]
    fn transient_ids_use_registry() {
        let db = db_with(&[(1, Some("/m/a.mp3"), Some(1))]);
        let r = resolve_drag_files(&db, &[-3, 1, -4], |id| {
            (id == -3).then(|| "/tmp/open-with.flac".to_string())
        })
        .unwrap();
        assert_eq!(
            r.files,
            vec![
                PathBuf::from("/tmp/open-with.flac"),
                PathBuf::from("/m/a.mp3")
            ]
        );
        assert_eq!(r.no_path, 1);
    }

    #[cfg(unix)]
    #[test]
    fn stops_reading_at_cap() {
        let rows: Vec<(i64, String)> = (1..=1_500).map(|i| (i, format!("/m/{i}.mp3"))).collect();
        let db = Database::open_memory().unwrap();
        for (id, p) in &rows {
            db.conn
                .execute(
                    "INSERT INTO tracks (track_id, name, location_path, file_exists) VALUES (?1, 'x', ?2, 1)",
                    rusqlite::params![id, p],
                )
                .unwrap();
        }
        let ids: Vec<i64> = rows.iter().map(|(i, _)| *i).collect();
        let r = resolve_drag_files(&db, &ids, |_| None).unwrap();
        assert_eq!(r.files.len(), FILE_DRAG_MAX);
        assert_eq!(r.files.first(), Some(&PathBuf::from("/m/1.mp3")));
        assert_eq!(r.files.last(), Some(&PathBuf::from("/m/1000.mp3")));
        assert_eq!(r.over_cap, 500);
    }
}

//! 音声解析パイプライン: decode → 特徴抽出 → `track_analysis` 保存。
//!
//! ジョブは単一のバックグラウンドワーカが 1 件ずつ受け取り、重い処理 (デコード + DSP) だけを
//! 少数のスレッドで並列に回す ([`analysis_threads`]、論理 CPU の半分で上限 4)。DB の読み書きと
//! 進捗イベントはワーカのスレッドだけが行う (書き込みは直列)。
//! フロントは `analyze_tracks` でトラック ID を投げ、進捗は `analysis-progress`
//! イベントで受け取る。ローカル HTTP API (`POST /api/tracks/analyze`) も同じキューへ
//! 投入する。ジョブを受け取るワーカが 1 本なので二重解析や競合は起きない。

mod decode;
mod features;
#[cfg(test)]
mod golden_tests;
#[cfg(test)]
mod legacy;
mod parallel;
pub mod similarity;

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

use crate::app_ctx::AppCtx;

use crate::db::analysis::ANALYSIS_VERSION;
use crate::db::Database;
use crate::models::{AnalysisProgress, TrackAnalysis};

/// 1 ファイルを解析して `TrackAnalysis` を作る (DB 非依存・単体テスト可能)。
pub fn analyze_path(path: &str, track_id: i64) -> Result<TrackAnalysis, String> {
    let (mono, rate) = decode::decode_mono(path)?;
    let f = features::extract(mono, rate);
    Ok(TrackAnalysis {
        track_id,
        version: ANALYSIS_VERSION,
        analyzed_at: chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string(),
        bpm: f.bpm,
        key_camelot: f.key_camelot,
        key_name: f.key_name,
        key_camelot_user: None,
        key_camelot_file: None,
        energy: f.energy,
        loudness_lufs: f.loudness_lufs,
        replaygain_db: f.replaygain_db,
        vector: f.vector,
        peaks: f.peaks,
    })
}

struct Job {
    ids: Vec<i64>,
    force: bool,
}

/// バックグラウンド解析ワーカへのハンドル (Tauri managed state)。
/// `Sender` は `!Sync` なので `Mutex` で包んで Sync 化する。
/// `Clone` は Arc の複製だけ。API サーバー (`ApiState`) にも同じワーカへのハンドルを渡すため
/// (AppHandle の managed state を経由せずに投入できるようにする、#88)。
#[derive(Clone)]
pub struct Analyzer {
    tx: Arc<Mutex<Sender<Job>>>,
    /// キュー待ち + 処理中の ID 数 (概数)。投入時に加算し、ワーカがスキップ/処理した分を減算する。
    /// ワーカ側の重複排除・解析済みスキップ前の件数を含むので、ジョブ開始までは多めに出ることがある。
    pending: Arc<AtomicUsize>,
}

impl Analyzer {
    /// ワーカを起動する。DB は `ctx.app_data_dir` から開き、進捗は `ctx.events` へ送る
    /// (デスクトップでは従来どおり WebView に `analysis-progress` が届く)。
    pub fn new(ctx: AppCtx) -> Self {
        let (tx, rx) = channel::<Job>();
        let pending = Arc::new(AtomicUsize::new(0));
        let worker_pending = Arc::clone(&pending);
        std::thread::spawn(move || worker(ctx, rx, worker_pending));
        Analyzer {
            tx: Arc::new(Mutex::new(tx)),
            pending,
        }
    }

    /// 解析対象 ID をワーカへ投入する (空なら無視)。`force` で再解析を強制。
    pub fn submit(&self, ids: Vec<i64>, force: bool) {
        // ライブラリ外の一時再生曲 (負の ID) は DB に行が無いので解析しない。
        let ids: Vec<i64> = ids
            .into_iter()
            .filter(|&id| !crate::transient::is_transient_id(id))
            .collect();
        if ids.is_empty() {
            return;
        }
        if let Ok(tx) = self.tx.lock() {
            let n = ids.len();
            self.pending.fetch_add(n, Ordering::SeqCst);
            if tx.send(Job { ids, force }).is_err() {
                // ワーカが死んでいる (受信側 drop) なら積んだ分を戻す。
                release(&self.pending, n);
            }
        }
    }

    /// キュー待ち + 処理中の ID 数 (概数)。0 ならワーカは idle。
    pub fn pending(&self) -> usize {
        self.pending.load(Ordering::SeqCst)
    }
}

/// `pending` から `n` を減算する (下限 0 で飽和)。
fn release(pending: &AtomicUsize, n: usize) {
    let _ = pending.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |v| {
        Some(v.saturating_sub(n))
    });
}

fn open_db(ctx: &AppCtx) -> Result<Database, String> {
    Database::open(&ctx.app_data_dir).map_err(|e| e.to_string())
}

fn worker(ctx: AppCtx, rx: Receiver<Job>, pending: Arc<AtomicUsize>) {
    while let Ok(job) = rx.recv() {
        process_batch(&ctx, job.ids, job.force, &pending);
    }
}

/// 1 ジョブを処理する。`pending` はジョブの ID 数ぶん加算済みの前提で、
/// スキップした分は絞り込み直後に、解析した分は 1 曲ごとに減算する。
fn process_batch(ctx: &AppCtx, ids: Vec<i64>, force: bool, pending: &AtomicUsize) {
    let submitted = ids.len();
    let db = match open_db(ctx) {
        Ok(d) => d,
        Err(e) => {
            crate::elog!("analyzer: open db failed: {e}");
            release(pending, submitted);
            return;
        }
    };

    // 重複排除 + 「ファイルがあり、未解析 (or force)」だけに絞る。
    let todo = match select_todo(&db, &ids, force) {
        Ok(t) => t,
        Err(e) => {
            crate::elog!("analyzer: pre-scan failed: {e}");
            release(pending, submitted);
            return;
        }
    };

    let total = todo.len();
    // 重複・解析済み・ファイル無しでスキップした分をここで戻す。
    release(pending, submitted - total);
    if total == 0 {
        return;
    }
    ctx.events
        .emit("analysis-progress", AnalysisProgress::Start { total });

    let mut analyzed = 0usize;
    let mut failed = 0usize;
    let mut done = 0usize;
    let jobs: Vec<parallel::Job> = todo
        .iter()
        .map(|t| parallel::Job {
            path: t.path.clone(),
            track_id: t.id,
            duration_ms: t.duration_ms,
            sample_rate_hz: t.sample_rate_hz,
        })
        .collect();
    // 解析 (デコード + DSP) はスレッドで並列、結果の保存と進捗通知はこのスレッドで直列に行う。
    parallel::run(&jobs, analysis_threads(), |idx, result| {
        let item = &todo[idx];
        let result = result.and_then(|a| {
            db.upsert_analysis(&item.persistent_id, &a)
                .map_err(|e| e.to_string())
        });
        let ok = result.is_ok();
        release(pending, 1);
        if let Err(e) = result {
            crate::elog!("analyzer: track {} failed: {e}", item.id);
            failed += 1;
        } else {
            analyzed += 1;
        }
        done += 1;
        ctx.events.emit(
            "analysis-progress",
            AnalysisProgress::Item {
                track_id: item.id,
                done,
                total,
                ok,
            },
        );
    });

    ctx.events.emit(
        "analysis-progress",
        AnalysisProgress::Finished { analyzed, failed },
    );
}

/// 同時に解析する曲数。論理 CPU の半分 (1〜4)。
///
/// 再生・UI・API のためにコアを残す。デコード済み PCM は 1 曲ぶんずつ持つので、
/// 同時数を増やすとそのぶんメモリも増える (長尺は [`parallel`] 側で単独実行に絞る)。
fn analysis_threads() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get() / 2)
        .unwrap_or(1)
        .clamp(1, 4)
}

/// 解析対象 1 件。
#[derive(Debug, Clone, PartialEq)]
struct Todo {
    id: i64,
    persistent_id: String,
    path: String,
    duration_ms: Option<i64>,
    sample_rate_hz: Option<i64>,
}

/// 1 回の IN 句に入れる ID 数 (SQLite の変数上限 999 より十分小さく)。
const PRESCAN_CHUNK: usize = 500;

/// 投入された ID 列を、重複を除き「ファイルがあり、未解析 (or `force`)」のものに絞る (入力順を保つ)。
///
/// 旧実装は ID ごとに `needs_analysis` と `get_track_by_track_id` を 1 回ずつ引いていた
/// (5 万曲で 10 万クエリ)。ここでは IN 句でまとめて引く。判定条件は旧実装と同じ:
/// `persistent_id` と `location_path` が空でなく、`track_analysis` に現行
/// `ANALYSIS_VERSION` の行が無い (or `force`) もの。
fn select_todo(db: &Database, ids: &[i64], force: bool) -> rusqlite::Result<Vec<Todo>> {
    let mut seen = std::collections::HashSet::new();
    let unique: Vec<i64> = ids.iter().copied().filter(|id| seen.insert(*id)).collect();

    // track_id → (persistent_id, location_path, total_time_ms, sample_rate_hz, 解析済みか)
    type Row = (
        Option<String>,
        Option<String>,
        Option<i64>,
        Option<i64>,
        bool,
    );
    let mut rows: HashMap<i64, Row> = HashMap::with_capacity(unique.len());
    for chunk in unique.chunks(PRESCAN_CHUNK) {
        let placeholders = vec!["?"; chunk.len()].join(",");
        let sql = format!(
            "SELECT t.track_id, t.persistent_id, t.location_path, t.total_time_ms, t.sample_rate_hz,
                    EXISTS(SELECT 1 FROM track_analysis a
                            WHERE a.persistent_id = t.persistent_id AND a.version = {ANALYSIS_VERSION})
               FROM tracks t
              WHERE t.track_id IN ({placeholders})"
        );
        let mut stmt = db.conn.prepare(&sql)?;
        let mapped = stmt.query_map(rusqlite::params_from_iter(chunk.iter()), |r| {
            Ok((
                r.get::<_, i64>(0)?,
                (r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?),
            ))
        })?;
        for row in mapped {
            let (id, v) = row?;
            rows.insert(id, v);
        }
    }

    let mut todo = Vec::new();
    for id in unique {
        let Some((persistent_id, path, duration_ms, sample_rate_hz, analyzed)) = rows.remove(&id)
        else {
            continue;
        };
        if !force && analyzed {
            continue;
        }
        if let (Some(persistent_id), Some(path)) = (persistent_id, path) {
            if !persistent_id.is_empty() && !path.is_empty() && Path::new(&path).exists() {
                todo.push(Todo {
                    id,
                    persistent_id,
                    path,
                    duration_ms,
                    sample_rate_hz,
                });
            }
        }
    }
    Ok(todo)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::analysis::ANALYSIS_VERSION;

    fn analysis(track_id: i64, version: i64) -> TrackAnalysis {
        TrackAnalysis {
            track_id,
            version,
            analyzed_at: "2024-01-01T00:00:00Z".to_string(),
            bpm: Some(120.0),
            key_camelot: None,
            key_name: None,
            key_camelot_user: None,
            key_camelot_file: None,
            energy: None,
            loudness_lufs: None,
            replaygain_db: None,
            vector: Vec::new(),
            peaks: Vec::new(),
        }
    }

    /// 旧実装 (ID ごとに needs_analysis + get_track_by_track_id + exists) の判定。
    fn select_todo_legacy(db: &Database, ids: &[i64], force: bool) -> Vec<(i64, String, String)> {
        let mut seen = std::collections::HashSet::new();
        let mut todo = Vec::new();
        for &id in ids {
            if !seen.insert(id) {
                continue;
            }
            let needs = force || db.needs_analysis(id).unwrap_or(true);
            if !needs {
                continue;
            }
            if let Ok(Some(t)) = db.get_track_by_track_id(id) {
                if let (Some(persistent_id), Some(path)) = (t.persistent_id, t.location_path) {
                    if !persistent_id.is_empty() && !path.is_empty() && Path::new(&path).exists() {
                        todo.push((id, persistent_id, path));
                    }
                }
            }
        }
        todo
    }

    /// 一括プリスキャンが旧実装と同じ集合・順序を返す (重複・未登録・解析済み・旧版解析・
    /// ファイル無し・persistent_id/パス空を混ぜる)。
    #[test]
    fn select_todo_matches_legacy_per_id_queries() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open_memory().unwrap();
        let mut ids = Vec::new();
        for i in 1..=1200i64 {
            let path = dir.path().join(format!("{i}.wav"));
            // 3 曲に 1 曲はファイルを作らない。
            if i % 3 != 0 {
                std::fs::write(&path, b"x").unwrap();
            }
            // persistent_id: 1 曲だけ空文字 (UNIQUE なので 1 曲まで)、17 の倍数は NULL。
            let pid: Option<String> = match i {
                17 => Some(String::new()),
                _ if i % 17 == 0 => None,
                _ => Some(format!("PID{i:04}")),
            };
            let loc = if i % 19 == 0 {
                String::new()
            } else {
                path.to_string_lossy().to_string()
            };
            db.conn
                .execute(
                    "INSERT INTO tracks (track_id, persistent_id, name, location_path, total_time_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    rusqlite::params![i, pid, format!("t{i}"), loc, i * 1000],
                )
                .unwrap();
            if let Some(pid) = pid.as_deref().filter(|p| !p.is_empty()) {
                if i % 5 == 0 {
                    db.upsert_analysis(pid, &analysis(i, ANALYSIS_VERSION))
                        .unwrap();
                } else if i % 7 == 0 {
                    db.upsert_analysis(pid, &analysis(i, ANALYSIS_VERSION - 1))
                        .unwrap();
                }
            }
            ids.push(1201 - i);
        }
        // 重複と未登録 ID を混ぜる。
        ids.extend([5, 10, 99_999, 2, 2, 7]);

        for force in [false, true] {
            let got: Vec<(i64, String, String)> = select_todo(&db, &ids, force)
                .unwrap()
                .into_iter()
                .map(|t| (t.id, t.persistent_id, t.path))
                .collect();
            let want = select_todo_legacy(&db, &ids, force);
            assert!(!want.is_empty());
            assert_eq!(got, want, "force={force}");
        }
    }
}

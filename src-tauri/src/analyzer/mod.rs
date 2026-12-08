//! 音声解析パイプライン: decode → 特徴抽出 → `track_analysis` 保存。
//!
//! 重い処理 (デコード + DSP) は単一のバックグラウンドワーカで逐次実行する。
//! フロントは `analyze_tracks` でトラック ID を投げ、進捗は `analysis-progress`
//! イベントで受け取る。ローカル HTTP API (`POST /api/tracks/analyze`) も同じキューへ
//! 投入する。ワーカが 1 本なので二重解析や競合は起きない。

mod decode;
mod features;
pub mod similarity;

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
    let f = features::extract(&mono, rate);
    Ok(TrackAnalysis {
        track_id,
        version: ANALYSIS_VERSION,
        analyzed_at: chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string(),
        bpm: f.bpm,
        key_camelot: f.key_camelot,
        key_name: f.key_name,
        key_camelot_user: None,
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
            eprintln!("analyzer: open db failed: {e}");
            release(pending, submitted);
            return;
        }
    };

    // 重複排除 + 「ファイルがあり、未解析 (or force)」だけに絞る。
    let mut seen = std::collections::HashSet::new();
    let mut todo: Vec<(i64, String, String)> = Vec::new();
    for id in ids {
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
    for (i, (id, persistent_id, path)) in todo.iter().enumerate() {
        let result = analyze_path(path, *id).and_then(|a| {
            db.upsert_analysis(persistent_id, &a)
                .map_err(|e| e.to_string())
        });
        let ok = result.is_ok();
        release(pending, 1);
        if let Err(e) = result {
            eprintln!("analyzer: track {id} failed: {e}");
            failed += 1;
        } else {
            analyzed += 1;
        }
        ctx.events.emit(
            "analysis-progress",
            AnalysisProgress::Item {
                track_id: *id,
                done: i + 1,
                total,
                ok,
            },
        );
    }

    ctx.events.emit(
        "analysis-progress",
        AnalysisProgress::Finished { analyzed, failed },
    );
}

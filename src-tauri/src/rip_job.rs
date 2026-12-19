//! CD 取り込みのジョブ状態と「同時に 1 件だけ」のガード (#88)。
//!
//! デスクトップの `rip_cd` コマンドと API の `POST /api/rip` は同じ [`RipJobs`] (AppCtx が持つ) から
//! [`RipJobs::try_begin`] で取り込みを始める。走っている間はどちらから始めても 2 件目は断られる
//! (CD ドライブは 1 台を 1 本の読み取りでしか使えないため)。
//!
//! 進捗 (`rip-progress` イベントと同じ [`RipProgress`]) を [`RipJobHandle::record`] で受けて、
//! `GET /api/rip` で返す状態 ([`RipJobStatus`]) を組み立てる。中止は [`RipJobs::cancel`] で旗を立て、
//! リッパーがトラックの区切り (Unix は読み取り中の cdparanoia も) で旗を見て止まる。
//!
//! このモジュールは CD 取り込み本体 (`cd_ripper`、デスクトップのビルドだけ) に依存しないので、
//! サーバー専用ビルドにも入る (`GET /api/rip` は常に「待機中」を返す)。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde::Serialize;

use crate::app_ctx::EventSink;
use crate::models::{EncodeFormat, RipProgress, RipRequest, RipStage};

/// 中止で止まったときにリッパーが返すエラー文言。
pub const CANCELLED_MSG: &str = "リッピングを中止しました";

/// ジョブ全体の状態。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RipJobState {
    /// まだ 1 度も取り込んでいない (このプロセスの起動後)。
    Idle,
    Running,
    Done,
    Failed,
    Cancelled,
}

/// 取り込みを始めた側。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RipJobSource {
    /// デスクトップの取り込みダイアログ (`rip_cd` コマンド)。
    Desktop,
    /// `POST /api/rip`。
    Api,
}

/// 1 トラックの状態。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RipTrackState {
    Pending,
    Ripping,
    Done,
    /// 取り込まれずに終わった (置き換え先が無い・途中で失敗した)。
    Failed,
    /// 中止で取り込まなかった。
    Cancelled,
}

/// `GET /api/rip` の 1 トラック分。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RipJobTrack {
    /// CD 上のトラック番号 (1 始まり)。
    pub position: usize,
    /// 表示名 (`アーティスト - 曲名`)。読み取りを始めるまでは `None`。
    pub label: Option<String>,
    pub state: RipTrackState,
    /// そのトラック全体に対する 0〜100 (読み取り 0〜90 / エンコード開始で 90)。
    pub percent: u8,
    pub stage: Option<RipStage>,
    /// 書き出したファイル (完了後)。
    pub output_path: Option<String>,
}

/// `GET /api/rip` の応答 (今のジョブ、無ければ最後のジョブ)。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RipJobStatus {
    pub job_id: Option<String>,
    pub state: RipJobState,
    pub source: Option<RipJobSource>,
    pub device: Option<String>,
    pub format: Option<EncodeFormat>,
    /// RFC 3339。
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    /// 読み取るトラック数 (スキップ指定を除く)。
    pub total: usize,
    /// 何曲目を読んでいるか (1 始まり)。始まる前・終わった後は `None`。
    pub current: Option<usize>,
    pub tracks: Vec<RipJobTrack>,
    /// 中止が要求されたか (止まるまでは `state` は `running` のまま)。
    pub cancel_requested: bool,
    /// 失敗・中止の理由。
    pub error: Option<String>,
    pub written_files: Vec<String>,
    pub added_tracks: usize,
    pub replaced_tracks: usize,
    pub moved_old_files: Vec<String>,
    pub replace_errors: Vec<String>,
    /// ライブラリへ足した曲 (置き換えた曲を含む) の trackId。
    pub imported_track_ids: Vec<i64>,
}

impl RipJobStatus {
    fn idle() -> Self {
        Self {
            job_id: None,
            state: RipJobState::Idle,
            source: None,
            device: None,
            format: None,
            started_at: None,
            finished_at: None,
            total: 0,
            current: None,
            tracks: Vec::new(),
            cancel_requested: false,
            error: None,
            written_files: Vec::new(),
            added_tracks: 0,
            replaced_tracks: 0,
            moved_old_files: Vec::new(),
            replace_errors: Vec::new(),
            imported_track_ids: Vec::new(),
        }
    }

    pub fn is_running(&self) -> bool {
        self.state == RipJobState::Running
    }
}

struct Inner {
    status: RipJobStatus,
    /// 走っているジョブの中止の旗。走っていなければ `None`。
    cancel: Option<Arc<AtomicBool>>,
}

/// 取り込みジョブの置き場。`Clone` は Arc の複製だけ (AppCtx と同じだけ生きる)。
#[derive(Clone)]
pub struct RipJobs {
    inner: Arc<Mutex<Inner>>,
}

impl Default for RipJobs {
    fn default() -> Self {
        Self {
            inner: Arc::new(Mutex::new(Inner {
                status: RipJobStatus::idle(),
                cancel: None,
            })),
        }
    }
}

impl RipJobs {
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// 今のジョブ (無ければ最後のジョブ) の状態。
    pub fn status(&self) -> RipJobStatus {
        self.lock().status.clone()
    }

    /// 取り込みを始める。既に走っていれば、走っているジョブの状態を `Err` で返す。
    /// `events` は失敗・中止で終わったとき `rip-progress` の `error` を送る先
    /// (API から始めたジョブだけ。デスクトップは `rip_cd` の戻り値でエラーを受け取る)。
    pub fn try_begin(
        &self,
        source: RipJobSource,
        req: &RipRequest,
        events: EventSink,
    ) -> Result<RipJobHandle, Box<RipJobStatus>> {
        let mut g = self.lock();
        if g.status.is_running() {
            return Err(Box::new(g.status.clone()));
        }
        let positions = req.tracks_to_rip().unwrap_or_default();
        let cancel = Arc::new(AtomicBool::new(false));
        let job_id = new_job_id();
        g.status = RipJobStatus {
            job_id: Some(job_id.clone()),
            state: RipJobState::Running,
            source: Some(source),
            device: Some(req.device.clone()),
            format: Some(req.format),
            started_at: Some(chrono::Utc::now().to_rfc3339()),
            total: positions.len(),
            tracks: positions
                .into_iter()
                .map(|position| RipJobTrack {
                    position,
                    label: None,
                    state: RipTrackState::Pending,
                    percent: 0,
                    stage: None,
                    output_path: None,
                })
                .collect(),
            ..RipJobStatus::idle()
        };
        g.cancel = Some(cancel.clone());
        Ok(RipJobHandle {
            jobs: self.clone(),
            job_id,
            cancel,
            source,
            events,
            finished: false,
        })
    }

    /// 走っているジョブに中止を要求する。走っていなければ `Err` (今の状態)。
    pub fn cancel(&self) -> Result<RipJobStatus, Box<RipJobStatus>> {
        let mut g = self.lock();
        if !g.status.is_running() {
            return Err(Box::new(g.status.clone()));
        }
        if let Some(flag) = &g.cancel {
            flag.store(true, Ordering::SeqCst);
        }
        g.status.cancel_requested = true;
        Ok(g.status.clone())
    }

    /// `job_id` のジョブが今の状態ならそれを書き換える (古いハンドルからの書き込みは捨てる)。
    fn update(&self, job_id: &str, f: impl FnOnce(&mut RipJobStatus)) {
        let mut g = self.lock();
        if g.status.job_id.as_deref() == Some(job_id) {
            f(&mut g.status);
        }
    }
}

/// 走っている 1 件のジョブへの書き込み口。リッパーへ渡す。
/// [`RipJobHandle::finish`] を呼ばずに落ちた (panic など) ときは、`Drop` で失敗として閉じる
/// (ガードが外れずに次の取り込みが始められなくなるのを防ぐ)。
pub struct RipJobHandle {
    jobs: RipJobs,
    job_id: String,
    cancel: Arc<AtomicBool>,
    source: RipJobSource,
    events: EventSink,
    finished: bool,
}

impl RipJobHandle {
    pub fn job_id(&self) -> &str {
        &self.job_id
    }

    /// 中止が要求されたか。リッパーはトラックの区切りなどで見る。
    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }

    /// `rip-progress` と同じ進捗を状態へ反映する。
    pub fn record(&self, p: &RipProgress) {
        self.jobs.update(&self.job_id, |s| match p {
            RipProgress::Start { total } => {
                // 置き換え先の無いトラックは読み取りの前に飛ばされるので、total は要求から
                // 数えた値と同じ (スキップ指定を除いた数)。
                s.total = *total;
            }
            RipProgress::TrackStart { index, label, .. } => {
                s.current = Some(index + 1);
                if let Some(t) = s.tracks.get_mut(*index) {
                    t.label = Some(label.clone());
                    t.state = RipTrackState::Ripping;
                    t.percent = 0;
                    t.stage = Some(RipStage::Reading);
                }
            }
            RipProgress::TrackProgress {
                index,
                percent,
                stage,
            } => {
                if let Some(t) = s.tracks.get_mut(*index) {
                    t.percent = *percent;
                    t.stage = Some(*stage);
                }
            }
            RipProgress::TrackDone { index, output_path } => {
                if let Some(t) = s.tracks.get_mut(*index) {
                    t.state = RipTrackState::Done;
                    t.percent = 100;
                    t.stage = None;
                    t.output_path = Some(output_path.clone());
                }
            }
            RipProgress::Done {
                written_files,
                added_tracks,
                replaced_tracks,
                moved_old_files,
                replace_errors,
            } => {
                s.written_files = written_files.clone();
                s.added_tracks = *added_tracks;
                s.replaced_tracks = *replaced_tracks;
                s.moved_old_files = moved_old_files.clone();
                s.replace_errors = replace_errors.clone();
            }
            RipProgress::Error { message } => {
                s.error = Some(message.clone());
            }
        });
    }

    /// ライブラリへ足した (置き換えた) 曲の trackId を記録する。
    pub fn track_imported(&self, track_id: i64) {
        self.jobs
            .update(&self.job_id, |s| s.imported_track_ids.push(track_id));
    }

    /// ジョブを閉じる。`Ok` は完了、`Err` は中止が要求されていれば中止、そうでなければ失敗。
    pub fn finish(mut self, result: &Result<(), String>) {
        self.close(result);
    }

    fn close(&mut self, result: &Result<(), String>) {
        if self.finished {
            return;
        }
        self.finished = true;
        let cancelled = self.is_cancelled();
        let state = match result {
            Ok(()) => RipJobState::Done,
            Err(_) if cancelled => RipJobState::Cancelled,
            Err(_) => RipJobState::Failed,
        };
        {
            let mut g = self.jobs.lock();
            if g.status.job_id.as_deref() == Some(self.job_id.as_str()) {
                let s = &mut g.status;
                s.state = state;
                s.current = None;
                s.finished_at = Some(chrono::Utc::now().to_rfc3339());
                if let Err(e) = result {
                    s.error = Some(e.clone());
                }
                for t in &mut s.tracks {
                    if matches!(t.state, RipTrackState::Pending | RipTrackState::Ripping) {
                        t.state = if state == RipJobState::Cancelled {
                            RipTrackState::Cancelled
                        } else {
                            RipTrackState::Failed
                        };
                        t.stage = None;
                    }
                }
                g.cancel = None;
            }
        }
        // API から始めたジョブの失敗は、画面 (あれば) と SSE の購読者へも知らせる。
        // デスクトップから始めたジョブは `rip_cd` の戻り値でダイアログ側が表示する (二重にしない)。
        if let Err(message) = result {
            if self.source == RipJobSource::Api {
                self.events.emit(
                    "rip-progress",
                    RipProgress::Error {
                        message: message.clone(),
                    },
                );
            }
        }
    }
}

impl Drop for RipJobHandle {
    fn drop(&mut self) {
        if !self.finished {
            self.close(&Err("rip task ended unexpectedly".to_string()));
        }
    }
}

fn new_job_id() -> String {
    let mut bytes = [0u8; 8];
    getrandom::getrandom(&mut bytes).unwrap_or_default();
    let rand: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!("rip-{rand}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{ItemAction, RipTrackAction};

    fn request(tracks: Vec<usize>) -> RipRequest {
        RipRequest {
            device: "/dev/sr0".into(),
            output_dir: None,
            format: EncodeFormat::Flac,
            tracks,
            release: None,
            add_to_library: true,
            track_actions: vec![RipTrackAction {
                position: 2,
                action: ItemAction::Skip,
                replace_track_id: None,
            }],
        }
    }

    #[test]
    fn only_one_job_at_a_time_and_guard_is_released_on_finish() {
        let jobs = RipJobs::default();
        assert_eq!(jobs.status().state, RipJobState::Idle);
        let h = jobs
            .try_begin(
                RipJobSource::Desktop,
                &request(vec![1, 2, 3]),
                EventSink::headless(),
            )
            .unwrap();
        // スキップ指定のトラック 2 は数えない。
        let s = jobs.status();
        assert_eq!(s.total, 2);
        assert_eq!(
            s.tracks.iter().map(|t| t.position).collect::<Vec<_>>(),
            vec![1, 3]
        );
        let busy = jobs
            .try_begin(RipJobSource::Api, &request(vec![1]), EventSink::headless())
            .err()
            .unwrap();
        assert_eq!(busy.source, Some(RipJobSource::Desktop));
        h.finish(&Ok(()));
        assert_eq!(jobs.status().state, RipJobState::Done);
        assert!(jobs
            .try_begin(RipJobSource::Api, &request(vec![1]), EventSink::headless())
            .is_ok());
    }

    #[test]
    fn progress_is_reflected_per_track() {
        let jobs = RipJobs::default();
        let h = jobs
            .try_begin(
                RipJobSource::Api,
                &request(vec![1, 3]),
                EventSink::headless(),
            )
            .unwrap();
        h.record(&RipProgress::Start { total: 2 });
        h.record(&RipProgress::TrackStart {
            index: 0,
            total: 2,
            label: "A - One".into(),
        });
        h.record(&RipProgress::TrackProgress {
            index: 0,
            percent: 45,
            stage: RipStage::Reading,
        });
        let s = jobs.status();
        assert_eq!(s.current, Some(1));
        assert_eq!(s.tracks[0].state, RipTrackState::Ripping);
        assert_eq!(s.tracks[0].percent, 45);
        h.record(&RipProgress::TrackDone {
            index: 0,
            output_path: "/m/01.flac".into(),
        });
        h.track_imported(42);
        h.finish(&Err("boom".into()));
        let s = jobs.status();
        assert_eq!(s.state, RipJobState::Failed);
        assert_eq!(s.error.as_deref(), Some("boom"));
        assert_eq!(s.tracks[0].state, RipTrackState::Done);
        assert_eq!(s.tracks[1].state, RipTrackState::Failed);
        assert_eq!(s.imported_track_ids, vec![42]);
        assert!(s.finished_at.is_some());
    }

    #[test]
    fn cancel_marks_remaining_tracks_cancelled_and_emits_error_for_api_jobs() {
        let jobs = RipJobs::default();
        assert!(jobs.cancel().is_err(), "nothing to cancel while idle");
        let sink = EventSink::headless();
        let mut rx = sink.subscribe();
        let h = jobs
            .try_begin(RipJobSource::Api, &request(vec![1, 3]), sink)
            .unwrap();
        let s = jobs.cancel().unwrap();
        assert!(s.cancel_requested);
        assert!(h.is_cancelled());
        h.finish(&Err(CANCELLED_MSG.into()));
        let s = jobs.status();
        assert_eq!(s.state, RipJobState::Cancelled);
        assert!(s.tracks.iter().all(|t| t.state == RipTrackState::Cancelled));
        let ev = rx.try_recv().unwrap();
        assert_eq!(ev.event, "rip-progress");
        assert_eq!(ev.data["kind"], "error");
        assert_eq!(ev.data["message"], CANCELLED_MSG);
    }

    #[test]
    fn dropped_handle_releases_the_guard_as_failed() {
        let jobs = RipJobs::default();
        let h = jobs
            .try_begin(
                RipJobSource::Desktop,
                &request(vec![1]),
                EventSink::headless(),
            )
            .unwrap();
        drop(h);
        assert_eq!(jobs.status().state, RipJobState::Failed);
        assert!(!jobs.status().is_running());
    }

    #[test]
    fn idle_status_shape() {
        let v = serde_json::to_value(RipJobs::default().status()).unwrap();
        assert_eq!(v["state"], "idle");
        assert!(v["jobId"].is_null());
        assert_eq!(v["tracks"], serde_json::json!([]));
        assert_eq!(v["importedTrackIds"], serde_json::json!([]));
    }
}

//! 解析ジョブを少数のスレッドで並列に回す (#298)。
//!
//! - 解析 (デコード + DSP) だけをワーカスレッドで行い、結果は呼び出し元スレッドの
//!   コールバックへ 1 件ずつ渡す。DB への保存や進捗通知はコールバック側 (= 1 スレッド) で
//!   行うので、書き込みは直列のまま。
//! - デコード済み PCM は曲の長さに比例する (60 分 44.1kHz で約 635 MB)。長尺 (DJ ミックス等) を
//!   並列数ぶん同時に抱えないよう、[`LONG_TRACK_MS`] 以上の曲は他の解析と重ねずに単独で走らせる。

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::sync_channel;
use std::sync::{Condvar, Mutex};

use crate::models::TrackAnalysis;

/// これ以上の長さ (ms) の曲は単独で解析する。
pub(super) const LONG_TRACK_MS: i64 = 20 * 60 * 1000;

/// 解析 1 件ぶんの入力。
pub(super) struct Job {
    pub path: String,
    pub track_id: i64,
    /// DB 上の曲の長さ。不明なら通常の曲として扱う。
    pub duration_ms: Option<i64>,
}

/// `jobs` を `threads` 本で解析し、終わった順に `on_result(jobs のインデックス, 結果)` を
/// 呼び出し元スレッドで呼ぶ。全件終わるまで戻らない。
pub(super) fn run<F>(jobs: &[Job], threads: usize, on_result: F)
where
    F: FnMut(usize, Result<TrackAnalysis, String>),
{
    run_with(
        jobs,
        threads,
        |job| super::analyze_path(&job.path, job.track_id),
        on_result,
    )
}

/// [`run`] の本体 (解析関数を差し替えられるのはテストのため)。
pub(super) fn run_with<T, A, F>(jobs: &[Job], threads: usize, analyze: A, mut on_result: F)
where
    T: Send,
    A: Fn(&Job) -> Result<T, String> + Sync,
    F: FnMut(usize, Result<T, String>),
{
    if jobs.is_empty() {
        return;
    }
    let threads = threads.clamp(1, jobs.len());
    let next = AtomicUsize::new(0);
    let gate = Gate::new(threads);
    // 結果は小さいので詰まらないが、念のため上限付き (受け手が遅いときは解析側が待つ)。
    let (tx, rx) = sync_channel::<(usize, Result<T, String>)>(threads);

    std::thread::scope(|s| {
        let mut spawned = 0usize;
        for n in 0..threads {
            let tx = tx.clone();
            let (next, gate, analyze) = (&next, &gate, &analyze);
            let res = std::thread::Builder::new()
                .name(format!("analyzer-{n}"))
                .spawn_scoped(s, move || loop {
                    let idx = next.fetch_add(1, Ordering::SeqCst);
                    let Some(job) = jobs.get(idx) else { break };
                    let long = job.duration_ms.is_some_and(|d| d >= LONG_TRACK_MS);
                    let permit = gate.acquire(if long { threads } else { 1 });
                    let result = analyze_guarded(analyze, job);
                    drop(permit);
                    if tx.send((idx, result)).is_err() {
                        break;
                    }
                });
            match res {
                Ok(_) => spawned += 1,
                Err(e) => {
                    // 作れた分で進める。
                    eprintln!("analyzer: spawn worker failed: {e}");
                    break;
                }
            }
        }
        drop(tx);
        if spawned == 0 {
            // 1 本も作れなければ、このスレッドで逐次に回す。
            for (idx, job) in jobs.iter().enumerate() {
                on_result(idx, analyze_guarded(&analyze, job));
            }
            return;
        }
        for (idx, result) in rx {
            on_result(idx, result);
        }
    });
}

/// 解析中のパニックをその曲の失敗として扱う (ワーカごと落とさない)。
fn analyze_guarded<T, A>(analyze: &A, job: &Job) -> Result<T, String>
where
    A: Fn(&Job) -> Result<T, String>,
{
    catch_unwind(AssertUnwindSafe(|| analyze(job)))
        .unwrap_or_else(|_| Err("analysis panicked".to_string()))
}

/// 重み付きの FIFO セマフォ。来た順に、必要な枠が空くまで待つ (長尺が後続の短い曲に
/// 追い越され続けて飢えないように順番を守る)。
struct Gate {
    capacity: usize,
    state: Mutex<GateState>,
    cv: Condvar,
}

struct GateState {
    free: usize,
    next_ticket: u64,
    serving: u64,
}

struct Permit<'a> {
    gate: &'a Gate,
    weight: usize,
}

impl Gate {
    fn new(capacity: usize) -> Self {
        Gate {
            capacity,
            state: Mutex::new(GateState {
                free: capacity,
                next_ticket: 0,
                serving: 0,
            }),
            cv: Condvar::new(),
        }
    }

    fn acquire(&self, weight: usize) -> Permit<'_> {
        let weight = weight.clamp(1, self.capacity);
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let ticket = st.next_ticket;
        st.next_ticket += 1;
        while !(st.serving == ticket && st.free >= weight) {
            st = self.cv.wait(st).unwrap_or_else(|e| e.into_inner());
        }
        st.free -= weight;
        st.serving += 1;
        self.cv.notify_all();
        Permit { gate: self, weight }
    }
}

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        let mut st = self.gate.state.lock().unwrap_or_else(|e| e.into_inner());
        st.free += self.weight;
        self.gate.cv.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn job(i: i64, duration_ms: Option<i64>) -> Job {
        Job {
            path: format!("{i}.wav"),
            track_id: i,
            duration_ms,
        }
    }

    /// 全件がちょうど 1 回ずつ、正しい結果と組で返る。失敗とパニックも結果として返る。
    #[test]
    fn every_job_reported_once_with_its_result() {
        let jobs: Vec<Job> = (0..200).map(|i| job(i, Some(1000))).collect();
        let mut seen = vec![0usize; jobs.len()];
        run_with(
            &jobs,
            4,
            |j| match j.track_id % 10 {
                3 => Err(format!("fail {}", j.track_id)),
                7 => panic!("boom"),
                _ => Ok(j.track_id * 2),
            },
            |idx, r| {
                seen[idx] += 1;
                let id = jobs[idx].track_id;
                match id % 10 {
                    3 => assert_eq!(r, Err(format!("fail {id}"))),
                    7 => assert_eq!(r, Err("analysis panicked".to_string())),
                    _ => assert_eq!(r, Ok(id * 2)),
                }
            },
        );
        assert!(seen.iter().all(|&n| n == 1));
    }

    /// 並列数を超えて同時に走らず、長尺は他と重ならない。
    #[test]
    fn concurrency_is_bounded_and_long_tracks_run_alone() {
        let jobs: Vec<Job> = (0..40)
            .map(|i| {
                let d = if i % 9 == 4 { LONG_TRACK_MS + 1 } else { 60_000 };
                job(i, Some(d))
            })
            .collect();
        let running = AtomicUsize::new(0);
        let max_running = AtomicUsize::new(0);
        let long_overlap = AtomicUsize::new(0);
        let long_running = AtomicUsize::new(0);
        let mut count = 0;
        run_with(
            &jobs,
            3,
            |j| {
                let long = j.duration_ms.unwrap() >= LONG_TRACK_MS;
                let now = running.fetch_add(1, Ordering::SeqCst) + 1;
                max_running.fetch_max(now, Ordering::SeqCst);
                if long {
                    long_running.fetch_add(1, Ordering::SeqCst);
                }
                if long_running.load(Ordering::SeqCst) > 0 && now > 1 {
                    long_overlap.fetch_add(1, Ordering::SeqCst);
                }
                std::thread::sleep(Duration::from_millis(5));
                if long {
                    long_running.fetch_sub(1, Ordering::SeqCst);
                }
                running.fetch_sub(1, Ordering::SeqCst);
                Ok(())
            },
            |_, r| {
                assert!(r.is_ok());
                count += 1;
            },
        );
        assert_eq!(count, jobs.len());
        assert!(max_running.load(Ordering::SeqCst) <= 3);
        assert!(max_running.load(Ordering::SeqCst) >= 2, "should actually run in parallel");
        assert_eq!(long_overlap.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn empty_and_single_thread() {
        run_with(&[], 4, |_| Ok::<(), String>(()), |_, _| panic!("no jobs"));
        let jobs: Vec<Job> = (0..5).map(|i| job(i, None)).collect();
        let mut order = Vec::new();
        run_with(&jobs, 1, |j| Ok(j.track_id), |idx, r| order.push((idx, r.unwrap())));
        // 1 本なら投入順に返る。
        assert_eq!(order, vec![(0, 0), (1, 1), (2, 2), (3, 3), (4, 4)]);
    }
}

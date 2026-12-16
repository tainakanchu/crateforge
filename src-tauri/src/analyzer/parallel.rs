//! 解析ジョブを少数のスレッドで並列に回す (#298)。
//!
//! - 解析 (デコード + DSP) だけをワーカスレッドで行い、結果は呼び出し元スレッドの
//!   コールバックへ 1 件ずつ渡す。DB への保存や進捗通知はコールバック側 (= 1 スレッド) で
//!   行うので、書き込みは直列のまま。
//! - デコード済み PCM (モノ f32) は「長さ × サンプリングレート」に比例する (60 分 44.1kHz で約 635 MB)。
//!   1 枠あたりの PCM が「20 分 44.1kHz の曲」 ([`EXCLUSIVE_PCM_BYTES`]、約 212 MB) を超えないよう、
//!   それ以上と見込まれる曲 (長尺の DJ ミックス、ハイレゾ、長さ不明) は他の解析と重ねずに単独で走らせる
//!   ([`Job::exclusive`])。

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::sync_channel;
use std::sync::{Condvar, Mutex};

use crate::models::TrackAnalysis;

/// この長さ (ms) 以上でレート不明の曲は単独で解析する。
pub(super) const LONG_TRACK_MS: i64 = 20 * 60 * 1000;

/// 1 枠あたりに許すデコード済み PCM の見込みバイト数 (20 分 × 44.1kHz × モノ f32 ≒ 212 MB)。
/// これ以上と見込まれる曲は単独で解析する。
pub(super) const EXCLUSIVE_PCM_BYTES: u64 = 20 * 60 * 44_100 * 4;

/// レート不明のときに仮定するサンプリングレート。
const ASSUMED_RATE_HZ: u64 = 48_000;

/// 解析 1 件ぶんの入力。
pub(super) struct Job {
    pub path: String,
    pub track_id: i64,
    /// DB 上の曲の長さ (`tracks.total_time_ms`)。不明 (NULL / 0 以下) なら単独で解析する。
    pub duration_ms: Option<i64>,
    /// DB 上のサンプリングレート (`tracks.sample_rate_hz`)。不明なら 48kHz と仮定する。
    pub sample_rate_hz: Option<i64>,
}

impl Job {
    /// 他の解析と重ねずに単独で走らせるべきか。
    ///
    /// - 長さが不明 (NULL / 0 以下): どれだけ大きいか分からないので単独。
    /// - レート不明で 20 分以上: 単独。
    /// - 見込みのデコード済み PCM (長さ秒 × レート × 4 B) が [`EXCLUSIVE_PCM_BYTES`] 以上: 単独。
    ///   レート不明なら 48kHz で見積もる。
    pub(super) fn exclusive(&self) -> bool {
        let Some(ms) = self.duration_ms.filter(|&d| d > 0) else {
            return true;
        };
        let rate = match self.sample_rate_hz.filter(|&r| r > 0) {
            Some(r) => r as u64,
            None if ms >= LONG_TRACK_MS => return true,
            None => ASSUMED_RATE_HZ,
        };
        let bytes = (ms as u64).saturating_mul(rate).saturating_mul(4) / 1000;
        bytes >= EXCLUSIVE_PCM_BYTES
    }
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
                    let permit = gate.acquire(if job.exclusive() { threads } else { 1 });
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
                    crate::elog!("analyzer: spawn worker failed: {e}");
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
            sample_rate_hz: Some(44_100),
        }
    }

    fn job_rate(duration_ms: Option<i64>, sample_rate_hz: Option<i64>) -> Job {
        Job {
            path: String::new(),
            track_id: 0,
            duration_ms,
            sample_rate_hz,
        }
    }

    /// 単独実行の判定: 長さ不明・長尺・ハイレゾは単独、通常の曲は並列。
    #[test]
    fn exclusive_by_estimated_pcm_bytes() {
        const MIN: i64 = 60 * 1000;
        // 長さ不明 (NULL / 0 / 負) は単独。
        assert!(job_rate(None, Some(44_100)).exclusive());
        assert!(job_rate(Some(0), Some(44_100)).exclusive());
        assert!(job_rate(Some(-5), None).exclusive());
        // 通常の 3 分 44.1kHz は並列。
        assert!(!job_rate(Some(3 * MIN), Some(44_100)).exclusive());
        // レート不明でも短ければ 48kHz 仮定で並列、20 分以上は単独。
        assert!(!job_rate(Some(3 * MIN), None).exclusive());
        assert!(job_rate(Some(20 * MIN), None).exclusive());
        // 44.1kHz はちょうど 20 分から単独、その手前は並列。
        assert!(job_rate(Some(20 * MIN), Some(44_100)).exclusive());
        assert!(!job_rate(Some(20 * MIN - 1000), Some(44_100)).exclusive());
        // 20 分未満でもハイレゾは単独 (19 分 96kHz、11 分 192kHz)。
        assert!(job_rate(Some(19 * MIN), Some(96_000)).exclusive());
        assert!(job_rate(Some(11 * MIN), Some(192_000)).exclusive());
        // 長尺ミックスは単独。
        assert!(job_rate(Some(60 * MIN), Some(44_100)).exclusive());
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
                let d = if i % 9 == 4 {
                    LONG_TRACK_MS + 1
                } else {
                    60_000
                };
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
                let long = j.exclusive();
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
        assert!(
            max_running.load(Ordering::SeqCst) >= 2,
            "should actually run in parallel"
        );
        assert_eq!(long_overlap.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn empty_and_single_thread() {
        run_with(&[], 4, |_| Ok::<(), String>(()), |_, _| panic!("no jobs"));
        let jobs: Vec<Job> = (0..5).map(|i| job(i, None)).collect();
        let mut order = Vec::new();
        run_with(
            &jobs,
            1,
            |j| Ok(j.track_id),
            |idx, r| order.push((idx, r.unwrap())),
        );
        // 1 本なら投入順に返る。
        assert_eq!(order, vec![(0, 0), (1, 1), (2, 2), (3, 3), (4, 4)]);
    }
}

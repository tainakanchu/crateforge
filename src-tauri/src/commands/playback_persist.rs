//! 再生キュー / 再生状態の永続化と起動時復元 (#159)。
//!
//! 書き込みは専用ワーカー (`persist_worker`) が 1 秒ごとに `AudioPlayer` のスナップショットを
//! 取り、前回書いた内容と比較して必要なときだけ行う:
//! - キュー (queue / order) が変わった → `play_queue` を書き直し + `playback_state` 更新
//! - 現在位置 (order_pos)・曲・shuffle / repeat / volume が変わった → `playback_state` のみ
//! - 再生位置だけが動いている → `POSITION_INTERVAL` ごとに `playback_state` のみ
//!
//! 1 秒刻みでまとめるので、音量スライダーのドラッグ等で連続変更されても書き込みは
//! 最大 1 回/秒 (= デバウンス)。アプリ終了時 (`RunEvent::Exit`) は `flush` で即時保存する。
//!
//! Preview / Audition (#119) 中は「本来の」曲・位置を上書きしない: preview 曲が
//! 読み込まれている間は、最後に保存した通常再生の曲・位置を据え置く。
//!
//! ライブラリ外の一時再生曲 (`crate::transient`、負の ID) は保存しない: 次回起動時には
//! レジストリが空で解決できないため。キューからは取り除き、再生中の曲なら「曲なし」で保存する。

use std::sync::Mutex;
use std::time::{Duration, Instant};

use tauri::{AppHandle, Manager};

use std::collections::HashSet;

use crate::audio::{prune_queue, AudioPlayer, PlayerSnapshot};
use crate::commands::library::open_db;
use crate::commands::playback::PreviewMode;
use crate::db::playback::PersistedPlayback;
use crate::db::Database;
use crate::transient::is_transient_id;

/// 位置だけが動いているときの保存間隔。
const POSITION_INTERVAL: Duration = Duration::from_secs(5);
/// ワーカーの確認間隔 (= 変更のデバウンス幅)。
const TICK: Duration = Duration::from_secs(1);

/// 永続化ワーカーの状態 (Tauri managed state)。
#[derive(Default)]
pub struct PlaybackPersister {
    inner: Mutex<PersisterInner>,
    /// 起動時に DB から再生状態を復元したか。フロントはこれが true なら
    /// shuffle / repeat / volume をストアから押し込まず、バックエンドから取り込む。
    restored: std::sync::atomic::AtomicBool,
}

#[derive(Default)]
struct PersisterInner {
    /// ワーカー専用の DB 接続 (毎回 open してマイグレーションを走らせないよう保持)。
    db: Option<Database>,
    /// 最後に書いた内容。
    last: Option<PersistedPlayback>,
    last_write: Option<Instant>,
    /// 起動時に現在曲を読み込めなかった (ファイル欠損・デバイス無し等) ときの保存済み曲・位置 (#201)。
    pending: Option<PendingRestore>,
}

/// 「保留中の復元」(#201)。復元時に現在曲を読み込めなかった場合、ユーザーが何か再生を
/// 始める / キューを空にする / 現在位置を動かすまでは、保存済みの track_id / position_ms を
/// 「曲なし」で上書きせずに保存し続ける (ドライブを繋ぎ直して再起動すれば元の曲・位置に戻る)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PendingRestore {
    track_id: i64,
    position_ms: u64,
    /// 復元時の再生順上の位置。ここから動いたら「ユーザーが現在曲を変えた」とみなす。
    order_pos: Option<usize>,
    /// 復元時にキューが空でなかったか。空にされたら「現在曲をクリアした」とみなす。
    had_queue: bool,
}

/// 保留中の復元をスナップショットに反映する。まだ有効なら曲・位置を差し込み、
/// preview 中であっても保留中の曲を「本来の曲」として扱うため true を返す
/// (呼び出し側は `preview_active` を無視する)。ユーザー操作で無効になったら破棄する。
fn apply_pending(
    snap: &mut PlayerSnapshot,
    preview_active: bool,
    pending: &mut Option<PendingRestore>,
) -> bool {
    let Some(p) = *pending else {
        return false;
    };
    let previewing = snap.preview || preview_active;
    let user_changed = snap.track_id.is_some()
        || (p.had_queue && snap.queue.is_empty())
        || snap.order_pos != p.order_pos;
    if !previewing && user_changed {
        *pending = None;
        return false;
    }
    snap.track_id = Some(p.track_id);
    snap.position_ms = p.position_ms;
    snap.preview = false;
    true
}

impl PlaybackPersister {
    pub fn restored(&self) -> bool {
        self.restored.load(std::sync::atomic::Ordering::Relaxed)
    }
}

/// 何を書くべきかの判定結果。
#[derive(Debug, PartialEq, Eq)]
enum WritePlan {
    None,
    StateOnly,
    QueueAndState,
}

/// スナップショット → 保存内容。preview 曲が読み込まれている間は、
/// 前回保存した通常再生の曲・位置を据え置く。一時再生曲は取り除く。
fn to_persisted(
    snap: &PlayerSnapshot,
    preview_active: bool,
    last: Option<&PersistedPlayback>,
) -> PersistedPlayback {
    let (track_id, position_ms) = if snap.preview || preview_active {
        last.map(|l| (l.track_id, l.position_ms))
            .unwrap_or((None, 0))
    } else {
        (snap.track_id, snap.position_ms)
    };
    let (track_id, position_ms) = match track_id {
        Some(tid) if is_transient_id(tid) => (None, 0),
        other => (other, position_ms),
    };
    let transient: HashSet<i64> = snap
        .queue
        .iter()
        .copied()
        .filter(|&tid| is_transient_id(tid))
        .collect();
    let (queue, order, order_pos) = if transient.is_empty() {
        (snap.queue.clone(), snap.order.clone(), snap.order_pos)
    } else {
        prune_queue(&snap.queue, &snap.order, snap.order_pos, &transient)
    };
    PersistedPlayback {
        queue,
        order,
        order_pos,
        track_id,
        position_ms,
        shuffle: snap.shuffle,
        repeat: snap.repeat,
        volume: snap.volume,
    }
}

fn plan(
    next: &PersistedPlayback,
    last: Option<&PersistedPlayback>,
    since_last_write: Option<Duration>,
    force: bool,
) -> WritePlan {
    let Some(last) = last else {
        return WritePlan::QueueAndState;
    };
    if next.queue != last.queue || next.order != last.order {
        return WritePlan::QueueAndState;
    }
    let state_changed = next.order_pos != last.order_pos
        || next.track_id != last.track_id
        || next.shuffle != last.shuffle
        || next.repeat != last.repeat
        || (next.volume - last.volume).abs() > f32::EPSILON;
    if state_changed {
        return WritePlan::StateOnly;
    }
    if next.position_ms != last.position_ms {
        let due = since_last_write.is_none_or(|d| d >= POSITION_INTERVAL);
        if force || due {
            return WritePlan::StateOnly;
        }
    }
    WritePlan::None
}

/// スナップショットを取り、必要なら保存する。`force` は位置の間引きを無視する (終了時)。
fn persist_once(app: &AppHandle, force: bool) {
    let mut snap = {
        let player = app.state::<Mutex<AudioPlayer>>();
        let Ok(p) = player.lock() else { return };
        p.snapshot()
    };
    // Cast 中の AudioPlayer は位置を持たないので、Cast の位置で保存する
    // (次回起動時はその位置からローカルで一時停止状態に復元される)。
    if snap.track_id.is_some() {
        if let Some(pos) = app
            .try_state::<crate::playback_target::PlaybackCoordinator>()
            .and_then(|c| c.cast_position())
        {
            snap.position_ms = pos;
        }
    }
    let mut preview_active = app.state::<PreviewMode>().get();
    let persister = app.state::<PlaybackPersister>();
    let Ok(mut inner) = persister.inner.lock() else {
        return;
    };
    if apply_pending(&mut snap, preview_active, &mut inner.pending) {
        preview_active = false;
    }
    let next = to_persisted(&snap, preview_active, inner.last.as_ref());
    let since = inner.last_write.map(|t| t.elapsed());
    let include_queue = match plan(&next, inner.last.as_ref(), since, force) {
        WritePlan::None => return,
        WritePlan::StateOnly => false,
        WritePlan::QueueAndState => true,
    };
    if inner.db.is_none() {
        match open_db(app) {
            Ok(db) => inner.db = Some(db),
            Err(e) => {
                crate::logging::write_line("warn", &format!("playback persist: {}", e));
                return;
            }
        }
    }
    let Some(db) = inner.db.as_ref() else { return };
    match db.save_playback(&next, include_queue) {
        Ok(()) => {
            inner.last = Some(next);
            inner.last_write = Some(Instant::now());
        }
        Err(e) => {
            crate::logging::write_line("warn", &format!("playback persist failed: {}", e));
            // 接続が壊れている可能性があるので次回開き直す。
            inner.db = None;
        }
    }
}

/// 永続化ワーカー。`restore` の後に起動する (先に動くと空状態で上書きしてしまうため)。
pub fn persist_worker(app: AppHandle) {
    loop {
        std::thread::sleep(TICK);
        persist_once(&app, false);
    }
}

/// アプリ終了時の即時保存。
pub fn flush(app: &AppHandle) {
    persist_once(app, true);
}

/// 起動時に保存済みのキューと再生状態を `AudioPlayer` へ復元する。
/// 曲は一時停止状態で保存位置に読み込み、自動再生はしない。
pub fn restore(app: &AppHandle) {
    let db = match open_db(app) {
        Ok(db) => db,
        Err(e) => {
            crate::logging::write_line("warn", &format!("playback restore: {}", e));
            return;
        }
    };
    let saved = match db.load_playback() {
        Ok(Some(s)) => s,
        Ok(None) => return,
        Err(e) => {
            crate::logging::write_line("warn", &format!("playback restore failed: {}", e));
            return;
        }
    };

    let player = app.state::<Mutex<AudioPlayer>>();
    let pending = player
        .lock()
        .ok()
        .and_then(|mut p| restore_into(&db, &mut p, &saved));
    if let Ok(mut inner) = app.state::<PlaybackPersister>().inner.lock() {
        inner.pending = pending;
    }
    app.state::<PlaybackPersister>()
        .restored
        .store(true, std::sync::atomic::Ordering::Relaxed);
}

/// 保存済みの再生状態を `player` へ反映する。現在曲を読み込めなかった
/// (ファイル欠損・デバイス無し等) 場合は「保留中の復元」を返す (#201)。
fn restore_into(
    db: &Database,
    p: &mut AudioPlayer,
    saved: &PersistedPlayback,
) -> Option<PendingRestore> {
    let track = saved.track_id.and_then(|tid| {
        let t = db.get_track_by_track_id(tid).ok().flatten()?;
        let path = t.location_path.clone().filter(|p| !p.is_empty())?;
        let gain_db = db
            .get_analysis(tid)
            .ok()
            .flatten()
            .and_then(|a| a.replaygain_db);
        Some((tid, path, t.total_time_ms.unwrap_or(0) as u64, gain_db))
    });

    p.set_volume(saved.volume);
    p.restore_queue(
        saved.queue.clone(),
        saved.order.clone(),
        saved.order_pos,
        saved.shuffle,
        saved.repeat,
    );
    let loaded = match track {
        // ファイル欠損・デバイス無しなどで読めなくてもキューの復元は活かす。
        Some((tid, path, duration, gain_db)) => {
            match p.load_paused(&path, tid, duration, gain_db, saved.position_ms) {
                Ok(()) => true,
                Err(e) => {
                    crate::logging::write_line("warn", &format!("playback restore: {}", e));
                    false
                }
            }
        }
        None => false,
    };
    if loaded {
        return None;
    }
    let snap = p.snapshot();
    saved.track_id.map(|track_id| PendingRestore {
        track_id,
        position_ms: saved.position_ms,
        order_pos: snap.order_pos,
        had_queue: !snap.queue.is_empty(),
    })
}

/// 起動時に DB から再生状態を復元したか (フロントのマウント時同期の向きを決める)。
#[tauri::command]
pub fn get_playback_restored(persister: tauri::State<'_, PlaybackPersister>) -> bool {
    persister.restored()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::RepeatMode;

    fn snap() -> PlayerSnapshot {
        PlayerSnapshot {
            queue: vec![1, 2, 3],
            order: vec![0, 1, 2],
            order_pos: Some(1),
            track_id: Some(2),
            position_ms: 10_000,
            shuffle: false,
            repeat: RepeatMode::Off,
            volume: 0.8,
            preview: false,
        }
    }

    #[test]
    fn first_write_includes_queue() {
        let next = to_persisted(&snap(), false, None);
        assert_eq!(plan(&next, None, None, false), WritePlan::QueueAndState);
    }

    #[test]
    fn position_only_changes_are_throttled() {
        let last = to_persisted(&snap(), false, None);
        let mut s = snap();
        s.position_ms = 11_000;
        let next = to_persisted(&s, false, Some(&last));
        assert_eq!(
            plan(&next, Some(&last), Some(Duration::from_secs(1)), false),
            WritePlan::None
        );
        assert_eq!(
            plan(&next, Some(&last), Some(POSITION_INTERVAL), false),
            WritePlan::StateOnly
        );
        // 終了時は間引かない。
        assert_eq!(
            plan(&next, Some(&last), Some(Duration::from_secs(1)), true),
            WritePlan::StateOnly
        );
        // 変化が無ければ書かない。
        assert_eq!(plan(&last, Some(&last), None, true), WritePlan::None);
    }

    #[test]
    fn queue_and_state_changes_are_written_immediately() {
        let last = to_persisted(&snap(), false, None);
        let mut s = snap();
        s.order = vec![0, 2, 1];
        let next = to_persisted(&s, false, Some(&last));
        assert_eq!(
            plan(&next, Some(&last), Some(Duration::ZERO), false),
            WritePlan::QueueAndState
        );
        let mut s = snap();
        s.volume = 0.5;
        let next = to_persisted(&s, false, Some(&last));
        assert_eq!(
            plan(&next, Some(&last), Some(Duration::ZERO), false),
            WritePlan::StateOnly
        );
    }

    /// 一時再生曲 (負の ID) はキューから除いて保存し、再生中なら「曲なし」で保存する。
    #[test]
    fn transient_tracks_are_not_persisted() {
        let mut s = snap();
        s.queue = vec![-1, 2, -2, 3];
        s.order = vec![0, 1, 2, 3];
        s.order_pos = Some(2);
        s.track_id = Some(-2);
        let next = to_persisted(&s, false, None);
        assert_eq!(next.queue, vec![2, 3]);
        assert_eq!(next.order, vec![0, 1]);
        // 消えた現在位置は直後に残る曲 (3) を指す。
        assert_eq!(next.order_pos, Some(1));
        assert_eq!(next.track_id, None);
        assert_eq!(next.position_ms, 0);

        // 全部が一時再生曲なら空のキューになる。
        let mut s = snap();
        s.queue = vec![-1, -2];
        s.order = vec![1, 0];
        s.order_pos = Some(0);
        s.track_id = Some(-2);
        let next = to_persisted(&s, false, None);
        assert!(next.queue.is_empty() && next.order.is_empty());
        assert_eq!(next.order_pos, None);
        assert_eq!(next.track_id, None);

        // ライブラリの曲を再生中なら従来どおり保存する。
        let mut s = snap();
        s.queue = vec![1, -1, 2];
        s.track_id = Some(2);
        s.order_pos = Some(2);
        let next = to_persisted(&s, false, None);
        assert_eq!(next.queue, vec![1, 2]);
        assert_eq!(next.order_pos, Some(1));
        assert_eq!(next.track_id, Some(2));
        assert_eq!(next.position_ms, 10_000);
    }

    #[test]
    fn preview_keeps_last_real_track_and_position() {
        let last = to_persisted(&snap(), false, None);
        let mut s = snap();
        s.track_id = Some(99);
        s.position_ms = 3_000;
        s.preview = true;
        let next = to_persisted(&s, false, Some(&last));
        assert_eq!(next.track_id, Some(2));
        assert_eq!(next.position_ms, 10_000);
        assert_eq!(plan(&next, Some(&last), None, true), WritePlan::None);

        // バックエンドの preview フラグだけ立っている (曲終端後の停止中など) 場合も同様。
        let mut s = snap();
        s.track_id = None;
        let next = to_persisted(&s, true, Some(&last));
        assert_eq!(next.track_id, Some(2));
    }

    /// 保存済みの再生状態を一時 DB に作る。現在曲 (20) のファイルは存在しないパス。
    fn db_with_missing_current_track() -> (Database, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open_memory().unwrap();
        for id in [10, 20, 30] {
            let path = dir.path().join(format!("missing-{}.flac", id));
            db.conn
                .execute(
                    "INSERT INTO tracks (track_id, name, location_path) VALUES (?1, 't', ?2)",
                    rusqlite::params![id, path.to_string_lossy()],
                )
                .unwrap();
        }
        let saved = PersistedPlayback {
            queue: vec![10, 20, 30],
            order: vec![0, 1, 2],
            order_pos: Some(1),
            track_id: Some(20),
            position_ms: 42_500,
            shuffle: false,
            repeat: RepeatMode::All,
            volume: 0.6,
        };
        db.save_playback(&saved, true).unwrap();
        (db, dir)
    }

    /// ワーカーの 1 回分 (`persist_once` から AppHandle 依存を除いたもの)。
    fn tick(
        db: &Database,
        snap: PlayerSnapshot,
        pending: &mut Option<PendingRestore>,
        last: &mut Option<PersistedPlayback>,
    ) {
        let mut snap = snap;
        apply_pending(&mut snap, false, pending);
        let next = to_persisted(&snap, false, last.as_ref());
        let include_queue = match plan(&next, last.as_ref(), None, true) {
            WritePlan::None => return,
            WritePlan::StateOnly => false,
            WritePlan::QueueAndState => true,
        };
        db.save_playback(&next, include_queue).unwrap();
        *last = Some(next);
    }

    /// #201: 現在曲のファイルが無くて読み込めなくても、定期保存で track_id / 位置を失わない。
    /// キューは通常どおり復元・保存される。
    #[test]
    fn missing_file_on_restore_keeps_track_and_position() {
        let (db, _dir) = db_with_missing_current_track();
        let saved = db.load_playback().unwrap().unwrap();
        let mut player = AudioPlayer::new();
        let mut pending = restore_into(&db, &mut player, &saved);
        assert!(pending.is_some());
        let snap = player.snapshot();
        assert_eq!(snap.track_id, None);
        assert_eq!(snap.queue, vec![10, 20, 30]);
        assert_eq!(snap.order_pos, Some(1));

        let mut last = None;
        tick(&db, player.snapshot(), &mut pending, &mut last);
        tick(&db, player.snapshot(), &mut pending, &mut last);
        let stored = db.load_playback().unwrap().unwrap();
        assert_eq!(stored, saved);

        // キュー操作 (現在位置は変えない) も保存され、保留中の曲は維持される。
        player.enqueue(30);
        tick(&db, player.snapshot(), &mut pending, &mut last);
        let stored = db.load_playback().unwrap().unwrap();
        assert_eq!(stored.queue, vec![10, 20, 30, 30]);
        assert_eq!(stored.track_id, Some(20));
        assert_eq!(stored.position_ms, 42_500);
    }

    /// #201: ユーザーが別の曲を再生したら、以降は通常どおり更新される。
    #[test]
    fn pending_restore_is_dropped_after_user_plays_another_track() {
        let (db, _dir) = db_with_missing_current_track();
        let saved = db.load_playback().unwrap().unwrap();
        let mut player = AudioPlayer::new();
        let mut pending = restore_into(&db, &mut player, &saved);
        let mut last = None;
        tick(&db, player.snapshot(), &mut pending, &mut last);

        // 別の曲 (30) の再生を開始した状態。
        let mut s = player.snapshot();
        s.order_pos = Some(2);
        s.track_id = Some(30);
        s.position_ms = 1_000;
        tick(&db, s, &mut pending, &mut last);
        assert!(pending.is_none());
        let stored = db.load_playback().unwrap().unwrap();
        assert_eq!(stored.track_id, Some(30));
        assert_eq!(stored.position_ms, 1_000);
        assert_eq!(stored.order_pos, Some(2));

        // 停止して曲なしになっても、保留中の曲は復活しない。
        let mut s = player.snapshot();
        s.order_pos = Some(2);
        tick(&db, s, &mut pending, &mut last);
        let stored = db.load_playback().unwrap().unwrap();
        assert_eq!(stored.track_id, None);
    }

    /// #201: キューを空にしたら保留中の曲は破棄する。preview 中は維持する。
    #[test]
    fn pending_restore_follows_clear_and_ignores_preview() {
        let pending0 = PendingRestore {
            track_id: 2,
            position_ms: 10_000,
            order_pos: Some(1),
            had_queue: true,
        };
        let mut s = snap();
        s.track_id = None;
        s.position_ms = 0;

        // preview 中の曲は「ユーザーの再生」とみなさない。
        let mut pending = Some(pending0);
        let mut p = s.clone();
        p.track_id = Some(99);
        p.preview = true;
        assert!(apply_pending(&mut p, false, &mut pending));
        assert_eq!(pending, Some(pending0));
        let next = to_persisted(&p, false, None);
        assert_eq!((next.track_id, next.position_ms), (Some(2), 10_000));

        // キューを空にした。
        let mut c = s.clone();
        c.queue.clear();
        c.order.clear();
        c.order_pos = None;
        assert!(!apply_pending(&mut c, false, &mut pending));
        assert_eq!(pending, None);
        assert_eq!(to_persisted(&c, false, None).track_id, None);
    }
}

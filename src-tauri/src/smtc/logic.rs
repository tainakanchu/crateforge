//! OS メディアコントロールの判断部分 (OS の API に触れない純粋なロジック)。
//!
//! - OS から届いたボタン (souvlaki の `MediaControlEvent`) → 再生操作 ([`MediaAction`])
//! - バックエンドの再生状態 → OS に出す再生状態 ([`PlaybackStatus`])
//! - いつ OS へ送り直すか ([`SyncTracker`])
//! - トレイのメニューと Windows のタスクバーのボタンに出す内容 ([`NowPlaying`])

use std::time::{Duration, Instant};

use souvlaki::{MediaControlEvent, SeekDirection};

/// 方向だけのシーク (Windows の早送り / 巻き戻しボタンなど) で動かす量。
pub const DEFAULT_SEEK_STEP: Duration = Duration::from_secs(10);

/// 再生中に、OS 側が進めている位置と実際の位置のずれがこれを超えたら送り直す (シークとみなす)。
const DRIFT_TOLERANCE_MS: u64 = 2_000;

/// 変化が無くても、再生中はこの間隔で送り直す (OS 側の位置のずれを抑えるため)。
const RESYNC_INTERVAL: Duration = Duration::from_secs(5);

/// OS のボタンから行う再生操作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaAction {
    Play,
    Pause,
    Toggle,
    Next,
    Previous,
    Stop,
    /// 絶対位置 (ms) へシークする。
    SeekTo(u64),
    /// 今の位置から相対でシークする (ms)。
    SeekBy {
        forward: bool,
        ms: u64,
    },
    /// メインウィンドウを前面に出す (MPRIS の Raise)。
    Raise,
}

/// OS のボタンを再生操作に対応付ける。扱わないもの (音量・URI を開く・終了) は `None`。
///
/// 終了 (MPRIS の Quit) は扱わない: デスクトップのウィジェットから誤ってアプリごと
/// (トレイ常駐ならサーバーごと) 落ちないようにするため。
pub fn action_for_event(event: &MediaControlEvent) -> Option<MediaAction> {
    Some(match event {
        MediaControlEvent::Play => MediaAction::Play,
        MediaControlEvent::Pause => MediaAction::Pause,
        MediaControlEvent::Toggle => MediaAction::Toggle,
        MediaControlEvent::Next => MediaAction::Next,
        MediaControlEvent::Previous => MediaAction::Previous,
        MediaControlEvent::Stop => MediaAction::Stop,
        MediaControlEvent::Seek(dir) => MediaAction::SeekBy {
            forward: *dir == SeekDirection::Forward,
            ms: DEFAULT_SEEK_STEP.as_millis() as u64,
        },
        MediaControlEvent::SeekBy(dir, d) => MediaAction::SeekBy {
            forward: *dir == SeekDirection::Forward,
            ms: d.as_millis() as u64,
        },
        MediaControlEvent::SetPosition(p) => MediaAction::SeekTo(p.0.as_millis() as u64),
        MediaControlEvent::Raise => MediaAction::Raise,
        MediaControlEvent::SetVolume(_)
        | MediaControlEvent::OpenUri(_)
        | MediaControlEvent::Quit => return None,
    })
}

/// 相対シークの行き先。0 未満は 0 に、曲の長さが分かっていれば長さで頭打ちにする。
pub fn seek_by_target(position_ms: u64, duration_ms: u64, forward: bool, delta_ms: u64) -> u64 {
    let target = if forward {
        position_ms.saturating_add(delta_ms)
    } else {
        position_ms.saturating_sub(delta_ms)
    };
    if duration_ms > 0 {
        target.min(duration_ms)
    } else {
        target
    }
}

/// OS に出す再生状態。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackStatus {
    Playing,
    Paused,
    Stopped,
}

/// バックエンドの再生状態から OS に出す再生状態を決める。
/// 曲が読み込まれていて止まっている (一時停止・前回の状態を復元した直後) なら Paused、
/// 曲が無ければ Stopped。
pub fn playback_status(is_playing: bool, current_track_id: Option<i64>) -> PlaybackStatus {
    match (is_playing, current_track_id) {
        (true, Some(_)) => PlaybackStatus::Playing,
        (_, Some(_)) => PlaybackStatus::Paused,
        (_, None) => PlaybackStatus::Stopped,
    }
}

/// OS に出す内容 (曲情報 + 再生状態 + 位置)。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MediaSnapshot {
    pub track_id: Option<i64>,
    pub title: String,
    pub artist: String,
    pub album: String,
    /// ジャケットの URL ([`super::artwork::cover_url`])。無ければ (取り出し中も) `None`。
    pub artwork: Option<String>,
    pub is_playing: bool,
    pub position_ms: u64,
    pub duration_ms: u64,
}

/// OS に曲情報として送る分 (再生状態と位置を除いたもの)。前に送ったものと同じなら送り直さない。
/// 送るたびに画像が読み直され、OS の表示がちらつくため (macOS は一度外してから付け直す)。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Metadata {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub artwork: Option<String>,
    pub duration_ms: u64,
}

impl MediaSnapshot {
    pub fn metadata(&self) -> Metadata {
        Metadata {
            title: self.title.clone(),
            artist: self.artist.clone(),
            album: self.album.clone(),
            artwork: self.artwork.clone(),
            duration_ms: self.duration_ms,
        }
    }

    pub fn status(&self) -> PlaybackStatus {
        playback_status(self.is_playing, self.track_id)
    }

    /// トレイのメニューとタスクバーのボタンに出す分だけを取り出す。
    pub fn now_playing(&self) -> NowPlaying {
        NowPlaying {
            track_id: self.track_id,
            title: self.title.clone(),
            artist: self.artist.clone(),
            album: self.album.clone(),
            is_playing: self.status() == PlaybackStatus::Playing,
        }
    }

    /// 位置以外 (曲・メタデータ・再生中か・長さ)。これが変わったら必ず送る。
    fn same_identity(&self, other: &MediaSnapshot) -> bool {
        self.track_id == other.track_id
            && self.is_playing == other.is_playing
            && self.duration_ms == other.duration_ms
            && self.title == other.title
            && self.artist == other.artist
            && self.album == other.album
            && self.artwork == other.artwork
    }
}

/// トレイなどのメニュー・タスクバーのボタン・AppleScript に出す内容。再生位置は持たない (位置が進むだけでは
/// 変わらないので、`==` で比べて変わったときだけ描き直せる)。既定値は「曲なし」。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NowPlaying {
    pub track_id: Option<i64>,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub is_playing: bool,
}

impl NowPlaying {
    /// 再生 / 一時停止ボタンの表示 (押すとどうなるか)。
    pub fn toggle_label(&self) -> &'static str {
        if self.is_playing {
            "一時停止"
        } else {
            "再生"
        }
    }
}

/// 「前の曲」「次の曲」ボタンの表示。
pub const LABEL_PREVIOUS: &str = "前の曲";
pub const LABEL_NEXT: &str = "次の曲";

/// OS へ最後に送った内容を覚えておき、送り直しが要るかを決める。
///
/// 再生中の位置は OS 側が進めてくれるので、毎回は送らない。送るのは次のときだけ:
/// - 曲・メタデータ・再生中か・長さが変わった
/// - 再生中に、想定位置から [`DRIFT_TOLERANCE_MS`] を超えてずれた (シーク)
/// - 再生中で、前回から [`RESYNC_INTERVAL`] 経った
/// - 一時停止・停止中に位置が変わった (シーク)
#[derive(Debug, Default)]
pub struct SyncTracker {
    last: Option<(MediaSnapshot, Instant)>,
}

impl SyncTracker {
    /// `snap` を OS へ送るべきか。送るべきなら送ったものとして覚える。
    pub fn should_send(&mut self, snap: &MediaSnapshot, now: Instant) -> bool {
        if let Some((last, at)) = &self.last {
            if last.same_identity(snap) {
                let skip = if snap.is_playing {
                    let elapsed = now.saturating_duration_since(*at);
                    let expected = last.position_ms + elapsed.as_millis() as u64;
                    let drift = snap.position_ms.abs_diff(expected);
                    drift <= DRIFT_TOLERANCE_MS && elapsed < RESYNC_INTERVAL
                } else {
                    snap.position_ms == last.position_ms
                };
                if skip {
                    return false;
                }
            }
        }
        self.last = Some((snap.clone(), now));
        true
    }

    /// 次は必ず送るようにする (OS 側の連携を作り直したときなど)。
    pub fn reset(&mut self) {
        self.last = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use souvlaki::MediaPosition;

    #[test]
    fn buttons_map_to_actions() {
        use MediaControlEvent as E;
        assert_eq!(action_for_event(&E::Play), Some(MediaAction::Play));
        assert_eq!(action_for_event(&E::Pause), Some(MediaAction::Pause));
        assert_eq!(action_for_event(&E::Toggle), Some(MediaAction::Toggle));
        assert_eq!(action_for_event(&E::Next), Some(MediaAction::Next));
        assert_eq!(action_for_event(&E::Previous), Some(MediaAction::Previous));
        assert_eq!(action_for_event(&E::Stop), Some(MediaAction::Stop));
        assert_eq!(action_for_event(&E::Raise), Some(MediaAction::Raise));
        assert_eq!(
            action_for_event(&E::SetPosition(MediaPosition(Duration::from_millis(
                61_500
            )))),
            Some(MediaAction::SeekTo(61_500))
        );
        assert_eq!(
            action_for_event(&E::SeekBy(SeekDirection::Backward, Duration::from_secs(5))),
            Some(MediaAction::SeekBy {
                forward: false,
                ms: 5_000
            })
        );
        assert_eq!(
            action_for_event(&E::Seek(SeekDirection::Forward)),
            Some(MediaAction::SeekBy {
                forward: true,
                ms: 10_000
            })
        );
    }

    #[test]
    fn unsupported_buttons_are_ignored() {
        use MediaControlEvent as E;
        assert_eq!(action_for_event(&E::Quit), None);
        assert_eq!(action_for_event(&E::SetVolume(0.5)), None);
        assert_eq!(action_for_event(&E::OpenUri("file:///a.mp3".into())), None);
    }

    #[test]
    fn seek_by_clamps_to_track() {
        assert_eq!(seek_by_target(3_000, 200_000, false, 10_000), 0);
        assert_eq!(seek_by_target(30_000, 200_000, false, 10_000), 20_000);
        assert_eq!(seek_by_target(195_000, 200_000, true, 10_000), 200_000);
        // 長さ不明なら頭打ちにしない。
        assert_eq!(seek_by_target(195_000, 0, true, 10_000), 205_000);
    }

    #[test]
    fn status_follows_backend_state() {
        assert_eq!(playback_status(true, Some(1)), PlaybackStatus::Playing);
        assert_eq!(playback_status(false, Some(1)), PlaybackStatus::Paused);
        assert_eq!(playback_status(false, None), PlaybackStatus::Stopped);
        // 曲が無いのに再生中という食い違いは停止として出す。
        assert_eq!(playback_status(true, None), PlaybackStatus::Stopped);
    }

    fn snap(track: i64, playing: bool, pos: u64) -> MediaSnapshot {
        MediaSnapshot {
            track_id: Some(track),
            title: "t".into(),
            artist: "a".into(),
            album: "b".into(),
            artwork: None,
            is_playing: playing,
            position_ms: pos,
            duration_ms: 300_000,
        }
    }

    #[test]
    fn now_playing_ignores_position_but_follows_track_and_state() {
        let base = snap(1, true, 0).now_playing();
        assert_eq!(base, snap(1, true, 90_000).now_playing());
        assert_ne!(base, snap(2, true, 0).now_playing());
        assert_ne!(base, snap(1, false, 0).now_playing());
        let mut renamed = snap(1, true, 0);
        renamed.artist = "new".into();
        assert_ne!(base, renamed.now_playing());
        assert_eq!(
            MediaSnapshot::default().now_playing(),
            NowPlaying::default()
        );
    }

    #[test]
    fn toggle_label_follows_playing_state() {
        assert_eq!(snap(1, true, 0).now_playing().toggle_label(), "一時停止");
        assert_eq!(snap(1, false, 0).now_playing().toggle_label(), "再生");
        // 曲が無いのに再生中という食い違いは「再生」として出す。
        let mut odd = snap(1, true, 0);
        odd.track_id = None;
        assert_eq!(odd.now_playing().toggle_label(), "再生");
    }

    #[test]
    fn tracker_sends_first_and_on_changes() {
        let t0 = Instant::now();
        let mut tr = SyncTracker::default();
        assert!(tr.should_send(&snap(1, true, 0), t0));
        // 位置が想定どおり進んでいるだけなら送らない。
        let t1 = t0 + Duration::from_millis(500);
        assert!(!tr.should_send(&snap(1, true, 500), t1));
        // 曲が変わったら送る。
        assert!(tr.should_send(&snap(2, true, 0), t1));
        // 一時停止したら送る。
        assert!(tr.should_send(&snap(2, false, 0), t1));
        // メタデータが変わったら送る。
        let mut renamed = snap(2, false, 0);
        renamed.title = "new".into();
        assert!(tr.should_send(&renamed, t1));
    }

    #[test]
    fn artwork_is_sent_when_ready_and_metadata_is_not_repeated() {
        let t0 = Instant::now();
        let mut tr = SyncTracker::default();
        let plain = snap(1, true, 0);
        assert!(tr.should_send(&plain, t0));
        // ジャケットが取り出せたら送る。外れたときも送る。
        let mut with_art = plain.clone();
        with_art.artwork = Some("file:///a.jpg".into());
        assert!(tr.should_send(&with_art, t0));
        assert_ne!(plain.metadata(), with_art.metadata());
        assert!(!tr.should_send(&with_art, t0));
        // 位置合わせ・一時停止では、曲情報は同じ (送り直さない)。
        let mut later = with_art.clone();
        later.position_ms = 5_000;
        assert!(tr.should_send(&later, t0 + RESYNC_INTERVAL));
        assert_eq!(later.metadata(), with_art.metadata());
        later.is_playing = false;
        assert!(tr.should_send(&later, t0 + RESYNC_INTERVAL));
        assert_eq!(later.metadata(), with_art.metadata());
        assert!(tr.should_send(&plain, t0 + RESYNC_INTERVAL));
    }

    #[test]
    fn tracker_detects_seek_and_resyncs() {
        let t0 = Instant::now();
        let mut tr = SyncTracker::default();
        assert!(tr.should_send(&snap(1, true, 10_000), t0));
        // 1 秒後に 2 秒超先へ飛んでいたらシークとみなして送る。
        let t1 = t0 + Duration::from_secs(1);
        assert!(tr.should_send(&snap(1, true, 60_000), t1));
        // 変化が無くても 5 秒たったら送り直す。
        let t2 = t1 + Duration::from_secs(5);
        assert!(tr.should_send(&snap(1, true, 65_000), t2));
    }

    #[test]
    fn tracker_paused_sends_only_on_position_change() {
        let t0 = Instant::now();
        let mut tr = SyncTracker::default();
        assert!(tr.should_send(&snap(1, false, 1_000), t0));
        assert!(!tr.should_send(&snap(1, false, 1_000), t0 + Duration::from_secs(30)));
        assert!(tr.should_send(&snap(1, false, 5_000), t0 + Duration::from_secs(31)));
    }

    #[test]
    fn tracker_reset_forces_send() {
        let t0 = Instant::now();
        let mut tr = SyncTracker::default();
        assert!(tr.should_send(&snap(1, false, 0), t0));
        assert!(!tr.should_send(&snap(1, false, 0), t0));
        tr.reset();
        assert!(tr.should_send(&snap(1, false, 0), t0));
    }
}

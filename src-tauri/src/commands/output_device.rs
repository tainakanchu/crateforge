//! 出力デバイス選択 (#170) のコマンドと、起動時適用・抜去監視ワーカー。
//!
//! 選択は `app_state` の `output_device` キーに **デバイス名**、`output_device_id` キーに
//! **cpal の `DeviceId` (文字列)** で保存する (#203。空文字 / 未設定 = システム既定)。
//! 開くときは ID の一致を優先し、ID が無い旧い保存値や ID が変わった場合は名前で探す
//! ([`output::pick_device`])。
//!
//! - 起動時 (`apply_saved`): 再生状態の復元 (#159) より前に保存済みデバイスを開く。
//!   見つからなければシステム既定のまま続行し、フロントへ通知を積む (希望は保持)。
//! - 監視 (`watch_worker`、判断は [`Monitor`]):
//!   - 再生中の抜去: cpal のエラーコールバックがデバイス喪失を検知したら、希望のデバイスが
//!     まだ見えていればそれを、無ければシステム既定を開き直す。曲・位置・再生/一時停止は
//!     `AudioPlayer::replace_output` が引き継ぐ。開けるデバイスが無ければ定期的に再試行する。
//!   - 起動時にデバイスが 1 台も無かった: 後からつながったら同じ順で開く (#203)。
//!   - 「システム既定」選択中は OS の既定出力の **変化** を定期的に確認して追従する。

use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use crate::audio::output::{self, DeviceKey, OpenedSink, OutputDeviceInfo};
use crate::audio::AudioPlayer;
use crate::commands::library::open_db;

/// `app_state` のキー (デバイス名)。
const STATE_KEY: &str = "output_device";
/// `app_state` のキー (cpal の `DeviceId` の文字列、#203)。
const STATE_ID_KEY: &str = "output_device_id";
/// フロントへ「通知が積まれた」ことを知らせるイベント名。
const NOTICE_EVENT: &str = "output-device-notice";
/// 抜去監視の間隔。
const WATCH_TICK: Duration = Duration::from_millis(500);
/// 「システム既定」追従のために OS 既定デバイスを確認する間隔。
const DEFAULT_POLL: Duration = Duration::from_secs(3);
/// 出力が無い (喪失後に開けなかった / 起動時から無い) ときに開き直しを試す間隔。
const RETRY_INTERVAL: Duration = Duration::from_secs(2);

/// フロントへ出す非ブロッキング通知。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OutputDeviceNotice {
    /// `missing`: 起動時に保存済みデバイスが無かった / `lost`: 再生中に抜かれた。
    pub kind: &'static str,
    /// 希望していたデバイス名 (システム既定なら None)。
    pub device: Option<String>,
    /// 代わりに開いたデバイス名 (分からなければ None、開けなければ None)。
    pub active: Option<String>,
}

/// 未読の通知 (Tauri managed state)。起動直後はフロントがまだ listen していないので
/// イベントだけでなくここにも積み、フロントはマウント時とイベント受信時に取り出す。
#[derive(Default)]
pub struct OutputDeviceNotices(Mutex<Vec<OutputDeviceNotice>>);

fn push_notice(app: &AppHandle, notice: OutputDeviceNotice) {
    if let Ok(mut v) = app.state::<OutputDeviceNotices>().0.lock() {
        v.push(notice);
    }
    let _ = app.emit(NOTICE_EVENT, ());
}

/// Settings の選択肢用。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OutputDevicesState {
    pub devices: Vec<OutputDeviceInfo>,
    /// ユーザーの選択 (None = システム既定)。
    pub selected: Option<DeviceKey>,
    /// 実際に鳴っているデバイス (分からなければ None)。
    pub active: Option<DeviceKey>,
}

/// 名前が空の選択は「システム既定」扱いにする。
fn normalize(device: Option<DeviceKey>) -> Option<DeviceKey> {
    device
        .map(|d| DeviceKey::new(d.id, d.name.trim()))
        .filter(|d| !d.name.is_empty() || d.id.is_some())
}

/// 保存値 (名前 / ID) から選択を組み立てる。ID キーが無い旧い保存値は名前だけで探す。
fn saved_selection(name: Option<String>, id: Option<String>) -> Option<DeviceKey> {
    let name = name.map(|n| n.trim().to_string()).unwrap_or_default();
    if name.is_empty() {
        // 名前が無ければシステム既定 (ID だけ残っていても使わない)。
        return None;
    }
    Some(DeviceKey::new(id, name))
}

fn persist(app: &AppHandle, device: Option<&DeviceKey>) {
    let result = open_db(app).and_then(|db| {
        db.set_state(STATE_KEY, device.map(|d| d.name.as_str()).unwrap_or(""))
            .and_then(|_| {
                db.set_state(
                    STATE_ID_KEY,
                    device.and_then(|d| d.id.as_deref()).unwrap_or(""),
                )
            })
            .map_err(|e| e.to_string())
    });
    if let Err(e) = result {
        crate::logging::write_line("warn", &format!("output device persist: {}", e));
    }
}

/// 出力デバイス一覧と現在の選択を返す。デバイスが 1 つも無くても空一覧で成功する。
/// 列挙は遅いバックエンドがあるので、blocking プールで実行して UI を止めない。
#[tauri::command]
pub async fn list_output_devices(app: AppHandle) -> Result<OutputDevicesState, String> {
    tauri::async_runtime::spawn_blocking(move || {
        // 列挙はプレイヤーのロックの外で行う。
        let devices = output::list_output_devices();
        let player = app.state::<Mutex<AudioPlayer>>();
        let p = player.lock().map_err(|e| e.to_string())?;
        Ok(OutputDevicesState {
            devices,
            selected: p.output_device().cloned(),
            active: p.active_device().cloned(),
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// 出力デバイスを切り替える (`device` = None / 名前が空 でシステム既定)。
/// 再生中の曲・位置・一時停止状態・キュー・音量・ReplayGain は保ったまま開き直す。
/// 指定デバイスが開けなければ Err を返し、現在の出力と保存値は変えない。
/// 列挙・オープン・`replace_output` は時間がかかるので blocking プールで実行する (#203)。
/// 戻り値は実際に開いたデバイス名。
///
/// 開いている間に監視ワーカーの開き直しや別の選択が走っても、**最後に始まった選択** が勝つ
/// (選択の世代を最初に進め、反映時に世代が変わっていたら開いた出力を捨てる)。
#[tauri::command]
pub async fn set_output_device(
    app: AppHandle,
    device: Option<DeviceKey>,
) -> Result<Option<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let requested = normalize(device);
        let player = app.state::<Mutex<AudioPlayer>>();
        // 監視ワーカーが途中まで進めている開き直しより、この選択を優先させる。
        let seq = player
            .lock()
            .map_err(|e| e.to_string())?
            .begin_output_request();
        let opened = match requested.as_ref() {
            Some(d) => output::open_selected(d)?,
            None => output::open_default()?,
        };
        // 実際に開いたデバイスの ID と正式名で保存する (旧い名前だけの選択や
        // 大文字小文字の揺れで一致した場合も、以後は ID で探せるように)。
        let requested = requested.map(|r| opened.key.clone().unwrap_or(r));
        let (applied, active) = {
            let mut p = player.lock().map_err(|e| e.to_string())?;
            let applied = p.replace_output_if_current(opened, requested.clone(), seq);
            (applied, p.active_device().map(|d| d.name.clone()))
        };
        // 後から別の選択が始まっていたら、そちらが反映・保存する。
        if applied {
            persist(&app, requested.as_ref());
        }
        Ok(active)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// 未読の通知を取り出す (取り出した分は消える)。
#[tauri::command]
pub fn take_output_device_notices(
    notices: tauri::State<'_, OutputDeviceNotices>,
) -> Vec<OutputDeviceNotice> {
    notices
        .0
        .lock()
        .map(|mut v| std::mem::take(&mut *v))
        .unwrap_or_default()
}

/// 起動時: 保存済みの出力デバイスを開く。`playback_persist::restore` より前に呼ぶ。
pub fn apply_saved(app: &AppHandle) {
    let (name, id) = match open_db(app) {
        Ok(db) => (
            db.get_state(STATE_KEY).ok().flatten(),
            db.get_state(STATE_ID_KEY).ok().flatten(),
        ),
        Err(_) => (None, None),
    };
    let Some(saved) = saved_selection(name, id) else {
        return; // システム既定 (AudioPlayer::new で開き済み)。
    };
    let player = app.state::<Mutex<AudioPlayer>>();
    match output::open_selected(&saved) {
        Ok(opened) => {
            let canonical = opened.key.clone().unwrap_or_else(|| saved.clone());
            if let Ok(mut p) = player.lock() {
                p.replace_output(opened, Some(canonical.clone()));
            }
            // 旧い保存値 (名前だけ) を ID 付きに更新する。
            if canonical != saved {
                persist(app, Some(&canonical));
            }
        }
        Err(e) => {
            crate::logging::write_line(
                "warn",
                &format!("output device not found, using system default: {}", e),
            );
            let active = player.lock().ok().and_then(|mut p| {
                p.set_output_preference(Some(saved.clone()));
                p.active_device().map(|d| d.name.clone())
            });
            push_notice(
                app,
                OutputDeviceNotice {
                    kind: "missing",
                    device: Some(saved.name),
                    active,
                },
            );
        }
    }
}

/// 希望のデバイス (見えていれば) → システム既定 の順に開く。
/// 2 つ目の値は希望のデバイスを開けたか。
fn reopen(requested: Option<&DeviceKey>) -> Result<(OpenedSink, bool), String> {
    if let Some(d) = requested {
        if let Ok(o) = output::open_selected(d) {
            return Ok((o, true));
        }
    }
    output::open_default().map(|o| (o, false))
}

/// 出力を開き直す理由。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReopenReason {
    /// 再生中のデバイスが失われた (抜去など)。開けるまで再試行する。
    Lost,
    /// 出力ストリームが無い (起動時にデバイスが 1 台も無かった)。開けるまで再試行する。
    NoOutput,
    /// 「システム既定」選択中に OS の既定出力が変わった。
    DefaultChanged,
}

/// 監視ワーカーが 1 tick ごとに観測する値。
#[derive(Debug, Clone, Copy)]
pub struct Observation {
    /// 現在のストリームでデバイス喪失が起きた (読むとクリアされるフラグ)。
    pub lost: bool,
    /// プレイヤーが出力ストリームを持っているか。
    pub has_output: bool,
    /// 「システム既定」を選んでいるか。
    pub following_default: bool,
    /// 前回の再試行から `RETRY_INTERVAL` 経ったか。
    pub retry_due: bool,
    /// 前回の既定確認から `DEFAULT_POLL` 経ったか。
    pub poll_due: bool,
}

/// 監視の判断 (純粋な状態機械)。デバイス操作は呼び出し側 (`watch_worker`) が行う。
///
/// 既定出力への追従は「いま開いているデバイス」との比較ではなく、**OS が報告する既定の
/// 前回値との比較** で判断する。開いたデバイスの名前 / ID が既定の報告と食い違う環境でも、
/// 既定が変わらない限り開き直さないので、数秒ごとに開き直すループにならない (#292)。
#[derive(Debug, Default)]
pub struct Monitor {
    /// 出力を開けるまで再試行中 (その理由)。
    waiting: Option<ReopenReason>,
    /// 前回確認した OS の既定出力 ([`DeviceKey::identity`])。None = 未確認。
    last_default: Option<String>,
    /// 前回の tick で「システム既定」を選んでいたか。
    was_following: bool,
}

impl Monitor {
    /// 1 tick 分の判断。`default_now` は OS の既定出力を問い合わせる (必要なときだけ呼ぶ)。
    /// 開き直すべきならその理由を返す。結果は [`Monitor::reopened`] で知らせる。
    pub fn step(
        &mut self,
        obs: Observation,
        default_now: impl FnOnce() -> Option<String>,
    ) -> Option<ReopenReason> {
        if obs.following_default != self.was_following {
            // 選択が変わった (Settings で切り替えた等)。既定の基準を取り直す。
            self.was_following = obs.following_default;
            self.last_default = None;
        }
        if obs.lost {
            // 喪失はすぐ開き直す (失敗したら waiting に残って再試行)。
            self.waiting = Some(ReopenReason::Lost);
            return Some(ReopenReason::Lost);
        }
        if !obs.has_output && self.waiting.is_none() {
            self.waiting = Some(ReopenReason::NoOutput);
        }
        if let Some(reason) = self.waiting {
            return obs.retry_due.then_some(reason);
        }
        if obs.following_default && obs.poll_due {
            if let Some(now) = default_now() {
                let changed = self.last_default.as_ref().is_some_and(|prev| *prev != now);
                self.last_default = Some(now);
                if changed {
                    return Some(ReopenReason::DefaultChanged);
                }
            }
        }
        None
    }

    /// 開き直しの結果を記録する。`default_after` は成功時に OS が報告する既定出力
    /// (「システム既定」選択中のみ。次回からこれと比べる)。
    pub fn reopened(&mut self, ok: bool, default_after: Option<String>) {
        if ok {
            self.waiting = None;
            if self.was_following {
                self.last_default = default_after;
            }
        }
        // 失敗: Lost / NoOutput は waiting のまま再試行する。DefaultChanged の失敗は
        // いまの出力のまま (last_default は更新済みなので同じ変化では再試行しない)。
    }

    /// 開ける出力を待っているか。
    pub fn is_waiting(&self) -> bool {
        self.waiting.is_some()
    }
}

/// 抜去監視ワーカー。cpal のエラーコールバックが立てたフラグを見て出力を開き直す。
/// 起動時にデバイスが無かった場合は、つながったら開く。
/// また「システム既定」選択中は OS 既定デバイスの変更に追従する。
pub fn watch_worker(app: AppHandle) {
    let mut monitor = Monitor::default();
    let mut logged_failure = false;
    let mut last_retry = Instant::now();
    let mut last_default_poll = Instant::now();
    let default_identity = || output::default_device_key().map(|k| k.identity());
    loop {
        std::thread::sleep(WATCH_TICK);
        let player = app.state::<Mutex<AudioPlayer>>();
        let (lost, has_output, requested, seq) = match player.lock() {
            Ok(mut p) => {
                let lost = p.take_device_lost();
                if lost {
                    // 開き直すまで位置クロックを止め、rodio のシークも止める (#203)。
                    p.hold_clock();
                }
                (
                    lost,
                    p.has_output(),
                    p.output_device().cloned(),
                    p.output_seq(),
                )
            }
            Err(_) => continue,
        };
        let obs = Observation {
            lost,
            has_output,
            following_default: requested.is_none(),
            retry_due: last_retry.elapsed() >= RETRY_INTERVAL,
            poll_due: last_default_poll.elapsed() >= DEFAULT_POLL,
        };
        let mut polled = false;
        let reason = monitor.step(obs, || {
            polled = true;
            default_identity()
        });
        if polled {
            last_default_poll = Instant::now();
        }
        let Some(reason) = reason else { continue };
        if reason != ReopenReason::DefaultChanged {
            last_retry = Instant::now();
        }

        match reopen(requested.as_ref()) {
            Ok((opened, got_requested)) => {
                logged_failure = false;
                let new_active = opened.key.as_ref().map(|k| k.name.clone());
                // 開いている間に Settings で選び直されたら (世代が進んでいたら)、古い選択で
                // 開いた出力は捨てる。新しい選択はその切り替えが反映する (#203)。
                let (applied, settled) = match player.lock() {
                    Ok(mut p) => {
                        let applied = p.replace_output_if_current(opened, requested.clone(), seq);
                        (applied, p.has_output() && !p.is_output_held())
                    }
                    Err(_) => (false, false),
                };
                if !applied {
                    crate::logging::write_line(
                        "info",
                        "audio output reopen superseded by a newer selection",
                    );
                    // 新しい選択で出力が開き直されていれば待ちを解く。その切り替えが失敗して
                    // まだ鳴らせなければ、次の再試行で最新の選択から開き直す。
                    monitor.reopened(settled, None);
                    continue;
                }
                monitor.reopened(true, requested.is_none().then(default_identity).flatten());
                crate::logging::write_line(
                    "info",
                    &format!("audio output reopened ({:?}): {:?}", reason, new_active),
                );
                // 再生中に失った希望のデバイスの代わりに既定を開いたときだけ知らせる。
                if reason == ReopenReason::Lost && !got_requested {
                    if let Some(req) = requested {
                        push_notice(
                            &app,
                            OutputDeviceNotice {
                                kind: "lost",
                                device: Some(req.name),
                                active: new_active,
                            },
                        );
                    }
                }
            }
            Err(e) => {
                monitor.reopened(false, None);
                // 開けるデバイスが無い。少し待って再試行する (ログは 1 回だけ)。
                if !logged_failure && monitor.is_waiting() {
                    logged_failure = true;
                    crate::logging::write_line(
                        "warn",
                        &format!("audio output reopen failed: {}", e),
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obs() -> Observation {
        Observation {
            lost: false,
            has_output: true,
            following_default: true,
            retry_due: true,
            poll_due: true,
        }
    }

    #[test]
    fn default_change_is_followed_once() {
        let mut m = Monitor::default();
        // 1 回目は基準を取るだけ。
        assert_eq!(m.step(obs(), || Some("id:A".into())), None);
        assert_eq!(m.step(obs(), || Some("id:A".into())), None);
        assert_eq!(
            m.step(obs(), || Some("id:B".into())),
            Some(ReopenReason::DefaultChanged)
        );
        m.reopened(true, Some("id:B".into()));
        assert_eq!(m.step(obs(), || Some("id:B".into())), None);
    }

    /// #292: 開いたデバイスと既定の報告が食い違っても (比較対象が「開いたもの」ではないので)
    /// 既定が変わらない限り開き直さない。
    #[test]
    fn no_reopen_loop_when_reported_default_is_stable() {
        let mut m = Monitor::default();
        assert_eq!(m.step(obs(), || Some("name:default".into())), None);
        for _ in 0..10 {
            assert_eq!(m.step(obs(), || Some("name:default".into())), None);
        }
        // 開き直し後に報告が揺れても、次の比較は開き直し後の報告が基準。
        assert_eq!(
            m.step(obs(), || Some("name:other".into())),
            Some(ReopenReason::DefaultChanged)
        );
        m.reopened(true, Some("name:other".into()));
        for _ in 0..10 {
            assert_eq!(m.step(obs(), || Some("name:other".into())), None);
        }
    }

    #[test]
    fn failed_default_follow_is_not_retried_for_same_change() {
        let mut m = Monitor::default();
        m.step(obs(), || Some("id:A".into()));
        assert_eq!(
            m.step(obs(), || Some("id:B".into())),
            Some(ReopenReason::DefaultChanged)
        );
        m.reopened(false, None);
        assert!(!m.is_waiting());
        assert_eq!(m.step(obs(), || Some("id:B".into())), None);
    }

    #[test]
    fn default_is_not_queried_when_not_due_or_not_following() {
        let mut m = Monitor::default();
        let not_due = Observation {
            poll_due: false,
            ..obs()
        };
        assert_eq!(m.step(not_due, || panic!("queried")), None);
        let selected = Observation {
            following_default: false,
            ..obs()
        };
        assert_eq!(m.step(selected, || panic!("queried")), None);
    }

    #[test]
    fn switching_to_system_default_resets_baseline() {
        let mut m = Monitor::default();
        m.step(obs(), || Some("id:A".into()));
        // 名前付きのデバイスを選んでいる間に既定が変わり、
        let selected = Observation {
            following_default: false,
            ..obs()
        };
        m.step(selected, || panic!("queried"));
        // システム既定へ戻した直後 (いま開いたのは新しい既定) は開き直さない。
        assert_eq!(m.step(obs(), || Some("id:B".into())), None);
        assert_eq!(m.step(obs(), || Some("id:B".into())), None);
    }

    #[test]
    fn unknown_default_does_not_trigger() {
        let mut m = Monitor::default();
        m.step(obs(), || Some("id:A".into()));
        assert_eq!(m.step(obs(), || None), None);
        // 既定が一時的に取れなくても基準は残る。
        assert_eq!(m.step(obs(), || Some("id:A".into())), None);
    }

    #[test]
    fn lost_reopens_immediately_and_retries_until_ok() {
        let mut m = Monitor::default();
        let lost = Observation {
            lost: true,
            retry_due: false,
            ..obs()
        };
        assert_eq!(m.step(lost, || panic!("queried")), Some(ReopenReason::Lost));
        m.reopened(false, None);
        assert!(m.is_waiting());
        // 再試行の間隔が来るまで待つ (既定の確認もしない)。
        let wait = Observation {
            retry_due: false,
            ..obs()
        };
        assert_eq!(m.step(wait, || panic!("queried")), None);
        assert_eq!(
            m.step(obs(), || panic!("queried")),
            Some(ReopenReason::Lost)
        );
        m.reopened(true, Some("id:C".into()));
        assert!(!m.is_waiting());
        assert_eq!(m.step(obs(), || Some("id:C".into())), None);
    }

    /// #203: 起動時にデバイスが無かったら、つながるまで再試行して開く。
    #[test]
    fn no_output_at_startup_opens_when_available() {
        for following in [true, false] {
            let mut m = Monitor::default();
            let none = Observation {
                has_output: false,
                following_default: following,
                ..obs()
            };
            assert_eq!(
                m.step(none, || panic!("queried")),
                Some(ReopenReason::NoOutput)
            );
            m.reopened(false, None);
            let wait = Observation {
                retry_due: false,
                ..none
            };
            assert_eq!(m.step(wait, || panic!("queried")), None);
            assert_eq!(
                m.step(none, || panic!("queried")),
                Some(ReopenReason::NoOutput)
            );
            m.reopened(true, following.then(|| "id:USB".to_string()));
            assert!(!m.is_waiting());
            // 開けたら通常の監視に戻る。
            let ok = Observation {
                following_default: following,
                ..obs()
            };
            assert_eq!(m.step(ok, || Some("id:USB".into())), None);
        }
    }

    #[test]
    fn saved_selection_handles_old_and_new_formats() {
        assert_eq!(saved_selection(None, None), None);
        assert_eq!(saved_selection(Some("  ".into()), Some("w:A".into())), None);
        // #170 の旧い保存値 (名前だけ)。
        assert_eq!(
            saved_selection(Some("Booth".into()), None),
            Some(DeviceKey::new(None, "Booth"))
        );
        // ID キーが空文字 (システム既定から切り替えた等) でも名前だけで探す。
        assert_eq!(
            saved_selection(Some("Booth".into()), Some("".into())),
            Some(DeviceKey::new(None, "Booth"))
        );
        assert_eq!(
            saved_selection(Some(" Booth ".into()), Some("w:A".into())),
            Some(DeviceKey::new(Some("w:A".into()), "Booth"))
        );
    }

    #[test]
    fn blank_request_is_system_default() {
        assert_eq!(normalize(None), None);
        assert_eq!(normalize(Some(DeviceKey::new(None, "  "))), None);
        assert_eq!(
            normalize(Some(DeviceKey::new(None, " Booth "))),
            Some(DeviceKey::new(None, "Booth"))
        );
    }
}

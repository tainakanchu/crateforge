//! ローカル再生エンジン (rodio) と再生キュー。
//!
//! 再生エンジン ([`AudioPlayer`] など) はデスクトップ (`desktop` feature) のときだけ入れる。
//! [`RepeatMode`] とキューの純粋な処理 ([`is_permutation`] / [`prune_queue`]) は DB (再生状態の
//! 永続化) でも使うので、サーバー専用ビルド (#88) にも残す。

use std::collections::HashSet;
use std::fs::File;
use std::io::BufReader;
use std::path::Path;
use std::time::{Duration, Instant};

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

#[cfg(feature = "desktop")]
use rodio::stream::MixerDeviceSink;
#[cfg(feature = "desktop")]
use rodio::{Decoder, Player, Source};
use serde::{Deserialize, Serialize};

use crate::models::PlaybackState;

#[cfg(feature = "desktop")]
pub mod output;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum RepeatMode {
    Off,
    All,
    One,
}

/// 「いま終わった (停止/差し替えられた) 曲」の再生実績の要約。
/// コマンド層がこれを見て play_count / skip_count を更新する。
#[cfg(feature = "desktop")]
#[derive(Debug, Clone, Copy)]
pub struct PlayReport {
    pub track_id: i64,
    /// 実際に聴いていた長さ (ms、durationを超えない)。
    pub played_ms: u64,
    /// その曲の長さ (ms、不明なら 0)。
    pub duration_ms: u64,
    /// この曲が再生開始された時点で preview だったか。
    /// フロントの現在フラグではなく、停止時はこの値で統計更新を判断する。
    pub preview: bool,
}

#[cfg(feature = "desktop")]
pub struct AudioPlayer {
    /// 既定の出力デバイス (cpal Stream を内包)。drop すると再生が止まるので保持する。
    /// rodio 0.22 では `OutputStream` + `OutputStreamHandle` の 2 つではなく、
    /// `MixerDeviceSink` 1 つから `mixer()` を取り出して `Player` を都度生成する。
    _device: Option<MixerDeviceSink>,
    /// ユーザーが選んだ出力デバイス (#170、#203 で ID も持つ)。None = システム既定。
    /// 抜去で既定へフォールバックしてもこの値は保持する (戻ってきたら再選択できるよう)。
    output_device: Option<output::DeviceKey>,
    /// いま実際に開いている出力デバイス (分からなければ None)。
    active_device: Option<output::DeviceKey>,
    /// 現在のストリームの「デバイス喪失」フラグ (cpal エラーコールバックが立てる)。
    device_lost: Arc<AtomicBool>,
    /// 出力が失われていて、開き直す (`replace_output`) まで鳴らせない状態か (#203)。
    /// この間は rodio の `Player::try_seek` を呼ばない (オーディオスレッドが止まっていて
    /// 応答を待ち続けるため)。シークは [`Self::pending_seek_ms`] に記録だけする。
    output_held: bool,
    /// 出力選択の世代 (#203)。Settings での選択開始 ([`Self::begin_output_request`]) で進み、
    /// 開き直しは開始時と同じ世代のときだけ反映する (最新の選択が勝つ)。
    output_seq: u64,
    /// `Player` はシークをロックの外で行うために `Arc` で持つ ([`SeekTicket`])。
    sink: Option<Arc<Player>>,
    /// rodio の `get_pos` に足す位置 (ms)。曲を途中から開いたとき (デコーダを先にシークして
    /// から `append` したとき) は rodio の位置が 0 から数えられるのでその分を足す。
    /// `try_seek` が成功すると rodio が絶対位置を持つので 0 に戻す。
    sink_base_ms: u64,
    /// 要求されたが、まだ実音に反映されていないシーク位置 (#203)。
    /// 出力喪失中のシーク・応答待ちのシークがここに残り、`replace_output` はこの位置から再開する。
    pending_seek_ms: Option<u64>,
    /// シーク要求の世代。シーク開始・曲 / 出力の差し替えで進み、古いシークの結果を捨てるのに使う。
    seek_gen: u64,
    current_track_id: Option<i64>,
    /// 読み込み中の曲のファイルパス。出力デバイス切替時に同じ曲を開き直すのに使う。
    current_path: Option<String>,
    duration_ms: u64,
    play_started_at: Option<Instant>,
    accumulated_position_ms: u64,
    volume: f32,
    /// ReplayGain (音量正規化) を適用するか。
    replaygain_enabled: bool,
    /// いま再生中の曲の ReplayGain ゲイン (dB)。None なら未知。
    current_gain_db: Option<f64>,
    /// いま再生中の曲が再生開始時に preview だったか。
    /// 停止/差し替え時の `PlayReport.preview` に載せ、フロントのフラグ操作順に依存しない。
    current_preview: bool,

    // ===== キューの不変条件 (queue / order / order_pos は常にこれを満たす) =====
    // - `order` は `0..queue.len()` の順列 (各 queue インデックスがちょうど 1 回ずつ現れる)。
    // - `order_pos` は `order` へのインデックス (`Some(i)` なら `i < order.len()`)。
    //   queue が空のときのみ `None`。
    // これらを壊すと ordered_track_ids / advance_* が破綻するため、
    // キューを変更する全メソッドはこの不変条件を維持しなければならない。
    queue: Vec<i64>,
    /// 再生順 = `queue` のインデックスの並べ替え (shuffle 時はシャッフルされた並び)。
    /// 常に `0..queue.len()` の順列。
    order: Vec<usize>,
    /// `order` 上の現在位置 (Up Next はここ以降を表示する)。`order` へのインデックス。
    order_pos: Option<usize>,
    shuffle: bool,
    repeat: RepeatMode,
    /// `set_track_played` でフロントから「曲が終わった」と通知された後、
    /// `is_finished()` で次曲に進めるべきか判定するための sentinel。
    finished_for_advance: bool,
    /// 停止時に `PlayReport` を返さない (Cast 側で既に実績を計上済みの曲をローカルへ
    /// 引き継いだとき、同じ曲を二重に数えないため)。曲が替わると false に戻る。
    suppress_report: bool,
    /// 外部出力 (Google Cast) モード。ON の間はローカルで鳴らさない (`play` を断る)。
    /// `set_external_current` で ON、`leave_external` でだけ OFF になる (停止では外れない)。
    external: bool,
}

/// 出力デバイスが無いときの再生エラー。リモート API (`/api/remote/*`) の本文にもそのまま
/// 載ってモバイルに表示されうるので日本語にする (E9)。
#[cfg(feature = "desktop")]
pub const NO_AUDIO_OUTPUT: &str = "音声出力が見つかりません（出力デバイスを確認してください）";
/// 外部出力モード中に `play` / `load_paused` を呼んだときのエラー。
/// Playback Coordinator はこの状態をロック下で判定して Cast へ振り替える。
#[cfg(feature = "desktop")]
pub const EXTERNAL_OUTPUT_ACTIVE: &str = "EXTERNAL_OUTPUT_ACTIVE: 外部出力 (Cast) で再生中です";

/// シークでオーディオスレッドの応答を待つ上限 (#203)。
/// rodio は 5ms ごとにシーク要求を拾うので、鳴っている出力ならこれよりずっと早く返る。
/// これを超えたら出力が死んでいる (喪失が未検知) とみなす。
#[cfg(feature = "desktop")]
pub const SEEK_TIMEOUT: Duration = Duration::from_secs(2);

/// 曲をどこから鳴らし始めるか (`play_inner`)。
#[cfg(feature = "desktop")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StartAt {
    /// 頭から。
    Beginning,
    /// 起動時の復元 (#159)。終端付近 (または超過) なら頭出しに倒す。
    Restore(u64),
    /// 出力の開き直しでの再開。指定位置から。
    Position(u64),
}

#[cfg(feature = "desktop")]
impl StartAt {
    /// 実際に開始する位置 (ms)。`duration_ms` はデコーダが報告した (無ければ DB の) 長さ。
    fn resolve(self, duration_ms: u64) -> u64 {
        match self {
            StartAt::Beginning => 0,
            StartAt::Position(ms) => ms,
            // 復元直後に「即終了 → 次曲へ自動送り」にならないようにする。
            StartAt::Restore(ms) => {
                let near_end = duration_ms > 0 && ms + 1_000 >= duration_ms;
                if near_end {
                    0
                } else {
                    ms
                }
            }
        }
    }
}

/// シーク要求をどう扱うか ([`AudioPlayer::begin_seek`] の判断)。
#[cfg(feature = "desktop")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SeekRoute {
    /// 曲を読み込んでいない。何もしない。
    Ignore,
    /// 出力が失われている。位置だけ記録し、開き直したときに反映する。
    Defer,
    /// 鳴っている出力へ rodio でシークする (ロックの外で上限付きで待つ)。
    Live,
}

/// シーク要求の振り分け (純粋関数)。出力が失われている間はオーディオスレッドが動いて
/// いないので、応答を待つ `Player::try_seek` を呼ばずに記録だけにする (#203)。
#[cfg(feature = "desktop")]
pub(crate) fn seek_route(has_sink: bool, output_lost: bool) -> SeekRoute {
    match (has_sink, output_lost) {
        (false, _) => SeekRoute::Ignore,
        (true, true) => SeekRoute::Defer,
        (true, false) => SeekRoute::Live,
    }
}

/// 出力の開き直しを反映してよいか (純粋関数)。開始時の世代が最新のときだけ。
/// 監視ワーカーの開き直しの途中で Settings から選び直されたら、古い開き直しは捨てる (#203)。
#[cfg(feature = "desktop")]
pub(crate) fn output_request_is_current(expected: u64, current: u64) -> bool {
    expected == current
}

/// `f` を別スレッドで実行し、`timeout` まで結果を待つ。間に合わなければ None
/// (スレッドは `f` が返るまで残る)。スレッドを作れなければ `Err`。
#[cfg(feature = "desktop")]
pub(crate) fn run_bounded<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
    timeout: Duration,
) -> Result<Option<T>, String> {
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("audio-seek".into())
        .spawn(move || {
            let _ = tx.send(f());
        })
        .map_err(|e| e.to_string())?;
    Ok(rx.recv_timeout(timeout).ok())
}

/// ロックの外で行うシーク 1 回分 ([`AudioPlayer::begin_seek`] が返す)。
#[cfg(feature = "desktop")]
pub struct SeekTicket {
    player: Arc<Player>,
    position_ms: u64,
    gen: u64,
}

/// シークの結果。
#[cfg(feature = "desktop")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeekResult {
    /// 反映された。
    Done,
    /// 非対応 / 失敗 (実音はそのまま)。
    Failed,
    /// オーディオスレッドが上限内に応答しなかった (出力が死んでいる)。
    TimedOut,
}

/// [`SeekTicket::run`] の結果。[`AudioPlayer::finish_seek`] に渡す。
#[cfg(feature = "desktop")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeekOutcome {
    gen: u64,
    position_ms: u64,
    pub result: SeekResult,
}

#[cfg(feature = "desktop")]
impl SeekTicket {
    /// rodio の `try_seek` を上限付きで待つ。**プレイヤーのロックを持たずに** 呼ぶこと。
    ///
    /// `try_seek` はオーディオスレッドが要求を拾うまで戻らずタイムアウトも無いので、
    /// 別スレッドで呼んで `timeout` だけ待つ。間に合わなかったスレッドは、同じ `Player` への
    /// 次のシーク要求で古い要求が破棄されるまで待ち続ける (喪失扱いになった後は
    /// `begin_seek` が rodio を呼ばないので、死んだ出力 1 つにつき高々 1 本)。
    pub fn run(self, timeout: Duration) -> SeekOutcome {
        let player = self.player;
        let pos = Duration::from_millis(self.position_ms);
        let result = match run_bounded(move || player.try_seek(pos).is_ok(), timeout) {
            Ok(Some(true)) => SeekResult::Done,
            Ok(Some(false)) => SeekResult::Failed,
            Ok(None) => SeekResult::TimedOut,
            Err(e) => {
                crate::logging::write_line("warn", &format!("seek thread: {}", e));
                SeekResult::Failed
            }
        };
        SeekOutcome {
            gen: self.gen,
            position_ms: self.position_ms,
            result,
        }
    }
}

// MixerDeviceSink internally holds a cpal Stream which is !Send on some platforms
// but we guarantee single-threaded access via Mutex
#[cfg(feature = "desktop")]
unsafe impl Send for AudioPlayer {}
#[cfg(feature = "desktop")]
unsafe impl Sync for AudioPlayer {}

#[cfg(feature = "desktop")]
impl AudioPlayer {
    pub fn new() -> Self {
        // デバイスが無ければ None で継続 (再生不可だがアプリは動く)。
        let (device, active_device, device_lost) = match output::open_default() {
            Ok(o) => (Some(o.sink), o.key, o.lost),
            Err(_) => (None, None, Arc::new(AtomicBool::new(false))),
        };
        AudioPlayer {
            _device: device,
            output_device: None,
            active_device,
            device_lost,
            output_held: false,
            output_seq: 0,
            sink: None,
            sink_base_ms: 0,
            pending_seek_ms: None,
            seek_gen: 0,
            current_track_id: None,
            current_path: None,
            duration_ms: 0,
            play_started_at: None,
            accumulated_position_ms: 0,
            volume: 1.0,
            replaygain_enabled: false,
            current_gain_db: None,
            current_preview: false,

            queue: Vec::new(),
            order: Vec::new(),
            order_pos: None,
            shuffle: false,
            repeat: RepeatMode::Off,
            finished_for_advance: false,
            suppress_report: false,
            external: false,
        }
    }

    /// 新しい曲を再生する。差し替え前に再生していた曲があれば、その実績を
    /// `PlayReport` として返す (コマンド層が play/skip カウントに反映する)。
    ///
    /// `preview` はこの曲の再生開始時の preview 状態。停止時に `PlayReport.preview`
    /// として返すので、フロントがフラグをいつ切り替えても正しい曲に紐づく。
    pub fn play(
        &mut self,
        file_path: &str,
        track_id: i64,
        duration_ms: u64,
        gain_db: Option<f64>,
        preview: bool,
    ) -> Result<Option<PlayReport>, String> {
        self.play_inner(
            file_path,
            track_id,
            duration_ms,
            gain_db,
            preview,
            false,
            StartAt::Beginning,
        )
    }

    /// 起動時の復元用 (#159): 曲を **一時停止状態で** 読み込み、`position_ms` へシークする。
    /// 自動再生はしない (ユーザーが再生ボタンを押すと `resume` でその位置から鳴る)。
    /// 直前の曲があれば止めるが、復元はアプリ起動直後に 1 回だけ呼ぶ想定なので
    /// 再生実績 (PlayReport) は返さない。
    pub fn load_paused(
        &mut self,
        file_path: &str,
        track_id: i64,
        duration_ms: u64,
        gain_db: Option<f64>,
        position_ms: u64,
    ) -> Result<(), String> {
        self.play_inner(
            file_path,
            track_id,
            duration_ms,
            gain_db,
            false,
            true,
            StartAt::Restore(position_ms),
        )?;
        Ok(())
    }

    fn play_inner(
        &mut self,
        file_path: &str,
        track_id: i64,
        duration_ms: u64,
        gain_db: Option<f64>,
        preview: bool,
        start_paused: bool,
        start_at: StartAt,
    ) -> Result<Option<PlayReport>, String> {
        if self.external {
            return Err(EXTERNAL_OUTPUT_ACTIVE.to_string());
        }
        let report = self.stop_internal();

        let device = self._device.as_ref().ok_or(NO_AUDIO_OUTPUT)?;

        let path = Path::new(file_path);
        if !path.exists() {
            // どの曲が何で再生失敗したかを crateforge.log に残す (#67)。
            crate::logging::write_line(
                "error",
                &format!("playback failed: file not found ({})", file_path),
            );
            return Err(format!("ファイルが見つかりません: {}", file_path));
        }

        self.current_gain_db = gain_db;
        let volume = self.effective_volume();

        // デコード (rodio → symphonia) は壊れた / エッジケースなファイルで内部 panic する
        // ことがある。これは Result::Err ではなく panic なので map_err では捕まらない。
        // catch_unwind で囲い、アプリごと abort させず「その曲だけ再生失敗」に留める。
        // (panic フック=logging は unwind 中に走るので crateforge.log には残り原因追跡できる。)
        let built = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let file =
                File::open(path).map_err(|e| format!("ファイルを開けませんでした: {}", e))?;
            // byte_len は seek / duration 算出に必要なので metadata から取得する
            // (取れなくてもデコード自体は可能。その場合は seek/duration の精度が落ちるだけ)。
            let byte_len = file.metadata().ok().map(|m| m.len());
            let reader = BufReader::new(file);
            // rodio 0.22 の Decoder ビルダ。`with_gapless(false)` が肝:
            // gapless 初期化中の seek が一部 MP4 で Error::SeekError を返すと、
            // rodio の SymphoniaDecoder::new が `unreachable!("Seek errors should not
            // occur during initialization")` で panic する (rodio 0.20→0.22 で
            // この unreachable! 自体は残っているが、0.22 では gapless が設定可能になった)。
            // gapless を切ればその初期化 seek を踏まないので当該 panic を回避できる。
            // トレードオフ: gapless off では AAC/MP3 のエンコーダ遅延/パディングの
            // トリミングが効かず、曲頭にごく短い無音(~数十ms)が入りうる。曲またぎの
            // gapless 再生はこのプレイヤー(曲ごとに source 再生成)では使っていないため
            // 影響は軽微で、クラッシュ回避を優先する。
            let mut builder = Decoder::builder().with_data(reader).with_gapless(false);
            if let Some(len) = byte_len {
                builder = builder.with_byte_len(len);
            }
            let mut source = builder
                .build()
                .map_err(|e| format!("音声をデコードできませんでした: {}", e))?;
            // Prefer the decoded source's reported duration when available.
            let actual_duration = source.total_duration().map(|d| d.as_millis() as u64);
            // 途中から開く (復元 / 出力の開き直し) ときは `append` する前にデコーダ自体を
            // シークする。`Player::try_seek` はオーディオスレッドの応答を待つので、出力が
            // 死んでいると返ってこない (#203)。ここならオーディオスレッドを介さない。
            let start_ms = start_at.resolve(actual_duration.unwrap_or(duration_ms));
            let base_ms = if start_ms > 0 {
                match source.try_seek(Duration::from_millis(start_ms)) {
                    Ok(()) => start_ms,
                    Err(e) => {
                        crate::logging::write_line(
                            "warn",
                            &format!(
                                "playback: seek to {}ms failed: {} ({})",
                                start_ms, e, file_path
                            ),
                        );
                        0
                    }
                }
            } else {
                0
            };
            let sink = Player::connect_new(device.mixer());
            sink.set_volume(volume);
            // 復元時は append 前に止めておき、一瞬でも音が出ないようにする。
            if start_paused {
                sink.pause();
            }
            sink.append(source);
            Ok::<(Player, Option<u64>, u64), String>((sink, actual_duration, base_ms))
        }));
        let (sink, actual_duration, base_ms) = match built {
            Ok(Ok(v)) => v,
            Ok(Err(e)) => {
                // デコード/ファイルオープン失敗。どの曲が何で失敗したかを残す (#67)。
                crate::logging::write_line(
                    "error",
                    &format!("playback failed: {} ({})", e, file_path),
                );
                return Err(e);
            }
            // デコーダ等が panic した場合: その曲だけ失敗扱いにしてアプリは継続。
            // panic 本体は panic フックが既に記録済みなので、ここでは曲のパスを補足する (#67)。
            Err(_) => {
                crate::logging::write_line(
                    "error",
                    &format!("playback failed: decoder crashed ({})", file_path),
                );
                return Err(format!(
                    "再生できませんでした (デコーダーが異常終了しました): {}",
                    file_path
                ));
            }
        };

        self.sink = Some(Arc::new(sink));
        self.sink_base_ms = base_ms;
        self.current_track_id = Some(track_id);
        self.current_path = Some(file_path.to_string());
        self.duration_ms = actual_duration.unwrap_or(duration_ms);
        // 出力が失われている間は鳴らせないので位置クロックを進めない
        // (開き直したら `replace_output` が続きから鳴らす)。
        self.play_started_at = if start_paused || self.output_held {
            None
        } else {
            Some(Instant::now())
        };
        self.accumulated_position_ms = base_ms;
        self.finished_for_advance = false;
        self.current_preview = preview;

        Ok(report)
    }

    pub fn pause(&mut self) {
        if let Some(ref sink) = self.sink {
            sink.pause();
            if let Some(started) = self.play_started_at.take() {
                self.accumulated_position_ms += started.elapsed().as_millis() as u64;
            }
        }
    }

    pub fn resume(&mut self) {
        if let Some(ref sink) = self.sink {
            sink.play();
            // 出力喪失中は位置を止めたまま (再生状態だけ記録し、開き直したら鳴る)。
            if !self.output_held && self.play_started_at.is_none() {
                self.play_started_at = Some(Instant::now());
            }
        }
    }

    /// 明示停止。停止した曲の再生実績を返す。
    pub fn stop(&mut self) -> Option<PlayReport> {
        self.stop_internal()
    }

    /// 現在の sink を止めて状態をクリアし、停止直前まで再生していた曲の
    /// 実績 (`PlayReport`) を返す。再生していなければ None。
    fn stop_internal(&mut self) -> Option<PlayReport> {
        let suppress = self.suppress_report;
        let report = self.current_track_id.filter(|_| !suppress).map(|tid| {
            let played = self.accumulated_position_ms
                + self
                    .play_started_at
                    .map(|t| t.elapsed().as_millis() as u64)
                    .unwrap_or(0);
            let played = if self.duration_ms > 0 {
                played.min(self.duration_ms)
            } else {
                played
            };
            PlayReport {
                track_id: tid,
                played_ms: played,
                duration_ms: self.duration_ms,
                preview: self.current_preview,
            }
        });
        if let Some(sink) = self.sink.take() {
            sink.stop();
        }
        self.sink_base_ms = 0;
        self.pending_seek_ms = None;
        self.seek_gen += 1;
        self.current_track_id = None;
        self.current_path = None;
        self.duration_ms = 0;
        self.play_started_at = None;
        self.accumulated_position_ms = 0;
        self.finished_for_advance = false;
        self.current_preview = false;
        self.suppress_report = false;
        report
    }

    /// 外部出力 (Google Cast) で再生中の曲を記録する。ローカルの sink は止め、
    /// それまでの実績を返す。sink を持たないので `is_finished()` は常に false で、
    /// 曲送りの判断は Playback Coordinator (Cast の MEDIA_STATUS) に任せる。
    /// キュー (queue / order / order_pos) には触れない。
    pub fn set_external_current(&mut self, track_id: i64, duration_ms: u64) -> Option<PlayReport> {
        let report = self.stop_internal();
        self.external = true;
        self.current_track_id = Some(track_id);
        self.duration_ms = duration_ms;
        report
    }

    /// 曲を持たずに外部出力モードへ入る (Cast へ切り替えたとき何も読み込んでいなかった場合)。
    pub fn enter_external(&mut self) -> Option<PlayReport> {
        let report = self.stop_internal();
        self.external = true;
        report
    }

    /// ローカルの sink (rodio) を持っているか。
    pub fn has_local_sink(&self) -> bool {
        self.sink.is_some()
    }

    /// 外部出力モードか (このロックの下で判定すれば Coordinator の切替と競合しない)。
    pub fn is_external(&self) -> bool {
        self.external
    }

    /// 外部出力モードを抜ける (Cast → このコンピューター)。現在曲の記録は残す。
    pub fn leave_external(&mut self) {
        self.external = false;
    }

    /// ローカルの曲が鳴り終わったが、まだ自動送り (`is_finished`) に拾われていないか。
    pub fn finish_pending(&self) -> bool {
        !self.finished_for_advance && self.sink.as_ref().is_some_and(|s| s.empty())
    }

    /// 次の停止時に再生実績を返さない (Cast 側で計上済みの曲を引き継いだ直後に呼ぶ)。
    pub fn suppress_next_report(&mut self) {
        self.suppress_report = true;
    }

    /// テスト用: デコードせずに「曲を読み込んだ (一時停止中)」状態を作る。
    #[cfg(test)]
    pub(crate) fn fake_loaded(
        &mut self,
        track_id: i64,
        path: &str,
        duration_ms: u64,
        position_ms: u64,
    ) {
        self.stop_internal();
        self.current_track_id = Some(track_id);
        self.current_path = Some(path.to_string());
        self.duration_ms = duration_ms;
        self.accumulated_position_ms = position_ms;
    }

    /// テスト用: 出力の代わりに rodio の `Player` を直に差し込む (再生中として)。
    /// `Player::new()` の出力側を読み進めなければ「死んだ出力」、読み進めれば「鳴っている出力」。
    #[cfg(test)]
    pub(crate) fn fake_sink(&mut self, player: Player, track_id: i64, duration_ms: u64) {
        self.stop_internal();
        self.sink = Some(Arc::new(player));
        self.current_track_id = Some(track_id);
        self.current_path = Some("/fake.flac".to_string());
        self.duration_ms = duration_ms;
        self.play_started_at = Some(Instant::now());
    }

    /// テスト用: 現在のストリームの喪失フラグ (読んでもクリアしない)。
    #[cfg(test)]
    pub(crate) fn device_lost_flag(&self) -> bool {
        self.device_lost.load(Ordering::Relaxed)
    }

    /// テスト用: 現在曲が preview で再生開始されたことにする。
    #[cfg(test)]
    pub(crate) fn fake_preview(&mut self) {
        self.current_preview = true;
    }

    /// テスト用: ローカルで読み込んだ曲のパス (外部出力中・停止中は None)。
    #[cfg(test)]
    pub(crate) fn current_path(&self) -> Option<&str> {
        self.current_path.as_deref()
    }

    /// シークを始める (#203)。
    ///
    /// rodio の `Player::try_seek` はオーディオスレッドが応答するまで戻らない (タイムアウト無し)。
    /// そのためこのメソッド自体は rodio を待たない:
    /// - 出力が失われている (開き直し待ち) ときは位置を記録して表示に反映するだけで None を返す。
    ///   開き直したとき `replace_output` がこの位置から鳴らす。
    /// - 鳴っている出力なら [`SeekTicket`] を返す。呼び出し側はプレイヤーのロックを **外してから**
    ///   [`SeekTicket::run`] で上限付きで待ち、結果を [`Self::finish_seek`] に渡す。
    pub fn begin_seek(&mut self, position_ms: u64) -> Option<SeekTicket> {
        let lost_now = self.device_lost.load(Ordering::Relaxed);
        let route = seek_route(self.sink.is_some(), self.output_held || lost_now);
        match route {
            SeekRoute::Ignore => None,
            SeekRoute::Defer => {
                // 喪失が検知済みで監視ワーカーがまだ拾っていない場合もここで時計を止める
                // (フラグは監視ワーカーが読むので消さない)。
                self.hold_clock();
                self.seek_gen += 1;
                self.pending_seek_ms = Some(position_ms);
                self.accumulated_position_ms = position_ms;
                None
            }
            SeekRoute::Live => {
                self.seek_gen += 1;
                self.pending_seek_ms = Some(position_ms);
                self.sink.as_ref().map(|player| SeekTicket {
                    player: player.clone(),
                    position_ms,
                    gen: self.seek_gen,
                })
            }
        }
    }

    /// [`SeekTicket::run`] の結果を反映する。後から別のシーク・曲の差し替え・出力の開き直しが
    /// あった (世代が違う) 結果は捨てる。
    ///
    /// 応答が上限内に返らなかったら出力が死んでいるとみなし、位置を要求どおりに止めて
    /// デバイス喪失のフラグを立てる (監視ワーカーが開き直し、その位置から再開する)。
    pub fn finish_seek(&mut self, outcome: SeekOutcome) {
        if outcome.gen != self.seek_gen {
            return;
        }
        match outcome.result {
            SeekResult::Done => {
                self.pending_seek_ms = None;
                // rodio が絶対位置を持つようになったので補正は要らない。
                self.sink_base_ms = 0;
                self.accumulated_position_ms = outcome.position_ms;
                if self.play_started_at.is_some() {
                    self.play_started_at = Some(Instant::now());
                }
            }
            // 一部フォーマットは seek 非対応。実音はそのままなので表示位置も変えない。
            SeekResult::Failed => {
                self.pending_seek_ms = None;
            }
            SeekResult::TimedOut => {
                crate::logging::write_line(
                    "warn",
                    "audio output did not answer a seek; treating it as lost",
                );
                self.output_held = true;
                self.play_started_at = None;
                self.pending_seek_ms = Some(outcome.position_ms);
                self.accumulated_position_ms = outcome.position_ms;
                self.device_lost.store(true, Ordering::Relaxed);
            }
        }
    }

    /// 旧ストリームで実際に鳴らせた位置 (ms)。sink が無ければ None。
    fn rendered_position_ms(&self) -> Option<u64> {
        self.sink
            .as_ref()
            .map(|s| self.sink_base_ms + s.get_pos().as_millis() as u64)
    }

    pub fn set_volume(&mut self, v: f32) {
        self.volume = v.clamp(0.0, 1.0);
        if let Some(ref sink) = self.sink {
            sink.set_volume(self.effective_volume());
        }
    }

    pub fn volume(&self) -> f32 {
        self.volume
    }

    /// ReplayGain の ON/OFF を切り替え、再生中なら即座に音量へ反映する。
    pub fn set_replaygain(&mut self, enabled: bool) {
        self.replaygain_enabled = enabled;
        if let Some(ref sink) = self.sink {
            sink.set_volume(self.effective_volume());
        }
    }

    /// ユーザー音量 × (ReplayGain 有効時のみ) トラックゲイン。0..1 にクランプ。
    fn effective_volume(&self) -> f32 {
        let gain = if self.replaygain_enabled {
            self.current_gain_db.map(db_to_linear).unwrap_or(1.0)
        } else {
            1.0
        };
        (self.volume * gain).clamp(0.0, 1.0)
    }

    pub fn is_playing(&self) -> bool {
        self.sink
            .as_ref()
            .is_some_and(|s| !s.is_paused() && !s.empty())
    }

    /// 現在の sink が完了しているか (キュー進行判定用)。
    pub fn is_finished(&mut self) -> bool {
        if let Some(ref sink) = self.sink {
            if sink.empty() && !self.finished_for_advance {
                self.finished_for_advance = true;
                return true;
            }
        }
        false
    }

    pub fn get_state(&self) -> PlaybackState {
        let position_ms = self.accumulated_position_ms
            + self
                .play_started_at
                .map(|t| t.elapsed().as_millis() as u64)
                .unwrap_or(0);

        PlaybackState {
            is_playing: self.is_playing(),
            current_track_id: self.current_track_id,
            position_ms: position_ms.min(self.duration_ms.max(1)),
            duration_ms: self.duration_ms,
            shuffle: self.shuffle,
            repeat: self.repeat,
            volume: self.volume,
        }
    }

    // ===== Output device (#170) =====

    /// ユーザーが選んだ出力デバイス (None = システム既定)。
    pub fn output_device(&self) -> Option<&output::DeviceKey> {
        self.output_device.as_ref()
    }

    /// いま実際に開いている出力デバイス。
    pub fn active_device(&self) -> Option<&output::DeviceKey> {
        self.active_device.as_ref()
    }

    /// 出力ストリームを持っているか (起動時にデバイスが 1 台も無ければ false)。
    pub fn has_output(&self) -> bool {
        self._device.is_some()
    }

    /// 出力デバイスの希望だけを記録する (起動時に保存済みデバイスが見つからず
    /// 既定で開いたまま、希望は保持しておく場合)。
    pub fn set_output_preference(&mut self, requested: Option<output::DeviceKey>) {
        self.output_device = requested;
        self.output_seq += 1;
    }

    /// 出力選択の現在の世代。監視ワーカーは開き直しの前にこれを読み、
    /// [`Self::replace_output_if_current`] に渡す。
    pub fn output_seq(&self) -> u64 {
        self.output_seq
    }

    /// Settings で出力デバイスの切り替えを始める (#203)。世代を進めて返す。
    /// これより前に始まった開き直し (監視ワーカー / 先に始まった切り替え) は反映されなくなる。
    pub fn begin_output_request(&mut self) -> u64 {
        self.output_seq += 1;
        self.output_seq
    }

    /// `expected` が出力選択の最新の世代のときだけ `replace_output` する。
    /// 反映したら true (反映しなかった `opened` はここで閉じる)。
    pub fn replace_output_if_current(
        &mut self,
        opened: output::OpenedSink,
        requested: Option<output::DeviceKey>,
        expected: u64,
    ) -> bool {
        if !output_request_is_current(expected, self.output_seq) {
            return false;
        }
        self.replace_output(opened, requested);
        true
    }

    /// 出力が死んだ (デバイス喪失) ときに位置クロックを止める (#203)。
    /// 実際に鳴らせた位置 (rodio の `get_pos`) に合わせ、開き直すまで進めない。
    /// 喪失中に要求されたシークがあればその位置を優先する。
    /// 再生/一時停止の状態はそのまま (開き直したら `replace_output` が続きから鳴らす)。
    /// 以後 `replace_output` まで rodio のシーク (オーディオスレッドを待つ呼び出し) はしない。
    pub fn hold_clock(&mut self) {
        self.output_held = true;
        let rendered = self.rendered_position_ms();
        if self.play_started_at.take().is_some() {
            if let Some(pos) = rendered {
                self.accumulated_position_ms = pos;
            }
        }
        if let Some(pos) = self.pending_seek_ms {
            self.accumulated_position_ms = pos;
        }
    }

    /// 出力喪失で開き直し待ちか。
    pub fn is_output_held(&self) -> bool {
        self.output_held
    }

    /// 現在のストリームでデバイス喪失が起きたか (読むとクリアされる)。
    pub fn take_device_lost(&self) -> bool {
        self.device_lost.swap(false, Ordering::Relaxed)
    }

    /// 出力ストリームを `opened` に差し替える。読み込み中の曲・位置・再生/一時停止・
    /// ReplayGain ゲイン・preview フラグはそのまま引き継ぐ (キュー / 音量 / shuffle /
    /// repeat は `AudioPlayer` 自身が持っているので触らない)。
    /// `requested` はユーザーの選択 (None = システム既定) として保持する。
    ///
    /// 曲の開き直しに失敗した場合 (ファイルが消えた等) でもデバイス切替自体は有効で、
    /// 曲は停止扱いになる。
    ///
    /// 位置は壁時計ではなく旧ストリームで **実際に鳴らせた位置** (rodio の `get_pos`) から
    /// 再開する。死んだストリームはデコーダを読み進めないので、差し替えを待つ間に
    /// 壁時計だけ進んで先から再開してしまうことがない (#203)。
    /// まだ実音に反映されていないシーク (喪失中のシーク・応答待ちのシーク) があれば
    /// その位置を優先する。新しい曲はデコーダを先にシークしてから鳴らすので、ここでも
    /// オーディオスレッドの応答は待たない。
    pub fn replace_output(
        &mut self,
        opened: output::OpenedSink,
        requested: Option<output::DeviceKey>,
    ) {
        // 再生中 / 一時停止中で、まだ鳴り終わっていない曲だけを引き継ぐ。
        // 鳴り終わった (empty) 曲は advance_worker の自動送りに任せる。
        let resume_at = self.pending_seek_ms.or(self.rendered_position_ms());
        let carry = match (&self.sink, self.current_track_id, self.current_path.clone()) {
            (Some(sink), Some(tid), Some(path)) if !sink.empty() => Some((
                path,
                tid,
                self.duration_ms,
                self.current_gain_db,
                self.current_preview,
                resume_at.unwrap_or(0),
                !sink.is_paused(),
            )),
            _ => None,
        };
        if carry.is_some() {
            if let Some(sink) = self.sink.take() {
                sink.stop();
            }
        }
        // 旧ストリームはここで drop される。
        self._device = Some(opened.sink);
        self.active_device = opened.key;
        self.device_lost = opened.lost;
        self.output_device = requested;
        self.output_held = false;
        // 旧ストリームへのシークの結果は捨てる (位置は resume_at で引き継いだ)。
        self.seek_gen += 1;

        let Some((path, tid, duration, gain_db, preview, position_ms, playing)) = carry else {
            return;
        };
        // 同じ曲なので差し替えの PlayReport は捨てる (統計を二重計上しない)。
        if let Err(e) = self.play_inner(
            &path,
            tid,
            duration,
            gain_db,
            preview,
            true,
            StartAt::Position(position_ms),
        ) {
            crate::logging::write_line("warn", &format!("output switch: reload failed: {}", e));
            return;
        }
        if playing {
            self.resume();
        }
    }

    // ===== Queue management =====

    pub fn set_queue(&mut self, track_ids: Vec<i64>, start_index: usize) {
        self.queue = track_ids;
        if self.queue.is_empty() {
            self.order.clear();
            self.order_pos = None;
            return;
        }
        let start = start_index.min(self.queue.len() - 1);
        self.rebuild_order(start);
    }

    /// `start` (queue index) を先頭にした再生順を作る。
    /// shuffle ON なら残りをシャッフル、OFF なら通常順。
    fn rebuild_order(&mut self, start: usize) {
        let n = self.queue.len();
        if self.shuffle {
            let mut rest: Vec<usize> = (0..n).filter(|&i| i != start).collect();
            shuffle_in_place(&mut rest);
            let mut order = Vec::with_capacity(n);
            order.push(start);
            order.extend(rest);
            self.order = order;
            self.order_pos = Some(0);
        } else {
            self.order = (0..n).collect();
            self.order_pos = Some(start);
        }
    }

    pub fn enqueue(&mut self, track_id: i64) {
        self.queue.push(track_id);
        self.order.push(self.queue.len() - 1);
        if self.order_pos.is_none() {
            self.order_pos = Some(self.order.len() - 1);
        }
    }

    /// 「次に再生」: track_id を queue 末尾に積み、その queue インデックスを
    /// `order` 上の現在位置の直後 (`order_pos + 1`) に挿入する。
    /// `order_pos` が None (まだ何も再生していない) の場合は `enqueue` と同じく末尾に追加する。
    ///
    /// 不変条件は維持される: 新しい queue インデックスはちょうど 1 個増え、
    /// それを order に 1 回だけ挿入するので order は引き続き順列。
    /// 挿入位置は order_pos より後ろなので order_pos の指す要素は変わらない。
    pub fn enqueue_next(&mut self, track_id: i64) {
        self.queue.push(track_id);
        let qi = self.queue.len() - 1;
        match self.order_pos {
            Some(pos) => {
                // 現在位置の直後 (末尾を超える場合は push 相当) に挿入。
                let insert_at = (pos + 1).min(self.order.len());
                self.order.insert(insert_at, qi);
            }
            None => {
                self.order.push(qi);
                self.order_pos = Some(self.order.len() - 1);
            }
        }
    }

    /// 「次に再生」の複数曲版: track_ids を現在位置の直後へ、渡した順で並ぶように割り込ませる。
    /// 1 曲ずつ [`Self::enqueue_next`] すると後の曲ほど前に来て逆順になり、曲数ぶん order の
    /// 挿入 (O(n)) が走るので、まとめて 1 回で差し込む。
    pub fn enqueue_next_many(&mut self, track_ids: &[i64]) {
        if track_ids.is_empty() {
            return;
        }
        let first = self.queue.len();
        self.queue.extend_from_slice(track_ids);
        let new_indices = first..self.queue.len();
        match self.order_pos {
            Some(pos) => {
                let insert_at = (pos + 1).min(self.order.len());
                self.order.splice(insert_at..insert_at, new_indices);
            }
            None => {
                // まだ何も再生していない: enqueue と同じく末尾に足し、足した先頭を現在位置にする。
                let start = self.order.len();
                self.order.extend(new_indices);
                self.order_pos = Some(start);
            }
        }
    }

    /// キュー末尾への追加の複数曲版 (渡した順)。
    pub fn enqueue_many(&mut self, track_ids: &[i64]) {
        for &id in track_ids {
            self.enqueue(id);
        }
    }

    /// `order` 上の指定位置の曲をキューから除去する。除去できたら true。
    /// - `order_index == order_pos` (再生中の曲) は拒否して false を返す。
    /// - `order_index` が範囲外でも false。
    ///
    /// queue から該当要素を取り除き、`order` 内に残る「除去した queue インデックスより
    /// 大きい値」を 1 ずつ詰める (queue の Vec が縮むため)。order エントリ自体も除去し、
    /// 除去位置が現在位置より前なら `order_pos` を 1 つ前へずらす。
    /// これにより不変条件 (order は `0..queue.len()` の順列) が保たれる。
    pub fn remove_at(&mut self, order_index: usize) -> bool {
        if order_index >= self.order.len() {
            return false;
        }
        if self.order_pos == Some(order_index) {
            return false;
        }
        // 除去対象の queue インデックス。
        let qi = self.order[order_index];

        // queue から実体を除去。
        self.queue.remove(qi);

        // order エントリを除去。
        self.order.remove(order_index);

        // 縮んだ queue に合わせて、qi より大きいインデックスを 1 ずつ詰める。
        for v in self.order.iter_mut() {
            if *v > qi {
                *v -= 1;
            }
        }

        // 除去位置が現在位置より前なら order_pos を 1 つ前へ。
        if let Some(pos) = self.order_pos {
            if order_index < pos {
                self.order_pos = Some(pos - 1);
            }
        }
        // queue が空になったら状態をクリア。
        if self.queue.is_empty() {
            self.order_pos = None;
        }
        true
    }

    /// 指定 track_id の曲をキューから全て取り除く (ライブラリからの削除に追従する用)。
    /// 現在再生中の曲が削除対象に含まれていたら `true` を返す
    /// (呼び出し側で `stop()` して再生を止める)。
    ///
    /// `remove_at` と違い現在位置も除去対象にできるため、queue / order を作り直す。
    /// - `order` は残った queue 要素へ張り替えるので `0..queue.len()` の順列のまま。
    /// - `order_pos` は「元の位置より前に残った要素数」= 元の曲が残っていればその新位置、
    ///   消えていれば直後に残る曲の位置になる。末尾が消えた場合は末尾へクランプする。
    pub fn remove_tracks(&mut self, track_ids: &HashSet<i64>) -> bool {
        let current_removed = self
            .current_track_id
            .is_some_and(|tid| track_ids.contains(&tid));
        if track_ids.is_empty() || !self.queue.iter().any(|tid| track_ids.contains(tid)) {
            return current_removed;
        }

        let (queue, order, order_pos) =
            prune_queue(&self.queue, &self.order, self.order_pos, track_ids);
        self.queue = queue;
        self.order = order;
        self.order_pos = order_pos;
        current_removed
    }

    /// キュー内と現在曲の track_id `from` を `to` に付け替える (順序・再生位置・sink はそのまま)。
    /// 一時再生曲をライブラリに取り込んだとき、鳴らし続けたまま実 ID へ差し替えるのに使う。
    /// 以降の停止時の `PlayReport` は新しい ID で返る。何か付け替えたら true。
    pub fn replace_track_id(&mut self, from: i64, to: i64) -> bool {
        let mut changed = false;
        for tid in self.queue.iter_mut().filter(|t| **t == from) {
            *tid = to;
            changed = true;
        }
        if self.current_track_id == Some(from) {
            self.current_track_id = Some(to);
            changed = true;
        }
        changed
    }

    /// `order` 上の `from` の要素を `to` へ移動する (Up Next の並び替え用)。
    /// 移動できたら true。`from`・`to` とも現在位置 (`order_pos`) より後ろの位置のみ許可し、
    /// それ以外 (現在位置以前・範囲外) は false を返す。
    ///
    /// order の要素を入れ替えるだけなので順列性は保たれ、order_pos は動かさない。
    pub fn move_order(&mut self, from: usize, to: usize) -> bool {
        let len = self.order.len();
        if from >= len || to >= len {
            return false;
        }
        // order_pos より後ろ (Up Next の範囲) のみ許可。再生済み・再生中は不可。
        let min_allowed = match self.order_pos {
            Some(pos) => pos + 1,
            None => 0,
        };
        if from < min_allowed || to < min_allowed {
            return false;
        }
        if from == to {
            return true;
        }
        let v = self.order.remove(from);
        self.order.insert(to, v);
        true
    }

    pub fn clear_queue(&mut self) {
        self.queue.clear();
        self.order.clear();
        self.order_pos = None;
    }

    /// 再生順に並べた track_id 列 (Up Next 表示はこれを使う)。
    pub fn ordered_track_ids(&self) -> Vec<i64> {
        self.order
            .iter()
            .filter_map(|&i| self.queue.get(i).copied())
            .collect()
    }

    /// 再生順上の現在位置 (`ordered_track_ids` に対するインデックス)。
    pub fn order_pos(&self) -> Option<usize> {
        self.order_pos
    }

    /// キューに積まれている曲数。
    pub fn queue_len(&self) -> usize {
        self.queue.len()
    }

    /// `order_pos` が指している現在の track_id (再生順ベース)。
    /// ワーカーが advance 後の曲を再生するために使う。
    pub fn current_track_id_in_order(&self) -> Option<i64> {
        self.current_track_id_from_order()
    }

    pub fn set_shuffle(&mut self, on: bool) {
        if self.shuffle == on {
            return;
        }
        self.shuffle = on;
        if self.queue.is_empty() {
            return;
        }
        match self.order_pos {
            // ON: これから流す分 (現在位置より後) だけシャッフル。再生済みは保持。
            Some(pos) if on => {
                let tail_start = pos + 1;
                if tail_start < self.order.len() {
                    let mut tail: Vec<usize> = self.order[tail_start..].to_vec();
                    shuffle_in_place(&mut tail);
                    self.order.truncate(tail_start);
                    self.order.extend(tail);
                }
            }
            // OFF: 現在の曲を基準に通常順へ戻す。
            Some(pos) => {
                let cur = self.order.get(pos).copied().unwrap_or(0);
                self.order = (0..self.queue.len()).collect();
                self.order_pos = Some(cur);
            }
            None => {
                self.rebuild_order(0);
            }
        }
    }

    pub fn shuffle(&self) -> bool {
        self.shuffle
    }

    pub fn set_repeat(&mut self, mode: RepeatMode) {
        self.repeat = mode;
    }

    pub fn repeat(&self) -> RepeatMode {
        self.repeat
    }

    fn current_order_value(&self) -> Option<usize> {
        self.order_pos.and_then(|i| self.order.get(i).copied())
    }

    fn current_track_id_from_order(&self) -> Option<i64> {
        self.current_order_value()
            .and_then(|qi| self.queue.get(qi).copied())
    }

    /// 永続化用のスナップショット (#159)。キュー (順列と位置込み) と再生状態を写し取る。
    pub fn snapshot(&self) -> PlayerSnapshot {
        let st = self.get_state();
        PlayerSnapshot {
            queue: self.queue.clone(),
            order: self.order.clone(),
            order_pos: self.order_pos,
            track_id: st.current_track_id,
            position_ms: if st.current_track_id.is_some() {
                st.position_ms
            } else {
                0
            },
            shuffle: self.shuffle,
            repeat: self.repeat,
            volume: self.volume,
            preview: self.current_preview,
        }
    }

    /// 永続化しておいたキューと shuffle / repeat を復元する (#159)。
    /// `set_shuffle` を経由しないので順列は再シャッフルされず、保存時の並びがそのまま戻る。
    /// 渡された値が不変条件 (order が `0..queue.len()` の順列) を満たさない場合は
    /// 通常順 + 先頭位置にフォールバックする。
    pub fn restore_queue(
        &mut self,
        queue: Vec<i64>,
        order: Vec<usize>,
        order_pos: Option<usize>,
        shuffle: bool,
        repeat: RepeatMode,
    ) {
        self.shuffle = shuffle;
        self.repeat = repeat;
        self.queue = queue;
        if self.queue.is_empty() {
            self.order.clear();
            self.order_pos = None;
            return;
        }
        if is_permutation(&order, self.queue.len()) {
            self.order = order;
            self.order_pos = Some(order_pos.unwrap_or(0).min(self.order.len() - 1));
        } else {
            self.order = (0..self.queue.len()).collect();
            self.order_pos = Some(0);
        }
    }

    /// 次に再生すべき track_id を返し、再生順の現在位置を進める。
    /// - repeat One: 現在の曲
    /// - 末尾 + repeat All: 先頭へ (shuffle 時は次の一巡を再シャッフル)
    /// - 末尾 + repeat Off: None
    ///
    /// `auto` は曲の自動終了による遷移かどうか。
    /// repeat=One は自動遷移のときだけ同じ曲を繰り返す
    /// (手動の「次へ」では One でも次の曲へ進む)。
    pub fn advance_next(&mut self, auto: bool) -> Option<i64> {
        if self.queue.is_empty() {
            return None;
        }
        if auto && matches!(self.repeat, RepeatMode::One) {
            return self.current_track_id_from_order();
        }
        match self.order_pos {
            Some(i) if i + 1 < self.order.len() => {
                self.order_pos = Some(i + 1);
            }
            Some(_) => {
                if !matches!(self.repeat, RepeatMode::All) {
                    return None;
                }
                if self.shuffle {
                    // 次の一巡を再シャッフル (直前の曲が先頭に来ないよう調整)。
                    let prev = self.current_order_value();
                    let mut all: Vec<usize> = (0..self.queue.len()).collect();
                    shuffle_in_place(&mut all);
                    if self.queue.len() > 1 {
                        if let Some(p) = prev {
                            if all[0] == p {
                                all.swap(0, 1);
                            }
                        }
                    }
                    self.order = all;
                }
                self.order_pos = Some(0);
            }
            None => {
                self.order_pos = Some(0);
            }
        }
        self.current_track_id_from_order()
    }

    pub fn advance_prev(&mut self) -> Option<i64> {
        if self.queue.is_empty() {
            return None;
        }
        match self.order_pos {
            Some(0) => {
                if matches!(self.repeat, RepeatMode::All) && !self.order.is_empty() {
                    self.order_pos = Some(self.order.len() - 1);
                } else {
                    self.order_pos = Some(0);
                }
            }
            Some(i) => {
                self.order_pos = Some(i - 1);
            }
            None => {
                self.order_pos = Some(0);
            }
        }
        self.current_track_id_from_order()
    }

    /// order 上の指定位置にジャンプし、その track_id を返す (再生は呼び出し側で行う)。
    /// Up Next からの選曲で、キュー順 (order_pos) を保ったまま頭出しするために使う。
    pub fn jump_to(&mut self, order_index: usize) -> Option<i64> {
        if order_index >= self.order.len() {
            return None;
        }
        self.order_pos = Some(order_index);
        self.current_track_id_from_order()
    }
}

/// 永続化用に `AudioPlayer` から写し取った状態 (#159)。
#[cfg(feature = "desktop")]
#[derive(Debug, Clone, PartialEq)]
pub struct PlayerSnapshot {
    pub queue: Vec<i64>,
    pub order: Vec<usize>,
    pub order_pos: Option<usize>,
    /// 読み込み中 (再生中 / 一時停止中) の曲。停止中は None。
    pub track_id: Option<i64>,
    pub position_ms: u64,
    pub shuffle: bool,
    pub repeat: RepeatMode,
    pub volume: f32,
    /// いまの曲が preview (Audition) で再生開始されたか。
    pub preview: bool,
}

/// `order` が `0..n` の順列か。
pub(crate) fn is_permutation(order: &[usize], n: usize) -> bool {
    if order.len() != n {
        return false;
    }
    let mut seen = vec![false; n];
    for &qi in order {
        if qi >= n || seen[qi] {
            return false;
        }
        seen[qi] = true;
    }
    true
}

/// queue / order / order_pos から `track_ids` に含まれる曲を全て取り除いた結果を返す。
/// (`AudioPlayer::remove_tracks` と起動時復元の削除済み曲スキップで共用する。)
///
/// - `order` は残った queue 要素へ張り替えるので `0..queue.len()` の順列のまま。
/// - `order_pos` は「元の位置より前に残った要素数」= 元の曲が残っていればその新位置、
///   消えていれば直後に残る曲の位置になる。末尾が消えた場合は末尾へクランプする。
pub(crate) fn prune_queue(
    queue: &[i64],
    order: &[usize],
    order_pos: Option<usize>,
    track_ids: &HashSet<i64>,
) -> (Vec<i64>, Vec<usize>, Option<usize>) {
    // 旧 queue インデックス → 新 queue インデックス (削除対象は None)。
    let mut remap: Vec<Option<usize>> = Vec::with_capacity(queue.len());
    let mut new_queue: Vec<i64> = Vec::with_capacity(queue.len());
    for &tid in queue {
        if track_ids.contains(&tid) {
            remap.push(None);
        } else {
            remap.push(Some(new_queue.len()));
            new_queue.push(tid);
        }
    }

    let old_pos = order_pos.unwrap_or(0);
    let mut new_order: Vec<usize> = Vec::with_capacity(new_queue.len());
    let mut new_pos = 0usize;
    for (order_index, &qi) in order.iter().enumerate() {
        let Some(new_qi) = remap.get(qi).copied().flatten() else {
            continue;
        };
        if order_index < old_pos {
            new_pos += 1;
        }
        new_order.push(new_qi);
    }

    let pos = if new_order.is_empty() {
        None
    } else {
        Some(new_pos.min(new_order.len() - 1))
    };
    (new_queue, new_order, pos)
}

/// dB ゲインを線形倍率へ。
#[cfg(feature = "desktop")]
fn db_to_linear(db: f64) -> f32 {
    10f32.powf((db as f32) / 20.0)
}

/// Fisher-Yates シャッフル (`rand` 依存を増やさず軽量 PRNG で)。
#[cfg(feature = "desktop")]
fn shuffle_in_place(v: &mut [usize]) {
    let n = v.len();
    if n <= 1 {
        return;
    }
    let mut state = rng_seed();
    for i in (1..n).rev() {
        state = xorshift64(state);
        let j = (state % (i as u64 + 1)) as usize;
        v.swap(i, j);
    }
}

#[cfg(feature = "desktop")]
fn rng_seed() -> u64 {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x9E37_79B9_7F4A_7C15);
    nanos | 1
}

#[cfg(feature = "desktop")]
fn xorshift64(mut x: u64) -> u64 {
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    x
}

#[cfg(all(test, feature = "desktop"))]
mod tests {
    use super::*;

    // 再生はせずキューロジックのみ検証する。`AudioPlayer::new()` はオーディオデバイスが
    // 無くても stream/sink が None になるだけで、queue/order/order_pos の操作には影響しない。

    /// order が `0..queue.len()` の順列であることを検証する (不変条件)。
    fn assert_order_is_permutation(p: &AudioPlayer) {
        let n = p.queue.len();
        assert_eq!(p.order.len(), n, "order の長さは queue 長と一致するはず");
        let mut seen = vec![false; n];
        for &qi in &p.order {
            assert!(qi < n, "order の値 {} が範囲外 (queue len {})", qi, n);
            assert!(!seen[qi], "order の値 {} が重複している", qi);
            seen[qi] = true;
        }
        // order_pos は order へのインデックス。
        if let Some(pos) = p.order_pos {
            assert!(pos < n.max(1), "order_pos {} が範囲外", pos);
        }
        if n == 0 {
            assert_eq!(p.order_pos, None, "空キューでは order_pos は None");
        }
    }

    fn make_player(ids: Vec<i64>, start: usize) -> AudioPlayer {
        let mut p = AudioPlayer::new();
        p.set_queue(ids, start);
        p
    }

    /// 永続化した順列・位置・shuffle をそのまま戻し、スナップショットと往復できる (#159)。
    #[test]
    fn restore_queue_roundtrips_snapshot() {
        let mut p = AudioPlayer::new();
        p.restore_queue(
            vec![10, 20, 30],
            vec![2, 0, 1],
            Some(1),
            true,
            RepeatMode::All,
        );
        assert_order_is_permutation(&p);
        assert_eq!(p.ordered_track_ids(), vec![30, 10, 20]);
        assert_eq!(p.current_track_id_in_order(), Some(10));
        let snap = p.snapshot();
        assert_eq!(snap.order, vec![2, 0, 1]);
        assert_eq!(snap.order_pos, Some(1));
        assert!(snap.shuffle);
        assert_eq!(snap.repeat, RepeatMode::All);
        assert_eq!(snap.track_id, None);
        // 自動遷移は復元した順列に沿って進む。
        assert_eq!(p.advance_next(true), Some(20));

        // 順列でない入力は通常順 + 先頭へフォールバック。
        let mut p = AudioPlayer::new();
        p.restore_queue(vec![10, 20], vec![0, 0], Some(5), false, RepeatMode::Off);
        assert_order_is_permutation(&p);
        assert_eq!(p.order_pos, Some(0));

        // 範囲外の order_pos は末尾へクランプ。
        let mut p = AudioPlayer::new();
        p.restore_queue(vec![10, 20], vec![1, 0], Some(9), false, RepeatMode::Off);
        assert_eq!(p.order_pos, Some(1));
    }

    #[test]
    fn set_queue_initial_state() {
        let p = make_player(vec![10, 20, 30], 1);
        assert_eq!(p.order, vec![0, 1, 2]);
        assert_eq!(p.order_pos, Some(1));
        assert_eq!(p.current_track_id_from_order(), Some(20));
        assert_order_is_permutation(&p);
    }

    #[test]
    fn advance_next_repeat_off_stops_at_end() {
        let mut p = make_player(vec![10, 20, 30], 0);
        assert_eq!(p.advance_next(true), Some(20));
        assert_eq!(p.advance_next(true), Some(30));
        // 末尾 + repeat off → None。
        assert_eq!(p.advance_next(true), None);
    }

    #[test]
    fn advance_next_repeat_all_wraps() {
        let mut p = make_player(vec![10, 20, 30], 2);
        p.set_repeat(RepeatMode::All);
        // 末尾 → 先頭へ折り返す。
        assert_eq!(p.advance_next(true), Some(10));
        assert_eq!(p.order_pos, Some(0));
        assert_order_is_permutation(&p);
    }

    #[test]
    fn advance_next_repeat_one_auto_vs_manual() {
        let mut p = make_player(vec![10, 20, 30], 0);
        p.set_repeat(RepeatMode::One);
        // auto=true は同じ曲を繰り返す。
        assert_eq!(p.advance_next(true), Some(10));
        assert_eq!(p.order_pos, Some(0));
        // auto=false (手動「次へ」) は One でも次の曲へ。
        assert_eq!(p.advance_next(false), Some(20));
        assert_eq!(p.order_pos, Some(1));
    }

    #[test]
    fn shuffle_toggle_keeps_permutation() {
        let mut p = make_player(vec![1, 2, 3, 4, 5], 0);
        p.set_shuffle(true);
        assert!(p.shuffle());
        assert_order_is_permutation(&p);
        // 現在の曲 (order_pos=0 の指す曲) は保持される。
        assert_eq!(p.current_track_id_from_order(), Some(1));

        p.set_shuffle(false);
        assert!(!p.shuffle());
        assert_eq!(p.order, vec![0, 1, 2, 3, 4]);
        assert_order_is_permutation(&p);
    }

    #[test]
    fn enqueue_next_inserts_after_current() {
        let mut p = make_player(vec![10, 20, 30], 0);
        // order_pos=0 (曲 10 再生中) の直後に 99 を割り込ませる。
        p.enqueue_next(99);
        assert_order_is_permutation(&p);
        let ordered = p.ordered_track_ids();
        assert_eq!(ordered, vec![10, 99, 20, 30]);
        // 現在位置は動かない。
        assert_eq!(p.order_pos, Some(0));
        assert_eq!(p.current_track_id_from_order(), Some(10));
        // 次に進むと割り込んだ曲が来る。
        assert_eq!(p.advance_next(true), Some(99));
    }

    #[test]
    fn enqueue_next_when_no_position_appends() {
        let mut p = AudioPlayer::new();
        // 空状態から enqueue_next → enqueue と同じく末尾追加・order_pos が立つ。
        p.enqueue_next(42);
        assert_eq!(p.queue, vec![42]);
        assert_eq!(p.order_pos, Some(0));
        assert_order_is_permutation(&p);
    }

    #[test]
    fn enqueue_next_with_shuffle_inserts_after_current() {
        let mut p = make_player(vec![1, 2, 3, 4, 5], 0);
        p.set_shuffle(true);
        let pos = p.order_pos.unwrap();
        p.enqueue_next(99);
        assert_order_is_permutation(&p);
        // シャッフル中でも、割り込んだ曲は現在位置の直後に来る。
        let ordered = p.ordered_track_ids();
        assert_eq!(ordered[pos + 1], 99);
    }

    /// 複数曲の「次に再生」は、1 曲ずつ逆順に割り込ませたのと同じ並び (渡した順) になる。
    #[test]
    fn enqueue_next_many_keeps_given_order() {
        let mut many = make_player(vec![10, 20, 30], 1);
        many.enqueue_next_many(&[7, 8, 9]);
        assert_order_is_permutation(&many);
        assert_eq!(many.ordered_track_ids(), vec![10, 20, 7, 8, 9, 30]);
        assert_eq!(many.order_pos, Some(1));

        let mut one_by_one = make_player(vec![10, 20, 30], 1);
        for id in [9, 8, 7] {
            one_by_one.enqueue_next(id);
        }
        assert_eq!(many.ordered_track_ids(), one_by_one.ordered_track_ids());

        // 空のキューへは、渡した順で入り、先頭が現在位置になる (enqueue_next と同じ)。
        let mut empty = AudioPlayer::new();
        empty.enqueue_next_many(&[1, 2, 3]);
        assert_order_is_permutation(&empty);
        assert_eq!(empty.ordered_track_ids(), vec![1, 2, 3]);
        assert_eq!(empty.order_pos, Some(0));
        empty.enqueue_next_many(&[]);
        assert_eq!(empty.ordered_track_ids(), vec![1, 2, 3]);

        // 末尾への追加は渡した順。
        let mut tail = make_player(vec![10, 20], 0);
        tail.enqueue_many(&[5, 6]);
        assert_order_is_permutation(&tail);
        assert_eq!(tail.ordered_track_ids(), vec![10, 20, 5, 6]);
    }

    #[test]
    fn remove_at_after_current_keeps_position() {
        let mut p = make_player(vec![10, 20, 30, 40], 1);
        // 現在位置は order_pos=1 (曲 20)。order_index=2 (曲 30) を除去。
        assert!(p.remove_at(2));
        assert_order_is_permutation(&p);
        assert_eq!(p.ordered_track_ids(), vec![10, 20, 40]);
        // 現在より後ろの除去なので order_pos は不変。
        assert_eq!(p.order_pos, Some(1));
        assert_eq!(p.current_track_id_from_order(), Some(20));
    }

    #[test]
    fn remove_at_before_current_shifts_position() {
        let mut p = make_player(vec![10, 20, 30, 40], 2);
        // 現在位置は order_pos=2 (曲 30)。order_index=0 (曲 10) を除去。
        assert!(p.remove_at(0));
        assert_order_is_permutation(&p);
        assert_eq!(p.ordered_track_ids(), vec![20, 30, 40]);
        // 現在より前の除去なので order_pos は 1 つ前へ。指す曲は変わらない。
        assert_eq!(p.order_pos, Some(1));
        assert_eq!(p.current_track_id_from_order(), Some(30));
    }

    #[test]
    fn remove_at_rejects_current() {
        let mut p = make_player(vec![10, 20, 30], 1);
        // 現在位置 (order_pos=1) の除去は拒否。
        assert!(!p.remove_at(1));
        assert_eq!(p.ordered_track_ids(), vec![10, 20, 30]);
        assert_eq!(p.order_pos, Some(1));
    }

    #[test]
    fn remove_at_out_of_range() {
        let mut p = make_player(vec![10, 20], 0);
        assert!(!p.remove_at(5));
    }

    #[test]
    fn remove_at_handles_shuffled_indices() {
        // shuffle で order が非自明な並びでも、queue インデックスの詰めが正しいこと。
        let mut p = make_player(vec![10, 20, 30, 40, 50], 0);
        p.set_shuffle(true);
        // 現在位置以外を 1 つ除去しても順列性が保たれる。
        let target = p.order_pos.unwrap() + 1;
        assert!(p.remove_at(target));
        assert_order_is_permutation(&p);
        assert_eq!(p.queue.len(), 4);
    }

    #[test]
    fn remove_tracks_drops_all_matching_and_keeps_current() {
        let mut p = make_player(vec![10, 20, 30, 40], 2);
        // 現在は order_pos=2 (曲 30)。10 と 40 を削除しても現在曲は 30 のまま。
        assert!(!p.remove_tracks(&HashSet::from([10, 40])));
        assert_order_is_permutation(&p);
        assert_eq!(p.ordered_track_ids(), vec![20, 30]);
        assert_eq!(p.current_track_id_from_order(), Some(30));
    }

    #[test]
    fn remove_tracks_current_moves_to_next_survivor() {
        let mut p = make_player(vec![10, 20, 30, 40], 1);
        p.current_track_id = Some(20);
        // 再生中の 20 を削除 → 直後に残る 30 を指し、呼び出し側へ true を返す。
        assert!(p.remove_tracks(&HashSet::from([20])));
        assert_order_is_permutation(&p);
        assert_eq!(p.ordered_track_ids(), vec![10, 30, 40]);
        assert_eq!(p.current_track_id_from_order(), Some(30));
    }

    #[test]
    fn remove_tracks_at_tail_clamps_position() {
        let mut p = make_player(vec![10, 20, 30], 2);
        // 末尾 (再生中) を削除 → 末尾へクランプされ、範囲外にならない。
        assert!(!p.remove_tracks(&HashSet::from([30])));
        assert_order_is_permutation(&p);
        assert_eq!(p.order_pos, Some(1));
        assert_eq!(p.current_track_id_from_order(), Some(20));
    }

    #[test]
    fn remove_tracks_all_clears_queue() {
        let mut p = make_player(vec![10, 20], 0);
        assert!(!p.remove_tracks(&HashSet::from([10, 20])));
        assert_order_is_permutation(&p);
        assert!(p.ordered_track_ids().is_empty());
        assert_eq!(p.order_pos, None);
    }

    #[test]
    fn remove_tracks_keeps_permutation_when_shuffled() {
        let mut p = make_player(vec![1, 2, 3, 4, 5, 6], 0);
        p.set_shuffle(true);
        assert!(!p.remove_tracks(&HashSet::from([2, 4, 6])));
        assert_order_is_permutation(&p);
        let mut left = p.ordered_track_ids();
        left.sort_unstable();
        assert_eq!(left, vec![1, 3, 5]);
    }

    #[test]
    fn remove_tracks_reports_current_outside_queue() {
        let mut p = AudioPlayer::new();
        // キューに積まずに単曲再生している状態 (current_track_id だけ立っている)。
        p.current_track_id = Some(77);
        assert!(p.remove_tracks(&HashSet::from([77])));
    }

    #[test]
    fn replace_track_id_swaps_queue_and_current_and_report() {
        let mut p = make_player(vec![-1, 20, -1], 0);
        p.fake_loaded(-1, "/tmp/a.mp3", 180_000, 120_000);
        assert!(p.replace_track_id(-1, 7));
        assert_eq!(p.ordered_track_ids(), vec![7, 20, 7]);
        assert_eq!(p.get_state().current_track_id, Some(7));
        assert_order_is_permutation(&p);
        // 停止時の実績は新しい (ライブラリの) ID で返る。
        assert_eq!(p.stop().map(|r| r.track_id), Some(7));
        assert!(!p.replace_track_id(-1, 8));
    }

    #[test]
    fn move_order_within_up_next() {
        let mut p = make_player(vec![10, 20, 30, 40], 0);
        // order_pos=0。Up Next は index 1,2,3。3 を 1 へ移動。
        assert!(p.move_order(3, 1));
        assert_order_is_permutation(&p);
        assert_eq!(p.ordered_track_ids(), vec![10, 40, 20, 30]);
        // order_pos は動かない。
        assert_eq!(p.order_pos, Some(0));
    }

    #[test]
    fn move_order_rejects_current_or_before() {
        let mut p = make_player(vec![10, 20, 30, 40], 1);
        // order_pos=1。現在位置 (1) や再生済み (0) を含む移動は拒否。
        assert!(!p.move_order(1, 2), "現在位置 from は拒否");
        assert!(!p.move_order(2, 1), "現在位置 to は拒否");
        assert!(!p.move_order(0, 3), "再生済み from は拒否");
        // 許可されるのは order_pos より後ろ同士のみ。
        assert!(p.move_order(2, 3));
        assert_order_is_permutation(&p);
    }

    #[test]
    fn move_order_out_of_range() {
        let mut p = make_player(vec![10, 20, 30], 0);
        assert!(!p.move_order(5, 1));
        assert!(!p.move_order(1, 5));
    }

    #[test]
    fn get_state_carries_shuffle_repeat_volume() {
        let mut p = make_player(vec![10, 20, 30], 0);
        // 既定値。
        let st = p.get_state();
        assert!(!st.shuffle);
        assert_eq!(st.repeat, RepeatMode::Off);
        assert!((st.volume - 1.0).abs() < f32::EPSILON);

        p.set_shuffle(true);
        p.set_repeat(RepeatMode::One);
        p.set_volume(0.4);
        let st = p.get_state();
        assert!(st.shuffle);
        assert_eq!(st.repeat, RepeatMode::One);
        assert!((st.volume - 0.4).abs() < 1e-6);
    }

    /// フロント (TS の `PlaybackState`) と Web API が読む JSON の形を固定する。
    #[test]
    fn playback_state_json_shape() {
        let mut p = make_player(vec![10], 0);
        p.set_repeat(RepeatMode::All);
        p.set_shuffle(true);
        p.set_volume(0.5);
        let v = serde_json::to_value(p.get_state()).unwrap();
        assert_eq!(v["shuffle"], serde_json::json!(true));
        assert_eq!(v["repeat"], serde_json::json!("all"));
        assert_eq!(v["volume"], serde_json::json!(0.5));
        assert_eq!(v["isPlaying"], serde_json::json!(false));
        assert!(v.get("currentTrackId").is_some());
        assert!(v.get("positionMs").is_some());
        assert!(v.get("durationMs").is_some());
    }
}

#[cfg(all(test, feature = "desktop"))]
mod external_tests {
    use super::*;

    #[test]
    fn external_mode_refuses_local_playback_until_left() {
        let mut p = AudioPlayer::new();
        p.set_external_current(7, 1_000);
        assert!(p.is_external());
        assert_eq!(
            p.play("/nonexistent.mp3", 8, 1_000, None, false)
                .unwrap_err(),
            EXTERNAL_OUTPUT_ACTIVE
        );
        // 停止しても外部出力モードは外れない (Cast 中の停止でローカルが鳴り出さない)。
        p.stop();
        assert!(p.is_external());
        assert!(p
            .load_paused("/nonexistent.mp3", 8, 1_000, None, 0)
            .is_err());
        p.leave_external();
        assert!(!p.is_external());
        // 抜けた後は通常のエラー (ファイル無し / デバイス無し) になる。
        assert_ne!(
            p.play("/nonexistent.mp3", 8, 1_000, None, false)
                .unwrap_err(),
            EXTERNAL_OUTPUT_ACTIVE
        );
    }

    #[test]
    fn suppressed_report_is_dropped_once() {
        let mut p = AudioPlayer::new();
        p.fake_loaded(1, "/a.mp3", 200_000, 150_000);
        p.suppress_next_report();
        assert!(p.stop().is_none());
        // 次の曲からは通常どおり返す。
        p.fake_loaded(2, "/b.mp3", 200_000, 150_000);
        assert_eq!(p.stop().map(|r| r.played_ms), Some(150_000));
    }
}

/// #203: 出力が死んでいる間のシークで固まらないこと。オーディオ機器が無くても
/// rodio の `Player::new()` (出力側を自分で読む) で「鳴っている / 死んだ」出力を再現する。
#[cfg(all(test, feature = "desktop"))]
mod seek_tests {
    use super::*;
    use rodio::source::SineWave;
    use std::sync::atomic::AtomicBool;

    /// 再生中の曲を持つプレイヤー。戻り値の `SourcesQueueOutput` を読まなければ死んだ出力。
    fn loaded(p: &mut AudioPlayer) -> rodio::queue::SourcesQueueOutput {
        let (player, out) = Player::new();
        player.append(SineWave::new(440.0));
        p.fake_sink(player, 1, 600_000);
        out
    }

    /// 出力側を別スレッドで読み進める (= オーディオスレッドが動いている)。
    fn pump(out: rodio::queue::SourcesQueueOutput) -> Arc<AtomicBool> {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        std::thread::spawn(move || {
            for _ in out {
                if flag.load(Ordering::Relaxed) {
                    break;
                }
            }
        });
        stop
    }

    #[test]
    fn route_defers_while_output_is_lost() {
        assert_eq!(seek_route(false, false), SeekRoute::Ignore);
        assert_eq!(seek_route(false, true), SeekRoute::Ignore);
        assert_eq!(seek_route(true, true), SeekRoute::Defer);
        assert_eq!(seek_route(true, false), SeekRoute::Live);
    }

    #[test]
    fn restore_start_falls_back_to_beginning_near_end() {
        assert_eq!(StartAt::Beginning.resolve(10_000), 0);
        assert_eq!(StartAt::Restore(5_000).resolve(10_000), 5_000);
        assert_eq!(StartAt::Restore(9_500).resolve(10_000), 0);
        assert_eq!(StartAt::Restore(20_000).resolve(10_000), 0);
        // 長さ不明なら位置どおり。
        assert_eq!(StartAt::Restore(5_000).resolve(0), 5_000);
        // 開き直しは終端付近でもその位置から。
        assert_eq!(StartAt::Position(9_500).resolve(10_000), 9_500);
    }

    #[test]
    fn run_bounded_gives_up_on_a_stuck_call() {
        assert_eq!(run_bounded(|| 7, Duration::from_secs(5)).unwrap(), Some(7));
        let (_tx, rx) = std::sync::mpsc::channel::<()>();
        let started = Instant::now();
        let r = run_bounded(move || rx.recv().is_ok(), Duration::from_millis(50)).unwrap();
        assert_eq!(r, None);
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    /// rodio 0.22 の `try_seek` は出力を読み進めないと返らない (この修正の前提)。
    #[test]
    fn rodio_try_seek_waits_for_audio_thread() {
        let (player, _out) = Player::new();
        player.append(SineWave::new(440.0));
        let player = Arc::new(player);
        let p2 = player.clone();
        let r = run_bounded(
            move || p2.try_seek(Duration::from_secs(1)).is_ok(),
            Duration::from_millis(200),
        )
        .unwrap();
        assert_eq!(r, None, "dead output: try_seek must not have returned");
    }

    #[test]
    fn live_seek_applies_off_lock() {
        let mut p = AudioPlayer::new();
        let stop = pump(loaded(&mut p));
        let ticket = p.begin_seek(42_000).expect("live output seeks via rodio");
        let outcome = ticket.run(SEEK_TIMEOUT);
        assert_eq!(outcome.result, SeekResult::Done);
        p.finish_seek(outcome);
        let pos = p.get_state().position_ms;
        assert!((42_000..43_000).contains(&pos), "{pos}");
        assert!(!p.is_output_held());
        assert!(!p.device_lost_flag());
        stop.store(true, Ordering::Relaxed);
    }

    /// 喪失が未検知の死んだ出力へのシーク: 上限で諦め、喪失扱いにして要求位置を保つ。
    #[test]
    fn seek_on_dead_output_times_out_and_marks_lost() {
        let mut p = AudioPlayer::new();
        let _out = loaded(&mut p);
        let ticket = p.begin_seek(90_000).unwrap();
        let started = Instant::now();
        let outcome = ticket.run(Duration::from_millis(100));
        assert!(started.elapsed() < Duration::from_secs(2));
        assert_eq!(outcome.result, SeekResult::TimedOut);
        p.finish_seek(outcome);
        assert!(p.is_output_held());
        assert!(p.device_lost_flag(), "monitor must reopen the output");
        assert_eq!(p.get_state().position_ms, 90_000);
        // 以後のシークは rodio を呼ばずに記録だけ (固まらない)。
        assert!(p.begin_seek(120_000).is_none());
        std::thread::sleep(Duration::from_millis(20));
        // 開き直すまで位置は止まり、表示は要求した位置。
        assert_eq!(p.get_state().position_ms, 120_000);
        assert_eq!(p.pending_seek_ms, Some(120_000));
        // 監視ワーカーが喪失を拾って時計を止めても、要求した位置が優先される。
        assert!(p.take_device_lost());
        p.hold_clock();
        assert_eq!(p.get_state().position_ms, 120_000);
    }

    /// 喪失フラグが立った後 (監視ワーカーが拾う前を含む) のシークは rodio を呼ばない。
    #[test]
    fn seek_while_lost_is_recorded_without_rodio() {
        let mut p = AudioPlayer::new();
        let _out = loaded(&mut p); // 読まない = 死んだ出力
        p.device_lost.store(true, Ordering::Relaxed);
        assert!(p.begin_seek(30_000).is_none());
        // フラグは監視ワーカーのために残す。
        assert!(p.device_lost_flag());
        assert!(p.is_output_held());
        assert_eq!(p.get_state().position_ms, 30_000);
        assert!(p.get_state().is_playing, "play/pause state is kept");
        // 再生ボタンでも位置クロックは動かさない。
        p.pause();
        p.resume();
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(p.get_state().position_ms, 30_000);
    }

    #[test]
    fn stale_seek_result_is_ignored() {
        let mut p = AudioPlayer::new();
        let stop = pump(loaded(&mut p));
        let first = p.begin_seek(10_000).unwrap();
        let second = p.begin_seek(20_000).unwrap();
        // 古い要求が後から返っても (時間切れでも) 新しい要求を上書きしない。
        p.finish_seek(SeekOutcome {
            result: SeekResult::TimedOut,
            ..first.run(Duration::from_millis(1))
        });
        assert!(!p.is_output_held());
        assert!(!p.device_lost_flag());
        let outcome = second.run(SEEK_TIMEOUT);
        p.finish_seek(outcome);
        assert!((20_000..21_000).contains(&p.get_state().position_ms));
        // 曲が替わった後の結果も捨てる。
        let late = p.begin_seek(50_000).unwrap();
        p.stop();
        p.finish_seek(late.run(SEEK_TIMEOUT));
        assert_eq!(p.get_state().current_track_id, None);
        assert_eq!(p.pending_seek_ms, None);
        stop.store(true, Ordering::Relaxed);
    }

    /// #203: 監視ワーカーの開き直し中に Settings で選び直したら、新しい選択が勝つ。
    #[test]
    fn newer_output_selection_supersedes_monitor_reopen() {
        let mut p = AudioPlayer::new();
        let observed = p.output_seq();
        assert!(output_request_is_current(observed, p.output_seq()));
        let settings = p.begin_output_request();
        assert!(!output_request_is_current(observed, p.output_seq()));
        assert!(output_request_is_current(settings, p.output_seq()));
        // 後から始まった選択があれば、先に始まった選択も反映しない。
        let newer = p.begin_output_request();
        assert!(!output_request_is_current(settings, p.output_seq()));
        assert!(output_request_is_current(newer, p.output_seq()));
        // 起動時の希望の記録も世代を進める。
        p.set_output_preference(None);
        assert!(!output_request_is_current(newer, p.output_seq()));
    }
}

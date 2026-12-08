//! DJ アシスト (#280): 別の DJ ソフトで今かけている曲を受け取り、ライブラリの曲に特定して、
//! 次にかけられそうな曲を提案する。
//!
//! データの流れ:
//! 1. 取得元 → [`NowPlayingService::on_raw`] / [`NowPlayingService::set_manual`]
//!    - Icecast 受信 ([`icecast`]、Traktor / Mixxx の配信機能): artist / title だけ届く。
//!    - 手動 (ミニ画面でライブラリから選ぶ): どの DJ ソフトでも使える逃げ道。
//! 2. 突き合わせ ([`matching`]): artist / title → track_id の候補。複数なら UI で選び直せる
//!    ([`NowPlayingService::choose`]、選んだ結果はセッション中だけ覚える)。
//! 3. 状態が変わるたびに [`EVENT`] (`now-playing-changed`、中身は [`Snapshot`]) を全ウィンドウへ送る。
//! 4. 提案 ([`suggest`]) は UI が条件 (トグル) を付けて取りに来る。このセッションでもうかけた曲
//!    (履歴の track_id) は除く。
//!
//! 履歴はメモリだけ (アプリを閉じる / 「履歴をリセット」で消える)。

pub mod httpreq;
pub mod icecast;
pub mod matching;
pub mod ogg;
pub mod suggest;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use serde::Serialize;

use crate::db::Database;
use crate::library_match::MatchIndex;
use icecast::IcecastServer;
use ogg::TrackInfo;
use suggest::{SuggestOpts, SuggestResult, SuggestWeights, TrackBrief};

/// 状態が変わったときに送るイベント (中身は [`Snapshot`])。
pub const EVENT: &str = "now-playing-changed";
/// Icecast 受信の既定ポート。Icecast の既定 (8000) や whats-now-playing と衝突しにくい番号。
pub const DEFAULT_PORT: u16 = 8010;
/// 待ち受けるアドレス。DJ ソフトは同じ PC で動かす前提なのでループバックだけ。
pub const BIND_HOST: &str = "127.0.0.1";
const STATE_ENABLED: &str = "now_playing_icecast_enabled";
const STATE_PORT: &str = "now_playing_icecast_port";
/// 履歴の上限 (古いものから捨てる)。
const MAX_HISTORY: usize = 500;
/// Snapshot に載せる履歴の件数。
const SNAPSHOT_HISTORY: usize = 30;
/// 同じポートで待ち受けを作り直すとき、bind が「使用中」で失敗しても待ってやり直す上限。
const REBIND_WAIT: std::time::Duration = std::time::Duration::from_millis(1500);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Icecast,
    Manual,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum MatchState {
    /// 1 曲に特定できた。
    Matched,
    /// 候補が複数 / 確かでない (先頭の候補を仮に使う)。
    Ambiguous,
    /// ライブラリに無い。
    NotFound,
    /// ユーザーが選んだ (手動の取得元、候補からの選び直し、セッション中の記憶)。
    Chosen,
}

/// 今の曲 (と履歴の 1 件)。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NowPlaying {
    pub seq: u64,
    pub source: Source,
    /// 取得元の中の経路 ("ogg" / "updinfo")。
    pub via: Option<&'static str>,
    pub artist: String,
    pub title: String,
    /// 受け取った時刻 (Unix ミリ秒)。
    pub at: i64,
    pub match_state: MatchState,
    pub track_id: Option<i64>,
    pub track: Option<TrackBrief>,
    pub candidates: Vec<TrackBrief>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IcecastStatus {
    pub enabled: bool,
    pub port: u16,
    pub host: &'static str,
    pub running: bool,
    /// 接続中の配信元の数。
    pub sources: usize,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub current: Option<NowPlaying>,
    /// 新しい順 (今の曲を含む)。
    pub history: Vec<NowPlaying>,
    pub icecast: IcecastStatus,
}

/// DB とイベント送信の差し替え口 (アプリでは Tauri、テストでは一時 DB とチャンネル)。
pub trait Env: Send + Sync {
    fn open_db(&self) -> Result<Database, String>;
    fn emit(&self, snapshot: &Snapshot);
}

#[derive(Default)]
struct Inner {
    /// 古い順。末尾が今の曲。
    history: Vec<NowPlaying>,
    seq: u64,
    /// 直前に受け取った生の値 (同じ値の再送を無視する)。
    last_raw: Option<TrackInfo>,
    /// 「この artist/title はこの曲」(セッション中だけ)。
    choices: HashMap<String, i64>,
    server: Option<IcecastServer>,
    enabled: bool,
    port: u16,
    error: Option<String>,
}

#[derive(Clone)]
pub struct NowPlayingService {
    inner: Arc<Mutex<Inner>>,
    /// 待ち受けの作り直し (設定の保存 → 古いサーバーを止める → 新しく bind) を 1 つずつにする。
    /// 並べて走ると、後の bind が「使用中」で失敗して先に立った正常なサーバーを捨ててしまう。
    /// `inner` より先に取る (`inner` を握ったままこれを取らない)。
    apply: Arc<Mutex<()>>,
    env: Arc<dyn Env>,
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn brief(db: &Database, track_id: i64) -> Option<TrackBrief> {
    let t = db.get_track_by_track_id(track_id).ok()??;
    let a = db.get_analysis(track_id).ok().flatten();
    Some(TrackBrief::new(&t, a.as_ref()))
}

impl NowPlayingService {
    pub fn new(env: Arc<dyn Env>) -> NowPlayingService {
        NowPlayingService {
            inner: Arc::new(Mutex::new(Inner {
                port: DEFAULT_PORT,
                ..Default::default()
            })),
            apply: Arc::new(Mutex::new(())),
            env,
        }
    }

    fn lock_apply(&self) -> std::sync::MutexGuard<'_, ()> {
        self.apply.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn snapshot_of(inner: &Inner) -> Snapshot {
        Snapshot {
            current: inner.history.last().cloned(),
            history: inner
                .history
                .iter()
                .rev()
                .take(SNAPSHOT_HISTORY)
                .cloned()
                .collect(),
            icecast: IcecastStatus {
                enabled: inner.enabled,
                port: inner.port,
                host: BIND_HOST,
                running: inner.server.is_some(),
                sources: inner.server.as_ref().map_or(0, |s| s.source_count()),
                error: inner.error.clone(),
            },
        }
    }

    pub fn snapshot(&self) -> Snapshot {
        Self::snapshot_of(&self.lock())
    }

    fn emit_locked(&self, inner: &Inner) -> Snapshot {
        let snap = Self::snapshot_of(inner);
        self.env.emit(&snap);
        snap
    }

    fn push(&self, mut entry: NowPlaying) -> Snapshot {
        let mut inner = self.lock();
        inner.seq += 1;
        entry.seq = inner.seq;
        inner.history.push(entry);
        if inner.history.len() > MAX_HISTORY {
            let over = inner.history.len() - MAX_HISTORY;
            inner.history.drain(..over);
        }
        self.emit_locked(&inner)
    }

    /// 取得元から届いた artist / title。同じ値の再送は無視する。
    pub fn on_raw(&self, mut info: TrackInfo, source: Source, via: Option<&'static str>) {
        // ネットワークから来た値なので、履歴に積む前に長さを切り詰める。
        info.clamp();
        if info.is_empty() {
            return;
        }
        let choices = {
            let mut inner = self.lock();
            if inner.last_raw.as_ref() == Some(&info) {
                return;
            }
            inner.last_raw = Some(info.clone());
            inner.choices.clone()
        };
        let mut entry = NowPlaying {
            seq: 0,
            source,
            via,
            artist: info.artist.clone(),
            title: info.title.clone(),
            at: now_ms(),
            match_state: MatchState::NotFound,
            track_id: None,
            track: None,
            candidates: Vec::new(),
        };
        match self.env.open_db() {
            Ok(db) => {
                match db.library_match_rows() {
                    Ok(rows) => {
                        let index = MatchIndex::new(rows);
                        let r = matching::resolve(&index, &info.artist, &info.title);
                        entry.candidates = r.candidates.iter().filter_map(|&id| brief(&db, id)).collect();
                        let remembered = choices
                            .get(&matching::choice_key(&info.artist, &info.title))
                            .copied()
                            .and_then(|id| brief(&db, id));
                        if let Some(t) = remembered {
                            entry.match_state = MatchState::Chosen;
                            entry.track_id = Some(t.track_id);
                            entry.track = Some(t);
                        } else if let Some(first) = entry.candidates.first().cloned() {
                            entry.match_state = if r.confident {
                                MatchState::Matched
                            } else {
                                MatchState::Ambiguous
                            };
                            entry.track_id = Some(first.track_id);
                            entry.track = Some(first);
                        }
                    }
                    Err(e) => crate::logging::write_line("warn", &format!("now-playing: match failed: {e}")),
                }
            }
            Err(e) => crate::logging::write_line("warn", &format!("now-playing: open db failed: {e}")),
        }
        self.push(entry);
    }

    /// 手動で「今の曲」を選ぶ。今の曲と同じなら何もしない。
    pub fn set_manual(&self, track_id: i64) -> Result<Snapshot, String> {
        if self.lock().history.last().and_then(|c| c.track_id) == Some(track_id) {
            return Ok(self.snapshot());
        }
        let db = self.env.open_db()?;
        let t = brief(&db, track_id).ok_or_else(|| format!("曲が見つかりません: {track_id}"))?;
        // 手動の後に配信で同じ曲が再送されても、新しい曲として受け直せるようにする。
        self.lock().last_raw = None;
        Ok(self.push(NowPlaying {
            seq: 0,
            source: Source::Manual,
            via: None,
            artist: t.artist.clone().unwrap_or_default(),
            title: t.title.clone().unwrap_or_default(),
            at: now_ms(),
            match_state: MatchState::Chosen,
            track_id: Some(track_id),
            track: Some(t),
            candidates: Vec::new(),
        }))
    }

    /// 今の曲の特定を選び直す (候補からでもライブラリの任意の曲でもよい)。
    /// 取得元が手動でなければ「この artist/title はこの曲」としてセッション中覚える。
    pub fn choose(&self, track_id: i64) -> Result<Snapshot, String> {
        let db = self.env.open_db()?;
        let t = brief(&db, track_id).ok_or_else(|| format!("曲が見つかりません: {track_id}"))?;
        let mut inner = self.lock();
        let Some(cur) = inner.history.last_mut() else {
            return Err("今の曲がありません".into());
        };
        cur.match_state = MatchState::Chosen;
        cur.track_id = Some(track_id);
        cur.track = Some(t);
        let key = (cur.source != Source::Manual).then(|| matching::choice_key(&cur.artist, &cur.title));
        if let Some(k) = key {
            inner.choices.insert(k, track_id);
        }
        Ok(self.emit_locked(&inner))
    }

    /// 履歴 (このセッションでかけた曲) を消す。選び直しの記憶は残す。
    pub fn reset_session(&self) -> Snapshot {
        let mut inner = self.lock();
        inner.history.clear();
        inner.last_raw = None;
        self.emit_locked(&inner)
    }

    /// このセッションでかけた曲 (今の曲を含む)。
    #[cfg(test)]
    pub fn played(&self) -> HashSet<i64> {
        self.lock().history.iter().filter_map(|h| h.track_id).collect()
    }

    /// 今の曲の次にかけられそうな曲。今の曲が無い / ライブラリに無ければ空。
    pub fn suggestions(&self, opts: &SuggestOpts) -> Result<SuggestResult, String> {
        let (current, played) = {
            let inner = self.lock();
            (
                inner.history.last().and_then(|c| c.track_id),
                inner.history.iter().filter_map(|h| h.track_id).collect::<HashSet<i64>>(),
            )
        };
        let db = self.env.open_db()?;
        let weights = SuggestWeights::load(&db);
        let Some(base) = current else {
            return Ok(SuggestResult {
                base: None,
                base_unanalyzed: false,
                items: Vec::new(),
                weights,
            });
        };
        suggest::suggest(&db, base, &played, &weights, opts).map_err(|e| e.to_string())
    }

    /// Icecast 受信の設定を変える (保存して、待ち受けを作り直す)。
    pub fn configure_icecast(&self, enabled: bool, port: u16) -> Result<Snapshot, String> {
        if port == 0 {
            return Err("ポート番号が不正です".into());
        }
        // 保存と適用をまとめて直列にする (保存した設定と動いているサーバーが食い違わないように)。
        let _apply = self.lock_apply();
        let db = self.env.open_db()?;
        db.set_state(STATE_ENABLED, if enabled { "1" } else { "0" })
            .and_then(|_| db.set_state(STATE_PORT, &port.to_string()))
            .map_err(|e| e.to_string())?;
        Ok(self.apply_icecast_serialized(enabled, port))
    }

    /// 保存済みの設定で待ち受けを始める (起動時)。
    pub fn start_from_settings(&self) {
        let Ok(db) = self.env.open_db() else { return };
        let enabled = db.get_state(STATE_ENABLED).ok().flatten().as_deref() == Some("1");
        let port = db
            .get_state(STATE_PORT)
            .ok()
            .flatten()
            .and_then(|s| s.parse::<u16>().ok())
            .filter(|&p| p != 0)
            .unwrap_or(DEFAULT_PORT);
        self.apply_icecast(enabled, port);
    }

    fn apply_icecast(&self, enabled: bool, port: u16) -> Snapshot {
        let _apply = self.lock_apply();
        self.apply_icecast_serialized(enabled, port)
    }

    /// [`Self::apply`] を握った状態で呼ぶ。
    fn apply_icecast_serialized(&self, enabled: bool, port: u16) -> Snapshot {
        // 古いサーバーは状態のロックの外で止める (止まるまで最大 POLL 待つ)。
        let old = {
            let mut inner = self.lock();
            // 同じ設定でもう待ち受けているなら作り直さない (配信中の接続を切らない)。
            if enabled && inner.enabled && inner.port == port && inner.server.is_some() {
                return self.emit_locked(&inner);
            }
            inner.enabled = enabled;
            inner.port = port;
            inner.error = None;
            inner.server.take()
        };
        // 今まで使っていたポートを使い直すか (止めた直後は bind が「使用中」になることがある)。
        let reuses_port = old.as_ref().is_some_and(|s| s.local_addr().port() == port);
        if let Some(s) = old {
            s.stop();
        }
        let mut started = None;
        let mut error = None;
        if enabled {
            let this = self.clone();
            let on_track: icecast::OnTrack = Arc::new(move |info, via| {
                this.on_raw(info, Source::Icecast, Some(via));
            });
            let bind = format!("{BIND_HOST}:{port}");
            let deadline = std::time::Instant::now() + REBIND_WAIT;
            let res = loop {
                match IcecastServer::start(&bind, on_track.clone()) {
                    Err(e)
                        if reuses_port
                            && e.kind() == std::io::ErrorKind::AddrInUse
                            && std::time::Instant::now() < deadline =>
                    {
                        std::thread::sleep(std::time::Duration::from_millis(50));
                    }
                    res => break res,
                }
            };
            match res {
                Ok(s) => started = Some(s),
                Err(e) => {
                    crate::logging::write_line(
                        "warn",
                        &format!("now-playing: icecast bind {BIND_HOST}:{port} failed: {e}"),
                    );
                    error = Some(format!("ポート {port} で待ち受けできません: {e}"));
                }
            }
        }
        let (snap, prev) = {
            let mut inner = self.lock();
            let prev = std::mem::replace(&mut inner.server, started);
            inner.error = error;
            (self.emit_locked(&inner), prev)
        };
        // 直列化しているので普通は None。残っていても、止める (スレッドの join) のは状態のロックの外で。
        drop(prev);
        snap
    }

    /// 実際に待ち受けているアドレス (テスト用)。
    #[cfg(test)]
    fn icecast_addr(&self) -> Option<std::net::SocketAddr> {
        self.lock().server.as_ref().map(|s| s.local_addr())
    }

    /// 終了時に待ち受けを止める。
    pub fn shutdown(&self) {
        let _apply = self.lock_apply();
        let old = self.lock().server.take();
        if let Some(s) = old {
            s.stop();
        }
    }
}

/// アプリ用の [`Env`]。AppHandle ではなく [`crate::app_ctx::AppCtx`] から DB を開き、
/// イベントは `EventSink` へ送る (デスクトップでは従来どおり WebView に届き、
/// `GET /api/events` の購読者にも流れる。ヘッドレスでも同じ Env で動く、#88)。
pub struct AppEnv(pub crate::app_ctx::AppCtx);

impl Env for AppEnv {
    fn open_db(&self) -> Result<Database, String> {
        // `commands::library::open_db` と同じエラーメッセージにそろえる。
        Database::open(&self.0.app_data_dir).map_err(|e| format!("Failed to open database: {}", e))
    }
    fn emit(&self, snapshot: &Snapshot) {
        self.0.events.emit(EVENT, snapshot);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::sync::mpsc::{channel, Receiver, Sender};
    use std::time::Duration;

    struct TestEnv {
        dir: tempfile::TempDir,
        tx: Mutex<Sender<Snapshot>>,
    }

    impl Env for TestEnv {
        fn open_db(&self) -> Result<Database, String> {
            Database::open(self.dir.path()).map_err(|e| e.to_string())
        }
        fn emit(&self, s: &Snapshot) {
            let _ = self.tx.lock().unwrap().send(s.clone());
        }
    }

    fn seed(db: &Database, id: i64, name: &str, artist: &str, vector: &str, bpm: f64, key: &str) {
        let pid = format!("{id:016X}");
        db.conn
            .execute(
                "INSERT INTO tracks (track_id, persistent_id, name, artist, file_exists) VALUES (?1, ?2, ?3, ?4, 1)",
                rusqlite::params![id, pid, name, artist],
            )
            .unwrap();
        db.conn
            .execute(
                "INSERT INTO track_analysis
                    (persistent_id, track_id, version, analyzed_at, bpm, key_camelot, key_name,
                     energy, loudness_lufs, replaygain_db, vector, peaks)
                 VALUES (?1, ?2, 2, '2026-01-01T00:00:00Z', ?3, ?4, NULL, 0.5, NULL, NULL, ?5, '[]')",
                rusqlite::params![pid, id, bpm, key, vector],
            )
            .unwrap();
    }

    fn service() -> (NowPlayingService, Receiver<Snapshot>, Arc<TestEnv>) {
        let (tx, rx) = channel();
        let env = Arc::new(TestEnv {
            dir: tempfile::tempdir().unwrap(),
            tx: Mutex::new(tx),
        });
        let db = env.open_db().unwrap();
        // ogg のテストデータ (testdata/chained.ogg) の 2 曲と、提案用の曲。
        seed(&db, 1, "テスト曲 One", "Karanabe", "[0.0, 0.0]", 120.0, "8A");
        seed(&db, 2, "Second Song", "Other Artist", "[0.1, 0.0]", 121.0, "8A");
        seed(&db, 3, "Near", "X", "[0.2, 0.0]", 122.0, "9A");
        seed(&db, 4, "Far", "Y", "[0.9, 0.9]", 140.0, "3B");
        seed(&db, 5, "Dup", "Z", "[0.5, 0.5]", 120.0, "8A");
        seed(&db, 6, "Dup", "Z", "[0.5, 0.6]", 120.0, "8A");
        (NowPlayingService::new(env.clone()), rx, env)
    }

    fn info(artist: &str, title: &str) -> TrackInfo {
        TrackInfo {
            artist: artist.into(),
            title: title.into(),
            ..Default::default()
        }
    }

    fn ids(r: &SuggestResult) -> Vec<i64> {
        r.items.iter().map(|s| s.track.track_id).collect()
    }

    #[test]
    fn raw_match_history_and_exclusion() {
        let (svc, rx, _env) = service();
        svc.on_raw(info("Karanabe", "テスト曲 One"), Source::Icecast, Some("ogg"));
        let s = rx.recv().unwrap();
        let cur = s.current.unwrap();
        assert_eq!(cur.match_state, MatchState::Matched);
        assert_eq!(cur.track_id, Some(1));
        // 同じ値の再送は無視。
        svc.on_raw(info("Karanabe", "テスト曲 One"), Source::Icecast, Some("ogg"));
        assert!(rx.try_recv().is_err());
        let r = svc.suggestions(&SuggestOpts::default()).unwrap();
        assert_eq!(ids(&r), vec![2, 3, 5, 6, 4]);
        svc.on_raw(info("Other Artist", "Second Song"), Source::Icecast, Some("ogg"));
        let s = rx.recv().unwrap();
        assert_eq!(s.history.len(), 2);
        // もうかけた曲 (1) と今の曲 (2) は出ない。
        let r = svc.suggestions(&SuggestOpts::default()).unwrap();
        assert_eq!(ids(&r), vec![3, 5, 6, 4]);
        assert_eq!(svc.played(), [1, 2].into_iter().collect());
        svc.reset_session();
        assert!(rx.recv().unwrap().current.is_none());
    }

    #[test]
    fn ambiguous_choose_and_remember() {
        let (svc, rx, _env) = service();
        svc.on_raw(info("Z", "Dup"), Source::Icecast, None);
        let cur = rx.recv().unwrap().current.unwrap();
        assert_eq!(cur.match_state, MatchState::Ambiguous);
        assert_eq!(cur.candidates.len(), 2);
        assert_eq!(cur.track_id, Some(5));
        let s = svc.choose(6).unwrap();
        rx.recv().unwrap();
        assert_eq!(s.current.as_ref().unwrap().track_id, Some(6));
        assert_eq!(s.current.unwrap().match_state, MatchState::Chosen);
        // 別の曲を挟んで同じ artist/title が来たら、選んだ曲を使う。
        svc.on_raw(info("X", "Near"), Source::Icecast, None);
        rx.recv().unwrap();
        svc.on_raw(info("Z", "Dup"), Source::Icecast, None);
        let cur = rx.recv().unwrap().current.unwrap();
        assert_eq!(cur.track_id, Some(6));
        assert_eq!(cur.match_state, MatchState::Chosen);
    }

    #[test]
    fn not_found_and_manual() {
        let (svc, rx, _env) = service();
        svc.on_raw(info("Nobody", "Unknown Song"), Source::Icecast, None);
        let cur = rx.recv().unwrap().current.unwrap();
        assert_eq!(cur.match_state, MatchState::NotFound);
        assert!(svc.suggestions(&SuggestOpts::default()).unwrap().items.is_empty());
        let s = svc.set_manual(3).unwrap();
        rx.recv().unwrap();
        let cur = s.current.unwrap();
        assert_eq!(cur.source, Source::Manual);
        assert_eq!(cur.title, "Near");
        assert!(svc.set_manual(999).is_err());
    }

    /// オン/オフを並べて適用しても (毎回本当に作り直す)、設定と待ち受けの状態が食い違わない。
    #[test]
    fn concurrent_apply_stays_consistent() {
        let (svc, _rx, _env) = service();
        for _ in 0..5 {
            // ポート 0 = 毎回 OS が空きポートを選ぶ (他のテストとポートを取り合わない)。
            let threads: Vec<_> = (0..8)
                .map(|i| {
                    let svc = svc.clone();
                    std::thread::spawn(move || svc.apply_icecast(i % 2 == 0, 0))
                })
                .collect();
            for t in threads {
                t.join().unwrap();
            }
            let s = svc.snapshot();
            assert_eq!(s.icecast.running, s.icecast.enabled, "{:?}", s.icecast.error);
            assert!(s.icecast.error.is_none(), "{:?}", s.icecast.error);
            let s = svc.apply_icecast(true, 0);
            assert!(s.icecast.running, "{:?}", s.icecast.error);
        }
        svc.shutdown();
        assert!(!svc.snapshot().icecast.running);
    }

    /// 同じ設定の適用は作り直さない (配信中の接続を切らない)。設定が変われば、同じポートでも作り直せる。
    #[test]
    fn reapply_keeps_server_and_restart_reuses_port() {
        let (svc, _rx, _env) = service();
        svc.apply_icecast(true, 0);
        let addr = svc.icecast_addr().unwrap();
        let mut c = std::net::TcpStream::connect(addr).unwrap();
        c.write_all(b"SOURCE /live HTTP/1.0\r\n\r\n").unwrap();
        // 応答ヘッダ (空行まで) を読み切る。
        let mut resp = Vec::new();
        let mut one = [0u8; 1];
        while !resp.ends_with(b"\r\n\r\n") {
            c.read_exact(&mut one).unwrap();
            resp.push(one[0]);
        }
        assert!(resp.starts_with(b"HTTP/1.0 200"));
        // 同じ設定: 同じサーバーのまま、配信の接続も生きている。
        let s = svc.apply_icecast(true, 0);
        assert!(s.icecast.running);
        assert_eq!(svc.icecast_addr().unwrap(), addr);
        c.set_read_timeout(Some(Duration::from_millis(600))).unwrap();
        let r = c.read(&mut one);
        assert!(
            matches!(&r, Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut)),
            "source connection was closed: {r:?}"
        );
        // 設定が変わる (0 → 実際のポート番号): 止めて、同じポートで待ち受け直す。
        let s = svc.apply_icecast(true, addr.port());
        assert!(s.icecast.running, "{:?}", s.icecast.error);
        assert_eq!(svc.icecast_addr().unwrap(), addr);
        // 古いサーバーの接続は閉じられる。
        c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let r = c.read(&mut one);
        assert!(
            !matches!(&r, Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut)),
            "old source connection still open: {r:?}"
        );
        svc.shutdown();
    }

    /// ネットワークから来た長すぎる値は切り詰める。提案の件数は頭打ち (桁あふれしない)。
    #[test]
    fn long_fields_are_clamped_and_limit_is_bounded() {
        let (svc, rx, _env) = service();
        svc.on_raw(info(&"a".repeat(100_000), &"t".repeat(100_000)), Source::Icecast, None);
        let cur = rx.recv().unwrap().current.unwrap();
        assert_eq!(cur.artist.len(), ogg::MAX_FIELD_CHARS);
        assert_eq!(cur.title.len(), ogg::MAX_FIELD_CHARS);
        svc.set_manual(1).unwrap();
        let opts = SuggestOpts {
            limit: usize::MAX,
            ..Default::default()
        };
        assert_eq!(ids(&svc.suggestions(&opts).unwrap()), vec![2, 3, 5, 6, 4]);
    }

    /// 結合テスト: Icecast の SOURCE 接続に Ogg Vorbis (コメント付き) を流すと、
    /// `now-playing-changed` 相当の通知が届き、ライブラリの曲に特定される。
    #[test]
    fn icecast_stream_end_to_end() {
        let (svc, rx, _env) = service();
        // ポート 0 = 空きポート (保存はせず直接適用)。
        let s = svc.apply_icecast(true, 0);
        assert!(s.icecast.running, "{:?}", s.icecast.error);
        rx.recv().unwrap();
        let addr = svc.icecast_addr().unwrap();
        let data = std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/now_playing/testdata/chained.ogg"),
        )
        .unwrap();
        let mut c = std::net::TcpStream::connect(addr).unwrap();
        c.write_all(b"SOURCE /live HTTP/1.0\r\nAuthorization: Basic c291cmNlOmhhY2ttZQ==\r\nContent-Type: application/ogg\r\n\r\n")
            .unwrap();
        let mut resp = [0u8; 12];
        c.read_exact(&mut resp).unwrap();
        assert_eq!(&resp, b"HTTP/1.0 200");
        c.write_all(&data).unwrap();
        let a = rx.recv_timeout(Duration::from_secs(5)).unwrap().current.unwrap();
        let b = rx.recv_timeout(Duration::from_secs(5)).unwrap().current.unwrap();
        assert_eq!((a.source, a.via, a.track_id), (Source::Icecast, Some("ogg"), Some(1)));
        assert_eq!((b.artist.as_str(), b.title.as_str(), b.track_id), ("Other Artist", "Second Song", Some(2)));
        drop(c);
        let s = svc.apply_icecast(false, 0);
        assert!(!s.icecast.running);
    }

    /// ffmpeg の icecast 出力 (本物の Ogg Vorbis エンコーダ) で確かめる。ffmpeg が要るので手動で実行する:
    /// `cargo test now_playing::tests::ffmpeg_icecast -- --ignored`
    #[test]
    #[ignore]
    fn ffmpeg_icecast() {
        let (svc, rx, _env) = service();
        svc.apply_icecast(true, 0);
        rx.recv().unwrap();
        let port = svc.icecast_addr().unwrap().port();
        let status = std::process::Command::new("ffmpeg")
            .args([
                "-hide_banner", "-loglevel", "error", "-re", "-f", "lavfi", "-i", "sine=frequency=440:duration=2",
                "-c:a", "libvorbis", "-metadata", "artist=Other Artist", "-metadata", "title=Second Song",
                "-content_type", "application/ogg", "-f", "ogg",
            ])
            .arg(format!("icecast://source:hackme@127.0.0.1:{port}/live"))
            .status()
            .expect("ffmpeg");
        assert!(status.success());
        let cur = rx.recv_timeout(Duration::from_secs(10)).unwrap().current.unwrap();
        assert_eq!((cur.title.as_str(), cur.track_id), ("Second Song", Some(2)));
    }
}

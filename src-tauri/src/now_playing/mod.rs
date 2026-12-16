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
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::db::{Database, LibraryVersion};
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
    /// 照合用の索引 ([`Self::match_index`])。ライブラリが書き換わるまで (最長 `index_max_age`) 使い回す。
    index: Arc<Mutex<Option<CachedIndex>>>,
    /// 索引の寿命。別プロセスの書き込みを見落としうる時間の上限 ([`Database::library_revalidate`])。
    index_max_age: Duration,
    /// テスト用: 索引を作った回数。
    #[cfg(test)]
    index_builds: Arc<std::sync::atomic::AtomicUsize>,
}

/// 使い回している照合用の索引。
struct CachedIndex {
    version: LibraryVersion,
    built_at: Instant,
    index: Arc<MatchIndex>,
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
            index: Arc::new(Mutex::new(None)),
            index_max_age: Database::LIBRARY_CACHE_TTL,
            #[cfg(test)]
            index_builds: Default::default(),
        }
    }

    /// 照合用の索引。ライブラリ (一覧に関係するテーブル) が書き換わるまで使い回し、
    /// 書き換わっていたら作り直す (#297)。曲が変わるたびに全曲を読んで正規化し直さない。
    /// 書き換わったかの判定は一覧の ID 列キャッシュと同じ ([`Database::library_revalidate`])。
    /// 別プロセスの書き込みは見落とすことがあるので、`index_max_age` (一覧のキャッシュと同じ 60 秒) を
    /// 過ぎたら作り直す。作り直しは 1 つずつ (同時に曲が届いても索引を二重に作らない)。
    fn match_index(&self, db: &Database) -> rusqlite::Result<Arc<MatchIndex>> {
        let mut slot = self.index.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(cached) = slot.as_mut() {
            if cached.built_at.elapsed() < self.index_max_age {
                if let Some(version) = db.library_revalidate(&cached.version) {
                    // 今の時点に付け替える (次の確認では、ここから先の書き込みだけを見る)。
                    cached.version = version;
                    return Ok(cached.index.clone());
                }
            }
        }
        // 古い索引を先に手放す (作り直しのあいだ 2 つ分のメモリを持たない)。
        // ほかで使っている途中のものは、その呼び出しが終われば消える。
        *slot = None;
        let before = db.library_version();
        let built_at = Instant::now();
        let mut rows = db.library_match_rows()?;
        // 曲名・アーティストの照合ではファイルの場所を使わないので持たない。
        for r in &mut rows {
            r.location_path = None;
        }
        let index = Arc::new(MatchIndex::new(rows));
        #[cfg(test)]
        self.index_builds
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        // 作っている途中に書き込みが入っていたら覚えない (次の曲で作り直す)。
        *slot = db
            .library_version_settled(before)
            .map(|version| CachedIndex {
                version,
                built_at,
                index: index.clone(),
            });
        Ok(index)
    }

    /// 使い回している照合用の索引を捨てる (受信を止めたとき・セッションを消したとき・終了時)。
    fn drop_match_index(&self) {
        *self.index.lock().unwrap_or_else(|e| e.into_inner()) = None;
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
            Ok(db) => match self.match_index(&db) {
                Ok(index) => {
                    let r = matching::resolve(&index, &info.artist, &info.title);
                    entry.candidates = r
                        .candidates
                        .iter()
                        .filter_map(|&id| brief(&db, id))
                        .collect();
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
                Err(e) => {
                    crate::logging::write_line("warn", &format!("now-playing: match failed: {e}"))
                }
            },
            Err(e) => {
                crate::logging::write_line("warn", &format!("now-playing: open db failed: {e}"))
            }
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
        let key =
            (cur.source != Source::Manual).then(|| matching::choice_key(&cur.artist, &cur.title));
        if let Some(k) = key {
            inner.choices.insert(k, track_id);
        }
        Ok(self.emit_locked(&inner))
    }

    /// 履歴 (このセッションでかけた曲) を消す。選び直しの記憶は残す。
    pub fn reset_session(&self) -> Snapshot {
        self.drop_match_index();
        let mut inner = self.lock();
        inner.history.clear();
        inner.last_raw = None;
        self.emit_locked(&inner)
    }

    /// このセッションでかけた曲 (今の曲を含む)。
    #[cfg(test)]
    pub fn played(&self) -> HashSet<i64> {
        self.lock()
            .history
            .iter()
            .filter_map(|h| h.track_id)
            .collect()
    }

    /// 今の曲の次にかけられそうな曲。今の曲が無い / ライブラリに無ければ空。
    pub fn suggestions(&self, opts: &SuggestOpts) -> Result<SuggestResult, String> {
        let (current, played) = {
            let inner = self.lock();
            (
                inner.history.last().and_then(|c| c.track_id),
                inner
                    .history
                    .iter()
                    .filter_map(|h| h.track_id)
                    .collect::<HashSet<i64>>(),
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
        if !enabled {
            self.drop_match_index();
        }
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
        self.drop_match_index();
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
        seed(
            &db,
            1,
            "テスト曲 One",
            "Karanabe",
            "[0.0, 0.0]",
            120.0,
            "8A",
        );
        seed(
            &db,
            2,
            "Second Song",
            "Other Artist",
            "[0.1, 0.0]",
            121.0,
            "8A",
        );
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
        svc.on_raw(
            info("Karanabe", "テスト曲 One"),
            Source::Icecast,
            Some("ogg"),
        );
        let s = rx.recv().unwrap();
        let cur = s.current.unwrap();
        assert_eq!(cur.match_state, MatchState::Matched);
        assert_eq!(cur.track_id, Some(1));
        // 同じ値の再送は無視。
        svc.on_raw(
            info("Karanabe", "テスト曲 One"),
            Source::Icecast,
            Some("ogg"),
        );
        assert!(rx.try_recv().is_err());
        let r = svc.suggestions(&SuggestOpts::default()).unwrap();
        assert_eq!(ids(&r), vec![2, 3, 5, 6, 4]);
        svc.on_raw(
            info("Other Artist", "Second Song"),
            Source::Icecast,
            Some("ogg"),
        );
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
        assert!(svc
            .suggestions(&SuggestOpts::default())
            .unwrap()
            .items
            .is_empty());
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
            assert_eq!(
                s.icecast.running, s.icecast.enabled,
                "{:?}",
                s.icecast.error
            );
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
        c.set_read_timeout(Some(Duration::from_millis(600)))
            .unwrap();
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
        svc.on_raw(
            info(&"a".repeat(100_000), &"t".repeat(100_000)),
            Source::Icecast,
            None,
        );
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
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("src/now_playing/testdata/chained.ogg"),
        )
        .unwrap();
        let mut c = std::net::TcpStream::connect(addr).unwrap();
        c.write_all(b"SOURCE /live HTTP/1.0\r\nAuthorization: Basic c291cmNlOmhhY2ttZQ==\r\nContent-Type: application/ogg\r\n\r\n")
            .unwrap();
        let mut resp = [0u8; 12];
        c.read_exact(&mut resp).unwrap();
        assert_eq!(&resp, b"HTTP/1.0 200");
        c.write_all(&data).unwrap();
        let a = rx
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .current
            .unwrap();
        let b = rx
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .current
            .unwrap();
        assert_eq!(
            (a.source, a.via, a.track_id),
            (Source::Icecast, Some("ogg"), Some(1))
        );
        assert_eq!(
            (b.artist.as_str(), b.title.as_str(), b.track_id),
            ("Other Artist", "Second Song", Some(2))
        );
        drop(c);
        let s = svc.apply_icecast(false, 0);
        assert!(!s.icecast.running);
    }

    fn builds(svc: &NowPlayingService) -> usize {
        svc.index_builds.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// #297: 照合用の索引は曲が変わるたびに作り直さず使い回す。ライブラリに関係しない書き込み
    /// (設定の保存など) でも作り直さない。そのあと別プロセスが曲名を変えたら、次の曲で作り直す。
    /// 照合結果は、毎回ライブラリから作った索引で引いたものと同じ。
    #[test]
    fn match_index_is_reused_across_track_changes() {
        use suggest::reference::{seed_library, Rng};
        let (svc, rx, env) = service();
        let db = env.open_db().unwrap();
        // service() の 6 曲と重ならないよう 1001 番から。
        seed_library(&db, 1001, 2000, 7);
        // ライブラリに関係するコミットの直後 (list_cache の SETTLE = 250ms 以内) に作った索引は「確定前」で、
        // そのあと何かコミットされると (関係しない書き込みでも) 安全側に作り直す。ここでは確定してから始める。
        std::thread::sleep(std::time::Duration::from_millis(300));
        // 合成ライブラリの曲名と同じ形の曲名 (一致する曲がある・ない・括弧違い) とアーティストを混ぜる。
        let mut rng = Rng(99);
        let mut queries: Vec<(String, String)> = (0..60)
            .map(|i| {
                let n = 100 + rng.below(2000) as i64;
                let title = match i % 3 {
                    0 => format!("Track {} (Mix {})", (n * 7919) % 2000, n % 7),
                    1 => format!("Track {}", (n * 7919) % 2000),
                    _ => format!("Nope {n}"),
                };
                (format!("Artist {}", rng.below(400)), title)
            })
            .collect();
        queries.push(("Z".into(), "Dup".into()));
        queries.push(("Karanabe".into(), "テスト曲 One".into()));
        for (i, (artist, title)) in queries.iter().enumerate() {
            if i == 20 {
                // ライブラリに関係しない書き込み。
                db.set_state(STATE_PORT, "8011").unwrap();
            }
            if i == 30 {
                // 別プロセス (見張りの無いコネクション) が、この曲名に変える。i == 20 の書き込みは
                // その後の照合で確認済み (付け替え済み) なので、すぐ気づいて作り直す。
                let other = rusqlite::Connection::open(env.dir.path().join("library.db")).unwrap();
                other
                    .execute(
                        "UPDATE tracks SET name = ?1, artist = ?2 WHERE track_id = 1001",
                        [title, artist],
                    )
                    .unwrap();
                assert_eq!(builds(&svc), 1);
            }
            svc.on_raw(info(artist, title), Source::Icecast, None);
            let cur = rx.recv().unwrap().current.unwrap();
            let fresh = MatchIndex::new(db.library_match_rows().unwrap());
            let want = matching::resolve(&fresh, artist, title);
            let got: Vec<i64> = cur.candidates.iter().map(|c| c.track_id).collect();
            assert_eq!(got, want.candidates, "{artist} / {title}");
            assert_eq!(cur.track_id, want.candidates.first().copied());
            let state = match (want.candidates.is_empty(), want.confident) {
                (true, _) => MatchState::NotFound,
                (false, true) => MatchState::Matched,
                (false, false) => MatchState::Ambiguous,
            };
            assert_eq!(cur.match_state, state, "{artist} / {title}");
            if i == 30 {
                assert!(got.contains(&1001), "{got:?}");
            }
        }
        assert_eq!(builds(&svc), 2);
    }

    /// #297: 別プロセスの書き込みに気づける範囲。
    /// - このプロセスの (ライブラリに関係しない) コミットを照合で確認したあとなら、次の曲ですぐ作り直す。
    /// - 確認と確認のあいだに、関係しないコミットと別プロセスの書き込みが両方入ると見落とすが、
    ///   索引の寿命 (本番は 60 秒) を過ぎたら作り直す。
    #[test]
    fn match_index_external_write_is_noticed_within_max_age() {
        let (mut svc, rx, env) = service();
        svc.index_max_age = Duration::from_secs(2);
        // service() の書き込みが確定してから (確定前に作った索引は別の規則で作り直すので)。
        std::thread::sleep(Duration::from_millis(300));
        let play = |artist: &str, title: &str| {
            svc.on_raw(info(artist, title), Source::Icecast, None);
            let cur = rx.recv().unwrap().current.unwrap();
            (cur.match_state, cur.track_id)
        };
        assert_eq!(play("X", "Near"), (MatchState::Matched, Some(3)));
        let db = env.open_db().unwrap();
        let other = rusqlite::Connection::open(env.dir.path().join("library.db")).unwrap();

        // 関係しないコミット → 照合 (付け替え) → 別プロセスの書き込み: すぐ気づく。
        db.set_state(STATE_PORT, "8011").unwrap();
        assert_eq!(play("Y", "Far"), (MatchState::Matched, Some(4)));
        other
            .execute(
                "UPDATE tracks SET name = 'Renamed Near' WHERE track_id = 3",
                [],
            )
            .unwrap();
        assert_eq!(play("X", "Renamed Near"), (MatchState::Matched, Some(3)));
        assert_eq!(builds(&svc), 2);

        // 関係しないコミットと別プロセスの書き込みが、確認のあいだに両方入る: その場では見落とす。
        db.set_state(STATE_PORT, "8012").unwrap();
        other
            .execute(
                "UPDATE tracks SET name = 'Renamed Far' WHERE track_id = 4",
                [],
            )
            .unwrap();
        assert_eq!(play("Y", "Renamed Far").0, MatchState::NotFound);
        assert_eq!(builds(&svc), 2);
        // 寿命を過ぎたら作り直して気づく。
        std::thread::sleep(Duration::from_millis(2100));
        assert_eq!(play("X", "Renamed Near"), (MatchState::Matched, Some(3)));
        assert_eq!(play("Y", "Renamed Far"), (MatchState::Matched, Some(4)));
        assert_eq!(builds(&svc), 3);
    }

    /// 受信を止めたとき・セッションを消したとき・終了時に、使い回している索引を手放す。
    #[test]
    fn match_index_is_dropped_when_not_needed() {
        let (svc, rx, _env) = service();
        let has_index = |svc: &NowPlayingService| svc.index.lock().unwrap().is_some();
        std::thread::sleep(Duration::from_millis(300));
        let play = |artist: &str, title: &str| {
            svc.on_raw(info(artist, title), Source::Icecast, None);
            rx.recv().unwrap();
        };
        play("X", "Near");
        assert!(has_index(&svc));
        svc.reset_session();
        assert!(!has_index(&svc));
        play("X", "Near");
        assert!(has_index(&svc));
        svc.configure_icecast(false, 8011).unwrap();
        assert!(!has_index(&svc));
        play("Y", "Far");
        assert!(has_index(&svc));
        svc.shutdown();
        assert!(!has_index(&svc));
    }

    /// #297: ライブラリが書き換わったら (このアプリの書き込みでも、別プロセスの書き込みでも)、
    /// 次の曲で索引を作り直し、新しい曲・変わった曲名で照合できる。
    #[test]
    fn match_index_rebuilt_after_library_change() {
        let (svc, rx, env) = service();
        svc.on_raw(info("New Artist", "New Song"), Source::Icecast, None);
        assert_eq!(
            rx.recv().unwrap().current.unwrap().match_state,
            MatchState::NotFound
        );
        svc.on_raw(info("X", "Near"), Source::Icecast, None);
        assert_eq!(rx.recv().unwrap().current.unwrap().track_id, Some(3));
        assert_eq!(builds(&svc), 1);

        // このアプリ (別のコネクション) が曲を追加する。
        let db = env.open_db().unwrap();
        seed(&db, 7, "New Song", "New Artist", "[0.3, 0.0]", 123.0, "8A");
        svc.on_raw(info("New Artist", "New Song"), Source::Icecast, None);
        let cur = rx.recv().unwrap().current.unwrap();
        assert_eq!(
            (cur.match_state, cur.track_id),
            (MatchState::Matched, Some(7))
        );
        assert_eq!(builds(&svc), 2);
        svc.on_raw(info("X", "Near"), Source::Icecast, None);
        rx.recv().unwrap();
        assert_eq!(builds(&svc), 2);

        // 別プロセス (このアプリの書き込みの見張りを通らないコネクション) が曲名を変える。
        let other = rusqlite::Connection::open(env.dir.path().join("library.db")).unwrap();
        other
            .execute(
                "UPDATE tracks SET name = 'Renamed Song' WHERE track_id = 7",
                [],
            )
            .unwrap();
        svc.on_raw(info("New Artist", "Renamed Song"), Source::Icecast, None);
        let cur = rx.recv().unwrap().current.unwrap();
        assert_eq!(
            (cur.match_state, cur.track_id),
            (MatchState::Matched, Some(7))
        );
        assert_eq!(builds(&svc), 3);
    }

    /// #297 の計測: 4 万曲の合成ライブラリで、曲が変わったときの照合と提案の時間を前の実装と比べる。
    /// `cargo test --release --lib now_playing::tests::now_playing_bench -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn now_playing_bench() {
        use std::time::Instant;
        use suggest::reference::{seed_library, suggest_old};
        const N: i64 = 40_000;
        let (svc, rx, env) = service();
        let db = env.open_db().unwrap();
        let t = Instant::now();
        seed_library(&db, 1001, N, 297); // service() の 6 曲と重ならないよう 1001 番から。
        println!(
            "seed {N} tracks: {:.0} ms",
            t.elapsed().as_secs_f64() * 1000.0
        );
        let time = |label: &str, runs: usize, f: &mut dyn FnMut(usize)| {
            let mut v = Vec::with_capacity(runs);
            for i in 0..runs {
                let t = Instant::now();
                f(i);
                v.push(t.elapsed().as_secs_f64() * 1000.0);
            }
            v.sort_by(|a, b| a.total_cmp(b));
            println!(
                "{label}: median {:.2} ms, min {:.2} ms ({runs} runs)",
                v[runs / 2],
                v[0]
            );
        };
        let title = |i: usize| format!("Track {} (Mix {})", (i as i64 * 7919) % N, i % 7);

        // 前: 曲が変わるたびに DB を開き、全曲を読んで索引を作る。
        time(
            "match/old (open + rows + MatchIndex::new + resolve)",
            10,
            &mut |i| {
                let db = env.open_db().unwrap();
                let index = MatchIndex::new(db.library_match_rows().unwrap());
                std::hint::black_box(matching::resolve(&index, "Artist 1", &title(i)));
            },
        );
        time("  of which open_db", 10, &mut |_| {
            std::hint::black_box(env.open_db().unwrap());
        });
        time("  of which library_match_rows", 10, &mut |_| {
            std::hint::black_box(db.library_match_rows().unwrap());
        });
        // 今: 最初の 1 回だけ索引を作り、あとは使い回す (on_raw 全体: 照合 + 候補の要約 + 通知)。
        time("match/new on_raw, first (builds index)", 1, &mut |i| {
            svc.on_raw(info("Artist 1", &title(1000 + i)), Source::Icecast, None);
            rx.recv().unwrap();
        });
        time("match/new on_raw, next track changes", 30, &mut |i| {
            svc.on_raw(info("Artist 1", &title(2000 + i)), Source::Icecast, None);
            rx.recv().unwrap();
        });
        assert_eq!(builds(&svc), 1);

        let exclude: HashSet<i64> = (1100..1130).collect();
        let w = SuggestWeights {
            key: 0.5,
            same_artist: 0.3,
            same_genre: 0.3,
            ..Default::default()
        };
        time(
            "  get_all_analysis (both, unchanged by #297)",
            5,
            &mut |_| {
                std::hint::black_box(db.get_all_analysis().unwrap());
            },
        );
        for limit in [8usize, 200] {
            let o = SuggestOpts {
                limit,
                ..Default::default()
            };
            assert_eq!(
                suggest::suggest(&db, 1042, &exclude, &w, &o).unwrap(),
                suggest_old(&db, 1042, &exclude, &w, &o).unwrap()
            );
            time(&format!("suggest/old limit={limit}"), 5, &mut |_| {
                std::hint::black_box(suggest_old(&db, 1042, &exclude, &w, &o).unwrap());
            });
            time(&format!("suggest/new limit={limit}"), 5, &mut |_| {
                std::hint::black_box(suggest::suggest(&db, 1042, &exclude, &w, &o).unwrap());
            });
        }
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
                "-hide_banner",
                "-loglevel",
                "error",
                "-re",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=2",
                "-c:a",
                "libvorbis",
                "-metadata",
                "artist=Other Artist",
                "-metadata",
                "title=Second Song",
                "-content_type",
                "application/ogg",
                "-f",
                "ogg",
            ])
            .arg(format!("icecast://source:hackme@127.0.0.1:{port}/live"))
            .status()
            .expect("ffmpeg");
        assert!(status.success());
        let cur = rx
            .recv_timeout(Duration::from_secs(10))
            .unwrap()
            .current
            .unwrap();
        assert_eq!((cur.title.as_str(), cur.track_id), ("Second Song", Some(2)));
    }
}

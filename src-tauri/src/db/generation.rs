//! 読み出し結果のプロセス内キャッシュを安全に無効化するための「世代カウンタ」(#213)。
//!
//! 各コマンドは都度 `Database::open` で別コネクションを開き、書き込み経路も
//! (解析ワーカ / LAN API の生 SQL / 同期 / 削除 / インポート…) 多岐に渡る。
//! Rust 側の書き込み関数ごとにカウンタを進める方式だと、1 経路の付け忘れが
//! 「古い結果を返し続ける」バグになる。そこで SQLite のトリガで
//! `cache_generation` テーブルの値を進め、**どの経路・どのコネクション (別プロセスを含む)
//! からの書き込みでも** 必ず世代が変わるようにする。キャッシュ側は読み出し前に 1 行引いて
//! 世代を比べるだけ。
//!
//! - `analysis`: 解析ベクトルの母集合 (`get_all_analysis` の結果) に効く変更。
//!   track_analysis の INSERT / DELETE と、結果に出る列の値が変わる UPDATE + tracks の
//!   INSERT / DELETE + tracks の track_id / key_camelot_user / key_camelot_file の値の変更
//!   (実効キーと track_id の結合に効く)。同じ値を書き直すだけの UPDATE や、再生回数・レーティングなど
//!   それ以外の tracks の更新では進めない ([`install`] の WHEN 句)。
//! - `uid`: DB ファイルごとの乱数 ID (作成時に 1 回だけ決める)。同じパスのファイルが
//!   別の DB に差し替わった場合の保険。
//!
//! バックアップからの復元ではファイルごと差し替わり、復元後の DB の世代値と uid が
//! キャッシュ時と一致しうる (同じ DB のバックアップ → 書き込みで世代が進む → 復元で戻る)。
//! そのためプロセス内エポック ([`bump_epoch`]) もキーに含める (`db::forget_migrated` から呼ぶ)。
//!
//! # 一覧の ID 列キャッシュ (`list_cache`) との住み分け
//!
//! `list_cache` は「一覧の表示順の track_id 列」を commit hook + `PRAGMA data_version` で
//! 無効化する (`docs/library-list/design.md` §3.1)。こちらは「パース済みの解析ベクトル」
//! (類似曲検索・DJ アシスト・スマートプレイリストの評価が使う母集合) だけを対象にし、
//! 有効性は DB 内の世代値で判定する。トリガによる `cache_generation` への書き込みは
//! tracks / track_analysis の書き込みと同じトランザクションで起きるので、list_cache の
//! リビジョンの進み方は変わらない。

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use rusqlite::{Connection, Result};

/// DB ファイルの差し替え (復元) ごとに進めるプロセス内エポック。
#[cfg(not(test))]
static EPOCH: AtomicU64 = AtomicU64::new(0);

// テストではスレッドごと (= テストごと) に持つ。プロセス全体で共有すると、並行して走る
// 別のテスト (復元・forget_migrated) の bump で「2 回目はキャッシュから (ptr_eq)」を確かめる
// テストが不定に落ちる。
#[cfg(test)]
thread_local! {
    static EPOCH: AtomicU64 = const { AtomicU64::new(0) };
}

fn epoch() -> u64 {
    #[cfg(not(test))]
    return EPOCH.load(Ordering::SeqCst);
    #[cfg(test)]
    return EPOCH.with(|e| e.load(Ordering::SeqCst));
}

/// DB ファイルを差し替えたときに呼ぶ。以後すべての世代キャッシュが無効になる。
pub fn bump_epoch() {
    #[cfg(not(test))]
    EPOCH.fetch_add(1, Ordering::SeqCst);
    #[cfg(test)]
    EPOCH.with(|e| e.fetch_add(1, Ordering::SeqCst));
}

/// キャッシュの有効性判定に使う世代キー。全フィールドが一致する間だけキャッシュを使ってよい。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GenKey {
    pub uid: i64,
    pub epoch: u64,
    pub value: i64,
}

/// 世代を進めるトリガの本体。
const BUMP_ANALYSIS: &str =
    "UPDATE cache_generation SET value = value + 1 WHERE name = 'analysis';";

/// テーブルとトリガを (冪等に) 用意する。`migrate` の最後に呼ぶこと
/// (テーブルを作り直すマイグレーションでトリガは消えるため、作り直しの後で張る)。
///
/// UPDATE トリガは「`get_all_analysis` の結果に出る値が実際に変わったとき」だけ進める
/// (`WHEN OLD.x IS NOT NEW.x ...`、NULL 安全な比較)。SET 句に列が入るだけで発火する
/// `UPDATE OF` だけだと、`finish_import` の track_id 張り直し (全行 UPDATE) や
/// 同期の同値 upsert のたびに、何も変わっていないのに全行ぶん世代が進んでキャッシュが捨てられる。
///
/// - track_analysis: `SELECT_COLS` (db/analysis.rs) の `a.` 側の列すべてと、行順を決める
///   rowid (`get_all_analysis` は ORDER BY なしの走査順)。peaks / persistent_id は結果に出ないので対象外。
/// - tracks: 結合キーの track_id と、結果に出る key_camelot_user / key_camelot_file。
///
/// トリガ定義を変えたら名前の版を上げ、旧名を DROP する (`CREATE TRIGGER IF NOT EXISTS` では
/// 既に張られた DB に古い定義が残るため)。
pub fn install(conn: &Connection) -> Result<()> {
    conn.execute_batch(&format!(
        "CREATE TABLE IF NOT EXISTS cache_generation (
             name TEXT PRIMARY KEY,
             value INTEGER NOT NULL
         );
         INSERT OR IGNORE INTO cache_generation (name, value) VALUES
             ('uid', random()), ('analysis', 0);

         -- 旧定義を差し替える (無印は WHEN 句なしの開発中の版、tracks の v2 は key_camelot_file を見ない版)。
         DROP TRIGGER IF EXISTS cg_analysis_update;
         DROP TRIGGER IF EXISTS cg_tracks_update_analysis;
         DROP TRIGGER IF EXISTS cg_tracks_update_analysis_v2;

         CREATE TRIGGER IF NOT EXISTS cg_analysis_insert AFTER INSERT ON track_analysis
         BEGIN {BUMP_ANALYSIS} END;
         CREATE TRIGGER IF NOT EXISTS cg_analysis_update_v2 AFTER UPDATE ON track_analysis
         WHEN OLD.rowid IS NOT NEW.rowid
           OR OLD.track_id IS NOT NEW.track_id
           OR OLD.version IS NOT NEW.version
           OR OLD.analyzed_at IS NOT NEW.analyzed_at
           OR OLD.bpm IS NOT NEW.bpm
           OR OLD.key_camelot IS NOT NEW.key_camelot
           OR OLD.key_name IS NOT NEW.key_name
           OR OLD.energy IS NOT NEW.energy
           OR OLD.loudness_lufs IS NOT NEW.loudness_lufs
           OR OLD.replaygain_db IS NOT NEW.replaygain_db
           OR OLD.vector IS NOT NEW.vector
         BEGIN {BUMP_ANALYSIS} END;
         CREATE TRIGGER IF NOT EXISTS cg_analysis_delete AFTER DELETE ON track_analysis
         BEGIN {BUMP_ANALYSIS} END;

         CREATE TRIGGER IF NOT EXISTS cg_tracks_insert AFTER INSERT ON tracks
         BEGIN {BUMP_ANALYSIS} END;
         CREATE TRIGGER IF NOT EXISTS cg_tracks_delete AFTER DELETE ON tracks
         BEGIN {BUMP_ANALYSIS} END;
         CREATE TRIGGER IF NOT EXISTS cg_tracks_update_analysis_v3
         AFTER UPDATE OF track_id, key_camelot_user, key_camelot_file ON tracks
         WHEN OLD.track_id IS NOT NEW.track_id
           OR OLD.key_camelot_user IS NOT NEW.key_camelot_user
           OR OLD.key_camelot_file IS NOT NEW.key_camelot_file
         BEGIN {BUMP_ANALYSIS} END;"
    ))
}

/// 指定カウンタの現在の世代キー。テーブルが無い等で読めなければ None
/// (呼び出し側はキャッシュを使わず素直に計算する)。
pub fn current(conn: &Connection, name: &str) -> Option<GenKey> {
    // エポックは DB を読む前に取る (読んだ後に復元が走っても、古いエポックで
    // 記録されるだけなので次回は必ず読み直しになる)。
    let epoch = epoch();
    conn.query_row(
        "SELECT (SELECT value FROM cache_generation WHERE name = 'uid'),
                (SELECT value FROM cache_generation WHERE name = ?1)",
        [name],
        |r| Ok((r.get::<_, Option<i64>>(0)?, r.get::<_, Option<i64>>(1)?)),
    )
    .ok()
    .and_then(|(uid, value)| {
        Some(GenKey {
            uid: uid?,
            epoch,
            value: value?,
        })
    })
}

/// 世代キー付きで値を 1 つだけ覚えるキャッシュ (DB のスコープごとに 1 つ持つ)。
///
/// `key` が一致すれば覚えた値を返し、そうでなければ計算して置き換える。
pub(crate) struct GenSlot<V> {
    inner: Mutex<Option<(GenKey, Arc<V>)>>,
}

impl<V> Default for GenSlot<V> {
    fn default() -> Self {
        GenSlot {
            inner: Mutex::new(None),
        }
    }
}

impl<V> GenSlot<V> {
    fn lock(&self) -> std::sync::MutexGuard<'_, Option<(GenKey, Arc<V>)>> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `key` と一致するエントリがあれば返す。無ければ `compute` し、`store` なら覚える。
    /// ([`Self::get_or_try_insert_checked`] の、覚えるかどうかを先に決める版。テスト用)
    #[cfg(test)]
    pub(crate) fn get_or_try_insert<E>(
        &self,
        key: GenKey,
        store: bool,
        compute: impl FnOnce() -> std::result::Result<V, E>,
    ) -> std::result::Result<Arc<V>, E> {
        self.get_or_try_insert_checked(key, || compute().map(|v| (v, store)))
    }

    /// `key` と一致するエントリがあれば返す。無ければ `compute` し、`compute` が返した
    /// フラグが true のときだけ覚える (計算の途中で世代が進んでいないか、計算の後に確かめて
    /// 決めるため)。
    ///
    /// - 計算中はロックを持たない (重い計算で他の読み出しを塞がない)。同時に 2 本が計算した
    ///   場合は、どちらもその key で正しい値なので、どちらが残っても問題ない。
    /// - 計算がエラーなら何も覚えない。
    /// - 覚えているエントリが同じ DB・同じエポックでより新しい世代なら置き換えない
    ///   (遅れて終わった古い世代の計算で、新しい世代のエントリを追い出さない)。
    pub(crate) fn get_or_try_insert_checked<E>(
        &self,
        key: GenKey,
        compute: impl FnOnce() -> std::result::Result<(V, bool), E>,
    ) -> std::result::Result<Arc<V>, E> {
        if let Some((k, v)) = self.lock().as_ref() {
            if *k == key {
                return Ok(Arc::clone(v));
            }
        }
        let (value, store) = compute()?;
        let value = Arc::new(value);
        if store {
            let mut inner = self.lock();
            let newer_exists = inner.as_ref().is_some_and(|(k, _)| {
                k.uid == key.uid && k.epoch == key.epoch && k.value > key.value
            });
            if !newer_exists {
                *inner = Some((key, Arc::clone(&value)));
            }
        }
        Ok(value)
    }

    /// テスト用: 覚えているエントリの世代キー。
    #[cfg(test)]
    pub(crate) fn stored_key(&self) -> Option<GenKey> {
        self.lock().as_ref().map(|(k, _)| *k)
    }

    /// テスト用: 覚えている値を捨てる。
    #[cfg(test)]
    pub(crate) fn clear(&self) {
        *self.lock() = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;

    fn gen(db: &Database) -> i64 {
        current(&db.conn, "analysis").unwrap().value
    }

    /// 各テーブルへの書き込みで、`analysis` が期待どおり進む / 進まないこと。
    #[test]
    fn triggers_bump_expected_counters() {
        let db = Database::open_memory().unwrap();
        let g0 = gen(&db);

        db.conn
            .execute(
                "INSERT INTO tracks (track_id, persistent_id, name) VALUES (1, 'P1', 'x')",
                [],
            )
            .unwrap();
        let g1 = gen(&db);
        assert!(g1 > g0, "tracks insert");

        // 解析に無関係な列の更新では進まない。
        for sql in [
            "UPDATE tracks SET play_count = 3 WHERE track_id = 1",
            "UPDATE tracks SET rating = 80 WHERE track_id = 1",
            "UPDATE tracks SET name = 'y', genre = 'House' WHERE track_id = 1",
            "UPDATE tracks SET last_played = 'now', skip_count = 1 WHERE track_id = 1",
        ] {
            db.conn.execute(sql, []).unwrap();
            assert_eq!(gen(&db), g1, "{sql} must not invalidate analysis cache");
        }
        db.mark_played(1).unwrap();
        db.set_rating(1, 60).unwrap();
        assert_eq!(gen(&db), g1, "mark_played / set_rating");
        // 一覧に関係しないテーブル。
        db.set_state("playback_position", "1").unwrap();
        assert_eq!(gen(&db), g1, "app_state");

        // Key 上書き / track_id の変更は進む。
        db.conn
            .execute(
                "UPDATE tracks SET key_camelot_user = '8A' WHERE track_id = 1",
                [],
            )
            .unwrap();
        let g2 = gen(&db);
        assert!(g2 > g1, "key override");
        db.conn
            .execute("UPDATE tracks SET track_id = 2 WHERE track_id = 1", [])
            .unwrap();
        let g3 = gen(&db);
        assert!(g3 > g2, "track_id change");

        // track_analysis の insert / update / delete。
        db.conn
            .execute(
                "INSERT INTO track_analysis (persistent_id, track_id, version) VALUES ('P1', 2, 2)",
                [],
            )
            .unwrap();
        let g4 = gen(&db);
        assert!(g4 > g3, "analysis insert");
        db.conn
            .execute(
                "UPDATE track_analysis SET bpm = 120 WHERE persistent_id = 'P1'",
                [],
            )
            .unwrap();
        let g5 = gen(&db);
        assert!(g5 > g4, "analysis update");
        db.conn
            .execute("DELETE FROM track_analysis WHERE persistent_id = 'P1'", [])
            .unwrap();
        let g6 = gen(&db);
        assert!(g6 > g5, "analysis delete");

        // tracks の削除。
        db.conn
            .execute("DELETE FROM tracks WHERE track_id = 2", [])
            .unwrap();
        assert!(gen(&db) > g6, "tracks delete");

        // ロールバックした書き込みは世代も戻る (トリガの書き込みも同じトランザクション)。
        let before = gen(&db);
        {
            let tx = db.write_txn().unwrap();
            tx.execute(
                "INSERT INTO tracks (track_id, persistent_id, name) VALUES (5, 'P5', 'x')",
                [],
            )
            .unwrap();
            // tx を drop = rollback
        }
        assert_eq!(gen(&db), before);
    }

    /// UPDATE トリガは値が変わったときだけ進む (SET 句に列が入るだけでは進まない)。
    /// NULL → NULL は変化なし、NULL ⇔ 値・値 → 別の値は変化あり。
    #[test]
    fn update_triggers_fire_only_on_value_change() {
        let db = Database::open_memory().unwrap();
        db.conn
            .execute_batch(
                "INSERT INTO tracks (track_id, persistent_id, name) VALUES (1, 'P1', 'x');
                 INSERT INTO track_analysis
                     (persistent_id, track_id, version, analyzed_at, bpm, key_camelot, key_name,
                      energy, loudness_lufs, replaygain_db, vector, peaks)
                 VALUES ('P1', 1, 2, '2026-01-01T00:00:00Z', 120.0, '8A', NULL,
                         0.5, -9.0, NULL, '[0.1,0.2]', '[0.5]');",
            )
            .unwrap();

        // 変化なし: 同じ値 / NULL → NULL の書き直し。
        let same = [
            "UPDATE tracks SET key_camelot_user = key_camelot_user, track_id = track_id",
            "UPDATE tracks SET key_camelot_user = NULL WHERE track_id = 1",
            "UPDATE tracks SET key_camelot_file = key_camelot_file",
            "UPDATE tracks SET key_camelot_file = NULL WHERE track_id = 1",
            "UPDATE tracks SET track_id = 1 WHERE track_id = 1",
            // 同値 upsert 相当 (track_analysis の全列を同じ値で)。
            "UPDATE track_analysis SET track_id = track_id, version = version,
                 analyzed_at = analyzed_at, bpm = bpm, key_camelot = key_camelot,
                 key_name = key_name, energy = energy, loudness_lufs = loudness_lufs,
                 replaygain_db = replaygain_db, vector = vector, peaks = peaks",
            "UPDATE track_analysis SET key_name = NULL, replaygain_db = NULL",
            "UPDATE track_analysis SET bpm = 120 WHERE persistent_id = 'P1'",
            // finish_import と同じ track_id の張り直し (結果が同じ)。
            "UPDATE track_analysis SET track_id = (
                 SELECT tracks.track_id FROM tracks
                 WHERE tracks.persistent_id = track_analysis.persistent_id)",
            // peaks / persistent_id は get_all_analysis の結果に出ない。
            "UPDATE track_analysis SET peaks = '[0.9]'",
        ];
        for sql in same {
            let before = gen(&db);
            db.conn.execute(sql, []).unwrap();
            assert_eq!(gen(&db), before, "{sql} must not bump");
        }

        // 変化あり。
        let changed = [
            "UPDATE tracks SET key_camelot_user = '8A' WHERE track_id = 1", // NULL → 値
            "UPDATE tracks SET key_camelot_user = '9B' WHERE track_id = 1", // 値 → 別の値
            "UPDATE tracks SET key_camelot_user = NULL WHERE track_id = 1", // 値 → NULL
            "UPDATE tracks SET key_camelot_file = '5A' WHERE track_id = 1",
            "UPDATE tracks SET key_camelot_file = '6A' WHERE track_id = 1",
            "UPDATE tracks SET key_camelot_file = NULL WHERE track_id = 1",
            "UPDATE tracks SET track_id = 2 WHERE track_id = 1",
            "UPDATE track_analysis SET track_id = 2",
            "UPDATE track_analysis SET version = 3",
            "UPDATE track_analysis SET analyzed_at = '2026-02-01T00:00:00Z'",
            "UPDATE track_analysis SET bpm = 121.0",
            "UPDATE track_analysis SET bpm = NULL",
            "UPDATE track_analysis SET key_camelot = '9A'",
            "UPDATE track_analysis SET key_name = 'A minor'",
            "UPDATE track_analysis SET energy = 0.6",
            "UPDATE track_analysis SET loudness_lufs = -8.0",
            "UPDATE track_analysis SET replaygain_db = -2.0",
            "UPDATE track_analysis SET vector = '[0.3]'",
            "UPDATE track_analysis SET vector = NULL",
            // 行順 (rowid) が変わる。
            "UPDATE track_analysis SET rowid = 100",
        ];
        for sql in changed {
            let before = gen(&db);
            db.conn.execute(sql, []).unwrap();
            assert_eq!(gen(&db), before + 1, "{sql} must bump exactly once");
        }
    }

    /// 旧定義 (WHEN 句なしのトリガと、key_camelot_file を見ない v2) が張られた DB でも、install で新定義に
    /// 差し替わる。
    #[test]
    fn install_replaces_old_trigger_definitions() {
        let db = Database::open_memory().unwrap();
        db.conn
            .execute_batch(&format!(
                "DROP TRIGGER cg_analysis_update_v2;
                 DROP TRIGGER cg_tracks_update_analysis_v3;
                 CREATE TRIGGER cg_analysis_update AFTER UPDATE ON track_analysis
                 BEGIN {BUMP_ANALYSIS} END;
                 CREATE TRIGGER cg_tracks_update_analysis
                 AFTER UPDATE OF track_id, key_camelot_user ON tracks
                 BEGIN {BUMP_ANALYSIS} END;
                 CREATE TRIGGER cg_tracks_update_analysis_v2
                 AFTER UPDATE OF track_id, key_camelot_user ON tracks
                 WHEN OLD.track_id IS NOT NEW.track_id
                   OR OLD.key_camelot_user IS NOT NEW.key_camelot_user
                 BEGIN {BUMP_ANALYSIS} END;
                 INSERT INTO tracks (track_id, persistent_id, name) VALUES (1, 'P1', 'x');"
            ))
            .unwrap();
        // 旧定義では同じ値でも進む。
        let before = gen(&db);
        db.conn
            .execute("UPDATE tracks SET key_camelot_user = key_camelot_user", [])
            .unwrap();
        assert_eq!(gen(&db), before + 1);

        install(&db.conn).unwrap();
        install(&db.conn).unwrap();
        let mut names: Vec<String> = db
            .conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'trigger' AND name LIKE 'cg_%' ORDER BY name")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_>>()
            .unwrap();
        names.sort();
        assert_eq!(
            names,
            [
                "cg_analysis_delete",
                "cg_analysis_insert",
                "cg_analysis_update_v2",
                "cg_tracks_delete",
                "cg_tracks_insert",
                "cg_tracks_update_analysis_v3",
            ]
        );
        let before = gen(&db);
        db.conn
            .execute("UPDATE tracks SET key_camelot_user = key_camelot_user", [])
            .unwrap();
        assert_eq!(gen(&db), before, "新定義では同じ値の UPDATE で進まない");
        db.conn
            .execute("UPDATE tracks SET key_camelot_user = '1A'", [])
            .unwrap();
        assert_eq!(gen(&db), before + 1);
        db.conn
            .execute("UPDATE tracks SET key_camelot_file = '5A'", [])
            .unwrap();
        assert_eq!(gen(&db), before + 2);
    }

    /// install は冪等で、既存の世代値と uid を壊さない。トリガも重複しない。
    #[test]
    fn install_is_idempotent() {
        let db = Database::open_memory().unwrap();
        db.conn
            .execute("INSERT INTO tracks (track_id, name) VALUES (1, 'x')", [])
            .unwrap();
        let before = current(&db.conn, "analysis").unwrap();
        install(&db.conn).unwrap();
        install(&db.conn).unwrap();
        let after = current(&db.conn, "analysis").unwrap();
        assert_eq!(before, after);
        let triggers: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'trigger' AND name LIKE 'cg_%'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(triggers, 6);
        // 1 回の書き込みで 1 だけ進む (トリガが二重に張られていない)。
        db.conn
            .execute("INSERT INTO tracks (track_id, name) VALUES (2, 'y')", [])
            .unwrap();
        assert_eq!(
            current(&db.conn, "analysis").unwrap().value,
            after.value + 1
        );
    }

    /// 復元相当 (bump_epoch) でキーが変わる。別 DB は uid で区別される
    /// (乱数なので 2^-64 で衝突しうるが、テストでは実質起きない)。
    #[test]
    fn epoch_and_uid_distinguish_keys() {
        let db = Database::open_memory().unwrap();
        let k1 = current(&db.conn, "analysis").unwrap();
        bump_epoch();
        let k2 = current(&db.conn, "analysis").unwrap();
        assert_ne!(k1, k2);
        assert_eq!((k1.uid, k1.value), (k2.uid, k2.value));
        let other = Database::open_memory().unwrap();
        assert_ne!(current(&other.conn, "analysis").unwrap().uid, k2.uid);
    }

    /// テーブルが無い (古い DB) なら None。
    #[test]
    fn current_is_none_without_table() {
        let conn = Connection::open_in_memory().unwrap();
        assert!(current(&conn, "analysis").is_none());
    }

    fn key(value: i64) -> GenKey {
        GenKey {
            uid: 1,
            epoch: 0,
            value,
        }
    }

    /// GenSlot: 同じ key ならヒット (再計算しない)、key が変われば再計算、エラーは覚えない。
    #[test]
    fn gen_slot_hits_recomputes_and_does_not_store_errors() {
        let slot: GenSlot<String> = GenSlot::default();
        let mut calls = 0;
        let a = slot
            .get_or_try_insert(key(1), true, || {
                calls += 1;
                Ok::<_, ()>("a".to_string())
            })
            .unwrap();
        let b = slot
            .get_or_try_insert(key(1), true, || {
                calls += 1;
                Ok::<_, ()>("b".to_string())
            })
            .unwrap();
        assert_eq!(calls, 1);
        assert!(Arc::ptr_eq(&a, &b));

        // エラーは覚えない (既存のエントリもそのまま)。
        let err: std::result::Result<Arc<String>, &str> =
            slot.get_or_try_insert(key(2), true, || Err("boom"));
        assert!(err.is_err());
        let again = slot
            .get_or_try_insert(key(1), true, || Ok::<_, ()>("c".to_string()))
            .unwrap();
        assert!(Arc::ptr_eq(&a, &again));

        // key が変われば再計算して置き換える。
        let c = slot
            .get_or_try_insert(key(2), true, || Ok::<_, ()>("c".to_string()))
            .unwrap();
        assert_eq!(*c, "c");
        // 古い世代の計算が遅れて終わっても、新しい世代のエントリを追い出さない。
        let old = slot
            .get_or_try_insert(key(1), true, || Ok::<_, ()>("old".to_string()))
            .unwrap();
        assert_eq!(*old, "old");
        let d = slot
            .get_or_try_insert(key(2), true, || Ok::<_, ()>("d".to_string()))
            .unwrap();
        assert!(Arc::ptr_eq(&c, &d));

        // store=false なら覚えない。
        let e = slot
            .get_or_try_insert(key(3), false, || Ok::<_, ()>("e".to_string()))
            .unwrap();
        let f = slot
            .get_or_try_insert(key(3), false, || Ok::<_, ()>("f".to_string()))
            .unwrap();
        assert_eq!((e.as_str(), f.as_str()), ("e", "f"));
        // エポックが違えば (復元後) 世代値が小さくても置き換える。
        let restored = GenKey {
            uid: 1,
            epoch: 1,
            value: 0,
        };
        let g = slot
            .get_or_try_insert(restored, true, || Ok::<_, ()>("g".to_string()))
            .unwrap();
        let h = slot
            .get_or_try_insert(restored, true, || Ok::<_, ()>("h".to_string()))
            .unwrap();
        assert!(Arc::ptr_eq(&g, &h));
        slot.clear();
        let i = slot
            .get_or_try_insert(restored, true, || Ok::<_, ()>("i".to_string()))
            .unwrap();
        assert_eq!(*i, "i");
    }
}

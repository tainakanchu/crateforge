//! `track_analysis` テーブルの読み書き。
//!
//! 解析結果 (BPM / Camelot key / energy / loudness / 特徴ベクトル) を曲と 1:1 で保存する。
//! 特徴ベクトルは `Vec<f64>` を JSON 文字列にして `vector` 列に格納する
//! (BLOB より可読・移植性が高く、~20 次元なのでサイズも問題にならない)。

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use rusqlite::{params, OptionalExtension, Result};

use super::generation::{self, GenSlot};
use super::Database;
use crate::models::TrackAnalysis;

/// 解析アルゴリズムのバージョン。ロジックを更新したら +1 して再解析を促す。
/// v2: 波形ピーク (peaks) を追加。
pub const ANALYSIS_VERSION: i64 = 2;

fn row_to_analysis(row: &rusqlite::Row) -> rusqlite::Result<TrackAnalysis> {
    let vector_json: Option<String> = row.get(9)?;
    let vector = vector_json
        .and_then(|s| serde_json::from_str::<Vec<f64>>(&s).ok())
        .unwrap_or_default();
    Ok(TrackAnalysis {
        track_id: row.get(0)?,
        version: row.get(1)?,
        analyzed_at: row.get(2)?,
        bpm: row.get(3)?,
        key_camelot: row.get(4)?,
        key_name: row.get(5)?,
        energy: row.get(6)?,
        loudness_lufs: row.get(7)?,
        replaygain_db: row.get(8)?,
        vector,
        key_camelot_user: row.get(10)?,
        key_camelot_file: row.get(11)?,
        // peaks は一覧クエリでは読まない (重いため)。get_analysis で個別に充填する。
        peaks: Vec::new(),
    })
}

/// 末尾の 2 つは tracks 側の Key (手動上書きとファイルのキー。track_analysis には保存しない。
/// 再解析の upsert で消えないよう、解析行とは別テーブルに置いている)。
/// 解析行 `a` を外側に置いた LEFT JOIN ([`FROM_ANALYSIS`]) で 1 パスに合成する。
/// tracks.track_id は UNIQUE なので結合は高々 1 行で、以前の相関サブクエリ
/// `(SELECT key_camelot_user FROM tracks WHERE tracks.track_id = track_analysis.track_id)`
/// と行数・値・行順が一致する (`left_join_matches_correlated_subquery` で検証)。
const SELECT_COLS: &str =
    "a.track_id, a.version, a.analyzed_at, a.bpm, a.key_camelot, a.key_name, \
                           a.energy, a.loudness_lufs, a.replaygain_db, a.vector, \
                           t.key_camelot_user, t.key_camelot_file";

/// [`SELECT_COLS`] と組で使う FROM 句。
const FROM_ANALYSIS: &str = "track_analysis a LEFT JOIN tracks t ON t.track_id = a.track_id";

/// パース済みの解析ベクトル (`get_all_analysis` の結果そのもの) のキャッシュ (#213)。
/// 類似曲検索・DJ アシスト・スマートプレイリストの評価が毎回全行を読み、ベクトルの JSON を
/// パースし直すのを避ける。距離や重みはキャッシュしない (パース済みベクトルの保持だけ)。
/// 有効性は世代キー ([`generation`]) で判定する。
pub(crate) type AnalysisCache = Arc<GenSlot<Vec<TrackAnalysis>>>;

#[cfg(test)]
thread_local! {
    /// テスト用: [`Database::get_all_analysis_cached`] が世代を読んだ後・行を読む前に 1 回だけ呼ぶ
    /// (その間に別コネクションの書き込みを挟むため)。
    pub(crate) static BEFORE_ANALYSIS_LOAD: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
fn run_before_analysis_load_hook() {
    if let Some(f) = BEFORE_ANALYSIS_LOAD.with(|h| h.borrow_mut().take()) {
        f();
    }
}

/// DB のスコープごとのキャッシュ。ファイルの DB (`Some(path)`) はパスごとに共有し、
/// 都度 `Database::open` する別コネクションからも同じものを使う。インメモリ DB (`None`) は個体ごと。
pub(crate) fn analysis_cache_for(path: Option<&str>) -> AnalysisCache {
    let Some(path) = path else {
        return AnalysisCache::default();
    };
    static ALL: OnceLock<Mutex<HashMap<String, AnalysisCache>>> = OnceLock::new();
    ALL.get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .entry(path.to_string())
        .or_default()
        .clone()
}

impl Database {
    /// 解析結果を挿入 / 更新する (永続 ID を主キーに upsert)。
    /// track_id は現在の tracks から導出し、曲がインポート中に消えた場合は NULL にする。
    pub fn upsert_analysis(&self, persistent_id: &str, a: &TrackAnalysis) -> Result<()> {
        let vector_json = serde_json::to_string(&a.vector).unwrap_or_else(|_| "[]".to_string());
        let peaks_json = serde_json::to_string(&a.peaks).unwrap_or_else(|_| "[]".to_string());
        self.conn.execute(
            "INSERT INTO track_analysis
                (persistent_id, track_id, version, analyzed_at, bpm, key_camelot, key_name,
                 energy, loudness_lufs, replaygain_db, vector, peaks)
             VALUES (?1, (SELECT track_id FROM tracks WHERE persistent_id = ?1),
                     ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT(persistent_id) DO UPDATE SET
                track_id = excluded.track_id,
                version = excluded.version,
                analyzed_at = excluded.analyzed_at,
                bpm = excluded.bpm,
                key_camelot = excluded.key_camelot,
                key_name = excluded.key_name,
                energy = excluded.energy,
                loudness_lufs = excluded.loudness_lufs,
                replaygain_db = excluded.replaygain_db,
                vector = excluded.vector,
                peaks = excluded.peaks",
            params![
                persistent_id,
                a.version,
                a.analyzed_at,
                a.bpm,
                a.key_camelot,
                a.key_name,
                a.energy,
                a.loudness_lufs,
                a.replaygain_db,
                vector_json,
                peaks_json,
            ],
        )?;
        Ok(())
    }

    /// 1 曲の解析結果を取得 (未解析なら None)。波形 peaks もここで充填する。
    pub fn get_analysis(&self, track_id: i64) -> Result<Option<TrackAnalysis>> {
        let sql = format!("SELECT {SELECT_COLS} FROM {FROM_ANALYSIS} WHERE a.track_id = ?1");
        let mut base = self
            .conn
            .query_row(&sql, params![track_id], row_to_analysis)
            .optional()?;
        if let Some(ref mut a) = base {
            let peaks_json: Option<String> = self
                .conn
                .query_row(
                    "SELECT peaks FROM track_analysis WHERE track_id = ?1",
                    params![track_id],
                    |r| r.get(0),
                )
                .optional()?
                .flatten();
            a.peaks = peaks_json
                .and_then(|s| serde_json::from_str::<Vec<f32>>(&s).ok())
                .unwrap_or_default();
        }
        Ok(base)
    }

    /// persistent_id 群に対応する解析結果を入力順で返す。見つからない ID は省略する。
    /// SQLite の変数上限を避けるため IN 句を分割し、peaks は要求された場合だけ読む。
    pub fn get_analysis_by_persistent_ids(
        &self,
        persistent_ids: &[String],
        include_peaks: bool,
    ) -> Result<Vec<(String, TrackAnalysis)>> {
        const CHUNK_SIZE: usize = 900;
        let mut found = HashMap::with_capacity(persistent_ids.len());

        for chunk in persistent_ids.chunks(CHUNK_SIZE) {
            if chunk.is_empty() {
                continue;
            }
            let placeholders = std::iter::repeat_n("?", chunk.len())
                .collect::<Vec<_>>()
                .join(", ");
            let peaks_column = if include_peaks { "a.peaks" } else { "NULL" };
            let sql = format!(
                "SELECT a.persistent_id, {SELECT_COLS}, {peaks_column}
                 FROM {FROM_ANALYSIS}
                 WHERE a.track_id IS NOT NULL AND a.persistent_id IN ({placeholders})"
            );
            let mut stmt = self.conn.prepare(&sql)?;
            let rows = stmt.query_map(rusqlite::params_from_iter(chunk.iter()), |row| {
                let persistent_id: String = row.get(0)?;
                let vector_json: Option<String> = row.get(10)?;
                let peaks_json: Option<String> = row.get(13)?;
                Ok((
                    persistent_id,
                    TrackAnalysis {
                        track_id: row.get(1)?,
                        version: row.get(2)?,
                        analyzed_at: row.get(3)?,
                        bpm: row.get(4)?,
                        key_camelot: row.get(5)?,
                        key_name: row.get(6)?,
                        energy: row.get(7)?,
                        loudness_lufs: row.get(8)?,
                        replaygain_db: row.get(9)?,
                        vector: vector_json
                            .and_then(|value| serde_json::from_str(&value).ok())
                            .unwrap_or_default(),
                        key_camelot_user: row.get(11)?,
                        key_camelot_file: row.get(12)?,
                        peaks: peaks_json
                            .and_then(|value| serde_json::from_str(&value).ok())
                            .unwrap_or_default(),
                    },
                ))
            })?;
            for row in rows {
                let (persistent_id, analysis) = row?;
                found.insert(persistent_id, analysis);
            }
        }

        Ok(persistent_ids
            .iter()
            .filter_map(|persistent_id| {
                found
                    .get(persistent_id)
                    .cloned()
                    .map(|analysis| (persistent_id.clone(), analysis))
            })
            .collect())
    }

    /// 解析済みの全曲を取得 (類似度計算の母集合に使う)。
    pub fn get_all_analysis(&self) -> Result<Vec<TrackAnalysis>> {
        let sql = format!("SELECT {SELECT_COLS} FROM {FROM_ANALYSIS} WHERE a.track_id IS NOT NULL");
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map([], row_to_analysis)?;
        rows.collect()
    }

    /// [`get_all_analysis`](Self::get_all_analysis) のキャッシュ版。内容・行順は同一。
    ///
    /// 世代 (track_analysis / tracks の書き込みで SQLite トリガが進める) が変わっていれば
    /// 読み直す。世代が読めない (古い DB で `cache_generation` が無い等) ときはキャッシュせずに
    /// 直接読む。HTTP API の `bypass_list_cache` はここには効かない (Tauri と LAN API で共用する)。
    pub fn get_all_analysis_cached(&self) -> Result<Arc<Vec<TrackAnalysis>>> {
        // トランザクションの中ではキャッシュを一切使わず、このコネクションで直接読む。
        // - 読み取りスナップショット (`read_txn`: XML 書き出し・USB 書き出し) は、キャッシュの
        //   エントリ (別コネクションが後から読んだ内容) と時点が一致する保証がない。
        // - 書き込み中なら、まだコミットしていない (ロールバックされうる) 内容を読んでいる。
        if !self.conn.is_autocommit() {
            return Ok(Arc::new(self.get_all_analysis()?));
        }
        // 世代は **データより先に** 読み、データを読んだ後にもう一度読む。その間に書き込みが
        // 入っていたら (世代が進んでいたら)、読んだ行がその世代の内容と言い切れないので覚えない。
        let Some(key) = generation::current(&self.conn, "analysis") else {
            return Ok(Arc::new(self.get_all_analysis()?));
        };
        self.analysis_cache.get_or_try_insert_checked(key, || {
            #[cfg(test)]
            run_before_analysis_load_hook();
            let rows = self.get_all_analysis()?;
            let unchanged = generation::current(&self.conn, "analysis") == Some(key);
            Ok((rows, unchanged))
        })
    }

    /// 指定曲が「現行バージョンで解析済み」かどうか。未解析・旧バージョンなら true。
    pub fn needs_analysis(&self, track_id: i64) -> Result<bool> {
        let analyzed: bool = self.conn.query_row(
            "SELECT EXISTS(
                 SELECT 1
                 FROM tracks
                 JOIN track_analysis
                   ON track_analysis.persistent_id = tracks.persistent_id
                 WHERE tracks.track_id = ?1 AND track_analysis.version = ?2
             )",
            params![track_id, ANALYSIS_VERSION],
            |r| r.get(0),
        )?;
        Ok(!analyzed)
    }

    /// (現行バージョンで解析済みの曲数, ファイルが存在する曲の総数)。
    pub fn analysis_status(&self) -> Result<(i64, i64)> {
        let analyzed: i64 = self.conn.query_row(
            "SELECT COUNT(*)
             FROM track_analysis
             JOIN tracks ON tracks.persistent_id = track_analysis.persistent_id
             WHERE track_analysis.version = ?1",
            params![ANALYSIS_VERSION],
            |r| r.get(0),
        )?;
        let total: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM tracks WHERE file_exists = 1",
            [],
            |r| r.get(0),
        )?;
        Ok((analyzed, total))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 解析あり (上書きあり/なし)・解析なし・孤児 (track_id NULL)・
    /// 既に消えた曲を指す解析行 (track_id=99) を混ぜたフィクスチャ。
    /// 行の挿入順を track_id 順と変えて、自然順 (ORDER BY なし) の一致も確かめる。
    fn fixture() -> Database {
        let db = Database::open_memory().unwrap();
        db.conn
            .execute_batch(
                "INSERT INTO tracks (track_id, persistent_id, name, key_camelot_user, file_exists) VALUES
                   (1, 'P1', 'one', '3B', 1),
                   (2, 'P2', 'two', NULL, 1),
                   (3, 'P3', 'three', '5A', 1),
                   (4, 'P4', 'four', NULL, 1),
                   (5, 'P5', 'five', '7A', 1);
                 INSERT INTO track_analysis
                   (persistent_id, track_id, version, analyzed_at, bpm, key_camelot, key_name,
                    energy, vector, peaks) VALUES
                   ('P2', 2, 2, 't', 128.0, '8A', 'A minor', 0.5, '[0.1,0.2]', '[0.5]'),
                   ('PX', 99, 2, 't', 120.0, '1A', NULL, 0.1, '[0.9,0.9]', NULL),
                   ('P5', 5, 2, 't', NULL, NULL, NULL, NULL, NULL, NULL),
                   ('P1', 1, 2, 't', 126.0, '8A', 'A minor', 0.6, '[0.1,0.25]', '[0.1]'),
                   ('PN', NULL, 2, 't', 100.0, NULL, NULL, NULL, '[0,0]', NULL),
                   ('P4', 4, 2, 't', 140.0, '9A', NULL, 0.9, '[0.5,0.5]', NULL);",
            )
            .unwrap();
        db
    }

    /// 比較用: 直列化した形 (key_camelot_user / peaks を含む全フィールド)。
    fn row_of(a: &TrackAnalysis) -> String {
        serde_json::to_string(a).unwrap()
    }

    /// 以前の SELECT (相関サブクエリ) をそのまま実行する参照版。
    const OLD_COLS: &str = "track_id, version, analyzed_at, bpm, key_camelot, key_name, \
                            energy, loudness_lufs, replaygain_db, vector, \
                            (SELECT key_camelot_user FROM tracks \
                             WHERE tracks.track_id = track_analysis.track_id), \
                            (SELECT key_camelot_file FROM tracks \
                             WHERE tracks.track_id = track_analysis.track_id)";

    fn old_all(db: &Database) -> Vec<String> {
        let sql = format!("SELECT {OLD_COLS} FROM track_analysis WHERE track_id IS NOT NULL");
        let mut stmt = db.conn.prepare(&sql).unwrap();
        let rows = stmt.query_map([], row_to_analysis).unwrap();
        rows.map(|r| row_of(&r.unwrap())).collect()
    }

    fn old_one(db: &Database, track_id: i64) -> Option<String> {
        let sql = format!("SELECT {OLD_COLS} FROM track_analysis WHERE track_id = ?1");
        db.conn
            .query_row(&sql, params![track_id], row_to_analysis)
            .optional()
            .unwrap()
            .map(|mut a| {
                // 参照側も get_analysis と同じく peaks を充填する。
                a.peaks = db
                    .conn
                    .query_row(
                        "SELECT peaks FROM track_analysis WHERE track_id = ?1",
                        params![track_id],
                        |r| r.get::<_, Option<String>>(0),
                    )
                    .unwrap()
                    .and_then(|s| serde_json::from_str(&s).ok())
                    .unwrap_or_default();
                row_of(&a)
            })
    }

    /// LEFT JOIN 版が旧・相関サブクエリ版と行数・値・行順まで一致すること。
    #[test]
    fn left_join_matches_correlated_subquery() {
        let db = fixture();
        let new_all: Vec<String> = db.get_all_analysis().unwrap().iter().map(row_of).collect();
        assert_eq!(new_all, old_all(&db));
        // 孤児 (track_id NULL) は含まれず、消えた曲 (99) の行は上書き NULL で残る。
        let all = db.get_all_analysis().unwrap();
        assert_eq!(
            all.iter().map(|a| a.track_id).collect::<Vec<_>>(),
            vec![2, 99, 5, 1, 4],
            "挿入順 (rowid 順) のまま"
        );
        let by_id: HashMap<i64, &TrackAnalysis> = all.iter().map(|a| (a.track_id, a)).collect();
        assert_eq!(by_id[&1].key_camelot_user.as_deref(), Some("3B"));
        assert_eq!(by_id[&2].key_camelot_user, None);
        assert_eq!(by_id[&99].key_camelot_user, None);
        assert_eq!(by_id[&5].key_camelot_user.as_deref(), Some("7A"));
        assert!(by_id[&5].vector.is_empty());

        for tid in [1, 2, 3, 4, 5, 99, 12345] {
            let new_one = db.get_analysis(tid).unwrap().map(|a| row_of(&a));
            assert_eq!(new_one, old_one(&db, tid), "track_id={tid}");
        }
        // 解析の無い曲 (3) は上書きがあっても None。
        assert!(db.get_analysis(3).unwrap().is_none());
        // peaks は get_analysis でだけ充填。
        assert_eq!(db.get_analysis(2).unwrap().unwrap().peaks, vec![0.5]);

        // persistent_id 指定版: 入力順、未知 / 孤児 ID は省略、上書きも合成。
        let ids: Vec<String> = ["P4", "PN", "P1", "nope", "P2", "PX"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let got = db.get_analysis_by_persistent_ids(&ids, true).unwrap();
        let pids: Vec<&str> = got.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(pids, vec!["P4", "P1", "P2", "PX"]);
        assert_eq!(got[1].1.key_camelot_user.as_deref(), Some("3B"));
        assert_eq!(got[2].1.peaks, vec![0.5]);
        assert_eq!(got[3].1.key_camelot_user, None);
        let no_peaks = db.get_analysis_by_persistent_ids(&ids, false).unwrap();
        assert!(no_peaks.iter().all(|(_, a)| a.peaks.is_empty()));
    }
}

//! 解析ベクトルのキャッシュ (#213, `db/generation.rs` / `Database::get_all_analysis_cached`) と、
//! それを使う類似曲検索・スマートプレイリストの「導入前と同じ結果」を固定するテスト。
//!
//! 手動テストの項目 (Similar の前後一致 / 2 回目以降はキャッシュ / 無効化の全経路 / 別コネクション /
//! 復元 / スマートプレイリスト) を自動化したもの。参照実装は「毎回読み直す」導入前の手順。

use std::sync::Arc;

use super::tracks::CheckedTrackEdit;
use super::Database;
use crate::analyzer::similarity::{rank_similar, SimilarOpts};
use crate::library::similar::similar_hits;
use crate::models::{SimilarHit, SmartCriteria, SmartOp, SmartRule, TrackAnalysis, TrackEdit};

// ---------------------------------------------------------------------------
// フィクスチャ
// ---------------------------------------------------------------------------

/// 決定的な「それらしい」f64 (0..1、桁数の多い値)。
fn val(seed: i64, k: i64) -> f64 {
    let x = ((seed * 7919 + k * 104_729) % 100_003) as f64 / 100_003.0;
    (x * 1e9).round() / 1e9
}

fn camelot(n: i64) -> String {
    format!(
        "{}{}",
        n.rem_euclid(12) + 1,
        if n % 2 == 0 { "A" } else { "B" }
    )
}

/// 解析行の値。`vector_seed` が同じ曲は同じベクトル (= 同距離のタイ) になる。
fn analysis_row(id: i64) -> (Option<f64>, String, Option<f64>, String) {
    let bpm = if id % 11 == 0 {
        None
    } else {
        Some(100.0 + ((id * 7) % 60) as f64 + 0.5)
    };
    let energy = if id % 8 == 0 {
        None
    } else {
        Some(((id * 37) % 100) as f64 / 100.0)
    };
    let key = camelot(id * 5);
    // 13 で割った余りが同じ曲は同じベクトル (タイ)。17 の倍数はベクトル空。
    let vector = if id % 17 == 0 {
        "[]".to_string()
    } else {
        let seed = id % 13;
        let v: Vec<f64> = (0..17).map(|k| val(seed, k)).collect();
        serde_json::to_string(&v).unwrap()
    };
    (bpm, key, energy, vector)
}

fn pid(id: i64) -> String {
    format!("P{id:015}")
}

/// 曲 1..=40。9 の倍数は未解析、7 の倍数は Key 上書きあり。解析行は track_id と違う順に入れる。
/// さらに孤児の解析行 (track_id NULL) と、tracks に無い曲 (track_id 99) の解析行を混ぜる。
fn seed_library(db: &Database) {
    for id in 1..=40i64 {
        let key_user = (id % 7 == 0).then(|| camelot(id + 3));
        db.conn
            .execute(
                "INSERT INTO tracks (track_id, persistent_id, name, artist, genre, rating,
                                     play_count, key_camelot_user, file_exists)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, ?7, 1)",
                rusqlite::params![
                    id,
                    pid(id),
                    format!("Track {id}"),
                    format!("Artist {}", id % 5),
                    if id % 3 == 0 { "House" } else { "Techno" },
                    (id * 20) % 120,
                    key_user,
                ],
            )
            .unwrap();
    }
    // 41 は素数なので、(i * 17) % 41 は 1..=40 の並べ替え。
    for i in 1..=40i64 {
        let id = (i * 17) % 41;
        if id % 9 == 0 {
            continue;
        }
        insert_analysis_row(db, &pid(id), Some(id), id);
    }
    // 孤児 (track_id NULL) と、消えた曲 (99) を指す解析行。ベクトルは曲 1 と同じ。
    insert_analysis_row(db, "ORPHAN0000000001", None, 1);
    insert_analysis_row(db, "GONE000000000099", Some(99), 1);
}

fn insert_analysis_row(db: &Database, pid: &str, track_id: Option<i64>, like: i64) {
    let (bpm, key, energy, vector) = analysis_row(like);
    db.conn
        .execute(
            "INSERT INTO track_analysis
                (persistent_id, track_id, version, analyzed_at, bpm, key_camelot, key_name,
                 energy, loudness_lufs, replaygain_db, vector, peaks)
             VALUES (?1, ?2, 2, '2026-01-01T00:00:00Z', ?3, ?4, NULL, ?5, -9.5, -3.0, ?6, '[0.5]')",
            rusqlite::params![pid, track_id, bpm, key, energy, vector],
        )
        .unwrap();
}

fn library() -> Database {
    let db = Database::open_memory().unwrap();
    seed_library(&db);
    db
}

fn new_analysis(track_id: i64, like: i64) -> TrackAnalysis {
    let (bpm, key, energy, vector) = analysis_row(like);
    TrackAnalysis {
        track_id,
        version: super::analysis::ANALYSIS_VERSION,
        analyzed_at: "2026-02-02T00:00:00Z".into(),
        bpm,
        key_camelot: Some(key),
        key_name: None,
        key_camelot_user: None,
        key_camelot_file: None,
        energy,
        loudness_lufs: None,
        replaygain_db: None,
        vector: serde_json::from_str(&vector).unwrap(),
        peaks: vec![],
    }
}

fn set_key_override(db: &Database, track_id: i64, key: Option<&str>) {
    let edit = TrackEdit {
        key_camelot_user: Some(key.map(str::to_string)),
        ..Default::default()
    };
    db.update_track(track_id, &CheckedTrackEdit::new(&edit).unwrap())
        .unwrap();
}

// ---------------------------------------------------------------------------
// 参照実装 (導入前の手順)
// ---------------------------------------------------------------------------

/// 導入前の `similar_hits`: 毎回 `get_all_analysis()` を読み直し、ヒット曲を 1 件ずつ引く。
fn reference_hits(
    db: &Database,
    track_id: i64,
    opts: &SimilarOpts,
    limit: usize,
) -> Vec<SimilarHit> {
    let base = match db.get_analysis(track_id).unwrap() {
        Some(b) if !b.vector.is_empty() => b,
        _ => return Vec::new(),
    };
    let all = db.get_all_analysis().unwrap();
    let mut hits = Vec::new();
    for (tid, distance) in rank_similar(&base, &all, opts, limit) {
        if let Ok(Some(track)) = db.get_track_by_track_id(tid) {
            hits.push(SimilarHit { track, distance });
        }
    }
    hits
}

/// 比較用: 直列化 (IPC / HTTP に出る形) + 内部の行 id。
fn wire(hits: &[SimilarHit]) -> (String, Vec<i64>) {
    (
        serde_json::to_string(hits).unwrap(),
        hits.iter().map(|h| h.track.id).collect(),
    )
}

fn ids_dist(hits: &[SimilarHit]) -> Vec<(i64, f64)> {
    hits.iter()
        .map(|h| (h.track.track_id, h.distance))
        .collect()
}

fn json<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_string(v).unwrap()
}

/// キャッシュ版が非キャッシュ版と同じ内容 (行順も) であること。
fn assert_cache_fresh(db: &Database, ctx: &str) -> Arc<Vec<TrackAnalysis>> {
    let cached = db.get_all_analysis_cached().unwrap();
    assert_eq!(
        json(&*cached),
        json(&db.get_all_analysis().unwrap()),
        "{ctx}"
    );
    cached
}

fn all_opts() -> Vec<SimilarOpts> {
    let mut out = Vec::new();
    for key_compatible in [false, true] {
        for bpm_tol in [None, Some(0.05)] {
            for energy_tol in [None, Some(0.2)] {
                out.push(SimilarOpts {
                    bpm_tol,
                    key_compatible,
                    energy_tol,
                });
            }
        }
    }
    out
}

/// 基準曲: 解析あり・未解析 (9 の倍数)・ベクトル空 (17)・Key 上書き (7 の倍数)・
/// tracks に無い解析行 (99)・存在しない ID。
const BASES: [i64; 12] = [1, 2, 7, 9, 13, 14, 17, 26, 34, 99, 12345, 0];
const LIMITS: [usize; 5] = [1, 3, 10, 25, 100];

fn assert_similar_matches_reference(db: &Database, ctx: &str) {
    for opts in all_opts() {
        for base in BASES {
            for limit in LIMITS {
                let got = similar_hits(db, base, &opts, limit).unwrap();
                let want = reference_hits(db, base, &opts, limit);
                assert_eq!(
                    wire(&got),
                    wire(&want),
                    "{ctx}: base={base} limit={limit} opts={opts:?}"
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 1. Similar の前後一致
// ---------------------------------------------------------------------------

/// similar_hits (キャッシュ + まとめて取得) が、導入前の手順と (曲・距離・順序まで) 一致する。
/// Key 互換 × BPM 許容 × energy 許容 × 複数 limit × 複数の基準曲 (未解析・存在しない ID・
/// tracks に無い解析行を含む)。同距離のタイ・Key 上書き・孤児の解析行を含むデータで確かめる。
#[test]
fn similar_hits_match_reference_matrix() {
    let db = library();
    // フィクスチャの前提: タイ (同じベクトル) があり、上書き・孤児・消えた曲の行がある。
    let base = db.get_analysis(1).unwrap().unwrap();
    let all = db.get_all_analysis().unwrap();
    let ranked = rank_similar(&base, &all, &SimilarOpts::default(), 100);
    assert!(
        ranked.windows(2).any(|w| w[0].1 == w[1].1),
        "同距離のタイがあること"
    );
    assert!(
        ranked.iter().any(|(t, _)| *t == 99),
        "消えた曲の解析行も順位付けに入る"
    );
    assert!(all.iter().any(|a| a.key_camelot_user.is_some()));

    assert_similar_matches_reference(&db, "initial");
    // 2 回目 (キャッシュから) も同じ。
    assert_similar_matches_reference(&db, "warm");
    // 消えた曲 (99) はヒットとしては返らない。
    assert!(similar_hits(&db, 1, &SimilarOpts::default(), 100)
        .unwrap()
        .iter()
        .all(|h| h.track.track_id != 99));
}

// ---------------------------------------------------------------------------
// 2. 2 回目以降はキャッシュから
// ---------------------------------------------------------------------------

#[test]
fn cached_analysis_is_reused_until_a_relevant_write() {
    let db = library();
    let a = assert_cache_fresh(&db, "first");
    let b = db.get_all_analysis_cached().unwrap();
    assert!(Arc::ptr_eq(&a, &b), "連続 2 回はキャッシュから");

    // 解析に無関係な tracks の更新 (再生回数・レーティング・曲名) ではキャッシュを使い続ける。
    db.mark_played(1).unwrap();
    db.mark_skipped(2).unwrap();
    db.set_rating(3, 80).unwrap();
    db.set_rating_many(&[4, 5], 40).unwrap();
    db.conn
        .execute(
            "UPDATE tracks SET name = 'renamed', genre = 'Disco' WHERE track_id = 6",
            [],
        )
        .unwrap();
    db.set_state("playback_position", "123").unwrap();
    let c = db.get_all_analysis_cached().unwrap();
    assert!(Arc::ptr_eq(&a, &c), "解析に無関係な書き込みでは捨てない");

    // 関係する書き込みの後は読み直し、内容は非キャッシュ版と同じ。
    db.upsert_analysis(&pid(9), &new_analysis(9, 1)).unwrap();
    let d = assert_cache_fresh(&db, "after upsert");
    assert!(!Arc::ptr_eq(&a, &d));
    assert!(d.iter().any(|x| x.track_id == 9));
    let e = db.get_all_analysis_cached().unwrap();
    assert!(Arc::ptr_eq(&d, &e));
}

// ---------------------------------------------------------------------------
// 3. 無効化の全経路
// ---------------------------------------------------------------------------

#[test]
fn analysis_cache_invalidates_on_every_write_path() {
    let db = library();
    let mut prev = assert_cache_fresh(&db, "initial");
    fn step(db: &Database, prev: &mut Arc<Vec<TrackAnalysis>>, ctx: &str) {
        let now = assert_cache_fresh(db, ctx);
        assert!(!Arc::ptr_eq(prev, &now), "{ctx}: 読み直していない");
        let again = db.get_all_analysis_cached().unwrap();
        assert!(Arc::ptr_eq(&now, &again), "{ctx}: 2 回目はキャッシュ");
        *prev = now;
    }

    // 解析ワーカの upsert (新規: 未解析だった曲 18)。
    db.upsert_analysis(&pid(18), &new_analysis(18, 4)).unwrap();
    step(&db, &mut prev, "upsert new");
    // 再解析 (既存行の更新)。
    db.upsert_analysis(&pid(2), &new_analysis(2, 5)).unwrap();
    step(&db, &mut prev, "re-analysis");
    // 生 SQL (LAN API / 同期) の track_analysis UPDATE / DELETE。
    db.conn
        .execute(
            "UPDATE track_analysis SET vector = '[1,1,1]' WHERE persistent_id = ?1",
            [pid(4)],
        )
        .unwrap();
    step(&db, &mut prev, "raw update");
    db.conn
        .execute(
            "DELETE FROM track_analysis WHERE persistent_id = ?1",
            [pid(5)],
        )
        .unwrap();
    step(&db, &mut prev, "raw delete");
    // Key 上書き (Get Info の編集と同じ関数)。設定・解除。
    set_key_override(&db, 3, Some("12B"));
    step(&db, &mut prev, "key override set");
    assert!(prev
        .iter()
        .any(|a| a.track_id == 3 && a.key_camelot_user.as_deref() == Some("12B")));
    set_key_override(&db, 7, None);
    step(&db, &mut prev, "key override cleared");
    // 生 SQL での Key 上書き。
    db.conn
        .execute(
            "UPDATE tracks SET key_camelot_user = '1A' WHERE track_id = 8",
            [],
        )
        .unwrap();
    step(&db, &mut prev, "raw key override");
    // 曲の削除 (ライブラリから削除と同じ経路。解析行もカスケードで消える)。
    assert_eq!(db.delete_tracks(&[10]).unwrap(), vec![10]);
    step(&db, &mut prev, "delete_tracks");
    assert!(prev.iter().all(|a| a.track_id != 10));
    // 消えた曲 (99) を指していた解析行に、同じ track_id の曲が追加された (上書きが結合される)。
    db.conn
        .execute(
            "INSERT INTO tracks (track_id, persistent_id, name, key_camelot_user, file_exists)
             VALUES (99, 'NEW0000000000099', 'x', '2B', 1)",
            [],
        )
        .unwrap();
    step(&db, &mut prev, "tracks insert");
    assert!(prev
        .iter()
        .any(|a| a.track_id == 99 && a.key_camelot_user.as_deref() == Some("2B")));
    // インポートの終わりに走る track_id の張り直し (track_analysis 全行の UPDATE)。
    // persistent_id の一致しない 99 の解析行は track_id NULL (孤児) になり、一覧から消える。
    db.begin_import().unwrap();
    db.finish_import().unwrap();
    step(&db, &mut prev, "finish_import");
    assert!(prev.iter().all(|a| a.track_id != 99));
    // 復元 (DB ファイル差し替え) 相当: エポックが進めば必ず読み直す。
    super::generation::bump_epoch();
    step(&db, &mut prev, "bump_epoch");
    // どの段階でも Similar は導入前と一致する。
    assert_similar_matches_reference(&db, "after writes");
}

/// 何も変わらない書き直し (同じ XML の再インポート + finish_import の track_id 張り直し、
/// 同期の再取り寄せと同じ「同じ解析値の upsert」、同じ Key 上書きの保存) ではキャッシュを捨てない。
#[test]
fn rewriting_same_values_keeps_analysis_cache() {
    use std::collections::HashSet;

    use crate::itunes_xml::parser::{PlistValue, RawTrack};

    let raw_track = |id: i64| {
        let mut raw = RawTrack::default();
        let mut s = |k: &str, v: String| {
            raw.fields.insert(k.to_string(), PlistValue::Str(v));
        };
        s("Persistent ID", pid(id));
        s("Name", format!("Track {id}"));
        s("Artist", format!("Artist {}", id % 5));
        s("Genre", "House".into());
        s("Date Modified", "2026-01-01T00:00:00Z".into());
        s("Location", format!("file:///music/{id}.flac"));
        raw.fields.insert("Track ID".into(), PlistValue::Int(id));
        raw
    };
    let raws: Vec<_> = (1..=20).map(raw_track).collect();
    let paths: Vec<String> = (1..=20).map(|id| format!("/music/{id}.flac")).collect();
    let import = |db: &Database| {
        let mut pids = HashSet::new();
        let mut claimed = HashSet::new();
        db.begin_import().unwrap();
        for (raw, path) in raws.iter().zip(&paths) {
            db.insert_track(raw, path, true, &mut pids, &mut claimed)
                .unwrap();
        }
        db.finish_import().unwrap();
    };

    let db = Database::open_memory().unwrap();
    import(&db);
    for id in 1..=20 {
        if id % 9 != 0 {
            db.upsert_analysis(&pid(id), &new_analysis(id, id)).unwrap();
        }
    }
    set_key_override(&db, 7, Some("3B"));
    let a = assert_cache_fresh(&db, "warm");
    assert_eq!(a.len(), 18);

    // 同じ XML をもう一度インポート (既存曲の UPDATE + finish_import の全行 UPDATE)。
    import(&db);
    let b = db.get_all_analysis_cached().unwrap();
    assert!(Arc::ptr_eq(&a, &b), "同じ内容の再インポートで捨てない");
    assert_eq!(json(&*b), json(&db.get_all_analysis().unwrap()));

    // 同期の再取り寄せ相当: 同じ解析値で upsert_analysis。
    for id in 1..=20 {
        if id % 9 != 0 {
            db.upsert_analysis(&pid(id), &new_analysis(id, id)).unwrap();
        }
    }
    // 同じ Key 上書きを保存し直す / 上書きの無い曲で解除する。
    set_key_override(&db, 7, Some("3B"));
    set_key_override(&db, 8, None);
    let c = db.get_all_analysis_cached().unwrap();
    assert!(Arc::ptr_eq(&a, &c), "同じ値の upsert / Key 保存で捨てない");
    assert_eq!(json(&*c), json(&db.get_all_analysis().unwrap()));

    // 値が変われば読み直す。
    db.upsert_analysis(&pid(2), &new_analysis(2, 5)).unwrap();
    let d = assert_cache_fresh(&db, "changed upsert");
    assert!(!Arc::ptr_eq(&a, &d));
    set_key_override(&db, 7, Some("4B"));
    let e = assert_cache_fresh(&db, "changed key");
    assert!(!Arc::ptr_eq(&d, &e));
}

/// トランザクションの中で読んだ (コミット前の) 内容は覚えない。ロールバックしたら元の内容。
#[test]
fn uncommitted_reads_are_not_cached() {
    let db = library();
    let before = assert_cache_fresh(&db, "before");
    {
        let tx = db.write_txn().unwrap();
        tx.execute(
            "DELETE FROM track_analysis WHERE persistent_id = ?1",
            [pid(1)],
        )
        .unwrap();
        let inside = db.get_all_analysis_cached().unwrap();
        assert!(
            inside.iter().all(|a| a.track_id != 1),
            "自分の書き込みは見える"
        );
        // tx を drop = rollback
    }
    let after = assert_cache_fresh(&db, "after rollback");
    assert!(after.iter().any(|a| a.track_id == 1));
    assert!(
        Arc::ptr_eq(&before, &after),
        "ロールバック後は元のエントリが使える"
    );
}

/// 古い DB (cache_generation とトリガが無い) でも動く (キャッシュはしない)。
#[test]
fn works_without_generation_table() {
    let db = library();
    db.conn
        .execute_batch(
            "DROP TRIGGER cg_analysis_insert; DROP TRIGGER cg_analysis_update_v2;
             DROP TRIGGER cg_analysis_delete; DROP TRIGGER cg_tracks_insert;
             DROP TRIGGER cg_tracks_delete; DROP TRIGGER cg_tracks_update_analysis_v3;
             DROP TABLE cache_generation;",
        )
        .unwrap();
    let a = assert_cache_fresh(&db, "no table");
    let b = db.get_all_analysis_cached().unwrap();
    assert!(!Arc::ptr_eq(&a, &b), "世代が読めないときはキャッシュしない");
    db.upsert_analysis(&pid(9), &new_analysis(9, 1)).unwrap();
    assert_cache_fresh(&db, "no table, after write");
    assert_similar_matches_reference(&db, "no table");
    // install し直せば (次の migrate) またキャッシュされる。
    super::generation::install(&db.conn).unwrap();
    let c = db.get_all_analysis_cached().unwrap();
    let d = db.get_all_analysis_cached().unwrap();
    assert!(Arc::ptr_eq(&c, &d));
}

// ---------------------------------------------------------------------------
// 4. 利用者から見た反映
// ---------------------------------------------------------------------------

fn hit_ids(db: &Database, base: i64, opts: &SimilarOpts) -> Vec<i64> {
    similar_hits(db, base, opts, 100)
        .unwrap()
        .into_iter()
        .map(|h| h.track.track_id)
        .collect()
}

/// Key 互換の Similar は、手動の上書き > ファイルのキー > 解析値 の順で最初にあるキーで絞る
/// (基準の曲も候補も)。ファイルのキーが変わればキャッシュからではなく新しい値で答える。
#[test]
fn similar_key_filter_uses_override_then_file_key_then_analysis() {
    let db = Database::open_memory().unwrap();
    db.conn
        .execute_batch(
            "INSERT INTO tracks (track_id, persistent_id, name, file_exists)
             VALUES (1, 'P1', 'base', 1), (2, 'P2', 'near', 1), (3, 'P3', 'far', 1);
             INSERT INTO track_analysis
                 (persistent_id, track_id, version, analyzed_at, key_camelot, vector)
             VALUES ('P1', 1, 2, 't', '8A', '[0.0]'), ('P2', 2, 2, 't', '8A', '[0.1]'),
                    ('P3', 3, 2, 't', '3B', '[0.2]');",
        )
        .unwrap();
    let hits = || {
        let keyed = SimilarOpts {
            key_compatible: true,
            ..Default::default()
        };
        hit_ids(&db, 1, &keyed)
    };
    let set_file_key = |id: i64, key: &str| {
        db.conn
            .execute(
                "UPDATE tracks SET key_camelot_file = ?2 WHERE track_id = ?1",
                rusqlite::params![id, key],
            )
            .unwrap();
    };
    assert_eq!(hits(), vec![2]);
    set_file_key(2, "3B");
    set_file_key(3, "8A");
    assert_eq!(hits(), vec![3]);
    set_key_override(&db, 3, Some("3B"));
    assert_eq!(hits(), Vec::<i64>::new());
    set_file_key(1, "3B");
    assert_eq!(hits(), vec![2, 3]);
}

/// 未解析の曲を解析すると他の曲の Similar に出る / Key 上書きが Key 互換の Similar と
/// get_all_analyses (AnalysisSummary の実効 Key) に反映される / 削除した曲は Similar から消える。
// `commands::{analysis,backup}` はデスクトップ (`desktop` feature) だけにある。
#[cfg(feature = "desktop")]
#[test]
fn similar_and_summaries_follow_library_changes() {
    use crate::commands::analysis::all_analysis_summaries;
    let db = library();
    let plain = SimilarOpts::default();
    let keyed = SimilarOpts {
        key_compatible: true,
        ..Default::default()
    };
    // 温めておく。
    assert!(!hit_ids(&db, 1, &plain).is_empty());
    let summaries_before = all_analysis_summaries(&db).unwrap();
    assert!(summaries_before.iter().all(|s| s.track_id != 9));

    // 未解析の曲 9 を、曲 1 と同じベクトルで解析 → 曲 1 の Similar の先頭 (距離 0) に出る。
    assert!(!hit_ids(&db, 1, &plain).contains(&9));
    db.upsert_analysis(&pid(9), &new_analysis(9, 1)).unwrap();
    let hits = similar_hits(&db, 1, &plain, 100).unwrap();
    assert!(hits
        .iter()
        .any(|h| h.track.track_id == 9 && h.distance == 0.0));
    assert_eq!(
        ids_dist(&hits),
        ids_dist(&reference_hits(&db, 1, &plain, 100))
    );
    let s9 = all_analysis_summaries(&db)
        .unwrap()
        .into_iter()
        .find(|s| s.track_id == 9)
        .expect("解析した曲が get_all_analyses に出る");
    assert!(s9.has_vector);

    // Key 上書き: 曲 9 の解析キーは曲 1 と同じなので Key 互換に入る。互換でないキーに上書きすると消え、
    // 戻すとまた入る。
    let base_key = db
        .get_analysis(1)
        .unwrap()
        .unwrap()
        .effective_key_camelot()
        .unwrap()
        .to_string();
    assert!(hit_ids(&db, 1, &keyed).contains(&9));
    let far = crate::analyzer::similarity::normalize_key_to_camelot(&base_key)
        .map(|k| {
            // 同じ番号の反対 (A↔B) は互換なので、番号を 6 ずらして非互換にする。
            let n: i64 = k[..k.len() - 1].parse().unwrap();
            format!("{}{}", (n + 5) % 12 + 1, &k[k.len() - 1..])
        })
        .unwrap();
    set_key_override(&db, 9, Some(&far));
    assert!(
        !hit_ids(&db, 1, &keyed).contains(&9),
        "非互換に上書きしたら消える"
    );
    assert!(hit_ids(&db, 1, &plain).contains(&9), "Key 互換オフなら残る");
    assert_eq!(
        ids_dist(&similar_hits(&db, 1, &keyed, 100).unwrap()),
        ids_dist(&reference_hits(&db, 1, &keyed, 100))
    );
    let s9 = all_analysis_summaries(&db)
        .unwrap()
        .into_iter()
        .find(|s| s.track_id == 9)
        .unwrap();
    assert_eq!(
        s9.key_camelot_user.as_deref(),
        Some(far.as_str()),
        "実効 Key = 上書き"
    );
    assert_eq!(
        s9.key_camelot.as_deref(),
        Some(base_key.as_str()),
        "解析値はそのまま"
    );
    set_key_override(&db, 9, None);
    assert!(hit_ids(&db, 1, &keyed).contains(&9), "上書きを外せば戻る");

    // 削除した曲は Similar からも get_all_analyses からも消える。
    db.delete_tracks(&[9]).unwrap();
    assert!(!hit_ids(&db, 1, &plain).contains(&9));
    assert!(all_analysis_summaries(&db)
        .unwrap()
        .iter()
        .all(|s| s.track_id != 9));
    assert_similar_matches_reference(&db, "after delete");
}

/// AnalysisSummary は TrackAnalysis から vector を除き hasVector を足しただけ (行順も同じ)。
// `commands::{analysis,backup}` はデスクトップ (`desktop` feature) だけにある。
#[cfg(feature = "desktop")]
#[test]
fn analysis_summaries_match_full_rows() {
    use crate::commands::analysis::all_analysis_summaries;
    let db = library();
    let full = db.get_all_analysis().unwrap();
    let summaries = all_analysis_summaries(&db).unwrap();
    assert_eq!(full.len(), summaries.len());
    for (a, s) in full.iter().zip(&summaries) {
        let mut want = serde_json::to_value(a).unwrap();
        let obj = want.as_object_mut().unwrap();
        let vector = obj.remove("vector").unwrap();
        obj.insert(
            "hasVector".into(),
            serde_json::Value::Bool(!vector.as_array().unwrap().is_empty()),
        );
        assert_eq!(serde_json::to_value(s).unwrap(), want);
    }
    assert!(
        summaries.iter().any(|s| !s.has_vector),
        "ベクトル空の行を含む"
    );
    assert!(summaries.iter().any(|s| s.key_camelot_user.is_some()));
}

// ---------------------------------------------------------------------------
// 5. 別コネクション (ファイルの DB)
// ---------------------------------------------------------------------------

#[test]
fn file_db_cache_is_shared_across_connections_and_sees_their_writes() {
    let dir = tempfile::tempdir().unwrap();
    let a = Database::open(dir.path()).unwrap();
    seed_library(&a);
    let b = Database::open(dir.path()).unwrap();

    let ca = a.get_all_analysis_cached().unwrap();
    let cb = b.get_all_analysis_cached().unwrap();
    assert!(
        Arc::ptr_eq(&ca, &cb),
        "書いていなければ別コネクションでも同じキャッシュ"
    );
    // 3 本目 (API のコネクション = 一覧キャッシュを使わない) でも解析キャッシュは共用。
    let api = Database::open(dir.path()).unwrap().bypass_list_cache();
    assert!(Arc::ptr_eq(&ca, &api.get_all_analysis_cached().unwrap()));
    // 解析に無関係な書き込み (別コネクション) では捨てない。
    b.mark_played(1).unwrap();
    assert!(Arc::ptr_eq(&ca, &a.get_all_analysis_cached().unwrap()));

    // b で解析 → a から見て新しい内容。
    assert!(!hit_ids(&a, 1, &SimilarOpts::default()).contains(&9));
    b.upsert_analysis(&pid(9), &new_analysis(9, 1)).unwrap();
    let ca2 = assert_cache_fresh(&a, "after write on b");
    assert!(!Arc::ptr_eq(&ca, &ca2));
    assert!(hit_ids(&a, 1, &SimilarOpts::default()).contains(&9));
    assert!(Arc::ptr_eq(&ca2, &b.get_all_analysis_cached().unwrap()));

    // アプリの外 (hook も Database も通らない素のコネクション) の書き込みもトリガで気づく。
    let outside = rusqlite::Connection::open(dir.path().join("library.db")).unwrap();
    outside
        .execute(
            "DELETE FROM track_analysis WHERE persistent_id = ?1",
            [pid(9)],
        )
        .unwrap();
    assert_cache_fresh(&a, "after outside write");
    assert!(!hit_ids(&a, 1, &SimilarOpts::default()).contains(&9));
    assert_similar_matches_reference(&b, "file db");
}

/// `read_txn` のスナップショットで読む間は、別コネクションが後から読んで覚えた (スナップショットより
/// 新しい) 行を返さない。C の計算の途中 (世代を読んだ後・行を読む前) に B の書き込みを挟み、
/// 「古い世代のキーで新しい行を覚える」状況も作る。
#[test]
fn read_snapshot_never_sees_newer_cached_rows() {
    let dir = tempfile::tempdir().unwrap();
    let a = Database::open(dir.path()).unwrap();
    seed_library(&a);
    let b = Database::open(dir.path()).unwrap();
    let c = Database::open(dir.path()).unwrap();

    let snapshot_rows = json(&a.get_all_analysis().unwrap());
    let tx = a.read_txn().unwrap();
    // DEFERRED なので最初の読み取りでスナップショットが決まる。
    assert_eq!(json(&*a.get_all_analysis_cached().unwrap()), snapshot_rows);

    // C が世代 G を読んだ直後に B が解析を追加 (G+1) し、C はその後の行を読む。
    super::analysis::BEFORE_ANALYSIS_LOAD.with(|h| {
        *h.borrow_mut() = Some(Box::new(move || {
            b.upsert_analysis(&pid(9), &new_analysis(9, 1)).unwrap();
        }));
    });
    let from_c = c.get_all_analysis_cached().unwrap();
    assert!(
        from_c.iter().any(|x| x.track_id == 9),
        "C は B の書き込み後の行を読んでいる"
    );
    // ほかの自動コミットの読み手でキャッシュを埋める。
    let fresh = assert_cache_fresh(&c, "c after b's write");
    assert!(fresh.iter().any(|x| x.track_id == 9));

    // A はスナップショットの内容のまま (キャッシュの新しい行を返さない)。
    let in_tx = a.get_all_analysis_cached().unwrap();
    assert_eq!(json(&*in_tx), snapshot_rows, "スナップショット中は時点の行");
    assert!(in_tx.iter().all(|x| x.track_id != 9));
    drop(tx);
    // スナップショットを抜ければ最新 (キャッシュ) を使う。
    let after = assert_cache_fresh(&a, "after snapshot");
    assert!(Arc::ptr_eq(&after, &fresh));
}

/// 世代を読んでから行を読むまでの間に書き込みが入ったら、その行を古い世代のキーで覚えない。
#[test]
fn write_between_generation_read_and_load_is_not_cached_under_old_key() {
    let dir = tempfile::tempdir().unwrap();
    let a = Database::open(dir.path()).unwrap();
    seed_library(&a);
    let b = Database::open(dir.path()).unwrap();
    let old_key = super::generation::current(&a.conn, "analysis").unwrap();

    super::analysis::BEFORE_ANALYSIS_LOAD.with(|h| {
        *h.borrow_mut() = Some(Box::new(move || {
            b.upsert_analysis(&pid(9), &new_analysis(9, 1)).unwrap();
        }));
    });
    let raced = a.get_all_analysis_cached().unwrap();
    assert!(raced.iter().any(|x| x.track_id == 9));
    assert_ne!(
        a.analysis_cache.stored_key(),
        Some(old_key),
        "書き込みを挟んだ計算結果を古い世代で覚えない"
    );

    // 以後の読み出しは今の内容で、次からはキャッシュが効く。
    let next = assert_cache_fresh(&a, "after race");
    assert!(next.iter().any(|x| x.track_id == 9));
    assert!(
        !Arc::ptr_eq(&raced, &next),
        "挟まれた計算の結果は覚えていない"
    );
    let new_key = super::generation::current(&a.conn, "analysis").unwrap();
    assert!(new_key.value > old_key.value);
    assert_eq!(a.analysis_cache.stored_key(), Some(new_key));
    assert!(Arc::ptr_eq(&next, &a.get_all_analysis_cached().unwrap()));
}

// ---------------------------------------------------------------------------
// 6. 復元
// ---------------------------------------------------------------------------

fn energy_rule(min: &str) -> SmartCriteria {
    SmartCriteria {
        match_all: true,
        rules: vec![SmartRule {
            field: "energy".into(),
            op: SmartOp::Gte,
            value: min.into(),
        }],
        groups: vec![],
        limit: None,
        sort_by: None,
        sort_desc: false,
        then_by: Vec::new(),
    }
}

fn smart_ids(db: &Database, playlist_id: i64) -> Vec<i64> {
    db.get_playlist_track_ids_filtered(playlist_id, None, None, None)
        .unwrap()
}

/// キャッシュを全部捨てて評価した結果 (参照)。
fn smart_ids_uncached(db: &Database, playlist_id: i64) -> Vec<i64> {
    db.drop_list_cache();
    db.analysis_cache.clear();
    smart_ids(db, playlist_id)
}

/// 実際の復元経路 (`restore_library_file`) で DB を差し替えたあと、Similar とスマートプレイリストが
/// 復元後の内容になる。バックアップ後に書いて世代が進み、復元で世代が戻り、さらに別の書き込みで
/// 「キャッシュしたときと同じ (uid, 世代値)」になっても古い結果を返さない。
// `commands::{analysis,backup}` はデスクトップ (`desktop` feature) だけにある。
#[cfg(feature = "desktop")]
#[test]
fn restore_replaces_cached_results() {
    let live = tempfile::tempdir().unwrap();
    let backups = tempfile::tempdir().unwrap();
    let backup = backups.path().join("library-20260101-000000.db");
    let plain = SimilarOpts::default();

    let db = Database::open(live.path()).unwrap();
    seed_library(&db);
    db.conn
        .execute(
            "INSERT INTO playlists (playlist_id, persistent_id, name, is_folder) VALUES (50, 'PL50', 'Energy', 0)",
            [],
        )
        .unwrap();
    db.set_smart_criteria(50, &energy_rule("0.9")).unwrap();
    // バックアップ時点 (C0): 曲 9 は未解析。
    db.backup_to(&backup).unwrap();
    let c0_hits = similar_hits(&db, 1, &plain, 100).unwrap();
    let c0_smart = smart_ids_uncached(&db, 50);
    let g0 = super::generation::current(&db.conn, "analysis").unwrap();

    // 書き込み w1 (C1): 曲 9 を曲 1 と同じベクトル・energy 0.95 で解析 → Similar の先頭・スマートに入る。
    let mut w1 = new_analysis(9, 1);
    w1.energy = Some(0.95);
    db.upsert_analysis(&pid(9), &w1).unwrap();
    db.settle_list_cache();
    let c1_hits = similar_hits(&db, 1, &plain, 100).unwrap();
    assert!(hit_ids(&db, 1, &plain).contains(&9));
    assert!(smart_ids(&db, 50).contains(&9), "キャッシュさせる");
    let g1 = super::generation::current(&db.conn, "analysis").unwrap();
    assert_eq!(g1.value, g0.value + 1);
    drop(db);

    // 復元 (C0 に戻る)。
    crate::commands::backup::restore_library_file(live.path(), &backup).unwrap();
    let db = Database::open(live.path()).unwrap();
    assert_eq!(
        wire(&similar_hits(&db, 1, &plain, 100).unwrap()),
        wire(&c0_hits)
    );
    assert_eq!(smart_ids(&db, 50), c0_smart);
    assert!(!smart_ids(&db, 50).contains(&9));
    let restored = super::generation::current(&db.conn, "analysis").unwrap();
    assert_eq!(
        (restored.uid, restored.value),
        (g0.uid, g0.value),
        "世代は戻る"
    );

    // 別の書き込み w2 (C2): 曲 9 を別のベクトル・低い energy で解析。世代値は C1 と同じになる。
    let mut w2 = new_analysis(9, 6);
    w2.energy = Some(0.1);
    db.upsert_analysis(&pid(9), &w2).unwrap();
    let g2 = super::generation::current(&db.conn, "analysis").unwrap();
    assert_eq!(
        (g2.uid, g2.value),
        (g1.uid, g1.value),
        "(uid, 世代値) がキャッシュ時と一致する"
    );
    assert_ne!(g2.epoch, g1.epoch, "エポックで区別する");
    let c2_hits = similar_hits(&db, 1, &plain, 100).unwrap();
    assert_ne!(
        wire(&c2_hits),
        wire(&c1_hits),
        "C1 のキャッシュを返していない"
    );
    assert_eq!(wire(&c2_hits), wire(&reference_hits(&db, 1, &plain, 100)));
    assert_cache_fresh(&db, "after restore + w2");
    db.settle_list_cache();
    assert!(!smart_ids(&db, 50).contains(&9));
    assert_eq!(smart_ids(&db, 50), smart_ids_uncached(&db, 50));
}

// ---------------------------------------------------------------------------
// 8. スマートプレイリスト (既存テストに無い項目だけ)
// ---------------------------------------------------------------------------

/// ページ長を変えても、ページの連結 == ID 列 == 件数 (重複・欠落なし)。並び順も変えて確かめる。
/// (既存の windowed_list_smart_playlist_count_and_ids_match_pages はページ長 4 のみ)
#[test]
fn smart_playlist_paging_has_no_gaps_for_any_page_size() {
    let db = library();
    db.conn
        .execute(
            "INSERT INTO playlists (playlist_id, persistent_id, name, is_folder) VALUES (50, 'PL50', 'Energy', 0)",
            [],
        )
        .unwrap();
    db.set_smart_criteria(50, &energy_rule("0.3")).unwrap();
    db.settle_list_cache();
    for (field, order) in [
        (None, None),
        (Some("name"), Some("asc")),
        (Some("energy"), Some("desc")),
        (Some("bpm"), Some("asc")),
        (Some("key"), Some("asc")),
    ] {
        let ids = db
            .get_playlist_track_ids_filtered(50, None, field, order)
            .unwrap();
        let count = db.count_playlist_tracks_filtered(50, None).unwrap();
        assert_eq!(ids.len() as i64, count);
        let mut uniq = ids.clone();
        uniq.sort_unstable();
        uniq.dedup();
        assert_eq!(uniq.len(), ids.len(), "重複なし");
        for page in [1i64, 2, 3, 7, 25, 1000] {
            let mut got = Vec::new();
            let mut offset = 0;
            loop {
                let rows = db
                    .get_smart_playlist_tracks_filtered(50, None, page, offset, field, order)
                    .unwrap();
                if rows.is_empty() {
                    break;
                }
                offset += rows.len() as i64;
                got.extend(rows.into_iter().map(|t| t.track_id));
            }
            assert_eq!(got, ids, "page={page} sort={field:?} {order:?}");
        }
    }
}

/// 解析の更新 (Energy 条件)・Key 上書き (Key 条件)・criteria の編集・曲の削除のあと、
/// 覚えていた列ではなく新しい内容を返す。
#[test]
fn smart_playlist_follows_energy_key_criteria_and_delete() {
    let db = library();
    db.conn
        .execute_batch(
            "INSERT INTO playlists (playlist_id, persistent_id, name, is_folder) VALUES
               (50, 'PL50', 'Energy', 0), (51, 'PL51', 'Key', 0);",
        )
        .unwrap();
    db.set_smart_criteria(50, &energy_rule("0.9")).unwrap();
    let mut key_rule = energy_rule("");
    key_rule.rules = vec![SmartRule {
        field: "key".into(),
        op: SmartOp::Is,
        value: "12B".into(),
    }];
    db.set_smart_criteria(51, &key_rule).unwrap();

    let check = |db: &Database, ctx: &str| {
        let e = smart_ids(db, 50);
        let k = smart_ids(db, 51);
        let (e2, k2) = (smart_ids_uncached(db, 50), smart_ids_uncached(db, 51));
        assert_eq!((&e, &k), (&e2, &k2), "{ctx}");
        db.settle_list_cache();
        // 覚えさせる。
        assert_eq!(smart_ids(db, 50), e);
        assert_eq!(smart_ids(db, 51), k);
        (e, k)
    };

    let (e, k) = check(&db, "initial");
    assert!(!e.contains(&9) && !e.contains(&2));
    assert!(!k.contains(&4));

    // Energy 条件: 未解析の曲 9 を高 energy で解析 → 入る。曲 2 を高 energy で再解析 → 入る。
    let mut a9 = new_analysis(9, 1);
    a9.energy = Some(0.95);
    db.upsert_analysis(&pid(9), &a9).unwrap();
    let mut a2 = new_analysis(2, 2);
    a2.energy = Some(0.99);
    db.upsert_analysis(&pid(2), &a2).unwrap();
    let (e, _) = check(&db, "energy up");
    assert!(e.contains(&9) && e.contains(&2));
    // 再解析で energy が下がる → 外れる。
    a2.energy = Some(0.1);
    db.upsert_analysis(&pid(2), &a2).unwrap();
    let (e, _) = check(&db, "energy down");
    assert!(!e.contains(&2));

    // Key 条件: Key 上書きで入る / 外れる。
    set_key_override(&db, 4, Some("12B"));
    let (_, k) = check(&db, "key override set");
    assert!(k.contains(&4));
    set_key_override(&db, 4, None);
    let (_, k) = check(&db, "key override cleared");
    assert!(!k.contains(&4));

    // criteria の編集 (しきい値を下げる) で増える。
    let before = smart_ids(&db, 50).len();
    db.set_smart_criteria(50, &energy_rule("0.5")).unwrap();
    let (e, _) = check(&db, "criteria edit");
    assert!(e.len() > before);

    // 曲の削除で消える。
    let victim = e[0];
    db.delete_tracks(&[victim]).unwrap();
    let (e, _) = check(&db, "delete");
    assert!(!e.contains(&victim));
}

// ---------------------------------------------------------------------------
// 13. 計測 (通常のテストでは走らせない)
// ---------------------------------------------------------------------------

/// `cargo test --lib -- --ignored --nocapture analysis_cache_bench`
/// (`--release` でも測る)。40,000 曲 (全曲に解析行、17 次元のベクトル) の tempdir のファイル DB で、
/// トリガのオーバーヘッド (A/B)・Similar・get_all_analyses 相当・スマートプレイリストを測る。
// `commands::{analysis,backup}` はデスクトップ (`desktop` feature) だけにある。
#[cfg(feature = "desktop")]
#[test]
#[ignore]
fn analysis_cache_bench() {
    use std::collections::HashSet;
    use std::time::Instant;

    const N: i64 = 40_000;
    let ms = |t: Instant| t.elapsed().as_secs_f64() * 1000.0;
    let median = |mut v: Vec<f64>| {
        v.sort_by(f64::total_cmp);
        v[v.len() / 2]
    };
    let drop_triggers = |db: &Database| {
        db.conn
            .execute_batch(
                "DROP TRIGGER cg_analysis_insert; DROP TRIGGER cg_analysis_update_v2;
                 DROP TRIGGER cg_analysis_delete; DROP TRIGGER cg_tracks_insert;
                 DROP TRIGGER cg_tracks_delete; DROP TRIGGER cg_tracks_update_analysis_v3;",
            )
            .unwrap();
    };
    let raw_track = |id: i64| {
        use crate::itunes_xml::parser::{PlistValue, RawTrack};
        let mut raw = RawTrack::default();
        let mut s = |k: &str, v: String| {
            raw.fields.insert(k.to_string(), PlistValue::Str(v));
        };
        s(
            "Persistent ID",
            format!("{:016X}", 0xA000_0000_0000u64 + id as u64),
        );
        s(
            "Name",
            format!("Track {} of the {} mix", (id * 7919) % N, id % 97),
        );
        s("Artist", format!("Artist {}", (id * 31) % 3152));
        s("Album", format!("Album {}", (id * 17) % 5210));
        s("Genre", "House Techno".into());
        s(
            "Location",
            format!("file:///music/a{}/b{}/{id}.flac", id % 3152, id % 5210),
        );
        raw.fields.insert("Track ID".into(), PlistValue::Int(id));
        raw.fields
            .insert("Bit Rate".into(), PlistValue::Int(1000 + id % 7));
        raw
    };
    let analysis_for = |id: i64| {
        let v: Vec<f64> = (0..17).map(|k| val(id, k)).collect();
        TrackAnalysis {
            track_id: id,
            version: super::analysis::ANALYSIS_VERSION,
            analyzed_at: "2026-01-01T00:00:00Z".into(),
            bpm: Some(100.0 + val(id, 99) * 60.0),
            key_camelot: Some(camelot(id)),
            key_name: None,
            key_camelot_user: None,
            key_camelot_file: None,
            energy: Some(val(id, 98)),
            loudness_lufs: Some(-9.0),
            replaygain_db: Some(-3.0),
            vector: v,
            peaks: (0..160).map(|k| val(id, k + 200) as f32).collect(),
        }
    };
    let raws: Vec<_> = (1..=N).map(raw_track).collect();
    // 実際のインポートと同じく、Location を解決したパスも渡す (空だと location での照合が全件に当たる)。
    let paths: Vec<String> = (1..=N)
        .map(|id| format!("/music/a{}/b{}/{id}.flac", id % 3152, id % 5210))
        .collect();
    let import = |db: &Database| {
        let mut pids = HashSet::new();
        let mut claimed = HashSet::new();
        db.begin_import().unwrap();
        for (raw, path) in raws.iter().zip(&paths) {
            db.insert_track(raw, path, true, &mut pids, &mut claimed)
                .unwrap();
        }
        db.finish_import().unwrap();
    };

    // A (トリガなし) と B (トリガあり) を A,B,A,B,A,B の順に交互に走らせ、順序の偏り
    // (ページキャッシュ・CPU のクロック・他プロセスの負荷の時間変化) を打ち消す。各回の生の値も出す。
    println!("== トリガのオーバーヘッド ({N} 曲, A/B 交互に各 3 回) ==");
    let mut results: [Vec<[f64; 5]>; 2] = [vec![], vec![]];
    for round in 1..=3 {
        for triggers in [false, true] {
            let label = if triggers {
                "B トリガあり"
            } else {
                "A トリガなし"
            };
            let dir = tempfile::tempdir().unwrap();
            let db = Database::open(dir.path()).unwrap();
            if !triggers {
                drop_triggers(&db);
            }
            // insert_track の location による照合は、PID が一致しない新規曲で tracks を全件走査する
            // (インデックスが無い。#296 Medium-5 の既知の O(N^2))。トリガの差だけを見たいので、
            // A / B どちらにも計測用のインデックスを張っておく。
            db.conn
                .execute_batch(
                    "CREATE INDEX bench_loc_raw ON tracks(location_raw);
                     CREATE INDEX bench_loc_path ON tracks(location_path);",
                )
                .unwrap();
            // (i) iTunes XML インポート (新規 → 再インポート)。
            let t = Instant::now();
            import(&db);
            let imp = ms(t);
            let t = Instant::now();
            import(&db);
            let reimp = ms(t);
            // (iii) 解析ワーカと同じ呼び方 (1 曲ずつ autocommit) の upsert_analysis。
            let t = Instant::now();
            for id in 1..=N {
                let pid = format!("{:016X}", 0xA000_0000_0000u64 + id as u64);
                db.upsert_analysis(&pid, &analysis_for(id)).unwrap();
            }
            let up = ms(t);
            // (iv) 同じ解析値での upsert_analysis (同期の再取り寄せと同じ。WHEN 句で世代は進まない)。
            let g0 = super::generation::current(&db.conn, "analysis").map(|g| g.value);
            let t = Instant::now();
            for id in 1..=N {
                let pid = format!("{:016X}", 0xA000_0000_0000u64 + id as u64);
                db.upsert_analysis(&pid, &analysis_for(id)).unwrap();
            }
            let up_same = ms(t);
            assert_eq!(
                super::generation::current(&db.conn, "analysis").map(|g| g.value),
                g0,
                "同値 upsert で世代が進んだ"
            );
            // (ii) 同期の取り寄せ: upsert_synced_track (新規挿入) + record_sync_track、1 曲ずつ autocommit。
            let src = db
                .upsert_sync_source("bench", Some("Bench"), "http://bench", "t")
                .unwrap();
            let base = db.get_track_by_track_id(1).unwrap().unwrap();
            let path = dir.path().join("x.flac");
            let t = Instant::now();
            for i in 0..N {
                let mut tr = base.clone();
                let p = format!("{:016X}", 0xB000_0000_0000u64 + i as u64);
                tr.persistent_id = Some(p.clone());
                db.upsert_synced_track(&tr, &path, src.id).unwrap();
                db.record_sync_track(&p, src.id, "{}").unwrap();
            }
            let sync = ms(t);
            println!(
                "  {round} 回目 {label}: import 新規 {imp:.0} ms / 再インポート {reimp:.0} ms / sync 取り寄せ {sync:.0} ms / upsert_analysis {up:.0} ms / 同値 upsert_analysis {up_same:.0} ms"
            );
            results[triggers as usize].push([imp, reimp, sync, up, up_same]);
        }
    }
    for (i, label) in ["A トリガなし", "B トリガあり"].iter().enumerate() {
        let col = |c: usize| median(results[i].iter().map(|r| r[c]).collect());
        println!(
            "{label} (中央値): import 新規 {:.0} ms / 再インポート {:.0} ms / sync 取り寄せ {:.0} ms / upsert_analysis {:.0} ms / 同値 upsert_analysis {:.0} ms",
            col(0),
            col(1),
            col(2),
            col(3),
            col(4)
        );
    }
    if std::env::var_os("BENCH_WRITE_ONLY").is_some() {
        return;
    }

    // ---- 読み出し側 ----
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(dir.path()).unwrap();
    db.conn
        .execute_batch(
            "CREATE INDEX bench_loc_raw ON tracks(location_raw);
             CREATE INDEX bench_loc_path ON tracks(location_path);",
        )
        .unwrap();
    import(&db);
    {
        let tx = db.write_txn().unwrap();
        for id in 1..=N {
            let pid = format!("{:016X}", 0xA000_0000_0000u64 + id as u64);
            db.upsert_analysis(&pid, &analysis_for(id)).unwrap();
        }
        tx.commit().unwrap();
    }
    let ids: Vec<i64> = db
        .get_all_analysis()
        .unwrap()
        .iter()
        .map(|a| a.track_id)
        .collect();
    let base = ids[ids.len() / 2];
    let opts = SimilarOpts::default();

    println!("== Similar (base={base}, limit 25) ==");
    let mut v = vec![];
    for _ in 0..5 {
        let t = Instant::now();
        let n = reference_hits(&db, base, &opts, 25).len();
        v.push(ms(t));
        assert_eq!(n, 25);
    }
    println!(
        "導入前相当 (毎回読み直し + 1 件ずつ取得, 5 回の中央値): {:.1} ms",
        median(v)
    );
    db.analysis_cache.clear();
    let t = Instant::now();
    similar_hits(&db, base, &opts, 25).unwrap();
    println!("導入後 1 回目 (コールド): {:.1} ms", ms(t));
    let mut v = vec![];
    for _ in 0..10 {
        let t = Instant::now();
        similar_hits(&db, base, &opts, 25).unwrap();
        v.push(ms(t));
    }
    println!(
        "導入後 2 回目以降 (ウォーム, 10 回の中央値): {:.2} ms",
        median(v)
    );

    println!("== get_all_analyses 相当 ==");
    let t = Instant::now();
    let old = serde_json::to_vec(&db.get_all_analysis().unwrap()).unwrap();
    println!(
        "旧 (Vec<TrackAnalysis>, 読み出し + 直列化): {:.1} ms, {} bytes",
        ms(t),
        old.len()
    );
    let mut v = vec![];
    let mut bytes = 0;
    for _ in 0..10 {
        let t = Instant::now();
        let s = crate::commands::analysis::all_analysis_summaries(&db).unwrap();
        bytes = serde_json::to_vec(&s).unwrap().len();
        v.push(ms(t));
    }
    println!(
        "新 (AnalysisSummary, ウォーム, 10 回の中央値): {:.1} ms, {bytes} bytes",
        median(v)
    );

    println!("== スマートプレイリスト (energy >= 0.5) ==");
    db.conn
        .execute(
            "INSERT INTO playlists (playlist_id, persistent_id, name, is_folder) VALUES (900, 'PL900', 'E', 0)",
            [],
        )
        .unwrap();
    db.set_smart_criteria(900, &energy_rule("0.5")).unwrap();
    db.settle_list_cache();
    let run = || {
        db.get_smart_playlist_tracks_filtered(900, None, 200, 0, None, None)
            .unwrap()
            .len()
    };
    let mut v = vec![];
    for _ in 0..3 {
        db.drop_list_cache();
        db.analysis_cache.clear();
        let t = Instant::now();
        run();
        v.push(ms(t));
    }
    println!(
        "コールド (list_cache も解析キャッシュも空, 3 回の中央値): {:.1} ms",
        median(v)
    );
    run();
    let mut v = vec![];
    for _ in 0..10 {
        let t = Instant::now();
        run();
        v.push(ms(t));
    }
    println!(
        "2 回目以降 (list_cache ヒット, 10 回の中央値): {:.2} ms",
        median(v)
    );
    db.get_all_analysis_cached().unwrap();
    let mut v = vec![];
    for _ in 0..5 {
        db.drop_list_cache();
        let t = Instant::now();
        run();
        v.push(ms(t));
    }
    println!(
        "list_cache は空・解析キャッシュはウォーム (5 回の中央値): {:.1} ms",
        median(v)
    );

    println!("== GET /api/tracks?analyzed= の解析済み集合 ==");
    let mut v = vec![];
    for _ in 0..5 {
        let t = Instant::now();
        let s: HashSet<i64> = db
            .get_all_analysis()
            .unwrap()
            .into_iter()
            .map(|a| a.track_id)
            .collect();
        v.push(ms(t));
        assert_eq!(s.len(), N as usize);
    }
    println!(
        "旧 (get_all_analysis を毎回, 5 回の中央値): {:.1} ms",
        median(v)
    );
    let mut v = vec![];
    for _ in 0..10 {
        let t = Instant::now();
        let s: HashSet<i64> = db
            .get_all_analysis_cached()
            .unwrap()
            .iter()
            .map(|a| a.track_id)
            .collect();
        v.push(ms(t));
        assert_eq!(s.len(), N as usize);
    }
    println!(
        "新 (解析キャッシュ, ウォーム, 10 回の中央値): {:.1} ms",
        median(v)
    );
}

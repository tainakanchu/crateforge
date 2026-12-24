//! 「検索をスマートプレイリストとして保存」(#127) の同値性テスト。
//!
//! 検索 (SQL の WHERE 句) と、同じクエリを変換したスマート条件 (Rust の評価器) が、
//! いろいろな曲とクエリ・字体ゆれ吸収の全レベルで **同じ曲の集合** を返すことを確かめる。

use std::collections::BTreeSet;

use super::Database;
use crate::search_query::to_smart_criteria;

/// いろいろな値の組み合わせを持つライブラリ。rating は未評価 / 0〜100 の 10 刻みと半端な値、
/// BPM はタグ・解析値・タグ 0 (未設定扱い)、ジャンルは複数タグ・区切りの違い・空など。
fn library() -> Database {
    let db = Database::open_memory().unwrap();
    let names = [
        "One More Time",
        "Around the World",
        "Windowlicker",
        "さくら",
        "サクラ",
        "100% Pure",
        "a_b test",
        "Sakura",
    ];
    let artists = [
        Some("Daft Punk"),
        Some("Aphex Twin"),
        Some("ＡＢＣ"),
        None,
        Some(""),
        Some("圖書館"),
        Some("DAFT punk tribute"),
    ];
    let albums = [Some("Discovery"), Some("Homework"), None, Some("Spring")];
    let album_artists = [
        Some("Daft Punk"),
        None,
        Some("Aphex Twin"),
        Some("ABC Band"),
    ];
    let genres = [
        Some("House"),
        Some("Deep House"),
        Some("DeepHouse"),
        Some("house;techno"),
        Some("J-Pop"),
        None,
        Some(""),
        Some("Electronic/Dance"),
        Some("ＨＯＵＳＥ"),
    ];
    let comments = [Some("club classic"), None, Some("メモ"), Some("weird")];
    let ratings: [Option<i64>; 15] = [
        None,
        Some(0),
        Some(10),
        Some(20),
        Some(39),
        Some(40),
        Some(50),
        Some(60),
        Some(61),
        Some(70),
        Some(79),
        Some(80),
        Some(90),
        Some(99),
        Some(100),
    ];
    let bpms: [Option<i64>; 6] = [None, Some(0), Some(120), Some(126), Some(128), Some(140)];
    let years: [Option<i64>; 5] = [None, Some(1997), Some(2001), Some(2015), Some(2020)];
    let keys_user = [None, None, Some("8A"), None, Some("3B")];
    for i in 0..90_i64 {
        let u = i as usize;
        db.conn
            .execute(
                "INSERT INTO tracks (track_id, name, artist, album, album_artist, genre, year, \
                 rating, comments, file_exists, bpm, key_camelot_user)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                rusqlite::params![
                    i + 1,
                    names[u % names.len()],
                    artists[u % artists.len()],
                    albums[u % albums.len()],
                    album_artists[(u / 2) % album_artists.len()],
                    genres[u % genres.len()],
                    years[(u / 3) % years.len()],
                    ratings[u % ratings.len()],
                    comments[(u / 4) % comments.len()],
                    i64::from(u % 7 != 3),
                    bpms[(u / 2) % bpms.len()],
                    keys_user[u % keys_user.len()],
                ],
            )
            .unwrap();
        // 3 曲に 2 曲は解析済み (BPM・キー・energy はばらす)。
        if u % 3 != 2 {
            let akeys = ["8A", "9A", "7A", "8B", "1B", "12A"];
            db.conn
                .execute(
                    "INSERT INTO track_analysis (persistent_id, track_id, version, bpm, key_camelot, energy)
                     VALUES (?1, ?2, 1, ?3, ?4, ?5)",
                    rusqlite::params![
                        format!("P{i}"),
                        i + 1,
                        [118.0, 124.5, 127.9, 131.0][u % 4],
                        akeys[u % akeys.len()],
                        [0.3, 0.45, 0.5, 0.6, 0.8, 1.0][u % 6],
                    ],
                )
                .unwrap();
        }
    }
    db
}

/// 検索構文の rating: で書ける値をひととおり。
fn rating_queries() -> Vec<String> {
    let mut lits: Vec<String> = (0..=5).map(|n| n.to_string()).collect();
    lits.extend((0..=10).map(|h| format!("{:.1}", h as f64 / 2.0)));
    let mut out = Vec::new();
    for lit in &lits {
        for op in ["", ">", ">=", "<", "<="] {
            out.push(format!("rating:{op}{lit}"));
        }
    }
    for range in [
        "3-4", "3.5-5", "0-2", "0-5", "4-5", "5-4", "0.0-0.5", "1.5-3",
    ] {
        out.push(format!("rating:{range}"));
    }
    out
}

fn queries() -> Vec<String> {
    let mut q: Vec<String> = [
        "",
        "house",
        "HOUSE",
        "さくら",
        "サクラ",
        "sakura",
        "abc",
        "圖書館",
        "\"daft punk\"",
        "daft punk",
        "artist:daft",
        "artist:\"daft punk\"",
        "artist:abc",
        "album:disc",
        "albumartist:aphex",
        "album_artist:abc",
        "comment:club",
        "comment:メモ",
        "genre:house",
        "genre:HOUSE",
        "genre:\"deep house\"",
        "genre:\"house techno\"",
        "genre:deephouse",
        "genre:j-pop",
        "genre:electronic",
        "genre:Electronic/Dance",
        "bpm:120-128",
        "bpm:128",
        "bpm:124.5",
        "bpm:abc",
        "bpm:-5",
        "year:1997-2001",
        "year:2015",
        "year:2020-1997",
        "energy:60-100",
        "energy:0.5",
        "energy:45",
        "key:8A",
        "key:8a",
        "key:Am",
        "key:1m",
        "key:3B",
        "key:compat:8A",
        "key:compat:12b",
        "analyzed:yes",
        "analyzed:no",
        "missing:yes",
        "missing:no",
        "foo:bar",
        "rating:9",
        "rating:4-5 bpm:118-130 genre:house",
        "daft rating:>=3 analyzed:yes",
        "house missing:no year:1997-2015 key:compat:8A",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    q.extend(rating_queries());
    q
}

fn search_ids(db: &Database, q: &str) -> BTreeSet<i64> {
    db.search_track_ids(q).unwrap().into_iter().collect()
}

fn smart_ids(db: &Database, q: &str) -> BTreeSet<i64> {
    let out = to_smart_criteria(q);
    assert!(out.unsupported.is_empty(), "{q}: {:?}", out.unsupported);
    let criteria = out.criteria.unwrap();
    let pl = db
        .create_smart_playlist(&format!("s {q}"), &criteria)
        .unwrap();
    let ids = db
        .playlist_resolver()
        .unwrap()
        .track_ids(pl.playlist_id)
        .unwrap();
    db.delete_playlist(pl.playlist_id).unwrap();
    ids.into_iter().collect()
}

// covers: genre.matchFollowsFoldLevel, search.termsMatchTextFields, search.rangesAndSingleValues
// covers: search.savedSearchMatchesSameTracks, smartPlaylist.textIgnoresVariantsAndCase
// covers: smartPlaylist.bpmAndKeyPreferUserValues, smartPlaylist.genreTagVersusWholeText
#[test]
fn saved_search_matches_the_same_tracks_as_the_search() {
    let db = library();
    // 字体ゆれ吸収のどのレベルでも同じ (スマート条件も評価時のレベルで比べる)。
    // ただし Off では、検索 (SQLite の LIKE) は ASCII だけ大小を無視し、スマート条件は
    // Unicode の小文字化で比べる (既存のスマート条件の仕様)。全角英字などの大小違いだけは
    // 結果が分かれるので、そういうクエリはここに入れていない。
    for level in ["off", "light", "standard"] {
        db.set_state("search_fold_level", level).unwrap();
        let mut nonempty = 0;
        for q in queries() {
            let expected = search_ids(&db, &q);
            if !expected.is_empty() {
                nonempty += 1;
            }
            assert_eq!(smart_ids(&db, &q), expected, "level={level} query={q:?}");
        }
        // クエリが空振りばかりだと比べた意味が無いので、ほとんどが何かに一致すること。
        assert!(nonempty > 60, "level={level}: {nonempty}");
    }
}

/// 表せないトークンを含むクエリは保存できない (黙って落とさない)。
// covers: search.inexpressibleTermsBlockSaving
#[test]
fn unrepresentable_queries_are_refused() {
    for q in [
        "100%",
        "a_b",
        "artist:a_b",
        "tag:mood:dreamy",
        "key:xyz",
        "house tag:x",
    ] {
        let out = to_smart_criteria(q);
        assert!(out.criteria.is_none(), "{q}");
        assert!(!out.unsupported.is_empty(), "{q}");
    }
}

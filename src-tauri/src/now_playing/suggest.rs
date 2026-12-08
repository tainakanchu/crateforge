//! 「次にかけられそうな曲」の提案。
//!
//! 2 段構え:
//! 1. **候補の取得**: 既存の類似曲検索と同じ [`rank_similar`] (`similar_hits` / `GET /api/tracks/{id}/similar`
//!    と同じ距離・同じ絞り込み) で、広めのプールを距離順に取る。
//! 2. **並べ替え**: 特徴ごとの小さなスコア ([`SubScores`]) に重み ([`SuggestWeights`]) を掛けた和で並べる。
//!    既定の重みは「特徴ベクトルの近さ」だけなので、既定では従来の類似曲と同じ順になる。
//!
//! 重みは 1 か所 ([`SuggestWeights`]、serde + Default) にまとめ、`app_state` の
//! [`WEIGHTS_STATE_KEY`] に JSON があればそれを使う (ユーザーごとの重みの調整は後の機能)。
//! 各候補の小スコアはそのまま UI に渡し、提案の理由の表示に使う。

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::analyzer::similarity::{
    bpm_compatible, camelot_compatible, parse_camelot, rank_similar, SimilarOpts,
};
use crate::db::tracks::split_genre_tags;
use crate::db::Database;
use crate::library_match::normalize;
use crate::models::{Track, TrackAnalysis};

/// 提案の重みを保存する `app_state` のキー (JSON、欠けた項目は既定値)。
pub const WEIGHTS_STATE_KEY: &str = "now_playing_suggest_weights";

/// BPM の近さの小スコアが 0 になる差 (割合)。
const BPM_SCORE_SPAN: f64 = 0.08;
/// energy の変化の小スコアが ±1 に振り切れる差 (0..1 の絶対差)。
const ENERGY_SCORE_SPAN: f64 = 0.2;
/// energy を「保つ」とみなす差。
const ENERGY_KEEP_TOL: f64 = 0.05;
/// 1 回に返す提案の上限 (フロントから来る `limit` をここで頭打ちにする)。
pub const MAX_LIMIT: usize = 200;

/// 並べ替えの重み。スコア = Σ 重み × 小スコア (不明な小スコアは 0 として扱う)。
/// 既定値は従来の類似曲 (特徴ベクトルの距離順) を再現する。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SuggestWeights {
    /// 特徴ベクトル (音色・質感) の近さ。
    pub timbre: f64,
    /// Key の互換 (Camelot)。
    pub key: f64,
    /// BPM の近さ (倍・半分も含む)。
    pub bpm: f64,
    /// energy の向き (指定した向きに合うほど高い。向きの指定が無ければ 0)。
    pub energy: f64,
    /// 同じアーティスト。
    pub same_artist: f64,
    /// ジャンルのタグを共有する。
    pub same_genre: f64,
}

impl Default for SuggestWeights {
    fn default() -> Self {
        SuggestWeights {
            timbre: 1.0,
            key: 0.0,
            bpm: 0.0,
            energy: 0.0,
            same_artist: 0.0,
            same_genre: 0.0,
        }
    }
}

impl SuggestWeights {
    /// `app_state` に保存した重みを読む。無い / 壊れていれば既定値。
    pub fn load(db: &Database) -> SuggestWeights {
        db.get_state(WEIGHTS_STATE_KEY)
            .ok()
            .flatten()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    fn score(&self, s: &SubScores) -> f64 {
        self.timbre * s.timbre
            + self.key * s.key.unwrap_or(0.0)
            + self.bpm * s.bpm.unwrap_or(0.0)
            + self.energy * s.energy.unwrap_or(0.0)
            + self.same_artist * s.same_artist
            + self.same_genre * s.same_genre
    }
}

/// energy の向き (絞り込み)。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EnergyDir {
    Up,
    Keep,
    Down,
}

/// 提案の条件 (ミニ画面のトグル)。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SuggestOpts {
    pub limit: usize,
    /// Camelot 互換キーだけ。
    pub key_compatible: bool,
    /// BPM 許容差 (割合、例 0.06)。倍・半分も許す。
    pub bpm_tol: Option<f64>,
    pub energy_dir: Option<EnergyDir>,
}

impl Default for SuggestOpts {
    fn default() -> Self {
        SuggestOpts {
            limit: 8,
            key_compatible: false,
            bpm_tol: None,
            energy_dir: None,
        }
    }
}

/// 特徴ごとの小スコア。`None` は判定できない (どちらかの値が不明)。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubScores {
    /// 1 / (1 + 距離)。0..1、近いほど 1。
    pub timbre: f64,
    /// 同じキー 1 / 平行調 0.9 / 隣 0.8 / 互換でない 0。
    pub key: Option<f64>,
    /// 1 - |BPM 差の割合| / 8% (倍・半分のうち近い方)、0..1。
    pub bpm: Option<f64>,
    /// 指定した energy の向きに合う度合い -1..1。向きの指定が無ければ None。
    pub energy: Option<f64>,
    pub same_artist: f64,
    pub same_genre: f64,
}

/// 今の曲と候補の関係 (理由の表示用の生の値)。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Relation {
    /// 候補の BPM - 今の曲の BPM (倍・半分に合わせた後)。
    pub bpm_diff: Option<f64>,
    /// 倍・半分で合わせた。
    pub bpm_half_double: bool,
    /// "same" / "relative" (同番号の A↔B) / "adjacent" (±1) / "other"。
    pub key_relation: Option<&'static str>,
    /// 候補の energy - 今の曲の energy。
    pub energy_delta: Option<f64>,
}

/// 提案に載せる曲の要約。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackBrief {
    pub track_id: i64,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub genre: Option<String>,
    /// 実効 BPM (タグ ?? 解析値)。
    pub bpm: Option<f64>,
    /// 実効キー (Camelot、手動上書き ?? 解析値)。
    pub key: Option<String>,
    pub energy: Option<f64>,
    pub total_time_ms: Option<i64>,
    pub rating: Option<i64>,
    pub location_path: Option<String>,
    pub analyzed: bool,
}

impl TrackBrief {
    pub fn new(t: &Track, a: Option<&TrackAnalysis>) -> TrackBrief {
        TrackBrief {
            track_id: t.track_id,
            title: t.name.clone(),
            artist: t.artist.clone(),
            album: t.album.clone(),
            genre: t.genre.clone(),
            bpm: t
                .bpm
                .filter(|&b| b > 0)
                .map(|b| b as f64)
                .or_else(|| a.and_then(|a| a.bpm)),
            key: a
                .and_then(|a| a.effective_key_camelot())
                .or(t.key_camelot_user.as_deref())
                .map(str::to_string),
            energy: a.and_then(|a| a.energy),
            total_time_ms: t.total_time_ms,
            rating: t.rating,
            location_path: t.location_path.clone(),
            analyzed: a.is_some_and(|a| !a.vector.is_empty()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Suggestion {
    pub track: TrackBrief,
    pub score: f64,
    /// 特徴ベクトルの距離 (類似曲検索と同じ値)。
    pub distance: f64,
    pub sub: SubScores,
    pub relation: Relation,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SuggestResult {
    pub base: Option<TrackBrief>,
    /// 今の曲が未解析 (特徴ベクトルが無い) で提案できない。
    pub base_unanalyzed: bool,
    pub items: Vec<Suggestion>,
    pub weights: SuggestWeights,
}

fn bpm_relation(base: f64, other: f64) -> Option<(f64, bool, f64)> {
    if base <= 0.0 || other <= 0.0 {
        return None;
    }
    // (合わせた後の BPM, 倍・半分か)
    let options = [(other, false), (other * 2.0, true), (other / 2.0, true)];
    let (adj, hd) = options
        .into_iter()
        .min_by(|a, b| (a.0 - base).abs().total_cmp(&(b.0 - base).abs()))?;
    let ratio = (adj - base).abs() / base;
    Some((adj - base, hd, ratio))
}

fn key_relation(a: &str, b: &str) -> Option<&'static str> {
    let (na, ma) = parse_camelot(a)?;
    let (nb, mb) = parse_camelot(b)?;
    Some(if na == nb && ma == mb {
        "same"
    } else if na == nb {
        "relative"
    } else if camelot_compatible(a, b) {
        "adjacent"
    } else {
        "other"
    })
}

fn genre_set(g: Option<&str>) -> HashSet<String> {
    split_genre_tags(g.unwrap_or(""))
        .into_iter()
        .map(normalize)
        .filter(|s| !s.is_empty())
        .collect()
}

/// 今の曲 `base` と候補 `cand` の小スコアと関係。
pub fn sub_scores(
    base: &TrackBrief,
    cand: &TrackBrief,
    distance: f64,
    energy_dir: Option<EnergyDir>,
) -> (SubScores, Relation) {
    let mut rel = Relation::default();
    let mut s = SubScores {
        timbre: 1.0 / (1.0 + distance.max(0.0)),
        ..Default::default()
    };
    if let (Some(b), Some(c)) = (base.bpm, cand.bpm) {
        if let Some((diff, hd, ratio)) = bpm_relation(b, c) {
            rel.bpm_diff = Some(diff);
            rel.bpm_half_double = hd;
            s.bpm = Some((1.0 - ratio / BPM_SCORE_SPAN).max(0.0));
        }
    }
    if let (Some(bk), Some(ck)) = (base.key.as_deref(), cand.key.as_deref()) {
        if let Some(r) = key_relation(bk, ck) {
            rel.key_relation = Some(r);
            s.key = Some(match r {
                "same" => 1.0,
                "relative" => 0.9,
                "adjacent" => 0.8,
                _ => 0.0,
            });
        }
    }
    if let (Some(be), Some(ce)) = (base.energy, cand.energy) {
        let d = ce - be;
        rel.energy_delta = Some(d);
        s.energy = energy_dir.map(|dir| match dir {
            EnergyDir::Up => (d / ENERGY_SCORE_SPAN).clamp(-1.0, 1.0),
            EnergyDir::Down => (-d / ENERGY_SCORE_SPAN).clamp(-1.0, 1.0),
            EnergyDir::Keep => (1.0 - d.abs() / ENERGY_SCORE_SPAN).clamp(-1.0, 1.0),
        });
    }
    let ba = normalize(base.artist.as_deref().unwrap_or(""));
    if !ba.is_empty() && ba == normalize(cand.artist.as_deref().unwrap_or("")) {
        s.same_artist = 1.0;
    }
    let bg = genre_set(base.genre.as_deref());
    if !bg.is_empty() && genre_set(cand.genre.as_deref()).iter().any(|g| bg.contains(g)) {
        s.same_genre = 1.0;
    }
    (s, rel)
}

fn energy_passes(dir: Option<EnergyDir>, delta: Option<f64>) -> bool {
    match (dir, delta) {
        (None, _) | (_, None) => true,
        (Some(EnergyDir::Up), Some(d)) => d > ENERGY_KEEP_TOL,
        (Some(EnergyDir::Down), Some(d)) => d < -ENERGY_KEEP_TOL,
        (Some(EnergyDir::Keep), Some(d)) => d.abs() <= ENERGY_KEEP_TOL,
    }
}

/// 並べ替え (純粋な処理)。`pool` は距離順の候補 (brief, distance)。
pub fn rerank(
    base: &TrackBrief,
    pool: Vec<(TrackBrief, f64)>,
    weights: &SuggestWeights,
    opts: &SuggestOpts,
) -> Vec<Suggestion> {
    let mut out: Vec<Suggestion> = pool
        .into_iter()
        .filter_map(|(track, distance)| {
            let (sub, relation) = sub_scores(base, &track, distance, opts.energy_dir);
            if !energy_passes(opts.energy_dir, relation.energy_delta) {
                return None;
            }
            Some(Suggestion {
                score: weights.score(&sub),
                track,
                distance,
                sub,
                relation,
            })
        })
        .collect();
    out.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.distance.total_cmp(&b.distance))
            .then_with(|| a.track.track_id.cmp(&b.track.track_id))
    });
    out.truncate(opts.limit.min(MAX_LIMIT));
    out
}

/// `base_id` の次にかけられそうな曲。`exclude` (このセッションでもうかけた曲) は除く。
pub fn suggest(
    db: &Database,
    base_id: i64,
    exclude: &HashSet<i64>,
    weights: &SuggestWeights,
    opts: &SuggestOpts,
) -> rusqlite::Result<SuggestResult> {
    let base_track = db.get_track_by_track_id(base_id)?;
    // 母集合はキャッシュ版 (内容・行順は毎回読み直すのと同じ。類似曲検索と共用)。
    let all = db.get_all_analysis_cached()?;
    let by_id: HashMap<i64, &TrackAnalysis> = all.iter().map(|a| (a.track_id, a)).collect();
    let base_an = by_id.get(&base_id).copied();
    let base = base_track.as_ref().map(|t| TrackBrief::new(t, base_an));
    let empty = |base: Option<TrackBrief>, unanalyzed: bool| SuggestResult {
        base,
        base_unanalyzed: unanalyzed,
        items: Vec::new(),
        weights: weights.clone(),
    };
    let (Some(base_brief), Some(base_an)) = (base.clone(), base_an.filter(|a| !a.vector.is_empty())) else {
        let unanalyzed = base.is_some();
        return Ok(empty(base, unanalyzed));
    };
    // 実効 BPM / キーで絞り込めるよう、基準曲の解析値を実効値に寄せる。
    let mut base_eff = base_an.clone();
    base_eff.bpm = base_brief.bpm;
    let similar = SimilarOpts {
        bpm_tol: opts.bpm_tol,
        key_compatible: opts.key_compatible,
        energy_tol: None,
    };
    // 除外・energy の絞り込みで減るぶんを見込んで広めに取る。
    let pool_size = opts
        .limit
        .clamp(1, MAX_LIMIT)
        .saturating_mul(10)
        .saturating_add(exclude.len())
        .saturating_add(50);
    let ranked = rank_similar(&base_eff, &all, &similar, pool_size);
    let mut pool = Vec::new();
    for (tid, distance) in ranked {
        if tid == base_id || exclude.contains(&tid) {
            continue;
        }
        if let Ok(Some(t)) = db.get_track_by_track_id(tid) {
            let brief = TrackBrief::new(&t, by_id.get(&tid).copied());
            // タグの BPM が解析値と違う曲は、実効 BPM で絞り直す。
            if let (Some(tol), Some(b), Some(c)) = (opts.bpm_tol, base_brief.bpm, brief.bpm) {
                if !bpm_compatible(b, c, tol) {
                    continue;
                }
            }
            pool.push((brief, distance));
        }
    }
    Ok(SuggestResult {
        base: Some(base_brief.clone()),
        base_unanalyzed: false,
        items: rerank(&base_brief, pool, weights, opts),
        weights: weights.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn brief(id: i64, bpm: Option<f64>, key: Option<&str>, energy: Option<f64>) -> TrackBrief {
        TrackBrief {
            track_id: id,
            title: Some(format!("T{id}")),
            artist: Some("A".into()),
            album: None,
            genre: Some("house deep".into()),
            bpm,
            key: key.map(str::to_string),
            energy,
            total_time_ms: None,
            rating: None,
            location_path: None,
            analyzed: true,
        }
    }

    #[test]
    fn default_weights_keep_distance_order() {
        let base = brief(1, Some(124.0), Some("8A"), Some(0.5));
        let pool = vec![
            (brief(2, Some(140.0), Some("3B"), Some(0.9)), 0.1),
            (brief(3, Some(124.0), Some("8A"), Some(0.5)), 0.2),
            (brief(4, Some(124.0), Some("8A"), Some(0.5)), 0.3),
        ];
        let out = rerank(&base, pool, &SuggestWeights::default(), &SuggestOpts::default());
        assert_eq!(out.iter().map(|s| s.track.track_id).collect::<Vec<_>>(), vec![2, 3, 4]);
    }

    #[test]
    fn weights_change_order() {
        let base = brief(1, Some(124.0), Some("8A"), Some(0.5));
        let pool = vec![
            (brief(2, Some(140.0), Some("3B"), Some(0.9)), 0.1),
            (brief(3, Some(124.0), Some("8A"), Some(0.5)), 0.2),
        ];
        let w = SuggestWeights {
            key: 1.0,
            bpm: 1.0,
            ..Default::default()
        };
        let out = rerank(&base, pool, &w, &SuggestOpts::default());
        assert_eq!(out[0].track.track_id, 3);
    }

    #[test]
    fn sub_scores_and_relations() {
        let base = brief(1, Some(128.0), Some("8A"), Some(0.5));
        let (s, r) = sub_scores(&base, &brief(2, Some(64.5), Some("8B"), Some(0.7)), 0.0, Some(EnergyDir::Up));
        assert_eq!(s.timbre, 1.0);
        assert!(r.bpm_half_double);
        assert_eq!(r.bpm_diff, Some(1.0));
        assert_eq!(r.key_relation, Some("relative"));
        assert_eq!(s.key, Some(0.9));
        assert!((r.energy_delta.unwrap() - 0.2).abs() < 1e-9);
        assert!((s.energy.unwrap() - 1.0).abs() < 1e-9);
        assert_eq!(s.same_artist, 1.0);
        assert_eq!(s.same_genre, 1.0);
        let (s, r) = sub_scores(&base, &brief(3, None, Some("3B"), None), 1.0, None);
        assert_eq!(s.bpm, None);
        assert_eq!(r.key_relation, Some("other"));
        assert_eq!(s.key, Some(0.0));
        assert_eq!(s.energy, None);
        assert_eq!(key_relation("8A", "9A"), Some("adjacent"));
        assert_eq!(key_relation("8A", "8A"), Some("same"));
    }

    #[test]
    fn energy_direction_filters() {
        let base = brief(1, None, None, Some(0.5));
        let pool = vec![
            (brief(2, None, None, Some(0.8)), 0.1),
            (brief(3, None, None, Some(0.5)), 0.2),
            (brief(4, None, None, Some(0.2)), 0.3),
            (brief(5, None, None, None), 0.4),
        ];
        let ids = |dir| {
            let o = SuggestOpts { energy_dir: Some(dir), ..Default::default() };
            rerank(&base, pool.clone(), &SuggestWeights::default(), &o)
                .iter()
                .map(|s| s.track.track_id)
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(EnergyDir::Up), vec![2, 5]);
        assert_eq!(ids(EnergyDir::Keep), vec![3, 5]);
        assert_eq!(ids(EnergyDir::Down), vec![4, 5]);
    }

    #[test]
    fn weights_deserialize_partial() {
        let w: SuggestWeights = serde_json::from_str(r#"{"key":0.5}"#).unwrap();
        assert_eq!(w.timbre, 1.0);
        assert_eq!(w.key, 0.5);
    }

    fn seed(db: &Database, id: i64, vector: &str, bpm: f64, key: &str) {
        let pid = format!("{id:016X}");
        db.conn
            .execute(
                "INSERT INTO tracks (track_id, persistent_id, name, artist, file_exists) VALUES (?1, ?2, ?3, 'A', 1)",
                rusqlite::params![id, pid, format!("T{id}")],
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

    #[test]
    fn suggest_excludes_history_and_matches_similar_hits() {
        let db = Database::open_memory().unwrap();
        seed(&db, 1, "[0.0, 0.0]", 120.0, "8A");
        seed(&db, 2, "[0.1, 0.0]", 121.0, "8A");
        seed(&db, 3, "[0.5, 0.5]", 140.0, "3B");
        seed(&db, 4, "[0.2, 0.0]", 122.0, "9A");
        let w = SuggestWeights::default();
        let opts = SuggestOpts::default();
        let r = suggest(&db, 1, &HashSet::new(), &w, &opts).unwrap();
        let ids: Vec<i64> = r.items.iter().map(|s| s.track.track_id).collect();
        // 既定の重みでは類似曲検索 (similar_hits) と同じ順。
        let similar: Vec<i64> = crate::library::similar::similar_hits(&db, 1, &SimilarOpts::default(), 25)
            .unwrap()
            .iter()
            .map(|h| h.track.track_id)
            .collect();
        assert_eq!(ids, similar);
        let ex: HashSet<i64> = [2].into_iter().collect();
        let r = suggest(&db, 1, &ex, &w, &opts).unwrap();
        assert_eq!(r.items.iter().map(|s| s.track.track_id).collect::<Vec<_>>(), vec![4, 3]);
        let o = SuggestOpts { key_compatible: true, ..Default::default() };
        let r = suggest(&db, 1, &HashSet::new(), &w, &o).unwrap();
        assert_eq!(r.items.iter().map(|s| s.track.track_id).collect::<Vec<_>>(), vec![2, 4]);
        // 未解析の基準曲は空 + フラグ。
        db.conn
            .execute("INSERT INTO tracks (track_id, persistent_id, name, file_exists) VALUES (9, 'X9', 'N', 1)", [])
            .unwrap();
        let r = suggest(&db, 9, &HashSet::new(), &w, &opts).unwrap();
        assert!(r.base_unanalyzed && r.items.is_empty());
    }

    /// 母集合は解析キャッシュから取るが、解析の追加・更新・Key 上書き・削除はすぐ反映される。
    #[test]
    fn suggest_follows_analysis_updates_through_cache() {
        let db = Database::open_memory().unwrap();
        seed(&db, 1, "[0.0, 0.0]", 120.0, "8A");
        seed(&db, 2, "[0.1, 0.0]", 121.0, "8A");
        seed(&db, 3, "[0.5, 0.5]", 140.0, "3B");
        let w = SuggestWeights::default();
        let opts = SuggestOpts::default();
        let ids = |db: &Database, o: &SuggestOpts| {
            suggest(db, 1, &HashSet::new(), &w, o)
                .unwrap()
                .items
                .iter()
                .map(|s| s.track.track_id)
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&db, &opts), vec![2, 3]);
        assert_eq!(ids(&db, &opts), vec![2, 3], "2 回目 (キャッシュ) も同じ");
        // 新しく解析された曲 (最も近い) が先頭に出る。
        seed(&db, 4, "[0.01, 0.0]", 120.0, "8A");
        assert_eq!(ids(&db, &opts), vec![4, 2, 3]);
        // 再解析でベクトルが遠くなると順位が下がる。
        db.conn
            .execute("UPDATE track_analysis SET vector = '[0.9, 0.9]' WHERE track_id = 4", [])
            .unwrap();
        assert_eq!(ids(&db, &opts), vec![2, 3, 4]);
        // Key 上書きが Key 互換の絞り込みに効く。
        let keyed = SuggestOpts { key_compatible: true, ..Default::default() };
        assert_eq!(ids(&db, &keyed), vec![2, 4]);
        db.conn
            .execute("UPDATE tracks SET key_camelot_user = '8A' WHERE track_id = 3", [])
            .unwrap();
        assert_eq!(ids(&db, &keyed), vec![2, 3, 4]);
        // 削除した曲は出ない。
        db.delete_tracks(&[2]).unwrap();
        assert_eq!(ids(&db, &opts), vec![3, 4]);
    }
}

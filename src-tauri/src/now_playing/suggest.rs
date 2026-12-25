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
    /// 実効キー (Camelot、手動上書き ?? ファイルのキー ?? 解析値)。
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
            key: t
                .own_key()
                .or_else(|| a.and_then(|a| a.key_camelot.as_deref()))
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

/// 今の曲の側の、正規化済みのアーティストとジャンルのタグ。候補ごとに求め直さないよう 1 回だけ作る (#297)。
struct BaseKeys {
    artist: String,
    genres: HashSet<String>,
}

impl BaseKeys {
    fn new(base: &TrackBrief) -> BaseKeys {
        BaseKeys {
            artist: normalize(base.artist.as_deref().unwrap_or("")),
            genres: genre_set(base.genre.as_deref()),
        }
    }
}

/// 今の曲 `base` と候補 `cand` の小スコアと関係。
#[cfg_attr(not(test), allow(dead_code))]
pub fn sub_scores(
    base: &TrackBrief,
    cand: &TrackBrief,
    distance: f64,
    energy_dir: Option<EnergyDir>,
) -> (SubScores, Relation) {
    sub_scores_keyed(base, &BaseKeys::new(base), cand, distance, energy_dir)
}

/// [`sub_scores`] の本体。`keys` は `base` から作った [`BaseKeys`]。
fn sub_scores_keyed(
    base: &TrackBrief,
    keys: &BaseKeys,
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
    if !keys.artist.is_empty() && keys.artist == normalize(cand.artist.as_deref().unwrap_or("")) {
        s.same_artist = 1.0;
    }
    // 候補側は集合を作らずタグを 1 つずつ引く (空のタグは基準側の集合に入っていないので一致しない)。
    if !keys.genres.is_empty()
        && split_genre_tags(cand.genre.as_deref().unwrap_or(""))
            .into_iter()
            .any(|t| keys.genres.contains(&normalize(t)))
    {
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
    let keys = BaseKeys::new(base);
    let mut out: Vec<Suggestion> = pool
        .into_iter()
        .filter_map(|(track, distance)| {
            let (sub, relation) = sub_scores_keyed(base, &keys, &track, distance, opts.energy_dir);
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
    let (Some(base_brief), Some(base_an)) =
        (base.clone(), base_an.filter(|a| !a.vector.is_empty()))
    else {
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
    let ranked: Vec<(i64, f64)> = rank_similar(&base_eff, &all, &similar, pool_size)
        .into_iter()
        .filter(|(tid, _)| *tid != base_id && !exclude.contains(tid))
        .collect();
    // 候補の曲は 1 回の問い合わせでまとめて引く (1 曲ずつ引くとプールの件数ぶん往復する。#297)。
    // ライブラリから消えた曲 (解析結果だけ残っている) は出さない。
    let ids: Vec<i64> = ranked.iter().map(|&(tid, _)| tid).collect();
    let tracks: HashMap<i64, Track> = db
        .get_tracks_by_ids(&ids)?
        .into_iter()
        .map(|t| (t.track_id, t))
        .collect();
    let mut pool = Vec::with_capacity(ranked.len());
    for (tid, distance) in ranked {
        let Some(t) = tracks.get(&tid) else { continue };
        let brief = TrackBrief::new(t, by_id.get(&tid).copied());
        // タグの BPM が解析値と違う曲は、実効 BPM で絞り直す。
        if let (Some(tol), Some(b), Some(c)) = (opts.bpm_tol, base_brief.bpm, brief.bpm) {
            if !bpm_compatible(b, c, tol) {
                continue;
            }
        }
        pool.push((brief, distance));
    }
    Ok(SuggestResult {
        base: Some(base_brief.clone()),
        base_unanalyzed: false,
        items: rerank(&base_brief, pool, weights, opts),
        weights: weights.clone(),
    })
}

/// テスト・計測用: #297 より前の実装 (候補を 1 曲ずつ引き、候補ごとに基準曲を正規化し直す) と、
/// 比べるための合成ライブラリ。今の実装と結果が同じことを確かめるのに使う。
#[cfg(test)]
pub(crate) mod reference {
    use super::*;

    fn sub_scores_old(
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
        if !bg.is_empty()
            && genre_set(cand.genre.as_deref())
                .iter()
                .any(|g| bg.contains(g))
        {
            s.same_genre = 1.0;
        }
        (s, rel)
    }

    fn rerank_old(
        base: &TrackBrief,
        pool: Vec<(TrackBrief, f64)>,
        weights: &SuggestWeights,
        opts: &SuggestOpts,
    ) -> Vec<Suggestion> {
        let mut out: Vec<Suggestion> = pool
            .into_iter()
            .filter_map(|(track, distance)| {
                let (sub, relation) = sub_scores_old(base, &track, distance, opts.energy_dir);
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

    /// #297 より前の [`suggest`]。
    pub(crate) fn suggest_old(
        db: &Database,
        base_id: i64,
        exclude: &HashSet<i64>,
        weights: &SuggestWeights,
        opts: &SuggestOpts,
    ) -> rusqlite::Result<SuggestResult> {
        let base_track = db.get_track_by_track_id(base_id)?;
        let all = db.get_all_analysis()?;
        let by_id: HashMap<i64, &TrackAnalysis> = all.iter().map(|a| (a.track_id, a)).collect();
        let base_an = by_id.get(&base_id).copied();
        let base = base_track.as_ref().map(|t| TrackBrief::new(t, base_an));
        let empty = |base: Option<TrackBrief>, unanalyzed: bool| SuggestResult {
            base,
            base_unanalyzed: unanalyzed,
            items: Vec::new(),
            weights: weights.clone(),
        };
        let (Some(base_brief), Some(base_an)) =
            (base.clone(), base_an.filter(|a| !a.vector.is_empty()))
        else {
            let unanalyzed = base.is_some();
            return Ok(empty(base, unanalyzed));
        };
        let mut base_eff = base_an.clone();
        base_eff.bpm = base_brief.bpm;
        let similar = SimilarOpts {
            bpm_tol: opts.bpm_tol,
            key_compatible: opts.key_compatible,
            energy_tol: None,
        };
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
            items: rerank_old(&base_brief, pool, weights, opts),
            weights: weights.clone(),
        })
    }

    /// 決まった擬似乱数 (xorshift)。
    pub(crate) struct Rng(pub u64);
    impl Rng {
        pub(crate) fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        pub(crate) fn below(&mut self, n: u64) -> u64 {
            self.next() % n
        }
        pub(crate) fn unit(&mut self) -> f64 {
            (self.next() >> 11) as f64 / (1u64 << 53) as f64
        }
    }

    /// 合成ライブラリ: `n` 曲 (track_id `first`..`first + n`)。アーティスト・ジャンル・タグの BPM・手動キー・
    /// 解析の有無がばらつく (提案と照合の分岐を一通り通る)。1 トランザクションで入れる。
    pub(crate) fn seed_library(db: &Database, first: i64, n: i64, seed: u64) {
        const GENRES: [&str; 8] = [
            "House",
            "Deep House",
            "Techno; Minimal",
            "house, tech",
            "Disco",
            "",
            "テクノ",
            "DEEP house",
        ];
        const KEYS: [&str; 6] = ["8A", "8B", "9A", "3B", "12A", "1B"];
        let mut rng = Rng(seed | 1);
        db.conn.execute_batch("BEGIN").unwrap();
        for id in first..first + n {
            let pid = format!("{id:016X}");
            let artist = match rng.below(20) {
                0 => None,
                1 => Some(format!("ARTIST {}", rng.below(400))),
                _ => Some(format!("Artist {}", rng.below(400))),
            };
            let genre = GENRES[rng.below(GENRES.len() as u64) as usize];
            let tag_bpm = (rng.below(4) == 0).then(|| 90 + rng.below(80) as i64);
            let user_key =
                (rng.below(10) == 0).then(|| KEYS[rng.below(KEYS.len() as u64) as usize]);
            db.conn
                .execute(
                    "INSERT INTO tracks (track_id, persistent_id, name, artist, album, genre, bpm,
                                         key_camelot_user, total_time_ms, location_path, file_exists)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 1)",
                    rusqlite::params![
                        id,
                        pid,
                        format!("Track {} (Mix {})", (id * 7919) % n.max(1), id % 7),
                        artist,
                        format!("Album {}", rng.below(5000)),
                        genre,
                        tag_bpm,
                        user_key,
                        180_000 + rng.below(240_000) as i64,
                        format!("/music/{id}.flac"),
                    ],
                )
                .unwrap();
            if rng.below(10) == 0 {
                continue; // 未解析
            }
            let vector: Vec<f64> = (0..17).map(|_| rng.unit()).collect();
            db.conn
                .execute(
                    "INSERT INTO track_analysis
                        (persistent_id, track_id, version, analyzed_at, bpm, key_camelot, key_name,
                         energy, loudness_lufs, replaygain_db, vector, peaks)
                     VALUES (?1, ?2, 2, '2026-01-01T00:00:00Z', ?3, ?4, NULL, ?5, NULL, NULL, ?6, '[]')",
                    rusqlite::params![
                        pid,
                        id,
                        90.0 + rng.unit() * 80.0,
                        KEYS[rng.below(KEYS.len() as u64) as usize],
                        rng.unit(),
                        serde_json::to_string(&vector).unwrap(),
                    ],
                )
                .unwrap();
        }
        db.conn.execute_batch("COMMIT").unwrap();
    }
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
        let out = rerank(
            &base,
            pool,
            &SuggestWeights::default(),
            &SuggestOpts::default(),
        );
        assert_eq!(
            out.iter().map(|s| s.track.track_id).collect::<Vec<_>>(),
            vec![2, 3, 4]
        );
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
        let (s, r) = sub_scores(
            &base,
            &brief(2, Some(64.5), Some("8B"), Some(0.7)),
            0.0,
            Some(EnergyDir::Up),
        );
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
            let o = SuggestOpts {
                energy_dir: Some(dir),
                ..Default::default()
            };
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
        let similar: Vec<i64> =
            crate::library::similar::similar_hits(&db, 1, &SimilarOpts::default(), 25)
                .unwrap()
                .iter()
                .map(|h| h.track.track_id)
                .collect();
        assert_eq!(ids, similar);
        let ex: HashSet<i64> = [2].into_iter().collect();
        let r = suggest(&db, 1, &ex, &w, &opts).unwrap();
        assert_eq!(
            r.items.iter().map(|s| s.track.track_id).collect::<Vec<_>>(),
            vec![4, 3]
        );
        let o = SuggestOpts {
            key_compatible: true,
            ..Default::default()
        };
        let r = suggest(&db, 1, &HashSet::new(), &w, &o).unwrap();
        assert_eq!(
            r.items.iter().map(|s| s.track.track_id).collect::<Vec<_>>(),
            vec![2, 4]
        );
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
            .execute(
                "UPDATE track_analysis SET vector = '[0.9, 0.9]' WHERE track_id = 4",
                [],
            )
            .unwrap();
        assert_eq!(ids(&db, &opts), vec![2, 3, 4]);
        // Key 上書きが Key 互換の絞り込みに効く。
        let keyed = SuggestOpts {
            key_compatible: true,
            ..Default::default()
        };
        assert_eq!(ids(&db, &keyed), vec![2, 4]);
        db.conn
            .execute(
                "UPDATE tracks SET key_camelot_user = '8A' WHERE track_id = 3",
                [],
            )
            .unwrap();
        assert_eq!(ids(&db, &keyed), vec![2, 3, 4]);
        // 削除した曲は出ない。
        db.delete_tracks(&[2]).unwrap();
        assert_eq!(ids(&db, &opts), vec![3, 4]);
    }

    /// 提案のキー (絞り込みと表示) は、手動の上書き > ファイルのキー > 解析値 の順で最初にあるもの。
    /// ファイルのキーは未解析の曲でも出る。
    #[test]
    fn suggest_uses_override_then_file_key_then_analysis() {
        let db = Database::open_memory().unwrap();
        seed(&db, 1, "[0.0, 0.0]", 120.0, "8A");
        seed(&db, 2, "[0.1, 0.0]", 121.0, "8A");
        seed(&db, 3, "[0.2, 0.0]", 122.0, "3B");
        seed(&db, 4, "[0.3, 0.0]", 123.0, "3B");
        db.conn
            .execute_batch(
                "UPDATE tracks SET key_camelot_file = '2A' WHERE track_id IN (2, 4);
                 UPDATE tracks SET key_camelot_file = '9A' WHERE track_id = 3;
                 UPDATE tracks SET key_camelot_user = '8B' WHERE track_id = 4;
                 INSERT INTO tracks (track_id, persistent_id, name, key_camelot_file, file_exists)
                 VALUES (9, 'X9', 'unanalyzed', '5A', 1);",
            )
            .unwrap();
        let keyed = SuggestOpts {
            key_compatible: true,
            ..Default::default()
        };
        let run = |base| {
            let w = SuggestWeights::default();
            suggest(&db, base, &HashSet::new(), &w, &keyed).unwrap()
        };
        assert_eq!(
            run(1)
                .items
                .into_iter()
                .map(|s| (s.track.track_id, s.track.key.unwrap()))
                .collect::<Vec<_>>(),
            vec![(3, "9A".to_string()), (4, "8B".to_string())]
        );
        assert_eq!(run(9).base.unwrap().key.as_deref(), Some("5A"));
    }

    /// #297: 候補をまとめて引き、基準曲の正規化を 1 回にしても、提案は前の実装と同じ
    /// (並び・スコア・小スコア・関係のすべて)。条件・重み・除外を変えて比べる。
    #[test]
    fn batched_suggest_matches_previous_implementation() {
        use super::reference::{seed_library, suggest_old, Rng};
        let db = Database::open_memory().unwrap();
        seed_library(&db, 1, 1500, 297);
        // ライブラリから消えた曲 (解析結果だけ残る) は、前と同じく出さない。
        db.conn
            .execute("DELETE FROM tracks WHERE track_id IN (3, 5, 8)", [])
            .unwrap();
        let weights = [
            SuggestWeights::default(),
            SuggestWeights {
                timbre: 0.5,
                key: 0.7,
                bpm: 0.6,
                energy: 0.4,
                same_artist: 0.9,
                same_genre: 0.8,
            },
        ];
        let opts = [
            SuggestOpts::default(),
            SuggestOpts {
                limit: 200,
                ..Default::default()
            },
            SuggestOpts {
                limit: 30,
                key_compatible: true,
                bpm_tol: Some(0.06),
                energy_dir: Some(EnergyDir::Up),
            },
            SuggestOpts {
                limit: 50,
                energy_dir: Some(EnergyDir::Keep),
                ..Default::default()
            },
            SuggestOpts {
                limit: 12,
                bpm_tol: Some(0.03),
                energy_dir: Some(EnergyDir::Down),
                ..Default::default()
            },
        ];
        let mut rng = Rng(42);
        let mut compared = 0;
        for base in [1i64, 2, 3, 7, 10, 99, 500, 1234, 1500, 9999] {
            let exclude: HashSet<i64> = (0..rng.below(40))
                .map(|_| 1 + rng.below(1500) as i64)
                .collect();
            for w in &weights {
                for o in &opts {
                    let new = suggest(&db, base, &exclude, w, o).unwrap();
                    let old = suggest_old(&db, base, &exclude, w, o).unwrap();
                    assert_eq!(new, old, "base={base} opts={o:?} weights={w:?}");
                    compared += new.items.len();
                }
            }
        }
        assert!(compared > 1000, "too few suggestions compared: {compared}");
    }
}

//! `/api` 以下の各エンドポイントのハンドラ。
//!
//! 既存の Tauri コマンド (`commands/*`) と同じ DB メソッドを呼ぶが、
//! 別ブランチ WIP と衝突させないため `commands` 側は一切触らず、
//! 必要なロジック (構造化フィルタ・類似度計算の中核) はここに薄く複製する。
//! 各ハンドラはリクエスト毎に `state.db()` で新しい `Database::open` を行う
//! (rusqlite + WAL なので別コネクションでも安全)。

use std::collections::HashMap;
use std::io::Write;
use std::path::{Component, Path as FsPath, PathBuf};
use std::sync::{Arc, LazyLock, Weak};

use axum::extract::{Json as ExtractJson, Path, Query, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::Json;
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use tauri::Manager;

use super::error::ApiError;
use super::ApiState;
use crate::analyzer::similarity::SimilarOpts;
use crate::db::tracks::{AlbumInfo, ArtistInfo};
use crate::library::similar::{similar_hits, DEFAULT_SIMILAR_LIMIT};
use crate::models::{
    GenreTagCount, LibraryStats, Playlist, SimilarHit, Tag, TagCount, Track, TrackAnalysis,
};

/// 音源本体は最大 2 GiB。multipart の framing 分は router 側で少し余裕を持たせる。
pub(crate) const TRACK_UPLOAD_MAX_BYTES: u64 = 2 * 1024 * 1024 * 1024;
pub(crate) const ANALYSIS_UPLOAD_MAX_BYTES: usize = 64 * 1024 * 1024;

type TrackUploadLock = Arc<tokio::sync::Mutex<()>>;

// 本体の受信は並列に進め、同じ PID の公開処理だけを直列化する。
static TRACK_UPLOAD_LOCKS: LazyLock<
    tokio::sync::Mutex<HashMap<String, Weak<tokio::sync::Mutex<()>>>>,
> = LazyLock::new(|| tokio::sync::Mutex::new(HashMap::new()));

async fn track_upload_lock(persistent_id: &str) -> TrackUploadLock {
    let mut locks = TRACK_UPLOAD_LOCKS.lock().await;
    locks.retain(|_, lock| lock.strong_count() > 0);
    if let Some(lock) = locks.get(persistent_id).and_then(Weak::upgrade) {
        return lock;
    }
    let lock = Arc::new(tokio::sync::Mutex::new(()));
    locks.insert(persistent_id.to_string(), Arc::downgrade(&lock));
    lock
}

/// `get_tracks` / `search_tracks` は `limit: i64` を直値で要求する。
/// 「全件取得してから Rust 側で絞り込む」方針なので、実質的に無制限な上限を渡す。
const ALL_ROWS: i64 = i64::MAX;

/// 表示アーティスト名を契約のフォールバック規則で決める。
/// `first || second || ""` 相当: 各値は Some かつ非空文字なら採用、
/// None / 空文字 "" は次へ、空白のみ " " は truthy として採用する
/// (db 側 `get_artists_legacy` の SQL 表示名式と完全一致させる)。
/// どちらも無ければ空文字 (= 不明なアーティスト。`/api/artists` の `artist: ""` と同じ)。
fn display_artist(first: Option<&str>, second: Option<&str>) -> String {
    match first {
        Some(s) if !s.is_empty() => s.to_string(),
        _ => match second {
            Some(s) if !s.is_empty() => s.to_string(),
            _ => String::new(),
        },
    }
}

// ===== 読み取り =====

/// `GET /api/health` — サーバーの素性 + 現在の曲数を返す。
pub async fn health(State(state): State<ApiState>) -> Result<Json<Value>, ApiError> {
    let db = state.db()?;
    let stats = db.library_stats()?;
    let server_id = match db.get_state("server_id")? {
        Some(server_id) => server_id,
        None => {
            let generated = crate::db::generate_persistent_id(stats.track_count as u64);
            db.get_or_create_state("server_id", &generated)?
        }
    };
    let name = db
        .get_state("server_name")?
        .unwrap_or_else(|| "crateforge".to_string());
    // mode / pid / capabilities は #88 で追加 (既存フィールドは変えない)。
    // health は public パスではない (LAN はトークン必須) ので、pid もそのまま返す。
    Ok(Json(json!({
        "name": name,
        "serverId": server_id,
        "version": env!("CARGO_PKG_VERSION"),
        "trackCount": stats.track_count,
        "mode": state.ctx.mode,
        "pid": std::process::id(),
        "capabilities": {
            // `/api/remote/*` が使えるか (デスクトップのサービスがあるときだけ)。
            "remotePlayback": state.desktop.is_some(),
            // `POST /api/tracks/analyze` が受け付けられるか。
            "analysis": state.analyzer.is_some(),
            // AAC 変換配信 (`?fmt=aac`) は ffmpeg が見つかれば使える。毎回の探索は重いので
            // ここでは「機能として持っているか」だけを返す (常に true)。
            "transcode": true,
        },
    })))
}

/// クエリ文字列の真偽値を寛容に受ける (`1`/`0`/`true`/`false`/`yes`/`no`/`on`/`off`、大文字小文字無視)。
/// serde の素の `Option<bool>` は `true`/`false` しか受けず、旧モバイルクライアントが送る
/// `?native=1` / `?original=1` が 400 になっていた (#B1)。空文字は「未指定」扱い (None)。
/// `#[serde(default, deserialize_with = "lenient_opt_bool")]` で使う (キー自体が無ければ default=None)。
pub(crate) fn lenient_opt_bool<'de, D>(d: D) -> Result<Option<bool>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct V;
    impl<'de> serde::de::Visitor<'de> for V {
        type Value = Option<bool>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a boolean (true/false/1/0)")
        }
        fn visit_bool<E: serde::de::Error>(self, v: bool) -> Result<Self::Value, E> {
            Ok(Some(v))
        }
        fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<Self::Value, E> {
            match v {
                0 => Ok(Some(false)),
                1 => Ok(Some(true)),
                _ => Err(E::invalid_value(serde::de::Unexpected::Unsigned(v), &self)),
            }
        }
        fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<Self::Value, E> {
            match v {
                0 => Ok(Some(false)),
                1 => Ok(Some(true)),
                _ => Err(E::invalid_value(serde::de::Unexpected::Signed(v), &self)),
            }
        }
        fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
            match v.trim().to_ascii_lowercase().as_str() {
                "" => Ok(None),
                "1" | "true" | "yes" | "on" => Ok(Some(true)),
                "0" | "false" | "no" | "off" => Ok(Some(false)),
                _ => Err(E::invalid_value(serde::de::Unexpected::Str(v), &self)),
            }
        }
        fn visit_none<E: serde::de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_some<D2: serde::Deserializer<'de>>(self, d: D2) -> Result<Self::Value, D2::Error> {
            d.deserialize_any(V)
        }
    }
    d.deserialize_any(V)
}

/// `GET /api/tracks` のクエリパラメータ (すべて任意, camelCase)。
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TracksQuery {
    /// フリーテキスト検索 (search_tracks のトークン構文をそのまま使う)。
    pub q: Option<String>,
    /// rating 下限 (0-100 スケール。star4 = 80)。
    pub rating_min: Option<i64>,
    /// rating 上限 (0-100 スケール)。
    pub rating_max: Option<i64>,
    /// genre 部分一致 (小文字化して比較)。
    pub genre: Option<String>,
    /// album 部分一致 (小文字化して比較)。`albumExact=true` なら完全一致。
    pub album: Option<String>,
    /// true なら `album` を完全一致 (大文字小文字・前後空白以外を区別) で絞る。
    /// アルバム詳細/アルバム保存で "Dawn" が "Dawn (Remixes)" を含まないようにする (#B5)。
    #[serde(default, deserialize_with = "lenient_opt_bool")]
    pub album_exact: Option<bool>,
    /// アルバムの束ねキー (`/api/albums` の `albumKey`、デスクトップの album_key) の曲だけに絞る (#281)。
    /// 指定したときは `album` / `albumExact` を見ず、曲はディスク→トラック順 (`sort` は無視)。
    /// 古いホストはこの値を無視するので、クライアントは結果をキーでも絞り直すこと。
    pub album_key: Option<String>,
    /// 表示アーティスト名 (grouping=artist 表示名式) と完全一致で絞り込む。
    pub artist: Option<String>,
    /// 表示アルバムアーティスト名 (grouping=albumArtist 表示名式) と完全一致で絞り込む。
    pub album_artist: Option<String>,
    /// year 下限。
    pub year_from: Option<i64>,
    /// year 上限。
    pub year_to: Option<i64>,
    /// true なら解析済みのみ、false なら未解析のみ。
    #[serde(default, deserialize_with = "lenient_opt_bool")]
    pub analyzed: Option<bool>,
    /// offset/limit は Rust 側でスライスする。
    pub limit: Option<i64>,
    pub offset: Option<i64>,
    /// 並び替えフィールド / 方向 (DB の sort_field/sort_order に渡す)。
    pub sort: Option<String>,
    pub order: Option<String>,
}

/// 曲を返す API 共通のクエリ (`effectiveBpm` / `token`)。各ハンドラの本来のクエリとは
/// 別の `Query` 抽出として受ける (未知フィールドは無視されるので併用できる)。
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EffectiveBpmQuery {
    /// `false` なら `bpm` をタグ値のまま返す (同期の取り寄せ・書き戻し用)。省略時は実効 BPM。
    #[serde(default, deserialize_with = "lenient_opt_bool")]
    pub effective_bpm: Option<bool>,
    /// `?token=` 認証のトークン (sync ロールの判定に使う)。
    pub token: Option<String>,
}

/// 曲の応答の `bpm` を実効 BPM (タグ ?? 解析値) で埋めてよいか (A4 / D3)。
///
/// 曲を返す API (`/api/tracks`・`/api/tracks/{id}`・by-ids・lookup・similar・
/// プレイリスト曲・PATCH の応答) の `bpm` は既定で実効 BPM。呼び出し側が明示的に
/// タグ値を求めたときだけタグ値のまま返す:
/// - `effectiveBpm=false` (同期クライアントは取り寄せ・書き戻しで必ず付ける)
/// - sync ロールのトークン (同期として承認した端末。旧版の同期クライアントの保護)
///
/// 同期 (federation) はこの `bpm` をタグ値として子の DB に保存し、書き戻しで親へ
/// 送り返しうるため、解析値が混ざるとタグとして定着してしまう。User-Agent などの
/// 推測では判定しない (明示した要求だけを信じる)。
pub(crate) fn effective_bpm_allowed(
    state: &ApiState,
    headers: &axum::http::HeaderMap,
    query_token: Option<&str>,
    requested: Option<bool>,
) -> bool {
    if requested == Some(false) {
        return false;
    }
    let token = query_token.or_else(|| {
        headers
            .get("X-API-Token")
            .and_then(|v| v.to_str().ok())
    });
    token.and_then(|t| state.tokens.role_for(t)) != Some(crate::devices::DeviceRole::Sync)
}

/// `effective_bpm_allowed` が真なら `tracks` の `bpm` を実効 BPM で埋める。
fn apply_effective_bpm(
    db: &crate::db::Database,
    state: &ApiState,
    headers: &axum::http::HeaderMap,
    q: &EffectiveBpmQuery,
    tracks: &mut [Track],
) -> Result<(), ApiError> {
    if effective_bpm_allowed(state, headers, q.token.as_deref(), q.effective_bpm) {
        db.fill_effective_bpm(tracks)?;
    }
    Ok(())
}

/// `GET /api/tracks` — DB から取得 (q 有無で search/get を切替) → 構造化フィルタ → offset/limit。
/// 全件取得になりうるので、DB の読み出しとフィルタはブロッキング用スレッドで行う。
pub async fn list_tracks(
    State(state): State<ApiState>,
    headers: axum::http::HeaderMap,
    Query(q): Query<TracksQuery>,
    Query(bq): Query<EffectiveBpmQuery>,
) -> Result<Json<Vec<Track>>, ApiError> {
    super::run_blocking(move || list_tracks_blocking(&state, &headers, &q, &bq))
        .await
        .map(Json)
}

/// [`list_tracks`] の本体 (同期)。
fn list_tracks_blocking(
    state: &ApiState,
    headers: &axum::http::HeaderMap,
    q: &TracksQuery,
    bq: &EffectiveBpmQuery,
) -> Result<Vec<Track>, ApiError> {
    let db = state.db()?;

    // 1. 取得: q があればトークン検索、無ければ全件取得 (どちらも sort/order は DB に委譲)。
    //    構造化フィルタは DB を触らず Rust 側で適用するため、原則「全件」を引く。
    let sort = q.sort.as_deref();
    let order = q.order.as_deref();
    let has_query = matches!(q.q.as_deref(), Some(s) if !s.trim().is_empty());

    // 追加フィルタ (rating/album/year/analyzed) は後段で Rust 側 retain している (genre だけは SQL 側)。
    // これらが付いていると DB 側 LIMIT で打ち切ると取りこぼすため、上限は使えない。
    // そこで「q 指定 かつ 追加フィルタ無し」のときだけ DB へ limit/offset を委譲して
    // 全件転送を避ける (保守的対応)。フィルタがある場合・q 無しの全件取得は従来どおり。
    // genre: タグ単位の完全一致 (docs/genre/design.md §3)。検索構文の `genre:` と同じ判定を
    // SQL 側 (has_genre_tag) で行う。タグを含まない値 (`genre=` 空・空白のみ) は絞り込まない
    // (= 指定なしと同じ扱い。下の件数上限の判定にも数えない)。
    let genre_tags = q
        .genre
        .as_deref()
        .filter(|g| !crate::db::tracks::split_genre_tags(g).is_empty());

    let album_key = q.album_key.as_deref().filter(|k| !k.is_empty());
    let has_extra_filters = album_key.is_some()
        || q.rating_min.is_some()
        || q.rating_max.is_some()
        || genre_tags.is_some()
        || q.album.is_some()
        || q.artist.is_some()
        || q.album_artist.is_some()
        || q.year_from.is_some()
        || q.year_to.is_some()
        || q.analyzed.is_some();
    let db_pushdown = has_query && !has_extra_filters;

    // 全件転送を防ぐための上限。q 指定で追加フィルタが無いときのみ DB に渡す。
    const MAX_SEARCH_ROWS: i64 = 1000;
    let (db_limit, db_offset) = if db_pushdown {
        let lim = match q.limit {
            Some(l) if l >= 0 => l.min(MAX_SEARCH_ROWS),
            _ => MAX_SEARCH_ROWS,
        };
        (lim, q.offset.unwrap_or(0).max(0))
    } else {
        (ALL_ROWS, 0)
    };

    let mut tracks = match (q.q.as_deref(), genre_tags) {
        // albumKey: デスクトップのアルバム展開と同じ束ね方・同じ並び (q があればその中で)。
        _ if album_key.is_some() => {
            let scope = crate::db::tracks::AlbumScope {
                query: q.q.as_deref(),
                playlist_id: None,
            };
            let mut ts = db.get_album_tracks_scoped(album_key.unwrap_or_default(), scope)?;
            if let Some(tags) = genre_tags {
                let level = db.search_fold_level();
                ts.retain(|t| {
                    crate::db::tracks::genre_has_tags(t.genre.as_deref().unwrap_or(""), tags, level)
                });
            }
            ts
        }
        (Some(query), _) if !query.trim().is_empty() => {
            db.search_tracks_with_genre(query, genre_tags, db_limit, db_offset, sort, order)?
        }
        (_, Some(_)) => db.search_tracks_with_genre("", genre_tags, ALL_ROWS, 0, sort, order)?,
        _ => db.get_tracks(ALL_ROWS, 0, sort, order)?,
    };

    // 2. 構造化フィルタを Rust 側で適用 (指定された条件のみ判定する)。
    // rating: 0-100 スケール。指定された側のみ範囲判定する。
    if let Some(min) = q.rating_min {
        tracks.retain(|t| t.rating.unwrap_or(0) >= min);
    }
    if let Some(max) = q.rating_max {
        tracks.retain(|t| t.rating.unwrap_or(0) <= max);
    }
    // (genre は取得時に SQL 側で絞り込み済み。)
    // album: 小文字化して部分一致。albumExact=true なら完全一致
    // (/api/albums の GROUP BY album と同じ粒度。前後空白だけは無視する)。
    // `album=&albumExact=true` (空) は album が NULL / 空白のみの曲 (= /api/albums の
    // `album: ""`「不明なアルバム」) に一致する。
    if let Some(album) = q.album.as_deref().filter(|_| album_key.is_none()) {
        if q.album_exact.unwrap_or(false) {
            let want = album.trim();
            tracks.retain(|t| t.album.as_deref().unwrap_or("").trim() == want);
        } else {
            let needle = album.to_lowercase();
            tracks.retain(|t| {
                t.album
                    .as_deref()
                    .map(|a| a.to_lowercase().contains(&needle))
                    .unwrap_or(false)
            });
        }
    }
    // artist: 表示アーティスト名 (grouping=artist 表示名式) と完全一致。
    // 契約: trackArtist = artist || albumArtist || "" (空 = 不明なアーティスト)
    //   (空文字 "" は falsy=次へ、NULL も次へ、空白のみ " " は truthy=採用)。
    //   `artist=` (空) は artist / albumArtist とも無い曲に一致する。
    if let Some(want) = q.artist.as_deref() {
        tracks.retain(|t| display_artist(t.artist.as_deref(), t.album_artist.as_deref()) == want);
    }
    // albumArtist: 表示アルバムアーティスト名 (grouping=albumArtist 表示名式) と完全一致。
    // 契約: trackAlbumArtist = albumArtist || artist || "" (artist と優先順を入替)。
    if let Some(want) = q.album_artist.as_deref() {
        tracks.retain(|t| display_artist(t.album_artist.as_deref(), t.artist.as_deref()) == want);
    }
    // year: [year_from, year_to]。year が無い曲は範囲指定時に除外する。
    if let Some(from) = q.year_from {
        tracks.retain(|t| t.year.map(|y| y >= from).unwrap_or(false));
    }
    if let Some(to) = q.year_to {
        tracks.retain(|t| t.year.map(|y| y <= to).unwrap_or(false));
    }
    // analyzed: 解析済み track_id 集合との包含で絞り込む。
    if let Some(want_analyzed) = q.analyzed {
        // 解析キャッシュ (Tauri と共用) から track_id だけ取る。
        let analyzed_ids: std::collections::HashSet<i64> = db
            .get_all_analysis_cached()?
            .iter()
            .map(|a| a.track_id)
            .collect();
        tracks.retain(|t| analyzed_ids.contains(&t.track_id) == want_analyzed);
    }

    // 3. offset/limit を Rust 側でスライス (offset 既定 0、limit 既定なし=全件)。
    //    db_pushdown 経路では DB が既に offset/limit を適用済みなのでそのまま返す
    //    (二重スライスを避ける)。それ以外 (q 無し or 追加フィルタ有り) は従来どおり。
    if db_pushdown {
        // 実効 BPM (タグ ?? 解析値) にそろえる (A4)。
        apply_effective_bpm(&db, state, headers, bq, &mut tracks)?;
        return Ok(tracks);
    }
    let offset = q.offset.unwrap_or(0).max(0) as usize;
    let mut sliced: Vec<Track> = if offset >= tracks.len() {
        Vec::new()
    } else {
        let rest = &tracks[offset..];
        match q.limit {
            Some(lim) if lim >= 0 => rest.iter().take(lim as usize).cloned().collect(),
            _ => rest.to_vec(),
        }
    };
    // 実効 BPM (タグ ?? 解析値) にそろえる (A4)。
    apply_effective_bpm(&db, state, headers, bq, &mut sliced)?;
    Ok(sliced)
}

/// `GET /api/tracks/:trackId` — 1 曲取得。見つからなければ 404。
pub async fn get_track(
    State(state): State<ApiState>,
    Path(track_id): Path<i64>,
    headers: axum::http::HeaderMap,
    Query(bq): Query<EffectiveBpmQuery>,
) -> Result<Json<Track>, ApiError> {
    let db = state.db()?;
    let mut found = db.get_tracks_by_ids(&[track_id])?;
    // 実効 BPM (タグ ?? 解析値) にそろえる (A4)。
    apply_effective_bpm(&db, &state, &headers, &bq, &mut found)?;
    match found.into_iter().next() {
        Some(track) => Ok(Json(track)),
        None => Err(ApiError::not_found("track not found")),
    }
}

/// `POST /api/tracks/by-ids` のボディ。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ByIdsBody {
    pub track_ids: Vec<i64>,
}

/// `POST /api/tracks/by-ids` — ID 列を入力順のまま Track へ解決する。
pub async fn tracks_by_ids(
    State(state): State<ApiState>,
    headers: axum::http::HeaderMap,
    Query(bq): Query<EffectiveBpmQuery>,
    ExtractJson(body): ExtractJson<ByIdsBody>,
) -> Result<Json<Vec<Track>>, ApiError> {
    let db = state.db()?;
    let mut tracks = db.get_tracks_by_ids(&body.track_ids)?;
    // 実効 BPM (タグ ?? 解析値) にそろえる (A4)。
    apply_effective_bpm(&db, &state, &headers, &bq, &mut tracks)?;
    Ok(Json(tracks))
}

/// federation lookup 共通の persistent ID 配列。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistentIdsBody {
    pub persistent_ids: Vec<String>,
}

/// `POST /api/tracks/lookup` — persistent ID 列を入力順のまま Track へ解決する。
///
/// 他の曲 API と同じく `bpm` は既定で実効 BPM。同期の書き戻しは `effectiveBpm=false`
/// を付けてタグ値で比較する (sync ロールのトークンも常にタグ値)。
pub async fn tracks_lookup(
    State(state): State<ApiState>,
    headers: axum::http::HeaderMap,
    Query(bq): Query<EffectiveBpmQuery>,
    ExtractJson(body): ExtractJson<PersistentIdsBody>,
) -> Result<Json<Vec<Track>>, ApiError> {
    let db = state.db()?;
    let mut tracks = db.get_tracks_by_persistent_ids(&body.persistent_ids)?;
    apply_effective_bpm(&db, &state, &headers, &bq, &mut tracks)?;
    Ok(Json(tracks))
}

/// `POST /api/analysis/lookup` のボディ。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnalysisLookupBody {
    pub persistent_ids: Vec<String>,
    #[serde(default)]
    pub include_peaks: bool,
}

/// federation 用の解析結果。既存 TrackAnalysis に persistentId を加え、
/// peaks は明示的に要求された場合だけシリアライズする。
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AnalysisLookupItem {
    pub persistent_id: String,
    pub track_id: i64,
    pub version: i64,
    pub analyzed_at: String,
    pub bpm: Option<f64>,
    pub key_camelot: Option<String>,
    pub key_name: Option<String>,
    pub energy: Option<f64>,
    pub loudness_lufs: Option<f64>,
    pub replaygain_db: Option<f64>,
    pub vector: Vec<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub peaks: Option<Vec<f32>>,
}

/// `POST /api/analysis/lookup` — persistent ID 列に対応する解析結果を返す。
pub async fn analysis_lookup(
    State(state): State<ApiState>,
    ExtractJson(body): ExtractJson<AnalysisLookupBody>,
) -> Result<Json<Vec<AnalysisLookupItem>>, ApiError> {
    let include_peaks = body.include_peaks;
    let analyses = state
        .db()?
        .get_analysis_by_persistent_ids(&body.persistent_ids, include_peaks)?;
    Ok(Json(
        analyses
            .into_iter()
            .map(|(persistent_id, analysis)| AnalysisLookupItem {
                persistent_id,
                track_id: analysis.track_id,
                version: analysis.version,
                analyzed_at: analysis.analyzed_at,
                bpm: analysis.bpm,
                key_camelot: analysis.key_camelot,
                key_name: analysis.key_name,
                energy: analysis.energy,
                loudness_lufs: analysis.loudness_lufs,
                replaygain_db: analysis.replaygain_db,
                vector: analysis.vector,
                peaks: include_peaks.then_some(analysis.peaks),
            })
            .collect(),
    ))
}

// ===== federation reverse upload =====

/// `POST /api/tracks/upload` の JSON metadata。
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackUploadMetadata {
    pub persistent_id: String,
    pub name: Option<String>,
    pub artist: Option<String>,
    pub album_artist: Option<String>,
    pub composer: Option<String>,
    pub album: Option<String>,
    pub genre: Option<String>,
    pub year: Option<i64>,
    pub bpm: Option<i64>,
    pub comments: Option<String>,
    pub track_number: Option<i64>,
    pub track_count: Option<i64>,
    pub disc_number: Option<i64>,
    pub disc_count: Option<i64>,
    #[serde(default)]
    pub compilation: bool,
    pub rating: Option<i64>,
    pub total_time_ms: Option<i64>,
    pub file_name: String,
    pub file_size: u64,
}

fn valid_track_pid(value: &str) -> bool {
    value.len() == 16
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'A'..=b'F').contains(&byte))
}

fn upload_source_hint(file_name: &str) -> Result<PathBuf, ApiError> {
    let extension = FsPath::new(file_name)
        .extension()
        .and_then(|value| value.to_str())
        .map(str::trim)
        .filter(|value| {
            !value.is_empty()
                && value.len() <= 10
                && value
                    .chars()
                    .all(|character| character.is_ascii_alphanumeric())
        })
        .ok_or_else(|| ApiError::new(StatusCode::BAD_REQUEST, "fileName has no valid extension"))?;
    Ok(PathBuf::from(format!(
        "upload.{}",
        extension.to_ascii_lowercase()
    )))
}

fn existing_track(
    db: &crate::db::Database,
    persistent_id: &str,
) -> Result<Option<Track>, ApiError> {
    Ok(db
        .get_tracks_by_persistent_ids(&[persistent_id.to_string()])?
        .into_iter()
        .next())
}

/// PID 行が指す音源を実際に開け、通常ファイルかつ申告サイズどおりなら冪等成功にできる。
fn existing_track_file_matches(track: &Track, expected_size: u64) -> bool {
    let Some(path) = track.location_path.as_deref() else {
        return false;
    };
    let Ok(file) = std::fs::File::open(path) else {
        return false;
    };
    file.metadata()
        .is_ok_and(|metadata| metadata.is_file() && metadata.len() == expected_size)
}

/// 同一曲とみなせる再生時間の差。エンコード差で数十 ms ずれることがある。
const UPLOAD_DURATION_TOLERANCE_MS: i64 = 2_000;

fn normalized_field(value: Option<&str>) -> String {
    value.unwrap_or_default().trim().to_lowercase()
}

/// 修復 upload に入る前に、母艦の既存行が本当に同じ曲かをメタデータで確かめる。
/// persistent_id は送り出した端末の中でしか一意でないため、この照合を省くと
/// PID 衝突で母艦の別の曲の実体だけを差し替えられてしまう。
fn upload_matches_existing_track(metadata: &TrackUploadMetadata, track: &Track) -> bool {
    if normalized_field(metadata.name.as_deref()) != normalized_field(track.name.as_deref()) {
        return false;
    }
    if normalized_field(metadata.artist.as_deref()) != normalized_field(track.artist.as_deref()) {
        return false;
    }
    match (metadata.total_time_ms, track.total_time_ms) {
        (Some(uploaded), Some(existing)) => {
            (uploaded - existing).abs() <= UPLOAD_DURATION_TOLERANCE_MS
        }
        _ => true,
    }
}

fn persistent_id_collision() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "persistent_id が母艦の別の曲と衝突しています",
    )
}

/// 修復で location を差し替えたあと、どの曲からも参照されなくなった旧ファイルを消す。
fn discard_replaced_upload_file(
    db: &crate::db::Database,
    track_id: i64,
    previous: Option<&str>,
    current: &str,
) {
    let Some(previous) = previous.map(str::trim).filter(|path| !path.is_empty()) else {
        return;
    };
    if previous == current {
        return;
    }
    let still_referenced = db
        .conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM tracks WHERE location_path = ?1 AND track_id <> ?2)",
            rusqlite::params![previous, track_id],
            |row| row.get::<_, bool>(0),
        )
        .unwrap_or(true);
    if !still_referenced {
        let _ = std::fs::remove_file(previous);
    }
}

/// organizer root を確定し、既存 symlink を解決した上で意図した親が root 配下か検証する。
/// 未作成の末尾要素は通常コンポーネントだけを逐次連結し、検証前には作成しない。
fn verified_upload_parent(
    root: &FsPath,
    intended_parent: &FsPath,
) -> Result<(PathBuf, PathBuf), ApiError> {
    std::fs::create_dir_all(root).map_err(|error| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("failed to create upload root: {error}"),
        )
    })?;
    let canonical_root = root.canonicalize().map_err(|error| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("failed to canonicalize upload root: {error}"),
        )
    })?;
    let relative = intended_parent.strip_prefix(root).map_err(|_| {
        ApiError::new(
            StatusCode::BAD_REQUEST,
            "upload target is outside the organizer root",
        )
    })?;
    let mut resolved = canonical_root.clone();
    for component in relative.components() {
        let Component::Normal(name) = component else {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "upload target contains an invalid path component",
            ));
        };
        let candidate = resolved.join(name);
        resolved = match std::fs::symlink_metadata(&candidate) {
            Ok(_) => candidate.canonicalize().map_err(|error| {
                ApiError::new(
                    StatusCode::BAD_REQUEST,
                    format!("failed to canonicalize upload parent: {error}"),
                )
            })?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => candidate,
            Err(error) => {
                return Err(ApiError::new(
                    StatusCode::BAD_REQUEST,
                    format!("failed to inspect upload parent: {error}"),
                ))
            }
        };
        if !resolved.starts_with(&canonical_root) {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "upload target is outside the organizer root",
            ));
        }
    }
    Ok((canonical_root, resolved))
}

#[derive(Debug)]
struct TempUpload(PathBuf);

impl Drop for TempUpload {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn create_upload_temp(parent: &FsPath) -> Result<(TempUpload, std::fs::File), ApiError> {
    std::fs::create_dir_all(parent).map_err(|error| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("failed to create upload directory: {error}"),
        )
    })?;
    for _ in 0..16 {
        let mut random = [0u8; 16];
        getrandom::getrandom(&mut random).map_err(|error| {
            ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("failed to create upload temp name: {error}"),
            )
        })?;
        let suffix = random
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        let path = parent.join(format!(".crateforge-upload-{suffix}.part"));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(file) => return Ok((TempUpload(path), file)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(ApiError::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("failed to create upload temp file: {error}"),
                ))
            }
        }
    }
    Err(ApiError::new(
        StatusCode::INTERNAL_SERVER_ERROR,
        "failed to allocate upload temp file",
    ))
}

/// raw body を一意な一時ファイルへ保存する。PID lock はこの処理の外でのみ取得する。
async fn stream_upload_temp(
    body: axum::body::Body,
    parent: &FsPath,
    expected_size: u64,
    max_size: u64,
) -> Result<TempUpload, ApiError> {
    use futures_util::StreamExt;

    let (temp, mut file) = create_upload_temp(parent)?;
    let mut received = 0u64;
    let mut stream = body.into_data_stream();
    while let Some(chunk) = stream.next().await {
        let chunk =
            chunk.map_err(|error| ApiError::new(StatusCode::BAD_REQUEST, error.to_string()))?;
        received = received.saturating_add(chunk.len() as u64);
        if received > max_size {
            return Err(ApiError::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                format!("received audio exceeds the upload limit ({max_size} bytes)"),
            ));
        }
        if received > expected_size {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                format!(
                    "received audio size exceeds fileSize (expected {expected_size}, got at least {received})"
                ),
            ));
        }
        file.write_all(&chunk).map_err(|error| {
            ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("failed to write upload: {error}"),
            )
        })?;
    }
    if received != expected_size {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            format!(
                "received audio size does not match fileSize (expected {expected_size}, got {received})"
            ),
        ));
    }
    file.flush()
        .and_then(|_| file.sync_all())
        .map_err(|error| {
            ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("failed to flush upload: {error}"),
            )
        })?;
    drop(file);
    Ok(temp)
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackUploadReady {
    pub upload_id: String,
}

/// 十分に古い upload の残骸だけを掃除する。強制終了で残った staging の `.part` と、
/// 本体 PUT が来ないまま放置された metadata JSON が対象。best-effort で失敗は無視する。
pub fn gc_upload_artifacts(app_data_dir: &FsPath, organize_root: Option<&FsPath>) {
    const MAX_AGE: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

    let staging_root = organize_root
        .map(FsPath::to_path_buf)
        .unwrap_or_else(|| app_data_dir.join("Synced Uploads"));
    for dir in [
        app_data_dir.join(".sync-uploads"),
        staging_root.join(".sync-upload-staging"),
    ] {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let stale = entry
                .metadata()
                .ok()
                .filter(std::fs::Metadata::is_file)
                .and_then(|metadata| metadata.modified().ok())
                .and_then(|modified| modified.elapsed().ok())
                .is_some_and(|age| age > MAX_AGE);
            if stale {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
}

/// `POST /api/tracks/upload` — metadata を検証・保存し、raw body 用 uploadId を返す。
/// 既存 PID でも実ファイルを開けない、またはサイズ不一致なら修復 upload を受け付ける。
pub async fn prepare_track_upload(
    State(state): State<ApiState>,
    ExtractJson(metadata): ExtractJson<TrackUploadMetadata>,
) -> Result<Response, ApiError> {
    if !valid_track_pid(&metadata.persistent_id) {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "persistentId must be 16-character uppercase hexadecimal",
        ));
    }
    if metadata.file_size > TRACK_UPLOAD_MAX_BYTES {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "fileSize exceeds the 2 GiB upload limit",
        ));
    }
    upload_source_hint(&metadata.file_name)?;
    let upload_lock = track_upload_lock(&metadata.persistent_id).await;
    let _guard = upload_lock.lock().await;
    let db = state.db()?;
    let pending_dir = state.app_data_dir().join(".sync-uploads");
    let target = pending_dir.join(format!("{}.json", metadata.persistent_id));
    if let Some(track) = existing_track(&db, &metadata.persistent_id)? {
        if existing_track_file_matches(&track, metadata.file_size) {
            // 本体 PUT が来ないまま冪等成功に落ちた場合、前回の受理記録は用済み。
            let _ = std::fs::remove_file(&target);
            return Ok((StatusCode::OK, Json(track)).into_response());
        }
        if !upload_matches_existing_track(&metadata, &track) {
            return Err(persistent_id_collision());
        }
    }

    std::fs::create_dir_all(&pending_dir).map_err(|error| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("failed to create pending upload directory: {error}"),
        )
    })?;
    let (mut temp, mut file) = create_upload_temp(&pending_dir)?;
    serde_json::to_writer(&mut file, &metadata).map_err(|error| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("failed to save upload metadata: {error}"),
        )
    })?;
    file.flush()
        .and_then(|_| file.sync_all())
        .map_err(|error| {
            ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("failed to flush upload metadata: {error}"),
            )
        })?;
    drop(file);
    if target.exists() {
        std::fs::remove_file(&target).map_err(|error| {
            ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("failed to replace upload metadata: {error}"),
            )
        })?;
    }
    std::fs::rename(&temp.0, target).map_err(|error| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("failed to publish upload metadata: {error}"),
        )
    })?;
    temp.0 = PathBuf::new();
    Ok((
        StatusCode::ACCEPTED,
        Json(TrackUploadReady {
            upload_id: metadata.persistent_id,
        }),
    )
        .into_response())
}

/// `PUT /api/tracks/upload/{uploadId}` — raw 音源を逐次保存して size 検証し、
/// 同じ organizer root 内の rename 後に supplied PID で DB へ追加・修復する。
pub async fn upload_track_body(
    State(state): State<ApiState>,
    Path(upload_id): Path<String>,
    body: axum::body::Body,
) -> Result<Response, ApiError> {
    if !valid_track_pid(&upload_id) {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "uploadId must be 16-character uppercase hexadecimal",
        ));
    }
    let metadata_path = state
        .app_data_dir()
        .join(".sync-uploads")
        .join(format!("{upload_id}.json"));
    let metadata: TrackUploadMetadata = serde_json::from_reader(
        std::fs::File::open(&metadata_path)
            .map_err(|_| ApiError::not_found("upload metadata not found"))?,
    )
    .map_err(|error| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("failed to read upload metadata: {error}"),
        )
    })?;
    if metadata.persistent_id != upload_id {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "upload metadata does not match uploadId",
        ));
    }
    if metadata.file_size > TRACK_UPLOAD_MAX_BYTES {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "fileSize exceeds the 2 GiB upload limit",
        ));
    }
    let source_hint = upload_source_hint(&metadata.file_name)?;
    let db = state.db()?;

    // 通常の organizer 設定を尊重し、未設定/無効時も管理下の退避先へ必ず着地させる。
    let root = db
        .organize_root()
        .map(PathBuf::from)
        .unwrap_or_else(|| state.app_data_dir().join("Synced Uploads"));
    let track_meta = crate::organizer::TrackMeta {
        title: metadata.name.as_deref(),
        artist: metadata.artist.as_deref(),
        album_artist: metadata.album_artist.as_deref(),
        album: metadata.album.as_deref(),
        compilation: metadata.compilation,
        track_number: metadata.track_number,
        disc_number: metadata.disc_number,
        disc_count: metadata.disc_count,
    };
    drop(db);
    let intended_target = crate::organizer::target_path(&root, &track_meta, &source_hint);
    let intended_parent = intended_target.parent().ok_or_else(|| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "upload target has no parent",
        )
    })?;
    // 既存 symlink も含めて親を root 配下へ解決してから、root 内の隔離領域へ受信する。
    let (canonical_root, verified_parent) = verified_upload_parent(&root, intended_parent)?;
    let staging_dir = canonical_root.join(".sync-upload-staging");
    std::fs::create_dir_all(&staging_dir).map_err(|error| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("failed to create upload staging directory: {error}"),
        )
    })?;
    let staging_dir = staging_dir.canonicalize().map_err(|error| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("failed to canonicalize upload staging directory: {error}"),
        )
    })?;
    if !staging_dir.starts_with(&canonical_root) {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "upload staging directory is outside the organizer root",
        ));
    }
    let mut temp = stream_upload_temp(
        body,
        &staging_dir,
        metadata.file_size,
        TRACK_UPLOAD_MAX_BYTES,
    )
    .await?;

    // ネットワーク受信後に同じ PID の公開だけを短く直列化する。
    let upload_lock = track_upload_lock(&metadata.persistent_id).await;
    let _guard = upload_lock.lock().await;
    let db = state.db()?;
    if let Some(track) = existing_track(&db, &metadata.persistent_id)? {
        if existing_track_file_matches(&track, metadata.file_size) {
            let _ = std::fs::remove_file(&metadata_path);
            return Ok((StatusCode::OK, Json(track)).into_response());
        }
        // 別曲の実体だけを差し替えないよう、着地させる前に照合する。
        if !upload_matches_existing_track(&metadata, &track) {
            return Err(persistent_id_collision());
        }
    }

    // 検証済みの親だけをここで作成し、作成後の canonical path も再確認する。
    std::fs::create_dir_all(&verified_parent).map_err(|error| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("failed to create upload directory: {error}"),
        )
    })?;
    let published_parent = verified_parent.canonicalize().map_err(|error| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("failed to canonicalize upload directory: {error}"),
        )
    })?;
    if !published_parent.starts_with(&canonical_root) {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "upload target is outside the organizer root",
        ));
    }
    let file_name = intended_target.file_name().ok_or_else(|| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "upload target has no file name",
        )
    })?;
    let target =
        crate::organizer::resolve_collision(&published_parent.join(file_name), &source_hint);
    std::fs::rename(&temp.0, &target).map_err(|error| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("failed to atomically land upload: {error}"),
        )
    })?;
    temp.0 = PathBuf::new();

    let location_path = target.to_string_lossy().to_string();
    let location_url = crate::itunes_xml::writer::path_to_file_url(&location_path);
    if let Some(existing) = existing_track(&db, &metadata.persistent_id)? {
        if let Err(error) = db.conn.execute(
            "UPDATE tracks
             SET location_path = ?1, location_raw = ?2, file_exists = 1
             WHERE track_id = ?3",
            rusqlite::params![location_path, location_url, existing.track_id],
        ) {
            let _ = std::fs::remove_file(&target);
            return Err(ApiError::from(error));
        }
        discard_replaced_upload_file(
            &db,
            existing.track_id,
            existing.location_path.as_deref(),
            &location_path,
        );
        let track = db
            .get_track_by_track_id(existing.track_id)?
            .ok_or_else(|| {
                ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "repaired track missing")
            })?;
        let _ = std::fs::remove_file(&metadata_path);
        // 既存曲の実体差し替え (repair)。同一パスに着地しうるため、ジャケットも
        // 変わった扱いで WebView のアートワークキャッシュを捨てさせる。
        state.notify_artwork_changed();
        return Ok((StatusCode::OK, Json(track)).into_response());
    }
    let track_id = match db.add_imported_track_with_persistent_id(
        &metadata.persistent_id,
        metadata.name.as_deref(),
        metadata.artist.as_deref(),
        metadata.album_artist.as_deref(),
        metadata.composer.as_deref(),
        metadata.album.as_deref(),
        metadata.genre.as_deref(),
        metadata.year,
        metadata.bpm,
        metadata.comments.as_deref(),
        metadata.track_number,
        metadata.track_count,
        metadata.disc_number,
        metadata.disc_count,
        metadata.compilation,
        metadata.rating,
        metadata.total_time_ms,
        &location_path,
        &location_url,
    ) {
        Ok(track_id) => track_id,
        Err(error) => {
            let _ = std::fs::remove_file(&target);
            if let Some(track) = existing_track(&db, &metadata.persistent_id)? {
                if existing_track_file_matches(&track, metadata.file_size) {
                    let _ = std::fs::remove_file(&metadata_path);
                    return Ok((StatusCode::OK, Json(track)).into_response());
                }
            }
            return Err(ApiError::from(error));
        }
    };
    // 技術メタデータ (#171) は受け取った実ファイルから読む (失敗してもアップロードは成功扱い)。
    if let Err(e) = crate::importer::refresh_tech_meta_from_file(&db, track_id, &target) {
        crate::elog!("upload: tech meta read failed ({e})");
    }
    let track = db.get_track_by_track_id(track_id)?.ok_or_else(|| {
        ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "inserted track missing")
    })?;
    // 公開できた metadata は用済み。残すと次回の PUT が古い内容で通ってしまう。
    let _ = std::fs::remove_file(&metadata_path);
    state.notify_library_changed(None);
    Ok((StatusCode::CREATED, Json(track)).into_response())
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnalysisUploadRow {
    pub persistent_id: String,
    pub version: i64,
    pub analyzed_at: String,
    pub bpm: Option<f64>,
    pub key_camelot: Option<String>,
    pub key_name: Option<String>,
    pub energy: Option<f64>,
    pub loudness_lufs: Option<f64>,
    pub replaygain_db: Option<f64>,
    #[serde(default)]
    pub vector: Vec<f64>,
    #[serde(default)]
    pub peaks: Vec<f32>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AnalysisUploadResult {
    pub persistent_id: String,
    pub status: &'static str,
}

/// track の存在確認、版・時刻比較、upsert を同じ transaction 内で完結させる。
fn conditionally_upsert_analysis(
    db: &mut crate::db::Database,
    row: &AnalysisUploadRow,
) -> Result<(&'static str, bool), ApiError> {
    let tx = db.conn.transaction()?;
    let track_id = tx
        .query_row(
            "SELECT track_id FROM tracks WHERE persistent_id = ?1",
            [&row.persistent_id],
            |record| record.get::<_, i64>(0),
        )
        .optional()?;
    let Some(track_id) = track_id else {
        tx.commit()?;
        return Ok(("rejected", false));
    };
    let existing = tx
        .query_row(
            "SELECT version, analyzed_at
             FROM track_analysis WHERE persistent_id = ?1",
            [&row.persistent_id],
            |record| Ok((record.get::<_, i64>(0)?, record.get::<_, String>(1)?)),
        )
        .optional()?;
    let should_upsert = match existing {
        None => true,
        Some((version, _)) if row.version > version => true,
        Some((version, _)) if row.version < version => false,
        Some((_, analyzed_at)) => {
            let incoming = chrono::DateTime::parse_from_rfc3339(&row.analyzed_at).ok();
            let stored = chrono::DateTime::parse_from_rfc3339(&analyzed_at).ok();
            matches!((incoming, stored), (Some(incoming), Some(stored)) if incoming > stored)
        }
    };
    if !should_upsert {
        tx.commit()?;
        return Ok(("skipped", false));
    }

    let vector = serde_json::to_string(&row.vector).unwrap_or_else(|_| "[]".to_string());
    let peaks = serde_json::to_string(&row.peaks).unwrap_or_else(|_| "[]".to_string());
    tx.execute(
        "INSERT INTO track_analysis
            (persistent_id, track_id, version, analyzed_at, bpm, key_camelot, key_name,
             energy, loudness_lufs, replaygain_db, vector, peaks)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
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
        rusqlite::params![
            row.persistent_id,
            track_id,
            row.version,
            row.analyzed_at,
            row.bpm,
            row.key_camelot,
            row.key_name,
            row.energy,
            row.loudness_lufs,
            row.replaygain_db,
            vector,
            peaks,
        ],
    )?;
    tx.commit()?;
    Ok(("upserted", true))
}

/// `POST /api/analysis` — 現行バージョンだけを PID 単位で条件付き upsert する。
pub async fn upload_analyses(
    State(state): State<ApiState>,
    ExtractJson(rows): ExtractJson<Vec<AnalysisUploadRow>>,
) -> Result<Json<Vec<AnalysisUploadResult>>, ApiError> {
    let mut db = state.db()?;
    let mut results = Vec::with_capacity(rows.len());
    let mut changed = false;
    for row in rows {
        let status = if !valid_track_pid(&row.persistent_id)
            || row.version != crate::db::analysis::ANALYSIS_VERSION
        {
            "rejected"
        } else {
            let (status, did_change) = conditionally_upsert_analysis(&mut db, &row)?;
            changed |= did_change;
            status
        };
        results.push(AnalysisUploadResult {
            persistent_id: row.persistent_id,
            status,
        });
    }
    if changed {
        state.notify_library_changed(None);
    }
    Ok(Json(results))
}

/// `GET /api/tracks/:trackId/analysis` — 解析結果 (未解析なら JSON null, 200)。
pub async fn get_track_analysis(
    State(state): State<ApiState>,
    Path(track_id): Path<i64>,
) -> Result<Json<Option<TrackAnalysis>>, ApiError> {
    let db = state.db()?;
    // keyCamelot / keyName は実効キー (手動上書き ?? 解析値) で返す。
    // モバイル等は上書きを意識せずそのまま表示できる。
    let analysis = db
        .get_analysis(track_id)?
        .map(TrackAnalysis::into_effective_key);
    Ok(Json(analysis))
}

/// `GET /api/tracks/:trackId/similar` のクエリ。
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SimilarQuery {
    pub limit: Option<usize>,
    /// BPM 許容差 (base BPM に対する割合)。
    pub bpm_tol: Option<f64>,
    /// Camelot 互換キーのみに絞るか。
    #[serde(default, deserialize_with = "lenient_opt_bool")]
    pub key_compatible: Option<bool>,
    /// エネルギー許容差 (0..1 の絶対差)。
    pub energy_tol: Option<f64>,
}

/// `GET /api/tracks/:trackId/similar` — GUI の `get_similar` と同じ
/// [`crate::library::similar::similar_hits`] の結果に、実効 BPM の補完だけを足す。
/// 基準曲が未解析 (ベクトル空) なら空配列を返す。
pub async fn get_similar_tracks(
    State(state): State<ApiState>,
    Path(track_id): Path<i64>,
    headers: axum::http::HeaderMap,
    Query(q): Query<SimilarQuery>,
    Query(bq): Query<EffectiveBpmQuery>,
) -> Result<Json<Vec<SimilarHit>>, ApiError> {
    let db = state.db()?;
    let opts = SimilarOpts {
        bpm_tol: q.bpm_tol,
        key_compatible: q.key_compatible.unwrap_or(false),
        energy_tol: q.energy_tol,
    };
    let limit = q.limit.unwrap_or(DEFAULT_SIMILAR_LIMIT);
    let (mut tracks, distances): (Vec<Track>, Vec<f64>) =
        similar_hits(&db, track_id, &opts, limit)?
            .into_iter()
            .map(|hit| (hit.track, hit.distance))
            .unzip();
    // 実効 BPM (タグ ?? 解析値) にそろえる (D3)。HTTP だけの規則なのでここで行う。
    apply_effective_bpm(&db, &state, &headers, &bq, &mut tracks)?;
    let hits = tracks
        .into_iter()
        .zip(distances)
        .map(|(track, distance)| SimilarHit { track, distance })
        .collect();
    Ok(Json(hits))
}

/// `GET /api/now-playing` — DJ アシスト (#280) の今の曲 (取得元・一致した trackId・候補) と
/// このセッションの履歴。デスクトップの DJ アシストと同じ状態。テスト環境など
/// アプリが無いときは今の曲なし。
pub async fn get_now_playing(State(state): State<ApiState>) -> Json<Value> {
    let snap = state.now_playing.as_ref().map(|svc| svc.snapshot());
    match snap {
        Some(s) => Json(serde_json::to_value(s).unwrap_or(Value::Null)),
        None => Json(json!({ "current": null, "history": [], "icecast": null })),
    }
}

// ===== 解析キュー =====
// `POST /api/analysis` (他デバイスで計算済みの解析結果のアップロード) とは別物。
// こちらはこの PC のバックグラウンド解析ワーカ (`crate::analyzer::Analyzer`) に解析を依頼する。

/// `POST /api/tracks/analyze` 1 リクエストあたりの ID 上限 (重複排除後)。
/// 解析は 1 曲数秒かかるため、これ以上はクライアント側で分割して投げてもらう。
pub(crate) const ANALYZE_MAX_IDS: usize = 1000;

/// `POST /api/tracks/analyze` のボディ。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnalyzeTracksBody {
    pub track_ids: Vec<i64>,
    /// true なら解析済み (現行バージョン) の曲も再解析する。
    #[serde(default)]
    pub force: bool,
}

/// 投入前の振り分け結果。`queue` だけをワーカへ渡す。
#[derive(Debug, Default, PartialEq)]
pub(crate) struct AnalyzePlan {
    /// ワーカへ投入する ID (入力順・重複排除済み)。
    pub queue: Vec<i64>,
    /// 現行バージョンで解析済みのためスキップした曲数 (`force=false` のときのみ)。
    pub already_analyzed: usize,
    /// 音源ファイルが無い (パス未設定・実ファイル欠落) ため解析できない ID。
    pub missing_file: Vec<i64>,
    /// DB に存在しない ID。
    pub unknown: Vec<i64>,
}

/// 重複排除済みの ID 列を「投入 / 解析済み / ファイル無し / 不明」に振り分ける。
/// 判定はワーカ (`analyzer::process_batch`) の絞り込みと同じ条件にそろえ、
/// レスポンスの `queued` が実際に解析される曲数とほぼ一致するようにする。
pub(crate) fn plan_analysis(
    db: &crate::db::Database,
    ids: &[i64],
    force: bool,
) -> rusqlite::Result<AnalyzePlan> {
    let mut plan = AnalyzePlan::default();
    for &id in ids {
        let Some(track) = db.get_track_by_track_id(id)? else {
            plan.unknown.push(id);
            continue;
        };
        if !force && !db.needs_analysis(id)? {
            plan.already_analyzed += 1;
            continue;
        }
        let has_file = matches!(
            (track.persistent_id.as_deref(), track.location_path.as_deref()),
            (Some(pid), Some(path)) if !pid.is_empty() && !path.is_empty() && FsPath::new(path).exists()
        );
        if has_file {
            plan.queue.push(id);
        } else {
            plan.missing_file.push(id);
        }
    }
    Ok(plan)
}

/// `POST /api/tracks/analyze` — 指定曲の BPM/Key/Energy/類似度ベクトル解析をキューへ積む。
///
/// - ボディ: `{ "trackIds": [i64...], "force"?: bool }`。ID は入力順のまま重複排除する。
/// - 検証順: ボディ検証 (空 / 上限超過 → 400) → 解析ワーカの有無 (無ければ 503)
///   → DB で振り分け。ワーカ不在でも入力ミスは 400 として先に知らせる。
/// - 不明 ID は無視して `unknownTrackIds` で返す。ただし全 ID が不明なら 404。
/// - 解析済み (force=false) / ファイル無しの曲は投入せず、件数・ID を返す。
/// - 成功時は常に 202 (`queued` は 0 のこともある)。進捗は `GET /api/analysis/status`
///   をポーリングする (GUI には従来どおり `analysis-progress` イベントが届く)。
pub async fn analyze_tracks(
    State(state): State<ApiState>,
    ExtractJson(body): ExtractJson<AnalyzeTracksBody>,
) -> Result<Response, ApiError> {
    let mut seen = std::collections::HashSet::new();
    let ids: Vec<i64> = body
        .track_ids
        .into_iter()
        .filter(|id| seen.insert(*id))
        .collect();
    if ids.is_empty() {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "trackIds is empty"));
    }
    if ids.len() > ANALYZE_MAX_IDS {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            format!("too many trackIds (max {ANALYZE_MAX_IDS} per request)"),
        ));
    }

    // 解析ワーカは ApiState が持つハンドルへ投入する (AppHandle の managed state を経由しない、#88)。
    let analyzer = state.analyzer.as_ref().ok_or_else(|| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "analyzer is not available (not initialized)",
        )
    })?;

    let plan = plan_analysis(&state.db()?, &ids, body.force)?;
    if plan.unknown.len() == ids.len() {
        return Err(ApiError::not_found("no known trackIds"));
    }
    let queued = plan.queue.len();
    analyzer.submit(plan.queue, body.force);

    Ok((
        StatusCode::ACCEPTED,
        Json(json!({
            "queued": queued,
            "alreadyAnalyzed": plan.already_analyzed,
            "missingFileTrackIds": plan.missing_file,
            "unknownTrackIds": plan.unknown,
        })),
    )
        .into_response())
}

/// `GET /api/analysis/status` — 解析の進捗サマリ (`commands::analysis::get_analysis_status` 相当)。
/// `{ analyzed, total, pending }`。`pending` は解析ワーカのキュー待ち + 処理中の ID 数 (概数) で、
/// ワーカが取得できない場合 (API 単体起動 / 未初期化) は null。
pub async fn get_analysis_status(State(state): State<ApiState>) -> Result<Json<Value>, ApiError> {
    let (analyzed, total) = state.db()?.analysis_status()?;
    let pending = state.analyzer.as_ref().map(|analyzer| analyzer.pending());
    Ok(Json(json!({
        "analyzed": analyzed,
        "total": total,
        "pending": pending,
    })))
}

/// `GET /api/stats` — ライブラリ統計。
pub async fn get_stats(State(state): State<ApiState>) -> Result<Json<LibraryStats>, ApiError> {
    let db = state.db()?;
    Ok(Json(db.library_stats()?))
}

/// `GET /api/genres` — ジャンルタグの頻度一覧。
pub async fn get_genres(
    State(state): State<ApiState>,
) -> Result<Json<Vec<GenreTagCount>>, ApiError> {
    let db = state.db()?;
    Ok(Json(db.get_all_genre_tags()?))
}

/// `GET /api/tags` — first-class Tags の頻度一覧 (Genre とは独立)。
pub async fn get_tags(State(state): State<ApiState>) -> Result<Json<Vec<TagCount>>, ApiError> {
    let db = state.db()?;
    Ok(Json(db.list_all_tags()?))
}

/// `GET /api/tracks/{trackId}/tags` — 1 曲に付いている first-class Tags。
pub async fn get_track_tags(
    State(state): State<ApiState>,
    Path(track_id): Path<i64>,
) -> Result<Json<Vec<Tag>>, ApiError> {
    let db = state.db()?;
    Ok(Json(db.get_track_tags(track_id)?))
}

/// `GET /api/albums` — distinct なアルバム一覧 (album 名昇順)。
pub async fn get_albums(State(state): State<ApiState>) -> Result<Json<Vec<AlbumInfo>>, ApiError> {
    Ok(Json(state.db()?.get_albums_legacy()?))
}

/// `GET /api/artists` のクエリパラメータ。
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtistsQuery {
    /// "artist" (既定) または "albumArtist"。表示名のフォールバック優先順を切り替える。
    pub grouping: Option<String>,
}

/// `GET /api/artists?grouping=artist|albumArtist` — distinct な表示アーティスト一覧
/// (表示名 NOCASE 昇順)。grouping 省略時は "artist"。
pub async fn get_artists(
    State(state): State<ApiState>,
    Query(q): Query<ArtistsQuery>,
) -> Result<Json<Vec<ArtistInfo>>, ApiError> {
    let by_album_artist = q.grouping.as_deref() == Some("albumArtist");
    Ok(Json(state.db()?.get_artists_legacy(by_album_artist)?))
}

/// `GET /api/playlists` — 全プレイリスト。
pub async fn list_playlists(
    State(state): State<ApiState>,
) -> Result<Json<Vec<Playlist>>, ApiError> {
    let db = state.db()?;
    let mut playlists = db.get_playlists()?;
    apply_smart_track_counts(&db, &mut playlists)?;
    Ok(Json(playlists))
}

/// スマートプレイリストの `trackCount` をライブ評価の件数で上書きする (#B4)。
/// `get_playlists` の件数は `playlist_tracks` の静的行数なので、スマートは常に 0 になり、
/// モバイルの一覧で「0 曲」表示・非表示になっていた。評価は 1 パス (全曲・解析は一度だけ読む)
/// で行い、スマートが 1 件も無ければ全曲は読まない (resolver は全曲読み込みを遅延する)。
fn apply_smart_track_counts(
    db: &crate::db::Database,
    playlists: &mut [Playlist],
) -> Result<(), ApiError> {
    let mut resolver = db.playlist_resolver()?;
    for p in playlists.iter_mut() {
        if resolver.is_smart(p.playlist_id) {
            p.track_count = resolver.track_ids(p.playlist_id)?.len() as i64;
        }
    }
    Ok(())
}

/// `GET /api/playlists/{playlistId}` — プレイリスト単体のメタ + スマート条件。
/// `smartCriteria` はスマートプレイリストのときだけ非 null (アプリで作成したもの、または
/// iTunes XML の Smart Criteria を変換できたもの)。
pub async fn get_playlist(
    State(state): State<ApiState>,
    Path(playlist_id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    let db = state.db()?;
    let mut pl = match db.get_playlist(playlist_id)? {
        Some(p) => p,
        None => return Err(ApiError::not_found("playlist not found")),
    };
    // 一覧と同じくスマートはライブ評価の件数にする。
    apply_smart_track_counts(&db, std::slice::from_mut(&mut pl))?;
    let criteria = db.get_smart_criteria(playlist_id)?;
    let mut val = serde_json::to_value(&pl)
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    val["smartCriteria"] = serde_json::to_value(&criteria)
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(val))
}

/// `GET /api/playlists/:playlistId/tracks` のクエリ。
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaylistTracksQuery {
    pub limit: Option<i64>,
    pub offset: Option<i64>,
    pub sort: Option<String>,
    pub order: Option<String>,
}

/// `GET /api/playlists/:playlistId/tracks` — プレイリスト内の曲。スマートプレイリストは
/// ライブ評価の結果 (federation の取り寄せ・モバイルもこの曲目を受け取る)。
pub async fn playlist_tracks(
    State(state): State<ApiState>,
    Path(playlist_id): Path<i64>,
    headers: axum::http::HeaderMap,
    Query(q): Query<PlaylistTracksQuery>,
    Query(bq): Query<EffectiveBpmQuery>,
) -> Result<Json<Vec<Track>>, ApiError> {
    let db = state.db()?;
    // get_playlist_tracks の limit/offset は i64 直値。未指定はコマンド層の既定 (500/0) に合わせる。
    let mut tracks = db.get_playlist_tracks(
        playlist_id,
        q.limit.unwrap_or(500),
        q.offset.unwrap_or(0),
        q.sort.as_deref(),
        q.order.as_deref(),
    )?;
    // 実効 BPM にそろえる (D3)。同期の取り寄せは effectiveBpm=false でタグ値を受け取る。
    apply_effective_bpm(&db, &state, &headers, &bq, &mut tracks)?;
    Ok(Json(tracks))
}

/// federation 転送前のプレイリスト容量見積もり。
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaylistSizeEstimate {
    pub track_count: usize,
    pub total_bytes: u64,
    pub missing_files: usize,
}

/// `GET /api/playlists/:playlistId/size-estimate` — 所属曲の実ファイル容量を合計する。
pub async fn playlist_size_estimate(
    State(state): State<ApiState>,
    Path(playlist_id): Path<i64>,
) -> Result<Json<PlaylistSizeEstimate>, ApiError> {
    let db = state.db()?;
    if db.get_playlist(playlist_id)?.is_none() {
        return Err(ApiError::not_found("playlist not found"));
    }
    let tracks = db.get_playlist_tracks(playlist_id, ALL_ROWS, 0, None, None)?;
    let mut total_bytes = 0;
    let mut missing_files = 0;
    for track in &tracks {
        let metadata = track
            .location_path
            .as_deref()
            .filter(|path| !path.is_empty())
            .map(std::fs::metadata);
        match metadata {
            Some(Ok(metadata)) => total_bytes += metadata.len(),
            Some(Err(_)) | None => missing_files += 1,
        }
    }
    Ok(Json(PlaylistSizeEstimate {
        track_count: tracks.len(),
        total_bytes,
        missing_files,
    }))
}

// ===== 書き込み =====

/// `POST /api/playlists` のボディ。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatePlaylistBody {
    pub name: String,
    pub parent_persistent_id: Option<String>,
    pub is_folder: Option<bool>,
    pub persistent_id: Option<String>,
}

fn valid_playlist_persistent_id(persistent_id: &str) -> bool {
    persistent_id.len() == 16
        && persistent_id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'A'..=b'F').contains(&byte))
}

/// `POST /api/playlists` — 新規は 201、指定 PID が既存なら 200 + Playlist。
pub async fn create_playlist(
    State(state): State<ApiState>,
    ExtractJson(body): ExtractJson<CreatePlaylistBody>,
) -> Result<(StatusCode, Json<Playlist>), ApiError> {
    let db = state.db()?;
    let (playlist, created) = match body.persistent_id.as_deref() {
        Some(persistent_id) => {
            if !valid_playlist_persistent_id(persistent_id) {
                return Err(ApiError::new(
                    StatusCode::BAD_REQUEST,
                    "persistentId は16桁の大文字16進数で指定してください",
                ));
            }
            db.create_playlist_with_persistent_id(
                &body.name,
                body.parent_persistent_id.as_deref(),
                body.is_folder.unwrap_or(false),
                persistent_id,
            )?
        }
        None => (
            db.create_playlist(
                &body.name,
                body.parent_persistent_id.as_deref(),
                body.is_folder.unwrap_or(false),
            )?,
            true,
        ),
    };
    if created {
        let mut journal = crate::library::activity::Journal::new(crate::library::activity::Source::Api, None);
        journal.created_playlist(&db, &playlist);
        state.record_activity(&db, journal);
        // 作成成功を WebView へ通知 (起動中アプリの UI に即時反映させる)。
        state.notify_library_changed(Some(playlist.playlist_id));
    }
    Ok((
        if created {
            StatusCode::CREATED
        } else {
            StatusCode::OK
        },
        Json(playlist),
    ))
}

/// `PATCH /api/playlists/:playlistId` のボディ。将来の拡張を見越して全項目任意。
#[derive(Debug, Deserialize)]
pub struct PatchPlaylistBody {
    pub name: Option<String>,
}

/// `PATCH /api/playlists/:playlistId` — 指定されたプレイリスト名を変更 → 204。
pub async fn patch_playlist(
    State(state): State<ApiState>,
    Path(playlist_id): Path<i64>,
    ExtractJson(body): ExtractJson<PatchPlaylistBody>,
) -> Result<StatusCode, ApiError> {
    let db = state.db()?;
    if db.get_playlist(playlist_id)?.is_none() {
        return Err(ApiError::not_found("playlist not found"));
    }
    if let Some(name) = body.name {
        let mut journal = crate::library::activity::Journal::new(crate::library::activity::Source::Api, None);
        journal.rename_playlist(&db, playlist_id, &name)?;
        state.record_activity(&db, journal);
        state.notify_library_changed(Some(playlist_id));
    }
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /api/playlists/:playlistId` — プレイリストを削除 → 204。
pub async fn delete_playlist(
    State(state): State<ApiState>,
    Path(playlist_id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    let db = state.db()?;
    if db.get_playlist(playlist_id)?.is_none() {
        return Err(ApiError::not_found("playlist not found"));
    }
    let mut journal = crate::library::activity::Journal::new(crate::library::activity::Source::Api, None);
    journal.delete_playlist(&db, playlist_id, false)?;
    state.record_activity(&db, journal);
    state.notify_library_changed(Some(playlist_id));
    Ok(StatusCode::NO_CONTENT)
}

// 曲目の編集は GUI と共通の `library::playlists` を通す。スマートプレイリストは 409
// (曲目は条件のライブ評価で決まり、`playlist_tracks` に書いても無視されるため黙って成功させない)。
// エラーの HTTP ステータスへの写像は `api/error.rs`。

/// `POST /api/playlists/:playlistId/tracks` — 曲を追加 → { added: n }。
/// 負の trackId (ライブラリ外の一時再生曲) は追加せず、n にも数えない。
pub async fn add_tracks(
    State(state): State<ApiState>,
    Path(playlist_id): Path<i64>,
    ExtractJson(body): ExtractJson<ByIdsBody>,
) -> Result<Json<Value>, ApiError> {
    let db = state.db()?;
    let mut journal = crate::library::activity::Journal::new(crate::library::activity::Source::Api, None);
    let added = journal.playlist_tracks(&db, playlist_id, || {
        crate::library::playlists::add_tracks(&db, playlist_id, &body.track_ids)
    })?;
    state.record_activity(&db, journal);
    // 追加成功を WebView へ通知 (起動中アプリの UI に即時反映させる)。
    state.notify_library_changed(Some(playlist_id));
    Ok(Json(json!({ "added": added })))
}

/// `DELETE /api/playlists/:playlistId/tracks/:trackId` — 曲を 1 件外す → 204。
pub async fn remove_track(
    State(state): State<ApiState>,
    Path((playlist_id, track_id)): Path<(i64, i64)>,
) -> Result<StatusCode, ApiError> {
    let db = state.db()?;
    let mut journal = crate::library::activity::Journal::new(crate::library::activity::Source::Api, None);
    journal.playlist_tracks(&db, playlist_id, || {
        crate::library::playlists::remove_track(&db, playlist_id, track_id)
    })?;
    state.record_activity(&db, journal);
    // 削除成功を WebView へ通知 (起動中アプリの UI に即時反映させる)。
    state.notify_library_changed(Some(playlist_id));
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT /api/playlists/:playlistId/tracks` — 所属曲を入力順どおりに全置換 → 204。
/// 不正な trackId が 1 件でもあれば 400 とし、既存の所属・順序は変更しない。
pub async fn replace_playlist_tracks(
    State(state): State<ApiState>,
    Path(playlist_id): Path<i64>,
    ExtractJson(body): ExtractJson<ByIdsBody>,
) -> Result<StatusCode, ApiError> {
    let db = state.db()?;
    let mut journal = crate::library::activity::Journal::new(crate::library::activity::Source::Api, None);
    journal.playlist_tracks(&db, playlist_id, || {
        crate::library::playlists::replace_tracks(&db, playlist_id, &body.track_ids)
    })?;
    state.record_activity(&db, journal);
    state.notify_library_changed(Some(playlist_id));
    Ok(StatusCode::NO_CONTENT)
}

// ===== 曲メタデータ書き込み =====

/// `POST /api/tracks/genre-tags/{add,remove}` のボディ。
/// genre を空白区切りタグ集合として扱い、複数曲に対し 1 つのタグを一括追記/除去する。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GenreTagBody {
    pub track_ids: Vec<i64>,
    pub tag: String,
}

/// `POST /api/tracks/genre-tags/{add,remove}` の共通処理。GUI と同じ
/// [`crate::library::genre::edit_genre_tags`] を呼び、`{ "updated": n, "fileWriteFailed": m }` を返す。
/// `updated` は genre が実際に変わった曲数 (既に付いていた / もともと無かった曲、存在しない
/// trackId は数えない)。空タグは 400。DB を更新できなかった曲も数えない (エラーにはしない)。
fn edit_genre_tags(
    state: &ApiState,
    body: &GenreTagBody,
    op: GenreTagOp,
) -> Result<Json<Value>, ApiError> {
    let db = state.db()?;
    let tag = [body.tag.as_str()];
    let (add, remove): (&[&str], &[&str]) = match op {
        GenreTagOp::Add => (&tag, &[]),
        GenreTagOp::Remove => (&[], &tag),
    };
    let mut journal = crate::library::activity::Journal::new(crate::library::activity::Source::Api, None);
    let outcome = journal
        .edit_genre_tags(&db, &body.track_ids, add, remove)
        .map_err(|e| ApiError::new(StatusCode::BAD_REQUEST, e.to_string()))?;
    state.record_activity(&db, journal);
    if outcome.updated > 0 {
        state.notify_library_changed(None);
    }
    Ok(Json(json!({
        "updated": outcome.updated,
        "fileWriteFailed": outcome.file_write_failed,
    })))
}

/// どちらのエンドポイントか (ハンドラ内だけで使う)。
#[derive(Clone, Copy)]
enum GenreTagOp {
    Add,
    Remove,
}

/// `POST /api/tracks/genre-tags/add` — 指定タグを各曲の genre 末尾に一括追記 (重複回避)。
/// DB 更新後、その曲の genre のみを実ファイルにも書き戻す (他タグは保持)。空タグは 400。
/// 返り値 `{ "updated": n, "fileWriteFailed": m }`。
pub async fn add_genre_tags(
    State(state): State<ApiState>,
    ExtractJson(body): ExtractJson<GenreTagBody>,
) -> Result<Json<Value>, ApiError> {
    edit_genre_tags(&state, &body, GenreTagOp::Add)
}

/// `POST /api/tracks/genre-tags/remove` — 指定タグを各曲の genre から一括除去。
/// `add_genre_tags` と対称 (除去後の genre をファイルへ反映、空なら空文字)。空タグは 400。
pub async fn remove_genre_tags(
    State(state): State<ApiState>,
    ExtractJson(body): ExtractJson<GenreTagBody>,
) -> Result<Json<Value>, ApiError> {
    edit_genre_tags(&state, &body, GenreTagOp::Remove)
}

/// `POST /api/tracks/tags/{add,remove}` のボディ。first-class Tags (ファイル書き戻しなし)。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackTagBody {
    pub track_ids: Vec<i64>,
    pub tag: String,
}

/// `POST /api/tracks/tags/add` — first-class Tag を複数曲に付与 (`mood:dreamy` / free は `bridge`)。
/// Genre とは独立。DB のみ (ファイルへの書き戻しはしない)。空タグは 400。
pub async fn add_track_tags(
    State(state): State<ApiState>,
    ExtractJson(body): ExtractJson<TrackTagBody>,
) -> Result<Json<Value>, ApiError> {
    let tag = body.tag.trim();
    if tag.is_empty() {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "tag is empty"));
    }
    let db = state.db()?;
    let mut journal = crate::library::activity::Journal::new(crate::library::activity::Source::Api, None);
    let updated = journal.add_tag(&db, &body.track_ids, tag)?;
    state.record_activity(&db, journal);
    if updated > 0 {
        state.notify_library_changed(None);
    }
    Ok(Json(json!({ "updated": updated })))
}

/// `POST /api/tracks/tags/remove` — first-class Tag を複数曲から除去。
pub async fn remove_track_tags(
    State(state): State<ApiState>,
    ExtractJson(body): ExtractJson<TrackTagBody>,
) -> Result<Json<Value>, ApiError> {
    let tag = body.tag.trim();
    if tag.is_empty() {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "tag is empty"));
    }
    let db = state.db()?;
    let mut journal = crate::library::activity::Journal::new(crate::library::activity::Source::Api, None);
    let updated = journal.remove_tag(&db, &body.track_ids, tag)?;
    state.record_activity(&db, journal);
    if updated > 0 {
        state.notify_library_changed(None);
    }
    Ok(Json(json!({ "updated": updated })))
}

// ===== ストリーミング / アートワーク =====

/// `GET /api/tracks/{trackId}/artwork` のクエリ (すべて任意)。
/// `size`/`format` のどちらかが指定されると、サーバー側でリサイズ + 再エンコードする。
/// どちらも無ければ後方互換で原本をそのまま返す。
#[derive(Debug, Default, Deserialize)]
pub struct ArtworkQuery {
    /// 最大辺 (px)。アスペクト比は維持。format 指定で size 省略時は 512。
    pub size: Option<u32>,
    /// 出力フォーマット。"webp" (既定) または "jpeg"。
    pub format: Option<String>,
}

/// `GET /api/tracks/{trackId}/artwork` — 曲の埋め込みアートワークを配信する。
/// - クエリ無し: 原本 (bytes, mime) をそのまま返す (後方互換)。
/// - `size`/`format` 指定: デコード → アスペクト比維持で最大辺 ≤ size に縮小 →
///   指定フォーマット (webp ロスレス / jpeg q82) で再エンコードして返す。
///   デコード/エンコード失敗時は原本にフォールバックする (落とさない)。
/// いずれも `Cache-Control: max-age=86400`。アートワーク無し / 取得失敗は 404。
pub async fn stream_artwork(
    State(state): State<ApiState>,
    Path(track_id): Path<i64>,
    Query(q): Query<ArtworkQuery>,
) -> Result<Response, ApiError> {
    let db = state.db()?;
    let track = db
        .get_track_by_track_id(track_id)?
        .ok_or_else(|| ApiError::not_found("track not found"))?;

    let path_str = track.location_path.as_deref().unwrap_or("");
    if path_str.is_empty() {
        return Err(ApiError::not_found("no file path for this track"));
    }

    let (bytes, mime) = match crate::artwork::extract_picture(path_str) {
        Some(v) => v,
        None => return Err(ApiError::not_found("artwork not found")),
    };

    // クエリ未指定なら従来どおり原本を返す。
    if q.size.is_none() && q.format.is_none() {
        return Ok(artwork_response(bytes, &mime));
    }

    // リサイズ + 再エンコード。失敗時は原本へフォールバックする。
    match resize_artwork(&bytes, q.size, q.format.as_deref()) {
        Some((out, out_mime)) => Ok(artwork_response(out, out_mime)),
        None => Ok(artwork_response(bytes, &mime)),
    }
}

/// アートワークのレスポンスを組み立てる (content-type + 1 日キャッシュ)。
fn artwork_response(bytes: Vec<u8>, mime: &str) -> Response {
    use axum::response::IntoResponse;
    (
        [
            ("content-type", mime.to_string()),
            ("cache-control", "max-age=86400".to_string()),
        ],
        bytes,
    )
        .into_response()
}

/// `PUT /api/tracks/{trackId}/artwork` — 曲の埋め込みアートワークを差し替える。
/// リクエストボディは画像バイナリそのもの (Content-Type: image/jpeg | image/png 等)。
/// URL は受け取らない (サーバーに外部 fetch 権限を持たせない最小権限方針)。
/// DB からファイルパスを引き、`set_picture` で既存カバー(front)を置換して実ファイルの
/// タグに書き戻す。空ボディ=400、対象/パス無し=404、書き込み失敗=500、成功=204。
/// 任意で `If-Match: <persistentId>` を付けると、対象曲の persistentId と一致しない場合は
/// ファイルに触れずに 409 を返す (trackId の取り違え防止。`patch_track` と同じ)。
pub async fn set_track_artwork(
    State(state): State<ApiState>,
    Path(track_id): Path<i64>,
    headers: axum::http::HeaderMap,
    body: axum::body::Bytes,
) -> Result<StatusCode, ApiError> {
    if body.is_empty() {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "empty request body"));
    }
    let if_match = if_match_header(&headers)?;
    // DB の読み出しとタグの書き込みはブロッキング用スレッドで行う。
    let st = state.clone();
    super::run_blocking(move || {
        let db = st.db()?;
        let track = db
            .get_track_by_track_id(track_id)?
            .ok_or_else(|| ApiError::not_found("track not found"))?;
        check_track_preconditions(&track, if_match.as_deref(), None)?;
        let path_str = track.location_path.as_deref().unwrap_or("");
        if path_str.is_empty() {
            return Err(ApiError::not_found("no file path for this track"));
        }
        crate::artwork::set_picture(path_str, body.to_vec())
            .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e))?;
        let _ = db.record_file_size_after_write(track_id, path_str);
        let mut journal = crate::library::activity::Journal::new(crate::library::activity::Source::Api, None);
        journal.artwork_changed(&db, &[track_id], false);
        st.record_activity(&db, journal);
        Ok(())
    })
    .await?;
    state.notify_artwork_changed();
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /api/tracks/{trackId}/artwork` — 曲の埋め込みカバーを削除する。
/// DB からファイルパスを引き、`remove_cover` で既存カバー(front)を削除して実ファイルの
/// タグに書き戻す。対象/パス無し=404、削除失敗=500、成功=204。
/// `If-Match: <persistentId>` が一致しなければ 409 (`set_track_artwork` と同じ)。
pub async fn delete_track_artwork(
    State(state): State<ApiState>,
    Path(track_id): Path<i64>,
    headers: axum::http::HeaderMap,
) -> Result<StatusCode, ApiError> {
    let if_match = if_match_header(&headers)?;
    // DB の読み出しとタグの書き込みはブロッキング用スレッドで行う。
    let st = state.clone();
    super::run_blocking(move || {
        let db = st.db()?;
        let track = db
            .get_track_by_track_id(track_id)?
            .ok_or_else(|| ApiError::not_found("track not found"))?;
        check_track_preconditions(&track, if_match.as_deref(), None)?;
        let path_str = track.location_path.as_deref().unwrap_or("");
        if path_str.is_empty() {
            return Err(ApiError::not_found("no file path for this track"));
        }
        crate::artwork::remove_cover(path_str)
            .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e))?;
        let _ = db.record_file_size_after_write(track_id, path_str);
        let mut journal = crate::library::activity::Journal::new(crate::library::activity::Source::Api, None);
        journal.artwork_changed(&db, &[track_id], true);
        st.record_activity(&db, journal);
        Ok(())
    })
    .await?;
    state.notify_artwork_changed();
    Ok(StatusCode::NO_CONTENT)
}

/// 原本バイトをデコードし、アスペクト比維持で最大辺 ≤ size に縮小して再エンコードする。
/// format 既定は webp (ロスレス, pure Rust)、"jpeg" 指定で JPEG (品質 82)。
/// size 既定は 512。デコード/エンコードに失敗したら `None` (呼び出し側で原本へフォールバック)。
/// 縮小 + エンコードの実処理はデスクトップの `artwork://` と共有 (`crate::artwork::resize_encode`)。
fn resize_artwork(
    bytes: &[u8],
    size: Option<u32>,
    format: Option<&str>,
) -> Option<(Vec<u8>, &'static str)> {
    use crate::artwork::ThumbFormat;

    // 要求サイズは安全上限 (2048) でクランプ。loopback は無認証で叩けるため、
    // ?size=50000 のような巨大値で thumbnail が width*height*4 バイトを確保して
    // OOM/abort するのを防ぐ。元画像より大きい指定では拡大しない (resize_encode 側)。
    let edge = size.unwrap_or(512).clamp(1, 2048);
    let fmt = if matches!(format, Some("jpeg") | Some("jpg")) {
        // JPEG は品質 82 で固定。
        ThumbFormat::Jpeg(82)
    } else {
        // 既定: webp (VP8L ロスレス)。
        ThumbFormat::WebpLossless
    };
    crate::artwork::resize_encode(bytes, edge, fmt)
}

/// ブラウザがネイティブ再生できる拡張子かどうかを判定する。
pub fn is_browser_native(ext: &str) -> bool {
    matches!(
        ext,
        "mp3"
            | "m4a"
            | "mp4"
            | "aac"
            | "m4b"
            | "ogg"
            | "oga"
            | "opus"
            | "flac"
            | "wav"
            | "weba"
            | "webm"
    )
}

/// モバイル端末 (iOS/Android のネイティブプレイヤー) がそのまま再生できる拡張子か。
/// ブラウザネイティブに加え、AIFF 系 / ALAC / CAF を端末側で直再生できる。
pub fn is_device_native(ext: &str) -> bool {
    is_browser_native(ext) || matches!(ext, "aiff" | "aif" | "aifc" | "alac" | "caf")
}

/// `GET|HEAD /api/cast/media/{ticket}` — Cast Receiver 向けの音源配信。
///
/// `auth_guard` はこのパスの GET/HEAD に限り LAN トークン検証を飛ばすので、
/// ここで Media Ticket の検証を **必ず** 行う。未知・期限切れ・失効のチケットは
/// 区別せず 404。原本を `ServeFile` で返し (Range/206/HEAD)、Content-Type は
/// Cast 用の許可リスト ([`crate::cast::cast_media_type`]) で明示する。
/// ログ・レスポンスにチケットやファイルパスは出さない。
pub async fn cast_media(
    State(state): State<ApiState>,
    Path(ticket): Path<String>,
    req: axum::extract::Request,
) -> Result<Response, ApiError> {
    let track_id = state
        .cast_tickets
        .validate(&ticket)
        .ok_or_else(|| ApiError::not_found("not found"))?;
    let db = state.db()?;
    let track = db
        .get_track_by_track_id(track_id)?
        .ok_or_else(|| ApiError::not_found("not found"))?;
    let path_str = track.location_path.as_deref().unwrap_or("");
    let path = FsPath::new(path_str);
    if path_str.is_empty() || !path.exists() {
        crate::logging::write_line(
            "error",
            &format!("cast media failed: file not found (track_id={track_id})"),
        );
        return Err(ApiError::not_found("not found"));
    }
    let content_type = crate::cast::cast_media_type(path)
        .map_err(|e| ApiError::new(StatusCode::UNSUPPORTED_MEDIA_TYPE, e.message))?;

    use tower::util::ServiceExt;
    let mut resp = tower_http::services::ServeFile::new(path)
        .oneshot(req)
        .await
        .map_err(|e| {
            crate::logging::write_line(
                "error",
                &format!("cast media failed: serve error (track_id={track_id}): {e}"),
            );
            ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "failed to serve file")
        })?
        .map(axum::body::Body::new);
    let headers = resp.headers_mut();
    headers.insert(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static(content_type),
    );
    headers.insert(
        axum::http::header::ACCESS_CONTROL_ALLOW_ORIGIN,
        axum::http::HeaderValue::from_static("*"),
    );
    headers.insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    Ok(resp)
}

/// `GET /api/tracks/{trackId}/stream` のクエリパラメータ (すべて任意, camelCase)。
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamQuery {
    /// "aac" を指定すると AAC へトランスコードして配信する。
    pub fmt: Option<String>,
    /// AAC ビットレート (kbps)。64..320 にクランプ。既定 192。
    pub br: Option<u32>,
    /// 端末ネイティブ判定で配信する (オフライン保存等。RN/モバイル向け)。
    /// `1`/`0` も受ける (旧モバイルは `native=1` を送っていた)。
    #[serde(default, deserialize_with = "lenient_opt_bool")]
    pub native: Option<bool>,
    /// 強制的に原本バイトを配信する (トランスコードしない)。`1`/`0` も受ける。
    #[serde(default, deserialize_with = "lenient_opt_bool")]
    pub original: Option<bool>,
}

/// ストリーム配信モード。原本配信か、指定ビットレートの AAC トランスコードか。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamMode {
    /// 原本バイトをそのまま配信 (ServeFile)。
    Original,
    /// AAC へトランスコード (引数はビットレート kbps)。
    Aac(u32),
}

/// クエリパラメータと拡張子から配信モードを純粋に決定する (テスト可能)。
/// 優先順位:
/// 1. fmt=aac        → 常に AAC (br を 64..320 にクランプ、既定 192)。
/// 2. original=true  → 原本配信 (拡張子問わず)。
/// 3. native=true    → 端末ネイティブなら原本、そうでなければ AAC(192)。
/// 4. 既定 (ブラウザ) → ブラウザネイティブなら原本、そうでなければ AAC(192)。
pub fn decide_stream_mode(
    ext: &str,
    fmt: Option<&str>,
    br: Option<u32>,
    native: bool,
    original: bool,
) -> StreamMode {
    if fmt == Some("aac") {
        return StreamMode::Aac(br.unwrap_or(192).clamp(64, 320));
    }
    if original {
        return StreamMode::Original;
    }
    if native {
        return if is_device_native(ext) {
            StreamMode::Original
        } else {
            StreamMode::Aac(192)
        };
    }
    if is_browser_native(ext) {
        StreamMode::Original
    } else {
        StreamMode::Aac(192)
    }
}

/// ffmpeg で音声ファイルを AAC (ADTS) へトランスコードし、stdout を逐次ストリーミング
/// 配信するボディを組み立てる。
///
/// 旧実装は出力を Vec へ全部読み込んでから 200 を返していたため、長尺だと「最初の 1
/// バイトが返るまでの無音時間」が長く、モバイルの `File.downloadFileAsync` が read
/// timeout で失敗していた (サーバーログには失敗が残らない=完走している、#課題2)。
///
/// 本実装は先頭チャンク (最大 16KB) だけ同期的に read し、即座にレスポンスを返し始める。
/// 残りは `ReaderStream` で chunked のまま流す。
/// 失敗判定は「先頭チャンクが即 EOF (n==0) かつ ffmpeg が非ゼロ/失敗」のときだけ行い、
/// 従来どおり 502 を返す (#67 のフェイルファストを維持)。spawn 不可は 500。
async fn transcode_aac_stream(
    ffmpeg_path: &std::path::Path,
    path_str: &str,
    br_kbps: u32,
    track_id: i64,
    ext: &str,
) -> Result<axum::body::Body, ApiError> {
    use futures_util::StreamExt;
    use tokio::io::AsyncReadExt;

    let bitrate = format!("{br_kbps}k");
    let mut cmd = tokio::process::Command::new(ffmpeg_path);
    cmd.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-i",
        path_str,
        "-vn",
        "-c:a",
        "aac",
        "-b:a",
        &bitrate,
        "-f",
        "adts",
        "-",
    ])
    .stdout(std::process::Stdio::piped())
    .stderr(std::process::Stdio::null());
    // Windows でコンソール窓を出さない (課題1)。
    crate::proc::no_window_tokio(&mut cmd);

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            crate::logging::write_line(
                "error",
                &format!(
                    "stream failed: ffmpeg spawn error (track_id={track_id}, path={path_str}, ext={ext}): {e}"
                ),
            );
            return Err(ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                e.to_string(),
            ));
        }
    };

    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "no stdout from ffmpeg"))?;

    // 先頭チャンクを read してフェイルファスト判定に使う。
    let mut first = [0u8; 16 * 1024];
    let n = match stdout.read(&mut first).await {
        Ok(n) => n,
        Err(e) => {
            crate::logging::write_line(
                "error",
                &format!(
                    "stream failed: reading ffmpeg output (track_id={track_id}, path={path_str}, ext={ext}): {e}"
                ),
            );
            return Err(ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                e.to_string(),
            ));
        }
    };

    // 即 EOF (出力 0 バイト) はトランスコード失敗の可能性が高い。exit code を確認し、
    // 非ゼロ/失敗なら従来どおり 502 を返す (#67)。
    if n == 0 {
        let status = child.wait().await;
        let exit_ok = matches!(&status, Ok(s) if s.success());
        if !exit_ok {
            let code = match &status {
                Ok(s) => s
                    .code()
                    .map(|c| c.to_string())
                    .unwrap_or_else(|| "signal".to_string()),
                Err(e) => format!("wait error: {e}"),
            };
            crate::logging::write_line(
                "error",
                &format!(
                    "stream failed: ffmpeg transcode failed (track_id={track_id}, path={path_str}, ext={ext}, exit={code}, bytes=0)"
                ),
            );
            return Err(ApiError::new(StatusCode::BAD_GATEWAY, "transcode failed"));
        }
        // 0 バイトかつ exit 0 という稀なケースは空の成功として扱う (空ボディ 200)。
        return Ok(axum::body::Body::empty());
    }

    // 先頭チャンク → 残り stdout の順で流すストリームを組む。
    let head = futures_util::stream::once(async move {
        Ok::<bytes::Bytes, std::io::Error>(bytes::Bytes::copy_from_slice(&first[..n]))
    });
    let tail = tokio_util::io::ReaderStream::new(stdout);
    let stream = head.chain(tail);

    // child をストリーム存続中も生かす。所有権を spawn タスクへ移して wait() し、
    // 非ゼロ終了をログする (zombie 化を避ける)。クライアント切断時は ffmpeg が
    // broken pipe で自然終了する。
    let log_ctx = format!("track_id={track_id}, path={path_str}, ext={ext}");
    tokio::spawn(async move {
        match child.wait().await {
            Ok(s) if s.success() => {}
            Ok(s) => {
                let code = s
                    .code()
                    .map(|c| c.to_string())
                    .unwrap_or_else(|| "signal".to_string());
                crate::logging::write_line(
                    "error",
                    &format!("stream failed: ffmpeg transcode failed ({log_ctx}, exit={code})"),
                );
            }
            Err(e) => {
                crate::logging::write_line(
                    "error",
                    &format!("stream failed: ffmpeg wait error ({log_ctx}): {e}"),
                );
            }
        }
    });

    Ok(axum::body::Body::from_stream(stream))
}

/// `GET /api/tracks/{trackId}/stream` — 音声ファイルをストリーミング配信する。
/// クエリパラメータ (fmt/br/native/original) で配信モードを切り替える。
/// パラメータが無い既定動作は従来どおり (ブラウザネイティブは原本、それ以外は AAC192)。
pub async fn stream_track(
    State(state): State<ApiState>,
    Path(track_id): Path<i64>,
    Query(q): Query<StreamQuery>,
    req: axum::extract::Request,
) -> Result<Response, ApiError> {
    let db = state.db()?;
    let track = db
        .get_track_by_track_id(track_id)?
        .ok_or_else(|| ApiError::not_found("track not found"))?;

    let path_str = track.location_path.as_deref().unwrap_or("");
    if path_str.is_empty() {
        // 再生ストリーム失敗を crateforge.log に残す (#67)。デスクトップ再生と同じ機構。
        crate::logging::write_line(
            "error",
            &format!("stream failed: no file path (track_id={track_id})"),
        );
        return Err(ApiError::not_found("no file path for this track"));
    }
    if !std::path::Path::new(path_str).exists() {
        crate::logging::write_line(
            "error",
            &format!("stream failed: file not found (track_id={track_id}, path={path_str})"),
        );
        return Err(ApiError::not_found("audio file not found on disk"));
    }

    let ext = std::path::Path::new(path_str)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();

    let mode = decide_stream_mode(
        &ext,
        q.fmt.as_deref(),
        q.br,
        q.native.unwrap_or(false),
        q.original.unwrap_or(false),
    );

    match mode {
        StreamMode::Original => {
            // 原本配信: tower-http ServeFile で Range リクエストも処理する。
            use tower::util::ServiceExt;
            use tower_http::services::ServeFile;

            let service = ServeFile::new(path_str);
            let result = service.oneshot(req).await;
            match result {
                Ok(resp) => Ok(resp.map(axum::body::Body::new).into_response()),
                Err(e) => {
                    crate::logging::write_line(
                        "error",
                        &format!(
                            "stream failed: serve file error (track_id={track_id}, path={path_str}, ext={ext}): {e}"
                        ),
                    );
                    Err(ApiError::new(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "failed to serve file",
                    ))
                }
            }
        }
        StreamMode::Aac(br_kbps) => {
            // AAC へトランスコードしてバッファリング配信する。
            // ffmpeg の探索はディレクトリだけで済むので AppHandle は要らない (#88)。
            let ffmpeg_path = match crate::ffmpeg::resolve_ctx(&state.ctx).map(|(p, _)| p) {
                Some(p) => p,
                None => {
                    crate::logging::write_line(
                        "error",
                        &format!(
                            "stream failed: ffmpeg not found for transcode (track_id={track_id}, path={path_str}, ext={ext})"
                        ),
                    );
                    return Err(ApiError::new(
                        StatusCode::SERVICE_UNAVAILABLE,
                        "ffmpeg not found",
                    ));
                }
            };

            // 逐次ストリーミング配信: ffmpeg の stdout を即座に流す (バッファ廃止、課題2)。
            // Content-Length は付けず chunked で返す。
            let body =
                transcode_aac_stream(&ffmpeg_path, path_str, br_kbps, track_id, &ext).await?;

            Ok(axum::response::Response::builder()
                .header("content-type", "audio/aac")
                .body(body)
                .unwrap()
                .into_response())
        }
    }
}

// ===== リモートコントロール =====

/// リモート再生に使う AppHandle。デスクトップのサービスが無い (ヘッドレス) ときは 503
/// ([`ApiState::desktop`])。リモート再生は再生エンジン・Cast・キュー操作の Tauri コマンドを
/// そのまま呼ぶので、ここだけは AppHandle に依存したままにしている。
fn remote_app(state: &ApiState) -> Result<&tauri::AppHandle, ApiError> {
    state.desktop().map(|d| &d.app)
}

/// 再生操作の振り分け先。Cast 中は Cast 端末へ作用する。
fn remote_coordinator(app: &tauri::AppHandle) -> crate::playback_target::PlaybackCoordinator {
    app.state::<crate::playback_target::PlaybackCoordinator>()
        .inner()
        .clone()
}

/// 再生操作の失敗を HTTP エラーへ。Cast の接続断・LAN 無効などは 409 (状態の問題)。
fn play_error(e: crate::playback_target::PlayError) -> ApiError {
    match e {
        crate::playback_target::PlayError::Local(m) => {
            ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, m)
        }
        crate::playback_target::PlayError::Cast(e) => {
            ApiError::new(StatusCode::CONFLICT, e.to_string())
        }
    }
}

/// track_id で曲を再生するヘルパ (remote_play / remote_prev から呼ぶ)。
/// `preview` は試聴 (preview) モードで再生するか。曲を指定して再生する操作は常に通常再生 (false)、
/// 「前の曲」だけはデスクトップの ⏮ と同じく今のモードを保つ。
async fn play_by_id_for_remote(
    state: &ApiState,
    app: &tauri::AppHandle,
    track_id: i64,
    preview: bool,
) -> Result<(), ApiError> {
    // ライブラリ外の一時再生曲 (デスクトップで「このアプリで開く」した曲) は DB に無い。
    // キュー上の前後移動で当たることがあるので、DB 照合を飛ばして Coordinator に任せる。
    if crate::transient::is_transient_id(track_id) {
        return remote_coordinator(app)
            .play_track(track_id, preview)
            .await
            .map_err(play_error);
    }
    let track = state
        .db()?
        .get_track_by_track_id(track_id)?
        // リモート操作の失敗はモバイルにそのまま表示されうるので日本語にする (E9)。
        .ok_or_else(|| ApiError::not_found("曲が見つかりません"))?;
    if track.location_path.as_deref().unwrap_or("").is_empty() {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "この曲にはファイルの場所がありません",
        ));
    }
    remote_coordinator(app)
        .play_track(track_id, preview)
        .await
        .map_err(play_error)
}

/// `GET /api/remote/queue` — 現在の再生キューを返す。
/// `trackIds` は `ordered_track_ids()` の順序 (シャッフル込みの再生順)、
/// `currentIndex` は `order_pos()` (再生中ならその位置、無ければ null)。
pub async fn remote_get_queue(State(state): State<ApiState>) -> Result<Json<Value>, ApiError> {
    let app = remote_app(&state)?;
    let player = app.state::<std::sync::Mutex<crate::audio::AudioPlayer>>();
    let guard = player
        .lock()
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let track_ids = guard.ordered_track_ids();
    let current_index: Value = match guard.order_pos() {
        Some(pos) => Value::Number(serde_json::Number::from(pos as i64)),
        None => Value::Null,
    };
    Ok(Json(json!({
        "trackIds": track_ids,
        "currentIndex": current_index,
    })))
}

/// `GET /api/remote/state` — 有効な再生先 (Cast 中は Cast) の再生状態を返す。
/// `PlaybackState` のフィールド (isPlaying/currentTrackId/positionMs/durationMs) に加え、
/// Web UI が音量スライダー・shuffle/repeat トグルを初期反映できるよう
/// volume/shuffle/repeat も含める。`playbackTarget` / `connectionState` は後方互換の追加。
pub async fn remote_get_state(State(state): State<ApiState>) -> Result<Json<Value>, ApiError> {
    let coord = remote_coordinator(remote_app(&state)?);
    Ok(Json(remote_state_json(&coord.get_state(), &coord.status())))
}

/// `/api/remote/state` のボディを組み立てる。
fn remote_state_json(ps: &crate::models::PlaybackState, cast: &crate::cast::CastStatus) -> Value {
    json!({
        "isPlaying": ps.is_playing,
        "currentTrackId": ps.current_track_id,
        "positionMs": ps.position_ms,
        "durationMs": ps.duration_ms,
        "volume": ps.volume,
        "shuffle": ps.shuffle,
        "repeat": repeat_mode_str(ps.repeat),
        "playbackTarget": cast.target,
        "connectionState": cast.connection_state,
    })
}

/// `RepeatMode` を Web API の文字列表現 ("off"|"all"|"one") に変換する。
fn repeat_mode_str(mode: crate::audio::RepeatMode) -> &'static str {
    match mode {
        crate::audio::RepeatMode::Off => "off",
        crate::audio::RepeatMode::All => "all",
        crate::audio::RepeatMode::One => "one",
    }
}

/// `POST /api/remote/play` のボディ。
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemotePlayBody {
    pub track_id: i64,
}

/// `POST /api/remote/play` — 指定曲を再生する。
pub async fn remote_play(
    State(state): State<ApiState>,
    ExtractJson(body): ExtractJson<RemotePlayBody>,
) -> Result<StatusCode, ApiError> {
    let app = remote_app(&state)?;
    play_by_id_for_remote(&state, app, body.track_id, false).await?;
    app.state::<crate::analyzer::Analyzer>()
        .submit(vec![body.track_id], false);
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/remote/pause` — 一時停止する。
pub async fn remote_pause(State(state): State<ApiState>) -> Result<StatusCode, ApiError> {
    let app = remote_app(&state)?;
    remote_coordinator(app).pause().await.map_err(play_error)?;
    Ok(StatusCode::NO_CONTENT)
}

/// `remote_resume` の振る舞い。停止 (曲が読み込まれていない) 状態からの resume は、
/// AudioPlayer に sink が無く何も鳴らないため、キューの現在位置から再生し直す (#B3)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResumePlan {
    /// 一時停止中 (曲が読み込まれている): そのまま再開する。
    Resume,
    /// 停止中: キュー上の位置 (order index) の曲を頭から再生する。
    PlayQueueAt(usize),
    /// 停止中でキューも空: 何もしない (204)。
    Nothing,
}

/// 現在曲 (`current_track_id`)・キュー位置 (`order_pos`)・キュー長から resume の振る舞いを決める。
/// - 曲が読み込まれていれば (一時停止中/再生中) 通常の resume。
/// - 停止中ならキューの現在位置、位置が無ければ先頭から再生する。
/// - 位置がキュー長を超えている (キュー縮小後) 場合も先頭へ戻す。
pub(crate) fn plan_resume(
    current_track_id: Option<i64>,
    order_pos: Option<usize>,
    queue_len: usize,
) -> ResumePlan {
    if current_track_id.is_some() {
        return ResumePlan::Resume;
    }
    if queue_len == 0 {
        return ResumePlan::Nothing;
    }
    match order_pos {
        Some(pos) if pos < queue_len => ResumePlan::PlayQueueAt(pos),
        _ => ResumePlan::PlayQueueAt(0),
    }
}

/// キュー (再生順) の `order_index` にジャンプして再生する。Up Next の行タップと同じ
/// `commands::playback::play_queue_at` を使うので、キュー順・シャッフル順は保たれる。
/// 範囲外は 400 (ルート未実装の古いホストの 404 とクライアントが区別できるように)。
async fn play_queue_index_for_remote(
    app: &tauri::AppHandle,
    order_index: usize,
) -> Result<Option<i64>, ApiError> {
    let len = app
        .state::<std::sync::Mutex<crate::audio::AudioPlayer>>()
        .lock()
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ordered_track_ids()
        .len();
    if order_index >= len {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            format!("キューの範囲外です（位置 {order_index} / {len} 曲）"),
        ));
    }
    let tid = crate::commands::playback::play_queue_at(app.clone(), order_index)
        .await
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    if let Some(tid) = tid {
        app.state::<crate::analyzer::Analyzer>()
            .submit(vec![tid], false);
    }
    Ok(tid)
}

/// `POST /api/remote/resume` — 再生を再開する。
/// 停止後 (曲が読み込まれていない) は、キューの現在位置の曲から再生し直す。
pub async fn remote_resume(State(state): State<ApiState>) -> Result<StatusCode, ApiError> {
    let app = remote_app(&state)?;
    let coord = remote_coordinator(app);
    let current = coord.get_state().current_track_id;
    let (order_pos, queue_len) = {
        let player = app.state::<std::sync::Mutex<crate::audio::AudioPlayer>>();
        let guard = player
            .lock()
            .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        (guard.order_pos(), guard.ordered_track_ids().len())
    };
    match plan_resume(current, order_pos, queue_len) {
        ResumePlan::Resume => coord.resume().await.map_err(play_error)?,
        ResumePlan::PlayQueueAt(idx) => {
            play_queue_index_for_remote(app, idx).await?;
        }
        ResumePlan::Nothing => {}
    }
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/remote/play-at` のボディ。`index` は `GET /api/remote/queue` の
/// `trackIds` (再生順) に対する位置。
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemotePlayAtBody {
    pub index: usize,
}

/// `POST /api/remote/play-at` — キュー (再生順) の指定位置にジャンプして再生する。
/// キューの中身・順序は変えない (デスクトップの Up Next 行クリックと同じ)。
/// 応答は `{ "trackId": <再生した曲> }`。範囲外は 400。
pub async fn remote_play_at(
    State(state): State<ApiState>,
    ExtractJson(body): ExtractJson<RemotePlayAtBody>,
) -> Result<Json<Value>, ApiError> {
    let app = remote_app(&state)?;
    let tid = play_queue_index_for_remote(app, body.index).await?;
    Ok(Json(json!({ "trackId": tid })))
}

/// `POST /api/remote/stop` — 再生を停止する。
pub async fn remote_stop(State(state): State<ApiState>) -> Result<StatusCode, ApiError> {
    let app = remote_app(&state)?;
    remote_coordinator(app).stop().await.map_err(play_error)?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/remote/next` — キューの次の曲へ進む (末尾なら停止)。
pub async fn remote_next(State(state): State<ApiState>) -> Result<Json<Value>, ApiError> {
    let app = remote_app(&state)?;
    let tid = crate::commands::playback::next_track(app)
        .await
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(Json(json!({ "trackId": tid })))
}

/// `POST /api/remote/prev` — 「前の曲」。デスクトップの ⏮ と同じ 3 秒ルール
/// ([`crate::commands::playback::prev_target`]): 今の曲を 3 秒を超えて再生していれば
/// その曲を頭から再生し直し、そうでなければキューの前の曲へ戻る。
/// 返り値 `{ "trackId": 再生した曲 | null }` (前の曲が無ければ null)。
pub async fn remote_prev(State(state): State<ApiState>) -> Result<Json<Value>, ApiError> {
    let app = remote_app(&state)?;
    let prev_id = crate::commands::playback::prev_target(app)?;
    if let Some(tid) = prev_id {
        // デスクトップの ⏮ (play_prev) と同じく、試聴 (preview) 中ならそのモードのまま再生する。
        // (リモートからの頭出しで、デスクトップの試聴が黙って通常再生に切り替わらないように。)
        let preview = crate::commands::playback::preview_on(app);
        play_by_id_for_remote(&state, app, tid, preview).await?;
        Ok(Json(json!({ "trackId": tid })))
    } else {
        Ok(Json(json!({ "trackId": Value::Null })))
    }
}

/// `POST /api/remote/seek` のボディ。
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSeekBody {
    pub position_ms: u64,
}

/// `POST /api/remote/seek` — 指定位置にシークする。
pub async fn remote_seek(
    State(state): State<ApiState>,
    ExtractJson(body): ExtractJson<RemoteSeekBody>,
) -> Result<StatusCode, ApiError> {
    let app = remote_app(&state)?;
    remote_coordinator(app)
        .seek(body.position_ms)
        .await
        .map_err(play_error)?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/remote/set-queue` のボディ。
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSetQueueBody {
    pub track_ids: Vec<i64>,
    pub start_index: Option<usize>,
    /// true ならキューを置き換えた後、`start_index` の曲から再生を始める。
    /// 省略/false は従来どおりキューの置き換えのみ (後方互換)。
    #[serde(default)]
    pub play: bool,
}

/// `POST /api/remote/set-queue` — 再生キューを設定する。`play: true` なら開始位置の曲を再生する。
pub async fn remote_set_queue(
    State(state): State<ApiState>,
    ExtractJson(body): ExtractJson<RemoteSetQueueBody>,
) -> Result<StatusCode, ApiError> {
    let app = remote_app(&state)?;
    let start_tid = {
        let player = app.state::<std::sync::Mutex<crate::audio::AudioPlayer>>();
        let mut guard = player
            .lock()
            .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        guard.set_queue(body.track_ids, body.start_index.unwrap_or(0));
        // set_queue 後の order_pos は開始曲を指す (shuffle ON でも開始曲が先頭)。
        guard.current_track_id_in_order()
    };
    crate::commands::playback::emit_queue_changed(app);
    if body.play {
        if let Some(tid) = start_tid {
            play_by_id_for_remote(&state, app, tid, false).await?;
            app.state::<crate::analyzer::Analyzer>()
                .submit(vec![tid], false);
        }
    }
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/remote/volume` のボディ。
#[derive(serde::Deserialize)]
pub struct RemoteVolumeBody {
    pub volume: f32,
}

/// `POST /api/remote/volume` — 音量を設定する (0.0–1.0、内部でクランプ)。
/// Cast 中は Cast 端末の音量を変える。
pub async fn remote_volume(
    State(state): State<ApiState>,
    ExtractJson(body): ExtractJson<RemoteVolumeBody>,
) -> Result<StatusCode, ApiError> {
    let app = remote_app(&state)?;
    remote_coordinator(app)
        .set_volume(body.volume)
        .await
        .map_err(play_error)?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/remote/shuffle` のボディ。
#[derive(serde::Deserialize)]
pub struct RemoteShuffleBody {
    pub on: bool,
}

/// `POST /api/remote/shuffle` — シャッフルの ON/OFF を設定する。
pub async fn remote_shuffle(
    State(state): State<ApiState>,
    ExtractJson(body): ExtractJson<RemoteShuffleBody>,
) -> Result<StatusCode, ApiError> {
    let app = remote_app(&state)?;
    app.state::<std::sync::Mutex<crate::audio::AudioPlayer>>()
        .lock()
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .set_shuffle(body.on);
    crate::commands::playback::emit_queue_changed(app);
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/remote/repeat` のボディ。
#[derive(serde::Deserialize)]
pub struct RemoteRepeatBody {
    pub mode: String,
}

/// `POST /api/remote/repeat` — リピートモードを設定する ("off"|"all"|"one")。
pub async fn remote_repeat(
    State(state): State<ApiState>,
    ExtractJson(body): ExtractJson<RemoteRepeatBody>,
) -> Result<StatusCode, ApiError> {
    let app = remote_app(&state)?;
    let mode = match body.mode.as_str() {
        "off" => crate::audio::RepeatMode::Off,
        "all" => crate::audio::RepeatMode::All,
        "one" => crate::audio::RepeatMode::One,
        other => {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                format!("unknown repeat mode: {}", other),
            ))
        }
    };
    app.state::<std::sync::Mutex<crate::audio::AudioPlayer>>()
        .lock()
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .set_repeat(mode);
    Ok(StatusCode::NO_CONTENT)
}

/// 曲の取り違え防止のための前提条件 (`PATCH /api/tracks/{trackId}` の `expect`)。
/// 指定した項目がすべて現在の DB 値と一致した場合だけ書き込む。
/// persistentId は大文字小文字を区別せず (空文字は 400)、name / artist / album は完全一致で
/// DB の NULL を `""` とみなして比較する。
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackExpect {
    pub persistent_id: Option<String>,
    pub name: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
}

/// `PATCH /api/tracks/{trackId}` のボディ。編集フィールドは `TrackEdit` をそのまま平置きし、
/// API 専用の前提条件 `expect` を足す (`TrackEdit` は GUI と共有なので `expect` は持たせない)。
#[derive(Debug, Deserialize)]
pub struct PatchTrackBody {
    #[serde(flatten)]
    pub edit: crate::models::TrackEdit,
    #[serde(default)]
    pub expect: Option<TrackExpect>,
}

/// `If-Match` ヘッダーを persistentId として取り出す。前後の空白と `"` を外す。無ければ `None`。
/// 外した結果が空なら 400。
fn if_match_header(headers: &axum::http::HeaderMap) -> Result<Option<String>, ApiError> {
    let Some(value) = headers.get(axum::http::header::IF_MATCH) else {
        return Ok(None);
    };
    let value = value
        .to_str()
        .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "invalid If-Match header"))?
        .trim();
    let value = value
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .unwrap_or(value)
        .trim();
    // 空値を許すと persistentId の無い曲 ("" とみなす) に黙って一致してしまう。
    if value.is_empty() {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "invalid If-Match header",
        ));
    }
    Ok(Some(value.to_string()))
}

/// 書き込み前の前提条件 (`If-Match: <persistentId>` / `expect`) を確認する。
/// 不一致なら 409 を返し、実際に指していた曲 (trackId / persistentId / name / artist / album) を
/// `track` として添える。クライアントが行 id など別の値を trackId と取り違えたときに、
/// 無関係な曲を黙って上書きしないためのオプトインのガード。
fn check_track_preconditions(
    track: &Track,
    if_match: Option<&str>,
    expect: Option<&TrackExpect>,
) -> Result<(), ApiError> {
    let actual_pid = track.persistent_id.as_deref().unwrap_or("");
    let mut mismatches: Vec<&str> = Vec::new();
    if let Some(pid) = if_match {
        if pid != "*" && !pid.eq_ignore_ascii_case(actual_pid) {
            mismatches.push("If-Match");
        }
    }
    if let Some(expect) = expect {
        // persistentId は If-Match と同じく hex の大文字小文字を区別しない。
        if let Some(pid) = &expect.persistent_id {
            if !pid.eq_ignore_ascii_case(actual_pid) {
                mismatches.push("expect.persistentId");
            }
        }
        let checks = [
            ("expect.name", &expect.name, &track.name),
            ("expect.artist", &expect.artist, &track.artist),
            ("expect.album", &expect.album, &track.album),
        ];
        for (label, expected, actual) in checks {
            if let Some(expected) = expected {
                if expected != actual.as_deref().unwrap_or("") {
                    mismatches.push(label);
                }
            }
        }
    }
    if mismatches.is_empty() {
        return Ok(());
    }
    let mut extra = serde_json::Map::new();
    extra.insert(
        "track".to_string(),
        json!({
            "trackId": track.track_id,
            "persistentId": track.persistent_id,
            "name": track.name,
            "artist": track.artist,
            "album": track.album,
        }),
    );
    Err(ApiError::conflict(
        format!(
            "precondition failed ({}): trackId {} is not the expected track",
            mismatches.join(", "),
            track.track_id
        ),
        extra,
    ))
}

/// `PATCH /api/tracks/:trackId` — 指定フィールドを置換 (未指定は据え置き)、
/// 更新後の現在値を実ファイルのタグへも書き戻し、整理先ルートが設定されていれば
/// GUI の編集と同じくフォルダ移動 + リネームする。対象が存在しなければ 404。
/// 返り値 `{ "track": Track, "fileWriteFailed": bool, "relocateFailed": bool }`
/// (`track` は移動後の locationPath / locationRaw を反映)。
///
/// 任意の前提条件: ヘッダー `If-Match: <persistentId>` とボディの
/// `expect: { persistentId?, name?, artist?, album? }`。どちらかが現在の曲と食い違えば、
/// 何も書かずに 409 (`{ "error", "track": { trackId, persistentId, name, artist, album } }`)。
pub async fn patch_track(
    State(state): State<ApiState>,
    Path(track_id): Path<i64>,
    headers: axum::http::HeaderMap,
    Query(bq): Query<EffectiveBpmQuery>,
    ExtractJson(body): ExtractJson<PatchTrackBody>,
) -> Result<Json<Value>, ApiError> {
    // DB 更新・タグの書き戻し・フォルダ移動はブロッキング用スレッドで行う。
    let st = state.clone();
    let res = super::run_blocking(move || patch_track_blocking(&st, track_id, &headers, &bq, body))
        .await?;
    state.notify_library_changed(None);
    Ok(Json(res))
}

/// [`patch_track`] の本体 (同期)。通知は呼び出し側で行う。
fn patch_track_blocking(
    state: &ApiState,
    track_id: i64,
    headers: &axum::http::HeaderMap,
    bq: &EffectiveBpmQuery,
    body: PatchTrackBody,
) -> Result<Value, ApiError> {
    let db = state.db()?;
    let if_match = if_match_header(headers)?;
    if body
        .expect
        .as_ref()
        .and_then(|e| e.persistent_id.as_deref())
        .is_some_and(|pid| pid.trim().is_empty())
    {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "invalid expect.persistentId",
        ));
    }
    if if_match.is_some() || body.expect.is_some() {
        // 書き込みより前に確認する (不一致なら DB もファイルも触らない)。
        let current = db
            .get_track_by_track_id(track_id)?
            .ok_or_else(|| ApiError::not_found("track not found"))?;
        check_track_preconditions(&current, if_match.as_deref(), body.expect.as_ref())?;
    }
    let edit = body.edit;
    let mut journal = crate::library::activity::Journal::new(crate::library::activity::Source::Api, None);
    let applied = journal.apply_track_edit(&db, track_id, &edit);
    state.record_activity(&db, journal);
    let mut r = match applied? {
        Some(r) => r,
        None => return Err(ApiError::not_found("track not found")),
    };
    // 応答の `track.bpm` も他の曲 API と同じ規則 (書き戻しは effectiveBpm=false でタグ値)。
    apply_effective_bpm(&db, state, headers, bq, std::slice::from_mut(&mut r.track))?;
    let track_val = serde_json::to_value(&r.track)
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(json!({
        "track": track_val,
        "fileWriteFailed": r.file_write_failed,
        "relocateFailed": r.relocate_failed,
    }))
}

/// `POST /api/tracks/{trackId}/rating` のボディ。
#[derive(Debug, Deserialize)]
pub struct SetRatingBody {
    /// 0..100 のレーティング (★ = 20 刻み)。範囲外は 0..100 にクランプ。
    pub rating: i64,
}

/// `POST /api/tracks/{trackId}/rating` — レーティングのみを更新する。
/// DB の rating を更新するだけでファイルタグは書かない最小権限の書き込み
/// (play_count / skip_count と同じく DB のみ)。auth_guard はこのパスだけ LAN からの
/// 書き込みを許可しており、モバイル等から token 認証つきで★を設定するために使う。
pub async fn set_track_rating(
    State(state): State<ApiState>,
    Path(track_id): Path<i64>,
    ExtractJson(body): ExtractJson<SetRatingBody>,
) -> Result<StatusCode, ApiError> {
    let db = state.db()?;
    let mut journal = crate::library::activity::Journal::new(crate::library::activity::Source::Api, None);
    journal.set_rating(&db, &[track_id], body.rating)?;
    state.record_activity(&db, journal);
    state.notify_library_changed(None);
    Ok(StatusCode::NO_CONTENT)
}

/// `PATCH /api/tracks` のボディ。対象曲の各々に同一の `edit` を一括適用する。
/// 対象は `trackIds` か `persistentIds` のちょうど一方で指定する (両方・どちらも無し = 400)。
/// `persistentIds` は曲を一意に指せるので、スクリプトからの一括編集ではこちらを推奨。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BulkTrackEdit {
    #[serde(default)]
    pub track_ids: Option<Vec<i64>>,
    #[serde(default)]
    pub persistent_ids: Option<Vec<String>>,
    pub edit: crate::models::TrackEdit,
}

/// `PATCH /api/tracks` — 複数曲に同一の編集を一括適用する。
/// 各曲に対し `patch_track` と同一のロジック (DB 更新＋ファイル書き戻し＋整理) を適用。
/// 返り値 `{ "updated": n, "fileWriteFailed": [trackId,...], "relocateFailed": [trackId,...],
/// "notFound": [...] }`。`notFound` は指定に使った値 (trackId の数値、または persistentId の文字列)。
/// `fileWriteFailed` / `relocateFailed` は指定方法によらず trackId。
pub async fn patch_tracks_bulk(
    State(state): State<ApiState>,
    ExtractJson(body): ExtractJson<BulkTrackEdit>,
) -> Result<Json<Value>, ApiError> {
    // 曲ごとの DB 更新・タグの書き戻し・フォルダ移動はブロッキング用スレッドで行う。
    let st = state.clone();
    let (res, updated) = super::run_blocking(move || patch_tracks_bulk_blocking(&st, body)).await?;
    if updated > 0 {
        state.notify_library_changed(None);
    }
    Ok(Json(res))
}

/// [`patch_tracks_bulk`] の本体 (同期)。応答と更新した曲数を返す。通知は呼び出し側で行う。
fn patch_tracks_bulk_blocking(
    state: &ApiState,
    body: BulkTrackEdit,
) -> Result<(Value, i64), ApiError> {
    let db = state.db()?;
    // 入力の検証は 1 回だけ、どの曲にも書く前に行う (対象が空でも不正な入力は 400)。
    let edit = crate::library::edit::check_edit(&body.edit)?;
    // (trackId, 指定に使った値) の列に解決する。persistentId が見つからなければ notFound へ。
    let mut targets: Vec<(i64, Value)> = Vec::new();
    let mut not_found: Vec<Value> = Vec::new();
    match (body.track_ids, body.persistent_ids) {
        (Some(ids), None) => targets.extend(ids.into_iter().map(|id| (id, json!(id)))),
        (None, Some(pids)) => {
            for pid in pids {
                let mut found = db.get_tracks_by_persistent_ids(std::slice::from_ref(&pid))?;
                if found.is_empty() {
                    // PID は大文字 16 桁 hex で保存されている。小文字で来ても引けるようにする。
                    let upper = pid.to_ascii_uppercase();
                    if upper != pid {
                        found = db.get_tracks_by_persistent_ids(&[upper])?;
                    }
                }
                match found.into_iter().next() {
                    Some(track) => targets.push((track.track_id, json!(pid))),
                    None => not_found.push(json!(pid)),
                }
            }
        }
        _ => {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "specify exactly one of trackIds or persistentIds",
            ))
        }
    }
    let mut updated = 0_i64;
    let mut file_write_failed: Vec<i64> = Vec::new();
    let mut relocate_failed: Vec<i64> = Vec::new();
    // 1 リクエスト = 操作履歴 1 件。途中で DB エラーになっても、それまでの変更は記録する。
    let mut journal = crate::library::activity::Journal::new(crate::library::activity::Source::Api, None);
    let applied = (|| -> Result<(), ApiError> {
    for (id, requested) in targets {
        match journal.edit_track(&db, id, &edit)? {
            Some(r) => {
                updated += 1;
                if r.file_write_failed {
                    file_write_failed.push(id);
                }
                if r.relocate_failed {
                    relocate_failed.push(id);
                }
            }
            None => not_found.push(requested),
        }
    }
    Ok(())
    })();
    state.record_activity(&db, journal);
    applied?;
    Ok((
        json!({
            "updated": updated,
            "fileWriteFailed": file_write_failed,
            "relocateFailed": relocate_failed,
            "notFound": not_found,
        }),
        updated,
    ))
}

/// `PATCH /api/tracks/batch` の 1 件。`edit` と `expect` は `PATCH /api/tracks/{trackId}` と同じ形
/// (ただし編集フィールドは平置きせず `edit` に入れる)。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchTrackEdit {
    pub track_id: i64,
    pub edit: crate::models::TrackEdit,
    #[serde(default)]
    pub expect: Option<TrackExpect>,
}

/// `PATCH /api/tracks/batch` — 曲ごとに違う編集をまとめて適用する。
/// ボディは `[{ "trackId": n, "edit": {...}, "expect"?: {...} }, ...]`。各曲には
/// `PATCH /api/tracks/{trackId}` と同じ処理 (DB 更新 + タグ書き戻し + 整理) を順に行う。
///
/// - 入力 (`edit` の値・`expect.persistentId` の空文字) は先に全件を検証し、1 件でも誤りがあれば
///   どの曲にも書かずに 400 (`index` = 誤りのある要素の位置)。
/// - 曲ごとの結果は `results` に入力と同じ順で返す:
///   `{ trackId, status, fileWriteFailed, relocateFailed, error? }`。`status` は単体 PATCH が
///   返すはずの HTTP ステータス (200 / 404 曲が無い / 409 `expect` 不一致 / 500 DB エラー)。
///   1 曲の失敗で残りを止めない。
/// - 応答 `{ "updated": n, "results": [...] }`。1 曲でも更新したら library-changed を最後に 1 回だけ送る
///   (`?notify=false` ならためるだけ)。
pub async fn patch_tracks_batch(
    State(state): State<ApiState>,
    ExtractJson(items): ExtractJson<Vec<BatchTrackEdit>>,
) -> Result<Json<Value>, ApiError> {
    // DB 更新・タグの書き戻し・フォルダ移動はブロッキング用スレッドで行う。
    let st = state.clone();
    let (res, updated) = super::run_blocking(move || patch_tracks_batch_blocking(&st, items)).await?;
    if updated > 0 {
        state.notify_library_changed(None);
    }
    Ok(Json(res))
}

/// [`patch_tracks_batch`] の本体 (同期)。応答と更新した曲数を返す。通知は呼び出し側で行う。
fn patch_tracks_batch_blocking(
    state: &ApiState,
    items: Vec<BatchTrackEdit>,
) -> Result<(Value, i64), ApiError> {
    // 1. 全件の入力を先に検証する (途中の曲まで書いてから 400 にしない)。
    let mut checked = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let with_index = |e: ApiError| {
            let mut extra = serde_json::Map::new();
            extra.insert("index".to_string(), json!(index));
            ApiError(e.0, format!("items[{index}]: {}", e.1), Some(extra))
        };
        if item
            .expect
            .as_ref()
            .and_then(|e| e.persistent_id.as_deref())
            .is_some_and(|pid| pid.trim().is_empty())
        {
            return Err(with_index(ApiError::new(
                StatusCode::BAD_REQUEST,
                "invalid expect.persistentId",
            )));
        }
        let edit = crate::library::edit::check_edit(&item.edit)
            .map_err(|e| with_index(ApiError::from(e)))?;
        checked.push(edit);
    }

    // 2. 曲ごとに適用する。失敗は結果に記録して次の曲へ進む。
    let db = state.db()?;
    let mut updated = 0_i64;
    let mut results: Vec<Value> = Vec::with_capacity(items.len());
    // 1 リクエスト = 操作履歴 1 件。
    let mut journal = crate::library::activity::Journal::new(crate::library::activity::Source::Api, None);
    for (item, edit) in items.iter().zip(checked.iter()) {
        let id = item.track_id;
        let outcome = (|| -> Result<crate::library::edit::TrackEditOutcome, ApiError> {
            if let Some(expect) = item.expect.as_ref() {
                let current = db
                    .get_track_by_track_id(id)?
                    .ok_or_else(|| ApiError::not_found("track not found"))?;
                check_track_preconditions(&current, None, Some(expect))?;
            }
            journal
                .edit_track(&db, id, edit)?
                .ok_or_else(|| ApiError::not_found("track not found"))
        })();
        match outcome {
            Ok(r) => {
                updated += 1;
                results.push(json!({
                    "trackId": id,
                    "status": 200,
                    "fileWriteFailed": r.file_write_failed,
                    "relocateFailed": r.relocate_failed,
                }));
            }
            Err(e) => results.push(json!({
                "trackId": id,
                "status": e.0.as_u16(),
                "fileWriteFailed": false,
                "relocateFailed": false,
                "error": e.1,
            })),
        }
    }
    state.record_activity(&db, journal);
    Ok((json!({ "updated": updated, "results": results }), updated))
}

/// `POST /api/library/notify` — `?notify=false` の書き込みでためた library-changed を
/// まとめて 1 回送り、ためた分をクリアする。ためた分が無ければ何も送らない。
/// 応答 `{ "notified": bool, "artworkChanged": bool }` (`notified` = 送ったか)。
pub async fn flush_library_notify(State(state): State<ApiState>) -> Json<Value> {
    let flushed = state.flush_held_changes();
    Json(json!({
        "notified": flushed.is_some(),
        "artworkChanged": flushed.is_some_and(|c| c.artwork_changed),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `/api/remote/state` は従来のフィールドを保ったまま、再生先と接続状態を足す。
    #[test]
    fn remote_state_keeps_fields_and_adds_target() {
        let ps = crate::models::PlaybackState {
            is_playing: true,
            current_track_id: Some(7),
            position_ms: 1_500,
            duration_ms: 9_000,
            shuffle: false,
            repeat: crate::audio::RepeatMode::One,
            volume: 0.25,
        };
        let cast = crate::cast::CastStatus {
            target: crate::cast::PlaybackTarget::GoogleCast {
                device_id: "d1".into(),
                device_name: "TV".into(),
            },
            connection_state: crate::cast::CastConnectionState::Buffering,
            ..Default::default()
        };
        let v = remote_state_json(&ps, &cast);
        assert_eq!(v["isPlaying"], true);
        assert_eq!(v["currentTrackId"], 7);
        assert_eq!(v["positionMs"], 1_500);
        assert_eq!(v["durationMs"], 9_000);
        assert_eq!(v["volume"], 0.25);
        assert_eq!(v["shuffle"], false);
        assert_eq!(v["repeat"], "one");
        assert_eq!(
            v["playbackTarget"],
            json!({ "type": "googleCast", "deviceId": "d1", "deviceName": "TV" })
        );
        assert_eq!(v["connectionState"], "buffering");

        let local = remote_state_json(&ps, &crate::cast::CastStatus::default());
        assert_eq!(local["playbackTarget"], json!({ "type": "local" }));
        assert_eq!(local["connectionState"], "idle");
    }

    #[tokio::test]
    async fn upload_publication_locks_are_keyed_by_pid() {
        let first = track_upload_lock("AAAABBBBCCCC0001").await;
        let same = track_upload_lock("AAAABBBBCCCC0001").await;
        let different = track_upload_lock("AAAABBBBCCCC0002").await;
        assert!(Arc::ptr_eq(&first, &same));
        assert!(!Arc::ptr_eq(&first, &different));

        let _first_guard = first.lock().await;
        assert!(different.try_lock().is_ok());
    }

    #[tokio::test]
    async fn oversize_upload_removes_isolated_temp_file() {
        let dir = tempfile::tempdir().unwrap();
        let error = stream_upload_temp(axum::body::Body::from(vec![0u8; 5]), dir.path(), 5, 4)
            .await
            .unwrap_err();
        assert_eq!(error.0, StatusCode::PAYLOAD_TOO_LARGE);
        assert!(std::fs::read_dir(dir.path()).unwrap().next().is_none());
    }

    // ===== decide_stream_mode: fmt=aac は常に AAC (br クランプ) =====
    #[test]
    fn fmt_aac_forces_aac_with_clamped_br() {
        // 既定 br=192。
        assert_eq!(
            decide_stream_mode("mp3", Some("aac"), None, false, false),
            StreamMode::Aac(192)
        );
        // 指定 br はそのまま。
        assert_eq!(
            decide_stream_mode("flac", Some("aac"), Some(128), false, false),
            StreamMode::Aac(128)
        );
        // 下限/上限へクランプ。
        assert_eq!(
            decide_stream_mode("wav", Some("aac"), Some(32), false, false),
            StreamMode::Aac(64)
        );
        assert_eq!(
            decide_stream_mode("wav", Some("aac"), Some(512), false, false),
            StreamMode::Aac(320)
        );
        // fmt=aac は original/native より優先 (端末ネイティブな m4a でも AAC)。
        assert_eq!(
            decide_stream_mode("m4a", Some("aac"), Some(96), true, true),
            StreamMode::Aac(96)
        );
    }

    // ===== decide_stream_mode: original=true は常に原本 =====
    #[test]
    fn original_forces_original_any_ext() {
        assert_eq!(
            decide_stream_mode("dsf", None, None, false, true),
            StreamMode::Original
        );
        assert_eq!(
            decide_stream_mode("flac", None, None, false, true),
            StreamMode::Original
        );
    }

    // ===== decide_stream_mode: native — 端末ネイティブは原本、非ネイティブは AAC(192) =====
    #[test]
    fn native_serves_device_native_as_original() {
        // flac / aiff は端末ネイティブ → 原本。
        assert_eq!(
            decide_stream_mode("flac", None, None, true, false),
            StreamMode::Original
        );
        assert_eq!(
            decide_stream_mode("aiff", None, None, true, false),
            StreamMode::Original
        );
        // dsf は端末ネイティブでない → AAC(192)。
        assert_eq!(
            decide_stream_mode("dsf", None, None, true, false),
            StreamMode::Aac(192)
        );
    }

    // ===== decide_stream_mode: 既定 (ブラウザ) =====
    #[test]
    fn default_browser_mode() {
        // m4a はブラウザネイティブ → 原本。
        assert_eq!(
            decide_stream_mode("m4a", None, None, false, false),
            StreamMode::Original
        );
        // aiff はブラウザネイティブでない → AAC(192)。
        assert_eq!(
            decide_stream_mode("aiff", None, None, false, false),
            StreamMode::Aac(192)
        );
    }

    // ===== is_device_native =====
    #[test]
    fn device_native_matrix() {
        assert!(is_device_native("aiff"));
        assert!(is_device_native("alac"));
        assert!(is_device_native("caf"));
        // ブラウザネイティブも端末ネイティブ。
        assert!(is_device_native("mp3"));
        assert!(is_device_native("flac"));
        // dsf は対象外。
        assert!(!is_device_native("dsf"));
    }

    // ===== album フィルタロジック (genre と同じ「小文字化して部分一致」) =====
    #[test]
    fn album_filter_substring_case_insensitive() {
        let albums = ["Greatest Hits", "Night Drive", "Daydream", ""];
        let needle = "night".to_lowercase();
        let matched: Vec<&str> = albums
            .iter()
            .copied()
            .filter(|a| a.to_lowercase().contains(&needle))
            .collect();
        assert_eq!(matched, vec!["Night Drive"]);
    }
}

// ────────────────────── 変換して置き換え ──────────────────────────

/// 1 回のジョブで受け付ける最大曲数。
pub(crate) const CONVERT_REPLACE_MAX_IDS: usize = 5000;

fn default_convert_format() -> crate::models::ConvertFormat {
    crate::models::ConvertFormat::Mp3
}

/// `POST /api/convert-replace` のボディ。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConvertReplaceBody {
    pub track_ids: Vec<i64>,
    /// 変換先 (`mp3` / `aac` / `opus` / `flac` / `alac` / `wav`)。既定は `mp3`。
    #[serde(default = "default_convert_format")]
    pub format: crate::models::ConvertFormat,
    /// 非可逆フォーマットのビットレート (kbps)。省略時は既定値 (MP3 は 320)。
    #[serde(default)]
    pub bitrate_kbps: Option<u32>,
    /// 元ファイルの扱い: `trash` (既定、OS のゴミ箱) / `replaced` (`_replaced/<日付>/`)。
    #[serde(default)]
    pub original: crate::converter::in_place::OriginalAction,
}

/// `POST /api/convert-replace` — 曲を変換し、同じ曲のまま新しいファイルへ置き換えるジョブを
/// 開始する。ファイルを移動・削除するのでループバック専用 (auth_guard で LAN は常に 403)。
/// 202 `{ jobId, total }`。進捗と結果は `GET /api/convert-replace/{jobId}`。
pub async fn start_convert_replace(
    State(state): State<ApiState>,
    ExtractJson(body): ExtractJson<ConvertReplaceBody>,
) -> Result<Response, ApiError> {
    let mut seen = std::collections::HashSet::new();
    let ids: Vec<i64> = body
        .track_ids
        .into_iter()
        .filter(|id| seen.insert(*id))
        .collect();
    if ids.is_empty() {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "trackIds is empty"));
    }
    if ids.len() > CONVERT_REPLACE_MAX_IDS {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            format!("too many trackIds (max {CONVERT_REPLACE_MAX_IDS} per request)"),
        ));
    }
    if body.bitrate_kbps.is_some_and(|b| !(32..=512).contains(&b)) {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "bitrateKbps must be between 32 and 512",
        ));
    }
    // デスクトップでは従来どおり、見つからなければ (Windows は) 自動取得する。
    // デスクトップのサービスが無い構成 (ヘッドレス / テスト) では勝手にダウンロードはせず、
    // キャッシュ・同梱・PATH にあるものだけを使う (#88)。
    let ffmpeg = if state.desktop.is_some() {
        crate::ffmpeg::ensure_ctx(&state.ctx)
            .await
            .map_err(|e| ApiError::new(StatusCode::SERVICE_UNAVAILABLE, e))?
    } else {
        crate::ffmpeg::resolve_ctx(&state.ctx)
            .map(|(p, _)| p)
            .ok_or_else(|| {
                ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "ffmpeg is not available")
            })?
    };
    let total = ids.len();
    let opts = crate::converter::in_place::InPlaceOptions {
        format: body.format,
        bitrate_kbps: body.bitrate_kbps,
        original: body.original,
    };
    let db_state = state.clone();
    let notify_state = state.clone();
    let job_id = crate::converter::jobs::spawn(
        ids,
        opts,
        ffmpeg,
        move || db_state.db().map_err(|e| e.1),
        move |ev| {
            if let crate::converter::jobs::JobEvent::Done { job } = &ev {
                if job.counts.ok > 0 {
                    notify_state.notify_library_changed(None);
                }
            }
        },
    );
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({ "jobId": job_id, "total": total })),
    )
        .into_response())
}

/// `GET /api/convert-replace/{jobId}` — ジョブの状態・進捗・曲ごとの結果。
pub async fn get_convert_replace_job(
    Path(job_id): Path<String>,
) -> Result<Json<crate::converter::jobs::JobSnapshot>, ApiError> {
    crate::converter::jobs::get(&job_id)
        .map(Json)
        .ok_or_else(|| ApiError::not_found("job not found"))
}

// ────────────────────── 取り込み (ファイル / フォルダ) ──────────────────────

/// 1 リクエストで指定できる `paths` の上限。
pub(crate) const IMPORT_MAX_PATHS: usize = 1000;
/// 1 リクエストで扱うファイル (計画の行 / `items`) の上限。
pub(crate) const IMPORT_MAX_FILES: usize = 20_000;

/// `POST /api/import/plan` のボディ。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportPlanBody {
    /// 取り込むファイル / フォルダの絶対パス (フォルダは再帰的に走査)。
    pub paths: Vec<String>,
}

/// `paths` 指定の取り込みで、別ファイルとして取り込み済みの曲 (一致 `exact` / `probable`) をどう扱うか。
#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ImportDuplicatePolicy {
    /// 取り込まない (既定)。
    #[default]
    Skip,
    /// 一致があっても別の曲として取り込む。
    Import,
}

/// `POST /api/import` のボディ。`paths` か `items` のどちらか一方を指定する。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportBody {
    /// ファイル / フォルダの絶対パス。計画 (`/api/import/plan` と同じ判定) を立ててから取り込む。
    #[serde(default)]
    pub paths: Option<Vec<String>>,
    /// ファイルごとの指示 (`import` / `skip` / `replace` + `replaceTrackId`)。
    #[serde(default)]
    pub items: Option<Vec<crate::models::ImportActionItem>>,
    /// `paths` 指定のとき、取り込み済みの曲と一致したファイルの扱い。既定は `skip`。
    #[serde(default)]
    pub duplicates: ImportDuplicatePolicy,
    /// `paths` 指定のとき、ゼロ埋め破損の疑いがあるファイルも取り込むか。既定は false。
    #[serde(default)]
    pub import_broken: bool,
}

/// `paths` を検証して `PathBuf` にする。空・多すぎ・相対パス・存在しないパスは 400。
fn validate_import_paths(paths: &[String]) -> Result<Vec<PathBuf>, ApiError> {
    if paths.is_empty() {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "paths is empty"));
    }
    if paths.len() > IMPORT_MAX_PATHS {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            format!("too many paths (max {IMPORT_MAX_PATHS} per request)"),
        ));
    }
    let mut roots = Vec::with_capacity(paths.len());
    for p in paths {
        let path = PathBuf::from(p);
        if !path.is_absolute() {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                format!("path must be absolute: {p}"),
            ));
        }
        if !path.exists() {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                format!("path not found: {p}"),
            ));
        }
        roots.push(path);
    }
    Ok(roots)
}

/// 計画の 1 行に対する既定の扱いと、スキップする場合の理由
/// (`same_path` / `broken` / `duplicate`)。
fn suggested_import_action(
    item: &crate::models::ImportPlanItem,
    duplicates: ImportDuplicatePolicy,
    import_broken: bool,
) -> (crate::models::ItemAction, Option<&'static str>) {
    use crate::library_match::MatchKind;
    use crate::models::ItemAction;
    if item.already_imported_same_path {
        return (ItemAction::Skip, Some("same_path"));
    }
    if item.source_broken && !import_broken {
        return (ItemAction::Skip, Some("broken"));
    }
    // Weak (長さで確かめられない / タグ無し同士) は GUI の既定と同じく取り込む。
    let strong_hit = item.hits.iter().any(|h| h.kind != MatchKind::Weak);
    if strong_hit && duplicates == ImportDuplicatePolicy::Skip {
        return (ItemAction::Skip, Some("duplicate"));
    }
    (ItemAction::Import, None)
}

/// ブロッキングな取り込み処理を別スレッドで走らせる (タグ読み・破損判定・コピーで時間がかかる)。
async fn run_import_blocking<T, F>(f: F) -> Result<T, ApiError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, ApiError> + Send + 'static,
{
    tokio::task::spawn_blocking(f).await.map_err(|e| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("import task panicked: {e}"),
        )
    })?
}

fn plan_for_roots(
    state: &ApiState,
    roots: &[PathBuf],
) -> Result<Vec<crate::models::ImportPlanItem>, ApiError> {
    // 上限はタグを読む前に確かめる (ドライブ全体などを指定されても、走査を打ち切ってすぐ 400 を返す)。
    let files = crate::importer::collect_audio_files_capped(roots, IMPORT_MAX_FILES).map_err(|_| {
        ApiError::new(
            StatusCode::BAD_REQUEST,
            format!("too many files (max {IMPORT_MAX_FILES} per request)"),
        )
    })?;
    let db = state.db()?;
    Ok(crate::importer::plan_import_files(&db, &files, |_, _| {})?)
}

/// `POST /api/import/plan` — 取り込み前の計画。フォルダを展開して各ファイルのタグを読み、
/// ライブラリと照合する (何も書き込まない)。各行に既定の扱い `suggestedAction` と
/// スキップ理由 `skipReason` を添える。ローカルのパスを読むのでループバック専用。
pub async fn plan_import(
    State(state): State<ApiState>,
    ExtractJson(body): ExtractJson<ImportPlanBody>,
) -> Result<Json<Value>, ApiError> {
    let roots = validate_import_paths(&body.paths)?;
    let items = run_import_blocking(move || plan_for_roots(&state, &roots)).await?;
    let (mut new, mut duplicate, mut same_path, mut broken) = (0usize, 0usize, 0usize, 0usize);
    let mut rows = Vec::with_capacity(items.len());
    for item in &items {
        let (action, reason) =
            suggested_import_action(item, ImportDuplicatePolicy::Skip, false);
        match reason {
            None => new += 1,
            Some("same_path") => same_path += 1,
            Some("broken") => broken += 1,
            Some(_) => duplicate += 1,
        }
        let mut row = serde_json::to_value(item)
            .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        if let Some(obj) = row.as_object_mut() {
            obj.insert("suggestedAction".into(), json!(action));
            obj.insert("skipReason".into(), json!(reason));
        }
        rows.push(row);
    }
    Ok(Json(json!({
        "total": items.len(),
        "counts": { "new": new, "duplicate": duplicate, "samePath": same_path, "broken": broken },
        "items": rows,
    })))
}

/// `POST /api/import` — ファイル / フォルダをライブラリへ取り込む。
/// `paths` 指定なら計画を立てて既定の扱い (同じパス・破損の疑い・取り込み済みはスキップ) で、
/// `items` 指定なら指示どおりに取り込む。整理先フォルダの設定は GUI の取り込みと同じ。
/// 終わるまで応答を返さない。ローカルのパスを読むのでループバック専用。
pub async fn import_tracks(
    State(state): State<ApiState>,
    ExtractJson(body): ExtractJson<ImportBody>,
) -> Result<Json<Value>, ApiError> {
    use crate::models::{ImportActionItem, ItemAction};

    let worker = state.clone();
    let (summary, plan_skipped) = match (body.paths, body.items) {
        (Some(_), Some(_)) | (None, None) => {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "specify either paths or items",
            ));
        }
        (Some(paths), None) => {
            let roots = validate_import_paths(&paths)?;
            let (duplicates, import_broken) = (body.duplicates, body.import_broken);
            run_import_blocking(move || {
                let plan = plan_for_roots(&worker, &roots)?;
                let mut actions = Vec::with_capacity(plan.len());
                let mut skipped = Vec::new();
                for item in &plan {
                    let (action, reason) =
                        suggested_import_action(item, duplicates, import_broken);
                    if let Some(reason) = reason {
                        skipped.push(json!({
                            "path": item.path,
                            "reason": reason,
                            "trackIds": item.hits.iter().map(|h| h.track_id).collect::<Vec<_>>(),
                            "registeredPath": item.registered_path,
                        }));
                    }
                    actions.push(ImportActionItem {
                        path: item.path.clone(),
                        action,
                        replace_track_id: None,
                    });
                }
                let db = worker.db()?;
                let summary = crate::importer::import_with_actions(&db, &actions, |_, _| {});
                Ok((summary, Some(skipped)))
            })
            .await?
        }
        (None, Some(items)) => {
            if items.is_empty() {
                return Err(ApiError::new(StatusCode::BAD_REQUEST, "items is empty"));
            }
            if items.len() > IMPORT_MAX_FILES {
                return Err(ApiError::new(
                    StatusCode::BAD_REQUEST,
                    format!("too many items (max {IMPORT_MAX_FILES} per request)"),
                ));
            }
            for item in &items {
                if !FsPath::new(&item.path).is_absolute() {
                    return Err(ApiError::new(
                        StatusCode::BAD_REQUEST,
                        format!("path must be absolute: {}", item.path),
                    ));
                }
                if item.action == ItemAction::Replace && item.replace_track_id.is_none() {
                    return Err(ApiError::new(
                        StatusCode::BAD_REQUEST,
                        format!("replaceTrackId is required for replace: {}", item.path),
                    ));
                }
            }
            run_import_blocking(move || {
                let db = worker.db()?;
                let summary = crate::importer::import_with_actions(&db, &items, |_, _| {});
                Ok((summary, None))
            })
            .await?
        }
    };

    // 置き換えは埋め込みアートワークも変わりうる (GUI の取り込みと同じ通知)。
    if summary.replaced > 0 {
        state.notify_artwork_changed();
    } else if summary.imported > 0 {
        state.notify_library_changed(None);
    }

    let mut out = serde_json::to_value(&summary)
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    if let (Some(obj), Some(skipped)) = (out.as_object_mut(), plan_skipped) {
        obj.insert("planSkipped".into(), json!(skipped));
    }
    Ok(Json(out))
}

// ===== 操作履歴 (#126) =====

/// `GET /api/activity` のクエリ。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityListQuery {
    pub limit: Option<i64>,
    pub before_id: Option<i64>,
}

/// `GET /api/activity?limit=50&beforeId=` — 操作履歴を新しい順に返す → `{ items: [...] }`。
/// limit は既定 50・最大 200。
pub async fn list_activity(
    State(state): State<ApiState>,
    Query(q): Query<ActivityListQuery>,
) -> Result<Json<Value>, ApiError> {
    let db = state.db()?;
    let items = crate::library::activity::list(&db, q.limit.unwrap_or(50), q.before_id)?;
    Ok(Json(json!({ "items": items })))
}

/// `GET /api/activity/{id}` — 1 件の詳細 (変更内容 `changes` つき)。無ければ 404。
pub async fn get_activity(
    State(state): State<ApiState>,
    Path(id): Path<i64>,
) -> Result<Json<crate::library::activity::ActivityDetail>, ApiError> {
    let db = state.db()?;
    crate::library::activity::detail(&db, id)?
        .map(Json)
        .ok_or_else(|| ApiError::not_found("activity not found"))
}

/// `POST /api/activity/{id}/undo` のボディ (任意)。
#[derive(Debug, Default, Deserialize)]
pub struct UndoActivityBody {
    #[serde(default)]
    pub partial: bool,
}

/// `POST /api/activity/{id}/undo` — 記録を取り消す → 200 `{ status: "undone", activity, reverted, skipped }`。
/// 記録後に値が変わっていた項目があれば何もせず 409 `{ error, conflicts, revertable }`
/// (`{ "partial": true }` なら衝突しない分だけ戻す)。見つからない 404、取り消し済み・戻せない記録は 409。
pub async fn undo_activity(
    State(state): State<ApiState>,
    Path(id): Path<i64>,
    body: Option<ExtractJson<UndoActivityBody>>,
) -> Result<Json<Value>, ApiError> {
    use crate::library::activity::{UndoError, UndoOutcome};
    let partial = body.map(|b| b.0.partial).unwrap_or(false);
    let st = state.clone();
    let outcome = super::run_blocking(move || {
        let db = st.db()?;
        crate::library::activity::undo(&db, id, partial, crate::library::activity::Source::Api)
            .map_err(|e| match e {
                UndoError::NotFound => ApiError::not_found("activity not found"),
                UndoError::AlreadyUndone | UndoError::NotUndoable(_) => {
                    ApiError::conflict(e.to_string(), serde_json::Map::new())
                }
                UndoError::Db(m) => ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, m),
            })
    })
    .await?;
    match outcome {
        UndoOutcome::Undone {
            ref activity,
            ref analysis_track_ids,
            ..
        } => {
            state.ctx.events.emit(
                "activity-recorded",
                crate::library::activity::recorded_of(activity, analysis_track_ids),
            );
            state.notify_library_changed(None);
            Ok(Json(serde_json::to_value(&outcome).unwrap_or(Value::Null)))
        }
        UndoOutcome::Conflict {
            conflicts,
            revertable,
        } => {
            let mut extra = serde_json::Map::new();
            extra.insert("conflicts".into(), json!(conflicts));
            extra.insert("revertable".into(), json!(revertable));
            Err(ApiError::conflict("changed after the recorded activity", extra))
        }
    }
}

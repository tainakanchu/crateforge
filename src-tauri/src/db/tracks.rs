use std::{collections::HashSet, path::Path};

use chrono::DateTime;
use rusqlite::{params, Connection, OptionalExtension, Result};
use serde::Serialize;

use super::Database;
use crate::itunes_xml::parser::RawTrack;
use crate::metadata::tech::TechMeta;
use crate::models::{AlbumRow, ArtistRow, GenreTagCount, Track, TrackEdit};

/// [`row_to_track`] が読む `tracks` の列 (この順)。Track を返す SELECT はすべてこれを使い、
/// 列の足し忘れ (row_to_track が `InvalidColumnIndex` で落ちる) を 1 か所で防ぐ。
macro_rules! track_columns {
    () => {
        "id, track_id, persistent_id, name, artist, album_artist, composer, \
         album, genre, year, rating, play_count, skip_count, total_time_ms, \
         date_added, date_modified, bpm, comments, location_raw, location_path, \
         track_type, disabled, compilation, disc_number, disc_count, \
         track_number, track_count, file_exists, last_played, \
         bitrate_kbps, sample_rate_hz, bit_depth, channels, file_size_bytes, codec, \
         key_camelot_user, grouping, sort_name, sort_artist, sort_album, sort_album_artist"
    };
}

/// `tracks` を別名なしで引くときの列リスト ([`track_columns!`])。
pub(crate) const TRACK_COLUMNS: &str = track_columns!();

/// `tracks t` と別名付きで JOIN するときの列リスト。[`TRACK_COLUMNS`] の各列に `t.` を付けたもの
/// (一致はテスト `track_columns_t_is_prefixed_track_columns` で固定)。
pub(crate) const TRACK_COLUMNS_T: &str =
    "t.id, t.track_id, t.persistent_id, t.name, t.artist, t.album_artist, t.composer, \
     t.album, t.genre, t.year, t.rating, t.play_count, t.skip_count, t.total_time_ms, \
     t.date_added, t.date_modified, t.bpm, t.comments, t.location_raw, t.location_path, \
     t.track_type, t.disabled, t.compilation, t.disc_number, t.disc_count, \
     t.track_number, t.track_count, t.file_exists, t.last_played, \
     t.bitrate_kbps, t.sample_rate_hz, t.bit_depth, t.channels, t.file_size_bytes, t.codec, \
     t.key_camelot_user, t.grouping, t.sort_name, t.sort_artist, t.sort_album, \
     t.sort_album_artist";

/// `/api/albums` で返す、ライブラリ内の distinct なアルバム 1 件分の情報。
/// `sample_track_id` はアートワーク表示用の代表トラック (アルバム内最小 track_id)。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AlbumInfo {
    pub album: String,
    pub album_artist: Option<String>,
    pub track_count: i64,
    pub sample_track_id: i64,
    /// 不明なアルバム (album が空) の行だけに付く束ねキー (`unka:<アーティスト>` / `unkd:<フォルダ>`)。
    /// `/api/tracks?albumKey=` に渡すとその行の曲だけを引ける (#281)。名前のあるアルバムは付かない。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album_key: Option<String>,
    /// フォルダごとの不明なアルバム (`unkd:`) の親フォルダ (表示用。パスの表記のまま)。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder_path: Option<String>,
}

/// `/api/artists` で返す、ライブラリ内の distinct なアーティスト 1 件分の情報。
/// `artist` は表示アーティスト名 (フォールバック適用済み)。
/// `sample_track_id` はアートワーク表示用の代表トラック (グループ内最小 track_id)。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtistInfo {
    pub artist: String,
    pub track_count: i64,
    pub sample_track_id: i64,
}

/// 検索対象のテキスト列 (name/artist/album/album_artist/genre/comments)。
/// `search_text` の計算 (Rust 側 compute_search_text) と SQL 側 SEARCH_TEXT_EXPR で
/// 同じ列・同じ順序を使い、両者が必ず一致するようにする。
const SEARCH_COLS: [&str; 6] = [
    "name",
    "artist",
    "album",
    "album_artist",
    "genre",
    "comments",
];

/// `search_text` を **SQL 側で** 計算する式。各列を `fold(col, 2)` (Standard) で畳み、
/// NULL は空文字に倒して改行で連結する。マイグレーションのバックフィルや、
/// 既存行を直接 UPDATE するパス (`recompute_search_text`) で単一の真実の源として使う。
/// Rust 側 `compute_search_text` と必ず同じ結果になること (列・順序・区切り・fold レベル)。
/// NULL 列は `fold(NULL,2)` が NULL を返し、SQLite では `NULL||x` が全体 NULL に伝播するため、
/// 必ず `COALESCE(...,'')` で空文字に倒してから連結する (Rust 側の None→"" と一致させる)。
pub(crate) const SEARCH_TEXT_EXPR: &str = "COALESCE(fold(name,2),'')||char(10)||\
     COALESCE(fold(artist,2),'')||char(10)||COALESCE(fold(album,2),'')||char(10)||\
     COALESCE(fold(album_artist,2),'')||char(10)||COALESCE(fold(genre,2),'')||char(10)||\
     COALESCE(fold(comments,2),'')";

/// 「アルバムアーティスト、無ければアーティスト」を表す SQL 断片は、artist 側の空白の扱いが
/// 3 通りある。**結果が変わるので互いに置き換えない** (統一はしない。docs/refactor/design.md)。
/// ここでは同じ文字列の書き写しをなくすためだけに名前を付ける。
///
/// 1. [`ALBUM_ARTIST_OR_ARTIST_EXPR`]: artist は **trim しない** (空白のみの artist もそのまま返す)。
///    どちらも NULL なら `''`。アルバム束ね (ALBUM_KEY_EXPR / album_agg_sql) 用。
macro_rules! album_artist_or_artist_expr {
    () => {
        "coalesce(nullif(trim(album_artist),''), artist, '')"
    };
}
/// 2. `album_artist_or_nonblank_artist_expr!()`: artist も空白のみなら無効。どちらも無ければ `''`。
///    アーティスト表示名 (ARTIST_NAME_EXPR。不明なアルバムの `unka:` キーもこれ) 用。
macro_rules! album_artist_or_nonblank_artist_expr {
    () => {
        "coalesce(nullif(trim(album_artist),''), nullif(trim(artist),''), '')"
    };
}
const ALBUM_ARTIST_OR_ARTIST_EXPR: &str = album_artist_or_artist_expr!();
/// 3. 2 と同じだが、どちらも無ければ **NULL** (`MAX` / `COUNT(DISTINCT)` が数えない)。
const ALBUM_ARTIST_OR_NONBLANK_ARTIST_OR_NULL_EXPR: &str =
    "coalesce(nullif(trim(album_artist),''), nullif(trim(artist),''))";

/// アーティスト表示名の算出式 (中身)。[`ARTIST_NAME_EXPR`] と、ALBUM_KEY_EXPR の
/// 不明なアルバムの分岐 (`unka:`) で同じ式を使うため、concat! に埋められるマクロにしておく。
macro_rules! artist_name_expr {
    () => {
        concat!(
            "CASE \
  WHEN compilation = 1 THEN 'Various Artists' \
  ELSE ",
            album_artist_or_nonblank_artist_expr!(),
            " \
END"
        )
    };
}

/// アーティスト表示名 ([`ARTIST_NAME_EXPR`]) の読み (#156)。表示名が album_artist 由来なら
/// Sort Album Artist、artist 由来なら Sort Artist、コンピレーション (Various Artists) は無し (NULL)。
/// 読みが無い (NULL) なら並べ替えは表示名で行う (`sort_key`)。
const ARTIST_SORT_EXPR: &str = "CASE \
  WHEN compilation = 1 THEN NULL \
  WHEN nullif(trim(album_artist),'') IS NOT NULL THEN nullif(trim(sort_album_artist),'') \
  ELSE nullif(trim(sort_artist),'') \
END";

/// アルバム束ねキーの算出式。get_albums の GROUP BY と get_album_tracks の WHERE で同一に使う。
/// - album が空/NULL (= 「不明なアルバム」。#281):
///   - アーティスト表示名 ([`ARTIST_NAME_EXPR`]) がある → `unka:<lower(アーティスト名)>`
///     (アーティストごとの不明なアルバム。アーティスト展開のまとまりと同じ)
///   - アーティストも無い → `unkd:<親フォルダ>` ([`album_dir_key`]。パスが無い曲は `unkd:` 1 つ)
/// - compilation=1  → `cmp:<album>` のみ (アーティストが曲ごとに違っても1枚に束ねる)
/// - それ以外       → `al:<albumArtist||artist>␟<album>` (char(31)=ユニットセパレータ区切り)
///
/// クライアント側の束ね (`src/lib/albumKey.ts`・`clients/packages/core/src/lib/albumKey.ts`) は
/// この式と同じ規則で、`tests/vectors/album-key.json` で一致を確かめる。
/// SQLite の `trim` は空白 (U+0020) だけ、`lower` は ASCII だけを畳む点もそろえること。
const ALBUM_KEY_EXPR: &str = concat!(
    "CASE \
  WHEN album IS NULL OR trim(album) = '' THEN \
    CASE WHEN (",
    artist_name_expr!(),
    ") <> '' THEN 'unka:' || lower(",
    artist_name_expr!(),
    ") \
         ELSE 'unkd:' || album_dir_key(location_path) END \
  WHEN compilation = 1 THEN 'cmp:' || lower(trim(album)) \
  ELSE 'al:' || lower(trim(",
    album_artist_or_artist_expr!(),
    ")) || char(31) || lower(trim(album)) \
END"
);

/// アーティスト表示名の算出式。get_artists の GROUP BY と get_artist_albums の WHERE で
/// 同一に使うので、ALBUM_KEY_EXPR と同じくコンピレーションを特別扱いする:
/// - compilation=1 → 'Various Artists' (曲ごとのアーティストではなく 1 つへ巻き上げる)
/// - それ以外      → album_artist (空白のみは無効) → artist → '' (空文字)
///
/// どちらも無い曲は空文字の 1 グループ (= 「不明なアーティスト」。ラベルは表示側で付ける。
/// 実在の "Unknown Artist" という名前のアーティストと混ざらないよう文字列は埋めない)。
/// ALBUM_KEY_EXPR の `al:` 分岐と同じ優先順 (album_artist → artist) を保つこと。
const ARTIST_NAME_EXPR: &str = artist_name_expr!();

/// 不明なアルバムの album_key の接頭辞 (#281)。
/// - `unka:<アーティスト名>`: アルバムが空 かつ そのアーティスト (ARTIST_NAME_EXPR の束ね方)。
///   ALBUM_KEY_EXPR は小文字にした名前で作るが、get_album_tracks は大文字小文字を無視して引く
///   (以前の get_artist_albums が返した表示名そのままのキーも引ける)。名前が空の `unka:` は
///   旧版のキーで、「アルバムもアーティストも空の曲」全部を引く。
/// - `unkd:<親フォルダ>`: アルバムもアーティストも空の曲を、ファイルの親フォルダごとに分ける。
/// - `unk:`: 旧版のキー (アルバムが空の曲すべて)。今は作らないが、引けるように残す。
const UNKNOWN_ALBUM_OF_ARTIST_PREFIX: &str = "unka:";
const LEGACY_UNKNOWN_ALBUM_KEY: &str = "unk:";

/// 不明なアルバムをフォルダで分けるときのキー (`unkd:` の後ろ)。`location_path` の親フォルダを、
/// Windows の区切り (`\`) を `/` に、ASCII の大文字を小文字にそろえて返す
/// (`C:\Music\X` と `c:/music/x` は同じフォルダ)。パスが無い・区切りが無いときは空文字。
/// SQL からは `album_dir_key(location_path)` (`db::register_functions` で登録) で使う。
/// TS 版 (`albumDirKey`) と同じ規則にすること (`tests/vectors/album-key.json`)。
pub(crate) fn album_dir_key(location_path: &str) -> String {
    let normalized = location_path.replace('\\', "/").to_ascii_lowercase();
    match normalized.rfind('/') {
        Some(0) => "/".to_string(),
        Some(i) => normalized[..i].to_string(),
        None => String::new(),
    }
}

/// 表示用の親フォルダ (大文字小文字・区切りはパスのまま)。区切りが無ければ None。
/// `/api/albums` の `folderPath` (フォルダで分けた不明なアルバムの見出し) に使う。
pub(crate) fn parent_dir_display(location_path: &str) -> Option<String> {
    match location_path.rfind(['/', '\\']) {
        Some(0) => Some(location_path[..1].to_string()),
        Some(i) => Some(location_path[..i].to_string()),
        None => None,
    }
}

/// 大文字小文字のゆれを畳んだアーティスト束ねキー (ALBUM_KEY_EXPR の lower(...) と同じ方針)。
/// 表示名は ARTIST_NAME_EXPR 側で trim 済みなので lower() だけで足りる。
fn artist_key_expr() -> String {
    format!("lower({ARTIST_NAME_EXPR})")
}

/// `search_text` を **Rust 側で** 計算する。insert 経路で、まだ DB に行が無い段階の
/// 値から `search_text` を組み立てるのに使う。SQL 側 `SEARCH_TEXT_EXPR` と等価:
/// 各フィールドを Standard で fold し、NULL/None は空文字、改行 (`\n`) で連結する。
/// (SQL の `fold(NULL,2)` は NULL を返し `COALESCE` 相当に空へ倒れる ── ここでも None→"" と揃える。)
fn compute_search_text(fields: [Option<&str>; 6]) -> String {
    use crate::text_fold::{fold, FoldLevel};
    fields
        .iter()
        .map(|f| fold(f.unwrap_or(""), FoldLevel::Standard))
        .collect::<Vec<_>>()
        .join("\n")
}

/// genre 文字列をタグに分割する (仕様: ジャンルは空白区切りのタグ集合)。
/// 任意の空白に加え `;` `,` でも分割する (v0.18–v0.19 が `"; "` で保存した文字列の互換)。
/// `/` は区切りではない ("R&B/Soul" は 1 タグ)。空要素は捨てる。
/// フロント (`src/lib/genre.ts`) の分割規則と一致させること。
pub(crate) fn split_genre_tags(genre: &str) -> Vec<&str> {
    genre
        .split(|c: char| c.is_whitespace() || c == ';' || c == ',')
        .filter(|t| !t.is_empty())
        .collect()
}

/// 曲の `genre` が、`wanted` に書かれたタグを **すべて** 持つか (タグ単位の完全一致)。
/// 検索構文 `genre:` と API `?genre=` の判定はこれ 1 つ (SQL からは `has_genre_tag`)。
/// 規則は docs/genre/design.md §3、挙動は `tests/vectors/genre-match.json` で固定する。
///
/// - `genre` も `wanted` も [`split_genre_tags`] でタグに分ける (`/` は区切らない)。
///   名前が重なるだけの別ジャンル (`House` と `DeepHouse`) は一致しない。
/// - `wanted` が複数タグ (`"House Techno"`) なら全部を持つ曲だけ。タグを 1 つも含まなければ false。
/// - 大文字小文字・全角半角などの揺れは、他の検索と同じ fold レベルで無視する
///   (Off でも ASCII の大文字小文字は無視する。SQLite の LIKE / NOCASE と同じ)。
pub(crate) fn genre_has_tags(
    genre: &str,
    wanted: &str,
    level: crate::text_fold::FoldLevel,
) -> bool {
    let normalize = |tag: &str| match level {
        crate::text_fold::FoldLevel::Off => tag.to_ascii_lowercase(),
        _ => crate::text_fold::fold(tag, level),
    };
    let wanted: Vec<String> = split_genre_tags(wanted)
        .into_iter()
        .map(normalize)
        .collect();
    if wanted.is_empty() {
        return false;
    }
    let have: HashSet<String> = split_genre_tags(genre).into_iter().map(normalize).collect();
    wanted.iter().all(|tag| have.contains(tag))
}

/// `genre` 列に対するタグ単位一致の SQL 句 (`has_genre_tag` は `db::register_functions` で登録)。
/// `prefix` は tracks の別名 + ドット。値は必ずバインドする。
fn genre_tag_clause(
    prefix: &str,
    value: &str,
    level: crate::text_fold::FoldLevel,
) -> (String, rusqlite::types::Value) {
    (
        format!("has_genre_tag({prefix}genre, ?, {})", level.as_i64()),
        rusqlite::types::Value::Text(value.to_string()),
    )
}

/// タグを genre 文字列へ戻すときの区切り (フロントの GENRE_JOIN と同じ)。
const GENRE_JOIN: &str = " ";

/// 既存 genre 文字列に tag を追加。重複 (大小無視) は無視する。
/// 追加時は既存タグを空白 1 つで連結し直す (旧 `; ` 区切りもここで正規化される)。
fn merge_tag(current: &str, tag: &str) -> String {
    let tag = tag.trim();
    if tag.is_empty() {
        return current.to_string();
    }
    let mut tags = split_genre_tags(current);
    if tags.iter().any(|t| t.eq_ignore_ascii_case(tag)) {
        return current.to_string();
    }
    tags.push(tag);
    tags.join(GENRE_JOIN)
}

fn remove_tag(current: &str, tag: &str) -> String {
    let tag = tag.trim();
    split_genre_tags(current)
        .into_iter()
        .filter(|t| !t.eq_ignore_ascii_case(tag))
        .collect::<Vec<_>>()
        .join(GENRE_JOIN)
}

/// 実効 BPM (タグの BPM ?? 解析 BPM) の SQL 式。`prefix` は tracks の別名 + ドット。
/// タグの 0 は「未設定」とみなして解析値へ倒す。
/// 一覧のソート・`bpm:` 検索で使い、スマート条件 (`smart::effective_bpm`) と同じ定義にする。
/// prefix が空 (`FROM tracks` で別名なし) のときは相関サブクエリの track_id が
/// track_analysis 側に解決されてしまうので、`tracks.` で明示的に修飾する。
pub(crate) fn effective_bpm_expr(prefix: &str) -> String {
    let prefix = if prefix.is_empty() { "tracks." } else { prefix };
    format!(
        "COALESCE(NULLIF({prefix}bpm, 0), \
         (SELECT bpm FROM track_analysis WHERE track_id = {prefix}track_id))"
    )
}

/// UI 側の sortField → (DB カラム名, テキスト列か).
fn sort_field_to_column(sort_field: &str) -> Option<(&'static str, bool)> {
    match sort_field {
        "name" => Some(("name", true)),
        "artist" => Some(("artist", true)),
        "albumArtist" => Some(("album_artist", true)),
        "album" => Some(("album", true)),
        "genre" => Some(("genre", true)),
        "year" => Some(("year", false)),
        "rating" => Some(("rating", false)),
        "playCount" => Some(("play_count", false)),
        "bpm" => Some(("bpm", false)),
        "trackNumber" => Some(("track_number", false)),
        "totalTimeMs" => Some(("total_time_ms", false)),
        "dateAdded" => Some(("date_added", true)),
        "lastPlayed" => Some(("last_played", true)),
        // 技術メタデータ (#171)。
        "bitrate" => Some(("bitrate_kbps", false)),
        "sampleRate" => Some(("sample_rate_hz", false)),
        "bitDepth" => Some(("bit_depth", false)),
        "channels" => Some(("channels", false)),
        "fileSize" => Some(("file_size_bytes", false)),
        "codec" => Some(("codec", true)),
        _ => None,
    }
}

/// 読み (Sort 項目) を持つ表示列 → 読みの列 (#156)。
fn sort_column_for(col: &str) -> Option<&'static str> {
    match col {
        "name" => Some("sort_name"),
        "artist" => Some("sort_artist"),
        "album" => Some("sort_album"),
        "album_artist" => Some("sort_album_artist"),
        _ => None,
    }
}

/// 文字列列の並べ替えのキー式 (`COLLATE NATSORT` の前に置く)。読みを持つ列 (曲名・アーティスト・
/// アルバム・アルバムアーティスト) は `sort_key(読み, 表示値)` (#156。`db::register_functions`)、
/// それ以外は列そのもの。
fn text_sort_key_expr(prefix: &str, col: &str) -> String {
    match sort_column_for(col) {
        Some(sort_col) => format!("sort_key({prefix}{sort_col}, {prefix}{col})"),
        None => format!("{prefix}{col}"),
    }
}

/// アルバム粒度の ORDER BY 句を組み立てる。
/// SQL インジェクション防止のため sort_field/sort_order は match で固定文字列に変換する。
/// 全分岐の末尾に `album_key ASC` を足して並びを一意にする (build_order_by の track_id 相当)。
/// これが無いと同値のアルバムの相対順が未定義になり、LIMIT/OFFSET のページ間で
/// 重複・取りこぼしが起きる。`album_key` は get_albums の GROUP BY キーなので必ず一意。
fn album_order_by(sort_field: Option<&str>, sort_order: Option<&str>) -> String {
    let dir = if matches!(sort_order, Some("desc")) {
        "DESC"
    } else {
        "ASC"
    };
    // 空 (不明なアルバム / アーティスト) は方向によらず末尾 (フロントの cmpText と同じ)。
    // 名前は読み (#156) を考慮したキーで比べる。album_sort / album_artist_sort は album_agg_sql が
    // 集約する読み (アルバム内の曲の読みの MAX。Various Artists・不明なアルバムのフォルダは NULL)。
    const AA: &str = "sort_key(album_artist_sort, album_artist) COLLATE NATSORT";
    const AL: &str = "sort_key(album_sort, album) COLLATE NATSORT";
    let head = match sort_field {
        Some("albumArtist") => {
            format!("(album_artist = ''), {AA} {dir}, (album = ''), {AL} ASC")
        }
        Some("album") => format!("(album = ''), {AL} {dir}, (album_artist = ''), {AA} ASC"),
        Some("year") => format!("(year IS NULL), year {dir}, {AA} ASC, {AL} ASC"),
        Some("dateAdded") => {
            format!("(date_added IS NULL), date_added {dir}, {AA} ASC, {AL} ASC")
        }
        Some("rating") => format!("(rating IS NULL), rating {dir}, {AA} ASC, {AL} ASC"),
        Some("playCount") => format!("play_count {dir}, {AA} ASC, {AL} ASC"),
        _ => format!("(album_artist = ''), {AA} ASC, (album = ''), {AL} ASC"),
    };
    format!("{head}, album_key ASC")
}

/// アーティスト粒度の ORDER BY 句を組み立てる。
/// 受け付けるのは name / trackCount / albumCount のみで、それ以外 (List ビュー由来の
/// bpm など) は name に倒す。album_order_by と同様、全分岐の末尾に `artist_key ASC` を
/// 足して並びを一意にする (LIMIT/OFFSET のページ間で重複・取りこぼしが起きないため)。
fn artist_order_by(sort_field: Option<&str>, sort_order: Option<&str>) -> String {
    let dir = if matches!(sort_order, Some("desc")) {
        "DESC"
    } else {
        "ASC"
    };
    // 名前は読み (#156。get_artists_matching が集約する name_sort) を考慮したキーで比べる。
    const NAME: &str = "sort_key(name_sort, name) COLLATE NATSORT";
    let head = match sort_field {
        Some("trackCount") => format!("track_count {dir}, {NAME} ASC"),
        Some("albumCount") => format!("album_count {dir}, {NAME} ASC"),
        // 不明なアーティスト (空文字) は方向によらず末尾。
        _ => format!("(name = ''), {NAME} {dir}"),
    };
    format!("{head}, artist_key ASC")
}

/// アルバム集約 SELECT の共通部分 (get_albums / get_artist_albums で共有)。
/// `base_where` は集約の対象にする曲の条件 (`tracks` に対する WHERE の中身。全曲なら `1=1`)。
/// 曲数・カバー・合計時間などはこの範囲の曲だけで数える。
/// `filter` は base に対する WHERE 句 (空文字なら無条件)、`tail` は ORDER BY の後ろ
/// (LIMIT/OFFSET 句など)。base には album_key に加えて artist_key も載せるので、
/// 「あるアーティストのアルバム」を同じ集約ロジックのまま絞り込める。
fn album_agg_sql(base_where: &str, filter: &str, order_by: &str, tail: &str) -> String {
    format!(
        "WITH base AS (
              SELECT *,
                ({key}) AS album_key,
                ({artist}) AS artist_key,
                ({artist_name}) AS artist_name,
                ({artist_sort}) AS artist_sort,
                ROW_NUMBER() OVER (
                  PARTITION BY ({key})
                  ORDER BY file_exists DESC, (disc_number IS NULL), disc_number,
                           (track_number IS NULL), track_number, track_id
                ) AS rn
              FROM tracks
              WHERE {base_where}
            )
            SELECT * FROM (
            SELECT
              album_key,
              -- 不明なアルバム (unka: / unkd:) は空文字。ラベル (「不明なアルバム」) は表示側で付ける。
              coalesce(MAX(nullif(trim(album),'')), '')                         AS album,
              -- 不明なアルバム: アーティストごと (unka:) はそのアーティスト名、
              -- フォルダごと (unkd:) はアーティストが無いので空 (表示側でフォルダ名を出す)。
              -- (大文字小文字のゆれは代表曲 rn=1 の表記)
              CASE WHEN album_key LIKE 'unka:%' THEN MAX(CASE WHEN rn=1 THEN artist_name END)
                   WHEN album_key LIKE 'unkd:%' THEN ''
                   WHEN MAX(compilation) = 1
                     OR COUNT(DISTINCT lower(trim({aa_or_artist}))) > 1
                   THEN 'Various Artists'
                   ELSE MAX({aa_or_artist}) END AS album_artist,
              CASE WHEN album_key LIKE 'unk%' THEN 0 ELSE MAX(compilation) END   AS is_compilation,
              COUNT(*)                                                           AS track_count,
              MAX(CASE WHEN rn=1 THEN track_id END)                              AS cover_track_id,
              MAX(CASE WHEN rn=1 THEN location_path END)                         AS cover_location_path,
              MAX(CASE WHEN rn=1 THEN file_exists END)                           AS cover_file_exists,
              COALESCE(SUM(total_time_ms),0)                                     AS total_time_ms,
              MIN(year)                                                          AS year,
              MAX(date_added)                                                    AS date_added,
              MAX(rating)                                                        AS rating,
              COALESCE(SUM(play_count),0)                                        AS play_count,
              MIN(bpm)                                                           AS bpm_min,
              MAX(bpm)                                                           AS bpm_max,
              -- 並べ替え用の読み (#156。album_order_by が使う)。album_artist と同じ分岐で選ぶ。
              CASE WHEN album_key LIKE 'unk%' THEN NULL
                   ELSE MAX(nullif(trim(sort_album),'')) END                     AS album_sort,
              CASE WHEN album_key LIKE 'unka:%' THEN MAX(CASE WHEN rn=1 THEN artist_sort END)
                   WHEN album_key LIKE 'unkd:%' THEN NULL
                   WHEN MAX(compilation) = 1
                     OR COUNT(DISTINCT lower(trim({aa_or_artist}))) > 1
                   THEN NULL
                   ELSE MAX(artist_sort) END                                     AS album_artist_sort
            FROM base
            {filter}
            GROUP BY album_key
            ) AS agg
            ORDER BY {order_by}
            {tail}",
        key = ALBUM_KEY_EXPR,
        artist = artist_key_expr(),
        artist_name = ARTIST_NAME_EXPR,
        artist_sort = ARTIST_SORT_EXPR,
        aa_or_artist = ALBUM_ARTIST_OR_ARTIST_EXPR,
    )
}

/// album_agg_sql の 1 行を AlbumRow へ (列順は album_agg_sql の SELECT と一致させること)。
fn row_to_album_row(r: &rusqlite::Row) -> rusqlite::Result<AlbumRow> {
    Ok(AlbumRow {
        album_key: r.get(0)?,
        album: r.get(1)?,
        album_artist: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
        is_compilation: r.get::<_, i32>(3)? != 0,
        track_count: r.get(4)?,
        cover_track_id: r.get(5)?,
        cover_location_path: r.get(6)?,
        cover_file_exists: r.get::<_, Option<i32>>(7)?.unwrap_or(0) != 0,
        total_time_ms: r.get(8)?,
        year: r.get(9)?,
        date_added: r.get(10)?,
        rating: r.get(11)?,
        play_count: r.get(12)?,
        bpm_min: r.get(13)?,
        bpm_max: r.get(14)?,
    })
}

/// フィールド検索で使える「テキスト列」(部分一致) の別名 → 実カラム名。
/// ここに無いキーは通常のフリーテキストとして扱う。列名はこの表の右辺 (固定文字列) しか
/// SQL に埋めないため、インジェクションの余地は無い。
/// `genre:` はここに入れない: 部分一致ではなくタグ単位の一致 ([`genre_has_tags`])。
const TEXT_FIELDS: [(&str, &str); 5] = [
    ("artist", "artist"),
    ("album", "album"),
    ("albumartist", "album_artist"),
    ("album_artist", "album_artist"),
    ("comment", "comments"),
];

/// `search_text` 相当の式を、任意のテーブル別名付きで組み立てる。
/// `prefix` は "" (別名なし) か "t." のような別名 + ドット。
/// prefix が空のときは定数 `SEARCH_TEXT_EXPR` と完全に一致する (テストで保証)。
fn search_text_expr(prefix: &str) -> String {
    SEARCH_COLS
        .iter()
        .map(|c| format!("COALESCE(fold({prefix}{c},2),'')"))
        .collect::<Vec<_>>()
        .join("||char(10)||")
}

/// 検索クエリをトークンに分解する。空白区切りだが、二重引用符で囲まれた範囲は
/// 空白を含めて 1 トークンにまとめる (`artist:"daft punk"` → `artist:daft punk`)。
/// 引用符自体はトークンに残さない。閉じ引用符が無い場合は行末までを 1 トークンとみなす。
fn tokenize_query(query: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quote = false;
    for ch in query.chars() {
        match ch {
            '"' => in_quote = !in_quote,
            c if c.is_whitespace() && !in_quote => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// テキスト列 1 本に対する部分一致句。フリーテキスト検索と同じ fold レベルで畳むので、
/// `artist:サクラ` と `artist:さくら` が同じ結果になる (Standard 時)。
/// `col` は `TEXT_FIELDS` の右辺 (固定文字列) のみ。値は必ずバインドする。
fn text_like_clause(
    prefix: &str,
    col: &str,
    value: &str,
    level: crate::text_fold::FoldLevel,
) -> (String, rusqlite::types::Value) {
    use rusqlite::types::Value;
    match level {
        crate::text_fold::FoldLevel::Off => (
            format!("({prefix}{col} LIKE ?)"),
            Value::Text(format!("%{value}%")),
        ),
        _ => {
            let n = level.as_i64();
            (
                format!("(fold({prefix}{col}, {n}) LIKE ?)"),
                Value::Text(format!("%{}%", crate::text_fold::fold(value, level))),
            )
        }
    }
}

/// テキスト列 1 本に対する完全一致句 (`tag:` 用)。`text_like_clause` と同じ fold
/// レベルで両辺を畳むので大文字小文字を区別しない (Off 時は SQLite の NOCASE)。
/// `col` は固定文字列のみ。値は必ずバインドする。
fn text_eq_clause(
    col: &str,
    value: &str,
    level: crate::text_fold::FoldLevel,
) -> (String, rusqlite::types::Value) {
    use rusqlite::types::Value;
    match level {
        crate::text_fold::FoldLevel::Off => (
            format!("{col} = ? COLLATE NOCASE"),
            Value::Text(value.to_string()),
        ),
        _ => (
            format!("fold({col}, {}) = ?", level.as_i64()),
            Value::Text(crate::text_fold::fold(value, level)),
        ),
    }
}

/// "2015-2020" → (2015,2020)、"2018" → (2018,2018)。整数の単一値/範囲。
fn parse_int_range(s: &str) -> Option<(i64, i64)> {
    let s = s.trim();
    if let Some((a, b)) = s.split_once('-') {
        let lo: i64 = a.trim().parse().ok()?;
        let hi: i64 = b.trim().parse().ok()?;
        Some((lo.min(hi), lo.max(hi)))
    } else {
        let v: i64 = s.parse().ok()?;
        Some((v, v))
    }
}

/// `yes`/`no` 系の真偽値を解釈する。
fn parse_bool(s: &str) -> Option<bool> {
    match s.trim().to_ascii_lowercase().as_str() {
        "yes" | "y" | "true" | "1" | "on" => Some(true),
        "no" | "n" | "false" | "0" | "off" => Some(false),
        _ => None,
    }
}

/// Camelot キー `base` (例 "8A") とハーモニックに互換なキーを、Camelot ホイール
/// 24 キーから列挙する。判定は analyzer::similarity::camelot_compatible をそのまま
/// 使う (同番号 = 同キー/平行調、隣接番号 ±1 で同種、環状)。
/// `base` が Camelot として解釈できなければ None。
fn compatible_camelot_keys(base: &str) -> Option<Vec<String>> {
    use crate::analyzer::similarity::{camelot_compatible, parse_camelot};
    // Camelot / Open Key / Classic のいずれの表記でも受け付ける。
    let base = crate::analyzer::similarity::normalize_key_to_camelot(base)?;
    parse_camelot(&base)?;
    let keys: Vec<String> = (1..=12u8)
        .flat_map(|n| ["A", "B"].map(move |m| format!("{n}{m}")))
        .filter(|k| camelot_compatible(&base, k))
        .collect();
    if keys.is_empty() {
        None
    } else {
        Some(keys)
    }
}

/// 検索トークンがフィールド指定 (`bpm:` `key:` `energy:` `artist:` `album:` `albumartist:`
/// `genre:` `year:` `rating:` `comment:` `analyzed:` `missing:` `tag:`) なら (SQL 句, バインド値) を返す。
/// `key:` は Camelot (8A) / Open Key (1m) / Classic (Am, F#m, Db) のどれでも指定でき、
/// `key:compat:8A` の形でハーモニック互換キー一括指定もできる。
/// 解釈できないキー/値なら None を返し、呼び出し側でフリーテキストとして扱う。
/// `prefix` は tracks テーブルの別名 + ドット ("tracks." / "t.")。
/// SQL に埋め込むのは固定文字列だけで、ユーザー入力は必ずバインドする。
fn parse_field_filter(
    tok: &str,
    level: crate::text_fold::FoldLevel,
    prefix: &str,
) -> Option<(String, Vec<rusqlite::types::Value>)> {
    use rusqlite::types::Value;
    let (kind, val) = tok.split_once(':')?;
    let kind = kind.to_ascii_lowercase();
    if let Some((_, col)) = TEXT_FIELDS.iter().find(|(k, _)| *k == kind) {
        let v = val.trim();
        if v.is_empty() {
            return None;
        }
        let (clause, bind) = text_like_clause(prefix, col, v, level);
        return Some((clause, vec![bind]));
    }
    match kind.as_str() {
        // ジャンルはタグ単位の完全一致 (docs/genre/design.md §3)。タグを含まない値は
        // フィールド指定として扱わない (ほかのテキスト項目の空の値と同じ)。
        "genre" => {
            if split_genre_tags(val).is_empty() {
                return None;
            }
            let (clause, bind) = genre_tag_clause(prefix, val, level);
            Some((clause, vec![bind]))
        }
        "bpm" => {
            let (lo, hi) = parse_range(val, 2.0)?;
            Some((
                // 実効 BPM (タグ ?? 解析値)。
                format!("({} BETWEEN ? AND ?)", effective_bpm_expr(prefix)),
                vec![Value::Real(lo), Value::Real(hi)],
            ))
        }
        "key" => {
            let raw_key = val.trim();
            if raw_key.is_empty() {
                return None;
            }
            // 実効キー = 手動上書き (tracks.key_camelot_user) ?? 解析値 (#172)。
            // 上書きは未解析の曲にも付けられるので、解析行が無くても拾えるよう相関サブクエリで引く。
            let effective = format!(
                "UPPER(COALESCE({prefix}key_camelot_user, \
                 (SELECT key_camelot FROM track_analysis WHERE track_id = {prefix}track_id)))"
            );
            // `key:compat:8A` — 8A とハーモニックに繋がるキー全部 (同キー / 平行調 /
            // ホイール ±1) を IN (...) で並べる。
            if raw_key.len() >= 7 && raw_key[..7].eq_ignore_ascii_case("compat:") {
                let keys = compatible_camelot_keys(&raw_key[7..])?;
                let holes = vec!["?"; keys.len()].join(",");
                return Some((
                    format!("({effective} IN ({holes}))"),
                    keys.into_iter().map(Value::Text).collect(),
                ));
            }
            // Camelot / Open Key / Classic を Camelot に正規化。解釈できない値は
            // 従来どおり大文字化した生値で比較する (何にも一致しない)。
            let k = crate::analyzer::similarity::normalize_key_to_camelot(raw_key)
                .unwrap_or_else(|| raw_key.to_uppercase());
            Some((format!("({effective} = ?)"), vec![Value::Text(k)]))
        }
        "energy" => {
            let (lo, hi) = parse_energy_range(val)?;
            Some((
                format!(
                    "{prefix}track_id IN (SELECT track_id FROM track_analysis WHERE energy BETWEEN ? AND ?)"
                ),
                vec![Value::Real(lo), Value::Real(hi)],
            ))
        }
        "year" => {
            let (lo, hi) = parse_int_range(val)?;
            Some((
                format!("({prefix}year BETWEEN ? AND ?)"),
                vec![Value::Integer(lo), Value::Integer(hi)],
            ))
        }
        "rating" => {
            let (lo, hi) = crate::rating::parse_star_range(val)?;
            Some((
                format!("(COALESCE({prefix}rating, 0) BETWEEN ? AND ?)"),
                vec![Value::Integer(lo), Value::Integer(hi)],
            ))
        }
        "analyzed" => {
            let yes = parse_bool(val)?;
            let op = if yes { "EXISTS" } else { "NOT EXISTS" };
            Some((
                format!(
                    "{op} (SELECT 1 FROM track_analysis a WHERE a.track_id = {prefix}track_id)"
                ),
                Vec::new(),
            ))
        }
        // missing:yes → 実ファイルが見つからない (リンク切れ) 曲、missing:no → ある曲。
        // file_exists は取り込み時とリンク切れ再チェックで更新される。
        "missing" => {
            let yes = parse_bool(val)?;
            let op = if yes { "=" } else { "<>" };
            Some((
                format!("(COALESCE({prefix}file_exists, 1) {op} 0)"),
                Vec::new(),
            ))
        }
        // tag:bridge → value 一致 (namespace 問わず)
        // tag:mood:dreamy → namespace + value 一致 (最初の ':' 以降を再度 parse)
        "tag" => {
            let rest = val.trim();
            if rest.is_empty() {
                return None;
            }
            let (ns_part, val_part) = match rest.split_once(':') {
                Some((ns, v)) => (Some(ns.trim()), v.trim()),
                None => (None, rest),
            };
            if val_part.is_empty() {
                return None;
            }
            let mut conds = String::new();
            let mut binds = Vec::new();
            if let Some(ns) = ns_part {
                let (c, b) = text_eq_clause("g.namespace", ns, level);
                conds.push_str(&format!(" AND {c}"));
                binds.push(b);
            }
            let (c, b) = text_eq_clause("g.value", val_part, level);
            conds.push_str(&format!(" AND {c}"));
            binds.push(b);
            Some((
                format!(
                    "EXISTS (SELECT 1 FROM track_tags tt JOIN tags g ON g.id = tt.tag_id \
                     WHERE tt.track_id = {prefix}track_id{conds})"
                ),
                binds,
            ))
        }
        _ => None,
    }
}

/// 検索クエリを WHERE 句の断片 (AND 結合前) とバインド値に変換する。
/// フィールド指定トークンはそれぞれの絞り込みに、それ以外はフリーテキストの
/// 部分一致になる。ライブラリ検索とプレイリスト内検索で同じ構文を共有するため、
/// テーブル別名 `prefix` を引数で受ける。
pub(super) fn build_search_clauses(
    query: &str,
    level: crate::text_fold::FoldLevel,
    prefix: &str,
) -> (Vec<String>, Vec<rusqlite::types::Value>) {
    use rusqlite::types::Value;
    let mut clauses: Vec<String> = Vec::new();
    let mut bind: Vec<Value> = Vec::new();
    for tok in tokenize_query(query) {
        if let Some((clause, mut binds)) = parse_field_filter(&tok, level, prefix) {
            clauses.push(clause);
            bind.append(&mut binds);
            continue;
        }
        match level {
            // 高速パス (既定): 事前計算済みの `search_text` (Standard で fold 済みの
            // 6 列連結) 1 列だけを LIKE で見る。クエリ時の fold() UDF 呼び出しと
            // 6 列 OR が消え、数万曲でも 1 列スキャンで済む。トークンも Standard で畳む。
            // search_text が NULL の行 (バックフィル前 / 直 SQL 挿入など) のみ、安全網として
            // その場で search_text 相当の式を評価する。通常は COALESCE が短絡し fold は走らない。
            crate::text_fold::FoldLevel::Standard => {
                let pat = format!(
                    "%{}%",
                    crate::text_fold::fold(&tok, crate::text_fold::FoldLevel::Standard)
                );
                bind.push(Value::Text(pat));
                clauses.push(format!(
                    "(COALESCE({prefix}search_text, {expr}) LIKE ?)",
                    expr = search_text_expr(prefix)
                ));
            }
            // Off: 従来どおり `col LIKE ?` に生トークンの `%..%` をバインド。
            crate::text_fold::FoldLevel::Off => {
                let pat = format!("%{}%", tok);
                let group = SEARCH_COLS
                    .iter()
                    .map(|c| {
                        bind.push(Value::Text(pat.clone()));
                        format!("{prefix}{c} LIKE ?")
                    })
                    .collect::<Vec<_>>()
                    .join(" OR ");
                clauses.push(format!("({})", group));
            }
            // Light: search_text は Standard 固定なので使えない。列側を `fold(col, 1)` で
            // 畳み、パターンも Rust 側で Light に畳んでからバインドする従来パス。
            crate::text_fold::FoldLevel::Light => {
                let pat = format!("%{}%", crate::text_fold::fold(&tok, level));
                let n = level.as_i64();
                let group = SEARCH_COLS
                    .iter()
                    .map(|c| {
                        bind.push(Value::Text(pat.clone()));
                        format!("fold({prefix}{c}, {n}) LIKE ?")
                    })
                    .collect::<Vec<_>>()
                    .join(" OR ");
                clauses.push(format!("({})", group));
            }
        }
    }
    (clauses, bind)
}

/// "120-128" → (120,128)、"128" → (128-pad, 128+pad)。
fn parse_range(s: &str, pad: f64) -> Option<(f64, f64)> {
    let s = s.trim();
    if let Some((a, b)) = s.split_once('-') {
        let lo: f64 = a.trim().parse().ok()?;
        let hi: f64 = b.trim().parse().ok()?;
        Some((lo.min(hi), lo.max(hi)))
    } else {
        let v: f64 = s.parse().ok()?;
        Some((v - pad, v + pad))
    }
}

/// energy はパーセント(>1)を 0..1 に正規化。範囲 or 単一値(±0.05)。
fn parse_energy_range(s: &str) -> Option<(f64, f64)> {
    let norm = |x: f64| if x > 1.0 { x / 100.0 } else { x };
    let s = s.trim();
    if let Some((a, b)) = s.split_once('-') {
        let lo = norm(a.trim().parse().ok()?);
        let hi = norm(b.trim().parse().ok()?);
        Some((lo.min(hi), lo.max(hi)))
    } else {
        let v = norm(s.parse::<f64>().ok()?);
        Some(((v - 0.05).max(0.0), (v + 0.05).min(1.0)))
    }
}

/// 「値なしを末尾に置く」ソートキー (`ORDER BY` の先頭に置く真偽式)。
/// 文字列列は NULL・空文字・空白のみを値なしとみなし、数値列は NULL のみ。
fn missing_last(key: &str, is_text: bool) -> String {
    if is_text {
        format!("(NULLIF(TRIM({key}), '') IS NULL)")
    } else {
        format!("({key} IS NULL)")
    }
}

/// ORDER BY 句を組み立てる。NULL は常に最後、最終的に track_id でタイブレーク。
/// `prefix` は JOIN 時のテーブル別名 ("t." など)。`default` は sort_field が無効な時に丸ごと使う句。
///
/// アルバムをまたぐ系のソート (artist / albumArtist / album) では、同一アルバム内を
/// disc番号 → トラック番号 → 曲名 の自然順 (= ディスクの収録順) で並べる。これが無いと
/// 同一アルバム内が曲名順になってしまう (#sort tie-break)。曲順は主キーの昇降に依らず常に昇順。
pub(super) fn build_order_by(
    sort_field: Option<&str>,
    sort_order: Option<&str>,
    prefix: &str,
    default: &str,
) -> String {
    let Some((col, is_text)) = sort_field.and_then(sort_field_to_column) else {
        return default.to_string();
    };
    let dir = if matches!(sort_order, Some("desc")) {
        "DESC"
    } else {
        "ASC"
    };
    // 文字列は自然順 ("Song 2" < "Song 10"、大文字小文字は区別しない。D10)。
    let collate = if is_text { " COLLATE NATSORT" } else { "" };

    // 主キー (値なしは方向によらず最後)。bpm は実効 BPM (タグ ?? 解析値) で並べる。
    // 文字列列は NULL に加えて空文字・空白のみも「値なし」とみなす (コンピレーションの
    // 空アルバムアーティストは API で消すと '' になる。album_order_by / フロントの cmpText と同じ)。
    // 値なしの判定は表示値で行い、並びは読み (#156) を考慮したキーで決める。
    let key = if col == "bpm" {
        effective_bpm_expr(prefix)
    } else {
        format!("{prefix}{col}")
    };
    let order_key = if is_text {
        text_sort_key_expr(prefix, col)
    } else {
        key.clone()
    };
    let mut order = format!(
        "{}, {order_key}{collate} {dir}",
        missing_last(&key, is_text)
    );

    // アルバム文脈のソートだけ、収録順のタイブレークを足す (主キーと同じ列はスキップ)。
    if matches!(
        sort_field,
        Some("artist") | Some("albumArtist") | Some("album")
    ) {
        for tb in ["album", "disc_number", "track_number", "name"] {
            if tb == col {
                continue;
            }
            let tb_is_text = tb == "album" || tb == "name";
            let tb_collate = if tb_is_text { " COLLATE NATSORT" } else { "" };
            let tb_key = format!("{prefix}{tb}");
            let tb_order_key = if tb_is_text {
                text_sort_key_expr(prefix, tb)
            } else {
                tb_key.clone()
            };
            order.push_str(&format!(
                ", {}, {tb_order_key}{tb_collate} ASC",
                missing_last(&tb_key, tb_is_text)
            ));
        }
    }

    // 最終タイブレーク (安定化)。
    order.push_str(&format!(", {prefix}track_id ASC"));
    order
}

/// ライブラリ / 検索の一覧の既定の並び (sort_field が無い・無効なとき)。同名の曲の相対順が
/// 決まらないとページ間で重複・取りこぼしが起きるので、track_id で一意にする。
const LIBRARY_DEFAULT_ORDER: &str = "sort_key(sort_name, name) COLLATE NATSORT ASC, track_id ASC";

/// アルバム表示の対象範囲。既定 (どちらも None) はライブラリ全体。
#[derive(Debug, Default, Clone, Copy)]
pub struct AlbumScope<'a> {
    /// ライブラリ検索と同じ DSL。None・空なら絞らない。
    pub query: Option<&'a str>,
    /// このプレイリスト (スマート含む) の曲だけ。
    pub playlist_id: Option<i64>,
}

impl Database {
    /// XML マージ全体を包むトランザクションを開始する。
    pub fn begin_import(&self) -> Result<()> {
        self.conn.execute_batch("BEGIN TRANSACTION;")?;
        Ok(())
    }

    pub fn finish_import(&self) -> Result<()> {
        // XML の整数 ID が衝突して再採番された場合に、永続 ID から派生キャッシュを張り直す。
        // 未接続の解析行も残し、後のインポートで同じ曲が来れば接続できるようにする。
        self.conn.execute_batch(
            "UPDATE track_analysis
             SET track_id = (
                 SELECT tracks.track_id
                 FROM tracks
                 WHERE tracks.persistent_id = track_analysis.persistent_id
             );
             COMMIT;",
        )?;
        Ok(())
    }

    /// XML トラックを persistent_id 優先・location 補助でマージし、実際の DB track_id を返す。
    pub fn insert_track(
        &self,
        raw: &RawTrack,
        location_path: &str,
        file_exists: bool,
        imported_persistent_ids: &mut HashSet<String>,
        claimed_track_ids: &mut HashSet<i64>,
    ) -> Result<i64> {
        let xml_track_id = raw.get_int("Track ID").unwrap_or(0);
        let supplied_persistent_id = raw.get_str("Persistent ID").filter(|id| !id.is_empty());
        let mut matched = if let Some(persistent_id) = supplied_persistent_id {
            if imported_persistent_ids.insert(persistent_id.to_string()) {
                let candidate = self
                    .conn
                    .query_row(
                        "SELECT track_id, date_modified, location_path
                         FROM tracks WHERE persistent_id = ?1",
                        [persistent_id],
                        |row| {
                            Ok((
                                row.get::<_, i64>(0)?,
                                row.get::<_, Option<String>>(1)?,
                                row.get::<_, Option<String>>(2)?,
                            ))
                        },
                    )
                    .optional()?;
                candidate.filter(|(track_id, _, _)| !claimed_track_ids.contains(track_id))
            } else {
                None
            }
        } else {
            None
        };

        // PID が欠損・重複・未一致なら、同一取り込み内で未使用の location を補助キーにする。
        if matched.is_none() {
            let location_raw = raw.get_str("Location").unwrap_or("");
            let mut stmt = self.conn.prepare(
                "SELECT track_id, date_modified, location_path
                 FROM tracks
                 WHERE (?1 <> '' AND location_raw = ?1)
                    OR (?2 <> '' AND location_path = ?2)
                 ORDER BY track_id",
            )?;
            let mut rows = stmt.query(params![location_raw, location_path])?;
            while let Some(row) = rows.next()? {
                let track_id = row.get::<_, i64>(0)?;
                if !claimed_track_ids.contains(&track_id) {
                    matched = Some((
                        track_id,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, Option<String>>(2)?,
                    ));
                    break;
                }
            }
        }

        // 検索高速パス用の正規化済みテキスト (compute_search_text が単一の真実の源)。
        let search_text = compute_search_text([
            raw.get_str("Name"),
            raw.get_str("Artist"),
            raw.get_str("Album"),
            raw.get_str("Album Artist"),
            raw.get_str("Genre"),
            raw.get_str("Comments"),
        ]);

        // iTunes XML の技術情報 (#171)。0 以下は欠損扱い。Kind はコーデック名へ寄せる。
        let positive = |key: &str| raw.get_int(key).filter(|&n| n > 0);
        let xml_bitrate = positive("Bit Rate");
        let xml_sample_rate = positive("Sample Rate");
        let xml_size = positive("Size");
        let xml_codec = raw
            .get_str("Kind")
            .and_then(crate::metadata::tech::codec_from_itunes_kind);
        let xml_grouping = raw.get_str("Grouping").filter(|g| !g.trim().is_empty());
        // 並べ替え用の読み (#156)。空白のみは欠損扱い。
        let xml_sort = |key: &str| {
            raw.get_str(key)
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_string)
        };
        let xml_sort_name = xml_sort("Sort Name");
        let xml_sort_artist = xml_sort("Sort Artist");
        let xml_sort_album = xml_sort("Sort Album");
        let xml_sort_album_artist = xml_sort("Sort Album Artist");

        if let Some((track_id, local_modified, local_path)) = matched {
            claimed_track_ids.insert(track_id);
            let xml_modified = raw
                .get_date("Date Modified")
                .and_then(|value| DateTime::parse_from_rfc3339(value).ok());
            let local_modified = local_modified
                .as_deref()
                .and_then(|value| DateTime::parse_from_rfc3339(value).ok());

            // XML の更新日時が厳密に新しい時だけ、XML 管轄のメタデータを更新する。
            // rating 等のアプリ管轄フィールドはこの UPDATE に含めない。
            let xml_is_newer = match (xml_modified.as_ref(), local_modified.as_ref()) {
                (Some(xml), Some(local)) => xml > local,
                (Some(_), None) => true,
                _ => false,
            };
            if xml_is_newer {
                self.conn.execute(
                    "UPDATE tracks SET
                         name = ?1, artist = ?2, album_artist = ?3, composer = ?4,
                         album = ?5, genre = ?6, year = ?7, bpm = ?8, comments = ?9,
                         total_time_ms = ?10, track_number = ?11, track_count = ?12,
                         disc_number = ?13, disc_count = ?14, compilation = ?15,
                         track_type = ?16, date_added = ?17, date_modified = ?18,
                         search_text = ?19, grouping = ?21,
                         sort_name = ?22, sort_artist = ?23, sort_album = ?24,
                         sort_album_artist = ?25
                     WHERE track_id = ?20",
                    params![
                        raw.get_str("Name"),
                        raw.get_str("Artist"),
                        raw.get_str("Album Artist"),
                        raw.get_str("Composer"),
                        raw.get_str("Album"),
                        raw.get_str("Genre"),
                        raw.get_int("Year"),
                        raw.get_int("BPM"),
                        raw.get_str("Comments"),
                        raw.get_int("Total Time"),
                        raw.get_int("Track Number"),
                        raw.get_int("Track Count"),
                        raw.get_int("Disc Number"),
                        raw.get_int("Disc Count"),
                        raw.get_bool("Compilation") as i32,
                        raw.get_str("Track Type"),
                        raw.get_date("Date Added"),
                        raw.get_date("Date Modified"),
                        search_text,
                        track_id,
                        xml_grouping,
                        xml_sort_name,
                        xml_sort_artist,
                        xml_sort_album,
                        xml_sort_album_artist,
                    ],
                )?;
            }

            // 技術メタデータ (#171) は未取得 (NULL) の列だけ XML の値で埋める。
            // 実ファイルから読んだ値の方が正確なので上書きはしない。
            // グルーピング・並べ替え用の読み (#156) も未設定 (NULL/空) のときだけ XML の値で埋める
            // (XML が新しくない再取り込みでも既存ライブラリに後付けできるように)。
            self.conn.execute(
                "UPDATE tracks SET
                     bitrate_kbps = COALESCE(bitrate_kbps, ?1),
                     sample_rate_hz = COALESCE(sample_rate_hz, ?2),
                     file_size_bytes = COALESCE(file_size_bytes, ?3),
                     codec = COALESCE(codec, ?4),
                     grouping = COALESCE(NULLIF(grouping, ''), ?6),
                     sort_name = COALESCE(NULLIF(sort_name, ''), ?7),
                     sort_artist = COALESCE(NULLIF(sort_artist, ''), ?8),
                     sort_album = COALESCE(NULLIF(sort_album, ''), ?9),
                     sort_album_artist = COALESCE(NULLIF(sort_album_artist, ''), ?10)
                 WHERE track_id = ?5",
                params![
                    xml_bitrate,
                    xml_sample_rate,
                    xml_size,
                    xml_codec,
                    track_id,
                    xml_grouping,
                    xml_sort_name,
                    xml_sort_artist,
                    xml_sort_album,
                    xml_sort_album_artist,
                ],
            )?;

            // 整理済みのローカルファイルが現在も存在する場合だけ、アプリ側の場所を正とする。
            let local_file_exists = local_path
                .as_deref()
                .filter(|path| !path.trim().is_empty())
                .is_some_and(|path| Path::new(path).exists());
            if local_file_exists {
                self.conn.execute(
                    "UPDATE tracks SET file_exists = 1 WHERE track_id = ?1",
                    [track_id],
                )?;
            } else {
                self.conn.execute(
                    "UPDATE tracks
                     SET location_raw = ?1, location_path = ?2, file_exists = ?3
                     WHERE track_id = ?4",
                    params![
                        raw.get_str("Location"),
                        location_path,
                        file_exists as i32,
                        track_id,
                    ],
                )?;
            }

            return Ok(track_id);
        }

        let mut attempt = 0;
        loop {
            let track_id: i64 = if self.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM tracks WHERE track_id = ?1)",
                [xml_track_id],
                |row| row.get(0),
            )? {
                self.conn.query_row(
                    "SELECT COALESCE(MAX(track_id), 0) + 1 FROM tracks",
                    [],
                    |row| row.get(0),
                )?
            } else {
                xml_track_id
            };
            let persistent_id = super::persistent_id_for_insert(
                &self.conn,
                "tracks",
                supplied_persistent_id,
                track_id as u64,
            )?;
            match self.conn.execute(
                "INSERT INTO tracks (track_id, persistent_id, name, artist, album_artist, composer,
                 album, genre, year, rating, play_count, skip_count, total_time_ms,
                 date_added, date_modified, bpm, comments, location_raw, location_path,
                 track_type, disabled, compilation, disc_number, disc_count,
                 track_number, track_count, file_exists, last_played, search_text,
                 bitrate_kbps, sample_rate_hz, file_size_bytes, codec, grouping,
                 sort_name, sort_artist, sort_album, sort_album_artist)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?24,?25,?26,?27,?28,?29,?30,?31,?32,?33,?34,?35,?36,?37,?38)",
                params![
                    track_id,
                    persistent_id,
                    raw.get_str("Name"),
                    raw.get_str("Artist"),
                    raw.get_str("Album Artist"),
                    raw.get_str("Composer"),
                    raw.get_str("Album"),
                    raw.get_str("Genre"),
                    raw.get_int("Year"),
                    raw.get_int("Rating"),
                    raw.get_int("Play Count").unwrap_or(0),
                    raw.get_int("Skip Count").unwrap_or(0),
                    raw.get_int("Total Time"),
                    raw.get_date("Date Added"),
                    raw.get_date("Date Modified"),
                    raw.get_int("BPM"),
                    raw.get_str("Comments"),
                    raw.get_str("Location"),
                    location_path,
                    raw.get_str("Track Type"),
                    raw.get_bool("Disabled") as i32,
                    raw.get_bool("Compilation") as i32,
                    raw.get_int("Disc Number"),
                    raw.get_int("Disc Count"),
                    raw.get_int("Track Number"),
                    raw.get_int("Track Count"),
                    file_exists as i32,
                    raw.get_date("Play Date UTC"),
                    search_text,
                    xml_bitrate,
                    xml_sample_rate,
                    xml_size,
                    xml_codec,
                    xml_grouping,
                    xml_sort_name,
                    xml_sort_artist,
                    xml_sort_album,
                    xml_sort_album_artist,
                ],
            ) {
                Ok(_) => {
                    claimed_track_ids.insert(track_id);
                    return Ok(track_id);
                }
                Err(err) if super::should_retry_constraint(&err, attempt) => {
                    attempt += 1;
                }
                Err(err) => return Err(err),
            }
        }
    }

    /// 新規トラックを挿入し、割り当てられた track_id を返す。
    /// 主に CD リッピング・ファイル取り込みで使用。
    #[allow(clippy::too_many_arguments)]
    pub fn add_imported_track(
        &self,
        name: Option<&str>,
        artist: Option<&str>,
        album_artist: Option<&str>,
        album: Option<&str>,
        genre: Option<&str>,
        year: Option<i64>,
        track_number: Option<i64>,
        track_count: Option<i64>,
        disc_number: Option<i64>,
        disc_count: Option<i64>,
        total_time_ms: Option<i64>,
        location_path: &str,
        location_url: &str,
    ) -> Result<i64> {
        let now = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();

        // 検索高速パス用の正規化済みテキスト (comments は取り込み時に無いので None)。
        let search_text = compute_search_text([name, artist, album, album_artist, genre, None]);

        let mut attempt = 0;
        loop {
            let next_id: i64 = self.conn.query_row(
                "SELECT COALESCE(MAX(track_id), 0) + 1 FROM tracks",
                [],
                |r| r.get(0),
            )?;
            let persistent_id =
                super::generate_unique_persistent_id(&self.conn, "tracks", next_id as u64)?;
            match self.conn.execute(
                "INSERT INTO tracks (track_id, persistent_id, name, artist, album_artist, album, genre,
                                     year, track_number, track_count, disc_number, disc_count,
                                     total_time_ms, date_added, location_raw, location_path,
                                     track_type, file_exists, search_text)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, 'File', 1, ?17)",
                params![
                    next_id,
                    persistent_id,
                    name,
                    artist,
                    album_artist,
                    album,
                    genre,
                    year,
                    track_number,
                    track_count,
                    disc_number,
                    disc_count,
                    total_time_ms,
                    now,
                    location_url,
                    location_path,
                    search_text,
                ],
            ) {
                Ok(_) => return Ok(next_id),
                Err(err) if super::should_retry_constraint(&err, attempt) => {
                    attempt += 1;
                }
                Err(err) => return Err(err),
            }
        }
    }

    /// federation upload 用。クライアントが持つ persistent ID を変更せずに新規曲を追加する。
    /// 呼び出し側は PID の形式検証と既存行の冪等判定を済ませてから呼ぶ。
    #[allow(clippy::too_many_arguments)]
    pub fn add_imported_track_with_persistent_id(
        &self,
        persistent_id: &str,
        name: Option<&str>,
        artist: Option<&str>,
        album_artist: Option<&str>,
        composer: Option<&str>,
        album: Option<&str>,
        genre: Option<&str>,
        year: Option<i64>,
        bpm: Option<i64>,
        comments: Option<&str>,
        track_number: Option<i64>,
        track_count: Option<i64>,
        disc_number: Option<i64>,
        disc_count: Option<i64>,
        compilation: bool,
        rating: Option<i64>,
        total_time_ms: Option<i64>,
        location_path: &str,
        location_url: &str,
    ) -> Result<i64> {
        let now = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();
        let search_text = compute_search_text([name, artist, album, album_artist, genre, comments]);

        let mut attempt = 0;
        loop {
            let next_id: i64 = self.conn.query_row(
                "SELECT COALESCE(MAX(track_id), 0) + 1 FROM tracks",
                [],
                |row| row.get(0),
            )?;
            match self.conn.execute(
                "INSERT INTO tracks
                    (track_id, persistent_id, name, artist, album_artist, composer, album, genre,
                     year, rating, total_time_ms, date_added, bpm, comments, location_raw,
                     location_path, track_type, compilation, track_number, track_count,
                     disc_number, disc_count, file_exists, search_text)
                 VALUES
                    (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14,
                     ?15, ?16, 'File', ?17, ?18, ?19, ?20, ?21, 1, ?22)",
                params![
                    next_id,
                    persistent_id,
                    name,
                    artist,
                    album_artist,
                    composer,
                    album,
                    genre,
                    year,
                    rating,
                    total_time_ms,
                    now,
                    bpm,
                    comments,
                    location_url,
                    location_path,
                    compilation as i32,
                    track_number,
                    track_count,
                    disc_number,
                    disc_count,
                    search_text,
                ],
            ) {
                Ok(_) => return Ok(next_id),
                Err(err) if super::should_retry_constraint(&err, attempt) => {
                    // track_id の同時採番衝突だけ再試行する。PID 衝突は上書きしない。
                    let pid_exists: bool = self.conn.query_row(
                        "SELECT EXISTS(SELECT 1 FROM tracks WHERE persistent_id = ?1)",
                        [persistent_id],
                        |row| row.get(0),
                    )?;
                    if pid_exists {
                        return Err(err);
                    }
                    attempt += 1;
                }
                Err(err) => return Err(err),
            }
        }
    }

    /// 既存行の `search_text` を、現在の name/artist/album/album_artist/genre/comments から
    /// 再計算する。SQL 側 `SEARCH_TEXT_EXPR` (= Rust 側 compute_search_text と等価) を使い、
    /// どの列が変わっても確実に正しい値へ更新できる。検索対象列を変える全 UPDATE 経路から呼ぶ。
    pub(super) fn recompute_search_text(&self, track_id: i64) -> Result<()> {
        self.conn.execute(
            &format!(
                "UPDATE tracks SET search_text = {expr} WHERE track_id = ?1",
                expr = SEARCH_TEXT_EXPR,
            ),
            params![track_id],
        )?;
        Ok(())
    }

    pub fn get_tracks(
        &self,
        limit: i64,
        offset: i64,
        sort_field: Option<&str>,
        sort_order: Option<&str>,
    ) -> Result<Vec<Track>> {
        self.search_tracks_with_genre("", None, limit, offset, sort_field, sort_order)
    }

    /// 空白区切りの各トークンを AND で結合した検索。
    /// フィールド指定 (`artist:` `album:` `albumartist:` `genre:` `year:` `rating:`
    /// `comment:` `analyzed:` `missing:` `bpm:` `key:` `energy:`) はその条件に、それ以外は
    /// name/artist/album/album_artist/genre/comments のいずれかへの部分一致 (OR) になり、
    /// トークン同士は AND。値は `artist:"daft punk"` のように引用符で囲める。
    pub fn search_tracks(
        &self,
        query: &str,
        limit: i64,
        offset: i64,
        sort_field: Option<&str>,
        sort_order: Option<&str>,
    ) -> Result<Vec<Track>> {
        self.search_tracks_with_genre(query, None, limit, offset, sort_field, sort_order)
    }

    /// [`Self::search_tracks`] に、ジャンルのタグ単位一致 (`genre_tags` のタグをすべて持つ曲) を
    /// AND で足したもの。API の `?genre=` 用で、検索構文の `genre:` と同じ判定
    /// (`has_genre_tag`) を使う。`query` が空ならジャンルだけで絞る。
    pub fn search_tracks_with_genre(
        &self,
        query: &str,
        genre_tags: Option<&str>,
        limit: i64,
        offset: i64,
        sort_field: Option<&str>,
        sort_order: Option<&str>,
    ) -> Result<Vec<Track>> {
        // ID 先行: 並べ替えは (並びのキー, track_id) だけで行い、そのページの ID を決めてから行を引く。
        // 全列を並べ替えると、深い OFFSET のページほど遅くなる。表示順の ID 列は書き込みがあるまで
        // 使い回すので、2 ページ目以降は並べ替えもしない (docs/library-list/design.md §3)。
        let ids = self.ordered_track_ids(query, genre_tags, sort_field, sort_order)?;
        self.get_tracks_by_ids(super::list_cache::page(&ids, limit, offset))
    }

    /// ライブラリ / 検索の一覧の track_id を表示順で全件返す (プロセス内キャッシュつき)。
    ///
    /// ページ取得 ([`Self::search_tracks_with_genre`]) と ID 列 ([`Self::get_track_ids`]) は
    /// どちらもここを通す (同じ WHERE・同じ ORDER BY)。並びは必ず track_id で一意にする。
    fn ordered_track_ids(
        &self,
        query: &str,
        genre_tags: Option<&str>,
        sort_field: Option<&str>,
        sort_order: Option<&str>,
    ) -> Result<std::sync::Arc<Vec<i64>>> {
        // 検索の字体ゆれ吸収レベルは app_state にある (その書き込みではキャッシュを捨てない) ので、
        // 一覧のキーに含める。
        let list = format!(
            "library\u{1f}{query}\u{1f}{genre_tags:?}\u{1f}{sort_field:?}\u{1f}{sort_order:?}\u{1f}{}",
            self.search_fold_level().as_str()
        );
        self.cached_list_ids(&list, || {
            let order_by = build_order_by(sort_field, sort_order, "", LIBRARY_DEFAULT_ORDER);
            let (where_sql, bind) = self.search_where(query, genre_tags);
            let sql = format!("SELECT track_id FROM tracks WHERE {where_sql} ORDER BY {order_by}");
            let mut stmt = self.conn.prepare(&sql)?;
            let rows = stmt.query_map(rusqlite::params_from_iter(bind.iter()), |r| r.get(0))?;
            rows.collect()
        })
    }

    /// ライブラリ検索の WHERE 句 (`FROM tracks` 用) とバインド値。`query` が空なら全曲 (`1=1`)。
    ///
    /// ページ取得 ([`Self::search_tracks_with_genre`])・件数 ([`Self::count_tracks`])・
    /// ID 列 ([`Self::get_track_ids`]) はすべてここを通す。件数とページが食い違わないよう、
    /// 検索条件の組み立てをほかの場所に書かない (`docs/library-list/design.md` §3)。
    pub(super) fn search_where(
        &self,
        query: &str,
        genre_tags: Option<&str>,
    ) -> (String, Vec<rusqlite::types::Value>) {
        // 検索の字体ゆれ吸収レベル。Off のときは従来と完全に同じ SQL/バインドになる。
        let level = self.search_fold_level();
        // 各トークンを AND 結合。句とバインド値の組み立ては build_search_clauses に集約し、
        // プレイリスト内検索と同じ構文を共有する (ここは FROM tracks なので prefix は "tracks.")。
        let (mut clauses, mut bind) = build_search_clauses(query, level, "tracks.");
        if let Some(genre_tags) = genre_tags {
            let (clause, value) = genre_tag_clause("tracks.", genre_tags, level);
            clauses.push(clause);
            bind.push(value);
        }
        let where_sql = if clauses.is_empty() {
            "1=1".to_string()
        } else {
            clauses.join(" AND ")
        };
        (where_sql, bind)
    }

    /// 検索の字体ゆれ吸収レベル (設定 `search_fold_level`)。
    pub(crate) fn search_fold_level(&self) -> crate::text_fold::FoldLevel {
        crate::text_fold::FoldLevel::from_state(
            self.get_state("search_fold_level")
                .ok()
                .flatten()
                .as_deref(),
        )
    }

    /// ライブラリ / 検索の一覧の件数。`query` が None・空なら全曲数
    /// ([`Self::get_tracks`] の全ページぶん)、あれば [`Self::search_tracks`] の全ページぶん。
    pub fn count_tracks(&self, query: Option<&str>) -> Result<i64> {
        let (where_sql, bind) = self.search_where(query.unwrap_or(""), None);
        self.conn.query_row(
            &format!("SELECT COUNT(*) FROM tracks WHERE {where_sql}"),
            rusqlite::params_from_iter(bind.iter()),
            |r| r.get(0),
        )
    }

    /// ライブラリ / 検索の一覧の track_id を表示順 (ページ取得と同じ ORDER BY) で全件返す。
    /// 全選択・範囲選択・「ここから再生」が、読み込んでいない行をまたいで動くためのもの。
    pub fn get_track_ids(
        &self,
        query: Option<&str>,
        sort_field: Option<&str>,
        sort_order: Option<&str>,
    ) -> Result<Vec<i64>> {
        self.ordered_track_ids(query.unwrap_or(""), None, sort_field, sort_order)
            .map(|ids| ids.to_vec())
    }

    /// 検索クエリ (search_tracks と同じ DSL) にマッチする track_id の集合を返す。
    /// LIMIT/ORDER BY を伴わないので、Rust 側で候補を組み立ててから絞り込む用途
    /// (スマートプレイリスト内検索など) に使える。
    pub fn search_track_ids(&self, query: &str) -> Result<HashSet<i64>> {
        let (where_sql, bind) = self.search_where(query, None);
        let sql = format!("SELECT track_id FROM tracks WHERE {where_sql}");
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(bind.iter()), |r| {
            r.get::<_, i64>(0)
        })?;
        rows.collect()
    }

    pub fn get_track_by_track_id(&self, track_id: i64) -> Result<Option<Track>> {
        let mut stmt = self.conn.prepare(TRACK_BY_TRACK_ID_SQL)?;

        let mut rows = stmt.query_map(params![track_id], row_to_track)?;
        match rows.next() {
            Some(row) => Ok(Some(row?)),
            None => Ok(None),
        }
    }

    /// 指定した track_id 群を、**入力 ID の順序を保って** 解決する。
    /// 見つからない ID はスキップする (Up Next・再生中の曲・選択中の曲など、フロントの
    /// 一覧が持っていない曲を解決するためのもの)。
    ///
    /// ID 列を JSON 配列 1 個で渡し、1 回の問い合わせで引く (`json_each` の `key` = 配列の位置で
    /// 並べるので入力順のまま。同じ ID が複数回あればその回数ぶん返す)。ID ごとに問い合わせると、
    /// 一覧の 1 ページ (200 件) や API の全件取得で、件数ぶんの往復になる。
    pub fn get_tracks_by_ids(&self, track_ids: &[i64]) -> Result<Vec<Track>> {
        if track_ids.is_empty() {
            return Ok(Vec::new());
        }
        let json = serde_json::to_string(track_ids)
            .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
        let sql = format!(
            "SELECT {TRACK_COLUMNS_T}
             FROM json_each(?1) AS j INNER JOIN tracks t ON t.track_id = j.value
             ORDER BY j.key"
        );
        let mut stmt = self.conn.prepare_cached(&sql)?;
        let rows = stmt.query_map(params![json], row_to_track)?;
        rows.collect()
    }

    /// 指定した persistent_id 群を、入力順を保って Track へ解決する。
    /// 見つからない ID はスキップする。テーブルは小さいため prepared statement を再利用する。
    pub fn get_tracks_by_persistent_ids(&self, persistent_ids: &[String]) -> Result<Vec<Track>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {TRACK_COLUMNS}
             FROM tracks WHERE persistent_id = ?1"
        ))?;
        let mut out = Vec::with_capacity(persistent_ids.len());
        for persistent_id in persistent_ids {
            if let Some(track) = stmt
                .query_row(params![persistent_id], row_to_track)
                .optional()?
            {
                out.push(track);
            }
        }
        Ok(out)
    }

    pub fn get_all_tracks(&self) -> Result<Vec<Track>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {TRACK_COLUMNS}
             FROM tracks ORDER BY track_id ASC"
        ))?;
        let rows = stmt.query_map([], row_to_track)?;
        rows.collect()
    }

    /// 編集可能フィールドの部分更新。None のフィールドは触らない。
    #[allow(clippy::too_many_arguments)]
    ///
    /// 受け取るのは検証・正規化済みの [`CheckedTrackEdit`] だけ。不正な入力をどう返すか
    /// (API は 400) は検証した側が決め、DB 層は不正な値を見ない。
    pub fn update_track(&self, track_id: i64, edits: &CheckedTrackEdit) -> Result<()> {
        let edits = &edits.0;
        // We build the SET clause dynamically so unset fields stay untouched.
        let mut sets: Vec<&str> = Vec::new();
        let mut values: Vec<rusqlite::types::Value> = Vec::new();

        macro_rules! set_str {
            ($field:ident, $col:literal) => {
                if let Some(v) = &edits.$field {
                    sets.push(concat!($col, " = ?"));
                    values.push(rusqlite::types::Value::Text(v.clone()));
                }
            };
        }
        macro_rules! set_int_clear {
            // For nullable numeric fields: Some(Some(v)) sets, Some(None) clears, None keeps.
            ($field:ident, $col:literal) => {
                if let Some(opt) = &edits.$field {
                    match opt {
                        Some(v) => {
                            sets.push(concat!($col, " = ?"));
                            values.push(rusqlite::types::Value::Integer(*v));
                        }
                        None => {
                            sets.push(concat!($col, " = NULL"));
                        }
                    }
                }
            };
        }

        set_str!(name, "name");
        set_str!(artist, "artist");
        set_str!(album_artist, "album_artist");
        set_str!(composer, "composer");
        set_str!(album, "album");
        set_str!(genre, "genre");
        set_str!(comments, "comments");
        // 並べ替え用の読み (#156)。空文字 (CheckedTrackEdit が trim 済み) は未設定 = NULL に戻す。
        macro_rules! set_sort {
            ($field:ident, $col:literal) => {
                if let Some(v) = &edits.$field {
                    if v.is_empty() {
                        sets.push(concat!($col, " = NULL"));
                    } else {
                        sets.push(concat!($col, " = ?"));
                        values.push(rusqlite::types::Value::Text(v.clone()));
                    }
                }
            };
        }
        set_sort!(sort_name, "sort_name");
        set_sort!(sort_artist, "sort_artist");
        set_sort!(sort_album, "sort_album");
        set_sort!(sort_album_artist, "sort_album_artist");

        // 検索対象列 (name/artist/album/album_artist/genre/comments) のいずれかが変われば
        // 更新後に search_text を再計算する (composer は検索対象外なので無視)。
        let touches_search = edits.name.is_some()
            || edits.artist.is_some()
            || edits.album.is_some()
            || edits.album_artist.is_some()
            || edits.genre.is_some()
            || edits.comments.is_some();
        set_int_clear!(year, "year");
        set_int_clear!(bpm, "bpm");
        // rating はここには入れない (下で別 UPDATE。date_modified を進めないため)。
        set_int_clear!(track_number, "track_number");
        set_int_clear!(track_count, "track_count");
        set_int_clear!(disc_number, "disc_number");
        set_int_clear!(disc_count, "disc_count");
        // play_count / skip_count は DB のみ (Some(None) で NULL クリア)。
        set_int_clear!(play_count, "play_count");
        set_int_clear!(skip_count, "skip_count");

        if let Some(v) = edits.compilation {
            sets.push("compilation = ?");
            values.push(rusqlite::types::Value::Integer(if v { 1 } else { 0 }));
        }
        if let Some(v) = edits.disabled {
            sets.push("disabled = ?");
            values.push(rusqlite::types::Value::Integer(if v { 1 } else { 0 }));
        }

        // Key の手動上書き (#172)。アプリ管轄フィールドなので rating と同様に
        // XML メタデータの LWW 時計 (date_modified) は進めず、別 UPDATE で確定させる。
        // 値は CheckedTrackEdit が正規化済み (`Some(None)` = 上書き解除)。
        let key_override = &edits.key_camelot_user;

        // Key の UPDATE と本体の UPDATE (+ search_text の再計算) は 1 トランザクションにまとめる。
        // 本体が失敗したのに Key だけ書き換わった、という中途半端な状態を残さないため。
        // 外側のトランザクション (操作履歴の Undo) の中ではそれに含める。
        let tx = self.nested_txn(false)?;
        if let Some(value) = key_override {
            tx.execute(
                "UPDATE tracks SET key_camelot_user = ?1 WHERE track_id = ?2",
                params![value, track_id],
            )?;
        }
        // rating も `set_rating` と同じ規則: XML インポートの更新対象外の保護フィールドなので
        // date_modified は進めない (rating だけの編集で LWW 時計が進むと、XML 側の正当な
        // 更新まで止まる)。値は CheckedTrackEdit が 0..=100 と確認済み。
        if let Some(rating) = edits.rating {
            tx.execute(
                "UPDATE tracks SET rating = ?1 WHERE track_id = ?2",
                params![rating, track_id],
            )?;
        }

        if sets.is_empty() {
            return tx.commit();
        }

        // Touch date_modified.
        sets.push("date_modified = ?");
        values.push(rusqlite::types::Value::Text(
            chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string(),
        ));

        values.push(rusqlite::types::Value::Integer(track_id));

        let sql = format!("UPDATE tracks SET {} WHERE track_id = ?", sets.join(", "));
        let params = rusqlite::params_from_iter(values);
        tx.execute(&sql, params)?;
        if touches_search {
            // 同じ接続なのでこのトランザクションの中で実行される。
            self.recompute_search_text(track_id)?;
        }
        tx.commit()
    }

    /// トラックの実ファイル位置を更新する (自動整理でファイルを移動した後)。
    /// `location_path` は解決済み絶対パス、`location_raw` は `file://` URI。
    pub fn set_track_location(&self, track_id: i64, path: &str, url: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE tracks SET location_path = ?1, location_raw = ?2 WHERE track_id = ?3",
            params![path, url, track_id],
        )?;
        Ok(())
    }

    /// 手動で指定したファイルへトラックの場所を付け替え、`file_exists = 1` にする
    /// (リンク切れ曲の「ファイルの場所を指定…」)。1 行も一致しなければ false。
    /// 場所はメタデータ (XML の LWW 時計の対象) ではないので date_modified は進めない。
    pub fn relink_track_location(&self, track_id: i64, path: &str, url: &str) -> Result<bool> {
        let n = self.conn.execute(
            "UPDATE tracks SET location_path = ?1, location_raw = ?2, file_exists = 1
             WHERE track_id = ?3",
            params![path, url, track_id],
        )?;
        Ok(n > 0)
    }

    /// リンク切れ再チェック用に、全曲の `(track_id, location_path, file_exists)` を返す。
    /// file_exists が NULL の行 (直 SQL 挿入など) は `None` にして、必ず書き直させる。
    pub fn track_locations_for_file_check(
        &self,
    ) -> Result<Vec<(i64, Option<String>, Option<bool>)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT track_id, location_path, file_exists FROM tracks ORDER BY track_id")?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get::<_, Option<i64>>(2)?.map(|v| v != 0),
            ))
        })?;
        rows.collect()
    }

    /// `file_exists` を `(track_id, 確認時の location_path, 有無)` の組でまとめて更新する。
    /// 確認中に自動整理や手動の付け替えで場所が変わった行は、古いパスでの判定なので書かない。
    /// 数万曲でも 1 トランザクションで済ませる。更新できた行数を返す。
    pub fn set_file_exists_bulk(&self, updates: &[(i64, Option<String>, bool)]) -> Result<usize> {
        if updates.is_empty() {
            return Ok(0);
        }
        let tx = self.conn.unchecked_transaction()?;
        let mut changed = 0usize;
        {
            let mut stmt = tx.prepare(
                "UPDATE tracks SET file_exists = ?1 WHERE track_id = ?2 AND location_path IS ?3",
            )?;
            for (track_id, location_path, exists) in updates {
                changed += stmt.execute(params![*exists as i32, track_id, location_path])?;
            }
        }
        tx.commit()?;
        Ok(changed)
    }

    /// rating は XML インポートの更新対象外なので、時計を進めなくても値は保護される。
    /// 進めると逆に XML 側の正当な更新まで止まるため据え置く。結果として
    /// 同期の書き戻しでは rating 衝突の新旧を判定できず、既定は手元の値になる。
    pub fn set_rating(&self, track_id: i64, rating: i64) -> Result<()> {
        // iTunes 互換の 0-100 に収める (半星 #172 は 10 刻みの値でそのまま保存)。
        let rating = crate::rating::clamp_rating(rating);
        // date_modified は XML メタデータの LWW 時計なので、保護フィールドの rating では進めない。
        self.conn.execute(
            "UPDATE tracks SET rating = ?1 WHERE track_id = ?2",
            params![rating, track_id],
        )?;
        Ok(())
    }

    /// 複数曲に同じ rating を付ける ([`Self::set_rating`] と同じ規則)。1 トランザクションで行い、
    /// 途中で失敗したらどの曲も変わらない。存在しない id は無視する。
    pub fn set_rating_many(&self, track_ids: &[i64], rating: i64) -> Result<()> {
        let rating = crate::rating::clamp_rating(rating);
        let tx = self.nested_txn(false)?;
        {
            let mut stmt = tx.prepare("UPDATE tracks SET rating = ?1 WHERE track_id = ?2")?;
            for &track_id in track_ids {
                stmt.execute(params![rating, track_id])?;
            }
        }
        tx.commit()
    }

    /// アプリ内再生で「1回聴いた」と判定されたとき、play_count を +1 し
    /// last_played を現在時刻 (ISO8601 UTC) に更新する。
    pub fn mark_played(&self, track_id: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE tracks SET play_count = COALESCE(play_count, 0) + 1, last_played = ?1 WHERE track_id = ?2",
            params![
                chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string(),
                track_id
            ],
        )?;
        Ok(())
    }

    /// 曲を十分聴かずにスキップしたとき skip_count を +1 する。
    pub fn mark_skipped(&self, track_id: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE tracks SET skip_count = COALESCE(skip_count, 0) + 1 WHERE track_id = ?1",
            params![track_id],
        )?;
        Ok(())
    }

    /// 取り込み時にタグから読んだ並べ替え用の読み (#156) を後付けで設定する。
    /// `None` の項目は触らない (既存の値を残す)。
    pub fn set_track_sort_fields(
        &self,
        track_id: i64,
        sort: &crate::models::SortFields,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE tracks SET
                 sort_name = COALESCE(?1, sort_name),
                 sort_artist = COALESCE(?2, sort_artist),
                 sort_album = COALESCE(?3, sort_album),
                 sort_album_artist = COALESCE(?4, sort_album_artist)
             WHERE track_id = ?5",
            params![
                sort.name,
                sort.artist,
                sort.album,
                sort.album_artist,
                track_id
            ],
        )?;
        Ok(())
    }

    /// 取り込み時にタグから読んだ BPM を後付けで設定する (既存 add_imported_track は
    /// BPM を扱わないため、挿入後にこのメソッドで埋める)。
    pub fn set_track_bpm(&self, track_id: i64, bpm: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE tracks SET bpm = ?1 WHERE track_id = ?2",
            params![bpm, track_id],
        )?;
        Ok(())
    }

    /// グルーピングを設定する (ファイル取り込み時のタグ値)。
    pub fn set_track_grouping(&self, track_id: i64, grouping: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE tracks SET grouping = ?1 WHERE track_id = ?2",
            params![grouping, track_id],
        )?;
        Ok(())
    }

    /// persistent_id で曲を引き、グルーピングが未設定 (NULL/空) のときだけ埋める。
    /// 埋めたら true (iTunes XML からの後付け用)。
    pub fn fill_track_grouping_by_persistent_id(
        &self,
        persistent_id: &str,
        grouping: &str,
    ) -> Result<bool> {
        let n = self.conn.execute(
            "UPDATE tracks SET grouping = ?1
             WHERE persistent_id = ?2 AND (grouping IS NULL OR grouping = '')",
            params![grouping, persistent_id],
        )?;
        Ok(n > 0)
    }

    /// 技術メタデータ列 (#171) だけを更新する。ユーザー編集の対象列 (曲名等) には触れない。
    /// ファイルから読めなかった項目 (None) は既存値を残す (`COALESCE(新, 旧)`)。
    /// ただし bit_depth はロッシー形式では常に None なので、コーデックが読めたときは
    /// None でも上書きする (再エンコードで古い bit depth が残らないように)。
    /// 1 行も一致しなければ false。
    pub fn set_track_tech_meta(&self, track_id: i64, meta: &TechMeta) -> Result<bool> {
        let n = self.conn.execute(
            "UPDATE tracks SET
                 bitrate_kbps = COALESCE(?1, bitrate_kbps),
                 sample_rate_hz = COALESCE(?2, sample_rate_hz),
                 bit_depth = CASE WHEN ?6 IS NULL THEN COALESCE(?3, bit_depth) ELSE ?3 END,
                 channels = COALESCE(?4, channels),
                 file_size_bytes = COALESCE(?5, file_size_bytes),
                 codec = COALESCE(?6, codec)
             WHERE track_id = ?7",
            params![
                meta.bitrate_kbps,
                meta.sample_rate_hz,
                meta.bit_depth,
                meta.channels,
                meta.file_size_bytes,
                meta.codec,
                track_id,
            ],
        )?;
        Ok(n > 0)
    }

    /// アプリがファイルをその場で書き換えた後 (タグの書き戻し / アートワークの差し替え・削除)、
    /// `file_size_bytes` を実ファイルのサイズに揃える (#291)。揃えておかないと、技術情報の
    /// 一括再読み取りで「サイズ不一致」として毎回読み直しの対象になる。
    /// stat はトランザクションの外で 1 回だけ。ファイルが無い / stat できないときは何もしない。
    /// 書き込み中に場所が変わった行 (`location_path` が `path` でない) は更新しない。
    pub fn record_file_size_after_write(&self, track_id: i64, path: &str) -> Result<bool> {
        let len = match std::fs::metadata(path) {
            Ok(m) if m.is_file() => i64::try_from(m.len()).ok(),
            _ => None,
        };
        let Some(len) = len else { return Ok(false) };
        let n = self.conn.execute(
            "UPDATE tracks SET file_size_bytes = ?1 WHERE track_id = ?2 AND location_path = ?3",
            params![len, track_id, path],
        )?;
        if n > 0 {
            // 整理で動いたファイルの取り消し (#126) が、アプリ自身の書き込みを「変更済み」と見ないように。
            self.note_app_file_write(track_id, path)?;
        }
        Ok(n > 0)
    }

    /// 技術メタデータ再読み取りの候補 (場所がある全曲) を
    /// `(track_id, location_path, 未取得の列があるか, 記録済みの file_size_bytes)` で返す。
    /// 未取得の判定は [`Self::tracks_missing_tech_meta`] と同じ (bit_depth は含めない)。
    pub fn tech_meta_candidates(&self) -> Result<Vec<(i64, String, bool, Option<i64>)>> {
        let mut stmt = self.conn.prepare(
            "SELECT track_id, location_path,
                    (bitrate_kbps IS NULL OR sample_rate_hz IS NULL OR channels IS NULL
                     OR file_size_bytes IS NULL OR codec IS NULL),
                    file_size_bytes
             FROM tracks
             WHERE location_path IS NOT NULL AND location_path <> ''
             ORDER BY track_id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)? != 0, r.get(3)?))
        })?;
        rows.collect()
    }

    /// 技術メタデータが未取得の、実ファイルがある曲 `(track_id, location_path)` を返す。
    /// bit_depth は MP3/AAC 等で常に NULL なので判定に含めない (毎回再読み取りしないため)。
    pub fn tracks_missing_tech_meta(&self) -> Result<Vec<(i64, String)>> {
        let mut stmt = self.conn.prepare(
            "SELECT track_id, location_path FROM tracks
             WHERE location_path IS NOT NULL AND location_path <> ''
               AND (bitrate_kbps IS NULL OR sample_rate_hz IS NULL OR channels IS NULL
                    OR file_size_bytes IS NULL OR codec IS NULL)
             ORDER BY track_id",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect()
    }

    /// genre を空白区切り (`;` `,` も可) のタグ集合として扱い、`add` のタグを足して `remove` の
    /// タグを外す (1 曲につき UPDATE は 1 回)。足すタグが既にある・外すタグが無いなどで
    /// **タグの集合が変わらない** ときは何も書かない (date_modified も進めない)。
    /// 比較は ASCII の大文字小文字を区別しない。
    pub fn edit_genre_tags(
        &self,
        track_id: i64,
        add: &[&str],
        remove: &[&str],
    ) -> Result<GenreTagEdit> {
        let current: Option<Option<String>> = self
            .conn
            .query_row(
                "SELECT genre FROM tracks WHERE track_id = ?1",
                params![track_id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(current) = current else {
            return Ok(GenreTagEdit::NotFound);
        };
        let current = current.unwrap_or_default();

        let mut edited = current.clone();
        for tag in add {
            edited = merge_tag(&edited, tag);
        }
        for tag in remove {
            edited = remove_tag(&edited, tag);
        }
        if split_genre_tags(&edited) == split_genre_tags(&current) {
            return Ok(GenreTagEdit::Unchanged);
        }
        // タグが 1 つも残らなければ NULL (「ジャンルなし」)。
        let new_value = (!edited.is_empty()).then_some(edited);
        self.conn.execute(
            "UPDATE tracks SET genre = ?1, date_modified = ?2 WHERE track_id = ?3",
            params![
                new_value,
                chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string(),
                track_id
            ],
        )?;
        // genre は検索対象列なので search_text を再計算する。
        self.recompute_search_text(track_id)?;
        Ok(GenreTagEdit::Changed(new_value))
    }

    /// DB 中の全 genre 値を空白 (と `;` `,`) でバラして頻度順に返す。
    pub fn get_all_genre_tags(&self) -> Result<Vec<GenreTagCount>> {
        let mut stmt = self
            .conn
            .prepare("SELECT genre FROM tracks WHERE genre IS NOT NULL AND genre != ''")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;

        let mut counts: std::collections::HashMap<String, i64> = std::collections::HashMap::new();
        for row in rows {
            let g = row?;
            for tag in split_genre_tags(&g) {
                *counts.entry(tag.to_string()).or_insert(0) += 1;
            }
        }
        let mut out: Vec<GenreTagCount> = counts
            .into_iter()
            .map(|(tag, count)| GenreTagCount { tag, count })
            .collect();
        out.sort_by(|a, b| b.count.cmp(&a.count).then(a.tag.cmp(&b.tag)));
        Ok(out)
    }

    /// ライブラリ内の distinct なアルバム一覧を album 名 (NOCASE) 昇順で返す (`GET /api/albums`)。
    /// 名前のあるアルバムは album 名で束ねる (アーティストが違う同名アルバムも 1 件。
    /// モバイル・TV がコンピ / DJ ミックスを 1 枚で出すための API 契約)。
    ///
    /// album が NULL/空白のみ の曲 (= 「不明なアルバム」。ラベルはクライアントが付ける) は
    /// デスクトップの ALBUM_KEY_EXPR と同じく、アーティストごと (`unka:`) / アーティストも無ければ
    /// 親フォルダごと (`unkd:`) に分けて `album: ""` の複数行で返し、名前順によらず末尾に置く
    /// (その中はアーティスト名順、フォルダごとの行はさらに後ろ)。#281。
    /// - 不明なアルバムの行には `album_key` が付き、`/api/tracks?albumKey=` でその行の曲だけを引ける。
    ///   アーティストごとの行は `album_artist` がそのアーティスト、フォルダごとの行は `album_artist` が
    ///   None で `folder_path` (親フォルダ。表示用) が付く。
    /// - 古いクライアントの `/api/tracks?album=&albumExact=true` は、従来どおり不明なアルバムの曲を全部返す。
    ///
    /// `sample_track_id` はアルバム内最小 track_id (代表曲)。
    pub fn get_albums_legacy(&self) -> Result<Vec<AlbumInfo>> {
        let mut stmt = self.conn.prepare(&format!(
            // 名前のあるアルバムの代表アーティスト: album_artist (空なら artist) が曲ごとに複数ある /
            // コンピなら "Various Artists" (MAX だとコンピが特定アーティストのアルバムに見えた: E5)。
            "WITH base AS (
               SELECT track_id, album, compilation, location_path,
                      CASE WHEN album IS NULL OR trim(album) = '' THEN ({key}) ELSE '' END AS unk_key,
                      ({artist_name}) AS artist_name,
                      ({aa_nonblank_or_null}) AS aa
               FROM tracks
             )
             SELECT coalesce(nullif(trim(MAX(album)),''), '') AS album_name,
                    CASE WHEN unk_key LIKE 'unka:%' THEN MAX(artist_name)
                         WHEN unk_key <> '' THEN NULL
                         WHEN MAX(compilation) = 1
                           OR COUNT(DISTINCT lower(trim(aa))) > 1
                         THEN 'Various Artists'
                         ELSE MAX(aa) END AS album_artist,
                    COUNT(*), MIN(track_id),
                    unk_key,
                    CASE WHEN unk_key LIKE 'unkd:%' THEN MIN(location_path) END
             FROM base
             GROUP BY CASE WHEN unk_key <> '' THEN unk_key ELSE 'al:' || album END
             ORDER BY (album_name = ''), album_name COLLATE NOCASE,
                      (unk_key LIKE 'unkd:%'), album_artist COLLATE NOCASE, unk_key",
            key = ALBUM_KEY_EXPR,
            artist_name = ARTIST_NAME_EXPR,
            aa_nonblank_or_null = ALBUM_ARTIST_OR_NONBLANK_ARTIST_OR_NULL_EXPR,
        ))?;
        let rows = stmt.query_map([], |r| {
            let unk_key: String = r.get(4)?;
            let sample_path: Option<String> = r.get(5)?;
            Ok(AlbumInfo {
                album: r.get(0)?,
                album_artist: r.get(1)?,
                track_count: r.get(2)?,
                sample_track_id: r.get(3)?,
                folder_path: sample_path.as_deref().and_then(parent_dir_display),
                album_key: (!unk_key.is_empty()).then_some(unk_key),
            })
        })?;
        rows.collect()
    }

    /// アルバムグリッド向けの集約クエリ。コンピレーション対応・カバー代表曲選択済み。
    /// ライブラリ全体を対象にした [`Self::get_albums_scoped`] の省略形 (テスト用)。
    #[cfg(test)]
    pub fn get_albums(
        &self,
        sort_field: Option<&str>,
        sort_order: Option<&str>,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<AlbumRow>> {
        self.get_albums_scoped(AlbumScope::default(), sort_field, sort_order, limit, offset)
    }

    /// アルバム表示の対象にする曲の WHERE 句 (`FROM tracks` 用) とバインド値。
    ///
    /// アルバムのページ ([`Self::get_albums_scoped`])・件数 ([`Self::count_albums`])・
    /// 展開したときの曲 ([`Self::get_album_tracks_scoped`]) はすべてここを通す
    /// (`docs/library-list/design.md` §3)。
    /// - `query`: ライブラリ検索と同じ DSL ([`Self::search_where`])。
    /// - `playlist_id`: そのプレイリストの曲だけ。メンバーは曲の一覧と同じ
    ///   [`Self::get_playlist_track_ids_filtered`] (スマートは criteria の並び + limit を
    ///   適用した結果)。`query` もあれば、プレイリストの曲の中からさらに絞る。
    fn album_scope_where(
        &self,
        scope: AlbumScope<'_>,
    ) -> Result<(String, Vec<rusqlite::types::Value>)> {
        use rusqlite::types::Value;
        let (mut where_sql, mut bind) = self.search_where(scope.query.unwrap_or(""), None);
        if let Some(playlist_id) = scope.playlist_id {
            let ids = self.get_playlist_track_ids_filtered(playlist_id, None, None, None)?;
            // ID 列は JSON 配列 1 個のバインドで渡す (曲数ぶんのプレースホルダを並べない)。
            let json = serde_json::to_string(&ids)
                .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
            where_sql.push_str(" AND tracks.track_id IN (SELECT value FROM json_each(?))");
            bind.push(Value::Text(json));
        }
        Ok((where_sql, bind))
    }

    /// [`Self::get_albums`] の範囲つき版。`scope` の曲だけでアルバムを束ねる。
    pub fn get_albums_scoped(
        &self,
        scope: AlbumScope<'_>,
        sort_field: Option<&str>,
        sort_order: Option<&str>,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<AlbumRow>> {
        use rusqlite::types::Value;
        let (where_sql, mut bind) = self.album_scope_where(scope)?;
        bind.push(Value::Integer(limit));
        bind.push(Value::Integer(offset));
        let sql = album_agg_sql(
            &where_sql,
            "",
            &album_order_by(sort_field, sort_order),
            "LIMIT ? OFFSET ?",
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(bind.iter()), row_to_album_row)?;
        rows.collect()
    }

    /// `scope` のアルバム数 ([`Self::get_albums_scoped`] の全ページぶん)。
    /// 同じ WHERE 句・同じ束ねキー (ALBUM_KEY_EXPR) で数える。
    pub fn count_albums(&self, scope: AlbumScope<'_>) -> Result<i64> {
        let (where_sql, bind) = self.album_scope_where(scope)?;
        self.conn.query_row(
            &format!(
                "SELECT COUNT(*) FROM (SELECT 1 FROM tracks WHERE {where_sql} GROUP BY ({key}))",
                key = ALBUM_KEY_EXPR,
            ),
            rusqlite::params_from_iter(bind.iter()),
            |r| r.get(0),
        )
    }

    /// 指定アーティストのアルバム一覧を get_albums と同じ集約で返す (年→アルバム名順)。
    /// `name` は get_artists が返した表示名。突き合わせは ARTIST_NAME_EXPR を lower() した
    /// キー同士なので、大文字小文字のゆれがあっても同じグループに当たる。
    ///
    /// アルバムが空の曲は ALBUM_KEY_EXPR のとおり「そのアーティストの不明なアルバム」
    /// (`unka:<name>`) 1 枚にまとまる。不明なアーティスト (`name` が空) の曲は、
    /// ライブラリ全体のアルバム一覧と同じくフォルダごと (`unkd:<フォルダ>`) に分かれる。
    pub fn get_artist_albums(&self, name: &str) -> Result<Vec<AlbumRow>> {
        let sql = album_agg_sql(
            "1=1",
            "WHERE artist_key = lower(trim(?1))",
            &album_order_by(Some("year"), Some("asc")),
            "",
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params![name], row_to_album_row)?;
        rows.collect()
    }

    /// album_key に属するトラック一覧をディスク→トラック順で返す。
    /// 同一の ALBUM_KEY_EXPR で WHERE するため get_albums と完全に一致する。
    ///
    /// 不明なアルバムのキー (#281):
    /// - `unka:<アーティスト名>` は「アルバムが空 かつ そのアーティスト (ARTIST_NAME_EXPR の束ね方)」
    ///   の曲を返す (名前の大文字小文字は問わない。名前が空なら旧版のキーで、アーティストも空の曲全部)。
    /// - `unkd:<フォルダ>` は ALBUM_KEY_EXPR と完全一致で引く。
    /// - 旧版の `unk:` は「アルバムが空の曲」全部を返す (古いクライアントの互換)。
    /// ライブラリ全体を対象にした [`Self::get_album_tracks_scoped`] の省略形 (テスト用)。
    #[cfg(test)]
    pub fn get_album_tracks(&self, album_key: &str) -> Result<Vec<Track>> {
        self.get_album_tracks_scoped(album_key, AlbumScope::default())
    }

    /// [`Self::get_album_tracks`] の範囲つき版。`scope` (検索 / プレイリスト) の曲だけを返すので、
    /// [`Self::get_albums_scoped`] が数えた曲数と一致する。
    pub fn get_album_tracks_scoped(
        &self,
        album_key: &str,
        scope: AlbumScope<'_>,
    ) -> Result<Vec<Track>> {
        use rusqlite::types::Value;
        let (where_sql, mut bind) = self.album_scope_where(scope)?;
        const ORDER: &str = "ORDER BY (disc_number IS NULL), disc_number,
                          (track_number IS NULL), track_number, track_id";
        const NO_ALBUM: &str = "(album IS NULL OR trim(album) = '')";
        if let Some(artist) = album_key.strip_prefix(UNKNOWN_ALBUM_OF_ARTIST_PREFIX) {
            let sql = format!(
                "SELECT {TRACK_COLUMNS}
                 FROM (
                   SELECT *, ({artist_key}) AS artist_key FROM tracks
                   WHERE {where_sql}
                 ) WHERE {NO_ALBUM} AND artist_key = lower(trim(?))
                 {ORDER}",
                artist_key = artist_key_expr(),
            );
            bind.push(Value::Text(artist.to_string()));
            let mut stmt = self.conn.prepare(&sql)?;
            let rows = stmt.query_map(rusqlite::params_from_iter(bind.iter()), row_to_track)?;
            return rows.collect();
        }
        if album_key == LEGACY_UNKNOWN_ALBUM_KEY {
            let sql = format!(
                "SELECT {TRACK_COLUMNS} FROM tracks WHERE ({where_sql}) AND {NO_ALBUM} {ORDER}"
            );
            let mut stmt = self.conn.prepare(&sql)?;
            let rows = stmt.query_map(rusqlite::params_from_iter(bind.iter()), row_to_track)?;
            return rows.collect();
        }
        let sql = format!(
            "SELECT {TRACK_COLUMNS}
             FROM (
               SELECT *, ({key}) AS album_key FROM tracks
               WHERE {where_sql}
             ) WHERE album_key = ?
             ORDER BY (disc_number IS NULL), disc_number,
                      (track_number IS NULL), track_number, track_id",
            key = ALBUM_KEY_EXPR
        );
        bind.push(Value::Text(album_key.to_string()));
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(bind.iter()), row_to_track)?;
        rows.collect()
    }

    /// `/api/artists` (HTTP) 用の軽量版。ライブラリ内の distinct な表示アーティスト一覧を
    /// 表示名 (NOCASE) 昇順で返す。Artists ビューが使う集約版は `get_artists` を参照。
    /// `by_album_artist=false` (grouping=artist): artist→album_artist→"" (空文字)。
    /// `by_album_artist=true`  (grouping=albumArtist): album_artist→artist→"" (空文字)。
    /// どちらも無い曲は `artist: ""` の 1 グループ (クライアントが「不明なアーティスト」と表示し、
    /// `/api/tracks?artist=` (空) で同じ曲を引ける)。空は名前順によらず末尾に置く。
    /// 表示名でグループ化し、`track_count` は COUNT(*)、`sample_track_id` は MIN(track_id)。
    /// 共有インターフェース契約 (TS の trackArtist/trackAlbumArtist) と完全一致させる:
    /// 空文字 "" は falsy=次へ、NULL も次へ、空白のみ " " は truthy=採用。
    pub fn get_artists_legacy(&self, by_album_artist: bool) -> Result<Vec<ArtistInfo>> {
        // 表示名式: 優先列が NULL でも空文字 '' でもない → 採用、それ以外は次の列、
        // どちらも無効なら ''。grouping により artist/album_artist の優先を入替。
        let (first, second) = if by_album_artist {
            ("album_artist", "artist")
        } else {
            ("artist", "album_artist")
        };
        let display_expr = format!(
            "CASE WHEN {first} IS NOT NULL AND {first} != '' THEN {first} \
                  WHEN {second} IS NOT NULL AND {second} != '' THEN {second} \
                  ELSE '' END"
        );
        let sql = format!(
            "SELECT {display_expr} AS display_name, COUNT(*), MIN(track_id) FROM tracks \
             GROUP BY display_name ORDER BY (display_name = ''), display_name COLLATE NOCASE"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map([], |r| {
            Ok(ArtistInfo {
                artist: r.get(0)?,
                track_count: r.get(1)?,
                sample_track_id: r.get(2)?,
            })
        })?;
        rows.collect()
    }

    /// API 応答用: タグの BPM が無い (NULL / 0) 曲の `bpm` を解析 BPM (四捨五入) で埋め、
    /// 実効 BPM (タグ ?? 解析値) にそろえる。DB の値は変えない。
    /// API の曲応答はすべて `api::handlers::effective_bpm_allowed` を通して呼ぶ
    /// (既定は実効 BPM。`effectiveBpm=false` / sync ロールのトークンにはタグ値のまま返し、
    /// 同期の取り寄せ・書き戻しで解析値がタグとして定着しないようにする)。
    pub fn fill_effective_bpm(&self, tracks: &mut [Track]) -> Result<()> {
        if !tracks.iter().any(|t| t.bpm.is_none_or(|b| b <= 0)) {
            return Ok(());
        }
        let mut stmt = self
            .conn
            .prepare_cached("SELECT bpm FROM track_analysis WHERE track_id = ?1")?;
        for t in tracks.iter_mut().filter(|t| t.bpm.is_none_or(|b| b <= 0)) {
            let analyzed: Option<f64> = stmt
                .query_row(params![t.track_id], |r| r.get(0))
                .optional()?
                .flatten();
            if let Some(b) = analyzed.filter(|b| *b > 0.0) {
                t.bpm = Some(b.round() as i64);
            }
        }
        Ok(())
    }

    /// Artists ビューに並ぶアーティスト数 (get_artists と同じ束ね方)。
    pub fn artist_count(&self) -> Result<i64> {
        self.count_artists_matching(None)
    }

    /// [`Self::get_artists_matching`] の全ページぶんのアーティスト数。
    /// 同じ WHERE 句 ([`Self::search_where`])・同じ束ねキーで数える。
    pub fn count_artists_matching(&self, query: Option<&str>) -> Result<i64> {
        let (where_sql, bind) = self.search_where(query.unwrap_or(""), None);
        self.conn.query_row(
            &format!(
                "SELECT COUNT(*) FROM (SELECT 1 FROM tracks WHERE {where_sql} GROUP BY ({key}))",
                key = artist_key_expr(),
            ),
            rusqlite::params_from_iter(bind.iter()),
            |r| r.get(0),
        )
    }

    /// Artists ビュー向けの集約クエリ。ARTIST_NAME_EXPR で束ね (コンピレーションは
    /// "Various Artists" に巻き上げ)、アルバム数・曲数・代表曲を 1 クエリで返す。
    /// アルバム数は ALBUM_KEY_EXPR の distinct 数なので Albums ビューの枚数と一致する。
    /// 代表曲は「実ファイルがある → アルバム名がある → disc/track 番号順」の先頭。
    pub fn get_artists(
        &self,
        sort_field: Option<&str>,
        sort_order: Option<&str>,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<ArtistRow>> {
        self.get_artists_matching(sort_field, sort_order, limit, offset, None)
    }

    /// `get_artists` の検索つき版 (D4)。`query` (search_tracks と同じ DSL) が空でなければ、
    /// 一致する曲を持つアーティストだけを返し、曲数・アルバム数・代表曲も一致した曲で数える。
    pub fn get_artists_matching(
        &self,
        sort_field: Option<&str>,
        sort_order: Option<&str>,
        limit: i64,
        offset: i64,
        query: Option<&str>,
    ) -> Result<Vec<ArtistRow>> {
        use rusqlite::types::Value;

        let (where_sql, mut bind) = self.search_where(query.unwrap_or(""), None);
        bind.push(Value::Integer(limit));
        bind.push(Value::Integer(offset));
        let sql = format!(
            "WITH base AS (
              SELECT
                ({name}) AS artist_name,
                ({artist_sort}) AS artist_sort,
                ({artist}) AS artist_key,
                ({key}) AS album_key,
                track_id,
                location_path,
                file_exists,
                ROW_NUMBER() OVER (
                  PARTITION BY ({artist})
                  ORDER BY file_exists DESC, (album IS NULL OR trim(album) = ''),
                           (disc_number IS NULL), disc_number,
                           (track_number IS NULL), track_number, track_id
                ) AS rn
              FROM tracks
              WHERE {where_sql}
            )
            SELECT
              artist_key,
              MAX(CASE WHEN rn=1 THEN artist_name END)                     AS name,
              COUNT(DISTINCT album_key)                                    AS album_count,
              COUNT(*)                                                     AS track_count,
              MAX(CASE WHEN rn=1 THEN track_id END)                        AS artwork_track_id,
              MAX(CASE WHEN rn=1 AND file_exists=1 THEN location_path END) AS artwork_location_path,
              MAX(artist_sort)                                             AS name_sort
            FROM base
            GROUP BY artist_key
            ORDER BY {order}
            LIMIT ? OFFSET ?",
            name = ARTIST_NAME_EXPR,
            artist_sort = ARTIST_SORT_EXPR,
            artist = artist_key_expr(),
            key = ALBUM_KEY_EXPR,
            order = artist_order_by(sort_field, sort_order),
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(bind.iter()), |r| {
            Ok(ArtistRow {
                // rn=1 の行は必ず 1 つあるので NULL にはならないが、念のため空文字に倒す。
                name: r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                album_count: r.get(2)?,
                track_count: r.get(3)?,
                artwork_track_id: r.get(4)?,
                artwork_location_path: r.get(5)?,
            })
        })?;
        rows.collect()
    }

    pub fn add_recent_track(&self, track_id: i64) -> Result<()> {
        self.conn.execute(
            "INSERT INTO recent_tracks (track_id) VALUES (?1)",
            params![track_id],
        )?;
        self.conn.execute(
            "DELETE FROM recent_tracks WHERE id NOT IN (SELECT id FROM recent_tracks ORDER BY played_at DESC LIMIT 100)",
            [],
        )?;
        Ok(())
    }

    pub fn get_recent_tracks(&self, limit: i64) -> Result<Vec<Track>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {TRACK_COLUMNS_T}
             FROM tracks t
             INNER JOIN recent_tracks rt ON t.track_id = rt.track_id
             ORDER BY rt.played_at DESC
             LIMIT ?1"
        ))?;

        let rows = stmt.query_map(params![limit], row_to_track)?;
        rows.collect()
    }

    /// 複数トラックをライブラリから完全に削除する (依存行ごと)。
    /// 実際に消えた曲の track_id を入力順で返す (存在しない track_id と、入力内で
    /// 2 回目以降の重複は含まない)。
    /// 1 トランザクションにまとめるので、途中で失敗しても中途半端に消えない。
    pub fn delete_tracks(&self, track_ids: &[i64]) -> Result<Vec<i64>> {
        let tx = self.conn.unchecked_transaction()?;
        let mut deleted = Vec::new();
        for &track_id in track_ids {
            if delete_track_cascade(&tx, track_id)? {
                deleted.push(track_id);
            }
        }
        tx.commit()?;
        Ok(deleted)
    }

    /// 既存トラックの `location_path` から共通の親フォルダ(= ライブラリルート)を推定する。
    /// 実在ファイルのみ対象。全パスの厳密な共通プレフィックスではなく、大半(95%)が属する
    /// 支配的ディレクトリを採用するので、`Podcasts` などの少数の外れ値があっても
    /// 音楽ルート(例 `…/iTunes Media/Music`)に収束する。詳細は `common_dir_prefix`。
    /// 推定できない(曲が少ない/共通部が短すぎる)場合は `None`。
    pub fn detect_library_root(&self) -> Result<Option<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT location_path FROM tracks
             WHERE location_path IS NOT NULL AND location_path != '' AND file_exists = 1",
        )?;
        let paths: Vec<String> = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .filter_map(|r| r.ok())
            .collect();
        Ok(common_dir_prefix(&paths))
    }

    /// `location_path` を持つ全曲の `(track_id, location_path)`。
    /// 「このアプリで開く」で渡されたファイルがライブラリの曲か照合するのに使う
    /// (OS ごとの大文字小文字・区切り文字の違いを吸収するため、比較は呼び出し側で行う)。
    pub fn track_location_paths(&self) -> Result<Vec<(i64, String)>> {
        let mut stmt = self.conn.prepare(
            "SELECT track_id, location_path FROM tracks
             WHERE location_path IS NOT NULL AND location_path != ''
             ORDER BY track_id",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect()
    }

    /// ライブラリに登録済みの `location_path` を全て集めた集合を返す。
    /// フォルダ取り込みで「既にライブラリにあるファイル」を弾くために使う。
    /// 登録済みの曲ファイルのパスと、記録済みのファイルサイズ (取り込みの同一実体判定の
    /// 候補絞り込みに使う。未記録なら None)。
    pub fn existing_location_paths(&self) -> Result<Vec<(String, Option<i64>)>> {
        let mut stmt = self.conn.prepare(
            "SELECT location_path, file_size_bytes FROM tracks
             WHERE location_path IS NOT NULL AND location_path != ''",
        )?;
        let paths = stmt
            .query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Option<i64>>(1)?))
            })?
            .filter_map(|r| r.ok())
            .collect();
        Ok(paths)
    }
}

/// ライブラリルート推定で、ディレクトリを 1 段深く降りるために必要な「支配的な子」の
/// 最低占有率(%)。全パスのうちこの割合以上が同じ子ディレクトリに属すれば降りる。
const ROOT_DOMINANT_PERCENT: usize = 98;

/// パス群からライブラリルート(ディレクトリ)を推定する。`/` と `\` の双方を区切りとして扱う。
///
/// ルートから 1 階層ずつ降りていき、全パスの `ROOT_DOMINANT_PERCENT`% 以上が同じ子
/// ディレクトリに属する間だけ降りる。
///
/// 厳密な最長共通プレフィックスだと、`iTunes Media\Music` 配下 36,507 曲に対し
/// `iTunes Media\Podcasts` や誤配置のアーティストフォルダが少数あるだけで `iTunes Media` に
/// 後退してしまう。支配率で判定することで、こうした少数の外れ値を無視できる。
///
/// 既知の限界: 1 アーティストがライブラリ全体の 98% 以上を占めるような極端なライブラリでは、
/// そのアーティストフォルダまで降りてしまう(許容)。
///
/// 2件未満・推定ディレクトリが短すぎ(<3)・区切り無しは `None`。
fn common_dir_prefix(paths: &[String]) -> Option<String> {
    let paths: Vec<&String> = paths.iter().filter(|p| !p.is_empty()).collect();
    if paths.len() < 2 {
        return None;
    }
    // 各パスをディレクトリ成分に分解 (最後のファイル名成分は除く)。
    let dirs: Vec<Vec<&str>> = paths
        .iter()
        .map(|p| {
            let mut comps: Vec<&str> = p.split(['/', '\\']).collect();
            comps.pop();
            comps
        })
        .collect();
    let total = dirs.len();

    // 現在のディレクトリ(深さ depth)まで一致している「支配グループ」のインデックス。
    let mut cur: Vec<usize> = (0..total).collect();
    let mut depth = 0usize;
    loop {
        let mut counts: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
        for &i in &cur {
            if let Some(c) = dirs[i].get(depth) {
                *counts.entry(*c).or_insert(0) += 1;
            }
        }
        // 同数のときも結果が一定になるよう、占有数→名前の順で最大を選ぶ。
        let Some((&top, &top_n)) = counts.iter().max_by(|a, b| a.1.cmp(b.1).then(b.0.cmp(a.0)))
        else {
            break;
        };
        if top_n * 100 < ROOT_DOMINANT_PERCENT * total {
            break;
        }
        cur.retain(|&i| dirs[i].get(depth) == Some(&top));
        depth += 1;
    }
    if depth == 0 {
        return None;
    }
    // 支配グループの先頭パスから、depth 個目の成分の終端までを元の区切り文字ごと切り出す
    // (区切りは 1 バイトなので、成分長の和 + 区切り数で終端位置が決まる)。
    let first = paths[cur[0]];
    let end: usize = dirs[cur[0]][..depth].iter().map(|c| c.len()).sum::<usize>() + (depth - 1);
    let dir = &first[..end];
    if dir.len() < 3 {
        return None;
    }
    Some(dir.to_string())
}

/// 1 曲分の `tracks` 行と、track_id / persistent_id で紐づく全依存行を削除する。
/// 削除対象が存在して実際に消えたら `true`。
///
/// 「トラック行を消すすべての経路」(ライブラリからの削除・同期のエビクション) は
/// 必ずここを通す。テーブルが増えたときの消し漏れをこの 1 箇所に集約するため。
/// トランザクションは張らないので、呼び出し側でまとめること
/// (`&Connection` は `Transaction` からの deref も受け付ける)。
pub fn delete_track_cascade(conn: &Connection, track_id: i64) -> Result<bool> {
    // 解析結果 / 同期メタは persistent_id キーなので tracks 行から引く。
    let persistent_id: Option<String> = conn
        .query_row(
            "SELECT persistent_id FROM tracks WHERE track_id = ?1",
            params![track_id],
            |row| row.get(0),
        )
        .optional()?
        .flatten();

    // track_id キーの依存行。
    conn.execute(
        "DELETE FROM playlist_tracks WHERE track_id = ?1",
        params![track_id],
    )?;
    conn.execute(
        "DELETE FROM recent_tracks WHERE track_id = ?1",
        params![track_id],
    )?;
    conn.execute(
        "DELETE FROM track_tags WHERE track_id = ?1",
        params![track_id],
    )?;
    // 旧スキーマ (track_analysis の PK が track_id だった頃) 由来で persistent_id が
    // 一致しない行が残っていても掃除できるよう、track_id でも消しておく。
    conn.execute(
        "DELETE FROM track_analysis WHERE track_id = ?1",
        params![track_id],
    )?;

    // persistent_id キーの依存行。
    if let Some(pid) = persistent_id.as_deref() {
        conn.execute(
            "DELETE FROM track_analysis WHERE persistent_id = ?1",
            params![pid],
        )?;
        conn.execute(
            "DELETE FROM sync_track WHERE persistent_id = ?1",
            params![pid],
        )?;
    }

    Ok(conn.execute("DELETE FROM tracks WHERE track_id = ?1", params![track_id])? > 0)
}

/// [`Database::edit_genre_tags`] の結果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GenreTagEdit {
    /// その track_id の曲が無い。
    NotFound,
    /// タグの集合が変わらないので何も書いていない。
    Unchanged,
    /// 書き換えた。中身は新しい genre (タグが無くなれば `None`)。
    Changed(Option<String>),
}

/// [`TrackEdit`] の入力の誤り (何も書き換える前に見つける)。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InvalidTrackEdit {
    /// Key の手動上書き (`key_camelot_user`) が Camelot として解釈できない。
    Key(String),
    /// rating が 0..=100 の外。
    Rating(i64),
}

impl std::fmt::Display for InvalidTrackEdit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            InvalidTrackEdit::Key(raw) => write!(f, "invalid Camelot key: {raw}"),
            InvalidTrackEdit::Rating(v) => write!(f, "rating must be between 0 and 100: {v}"),
        }
    }
}

/// 検証・正規化済みの [`TrackEdit`]。[`Database::update_track`] はこれだけを受け取る。
///
/// 作る方法は [`CheckedTrackEdit::new`] のみ。Key の手動上書きは正規形
/// (`Some(Some("8A"))`) か解除 (`Some(None)`)、rating は 0..=100 になっている。
#[derive(Debug, Clone)]
pub struct CheckedTrackEdit(TrackEdit);

impl CheckedTrackEdit {
    /// 入力を検証して正規化する。不正なら何も書かないまま [`InvalidTrackEdit`]。
    pub fn new(edit: &TrackEdit) -> std::result::Result<Self, InvalidTrackEdit> {
        let mut edit = edit.clone();
        if let Some(key) = &edit.key_camelot_user {
            edit.key_camelot_user = Some(normalize_key_override(key.as_deref())?);
        }
        if let Some(rating) = edit.rating {
            if !crate::rating::RATING_RANGE.contains(&rating) {
                return Err(InvalidTrackEdit::Rating(rating));
            }
        }
        for v in [
            &mut edit.sort_name,
            &mut edit.sort_artist,
            &mut edit.sort_album,
            &mut edit.sort_album_artist,
        ] {
            // 読みは前後の空白を落とす。空 (空白のみ) は「未設定に戻す」(DB は NULL)。
            if let Some(s) = v {
                *s = s.trim().to_string();
            }
        }
        Ok(Self(edit))
    }

    /// 検証・正規化済みの中身。
    pub fn as_edit(&self) -> &TrackEdit {
        &self.0
    }
}

/// Key の手動上書きの入力を DB に入れる値へ正規化する (規則はここ 1 か所)。
/// `None` / 空白のみ → `None` (上書き解除)、Camelot 表記 → 正規形 ("08a" → "8A")、
/// それ以外はエラー。
fn normalize_key_override(
    raw: Option<&str>,
) -> std::result::Result<Option<String>, InvalidTrackEdit> {
    match raw.map(str::trim) {
        None | Some("") => Ok(None),
        Some(raw) => crate::analyzer::similarity::normalize_camelot(raw)
            .map(Some)
            .ok_or_else(|| InvalidTrackEdit::Key(raw.to_string())),
    }
}

/// `get_track_by_track_id` / `get_tracks_by_ids` が共有する単曲取得 SQL。
const TRACK_BY_TRACK_ID_SQL: &str = concat!(
    "SELECT ",
    track_columns!(),
    " FROM tracks WHERE track_id = ?1"
);

pub fn row_to_track(row: &rusqlite::Row) -> rusqlite::Result<Track> {
    Ok(Track {
        id: row.get(0)?,
        track_id: row.get(1)?,
        persistent_id: row.get(2)?,
        name: row.get(3)?,
        artist: row.get(4)?,
        album_artist: row.get(5)?,
        composer: row.get(6)?,
        album: row.get(7)?,
        genre: row.get(8)?,
        year: row.get(9)?,
        rating: row.get(10)?,
        play_count: row.get(11)?,
        skip_count: row.get(12)?,
        total_time_ms: row.get(13)?,
        date_added: row.get(14)?,
        date_modified: row.get(15)?,
        bpm: row.get(16)?,
        comments: row.get(17)?,
        location_raw: row.get(18)?,
        location_path: row.get(19)?,
        track_type: row.get(20)?,
        disabled: row.get::<_, i32>(21)? != 0,
        compilation: row.get::<_, i32>(22)? != 0,
        disc_number: row.get(23)?,
        disc_count: row.get(24)?,
        track_number: row.get(25)?,
        track_count: row.get(26)?,
        file_exists: row.get::<_, i32>(27)? != 0,
        last_played: row.get(28)?,
        // 技術メタデータ列 (#171) は列名で引く。`SELECT *` (search_text が 29 番目に来る)
        // でも明示列リストでも同じように読めるようにするため。
        bitrate_kbps: row.get("bitrate_kbps")?,
        sample_rate_hz: row.get("sample_rate_hz")?,
        bit_depth: row.get("bit_depth")?,
        channels: row.get("channels")?,
        file_size_bytes: row.get("file_size_bytes")?,
        codec: row.get("codec")?,
        // SELECT * 経由 (列順がスキーマ順) でも引けるよう列名で取る。
        key_camelot_user: row.get("key_camelot_user")?,
        grouping: row.get("grouping")?,
        sort_name: row.get("sort_name")?,
        sort_artist: row.get("sort_artist")?,
        sort_album: row.get("sort_album")?,
        sort_album_artist: row.get("sort_album_artist")?,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use rusqlite::params;

    use super::{
        album_order_by, artist_order_by, common_dir_prefix, compute_search_text, merge_tag,
        parent_dir_display, remove_tag, split_genre_tags, AlbumScope, ALBUM_KEY_EXPR,
    };
    use crate::db::Database;

    fn checked(edit: &crate::models::TrackEdit) -> super::CheckedTrackEdit {
        super::CheckedTrackEdit::new(edit).unwrap()
    }

    /// update_track は Key の UPDATE と本体の UPDATE を 1 トランザクションで行う。
    /// 本体の UPDATE が失敗したら、先に実行した Key の上書きも残らない。
    #[test]
    fn update_track_key_and_body_are_atomic() {
        let db = Database::open_memory().unwrap();
        db.conn
            .execute(
                "INSERT INTO tracks (track_id, name, file_exists) VALUES (1, 'Song', 1)",
                [],
            )
            .unwrap();
        // 本体の UPDATE だけを失敗させる (name の変更を拒否するトリガー)。
        db.conn
            .execute_batch(
                "CREATE TEMP TRIGGER reject_name BEFORE UPDATE OF name ON tracks
                 BEGIN SELECT RAISE(ABORT, 'name is frozen'); END;",
            )
            .unwrap();
        let edit = crate::models::TrackEdit {
            name: Some("Renamed".into()),
            key_camelot_user: Some(Some("8A".into())),
            ..Default::default()
        };
        assert!(db.update_track(1, &checked(&edit)).is_err());
        let t = db.get_track_by_track_id(1).unwrap().unwrap();
        assert_eq!(t.name.as_deref(), Some("Song"));
        assert_eq!(t.key_camelot_user, None, "Key だけ書き換わっていないこと");

        // Key だけの編集は従来どおり通り、date_modified は進めない。
        db.conn.execute_batch("DROP TRIGGER reject_name").unwrap();
        let key_only = crate::models::TrackEdit {
            key_camelot_user: Some(Some("08a".into())),
            ..Default::default()
        };
        db.update_track(1, &checked(&key_only)).unwrap();
        let t = db.get_track_by_track_id(1).unwrap().unwrap();
        assert_eq!(t.key_camelot_user.as_deref(), Some("8A"));
        assert_eq!(t.date_modified, None);

        // 不正キーは DB 層に届く前 (CheckedTrackEdit::new) で弾かれる。
        let bad = crate::models::TrackEdit {
            key_camelot_user: Some(Some("nope".into())),
            ..Default::default()
        };
        assert_eq!(
            super::CheckedTrackEdit::new(&bad).unwrap_err().to_string(),
            "invalid Camelot key: nope"
        );
    }

    /// ジャンルのタグ単位一致は共通テストベクタ (tests/vectors/genre-match.json) で固定する。
    /// 純関数 `genre_has_tags` と、SQL 経由 (`genre:` 検索 = `has_genre_tag`) の両方が同じ結果になること。
    #[test]
    fn genre_match_vectors() {
        use crate::text_fold::FoldLevel;

        let json: serde_json::Value =
            serde_json::from_str(include_str!("../../../tests/vectors/genre-match.json")).unwrap();
        let cases = json["cases"].as_array().unwrap();
        assert!(cases.len() >= 20, "ベクタが読めていない");
        for case in cases {
            let name = case["name"].as_str().unwrap();
            let genre = case["genre"].as_str();
            let query = case["query"].as_str().unwrap();
            let level_name = case["level"].as_str().unwrap_or("standard");
            let level = FoldLevel::from_state(Some(level_name));
            assert_eq!(level.as_str(), level_name, "{name}: 未知の level");
            let want = case["match"].as_bool().unwrap();

            // 純関数 (genre が NULL の曲は一致しない)。
            let got = genre.is_some_and(|g| super::genre_has_tags(g, query, level));
            assert_eq!(got, want, "genre_has_tags: {name}");

            // SQL 関数 (検索構文・API が使う経路)。
            let db = Database::open_memory().unwrap();
            db.conn
                .execute(
                    "INSERT INTO tracks (track_id, name, genre, file_exists) VALUES (1, 'T', ?1, 1)",
                    params![genre],
                )
                .unwrap();
            let got: bool = db
                .conn
                .query_row(
                    "SELECT has_genre_tag(genre, ?1, ?2) FROM tracks",
                    params![query, level.as_i64()],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(got, want, "has_genre_tag: {name}");

            // API の ?genre= 経路 (search_tracks_with_genre)。fold レベルは DB の設定から読む。
            db.set_state("search_fold_level", level_name).unwrap();
            let hits = db
                .search_tracks_with_genre("", Some(query), 10, 0, None, None)
                .unwrap();
            assert_eq!(!hits.is_empty(), want, "search_tracks_with_genre: {name}");
        }
    }

    /// 検索構文の `genre:` はタグ単位の完全一致 (部分一致ではない)。フリーテキストは従来どおり部分一致。
    #[test]
    fn genre_field_is_tag_exact() {
        let db = Database::open_memory().unwrap();
        for (id, genre) in [
            (1, Some("House")),
            (2, Some("DeepHouse")),
            (3, Some("House Techno")),
            (4, Some("Electronic/Dance")),
            (5, None),
        ] {
            db.conn
                .execute(
                    "INSERT INTO tracks (track_id, name, genre, file_exists) VALUES (?1, ?2, ?3, 1)",
                    params![id, format!("T{id}"), genre],
                )
                .unwrap();
            db.recompute_search_text(id).unwrap();
        }
        assert_eq!(ids(&db, "genre:house"), vec![1, 3]);
        assert_eq!(ids(&db, "genre:deephouse"), vec![2]);
        assert_eq!(ids(&db, "genre:\"House Techno\""), vec![3]);
        assert_eq!(ids(&db, "genre:house genre:techno"), vec![3]);
        assert!(ids(&db, "genre:electronic").is_empty());
        assert_eq!(ids(&db, "genre:Electronic/Dance"), vec![4]);
        // フィールド指定なしは部分一致のまま (DeepHouse も拾う)。
        assert_eq!(ids(&db, "house"), vec![1, 2, 3]);
    }

    /// edit_genre_tags: タグの集合が変わらなければ何も書かない。複数の追加・削除は 1 回で反映。
    #[test]
    fn edit_genre_tags_skips_no_op_and_applies_all_at_once() {
        use super::GenreTagEdit;
        let db = Database::open_memory().unwrap();
        db.conn
            .execute_batch(
                "INSERT INTO tracks (track_id, name, genre, file_exists, date_modified) VALUES
                   (1, 'A', 'House; Techno', 1, '2020-01-01T00:00:00Z'),
                   (2, 'B', NULL, 1, '2020-01-01T00:00:00Z');",
            )
            .unwrap();
        let get = |id| db.get_track_by_track_id(id).unwrap().unwrap();

        // 既にあるタグの追加 / 無いタグの削除 / 何も指定しない → 変化なし (旧区切りも正規化しない)。
        for (add, remove) in [
            (vec!["house"], vec![]),
            (vec![], vec!["Trance"]),
            (vec![], vec![]),
        ] {
            assert_eq!(
                db.edit_genre_tags(1, &add, &remove).unwrap(),
                GenreTagEdit::Unchanged
            );
        }
        assert_eq!(get(1).genre.as_deref(), Some("House; Techno"));
        assert_eq!(
            get(1).date_modified.as_deref(),
            Some("2020-01-01T00:00:00Z")
        );
        assert_eq!(
            db.edit_genre_tags(2, &[], &["House"]).unwrap(),
            GenreTagEdit::Unchanged
        );
        assert_eq!(get(2).genre, None);
        assert_eq!(
            db.edit_genre_tags(99, &["X"], &[]).unwrap(),
            GenreTagEdit::NotFound
        );

        // 追加 2 つ + 削除 1 つを 1 回で。
        assert_eq!(
            db.edit_genre_tags(1, &["Acid", "Dub"], &["techno"])
                .unwrap(),
            GenreTagEdit::Changed(Some("House Acid Dub".into()))
        );
        assert_ne!(
            get(1).date_modified.as_deref(),
            Some("2020-01-01T00:00:00Z")
        );
        // 最後の 1 つを外すと NULL。
        db.edit_genre_tags(2, &["House"], &[]).unwrap();
        assert_eq!(
            db.edit_genre_tags(2, &[], &["House"]).unwrap(),
            GenreTagEdit::Changed(None)
        );
        assert_eq!(get(2).genre, None);
    }

    /// rating だけの編集は date_modified を進めない (set_rating と同じ規則)。
    /// ほかの項目と一緒なら、その項目のぶん date_modified は進む。範囲外は検証で弾く。
    #[test]
    fn update_track_rating_does_not_touch_date_modified() {
        let db = Database::open_memory().unwrap();
        db.conn
            .execute(
                "INSERT INTO tracks (track_id, name, rating, file_exists, date_modified)
                 VALUES (1, 'Song', 20, 1, '2020-01-01T00:00:00Z')",
                [],
            )
            .unwrap();
        let get = || db.get_track_by_track_id(1).unwrap().unwrap();

        let rating_only = crate::models::TrackEdit {
            rating: Some(70),
            ..Default::default()
        };
        db.update_track(1, &checked(&rating_only)).unwrap();
        assert_eq!(get().rating, Some(70));
        assert_eq!(get().date_modified.as_deref(), Some("2020-01-01T00:00:00Z"));

        // set_rating も同じ (範囲外は 0..=100 に収める)。
        db.set_rating(1, 250).unwrap();
        assert_eq!(get().rating, Some(100));
        db.set_rating(1, -3).unwrap();
        assert_eq!(get().rating, Some(0));
        assert_eq!(get().date_modified.as_deref(), Some("2020-01-01T00:00:00Z"));

        let with_name = crate::models::TrackEdit {
            name: Some("Renamed".into()),
            rating: Some(40),
            ..Default::default()
        };
        db.update_track(1, &checked(&with_name)).unwrap();
        assert_eq!(get().rating, Some(40));
        assert_ne!(get().date_modified.as_deref(), Some("2020-01-01T00:00:00Z"));

        for bad in [-1, 101, 250] {
            let edit = crate::models::TrackEdit {
                rating: Some(bad),
                ..Default::default()
            };
            assert_eq!(
                super::CheckedTrackEdit::new(&edit).unwrap_err(),
                super::InvalidTrackEdit::Rating(bad)
            );
        }
        for ok in [0, 100] {
            let edit = crate::models::TrackEdit {
                rating: Some(ok),
                ..Default::default()
            };
            assert!(super::CheckedTrackEdit::new(&edit).is_ok());
        }
    }

    /// 別名付きの列リストは、別名なしの各列に `t.` を付けたものと一致すること。
    #[test]
    fn track_columns_t_is_prefixed_track_columns() {
        let prefixed: Vec<String> = super::TRACK_COLUMNS
            .split(',')
            .map(|c| format!("t.{}", c.trim()))
            .collect();
        let aliased: Vec<&str> = super::TRACK_COLUMNS_T.split(',').map(str::trim).collect();
        assert_eq!(prefixed, aliased);
    }

    /// album_order_by は全分岐で `album_key ASC` を最終タイブレークに持つこと
    /// (LIMIT/OFFSET のページ間で並びが揺れないため)。
    #[test]
    fn album_order_by_always_ends_with_album_key_tiebreak() {
        for field in [
            None,
            Some("albumArtist"),
            Some("album"),
            Some("year"),
            Some("dateAdded"),
            Some("rating"),
            Some("playCount"),
            Some("bogus"),
        ] {
            for order in [None, Some("asc"), Some("desc")] {
                let sql = album_order_by(field, order);
                assert!(
                    sql.ends_with(", album_key ASC"),
                    "missing tie-break for {field:?}/{order:?}: {sql}"
                );
            }
        }
        assert_eq!(
            album_order_by(Some("year"), Some("desc")),
            "(year IS NULL), year DESC, \
             sort_key(album_artist_sort, album_artist) COLLATE NATSORT ASC, \
             sort_key(album_sort, album) COLLATE NATSORT ASC, album_key ASC"
        );
    }

    /// Standard 高速パス: 検索が `search_text` 1 列を見て、字体ゆれ (ひらがな⇔カタカナ・
    /// 全角英字・繁体字) を吸収して従来と同じ結果を返すこと。insert_track 経路で
    /// search_text が必ず埋まることも同時に保証する。
    #[test]
    fn search_fast_path_folds_variants() {
        use crate::itunes_xml::parser::{PlistValue, RawTrack};
        let db = Database::open_memory().unwrap();
        // 既定 (search_fold_level 未設定) は Standard なので高速パスが効く。
        let mut imported_persistent_ids = HashSet::new();
        let mut imported_track_ids = HashSet::new();
        let mut mk = |tid: i64, name: &str, artist: &str| {
            let mut raw = RawTrack::default();
            raw.fields
                .insert("Track ID".to_string(), PlistValue::Int(tid));
            raw.fields
                .insert("Name".to_string(), PlistValue::Str(name.to_string()));
            raw.fields
                .insert("Artist".to_string(), PlistValue::Str(artist.to_string()));
            db.insert_track(
                &raw,
                "",
                true,
                &mut imported_persistent_ids,
                &mut imported_track_ids,
            )
            .unwrap();
        };
        mk(1, "さくら", "ＡＢＣ"); // ひらがな + 全角英字
        mk(2, "桜の歌", "圖書館"); // 繁体字を含む

        // insert で search_text が NULL でないこと。
        let st: Option<String> = db
            .conn
            .query_row(
                "SELECT search_text FROM tracks WHERE track_id = 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(st.is_some() && !st.unwrap().is_empty());

        // カタカナで検索 → ひらがなの曲にヒット (字体ゆれ吸収)。
        let hits = db.search_tracks("サクラ", 100, 0, None, None).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].track_id, 1);

        // 半角英字 (小文字) で全角 ＡＢＣ にヒット。
        let hits = db.search_tracks("abc", 100, 0, None, None).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].track_id, 1);

        // 簡体字 图 で繁体字 圖 にヒット (Standard の漢字フォールド)。
        let hits = db.search_tracks("图书馆", 100, 0, None, None).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].track_id, 2);
    }

    /// get_tracks_by_ids: 入力順を保ち、欠損 ID はスキップし、重複 ID は重複のまま返す
    /// (prepare_cached で statement を使い回しても ID ごとの単曲取得と同じ結果)。
    #[test]
    fn get_tracks_by_ids_keeps_input_order_and_skips_missing() {
        use crate::itunes_xml::parser::{PlistValue, RawTrack};
        let db = Database::open_memory().unwrap();
        let mut imported_persistent_ids = HashSet::new();
        let mut imported_track_ids = HashSet::new();
        for (tid, name) in [(1i64, "one"), (2, "two"), (3, "three")] {
            let mut raw = RawTrack::default();
            raw.fields
                .insert("Track ID".to_string(), PlistValue::Int(tid));
            raw.fields
                .insert("Name".to_string(), PlistValue::Str(name.to_string()));
            db.insert_track(
                &raw,
                "",
                true,
                &mut imported_persistent_ids,
                &mut imported_track_ids,
            )
            .unwrap();
        }
        let got = db.get_tracks_by_ids(&[3, 99, 1, 3, 2]).unwrap();
        let ids: Vec<i64> = got.iter().map(|t| t.track_id).collect();
        assert_eq!(ids, vec![3, 1, 3, 2]);
        assert_eq!(got[0].name.as_deref(), Some("three"));
        for t in &got {
            let single = db.get_track_by_track_id(t.track_id).unwrap().unwrap();
            assert_eq!(single.name, t.name);
            assert_eq!(single.persistent_id, t.persistent_id);
        }
        assert!(db.get_tracks_by_ids(&[]).unwrap().is_empty());
    }

    /// ライブラリからの削除で、tracks 行と全依存行 (プレイリスト所属 / 再生履歴 /
    /// 解析結果 / 同期メタ) が一緒に消え、他の曲の行は残ること。
    /// テーブルを増やしたのに delete_track_cascade を更新し忘れると、ここが落ちる。
    #[test]
    fn delete_tracks_removes_dependent_rows() {
        let db = Database::open_memory().unwrap();
        for (tid, pid) in [(1i64, "AAAAAAAAAAAAAAA1"), (2, "AAAAAAAAAAAAAAA2")] {
            db.conn
                .execute(
                    "INSERT INTO tracks (track_id, persistent_id, name, file_exists)
                     VALUES (?1, ?2, 'song', 1)",
                    params![tid, pid],
                )
                .unwrap();
            db.conn
                .execute(
                    "INSERT INTO playlist_tracks (playlist_id, track_id, sort_index)
                     VALUES (10, ?1, 0)",
                    params![tid],
                )
                .unwrap();
            db.conn
                .execute(
                    "INSERT INTO recent_tracks (track_id) VALUES (?1)",
                    params![tid],
                )
                .unwrap();
            db.conn
                .execute(
                    "INSERT INTO track_analysis (persistent_id, track_id, version, bpm)
                     VALUES (?1, ?2, 1, 128.0)",
                    params![pid, tid],
                )
                .unwrap();
            db.conn
                .execute(
                    "INSERT INTO sync_track (persistent_id, source_id, pulled_at)
                     VALUES (?1, 1, '2024-01-01T00:00:00Z')",
                    params![pid],
                )
                .unwrap();
        }

        // 存在しない ID を混ぜても件数は実際に消えた分だけ。
        assert_eq!(db.delete_tracks(&[1, 999]).unwrap().len(), 1);

        let count = |sql: &str| -> i64 { db.conn.query_row(sql, [], |r| r.get(0)).unwrap() };
        assert_eq!(count("SELECT COUNT(*) FROM tracks WHERE track_id = 1"), 0);
        assert_eq!(
            count("SELECT COUNT(*) FROM playlist_tracks WHERE track_id = 1"),
            0
        );
        assert_eq!(
            count("SELECT COUNT(*) FROM recent_tracks WHERE track_id = 1"),
            0
        );
        assert_eq!(
            count("SELECT COUNT(*) FROM track_analysis WHERE track_id = 1"),
            0
        );
        assert_eq!(
            count("SELECT COUNT(*) FROM sync_track WHERE persistent_id = 'AAAAAAAAAAAAAAA1'"),
            0
        );

        // 残した曲の行は一切触られていない。
        assert_eq!(count("SELECT COUNT(*) FROM tracks WHERE track_id = 2"), 1);
        assert_eq!(
            count("SELECT COUNT(*) FROM playlist_tracks WHERE track_id = 2"),
            1
        );
        assert_eq!(
            count("SELECT COUNT(*) FROM recent_tracks WHERE track_id = 2"),
            1
        );
        assert_eq!(
            count("SELECT COUNT(*) FROM track_analysis WHERE track_id = 2"),
            1
        );
        assert_eq!(
            count("SELECT COUNT(*) FROM sync_track WHERE persistent_id = 'AAAAAAAAAAAAAAA2'"),
            1
        );
    }

    /// 曲を削除すると track_tags の行も消え、他の曲のタグ付けと tags 行は残ること。
    #[test]
    fn delete_tracks_removes_track_tags() {
        let db = Database::open_memory().unwrap();
        for tid in [1_i64, 2] {
            db.conn
                .execute(
                    "INSERT INTO tracks (track_id, name, file_exists) VALUES (?1, 't', 1)",
                    params![tid],
                )
                .unwrap();
        }
        db.add_tag_to_tracks(&[1, 2], "bridge").unwrap();
        db.add_tag_to_tracks(&[1], "mood:dreamy").unwrap();

        assert_eq!(db.delete_tracks(&[1]).unwrap().len(), 1);

        let count = |sql: &str| -> i64 { db.conn.query_row(sql, [], |r| r.get(0)).unwrap() };
        assert_eq!(
            count("SELECT COUNT(*) FROM track_tags WHERE track_id = 1"),
            0
        );
        assert_eq!(
            count("SELECT COUNT(*) FROM track_tags WHERE track_id = 2"),
            1
        );
        // タグ行自体は残す (remove_tag_from_tracks と同じ方針)。
        assert_eq!(count("SELECT COUNT(*) FROM tags"), 2);
    }

    /// persistent_id が無い曲 (ローカル追加直後など) でも削除できること。
    #[test]
    fn delete_tracks_handles_missing_persistent_id() {
        let db = Database::open_memory().unwrap();
        db.conn
            .execute(
                "INSERT INTO tracks (track_id, name, file_exists) VALUES (7, 'no pid', 1)",
                [],
            )
            .unwrap();
        db.conn
            .execute(
                "INSERT INTO track_analysis (persistent_id, track_id, version) VALUES ('X', 7, 1)",
                [],
            )
            .unwrap();
        assert_eq!(db.delete_tracks(&[7]).unwrap().len(), 1);
        let left: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM track_analysis", [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, 0);
    }

    /// update_track / genre タグ更新で search_text が再計算され、新しい値で検索できること。
    #[test]
    fn search_text_recomputed_on_update() {
        let db = Database::open_memory().unwrap();
        db.conn
            .execute(
                "INSERT INTO tracks (track_id, name, file_exists) VALUES (1, 'old', 1)",
                [],
            )
            .unwrap();
        // 直 INSERT は search_text が NULL のまま → 起動時バックフィルが無いインメモリでも
        // recompute されるのは update 経路。まず明示的に埋めるため update_track を使う。
        let edit = crate::models::TrackEdit {
            name: Some("みどり".to_string()),
            ..Default::default()
        };
        db.update_track(1, &checked(&edit)).unwrap();
        // カタカナで検索 → 更新後の名前にヒット。
        assert_eq!(
            db.search_tracks("ミドリ", 100, 0, None, None)
                .unwrap()
                .len(),
            1
        );
        // 古い名前ではヒットしない。
        assert_eq!(
            db.search_tracks("old", 100, 0, None, None).unwrap().len(),
            0
        );

        // genre タグ追加でも search_text が更新される。
        db.edit_genre_tags(1, &["ハウス"], &[]).unwrap();
        assert_eq!(
            db.search_tracks("はうす", 100, 0, None, None)
                .unwrap()
                .len(),
            1
        );
    }

    /// API 応答用の実効 BPM 補完: タグが無い曲だけ解析値 (四捨五入) で埋める。
    #[test]
    fn fill_effective_bpm_uses_analysis_only_when_tag_missing() {
        let db = fielded_db();
        db.conn
            .execute_batch(
                "UPDATE tracks SET bpm = 140 WHERE track_id = 2;
                 INSERT INTO track_analysis (persistent_id, track_id, version, bpm)
                 VALUES ('P2', 2, 1, 99.0);",
            )
            .unwrap();
        let mut ts = db.get_tracks_by_ids(&[1, 2, 3]).unwrap();
        db.fill_effective_bpm(&mut ts).unwrap();
        let bpm = |id: i64| ts.iter().find(|t| t.track_id == id).unwrap().bpm;
        assert_eq!(bpm(1), Some(123)); // 解析 123.0
        assert_eq!(bpm(2), Some(140)); // タグ優先
        assert_eq!(bpm(3), None); // どちらも無し
                                  // DB の値は変えない。
        assert_eq!(db.get_track_by_track_id(1).unwrap().unwrap().bpm, None);
    }

    /// ジャンルは空白 (と `;` `,`) で分割する。`/` は区切りではない。
    #[test]
    fn genre_tags_split_on_whitespace_and_legacy_separators() {
        assert_eq!(
            split_genre_tags("Anime Remix Eurobeat"),
            vec!["Anime", "Remix", "Eurobeat"]
        );
        assert_eq!(split_genre_tags("DeepHouse"), vec!["DeepHouse"]);
        assert_eq!(split_genre_tags("House; Techno"), vec!["House", "Techno"]);
        assert_eq!(split_genre_tags("R&B/Soul"), vec!["R&B/Soul"]);
        assert_eq!(
            split_genre_tags("  House \t Techno ,, ; Trance  "),
            vec!["House", "Techno", "Trance"]
        );
        assert!(split_genre_tags(" ; , ").is_empty());
        // 追加: 旧 "; " 区切りは空白 1 つへ正規化。大小無視で重複は無視。
        assert_eq!(merge_tag("House; Techno", "Trance"), "House Techno Trance");
        assert_eq!(merge_tag("House  Techno", "trance"), "House Techno trance");
        assert_eq!(merge_tag("House; Techno", "house"), "House; Techno");
        assert_eq!(merge_tag("", "Techno"), "Techno");
        assert_eq!(merge_tag("House", " "), "House");
        // 削除: 大小無視、空白 1 つで連結し直す。
        assert_eq!(remove_tag("House; Techno Trance", "techno"), "House Trance");
        assert_eq!(remove_tag("House", "Techno"), "House");
        assert_eq!(remove_tag("House", "house"), "");

        let db = Database::open_memory().unwrap();
        db.conn
            .execute_batch(
                "INSERT INTO tracks (track_id, name, genre, file_exists) VALUES
                   (1, 'a', 'DeepHouse', 1),
                   (2, 'b', 'DeepHouse; Techno', 1);",
            )
            .unwrap();
        let tags = db.get_all_genre_tags().unwrap();
        let pairs: Vec<(String, i64)> = tags.into_iter().map(|t| (t.tag, t.count)).collect();
        assert_eq!(
            pairs,
            vec![("DeepHouse".to_string(), 2), ("Techno".to_string(), 1)]
        );
    }

    /// `tag:` 検索: value のみ / namespace+value の両方。
    #[test]
    fn search_tracks_tag_filter() {
        let db = Database::open_memory().unwrap();
        for tid in [1_i64, 2, 3] {
            db.conn
                .execute(
                    "INSERT INTO tracks (track_id, name, file_exists) VALUES (?1, 't', 1)",
                    rusqlite::params![tid],
                )
                .unwrap();
        }
        db.add_tag_to_tracks(&[1], "bridge").unwrap();
        db.add_tag_to_tracks(&[2], "mood:dreamy").unwrap();
        db.add_tag_to_tracks(&[3], "mood:uplifting").unwrap();

        let hits = db.search_tracks("tag:bridge", 100, 0, None, None).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].track_id, 1);

        let hits = db
            .search_tracks("tag:mood:dreamy", 100, 0, None, None)
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].track_id, 2);

        // value のみは namespace を問わず一致
        let hits = db.search_tracks("tag:dreamy", 100, 0, None, None).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].track_id, 2);
    }

    /// `tag:` は artist:/genre: と同様に大文字小文字を区別しない。
    #[test]
    fn search_tracks_tag_filter_is_case_insensitive() {
        let db = Database::open_memory().unwrap();
        for tid in [1_i64, 2] {
            db.conn
                .execute(
                    "INSERT INTO tracks (track_id, name, file_exists) VALUES (?1, 't', 1)",
                    rusqlite::params![tid],
                )
                .unwrap();
        }
        db.add_tag_to_tracks(&[1], "Bridge").unwrap();
        db.add_tag_to_tracks(&[2], "Mood:Dreamy").unwrap();

        for q in ["tag:bridge", "tag:BRIDGE", "tag:Bridge"] {
            let hits = db.search_tracks(q, 100, 0, None, None).unwrap();
            assert_eq!(hits.len(), 1, "{q}");
            assert_eq!(hits[0].track_id, 1);
        }
        for q in ["tag:mood:dreamy", "tag:MOOD:DREAMY", "tag:dreamy"] {
            let hits = db.search_tracks(q, 100, 0, None, None).unwrap();
            assert_eq!(hits.len(), 1, "{q}");
            assert_eq!(hits[0].track_id, 2);
        }
    }

    /// Rust 側 compute_search_text と SQL 側 SEARCH_TEXT_EXPR が一致すること
    /// (両者がズレると insert と backfill/recompute で別の値になり検索が破綻する)。
    #[test]
    fn compute_search_text_matches_sql_expr() {
        let db = Database::open_memory().unwrap();
        let rust_val = compute_search_text([
            Some("Sakura"),
            Some("サクラ"),
            None,
            Some("圖書館"),
            Some("House"),
            None,
        ]);
        db.conn
            .execute(
                "INSERT INTO tracks (track_id, name, artist, album, album_artist, genre, comments, file_exists)
                 VALUES (1, 'Sakura', 'サクラ', NULL, '圖書館', 'House', NULL, 1)",
                [],
            )
            .unwrap();
        let sql_val: String = db
            .conn
            .query_row(
                &format!(
                    "SELECT {} FROM tracks WHERE track_id = 1",
                    super::SEARCH_TEXT_EXPR
                ),
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(rust_val, sql_val);
    }

    /// フィールド検索のテスト用ライブラリ。artist/album/genre/year/rating/comments を
    /// 一通り持たせ、track 1 のみ解析済み (track_analysis 行あり) にする。
    fn fielded_db() -> Database {
        let db = Database::open_memory().unwrap();
        db.conn
            .execute_batch(
                "INSERT INTO tracks
                   (track_id, name, artist, album, album_artist, genre, year, rating, comments, file_exists)
                 VALUES
                   (1,'One More Time','Daft Punk','Discovery','Daft Punk','House',2001,100,'club classic',1),
                   (2,'Around the World','Daft Punk','Homework','Daft Punk','House',1997,80,'early single',1),
                   (3,'Windowlicker','Aphex Twin','Windowlicker','Aphex Twin','IDM',1999,NULL,'weird',1),
                   (4,'さくら','ＡＢＣ','Spring','ABC Band','J-Pop',2015,40,'メモ',1);
                 INSERT INTO track_analysis (persistent_id, track_id, version, bpm, key_camelot, energy)
                 VALUES ('P1', 1, 1, 123.0, '8A', 0.8);",
            )
            .unwrap();
        db
    }

    fn ids(db: &Database, q: &str) -> Vec<i64> {
        let mut v: Vec<i64> = db
            .search_tracks(q, 100, 0, None, None)
            .unwrap()
            .into_iter()
            .map(|t| t.track_id)
            .collect();
        v.sort_unstable();
        v
    }

    /// テキスト系フィールド (artist/album/albumartist/genre/comment) の部分一致。
    /// 引用符付きの値と、フリーテキストとの AND 結合も確認する。
    #[test]
    fn fielded_text_operators() {
        let db = fielded_db();
        assert_eq!(ids(&db, "artist:\"daft punk\""), vec![1, 2]);
        assert_eq!(ids(&db, "artist:daft"), vec![1, 2]);
        assert_eq!(ids(&db, "album:homework"), vec![2]);
        assert_eq!(ids(&db, "albumartist:aphex"), vec![3]);
        assert_eq!(ids(&db, "album_artist:aphex"), vec![3]);
        assert_eq!(ids(&db, "genre:idm"), vec![3]);
        assert_eq!(ids(&db, "comment:classic"), vec![1]);
        // フィールド指定同士 / フリーテキストとの AND。
        assert_eq!(ids(&db, "artist:\"daft punk\" album:discovery"), vec![1]);
        assert_eq!(ids(&db, "artist:daft world"), vec![2]);
        // 値が空のトークンはフィールド指定として扱わない (フリーテキスト扱いで 0 件)。
        assert!(ids(&db, "artist:").is_empty());
    }

    /// テキスト系フィールドもフリーテキストと同じ fold レベルで比較されること
    /// (既定 Standard: 全角/半角・ひらがな/カタカナのゆれを吸収)。
    #[test]
    fn fielded_text_operators_fold_variants() {
        let db = fielded_db();
        assert_eq!(ids(&db, "artist:abc"), vec![4]); // 半角 abc → 全角 ＡＢＣ
        assert_eq!(ids(&db, "name:サクラ"), Vec::<i64>::new()); // name: は未対応 → フリーテキスト
        assert_eq!(ids(&db, "genre:j-pop"), vec![4]);
    }

    /// year: は単一値と範囲 (2015-2020) の両方を受ける。
    #[test]
    fn fielded_year_operator() {
        let db = fielded_db();
        assert_eq!(ids(&db, "year:1997"), vec![2]);
        assert_eq!(ids(&db, "year:1997-2001"), vec![1, 2, 3]);
        assert_eq!(ids(&db, "year:2010-2020"), vec![4]);
        // 範囲の左右が逆でも同じ結果。
        assert_eq!(ids(&db, "year:2001-1997"), vec![1, 2, 3]);
    }

    /// rating: は星 (0..5) で受け、0..100 の rating 列に写す。未評価は 0 星。
    #[test]
    fn fielded_rating_operator() {
        let db = fielded_db();
        assert_eq!(ids(&db, "rating:5"), vec![1]);
        assert_eq!(ids(&db, "rating:4"), vec![2]);
        assert_eq!(ids(&db, "rating:4-5"), vec![1, 2]);
        assert_eq!(ids(&db, "rating:2"), vec![4]);
        assert_eq!(ids(&db, "rating:0"), vec![3]); // 未評価 (NULL)
                                                   // 範囲外の星はフィールド指定として扱わない → フリーテキスト扱いで 0 件。
        assert!(ids(&db, "rating:9").is_empty());
    }

    /// #199 案 A: 整数 n は n〜n.5 星、小数点付きはその値だけ。比較は区間の外側・内側。
    /// 3 星 (60)・3.5 星 (70)・4 星 (80) の曲で各演算子を確かめる。
    #[test]
    fn fielded_rating_whole_vs_explicit_decimal() {
        let db = fielded_db();
        db.set_rating(4, 60).unwrap(); // さくら = 3 星
        db.set_rating(3, 70).unwrap(); // Windowlicker = 3.5 星
        db.set_rating(2, 80).unwrap(); // 4 星
        db.set_rating(1, 100).unwrap(); // 5 星
        assert_eq!(ids(&db, "rating:3"), vec![3, 4]);
        assert_eq!(ids(&db, "rating:3.0"), vec![4]);
        assert_eq!(ids(&db, "rating:3.5"), vec![3]);
        assert_eq!(ids(&db, "rating:4"), vec![2]);
        assert_eq!(ids(&db, "rating:4.0"), vec![2]);
        assert_eq!(ids(&db, "rating:>=3"), vec![1, 2, 3, 4]);
        assert_eq!(ids(&db, "rating:>3"), vec![1, 2]);
        assert_eq!(ids(&db, "rating:>3.0"), vec![1, 2, 3]);
        assert_eq!(ids(&db, "rating:<4"), vec![3, 4]);
        assert_eq!(ids(&db, "rating:<=3"), vec![3, 4]);
        assert_eq!(ids(&db, "rating:<=3.0"), vec![4]);
        assert_eq!(ids(&db, "rating:<3.5"), vec![4]);
        assert_eq!(ids(&db, "rating:3-3.5"), vec![3, 4]);
        assert_eq!(ids(&db, "rating:3.0-4.0"), vec![2, 3, 4]);
    }

    /// #172 半星: rating 列は 10 刻み (70 = 3.5 星)。`rating:` は 0.5 刻みの星と
    /// 比較演算子 (>= > <= <) を受ける。整数星 n は従来どおり n〜n.5 星を含む。
    #[test]
    fn fielded_rating_half_stars() {
        let db = fielded_db();
        db.set_rating(3, 70).unwrap(); // Windowlicker = 3.5 星
        db.set_rating(4, 30).unwrap(); // さくら = 1.5 星
        assert_eq!(ids(&db, "rating:3.5"), vec![3]);
        assert_eq!(ids(&db, "rating:3"), vec![3]); // 3〜3.5 星
        assert_eq!(ids(&db, "rating:1.5"), vec![4]);
        assert_eq!(ids(&db, "rating:>=3.5"), vec![1, 2, 3]);
        assert_eq!(ids(&db, "rating:>3.5"), vec![1, 2]);
        assert_eq!(ids(&db, "rating:<=3.5"), vec![3, 4]);
        assert_eq!(ids(&db, "rating:<3.5"), vec![4]);
        assert_eq!(ids(&db, "rating:3.5-4"), vec![2, 3]);
        assert_eq!(ids(&db, "rating:1.5-3.5"), vec![3, 4]);
        // 0.5 刻みでない星・範囲外はフィールド指定として扱わない。
        assert!(ids(&db, "rating:3.3").is_empty());
        assert!(ids(&db, "rating:>=6").is_empty());
        assert!(ids(&db, "rating:>5").is_empty());
        // 値は 10 刻みでそのまま保存される (iTunes 互換 0-100)。
        assert_eq!(
            db.get_track_by_track_id(3).unwrap().unwrap().rating,
            Some(70)
        );
    }

    /// D10: 曲名・アーティスト・アルバムのソートは自然順 ("Bulk Song 2" < "Bulk Song 10")。
    /// 一覧 (get_tracks)・検索 (search_tracks)・アルバム順の 3 経路で同じ照合順序を使う。
    #[test]
    fn text_sort_is_natural_order() {
        let db = Database::open_memory().unwrap();
        for (id, name, album) in [
            (1, "Bulk Song 10", "Vol 10"),
            (2, "bulk song 2", "Vol 2"),
            (3, "Bulk Song 1", "Vol 1"),
            (4, "Bulk Song 100", "Vol 100"),
        ] {
            db.conn
                .execute(
                    "INSERT INTO tracks (track_id, name, artist, album, file_exists)
                     VALUES (?1, ?2, 'A', ?3, 1)",
                    params![id, name, album],
                )
                .unwrap();
        }
        let names =
            |v: Vec<crate::models::Track>| v.into_iter().map(|t| t.track_id).collect::<Vec<_>>();
        assert_eq!(
            names(db.get_tracks(100, 0, Some("name"), Some("asc")).unwrap()),
            vec![3, 2, 1, 4]
        );
        assert_eq!(
            names(db.get_tracks(100, 0, Some("name"), Some("desc")).unwrap()),
            vec![4, 1, 2, 3]
        );
        assert_eq!(
            names(
                db.search_tracks("bulk", 100, 0, Some("album"), Some("asc"))
                    .unwrap()
            ),
            vec![3, 2, 1, 4]
        );
    }

    /// 日本語の曲名は畳んだキー (カタカナ→ひらがな・全角半角・大文字小文字) でかな順に近く並び、
    /// 読み (Sort Name) があれば表示値より優先する (#156)。一覧・検索・静的プレイリスト・既定の並び。
    #[test]
    fn japanese_titles_sort_by_folded_key_and_sort_name() {
        let db = Database::open_memory().unwrap();
        // (track_id, name, sort_name)
        for (id, name, sort_name) in [
            (1, "さくら", None),
            (2, "アイ", None),
            (3, "海", Some("うみ")),
            (4, "ｶｾﾞ", None),
            (5, "Zebra", None),
            (6, "apple", None),
            (7, "空", None),
            (8, "東京", Some("  ")), // 空白のみの読みは無いのと同じ
        ] {
            db.conn
                .execute(
                    "INSERT INTO tracks (track_id, name, sort_name, artist, album, file_exists)
                     VALUES (?1, ?2, ?3, 'A', 'X', 1)",
                    params![id, name, sort_name],
                )
                .unwrap();
            db.conn
                .execute(
                    "INSERT INTO playlist_tracks (playlist_id, track_id, sort_index) VALUES (1, ?1, ?1)",
                    params![id],
                )
                .unwrap();
        }
        let ids =
            |v: Vec<crate::models::Track>| v.into_iter().map(|t| t.track_id).collect::<Vec<_>>();
        // 英字 → かな (五十音順に近い。うみ は読みで か より前) → 漢字 (読みが無いものは文字コード順:
        // 東 U+6771 < 空 U+7A7A)。
        let expected = vec![6, 5, 2, 3, 4, 1, 8, 7];
        assert_eq!(
            ids(db.get_tracks(100, 0, Some("name"), Some("asc")).unwrap()),
            expected
        );
        assert_eq!(ids(db.get_tracks(100, 0, None, None).unwrap()), expected);
        let mut desc = expected.clone();
        desc.reverse();
        assert_eq!(
            ids(db.get_tracks(100, 0, Some("name"), Some("desc")).unwrap()),
            desc
        );
        // 静的プレイリストの並べ替え (build_order_by "t.") も同じキー。
        let order = super::build_order_by(Some("name"), Some("asc"), "t.", "t.track_id");
        let sql = format!(
            "SELECT t.track_id FROM tracks t JOIN playlist_tracks pt ON pt.track_id = t.track_id
             WHERE pt.playlist_id = 1 ORDER BY {order}"
        );
        let got: Vec<i64> = db
            .conn
            .prepare(&sql)
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(got, expected);
    }

    /// アーティスト・アルバム順でも読み (Sort Artist / Sort Album / Sort Album Artist) を使い、
    /// 同じアルバム内は従来どおり収録順 (#156)。
    #[test]
    fn artist_and_album_sorts_use_sort_fields() {
        let db = Database::open_memory().unwrap();
        // (track_id, artist, sort_artist, album, sort_album, track_number)
        for (id, artist, sort_artist, album, sort_album, no) in [
            (1, "米津玄師", Some("よねづけんし"), "STRAY SHEEP", None, 2),
            (2, "米津玄師", Some("よねづけんし"), "STRAY SHEEP", None, 1),
            (
                3,
                "あいみょん",
                None,
                "瞬間的シックスセンス",
                Some("しゅんかんてきしっくすせんす"),
                1,
            ),
            (4, "サカナクション", None, "魚図鑑", Some("さかなずかん"), 1),
        ] {
            db.conn
                .execute(
                    "INSERT INTO tracks (track_id, name, artist, sort_artist, album, sort_album,
                                         track_number, file_exists)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1)",
                    params![
                        id,
                        format!("t{id}"),
                        artist,
                        sort_artist,
                        album,
                        sort_album,
                        no
                    ],
                )
                .unwrap();
        }
        let ids =
            |v: Vec<crate::models::Track>| v.into_iter().map(|t| t.track_id).collect::<Vec<_>>();
        // あいみょん < さかなくしょん < よねづけんし (米津玄師は読みで よ の位置)。アルバム内は曲番号順。
        assert_eq!(
            ids(db.get_tracks(100, 0, Some("artist"), Some("asc")).unwrap()),
            vec![3, 4, 2, 1]
        );
        // アルバム: STRAY SHEEP (英字) < さかなずかん < しゅんかんてき…
        assert_eq!(
            ids(db.get_tracks(100, 0, Some("album"), Some("asc")).unwrap()),
            vec![2, 1, 4, 3]
        );

        // Albums ビュー: アルバムアーティストが無いので artist とその読みで並ぶ。
        let albums = |field: &str| {
            db.get_albums(Some(field), Some("asc"), 100, 0)
                .unwrap()
                .into_iter()
                .map(|a| a.album)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            albums("albumArtist"),
            vec!["瞬間的シックスセンス", "魚図鑑", "STRAY SHEEP"]
        );
        assert_eq!(
            albums("album"),
            vec!["STRAY SHEEP", "魚図鑑", "瞬間的シックスセンス"]
        );

        // Artists ビューも同じ読みで並ぶ。
        let artists: Vec<String> = db
            .get_artists(Some("name"), Some("asc"), 100, 0)
            .unwrap()
            .into_iter()
            .map(|a| a.name)
            .collect();
        assert_eq!(artists, vec!["あいみょん", "サカナクション", "米津玄師"]);

        // アルバムアーティストがあれば Sort Album Artist を使う (Sort Artist ではない)。
        db.conn
            .execute(
                "UPDATE tracks SET album_artist = '米津玄師', sort_album_artist = 'Kenshi'
                 WHERE track_id IN (1, 2)",
                [],
            )
            .unwrap();
        assert_eq!(
            albums("albumArtist"),
            vec!["STRAY SHEEP", "瞬間的シックスセンス", "魚図鑑"]
        );
    }

    /// 読みの編集: 前後の空白を落として保存し、空 (空白のみ) は未設定 (NULL) に戻す (#156)。
    #[test]
    fn update_track_sets_and_clears_sort_fields() {
        let db = Database::open_memory().unwrap();
        db.conn
            .execute(
                "INSERT INTO tracks (track_id, name, file_exists) VALUES (1, '海', 1)",
                [],
            )
            .unwrap();
        let edit = crate::models::TrackEdit {
            sort_name: Some("  うみ ".into()),
            sort_artist: Some("あーてぃすと".into()),
            ..Default::default()
        };
        db.update_track(1, &checked(&edit)).unwrap();
        let t = db.get_track_by_track_id(1).unwrap().unwrap();
        assert_eq!(t.sort_name.as_deref(), Some("うみ"));
        assert_eq!(t.sort_artist.as_deref(), Some("あーてぃすと"));
        assert_eq!(t.sort_album, None);

        let edit = crate::models::TrackEdit {
            sort_name: Some("   ".into()),
            ..Default::default()
        };
        db.update_track(1, &checked(&edit)).unwrap();
        let t = db.get_track_by_track_id(1).unwrap().unwrap();
        assert_eq!(t.sort_name, None);
        assert_eq!(t.sort_artist.as_deref(), Some("あーてぃすと"));
        // JSON は camelCase (sortName など)。
        let v = serde_json::to_value(&t).unwrap();
        assert_eq!(v["sortArtist"], "あーてぃすと");
        assert!(v.as_object().unwrap().contains_key("sortName"));
    }

    /// 文字列列のソートでは NULL・空文字・空白のみを「値なし」として昇順・降順とも末尾に置く
    /// (コンピレーションの空アルバムアーティストが先頭に来ていた不具合)。
    /// 一覧 (get_tracks)・検索 (search_tracks)・静的プレイリスト (build_order_by "t.") の 3 経路。
    #[test]
    fn text_sort_puts_null_and_blank_last_both_directions() {
        let db = Database::open_memory().unwrap();
        for (id, aa) in [
            (1, None),
            (2, Some("")),
            (3, Some("  ")),
            (4, Some("Beta")),
            (5, Some("alpha")),
        ] {
            db.conn
                .execute(
                    "INSERT INTO tracks (track_id, name, artist, album_artist, album, file_exists)
                     VALUES (?1, 'Song', 'A', ?2, 'X', 1)",
                    params![id, aa],
                )
                .unwrap();
        }
        let ids =
            |v: Vec<crate::models::Track>| v.into_iter().map(|t| t.track_id).collect::<Vec<_>>();
        // 値なし (NULL・空・空白のみ) どうしは並べ替えのキー (#156 の sort_key) が同じ NULL なので、
        // 方向によらず track_id 順。
        let asc = vec![5, 4, 1, 2, 3];
        let desc = vec![4, 5, 1, 2, 3];
        assert_eq!(
            ids(db
                .get_tracks(100, 0, Some("albumArtist"), Some("asc"))
                .unwrap()),
            asc
        );
        assert_eq!(
            ids(db
                .get_tracks(100, 0, Some("albumArtist"), Some("desc"))
                .unwrap()),
            desc
        );
        assert_eq!(
            ids(db
                .search_tracks("", 100, 0, Some("albumArtist"), Some("asc"))
                .unwrap()),
            asc
        );
        assert_eq!(
            ids(db
                .search_tracks("", 100, 0, Some("albumArtist"), Some("desc"))
                .unwrap()),
            desc
        );

        // 別名付き (静的プレイリストの経路) でも同じ。
        for (dir, want) in [("asc", &asc), ("desc", &desc)] {
            let order = super::build_order_by(Some("albumArtist"), Some(dir), "t.", "t.track_id");
            let sql = format!("SELECT t.track_id FROM tracks t ORDER BY {order}");
            let got: Vec<i64> = db
                .conn
                .prepare(&sql)
                .unwrap()
                .query_map([], |r| r.get(0))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap();
            assert_eq!(&got, want, "{dir}: {order}");
        }
    }

    /// アルバム文脈のタイブレーク (album / name) も空・空白を末尾に置く。
    #[test]
    fn album_context_tiebreak_puts_blank_album_last() {
        let db = Database::open_memory().unwrap();
        for (id, album) in [
            (1, Some("")),
            (2, None),
            (3, Some("Zeta")),
            (4, Some(" ")),
            (5, Some("Alpha")),
        ] {
            db.conn
                .execute(
                    "INSERT INTO tracks (track_id, name, artist, album, file_exists)
                     VALUES (?1, 'Song', 'Same', ?2, 1)",
                    params![id, album],
                )
                .unwrap();
        }
        let got: Vec<i64> = db
            .get_tracks(100, 0, Some("artist"), Some("desc"))
            .unwrap()
            .into_iter()
            .map(|t| t.track_id)
            .collect();
        // 空のアルバムどうしは track_id 順 (並べ替えのキーがどれも NULL)。
        assert_eq!(got, vec![5, 3, 1, 2, 4]);
    }

    /// 数値列は従来どおり NULL のみを末尾に置く (TRIM を挟まない)。
    #[test]
    fn numeric_sort_key_keeps_is_null() {
        let sql = super::build_order_by(Some("year"), Some("desc"), "", "x");
        assert!(sql.starts_with("(year IS NULL), year DESC"), "{sql}");
        let sql = super::build_order_by(Some("albumArtist"), Some("asc"), "", "x");
        assert!(
            sql.starts_with(
                "(NULLIF(TRIM(album_artist), '') IS NULL), \
                 sort_key(sort_album_artist, album_artist) COLLATE NATSORT ASC"
            ),
            "{sql}"
        );
    }

    /// 実効 BPM (タグ ?? 解析値) で検索・ソートする。タグがあれば解析値より優先。
    #[test]
    fn effective_bpm_search_and_sort() {
        let db = fielded_db();
        db.conn
            .execute_batch(
                "UPDATE tracks SET bpm = 140 WHERE track_id = 1;
                 UPDATE tracks SET bpm = 100 WHERE track_id = 2;
                 INSERT INTO track_analysis (persistent_id, track_id, version, bpm)
                 VALUES ('P3', 3, 1, 125.0);",
            )
            .unwrap();
        // 1: タグ 140 (解析 123 は無視) / 2: タグ 100 / 3: 解析 125 / 4: 無し。
        assert_eq!(ids(&db, "bpm:120-128"), vec![3]);
        assert_eq!(ids(&db, "bpm:138-142"), vec![1]);
        let order = |dir: &str| -> Vec<i64> {
            db.get_tracks(100, 0, Some("bpm"), Some(dir))
                .unwrap()
                .into_iter()
                .map(|t| t.track_id)
                .collect()
        };
        // NULL は昇順・降順とも末尾。
        assert_eq!(order("asc"), vec![2, 3, 1, 4]);
        assert_eq!(order("desc"), vec![1, 3, 2, 4]);
        let searched: Vec<i64> = db
            .search_tracks("", 100, 0, Some("bpm"), Some("asc"))
            .unwrap()
            .into_iter()
            .map(|t| t.track_id)
            .collect();
        assert_eq!(searched, vec![2, 3, 1, 4]);
    }

    /// analyzed: yes/no で track_analysis 行の有無を絞り込む。
    #[test]
    fn fielded_analyzed_operator() {
        let db = fielded_db();
        assert_eq!(ids(&db, "analyzed:yes"), vec![1]);
        assert_eq!(ids(&db, "analyzed:no"), vec![2, 3, 4]);
        assert_eq!(ids(&db, "analyzed:true"), vec![1]);
        assert_eq!(ids(&db, "analyzed:0"), vec![2, 3, 4]);
        // 既存の bpm:/key:/energy: が引き続き効くこと。
        assert_eq!(ids(&db, "bpm:120-128"), vec![1]);
        assert_eq!(ids(&db, "key:8a"), vec![1]);
        assert_eq!(ids(&db, "energy:75-85"), vec![1]);
    }

    /// missing: yes/no で file_exists (リンク切れ) を絞り込む。値は analyzed: と同じ真偽表記。
    #[test]
    fn fielded_missing_operator() {
        let db = fielded_db();
        db.conn
            .execute(
                "UPDATE tracks SET file_exists = 0 WHERE track_id IN (2, 4)",
                [],
            )
            .unwrap();
        assert_eq!(ids(&db, "missing:yes"), vec![2, 4]);
        assert_eq!(ids(&db, "missing:no"), vec![1, 3]);
        for q in [
            "missing:true",
            "missing:1",
            "missing:y",
            "missing:on",
            "MISSING:YES",
        ] {
            assert_eq!(ids(&db, q), vec![2, 4], "{q}");
        }
        for q in ["missing:false", "missing:0", "missing:n", "missing:off"] {
            assert_eq!(ids(&db, q), vec![1, 3], "{q}");
        }
        // 他の条件と AND で組み合わせられる。
        assert_eq!(ids(&db, "missing:yes artist:\"daft punk\""), vec![2]);
        assert_eq!(ids(&db, "missing:no analyzed:no"), vec![3]);
        // 解釈できない値はフリーテキスト扱い (どの曲にも一致しない)。
        assert!(ids(&db, "missing:maybe").is_empty());
        // ID だけ返す経路 (スマートプレイリスト内検索) でも同じ。
        let set = db.search_track_ids("missing:yes").unwrap();
        assert_eq!(set, HashSet::from([2, 4]));
    }

    /// key:compat:<camelot> がハーモニック互換キー (同キー / 平行調 / ホイール ±1) を
    /// まとめて拾うこと。互換判定は analyzer::similarity::camelot_compatible と同じ。
    #[test]
    fn key_compat_operator() {
        let db = Database::open_memory().unwrap();
        db.conn
            .execute_batch(
                "INSERT INTO tracks (track_id, name, file_exists) VALUES
                   (1,'same 8A',1), (2,'relative 8B',1), (3,'down 7A',1),
                   (4,'up 9A',1), (5,'far 2A',1), (6,'other mode 9B',1),
                   (7,'wrap 12A',1), (8,'unanalyzed',1);
                 INSERT INTO track_analysis (persistent_id, track_id, version, key_camelot) VALUES
                   ('P1',1,1,'8A'), ('P2',2,1,'8B'), ('P3',3,1,'7A'), ('P4',4,1,'9A'),
                   ('P5',5,1,'2A'), ('P6',6,1,'9B'), ('P7',7,1,'12A');",
            )
            .unwrap();
        // 8A: 8A / 8B (平行調) / 7A / 9A (±1 同種)。9B は同種でも隣接でもないので除外。
        assert_eq!(ids(&db, "key:compat:8A"), vec![1, 2, 3, 4]);
        // 小文字でも同じ。
        assert_eq!(ids(&db, "key:compat:8a"), vec![1, 2, 3, 4]);
        // ホイールの折り返し: 1A の隣は 12A と 2A。
        assert_eq!(ids(&db, "key:compat:1A"), vec![5, 7]);
        // 単一キー指定 (従来) は互換キーへ広がらない。
        assert_eq!(ids(&db, "key:8A"), vec![1]);
        // Open Key / Classic 表記 (大文字小文字不問) でも同じ結果。
        assert_eq!(ids(&db, "key:1m"), vec![1]);
        assert_eq!(ids(&db, "key:1D"), vec![2]);
        assert_eq!(ids(&db, "key:Am"), vec![1]);
        assert_eq!(ids(&db, "key:C"), vec![2]);
        assert_eq!(ids(&db, "key:compat:1m"), vec![1, 2, 3, 4]);
        assert_eq!(ids(&db, "key:compat:am"), vec![1, 2, 3, 4]);
        assert_eq!(ids(&db, "key:compat:Abm"), vec![5, 7]);
        assert_eq!(ids(&db, "key:compat:G#m"), vec![5, 7]);
        // 解釈できない Camelot はフィールド指定にならずフリーテキスト扱い → 0 件。
        assert!(ids(&db, "key:compat:99Z").is_empty());
    }

    /// Key の手動上書き (#172): 検索・解析読み出しは実効キー (上書き ?? 解析値) を使い、
    /// 再解析の upsert でも上書きが消えないこと。date_modified (XML LWW 時計) は進めない。
    #[test]
    fn key_override_is_effective_and_survives_reanalysis() {
        use crate::models::TrackEdit;
        let db = Database::open_memory().unwrap();
        db.conn
            .execute_batch(
                "INSERT INTO tracks (track_id, persistent_id, name, file_exists, date_modified) VALUES
                   (1,'P1','analyzed 8A',1,'2020-01-01T00:00:00Z'), (2,'P2','unanalyzed',1,NULL);
                 INSERT INTO track_analysis (persistent_id, track_id, version, key_camelot, key_name)
                   VALUES ('P1',1,1,'8A','A minor');",
            )
            .unwrap();
        let set = |id: i64, v: Option<&str>| {
            db.update_track(
                id,
                &checked(&TrackEdit {
                    key_camelot_user: Some(v.map(str::to_string)),
                    ..Default::default()
                }),
            )
        };
        // 小文字・空白は正規化して保存。不正値は DB 層に届く前に弾かれる。
        set(1, Some(" 3b ")).unwrap();
        set(2, Some("8A")).unwrap();
        assert!(super::CheckedTrackEdit::new(&TrackEdit {
            key_camelot_user: Some(Some("Am".into())),
            ..Default::default()
        })
        .is_err());
        let t1 = db.get_track_by_track_id(1).unwrap().unwrap();
        assert_eq!(t1.key_camelot_user.as_deref(), Some("3B"));
        assert_eq!(t1.date_modified.as_deref(), Some("2020-01-01T00:00:00Z"));
        assert_eq!(
            db.get_track_by_track_id(2)
                .unwrap()
                .unwrap()
                .key_camelot_user
                .as_deref(),
            Some("8A")
        );

        // 検索は実効キー。解析行の無い曲 (2) も上書きで拾える。
        assert_eq!(ids(&db, "key:8A"), vec![2]);
        assert_eq!(ids(&db, "key:3b"), vec![1]);
        assert_eq!(ids(&db, "key:compat:8A"), vec![2]);

        // 解析読み出しには上書きが合成され、key_camelot は解析値のまま。
        let a = db.get_analysis(1).unwrap().unwrap();
        assert_eq!(a.key_camelot.as_deref(), Some("8A"));
        assert_eq!(a.effective_key_camelot(), Some("3B"));
        assert_eq!(a.effective_key_name().as_deref(), Some("C# major"));
        assert_eq!(
            db.get_all_analysis().unwrap()[0]
                .key_camelot_user
                .as_deref(),
            Some("3B")
        );

        // 再解析 (upsert) しても上書きは残る。
        let mut re = a.clone();
        re.key_camelot = Some("9A".into());
        re.key_name = Some("E minor".into());
        re.key_camelot_user = None;
        db.upsert_analysis("P1", &re).unwrap();
        let a = db.get_analysis(1).unwrap().unwrap();
        assert_eq!(a.key_camelot.as_deref(), Some("9A"));
        assert_eq!(a.effective_key_camelot(), Some("3B"));

        // 解除すると解析値へ戻る。
        set(1, None).unwrap();
        assert_eq!(ids(&db, "key:9A"), vec![1]);
        assert_eq!(
            db.get_analysis(1).unwrap().unwrap().effective_key_camelot(),
            Some("9A")
        );
    }

    /// 互換キー集合そのものの単体確認 (SQL を介さない)。
    #[test]
    fn compatible_camelot_keys_set() {
        use super::compatible_camelot_keys;
        let mut k = compatible_camelot_keys("8A").unwrap();
        k.sort();
        assert_eq!(k, vec!["7A", "8A", "8B", "9A"]);
        let mut k = compatible_camelot_keys("12b").unwrap();
        k.sort();
        assert_eq!(k, vec!["11B", "12A", "12B", "1B"]);
        // Open Key / Classic 表記でも同じ集合になる。
        let mut k = compatible_camelot_keys("1m").unwrap();
        k.sort();
        assert_eq!(k, vec!["7A", "8A", "8B", "9A"]);
        let mut k = compatible_camelot_keys("am").unwrap();
        k.sort();
        assert_eq!(k, vec!["7A", "8A", "8B", "9A"]);
        assert!(compatible_camelot_keys("13A").is_none());
        assert!(compatible_camelot_keys("").is_none());
    }

    /// フィールド値は必ずバインドされ、SQL に埋め込まれないこと (インジェクション防止)。
    #[test]
    fn fielded_values_are_parameterized() {
        let db = fielded_db();
        assert!(ids(&db, "artist:\"'; DROP TABLE tracks; --\"").is_empty());
        assert!(ids(&db, "genre:\"' OR 1=1 --\"").is_empty());
        // tracks テーブルが健在で、通常の検索も動くこと。
        assert_eq!(ids(&db, "artist:aphex"), vec![3]);
    }

    /// 引用符を含むクエリのトークン分割。
    #[test]
    fn tokenize_query_handles_quotes() {
        use super::tokenize_query;
        assert_eq!(
            tokenize_query("artist:\"daft punk\" house"),
            vec!["artist:daft punk", "house"]
        );
        assert_eq!(tokenize_query("  a   b  "), vec!["a", "b"]);
        // 閉じ引用符が無い場合は行末までを 1 トークンにする。
        assert_eq!(
            tokenize_query("artist:\"daft punk"),
            vec!["artist:daft punk"]
        );
    }

    /// prefix 無しの search_text_expr が定数 SEARCH_TEXT_EXPR と完全一致すること
    /// (ズレるとバックフィルと検索フォールバックで別の値になる)。
    #[test]
    fn search_text_expr_matches_const() {
        assert_eq!(super::search_text_expr(""), super::SEARCH_TEXT_EXPR);
    }

    /// get_albums は album ごとに distinct 集約し、track_count と最小 track_id を返す。
    /// album が NULL/空 の曲は album = "" の 1 件 (不明なアルバム) にまとめて末尾、
    /// それ以外は album 名 (NOCASE) 昇順で並ぶ。
    #[test]
    fn get_albums_groups_by_album() {
        let db = Database::open_memory().unwrap();
        let rows = [
            // (track_id, album, album_artist)
            (10, Some("Beta"), Some("AA1")),
            (11, Some("Beta"), Some("AA1")),
            (12, Some("alpha"), Some("AA2")),
            (13, Some(""), None), // 空 album → 不明なアルバム
            (14, None, None),     // NULL album → 不明なアルバム
        ];
        for (tid, album, aa) in rows {
            db.conn
                .execute(
                    "INSERT INTO tracks (track_id, name, album, album_artist, file_exists)
                     VALUES (?1, ?2, ?3, ?4, 1)",
                    rusqlite::params![tid, format!("t{tid}"), album, aa],
                )
                .unwrap();
        }

        let albums = db.get_albums_legacy().unwrap();
        // distinct な album は 2 件 ("alpha", "Beta") + 不明 ("")。NOCASE 昇順なので alpha が先。
        assert_eq!(albums.len(), 3);
        assert_eq!(albums[2].album, "");
        assert_eq!(albums[2].track_count, 2);
        assert_eq!(albums[2].sample_track_id, 13);
        assert_eq!(albums[0].album, "alpha");
        assert_eq!(albums[0].track_count, 1);
        assert_eq!(albums[0].sample_track_id, 12);
        assert_eq!(albums[0].album_artist.as_deref(), Some("AA2"));

        assert_eq!(albums[1].album, "Beta");
        assert_eq!(albums[1].track_count, 2);
        // 同一 album 内の最小 track_id が代表曲。
        assert_eq!(albums[1].sample_track_id, 10);
        assert_eq!(albums[1].album_artist.as_deref(), Some("AA1"));
    }

    /// E5: 曲ごとにアーティストが違うアルバム (album_artist 無しのコンピ) は、MAX で
    /// 特定アーティストに見せず "Various Artists" にする。album_artist が揃っていれば
    /// それを、空なら artist を出す (大文字小文字のゆれは同じ人とみなす)。
    #[test]
    fn get_albums_legacy_uses_various_artists_for_mixed_artists() {
        let db = Database::open_memory().unwrap();
        let rows = [
            // (track_id, album, artist, album_artist)
            (1, "Comp", Some("Aoi"), None),
            (2, "Comp", Some("Kumo"), Some("")),
            (3, "Solo", Some("Aoi"), None),
            (4, "Solo", Some("aoi "), None),
            (5, "Split", Some("X"), Some("Label")),
            (6, "Split", Some("Y"), Some("Label")),
        ];
        for (tid, album, artist, aa) in rows {
            db.conn
                .execute(
                    "INSERT INTO tracks (track_id, name, album, artist, album_artist, file_exists)
                     VALUES (?1, ?2, ?3, ?4, ?5, 1)",
                    rusqlite::params![tid, format!("t{tid}"), album, artist, aa],
                )
                .unwrap();
        }
        let albums = db.get_albums_legacy().unwrap();
        let by = |n: &str| {
            albums
                .iter()
                .find(|a| a.album == n)
                .unwrap()
                .album_artist
                .clone()
        };
        assert_eq!(by("Comp").as_deref(), Some("Various Artists"));
        assert!(
            matches!(by("Solo").as_deref(), Some("Aoi") | Some("aoi")),
            "{:?}",
            by("Solo")
        );
        assert_eq!(by("Split").as_deref(), Some("Label"));

        // デスクトップの Albums ビュー (get_albums) はアルバムアーティストごとに束ねるので、
        // 1 枚のカードの代表アーティストは 1 人 (ゆれは同じ人) か、コンピなら Various Artists。
        let rows = db.get_albums(None, None, 100, 0).unwrap();
        let solo = rows.iter().find(|r| r.album == "Solo").unwrap();
        assert_eq!(solo.track_count, 2);
        assert_ne!(solo.album_artist, "Various Artists");
        let split = rows.iter().find(|r| r.album == "Split").unwrap();
        assert_eq!(split.album_artist, "Label");
    }

    /// get_artists_legacy (HTTP /api/artists) は grouping ごとに表示名でグループ化し、
    /// track_count と最小 track_id を返す。
    /// 表示名フォールバック (artist→album_artist→"" / album_artist→artist→"") と
    /// 空文字="" の扱い (falsy=次へ)、表示名 NOCASE 昇順 (不明 = "" は末尾) を検証する。
    #[test]
    fn get_artists_legacy_groups_by_display_name() {
        let db = Database::open_memory().unwrap();
        let rows = [
            // (track_id, artist, album_artist)
            (10, Some("Beta"), Some("VA")), // artist=Beta / album_artist=VA
            (11, Some("Beta"), Some("VA")), // 同 artist=Beta、別 album_artist と組み合わせ
            (12, Some("alpha"), Some("alpha")),
            (13, Some(""), Some("Comp AA")), // artist 空 → grouping=artist では album_artist にフォールバック
            (14, None, None),                // 両方無し → "" (不明なアーティスト)
            (15, Some(""), Some("")),        // 空文字同士も同じ "" グループ
        ];
        for (tid, artist, aa) in rows {
            db.conn
                .execute(
                    "INSERT INTO tracks (track_id, name, artist, album_artist, file_exists)
                     VALUES (?1, ?2, ?3, ?4, 1)",
                    rusqlite::params![tid, format!("t{tid}"), artist, aa],
                )
                .unwrap();
        }

        // grouping=artist: 表示名 = artist || album_artist || ""。
        // 期待される表示名: "alpha"(12), "Beta"(10,11), "Comp AA"(13), ""(14,15)。
        let artists = db.get_artists_legacy(false).unwrap();
        let names: Vec<&str> = artists.iter().map(|a| a.artist.as_str()).collect();
        // NOCASE 昇順、不明 ("") は末尾。
        assert_eq!(names, vec!["alpha", "Beta", "Comp AA", ""]);
        let beta = artists.iter().find(|a| a.artist == "Beta").unwrap();
        assert_eq!(beta.track_count, 2);
        assert_eq!(beta.sample_track_id, 10);
        let comp = artists.iter().find(|a| a.artist == "Comp AA").unwrap();
        assert_eq!(comp.track_count, 1);
        assert_eq!(comp.sample_track_id, 13);
        let unknown = artists.iter().find(|a| a.artist.is_empty()).unwrap();
        assert_eq!(unknown.track_count, 2);
        assert_eq!(unknown.sample_track_id, 14);

        // grouping=albumArtist: 表示名 = album_artist || artist || ""。
        // 期待: "alpha"(12), "Comp AA"(13), "VA"(10,11), ""(14,15)。
        let aas = db.get_artists_legacy(true).unwrap();
        let names: Vec<&str> = aas.iter().map(|a| a.artist.as_str()).collect();
        assert_eq!(names, vec!["alpha", "Comp AA", "VA", ""]);
        let va = aas.iter().find(|a| a.artist == "VA").unwrap();
        assert_eq!(va.track_count, 2);
        assert_eq!(va.sample_track_id, 10);
    }

    /// テスト用: tracks に 1 行入れる薄いヘルパ (in-memory DB 前提)。
    fn insert_artist_fixture(
        db: &Database,
        track_id: i64,
        artist: Option<&str>,
        album_artist: Option<&str>,
        album: Option<&str>,
        compilation: i64,
    ) {
        db.conn
            .execute(
                "INSERT INTO tracks (track_id, name, artist, album_artist, album, compilation,
                                     file_exists)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1)",
                rusqlite::params![
                    track_id,
                    format!("t{track_id}"),
                    artist,
                    album_artist,
                    album,
                    compilation
                ],
            )
            .unwrap();
    }

    /// artist_order_by は全分岐で `artist_key ASC` を最終タイブレークに持つこと
    /// (album_order_by と同じ理由: LIMIT/OFFSET のページ間で並びが揺れないため)。
    /// 未知の sort_field は name に倒れる。
    #[test]
    fn artist_order_by_always_ends_with_artist_key_tiebreak() {
        for field in [
            None,
            Some("name"),
            Some("trackCount"),
            Some("albumCount"),
            Some("bpm"),
            Some("bogus"),
        ] {
            for order in [None, Some("asc"), Some("desc")] {
                let sql = artist_order_by(field, order);
                assert!(
                    sql.ends_with(", artist_key ASC"),
                    "missing tie-break for {field:?}/{order:?}: {sql}"
                );
            }
        }
        assert_eq!(
            artist_order_by(Some("trackCount"), Some("desc")),
            "track_count DESC, sort_key(name_sort, name) COLLATE NATSORT ASC, artist_key ASC"
        );
        // 未知フィールドは name 昇順へ (不明なアーティスト = "" は末尾)。
        assert_eq!(
            artist_order_by(Some("bogus"), None),
            "(name = ''), sort_key(name_sort, name) COLLATE NATSORT ASC, artist_key ASC"
        );
    }

    /// compilation=1 の曲は曲ごとのアーティストではなく "Various Artists" に巻き上げる。
    /// album_count は ALBUM_KEY_EXPR の distinct 数 (コンピは album だけで 1 枚に束ねる)。
    #[test]
    fn get_artists_rolls_up_compilations() {
        let db = Database::open_memory().unwrap();
        // コンピ 1 枚 (アーティストは曲ごとにバラバラ、album_artist も別々)。
        insert_artist_fixture(&db, 10, Some("A"), Some("AA1"), Some("Mixed"), 1);
        insert_artist_fixture(&db, 11, Some("B"), Some("AA2"), Some("Mixed"), 1);
        // 別のコンピ 1 枚 → Various Artists のアルバム数は 2 になる。
        insert_artist_fixture(&db, 12, Some("C"), None, Some("Mixed 2"), 1);
        // 通常アルバム (コンピではない)。
        insert_artist_fixture(&db, 13, Some("A"), Some("Solo"), Some("Solo Album"), 0);

        let artists = db.get_artists(None, None, 100, 0).unwrap();
        let names: Vec<&str> = artists.iter().map(|a| a.name.as_str()).collect();
        // name 昇順 (NOCASE): Solo, Various Artists。
        assert_eq!(names, vec!["Solo", "Various Artists"]);

        let va = artists
            .iter()
            .find(|a| a.name == "Various Artists")
            .unwrap();
        assert_eq!(va.track_count, 3);
        assert_eq!(va.album_count, 2);
        // 代表曲は実ファイルのある先頭 (track_id 最小)。
        assert_eq!(va.artwork_track_id, Some(10));

        let solo = artists.iter().find(|a| a.name == "Solo").unwrap();
        assert_eq!(solo.track_count, 1);
        assert_eq!(solo.album_count, 1);

        // get_artist_albums も同じ束ね方: Various Artists は 2 枚。
        let va_albums = db.get_artist_albums("Various Artists").unwrap();
        assert_eq!(va_albums.len(), 2);
        assert!(va_albums.iter().all(|a| a.is_compilation));
        // 表示名の大文字小文字ゆれがあっても同じグループに当たる。
        assert_eq!(db.get_artist_albums("various artists").unwrap().len(), 2);
        // 通常アーティストは自分のアルバムだけ (コンピの曲は混ざらない)。
        let solo_albums = db.get_artist_albums("Solo").unwrap();
        assert_eq!(solo_albums.len(), 1);
        assert_eq!(solo_albums[0].album, "Solo Album");
    }

    /// album_artist が NULL / 空 / 空白のみなら artist に、どちらも無ければ
    /// 空文字 (不明なアーティスト) の 1 グループにする。大文字小文字のゆれは 1 グループに畳む。
    #[test]
    fn get_artists_falls_back_when_album_artist_empty() {
        let db = Database::open_memory().unwrap();
        insert_artist_fixture(&db, 10, Some("Kraftwerk"), None, Some("A1"), 0);
        insert_artist_fixture(&db, 11, Some("Kraftwerk"), Some(""), Some("A2"), 0);
        insert_artist_fixture(&db, 12, Some("Kraftwerk"), Some("   "), Some("A3"), 0);
        // 表記ゆれ (小文字) は同じキーへ畳む。
        insert_artist_fixture(&db, 13, Some("kraftwerk"), None, Some("A1"), 0);
        // artist / album_artist ともに無し → "" (不明なアーティスト)。
        insert_artist_fixture(&db, 14, None, None, Some("A4"), 0);
        insert_artist_fixture(&db, 15, Some(""), Some(""), Some("A5"), 0);
        // 実在の "Unknown Artist" という名前は不明グループと混ざらない。
        insert_artist_fixture(&db, 16, Some("Unknown Artist"), None, Some("A6"), 0);

        let artists = db.get_artists(None, None, 100, 0).unwrap();
        let names: Vec<&str> = artists.iter().map(|a| a.name.as_str()).collect();
        // 不明 ("") は名前順・方向によらず末尾。
        assert_eq!(names, vec!["Kraftwerk", "Unknown Artist", ""]);
        let desc = db.get_artists(Some("name"), Some("desc"), 100, 0).unwrap();
        assert_eq!(desc.last().unwrap().name, "");

        let k = &artists[0];
        assert_eq!(k.track_count, 4);
        // A1 は表記ゆれの 2 曲が同じアルバムに束ねられるので 3 枚。
        assert_eq!(k.album_count, 3);
        assert_eq!(k.artwork_track_id, Some(10));

        let unknown = &artists[2];
        assert_eq!(unknown.track_count, 2);
        assert_eq!(unknown.album_count, 2);
        // 空の名前でもアルバム展開できる。
        assert_eq!(db.get_artist_albums("").unwrap().len(), 2);
    }

    /// 不明なアルバム (#281): アルバムが空の曲は、アーティストごと (`unka:<名前>`) に分かれ、
    /// アーティストも無い曲は親フォルダごと (`unkd:<フォルダ>`)、パスも無い曲は `unkd:` 1 つ。
    /// アーティスト展開 (get_artist_albums) も同じまとまり・同じキーになる。
    #[test]
    fn unknown_album_groups_per_artist_and_folder() {
        let db = Database::open_memory().unwrap();
        insert_artist_fixture(&db, 1, Some("Alpha"), None, None, 0);
        insert_artist_fixture(&db, 2, Some("alpha "), None, Some("  "), 0);
        insert_artist_fixture(&db, 3, Some("Beta"), None, None, 0);
        insert_artist_fixture(&db, 4, None, None, None, 0);
        insert_artist_fixture(&db, 5, Some("Alpha"), None, Some("Real"), 0);
        insert_artist_fixture(&db, 6, None, Some(" "), Some(""), 0);
        insert_artist_fixture(&db, 7, None, None, None, 0);
        insert_artist_fixture(&db, 8, None, None, None, 0);
        let set_path = |id: i64, p: &str| {
            db.conn
                .execute(
                    "UPDATE tracks SET location_path = ?2 WHERE track_id = ?1",
                    params![id, p],
                )
                .unwrap();
        };
        set_path(6, r"C:\Music\Rips\01.mp3");
        set_path(7, "c:/music/RIPS/02.mp3");
        set_path(8, r"C:\Music\Other\01.mp3");

        let albums = db.get_albums(None, None, 100, 0).unwrap();
        let keys: Vec<&str> = albums.iter().map(|a| a.album_key.as_str()).collect();
        // 既定の並び (albumArtist→album): Alpha の Real → Alpha の不明 → Beta の不明 →
        // アーティストの無い不明なアルバム (キー順)。
        assert_eq!(
            keys,
            vec![
                "al:alpha\u{1f}real",
                "unka:alpha",
                "unka:beta",
                "unkd:",
                "unkd:c:/music/other",
                "unkd:c:/music/rips",
            ],
            "{albums:?}"
        );
        let by = |k: &str| albums.iter().find(|a| a.album_key == k).unwrap();
        assert_eq!(by("unka:alpha").album, "");
        assert_eq!(by("unka:alpha").track_count, 2);
        // 表記のゆれ ("Alpha" / "alpha ") は代表曲 (track_id の小さい方) の表記。
        assert_eq!(by("unka:alpha").album_artist, "Alpha");
        assert!(!by("unka:alpha").is_compilation);
        assert_eq!(by("unkd:c:/music/rips").track_count, 2);
        assert_eq!(by("unkd:c:/music/rips").album_artist, "");
        assert_eq!(by("unkd:").track_count, 1);
        assert_eq!(db.count_albums(AlbumScope::default()).unwrap(), 6);

        let ids = |k: &str| -> Vec<i64> {
            db.get_album_tracks(k)
                .unwrap()
                .iter()
                .map(|t| t.track_id)
                .collect()
        };
        assert_eq!(ids("unka:alpha"), vec![1, 2]);
        // 表示名そのままのキー (以前の get_artist_albums が返した形) でも引ける。
        assert_eq!(ids("unka:Alpha"), vec![1, 2]);
        assert_eq!(ids("unkd:c:/music/rips"), vec![6, 7]);
        assert_eq!(ids("unkd:"), vec![4]);
        // 旧版のキー: unk: はアルバムが空の曲すべて、unka: (名前なし) はアーティストも空の曲すべて。
        assert_eq!(ids("unk:"), vec![1, 2, 3, 4, 6, 7, 8]);
        assert_eq!(ids("unka:"), vec![4, 6, 7, 8]);

        // Alpha の展開: Real + 不明なアルバム (Alpha の 2 曲だけ)。キーは一覧と同じ。
        let alpha = db.get_artist_albums("Alpha").unwrap();
        assert_eq!(alpha.len(), 2);
        let alpha_unk = alpha.iter().find(|a| a.album.is_empty()).unwrap();
        assert_eq!(alpha_unk.album_key, "unka:alpha");
        assert_eq!(alpha_unk.album_artist, "Alpha");
        // 不明なアーティストの展開: フォルダごとに分かれる (一覧と同じまとまり)。
        let none = db.get_artist_albums("").unwrap();
        let mut none_keys: Vec<&str> = none.iter().map(|a| a.album_key.as_str()).collect();
        none_keys.sort();
        assert_eq!(
            none_keys,
            vec!["unkd:", "unkd:c:/music/other", "unkd:c:/music/rips"]
        );
    }

    /// 検索 / プレイリストの範囲でも、不明なアルバムは同じキーで束ね、同じキーで引ける。
    #[test]
    fn unknown_album_keys_respect_scope() {
        let db = Database::open_memory().unwrap();
        insert_artist_fixture(&db, 1, Some("Alpha"), None, None, 0);
        insert_artist_fixture(&db, 2, Some("Alpha"), None, None, 0);
        db.conn
            .execute("UPDATE tracks SET name = 'needle' WHERE track_id = 2", [])
            .unwrap();
        let scope = AlbumScope {
            query: Some("needle"),
            playlist_id: None,
        };
        let albums = db.get_albums_scoped(scope, None, None, 100, 0).unwrap();
        assert_eq!(albums.len(), 1);
        assert_eq!(albums[0].album_key, "unka:alpha");
        assert_eq!(albums[0].track_count, 1);
        let ts = db.get_album_tracks_scoped("unka:alpha", scope).unwrap();
        assert_eq!(ts.iter().map(|t| t.track_id).collect::<Vec<_>>(), vec![2]);
        let ts = db.get_album_tracks_scoped("unk:", scope).unwrap();
        assert_eq!(ts.iter().map(|t| t.track_id).collect::<Vec<_>>(), vec![2]);
    }

    /// 束ねキーの共通テストベクタ (tests/vectors/album-key.json)。SQL の ALBUM_KEY_EXPR と
    /// TS 版 (デスクトップ / clients) が同じキーを作ることを、同じ表で確かめる。
    #[test]
    fn album_key_vectors() {
        let json: serde_json::Value =
            serde_json::from_str(include_str!("../../../tests/vectors/album-key.json")).unwrap();
        let cases = json["cases"].as_array().unwrap();
        assert!(cases.len() >= 10, "ベクタが読めていない");
        let db = Database::open_memory().unwrap();
        for (i, case) in cases.iter().enumerate() {
            let name = case["name"].as_str().unwrap();
            let t = &case["track"];
            let id = i as i64 + 1;
            db.conn
                .execute(
                    "INSERT INTO tracks (track_id, name, artist, album_artist, album, compilation,
                                         location_path, file_exists)
                     VALUES (?1, 't', ?2, ?3, ?4, ?5, ?6, 1)",
                    params![
                        id,
                        t["artist"].as_str(),
                        t["albumArtist"].as_str(),
                        t["album"].as_str(),
                        t["compilation"].as_bool().unwrap_or(false) as i64,
                        t["locationPath"].as_str(),
                    ],
                )
                .unwrap();
            let got: String = db
                .conn
                .query_row(
                    &format!("SELECT {ALBUM_KEY_EXPR} FROM tracks WHERE track_id = ?1"),
                    params![id],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(got, case["key"].as_str().unwrap(), "ALBUM_KEY_EXPR: {name}");
            if let Some(folder) = case["folderPath"].as_str() {
                let path = t["locationPath"].as_str().unwrap();
                assert_eq!(
                    parent_dir_display(path).as_deref(),
                    Some(folder),
                    "folder: {name}"
                );
            }
        }
    }

    /// /api/albums (get_albums_legacy): 名前のあるアルバムは album 名で 1 件 (アーティスト違いも)。
    /// アルバムが空の曲はアーティストごと / フォルダごとの `album: ""` の行に分かれて末尾に並び、
    /// 行には album_key (unka: / unkd:) が付く。
    #[test]
    fn get_albums_legacy_splits_unknown_album() {
        let db = Database::open_memory().unwrap();
        insert_artist_fixture(&db, 1, Some("Beta"), None, None, 0);
        insert_artist_fixture(&db, 2, Some("alpha"), None, Some(""), 0);
        insert_artist_fixture(&db, 3, Some("Alpha"), None, Some("Zeta"), 0);
        insert_artist_fixture(&db, 4, Some("Other"), None, Some("Zeta"), 0);
        insert_artist_fixture(&db, 5, None, None, None, 0);
        insert_artist_fixture(&db, 6, None, None, None, 0);
        db.conn
            .execute(
                r"UPDATE tracks SET location_path = 'D:\Rips\Disc 1\01.flac' WHERE track_id = 6",
                [],
            )
            .unwrap();
        let albums = db.get_albums_legacy().unwrap();
        let rows: Vec<(&str, Option<&str>, Option<&str>, i64)> = albums
            .iter()
            .map(|a| {
                (
                    a.album.as_str(),
                    a.album_artist.as_deref(),
                    a.album_key.as_deref(),
                    a.track_count,
                )
            })
            .collect();
        assert_eq!(
            rows,
            vec![
                // 同名アルバムは album 名で 1 件のまま (API 契約)。
                ("Zeta", Some("Various Artists"), None, 2),
                ("", Some("alpha"), Some("unka:alpha"), 1),
                ("", Some("Beta"), Some("unka:beta"), 1),
                ("", None, Some("unkd:"), 1),
                ("", None, Some("unkd:d:/rips/disc 1"), 1),
            ]
        );
        assert_eq!(albums[4].folder_path.as_deref(), Some(r"D:\Rips\Disc 1"));
        assert_eq!(albums[3].folder_path, None);
        assert_eq!(albums[4].sample_track_id, 6);
        // JSON では albumKey / folderPath。名前のあるアルバムには付かない。
        let v = serde_json::to_value(&albums).unwrap();
        assert!(v[0].get("albumKey").is_none());
        assert_eq!(v[4]["albumKey"], "unkd:d:/rips/disc 1");
        assert_eq!(v[4]["folderPath"], r"D:\Rips\Disc 1");
    }

    /// D4: 検索クエリでアーティストを絞り、件数も一致した曲で数える。0 件なら空。
    #[test]
    fn get_artists_matching_filters_by_search_query() {
        let db = Database::open_memory().unwrap();
        insert_artist_fixture(&db, 10, Some("Big"), None, Some("Blue Album"), 0);
        insert_artist_fixture(&db, 11, Some("Big"), None, Some("Red Album"), 0);
        insert_artist_fixture(&db, 12, Some("Mid"), None, Some("Blue Notes"), 0);
        insert_artist_fixture(&db, 13, Some("Ace"), None, Some("Green"), 0);

        let hit = db
            .get_artists_matching(None, None, 100, 0, Some("blue"))
            .unwrap();
        let names: Vec<(&str, i64)> = hit
            .iter()
            .map(|a| (a.name.as_str(), a.track_count))
            .collect();
        assert_eq!(names, vec![("Big", 1), ("Mid", 1)]);

        let by_field = db
            .get_artists_matching(None, None, 100, 0, Some("artist:ace"))
            .unwrap();
        assert_eq!(by_field.len(), 1);
        assert_eq!(by_field[0].name, "Ace");

        assert!(db
            .get_artists_matching(None, None, 100, 0, Some("zzzz-no-match"))
            .unwrap()
            .is_empty());
        // 空クエリは全件 (get_artists と同じ)。
        assert_eq!(
            db.get_artists_matching(None, None, 100, 0, Some("  "))
                .unwrap()
                .len(),
            3
        );
    }

    /// ソート: trackCount / albumCount の降順と、同値時の name→artist_key タイブレーク。
    /// ページング (limit/offset) が重複・取りこぼしなく全件を返すことも確認する。
    #[test]
    fn get_artists_sorts_and_pages_deterministically() {
        let db = Database::open_memory().unwrap();
        // Big: 3 曲 / 2 枚、Mid: 2 曲 / 2 枚、Ace & Bee: 1 曲 / 1 枚 (同値でタイブレーク)。
        insert_artist_fixture(&db, 10, Some("Big"), None, Some("B1"), 0);
        insert_artist_fixture(&db, 11, Some("Big"), None, Some("B1"), 0);
        insert_artist_fixture(&db, 12, Some("Big"), None, Some("B2"), 0);
        insert_artist_fixture(&db, 13, Some("Mid"), None, Some("M1"), 0);
        insert_artist_fixture(&db, 14, Some("Mid"), None, Some("M2"), 0);
        insert_artist_fixture(&db, 15, Some("Ace"), None, Some("S1"), 0);
        insert_artist_fixture(&db, 16, Some("Bee"), None, Some("S2"), 0);

        let by_tracks = db
            .get_artists(Some("trackCount"), Some("desc"), 100, 0)
            .unwrap();
        let names: Vec<&str> = by_tracks.iter().map(|a| a.name.as_str()).collect();
        // 3, 2, 1, 1 → 同値の Ace / Bee は name 昇順で安定。
        assert_eq!(names, vec!["Big", "Mid", "Ace", "Bee"]);

        let by_albums = db
            .get_artists(Some("albumCount"), Some("asc"), 100, 0)
            .unwrap();
        let names: Vec<&str> = by_albums.iter().map(|a| a.name.as_str()).collect();
        // 1, 1, 2, 2 → 同値は name 昇順。
        assert_eq!(names, vec!["Ace", "Bee", "Big", "Mid"]);

        // ページング: 2 件ずつ取っても全体の並びと一致する。
        let all = db.get_artists(Some("name"), Some("asc"), 100, 0).unwrap();
        let mut paged = Vec::new();
        for offset in [0, 2] {
            paged.extend(
                db.get_artists(Some("name"), Some("asc"), 2, offset)
                    .unwrap(),
            );
        }
        assert_eq!(
            all.iter().map(|a| a.name.clone()).collect::<Vec<_>>(),
            paged.iter().map(|a| a.name.clone()).collect::<Vec<_>>()
        );
    }

    #[test]
    fn windows_library_root() {
        let paths = vec![
            r"C:\Users\me\Music\iTunes\iTunes Media\Music\Alpha\A1\01.mp3".to_string(),
            r"C:\Users\me\Music\iTunes\iTunes Media\Music\Beta\B1\02.m4a".to_string(),
            r"C:\Users\me\Music\iTunes\iTunes Media\Music\Gamma\G1\03.flac".to_string(),
        ];
        assert_eq!(
            common_dir_prefix(&paths).as_deref(),
            Some(r"C:\Users\me\Music\iTunes\iTunes Media\Music")
        );
    }

    #[test]
    fn outlier_podcasts_does_not_pull_root_up() {
        let mut paths = Vec::new();
        for i in 0..400 {
            paths.push(format!(
                r"C:\Users\me\Music\iTunes\iTunes Media\Music\Artist{}\Album\01.mp3",
                i % 40
            ));
        }
        for i in 0..5 {
            paths.push(format!(
                r"C:\Users\me\Music\iTunes\iTunes Media\Podcasts\Show\ep{i}.mp3"
            ));
        }
        assert_eq!(
            common_dir_prefix(&paths).as_deref(),
            Some(r"C:\Users\me\Music\iTunes\iTunes Media\Music")
        );
    }

    #[test]
    fn all_in_one_root_and_mixed_separators() {
        // 全曲が 1 ルート配下 (Unix)。
        let p: Vec<String> = (0..30)
            .map(|i| format!("/m/lib/A{}/B/1.mp3", i % 10))
            .collect();
        assert_eq!(common_dir_prefix(&p).as_deref(), Some("/m/lib"));
        // 区切り文字が混在していても成分で比較する。
        let p = vec![
            r"C:\Music/Alpha\a.mp3".to_string(),
            r"C:\Music\Beta/b.mp3".to_string(),
        ];
        assert_eq!(common_dir_prefix(&p).as_deref(), Some(r"C:\Music"));
    }

    #[test]
    fn small_libraries_use_strict_prefix() {
        // 小規模では 1 件の外れ値も 5% を超えるので厳密な共通プレフィックスと同じ。
        let p = vec![
            "/lib/Music/A/1.mp3".to_string(),
            "/lib/Music/B/2.mp3".to_string(),
            "/lib/Podcasts/C/3.mp3".to_string(),
        ];
        assert_eq!(common_dir_prefix(&p).as_deref(), Some("/lib"));
    }

    #[test]
    fn dominant_artist_does_not_descend_into_artist_dir() {
        // 1 アーティストが多数派でも 98% 未満 (100/105 = 95.2%) ならアーティストフォルダには降りない。
        let mut p: Vec<String> = (0..100)
            .map(|i| format!("/lib/Music/Big/Album{}/{i}.mp3", i % 5))
            .collect();
        for a in ["A", "B", "C", "D", "E"] {
            p.push(format!("/lib/Music/{a}/Al/1.mp3"));
        }
        assert_eq!(common_dir_prefix(&p).as_deref(), Some("/lib/Music"));
    }

    #[test]
    fn misplaced_artist_dirs_and_podcasts_are_ignored() {
        // 実ライブラリ相当: Music 配下が大半で、iTunes Media 直下に誤配置のアーティスト
        // フォルダ 6 個 (各 3 曲) と Podcasts 5 曲がある。
        let base = r"C:\Users\me\Music\iTunes\iTunes Media";
        let mut paths: Vec<String> = (0..2000)
            .map(|i| format!(r"{base}\Music\Artist{}\Album\{i}.mp3", i % 100))
            .collect();
        for a in 0..6 {
            for t in 0..3 {
                paths.push(format!(r"{base}\Stray{a}\Album\{t}.mp3"));
            }
        }
        for i in 0..5 {
            paths.push(format!(r"{base}\Podcasts\Show\ep{i}.mp3"));
        }
        assert_eq!(
            common_dir_prefix(&paths).as_deref(),
            Some(format!(r"{base}\Music").as_str())
        );
    }

    #[test]
    fn unix_library_root() {
        let paths = vec![
            "/home/me/Music/Artist1/Album/1.flac".to_string(),
            "/home/me/Music/Artist2/Album/2.flac".to_string(),
        ];
        assert_eq!(common_dir_prefix(&paths).as_deref(), Some("/home/me/Music"));
    }

    #[test]
    fn none_when_too_few_or_divergent() {
        assert_eq!(common_dir_prefix(&[]), None);
        assert_eq!(common_dir_prefix(&["/a/b/c.mp3".to_string()]), None); // 1件
                                                                          // 異なるドライブ → 共通プレフィックス無し。
        let p = vec!["C:\\x\\1.mp3".to_string(), "D:\\y\\2.mp3".to_string()];
        assert_eq!(common_dir_prefix(&p), None);
    }

    // ────────────────────────────────────────────────────────────────
    // AlbumRow 集約クエリのテスト
    // ────────────────────────────────────────────────────────────────

    /// コンピレーション束ね: compilation=1・同じアルバム・アーティストが曲ごとに異なる3曲
    /// → get_albums が1行、track_count=3、album_artist="Various Artists"、is_compilation=true。
    #[test]
    fn album_row_compilation_bundled() {
        let db = Database::open_memory().unwrap();
        for (tid, artist) in [(100i64, "ArtistA"), (101, "ArtistB"), (102, "ArtistC")] {
            db.conn
                .execute(
                    "INSERT INTO tracks (track_id, name, artist, album, compilation, file_exists, track_number)
                     VALUES (?1, ?2, ?3, 'Greatest Hits', 1, 1, ?4)",
                    rusqlite::params![tid, format!("t{tid}"), artist, tid - 99],
                )
                .unwrap();
        }
        let albums = db.get_albums(None, None, 100, 0).unwrap();
        assert_eq!(albums.len(), 1, "コンピは1行に束ねられるべき");
        let a = &albums[0];
        assert_eq!(a.track_count, 3);
        assert_eq!(a.album_artist, "Various Artists");
        assert!(a.is_compilation);
        assert!(a.album_key.starts_with("cmp:"));
    }

    /// 通常アルバム: 同じ album_artist + album の複数曲 → 1行に束ねる。
    #[test]
    fn album_row_normal_album_bundled() {
        let db = Database::open_memory().unwrap();
        for tid in [200i64, 201, 202] {
            db.conn
                .execute(
                    "INSERT INTO tracks (track_id, name, artist, album_artist, album, file_exists, track_number)
                     VALUES (?1, ?2, 'SameArtist', 'SameArtist', 'SameAlbum', 1, ?3)",
                    rusqlite::params![tid, format!("t{tid}"), tid - 199],
                )
                .unwrap();
        }
        let albums = db.get_albums(None, None, 100, 0).unwrap();
        assert_eq!(albums.len(), 1, "通常アルバムは1行に束ねられるべき");
        assert_eq!(albums[0].track_count, 3);
        assert!(albums[0].album_key.starts_with("al:"));
    }

    /// 空 album: アルバムもアーティストもパスも無い曲は 1 行の「不明なアルバム」(unkd: キー、album = "") にまとまる。
    #[test]
    fn album_row_empty_album_grouped_as_unknown() {
        let db = Database::open_memory().unwrap();
        for tid in [300i64, 301] {
            db.conn
                .execute(
                    "INSERT INTO tracks (track_id, name, album, file_exists)
                     VALUES (?1, ?2, '', 1)",
                    rusqlite::params![tid, format!("t{tid}")],
                )
                .unwrap();
        }
        let albums = db.get_albums(None, None, 100, 0).unwrap();
        assert_eq!(albums.len(), 1, "空albumの曲は1行にまとまるべき");
        assert_eq!(albums[0].album_key, "unkd:");
        assert_eq!(albums[0].album, "");
        assert_eq!(albums[0].track_count, 2);
    }

    /// 空 albumArtist 非コンピ: album_artist 空・artist 同じ・album 同じ → artist にフォールバックして1行。
    #[test]
    fn album_row_fallback_to_artist() {
        let db = Database::open_memory().unwrap();
        for tid in [400i64, 401] {
            db.conn
                .execute(
                    "INSERT INTO tracks (track_id, name, artist, album_artist, album, file_exists, track_number)
                     VALUES (?1, ?2, 'SoloArtist', '', 'SoloAlbum', 1, ?3)",
                    rusqlite::params![tid, format!("t{tid}"), tid - 399],
                )
                .unwrap();
        }
        let albums = db.get_albums(None, None, 100, 0).unwrap();
        assert_eq!(albums.len(), 1, "artistフォールバックで1行に束ねられるべき");
        assert_eq!(albums[0].track_count, 2);
        // album_key に artist 名が含まれること。
        assert!(albums[0].album_key.contains("soloartist"));
    }

    /// multi-disc 並び: get_album_tracks が disc1→disc2 の順(disc_number昇順→track_number昇順)になる。
    #[test]
    fn album_tracks_multi_disc_order() {
        let db = Database::open_memory().unwrap();
        // disc2の曲を先に挿入してもdiscの昇順で並ぶことを確認。
        let rows = [
            // (track_id, disc_number, track_number)
            (500i64, 2i64, 1i64),
            (501, 2, 2),
            (502, 1, 1),
            (503, 1, 2),
        ];
        for (tid, disc, tnum) in rows {
            db.conn
                .execute(
                    "INSERT INTO tracks (track_id, name, artist, album_artist, album, disc_number, track_number, file_exists)
                     VALUES (?1, ?2, 'A', 'A', 'MultiDisc', ?3, ?4, 1)",
                    rusqlite::params![tid, format!("t{tid}"), disc, tnum],
                )
                .unwrap();
        }
        // まず get_albums でアルバムキーを取得。
        let albums = db.get_albums(None, None, 100, 0).unwrap();
        assert_eq!(albums.len(), 1);
        let key = &albums[0].album_key;

        let tracks = db.get_album_tracks(key).unwrap();
        assert_eq!(tracks.len(), 4);
        // disc1-track1, disc1-track2, disc2-track1, disc2-track2 の順。
        assert_eq!(tracks[0].track_id, 502); // disc1 track1
        assert_eq!(tracks[1].track_id, 503); // disc1 track2
        assert_eq!(tracks[2].track_id, 500); // disc2 track1
        assert_eq!(tracks[3].track_id, 501); // disc2 track2
    }

    /// #171: 技術メタデータの書き込み (None は既存値を残す)・列名マッピング・ソート。
    #[test]
    fn tech_meta_set_read_and_sort() {
        use crate::metadata::tech::TechMeta;
        let db = Database::open_memory().unwrap();
        for (id, name) in [(1, "A"), (2, "B"), (3, "C")] {
            db.conn
                .execute(
                    "INSERT INTO tracks (track_id, name, file_exists) VALUES (?1, ?2, 1)",
                    params![id, name],
                )
                .unwrap();
        }
        let flac = TechMeta {
            bitrate_kbps: Some(900),
            sample_rate_hz: Some(44_100),
            bit_depth: Some(16),
            channels: Some(2),
            file_size_bytes: Some(30_000_000),
            codec: Some("FLAC".to_string()),
        };
        assert!(db.set_track_tech_meta(1, &flac).unwrap());
        let mp3 = TechMeta {
            bitrate_kbps: Some(128),
            codec: Some("MP3".to_string()),
            ..Default::default()
        };
        assert!(db.set_track_tech_meta(2, &mp3).unwrap());
        assert!(!db.set_track_tech_meta(99, &mp3).unwrap());

        // None の項目は既存値を消さない。
        db.conn
            .execute(
                "UPDATE tracks SET sample_rate_hz = 48000 WHERE track_id = 2",
                [],
            )
            .unwrap();
        db.set_track_tech_meta(2, &mp3).unwrap();
        let t2 = db.get_track_by_track_id(2).unwrap().unwrap();
        assert_eq!(t2.sample_rate_hz, Some(48_000));
        assert_eq!(t2.bitrate_kbps, Some(128));
        assert_eq!(t2.codec.as_deref(), Some("MP3"));

        // 昇順でも降順でも NULL (曲 3) は末尾。
        let asc: Vec<i64> = db
            .get_tracks(10, 0, Some("bitrate"), Some("asc"))
            .unwrap()
            .iter()
            .map(|t| t.track_id)
            .collect();
        assert_eq!(asc, vec![2, 1, 3]);
        let desc: Vec<i64> = db
            .get_tracks(10, 0, Some("fileSize"), Some("desc"))
            .unwrap()
            .iter()
            .map(|t| t.track_id)
            .collect();
        assert_eq!(desc, vec![1, 2, 3]);
        let by_codec: Vec<i64> = db
            .search_tracks("", 10, 0, Some("codec"), Some("asc"))
            .unwrap()
            .iter()
            .map(|t| t.track_id)
            .collect();
        assert_eq!(by_codec, vec![1, 2, 3]);

        // SELECT * (search_text が間に挟まる列順) でも列名で正しく読める。
        let t1 = db
            .conn
            .query_row(
                "SELECT * FROM tracks WHERE track_id = 1",
                [],
                super::row_to_track,
            )
            .unwrap();
        assert_eq!(t1.bit_depth, Some(16));
        assert_eq!(t1.file_size_bytes, Some(30_000_000));

        // コーデックが読めた (= 実際に読み直した) ときは bit_depth の None も反映する
        // (FLAC → MP3 の再エンコードで 16bit が残らないように)。
        db.set_track_tech_meta(1, &mp3).unwrap();
        let t1 = db.get_track_by_track_id(1).unwrap().unwrap();
        assert_eq!(t1.bit_depth, None);
        assert_eq!(t1.sample_rate_hz, Some(44_100));
        assert_eq!(t1.codec.as_deref(), Some("MP3"));
    }
}

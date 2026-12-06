//! ライブラリのスナップショット (#274)。
//!
//! `library.db` の内容を、grep / jq しやすく diff が小さいチャンク分割 JSON として
//! ローカルフォルダへ書き出す。書き出したあとの同期方法 ([`SnapshotSync`]) を選べる。
//! iTunes 互換 XML の自動エクスポートや library.db バックアップ (#167) とは別物。
//!
//! 出力 (スキーマ v1、詳細は docs/library-snapshot/design.md):
//! ```text
//! <root>/README.md
//! <root>/index.json
//! <root>/artists/<bb>/<name>.json
//! <root>/playlists/<folder>/<...>/<name>.json
//! ```
//!
//! - 日時を含めない。内容が同じならバイト列も同じ (冪等)。
//! - ファイルパス・DB ローカルの数値 ID・解析ベクトル等は出さない。曲の同一性は persistent_id。

pub mod git;
pub mod paths;
pub mod writer;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use rusqlite::Result as SqlResult;
use serde::Serialize;

use crate::db::Database;
use crate::models::Track;
use paths::{bucket_for, group_key, sanitize_name};

/// 出力スキーマのバージョン。
pub const SCHEMA_VERSION: u32 = 1;

/// 自動実行 (`auto = true`) の最短間隔 (秒)。
pub const AUTO_MIN_INTERVAL_SECS: i64 = 30 * 60;

/// 最終成功時刻 (Unix 秒) を保存する app_state のキー。
pub const LAST_SUCCESS_STATE_KEY: &str = "library_snapshot_last_success_at";

/// 最終試行時刻 (Unix 秒) を保存する app_state のキー。自動実行のスロットルはこちらで判定する
/// (失敗し続けても 30 分に 1 回しか git を叩かない・エラーを出さない)。
pub const LAST_ATTEMPT_STATE_KEY: &str = "library_snapshot_last_attempt_at";

/// index.json の `generator` の固定値。出力先が crateforge のスナップショットかの判定に使う。
pub const GENERATOR: &str = "crateforge";

/// 書き出し後の同期方法。将来 Drive / S3 等を足すときはここに追加する。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapshotSync {
    /// ローカルフォルダへ書き出すだけ。
    None,
    /// 書き出し後に `git add` → `git commit` → (upstream があれば) `git push`。
    Git,
}

impl SnapshotSync {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s {
            "none" => Ok(Self::None),
            "git" => Ok(Self::Git),
            other => Err(format!("不明な同期方法です: {other}")),
        }
    }
}

/// `export_library_snapshot` の戻り値。
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotResult {
    pub skipped: bool,
    pub files_written: usize,
    pub files_deleted: usize,
    pub files_unchanged: usize,
    pub tracks: usize,
    pub artists: usize,
    pub playlists: usize,
    /// コミットした場合の短縮ハッシュ。
    pub committed: Option<String>,
    pub pushed: bool,
    /// `gh` で判定した GitHub リポジトリの公開範囲 (例 "PRIVATE")。判定しなかった / できなかったら None。
    pub visibility: Option<String>,
}

/// 生成したファイル一式 (root からの相対パス、区切りは `/`)。
pub struct SnapshotFiles {
    pub files: Vec<(String, Vec<u8>)>,
    pub tracks: usize,
    pub artists: usize,
    pub playlists: usize,
}

/// スナップショットを生成して `root` へ書き出し、`sync` で同期する。
/// `auto` のときは前回成功から [`AUTO_MIN_INTERVAL_SECS`] 未満ならスキップする。
pub fn export(
    db: &Database,
    root: &Path,
    sync: SnapshotSync,
    auto: bool,
) -> Result<SnapshotResult, String> {
    let now = chrono::Utc::now().timestamp();
    if auto {
        let last = db
            .get_state(LAST_ATTEMPT_STATE_KEY)
            .map_err(|e| e.to_string())?
            .and_then(|v| v.parse::<i64>().ok());
        if let Some(last) = last {
            if now - last < AUTO_MIN_INTERVAL_SECS && now >= last {
                return Ok(SnapshotResult {
                    skipped: true,
                    ..Default::default()
                });
            }
        }
    }

    if root.as_os_str().is_empty() {
        return Err("出力先フォルダが指定されていません".to_string());
    }
    // 試行時刻は生成の前に記録する (失敗しても自動実行はスロットルされる)。
    db.set_state(LAST_ATTEMPT_STATE_KEY, &now.to_string())
        .map_err(|e| e.to_string())?;
    // crateforge 以外のファイルがあるフォルダでは何も書かない (完全ミラーで消してしまうため)。
    writer::ensure_snapshot_root(root)?;
    if sync == SnapshotSync::Git {
        // 書き出す前に確認する (git でないフォルダに書き散らさない)。
        git::ensure_repo(root)?;
    }

    let snap = build(db).map_err(|e| format!("スナップショットの生成に失敗しました: {e}"))?;
    let stats = writer::write_snapshot(root, &snap.files)
        .map_err(|e| format!("スナップショットの書き出しに失敗しました: {e}"))?;

    let mut result = SnapshotResult {
        skipped: false,
        files_written: stats.written,
        files_deleted: stats.deleted,
        files_unchanged: stats.unchanged,
        tracks: snap.tracks,
        artists: snap.artists,
        playlists: snap.playlists,
        ..Default::default()
    };

    if sync == SnapshotSync::Git {
        let message = format!(
            "snapshot: {} tracks / {} artists",
            snap.tracks, snap.artists
        );
        let outcome = git::sync(root, &message)?;
        result.committed = outcome.committed;
        result.pushed = outcome.pushed;
        result.visibility = outcome.visibility;
    }

    db.set_state(LAST_SUCCESS_STATE_KEY, &now.to_string())
        .map_err(|e| e.to_string())?;
    Ok(result)
}

// ---------------------------------------------------------------------------
// 入力 (DB からの一括読み込み)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
struct AnalysisRow {
    bpm: Option<f64>,
    key: Option<String>,
    energy: Option<f64>,
    loudness_lufs: Option<f64>,
}

#[derive(Debug, Clone)]
struct PlaylistRow {
    playlist_id: i64,
    persistent_id: Option<String>,
    parent_persistent_id: Option<String>,
    name: String,
    is_folder: bool,
    is_smart: bool,
    smart_criteria: Option<String>,
}

/// DB から tracks / analysis / tags / playlists をそれぞれ一括で読み、スナップショットを組み立てる。
pub fn build(db: &Database) -> SqlResult<SnapshotFiles> {
    let tracks = db.get_all_tracks()?;

    let mut analysis: HashMap<i64, AnalysisRow> = HashMap::new();
    {
        let mut stmt = db.conn.prepare(
            "SELECT track_id, bpm, key_camelot, energy, loudness_lufs
             FROM track_analysis WHERE track_id IS NOT NULL",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                AnalysisRow {
                    bpm: r.get(1)?,
                    key: r.get(2)?,
                    energy: r.get(3)?,
                    loudness_lufs: r.get(4)?,
                },
            ))
        })?;
        for row in rows {
            let (id, a) = row?;
            analysis.insert(id, a);
        }
    }

    let mut tags: HashMap<i64, Vec<String>> = HashMap::new();
    {
        let mut stmt = db.conn.prepare(
            "SELECT tt.track_id, t.namespace, t.value
             FROM track_tags tt JOIN tags t ON t.id = tt.tag_id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        for row in rows {
            let (id, ns, value) = row?;
            tags.entry(id)
                .or_default()
                .push(crate::db::tags::format_tag(&ns, &value));
        }
    }

    let playlists: Vec<PlaylistRow> = {
        let mut stmt = db.conn.prepare(
            "SELECT playlist_id, persistent_id, parent_persistent_id, name,
                    COALESCE(is_folder, 0), COALESCE(is_smart, 0), smart_criteria
             FROM playlists ORDER BY sort_order, name, playlist_id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(PlaylistRow {
                playlist_id: r.get(0)?,
                persistent_id: r.get(1)?,
                parent_persistent_id: r.get(2)?,
                name: r.get(3)?,
                is_folder: r.get::<_, i64>(4)? != 0,
                is_smart: r.get::<_, i64>(5)? != 0,
                smart_criteria: r.get(6)?,
            })
        })?;
        rows.collect::<SqlResult<_>>()?
    };

    // 静的メンバーは playlist_tracks を一括で読む (sort_index 順)。
    let mut static_members: HashMap<i64, Vec<i64>> = HashMap::new();
    {
        let mut stmt = db.conn.prepare(
            "SELECT playlist_id, track_id FROM playlist_tracks ORDER BY playlist_id, sort_index",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?;
        for row in rows {
            let (pl, tid) = row?;
            static_members.entry(pl).or_default().push(tid);
        }
    }
    // スマート (criteria あり) は評価済みのメンバーを出す。評価は 1 パス (全曲は一度だけ読む)。
    let mut members: HashMap<i64, Vec<i64>> = HashMap::new();
    let mut resolver = db.playlist_resolver()?;
    for p in playlists.iter().filter(|p| !p.is_folder) {
        let ids = if resolver.is_smart(p.playlist_id) {
            resolver.track_ids(p.playlist_id)?
        } else {
            static_members.remove(&p.playlist_id).unwrap_or_default()
        };
        members.insert(p.playlist_id, ids);
    }

    Ok(assemble(&tracks, &analysis, &tags, &playlists, &members))
}

// ---------------------------------------------------------------------------
// 出力モデル
// ---------------------------------------------------------------------------

fn is_false(b: &bool) -> bool {
    !*b
}

#[derive(Serialize)]
struct ArtistFile {
    schema_version: u32,
    artists: Vec<ArtistOut>,
}

#[derive(Serialize)]
struct ArtistOut {
    name: String,
    albums: Vec<AlbumOut>,
}

#[derive(Serialize)]
struct AlbumOut {
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    album_artist: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    year: Option<i64>,
    #[serde(skip_serializing_if = "is_false")]
    compilation: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    genre: Option<String>,
    tracks: Vec<TrackOut>,
}

#[derive(Serialize)]
struct AnalysisOut {
    #[serde(skip_serializing_if = "Option::is_none")]
    bpm: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    energy: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    loudness_lufs: Option<f64>,
}

#[derive(Serialize)]
struct TrackOut {
    #[serde(skip_serializing_if = "Option::is_none")]
    persistent_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    artist: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    composer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    genre: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    grouping: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    year: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    disc: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    track: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    duration_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rating: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    play_count: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    skip_count: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_played: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    date_added: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    bpm: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    analysis: Option<AnalysisOut>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tags: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    comments: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    codec: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    bitrate_kbps: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sample_rate_hz: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    bit_depth: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    file_size_bytes: Option<i64>,
    #[serde(skip_serializing_if = "is_false")]
    disabled: bool,
    #[serde(skip_serializing_if = "is_false")]
    missing: bool,
}

#[derive(Serialize)]
struct PlaylistFile {
    schema_version: u32,
    playlists: Vec<PlaylistOut>,
}

#[derive(Serialize)]
struct PlaylistOut {
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    persistent_id: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    folder: Vec<String>,
    #[serde(skip_serializing_if = "is_false")]
    smart: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    smart_criteria: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tracks: Vec<PlaylistTrackOut>,
}

#[derive(Serialize)]
struct PlaylistTrackOut {
    #[serde(skip_serializing_if = "Option::is_none")]
    persistent_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    artist: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
}

#[derive(Serialize)]
struct IndexFile {
    schema_version: u32,
    generator: &'static str,
    counts: IndexCounts,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    artists: Vec<IndexArtist>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    playlists: Vec<IndexPlaylist>,
}

#[derive(Serialize)]
struct IndexCounts {
    tracks: usize,
    artists: usize,
    albums: usize,
    playlists: usize,
}

#[derive(Serialize)]
struct IndexArtist {
    name: String,
    path: String,
    albums: usize,
    tracks: usize,
}

#[derive(Serialize)]
struct IndexPlaylist {
    name: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    folder: Vec<String>,
    path: String,
    tracks: usize,
}

/// 2 スペースインデントの整形 JSON + 末尾改行。
fn to_json_bytes<T: Serialize>(value: &T) -> Vec<u8> {
    let mut v = serde_json::to_vec_pretty(value).expect("snapshot model serializes");
    v.push(b'\n');
    v
}

// ---------------------------------------------------------------------------
// 組み立て
// ---------------------------------------------------------------------------

/// 空白だけ・空文字は None。値そのものは変えない。
fn non_empty(s: &Option<String>) -> Option<String> {
    s.as_ref().filter(|v| !v.trim().is_empty()).cloned()
}

/// 0 以外の値だけ (未設定と同義の 0 を出さない)。
fn non_zero(v: Option<i64>) -> Option<i64> {
    v.filter(|n| *n != 0)
}

fn round_to(v: Option<f64>, digits: i32) -> Option<f64> {
    let p = 10f64.powi(digits);
    v.filter(|x| x.is_finite()).map(|x| (x * p).round() / p)
}

/// 出現回数が最大の値 (同数なら辞書順最小)。
fn most_common<'a, I: IntoIterator<Item = &'a str>>(items: I) -> Option<String> {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for s in items {
        *counts.entry(s).or_default() += 1;
    }
    let mut best: Option<(&str, usize)> = None;
    for (s, c) in counts {
        if best.is_none_or(|(_, bc)| c > bc) {
            best = Some((s, c));
        }
    }
    best.map(|(s, _)| s.to_string())
}

/// 最頻の年 (同数なら小さい方)。
fn most_common_year<I: IntoIterator<Item = i64>>(items: I) -> Option<i64> {
    let mut counts: BTreeMap<i64, usize> = BTreeMap::new();
    for y in items {
        *counts.entry(y).or_default() += 1;
    }
    let mut best: Option<(i64, usize)> = None;
    for (y, c) in counts {
        if best.is_none_or(|(_, bc)| c > bc) {
            best = Some((y, c));
        }
    }
    best.map(|(y, _)| y)
}

/// 曲が属するアーティストグループ名。
fn group_name(t: &Track) -> String {
    if let Some(aa) = t.album_artist.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        return aa.to_string();
    }
    if t.compilation {
        return "Various Artists".to_string();
    }
    if let Some(a) = t.artist.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        return a.to_string();
    }
    "(Unknown Artist)".to_string()
}

fn fraction(n: Option<i64>, of: Option<i64>) -> Option<String> {
    let n = n.filter(|v| *v > 0)?;
    match of.filter(|v| *v > 0) {
        Some(c) => Some(format!("{n}/{c}")),
        None => Some(n.to_string()),
    }
}

fn assemble(
    tracks: &[Track],
    analysis: &HashMap<i64, AnalysisRow>,
    tags: &HashMap<i64, Vec<String>>,
    playlists: &[PlaylistRow],
    members: &HashMap<i64, Vec<i64>>,
) -> SnapshotFiles {
    // --- アーティストグループ ---
    // group key -> (表記ごとの曲, 曲)
    struct Group<'a> {
        spellings: Vec<String>,
        tracks: Vec<&'a Track>,
    }
    let mut groups: BTreeMap<String, Group> = BTreeMap::new();
    for t in tracks {
        let name = group_name(t);
        let g = groups.entry(group_key(&name)).or_insert_with(|| Group {
            spellings: Vec::new(),
            tracks: Vec::new(),
        });
        g.spellings.push(name);
        g.tracks.push(t);
    }

    // ファイルキー (サニタイズ後の小文字) -> (パス, [(並びキー, ArtistOut, albums, tracks)])
    struct ArtistFileAcc {
        path: String,
        entries: Vec<(String, String, ArtistOut)>,
    }
    let mut artist_files: BTreeMap<String, ArtistFileAcc> = BTreeMap::new();
    let mut index_artists: Vec<IndexArtist> = Vec::new();
    let mut album_total = 0usize;

    for (gkey, g) in &groups {
        let display = most_common(g.spellings.iter().map(String::as_str))
            .unwrap_or_else(|| "(Unknown Artist)".to_string());
        let albums = build_albums(&display, &g.tracks, analysis, tags);
        album_total += albums.len();
        let track_total: usize = albums.iter().map(|a| a.tracks.len()).sum();

        let sanitized = sanitize_name(&display);
        let fkey = sanitized.to_lowercase();
        let acc = artist_files.entry(fkey.clone()).or_insert_with(|| ArtistFileAcc {
            path: format!("artists/{}/{}.json", bucket_for(&fkey), sanitized),
            entries: Vec::new(),
        });
        index_artists.push(IndexArtist {
            name: display.clone(),
            path: acc.path.clone(),
            albums: albums.len(),
            tracks: track_total,
        });
        acc.entries.push((
            display.clone(),
            gkey.clone(),
            ArtistOut {
                name: display,
                albums,
            },
        ));
    }

    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    for (_, mut acc) in artist_files {
        acc.entries
            .sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
        let file = ArtistFile {
            schema_version: SCHEMA_VERSION,
            artists: acc.entries.into_iter().map(|(_, _, a)| a).collect(),
        };
        files.push((acc.path, to_json_bytes(&file)));
    }
    index_artists.sort_by(|a, b| (&a.name, &a.path).cmp(&(&b.name, &b.path)));

    // --- プレイリスト ---
    let by_track_id: HashMap<i64, &Track> = tracks.iter().map(|t| (t.track_id, t)).collect();
    let by_pid: HashMap<&str, &PlaylistRow> = playlists
        .iter()
        .filter_map(|p| {
            p.persistent_id
                .as_deref()
                .filter(|s| !s.is_empty())
                .map(|s| (s, p))
        })
        .collect();

    // 親フォルダの名前列 (上から順)。循環・異常な深さは打ち切る。
    let folder_chain = |p: &PlaylistRow| -> Vec<String> {
        let mut chain = Vec::new();
        let mut seen: HashSet<&str> = HashSet::new();
        let mut cur = p.parent_persistent_id.as_deref().filter(|s| !s.is_empty());
        while let Some(pid) = cur {
            if !seen.insert(pid) || chain.len() > 64 {
                break;
            }
            match by_pid.get(pid) {
                Some(parent) => {
                    chain.push(parent.name.clone());
                    cur = parent
                        .parent_persistent_id
                        .as_deref()
                        .filter(|s| !s.is_empty());
                }
                None => break,
            }
        }
        chain.reverse();
        chain
    };

    struct PlEntry {
        folder: Vec<String>,
        out: PlaylistOut,
    }
    let mut entries: Vec<PlEntry> = Vec::new();
    for p in playlists.iter().filter(|p| !p.is_folder) {
        let folder = folder_chain(p);
        let ids = members.get(&p.playlist_id).cloned().unwrap_or_default();
        let ptracks = ids
            .iter()
            .filter_map(|id| by_track_id.get(id))
            .map(|t| PlaylistTrackOut {
                persistent_id: non_empty(&t.persistent_id),
                artist: non_empty(&t.artist),
                name: non_empty(&t.name),
            })
            .collect();
        let smart_criteria = p
            .smart_criteria
            .as_ref()
            .filter(|s| !s.trim().is_empty())
            .map(|s| {
                serde_json::from_str::<serde_json::Value>(s)
                    .unwrap_or_else(|_| serde_json::Value::String(s.clone()))
            });
        let smart = p.is_smart || smart_criteria.is_some();
        entries.push(PlEntry {
            folder: folder.clone(),
            out: PlaylistOut {
                name: p.name.clone(),
                persistent_id: non_empty(&p.persistent_id),
                folder,
                smart,
                smart_criteria,
                tracks: ptracks,
            },
        });
    }
    // パスの決定を順序に依存させないよう、先に並べる。
    entries.sort_by(|a, b| {
        (&a.folder, &a.out.name, &a.out.persistent_id).cmp(&(
            &b.folder,
            &b.out.name,
            &b.out.persistent_id,
        ))
    });

    // ディレクトリは小文字キーで同一視し、最初に出てきた表記にそろえる。
    let mut dir_spelling: HashMap<String, String> = HashMap::new();
    struct PlFileAcc {
        path: String,
        items: Vec<PlaylistOut>,
    }
    let mut pl_files: BTreeMap<String, PlFileAcc> = BTreeMap::new();
    let mut index_playlists: Vec<IndexPlaylist> = Vec::new();
    let playlist_total = entries.len();
    for e in entries {
        let mut dir = String::from("playlists");
        for comp in &e.folder {
            let candidate = format!("{dir}/{}", sanitize_name(comp));
            dir = dir_spelling
                .entry(candidate.to_lowercase())
                .or_insert(candidate)
                .clone();
        }
        let path = format!("{dir}/{}.json", sanitize_name(&e.out.name));
        let fkey = path.to_lowercase();
        let acc = pl_files.entry(fkey).or_insert_with(|| PlFileAcc {
            path: path.clone(),
            items: Vec::new(),
        });
        index_playlists.push(IndexPlaylist {
            name: e.out.name.clone(),
            folder: e.folder.clone(),
            path: acc.path.clone(),
            tracks: e.out.tracks.len(),
        });
        acc.items.push(e.out);
    }
    for (_, mut acc) in pl_files {
        acc.items
            .sort_by(|a, b| (&a.name, &a.persistent_id).cmp(&(&b.name, &b.persistent_id)));
        let file = PlaylistFile {
            schema_version: SCHEMA_VERSION,
            playlists: acc.items,
        };
        files.push((acc.path, to_json_bytes(&file)));
    }
    index_playlists.sort_by(|a, b| (&a.path, &a.name).cmp(&(&b.path, &b.name)));

    let artist_total = index_artists.len();
    let index = IndexFile {
        schema_version: SCHEMA_VERSION,
        generator: GENERATOR,
        counts: IndexCounts {
            tracks: tracks.len(),
            artists: artist_total,
            albums: album_total,
            playlists: playlist_total,
        },
        artists: index_artists,
        playlists: index_playlists,
    };
    files.push(("index.json".to_string(), to_json_bytes(&index)));
    files.push(("README.md".to_string(), readme().into_bytes()));
    files.sort_by(|a, b| a.0.cmp(&b.0));

    SnapshotFiles {
        files,
        tracks: tracks.len(),
        artists: artist_total,
        playlists: playlist_total,
    }
}

fn build_albums(
    artist_display: &str,
    tracks: &[&Track],
    analysis: &HashMap<i64, AnalysisRow>,
    tags: &HashMap<i64, Vec<String>>,
) -> Vec<AlbumOut> {
    let mut by_album: BTreeMap<String, Vec<&Track>> = BTreeMap::new();
    for t in tracks {
        let key = group_key(t.album.as_deref().map(str::trim).unwrap_or(""));
        by_album.entry(key).or_default().push(t);
    }

    let mut albums: Vec<(String, AlbumOut)> = Vec::new();
    for (akey, mut ts) in by_album {
        let title = most_common(
            ts.iter()
                .filter_map(|t| t.album.as_deref())
                .filter(|s| !s.trim().is_empty()),
        );
        let album_artist = most_common(
            ts.iter()
                .filter_map(|t| t.album_artist.as_deref())
                .filter(|s| !s.trim().is_empty()),
        )
        .filter(|aa| aa != artist_display);
        let year = most_common_year(ts.iter().filter_map(|t| t.year.filter(|y| *y > 0)));
        let compilation = ts.iter().any(|t| t.compilation);
        let genre = {
            let first = non_empty(&ts[0].genre);
            if first.is_some() && ts.iter().all(|t| non_empty(&t.genre) == first) {
                first
            } else {
                None
            }
        };

        ts.sort_by(|a, b| {
            let ka = (
                a.disc_number.is_none(),
                a.disc_number,
                a.track_number.is_none(),
                a.track_number,
                a.name.as_deref().unwrap_or(""),
                a.persistent_id.as_deref().unwrap_or(""),
                a.track_id,
            );
            let kb = (
                b.disc_number.is_none(),
                b.disc_number,
                b.track_number.is_none(),
                b.track_number,
                b.name.as_deref().unwrap_or(""),
                b.persistent_id.as_deref().unwrap_or(""),
                b.track_id,
            );
            ka.cmp(&kb)
        });

        let track_outs = ts
            .iter()
            .map(|t| track_out(t, artist_display, genre.as_deref(), year, analysis, tags))
            .collect();

        albums.push((
            akey,
            AlbumOut {
                title,
                album_artist,
                year,
                compilation,
                genre,
                tracks: track_outs,
            },
        ));
    }

    albums.sort_by(|(ka, a), (kb, b)| {
        let ya = (a.year.is_none(), a.year);
        let yb = (b.year.is_none(), b.year);
        ya.cmp(&yb)
            .then_with(|| a.title.as_deref().unwrap_or("").cmp(b.title.as_deref().unwrap_or("")))
            .then_with(|| ka.cmp(kb))
    });
    albums.into_iter().map(|(_, a)| a).collect()
}

fn track_out(
    t: &Track,
    artist_display: &str,
    album_genre: Option<&str>,
    album_year: Option<i64>,
    analysis: &HashMap<i64, AnalysisRow>,
    tags: &HashMap<i64, Vec<String>>,
) -> TrackOut {
    let a = analysis.get(&t.track_id);
    let analysis_out = a.and_then(|a| {
        let out = AnalysisOut {
            bpm: round_to(a.bpm, 2),
            key: non_empty(&a.key),
            energy: round_to(a.energy, 3),
            loudness_lufs: round_to(a.loudness_lufs, 2),
        };
        if out.bpm.is_none() && out.key.is_none() && out.energy.is_none() && out.loudness_lufs.is_none()
        {
            None
        } else {
            Some(out)
        }
    });
    let key = non_empty(&t.key_camelot_user).or_else(|| a.and_then(|a| non_empty(&a.key)));
    let mut tag_list = tags.get(&t.track_id).cloned().unwrap_or_default();
    tag_list.sort();
    tag_list.dedup();

    TrackOut {
        persistent_id: non_empty(&t.persistent_id),
        name: non_empty(&t.name),
        artist: non_empty(&t.artist).filter(|a| a != artist_display),
        composer: non_empty(&t.composer),
        genre: non_empty(&t.genre).filter(|g| Some(g.as_str()) != album_genre),
        grouping: non_empty(&t.grouping),
        year: t.year.filter(|y| *y > 0).filter(|y| Some(*y) != album_year),
        disc: fraction(t.disc_number, t.disc_count),
        track: fraction(t.track_number, t.track_count),
        duration_ms: non_zero(t.total_time_ms),
        rating: non_zero(t.rating),
        play_count: non_zero(t.play_count),
        skip_count: non_zero(t.skip_count),
        last_played: non_empty(&t.last_played),
        date_added: non_empty(&t.date_added),
        bpm: non_zero(t.bpm),
        key,
        analysis: analysis_out,
        tags: tag_list,
        comments: non_empty(&t.comments),
        codec: non_empty(&t.codec),
        bitrate_kbps: non_zero(t.bitrate_kbps),
        sample_rate_hz: non_zero(t.sample_rate_hz),
        bit_depth: non_zero(t.bit_depth),
        file_size_bytes: non_zero(t.file_size_bytes),
        disabled: t.disabled,
        missing: !t.file_exists,
    }
}

fn readme() -> String {
    format!(
        r#"# Crateforge library snapshot

このフォルダは Crateforge が自動生成したライブラリのスナップショットです (schema_version: {SCHEMA_VERSION})。
**手で編集しないでください。** 次の書き出しで上書き・削除されます。

## 入口

まず `index.json` を読んでください。全アーティスト・全プレイリストの目録 (名前・ファイルパス・件数) があります。
`"generator": "{GENERATOR}"` は、このフォルダが Crateforge のスナップショットであることの目印です (Crateforge はこれが無いフォルダの `artists/` `playlists/` を消しません)。

## 構成

```
README.md                       このファイル
index.json                      目録 {{ schema_version, generator: "{GENERATOR}", counts, artists[], playlists[] }}
artists/<bb>/<name>.json        アーティストごとのアルバム・曲 {{ schema_version, artists[] }}
playlists/<folder>/<name>.json  プレイリストごとの曲順 {{ schema_version, playlists[] }}
```

- `<bb>` はファイル名から決まる 2 桁 16 進のバケット (00-ff)。ディレクトリあたりの件数を抑えるためのもの。
- ファイル名が衝突する (大文字小文字違いなど) 場合は同じファイルの配列に複数エントリが入ります。
- 値の無いフィールドは省略されます。日時は書き出し時刻を含みません (履歴は git のコミット日時で)。

## artists/*.json

`artists[].albums[].tracks[]` に曲が入ります。アルバムは `title`, `album_artist`, `year`, `compilation`, `genre` (全曲共通のとき) を持ちます。
曲のフィールド: `persistent_id` (曲の同一性), `name`, `artist` (グループ名と違うとき), `composer`, `genre`, `grouping`, `year`,
`disc` ("1/2"), `track` ("3/12"), `duration_ms`, `rating` (0-100), `play_count`, `skip_count`, `last_played`, `date_added`,
`bpm`, `key` (Camelot), `analysis` ({{bpm, key, energy, loudness_lufs}}), `tags` ("namespace:value"), `comments`,
`codec`, `bitrate_kbps`, `sample_rate_hz`, `bit_depth`, `file_size_bytes`, `disabled`, `missing` (ファイルが見つからない)。

ファイルパスや DB 内部の数値 ID は含みません。

## playlists/*.json

`playlists[]` は `name`, `persistent_id`, `folder` (親フォルダ名の列), `smart`, `smart_criteria`, `tracks[]` ({{persistent_id, artist, name}}, 曲順どおり) を持ちます。

## 使い方の例

```sh
rg '"persistent_id": "0123456789ABCDEF"' artists
rg -l '"key": "8A"' artists
jq '.artists[] | select(.tracks > 50)' index.json
jq -r '.playlists[] | .path' index.json
```
"#
    )
}

#[cfg(test)]
mod tests;

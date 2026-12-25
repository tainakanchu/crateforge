//! 操作履歴 (Activity journal) と Undo (#126)。設計は docs/activity/design.md。
//!
//! - 記録はアプリ層で明示的に行う (SQLite トリガは使わない)。GUI コマンドと HTTP API のアダプタは
//!   [`Journal`] を作り、書き込みを Journal のメソッド経由で行ってから [`Journal::commit`] する。
//!   1 ユーザー操作 (= 1 コマンド / 1 リクエスト) = 1 件。`group` を渡すと同じ group・同じ出所の
//!   直近の記録 ([`GROUP_WINDOW_SECS`] 以内) に合流する (Get Info の保存のように 1 操作で複数コマンドを呼ぶ場合)。
//! - 対象は persistent ID で識別する (無い古い行だけ行 ID)。
//! - Undo は履歴を巻き戻さず、現在の状態に逆の変更を **通常の書き込み経路** で適用する。
//!   先に現在値が記録時の「変更後」と一致するか確かめ、食い違えば既定は何もせず衝突を返す。

use std::collections::{BTreeMap, HashSet};
use std::fmt;

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::db::activity::{ActivityRow, ActivityTrackRow, NewActivity};
use crate::db::tags::{format_tag, parse_tag_str};
use crate::db::tracks::CheckedTrackEdit;
use crate::db::Database;
use crate::library::edit::{
    write_back_tags, AlbumArtistTouched, EditError, SortTouched, Touched, TrackEditOutcome,
};
use crate::library::genre::{GenreTagError, GenreTagOutcome};
use crate::models::{Playlist, SmartCriteria, Track, TrackEdit};
use crate::organizer::AlbumArtistTag;

/// 保持する件数の上限。
pub const MAX_ENTRIES: i64 = 1000;
/// 保持する期間 (日)。
pub const MAX_AGE_DAYS: i64 = 90;
/// 1 件で before/after を持つ対象数の上限。超えたら Undo 不可として記録する。
pub const MAX_UNDO_ITEMS: usize = 5000;
/// group 合流の窓 (秒)。直近の記録の更新からこの時間以内なら合流する。
pub const GROUP_WINDOW_SECS: i64 = 120;

const REASON_TOO_LARGE: &str = "対象が多すぎるため (5000 件超)";
const REASON_ARTWORK: &str = "画像は保存していないため";
const REASON_FOLDER: &str = "フォルダの削除は戻せません";
const REASON_NO_ID: &str = "ID が無いため";
const REASON_UNDO: &str = "取り消し操作は戻せません";
const REASON_SENT: &str = "母艦へ送信済み";
const REASON_FILES_DELETED: &str = "ファイルを削除済み";
const REASON_ROWS_REMOVED: &str = "曲の情報を保存していないため";
const REASON_NO_LOCATION: &str = "元の場所が記録されていないため";
const REASON_OLD_FILE_MISSING: &str = "元のファイルが見つからないため";

/// 曲メタデータとして記録・Undo する項目 (TrackEdit / Track の camelCase 名)。
const TRACK_FIELDS: [&str; 23] = [
    "name",
    "artist",
    "albumArtist",
    "composer",
    "album",
    "genre",
    "comments",
    "sortName",
    "sortArtist",
    "sortAlbum",
    "sortAlbumArtist",
    "year",
    "bpm",
    "rating",
    "trackNumber",
    "trackCount",
    "discNumber",
    "discCount",
    "compilation",
    "disabled",
    "playCount",
    "skipCount",
    "keyCamelotUser",
];
/// TrackEdit で `Option<String>` (null は「変更なし」) の項目。Undo で null を "" にする。
const STRING_FIELDS: [&str; 11] = [
    "name",
    "artist",
    "albumArtist",
    "composer",
    "album",
    "genre",
    "comments",
    // 並べ替え用の読み (#156)。"" は「未設定に戻す」(DB は NULL)。
    "sortName",
    "sortArtist",
    "sortAlbum",
    "sortAlbumArtist",
];

/// 変更の出所。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Desktop,
    Api,
    /// federation (母艦への書き戻し・送信・退避)。ローカルの編集と履歴で見分けるため別の出所にする。
    Sync,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Source::Desktop => "desktop",
            Source::Api => "api",
            Source::Sync => "sync",
        }
    }
}

/// 記録時の曲の参照。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrackRef {
    pub id: i64,
    pub pid: Option<String>,
    pub name: String,
}

impl TrackRef {
    pub(crate) fn of(track: &Track) -> Self {
        Self::from_parts(
            track.track_id,
            track.persistent_id.as_deref(),
            track.name.as_deref(),
        )
    }

    fn of_row(row: &ActivityTrackRow) -> Self {
        Self::from_parts(
            row.track_id,
            row.persistent_id.as_deref(),
            row.name.as_deref(),
        )
    }

    fn from_parts(id: i64, pid: Option<&str>, name: Option<&str>) -> Self {
        TrackRef {
            id,
            pid: pid.filter(|p| !p.is_empty()).map(str::to_string),
            name: name
                .filter(|n| !n.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("曲 #{id}")),
        }
    }
}

/// 重複を除いた id の列 (最初に出た順)。
fn unique_ids(ids: &[i64]) -> Vec<i64> {
    let mut seen = HashSet::new();
    ids.iter().copied().filter(|id| seen.insert(*id)).collect()
}

/// 記録時のプレイリストの参照。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlaylistRef {
    pub id: i64,
    pub pid: Option<String>,
    pub name: String,
}

impl PlaylistRef {
    fn of(p: &Playlist) -> Self {
        PlaylistRef {
            id: p.playlist_id,
            pid: p.persistent_id.clone().filter(|p| !p.is_empty()),
            name: p.name.clone(),
        }
    }
}

/// プレイリストの曲順の 1 曲。persistent ID で識別し、persistent ID の無い曲だけ track_id で引く。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TrackKey {
    pub pid: Option<String>,
    pub id: i64,
}

impl TrackKey {
    /// 同じ曲か (両方に persistent ID があればそれで、無ければ track_id で比べる)。
    fn same(&self, other: &TrackKey) -> bool {
        match (&self.pid, &other.pid) {
            (Some(a), Some(b)) => a == b,
            _ => self.id == other.id,
        }
    }
}

/// track_id の列を [`TrackKey`] の列にする (ライブラリに無い id は persistent ID なし)。
/// 曲の行全体は読まない ([`Database::activity_track_rows`])。
fn track_keys(db: &Database, ids: &[i64]) -> rusqlite::Result<Vec<TrackKey>> {
    let pids: std::collections::HashMap<i64, String> = db
        .activity_track_rows(&unique_ids(ids))?
        .into_iter()
        .filter_map(|t| Some((t.track_id, t.persistent_id.filter(|p| !p.is_empty())?)))
        .collect();
    Ok(ids
        .iter()
        .map(|&id| TrackKey {
            pid: pids.get(&id).cloned(),
            id,
        })
        .collect())
}

fn same_order(a: &[TrackKey], b: &[TrackKey]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.same(y))
}

/// [`TrackKey`] の列をいまの track_id の列に解決する。見つからない曲があれば、その数を `Err` で返す。
fn resolve_keys(db: &Database, keys: &[TrackKey]) -> rusqlite::Result<Result<Vec<i64>, usize>> {
    let mut cache: std::collections::HashMap<&TrackKey, Option<i64>> = Default::default();
    let mut out = Vec::with_capacity(keys.len());
    let mut missing = 0;
    for k in keys {
        let found = match cache.get(k) {
            Some(v) => *v,
            None => {
                let v = match &k.pid {
                    Some(pid) => db
                        .get_tracks_by_persistent_ids(std::slice::from_ref(pid))?
                        .into_iter()
                        .next()
                        .map(|t| t.track_id),
                    None => db.get_track_by_track_id(k.id)?.map(|t| t.track_id),
                };
                cache.insert(k, v);
                v
            }
        };
        match found {
            Some(id) => out.push(id),
            None => missing += 1,
        }
    }
    Ok(if missing == 0 { Ok(out) } else { Err(missing) })
}

/// 削除したプレイリストの復元用スナップショット。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaylistSnapshot {
    pub playlist: PlaylistRef,
    pub parent_pid: Option<String>,
    pub is_folder: bool,
    pub sort_order: Option<i64>,
    pub smart_criteria: Option<SmartCriteria>,
    pub tracks: Vec<TrackKey>,
    /// 削除前の `is_user_created` (iTunes 取り込み・同期で来たプレイリストは false)。
    /// 復元でこれに戻す (同期の作成判定と XML 再取り込みの名前照合が変わらないように)。
    #[serde(default)]
    pub is_user_created: Option<bool>,
}

/// 1 項目の変更 (payload に JSON の配列で入れる)。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Change {
    TrackField {
        track: TrackRef,
        field: String,
        before: Value,
        after: Value,
        /// この編集で、ファイルのアルバムアーティストのタグが付いたか消えたか。タグの無い曲の値は取り込みが
        /// アーティストで代用したもので、値を戻すだけではタグの有無まで戻らないので残す
        /// ([`Journal::note_album_artist_tag`])。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        album_artist_tag: Option<AlbumArtistTag>,
    },
    TrackTag {
        track: TrackRef,
        tag: String,
        before: bool,
        after: bool,
    },
    PlaylistTracks {
        playlist: PlaylistRef,
        before: Vec<TrackKey>,
        after: Vec<TrackKey>,
    },
    PlaylistName {
        playlist: PlaylistRef,
        before: String,
        after: String,
    },
    PlaylistCreated {
        playlist: PlaylistRef,
        /// 作成時のスマート条件 (Undo 前に、その後で条件が変わっていないか確かめる)。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        criteria: Option<SmartCriteria>,
    },
    PlaylistDeleted {
        snapshot: PlaylistSnapshot,
    },
    SmartCriteria {
        playlist: PlaylistRef,
        before: Option<SmartCriteria>,
        after: Option<SmartCriteria>,
    },
    Artwork {
        track: TrackRef,
        removed: bool,
    },
    /// 曲のファイルの場所の変更。`moved` は実ファイルを動かした (整理) か、参照先だけを付け替えた
    /// (「ファイルの場所を指定…」) か。`size` / `mtime` (UNIX ミリ秒) は移動後のファイルの指紋で、
    /// Undo 時にファイルが変わっていないかを確かめる (音源はコピーしない)。
    TrackLocation {
        track: TrackRef,
        from: Option<String>,
        to: String,
        moved: bool,
        size: Option<u64>,
        mtime: Option<i64>,
    },
    /// パスの一括付け替え (#88、[`crate::library::relocate`])。`from` / `to` は正規化した先頭、
    /// `tracks` は書き換えた曲の track_id。曲ごとの前後のパスは持たず (数万曲でも記録が大きくならない)、
    /// Undo は今も `to` の下にある曲を `to` → `from` で付け替え直す。`library_root` は整理先フォルダも
    /// 書き換えたときの (前, 後)。
    PathRemap {
        from: String,
        to: String,
        tracks: Vec<i64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        library_root: Option<(String, String)>,
    },
    /// 母艦へ送った (writeback の push) 曲の項目。記録のみ (Undo しない)。
    MasterTrackField {
        track: TrackRef,
        field: String,
        before: Value,
        after: Value,
    },
    /// 母艦へ送ったプレイリスト操作 (`op` は playlistCreated / playlistName / playlistTracks)。記録のみ。
    MasterPlaylist {
        name: String,
        pid: String,
        op: String,
        before: Value,
        after: Value,
    },
    /// 記録だけ残す曲単位の出来事 (`event` は deleted / removed / evicted / pushed / analysisPushed)。
    TrackEvent {
        track: TrackRef,
        event: String,
    },
}

impl Change {
    /// 件数を数えるための対象キー。
    fn target_key(&self) -> String {
        match self {
            Change::TrackField { track, .. }
            | Change::TrackTag { track, .. }
            | Change::Artwork { track, .. }
            | Change::TrackLocation { track, .. }
            | Change::MasterTrackField { track, .. }
            | Change::TrackEvent { track, .. } => format!("t:{}", track.id),
            Change::MasterPlaylist { pid, .. } => format!("mp:{pid}"),
            Change::PlaylistTracks { playlist, .. }
            | Change::PlaylistName { playlist, .. }
            | Change::PlaylistCreated { playlist, .. }
            | Change::SmartCriteria { playlist, .. } => format!("p:{}", playlist.id),
            Change::PlaylistDeleted { snapshot } => format!("p:{}", snapshot.playlist.id),
            Change::PathRemap { from, to, .. } => format!("remap:{from}>{to}"),
        }
    }

    /// 件数に数える対象のキー。パスの一括付け替えは書き換えた曲ごとに数える。
    fn target_keys(&self, out: &mut HashSet<String>) {
        match self {
            Change::PathRemap { tracks, .. } if !tracks.is_empty() => {
                out.extend(tracks.iter().map(|id| format!("t:{id}")));
            }
            _ => {
                out.insert(self.target_key());
            }
        }
    }

    fn is_track(&self) -> bool {
        matches!(
            self,
            Change::TrackField { .. }
                | Change::TrackTag { .. }
                | Change::Artwork { .. }
                | Change::TrackLocation { .. }
                | Change::MasterTrackField { .. }
                | Change::TrackEvent { .. }
                | Change::PathRemap { .. }
        )
    }

    /// 曲の変更なら、その曲の参照。
    fn track_ref(&self) -> Option<&TrackRef> {
        match self {
            Change::TrackField { track, .. }
            | Change::TrackTag { track, .. }
            | Change::Artwork { track, .. }
            | Change::TrackLocation { track, .. }
            | Change::MasterTrackField { track, .. }
            | Change::TrackEvent { track, .. } => Some(track),
            _ => None,
        }
    }

    /// 項目の大きさ (巨大 payload の判定用)。
    fn weight(&self) -> usize {
        match self {
            Change::PlaylistTracks { before, after, .. } => before.len().max(after.len()).max(1),
            Change::PlaylistDeleted { snapshot } => snapshot.tracks.len().max(1),
            _ => 1,
        }
    }

    /// 表示用 (詳細)。
    pub fn view(&self) -> ChangeView {
        let rule_count =
            |c: &Option<SmartCriteria>| c.as_ref().map(|c| c.rules.len() + c.groups.len());
        match self {
            Change::TrackField {
                track,
                field,
                before,
                after,
                album_artist_tag,
            } => {
                // ライブラリの値は同じで、ファイルのタグだけが付いた・消えたときは、タグの無い側を空で見せる。
                let (before, after) = match album_artist_tag.filter(|_| before == after) {
                    Some(AlbumArtistTag::Added) => (Value::Null, after.clone()),
                    Some(AlbumArtistTag::Removed) => (before.clone(), Value::Null),
                    None => (before.clone(), after.clone()),
                };
                ChangeView {
                    target: track.name.clone(),
                    field: field.clone(),
                    before,
                    after,
                }
            }
            Change::TrackTag {
                track,
                tag,
                before,
                after,
            } => ChangeView {
                target: format!("{} · {}", track.name, tag),
                field: "tag".into(),
                before: Value::Bool(*before),
                after: Value::Bool(*after),
            },
            Change::PlaylistTracks {
                playlist,
                before,
                after,
            } => ChangeView {
                target: playlist.name.clone(),
                field: "playlistTracks".into(),
                before: before.len().into(),
                after: after.len().into(),
            },
            Change::PlaylistName {
                playlist,
                before,
                after,
            } => ChangeView {
                target: playlist.name.clone(),
                field: "playlistName".into(),
                before: before.clone().into(),
                after: after.clone().into(),
            },
            Change::PlaylistCreated { playlist, .. } => ChangeView {
                target: playlist.name.clone(),
                field: "playlistCreated".into(),
                before: Value::Null,
                after: playlist.name.clone().into(),
            },
            Change::PlaylistDeleted { snapshot } => ChangeView {
                target: snapshot.playlist.name.clone(),
                field: "playlistDeleted".into(),
                before: snapshot.playlist.name.clone().into(),
                after: Value::Null,
            },
            Change::SmartCriteria {
                playlist,
                before,
                after,
            } => ChangeView {
                target: playlist.name.clone(),
                field: "smartCriteria".into(),
                before: rule_count(before).into(),
                after: rule_count(after).into(),
            },
            Change::Artwork { track, .. } => ChangeView {
                target: track.name.clone(),
                field: "artwork".into(),
                before: Value::Null,
                after: Value::Null,
            },
            Change::TrackLocation {
                track, from, to, ..
            } => ChangeView {
                target: track.name.clone(),
                field: "location".into(),
                before: from.clone().map(Value::from).unwrap_or(Value::Null),
                after: to.clone().into(),
            },
            Change::MasterTrackField {
                track,
                field,
                before,
                after,
            } => ChangeView {
                target: track.name.clone(),
                field: format!("master:{field}"),
                before: before.clone(),
                after: after.clone(),
            },
            Change::MasterPlaylist {
                name,
                op,
                before,
                after,
                ..
            } => ChangeView {
                target: name.clone(),
                field: format!("master:{op}"),
                before: before.clone(),
                after: after.clone(),
            },
            Change::TrackEvent { track, event } => ChangeView {
                target: track.name.clone(),
                field: event.clone(),
                before: Value::Null,
                after: Value::Null,
            },
            Change::PathRemap {
                from, to, tracks, ..
            } => ChangeView {
                target: format!("{} 曲", tracks.len()),
                field: "location".into(),
                before: from.clone().into(),
                after: to.clone().into(),
            },
        }
    }

    /// Undo の記録に入れる逆向きの変更。
    fn inverse(&self) -> Change {
        match self.clone() {
            Change::TrackField {
                track,
                field,
                before,
                after,
                album_artist_tag,
            } => Change::TrackField {
                track,
                field,
                before: after,
                after: before,
                album_artist_tag: album_artist_tag.map(AlbumArtistTag::inverse),
            },
            Change::TrackTag {
                track,
                tag,
                before,
                after,
            } => Change::TrackTag {
                track,
                tag,
                before: after,
                after: before,
            },
            Change::PlaylistTracks {
                playlist,
                before,
                after,
            } => Change::PlaylistTracks {
                playlist,
                before: after,
                after: before,
            },
            Change::PlaylistName {
                playlist,
                before,
                after,
            } => Change::PlaylistName {
                playlist,
                before: after,
                after: before,
            },
            Change::PlaylistCreated { playlist, criteria } => Change::PlaylistDeleted {
                snapshot: PlaylistSnapshot {
                    playlist,
                    parent_pid: None,
                    is_folder: false,
                    sort_order: None,
                    smart_criteria: criteria,
                    tracks: Vec::new(),
                    is_user_created: None,
                },
            },
            Change::PlaylistDeleted { snapshot } => Change::PlaylistCreated {
                playlist: snapshot.playlist,
                criteria: snapshot.smart_criteria,
            },
            Change::SmartCriteria {
                playlist,
                before,
                after,
            } => Change::SmartCriteria {
                playlist,
                before: after,
                after: before,
            },
            Change::TrackLocation {
                track,
                from,
                to,
                moved,
                ..
            } => Change::TrackLocation {
                track,
                from: Some(to),
                to: from.unwrap_or_default(),
                moved,
                size: None,
                mtime: None,
            },
            Change::PathRemap {
                from,
                to,
                tracks,
                library_root,
            } => Change::PathRemap {
                from: to,
                to: from,
                tracks,
                library_root: library_root.map(|(b, a)| (a, b)),
            },
            c @ (Change::Artwork { .. }
            | Change::MasterTrackField { .. }
            | Change::MasterPlaylist { .. }
            | Change::TrackEvent { .. }) => c,
        }
    }
}

/// 詳細表示の 1 行。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ChangeView {
    pub target: String,
    pub field: String,
    pub before: Value,
    pub after: Value,
}

/// 一覧の 1 行 (Tauri / API の応答)。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivitySummary {
    pub id: i64,
    pub created_at: String,
    pub updated_at: String,
    pub source: String,
    pub kind: String,
    pub summary: String,
    pub item_count: i64,
    pub undo_state: String,
    pub undo_reason: Option<String>,
    pub undone_at: Option<String>,
    pub undo_activity_id: Option<i64>,
    pub undo_of: Option<i64>,
}

impl From<&ActivityRow> for ActivitySummary {
    fn from(r: &ActivityRow) -> Self {
        ActivitySummary {
            id: r.id,
            created_at: r.created_at.clone(),
            updated_at: r.updated_at.clone(),
            source: r.source.clone(),
            kind: r.kind.clone(),
            summary: r.summary.clone(),
            item_count: r.item_count,
            undo_state: r.undo_state.clone(),
            undo_reason: r.undo_reason.clone(),
            undone_at: r.undone_at.clone(),
            undo_activity_id: r.undo_activity_id,
            undo_of: r.undo_of,
        }
    }
}

/// 詳細 (一覧の項目 + 変更内容)。
#[derive(Debug, Clone, Serialize)]
pub struct ActivityDetail {
    #[serde(flatten)]
    pub summary: ActivitySummary,
    pub changes: Vec<ChangeView>,
}

/// 記録したことの通知 (`activity-recorded` イベントの payload)。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Recorded {
    pub id: i64,
    pub summary: String,
    pub undoable: bool,
    pub source: String,
    pub item_count: i64,
    pub kind: String,
    /// 解析結果マップに合成している値 (Key の上書き) を変えた曲。取り消しのときだけ入る。
    /// 画面はこの曲だけ解析結果を引き直す (空なら引き直さない)。
    pub analysis_track_ids: Vec<i64>,
}

fn fmt_time(t: DateTime<Utc>) -> String {
    t.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

fn parse_time(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|t| t.with_timezone(&Utc))
}

fn stars(v: &Value) -> String {
    let r = v.as_i64().unwrap_or(0);
    if r % 20 == 0 {
        format!("★{}", r / 20)
    } else {
        format!("★{:.1}", r as f64 / 20.0)
    }
}

/// 一覧 (新しい順)。
pub fn list(
    db: &Database,
    limit: i64,
    before_id: Option<i64>,
) -> rusqlite::Result<Vec<ActivitySummary>> {
    let limit = limit.clamp(1, 200);
    Ok(db
        .list_activity(limit, before_id)?
        .iter()
        .map(ActivitySummary::from)
        .collect())
}

/// `source` の戻せる最新の記録 (コマンドパレット / Ctrl+Z の「元に戻す」が戻すもの)。
/// 一覧の 1 ページに限らず探す (API・同期の記録が続いても見つかる)。
/// `exclude` の記録は飛ばす (衝突で何も戻せなかった記録。続けて押すとその先を戻す)。
pub fn latest_undoable(
    db: &Database,
    source: Source,
    exclude: &[i64],
) -> rusqlite::Result<Option<ActivitySummary>> {
    Ok(db
        .latest_undoable_activity(source.as_str(), exclude)?
        .as_ref()
        .map(ActivitySummary::from))
}

/// 詳細。
pub fn detail(db: &Database, id: i64) -> rusqlite::Result<Option<ActivityDetail>> {
    let Some(row) = db.get_activity(id)? else {
        return Ok(None);
    };
    let changes: Vec<Change> = serde_json::from_str(&row.payload).unwrap_or_default();
    Ok(Some(ActivityDetail {
        summary: ActivitySummary::from(&row),
        changes: changes.iter().map(Change::view).collect(),
    }))
}

// ===== 記録 =====

/// 1 ユーザー操作ぶんの変更を集める。書き込みはこのメソッド経由で行い、最後に [`Journal::commit`]。
#[derive(Debug)]
pub struct Journal {
    source: Source,
    group: Option<String>,
    kind: Option<&'static str>,
    /// 種類ごとの要約の材料 (例 `タグ「x」を追加`)。プレイリスト操作では要約そのもの。
    hint: Option<String>,
    changes: Vec<Change>,
    not_undoable: Option<&'static str>,
    /// before / after を集めずに記録する操作の対象数 (対象が [`MAX_UNDO_ITEMS`] を超えるとき)。
    /// 曲の行を読まずに済ませ、Undo 不可として件数だけ残す。
    oversize: Option<i64>,
}

impl Journal {
    pub fn new(source: Source, group: Option<String>) -> Self {
        Journal {
            source,
            group: group.filter(|g| !g.trim().is_empty()),
            kind: None,
            hint: None,
            changes: Vec::new(),
            not_undoable: None,
            oversize: None,
        }
    }

    /// 対象が多すぎて before / after を持たない操作として記録する。
    fn mark_oversize(&mut self, count: usize) {
        let count = count as i64;
        self.oversize = Some(self.oversize.map_or(count, |c| c.max(count)));
        self.not_undoable = Some(REASON_TOO_LARGE);
    }

    fn set_kind(&mut self, kind: &'static str, hint: Option<String>) {
        match self.kind {
            None => {
                self.kind = Some(kind);
                self.hint = hint;
            }
            Some(k) if k == kind && self.hint == hint => {}
            Some(_) => {
                // 1 つの Journal で違う種類の操作をした: 曲の変更として汎用の要約にする。
                self.kind = Some("track_edit");
                self.hint = None;
            }
        }
    }

    fn push_track_diff(&mut self, before: &Track, after: &Track) {
        let (Ok(b), Ok(a)) = (serde_json::to_value(before), serde_json::to_value(after)) else {
            return;
        };
        let tref = TrackRef::of(after);
        for field in TRACK_FIELDS {
            let bv = b.get(field).cloned().unwrap_or(Value::Null);
            let av = a.get(field).cloned().unwrap_or(Value::Null);
            if !same_value(field, &bv, &av) {
                self.changes.push(Change::TrackField {
                    track: tref.clone(),
                    field: field.to_string(),
                    before: bv,
                    after: av,
                    album_artist_tag: None,
                });
            }
        }
    }

    /// 1 曲の編集 (`first` 番目からの変更) で、ファイルのアルバムアーティストのタグが付いたか消えたことを残す。
    ///
    /// アルバムアーティストの変更に付け、それが無ければアーティストの変更に付ける (アーティストだけを変えると、
    /// 代用していた値がアーティストと違う値になって書かれる)。どちらも無く、利用者がいまと同じ値に決めて
    /// (`chosen`) タグが付いたときは、値の変わらない変更として足す (これが無いと、付けたタグを取り消せない)。
    /// ほかの項目の編集のついでに、まだファイルに無かった値が書かれただけなら残さない (取り消しても書いたままに
    /// する)。
    fn note_album_artist_tag(
        &mut self,
        first: usize,
        after: &Track,
        tag: AlbumArtistTag,
        chosen: bool,
    ) {
        let position = |name: &str| {
            self.changes
                .iter()
                .skip(first)
                .position(|c| matches!(c, Change::TrackField { field, .. } if field == name))
        };
        let found = position("albumArtist").or_else(|| position("artist"));
        if let Some(i) = found {
            if let Change::TrackField {
                album_artist_tag, ..
            } = &mut self.changes[first + i]
            {
                *album_artist_tag = Some(tag);
            }
        } else if chosen && tag == AlbumArtistTag::Added {
            let value = Value::from(after.album_artist.clone());
            self.changes.push(Change::TrackField {
                track: TrackRef::of(after),
                field: "albumArtist".into(),
                before: value.clone(),
                after: value,
                album_artist_tag: Some(tag),
            });
        }
    }

    /// 1 曲のメタデータ編集 ([`crate::library::edit::apply_checked_edit`])。
    pub fn edit_track(
        &mut self,
        db: &Database,
        track_id: i64,
        edit: &CheckedTrackEdit,
    ) -> Result<Option<TrackEditOutcome>, EditError> {
        let out = crate::library::edit::apply_checked_edit(db, track_id, edit)?;
        if let Some(out) = &out {
            // 変更前の値は編集の側が読んだものを使う。ここで先に読むと、以前の版が読み落とした値の読み直し
            // (`library::tag_recheck`) まで編集として記録され、Undo が読み直す前の値をファイルへ書き戻す。
            let before = &out.before;
            self.set_kind("track_edit", None);
            let first = self.changes.len();
            self.push_track_diff(before, &out.track);
            if let Some(tag) = out.album_artist_tag {
                let chosen = edit.as_edit().album_artist.is_some();
                self.note_album_artist_tag(first, &out.track, tag, chosen);
            }
            // 整理でファイルが動いた: 移動前後のパスと移動後のファイルの指紋を残す。
            if let Some(to) = out
                .track
                .location_path
                .as_deref()
                .filter(|to| Some(*to) != before.location_path.as_deref())
            {
                let (size, mtime) = match file_fingerprint(std::path::Path::new(to)) {
                    Some((size, mtime)) => (Some(size), Some(mtime)),
                    None => (None, None),
                };
                self.changes.push(Change::TrackLocation {
                    track: TrackRef::of(&out.track),
                    from: before.location_path.clone().filter(|p| !p.is_empty()),
                    to: to.to_string(),
                    moved: true,
                    size,
                    mtime,
                });
            }
        }
        Ok(out)
    }

    /// [`Self::edit_track`] の検証込み版 ([`crate::library::edit::apply_track_edit`] と同じ)。
    pub fn apply_track_edit(
        &mut self,
        db: &Database,
        track_id: i64,
        edit: &TrackEdit,
    ) -> Result<Option<TrackEditOutcome>, EditError> {
        let checked = crate::library::edit::check_edit(edit)?;
        self.edit_track(db, track_id, &checked)
    }

    /// rating を付ける (単曲・複数とも。DB のみ)。
    pub fn set_rating(
        &mut self,
        db: &Database,
        track_ids: &[i64],
        rating: i64,
    ) -> rusqlite::Result<()> {
        let rating = crate::rating::clamp_rating(rating);
        let ids = unique_ids(track_ids);
        if ids.len() > MAX_UNDO_ITEMS {
            // 大量の選択 (全曲など) は id だけで処理する経路を保つ: 曲の行を読まずに件数だけ記録する。
            db.set_rating_many(track_ids, rating)?;
            self.set_kind("rating", None);
            self.mark_oversize(ids.len());
            return Ok(());
        }
        let before = db.activity_track_rows(&ids).unwrap_or_default();
        db.set_rating_many(track_ids, rating)?;
        self.set_kind("rating", None);
        let after = Value::from(rating);
        for t in &before {
            let bv = t.rating.map(Value::from).unwrap_or(Value::Null);
            if !same_value("rating", &bv, &after) {
                self.changes.push(Change::TrackField {
                    track: TrackRef::of_row(t),
                    field: "rating".into(),
                    before: bv,
                    after: after.clone(),
                    album_artist_tag: None,
                });
            }
        }
        Ok(())
    }

    /// ジャンルタグの追加・削除 ([`crate::library::genre::edit_genre_tags`])。
    pub fn edit_genre_tags(
        &mut self,
        db: &Database,
        track_ids: &[i64],
        add: &[&str],
        remove: &[&str],
    ) -> Result<GenreTagOutcome, GenreTagError> {
        let out = crate::library::genre::edit_genre_tags(db, track_ids, add, remove)?;
        if out.updated > 0 {
            let quote = |tags: &[&str]| {
                tags.iter()
                    .map(|t| format!("「{}」", t.trim()))
                    .collect::<Vec<_>>()
                    .join("")
            };
            let hint = match (add.is_empty(), remove.is_empty()) {
                (false, true) => format!("ジャンル{}を追加", quote(add)),
                (true, false) => format!("ジャンル{}を削除", quote(remove)),
                _ => "ジャンルを編集".to_string(),
            };
            self.set_kind("genre_tags", Some(hint));
            if unique_ids(track_ids).len() > MAX_UNDO_ITEMS {
                // 大量の選択では曲の行を読まない (件数だけ記録する)。
                self.mark_oversize(out.updated);
                return Ok(out);
            }
            let changed: Vec<i64> = out.changes.iter().map(|c| c.track_id).collect();
            let tracks: std::collections::HashMap<i64, TrackRef> = db
                .activity_track_rows(&changed)
                .unwrap_or_default()
                .iter()
                .map(|t| (t.track_id, TrackRef::of_row(t)))
                .collect();
            for c in &out.changes {
                let Some(track) = tracks.get(&c.track_id) else {
                    continue;
                };
                // 変更前の値は編集の側が読んだものを使う (理由は `edit_track` と同じ)。
                self.changes.push(Change::TrackField {
                    track: track.clone(),
                    field: "genre".into(),
                    before: Value::from(c.before.clone()),
                    after: Value::from(c.after.clone()),
                    album_artist_tag: None,
                });
            }
        }
        Ok(out)
    }

    fn edit_tag(
        &mut self,
        db: &Database,
        track_ids: &[i64],
        tag: &str,
        add: bool,
    ) -> rusqlite::Result<i64> {
        let (ns, val) = parse_tag_str(tag);
        if unique_ids(track_ids).len() > MAX_UNDO_ITEMS {
            // 大量の選択では付いていたかを曲ごとに調べない (件数だけ記録する)。
            let n = if add {
                db.add_tag_to_tracks(track_ids, tag)?
            } else {
                db.remove_tag_from_tracks(track_ids, tag)?
            };
            if n > 0 {
                let name = format_tag(&ns, &val);
                let verb = if add { "追加" } else { "削除" };
                self.set_kind("tags", Some(format!("タグ「{name}」を{verb}")));
                self.mark_oversize(n as usize);
            }
            return Ok(n);
        }
        let had = if val.is_empty() {
            HashSet::new()
        } else {
            db.track_ids_with_tag(track_ids, &ns, &val)
                .unwrap_or_default()
        };
        let n = if add {
            db.add_tag_to_tracks(track_ids, tag)?
        } else {
            db.remove_tag_from_tracks(track_ids, tag)?
        };
        if n > 0 {
            let name = format_tag(&ns, &val);
            let hint = if add {
                format!("タグ「{name}」を追加")
            } else {
                format!("タグ「{name}」を削除")
            };
            self.set_kind("tags", Some(hint));
            let has = db
                .track_ids_with_tag(track_ids, &ns, &val)
                .unwrap_or_default();
            let changed: Vec<i64> = {
                let mut seen = HashSet::new();
                track_ids
                    .iter()
                    .copied()
                    .filter(|id| had.contains(id) != has.contains(id) && seen.insert(*id))
                    .collect()
            };
            for t in db.activity_track_rows(&changed).unwrap_or_default() {
                self.changes.push(Change::TrackTag {
                    track: TrackRef::of_row(&t),
                    tag: name.clone(),
                    before: had.contains(&t.track_id),
                    after: has.contains(&t.track_id),
                });
            }
        }
        Ok(n)
    }

    /// first-class Tag を付ける。実際に付いた曲だけ記録する。
    pub fn add_tag(
        &mut self,
        db: &Database,
        track_ids: &[i64],
        tag: &str,
    ) -> rusqlite::Result<i64> {
        self.edit_tag(db, track_ids, tag, true)
    }

    /// first-class Tag を外す。実際に外れた曲だけ記録する。
    pub fn remove_tag(
        &mut self,
        db: &Database,
        track_ids: &[i64],
        tag: &str,
    ) -> rusqlite::Result<i64> {
        self.edit_tag(db, track_ids, tag, false)
    }

    /// プレイリストの曲目を変える操作 (追加・削除・並べ替え・全置換) を `f` で行い、前後の曲順を記録する。
    pub fn playlist_tracks<T, E>(
        &mut self,
        db: &Database,
        playlist_id: i64,
        f: impl FnOnce() -> Result<T, E>,
    ) -> Result<T, E> {
        let playlist = db.get_playlist(playlist_id).ok().flatten();
        let before = db.get_static_playlist_track_ids(playlist_id).ok();
        let out = f()?;
        if let (Some(p), Some(before)) = (playlist, before) {
            if let Ok(after) = db.get_static_playlist_track_ids(playlist_id) {
                if before != after {
                    let summary = playlist_tracks_summary(&p.name, &before, &after);
                    if before.len().max(after.len()) > MAX_UNDO_ITEMS {
                        // 大きなプレイリストは曲順を保存しない (曲の persistent ID も引かない)。
                        self.set_kind("playlist_tracks", Some(summary));
                        self.mark_oversize(1);
                    } else if let (Ok(before), Ok(after)) =
                        (track_keys(db, &before), track_keys(db, &after))
                    {
                        self.set_kind("playlist_tracks", Some(summary));
                        self.changes.push(Change::PlaylistTracks {
                            playlist: PlaylistRef::of(&p),
                            before,
                            after,
                        });
                    }
                }
            }
        }
        Ok(out)
    }

    /// プレイリスト名を変える。
    pub fn rename_playlist(
        &mut self,
        db: &Database,
        playlist_id: i64,
        name: &str,
    ) -> rusqlite::Result<()> {
        let before = db.get_playlist(playlist_id)?;
        db.rename_playlist(playlist_id, name)?;
        if let Some(p) = before {
            if p.name != name {
                self.set_kind(
                    "playlist_rename",
                    Some(format!("プレイリスト名「{}」→「{}」", p.name, name)),
                );
                self.changes.push(Change::PlaylistName {
                    playlist: PlaylistRef {
                        name: name.to_string(),
                        ..PlaylistRef::of(&p)
                    },
                    before: p.name.clone(),
                    after: name.to_string(),
                });
            }
        }
        Ok(())
    }

    /// 作成したプレイリスト (作成はアダプタが行う)。作成時のスマート条件も残す。
    pub fn created_playlist(&mut self, db: &Database, playlist: &Playlist) {
        let criteria = db.get_smart_criteria(playlist.playlist_id).ok().flatten();
        let what = if playlist.is_folder {
            "フォルダ"
        } else {
            "プレイリスト"
        };
        self.set_kind(
            "playlist_create",
            Some(format!("{what}「{}」を作成", playlist.name)),
        );
        self.changes.push(Change::PlaylistCreated {
            playlist: PlaylistRef::of(playlist),
            criteria,
        });
    }

    /// プレイリストを削除する。`with_contents` はフォルダの中身ごと消すか
    /// ([`Database::delete_playlist_subtree`] / [`Database::delete_playlist`])。
    /// 単体のプレイリストは復元用のスナップショットを残す。フォルダの削除は Undo 不可で記録する。
    pub fn delete_playlist(
        &mut self,
        db: &Database,
        playlist_id: i64,
        with_contents: bool,
    ) -> rusqlite::Result<()> {
        let playlist = db.get_playlist(playlist_id)?;
        let snapshot = match &playlist {
            Some(p) => Some(PlaylistSnapshot {
                playlist: PlaylistRef::of(p),
                parent_pid: p.parent_persistent_id.clone().filter(|s| !s.is_empty()),
                is_folder: p.is_folder,
                sort_order: db.playlist_sort_order(playlist_id)?,
                smart_criteria: db.get_smart_criteria(playlist_id)?,
                tracks: if p.is_folder {
                    Vec::new()
                } else {
                    track_keys(db, &db.get_static_playlist_track_ids(playlist_id)?)?
                },
                is_user_created: Some(p.is_user_created),
            }),
            None => None,
        };
        // 中身ごと消したときの子孫の数 (フォルダ自身を除く)。
        let descendants = if with_contents {
            db.delete_playlist_subtree(playlist_id)?.saturating_sub(1)
        } else {
            db.delete_playlist(playlist_id)?;
            0
        };
        if let Some(s) = snapshot {
            if s.is_folder {
                let hint = if with_contents && descendants > 0 {
                    format!(
                        "フォルダ「{}」を中身 ({descendants} 件) ごと削除",
                        s.playlist.name
                    )
                } else {
                    format!(
                        "フォルダ「{}」を削除（中身は残しています）",
                        s.playlist.name
                    )
                };
                self.set_kind("playlist_folder_delete", Some(hint));
                self.not_undoable = Some(REASON_FOLDER);
            } else {
                self.set_kind(
                    "playlist_delete",
                    Some(format!("プレイリスト「{}」を削除", s.playlist.name)),
                );
                if s.playlist.pid.is_none() {
                    self.not_undoable = Some(REASON_NO_ID);
                }
            }
            self.changes.push(Change::PlaylistDeleted { snapshot: s });
        }
        Ok(())
    }

    /// スマート条件を変える。
    pub fn set_smart_criteria(
        &mut self,
        db: &Database,
        playlist_id: i64,
        criteria: &SmartCriteria,
    ) -> rusqlite::Result<()> {
        let playlist = db.get_playlist(playlist_id)?;
        let before = db.get_smart_criteria(playlist_id)?;
        db.set_smart_criteria(playlist_id, criteria)?;
        if let Some(p) = playlist {
            if before.as_ref() != Some(criteria) {
                self.set_kind(
                    "smart_criteria",
                    Some(format!("「{}」のスマート条件を変更", p.name)),
                );
                self.changes.push(Change::SmartCriteria {
                    playlist: PlaylistRef::of(&p),
                    before,
                    after: Some(criteria.clone()),
                });
            }
        }
        Ok(())
    }

    /// アートワークを設定 / 削除した曲 (書き込みはアダプタが行う)。Undo 不可。
    pub fn artwork_changed(&mut self, db: &Database, track_ids: &[i64], removed: bool) {
        if track_ids.is_empty() {
            return;
        }
        let hint = if removed {
            "アートワークを削除"
        } else {
            "アートワークを設定"
        };
        self.set_kind("artwork", Some(hint.to_string()));
        self.not_undoable = Some(REASON_ARTWORK);
        for t in db.activity_track_rows(track_ids).unwrap_or_default() {
            self.changes.push(Change::Artwork {
                track: TrackRef::of_row(&t),
                removed,
            });
        }
    }

    /// 曲の参照先を別のファイルへ付け替える ([`crate::importer::relocate_track`]。
    /// 「ファイルの場所を指定…」)。ファイルは動かさない。
    pub fn relink_track(
        &mut self,
        db: &Database,
        track_id: i64,
        path: &str,
    ) -> Result<Track, String> {
        let before = db.get_track_by_track_id(track_id).ok().flatten();
        let track = crate::importer::relocate_track(db, track_id, path)?;
        if let Some(before) = before {
            let from = before.location_path.clone().filter(|p| !p.is_empty());
            if from.as_deref() != Some(path) {
                self.set_kind(
                    "track_location",
                    Some(format!(
                        "「{}」のファイルの場所を変更",
                        TrackRef::of(&track).name
                    )),
                );
                if from.is_none() {
                    self.not_undoable = Some(REASON_NO_LOCATION);
                } else if !from
                    .as_deref()
                    .is_some_and(|p| std::path::Path::new(p).is_file())
                {
                    // 切れた参照の付け直し (主な使い方): 元のファイルが無いので戻す先が無い。
                    // 戻せる記録として残すと、Undo は必ず衝突し、Ctrl+Z がそこで止まってしまう。
                    self.not_undoable = Some(REASON_OLD_FILE_MISSING);
                }
                self.changes.push(Change::TrackLocation {
                    track: TrackRef::of(&track),
                    from,
                    to: path.to_string(),
                    moved: false,
                    size: None,
                    mtime: None,
                });
            }
        }
        Ok(track)
    }

    /// パスの一括付け替え ([`crate::library::relocate`]、#88)。`from` の下にある曲の場所を `to` の下へ
    /// 書き換え、1 件として記録する。ファイルは動かさない。何も書き換えなければ記録しない。
    pub fn relocate_paths(
        &mut self,
        db: &Database,
        from: &str,
        to: &str,
    ) -> Result<crate::library::relocate::RelocateReport, crate::library::relocate::RelocateError>
    {
        use crate::library::relocate;
        let plan = relocate::plan(db, from, to, None)?;
        let done = relocate::apply(db, &plan)?;
        let report = plan.report(false, done.len());
        if !done.is_empty() || plan.library_root.is_some() {
            self.set_kind(
                "track_location",
                Some(format!(
                    "{} 曲のファイルの場所を付け替え ({} → {})",
                    done.len(),
                    report.from,
                    report.to
                )),
            );
            self.changes.push(Change::PathRemap {
                from: report.from.clone(),
                to: report.to.clone(),
                tracks: done,
                library_root: plan.library_root.map(|r| (r.from, r.to)),
            });
        }
        Ok(report)
    }

    /// 曲をライブラリから削除する ([`crate::library::delete::remove_tracks`])。記録のみ (Undo 不可)。
    pub fn remove_tracks(
        &mut self,
        db: &Database,
        track_ids: &[i64],
        delete_files: bool,
    ) -> Result<crate::library::delete::RemovedTracks, crate::library::delete::DeleteError> {
        // 5000 曲を超える削除は曲の行を読まない (件数だけ記録する。他の大きな操作と同じ)。
        let oversize = unique_ids(track_ids).len() > MAX_UNDO_ITEMS;
        let before = if oversize {
            Vec::new()
        } else {
            db.get_tracks_by_ids(track_ids).unwrap_or_default()
        };
        let removed = crate::library::delete::remove_tracks(db, track_ids, delete_files)?;
        let gone: HashSet<i64> = removed.track_ids.iter().copied().collect();
        let (event, reason) = if delete_files {
            ("deleted", REASON_FILES_DELETED)
        } else {
            ("removed", REASON_ROWS_REMOVED)
        };
        let n = gone.len();
        if oversize {
            self.mark_oversize(n);
        } else {
            self.record_events(before.iter().filter(|t| gone.contains(&t.track_id)), event);
        }
        let hint = if delete_files {
            format!("{n} 曲をファイルごと削除")
        } else {
            format!("{n} 曲をライブラリから削除")
        };
        self.set_kind("track_delete", Some(hint));
        self.not_undoable = Some(reason);
        Ok(removed)
    }

    fn record_events<'a>(&mut self, tracks: impl Iterator<Item = &'a Track>, event: &str) {
        let mut seen = HashSet::new();
        for t in tracks {
            if seen.insert(t.track_id) {
                self.changes.push(Change::TrackEvent {
                    track: TrackRef::of(t),
                    event: event.to_string(),
                });
            }
        }
    }

    /// 母艦へ曲を送った (`sync::push_tracks`)。記録のみ。
    pub fn pushed_tracks(&mut self, db: &Database, persistent_ids: &[String]) {
        let tracks = db
            .get_tracks_by_persistent_ids(persistent_ids)
            .unwrap_or_default();
        self.record_events(tracks.iter(), "pushed");
        self.set_kind(
            "sync_push",
            Some(format!("母艦へ送信: {} 曲", tracks.len())),
        );
        self.not_undoable = Some(REASON_SENT);
    }

    /// 母艦へ解析結果を送った (`sync::push_analyses`)。記録のみ。
    pub fn pushed_analyses(&mut self, db: &Database, persistent_ids: &[String]) {
        let tracks = db
            .get_tracks_by_persistent_ids(persistent_ids)
            .unwrap_or_default();
        self.record_events(tracks.iter(), "analysisPushed");
        self.set_kind(
            "sync_push_analysis",
            Some(format!("母艦へ解析を送信: {} 曲", tracks.len())),
        );
        self.not_undoable = Some(REASON_SENT);
    }

    /// 同期した曲を退避した (`sync::evict`。ファイルとライブラリの行を消す)。`tracks` は消えた曲。記録のみ。
    pub fn evicted(&mut self, tracks: &[Track], freed_bytes: u64) {
        self.record_events(tracks.iter(), "evicted");
        self.set_kind(
            "sync_evict",
            Some(format!(
                "{} 曲 / {} を退避",
                tracks.len(),
                format_bytes(freed_bytes)
            )),
        );
        self.not_undoable = Some(REASON_FILES_DELETED);
    }

    /// writeback で母艦へ送った曲の項目 (`(field, 送る前の母艦の値, 送った値)`)。
    pub fn master_track_fields(&mut self, track: &Track, fields: &[(String, Value, Value)]) {
        let tref = TrackRef::of(track);
        for (field, before, after) in fields {
            self.changes.push(Change::MasterTrackField {
                track: tref.clone(),
                field: field.clone(),
                before: before.clone(),
                after: after.clone(),
            });
        }
    }

    /// writeback で母艦へ送ったプレイリスト操作。
    pub fn master_playlist(
        &mut self,
        name: &str,
        pid: &str,
        op: &str,
        before: Value,
        after: Value,
    ) {
        self.changes.push(Change::MasterPlaylist {
            name: name.to_string(),
            pid: pid.to_string(),
            op: op.to_string(),
            before,
            after,
        });
    }

    /// writeback で母艦の値を手元へ取り込んだ曲 (取り込み前後の行)。ローカルの変更なので Undo できる。
    pub fn pulled_track(&mut self, before: &Track, after: &Track) {
        self.push_track_diff(before, after);
    }

    /// writeback の記録を締める (種類と要約を決める)。手元へ取り込んだ項目が無ければ Undo 不可。
    pub fn finish_writeback(&mut self) {
        let tracks: HashSet<i64> = self
            .changes
            .iter()
            .filter_map(|c| c.track_ref().map(|t| t.id))
            .collect();
        let playlists = self
            .changes
            .iter()
            .filter(|c| matches!(c, Change::MasterPlaylist { .. }))
            .count();
        let mut hint = format!("母艦へ書き戻し: {} 曲", tracks.len());
        if playlists > 0 {
            hint.push_str(&format!("、プレイリスト {playlists} 件"));
        }
        self.kind = Some("sync_writeback");
        self.hint = Some(hint);
        if !self
            .changes
            .iter()
            .any(|c| matches!(c, Change::TrackField { .. }))
        {
            self.not_undoable = Some(REASON_SENT);
        }
    }

    /// 記録する。何も変わっていなければ記録しない (`None`)。記録の失敗は操作の失敗にしない:
    /// エラーをログに残し、id 0 の「記録できなかった」通知を返す (フロントは成功のトーストだけ出す)。
    pub fn commit(self, db: &Database) -> Option<Recorded> {
        self.commit_at(db, Utc::now())
    }

    pub(crate) fn commit_at(self, db: &Database, now: DateTime<Utc>) -> Option<Recorded> {
        if self.changes.is_empty() && self.oversize.is_none() {
            return None;
        }
        // 書き込みに失敗したとき用の通知 (変更の内容から要約だけ作る)。
        let fallback = {
            let kind = self.kind.unwrap_or("track_edit");
            let item_count = self.item_count();
            Recorded {
                id: 0,
                summary: summarize(kind, self.hint.as_deref(), &self.changes, item_count),
                undoable: false,
                source: self.source.as_str().to_string(),
                item_count,
                kind: kind.to_string(),
                analysis_track_ids: Vec::new(),
            }
        };
        match self.try_commit(db, now) {
            Ok(r) => r,
            Err(e) => {
                let msg = format!("activity: failed to record: {e}");
                crate::elog!("{msg}");
                crate::logging::write_line("error", &msg);
                Some(fallback)
            }
        }
    }

    /// 対象の数 (曲・プレイリスト)。
    fn item_count(&self) -> i64 {
        let targets = count_targets(&self.changes);
        (targets.len() as i64).max(self.oversize.unwrap_or(0))
    }

    /// 記録する。合流先の読み取りから書き込みまでを 1 つの書き込みトランザクション (BEGIN IMMEDIATE)
    /// で行い、同時に走る Undo ([`undo_at`]) と互いに割り込まないようにする。
    fn try_commit(self, db: &Database, now: DateTime<Utc>) -> rusqlite::Result<Option<Recorded>> {
        let tx = db.nested_txn(true)?;
        let at = fmt_time(now);
        let source = self.source.as_str();
        let kind = self.kind.unwrap_or("track_edit");
        let oversize = self.oversize.unwrap_or(0);

        // group 合流先を探す。取り消し済みの行には合流しない (group はそこで閉じ、新しい記録になる)。
        if let Some(group) = &self.group {
            if let Some(row) = db.latest_activity_in_group(group, source)? {
                let fresh = parse_time(&row.updated_at)
                    .is_some_and(|t| now - t <= Duration::seconds(GROUP_WINDOW_SECS));
                if fresh && row.undo_state != "undone" {
                    let mut changes: Vec<Change> =
                        serde_json::from_str(&row.payload).unwrap_or_default();
                    let prev_too_large = row.undo_reason.as_deref() == Some(REASON_TOO_LARGE);
                    merge_changes(&mut changes, self.changes);
                    // 種類が違う操作の合流: 曲だけなら汎用の「N 曲を更新」、プレイリストを含むなら
                    // 先の記録の種類・要約を保つ (例: 作成 + 曲の追加は「作成」)。
                    let (merged_kind, merged_hint, keep_summary) = if row.kind == kind {
                        (kind, self.hint.clone(), None)
                    } else if changes.iter().all(Change::is_track) {
                        ("track_edit", None, None)
                    } else {
                        (static_kind(&row.kind), None, Some(row.summary.clone()))
                    };
                    let prev_reason = if row.undo_state == "unavailable" && !prev_too_large {
                        row.undo_reason.clone()
                    } else {
                        None
                    };
                    let reason = prev_reason.or(self.not_undoable.map(str::to_string));
                    // 既に巨大で payload を捨てた行には、これまでの変更が残っていない。
                    // 件数は記録済みの値を下回らないようにする (最後のコマンドの件数で上書きしない)。
                    let min_items = if prev_too_large {
                        row.item_count.max(oversize)
                    } else {
                        oversize
                    };
                    let mut entry = Entry::build(
                        merged_kind,
                        merged_hint,
                        changes,
                        reason,
                        prev_too_large || self.oversize.is_some(),
                        min_items,
                    );
                    if let Some(summary) = keep_summary {
                        entry.summary = summary;
                    }
                    let merged = db.update_merged_activity(
                        row.id,
                        &NewActivity {
                            at: &at,
                            source,
                            kind: entry.kind,
                            summary: &entry.summary,
                            item_count: entry.item_count,
                            group_key: Some(group),
                            undo_state: entry.undo_state(),
                            undo_reason: entry.reason.as_deref(),
                            payload: &entry.payload,
                            undo_of: None,
                        },
                    )?;
                    if merged {
                        tx.commit()?;
                        return Ok(Some(entry.recorded(row.id, source)));
                    }
                    // 同じトランザクション内なので起きないはずだが、取り消し済みなら合流しない。
                    return Ok(None);
                }
            }
        }

        let entry = Entry::build(
            kind,
            self.hint.clone(),
            self.changes,
            self.not_undoable.map(str::to_string),
            self.oversize.is_some(),
            oversize,
        );
        let id = db.insert_activity(&NewActivity {
            at: &at,
            source,
            kind: entry.kind,
            summary: &entry.summary,
            item_count: entry.item_count,
            group_key: self.group.as_deref(),
            undo_state: entry.undo_state(),
            undo_reason: entry.reason.as_deref(),
            payload: &entry.payload,
            undo_of: None,
        })?;
        prune(db, source, now)?;
        tx.commit()?;
        Ok(Some(entry.recorded(id, source)))
    }
}

/// 件数に数える対象のキーの集合。
fn count_targets(changes: &[Change]) -> HashSet<String> {
    let mut out = HashSet::new();
    for c in changes {
        c.target_keys(&mut out);
    }
    out
}

/// DB に入っている kind を `&'static str` に戻す (知らない値は track_edit)。
fn static_kind(kind: &str) -> &'static str {
    const KINDS: [&str; 18] = [
        "track_edit",
        "rating",
        "genre_tags",
        "tags",
        "playlist_tracks",
        "playlist_rename",
        "playlist_create",
        "playlist_delete",
        "playlist_folder_delete",
        "smart_criteria",
        "artwork",
        "undo",
        "track_location",
        "track_delete",
        "sync_writeback",
        "sync_push",
        "sync_push_analysis",
        "sync_evict",
    ];
    KINDS
        .iter()
        .copied()
        .find(|k| *k == kind)
        .unwrap_or("track_edit")
}

/// 書き込む直前の 1 件。
struct Entry {
    kind: &'static str,
    summary: String,
    item_count: i64,
    reason: Option<String>,
    payload: String,
}

impl Entry {
    fn build(
        kind: &'static str,
        hint: Option<String>,
        changes: Vec<Change>,
        reason: Option<String>,
        force_too_large: bool,
        min_items: i64,
    ) -> Entry {
        let targets = count_targets(&changes);
        let item_count = (targets.len() as i64).max(min_items);
        let kind = if kind == "track_edit"
            && changes
                .iter()
                .all(|c| matches!(c, Change::TrackField { field, .. } if field == "rating"))
        {
            "rating"
        } else {
            kind
        };
        let summary = summarize(kind, hint.as_deref(), &changes, item_count);
        let weight: usize = changes.iter().map(Change::weight).sum();
        let too_large = force_too_large || weight > MAX_UNDO_ITEMS;
        let (reason, payload) = if too_large {
            (Some(REASON_TOO_LARGE.to_string()), "[]".to_string())
        } else {
            (
                reason,
                serde_json::to_string(&changes).unwrap_or_else(|_| "[]".into()),
            )
        };
        Entry {
            kind,
            summary,
            item_count,
            reason,
            payload,
        }
    }

    fn undo_state(&self) -> &'static str {
        if self.reason.is_some() {
            "unavailable"
        } else {
            "available"
        }
    }

    fn recorded(&self, id: i64, source: &str) -> Recorded {
        Recorded {
            id,
            summary: self.summary.clone(),
            undoable: self.reason.is_none(),
            source: source.to_string(),
            item_count: self.item_count,
            kind: self.kind.to_string(),
            analysis_track_ids: Vec::new(),
        }
    }
}

/// 合流: 同じ曲・同じ項目は最初の before (と、最初に変わったタグの有無) を保って after を更新する。それ以外は足す。
fn merge_changes(into: &mut Vec<Change>, new: Vec<Change>) {
    for c in new {
        let slot = into.iter_mut().find(|e| match (&**e, &c) {
            (
                Change::TrackField {
                    track: a,
                    field: fa,
                    ..
                },
                Change::TrackField {
                    track: b,
                    field: fb,
                    ..
                },
            ) => a.id == b.id && fa == fb,
            (
                Change::TrackTag {
                    track: a, tag: ta, ..
                },
                Change::TrackTag {
                    track: b, tag: tb, ..
                },
            ) => a.id == b.id && ta == tb,
            (
                Change::PlaylistTracks { playlist: a, .. },
                Change::PlaylistTracks { playlist: b, .. },
            ) => a.id == b.id,
            (Change::TrackLocation { track: a, .. }, Change::TrackLocation { track: b, .. }) => {
                a.id == b.id
            }
            _ => false,
        });
        match (slot, c) {
            (
                Some(Change::TrackField {
                    track,
                    after,
                    album_artist_tag,
                    ..
                }),
                Change::TrackField {
                    track: t,
                    after: a,
                    album_artist_tag: tag,
                    ..
                },
            ) => {
                *track = t;
                *after = a;
                *album_artist_tag = album_artist_tag.or(tag);
            }
            (
                Some(Change::TrackTag { track, after, .. }),
                Change::TrackTag {
                    track: t, after: a, ..
                },
            ) => {
                *track = t;
                *after = a;
            }
            (
                Some(Change::PlaylistTracks { after, .. }),
                Change::PlaylistTracks { after: a, .. },
            ) => {
                *after = a;
            }
            (
                Some(Change::TrackLocation {
                    track,
                    to,
                    moved,
                    size,
                    mtime,
                    ..
                }),
                Change::TrackLocation {
                    track: t,
                    to: nt,
                    moved: nm,
                    size: ns,
                    mtime: nmt,
                    ..
                },
            ) => {
                *track = t;
                *to = nt;
                *moved = *moved || nm;
                *size = ns;
                *mtime = nmt;
            }
            (_, c) => into.push(c),
        }
    }
    // 移動して元の場所に戻った (A → B → A) なら記録から外す。
    into.retain(|c| !matches!(c, Change::TrackLocation { from, to, .. } if from.as_deref() == Some(to.as_str())));
}

use crate::db::activity::file_fingerprint;

/// 容量の表示 (1.2 GB / 340 MB)。
fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    if v < 1024.0 {
        return format!("{bytes} B");
    }
    let mut unit = "B";
    for u in UNITS {
        v /= 1024.0;
        unit = u;
        if v < 1024.0 {
            break;
        }
    }
    format!("{v:.1} {unit}")
}

fn summarize(kind: &str, hint: Option<&str>, changes: &[Change], item_count: i64) -> String {
    let first_track = changes
        .iter()
        .find_map(|c| c.track_ref().map(|t| t.name.as_str()));
    let subject = match (item_count, first_track) {
        (1, Some(name)) => format!("「{name}」"),
        _ => format!("{item_count} 曲"),
    };
    match kind {
        "rating" => {
            let afters: HashSet<String> = changes
                .iter()
                .filter_map(|c| match c {
                    Change::TrackField { after, .. } => Some(stars(after)),
                    _ => None,
                })
                .collect();
            if afters.len() == 1 {
                let to = afters.into_iter().next().unwrap_or_default();
                if item_count == 1 {
                    if let Some(Change::TrackField { before, .. }) = changes.first() {
                        return format!("{subject}の評価 {} → {to}", stars(before));
                    }
                }
                format!("{subject}の評価を {to} に")
            } else {
                format!("{subject}の評価を変更")
            }
        }
        "track_location" | "track_delete" | "sync_writeback" | "sync_push"
        | "sync_push_analysis" | "sync_evict" => hint
            .map(str::to_string)
            .unwrap_or_else(|| format!("{item_count} 件を更新")),
        "genre_tags" | "tags" | "artwork" => match hint {
            Some(h) => format!("{subject}: {h}"),
            None => format!("{subject}を更新"),
        },
        "track_edit" => {
            if item_count == 1 {
                format!("{subject}を編集")
            } else {
                format!("{subject}を更新")
            }
        }
        _ => match hint {
            Some(h)
                if changes.len() <= 1
                    || changes.iter().all(|c| !c.is_track()) && item_count <= 1 =>
            {
                h.to_string()
            }
            Some(h) => format!("{h} ほか"),
            None => format!("{item_count} 件を更新"),
        },
    }
}

fn playlist_tracks_summary(name: &str, before: &[i64], after: &[i64]) -> String {
    let mut b = before.to_vec();
    let mut a = after.to_vec();
    b.sort_unstable();
    a.sort_unstable();
    if after.len() > before.len() && after.starts_with(before) {
        format!("「{name}」に {} 曲を追加", after.len() - before.len())
    } else if after.len() < before.len() && is_subsequence(after, before) {
        format!("「{name}」から {} 曲を削除", before.len() - after.len())
    } else if a == b {
        format!("「{name}」を並べ替え")
    } else {
        format!("「{name}」の曲を置き換え")
    }
}

fn is_subsequence(small: &[i64], big: &[i64]) -> bool {
    let mut it = big.iter();
    small.iter().all(|x| it.any(|y| y == x))
}

/// 保持上限で刈る (件数の上限は出所ごと)。
fn prune(db: &Database, source: &str, now: DateTime<Utc>) -> rusqlite::Result<()> {
    let cutoff = fmt_time(now - Duration::days(MAX_AGE_DAYS));
    db.prune_activity(source, MAX_ENTRIES, &cutoff)?;
    Ok(())
}

/// 値が同じか。空 (null と "") は同じとみなす。rating は null と 0 を同じとみなす。
fn same_value(field: &str, a: &Value, b: &Value) -> bool {
    let empty = |v: &Value| match v {
        Value::Null => true,
        Value::String(s) => s.is_empty(),
        Value::Number(n) => field == "rating" && n.as_i64() == Some(0),
        _ => false,
    };
    if empty(a) && empty(b) {
        return true;
    }
    a == b
}

// ===== Undo =====

/// Undo できなかった理由 (何も書き換えていない)。
#[derive(Debug)]
pub enum UndoError {
    NotFound,
    AlreadyUndone,
    NotUndoable(String),
    Db(String),
}

impl fmt::Display for UndoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            UndoError::NotFound => f.write_str("履歴が見つかりません"),
            UndoError::AlreadyUndone => f.write_str("既に取り消し済みです"),
            UndoError::NotUndoable(r) => write!(f, "戻せません: {r}"),
            UndoError::Db(e) => f.write_str(e),
        }
    }
}

impl std::error::Error for UndoError {}

impl From<rusqlite::Error> for UndoError {
    fn from(e: rusqlite::Error) -> Self {
        UndoError::Db(e.to_string())
    }
}

impl From<EditError> for UndoError {
    fn from(e: EditError) -> Self {
        UndoError::Db(e.to_string())
    }
}

/// 衝突した 1 項目。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Conflict {
    pub target: String,
    pub field: String,
    /// 記録時の変更後の値。
    pub expected: Value,
    /// 現在の値 (対象が無ければ null)。
    pub current: Value,
    /// `changed` (その後に変わった) / `missing` (対象が無い) / `occupied` (戻す先のパスに別のファイルがある) /
    /// `modified` (移動後のファイルが変わった) / `sent` (母艦へ送信済みで戻さない)。
    pub reason: &'static str,
}

/// Undo の結果。
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum UndoOutcome {
    /// 戻した。`activity` は新しく記録した取り消しの履歴。
    Undone {
        activity: ActivitySummary,
        reverted: usize,
        skipped: usize,
        /// Key の上書きを戻した曲 (解析結果マップを引き直す対象)。記録通知用で、応答には出さない。
        #[serde(skip)]
        analysis_track_ids: Vec<i64>,
    },
    /// 衝突があり何もしなかった。`revertable` は衝突しない項目の数 (partial で戻せる数)。
    Conflict {
        conflicts: Vec<Conflict>,
        revertable: usize,
    },
}

fn resolve_track(db: &Database, r: &TrackRef) -> rusqlite::Result<Option<Track>> {
    match &r.pid {
        Some(pid) => Ok(db
            .get_tracks_by_persistent_ids(std::slice::from_ref(pid))?
            .into_iter()
            .next()),
        None => db.get_track_by_track_id(r.id),
    }
}

fn resolve_playlist(db: &Database, r: &PlaylistRef) -> rusqlite::Result<Option<Playlist>> {
    match &r.pid {
        Some(pid) => db.get_playlist_by_persistent_id(pid),
        None => db.get_playlist(r.id),
    }
}

fn track_field(track: &Track, field: &str) -> Value {
    serde_json::to_value(track)
        .ok()
        .and_then(|v| v.get(field).cloned())
        .unwrap_or(Value::Null)
}

/// 1 項目を戻せるか確かめる。戻せないなら衝突を返す。
///
/// `all` は同じ記録の全項目。作成したプレイリストに同じ記録の中で曲を入れていた場合
/// (作成 + 追加の合流)、その曲目のままなら空とみなして消せる。
fn check(db: &Database, change: &Change, all: &[Change]) -> rusqlite::Result<Option<Conflict>> {
    let conflict = |target: &str, field: &str, expected: Value, current: Value, reason| {
        Some(Conflict {
            target: target.to_string(),
            field: field.to_string(),
            expected,
            current,
            reason,
        })
    };
    Ok(match change {
        Change::TrackField {
            track,
            field,
            after,
            ..
        } => match resolve_track(db, track)? {
            None => conflict(&track.name, field, after.clone(), Value::Null, "missing"),
            Some(t) => {
                let current = track_field(&t, field);
                if same_value(field, &current, after) {
                    None
                } else {
                    conflict(&track.name, field, after.clone(), current, "changed")
                }
            }
        },
        Change::TrackTag {
            track, tag, after, ..
        } => {
            let target = format!("{} · {}", track.name, tag);
            match resolve_track(db, track)? {
                None => conflict(&target, "tag", (*after).into(), Value::Null, "missing"),
                Some(t) => {
                    let (ns, val) = parse_tag_str(tag);
                    let has = db
                        .track_ids_with_tag(&[t.track_id], &ns, &val)?
                        .contains(&t.track_id);
                    if has == *after {
                        None
                    } else {
                        conflict(&target, "tag", (*after).into(), has.into(), "changed")
                    }
                }
            }
        }
        Change::PlaylistTracks {
            playlist,
            before,
            after,
        } => match resolve_playlist(db, playlist)? {
            None => conflict(
                &playlist.name,
                "playlistTracks",
                after.len().into(),
                Value::Null,
                "missing",
            ),
            Some(p) => {
                let current = track_keys(db, &db.get_static_playlist_track_ids(p.playlist_id)?)?;
                if !same_order(&current, after) {
                    conflict(
                        &playlist.name,
                        "playlistTracks",
                        after.len().into(),
                        current.len().into(),
                        "changed",
                    )
                } else if resolve_keys(db, before)?.is_err() {
                    conflict(
                        &playlist.name,
                        "playlistTracks",
                        before.len().into(),
                        Value::Null,
                        "missing",
                    )
                } else {
                    None
                }
            }
        },
        Change::PlaylistName {
            playlist, after, ..
        } => match resolve_playlist(db, playlist)? {
            None => conflict(
                &playlist.name,
                "playlistName",
                after.clone().into(),
                Value::Null,
                "missing",
            ),
            Some(p) if &p.name != after => conflict(
                &playlist.name,
                "playlistName",
                after.clone().into(),
                p.name.into(),
                "changed",
            ),
            Some(_) => None,
        },
        Change::PlaylistCreated { playlist, criteria } => match resolve_playlist(db, playlist)? {
            None => conflict(
                &playlist.name,
                "playlistCreated",
                playlist.name.clone().into(),
                Value::Null,
                "missing",
            ),
            Some(p) => {
                let current = track_keys(db, &db.get_static_playlist_track_ids(p.playlist_id)?)?;
                let count = current.len();
                let expected: Vec<TrackKey> = all
                    .iter()
                    .find_map(|c| match c {
                        Change::PlaylistTracks {
                            playlist: q, after, ..
                        } if q.id == playlist.id => Some(after.clone()),
                        _ => None,
                    })
                    .unwrap_or_default();
                let has_children = match &p.persistent_id {
                    Some(pid) if !pid.is_empty() => db.playlist_has_children(pid)?,
                    _ => false,
                };
                // 作成後のスマート条件: 同じ記録の中で変えていればその後の値、無ければ作成時の値。
                let expected_criteria = all
                    .iter()
                    .rev()
                    .find_map(|c| match c {
                        Change::SmartCriteria {
                            playlist: q, after, ..
                        } if q.id == playlist.id => Some(after.clone()),
                        _ => None,
                    })
                    .unwrap_or_else(|| criteria.clone());
                let expected_name = all
                    .iter()
                    .rev()
                    .find_map(|c| match c {
                        Change::PlaylistName {
                            playlist: q, after, ..
                        } if q.id == playlist.id => Some(after.clone()),
                        _ => None,
                    })
                    .unwrap_or_else(|| playlist.name.clone());
                let rules = |c: &Option<SmartCriteria>| -> Value {
                    c.as_ref()
                        .map(|c| Value::from(c.rules.len() + c.groups.len()))
                        .unwrap_or(Value::Null)
                };
                let current_criteria = db.get_smart_criteria(p.playlist_id)?;
                if !same_order(&current, &expected) || has_children {
                    // 空でなくなった (曲や子が入った) ので消さない。
                    conflict(
                        &playlist.name,
                        "playlistTracks",
                        0.into(),
                        count.into(),
                        "changed",
                    )
                } else if current_criteria != expected_criteria {
                    // 作成後にスマート条件を変えていたら消さない (消すと条件ごと戻せなくなる)。
                    conflict(
                        &playlist.name,
                        "smartCriteria",
                        rules(&expected_criteria),
                        rules(&current_criteria),
                        "changed",
                    )
                } else if p.name != expected_name {
                    conflict(
                        &playlist.name,
                        "playlistName",
                        expected_name.into(),
                        p.name.into(),
                        "changed",
                    )
                } else {
                    None
                }
            }
        },
        Change::PlaylistDeleted { snapshot } => {
            let name = &snapshot.playlist.name;
            let Some(pid) = &snapshot.playlist.pid else {
                return Ok(conflict(
                    name,
                    "playlistDeleted",
                    Value::Null,
                    Value::Null,
                    "missing",
                ));
            };
            if let Some(existing) = db.get_playlist_by_persistent_id(pid)? {
                conflict(
                    name,
                    "playlistDeleted",
                    Value::Null,
                    existing.name.into(),
                    "changed",
                )
            } else if let Some(parent) = snapshot.parent_pid.as_ref().filter(|parent| {
                db.get_playlist_by_persistent_id(parent)
                    .ok()
                    .flatten()
                    .is_none()
            }) {
                conflict(
                    name,
                    "parent",
                    parent.clone().into(),
                    Value::Null,
                    "missing",
                )
            } else if resolve_keys(db, &snapshot.tracks)?.is_err() {
                conflict(
                    name,
                    "playlistTracks",
                    snapshot.tracks.len().into(),
                    Value::Null,
                    "missing",
                )
            } else {
                None
            }
        }
        Change::SmartCriteria {
            playlist, after, ..
        } => {
            let rules = |c: &Option<SmartCriteria>| -> Value {
                c.as_ref()
                    .map(|c| Value::from(c.rules.len() + c.groups.len()))
                    .unwrap_or(Value::Null)
            };
            match resolve_playlist(db, playlist)? {
                None => conflict(
                    &playlist.name,
                    "smartCriteria",
                    rules(after),
                    Value::Null,
                    "missing",
                ),
                Some(p) => {
                    let current = db.get_smart_criteria(p.playlist_id)?;
                    if &current != after {
                        conflict(
                            &playlist.name,
                            "smartCriteria",
                            rules(after),
                            rules(&current),
                            "changed",
                        )
                    } else {
                        None
                    }
                }
            }
        }
        Change::Artwork { track, .. } => {
            conflict(&track.name, "artwork", Value::Null, Value::Null, "missing")
        }
        Change::TrackLocation {
            track,
            from,
            to,
            moved,
            size,
            mtime,
        } => {
            let expected = Value::from(to.clone());
            match resolve_track(db, track)? {
                None => conflict(&track.name, "location", expected, Value::Null, "missing"),
                Some(t) if t.location_path.as_deref() != Some(to.as_str()) => conflict(
                    &track.name,
                    "location",
                    expected,
                    t.location_path.map(Value::from).unwrap_or(Value::Null),
                    "changed",
                ),
                Some(t) => {
                    let from_path = from.as_deref().map(std::path::Path::new);
                    let from_value = from.clone().map(Value::from).unwrap_or(Value::Null);
                    if *moved {
                        let to_path = std::path::Path::new(to);
                        match file_fingerprint(to_path) {
                            None => {
                                conflict(&track.name, "location", expected, Value::Null, "missing")
                            }
                            // 記録時から変わっていても、最後に書いたのがアプリ自身 (後の編集のタグの
                            // 書き戻し・同じ記録のジャンル変更・取り消しの書き戻し) なら変更扱いにしない。
                            Some(fp)
                                if (Some(fp.0), Some(fp.1)) != (*size, *mtime)
                                    && db.app_file_write(t.track_id, to)? != Some(fp) =>
                            {
                                conflict(
                                    &track.name,
                                    "location",
                                    expected.clone(),
                                    expected,
                                    "modified",
                                )
                            }
                            Some(_) => match from_path {
                                None => conflict(
                                    &track.name,
                                    "location",
                                    expected,
                                    Value::Null,
                                    "missing",
                                ),
                                // 元の場所が使われている (別のファイルが置かれた)。大文字小文字だけの
                                // 違いで同じファイルを指す (大文字小文字を区別しないファイルシステム) なら空いている。
                                Some(p) if p.exists() && !same_file(p, to_path) => conflict(
                                    &track.name,
                                    "location",
                                    from_value.clone(),
                                    from_value,
                                    "occupied",
                                ),
                                Some(_) => None,
                            },
                        }
                    } else {
                        // 参照先の付け替え: 元のファイルが今もあるときだけ戻す。
                        match from_path {
                            Some(p) if p.is_file() => None,
                            _ => conflict(
                                &track.name,
                                "location",
                                from_value,
                                Value::Null,
                                "missing",
                            ),
                        }
                    }
                }
            }
        }
        Change::PathRemap {
            from,
            to,
            tracks,
            library_root,
        } => {
            // 今も付け替え先の下にある曲 (と、書き換えたままの整理先フォルダ) が 1 つでもあれば戻せる。
            let ids: HashSet<i64> = tracks.iter().copied().collect();
            let revertable = match crate::library::relocate::plan(db, to, from, Some(&ids)) {
                Ok(p) => p.moves.len(),
                Err(crate::library::relocate::RelocateError::Db(e)) => return Err(e),
                Err(_) => 0,
            };
            let root_back = library_root.as_ref().is_some_and(|(_, after)| {
                db.get_state("library_root").ok().flatten().as_deref() == Some(after.as_str())
            });
            if revertable == 0 && !root_back {
                conflict(
                    &format!("{} 曲", tracks.len()),
                    "location",
                    Value::from(to.clone()),
                    Value::Null,
                    "changed",
                )
            } else {
                None
            }
        }
        Change::MasterTrackField {
            track,
            field,
            after,
            ..
        } => conflict(
            &track.name,
            &format!("master:{field}"),
            after.clone(),
            Value::Null,
            "sent",
        ),
        Change::MasterPlaylist {
            name, op, after, ..
        } => conflict(
            name,
            &format!("master:{op}"),
            after.clone(),
            Value::Null,
            "sent",
        ),
        Change::TrackEvent { track, event } => {
            conflict(&track.name, event, Value::Null, Value::Null, "missing")
        }
    })
}

/// `a` と `b` が同じファイルを指すか (大文字小文字だけ違うパス on 大文字小文字を区別しない
/// ファイルシステム、ハードリンク)。どちらかが読めなければ false。
fn same_file(a: &std::path::Path, b: &std::path::Path) -> bool {
    #[cfg(test)]
    if let Some(f) = tests::SAME_FILE.with(|c| c.get()) {
        return f(a, b);
    }
    same_file::is_same_file(a, b).unwrap_or(false)
}

/// 移動したファイルを元のパスへ戻す。`to` が既に (別のファイルとして) あれば何もせず Err。
/// `to` が `from` と同じファイル (大文字小文字だけの違い) なら、一時的な名前を経由して付け直す。
/// rename できない (別ボリューム) ときはコピーしてから元を消す。
fn move_file_back(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
    if to.exists() {
        if !same_file(from, to) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                format!("{} already exists", to.display()),
            ));
        }
        let tmp = temp_sibling(from);
        std::fs::rename(from, &tmp)?;
        if let Err(e) = std::fs::rename(&tmp, to) {
            let _ = std::fs::rename(&tmp, from);
            return Err(e);
        }
        // ハードリンク同士の rename は何もしないので、一時的な名前が残っていたら消す (同じファイルの別名)。
        if tmp.exists() && same_file(&tmp, to) {
            std::fs::remove_file(&tmp)?;
        }
        return Ok(());
    }
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir)?;
    }
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    std::fs::copy(from, to)?;
    if let Err(e) = std::fs::remove_file(from) {
        // コピーは済んでいる。元が消せなくても戻した側を正とする。
        crate::elog!(
            "activity: failed to remove {} after copy: {e}",
            from.display()
        );
    }
    Ok(())
}

/// `path` と同じフォルダの、使われていない一時的な名前。
fn temp_sibling(path: &std::path::Path) -> std::path::PathBuf {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let dir = path.parent().unwrap_or_else(|| std::path::Path::new(""));
    (0u32..)
        .map(|i| {
            dir.join(format!(
                ".{name}.crateforge-undo-{}-{i}",
                std::process::id()
            ))
        })
        .find(|p| !p.exists())
        .unwrap_or_else(|| dir.join(format!(".{name}.crateforge-undo")))
}

/// DB の取り消しに合わせて、[`revert`] が元のパスへ戻したファイルを移動先へ戻す (逆順)。
/// 失敗はログに残す (DB は記録時の移動先を指したまま)。
fn undo_moved_files(moved: &[(String, String)]) {
    for (to, from) in moved.iter().rev() {
        if let Err(e) = move_file_back(std::path::Path::new(from), std::path::Path::new(to)) {
            let msg =
                format!("activity undo: failed to restore {from} -> {to} after rollback: {e}");
            crate::elog!("{msg}");
            crate::logging::write_line("error", &msg);
        }
    }
}

/// 戻す値から TrackEdit を作る。
fn edit_from_values(fields: &BTreeMap<String, Value>) -> Option<TrackEdit> {
    let mut obj = serde_json::Map::new();
    for (field, v) in fields {
        let v = match (field.as_str(), v) {
            (f, Value::Null) if STRING_FIELDS.contains(&f) => Value::String(String::new()),
            ("rating", Value::Null) => Value::from(0),
            ("compilation" | "disabled", Value::Null) => Value::Bool(false),
            _ => v.clone(),
        };
        obj.insert(field.clone(), v);
    }
    serde_json::from_value(Value::Object(obj)).ok()
}

/// DB を戻したあと (トランザクションの確定後) に行うファイルのタグの書き戻し。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TagWriteBack {
    /// genre だけ ([`crate::library::genre::write_genre_tag`]。記録時のジャンルタグ操作と同じ)。
    Genre(i64),
    /// 全項目 ([`write_back_tags`]。記録時の曲の編集と同じ)。戻した読み (#156) が空ならタグからも消し、
    /// アルバムアーティストはタグの有無も戻す。
    All(i64, Touched),
}

/// ファイルのタグに書く項目 (rating・disabled・再生回数はタグに書かない)。
const TAG_FIELDS: [&str; 19] = [
    "name",
    "artist",
    "albumArtist",
    "composer",
    "album",
    "genre",
    "comments",
    "sortName",
    "sortArtist",
    "sortAlbum",
    "sortAlbumArtist",
    "year",
    "bpm",
    "trackNumber",
    "trackCount",
    "discNumber",
    "discCount",
    "compilation",
    "keyCamelotUser",
];

/// 戻した結果: 確定後に書き戻すタグと、Key の上書きを戻した曲。
struct Reverted {
    writes: Vec<TagWriteBack>,
    analysis_track_ids: Vec<i64>,
}

/// 戻す (検査済みの項目だけ)。DB を書き換え、ファイルのタグの書き戻しは返す
/// (呼び出し側がトランザクションを確定してから行う)。
///
/// 記録した操作の逆になるように戻す: ジャンルだけの変更はジャンルのタグだけ、rating だけなら DB だけ。
/// 整理をやり直してファイルを動かすことはしない。ファイルを動かすのは、記録した移動
/// (`TrackLocation { moved: true }`) を元のパスへ戻すときだけ。
///
/// 記録した移動を元のパスへ戻したファイルは `moved_files` に (今の場所, 元の場所) で足す。DB 側が失敗して
/// トランザクションを取り消すとき、呼び出し側はこれを逆順に戻す ([`undo_moved_files`])。
fn revert(
    db: &Database,
    changes: &[&Change],
    moved_files: &mut Vec<(String, String)>,
) -> Result<Reverted, UndoError> {
    // 曲の項目は曲ごとにまとめて 1 回で戻す。
    let mut per_track: BTreeMap<i64, BTreeMap<String, Value>> = BTreeMap::new();
    let mut album_artist_tags: BTreeMap<i64, AlbumArtistTag> = BTreeMap::new();
    // 場所はメタデータより先に戻す (タグは戻した先のファイルへ書く)。
    for c in changes {
        if let Change::TrackLocation {
            track,
            from: Some(from),
            to,
            moved,
            ..
        } = c
        {
            let Some(t) = resolve_track(db, track)? else {
                continue;
            };
            if *moved {
                move_file_back(std::path::Path::new(to), std::path::Path::new(from))
                    .map_err(|e| UndoError::Db(format!("ファイルを戻せませんでした: {e}")))?;
                moved_files.push((to.clone(), from.clone()));
                let url = crate::itunes_xml::writer::path_to_file_url(from);
                db.set_track_location(t.track_id, from, &url)?;
            } else {
                crate::importer::relocate_track(db, t.track_id, from).map_err(UndoError::Db)?;
            }
        }
    }
    for c in changes {
        match c {
            Change::TrackField {
                track,
                field,
                before,
                album_artist_tag,
                ..
            } => {
                if let Some(t) = resolve_track(db, track)? {
                    if let Some(tag) = album_artist_tag {
                        album_artist_tags.entry(t.track_id).or_insert(*tag);
                    }
                    per_track
                        .entry(t.track_id)
                        .or_default()
                        .insert(field.clone(), before.clone());
                }
            }
            Change::TrackTag {
                track, tag, before, ..
            } => {
                if let Some(t) = resolve_track(db, track)? {
                    if *before {
                        db.add_tag_to_tracks(&[t.track_id], tag)?;
                    } else {
                        db.remove_tag_from_tracks(&[t.track_id], tag)?;
                    }
                }
            }
            Change::PlaylistTracks {
                playlist, before, ..
            } => {
                if let Some(p) = resolve_playlist(db, playlist)? {
                    // persistent ID → いまの track_id (check で全曲あると確かめ済み)。
                    let ids = resolve_keys(db, before)?
                        .map_err(|n| UndoError::Db(format!("{n} tracks not found")))?;
                    crate::library::playlists::replace_tracks(db, p.playlist_id, &ids)
                        .map_err(|e| UndoError::Db(e.to_string()))?;
                }
            }
            Change::PlaylistName {
                playlist, before, ..
            } => {
                if let Some(p) = resolve_playlist(db, playlist)? {
                    db.rename_playlist(p.playlist_id, before)?;
                }
            }
            Change::PlaylistCreated { playlist, .. } => {
                if let Some(p) = resolve_playlist(db, playlist)? {
                    db.delete_playlist(p.playlist_id)?;
                }
            }
            Change::PlaylistDeleted { snapshot } => {
                let Some(pid) = &snapshot.playlist.pid else {
                    continue;
                };
                let ids = resolve_keys(db, &snapshot.tracks)?
                    .map_err(|n| UndoError::Db(format!("{n} tracks not found")))?;
                let (p, _) = db.create_playlist_with_persistent_id(
                    &snapshot.playlist.name,
                    snapshot.parent_pid.as_deref(),
                    snapshot.is_folder,
                    pid,
                )?;
                if let Some(order) = snapshot.sort_order {
                    db.set_playlist_sort_order(p.playlist_id, order)?;
                }
                if let Some(c) = &snapshot.smart_criteria {
                    db.set_smart_criteria(p.playlist_id, c)?;
                }
                if let Some(user_created) = snapshot.is_user_created {
                    db.set_playlist_user_created(p.playlist_id, user_created)?;
                }
                db.overwrite_playlist_tracks(p.playlist_id, &ids)?;
            }
            Change::SmartCriteria {
                playlist, before, ..
            } => {
                if let Some(p) = resolve_playlist(db, playlist)? {
                    match before {
                        Some(c) => db.set_smart_criteria(p.playlist_id, c)?,
                        None => db.clear_smart_criteria(p.playlist_id)?,
                    }
                }
            }
            Change::PathRemap {
                from,
                to,
                tracks,
                library_root,
            } => {
                // 今も付け替え先の下にある曲だけを戻す (その後で別の場所へ移した曲・戻す先を別の曲が
                // 使っている曲はそのまま)。
                let ids: HashSet<i64> = tracks.iter().copied().collect();
                let plan = crate::library::relocate::plan(db, to, from, Some(&ids))
                    .map_err(|e| UndoError::Db(e.to_string()))?;
                crate::library::relocate::apply(db, &plan)
                    .map_err(|e| UndoError::Db(e.to_string()))?;
                if let Some((before, after)) = library_root {
                    if db.get_state("library_root")?.as_deref() == Some(after.as_str()) {
                        db.set_state("library_root", before)?;
                    }
                }
            }
            Change::Artwork { .. }
            | Change::TrackLocation { .. }
            | Change::MasterTrackField { .. }
            | Change::MasterPlaylist { .. }
            | Change::TrackEvent { .. } => {}
        }
    }
    let mut writes = Vec::new();
    let mut analysis_track_ids = Vec::new();
    for (track_id, fields) in per_track {
        if fields.contains_key("keyCamelotUser") {
            analysis_track_ids.push(track_id);
        }
        if fields.len() == 1 {
            if let Some(v) = fields.get("rating") {
                // rating だけなら記録時と同じ DB のみの経路 (ファイルのタグには書かない)。
                db.set_rating(track_id, v.as_i64().unwrap_or(0))?;
                continue;
            }
        }
        let Some(edit) = edit_from_values(&fields) else {
            return Err(UndoError::Db("invalid recorded values".into()));
        };
        db.update_track(track_id, &crate::library::edit::check_edit(&edit)?)?;
        if fields.keys().all(|f| f == "genre") {
            writes.push(TagWriteBack::Genre(track_id));
        } else if fields.keys().any(|f| TAG_FIELDS.contains(&f.as_str())) {
            let touched = Touched {
                sort: SortTouched::of_fields(fields.keys().map(String::as_str)),
                album_artist: match album_artist_tags.get(&track_id) {
                    Some(AlbumArtistTag::Added) => AlbumArtistTouched::Unset,
                    Some(AlbumArtistTag::Removed) => AlbumArtistTouched::Set,
                    None => AlbumArtistTouched::No,
                },
            };
            writes.push(TagWriteBack::All(track_id, touched));
        }
    }
    Ok(Reverted {
        writes,
        analysis_track_ids,
    })
}

/// 戻した曲のファイルのタグを書き戻す (ベストエフォート。失敗はログに残すだけで、DB は戻したまま)。
fn write_back(db: &Database, writes: &[TagWriteBack]) {
    for w in writes {
        let failed = match *w {
            TagWriteBack::Genre(id) => {
                let genre = db
                    .get_track_by_track_id(id)
                    .ok()
                    .flatten()
                    .and_then(|t| t.genre);
                crate::library::genre::write_genre_tag(db, id, genre.as_deref())
            }
            TagWriteBack::All(id, touched) => {
                // 更新前の版で記録した編集を戻すときも、読み落とした値でファイルを上書きしないように。
                crate::library::tag_recheck::settle(db, id);
                match db.get_track_by_track_id(id).ok().flatten() {
                    Some(t) => write_back_tags(db, &t, touched).failed,
                    None => false,
                }
            }
        };
        if failed {
            crate::logging::write_line(
                "warn",
                &format!("activity undo: tag write-back failed ({w:?})"),
            );
        }
    }
}

/// 記録 `id` を取り消す。現在値が記録時の「変更後」と食い違う項目があれば、既定では何もせず
/// [`UndoOutcome::Conflict`]。`partial` なら食い違わない項目だけ戻す (戻せる項目が無ければ Conflict)。
/// 戻したら取り消しの記録 (kind = `undo`) を新しく作り、元の記録を `undone` にする。
///
/// DB 側 (記録の読み取り・衝突の確認・戻す・取り消しの記録・元の記録を `undone` に) は
/// 1 つの書き込みトランザクション (BEGIN IMMEDIATE) で行う。途中で失敗したら何も変わらない。
/// ファイルのタグはトランザクションにできないので、**確定した後で** 書き戻す
/// (失敗しても DB は戻したまま。通常の編集のタグ書き戻しと同じ扱い)。
pub fn undo(
    db: &Database,
    id: i64,
    partial: bool,
    source: Source,
) -> Result<UndoOutcome, UndoError> {
    undo_at(db, id, partial, source, Utc::now())
}

pub(crate) fn undo_at(
    db: &Database,
    id: i64,
    partial: bool,
    source: Source,
    now: DateTime<Utc>,
) -> Result<UndoOutcome, UndoError> {
    let tx = db.nested_txn(true)?;
    let row = db.get_activity(id)?.ok_or(UndoError::NotFound)?;
    match row.undo_state.as_str() {
        "available" => {}
        "undone" => return Err(UndoError::AlreadyUndone),
        _ => {
            return Err(UndoError::NotUndoable(
                row.undo_reason
                    .clone()
                    .unwrap_or_else(|| "戻せない操作です".into()),
            ))
        }
    }
    let changes: Vec<Change> = serde_json::from_str(&row.payload)
        .map_err(|e| UndoError::Db(format!("broken activity payload: {e}")))?;

    // 同じ記録で作成したプレイリストの曲目の変更は、プレイリストの削除で一緒に戻る。
    let created: HashSet<i64> = changes
        .iter()
        .filter_map(|c| match c {
            Change::PlaylistCreated { playlist, .. } => Some(playlist.id),
            _ => None,
        })
        .collect();
    let mut checked: Vec<(&Change, Option<Conflict>)> = Vec::new();
    for c in &changes {
        if let Change::PlaylistTracks { playlist, .. } = c {
            if created.contains(&playlist.id) {
                continue;
            }
        }
        checked.push((c, check(db, c, &changes)?));
    }
    // ファイルの場所を変えた曲は、その曲の変更がどれか衝突したらファイルを動かさない (メタデータが
    // 一部残ったまま元の場所へ戻って、整理の規則とファイルの位置が食い違うのを避ける)。
    // 衝突しないメタデータは「衝突しない分だけ戻す」で戻す (DB とタグだけ。ファイルは今の場所のまま)。
    let located: HashSet<i64> = changes
        .iter()
        .filter_map(|c| match c {
            Change::TrackLocation { track, .. } => Some(track.id),
            _ => None,
        })
        .collect();
    let blocked: HashSet<i64> = checked
        .iter()
        .filter(|(_, conflict)| conflict.is_some())
        .filter_map(|(c, _)| c.track_ref().map(|t| t.id))
        .filter(|id| located.contains(id))
        .collect();
    let mut ok: Vec<&Change> = Vec::new();
    let mut conflicts: Vec<Conflict> = Vec::new();
    for (c, conflict) in checked {
        match conflict {
            Some(conflict) => conflicts.push(conflict),
            None if matches!(c, Change::TrackLocation { track, .. } if blocked.contains(&track.id)) =>
                {}
            None => ok.push(c),
        }
    }
    if ok.is_empty() || (!conflicts.is_empty() && !partial) {
        return Ok(UndoOutcome::Conflict {
            conflicts,
            revertable: ok.len(),
        });
    }

    // DB 側は tx の中。途中で失敗したら tx は取り消され、元のパスへ戻したファイルも戻す
    // (ファイルの移動はトランザクションにできないので、DB の取り消しと揃えて補償する)。
    let mut moved: Vec<(String, String)> = Vec::new();
    let result = (|| -> Result<(Reverted, ActivitySummary), UndoError> {
        let reverted = revert(db, &ok, &mut moved)?;

        let inverse: Vec<Change> = ok.iter().map(|c| c.inverse()).collect();
        let item_count = count_targets(&inverse).len() as i64;
        let at = fmt_time(now);
        let summary = format!("取り消し: {}", row.summary);
        let payload = serde_json::to_string(&inverse).unwrap_or_else(|_| "[]".into());
        let undo_id = db.insert_activity(&NewActivity {
            at: &at,
            source: source.as_str(),
            kind: "undo",
            summary: &summary,
            item_count,
            group_key: None,
            undo_state: "unavailable",
            undo_reason: Some(REASON_UNDO),
            payload: &payload,
            undo_of: Some(id),
        })?;
        if !db.mark_activity_undone(id, undo_id, &at)? {
            // 同じトランザクションの中で確かめているので起きないはずだが、起きたら何も確定させない。
            return Err(UndoError::AlreadyUndone);
        }
        prune(db, source.as_str(), now)?;
        let activity = db
            .get_activity(undo_id)?
            .map(|r| ActivitySummary::from(&r))
            .ok_or(UndoError::NotFound)?;
        tx.commit()?;
        Ok((reverted, activity))
    })();
    let (reverted, activity) = match result {
        Ok(v) => v,
        Err(e) => {
            undo_moved_files(&moved);
            return Err(e);
        }
    };
    write_back(db, &reverted.writes);
    Ok(UndoOutcome::Undone {
        activity,
        reverted: ok.len(),
        skipped: conflicts.len(),
        analysis_track_ids: reverted.analysis_track_ids,
    })
}

/// [`undo`] の結果を記録通知の形にする (Undo 自体の記録は Undo 不可)。
/// `analysis_track_ids` は [`UndoOutcome::Undone`] のもの (Key の上書きを戻した曲)。
pub fn recorded_of(summary: &ActivitySummary, analysis_track_ids: &[i64]) -> Recorded {
    Recorded {
        id: summary.id,
        summary: summary.summary.clone(),
        undoable: summary.undo_state == "available",
        source: summary.source.clone(),
        item_count: summary.item_count,
        kind: summary.kind.clone(),
        analysis_track_ids: analysis_track_ids.to_vec(),
    }
}

#[cfg(test)]
#[path = "activity_tests.rs"]
mod tests;

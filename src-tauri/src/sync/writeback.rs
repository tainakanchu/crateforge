//! federation slave 側の WRITE-BACK 計画・適用。

use std::collections::{HashMap, HashSet};

use chrono::DateTime;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use super::{MasterClient, SyncError, SyncFailure, SyncProgress, LOOKUP_CHUNK};
use crate::db::sync::{
    SyncSelectionRecord, SyncSource, SyncedPlaylistSnapshot, SyncedTrackSnapshot,
};
use crate::db::Database;
use crate::library::activity::Journal;
use crate::models::{Playlist, Track};

/// 三者マージで母艦と手元を突き合わせるユーザー編集項目 (Track の camelCase 名)。
/// 解析値 (BPM / Key / Energy の解析結果) は含めない。解析値は `/api/analysis/lookup` と
/// push の解析送信で別に運び、Key の手動上書き (`keyCamelotUser`) はここで運ぶ (#195)。
/// ファイルから読んだ Key (`keyCamelotFile`) も利用者の編集ではないので含めない。母艦の値を写すだけ
/// ([`Database::copy_file_key_from_peer`])。
pub(crate) const WRITEBACK_FIELDS: [&str; 16] = [
    "rating",
    "name",
    "artist",
    "albumArtist",
    "composer",
    "album",
    "genre",
    "comments",
    "year",
    "bpm",
    "trackNumber",
    "trackCount",
    "discNumber",
    "discCount",
    "compilation",
    KEY_OVERRIDE_FIELD,
];

/// Key の手動上書き (`tracks.key_camelot_user`)。`null` は「上書きなし (ファイルのキーか解析値を使う)」。
/// v0.13.0 (#172) より前の母艦はキー自体を送らないので、そのときは三者マージから外す ([`merge_fields`])。
pub(crate) const KEY_OVERRIDE_FIELD: &str = "keyCamelotUser";

/// この母艦と三者マージする項目。母艦が `keyCamelotUser` を運ばない (旧版) ときはそれを除く
/// ([`MasterClient::carries_key_override`])。欠落を「解除」と読んで手元の上書きを消さず、
/// 届かない値を毎回送り直さないため。
pub(crate) fn merge_fields(carries_key_override: bool) -> impl Iterator<Item = &'static str> {
    WRITEBACK_FIELDS
        .into_iter()
        .filter(move |field| carries_key_override || *field != KEY_OVERRIDE_FIELD)
}

const STRING_FIELDS: [&str; 7] = [
    "name",
    "artist",
    "albumArtist",
    "composer",
    "album",
    "genre",
    "comments",
];

/// 1 フィールドの三者比較結果。UI 向け plan はこの結果を push/pull/conflict に分ける。
#[derive(Debug, Clone, PartialEq)]
pub enum FieldDiff {
    Unchanged,
    /// push 対象。`previous` は母艦上で上書きされる現在値（= base と同じ）。
    LocalOnly {
        value: Value,
        previous: Value,
    },
    /// pull 対象。`previous` は手元で上書きされる現在値（= base と同じ）。
    MasterOnly {
        value: Value,
        previous: Value,
    },
    BothSame,
    Conflict {
        local: Value,
        master: Value,
        /// `None` は date_modified から新旧を判定できなかったことを表す。
        local_newer: Option<bool>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FieldUpdate {
    pub field: String,
    pub value: Value,
    /// 上書きされる直前の値。push なら母艦の現在値、pull なら手元の現在値。UI の old→new 表示用。
    pub previous: Value,
}

/// 同じ曲への PATCH / local pull は fields をまとめて 1 回にする。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackChange {
    pub persistent_id: String,
    pub track_name: Option<String>,
    pub fields: Vec<FieldUpdate>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WritebackConflict {
    pub persistent_id: String,
    pub track_name: Option<String>,
    pub field: String,
    pub local: Value,
    pub master: Value,
    /// 既定で手元の値を選ぶか。新旧を判定できないときも手元へ倒す。
    pub local_newer: bool,
    /// date_modified で新旧を実際に比較できたか。false なら UI は新旧を示さない。
    pub newer_known: bool,
}

/// 適用しないが確認画面で知らせる、母艦から消えた曲のローカル変更。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkippedTrackChange {
    pub persistent_id: String,
    pub track_name: Option<String>,
    pub reason: String,
}

/// UI 確認画面でそのまま列挙できる playlist 操作。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all_fields = "camelCase")]
pub enum PlaylistOp {
    #[serde(rename = "create")]
    Create {
        local_playlist_id: i64,
        persistent_id: String,
        name: String,
        track_persistent_ids: Vec<String>,
    },
    #[serde(rename = "rename")]
    Rename {
        persistent_id: String,
        master_playlist_id: i64,
        from: String,
        to: String,
    },
    #[serde(rename = "replaceTracks")]
    ReplaceTracks {
        persistent_id: String,
        master_playlist_id: i64,
        name: String,
        track_persistent_ids: Vec<String>,
        master_track_persistent_ids: Vec<String>,
        overwrites_master_ordering: bool,
    },
    #[serde(rename = "skippedDelete")]
    SkippedDelete {
        persistent_id: String,
        name: String,
        reason: String,
    },
    /// 手元と母艦が別々に変更されたため push しない通知。適用時は何もしない。
    #[serde(rename = "skippedConflict")]
    SkippedConflict {
        persistent_id: String,
        name: String,
        reason: String,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WritebackPlan {
    pub plan_id: String,
    pub track_changes: Vec<TrackChange>,
    pub conflicts: Vec<WritebackConflict>,
    pub playlist_ops: Vec<PlaylistOp>,
    pub pulls: Vec<TrackChange>,
    /// 母艦に無いなどの理由で反映されない曲。summary の failures にも計上する。
    pub skipped_tracks: Vec<SkippedTrackChange>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ResolutionChoice {
    Local,
    Master,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConflictResolution {
    pub persistent_id: String,
    pub field: String,
    pub choose: ResolutionChoice,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WritebackSummary {
    /// PATCH に成功した曲数。
    pub pushed: usize,
    /// local pull-down に成功した曲数。
    pub pulled: usize,
    /// 成功した playlist 操作数（skippedDelete は含めない）。
    pub playlist_ops: usize,
    pub failures: Vec<SyncFailure>,
}

#[derive(Debug)]
struct LocalInput {
    tracks: Vec<SyncedTrackSnapshot>,
    playlists: Vec<SyncedPlaylistSnapshot>,
    selections: Vec<SyncSelectionRecord>,
}

#[derive(Debug)]
struct RemoteInput {
    tracks: HashMap<String, Track>,
    playlists: HashMap<String, (Playlist, Vec<String>)>,
    /// 母艦が `keyCamelotUser` を運ぶか ([`MasterClient::carries_key_override`])。
    carries_key_override: bool,
}

#[derive(Debug, Deserialize)]
struct PatchTrackResponse {
    track: Track,
}

impl MasterClient {
    async fn writeback_tracks(&self, persistent_ids: &[String]) -> Result<Vec<Track>, SyncError> {
        let mut tracks = Vec::new();
        for chunk in persistent_ids.chunks(LOOKUP_CHUNK) {
            let response = Self::checked(
                // effectiveBpm=false: base との比較はタグ値で行う (解析 BPM を親の変更と誤認しない)。
                self.request(
                    reqwest::Method::POST,
                    "/api/tracks/lookup?effectiveBpm=false",
                )
                .json(&json!({ "persistentIds": chunk }))
                .send()
                .await,
            )
            .await?;
            let page = response
                .json::<Vec<Value>>()
                .await
                .map_err(|error| SyncError::InvalidResponse(error.to_string()))?;
            tracks.append(&mut self.decode_tracks(page)?);
        }
        Ok(tracks)
    }

    async fn writeback_patch_track(
        &self,
        track_id: i64,
        fields: &[FieldUpdate],
    ) -> Result<Track, SyncError> {
        let mut body = Map::new();
        for update in fields {
            // TrackEdit の String は JSON null を「未指定」と解釈するため、NULL の push は空文字にする。
            let value = if STRING_FIELDS.contains(&update.field.as_str()) && update.value.is_null()
            {
                Value::String(String::new())
            } else {
                update.value.clone()
            };
            body.insert(update.field.clone(), value);
        }
        let response = Self::checked(
            // effectiveBpm=false: 応答の track は base として保存するのでタグ値で受け取る。
            self.request(
                reqwest::Method::PATCH,
                &format!("/api/tracks/{track_id}?effectiveBpm=false"),
            )
            .json(&body)
            .send()
            .await,
        )
        .await?;
        response
            .json::<PatchTrackResponse>()
            .await
            .map(|body| body.track)
            .map_err(|error| SyncError::InvalidResponse(error.to_string()))
    }

    async fn writeback_create_playlist(
        &self,
        name: &str,
        persistent_id: &str,
    ) -> Result<Playlist, SyncError> {
        let response = Self::checked(
            self.request(reqwest::Method::POST, "/api/playlists")
                .json(&json!({
                    "name": name,
                    "persistentId": persistent_id,
                    "parentPersistentId": null,
                    "isFolder": false,
                }))
                .send()
                .await,
        )
        .await?;
        response
            .json::<Playlist>()
            .await
            .map_err(|error| SyncError::InvalidResponse(error.to_string()))
    }

    async fn writeback_rename_playlist(
        &self,
        playlist_id: i64,
        name: &str,
    ) -> Result<(), SyncError> {
        Self::checked(
            self.request(
                reqwest::Method::PATCH,
                &format!("/api/playlists/{playlist_id}"),
            )
            .json(&json!({ "name": name }))
            .send()
            .await,
        )
        .await?;
        Ok(())
    }

    async fn writeback_replace_playlist(
        &self,
        playlist_id: i64,
        track_ids: &[i64],
    ) -> Result<(), SyncError> {
        Self::checked(
            self.request(
                reqwest::Method::PUT,
                &format!("/api/playlists/{playlist_id}/tracks"),
            )
            .json(&json!({ "trackIds": track_ids }))
            .send()
            .await,
        )
        .await?;
        Ok(())
    }

    async fn writeback_delete_playlist(&self, playlist_id: i64) -> Result<(), SyncError> {
        Self::checked(
            self.request(
                reqwest::Method::DELETE,
                &format!("/api/playlists/{playlist_id}"),
            )
            .send()
            .await,
        )
        .await?;
        Ok(())
    }

    /// 作成直後の空プレイリストへ曲順を書き込む。空でなければ他者が触ったとみなす。
    async fn fill_created_playlist(
        &self,
        playlist_id: i64,
        track_ids: &[i64],
    ) -> Result<(), SyncError> {
        let current = self
            .playlist_tracks(playlist_id)
            .await?
            .into_iter()
            .filter_map(|track| track.persistent_id)
            .collect::<Vec<_>>();
        verify_playlist_membership(&current, &[])?;
        // GET と PUT の間にはミリ秒単位の競合が残る。将来は ETag 付き conditional PUT で塞ぐ。
        self.writeback_replace_playlist(playlist_id, track_ids)
            .await
    }
}

fn collect_local(db: &Database, source_id: i64) -> Result<LocalInput, SyncError> {
    Ok(LocalInput {
        tracks: db.list_synced_track_snapshots(source_id)?,
        playlists: db.list_synced_playlist_snapshots(source_id)?,
        selections: db.list_sync_selection_records(source_id)?,
    })
}

async fn collect_remote(
    client: &MasterClient,
    local: &LocalInput,
) -> Result<RemoteInput, SyncError> {
    let persistent_ids = local
        .tracks
        .iter()
        .map(|row| row.persistent_id.clone())
        .collect::<Vec<_>>();
    let tracks = client
        .writeback_tracks(&persistent_ids)
        .await?
        .into_iter()
        .filter_map(|track| track.persistent_id.clone().map(|pid| (pid, track)))
        .collect::<HashMap<_, _>>();

    let wanted_playlist_pids = local
        .playlists
        .iter()
        .filter_map(|row| row.playlist.persistent_id.clone())
        .chain(
            local
                .selections
                .iter()
                .map(|selection| selection.remote_pid.clone()),
        )
        .collect::<HashSet<_>>();
    let mut playlists = HashMap::new();
    for playlist in client.playlists().await? {
        let Some(pid) = playlist.persistent_id.clone() else {
            continue;
        };
        if !wanted_playlist_pids.contains(&pid) {
            continue;
        }
        let membership = client
            .playlist_tracks(playlist.playlist_id)
            .await?
            .into_iter()
            .filter_map(|track| track.persistent_id)
            .collect();
        playlists.insert(pid, (playlist, membership));
    }
    Ok(RemoteInput {
        tracks,
        playlists,
        carries_key_override: client.carries_key_override(),
    })
}

/// 1 フィールドを base/local/master の三者で分類する純粋関数。
pub fn classify_field(
    field: &str,
    base: Value,
    local: Value,
    master: Value,
    local_date_modified: Option<&str>,
    master_date_modified: Option<&str>,
) -> FieldDiff {
    let local_changed = !field_values_equal(field, &local, &base);
    let master_changed = !field_values_equal(field, &master, &base);
    match (local_changed, master_changed) {
        (false, false) => FieldDiff::Unchanged,
        (true, false) => FieldDiff::LocalOnly {
            value: local,
            previous: master,
        },
        (false, true) => FieldDiff::MasterOnly {
            value: master,
            previous: local,
        },
        (true, true) if field_values_equal(field, &local, &master) => FieldDiff::BothSame,
        (true, true) => FieldDiff::Conflict {
            local,
            master,
            local_newer: is_local_newer(local_date_modified, master_date_modified),
        },
    }
}

fn field_values_equal(field: &str, left: &Value, right: &Value) -> bool {
    if STRING_FIELDS.contains(&field) || field == KEY_OVERRIDE_FIELD {
        let blank = |value: &Value| value.is_null() || value.as_str() == Some("");
        (blank(left) && blank(right)) || left == right
    } else {
        left == right
    }
}

/// 両側の date_modified を時刻として比較できたときだけ新旧を返す。
/// 文字列比較は時計として意味を持たないため、解釈できない組み合わせは判定不能にする。
/// rating は `set_rating` が date_modified を進めないので、両側変更は基本的に判定不能になる。
fn is_local_newer(local: Option<&str>, master: Option<&str>) -> Option<bool> {
    let local = DateTime::parse_from_rfc3339(local?).ok()?;
    let master = DateTime::parse_from_rfc3339(master?).ok()?;
    (local != master).then_some(local > master)
}

pub(crate) fn track_json(track: &Track) -> Result<Value, SyncError> {
    serde_json::to_value(track).map_err(|error| SyncError::InvalidResponse(error.to_string()))
}

pub(crate) fn field_value(track: &Value, field: &str) -> Value {
    track.get(field).cloned().unwrap_or(Value::Null)
}

/// eviction 用の軽量判定。母艦へ送る値または競合になり得るローカル差分があれば dirty。
pub(crate) fn has_local_changes(base_meta: &str, local: &Track) -> Result<bool, SyncError> {
    let base: Value = serde_json::from_str(base_meta)
        .map_err(|error| SyncError::InvalidResponse(format!("invalid base_meta: {error}")))?;
    let local = track_json(local)?;
    Ok(WRITEBACK_FIELDS.iter().any(|field| {
        !field_values_equal(
            field,
            &field_value(&base, field),
            &field_value(&local, field),
        )
    }))
}

fn overlay_updated_fields(base: &mut Value, updated: &Value, fields: &[FieldUpdate]) {
    let Some(base) = base.as_object_mut() else {
        return;
    };
    for field in fields {
        base.insert(field.field.clone(), field_value(updated, &field.field));
    }
}

fn verify_playlist_membership(current: &[String], planned: &[String]) -> Result<(), SyncError> {
    if current == planned {
        Ok(())
    } else {
        Err(SyncError::PlaylistChangedDuringWriteback)
    }
}

/// プレイリストの名前・曲順の三者比較結果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PlaylistChange {
    /// push も通知も要らない。母艦だけの変更は follow 再同期が取り込む。
    Untouched,
    /// 手元だけが変わったので母艦へ反映する。
    Push,
    /// 両側が別々に変わった。母艦を黙って潰さず通知だけする。
    Conflict,
}

/// `base` が無い旧データは基準を復元できないため、従来どおり手元を正として push する。
fn classify_playlist_change<T>(base: Option<&T>, local: &T, master: &T) -> PlaylistChange
where
    T: PartialEq + ?Sized,
{
    if local == master {
        return PlaylistChange::Untouched;
    }
    match base {
        None => PlaylistChange::Push,
        Some(base) if local == base => PlaylistChange::Untouched,
        Some(base) if master == base => PlaylistChange::Push,
        Some(_) => PlaylistChange::Conflict,
    }
}

fn compute_plan(local: &LocalInput, remote: &RemoteInput) -> Result<WritebackPlan, SyncError> {
    let mut plan = WritebackPlan::default();
    for row in &local.tracks {
        let Some(master) = remote.tracks.get(&row.persistent_id) else {
            // 母艦から消えた曲。ローカル編集を黙って捨てず、反映されないことを知らせる。
            if has_local_changes(&row.base_meta, &row.local)? {
                plan.skipped_tracks.push(SkippedTrackChange {
                    persistent_id: row.persistent_id.clone(),
                    track_name: row.local.name.clone(),
                    reason: "母艦に存在しないため反映されません".to_string(),
                });
            }
            continue;
        };
        let base: Value = serde_json::from_str(&row.base_meta)
            .map_err(|error| SyncError::InvalidResponse(format!("invalid base_meta: {error}")))?;
        let local_json = track_json(&row.local)?;
        let master_json = track_json(master)?;
        let mut pushes = Vec::new();
        let mut pulls = Vec::new();
        for field in merge_fields(remote.carries_key_override) {
            match classify_field(
                field,
                field_value(&base, field),
                field_value(&local_json, field),
                field_value(&master_json, field),
                row.local.date_modified.as_deref(),
                master.date_modified.as_deref(),
            ) {
                FieldDiff::Unchanged | FieldDiff::BothSame => {}
                FieldDiff::LocalOnly { value, previous } => pushes.push(FieldUpdate {
                    field: field.to_string(),
                    value,
                    previous,
                }),
                FieldDiff::MasterOnly { value, previous } => pulls.push(FieldUpdate {
                    field: field.to_string(),
                    value,
                    previous,
                }),
                FieldDiff::Conflict {
                    local,
                    master,
                    local_newer,
                } => plan.conflicts.push(WritebackConflict {
                    persistent_id: row.persistent_id.clone(),
                    track_name: row.local.name.clone(),
                    field: field.to_string(),
                    local,
                    master,
                    // 判定不能なら「書き戻し」の意図に沿って手元の値を既定にする。
                    local_newer: local_newer.unwrap_or(true),
                    newer_known: local_newer.is_some(),
                }),
            }
        }
        if !pushes.is_empty() {
            plan.track_changes.push(TrackChange {
                persistent_id: row.persistent_id.clone(),
                track_name: row.local.name.clone(),
                fields: pushes,
            });
        }
        if !pulls.is_empty() {
            plan.pulls.push(TrackChange {
                persistent_id: row.persistent_id.clone(),
                track_name: row.local.name.clone(),
                fields: pulls,
            });
        }
    }

    let local_playlist_pids = local
        .playlists
        .iter()
        .filter_map(|row| row.playlist.persistent_id.clone())
        .collect::<HashSet<_>>();
    let selection_by_pid = local
        .selections
        .iter()
        .map(|selection| (selection.remote_pid.as_str(), selection))
        .collect::<HashMap<_, _>>();
    for row in &local.playlists {
        let Some(pid) = row.playlist.persistent_id.clone() else {
            continue;
        };
        match remote.playlists.get(&pid) {
            None if row.playlist.is_user_created => plan.playlist_ops.push(PlaylistOp::Create {
                local_playlist_id: row.playlist.playlist_id,
                persistent_id: pid,
                name: row.playlist.name.clone(),
                track_persistent_ids: row.track_persistent_ids.clone(),
            }),
            Some((master, membership)) => {
                let selection = selection_by_pid.get(pid.as_str());
                match classify_playlist_change(
                    selection.and_then(|selection| selection.base_name.as_deref()),
                    row.playlist.name.as_str(),
                    master.name.as_str(),
                ) {
                    PlaylistChange::Untouched => {}
                    PlaylistChange::Push => plan.playlist_ops.push(PlaylistOp::Rename {
                        persistent_id: pid.clone(),
                        master_playlist_id: master.playlist_id,
                        from: master.name.clone(),
                        to: row.playlist.name.clone(),
                    }),
                    PlaylistChange::Conflict => {
                        plan.playlist_ops.push(PlaylistOp::SkippedConflict {
                            persistent_id: pid.clone(),
                            name: row.playlist.name.clone(),
                            reason: format!(
                                "母艦側でも名前が変更されているため反映しません（母艦: {}）",
                                master.name
                            ),
                        })
                    }
                }
                let membership_change = classify_playlist_change(
                    selection.and_then(|selection| selection.base_membership.as_deref()),
                    row.track_persistent_ids.as_slice(),
                    membership.as_slice(),
                );
                // スマートプレイリスト (母艦側・手元側どちらか) の曲目は条件の評価結果であり、
                // 曲目を送っても母艦の playlist_tracks に入るだけで反映されないため送らない。
                let smart = master.is_smart || row.playlist.is_smart;
                match membership_change {
                    PlaylistChange::Untouched => {}
                    PlaylistChange::Push | PlaylistChange::Conflict if smart => {
                        plan.playlist_ops.push(PlaylistOp::SkippedConflict {
                            persistent_id: pid,
                            name: row.playlist.name.clone(),
                            reason:
                                "スマートプレイリストの曲目は条件で決まるため母艦へ反映しません"
                                    .to_string(),
                        })
                    }
                    PlaylistChange::Push => plan.playlist_ops.push(PlaylistOp::ReplaceTracks {
                        persistent_id: pid,
                        master_playlist_id: master.playlist_id,
                        name: row.playlist.name.clone(),
                        track_persistent_ids: row.track_persistent_ids.clone(),
                        master_track_persistent_ids: membership.clone(),
                        overwrites_master_ordering: true,
                    }),
                    PlaylistChange::Conflict => {
                        plan.playlist_ops.push(PlaylistOp::SkippedConflict {
                            persistent_id: pid,
                            name: row.playlist.name.clone(),
                            reason: format!(
                            "母艦側でも曲目・曲順が変更されているため反映しません（母艦: {} 曲）",
                            membership.len()
                        ),
                        })
                    }
                }
            }
            None => {}
        }
    }
    for selection in &local.selections {
        if local_playlist_pids.contains(&selection.remote_pid) {
            continue;
        }
        if let Some((master, _)) = remote.playlists.get(&selection.remote_pid) {
            plan.playlist_ops.push(PlaylistOp::SkippedDelete {
                persistent_id: selection.remote_pid.clone(),
                name: if master.name.is_empty() {
                    selection.name.clone()
                } else {
                    master.name.clone()
                },
                reason: "ローカル削除は安全のため母艦へ反映しません".to_string(),
            });
        }
    }
    plan.plan_id = plan_hash(&plan)?;
    Ok(plan)
}

fn plan_hash(plan: &WritebackPlan) -> Result<String, SyncError> {
    let mut hash_input = plan.clone();
    hash_input.plan_id.clear();
    let serialized = serde_json::to_vec(&hash_input)
        .map_err(|error| SyncError::InvalidResponse(error.to_string()))?;
    let digest = Sha256::digest(serialized);
    Ok(digest.iter().map(|byte| format!("{byte:02x}")).collect())
}

pub async fn plan<F>(
    db: Database,
    source: SyncSource,
    progress: F,
) -> Result<WritebackPlan, SyncError>
where
    F: Fn(SyncProgress) + Send + Sync,
{
    progress(SyncProgress {
        phase: "writebackPlanning".to_string(),
        current: 0,
        total: 1,
        track_name: None,
    });
    let local = collect_local(&db, source.id)?;
    let client = MasterClient::from_source(&source)?;
    let remote = collect_remote(&client, &local).await?;
    let plan = compute_plan(&local, &remote)?;
    progress(SyncProgress {
        phase: "writebackPlanning".to_string(),
        current: 1,
        total: 1,
        track_name: None,
    });
    Ok(plan)
}

fn merge_update(
    target: &mut Vec<TrackChange>,
    conflict: &WritebackConflict,
    value: Value,
    previous: Value,
) {
    if let Some(change) = target
        .iter_mut()
        .find(|change| change.persistent_id == conflict.persistent_id)
    {
        change.fields.push(FieldUpdate {
            field: conflict.field.clone(),
            value,
            previous,
        });
    } else {
        target.push(TrackChange {
            persistent_id: conflict.persistent_id.clone(),
            track_name: conflict.track_name.clone(),
            fields: vec![FieldUpdate {
                field: conflict.field.clone(),
                value,
                previous,
            }],
        });
    }
}

fn resolve_conflicts(
    plan: &mut WritebackPlan,
    resolutions: &[ConflictResolution],
) -> Result<(), SyncError> {
    let selected = resolutions
        .iter()
        .map(|resolution| {
            (
                (resolution.persistent_id.as_str(), resolution.field.as_str()),
                &resolution.choose,
            )
        })
        .collect::<HashMap<_, _>>();
    for conflict in &plan.conflicts {
        let choice = selected
            .get(&(conflict.persistent_id.as_str(), conflict.field.as_str()))
            .copied()
            .cloned()
            .ok_or(SyncError::StaleWritebackPlan)?;
        match choice {
            ResolutionChoice::Local => merge_update(
                &mut plan.track_changes,
                conflict,
                conflict.local.clone(),
                conflict.master.clone(),
            ),
            ResolutionChoice::Master => merge_update(
                &mut plan.pulls,
                conflict,
                conflict.master.clone(),
                conflict.local.clone(),
            ),
        }
    }
    Ok(())
}

fn failure(pid: Option<String>, name: Option<String>, error: impl ToString) -> SyncFailure {
    SyncFailure {
        persistent_id: pid,
        track_name: name,
        error: error.to_string(),
    }
}

/// 中途半端に作った母艦プレイリストを best-effort で消す。
/// 消せた場合も失敗理由はそのまま返し、成功扱いにはしない。
/// 消せなかった場合でも create API は persistentId 冪等なので、次回の Create で収束する。
async fn rollback_created_playlist(
    client: &MasterClient,
    playlist_id: i64,
    error: SyncError,
) -> SyncError {
    match client.writeback_delete_playlist(playlist_id).await {
        Ok(()) => error,
        Err(rollback) => SyncError::InvalidResponse(format!(
            "{error}（作成した母艦プレイリストの取り消しにも失敗しました: {rollback}）"
        )),
    }
}

fn auth_or_collect(
    result: Result<(), SyncError>,
    failures: &mut Vec<SyncFailure>,
    pid: Option<String>,
    name: Option<String>,
) -> Result<bool, SyncError> {
    match result {
        Ok(()) => Ok(true),
        Err(error @ SyncError::Authentication(_)) => Err(error),
        Err(error) => {
            failures.push(failure(pid, name, error));
            Ok(false)
        }
    }
}

// 本体は操作履歴つきの経路から呼ぶ。テストと既存の手順の入口として残す。
#[cfg_attr(not(test), allow(dead_code))]
pub async fn apply<F>(
    db: Database,
    source: SyncSource,
    plan_id: String,
    resolutions: Vec<ConflictResolution>,
    progress: F,
) -> Result<WritebackSummary, SyncError>
where
    F: Fn(SyncProgress) + Send + Sync,
{
    let mut journal = Journal::new(crate::library::activity::Source::Sync, None);
    apply_recorded(db, source, plan_id, resolutions, &mut journal, progress).await
}

/// [`apply`] の操作履歴つき版 (#126)。成功した push / pull / プレイリスト操作を `journal` に集める
/// (途中で失敗して `Err` を返しても、それまでに成立した分は `journal` に残る)。記録は呼び出し側が行う。
pub async fn apply_recorded<F>(
    db: Database,
    source: SyncSource,
    plan_id: String,
    resolutions: Vec<ConflictResolution>,
    journal: &mut Journal,
    progress: F,
) -> Result<WritebackSummary, SyncError>
where
    F: Fn(SyncProgress) + Send + Sync,
{
    let _sync_guard = super::lock_mutating_sync().await;
    let local = collect_local(&db, source.id)?;
    let client = MasterClient::from_source(&source)?;
    let remote = collect_remote(&client, &local).await?;
    let mut plan = compute_plan(&local, &remote)?;
    if plan.plan_id != plan_id {
        return Err(SyncError::StaleWritebackPlan);
    }
    resolve_conflicts(&mut plan, &resolutions)?;
    let total = plan.track_changes.len() + plan.pulls.len() + plan.playlist_ops.len();
    progress(SyncProgress {
        phase: "writebackApplying".to_string(),
        current: 0,
        total,
        track_name: None,
    });

    let mut summary = WritebackSummary::default();
    for skipped in &plan.skipped_tracks {
        summary.failures.push(failure(
            Some(skipped.persistent_id.clone()),
            skipped.track_name.clone(),
            &skipped.reason,
        ));
    }
    let mut completed = 0usize;
    let mut failed_tracks = HashSet::new();
    let mut merged_baselines = remote
        .tracks
        .iter()
        .map(|(pid, track)| track_json(track).map(|json| (pid.clone(), json)))
        .collect::<Result<HashMap<_, _>, _>>()?;
    let mut current_master = remote.tracks;

    for change in &plan.track_changes {
        let Some(master) = current_master.get(&change.persistent_id) else {
            summary.failures.push(failure(
                Some(change.persistent_id.clone()),
                change.track_name.clone(),
                "母艦上の曲が見つかりません",
            ));
            failed_tracks.insert(change.persistent_id.clone());
            continue;
        };
        match client
            .writeback_patch_track(master.track_id, &change.fields)
            .await
        {
            Ok(updated) => {
                if let Some(local) = db
                    .get_tracks_by_persistent_ids(std::slice::from_ref(&change.persistent_id))
                    .ok()
                    .and_then(|t| t.into_iter().next())
                {
                    let fields = change
                        .fields
                        .iter()
                        .map(|f| (f.field.clone(), f.previous.clone(), f.value.clone()))
                        .collect::<Vec<_>>();
                    journal.master_track_fields(&local, &fields);
                }
                if let Some(base) = merged_baselines.get_mut(&change.persistent_id) {
                    let updated_json = track_json(&updated)?;
                    overlay_updated_fields(base, &updated_json, &change.fields);
                }
                current_master.insert(change.persistent_id.clone(), updated);
                summary.pushed += 1;
            }
            Err(error @ SyncError::Authentication(_)) => return Err(error),
            Err(error) => {
                failed_tracks.insert(change.persistent_id.clone());
                summary.failures.push(failure(
                    Some(change.persistent_id.clone()),
                    change.track_name.clone(),
                    error,
                ));
            }
        }
        completed += 1;
        progress(SyncProgress {
            phase: "writebackApplying".to_string(),
            current: completed,
            total,
            track_name: change.track_name.clone(),
        });
    }

    for change in &plan.pulls {
        let master_date = current_master
            .get(&change.persistent_id)
            .and_then(|track| track.date_modified.as_deref());
        let fields = change
            .fields
            .iter()
            .map(|field| {
                (
                    field.field.clone(),
                    field.value.clone(),
                    field.previous.clone(),
                )
            })
            .collect::<Vec<_>>();
        let local_before = db
            .get_tracks_by_persistent_ids(std::slice::from_ref(&change.persistent_id))
            .ok()
            .and_then(|t| t.into_iter().next());
        match db.apply_writeback_pull(&change.persistent_id, &fields, master_date) {
            Ok(skipped) => {
                if let Some(before) = &local_before {
                    if let Some(after) = db
                        .get_tracks_by_persistent_ids(std::slice::from_ref(&change.persistent_id))
                        .ok()
                        .and_then(|t| t.into_iter().next())
                    {
                        journal.pulled_track(before, &after);
                    }
                }
                if skipped.len() < fields.len() {
                    summary.pulled += 1;
                }
                if !skipped.is_empty() {
                    failed_tracks.insert(change.persistent_id.clone());
                    summary.failures.push(failure(
                        Some(change.persistent_id.clone()),
                        change.track_name.clone(),
                        "適用中に手元で変更されたため取り込みをスキップ",
                    ));
                }
            }
            Err(error) => {
                failed_tracks.insert(change.persistent_id.clone());
                summary.failures.push(failure(
                    Some(change.persistent_id.clone()),
                    change.track_name.clone(),
                    error,
                ));
            }
        }
        completed += 1;
        progress(SyncProgress {
            phase: "writebackApplying".to_string(),
            current: completed,
            total,
            track_name: change.track_name.clone(),
        });
    }

    for op in &plan.playlist_ops {
        let result = match op {
            PlaylistOp::Create {
                local_playlist_id,
                persistent_id,
                name,
                track_persistent_ids,
            } => {
                // 母艦に無い曲が 1 つでもあれば作成前に諦める。空プレイリストを残さない。
                let track_ids = track_persistent_ids
                    .iter()
                    .filter_map(|pid| current_master.get(pid).map(|track| track.track_id))
                    .collect::<Vec<_>>();
                if track_ids.len() != track_persistent_ids.len() {
                    Err(SyncError::InvalidResponse(
                        "母艦に無い曲が含まれています。先に「母艦へ送る」で曲を送ってください"
                            .to_string(),
                    ))
                } else {
                    match client.writeback_create_playlist(name, persistent_id).await {
                        Err(error) => Err(error),
                        Ok(created) => {
                            let filled = match created.persistent_id.clone() {
                                None => Err(SyncError::InvalidResponse(
                                    "created playlist omitted persistentId".to_string(),
                                )),
                                Some(master_pid) => client
                                    .fill_created_playlist(created.playlist_id, &track_ids)
                                    .await
                                    .map(|()| master_pid),
                            };
                            match filled {
                                // 曲を入れ切れなかった作成は取り消し、次回も同じ Create を出せる状態へ戻す。
                                Err(error) => Err(rollback_created_playlist(
                                    &client,
                                    created.playlist_id,
                                    error,
                                )
                                .await),
                                // 母艦側は成立しているので、identity 採用に失敗しても作成は取り消さない。
                                Ok(master_pid) => db
                                    .adopt_master_playlist_identity(
                                        *local_playlist_id,
                                        source.id,
                                        &master_pid,
                                        name,
                                    )
                                    .and_then(|()| {
                                        db.update_sync_selection_baseline(
                                            source.id,
                                            &master_pid,
                                            Some(name),
                                            Some(track_persistent_ids),
                                        )
                                    })
                                    .map_err(SyncError::Database),
                            }
                        }
                    }
                }
            }
            PlaylistOp::Rename {
                persistent_id,
                master_playlist_id,
                to,
                ..
            } => match client
                .writeback_rename_playlist(*master_playlist_id, to)
                .await
            {
                Err(error) => Err(error),
                Ok(()) => db
                    .update_sync_selection_baseline(source.id, persistent_id, Some(to), None)
                    .map_err(SyncError::Database),
            },
            PlaylistOp::ReplaceTracks {
                persistent_id,
                master_playlist_id,
                track_persistent_ids,
                master_track_persistent_ids,
                ..
            } => {
                let track_ids = track_persistent_ids
                    .iter()
                    .filter_map(|pid| current_master.get(pid).map(|track| track.track_id))
                    .collect::<Vec<_>>();
                if track_ids.len() != track_persistent_ids.len() {
                    Err(SyncError::InvalidResponse(
                        "母艦に無い曲が含まれています。先に「母艦へ送る」で曲を送ってください"
                            .to_string(),
                    ))
                } else {
                    let current = client
                        .playlist_tracks(*master_playlist_id)
                        .await?
                        .into_iter()
                        .filter_map(|track| track.persistent_id)
                        .collect::<Vec<_>>();
                    if let Err(error) =
                        verify_playlist_membership(&current, master_track_persistent_ids)
                    {
                        Err(error)
                    } else {
                        // GET と PUT の間にはミリ秒単位の競合が残る。将来は ETag 付き conditional PUT で塞ぐ。
                        match client
                            .writeback_replace_playlist(*master_playlist_id, &track_ids)
                            .await
                        {
                            Err(error) => Err(error),
                            Ok(()) => db
                                .update_sync_selection_baseline(
                                    source.id,
                                    persistent_id,
                                    None,
                                    Some(track_persistent_ids),
                                )
                                .map_err(SyncError::Database),
                        }
                    }
                }
            }
            PlaylistOp::SkippedDelete { .. } => {
                completed += 1;
                continue;
            }
            // 両側変更は適用しないが、放置されないよう結果にも残す。
            PlaylistOp::SkippedConflict {
                persistent_id,
                name,
                reason,
            } => {
                summary.failures.push(failure(
                    Some(persistent_id.clone()),
                    Some(name.clone()),
                    reason,
                ));
                completed += 1;
                continue;
            }
        };
        let (pid, name) = match op {
            PlaylistOp::Create {
                persistent_id,
                name,
                ..
            }
            | PlaylistOp::ReplaceTracks {
                persistent_id,
                name,
                ..
            } => (Some(persistent_id.clone()), Some(name.clone())),
            PlaylistOp::Rename {
                persistent_id, to, ..
            } => (Some(persistent_id.clone()), Some(to.clone())),
            PlaylistOp::SkippedDelete { .. } | PlaylistOp::SkippedConflict { .. } => {
                unreachable!()
            }
        };
        if auth_or_collect(result, &mut summary.failures, pid, name)? {
            summary.playlist_ops += 1;
            match op {
                PlaylistOp::Create {
                    persistent_id,
                    name,
                    track_persistent_ids,
                    ..
                } => journal.master_playlist(
                    name,
                    persistent_id,
                    "playlistCreated",
                    Value::Null,
                    track_persistent_ids.len().into(),
                ),
                PlaylistOp::Rename {
                    persistent_id,
                    from,
                    to,
                    ..
                } => journal.master_playlist(
                    to,
                    persistent_id,
                    "playlistName",
                    from.clone().into(),
                    to.clone().into(),
                ),
                PlaylistOp::ReplaceTracks {
                    persistent_id,
                    name,
                    track_persistent_ids,
                    master_track_persistent_ids,
                    ..
                } => journal.master_playlist(
                    name,
                    persistent_id,
                    "playlistTracks",
                    master_track_persistent_ids.len().into(),
                    track_persistent_ids.len().into(),
                ),
                PlaylistOp::SkippedDelete { .. } | PlaylistOp::SkippedConflict { .. } => {}
            }
        }
        completed += 1;
        progress(SyncProgress {
            phase: "writebackApplying".to_string(),
            current: completed,
            total,
            track_name: None,
        });
    }

    // plan 時点の母艦値へ成功した push だけを重ね、実際に成立したマージ状態を基準にする。
    for (pid, base) in merged_baselines {
        if failed_tracks.contains(&pid) {
            continue;
        }
        let base_meta = serde_json::to_string(&base)
            .map_err(|error| SyncError::InvalidResponse(error.to_string()))?;
        db.record_sync_track(&pid, source.id, &base_meta)?;
    }
    db.touch_sync_source(source.id)?;
    journal.finish_writeback();
    progress(SyncProgress {
        phase: "writebackApplying".to_string(),
        current: total,
        total,
        track_name: None,
    });
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{self, ApiState};
    use crate::devices::ValidTokens;
    use crate::models::TrackEdit;
    use crate::pairing::PairingRegistry;
    use rusqlite::params;

    fn value(value: impl Serialize) -> Value {
        serde_json::to_value(value).unwrap()
    }

    fn track_fixture(persistent_id: &str, name: &str) -> Track {
        Track {
            id: 1,
            track_id: 1,
            persistent_id: Some(persistent_id.to_string()),
            name: Some(name.to_string()),
            artist: Some("Artist".to_string()),
            album_artist: None,
            composer: None,
            album: Some("Album".to_string()),
            genre: Some("House".to_string()),
            year: Some(2026),
            rating: Some(60),
            play_count: Some(1),
            skip_count: Some(0),
            total_time_ms: Some(123_000),
            date_added: Some("2026-01-01T00:00:00Z".to_string()),
            date_modified: Some("2026-01-02T00:00:00Z".to_string()),
            bpm: Some(128),
            comments: None,
            location_raw: Some("file:///song.mp3".to_string()),
            location_path: Some("/song.mp3".to_string()),
            track_type: Some("File".to_string()),
            disabled: false,
            compilation: false,
            disc_number: Some(1),
            disc_count: Some(1),
            track_number: Some(1),
            track_count: Some(10),
            file_exists: true,
            last_played: None,
            bitrate_kbps: None,
            sample_rate_hz: None,
            bit_depth: None,
            channels: None,
            file_size_bytes: None,
            codec: None,
            key_camelot_user: None,
            key_camelot_file: None,
            grouping: None,
            sort_name: None,
            sort_artist: None,
            sort_album: None,
            sort_album_artist: None,
        }
    }

    fn playlist_fixture(persistent_id: &str, name: &str) -> Playlist {
        Playlist {
            id: 1,
            playlist_id: 1,
            persistent_id: Some(persistent_id.to_string()),
            parent_persistent_id: None,
            name: name.to_string(),
            is_folder: false,
            is_smart: false,
            is_user_created: true,
            track_count: 0,
        }
    }

    fn selection_fixture(
        remote_pid: &str,
        base_name: Option<&str>,
        base_membership: Option<&[&str]>,
    ) -> SyncSelectionRecord {
        SyncSelectionRecord {
            id: 1,
            remote_pid: remote_pid.to_string(),
            name: base_name.unwrap_or_default().to_string(),
            policy: "follow".to_string(),
            landing_root: None,
            base_membership: base_membership
                .map(|pids| pids.iter().map(|pid| pid.to_string()).collect()),
            base_name: base_name.map(str::to_string),
        }
    }

    #[test]
    fn classifies_all_three_way_states() {
        assert_eq!(
            classify_field("year", value(2024), value(2024), value(2024), None, None),
            FieldDiff::Unchanged
        );
        assert_eq!(
            classify_field("year", value(2024), value(2025), value(2024), None, None),
            FieldDiff::LocalOnly {
                value: value(2025),
                previous: value(2024),
            }
        );
        assert_eq!(
            classify_field("year", value(2024), value(2024), value(2026), None, None),
            FieldDiff::MasterOnly {
                value: value(2026),
                previous: value(2024),
            }
        );
        assert_eq!(
            classify_field("year", value(2024), value(2025), value(2025), None, None),
            FieldDiff::BothSame
        );
    }

    #[test]
    fn conflict_uses_track_date_modified_for_newer_side() {
        assert_eq!(
            classify_field(
                "name",
                value("Base"),
                value("Local"),
                value("Master"),
                Some("2026-07-22T02:00:00Z"),
                Some("2026-07-22T01:00:00Z"),
            ),
            FieldDiff::Conflict {
                local: value("Local"),
                master: value("Master"),
                local_newer: Some(true),
            }
        );
        assert!(matches!(
            classify_field(
                "name",
                value("Base"),
                value("Local"),
                value("Master"),
                Some("2026-07-22T00:00:00Z"),
                Some("2026-07-22T01:00:00Z"),
            ),
            FieldDiff::Conflict {
                local_newer: Some(false),
                ..
            }
        ));
    }

    /// 時計が並ぶ・欠ける・壊れている組み合わせでは新旧を断定しない。
    #[test]
    fn conflict_without_a_usable_clock_is_undecidable() {
        for (local, master) in [
            (Some("2026-07-22T00:00:00Z"), Some("2026-07-22T00:00:00Z")),
            (Some("2026-07-22T00:00:00Z"), None),
            (None, Some("2026-07-22T00:00:00Z")),
            (Some("2026-07-22"), Some("2026-07-21T00:00:00Z")),
        ] {
            assert!(
                matches!(
                    classify_field("rating", value(60), value(100), value(80), local, master),
                    FieldDiff::Conflict {
                        local_newer: None,
                        ..
                    }
                ),
                "{local:?} vs {master:?}"
            );
        }
    }

    #[test]
    fn rating_only_local_change_does_not_need_a_new_clock() {
        assert_eq!(
            classify_field(
                "rating",
                value(60),
                value(100),
                value(60),
                Some("2026-07-22T00:00:00Z"),
                Some("2026-07-22T00:00:00Z"),
            ),
            FieldDiff::LocalOnly {
                value: value(100),
                previous: value(60),
            }
        );
    }

    /// rating は両側とも時計を進めないので、既定は「手元の値」で新旧は未確定にする。
    #[test]
    fn rating_conflict_defaults_to_local_and_reports_unknown_order() {
        let local = crate::models::Track {
            rating: Some(100),
            date_modified: Some("2026-07-22T00:00:00Z".to_string()),
            ..track_fixture("AAAABBBBCCCC0001", "Song")
        };
        let master = crate::models::Track {
            rating: Some(20),
            ..local.clone()
        };
        let base = serde_json::to_string(&crate::models::Track {
            rating: Some(60),
            ..local.clone()
        })
        .unwrap();
        let plan = compute_plan(
            &LocalInput {
                tracks: vec![SyncedTrackSnapshot {
                    persistent_id: "AAAABBBBCCCC0001".to_string(),
                    base_meta: base,
                    local,
                }],
                playlists: Vec::new(),
                selections: Vec::new(),
            },
            &RemoteInput {
                tracks: HashMap::from([("AAAABBBBCCCC0001".to_string(), master)]),
                playlists: HashMap::new(),
                carries_key_override: true,
            },
        )
        .unwrap();

        assert_eq!(plan.conflicts.len(), 1);
        assert_eq!(plan.conflicts[0].field, "rating");
        assert!(plan.conflicts[0].local_newer);
        assert!(!plan.conflicts[0].newer_known);
    }

    const LIST_PID: &str = "1111222233334444";

    fn playlist_plan(
        selection: Option<SyncSelectionRecord>,
        local: (&str, &[&str]),
        master: (&str, &[&str]),
    ) -> WritebackPlan {
        let strings = |pids: &[&str]| pids.iter().map(|pid| pid.to_string()).collect::<Vec<_>>();
        let mut master_playlist = playlist_fixture(LIST_PID, master.0);
        master_playlist.playlist_id = 9;
        let mut local_playlist = playlist_fixture(LIST_PID, local.0);
        local_playlist.playlist_id = 3;
        compute_plan(
            &LocalInput {
                tracks: Vec::new(),
                playlists: vec![SyncedPlaylistSnapshot {
                    playlist: local_playlist,
                    track_persistent_ids: strings(local.1),
                }],
                selections: selection.into_iter().collect(),
            },
            &RemoteInput {
                tracks: HashMap::new(),
                playlists: HashMap::from([(
                    LIST_PID.to_string(),
                    (master_playlist, strings(master.1)),
                )]),
                carries_key_override: true,
            },
        )
        .unwrap()
    }

    /// スマートプレイリストの曲目は条件で決まるので、手元で変わっていても母艦へ送らない
    /// (送っても母艦の playlist_tracks に入るだけで反映されない)。
    #[test]
    fn smart_playlist_membership_is_not_pushed() {
        let strings = |pids: &[&str]| pids.iter().map(|pid| pid.to_string()).collect::<Vec<_>>();
        let mut master_playlist = playlist_fixture(LIST_PID, "List");
        master_playlist.playlist_id = 9;
        master_playlist.is_smart = true;
        let mut local_playlist = playlist_fixture(LIST_PID, "List");
        local_playlist.playlist_id = 3;
        local_playlist.is_smart = true;
        let plan = compute_plan(
            &LocalInput {
                tracks: Vec::new(),
                playlists: vec![SyncedPlaylistSnapshot {
                    playlist: local_playlist,
                    track_persistent_ids: strings(&["AAAABBBBCCCC0002"]),
                }],
                selections: vec![selection_fixture(
                    LIST_PID,
                    Some("List"),
                    Some(&["AAAABBBBCCCC0001"]),
                )],
            },
            &RemoteInput {
                tracks: HashMap::new(),
                playlists: HashMap::from([(
                    LIST_PID.to_string(),
                    (master_playlist, strings(&["AAAABBBBCCCC0001"])),
                )]),
                carries_key_override: true,
            },
        )
        .unwrap();
        assert!(!plan
            .playlist_ops
            .iter()
            .any(|op| matches!(op, PlaylistOp::ReplaceTracks { .. })));
        assert!(plan
            .playlist_ops
            .iter()
            .any(|op| matches!(op, PlaylistOp::SkippedConflict { .. })));
    }

    /// 母艦だけの追加・リネームは follow 再同期の担当で、書き戻しは触らない。
    #[test]
    fn master_only_playlist_edits_are_left_to_resync() {
        let plan = playlist_plan(
            Some(selection_fixture(
                LIST_PID,
                Some("List"),
                Some(&["AAAABBBBCCCC0001"]),
            )),
            ("List", &["AAAABBBBCCCC0001"]),
            ("List (master)", &["AAAABBBBCCCC0001", "AAAABBBBCCCC0002"]),
        );
        assert!(plan.playlist_ops.is_empty());
    }

    #[test]
    fn local_only_playlist_edits_are_pushed() {
        let plan = playlist_plan(
            Some(selection_fixture(
                LIST_PID,
                Some("List"),
                Some(&["AAAABBBBCCCC0001"]),
            )),
            ("List (local)", &["AAAABBBBCCCC0002", "AAAABBBBCCCC0001"]),
            ("List", &["AAAABBBBCCCC0001"]),
        );
        assert!(plan
            .playlist_ops
            .iter()
            .any(|op| matches!(op, PlaylistOp::Rename { to, .. } if to == "List (local)")));
        assert!(plan
            .playlist_ops
            .iter()
            .any(|op| matches!(op, PlaylistOp::ReplaceTracks { .. })));
    }

    /// 両側が別々に変わったら、母艦を黙って置換せず通知だけ残す。
    #[test]
    fn playlist_changed_on_both_sides_is_reported_instead_of_overwritten() {
        let plan = playlist_plan(
            Some(selection_fixture(
                LIST_PID,
                Some("Base"),
                Some(&["AAAABBBBCCCC0001"]),
            )),
            ("Local", &["AAAABBBBCCCC0001", "AAAABBBBCCCC0002"]),
            ("Master", &["AAAABBBBCCCC0001", "AAAABBBBCCCC0003"]),
        );
        let skipped = plan
            .playlist_ops
            .iter()
            .filter_map(|op| match op {
                PlaylistOp::SkippedConflict { reason, .. } => Some(reason.clone()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(skipped.len(), 2);
        assert!(skipped.iter().any(|reason| reason.contains("Master")));
        assert!(skipped.iter().any(|reason| reason.contains("2 曲")));
        assert!(!plan.playlist_ops.iter().any(|op| matches!(
            op,
            PlaylistOp::Rename { .. } | PlaylistOp::ReplaceTracks { .. }
        )));
    }

    /// 基準の無い旧データは従来どおり手元を正として push し、母艦側の現状を plan に含める。
    #[test]
    fn playlist_without_a_baseline_falls_back_to_pushing_local_state() {
        let plan = playlist_plan(
            None,
            ("Local", &["AAAABBBBCCCC0001"]),
            ("Master", &["AAAABBBBCCCC0001", "AAAABBBBCCCC0003"]),
        );
        assert!(plan
            .playlist_ops
            .iter()
            .any(|op| matches!(op, PlaylistOp::Rename { from, .. } if from == "Master")));
        assert!(plan.playlist_ops.iter().any(|op| matches!(
            op,
            PlaylistOp::ReplaceTracks {
                master_track_persistent_ids,
                ..
            } if master_track_persistent_ids.len() == 2
        )));
    }

    /// 母艦から消えた曲のローカル編集を黙って捨てない。
    #[test]
    fn local_changes_for_a_track_missing_on_master_are_reported() {
        let base = serde_json::to_string(&track_fixture("AAAABBBBCCCC0001", "Song")).unwrap();
        let snapshot = |local: Track| LocalInput {
            tracks: vec![SyncedTrackSnapshot {
                persistent_id: "AAAABBBBCCCC0001".to_string(),
                base_meta: base.clone(),
                local,
            }],
            playlists: Vec::new(),
            selections: Vec::new(),
        };
        let empty_remote = || RemoteInput {
            tracks: HashMap::new(),
            playlists: HashMap::new(),
            carries_key_override: true,
        };

        let changed = compute_plan(
            &snapshot(Track {
                rating: Some(100),
                ..track_fixture("AAAABBBBCCCC0001", "Song")
            }),
            &empty_remote(),
        )
        .unwrap();
        assert_eq!(changed.skipped_tracks.len(), 1);
        assert_eq!(
            changed.skipped_tracks[0].track_name.as_deref(),
            Some("Song")
        );

        let untouched = compute_plan(
            &snapshot(track_fixture("AAAABBBBCCCC0001", "Song")),
            &empty_remote(),
        )
        .unwrap();
        assert!(untouched.skipped_tracks.is_empty());
    }

    #[test]
    fn unresolved_conflict_is_rejected() {
        let mut local_newer = WritebackPlan {
            conflicts: vec![WritebackConflict {
                persistent_id: "AAAABBBBCCCCDDDD".to_string(),
                track_name: Some("Song".to_string()),
                field: "name".to_string(),
                local: value("Local"),
                master: value("Master"),
                local_newer: true,
                newer_known: true,
            }],
            ..WritebackPlan::default()
        };
        assert!(matches!(
            resolve_conflicts(&mut local_newer, &[]),
            Err(SyncError::StaleWritebackPlan)
        ));
        resolve_conflicts(
            &mut local_newer,
            &[ConflictResolution {
                persistent_id: "AAAABBBBCCCCDDDD".to_string(),
                field: "name".to_string(),
                choose: ResolutionChoice::Local,
            }],
        )
        .unwrap();
        assert_eq!(local_newer.track_changes[0].fields[0].value, value("Local"));
        // push なので previous は上書きされる母艦側の現在値。
        assert_eq!(
            local_newer.track_changes[0].fields[0].previous,
            value("Master")
        );

        let mut master_newer = WritebackPlan {
            conflicts: vec![WritebackConflict {
                local_newer: false,
                ..local_newer.conflicts[0].clone()
            }],
            ..WritebackPlan::default()
        };
        resolve_conflicts(
            &mut master_newer,
            &[ConflictResolution {
                persistent_id: "AAAABBBBCCCCDDDD".to_string(),
                field: "name".to_string(),
                choose: ResolutionChoice::Master,
            }],
        )
        .unwrap();
        assert_eq!(master_newer.pulls[0].fields[0].value, value("Master"));
        // pull なので previous は上書きされる手元側の現在値。
        assert_eq!(master_newer.pulls[0].fields[0].previous, value("Local"));
    }

    #[test]
    fn null_and_empty_strings_are_the_same_blank_metadata() {
        assert_eq!(
            classify_field("comments", Value::Null, value(""), Value::Null, None, None),
            FieldDiff::Unchanged
        );
    }

    #[test]
    fn baseline_overlays_only_successful_push_fields() {
        let mut base = json!({
            "rating": 60,
            "album": "Plan-time Master",
            "playCount": 1
        });
        let patch_response = json!({
            "rating": 100,
            "album": "Drifted Master",
            "playCount": 999
        });
        overlay_updated_fields(
            &mut base,
            &patch_response,
            &[FieldUpdate {
                field: "rating".to_string(),
                value: value(100),
                previous: value(60),
            }],
        );

        assert_eq!(base["rating"], 100);
        assert_eq!(base["album"], "Plan-time Master");
        assert_eq!(base["playCount"], 1);
    }

    #[test]
    fn playlist_membership_drift_is_rejected() {
        assert!(verify_playlist_membership(
            &["AAAABBBBCCCC0001".to_string()],
            &["AAAABBBBCCCC0001".to_string()]
        )
        .is_ok());
        assert!(matches!(
            verify_playlist_membership(
                &["AAAABBBBCCCC0002".to_string()],
                &["AAAABBBBCCCC0001".to_string()]
            ),
            Err(SyncError::PlaylistChangedDuringWriteback)
        ));
    }

    #[test]
    fn serialized_plan_shape_is_stable_for_ui() {
        let mut plan = WritebackPlan {
            plan_id: String::new(),
            track_changes: vec![TrackChange {
                persistent_id: "AAAABBBBCCCCDDDD".to_string(),
                track_name: Some("Song".to_string()),
                fields: vec![FieldUpdate {
                    field: "rating".to_string(),
                    value: value(80),
                    previous: value(60),
                }],
            }],
            conflicts: Vec::new(),
            playlist_ops: vec![PlaylistOp::ReplaceTracks {
                persistent_id: "1111222233334444".to_string(),
                master_playlist_id: 9,
                name: "List".to_string(),
                track_persistent_ids: vec!["AAAABBBBCCCCDDDD".to_string()],
                master_track_persistent_ids: vec!["EEEEFFFF00001111".to_string()],
                overwrites_master_ordering: true,
            }],
            pulls: Vec::new(),
            skipped_tracks: vec![SkippedTrackChange {
                persistent_id: "EEEEFFFF00002222".to_string(),
                track_name: Some("Gone".to_string()),
                reason: "母艦に存在しないため反映されません".to_string(),
            }],
        };
        plan.plan_id = plan_hash(&plan).unwrap();
        assert_eq!(plan.plan_id.len(), 64);
        assert!(plan
            .plan_id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)));
        let mut same_payload = plan.clone();
        same_payload.plan_id = "ignored-when-hashing".to_string();
        assert_eq!(plan_hash(&same_payload).unwrap(), plan.plan_id);
        let json = serde_json::to_value(plan).unwrap();
        assert_eq!(json["trackChanges"][0]["persistentId"], "AAAABBBBCCCCDDDD");
        assert_eq!(json["planId"].as_str().unwrap().len(), 64);
        assert_eq!(json["trackChanges"][0]["fields"][0]["previous"], 60);
        assert_eq!(json["playlistOps"][0]["op"], "replaceTracks");
        assert_eq!(
            json["playlistOps"][0]["masterTrackPersistentIds"][0],
            "EEEEFFFF00001111"
        );
        assert_eq!(json["playlistOps"][0]["overwritesMasterOrdering"], true);
        assert!(json.get("pulls").is_some());
        assert_eq!(json["skippedTracks"][0]["persistentId"], "EEEEFFFF00002222");
        assert_eq!(json["skippedTracks"][0]["trackName"], "Gone");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn router_writeback_merges_resolves_playlists_and_is_idempotent() {
        let master_dir = tempfile::tempdir().unwrap();
        let media_dir = master_dir.path().join("media");
        std::fs::create_dir_all(&media_dir).unwrap();
        let one = media_dir.join("one.mp3");
        let two = media_dir.join("two.mp3");
        std::fs::write(&one, b"ID3-master-one").unwrap();
        std::fs::write(&two, b"ID3-master-two").unwrap();

        let master = Database::open(master_dir.path()).unwrap();
        for (track_id, pid, name, path) in [
            (1, "AAAABBBBCCCC0001", "One", &one),
            (2, "AAAABBBBCCCC0002", "Two", &two),
        ] {
            master
                .conn
                .execute(
                    "INSERT INTO tracks
                        (track_id, persistent_id, name, artist, album, rating, date_modified,
                         location_raw, location_path, track_type, track_number, file_exists)
                     VALUES (?1, ?2, ?3, 'Artist', 'Base Album', 60,
                             '2026-07-20T00:00:00Z', ?4, ?5, 'File', ?1, 1)",
                    params![
                        track_id,
                        pid,
                        name,
                        url::Url::from_file_path(path).unwrap().to_string(),
                        path.to_string_lossy(),
                    ],
                )
                .unwrap();
        }
        master
            .conn
            .execute(
                "INSERT INTO playlists
                    (playlist_id, persistent_id, name, is_folder, is_smart, is_user_created)
                 VALUES (10, '111122223333AAAA', 'Provisioned', 0, 0, 1)",
                [],
            )
            .unwrap();
        master
            .conn
            .execute(
                "INSERT INTO playlist_tracks (playlist_id, track_id, sort_index)
                 VALUES (10, 1, 0), (10, 2, 1)",
                [],
            )
            .unwrap();
        master.set_state("server_id", "WRITEBACKMASTER1").unwrap();
        master.set_state("server_name", "Writeback Master").unwrap();
        drop(master);

        let app = api::router(ApiState {
            ctx: crate::app_ctx::AppCtx::for_test(master_dir.path()),
            library_coalescer: Default::default(),
            analyzer: None,
            now_playing: None,
            desktop: None,
            tokens: ValidTokens::default(),
            pairings: PairingRegistry::default(),
            cast_tickets: Default::default(),
            held_changes: Default::default(),
            shutdown: Default::default(),
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let slave_dir = tempfile::tempdir().unwrap();
        let destination = slave_dir.path().join("library");
        let slave = Database::open(slave_dir.path()).unwrap();
        let source = slave
            .upsert_sync_source(
                "WRITEBACKMASTER1",
                Some("Writeback Master"),
                &format!("http://{address}"),
                "sync-token",
            )
            .unwrap();
        let provisioned = super::super::provision(
            slave,
            source.clone(),
            vec!["111122223333AAAA".to_string()],
            destination,
            |_| {},
        )
        .await
        .unwrap();
        assert!(provisioned.failures.is_empty());

        let slave = Database::open(slave_dir.path()).unwrap();
        let local_tracks = slave
            .get_tracks_by_persistent_ids(&[
                "AAAABBBBCCCC0001".to_string(),
                "AAAABBBBCCCC0002".to_string(),
            ])
            .unwrap();
        slave.set_rating(local_tracks[0].track_id, 100).unwrap();
        slave
            .conn
            .execute(
                "UPDATE tracks SET play_count=77, skip_count=8,
                     last_played='2026-07-22T03:00:00Z' WHERE track_id=?1",
                [local_tracks[0].track_id],
            )
            .unwrap();
        slave
            .update_track(
                local_tracks[0].track_id,
                &crate::db::tracks::CheckedTrackEdit::new(&TrackEdit {
                    name: Some("Local Title".to_string()),
                    ..TrackEdit::default()
                })
                .unwrap(),
            )
            .unwrap();
        let provisioned_playlist = slave
            .get_playlists()
            .unwrap()
            .into_iter()
            .find(|playlist| playlist.persistent_id.as_deref() == Some("111122223333AAAA"))
            .unwrap();
        slave
            .reorder_playlist_tracks(
                provisioned_playlist.playlist_id,
                &[local_tracks[1].track_id, local_tracks[0].track_id],
            )
            .unwrap();
        let local_playlist = slave.create_playlist("Slave Picks", None, false).unwrap();
        slave
            .add_tracks_to_playlist(
                local_playlist.playlist_id,
                &[local_tracks[0].track_id, local_tracks[1].track_id],
            )
            .unwrap();
        drop(slave);

        let master = Database::open(master_dir.path()).unwrap();
        master
            .update_track(
                1,
                &crate::db::tracks::CheckedTrackEdit::new(&TrackEdit {
                    name: Some("Master Title".to_string()),
                    album: Some("Master Album".to_string()),
                    ..TrackEdit::default()
                })
                .unwrap(),
            )
            .unwrap();
        master
            .conn
            .execute(
                "UPDATE tracks SET play_count=999, skip_count=999,
                     last_played='2026-07-22T04:00:00Z' WHERE track_id=1",
                [],
            )
            .unwrap();
        drop(master);

        let planned = plan(
            Database::open(slave_dir.path()).unwrap(),
            source.clone(),
            |_| {},
        )
        .await
        .unwrap();
        let pushed = planned
            .track_changes
            .iter()
            .find(|change| change.persistent_id == "AAAABBBBCCCC0001")
            .unwrap();
        let pushed_rating = pushed
            .fields
            .iter()
            .find(|field| field.field == "rating")
            .unwrap();
        assert_eq!(pushed_rating.value, value(100));
        // 母艦のレートは変更されていないので、previous は上書き前の母艦側の値。
        assert_eq!(pushed_rating.previous, value(60));
        assert!(planned.conflicts.iter().any(|conflict| {
            conflict.persistent_id == "AAAABBBBCCCC0001" && conflict.field == "name"
        }));
        let pulled_album = planned
            .pulls
            .iter()
            .find(|pull| pull.persistent_id == "AAAABBBBCCCC0001")
            .and_then(|pull| pull.fields.iter().find(|field| field.field == "album"))
            .unwrap();
        assert_eq!(pulled_album.value, value("Master Album"));
        // 手元のアルバムは変更されていないので、previous は上書き前の手元側の値。
        assert_eq!(pulled_album.previous, value("Base Album"));
        assert!(planned
            .playlist_ops
            .iter()
            .any(|op| matches!(op, PlaylistOp::Create { name, .. } if name == "Slave Picks")));
        assert!(planned.playlist_ops.iter().any(|op| matches!(
            op,
            PlaylistOp::ReplaceTracks {
                persistent_id,
                overwrites_master_ordering: true,
                ..
            } if persistent_id == "111122223333AAAA"
        )));

        // 確認後に手元が変わった plan は、母艦へ一切適用せず拒否する。
        let slave = Database::open(slave_dir.path()).unwrap();
        slave.set_rating(local_tracks[0].track_id, 80).unwrap();
        drop(slave);
        let stale = apply(
            Database::open(slave_dir.path()).unwrap(),
            source.clone(),
            planned.plan_id.clone(),
            vec![ConflictResolution {
                persistent_id: "AAAABBBBCCCC0001".to_string(),
                field: "name".to_string(),
                choose: ResolutionChoice::Local,
            }],
            |_| {},
        )
        .await;
        assert!(matches!(stale, Err(SyncError::StaleWritebackPlan)));
        let untouched = Database::open(master_dir.path()).unwrap();
        assert_eq!(
            untouched.get_track_by_track_id(1).unwrap().unwrap().rating,
            Some(60)
        );
        drop(untouched);
        let slave = Database::open(slave_dir.path()).unwrap();
        slave.set_rating(local_tracks[0].track_id, 100).unwrap();
        drop(slave);
        let planned = plan(
            Database::open(slave_dir.path()).unwrap(),
            source.clone(),
            |_| {},
        )
        .await
        .unwrap();

        let mut journal = Journal::new(crate::library::activity::Source::Sync, None);
        let summary = apply_recorded(
            Database::open(slave_dir.path()).unwrap(),
            source.clone(),
            planned.plan_id.clone(),
            vec![ConflictResolution {
                persistent_id: "AAAABBBBCCCC0001".to_string(),
                field: "name".to_string(),
                choose: ResolutionChoice::Local,
            }],
            &mut journal,
            |_| {},
        )
        .await
        .unwrap();
        // 操作履歴 (#126): writeback 1 回が 1 件 (出所 sync) になる。
        let recorded = journal
            .commit(&Database::open(slave_dir.path()).unwrap())
            .unwrap();
        assert_eq!(recorded.kind, "sync_writeback");
        assert_eq!(recorded.source, "sync");
        assert_eq!(recorded.summary, "母艦へ書き戻し: 1 曲、プレイリスト 2 件");
        // 手元へ取り込んだ album があるので Undo できる (母艦へ送った分は戻さない)。
        assert!(recorded.undoable);
        let writeback_activity = recorded.id;
        assert_eq!(summary.pushed, 1);
        assert_eq!(summary.pulled, 1);
        assert_eq!(summary.playlist_ops, 2);
        assert!(summary.failures.is_empty());

        let client = MasterClient::from_source(&source).unwrap();
        let master_tracks = client
            .writeback_tracks(&["AAAABBBBCCCC0001".to_string()])
            .await
            .unwrap();
        assert_eq!(master_tracks[0].name.as_deref(), Some("Local Title"));
        assert_eq!(master_tracks[0].album.as_deref(), Some("Master Album"));
        assert_eq!(master_tracks[0].rating, Some(100));
        let remote_playlists = client.playlists().await.unwrap();
        let created = remote_playlists
            .iter()
            .find(|playlist| playlist.name == "Slave Picks")
            .unwrap();
        assert_eq!(created.persistent_id, local_playlist.persistent_id);
        assert_eq!(
            client
                .playlist_tracks(created.playlist_id)
                .await
                .unwrap()
                .len(),
            2
        );
        let retried = client
            .writeback_create_playlist(
                "Slave Picks",
                local_playlist.persistent_id.as_deref().unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(retried.playlist_id, created.playlist_id);
        assert_eq!(
            client
                .playlists()
                .await
                .unwrap()
                .iter()
                .filter(|playlist| playlist.persistent_id == local_playlist.persistent_id)
                .count(),
            1
        );
        let provisioned_members = client.playlist_tracks(10).await.unwrap();
        assert_eq!(
            provisioned_members
                .iter()
                .filter_map(|track| track.persistent_id.as_deref())
                .collect::<Vec<_>>(),
            vec!["AAAABBBBCCCC0002", "AAAABBBBCCCC0001"]
        );

        let slave = Database::open(slave_dir.path()).unwrap();
        let local = slave
            .get_tracks_by_persistent_ids(&["AAAABBBBCCCC0001".to_string()])
            .unwrap();
        assert_eq!(local[0].album.as_deref(), Some("Master Album"));
        assert_eq!(local[0].play_count, Some(77));
        assert_eq!(local[0].skip_count, Some(8));
        assert_eq!(
            local[0].last_played.as_deref(),
            Some("2026-07-22T03:00:00Z")
        );
        let base_meta: String = slave
            .conn
            .query_row(
                "SELECT base_meta FROM sync_track WHERE persistent_id='AAAABBBBCCCC0001'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let base: Track = serde_json::from_str(&base_meta).unwrap();
        assert_eq!(base.name.as_deref(), Some("Local Title"));
        assert_eq!(base.album.as_deref(), Some("Master Album"));
        assert_eq!(base.rating, Some(100));
        assert_eq!(base.play_count, Some(999));
        // push できた曲順は selection の基準にも反映する（次の follow 再同期が警告しない）。
        let provisioned_selection = slave
            .list_sync_selection_records(source.id)
            .unwrap()
            .into_iter()
            .find(|selection| selection.remote_pid == "111122223333AAAA")
            .unwrap();
        assert_eq!(
            provisioned_selection.base_membership.as_deref(),
            Some(
                &[
                    "AAAABBBBCCCC0002".to_string(),
                    "AAAABBBBCCCC0001".to_string()
                ][..]
            )
        );
        assert_eq!(
            provisioned_selection.base_name.as_deref(),
            Some("Provisioned")
        );
        let created_selection = slave
            .list_sync_selection_records(source.id)
            .unwrap()
            .into_iter()
            .find(|selection| selection.name == "Slave Picks")
            .unwrap();
        assert_eq!(
            created_selection.base_membership.as_deref(),
            Some(
                &[
                    "AAAABBBBCCCC0001".to_string(),
                    "AAAABBBBCCCC0002".to_string()
                ][..]
            )
        );
        slave
            .set_sync_selection_policy(provisioned_selection.id, "follow")
            .unwrap();
        drop(slave);

        let second = plan(
            Database::open(slave_dir.path()).unwrap(),
            source.clone(),
            |_| {},
        )
        .await
        .unwrap();
        assert!(second.track_changes.is_empty());
        assert!(second.conflicts.is_empty());
        assert!(second.pulls.is_empty());
        assert!(second.playlist_ops.is_empty());
        assert!(second.skipped_tracks.is_empty());

        // 基準が進んでいるので、直後の follow 再同期は上書き・保持のどちらも警告しない。
        let resynced = super::super::resync(
            Database::open(slave_dir.path()).unwrap(),
            source.clone(),
            |_| {},
        )
        .await
        .unwrap();
        assert!(resynced.membership_overwritten.is_empty());
        assert!(resynced.local_edits_preserved.is_empty());
        assert_eq!(resynced.membership_replaced, 0);

        // create 途中で落ちて母艦に空プレイリストだけが残っても、再実行で収束する。
        let slave = Database::open(slave_dir.path()).unwrap();
        let recovered = slave
            .create_playlist("Recovered Picks", None, false)
            .unwrap();
        slave
            .add_tracks_to_playlist(recovered.playlist_id, &[local_tracks[0].track_id])
            .unwrap();
        drop(slave);
        let leftover = client
            .writeback_create_playlist(
                "Recovered Picks",
                recovered.persistent_id.as_deref().unwrap(),
            )
            .await
            .unwrap();
        assert!(client
            .playlist_tracks(leftover.playlist_id)
            .await
            .unwrap()
            .is_empty());
        let planned = plan(
            Database::open(slave_dir.path()).unwrap(),
            source.clone(),
            |_| {},
        )
        .await
        .unwrap();
        apply(
            Database::open(slave_dir.path()).unwrap(),
            source.clone(),
            planned.plan_id.clone(),
            Vec::new(),
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(
            client
                .playlist_tracks(leftover.playlist_id)
                .await
                .unwrap()
                .len(),
            1
        );

        // 母艦に無い曲を含む新規プレイリストは、母艦を一切触らずに失敗する。
        let slave = Database::open(slave_dir.path()).unwrap();
        slave
            .conn
            .execute(
                "INSERT INTO tracks (track_id, persistent_id, name, location_path, file_exists)
                 VALUES (900, 'AAAABBBBCCCC0009', 'Only Local', '/missing.mp3', 1)",
                [],
            )
            .unwrap();
        slave
            .record_sync_track("AAAABBBBCCCC0009", source.id, "{}")
            .unwrap();
        let orphan = slave.create_playlist("Orphan Picks", None, false).unwrap();
        slave
            .add_tracks_to_playlist(orphan.playlist_id, &[900])
            .unwrap();
        drop(slave);
        let before = client.playlists().await.unwrap().len();
        let planned = plan(
            Database::open(slave_dir.path()).unwrap(),
            source.clone(),
            |_| {},
        )
        .await
        .unwrap();
        assert!(planned
            .playlist_ops
            .iter()
            .any(|op| matches!(op, PlaylistOp::Create { name, .. } if name == "Orphan Picks")));
        // 母艦から見えない曲のローカル値は、適用されないことを plan と summary に残す。
        assert!(planned
            .skipped_tracks
            .iter()
            .any(|skipped| skipped.persistent_id == "AAAABBBBCCCC0009"));
        let failed = apply(
            Database::open(slave_dir.path()).unwrap(),
            source.clone(),
            planned.plan_id.clone(),
            Vec::new(),
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(failed.playlist_ops, 0);
        assert!(failed
            .failures
            .iter()
            .any(|failure| failure.error.contains("母艦へ送る")));
        assert!(failed
            .failures
            .iter()
            .any(|failure| failure.error.contains("母艦に存在しないため")));
        assert_eq!(client.playlists().await.unwrap().len(), before);
        assert!(!client
            .playlists()
            .await
            .unwrap()
            .iter()
            .any(|playlist| playlist.name == "Orphan Picks"));

        // 書き戻しの Undo: 既定は母艦へ送った分が衝突 (sent)。partial で取り込んだ album だけ戻る。
        let slave = Database::open(slave_dir.path()).unwrap();
        use crate::library::activity::{undo, Source, UndoOutcome};
        match undo(&slave, writeback_activity, false, Source::Desktop).unwrap() {
            UndoOutcome::Conflict {
                conflicts,
                revertable,
            } => {
                assert_eq!(revertable, 1);
                assert!(conflicts.iter().all(|c| c.reason == "sent"));
                assert!(conflicts.iter().any(|c| c.field == "master:rating"));
            }
            other => panic!("expected conflict: {other:?}"),
        }
        assert!(matches!(
            undo(&slave, writeback_activity, true, Source::Desktop).unwrap(),
            UndoOutcome::Undone { reverted: 1, .. }
        ));
        let local = slave
            .get_tracks_by_persistent_ids(&["AAAABBBBCCCC0001".to_string()])
            .unwrap();
        assert_eq!(local[0].album.as_deref(), Some("Base Album"));
        // 母艦はそのまま。
        let master_tracks = client
            .writeback_tracks(&["AAAABBBBCCCC0001".to_string()])
            .await
            .unwrap();
        assert_eq!(master_tracks[0].album.as_deref(), Some("Master Album"));
        server.abort();
    }

    // ===== Key の手動上書き (keyCamelotUser) の三者マージ (#195) =====

    const KEY_PID: &str = "AAAABBBBCCCC0001";

    fn keyed(key: Option<&str>) -> Track {
        Track {
            key_camelot_user: key.map(str::to_string),
            ..track_fixture(KEY_PID, "Song")
        }
    }

    /// base / 手元 / 母艦の Key 上書きだけを変えた 1 曲で plan を作る。
    fn key_plan(
        base: Option<&str>,
        local: Option<&str>,
        master: Option<&str>,
        carries_key_override: bool,
    ) -> WritebackPlan {
        compute_plan(
            &LocalInput {
                tracks: vec![SyncedTrackSnapshot {
                    persistent_id: KEY_PID.to_string(),
                    base_meta: serde_json::to_string(&keyed(base)).unwrap(),
                    local: keyed(local),
                }],
                playlists: Vec::new(),
                selections: Vec::new(),
            },
            &RemoteInput {
                tracks: HashMap::from([(KEY_PID.to_string(), keyed(master))]),
                playlists: HashMap::new(),
                carries_key_override,
            },
        )
        .unwrap()
    }

    fn only_key_update(changes: &[TrackChange]) -> Option<&FieldUpdate> {
        assert!(changes.len() <= 1);
        let change = changes.first()?;
        assert_eq!(change.fields.len(), 1, "{change:?}");
        assert_eq!(change.fields[0].field, KEY_OVERRIDE_FIELD);
        Some(&change.fields[0])
    }

    #[test]
    fn key_override_local_only_change_is_pushed() {
        let plan = key_plan(None, Some("8A"), None, true);
        let push = only_key_update(&plan.track_changes).unwrap();
        assert_eq!(push.value, value("8A"));
        assert_eq!(push.previous, Value::Null);
        assert!(plan.pulls.is_empty() && plan.conflicts.is_empty());

        // 手元で別の値へ変えた。
        let plan = key_plan(Some("8A"), Some("9B"), Some("8A"), true);
        assert_eq!(
            only_key_update(&plan.track_changes).unwrap().value,
            value("9B")
        );
    }

    #[test]
    fn key_override_master_only_change_is_pulled() {
        let plan = key_plan(None, None, Some("8A"), true);
        let pull = only_key_update(&plan.pulls).unwrap();
        assert_eq!(pull.value, value("8A"));
        assert_eq!(pull.previous, Value::Null);
        assert!(plan.track_changes.is_empty() && plan.conflicts.is_empty());
    }

    #[test]
    fn key_override_same_change_on_both_sides_is_quiet() {
        let plan = key_plan(None, Some("8A"), Some("8A"), true);
        assert!(plan.track_changes.is_empty());
        assert!(plan.pulls.is_empty());
        assert!(plan.conflicts.is_empty());
        // 両側で解除した。
        let plan = key_plan(Some("8A"), None, None, true);
        assert!(plan.track_changes.is_empty() && plan.pulls.is_empty());
        assert!(plan.conflicts.is_empty());
    }

    #[test]
    fn key_override_conflict_goes_to_resolution() {
        let plan = key_plan(Some("8A"), Some("9A"), Some("10A"), true);
        assert!(plan.track_changes.is_empty() && plan.pulls.is_empty());
        assert_eq!(plan.conflicts.len(), 1);
        let conflict = &plan.conflicts[0];
        assert_eq!(conflict.field, KEY_OVERRIDE_FIELD);
        assert_eq!(conflict.local, value("9A"));
        assert_eq!(conflict.master, value("10A"));
        // Key 上書きは date_modified を進めないので新旧は判定しない (rating と同じ)。
        assert!(conflict.local_newer);
        assert!(!conflict.newer_known);

        // 片側は解除・片側は別の値も衝突。解決すれば null (解除) も送れる / 取り込める。
        let mut plan = key_plan(Some("8A"), None, Some("10A"), true);
        assert_eq!(plan.conflicts.len(), 1);
        resolve_conflicts(
            &mut plan,
            &[ConflictResolution {
                persistent_id: KEY_PID.to_string(),
                field: KEY_OVERRIDE_FIELD.to_string(),
                choose: ResolutionChoice::Local,
            }],
        )
        .unwrap();
        let push = only_key_update(&plan.track_changes).unwrap();
        assert_eq!(push.value, Value::Null);
        assert_eq!(push.previous, value("10A"));
    }

    /// 解除 (null へ戻す) も「変更」として伝わる。欠落と違い null は値として比べる。
    #[test]
    fn key_override_clear_propagates_both_ways() {
        let plan = key_plan(Some("8A"), None, Some("8A"), true);
        let push = only_key_update(&plan.track_changes).unwrap();
        assert_eq!(push.value, Value::Null);
        assert_eq!(push.previous, value("8A"));

        let plan = key_plan(Some("8A"), Some("8A"), None, true);
        let pull = only_key_update(&plan.pulls).unwrap();
        assert_eq!(pull.value, Value::Null);
        assert_eq!(pull.previous, value("8A"));
    }

    /// 旧版の母艦 (keyCamelotUser を送らない) では、欠落を「解除」と読まず項目ごと比べない。
    #[test]
    fn key_override_is_left_alone_for_masters_without_the_field() {
        for (base, local) in [
            (None, Some("8A")),
            (Some("8A"), Some("8A")),
            (Some("8A"), None),
        ] {
            let plan = key_plan(base, local, None, false);
            assert!(plan.track_changes.is_empty(), "{base:?} {local:?}");
            assert!(plan.pulls.is_empty(), "{base:?} {local:?}");
            assert!(plan.conflicts.is_empty(), "{base:?} {local:?}");
        }
        // 他の項目は従来どおり。
        let mut local = keyed(Some("8A"));
        local.rating = Some(100);
        let plan = compute_plan(
            &LocalInput {
                tracks: vec![SyncedTrackSnapshot {
                    persistent_id: KEY_PID.to_string(),
                    base_meta: serde_json::to_string(&keyed(None)).unwrap(),
                    local,
                }],
                playlists: Vec::new(),
                selections: Vec::new(),
            },
            &RemoteInput {
                tracks: HashMap::from([(KEY_PID.to_string(), keyed(None))]),
                playlists: HashMap::new(),
                carries_key_override: false,
            },
        )
        .unwrap();
        assert_eq!(plan.track_changes.len(), 1);
        assert_eq!(
            plan.track_changes[0]
                .fields
                .iter()
                .map(|field| field.field.as_str())
                .collect::<Vec<_>>(),
            vec!["rating"]
        );
    }

    /// 移行で keyCamelotUser を外した base_meta (欠落) は「上書きなし」として比べる。
    #[test]
    fn key_override_missing_from_base_meta_means_no_override() {
        let mut base = serde_json::to_value(keyed(None)).unwrap();
        base.as_object_mut().unwrap().remove(KEY_OVERRIDE_FIELD);
        let base_meta = base.to_string();
        let plan_with = |local: Option<&str>, master: Option<&str>| {
            compute_plan(
                &LocalInput {
                    tracks: vec![SyncedTrackSnapshot {
                        persistent_id: KEY_PID.to_string(),
                        base_meta: base_meta.clone(),
                        local: keyed(local),
                    }],
                    playlists: Vec::new(),
                    selections: Vec::new(),
                },
                &RemoteInput {
                    tracks: HashMap::from([(KEY_PID.to_string(), keyed(master))]),
                    playlists: HashMap::new(),
                    carries_key_override: true,
                },
            )
            .unwrap()
        };
        // 母艦だけの上書きは取り込む (以前は手元へ届いていなかった値)。
        let plan = plan_with(None, Some("8A"));
        assert_eq!(only_key_update(&plan.pulls).unwrap().value, value("8A"));
        assert!(plan.track_changes.is_empty());
        // 両側で違う値なら衝突。
        assert_eq!(plan_with(Some("9A"), Some("8A")).conflicts.len(), 1);
        // 未設定どうしは差分なし。
        let plan = plan_with(None, None);
        assert!(plan.track_changes.is_empty() && plan.pulls.is_empty());
        assert!(!has_local_changes(&base_meta, &keyed(None)).unwrap());
        assert!(has_local_changes(&base_meta, &keyed(Some("8A"))).unwrap());
    }

    #[test]
    fn key_override_blank_string_equals_no_override() {
        assert!(field_values_equal(
            KEY_OVERRIDE_FIELD,
            &value(""),
            &Value::Null
        ));
        assert!(!field_values_equal(
            KEY_OVERRIDE_FIELD,
            &value("8A"),
            &Value::Null
        ));
    }

    /// ワイヤ形式: 新しい Track JSON は keyCamelotUser を常に持ち (null 含む)、旧版の JSON
    /// (キー無し) も読める。母艦がキーを送るかは decode_tracks が覚える。
    #[test]
    fn key_override_wire_format_and_old_peer_detection() {
        let json = serde_json::to_value(keyed(None)).unwrap();
        assert_eq!(json.get(KEY_OVERRIDE_FIELD), Some(&Value::Null));
        let json = serde_json::to_value(keyed(Some("8A"))).unwrap();
        assert_eq!(json[KEY_OVERRIDE_FIELD], value("8A"));
        let mut old = json.clone();
        old.as_object_mut().unwrap().remove(KEY_OVERRIDE_FIELD);
        // 旧ピアが知らないキー (例: 将来の項目) があっても読める。
        old.as_object_mut()
            .unwrap()
            .insert("someFutureField".to_string(), value(1));

        let client = MasterClient::unauthenticated("http://127.0.0.1:1").unwrap();
        assert!(!client.carries_key_override(), "未観測は運ばない扱い");
        let tracks = client.decode_tracks(vec![json.clone()]).unwrap();
        assert_eq!(tracks[0].key_camelot_user.as_deref(), Some("8A"));
        assert!(client.carries_key_override());
        let null_key = serde_json::to_value(keyed(None)).unwrap();
        client.decode_tracks(vec![null_key]).unwrap();
        assert!(
            client.carries_key_override(),
            "null は「上書きなし」で、欠落ではない"
        );

        let old_client = MasterClient::unauthenticated("http://127.0.0.1:1").unwrap();
        let tracks = old_client.decode_tracks(vec![old.clone()]).unwrap();
        assert_eq!(tracks[0].key_camelot_user, None);
        assert!(!old_client.carries_key_override());
        // 一度欠落を見たら、後でキー付きを見ても戻さない。clone (同じ母艦) とも共有する。
        let shared = old_client.clone();
        shared.decode_tracks(vec![json]).unwrap();
        assert!(!old_client.carries_key_override());
    }

    /// ファイルから読んだキーは利用者の編集ではないので、母艦と違っても確認画面に出さず、退避の判定でも手元の変更に
    /// 数えない。ワイヤ形式では常に出て (null 含む)、旧版の JSON (項目なし) も読める。
    #[test]
    fn file_key_is_on_the_wire_but_never_in_the_plan() {
        let with = |key: Option<&str>| Track {
            key_camelot_file: key.map(str::to_string),
            ..track_fixture(KEY_PID, "Song")
        };
        let json = |key| serde_json::to_value(with(key)).unwrap();
        assert_eq!(json(None).get("keyCamelotFile"), Some(&Value::Null));
        assert_eq!(json(Some("5A"))["keyCamelotFile"], value("5A"));
        let mut old = json(Some("5A"));
        old.as_object_mut().unwrap().remove("keyCamelotFile");
        let read: Track = serde_json::from_value(old).unwrap();
        assert_eq!(read.key_camelot_file, None);

        for (base, local, master) in [
            (None, Some("5A"), None),
            (None, None, Some("5A")),
            (Some("5A"), Some("6A"), Some("7A")),
        ] {
            let base_meta = json(base).to_string();
            assert!(!has_local_changes(&base_meta, &with(local)).unwrap());
            let plan = compute_plan(
                &LocalInput {
                    tracks: vec![SyncedTrackSnapshot {
                        persistent_id: KEY_PID.to_string(),
                        base_meta,
                        local: with(local),
                    }],
                    playlists: Vec::new(),
                    selections: Vec::new(),
                },
                &RemoteInput {
                    tracks: HashMap::from([(KEY_PID.to_string(), with(master))]),
                    playlists: HashMap::new(),
                    carries_key_override: true,
                },
            )
            .unwrap();
            assert!(plan.track_changes.is_empty() && plan.pulls.is_empty());
            assert!(plan.conflicts.is_empty());
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn router_writeback_carries_key_override_both_ways() {
        let master_dir = tempfile::tempdir().unwrap();
        let media_dir = master_dir.path().join("media");
        std::fs::create_dir_all(&media_dir).unwrap();
        let master = Database::open(master_dir.path()).unwrap();
        for (track_id, pid, key) in [
            (1, "AAAABBBBCCCC0001", Some("8A")),
            (2, "AAAABBBBCCCC0002", None),
        ] {
            let path = media_dir.join(format!("{track_id}.mp3"));
            std::fs::write(&path, format!("ID3-key-{track_id}")).unwrap();
            master
                .conn
                .execute(
                    "INSERT INTO tracks
                        (track_id, persistent_id, name, rating, date_modified, key_camelot_user,
                         location_raw, location_path, track_type, file_exists)
                     VALUES (?1, ?2, ?2, 60, '2026-07-20T00:00:00Z', ?3, ?4, ?5, 'File', 1)",
                    params![
                        track_id,
                        pid,
                        key,
                        url::Url::from_file_path(&path).unwrap().to_string(),
                        path.to_string_lossy(),
                    ],
                )
                .unwrap();
        }
        master
            .conn
            .execute_batch(
                "INSERT INTO playlists
                    (playlist_id, persistent_id, name, is_folder, is_smart, is_user_created)
                 VALUES (10, '111122223333BBBB', 'Keys', 0, 0, 1);
                 INSERT INTO playlist_tracks (playlist_id, track_id, sort_index)
                 VALUES (10, 1, 0), (10, 2, 1);",
            )
            .unwrap();
        master.set_state("server_id", "KEYMASTER0000001").unwrap();
        drop(master);

        let app = api::router(ApiState {
            ctx: crate::app_ctx::AppCtx::for_test(master_dir.path()),
            library_coalescer: Default::default(),
            analyzer: None,
            now_playing: None,
            desktop: None,
            tokens: ValidTokens::default(),
            pairings: PairingRegistry::default(),
            cast_tickets: Default::default(),
            held_changes: Default::default(),
            shutdown: Default::default(),
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let slave_dir = tempfile::tempdir().unwrap();
        let slave = Database::open(slave_dir.path()).unwrap();
        let source = slave
            .upsert_sync_source(
                "KEYMASTER0000001",
                Some("Key Master"),
                &format!("http://{address}"),
                "sync-token",
            )
            .unwrap();
        let provisioned = super::super::provision(
            slave,
            source.clone(),
            vec!["111122223333BBBB".to_string()],
            slave_dir.path().join("library"),
            |_| {},
        )
        .await
        .unwrap();
        assert!(
            provisioned.failures.is_empty(),
            "{:?}",
            provisioned.failures
        );

        let pids = [
            "AAAABBBBCCCC0001".to_string(),
            "AAAABBBBCCCC0002".to_string(),
        ];
        let slave_keys = || {
            Database::open(slave_dir.path())
                .unwrap()
                .get_tracks_by_persistent_ids(&pids)
                .unwrap()
                .into_iter()
                .map(|track| track.key_camelot_user)
                .collect::<Vec<_>>()
        };
        let client = MasterClient::from_source(&source).unwrap();
        let master_keys = || {
            let client = client.clone();
            let pids = pids.to_vec();
            async move {
                client
                    .writeback_tracks(&pids)
                    .await
                    .unwrap()
                    .into_iter()
                    .map(|track| track.key_camelot_user)
                    .collect::<Vec<_>>()
            }
        };
        // 取り寄せで母艦の上書きも手元へ入る (解析値としてではなく上書きとして)。
        assert_eq!(slave_keys(), vec![Some("8A".to_string()), None]);
        let slave = Database::open(slave_dir.path()).unwrap();
        let local = slave.get_tracks_by_persistent_ids(&pids).unwrap();
        assert!(slave.get_analysis(local[0].track_id).unwrap().is_none());

        // 手元で 1 曲目を解除・2 曲目を上書き → 母艦へ送る (解除は null で届く)。
        for (track_id, key) in [(local[0].track_id, None), (local[1].track_id, Some("3b"))] {
            slave
                .update_track(
                    track_id,
                    &crate::db::tracks::CheckedTrackEdit::new(&TrackEdit {
                        key_camelot_user: Some(key.map(str::to_string)),
                        ..TrackEdit::default()
                    })
                    .unwrap(),
                )
                .unwrap();
        }
        drop(slave);
        let planned = plan(
            Database::open(slave_dir.path()).unwrap(),
            source.clone(),
            |_| {},
        )
        .await
        .unwrap();
        assert!(planned.conflicts.is_empty() && planned.pulls.is_empty());
        assert_eq!(planned.track_changes.len(), 2);
        let mut journal = Journal::new(crate::library::activity::Source::Sync, None);
        let summary = apply_recorded(
            Database::open(slave_dir.path()).unwrap(),
            source.clone(),
            planned.plan_id,
            Vec::new(),
            &mut journal,
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(summary.pushed, 2);
        assert!(summary.failures.is_empty(), "{:?}", summary.failures);
        assert_eq!(master_keys().await, vec![None, Some("3B".to_string())]);
        let recorded = journal
            .commit(&Database::open(slave_dir.path()).unwrap())
            .unwrap();
        let row = Database::open(slave_dir.path())
            .unwrap()
            .get_activity(recorded.id)
            .unwrap()
            .unwrap();
        assert_eq!(row.source, "sync");
        assert!(row.payload.contains("keyCamelotUser"), "{}", row.payload);
        // 送った後は差分なし (base_meta が母艦の応答で進む)。
        let again = plan(
            Database::open(slave_dir.path()).unwrap(),
            source.clone(),
            |_| {},
        )
        .await
        .unwrap();
        assert!(again.track_changes.is_empty() && again.pulls.is_empty());
        assert!(again.conflicts.is_empty());

        // 母艦で 1 曲目を上書き・2 曲目を解除 → 手元へ取り込む。
        let master = Database::open(master_dir.path()).unwrap();
        for (track_id, key) in [(1, Some("10B")), (2, None)] {
            master
                .update_track(
                    track_id,
                    &crate::db::tracks::CheckedTrackEdit::new(&TrackEdit {
                        key_camelot_user: Some(key.map(str::to_string)),
                        ..TrackEdit::default()
                    })
                    .unwrap(),
                )
                .unwrap();
        }
        drop(master);
        let planned = plan(
            Database::open(slave_dir.path()).unwrap(),
            source.clone(),
            |_| {},
        )
        .await
        .unwrap();
        assert!(planned.track_changes.is_empty() && planned.conflicts.is_empty());
        assert_eq!(planned.pulls.len(), 2);
        let mut journal = Journal::new(crate::library::activity::Source::Sync, None);
        let summary = apply_recorded(
            Database::open(slave_dir.path()).unwrap(),
            source.clone(),
            planned.plan_id,
            Vec::new(),
            &mut journal,
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(summary.pulled, 2);
        assert_eq!(slave_keys(), vec![Some("10B".to_string()), None]);
        // 取り込んだ上書きは操作履歴 (出所 sync) に残り、通常の編集と同じく戻せる。
        let recorded = journal
            .commit(&Database::open(slave_dir.path()).unwrap())
            .unwrap();
        assert!(recorded.undoable);
        use crate::library::activity::{undo, Source, UndoOutcome};
        assert!(matches!(
            undo(
                &Database::open(slave_dir.path()).unwrap(),
                recorded.id,
                false,
                Source::Desktop
            )
            .unwrap(),
            UndoOutcome::Undone { reverted: 2, .. }
        ));
        assert_eq!(slave_keys(), vec![None, Some("3B".to_string())]);

        // 両側で別の値 → 衝突。母艦を選べば手元へ取り込む。
        let master = Database::open(master_dir.path()).unwrap();
        master
            .update_track(
                2,
                &crate::db::tracks::CheckedTrackEdit::new(&TrackEdit {
                    key_camelot_user: Some(Some("4A".to_string())),
                    ..TrackEdit::default()
                })
                .unwrap(),
            )
            .unwrap();
        drop(master);
        let planned = plan(
            Database::open(slave_dir.path()).unwrap(),
            source.clone(),
            |_| {},
        )
        .await
        .unwrap();
        let conflict = planned
            .conflicts
            .iter()
            .find(|conflict| conflict.persistent_id == "AAAABBBBCCCC0002")
            .unwrap();
        assert_eq!(conflict.field, KEY_OVERRIDE_FIELD);
        assert_eq!(conflict.local, value("3B"));
        assert_eq!(conflict.master, value("4A"));

        server.abort();
    }
}

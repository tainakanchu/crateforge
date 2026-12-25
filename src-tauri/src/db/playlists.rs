use std::collections::{HashMap, HashSet};

use rusqlite::{params, OptionalExtension, Result};

use super::Database;
use crate::itunes_xml::parser::RawPlaylist;
use crate::models::{Playlist, SmartCriteria, Track};

/// スマートプレイリストの曲目を直接編集しようとしたときのエラー (コマンド / API 共通)。
/// 曲目は条件のライブ評価で決まり、`playlist_tracks` に書いても無視されるため拒否する。
pub const SMART_PLAYLIST_EDIT_ERROR: &str =
    "スマートプレイリストの曲目は条件で決まるため、曲の追加・削除・並べ替えはできません";

/// 階層操作 (プレイリストルールの upsert) 用のプレイリスト行。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaylistNode {
    pub playlist_id: i64,
    pub persistent_id: Option<String>,
    pub parent_persistent_id: Option<String>,
    pub name: String,
    pub is_folder: bool,
    pub sort_order: i64,
}

/// プレイリスト曲順の全置換結果。入力不備もトランザクション内で判定する。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplacePlaylistTracksResult {
    Replaced,
    PlaylistNotFound,
    TrackNotFound(i64),
}

impl Database {
    /// XML プレイリストを persistent_id 優先・名前/親 PID 補助でマージし、track_id を解決する。
    pub fn insert_playlist(
        &self,
        raw: &RawPlaylist,
        sort_order: i64,
        track_id_map: &HashMap<i64, i64>,
        imported_persistent_ids: &mut HashSet<String>,
        claimed_playlist_ids: &mut HashSet<i64>,
    ) -> Result<()> {
        let xml_playlist_id = raw.get_int("Playlist ID").unwrap_or(0);

        let distinguished = raw.get_int("Distinguished Kind");
        let master = raw.get_bool("Master");
        if master || distinguished.is_some() {
            return Ok(());
        }

        let supplied_persistent_id = raw
            .get_str("Playlist Persistent ID")
            .filter(|id| !id.is_empty());
        let mut matched_playlist_id = if let Some(persistent_id) = supplied_persistent_id {
            if imported_persistent_ids.insert(persistent_id.to_string()) {
                let candidate = self
                    .conn
                    .query_row(
                        "SELECT playlist_id FROM playlists WHERE persistent_id = ?1",
                        [persistent_id],
                        |row| row.get(0),
                    )
                    .optional()?;
                candidate.filter(|playlist_id| !claimed_playlist_ids.contains(playlist_id))
            } else {
                None
            }
        } else {
            None
        };

        // PID が欠損・重複・未一致なら、未使用の XML 由来 playlist を名前と親 PID で照合する。
        if matched_playlist_id.is_none() {
            let name = raw.get_str("Name").unwrap_or("Untitled");
            let parent_persistent_id = raw.get_str("Parent Persistent ID");
            let mut stmt = self.conn.prepare(
                "SELECT playlist_id FROM playlists
                 WHERE name = ?1
                   AND parent_persistent_id IS ?2
                   AND is_user_created = 0
                 ORDER BY playlist_id",
            )?;
            let mut rows = stmt.query(params![name, parent_persistent_id])?;
            while let Some(row) = rows.next()? {
                let playlist_id = row.get::<_, i64>(0)?;
                if !claimed_playlist_ids.contains(&playlist_id) {
                    matched_playlist_id = Some(playlist_id);
                    break;
                }
            }
        }

        let playlist_id = if let Some(playlist_id) = matched_playlist_id {
            claimed_playlist_ids.insert(playlist_id);
            // is_smart/is_user_created/smart_criteria はローカル値を維持する。
            self.conn.execute(
                "UPDATE playlists
                 SET parent_persistent_id = ?1, name = ?2, is_folder = ?3, sort_order = ?4
                 WHERE playlist_id = ?5",
                params![
                    raw.get_str("Parent Persistent ID"),
                    raw.get_str("Name").unwrap_or("Untitled"),
                    raw.get_bool("Folder") as i32,
                    sort_order,
                    playlist_id,
                ],
            )?;
            self.conn.execute(
                "DELETE FROM playlist_tracks WHERE playlist_id = ?1",
                [playlist_id],
            )?;
            playlist_id
        } else {
            let mut attempt = 0;
            loop {
                let playlist_id: i64 = if self.conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM playlists WHERE playlist_id = ?1)",
                    [xml_playlist_id],
                    |row| row.get(0),
                )? {
                    self.conn.query_row(
                        "SELECT COALESCE(MAX(playlist_id), 0) + 1 FROM playlists",
                        [],
                        |row| row.get(0),
                    )?
                } else {
                    xml_playlist_id
                };
                let persistent_id = super::persistent_id_for_insert(
                    &self.conn,
                    "playlists",
                    supplied_persistent_id,
                    (playlist_id as u64) << 32,
                )?;

                match self.conn.execute(
                    // is_smart は 0 で入れ、iTunes の Smart Criteria を変換・保存できた行だけ
                    // 取り込み後のパス (itunes_xml::smart_restore) が 1 にする。
                    "INSERT INTO playlists (playlist_id, persistent_id, parent_persistent_id, name, is_folder, is_smart, is_user_created, sort_order)
                     VALUES (?1, ?2, ?3, ?4, ?5, 0, 0, ?6)",
                    params![
                        playlist_id,
                        persistent_id,
                        raw.get_str("Parent Persistent ID"),
                        raw.get_str("Name").unwrap_or("Untitled"),
                        raw.get_bool("Folder") as i32,
                        sort_order,
                    ],
                ) {
                    Ok(_) => {
                        claimed_playlist_ids.insert(playlist_id);
                        break playlist_id;
                    }
                    Err(err) if super::should_retry_constraint(&err, attempt) => {
                        attempt += 1;
                    }
                    Err(err) => return Err(err),
                }
            }
        };

        let mut skipped_refs = 0usize;
        for (idx, xml_track_id) in raw.track_ids.iter().enumerate() {
            if let Some(track_id) = track_id_map.get(xml_track_id) {
                self.conn.execute(
                    "INSERT INTO playlist_tracks (playlist_id, track_id, sort_index) VALUES (?1, ?2, ?3)",
                    params![playlist_id, track_id, idx as i64],
                )?;
            } else {
                skipped_refs += 1;
            }
        }
        if skipped_refs > 0 {
            crate::elog!(
                "Warning: playlist '{}' skipped {} track reference(s) missing from the import",
                raw.get_str("Name").unwrap_or("Untitled"),
                skipped_refs
            );
        }

        Ok(())
    }

    pub fn get_playlists(&self) -> Result<Vec<Playlist>> {
        let mut stmt = self.conn.prepare(
            "SELECT p.id, p.playlist_id, p.persistent_id, p.parent_persistent_id,
                    p.name, p.is_folder, p.is_smart, p.is_user_created,
                    (SELECT COUNT(*) FROM playlist_tracks pt WHERE pt.playlist_id = p.playlist_id) as track_count
             FROM playlists p ORDER BY p.sort_order, p.name",
        )?;

        let rows = stmt.query_map([], |row| {
            Ok(Playlist {
                id: row.get(0)?,
                playlist_id: row.get(1)?,
                persistent_id: row.get(2)?,
                parent_persistent_id: row.get(3)?,
                name: row.get(4)?,
                is_folder: row.get::<_, i32>(5)? != 0,
                is_smart: row.get::<_, i32>(6)? != 0,
                is_user_created: row.get::<_, i32>(7)? != 0,
                track_count: row.get(8)?,
            })
        })?;

        rows.collect()
    }

    pub fn get_playlist(&self, playlist_id: i64) -> Result<Option<Playlist>> {
        self.conn
            .query_row(
                "SELECT p.id, p.playlist_id, p.persistent_id, p.parent_persistent_id,
                        p.name, p.is_folder, p.is_smart, p.is_user_created,
                        (SELECT COUNT(*) FROM playlist_tracks pt WHERE pt.playlist_id = p.playlist_id) as track_count
                 FROM playlists p
                 WHERE p.playlist_id = ?1",
                params![playlist_id],
                |row| {
                    Ok(Playlist {
                        id: row.get(0)?,
                        playlist_id: row.get(1)?,
                        persistent_id: row.get(2)?,
                        parent_persistent_id: row.get(3)?,
                        name: row.get(4)?,
                        is_folder: row.get::<_, i32>(5)? != 0,
                        is_smart: row.get::<_, i32>(6)? != 0,
                        is_user_created: row.get::<_, i32>(7)? != 0,
                        track_count: row.get(8)?,
                    })
                },
            )
            .optional()
    }

    pub fn get_playlist_by_persistent_id(&self, persistent_id: &str) -> Result<Option<Playlist>> {
        self.conn
            .query_row(
                "SELECT p.id, p.playlist_id, p.persistent_id, p.parent_persistent_id,
                        p.name, p.is_folder, p.is_smart, p.is_user_created,
                        (SELECT COUNT(*) FROM playlist_tracks pt WHERE pt.playlist_id = p.playlist_id) as track_count
                 FROM playlists p
                 WHERE p.persistent_id = ?1",
                [persistent_id],
                |row| {
                    Ok(Playlist {
                        id: row.get(0)?,
                        playlist_id: row.get(1)?,
                        persistent_id: row.get(2)?,
                        parent_persistent_id: row.get(3)?,
                        name: row.get(4)?,
                        is_folder: row.get::<_, i32>(5)? != 0,
                        is_smart: row.get::<_, i32>(6)? != 0,
                        is_user_created: row.get::<_, i32>(7)? != 0,
                        track_count: row.get(8)?,
                    })
                },
            )
            .optional()
    }

    pub fn get_playlist_tracks(
        &self,
        playlist_id: i64,
        limit: i64,
        offset: i64,
        sort_field: Option<&str>,
        sort_order: Option<&str>,
    ) -> Result<Vec<Track>> {
        self.get_playlist_tracks_filtered(playlist_id, None, limit, offset, sort_field, sort_order)
    }

    /// プレイリスト内検索つきのトラック取得。`query` が Some のときは、ライブラリ検索と
    /// **同じ DSL** (フリーテキスト + `artist:` `bpm:` `key:compat:` などのフィールド指定) で
    /// プレイリストの中だけを絞り込む。None なら従来どおり全曲を返す。
    /// スマートプレイリスト (criteria あり) はライブ評価の結果を返す。
    pub fn get_playlist_tracks_filtered(
        &self,
        playlist_id: i64,
        query: Option<&str>,
        limit: i64,
        offset: i64,
        sort_field: Option<&str>,
        sort_order: Option<&str>,
    ) -> Result<Vec<Track>> {
        if self.get_smart_criteria(playlist_id)?.is_some() {
            return self.get_smart_playlist_tracks_filtered(
                playlist_id,
                query,
                limit,
                offset,
                sort_field,
                sort_order,
            );
        }
        self.get_static_playlist_tracks_filtered(
            playlist_id,
            query,
            limit,
            offset,
            sort_field,
            sort_order,
        )
    }

    /// `playlist_tracks` の静的メンバーを全件 (sort_index 順) 返す。スマートでも評価しない。
    pub fn get_static_playlist_tracks(&self, playlist_id: i64) -> Result<Vec<Track>> {
        self.get_static_playlist_tracks_filtered(playlist_id, None, i64::MAX, 0, None, None)
    }

    /// プレイリストのメンバー (track_id) を順に返す。スマートプレイリストはライブ評価
    /// (criteria の並び + limit) の結果、それ以外は `playlist_tracks` の sort_index 順。
    pub fn get_playlist_track_ids(&self, playlist_id: i64) -> Result<Vec<i64>> {
        if self.get_smart_criteria(playlist_id)?.is_some() {
            return self.playlist_resolver()?.track_ids(playlist_id);
        }
        self.get_static_playlist_track_ids(playlist_id)
    }

    /// `playlist_tracks` の静的メンバーを読む (criteria の有無を見ない)。
    /// スマート側のフォールバックからはこちらを呼び、相互再帰を避ける。
    fn get_static_playlist_tracks_filtered(
        &self,
        playlist_id: i64,
        query: Option<&str>,
        limit: i64,
        offset: i64,
        sort_field: Option<&str>,
        sort_order: Option<&str>,
    ) -> Result<Vec<Track>> {
        // ID 先行 (ライブラリの一覧と同じ理由。docs/library-list/design.md §3)。
        let ids = self.static_playlist_ordered_ids(playlist_id, query, sort_field, sort_order)?;
        self.get_tracks_by_ids(super::list_cache::page(&ids, limit, offset))
    }

    /// 通常プレイリストの一覧の track_id を表示順で全件返す (プロセス内キャッシュつき)。
    /// ページ取得と ID 列はどちらもここを通す。
    /// 手動順は sort_index → rowid で一意にする (同じ sort_index の行があっても並びが揺れない)。
    fn static_playlist_ordered_ids(
        &self,
        playlist_id: i64,
        query: Option<&str>,
        sort_field: Option<&str>,
        sort_order: Option<&str>,
    ) -> Result<std::sync::Arc<Vec<i64>>> {
        let query = query.map(str::trim).filter(|q| !q.is_empty());
        let list = format!(
            "playlist\u{1f}{playlist_id}\u{1f}{query:?}\u{1f}{sort_field:?}\u{1f}{sort_order:?}\u{1f}{}",
            self.search_fold_level().as_str()
        );
        self.cached_list_ids(&list, || {
            let order_by = super::tracks::build_order_by(
                sort_field,
                sort_order,
                "t.",
                "pt.sort_index ASC, pt.rowid ASC",
            );
            let (filter_sql, binds) = self.static_playlist_filter(playlist_id, query);
            let sql = format!(
                "SELECT t.track_id FROM tracks t
                 INNER JOIN playlist_tracks pt ON t.track_id = pt.track_id
                 WHERE {filter_sql}
                 ORDER BY {order_by}"
            );
            let mut stmt = self.conn.prepare(&sql)?;
            let rows = stmt.query_map(rusqlite::params_from_iter(binds.iter()), |r| r.get(0))?;
            rows.collect()
        })
    }

    /// 通常プレイリストの曲の WHERE 句 (`tracks t JOIN playlist_tracks pt` 用) とバインド値。
    /// `query` があればライブラリ検索と同じ DSL でプレイリストの中だけを絞る。
    ///
    /// ページ取得・件数・ID 列はすべてここを通す (`docs/library-list/design.md` §3)。
    fn static_playlist_filter(
        &self,
        playlist_id: i64,
        query: Option<&str>,
    ) -> (String, Vec<rusqlite::types::Value>) {
        use rusqlite::types::Value;
        // 検索句は tracks 側の別名 "t." で組み立てる (JOIN しているので修飾が必要)。
        let (clauses, mut bind) = match query.map(str::trim).filter(|q| !q.is_empty()) {
            Some(q) => super::tracks::build_search_clauses(q, self.search_fold_level(), "t."),
            None => (Vec::new(), Vec::new()),
        };
        let mut sql = "pt.playlist_id = ?".to_string();
        for clause in &clauses {
            sql.push_str(" AND ");
            sql.push_str(clause);
        }
        let mut all_binds: Vec<Value> = vec![Value::Integer(playlist_id)];
        all_binds.append(&mut bind);
        (sql, all_binds)
    }

    /// プレイリストの一覧の件数 ([`Self::get_playlist_tracks_filtered`] の全ページぶん)。
    /// 同じ曲が複数回入っていれば、その回数ぶん数える (一覧の行数と一致させる)。
    pub fn count_playlist_tracks_filtered(
        &self,
        playlist_id: i64,
        query: Option<&str>,
    ) -> Result<i64> {
        if let Some(ids) = self.smart_playlist_ordered_ids(playlist_id, query, None, None)? {
            return Ok(ids.len() as i64);
        }
        let (filter_sql, binds) = self.static_playlist_filter(playlist_id, query);
        self.conn.query_row(
            &format!(
                "SELECT COUNT(*) FROM tracks t
                 INNER JOIN playlist_tracks pt ON t.track_id = pt.track_id
                 WHERE {filter_sql}"
            ),
            rusqlite::params_from_iter(binds.iter()),
            |r| r.get(0),
        )
    }

    /// プレイリストの一覧の track_id を表示順 (ページ取得と同じ並び) で全件返す。
    /// [`Self::get_playlist_track_ids`] (並び・検索なしのメンバー) と違い、UI の並び替えと
    /// プレイリスト内検索を反映する。
    pub fn get_playlist_track_ids_filtered(
        &self,
        playlist_id: i64,
        query: Option<&str>,
        sort_field: Option<&str>,
        sort_order: Option<&str>,
    ) -> Result<Vec<i64>> {
        if let Some(ids) =
            self.smart_playlist_ordered_ids(playlist_id, query, sort_field, sort_order)?
        {
            return Ok(ids.to_vec());
        }
        self.static_playlist_ordered_ids(playlist_id, query, sort_field, sort_order)
            .map(|ids| ids.to_vec())
    }

    /// `playlist_tracks` に保存された静的メンバー (sort_index 順)。スマートプレイリストでも
    /// 評価せず保存行をそのまま返す (曲目を書き戻す同期経路など、編集可能な実体が要る所で使う)。
    pub fn get_static_playlist_track_ids(&self, playlist_id: i64) -> Result<Vec<i64>> {
        let mut stmt = self.conn.prepare(
            "SELECT track_id FROM playlist_tracks WHERE playlist_id = ?1 ORDER BY sort_index ASC",
        )?;
        let rows = stmt.query_map(params![playlist_id], |row| row.get::<_, i64>(0))?;
        rows.collect()
    }

    fn next_playlist_id(&self) -> Result<i64> {
        let max: Option<i64> =
            self.conn
                .query_row("SELECT MAX(playlist_id) FROM playlists", [], |r| r.get(0))?;
        Ok(max.unwrap_or(0) + 1)
    }

    pub fn create_playlist(
        &self,
        name: &str,
        parent_persistent_id: Option<&str>,
        is_folder: bool,
    ) -> Result<Playlist> {
        let sort_order: i64 = self.conn.query_row(
            "SELECT COALESCE(MAX(sort_order), 0) + 1 FROM playlists",
            [],
            |r| r.get(0),
        )?;

        let mut attempt = 0;
        let (playlist_id, persistent_id) = loop {
            let playlist_id = self.next_playlist_id()?;
            let persistent_id = super::generate_unique_persistent_id(
                &self.conn,
                "playlists",
                (playlist_id as u64) << 32,
            )?;
            match self.conn.execute(
                "INSERT INTO playlists (playlist_id, persistent_id, parent_persistent_id, name, is_folder, is_smart, is_user_created, sort_order)
                 VALUES (?1, ?2, ?3, ?4, ?5, 0, 1, ?6)",
                params![
                    playlist_id,
                    persistent_id,
                    parent_persistent_id,
                    name,
                    is_folder as i32,
                    sort_order,
                ],
            ) {
                Ok(_) => break (playlist_id, persistent_id),
                Err(err) if super::should_retry_constraint(&err, attempt) => {
                    attempt += 1;
                }
                Err(err) => return Err(err),
            }
        };

        Ok(Playlist {
            id: 0,
            playlist_id,
            persistent_id: Some(persistent_id),
            parent_persistent_id: parent_persistent_id.map(String::from),
            name: name.to_string(),
            is_folder,
            is_smart: false,
            is_user_created: true,
            track_count: 0,
        })
    }

    /// federation WRITE-BACK 用。指定 PID が既にあれば既存行を成功として返す。
    pub fn create_playlist_with_persistent_id(
        &self,
        name: &str,
        parent_persistent_id: Option<&str>,
        is_folder: bool,
        persistent_id: &str,
    ) -> Result<(Playlist, bool)> {
        if let Some(existing) = self.get_playlist_by_persistent_id(persistent_id)? {
            return Ok((existing, false));
        }
        let sort_order: i64 = self.conn.query_row(
            "SELECT COALESCE(MAX(sort_order), 0) + 1 FROM playlists",
            [],
            |row| row.get(0),
        )?;
        let mut attempt = 0;
        loop {
            let playlist_id = self.next_playlist_id()?;
            match self.conn.execute(
                "INSERT INTO playlists
                    (playlist_id, persistent_id, parent_persistent_id, name, is_folder,
                     is_smart, is_user_created, sort_order)
                 VALUES (?1, ?2, ?3, ?4, ?5, 0, 1, ?6)",
                params![
                    playlist_id,
                    persistent_id,
                    parent_persistent_id,
                    name,
                    is_folder as i32,
                    sort_order,
                ],
            ) {
                Ok(_) => {
                    let playlist = self
                        .get_playlist(playlist_id)?
                        .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
                    return Ok((playlist, true));
                }
                Err(err) if super::should_retry_constraint(&err, attempt) => {
                    if let Some(existing) = self.get_playlist_by_persistent_id(persistent_id)? {
                        return Ok((existing, false));
                    }
                    attempt += 1;
                }
                Err(err) => {
                    if let Some(existing) = self.get_playlist_by_persistent_id(persistent_id)? {
                        return Ok((existing, false));
                    }
                    return Err(err);
                }
            }
        }
    }

    pub fn rename_playlist(&self, playlist_id: i64, name: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE playlists SET name = ?1 WHERE playlist_id = ?2",
            params![name, playlist_id],
        )?;
        Ok(())
    }

    /// プレイリスト (またはフォルダ) を 1 つ削除する。フォルダの中身 (直下の子) は消さず、
    /// 削除したフォルダの親へ繰り上げる (トップレベルのフォルダならルートへ)。
    /// 中身ごと消すときは [`Database::delete_playlist_subtree`] を使う。
    pub fn delete_playlist(&self, playlist_id: i64) -> Result<()> {
        let row: Option<(Option<String>, Option<String>)> = self
            .conn
            .query_row(
                "SELECT persistent_id, parent_persistent_id FROM playlists WHERE playlist_id = ?1",
                params![playlist_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;

        if let Some((Some(pid), parent)) = row {
            let parent = parent.filter(|p| !p.is_empty() && *p != pid);
            self.conn.execute(
                "UPDATE playlists SET parent_persistent_id = ?1 WHERE parent_persistent_id = ?2",
                params![parent, pid],
            )?;
        }

        self.conn.execute(
            "DELETE FROM playlist_tracks WHERE playlist_id = ?1",
            params![playlist_id],
        )?;
        self.conn.execute(
            "DELETE FROM playlists WHERE playlist_id = ?1",
            params![playlist_id],
        )?;
        Ok(())
    }

    pub fn add_tracks_to_playlist(&self, playlist_id: i64, track_ids: &[i64]) -> Result<usize> {
        let next_index: i64 = self.conn.query_row(
            "SELECT COALESCE(MAX(sort_index), -1) + 1 FROM playlist_tracks WHERE playlist_id = ?1",
            params![playlist_id],
            |r| r.get(0),
        )?;

        let mut added = 0usize;
        for (i, tid) in track_ids.iter().enumerate() {
            self.conn.execute(
                "INSERT INTO playlist_tracks (playlist_id, track_id, sort_index) VALUES (?1, ?2, ?3)",
                params![playlist_id, tid, next_index + i as i64],
            )?;
            added += 1;
        }
        Ok(added)
    }

    pub fn remove_track_from_playlist(&self, playlist_id: i64, track_id: i64) -> Result<()> {
        // 同一トラックが複数回入っている場合は最小 sort_index の 1 行のみ削除し、後ろを詰める。
        self.remove_tracks_from_playlist(playlist_id, &[track_id])?;
        Ok(())
    }

    /// 複数曲をまとめてプレイリストから外す (1 トランザクション)。
    ///
    /// 意味は `track_ids` の順に `remove_track_from_playlist` を呼ぶのと同じ:
    /// ID 1 つにつき、その曲の最小 sort_index の 1 行だけを削除し、後ろを詰める
    /// (同じ ID を 2 回渡せば 2 つ目の出現も外れる)。入っていない ID は無視する。
    /// 詰め直しは最後に 1 回だけ行い、既存の sort_index の飛びはそのまま保つ。
    /// 実際に削除した行数を返す。
    pub fn remove_tracks_from_playlist(
        &self,
        playlist_id: i64,
        track_ids: &[i64],
    ) -> Result<usize> {
        let tx = self.conn.unchecked_transaction()?;
        // 削除した行の (元の) sort_index。詰め直しの量を数えるのに使う。
        let mut removed: Vec<i64> = Vec::new();
        {
            let mut pick = tx.prepare(
                "SELECT rowid, sort_index FROM playlist_tracks
                 WHERE playlist_id = ?1 AND track_id = ?2
                 ORDER BY sort_index, rowid LIMIT 1",
            )?;
            // sort_index が重複していても対象の 1 行だけを消すよう rowid で削除する。
            let mut del = tx.prepare("DELETE FROM playlist_tracks WHERE rowid = ?1")?;
            for tid in track_ids {
                let hit: Option<(i64, i64)> = pick
                    .query_row(params![playlist_id, tid], |r| Ok((r.get(0)?, r.get(1)?)))
                    .optional()?;
                let Some((rowid, sort_index)) = hit else {
                    continue;
                };
                del.execute(params![rowid])?;
                removed.push(sort_index);
            }
        }
        if removed.is_empty() {
            return Ok(0);
        }
        removed.sort_unstable();
        {
            // 残った各行を「自分より前で消えた行の数」だけ前へ詰める。
            let mut sel = tx.prepare(
                "SELECT rowid, sort_index FROM playlist_tracks
                 WHERE playlist_id = ?1 AND sort_index > ?2",
            )?;
            let rows = sel
                .query_map(params![playlist_id, removed[0]], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
                })?
                .collect::<Result<Vec<_>>>()?;
            let mut upd =
                tx.prepare("UPDATE playlist_tracks SET sort_index = ?1 WHERE rowid = ?2")?;
            for (rowid, sort_index) in rows {
                let shift = removed.partition_point(|&d| d < sort_index) as i64;
                if shift > 0 {
                    upd.execute(params![sort_index - shift, rowid])?;
                }
            }
        }
        tx.commit()?;
        Ok(removed.len())
    }

    /// 階層操作用に全プレイリストの最小限の列を読む (sort_order, playlist_id 順)。
    pub fn get_playlist_nodes(&self) -> Result<Vec<PlaylistNode>> {
        let mut stmt = self.conn.prepare(
            "SELECT playlist_id, persistent_id, parent_persistent_id, name, is_folder, sort_order
             FROM playlists ORDER BY sort_order, playlist_id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(PlaylistNode {
                playlist_id: r.get(0)?,
                persistent_id: r.get::<_, Option<String>>(1)?.filter(|p| !p.is_empty()),
                parent_persistent_id: r.get::<_, Option<String>>(2)?.filter(|p| !p.is_empty()),
                name: r.get(3)?,
                is_folder: r.get::<_, Option<i32>>(4)?.unwrap_or(0) != 0,
                sort_order: r.get::<_, Option<i64>>(5)?.unwrap_or(0),
            })
        })?;
        rows.collect()
    }

    /// プレイリスト (フォルダなら子孫も含めて) を `playlist_tracks` ごと削除し、削除した行数を返す。
    /// 自前のトランザクションは張らない (プレイリストルールの適用トランザクションの中で呼ぶ)。
    pub fn delete_playlist_subtree(&self, playlist_id: i64) -> Result<usize> {
        let root_pid: Option<String> = self
            .conn
            .query_row(
                "SELECT persistent_id FROM playlists WHERE playlist_id = ?1",
                params![playlist_id],
                |r| r.get(0),
            )
            .optional()?
            .flatten();

        let mut to_delete: Vec<i64> = vec![playlist_id];
        let mut queue: Vec<String> = root_pid.into_iter().filter(|p| !p.is_empty()).collect();
        // 壊れた親子関係 (循環) でも止まるよう、訪問済みの PID は辿らない。
        let mut seen: HashSet<String> = queue.iter().cloned().collect();
        {
            let mut stmt = self.conn.prepare(
                "SELECT playlist_id, persistent_id FROM playlists WHERE parent_persistent_id = ?1",
            )?;
            while let Some(pid) = queue.pop() {
                let rows = stmt
                    .query_map(params![pid], |r| {
                        Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?))
                    })?
                    .collect::<Result<Vec<_>>>()?;
                for (id, child_pid) in rows {
                    if id == playlist_id || to_delete.contains(&id) {
                        continue;
                    }
                    to_delete.push(id);
                    if let Some(p) = child_pid.filter(|p| !p.is_empty()) {
                        if seen.insert(p.clone()) {
                            queue.push(p);
                        }
                    }
                }
            }
        }

        for id in &to_delete {
            self.conn.execute(
                "DELETE FROM playlist_tracks WHERE playlist_id = ?1",
                params![id],
            )?;
            self.conn
                .execute("DELETE FROM playlists WHERE playlist_id = ?1", params![id])?;
        }
        Ok(to_delete.len())
    }

    /// `playlist_tracks` を入力順で全置換する (存在確認なし・自前のトランザクションなし)。
    /// スマートプレイリストの評価結果をスナップショットとして書き込むのに使う。
    pub fn overwrite_playlist_tracks(&self, playlist_id: i64, track_ids: &[i64]) -> Result<()> {
        self.conn.execute(
            "DELETE FROM playlist_tracks WHERE playlist_id = ?1",
            params![playlist_id],
        )?;
        let mut stmt = self.conn.prepare(
            "INSERT INTO playlist_tracks (playlist_id, track_id, sort_index) VALUES (?1, ?2, ?3)",
        )?;
        for (i, tid) in track_ids.iter().enumerate() {
            stmt.execute(params![playlist_id, tid, i as i64])?;
        }
        Ok(())
    }

    pub fn set_playlist_sort_order(&self, playlist_id: i64, sort_order: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE playlists SET sort_order = ?1 WHERE playlist_id = ?2",
            params![sort_order, playlist_id],
        )?;
        Ok(())
    }

    #[cfg(test)]
    pub fn reorder_playlist_tracks(
        &self,
        playlist_id: i64,
        ordered_track_ids: &[i64],
    ) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "DELETE FROM playlist_tracks WHERE playlist_id = ?1",
            params![playlist_id],
        )?;
        for (i, tid) in ordered_track_ids.iter().enumerate() {
            tx.execute(
                "INSERT INTO playlist_tracks (playlist_id, track_id, sort_index) VALUES (?1, ?2, ?3)",
                params![playlist_id, tid, i as i64],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// [`Self::reorder_playlist_tracks`] の照合つき版 (GUI の手動並べ替え用)。
    ///
    /// 同じトランザクションの中で、いまの曲順が `base` (並べ替えを始めたときの曲順) と同じかを
    /// 確かめてから全置換する。違っていたら (別の場所で曲が足された・外された・並べ替えられた)
    /// 何も書かずに false を返す。照合と書き込みのあいだに他の書き込みが入らないよう、
    /// 最初から書き込みロックを取る (BEGIN IMMEDIATE)。
    pub fn reorder_playlist_tracks_if_unchanged(
        &self,
        playlist_id: i64,
        base: &[i64],
        ordered_track_ids: &[i64],
    ) -> Result<bool> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let current: Vec<i64> = {
            let mut stmt = tx.prepare(
                "SELECT track_id FROM playlist_tracks WHERE playlist_id = ?1
                 ORDER BY sort_index ASC, rowid ASC",
            )?;
            let rows = stmt.query_map(params![playlist_id], |r| r.get(0))?;
            rows.collect::<Result<_>>()?
        };
        if current != base {
            return Ok(false);
        }
        tx.execute(
            "DELETE FROM playlist_tracks WHERE playlist_id = ?1",
            params![playlist_id],
        )?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO playlist_tracks (playlist_id, track_id, sort_index) VALUES (?1, ?2, ?3)",
            )?;
            for (i, tid) in ordered_track_ids.iter().enumerate() {
                stmt.execute(params![playlist_id, tid, i as i64])?;
            }
        }
        tx.commit()?;
        Ok(true)
    }

    /// プレイリストの所属曲を入力順どおりに全置換する。
    ///
    /// 削除・各 track_id の存在確認・挿入を同じトランザクションで行うため、途中に
    /// 不正な track_id があれば削除も含めてロールバックされる。重複 ID は保持する。
    pub fn replace_playlist_tracks(
        &self,
        playlist_id: i64,
        ordered_track_ids: &[i64],
    ) -> Result<ReplacePlaylistTracksResult> {
        // 外側のトランザクション (操作履歴の Undo) の中ではそれに含める。
        let tx = self.nested_txn(false)?;
        let playlist_exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM playlists WHERE playlist_id = ?1)",
            params![playlist_id],
            |row| row.get(0),
        )?;
        if !playlist_exists {
            return Ok(ReplacePlaylistTracksResult::PlaylistNotFound);
        }

        tx.execute(
            "DELETE FROM playlist_tracks WHERE playlist_id = ?1",
            params![playlist_id],
        )?;
        for (i, track_id) in ordered_track_ids.iter().enumerate() {
            let track_exists: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM tracks WHERE track_id = ?1)",
                params![track_id],
                |row| row.get(0),
            )?;
            if !track_exists {
                return Ok(ReplacePlaylistTracksResult::TrackNotFound(*track_id));
            }
            tx.execute(
                "INSERT INTO playlist_tracks (playlist_id, track_id, sort_index) VALUES (?1, ?2, ?3)",
                params![playlist_id, track_id, i as i64],
            )?;
        }
        tx.commit()?;
        Ok(ReplacePlaylistTracksResult::Replaced)
    }

    // ===== Smart playlists =====

    pub fn get_smart_criteria(&self, playlist_id: i64) -> Result<Option<SmartCriteria>> {
        let json: Option<String> = self
            .conn
            .query_row(
                "SELECT smart_criteria FROM playlists WHERE playlist_id = ?1",
                params![playlist_id],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        Ok(json.and_then(|s| serde_json::from_str::<SmartCriteria>(&s).ok()))
    }

    /// スマート条件を持つ (= 曲目がライブ評価で決まる) プレイリストか。
    pub fn has_smart_criteria(&self, playlist_id: i64) -> Result<bool> {
        Ok(self.get_smart_criteria(playlist_id)?.is_some())
    }

    pub fn set_smart_criteria(&self, playlist_id: i64, criteria: &SmartCriteria) -> Result<()> {
        let json = serde_json::to_string(criteria).unwrap_or_else(|_| "{}".to_string());
        self.conn.execute(
            "UPDATE playlists SET smart_criteria = ?1, is_smart = 1 WHERE playlist_id = ?2",
            params![json, playlist_id],
        )?;
        Ok(())
    }

    pub fn create_smart_playlist(&self, name: &str, criteria: &SmartCriteria) -> Result<Playlist> {
        let mut pl = self.create_playlist(name, None, false)?;
        self.set_smart_criteria(pl.playlist_id, criteria)?;
        pl.is_smart = true;
        Ok(pl)
    }

    /// スマートプレイリストの曲をライブ評価で返す。criteria が無ければ
    /// (iTunes 由来など) 従来のスナップショット表示にフォールバックする。
    pub fn get_smart_playlist_tracks(
        &self,
        playlist_id: i64,
        limit: i64,
        offset: i64,
        sort_field: Option<&str>,
        sort_order: Option<&str>,
    ) -> Result<Vec<Track>> {
        self.get_smart_playlist_tracks_filtered(
            playlist_id,
            None,
            limit,
            offset,
            sort_field,
            sort_order,
        )
    }

    /// プレイリスト内検索つきのスマートプレイリスト評価。`query` は通常プレイリストと同じ
    /// DSL で、criteria にマッチした曲へさらに AND で効く (criteria の並び + limit を適用した
    /// **後** に絞り込む = 「今表示されている曲の中から探す」挙動)。UI の並び替えも
    /// limit で選ばれた曲の表示順を変えるだけで、どの曲が選ばれるかには影響しない。
    pub fn get_smart_playlist_tracks_filtered(
        &self,
        playlist_id: i64,
        query: Option<&str>,
        limit: i64,
        offset: i64,
        sort_field: Option<&str>,
        sort_order: Option<&str>,
    ) -> Result<Vec<Track>> {
        let Some(ids) =
            self.smart_playlist_ordered_ids(playlist_id, query, sort_field, sort_order)?
        else {
            // criteria が無い (iTunes 由来の未変換など) なら静的スナップショット表示。
            return self.get_static_playlist_tracks_filtered(
                playlist_id,
                query,
                limit,
                offset,
                sort_field,
                sort_order,
            );
        };
        self.get_tracks_by_ids(super::list_cache::page(&ids, limit, offset))
    }

    /// スマートプレイリストの一覧の track_id を表示順で全件返す (評価 → UI の並べ替え →
    /// プレイリスト内検索)。criteria が無ければ None (呼び出し側は静的メンバーへ落とす)。
    ///
    /// ページ取得・件数・ID 列・アルバムの範囲はすべてここを通す (`docs/library-list/design.md` §3)。
    /// 高くつくのは評価 (ライブラリ全体の走査) なので、**評価結果** ([`Self::smart_playlist_matched_ids`])
    /// を覚えておき、並び順・検索語ごとの列はそこから作る。件数 (並び順なし) とページ (並び順あり) で
    /// キーが違っても、評価は 1 回で済む。
    fn smart_playlist_ordered_ids(
        &self,
        playlist_id: i64,
        query: Option<&str>,
        sort_field: Option<&str>,
        sort_order: Option<&str>,
    ) -> Result<Option<std::sync::Arc<Vec<i64>>>> {
        let Some(matched) = self.smart_playlist_matched_ids(playlist_id)? else {
            return Ok(None);
        };
        let query = query.map(str::trim).filter(|q| !q.is_empty());
        // "playlistOrder" は criteria の並びのまま。
        let sort_field = sort_field.filter(|f| *f != "playlistOrder");
        if query.is_none() && sort_field.is_none() {
            return Ok(Some(matched));
        }
        let list = format!(
            "smart\u{1f}{playlist_id}\u{1f}{query:?}\u{1f}{sort_field:?}\u{1f}{sort_order:?}\u{1f}{}",
            self.search_fold_level().as_str()
        );
        self.cached_list_ids(&list, || {
            let mut ids: Vec<i64> = matched.to_vec();
            // UI のソート指定があれば表示順だけ並べ替える (どの曲が選ばれるかは変えない)。
            if let Some(field) = sort_field {
                let mut tracks = self.get_tracks_by_ids(&ids)?;
                // 解析はキャッシュ版を複製せずに引く (行順が同じなので結果は読み直すのと同じ。#296)。
                let analysis =
                    crate::smart::AnalysisMap::from_rows(self.get_all_analysis_cached()?);
                crate::smart::sort_tracks(
                    &mut tracks,
                    field,
                    matches!(sort_order, Some("desc")),
                    Some(&analysis),
                );
                ids = tracks.into_iter().map(|t| t.track_id).collect();
            }
            // プレイリスト内検索: 同じ DSL の結果 (track_id 集合) と積を取る。
            if let Some(q) = query {
                let hits = self.search_track_ids(q)?;
                ids.retain(|id| hits.contains(id));
            }
            Ok(ids)
        })
        .map(Some)
    }

    /// スマートプレイリストの評価結果 (criteria の並び + limit を適用した track_id 列)。
    /// スマートでなければ None。結果はライブラリが書き換わるまで使い回す。
    fn smart_playlist_matched_ids(
        &self,
        playlist_id: i64,
    ) -> Result<Option<std::sync::Arc<Vec<i64>>>> {
        // スマートかどうかの判定は安いので毎回行う (通常プレイリスト・フォルダを None で返すため)。
        if self.get_smart_criteria(playlist_id)?.is_none() {
            return Ok(None);
        }
        let mut is_smart = true;
        let ids = self.cached_list_ids(&format!("smart-matched\u{1f}{playlist_id}"), || {
            let mut resolver = self.playlist_resolver()?;
            if !resolver.is_smart(playlist_id) {
                // criteria はあるがフォルダ: スマートとして評価しない。
                is_smart = false;
                return Ok(Vec::new());
            }
            resolver.track_ids(playlist_id)
        })?;
        if !is_smart {
            return Ok(None);
        }
        // キャッシュから返ったときは compute を通らないので、フォルダかどうかを確かめ直す
        // (空のときだけ。フォルダは上で空の列を覚えている)。
        if ids.is_empty() && !self.playlist_resolver()?.is_smart(playlist_id) {
            return Ok(None);
        }
        Ok(Some(ids))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// フォルダ削除の 2 モード: 中身を残す (親へ繰り上げ) / 中身ごと削除。
    #[test]
    fn delete_folder_keeps_or_removes_contents() {
        let db = Database::open_memory().unwrap();
        let top = db.create_playlist("Top", None, true).unwrap();
        let top_pid = top.persistent_id.clone().unwrap();
        let mid = db.create_playlist("Mid", Some(&top_pid), true).unwrap();
        let mid_pid = mid.persistent_id.clone().unwrap();
        let a = db.create_playlist("A", Some(&mid_pid), false).unwrap();
        let b = db.create_playlist("B", Some(&mid_pid), false).unwrap();

        // 中身を残す: Mid の子 (A, B) は Mid の親 (Top) へ繰り上がる (ルートには散らばらない)。
        db.delete_playlist(mid.playlist_id).unwrap();
        let parent_of = |id: i64| -> Option<String> {
            db.conn
                .query_row(
                    "SELECT parent_persistent_id FROM playlists WHERE playlist_id = ?1",
                    params![id],
                    |r| r.get(0),
                )
                .unwrap()
        };
        assert_eq!(parent_of(a.playlist_id).as_deref(), Some(top_pid.as_str()));
        assert_eq!(parent_of(b.playlist_id).as_deref(), Some(top_pid.as_str()));

        // 中身ごと削除: Top と子孫 (A, B) がすべて消える。
        let other = db.create_playlist("Other", None, false).unwrap();
        assert_eq!(db.delete_playlist_subtree(top.playlist_id).unwrap(), 3);
        let left: Vec<i64> = db
            .conn
            .prepare("SELECT playlist_id FROM playlists")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_>>()
            .unwrap();
        assert_eq!(left, vec![other.playlist_id]);
    }

    /// プレイリスト内検索用のライブラリ。P(10) に 1..3 を入れる。
    fn playlist_search_db() -> Database {
        let db = Database::open_memory().unwrap();
        db.conn
            .execute_batch(
                "INSERT INTO tracks (track_id, name, artist, album, genre, year, rating, file_exists)
                 VALUES
                   (1,'One More Time','Daft Punk','Discovery','House',2001,100,1),
                   (2,'Windowlicker','Aphex Twin','Windowlicker','IDM',1999,60,1),
                   (3,'Digital Love','Daft Punk','Discovery','House',2001,80,1),
                   (4,'Outside','Daft Punk','Human After All','House',2005,80,1);
                 INSERT INTO playlists (playlist_id, name) VALUES (10, 'P');
                 INSERT INTO playlist_tracks (playlist_id, track_id, sort_index) VALUES
                   (10,1,0), (10,2,1), (10,3,2);",
            )
            .unwrap();
        db
    }

    fn pl_ids(db: &Database, q: Option<&str>) -> Vec<i64> {
        let mut v: Vec<i64> = db
            .get_playlist_tracks_filtered(10, q, 100, 0, None, None)
            .unwrap()
            .into_iter()
            .map(|t| t.track_id)
            .collect();
        v.sort_unstable();
        v
    }

    /// プレイリスト内検索: ライブラリ検索と同じ DSL で、そのプレイリストの中だけを絞り込む。
    /// プレイリスト外の曲 (track 4) は、条件に合っても出てこない。
    // covers: search.searchWithinPlaylist
    #[test]
    fn playlist_tracks_filtered_by_query() {
        let db = playlist_search_db();
        assert_eq!(pl_ids(&db, None), vec![1, 2, 3]);
        assert_eq!(pl_ids(&db, Some("")), vec![1, 2, 3]);
        // フリーテキスト。
        assert_eq!(pl_ids(&db, Some("love")), vec![3]);
        // フィールド指定 (commit 1 と同じパーサ) がそのまま使える。
        assert_eq!(pl_ids(&db, Some("artist:\"daft punk\"")), vec![1, 3]);
        assert_eq!(pl_ids(&db, Some("year:1999")), vec![2]);
        assert_eq!(pl_ids(&db, Some("rating:4-5")), vec![1, 3]);
        assert_eq!(pl_ids(&db, Some("genre:house time")), vec![1]);
        // プレイリスト外の曲は絞り込みにヒットしても返らない。
        assert_eq!(
            pl_ids(&db, Some("album:\"human after all\"")),
            Vec::<i64>::new()
        );
        // 値は必ずバインドされる。
        assert_eq!(
            pl_ids(&db, Some("artist:\"'; DROP TABLE tracks; --\"")),
            Vec::<i64>::new()
        );
        assert_eq!(pl_ids(&db, None), vec![1, 2, 3]);
    }

    /// スマートプレイリストも同じ DSL で内部検索できる (criteria の結果へ AND)。
    // covers: search.searchWithinPlaylist, smartPlaylist.evaluatesCurrentLibrary
    #[test]
    fn smart_playlist_tracks_filtered_by_query() {
        use crate::models::{SmartCriteria, SmartOp, SmartRule};
        let db = playlist_search_db();
        let criteria = SmartCriteria {
            match_all: true,
            rules: vec![SmartRule {
                field: "genre".to_string(),
                op: SmartOp::Is,
                value: "House".to_string(),
            }],
            groups: vec![],
            limit: None,
            sort_by: None,
            sort_desc: false,
            then_by: Vec::new(),
        };
        db.set_smart_criteria(10, &criteria).unwrap();

        let ids = |q: Option<&str>| {
            let mut v: Vec<i64> = db
                .get_smart_playlist_tracks_filtered(10, q, 100, 0, None, None)
                .unwrap()
                .into_iter()
                .map(|t| t.track_id)
                .collect();
            v.sort_unstable();
            v
        };
        // criteria のみ: House の 3 曲 (プレイリストの所属とは無関係にライブラリ全体を評価)。
        assert_eq!(ids(None), vec![1, 3, 4]);
        // 内部検索で更に絞る。
        assert_eq!(ids(Some("album:discovery")), vec![1, 3]);
        assert_eq!(ids(Some("year:2005")), vec![4]);
        // criteria に合わない曲は内部検索でも出ない。
        assert_eq!(ids(Some("artist:aphex")), Vec::<i64>::new());
    }

    /// プレイリスト P(20) の (track_id, sort_index) を sort_index 順で返す。
    fn pl_rows(db: &Database) -> Vec<(i64, i64)> {
        let mut stmt = db
            .conn
            .prepare(
                "SELECT track_id, sort_index FROM playlist_tracks
                 WHERE playlist_id = 20 ORDER BY sort_index, rowid",
            )
            .unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<Result<Vec<_>>>()
            .unwrap()
    }

    /// P(20) = [1, 2, 3, 2, 4, 5] (track 2 が 2 回入っている)。別プレイリスト Q(21) にも同じ曲。
    fn removal_db() -> Database {
        let db = Database::open_memory().unwrap();
        db.conn
            .execute_batch(
                "INSERT INTO playlists (playlist_id, name) VALUES (20, 'P'), (21, 'Q');
                 INSERT INTO playlist_tracks (playlist_id, track_id, sort_index) VALUES
                   (20,1,0), (20,2,1), (20,3,2), (20,2,3), (20,4,4), (20,5,5),
                   (21,1,0), (21,3,1);",
            )
            .unwrap();
        db
    }

    /// 複数曲の一括削除: 各 ID の最初の出現だけを外し、残りを 0 始まりに詰め直す。
    /// 他のプレイリストには触れない。
    #[test]
    fn remove_tracks_from_playlist_batch() {
        let db = removal_db();
        let n = db.remove_tracks_from_playlist(20, &[3, 2, 5, 99]).unwrap();
        assert_eq!(n, 3, "入っていない ID (99) は数えない");
        assert_eq!(pl_rows(&db), vec![(1, 0), (2, 1), (4, 2)]);

        let q: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM playlist_tracks WHERE playlist_id = 21",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(q, 2);
    }

    /// 一括削除は単曲削除を順に呼んだのと同じ結果になる (重複 ID は出現を 1 つずつ外す)。
    #[test]
    fn remove_tracks_batch_matches_sequential_single_removal() {
        let batch = removal_db();
        let seq = removal_db();
        let ids = [2, 4, 2, 1];
        assert_eq!(batch.remove_tracks_from_playlist(20, &ids).unwrap(), 4);
        for id in ids {
            seq.remove_track_from_playlist(20, id).unwrap();
        }
        assert_eq!(pl_rows(&batch), pl_rows(&seq));
        assert_eq!(pl_rows(&batch), vec![(3, 0), (5, 1)]);
    }

    /// 空入力・該当なしは何も変えない。
    #[test]
    fn remove_tracks_from_playlist_noop() {
        let db = removal_db();
        let before = pl_rows(&db);
        assert_eq!(db.remove_tracks_from_playlist(20, &[]).unwrap(), 0);
        assert_eq!(db.remove_tracks_from_playlist(20, &[42]).unwrap(), 0);
        assert_eq!(pl_rows(&db), before);
    }

    /// 回帰防止: row_to_track を共有する全 SELECT の列が一致していること。
    /// get_playlist_tracks の SELECT に last_played が欠けていると、row.get(28) が
    /// InvalidColumnIndex で失敗し、プレイリスト選択時に絞り込みが効かなくなる。
    #[test]
    fn track_selects_match_row_mapper_columns() {
        let db = Database::open_memory().unwrap();
        db.conn
            .execute(
                "INSERT INTO tracks (track_id, name, artist, file_exists) VALUES (1, 'Song', 'A', 1)",
                [],
            )
            .unwrap();
        db.conn
            .execute(
                "INSERT INTO playlists (playlist_id, name) VALUES (10, 'P')",
                [],
            )
            .unwrap();
        db.conn
            .execute(
                "INSERT INTO playlist_tracks (playlist_id, track_id, sort_index) VALUES (10, 1, 0)",
                [],
            )
            .unwrap();

        let in_playlist = db.get_playlist_tracks(10, 100, 0, None, None).unwrap();
        assert_eq!(in_playlist.len(), 1);
        assert_eq!(in_playlist[0].track_id, 1);

        // 同じ row_to_track を使う他経路も一緒に守る。
        assert_eq!(db.get_tracks(100, 0, None, None).unwrap().len(), 1);
        assert_eq!(
            db.search_tracks("Song", 100, 0, None, None).unwrap().len(),
            1
        );
    }
}

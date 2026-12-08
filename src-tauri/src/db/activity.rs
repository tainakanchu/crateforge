//! 操作履歴 (Activity journal, #126) の保存先 `activity_log`。
//!
//! 記録・Undo の手順は [`crate::library::activity`]。ここは行の読み書きだけを持つ。
//! tracks などのテーブルにトリガは付けない (記録はアプリ層で明示的に行う。docs/activity/design.md)。

use rusqlite::{params, Connection, OptionalExtension, Result};

use super::Database;

/// `activity_log` を作る (冪等)。
pub(crate) fn migrate_activity_table(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS activity_log (
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             created_at TEXT NOT NULL,
             updated_at TEXT NOT NULL,
             source TEXT NOT NULL,
             kind TEXT NOT NULL,
             summary TEXT NOT NULL,
             item_count INTEGER NOT NULL DEFAULT 0,
             group_key TEXT,
             undo_state TEXT NOT NULL,
             undo_reason TEXT,
             payload TEXT NOT NULL DEFAULT '[]',
             undone_at TEXT,
             undo_activity_id INTEGER,
             undo_of INTEGER
         );
         CREATE INDEX IF NOT EXISTS idx_activity_log_group ON activity_log(group_key);
         CREATE INDEX IF NOT EXISTS idx_activity_log_created ON activity_log(created_at);",
    )
}

/// `activity_log` の 1 行。
#[derive(Debug, Clone)]
pub struct ActivityRow {
    pub id: i64,
    pub created_at: String,
    pub updated_at: String,
    pub source: String,
    pub kind: String,
    pub summary: String,
    pub item_count: i64,
    #[allow(dead_code)] // 合流先の検索は SQL 側で行う。行を読むときは使わない。
    pub group_key: Option<String>,
    pub undo_state: String,
    pub undo_reason: Option<String>,
    pub payload: String,
    pub undone_at: Option<String>,
    pub undo_activity_id: Option<i64>,
    pub undo_of: Option<i64>,
}

/// 新しく書く行 (id・undone_* を除く)。
#[derive(Debug, Clone)]
pub struct NewActivity<'a> {
    pub at: &'a str,
    pub source: &'a str,
    pub kind: &'a str,
    pub summary: &'a str,
    pub item_count: i64,
    pub group_key: Option<&'a str>,
    pub undo_state: &'a str,
    pub undo_reason: Option<&'a str>,
    pub payload: &'a str,
    pub undo_of: Option<i64>,
}

const COLUMNS: &str = "id, created_at, updated_at, source, kind, summary, item_count, group_key, \
     undo_state, undo_reason, payload, undone_at, undo_activity_id, undo_of";

fn row_to_activity(r: &rusqlite::Row) -> Result<ActivityRow> {
    Ok(ActivityRow {
        id: r.get(0)?,
        created_at: r.get(1)?,
        updated_at: r.get(2)?,
        source: r.get(3)?,
        kind: r.get(4)?,
        summary: r.get(5)?,
        item_count: r.get(6)?,
        group_key: r.get(7)?,
        undo_state: r.get(8)?,
        undo_reason: r.get(9)?,
        payload: r.get(10)?,
        undone_at: r.get(11)?,
        undo_activity_id: r.get(12)?,
        undo_of: r.get(13)?,
    })
}

impl Database {
    pub fn insert_activity(&self, a: &NewActivity) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO activity_log
                (created_at, updated_at, source, kind, summary, item_count, group_key,
                 undo_state, undo_reason, payload, undo_of)
             VALUES (?1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                a.at,
                a.source,
                a.kind,
                a.summary,
                a.item_count,
                a.group_key,
                a.undo_state,
                a.undo_reason,
                a.payload,
                a.undo_of
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// group 合流で既存の行を書き換える (created_at・group_key・source は変えない)。
    pub fn update_merged_activity(&self, id: i64, a: &NewActivity) -> Result<()> {
        self.conn.execute(
            "UPDATE activity_log SET updated_at = ?2, kind = ?3, summary = ?4, item_count = ?5,
                 undo_state = ?6, undo_reason = ?7, payload = ?8
             WHERE id = ?1",
            params![
                id,
                a.at,
                a.kind,
                a.summary,
                a.item_count,
                a.undo_state,
                a.undo_reason,
                a.payload
            ],
        )?;
        Ok(())
    }

    pub fn get_activity(&self, id: i64) -> Result<Option<ActivityRow>> {
        self.conn
            .query_row(
                &format!("SELECT {COLUMNS} FROM activity_log WHERE id = ?1"),
                params![id],
                row_to_activity,
            )
            .optional()
    }

    /// 新しい順。`before_id` を渡すとそれより古い (id が小さい) ものだけ。
    pub fn list_activity(&self, limit: i64, before_id: Option<i64>) -> Result<Vec<ActivityRow>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM activity_log
             WHERE (?1 IS NULL OR id < ?1) ORDER BY id DESC LIMIT ?2"
        ))?;
        let rows = stmt.query_map(params![before_id, limit], row_to_activity)?;
        rows.collect()
    }

    /// 同じ group_key・source で最も新しい行。
    pub fn latest_activity_in_group(
        &self,
        group_key: &str,
        source: &str,
    ) -> Result<Option<ActivityRow>> {
        self.conn
            .query_row(
                &format!(
                    "SELECT {COLUMNS} FROM activity_log WHERE group_key = ?1 AND source = ?2
                     ORDER BY id DESC LIMIT 1"
                ),
                params![group_key, source],
                row_to_activity,
            )
            .optional()
    }

    /// 取り消し済みにする。まだ available の行だけ書き換え、書き換えたかを返す。
    pub fn mark_activity_undone(&self, id: i64, undo_id: i64, at: &str) -> Result<bool> {
        let n = self.conn.execute(
            "UPDATE activity_log SET undo_state = 'undone', undone_at = ?2, undo_activity_id = ?3
             WHERE id = ?1 AND undo_state = 'available'",
            params![id, at, undo_id],
        )?;
        Ok(n > 0)
    }

    /// 保持上限で刈る: `cutoff` (UTC ISO) より古い行と、新しい順で `max_entries` 件を超えた行を消す。
    pub fn prune_activity(&self, max_entries: i64, cutoff: &str) -> Result<usize> {
        let mut n = self.conn.execute(
            "DELETE FROM activity_log WHERE updated_at < ?1",
            params![cutoff],
        )?;
        n += self.conn.execute(
            "DELETE FROM activity_log WHERE id NOT IN
                 (SELECT id FROM activity_log ORDER BY id DESC LIMIT ?1)",
            params![max_entries],
        )?;
        Ok(n)
    }

    /// `track_ids` のうち、タグ (namespace, value) が付いている曲。
    pub fn track_ids_with_tag(
        &self,
        track_ids: &[i64],
        namespace: &str,
        value: &str,
    ) -> Result<std::collections::HashSet<i64>> {
        let mut stmt = self.conn.prepare(
            "SELECT 1 FROM track_tags tt JOIN tags t ON t.id = tt.tag_id
             WHERE tt.track_id = ?1 AND t.namespace = ?2 AND t.value = ?3",
        )?;
        let mut out = std::collections::HashSet::new();
        for &id in track_ids {
            if stmt.exists(params![id, namespace, value])? {
                out.insert(id);
            }
        }
        Ok(out)
    }

    /// スマート条件を外して通常プレイリストに戻す (スマート条件の変更の Undo 用)。
    pub fn clear_smart_criteria(&self, playlist_id: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE playlists SET smart_criteria = NULL, is_smart = 0 WHERE playlist_id = ?1",
            params![playlist_id],
        )?;
        Ok(())
    }

    /// プレイリストの並び順 (sort_order) と、直下の子の有無。
    pub fn playlist_sort_order(&self, playlist_id: i64) -> Result<Option<i64>> {
        self.conn
            .query_row(
                "SELECT sort_order FROM playlists WHERE playlist_id = ?1",
                params![playlist_id],
                |r| r.get::<_, Option<i64>>(0),
            )
            .optional()
            .map(Option::flatten)
    }

    pub fn playlist_has_children(&self, persistent_id: &str) -> Result<bool> {
        self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM playlists WHERE parent_persistent_id = ?1)",
            params![persistent_id],
            |r| r.get(0),
        )
    }
}

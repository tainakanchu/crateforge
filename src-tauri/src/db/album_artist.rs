//! アルバムアーティストの読み直し待ち (`album_artist_recheck`) の読み書き。
//!
//! v0.27.0 までの取り込みはアルバムアーティストのタグを読まず、`tracks.album_artist` にアーティスト名を
//! 入れていた。編集のたびに DB の全項目をファイルのタグへ書き戻すので、そのままではファイルに元々ある
//! 値が消える。そこで代用値かもしれない曲をこの表に 1 回だけ入れておき、ファイルのタグと照らし合わせたら
//! 外す。照らし合わせる手順は [`crate::library::album_artist`]。ここは表の読み書きだけを持つ。

use rusqlite::{params, Connection, OptionalExtension, Result};

use super::Database;

/// 読み直しを待っている 1 曲 ([`Database::pending_album_artist`])。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingAlbumArtist {
    /// 待ちに入れたときの DB の値 (アーティスト名で代用した値かもしれない)。
    pub assumed: String,
    /// いまの DB の値。`assumed` と違えば、待っているあいだに別の操作が変えた。
    pub current: Option<String>,
    pub location_path: Option<String>,
}

/// 表がまだ無いときに **1 回だけ**、表を作って代用値かもしれない曲を入れる (1 トランザクション)。
/// 以後に取り込む曲はタグを読んでいるので入らず、2 回目からの起動で入れ直すこともない。
///
/// 入れるのは、アルバムアーティストがアーティストと同じで、ファイルの場所がある曲。母艦から取り寄せた曲
/// (`sync_track.landing_root` がある) は除く: 母艦の DB が正で、同期は手元の DB だけを更新するので、
/// 手元のファイルのタグは母艦で変えた値より古いことがある。手元で取り込んで母艦へ送った曲は
/// `landing_root` が NULL なので入る。
///
/// `WITHOUT ROWID` にしないこと。update hook が呼ばれず、この表だけの書き込みまで「一覧が変わった」と
/// みなされる ([`super::list_cache`])。
pub(crate) fn migrate_album_artist_recheck(conn: &Connection) -> Result<()> {
    if super::column_exists(conn, "album_artist_recheck", "persistent_id")? {
        return Ok(());
    }
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(
        "CREATE TABLE album_artist_recheck (
             persistent_id TEXT PRIMARY KEY,
             album_artist TEXT NOT NULL
         );
         INSERT INTO album_artist_recheck (persistent_id, album_artist)
         SELECT t.persistent_id, t.album_artist
         FROM tracks t
         WHERE trim(t.album_artist) <> '' AND t.album_artist = t.artist
           AND t.location_path <> '' AND t.persistent_id <> ''
           AND NOT EXISTS (
               SELECT 1 FROM sync_track st
               WHERE st.persistent_id = t.persistent_id AND st.landing_root IS NOT NULL
           );",
    )?;
    tx.commit()
}

/// 曲を待ちから外す。利用者がアルバムアーティストを決めたとき ([`Database::update_track`]) に、
/// あとからファイルのタグで上書きしないように使う。
pub(super) fn forget(conn: &Connection, track_id: i64) -> Result<()> {
    conn.execute(
        "DELETE FROM album_artist_recheck
         WHERE persistent_id = (SELECT persistent_id FROM tracks WHERE track_id = ?1)",
        [track_id],
    )?;
    Ok(())
}

impl Database {
    /// 曲が読み直しを待っていれば、その内容。待っていなければ None。
    pub fn pending_album_artist(&self, track_id: i64) -> Result<Option<PendingAlbumArtist>> {
        self.conn
            .prepare_cached(
                "SELECT r.album_artist, t.album_artist, t.location_path
                 FROM tracks t JOIN album_artist_recheck r ON r.persistent_id = t.persistent_id
                 WHERE t.track_id = ?1",
            )?
            .query_row([track_id], |r| {
                Ok(PendingAlbumArtist {
                    assumed: r.get(0)?,
                    current: r.get(1)?,
                    location_path: r.get(2)?,
                })
            })
            .optional()
    }

    /// 読み直しを待っている曲の track_id (曲がもう無い行は含まない)。
    pub fn pending_album_artist_track_ids(&self) -> Result<Vec<i64>> {
        let mut stmt = self.conn.prepare(
            "SELECT t.track_id FROM tracks t
             JOIN album_artist_recheck r ON r.persistent_id = t.persistent_id
             ORDER BY t.track_id",
        )?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        rows.collect()
    }

    /// 読み直しを終えて曲を待ちから外す。`new` があれば DB の値をそれに直す。直したら true。
    ///
    /// ファイルを読んでいるあいだに別の操作が先に外していたら (利用者が値を決めた) 何もしない。
    /// 待ちに入れたときの値から変わっていたら、外すだけで直さない。
    ///
    /// 利用者の編集ではないので `date_modified` は進めない (XML 取り込みの新旧の判定に使う時計。
    /// 進めると XML 側の正当な更新まで止まる)。
    pub fn resolve_album_artist(&self, track_id: i64, new: Option<&str>) -> Result<bool> {
        let tx = self.nested_txn(true)?;
        let assumed: Option<String> = tx
            .query_row(
                "DELETE FROM album_artist_recheck
                 WHERE persistent_id = (SELECT persistent_id FROM tracks WHERE track_id = ?1)
                 RETURNING album_artist",
                [track_id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(assumed) = assumed else {
            // 何も書いていないので、コミットせずに捨てる。
            return Ok(false);
        };
        let mut fixed = false;
        if let Some(new) = new {
            fixed = tx.execute(
                "UPDATE tracks SET album_artist = ?1 WHERE track_id = ?2 AND album_artist = ?3",
                params![new, track_id, assumed],
            )? > 0;
            if fixed {
                self.recompute_search_text(track_id)?;
            }
        }
        tx.commit()?;
        Ok(fixed)
    }

    /// 曲がもう無い行を待ちから外す。
    pub fn drop_orphan_album_artist_rechecks(&self) -> Result<()> {
        const ORPHAN: &str = "NOT EXISTS (
            SELECT 1 FROM tracks t WHERE t.persistent_id = album_artist_recheck.persistent_id)";
        // 1 行も消さない DELETE でもコミットになり、一覧が変わったとみなされるので、先に確かめる。
        let any: bool = self.conn.query_row(
            &format!("SELECT EXISTS(SELECT 1 FROM album_artist_recheck WHERE {ORPHAN})"),
            [],
            |r| r.get(0),
        )?;
        if any {
            self.conn.execute(
                &format!("DELETE FROM album_artist_recheck WHERE {ORPHAN}"),
                [],
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 表を消し、更新後の最初の起動と同じ手順で待ちに入れ直す。
    fn requeue(db: &Database) {
        db.conn
            .execute_batch("DROP TABLE album_artist_recheck;")
            .unwrap();
        migrate_album_artist_recheck(&db.conn).unwrap();
    }

    fn insert(db: &Database, id: i64, pid: Option<&str>, artist: &str, album_artist: Option<&str>) {
        db.conn
            .execute(
                "INSERT INTO tracks (track_id, persistent_id, name, artist, album_artist, location_path)
                 VALUES (?1, ?2, 'Song', ?3, ?4, '/m/' || ?1 || '.mp3')",
                params![id, pid, artist, album_artist],
            )
            .unwrap();
    }

    fn pending(db: &Database) -> Vec<i64> {
        db.pending_album_artist_track_ids().unwrap()
    }

    fn queue_len(db: &Database) -> i64 {
        db.conn
            .query_row("SELECT COUNT(*) FROM album_artist_recheck", [], |r| {
                r.get(0)
            })
            .unwrap()
    }

    /// 待ちに入るのは、アルバムアーティストがアーティストと同じ曲だけ。除外の理由ごとに 1 行ずつ確かめる。
    #[test]
    fn migration_queues_only_rows_that_may_hold_a_substitute() {
        let db = Database::open_memory().unwrap();
        insert(&db, 1, Some("P1"), "Guest", Some("Guest"));
        insert(&db, 2, Some("P2"), "Guest", Some("Various Artists"));
        insert(&db, 3, Some("P3"), "Guest", None);
        insert(&db, 4, Some("P4"), "  ", Some("  "));
        insert(&db, 5, Some("P5"), "Guest", Some("guest"));
        insert(&db, 6, Some("P6"), "Guest", Some("Guest"));
        insert(&db, 7, Some("P7"), "Guest", Some("Guest"));
        db.conn
            .execute_batch(
                "UPDATE tracks SET location_path = NULL WHERE track_id = 6;
                 UPDATE tracks SET location_path = '' WHERE track_id = 7;",
            )
            .unwrap();
        insert(&db, 8, None, "Guest", Some("Guest"));
        insert(&db, 9, Some(""), "Guest", Some("Guest"));
        // 母艦から取り寄せた曲は除き、手元から母艦へ送った曲 (着地先なし) は入れる。
        insert(&db, 10, Some("P10"), "Guest", Some("Guest"));
        insert(&db, 11, Some("P11"), "Guest", Some("Guest"));
        db.record_sync_track_with_root("P10", 1, "{}", Some(std::path::Path::new("/synced")))
            .unwrap();
        db.record_sync_track("P11", 1, "{}").unwrap();

        assert_eq!(
            pending(&db),
            Vec::<i64>::new(),
            "新しい DB は空の表で始まる"
        );
        requeue(&db);
        assert_eq!(pending(&db), vec![1, 11]);
        assert_eq!(queue_len(&db), 2);
        assert_eq!(
            db.pending_album_artist(1).unwrap().unwrap(),
            PendingAlbumArtist {
                assumed: "Guest".into(),
                current: Some("Guest".into()),
                location_path: Some("/m/1.mp3".into()),
            }
        );
        assert_eq!(db.pending_album_artist(2).unwrap(), None);

        // 2 回目は、後から増えた曲も、外した曲も入れない。
        insert(&db, 12, Some("P12"), "Guest", Some("Guest"));
        assert!(!db.resolve_album_artist(1, None).unwrap());
        migrate_album_artist_recheck(&db.conn).unwrap();
        assert_eq!(pending(&db), vec![11]);
    }

    /// 更新後の最初の `Database::open` で 1 回だけ待ちに入れる。persistent ID の無い古い行も、
    /// 採番のあとに見るので入る。更新後に取り込んだ曲は、タグが無くて代用しても入らない。
    #[test]
    fn open_queues_once_after_the_update() {
        let dir = tempfile::tempdir().unwrap();
        // 以前の版の DB (persistent ID も後から足した表も無い)。
        let old = Connection::open(dir.path().join("library.db")).unwrap();
        super::super::schema::create_tables(&old).unwrap();
        old.execute(
            "INSERT INTO tracks (track_id, name, artist, album_artist, location_path)
             VALUES (1, 'Song', 'Guest', 'Guest', '/m/1.mp3')",
            [],
        )
        .unwrap();
        drop(old);

        let db = Database::open(dir.path()).unwrap();
        assert_eq!(pending(&db), vec![1]);
        let wav = dir.path().join("new.wav");
        crate::importer::tests::comp_wav(&wav, "New", "Guest", None);
        let new = crate::importer::import_file(&db, &wav).unwrap();
        let t = db.get_track_by_track_id(new).unwrap().unwrap();
        assert_eq!(t.album_artist, t.artist, "前提: アーティスト名で代用した");
        assert_eq!(pending(&db), vec![1]);
        drop(db);

        // 次の起動: 残っている曲はそのまま、取り込んだ曲は入れない。
        super::super::forget_migrated(dir.path());
        let db = Database::open(dir.path()).unwrap();
        assert_eq!(pending(&db), vec![1]);
        db.resolve_album_artist(1, None).unwrap();
        drop(db);
        super::super::forget_migrated(dir.path());
        assert_eq!(
            pending(&Database::open(dir.path()).unwrap()),
            Vec::<i64>::new()
        );
    }

    /// 曲を消すと待ちからも消える。別の経路で曲だけが消えた行は片付けられる。
    #[test]
    fn entries_follow_deleted_tracks() {
        let db = Database::open_memory().unwrap();
        for id in 1..=3 {
            insert(&db, id, Some(&format!("P{id}")), "Guest", Some("Guest"));
        }
        requeue(&db);
        db.delete_tracks(&[1]).unwrap();
        assert_eq!((pending(&db), queue_len(&db)), (vec![2, 3], 2));

        db.conn
            .execute("DELETE FROM tracks WHERE track_id = 2", [])
            .unwrap();
        assert_eq!(queue_len(&db), 2);
        db.drop_orphan_album_artist_rechecks().unwrap();
        assert_eq!((pending(&db), queue_len(&db)), (vec![3], 1));
    }

    /// 待ちの表だけの書き込みでは一覧のキャッシュを捨てない。曲を直したときは捨てる。
    #[test]
    fn queue_writes_do_not_count_as_a_list_change() {
        use std::cell::Cell;
        let db = Database::open_memory().unwrap();
        for id in 1..=3 {
            insert(&db, id, Some(&format!("P{id}")), "Guest", Some("Guest"));
        }
        requeue(&db);
        db.settle_list_cache();
        let computes = Cell::new(0);
        let probe = || {
            db.cached_list_ids("probe", || {
                computes.set(computes.get() + 1);
                Ok(vec![1])
            })
            .unwrap();
            computes.get()
        };
        assert_eq!(probe(), 1);
        // DB の値のまま外す・既に外れている・片付ける行が無い。
        assert!(!db.resolve_album_artist(1, None).unwrap());
        assert!(!db.resolve_album_artist(1, Some("Various Artists")).unwrap());
        db.drop_orphan_album_artist_rechecks().unwrap();
        assert_eq!(pending(&db), vec![2, 3]);
        assert_eq!(probe(), 1);

        assert!(db.resolve_album_artist(2, Some("Various Artists")).unwrap());
        assert_eq!(probe(), 2);
    }
}

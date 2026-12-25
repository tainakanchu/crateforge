//! 以前の版が取り込みで読み落とした値の、読み直し待ち (`tag_recheck`) の読み書き。
//!
//! v0.27.0 までの取り込みは、アルバムアーティストのタグを読まずにアーティスト名を入れ、ジャンルは 1 つ目の値だけを
//! 読み、コンピレーションのフラグと M4A の整数の BPM は読まなかった。編集は DB の値をファイルのタグへ書き戻すので、
//! そのままではファイルに元々ある値が消える。そこで、読み落としたかもしれない曲をこの表に 1 回だけ入れておき、
//! ファイルのタグと照らし合わせたら外す。照らし合わせる手順は [`crate::library::tag_recheck`]。ここは表の読み書き
//! だけを持つ。

use rusqlite::{params, Connection, OptionalExtension, Result};

use super::Database;

/// 1 曲のうち、まだ確かめる必要がある項目 ([`Database::pending_tags`])。
///
/// 待っているあいだに DB の値が変わった項目は、利用者や同期が決めた値なので含まない。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PendingTags {
    /// いまのアルバムアーティスト (アーティスト名で代用した値かもしれない)。
    pub album_artist: Option<String>,
    /// いまのジャンル (ファイルにある 1 つ目の値だけかもしれない)。
    pub genre: Option<String>,
    /// コンピレーションの印は付いていないが、ファイルのフラグを確かめていない。
    pub compilation: bool,
    /// BPM は空だが、M4A に整数の BPM があるかを確かめていない。
    pub bpm: bool,
    pub location_path: Option<String>,
}

impl PendingTags {
    /// 確かめる項目が 1 つも残っていないか。
    pub fn is_empty(&self) -> bool {
        self.album_artist.is_none() && self.genre.is_none() && !self.compilation && !self.bpm
    }
}

/// ファイルと照らし合わせて分かった、DB の正しい値。None / false の項目は、いまの値のままでよい。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TagCorrections {
    pub album_artist: Option<String>,
    pub genre: Option<String>,
    pub compilation: bool,
    pub bpm: Option<i64>,
}

/// 値が決まったので、もう確かめなくてよい項目 ([`forget`])。
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Decided {
    pub album_artist: bool,
    pub genre: bool,
    pub compilation: bool,
    pub bpm: bool,
}

/// 表がまだ無いときに **1 回だけ**、表を作って確かめる必要のある曲を入れる (1 トランザクション)。
/// 以後に取り込む曲はタグを読んでいるので入らず、2 回目からの起動で入れ直すこともない。
///
/// 列は確かめる項目ごと。`album_artist` / `genre` は入れたときの DB の値で、確かめる必要が無ければ NULL
/// (アルバムアーティストは、アーティストと同じ曲だけが対象)。フラグはどの曲も読み落としうるので、印の付いて
/// いない曲は全部入る。`bpm` は、BPM が空の M4A だけ (拡張子が MP4 のもの)。
///
/// ファイルの場所がある曲だけを入れる。母艦から取り寄せた曲 (`sync_track.landing_root` がある) は除く: 母艦の
/// DB が正で、同期は手元の DB だけを更新するので、手元のファイルのタグは母艦で変えた値より古いことがある。
/// 手元で取り込んで母艦へ送った曲は `landing_root` が NULL なので入る。
///
/// `WITHOUT ROWID` にしないこと。update hook が呼ばれず、この表だけの書き込みまで「一覧が変わった」と
/// みなされる ([`super::list_cache`])。
pub(crate) fn migrate_tag_recheck(conn: &Connection) -> Result<()> {
    // `bpm` の無い表は、リリース前の版が作ったもの。作り直して、もう一度だけ確かめる。
    if super::column_exists(conn, "tag_recheck", "bpm")? {
        return Ok(());
    }
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(
        "DROP TABLE IF EXISTS tag_recheck;
         CREATE TABLE tag_recheck (
             persistent_id TEXT PRIMARY KEY,
             album_artist TEXT,
             genre TEXT,
             compilation INTEGER NOT NULL,
             bpm INTEGER NOT NULL
         );
         INSERT INTO tag_recheck (persistent_id, album_artist, genre, compilation, bpm)
         SELECT * FROM (
             SELECT t.persistent_id,
                    CASE WHEN trim(t.album_artist) <> '' AND t.album_artist = t.artist
                         THEN t.album_artist END AS album_artist,
                    CASE WHEN trim(t.genre) <> '' THEN t.genre END AS genre,
                    coalesce(t.compilation, 0) = 0 AS compilation,
                    coalesce(t.bpm, 0) <= 0
                        AND (t.location_path LIKE '%.m4_' OR t.location_path LIKE '%.mp4') AS bpm
             FROM tracks t
             WHERE t.location_path <> '' AND t.persistent_id <> ''
               AND NOT EXISTS (
                   SELECT 1 FROM sync_track st
                   WHERE st.persistent_id = t.persistent_id AND st.landing_root IS NOT NULL
               )
         )
         WHERE album_artist IS NOT NULL OR genre IS NOT NULL OR compilation OR bpm;",
    )?;
    tx.commit()
}

/// 曲の `decided` の項目を、もう確かめないようにする (残りの項目は待ったまま)。利用者が値を決めたとき
/// ([`Database::update_track`] / [`Database::edit_genre_tags`]) に、あとからファイルのタグで上書きしないように使う。
pub(super) fn forget(conn: &Connection, track_id: i64, decided: Decided) -> Result<()> {
    if !(decided.album_artist || decided.genre || decided.compilation || decided.bpm) {
        return Ok(());
    }
    conn.execute(
        "UPDATE tag_recheck
         SET album_artist = CASE WHEN ?2 THEN NULL ELSE album_artist END,
             genre = CASE WHEN ?3 THEN NULL ELSE genre END,
             compilation = compilation AND NOT ?4,
             bpm = bpm AND NOT ?5
         WHERE persistent_id = (SELECT persistent_id FROM tracks WHERE track_id = ?1)",
        params![
            track_id,
            decided.album_artist,
            decided.genre,
            decided.compilation,
            decided.bpm
        ],
    )?;
    conn.execute(
        "DELETE FROM tag_recheck
         WHERE persistent_id = (SELECT persistent_id FROM tracks WHERE track_id = ?1)
           AND album_artist IS NULL AND genre IS NULL AND NOT compilation AND NOT bpm",
        [track_id],
    )?;
    Ok(())
}

impl Database {
    /// 曲が読み直しを待っていれば、まだ確かめる必要がある項目。待っていなければ None。
    pub fn pending_tags(&self, track_id: i64) -> Result<Option<PendingTags>> {
        self.conn
            .prepare_cached(
                "SELECT CASE WHEN r.album_artist = t.album_artist THEN r.album_artist END,
                        CASE WHEN r.genre = t.genre THEN r.genre END,
                        r.compilation AND coalesce(t.compilation, 0) = 0,
                        r.bpm AND coalesce(t.bpm, 0) <= 0,
                        t.location_path
                 FROM tracks t JOIN tag_recheck r ON r.persistent_id = t.persistent_id
                 WHERE t.track_id = ?1",
            )?
            .query_row([track_id], |r| {
                Ok(PendingTags {
                    album_artist: r.get(0)?,
                    genre: r.get(1)?,
                    compilation: r.get(2)?,
                    bpm: r.get(3)?,
                    location_path: r.get(4)?,
                })
            })
            .optional()
    }

    /// 読み直しを待っている曲の track_id (曲がもう無い行は含まない)。
    pub fn tag_recheck_track_ids(&self) -> Result<Vec<i64>> {
        let mut stmt = self.conn.prepare(
            "SELECT t.track_id FROM tracks t
             JOIN tag_recheck r ON r.persistent_id = t.persistent_id
             ORDER BY t.track_id",
        )?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        rows.collect()
    }

    /// 読み直しを終えて曲を待ちから外し、`new` にある項目を DB に入れる (1 トランザクション)。何か直したら true。
    ///
    /// ファイルを読んでいるあいだに別の操作が値を決めた項目 (待ちから外れた・入れたときの値から変わった) は
    /// 直さない。
    ///
    /// 利用者の編集ではないので `date_modified` は進めない (XML 取り込みの新旧の判定に使う時計。
    /// 進めると XML 側の正当な更新まで止まる)。
    pub fn resolve_tag_recheck(&self, track_id: i64, new: &TagCorrections) -> Result<bool> {
        let tx = self.nested_txn(true)?;
        let waiting: Option<(Option<String>, Option<String>, bool, bool)> = tx
            .query_row(
                "DELETE FROM tag_recheck
                 WHERE persistent_id = (SELECT persistent_id FROM tracks WHERE track_id = ?1)
                 RETURNING album_artist, genre, compilation, bpm",
                [track_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        let Some((album_artist, genre, compilation, bpm)) = waiting else {
            // 何も書いていないので、コミットせずに捨てる。
            return Ok(false);
        };
        let mut fixed = false;
        for (column, assumed, new) in [
            ("album_artist", &album_artist, &new.album_artist),
            ("genre", &genre, &new.genre),
        ] {
            if let (Some(assumed), Some(new)) = (assumed, new) {
                // 列名はコード内リテラルのみなので format! で安全。
                fixed |= tx.execute(
                    &format!(
                        "UPDATE tracks SET {column} = ?1 WHERE track_id = ?2 AND {column} = ?3"
                    ),
                    params![new, track_id, assumed],
                )? > 0;
            }
        }
        if fixed {
            self.recompute_search_text(track_id)?;
        }
        if compilation && new.compilation {
            fixed |= tx.execute(
                "UPDATE tracks SET compilation = 1
                 WHERE track_id = ?1 AND coalesce(compilation, 0) = 0",
                [track_id],
            )? > 0;
        }
        if let Some(new) = new.bpm.filter(|_| bpm) {
            fixed |= tx.execute(
                "UPDATE tracks SET bpm = ?1 WHERE track_id = ?2 AND coalesce(bpm, 0) <= 0",
                [new, track_id],
            )? > 0;
        }
        tx.commit()?;
        Ok(fixed)
    }

    /// 曲がもう無い行を待ちから外す。
    pub fn drop_orphan_tag_rechecks(&self) -> Result<()> {
        const ORPHAN: &str = "NOT EXISTS (
            SELECT 1 FROM tracks t WHERE t.persistent_id = tag_recheck.persistent_id)";
        // 1 行も消さない DELETE でもコミットになり、一覧が変わったとみなされるので、先に確かめる。
        let any: bool = self.conn.query_row(
            &format!("SELECT EXISTS(SELECT 1 FROM tag_recheck WHERE {ORPHAN})"),
            [],
            |r| r.get(0),
        )?;
        if any {
            self.conn
                .execute(&format!("DELETE FROM tag_recheck WHERE {ORPHAN}"), [])?;
        }
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::db::tracks::CheckedTrackEdit;
    use crate::models::TrackEdit;

    /// 表を消し、更新後の最初の起動と同じ手順で待ちに入れ直す。
    pub(crate) fn requeue(db: &Database) {
        db.conn.execute_batch("DROP TABLE tag_recheck;").unwrap();
        migrate_tag_recheck(&db.conn).unwrap();
    }

    /// アーティストが `Guest` の曲を足す。
    fn insert(
        db: &Database,
        id: i64,
        pid: Option<&str>,
        album_artist: Option<&str>,
        genre: Option<&str>,
        compilation: bool,
    ) {
        db.conn
            .execute(
                "INSERT INTO tracks (track_id, persistent_id, name, artist, album_artist, genre,
                                     compilation, location_path)
                 VALUES (?1, ?2, 'Song', 'Guest', ?3, ?4, ?5, '/m/' || ?1 || '.mp3')",
                params![id, pid, album_artist, genre, compilation],
            )
            .unwrap();
    }

    /// 3 つの項目を全部確かめる必要がある曲を足す。
    fn insert_unchecked(db: &Database, id: i64) {
        let pid = format!("P{id}");
        insert(db, id, Some(&pid), Some("Guest"), Some("House"), false);
    }

    fn pending(db: &Database) -> Vec<i64> {
        db.tag_recheck_track_ids().unwrap()
    }

    fn queue_len(db: &Database) -> i64 {
        db.conn
            .query_row("SELECT COUNT(*) FROM tag_recheck", [], |r| r.get(0))
            .unwrap()
    }

    /// 待っている項目 (アルバムアーティスト, ジャンル, フラグ)。待っていない曲は None。
    fn fields(db: &Database, id: i64) -> Option<(Option<String>, Option<String>, bool)> {
        let p = db.pending_tags(id).unwrap()?;
        Some((p.album_artist, p.genre, p.compilation))
    }

    fn text(v: &str) -> Option<String> {
        Some(v.to_string())
    }

    /// 項目ごとに、読み落としたかもしれない曲だけが待ちに入る。
    #[test]
    fn migration_queues_the_fields_an_older_import_may_have_missed() {
        let db = Database::open_memory().unwrap();
        for (id, album_artist, genre, compilation, expected) in [
            // アルバムアーティストは、アーティストと同じときだけ (代用値かもしれない)。
            (
                1,
                Some("Guest"),
                None,
                true,
                Some((text("Guest"), None, false)),
            ),
            (2, Some("Various Artists"), None, true, None),
            (3, None, None, true, None),
            (4, Some("guest"), None, true, None),
            // ジャンルは、空でなければ (2 つ目以降があるかもしれない)。
            (
                5,
                None,
                Some("House"),
                true,
                Some((None, text("House"), false)),
            ),
            (6, None, Some("  "), true, None),
            // フラグは、印が付いていなければ。
            (7, None, None, false, Some((None, None, true))),
            (
                8,
                Some("Guest"),
                Some("House"),
                false,
                Some((text("Guest"), text("House"), true)),
            ),
        ] {
            let pid = format!("P{id}");
            insert(&db, id, Some(&pid), album_artist, genre, compilation);
            requeue(&db);
            assert_eq!(fields(&db, id), expected, "{id}");
        }
        // アーティストもアルバムアーティストも空白だけの曲。
        insert(&db, 9, Some("P9"), Some("  "), None, true);
        db.conn
            .execute("UPDATE tracks SET artist = '  ' WHERE track_id = 9", [])
            .unwrap();
        requeue(&db);
        assert_eq!(fields(&db, 9), None);
        assert_eq!(pending(&db), vec![1, 5, 7, 8]);
        assert_eq!(queue_len(&db), 4);
    }

    /// コンピレーションの印のある曲を足す (ほかの項目では待ちに入らない)。
    fn insert_with_bpm(db: &Database, id: i64, file: &str, bpm: Option<i64>) {
        insert(db, id, Some(&format!("P{id}")), None, None, true);
        db.conn
            .execute(
                "UPDATE tracks SET location_path = ?1, bpm = ?2 WHERE track_id = ?3",
                params![file, bpm, id],
            )
            .unwrap();
    }

    /// 整数の BPM を読み落とすのは M4A (拡張子が MP4 のもの) だけ。BPM が入っている曲は確かめない。
    #[test]
    fn migration_queues_m4a_files_without_a_bpm() {
        let db = Database::open_memory().unwrap();
        for (id, file, bpm) in [
            (1, "/m/a.m4a", None),
            (2, "/m/b.M4A", Some(0)),
            (3, "/m/c.mp4", None),
            (4, "/m/d.m4a", Some(128)),
            (5, "/m/e.mp3", None),
            (6, "/m/m4a", None),
        ] {
            insert_with_bpm(&db, id, file, bpm);
        }
        requeue(&db);
        assert_eq!(pending(&db), vec![1, 2, 3]);
        assert!(db.pending_tags(1).unwrap().unwrap().bpm);
    }

    /// リリース前の版が作った、BPM の列が無い表は作り直す。
    #[test]
    fn a_table_without_the_bpm_column_is_rebuilt_once() {
        let db = Database::open_memory().unwrap();
        insert_with_bpm(&db, 1, "/m/a.m4a", None);
        db.conn
            .execute_batch(
                "DROP TABLE tag_recheck;
                 CREATE TABLE tag_recheck (
                     persistent_id TEXT PRIMARY KEY, album_artist TEXT, genre TEXT,
                     compilation INTEGER NOT NULL
                 );",
            )
            .unwrap();
        migrate_tag_recheck(&db.conn).unwrap();
        assert_eq!(pending(&db), vec![1]);
        db.resolve_tag_recheck(1, &TagCorrections::default())
            .unwrap();
        migrate_tag_recheck(&db.conn).unwrap();
        assert_eq!(pending(&db), Vec::<i64>::new());
    }

    /// 場所や persistent ID の無い曲と、母艦から取り寄せた曲は待ちに入れない。入れるのは 1 回だけ。
    #[test]
    fn migration_skips_tracks_that_cannot_or_must_not_be_checked() {
        let db = Database::open_memory().unwrap();
        insert_unchecked(&db, 1);
        insert_unchecked(&db, 2);
        insert_unchecked(&db, 3);
        db.conn
            .execute_batch(
                "UPDATE tracks SET location_path = NULL WHERE track_id = 2;
                 UPDATE tracks SET location_path = '' WHERE track_id = 3;",
            )
            .unwrap();
        insert(&db, 4, None, Some("Guest"), Some("House"), false);
        insert(&db, 5, Some(""), Some("Guest"), Some("House"), false);
        // 母艦から取り寄せた曲は除き、手元から母艦へ送った曲 (着地先なし) は入れる。
        insert_unchecked(&db, 10);
        insert_unchecked(&db, 11);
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
            db.pending_tags(1).unwrap().unwrap(),
            PendingTags {
                album_artist: text("Guest"),
                genre: text("House"),
                compilation: true,
                bpm: false,
                location_path: text("/m/1.mp3"),
            }
        );
        assert_eq!(db.pending_tags(2).unwrap(), None);

        // 2 回目は、後から増えた曲も、外した曲も入れない。
        insert_unchecked(&db, 12);
        assert!(!db
            .resolve_tag_recheck(1, &TagCorrections::default())
            .unwrap());
        migrate_tag_recheck(&db.conn).unwrap();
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
        db.resolve_tag_recheck(1, &TagCorrections::default())
            .unwrap();
        drop(db);
        super::super::forget_migrated(dir.path());
        assert_eq!(
            pending(&Database::open(dir.path()).unwrap()),
            Vec::<i64>::new()
        );
    }

    /// 利用者が値を決めた項目だけが待ちから外れ、残りの項目は待ち続ける。全部決まれば曲ごと外れる。
    #[test]
    fn deciding_a_field_leaves_the_others_waiting() {
        type Edit = fn(&Database);
        fn update(db: &Database, f: impl FnOnce(&mut TrackEdit)) {
            let mut e = TrackEdit::default();
            f(&mut e);
            db.update_track(1, &CheckedTrackEdit::new(&e).unwrap())
                .unwrap();
        }
        let album_artist: Edit = |db| update(db, |e| e.album_artist = Some("Guest".into()));
        let genre: Edit = |db| update(db, |e| e.genre = Some("House".into()));
        let genre_tags: Edit = |db| {
            db.edit_genre_tags(1, &["Acid"], &[]).unwrap();
        };
        let same_genre_tags: Edit = |db| {
            db.edit_genre_tags(1, &["house"], &[]).unwrap();
        };
        let compilation: Edit = |db| update(db, |e| e.compilation = Some(false));
        let other: Edit = |db| {
            update(db, |e| {
                e.name = Some("New".into());
                e.artist = Some("Someone".into());
                e.rating = Some(80);
            })
        };
        let all = (text("Guest"), text("House"), true);
        for (edits, expected) in [
            (vec![album_artist], Some((None, text("House"), true))),
            (vec![genre], Some((text("Guest"), None, true))),
            (vec![genre_tags], Some((text("Guest"), None, true))),
            (vec![same_genre_tags], Some(all.clone())),
            (
                vec![compilation],
                Some((text("Guest"), text("House"), false)),
            ),
            (vec![other], Some(all)),
            (vec![album_artist, genre, compilation], None),
        ] {
            let db = Database::open_memory().unwrap();
            insert_unchecked(&db, 1);
            insert_unchecked(&db, 2);
            requeue(&db);
            for edit in &edits {
                edit(&db);
            }
            assert_eq!(fields(&db, 1), expected);
            assert_eq!(queue_len(&db), if expected.is_some() { 2 } else { 1 });
            assert!(fields(&db, 2).is_some(), "ほかの曲には触らない");
        }
    }

    /// BPM を決めたら (空にしたときも) BPM だけが待ちから外れ、あとからファイルの値を入れない。
    #[test]
    fn deciding_the_bpm_leaves_the_others_waiting() {
        let found = TagCorrections {
            bpm: Some(128),
            ..Default::default()
        };
        for (edited, expected) in [
            (None, Some(128)),
            (Some(Some(140)), Some(140)),
            (Some(None), None),
        ] {
            let db = Database::open_memory().unwrap();
            insert_with_bpm(&db, 1, "/m/a.m4a", None);
            db.conn
                .execute("UPDATE tracks SET compilation = 0", [])
                .unwrap();
            requeue(&db);
            let edit = TrackEdit {
                name: Some("New".into()),
                bpm: edited,
                ..Default::default()
            };
            db.update_track(1, &CheckedTrackEdit::new(&edit).unwrap())
                .unwrap();
            let waiting = db.pending_tags(1).unwrap().unwrap();
            assert_eq!((waiting.bpm, waiting.compilation), (edited.is_none(), true));

            let fixed = db.resolve_tag_recheck(1, &found).unwrap();
            assert_eq!(fixed, edited.is_none());
            let track = db.get_track_by_track_id(1).unwrap().unwrap();
            assert_eq!(track.bpm, expected);
        }
    }

    /// 曲を消すと待ちからも消える。別の経路で曲だけが消えた行は片付けられる。
    #[test]
    fn entries_follow_deleted_tracks() {
        let db = Database::open_memory().unwrap();
        for id in 1..=3 {
            insert_unchecked(&db, id);
        }
        requeue(&db);
        db.delete_tracks(&[1]).unwrap();
        assert_eq!((pending(&db), queue_len(&db)), (vec![2, 3], 2));

        db.conn
            .execute("DELETE FROM tracks WHERE track_id = 2", [])
            .unwrap();
        assert_eq!(queue_len(&db), 2);
        db.drop_orphan_tag_rechecks().unwrap();
        assert_eq!((pending(&db), queue_len(&db)), (vec![3], 1));
    }

    /// 待ちの表だけの書き込みでは一覧のキャッシュを捨てない。曲を直したときは捨てる。
    #[test]
    fn queue_writes_do_not_count_as_a_list_change() {
        use std::cell::Cell;
        let db = Database::open_memory().unwrap();
        for id in 1..=5 {
            insert_unchecked(&db, id);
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
        let keep = TagCorrections::default();
        let album_artist = TagCorrections {
            album_artist: text("Various Artists"),
            ..Default::default()
        };
        let genre = TagCorrections {
            genre: text("House Techno"),
            ..Default::default()
        };
        let compilation = TagCorrections {
            compilation: true,
            ..Default::default()
        };
        assert!(!db.resolve_tag_recheck(1, &keep).unwrap());
        assert!(!db.resolve_tag_recheck(1, &album_artist).unwrap());
        db.drop_orphan_tag_rechecks().unwrap();
        assert_eq!(pending(&db), vec![2, 3, 4, 5]);
        assert_eq!(probe(), 1);

        for (n, (id, new)) in [(2, album_artist), (3, genre), (4, compilation)]
            .iter()
            .enumerate()
        {
            assert!(db.resolve_tag_recheck(*id, new).unwrap());
            db.settle_list_cache();
            assert_eq!(probe(), n + 2, "{new:?}");
        }
    }
}

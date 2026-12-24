use super::*;

thread_local! {
    /// `same_file` の差し替え (大文字小文字を区別しないファイルシステムを Linux で真似る)。
    pub(super) static SAME_FILE: std::cell::Cell<Option<fn(&std::path::Path, &std::path::Path) -> bool>> =
        const { std::cell::Cell::new(None) };
}
use crate::models::{SmartOp, SmartRule};

fn db_with_tracks(n: i64) -> Database {
    let db = Database::open_memory().unwrap();
    let tx = db.write_txn().unwrap();
    for id in 1..=n {
        tx.execute(
            "INSERT INTO tracks (track_id, persistent_id, name, artist, genre, year, rating, file_exists)
             VALUES (?1, printf('%016X', ?1), ?2, 'Artist', 'House', 2000, 60, 1)",
            rusqlite::params![id, format!("T{id}")],
        )
        .unwrap();
    }
    tx.commit().unwrap();
    db
}

fn track(db: &Database, id: i64) -> Track {
    db.get_track_by_track_id(id).unwrap().unwrap()
}

fn desktop() -> Journal {
    Journal::new(Source::Desktop, None)
}

fn edit(f: impl FnOnce(&mut TrackEdit)) -> TrackEdit {
    let mut e = TrackEdit::default();
    f(&mut e);
    e
}

fn undo_ok(db: &Database, id: i64) -> (ActivitySummary, usize, usize) {
    match undo(db, id, false, Source::Desktop).unwrap() {
        UndoOutcome::Undone {
            activity,
            reverted,
            skipped,
            ..
        } => (activity, reverted, skipped),
        other => panic!("expected undone: {other:?}"),
    }
}

fn row(db: &Database, id: i64) -> ActivityRow {
    db.get_activity(id).unwrap().unwrap()
}

fn count(db: &Database) -> i64 {
    db.conn
        .query_row("SELECT COUNT(*) FROM activity_log", [], |r| r.get(0))
        .unwrap()
}

fn members(db: &Database, playlist_id: i64) -> Vec<i64> {
    db.get_static_playlist_track_ids(playlist_id).unwrap()
}

fn criteria(rules: usize) -> SmartCriteria {
    SmartCriteria {
        match_all: true,
        rules: (0..rules)
            .map(|i| SmartRule {
                field: "name".into(),
                op: SmartOp::Is,
                value: format!("v{i}"),
            })
            .collect(),
        groups: vec![],
        limit: None,
        sort_by: None,
        sort_desc: false,
        then_by: Vec::new(),
    }
}

// covers: activity.recordsOnlyActualChanges, activity.trackChangesUndo, activity.undoIsFinal
#[test]
fn metadata_edit_is_recorded_and_undone() {
    let db = db_with_tracks(2);
    let mut j = desktop();
    let e = edit(|e| {
        e.name = Some("New".into());
        e.year = Some(Some(1999));
        e.key_camelot_user = Some(Some("8a".into()));
    });
    j.apply_track_edit(&db, 1, &e).unwrap().unwrap();
    let rec = j.commit(&db).unwrap();
    assert!(rec.undoable);
    assert_eq!(rec.kind, "track_edit");
    assert_eq!(rec.item_count, 1);
    assert_eq!(rec.summary, "「New」を編集");
    assert_eq!(rec.source, "desktop");

    let d = detail(&db, rec.id).unwrap().unwrap();
    let fields: Vec<&str> = d.changes.iter().map(|c| c.field.as_str()).collect();
    assert_eq!(fields, vec!["name", "year", "keyCamelotUser"]);

    let (undo_entry, reverted, skipped) = undo_ok(&db, rec.id);
    assert_eq!((reverted, skipped), (3, 0));
    let t = track(&db, 1);
    assert_eq!(t.name.as_deref(), Some("T1"));
    assert_eq!(t.year, Some(2000));
    assert_eq!(t.key_camelot_user, None);

    // 取り消しの記録と元の記録の紐付け。
    assert_eq!(undo_entry.kind, "undo");
    assert_eq!(undo_entry.undo_state, "unavailable");
    assert_eq!(undo_entry.undo_of, Some(rec.id));
    let orig = row(&db, rec.id);
    assert_eq!(orig.undo_state, "undone");
    assert_eq!(orig.undo_activity_id, Some(undo_entry.id));
    assert!(orig.undone_at.is_some());

    // 取り消し済みは再度取り消せない。取り消しの記録も取り消せない (redo なし)。
    assert!(matches!(
        undo(&db, rec.id, false, Source::Desktop),
        Err(UndoError::AlreadyUndone)
    ));
    assert!(matches!(
        undo(&db, undo_entry.id, false, Source::Desktop),
        Err(UndoError::NotUndoable(_))
    ));
    assert!(matches!(
        undo(&db, 9999, false, Source::Desktop),
        Err(UndoError::NotFound)
    ));
}

// covers: activityUi.keyOverrideUndoReloadsThatTrackOnly
#[test]
fn undo_reports_tracks_whose_key_override_changed() {
    let db = db_with_tracks(2);
    // Key の上書きを含む編集: 取り消すと解析結果マップを引き直す曲として返す。
    let mut j = desktop();
    j.apply_track_edit(
        &db,
        1,
        &edit(|e| e.key_camelot_user = Some(Some("8a".into()))),
    )
    .unwrap()
    .unwrap();
    j.apply_track_edit(&db, 2, &edit(|e| e.name = Some("N".into())))
        .unwrap()
        .unwrap();
    let rec = j.commit(&db).unwrap();
    assert!(rec.analysis_track_ids.is_empty(), "記録の通知には入れない");
    match undo(&db, rec.id, false, Source::Desktop).unwrap() {
        UndoOutcome::Undone {
            activity,
            analysis_track_ids,
            ..
        } => {
            assert_eq!(analysis_track_ids, vec![1]);
            assert_eq!(
                recorded_of(&activity, &analysis_track_ids).analysis_track_ids,
                vec![1]
            );
        }
        other => panic!("{other:?}"),
    }

    // Key に触れない編集の取り消しは空 (画面は解析結果を引き直さない)。
    let mut j = desktop();
    j.apply_track_edit(&db, 1, &edit(|e| e.year = Some(Some(1990))))
        .unwrap()
        .unwrap();
    let rec = j.commit(&db).unwrap();
    match undo(&db, rec.id, false, Source::Desktop).unwrap() {
        UndoOutcome::Undone {
            analysis_track_ids, ..
        } => assert!(analysis_track_ids.is_empty()),
        other => panic!("{other:?}"),
    }
}

// covers: activity.recordsOnlyActualChanges
#[test]
fn unchanged_edit_is_not_recorded() {
    let db = db_with_tracks(1);
    let mut j = desktop();
    j.apply_track_edit(&db, 1, &edit(|e| e.name = Some("T1".into())))
        .unwrap();
    assert!(j.commit(&db).is_none());
    // 存在しない曲も記録しない。
    let mut j = desktop();
    assert!(j
        .apply_track_edit(&db, 42, &edit(|e| e.name = Some("X".into())))
        .unwrap()
        .is_none());
    assert!(j.commit(&db).is_none());
    assert_eq!(count(&db), 0);
}

// covers: activity.oneEntryPerOperation, activity.trackChangesUndo
#[test]
fn rating_single_and_many() {
    let db = db_with_tracks(3);
    let mut j = desktop();
    j.set_rating(&db, &[1], 80).unwrap();
    let rec = j.commit(&db).unwrap();
    assert_eq!(rec.kind, "rating");
    assert_eq!(rec.summary, "「T1」の評価 ★3 → ★4");
    undo_ok(&db, rec.id);
    assert_eq!(track(&db, 1).rating, Some(60));

    // 複数曲は 1 件。
    let mut j = desktop();
    j.set_rating(&db, &[1, 2, 3], 100).unwrap();
    let rec = j.commit(&db).unwrap();
    assert_eq!(rec.item_count, 3);
    assert_eq!(rec.summary, "3 曲の評価を ★5 に");
    assert_eq!(count(&db), 3); // 単曲 + その取り消し + 複数曲
    let (_, reverted, _) = undo_ok(&db, rec.id);
    assert_eq!(reverted, 3);
    for id in 1..=3 {
        assert_eq!(track(&db, id).rating, Some(60));
    }
}

// covers: genre.undoRestoresDbAndFile
#[test]
fn genre_tags_undo() {
    let db = db_with_tracks(2);
    let mut j = desktop();
    j.edit_genre_tags(&db, &[1, 2], &["Techno"], &[]).unwrap();
    let rec = j.commit(&db).unwrap();
    assert_eq!(rec.kind, "genre_tags");
    assert_eq!(rec.summary, "2 曲: ジャンル「Techno」を追加");
    assert_eq!(track(&db, 1).genre.as_deref(), Some("House Techno"));
    undo_ok(&db, rec.id);
    assert_eq!(track(&db, 1).genre.as_deref(), Some("House"));
    assert_eq!(track(&db, 2).genre.as_deref(), Some("House"));
}

// covers: activity.recordsOnlyActualChanges, activity.trackChangesUndo
#[test]
fn tags_record_only_changed_tracks() {
    let db = db_with_tracks(3);
    db.add_tag_to_tracks(&[1], "mood:dreamy").unwrap();
    let mut j = desktop();
    j.add_tag(&db, &[1, 2, 3], "mood:dreamy").unwrap();
    let rec = j.commit(&db).unwrap();
    assert_eq!(rec.kind, "tags");
    assert_eq!(rec.item_count, 2, "既に付いていた曲 1 は記録しない");
    assert_eq!(rec.summary, "2 曲: タグ「mood:dreamy」を追加");
    undo_ok(&db, rec.id);
    assert_eq!(
        db.get_track_tags(1).unwrap().len(),
        1,
        "もともと付いていた分は残す"
    );
    assert!(db.get_track_tags(2).unwrap().is_empty());
    assert!(db.get_track_tags(3).unwrap().is_empty());

    let mut j = desktop();
    j.remove_tag(&db, &[1, 2], "mood:dreamy").unwrap();
    let rec = j.commit(&db).unwrap();
    assert_eq!(rec.item_count, 1);
    undo_ok(&db, rec.id);
    assert_eq!(db.get_track_tags(1).unwrap().len(), 1);

    // 何も変わらなければ記録しない。
    let mut j = desktop();
    j.remove_tag(&db, &[2], "mood:dreamy").unwrap();
    assert!(j.commit(&db).is_none());
}

// covers: activity.playlistChangesUndo
#[test]
fn playlist_track_ops_undo() {
    use crate::library::playlists as pl;
    let db = db_with_tracks(4);
    let p = db.create_playlist("Set", None, false).unwrap().playlist_id;
    pl::add_tracks(&db, p, &[1, 2]).unwrap();

    let cases: Vec<(&str, Box<dyn Fn(&Database)>)> = vec![
        (
            "「Set」に 2 曲を追加",
            Box::new(move |db| pl::add_tracks(db, p, &[3, 4]).map(|_| ()).unwrap()),
        ),
        (
            "「Set」から 1 曲を削除",
            Box::new(move |db| pl::remove_track(db, p, 1).unwrap()),
        ),
        (
            "「Set」を並べ替え",
            Box::new(move |db| {
                pl::reorder_tracks_from(db, p, &[1, 2], &[2, 1])
                    .map(|_| ())
                    .unwrap()
            }),
        ),
        (
            "「Set」の曲を置き換え",
            Box::new(move |db| pl::replace_tracks(db, p, &[4, 3]).unwrap()),
        ),
    ];
    for (summary, op) in cases {
        let mut j = desktop();
        j.playlist_tracks(&db, p, || -> Result<(), ()> {
            op(&db);
            Ok(())
        })
        .unwrap();
        let rec = j.commit(&db).unwrap();
        assert_eq!(rec.summary, summary);
        assert_eq!(rec.kind, "playlist_tracks");
        assert_ne!(members(&db, p), vec![1, 2]);
        undo_ok(&db, rec.id);
        assert_eq!(members(&db, p), vec![1, 2], "{summary}");
    }
}

// covers: activity.playlistChangesUndo
#[test]
fn playlist_rename_and_smart_criteria_undo() {
    let db = db_with_tracks(1);
    let p = db.create_playlist("Old", None, false).unwrap().playlist_id;
    let mut j = desktop();
    j.rename_playlist(&db, p, "New").unwrap();
    let rec = j.commit(&db).unwrap();
    assert_eq!(rec.summary, "プレイリスト名「Old」→「New」");
    undo_ok(&db, rec.id);
    assert_eq!(db.get_playlist(p).unwrap().unwrap().name, "Old");

    let s = db
        .create_smart_playlist("Smart", &criteria(1))
        .unwrap()
        .playlist_id;
    let mut j = desktop();
    j.set_smart_criteria(&db, s, &criteria(2)).unwrap();
    let rec = j.commit(&db).unwrap();
    assert_eq!(rec.kind, "smart_criteria");
    undo_ok(&db, rec.id);
    assert_eq!(db.get_smart_criteria(s).unwrap(), Some(criteria(1)));

    // 通常プレイリストに条件を付けた変更の Undo は条件を外す。
    let mut j = desktop();
    j.set_smart_criteria(&db, p, &criteria(1)).unwrap();
    let rec = j.commit(&db).unwrap();
    undo_ok(&db, rec.id);
    assert_eq!(db.get_smart_criteria(p).unwrap(), None);
    assert!(!db.get_playlist(p).unwrap().unwrap().is_smart);
}

// covers: activity.createdPlaylistUndo
#[test]
fn playlist_create_undo_deletes_only_when_empty() {
    let db = db_with_tracks(2);
    let created = db.create_playlist("Fresh", None, false).unwrap();
    let mut j = desktop();
    j.created_playlist(&db, &created);
    let rec = j.commit(&db).unwrap();
    assert_eq!(rec.summary, "プレイリスト「Fresh」を作成");
    undo_ok(&db, rec.id);
    assert!(db.get_playlist(created.playlist_id).unwrap().is_none());

    // 曲が入ったら衝突。
    let created = db.create_playlist("Busy", None, false).unwrap();
    let mut j = desktop();
    j.created_playlist(&db, &created);
    let rec = j.commit(&db).unwrap();
    db.add_tracks_to_playlist(created.playlist_id, &[1])
        .unwrap();
    match undo(&db, rec.id, false, Source::Desktop).unwrap() {
        UndoOutcome::Conflict {
            conflicts,
            revertable,
        } => {
            assert_eq!(revertable, 0);
            assert_eq!(conflicts.len(), 1);
            assert_eq!(conflicts[0].target, "Busy");
            assert_eq!(conflicts[0].reason, "changed");
        }
        other => panic!("{other:?}"),
    }
    assert!(db.get_playlist(created.playlist_id).unwrap().is_some());
    assert_eq!(row(&db, rec.id).undo_state, "available");
}

/// 作成 + 曲の追加を group で 1 件にした記録は、その曲目のままならプレイリストごと消せる。
// covers: activity.createdPlaylistUndo
#[test]
fn grouped_create_and_add_undo() {
    let db = db_with_tracks(2);
    let created = db.create_playlist("Dup", None, false).unwrap();
    let p = created.playlist_id;
    let mut j = Journal::new(Source::Desktop, Some("g1".into()));
    j.created_playlist(&db, &created);
    let first = j.commit(&db).unwrap();
    let mut j = Journal::new(Source::Desktop, Some("g1".into()));
    j.playlist_tracks(&db, p, || {
        crate::library::playlists::add_tracks(&db, p, &[1, 2])
    })
    .unwrap();
    let merged = j.commit(&db).unwrap();
    assert_eq!(merged.id, first.id);
    assert_eq!(merged.summary, "プレイリスト「Dup」を作成");
    assert_eq!(merged.kind, "playlist_create");
    assert_eq!(count(&db), 1);
    undo_ok(&db, merged.id);
    assert!(db.get_playlist(p).unwrap().is_none());
}

// covers: activity.deletedPlaylistRestored
#[test]
fn playlist_delete_restores_same_persistent_id() {
    let db = db_with_tracks(3);
    let folder = db.create_playlist("Folder", None, true).unwrap();
    let parent_pid = folder.persistent_id.clone().unwrap();
    let p = db
        .create_playlist("Gone", Some(&parent_pid), false)
        .unwrap();
    db.add_tracks_to_playlist(p.playlist_id, &[3, 1, 3])
        .unwrap();

    let mut j = desktop();
    j.delete_playlist(&db, p.playlist_id, false).unwrap();
    let rec = j.commit(&db).unwrap();
    assert_eq!(rec.summary, "プレイリスト「Gone」を削除");
    assert!(rec.undoable);
    assert!(db.get_playlist(p.playlist_id).unwrap().is_none());

    undo_ok(&db, rec.id);
    let restored = db
        .get_playlist_by_persistent_id(p.persistent_id.as_deref().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(restored.name, "Gone");
    assert_eq!(
        restored.parent_persistent_id.as_deref(),
        Some(parent_pid.as_str())
    );
    assert_eq!(members(&db, restored.playlist_id), vec![3, 1, 3]);

    // 親フォルダが消えていたら衝突。
    let mut j = desktop();
    j.delete_playlist(&db, restored.playlist_id, false).unwrap();
    let rec = j.commit(&db).unwrap();
    db.delete_playlist(folder.playlist_id).unwrap();
    match undo(&db, rec.id, false, Source::Desktop).unwrap() {
        UndoOutcome::Conflict { conflicts, .. } => {
            assert_eq!(conflicts[0].field, "parent");
            assert_eq!(conflicts[0].reason, "missing");
        }
        other => panic!("{other:?}"),
    }
}

// covers: activity.recordOnlyOperations
#[test]
fn folder_delete_and_artwork_are_not_undoable() {
    let db = db_with_tracks(2);
    let folder = db.create_playlist("F", None, true).unwrap();
    db.create_playlist("child", folder.persistent_id.as_deref(), false)
        .unwrap();
    let mut j = desktop();
    j.delete_playlist(&db, folder.playlist_id, true).unwrap();
    let rec = j.commit(&db).unwrap();
    assert!(!rec.undoable);
    assert_eq!(rec.kind, "playlist_folder_delete");
    // 中身も消したかは要約で分かる (成功のトーストは記録の要約だけ)。
    assert_eq!(rec.summary, "フォルダ「F」を中身 (1 件) ごと削除");
    let r = row(&db, rec.id);
    assert_eq!(r.undo_state, "unavailable");
    assert_eq!(r.undo_reason.as_deref(), Some(REASON_FOLDER));
    assert!(matches!(
        undo(&db, rec.id, false, Source::Desktop),
        Err(UndoError::NotUndoable(_))
    ));

    let folder = db.create_playlist("G", None, true).unwrap();
    let mut j = desktop();
    j.delete_playlist(&db, folder.playlist_id, false).unwrap();
    let rec = j.commit(&db).unwrap();
    assert_eq!(rec.summary, "フォルダ「G」を削除（中身は残しています）");

    let mut j = desktop();
    j.artwork_changed(&db, &[1, 2], false);
    let rec = j.commit(&db).unwrap();
    assert!(!rec.undoable);
    assert_eq!(rec.summary, "2 曲: アートワークを設定");
    assert_eq!(
        row(&db, rec.id).undo_reason.as_deref(),
        Some(REASON_ARTWORK)
    );
}

// covers: activity.conflictRejectsByDefault, activityUi.toastUndoRevertsOrReportsConflict
// covers: activityUi.undoCommandRetriesThenSkipsConflict
#[test]
fn conflict_rejects_by_default_and_partial_reverts_the_rest() {
    let db = db_with_tracks(2);
    let mut j = desktop();
    let e = edit(|e| {
        e.name = Some("A".into());
        e.year = Some(Some(2020));
    });
    j.apply_track_edit(&db, 1, &e).unwrap();
    j.apply_track_edit(&db, 2, &e).unwrap();
    let rec = j.commit(&db).unwrap();
    assert_eq!(rec.summary, "2 曲を更新");

    // その後、曲 1 の名前だけ別の値に変わった。
    crate::library::edit::apply_track_edit(&db, 1, &edit(|e| e.name = Some("B".into()))).unwrap();

    match undo(&db, rec.id, false, Source::Desktop).unwrap() {
        UndoOutcome::Conflict {
            conflicts,
            revertable,
        } => {
            assert_eq!(revertable, 3);
            assert_eq!(
                conflicts,
                vec![Conflict {
                    target: "A".into(),
                    field: "name".into(),
                    expected: "A".into(),
                    current: "B".into(),
                    reason: "changed",
                }]
            );
        }
        other => panic!("{other:?}"),
    }
    // 既定では何も書かない。
    assert_eq!(track(&db, 1).year, Some(2020));
    assert_eq!(track(&db, 2).name.as_deref(), Some("A"));

    // partial: 衝突しない 3 項目だけ戻す。
    match undo(&db, rec.id, true, Source::Desktop).unwrap() {
        UndoOutcome::Undone {
            reverted, skipped, ..
        } => assert_eq!((reverted, skipped), (3, 1)),
        other => panic!("{other:?}"),
    }
    assert_eq!(
        track(&db, 1).name.as_deref(),
        Some("B"),
        "衝突した項目は残す"
    );
    assert_eq!(track(&db, 1).year, Some(2000));
    assert_eq!(track(&db, 2).name.as_deref(), Some("T2"));
    assert_eq!(track(&db, 2).year, Some(2000));
    assert_eq!(row(&db, rec.id).undo_state, "undone");
}

// covers: activity.conflictRejectsByDefault
#[test]
fn missing_track_is_a_conflict() {
    let db = db_with_tracks(1);
    let mut j = desktop();
    j.set_rating(&db, &[1], 100).unwrap();
    let rec = j.commit(&db).unwrap();
    db.conn
        .execute("DELETE FROM tracks WHERE track_id = 1", [])
        .unwrap();
    match undo(&db, rec.id, true, Source::Desktop).unwrap() {
        UndoOutcome::Conflict {
            conflicts,
            revertable,
        } => {
            assert_eq!(revertable, 0);
            assert_eq!(conflicts[0].reason, "missing");
        }
        other => panic!("{other:?}"),
    }
}

/// プレイリストの曲順も persistent ID で持つ: track_id が振り直されても (再取り込みなど)
/// 衝突判定・Undo は同じ曲として扱い、いまの track_id で書き戻す。
// covers: activity.resolvesTracksByPersistentId
#[test]
fn playlist_tracks_are_resolved_by_persistent_id() {
    use crate::library::playlists as pl;
    let db = db_with_tracks(3);
    let p = db.create_playlist("Set", None, false).unwrap();
    pl::add_tracks(&db, p.playlist_id, &[1, 2]).unwrap();
    let mut j = desktop();
    j.playlist_tracks(&db, p.playlist_id, || {
        pl::add_tracks(&db, p.playlist_id, &[3])
    })
    .unwrap();
    let add = j.commit(&db).unwrap();
    let mut j = desktop();
    j.delete_playlist(&db, p.playlist_id, false).unwrap();
    let del = j.commit(&db).unwrap();

    // payload は persistent ID を持つ。
    let payload = row(&db, del.id).payload;
    assert!(payload.contains(&format!("{:016X}", 3)), "{payload}");

    // 全曲の track_id を振り直す (persistent ID は同じ)。
    db.conn
        .execute("UPDATE tracks SET track_id = track_id + 100", [])
        .unwrap();

    // 削除の Undo: 新しい track_id で復元する。
    undo_ok(&db, del.id);
    let restored = db
        .get_playlist_by_persistent_id(p.persistent_id.as_deref().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(members(&db, restored.playlist_id), vec![101, 102, 103]);

    // 追加の Undo: いまの曲順 (101,102,103) は記録時の after (pid で 1,2,3) と同じとみなす。
    undo_ok(&db, add.id);
    assert_eq!(members(&db, restored.playlist_id), vec![101, 102]);
}

/// 対象は persistent ID で引く: 行 ID が変わっても (再取り込みなど) 同じ曲を戻す。
// covers: activity.resolvesTracksByPersistentId
#[test]
fn tracks_are_resolved_by_persistent_id() {
    let db = db_with_tracks(1);
    let mut j = desktop();
    j.set_rating(&db, &[1], 100).unwrap();
    let rec = j.commit(&db).unwrap();
    db.conn
        .execute("UPDATE tracks SET track_id = 77 WHERE track_id = 1", [])
        .unwrap();
    undo_ok(&db, rec.id);
    assert_eq!(track(&db, 77).rating, Some(60));
}

// covers: activity.followUpChangesMerge, activityUi.toastsCapAtThreeAndCollapse
#[test]
fn group_merges_within_window_and_same_source() {
    let db = db_with_tracks(3);
    let t0 = Utc::now();
    let g = || Some("save-1".to_string());

    let mut j = Journal::new(Source::Desktop, g());
    j.apply_track_edit(&db, 1, &edit(|e| e.name = Some("X".into())))
        .unwrap();
    let a = j.commit_at(&db, t0).unwrap();

    // 同じ曲・同じ項目をもう一度: before は最初の値のまま、after を更新。
    let mut j = Journal::new(Source::Desktop, g());
    j.apply_track_edit(&db, 1, &edit(|e| e.name = Some("Y".into())))
        .unwrap();
    j.add_tag(&db, &[1, 2], "bridge").unwrap();
    let b = j.commit_at(&db, t0 + Duration::seconds(30)).unwrap();
    assert_eq!(a.id, b.id);
    assert_eq!(b.item_count, 2);
    assert_eq!(b.kind, "track_edit");
    assert_eq!(b.summary, "2 曲を更新");
    let d = detail(&db, a.id).unwrap().unwrap();
    let name = d.changes.iter().find(|c| c.field == "name").unwrap();
    assert_eq!(
        (name.before.clone(), name.after.clone()),
        ("T1".into(), "Y".into())
    );
    assert_eq!(count(&db), 1);

    // 出所が違えば合流しない。
    let mut j = Journal::new(Source::Api, g());
    j.set_rating(&db, &[3], 100).unwrap();
    let c = j.commit_at(&db, t0 + Duration::seconds(40)).unwrap();
    assert_ne!(c.id, a.id);

    // 窓を過ぎたら新しい記録。
    let mut j = Journal::new(Source::Desktop, g());
    j.set_rating(&db, &[3], 20).unwrap();
    let late = j
        .commit_at(&db, t0 + Duration::seconds(30 + GROUP_WINDOW_SECS + 1))
        .unwrap();
    assert_ne!(late.id, a.id);

    // まとめて戻すと名前もタグも戻る。
    undo_ok(&db, a.id);
    assert_eq!(track(&db, 1).name.as_deref(), Some("T1"));
    assert!(db.get_track_tags(1).unwrap().is_empty());

    // 取り消し済みの記録には合流しない。
    let mut j = Journal::new(Source::Desktop, Some("save-1".into()));
    j.set_rating(&db, &[2], 100).unwrap();
    let after_undo = j.commit(&db).unwrap();
    assert_ne!(after_undo.id, a.id);
}

fn insert_row(db: &Database, at: &str, source: &str) -> i64 {
    db.insert_activity(&NewActivity {
        at,
        source,
        kind: "rating",
        summary: "x",
        item_count: 1,
        group_key: None,
        undo_state: "unavailable",
        undo_reason: None,
        payload: "[]",
        undo_of: None,
    })
    .unwrap()
}

/// 件数の上限: 出所ごとに新しい順で MAX_ENTRIES 件。
// covers: activity.retentionLimits
#[test]
fn retention_prunes_by_count_per_source() {
    let db = db_with_tracks(1);
    let now = Utc::now();
    let recent = fmt_time(now - Duration::days(1));
    let tx = db.write_txn().unwrap();
    let desktop_ids: Vec<i64> = (0..5)
        .map(|_| insert_row(&db, &recent, "desktop"))
        .collect();
    for _ in 0..(MAX_ENTRIES + 10) {
        insert_row(&db, &recent, "api");
    }
    tx.commit().unwrap();
    // API の記録を 1 件足すと API は MAX_ENTRIES 件に刈られるが、それより古いデスクトップの記録は残る。
    let mut j = Journal::new(Source::Api, None);
    j.set_rating(&db, &[1], 100).unwrap();
    let rec = j.commit_at(&db, now).unwrap();
    assert!(db.get_activity(rec.id).unwrap().is_some());
    let api: i64 = db
        .conn
        .query_row(
            "SELECT COUNT(*) FROM activity_log WHERE source = 'api'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(api, MAX_ENTRIES);
    for id in desktop_ids {
        assert!(
            db.get_activity(id).unwrap().is_some(),
            "desktop #{id} は残る"
        );
    }
}

/// 期間の上限: 90 日より古い記録は、件数が上限未満でも消える。
/// (古い行を最後に足す = id が最大なので、件数の規則では消えない。期間の規則が壊れたら落ちる。)
// covers: activity.retentionLimits
#[test]
fn retention_prunes_by_age() {
    let db = db_with_tracks(1);
    let now = Utc::now();
    let old = fmt_time(now - Duration::days(MAX_AGE_DAYS + 1));
    let edge = fmt_time(now - Duration::days(MAX_AGE_DAYS) + Duration::minutes(1));
    let recent = fmt_time(now - Duration::days(1));
    let keep = [
        insert_row(&db, &recent, "desktop"),
        insert_row(&db, &edge, "desktop"),
    ];
    let gone = [
        insert_row(&db, &old, "desktop"),
        insert_row(&db, &old, "api"),
    ];
    let mut j = desktop();
    j.set_rating(&db, &[1], 100).unwrap();
    let rec = j.commit_at(&db, now).unwrap();
    for id in keep.iter().chain([&rec.id]) {
        assert!(db.get_activity(*id).unwrap().is_some(), "#{id} は残る");
    }
    for id in gone {
        assert!(
            db.get_activity(id).unwrap().is_none(),
            "#{id} は 90 日超で消える"
        );
    }
    assert_eq!(count(&db), 3);
}

// covers: activity.over5000IsNotUndoable
#[test]
fn huge_operation_is_recorded_without_undo() {
    let n = MAX_UNDO_ITEMS as i64 + 1;
    let db = db_with_tracks(n);
    let ids: Vec<i64> = (1..=n).collect();
    let mut j = desktop();
    j.set_rating(&db, &ids, 100).unwrap();
    let rec = j.commit(&db).unwrap();
    assert!(!rec.undoable);
    assert_eq!(rec.item_count, n);
    let r = row(&db, rec.id);
    assert_eq!(r.undo_state, "unavailable");
    assert_eq!(r.undo_reason.as_deref(), Some(REASON_TOO_LARGE));
    assert_eq!(r.payload, "[]");

    // ちょうど上限なら Undo できる。
    let ids: Vec<i64> = (1..=MAX_UNDO_ITEMS as i64).collect();
    let mut j = desktop();
    j.set_rating(&db, &ids, 40).unwrap();
    assert!(j.commit(&db).unwrap().undoable);
}

/// 仕様: 5000 件の上限は対象の曲数で数えるので、2501 曲の 2 項目を変えても戻せる。
/// いまは変更の数 (曲 × 項目) で数え、戻せない記録になる。直したら should_panic を外す。
// covers: activity.over5000IsNotUndoable
#[test]
#[should_panic(expected = "上限以下の曲数なら戻せる")]
fn spec_undo_limit_counts_tracks_not_changed_fields() {
    let n = MAX_UNDO_ITEMS as i64 / 2 + 1;
    let db = db_with_tracks(n);
    let e = edit(|e| {
        e.name = Some("New".into());
        e.year = Some(Some(1999));
    });
    let mut j = desktop();
    for id in 1..=n {
        j.apply_track_edit(&db, id, &e).unwrap().unwrap();
    }
    let rec = j.commit(&db).unwrap();
    assert_eq!(rec.item_count, n);
    assert!(rec.undoable, "上限以下の曲数なら戻せる");

    undo_ok(&db, rec.id);
    for id in [1, n] {
        let t = track(&db, id);
        assert_eq!((t.name, t.year), (Some(format!("T{id}")), Some(2000)));
    }
}

// covers: activity.followUpChangesMerge, activity.over5000IsNotUndoable, activity.retentionLimits
#[test]
fn constants_are_fixed() {
    assert_eq!(MAX_ENTRIES, 1000);
    assert_eq!(MAX_AGE_DAYS, 90);
    assert_eq!(MAX_UNDO_ITEMS, 5000);
    assert_eq!(GROUP_WINDOW_SECS, 120);
}

// covers: activityUi.historyReloadKeepsLoadedRows
#[test]
fn list_pages_newest_first() {
    let db = db_with_tracks(1);
    let mut ids = Vec::new();
    for r in [20, 40, 80, 100] {
        let mut j = desktop();
        j.set_rating(&db, &[1], r).unwrap();
        if let Some(rec) = j.commit(&db) {
            ids.push(rec.id);
        }
    }
    let page = list(&db, 2, None).unwrap();
    assert_eq!(
        page.iter().map(|a| a.id).collect::<Vec<_>>(),
        vec![ids[3], ids[2]]
    );
    let next = list(&db, 2, Some(ids[2])).unwrap();
    assert_eq!(
        next.iter().map(|a| a.id).collect::<Vec<_>>(),
        vec![ids[1], ids[0]]
    );
}

// ===== 第 2 段: ファイルの場所・同期・削除 =====

/// 整理先を設定した一時ディレクトリと、`Unknown Artist/Unknown Album/` に置いた曲 1 つ。
fn organized_library() -> (tempfile::TempDir, Database, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let src_dir = dir.path().join("Unknown Artist").join("Unknown Album");
    std::fs::create_dir_all(&src_dir).unwrap();
    let src = src_dir.join("01 Track 01.mp3");
    std::fs::write(&src, b"dummy audio").unwrap();
    let db = Database::open_memory().unwrap();
    let loc = src.to_string_lossy().to_string();
    db.conn
        .execute(
            "INSERT INTO tracks (track_id, persistent_id, name, location_path, location_raw, file_exists)
             VALUES (1, '000000000000000A', 'Track 01', ?1, ?1, 1)",
            [&loc],
        )
        .unwrap();
    db.set_state("library_root", &dir.path().to_string_lossy())
        .unwrap();
    (dir, db, src)
}

fn location(db: &Database) -> String {
    track(db, 1).location_path.unwrap()
}

/// 整理で動く編集 (曲名・アーティスト・アルバム)。
fn moving_edit(name: &str) -> TrackEdit {
    edit(|e| {
        e.name = Some(name.into());
        e.artist = Some("Artist".into());
        e.album = Some("Album".into());
    })
}

fn edit_and_commit(db: &Database, e: &TrackEdit) -> Recorded {
    let mut j = desktop();
    j.apply_track_edit(db, 1, e).unwrap().unwrap();
    j.commit(db).unwrap()
}

fn conflict_reasons(outcome: UndoOutcome) -> Vec<(String, &'static str)> {
    match outcome {
        UndoOutcome::Conflict { conflicts, .. } => {
            conflicts.into_iter().map(|c| (c.field, c.reason)).collect()
        }
        other => panic!("expected conflict: {other:?}"),
    }
}

// covers: activity.organizedMoveUndo
#[test]
fn organized_move_is_recorded_and_undone_to_the_original_path() {
    let (_dir, db, src) = organized_library();
    let original = src.to_string_lossy().to_string();
    let rec = edit_and_commit(&db, &moving_edit("Song"));
    let moved = location(&db);
    assert_ne!(moved, original);
    assert!(!src.exists());
    assert!(std::path::Path::new(&moved).exists());

    let payload: Vec<Change> = serde_json::from_str(&row(&db, rec.id).payload).unwrap();
    let loc = payload
        .iter()
        .find_map(|c| match c {
            Change::TrackLocation {
                from,
                to,
                moved,
                size,
                mtime,
                ..
            } => Some((from.clone(), to.clone(), *moved, *size, *mtime)),
            _ => None,
        })
        .unwrap();
    assert_eq!(loc.0.as_deref(), Some(original.as_str()));
    assert_eq!(loc.1, moved);
    assert!(loc.2);
    assert_eq!(loc.3, Some(b"dummy audio".len() as u64));
    assert!(loc.4.is_some());
    // 詳細には場所の変更が出る。
    let d = detail(&db, rec.id).unwrap().unwrap();
    assert!(d.changes.iter().any(|c| c.field == "location"));

    let (_, reverted, _) = undo_ok(&db, rec.id);
    assert!(reverted >= 2);
    // 元のパスそのものへ戻り、メタデータを戻しても整理で動き直さない。
    assert!(src.exists());
    assert!(!std::path::Path::new(&moved).exists());
    assert_eq!(location(&db), original);
    assert_eq!(track(&db, 1).name.as_deref(), Some("Track 01"));
    assert_eq!(track(&db, 1).artist.filter(|a| !a.is_empty()), None);
}

// covers: activity.movedFileConflicts
#[test]
fn organized_move_undo_refuses_when_the_original_path_is_occupied() {
    let (_dir, db, src) = organized_library();
    let rec = edit_and_commit(&db, &moving_edit("Song"));
    let moved = location(&db);
    std::fs::write(&src, b"someone else").unwrap();

    assert_eq!(
        conflict_reasons(undo(&db, rec.id, false, Source::Desktop).unwrap()),
        vec![("location".to_string(), "occupied")]
    );
    assert_eq!(row(&db, rec.id).undo_state, "available");
    // partial: ファイルは動かさず、メタデータ (DB) だけ戻す。
    match undo(&db, rec.id, true, Source::Desktop).unwrap() {
        UndoOutcome::Undone {
            reverted, skipped, ..
        } => assert_eq!((reverted, skipped), (3, 1)),
        other => panic!("{other:?}"),
    }
    assert_eq!(location(&db), moved);
    assert!(std::path::Path::new(&moved).exists());
    assert_eq!(std::fs::read(&src).unwrap(), b"someone else");
    assert_eq!(track(&db, 1).name.as_deref(), Some("Track 01"));
    assert_eq!(row(&db, rec.id).undo_state, "undone");
}

/// 整理の記録の後、同じ曲を (アプリで) 編集してタグを書き戻しても、取り消しは「変更済み」にならない。
fn audio_library() -> (tempfile::TempDir, Database, std::path::PathBuf) {
    let (dir, db, src) = organized_library();
    std::fs::write(&src, include_bytes!("../analyzer/testdata/tone.mp3")).unwrap();
    (dir, db, src)
}

fn file_title(path: &str) -> Option<String> {
    use lofty::file::TaggedFileExt;
    use lofty::tag::Accessor;
    let tagged = lofty::probe::Probe::open(path).unwrap().read().unwrap();
    let tag = tagged.primary_tag().or_else(|| tagged.first_tag());
    tag.and_then(|t| t.title().map(|g| g.to_string()))
}

// covers: activity.undoRestoresFileTags, activity.movedFileConflicts
#[test]
fn organized_move_undo_after_a_later_edit_of_the_same_file() {
    let (_dir, db, src) = audio_library();
    let original = src.to_string_lossy().to_string();
    let first = edit_and_commit(&db, &moving_edit("Song"));
    let moved = location(&db);
    assert_ne!(moved, original);
    // 後の編集 (整理で動かない項目) がタグを書き戻し、ファイルのサイズ・更新時刻が変わる。
    std::thread::sleep(std::time::Duration::from_millis(20));
    let later = edit_and_commit(&db, &edit(|e| e.comments = Some("later".into())));
    assert_ne!(later.id, first.id);
    assert_eq!(location(&db), moved, "整理で動かない編集");

    // 後の編集から順に戻す。どちらもアプリ自身の書き込みなので「変更済み」にならない。
    undo_ok(&db, later.id);
    let (_, reverted, skipped) = undo_ok(&db, first.id);
    assert!(reverted >= 2);
    assert_eq!(skipped, 0);
    assert!(src.exists());
    assert!(!std::path::Path::new(&moved).exists());
    assert_eq!(location(&db), original);
    assert_eq!(track(&db, 1).name.as_deref(), Some("Track 01"));
    assert_eq!(
        file_title(&original).as_deref(),
        Some("Track 01"),
        "タグも元の場所のファイルに戻る"
    );
}

// covers: activity.followUpChangesMerge, activity.movedFileConflicts
#[test]
fn organized_move_undo_with_a_genre_edit_in_the_same_group() {
    let (_dir, db, src) = audio_library();
    let original = src.to_string_lossy().to_string();
    // Get Info の保存: 整理で動く編集とジャンルの変更が 1 件にまとまる。
    let mut j = Journal::new(Source::Desktop, Some("save".into()));
    j.apply_track_edit(&db, 1, &moving_edit("Song"))
        .unwrap()
        .unwrap();
    let first = j.commit(&db).unwrap();
    let moved = location(&db);
    std::thread::sleep(std::time::Duration::from_millis(20));
    let mut j = Journal::new(Source::Desktop, Some("save".into()));
    j.edit_genre_tags(&db, &[1], &["Techno"], &[]).unwrap();
    let merged = j.commit(&db).unwrap();
    assert_eq!(merged.id, first.id);
    assert!(merged.undoable);

    let (_, _, skipped) = undo_ok(&db, merged.id);
    assert_eq!(skipped, 0);
    assert!(src.exists());
    assert!(!std::path::Path::new(&moved).exists());
    assert_eq!(location(&db), original);
    let t = track(&db, 1);
    assert_eq!(t.name.as_deref(), Some("Track 01"));
    assert_eq!(t.genre.filter(|g| !g.is_empty()), None);
}

// covers: activity.movedFileConflicts
#[test]
fn organized_move_undo_still_refuses_a_file_changed_outside_the_app() {
    let (_dir, db, _src) = audio_library();
    let rec = edit_and_commit(&db, &moving_edit("Song"));
    let moved = location(&db);
    // アプリが書いた後に、外のアプリが書き換えた。
    edit_and_commit(&db, &edit(|e| e.comments = Some("later".into())));
    let f = std::fs::OpenOptions::new()
        .append(true)
        .open(&moved)
        .unwrap();
    use std::io::Write;
    (&f).write_all(b"x").unwrap();
    drop(f);
    let reasons = conflict_reasons(undo(&db, rec.id, false, Source::Desktop).unwrap());
    assert!(
        reasons.contains(&("location".to_string(), "modified")),
        "{reasons:?}"
    );
}

/// 元の場所に「別のファイル」があるように見えても、同じファイル (大文字小文字だけの違い・ハードリンク) なら戻せる。
// covers: activity.movedFileConflicts
#[test]
fn organized_move_undo_when_the_original_path_is_the_same_file() {
    // ハードリンク: 実際に同じファイルを指す 2 つのパス。
    let (dir, db, src) = organized_library();
    let rec = edit_and_commit(&db, &moving_edit("Song"));
    let moved = location(&db);
    std::fs::hard_link(&moved, &src).unwrap();
    undo_ok(&db, rec.id);
    assert_eq!(location(&db), src.to_string_lossy());
    assert!(src.exists());
    assert!(!std::path::Path::new(&moved).exists());
    assert_eq!(std::fs::read(&src).unwrap(), b"dummy audio");
    // 一時的な名前は移動後のファイルのフォルダに作る。そこにも、ライブラリのどこにも残らない。
    assert_eq!(undo_leftovers(dir.path()), Vec::<std::path::PathBuf>::new());

    // 大文字小文字を区別しないファイルシステムでの、大文字小文字だけの改名を真似る: 元のパスは
    // 移動後のファイルの別名 (ハードリンク) にし、判定は差し替えて呼ばれ方を確かめる。
    let (dir2, db2, src2) = organized_library();
    let rec2 = edit_and_commit(&db2, &moving_edit("Song"));
    let moved2 = location(&db2);
    std::fs::hard_link(&moved2, &src2).unwrap();
    SAME_FILE_CALLS.with(|c| c.borrow_mut().clear());
    SAME_FILE.with(|c| {
        c.set(Some(|a, b| {
            SAME_FILE_CALLS.with(|c| c.borrow_mut().push((a.to_path_buf(), b.to_path_buf())));
            true
        }))
    });
    let out = undo(&db2, rec2.id, false, Source::Desktop);
    SAME_FILE.with(|c| c.set(None));
    assert!(matches!(out.unwrap(), UndoOutcome::Undone { .. }));
    let calls = SAME_FILE_CALLS.with(|c| c.borrow().clone());
    let pair = (src2.clone(), std::path::PathBuf::from(&moved2));
    // 検査 (元のパス, 移動後) と移動 (移動後, 元のパス) で、同じ 2 つのパスについて聞く。
    assert!(calls.contains(&pair), "{calls:?}");
    assert!(
        calls.contains(&(pair.1.clone(), pair.0.clone())),
        "{calls:?}"
    );
    assert_eq!(location(&db2), src2.to_string_lossy());
    assert_eq!(std::fs::read(&src2).unwrap(), b"dummy audio");
    assert!(!std::path::Path::new(&moved2).exists());
    assert_eq!(
        undo_leftovers(dir2.path()),
        Vec::<std::path::PathBuf>::new()
    );
}

thread_local! {
    static SAME_FILE_CALLS: std::cell::RefCell<Vec<(std::path::PathBuf, std::path::PathBuf)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// `root` の下に残った、取り消しの一時的な名前のファイル。
fn undo_leftovers(root: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    let mut dirs = vec![root.to_path_buf()];
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(&d).unwrap().filter_map(|e| e.ok()) {
            let p = e.path();
            if p.is_dir() {
                dirs.push(p);
            } else if e.file_name().to_string_lossy().contains("crateforge-undo") {
                out.push(p);
            }
        }
    }
    out
}

// covers: activity.movedFileConflicts
#[test]
fn organized_move_undo_refuses_when_the_moved_file_changed() {
    let (_dir, db, src) = organized_library();
    let rec = edit_and_commit(&db, &moving_edit("Song"));
    let moved = location(&db);
    // サイズが変わった。
    std::fs::write(&moved, b"re-encoded audio data").unwrap();
    assert_eq!(
        conflict_reasons(undo(&db, rec.id, false, Source::Desktop).unwrap()),
        vec![("location".to_string(), "modified")]
    );

    // サイズは同じで更新時刻だけ変わった。
    let (_dir2, db2, _src2) = organized_library();
    let rec2 = edit_and_commit(&db2, &moving_edit("Song"));
    let moved2 = location(&db2);
    let f = std::fs::OpenOptions::new()
        .write(true)
        .open(&moved2)
        .unwrap();
    f.set_modified(std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000))
        .unwrap();
    drop(f);
    assert_eq!(
        conflict_reasons(undo(&db2, rec2.id, false, Source::Desktop).unwrap()),
        vec![("location".to_string(), "modified")]
    );
    assert!(!src.exists());
}

// covers: activity.movedFileConflicts
#[test]
fn organized_move_undo_refuses_after_a_later_move() {
    let (_dir, db, _src) = organized_library();
    let first = edit_and_commit(&db, &moving_edit("Song"));
    let after_first = location(&db);
    // 別の編集で再び動いた。
    edit_and_commit(&db, &moving_edit("Other Song"));
    assert_ne!(location(&db), after_first);

    let reasons = conflict_reasons(undo(&db, first.id, false, Source::Desktop).unwrap());
    assert!(
        reasons.contains(&("location".to_string(), "changed")),
        "{reasons:?}"
    );
    assert!(
        reasons.contains(&("name".to_string(), "changed")),
        "{reasons:?}"
    );
    // 2 回目の記録はそのまま戻せる (1 回目の後の場所へ)。
    let second = list(&db, 1, None).unwrap()[0].id;
    undo_ok(&db, second);
    assert_eq!(location(&db), after_first);
    assert_eq!(track(&db, 1).name.as_deref(), Some("Song"));
}

#[test]
fn edit_without_organize_root_records_no_location() {
    let (_dir, db, src) = organized_library();
    db.set_state("organize_enabled", "0").unwrap();
    let rec = edit_and_commit(&db, &moving_edit("Song"));
    assert!(src.exists());
    let payload: Vec<Change> = serde_json::from_str(&row(&db, rec.id).payload).unwrap();
    assert!(!payload
        .iter()
        .any(|c| matches!(c, Change::TrackLocation { .. })));
    undo_ok(&db, rec.id);
    assert_eq!(track(&db, 1).name.as_deref(), Some("Track 01"));
}

// covers: activity.relinkUndo
#[test]
fn relink_is_recorded_and_undone_while_the_old_file_exists() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.mp3");
    let b = dir.path().join("b.mp3");
    std::fs::write(&a, b"a").unwrap();
    std::fs::write(&b, b"b").unwrap();
    let db = db_with_tracks(1);
    let (a_str, b_str) = (
        a.to_string_lossy().to_string(),
        b.to_string_lossy().to_string(),
    );
    db.relink_track_location(1, &a_str, &a_str).unwrap();

    let mut j = desktop();
    j.relink_track(&db, 1, &b_str).unwrap();
    let rec = j.commit(&db).unwrap();
    assert!(rec.undoable);
    assert_eq!(rec.kind, "track_location");
    assert_eq!(location(&db), b_str);
    undo_ok(&db, rec.id);
    assert_eq!(location(&db), a_str);
    // ファイルは動かさない。
    assert!(a.exists() && b.exists());

    // 元のファイルが無くなったら戻さない。
    let mut j = desktop();
    j.relink_track(&db, 1, &b_str).unwrap();
    let rec = j.commit(&db).unwrap();
    std::fs::remove_file(&a).unwrap();
    assert_eq!(
        conflict_reasons(undo(&db, rec.id, false, Source::Desktop).unwrap()),
        vec![("location".to_string(), "missing")]
    );
    // 参照先がその後に変わっていても戻さない。
    std::fs::write(&a, b"a").unwrap();
    db.relink_track_location(1, &a_str, &a_str).unwrap();
    assert_eq!(
        conflict_reasons(undo(&db, rec.id, false, Source::Desktop).unwrap()),
        vec![("location".to_string(), "changed")]
    );
}

/// 切れた参照の付け直し (元のファイルが無い) は戻せない記録にする (Ctrl+Z が衝突で止まらないように)。
// covers: activity.recordsOnlyActualChanges, activity.relinkUndo
#[test]
fn relink_of_a_missing_file_is_recorded_as_not_undoable() {
    let dir = tempfile::tempdir().unwrap();
    let gone = dir.path().join("gone.mp3");
    let b = dir.path().join("b.mp3");
    std::fs::write(&b, b"b").unwrap();
    let db = db_with_tracks(1);
    let gone_str = gone.to_string_lossy().to_string();
    db.relink_track_location(1, &gone_str, &gone_str).unwrap();

    let mut j = desktop();
    j.relink_track(&db, 1, &b.to_string_lossy()).unwrap();
    let rec = j.commit(&db).unwrap();
    assert_eq!(rec.kind, "track_location");
    assert!(!rec.undoable);
    assert_eq!(
        row(&db, rec.id).undo_reason.as_deref(),
        Some(REASON_OLD_FILE_MISSING)
    );
    assert!(latest_undoable(&db, Source::Desktop, &[])
        .unwrap()
        .is_none());

    // 同じパスを指定し直した (変更なし) なら記録しない。
    let mut j = desktop();
    j.relink_track(&db, 1, &b.to_string_lossy()).unwrap();
    assert!(j.commit(&db).is_none());
}

// covers: activity.pulledValuesUndo
#[test]
fn writeback_pull_is_undoable_and_push_is_reported_as_sent() {
    let db = db_with_tracks(2);
    let mut j = Journal::new(Source::Sync, None);
    // 1 曲目: 母艦へ評価を送った。2 曲目: 母艦のアルバムを取り込んだ。
    j.master_track_fields(&track(&db, 1), &[("rating".into(), 60.into(), 100.into())]);
    let before = track(&db, 2);
    db.update_track(
        2,
        &CheckedTrackEdit::new(&edit(|e| e.album = Some("Master Album".into()))).unwrap(),
    )
    .unwrap();
    j.pulled_track(&before, &track(&db, 2));
    j.master_playlist(
        "Picks",
        "00000000000000P1",
        "playlistCreated",
        Value::Null,
        2.into(),
    );
    j.finish_writeback();
    let rec = j.commit(&db).unwrap();
    assert_eq!(rec.kind, "sync_writeback");
    assert_eq!(rec.source, "sync");
    assert_eq!(rec.summary, "母艦へ書き戻し: 2 曲、プレイリスト 1 件");
    assert!(rec.undoable);
    let d = detail(&db, rec.id).unwrap().unwrap();
    assert!(d.changes.iter().any(|c| c.field == "master:rating"));
    assert!(d
        .changes
        .iter()
        .any(|c| c.field == "master:playlistCreated"));

    // 既定では母艦へ送った分が衝突として返る。
    let reasons = conflict_reasons(undo(&db, rec.id, false, Source::Desktop).unwrap());
    assert_eq!(
        reasons,
        vec![
            ("master:rating".to_string(), "sent"),
            ("master:playlistCreated".to_string(), "sent")
        ]
    );
    // partial で取り込んだ分だけ戻る。
    match undo(&db, rec.id, true, Source::Desktop).unwrap() {
        UndoOutcome::Undone {
            reverted, skipped, ..
        } => {
            assert_eq!(reverted, 1);
            assert_eq!(skipped, 2);
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(track(&db, 2).album.filter(|a| !a.is_empty()), None);
}

// covers: activity.pulledValuesUndo
#[test]
fn writeback_pull_undo_conflicts_after_a_local_edit() {
    let db = db_with_tracks(1);
    let mut j = Journal::new(Source::Sync, None);
    let before = track(&db, 1);
    db.update_track(
        1,
        &CheckedTrackEdit::new(&edit(|e| e.album = Some("Master Album".into()))).unwrap(),
    )
    .unwrap();
    j.pulled_track(&before, &track(&db, 1));
    j.finish_writeback();
    let rec = j.commit(&db).unwrap();
    let mut e = desktop();
    e.apply_track_edit(&db, 1, &edit(|e| e.album = Some("Mine".into())))
        .unwrap();
    e.commit(&db);
    assert_eq!(
        conflict_reasons(undo(&db, rec.id, true, Source::Desktop).unwrap()),
        vec![("album".to_string(), "changed")]
    );
    assert_eq!(track(&db, 1).album.as_deref(), Some("Mine"));
}

// covers: activity.pulledValuesUndo
#[test]
fn writeback_with_only_pushes_is_not_undoable() {
    let db = db_with_tracks(1);
    let mut j = Journal::new(Source::Sync, None);
    j.master_track_fields(&track(&db, 1), &[("name".into(), "A".into(), "B".into())]);
    j.finish_writeback();
    let rec = j.commit(&db).unwrap();
    assert!(!rec.undoable);
    assert_eq!(row(&db, rec.id).undo_reason.as_deref(), Some(REASON_SENT));
    assert!(matches!(
        undo(&db, rec.id, false, Source::Desktop),
        Err(UndoError::NotUndoable(_))
    ));
}

// covers: activity.recordOnlyOperations
#[test]
fn push_evict_and_delete_are_recorded_without_undo() {
    let db = db_with_tracks(3);
    let pids = vec![format!("{:016X}", 1), format!("{:016X}", 2)];

    let mut j = Journal::new(Source::Sync, None);
    j.pushed_tracks(&db, &pids);
    let rec = j.commit(&db).unwrap();
    assert_eq!(
        (rec.kind.as_str(), rec.source.as_str()),
        ("sync_push", "sync")
    );
    assert_eq!(rec.summary, "母艦へ送信: 2 曲");
    assert!(!rec.undoable);
    assert_eq!(row(&db, rec.id).undo_reason.as_deref(), Some(REASON_SENT));

    let mut j = Journal::new(Source::Sync, None);
    j.pushed_analyses(&db, &pids[..1]);
    let rec = j.commit(&db).unwrap();
    assert_eq!(rec.kind, "sync_push_analysis");
    assert!(!rec.undoable);

    let mut j = Journal::new(Source::Sync, None);
    j.evicted(&[track(&db, 1), track(&db, 2)], 1_288_490_189);
    let rec = j.commit(&db).unwrap();
    assert_eq!(rec.kind, "sync_evict");
    assert_eq!(rec.summary, "2 曲 / 1.2 GB を退避");
    assert_eq!(
        row(&db, rec.id).undo_reason.as_deref(),
        Some(REASON_FILES_DELETED)
    );

    // ライブラリからの除外のみ。
    let mut j = desktop();
    let removed = j.remove_tracks(&db, &[1, 99], false).unwrap();
    assert_eq!(removed.track_ids, vec![1]);
    let rec = j.commit(&db).unwrap();
    assert_eq!(rec.kind, "track_delete");
    assert_eq!(rec.summary, "1 曲をライブラリから削除");
    assert_eq!(rec.item_count, 1);
    assert_eq!(
        row(&db, rec.id).undo_reason.as_deref(),
        Some(REASON_ROWS_REMOVED)
    );
    assert!(matches!(
        undo(&db, rec.id, false, Source::Desktop),
        Err(UndoError::NotUndoable(_))
    ));
}

// covers: activity.recordOnlyOperations
#[test]
fn deleting_with_files_records_files_deleted() {
    let (dir, db, src) = organized_library();
    let _ = dir;
    let mut j = desktop();
    j.remove_tracks(&db, &[1], true).unwrap();
    assert!(!src.exists());
    let rec = j.commit(&db).unwrap();
    assert_eq!(rec.summary, "1 曲をファイルごと削除");
    assert_eq!(
        row(&db, rec.id).undo_reason.as_deref(),
        Some(REASON_FILES_DELETED)
    );
}

/// 5000 曲を超える削除は曲の行を読まず、件数だけ記録する。
#[test]
fn deleting_more_than_the_limit_records_only_the_count() {
    let n = MAX_UNDO_ITEMS as i64 + 1;
    let db = db_with_tracks(n);
    let ids: Vec<i64> = (1..=n).collect();
    let mut j = desktop();
    let removed = j.remove_tracks(&db, &ids, false).unwrap();
    assert_eq!(removed.track_ids.len() as i64, n);
    assert!(j.changes.is_empty(), "曲ごとの記録を作らない");
    let rec = j.commit(&db).unwrap();
    assert_eq!(rec.kind, "track_delete");
    assert_eq!(rec.item_count, n);
    assert_eq!(rec.summary, format!("{n} 曲をライブラリから削除"));
    assert!(!rec.undoable);
    assert_eq!(row(&db, rec.id).payload, "[]");
}

/// 「元に戻す」(コマンド) が戻す記録: desktop の戻せる最新。API の記録が 1 ページぶん以上続いても見つかる。
// covers: activityUi.undoCommandRevertsLatestDesktop
// covers: activityUi.undoCommandRetriesThenSkipsConflict
#[test]
fn latest_undoable_skips_other_sources_and_unavailable_records() {
    let db = db_with_tracks(1);
    assert!(latest_undoable(&db, Source::Desktop, &[])
        .unwrap()
        .is_none());
    let mut j = desktop();
    j.set_rating(&db, &[1], 20).unwrap();
    let target = j.commit(&db).unwrap();
    let mut j = desktop();
    j.set_rating(&db, &[1], 40).unwrap();
    let undone = j.commit(&db).unwrap();
    undo_ok(&db, undone.id);
    for i in 0..60 {
        let mut j = Journal::new(Source::Api, None);
        j.set_rating(&db, &[1], 60 + (i % 2) * 20).unwrap();
        j.commit(&db).unwrap();
    }
    let latest = latest_undoable(&db, Source::Desktop, &[]).unwrap().unwrap();
    assert_eq!(latest.id, target.id);
    assert_eq!(latest.source, "desktop");
    assert_eq!(
        latest_undoable(&db, Source::Api, &[])
            .unwrap()
            .unwrap()
            .source,
        "api"
    );
    // 衝突で何も戻せなかった記録を飛ばすと、その前の記録が返る。
    let mut j = desktop();
    j.set_rating(&db, &[1], 100).unwrap();
    let newer = j.commit(&db).unwrap();
    assert_eq!(
        latest_undoable(&db, Source::Desktop, &[])
            .unwrap()
            .unwrap()
            .id,
        newer.id
    );
    assert_eq!(
        latest_undoable(&db, Source::Desktop, &[newer.id])
            .unwrap()
            .unwrap()
            .id,
        target.id
    );
    assert!(
        latest_undoable(&db, Source::Desktop, &[newer.id, target.id])
            .unwrap()
            .is_none()
    );
}

#[test]
fn bytes_are_formatted_shortly() {
    assert_eq!(format_bytes(512), "512 B");
    assert_eq!(format_bytes(2048), "2.0 KB");
    assert_eq!(format_bytes(1_288_490_189), "1.2 GB");
}

/// group 合流で上限を超えて payload を捨てた後も、件数と要約は最後のコマンドだけにならない。
// covers: activity.over5000IsNotUndoable
#[test]
fn group_merge_past_limit_keeps_item_count_and_summary() {
    let n = MAX_UNDO_ITEMS as i64 + 2;
    let db = db_with_tracks(n);
    let t0 = Utc::now();
    let g = || Some("big".to_string());
    let first: Vec<i64> = (1..=MAX_UNDO_ITEMS as i64).collect();
    let mut j = Journal::new(Source::Desktop, g());
    j.set_rating(&db, &first, 100).unwrap();
    let a = j.commit_at(&db, t0).unwrap();
    assert!(a.undoable);

    // 合流で上限を超える: Undo 不可・payload は空・件数は全体。
    let mut j = Journal::new(Source::Desktop, g());
    j.set_rating(&db, &[n - 1, n], 100).unwrap();
    let b = j.commit_at(&db, t0 + Duration::seconds(1)).unwrap();
    assert_eq!(b.id, a.id);
    assert!(!b.undoable);
    assert_eq!(b.item_count, n);
    assert_eq!(row(&db, a.id).payload, "[]");

    // さらに 1 曲だけの変更が合流しても、件数・要約は 1 曲にならない。
    let mut j = Journal::new(Source::Desktop, g());
    j.apply_track_edit(&db, 1, &edit(|e| e.name = Some("Z".into())))
        .unwrap();
    let c = j.commit_at(&db, t0 + Duration::seconds(2)).unwrap();
    assert_eq!(c.id, a.id);
    assert!(!c.undoable);
    assert_eq!(c.item_count, n);
    assert_eq!(c.summary, format!("{n} 曲を更新"));
    let r = row(&db, a.id);
    assert_eq!(
        (r.item_count, r.undo_reason.as_deref()),
        (n, Some(REASON_TOO_LARGE))
    );
}

/// 大量の選択 (上限超) は曲の行を読まずに件数だけ記録する (Undo 不可)。
// covers: activity.over5000IsNotUndoable
#[test]
fn oversize_selection_records_count_only() {
    let n = MAX_UNDO_ITEMS as i64 + 1;
    let db = db_with_tracks(n);
    let ids: Vec<i64> = (1..=n).collect();
    let mut j = desktop();
    j.add_tag(&db, &ids, "bulk").unwrap();
    let rec = j.commit(&db).unwrap();
    assert_eq!(
        (rec.kind.as_str(), rec.item_count, rec.undoable),
        ("tags", n, false)
    );
    assert_eq!(rec.summary, format!("{n} 曲: タグ「bulk」を追加"));

    let mut j = desktop();
    j.edit_genre_tags(&db, &ids, &["Bulk"], &[]).unwrap();
    let rec = j.commit(&db).unwrap();
    assert_eq!(
        (rec.kind.as_str(), rec.item_count, rec.undoable),
        ("genre_tags", n, false)
    );
    assert_eq!(track(&db, n).genre.as_deref(), Some("House Bulk"));
}

/// ジャンルタグの Undo はジャンルだけを戻し、整理先が設定されていてもファイルを動かさない。
// covers: genre.undoRestoresDbAndFile, activity.organizedMoveUndo
#[test]
fn genre_undo_does_not_relocate_files() {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = tmp.path().join("lib");
    let misc = tmp.path().join("misc");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&misc).unwrap();
    let wav = misc.join("song.wav");
    crate::metadata::tech::write_test_wav(&wav);
    let path = wav.to_string_lossy().to_string();
    let db = db_with_tracks(1);
    db.set_track_location(
        1,
        &path,
        &crate::itunes_xml::writer::path_to_file_url(&path),
    )
    .unwrap();
    db.set_state("library_root", &root.to_string_lossy())
        .unwrap();
    assert!(db.organize_root().is_some());

    let mut j = desktop();
    j.edit_genre_tags(&db, &[1], &["Techno"], &[]).unwrap();
    let rec = j.commit(&db).unwrap();
    assert_eq!(track(&db, 1).location_path.as_deref(), Some(path.as_str()));
    undo_ok(&db, rec.id);
    let t = track(&db, 1);
    assert_eq!(t.genre.as_deref(), Some("House"));
    assert_eq!(
        t.location_path.as_deref(),
        Some(path.as_str()),
        "Undo でファイルを動かさない"
    );
    assert!(wav.exists());
    // ファイルの genre タグも戻っている。
    let file_genre = {
        use lofty::file::TaggedFileExt;
        use lofty::tag::Accessor;
        let tagged = lofty::probe::Probe::open(&wav).unwrap().read().unwrap();
        let tag = tagged.primary_tag().or_else(|| tagged.first_tag());
        tag.and_then(|t| t.genre().map(|g| g.to_string()))
    };
    assert_eq!(file_genre.as_deref(), Some("House"));
}

/// Undo の DB 側は 1 トランザクション: 途中で失敗したら、先に戻した分も含めて何も変わらない。
// covers: activity.undoIsAtomic
#[test]
fn undo_failure_rolls_back_everything() {
    let db = db_with_tracks(1);
    let p = db.create_playlist("Before", None, false).unwrap();
    let mut j = desktop();
    j.rename_playlist(&db, p.playlist_id, "After").unwrap();
    j.apply_track_edit(&db, 1, &edit(|e| e.name = Some("New".into())))
        .unwrap();
    let rec = j.commit(&db).unwrap();
    let before = count(&db);
    // 曲の書き戻しは名前の変更より後に行われる: そこで失敗させる。
    db.conn
        .execute_batch(
            "CREATE TRIGGER boom BEFORE UPDATE OF name ON tracks
             BEGIN SELECT RAISE(ABORT, 'boom'); END;",
        )
        .unwrap();
    assert!(matches!(
        undo(&db, rec.id, false, Source::Desktop),
        Err(UndoError::Db(_))
    ));
    assert_eq!(
        db.get_playlist(p.playlist_id).unwrap().unwrap().name,
        "After"
    );
    assert_eq!(track(&db, 1).name.as_deref(), Some("New"));
    assert_eq!(row(&db, rec.id).undo_state, "available");
    assert_eq!(count(&db), before, "取り消しの記録も残らない");

    // 原因が無くなれば、もう一度そのまま戻せる。
    db.conn.execute_batch("DROP TRIGGER boom;").unwrap();
    undo_ok(&db, rec.id);
    assert_eq!(
        db.get_playlist(p.playlist_id).unwrap().unwrap().name,
        "Before"
    );
    assert_eq!(track(&db, 1).name.as_deref(), Some("T1"));
}

/// 記録の書き込みに失敗しても操作は成功のまま。ログに残し、id 0 の通知 (Undo 不可) を返す。
// covers: activityUi.toastOffersUndoOnlyWhenUndoable
#[test]
fn journal_commit_failure_is_reported_not_swallowed() {
    let db = db_with_tracks(1);
    db.conn
        .execute_batch(
            "CREATE TRIGGER no_log BEFORE INSERT ON activity_log
             BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
        )
        .unwrap();
    let mut j = desktop();
    j.set_rating(&db, &[1], 100).unwrap();
    let rec = j.commit(&db).unwrap();
    assert_eq!(rec.id, 0);
    assert!(!rec.undoable);
    assert_eq!(rec.summary, "「T1」の評価 ★3 → ★5");
    assert_eq!(track(&db, 1).rating, Some(100));
    assert_eq!(count(&db), 0);
}

/// 取り消し済みの行は合流で書き換えない (Undo と合流が重なっても、取り消し済みが戻らない)。
#[test]
fn merge_never_resurrects_an_undone_row() {
    let db = db_with_tracks(1);
    let mut j = Journal::new(Source::Desktop, Some("g".into()));
    j.set_rating(&db, &[1], 100).unwrap();
    let rec = j.commit(&db).unwrap();
    undo_ok(&db, rec.id);
    let merged = db
        .update_merged_activity(
            rec.id,
            &NewActivity {
                at: "2026-01-01T00:00:00.000Z",
                source: "desktop",
                kind: "rating",
                summary: "x",
                item_count: 1,
                group_key: Some("g"),
                undo_state: "available",
                undo_reason: None,
                payload: "[]",
                undo_of: None,
            },
        )
        .unwrap();
    assert!(!merged);
    assert_eq!(row(&db, rec.id).undo_state, "undone");
}

/// 削除したプレイリストの復元は is_user_created も元に戻す (取り込み由来は false のまま)。
// covers: activity.deletedPlaylistRestored
#[test]
fn playlist_delete_undo_restores_user_created_flag() {
    let db = db_with_tracks(1);
    let p = db.create_playlist("Imported", None, false).unwrap();
    db.set_playlist_user_created(p.playlist_id, false).unwrap();
    let mut j = desktop();
    j.delete_playlist(&db, p.playlist_id, false).unwrap();
    let rec = j.commit(&db).unwrap();
    undo_ok(&db, rec.id);
    let restored = db
        .get_playlist_by_persistent_id(p.persistent_id.as_deref().unwrap())
        .unwrap()
        .unwrap();
    assert!(!restored.is_user_created);
}

/// 作成したスマートプレイリストの条件を後で変えていたら、作成の Undo は消さずに衝突。
// covers: activity.createdPlaylistUndo
#[test]
fn created_smart_playlist_with_later_criteria_change_conflicts() {
    let db = db_with_tracks(1);
    let p = db.create_smart_playlist("Smart", &criteria(1)).unwrap();
    let mut j = desktop();
    j.created_playlist(&db, &p);
    let created = j.commit(&db).unwrap();
    let mut j = desktop();
    j.set_smart_criteria(&db, p.playlist_id, &criteria(3))
        .unwrap();
    j.commit(&db).unwrap();
    match undo(&db, created.id, false, Source::Desktop).unwrap() {
        UndoOutcome::Conflict { conflicts, .. } => {
            assert_eq!(conflicts[0].field, "smartCriteria");
            assert_eq!(conflicts[0].reason, "changed");
        }
        other => panic!("{other:?}"),
    }
    assert!(db.get_playlist(p.playlist_id).unwrap().is_some());

    // 名前を変えていた場合も消さない。
    let q = db.create_playlist("Plain", None, false).unwrap();
    let mut j = desktop();
    j.created_playlist(&db, &q);
    let created = j.commit(&db).unwrap();
    db.rename_playlist(q.playlist_id, "Renamed").unwrap();
    assert!(matches!(
        undo(&db, created.id, false, Source::Desktop).unwrap(),
        UndoOutcome::Conflict { .. }
    ));
    assert!(db.get_playlist(q.playlist_id).unwrap().is_some());
}

/// 一覧は payload を読まない。
#[test]
fn list_does_not_read_payload() {
    let db = db_with_tracks(1);
    let mut j = desktop();
    j.set_rating(&db, &[1], 100).unwrap();
    let rec = j.commit(&db).unwrap();
    let rows = db.list_activity(10, None).unwrap();
    assert_eq!(rows[0].id, rec.id);
    assert_eq!(rows[0].payload, "");
    assert_ne!(row(&db, rec.id).payload, "");
}

/// 移動を戻す Undo で DB 側が途中で失敗したら、トランザクションを取り消し、元のパスへ戻した
/// ファイルも移動先へ戻す (DB とファイルの場所が食い違わない)。
// covers: activity.undoIsAtomic
#[test]
fn organized_move_undo_failure_puts_the_file_back() {
    let (_dir, db, src) = organized_library();
    let rec = edit_and_commit(&db, &moving_edit("Song"));
    let moved = location(&db);
    // 場所を戻したあとの曲のメタデータの書き戻しで失敗させる。
    db.conn
        .execute_batch(
            "CREATE TRIGGER boom BEFORE UPDATE OF name ON tracks
             BEGIN SELECT RAISE(ABORT, 'boom'); END;",
        )
        .unwrap();
    assert!(matches!(
        undo(&db, rec.id, false, Source::Desktop),
        Err(UndoError::Db(_))
    ));
    assert_eq!(location(&db), moved);
    assert!(std::path::Path::new(&moved).exists(), "移動先へ戻っている");
    assert!(!src.exists());
    assert_eq!(track(&db, 1).name.as_deref(), Some("Song"));
    assert_eq!(row(&db, rec.id).undo_state, "available");

    db.conn.execute_batch("DROP TRIGGER boom;").unwrap();
    undo_ok(&db, rec.id);
    assert!(src.exists());
    assert_eq!(location(&db), src.to_string_lossy());
}

/// 並べ替え用の読み (#156) の編集も記録・取り消しでき、取り消しで消えた読みはファイルのタグからも消える。
/// 編集していない読み (DB は空でもタグにある) は書き戻しで触らない。
// covers: activity.trackChangesUndo, activity.undoRestoresFileTags
// covers: organize.editWithoutRootKeepsFile
#[test]
fn sort_field_edit_is_recorded_and_undone() {
    let db = db_with_tracks(1);
    let tmp = tempfile::tempdir().unwrap();
    let f = tmp.path().join("song.wav");
    crate::library_match::replace::tests::write_wav(&f, 3);
    // 以前の版で取り込んだ曲を模す: タグには Sort Album があるが DB には無い。
    crate::organizer::write_tags(
        &f,
        &crate::organizer::TagWrite {
            sort_album: Some("たぐのよみ"),
            ..Default::default()
        },
    )
    .unwrap();
    db.conn
        .execute(
            "UPDATE tracks SET location_path = ?1, sort_artist = 'old' WHERE track_id = 1",
            [f.to_string_lossy()],
        )
        .unwrap();

    let mut j = desktop();
    let e = edit(|e| {
        e.sort_name = Some("うみ".into());
        e.sort_artist = Some(String::new());
    });
    let out = j.apply_track_edit(&db, 1, &e).unwrap().unwrap();
    assert!(!out.file_write_failed);
    let rec = j.commit(&db).unwrap();
    assert!(rec.undoable);
    let d = detail(&db, rec.id).unwrap().unwrap();
    let fields: Vec<&str> = d.changes.iter().map(|c| c.field.as_str()).collect();
    assert_eq!(fields, vec!["sortName", "sortArtist"]);
    let t = track(&db, 1);
    assert_eq!(t.sort_name.as_deref(), Some("うみ"));
    assert_eq!(t.sort_artist, None);
    let tags = crate::importer::read_file_tags(&f).unwrap();
    assert_eq!(tags.sort.name.as_deref(), Some("うみ"));
    assert_eq!(tags.sort.artist, None);
    assert_eq!(tags.sort.album.as_deref(), Some("たぐのよみ"), "untouched");

    let (_, reverted, skipped) = undo_ok(&db, rec.id);
    assert_eq!((reverted, skipped), (2, 0));
    let t = track(&db, 1);
    assert_eq!(t.sort_name, None);
    assert_eq!(t.sort_artist.as_deref(), Some("old"));
    let tags = crate::importer::read_file_tags(&f).unwrap();
    assert_eq!(tags.sort.name, None, "cleared by undo");
    assert_eq!(tags.sort.artist.as_deref(), Some("old"));
    assert_eq!(tags.sort.album.as_deref(), Some("たぐのよみ"), "untouched");
}

/// 仕様: 編集を元に戻すと、編集前に空だった年・トラック番号・BPM はファイルのタグでも空に戻る。
/// いまはファイルに編集後の値が残る (空の数値を書かない)。直したら should_panic を外す。
// covers: activity.undoRestoresFileTags
#[test]
#[should_panic(expected = "ファイルのタグも空に戻る")]
fn spec_undo_clears_file_tags_that_were_empty_before_the_edit() {
    let db = db_with_tracks(1);
    let tmp = tempfile::tempdir().unwrap();
    let f = tmp.path().join("song.wav");
    crate::library_match::replace::tests::write_wav(&f, 1);
    db.conn
        .execute(
            "UPDATE tracks SET location_path = ?1, year = NULL WHERE track_id = 1",
            [f.to_string_lossy()],
        )
        .unwrap();
    let in_file = || {
        let tags = crate::importer::read_file_tags(&f).unwrap();
        (tags.year, tags.track_number, tags.bpm)
    };

    let e = edit(|e| {
        e.year = Some(Some(1999));
        e.track_number = Some(Some(5));
        e.bpm = Some(Some(128));
    });
    let rec = edit_and_commit(&db, &e);
    assert_eq!(in_file(), (Some(1999), Some(5), Some(128)));

    undo_ok(&db, rec.id);
    let t = track(&db, 1);
    assert_eq!((t.year, t.track_number, t.bpm), (None, None, None));
    assert_eq!(in_file(), (None, None, None), "ファイルのタグも空に戻る");
}

fn location_of(db: &Database, id: i64) -> String {
    track(db, id).location_path.unwrap_or_default()
}

/// パスの一括付け替え (#88): 1 件として記録し、今も付け替え先にある曲だけを逆の付け替えで戻す。
// covers: relocate.updatesLocationAndMissingState, relocate.rewritesOrganizeRootToo
#[test]
fn path_remap_is_one_entry_and_undo_reverses_tracks_still_there() {
    let db = db_with_tracks(4);
    db.relink_track_location(1, "D:\\Music\\A\\1.mp3", "x")
        .unwrap();
    db.relink_track_location(2, "d:/music/B/2.mp3", "x")
        .unwrap();
    db.relink_track_location(3, "D:\\Music\\C\\3.mp3", "x")
        .unwrap();
    db.relink_track_location(4, "E:\\Other\\4.mp3", "x")
        .unwrap();
    db.set_state("library_root", "D:\\Music").unwrap();

    let mut j = Journal::new(Source::Api, None);
    let report = j.relocate_paths(&db, "D:\\Music\\", "/srv/music").unwrap();
    assert_eq!(report.updated, 3);
    assert_eq!(report.from, "D:\\Music");
    let rec = j.commit(&db).unwrap();
    assert!(rec.undoable);
    assert_eq!(rec.kind, "track_location");
    assert_eq!(rec.item_count, 3);
    assert_eq!(count(&db), 1);
    assert_eq!(location_of(&db, 1), "/srv/music/A/1.mp3");
    assert_eq!(location_of(&db, 2), "/srv/music/B/2.mp3");
    assert_eq!(location_of(&db, 4), "E:\\Other\\4.mp3");
    assert_eq!(
        db.get_state("library_root").unwrap().as_deref(),
        Some("/srv/music")
    );
    // 付け替え先にファイルが無いのでリンク切れのまま。
    assert!(!track(&db, 1).file_exists);

    // 3 曲目はその後で別の場所へ付け替えた: 戻さない。
    db.relink_track_location(3, "/elsewhere/3.mp3", "x")
        .unwrap();
    let (_, reverted, skipped) = undo_ok(&db, rec.id);
    assert_eq!((reverted, skipped), (1, 0));
    assert_eq!(location_of(&db, 1), "D:\\Music\\A\\1.mp3");
    // 区切りは付け替え元 (正規化した D:\Music) の形式になる。
    assert_eq!(location_of(&db, 2), "D:\\Music\\B\\2.mp3");
    assert_eq!(location_of(&db, 3), "/elsewhere/3.mp3");
    assert_eq!(
        db.get_state("library_root").unwrap().as_deref(),
        Some("D:\\Music")
    );
}

#[test]
fn path_remap_undo_conflicts_when_nothing_is_left_to_revert() {
    let db = db_with_tracks(1);
    db.relink_track_location(1, "/old/a.mp3", "x").unwrap();
    let mut j = desktop();
    j.relocate_paths(&db, "/old", "/new").unwrap();
    let rec = j.commit(&db).unwrap();
    db.relink_track_location(1, "/moved/a.mp3", "x").unwrap();
    assert_eq!(
        conflict_reasons(undo(&db, rec.id, false, Source::Desktop).unwrap()),
        vec![("location".to_string(), "changed")]
    );

    // 一致する曲が無ければ記録しない。
    let mut j = desktop();
    let report = j.relocate_paths(&db, "/nothing", "/new").unwrap();
    assert_eq!(report.updated, 0);
    assert!(j.commit(&db).is_none());
}

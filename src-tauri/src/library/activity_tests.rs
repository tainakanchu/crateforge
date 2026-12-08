use super::*;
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
    assert_eq!(db.get_track_tags(1).unwrap().len(), 1, "もともと付いていた分は残す");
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

#[test]
fn playlist_track_ops_undo() {
    use crate::library::playlists as pl;
    let db = db_with_tracks(4);
    let p = db.create_playlist("Set", None, false).unwrap().playlist_id;
    pl::add_tracks(&db, p, &[1, 2]).unwrap();

    let cases: Vec<(&str, Box<dyn Fn(&Database)>)> = vec![
        ("「Set」に 2 曲を追加", Box::new(move |db| {
            pl::add_tracks(db, p, &[3, 4]).map(|_| ()).unwrap()
        })),
        ("「Set」から 1 曲を削除", Box::new(move |db| {
            pl::remove_track(db, p, 1).unwrap()
        })),
        ("「Set」を並べ替え", Box::new(move |db| {
            pl::reorder_tracks_from(db, p, &[1, 2], &[2, 1]).map(|_| ()).unwrap()
        })),
        ("「Set」の曲を置き換え", Box::new(move |db| {
            pl::replace_tracks(db, p, &[4, 3]).unwrap()
        })),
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

    let s = db.create_smart_playlist("Smart", &criteria(1)).unwrap().playlist_id;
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

#[test]
fn playlist_create_undo_deletes_only_when_empty() {
    let db = db_with_tracks(2);
    let created = db.create_playlist("Fresh", None, false).unwrap();
    let mut j = desktop();
    j.created_playlist(&created);
    let rec = j.commit(&db).unwrap();
    assert_eq!(rec.summary, "プレイリスト「Fresh」を作成");
    undo_ok(&db, rec.id);
    assert!(db.get_playlist(created.playlist_id).unwrap().is_none());

    // 曲が入ったら衝突。
    let created = db.create_playlist("Busy", None, false).unwrap();
    let mut j = desktop();
    j.created_playlist(&created);
    let rec = j.commit(&db).unwrap();
    db.add_tracks_to_playlist(created.playlist_id, &[1]).unwrap();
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
#[test]
fn grouped_create_and_add_undo() {
    let db = db_with_tracks(2);
    let created = db.create_playlist("Dup", None, false).unwrap();
    let p = created.playlist_id;
    let mut j = Journal::new(Source::Desktop, Some("g1".into()));
    j.created_playlist(&created);
    let first = j.commit(&db).unwrap();
    let mut j = Journal::new(Source::Desktop, Some("g1".into()));
    j.playlist_tracks(&db, p, || crate::library::playlists::add_tracks(&db, p, &[1, 2]))
        .unwrap();
    let merged = j.commit(&db).unwrap();
    assert_eq!(merged.id, first.id);
    assert_eq!(merged.summary, "プレイリスト「Dup」を作成");
    assert_eq!(merged.kind, "playlist_create");
    assert_eq!(count(&db), 1);
    undo_ok(&db, merged.id);
    assert!(db.get_playlist(p).unwrap().is_none());
}

#[test]
fn playlist_delete_restores_same_persistent_id() {
    let db = db_with_tracks(3);
    let folder = db.create_playlist("Folder", None, true).unwrap();
    let parent_pid = folder.persistent_id.clone().unwrap();
    let p = db.create_playlist("Gone", Some(&parent_pid), false).unwrap();
    db.add_tracks_to_playlist(p.playlist_id, &[3, 1, 3]).unwrap();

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
    assert_eq!(restored.parent_persistent_id.as_deref(), Some(parent_pid.as_str()));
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

#[test]
fn folder_delete_and_artwork_are_not_undoable() {
    let db = db_with_tracks(2);
    let folder = db.create_playlist("F", None, true).unwrap();
    let mut j = desktop();
    j.delete_playlist(&db, folder.playlist_id, true).unwrap();
    let rec = j.commit(&db).unwrap();
    assert!(!rec.undoable);
    assert_eq!(rec.kind, "playlist_folder_delete");
    let r = row(&db, rec.id);
    assert_eq!(r.undo_state, "unavailable");
    assert_eq!(r.undo_reason.as_deref(), Some(REASON_FOLDER));
    assert!(matches!(
        undo(&db, rec.id, false, Source::Desktop),
        Err(UndoError::NotUndoable(_))
    ));

    let mut j = desktop();
    j.artwork_changed(&db, &[1, 2], false);
    let rec = j.commit(&db).unwrap();
    assert!(!rec.undoable);
    assert_eq!(rec.summary, "2 曲: アートワークを設定");
    assert_eq!(row(&db, rec.id).undo_reason.as_deref(), Some(REASON_ARTWORK));
}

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
    assert_eq!(track(&db, 1).name.as_deref(), Some("B"), "衝突した項目は残す");
    assert_eq!(track(&db, 1).year, Some(2000));
    assert_eq!(track(&db, 2).name.as_deref(), Some("T2"));
    assert_eq!(track(&db, 2).year, Some(2000));
    assert_eq!(row(&db, rec.id).undo_state, "undone");
}

#[test]
fn missing_track_is_a_conflict() {
    let db = db_with_tracks(1);
    let mut j = desktop();
    j.set_rating(&db, &[1], 100).unwrap();
    let rec = j.commit(&db).unwrap();
    db.conn.execute("DELETE FROM tracks WHERE track_id = 1", []).unwrap();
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
#[test]
fn playlist_tracks_are_resolved_by_persistent_id() {
    use crate::library::playlists as pl;
    let db = db_with_tracks(3);
    let p = db.create_playlist("Set", None, false).unwrap();
    pl::add_tracks(&db, p.playlist_id, &[1, 2]).unwrap();
    let mut j = desktop();
    j.playlist_tracks(&db, p.playlist_id, || pl::add_tracks(&db, p.playlist_id, &[3]))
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

#[test]
fn group_merges_within_window_and_same_source() {
    let db = db_with_tracks(3);
    let t0 = Utc::now();
    let g = || Some("save-1".to_string());

    let mut j = Journal::new(Source::Desktop, g());
    j.apply_track_edit(&db, 1, &edit(|e| e.name = Some("X".into()))).unwrap();
    let a = j.commit_at(&db, t0).unwrap();

    // 同じ曲・同じ項目をもう一度: before は最初の値のまま、after を更新。
    let mut j = Journal::new(Source::Desktop, g());
    j.apply_track_edit(&db, 1, &edit(|e| e.name = Some("Y".into()))).unwrap();
    j.add_tag(&db, &[1, 2], "bridge").unwrap();
    let b = j.commit_at(&db, t0 + Duration::seconds(30)).unwrap();
    assert_eq!(a.id, b.id);
    assert_eq!(b.item_count, 2);
    assert_eq!(b.kind, "track_edit");
    assert_eq!(b.summary, "2 曲を更新");
    let d = detail(&db, a.id).unwrap().unwrap();
    let name = d.changes.iter().find(|c| c.field == "name").unwrap();
    assert_eq!((name.before.clone(), name.after.clone()), ("T1".into(), "Y".into()));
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

#[test]
fn retention_prunes_by_count_and_age() {
    let db = db_with_tracks(1);
    let now = Utc::now();
    let old = fmt_time(now - Duration::days(MAX_AGE_DAYS + 1));
    let recent = fmt_time(now - Duration::days(1));
    let tx = db.write_txn().unwrap();
    for i in 0..(MAX_ENTRIES + 10) {
        db.insert_activity(&NewActivity {
            at: if i < 5 { &old } else { &recent },
            source: "desktop",
            kind: "rating",
            summary: "x",
            item_count: 1,
            group_key: None,
            undo_state: "unavailable",
            undo_reason: None,
            payload: "[]",
            undo_of: None,
        })
        .unwrap();
    }
    tx.commit().unwrap();
    let mut j = desktop();
    j.set_rating(&db, &[1], 100).unwrap();
    let rec = j.commit_at(&db, now).unwrap();
    assert_eq!(count(&db), MAX_ENTRIES);
    // 最新の記録は残る。90 日より古いものは消えている。
    assert!(db.get_activity(rec.id).unwrap().is_some());
    let oldest: String = db
        .conn
        .query_row("SELECT MIN(updated_at) FROM activity_log", [], |r| r.get(0))
        .unwrap();
    assert_eq!(oldest, recent);
}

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

#[test]
fn constants_are_fixed() {
    assert_eq!(MAX_ENTRIES, 1000);
    assert_eq!(MAX_AGE_DAYS, 90);
    assert_eq!(MAX_UNDO_ITEMS, 5000);
    assert_eq!(GROUP_WINDOW_SECS, 120);
}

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
    assert_eq!(page.iter().map(|a| a.id).collect::<Vec<_>>(), vec![ids[3], ids[2]]);
    let next = list(&db, 2, Some(ids[2])).unwrap();
    assert_eq!(next.iter().map(|a| a.id).collect::<Vec<_>>(), vec![ids[1], ids[0]]);
}

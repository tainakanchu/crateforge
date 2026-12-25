//! アルバムアーティストのタグが無い曲を編集・取り消し・置き換え・変換しても、取り込みがアーティストで代用した
//! 値をファイルへ書き足さないこと (仕様は docs/ui-spec.md §4.1「メタデータ編集」)。形式ごとの実ファイルで
//! 確かめる。

use std::path::{Path, PathBuf};
use std::rc::Rc;

use lofty::tag::{ItemKey, TagItem};
use serde_json::{json, Value};
use tempfile::TempDir;

use crate::db::tracks::CheckedTrackEdit;
use crate::db::Database;
use crate::importer::{import_in_place, import_with_actions};
use crate::library::activity::{detail, undo, Journal, Recorded, Source, UndoOutcome};
use crate::metadata::tags::tests::{add_items, all_items, sample_files, values};
use crate::models::{ImportActionItem, ItemAction, Track, TrackEdit};

const ALBUM_ARTIST: ItemKey = ItemKey::AlbumArtist;
const NONE: [&str; 0] = [];

/// アーティストが `Guest` の、取り込み済みの曲。
struct Song {
    /// ファイルの置き場所 (最後の曲と一緒に消える)。
    _dir: Rc<TempDir>,
    db: Database,
    id: i64,
    file: PathBuf,
}

/// 形式ごとの曲。ファイルのタグには `items` も入れる。
fn songs(items: &[(ItemKey, &str)]) -> Vec<Song> {
    let dir = Rc::new(TempDir::new().unwrap());
    let songs = sample_files(dir.path()).into_iter().map(|file| {
        add_items(
            &file,
            &[
                (ItemKey::TrackTitle, "Song"),
                (ItemKey::TrackArtist, "Guest"),
                (ItemKey::AlbumTitle, "Comp"),
            ],
        );
        add_items(&file, items);
        let db = Database::open_memory().unwrap();
        let id = import_in_place(&db, &file).unwrap();
        let song = Song {
            _dir: dir.clone(),
            db,
            id,
            file,
        };
        assert_eq!(song.library(), ("Guest".into(), "Guest".into()), "前提");
        song
    });
    songs.collect()
}

impl Song {
    fn track(&self) -> Track {
        self.db.get_track_by_track_id(self.id).unwrap().unwrap()
    }

    /// ライブラリの (アーティスト, アルバムアーティスト)。
    fn library(&self) -> (String, String) {
        let t = self.track();
        (t.artist.unwrap(), t.album_artist.unwrap())
    }

    /// ファイルにあるアルバムアーティストのタグ。
    fn tag(&self) -> Vec<String> {
        values(&self.file, ALBUM_ARTIST)
    }

    fn items(&self) -> Vec<TagItem> {
        all_items(&self.file)
    }

    /// 操作履歴つきの編集。何も変わらなければ None。
    fn try_edit(&self, group: Option<&str>, f: impl FnOnce(&mut TrackEdit)) -> Option<Recorded> {
        let mut e = TrackEdit::default();
        f(&mut e);
        let mut j = Journal::new(Source::Desktop, group.map(str::to_string));
        let out = j.apply_track_edit(&self.db, self.id, &e).unwrap().unwrap();
        assert!(!out.file_write_failed, "{:?}", self.file);
        j.commit(&self.db)
    }

    fn edit(&self, f: impl FnOnce(&mut TrackEdit)) -> Recorded {
        let rec = self.try_edit(None, f).unwrap();
        assert!(rec.undoable);
        rec
    }

    fn set_album_artist(&self, value: &str) -> Recorded {
        self.edit(|e| e.album_artist = Some(value.into()))
    }

    fn edit_comment(&self) -> Recorded {
        self.edit(|e| e.comments = Some("memo".into()))
    }

    /// 記録を取り消し、取り消しの記録の id を返す。
    fn undo(&self, id: i64) -> i64 {
        match undo(&self.db, id, false, Source::Desktop).unwrap() {
            UndoOutcome::Undone { activity, .. } => activity.id,
            other => panic!("{:?}: {other:?}", self.file),
        }
    }

    /// 記録の変更内容 (項目, 変更前, 変更後)。
    fn changes(&self, id: i64) -> Vec<(String, Value, Value)> {
        let changes = detail(&self.db, id).unwrap().unwrap().changes;
        changes
            .into_iter()
            .map(|c| (c.field, c.before, c.after))
            .collect()
    }

    /// ファイルの無いあいだに `f` を行う (ドライブが外れているとき)。
    fn unplugged<T>(&self, f: impl FnOnce() -> T) -> T {
        let away = self.file.with_extension("away");
        std::fs::rename(&self.file, &away).unwrap();
        let out = f();
        std::fs::rename(&away, &self.file).unwrap();
        out
    }
}

/// `field` が `before` から `after` に変わった、1 件だけの変更。
fn change(field: &str, before: Value, after: Value) -> Vec<(String, Value, Value)> {
    vec![(field.into(), before, after)]
}

/// ほかの項目 (コメント) だけを編集しても、代用した値は書かない。空白だけのタグも、無いのと同じ。
#[test]
fn editing_another_field_does_not_add_the_substitute() {
    for blank in [&[][..], &[(ALBUM_ARTIST, "  ")]] {
        for s in songs(blank) {
            let before = s.items();
            let tag = s.tag();
            let rec = s.edit_comment();
            assert_eq!(s.tag(), tag, "{:?}", s.file);
            let mut after = s.items();
            after.retain(|i| i.key() != ItemKey::Comment);
            assert_eq!(after, before, "{:?}", s.file);
            assert_eq!(values(&s.file, ItemKey::Comment), ["memo"]);
            assert_eq!(s.library(), ("Guest".into(), "Guest".into()));
            assert_eq!(s.changes(rec.id).len(), 1);

            s.undo(rec.id);
            assert_eq!(s.items(), before, "{:?}", s.file);
        }
    }
}

/// 利用者が決めた値は、アーティストと同じでも書く。ライブラリの値は変わらないが履歴に残り、取り消すとタグの無い
/// 状態に戻る。
#[test]
fn a_value_set_by_the_user_is_written_even_if_it_equals_the_artist() {
    for s in songs(&[]) {
        let before = s.items();
        let rec = s.set_album_artist("Guest");
        assert_eq!(s.tag(), ["Guest"], "{:?}", s.file);
        assert_eq!(rec.summary, "「Song」を編集");
        assert_eq!(
            s.changes(rec.id),
            change("albumArtist", Value::Null, json!("Guest"))
        );
        // 付いたタグは、あとの編集でも残る。もう一度同じ値に決めても、変わるものは無い。
        let memo = s.edit_comment();
        assert_eq!(s.tag(), ["Guest"], "{:?}", s.file);
        let again = s.try_edit(None, |e| e.album_artist = Some("Guest".into()));
        assert!(again.is_none(), "{:?}", s.file);
        s.undo(memo.id);
        assert_eq!(s.tag(), ["Guest"], "{:?}", s.file);

        let undone = s.undo(rec.id);
        assert_eq!(s.items(), before, "{:?}", s.file);
        assert_eq!(s.library(), ("Guest".into(), "Guest".into()));
        assert_eq!(
            s.changes(undone),
            change("albumArtist", json!("Guest"), Value::Null)
        );
        // 取り消した後は、また代用した値として扱う。
        s.edit_comment();
        assert_eq!(s.tag(), NONE, "{:?}", s.file);
    }
}

/// アーティストと違う値を設定して取り消すと、代用した値ではなく、タグの無い状態に戻る。
#[test]
fn undoing_another_value_removes_the_tag() {
    for s in songs(&[]) {
        let before = s.items();
        let rec = s.set_album_artist("Various Artists");
        assert_eq!(s.tag(), ["Various Artists"], "{:?}", s.file);
        assert_eq!(
            s.changes(rec.id),
            change("albumArtist", json!("Guest"), json!("Various Artists"))
        );
        s.undo(rec.id);
        assert_eq!(s.items(), before, "{:?}", s.file);
        assert_eq!(s.library(), ("Guest".into(), "Guest".into()));
    }
}

/// アーティストだけを変えると、代用していた値は元のまま残る。アーティストと違う値になるので、ファイルにも書く。
/// 取り消すと、タグも消える。
#[test]
fn changing_the_artist_keeps_and_writes_the_old_value() {
    for s in songs(&[]) {
        let before = s.items();
        let rec = s.edit(|e| e.artist = Some("Guest feat. X".into()));
        assert_eq!(s.library(), ("Guest feat. X".into(), "Guest".into()));
        assert_eq!(values(&s.file, ItemKey::TrackArtist), ["Guest feat. X"]);
        assert_eq!(s.tag(), ["Guest"], "{:?}", s.file);
        assert_eq!(
            s.changes(rec.id),
            change("artist", json!("Guest"), json!("Guest feat. X"))
        );
        s.undo(rec.id);
        assert_eq!(s.items(), before, "{:?}", s.file);
        assert_eq!(s.library(), ("Guest".into(), "Guest".into()));
    }
}

/// アーティストを変えた後にアルバムアーティストも変えた曲で、先のアーティストの変更だけを取り消しても、後で設定した
/// 値は残る (衝突にもしない)。
#[test]
fn undoing_only_the_artist_keeps_a_value_set_later() {
    for s in songs(&[]) {
        let artist = s.edit(|e| e.artist = Some("Guest feat. X".into()));
        s.set_album_artist("Label");
        s.undo(artist.id);
        assert_eq!(s.library(), ("Guest".into(), "Label".into()));
        assert_eq!(s.tag(), ["Label"], "{:?}", s.file);
    }
}

/// ファイルにあるタグは、アーティストと同じ値でも利用者のもの。編集で残り、変えても消しても取り消しで戻る。
#[test]
fn a_tag_in_the_file_is_restored_by_undo() {
    type Edit = fn(&mut TrackEdit);
    let edits: [(Edit, &[&str]); 4] = [
        (|e| e.comments = Some("memo".into()), &["Guest"]),
        (|e| e.artist = Some("Guest feat. X".into()), &["Guest"]),
        (|e| e.album_artist = Some("Label".into()), &["Label"]),
        (|e| e.album_artist = Some(String::new()), &NONE),
    ];
    for (edit, expected) in edits {
        for s in songs(&[(ALBUM_ARTIST, "Guest")]) {
            let before = s.items();
            let rec = s.edit(edit);
            assert_eq!(s.tag(), expected, "{:?}", s.file);
            s.undo(rec.id);
            assert_eq!(s.items(), before, "{:?}", s.file);
            assert_eq!(s.library(), ("Guest".into(), "Guest".into()));
        }
    }
}

/// 1 件にまとまった編集は、最初の編集の前の状態 (タグの有無も) に戻る。
#[test]
fn a_merged_record_goes_back_to_the_state_before_the_first_edit() {
    for (tagged, steps) in [
        (false, ["Label", "Guest"]),
        (false, ["Guest", "Label"]),
        (false, ["Label", ""]),
        (true, ["Label", ""]),
        (true, ["", "Label"]),
    ] {
        let tag = [(ALBUM_ARTIST, "Guest")];
        for s in songs(&tag[..usize::from(tagged)]) {
            let before = s.items();
            let ids = steps.map(|v| {
                let rec = s.try_edit(Some("save"), |e| e.album_artist = Some(v.into()));
                rec.unwrap().id
            });
            assert_eq!(ids[0], ids[1], "1 件にまとまる");
            s.undo(ids[0]);
            assert_eq!(s.items(), before, "{:?} {tagged} {steps:?}", s.file);
            assert_eq!(s.library(), ("Guest".into(), "Guest".into()));
        }
    }
}

/// ファイルへ書かれていない変更 (ファイルが無かった・同期が DB だけを変えた) を取り消しても、代用した値を書き足さない。
#[test]
fn undoing_a_change_the_file_never_got_adds_nothing() {
    for s in songs(&[]) {
        let before = s.items();
        let rec = s.unplugged(|| s.set_album_artist("Label"));
        s.undo(rec.id);
        assert_eq!(s.items(), before, "{:?}", s.file);

        // 母艦の値を手元の DB へ取り込んだ。
        let mut j = Journal::new(Source::Sync, None);
        let row = s.track();
        let pulled = TrackEdit {
            album_artist: Some("Master".into()),
            ..Default::default()
        };
        let pulled = CheckedTrackEdit::new(&pulled).unwrap();
        s.db.update_track(s.id, &pulled).unwrap();
        j.pulled_track(&row, &s.track());
        j.finish_writeback();
        s.undo(j.commit(&s.db).unwrap().id);
        assert_eq!(s.library(), ("Guest".into(), "Guest".into()));
        assert_eq!(s.items(), before, "{:?}", s.file);

        // ファイルの無いあいだに同じ値に決めても、何も変わらない (あとの編集でも書かない)。
        let same = s.unplugged(|| s.try_edit(None, |e| e.album_artist = Some("Guest".into())));
        assert!(same.is_none());
        s.edit_comment();
        assert_eq!(s.tag(), NONE, "{:?}", s.file);
    }
}

/// ライブラリにだけある、アーティストと違う値 (ファイルの無いあいだの編集・iTunes XML・同期で入ったもの) は、代用した
/// 値ではないので、ほかの項目の編集のついでに書く。その編集の履歴には出さず、取り消しても残す。
#[test]
fn a_real_value_missing_from_the_file_is_written_along() {
    for s in songs(&[]) {
        s.unplugged(|| s.set_album_artist("Label"));
        let memo = s.edit_comment();
        assert_eq!(s.tag(), ["Label"], "{:?}", s.file);
        assert_eq!(
            s.changes(memo.id),
            change("comments", Value::Null, json!("memo"))
        );
        s.undo(memo.id);
        assert_eq!(s.tag(), ["Label"], "{:?}", s.file);
    }
    // 別の値にして取り消すと、その前のライブラリの値に戻る (ファイルにタグが無かったことには戻さない)。
    for s in songs(&[]) {
        s.unplugged(|| s.set_album_artist("Label"));
        let rec = s.set_album_artist("Other");
        s.undo(rec.id);
        assert_eq!(s.library(), ("Guest".into(), "Label".into()));
        assert_eq!(s.tag(), ["Label"], "{:?}", s.file);
    }
    // ファイルの無いあいだに空にした値は、もう一度空で保存するとタグからも消える。消した値は分からないので、
    // 戻せる記録にはしない。
    for s in songs(&[(ALBUM_ARTIST, "Guest")]) {
        s.unplugged(|| s.set_album_artist(""));
        let again = s.try_edit(None, |e| e.album_artist = Some(String::new()));
        assert!(again.is_none(), "{:?}", s.file);
        assert_eq!(s.tag(), NONE, "{:?}", s.file);
    }
}

/// タグの有無を残していない以前の版の記録も取り消せる。値はこれまでどおり書く。
#[test]
fn a_record_of_an_older_version_can_be_undone() {
    let s = &songs(&[])[2];
    let rec = s.set_album_artist("Label");
    let payload = s.db.get_activity(rec.id).unwrap().unwrap().payload;
    let note = r#","album_artist_tag":"added""#;
    assert!(payload.contains(note), "{payload}");
    s.db.conn
        .execute(
            "UPDATE activity_log SET payload = ?1 WHERE id = ?2",
            rusqlite::params![payload.replace(note, ""), rec.id],
        )
        .unwrap();
    s.undo(rec.id);
    assert_eq!(s.library(), ("Guest".into(), "Guest".into()));
    assert_eq!(s.tag(), ["Guest"]);
}

/// 置き換え: 旧ファイルにタグが無ければ、代用した値を新ファイルに書き足さない。旧ファイルのタグと、アーティストと違う
/// 値は引き継ぐ。新ファイルに別の値があれば、ほかの項目と同じくライブラリの値にする。
#[test]
fn replacing_a_file_does_not_add_the_substitute() {
    type Prepare = fn(&Song);
    let keep: Prepare = |_| {};
    let set: Prepare = |s| {
        s.set_album_artist("Label");
    };
    let lose: Prepare = |s| std::fs::remove_file(&s.file).unwrap();
    let set_and_lose: Prepare = |s| {
        s.set_album_artist("Label");
        std::fs::remove_file(&s.file).unwrap();
    };
    for (old, prepare, new, expected) in [
        (None, keep, None, &NONE[..]),
        (None, lose, None, &NONE),
        (Some("Guest"), keep, None, &["Guest"]),
        (None, set, None, &["Label"]),
        (None, set_and_lose, None, &["Label"]),
        (None, keep, Some("Guest"), &["Guest"]),
        (None, keep, Some("Other"), &["Guest"]),
    ] {
        let tag = |v: Option<&'static str>| v.map(|v| (ALBUM_ARTIST, v));
        let old_tag: Vec<_> = tag(old).into_iter().collect();
        let new_tag: Vec<_> = tag(new).into_iter().collect();
        for (s, other) in songs(&old_tag).iter().zip(&songs(&[])) {
            let replacement = &other.file;
            add_items(replacement, &new_tag);
            prepare(s);
            let library = s.library();
            let item = ImportActionItem {
                path: replacement.to_string_lossy().into(),
                action: ItemAction::Replace,
                replace_track_id: Some(s.id),
            };
            let done = import_with_actions(&s.db, &[item], |_, _| {});
            assert_eq!((done.replaced, done.failed), (1, 0));
            let placed = s.track().location_path.unwrap();
            assert_eq!(
                values(Path::new(&placed), ALBUM_ARTIST),
                expected,
                "{old:?} {new:?} {placed}"
            );
            assert_eq!(s.library(), library);
        }
    }
}

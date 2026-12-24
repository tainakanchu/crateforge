//! 取り込み済みの曲のアルバムアーティストを、ファイルのタグと 1 回だけ照らし合わせて直す。
//!
//! v0.27.0 までの取り込みはアルバムアーティストのタグを読まず、DB にアーティスト名を入れていた。編集・
//! 置き換え・変換は DB の値を曲のファイルへ書くので、代用値のままだとファイルに元々ある値が消える。
//! 代用値かもしれない曲 (待ちの表は [`crate::db::album_artist`]) を、次のときに確かめる:
//!
//! - 更新後の起動で、バックグラウンドで全曲 ([`spawn_startup_recheck`])。
//! - そのとき読めなかった曲 (ドライブが外れているなど) は、DB の値をファイルへ書く直前
//!   ([`settle`] / [`settle_for_replacement`]) と、母艦へ送る直前 (`sync::push`)。
//!
//! DB のアルバムアーティストをファイルへ書く処理は、曲を **読む前に** [`settle`] を呼び、書く値は
//! [`value_for_tags`] で取ること。
//!
//! | ファイル | DB | 待ち |
//! |---|---|---|
//! | アーティストは DB の値と同じで、アルバムアーティストだけが違う | ファイルの値にする | 外す |
//! | アルバムアーティストが同じ・タグが無い・アーティストも違う | そのまま | 外す |
//! | 無い・読めない | そのまま | 残す |
//!
//! 代用値は取り込んだファイルのアーティストそのものなので、ファイルのアーティストとも違う DB の値は代用値では
//! ない。iTunes XML から取り込んだ曲がこれに当たる: Shift_JIS を Latin-1 と宣言した古いタグは文字化けして
//! 読めるので、違うというだけでファイルの値にすると、XML から入った正しい名前を壊す。
//!
//! 待っているあいだに DB の値が変わっていた曲は、ファイルを見ずに外す (利用者や同期が決めた値を残す)。
//!
//! 直すのは DB だけで、ファイルには書かず、動かさない (整理先のフォルダは、次の編集で通常の規則どおりに
//! 移る)。利用者の変更ではないので操作履歴には残さない。

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;
use std::time::Duration;

use crate::app_ctx::AppCtx;
use crate::db::activity::file_fingerprint;
use crate::db::Database;
use crate::importer::ArtistTags;
use crate::models::Track;

/// 起動後に読み直しを始めるまでの待ち時間 (起動直後の I/O と競合させない)。
const STARTUP_DELAY: Duration = Duration::from_secs(15);

/// 1 曲を確かめた結果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Settled {
    /// 待っていない曲 (何もしていない)。
    NotPending,
    /// DB をファイルの値に直した。
    Fixed,
    /// DB の値のままにして、待ちから外した。
    Kept,
    /// ファイルを読めない (読んでいるあいだに変わったときも) ので、待ちに残した。
    Unreadable,
}

/// [`recheck_all`] の件数。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RecheckSummary {
    /// 待っていた曲。
    pub pending: usize,
    /// ファイルの値に直した曲。
    pub fixed: usize,
    /// DB の値のままにした曲。
    pub kept: usize,
    /// ファイルを読めず (クラウドにだけあるファイルは読まずに)、待ちに残した曲。
    pub unreadable: usize,
}

/// 曲が待っていれば、ファイルのタグと照らし合わせて DB の値を確定させる (規則はモジュールの説明)。
/// 失敗しても呼び出し側の操作は続ける (ログに残し、待ちに残した曲は次の機会にまた確かめる)。
pub fn settle(db: &Database, track_id: i64) {
    log_error(track_id, settle_with(db, track_id, read_tags));
}

/// 曲を `new_file` へ置き換える前の [`settle`]。いまのファイルを読めないとき (無い・壊れているのが
/// 置き換えの主な理由) は、代わりに `new_file` のタグに同じ規則を当てる。
pub fn settle_for_replacement(db: &Database, track_id: i64, new_file: &Path) {
    let read = |current: &Path| read_tags(current).or_else(|| read_tags(new_file));
    log_error(track_id, settle_with(db, track_id, read));
}

/// 曲のファイルのタグへ書くアルバムアーティスト。直前の [`settle`] で確かめられなかった曲 (一時的に
/// 読めなかった・DB に書けなかった) は None (ファイルにある値に触らない) にして、代用値を書かない。
pub fn value_for_tags<'a>(db: &Database, track: &'a Track) -> Option<&'a str> {
    match db.pending_album_artist(track.track_id) {
        Ok(None) => track.album_artist.as_deref(),
        Ok(Some(_)) | Err(_) => None,
    }
}

/// 待っている曲をすべて確かめる。1 曲ずつ別のトランザクションで書き、ファイルを読むあいだは DB の
/// ロックを持たない。1 曲の失敗で残りを止めない。待っている曲が無ければファイルには触れない。
pub fn recheck_all(db: &Database) -> rusqlite::Result<RecheckSummary> {
    db.drop_orphan_album_artist_rechecks()?;
    let track_ids = db.pending_album_artist_track_ids()?;
    let mut summary = RecheckSummary {
        pending: track_ids.len(),
        ..Default::default()
    };
    let read = |path: &Path| {
        if is_cloud_only(path) {
            None
        } else {
            read_tags(path)
        }
    };
    for track_id in track_ids {
        let result = settle_with(db, track_id, read);
        match result {
            Ok(Settled::Fixed) => summary.fixed += 1,
            Ok(Settled::Kept) => summary.kept += 1,
            Ok(Settled::Unreadable) => summary.unreadable += 1,
            Ok(Settled::NotPending) | Err(_) => {}
        }
        log_error(track_id, result);
    }
    Ok(summary)
}

/// 起動時の読み直しをバックグラウンドで始める (起動はブロックしない)。
pub fn spawn_startup_recheck(ctx: AppCtx) {
    let spawned = std::thread::Builder::new()
        .name("album-artist-recheck".into())
        .spawn(move || {
            std::thread::sleep(STARTUP_DELAY);
            startup_recheck(&ctx);
        });
    if let Err(e) = spawned {
        crate::elog!("album artist recheck: failed to spawn thread: {e}");
    }
}

/// [`spawn_startup_recheck`] の本体。待っている曲があったときだけログに 1 行残し、1 曲でも直したら
/// 画面に一覧を取り直させる。
fn startup_recheck(ctx: &AppCtx) {
    let summary = match Database::open(&ctx.app_data_dir).and_then(|db| recheck_all(&db)) {
        Ok(s) => s,
        Err(e) => {
            crate::elog!("album artist recheck failed: {e}");
            return;
        }
    };
    if summary.pending == 0 {
        return;
    }
    crate::logging::write_line(
        "info",
        &format!(
            "album artist recheck: {} pending, {} fixed, {} kept, {} unreadable",
            summary.pending, summary.fixed, summary.kept, summary.unreadable
        ),
    );
    if summary.fixed > 0 {
        ctx.events
            .emit("library-changed", serde_json::json!({ "playlistId": null }));
    }
}

fn log_error(track_id: i64, result: rusqlite::Result<Settled>) {
    if let Err(e) = result {
        crate::elog!("album artist recheck: track {track_id} failed: {e}");
    }
}

/// 1 曲を確かめる。`read` は曲のいまのファイルの場所を受け取り、[`read_tags`] と同じ形で返す
/// (場所が空の曲では空のパスを渡す)。
fn settle_with(
    db: &Database,
    track_id: i64,
    read: impl FnOnce(&Path) -> Option<ArtistTags>,
) -> rusqlite::Result<Settled> {
    let Some(pending) = db.pending_album_artist(track_id)? else {
        return Ok(Settled::NotPending);
    };
    if pending.current.as_ref() != Some(&pending.assumed) {
        db.resolve_album_artist(track_id, None)?;
        return Ok(Settled::Kept);
    }
    let location = pending.location_path.unwrap_or_default();
    let path = Path::new(&location);
    let before = file_fingerprint(path);
    let Some(tags) = read(path) else {
        return Ok(Settled::Unreadable);
    };
    // 読んでいるあいだに書き換えられたら信じない。WAV・AIFF はタグが末尾にあるので、(ジャンルの一括編集
    // などで) 書いている途中のファイルは「タグの無いファイル」に見える。
    if file_fingerprint(path) != before {
        return Ok(Settled::Unreadable);
    }
    let assumed = pending.assumed.trim();
    let is_substitute = tags.artist.is_some_and(|v| v.trim() == assumed);
    let new = tags
        .album_artist
        .filter(|v| is_substitute && v.trim() != assumed);
    Ok(if db.resolve_album_artist(track_id, new.as_deref())? {
        Settled::Fixed
    } else {
        Settled::Kept
    })
}

/// ファイルのアーティストとアルバムアーティスト。ファイルが無い・読めなければ None。
fn read_tags(path: &Path) -> Option<ArtistTags> {
    if !path.is_file() {
        return None;
    }
    // 壊れたファイルでタグの読み取りが panic しても、その曲を読めなかったことにして続ける。
    catch_unwind(AssertUnwindSafe(|| crate::importer::read_artist_tags(path)))
        .unwrap_or_else(|_| Err("tag reader panicked".to_string()))
        .map_err(|e| crate::elog!("album artist recheck: {}: {e}", path.display()))
        .ok()
}

/// クラウドにだけあるファイル (OneDrive の「オンラインのみ」・iCloud Drive の未ダウンロード) か。
/// 読むとダウンロードが始まるので、全曲の読み直しでは開かずに待ちに残す (編集の直前には読む。
/// どのみちタグを書くために開く)。
fn is_cloud_only(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // FILE_ATTRIBUTE_OFFLINE | RECALL_ON_OPEN | RECALL_ON_DATA_ACCESS
        const NOT_LOCAL: u32 = 0x1000 | 0x4_0000 | 0x40_0000;
        std::fs::metadata(path).is_ok_and(|m| m.file_attributes() & NOT_LOCAL != 0)
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::macos::fs::MetadataExt;
        const SF_DATALESS: u32 = 0x4000_0000;
        std::fs::metadata(path).is_ok_and(|m| m.st_flags() & SF_DATALESS != 0)
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = path;
        false
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::path::PathBuf;

    use tempfile::TempDir;

    use crate::db::tracks::SEARCH_TEXT_EXPR;
    use crate::importer::tests::comp_wav;
    use crate::importer::{import_in_place, import_with_actions, read_source_tags};
    use crate::library::activity::{detail, undo, Journal, Recorded, Source, UndoOutcome};
    use crate::library::edit::{apply_track_edit, check_edit, TrackEditOutcome};
    use crate::library_match::replace::{finalize_replacement, NewFile, OldFilePolicy};
    use crate::models::{ImportActionItem, ItemAction, TrackEdit};
    use crate::organizer;

    const VA: &str = "Various Artists";

    /// 取り込み済みの曲を、v0.27.0 までの版で取り込んでから更新した直後の状態にする: アルバムアーティストを
    /// アーティスト名にし、更新後の最初の起動と同じ手順で待ちに入れる。
    fn make_legacy(db: &Database) {
        db.conn
            .execute_batch(&format!(
                "UPDATE tracks SET album_artist = artist;
                 UPDATE tracks SET search_text = {SEARCH_TEXT_EXPR};
                 DROP TABLE album_artist_recheck;"
            ))
            .unwrap();
        crate::db::album_artist::migrate_album_artist_recheck(&db.conn).unwrap();
    }

    fn file_album_artist(path: &Path) -> Option<String> {
        read_source_tags(path).unwrap().album_artist
    }

    fn edit(f: impl FnOnce(&mut TrackEdit)) -> TrackEdit {
        let mut e = TrackEdit::default();
        f(&mut e);
        e
    }

    fn memo() -> TrackEdit {
        edit(|e| e.comments = Some("memo".into()))
    }

    /// 以前の版で取り込んだ 1 曲。アーティストは `Guest`、ファイルのアルバムアーティストは
    /// `Various Artists`、DB のアルバムアーティストは代用値の `Guest`。
    pub(crate) struct Legacy {
        pub dir: TempDir,
        pub db: Database,
        pub id: i64,
        /// 以前の版の整理先 (`lib/Guest/Comp/`) にある曲のファイル。
        pub file: PathBuf,
    }

    impl Legacy {
        /// `organize` なら整理先を `lib` にする。
        pub fn new(organize: bool) -> Self {
            let dir = TempDir::new().unwrap();
            let db = Database::open_memory().unwrap();
            let file = dir.path().join("lib/Guest/Comp/Song.wav");
            comp_wav(&file, "Song", "Guest", Some(VA));
            let id = import_in_place(&db, &file).unwrap();
            make_legacy(&db);
            let t = Legacy { dir, db, id, file };
            if organize {
                t.db.set_state("library_root", &t.lib().to_string_lossy())
                    .unwrap();
            }
            assert_eq!(t.album_artist(), "Guest");
            assert!(t.pending());
            t
        }

        fn lib(&self) -> PathBuf {
            self.dir.path().join("lib")
        }

        fn track(&self) -> Track {
            self.db.get_track_by_track_id(self.id).unwrap().unwrap()
        }

        fn album_artist(&self) -> String {
            self.track().album_artist.unwrap()
        }

        fn pending(&self) -> bool {
            self.db.pending_album_artist(self.id).unwrap().is_some()
        }

        /// ドライブを外す (ファイルを読めなくする)。
        fn unplug(&self) {
            std::fs::rename(&self.file, self.dir.path().join("away.wav")).unwrap();
        }

        /// ドライブを戻す。
        fn plug(&self) {
            std::fs::rename(self.dir.path().join("away.wav"), &self.file).unwrap();
        }

        /// 確かめた結果を DB に書けないようにする (トリガ `boom` を消すまで)。
        pub fn fail_checks(&self) {
            self.db
                .conn
                .execute_batch(
                    "CREATE TRIGGER boom BEFORE DELETE ON album_artist_recheck
                     BEGIN SELECT RAISE(ABORT, 'boom'); END;",
                )
                .unwrap();
        }

        fn edit(&self, e: &TrackEdit) -> TrackEditOutcome {
            apply_track_edit(&self.db, self.id, e).unwrap().unwrap()
        }

        /// 操作履歴つきの編集。
        fn recorded_edit(&self, e: &TrackEdit) -> Recorded {
            let mut j = Journal::new(Source::Desktop, None);
            j.apply_track_edit(&self.db, self.id, e).unwrap().unwrap();
            j.commit(&self.db).unwrap()
        }

        fn undo(&self, id: i64) {
            let out = undo(&self.db, id, false, Source::Desktop).unwrap();
            assert!(matches!(out, UndoOutcome::Undone { .. }), "{out:?}");
        }

        /// タグ付きの置き換え用ファイル `in/new.wav`。
        fn new_file(&self, album_artist: &str) -> PathBuf {
            let new = self.dir.path().join("in/new.wav");
            comp_wav(&new, "Song", "Guest", Some(album_artist));
            new
        }

        /// 取り込みの「置き換え」で `new` へ置き換え、置いた先のパスを返す。
        fn replace_with(&self, new: &Path) -> PathBuf {
            let item = ImportActionItem {
                path: new.to_string_lossy().into(),
                action: ItemAction::Replace,
                replace_track_id: Some(self.id),
            };
            let s = import_with_actions(&self.db, &[item], |_, _| {});
            assert_eq!((s.replaced, s.failed), (1, 0), "{:?}", s.results[0].error);
            s.results[0].new_path.clone().unwrap().into()
        }
    }

    /// 全曲の読み直し: DB のアルバムアーティストだけを直し、ほかの項目・`date_modified`・場所・ファイルは
    /// 変えない。読めなかった曲は待ちに残り、ファイルが戻れば次の回で直る。
    #[test]
    fn recheck_all_fixes_only_the_db_and_keeps_unreadable_tracks() {
        let dir = TempDir::new().unwrap();
        let db = Database::open_memory().unwrap();
        let add = |name: &str, album_artist: Option<&str>| {
            let f = dir.path().join(format!("{name}.wav"));
            comp_wav(&f, name, "Guest", album_artist);
            (import_in_place(&db, &f).unwrap(), f)
        };
        let (fixed, fixed_file) = add("fixed", Some(VA));
        add("same", Some(" Guest "));
        add("untagged", None);
        let (missing, missing_file) = add("missing", Some(VA));
        let (broken, broken_file) = add("broken", Some(VA));
        let (deleted, _) = add("deleted", Some(VA));
        db.conn
            .execute(
                "UPDATE tracks SET date_modified = '2020-01-01T00:00:00Z'",
                [],
            )
            .unwrap();
        make_legacy(&db);
        let away = dir.path().join("away.wav");
        std::fs::rename(&missing_file, &away).unwrap();
        std::fs::write(&broken_file, b"not audio").unwrap();
        db.conn
            .execute("DELETE FROM tracks WHERE track_id = ?1", [deleted])
            .unwrap();
        let queue = || db.pending_album_artist_track_ids().unwrap();
        let found = |q: &str| -> Vec<i64> {
            let ids = db.search_track_ids(q).unwrap();
            ids.into_iter().collect()
        };
        let rows = db.get_all_tracks().unwrap();
        let bytes = std::fs::read(&fixed_file).unwrap();
        assert!(found("various").is_empty(), "前提: 検索でも見つからない");

        assert_eq!(
            recheck_all(&db).unwrap(),
            RecheckSummary {
                pending: 5,
                fixed: 1,
                kept: 2,
                unreadable: 2
            }
        );
        assert_eq!(queue(), vec![missing, broken]);
        for mut before in rows {
            let after = db.get_track_by_track_id(before.track_id).unwrap().unwrap();
            if before.track_id == fixed {
                before.album_artist = Some(VA.into());
            }
            assert_eq!(
                serde_json::to_value(&after).unwrap(),
                serde_json::to_value(&before).unwrap()
            );
        }
        assert_eq!(std::fs::read(&fixed_file).unwrap(), bytes);
        assert_eq!(found("various"), vec![fixed]);
        assert_eq!(found("albumartist:\"Various Artists\""), vec![fixed]);

        std::fs::rename(&away, &missing_file).unwrap();
        let again = recheck_all(&db).unwrap();
        assert_eq!((again.pending, again.fixed, again.unreadable), (2, 1, 1));
        let t = db.get_track_by_track_id(missing).unwrap().unwrap();
        assert_eq!(t.album_artist.as_deref(), Some(VA));
        assert_eq!(queue(), vec![broken]);
    }

    /// DB の値がファイルのアーティストとも違えば代用値ではないので、ファイルの値で上書きしない。iTunes XML から
    /// 取り込んだ曲で、Shift_JIS を Latin-1 と宣言したタグが文字化けして読めても、正しい名前が残る。
    #[test]
    fn a_value_that_did_not_come_from_the_file_is_kept() {
        const NAME: &str = "米津玄師";
        // Shift_JIS のバイト列を Latin-1 として読んだ文字列 (lofty がそのようなファイルを読んだときの値)。
        let garbled: String = encoding_rs::SHIFT_JIS
            .encode(NAME)
            .0
            .iter()
            .map(|&b| b as char)
            .collect();
        let dir = TempDir::new().unwrap();
        let db = Database::open_memory().unwrap();
        let f = dir.path().join("song.wav");
        comp_wav(&f, "Song", &garbled, Some(&garbled));
        let id = import_in_place(&db, &f).unwrap();
        db.conn
            .execute("UPDATE tracks SET artist = ?1", [NAME])
            .unwrap();
        make_legacy(&db);

        let s = recheck_all(&db).unwrap();
        assert_eq!((s.pending, s.fixed, s.kept), (1, 0, 1));
        let t = db.get_track_by_track_id(id).unwrap().unwrap();
        assert_eq!(t.album_artist.as_deref(), Some(NAME));
        assert_eq!(db.pending_album_artist(id).unwrap(), None);
        // これまでどおり、次の編集で DB の値がファイルへ入る。
        apply_track_edit(&db, id, &memo()).unwrap().unwrap();
        assert_eq!(file_album_artist(&f).as_deref(), Some(NAME));
    }

    /// 待っている曲の別の項目 (コメント) だけを編集しても、ファイルのアルバムアーティストは残り、DB も直る。
    /// 整理が有効なら、直った値のフォルダへ移る。
    #[test]
    fn editing_another_field_keeps_the_album_artist_in_the_file() {
        use lofty::file::TaggedFileExt;
        use lofty::tag::Accessor;
        for organize in [false, true] {
            let t = Legacy::new(organize);
            let out = t.edit(&memo());
            assert!(!out.file_write_failed && !out.relocate_failed);
            assert_eq!(out.track.album_artist.as_deref(), Some(VA));
            assert_eq!(t.album_artist(), VA);
            assert!(!t.pending());

            let path = PathBuf::from(out.track.location_path.unwrap());
            let folder = if organize {
                "Various Artists/Comp"
            } else {
                "Guest/Comp"
            };
            assert_eq!(path.parent().unwrap(), t.lib().join(folder));
            assert_eq!(file_album_artist(&path).as_deref(), Some(VA));
            let tagged = lofty::probe::Probe::open(&path).unwrap().read().unwrap();
            let comment = tagged.primary_tag().unwrap().comment();
            assert_eq!(comment.as_deref(), Some("memo"), "編集は書けている");
        }
    }

    /// 読み直しは編集の履歴に混ざらない。編集を取り消しても、DB もファイルも代用値に戻らない。
    #[test]
    fn the_correction_is_not_part_of_the_recorded_edit() {
        for organize in [false, true] {
            let t = Legacy::new(organize);
            let rec = t.recorded_edit(&memo());
            let changes = detail(&t.db, rec.id).unwrap().unwrap().changes;
            let fields: Vec<&str> = changes.iter().map(|c| c.field.as_str()).collect();
            if organize {
                assert_eq!(fields, vec!["comments", "location"]);
            } else {
                assert_eq!(fields, vec!["comments"]);
            }

            t.undo(rec.id);
            let after = t.track();
            assert_eq!(after.comments.filter(|c| !c.is_empty()), None);
            assert_eq!(after.album_artist.as_deref(), Some(VA));
            assert_eq!(after.location_path.as_deref(), t.file.to_str());
            assert_eq!(file_album_artist(&t.file).as_deref(), Some(VA));
        }
    }

    /// 更新前の版で記録した編集を更新後に取り消しても、ファイルのアルバムアーティストは残る。
    #[test]
    fn undoing_an_edit_recorded_before_the_update_keeps_the_album_artist() {
        let t = Legacy::new(false);
        let rec = t.recorded_edit(&memo());
        make_legacy(&t.db);
        let w = organizer::TagWrite {
            album_artist: Some(VA),
            ..Default::default()
        };
        organizer::write_tags(&t.file, &w).unwrap();
        assert!(t.pending());

        t.undo(rec.id);
        assert_eq!(file_album_artist(&t.file).as_deref(), Some(VA));
        assert_eq!(t.album_artist(), VA);
        assert!(!t.pending());
    }

    /// ファイルが無いあいだに利用者がアーティスト名と同じ値に決めたら、あとからファイルの値で上書きしない。
    #[test]
    fn an_album_artist_set_by_the_user_is_not_overridden() {
        let t = Legacy::new(false);
        t.unplug();
        t.edit(&edit(|e| e.album_artist = Some("Guest".into())));
        assert!(!t.pending());
        t.plug();
        assert_eq!(recheck_all(&t.db).unwrap(), RecheckSummary::default());
        t.edit(&memo());
        assert_eq!(t.album_artist(), "Guest");
        assert_eq!(file_album_artist(&t.file).as_deref(), Some("Guest"));
    }

    /// ファイルが無いあいだにほかの項目だけを編集した曲は待ちに残り、ファイルが戻ったら直る。
    #[test]
    fn editing_only_the_artist_keeps_the_track_pending() {
        let t = Legacy::new(false);
        t.unplug();
        t.edit(&edit(|e| e.artist = Some("Someone".into())));
        assert_eq!(t.album_artist(), "Guest");
        assert!(t.pending());
        t.plug();
        assert_eq!(recheck_all(&t.db).unwrap().fixed, 1);
        assert_eq!(t.album_artist(), VA);
        assert_eq!(t.track().artist.as_deref(), Some("Someone"));
    }

    /// 待っているあいだに (同期など) 別の経路が変えた値は残す。
    #[test]
    fn a_value_changed_by_another_writer_is_kept() {
        let t = Legacy::new(false);
        t.db.conn
            .execute("UPDATE tracks SET album_artist = 'Master'", [])
            .unwrap();
        let s = recheck_all(&t.db).unwrap();
        assert_eq!((s.pending, s.fixed, s.kept), (1, 0, 1));
        assert_eq!(t.album_artist(), "Master");
        assert!(!t.pending());
    }

    /// ファイルを読んでいるあいだに DB の値が決まったら、読んだ値で上書きしない。
    #[test]
    fn a_change_made_while_reading_the_file_wins() {
        let by_user: fn(&Legacy) = |t| {
            let e = edit(|e| e.album_artist = Some("Guest".into()));
            t.db.update_track(t.id, &check_edit(&e).unwrap()).unwrap();
        };
        let by_sync: fn(&Legacy) = |t| {
            t.db.conn
                .execute("UPDATE tracks SET album_artist = 'Master'", [])
                .unwrap();
        };
        for (write, expected) in [(by_user, "Guest"), (by_sync, "Master")] {
            let t = Legacy::new(false);
            let settled = settle_with(&t.db, t.id, |path| {
                write(&t);
                read_tags(path)
            });
            assert_eq!(settled.unwrap(), Settled::Kept);
            assert_eq!(t.album_artist(), expected);
            assert!(!t.pending());
        }
    }

    /// 書いている途中の WAV は「タグの無いファイル」に見える。それを信じて待ちから外さない。
    #[test]
    fn a_file_rewritten_while_being_read_stays_pending() {
        let t = Legacy::new(false);
        let full = std::fs::read(&t.file).unwrap();
        std::fs::write(&t.file, &full[..full.len() / 2]).unwrap();
        let settled = settle_with(&t.db, t.id, |path| {
            let tags = read_tags(path);
            assert_eq!(tags, Some(ArtistTags::default()), "前提");
            std::fs::write(path, &full).unwrap();
            tags
        });
        assert_eq!(settled.unwrap(), Settled::Unreadable);
        assert_eq!(recheck_all(&t.db).unwrap().fixed, 1);
        assert_eq!(t.album_artist(), VA);
    }

    /// 整理先のある置き換え: いまのファイルの値 (読めなければ新しいファイルの値) がタグとフォルダに使われる。
    #[test]
    fn replacing_uses_the_real_album_artist_for_the_tag_and_folder() {
        for old_present in [true, false] {
            let t = Legacy::new(true);
            let new = t.new_file(if old_present { "Other" } else { VA });
            if !old_present {
                t.unplug();
            }
            let placed = t.replace_with(&new);
            assert_eq!(
                placed.parent().unwrap(),
                t.lib().join("Various Artists/Comp"),
                "old_present={old_present}"
            );
            assert_eq!(file_album_artist(&placed).as_deref(), Some(VA));
            assert_eq!(t.album_artist(), VA);
            assert!(!t.pending());
        }
    }

    /// 整理先の無い置き換えは利用者のファイルをそのまま使うので、そのアルバムアーティストを消さない。
    #[test]
    fn replacing_in_place_keeps_the_album_artist_of_the_source_file() {
        for old in ["present", "missing", "broken"] {
            let t = Legacy::new(false);
            let new = t.new_file(VA);
            match old {
                "missing" => t.unplug(),
                "broken" => std::fs::write(&t.file, b"not audio").unwrap(),
                _ => {}
            }
            assert_eq!(t.replace_with(&new), new);
            assert_eq!(file_album_artist(&new).as_deref(), Some(VA), "{old}");
            assert_eq!(t.album_artist(), VA, "{old}");
        }
    }

    /// 取り込みを通らない置き換え (変換して置き換えなど) も、代用値を新しいファイルへ書かない。
    #[test]
    fn finalize_replacement_checks_the_album_artist_itself() {
        for old_present in [true, false] {
            let t = Legacy::new(false);
            let new = t.new_file(if old_present { "Other" } else { VA });
            if !old_present {
                t.unplug();
            }
            let out = finalize_replacement(
                &t.db,
                t.id,
                NewFile {
                    path: new,
                    owned: true,
                    desired: None,
                    library_root: None,
                    old_policy: OldFilePolicy::MoveToReplaced,
                },
            )
            .unwrap();
            let tag = file_album_artist(Path::new(&out.new_path));
            assert_eq!(tag.as_deref(), Some(VA), "old_present={old_present}");
            assert_eq!(t.album_artist(), VA);
        }
    }

    /// 確かめるのに失敗しても編集・置き換えは続き、代用値はファイルへ書かない。次の機会に直る。
    #[test]
    fn a_failed_check_never_writes_the_substitute() {
        let t = Legacy::new(false);
        t.fail_checks();
        let out = t.edit(&memo());
        assert!(!out.file_write_failed);
        assert_eq!(out.track.comments.as_deref(), Some("memo"));
        assert_eq!(file_album_artist(&t.file).as_deref(), Some(VA));
        let placed = t.replace_with(&t.new_file("Other"));
        assert_eq!(file_album_artist(&placed).as_deref(), Some("Other"));
        assert_eq!(t.album_artist(), "Guest");
        assert!(t.pending());

        t.db.conn.execute_batch("DROP TRIGGER boom;").unwrap();
        assert_eq!(recheck_all(&t.db).unwrap().fixed, 1);
        assert_eq!(t.album_artist(), "Other");
    }

    /// 起動時の読み直しは、1 曲でも直したときだけ画面に知らせる。待っている曲が無ければ何もしない。
    #[test]
    fn startup_recheck_notifies_only_when_something_was_fixed() {
        let dir = TempDir::new().unwrap();
        let ctx = AppCtx::for_test(dir.path());
        let mut events = ctx.events.subscribe();
        let f = dir.path().join("song.wav");
        comp_wav(&f, "Song", "Guest", Some(VA));
        let id = {
            let db = Database::open(&ctx.app_data_dir).unwrap();
            let id = import_in_place(&db, &f).unwrap();
            make_legacy(&db);
            id
        };

        // 読めない曲だけなら知らせない (待ちに残る)。
        let away = dir.path().join("away.wav");
        std::fs::rename(&f, &away).unwrap();
        startup_recheck(&ctx);
        assert!(events.try_recv().is_err());
        std::fs::rename(&away, &f).unwrap();

        startup_recheck(&ctx);
        let ev = events.try_recv().unwrap();
        assert_eq!(ev.event, "library-changed");
        assert_eq!(ev.data, serde_json::json!({ "playlistId": null }));
        let db = Database::open(&ctx.app_data_dir).unwrap();
        let t = db.get_track_by_track_id(id).unwrap().unwrap();
        assert_eq!(t.album_artist.as_deref(), Some(VA));

        startup_recheck(&ctx);
        assert!(events.try_recv().is_err(), "2 回目は待っている曲が無い");
    }
}

//! 以前の版が取り込みで読み落とした値を、ファイルのタグと 1 回だけ照らし合わせて直す。
//!
//! v0.27.0 までの取り込みは、アルバムアーティストのタグを読まずにアーティスト名を入れ、ジャンルは 1 つ目の値だけを
//! 読み、コンピレーションのフラグと M4A の整数の BPM は読まなかった。編集・置き換え・変換は DB の値 (BPM が空なら
//! 解析値) を曲のファイルへ書くので、そのままだとファイルに元々ある値が消える。読み落としたかもしれない曲 (待ちの
//! 表は [`crate::db::tag_recheck`]) を、次のときに確かめる:
//!
//! - 更新後の起動で、バックグラウンドで全曲 ([`spawn_startup_recheck`])。
//! - そのとき読めなかった曲 (ドライブが外れているなど) は、DB の値をファイルへ書く直前
//!   ([`settle`] / [`settle_for_replacement`]) と、母艦へ送る直前 (`sync::push`)。
//!
//! これらの値をファイルへ書く処理は、曲を **読む前に** [`settle`] を呼び、書く値は [`values_for_tags`] で
//! 取ること。
//!
//! | 項目 | 直すとき | 直した値 |
//! |---|---|---|
//! | アルバムアーティスト | ファイルのアーティストは DB の値と同じで、アルバムアーティストだけが違う | ファイルの値 |
//! | ジャンル | ファイルに値が 2 つ以上あり、1 つ目が DB の値と同じ | 全部をまとめたもの |
//! | コンピレーション | DB に印が無く、ファイルにフラグがある | 印を付ける |
//! | BPM | DB が空で、M4A に整数の BPM がある | ファイルの値 |
//!
//! ファイルを読めた曲は、直しても直さなくても待ちから外す。ファイルが無い・読めない曲は待ちに残す。
//!
//! アルバムアーティストの代用値は取り込んだファイルのアーティストそのものなので、ファイルのアーティストとも違う
//! DB の値は代用値ではない。iTunes XML から取り込んだ曲がこれに当たる: Shift_JIS を Latin-1 と宣言した古い
//! タグは文字化けして読めるので、違うというだけでファイルの値にすると、XML から入った正しい名前を壊す。
//!
//! M4A に文字列の BPM しか無いときは直さない。以前の版も文字列なら取り込みで読んでいたので、DB が空なら、あとから
//! 書き戻しで入った解析値。
//!
//! 待っているあいだに DB の値が変わった項目は直さない (利用者や同期が決めた値を残す)。
//!
//! 直すのは DB だけで、ファイルには書かず、動かさない (整理先のフォルダは、次の編集で通常の規則どおりに
//! 移る)。利用者の変更ではないので操作履歴には残さない。

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;
use std::time::Duration;

use crate::app_ctx::AppCtx;
use crate::db::activity::file_fingerprint;
use crate::db::tag_recheck::{PendingTags, TagCorrections};
use crate::db::Database;
use crate::importer::RecheckTags;
use crate::models::Track;

/// 起動後に読み直しを始めるまでの待ち時間 (起動直後の I/O と競合させない)。
const STARTUP_DELAY: Duration = Duration::from_secs(15);

/// 1 曲を確かめた結果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Settled {
    /// 待っていない曲 (何もしていない)。
    NotPending,
    /// DB の値を 1 つ以上直した。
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
    /// 値を直した曲。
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

/// [`settle`] と同じだが、DB に書けなかったら `Err` を返す。確かめないまま続けると、まだ確かめていない値を
/// もとに書き換えてしまう操作 (ジャンルタグの追加・削除) が、その曲を飛ばすために使う。
pub fn try_settle(db: &Database, track_id: i64) -> rusqlite::Result<()> {
    settle_with(db, track_id, read_tags).map(|_| ())
}

/// 曲を `new_file` へ置き換える前の [`settle`]。いまのファイルを読めないとき (無い・壊れているのが
/// 置き換えの主な理由) は、代わりに `new_file` のタグに同じ規則を当てる。
pub fn settle_for_replacement(db: &Database, track_id: i64, new_file: &Path) {
    let read = |current: &Path| read_tags(current).or_else(|| read_tags(new_file));
    log_error(track_id, settle_with(db, track_id, read));
}

/// 曲のファイルのタグへ書いてよい値 ([`values_for_tags`])。None の項目は書かない (ファイルにある値に触らない)。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TagValues<'a> {
    pub album_artist: Option<&'a str>,
    pub genre: Option<&'a str>,
    pub compilation: Option<bool>,
    /// 曲の BPM が空のとき、代わりに解析値を書いてよいか。
    pub analyzed_bpm: bool,
}

/// 曲のファイルのタグへ書く、アルバムアーティスト・ジャンル・コンピレーションと、BPM を解析値で代用してよいか。
/// 直前の [`settle`] で確かめられなかった項目 (一時的に読めなかった・DB に書けなかった) は None / false にして、
/// 読み落とした値を書かない。`track` は [`settle`] の後に読んだものを渡す。
pub fn values_for_tags<'a>(db: &Database, track: &'a Track) -> TagValues<'a> {
    let Ok(pending) = db.pending_tags(track.track_id) else {
        return TagValues::default();
    };
    let pending = pending.unwrap_or_default();
    TagValues {
        album_artist: match pending.album_artist {
            None => track.album_artist.as_deref(),
            Some(_) => None,
        },
        genre: match pending.genre {
            None => track.genre.as_deref(),
            Some(_) => None,
        },
        compilation: (!pending.compilation).then_some(track.compilation),
        analyzed_bpm: !pending.bpm,
    }
}

/// 待っている曲をすべて確かめる。1 曲ずつ別のトランザクションで書き、ファイルを読むあいだは DB の
/// ロックを持たない。1 曲の失敗で残りを止めない。待っている曲が無ければファイルには触れない。
pub fn recheck_all(db: &Database) -> rusqlite::Result<RecheckSummary> {
    db.drop_orphan_tag_rechecks()?;
    let track_ids = db.tag_recheck_track_ids()?;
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
        .name("tag-recheck".into())
        .spawn(move || {
            std::thread::sleep(STARTUP_DELAY);
            startup_recheck(&ctx);
        });
    if let Err(e) = spawned {
        crate::elog!("tag recheck: failed to spawn thread: {e}");
    }
}

/// [`spawn_startup_recheck`] の本体。待っている曲があったときだけログに 1 行残し、1 曲でも直したら
/// 画面に一覧を取り直させる。
fn startup_recheck(ctx: &AppCtx) {
    let summary = match Database::open(&ctx.app_data_dir).and_then(|db| recheck_all(&db)) {
        Ok(s) => s,
        Err(e) => {
            crate::elog!("tag recheck failed: {e}");
            return;
        }
    };
    if summary.pending == 0 {
        return;
    }
    crate::logging::write_line(
        "info",
        &format!(
            "tag recheck: {} pending, {} fixed, {} kept, {} unreadable",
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
        crate::elog!("tag recheck: track {track_id} failed: {e}");
    }
}

/// 1 曲を確かめる。`read` は曲のいまのファイルの場所を受け取り、[`read_tags`] と同じ形で返す
/// (場所が空の曲では空のパスを渡す)。
fn settle_with(
    db: &Database,
    track_id: i64,
    read: impl FnOnce(&Path) -> Option<RecheckTags>,
) -> rusqlite::Result<Settled> {
    let Some(pending) = db.pending_tags(track_id)? else {
        return Ok(Settled::NotPending);
    };
    if pending.is_empty() {
        // 待っているあいだに全部決まった。ファイルは見なくてよい。
        db.resolve_tag_recheck(track_id, &TagCorrections::default())?;
        return Ok(Settled::Kept);
    }
    let path = Path::new(pending.location_path.as_deref().unwrap_or_default());
    let before = file_fingerprint(path);
    let Some(tags) = read(path) else {
        return Ok(Settled::Unreadable);
    };
    // 読んでいるあいだに書き換えられたら信じない。WAV・AIFF はタグが末尾にあるので、(ジャンルの一括編集
    // などで) 書いている途中のファイルは「タグの無いファイル」に見える。
    if file_fingerprint(path) != before {
        return Ok(Settled::Unreadable);
    }
    let new = corrections(&pending, tags);
    Ok(if db.resolve_tag_recheck(track_id, &new)? {
        Settled::Fixed
    } else {
        Settled::Kept
    })
}

/// 待っている項目のうち、ファイルのタグ `tags` から直すもの (規則はモジュールの説明の表)。
fn corrections(pending: &PendingTags, tags: RecheckTags) -> TagCorrections {
    let album_artist = pending.album_artist.as_deref().and_then(|assumed| {
        let is_substitute = tags.artist.is_some_and(|v| v.trim() == assumed.trim());
        tags.album_artist
            .filter(|v| is_substitute && v.trim() != assumed.trim())
    });
    let genre = pending.genre.as_deref().and_then(|assumed| {
        let is_first = tags.first_genre.as_deref() == Some(assumed);
        // [House, house] のように、まとめても DB の値と同じなら直すものは無い。
        tags.joined_genres
            .filter(|joined| is_first && joined != assumed)
    });
    TagCorrections {
        album_artist,
        genre,
        compilation: pending.compilation && tags.compilation,
        bpm: tags.integer_bpm.filter(|_| pending.bpm),
    }
}

/// 読み直しで見るタグ。ファイルが無い・読めなければ None。
fn read_tags(path: &Path) -> Option<RecheckTags> {
    if !path.is_file() {
        return None;
    }
    // 壊れたファイルでタグの読み取りが panic しても、その曲を読めなかったことにして続ける。
    catch_unwind(AssertUnwindSafe(|| {
        crate::importer::read_recheck_tags(path)
    }))
    .unwrap_or_else(|_| Err("tag reader panicked".to_string()))
    .map_err(|e| crate::elog!("tag recheck: {}: {e}", path.display()))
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

    use lofty::mp4::DataType::{BeSignedInteger, Utf8};
    use lofty::tag::ItemKey;
    use tempfile::TempDir;

    use crate::db::tag_recheck::tests::requeue;
    use crate::db::tracks::SEARCH_TEXT_EXPR;
    use crate::importer::tests::comp_wav;
    use crate::importer::{import_in_place, import_with_actions, read_source_tags};
    use crate::library::activity::{detail, undo, Journal, Recorded, Source, UndoOutcome};
    use crate::library::edit::{apply_track_edit, check_edit, TrackEditOutcome};
    use crate::library_match::replace::{finalize_replacement, NewFile, OldFilePolicy};
    use crate::metadata::tags::tests::{
        add_items, all_items, sample_files, tempo_data, values, write_bpm_like_older_versions,
        write_tempo,
    };
    use crate::models::{ImportActionItem, ItemAction, TrackEdit};

    const VA: &str = "Various Artists";
    /// 以前の版が読み落とす、2 つ目のジャンルとコンピレーションのフラグ。
    const MISSED: [(ItemKey, &str); 3] = [
        (ItemKey::Genre, "House"),
        (ItemKey::Genre, "Techno"),
        (ItemKey::FlagCompilation, "1"),
    ];

    /// 取り込み済みの曲を、v0.27.0 までの版で取り込んでから更新した直後の状態にする: アルバムアーティストは
    /// アーティスト名、ジャンルは 1 つ目 (テストのジャンルは 1 語なので、最初のタグと同じ)、コンピレーションの印は
    /// 無し。そのうえで、更新後の最初の起動と同じ手順で待ちに入れる。
    fn make_legacy(db: &Database) {
        db.conn
            .execute_batch(&format!(
                "UPDATE tracks SET album_artist = artist, compilation = 0,
                     genre = substr(genre, 1, instr(genre || ' ', ' ') - 1);
                 UPDATE tracks SET search_text = {SEARCH_TEXT_EXPR};"
            ))
            .unwrap();
        requeue(db);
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
            Self::with(organize, &[])
        }

        /// ファイルにはジャンルが 2 つとコンピレーションのフラグもあり、DB には 1 つ目のジャンルだけがある曲。
        pub fn with_missed_tags(organize: bool) -> Self {
            let t = Self::with(organize, &MISSED);
            assert_eq!(t.genre(), "House");
            assert!(!t.track().compilation);
            t
        }

        fn with(organize: bool, items: &[(ItemKey, &str)]) -> Self {
            let dir = TempDir::new().unwrap();
            let db = Database::open_memory().unwrap();
            let file = dir.path().join("lib/Guest/Comp/Song.wav");
            comp_wav(&file, "Song", "Guest", Some(VA));
            add_items(&file, items);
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

        /// `write_bpm` で BPM を書いた M4A。DB の BPM は空で、解析値は 64。
        fn m4a(write_bpm: impl Fn(&Path)) -> Self {
            let dir = TempDir::new().unwrap();
            let db = Database::open_memory().unwrap();
            let file = sample_files(dir.path()).remove(4);
            write_bpm(&file);
            let id = import_in_place(&db, &file).unwrap();
            db.conn
                .execute_batch(
                    "UPDATE tracks SET bpm = NULL;
                     INSERT INTO track_analysis (persistent_id, track_id, version, bpm)
                     SELECT persistent_id, track_id, 2, 64.0 FROM tracks;",
                )
                .unwrap();
            make_legacy(&db);
            let t = Legacy { dir, db, id, file };
            assert!(t.db.pending_tags(id).unwrap().unwrap().bpm, "前提");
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

        fn genre(&self) -> String {
            self.track().genre.unwrap()
        }

        fn pending(&self) -> bool {
            self.db.pending_tags(self.id).unwrap().is_some()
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
                    "CREATE TRIGGER boom BEFORE DELETE ON tag_recheck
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

        /// 操作履歴つきでジャンルタグを足す。
        fn recorded_add_genre(&self, tag: &str) -> Recorded {
            let mut j = Journal::new(Source::Desktop, None);
            let out = j
                .edit_genre_tags(&self.db, &[self.id], &[tag], &[])
                .unwrap();
            assert_eq!((out.updated, out.file_write_failed), (1, 0));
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

    /// 全曲の読み直し: DB の読み落とした項目だけを直し、ほかの項目・`date_modified`・場所・ファイルは
    /// 変えない。読めなかった曲は待ちに残り、ファイルが戻れば次の回で直る。
    #[test]
    fn recheck_all_fixes_only_the_db_and_keeps_unreadable_tracks() {
        let dir = TempDir::new().unwrap();
        let db = Database::open_memory().unwrap();
        let add = |name: &str, album_artist: Option<&str>, items: &[(ItemKey, &str)]| {
            let f = dir.path().join(format!("{name}.wav"));
            comp_wav(&f, name, "Guest", album_artist);
            add_items(&f, items);
            (import_in_place(&db, &f).unwrap(), f)
        };
        let (fixed, fixed_file) = add("fixed", Some(VA), &[]);
        let (all_missed, all_missed_file) = add("all", Some(VA), &MISSED);
        add("same", Some(" Guest "), &[(ItemKey::Genre, "House")]);
        add("untagged", None, &[]);
        let (missing, missing_file) = add("missing", Some(VA), &[]);
        let (broken, broken_file) = add("broken", Some(VA), &[]);
        let (deleted, _) = add("deleted", Some(VA), &[]);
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
        let queue = || db.tag_recheck_track_ids().unwrap();
        let found = |q: &str| -> Vec<i64> {
            let mut ids: Vec<i64> = db.search_track_ids(q).unwrap().into_iter().collect();
            ids.sort();
            ids
        };
        let rows = db.get_all_tracks().unwrap();
        let bytes = [&fixed_file, &all_missed_file].map(|f| std::fs::read(f).unwrap());
        assert!(found("various").is_empty(), "前提: 検索でも見つからない");
        assert!(found("techno").is_empty(), "前提: 検索でも見つからない");

        assert_eq!(
            recheck_all(&db).unwrap(),
            RecheckSummary {
                pending: 6,
                fixed: 2,
                kept: 2,
                unreadable: 2
            }
        );
        assert_eq!(queue(), vec![missing, broken]);
        for mut before in rows {
            let after = db.get_track_by_track_id(before.track_id).unwrap().unwrap();
            if [fixed, all_missed].contains(&before.track_id) {
                before.album_artist = Some(VA.into());
            }
            if before.track_id == all_missed {
                before.genre = Some("House Techno".into());
                before.compilation = true;
            }
            assert_eq!(
                serde_json::to_value(&after).unwrap(),
                serde_json::to_value(&before).unwrap()
            );
        }
        let after = [&fixed_file, &all_missed_file].map(|f| std::fs::read(f).unwrap());
        assert_eq!(after, bytes);
        assert_eq!(found("various"), vec![fixed, all_missed]);
        assert_eq!(
            found("albumartist:\"Various Artists\""),
            vec![fixed, all_missed]
        );
        assert_eq!(found("techno"), vec![all_missed]);

        std::fs::rename(&away, &missing_file).unwrap();
        let again = recheck_all(&db).unwrap();
        assert_eq!((again.pending, again.fixed, again.unreadable), (2, 1, 1));
        let t = db.get_track_by_track_id(missing).unwrap().unwrap();
        assert_eq!(t.album_artist.as_deref(), Some(VA));
        assert_eq!(queue(), vec![broken]);
    }

    /// ジャンルとフラグを直す条件。どの曲も 1 回で待ちから外れる。
    #[test]
    fn genre_and_flag_are_fixed_only_when_the_file_holds_what_the_import_missed() {
        use ItemKey::{FlagCompilation, Genre};
        // (ファイルのタグ, DB のジャンル, 直した後のジャンルと印)。DB の印はどれも無し。
        type Case = (
            &'static [(ItemKey, &'static str)],
            &'static str,
            (&'static str, bool),
        );
        let cases: [Case; 9] = [
            // 1 つ目が DB の値と同じなら、全部をまとめた値にする。
            (
                &[(Genre, "House"), (Genre, "Deep House"), (Genre, "Techno")],
                "House",
                ("House Deep Techno", false),
            ),
            // 1 つだけ・まとめても同じ・1 つ目が違う・ファイルに無い。
            (&[(Genre, "House")], "House", ("House", false)),
            (
                &[(Genre, "House"), (Genre, "house")],
                "House",
                ("House", false),
            ),
            (
                &[(Genre, "Techno"), (Genre, "House")],
                "House",
                ("House", false),
            ),
            (&[], "House", ("House", false)),
            // v0.27.0 は、1 つ目が空ならジャンル無しとして読んだ。DB の値はそこから来たものではない。
            (
                &[(Genre, " "), (Genre, "House"), (Genre, "Techno")],
                "House",
                ("House", false),
            ),
            // フラグ。
            (&[(FlagCompilation, "1")], "House", ("House", true)),
            (&[(FlagCompilation, "0")], "House", ("House", false)),
            (&MISSED, "House", ("House Techno", true)),
        ];
        for (items, db_genre, expected) in cases {
            let dir = TempDir::new().unwrap();
            let db = Database::open_memory().unwrap();
            let f = dir.path().join("song.wav");
            comp_wav(&f, "Song", "Guest", None);
            add_items(&f, items);
            let id = import_in_place(&db, &f).unwrap();
            db.conn
                .execute(
                    "UPDATE tracks SET genre = ?1, compilation = 0, album_artist = NULL",
                    [db_genre],
                )
                .unwrap();
            requeue(&db);

            let s = recheck_all(&db).unwrap();
            let fixed = expected != (db_genre, false);
            assert_eq!(
                (s.pending, s.fixed, s.kept),
                (1, usize::from(fixed), usize::from(!fixed)),
                "{items:?}"
            );
            let t = db.get_track_by_track_id(id).unwrap().unwrap();
            assert_eq!(
                (t.genre.as_deref().unwrap(), t.compilation),
                expected,
                "{items:?}"
            );
            assert_eq!(db.pending_tags(id).unwrap(), None);
        }
    }

    /// M4A の BPM の書かれ方。以前の版は、整数を読まず、書き戻しで文字列を足した。
    fn integer(f: &Path) {
        write_tempo(f, BeSignedInteger, &[0, 128]);
    }
    fn integer_and_analyzed_text(f: &Path) {
        integer(f);
        write_bpm_like_older_versions(f, "64");
    }

    /// 空の BPM には、M4A の整数の BPM を入れる。文字列だけなら (以前の版が書いた解析値なので) 入れない。
    #[test]
    fn an_integer_bpm_in_an_m4a_fills_an_empty_bpm() {
        type Case = (fn(&Path), Option<i64>);
        let cases: [Case; 4] = [
            (integer, Some(128)),
            (integer_and_analyzed_text, Some(128)),
            (|f| write_tempo(f, Utf8, b"64"), None),
            (|f| write_tempo(f, BeSignedInteger, &[0, 0]), None),
        ];
        for (i, (write_bpm, expected)) in cases.into_iter().enumerate() {
            let t = Legacy::m4a(write_bpm);
            let before = std::fs::read(&t.file).unwrap();
            let s = recheck_all(&t.db).unwrap();
            let fixed = expected.is_some();
            assert_eq!(
                (s.pending, s.fixed, s.kept),
                (1, usize::from(fixed), usize::from(!fixed)),
                "{i}"
            );
            assert_eq!(t.track().bpm, expected, "{i}");
            assert!(!t.pending(), "{i}");
            assert_eq!(std::fs::read(&t.file).unwrap(), before, "{i}");
        }
    }

    /// 待っている M4A のコメントだけを編集しても、元の BPM は解析値に置き換わらず、DB にも入る。
    #[test]
    fn editing_another_field_keeps_the_integer_bpm() {
        for write_bpm in [integer, integer_and_analyzed_text] {
            let t = Legacy::m4a(write_bpm);
            let out = t.edit(&memo());
            assert!(!out.file_write_failed);
            assert_eq!(out.track.bpm, Some(128));
            assert_eq!(values(&t.file, ItemKey::Comment), ["memo"]);
            assert_eq!(tempo_data(&t.file), [(21, vec![0, 128])]);
        }
    }

    /// ファイルの BPM を確かめられなかったら、解析値を書かない。次の機会に直る。
    #[test]
    fn a_failed_check_never_writes_the_analyzed_bpm() {
        let t = Legacy::m4a(integer);
        t.fail_checks();
        let out = t.edit(&memo());
        assert_eq!((out.file_write_failed, out.track.bpm), (false, None));
        assert_eq!(values(&t.file, ItemKey::Comment), ["memo"]);
        assert_eq!(tempo_data(&t.file), [(21, vec![0, 128])]);
        t.db.conn.execute_batch("DROP TRIGGER boom;").unwrap();
        assert_eq!(recheck_all(&t.db).unwrap().fixed, 1);
        assert_eq!(t.track().bpm, Some(128));
    }

    /// ファイルが無いあいだに利用者が決めた BPM は、空にしたときも、あとからファイルの値で上書きしない。
    #[test]
    fn a_bpm_set_or_cleared_by_the_user_is_kept() {
        // 空の曲には、これまでどおり解析値を書く。
        for (bpm, written) in [(Some(140), 140), (None, 64)] {
            let t = Legacy::m4a(integer);
            t.unplug();
            t.edit(&edit(|e| e.bpm = Some(bpm)));
            t.plug();
            recheck_all(&t.db).unwrap();
            assert_eq!(t.track().bpm, bpm);
            t.edit(&memo());
            assert_eq!(t.track().bpm, bpm);
            assert_eq!(tempo_data(&t.file), [(21, vec![0, written])]);
        }
    }

    /// 置き換えた後のファイルには、いまのファイル (読めなければ新しいファイル) の BPM が残る。
    #[test]
    fn replacing_uses_the_integer_bpm() {
        for (old_present, bpm) in [(true, 128), (false, 130)] {
            let t = Legacy::m4a(integer);
            let new = t.dir.path().join("new.m4a");
            std::fs::copy(&t.file, &new).unwrap();
            write_tempo(&new, BeSignedInteger, &[0, 130]);
            if !old_present {
                t.unplug();
            }
            let placed = t.replace_with(&new);
            assert_eq!(t.track().bpm, Some(i64::from(bpm)));
            assert_eq!(tempo_data(&placed), [(21, vec![0, bpm])]);
        }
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
        assert_eq!(db.pending_tags(id).unwrap(), None);
        // これまでどおり、次の編集で DB の値がファイルへ入る。
        apply_track_edit(&db, id, &memo()).unwrap().unwrap();
        assert_eq!(file_album_artist(&f).as_deref(), Some(NAME));
    }

    /// 待っている曲の別の項目 (コメント) だけを編集しても、ファイルのアルバムアーティストは残り、DB も直る。
    /// 整理が有効なら、直った値のフォルダへ移る。
    #[test]
    fn editing_another_field_keeps_the_album_artist_in_the_file() {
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
            assert_eq!(
                values(&path, ItemKey::Comment),
                ["memo"],
                "編集は書けている"
            );
        }
    }

    /// ジャンルとフラグも同じ。コンピレーションと分かった曲は、整理先の `Compilations/` へ移る。
    #[test]
    fn editing_another_field_keeps_the_genres_and_the_flag_in_the_file() {
        for organize in [false, true] {
            let t = Legacy::with_missed_tags(organize);
            let before = all_items(&t.file);
            let out = t.edit(&memo());
            assert!(!out.file_write_failed && !out.relocate_failed);
            assert_eq!(out.track.genre.as_deref(), Some("House Techno"));
            assert!(out.track.compilation);
            assert!(!t.pending());

            let path = PathBuf::from(out.track.location_path.unwrap());
            let folder = if organize {
                "Compilations/Comp"
            } else {
                "Guest/Comp"
            };
            assert_eq!(path.parent().unwrap(), t.lib().join(folder));
            assert_eq!(values(&path, ItemKey::Comment), ["memo"]);
            let mut after = all_items(&path);
            after.retain(|i| i.key() != ItemKey::Comment);
            assert_eq!(after, before);
        }
    }

    /// 読み直しは編集の履歴に混ざらない。編集を取り消しても、DB もファイルも読み落とした値に戻らない。
    #[test]
    fn the_correction_is_not_part_of_the_recorded_edit() {
        for (organize, missed) in [(false, false), (true, false), (false, true), (true, true)] {
            let t = if missed {
                Legacy::with_missed_tags(organize)
            } else {
                Legacy::new(organize)
            };
            let items = all_items(&t.file);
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
            assert_eq!(
                (after.genre.as_deref(), after.compilation),
                (missed.then_some("House Techno"), missed)
            );
            assert_eq!(after.location_path.as_deref(), t.file.to_str());
            assert_eq!(all_items(&t.file), items);
        }
    }

    /// 更新前の版で記録した編集を更新後に取り消しても、読み落とした値でファイルを上書きしない。
    #[test]
    fn undoing_an_edit_recorded_before_the_update_keeps_the_tags_in_the_file() {
        let t = Legacy::with_missed_tags(false);
        let items = all_items(&t.file);
        let rec = t.recorded_edit(&memo());
        make_legacy(&t.db);
        assert_eq!(
            (t.album_artist(), t.genre()),
            ("Guest".into(), "House".into())
        );
        assert!(t.pending());

        t.undo(rec.id);
        assert_eq!(all_items(&t.file), items);
        assert_eq!(
            (t.album_artist(), t.genre()),
            (VA.into(), "House Techno".into())
        );
        assert!(t.track().compilation);
        assert!(!t.pending());
    }

    /// 待っている曲にジャンルタグを足しても、以前の版が読んでいないジャンルは残る。取り消しても残る。
    #[test]
    fn adding_a_genre_tag_and_undoing_it_keeps_the_missed_genres() {
        let t = Legacy::with_missed_tags(false);
        let rec = t.recorded_add_genre("Acid");
        assert_eq!(t.genre(), "House Techno Acid");
        assert_eq!(values(&t.file, ItemKey::Genre), ["House Techno Acid"]);
        assert_eq!(t.album_artist(), VA, "ほかの項目も一緒に確かめる");
        assert!(!t.pending());
        let changes = detail(&t.db, rec.id).unwrap().unwrap().changes;
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].before, "House Techno");
        assert_eq!(changes[0].after, "House Techno Acid");

        t.undo(rec.id);
        assert_eq!(t.genre(), "House Techno");
        assert_eq!(values(&t.file, ItemKey::Genre), ["House Techno"]);
    }

    /// ファイルが無いあいだに利用者がアーティスト名と同じ値に決めたら、あとからファイルの値で上書きしない。
    #[test]
    fn an_album_artist_set_by_the_user_is_not_overridden() {
        let t = Legacy::new(false);
        t.unplug();
        t.edit(&edit(|e| {
            e.album_artist = Some("Guest".into());
            e.compilation = Some(false);
        }));
        assert!(!t.pending());
        t.plug();
        assert_eq!(recheck_all(&t.db).unwrap(), RecheckSummary::default());
        t.edit(&memo());
        assert_eq!(t.album_artist(), "Guest");
        assert_eq!(file_album_artist(&t.file).as_deref(), Some("Guest"));
    }

    /// ファイルが無いあいだに利用者が決めた項目だけが残り、ほかの項目はファイルが戻ったら直る。
    #[test]
    fn a_field_set_by_the_user_is_kept_and_the_others_are_still_fixed() {
        type Set = fn(&Legacy);
        let album_artist: Set = |t| {
            t.edit(&edit(|e| e.album_artist = Some("Guest".into())));
        };
        let genre: Set = |t| {
            t.edit(&edit(|e| e.genre = Some("House".into())));
        };
        let genre_tag: Set = |t| {
            t.recorded_add_genre("Acid");
        };
        // 足してから外すと、待ちに入れたときの値に戻る。それでも利用者が決めた値。
        let genre_tag_and_back: Set = |t| {
            t.recorded_add_genre("Acid");
            crate::library::genre::edit_genre_tags(&t.db, &[t.id], &[], &["Acid"]).unwrap();
        };
        let compilation: Set = |t| {
            t.edit(&edit(|e| e.compilation = Some(false)));
        };
        for (set, expected) in [
            (album_artist, ("Guest", "House Techno", true)),
            (genre, (VA, "House", true)),
            (genre_tag, (VA, "House Acid", true)),
            (genre_tag_and_back, (VA, "House", true)),
            (compilation, (VA, "House Techno", false)),
        ] {
            let t = Legacy::with_missed_tags(false);
            t.unplug();
            set(&t);
            assert!(t.pending());
            t.plug();
            assert_eq!(recheck_all(&t.db).unwrap().fixed, 1);
            let state = || {
                let row = t.track();
                (
                    row.album_artist.unwrap(),
                    row.genre.unwrap(),
                    row.compilation,
                )
            };
            let expected = (expected.0.to_string(), expected.1.to_string(), expected.2);
            assert_eq!(state(), expected);
            // 決めた値は、次の編集でファイルにも入る。
            t.edit(&memo());
            assert_eq!(state(), expected);
            let file = crate::importer::read_file_tags(&t.file).unwrap();
            assert_eq!(
                (
                    file.album_artist.unwrap(),
                    file.genre.unwrap(),
                    file.compilation
                ),
                expected
            );
        }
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
        let t = Legacy::with_missed_tags(false);
        t.db.conn
            .execute(
                "UPDATE tracks SET album_artist = 'Master', genre = 'Dub', compilation = 1",
                [],
            )
            .unwrap();
        let s = recheck_all(&t.db).unwrap();
        assert_eq!((s.pending, s.fixed, s.kept), (1, 0, 1));
        assert_eq!(
            (t.album_artist(), t.genre()),
            ("Master".into(), "Dub".into())
        );
        assert!(t.track().compilation);
        assert!(!t.pending());

        // 1 項目だけが変わったなら、残りは直す。ファイルを読めないあいだも、変わった値は確定している。
        for (change, known, fixed) in [
            (
                "album_artist = 'Master'",
                (Some("Master"), None, None),
                ("Master", "House Techno"),
            ),
            ("genre = 'Dub'", (None, Some("Dub"), None), (VA, "Dub")),
            (
                "compilation = 1",
                (None, None, Some(true)),
                (VA, "House Techno"),
            ),
        ] {
            let t = Legacy::with_missed_tags(false);
            t.unplug();
            t.db.conn
                .execute(&format!("UPDATE tracks SET {change}"), [])
                .unwrap();
            assert_eq!(recheck_all(&t.db).unwrap().unreadable, 1);
            let track = t.track();
            let write = values_for_tags(&t.db, &track);
            assert_eq!((write.album_artist, write.genre, write.compilation), known);
            t.plug();
            assert_eq!(recheck_all(&t.db).unwrap().fixed, 1);
            assert_eq!((&*t.album_artist(), &*t.genre()), fixed);
            assert!(t.track().compilation);
        }
    }

    /// ファイルを読んでいるあいだに DB の値が決まったら、読んだ値で上書きしない。
    #[test]
    fn a_change_made_while_reading_the_file_wins() {
        let by_user: fn(&Legacy) = |t| {
            let e = edit(|e| {
                e.album_artist = Some("Guest".into());
                e.genre = Some("House".into());
                e.compilation = Some(false);
            });
            t.db.update_track(t.id, &check_edit(&e).unwrap()).unwrap();
        };
        let by_sync: fn(&Legacy) = |t| {
            t.db.conn
                .execute(
                    "UPDATE tracks SET album_artist = 'Master', genre = 'Dub', compilation = 1",
                    [],
                )
                .unwrap();
        };
        for (write, expected) in [
            (by_user, ("Guest", "House", false)),
            (by_sync, ("Master", "Dub", true)),
        ] {
            let t = Legacy::with_missed_tags(false);
            let settled = settle_with(&t.db, t.id, |path| {
                write(&t);
                read_tags(path)
            });
            assert_eq!(settled.unwrap(), Settled::Kept);
            let row = t.track();
            assert_eq!(
                (
                    row.album_artist.as_deref().unwrap(),
                    row.genre.as_deref().unwrap(),
                    row.compilation
                ),
                expected
            );
            assert!(!t.pending());
        }

        // 1 項目だけを (いまと同じ値に) 決めたなら、残りの項目は読んだ値で直す。
        type Decide = fn(&mut TrackEdit);
        let decisions: [(Decide, (&str, &str, bool)); 3] = [
            (
                |e| e.album_artist = Some("Guest".into()),
                ("Guest", "House Techno", true),
            ),
            (|e| e.genre = Some("House".into()), (VA, "House", true)),
            (|e| e.compilation = Some(false), (VA, "House Techno", false)),
        ];
        for (decide, expected) in decisions {
            let t = Legacy::with_missed_tags(false);
            let settled = settle_with(&t.db, t.id, |path| {
                let e = check_edit(&edit(decide)).unwrap();
                t.db.update_track(t.id, &e).unwrap();
                read_tags(path)
            });
            assert_eq!(settled.unwrap(), Settled::Fixed);
            let now = (&*t.album_artist(), &*t.genre(), t.track().compilation);
            assert_eq!(now, expected);
        }
    }

    /// 書いている途中の WAV は「タグの無いファイル」に見える。それを信じて待ちから外さない。
    #[test]
    fn a_file_rewritten_while_being_read_stays_pending() {
        let t = Legacy::with_missed_tags(false);
        let full = std::fs::read(&t.file).unwrap();
        std::fs::write(&t.file, &full[..full.len() / 2]).unwrap();
        let settled = settle_with(&t.db, t.id, |path| {
            let tags = read_tags(path);
            assert_eq!(tags, Some(RecheckTags::default()), "前提");
            std::fs::write(path, &full).unwrap();
            tags
        });
        assert_eq!(settled.unwrap(), Settled::Unreadable);
        assert_eq!(recheck_all(&t.db).unwrap().fixed, 1);
        assert_eq!(
            (t.album_artist(), t.genre()),
            (VA.into(), "House Techno".into())
        );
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

    /// 置き換えで、いまのファイルのジャンルとフラグ (読めなければ新しいファイルのもの) が使われる。
    #[test]
    fn replacing_uses_the_real_genres_and_flag() {
        for old_present in [true, false] {
            let t = Legacy::with_missed_tags(true);
            let new = t.new_file(VA);
            if !old_present {
                t.unplug();
                add_items(&new, &MISSED);
            }
            let placed = t.replace_with(&new);
            assert_eq!(
                placed.parent().unwrap(),
                t.lib().join("Compilations/Comp"),
                "old_present={old_present}"
            );
            let genres: &[&str] = if old_present {
                &["House Techno"]
            } else {
                // 新しいファイルの値は既に同じなので、別々の値のまま残る。
                &["House", "Techno"]
            };
            assert_eq!(values(&placed, ItemKey::Genre), genres);
            assert_eq!(values(&placed, ItemKey::FlagCompilation), ["1"]);
            assert_eq!(t.genre(), "House Techno");
            assert!(t.track().compilation && !t.pending());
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

    /// 取り込みを通らない置き換え (変換して置き換えなど) も、読み落とした値を新しいファイルへ書かない。
    #[test]
    fn finalize_replacement_checks_the_missed_tags_itself() {
        for old_present in [true, false] {
            let t = Legacy::with_missed_tags(false);
            let new = t.new_file(if old_present { "Other" } else { VA });
            add_items(&new, &MISSED);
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
            let placed = Path::new(&out.new_path);
            let tag = file_album_artist(placed);
            assert_eq!(tag.as_deref(), Some(VA), "old_present={old_present}");
            assert_eq!(values(placed, ItemKey::Genre), ["House", "Techno"]);
            assert_eq!(values(placed, ItemKey::FlagCompilation), ["1"]);
            assert_eq!(t.album_artist(), VA);
        }
    }

    /// 確かめるのに失敗しても編集・置き換えは続き、読み落とした値はファイルへ書かない。次の機会に直る。
    #[test]
    fn a_failed_check_never_writes_the_missed_values() {
        let t = Legacy::with_missed_tags(false);
        t.fail_checks();
        let out = t.edit(&memo());
        assert!(!out.file_write_failed);
        assert_eq!(out.track.comments.as_deref(), Some("memo"));
        assert_eq!(file_album_artist(&t.file).as_deref(), Some(VA));
        assert_eq!(values(&t.file, ItemKey::Genre), ["House", "Techno"]);
        assert_eq!(values(&t.file, ItemKey::FlagCompilation), ["1"]);
        let new = t.new_file("Other");
        add_items(&new, &MISSED);
        let placed = t.replace_with(&new);
        assert_eq!(file_album_artist(&placed).as_deref(), Some("Other"));
        assert_eq!(values(&placed, ItemKey::Genre), ["House", "Techno"]);
        assert_eq!(values(&placed, ItemKey::FlagCompilation), ["1"]);
        assert_eq!(
            (t.album_artist(), t.genre()),
            ("Guest".into(), "House".into())
        );
        assert!(!t.track().compilation && t.pending());

        t.db.conn.execute_batch("DROP TRIGGER boom;").unwrap();
        assert_eq!(recheck_all(&t.db).unwrap().fixed, 1);
        assert_eq!(
            (t.album_artist(), t.genre()),
            ("Other".into(), "House Techno".into())
        );
        assert!(t.track().compilation);

        // 待ちの表を読めなければ、どの項目も確かめたとは言えない。
        t.db.conn.execute_batch("DROP TABLE tag_recheck;").unwrap();
        assert_eq!(values_for_tags(&t.db, &t.track()), TagValues::default());
    }

    /// ジャンルを確かめるのに失敗した曲は、ジャンルタグの操作では変えない (足し引きの元の値が分からない)。
    #[test]
    fn a_failed_check_skips_the_genre_tag_edit() {
        let t = Legacy::with_missed_tags(false);
        t.fail_checks();
        let out = crate::library::genre::edit_genre_tags(&t.db, &[t.id], &["Acid"], &[]).unwrap();
        assert_eq!((out.updated, out.db_errors.len()), (0, 1));
        assert!(out.changes.is_empty());
        assert_eq!(t.genre(), "House");
        assert_eq!(values(&t.file, ItemKey::Genre), ["House", "Techno"]);
        assert!(t.pending());
    }

    /// 起動時の読み直しは、1 曲でも直したときだけ画面に知らせる。待っている曲が無ければ何もしない。
    #[test]
    fn startup_recheck_notifies_only_when_something_was_fixed() {
        for items in [&[][..], &MISSED] {
            let dir = TempDir::new().unwrap();
            let ctx = AppCtx::for_test(dir.path());
            let mut events = ctx.events.subscribe();
            let f = dir.path().join("song.wav");
            comp_wav(&f, "Song", "Guest", Some(VA));
            add_items(&f, items);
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
}

//! 以前の版が取り込みで読み落とした値を、ファイルのタグと 1 回だけ照らし合わせて直す。
//!
//! v0.27.0 までの取り込みは、アルバムアーティストのタグを読まずにアーティスト名を入れ、ジャンルは 1 つ目の値だけを
//! 読み、コンピレーションのフラグとキーは読まなかった。編集・置き換え・変換は DB の値を曲のファイルへ書くので、その
//! ままだとファイルに元々ある値が消える。読み落としたかもしれない曲 (待ちの表は [`crate::db::tag_recheck`]) を、
//! 次のときに確かめる:
//!
//! - 更新後の起動で、バックグラウンドで全曲 ([`spawn_startup_recheck`])。
//! - そのとき読めなかった曲 (ドライブが外れているなど) は、DB の値をファイルへ書く直前
//!   ([`settle`] / [`settle_for_replacement`]) と、母艦へ送る直前 (`sync::push`)。
//!
//! iTunes XML から新しく足した曲も、XML に無いキーだけを同じ手順で読む (取り込みの直後に [`spawn_recheck`])。
//!
//! これらの値をファイルへ書く処理は、曲を **読む前に** [`settle`] を呼び、書く値は [`values_for_tags`] で
//! 取ること。
//!
//! | 項目 | 直すとき | 直した値 |
//! |---|---|---|
//! | アルバムアーティスト | ファイルのアーティストは DB の値と同じで、アルバムアーティストだけが違う | ファイルの値 |
//! | ジャンル | ファイルに値が 2 つ以上あり、1 つ目が DB の値と同じ | 全部をまとめたもの |
//! | コンピレーション | DB に印が無く、ファイルにフラグがある | 印を付ける |
//! | キー | DB にファイルのキーが無く、ファイルにある (アプリが書いた値ではない) | 解釈できる 1 つ目 |
//!
//! ファイルを読めた曲は、直しても直さなくても待ちから外す。ファイルが無い・読めない曲は待ちに残す。
//!
//! アルバムアーティストの代用値は取り込んだファイルのアーティストそのものなので、ファイルのアーティストとも違う
//! DB の値は代用値ではない。iTunes XML から取り込んだ曲がこれに当たる: Shift_JIS を Latin-1 と宣言した古い
//! タグは文字化けして読めるので、違うというだけでファイルの値にすると、XML から入った正しい名前を壊す。
//!
//! ファイルのキーが、手動の上書きか解析値をアプリが書くときの文字 (`Am` など) と同じなら、以前の編集で
//! アプリが書いた値とみなし、書いた文字として覚えるだけにする (`tracks.key_tag_written`)。ファイルのキーにすると、
//! 上書きを解除しても解除した値が残り、解析し直してもキーが変わらなくなる。文字で比べるので、アプリが書かない表記
//! (`8A` や `Abm`) は、解析値と同じキーでもファイルのキーになる。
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
use crate::db::tag_recheck::{PendingKey, PendingTags, TagCorrections};
use crate::db::Database;
use crate::importer::RecheckTags;
use crate::metadata::tags;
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
/// もとに書き換えてしまう操作 (ジャンルタグの追加・削除、キーの上書きの取り消し) が、その曲を飛ばしたり操作を
/// やめたりするために使う。
pub fn try_settle(db: &Database, track_id: i64) -> rusqlite::Result<()> {
    settle_with(db, track_id, read_tags).map(|_| ())
}

/// 曲を `new_file` へ置き換える前の [`settle`]。いまのファイルを読めないとき (無い・壊れているのが
/// 置き換えの主な理由) は、代わりに `new_file` のタグに同じ規則を当てる。
///
/// キーだけは `new_file` に当てない。アプリはまだ `new_file` に何も書いていないので、解析値と同じ文字でも、もとから
/// あるキーだから。置き換える側が、タグを書く前に読んで DB に入れる ([`crate::library_match::replace`])。
pub fn settle_for_replacement(db: &Database, track_id: i64, new_file: &Path) {
    let read = |current: &Path| {
        read_tags(current).or_else(|| {
            let mut tags = read_tags(new_file)?;
            tags.keys.clear();
            Some(tags)
        })
    };
    log_error(track_id, settle_with(db, track_id, read));
}

/// 曲のファイルのタグへ書いてよい値 ([`values_for_tags`])。None の項目は書かない (ファイルにある値に触らない)。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TagValues<'a> {
    pub album_artist: Option<&'a str>,
    pub genre: Option<&'a str>,
    pub compilation: Option<bool>,
    /// キーを書いてよいか (ファイルにあるキーを確かめ終えたか)。
    pub key: bool,
}

/// 曲のファイルのタグへ書く、アルバムアーティスト・ジャンル・コンピレーションと、キーを書いてよいか。直前の
/// [`settle`] で確かめられなかった項目 (一時的に読めなかった・DB に書けなかった) は None (キーは false) にして、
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
        key: pending.key.is_none(),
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
    spawn_after(STARTUP_DELAY, ctx);
}

/// 読み直しをすぐにバックグラウンドで始める (iTunes XML の取り込みの後)。起動時の読み直しと重なってもよい (1 曲を
/// 待ちから外せるのは、どちらか一方だけ)。
pub fn spawn_recheck(ctx: AppCtx) {
    spawn_after(Duration::ZERO, ctx);
}

fn spawn_after(delay: Duration, ctx: AppCtx) {
    let spawned = std::thread::Builder::new()
        .name("tag-recheck".into())
        .spawn(move || {
            std::thread::sleep(delay);
            recheck_and_notify(&ctx);
        });
    if let Err(e) = spawned {
        crate::elog!("tag recheck: failed to spawn thread: {e}");
    }
}

/// バックグラウンドの読み直しの本体。待っている曲があったときだけログに 1 行残し、1 曲でも直したら
/// 画面に一覧を取り直させる。
fn recheck_and_notify(ctx: &AppCtx) {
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
    // 読んでいるあいだに書き換えられたら信じない。WAV・AIFF はタグが末尾にあるので、(ジャンルの一括編集
    // などで) 書いている途中のファイルは「タグの無いファイル」に見える。
    let Some(tags) = read(path).filter(|_| file_fingerprint(path) == before) else {
        remember_override(db, track_id, &pending)?;
        return Ok(Settled::Unreadable);
    };
    let new = corrections(&pending, tags);
    Ok(if db.resolve_tag_recheck(track_id, &new)? {
        Settled::Fixed
    } else {
        Settled::Kept
    })
}

/// 読めないファイルには、いまの手動の上書きが書いてあるかもしれない。上書きを変えたり解除したりした後で読んでも
/// ファイルのキーと間違えないように、書いた文字として覚えておく。
fn remember_override(db: &Database, track_id: i64, pending: &PendingTags) -> rusqlite::Result<()> {
    match &pending.key {
        Some(PendingKey {
            user: Some(user),
            written: None,
            ..
        }) => db.set_key_tag_written(track_id, tags::key_text(user).as_deref()),
        _ => Ok(()),
    }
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
    let (file_key, key_written) = match &pending.key {
        Some(key) => split_keys(key, &tags.keys),
        None => (None, None),
    };
    TagCorrections {
        album_artist,
        genre,
        compilation: pending.compilation && tags.compilation,
        file_key,
        key_written,
    }
}

/// ファイルのキーの値 `keys` を、(もとからあったキー, アプリが書いた文字) のどちらか一方にする。
fn split_keys(app: &PendingKey, keys: &[String]) -> (Option<String>, Option<String>) {
    if keys.is_empty() {
        return (None, None);
    }
    let by_app = [
        app.user.as_deref().and_then(tags::key_text),
        app.analyzed
            .as_deref()
            .and_then(tags::key_name_to_initial_key),
        app.written.clone(),
    ]
    .into_iter()
    .flatten()
    .find(|text| keys.iter().all(|k| k == text));
    match by_app {
        Some(text) => (None, Some(text)),
        None => (keys.iter().find_map(|k| tags::parse_key(k)), None),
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

    use lofty::tag::ItemKey;
    use tempfile::TempDir;

    use crate::db::tag_recheck::tests::requeue;
    use crate::db::tracks::SEARCH_TEXT_EXPR;
    use crate::importer::tests::comp_wav;
    use crate::importer::{import_in_place, import_with_actions, read_source_tags};
    use crate::library::activity::{detail, undo, Journal, Recorded, Source, UndoOutcome};
    use crate::library::edit::tests::analyze;
    use crate::library::edit::{apply_track_edit, check_edit, TrackEditOutcome};
    use crate::library_match::replace::{finalize_replacement, NewFile, OldFilePolicy};
    use crate::metadata::tags::tests::{add_items, all_items, set_keys, values};
    use crate::models::{ImportActionItem, ItemAction, TrackEdit};

    const VA: &str = "Various Artists";
    /// 以前の版が読み落とす、2 つ目のジャンルとコンピレーションのフラグ。
    const MISSED: [(ItemKey, &str); 3] = [
        (ItemKey::Genre, "House"),
        (ItemKey::Genre, "Techno"),
        (ItemKey::FlagCompilation, "1"),
    ];

    /// 取り込み済みの曲を、v0.27.0 までの版で取り込んでから更新した直後の状態にする: アルバムアーティストは
    /// アーティスト名、ジャンルは 1 つ目 (テストのジャンルは 1 語なので、最初のタグと同じ)、コンピレーションの印と
    /// ファイルのキーは無し。そのうえで、更新後の最初の起動と同じ手順で待ちに入れる。
    fn make_legacy(db: &Database) {
        db.conn
            .execute_batch(&format!(
                "UPDATE tracks SET album_artist = artist, compilation = 0,
                     key_camelot_file = NULL, key_tag_written = NULL,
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

    /// 手動の上書きを `key` にする (空なら解除)。
    fn key(key: &str) -> TrackEdit {
        edit(|e| e.key_camelot_user = Some(Some(key.into())))
    }

    fn text(v: &str) -> Option<String> {
        Some(v.to_string())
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

        /// (ファイルのキー, アプリが書いた文字)。
        fn keys(&self) -> (Option<String>, Option<String>) {
            let written = self.db.key_tag_written(self.id).unwrap();
            (self.track().key_camelot_file, written)
        }

        /// ファイルのキーのタグ。
        fn key_tags(&self) -> Vec<String> {
            values(&self.file, ItemKey::InitialKey)
        }

        /// 以前の版で手動の上書き 9A を書いた曲。ファイルにもとからあったキーは無く、解析値は 8B。
        fn with_override() -> (Self, Recorded) {
            let t = Self::new(false);
            analyze(&t.db, t.id, "8B");
            let recorded = t.recorded_edit(&key("9A"));
            assert_eq!(t.key_tags(), ["Em"]);
            make_legacy(&t.db);
            assert_eq!(t.keys(), (None, None));
            (t, recorded)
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

    /// 手動の上書きや解析値があっても、ファイルのキーは DB に入る。ただし、アプリがそれを書いたときと同じ文字なら、
    /// ファイルのキーにはせず文字だけを覚える (`8A` のようにアプリが書かない表記なら、同じキーでも入れる)。
    #[test]
    fn a_key_the_app_wrote_is_not_the_key_of_the_file() {
        // (ファイルのキー, 手動の上書き, 解析値, 直した後の (ファイルのキー, アプリが書いた文字))
        type Case = (
            &'static [&'static str],
            Option<&'static str>,
            Option<&'static str>,
            (Option<&'static str>, Option<&'static str>),
        );
        let cases: [Case; 12] = [
            (&["5A"], None, None, (Some("5A"), None)),
            (&["Cm"], None, Some("8B"), (Some("5A"), None)),
            (&["5A"], Some("9A"), Some("8B"), (Some("5A"), None)),
            // アプリが書いた値。上書きした後でまだ書けていなければ、前の解析値が残っている。
            (&["C"], None, Some("8B"), (None, Some("C"))),
            (&["Em"], Some("9A"), Some("8B"), (None, Some("Em"))),
            (&["C"], Some("9A"), Some("8B"), (None, Some("C"))),
            // 同じキーでも、アプリの表記ではない。
            (&["8A"], None, Some("8A"), (Some("8A"), None)),
            (&["Abm"], Some("1A"), None, (Some("1A"), None)),
            // 値が 2 つ。アプリは 1 つしか書かない。
            (&["C", "5A"], None, Some("8B"), (Some("8B"), None)),
            // 解釈できない値は飛ばす。1 つも解釈できない・キーが無いなら何も入れない。
            (&["8A/9A", "Cm"], None, None, (Some("5A"), None)),
            (&["8A/9A"], None, Some("8B"), (None, None)),
            (&[], Some("9A"), Some("8B"), (None, None)),
        ];
        for (tags, user, analyzed, (file_key, written)) in cases {
            let dir = TempDir::new().unwrap();
            let db = Database::open_memory().unwrap();
            let file = dir.path().join("song.wav");
            comp_wav(&file, "Song", "Guest", None);
            set_keys(&file, tags);
            let id = import_in_place(&db, &file).unwrap();
            db.conn
                .execute("UPDATE tracks SET key_camelot_user = ?1", [user])
                .unwrap();
            if let Some(key) = analyzed {
                analyze(&db, id, key);
            }
            make_legacy(&db);
            let bytes = std::fs::read(&file).unwrap();

            let s = recheck_all(&db).unwrap();
            let fixed = usize::from(file_key.is_some());
            assert_eq!((s.pending, s.fixed, s.kept), (1, fixed, 1 - fixed));
            let track = db.get_track_by_track_id(id).unwrap().unwrap();
            assert_eq!(track.key_camelot_file.as_deref(), file_key, "{tags:?}");
            let remembered = db.key_tag_written(id).unwrap();
            assert_eq!(remembered.as_deref(), written, "{tags:?}");
            assert_eq!(track.key_camelot_user.as_deref(), user);
            assert_eq!(db.pending_tags(id).unwrap(), None);
            assert!(std::fs::read(&file).unwrap() == bytes, "ファイルは変えない");
        }
    }

    /// 以前の版で取り込んだ曲を編集しても、ファイルのキーは残る。以前の版がアプリの値を書いた曲では、解析し直した値に
    /// 更新する。
    #[test]
    fn editing_a_waiting_track_keeps_the_key_of_the_file() {
        for (tag, now, after) in [("5A", text("5A"), "5A"), ("C", None, "G")] {
            let t = Legacy::with(false, &[(ItemKey::InitialKey, tag)]);
            analyze(&t.db, t.id, "8B");
            t.edit(&memo());
            assert_eq!(t.key_tags(), [tag]);
            assert_eq!(t.track().key_camelot_file, now);
            analyze(&t.db, t.id, "9B");
            t.edit(&memo());
            assert_eq!(t.key_tags(), [after]);
        }
    }

    /// 待っている曲の上書きを取り消しても、ファイルに残っている上書きの値をファイルのキーと間違えず、解析値に戻す。
    #[test]
    fn undoing_an_override_of_a_waiting_track_does_not_make_it_the_file_key() {
        let (t, recorded) = Legacy::with_override();
        t.undo(recorded.id);
        assert_eq!(t.track().key_camelot_user, None);
        assert_eq!(t.keys(), (None, text("C")));
        assert_eq!(t.key_tags(), ["C"]);
    }

    /// ファイルを読めないあいだに上書きを取り消したり変えたりしても、あとで読んだときに、前の上書きをファイルのキーと
    /// 間違えない。次の編集で、いまの値がファイルに入る。
    #[test]
    fn an_override_changed_while_the_file_is_away_is_still_recognized() {
        type Change = fn(&Legacy, &Recorded);
        let undo: Change = |t, recorded| t.undo(recorded.id);
        let clear: Change = |t, _| {
            t.edit(&key(""));
        };
        let replace: Change = |t, _| {
            t.edit(&key("10A"));
            t.edit(&key("11A"));
        };
        for (change, expected) in [(undo, "C"), (clear, "C"), (replace, "F#m")] {
            let (t, recorded) = Legacy::with_override();
            t.unplug();
            change(&t, &recorded);
            assert!(t.pending());
            t.plug();
            assert_eq!(recheck_all(&t.db).unwrap().unreadable, 0);
            assert_eq!(t.keys(), (None, text("Em")));
            t.edit(&memo());
            assert_eq!(t.key_tags(), [expected]);
        }
    }

    /// ファイルを読めないあいだに上書きした曲にも、読めるようになったらファイルのキーが入る。上書きを解除すると、その
    /// キーに戻る。
    #[test]
    fn the_key_of_a_file_that_was_away_is_read_later() {
        let t = Legacy::with(false, &[(ItemKey::InitialKey, "5A")]);
        t.unplug();
        t.edit(&key("9A"));
        assert_eq!(recheck_all(&t.db).unwrap().unreadable, 1);
        assert_eq!(t.track().key_camelot_file, None);
        t.plug();
        assert_eq!(recheck_all(&t.db).unwrap().fixed, 1);
        assert_eq!(t.keys(), (text("5A"), None));
        assert_eq!(t.key_tags(), ["5A"], "読み直しはファイルを変えない");
        t.edit(&memo());
        assert_eq!(t.key_tags(), ["Em"]);
        t.edit(&key(""));
        assert_eq!(t.key_tags(), ["Cm"]);
    }

    /// iTunes XML から新しく足した曲だけが待ちに入り、読み直しでファイルのキーが入る。場所の無い曲と、ライブラリに
    /// もうある曲の取り込み直しでは入らない。
    #[test]
    fn tracks_added_from_xml_get_the_key_of_their_file() {
        let dir = TempDir::new().unwrap();
        let db = Database::open_memory().unwrap();
        let import = |names: &[&str], modified: &str| {
            let tracks: String = names
                .iter()
                .zip(1..)
                .map(|(name, id)| {
                    let location = match *name {
                        "nowhere" => String::new(),
                        name => {
                            let file = dir.path().join(format!("{name}.wav"));
                            crate::itunes_xml::writer::path_to_file_url(&file.to_string_lossy())
                        }
                    };
                    format!(
                        "<key>{id}</key><dict>
                         <key>Track ID</key><integer>{id}</integer>
                         <key>Persistent ID</key><string>{name}</string>
                         <key>Name</key><string>{name}</string>
                         <key>Date Modified</key><date>{modified}</date>
                         <key>Location</key><string>{location}</string></dict>"
                    )
                })
                .collect();
            let xml = dir.path().join("library.xml");
            std::fs::write(
                &xml,
                format!(
                    r#"<plist version="1.0"><dict><key>Tracks</key><dict>{tracks}</dict>
                       <key>Playlists</key><array></array></dict></plist>"#
                ),
            )
            .unwrap();
            crate::itunes_xml::parser::import_library(&xml.to_string_lossy(), &db).unwrap();
        };
        let track = |name: &str| {
            db.get_tracks_by_persistent_ids(&[name.to_string()])
                .unwrap()
                .remove(0)
        };
        let waiting = || -> Vec<String> {
            let ids = db.tag_recheck_track_ids().unwrap();
            let tracks = db.get_tracks_by_ids(&ids).unwrap();
            tracks.into_iter().map(|t| t.name.unwrap()).collect()
        };
        for (name, keys) in [("keyed", &["5A"][..]), ("plain", &[]), ("later", &["Em"])] {
            let file = dir.path().join(format!("{name}.wav"));
            comp_wav(&file, name, "Guest", None);
            set_keys(&file, keys);
        }

        import(&["keyed", "plain", "nowhere"], "2026-01-01T00:00:00Z");
        assert_eq!(waiting(), ["keyed", "plain"]);
        assert_eq!(track("keyed").key_camelot_file, None);
        let s = recheck_all(&db).unwrap();
        assert_eq!((s.pending, s.fixed, s.kept), (2, 1, 1));
        assert_eq!(track("keyed").key_camelot_file, text("5A"));
        assert_eq!(track("plain").key_camelot_file, None);

        import(&["keyed", "plain", "later"], "2026-02-01T00:00:00Z");
        assert_eq!(waiting(), ["later"]);
        assert_eq!(recheck_all(&db).unwrap().fixed, 1);
        assert_eq!(track("later").key_camelot_file, text("9A"));
        assert_eq!(track("keyed").key_camelot_file, text("5A"));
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
        let waiting = t.db.pending_tags(t.id).unwrap().unwrap();
        assert!(waiting.key.is_some());
        assert_eq!((waiting.album_artist, waiting.compilation), (None, false));
        t.plug();
        let s = recheck_all(&t.db).unwrap();
        assert_eq!((s.pending, s.fixed, s.kept), (1, 0, 1));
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

    /// ファイルのキーを確かめるのに失敗した曲では、手動の上書きも書かない (もとからあったキーが分からなくなる)。次に
    /// 確かめられたときの編集で書く。
    #[test]
    fn a_failed_check_leaves_the_key_of_the_file() {
        let t = Legacy::with(false, &[(ItemKey::InitialKey, "5A")]);
        t.fail_checks();
        t.edit(&key("9A"));
        assert_eq!(t.key_tags(), ["5A"]);
        let new = t.new_file(VA);
        set_keys(&new, &["10A"]);
        let placed = t.replace_with(&new);
        assert_eq!(values(&placed, ItemKey::InitialKey), ["10A"]);
        assert_eq!(t.keys(), (None, None));

        t.db.conn.execute_batch("DROP TRIGGER boom;").unwrap();
        t.edit(&memo());
        assert_eq!(values(&placed, ItemKey::InitialKey), ["Em"]);
        assert_eq!(t.keys(), (text("10A"), text("Em")));
    }

    /// いまのファイルを読めない曲の置き換えでは、新しいファイルのキーが解析値をアプリが書くときの文字と同じでも、
    /// もとからあったキーとして DB に入れる。
    #[test]
    fn replacing_an_unreadable_file_takes_the_key_of_the_new_one() {
        let t = Legacy::new(false);
        analyze(&t.db, t.id, "8B");
        t.unplug();
        let new = t.new_file(VA);
        set_keys(&new, &["C"]);
        t.replace_with(&new);
        assert_eq!(t.keys(), (text("8B"), None));
        t.edit(&memo());
        assert_eq!(values(&new, ItemKey::InitialKey), ["C"]);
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
            recheck_and_notify(&ctx);
            assert!(events.try_recv().is_err());
            std::fs::rename(&away, &f).unwrap();

            recheck_and_notify(&ctx);
            let ev = events.try_recv().unwrap();
            assert_eq!(ev.event, "library-changed");
            assert_eq!(ev.data, serde_json::json!({ "playlistId": null }));
            let db = Database::open(&ctx.app_data_dir).unwrap();
            let t = db.get_track_by_track_id(id).unwrap().unwrap();
            assert_eq!(t.album_artist.as_deref(), Some(VA));

            recheck_and_notify(&ctx);
            assert!(events.try_recv().is_err(), "2 回目は待っている曲が無い");
        }
    }
}

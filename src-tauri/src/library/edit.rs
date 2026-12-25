//! 曲メタデータの編集 (GUI の `update_track` と `PATCH /api/tracks[/:id]` の共通手順)。

use std::fmt;

use crate::db::tracks::{CheckedTrackEdit, InvalidTrackEdit};
use crate::db::Database;
use crate::library::tag_recheck;
use crate::models::{Track, TrackEdit};
use crate::organizer;

/// [`apply_track_edit`] の失敗。
#[derive(Debug)]
pub enum EditError {
    /// 入力の誤り (不正な Camelot キー、0..=100 の外の rating)。何も書き換えていない。API は 400。
    Invalid(InvalidTrackEdit),
    /// DB の読み書きに失敗した。
    Db(rusqlite::Error),
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EditError::Invalid(e) => write!(f, "{e}"),
            EditError::Db(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for EditError {}

impl From<InvalidTrackEdit> for EditError {
    fn from(e: InvalidTrackEdit) -> Self {
        EditError::Invalid(e)
    }
}

impl From<rusqlite::Error> for EditError {
    fn from(e: rusqlite::Error) -> Self {
        EditError::Db(e)
    }
}

/// [`apply_track_edit`] の結果。
#[derive(Debug)]
pub struct TrackEditOutcome {
    /// 編集の直前の Track (手順 1 のあと、手順 2 の前に読んだもの)。操作履歴の「変更前」に使う。
    pub before: Track,
    /// 更新後 (整理による移動後) の Track。
    pub track: Track,
    /// タグの書き込みを試みて失敗したか (ファイルが無い場合は試みないので false)。
    pub file_write_failed: bool,
    /// 整理 (フォルダ移動 + リネーム) を試みて失敗したか。
    pub relocate_failed: bool,
}

/// 1 曲に編集を適用する。
///
/// 0. 入力を検証する。不正な Camelot キー・0..=100 の外の rating は、何も書かずに
///    [`EditError::Invalid`]。
/// 1. 以前の版が取り込みで読み落とした値があるかもしれない曲は、ファイルのタグと照らし合わせて DB を直しておく
///    ([`tag_recheck::settle`]。手順 3 で、読み落とした値でファイルを上書きしないため)。
/// 2. DB を更新する (ここまでは必ず確定させる。Key と本体の UPDATE は 1 トランザクション)。
/// 3. **更新後の DB の値** を最終値として実ファイルのタグへ書き戻す (他アプリにも見えるように。
///    整理先フォルダの設定とは無関係に常に行う: #163)。最終値の導出はここ 1 か所。
/// 4. 整理先ルートが設定されていれば、同じ最終値でフォルダ移動 + リネームし DB の location を追従させる。
///
/// タグ書き戻し・移動の失敗は編集の失敗にせず、[`TrackEditOutcome`] のフラグで知らせる。
/// 対象が存在しない場合は `Ok(None)`。
// 本体は操作履歴つきの経路から呼ぶ。テストと既存の手順の入口として残す。
#[cfg_attr(not(test), allow(dead_code))]
pub fn apply_track_edit(
    db: &Database,
    track_id: i64,
    edit: &TrackEdit,
) -> Result<Option<TrackEditOutcome>, EditError> {
    apply_checked_edit(db, track_id, &check_edit(edit)?)
}

/// 編集内容を検証・正規化する (手順 0)。複数曲に同じ編集を当てるときは、これを **1 回だけ**
/// 先に呼んでから [`apply_checked_edit`] を曲ごとに呼ぶ。対象が 0 曲でも入力の誤りを返せ、
/// 途中の曲まで書いてから失敗することもない。
pub fn check_edit(edit: &TrackEdit) -> Result<CheckedTrackEdit, EditError> {
    Ok(CheckedTrackEdit::new(edit)?)
}

/// 検証済みの編集を 1 曲に適用する ([`apply_track_edit`] の手順 1 以降)。
pub fn apply_checked_edit(
    db: &Database,
    track_id: i64,
    edit: &CheckedTrackEdit,
) -> Result<Option<TrackEditOutcome>, EditError> {
    tag_recheck::settle(db, track_id);
    let Some(before) = db.get_track_by_track_id(track_id)? else {
        return Ok(None);
    };
    db.update_track(track_id, edit)?;
    // 更新後の Track を取得。
    let Some(mut track) = db.get_tracks_by_ids(&[track_id])?.into_iter().next() else {
        return Ok(None);
    };

    let file_write_failed = write_back_tags(db, &track, Touched::of_edit(edit.as_edit()));

    // 整理 (フォルダ分け + iTunes 準拠リネーム) と DB location の追従。
    // 整理先未設定 / 無効なら移動しない。移動後の DB 更新失敗だけは Err。
    let relocated = {
        let meta = organizer::TrackMeta {
            title: track.name.as_deref(),
            artist: track.artist.as_deref(),
            album_artist: track.album_artist.as_deref(),
            album: track.album.as_deref(),
            compilation: track.compilation,
            track_number: track.track_number,
            disc_number: track.disc_number,
            disc_count: track.disc_count,
        };
        organizer::relocate_after_edit(db, track_id, track.location_path.as_deref(), &meta)?
    };
    let relocate_failed = relocated == organizer::RelocateOutcome::Failed;
    // 移動した場合は返す Track の locationPath / locationRaw を DB に書いた新パスへ揃える。
    if let organizer::RelocateOutcome::Moved { path, url } = relocated {
        track.location_path = Some(path);
        track.location_raw = Some(url);
    }
    Ok(Some(TrackEditOutcome {
        before,
        track,
        file_write_failed,
        relocate_failed,
    }))
}

/// この操作で書き換えた項目。DB の値が空のとき、ファイルのタグからも消してよいかを決める。
///
/// - 並べ替え用の読み (#156) は、DB が空 (NULL) でもファイルのタグには残っていることがある (この版より前に
///   取り込んだ曲はタグの読みを DB に持っていない)。
/// - キーは、まだ解析していない曲にも、前の解析値が書いてあることがある (ファイルを置き換えると解析結果は消える)。
///
/// そこで書き戻しでは、DB が空の項目を **触らない** のが既定で、その操作で値を消したとき (ここが true) だけ
/// タグからも消す。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Touched {
    pub sort_name: bool,
    pub sort_artist: bool,
    pub sort_album: bool,
    pub sort_album_artist: bool,
    /// キーの手動の上書き。
    pub key: bool,
}

impl Touched {
    pub(crate) fn of_edit(edit: &TrackEdit) -> Self {
        Self {
            sort_name: edit.sort_name.is_some(),
            sort_artist: edit.sort_artist.is_some(),
            sort_album: edit.sort_album.is_some(),
            sort_album_artist: edit.sort_album_artist.is_some(),
            key: edit.key_camelot_user.is_some(),
        }
    }

    /// Track の camelCase 名の項目の並びから (操作履歴の Undo 用)。
    pub(crate) fn of_fields<'a>(fields: impl IntoIterator<Item = &'a str>) -> Self {
        let mut t = Self::default();
        for f in fields {
            match f {
                "sortName" => t.sort_name = true,
                "sortArtist" => t.sort_artist = true,
                "sortAlbum" => t.sort_album = true,
                "sortAlbumArtist" => t.sort_album_artist = true,
                "keyCamelotUser" => t.key = true,
                _ => {}
            }
        }
        t
    }
}

/// 手順 3: **いまの DB の値** を最終値として実ファイルのタグへ書き戻す (全項目。ファイルの値が既に同じ項目には
/// 触らない: [`organizer::write_tags`])。書けたらファイルサイズを DB に揃える (#291)。書き込みを試みて失敗したら true
/// (ファイルが無い曲は試みないので false)。整理 (移動) はしない。
/// 操作履歴の Undo も、DB を戻したあとにこれでタグだけを書き戻す (#126)。
/// `track` は [`tag_recheck::settle`] の後に読んだものを渡す。
/// 並べ替え用の読みとキーは、DB が空なら `touched` の項目だけタグからも消す ([`Touched`])。
pub(crate) fn write_back_tags(db: &Database, track: &Track, touched: Touched) -> bool {
    // 読み: DB の値があれば書く。空なら、この操作で消したときだけタグから除く (空文字 = 除去)。
    let sort = |v: &Option<String>, touched: bool| -> Option<String> {
        match v.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(s) => Some(s.to_string()),
            None => touched.then(String::new),
        }
    };
    let sort_name = sort(&track.sort_name, touched.sort_name);
    let sort_artist = sort(&track.sort_artist, touched.sort_artist);
    let sort_album = sort(&track.sort_album, touched.sort_album);
    let sort_album_artist = sort(&track.sort_album_artist, touched.sort_album_artist);
    // BPM / Key もファイルタグへ書く (#164)。BPM はトラック自身の値 (ユーザーが編集した
    // 可能性がある) を優先し、未設定なら解析結果へフォールバックする。Key は実効キー (手動上書き ??
    // ファイルのキー ?? 解析値, #172)。ファイルにあるキーを書き換えてよいかは `KeyWrite` の規則で決まる。
    let analysis = db.get_analysis(track.track_id).ok().flatten();
    let bpm = track
        .bpm
        .filter(|n| *n > 0)
        .map(|n| n as f64)
        .or_else(|| analysis.as_ref().and_then(|a| a.bpm));
    let checked = tag_recheck::values_for_tags(db, track);
    let key = organizer::effective_initial_key(track.own_key(), analysis.as_ref());
    let key = (checked.key && (key.is_some() || touched.key)).then(|| organizer::KeyWrite {
        value: key,
        forced: track.key_camelot_user.is_some(),
        written: db.key_tag_written(track.track_id).ok().flatten(),
    });

    let w = organizer::TagWrite {
        title: track.name.as_deref(),
        artist: track.artist.as_deref(),
        album_artist: checked.album_artist,
        composer: track.composer.as_deref(),
        album: track.album.as_deref(),
        genre: checked.genre,
        comments: track.comments.as_deref(),
        year: track.year,
        track_number: track.track_number,
        track_count: track.track_count,
        disc_number: track.disc_number,
        disc_count: track.disc_count,
        compilation: checked.compilation,
        bpm,
        key,
        sort_name: sort_name.as_deref(),
        sort_artist: sort_artist.as_deref(),
        sort_album: sort_album.as_deref(),
        sort_album_artist: sort_album_artist.as_deref(),
    };
    let Ok(key) = organizer::write_tags_to_location(track.location_path.as_deref(), &w) else {
        return true;
    };
    if let organizer::KeyTag::Rewritten(text) = key {
        // 残せなくても、書いたキーが次からほかのアプリの値とみなされ、書き換えられずに残るだけ。
        let _ = db.set_key_tag_written(track.track_id, text.as_deref());
    }
    if let Some(loc) = track.location_path.as_deref() {
        let _ = db.record_file_size_after_write(track.track_id, loc);
    }
    false
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    use std::path::PathBuf;

    use lofty::tag::ItemKey;

    use crate::importer::import_in_place;
    use crate::metadata::tags::tests::{sample_files, set_keys, values};

    /// 曲を解析した結果のキー (Camelot) を入れる。前の結果があれば置き換える (解析し直し)。
    pub(crate) fn analyze(db: &Database, track_id: i64, key: &str) {
        let name = crate::analyzer::similarity::camelot_to_key_name(key).unwrap();
        db.conn
            .execute(
                "INSERT OR REPLACE INTO track_analysis
                     (persistent_id, track_id, version, key_camelot, key_name)
                 SELECT persistent_id, track_id, 2, ?2, ?3 FROM tracks WHERE track_id = ?1",
                rusqlite::params![track_id, key, name],
            )
            .unwrap();
    }

    /// 取り込んだ 1 曲。
    struct Song {
        db: Database,
        id: i64,
        file: PathBuf,
    }

    impl Song {
        /// キーのタグが `keys` の WAV (ID3v2) と FLAC (Vorbis コメント) を取り込む。
        fn import_with_keys(dir: &tempfile::TempDir, keys: &[&str]) -> [Song; 2] {
            let files = sample_files(dir.path());
            [&files[0], &files[2]].map(|file| {
                set_keys(file, keys);
                let db = Database::open_memory().unwrap();
                let id = import_in_place(&db, file).unwrap();
                let file = file.clone();
                Song { db, id, file }
            })
        }

        fn edit(&self, edit: TrackEdit) {
            let out = apply_track_edit(&self.db, self.id, &edit).unwrap().unwrap();
            assert!(!out.file_write_failed);
        }

        /// キーに関係のない編集。
        fn edit_comment(&self) {
            let track = self.db.get_track_by_track_id(self.id).unwrap().unwrap();
            let comments = track.comments.unwrap_or_default() + "memo ";
            self.edit(TrackEdit {
                comments: Some(comments.clone()),
                ..Default::default()
            });
            let written = values(&self.file, ItemKey::Comment);
            assert_eq!(written, [comments], "編集は書けている");
        }

        /// 手動でキーを上書きする (None なら解除)。
        fn set_key(&self, key: Option<&str>) {
            self.edit(TrackEdit {
                key_camelot_user: Some(key.map(str::to_string)),
                ..Default::default()
            });
        }

        /// ファイルのキーのタグ。
        fn key_tags(&self) -> Vec<String> {
            values(&self.file, ItemKey::InitialKey)
        }

        /// DB にあるファイルのキー。
        fn file_key(&self) -> Option<String> {
            let track = self.db.get_track_by_track_id(self.id).unwrap().unwrap();
            track.key_camelot_file
        }
    }

    /// キーのあるファイルを取り込んだ曲は、解析した後で別の項目を編集しても、ファイルのキーが書いてあるまま残る。
    /// 手動の上書きは書き、解除するとファイルのキーに戻す。取り込んだ後でほかのアプリが変えたキーも残す。
    #[test]
    fn the_key_of_the_file_survives_edits_and_comes_back_after_an_override() {
        let dir = tempfile::tempdir().unwrap();
        for song in Song::import_with_keys(&dir, &["5A"]) {
            assert_eq!(song.file_key().as_deref(), Some("5A"));
            song.edit_comment();
            analyze(&song.db, song.id, "8B");
            song.edit_comment();
            assert_eq!(song.key_tags(), ["5A"]);

            song.set_key(Some("9A"));
            assert_eq!(song.key_tags(), ["Em"]);
            song.edit_comment();
            assert_eq!(song.key_tags(), ["Em"]);
            song.set_key(None);
            assert_eq!(song.key_tags(), ["Cm"]);
            song.edit_comment();
            assert_eq!(song.key_tags(), ["Cm"]);
            assert_eq!(song.file_key().as_deref(), Some("5A"));

            set_keys(&song.file, &["10A"]);
            song.edit_comment();
            assert_eq!(song.key_tags(), ["10A"]);
        }
    }

    /// キーの無いファイルには解析値を書き、解析し直してキーが変われば次の編集で更新する。書いた後でほかのアプリが
    /// 変えた値は残す。
    #[test]
    fn an_analyzed_key_fills_a_file_without_one_until_another_app_changes_it() {
        let dir = tempfile::tempdir().unwrap();
        for song in Song::import_with_keys(&dir, &[]) {
            assert_eq!(song.file_key(), None);
            song.edit_comment();
            assert!(song.key_tags().is_empty());
            for (key, text) in [("8B", "C"), ("9B", "G")] {
                analyze(&song.db, song.id, key);
                song.edit_comment();
                assert_eq!(song.key_tags(), [text]);
            }

            set_keys(&song.file, &["5A"]);
            analyze(&song.db, song.id, "10B");
            song.edit_comment();
            assert_eq!(song.key_tags(), ["5A"]);
        }
    }

    /// 解釈できないキーは DB に入れず、ファイルに残す。
    #[test]
    fn a_key_that_cannot_be_read_stays_in_the_file() {
        let dir = tempfile::tempdir().unwrap();
        for song in Song::import_with_keys(&dir, &["8A/9A"]) {
            assert_eq!(song.file_key(), None);
            analyze(&song.db, song.id, "8B");
            song.edit_comment();
            assert_eq!(song.key_tags(), ["8A/9A"]);
        }
    }

    /// 上書きを解除したとき、ファイルのキーも解析値も無ければ、アプリが書いたキーを消す。
    #[test]
    fn a_cleared_override_leaves_no_key_behind() {
        let dir = tempfile::tempdir().unwrap();
        for song in Song::import_with_keys(&dir, &[]) {
            song.set_key(Some("9A"));
            assert_eq!(song.key_tags(), ["Em"]);
            song.set_key(None);
            assert!(song.key_tags().is_empty());
        }
    }

    /// 解析結果が消えただけの曲 (ファイルを置き換えた後など) では、前に書いた解析値を消さない。解析し直せば更新する。
    #[test]
    fn a_written_key_outlives_its_analysis() {
        let dir = tempfile::tempdir().unwrap();
        for song in Song::import_with_keys(&dir, &[]) {
            analyze(&song.db, song.id, "8B");
            song.edit_comment();
            song.db
                .conn
                .execute("DELETE FROM track_analysis", [])
                .unwrap();
            song.edit_comment();
            assert_eq!(song.key_tags(), ["C"]);
            analyze(&song.db, song.id, "9B");
            song.edit_comment();
            assert_eq!(song.key_tags(), ["G"]);
        }
    }

    fn db_with_track(track_id: i64) -> Database {
        let db = Database::open_memory().unwrap();
        db.conn
            .execute(
                "INSERT INTO tracks (track_id, persistent_id, name, artist, album, bpm, file_exists)
                 VALUES (?1, 'AAAAAAAAAAAAAAAA', 'Old', 'Artist', 'Album', 120, 1)",
                [track_id],
            )
            .unwrap();
        db
    }

    /// 存在しない曲は None (GUI は成功扱い、API は 404 に写す)。
    #[test]
    fn missing_track_is_none() {
        let db = Database::open_memory().unwrap();
        let edit = TrackEdit {
            name: Some("X".into()),
            ..Default::default()
        };
        assert!(apply_track_edit(&db, 42, &edit).unwrap().is_none());
    }

    /// 返る Track は「edit の値、来なかった項目は旧値」= 更新後の DB の値。
    /// ファイルが無い曲は書き戻しも整理も試みないので、どちらの失敗フラグも立たない。
    #[test]
    fn outcome_track_is_post_update_row() {
        let db = db_with_track(1);
        let edit = TrackEdit {
            name: Some("New".into()),
            year: Some(Some(1999)),
            bpm: Some(None),
            key_camelot_user: Some(Some("8a".into())),
            ..Default::default()
        };
        let out = apply_track_edit(&db, 1, &edit).unwrap().unwrap();
        assert_eq!(out.track.name.as_deref(), Some("New"));
        assert_eq!(out.track.artist.as_deref(), Some("Artist"));
        assert_eq!(out.track.year, Some(1999));
        assert_eq!(out.track.bpm, None);
        // Key の上書きは DB 側で正規化された値を読み直す。
        assert_eq!(out.track.key_camelot_user.as_deref(), Some("8A"));
        assert!(!out.file_write_failed);
        assert!(!out.relocate_failed);
    }

    /// 不正な Camelot キーは Invalid(Key)。同じ edit の他の項目も含め、何も書き換えない。
    #[test]
    fn invalid_key_is_rejected_without_writing() {
        let db = db_with_track(1);
        let edit = TrackEdit {
            name: Some("New".into()),
            key_camelot_user: Some(Some("13Z".into())),
            ..Default::default()
        };
        let err = apply_track_edit(&db, 1, &edit).unwrap_err();
        assert!(
            matches!(err, EditError::Invalid(InvalidTrackEdit::Key(_))),
            "{err:?}"
        );
        assert_eq!(err.to_string(), "invalid Camelot key: 13Z");
        let track = db.get_track_by_track_id(1).unwrap().unwrap();
        assert_eq!(track.name.as_deref(), Some("Old"));
        assert_eq!(track.key_camelot_user, None);
        // 存在しない曲でも入力の誤りが先 (404 ではなく 400 相当)。
        assert!(matches!(
            apply_track_edit(&db, 99, &edit),
            Err(EditError::Invalid(InvalidTrackEdit::Key(_)))
        ));
    }

    /// 範囲外の rating は Invalid(Rating)。同じ edit の他の項目も含め、何も書き換えない。
    #[test]
    fn out_of_range_rating_is_rejected_without_writing() {
        let db = db_with_track(1);
        for bad in [-1, 101] {
            let edit = TrackEdit {
                name: Some("New".into()),
                rating: Some(bad),
                ..Default::default()
            };
            let err = apply_track_edit(&db, 1, &edit).unwrap_err();
            assert!(
                matches!(err, EditError::Invalid(InvalidTrackEdit::Rating(v)) if v == bad),
                "{err:?}"
            );
            assert_eq!(
                err.to_string(),
                format!("rating must be between 0 and 100: {bad}")
            );
        }
        let track = db.get_track_by_track_id(1).unwrap().unwrap();
        assert_eq!(track.name.as_deref(), Some("Old"));
        assert_eq!(track.rating, None);
    }

    /// 空白のみ / null は上書き解除。
    #[test]
    fn blank_key_clears_override() {
        let db = db_with_track(1);
        let set = TrackEdit {
            key_camelot_user: Some(Some("08b".into())),
            ..Default::default()
        };
        let out = apply_track_edit(&db, 1, &set).unwrap().unwrap();
        assert_eq!(out.track.key_camelot_user.as_deref(), Some("8B"));
        for clear in [Some("  ".to_string()), None] {
            apply_track_edit(&db, 1, &set).unwrap();
            let edit = TrackEdit {
                key_camelot_user: Some(clear),
                ..Default::default()
            };
            let out = apply_track_edit(&db, 1, &edit).unwrap().unwrap();
            assert_eq!(out.track.key_camelot_user, None);
        }
    }
}

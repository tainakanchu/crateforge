//! M3U とライブラリの突き合わせ (取り込み) と、プレイリストの M3U8 書き出し。
//!
//! 取り込み ([`resolve_entries`]) の各項目の扱い:
//! 1. ライブラリにある曲 (パスが一致) → その曲を使う。パスの比較は「このアプリで開く」と同じ
//!    ([`crate::open_with::path_key`]: Windows / macOS は大文字小文字を区別しない、macOS は NFC / NFD の違いを吸収、
//!    Windows は `/` と `\` を同一視)。シンボリックリンク先のパスや、ハードリンク (同じ実体) も同じ曲とみなす
//!    (フォルダ取り込みと同じ [`crate::importer::ExistingFiles`])。
//! 2. ライブラリに無いが実在する音声ファイル → 「ファイルを追加」と同じ処理でライブラリへ取り込む
//!    (整理先フォルダが設定されていればそこへコピーしてから登録)。
//! 3. 実在しない → 取り込まず「見つからない曲」として報告する。iTunes XML の取り込みは曲のメタデータを
//!    持っているのでリンク切れの曲として登録するが、M3U はパス (と表示名) しか無いので登録しない。
//! 4. 対応していない形式・読めないファイル → 取り込まず「取り込めなかった曲」として報告する。

use std::collections::HashMap;
use std::path::Path;

use serde::Serialize;

use super::parser::ParsedM3u;
use super::writer::{write_m3u8, PathMode, WriteEntry};
use super::PathFlavor;
use crate::db::Database;
use crate::importer::{self, ExistingFiles};
use crate::open_with::{candidate_keys, path_key, PathStyle};

/// 取り込めなかった項目。
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FailedEntry {
    pub path: String,
    pub reason: String,
}

/// 項目をライブラリの曲に解決した結果。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Resolved {
    /// プレイリストに入れる曲 (ファイルの順。同じ曲が複数回あればその回数ぶん)。
    pub track_ids: Vec<i64>,
    /// ライブラリにあった項目の数。
    pub matched: usize,
    /// 新たにライブラリへ取り込んだ項目の数。
    pub imported: usize,
    /// 実在しない項目のパス。
    pub missing: Vec<String>,
    /// 取り込めなかった項目。
    pub failed: Vec<FailedEntry>,
}

/// 比較キー → track_id。同じファイルを指す行が複数あれば最小の ID を使う。
fn library_index(db: &Database, style: PathStyle) -> Result<HashMap<String, i64>, String> {
    let rows = db.track_location_paths().map_err(|e| e.to_string())?;
    let mut index = HashMap::with_capacity(rows.len());
    for (track_id, path) in rows {
        index.entry(path_key(&path, style)).or_insert(track_id);
    }
    Ok(index)
}

/// 読み取った項目をライブラリの曲に解決する (必要なら取り込む)。プレイリストは作らない。
pub fn resolve_entries(db: &Database, parsed: &ParsedM3u) -> Result<Resolved, String> {
    let style = PathStyle::current();
    let mut index = library_index(db, style)?;
    // ハードリンク等の判定用。パスで一致しない項目が出たときだけ読み込む。
    let mut existing: Option<ExistingFiles> = None;
    let mut out = Resolved::default();

    for entry in &parsed.entries {
        let path = Path::new(&entry.path);
        if let Some(id) = candidate_keys(path, style)
            .iter()
            .find_map(|k| index.get(k).copied())
        {
            out.matched += 1;
            out.track_ids.push(id);
            continue;
        }
        if !path.is_file() {
            out.missing.push(entry.path.clone());
            continue;
        }
        let ex = existing.get_or_insert_with(|| ExistingFiles::load(db));
        if let Some(id) = ex
            .registered_same_file(path)
            .and_then(|reg| index.get(&path_key(&reg, style)).copied())
        {
            out.matched += 1;
            out.track_ids.push(id);
            continue;
        }
        if !importer::is_audio_file(path) {
            out.failed.push(FailedEntry {
                path: entry.path.clone(),
                reason: "対応していない形式です".to_string(),
            });
            continue;
        }
        match importer::import_file(db, path) {
            Ok(id) => {
                out.imported += 1;
                out.track_ids.push(id);
                // 同じファイルが後ろにもう一度出てきたら、取り込んだ曲を使う。
                index.insert(path_key(&entry.path, style), id);
                ex.insert(&entry.path);
            }
            Err(e) => {
                crate::elog!("m3u import: failed {} ({})", entry.path, e);
                out.failed.push(FailedEntry {
                    path: entry.path.clone(),
                    reason: e,
                });
            }
        }
    }
    Ok(out)
}

/// 書き出しの結果。
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ExportReport {
    pub output_path: String,
    /// 書き出した曲の数。
    pub track_count: usize,
    /// ファイルの場所が記録されておらず書き出せなかった曲の数。
    pub skipped: usize,
    /// 書き出したが、ファイルが見つからない (リンク切れの) 曲の数。
    pub missing_files: usize,
    /// 相対パスにできず絶対パスで書いた曲の数 (相対パスを選んだときだけ)。
    pub absolute_fallbacks: usize,
}

/// プレイリスト (スマートはいまの評価結果) を M3U8 で書き出す。フォルダは書き出せない。
pub fn export_playlist(
    db: &Database,
    playlist_id: i64,
    output_path: &str,
    mode: PathMode,
) -> Result<ExportReport, String> {
    let playlist = db
        .get_playlist(playlist_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "プレイリストが見つかりません".to_string())?;
    if playlist.is_folder {
        return Err(
            "フォルダは M3U8 に書き出せません。中のプレイリストを選んでください".to_string(),
        );
    }
    let ids = db
        .get_playlist_track_ids(playlist_id)
        .map_err(|e| e.to_string())?;
    let tracks = db.get_tracks_by_ids(&ids).map_err(|e| e.to_string())?;

    let mut skipped = 0;
    let mut missing_files = 0;
    let mut entries: Vec<WriteEntry<'_>> = Vec::with_capacity(tracks.len());
    for t in &tracks {
        let Some(path) = t.location_path.as_deref().filter(|p| !p.is_empty()) else {
            skipped += 1;
            continue;
        };
        if !t.file_exists {
            missing_files += 1;
        }
        entries.push(WriteEntry {
            path,
            duration_ms: t.total_time_ms,
            artist: t.artist.as_deref(),
            title: t.name.as_deref(),
        });
    }

    let out = std::path::absolute(output_path).map_err(|e| e.to_string())?;
    let out_dir = out
        .parent()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let written = write_m3u8(
        Some(&playlist.name),
        &entries,
        &out_dir,
        mode,
        PathFlavor::current(),
    );
    std::fs::write(&out, written.text.as_bytes())
        .map_err(|e| format!("書き出せませんでした: {} ({e})", out.display()))?;

    Ok(ExportReport {
        output_path: out.to_string_lossy().into_owned(),
        track_count: entries.len(),
        skipped,
        missing_files,
        absolute_fallbacks: written.absolute_fallbacks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library_match::replace::tests::write_wav;
    use crate::m3u::parser::parse_file;

    fn s(p: &Path) -> String {
        p.to_string_lossy().into_owned()
    }

    // covers: organize.importStaysInPlaceWithoutRoot, m3u.usesLibraryTrackOrImportsFile
    // covers: m3u.unusableEntriesAreReported, m3u.repeatedEntriesAreKept
    #[test]
    fn import_matches_library_imports_new_and_reports_missing() {
        let dir = tempfile::tempdir().unwrap();
        let known = dir.path().join("known.wav");
        let fresh = dir.path().join("fresh.wav");
        let text = dir.path().join("notes.txt");
        write_wav(&known, 1);
        write_wav(&fresh, 1);
        std::fs::write(&text, "x").unwrap();

        let db = Database::open_memory().unwrap();
        let known_id = importer::import_in_place(&db, &known).unwrap();

        let list = dir.path().join("set.m3u");
        std::fs::write(
            &list,
            "#EXTM3U\n#EXTINF:1,A - Known\nknown.wav\nfresh.wav\nmissing.wav\nnotes.txt\n\
             http://example.com/stream\nfresh.wav\nknown.wav\n",
        )
        .unwrap();
        let parsed = parse_file(&list).unwrap();
        assert_eq!(parsed.skipped_urls.len(), 1);

        let r = resolve_entries(&db, &parsed).unwrap();
        assert_eq!(r.matched, 3, "known ×2 + 2 回目の fresh");
        assert_eq!(r.imported, 1);
        assert_eq!(r.missing, vec![s(&dir.path().join("missing.wav"))]);
        assert_eq!(r.failed.len(), 1);
        assert_eq!(r.failed[0].path, s(&text));
        assert_eq!(r.track_ids.len(), 4);
        assert_eq!(r.track_ids[0], known_id);
        assert_eq!(r.track_ids[3], known_id);
        assert_eq!(
            r.track_ids[1], r.track_ids[2],
            "同じファイルは 1 度だけ取り込む"
        );
        assert_ne!(r.track_ids[1], known_id);
        // 取り込んだ曲はライブラリにある。
        let t = db.get_tracks_by_ids(&[r.track_ids[1]]).unwrap();
        assert_eq!(t[0].location_path.as_deref(), Some(s(&fresh).as_str()));
    }

    // covers: m3u.linkedFileIsSameTrack
    #[cfg(unix)]
    #[test]
    fn import_finds_library_track_through_symlink_and_hardlink() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real.wav");
        write_wav(&real, 1);
        std::os::unix::fs::symlink(&real, dir.path().join("link.wav")).unwrap();
        std::fs::hard_link(&real, dir.path().join("hard.wav")).unwrap();

        let db = Database::open_memory().unwrap();
        let id = importer::import_in_place(&db, &real).unwrap();

        let list = dir.path().join("set.m3u8");
        std::fs::write(&list, "link.wav\nhard.wav\n").unwrap();
        let r = resolve_entries(&db, &parse_file(&list).unwrap()).unwrap();
        assert_eq!(r.track_ids, vec![id, id]);
        assert_eq!((r.matched, r.imported), (2, 0));
    }

    /// 仕様: 記録したサイズが古くても、名前の違うハードリンクはライブラリの曲と同じ曲として使う。
    /// いまは別の曲として取り込む。直したら should_panic を外す。
    // covers: m3u.linkedFileIsSameTrack
    #[cfg(unix)]
    #[test]
    #[should_panic(expected = "取り込み直さずに同じ曲を使う")]
    fn spec_renamed_hardlink_with_stale_recorded_size_is_same_track() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real.wav");
        write_wav(&real, 1);
        std::fs::hard_link(&real, dir.path().join("renamed.wav")).unwrap();

        let db = Database::open_memory().unwrap();
        let id = importer::import_in_place(&db, &real).unwrap();
        db.conn
            .execute("UPDATE tracks SET file_size_bytes = 1", [])
            .unwrap();

        let list = dir.path().join("set.m3u8");
        std::fs::write(&list, "renamed.wav\n").unwrap();
        let r = resolve_entries(&db, &parse_file(&list).unwrap()).unwrap();
        assert_eq!(
            (r.track_ids, r.matched, r.imported),
            (vec![id], 1, 0),
            "取り込み直さずに同じ曲を使う"
        );
    }

    // covers: m3u.exportFollowsPlaylistOrder, m3u.exportFileFormat, m3u.exportPathStyles
    #[test]
    fn export_writes_relative_m3u8_that_imports_back() {
        let dir = tempfile::tempdir().unwrap();
        let music = dir.path().join("Music");
        std::fs::create_dir_all(&music).unwrap();
        let a = music.join("a.wav");
        let b = music.join("b.wav");
        write_wav(&a, 2);
        write_wav(&b, 1);

        let db = Database::open_memory().unwrap();
        let ida = importer::import_in_place(&db, &a).unwrap();
        let idb = importer::import_in_place(&db, &b).unwrap();
        let pl = db.create_playlist("Set: 1/2", None, false).unwrap();
        db.add_tracks_to_playlist(pl.playlist_id, &[idb, ida])
            .unwrap();

        let lists = dir.path().join("Lists");
        std::fs::create_dir_all(&lists).unwrap();
        let out = lists.join("set.m3u8");
        let rep = export_playlist(&db, pl.playlist_id, &s(&out), PathMode::Relative).unwrap();
        assert_eq!(rep.track_count, 2);
        assert_eq!(
            (rep.skipped, rep.missing_files, rep.absolute_fallbacks),
            (0, 0, 0)
        );
        let text = std::fs::read_to_string(&out).unwrap();
        assert!(text.starts_with("#EXTM3U\n#PLAYLIST:Set: 1/2\n"), "{text}");
        assert!(text.contains("\n../Music/b.wav\n"), "{text}");

        let r = resolve_entries(&db, &parse_file(&out).unwrap()).unwrap();
        assert_eq!(r.track_ids, vec![idb, ida]);

        let abs = lists.join("abs.m3u8");
        export_playlist(&db, pl.playlist_id, &s(&abs), PathMode::Absolute).unwrap();
        let text = std::fs::read_to_string(&abs).unwrap();
        assert!(text.contains(&format!("\n{}\n", s(&a))), "{text}");
    }

    #[test]
    fn export_rejects_folders() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open_memory().unwrap();
        let f = db.create_playlist("Folder", None, true).unwrap();
        let out = dir.path().join("f.m3u8");
        assert!(export_playlist(&db, f.playlist_id, &s(&out), PathMode::Absolute).is_err());
        assert!(!out.exists());
    }
}

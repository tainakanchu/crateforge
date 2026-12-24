use std::fs;
use std::io::{self, BufWriter, Write};
use std::path::Path;

use crate::db::Database;
use crate::models::{ExportResult, Playlist, Track};

pub fn export_library(db: &Database, output_path: &str) -> Result<ExportResult, String> {
    // スナップショット: WAL の repeatable-read でトラック/プレイリスト読み取りを一貫させる。
    let snapshot = db.read_txn().map_err(|e| e.to_string())?;
    let tracks = db.get_all_tracks().map_err(|e| e.to_string())?;
    let playlists = db.get_playlists().map_err(|e| e.to_string())?;

    // スマートプレイリストは評価結果 (ライブのメンバー) を書き出す。参照先の評価を共有するため
    // 解決器は書き出し全体で 1 つ使い、全曲は上で読んだものを渡す (全曲を二度読まない)。
    // メンバー (track_id 列) はファイルを開く前にすべて解決しておき、スナップショットは
    // ファイル I/O の前に解放する。
    let members: Vec<Option<Vec<i64>>> = {
        let mut resolver = db
            .playlist_resolver_with_tracks(&tracks)
            .map_err(|e| e.to_string())?;
        playlists
            .iter()
            .map(|p| {
                if p.is_folder {
                    Ok(None)
                } else {
                    resolver.track_ids(p.playlist_id).map(Some)
                }
            })
            .collect::<rusqlite::Result<_>>()
            .map_err(|e| e.to_string())?
    };
    drop(snapshot);

    // アトミック書き込み: tmp に書いてから rename で置換 (クラッシュ時の破損を防ぐ)。
    // XML 全体をメモリに組み立てず、BufWriter 経由で tmp へ直接流す。
    let output_path_obj = Path::new(output_path);
    let parent = output_path_obj.parent().unwrap_or_else(|| Path::new("."));
    let pid = std::process::id();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let tmp = parent.join(format!("crateforge-{}-{}.tmp", pid, nanos));

    let write_result = (|| -> Result<(), String> {
        let file =
            fs::File::create(&tmp).map_err(|e| format!("Failed to create tmp file: {}", e))?;
        let mut w = BufWriter::with_capacity(256 * 1024, file);
        write_library(
            &mut w,
            &tracks,
            &playlists,
            &members,
            &current_iso8601(),
            &generate_persistent_id(),
        )
        .map_err(|e| format!("Failed to write tmp file: {}", e))?;
        let file = w
            .into_inner()
            .map_err(|e| format!("Failed to flush tmp file: {}", e.error()))?;
        file.sync_all()
            .map_err(|e| format!("Failed to sync tmp file: {}", e))?;
        drop(file);
        fs::rename(&tmp, output_path).map_err(|e| format!("Failed to rename tmp file: {}", e))?;
        Ok(())
    })();

    if let Err(e) = write_result {
        let _ = fs::remove_file(&tmp); // 孤児 tmp を削除して既存ファイルを温存。
        return Err(e);
    }

    Ok(ExportResult {
        output_path: output_path.to_string(),
        track_count: tracks.len(),
        playlist_count: playlists.len(),
    })
}

/// plist 全体を `w` に書く。`members` は `playlists` と同じ並びで、フォルダは `None`。
fn write_library<W: Write>(
    w: &mut W,
    tracks: &[Track],
    playlists: &[Playlist],
    members: &[Option<Vec<i64>>],
    date: &str,
    library_persistent_id: &str,
) -> io::Result<()> {
    w.write_all(br#"<?xml version="1.0" encoding="UTF-8"?>"#)?;
    w.write_all(b"\n")?;
    w.write_all(br#"<!DOCTYPE plist PUBLIC "-//Apple Computer//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">"#)?;
    w.write_all(b"\n")?;
    w.write_all(br#"<plist version="1.0">"#)?;
    w.write_all(b"\n")?;
    w.write_all(b"<dict>\n")?;

    push_kv_int(w, 1, "Major Version", 1)?;
    push_kv_int(w, 1, "Minor Version", 1)?;
    push_kv_date(w, 1, "Date", date)?;
    push_kv_str(w, 1, "Application Version", "12.13.5.5")?;
    push_kv_int(w, 1, "Features", 5)?;
    push_kv_bool(w, 1, "Show Content Ratings", true)?;
    push_kv_str(w, 1, "Library Persistent ID", library_persistent_id)?;

    push_indent(w, 1)?;
    w.write_all(b"<key>Tracks</key>\n")?;
    push_indent(w, 1)?;
    w.write_all(b"<dict>\n")?;
    for track in tracks {
        write_track(w, track, 2)?;
    }
    push_indent(w, 1)?;
    w.write_all(b"</dict>\n")?;

    push_indent(w, 1)?;
    w.write_all(b"<key>Playlists</key>\n")?;
    push_indent(w, 1)?;
    w.write_all(b"<array>\n")?;
    for (playlist, ids) in playlists.iter().zip(members) {
        write_playlist(w, playlist, ids.as_deref(), 2)?;
    }
    push_indent(w, 1)?;
    w.write_all(b"</array>\n")?;

    w.write_all(b"</dict>\n")?;
    w.write_all(b"</plist>\n")?;
    Ok(())
}

fn write_track<W: Write>(w: &mut W, t: &Track, indent: usize) -> io::Result<()> {
    push_indent(w, indent)?;
    writeln!(w, "<key>{}</key>", t.track_id)?;
    push_indent(w, indent)?;
    w.write_all(b"<dict>\n")?;

    let inner = indent + 1;
    push_kv_int(w, inner, "Track ID", t.track_id)?;
    if let Some(ref s) = t.persistent_id {
        push_kv_str(w, inner, "Persistent ID", s)?;
    }
    push_kv_opt_str(w, inner, "Name", t.name.as_deref())?;
    push_kv_opt_str(w, inner, "Artist", t.artist.as_deref())?;
    push_kv_opt_str(w, inner, "Album Artist", t.album_artist.as_deref())?;
    push_kv_opt_str(w, inner, "Composer", t.composer.as_deref())?;
    push_kv_opt_str(w, inner, "Album", t.album.as_deref())?;
    push_kv_opt_str(w, inner, "Genre", t.genre.as_deref())?;
    if let Some(ref s) = t.grouping {
        if !s.is_empty() {
            push_kv_str(w, inner, "Grouping", s)?;
        }
    }
    // 並べ替え用の読み (#156)。iTunes と同じキー名で、設定されているものだけ書く。
    for (key, value) in [
        ("Sort Name", &t.sort_name),
        ("Sort Artist", &t.sort_artist),
        ("Sort Album", &t.sort_album),
        ("Sort Album Artist", &t.sort_album_artist),
    ] {
        if let Some(s) = value.as_deref().filter(|s| !s.trim().is_empty()) {
            push_kv_str(w, inner, key, s)?;
        }
    }
    if let Some(n) = t.year {
        push_kv_int(w, inner, "Year", n)?;
    }
    if let Some(n) = t.bpm {
        push_kv_int(w, inner, "BPM", n)?;
    }
    // Key (Tonality) は **あえて書かない** (#164)。
    // iTunes XML は Apple の plist スキーマであり、キーを表す標準の要素が存在しない。
    // rekordbox の iTunes XML インポータも BPM と Comments は読むがキーは読まないため、
    // 独自の <key>Tonality</key> を足しても効果が無く、Apple 互換性だけを失う。
    // そのため Key は実ファイルのタグ (InitialKey = ID3v2 TKEY 等) 経由で渡す。
    // 変換は organizer::key_name_to_initial_key / 書き込みは organizer::write_tags を参照。
    if let Some(n) = t.disc_number {
        push_kv_int(w, inner, "Disc Number", n)?;
    }
    if let Some(n) = t.disc_count {
        push_kv_int(w, inner, "Disc Count", n)?;
    }
    if let Some(n) = t.track_number {
        push_kv_int(w, inner, "Track Number", n)?;
    }
    if let Some(n) = t.track_count {
        push_kv_int(w, inner, "Track Count", n)?;
    }
    if let Some(n) = t.rating {
        push_kv_int(w, inner, "Rating", n)?;
    }
    if let Some(n) = t.play_count {
        if n > 0 {
            push_kv_int(w, inner, "Play Count", n)?;
        }
    }
    if let Some(n) = t.skip_count {
        if n > 0 {
            push_kv_int(w, inner, "Skip Count", n)?;
        }
    }
    if let Some(n) = t.total_time_ms {
        push_kv_int(w, inner, "Total Time", n)?;
    }
    // 技術メタデータ (#171)。iTunes XML の標準キーなので rekordbox 等もそのまま読める。
    if let Some(kind) = t
        .codec
        .as_deref()
        .and_then(crate::metadata::tech::itunes_kind_for_codec)
    {
        push_kv_str(w, inner, "Kind", kind)?;
    }
    if let Some(n) = t.file_size_bytes {
        push_kv_int(w, inner, "Size", n)?;
    }
    if let Some(n) = t.bitrate_kbps {
        push_kv_int(w, inner, "Bit Rate", n)?;
    }
    if let Some(n) = t.sample_rate_hz {
        push_kv_int(w, inner, "Sample Rate", n)?;
    }
    if let Some(ref s) = t.date_added {
        push_kv_date(w, inner, "Date Added", s)?;
    }
    if let Some(ref s) = t.date_modified {
        push_kv_date(w, inner, "Date Modified", s)?;
    }
    if let Some(ref s) = t.comments {
        push_kv_str(w, inner, "Comments", s)?;
    }
    if let Some(ref s) = t.track_type {
        push_kv_str(w, inner, "Track Type", s)?;
    }
    if t.compilation {
        push_kv_bool(w, inner, "Compilation", true)?;
    }
    if t.disabled {
        push_kv_bool(w, inner, "Disabled", true)?;
    }
    if let Some(ref s) = t.location_raw {
        if !s.is_empty() {
            push_kv_str(w, inner, "Location", s)?;
        }
    } else if let Some(ref s) = t.location_path {
        if !s.is_empty() {
            push_kv_str(w, inner, "Location", &path_to_file_url(s))?;
        }
    }

    push_indent(w, indent)?;
    w.write_all(b"</dict>\n")
}

fn write_playlist<W: Write>(
    w: &mut W,
    p: &Playlist,
    track_ids: Option<&[i64]>,
    indent: usize,
) -> io::Result<()> {
    push_indent(w, indent)?;
    w.write_all(b"<dict>\n")?;

    let inner = indent + 1;
    push_kv_str(w, inner, "Name", &p.name)?;
    if let Some(ref pid) = p.persistent_id {
        push_kv_str(w, inner, "Playlist Persistent ID", pid)?;
    }
    push_kv_int(w, inner, "Playlist ID", p.playlist_id)?;
    if let Some(ref parent) = p.parent_persistent_id {
        push_kv_str(w, inner, "Parent Persistent ID", parent)?;
    }
    push_kv_bool(w, inner, "All Items", true)?;
    if p.is_folder {
        push_kv_bool(w, inner, "Folder", true)?;
    }

    // フォルダは None (Playlist Items を書かない)。
    if let Some(track_ids) = track_ids {
        push_indent(w, inner)?;
        w.write_all(b"<key>Playlist Items</key>\n")?;
        push_indent(w, inner)?;
        w.write_all(b"<array>\n")?;
        for &tid in track_ids {
            push_indent(w, inner + 1)?;
            w.write_all(b"<dict>\n")?;
            push_kv_int(w, inner + 2, "Track ID", tid)?;
            push_indent(w, inner + 1)?;
            w.write_all(b"</dict>\n")?;
        }
        push_indent(w, inner)?;
        w.write_all(b"</array>\n")?;
    }

    push_indent(w, indent)?;
    w.write_all(b"</dict>\n")
}

// === Helpers ===

fn push_indent<W: Write>(w: &mut W, level: usize) -> io::Result<()> {
    for _ in 0..level {
        w.write_all(b"\t")?;
    }
    Ok(())
}

fn push_kv_str<W: Write>(w: &mut W, indent: usize, key: &str, value: &str) -> io::Result<()> {
    push_indent(w, indent)?;
    w.write_all(b"<key>")?;
    write_escaped(w, key)?;
    w.write_all(b"</key><string>")?;
    write_escaped(w, value)?;
    w.write_all(b"</string>\n")
}

/// 文字列キーを、値が空 (None / 空白のみ) なら書かずに省く。タグの無い曲は
/// Artist / Album などを空文字で出さず、キーごと省略する (iTunes の XML と同じ扱い)。
fn push_kv_opt_str<W: Write>(
    w: &mut W,
    indent: usize,
    key: &str,
    value: Option<&str>,
) -> io::Result<()> {
    if let Some(v) = value.filter(|v| !v.trim().is_empty()) {
        push_kv_str(w, indent, key, v)?;
    }
    Ok(())
}

fn push_kv_int<W: Write>(w: &mut W, indent: usize, key: &str, value: i64) -> io::Result<()> {
    push_indent(w, indent)?;
    w.write_all(b"<key>")?;
    write_escaped(w, key)?;
    writeln!(w, "</key><integer>{}</integer>", value)
}

fn push_kv_bool<W: Write>(w: &mut W, indent: usize, key: &str, value: bool) -> io::Result<()> {
    push_indent(w, indent)?;
    w.write_all(b"<key>")?;
    write_escaped(w, key)?;
    let tail: &[u8] = if value {
        b"</key><true/>\n"
    } else {
        b"</key><false/>\n"
    };
    w.write_all(tail)
}

fn push_kv_date<W: Write>(w: &mut W, indent: usize, key: &str, value: &str) -> io::Result<()> {
    push_indent(w, indent)?;
    w.write_all(b"<key>")?;
    write_escaped(w, key)?;
    w.write_all(b"</key><date>")?;
    write_escaped(w, value)?;
    w.write_all(b"</date>\n")
}

/// `&` `<` `>` を数値文字参照にして書く (中間の String を作らない)。
/// 対象はすべて ASCII なので、UTF-8 のバイト列をそのまま区切って書いてよい。
fn write_escaped<W: Write>(w: &mut W, s: &str) -> io::Result<()> {
    let bytes = s.as_bytes();
    let mut last = 0;
    for (i, &b) in bytes.iter().enumerate() {
        let rep: &[u8] = match b {
            b'&' => b"&#38;",
            b'<' => b"&#60;",
            b'>' => b"&#62;",
            _ => continue,
        };
        w.write_all(&bytes[last..i])?;
        w.write_all(rep)?;
        last = i + 1;
    }
    w.write_all(&bytes[last..])
}

fn current_iso8601() -> String {
    use chrono::Utc;
    Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

fn generate_persistent_id() -> String {
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    format!("{:016X}", ts)
}

pub fn path_to_file_url(path: &str) -> String {
    path_to_file_url_styled(path, cfg!(target_os = "windows"))
}

/// [`path_to_file_url`] の OS を引数で決める版。`windows` なら `file://localhost/C:/...`
/// (区切りを `/` にそろえる)、そうでなければ `file:///...`。別の OS のパスへ付け替えるとき
/// (パスの一括付け替え #88) に、付け替え先のパスの流儀で URL を作るために使う。
pub fn path_to_file_url_styled(path: &str, windows: bool) -> String {
    use percent_encoding::{utf8_percent_encode, AsciiSet, CONTROLS};

    const PATH_SAFE: &AsciiSet = &CONTROLS
        .add(b' ')
        .add(b'"')
        .add(b'<')
        .add(b'>')
        .add(b'`')
        .add(b'?')
        .add(b'#')
        .add(b'%')
        .add(b'{')
        .add(b'}')
        .add(b'|')
        .add(b'\\')
        .add(b'^');

    if windows {
        let normalized = path.replace('\\', "/");
        let encoded: String = utf8_percent_encode(&normalized, PATH_SAFE).collect();
        format!("file://localhost/{}", encoded)
    } else {
        let encoded: String = utf8_percent_encode(path, PATH_SAFE).collect();
        format!("file://{}", encoded)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;
    use std::fs;

    #[test]
    fn test_export_library_atomic() {
        let db = Database::open_memory().expect("open_memory failed");

        let tmp_dir = tempfile::tempdir().expect("tempdir failed");
        let out_path = tmp_dir.path().join("crateforge.xml");
        let out_str = out_path.to_string_lossy().to_string();

        let result = export_library(&db, &out_str);
        assert!(result.is_ok(), "export_library failed: {:?}", result.err());

        // (1) 出力ファイルが存在し、<plist を含む。
        assert!(out_path.exists(), "output file does not exist");
        let content = fs::read_to_string(&out_path).expect("read output file failed");
        assert!(content.contains("<plist"), "output does not contain <plist");

        // (2) tmp ファイルが残っていない。
        let tmp_files: Vec<_> = fs::read_dir(tmp_dir.path())
            .expect("read_dir failed")
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(
            tmp_files.is_empty(),
            "orphan .tmp files remain: {:?}",
            tmp_files
        );
    }

    /// スマートプレイリストは評価結果 (ライブのメンバー) を Playlist Items に書き出す。
    // covers: smartPlaylist.evaluatesCurrentLibrary
    #[test]
    fn export_writes_evaluated_smart_members() {
        use crate::models::{SmartCriteria, SmartOp, SmartRule};
        let db = Database::open_memory().unwrap();
        db.conn
            .execute_batch(
                "INSERT INTO tracks (track_id, name, genre, grouping, file_exists) VALUES
                   (1, 'a', 'House', 'Idol', 1), (2, 'b', 'Techno', NULL, 1), (3, 'c', 'House', NULL, 1);
                 INSERT INTO playlists (playlist_id, persistent_id, name, sort_order) VALUES
                   (10, 'AAAA00000000000A', 'Base', 1), (11, 'AAAA00000000000B', 'Smart', 2);
                 INSERT INTO playlist_tracks (playlist_id, track_id, sort_index) VALUES
                   (10, 1, 0), (10, 2, 1), (11, 2, 0);",
            )
            .unwrap();
        db.set_smart_criteria(
            11,
            &SmartCriteria {
                match_all: true,
                rules: vec![
                    SmartRule {
                        field: "playlist".into(),
                        op: SmartOp::Is,
                        value: "AAAA00000000000A".into(),
                    },
                    SmartRule {
                        field: "genre".into(),
                        op: SmartOp::Is,
                        value: "House".into(),
                    },
                ],
                groups: vec![],
                limit: None,
                sort_by: None,
                sort_desc: false,
                then_by: Vec::new(),
            },
        )
        .unwrap();

        let tmp_dir = tempfile::tempdir().unwrap();
        let out = tmp_dir.path().join("out.xml");
        export_library(&db, &out.to_string_lossy()).unwrap();
        let content = fs::read_to_string(&out).unwrap();
        let smart = &content[content.find("<string>Smart</string>").unwrap()..];
        let items = &smart[..smart.find("</array>").unwrap()];
        // 静的な行 (2) ではなく、Base ∩ House = 1 だけ。
        assert!(
            items.contains("<key>Track ID</key><integer>1</integer>"),
            "{items}"
        );
        assert!(!items.contains("<integer>2</integer>"), "{items}");
        assert!(content.contains("<key>Grouping</key><string>Idol</string>"));
    }

    /// タグの無い曲: 空の Artist / Album / Album Artist はキーごと省く (フォルダ名なども書かない)。
    #[test]
    fn export_omits_empty_text_keys() {
        let db = Database::open_memory().unwrap();
        db.conn
            .execute_batch(
                "INSERT INTO tracks (track_id, name, artist, album_artist, album, genre, file_exists) VALUES
                   (1, 'Untagged', NULL, '', '  ', NULL, 1),
                   (2, 'Tagged', 'Some Artist', 'Some Artist', 'Some Album', 'House', 1);",
            )
            .unwrap();
        let tmp_dir = tempfile::tempdir().unwrap();
        let out = tmp_dir.path().join("out.xml");
        export_library(&db, &out.to_string_lossy()).unwrap();
        let content = fs::read_to_string(&out).unwrap();
        let start = content.find("<string>Untagged</string>").unwrap();
        let untagged = &content[start..start + content[start..].find("</dict>").unwrap()];
        for key in ["Artist", "Album Artist", "Album", "Genre"] {
            assert!(
                !untagged.contains(&format!("<key>{key}</key>")),
                "{key} should be omitted: {untagged}"
            );
        }
        assert!(content.contains("<key>Artist</key><string>Some Artist</string>"));
        assert!(content.contains("<key>Album</key><string>Some Album</string>"));
    }

    /// 並べ替え用の読み (#156) は iTunes と同じ Sort Name / Sort Artist / Sort Album /
    /// Sort Album Artist で書き出し、取り込みで同じ列に戻る。未設定・空白のみは書かない。
    #[test]
    fn sort_fields_round_trip_through_xml() {
        let db = Database::open_memory().unwrap();
        db.conn
            .execute_batch(
                "INSERT INTO tracks (track_id, persistent_id, name, artist, album_artist, album,
                                     sort_name, sort_artist, sort_album, sort_album_artist, file_exists)
                 VALUES
                   (1, 'AAAA0000000000A1', '海', '米津玄師', '米津玄師', '空', 'うみ', 'よねづけんし',
                    'そら', 'よねづけんし', 0),
                   (2, 'AAAA0000000000A2', 'Plain', 'X', NULL, 'Y', NULL, '  ', NULL, NULL, 0);",
            )
            .unwrap();
        let tmp_dir = tempfile::tempdir().unwrap();
        let out = tmp_dir.path().join("out.xml");
        export_library(&db, &out.to_string_lossy()).unwrap();
        let content = fs::read_to_string(&out).unwrap();
        assert!(content.contains("<key>Sort Name</key><string>うみ</string>"));
        assert!(content.contains("<key>Sort Album Artist</key><string>よねづけんし</string>"));
        let start = content.find("<string>Plain</string>").unwrap();
        let plain = &content[start..start + content[start..].find("</dict>").unwrap()];
        assert!(!plain.contains("<key>Sort "), "{plain}");

        let imported = Database::open_memory().unwrap();
        crate::itunes_xml::parser::import_library(&out.to_string_lossy(), &imported).unwrap();
        let t = imported
            .get_tracks_by_persistent_ids(&["AAAA0000000000A1".to_string()])
            .unwrap()
            .remove(0);
        assert_eq!(t.sort_name.as_deref(), Some("うみ"));
        assert_eq!(t.sort_artist.as_deref(), Some("よねづけんし"));
        assert_eq!(t.sort_album.as_deref(), Some("そら"));
        assert_eq!(t.sort_album_artist.as_deref(), Some("よねづけんし"));
        let plain = imported
            .get_tracks_by_persistent_ids(&["AAAA0000000000A2".to_string()])
            .unwrap()
            .remove(0);
        assert_eq!(plain.sort_artist, None);

        // 既存の曲 (XML が新しくない再取り込み) でも、未設定の読みは XML の値で埋まる。
        let existing = Database::open_memory().unwrap();
        existing
            .conn
            .execute(
                "INSERT INTO tracks (track_id, persistent_id, name, sort_album, date_modified, file_exists)
                 VALUES (1, 'AAAA0000000000A1', '海', 'てがき', '2999-01-01T00:00:00Z', 0)",
                [],
            )
            .unwrap();
        crate::itunes_xml::parser::import_library(&out.to_string_lossy(), &existing).unwrap();
        let t = existing
            .get_tracks_by_persistent_ids(&["AAAA0000000000A1".to_string()])
            .unwrap()
            .remove(0);
        assert_eq!(t.sort_name.as_deref(), Some("うみ"));
        // 手元で設定済みの読みは残す。
        assert_eq!(t.sort_album.as_deref(), Some("てがき"));
    }

    /// ゴールデン比較用のライブラリ: 全キーを持つ曲・エスケープの要る文字・日本語・
    /// Location の 3 パターン・解析値・静的/フォルダ/スマート (並び+limit・スマート参照・
    /// 解析値参照・criteria 無しのスマート・壊れた criteria) を含む。
    pub(crate) fn golden_db() -> Database {
        let db = Database::open_memory().unwrap();
        db.conn
            .execute_batch(
                "INSERT INTO tracks (track_id, persistent_id, name, artist, album_artist, composer, album, genre,
                                     grouping, year, bpm, disc_number, disc_count, track_number, track_count,
                                     rating, play_count, skip_count, total_time_ms, codec, file_size_bytes,
                                     bitrate_kbps, sample_rate_hz, date_added, date_modified, comments,
                                     track_type, compilation, disabled, location_raw, location_path, file_exists)
                 VALUES
                   (1, 'AAAA000000000001', 'Rock & Roll <Live>', 'Ann', 'Ann', 'Comp A', 'First', 'House',
                    'Peak', 2001, 124, 1, 2, 1, 10, 80, 3, 1, 300000, 'flac', 12345678,
                    1411, 44100, '2020-01-02T03:04:05Z', '2021-02-03T04:05:06Z', 'a > b & c',
                    'File', 0, 0, 'file:///music/Rock%20&amp;.flac', '/music/Rock &.flac', 1),
                   (2, 'AAAA000000000002', '夜明けの歌', 'アーティスト', NULL, NULL, 'アルバム', 'House',
                    '', NULL, 128, NULL, NULL, 2, NULL, 100, 0, 0, 200000, 'mp3', NULL,
                    320, 48000, NULL, NULL, NULL, NULL, 1, 0, NULL, '/music/日本語 #1?.mp3', 1),
                   (3, 'AAAA000000000003', 'Techno One', '  ', '', NULL, ' ', 'Techno',
                    NULL, 1999, 135, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, 'aac', NULL,
                    NULL, NULL, NULL, NULL, '', 'URL', 0, 1, '', NULL, 0),
                   (4, NULL, NULL, NULL, NULL, NULL, NULL, 'IDM',
                    NULL, NULL, NULL, NULL, NULL, NULL, NULL, 20, 5, 2, 1000, NULL, NULL,
                    NULL, NULL, NULL, NULL, NULL, NULL, 0, 0, NULL, '', 1),
                   (5, 'AAAA000000000005', 'Deep', 'Bob', NULL, NULL, 'Second', 'House',
                    NULL, 2010, 122, NULL, NULL, NULL, NULL, 60, 1, NULL, 400000, 'alac', 999,
                    NULL, NULL, NULL, NULL, NULL, NULL, 0, 0, 'file://localhost/C:/Music/deep.m4a', '/music/deep.m4a', 1),
                   (6, 'AAAA000000000006', 'Tech Two', 'Bob', NULL, NULL, 'Second', 'Techno',
                    NULL, 2011, 140, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL,
                    NULL, NULL, NULL, NULL, NULL, NULL, 0, 0, NULL, '/music/tech2.mp3', 1);
                 INSERT INTO track_analysis (persistent_id, track_id, version, bpm, key_camelot, key_name, energy, loudness_lufs)
                 VALUES ('AAAA000000000001', 1, 1, 124.0, '5A', 'C minor', 0.9, -8.0),
                        ('AAAA000000000002', 2, 1, 128.0, '8B', 'C major', 0.3, -9.0),
                        ('AAAA000000000006', 6, 1, 140.0, '1A', 'A flat minor', 0.8, -7.0);
                 INSERT INTO playlists (playlist_id, persistent_id, parent_persistent_id, name, is_folder, is_smart, sort_order, smart_criteria) VALUES
                   (10, 'P010', NULL, 'Static <&>', 0, 0, 1, NULL),
                   (20, 'P020', NULL, 'Folder', 1, 0, 2, NULL),
                   (21, 'P021', 'P020', 'Child', 0, 0, 3, NULL),
                   (30, 'P030', 'P020', 'House Top2', 0, 1, 4,
                    '{\"matchAll\":true,\"rules\":[{\"field\":\"genre\",\"op\":\"is\",\"value\":\"House\"}],\"limit\":2,\"sortBy\":\"bpm\",\"sortDesc\":true}'),
                   (31, 'P031', NULL, 'Of Smart', 0, 1, 5,
                    '{\"matchAll\":false,\"rules\":[{\"field\":\"playlist\",\"op\":\"is\",\"value\":\"P030\"},{\"field\":\"genre\",\"op\":\"is\",\"value\":\"IDM\"}]}'),
                   (32, 'P032', NULL, 'Energetic', 0, 1, 6,
                    '{\"matchAll\":true,\"rules\":[{\"field\":\"energy\",\"op\":\"gt\",\"value\":\"0.5\"}]}'),
                   (33, 'P033', NULL, 'Imported Smart', 0, 1, 7, NULL),
                   (34, 'P034', NULL, 'Broken', 0, 1, 8, 'not json {');
                 INSERT INTO playlist_tracks (playlist_id, track_id, sort_index) VALUES
                   (10, 3, 0), (10, 1, 1), (10, 5, 2), (21, 4, 0), (21, 2, 1),
                   (30, 6, 0), (33, 2, 0), (33, 6, 1), (34, 1, 0);",
            )
            .unwrap();
        db
    }

    /// 日付と Library Persistent ID (毎回変わる 2 行) を固定値に置き換える。
    fn normalize_volatile(xml: &str) -> String {
        xml.lines()
            .map(|l| {
                if l.starts_with("\t<key>Date</key>") {
                    "\t<key>Date</key><date>DATE</date>".to_string()
                } else if l.starts_with("\t<key>Library Persistent ID</key>") {
                    "\t<key>Library Persistent ID</key><string>PID</string>".to_string()
                } else if cfg!(windows) {
                    // Windows の path_to_file_url は `file://localhost/` + 先頭 `/` 付きのパスを出す。
                    // 期待値は Linux の形 (`file:///...`) なので、Windows でだけ揃える
                    // (Linux では生成した URL をそのまま比べる)。location_raw をそのまま書く行
                    // (`file://localhost/C:/...`) は `//` が続かないので変わらない。
                    l.replace("<string>file://localhost//", "<string>file:///")
                } else {
                    l.to_string()
                }
            })
            .map(|l| l + "\n")
            .collect()
    }

    /// 書き出し結果をバイト単位で固定する (#304: String 組み立て → ストリーミング化の前後で不変)。
    /// 期待値を作り直すときは Linux で `CRATEFORGE_UPDATE_GOLDEN=1` を付けて実行する。
    #[test]
    fn export_matches_golden_bytes() {
        let db = golden_db();
        let tmp_dir = tempfile::tempdir().unwrap();
        let out = tmp_dir.path().join("out.xml");
        let res = export_library(&db, &out.to_string_lossy()).unwrap();
        assert_eq!((res.track_count, res.playlist_count), (6, 8));
        let raw = fs::read(&out).unwrap();
        let actual = normalize_volatile(std::str::from_utf8(&raw).unwrap());
        // 正規化で末尾改行の有無が変わらないこと (元が改行で終わる)。
        assert!(raw.ends_with(b"</plist>\n"));
        let golden = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/itunes_xml/testdata/export_golden.xml"
        );
        if std::env::var_os("CRATEFORGE_UPDATE_GOLDEN").is_some() {
            // 期待値は Linux の出力 (LF・`file:///` 形式の URL) で固定する。他の OS で作り直すと
            // Windows 形式に書き換わってしまうので拒否する。
            assert!(
                cfg!(target_os = "linux"),
                "CRATEFORGE_UPDATE_GOLDEN は Linux でのみ使う (期待値は Linux の出力で固定)"
            );
            fs::write(golden, &actual).unwrap();
        }
        assert_eq!(actual, fs::read_to_string(golden).unwrap());
    }

    /// 計測用 (#304): 大きめのライブラリで全曲読み込みと書き出しの時間・出力サイズを測る。
    /// `cargo test --lib export_bench -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn export_bench() {
        let n: i64 = std::env::var("CRATEFORGE_BENCH_TRACKS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(20_000);
        let db = Database::open_memory().unwrap();
        {
            let tx = db.write_txn().unwrap();
            let mut stmt = db
                .conn
                .prepare(
                    "INSERT INTO tracks (track_id, persistent_id, name, artist, album, genre, year, bpm,
                                         rating, total_time_ms, comments, location_path, file_exists)
                     VALUES (?1, printf('%016X', ?1), 'Track ' || ?1, 'Artist ' || (?1 % 500),
                             'Album ' || (?1 % 2000), CASE ?1 % 3 WHEN 0 THEN 'House' WHEN 1 THEN 'Techno' ELSE 'IDM' END,
                             2000 + ?1 % 25, 100 + ?1 % 60, (?1 % 6) * 20, 300000,
                             'some comment & more', '/music/Artist/Album/' || ?1 || ' - Track.flac', 1)",
                )
                .unwrap();
            for i in 1..=n {
                stmt.execute([i]).unwrap();
            }
            drop(stmt);
            db.conn
                .execute_batch(
                    "INSERT INTO playlists (playlist_id, persistent_id, name, is_smart, sort_order, smart_criteria) VALUES
                       (1, 'B001', 'All House', 1, 1, '{\"matchAll\":true,\"rules\":[{\"field\":\"genre\",\"op\":\"is\",\"value\":\"House\"}]}'),
                       (2, 'B002', 'Static', 0, 2, NULL);
                     INSERT INTO playlist_tracks (playlist_id, track_id, sort_index)
                       SELECT 2, track_id, track_id FROM tracks WHERE track_id % 10 = 0;",
                )
                .unwrap();
            tx.commit().unwrap();
        }
        let t = std::time::Instant::now();
        let tracks = db.get_all_tracks().unwrap();
        let load = t.elapsed();
        drop(tracks);

        let tmp_dir = tempfile::tempdir().unwrap();
        let out = tmp_dir.path().join("bench.xml");
        let t = std::time::Instant::now();
        export_library(&db, &out.to_string_lossy()).unwrap();
        let export = t.elapsed();
        let size = fs::metadata(&out).unwrap().len();
        println!(
            "export_bench: tracks={n} get_all_tracks={load:?} export_library={export:?} xml_bytes={size}"
        );
    }
}

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

use percent_encoding::percent_decode_str;
use quick_xml::events::Event;
use quick_xml::reader::Reader;

use crate::db::Database;

#[derive(Debug, Default)]
pub struct RawTrack {
    pub fields: HashMap<String, PlistValue>,
}

#[derive(Debug, Clone)]
pub enum PlistValue {
    Str(String),
    Int(i64),
    Bool(bool),
    Date(String),
    /// `<data>` の中身 (base64 テキストのまま)。`get_data` でバイト列に戻す。
    Data(String),
}

#[derive(Debug, Default)]
pub struct RawPlaylist {
    pub fields: HashMap<String, PlistValue>,
    pub track_ids: Vec<i64>,
}

/// iTunes Library XML を読み込んでパースする (DB には触れない)。
pub fn parse_library_file(xml_path: &str) -> Result<(Vec<RawTrack>, Vec<RawPlaylist>), String> {
    let content =
        fs::read_to_string(xml_path).map_err(|e| format!("Failed to read XML file: {}", e))?;
    parse_itunes_xml(&content)
}

pub fn import_library(xml_path: &str, db: &Database) -> Result<(usize, usize, usize), String> {
    let (tracks, playlists) = parse_library_file(xml_path)?;

    // 実ファイルの有無 (stat) は書き込みトランザクションを始める前にまとめて調べる。
    // NAS 上のライブラリでは 1 件ごとの stat が遅く、トランザクション内で行うと
    // その間ずっと書き込みロックを握ってしまうため。
    let mut missing_files = 0;
    let locations: Vec<(String, bool)> = tracks
        .iter()
        .map(|track| {
            let location_raw = track
                .fields
                .get("Location")
                .and_then(|v| match v {
                    PlistValue::Str(s) => Some(s.as_str()),
                    _ => None,
                })
                .unwrap_or("");

            let location_path = resolve_file_url(location_raw);
            let file_exists = if location_path.is_empty() {
                false
            } else {
                Path::new(&location_path).exists()
            };
            if !file_exists && !location_raw.is_empty() {
                missing_files += 1;
            }
            (location_path, file_exists)
        })
        .collect();

    let mut track_id_map = HashMap::new();
    let mut imported_track_persistent_ids = HashSet::new();
    let mut claimed_track_ids = HashSet::new();
    db.begin_import().map_err(|e| e.to_string())?;

    for (track, (location_path, file_exists)) in tracks.iter().zip(&locations) {
        let db_track_id = db
            .insert_track(
                track,
                location_path,
                *file_exists,
                &mut imported_track_persistent_ids,
                &mut claimed_track_ids,
            )
            .map_err(|e| e.to_string())?;
        track_id_map.insert(track.get_int("Track ID").unwrap_or(0), db_track_id);
    }

    let mut imported_playlist_persistent_ids = HashSet::new();
    let mut claimed_playlist_ids = HashSet::new();
    for (idx, playlist) in playlists.iter().enumerate() {
        db.insert_playlist(
            playlist,
            idx as i64,
            &track_id_map,
            &mut imported_playlist_persistent_ids,
            &mut claimed_playlist_ids,
        )
        .map_err(|e| e.to_string())?;
    }

    // 全プレイリストを入れ終えてから Smart Criteria を変換する (参照先が後ろにあっても解決できるように)。
    // 既に条件を持つ行 (ローカルで編集済み) は上書きしない。
    let source = super::smart_restore::XmlSmartSource::from_raw(&[], &playlists);
    let report = super::smart_restore::apply_smart_sources(db, &[source], false)
        .map_err(|e| e.to_string())?;
    super::smart_restore::log_report("import", &report);

    db.finish_import().map_err(|e| e.to_string())?;

    Ok((tracks.len(), playlists.len(), missing_files))
}

pub fn resolve_file_url(url: &str) -> String {
    if url.is_empty() {
        return String::new();
    }

    let decoded = percent_decode_str(url).decode_utf8_lossy().to_string();

    let path = if decoded.starts_with("file://localhost/") {
        &decoded["file://localhost".len()..]
    } else if decoded.starts_with("file:///") {
        &decoded["file://".len()..]
    } else if decoded.starts_with("file://") {
        &decoded["file://".len()..]
    } else {
        return decoded;
    };

    #[cfg(target_os = "windows")]
    {
        if path.len() >= 3 && path.as_bytes()[0] == b'/' && path.as_bytes()[2] == b':' {
            return path[1..].replace('/', "\\");
        }
        return path.replace('/', "\\");
    }

    #[cfg(not(target_os = "windows"))]
    {
        path.to_string()
    }
}

/// 値要素の種類 (`<string>` / `<integer>` ...)。タグ名を毎回 String にしないための区別。
#[derive(Debug, Clone, Copy)]
enum ValueKind {
    Str,
    Int,
    Date,
    Data,
    /// 未知の型 (`<real>` など)。従来どおり文字列として持つ。
    Other,
}

impl ValueKind {
    fn of(tag: &[u8]) -> Self {
        match tag {
            b"string" => Self::Str,
            b"integer" => Self::Int,
            b"date" => Self::Date,
            b"data" => Self::Data,
            _ => Self::Other,
        }
    }

    fn value(self, text: &str) -> PlistValue {
        match self {
            Self::Str | Self::Other => PlistValue::Str(text.to_string()),
            Self::Int => PlistValue::Int(text.trim().parse().unwrap_or(0)),
            Self::Date => PlistValue::Date(text.to_string()),
            Self::Data => PlistValue::Data(text.to_string()),
        }
    }
}

/// 前後の XML 空白 (space / tab / CR / LF) をその場で落とす (確保し直さない)。
fn trim_xml_space(buf: &mut String) {
    let is_ws = |c: char| matches!(c, ' ' | '\t' | '\r' | '\n');
    let end = buf.trim_end_matches(is_ws).len();
    buf.truncate(end);
    let start = buf.len() - buf.trim_start_matches(is_ws).len();
    if start > 0 {
        buf.drain(..start);
    }
}

fn parse_itunes_xml(content: &str) -> Result<(Vec<RawTrack>, Vec<RawPlaylist>), String> {
    let mut reader = Reader::from_str(content);
    // quick-xml 0.38+ は実体参照を別イベントで返すため、イベント単位で trim すると
    // `Rock &amp; Roll` の `&` 前後の空白が落ちる。trim はせず、End で値全体の前後の
    // XML 空白だけを落とす (0.37 の trim_text(true) と同じ結果)。
    reader.config_mut().trim_text(false);
    // エスケープされていない `&` (サードパーティ製 XML など) でファイル全体を失敗させず、文字として読む。
    reader.config_mut().allow_dangling_amp = true;

    let mut tracks = Vec::new();
    let mut playlists = Vec::new();

    let mut depth = 0;
    let mut current_key = String::new();

    enum State {
        TopLevel,
        InTracksDict,
        InSingleTrack,
        InPlaylistsArray,
        InSinglePlaylist,
        InPlaylistItems,
    }

    let mut state = State::TopLevel;
    let mut current_track = RawTrack::default();
    let mut current_playlist = RawPlaylist::default();
    let mut track_key = String::new();
    let mut playlist_key = String::new();
    let mut text_buf = String::new();
    let mut pending_value_type: Option<ValueKind> = None;
    let mut skip_depth: i32 = 0;
    let mut skipping = false;

    loop {
        match reader.read_event() {
            Ok(Event::Eof) => break,
            Ok(Event::Start(ref e)) => {
                let name = e.name();
                let tag: &[u8] = name.as_ref();

                if skipping {
                    skip_depth += 1;
                    continue;
                }

                match state {
                    State::TopLevel => {
                        if tag == b"key" {
                            text_buf.clear();
                        } else if tag == b"dict" {
                            depth += 1;
                            if depth == 2 && current_key == "Tracks" {
                                state = State::InTracksDict;
                            }
                        } else if tag == b"array" && current_key == "Playlists" {
                            state = State::InPlaylistsArray;
                        }
                    }
                    State::InTracksDict => {
                        if tag == b"key" {
                            text_buf.clear();
                        } else if tag == b"dict" {
                            state = State::InSingleTrack;
                            current_track = RawTrack::default();
                        }
                    }
                    State::InSingleTrack => {
                        if tag == b"key" {
                            text_buf.clear();
                        } else if tag == b"dict" || tag == b"array" {
                            skipping = true;
                            skip_depth = 1;
                        } else {
                            text_buf.clear();
                            pending_value_type = Some(ValueKind::of(tag));
                        }
                    }
                    State::InPlaylistsArray => {
                        if tag == b"dict" {
                            state = State::InSinglePlaylist;
                            current_playlist = RawPlaylist::default();
                        }
                    }
                    State::InSinglePlaylist => {
                        if tag == b"key" {
                            text_buf.clear();
                        } else if tag == b"array" && playlist_key == "Playlist Items" {
                            state = State::InPlaylistItems;
                        } else if tag == b"dict" || tag == b"array" {
                            skipping = true;
                            skip_depth = 1;
                        } else {
                            text_buf.clear();
                            pending_value_type = Some(ValueKind::of(tag));
                        }
                    }
                    State::InPlaylistItems => {
                        if tag == b"dict" {
                        } else if tag == b"key" {
                            text_buf.clear();
                        } else {
                            text_buf.clear();
                            pending_value_type = Some(ValueKind::of(tag));
                        }
                    }
                }
            }
            Ok(Event::End(ref e)) => {
                let name = e.name();
                let tag: &[u8] = name.as_ref();
                trim_xml_space(&mut text_buf);

                if skipping {
                    skip_depth -= 1;
                    if skip_depth <= 0 {
                        skipping = false;
                    }
                    continue;
                }

                match state {
                    State::TopLevel => {
                        if tag == b"key" {
                            current_key = text_buf.clone();
                        }
                    }
                    State::InTracksDict => {
                        if tag == b"dict" {
                            state = State::TopLevel;
                        }
                    }
                    State::InSingleTrack => {
                        if tag == b"key" {
                            track_key = text_buf.clone();
                        } else if tag == b"dict" {
                            tracks.push(std::mem::take(&mut current_track));
                            state = State::InTracksDict;
                        } else if let Some(vtype) = pending_value_type.take() {
                            let val = vtype.value(&text_buf);
                            current_track.fields.insert(track_key.clone(), val);
                        }
                    }
                    State::InPlaylistsArray => {
                        if tag == b"array" {
                            state = State::TopLevel;
                        }
                    }
                    State::InSinglePlaylist => {
                        if tag == b"key" {
                            playlist_key = text_buf.clone();
                        } else if tag == b"dict" {
                            playlists.push(std::mem::take(&mut current_playlist));
                            state = State::InPlaylistsArray;
                        } else if let Some(vtype) = pending_value_type.take() {
                            let val = vtype.value(&text_buf);
                            current_playlist.fields.insert(playlist_key.clone(), val);
                        }
                    }
                    State::InPlaylistItems => {
                        if tag == b"array" {
                            state = State::InSinglePlaylist;
                        } else if tag == b"key" {
                        } else if pending_value_type.take().is_some() {
                            if let Ok(tid) = text_buf.trim().parse::<i64>() {
                                current_playlist.track_ids.push(tid);
                            }
                        }
                    }
                }
            }
            Ok(Event::Empty(ref e)) => {
                let name = e.name();
                let tag: &[u8] = name.as_ref();
                if skipping {
                    continue;
                }
                match state {
                    State::InSingleTrack => {
                        if tag == b"true" || tag == b"false" {
                            current_track
                                .fields
                                .insert(track_key.clone(), PlistValue::Bool(tag == b"true"));
                        }
                    }
                    State::InSinglePlaylist => {
                        if tag == b"true" || tag == b"false" {
                            current_playlist
                                .fields
                                .insert(playlist_key.clone(), PlistValue::Bool(tag == b"true"));
                        }
                    }
                    _ => {}
                }
            }
            // quick-xml 0.38+ は `&amp;` などの実体参照を Text と分けて GeneralRef として返す。
            // テキストは Start でクリアされるので、ここでは追記して連結する。
            Ok(Event::Text(ref e)) => {
                if !skipping {
                    text_buf.push_str(&e.decode().unwrap_or_default());
                }
            }
            Ok(Event::GeneralRef(ref e)) => {
                if !skipping {
                    if let Ok(Some(c)) = e.resolve_char_ref() {
                        text_buf.push(c);
                    } else {
                        match e.decode().as_deref() {
                            Ok("amp") => text_buf.push('&'),
                            Ok("lt") => text_buf.push('<'),
                            Ok("gt") => text_buf.push('>'),
                            Ok("quot") => text_buf.push('"'),
                            Ok("apos") => text_buf.push('\''),
                            _ => {}
                        }
                    }
                }
            }
            Err(e) => return Err(format!("XML parse error: {}", e)),
            _ => {}
        }
    }

    Ok((tracks, playlists))
}

impl RawTrack {
    pub fn get_str(&self, key: &str) -> Option<&str> {
        self.fields.get(key).and_then(|v| match v {
            PlistValue::Str(s) => Some(s.as_str()),
            _ => None,
        })
    }

    pub fn get_int(&self, key: &str) -> Option<i64> {
        self.fields.get(key).and_then(|v| match v {
            PlistValue::Int(i) => Some(*i),
            _ => None,
        })
    }

    pub fn get_bool(&self, key: &str) -> bool {
        self.fields
            .get(key)
            .and_then(|v| match v {
                PlistValue::Bool(b) => Some(*b),
                _ => None,
            })
            .unwrap_or(false)
    }

    pub fn get_date(&self, key: &str) -> Option<&str> {
        self.fields.get(key).and_then(|v| match v {
            PlistValue::Date(s) => Some(s.as_str()),
            _ => None,
        })
    }

    /// `<data>` 値を base64 デコードして返す。
    #[allow(dead_code)]
    pub fn get_data(&self, key: &str) -> Option<Vec<u8>> {
        get_data(&self.fields, key)
    }
}

fn get_data(fields: &HashMap<String, PlistValue>, key: &str) -> Option<Vec<u8>> {
    fields.get(key).and_then(|v| match v {
        PlistValue::Data(s) => super::smart_criteria::decode_plist_data(s),
        _ => None,
    })
}

impl RawPlaylist {
    pub fn get_str(&self, key: &str) -> Option<&str> {
        self.fields.get(key).and_then(|v| match v {
            PlistValue::Str(s) => Some(s.as_str()),
            _ => None,
        })
    }

    pub fn get_int(&self, key: &str) -> Option<i64> {
        self.fields.get(key).and_then(|v| match v {
            PlistValue::Int(i) => Some(*i),
            _ => None,
        })
    }

    pub fn get_bool(&self, key: &str) -> bool {
        self.fields
            .get(key)
            .and_then(|v| match v {
                PlistValue::Bool(b) => Some(*b),
                _ => None,
            })
            .unwrap_or(false)
    }

    /// `<data>` 値 (Smart Criteria / Smart Info など) を base64 デコードして返す。
    pub fn get_data(&self, key: &str) -> Option<Vec<u8>> {
        get_data(&self.fields, key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entity_references_in_text_are_resolved() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>Tracks</key><dict>
<key>1</key><dict><key>Track ID</key><integer>1</integer>
<key>Name</key><string>Rock &amp; Roll &lt;Live&gt; &#12354;</string></dict>
</dict></dict></plist>"#;
        let (tracks, _) = parse_itunes_xml(xml).unwrap();
        assert_eq!(tracks[0].get_str("Name"), Some("Rock & Roll <Live> あ"));
    }

    /// 値の前後の空白は従来 (quick-xml 0.37 の trim_text) どおり落とし、実体参照まわりの空白は残す。
    /// エスケープされていない `&` は文字として読み、取り込み全体を失敗させない。
    #[test]
    fn values_are_trimmed_and_dangling_amp_is_literal() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>Tracks</key><dict>
<key>1</key><dict><key>Track ID</key><integer>1</integer>
<key>Name</key><string>  pad &amp; me </string>
<key>Artist</key><string>AT&T</string>
<key>Comments</key><string> </string></dict>
</dict></dict></plist>"#;
        let (tracks, _) = parse_itunes_xml(xml).unwrap();
        assert_eq!(tracks[0].get_str("Name"), Some("pad & me"));
        assert_eq!(tracks[0].get_str("Artist"), Some("AT&T"));
        assert_eq!(tracks[0].get_str("Comments"), Some(""));
    }

    /// `<data>` は改行・タブ入りの base64 で来る。get_data でバイト列に戻せる
    /// (以前は get_str で見ていたためスマートプレイリストを検出できなかった)。
    #[test]
    fn data_values_are_decoded() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
	<key>Tracks</key>
	<dict>
	</dict>
	<key>Playlists</key>
	<array>
		<dict>
			<key>Name</key><string>S</string>
			<key>Smart Info</key>
			<data>
			AQEAAwAA
			AAI=
			</data>
		</dict>
	</array>
</dict>
</plist>"#;
        let (_, playlists) = parse_itunes_xml(xml).unwrap();
        assert_eq!(playlists.len(), 1);
        assert_eq!(playlists[0].get_str("Smart Info"), None);
        assert_eq!(
            playlists[0].get_data("Smart Info"),
            Some(vec![1, 1, 0, 3, 0, 0, 0, 2])
        );
    }

    fn dump_fields(out: &mut String, fields: &HashMap<String, PlistValue>) {
        let mut keys: Vec<_> = fields.keys().collect();
        keys.sort();
        for k in keys {
            out.push_str(&format!("  {k:?} = {:?}\n", fields[k]));
        }
    }

    /// パース結果を固定する (#304: タグ名の String 確保をやめる前後で不変)。
    /// 書き出しのゴールデン XML と、入れ子・未知の型・空要素などを含む XML の両方を読む。
    /// 期待値を作り直すときは Linux で `CRATEFORGE_UPDATE_GOLDEN=1` を付けて実行する。
    #[test]
    fn parse_matches_golden() {
        let odd = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>Major Version</key><integer>1</integer>
<key>Music Folder</key><string>file:///m/</string>
<key>Tracks</key><dict>
<key>7</key><dict><key>Track ID</key><integer> 7 </integer>
<key>Name</key><string/>
<key>Nested</key><dict><key>x</key><string>skip</string><key>y</key><array><integer>1</integer></array></dict>
<key>Ratio</key><real>1.5</real>
<key>Bad Int</key><integer>abc</integer>
<key>Art</key><data>AQID</data>
<key>Played</key><date>2020-01-01T00:00:00Z</date>
<key>Loved</key><true/><key>Hidden</key><false/>
<key>Ns</key><ns:string>prefixed</ns:string>
</dict>
<key>8</key><dict><key>Track ID</key><integer>8</integer><key>Name</key><string>Two &amp; &#x41;</string></dict>
</dict>
<key>Playlists</key><array>
<dict><key>Name</key><string>P</string><key>Master</key><true/>
<key>Smart Info</key><data>AQ==</data>
<key>Other Array</key><array><string>z</string></array>
<key>Playlist Items</key><array>
<dict><key>Track ID</key><integer>8</integer></dict>
<dict><key>Track ID</key><integer>x</integer></dict>
<dict><key>Track ID</key><integer>7</integer></dict>
</array></dict>
<dict><key>Name</key><string>Empty</string><key>Playlist Items</key><array></array></dict>
</array>
</dict></plist>"#;
        let mut out = String::new();
        for (label, xml) in [
            ("export_golden", include_str!("testdata/export_golden.xml")),
            ("odd", odd),
        ] {
            let (tracks, playlists) = parse_itunes_xml(xml).unwrap();
            out.push_str(&format!("### {label}\n"));
            for t in &tracks {
                out.push_str("track\n");
                dump_fields(&mut out, &t.fields);
            }
            for p in &playlists {
                out.push_str(&format!("playlist items={:?}\n", p.track_ids));
                dump_fields(&mut out, &p.fields);
            }
        }
        let golden = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/itunes_xml/testdata/parse_golden.txt"
        );
        if std::env::var_os("CRATEFORGE_UPDATE_GOLDEN").is_some() {
            // 期待値は Linux の出力 (LF・`file:///` 形式の URL) で固定する。他の OS で作り直すと
            // Windows 形式に書き換わってしまうので拒否する。
            assert!(
                cfg!(target_os = "linux"),
                "CRATEFORGE_UPDATE_GOLDEN は Linux でのみ使う (期待値は Linux の出力で固定)"
            );
            fs::write(golden, &out).unwrap();
        }
        assert_eq!(out, fs::read_to_string(golden).unwrap());
    }

    /// 実ファイルの有無はトランザクションの外で調べても結果 (file_exists / 欠損数) は同じ。
    // covers: fileImport.xmlAddsAndKeepsLocal
    #[test]
    fn import_marks_missing_files() {
        let dir = tempfile::tempdir().unwrap();
        let present = dir.path().join("here.mp3");
        fs::write(&present, b"x").unwrap();
        let missing = dir.path().join("gone.mp3");
        let url = |p: &Path| super::super::writer::path_to_file_url(&p.to_string_lossy());
        let xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>Tracks</key><dict>
<key>1</key><dict><key>Track ID</key><integer>1</integer><key>Persistent ID</key><string>AAAA000000000001</string><key>Location</key><string>{}</string></dict>
<key>2</key><dict><key>Track ID</key><integer>2</integer><key>Persistent ID</key><string>AAAA000000000002</string><key>Location</key><string>{}</string></dict>
<key>3</key><dict><key>Track ID</key><integer>3</integer><key>Persistent ID</key><string>AAAA000000000003</string></dict>
</dict><key>Playlists</key><array></array></dict></plist>"#,
            url(&present),
            url(&missing)
        );
        let xml_path = dir.path().join("lib.xml");
        fs::write(&xml_path, xml).unwrap();
        let db = Database::open_memory().unwrap();
        let (tracks, playlists, missing_count) =
            import_library(&xml_path.to_string_lossy(), &db).unwrap();
        assert_eq!((tracks, playlists, missing_count), (3, 0, 1));
        let mut flags: Vec<(String, bool)> = db
            .get_all_tracks()
            .unwrap()
            .into_iter()
            .map(|t| (t.persistent_id.unwrap_or_default(), t.file_exists))
            .collect();
        flags.sort();
        assert_eq!(
            flags,
            vec![
                ("AAAA000000000001".to_string(), true),
                ("AAAA000000000002".to_string(), false),
                ("AAAA000000000003".to_string(), false),
            ]
        );
    }
}

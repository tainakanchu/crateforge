//! M3U / M3U8 の読み取り (DB に触れない純粋な処理)。
//!
//! - 文字コード: BOM (UTF-8 / UTF-16) があればそれに従う。無ければ UTF-8 として読み、UTF-8 として
//!   正しくなければ Shift_JIS (日本語の Windows で作られた `.m3u`)、それでも読めなければ Windows-1252
//!   (欧文の Windows。どのバイト列も読める) とみなす。`.m3u8` でも同じ順で判定する (実際には UTF-8 で通る)。
//! - 行: CRLF / LF / CR のどれでもよい。前後の空白は無視。空行と `#` で始まる行 (コメント・未知の指示) は読み飛ばす。
//! - `#EXTINF:<秒>[ 属性...],<表示名>`: 次のパスの行に付く長さと表示名 (`アーティスト - 曲名`)。
//!   `#PLAYLIST:<名前>`: プレイリスト名 (取り込むプレイリストの名前に使う)。
//! - パス: 絶対パス / プレイリストファイルのフォルダからの相対パス / `file://` URL (パーセントエンコード可)。
//!   Windows の `\` 区切りも読む (Windows 以外では相対パスの `\` を `/` とみなす)。
//!   `http://` などファイル以外の URL は取り込めないので [`ParsedM3u::skipped_urls`] に分ける。

use std::path::Path;

use percent_encoding::percent_decode_str;

use super::{join_path, split_path, PathFlavor};

/// プレイリストの 1 項目 (パスの行)。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct M3uEntry {
    /// ファイルに書かれていたままの文字列。
    pub raw: String,
    /// 解決した絶対パス (実在するかは見ていない)。
    pub path: String,
    /// `#EXTINF` の長さ (秒)。不明 (-1 / 無し) は None。
    pub duration_secs: Option<i64>,
    /// `#EXTINF` の表示名を `アーティスト - 曲名` で分けたもの。区切りが無ければ曲名だけ。
    pub artist: Option<String>,
    pub title: Option<String>,
}

/// 読み取り結果。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedM3u {
    pub entries: Vec<M3uEntry>,
    /// ファイル以外の URL (http / https など)。取り込まない。
    pub skipped_urls: Vec<String>,
    /// `#PLAYLIST:` の名前。
    pub name: Option<String>,
    /// 判定した文字コード (`UTF-8` / `Shift_JIS` / `windows-1252` / `UTF-16LE` ...)。
    pub encoding: &'static str,
}

/// バイト列を文字列にする。BOM は取り除く。戻り値の 2 つ目は判定した文字コード名。
pub fn decode_bytes(bytes: &[u8]) -> (String, &'static str) {
    if let Some((enc, bom_len)) = encoding_rs::Encoding::for_bom(bytes) {
        let (s, _) = enc.decode_without_bom_handling(&bytes[bom_len..]);
        return (s.into_owned(), enc.name());
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return (s.to_string(), "UTF-8");
    }
    let (s, _, had_errors) = encoding_rs::SHIFT_JIS.decode(bytes);
    if !had_errors {
        return (s.into_owned(), encoding_rs::SHIFT_JIS.name());
    }
    let (s, _, _) = encoding_rs::WINDOWS_1252.decode(bytes);
    (s.into_owned(), encoding_rs::WINDOWS_1252.name())
}

/// ファイルを読む。相対パスはプレイリストファイルのあるフォルダから解決する。
pub fn parse_file(path: &Path) -> Result<ParsedM3u, String> {
    let bytes = std::fs::read(path)
        .map_err(|e| format!("プレイリストを読めませんでした: {} ({e})", path.display()))?;
    // 相対パスの基点は、リンクを解決しない絶対パスにする (書かれたとおりのフォルダから辿る)。
    let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let base = abs
        .parent()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let (text, encoding) = decode_bytes(&bytes);
    let mut parsed = parse_str(&text, &base, PathFlavor::current());
    parsed.encoding = encoding;
    Ok(parsed)
}

/// テキストを読む。`base_dir` は相対パスの基点 (プレイリストファイルのフォルダ)。
pub fn parse_str(text: &str, base_dir: &str, flavor: PathFlavor) -> ParsedM3u {
    let mut out = ParsedM3u {
        encoding: "UTF-8",
        ..Default::default()
    };
    // 直前の #EXTINF (次のパスの行に付ける)。
    let mut pending: Option<ExtInf> = None;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    for line in text.split(['\n', '\r']) {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix('#') {
            if let Some(v) = strip_prefix_ci(rest, "EXTINF:") {
                pending = Some(parse_extinf(v));
            } else if let Some(v) = strip_prefix_ci(rest, "PLAYLIST:") {
                let v = v.trim();
                if !v.is_empty() && out.name.is_none() {
                    out.name = Some(v.to_string());
                }
            }
            continue;
        }
        let info = pending.take().unwrap_or_default();
        match resolve_location(line, base_dir, flavor) {
            Location::Path(path) => out.entries.push(M3uEntry {
                raw: line.to_string(),
                path,
                duration_secs: info.duration_secs,
                artist: info.artist,
                title: info.title,
            }),
            Location::Url(u) => out.skipped_urls.push(u),
        }
    }
    out
}

fn strip_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    let head = s.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &s[prefix.len()..])
}

#[derive(Debug, Default, PartialEq, Eq)]
struct ExtInf {
    duration_secs: Option<i64>,
    artist: Option<String>,
    title: Option<String>,
}

/// `#EXTINF:` の後ろ (`123,Artist - Title` / `-1 tvg-name="a,b",Title` / `12.5,Title`)。
fn parse_extinf(v: &str) -> ExtInf {
    // 属性の値 ("...") の中のカンマでは切らない。
    let mut in_quote = false;
    let mut comma = None;
    for (i, c) in v.char_indices() {
        match c {
            '"' => in_quote = !in_quote,
            ',' if !in_quote => {
                comma = Some(i);
                break;
            }
            _ => {}
        }
    }
    let (head, display) = match comma {
        Some(i) => (&v[..i], v[i + 1..].trim()),
        None => (v, ""),
    };
    let dur_text = head.split_whitespace().next().unwrap_or("");
    let duration_secs = dur_text
        .parse::<f64>()
        .ok()
        .filter(|d| d.is_finite() && *d >= 0.0)
        .map(|d| d.round() as i64);
    let (artist, title) = match display.split_once(" - ") {
        Some((a, t)) if !a.trim().is_empty() && !t.trim().is_empty() => {
            (Some(a.trim().to_string()), Some(t.trim().to_string()))
        }
        _ if !display.is_empty() => (None, Some(display.to_string())),
        _ => (None, None),
    };
    ExtInf {
        duration_secs,
        artist,
        title,
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Location {
    Path(String),
    Url(String),
}

/// `scheme://` で始まるか (ドライブ名 `C:` は scheme とみなさない)。scheme を小文字で返す。
fn url_scheme(s: &str) -> Option<String> {
    let (scheme, rest) = s.split_once(':')?;
    if scheme.len() < 2 || !rest.starts_with("//") {
        return None;
    }
    let mut chars = scheme.chars();
    let first_ok = chars.next().is_some_and(|c| c.is_ascii_alphabetic());
    let rest_ok = chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    (first_ok && rest_ok).then(|| scheme.to_ascii_lowercase())
}

fn resolve_location(line: &str, base_dir: &str, flavor: PathFlavor) -> Location {
    match url_scheme(line).as_deref() {
        Some("file") => Location::Path(file_url_to_path(line, flavor)),
        Some(_) => Location::Url(line.to_string()),
        None => Location::Path(resolve_path(line, base_dir, flavor)),
    }
}

/// `file://` URL をパスにする。`file:///C:/a%20b.mp3` → `C:\a b.mp3`、`file://server/share/x` → `\\server\share\x`
/// (Windows)、`file:///music/x.mp3` / `file://localhost/music/x.mp3` → `/music/x.mp3` (Unix)。
fn file_url_to_path(url: &str, flavor: PathFlavor) -> String {
    let after = &url["file://".len()..];
    let (host, path) = match after.find('/') {
        Some(i) => (&after[..i], &after[i..]),
        None => (after, ""),
    };
    let path = percent_decode_str(path).decode_utf8_lossy().into_owned();
    let host = if host.eq_ignore_ascii_case("localhost") {
        ""
    } else {
        host
    };
    match flavor {
        PathFlavor::Unix => {
            let p = if host.is_empty() {
                path
            } else {
                // 別ホストの共有は Unix では開けない。そのままの形 (`//host/...`) で返す (見つからない扱いになる)。
                format!("//{host}{path}")
            };
            let (root, parts) = split_path(&p, flavor);
            join_path(&root, &parts, flavor)
        }
        PathFlavor::Windows => {
            let p = if !host.is_empty() {
                format!("\\\\{host}{path}")
            } else {
                // `/C:/...` → `C:/...`
                let b = path.as_bytes();
                if b.len() >= 3 && b[0] == b'/' && b[1].is_ascii_alphabetic() && b[2] == b':' {
                    path[1..].to_string()
                } else {
                    path
                }
            };
            let (root, parts) = split_path(&p, flavor);
            join_path(&root, &parts, flavor)
        }
    }
}

/// ファイルに書かれたパスを絶対パスにする。
fn resolve_path(raw: &str, base_dir: &str, flavor: PathFlavor) -> String {
    let raw = match flavor {
        // Windows 以外: 相対パスの `\` は Windows で書かれた区切りとみなす (`Artist\Album\x.mp3`)。
        PathFlavor::Unix if !raw.starts_with('/') => raw.replace('\\', "/"),
        _ => raw.to_string(),
    };
    let (root, parts) = split_path(&raw, flavor);
    if !root.is_empty() {
        if flavor == PathFlavor::Windows && root == "\\" {
            // ドライブ名の無い絶対パス (`\Music\x.mp3`): プレイリストのあるドライブとみなす。
            let (base_root, _) = split_path(base_dir, flavor);
            let drive = if base_root.is_empty() {
                "\\".to_string()
            } else {
                base_root
            };
            return join_path(&drive, &parts, flavor);
        }
        return join_path(&root, &parts, flavor);
    }
    // 基点と結合してから分け直す (`..` を畳む)。
    let joined = format!("{base_dir}{}{raw}", flavor.sep());
    let (root, parts) = split_path(&joined, flavor);
    join_path(&root, &parts, flavor)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unix(text: &str) -> ParsedM3u {
        parse_str(text, "/music/lists", PathFlavor::Unix)
    }

    fn paths(p: &ParsedM3u) -> Vec<&str> {
        p.entries.iter().map(|e| e.path.as_str()).collect()
    }

    // covers: m3u.textEncodingAndLineEndings, m3u.acceptedTrackLocations
    #[test]
    fn extended_m3u_with_extinf_and_comments() {
        let p = unix(
            "#EXTM3U\r\n#PLAYLIST:Friday Set\r\n# a comment\r\n\
             #EXTINF:245,Daft Punk - One More Time\r\n../Daft Punk/Discovery/01.flac\r\n\
             \r\n#EXTINF:-1,No Artist Here\r\n/abs/x.mp3\r\nplain.mp3\r\n",
        );
        assert_eq!(p.name.as_deref(), Some("Friday Set"));
        assert_eq!(
            paths(&p),
            vec![
                "/music/Daft Punk/Discovery/01.flac",
                "/abs/x.mp3",
                "/music/lists/plain.mp3"
            ]
        );
        let e = &p.entries[0];
        assert_eq!(e.duration_secs, Some(245));
        assert_eq!(e.artist.as_deref(), Some("Daft Punk"));
        assert_eq!(e.title.as_deref(), Some("One More Time"));
        assert_eq!(e.raw, "../Daft Punk/Discovery/01.flac");
        // -1 は長さ不明。区切りの無い表示名は曲名だけ。
        assert_eq!(p.entries[1].duration_secs, None);
        assert_eq!(p.entries[1].artist, None);
        assert_eq!(p.entries[1].title.as_deref(), Some("No Artist Here"));
        // #EXTINF は直後の 1 行にだけ付く。
        assert_eq!(p.entries[2].title, None);
    }

    // covers: m3u.textEncodingAndLineEndings
    #[test]
    fn plain_m3u_without_header_and_lone_cr() {
        let p = unix("a.mp3\rb.mp3\n  c.mp3  \n");
        assert_eq!(
            paths(&p),
            vec![
                "/music/lists/a.mp3",
                "/music/lists/b.mp3",
                "/music/lists/c.mp3"
            ]
        );
    }

    #[test]
    fn extinf_attributes_and_fractional_seconds() {
        let p = unix("#EXTINF:12.6 tvg-name=\"a, b\",Artist - Title - Remix\nx.mp3\n");
        let e = &p.entries[0];
        assert_eq!(e.duration_secs, Some(13));
        assert_eq!(e.artist.as_deref(), Some("Artist"));
        assert_eq!(e.title.as_deref(), Some("Title - Remix"));
    }

    // covers: m3u.acceptedTrackLocations, m3u.unusableEntriesAreReported
    #[test]
    fn urls_are_skipped_and_file_urls_are_decoded() {
        let p = unix(
            "http://radio.example/stream\nHTTPS://x.example/a.mp3\n\
             file:///music/A%20B/%E6%9B%B2.mp3\nfile://localhost/music/c.mp3\n",
        );
        assert_eq!(
            p.skipped_urls,
            vec!["http://radio.example/stream", "HTTPS://x.example/a.mp3"]
        );
        assert_eq!(paths(&p), vec!["/music/A B/曲.mp3", "/music/c.mp3"]);
    }

    #[test]
    fn plain_paths_are_not_percent_decoded() {
        let p = unix("100%25 hits.mp3\n");
        assert_eq!(paths(&p), vec!["/music/lists/100%25 hits.mp3"]);
    }

    // covers: m3u.acceptedTrackLocations
    #[test]
    fn windows_paths_on_windows() {
        let p = parse_str(
            "C:\\Music\\a.mp3\nd:/Music/b.mp3\nArtist\\Album\\c.mp3\n..\\up.mp3\n\
             \\Root\\d.mp3\n\\\\nas\\share\\e.mp3\nfile:///C:/Music/A%20B.mp3\n\
             file://nas/share/f.mp3\n\\\\?\\C:\\Long\\g.mp3\n\\\\?\\UNC\\nas\\share\\h.mp3\n",
            "E:\\Lists",
            PathFlavor::Windows,
        );
        assert_eq!(
            paths(&p),
            vec![
                "C:\\Music\\a.mp3",
                "D:\\Music\\b.mp3",
                "E:\\Lists\\Artist\\Album\\c.mp3",
                "E:\\up.mp3",
                "E:\\Root\\d.mp3",
                "\\\\nas\\share\\e.mp3",
                "C:\\Music\\A B.mp3",
                "\\\\nas\\share\\f.mp3",
                "C:\\Long\\g.mp3",
                "\\\\nas\\share\\h.mp3",
            ]
        );
    }

    // covers: m3u.acceptedTrackLocations
    #[test]
    fn windows_relative_backslashes_on_unix() {
        let p = unix("Artist\\Album\\c.mp3\n..\\..\\x.mp3\n");
        assert_eq!(paths(&p), vec!["/music/lists/Artist/Album/c.mp3", "/x.mp3"]);
    }

    #[test]
    fn dot_dot_does_not_escape_root() {
        let p = unix("../../../../a.mp3\n");
        assert_eq!(paths(&p), vec!["/a.mp3"]);
    }

    // covers: m3u.textEncodingAndLineEndings
    #[test]
    fn decode_utf8_with_bom_and_crlf() {
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice("#EXTM3U\r\n曲.mp3\r\n".as_bytes());
        let (s, enc) = decode_bytes(&bytes);
        assert_eq!(enc, "UTF-8");
        assert!(s.starts_with("#EXTM3U"));
        let p = unix(&s);
        assert_eq!(paths(&p), vec!["/music/lists/曲.mp3"]);
    }

    // covers: m3u.textEncodingAndLineEndings
    #[test]
    fn decode_shift_jis_and_latin1_fallbacks() {
        let (sjis, _, _) = encoding_rs::SHIFT_JIS.encode("音楽\\曲.mp3");
        let (s, enc) = decode_bytes(&sjis);
        assert_eq!(enc, "Shift_JIS");
        assert_eq!(s, "音楽\\曲.mp3");

        // Shift_JIS として正しくない (0xE9 の後ろが改行) → Windows-1252。
        let (s, enc) = decode_bytes(b"Caf\xe9\n");
        assert_eq!(enc, "windows-1252");
        assert_eq!(s, "Café\n");
    }

    // covers: m3u.textEncodingAndLineEndings
    #[test]
    fn decode_utf16_with_bom() {
        let mut bytes = vec![0xFF, 0xFE];
        for u in "a.mp3".encode_utf16() {
            bytes.extend_from_slice(&u.to_le_bytes());
        }
        let (s, enc) = decode_bytes(&bytes);
        assert_eq!(enc, "UTF-16LE");
        assert_eq!(s, "a.mp3");
    }

    #[test]
    fn bom_inside_text_is_ignored() {
        let p = unix("\u{feff}#EXTM3U\na.mp3\n");
        assert_eq!(paths(&p), vec!["/music/lists/a.mp3"]);
    }

    // covers: m3u.acceptedTrackLocations
    #[test]
    fn parse_file_resolves_against_its_folder() {
        let dir = tempfile::tempdir().unwrap();
        let list = dir.path().join("set.m3u8");
        std::fs::write(&list, "#EXTM3U\nsub/a.flac\n").unwrap();
        let p = parse_file(&list).unwrap();
        let expected = dir.path().join("sub").join("a.flac");
        assert_eq!(paths(&p), vec![expected.to_string_lossy().as_ref()]);
    }
}

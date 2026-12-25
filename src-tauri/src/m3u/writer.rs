//! M3U8 の書き出し (DB に触れない純粋な処理)。
//!
//! - UTF-8 (BOM なし)・改行は LF。先頭に `#EXTM3U`、プレイリスト名を `#PLAYLIST:` で書く。
//! - 各曲は `#EXTINF:<秒>,<アーティスト> - <曲名>` とパスの 2 行。長さ不明は `-1`、
//!   アーティストが空なら曲名だけ、曲名が空ならファイル名 (拡張子なし)。
//! - パス: [`PathMode::Absolute`] は曲の絶対パスそのまま。[`PathMode::Relative`] は書き出し先フォルダからの
//!   相対パスを `/` 区切りで書く (Windows / macOS / Linux のプレーヤーがどれも読める区切り)。
//!   ドライブ (Windows) や UNC 共有が書き出し先と違う曲は相対パスにできないので、その曲だけ絶対パスで書く。

use super::{join_path, root_key, split_path, PathFlavor};

/// パスの書き方。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathMode {
    Absolute,
    Relative,
}

/// 書き出す 1 曲。
#[derive(Debug, Clone, Default)]
pub struct WriteEntry<'a> {
    /// 曲ファイルの絶対パス。
    pub path: &'a str,
    pub duration_ms: Option<i64>,
    pub artist: Option<&'a str>,
    pub title: Option<&'a str>,
}

/// 書き出した結果のテキストと、相対パスにできず絶対パスで書いた曲の数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Written {
    pub text: String,
    pub absolute_fallbacks: usize,
}

/// 改行や制御文字を空白にして 1 行に収める (M3U は行単位なので、名前の改行で壊れないように)。
fn one_line(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_string()
}

/// パスの最後の要素から拡張子を除いたもの。
fn file_stem(path: &str) -> &str {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    match name.rfind('.') {
        Some(i) if i > 0 => &name[..i],
        _ => name,
    }
}

/// `target` を `base_dir` からの相対パス (`/` 区切り) にする。根が違えば None。
/// Windows は大文字小文字を区別せずに要素を比べる。
pub fn relative_path(target: &str, base_dir: &str, flavor: PathFlavor) -> Option<String> {
    let (t_root, t_parts) = split_path(target, flavor);
    let (b_root, b_parts) = split_path(base_dir, flavor);
    if t_root.is_empty() || root_key(&t_root, flavor) != root_key(&b_root, flavor) {
        return None;
    }
    let same = |a: &String, b: &String| match flavor {
        PathFlavor::Unix => a == b,
        PathFlavor::Windows => a.to_lowercase() == b.to_lowercase(),
    };
    let common = t_parts
        .iter()
        .zip(&b_parts)
        .take_while(|(a, b)| same(a, b))
        .count();
    let mut parts: Vec<String> = Vec::new();
    for _ in common..b_parts.len() {
        parts.push("..".to_string());
    }
    parts.extend(t_parts[common..].iter().cloned());
    if parts.is_empty() {
        return None;
    }
    Some(join_path("", &parts, PathFlavor::Unix))
}

/// M3U8 のテキストを作る。`out_dir` は書き出すファイルのあるフォルダ (相対パスの基点)。
pub fn write_m3u8(
    name: Option<&str>,
    entries: &[WriteEntry<'_>],
    out_dir: &str,
    mode: PathMode,
    flavor: PathFlavor,
) -> Written {
    let mut text = String::from("#EXTM3U\n");
    if let Some(n) = name.map(one_line).filter(|n| !n.is_empty()) {
        text.push_str(&format!("#PLAYLIST:{n}\n"));
    }
    let mut absolute_fallbacks = 0;
    for e in entries {
        let secs = e
            .duration_ms
            .filter(|ms| *ms > 0)
            .map(|ms| (ms + 500) / 1000)
            .unwrap_or(-1);
        let title = e
            .title
            .map(one_line)
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| one_line(file_stem(e.path)));
        let display = match e.artist.map(one_line).filter(|a| !a.is_empty()) {
            Some(a) => format!("{a} - {title}"),
            None => title,
        };
        let path = match mode {
            PathMode::Absolute => e.path.to_string(),
            PathMode::Relative => match relative_path(e.path, out_dir, flavor) {
                Some(rel) => rel,
                None => {
                    absolute_fallbacks += 1;
                    e.path.to_string()
                }
            },
        };
        text.push_str(&format!("#EXTINF:{secs},{display}\n{path}\n"));
    }
    Written {
        text,
        absolute_fallbacks,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::m3u::parser::parse_str;

    fn entry<'a>(
        path: &'a str,
        ms: Option<i64>,
        artist: Option<&'a str>,
        title: Option<&'a str>,
    ) -> WriteEntry<'a> {
        WriteEntry {
            path,
            duration_ms: ms,
            artist,
            title,
        }
    }

    // covers: m3u.exportFileFormat
    #[test]
    fn writes_extinf_and_absolute_paths() {
        let w = write_m3u8(
            Some("Friday\nSet"),
            &[
                entry(
                    "/m/a.flac",
                    Some(245_400),
                    Some("Daft Punk"),
                    Some("One More Time"),
                ),
                entry("/m/b side.mp3", None, None, None),
                entry("/m/c.mp3", Some(1_000), Some(""), Some("Only Title")),
            ],
            "/lists",
            PathMode::Absolute,
            PathFlavor::Unix,
        );
        assert_eq!(
            w.text,
            "#EXTM3U\n#PLAYLIST:Friday Set\n\
             #EXTINF:245,Daft Punk - One More Time\n/m/a.flac\n\
             #EXTINF:-1,b side\n/m/b side.mp3\n\
             #EXTINF:1,Only Title\n/m/c.mp3\n"
        );
        assert_eq!(w.absolute_fallbacks, 0);
    }

    // covers: m3u.exportPathStyles
    #[test]
    fn relative_paths_unix() {
        assert_eq!(
            relative_path("/music/Artist/a.mp3", "/music/lists", PathFlavor::Unix).as_deref(),
            Some("../Artist/a.mp3")
        );
        assert_eq!(
            relative_path("/music/lists/a.mp3", "/music/lists", PathFlavor::Unix).as_deref(),
            Some("a.mp3")
        );
        // 大文字小文字が違えば別のフォルダ (Linux)。
        assert_eq!(
            relative_path("/Music/a.mp3", "/music", PathFlavor::Unix).as_deref(),
            Some("../Music/a.mp3")
        );
    }

    // covers: m3u.exportPathStyles
    #[test]
    fn relative_paths_windows_same_and_different_drive() {
        assert_eq!(
            relative_path(
                "C:\\Music\\Artist\\a.mp3",
                "c:\\music\\Lists",
                PathFlavor::Windows
            )
            .as_deref(),
            Some("../Artist/a.mp3")
        );
        assert_eq!(
            relative_path("D:\\a.mp3", "C:\\Lists", PathFlavor::Windows),
            None
        );
        assert_eq!(
            relative_path(
                "\\\\nas\\share\\x\\a.mp3",
                "\\\\NAS\\share\\y",
                PathFlavor::Windows
            )
            .as_deref(),
            Some("../x/a.mp3")
        );
        assert_eq!(
            relative_path(
                "\\\\nas\\other\\a.mp3",
                "\\\\nas\\share",
                PathFlavor::Windows
            ),
            None
        );
    }

    // covers: m3u.exportPathStyles
    #[test]
    fn relative_mode_falls_back_to_absolute_per_entry() {
        let w = write_m3u8(
            None,
            &[
                entry("E:\\USB\\Music\\a.mp3", Some(60_000), Some("A"), Some("T")),
                entry("C:\\Music\\b.mp3", Some(60_000), Some("B"), Some("U")),
            ],
            "E:\\USB",
            PathMode::Relative,
            PathFlavor::Windows,
        );
        assert_eq!(
            w.text,
            "#EXTM3U\n#EXTINF:60,A - T\nMusic/a.mp3\n#EXTINF:60,B - U\nC:\\Music\\b.mp3\n"
        );
        assert_eq!(w.absolute_fallbacks, 1);
    }

    #[test]
    fn round_trip_through_parser() {
        let w = write_m3u8(
            Some("Set"),
            &[
                entry(
                    "/music/Artist/曲 A.flac",
                    Some(200_000),
                    Some("Artist"),
                    Some("Song"),
                ),
                entry("/other/b.mp3", Some(90_000), None, Some("B")),
            ],
            "/music/lists",
            PathMode::Relative,
            PathFlavor::Unix,
        );
        let p = parse_str(&w.text, "/music/lists", PathFlavor::Unix);
        assert_eq!(p.name.as_deref(), Some("Set"));
        let got: Vec<_> = p
            .entries
            .iter()
            .map(|e| {
                (
                    e.path.as_str(),
                    e.duration_secs,
                    e.artist.as_deref(),
                    e.title.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            got,
            vec![
                (
                    "/music/Artist/曲 A.flac",
                    Some(200),
                    Some("Artist"),
                    Some("Song")
                ),
                ("/other/b.mp3", Some(90), None, Some("B")),
            ]
        );
    }
}

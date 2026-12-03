//! 曲のドラッグアウト: OS に渡すファイルの一覧を決める純粋ロジック (docs/drag-out/design.md §5)。
//!
//! - **ファイルにはアクセスしない** (stat / canonicalize をしない)。DB の値だけで決める。
//! - アプリ内のドロップ先には関係しない (アプリ内へは JS が持つ trackId 列を全部渡す)。
//! - ここにある関数はどの OS でもテストできる形にしている (Windows の `DROPFILES` の組み立て、
//!   GTK の `file://` URI のエンコードを含む)。

use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// OS に渡すファイルの上限 (`FILE_DRAG_MAX`)。アプリ内のドロップ先には上限を掛けない。
pub const FILE_DRAG_MAX: usize = 1000;

/// 1 曲ぶんの、OS ドラッグに載せられるかの判定。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    /// ローカルのファイル (実在は確かめていない)。
    File(PathBuf),
    /// `location_path` が無い / 空 / `file://` 以外の URL / 相対パス / 曲が見つからない。
    NoPath,
    /// DB の `file_exists = 0` (取り込み・ヘルスチェック時点で見つからなかった)。
    KnownMissing,
}

/// DB の 1 行 (`location_path`, `file_exists`) を判定する。ファイルにはアクセスしない。
pub fn classify(location: Option<&str>, file_exists: Option<bool>) -> Entry {
    let Some(raw) = location.map(str::trim).filter(|s| !s.is_empty()) else {
        return Entry::NoPath;
    };
    // `get(..7)`: 7 バイト目が文字の途中 (`C:\音楽\…` など) でも panic しない (`raw[..7]` は panic する)。
    let is_file_url = raw
        .get(..7)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("file://"));
    let path = if is_file_url {
        match url::Url::parse(raw)
            .ok()
            .and_then(|u| u.to_file_path().ok())
        {
            Some(p) => p,
            None => return Entry::NoPath,
        }
    } else if raw.contains("://") {
        // http(s):// のストリームなど。ローカルのファイルではない。
        return Entry::NoPath;
    } else {
        PathBuf::from(raw)
    };
    if !path.is_absolute() {
        return Entry::NoPath;
    }
    if file_exists == Some(false) {
        return Entry::KnownMissing;
    }
    Entry::File(path)
}

/// OS に渡すファイルの一覧と、運べなかった曲の内訳。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Resolved {
    /// 引数の順。重複パスは 1 つにする。最大 `FILE_DRAG_MAX` 件。
    pub files: Vec<PathBuf>,
    pub no_path: u32,
    /// 上限に達した後の曲 (読まずに数えるので、ファイルの有無は区別しない)。
    pub over_cap: u32,
    pub known_missing: u32,
}

/// 判定を引数の順に積み上げる。`push` が `false` を返したら上限に達したので、呼び出し側は読むのをやめ、
/// 残りの曲数を [`Resolver::finish`] に渡す。
#[derive(Debug, Default)]
pub struct Resolver {
    out: Resolved,
    seen: HashSet<PathBuf>,
    cap: usize,
}

impl Resolver {
    pub fn new(cap: usize) -> Self {
        Resolver {
            out: Resolved::default(),
            seen: HashSet::new(),
            cap,
        }
    }

    /// 1 曲ぶんを足す。上限に達していたら `false` (この曲は数えていない)。
    pub fn push(&mut self, entry: Entry) -> bool {
        if self.out.files.len() >= self.cap {
            return false;
        }
        match entry {
            Entry::File(p) => {
                if self.seen.insert(p.clone()) {
                    self.out.files.push(p);
                }
            }
            Entry::NoPath => self.out.no_path = self.out.no_path.saturating_add(1),
            Entry::KnownMissing => {
                self.out.known_missing = self.out.known_missing.saturating_add(1)
            }
        }
        true
    }

    /// `remaining` = 読まなかった曲の数 (上限を超えたぶん)。
    pub fn finish(mut self, remaining: usize) -> Resolved {
        self.out.over_cap = u32::try_from(remaining).unwrap_or(u32::MAX);
        self.out
    }
}

/// 重複を除いた trackId 列 (表示順を保つ)。JS でも保証しているが Rust でも除く。
pub fn dedup_ids(ids: &[i64]) -> Vec<i64> {
    let mut seen = HashSet::with_capacity(ids.len());
    ids.iter().copied().filter(|id| seen.insert(*id)).collect()
}

/// `sizeof(DROPFILES)` (Windows): pFiles u32 + POINT (i32 x 2) + fNC BOOL + fWide BOOL。
pub const DROPFILES_HEADER_LEN: usize = 20;

/// `CF_HDROP` の HGLOBAL の中身: `DROPFILES { pFiles = 20, pt = 0, fNC = 0, fWide = 1 }` の後に
/// NUL 終端の UTF-16LE パスを並べ、最後にもう 1 つ NUL を置く (二重 NUL 終端)。
pub fn build_dropfiles<P: AsRef<Path>>(paths: &[P]) -> Vec<u8> {
    let wide: Vec<Vec<u16>> = paths
        .iter()
        .map(|p| p.as_ref().to_string_lossy().encode_utf16().collect())
        .collect();
    let chars: usize = wide.iter().map(|w| w.len() + 1).sum::<usize>() + 1;
    let mut out = Vec::with_capacity(DROPFILES_HEADER_LEN + chars * 2);
    out.extend_from_slice(&(DROPFILES_HEADER_LEN as u32).to_le_bytes()); // pFiles
    out.extend_from_slice(&0i32.to_le_bytes()); // pt.x
    out.extend_from_slice(&0i32.to_le_bytes()); // pt.y
    out.extend_from_slice(&0i32.to_le_bytes()); // fNC
    out.extend_from_slice(&1i32.to_le_bytes()); // fWide
    for w in &wide {
        for u in w {
            out.extend_from_slice(&u.to_le_bytes());
        }
        out.extend_from_slice(&[0, 0]);
    }
    out.extend_from_slice(&[0, 0]);
    out
}

/// GTK の `text/uri-list` 用の `file://` URI。空白・`#`・`%`・`?`・非 ASCII をパーセントエンコードする
/// (上流の `drag` クレートは `format!("file://{}", ..)` でエンコードしていなかった)。
pub fn file_uri(path: &Path) -> Option<String> {
    url::Url::from_file_path(path).ok().map(String::from)
}

/// 実在確認の結果 (パスの添字ごとに「見つからない」か) を当てて、渡す一覧を絞る。
/// 確認が終わっていない (`None`) か、全部が見つからないときは元の一覧のまま
/// (空の一覧を渡すとドロップ先が「何も無い」ドロップとして扱い、理由が分からなくなるため)。
pub fn filter_missing<'a>(paths: &'a [PathBuf], missing: Option<&[bool]>) -> Vec<&'a PathBuf> {
    let Some(flags) = missing else {
        return paths.iter().collect();
    };
    let kept: Vec<&PathBuf> = paths
        .iter()
        .enumerate()
        .filter(|(i, _)| !flags.get(*i).copied().unwrap_or(false))
        .map(|(_, p)| p)
        .collect();
    if kept.is_empty() {
        paths.iter().collect()
    } else {
        kept
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    const ABS_A: &str = "/music/a.mp3";
    #[cfg(windows)]
    const ABS_A: &str = "C:\\music\\a.mp3";
    #[cfg(unix)]
    const ABS_B: &str = "/music/b.flac";
    #[cfg(windows)]
    const ABS_B: &str = "C:\\music\\b.flac";

    #[test]
    fn classify_paths_and_urls() {
        assert_eq!(classify(None, Some(true)), Entry::NoPath);
        assert_eq!(classify(Some("  "), Some(true)), Entry::NoPath);
        assert_eq!(
            classify(Some("https://example.com/s.mp3"), None),
            Entry::NoPath
        );
        assert_eq!(classify(Some("relative/a.mp3"), None), Entry::NoPath);
        assert_eq!(
            classify(Some(ABS_A), Some(true)),
            Entry::File(PathBuf::from(ABS_A))
        );
        // file_exists が NULL (未確認) はファイルとして扱う。
        assert_eq!(
            classify(Some(ABS_A), None),
            Entry::File(PathBuf::from(ABS_A))
        );
        assert_eq!(classify(Some(ABS_A), Some(false)), Entry::KnownMissing);
    }

    /// 7 バイト目が複数バイト文字の途中に来るパスで panic しない (`C:\\音楽\\…` は Windows でごく普通のパス)。
    #[test]
    fn classify_non_ascii_path_does_not_panic() {
        // "C:\" (3 バイト) + "音" (3 バイト) + "楽" の途中 = 7 バイト目。
        let win = "C:\\音楽\\曲.mp3";
        assert!(!win.is_char_boundary(7));
        #[cfg(windows)]
        assert_eq!(classify(Some(win), Some(true)), Entry::File(PathBuf::from(win)));
        #[cfg(unix)]
        assert_eq!(classify(Some(win), Some(true)), Entry::NoPath); // unix では相対パス
        // "/" + "曲" (3) + "/" + "日" の途中 = 7 バイト目。
        let unix = "/曲/日本語.mp3";
        assert!(!unix.is_char_boundary(7));
        #[cfg(unix)]
        assert_eq!(classify(Some(unix), None), Entry::File(PathBuf::from(unix)));
        #[cfg(windows)]
        assert_eq!(classify(Some(unix), None), Entry::NoPath);
        // 7 バイトより短い。
        assert_eq!(classify(Some("音"), None), Entry::NoPath);
    }

    #[cfg(unix)]
    #[test]
    fn classify_file_url_becomes_path() {
        assert_eq!(
            classify(Some("file:///music/My%20Song%20%231.mp3"), Some(true)),
            Entry::File(PathBuf::from("/music/My Song #1.mp3"))
        );
        assert_eq!(
            classify(Some("FILE:///music/a.mp3"), None),
            Entry::File(PathBuf::from("/music/a.mp3"))
        );
    }

    #[test]
    fn nonexistent_paths_are_still_listed() {
        // ファイルにアクセスしないので、実在しないパスもそのまま一覧に入る。
        let mut r = Resolver::new(FILE_DRAG_MAX);
        #[cfg(unix)]
        let p = "/definitely/not/here/x.mp3";
        #[cfg(windows)]
        let p = "Z:\\definitely\\not\\here\\x.mp3";
        assert!(r.push(classify(Some(p), Some(true))));
        assert_eq!(r.finish(0).files, vec![PathBuf::from(p)]);
    }

    #[test]
    fn resolver_keeps_order_dedups_and_counts() {
        let mut r = Resolver::new(FILE_DRAG_MAX);
        r.push(Entry::File(PathBuf::from(ABS_B)));
        r.push(Entry::NoPath);
        r.push(Entry::File(PathBuf::from(ABS_A)));
        r.push(Entry::File(PathBuf::from(ABS_B))); // 同じパスは 1 つ
        r.push(Entry::KnownMissing);
        let out = r.finish(0);
        assert_eq!(out.files, vec![PathBuf::from(ABS_B), PathBuf::from(ABS_A)]);
        assert_eq!(out.no_path, 1);
        assert_eq!(out.known_missing, 1);
        assert_eq!(out.over_cap, 0);
    }

    #[test]
    fn resolver_stops_at_cap() {
        let mut r = Resolver::new(FILE_DRAG_MAX);
        let total = 1_500usize;
        let mut consumed = 0;
        for i in 0..total {
            #[cfg(unix)]
            let p = format!("/m/{i}.mp3");
            #[cfg(windows)]
            let p = format!("C:\\m\\{i}.mp3");
            if !r.push(Entry::File(PathBuf::from(p))) {
                break;
            }
            consumed += 1;
        }
        // 1,000 件集まったら 1,001 件目は受けない (それ以降は読まない)。
        assert_eq!(consumed, FILE_DRAG_MAX);
        let out = r.finish(total - consumed);
        assert_eq!(out.files.len(), FILE_DRAG_MAX);
        assert_eq!(out.over_cap, 500);
    }

    #[test]
    fn dedup_ids_keeps_first() {
        assert_eq!(dedup_ids(&[3, 1, 3, 2, 1]), vec![3, 1, 2]);
    }

    #[test]
    fn dropfiles_layout() {
        let b = build_dropfiles(&["C:\\a.mp3", "D:\\曲.flac"]);
        assert_eq!(&b[0..4], &20u32.to_le_bytes()); // pFiles
        assert_eq!(&b[4..16], &[0u8; 12]); // pt, fNC
        assert_eq!(&b[16..20], &1i32.to_le_bytes()); // fWide
        let utf16: Vec<u16> = b[20..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        let expect: Vec<u16> = "C:\\a.mp3\0D:\\曲.flac\0\0".encode_utf16().collect();
        assert_eq!(utf16, expect);
    }

    #[test]
    fn dropfiles_empty_is_double_nul() {
        let b = build_dropfiles::<&str>(&[]);
        assert_eq!(b.len(), 22);
        assert_eq!(&b[20..], &[0, 0]);
    }

    #[cfg(unix)]
    #[test]
    fn file_uri_percent_encodes() {
        assert_eq!(
            file_uri(Path::new("/music/My Song #1 100% ?.mp3")).as_deref(),
            Some("file:///music/My%20Song%20%231%20100%25%20%3F.mp3")
        );
        assert_eq!(
            file_uri(Path::new("/曲/あ.mp3")).as_deref(),
            Some("file:///%E6%9B%B2/%E3%81%82.mp3")
        );
        // 相対パスは URI にしない。
        assert_eq!(file_uri(Path::new("a.mp3")), None);
    }

    #[test]
    fn filter_missing_rules() {
        let ps = vec![PathBuf::from(ABS_A), PathBuf::from(ABS_B)];
        assert_eq!(filter_missing(&ps, None).len(), 2);
        assert_eq!(filter_missing(&ps, Some(&[false, true])), vec![&ps[0]]);
        // 全部見つからないときは元のまま。
        assert_eq!(filter_missing(&ps, Some(&[true, true])).len(), 2);
    }
}

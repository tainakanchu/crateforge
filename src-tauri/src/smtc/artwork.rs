//! OS のメディアコントロールに出すジャケット。
//!
//! 画像は画面と同じもの (曲のファイルに埋め込まれたジャケット) を、同じサムネイルのキャッシュ
//! ([`thumb::load`]) から取る。OS には画像の URL を渡すので、今の曲の分だけを
//! `<app_cache_dir>/now-playing-artwork/` にファイルとして置く ([`ArtworkFiles`])。
//! キャッシュのファイルを直接渡さないのは、次の理由による:
//! - 容量の掃除で、表示中のファイルが消えることがある (Windows は表示するときに読みに来る)
//! - 拡張子が `.img` で、形式を拡張子で決める相手が読めない
//! - 透過のある画像は webp で、読めない環境がある
//!
//! 取り出しは裏で行い ([`resolve`])、いつ頼み、結果をどう使うかは [`ArtworkTracker`] が決める。

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use percent_encoding::{percent_encode, AsciiSet, NON_ALPHANUMERIC};
use sha2::{Digest, Sha256};

use crate::artwork::thumb::{self, FileStamp};

/// OS に渡す画像の最大辺 (px)。サムネイルの段階のひとつ。
const EDGE: u32 = 512;

/// 今の曲のジャケットを置くディレクトリ名 (`<app_cache_dir>/now-playing-artwork`)。
const DIR_NAME: &str = "now-playing-artwork";

/// OS に渡す画像。どの OS でも読める JPEG か PNG (透過のある画像)。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OsImage {
    bytes: Vec<u8>,
    ext: &'static str,
}

/// [`resolve`] の結果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// 今は読めない (ファイルが無い・ドライブが外れている・クラウドにだけある)。
    Unavailable,
    /// 前に見たときからファイルが変わっていない。
    Unchanged,
    /// ジャケットが無い (壊れていて読めない場合も)。
    NoArtwork(FileStamp),
    Found(FileStamp, OsImage),
}

/// ジャケットを取り出す依頼。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub id: u64,
    pub path: String,
    /// 前に見たときのファイル。変わっていなければ開かない。
    pub known: Option<FileStamp>,
}

/// 今の曲のジャケットを、いつ取り出し、結果をどう使うかを決める。
///
/// - 曲が変わったら、前の曲のジャケットをすぐ外して取り出しを頼む。
/// - 同じ曲のあいだは、一定の間隔でファイルが変わったかだけを確かめる (再生中の差し替えのため)。
///   読めなくなっても、出しているものは残す。
/// - 頼んだあとで曲が変わったら、その結果は捨てる。
#[derive(Debug, Default)]
pub struct ArtworkTracker {
    /// (曲 ID, ファイルのパス)
    track: Option<(i64, Option<String>)>,
    known: Option<FileStamp>,
    url: Option<String>,
    /// 最後に出した依頼の ID。これと違う結果は捨てる。
    last_id: u64,
    waiting: bool,
    checked_at: Option<Instant>,
}

impl ArtworkTracker {
    /// 今の曲を伝える。取り出しが要るなら依頼を返す。
    pub fn poll(
        &mut self,
        track: Option<(i64, Option<&str>)>,
        now: Instant,
        recheck: Duration,
    ) -> Option<Request> {
        let current = self.track.as_ref().map(|(id, p)| (*id, p.as_deref()));
        if current != track {
            // タグの編集でファイルが移っただけ (同じ曲) なら、出しているものは残して確かめ直す。
            if current.map(|(id, _)| id) != track.map(|(id, _)| id) {
                self.known = None;
                self.url = None;
            }
            self.track = track.map(|(id, p)| (id, p.map(str::to_string)));
            self.last_id += 1;
            self.waiting = false;
            self.checked_at = None;
        }
        let path = track?.1?;
        let due = self
            .checked_at
            .is_none_or(|at| now.saturating_duration_since(at) >= recheck);
        if self.waiting || !due {
            return None;
        }
        self.last_id += 1;
        self.waiting = true;
        self.checked_at = Some(now);
        Some(Request {
            id: self.last_id,
            path: path.to_string(),
            known: self.known,
        })
    }

    /// 取り出しの結果を受け取る。`publish` は画像を置いて URL を返す (今の曲の結果のときだけ呼ぶ)。
    pub fn accept(
        &mut self,
        id: u64,
        answer: Answer,
        publish: impl FnOnce(&OsImage) -> Option<String>,
    ) {
        if id != self.last_id {
            return;
        }
        self.waiting = false;
        match answer {
            Answer::Unavailable | Answer::Unchanged => {}
            Answer::NoArtwork(stamp) => {
                self.known = Some(stamp);
                self.url = None;
            }
            Answer::Found(stamp, image) => {
                self.known = Some(stamp);
                self.url = publish(&image);
            }
        }
    }

    /// OS に出すジャケットの URL。無ければ (まだ取り出せていなければ) `None`。
    pub fn url(&self) -> Option<&str> {
        self.url.as_deref()
    }
}

/// `path` のジャケットを取り出す。ファイルを読む処理はブロッキング用スレッドで動く。
pub async fn resolve(path: String, known: Option<FileStamp>, thumb_dir: PathBuf) -> Answer {
    let p = path.clone();
    let stamp = crate::rt::spawn_blocking(move || {
        let p = Path::new(&p);
        // クラウドにだけあるファイルは、ジャケットのためにダウンロードさせない。
        if crate::library::tag_recheck::is_cloud_only(p) {
            None
        } else {
            FileStamp::of(p)
        }
    })
    .await
    .ok()
    .flatten();
    let Some(stamp) = stamp else {
        return Answer::Unavailable;
    };
    if known == Some(stamp) {
        return Answer::Unchanged;
    }
    let Some((bytes, _)) = thumb::load(path, Some(EDGE), Some(thumb_dir)).await else {
        return Answer::NoArtwork(stamp);
    };
    match crate::rt::spawn_blocking(move || to_os_image(bytes)).await {
        Ok(Some(image)) => Answer::Found(stamp, image),
        _ => Answer::NoArtwork(stamp),
    }
}

/// サムネイルを OS に渡せる形にする。JPEG はそのまま、それ以外 (webp) は PNG にする。
/// 読めない画像 (サムネイルを作れず原本が返ったもの) は `None`。
fn to_os_image(bytes: Vec<u8>) -> Option<OsImage> {
    let img = crate::artwork::decode_image(&bytes)?;
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some(OsImage { bytes, ext: "jpg" });
    }
    let mut out = std::io::Cursor::new(Vec::new());
    crate::artwork::shrink_to(img, EDGE)
        .write_to(&mut out, image::ImageFormat::Png)
        .ok()?;
    Some(OsImage {
        bytes: out.into_inner(),
        ext: "png",
    })
}

/// OS に渡す画像ファイルの置き場。
pub struct ArtworkFiles {
    dir: PathBuf,
    last: Option<PathBuf>,
}

impl ArtworkFiles {
    pub fn new(app_cache_dir: &Path) -> Self {
        Self {
            dir: app_cache_dir.join(DIR_NAME),
            last: None,
        }
    }

    /// 画像を置いて、そのパスを返す。名前は中身で決めるので、同じ画像なら URL も同じになる
    /// (URL ごとに画像を覚える相手に、古い画像を出させない)。
    /// 1 つ前の画像はまだ読まれているかもしれないので残し、それより前のものは消す。
    pub fn publish(&mut self, image: &OsImage) -> std::io::Result<PathBuf> {
        let hash = Sha256::digest(&image.bytes);
        let name: String = hash.iter().take(16).map(|b| format!("{b:02x}")).collect();
        let file = self.dir.join(format!("{name}.{}", image.ext));
        if !file.is_file() {
            thumb::write_atomic(&file, &image.bytes)?;
        }
        if let Ok(entries) = std::fs::read_dir(&self.dir) {
            for old in entries.flatten().map(|e| e.path()) {
                if old != file && Some(&old) != self.last.as_ref() {
                    let _ = std::fs::remove_file(old);
                }
            }
        }
        self.last = Some(file.clone());
        Ok(file)
    }
}

/// 画像ファイルのパスから、souvlaki の `cover_url` に渡す URL を作る。
///
/// - Windows: souvlaki は `file://` を外した残りをそのまま WinRT の `GetFileFromPathAsync` に渡す。
///   エンコードを戻さないので普通のパスのまま付ける。区切りは `\` だけで、`\\?\` は受け付けない。
/// - それ以外: 普通の `file:///...`。macOS の `NSURL` はエンコードしていない文字があると読めない。
pub fn cover_url(path: &Path, windows: bool) -> String {
    /// パスにそのまま書ける文字以外。
    const ESCAPE: &AsciiSet = &NON_ALPHANUMERIC
        .remove(b'/')
        .remove(b'-')
        .remove(b'.')
        .remove(b'_')
        .remove(b'~');

    if !windows {
        let encoded = percent_encode(path.as_os_str().as_encoded_bytes(), ESCAPE);
        return format!("file://{encoded}");
    }
    let path = path.to_string_lossy().replace('/', "\\");
    let path = if let Some(unc) = path.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else {
        path.strip_prefix(r"\\?\").unwrap_or(&path).to_string()
    };
    format!("file://{path}")
}

#[cfg(test)]
mod tests {
    use super::*;

    const RECHECK: Duration = Duration::from_secs(10);

    fn stamp(len: usize) -> FileStamp {
        let f = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(f.path(), vec![0u8; len]).unwrap();
        FileStamp::of(f.path()).unwrap()
    }

    fn image(tag: u8) -> OsImage {
        OsImage {
            bytes: vec![0xFF, 0xD8, 0xFF, tag],
            ext: "jpg",
        }
    }

    fn encoded(color: image::ColorType, format: image::ImageFormat) -> Vec<u8> {
        let img = image::DynamicImage::new(700, 350, color);
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, format).unwrap();
        out.into_inner()
    }

    #[test]
    fn unix_url_is_percent_encoded() {
        let url = |p: &str| cover_url(Path::new(p), false);
        assert_eq!(url("/home/dj/a-b_c.jpg"), "file:///home/dj/a-b_c.jpg");
        assert_eq!(
            url("/Users/D J/100% #1 [mix]?.jpg"),
            "file:///Users/D%20J/100%25%20%231%20%5Bmix%5D%3F.jpg"
        );
        assert_eq!(url("/音/a.jpg"), "file:///%E9%9F%B3/a.jpg");
    }

    #[test]
    fn windows_url_keeps_the_plain_path() {
        let url = |p: &str| cover_url(Path::new(p), true);
        assert_eq!(
            url(r"C:\Users\音楽 太郎\100% #1\a.jpg"),
            r"file://C:\Users\音楽 太郎\100% #1\a.jpg"
        );
        assert_eq!(url("C:/Users/dj/a.jpg"), r"file://C:\Users\dj\a.jpg");
        assert_eq!(url(r"\\?\C:\Users\a.jpg"), r"file://C:\Users\a.jpg");
        assert_eq!(url(r"\\?\UNC\nas\x\a.jpg"), r"file://\\nas\x\a.jpg");
        assert_eq!(url(r"\\nas\x\a.jpg"), r"file://\\nas\x\a.jpg");
    }

    #[test]
    fn extracts_once_per_track_and_only_rechecks_later() {
        let t0 = Instant::now();
        let mut tr = ArtworkTracker::default();
        let track = Some((1, Some("/a.flac")));
        let req = tr.poll(track, t0, RECHECK).unwrap();
        assert_eq!((req.path.as_str(), req.known), ("/a.flac", None));
        // 待っているあいだは、間隔が過ぎても重ねて頼まない。
        assert_eq!(tr.poll(track, t0 + RECHECK * 3, RECHECK), None);

        let s = stamp(1);
        tr.accept(req.id, Answer::Found(s, image(1)), |_| Some("u1".into()));
        assert_eq!(tr.url(), Some("u1"));
        assert_eq!(tr.poll(track, t0 + RECHECK / 2, RECHECK), None);

        // 間隔が過ぎたら、前に見たファイルを添えて確かめる。変わっていなければそのまま。
        let req = tr.poll(track, t0 + RECHECK, RECHECK).unwrap();
        assert_eq!(req.known, Some(s));
        tr.accept(req.id, Answer::Unchanged, |_| unreachable!());
        assert_eq!(tr.url(), Some("u1"));

        // 差し替え・削除が反映される。読めなくなっただけなら残す。
        let req = tr.poll(track, t0 + RECHECK * 2, RECHECK).unwrap();
        tr.accept(req.id, Answer::Found(stamp(2), image(2)), |_| {
            Some("u2".into())
        });
        assert_eq!(tr.url(), Some("u2"));
        let req = tr.poll(track, t0 + RECHECK * 3, RECHECK).unwrap();
        tr.accept(req.id, Answer::Unavailable, |_| unreachable!());
        assert_eq!(tr.url(), Some("u2"));
        let req = tr.poll(track, t0 + RECHECK * 4, RECHECK).unwrap();
        tr.accept(req.id, Answer::NoArtwork(stamp(3)), |_| unreachable!());
        assert_eq!(tr.url(), None);
    }

    #[test]
    fn track_change_clears_and_discards_late_results() {
        let t0 = Instant::now();
        let mut tr = ArtworkTracker::default();
        let first = tr.poll(Some((1, Some("/a"))), t0, RECHECK).unwrap();
        tr.accept(first.id, Answer::Found(stamp(1), image(1)), |_| {
            Some("a".into())
        });
        let second = tr.poll(Some((2, Some("/b"))), t0, RECHECK).unwrap();
        assert_eq!((tr.url(), second.known), (None, None));

        // 2 曲目の結果が届く前に 3 曲目へ移った。
        let third = tr.poll(Some((3, Some("/c"))), t0, RECHECK).unwrap();
        tr.accept(
            second.id,
            Answer::Found(stamp(2), image(2)),
            |_| unreachable!(),
        );
        assert_eq!(tr.url(), None);
        tr.accept(third.id, Answer::Found(stamp(3), image(3)), |_| {
            Some("c".into())
        });
        assert_eq!(tr.url(), Some("c"));

        // 停止したら外す。同じ曲に戻れば取り出し直す。
        assert_eq!(tr.poll(None, t0, RECHECK), None);
        assert_eq!(tr.url(), None);
        assert!(tr.poll(Some((3, Some("/c"))), t0, RECHECK).is_some());
    }

    #[test]
    fn moved_file_keeps_the_artwork_and_missing_path_asks_nothing() {
        let t0 = Instant::now();
        let mut tr = ArtworkTracker::default();
        assert_eq!(tr.poll(Some((1, None)), t0, RECHECK), None);
        let req = tr.poll(Some((1, Some("/old"))), t0, RECHECK).unwrap();
        let s = stamp(1);
        tr.accept(req.id, Answer::Found(s, image(1)), |_| Some("u".into()));
        let req = tr.poll(Some((1, Some("/new"))), t0, RECHECK).unwrap();
        assert_eq!((req.path.as_str(), req.known), ("/new", Some(s)));
        assert_eq!(tr.url(), Some("u"));
    }

    #[test]
    fn os_image_is_jpeg_or_png() {
        use image::{ColorType, ImageFormat};
        let jpeg = encoded(ColorType::Rgb8, ImageFormat::Jpeg);
        assert_eq!(
            to_os_image(jpeg.clone()),
            Some(OsImage {
                bytes: jpeg,
                ext: "jpg"
            })
        );
        let png = to_os_image(encoded(ColorType::Rgba8, ImageFormat::WebP)).unwrap();
        assert_eq!(png.ext, "png");
        let img = image::load_from_memory(&png.bytes).unwrap();
        assert_eq!((img.width(), img.height()), (512, 256));
        assert_eq!(to_os_image(b"broken".to_vec()), None);
    }

    #[test]
    fn publish_reuses_names_and_keeps_only_the_previous_file() {
        let tmp = tempfile::tempdir().unwrap();
        let mut files = ArtworkFiles::new(tmp.path());
        let a = files.publish(&image(1)).unwrap();
        assert_eq!(std::fs::read(&a).unwrap(), image(1).bytes);
        assert_eq!(files.publish(&image(1)).unwrap(), a);
        let b = files.publish(&image(2)).unwrap();
        assert!(a.is_file() && b.is_file());
        let c = files.publish(&image(3)).unwrap();
        assert!(!a.exists() && b.is_file() && c.is_file());
    }

    #[test]
    fn resolve_skips_unchanged_and_missing_files() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("no-art.wav");
        std::fs::write(&path, b"not audio").unwrap();
        let path = path.to_string_lossy().to_string();
        let run = |path: &str, known| {
            crate::rt::block_on(resolve(path.to_string(), known, tmp.path().join("thumbs")))
        };
        let Answer::NoArtwork(s) = run(&path, None) else {
            panic!("expected no artwork");
        };
        assert_eq!(run(&path, Some(s)), Answer::Unchanged);
        assert_eq!(run("/no/such/file.flac", Some(s)), Answer::Unavailable);
    }
}

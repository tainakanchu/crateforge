//! 曲のドラッグアウト (OS のファイルドラッグ)。docs/drag-out/design.md。
//!
//! - `paths`: OS に渡すファイルの一覧 (純粋ロジック。ファイルにはアクセスしない)。
//! - `windows` / `macos` / `gtk`: 各 OS でドラッグを始める実装。`drag` クレート 2.1.1
//!   (Copyright 2023 CrabNebula Ltd., Apache-2.0 OR MIT。`third_party/drag/`) のコードを取り込んで直したもの。
//!
//! 状態の約束 (design §5 / §7.1):
//! - ドラッグ中かどうかは [`ACTIVE`] が正 (`is_drag_active`)。どの経路でも [`EndNotifier`] が戻す。
//! - JS への通知は 1 本の転送スレッドから `Channel::send` する (= メインスレッド以外から。イベントループの
//!   キューを通るので、自己ドロップでは wry の drop イベント → `Ended` の順に JS へ届く)。
//!
//! 規則: このモジュールは panic しない (`unwrap` / `expect` / 添字アクセスを置かない)。
//! Windows の wndproc や COM / AppKit のコールバックの中の panic はプロセスを abort させるため。

pub mod paths;

#[cfg(target_os = "windows")]
pub mod windows;

#[cfg(target_os = "macos")]
pub mod macos;

#[cfg(any(
    target_os = "linux",
    target_os = "dragonfly",
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "openbsd"
))]
pub mod gtk;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

use serde::Serialize;

/// JS (Channel) へ送るドラッグの状態。`src/lib/selfDrag.ts` の `DragOutEvent` と対応。
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum DragOutEvent {
    #[serde(rename_all = "camelCase")]
    Started {
        file_count: u32,
        no_path: u32,
        over_cap: u32,
        known_missing: u32,
    },
    #[serde(rename_all = "camelCase")]
    NotStarted {
        /// `noLocalFiles` / `buttonReleased` / `busy` / `error`
        reason: &'static str,
        message: Option<String>,
    },
    /// 実在確認の結果 (外へ運ぶ一覧のうち見つからないファイルの数)。
    Missing { count: u32 },
    /// `dropped` / `cancel`
    Ended { result: &'static str },
}

pub type EventSink = Sender<DragOutEvent>;

static ACTIVE: AtomicBool = AtomicBool::new(false);

pub fn is_active() -> bool {
    ACTIVE.load(Ordering::SeqCst)
}

/// [`ACTIVE`] を持つ。落とすと必ず `false` に戻す (どの失敗の経路でも)。
#[derive(Debug)]
pub struct ActiveGuard(());

impl ActiveGuard {
    pub fn try_acquire() -> Option<ActiveGuard> {
        ACTIVE
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .ok()
            .map(|_| ActiveGuard(()))
    }
}

impl Drop for ActiveGuard {
    fn drop(&mut self) {
        ACTIVE.store(false, Ordering::SeqCst);
    }
}

/// ドラッグの終わりを 1 回だけ知らせる: [`ACTIVE`] を戻して **から** `Ended` を送る。
/// `finish` を呼ばずに落とされた場合 (OS がコールバックを呼ばずにソースを捨てたなど) は `cancel` として送る。
#[derive(Debug)]
pub struct EndNotifier {
    guard: Option<ActiveGuard>,
    sink: EventSink,
    done: bool,
}

impl EndNotifier {
    pub fn new(guard: ActiveGuard, sink: EventSink) -> Self {
        EndNotifier {
            guard: Some(guard),
            sink,
            done: false,
        }
    }

    pub fn finish(&mut self, dropped: bool) {
        if self.done {
            return;
        }
        self.done = true;
        drop(self.guard.take());
        let _ = self.sink.send(DragOutEvent::Ended {
            result: if dropped { "dropped" } else { "cancel" },
        });
    }

    /// ドラッグを始められなかった (ボタンが離されていた・OS の呼び出しが失敗した)。
    pub fn not_started(&mut self, reason: &'static str, message: Option<String>) {
        if self.done {
            return;
        }
        self.done = true;
        drop(self.guard.take());
        let _ = self.sink.send(DragOutEvent::NotStarted { reason, message });
    }
}

impl Drop for EndNotifier {
    fn drop(&mut self) {
        self.finish(false);
    }
}

/// 実在確認の結果。パスの添字ごとに「見つからない」か。確認が終わるまでは `None`。
pub type MissingFlags = Arc<Mutex<Option<Vec<bool>>>>;

pub fn read_missing(flags: &MissingFlags) -> Option<Vec<bool>> {
    flags.lock().ok().and_then(|g| g.clone())
}

/// ドラッグ画像。JS が描いた PNG (無ければ組み込みのアイコン)。
#[derive(Debug, Clone)]
pub struct DragImage {
    pub png: Vec<u8>,
    /// Windows: `png` をワーカーでデコードした画素 (幅, 高さ, 乗算済み BGRA)。UI スレッドでは包むだけにする。
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    pub bgra: Option<(u32, u32, Vec<u8>)>,
}

impl DragImage {
    /// ワーカーで呼ぶ。`png` が無い / 空なら組み込みのアイコン。Windows は画素へのデコードもここで済ませる。
    pub fn prepare(png: Option<Vec<u8>>) -> Self {
        let png = png
            .filter(|p| !p.is_empty())
            .unwrap_or_else(|| FALLBACK_ICON_PNG.to_vec());
        let bgra = if cfg!(target_os = "windows") {
            png_to_premultiplied_bgra(&png).or_else(|| png_to_premultiplied_bgra(FALLBACK_ICON_PNG))
        } else {
            None
        };
        DragImage { png, bgra }
    }
}

/// JS の画像が無い / 読めないときの画像。
pub const FALLBACK_ICON_PNG: &[u8] = include_bytes!("../../icons/64x64.png");

/// UI スレッドに渡す、ドラッグを始めるのに要るものすべて (ワーカーで組み立てる)。
pub struct DragJob {
    /// OS に渡すファイル (引数の順)。
    pub files: Vec<PathBuf>,
    /// Windows: `files` の `DROPFILES` (ワーカーで組み立て済み)。
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    pub hdrop: Vec<u8>,
    pub image: DragImage,
    pub missing: MissingFlags,
    pub end: EndNotifier,
}

/// PNG を Windows の `CreateBitmap` 用の画素 (乗算済みアルファの BGRA、上から下) に直す。
/// 大きすぎる画像 (> 256 px) は使わない。
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub fn png_to_premultiplied_bgra(png: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let img = image::load_from_memory_with_format(png, image::ImageFormat::Png).ok()?;
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    if w == 0 || h == 0 || w > 256 || h > 256 {
        return None;
    }
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    for px in rgba.pixels() {
        let [r, g, b, a] = px.0;
        let pm = |c: u8| ((c as u32 * a as u32 + 127) / 255) as u8;
        out.extend_from_slice(&[pm(b), pm(g), pm(r), a]);
    }
    Some((w, h, out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_serialize_for_js() {
        let s = serde_json::to_value(DragOutEvent::Started {
            file_count: 3,
            no_path: 1,
            over_cap: 0,
            known_missing: 2,
        })
        .unwrap();
        assert_eq!(
            s,
            serde_json::json!({ "kind": "started", "fileCount": 3, "noPath": 1, "overCap": 0, "knownMissing": 2 })
        );
        let s = serde_json::to_value(DragOutEvent::NotStarted {
            reason: "noLocalFiles",
            message: None,
        })
        .unwrap();
        assert_eq!(
            s,
            serde_json::json!({ "kind": "notStarted", "reason": "noLocalFiles", "message": null })
        );
        let s = serde_json::to_value(DragOutEvent::Ended { result: "dropped" }).unwrap();
        assert_eq!(
            s,
            serde_json::json!({ "kind": "ended", "result": "dropped" })
        );
        let s = serde_json::to_value(DragOutEvent::Missing { count: 4 }).unwrap();
        assert_eq!(s, serde_json::json!({ "kind": "missing", "count": 4 }));
    }

    // ACTIVE はプロセス全体で 1 つなので、触るテストはこの 1 つにまとめる。
    #[test]
    fn active_guard_and_end_notifier() {
        let g = ActiveGuard::try_acquire().expect("free");
        assert!(is_active());
        assert!(ActiveGuard::try_acquire().is_none(), "二重開始は取れない");
        let (tx, rx) = std::sync::mpsc::channel();
        let mut end = EndNotifier::new(g, tx);
        end.finish(true);
        assert!(!is_active(), "Ended を送る前に ACTIVE を戻す");
        end.finish(false); // 2 回目は何もしない
        drop(end);
        let got: Vec<_> = rx.try_iter().collect();
        assert_eq!(got, vec![DragOutEvent::Ended { result: "dropped" }]);

        // finish を呼ばずに落とされたら cancel。
        let (tx, rx) = std::sync::mpsc::channel();
        drop(EndNotifier::new(
            ActiveGuard::try_acquire().expect("free"),
            tx,
        ));
        assert!(!is_active());
        assert_eq!(
            rx.try_iter().collect::<Vec<_>>(),
            vec![DragOutEvent::Ended { result: "cancel" }]
        );

        // 始められなかったときは NotStarted だけ (Ended は送らない)。
        let (tx, rx) = std::sync::mpsc::channel();
        let mut end = EndNotifier::new(ActiveGuard::try_acquire().expect("free"), tx);
        end.not_started("buttonReleased", None);
        drop(end);
        assert!(!is_active());
        assert_eq!(
            rx.try_iter().collect::<Vec<_>>(),
            vec![DragOutEvent::NotStarted {
                reason: "buttonReleased",
                message: None
            }]
        );
    }

    #[test]
    fn fallback_icon_decodes() {
        let (w, h, px) = png_to_premultiplied_bgra(FALLBACK_ICON_PNG).expect("icon");
        assert_eq!((w, h), (64, 64));
        assert_eq!(px.len(), 64 * 64 * 4);
    }
}

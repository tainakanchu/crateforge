//! macOS: AppKit のドラッグセッション (`beginDraggingSessionWithItems:event:source:`)。
//! docs/drag-out/design.md §3.2。**実機で未確認** (開発環境に macOS が無い)。上流にできるだけ近い形にしている。
//!
//! 由来: `drag` 2.1.1 (Copyright 2023 CrabNebula Ltd., SPDX: Apache-2.0 OR MIT。`third_party/drag/`)
//! の `src/platform_impl/macos/mod.rs`。主な変更:
//! - `expect` (`window()` / `contentView()` / `NSImage` / `NSEvent`) を `Result` に直した。
//! - 許可する操作は Copy のみ (`DragMode` を使わず固定)。
//! - 終了時のコールバックの代わりに [`EndNotifier`] を ivar に持つ (`endedAtPoint` で `finish`。
//!   AppKit がコールバックを呼ばずにソースを解放した場合も、ivar の Drop で `cancel` を送る)。
//!   カーソル位置 (`core-graphics` の `CGDisplay`) は使わないので外した。データプロバイダ (`DragItem::Data`) も外した。
//! - パスは呼び出し側 (DB) のものをそのまま使う。
//! - ドラッグ画像の大きさを 64×64 pt に決める (`setSize`。上流は画素数のままで、Retina では 2 倍に出ていた)。
//!
//! `beginDraggingSessionWithItems` はすぐ戻り、ドラッグは AppKit のトラッキングループで進む (tao のハンドラの外)。
//! 規則: panic しない。

use std::cell::RefCell;

use objc2::{
    define_class, msg_send,
    rc::Retained,
    runtime::{NSObject, NSObjectProtocol, ProtocolObject},
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly,
};
use objc2_app_kit::{
    NSApp, NSDragOperation, NSDraggingContext, NSDraggingItem, NSDraggingSession, NSDraggingSource,
    NSEvent, NSEventModifierFlags, NSEventType, NSImage, NSView,
};
use objc2_foundation::{NSData, NSMutableArray, NSPoint, NSRect, NSSize, NSString, NSURL};

use super::{DragJob, EndNotifier, FALLBACK_ICON_PNG};

/// ドラッグ画像の大きさ (ポイント)。JS の `dragImage.ts` の `SIZE_CSS` と同じ。
const DRAG_IMAGE_PT: f64 = 64.0;

struct SourceIvars {
    end: RefCell<Option<EndNotifier>>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "CrateforgeDragOutSource"]
    #[ivars = SourceIvars]
    struct DragOutSource;

    unsafe impl NSObjectProtocol for DragOutSource {}

    unsafe impl NSDraggingSource for DragOutSource {
        #[unsafe(method(draggingSession:sourceOperationMaskForDraggingContext:))]
        unsafe fn source_operation_mask(
            &self,
            session: &NSDraggingSession,
            _context: NSDraggingContext,
        ) -> NSDragOperation {
            session.setAnimatesToStartingPositionsOnCancelOrFail(true);
            // コピーのみ (移動はさせない)。
            NSDragOperation::Copy
        }

        #[unsafe(method(draggingSession:endedAtPoint:operation:))]
        unsafe fn ended(
            &self,
            _session: &NSDraggingSession,
            _ended_at_point: NSPoint,
            operation: NSDragOperation,
        ) {
            if let Ok(mut slot) = self.ivars().end.try_borrow_mut() {
                if let Some(mut end) = slot.take() {
                    end.finish(operation != NSDragOperation::None);
                }
            }
        }
    }
);

impl DragOutSource {
    fn new(end: EndNotifier, mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(SourceIvars {
            end: RefCell::new(Some(end)),
        });
        unsafe { msg_send![super(this), init] }
    }
}

/// メインスレッド (`run_on_main_thread` の中) で呼ぶ。`ns_view` は Tauri の `Window::ns_view()`。
pub fn start(ns_view: *mut std::ffi::c_void, job: DragJob) {
    let DragJob {
        files,
        image,
        mut end,
        ..
    } = job;
    let Some(mtm) = MainThreadMarker::new() else {
        end.not_started("error", Some("not on the main thread".into()));
        return;
    };
    if ns_view.is_null() {
        end.not_started("error", Some("no NSView".into()));
        return;
    }
    // SAFETY: Tauri が返した、このウィンドウの NSView (メインスレッドで使う)。
    let ns_view: &NSView = unsafe { &*(ns_view as *const NSView) };
    let Some(window) = ns_view.window() else {
        end.not_started("error", Some("no NSWindow".into()));
        return;
    };
    let Some(content_view) = window.contentView() else {
        end.not_started("error", Some("no contentView".into()));
        return;
    };

    // ボタンが離されていたら始めない (design §3.3)。bit 0 = 左ボタン。
    if NSEvent::pressedMouseButtons() & 1 == 0 {
        end.not_started("buttonReleased", None);
        return;
    }

    let current_position: NSPoint = window.mouseLocationOutsideOfEventStream();

    let make_image = |bytes: &[u8]| {
        let data = NSData::with_bytes(bytes);
        NSImage::initWithData(NSImage::alloc(), &data)
    };
    let Some(img) = make_image(&image.png).or_else(|| make_image(FALLBACK_ICON_PNG)) else {
        end.not_started("error", Some("NSImage".into()));
        return;
    };
    // 大きさはポイントで決める (JS の PNG は devicePixelRatio 倍の画素。そのままだと Retina で 2 倍に出る)。
    let image_size = NSSize::new(DRAG_IMAGE_PT, DRAG_IMAGE_PT);
    img.setSize(image_size);
    let image_rect = NSRect::new(
        NSPoint::new(
            current_position.x - image_size.width / 2.,
            current_position.y - image_size.height / 2.,
        ),
        image_size,
    );

    let dragging_items = NSMutableArray::new();
    for path in &files {
        let nsurl =
            NSURL::fileURLWithPath_isDirectory(&NSString::from_str(&path.to_string_lossy()), false);
        let item = NSDraggingItem::initWithPasteboardWriter(
            NSDraggingItem::alloc(),
            &ProtocolObject::from_retained(nsurl),
        );
        unsafe { item.setDraggingFrame_contents(image_rect, Some(&*img)) };
        dragging_items.addObject(&*item);
    }

    let timestamp = NSApp(mtm)
        .currentEvent()
        .map(|e| e.timestamp())
        .unwrap_or(0.0);
    let drag_event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
        NSEventType::LeftMouseDragged,
        current_position,
        NSEventModifierFlags::empty(),
        timestamp,
        window.windowNumber(),
        None,
        0,
        1,
        1.0,
    );
    let Some(drag_event) = drag_event else {
        end.not_started("error", Some("NSEvent".into()));
        return;
    };

    // ここから先の終了は ivar の EndNotifier が知らせる。
    end.mark_in_os();
    let source = DragOutSource::new(end, mtm);
    let _session = content_view.beginDraggingSessionWithItems_event_source(
        &dragging_items,
        &drag_event,
        &ProtocolObject::<dyn NSDraggingSource>::from_retained(source),
    );
}

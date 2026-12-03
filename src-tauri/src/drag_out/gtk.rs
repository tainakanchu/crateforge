//! Linux (GTK 3): `gtk_drag_begin_with_coordinates` によるファイルドラッグ。docs/drag-out/design.md §3.2。
//!
//! 由来: `drag` 2.1.1 (Copyright 2023 CrabNebula Ltd., SPDX: Apache-2.0 OR MIT。`third_party/drag/`)
//! の `src/platform_impl/gtk/mod.rs`。主な変更:
//! - URI を [`paths::file_uri`] で作る (上流は `format!("file://{}", ..)` でパーセントエンコードせず、
//!   空白・`#`・`%`・`?` を含むパスが壊れていた)。
//! - `drag-data-get` の時点で実在確認が終わっていれば、見つからないパスを除く (Windows と同じ)。
//! - 許可する操作は COPY のみ。`unwrap` (Mutex・カーソル位置) を無くし、終了は `drag-end` で 1 回だけ知らせる
//!   (`drag-failed` なら cancel、`drop-performed` があれば dropped)。カーソル位置は使わないので外した。
//!
//! メインスレッド (`run_on_main_thread` の中) で呼ぶ。GTK はモーダルループを持たないので、ドラッグ中も
//! イベントループは回り続ける。規則: panic しない。

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::gdk;
use gtk::glib::{self, ObjectExt, SignalHandlerId};
use gtk::prelude::{DragContextExtManual, SeatExt, WidgetExt, WidgetExtManual};

use super::paths::{file_uri, filter_missing};
use super::{read_missing, DragJob, EndNotifier, FALLBACK_ICON_PNG};

struct State {
    end: Option<EndNotifier>,
    handlers: Vec<SignalHandlerId>,
}

fn pixbuf_from_png(bytes: &[u8]) -> Option<gtk::gdk_pixbuf::Pixbuf> {
    use gtk::gdk_pixbuf::prelude::PixbufLoaderExt;
    let loader = gtk::gdk_pixbuf::PixbufLoader::new();
    loader.write(bytes).ok()?;
    loader.close().ok()?;
    loader.pixbuf()
}

fn primary_button_down(window: &gtk::ApplicationWindow) -> bool {
    let Some(pointer) = window.display().default_seat().and_then(|s| s.pointer()) else {
        // 分からなければ始める (GTK はボタンが離れていればドラッグ自体を始めない)。
        return true;
    };
    let Some(gdk_window) = window.window() else {
        return true;
    };
    let (_, _, _, mask) = gdk_window.device_position(&pointer);
    mask.contains(gdk::ModifierType::BUTTON1_MASK)
}

pub fn start(window: gtk::ApplicationWindow, job: DragJob) {
    let DragJob {
        files,
        image,
        missing,
        mut end,
        ..
    } = job;

    if !primary_button_down(&window) {
        end.not_started("buttonReleased", None);
        return;
    }

    let action = gdk::DragAction::COPY;
    window.drag_source_set(gdk::ModifierType::BUTTON1_MASK, &[], action);
    window.drag_source_add_uri_targets();

    let state = Rc::new(RefCell::new(State {
        end: None,
        handlers: Vec::new(),
    }));

    let data_get = window.connect_drag_data_get(move |_, _, data, _, _| {
        let flags = read_missing(&missing);
        let uris: Vec<String> = filter_missing(&files, flags.as_deref())
            .into_iter()
            .filter_map(|p| file_uri(p))
            .collect();
        let uris: Vec<&str> = uris.iter().map(String::as_str).collect();
        data.set_uris(&uris);
    });

    let Some(targets) = window.drag_source_get_target_list() else {
        window.disconnect(data_get);
        window.drag_source_unset();
        end.not_started("error", Some("empty GTK target list".into()));
        return;
    };
    // ここから先は OS (GTK) のドラッグ。drag-end が来ないまま残ったら JS の見張りが force_end で終える (design §16.5)。
    end.mark_in_os();
    let Some(context) = window.drag_begin_with_coordinates(
        &targets,
        action,
        gdk::ffi::GDK_BUTTON1_MASK as i32,
        None,
        -1,
        -1,
    ) else {
        window.disconnect(data_get);
        window.drag_source_unset();
        end.not_started("error", Some("gtk_drag_begin failed".into()));
        return;
    };

    let performed = Rc::new(Cell::new(false));
    let failed = Rc::new(Cell::new(false));
    match state.try_borrow_mut() {
        Ok(mut s) => {
            s.end = Some(end);
            s.handlers.push(data_get);
        }
        Err(_) => end.finish(false),
    }

    let failed_flag = failed.clone();
    let h_failed = window.connect_drag_failed(move |_, _, _| {
        failed_flag.set(true);
        glib::Propagation::Proceed
    });
    let performed_flag = performed.clone();
    context.connect_drop_performed(move |_, _| performed_flag.set(true));

    let st = state.clone();
    let h_end = window.connect_drag_end(move |w, _| {
        let (end, handlers) = match st.try_borrow_mut() {
            Ok(mut s) => (s.end.take(), std::mem::take(&mut s.handlers)),
            Err(_) => return,
        };
        for h in handlers {
            w.disconnect(h);
        }
        w.drag_source_unset();
        if let Some(mut end) = end {
            end.finish(performed.get() && !failed.get());
        }
    });
    if let Ok(mut s) = state.try_borrow_mut() {
        s.handlers.push(h_failed);
        s.handlers.push(h_end);
    }

    let icon = pixbuf_from_png(&image.png).or_else(|| pixbuf_from_png(FALLBACK_ICON_PNG));
    if let Some(icon) = icon {
        let (w, h) = (icon.width(), icon.height());
        context.drag_set_icon_pixbuf(&icon, w / 2, h / 2);
    }
}

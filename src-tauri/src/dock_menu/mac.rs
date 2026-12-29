//! `applicationDockMenu:` を tao の app delegate に足す。
//!
//! Tauri / tao には Dock のメニューの API が無く、app delegate は tao が作るので、そのクラスに実行時に
//! メソッドを足す (tao 0.38 の `TaoAppDelegateParent` には無い。あれば触らない)。メニューは Dock が
//! 開くたびに AppKit が聞きに来るので、そのつど最後に分かっている状態から作る (持っておいて書き換えない)。
//! Tauri の `Menu` は中の `NSMenu` を公開していないので、ここでは AppKit で直接作る。

use std::sync::OnceLock;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Imp, NSObject, Sel};
use objc2::{define_class, msg_send, sel, MainThreadOnly};
use objc2_app_kit::{NSApplication, NSMenu, NSMenuItem};
use objc2_foundation::{MainThreadMarker, NSString};
use tauri::AppHandle;

use super::logic;
use crate::mac_native::{self, guard};

/// 付けた結果 (試しに作ったメニューの項目の数か、付けられなかった理由)。
static STATUS: OnceLock<Result<isize, String>> = OnceLock::new();

define_class!(
    /// 項目が選ばれたときに呼ばれる相手。
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "CrateforgeDockMenuTarget"]
    struct DockMenuTarget;

    impl DockMenuTarget {
        #[unsafe(method(crateforgeDockMenuItemSelected:))]
        fn item_selected(&self, sender: Option<&NSMenuItem>) {
            guard("Dock menu action", (), || {
                let action = sender.and_then(|item| logic::action_for_tag(item.tag()));
                if let (Some(app), Some(action)) = (mac_native::app(), action) {
                    crate::smtc::dispatch(app, action);
                }
            });
        }
    }
);

impl DockMenuTarget {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(());
        // SAFETY: NSObject の init。
        unsafe { msg_send![super(this), init] }
    }
}

fn build_menu(app: &AppHandle, mtm: MainThreadMarker) -> Retained<NSMenu> {
    let np = crate::smtc::now_playing(app);
    let item = |title: &str, action: Option<Sel>| {
        // SAFETY: `action` は DockMenuTarget にあるセレクター (か無し)。
        unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &NSString::from_str(title),
                action,
                &NSString::new(),
            )
        }
    };

    let menu = NSMenu::new(mtm);
    menu.setAutoenablesItems(false);
    let track = item(&crate::desktop_mode::track_label(&np), None);
    track.setEnabled(false);
    menu.addItem(&track);
    menu.addItem(&NSMenuItem::separatorItem(mtm));

    let target = DockMenuTarget::new(mtm);
    for (tag, label) in logic::action_items(&np) {
        let item = item(label, Some(sel!(crateforgeDockMenuItemSelected:)));
        item.setTag(tag);
        // SAFETY: `target` は上のセレクターを持つ。`setTarget:` は弱い参照なので、`representedObject`
        // (強い参照) にも入れて、項目があるあいだ生かしておく。
        unsafe {
            item.setTarget(Some(&target));
            item.setRepresentedObject(Some(&target));
        }
        menu.addItem(&item);
    }
    menu
}

/// `- (NSMenu *)applicationDockMenu:(NSApplication *)sender`
extern "C-unwind" fn application_dock_menu(
    _this: &AnyObject,
    _cmd: Sel,
    _sender: *mut AnyObject,
) -> *mut NSMenu {
    guard("Dock menu", std::ptr::null_mut(), || {
        match (mac_native::app(), MainThreadMarker::new()) {
            (Some(app), Some(mtm)) => Retained::autorelease_return(build_menu(app, mtm)),
            // nil なら OS の項目だけになる。
            _ => std::ptr::null_mut(),
        }
    })
}

/// Dock のメニューを付ける。イベントループを作ったあと・動かす前に、メインスレッドで 1 回呼ぶ
/// (`mac_native::set_app` より後)。
pub fn install() {
    let result = guard(
        "Dock menu install",
        Err("Objective-C error".to_string()),
        // まだイベントループの autorelease pool が無い。
        || objc2::rc::autoreleasepool(|_| try_install()),
    );
    let _ = STATUS.set(result);
}

fn try_install() -> Result<isize, String> {
    let mtm = MainThreadMarker::new().ok_or("not on the main thread")?;
    let app = NSApplication::sharedApplication(mtm);
    let delegate = app.delegate().ok_or("NSApplication has no delegate")?;
    let object: &AnyObject = (*delegate).as_ref();
    let class = object.class();
    let selector = sel!(applicationDockMenu:);
    if class.instance_method(selector).is_some() {
        return Err(format!(
            "{} already has a Dock menu",
            class.name().to_string_lossy()
        ));
    }
    // SAFETY: 引数と戻り値は `types` のとおり (id を返し、self・_cmd・id を受け取る)。クラスは登録済みで、
    // 同じ名前のメソッドが無いことを確かめたので、既にあるメソッドは置き換えない。
    let added = unsafe {
        let imp = std::mem::transmute::<
            extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject) -> *mut NSMenu,
            Imp,
        >(application_dock_menu);
        objc2::ffi::class_addMethod(
            std::ptr::from_ref(class).cast_mut(),
            selector,
            imp,
            c"@@:@".as_ptr(),
        )
    };
    if !added.as_bool() {
        return Err("class_addMethod failed".into());
    }
    // AppKit が delegate の持つメソッドを設定時に調べて覚えていても効くように、設定し直す
    // (`delegate` が強い参照を持っているので、外しても解放されない)。
    app.setDelegate(None);
    app.setDelegate(Some(&delegate));

    // AppKit と同じ呼び方で 1 回作ってみる。
    // SAFETY: 上で足したメソッド。NSMenu か nil を返す。
    let menu: Option<Retained<NSMenu>> = unsafe { msg_send![object, applicationDockMenu: &*app] };
    menu.map(|m| m.numberOfItems())
        .ok_or_else(|| "applicationDockMenu: returned nil".into())
}

/// 付けた結果をログに残す (付ける時点ではまだログのファイルが無いので、setup で呼ぶ)。
/// この行は CI (`scripts/macos-smoke.sh`) が確かめる。
pub fn log_status() {
    match STATUS.get() {
        Some(Ok(items)) => {
            crate::logging::write_line("info", &format!("Dock menu installed ({items} items)"));
        }
        Some(Err(e)) => {
            crate::logging::write_line("warn", &format!("cannot install the Dock menu: {e}"));
        }
        None => {}
    }
}

//! Cocoa Scripting (sdef の `<cocoa>` が指すクラスとキー) の実装。
//!
//! どれもメインスレッドで呼ばれるので、再生エンジンのロック (数秒握られることがある) は取らない。
//! 状態は `smtc` の最後に分かっている値を返し、操作は `smtc` のキューに積むだけで戻る。

use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyObject, Imp, NSObject, NSObjectProtocol, Sel};
use objc2::{define_class, msg_send, sel, AnyThread, ClassType, DefinedClass};
use objc2_app_kit::NSApplication;
use objc2_foundation::{
    ns_string, NSNumber, NSPropertySpecifier, NSScriptClassDescription, NSScriptCommand, NSString,
};

use super::logic;
use crate::mac_native::{self, guard};
use crate::smtc::NowPlaying;

/// 「対応していないイベント」(errAEEventNotHandled)。
const ERR_EVENT_NOT_HANDLED: isize = -1708;

define_class!(
    /// 再生の操作のコマンド (sdef の `<command>` はすべてこのクラスを指す)。
    #[unsafe(super(NSScriptCommand))]
    #[name = "CrateforgePlayerCommand"]
    struct PlayerCommand;

    impl PlayerCommand {
        #[unsafe(method_id(performDefaultImplementation))]
        fn perform(&self) -> Option<Retained<AnyObject>> {
            guard("AppleScript command", None, || {
                let event_id = self.commandDescription().appleEventCode();
                match logic::action_for_event(event_id) {
                    Some(action) => {
                        if let Some(app) = mac_native::app() {
                            crate::smtc::dispatch(app, action);
                        }
                    }
                    None => self.setScriptErrorNumber(ERR_EVENT_NOT_HANDLED),
                }
                None
            })
        }
    }
);

define_class!(
    /// `current track`。取り出した時点の曲の写し。
    #[unsafe(super(NSObject))]
    #[ivars = NowPlaying]
    #[name = "CrateforgeScriptTrack"]
    struct ScriptTrack;

    unsafe impl NSObjectProtocol for ScriptTrack {}

    impl ScriptTrack {
        #[unsafe(method_id(name))]
        fn name(&self) -> Option<Retained<NSString>> {
            text(&self.ivars().title)
        }

        #[unsafe(method_id(artist))]
        fn artist(&self) -> Option<Retained<NSString>> {
            text(&self.ivars().artist)
        }

        #[unsafe(method_id(album))]
        fn album(&self) -> Option<Retained<NSString>> {
            text(&self.ivars().album)
        }

        /// スクリプトに返す参照 (`current track of application "Crateforge"`)。
        #[unsafe(method_id(objectSpecifier))]
        fn object_specifier(&self) -> Option<Retained<NSPropertySpecifier>> {
            guard("AppleScript track reference", None, || {
                // SAFETY: NSApplication は sdef の application のクラス。無ければ nil。
                let description: Option<Retained<NSScriptClassDescription>> = unsafe {
                    msg_send![
                        NSScriptClassDescription::class(),
                        classDescriptionForClass: NSApplication::class()
                    ]
                };
                Some(
                    NSPropertySpecifier::initWithContainerClassDescription_containerSpecifier_key(
                        NSPropertySpecifier::alloc(),
                        &*description?,
                        None,
                        ns_string!("crateforgeCurrentTrack"),
                    ),
                )
            })
        }
    }
);

impl ScriptTrack {
    fn new(np: NowPlaying) -> Retained<Self> {
        let this: Allocated<Self> = Self::alloc();
        let this = this.set_ivars(np);
        // SAFETY: NSObject の init。
        unsafe { msg_send![super(this), init] }
    }
}

fn text(s: &str) -> Option<Retained<NSString>> {
    guard("AppleScript text", None, || Some(NSString::from_str(s)))
}

fn now_playing() -> NowPlaying {
    mac_native::app()
        .map(crate::smtc::now_playing)
        .unwrap_or_default()
}

/// `player state`: `- (NSNumber *)crateforgePlayerState`
extern "C-unwind" fn player_state(_this: &AnyObject, _cmd: Sel) -> *mut NSNumber {
    guard("AppleScript player state", std::ptr::null_mut(), || {
        Retained::autorelease_return(NSNumber::new_u32(logic::player_state(&now_playing())))
    })
}

/// `current track`: `- (CrateforgeScriptTrack *)crateforgeCurrentTrack`。曲が無ければ nil
/// (`exists current track` は false、`name of current track` はエラーになる。「ミュージック」と同じ)。
extern "C-unwind" fn current_track(_this: &AnyObject, _cmd: Sel) -> *mut ScriptTrack {
    guard("AppleScript current track", std::ptr::null_mut(), || {
        let np = now_playing();
        if np.track_id.is_none() {
            return std::ptr::null_mut();
        }
        Retained::autorelease_return(ScriptTrack::new(np))
    })
}

/// sdef が指すクラスと、NSApplication のキーを登録する。Cocoa Scripting が最初の Apple イベントで
/// 探す前に要るので、イベントループを作る前に 1 回呼ぶ (NSApplication のインスタンスには触らない。
/// 先に作ると tao のサブクラスにならない)。
pub fn register() {
    guard("AppleScript setup", (), || {
        // `class()` が初回にクラスを登録する。
        let _ = PlayerCommand::class();
        let _ = ScriptTrack::class();
        add_application_key(sel!(crateforgePlayerState), {
            // SAFETY: 引数の無いメソッド。呼ぶ側は `@@:` として呼ぶ。
            unsafe {
                std::mem::transmute::<extern "C-unwind" fn(&AnyObject, Sel) -> *mut NSNumber, Imp>(
                    player_state,
                )
            }
        });
        add_application_key(sel!(crateforgeCurrentTrack), {
            // SAFETY: 同上。
            unsafe {
                std::mem::transmute::<extern "C-unwind" fn(&AnyObject, Sel) -> *mut ScriptTrack, Imp>(
                    current_track,
                )
            }
        });
    });
}

/// NSApplication に、オブジェクトを返す引数無しのメソッドを足す (Objective-C のカテゴリと同じ)。
fn add_application_key(selector: Sel, imp: Imp) {
    let class = std::ptr::from_ref(NSApplication::class()).cast_mut();
    // SAFETY: `imp` は self と _cmd を受け取り id を返す。名前に接頭辞があるので OS のものとぶつからない
    // (ぶつかれば足されず false になる)。
    let added = unsafe { objc2::ffi::class_addMethod(class, selector, imp, c"@@:".as_ptr()) };
    if !added.as_bool() {
        crate::elog!("crateforge: cannot add {selector} for AppleScript");
    }
}

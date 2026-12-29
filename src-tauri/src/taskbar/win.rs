//! タスクバーのボタンの Win32 / COM 部分。すべてメインスレッドで動く。
//!
//! 状態 ([`BAR`]) はメインスレッドだけが触る。Win32 / COM の呼び出しの途中でも、送られてきた
//! メッセージで [`subclass_proc`] が呼ばれうるので、`BAR` の借用は値を出し入れするあいだだけにし、
//! OS を呼ぶあいだは持たない。

use std::cell::RefCell;
use std::mem::ManuallyDrop;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::rc::Rc;
use std::sync::OnceLock;

use tauri::{AppHandle, Manager, WebviewWindow};
use windows::core::w;
use windows::Win32::Foundation::{ERROR_SUCCESS, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::Shell::{
    DefSubclassProc, ITaskbarList3, RemoveWindowSubclass, SetWindowSubclass, TaskbarList,
    THBF_ENABLED, THB_FLAGS, THB_ICON, THB_TOOLTIP, THUMBBUTTON,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIcon, DestroyIcon, RegisterWindowMessageW, HICON, SM_CXSMICON, WM_COMMAND, WM_DPICHANGED,
    WM_NCDESTROY, WM_SETTINGCHANGE,
};

use super::glyph::{self, Glyph};
use super::logic;
use crate::smtc::NowPlaying;

/// サブクラスの ID (同じウィンドウを tao・wry なども別の関数でサブクラス化している)。
const SUBCLASS_ID: usize = 1;

/// ボタンを付けているウィンドウ 1 つ分の状態。
struct Bar {
    app: AppHandle,
    hwnd: HWND,
    now_playing: NowPlaying,
    icons: Rc<Icons>,
    /// ボタンを付けたタスクバー。まだ付けていなければ `None`。
    taskbar: Option<ITaskbarList3>,
}

thread_local! {
    /// 今のメインウィンドウの分。`ManuallyDrop` は、プロセスの終了処理でスレッドローカルが
    /// 片付くときに COM / GDI を呼ばないため (ウィンドウの破棄では中身を取り出して片付ける)。
    static BAR: ManuallyDrop<RefCell<Option<Bar>>> =
        const { ManuallyDrop::new(RefCell::new(None)) };
}

/// `hwnd` の状態があれば `f` に渡す。`f` の中で OS を呼ばないこと。
fn with_bar<R>(hwnd: HWND, f: impl FnOnce(&mut Bar) -> R) -> Option<R> {
    BAR.with(|b| b.borrow_mut().as_mut().filter(|b| b.hwnd == hwnd).map(f))
}

fn warn(what: &str, e: impl std::fmt::Display) {
    crate::logging::write_line("warn", &format!("taskbar buttons: {what}: {e}"));
}

/// タスクバーのボタンが作られた (エクスプローラーの再起動後にも届く) ことを知らせるメッセージ。
fn taskbar_created_message() -> u32 {
    static MSG: OnceLock<u32> = OnceLock::new();
    // SAFETY: 引数は静的な文字列だけ。
    *MSG.get_or_init(|| unsafe { RegisterWindowMessageW(w!("TaskbarButtonCreated")) })
}

/// メインウィンドウにボタンを付ける。どのスレッドから呼んでもよい (メインスレッドで処理する)。
pub fn attach(window: &WebviewWindow) {
    let target = window.clone();
    let result = window.run_on_main_thread(move || match target.hwnd() {
        Ok(hwnd) => attach_on_main(target.app_handle(), hwnd),
        Err(e) => warn("no window handle", e),
    });
    if let Err(e) = result {
        warn("cannot run on the main thread", e);
    }
}

fn attach_on_main(app: &AppHandle, hwnd: HWND) {
    let bar = Bar {
        app: app.clone(),
        hwnd,
        now_playing: crate::smtc::now_playing(app),
        icons: Rc::new(Icons::new(Look::of(hwnd))),
        taskbar: None,
    };
    let old = BAR.with(|b| b.borrow_mut().replace(bar));
    drop(old);
    // SAFETY: `hwnd` はこのスレッドが作った、今あるウィンドウ。
    if !unsafe { SetWindowSubclass(hwnd, Some(subclass_proc), SUBCLASS_ID, 0) }.as_bool() {
        warn("cannot subclass the window", "SetWindowSubclass failed");
        let bar = BAR.with(|b| b.borrow_mut().take());
        drop(bar);
        return;
    }
    // WebView2 の作成中にメッセージが処理され、TaskbarButtonCreated が既に届いたあとのことがあるので、
    // ここでも 1 回付けてみる。まだタスクバーに出ていなければ失敗するが、そのときはあとで届く。
    let _ = add_buttons(hwnd);
}

/// 再生状態の変化をボタンに反映する。メインスレッドで呼ぶ。ウィンドウが無ければ何もしない。
pub fn update(now_playing: &NowPlaying) {
    let hwnd = BAR.with(|b| {
        b.borrow_mut().as_mut().map(|bar| {
            bar.now_playing = now_playing.clone();
            bar.hwnd
        })
    });
    if let Some(hwnd) = hwnd {
        update_buttons(hwnd);
    }
}

/// ボタンを新しく付ける。1 つのタスクバーのボタンに付けられるのは 1 回だけなので、付け直しに
/// 失敗したら、既に付いているものとして差し替えを試す。
fn add_buttons(hwnd: HWND) -> windows::core::Result<()> {
    let Some((np, icons)) = with_bar(hwnd, |b| (b.now_playing.clone(), b.icons.clone())) else {
        return Ok(());
    };
    let buttons = thumb_buttons(&np, &icons);
    // SAFETY: メインスレッドの COM は tao が初期化済み (OleInitialize)。`buttons` とアイコンは
    // 呼び出しのあいだ生きている。
    let taskbar = unsafe {
        let taskbar: ITaskbarList3 = CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER)?;
        taskbar.HrInit()?;
        if let Err(e) = taskbar.ThumbBarAddButtons(hwnd, &buttons) {
            taskbar
                .ThumbBarUpdateButtons(hwnd, &buttons)
                .map_err(|_| e)?;
        }
        taskbar
    };
    let old = with_bar(hwnd, |b| b.taskbar.replace(taskbar));
    drop(old);
    Ok(())
}

/// 付いているボタンを今の状態に差し替える。まだ付いていなければ何もしない (付けるときに反映される)。
fn update_buttons(hwnd: HWND) {
    let current = with_bar(hwnd, |b| {
        let taskbar = b.taskbar.clone()?;
        Some((taskbar, b.now_playing.clone(), b.icons.clone()))
    });
    let Some((taskbar, np, icons)) = current.flatten() else {
        return;
    };
    // SAFETY: `add_buttons` と同じ。
    if let Err(e) = unsafe { taskbar.ThumbBarUpdateButtons(hwnd, &thumb_buttons(&np, &icons)) } {
        warn("ThumbBarUpdateButtons failed", e);
    }
}

fn thumb_buttons(np: &NowPlaying, icons: &Icons) -> [THUMBBUTTON; 3] {
    logic::buttons(np).map(|b| {
        let mut button = THUMBBUTTON {
            dwMask: THB_TOOLTIP | THB_FLAGS,
            iId: u32::from(b.id),
            dwFlags: THBF_ENABLED,
            ..Default::default()
        };
        if let Some(icon) = icons.get(b.glyph) {
            button.dwMask |= THB_ICON;
            button.hIcon = icon;
        }
        // 末尾の 0 は残す。
        let room = button.szTip.len() - 1;
        for (dst, src) in button.szTip[..room]
            .iter_mut()
            .zip(b.tooltip.encode_utf16())
        {
            *dst = src;
        }
        button
    })
}

/// テーマか DPI が変わっていたら、アイコンを作り直して差し替える。
fn refresh_icons(hwnd: HWND) {
    let look = Look::of(hwnd);
    if with_bar(hwnd, |b| b.icons.look == look) != Some(false) {
        return;
    }
    let icons = Rc::new(Icons::new(look));
    // 古いアイコンは差し替えが済んでから消す。
    let old = with_bar(hwnd, |b| std::mem::replace(&mut b.icons, icons));
    update_buttons(hwnd);
    drop(old);
}

/// アイコンの見た目を決めるもの。
#[derive(Clone, Copy, PartialEq, Eq)]
struct Look {
    light_theme: bool,
    size: u32,
}

impl Look {
    fn of(hwnd: HWND) -> Self {
        // SAFETY: 値を返すだけの呼び出し。
        let size = unsafe { GetSystemMetricsForDpi(SM_CXSMICON, GetDpiForWindow(hwnd)) };
        Self {
            light_theme: system_uses_light_theme(),
            // 取れない (0) ときは 100% の大きさにする。
            size: if size > 0 { size.min(256) as u32 } else { 16 },
        }
    }
}

/// タスクバーなどシステムの配色が「ライト」か。値が無い (古い Windows 10) ときはダーク。
fn system_uses_light_theme() -> bool {
    let mut value = 0u32;
    let mut len = std::mem::size_of::<u32>() as u32;
    // SAFETY: `value` は `len` バイトの書き込み先で、DWORD 以外は型の指定で弾かれる。
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("SystemUsesLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(std::ptr::from_mut(&mut value).cast()),
            Some(&mut len),
        )
    };
    status == ERROR_SUCCESS && value != 0
}

/// 4 つの絵柄のアイコン。作れなかったものは持たない (ツールチップだけのボタンになる)。
struct Icons {
    look: Look,
    icons: Vec<(Glyph, HICON)>,
}

impl Icons {
    fn new(look: Look) -> Self {
        let color = logic::glyph_color(look.light_theme);
        let icons = [Glyph::Previous, Glyph::Play, Glyph::Pause, Glyph::Next]
            .into_iter()
            .filter_map(|g| {
                let bgra = glyph::render(g, look.size, color);
                let mask = glyph::and_mask(&bgra, look.size);
                let size = look.size as i32;
                // SAFETY: `bgra` は 32bpp、`mask` は 1bpp の `size` × `size` で、内容は複製される。
                match unsafe { CreateIcon(None, size, size, 1, 32, mask.as_ptr(), bgra.as_ptr()) } {
                    Ok(icon) => Some((g, icon)),
                    Err(e) => {
                        warn("CreateIcon failed", e);
                        None
                    }
                }
            })
            .collect();
        Self { look, icons }
    }

    fn get(&self, glyph: Glyph) -> Option<HICON> {
        self.icons
            .iter()
            .find(|(g, _)| *g == glyph)
            .map(|(_, i)| *i)
    }
}

impl Drop for Icons {
    fn drop(&mut self) {
        for (_, icon) in &self.icons {
            // SAFETY: `CreateIcon` で作ったもので、ここでしか消さない。
            let _ = unsafe { DestroyIcon(*icon) };
        }
    }
}

unsafe extern "system" fn subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    // panic を OS 側へ巻き戻さない。
    let handled = catch_unwind(AssertUnwindSafe(|| {
        handle_message(hwnd, msg, wparam, lparam)
    }));
    if handled.unwrap_or(false) {
        return LRESULT(0);
    }
    DefSubclassProc(hwnd, msg, wparam, lparam)
}

/// メッセージ 1 つ分。`true` ならここで処理を終える (tao などへ渡さない)。
fn handle_message(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> bool {
    match msg {
        WM_COMMAND => {
            let Some(action) = logic::clicked_action(wparam.0) else {
                return false;
            };
            if let Some(app) = with_bar(hwnd, |b| b.app.clone()) {
                crate::smtc::dispatch(&app, action);
            }
            return true;
        }
        WM_SETTINGCHANGE if is_color_change(lparam) => refresh_icons(hwnd),
        WM_DPICHANGED => refresh_icons(hwnd),
        WM_NCDESTROY => {
            // SAFETY: `attach_on_main` で付けたものを、同じスレッドで外す。
            let _ = unsafe { RemoveWindowSubclass(hwnd, Some(subclass_proc), SUBCLASS_ID) };
            let bar = BAR.with(|b| {
                let mut slot = b.borrow_mut();
                // 作り直したウィンドウの状態は消さない。
                if slot.as_ref().is_some_and(|b| b.hwnd == hwnd) {
                    slot.take()
                } else {
                    None
                }
            });
            drop(bar);
        }
        // 登録に失敗すると 0 (WM_NULL) なので、それは見ない。
        m if m != 0 && m == taskbar_created_message() => {
            if let Err(e) = add_buttons(hwnd) {
                warn("ThumbBarAddButtons failed", e);
            }
        }
        _ => {}
    }
    false
}

/// `WM_SETTINGCHANGE` がライト / ダークの切り替えか。
fn is_color_change(lparam: LPARAM) -> bool {
    const NAME: &[u8] = b"ImmersiveColorSet";
    let text = lparam.0 as *const u16;
    if text.is_null() {
        return false;
    }
    // SAFETY: `lParam` は 0 で終わる文字列 (か NULL)。違う文字が出たところで読むのをやめるので、
    // 終わりの 0 より先は読まない。
    NAME.iter()
        .chain(std::iter::once(&0))
        .enumerate()
        .all(|(i, c)| unsafe { text.add(i).read_unaligned() } == u16::from(*c))
}

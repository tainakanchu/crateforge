//! Windows: OLE のファイルドラッグ (`DoDragDrop`)。docs/drag-out/design.md §3.3 / §12.5。
//!
//! 由来: `drag` 2.1.1 (Copyright 2023 CrabNebula Ltd., SPDX: Apache-2.0 OR MIT。`third_party/drag/`)
//! の `src/platform_impl/windows/mod.rs` を取り込んで直したもの。主な変更:
//! - `DoDragDrop` は tao のイベントハンドラの外 = アプリ専用のメッセージ専用ウィンドウの wndproc で呼ぶ
//!   (`run_on_main_thread` の中で呼ぶと、ドラッグ中の drag-drop イベントと Channel がドロップ後まで溜まる)。
//!   UI スレッドは tao / wry が STA + OLE を初期化済み。スパイク (Windows 11 実機) で確認した方式。
//! - Shell のデータオブジェクト (`SHCreateShellItemArrayFromIDLists`) と `dunce::canonicalize` をやめ、
//!   `CF_HDROP` を返す自前の `IDataObject` にした (実在しないパスでもドラッグできる。PIDL も作らない)。
//!   `DROPFILES` のバイト列はワーカーで組み立て済みで、`GetData` の時点で実在確認が終わっていれば
//!   見つからないパスを除いて作り直す。`IDragSourceHelper` が `SetData` する形式は内側の
//!   `SHCreateDataObject` に任せる。`EnumFormatEtc` を実装し、`Preferred DropEffect` = COPY を載せる。
//! - 許可する操作は `DROPEFFECT_COPY` のみ (移動はさせない)。
//! - ドラッグ画像の `ptOffset` を画像の中央に、`unwrap` を `Result` に、`DoDragDrop` の直前にボタンを確認。
//! - COM オブジェクトは UI スレッドだけで使うので `Agile = false`。
//!
//! "Shell IDList Array" (`CFSTR_SHELLIDLIST`) は載せない: エクスプローラーと Traktor (スパイクで確認) は
//! `CF_HDROP` で受ける。IDList を作るには `ILCreateFromPathW` (ファイルの実在が要る) か
//! `SHSimpleIDListFromPath` (実在しない項目の不完全な PIDL) が要り、どちらも「ファイルにアクセスしない /
//! 実在しなくても始められる」方針と合わないため。シェルの問い合わせには内側のオブジェクトがエラーを返す。
//!
//! 規則: ここは panic しない (wndproc / COM のコールバックは `extern "system"`。panic は abort になる)。

#![allow(non_snake_case)]

use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::path::PathBuf;
use std::sync::atomic::{AtomicIsize, Ordering};

use windows::core::{implement, w, Error as WinError, Ref, Result as WinResult, BOOL, HRESULT};
use windows::Win32::Foundation::{
    GlobalFree, COLORREF, DATA_S_SAMEFORMATETC, DRAGDROP_S_CANCEL, DRAGDROP_S_DROP,
    DRAGDROP_S_USEDEFAULTCURSORS, DV_E_FORMATETC, E_INVALIDARG, E_NOTIMPL, HGLOBAL, HWND, LPARAM,
    LRESULT, OLE_E_ADVISENOTSUPPORTED, POINT, SIZE, S_OK, WPARAM,
};
use windows::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject, HGDIOBJ};
use windows::Win32::System::Com::{
    CoCreateInstance, CoTaskMemFree, IAdviseSink, IDataObject, IDataObject_Impl, IEnumFORMATETC,
    IEnumSTATDATA, CLSCTX_INPROC_SERVER, DATADIR_GET, DVASPECT_CONTENT, FORMATETC, STGMEDIUM,
    STGMEDIUM_0, TYMED_HGLOBAL,
};
use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::{
    DoDragDrop, IDropSource, IDropSource_Impl, CF_HDROP, DROPEFFECT,
};
use windows::Win32::System::SystemServices::{MK_LBUTTON, MK_RBUTTON, MODIFIERKEYS_FLAGS};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
use windows::Win32::UI::Shell::{
    CLSID_DragDropHelper, IDragSourceHelper, SHCreateDataObject, SHCreateStdEnumFmtEtc, SHDRAGIMAGE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetSystemMetrics, PostMessageW, RegisterClassExW,
    HWND_MESSAGE, SM_SWAPBUTTON, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WNDCLASSEXW,
};

use super::paths::{build_dropfiles, filter_missing};
use super::{read_missing, DragJob, MissingFlags};

const WM_APP_START_DRAG: u32 = WM_APP + 0x51;
const DROPEFFECT_COPY: u32 = 1;

static MSG_HWND: AtomicIsize = AtomicIsize::new(0);

/// UI スレッドで (Tauri の `setup` から) 1 回呼ぶ: ドラッグ用のメッセージ専用ウィンドウを作る。
pub fn init_on_main_thread() -> Result<(), String> {
    unsafe {
        let hinst = GetModuleHandleW(None).map_err(|e| format!("GetModuleHandleW: {e}"))?;
        let class = w!("CrateforgeDragOutMsgWindow");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(msg_wndproc),
            hInstance: hinst.into(),
            lpszClassName: class,
            ..Default::default()
        };
        if RegisterClassExW(&wc) == 0 {
            return Err(format!("RegisterClassExW: {}", WinError::from_win32()));
        }
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            w!("Crateforge drag-out"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(hinst.into()),
            None,
        )
        .map_err(|e| format!("CreateWindowExW: {e}"))?;
        MSG_HWND.store(hwnd.0 as isize, Ordering::SeqCst);
    }
    Ok(())
}

unsafe extern "system" fn msg_wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_APP_START_DRAG {
        if lp.0 != 0 {
            // SAFETY: lp は start() の Box::into_raw で作り、1 回だけ投げたもの。
            let job = unsafe { Box::from_raw(lp.0 as *mut DragJob) };
            run_drag(*job);
        }
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

/// ドラッグ用ウィンドウへ投げてすぐ戻る。失敗したらジョブを返す。
pub fn start(job: DragJob) -> Result<(), (Box<DragJob>, String)> {
    let h = MSG_HWND.load(Ordering::SeqCst);
    if h == 0 {
        return Err((Box::new(job), "drag window was not created".into()));
    }
    let raw = Box::into_raw(Box::new(job));
    let r = unsafe {
        PostMessageW(
            Some(HWND(h as *mut c_void)),
            WM_APP_START_DRAG,
            WPARAM(0),
            LPARAM(raw as isize),
        )
    };
    match r {
        Ok(()) => Ok(()),
        Err(e) => {
            // SAFETY: 投げられなかったので、まだこちらが持っている。
            let job = unsafe { Box::from_raw(raw) };
            Err((job, format!("PostMessageW: {e}")))
        }
    }
}

fn primary_button_down() -> bool {
    unsafe {
        let vk = if GetSystemMetrics(SM_SWAPBUTTON) != 0 {
            VK_RBUTTON
        } else {
            VK_LBUTTON
        };
        (GetAsyncKeyState(vk.0 as i32) as u16 & 0x8000) != 0
    }
}

/// UI スレッド (wndproc) で実行する。
fn run_drag(job: DragJob) {
    let DragJob {
        files,
        hdrop,
        image,
        missing,
        mut end,
    } = job;

    let cf_preferred = unsafe { RegisterClipboardFormatW(w!("Preferred DropEffect")) } as u16;
    let inner: Option<IDataObject> =
        unsafe { SHCreateDataObject::<Option<&IDataObject>, IDataObject>(None, None, None) }.ok();
    let data_obj: IDataObject = FileDataObject {
        files,
        hdrop,
        missing,
        cf_preferred,
        inner,
    }
    .into();
    let source: IDropSource = DropSource.into();
    if let Some((w, h, px)) = &image.bgra {
        set_drag_image(*w, *h, px, &data_obj);
    }

    // 直前にボタンを確かめる: 離されていたら始めない (IDropSource は即ドロップ扱いにするため)。
    if !primary_button_down() {
        end.not_started("buttonReleased", None);
        return;
    }

    end.mark_in_os();
    let mut effect = DROPEFFECT(0);
    let hr: HRESULT =
        unsafe { DoDragDrop(&data_obj, &source, DROPEFFECT(DROPEFFECT_COPY), &mut effect) };
    // ACTIVE を戻してから Ended (EndNotifier の順)。
    if hr == DRAGDROP_S_DROP {
        // ボタンを離した場所が何も受け付けなかった (ドロップを受けないウィンドウの上など) ときは、
        // effect が NONE のまま返る。それは「落とした」ではなく取り消しとして知らせる
        // (macOS の `operation != None` と同じ扱い。運べなかった曲のトーストを出さないため)。
        end.finish(effect.0 != 0);
    } else if hr == DRAGDROP_S_CANCEL {
        end.finish(false);
    } else {
        end.not_started("error", Some(format!("DoDragDrop: 0x{:08X}", hr.0 as u32)));
    }
}

fn set_drag_image(w: u32, h: u32, px: &[u8], data_obj: &IDataObject) {
    let (Ok(wi), Ok(hi)) = (i32::try_from(w), i32::try_from(h)) else {
        return;
    };
    if px.len() < (w as usize) * (h as usize) * 4 {
        return;
    }
    unsafe {
        let hbm = CreateBitmap(wi, hi, 1, 32, Some(px.as_ptr() as *const c_void));
        if hbm.is_invalid() {
            return;
        }
        let helper: WinResult<IDragSourceHelper> =
            CoCreateInstance(&CLSID_DragDropHelper, None, CLSCTX_INPROC_SERVER);
        let Ok(helper) = helper else {
            let _ = DeleteObject(HGDIOBJ(hbm.0));
            return;
        };
        let img = SHDRAGIMAGE {
            sizeDragImage: SIZE { cx: wi, cy: hi },
            // カーソルを画像の中央に (上流は (0, 0) で左上に付いていた)。
            ptOffset: POINT {
                x: wi / 2,
                y: hi / 2,
            },
            hbmpDragImage: hbm,
            crColorKey: COLORREF(0xFFFF_FFFF), // CLR_NONE: 画素ごとのアルファを使う
        };
        if helper.InitializeFromBitmap(&img, data_obj).is_err() {
            let _ = DeleteObject(HGDIOBJ(hbm.0));
        }
        // 成功したらビットマップは helper のもの。
    }
}

// ---------------------------------------------------------------------------
// IDropSource

#[implement(IDropSource, Agile = false)]
struct DropSource;

impl IDropSource_Impl for DropSource_Impl {
    fn QueryContinueDrag(&self, fescapepressed: BOOL, grfkeystate: MODIFIERKEYS_FLAGS) -> HRESULT {
        if fescapepressed.as_bool() {
            DRAGDROP_S_CANCEL
        } else if (grfkeystate.0 & MK_RBUTTON.0) != 0 && (grfkeystate.0 & MK_LBUTTON.0) != 0 {
            // 左を押したまま右も押した: 取り消し (エクスプローラーと同じ)。
            DRAGDROP_S_CANCEL
        } else if (grfkeystate.0 & MK_LBUTTON.0) == 0 {
            DRAGDROP_S_DROP
        } else {
            S_OK
        }
    }

    fn GiveFeedback(&self, _dweffect: DROPEFFECT) -> HRESULT {
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}

// ---------------------------------------------------------------------------
// IDataObject: CF_HDROP (+ Preferred DropEffect)。それ以外は内側のシェルのオブジェクトへ。

#[implement(IDataObject, Agile = false)]
struct FileDataObject {
    files: Vec<PathBuf>,
    /// `files` 全部の DROPFILES (ワーカーで組み立て済み)。
    hdrop: Vec<u8>,
    missing: MissingFlags,
    cf_preferred: u16,
    inner: Option<IDataObject>,
}

fn hglobal_from_bytes(bytes: &[u8]) -> WinResult<HGLOBAL> {
    unsafe {
        let h = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1))?;
        let p = GlobalLock(h);
        if p.is_null() {
            let e = WinError::from_win32();
            let _ = GlobalFree(Some(h));
            return Err(e);
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), p as *mut u8, bytes.len());
        let _ = GlobalUnlock(h); // ロック数が 0 になると Err(NO_ERROR) を返す
        Ok(h)
    }
}

fn wants_hglobal(fmt: &FORMATETC) -> bool {
    (fmt.tymed & TYMED_HGLOBAL.0 as u32) != 0 && fmt.dwAspect == DVASPECT_CONTENT.0
}

impl FileDataObject {
    fn is_ours(&self, fmt: &FORMATETC) -> bool {
        (fmt.cfFormat == CF_HDROP.0
            || (self.cf_preferred != 0 && fmt.cfFormat == self.cf_preferred))
            && wants_hglobal(fmt)
    }

    /// その時点の CF_HDROP: 実在確認が終わっていれば見つからないパスを除く。
    fn current_hdrop(&self) -> std::borrow::Cow<'_, [u8]> {
        match read_missing(&self.missing) {
            Some(flags) if flags.iter().any(|m| *m) => {
                let kept = filter_missing(&self.files, Some(&flags));
                std::borrow::Cow::Owned(build_dropfiles(&kept))
            }
            _ => std::borrow::Cow::Borrowed(&self.hdrop),
        }
    }
}

impl IDataObject_Impl for FileDataObject_Impl {
    fn GetData(&self, pformatetcin: *const FORMATETC) -> WinResult<STGMEDIUM> {
        let Some(fmt) = (unsafe { pformatetcin.as_ref() }) else {
            return Err(E_INVALIDARG.into());
        };
        let bytes: Option<std::borrow::Cow<'_, [u8]>> = if fmt.cfFormat == CF_HDROP.0
            && wants_hglobal(fmt)
        {
            Some(self.current_hdrop())
        } else if self.cf_preferred != 0 && fmt.cfFormat == self.cf_preferred && wants_hglobal(fmt)
        {
            Some(std::borrow::Cow::Owned(
                DROPEFFECT_COPY.to_le_bytes().to_vec(),
            ))
        } else {
            None
        };
        match bytes {
            Some(b) => {
                let h = hglobal_from_bytes(&b)?;
                Ok(STGMEDIUM {
                    tymed: TYMED_HGLOBAL.0 as u32,
                    u: STGMEDIUM_0 { hGlobal: h },
                    pUnkForRelease: ManuallyDrop::new(None),
                })
            }
            None => match &self.inner {
                Some(inner) => unsafe { inner.GetData(pformatetcin) },
                None => Err(DV_E_FORMATETC.into()),
            },
        }
    }

    fn GetDataHere(&self, pformatetc: *const FORMATETC, pmedium: *mut STGMEDIUM) -> WinResult<()> {
        match &self.inner {
            Some(inner) => unsafe { inner.GetDataHere(pformatetc, pmedium) },
            None => Err(DV_E_FORMATETC.into()),
        }
    }

    fn QueryGetData(&self, pformatetc: *const FORMATETC) -> HRESULT {
        let Some(fmt) = (unsafe { pformatetc.as_ref() }) else {
            return E_INVALIDARG;
        };
        if self.is_ours(fmt) {
            return S_OK;
        }
        match &self.inner {
            Some(inner) => unsafe { inner.QueryGetData(pformatetc) },
            None => DV_E_FORMATETC,
        }
    }

    fn GetCanonicalFormatEtc(
        &self,
        pformatectin: *const FORMATETC,
        pformatetcout: *mut FORMATETC,
    ) -> HRESULT {
        // 入力をそのまま写して ptd だけ NULL にする (出力を未初期化のまま成功コードを返さない)。
        let Some(out) = (unsafe { pformatetcout.as_mut() }) else {
            return E_INVALIDARG;
        };
        if let Some(inp) = unsafe { pformatectin.as_ref() } {
            *out = *inp;
        }
        out.ptd = std::ptr::null_mut();
        DATA_S_SAMEFORMATETC
    }

    fn SetData(
        &self,
        pformatetc: *const FORMATETC,
        pmedium: *const STGMEDIUM,
        frelease: BOOL,
    ) -> WinResult<()> {
        // ドラッグ画像のヘルパーやドロップ先が置く形式 (DropDescription など) は内側に任せる。
        match &self.inner {
            Some(inner) => unsafe { inner.SetData(pformatetc, pmedium, frelease.as_bool()) },
            None => Err(E_NOTIMPL.into()),
        }
    }

    fn EnumFormatEtc(&self, dwdirection: u32) -> WinResult<IEnumFORMATETC> {
        if dwdirection != DATADIR_GET.0 as u32 {
            return Err(E_NOTIMPL.into());
        }
        let mk = |cf: u16| FORMATETC {
            cfFormat: cf,
            ptd: std::ptr::null_mut(),
            dwAspect: DVASPECT_CONTENT.0,
            lindex: -1,
            tymed: TYMED_HGLOBAL.0 as u32,
        };
        let mut list = vec![mk(CF_HDROP.0)];
        if self.cf_preferred != 0 {
            list.push(mk(self.cf_preferred));
        }
        if let Some(inner) = &self.inner {
            if let Ok(en) = unsafe { inner.EnumFormatEtc(DATADIR_GET.0 as u32) } {
                // 内側の形式 (ドラッグ画像のヘルパーが置いたもの) も列挙する。念のため件数に上限。
                for _ in 0..256 {
                    let mut one = [FORMATETC::default()];
                    let mut fetched = 0u32;
                    let hr = unsafe { en.Next(&mut one, Some(&mut fetched)) };
                    if hr != S_OK || fetched == 0 {
                        break;
                    }
                    let [f] = one;
                    if !f.ptd.is_null() {
                        unsafe { CoTaskMemFree(Some(f.ptd as *const c_void)) };
                        continue;
                    }
                    if f.cfFormat != CF_HDROP.0 && f.cfFormat != self.cf_preferred {
                        list.push(f);
                    }
                }
            }
        }
        unsafe { SHCreateStdEnumFmtEtc(&list) }
    }

    fn DAdvise(
        &self,
        _pformatetc: *const FORMATETC,
        _advf: u32,
        _padvsink: Ref<'_, IAdviseSink>,
    ) -> WinResult<u32> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }

    fn DUnadvise(&self, _dwconnection: u32) -> WinResult<()> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }

    fn EnumDAdvise(&self) -> WinResult<IEnumSTATDATA> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }
}

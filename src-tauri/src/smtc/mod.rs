//! OS メディアコントロール連携。
//!
//! - **Windows**: System Media Transport Controls (SMTC) — Now Playing ウィジェット・
//!   メディアキー対応
//! - **Linux**: MPRIS (Media Player Remote Interfacing Specification) — D-Bus 経由で
//!   playerctld / KDE Connect 等と連携
//! - **macOS**: Now Playing Center (CommandCenter) — Control Center の再生情報・
//!   メディアキー対応
//!
//! WebView に頼らず Rust だけで動かす (トレイ常駐でウィンドウが無いときも効くように。#88 / #324)。
//! - 曲情報・再生状態: [`sync_worker`] がバックエンドの再生状態 (`PlaybackCoordinator`。Cast 中は
//!   Cast の状態) を読み、変わったときだけ OS へ送る。
//! - ボタン: OS から届いたボタンは [`run_action`] がバックエンドの再生操作 (GUI の再生ボタン・
//!   Remote API と同じ関数。キューもバックエンドにある) で処理する。
//! - Windows の SMTC はウィンドウ (HWND) に結び付くので、メインウィンドウではなく、プロセスが
//!   終わるまで残る非表示のウィンドウを作って使う ([`hidden_window`])。メインウィンドウを閉じても
//!   作り直しても、連携は作り直さない。
//!
//! トレイのメニュー (`desktop_mode`) と Windows のタスクバーのボタン (`taskbar`) も同じ仕組みを使う。
//! ボタンは [`dispatch`] で同じキューへ積み、曲と再生状態は [`sync_worker`] が変わったときだけ送る。
//!
//! OS のメディアコントロールの初期化失敗はノンブロッキング (best-effort)。失敗しても、キューと
//! 同期は動く (トレイとタスクバーのボタンが使うため)。

mod logic;

use std::sync::Mutex;
use std::time::{Duration, Instant};

use souvlaki::{
    MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig,
};
use tauri::{AppHandle, Manager};
use tokio::sync::mpsc::UnboundedSender;

use crate::playback_target::PlaybackCoordinator;
pub use logic::{MediaAction, NowPlaying, LABEL_NEXT, LABEL_PREVIOUS};
use logic::{MediaSnapshot, PlaybackStatus, SyncTracker};

/// バックエンドの再生状態を読みに行く間隔。
const POLL_INTERVAL: Duration = Duration::from_millis(500);

/// 同じ曲のままでも、曲名などを読み直す間隔 (再生中にタグを編集したときのため)。
const METADATA_REFRESH: Duration = Duration::from_secs(10);

pub struct SmtcState {
    controls: Option<MediaControls>,
}

// souvlaki::MediaControls は内部に COM ポインタ (Windows) / D-Bus 接続 (Linux) /
// dispatch キュー参照 (macOS) を持つ。Mutex による直列アクセスで安全に扱う。
// 触るのはメインスレッドだけ (init は setup から、更新は run_on_main_thread で)。
unsafe impl Send for SmtcState {}
unsafe impl Sync for SmtcState {}

impl SmtcState {
    pub fn new() -> Self {
        SmtcState { controls: None }
    }
}

/// ボタンの操作を積むキュー (managed state)。[`init`] で載せるので、それより前には無い。
struct ActionQueue(UnboundedSender<MediaAction>);

/// 最後に分かっている曲と再生状態 (managed state)。あとから作ったトレイ・ウィンドウはここから始める。
#[derive(Default)]
pub struct LatestNowPlaying(Mutex<NowPlaying>);

/// トレイ・タスクバーのボタンの操作を積む。OS のメディアコントロールのボタンと同じ順番待ちに入る。
pub fn dispatch(app: &AppHandle, action: MediaAction) {
    if let Some(queue) = app.try_state::<ActionQueue>() {
        let _ = queue.0.send(action);
    }
}

/// 最後に分かっている曲と再生状態。
pub fn now_playing(app: &AppHandle) -> NowPlaying {
    app.try_state::<LatestNowPlaying>()
        .map(|s| s.0.lock().unwrap_or_else(|e| e.into_inner()).clone())
        .unwrap_or_default()
}

/// ボタンの処理と曲情報の同期を始め、OS のメディアコントロールを作る。
/// メインスレッド (setup) から 1 回だけ呼ぶ。ウィンドウの有無に関係なく動く。
/// `Err` は OS のメディアコントロールを作れなかったとき (ボタンの処理と同期は始まっている)。
pub fn init(app: &AppHandle) -> Result<(), String> {
    // ボタンは OS 側のスレッドからも届くので、キューに積んで 1 本のタスクで順に処理する
    // (連打で操作の順番が入れ替わらないように)。
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<MediaAction>();
    app.manage(ActionQueue(tx.clone()));
    let action_app = app.clone();
    tauri::async_runtime::spawn(async move {
        while let Some(action) = rx.recv().await {
            if let Err(e) = run_action(&action_app, action).await {
                crate::logging::write_line(
                    "warn",
                    &format!("media control {action:?} failed: {e}"),
                );
            }
        }
    });

    let controls = init_media_controls(app, tx);

    let sync_app = app.clone();
    std::thread::spawn(move || sync_worker(sync_app));
    controls
}

/// OS のメディアコントロールを作り、ボタンをキューへつなぐ。
fn init_media_controls(app: &AppHandle, tx: UnboundedSender<MediaAction>) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    let hwnd = Some(hidden_window::get_or_create()?);
    #[cfg(not(target_os = "windows"))]
    let hwnd = None;

    let config = PlatformConfig {
        dbus_name: "com.tainakanchu.crateforge",
        display_name: "Crateforge",
        hwnd,
    };

    let mut controls = MediaControls::new(config).map_err(|e| format!("{:?}", e))?;

    controls
        .attach(move |event: MediaControlEvent| {
            if let Some(action) = logic::action_for_event(&event) {
                let _ = tx.send(action);
            }
        })
        .map_err(|e| format!("{:?}", e))?;

    app.state::<Mutex<SmtcState>>()
        .lock()
        .map_err(|e| e.to_string())?
        .controls = Some(controls);
    Ok(())
}

fn coordinator(app: &AppHandle) -> PlaybackCoordinator {
    app.state::<PlaybackCoordinator>().inner().clone()
}

/// 再生状態を読む。`AudioPlayer` のロックは数秒握られることがあるので、async ランタイムの
/// ワーカーを塞がないようブロッキング用スレッドで読む。
async fn current_state(app: &AppHandle) -> Result<crate::models::PlaybackState, String> {
    let coord = coordinator(app);
    tauri::async_runtime::spawn_blocking(move || coord.get_state())
        .await
        .map_err(|e| e.to_string())
}

/// OS のボタン 1 回分の操作。GUI の再生ボタン・Remote API と同じバックエンドの操作を使う。
async fn run_action(app: &AppHandle, action: MediaAction) -> Result<(), String> {
    use crate::commands::playback;

    let coord = coordinator(app);
    match action {
        MediaAction::Play => play_or_resume(app).await,
        MediaAction::Pause => Ok(coord.pause().await?),
        MediaAction::Toggle => {
            if current_state(app).await?.is_playing {
                Ok(coord.pause().await?)
            } else {
                play_or_resume(app).await
            }
        }
        MediaAction::Next => playback::next_track(app).await.map(|_| ()),
        MediaAction::Previous => playback::play_prev(app.clone()).await.map(|_| ()),
        MediaAction::Stop => Ok(coord.stop().await?),
        MediaAction::SeekTo(ms) => {
            if current_state(app).await?.current_track_id.is_some() {
                coord.seek(ms).await?;
            }
            Ok(())
        }
        MediaAction::SeekBy { forward, ms } => {
            let st = current_state(app).await?;
            if st.current_track_id.is_some() {
                let target = logic::seek_by_target(st.position_ms, st.duration_ms, forward, ms);
                coord.seek(target).await?;
            }
            Ok(())
        }
        MediaAction::Raise => {
            let handle = app.clone();
            app.run_on_main_thread(move || crate::desktop_mode::show_main_window(&handle))
                .map_err(|e| e.to_string())
        }
    }
}

/// 再生ボタン。一時停止中ならそのまま再開し、停止中 (曲が読み込まれていない) ならキューの
/// 今の位置の曲から再生する (`POST /api/remote/resume` と同じ規則)。
async fn play_or_resume(app: &AppHandle) -> Result<(), String> {
    use crate::api::remote::{plan_resume, ResumePlan};

    let current = current_state(app).await?.current_track_id;
    let (order_pos, queue_len) = {
        let player = app.state::<Mutex<crate::audio::AudioPlayer>>();
        let guard = player.lock().map_err(|e| e.to_string())?;
        (guard.order_pos(), guard.ordered_track_ids().len())
    };
    match plan_resume(current, order_pos, queue_len) {
        ResumePlan::Resume => Ok(coordinator(app).resume().await?),
        ResumePlan::PlayQueueAt(idx) => crate::commands::playback::play_queue_at(app.clone(), idx)
            .await
            .map(|_| ()),
        ResumePlan::Nothing => Ok(()),
    }
}

/// 曲名・アーティスト・アルバム。
#[derive(Debug, Clone, Default)]
struct TrackMeta {
    title: String,
    artist: String,
    album: String,
}

/// 曲 ID から表示用の曲情報を引く (ライブラリ外の一時再生曲はレジストリから)。
fn lookup_meta(app: &AppHandle, track_id: i64) -> Option<TrackMeta> {
    let track = if crate::transient::is_transient_id(track_id) {
        app.state::<crate::transient::TransientTracks>()
            .get(track_id)?
            .track
    } else {
        crate::commands::library::open_db(app)
            .ok()?
            .get_track_by_track_id(track_id)
            .ok()??
    };
    Some(TrackMeta {
        title: track.name.unwrap_or_default(),
        artist: track.artist.unwrap_or_default(),
        album: track.album.unwrap_or_default(),
    })
}

/// バックエンドの再生状態を読み、変わったときだけ OS へ送り続ける (プロセスが終わるまで)。
fn sync_worker(app: AppHandle) {
    let mut tracker = SyncTracker::default();
    // トレイとタスクバーへ最後に送った内容。
    let mut sent_now_playing: Option<NowPlaying> = None;
    // (曲 ID, 引いた曲情報, 引いた時刻)
    let mut meta_cache: Option<(i64, TrackMeta, Instant)> = None;

    loop {
        std::thread::sleep(POLL_INTERVAL);
        let st = coordinator(&app).get_state();
        let now = Instant::now();

        let meta = match st.current_track_id {
            Some(id) => {
                let fresh = meta_cache.as_ref().is_some_and(|(cid, _, at)| {
                    *cid == id && now.duration_since(*at) < METADATA_REFRESH
                });
                if !fresh {
                    // 引けなかった (DB が開けないなど) ときは前回の値を使い続ける。
                    let looked_up = lookup_meta(&app, id).or_else(|| {
                        meta_cache
                            .as_ref()
                            .filter(|(cid, _, _)| *cid == id)
                            .map(|(_, m, _)| m.clone())
                    });
                    meta_cache = Some((id, looked_up.unwrap_or_default(), now));
                }
                meta_cache
                    .as_ref()
                    .map(|(_, m, _)| m.clone())
                    .unwrap_or_default()
            }
            None => TrackMeta::default(),
        };

        let snap = MediaSnapshot {
            track_id: st.current_track_id,
            title: meta.title,
            artist: meta.artist,
            album: meta.album,
            is_playing: st.is_playing,
            position_ms: st.position_ms,
            duration_ms: st.duration_ms,
        };

        let now_playing = snap.now_playing();
        if sent_now_playing.as_ref() != Some(&now_playing) {
            if let Some(latest) = app.try_state::<LatestNowPlaying>() {
                *latest.0.lock().unwrap_or_else(|e| e.into_inner()) = now_playing.clone();
            }
            let handle = app.clone();
            // 送れなければ `None` に戻し、次の回で送り直す。
            sent_now_playing = app
                .run_on_main_thread(move || refresh_buttons(&handle))
                .is_ok()
                .then_some(now_playing);
        }

        if !tracker.should_send(&snap, now) {
            continue;
        }
        // souvlaki のオブジェクトは作ったスレッド (メインスレッド) で触る
        // (Windows の SMTC・macOS の Now Playing はメインスレッド前提)。
        let handle = app.clone();
        if app
            .run_on_main_thread(move || {
                if let Some(state) = handle.try_state::<Mutex<SmtcState>>() {
                    if let Ok(mut s) = state.lock() {
                        if let Err(e) = apply(&mut s, &snap) {
                            crate::elog!("media control update failed: {e}");
                        }
                    }
                }
            })
            .is_err()
        {
            // イベントループが終わった (終了処理中)。次に送れるようになったら必ず送る。
            tracker.reset();
        }
    }
}

/// トレイのメニューとタスクバーのボタンを、最後に分かっている状態に合わせる。メインスレッドで呼ぶ。
fn refresh_buttons(app: &AppHandle) {
    let now_playing = now_playing(app);
    crate::desktop_mode::update_tray_now_playing(app, &now_playing);
    #[cfg(target_os = "windows")]
    crate::taskbar::update(&now_playing);
}

/// OS へ曲情報と再生状態を送る。
fn apply(state: &mut SmtcState, snap: &MediaSnapshot) -> Result<(), String> {
    let Some(controls) = state.controls.as_mut() else {
        return Ok(());
    };

    controls
        .set_metadata(MediaMetadata {
            title: Some(&snap.title),
            artist: Some(&snap.artist),
            album: Some(&snap.album),
            duration: (snap.duration_ms > 0).then(|| Duration::from_millis(snap.duration_ms)),
            ..Default::default()
        })
        .map_err(|e| format!("{:?}", e))?;

    let progress =
        (snap.duration_ms > 0).then(|| MediaPosition(Duration::from_millis(snap.position_ms)));
    let playback = match snap.status() {
        PlaybackStatus::Playing => MediaPlayback::Playing { progress },
        PlaybackStatus::Paused => MediaPlayback::Paused { progress },
        PlaybackStatus::Stopped => MediaPlayback::Stopped,
    };
    controls
        .set_playback(playback)
        .map_err(|e| format!("{:?}", e))
}

/// Windows の SMTC を結び付ける非表示のウィンドウ。
///
/// SMTC は HWND ごとに作る (`ISystemMediaTransportControlsInterop::GetForWindow`)。
/// メインウィンドウに結び付けると、トレイ常駐でウィンドウが無いあいだは使えず、ウィンドウを
/// 作り直すたびに作り直しも要る。そこで、表示しないトップレベルのウィンドウをメインスレッドに
/// 1 つ作り、プロセスが終わるまで使い続ける (souvlaki の例と同じ作り方。メッセージは
/// メインスレッドのイベントループ (tao) がスレッド単位で回すので、別にポンプは要らない)。
#[cfg(target_os = "windows")]
mod hidden_window {
    use std::ffi::c_void;
    use std::sync::OnceLock;

    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, RegisterClassExW, WNDCLASSEXW,
    };

    /// 作ったウィンドウ (アドレスとして持つ。生ポインタは Send ではないため)。
    static HWND_ADDR: OnceLock<usize> = OnceLock::new();

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// 非表示のウィンドウを返す (無ければ作る)。メインスレッドから呼ぶ。
    pub fn get_or_create() -> Result<*mut c_void, String> {
        if let Some(addr) = HWND_ADDR.get() {
            return Ok(*addr as *mut c_void);
        }
        let class_name = wide("CrateforgeMediaControls");
        let title = wide("Crateforge");
        // SAFETY: Win32 の呼び出し。文字列はこの関数の間だけ生きていればよい
        // (RegisterClassExW / CreateWindowExW は呼び出し中に複製する)。
        let hwnd = unsafe {
            let instance = GetModuleHandleW(std::ptr::null());
            let mut class: WNDCLASSEXW = std::mem::zeroed();
            class.cbSize = std::mem::size_of::<WNDCLASSEXW>() as u32;
            class.lpfnWndProc = Some(wnd_proc);
            class.hInstance = instance;
            class.lpszClassName = class_name.as_ptr();
            if RegisterClassExW(&class) == 0 {
                return Err(format!(
                    "RegisterClassExW failed: {}",
                    std::io::Error::last_os_error()
                ));
            }
            CreateWindowExW(
                0,
                class_name.as_ptr(),
                title.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                instance,
                std::ptr::null(),
            )
        };
        if hwnd.is_null() {
            return Err(format!(
                "CreateWindowExW failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        let _ = HWND_ADDR.set(hwnd as usize);
        Ok(hwnd)
    }
}

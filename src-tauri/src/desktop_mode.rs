//! デスクトップ (Tauri) の起動のしかた: 通常起動とトレイ常駐 (#88 P1b)、閉じたらトレイに残す (#324)。
//!
//! - 通常起動: setup でメインウィンドウ (label `main`) を作る。設定「閉じたときにトレイに残す」
//!   (既定オン) がオンなら起動時からトレイアイコンを出し、ウィンドウを閉じても (WebView は破棄して)
//!   プロセスは残る。オフ、またはトレイアイコンを作れなかったときは、閉じたら終了 (以前の挙動)。
//! - トレイ常駐 (`crateforge --server` を表示のある環境で起動): ウィンドウを作らず、トレイアイコンを出す。
//!   API サーバーは設定の「有効」に関係なく起動し、`AppCtx` の mode は `Server`。ウィンドウを
//!   閉じてもプロセスは残る (設定に関係なく)。
//! - どちらも 2 回目の起動 (single-instance) は既存のプロセスへ転送される。`--server` 付きなら、
//!   既にサーバー役なら何もしない、通常起動のプロセスならサーバー役に切り替わる (#324)。
//!   それ以外ならメインウィンドウを開く (無ければ作る)。setup が終わる前に届いた転送は溜めて、
//!   setup の最後に処理する。終了の途中に届いた転送は、終了したあとに新しいプロセスとして起動し直す。
//! - トレイの「終了」・`quit_app`・macOS の「終了」(Cmd+Q)・更新の再起動 (`app.exit`) は常に終了する。
//!
//! メインウィンドウの属性は `tauri.conf.json` の `app.windows` (label `main`、`create: false`) に置き、
//! Tauri の自動生成と同じ `WebviewWindowBuilder::from_config` で作る (通常起動の見た目を変えないため)。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use tauri::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tauri::{AppHandle, Manager, WebviewWindow, WebviewWindowBuilder};

use crate::cli::{DesktopLaunch, ServerArgs};
use crate::server_mode::AppDirs;
use crate::smtc::{MediaAction, NowPlaying};

/// メインウィンドウの label。capabilities (`default.json`) の `windows` と一致させる。
pub const MAIN_WINDOW: &str = "main";

/// トレイアイコンの ID。
const TRAY_ID: &str = "crateforge";

/// 設定「閉じたときにトレイに残す」の `app_state` のキー。値は "true" / "false"、無ければ既定 (オン)。
pub const KEY_CLOSE_TO_TRAY: &str = "close_to_tray";

/// 起動のしかた (managed state)。
pub struct LaunchState {
    /// トレイ常駐モードなら `--server` のオプション。通常起動は `None`。
    pub server: Option<ServerArgs>,
    /// `--data-dir` を解決したディレクトリ。無ければ Tauri の path API の場所。
    pub data_dirs: Option<AppDirs>,
}

impl LaunchState {
    pub fn from_launch(launch: DesktopLaunch) -> Result<Self, String> {
        let data_dirs = match launch.data_dir.as_deref() {
            Some(dir) => Some(crate::server_mode::resolve_dirs(Some(dir))?),
            None => None,
        };
        Ok(Self {
            server: launch.server,
            data_dirs,
        })
    }

    pub fn is_tray(&self) -> bool {
        self.server.is_some()
    }

    /// `--data-dir` で起動したときの window-state の保存先 (絶対パス)。プラグインは
    /// `app_config_dir().join(filename)` に保存するので、絶対パスを渡すとそこに置かれる。
    pub fn window_state_file(&self) -> Option<PathBuf> {
        self.data_dirs
            .as_ref()
            .map(|d| d.data.join(".window-state.json"))
    }
}

/// setup を最後まで終えた印 (managed state)。`server.lock` が取れずに起動を止めたときは無い。
/// 終了時の保存 (再生キューなど) は、これがあるときだけ行う (空の状態で上書きしないため)。
pub struct SetupDone;

/// 起動中ずっと持っておく `server.lock` (managed state)。プロセスが終われば OS が離す。
pub struct DataDirLock(#[allow(dead_code)] pub std::fs::File);

/// トレイアイコン (managed state)。作っていなければ `None`。設定で消すと `None` に戻る
/// (Linux では作ったまま隠す。[`hide_tray`])。
#[derive(Default)]
pub struct Tray(Mutex<Option<TrayParts>>);

/// 作ったトレイアイコンと、再生状態に合わせて文言を変えるメニュー項目。
struct TrayParts {
    icon: tauri::tray::TrayIcon,
    /// 出しているか ([`hide_tray`] で隠すと false)。
    visible: bool,
    track: MenuItem<tauri::Wry>,
    toggle: MenuItem<tauri::Wry>,
}

/// single-instance で転送されてきた起動 (2 回目のプロセスの argv と作業ディレクトリ)。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Forwarded {
    pub argv: Vec<String>,
    pub cwd: String,
}

/// 転送されてきた起動を、いつ処理するかの状態。
#[derive(Debug)]
enum GateState {
    /// setup の途中。届いた起動は溜めて、setup の最後に処理する (#324 の 5)。
    Starting(Vec<Forwarded>),
    /// 普段。届いたらすぐ処理する。
    Ready,
    /// 終了の途中。届いた起動は、終了したあとに新しいプロセスとして起動し直す (#324 の 1 / 3)。
    Exiting(Vec<Forwarded>),
    /// もう受け付けない (`server.lock` が取れずに起動を止めた・起動し直しを済ませた)。
    Closed,
}

/// 転送されてきた起動の受け付け (Tauri に依存しない純ロジック)。
#[derive(Debug)]
pub struct LaunchGate(GateState);

impl Default for LaunchGate {
    fn default() -> Self {
        Self(GateState::Starting(Vec::new()))
    }
}

impl LaunchGate {
    /// 起動が届いた。すぐ処理するなら `Some` を返す (溜めた・捨てたなら `None`)。
    pub fn offer(&mut self, launch: Forwarded) -> Option<Forwarded> {
        match &mut self.0 {
            GateState::Starting(q) | GateState::Exiting(q) => {
                q.push(launch);
                None
            }
            GateState::Ready => Some(launch),
            GateState::Closed => None,
        }
    }

    /// setup を終えた。溜めていた起動を返す (届いた順)。
    pub fn finish_setup(&mut self) -> Vec<Forwarded> {
        match std::mem::replace(&mut self.0, GateState::Ready) {
            GateState::Starting(q) => q,
            // setup より前に終了が始まった・止めたときは、その状態のまま。
            other => {
                self.0 = other;
                Vec::new()
            }
        }
    }

    /// `server.lock` が取れずに起動を止めた。溜めていた起動は捨てる (以前と同じ)。
    pub fn abort_setup(&mut self) {
        self.0 = GateState::Closed;
    }

    /// 終了が始まった。setup の途中に溜めていた起動も、終了後に起動し直す側へ回す。
    pub fn begin_exit(&mut self) {
        self.0 = match std::mem::replace(&mut self.0, GateState::Closed) {
            GateState::Starting(q) | GateState::Exiting(q) => GateState::Exiting(q),
            GateState::Ready => GateState::Exiting(Vec::new()),
            GateState::Closed => GateState::Closed,
        };
    }

    /// 終了の最後に呼ぶ。終了の途中に届いた (起動し直す) 起動を返し、以後は受け付けない。
    pub fn take_for_respawn(&mut self) -> Vec<Forwarded> {
        match std::mem::replace(&mut self.0, GateState::Closed) {
            GateState::Exiting(q) => q,
            _ => Vec::new(),
        }
    }
}

/// プロセスの居残り方 (managed state)。
pub struct Lifecycle {
    /// サーバー役か (`--server` のトレイ常駐で起動した、または `--server` が転送されて切り替わった)。
    /// サーバー役は設定に関係なく、ウィンドウを閉じても残る。
    server_role: AtomicBool,
    /// 通常起動のプロセスがサーバー役に切り替わったときの `--server` の引数 (#324 の 4)。
    switched: Mutex<Option<ServerArgs>>,
    /// 設定「閉じたときにトレイに残す」。setup で DB から読む。
    close_to_tray: AtomicBool,
    /// 「トレイで動いています」の通知を出したか (プロセスで最初に閉じたときだけ出す)。
    close_notice_shown: AtomicBool,
    launches: Mutex<LaunchGate>,
}

impl Lifecycle {
    pub fn new(server_role: bool) -> Self {
        Self {
            server_role: AtomicBool::new(server_role),
            switched: Mutex::new(None),
            close_to_tray: AtomicBool::new(true),
            close_notice_shown: AtomicBool::new(false),
            launches: Mutex::new(LaunchGate::default()),
        }
    }

    fn gate(&self) -> std::sync::MutexGuard<'_, LaunchGate> {
        self.launches.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// 設定「閉じたときにトレイに残す」の保存値を解釈する。無い (未設定) ときは既定のオン。
pub fn parse_close_to_tray(stored: Option<&str>) -> bool {
    stored != Some("false")
}

/// DB から設定「閉じたときにトレイに残す」を読む。読めなければ既定のオン。
pub fn read_close_to_tray(db: &crate::db::Database) -> bool {
    parse_close_to_tray(db.get_state(KEY_CLOSE_TO_TRAY).ok().flatten().as_deref())
}

/// 最後のウィンドウを閉じてもプロセスを残すか。サーバー役は常に残す (トレイを作れなくても。
/// サーバーが本体なので)。通常起動は、設定がオンで、トレイアイコンが出ているときだけ残す
/// (アイコンが無いと、見えないプロセスが残って終了できなくなるため)。
pub fn keeps_running_on_close(server_role: bool, close_to_tray: bool, tray_active: bool) -> bool {
    server_role || (close_to_tray && tray_active)
}

/// 最後のウィンドウが閉じた (`RunEvent::ExitRequested`) ときに終了を止めるか。
/// ウィンドウを閉じただけ (`code` が `None`) で、プロセスを残す設定なら止める。
/// `app.exit(n)` (トレイの「終了」・`quit_app`・更新の再起動) は `code` が `Some` なので止めない。
/// macOS の「終了」(Cmd+Q) は `ExitRequested` を通らずに終わる。
pub fn should_prevent_exit(keep_running: bool, code: Option<i32>) -> bool {
    keep_running && code.is_none()
}

/// 2 回目の起動 (single-instance で転送された argv) への対応。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecondInstance {
    /// `--server` 付きで、このプロセスは既にサーバー役: 何もしない。
    Ignore,
    /// メインウィンドウを開き (無ければ作り)、「このアプリで開く」のファイルを受け取る。
    OpenWindow,
    /// `--server` 付きで、このプロセスは通常起動: サーバー役に切り替わる (#324 の 4)。
    BecomeServer(ServerArgs),
}

/// 2 回目の起動の argv (`argv[0]` は実行ファイル) を振り分ける。`server_role` はこのプロセスが
/// 既にサーバー役か。
pub fn classify_second_instance(argv: &[String], server_role: bool) -> SecondInstance {
    if !argv.iter().skip(1).any(|a| a == "--server") {
        return SecondInstance::OpenWindow;
    }
    if server_role {
        return SecondInstance::Ignore;
    }
    // 転送してくる前に 2 回目のプロセスが同じ解析をして通っている (誤りならそちらが終了コード 64 で
    // 終わる) ので、ここで失敗することは普通は無い。`--headless` はヘッドレスで動くので転送されない。
    match crate::cli::parse(argv) {
        Ok(crate::cli::Command::Server(args)) if !args.headless => {
            SecondInstance::BecomeServer(args)
        }
        _ => SecondInstance::Ignore,
    }
}

/// 転送された `--server` の `--data-dir` が、このプロセスのデータの置き場所と同じか。
/// `own` はこのプロセスの `--data-dir` (解決済みの絶対パス。無ければ既定の場所)。
/// 相対パスは 2 回目のプロセスの作業ディレクトリ `cwd` から解決する。
pub fn same_data_dir(forwarded: Option<&Path>, cwd: &str, own: Option<&Path>) -> bool {
    match (forwarded, own) {
        (None, None) => true,
        (Some(f), Some(own)) => {
            let f = if f.is_absolute() || cwd.is_empty() {
                f.to_path_buf()
            } else {
                Path::new(cwd).join(f)
            };
            f == own
        }
        _ => false,
    }
}

/// サーバー役か (トレイ常駐で起動した・切り替わった)。
pub fn is_server_role(app: &AppHandle) -> bool {
    app.try_state::<Lifecycle>()
        .is_some_and(|l| l.server_role.load(Ordering::SeqCst))
}

/// サーバー役の `--server` の引数。トレイ常駐で起動したときはその引数、通常起動から切り替わったときは
/// 転送されてきた引数。これがあると API サーバーは設定の「有効」に関係なく起動し、ポートと LAN 公開は
/// 起動引数を優先する (`commands::api`)。通常起動は `None`。
pub fn server_args(app: &AppHandle) -> Option<ServerArgs> {
    if let Some(args) = app
        .try_state::<LaunchState>()
        .and_then(|s| s.server.clone())
    {
        return Some(args);
    }
    app.try_state::<Lifecycle>()
        .and_then(|l| l.switched.lock().ok().and_then(|g| g.clone()))
}

/// トレイアイコンを出しているか (隠しているあいだは false)。
fn tray_active(app: &AppHandle) -> bool {
    app.try_state::<Tray>().is_some_and(|t| {
        t.0.lock()
            .is_ok_and(|g| g.as_ref().is_some_and(|p| p.visible))
    })
}

/// 最後のウィンドウを閉じてもプロセスを残すか ([`keeps_running_on_close`])。
pub fn keeps_running(app: &AppHandle) -> bool {
    let Some(l) = app.try_state::<Lifecycle>() else {
        return false;
    };
    keeps_running_on_close(
        l.server_role.load(Ordering::SeqCst),
        l.close_to_tray.load(Ordering::SeqCst),
        tray_active(app),
    )
}

/// 設定「閉じたときにトレイに残す」の状態 (設定画面へ返す)。
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CloseToTrayStatus {
    /// 保存されている設定。
    pub enabled: bool,
    /// トレイアイコンが出ているか (出ていなければ、閉じたら終了する)。
    pub tray_active: bool,
    /// サーバー役 (設定に関係なく、閉じてもトレイに残る)。
    pub server_role: bool,
}

pub fn close_to_tray_status(app: &AppHandle) -> CloseToTrayStatus {
    let (enabled, server_role) = app
        .try_state::<Lifecycle>()
        .map(|l| {
            (
                l.close_to_tray.load(Ordering::SeqCst),
                l.server_role.load(Ordering::SeqCst),
            )
        })
        .unwrap_or((true, false));
    CloseToTrayStatus {
        enabled,
        tray_active: tray_active(app),
        server_role,
    }
}

/// 設定「閉じたときにトレイに残す」を反映する (起動時と、設定を変えたとき)。通常起動では、オンなら
/// トレイアイコンを出し、オフなら消す。サーバー役ではアイコンは常に出したまま。
/// トレイアイコンの作成はメインスレッドで呼ぶ (Linux で作れないとき panic するのを捕まえるため)。
pub fn apply_close_to_tray(app: &AppHandle, enabled: bool) {
    if let Some(l) = app.try_state::<Lifecycle>() {
        l.close_to_tray.store(enabled, Ordering::SeqCst);
    }
    if is_server_role(app) {
        return;
    }
    if enabled {
        install_tray(app);
    } else if cfg!(target_os = "linux") {
        hide_tray(app);
    } else {
        remove_tray(app);
    }
}

/// ウィンドウを閉じてトレイに残ったとき。プロセスで最初の 1 回だけ OS 通知で知らせる。
pub fn on_closed_to_tray(app: &AppHandle) {
    let Some(l) = app.try_state::<Lifecycle>() else {
        return;
    };
    if l.close_notice_shown.swap(true, Ordering::SeqCst) {
        return;
    }
    crate::logging::write_line("info", "main window closed; still running in the tray");
    // 通知の表示 (Linux は D-Bus) でイベントループを待たせないよう、別スレッドで出す。
    let app = app.clone();
    std::thread::spawn(move || {
        use tauri_plugin_notification::NotificationExt;
        if let Err(e) = app
            .notification()
            .builder()
            .title("Crateforge")
            .body(CLOSED_TO_TRAY_NOTICE)
            .show()
        {
            crate::logging::write_line("warn", &format!("tray notice failed: {e}"));
        }
    });
}

#[cfg(target_os = "macos")]
const CLOSED_TO_TRAY_NOTICE: &str =
    "メニューバーで動いています。終了はメニューバーのアイコンのメニューから。";
#[cfg(not(target_os = "macos"))]
const CLOSED_TO_TRAY_NOTICE: &str = "トレイで動いています。終了はトレイのメニューから。";

/// 2 回目の起動が転送されてきた (single-instance のコールバック)。Linux では D-Bus のスレッドから
/// 呼ばれるので、setup や終了処理と並んで走りうる。
pub fn on_second_instance(app: &AppHandle, argv: Vec<String>, cwd: String) {
    let Some(l) = app.try_state::<Lifecycle>() else {
        return;
    };
    let launch = l.gate().offer(Forwarded { argv, cwd });
    if let Some(launch) = launch {
        handle_forwarded(app, launch);
    }
}

/// setup の最後に呼ぶ。setup の途中に届いた起動を処理する。
pub fn finish_setup(app: &AppHandle) {
    let queued = match app.try_state::<Lifecycle>() {
        Some(l) => l.gate().finish_setup(),
        None => return,
    };
    if !queued.is_empty() {
        crate::logging::write_line(
            "info",
            &format!(
                "handling {} launch(es) forwarded during setup",
                queued.len()
            ),
        );
    }
    for launch in queued {
        handle_forwarded(app, launch);
    }
}

/// `server.lock` が取れずに起動を止めた。setup の途中に届いた起動は処理しない。
pub fn abort_setup(app: &AppHandle) {
    if let Some(l) = app.try_state::<Lifecycle>() {
        l.gate().abort_setup();
    }
}

/// 終了が始まった (すべての終了の入口で呼ぶ。何度呼んでもよい)。以後に届いた起動は、終了後に
/// 新しいプロセスとして起動し直す。
pub fn begin_exit(app: &AppHandle) {
    if let Some(l) = app.try_state::<Lifecycle>() {
        l.gate().begin_exit();
    }
}

/// 終了処理の最後 (`RunEvent::Exit`) に呼ぶ。終了の途中に届いた起動を、新しいプロセスとして
/// 起動し直す。新しいプロセスはこのプロセスが終わるのを待ってから動く (`relaunch`)。
pub fn respawn_forwarded(app: &AppHandle) {
    let pending = match app.try_state::<Lifecycle>() {
        Some(l) => l.gate().take_for_respawn(),
        None => return,
    };
    if pending.is_empty() {
        return;
    }
    let exe = match crate::relaunch::own_executable() {
        Ok(exe) => exe,
        Err(e) => {
            crate::logging::write_line("error", &format!("cannot relaunch: {e}"));
            return;
        }
    };
    for launch in pending {
        let args = launch.argv.iter().skip(1).map(std::ffi::OsString::from);
        let mut cmd = crate::relaunch::successor_command(&exe, args);
        if !launch.cwd.is_empty() && Path::new(&launch.cwd).is_dir() {
            cmd.current_dir(&launch.cwd);
        }
        match cmd.spawn() {
            Ok(child) => crate::logging::write_line(
                "info",
                &format!(
                    "relaunched a launch forwarded while exiting (pid={})",
                    child.id()
                ),
            ),
            Err(e) => crate::logging::write_line(
                "error",
                &format!("cannot relaunch a launch forwarded while exiting: {e}"),
            ),
        }
    }
}

fn handle_forwarded(app: &AppHandle, launch: Forwarded) {
    match classify_second_instance(&launch.argv, is_server_role(app)) {
        // `--server` はもう動いている (このプロセスがサーバー役)。
        SecondInstance::Ignore => {
            crate::logging::write_line(
                "info",
                "crateforge --server was started again; this process is already the server",
            );
        }
        SecondInstance::BecomeServer(args) => become_server(app, args, &launch.cwd),
        // ウィンドウを開く (閉じていれば作り直す)。
        SecondInstance::OpenWindow => {
            show_main_window(app);
            let cwd = (!launch.cwd.is_empty()).then(|| PathBuf::from(&launch.cwd));
            let paths = crate::open_with::paths_from_args(&launch.argv, cwd.as_deref());
            crate::open_with::receive(app, paths);
        }
    }
}

/// 通常起動のプロセスへ `crateforge --server` が転送されてきた: このプロセスがサーバー役になる (#324 の 4)。
/// - API サーバーを設定の「有効」に関係なく (起動引数のポート・LAN 公開で) 起動し直す。
/// - `AppCtx` の mode を `Server` にする (`/api/health` の `mode`、`server-port` の書き出し)。
/// - 設定に関係なく、ウィンドウを閉じてもトレイに残る (トレイアイコンが無ければ出す)。
/// - ペアリング要求を標準出力・ログ (と、ウィンドウが無ければ OS 通知) に出す。
///
/// データの置き場所 (`--data-dir`) が違うときは切り替えない (別のライブラリのサーバーにはなれない)。
fn become_server(app: &AppHandle, args: ServerArgs, cwd: &str) {
    let own = app
        .try_state::<LaunchState>()
        .and_then(|s| s.data_dirs.as_ref().map(|d| d.data.clone()));
    if !same_data_dir(args.data_dir.as_deref(), cwd, own.as_deref()) {
        let msg = "crateforge --server was forwarded with a different --data-dir; ignored (quit this app first to serve another library)";
        crate::logging::write_line("warn", msg);
        crate::elog!("crateforge: {msg}");
        return;
    }
    let Some(l) = app.try_state::<Lifecycle>() else {
        return;
    };
    if l.server_role.swap(true, Ordering::SeqCst) {
        return;
    }
    if let Ok(mut g) = l.switched.lock() {
        *g = Some(args);
    }
    crate::logging::write_line(
        "info",
        &format!(
            "switching to the server role (crateforge --server was started, pid={})",
            std::process::id()
        ),
    );
    let ctx = match crate::app_ctx::AppCtx::of(app) {
        Ok(ctx) => ctx,
        Err(e) => {
            crate::logging::write_line("error", &format!("cannot switch to the server role: {e}"));
            return;
        }
    };
    ctx.set_mode(crate::app_ctx::RunMode::Server);
    spawn_pairing_notifier(app, &ctx);

    // トレイアイコンはメインスレッドで作る (作れないときの panic を捕まえるため)。
    let main = app.clone();
    let _ = app.run_on_main_thread(move || {
        install_tray(&main);
        set_tray_tooltip(&main);
    });

    // API サーバーを起動し直す。止めるのに最大 3 秒かかるので、イベントループを止めないよう別スレッドで。
    let app = app.clone();
    std::thread::spawn(move || {
        let ctrl = app
            .try_state::<Mutex<Option<crate::api::ServerControl>>>()
            .and_then(|s| s.lock().ok().and_then(|mut g| g.take()));
        if let Some(c) = ctrl {
            c.stop();
        }
        let server = app.state::<Mutex<Option<crate::api::ServerControl>>>();
        let pairings = app.state::<crate::pairing::PairingRegistry>();
        let valid = app.state::<crate::devices::ValidTokens>();
        match crate::commands::api::start_if_enabled(&app, &server, &pairings, &valid) {
            Ok(()) => {
                let bound = server
                    .lock()
                    .ok()
                    .and_then(|g| g.as_ref().map(|c| c.addr.port()));
                if let Some(port) = bound {
                    let line = crate::server_mode::listening_line(port, &ctx.app_data_dir);
                    crate::logging::write_line("info", &line);
                    crate::server_mode::say(&line);
                }
            }
            Err(e) => {
                let msg = format!("cannot start the API server for the server role: {e}");
                crate::logging::write_line("error", &msg);
                crate::elog!("crateforge: {msg}");
            }
        }
    });
}

/// メインウィンドウを作る (`tauri.conf.json` の label `main` の設定で)。
pub fn create_main_window(app: &AppHandle) -> Result<WebviewWindow, String> {
    #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
    let mut cfg = app
        .config()
        .app
        .windows
        .iter()
        .find(|w| w.label == MAIN_WINDOW)
        .cloned()
        .ok_or_else(|| "tauri.conf.json has no \"main\" window".to_string())?;
    // macOS はツールバーをタイトルバーとして使い、左上の信号機ボタンは OS のものを残す
    // (フロントの `src/lib/windowChrome.ts`。docs/ui-spec.md §2.3.2)。
    // 信号機ボタンの y は上端からの距離ではなく、中心が上端から `y + 2` に来る (wry と tao はタイトルバーの
    // 高さを「ボタンの高さ 16 + y」にし、ボタンは下端から 6 のまま)。y = 26 で 56px の帯
    // (`src/styles.css` の `--cf-titlebar-h`) の中央。横は 14〜68px (`.mac-chrome .cb-brand` の余白)。
    // macOS 26 の SDK でビルドするとボタンの寸法が変わる (14x14、下端から 9) ので、macOS 26 では y = 30 が要る。
    // ビルダーの `traffic_light_position` は wry にしか伝わらない。設定で渡すと tao にも伝わり、
    // フルスクリーンを出たときに OS が戻した位置を tao が直す (tauri#15451)。
    #[cfg(target_os = "macos")]
    {
        cfg.title_bar_style = tauri::TitleBarStyle::Overlay;
        cfg.hidden_title = true;
        cfg.traffic_light_position =
            Some(tauri::utils::config::LogicalPosition { x: 14.0, y: 26.0 });
    }
    let mut builder = WebviewWindowBuilder::from_config(app, &cfg).map_err(|e| e.to_string())?;
    // `--data-dir` で起動したときは、WebView のデータ (localStorage など) もその下に置く。
    if let Some(dirs) = app
        .try_state::<LaunchState>()
        .and_then(|s| s.data_dirs.clone())
    {
        builder = builder.data_directory(dirs.data.join("webview"));
    }
    // Windows は OS のタイトルバーを消し、ツールバーをタイトルバーとして使う
    // (フロントの `src/lib/windowChrome.ts`・`WindowControls.tsx`。docs/ui-spec.md §2.3.2)。
    // 枠なしでも影と端のリサイズが効くよう shadow は明示的にオン (既定もオン。Windows 11 では角も丸くなる)。
    // Linux は OS の枠のまま。
    #[cfg(target_os = "windows")]
    {
        builder = builder.decorations(false).shadow(true);
    }
    let window = builder.build().map_err(|e| e.to_string())?;
    // タスクバーのボタンはウィンドウに付くので、作り直すたびに付ける。
    #[cfg(target_os = "windows")]
    crate::taskbar::attach(&window);
    #[cfg(target_os = "macos")]
    crate::app_menu::set_main_window_open(app, true);
    Ok(window)
}

/// メインウィンドウを前面に出す。無ければ作る (トレイに残して閉じたあと・ウィンドウ無しで起動したとき)。
pub fn show_main_window(app: &AppHandle) {
    let window = match app.get_webview_window(MAIN_WINDOW) {
        Some(w) => w,
        None => match create_main_window(app) {
            Ok(w) => w,
            Err(e) => {
                crate::logging::write_line("error", &format!("cannot open the main window: {e}"));
                crate::elog!("crateforge: cannot open the main window: {e}");
                return;
            }
        },
    };
    let _ = window.unminimize();
    let _ = window.show();
    let _ = window.set_focus();
}

/// メインウィンドウが破棄されたとき (トレイに残して閉じたとき)。次に開くウィンドウのフロントが
/// 「このアプリで開く」のファイルをマウント時に取り出せるよう、受け取りの状態を戻す。
pub fn on_main_window_destroyed(app: &AppHandle) {
    if let Some(p) = app.try_state::<crate::open_with::PendingOpen>() {
        p.frontend_gone();
    }
    #[cfg(target_os = "macos")]
    crate::app_menu::set_main_window_open(app, false);
}

/// トレイの「終了」・`quit_app`: API サーバーを止めてから終了する。`ServerControl::stop` は最大 3 秒待つので、
/// イベントループ (メインスレッド) を止めないよう別スレッドで行う。
pub fn quit(app: &AppHandle) {
    begin_exit(app);
    let app = app.clone();
    std::thread::spawn(move || {
        let ctrl = app
            .try_state::<Mutex<Option<crate::api::ServerControl>>>()
            .and_then(|s| s.lock().ok().and_then(|mut g| g.take()));
        if let Some(c) = ctrl {
            c.stop();
        }
        crate::logging::write_line("info", "quit requested (tray menu or quit_app)");
        app.exit(0);
    });
}

fn tray_tooltip(server_role: bool) -> &'static str {
    if server_role {
        "Crateforge（サーバー）"
    } else {
        "Crateforge"
    }
}

fn set_tray_tooltip(app: &AppHandle) {
    if let Some(t) = app.try_state::<Tray>() {
        if let Ok(g) = t.0.lock() {
            if let Some(tray) = g.as_ref() {
                let _ = tray
                    .icon
                    .set_tooltip(Some(tray_tooltip(is_server_role(app))));
            }
        }
    }
}

/// トレイと macOS の Dock のメニューに出す曲名の最大文字数 (超えた分は `…`)。
const TRAY_TRACK_MAX_CHARS: usize = 50;

/// メニューの先頭に出す今の曲 (`曲名 — アーティスト`)。改行・制御文字と続いた空白は 1 つの空白にする。
pub fn track_label(np: &NowPlaying) -> String {
    if np.track_id.is_none() {
        return "再生していません".to_string();
    }
    let one_line = |s: &str| {
        s.split(|c: char| c.is_control() || c.is_whitespace())
            .filter(|w| !w.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    };
    let mut label = one_line(&np.title);
    if label.is_empty() {
        label.push_str("曲名なし");
    }
    let artist = one_line(&np.artist);
    if !artist.is_empty() {
        label = format!("{label} — {artist}");
    }
    if label.chars().count() > TRAY_TRACK_MAX_CHARS {
        let head: String = label.chars().take(TRAY_TRACK_MAX_CHARS - 1).collect();
        label = format!("{}…", head.trim_end());
    }
    label
}

/// トレイのメニューに出す今の曲 ([`track_label`])。`&` はメニューのアクセスキーの印なので `&&` にする
/// (muda が Windows / macOS / GTK のどれでも `&` 1 文字に戻す)。
fn tray_track_label(np: &NowPlaying) -> String {
    track_label(np).replace('&', "&&")
}

/// メニューの項目が選ばれたとき。`Builder::on_menu_event` で起動時に 1 回だけ登録する
/// (`TrayIconBuilder::on_menu_event` はトレイを消しても登録が残り、設定でトレイを出し直すたびに
/// 増えるので、1 回のクリックで何度も実行されてしまう)。macOS のメニューバーの項目もここに届く
/// (id は `menubar:` で始まる)。
pub fn on_menu_event(app: &AppHandle, event: MenuEvent) {
    #[cfg(target_os = "macos")]
    if crate::app_menu::on_menu_event(app, event.id().as_ref()) {
        return;
    }
    match event.id().as_ref() {
        "toggle" => crate::smtc::dispatch(app, MediaAction::Toggle),
        "previous" => crate::smtc::dispatch(app, MediaAction::Previous),
        "next" => crate::smtc::dispatch(app, MediaAction::Next),
        "open" => show_main_window(app),
        "quit" => quit(app),
        _ => {}
    }
}

/// トレイのメニューの曲名と「再生」/「一時停止」を合わせる (トレイを作っていなければ何もしない。隠しているあいだも
/// 合わせておき、出し直したときに今の状態にする)。メインスレッドで呼ぶ。
pub fn update_tray_now_playing(app: &AppHandle, np: &NowPlaying) {
    // 項目を取り出してロックを離してから書き換える (OS を呼ぶあいだロックを握らない)。
    let items = app.try_state::<Tray>().and_then(|t| {
        let slot = t.0.lock().unwrap_or_else(|e| e.into_inner());
        slot.as_ref().map(|p| (p.track.clone(), p.toggle.clone()))
    });
    if let Some((track, toggle)) = items {
        let _ = track.set_text(tray_track_label(np));
        let _ = toggle.set_text(np.toggle_label());
    }
}

/// トレイアイコンを作る。メニューは、今の曲 (選べない) / 再生・一時停止、前の曲、次の曲 /
/// ウィンドウを開く、終了。左クリックでもウィンドウを開く
/// (Linux の AppIndicator はクリックを通知しないのでメニューから)。
fn build_tray(app: &AppHandle) -> tauri::Result<TrayParts> {
    use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

    let np = crate::smtc::now_playing(app);
    let item = |id: &str, text: &str, enabled: bool| {
        MenuItem::with_id(app, id, text, enabled, None::<&str>)
    };
    let track = item("track", &tray_track_label(&np), false)?;
    let toggle = item("toggle", np.toggle_label(), true)?;
    let menu = Menu::with_items(
        app,
        &[
            &track,
            &PredefinedMenuItem::separator(app)?,
            &toggle,
            &item("previous", crate::smtc::LABEL_PREVIOUS, true)?,
            &item("next", crate::smtc::LABEL_NEXT, true)?,
            &PredefinedMenuItem::separator(app)?,
            &item("open", "ウィンドウを開く", true)?,
            &item("quit", "終了", true)?,
        ],
    )?;
    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .menu(&menu)
        .show_menu_on_left_click(false)
        .tooltip(tray_tooltip(is_server_role(app)))
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main_window(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    Ok(TrayParts {
        icon: builder.build(app)?,
        visible: true,
        track,
        toggle,
    })
}

/// トレイアイコンを出す (既に出ていれば何もしない。隠していれば出し直す)。メインスレッドで呼ぶ。失敗しても続ける
/// (ログに残す)。Linux では AppIndicator のライブラリが無いと tray-icon が panic するので、
/// それも失敗として扱う。通常起動でトレイを作れなければ、閉じたら終了する ([`keeps_running`])。
pub fn install_tray(app: &AppHandle) {
    let Some(holder) = app.try_state::<Tray>() else {
        return;
    };
    let mut slot = holder.0.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(tray) = slot.as_mut() {
        if !tray.visible {
            set_tray_visible(tray, true);
        }
        return;
    }
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| build_tray(app)))
        .map(|r| r.map_err(|e| e.to_string()))
        .unwrap_or_else(|_| Err("tray icon creation panicked".into()));
    match result {
        Ok(tray) => {
            crate::logging::write_line("info", "tray icon created");
            *slot = Some(tray);
        }
        Err(e) => {
            let msg = if is_server_role(app) {
                format!(
                    "cannot create the tray icon ({e}); the server keeps running. Open the window by starting crateforge again, or stop it with Ctrl+C"
                )
            } else {
                format!("cannot create the tray icon ({e}); closing the window quits the app")
            };
            crate::logging::write_line("warn", &msg);
            crate::elog!("crateforge: {msg}");
        }
    }
}

/// トレイアイコンを隠す (Linux で設定「閉じたときにトレイに残す」をオフにしたとき)。作り直すと出てこないので、
/// 消さずに残す: libappindicator クレートは `AppIndicator` を drop しても C のオブジェクトを解放せず、D-Bus の
/// 登録が残る。同じ ID で作り直したアイコンは登録できず、メニューが空の古いアイコンが見えないまま残る。
fn hide_tray(app: &AppHandle) {
    if let Some(t) = app.try_state::<Tray>() {
        let mut slot = t.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(tray) = slot.as_mut().filter(|p| p.visible) {
            set_tray_visible(tray, false);
        }
    }
}

fn set_tray_visible(tray: &mut TrayParts, visible: bool) {
    let action = if visible { "show" } else { "hide" };
    match tray.icon.set_visible(visible) {
        Ok(()) => {
            tray.visible = visible;
            crate::logging::write_line("info", &format!("tray icon: {action}"));
        }
        Err(e) => {
            crate::logging::write_line("warn", &format!("cannot {action} the tray icon: {e}"));
        }
    }
}

/// トレイアイコンを消す (Linux 以外で設定「閉じたときにトレイに残す」をオフにしたときと、終了するとき)。
/// 終了時も自分で消さないと、[`Tray`] が持ったままなので、アイコンの後片付け (Linux の一時フォルダなど) がされない。
pub fn remove_tray(app: &AppHandle) {
    let removed = app
        .try_state::<Tray>()
        .and_then(|t| t.0.lock().ok().and_then(|mut g| g.take()));
    if removed.is_some() {
        drop(removed);
        let _ = app.remove_tray_by_id(TRAY_ID);
        crate::logging::write_line("info", "tray icon removed");
    }
}

/// `server.lock` を取る。取れない (ほかのプロセスが持っている) ときは少し待って取り直す
/// (終了中のデスクトップがまだロックを持っていることがあるため。#324)。ヘッドレスのサーバーが
/// 動いているなら、待っても取れない。
pub fn acquire_data_dir_lock(app_data_dir: &Path) -> std::io::Result<Option<std::fs::File>> {
    const RETRY_FOR: std::time::Duration = std::time::Duration::from_secs(3);
    let start = std::time::Instant::now();
    loop {
        match crate::server_mode::acquire_lock(app_data_dir)? {
            Some(lock) => return Ok(Some(lock)),
            None if start.elapsed() >= RETRY_FOR => return Ok(None),
            None => std::thread::sleep(std::time::Duration::from_millis(100)),
        }
    }
}

/// ペアリング要求の知らせ方 (デスクトップビルドの全起動): 標準出力とログには常に (ヘッドレスと同じ行) 出し、
/// メインウィンドウが無いときは OS 通知も出す (ウィンドウがあればフロントの承認ダイアログが出る)。
/// 通知を出せなければ、標準出力とログだけになる。
/// 1 プロセスで 1 回だけ始める (通常起動のあとでサーバー役に切り替えても二重に知らせない)。
pub fn spawn_pairing_notifier(app: &AppHandle, ctx: &crate::app_ctx::AppCtx) {
    static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if STARTED.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    let app = app.clone();
    crate::server_mode::spawn_pairing_logger(ctx.events.subscribe(), move |data| {
        if app.get_webview_window(MAIN_WINDOW).is_none() {
            notify_pairing(&app, data);
        }
    });
}

fn notify_pairing(app: &AppHandle, data: &serde_json::Value) {
    use tauri_plugin_notification::NotificationExt;
    let code = data["code"].as_str().unwrap_or("");
    let device = data["deviceName"]
        .as_str()
        .filter(|d| !d.trim().is_empty())
        .unwrap_or("不明な端末");
    // 端末名は相手の申告なので、制御文字を落として短くする。
    let device: String = device
        .chars()
        .filter(|c| !c.is_control())
        .take(40)
        .collect();
    let body = format!(
        "「{device}」が接続しようとしています（コード {code}）。トレイの「ウィンドウを開く」か crateforge pair approve {code} で承認します。"
    );
    if let Err(e) = app
        .notification()
        .builder()
        .title("Crateforge: ペアリングの要求")
        .body(body)
        .show()
    {
        crate::logging::write_line("warn", &format!("pairing notification failed: {e}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(a: &[&str]) -> Vec<String> {
        std::iter::once("crateforge")
            .chain(a.iter().copied())
            .map(String::from)
            .collect()
    }

    #[test]
    fn close_to_tray_setting_defaults_to_on() {
        // 仕様 (#324): 「閉じたときにトレイに残す」は既定でオン。明示的に "false" のときだけオフ。
        assert!(parse_close_to_tray(None));
        assert!(parse_close_to_tray(Some("true")));
        assert!(!parse_close_to_tray(Some("false")));
    }

    fn playing(title: &str, artist: &str) -> NowPlaying {
        NowPlaying {
            track_id: Some(1),
            title: title.into(),
            artist: artist.into(),
            album: String::new(),
            is_playing: true,
        }
    }

    #[test]
    fn tray_track_label_formats_title_and_artist() {
        assert_eq!(tray_track_label(&NowPlaying::default()), "再生していません");
        assert_eq!(tray_track_label(&playing("曲", "人")), "曲 — 人");
        assert_eq!(tray_track_label(&playing("曲", " ")), "曲");
        assert_eq!(tray_track_label(&playing("", "人")), "曲名なし — 人");
        // 改行・タブ・制御文字はメニューの表示を崩すので空白にまとめる。
        assert_eq!(
            tray_track_label(&playing("a\r\nb\tc\u{0}d", "x  y\n")),
            "a b c d — x y"
        );
    }

    #[test]
    fn tray_track_label_escapes_ampersand() {
        assert_eq!(
            tray_track_label(&playing("Sun & Moon", "Above & Beyond")),
            "Sun && Moon — Above && Beyond"
        );
        assert_eq!(tray_track_label(&playing("A&&B", "")), "A&&&&B");
        // Dock のメニューは AppKit で直接作るので、エスケープしない。
        assert_eq!(track_label(&playing("A & B", "C&D")), "A & B — C&D");
    }

    #[test]
    fn tray_track_label_is_truncated_by_chars() {
        let max = "あ".repeat(TRAY_TRACK_MAX_CHARS);
        assert_eq!(tray_track_label(&playing(&max, "")), max);
        let cut = tray_track_label(&playing(&format!("{max}い"), "人"));
        assert_eq!(cut.chars().count(), TRAY_TRACK_MAX_CHARS);
        assert!(cut.ends_with("あ…"));
        // 切り詰めは `&` を `&&` にする前 (途中で切って `&` が 1 つ余らないように)。
        let amps = tray_track_label(&playing(&"&".repeat(TRAY_TRACK_MAX_CHARS + 1), ""));
        assert_eq!(amps, format!("{}…", "&&".repeat(TRAY_TRACK_MAX_CHARS - 1)));
    }

    #[test]
    fn keeps_running_on_close_rules() {
        // 通常起動: 設定がオンで、トレイアイコンが出ているときだけ残る。
        assert!(keeps_running_on_close(false, true, true));
        assert!(!keeps_running_on_close(false, false, true));
        // トレイアイコンを作れなかった (Linux で AppIndicator が無いなど): 見えないプロセスを残さず終了する。
        assert!(!keeps_running_on_close(false, true, false));
        assert!(!keeps_running_on_close(false, false, false));
        // サーバー役 (--server のトレイ常駐・切り替わった): 設定・アイコンに関係なく残る。
        assert!(keeps_running_on_close(true, false, false));
        assert!(keeps_running_on_close(true, true, true));
    }

    #[test]
    fn exit_is_prevented_only_when_the_window_was_closed() {
        // 最後のウィンドウを閉じた (code None): 残す設定なら止める。
        assert!(should_prevent_exit(true, None));
        assert!(!should_prevent_exit(false, None));
        // app.exit(n) (トレイの「終了」・quit_app・更新の再起動) は Some: 常に終了する。
        assert!(!should_prevent_exit(true, Some(0)));
        assert!(!should_prevent_exit(true, Some(1)));
        assert!(!should_prevent_exit(false, Some(0)));
    }

    #[test]
    fn second_instance_routing() {
        use SecondInstance::*;
        for server_role in [false, true] {
            assert_eq!(
                classify_second_instance(&argv(&[]), server_role),
                OpenWindow
            );
            assert_eq!(
                classify_second_instance(&argv(&["/m/a.flac"]), server_role),
                OpenWindow
            );
            assert_eq!(
                classify_second_instance(&argv(&["--data-dir", "/tmp/cf"]), server_role),
                OpenWindow
            );
            // argv[0] は実行ファイル (名前が --server でも見ない)。
            assert_eq!(
                classify_second_instance(&["--server".to_string()], server_role),
                OpenWindow
            );
        }
        // 既にサーバー役: --server は何もしない。
        assert_eq!(classify_second_instance(&argv(&["--server"]), true), Ignore);
        assert_eq!(
            classify_second_instance(&argv(&["--port", "0", "--server", "--lan"]), true),
            Ignore
        );
    }

    #[test]
    fn server_launch_switches_a_normal_instance_to_the_server_role() {
        // 仕様変更 (#324 の 4): 通常起動のプロセスへ --server が転送されたら、サーバー役に切り替わる。
        assert_eq!(
            classify_second_instance(&argv(&["--server"]), false),
            SecondInstance::BecomeServer(ServerArgs::default())
        );
        assert_eq!(
            classify_second_instance(&argv(&["--server", "--port", "9000", "--lan"]), false),
            SecondInstance::BecomeServer(ServerArgs {
                port: Some(9000),
                lan: Some(true),
                ..ServerArgs::default()
            })
        );
        // 解析できない argv (普通は 2 回目のプロセスが先に弾く) は何もしない。
        assert_eq!(
            classify_second_instance(&argv(&["--server", "--bogus"]), false),
            SecondInstance::Ignore
        );
    }

    #[test]
    fn server_switch_requires_the_same_data_dir() {
        let own = Path::new("/data/cf");
        assert!(same_data_dir(None, "/home/u", None));
        assert!(same_data_dir(Some(Path::new("/data/cf")), "/x", Some(own)));
        // 相対パスは 2 回目のプロセスの作業ディレクトリから解決する。
        assert!(same_data_dir(Some(Path::new("cf")), "/data", Some(own)));
        assert!(!same_data_dir(Some(Path::new("/other")), "/x", Some(own)));
        assert!(!same_data_dir(Some(Path::new("/data/cf")), "/x", None));
        assert!(!same_data_dir(None, "/x", Some(own)));
    }

    fn fwd(a: &str) -> Forwarded {
        Forwarded {
            argv: argv(&[a]),
            cwd: "/tmp".into(),
        }
    }

    #[test]
    fn launches_during_setup_are_queued_until_setup_finishes() {
        // #324 の 5: setup の途中に届いた起動は捨てずに溜め、setup の最後に届いた順で処理する。
        let mut g = LaunchGate::default();
        assert_eq!(g.offer(fwd("a.flac")), None);
        assert_eq!(g.offer(fwd("b.flac")), None);
        assert_eq!(g.finish_setup(), vec![fwd("a.flac"), fwd("b.flac")]);
        // setup のあとはすぐ処理する。
        assert_eq!(g.offer(fwd("c.flac")), Some(fwd("c.flac")));
        assert!(g.finish_setup().is_empty());
    }

    #[test]
    fn launches_are_dropped_when_setup_is_aborted() {
        // server.lock が取れずに起動を止めたときは処理しない (以前と同じ)。
        let mut g = LaunchGate::default();
        assert_eq!(g.offer(fwd("a.flac")), None);
        g.abort_setup();
        assert!(g.finish_setup().is_empty());
        assert_eq!(g.offer(fwd("b.flac")), None);
        g.begin_exit();
        assert!(g.take_for_respawn().is_empty());
    }

    #[test]
    fn launches_while_exiting_are_relaunched_after_exit() {
        // #324 の 1 / 3: 終了の途中に届いた起動は、終了後に新しいプロセスとして起動し直す。
        let mut g = LaunchGate::default();
        g.finish_setup();
        g.begin_exit();
        g.begin_exit(); // 何度呼んでもよい
        assert_eq!(g.offer(fwd("--server")), None);
        assert_eq!(g.take_for_respawn(), vec![fwd("--server")]);
        // 起動し直したあとは受け付けない。
        assert_eq!(g.offer(fwd("x")), None);
        assert!(g.take_for_respawn().is_empty());
    }

    #[test]
    fn launches_queued_during_setup_survive_an_early_exit() {
        let mut g = LaunchGate::default();
        assert_eq!(g.offer(fwd("a.flac")), None);
        g.begin_exit();
        assert!(g.finish_setup().is_empty());
        assert_eq!(g.take_for_respawn(), vec![fwd("a.flac")]);
    }

    #[test]
    fn main_window_config_is_unchanged() {
        // 通常起動の見た目を変えないよう、メインウィンドウの属性を固定する。Tauri の自動生成は止めて
        // (`create: false`)、setup / 2 回目の起動 / トレイから `from_config` で作る。
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let windows = conf["app"]["windows"].as_array().unwrap();
        assert_eq!(windows.len(), 1);
        let w = &windows[0];
        assert_eq!(w["label"], MAIN_WINDOW);
        assert_eq!(w["create"], false);
        assert_eq!(w["title"], "Crateforge");
        assert_eq!(w["width"], 1280);
        assert_eq!(w["height"], 800);
        assert_eq!(w["minWidth"], 1024);
        assert_eq!(w["minHeight"], 600);
        // capabilities (default.json) はこの label を前提にしている。
        let cap: serde_json::Value =
            serde_json::from_str(include_str!("../capabilities/default.json")).unwrap();
        assert_eq!(cap["windows"][0], MAIN_WINDOW);
    }

    #[test]
    fn data_dir_lock_excludes_headless_server() {
        // デスクトップとヘッドレスは同じ server.lock を取る: 片方が持っていればもう片方は取れない。
        let dir = tempfile::tempdir().unwrap();
        let desktop = crate::server_mode::acquire_lock(dir.path()).unwrap();
        assert!(desktop.is_some());
        assert!(crate::server_mode::acquire_lock(dir.path())
            .unwrap()
            .is_none());
        drop(desktop);
        assert!(crate::server_mode::acquire_lock(dir.path())
            .unwrap()
            .is_some());
    }
}

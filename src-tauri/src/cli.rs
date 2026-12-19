//! 起動引数の解析と、デスクトップ以外の起動 (サーバー常駐・`pair` / `autostart` CLI) への振り分け (#88)。
//!
//! Tauri の Builder を作る前 (`lib.rs` の `run()` の冒頭) で呼ぶ。Tauri を起動する場合
//! (通常のデスクトップ起動と、表示のある環境の `--server` = トレイ常駐) は [`Dispatch::Desktop`] を返し、
//! それ以外はその場で処理して終了コードを返す。
//!
//! 依存を増やさないため手書きにしている (オプションは数個で、clap を入れるとバイナリと
//! ビルド時間が増えるわりに得るものが少ない)。
//!
//! デスクトップ起動を壊さないことを最優先にする:
//! - `--server` / `--headless` も無く、先頭が `pair` / `autostart` / `--help` / `--version` でもなければ
//!   すべてデスクトップ起動。未知のフラグ (OS や起動ツールが付けるもの) があってもエラーにしない
//!   (`--data-dir` だけは解釈する)。
//! - 「このアプリで開く」のファイルパスは従来どおり `open_with::paths_from_args` が拾う
//!   (`-` で始まる引数はそちらでパス扱いしない)。

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use crate::devices::DeviceRole;

/// 使い方 (`--help`)。
#[cfg(feature = "desktop")]
pub const USAGE: &str = "\
Usage:
  crateforge [--data-dir <PATH>] [FILE...]
                                       Start the desktop app (optionally open audio files)
  crateforge --server [OPTIONS]        Run the API server without opening a window
                                       (stays in the system tray when a display is available)
  crateforge pair list [OPTIONS]       List pending pairing requests of the running instance
  crateforge pair approve <CODE> [--role remote|sync] [OPTIONS]
                                       Approve a pairing request of the running instance
  crateforge relocate --from <PREFIX> --to <PREFIX> [--dry-run] [OPTIONS]
                                       Rewrite the file paths of tracks under PREFIX (files are not moved)
  crateforge relocate suggest [OPTIONS]
                                       List folders that hold many missing tracks (candidates for --from)
  crateforge autostart enable|disable|status
                                       Start `crateforge --server` at login (or stop doing so)
  crateforge --help | --version

Server options:
  --headless           Never initialize the GUI toolkit, even with a display (no tray, no remote playback)
  --port <N>           Listen port (default: the port saved in the settings, 8787)
  --lan | --no-lan     Expose to the LAN or not (default: the saved setting)
  --data-dir <PATH>    Use PATH for the library database, cache and logs

Pair / relocate options:
  --port <N>           Port of the running instance (default: the running server's port)
  --data-dir <PATH>    Data directory of the running instance

Exit codes (pair): 0 = ok, 2 = code not found, 3 = cannot connect to the server, 1 = other errors
Exit codes (relocate): 0 = ok, 3 = cannot connect to the server, 1 = other errors (e.g. invalid prefix)
Exit codes (autostart): 0 = ok, 1 = error
";

/// 使い方 (`--help`)、サーバー専用ビルド版 (引数なしの行はデスクトップ起動なので出さない)。
#[cfg(not(feature = "desktop"))]
pub const USAGE: &str = "\
Usage:
  crateforge                           (server-only build: run with --server)
  crateforge --server [OPTIONS]        Run the API server without the desktop window
  crateforge pair list [OPTIONS]       List pending pairing requests of the running instance
  crateforge pair approve <CODE> [--role remote|sync] [OPTIONS]
                                       Approve a pairing request of the running instance
  crateforge relocate --from <PREFIX> --to <PREFIX> [--dry-run] [OPTIONS]
                                       Rewrite the file paths of tracks under PREFIX (files are not moved)
  crateforge relocate suggest [OPTIONS]
                                       List folders that hold many missing tracks (candidates for --from)
  crateforge --help | --version

Server options:
  --headless           Never initialize the GUI toolkit (for machines without a display)
  --port <N>           Listen port (default: the port saved in the settings, 8787)
  --lan | --no-lan     Expose to the LAN or not (default: the saved setting)
  --data-dir <PATH>    Use PATH for the library database, cache and logs

Pair / relocate options:
  --port <N>           Port of the running instance (default: the running server's port)
  --data-dir <PATH>    Data directory of the running instance

Exit codes (pair): 0 = ok, 2 = code not found, 3 = cannot connect to the server, 1 = other errors
Exit codes (relocate): 0 = ok, 3 = cannot connect to the server, 1 = other errors (e.g. invalid prefix)
";

/// 使い方の誤りの終了コード (sysexits の EX_USAGE)。`pair` の 2 / 3 と区別するため。
pub const EXIT_USAGE: i32 = 64;

/// サーバー専用ビルド (`--no-default-features`、#88) をデスクトップとして起動しようとしたときの案内。
#[cfg(not(feature = "desktop"))]
pub const SERVER_ONLY_MESSAGE: &str =
    "このビルドはサーバー専用です。`--server` で起動してください (This build is server-only. Run it with `--server`.)";

/// サーバー専用ビルドで `autostart` が指定されたときの案内。
#[cfg(not(feature = "desktop"))]
pub const SERVER_AUTOSTART_MESSAGE: &str =
    "サーバービルドでは autostart は使えません。systemd などを使ってください (Use systemd or similar to start the server-only build at boot.)";

/// `--server` のオプション。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServerArgs {
    /// `--headless`: GUI ツールキットを一切初期化しない。
    pub headless: bool,
    /// `--port`: 設定のポートを上書きする。
    pub port: Option<u16>,
    /// `--lan` / `--no-lan`: 設定の LAN 公開を上書きする。
    pub lan: Option<bool>,
    /// `--data-dir`: データの置き場所をすべてこの下にする。
    pub data_dir: Option<PathBuf>,
}

/// `pair` サブコマンド共通のオプション。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PairArgs {
    pub port: Option<u16>,
    pub data_dir: Option<PathBuf>,
}

/// `autostart` サブコマンド。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutostartAction {
    Enable,
    Disable,
    Status,
}

/// 解析結果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// 従来どおりのデスクトップ起動 (ファイルパスは `open_with` が別途拾う)。
    /// `--data-dir` があればデータの置き場所をすべてその下にする。
    Desktop {
        data_dir: Option<PathBuf>,
    },
    Help,
    Version,
    Server(ServerArgs),
    PairList(PairArgs),
    PairApprove {
        code: String,
        role: DeviceRole,
        args: PairArgs,
    },
    Autostart(AutostartAction),
    /// `relocate --from <p> --to <p> [--dry-run]`: 起動中のインスタンスでパスを一括で付け替える。
    Relocate {
        from: String,
        to: String,
        dry_run: bool,
        args: PairArgs,
    },
    /// `relocate suggest`: 付け替え元の候補を出す。
    RelocateSuggest(PairArgs),
}

/// `--name value` / `--name=value` の値を取り出す。`it` は `--name` の次の位置を指す。
fn take_value<'a>(
    name: &str,
    inline: Option<&'a str>,
    it: &mut std::slice::Iter<'a, String>,
) -> Result<&'a str, String> {
    if let Some(v) = inline {
        return Ok(v);
    }
    it.next()
        .map(String::as_str)
        .ok_or_else(|| format!("{name} requires a value"))
}

fn parse_port(v: &str) -> Result<u16, String> {
    v.parse::<u16>().map_err(|_| format!("invalid port: {v}"))
}

/// 起動引数 (`args[0]` は実行ファイル) を解析する。
pub fn parse(args: &[String]) -> Result<Command, String> {
    let rest = args.get(1..).unwrap_or(&[]);
    match rest.first().map(String::as_str) {
        Some("--help") | Some("-h") | Some("help") => return Ok(Command::Help),
        Some("--version") | Some("-V") => return Ok(Command::Version),
        Some("pair") => return parse_pair(&rest[1..]),
        Some("autostart") => return parse_autostart(&rest[1..]),
        Some("relocate") => return parse_relocate(&rest[1..]),
        _ => {}
    }
    // `--server` (または `--server` 専用の `--headless`) があるときだけサーバー起動として厳密に解析する。
    // それ以外は、未知のフラグがあってもデスクトップ起動のまま (起動を妨げない)。
    if rest.iter().any(|a| a == "--server" || a == "--headless") {
        return parse_server(rest).map(Command::Server);
    }
    Ok(Command::Desktop {
        data_dir: parse_desktop_data_dir(rest)?,
    })
}

/// デスクトップ起動の `--data-dir` だけを拾う。ほかの引数 (ファイルパス・OS が付けるフラグ) は
/// 見ないので、未知のフラグでも起動を止めない。
fn parse_desktop_data_dir(rest: &[String]) -> Result<Option<PathBuf>, String> {
    let mut out = None;
    let mut it = rest.iter();
    while let Some(arg) = it.next() {
        let (name, inline) = match arg.split_once('=') {
            Some((n, v)) if n.starts_with("--") => (n, Some(v)),
            _ => (arg.as_str(), None),
        };
        if name == "--data-dir" {
            out = Some(PathBuf::from(take_value(name, inline, &mut it)?));
        }
    }
    Ok(out)
}

fn parse_autostart(rest: &[String]) -> Result<Command, String> {
    let action = match rest.first().map(String::as_str) {
        Some("enable") => AutostartAction::Enable,
        Some("disable") => AutostartAction::Disable,
        Some("status") => AutostartAction::Status,
        Some(other) => {
            return Err(format!(
                "unknown autostart subcommand: {other} (enable | disable | status)"
            ))
        }
        None => return Err("autostart requires a subcommand: enable | disable | status".into()),
    };
    if let Some(extra) = rest.get(1) {
        return Err(format!("unexpected argument: {extra}"));
    }
    Ok(Command::Autostart(action))
}

fn parse_server(rest: &[String]) -> Result<ServerArgs, String> {
    let mut out = ServerArgs::default();
    let mut server = false;
    let mut it = rest.iter();
    while let Some(arg) = it.next() {
        let (name, inline) = match arg.split_once('=') {
            Some((n, v)) if n.starts_with("--") => (n, Some(v)),
            _ => (arg.as_str(), None),
        };
        match name {
            "--server" => server = true,
            "--headless" => out.headless = true,
            "--lan" | "--no-lan" => {
                let v = name == "--lan";
                if out.lan.is_some_and(|prev| prev != v) {
                    return Err("--lan and --no-lan cannot be used together".into());
                }
                out.lan = Some(v);
            }
            "--port" => out.port = Some(parse_port(take_value(name, inline, &mut it)?)?),
            "--data-dir" => out.data_dir = Some(PathBuf::from(take_value(name, inline, &mut it)?)),
            other => return Err(format!("unknown argument for --server: {other}")),
        }
    }
    if !server {
        return Err("--headless requires --server".into());
    }
    Ok(out)
}

fn parse_pair(rest: &[String]) -> Result<Command, String> {
    let sub = rest
        .first()
        .ok_or_else(|| "pair requires a subcommand: list | approve <CODE>".to_string())?;
    let mut args = PairArgs::default();
    let mut role: Option<DeviceRole> = None;
    let mut code: Option<String> = None;
    let mut it = rest[1..].iter();
    while let Some(arg) = it.next() {
        let (name, inline) = match arg.split_once('=') {
            Some((n, v)) if n.starts_with("--") => (n, Some(v)),
            _ => (arg.as_str(), None),
        };
        match name {
            "--port" => args.port = Some(parse_port(take_value(name, inline, &mut it)?)?),
            "--data-dir" => args.data_dir = Some(PathBuf::from(take_value(name, inline, &mut it)?)),
            "--role" if sub == "approve" => {
                role = Some(match take_value(name, inline, &mut it)? {
                    "remote" => DeviceRole::Remote,
                    "sync" => DeviceRole::Sync,
                    other => return Err(format!("invalid role: {other} (remote | sync)")),
                })
            }
            flag if flag.starts_with('-') => return Err(format!("unknown argument: {flag}")),
            positional if sub == "approve" && code.is_none() => code = Some(positional.to_string()),
            extra => return Err(format!("unexpected argument: {extra}")),
        }
    }
    match sub.as_str() {
        "list" => Ok(Command::PairList(args)),
        "approve" => Ok(Command::PairApprove {
            code: code.ok_or_else(|| "pair approve requires <CODE>".to_string())?,
            role: role.unwrap_or_default(),
            args,
        }),
        other => Err(format!("unknown pair subcommand: {other} (list | approve)")),
    }
}

fn parse_relocate(rest: &[String]) -> Result<Command, String> {
    let suggest = rest.first().map(String::as_str) == Some("suggest");
    let mut args = PairArgs::default();
    let mut from: Option<String> = None;
    let mut to: Option<String> = None;
    let mut dry_run = false;
    let mut it = rest[usize::from(suggest)..].iter();
    while let Some(arg) = it.next() {
        let (name, inline) = match arg.split_once('=') {
            Some((n, v)) if n.starts_with("--") => (n, Some(v)),
            _ => (arg.as_str(), None),
        };
        match name {
            "--port" => args.port = Some(parse_port(take_value(name, inline, &mut it)?)?),
            "--data-dir" => args.data_dir = Some(PathBuf::from(take_value(name, inline, &mut it)?)),
            "--from" if !suggest => from = Some(take_value(name, inline, &mut it)?.to_string()),
            "--to" if !suggest => to = Some(take_value(name, inline, &mut it)?.to_string()),
            "--dry-run" if !suggest && inline.is_none() => dry_run = true,
            flag if flag.starts_with('-') => return Err(format!("unknown argument: {flag}")),
            extra => return Err(format!("unexpected argument: {extra}")),
        }
    }
    if suggest {
        return Ok(Command::RelocateSuggest(args));
    }
    match (from, to) {
        (Some(from), Some(to)) if !from.trim().is_empty() && !to.trim().is_empty() => {
            Ok(Command::Relocate {
                from,
                to,
                dry_run,
                args,
            })
        }
        _ => {
            Err("relocate requires --from <PREFIX> and --to <PREFIX> (or: relocate suggest)".into())
        }
    }
}

/// 表示サーバーがあるか (`DISPLAY` か `WAYLAND_DISPLAY` が空でない)。
pub fn has_display(display: Option<&OsStr>, wayland_display: Option<&OsStr>) -> bool {
    display.is_some_and(|v| !v.is_empty()) || wayland_display.is_some_and(|v| !v.is_empty())
}

/// Tauri の App を作らずに (GTK を初期化せずに) 動かすべきか。
/// `--headless` が付いている、または X11 / Wayland で動く OS (Linux / BSD) で表示サーバーが無いとき。
/// Linux の Tauri (tao / wry) は起動時に GTK を初期化し、表示サーバーが無いと panic するため。
/// env は引数で受け取る (テストで環境変数を書き換えずに済むように)。
pub fn should_run_headless(
    explicit_headless: bool,
    uses_x11_or_wayland: bool,
    display: Option<&OsStr>,
    wayland_display: Option<&OsStr>,
) -> bool {
    explicit_headless || (uses_x11_or_wayland && !has_display(display, wayland_display))
}

/// `--server` をどう動かすか。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerLaunch {
    /// Tauri の App を作らない (GTK を初期化しない)。`server_mode::run`。
    Headless,
    /// ウィンドウ無しの Tauri App + トレイ常駐。再生・Cast・OS メディアコントロールも生きる。
    Tray,
}

/// `--server` の動かし方を決める。トレイ常駐にするのは、デスクトップビルドで、`--headless` が無く、
/// 表示がある (Windows / macOS、または `DISPLAY` か `WAYLAND_DISPLAY` のある Linux / BSD) とき。
/// サーバー専用ビルド (`desktop_build = false`) は Tauri を含まないので常にヘッドレス。
pub fn server_launch(
    explicit_headless: bool,
    desktop_build: bool,
    uses_x11_or_wayland: bool,
    display: Option<&OsStr>,
    wayland_display: Option<&OsStr>,
) -> ServerLaunch {
    if !desktop_build
        || should_run_headless(
            explicit_headless,
            uses_x11_or_wayland,
            display,
            wayland_display,
        )
    {
        ServerLaunch::Headless
    } else {
        ServerLaunch::Tray
    }
}

/// この OS の GUI が X11 / Wayland (= 表示サーバーの有無を env で判定できる) か。
pub const USES_X11_OR_WAYLAND: bool = cfg!(any(
    target_os = "linux",
    target_os = "freebsd",
    target_os = "dragonfly",
    target_os = "netbsd",
    target_os = "openbsd"
));

/// Windows のリリースビルドは `windows_subsystem = "windows"` (コンソール無し) なので、
/// そのままでは CLI の出力がどこにも出ない。標準出力か標準エラーが無いときだけ、起動元
/// (cmd / PowerShell) のコンソールにつなぐ。リダイレクト (`> out.txt`) で既にあるハンドルは
/// そのまま使う (標準出力だけリダイレクトしたときも、標準エラーはコンソールに出る)。
/// コンソールにつないだら `true`。
///
/// GUI サブシステムの exe なので、対話シェルは終了を待たない (終了コードを使うときは
/// `start /wait` や `Start-Process -Wait`、またはバッチ / スクリプトから呼ぶ。ドキュメントに記載)。
/// windows-sys を直接依存に足さずに済むよう、kernel32 の関数だけを宣言して呼ぶ。
#[cfg(windows)]
pub fn attach_parent_console() -> bool {
    #[link(name = "kernel32")]
    extern "system" {
        fn AttachConsole(dw_process_id: u32) -> i32;
        fn GetStdHandle(n_std_handle: u32) -> *mut std::ffi::c_void;
    }
    const ATTACH_PARENT_PROCESS: u32 = u32::MAX; // (DWORD)-1
    const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
    const STD_ERROR_HANDLE: u32 = -12i32 as u32;
    fn missing(h: *mut std::ffi::c_void) -> bool {
        h.is_null() || h as isize == -1
    }
    // SAFETY: どれも引数に値を渡すだけの Win32 API で、メモリを共有しない。
    unsafe {
        if missing(GetStdHandle(STD_OUTPUT_HANDLE)) || missing(GetStdHandle(STD_ERROR_HANDLE)) {
            AttachConsole(ATTACH_PARENT_PROCESS) != 0
        } else {
            false
        }
    }
}

#[cfg(not(windows))]
pub fn attach_parent_console() -> bool {
    false
}

/// 起動元のコンソールを (シェルと) 共有しているときに、Ctrl+C でサーバーが止まらないようにする。
/// GUI サブシステムの exe はシェルが終了を待たないので、サーバーの起動後もシェルは次の入力を受け付け、
/// そのシェルで別のコマンドを止めるつもりの Ctrl+C がサーバーにも届いてしまうため。
/// 止めるときは Ctrl+Break (`server_mode::wait_for_shutdown_signal` が待つ)・コンソールを閉じる・
/// `taskkill` / サービスの停止を使う。Ctrl+Break には効かない (Win32 の仕様)。
#[cfg(windows)]
fn ignore_console_ctrl_c() {
    #[link(name = "kernel32")]
    extern "system" {
        fn SetConsoleCtrlHandler(
            handler_routine: Option<unsafe extern "system" fn(u32) -> i32>,
            add: i32,
        ) -> i32;
    }
    // SAFETY: NULL ハンドラと TRUE を渡すと「Ctrl+C を無視する」属性が立つだけ。
    unsafe {
        SetConsoleCtrlHandler(None, 1);
    }
}

#[cfg(not(windows))]
fn ignore_console_ctrl_c() {}

/// Tauri (デスクトップ) を起動するときの指定。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DesktopLaunch {
    /// `Some` ならトレイ常駐モード (`--server` を表示のある環境で起動した)。
    pub server: Option<ServerArgs>,
    /// `--data-dir`。
    pub data_dir: Option<PathBuf>,
}

/// [`dispatch`] の結果。
#[derive(Debug)]
pub enum Dispatch {
    /// その場で処理した。この終了コードで終わる。
    Exit(i32),
    /// Tauri を起動する (通常のデスクトップ起動か、トレイ常駐)。サーバー専用ビルドでは返さない。
    #[cfg_attr(not(feature = "desktop"), allow(dead_code))]
    Desktop(DesktopLaunch),
}

/// 起動引数を見て、Tauri を起動しない起動ならその処理を行って終了コードを返す。
/// Tauri を起動するなら [`Dispatch::Desktop`] (呼び出し側が Tauri を起動する)。
pub fn dispatch() -> Dispatch {
    let args: Vec<String> = std::env::args_os()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let cmd = match parse(&args) {
        #[cfg(feature = "desktop")]
        Ok(Command::Desktop { data_dir }) => {
            return Dispatch::Desktop(DesktopLaunch {
                server: None,
                data_dir,
            })
        }
        // サーバー専用ビルドには WebView が無いので、引数なし (やファイルを開く) の起動は使い方の誤り。
        #[cfg(not(feature = "desktop"))]
        Ok(Command::Desktop { .. }) => {
            attach_parent_console();
            crate::elog!("crateforge: {SERVER_ONLY_MESSAGE}\n\n{USAGE}");
            return Dispatch::Exit(EXIT_USAGE);
        }
        Ok(cmd) => cmd,
        Err(e) => {
            attach_parent_console();
            crate::elog!("crateforge: {e}\n\n{USAGE}");
            return Dispatch::Exit(EXIT_USAGE);
        }
    };
    let attached = attach_parent_console();
    Dispatch::Exit(match cmd {
        Command::Desktop { .. } => unreachable!("handled above"),
        Command::Server(args) => {
            // 起動元のコンソールをシェルと共有しているときは、シェルで押した Ctrl+C で
            // サーバーが止まらないようにする (ヘッドレスもトレイ常駐も)。
            if attached {
                ignore_console_ctrl_c();
            }
            let launch = server_launch(
                args.headless,
                cfg!(feature = "desktop"),
                USES_X11_OR_WAYLAND,
                std::env::var_os("DISPLAY").as_deref(),
                std::env::var_os("WAYLAND_DISPLAY").as_deref(),
            );
            match launch {
                ServerLaunch::Headless => crate::server_mode::run(args),
                ServerLaunch::Tray => {
                    return Dispatch::Desktop(DesktopLaunch {
                        data_dir: args.data_dir.clone(),
                        server: Some(args),
                    })
                }
            }
        }
        #[cfg(feature = "desktop")]
        Command::Autostart(action) => crate::autostart::run_cli(action),
        #[cfg(not(feature = "desktop"))]
        Command::Autostart(_) => {
            crate::elog!("crateforge: {SERVER_AUTOSTART_MESSAGE}");
            EXIT_USAGE
        }
        Command::Help => {
            print!("{USAGE}");
            0
        }
        Command::Version => {
            println!("crateforge {}", env!("CARGO_PKG_VERSION"));
            0
        }
        Command::PairList(args) => pair_list(&args),
        Command::PairApprove { code, role, args } => pair_approve(&code, role, &args),
        Command::Relocate {
            from,
            to,
            dry_run,
            args,
        } => relocate(&from, &to, dry_run, &args),
        Command::RelocateSuggest(args) => relocate_suggest(&args),
    })
}

// ───────────────────────── pair (起動中のインスタンスへの管理操作) ─────────────────────────

/// `pair` の終了コード。
pub const EXIT_PAIR_NOT_FOUND: i32 = 2;
pub const EXIT_PAIR_UNREACHABLE: i32 = 3;

/// 接続先ポートの候補を、試す順に返す。
/// - `--port` があればそれだけ。
/// - 無ければ、ヘッドレスのサーバーが書いた実ポート (`server-port`) → DB の設定 (無ければ既定 8787)。
///   実ポートを先に試すのは、設定のポートが使用中でフォールバックしたときや `--server --port N` で
///   上書きして起動したときに、設定値と実ポートが食い違うため。`server-port` はサーバーが強制終了
///   されると古い値のまま残るので、そこへ繋がらなければ設定のポートへ繋ぎ直す ([`AdminClient::send`])。
fn pair_ports(explicit: Option<u16>, app_data_dir: &Path) -> Vec<u16> {
    if let Some(p) = explicit {
        return vec![p];
    }
    let setting =
        read_port_setting_readonly(app_data_dir).unwrap_or(crate::commands::api::DEFAULT_PORT);
    match crate::api::read_server_port(app_data_dir) {
        Some(p) if p != setting => vec![p, setting],
        _ => vec![setting],
    }
}

/// DB の `api_server_port` を読み取り専用で読む。CLI は DB に書かない (マイグレーションも走らせない)
/// ので `Database::open` は使わない。DB が無ければ `None`。
fn read_port_setting_readonly(app_data_dir: &Path) -> Option<u16> {
    read_state_readonly(app_data_dir, crate::commands::api::KEY_PORT)?
        .parse()
        .ok()
}

/// DB の `app_state` の値を読み取り専用で読む ([`read_port_setting_readonly`] と同じ理由で
/// `Database::open` は使わない)。DB や値が無ければ `None`。
fn read_state_readonly(app_data_dir: &Path, key: &str) -> Option<String> {
    let path = app_data_dir.join("library.db");
    if !path.exists() {
        return None;
    }
    let conn = rusqlite::Connection::open_with_flags(
        &path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    conn.query_row("SELECT value FROM app_state WHERE key = ?1", [key], |r| {
        r.get::<_, String>(0)
    })
    .ok()
}

/// 管理 API を叩くのに要るもの (接続先と管理用シークレット)。
struct AdminClient {
    /// 接続先の候補 (`http://127.0.0.1:<port>`)。先頭から試し、繋がらなければ次へ ([`pair_ports`])。
    bases: Vec<String>,
    token: String,
    data_dir: PathBuf,
}

enum AdminError {
    /// 管理用シークレットが無い・読めない (この data dir でサーバーが起動したことが無い)。
    NoToken(PathBuf),
    /// サーバーに繋がらない。
    Unreachable(String),
    /// 401 / 403 など、想定外の応答。
    Http(u16, String),
    Other(String),
}

impl AdminClient {
    fn new(args: &PairArgs) -> Result<Self, AdminError> {
        let dirs = crate::server_mode::resolve_dirs(args.data_dir.as_deref())
            .map_err(AdminError::Other)?;
        let data_dir = dirs.data;
        let token = crate::api::admin::read_admin_token(&data_dir)
            .ok_or_else(|| AdminError::NoToken(crate::api::admin::admin_token_path(&data_dir)))?;
        let bases = pair_ports(args.port, &data_dir)
            .into_iter()
            .map(|port| format!("http://127.0.0.1:{port}"))
            .collect();
        Ok(Self {
            bases,
            token,
            data_dir,
        })
    }

    /// 管理 API を叩いて (status, JSON) を返す。接続先の候補を順に試し、繋がらない (接続を
    /// 拒否された・タイムアウトした) ときだけ次の候補へ進む。応答があればそこで決まる。
    fn send(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> Result<(u16, serde_json::Value), AdminError> {
        let mut last = AdminError::Other("no port to connect to".into());
        for base in &self.bases {
            // 管理用シークレットを送る前に、相手がこのデータフォルダの Crateforge か確かめる
            // (古い server-port のポートで別のプロセスが待ち受けていたら、シークレットを渡さない)。
            if let Err(e) = self.check_crateforge(base) {
                last = e;
                continue;
            }
            match self.send_to(base, method.clone(), path, body.clone()) {
                Err(e @ AdminError::Unreachable(_)) => last = e,
                other => return other,
            }
        }
        Err(last)
    }

    /// `base` で待ち受けているのが、このデータフォルダのライブラリを開いている Crateforge か。
    /// `GET /api/health` (ループバックからはトークン不要) を管理用シークレット無しで叩き、
    /// `serverId` と `version` があること、DB に `server_id` があればそれと一致することを確かめる。
    /// 違えば `Unreachable` (次の候補へ進む) にする。
    fn check_crateforge(&self, base: &str) -> Result<(), AdminError> {
        let url = format!("{base}/api/health");
        let (status, json) = crate::rt::block_on(async {
            let client = reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(5))
                .no_proxy()
                .build()
                .map_err(|e| AdminError::Other(e.to_string()))?;
            // 応答が無い・HTTP として読めないものは、どれも「繋がらない」扱いで次の候補へ。
            let resp = client
                .get(&url)
                .send()
                .await
                .map_err(|e| AdminError::Unreachable(format!("{url}: {e}")))?;
            let status = resp.status().as_u16();
            let text = resp.text().await.unwrap_or_default();
            Ok::<_, AdminError>((
                status,
                serde_json::from_str::<serde_json::Value>(&text).unwrap_or_default(),
            ))
        })?;
        let server_id = json["serverId"].as_str();
        if status != 200 || server_id.is_none() || !json["version"].is_string() {
            return Err(AdminError::Unreachable(format!(
                "{base} is not a Crateforge server"
            )));
        }
        if let Some(expected) = read_state_readonly(&self.data_dir, "server_id") {
            if server_id != Some(expected.as_str()) {
                return Err(AdminError::Unreachable(format!(
                    "{base} serves a different library (not {})",
                    self.data_dir.display()
                )));
            }
        }
        Ok(())
    }

    /// 管理 API を `base` へ 1 回叩く。
    fn send_to(
        &self,
        base: &str,
        method: reqwest::Method,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> Result<(u16, serde_json::Value), AdminError> {
        let url = format!("{base}{path}");
        let token = self.token.clone();
        // App を作らなくても crate::rt (デスクトップでは tauri の) グローバルの tokio ランタイムで動く。
        crate::rt::block_on(async move {
            let client = reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(15))
                // 127.0.0.1 へ直接つなぐ (環境変数のプロキシを経由させない)。
                .no_proxy()
                .build()
                .map_err(|e| AdminError::Other(e.to_string()))?;
            let mut req = client
                .request(method, &url)
                .header(crate::api::admin::ADMIN_HEADER, token);
            if let Some(b) = body {
                req = req.json(&b);
            }
            let resp = req.send().await.map_err(|e| {
                if e.is_connect() || e.is_timeout() {
                    AdminError::Unreachable(format!("{url}: {e}"))
                } else {
                    AdminError::Other(e.to_string())
                }
            })?;
            let status = resp.status().as_u16();
            let text = resp.text().await.unwrap_or_default();
            let json = serde_json::from_str(&text).unwrap_or(serde_json::Value::Null);
            Ok((status, json))
        })
    }
}

/// `AdminError` を標準エラーに出して終了コードを返す。`AdminClient` を作る前のエラー
/// (data dir の解決失敗・シークレットが無い) でも使えるよう、`data_dir` は引数で受ける。
fn report(e: AdminError, data_dir: &Path) -> i32 {
    match e {
        AdminError::NoToken(path) => {
            crate::elog!(
                "crateforge: admin token not found: {} (has the server been started with this data directory?)",
                path.display()
            );
            1
        }
        AdminError::Unreachable(msg) => {
            crate::elog!("crateforge: cannot connect to the running server ({msg})");
            EXIT_PAIR_UNREACHABLE
        }
        AdminError::Http(status, msg) => {
            crate::elog!(
                "crateforge: the server rejected the request (HTTP {status}) {msg} (data={})",
                data_dir.display()
            );
            1
        }
        AdminError::Other(msg) => {
            crate::elog!("crateforge: {msg}");
            1
        }
    }
}

fn pair_list(args: &PairArgs) -> i32 {
    let client = match AdminClient::new(args) {
        Ok(c) => c,
        Err(e) => return report(e, Path::new("")),
    };
    match client.send(reqwest::Method::GET, "/api/admin/pair/pending", None) {
        Ok((200, body)) => {
            let items = body.as_array().cloned().unwrap_or_default();
            if items.is_empty() {
                println!("no pending pairing requests");
                return 0;
            }
            println!("{:<8} {:>6}  {:<24} PLATFORM", "CODE", "AGE", "DEVICE");
            for it in items {
                let s = |k: &str| it[k].as_str().unwrap_or("-").to_string();
                // 端末名は相手の申告なので Debug 表記 (制御文字をエスケープ) で出す。
                let device = it["deviceName"]
                    .as_str()
                    .map(|d| format!("{d:?}"))
                    .unwrap_or_else(|| "-".into());
                println!(
                    "{:<8} {:>5}s  {:<24} {}",
                    s("code"),
                    it["ageSecs"].as_u64().unwrap_or(0),
                    device,
                    s("platform").escape_debug()
                );
            }
            0
        }
        Ok((status, body)) => report(AdminError::Http(status, body.to_string()), &client.data_dir),
        Err(e) => report(e, &client.data_dir),
    }
}

fn pair_approve(code: &str, role: DeviceRole, args: &PairArgs) -> i32 {
    let client = match AdminClient::new(args) {
        Ok(c) => c,
        Err(e) => return report(e, Path::new("")),
    };
    let body = serde_json::json!({ "code": code, "role": role });
    match client.send(reqwest::Method::POST, "/api/admin/pair/approve", Some(body)) {
        Ok((200, _)) => {
            let role = serde_json::to_value(role)
                .ok()
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_default();
            println!("approved: {} (role={role})", code.trim().to_uppercase());
            0
        }
        Ok((404, _)) => {
            crate::elog!(
                "crateforge: pairing code not found or expired: {}",
                code.trim().to_uppercase()
            );
            EXIT_PAIR_NOT_FOUND
        }
        Ok((status, body)) => report(AdminError::Http(status, body.to_string()), &client.data_dir),
        Err(e) => report(e, &client.data_dir),
    }
}

// ───────────────────────── relocate (パスの一括付け替え) ─────────────────────────

/// `relocate`: 起動中のサーバーの `POST /api/admin/library/relocate` を叩く。
/// DB を直接書き換えない (起動中のサーバーが同じ DB を開いているので、書き込みと通知・操作履歴を
/// サーバー側の 1 か所に集める)。
fn relocate(from: &str, to: &str, dry_run: bool, args: &PairArgs) -> i32 {
    let client = match AdminClient::new(args) {
        Ok(c) => c,
        Err(e) => return report(e, Path::new("")),
    };
    let body = serde_json::json!({ "from": from, "to": to, "dryRun": dry_run });
    match client.send(
        reqwest::Method::POST,
        "/api/admin/library/relocate",
        Some(body),
    ) {
        Ok((200, r)) => {
            print!("{}", format_relocate_report(&r));
            0
        }
        Ok((400, r)) => {
            crate::elog!(
                "crateforge: {}",
                r["error"].as_str().unwrap_or("invalid request")
            );
            1
        }
        Ok((status, body)) => report(AdminError::Http(status, body.to_string()), &client.data_dir),
        Err(e) => report(e, &client.data_dir),
    }
}

/// `relocate` の応答を人が読む形にする。
fn format_relocate_report(r: &serde_json::Value) -> String {
    let n = |k: &str| r[k].as_u64().unwrap_or(0);
    let s = |v: &serde_json::Value| v.as_str().unwrap_or("").to_string();
    let mut out = String::new();
    let dry = r["dryRun"].as_bool().unwrap_or(true);
    out.push_str(&format!("{} -> {}\n", s(&r["from"]), s(&r["to"])));
    out.push_str(&format!(
        "matched: {}  exists: {}  missing: {}  conflicts: {}\n",
        n("matched"),
        n("exists"),
        n("missing"),
        n("conflicts")
    ));
    for p in r["samples"].as_array().into_iter().flatten() {
        out.push_str(&format!(
            "  {} {} -> {}\n",
            if p["exists"].as_bool() == Some(true) {
                "ok "
            } else {
                "-- "
            },
            s(&p["from"]),
            s(&p["to"])
        ));
    }
    for p in r["conflictSamples"].as_array().into_iter().flatten() {
        out.push_str(&format!(
            "  skip {} (in use: {})\n",
            s(&p["from"]),
            s(&p["to"])
        ));
    }
    if let Some(root) = r["libraryRoot"].as_object() {
        out.push_str(&format!(
            "library root: {} -> {}\n",
            s(&root["from"]),
            s(&root["to"])
        ));
    }
    if dry {
        out.push_str("dry run: nothing was changed\n");
    } else {
        out.push_str(&format!("updated: {}\n", n("updated")));
    }
    out
}

/// `relocate suggest`: 付け替え元の候補を出す。
fn relocate_suggest(args: &PairArgs) -> i32 {
    let client = match AdminClient::new(args) {
        Ok(c) => c,
        Err(e) => return report(e, Path::new("")),
    };
    match client.send(
        reqwest::Method::GET,
        "/api/admin/library/relocate/suggestions",
        None,
    ) {
        Ok((200, body)) => {
            let items = body.as_array().cloned().unwrap_or_default();
            if items.is_empty() {
                println!("no missing tracks");
                return 0;
            }
            println!("{:>7}  PREFIX", "MISSING");
            for it in items {
                println!(
                    "{:>7}  {}",
                    it["count"].as_u64().unwrap_or(0),
                    it["prefix"].as_str().unwrap_or("")
                );
            }
            0
        }
        Ok((status, body)) => report(AdminError::Http(status, body.to_string()), &client.data_dir),
        Err(e) => report(e, &client.data_dir),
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

    const DESKTOP: Command = Command::Desktop { data_dir: None };

    #[test]
    fn no_args_is_desktop() {
        assert_eq!(parse(&argv(&[])), Ok(DESKTOP));
        // args[0] すら無い (まず無いが) ときもデスクトップ。
        assert_eq!(parse(&[]), Ok(DESKTOP));
    }

    #[test]
    fn desktop_data_dir() {
        assert_eq!(
            parse(&argv(&["--data-dir", "/tmp/cf", "/a.flac"])),
            Ok(Command::Desktop {
                data_dir: Some(PathBuf::from("/tmp/cf"))
            })
        );
        assert_eq!(
            parse(&argv(&["--unknown", "--data-dir=/tmp/cf"])),
            Ok(Command::Desktop {
                data_dir: Some(PathBuf::from("/tmp/cf"))
            })
        );
        assert!(parse(&argv(&["--data-dir"])).is_err());
    }

    #[test]
    fn autostart_commands() {
        assert_eq!(
            parse(&argv(&["autostart", "enable"])),
            Ok(Command::Autostart(AutostartAction::Enable))
        );
        assert_eq!(
            parse(&argv(&["autostart", "disable"])),
            Ok(Command::Autostart(AutostartAction::Disable))
        );
        assert_eq!(
            parse(&argv(&["autostart", "status"])),
            Ok(Command::Autostart(AutostartAction::Status))
        );
        assert!(parse(&argv(&["autostart"])).is_err());
        assert!(parse(&argv(&["autostart", "on"])).is_err());
        assert!(parse(&argv(&["autostart", "enable", "x"])).is_err());
    }

    #[test]
    fn server_launch_mode() {
        let some = |s: &'static str| Some(OsStr::new(s));
        use ServerLaunch::*;
        // 表示のある環境のデスクトップビルドはトレイ常駐。
        assert_eq!(server_launch(false, true, true, some(":0"), None), Tray);
        assert_eq!(
            server_launch(false, true, true, None, some("wayland-0")),
            Tray
        );
        assert_eq!(server_launch(false, true, false, None, None), Tray); // Windows / macOS
                                                                         // --headless は表示があってもヘッドレス。
        assert_eq!(server_launch(true, true, true, some(":0"), None), Headless);
        assert_eq!(server_launch(true, true, false, None, None), Headless);
        // Linux で表示が無ければヘッドレス。
        assert_eq!(server_launch(false, true, true, None, None), Headless);
        assert_eq!(
            server_launch(false, true, true, some(""), some("")),
            Headless
        );
        // サーバー専用ビルドは常にヘッドレス。
        assert_eq!(server_launch(false, false, false, None, None), Headless);
        assert_eq!(
            server_launch(false, false, true, some(":0"), None),
            Headless
        );
    }

    #[test]
    fn file_paths_and_unknown_flags_stay_desktop() {
        // 「このアプリで開く」のパスや、OS / 起動ツールが付けるフラグで起動を止めない。
        assert_eq!(parse(&argv(&["/music/a.flac", "song.mp3"])), Ok(DESKTOP));
        assert_eq!(
            parse(&argv(&["-psn_0_12345", "--some-unknown-flag", "/a.wav"])),
            Ok(DESKTOP)
        );
        // ファイル名が `pair` でも先頭以外ならパス扱い。
        assert_eq!(parse(&argv(&["/a.wav", "pair"])), Ok(DESKTOP));
        // `--` で始まる引数は open_with でもパスとして扱わない (open_with はデスクトップだけ)。
        #[cfg(feature = "desktop")]
        {
            let dir = tempfile::tempdir().unwrap();
            let f = dir.path().join("x.wav");
            std::fs::write(&f, b"x").unwrap();
            let args = argv(&["--unknown", f.to_str().unwrap()]);
            assert_eq!(crate::open_with::paths_from_args(&args, None), vec![f]);
        }
    }

    #[test]
    fn help_and_version() {
        assert_eq!(parse(&argv(&["--help"])), Ok(Command::Help));
        assert_eq!(parse(&argv(&["-h"])), Ok(Command::Help));
        assert_eq!(parse(&argv(&["--version"])), Ok(Command::Version));
    }

    #[test]
    fn server_minimal() {
        assert_eq!(
            parse(&argv(&["--server"])),
            Ok(Command::Server(ServerArgs::default()))
        );
    }

    #[test]
    fn server_with_options() {
        assert_eq!(
            parse(&argv(&[
                "--server",
                "--headless",
                "--port",
                "9000",
                "--no-lan",
                "--data-dir=/srv/cf"
            ])),
            Ok(Command::Server(ServerArgs {
                headless: true,
                port: Some(9000),
                lan: Some(false),
                data_dir: Some(PathBuf::from("/srv/cf")),
            }))
        );
        assert_eq!(
            parse(&argv(&["--port=0", "--lan", "--server"])),
            Ok(Command::Server(ServerArgs {
                port: Some(0),
                lan: Some(true),
                ..Default::default()
            }))
        );
    }

    #[test]
    fn server_rejects_bad_args() {
        assert!(parse(&argv(&["--headless"])).is_err()); // --server が無い
        assert!(parse(&argv(&["--server", "--port"])).is_err());
        assert!(parse(&argv(&["--server", "--port", "70000"])).is_err());
        assert!(parse(&argv(&["--server", "--lan", "--no-lan"])).is_err());
        assert!(parse(&argv(&["--server", "--bogus"])).is_err());
        // サーバー起動にファイルパスは要らない (取り違えを早めに知らせる)。
        assert!(parse(&argv(&["--server", "/a.flac"])).is_err());
    }

    #[test]
    fn pair_commands() {
        assert_eq!(
            parse(&argv(&["pair", "list"])),
            Ok(Command::PairList(PairArgs::default()))
        );
        assert_eq!(
            parse(&argv(&["pair", "approve", "ABC123"])),
            Ok(Command::PairApprove {
                code: "ABC123".into(),
                role: DeviceRole::Remote,
                args: PairArgs::default(),
            })
        );
        assert_eq!(
            parse(&argv(&[
                "pair",
                "approve",
                "--role",
                "sync",
                "abc123",
                "--port",
                "8788",
                "--data-dir",
                "/d"
            ])),
            Ok(Command::PairApprove {
                code: "abc123".into(),
                role: DeviceRole::Sync,
                args: PairArgs {
                    port: Some(8788),
                    data_dir: Some(PathBuf::from("/d")),
                },
            })
        );
    }

    #[test]
    fn relocate_commands() {
        assert_eq!(
            parse(&argv(&[
                "relocate",
                "--from",
                "D:\\Music",
                "--to=/srv/music"
            ])),
            Ok(Command::Relocate {
                from: "D:\\Music".into(),
                to: "/srv/music".into(),
                dry_run: false,
                args: PairArgs::default(),
            })
        );
        assert_eq!(
            parse(&argv(&[
                "relocate",
                "--dry-run",
                "--to",
                "/b",
                "--from",
                "/a",
                "--port",
                "8788",
                "--data-dir",
                "/d"
            ])),
            Ok(Command::Relocate {
                from: "/a".into(),
                to: "/b".into(),
                dry_run: true,
                args: PairArgs {
                    port: Some(8788),
                    data_dir: Some(PathBuf::from("/d")),
                },
            })
        );
        assert_eq!(
            parse(&argv(&["relocate", "suggest", "--port=9000"])),
            Ok(Command::RelocateSuggest(PairArgs {
                port: Some(9000),
                data_dir: None,
            }))
        );
    }

    #[test]
    fn relocate_rejects_bad_args() {
        assert!(parse(&argv(&["relocate"])).is_err());
        assert!(parse(&argv(&["relocate", "--from", "/a"])).is_err());
        assert!(parse(&argv(&["relocate", "--to", "/b"])).is_err());
        assert!(parse(&argv(&["relocate", "--from", "", "--to", "/b"])).is_err());
        assert!(parse(&argv(&["relocate", "--from"])).is_err());
        assert!(parse(&argv(&["relocate", "--from", "/a", "--to", "/b", "x"])).is_err());
        assert!(parse(&argv(&[
            "relocate", "--from", "/a", "--to", "/b", "--bogus"
        ]))
        .is_err());
        assert!(parse(&argv(&[
            "relocate",
            "--from",
            "/a",
            "--to",
            "/b",
            "--dry-run=1"
        ]))
        .is_err());
        assert!(parse(&argv(&["relocate", "suggest", "--from", "/a"])).is_err());
        assert!(parse(&argv(&["relocate", "suggest", "extra"])).is_err());
    }

    #[test]
    fn relocate_report_is_readable() {
        let r = serde_json::json!({
            "from": "D:\\Music", "to": "/srv/music", "dryRun": true,
            "matched": 2, "exists": 1, "missing": 0, "conflicts": 1, "updated": 0,
            "samples": [{ "trackId": 1, "from": "D:\\Music\\a.mp3", "to": "/srv/music/a.mp3", "exists": true }],
            "conflictSamples": [{ "trackId": 2, "from": "D:\\Music\\b.mp3", "to": "/srv/music/b.mp3", "exists": false }],
            "libraryRoot": null
        });
        let out = format_relocate_report(&r);
        assert!(out.contains("matched: 2  exists: 1  missing: 0  conflicts: 1"));
        assert!(out.contains("/srv/music/a.mp3"));
        assert!(out.contains("skip"));
        assert!(out.ends_with("dry run: nothing was changed\n"));
    }

    #[test]
    fn pair_rejects_bad_args() {
        assert!(parse(&argv(&["pair"])).is_err());
        assert!(parse(&argv(&["pair", "approve"])).is_err());
        assert!(parse(&argv(&["pair", "approve", "A", "B"])).is_err());
        assert!(parse(&argv(&["pair", "approve", "A", "--role", "admin"])).is_err());
        assert!(parse(&argv(&["pair", "list", "--role", "sync"])).is_err());
        assert!(parse(&argv(&["pair", "list", "--bogus"])).is_err());
        assert!(parse(&argv(&["pair", "revoke"])).is_err());
    }

    #[test]
    fn display_detection() {
        let some = |s: &'static str| Some(OsStr::new(s));
        assert!(has_display(some(":0"), None));
        assert!(has_display(None, some("wayland-0")));
        assert!(!has_display(None, None));
        assert!(!has_display(some(""), some("")));

        // --headless は常にヘッドレス。
        assert!(should_run_headless(true, false, some(":0"), None));
        assert!(should_run_headless(true, true, some(":0"), None));
        // Linux / BSD で表示サーバーが無ければヘッドレス。
        assert!(should_run_headless(false, true, None, None));
        assert!(should_run_headless(false, true, some(""), None));
        // 表示サーバーがあればヘッドレスにしない。
        assert!(!should_run_headless(false, true, some(":0"), None));
        assert!(!should_run_headless(false, true, None, some("wayland-0")));
        // Windows / macOS は env を見ない。
        assert!(!should_run_headless(false, false, None, None));
    }

    #[test]
    fn pair_port_resolution_order() {
        let dir = tempfile::tempdir().unwrap();
        // 何も無ければ既定。
        assert_eq!(pair_ports(None, dir.path()), vec![8787]);
        // DB の設定。
        {
            let db = crate::db::Database::open(dir.path()).unwrap();
            db.set_state(crate::commands::api::KEY_PORT, "9001")
                .unwrap();
        }
        assert_eq!(pair_ports(None, dir.path()), vec![9001]);
        // ヘッドレスのサーバーの実ポートを先に試し、繋がらなければ設定のポート。
        std::fs::write(dir.path().join(crate::api::SERVER_PORT_FILE), "9002\n").unwrap();
        assert_eq!(pair_ports(None, dir.path()), vec![9002, 9001]);
        // 実ポートが設定と同じなら 1 つだけ。
        std::fs::write(dir.path().join(crate::api::SERVER_PORT_FILE), "9001\n").unwrap();
        assert_eq!(pair_ports(None, dir.path()), vec![9001]);
        // --port があればそれだけ。
        assert_eq!(pair_ports(Some(9003), dir.path()), vec![9003]);
    }

    /// `server-port` が古い (そのポートでは誰も待ち受けていない) とき、設定のポートで
    /// 動いているサーバーへ繋ぎ直す。
    #[test]
    fn pair_falls_back_when_server_port_file_is_stale() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = crate::app_ctx::AppCtx::for_test(dir.path());
        let ctrl = crate::api::start(ctx, 0, false, Default::default()).expect("start");
        let live = ctrl.addr.port();
        // 古い server-port のポートでは、Crateforge ではない別のサーバーが待ち受けている
        // (テストのあいだずっと持っておくので、並行するテストにポートを取られない)。
        // どの要求にも `{}` を返し、管理用シークレットが届いたかを覚えておく。
        let impostor = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let stale = impostor.local_addr().unwrap().port();
        let got_secret = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        {
            let got_secret = got_secret.clone();
            std::thread::spawn(move || {
                use std::io::{Read, Write};
                for conn in impostor.incoming() {
                    let Ok(mut conn) = conn else { continue };
                    let _ = conn.set_read_timeout(Some(std::time::Duration::from_secs(2)));
                    let mut buf = [0u8; 4096];
                    let n = conn.read(&mut buf).unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]).to_ascii_lowercase();
                    if req.contains(&crate::api::admin::ADMIN_HEADER.to_ascii_lowercase()) {
                        got_secret.store(true, std::sync::atomic::Ordering::SeqCst);
                    }
                    let _ = conn.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
                    );
                }
            });
        }
        {
            let db = crate::db::Database::open(dir.path()).unwrap();
            db.set_state(crate::commands::api::KEY_PORT, &live.to_string())
                .unwrap();
        }
        std::fs::write(
            dir.path().join(crate::api::SERVER_PORT_FILE),
            stale.to_string(),
        )
        .unwrap();
        let args = PairArgs {
            data_dir: Some(dir.path().to_path_buf()),
            port: None,
        };
        let client = match AdminClient::new(&args) {
            Ok(c) => c,
            Err(_) => panic!("admin client"),
        };
        assert_eq!(client.bases.len(), 2);
        let (status, _) = match client.send(reqwest::Method::GET, "/api/admin/pair/pending", None) {
            Ok(r) => r,
            Err(e) => panic!("send failed: exit {}", report(e, &client.data_dir)),
        };
        assert_eq!(status, 200);
        assert!(
            !got_secret.load(std::sync::atomic::Ordering::SeqCst),
            "the admin secret was sent to a non-Crateforge server"
        );
        ctrl.stop();
    }
}

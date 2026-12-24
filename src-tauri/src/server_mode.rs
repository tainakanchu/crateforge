//! サーバー常駐モード (`crateforge --server`) のヘッドレス実行 (#88 P1a)。
//! 表示のある環境のデスクトップビルドでは `--server` はトレイ常駐 (`desktop_mode`) になり、
//! ここは `--headless` か表示の無い環境 (とサーバー専用ビルド) でだけ使う。
//! ポートの決め方・起動行・ペアリング要求の行・`server.lock` はトレイ常駐と共通。
//!
//! Tauri の App を一切作らない (GTK / WebView を初期化しない) ので、モニターの無い Linux
//! (Orange Pi などのサーバー機) でも起動できる。動かすのは API サーバー・DB・解析ワーカー
//! (投入されたときだけ動く)・変換配信だけ。リモート再生 (`/api/remote/*`) は再生エンジンが
//! 要るので 503 (P0 のとおり `desktop: None`)、DJ アシストの今の曲 (`NowPlayingService`) は
//! デスクトップ専用なので作らない。
//!
//! データの置き場所はデスクトップ (Tauri の path API) と同じにする。同じライブラリを
//! そのまま使えるようにするため。

use std::path::{Path, PathBuf};

use crate::app_ctx::{AppCtx, RunMode};
use crate::cli::ServerArgs;

/// Tauri の `identifier` (`tauri.conf.json`)。データの置き場所のフォルダ名になる。
pub const IDENTIFIER: &str = "com.tainakanchu.crateforge";
/// Tauri の `productName`。Linux のパッケージの resource dir (`/usr/lib/<productName>`) に使う。
const PRODUCT_NAME: &str = "Crateforge";

/// 二重起動防止のロックファイル名 (`<app_data_dir>/server.lock`)。
/// ヘッドレスのサーバーだけでなく、デスクトップ (通常起動・トレイ常駐) も起動時に取る
/// (同じ DB への二重書き込みと API ポートの取り合いを防ぐ)。
pub const LOCK_FILE: &str = "server.lock";

/// 起動情報の行の接頭辞。e2e テストや運用スクリプトがこの行から実ポートを読むので形式を変えないこと。
/// 形式: `crateforge server listening on http://127.0.0.1:<port> (mode=server, data=<app_data_dir>)`
pub const LISTENING_PREFIX: &str = "crateforge server listening on http://127.0.0.1:";

/// ヘッドレス起動で使うディレクトリ一式 (`AppCtx` の各ディレクトリと同じ意味)。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppDirs {
    pub data: PathBuf,
    pub local_data: PathBuf,
    pub cache: PathBuf,
    pub resource: Option<PathBuf>,
}

/// ディレクトリを解決する。
/// - `--data-dir` があれば全部その下 (data = local data = そのまま、cache = `<dir>/cache`)。
/// - 無ければ Tauri の `app_data_dir` / `app_local_data_dir` / `app_cache_dir` と同じ規則
///   (`dirs::data_dir()` などの下に identifier。tauri の path/desktop.rs と同じ実装)。
pub fn resolve_dirs(data_dir_override: Option<&Path>) -> Result<AppDirs, String> {
    let resource = std::env::current_exe()
        .ok()
        .and_then(|exe| resource_dir_for_exe(&exe));
    if let Some(dir) = data_dir_override {
        // 相対パスはカレントディレクトリから解決して固定する (ログ・表示を分かりやすくするため)。
        let dir = if dir.is_absolute() {
            dir.to_path_buf()
        } else {
            std::env::current_dir()
                .map_err(|e| format!("cannot resolve --data-dir: {e}"))?
                .join(dir)
        };
        return Ok(AppDirs {
            local_data: dir.clone(),
            cache: dir.join("cache"),
            data: dir,
            resource,
        });
    }
    dirs_from_bases(
        dirs::data_dir(),
        dirs::data_local_dir(),
        dirs::cache_dir(),
        resource,
    )
}

/// OS の既定のディレクトリ (data / local data / cache) から Tauri と同じ規則で組み立てる。
fn dirs_from_bases(
    data: Option<PathBuf>,
    local_data: Option<PathBuf>,
    cache: Option<PathBuf>,
    resource: Option<PathBuf>,
) -> Result<AppDirs, String> {
    let need = |p: Option<PathBuf>, what: &str| {
        p.map(|d| d.join(IDENTIFIER))
            .ok_or_else(|| format!("cannot determine the {what} directory (set --data-dir)"))
    };
    Ok(AppDirs {
        data: need(data, "data")?,
        local_data: need(local_data, "local data")?,
        cache: need(cache, "cache")?,
        resource,
    })
}

/// Tauri の `resource_dir` に近い規則 (tauri-utils の `platform::resource_dir`)。
/// 今のところ読むのは Windows の ffmpeg 探索 (旧版の同梱 ffmpeg.exe) だけなので、
/// Windows は exe のフォルダ、macOS は `.app/Contents/Resources`、Linux はパッケージの
/// `../lib/<productName>` (無ければ `None`) で足りる。
fn resource_dir_for_exe(exe: &Path) -> Option<PathBuf> {
    let exe_dir = exe.parent()?;
    if cfg!(target_os = "windows") {
        return Some(exe_dir.to_path_buf());
    }
    if cfg!(target_os = "macos") {
        return Some(exe_dir.join("../Resources"));
    }
    exe_dir
        .join(format!("../lib/{PRODUCT_NAME}"))
        .canonicalize()
        .ok()
}

/// `<app_data_dir>/server.lock` を排他ロックする。ほかのサーバー・デスクトップが同じデータで
/// 動いていれば `Ok(None)`。ロックはファイルを閉じる (プロセスが終わる) まで続く。
/// OS のロックなので、異常終了してもロックは残らない (ファイルだけ残っても次回は取れる)。
pub fn acquire_lock(app_data_dir: &Path) -> std::io::Result<Option<std::fs::File>> {
    std::fs::create_dir_all(app_data_dir)?;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(app_data_dir.join(LOCK_FILE))?;
    match file.try_lock() {
        Ok(()) => {
            // 中身は目安 (どのプロセスが持っているか)。ロック自体はファイルの中身に依らない。
            use std::io::{Seek, Write};
            let mut f = &file;
            let _ = f.set_len(0);
            let _ = f.seek(std::io::SeekFrom::Start(0));
            let _ = writeln!(f, "{}", std::process::id());
            Ok(Some(file))
        }
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(e)) => Err(e),
    }
}

/// 待ち受けるポートと LAN 公開を決める。`--port` / `--lan` / `--no-lan` が設定の値より優先。
/// 設定の「API サーバーを有効にする」は見ない (サーバー常駐なので OFF でも起動する)。
/// ヘッドレスとトレイ常駐で共通。
pub fn resolve_listen(
    arg_port: Option<u16>,
    arg_lan: Option<bool>,
    cfg_port: u16,
    cfg_lan: bool,
) -> (u16, bool) {
    (arg_port.unwrap_or(cfg_port), arg_lan.unwrap_or(cfg_lan))
}

/// 起動行 (形式は固定。[`LISTENING_PREFIX`] を参照)。
pub fn listening_line(port: u16, app_data_dir: &Path) -> String {
    format!(
        "{LISTENING_PREFIX}{port} (mode=server, data={})",
        app_data_dir.display()
    )
}

/// `pairing-requested` イベントのペイロードから、標準出力とログに出す行を作る。
/// 端末名はクライアントの申告なので Debug 表記で出す (制御文字をエスケープ)。
pub fn pairing_request_line(data: &serde_json::Value) -> String {
    let code = data["code"].as_str().unwrap_or("");
    let device = data["deviceName"].as_str().unwrap_or("");
    format!(
        "pairing requested: code={code} device={device:?} — approve with: crateforge pair approve {code}"
    )
}

/// `pairing-requested` を購読して、標準出力とログに [`pairing_request_line`] の行を出し続ける
/// (ヘッドレスとトレイ常駐で共通)。行を出したあとに `extra` を呼ぶ (トレイは OS 通知を足す)。
/// 購読 (`events`) は、取りこぼしを避けたい時点で呼び出し側が先に作っておく。
pub(crate) fn spawn_pairing_logger(
    mut events: tokio::sync::broadcast::Receiver<crate::app_ctx::ServerEvent>,
    extra: impl Fn(&serde_json::Value) + Send + 'static,
) {
    crate::rt::spawn(async move {
        use tokio::sync::broadcast::error::RecvError;
        loop {
            match events.recv().await {
                Ok(ev) if ev.event == "pairing-requested" => {
                    let line = pairing_request_line(&ev.data);
                    crate::logging::write_line("info", &line);
                    say(&line);
                    extra(&ev.data);
                }
                Ok(_) | Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => break,
            }
        }
    });
}

/// `server.lock` が取れなかった (同じデータでほかのサーバーかデスクトップが動いている) ときの文言。
pub fn lock_busy_message(app_data_dir: &Path) -> String {
    format!(
        "another Crateforge (a server or the desktop app) is already running with this data directory ({})",
        app_data_dir.display()
    )
}

/// `--server` をヘッドレスで実行して終了コードを返す。
/// トレイ常駐にするかどうかは `cli::server_launch` で先に決めている。
pub fn run(args: ServerArgs) -> i32 {
    let dirs = match resolve_dirs(args.data_dir.as_deref()) {
        Ok(d) => d,
        Err(e) => {
            crate::elog!("crateforge: {e}");
            return 1;
        }
    };

    // 二重起動の防止。同じデータで 2 つのサーバーが動くと、ポート・解析ワーカー・
    // ペアリングのセッション (プロセスのメモリ上) が分かれてしまう。デスクトップ (通常起動・
    // トレイ常駐) も同じロックを取るので、デスクトップが動いているあいだも起動しない。
    let _lock = match acquire_lock(&dirs.data) {
        Ok(Some(f)) => f,
        Ok(None) => {
            crate::elog!("crateforge: {}", lock_busy_message(&dirs.data));
            return 1;
        }
        Err(e) => {
            crate::elog!(
                "crateforge: cannot lock {}: {e}",
                dirs.data.join(LOCK_FILE).display()
            );
            return 1;
        }
    };

    // 1. ログ (crateforge.log + panic フック)。デスクトップの setup と同じく最初に。
    crate::logging::install(&dirs.data);
    crate::logging::write_line(
        "info",
        &format!(
            "server mode start (headless, pid={}, data={})",
            std::process::id(),
            dirs.data.display()
        ),
    );

    // 2. 実行コンテキスト。イベントは broadcast (`GET /api/events` と下の購読) にだけ流れる。
    let ctx = AppCtx::headless(
        dirs.data.clone(),
        dirs.local_data.clone(),
        dirs.cache.clone(),
        dirs.resource.clone(),
        RunMode::Server,
    );

    // 3. DB を開いて (初回はマイグレーション)、設定と有効トークンを読む。
    let tokens = crate::devices::ValidTokens::default();
    let db = match crate::db::Database::open(&dirs.data) {
        Ok(db) => db,
        Err(e) => {
            let msg = format!("cannot open the library database: {e}");
            crate::logging::write_line("error", &msg);
            crate::elog!("crateforge: {msg}");
            return 1;
        }
    };
    crate::devices::reload_valid_tokens(&db, &tokens);
    let (cfg_port, cfg_lan, token) = match crate::commands::api::read_config_from_db(&db) {
        // `api_server_enabled` は見ない: サーバー常駐なので設定が off でも起動する。
        Ok((_enabled, port, lan, token)) => (port, lan, token),
        Err(e) => {
            crate::elog!("crateforge: cannot read settings: {e}");
            return 1;
        }
    };
    let (port, lan) = resolve_listen(args.port, args.lan, cfg_port, cfg_lan);
    // LAN 公開でトークンが未生成なら作る (デスクトップの自動起動と同じ手順)。
    if let Err(e) = crate::commands::api::ensure_lan_token(&db, lan, token.as_deref()) {
        crate::elog!("crateforge: cannot create the LAN token: {e}");
        return 1;
    }
    // 以降は API サーバーが自分で DB を開くので、ここの接続は閉じる。
    drop(db);

    // 4. 解析ワーカー。投入 (`POST /api/tracks/analyze`) されたときだけ動く。起動時に自動では
    //    解析しない (CPU の弱いサーバー機で常時 1 コアを使わないように。#88 の「常駐機では既定 OFF」)。
    let analyzer = crate::analyzer::Analyzer::new(ctx.clone());

    // 7. の購読はサーバー起動より前に始める (起動直後のペアリング要求を取りこぼさないため)。
    let events = ctx.events.subscribe();

    // 5. API サーバー。
    let services = crate::api::ApiServices {
        tokens,
        pairings: crate::pairing::PairingRegistry::default(),
        analyzer: Some(analyzer),
        now_playing: None,
        desktop: None,
        ..Default::default()
    };
    let ctrl = match crate::api::start(ctx.clone(), port, lan, services) {
        Ok(c) => c,
        Err(e) => {
            crate::logging::write_line("error", &format!("API server start failed: {e}"));
            crate::elog!("crateforge: cannot start the API server: {e}");
            return 1;
        }
    };
    let bound = ctrl.addr.port();

    // 6. 起動情報 (形式は固定。LISTENING_PREFIX を参照)。
    let line = listening_line(bound, &dirs.data);
    crate::logging::write_line("info", &line);
    say(&line);
    if lan {
        say(&format!(
            "crateforge server: LAN access enabled on port {bound} (token required)"
        ));
    }

    // 7. ペアリング要求を標準出力とログに出す (承認する画面が無いので、承認のしかたも添える)。
    spawn_pairing_logger(events, |_| {});

    // 8. 以前の版で取り込んだ曲のアルバムアーティストを、ファイルのタグと照らし合わせて直す。
    crate::library::album_artist::spawn_startup_recheck(ctx.clone());

    // 9. Ctrl+C / SIGTERM でグレースフルに止める。`ServerControl::stop` は中で block_on するので、
    //    待ち合わせの block_on を抜けてから呼ぶ (入れ子の block_on は panic する)。
    crate::rt::block_on(wait_for_shutdown_signal());
    //    標準出力へ書くのは止めた後 (標準出力が閉じていても止める処理を飛ばさないように)。
    crate::logging::write_line("info", "server mode shutdown requested");
    ctrl.stop();
    crate::logging::write_line("info", "server mode stopped");
    say("crateforge server: stopped");
    0
}

/// 標準出力へ 1 行書く。書けなくても無視する。`println!` は標準出力が閉じている
/// (`| head -n1` で読み手が先に終わった・journald が再起動した) と EPIPE で panic し、
/// ペアリング要求を知らせるタスクや停止の処理が途中で止まってしまうため。
/// 同じ内容はログ (`logging::write_line`) にも先に書いておくこと。
pub(crate) fn say(line: &str) {
    write_line_to(&mut std::io::stdout(), line);
}

fn write_line_to(out: &mut impl std::io::Write, line: &str) {
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}

/// Ctrl+C (全 OS) か SIGTERM (unix: systemd の stop / kill) を待つ。
async fn wait_for_shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        match signal(SignalKind::terminate()) {
            Ok(mut term) => {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = term.recv() => {}
                }
            }
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
    #[cfg(windows)]
    {
        // 起動元のコンソールにつないだときは Ctrl+C を無視している (`cli::ignore_console_ctrl_c`)
        // ので、Ctrl+Break でも止められるようにする。
        match tokio::signal::windows::ctrl_break() {
            Ok(mut brk) => {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = brk.recv() => {}
                }
            }
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 標準出力が閉じている (EPIPE) ときに書いても panic しない。
    #[test]
    fn say_ignores_broken_pipe() {
        struct Closed;
        impl std::io::Write for Closed {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Err(std::io::ErrorKind::BrokenPipe.into())
            }
        }
        write_line_to(&mut Closed, "crateforge server: stopped");
    }

    #[test]
    fn identifier_matches_tauri_conf() {
        // Tauri の path API と同じ場所を使う前提なので、identifier がずれていないことを固定する。
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        assert_eq!(conf["identifier"], IDENTIFIER);
        assert_eq!(conf["productName"], PRODUCT_NAME);
    }

    #[test]
    fn data_dir_override_puts_everything_under_it() {
        // 絶対パスは OS ごとに形が違う (`/srv/cf` は Windows では絶対パスでない) ので tempdir で作る。
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("cf");
        let d = resolve_dirs(Some(&root)).unwrap();
        assert_eq!(d.data, root);
        assert_eq!(d.local_data, root);
        assert_eq!(d.cache, root.join("cache"));
        // 相対パスはカレントディレクトリから。
        let rel = resolve_dirs(Some(Path::new("rel/dir"))).unwrap();
        assert_eq!(rel.data, std::env::current_dir().unwrap().join("rel/dir"));
    }

    #[test]
    fn bases_get_identifier_appended() {
        let d = dirs_from_bases(
            Some("/d".into()),
            Some("/l".into()),
            Some("/c".into()),
            None,
        )
        .unwrap();
        assert_eq!(d.data, PathBuf::from("/d").join(IDENTIFIER));
        assert_eq!(d.local_data, PathBuf::from("/l").join(IDENTIFIER));
        assert_eq!(d.cache, PathBuf::from("/c").join(IDENTIFIER));
        assert!(dirs_from_bases(None, Some("/l".into()), Some("/c".into()), None).is_err());
    }

    /// Linux では Tauri (dirs クレート) と同じ XDG の規則になる:
    /// data = `$XDG_DATA_HOME` (絶対パスのとき) または `~/.local/share`、
    /// local data = data と同じ、cache = `$XDG_CACHE_HOME` または `~/.cache`。
    /// 環境変数は読むだけ (書き換えない) なので、ほかのテストと並行して走っても安全。
    #[cfg(target_os = "linux")]
    #[test]
    fn default_dirs_follow_xdg_like_tauri() {
        let Some(home) = std::env::var_os("HOME").filter(|h| !h.is_empty()) else {
            return;
        };
        let home = PathBuf::from(home);
        let xdg = |var: &str, fallback: &str| {
            std::env::var_os(var)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .unwrap_or_else(|| home.join(fallback))
        };
        let d = resolve_dirs(None).unwrap();
        let data = xdg("XDG_DATA_HOME", ".local/share").join(IDENTIFIER);
        assert_eq!(d.data, data);
        assert_eq!(d.local_data, data);
        assert_eq!(d.cache, xdg("XDG_CACHE_HOME", ".cache").join(IDENTIFIER));
    }

    #[test]
    fn listen_overrides_take_precedence() {
        assert_eq!(resolve_listen(None, None, 8787, false), (8787, false));
        assert_eq!(resolve_listen(Some(0), None, 8787, true), (0, true));
        assert_eq!(resolve_listen(None, Some(true), 9000, false), (9000, true));
        assert_eq!(
            resolve_listen(Some(9001), Some(false), 9000, true),
            (9001, false)
        );
    }

    #[test]
    fn fixed_lines() {
        assert_eq!(
            listening_line(8787, Path::new("/srv/cf")),
            "crateforge server listening on http://127.0.0.1:8787 (mode=server, data=/srv/cf)"
        );
        let data = serde_json::json!({ "code": "AB12CD", "deviceName": "iPad\n" });
        assert_eq!(
            pairing_request_line(&data),
            "pairing requested: code=AB12CD device=\"iPad\\n\" — approve with: crateforge pair approve AB12CD"
        );
    }

    #[test]
    fn lock_is_exclusive_and_released_on_drop() {
        let dir = tempfile::tempdir().unwrap();
        let first = acquire_lock(dir.path()).unwrap();
        assert!(first.is_some());
        // 同じデータでもう 1 つは取れない (同一プロセス内の別ハンドルでも排他になる)。
        assert!(acquire_lock(dir.path()).unwrap().is_none());
        drop(first);
        // 並行するほかのテストが子プロセスを fork した瞬間は、exec までロックの fd を
        // 子が持っているので、解放直後の取り直しは少し待つ。
        let reacquired = (0..50).any(|_| {
            acquire_lock(dir.path()).unwrap().is_some() || {
                std::thread::sleep(std::time::Duration::from_millis(20));
                false
            }
        });
        assert!(reacquired);
    }
}

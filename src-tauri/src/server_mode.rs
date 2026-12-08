//! サーバー常駐モード (`crateforge --server`) のヘッドレス実行 (#88 P1a)。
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

/// `<app_data_dir>/server.lock` を排他ロックする。ほかのヘッドレスサーバーが同じデータで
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

/// `--server` を実行して終了コードを返す。
pub fn run(args: ServerArgs) -> i32 {
    // GTK を初期化してよいか (= Tauri の App を作れるか) を判定する。
    // サーバー専用ビルド (`desktop` feature 無し) には Tauri が無いので、常に `--headless` 扱い。
    let headless = crate::cli::should_run_headless(
        args.headless || cfg!(not(feature = "desktop")),
        crate::cli::USES_X11_OR_WAYLAND,
        std::env::var_os("DISPLAY").as_deref(),
        std::env::var_os("WAYLAND_DISPLAY").as_deref(),
    );
    if !headless {
        // TODO(#88 P1b): 表示サーバーのある環境 (Windows / macOS / デスクトップの Linux) では、
        // ウィンドウ無しの Tauri App + トレイで動かす (再生・Cast・SMTC も生きる、
        // single-instance で 2 回目の起動はウィンドウを開く)。P1a では暫定でヘッドレス実行に回す。
        crate::elog!(
            "crateforge: note: tray mode is not implemented yet; running headless (no remote playback)"
        );
    }
    run_headless(args)
}

fn run_headless(args: ServerArgs) -> i32 {
    let dirs = match resolve_dirs(args.data_dir.as_deref()) {
        Ok(d) => d,
        Err(e) => {
            crate::elog!("crateforge: {e}");
            return 1;
        }
    };

    // 二重起動の防止。同じデータで 2 つのサーバーが動くと、ポート・解析ワーカー・
    // ペアリングのセッション (プロセスのメモリ上) が分かれてしまう。
    // TODO(#88 P1b): デスクトップ起動との同時起動 (single-instance で一本化する) は P1b で扱う。
    let _lock = match acquire_lock(&dirs.data) {
        Ok(Some(f)) => f,
        Ok(None) => {
            crate::elog!(
                "crateforge: a server is already running with this data directory ({})",
                dirs.data.display()
            );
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
    let (cfg_port, cfg_lan, token) = {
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
        match crate::commands::api::read_config_from_db(&db) {
            // `api_server_enabled` は見ない: サーバー常駐なので設定が off でも起動する。
            Ok((_enabled, port, lan, token)) => (port, lan, token),
            Err(e) => {
                crate::elog!("crateforge: cannot read settings: {e}");
                return 1;
            }
        }
    };
    let port = args.port.unwrap_or(cfg_port);
    let lan = args.lan.unwrap_or(cfg_lan);
    // LAN 公開でトークンが未生成なら作る (デスクトップの自動起動と同じ手順)。
    if let Err(e) = crate::db::Database::open(&dirs.data)
        .map_err(|e| e.to_string())
        .and_then(|db| crate::commands::api::ensure_lan_token(&db, lan, token.as_deref()))
    {
        crate::elog!("crateforge: cannot create the LAN token: {e}");
        return 1;
    }

    // 4. 解析ワーカー。投入 (`POST /api/tracks/analyze`) されたときだけ動く。起動時に自動では
    //    解析しない (CPU の弱いサーバー機で常時 1 コアを使わないように。#88 の「常駐機では既定 OFF」)。
    let analyzer = crate::analyzer::Analyzer::new(ctx.clone());

    // 7. の購読はサーバー起動より前に始める (起動直後のペアリング要求を取りこぼさないため)。
    let mut events = ctx.events.subscribe();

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
    let line = format!(
        "{LISTENING_PREFIX}{bound} (mode=server, data={})",
        dirs.data.display()
    );
    crate::logging::write_line("info", &line);
    say(&line);
    if lan {
        say(&format!(
            "crateforge server: LAN access enabled on port {bound} (token required)"
        ));
    }

    // 7. ペアリング要求を標準出力とログに出す (承認する画面が無いので、承認のしかたも添える)。
    crate::rt::spawn(async move {
        use tokio::sync::broadcast::error::RecvError;
        loop {
            match events.recv().await {
                Ok(ev) if ev.event == "pairing-requested" => {
                    let code = ev.data["code"].as_str().unwrap_or("").to_string();
                    // 端末名はクライアントの申告なので Debug 表記で出す (制御文字をエスケープ)。
                    let device = ev.data["deviceName"].as_str().unwrap_or("");
                    let msg = format!(
                        "pairing requested: code={code} device={device:?} — approve with: crateforge pair approve {code}"
                    );
                    crate::logging::write_line("info", &msg);
                    say(&msg);
                }
                Ok(_) | Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => break,
            }
        }
    });

    // 8. Ctrl+C / SIGTERM でグレースフルに止める。`ServerControl::stop` は中で block_on するので、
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
fn say(line: &str) {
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
    fn lock_is_exclusive_and_released_on_drop() {
        let dir = tempfile::tempdir().unwrap();
        let first = acquire_lock(dir.path()).unwrap();
        assert!(first.is_some());
        // 同じデータでもう 1 つは取れない (同一プロセス内の別ハンドルでも排他になる)。
        assert!(acquire_lock(dir.path()).unwrap().is_none());
        drop(first);
        assert!(acquire_lock(dir.path()).unwrap().is_some());
    }
}

// サーバー専用ビルド (`--no-default-features`、#88) では、デスクトップ (Tauri コマンド・再生) からしか
// 呼ばれない関数が大量に未使用になる。警告で埋もれないよう、そのビルドに限って黙らせる。
#![cfg_attr(not(feature = "desktop"), allow(dead_code, unused_imports))]

// GUI・再生・OS 連携 (Tauri / rodio / souvlaki / libdiscid / rbx-cli) に依存するモジュールは
// `desktop` feature のときだけ入れる。API サーバー・DB・解析・ペアリング・CLI はどちらのビルドにも残る。
mod analyzer;
mod api;
mod app_ctx;
#[cfg(all(feature = "desktop", any(target_os = "macos", test)))]
mod app_menu;
#[cfg(all(feature = "desktop", any(target_os = "macos", test)))]
mod apple_script;
mod artwork;
mod audio;
#[cfg(feature = "desktop")]
mod autostart;
mod cast;
#[cfg(feature = "desktop")]
mod cd_ripper;
mod cli;
mod commands;
mod converter;
mod db;
#[cfg(feature = "desktop")]
mod desktop_mode;
mod devices;
#[cfg(all(feature = "desktop", any(target_os = "macos", test)))]
mod dock_menu;
mod ffmpeg;
#[cfg(feature = "desktop")]
mod fonts;
mod importer;
mod itunes_xml;
mod library;
mod library_match;
mod library_snapshot;
mod logging;
// M3U / M3U8 の取り込み・書き出し (#290)。パスの照合に `open_with` を使うのでデスクトップだけ。
#[cfg(feature = "desktop")]
mod m3u;
#[cfg(all(feature = "desktop", target_os = "macos"))]
mod mac_native;
mod mdns;
mod metadata;
mod models;
mod natural_sort;
mod now_playing;
#[cfg(feature = "desktop")]
mod open_with;
mod organizer;
mod pairing;
#[cfg(feature = "desktop")]
mod playback_target;
mod playlist_rules;
mod proc;
mod rating;
#[cfg(feature = "desktop")]
mod rbx_cli;
mod relaunch;
mod rip_job;
mod rt;
mod search_query;
mod server_identity;
mod server_mode;
mod smart;
#[cfg(feature = "desktop")]
mod smtc;
mod sync;
#[cfg(feature = "desktop")]
mod taskbar;
mod text_fold;
#[cfg(feature = "desktop")]
mod traktor_nml;
mod transient;
#[cfg(feature = "desktop")]
mod updater;
#[cfg(feature = "desktop")]
mod usb_export;

#[cfg(feature = "desktop")]
use std::sync::Mutex;

#[cfg(feature = "desktop")]
use tauri::Manager;

/// アートワークが無い / 読めない場合の 404 レスポンス。
#[cfg(feature = "desktop")]
fn not_found() -> tauri::http::Response<Vec<u8>> {
    tauri::http::Response::builder()
        .status(404)
        .body(Vec::new())
        .expect("static 404 response")
}

pub fn run() {
    // アプリ内の更新などで、終了中の前のプロセスから起動された: 前のプロセスが終わるまで待つ
    // (single-instance の転送先が終了中で、起動が消えないように。#324)。
    relaunch::wait_for_predecessor();
    // ヘッドレスの `--server` / `pair` / `autostart` (管理操作) / `--help` などは
    // Tauri の Builder を作る前に振り分ける (#88)。ヘッドレスでは GTK を初期化しないので、
    // ディスプレイの無いサーバー機でも起動できる。Tauri を起動する (通常起動・トレイ常駐) なら下へ進む。
    match cli::dispatch() {
        cli::Dispatch::Exit(code) => std::process::exit(code),
        #[cfg(feature = "desktop")]
        cli::Dispatch::Desktop(launch) => run_desktop(launch),
        // サーバー専用ビルドでは cli::dispatch が必ず終了コードを返す (引数なしの起動も使い方の誤り)。
        #[cfg(not(feature = "desktop"))]
        cli::Dispatch::Desktop(_) => std::process::exit(cli::EXIT_USAGE),
    }
}

/// デスクトップアプリ (Tauri) を起動する。`launch.server` があればトレイ常駐モード (#88 P1b):
/// ウィンドウを作らずトレイに常駐し、API サーバーを設定に関係なく起動する (`desktop_mode`)。
#[cfg(feature = "desktop")]
fn run_desktop(launch: cli::DesktopLaunch) {
    // 前回のポータブル自己アップデートで残った旧 exe を掃除する。
    updater::cleanup_stale();

    let launch_state = match desktop_mode::LaunchState::from_launch(launch) {
        Ok(s) => s,
        Err(e) => {
            crate::elog!("crateforge: {e}");
            std::process::exit(1);
        }
    };
    #[cfg(target_os = "macos")]
    apple_script::register();

    let tray = launch_state.is_tray();
    // ウィンドウを閉じたときに残るか・転送されてきた起動の受け付け (#324)。
    let lifecycle = desktop_mode::Lifecycle::new(tray);
    // `--data-dir` で起動したときは、ウィンドウの位置・大きさもその下に保存する。
    // 装飾 (タイトルバーの有無) は保存・復元しない。Windows はメインウィンドウを枠なしで作り
    // 自前のタイトルバーを使うので、以前の版で保存された `decorated=true` を戻すと OS のバーと二重になる。
    let window_state_flags = tauri_plugin_window_state::StateFlags::all()
        - tauri_plugin_window_state::StateFlags::DECORATIONS;
    let window_state = match launch_state.window_state_file() {
        Some(f) => tauri_plugin_window_state::Builder::default()
            .with_state_flags(window_state_flags)
            .with_filename(f.to_string_lossy().into_owned()),
        None => tauri_plugin_window_state::Builder::default().with_state_flags(window_state_flags),
    };

    let audio_player = Mutex::new(audio::AudioPlayer::new());
    let smtc_state = Mutex::new(smtc::SmtcState::new());
    // 内蔵 API サーバーの稼働ハンドル。setup / コマンドから差し替える。
    let api_server: Mutex<Option<api::ServerControl>> = Mutex::new(None);
    // デバイスペアリング レジストリ。axum ハンドラと Tauri コマンドで共有する。
    let pairing_registry = pairing::PairingRegistry::default();
    // 有効トークン集合 (legacy 共有トークン + デバイス別トークン)。axum ハンドラと
    // Tauri コマンドで Arc を共有する。中身は setup で DB から初期化する。
    let valid_tokens = devices::ValidTokens::default();

    let builder = tauri::Builder::default()
        // 単一インスタンス化: 起動中にもう一度起動された (exe をもう一度開いた・「このアプリで開く」で
        // 音声ファイルを開いた・`--server` をもう一度起動した) ときは、既存プロセスへ argv を転送して
        // 新しいプロセスは終了する。プラグインの規約どおり最初に登録する。
        // setup の途中に届いた起動は溜めて setup の最後に、終了の途中に届いた起動は終了後に
        // 新しいプロセスとして処理する (#324。desktop_mode::on_second_instance)。
        .plugin(tauri_plugin_single_instance::init(|app, argv, cwd| {
            desktop_mode::on_second_instance(app, argv, cwd);
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        // ウィンドウのサイズ・位置・最大化状態を次回起動時に復元する。メインウィンドウは setup
        // (またはトレイ / 2 回目の起動) で作るので、作ったときにこのプラグインが復元する。
        .plugin(window_state.build())
        // 埋め込みジャケットを `artwork://localhost/<percent-encoded path>` で配信。
        // <img> から遅延ロードされ、WebView がレスポンスをキャッシュする。
        // `?s=<px>` を付けると段階 (64/128/256/512/1024) に丸めた縮小版を返し、
        // `<app_cache_dir>/artwork-thumbs` にディスクキャッシュする (artwork::thumb)。
        // s 無しは従来どおり原本。Windows では `http://artwork.localhost/...` になるが
        // path / query の形は同じ。
        .register_asynchronous_uri_scheme_protocol("artwork", |ctx, request, responder| {
            // convertFileSrc は `/<encodeURIComponent(path)>` を作る。先頭スラッシュは
            // 1 個だけ剥がす (絶対パスの先頭 `/` を誤って消さないため)。
            let raw = request.uri().path();
            let path_enc = raw.strip_prefix('/').unwrap_or(raw).to_string();
            let bucket = artwork::thumb::parse_size_query(request.uri().query());
            let cache_dir = bucket.and_then(|_| {
                app_ctx::AppCtx::of(ctx.app_handle())
                    .ok()
                    .map(|c| c.app_cache_dir.join(artwork::thumb::CACHE_DIR_NAME))
            });
            // スレッドを 1 リクエストごとに立てず、tokio の blocking プールに載せる。
            // 重い処理 (抽出・縮小) の同時実行数は artwork::thumb 側のセマフォで絞る。
            tauri::async_runtime::spawn(async move {
                let path = percent_encoding::percent_decode_str(&path_enc)
                    .decode_utf8_lossy()
                    .into_owned();
                let resp = match artwork::thumb::load(path, bucket, cache_dir).await {
                    Some((data, mime)) => tauri::http::Response::builder()
                        .status(200)
                        .header(tauri::http::header::CONTENT_TYPE, mime)
                        .header(tauri::http::header::CACHE_CONTROL, "max-age=86400")
                        .body(data)
                        .unwrap_or_else(|_| not_found()),
                    None => not_found(),
                };
                responder.respond(resp);
            });
        })
        // キャッシュ済み CJK フォントを `font://localhost/<filename>` で配信。
        // フロントエンドは CSS の @font-face src に convertFileSrc で生成した URL を渡す。
        .register_asynchronous_uri_scheme_protocol("font", |ctx, request, responder| {
            // AppHandle をクローンして spawn に移動する。
            let app = ctx.app_handle().clone();
            let raw = request.uri().path();
            let filename_enc = raw.strip_prefix('/').unwrap_or(raw).to_string();
            std::thread::spawn(move || {
                let filename = percent_encoding::percent_decode_str(&filename_enc)
                    .decode_utf8_lossy()
                    .into_owned();
                // セキュリティ: パス区切りを含むリクエストは拒否する。
                if filename.contains('/') || filename.contains('\\') {
                    responder.respond(not_found());
                    return;
                }
                let resp = match fonts::cache_path(&app) {
                    Some(dir) => {
                        let font_path = dir.parent().unwrap_or(&dir).join(&filename);
                        match std::fs::read(&font_path) {
                            Ok(data) => tauri::http::Response::builder()
                                .status(200)
                                .header(tauri::http::header::CONTENT_TYPE, "font/otf")
                                .header(tauri::http::header::CACHE_CONTROL, "max-age=86400")
                                .body(data)
                                .unwrap_or_else(|_| not_found()),
                            Err(_) => not_found(),
                        }
                    }
                    None => not_found(),
                };
                responder.respond(resp);
            });
        })
        .manage(audio_player)
        .manage(smtc_state)
        .manage(smtc::LatestNowPlaying::default())
        .manage(api_server)
        .manage(pairing_registry)
        .manage(valid_tokens)
        // Cast Receiver 用の Media Ticket。API サーバー (起動のたびに取り直す) と共有する。
        .manage(cast::media_ticket::MediaTickets::default())
        // API の `library-changed` の間引きの状態。API サーバーを立て直しても引き継ぐ。
        .manage(api::notify::SharedCoalescer::default())
        .manage(commands::sync::SyncRuntime::default())
        .manage(commands::playback::PreviewMode::default())
        .manage(commands::playback_persist::PlaybackPersister::default())
        .manage(commands::output_device::OutputDeviceNotices::default())
        // USB 書き出し (rbx-cli) の単一実行ガード。
        .manage(usb_export::UsbExportRuntime::default())
        // 「このアプリで開く」: フロント準備前に届いたファイルの溜め置きと、一時再生曲のレジストリ。
        .manage(open_with::PendingOpen::default())
        .manage(transient::TransientTracks::default());
    // OS 通知: トレイ常駐のペアリング要求と、閉じてトレイに残ったときの案内 (#324)。
    // (トレイ常駐の API サーバーの上書きは desktop_mode::server_args を見る。commands::api)
    // macOS のメニューバー。ほかの OS にはメニューを付けない (`Builder::menu` を呼ぶとウィンドウに付く)。
    #[cfg(target_os = "macos")]
    let builder = builder
        .manage(app_menu::AppMenu::default())
        .menu(app_menu::build);
    builder
        .plugin(tauri_plugin_notification::init())
        .manage(launch_state)
        .manage(lifecycle)
        .manage(desktop_mode::Tray::default())
        .on_menu_event(desktop_mode::on_menu_event)
        // トレイ常駐でメインウィンドウを閉じたら、次に開くウィンドウのために受け取りの状態を戻す。
        .on_window_event(|window, event| {
            if window.label() == desktop_mode::MAIN_WINDOW
                && matches!(event, tauri::WindowEvent::Destroyed)
            {
                desktop_mode::on_main_window_destroyed(window.app_handle());
            }
        })
        .setup(move |app| {
            let mode = if tray {
                app_ctx::RunMode::Server
            } else {
                app_ctx::RunMode::Desktop
            };
            // AppHandle に依存しない実行コンテキスト (#88)。ディレクトリを 1 回だけ解決し
            // (`--data-dir` があればその下)、イベントは WebView と `GET /api/events` の購読者の
            // 両方へ流す。API サーバー・解析ワーカ・CD 取り込み・Tauri コマンドの DB などはこれを使う。
            // app_data_dir が解決できない環境では DB も開けずアプリとして動かないので、起動を止める。
            let ctx = {
                let launch = app.state::<desktop_mode::LaunchState>();
                app_ctx::AppCtx::for_desktop(app.handle(), launch.data_dirs.as_ref(), mode)?
            };

            // クラッシュ痕跡を残すためのファイルロガー + panic フックを最初に仕込む
            // (GUI 起動で stderr が残らない。panic=abort でも abort 前にフックが走る)。
            logging::install(&ctx.app_data_dir);

            // 同じデータフォルダでヘッドレスのサーバー (`crateforge --server --headless`) と同時に
            // 動かさない (同じ DB への二重書き込みと API ポートの取り合いを防ぐ)。デスクトップ同士は
            // single-instance で 1 つにまとまるので、ここで取れないのはヘッドレスのサーバーが動いているとき。
            // ロックファイルを作れない (読み取り専用など) ときは従来どおり起動する。
            // 終了中の前のデスクトップがまだ持っていることがあるので、少し待って取り直す (#324)。
            match desktop_mode::acquire_data_dir_lock(&ctx.app_data_dir) {
                Ok(Some(lock)) => {
                    app.manage(desktop_mode::DataDirLock(lock));
                    // 次に起動し直すプロセスには、このロックが離される (= このプロセスが終わる) まで待たせる。
                    relaunch::set_held_lock(ctx.app_data_dir.join(server_mode::LOCK_FILE));
                }
                Ok(None) => {
                    desktop_mode::abort_setup(app.handle());
                    refuse_to_start_while_server_runs(app.handle(), &ctx.app_data_dir);
                    return Ok(());
                }
                Err(e) => {
                    logging::write_line(
                        "warn",
                        &format!("cannot lock {} (continuing): {e}", server_mode::LOCK_FILE),
                    );
                }
            }

            // 通常起動はメインウィンドウを作る (以前は tauri.conf.json から Tauri が setup の直前に
            // 作っていた。同じ設定・同じ順序になるよう、ほかの初期化より先に作る)。
            // トレイ常駐ではウィンドウを作らない (2 回目の起動・トレイから開く)。
            if !tray {
                desktop_mode::create_main_window(app.handle())?;
            }
            app.manage(ctx.clone());

            // artwork:// サムネイルのディスクキャッシュを容量上限まで掃除する。
            // バックグラウンドスレッドで少し待ってから走るので起動はブロックしない。
            artwork::thumb::spawn_startup_trim(
                ctx.app_cache_dir.join(artwork::thumb::CACHE_DIR_NAME),
            );

            // 以前の版が取り込みで読み落とした値 (アルバムアーティスト・2 つ目以降のジャンル・コンピレーション) を、
            // ファイルのタグと照らし合わせて直す (曲ごとに 1 回だけ。読めなかった曲は次の起動か、編集の直前に
            // 確かめる)。
            library::tag_recheck::spawn_startup_recheck(ctx.clone());

            // zip ドロップ取り込み (整理 ON) の一時展開フォルダの残骸を消す。通常は取り込み後に
            // 消しているが、取り込み中の終了やクラッシュで残った分の保険。ドロップより前に
            // 終わらせたいので同期で消す (普段は空)。
            if let Ok(root) = commands::drop_import::staging_root(app.handle()) {
                importer::zip_extract::purge_staging_root(&root);
            }

            // バックグラウンド音声解析ワーカを起動して managed state に載せる。
            app.manage(analyzer::Analyzer::new(ctx.clone()));

            // 再生先 (Local / Google Cast) の振り分け窓口。再生系のコマンド・ワーカー・
            // Remote API はすべてこれを経由するので、ワーカー起動より前に manage する。
            // 起動時は常に Local (Cast へ自動接続しない)。
            app.manage(playback_target::PlaybackCoordinator::new(
                std::sync::Arc::new(playback_target::TauriEnv::new(app.handle().clone())),
            ));
            // Cast 端末の探索 (最初に一覧を開いたときに browse を始める)。
            let discovery_handle = app.handle().clone();
            app.manage(cast::discovery::CastDiscovery::new(move |devices| {
                use tauri::Emitter;
                let _ = discovery_handle.emit("cast-devices-changed", devices);
            }));

            // 曲の自動送りを駆動するワーカースレッド。AudioPlayer の manage 後に起動する
            // (ワーカーが app.state::<Mutex<AudioPlayer>> を参照するため)。
            // フロントのポーリングではなく Rust 側で送るので、WebView がスロットルされても
            // 再生が継続する。
            let advance_handle = app.handle().clone();
            std::thread::spawn(move || {
                commands::playback::advance_worker(advance_handle);
            });

            // 前回終了時の再生キュー / 再生状態を復元する (#159)。曲は一時停止状態で
            // 保存位置に読み込むだけで自動再生はしない。永続化ワーカーは復元の後に起動する
            // (先に動くと空のキューで保存済みの状態を上書きしてしまうため)。
            // 保存済みの出力デバイス (#170) を先に開き、復元した曲がそのデバイスに載るようにする。
            commands::output_device::apply_saved(app.handle());
            commands::playback_persist::restore(app.handle());
            // 出力デバイスの抜去監視 / システム既定への追従。
            let output_handle = app.handle().clone();
            std::thread::spawn(move || {
                commands::output_device::watch_worker(output_handle);
            });
            let persist_handle = app.handle().clone();
            std::thread::spawn(move || {
                commands::playback_persist::persist_worker(persist_handle);
            });

            // SMTC is best-effort: failure here shouldn't block app launch.
            // (トレイとタスクバーの再生ボタンは、失敗しても動く)
            let handle = app.handle().clone();
            if let Err(e) = smtc::init(&handle) {
                crate::elog!("SMTC init failed (non-fatal): {}", e);
                logging::write_line("warn", &format!("SMTC init failed (non-fatal): {}", e));
            }

            #[cfg(target_os = "macos")]
            dock_menu::log_status();

            // 有効トークン集合を DB から初期化する (legacy 共有トークン + 全デバイス
            // トークン)。サーバー自動起動より前に済ませておくことで、起動直後から
            // 既存デバイスが認証できる。DB を開けない場合は空集合のまま続行する。
            // 設定「閉じたときにトレイに残す」(既定オン、#324) も同じ DB から読む。
            let mut close_to_tray = true;
            {
                let valid = app.state::<devices::ValidTokens>();
                if let Ok(db) = db::Database::open(&ctx.app_data_dir) {
                    devices::reload_valid_tokens(&db, &valid);
                    close_to_tray = desktop_mode::read_close_to_tray(&db);
                }
            }

            // 「このアプリで開く」で起動された場合 (Windows / Linux) は argv にファイルが載る。
            // フロントの準備前なので溜めておき、マウント時に取り出してもらう。
            // トレイ常駐 (`--server ...`) の argv はファイルではないので見ない。
            if !tray {
                let args: Vec<String> = std::env::args_os()
                    .map(|a| a.to_string_lossy().into_owned())
                    .collect();
                let cwd = std::env::current_dir().ok();
                let paths = open_with::paths_from_args(&args, cwd.as_deref());
                open_with::receive(app.handle(), paths);
            }

            // DJ アシスト (#280): 今の曲の受け取り口。Icecast 受信は設定でオンのときだけ待ち受ける
            // (bind 失敗は非致命、状態に載せてミニ画面・設定に出す)。
            {
                let svc = now_playing::NowPlayingService::new(std::sync::Arc::new(
                    now_playing::AppEnv(ctx.clone()),
                ));
                svc.start_from_settings();
                app.manage(svc);
            }

            // ペアリング要求を標準出力・ログ (と、ウィンドウが無ければ OS 通知) に出す。通常起動でも
            // 閉じてトレイに残っているあいだに要求が届くので、起動のしかたに関係なく始める。
            // 購読はサーバー起動より前に始める (起動直後の要求を取りこぼさないため)。
            desktop_mode::spawn_pairing_notifier(app.handle(), &ctx);

            // 前回 enabled だった場合のみ内蔵 API サーバーを自動起動する (トレイ常駐では常に起動)。
            // bind 失敗 (ポート使用中など) は非致命: 警告だけ出して起動はブロックしない。
            // トレイ常駐ではサーバーが本体なので、起動できなければヘッドレスと同じく終了コード 1 で終わる。
            {
                let server_state = app.state::<Mutex<Option<api::ServerControl>>>();
                let pairing_reg = app.state::<pairing::PairingRegistry>();
                let valid = app.state::<devices::ValidTokens>();
                if let Err(e) = commands::api::start_if_enabled(
                    app.handle(),
                    &server_state,
                    &pairing_reg,
                    &valid,
                ) {
                    if tray {
                        let msg = format!("cannot start the API server: {e}");
                        logging::write_line("error", &msg);
                        crate::elog!("crateforge: {msg}");
                        std::process::exit(1);
                    }
                    crate::elog!("API server auto-start failed (non-fatal): {}", e);
                    logging::write_line(
                        "warn",
                        &format!("API server auto-start failed (non-fatal): {}", e),
                    );
                }
            }

            if tray {
                // 起動行はヘッドレスと同じ形式 (e2e テストや運用スクリプトが実ポートを読む)。
                let bound = app
                    .state::<Mutex<Option<api::ServerControl>>>()
                    .lock()
                    .ok()
                    .and_then(|g| g.as_ref().map(|c| c.addr.port()));
                if let Some(port) = bound {
                    let line = server_mode::listening_line(port, &ctx.app_data_dir);
                    logging::write_line("info", &line);
                    server_mode::say(&line);
                }
                logging::write_line(
                    "info",
                    &format!("server mode start (tray, pid={})", std::process::id()),
                );
                desktop_mode::install_tray(app.handle());
            }
            // 通常起動: 設定「閉じたときにトレイに残す」がオンなら起動時からトレイアイコンを出す (#324)。
            // トレイ常駐ではアイコンは上で出している (設定の値は覚えておくだけ)。
            desktop_mode::apply_close_to_tray(app.handle(), close_to_tray);

            app.manage(desktop_mode::SetupDone);
            // setup の途中に届いた 2 回目の起動を処理する (#324 の 5)。
            desktop_mode::finish_setup(app.handle());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            // library
            commands::library::import_library,
            commands::library::export_library,
            commands::library::import_files,
            commands::library::import_folders,
            commands::duplicates::find_rip_duplicates,
            commands::duplicates::plan_import,
            commands::duplicates::import_with_actions,
            commands::drop_import::prepare_drop_paths,
            commands::drop_import::cleanup_import_staging,
            commands::drop_import::embed_drop_artwork,
            commands::library::refresh_tech_metadata,
            commands::library::rescan_file_existence,
            commands::library::relocate_track_file,
            commands::library::preview_relocate_paths,
            commands::library::relocate_paths,
            commands::library::relocate_path_suggestions,
            commands::library::get_tracks,
            commands::library::count_tracks,
            commands::library::get_track_ids,
            commands::library::get_tracks_by_ids,
            commands::library::search_tracks,
            commands::library::get_library_stats,
            commands::library::update_track,
            commands::library::update_tracks,
            commands::library::set_track_rating,
            commands::library::set_tracks_rating,
            commands::library::add_genre_tag,
            commands::library::remove_genre_tag,
            commands::library::edit_genre_tags,
            commands::library::get_all_genre_tags,
            commands::library::get_all_tags,
            commands::library::get_track_tags,
            commands::library::add_track_tags,
            commands::library::remove_track_tags,
            commands::library::get_library_root,
            commands::library::set_library_root,
            commands::library::detect_library_root,
            commands::library::get_search_fold_level,
            commands::library::set_search_fold_level,
            commands::library::get_albums,
            commands::library::count_albums,
            commands::library::get_album_tracks,
            commands::library::get_artists,
            commands::library::count_artists,
            commands::library::get_artist_albums,
            // バックアップ / 復元 / 整合性チェック / VACUUM (#167)
            commands::backup::backup_library,
            commands::backup::restore_library,
            commands::backup::check_library_integrity,
            commands::backup::vacuum_library,
            commands::snapshot::export_library_snapshot,
            commands::library::delete_tracks,
            commands::library::preview_delete_tracks,
            commands::library::reveal_in_file_manager,
            // artwork
            commands::activity::list_activity,
            commands::activity::latest_undoable_activity,
            commands::activity::get_activity,
            commands::activity::undo_activity,
            commands::artwork::set_artwork_from_data,
            commands::artwork::set_artwork_from_file,
            commands::artwork::remove_artwork,
            // playlists
            commands::playlists::get_playlists,
            commands::playlists::get_playlist_tracks,
            commands::playlists::create_playlist,
            commands::playlists::rename_playlist,
            commands::playlists::delete_playlist,
            commands::playlists::get_playlist_track_count,
            commands::playlists::count_playlist_tracks,
            commands::playlists::get_playlist_track_ids,
            commands::playlists::get_smart_playlist_counts,
            commands::playlists::add_tracks_to_playlist,
            commands::playlists::remove_track_from_playlist,
            commands::playlists::remove_tracks_from_playlist,
            commands::playlists::reorder_playlist_tracks,
            commands::playlists::create_smart_playlist,
            commands::playlists::search_to_smart_criteria,
            commands::playlists::update_smart_criteria,
            commands::playlists::get_smart_criteria,
            commands::playlists::get_smart_playlist_tracks,
            commands::playlists::restore_itunes_smart_playlists,
            commands::m3u::import_m3u_playlist,
            commands::m3u::export_playlist_m3u,
            // playback
            commands::playback::play_track,
            commands::playback::pause,
            commands::playback::resume,
            commands::playback::stop,
            commands::playback::seek,
            commands::playback::get_playback_state,
            commands::playback::get_recent_tracks,
            commands::playback::set_queue,
            commands::playback::enqueue_track,
            commands::playback::enqueue_tracks,
            commands::playback::enqueue_tracks_next,
            commands::playback::enqueue_track_next,
            commands::playback::remove_queue_at,
            commands::playback::move_queue_item,
            commands::playback::clear_queue,
            commands::playback::get_queue,
            commands::playback::play_queue_at,
            commands::playback::play_next,
            commands::playback::play_prev,
            commands::playback::set_shuffle,
            commands::playback::set_repeat,
            commands::playback::set_volume,
            commands::playback::set_replaygain,
            commands::playback::set_preview_mode,
            commands::playback::get_preview_mode,
            commands::playback_persist::get_playback_restored,
            // 「このアプリで開く」(ファイル関連付け) / 一時再生曲
            commands::open_with::take_pending_open_files,
            commands::open_with::play_opened_files,
            commands::open_with::import_transient_track,
            commands::output_device::list_output_devices,
            commands::output_device::set_output_device,
            commands::output_device::take_output_device_notices,
            // 再生先 (Google Cast)
            commands::cast::list_cast_devices,
            commands::cast::refresh_cast_devices,
            commands::cast::get_cast_status,
            commands::cast::set_playback_target,
            commands::cast::disconnect_cast,
            // ripping
            commands::ripping::detect_disc,
            commands::ripping::list_cd_drives,
            commands::ripping::disc_present,
            commands::ripping::lookup_release_by_disc_id,
            commands::ripping::lookup_release_by_toc,
            commands::ripping::compute_disc_id,
            commands::ripping::rip_cd,
            commands::ripping::organize_active,
            // conversion
            commands::convert::convert_tracks,
            commands::convert::convert_replace_tracks,
            // ffmpeg (resolution / on-demand download)
            commands::ffmpeg::get_ffmpeg_status,
            commands::ffmpeg::download_ffmpeg,
            // USB 書き出し (rekordbox 互換 / CDJ 向け、外部 rbx-cli)
            commands::usb_export::get_rbx_cli_status,
            commands::usb_export::download_rbx_cli,
            commands::usb_export::set_rbx_cli_path,
            commands::usb_export::get_traktor_nml_status,
            commands::usb_export::set_traktor_nml_path,
            commands::usb_export::usb_list_devices,
            commands::usb_export::usb_eject,
            commands::usb_export::usb_export_plan,
            commands::usb_export::usb_export_start,
            commands::usb_export::usb_export_cancel,
            commands::usb_export::usb_export_status,
            // audio analysis
            commands::analysis::analyze_tracks,
            commands::analysis::get_analysis,
            commands::analysis::get_analysis_status,
            commands::analysis::get_all_analyses,
            commands::analysis::get_analyses_for_tracks,
            commands::analysis::get_similar,
            commands::analysis::build_smooth_order,
            // declarative playlist rules
            commands::rules::validate_rules,
            commands::rules::preview_rules,
            commands::rules::apply_rules,
            commands::rules::read_text_file,
            commands::rules::write_text_file,
            // updater
            commands::updater::check_for_update,
            commands::updater::download_and_run_update,
            commands::updater::quit_app,
            // 内蔵 API サーバー
            commands::api::get_api_server_status,
            commands::api::set_api_server_config,
            commands::api::set_api_lan_enabled,
            commands::api::regenerate_api_token,
            commands::api::get_server_name,
            commands::api::set_server_name,
            commands::api::lan_qr_svg,
            // ログイン時の自動起動 (#88)
            commands::autostart::get_autostart,
            commands::autostart::set_autostart,
            // 閉じたときにトレイに残す (#324)
            commands::tray::get_close_to_tray,
            commands::tray::set_close_to_tray,
            // デバイスペアリング
            commands::pairing::approve_pairing,
            commands::pairing::list_pending_pairings,
            commands::pairing::list_paired_devices,
            commands::pairing::revoke_device,
            // federation slave sync
            commands::sync::sync_pair_start,
            commands::sync::sync_pair_poll,
            commands::sync::sync_list_sources,
            commands::sync::sync_list_selections,
            commands::sync::sync_set_selection_policy,
            commands::sync::sync_remove_selection,
            commands::sync::sync_list_remote_playlists,
            commands::sync::sync_playlist_size_estimate,
            commands::sync::sync_provision,
            commands::sync::sync_provision_status,
            commands::sync::sync_resync,
            commands::sync::sync_eviction_candidates,
            commands::sync::sync_evict,
            commands::sync::sync_storage_usage,
            commands::sync::sync_writeback_plan,
            commands::sync::sync_writeback_apply,
            commands::sync::sync_list_pushable,
            commands::sync::sync_push_tracks,
            commands::sync::sync_push_analyses,
            // DJ アシスト (#280)
            commands::now_playing::now_playing_get_state,
            commands::now_playing::now_playing_set_icecast,
            commands::now_playing::now_playing_set_manual,
            commands::now_playing::now_playing_choose,
            commands::now_playing::now_playing_reset_session,
            commands::now_playing::now_playing_suggest,
            commands::now_playing::open_assist_window,
            // フォント
            commands::fonts::list_system_fonts,
            commands::fonts::get_ui_font,
            commands::fonts::set_ui_font,
            commands::fonts::cjk_font_status,
            commands::fonts::download_cjk_font,
            // macOS のメニューバー
            #[cfg(target_os = "macos")]
            commands::app_menu::take_pending_menu_command,
        ])
        .build(tauri::generate_context!())
        .inspect(before_run)
        .expect("error while building tauri application")
        .run(move |app, event| {
            // macOS: Finder の「このアプリで開く」/ 既定のプレーヤーで開いたファイルは
            // argv ではなくこのイベントで届く (起動直後はフロントより先に来うる)。
            // トレイ常駐でウィンドウが無ければ、開いたファイルを受け取るためにウィンドウも開く。
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Opened { urls } = &event {
                if app.try_state::<desktop_mode::SetupDone>().is_some()
                    && app.get_webview_window(desktop_mode::MAIN_WINDOW).is_none()
                {
                    desktop_mode::show_main_window(app);
                }
                open_with::receive(app, open_with::paths_from_urls(urls));
            }
            // macOS: 起動中のアプリをもう一度開いた (Dock のクリック・Finder・Spotlight) ときは
            // single-instance を通らずこのイベントになる。ウィンドウが無ければ開く (トレイ常駐で閉じたあと)。
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen {
                has_visible_windows,
                ..
            } = &event
            {
                if !*has_visible_windows && app.try_state::<desktop_mode::SetupDone>().is_some() {
                    desktop_mode::show_main_window(app);
                }
            }
            // 閉じたらトレイに残す (トレイ常駐・設定「閉じたときにトレイに残す」): 最後のウィンドウを
            // 閉じても終了しない。トレイの「終了」・quit_app・更新の再起動は app.exit なので止めない。
            if let tauri::RunEvent::ExitRequested { code, api, .. } = &event {
                if desktop_mode::should_prevent_exit(desktop_mode::keeps_running(app), *code) {
                    api.prevent_exit();
                    desktop_mode::on_closed_to_tray(app);
                } else {
                    desktop_mode::begin_exit(app);
                }
            }
            // 終了時に再生キュー / 再生位置を即時保存する (#159)。server.lock が取れずに起動を
            // 止めたときは何も復元していないので保存しない (空の状態で上書きしないため)。
            if let tauri::RunEvent::Exit = event {
                // macOS の「終了」(Cmd+Q) は ExitRequested を通らずにここへ来る。
                desktop_mode::begin_exit(app);
                // 終了処理のあいだに起動されたものは、ここへ転送させずに次のプロセスとして動かす
                // (`server.lock` が離されるのを待つ)。プラグインに任せると登録が外れるのはこの処理の
                // あとで、メッセージを処理していない Windows では、転送された起動が消える。
                tauri_plugin_single_instance::destroy(app);
                if app.try_state::<desktop_mode::SetupDone>().is_none() {
                    return;
                }
                commands::playback_persist::flush(app);
                // Cast のチケットを失効させ、Receiver との接続を閉じる。
                if let Some(coord) = app.try_state::<playback_target::PlaybackCoordinator>() {
                    let coord = coord.inner().clone();
                    tauri::async_runtime::block_on(coord.shutdown());
                }
                if let Some(d) = app.try_state::<cast::discovery::CastDiscovery>() {
                    d.stop();
                }
                if let Some(np) = app.try_state::<now_playing::NowPlayingService>() {
                    np.shutdown();
                }
                // 実行中の rbx-cli (USB 書き出し) を孤児にしない。
                commands::usb_export::shutdown(app);
                // API サーバーを止める (トレイ常駐が書いた server-port も消す。トレイの「終了」で
                // 既に止めていれば何もしない)。開いている SSE もここで閉じる。終了中はメインスレッドを
                // 長く止めない (次の起動の single-instance の転送を受けられない時間を短くする) ため、
                // グレースフル停止は短く待って、終わらなければ打ち切る (プロセスがすぐ終わるので十分)。
                let ctrl = app
                    .try_state::<Mutex<Option<api::ServerControl>>>()
                    .and_then(|s| s.lock().ok().and_then(|mut g| g.take()));
                if let Some(c) = ctrl {
                    c.stop_within(std::time::Duration::from_millis(500));
                }
                // 終了の途中に届いた起動を、新しいプロセスとして起動し直す (#324 の 1 / 3)。
                desktop_mode::respawn_forwarded(app);
                desktop_mode::remove_tray(app);
            }
        });
}

/// アプリを作ったあと、イベントループを動かす前に 1 回 (macOS では tao の app delegate ができている)。
#[cfg(feature = "desktop")]
#[cfg_attr(not(target_os = "macos"), allow(unused_variables))]
fn before_run(app: &tauri::App) {
    #[cfg(target_os = "macos")]
    {
        mac_native::set_app(app.handle());
        dock_menu::install();
    }
}

/// 同じデータフォルダでヘッドレスのサーバーが動いているので、デスクトップは起動しない (#88)。
/// ダイアログで知らせて (標準エラーとログにも出す)、閉じたら終了コード 1 で終わる。
/// setup の中ではブロックするダイアログを出せないので、コールバックで終了する。
/// 何も初期化していないので、終了処理を通さず `std::process::exit(1)` で直接終える。
#[cfg(feature = "desktop")]
fn refuse_to_start_while_server_runs(app: &tauri::AppHandle, app_data_dir: &std::path::Path) {
    use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
    let msg = server_mode::lock_busy_message(app_data_dir);
    logging::write_line("error", &msg);
    crate::elog!("crateforge: {msg}");
    app.dialog()
        .message("サーバー（crateforge --server）が同じライブラリで動いています。止めてから開いてください。")
        .title("Crateforge")
        .kind(MessageDialogKind::Error)
        .show(|_| std::process::exit(1));
}

//! 内蔵 API サーバーの起動 / 停止 / 状態取得コマンド。
//!
//! 設定は `app_state` テーブルに永続化する:
//!   - `api_server_enabled` : "true" / "false"
//!   - `api_server_port`    : 数値文字列 (既定 8787)
//! 稼働中の [`api::ServerControl`] は managed state (`Mutex<Option<ServerControl>>`)
//! に保持する。
//!
//! 設定キーと設定の読み書き ([`read_config_from_db`] / [`ensure_lan_token`]) はサーバー専用ビルド
//! (`--no-default-features`、#88) でも使うので残し、Tauri コマンドと AppHandle を使う部分だけを
//! `desktop` feature で切る。

#[cfg(feature = "desktop")]
use std::sync::Mutex;

#[cfg(feature = "desktop")]
use tauri::{AppHandle, Manager, State};

#[cfg(feature = "desktop")]
use crate::api;
#[cfg(feature = "desktop")]
use crate::commands::library::open_db;
#[cfg(feature = "desktop")]
use crate::devices::ValidTokens;
#[cfg(feature = "desktop")]
use crate::pairing::PairingRegistry;

/// API サーバーの設定キー: 有効フラグ。
pub const KEY_ENABLED: &str = "api_server_enabled";
/// API サーバーの設定キー: 待受ポート。
pub const KEY_PORT: &str = "api_server_port";
/// 既定ポート。
pub const DEFAULT_PORT: u16 = 8787;
/// API サーバーの設定キー: LAN 公開フラグ。
pub const KEY_LAN_ENABLED: &str = "api_lan_enabled";
/// API サーバーの設定キー: LAN アクセストークン。
pub const KEY_TOKEN: &str = "api_token";

/// フロントへ返すサーバー状態。
#[cfg(feature = "desktop")]
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiServerStatus {
    /// 実際に使う有効フラグ (起動失敗していても enabled=true はあり得る)。トレイ常駐
    /// (`server_mode`) では設定に関係なく true。保存し直すときは `configured_enabled` を使う。
    pub enabled: bool,
    /// 保存されている設定の「有効」。トレイ常駐でも設定の値のまま (次の通常起動で使われる値)。
    pub configured_enabled: bool,
    /// 実際に待受中か (managed state にハンドルがあるか)。
    pub running: bool,
    /// 稼働中は実 bind ポート (フォールバック後の実ポート)、停止中は設定値。
    pub port: u16,
    /// 設定上の希望ポート。稼働中に `port` と違えば、使用中のためフォールバックした (E7)。
    pub configured_port: u16,
    /// running 時のみ `http://127.0.0.1:{port}` (port は実 bind ポート)。
    pub url: Option<String>,
    /// LAN 公開が有効かどうか。
    pub lan_enabled: bool,
    /// LAN トークン (lan_enabled=true のときのみ Some)。
    pub token: Option<String>,
    /// LAN 上の各 IPv4 アドレスで組み立てた URL 一覧。
    pub lan_urls: Vec<String>,
    /// サーバーとして起動中 (`crateforge --server` のトレイ常駐、#88)。設定の「有効」に関係なく
    /// 常に起動し、`enabled` も true になる。ポート・LAN 公開は起動引数が設定より優先。
    pub server_mode: bool,
}

/// トレイ常駐 (`--server`) で起動したときの引数 (`LaunchState::server`、#88)。これがあると
/// API サーバーは設定の「有効」に関係なく起動し、ポートと LAN 公開は起動引数を優先する
/// (ヘッドレスと同じ決め方: `server_mode::resolve_listen`)。通常起動では `None`。
#[cfg(feature = "desktop")]
fn server_args(app: &AppHandle) -> Option<crate::cli::ServerArgs> {
    app.try_state::<crate::desktop_mode::LaunchState>()
        .and_then(|s| s.server.clone())
}

/// 設定 (enabled, port, lan_enabled, token) に、トレイ常駐の上書きを反映する。
#[cfg(feature = "desktop")]
fn apply_override(
    ov: Option<&crate::cli::ServerArgs>,
    cfg: (bool, u16, bool, Option<String>),
) -> (bool, u16, bool, Option<String>) {
    let (enabled, port, lan, token) = cfg;
    match ov {
        None => (enabled, port, lan, token),
        Some(ov) => {
            let (port, lan) = crate::server_mode::resolve_listen(ov.port, ov.lan, port, lan);
            (true, port, lan, token)
        }
    }
}

/// 実際に使う設定 (トレイ常駐の上書きを反映したもの)。
#[cfg(feature = "desktop")]
fn effective_config(app: &AppHandle) -> Result<(bool, u16, bool, Option<String>), String> {
    let cfg = read_full_config(app)?;
    Ok(apply_override(server_args(app).as_ref(), cfg))
}

/// ランダムな 48 文字の hex トークンを生成する。
fn gen_token() -> String {
    let mut bytes = [0u8; 24];
    getrandom::getrandom(&mut bytes).unwrap_or_default();
    bytes.iter().map(|b| format!("{:02x}", b)).collect()
}

/// API サーバーの停止 / LAN 公開 OFF を Cast に伝える (Receiver が音源を取れなくなるので
/// チケットを失効させて切断する)。再起動後も LAN で待受中なら何もしない。
#[cfg(feature = "desktop")]
fn notify_cast(app: &AppHandle) {
    if let Some(c) = app.try_state::<crate::playback_target::PlaybackCoordinator>() {
        let c = c.inner().clone();
        tauri::async_runtime::spawn(async move { c.on_media_server_changed().await });
    }
}

/// API サーバーを起動する。`api::start` は AppHandle を受け取らない (#88) ので、
/// ここで managed state から AppCtx と共有物 (Media Ticket・解析ワーカ・今の曲・
/// 間引きの状態) を集め、デスクトップ専用のサービスとして AppHandle を添えて渡す。
#[cfg(feature = "desktop")]
fn start_server(
    app: &AppHandle,
    port: u16,
    lan_enabled: bool,
    valid_tokens: ValidTokens,
    pairings: PairingRegistry,
) -> Result<api::ServerControl, String> {
    let ctx = crate::app_ctx::AppCtx::of(app)?;
    let services = api::ApiServices {
        tokens: valid_tokens,
        pairings,
        // Media Ticket は managed state と共有する (未登録の構成では空のレジストリ = 全拒否)。
        cast_tickets: app
            .try_state::<crate::cast::media_ticket::MediaTickets>()
            .map(|t| t.inner().clone())
            .unwrap_or_default(),
        library_coalescer: app
            .try_state::<api::notify::SharedCoalescer>()
            .map(|c| c.inner().clone())
            .unwrap_or_default(),
        analyzer: app
            .try_state::<crate::analyzer::Analyzer>()
            .map(|a| a.inner().clone()),
        now_playing: app
            .try_state::<crate::now_playing::NowPlayingService>()
            .map(|n| n.inner().clone()),
        desktop: Some(api::DesktopServices { app: app.clone() }),
    };
    api::start(ctx, port, lan_enabled, services)
}

/// 設定 (enabled, port, lan_enabled, token) を DB から読む。
#[cfg(feature = "desktop")]
fn read_full_config(app: &AppHandle) -> Result<(bool, u16, bool, Option<String>), String> {
    let db = open_db(app)?;
    read_config_from_db(&db)
}

/// [`read_full_config`] の本体。ヘッドレス起動 (#88) は AppHandle を持たないので DB から直接読む。
pub(crate) fn read_config_from_db(
    db: &crate::db::Database,
) -> Result<(bool, u16, bool, Option<String>), String> {
    let enabled = db
        .get_state(KEY_ENABLED)
        .map_err(|e| e.to_string())?
        .map(|v| v == "true")
        .unwrap_or(false);
    let port = db
        .get_state(KEY_PORT)
        .map_err(|e| e.to_string())?
        .and_then(|v| v.parse::<u16>().ok())
        .unwrap_or(DEFAULT_PORT);
    let lan_enabled = db
        .get_state(KEY_LAN_ENABLED)
        .map_err(|e| e.to_string())?
        .map(|v| v == "true")
        .unwrap_or(false);
    let token = db.get_state(KEY_TOKEN).map_err(|e| e.to_string())?;
    Ok((enabled, port, lan_enabled, token))
}

/// 現在のサーバー状態を返す。設定値 + managed state の有無から組み立てる。
#[cfg(feature = "desktop")]
#[tauri::command]
pub fn get_api_server_status(
    app: AppHandle,
    server: State<'_, Mutex<Option<api::ServerControl>>>,
) -> Result<ApiServerStatus, String> {
    let server_mode = server_args(&app).is_some();
    // 設定は 1 回だけ読む (設定値の表示と、トレイ常駐の上書きを反映した実効値の両方に使う)。
    let cfg = read_full_config(&app)?;
    let (configured_enabled, configured_port) = (cfg.0, cfg.1);
    let (enabled, port, lan_enabled, token) = apply_override(server_args(&app).as_ref(), cfg);
    let guard = server.lock().map_err(|e| e.to_string())?;
    let running = guard.is_some();
    // 稼働中なら既存 guard から実 bind ポートを取り出す (二重ロックしない)。
    // 借用が guard を跨がないよう、ここで値を確定させてから guard を drop する。
    let live_port = guard.as_ref().map(|c| c.addr.port());
    drop(guard);
    // 実ポートが取れれば優先 (フォールバック後の実ポート)、無ければ設定値。
    let effective_port = live_port.unwrap_or(port);
    let url = if running {
        Some(format!("http://127.0.0.1:{effective_port}"))
    } else {
        None
    };
    // LAN IPv4 アドレスを列挙して URL を組み立てる。
    // - リンクローカル (169.254.x.x) とループバックを除外する。
    // - local_ip() で得た主 IP を先頭に並べ替える (フロントが [0] を推奨表示)。
    let lan_urls: Vec<String> = if running && lan_enabled {
        let primary_ip = local_ip_address::local_ip().ok();
        let mut addrs: Vec<std::net::Ipv4Addr> = local_ip_address::list_afinet_netifas()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(_, ip)| {
                if let std::net::IpAddr::V4(v4) = ip {
                    // ループバックとリンクローカル (169.254.x.x) を除外する。
                    if !v4.is_loopback() && !v4.is_link_local() {
                        return Some(v4);
                    }
                }
                None
            })
            .collect();
        // 主 IP が先頭に来るように並べ替える。
        if let Some(std::net::IpAddr::V4(primary_v4)) = primary_ip {
            if let Some(pos) = addrs.iter().position(|&a| a == primary_v4) {
                addrs.swap(0, pos);
            }
        }
        addrs
            .into_iter()
            .map(|v4| format!("http://{}:{}", v4, effective_port))
            .collect()
    } else {
        Vec::new()
    };
    let token_out = if lan_enabled { token } else { None };
    Ok(ApiServerStatus {
        enabled,
        configured_enabled,
        running,
        port: effective_port,
        configured_port,
        url,
        lan_enabled,
        token: token_out,
        lan_urls,
        server_mode,
    })
}

/// 有効フラグ / ポートを設定して反映する。
/// - 設定値は常に永続化する。
/// - 既存の稼働ハンドルがあれば必ず停止する。
/// - enabled なら新たに bind + serve を開始し managed state に格納する。
///   bind 失敗 (ポート使用中など) はエラー文字列を返す (enabled の保存自体は済んでいる)。
#[cfg(feature = "desktop")]
#[tauri::command]
pub fn set_api_server_config(
    app: AppHandle,
    server: State<'_, Mutex<Option<api::ServerControl>>>,
    pairings: State<'_, PairingRegistry>,
    valid_tokens: State<'_, ValidTokens>,
    enabled: bool,
    port: u16,
) -> Result<ApiServerStatus, String> {
    // 1. 設定を永続化 (トレイ常駐では「有効」を書き換えない。persist_server_config を参照)。
    {
        let db = open_db(&app)?;
        persist_server_config(
            &db,
            enabled,
            port,
            server_args(&app).is_some(),
        )?;
    }

    // 2. 既存ハンドルがあれば停止する。
    //    stop() は serve タスク終了 (最大 3 秒) を待ってブロックしうるので、
    //    guard を握ったままにせず ctrl を take して guard を drop してから停止する。
    let ctrl = {
        let mut guard = server.lock().map_err(|e| e.to_string())?;
        guard.take()
    };
    if let Some(c) = ctrl {
        c.stop();
    }

    // 3. enabled なら起動する。失敗時は running=false でエラーを返す。
    //    トレイ常駐 (`--server`) では常に起動し、ポート・LAN 公開は起動引数を優先する。
    let (enabled, port, lan_enabled, _) = effective_config(&app)?;
    if enabled {
        // api::start が起動時に DB から有効トークン集合を再構築するので、
        // ここでは共有の ValidTokens (Arc) を渡すだけでよい。
        match start_server(
            &app,
            port,
            lan_enabled,
            valid_tokens.inner().clone(),
            pairings.inner().clone(),
        ) {
            Ok(ctrl) => {
                let mut guard = server.lock().map_err(|e| e.to_string())?;
                *guard = Some(ctrl);
            }
            Err(e) => {
                notify_cast(&app);
                return Err(e);
            }
        }
    }

    // 4. 反映後の状態を返す。
    notify_cast(&app);
    get_api_server_status(app, server)
}

/// [`set_api_server_config`] の永続化。トレイ常駐 (`server_override`) では、画面の「有効」は
/// 起動引数で強制された値 (常に true) なので保存しない (保存すると、次に通常起動したときに
/// 有効にしたつもりの無い API サーバーが起動してしまう)。ポートはユーザーが入力した値なので保存する。
#[cfg_attr(not(feature = "desktop"), allow(dead_code))]
pub(crate) fn persist_server_config(
    db: &crate::db::Database,
    enabled: bool,
    port: u16,
    server_override: bool,
) -> Result<(), String> {
    if !server_override {
        db.set_state(KEY_ENABLED, if enabled { "true" } else { "false" })
            .map_err(|e| e.to_string())?;
    }
    db.set_state(KEY_PORT, &port.to_string())
        .map_err(|e| e.to_string())
}

/// アプリ起動時に「前回 enabled」だった場合へ自動起動する (setup から呼ぶ)。
/// 失敗は非致命で、呼び出し側でログするだけに留める。
#[cfg(feature = "desktop")]
pub fn start_if_enabled(
    app: &AppHandle,
    server: &Mutex<Option<api::ServerControl>>,
    pairings: &PairingRegistry,
    valid_tokens: &ValidTokens,
) -> Result<(), String> {
    // トレイ常駐 (`--server`) では設定の「有効」に関係なく起動する (effective_config)。
    let (enabled, port, lan_enabled, token) = effective_config(app)?;
    if !enabled {
        return Ok(());
    }
    if lan_enabled && token.is_none() {
        let db = open_db(app)?;
        ensure_lan_token(&db, lan_enabled, token.as_deref())?;
    }
    let ctrl = start_server(
        app,
        port,
        lan_enabled,
        valid_tokens.clone(),
        pairings.clone(),
    )?;
    let mut guard = server.lock().map_err(|e| e.to_string())?;
    *guard = Some(ctrl);
    Ok(())
}

/// LAN 有効でトークンが未生成の場合は生成して保存する (起動時の自動起動とヘッドレス起動で共通)。
/// 生成した legacy トークンは api::start 内の reload で有効集合へ反映される。
pub(crate) fn ensure_lan_token(
    db: &crate::db::Database,
    lan_enabled: bool,
    token: Option<&str>,
) -> Result<(), String> {
    if lan_enabled && token.is_none() {
        let new_token = gen_token();
        db.set_state(KEY_TOKEN, &new_token)
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// LAN 公開の有効/無効を切り替えて、サーバーを再起動する。
#[cfg(feature = "desktop")]
#[tauri::command]
pub fn set_api_lan_enabled(
    app: AppHandle,
    server: State<'_, Mutex<Option<api::ServerControl>>>,
    pairings: State<'_, PairingRegistry>,
    valid_tokens: State<'_, ValidTokens>,
    enabled: bool,
) -> Result<ApiServerStatus, String> {
    // 1. 設定を永続化。
    {
        let db = open_db(&app)?;
        db.set_state(KEY_LAN_ENABLED, if enabled { "true" } else { "false" })
            .map_err(|e| e.to_string())?;
        // LAN 有効化時にトークンが未設定なら生成して保存。
        if enabled {
            let token = db.get_state(KEY_TOKEN).map_err(|e| e.to_string())?;
            if token.is_none() {
                let new_token = gen_token();
                db.set_state(KEY_TOKEN, &new_token)
                    .map_err(|e| e.to_string())?;
            }
        }
    }

    // 2. 既存ハンドルがあれば停止する。
    //    stop() は最大 3 秒ブロックしうるので、guard を握ったままにせず
    //    ctrl を take → guard を drop してから停止する。
    let ctrl = {
        let mut guard = server.lock().map_err(|e| e.to_string())?;
        guard.take()
    };
    if let Some(c) = ctrl {
        c.stop();
    }

    // 3. api_server_enabled が true なら再起動する。
    let (api_enabled, port, lan_enabled, _) = effective_config(&app)?;
    if api_enabled {
        match start_server(
            &app,
            port,
            lan_enabled,
            valid_tokens.inner().clone(),
            pairings.inner().clone(),
        ) {
            Ok(ctrl) => {
                let mut guard = server.lock().map_err(|e| e.to_string())?;
                *guard = Some(ctrl);
            }
            Err(e) => {
                notify_cast(&app);
                return Err(e);
            }
        }
    }

    notify_cast(&app);
    get_api_server_status(app, server)
}

/// API トークンを再生成して、サーバーを再起動する。
#[cfg(feature = "desktop")]
#[tauri::command]
pub fn regenerate_api_token(
    app: AppHandle,
    server: State<'_, Mutex<Option<api::ServerControl>>>,
    pairings: State<'_, PairingRegistry>,
    valid_tokens: State<'_, ValidTokens>,
) -> Result<ApiServerStatus, String> {
    // 1. 新しい legacy 共有トークンを生成して永続化する。
    //    旧 legacy を有効集合から除き、新 legacy を加える (デバイス別トークンは残す)。
    //    サーバー再起動時は api::start の reload が DB から同じ集合を作り直すが、
    //    未起動時 (api_server_enabled=false) でも整合するようここでも更新しておく。
    {
        let db = open_db(&app)?;
        let old_token = db.get_state(KEY_TOKEN).map_err(|e| e.to_string())?;
        let new_token = gen_token();
        db.set_state(KEY_TOKEN, &new_token)
            .map_err(|e| e.to_string())?;
        if let Some(old) = old_token {
            valid_tokens.remove(&old);
        }
        valid_tokens.insert(new_token);
    }

    // 2. 既存ハンドルがあれば停止する。
    //    stop() は最大 3 秒ブロックしうるので、guard を握ったままにせず
    //    ctrl を take → guard を drop してから停止する。
    let ctrl = {
        let mut guard = server.lock().map_err(|e| e.to_string())?;
        guard.take()
    };
    if let Some(c) = ctrl {
        c.stop();
    }

    // 3. api_server_enabled が true なら再起動する。
    let (api_enabled, port, lan_enabled, _) = effective_config(&app)?;
    if api_enabled {
        match start_server(
            &app,
            port,
            lan_enabled,
            valid_tokens.inner().clone(),
            pairings.inner().clone(),
        ) {
            Ok(ctrl) => {
                let mut guard = server.lock().map_err(|e| e.to_string())?;
                *guard = Some(ctrl);
            }
            Err(e) => {
                notify_cast(&app);
                return Err(e);
            }
        }
    }

    notify_cast(&app);
    get_api_server_status(app, server)
}

/// 指定文字列 (URL など) から QR コードの SVG 文字列を生成して返す。
/// フロントが `<img src="data:image/svg+xml,...">` などとして表示する用途を想定。
#[cfg(feature = "desktop")]
#[tauri::command]
pub fn lan_qr_svg(data: String) -> Result<String, String> {
    use qrcode::render::svg;
    let code =
        qrcode::QrCode::new(data.as_bytes()).map_err(|e| format!("QR encode failed: {e}"))?;
    let svg_str = code.render::<svg::Color>().min_dimensions(180, 180).build();
    Ok(svg_str)
}

/// サーバー名の設定状態。`name` はユーザー設定値 (未設定なら None)、
/// `default_name` は未設定時に使われる既定名 (ホスト名)。
#[cfg(feature = "desktop")]
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerNameInfo {
    pub name: Option<String>,
    pub default_name: String,
}

/// サーバー名の設定を返す。
#[cfg(feature = "desktop")]
#[tauri::command]
pub fn get_server_name(app: AppHandle) -> Result<ServerNameInfo, String> {
    let db = open_db(&app)?;
    Ok(ServerNameInfo {
        name: crate::server_identity::stored_server_name(&db).map_err(|e| e.to_string())?,
        default_name: crate::server_identity::default_server_name(),
    })
}

/// サーバー名を設定する。前後空白は除去し、空 / 空白のみはクリア (既定名に戻す)。
/// 64 文字超・制御文字はエラー。mDNS 広告中なら新しい名前で張り直す。
#[cfg(feature = "desktop")]
#[tauri::command]
pub fn set_server_name(
    app: AppHandle,
    server: State<'_, Mutex<Option<api::ServerControl>>>,
    name: String,
) -> Result<ServerNameInfo, String> {
    let db = open_db(&app)?;
    let saved = crate::server_identity::save_server_name(&db, &name)?;
    let identity = crate::mdns::AdvertIdentity {
        server_id: crate::server_identity::ensure_server_id(&db).map_err(|e| e.to_string())?,
        server_name: crate::server_identity::effective_server_name(&db)
            .map_err(|e| e.to_string())?,
    };
    if let Ok(mut guard) = server.lock() {
        if let Some(ctrl) = guard.as_mut() {
            ctrl.readvertise(&identity);
        }
    }
    Ok(ServerNameInfo {
        name: saved,
        default_name: crate::server_identity::default_server_name(),
    })
}

#[cfg(test)]
mod persist_tests {
    use super::*;

    /// トレイ常駐で設定画面からポートを適用しても、保存済みの「有効」(OFF) は変えない。
    #[test]
    fn tray_mode_does_not_persist_forced_enabled() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::Database::open(dir.path()).unwrap();
        persist_server_config(&db, true, 9000, true).unwrap();
        let (enabled, port, _, _) = read_config_from_db(&db).unwrap();
        assert!(!enabled, "forced enabled must not be saved in tray mode");
        assert_eq!(port, 9000);
        // 既に保存済みの OFF も上書きしない。
        db.set_state(KEY_ENABLED, "false").unwrap();
        persist_server_config(&db, true, 9001, true).unwrap();
        assert!(!read_config_from_db(&db).unwrap().0);
        // 通常起動では従来どおり保存する。
        persist_server_config(&db, true, 9002, false).unwrap();
        assert_eq!(read_config_from_db(&db).unwrap().0, true);
        assert_eq!(read_config_from_db(&db).unwrap().1, 9002);
    }
}

#[cfg(all(test, feature = "desktop"))]
mod tests {
    use super::*;

    #[test]
    fn tray_mode_forces_server_and_prefers_args() {
        let cfg = || (false, 8787, false, Some("t".to_string()));
        // 通常起動は設定どおり。
        assert_eq!(apply_override(None, cfg()), cfg());
        // トレイ常駐は設定が OFF でも起動し、起動引数がポート・LAN 公開より優先。
        let ov = crate::cli::ServerArgs {
            port: Some(0),
            ..Default::default()
        };
        assert_eq!(
            apply_override(Some(&ov), cfg()),
            (true, 0, false, Some("t".to_string()))
        );
        let ov = crate::cli::ServerArgs {
            lan: Some(true),
            ..Default::default()
        };
        assert_eq!(
            apply_override(Some(&ov), cfg()),
            (true, 8787, true, Some("t".to_string()))
        );
    }
}

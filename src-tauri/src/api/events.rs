//! `GET /api/events` — `EventSink` に流れたイベントを Server-Sent Events で配信する (#88)。
//!
//! WebView が無い (ヘッドレス) ときや、外部のクライアントが `library-changed` などを
//! ポーリングせずに受け取るための口。各イベントは `event: <Tauri のイベント名>` /
//! `data: <ペイロードの JSON>` で、ペイロードは WebView へ送るものと同じ。
//!
//! - 認証は `auth_guard` に従う (GET なので LAN からもトークンがあれば読める。public にはしない)。
//! - 遅れて broadcast が `Lagged` になったら、取りこぼした分は読み飛ばして続ける
//!   (SSE は「何か変わった」を知らせる用途なので、最新から追えればよい)。
//! - 接続を保つため keep-alive のコメント行を定期的に送る。
//! - ストリームは次のときに閉じる (送り手の EventSink はプロセスと同じだけ生きるので、
//!   閉じる条件を持たないとグレースフル停止が応答ボディの終わりを待ち続ける):
//!   - サーバーの停止 / 再起動 ([`ApiState::shutdown`]。LAN の有効/無効の切り替えや
//!     トークンの再生成も再起動を伴う)。
//!   - LAN のトークンで繋いだ接続で、そのトークンが有効集合から消えたとき (端末の失効など)。
//!     イベントを送る前と、[`AUTH_RECHECK_INTERVAL`] ごとに確かめる。

use std::convert::Infallible;
use std::net::SocketAddr;
use std::time::Duration;

use axum::extract::State;
use axum::response::sse::{Event, KeepAlive, Sse};
use futures_util::Stream;
use tokio::sync::broadcast::error::RecvError;
use tokio_util::sync::CancellationToken;

use super::ApiState;
use crate::app_ctx::ServerEvent;
use crate::devices::ValidTokens;

/// keep-alive のコメントを送る間隔。プロキシや OS の無通信切断より十分短くする。
const KEEP_ALIVE_INTERVAL: Duration = Duration::from_secs(15);

/// LAN のトークンで繋いだ接続について、トークンがまだ有効かを確かめ直す間隔。
/// イベントが流れない間も、失効した端末への接続をこの間隔のうちに閉じる。
const AUTH_RECHECK_INTERVAL: Duration = Duration::from_secs(5);

/// 開いているストリームを閉じる条件。
pub(crate) struct StreamGuard {
    /// サーバーの停止合図 ([`ApiState::shutdown`])。
    shutdown: CancellationToken,
    /// LAN のトークンで認証した接続なら (有効トークン集合, 提示されたトークン)。
    /// ループバックの接続はトークンを使わないので `None` (サーバーの停止でだけ閉じる)。
    lan_token: Option<(ValidTokens, String)>,
}

impl StreamGuard {
    /// 接続の認証がまだ有効か。
    fn still_authorized(&self) -> bool {
        self.lan_token
            .as_ref()
            .is_none_or(|(tokens, token)| tokens.role_for(token).is_some())
    }
}

/// この PC 自身からの接続にだけ流すイベントか。
///
/// `pairing-requested` はペアリングのセッション ID とコードを含む。セッション ID があれば
/// `GET /api/pair/poll` で承認後のトークンを横取りできるので、LAN のトークン保持者
/// (別の端末) に流してはいけない。承認するのはこの PC の利用者なので、ループバックだけで足りる。
pub(crate) fn is_loopback_only_event(name: &str) -> bool {
    matches!(name, "pairing-requested")
}

/// 接続元がこの PC 自身か。`auth_guard` と同じく、接続情報が無い (プロセス内のテスト) なら
/// ループバック扱い。加えて DNS リバインディング対策として Host / Origin も確かめる
/// (悪意のあるページが自分のドメインを 127.0.0.1 に向け直して EventSource で読むのを防ぐ)。
fn is_privileged_viewer(req: &axum::extract::Request) -> bool {
    let peer_is_loopback = req
        .extensions()
        .get::<axum::extract::ConnectInfo<SocketAddr>>()
        .is_none_or(|ci| ci.0.ip().is_loopback());
    peer_is_loopback && super::is_same_machine_request(req)
}

/// `ServerEvent` を SSE の 1 件にする。
fn to_sse_event(ev: &ServerEvent) -> Event {
    Event::default()
        .event(ev.event.as_str())
        .data(ev.data.to_string())
}

/// [`event_stream`] が持ち回る状態。
struct StreamState {
    rx: tokio::sync::broadcast::Receiver<ServerEvent>,
    guard: StreamGuard,
    recheck: tokio::time::Interval,
}

/// broadcast の受信を SSE のストリームにする。`privileged` でなければループバック限定の
/// イベントは飛ばす。次のときにストリームを閉じる: 送り手 (EventSink) がすべて drop された、
/// サーバーの停止合図が来た、LAN のトークンが失効した ([`StreamGuard`])。
fn event_stream(
    rx: tokio::sync::broadcast::Receiver<ServerEvent>,
    privileged: bool,
    guard: StreamGuard,
) -> impl Stream<Item = Result<Event, Infallible>> {
    let mut recheck = tokio::time::interval(AUTH_RECHECK_INTERVAL);
    recheck.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let state = StreamState { rx, guard, recheck };
    futures_util::stream::unfold(state, move |mut st| async move {
        loop {
            tokio::select! {
                // 停止を最優先する (イベントが詰まっていても停止を待たせない)。
                biased;
                _ = st.guard.shutdown.cancelled() => return None,
                _ = st.recheck.tick() => {
                    if !st.guard.still_authorized() {
                        return None;
                    }
                }
                res = st.rx.recv() => match res {
                    Ok(ev) => {
                        // 失効した端末には、次の確認を待たずに 1 件も送らない。
                        if !st.guard.still_authorized() {
                            return None;
                        }
                        if !privileged && is_loopback_only_event(&ev.event) {
                            continue;
                        }
                        return Some((Ok(to_sse_event(&ev)), st));
                    }
                    // 遅れて取りこぼした分は読み飛ばして続ける。
                    Err(RecvError::Lagged(_)) => continue,
                    Err(RecvError::Closed) => return None,
                },
            }
        }
    })
}

/// `GET /api/events` — SSE で `EventSink` のイベントを流す。
pub async fn stream_events(
    State(state): State<ApiState>,
    req: axum::extract::Request,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let privileged = is_privileged_viewer(&req);
    // LAN の接続は、auth_guard を通ったトークンを覚えておき、失効したら閉じる。
    // ループバック (接続情報が無いプロセス内のテストも含む) はトークンを使わない。
    let peer_is_loopback = req
        .extensions()
        .get::<axum::extract::ConnectInfo<SocketAddr>>()
        .is_none_or(|ci| ci.0.ip().is_loopback());
    let lan_token = if peer_is_loopback {
        None
    } else {
        super::provided_token(&req).map(|t| (state.tokens.clone(), t))
    };
    let guard = StreamGuard {
        shutdown: state.shutdown.clone(),
        lan_token,
    };
    // 応答を返す前に購読を始めるので、クライアントが応答ヘッダを受け取った後に
    // 送られたイベントは必ず届く (それより前のものは届かない)。
    let rx = state.ctx.events.subscribe();
    Sse::new(event_stream(rx, privileged, guard))
        .keep_alive(KeepAlive::new().interval(KEEP_ALIVE_INTERVAL))
}

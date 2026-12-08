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

use std::convert::Infallible;
use std::net::SocketAddr;
use std::time::Duration;

use axum::extract::State;
use axum::response::sse::{Event, KeepAlive, Sse};
use futures_util::Stream;
use tokio::sync::broadcast::error::RecvError;

use super::ApiState;
use crate::app_ctx::ServerEvent;

/// keep-alive のコメントを送る間隔。プロキシや OS の無通信切断より十分短くする。
const KEEP_ALIVE_INTERVAL: Duration = Duration::from_secs(15);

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

/// broadcast の受信を SSE のストリームにする。`privileged` でなければループバック限定の
/// イベントは飛ばす。送り手 (EventSink) がすべて drop されたらストリームを閉じる。
fn event_stream(
    rx: tokio::sync::broadcast::Receiver<ServerEvent>,
    privileged: bool,
) -> impl Stream<Item = Result<Event, Infallible>> {
    futures_util::stream::unfold(rx, move |mut rx| async move {
        loop {
            match rx.recv().await {
                Ok(ev) => {
                    if !privileged && is_loopback_only_event(&ev.event) {
                        continue;
                    }
                    return Some((Ok(to_sse_event(&ev)), rx));
                }
                // 遅れて取りこぼした分は読み飛ばして続ける。
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => return None,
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
    // 応答を返す前に購読を始めるので、クライアントが応答ヘッダを受け取った後に
    // 送られたイベントは必ず届く (それより前のものは届かない)。
    let rx = state.ctx.events.subscribe();
    Sse::new(event_stream(rx, privileged))
        .keep_alive(KeepAlive::new().interval(KEEP_ALIVE_INTERVAL))
}

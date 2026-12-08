//! リモートコントロール (`/api/remote/*`)。デスクトップ (`desktop` feature) のときだけ入れる。
//!
//! リモート再生は再生エンジン (rodio)・Cast の切り替え・キュー操作の Tauri コマンドをそのまま呼ぶので
//! `AppHandle` と managed state に依存する。サーバー専用ビルド (`--no-default-features`、#88) では
//! 同じ名前のハンドラがすべて 503 を返す (`api::remote` のスタブ。`api/mod.rs`)。

use axum::extract::{Json as ExtractJson, State};
use axum::http::StatusCode;
use axum::Json;
use serde_json::{json, Value};

use tauri::Manager;

use super::error::ApiError;
use super::ApiState;

/// リモート再生に使う AppHandle。デスクトップのサービスが無い (ヘッドレス) ときは 503
/// ([`ApiState::desktop`])。リモート再生は再生エンジン・Cast・キュー操作の Tauri コマンドを
/// そのまま呼ぶので、ここだけは AppHandle に依存したままにしている。
fn remote_app(state: &ApiState) -> Result<&tauri::AppHandle, ApiError> {
    state.desktop().map(|d| &d.app)
}

/// 再生操作の振り分け先。Cast 中は Cast 端末へ作用する。
fn remote_coordinator(app: &tauri::AppHandle) -> crate::playback_target::PlaybackCoordinator {
    app.state::<crate::playback_target::PlaybackCoordinator>()
        .inner()
        .clone()
}

/// 再生操作の失敗を HTTP エラーへ。Cast の接続断・LAN 無効などは 409 (状態の問題)。
fn play_error(e: crate::playback_target::PlayError) -> ApiError {
    match e {
        crate::playback_target::PlayError::Local(m) => {
            ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, m)
        }
        crate::playback_target::PlayError::Cast(e) => {
            ApiError::new(StatusCode::CONFLICT, e.to_string())
        }
    }
}

/// track_id で曲を再生するヘルパ (remote_play / remote_prev から呼ぶ)。
/// `preview` は試聴 (preview) モードで再生するか。曲を指定して再生する操作は常に通常再生 (false)、
/// 「前の曲」だけはデスクトップの ⏮ と同じく今のモードを保つ。
async fn play_by_id_for_remote(
    state: &ApiState,
    app: &tauri::AppHandle,
    track_id: i64,
    preview: bool,
) -> Result<(), ApiError> {
    // ライブラリ外の一時再生曲 (デスクトップで「このアプリで開く」した曲) は DB に無い。
    // キュー上の前後移動で当たることがあるので、DB 照合を飛ばして Coordinator に任せる。
    if crate::transient::is_transient_id(track_id) {
        return remote_coordinator(app)
            .play_track(track_id, preview)
            .await
            .map_err(play_error);
    }
    let track = state
        .db()?
        .get_track_by_track_id(track_id)?
        // リモート操作の失敗はモバイルにそのまま表示されうるので日本語にする (E9)。
        .ok_or_else(|| ApiError::not_found("曲が見つかりません"))?;
    if track.location_path.as_deref().unwrap_or("").is_empty() {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "この曲にはファイルの場所がありません",
        ));
    }
    remote_coordinator(app)
        .play_track(track_id, preview)
        .await
        .map_err(play_error)
}

/// `GET /api/remote/queue` — 現在の再生キューを返す。
/// `trackIds` は `ordered_track_ids()` の順序 (シャッフル込みの再生順)、
/// `currentIndex` は `order_pos()` (再生中ならその位置、無ければ null)。
pub async fn remote_get_queue(State(state): State<ApiState>) -> Result<Json<Value>, ApiError> {
    let app = remote_app(&state)?;
    let player = app.state::<std::sync::Mutex<crate::audio::AudioPlayer>>();
    let guard = player
        .lock()
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let track_ids = guard.ordered_track_ids();
    let current_index: Value = match guard.order_pos() {
        Some(pos) => Value::Number(serde_json::Number::from(pos as i64)),
        None => Value::Null,
    };
    Ok(Json(json!({
        "trackIds": track_ids,
        "currentIndex": current_index,
    })))
}

/// `GET /api/remote/state` — 有効な再生先 (Cast 中は Cast) の再生状態を返す。
/// `PlaybackState` のフィールド (isPlaying/currentTrackId/positionMs/durationMs) に加え、
/// Web UI が音量スライダー・shuffle/repeat トグルを初期反映できるよう
/// volume/shuffle/repeat も含める。`playbackTarget` / `connectionState` は後方互換の追加。
pub async fn remote_get_state(State(state): State<ApiState>) -> Result<Json<Value>, ApiError> {
    let coord = remote_coordinator(remote_app(&state)?);
    Ok(Json(remote_state_json(&coord.get_state(), &coord.status())))
}

/// `/api/remote/state` のボディを組み立てる。
fn remote_state_json(ps: &crate::models::PlaybackState, cast: &crate::cast::CastStatus) -> Value {
    json!({
        "isPlaying": ps.is_playing,
        "currentTrackId": ps.current_track_id,
        "positionMs": ps.position_ms,
        "durationMs": ps.duration_ms,
        "volume": ps.volume,
        "shuffle": ps.shuffle,
        "repeat": repeat_mode_str(ps.repeat),
        "playbackTarget": cast.target,
        "connectionState": cast.connection_state,
    })
}

/// `RepeatMode` を Web API の文字列表現 ("off"|"all"|"one") に変換する。
fn repeat_mode_str(mode: crate::audio::RepeatMode) -> &'static str {
    match mode {
        crate::audio::RepeatMode::Off => "off",
        crate::audio::RepeatMode::All => "all",
        crate::audio::RepeatMode::One => "one",
    }
}

/// `POST /api/remote/play` のボディ。
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemotePlayBody {
    pub track_id: i64,
}

/// `POST /api/remote/play` — 指定曲を再生する。
pub async fn remote_play(
    State(state): State<ApiState>,
    ExtractJson(body): ExtractJson<RemotePlayBody>,
) -> Result<StatusCode, ApiError> {
    let app = remote_app(&state)?;
    play_by_id_for_remote(&state, app, body.track_id, false).await?;
    app.state::<crate::analyzer::Analyzer>()
        .submit(vec![body.track_id], false);
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/remote/pause` — 一時停止する。
pub async fn remote_pause(State(state): State<ApiState>) -> Result<StatusCode, ApiError> {
    let app = remote_app(&state)?;
    remote_coordinator(app).pause().await.map_err(play_error)?;
    Ok(StatusCode::NO_CONTENT)
}

/// `remote_resume` の振る舞い。停止 (曲が読み込まれていない) 状態からの resume は、
/// AudioPlayer に sink が無く何も鳴らないため、キューの現在位置から再生し直す (#B3)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResumePlan {
    /// 一時停止中 (曲が読み込まれている): そのまま再開する。
    Resume,
    /// 停止中: キュー上の位置 (order index) の曲を頭から再生する。
    PlayQueueAt(usize),
    /// 停止中でキューも空: 何もしない (204)。
    Nothing,
}

/// 現在曲 (`current_track_id`)・キュー位置 (`order_pos`)・キュー長から resume の振る舞いを決める。
/// - 曲が読み込まれていれば (一時停止中/再生中) 通常の resume。
/// - 停止中ならキューの現在位置、位置が無ければ先頭から再生する。
/// - 位置がキュー長を超えている (キュー縮小後) 場合も先頭へ戻す。
pub(crate) fn plan_resume(
    current_track_id: Option<i64>,
    order_pos: Option<usize>,
    queue_len: usize,
) -> ResumePlan {
    if current_track_id.is_some() {
        return ResumePlan::Resume;
    }
    if queue_len == 0 {
        return ResumePlan::Nothing;
    }
    match order_pos {
        Some(pos) if pos < queue_len => ResumePlan::PlayQueueAt(pos),
        _ => ResumePlan::PlayQueueAt(0),
    }
}

/// キュー (再生順) の `order_index` にジャンプして再生する。Up Next の行タップと同じ
/// `commands::playback::play_queue_at` を使うので、キュー順・シャッフル順は保たれる。
/// 範囲外は 400 (ルート未実装の古いホストの 404 とクライアントが区別できるように)。
async fn play_queue_index_for_remote(
    app: &tauri::AppHandle,
    order_index: usize,
) -> Result<Option<i64>, ApiError> {
    let len = app
        .state::<std::sync::Mutex<crate::audio::AudioPlayer>>()
        .lock()
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ordered_track_ids()
        .len();
    if order_index >= len {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            format!("キューの範囲外です（位置 {order_index} / {len} 曲）"),
        ));
    }
    let tid = crate::commands::playback::play_queue_at(app.clone(), order_index)
        .await
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    if let Some(tid) = tid {
        app.state::<crate::analyzer::Analyzer>()
            .submit(vec![tid], false);
    }
    Ok(tid)
}

/// `POST /api/remote/resume` — 再生を再開する。
/// 停止後 (曲が読み込まれていない) は、キューの現在位置の曲から再生し直す。
pub async fn remote_resume(State(state): State<ApiState>) -> Result<StatusCode, ApiError> {
    let app = remote_app(&state)?;
    let coord = remote_coordinator(app);
    let current = coord.get_state().current_track_id;
    let (order_pos, queue_len) = {
        let player = app.state::<std::sync::Mutex<crate::audio::AudioPlayer>>();
        let guard = player
            .lock()
            .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        (guard.order_pos(), guard.ordered_track_ids().len())
    };
    match plan_resume(current, order_pos, queue_len) {
        ResumePlan::Resume => coord.resume().await.map_err(play_error)?,
        ResumePlan::PlayQueueAt(idx) => {
            play_queue_index_for_remote(app, idx).await?;
        }
        ResumePlan::Nothing => {}
    }
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/remote/play-at` のボディ。`index` は `GET /api/remote/queue` の
/// `trackIds` (再生順) に対する位置。
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemotePlayAtBody {
    pub index: usize,
}

/// `POST /api/remote/play-at` — キュー (再生順) の指定位置にジャンプして再生する。
/// キューの中身・順序は変えない (デスクトップの Up Next 行クリックと同じ)。
/// 応答は `{ "trackId": <再生した曲> }`。範囲外は 400。
pub async fn remote_play_at(
    State(state): State<ApiState>,
    ExtractJson(body): ExtractJson<RemotePlayAtBody>,
) -> Result<Json<Value>, ApiError> {
    let app = remote_app(&state)?;
    let tid = play_queue_index_for_remote(app, body.index).await?;
    Ok(Json(json!({ "trackId": tid })))
}

/// `POST /api/remote/stop` — 再生を停止する。
pub async fn remote_stop(State(state): State<ApiState>) -> Result<StatusCode, ApiError> {
    let app = remote_app(&state)?;
    remote_coordinator(app).stop().await.map_err(play_error)?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/remote/next` — キューの次の曲へ進む (末尾なら停止)。
pub async fn remote_next(State(state): State<ApiState>) -> Result<Json<Value>, ApiError> {
    let app = remote_app(&state)?;
    let tid = crate::commands::playback::next_track(app)
        .await
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(Json(json!({ "trackId": tid })))
}

/// `POST /api/remote/prev` — 「前の曲」。デスクトップの ⏮ と同じ 3 秒ルール
/// ([`crate::commands::playback::prev_target`]): 今の曲を 3 秒を超えて再生していれば
/// その曲を頭から再生し直し、そうでなければキューの前の曲へ戻る。
/// 返り値 `{ "trackId": 再生した曲 | null }` (前の曲が無ければ null)。
pub async fn remote_prev(State(state): State<ApiState>) -> Result<Json<Value>, ApiError> {
    let app = remote_app(&state)?;
    let prev_id = crate::commands::playback::prev_target(app)?;
    if let Some(tid) = prev_id {
        // デスクトップの ⏮ (play_prev) と同じく、試聴 (preview) 中ならそのモードのまま再生する。
        // (リモートからの頭出しで、デスクトップの試聴が黙って通常再生に切り替わらないように。)
        let preview = crate::commands::playback::preview_on(app);
        play_by_id_for_remote(&state, app, tid, preview).await?;
        Ok(Json(json!({ "trackId": tid })))
    } else {
        Ok(Json(json!({ "trackId": Value::Null })))
    }
}

/// `POST /api/remote/seek` のボディ。
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSeekBody {
    pub position_ms: u64,
}

/// `POST /api/remote/seek` — 指定位置にシークする。
pub async fn remote_seek(
    State(state): State<ApiState>,
    ExtractJson(body): ExtractJson<RemoteSeekBody>,
) -> Result<StatusCode, ApiError> {
    let app = remote_app(&state)?;
    remote_coordinator(app)
        .seek(body.position_ms)
        .await
        .map_err(play_error)?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/remote/set-queue` のボディ。
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSetQueueBody {
    pub track_ids: Vec<i64>,
    pub start_index: Option<usize>,
    /// true ならキューを置き換えた後、`start_index` の曲から再生を始める。
    /// 省略/false は従来どおりキューの置き換えのみ (後方互換)。
    #[serde(default)]
    pub play: bool,
}

/// `POST /api/remote/set-queue` — 再生キューを設定する。`play: true` なら開始位置の曲を再生する。
pub async fn remote_set_queue(
    State(state): State<ApiState>,
    ExtractJson(body): ExtractJson<RemoteSetQueueBody>,
) -> Result<StatusCode, ApiError> {
    let app = remote_app(&state)?;
    let start_tid = {
        let player = app.state::<std::sync::Mutex<crate::audio::AudioPlayer>>();
        let mut guard = player
            .lock()
            .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        guard.set_queue(body.track_ids, body.start_index.unwrap_or(0));
        // set_queue 後の order_pos は開始曲を指す (shuffle ON でも開始曲が先頭)。
        guard.current_track_id_in_order()
    };
    crate::commands::playback::emit_queue_changed(app);
    if body.play {
        if let Some(tid) = start_tid {
            play_by_id_for_remote(&state, app, tid, false).await?;
            app.state::<crate::analyzer::Analyzer>()
                .submit(vec![tid], false);
        }
    }
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/remote/volume` のボディ。
#[derive(serde::Deserialize)]
pub struct RemoteVolumeBody {
    pub volume: f32,
}

/// `POST /api/remote/volume` — 音量を設定する (0.0–1.0、内部でクランプ)。
/// Cast 中は Cast 端末の音量を変える。
pub async fn remote_volume(
    State(state): State<ApiState>,
    ExtractJson(body): ExtractJson<RemoteVolumeBody>,
) -> Result<StatusCode, ApiError> {
    let app = remote_app(&state)?;
    remote_coordinator(app)
        .set_volume(body.volume)
        .await
        .map_err(play_error)?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/remote/shuffle` のボディ。
#[derive(serde::Deserialize)]
pub struct RemoteShuffleBody {
    pub on: bool,
}

/// `POST /api/remote/shuffle` — シャッフルの ON/OFF を設定する。
pub async fn remote_shuffle(
    State(state): State<ApiState>,
    ExtractJson(body): ExtractJson<RemoteShuffleBody>,
) -> Result<StatusCode, ApiError> {
    let app = remote_app(&state)?;
    app.state::<std::sync::Mutex<crate::audio::AudioPlayer>>()
        .lock()
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .set_shuffle(body.on);
    crate::commands::playback::emit_queue_changed(app);
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/remote/repeat` のボディ。
#[derive(serde::Deserialize)]
pub struct RemoteRepeatBody {
    pub mode: String,
}

/// `POST /api/remote/repeat` — リピートモードを設定する ("off"|"all"|"one")。
pub async fn remote_repeat(
    State(state): State<ApiState>,
    ExtractJson(body): ExtractJson<RemoteRepeatBody>,
) -> Result<StatusCode, ApiError> {
    let app = remote_app(&state)?;
    let mode = match body.mode.as_str() {
        "off" => crate::audio::RepeatMode::Off,
        "all" => crate::audio::RepeatMode::All,
        "one" => crate::audio::RepeatMode::One,
        other => {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                format!("unknown repeat mode: {}", other),
            ))
        }
    };
    app.state::<std::sync::Mutex<crate::audio::AudioPlayer>>()
        .lock()
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .set_repeat(mode);
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `/api/remote/state` は従来のフィールドを保ったまま、再生先と接続状態を足す。
    #[test]
    fn remote_state_keeps_fields_and_adds_target() {
        let ps = crate::models::PlaybackState {
            is_playing: true,
            current_track_id: Some(7),
            position_ms: 1_500,
            duration_ms: 9_000,
            shuffle: false,
            repeat: crate::audio::RepeatMode::One,
            volume: 0.25,
        };
        let cast = crate::cast::CastStatus {
            target: crate::cast::PlaybackTarget::GoogleCast {
                device_id: "d1".into(),
                device_name: "TV".into(),
            },
            connection_state: crate::cast::CastConnectionState::Buffering,
            ..Default::default()
        };
        let v = remote_state_json(&ps, &cast);
        assert_eq!(v["isPlaying"], true);
        assert_eq!(v["currentTrackId"], 7);
        assert_eq!(v["positionMs"], 1_500);
        assert_eq!(v["durationMs"], 9_000);
        assert_eq!(v["volume"], 0.25);
        assert_eq!(v["shuffle"], false);
        assert_eq!(v["repeat"], "one");
        assert_eq!(
            v["playbackTarget"],
            json!({ "type": "googleCast", "deviceId": "d1", "deviceName": "TV" })
        );
        assert_eq!(v["connectionState"], "buffering");

        let local = remote_state_json(&ps, &crate::cast::CastStatus::default());
        assert_eq!(local["playbackTarget"], json!({ "type": "local" }));
        assert_eq!(local["connectionState"], "idle");
    }
}

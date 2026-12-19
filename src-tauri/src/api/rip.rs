//! CD 取り込みの API (#88): 画面の無いサーバーや、スマホなど別の端末から CD を取り込む。
//!
//! - `GET  /api/disc/drives`        CD ドライブの一覧。
//! - `GET  /api/disc?device=`        ディスクが入っているか + TOC / MusicBrainz disc id。
//! - `GET  /api/disc/lookup?device=` リリース候補 (disc id で照会、見つからなければ TOC で照会)。
//! - `POST /api/rip`                 取り込みを始める (202 + jobId)。走っていれば 409。
//! - `GET  /api/rip`                 今の (無ければ最後の) ジョブの状態。
//! - `POST /api/rip/cancel`          中止を要求する (202)。走っていなければ 409。
//!
//! 取り込みはデスクトップの取り込みダイアログ (`rip_cd` コマンド) と同じ `cd_ripper::rip_cd` を
//! 使い、同じガード ([`crate::rip_job::RipJobs`]、AppCtx が持つ) で同時に 1 件だけに絞る。
//! 進捗は従来どおり `rip-progress` イベントとして `ctx.events` へ流れる (`GET /api/events`)。
//!
//! 認証: GET は `auth_guard` の既定どおり (LAN のトークンなら読める)。`POST /api/rip` と
//! `POST /api/rip/cancel` はライブラリへファイルを書き込むので、LAN からは曲メタデータや
//! プレイリストの書き込みと同じ sync ロールの端末だけに許す (`is_sync_write`)。
//! 任意の出力先 (`outputDir`) はこの PC のパスに書き込むので、この PC 自身からだけ受け付ける。
//!
//! CD 取り込み本体 (`cd_ripper`) はデスクトップのビルドにしか無い。サーバー専用ビルド
//! (`--no-default-features`) ではディスクの読み取りと取り込みの開始は 501 を返す
//! (`GET /api/rip` は「待機中」を返す)。

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::json;

use super::error::ApiError;
use super::ApiState;
use crate::models::{EncodeFormat, ItemAction, ReleaseCandidate, RipRequest, RipTrackAction};
use crate::rip_job::{RipJobHandle, RipJobSource, RipJobStatus};

/// `POST /api/rip` の本文の上限 (リリース情報込みでも数十 KB)。
const RIP_BODY_LIMIT: usize = 1024 * 1024;
/// CD のトラック番号の上限 (Red Book)。
const MAX_TRACK: usize = 99;

/// `POST /api/rip` の本文。取り込みダイアログが `rip_cd` に渡す `RipRequest` と同じ形で、
/// 省略できる項目には既定値がある。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RipBody {
    /// ドライブ (`GET /api/disc/drives` の値)。省略時は先頭のドライブ (無ければ既定のドライブ)。
    #[serde(default)]
    pub device: Option<String>,
    /// `flac` (既定) / `mp3` / `alac` / `wav`。
    #[serde(default = "default_format")]
    pub format: EncodeFormat,
    /// 取り込むトラック番号 (1 始まり)。空ならリリースの全トラック。
    #[serde(default)]
    pub tracks: Vec<usize>,
    /// タグ付けに使うリリース (`GET /api/disc/lookup` の候補)。無ければ「Track NN」で命名。
    #[serde(default)]
    pub release: Option<ReleaseCandidate>,
    /// 取り込み済みの曲の扱い (`skip` / `replace` + `replaceTrackId`)。指定の無いトラックは取り込む。
    #[serde(default)]
    pub track_actions: Vec<RipTrackAction>,
    /// 出力先フォルダ。省略時はライブラリのルート配下へ整理して置く (ダイアログと同じ)。
    /// この PC 自身からのリクエストでだけ受け付ける。
    #[serde(default)]
    pub output_dir: Option<String>,
    /// ライブラリへ追加するか (既定 true)。`outputDir` を指定したときだけ効く
    /// (ライブラリのルートへ整理するときは常に追加する。ダイアログと同じ)。
    #[serde(default)]
    pub add_to_library: Option<bool>,
}

fn default_format() -> EncodeFormat {
    EncodeFormat::Flac
}

fn bad_request(msg: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, msg)
}

/// サーバー専用ビルドの 501。
#[cfg_attr(feature = "desktop", allow(dead_code))]
fn unavailable() -> ApiError {
    ApiError::new(
        StatusCode::NOT_IMPLEMENTED,
        "CD ripping is not available in this build (server-only build)",
    )
}

/// 409: 走っているジョブの状態を `job` に添える。
fn busy(status: &RipJobStatus) -> ApiError {
    let mut extra = serde_json::Map::new();
    extra.insert(
        "job".to_string(),
        serde_json::to_value(status).unwrap_or_default(),
    );
    ApiError::conflict("a rip is already running", extra)
}

/// 本文の検証 (ハードウェアに触らない部分)。`device` はまだ解決しない (空文字のまま返すことがある)。
/// `peer_is_local` はこの PC 自身からのリクエストか (`outputDir` を受け付けるか)。
pub(crate) fn validate_rip_body(
    body: RipBody,
    peer_is_local: bool,
) -> Result<RipRequest, ApiError> {
    let raw_device = body.device.unwrap_or_default();
    if raw_device.chars().count() > 256 || raw_device.chars().any(|c| c.is_control()) {
        return Err(bad_request("invalid device"));
    }
    let device = raw_device.trim().to_string();

    let mut seen = std::collections::HashSet::new();
    for &n in &body.tracks {
        if !(1..=MAX_TRACK).contains(&n) {
            return Err(bad_request(format!(
                "track number out of range: {n} (1..={MAX_TRACK})"
            )));
        }
        if !seen.insert(n) {
            return Err(bad_request(format!("duplicate track number: {n}")));
        }
    }

    if let Some(rel) = &body.release {
        if !(1..=MAX_TRACK).contains(&rel.track_count) || rel.tracks.len() > MAX_TRACK {
            return Err(bad_request("release.trackCount out of range"));
        }
        if rel
            .tracks
            .iter()
            .any(|t| !(1..=MAX_TRACK).contains(&t.position))
        {
            return Err(bad_request("release track position out of range"));
        }
    } else if body.tracks.is_empty() {
        return Err(bad_request("tracks is empty and no release is given"));
    }

    let mut seen_actions = std::collections::HashSet::new();
    for a in &body.track_actions {
        if !(1..=MAX_TRACK).contains(&a.position) {
            return Err(bad_request(format!(
                "trackActions position out of range: {}",
                a.position
            )));
        }
        if !seen_actions.insert(a.position) {
            return Err(bad_request(format!(
                "duplicate trackActions position: {}",
                a.position
            )));
        }
        if a.action == ItemAction::Replace && a.replace_track_id.is_none() {
            return Err(bad_request(format!(
                "trackActions position {}: replace needs replaceTrackId",
                a.position
            )));
        }
    }

    let output_dir = body
        .output_dir
        .map(|d| d.trim().to_string())
        .filter(|d| !d.is_empty());
    if let Some(dir) = &output_dir {
        if !peer_is_local {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "outputDir is only accepted from this machine",
            ));
        }
        if !std::path::Path::new(dir).is_absolute() {
            return Err(bad_request("outputDir must be an absolute path"));
        }
    }

    let add_to_library = if output_dir.is_some() {
        body.add_to_library.unwrap_or(true)
    } else {
        true
    };

    let req = RipRequest {
        device,
        output_dir,
        format: body.format,
        tracks: body.tracks,
        release: body.release,
        add_to_library,
        track_actions: body.track_actions,
    };
    match req.tracks_to_rip() {
        Ok(t) if !t.is_empty() => Ok(req),
        Ok(_) => Err(bad_request("nothing to rip (all tracks are skipped)")),
        Err(e) => Err(bad_request(e)),
    }
}

/// `device` (空なら未指定) を、見つかったドライブ・既定のドライブのどれかに解決する。
/// 一覧に無いデバイスは受け付けない (任意のパスを読み取り・cdparanoia へ渡さないため)。
pub(crate) fn resolve_device(
    device: &str,
    drives: &[String],
    default: &str,
) -> Result<String, ApiError> {
    if device.is_empty() {
        return drives
            .first()
            .cloned()
            .or_else(|| (!default.is_empty()).then(|| default.to_string()))
            .ok_or_else(|| bad_request("no CD drive found"));
    }
    if drives.iter().any(|d| d == device) || device == default {
        Ok(device.to_string())
    } else {
        Err(bad_request(format!("unknown CD drive: {device}")))
    }
}

/// 取り込みを始める準備: デバイスを解決し、出力先を確かめ、ガードを取る。
/// ハードウェアに触らないので、テストからドライブ一覧を差し替えて呼べる。
pub(crate) fn begin_rip(
    state: &ApiState,
    mut req: RipRequest,
    drives: &[String],
    default_device: &str,
) -> Result<(RipRequest, RipJobHandle), ApiError> {
    req.device = resolve_device(&req.device, drives, default_device)?;
    if req.output_dir.is_none() {
        let db = state.db()?;
        if db.organize_root().is_none() {
            return Err(bad_request(
                "library root is not configured; set it in Settings or pass outputDir",
            ));
        }
    }
    let job = state
        .ctx
        .rip_jobs
        .try_begin(RipJobSource::Api, &req, state.ctx.events.clone())
        .map_err(|s| busy(&s))?;
    Ok((req, job))
}

/// `GET /api/disc` / `GET /api/disc/lookup` のクエリ。
#[derive(Debug, Deserialize, Default)]
pub(crate) struct DeviceQuery {
    #[serde(default)]
    device: Option<String>,
}

/// `GET /api/disc/drives` — `{ drives: string[], default: string }`。
pub(crate) async fn list_drives(State(_state): State<ApiState>) -> Result<Response, ApiError> {
    #[cfg(feature = "desktop")]
    {
        let drives = super::run_blocking(|| Ok(crate::cd_ripper::list_cd_drives())).await?;
        Ok(Json(json!({
            "drives": drives,
            "default": crate::cd_ripper::default_device(),
        }))
        .into_response())
    }
    #[cfg(not(feature = "desktop"))]
    {
        Err(unavailable())
    }
}

/// ドライブ一覧を引いて `device` を解決する (デスクトップのビルドだけ)。
#[cfg(feature = "desktop")]
async fn resolve_device_blocking(device: Option<String>) -> Result<String, ApiError> {
    let device = device.unwrap_or_default().trim().to_string();
    super::run_blocking(move || {
        let drives = crate::cd_ripper::list_cd_drives();
        resolve_device(&device, &drives, &crate::cd_ripper::default_device())
    })
    .await
}

/// `GET /api/disc?device=` — `{ device, present, toc, error }`。
/// `present` はディスクが入っているか。入っていれば `toc` (トラック数・各オフセット・
/// MusicBrainz disc id など) を返す。読み取れなければ `toc: null` で `error` に理由。
pub(crate) async fn get_disc(
    State(_state): State<ApiState>,
    axum::extract::Query(q): axum::extract::Query<DeviceQuery>,
) -> Result<Response, ApiError> {
    #[cfg(feature = "desktop")]
    {
        let device = resolve_device_blocking(q.device).await?;
        let dev = device.clone();
        let (present, toc) = super::run_blocking(move || {
            if !crate::cd_ripper::disc_present(&dev) {
                return Ok((false, None));
            }
            Ok((true, Some(crate::cd_ripper::detect_disc(&dev))))
        })
        .await?;
        let (toc, error) = match toc {
            Some(Ok(t)) => (Some(t), None),
            Some(Err(e)) => (None, Some(e)),
            None => (None, None),
        };
        Ok(Json(json!({
            "device": device,
            "present": present,
            "toc": toc,
            "error": error,
        }))
        .into_response())
    }
    #[cfg(not(feature = "desktop"))]
    {
        let _ = q;
        Err(unavailable())
    }
}

/// `GET /api/disc/lookup?device=` — `{ device, toc, source, candidates }`。
/// TOC を読み、MusicBrainz を disc id で照会する。何も見つからなければ (または disc id が無ければ)
/// TOC で照会する。`source` は候補を返した照会 (`discId` / `toc`)、どちらも空なら `null`。
/// ディスクが読めなければ 404、MusicBrainz に届かなければ 502。
pub(crate) async fn lookup_disc(
    State(_state): State<ApiState>,
    axum::extract::Query(q): axum::extract::Query<DeviceQuery>,
) -> Result<Response, ApiError> {
    #[cfg(feature = "desktop")]
    {
        use crate::metadata::musicbrainz;
        let device = resolve_device_blocking(q.device).await?;
        let dev = device.clone();
        let toc = super::run_blocking(move || {
            crate::cd_ripper::detect_disc(&dev).map_err(ApiError::not_found)
        })
        .await?;

        let mut source: Option<&str> = None;
        let mut candidates: Vec<ReleaseCandidate> = Vec::new();
        let mut errors: Vec<String> = Vec::new();
        if let Some(id) = toc.musicbrainz_id.as_deref().filter(|s| !s.is_empty()) {
            match musicbrainz::lookup_by_disc_id(id).await {
                Ok(c) if !c.is_empty() => {
                    source = Some("discId");
                    candidates = c;
                }
                Ok(_) => {}
                Err(e) => errors.push(e),
            }
        }
        if candidates.is_empty() && !toc.offsets.is_empty() {
            match musicbrainz::lookup_by_toc(
                toc.first_track,
                toc.track_count,
                toc.total_sectors,
                &toc.offsets,
            )
            .await
            {
                Ok(c) if !c.is_empty() => {
                    source = Some("toc");
                    candidates = c;
                }
                Ok(_) => {}
                Err(e) => errors.push(e),
            }
        }
        if candidates.is_empty() && !errors.is_empty() {
            return Err(ApiError::new(StatusCode::BAD_GATEWAY, errors.join("; ")));
        }
        Ok(Json(json!({
            "device": device,
            "toc": toc,
            "source": source,
            "candidates": candidates,
        }))
        .into_response())
    }
    #[cfg(not(feature = "desktop"))]
    {
        let _ = q;
        Err(unavailable())
    }
}

/// `POST /api/rip` — 取り込みを始める。202 `{ jobId, job }` (`job` は `GET /api/rip` と同じ形)。
/// 本文の誤りは 400、別の取り込み (デスクトップから始めたものも) が走っていれば 409 `{ error, job }`。
pub(crate) async fn start_rip(
    State(state): State<ApiState>,
    req: axum::extract::Request,
) -> Result<Response, ApiError> {
    // `outputDir` を受け付けるのは、接続元も Host / Origin もこの PC 自身のときだけ
    // (ループバック専用パスと同じ判定。DNS リバインディング対策)。
    let peer_is_local = req
        .extensions()
        .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
        .is_none_or(|ci| ci.0.ip().is_loopback())
        && super::is_same_machine_request(&req);
    let bytes = axum::body::to_bytes(req.into_body(), RIP_BODY_LIMIT)
        .await
        .map_err(|e| ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, e.to_string()))?;
    let body: RipBody = serde_json::from_slice(&bytes)
        .map_err(|e| bad_request(format!("invalid JSON body: {e}")))?;
    let rip_req = validate_rip_body(body, peer_is_local)?;
    // ドライブを触る前に、走っているジョブがあれば断る。
    let current = state.ctx.rip_jobs.status();
    if current.is_running() {
        return Err(busy(&current));
    }

    #[cfg(feature = "desktop")]
    {
        let (drives, default) = super::run_blocking(|| {
            Ok((
                crate::cd_ripper::list_cd_drives(),
                crate::cd_ripper::default_device(),
            ))
        })
        .await?;
        let (rip_req, job) = begin_rip(&state, rip_req, &drives, &default)?;
        let job_id = job.job_id().to_string();
        spawn_rip(state.clone(), rip_req, job);
        Ok((
            StatusCode::ACCEPTED,
            Json(json!({ "jobId": job_id, "job": state.ctx.rip_jobs.status() })),
        )
            .into_response())
    }
    #[cfg(not(feature = "desktop"))]
    {
        let _ = rip_req;
        Err(unavailable())
    }
}

/// 取り込みをバックグラウンドで走らせ、終わったらジョブを閉じる。
#[cfg(feature = "desktop")]
fn spawn_rip(state: ApiState, req: RipRequest, job: RipJobHandle) {
    tokio::spawn(async move {
        // Windows はエンコードに ffmpeg が要る。デスクトップでは従来どおり (無ければ) 自動取得し、
        // デスクトップのサービスが無い構成 (ヘッドレス) ではあるものだけを使う (変換して置き換えと同じ)。
        #[cfg(target_os = "windows")]
        let ffmpeg = {
            let found = if state.desktop.is_some() {
                crate::ffmpeg::ensure_ctx(&state.ctx).await
            } else {
                crate::ffmpeg::resolve_ctx(&state.ctx)
                    .map(|(p, _)| p)
                    .ok_or_else(|| "ffmpeg is not available".to_string())
            };
            match found {
                Ok(p) => Some(p),
                Err(e) => {
                    job.finish(&Err(format!("ffmpeg を準備できませんでした: {}", e)));
                    return;
                }
            }
        };
        #[cfg(not(target_os = "windows"))]
        let ffmpeg: Option<std::path::PathBuf> = None;

        let st = state.clone();
        let changed = tokio::task::spawn_blocking(move || {
            let events = st.ctx.events.clone();
            let result = st
                .db()
                .map_err(|e| e.1)
                .and_then(|db| crate::cd_ripper::rip_cd(&events, &db, req, ffmpeg, &job));
            if let Err(e) = &result {
                crate::elog!("rip (api): {}", e);
            }
            job.finish(&result);
            let s = st.ctx.rip_jobs.status();
            s.added_tracks + s.replaced_tracks > 0
        })
        .await
        .unwrap_or(false);
        // 画面の無いサーバーでは誰も読み直さないので、SSE の購読者へ「ライブラリが変わった」を送る。
        if changed {
            state.notify_library_changed(None);
        }
    });
}

/// `GET /api/rip` — 今の (無ければ最後の) ジョブの状態。起動後まだ取り込んでいなければ
/// `state: "idle"`。
pub(crate) async fn get_rip(State(state): State<ApiState>) -> Json<RipJobStatus> {
    Json(state.ctx.rip_jobs.status())
}

/// `POST /api/rip/cancel` — 走っているジョブに中止を要求する。202 で今の状態 (`cancelRequested: true`)。
/// 実際に止まるのは次のトラックの前 (Unix は読み取り中の cdparanoia も止める。Windows は
/// 読み取り中のトラックを読み終えたところ)。止まると `state` が `cancelled` になる。
/// 中止までに取り込み終えたトラックはライブラリに残る。走っていなければ 409。
pub(crate) async fn cancel_rip(State(state): State<ApiState>) -> Result<Response, ApiError> {
    match state.ctx.rip_jobs.cancel() {
        Ok(s) => Ok((StatusCode::ACCEPTED, Json(s)).into_response()),
        Err(s) => {
            let mut extra = serde_json::Map::new();
            extra.insert(
                "job".to_string(),
                serde_json::to_value(&*s).unwrap_or_default(),
            );
            Err(ApiError::conflict("no rip is running", extra))
        }
    }
}

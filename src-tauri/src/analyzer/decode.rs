//! 音声ファイルを解析用のモノラル f32 PCM にデコードする (symphonia)。
//!
//! rodio と同じ symphonia を共有するので追加の native 依存は無い。
//! どのサンプル形式でも `SampleBuffer<f32>` 経由で f32 に統一し、
//! 全チャンネルを平均してモノ化する。

use std::fs::File;
use std::path::Path;

use symphonia::core::audio::{AudioBufferRef, SampleBuffer};
use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

/// ファイルをモノラル f32 にデコードして `(samples, sample_rate)` を返す。
pub fn decode_mono(path: &str) -> Result<(Vec<f32>, u32), String> {
    let file = File::open(Path::new(path)).map_err(|e| format!("open failed: {e}"))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());

    let mut hint = Hint::new();
    if let Some(ext) = Path::new(path).extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }

    let probed = symphonia::default::get_probe()
        .format(
            &hint,
            mss,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .map_err(|e| format!("probe failed: {e}"))?;
    let mut format = probed.format;

    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .ok_or("no decodable audio track")?;
    let track_id = track.id;
    let sample_rate = track
        .codec_params
        .sample_rate
        .ok_or("unknown sample rate")?;

    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|e| format!("decoder init failed: {e}"))?;

    // フレーム数が分かる形式 (WAV/FLAC/AIFF など) は出力を先に確保して、伸長時の再確保と
    // コピーを避ける。推定値 (MP3 等) が外れても push で伸びるだけ。
    let mut samples: Vec<f32> = Vec::with_capacity(capacity_hint(
        track.codec_params.n_frames,
        sample_rate,
    ));
    // パケットごとに作り直さず使い回す f32 変換バッファ (容量が足りないときだけ作り直す)。
    let mut conv: Option<SampleBuffer<f32>> = None;

    loop {
        let packet = match format.next_packet() {
            Ok(p) => p,
            // 通常の終端 (EOF) と reset 要求はループ終了とみなす。
            Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(SymError::ResetRequired) => break,
            Err(e) => return Err(format!("read packet failed: {e}")),
        };
        if packet.track_id() != track_id {
            continue;
        }
        match decoder.decode(&packet) {
            Ok(decoded) => append_mono(decoded, &mut conv, &mut samples),
            // 壊れたパケットは飛ばして続行。
            Err(SymError::DecodeError(_)) => continue,
            Err(SymError::IoError(_)) => break,
            Err(e) => return Err(format!("decode failed: {e}")),
        }
    }

    if samples.is_empty() {
        return Err("decoded zero samples".to_string());
    }
    Ok((samples, sample_rate))
}

/// 事前確保の上限 (秒)。壊れたヘッダの巨大な `n_frames` で過大確保しないための保険。
const MAX_PREALLOC_SECS: u64 = 4 * 60 * 60;

/// コンテナが申告するフレーム数から出力バッファの初期容量を決める。
fn capacity_hint(n_frames: Option<u64>, sample_rate: u32) -> usize {
    let cap = MAX_PREALLOC_SECS * sample_rate as u64;
    n_frames.map(|n| n.min(cap) as usize).unwrap_or(0)
}

/// デコード済みバッファをチャンネル平均でモノ化して push する。
///
/// `conv` は f32 インターリーブ変換用のバッファで、パケット間で使い回す
/// (旧実装はパケットごとに `SampleBuffer::new` していた)。変換・平均の計算は旧実装と同じ。
fn append_mono(
    decoded: AudioBufferRef,
    conv: &mut Option<SampleBuffer<f32>>,
    out: &mut Vec<f32>,
) {
    let spec = *decoded.spec();
    let channels = spec.channels.count().max(1);
    let duration = decoded.capacity() as u64;

    let needed = duration as usize * spec.channels.count();
    if conv.as_ref().map_or(true, |b| b.capacity() < needed) {
        *conv = Some(SampleBuffer::<f32>::new(duration, spec));
    }
    let Some(buf) = conv.as_mut() else { return };
    buf.copy_interleaved_ref(decoded);

    for frame in buf.samples().chunks(channels) {
        let sum: f32 = frame.iter().copied().sum();
        out.push(sum / channels as f32);
    }
}

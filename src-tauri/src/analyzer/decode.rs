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
    let file_bytes = file.metadata().ok().map(|m| m.len());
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
        file_bytes,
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

/// 事前確保の上限 (秒)。これより長い曲は push で伸びるだけ。
const MAX_PREALLOC_SECS: u64 = 30 * 60;

/// ファイル 1 バイトあたりに見込むモノ出力フレーム数の上限。
/// PCM は 1 フレーム 1 バイト以上 (8bit モノ) なので 1 で足りる。圧縮形式は 1 バイトあたり
/// 数フレーム (192kbps の MP3 44.1kHz で約 1.8) なので 4 倍で見る。超える低ビットレートの曲は
/// push で伸びるだけ。
const MAX_FRAMES_PER_FILE_BYTE: u64 = 4;

/// コンテナが申告するフレーム数から出力バッファの初期容量を決める。
///
/// `n_frames` はヘッダの自己申告で信用しきれない (パイプで書かれた WAV はデータ長が
/// 0xFFFFFFFF になり、そのまま使うと数 GB を確保して、確保失敗でプロセスが落ちうる)。
/// ファイルサイズからの見積もりと [`MAX_PREALLOC_SECS`] でも頭打ちにする。
/// 容量だけの話で、デコード結果には影響しない (足りなければ push で伸びる)。
fn capacity_hint(n_frames: Option<u64>, sample_rate: u32, file_bytes: Option<u64>) -> usize {
    let Some(n) = n_frames else { return 0 };
    let by_time = MAX_PREALLOC_SECS * sample_rate as u64;
    let by_size = file_bytes
        .map(|b| b.saturating_mul(MAX_FRAMES_PER_FILE_BYTE))
        .unwrap_or(by_time);
    n.min(by_time).min(by_size) as usize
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capacity_hint_is_bounded() {
        let rate = 44_100;
        // 正常な 3 分の WAV (16bit ステレオ) はそのまま。
        let frames = 180 * rate as u64;
        assert_eq!(
            capacity_hint(Some(frames), rate, Some(frames * 4 + 44)),
            frames as usize
        );
        // 不明なら確保しない。
        assert_eq!(capacity_hint(None, rate, Some(1 << 30)), 0);
        // パイプ書きの WAV (データ長 0xFFFFFFFF → 巨大な n_frames) でも、小さいファイルなら
        // ファイルサイズで頭打ち。
        let bogus = 0xFFFF_FFFFu64 / 4;
        assert_eq!(capacity_hint(Some(bogus), rate, Some(1_000_000)), 4_000_000);
        // u64::MAX のような値でも 30 分ぶんを超えない。
        assert_eq!(
            capacity_hint(Some(u64::MAX), rate, Some(u64::MAX)),
            (MAX_PREALLOC_SECS * rate as u64) as usize
        );
        // ファイルサイズ不明でも 30 分ぶんで頭打ち。
        assert_eq!(
            capacity_hint(Some(u64::MAX), rate, None),
            (MAX_PREALLOC_SECS * rate as u64) as usize
        );
    }
}

//! 変更前 (#298 以前) の解析パイプラインをそのまま残したテスト専用コピー。
//!
//! ゴールデンテスト ([`super::golden_tests`]) で新実装と結果を突き合わせるためだけに使う。
//! ここは「旧実装の写し」なので編集しないこと (旧実装の挙動を固定するのが目的)。

use std::fs::File;
use std::path::Path;

use rustfft::{num_complex::Complex, FftPlanner};
use symphonia::core::audio::{AudioBufferRef, SampleBuffer};
use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

use super::features::{
    build_vector, compute_energy, compute_peaks, estimate_bpm, estimate_key, loudness, rms,
    Features, ANALYSIS_RATE, FFT_SIZE, HOP, PEAK_BARS,
};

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

    let mut samples: Vec<f32> = Vec::new();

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
            Ok(decoded) => append_mono(decoded, &mut samples),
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

/// デコード済みバッファをチャンネル平均でモノ化して push する。
fn append_mono(decoded: AudioBufferRef, out: &mut Vec<f32>) {
    let spec = *decoded.spec();
    let channels = spec.channels.count().max(1);
    let duration = decoded.capacity() as u64;

    let mut buf = SampleBuffer::<f32>::new(duration, spec);
    buf.copy_interleaved_ref(decoded);

    for frame in buf.samples().chunks(channels) {
        let sum: f32 = frame.iter().copied().sum();
        out.push(sum / channels as f32);
    }
}

/// ネイティブレートのモノラルサンプルから全特徴量を抽出する。
pub fn extract(native_mono: &[f32], native_rate: u32) -> Features {
    // ラウドネスはネイティブレートのまま計測する (R128 はレート依存)。
    let (lufs, replaygain) = loudness(native_mono, native_rate);
    // 波形オーバービューはフル解像度の max-abs 包絡から作る。
    let peaks = compute_peaks(native_mono, PEAK_BARS);

    // スペクトル系は解析レートへ落としてから。
    let mono = downsample(native_mono, native_rate, ANALYSIS_RATE);

    if mono.len() < FFT_SIZE * 2 {
        return Features {
            bpm: None,
            key_camelot: None,
            key_name: None,
            energy: None,
            loudness_lufs: lufs,
            replaygain_db: replaygain,
            vector: Vec::new(),
            peaks,
        };
    }

    let frames = stft_magnitudes(&mono);
    let onset = onset_envelope(&frames);
    let bpm = estimate_bpm(&onset, ANALYSIS_RATE);

    let chroma = chromagram(&frames, ANALYSIS_RATE);
    let (camelot, key_name, _strength) = estimate_key(&chroma);

    let centroid = spectral_centroid(&frames, ANALYSIS_RATE);
    let onset_rate = if onset.is_empty() {
        0.0
    } else {
        onset.iter().filter(|&&x| x > 0.0).count() as f64 / onset.len() as f64
    };
    let energy = compute_energy(rms(&mono), centroid, onset_rate);

    let vector = build_vector(bpm, energy, &chroma, centroid, lufs, onset_rate);

    Features {
        bpm,
        key_camelot: camelot,
        key_name,
        energy: Some(energy),
        loudness_lufs: lufs,
        replaygain_db: replaygain,
        vector,
        peaks,
    }
}

/// ボックス平均による簡易ダウンサンプル (アンチエイリアス兼用)。`to >= from` なら無加工。
fn downsample(input: &[f32], from: u32, to: u32) -> Vec<f32> {
    if input.is_empty() || to >= from {
        return input.to_vec();
    }
    let ratio = from as f64 / to as f64;
    let out_len = (input.len() as f64 / ratio).floor() as usize;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let start = (i as f64 * ratio) as usize;
        let end = (((i + 1) as f64) * ratio) as usize;
        let end = end.min(input.len()).max(start + 1);
        let slice = &input[start..end];
        out.push(slice.iter().copied().sum::<f32>() / slice.len() as f32);
    }
    out
}

fn hann(n: usize) -> Vec<f32> {
    if n <= 1 {
        return vec![1.0; n];
    }
    (0..n)
        .map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / (n as f32 - 1.0)).cos())
        .collect()
}

/// STFT の各フレームの振幅スペクトル (片側、FFT_SIZE/2+1 ビン)。
fn stft_magnitudes(mono: &[f32]) -> Vec<Vec<f32>> {
    let mut planner = FftPlanner::<f32>::new();
    let fft = planner.plan_fft_forward(FFT_SIZE);
    let window = hann(FFT_SIZE);
    let bins = FFT_SIZE / 2 + 1;

    let mut frames = Vec::new();
    let mut buf = vec![Complex::new(0.0f32, 0.0); FFT_SIZE];
    let mut i = 0;
    while i + FFT_SIZE <= mono.len() {
        for j in 0..FFT_SIZE {
            buf[j] = Complex::new(mono[i + j] * window[j], 0.0);
        }
        fft.process(&mut buf);
        frames.push(buf[..bins].iter().map(|c| c.norm()).collect());
        i += HOP;
    }
    frames
}

/// スペクトルフラックス (正の差分の総和) によるオンセット包絡。平均を引いて整流する。
fn onset_envelope(frames: &[Vec<f32>]) -> Vec<f32> {
    if frames.len() < 2 {
        return Vec::new();
    }
    let mut env = Vec::with_capacity(frames.len());
    env.push(0.0);
    for k in 1..frames.len() {
        let mut flux = 0.0f32;
        let (cur, prev) = (&frames[k], &frames[k - 1]);
        for b in 0..cur.len().min(prev.len()) {
            let d = cur[b] - prev[b];
            if d > 0.0 {
                flux += d;
            }
        }
        env.push(flux);
    }
    let mean = env.iter().sum::<f32>() / env.len() as f32;
    for v in env.iter_mut() {
        *v = (*v - mean).max(0.0);
    }
    env
}

/// 全フレームを集計した 12 音クロマ (合計 1 に正規化)。
fn chromagram(frames: &[Vec<f32>], rate: u32) -> [f64; 12] {
    let mut chroma = [0.0f64; 12];
    let bins = frames.first().map(|f| f.len()).unwrap_or(0);

    // ビン → ピッチクラス を事前計算 (A0=27.5Hz 〜 5kHz の楽音域に限定)。
    let mut pc_of_bin = vec![None; bins];
    for (b, slot) in pc_of_bin.iter_mut().enumerate().skip(1) {
        let f = b as f64 * rate as f64 / FFT_SIZE as f64;
        if !(27.5..=5000.0).contains(&f) {
            continue;
        }
        let midi = 69.0 + 12.0 * (f / 440.0).log2();
        *slot = Some((midi.round() as i64).rem_euclid(12) as usize);
    }

    for frame in frames {
        for (b, &m) in frame.iter().enumerate() {
            if let Some(Some(pc)) = pc_of_bin.get(b) {
                chroma[*pc] += m as f64;
            }
        }
    }

    let sum: f64 = chroma.iter().sum();
    if sum > 0.0 {
        for c in chroma.iter_mut() {
            *c /= sum;
        }
    }
    chroma
}

fn spectral_centroid(frames: &[Vec<f32>], rate: u32) -> f64 {
    if frames.is_empty() {
        return 0.0;
    }
    let mut total = 0.0f64;
    let mut count = 0usize;
    for frame in frames {
        let mut num = 0.0f64;
        let mut den = 0.0f64;
        for (b, &m) in frame.iter().enumerate() {
            let f = b as f64 * rate as f64 / FFT_SIZE as f64;
            num += f * m as f64;
            den += m as f64;
        }
        if den > 0.0 {
            total += num / den;
            count += 1;
        }
    }
    if count == 0 {
        0.0
    } else {
        total / count as f64
    }
}

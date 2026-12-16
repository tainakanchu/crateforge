//! 旧実装 ([`super::legacy`]) と新実装の解析結果がビット単位で一致することを確かめる
//! ゴールデンテスト (#298)。
//!
//! 生成した音声 (キック + 和音 + ノイズ、レート・チャンネル数・サンプル形式を変える) を
//! 一時ディレクトリへ WAV で書き、`decode → extract` を旧/新の両方で通して比べる。
//! `ffmpeg` があれば MP3 / FLAC / AAC / Vorbis にも変換して同じ比較をする (無ければ飛ばす)。
//!
//! 重いもの (長尺・計測) は `#[ignore]`。計測は次で個別に走らせる (プロセスごとの最大 RSS を見るため):
//!
//! ```text
//! CF_BENCH_MODE=legacy CF_BENCH_MINUTES=60 cargo test --lib bench_long_mix_peak_memory -- --ignored --nocapture
//! CF_BENCH_MODE=new    CF_BENCH_MINUTES=60 cargo test --lib bench_long_mix_peak_memory -- --ignored --nocapture
//! cargo test --lib bench_batch_throughput -- --ignored --nocapture
//! ```

use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use super::features::{self, Features};
use super::{decode, legacy, parallel};

#[derive(Clone, Copy, Debug)]
enum Fmt {
    I16,
    I24,
    F32,
}

impl Fmt {
    fn bytes(self) -> u16 {
        match self {
            Fmt::I16 => 2,
            Fmt::I24 => 3,
            Fmt::F32 => 4,
        }
    }
}

/// 決定的な擬似乱数 (xorshift)。
struct Rng(u64);
impl Rng {
    fn next_f32(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 40) as f32 / (1u64 << 24) as f32) * 2.0 - 1.0
    }
}

/// 音楽っぽい合成信号の 1 サンプル (チャンネル `ch`)。`bpm` のキック、ルート音 `root_hz` の
/// 長三和音 (8 小節ごとに 4 度上へ転回)、ハイハット代わりのノイズを混ぜる。
fn synth_sample(t: f64, ch: usize, bpm: f64, root_hz: f64, rng: &mut Rng) -> f32 {
    use std::f64::consts::PI;
    let beat = 60.0 / bpm;
    let phase = (t % beat) / beat;
    let kick_env = (-phase * 30.0).exp();
    let kick = (2.0 * PI * (50.0 + 80.0 * kick_env) * (t % beat)).sin() * kick_env;
    let bar = (t / (beat * 4.0 * 8.0)).floor() as i64;
    let root = root_hz * if bar % 2 == 0 { 1.0 } else { 4.0f64 / 3.0 };
    let chord: f64 = [1.0, 1.259_921, 1.498_307]
        .iter()
        .map(|r| (2.0 * PI * root * r * t).sin())
        .sum::<f64>()
        / 3.0;
    let off = ((t + beat / 2.0) % beat) / beat;
    let hat = rng.next_f32() as f64 * (-off * 60.0).exp() * 0.3;
    let pan = if ch % 2 == 0 { 1.0 } else { 0.8 };
    (0.5 * kick + 0.3 * chord * pan + hat) as f32 * 0.9
}

/// 合成信号を WAV に書く (メモリに全体を載せずに流す)。
fn write_wav(path: &Path, rate: u32, channels: u16, fmt: Fmt, secs: f64, bpm: f64, root: f64) {
    let frames = (rate as f64 * secs) as u64;
    let block = channels as u32 * fmt.bytes() as u32;
    let data_len = frames * block as u64;
    let mut w = BufWriter::with_capacity(1 << 20, std::fs::File::create(path).unwrap());
    let tag: u16 = if matches!(fmt, Fmt::F32) { 3 } else { 1 };
    w.write_all(b"RIFF").unwrap();
    w.write_all(&((36 + data_len) as u32).to_le_bytes())
        .unwrap();
    w.write_all(b"WAVEfmt ").unwrap();
    w.write_all(&16u32.to_le_bytes()).unwrap();
    w.write_all(&tag.to_le_bytes()).unwrap();
    w.write_all(&channels.to_le_bytes()).unwrap();
    w.write_all(&rate.to_le_bytes()).unwrap();
    w.write_all(&(rate * block).to_le_bytes()).unwrap();
    w.write_all(&(block as u16).to_le_bytes()).unwrap();
    w.write_all(&(fmt.bytes() * 8).to_le_bytes()).unwrap();
    w.write_all(b"data").unwrap();
    w.write_all(&(data_len as u32).to_le_bytes()).unwrap();
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15 ^ rate as u64);
    for i in 0..frames {
        let t = i as f64 / rate as f64;
        for ch in 0..channels as usize {
            let s = synth_sample(t, ch, bpm, root, &mut rng).clamp(-1.0, 1.0);
            match fmt {
                Fmt::I16 => w.write_all(&((s * 32767.0) as i16).to_le_bytes()).unwrap(),
                Fmt::I24 => {
                    let v = (s * 8_388_607.0) as i32;
                    w.write_all(&v.to_le_bytes()[..3]).unwrap();
                }
                Fmt::F32 => w.write_all(&s.to_le_bytes()).unwrap(),
            }
        }
    }
    w.flush().unwrap();
}

/// `ffmpeg` で `src` を `ext` 形式へ変換する。ffmpeg が無い/失敗したら `None`。
fn ffmpeg_encode(src: &Path, ext: &str) -> Option<PathBuf> {
    let dst = src.with_extension(ext);
    let codec: &[&str] = match ext {
        "mp3" => &["-c:a", "libmp3lame", "-b:a", "192k"],
        "flac" => &["-c:a", "flac"],
        "m4a" => &["-c:a", "aac", "-b:a", "192k"],
        "ogg" => &["-c:a", "libvorbis", "-q:a", "5"],
        _ => return None,
    };
    let out = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-i"])
        .arg(src)
        .args(codec)
        .arg(&dst)
        .output()
        .ok()?;
    out.status.success().then_some(dst)
}

fn bits32(v: &[f32]) -> Vec<u32> {
    v.iter().map(|x| x.to_bits()).collect()
}
fn bits64(v: &[f64]) -> Vec<u64> {
    v.iter().map(|x| x.to_bits()).collect()
}
fn obits(v: Option<f64>) -> Option<u64> {
    v.map(f64::to_bits)
}

/// 旧/新の特徴量が完全一致することを確かめる (浮動小数はビット比較)。
fn assert_same_features(label: &str, old: &Features, new: &Features) {
    assert_eq!(
        obits(old.bpm),
        obits(new.bpm),
        "{label}: bpm {:?} vs {:?}",
        old.bpm,
        new.bpm
    );
    assert_eq!(old.key_camelot, new.key_camelot, "{label}: key_camelot");
    assert_eq!(old.key_name, new.key_name, "{label}: key_name");
    assert_eq!(obits(old.energy), obits(new.energy), "{label}: energy");
    assert_eq!(
        obits(old.loudness_lufs),
        obits(new.loudness_lufs),
        "{label}: lufs"
    );
    assert_eq!(
        obits(old.replaygain_db),
        obits(new.replaygain_db),
        "{label}: replaygain"
    );
    assert_eq!(bits64(&old.vector), bits64(&new.vector), "{label}: vector");
    assert_eq!(bits32(&old.peaks), bits32(&new.peaks), "{label}: peaks");
}

/// 1 ファイルを旧/新の両パイプラインで解析し、デコード結果と特徴量の一致を確かめる。
fn check_file(label: &str, path: &Path) -> Features {
    let p = path.to_str().unwrap();
    let (old_pcm, old_rate) = legacy::decode_mono(p).expect("legacy decode");
    let (new_pcm, new_rate) = decode::decode_mono(p).expect("new decode");
    assert_eq!(old_rate, new_rate, "{label}: rate");
    assert_eq!(old_pcm.len(), new_pcm.len(), "{label}: decoded length");
    assert!(
        old_pcm
            .iter()
            .zip(&new_pcm)
            .all(|(a, b)| a.to_bits() == b.to_bits()),
        "{label}: decoded PCM differs"
    );
    let old = legacy::extract(&old_pcm, old_rate);
    drop(old_pcm);
    let new = features::extract(new_pcm, new_rate);
    assert_same_features(label, &old, &new);
    new
}

/// WAV (レート × チャンネル × 形式 × 長さ) で旧/新が一致する。
#[test]
fn golden_wav_matrix_matches_legacy() {
    let dir = tempfile::tempdir().unwrap();
    let cases: &[(u32, u16, Fmt, f64, f64, f64)] = &[
        // (rate, channels, fmt, secs, bpm, root_hz)
        (44_100, 2, Fmt::I16, 20.0, 124.0, 220.0),
        (48_000, 2, Fmt::I24, 15.0, 128.0, 261.63),
        (44_100, 1, Fmt::F32, 12.0, 97.0, 196.0),
        (96_000, 2, Fmt::I16, 6.0, 140.0, 293.66),
        (22_050, 1, Fmt::I16, 10.0, 174.0, 246.94),
        (16_000, 1, Fmt::I16, 8.0, 85.0, 174.61),
        (8_000, 2, Fmt::I16, 8.0, 110.0, 207.65),
        (32_000, 6, Fmt::I16, 5.0, 120.0, 233.08),
        // 解析レートで FFT_SIZE*2 未満 → スペクトル系は None の経路。
        (44_100, 2, Fmt::I16, 0.15, 120.0, 220.0),
    ];
    for &(rate, ch, fmt, secs, bpm, root) in cases {
        let label = format!("{rate}Hz/{ch}ch/{fmt:?}/{secs}s");
        let path = dir
            .path()
            .join(format!("g_{rate}_{ch}_{:?}_{secs}.wav", fmt));
        write_wav(&path, rate, ch, fmt, secs, bpm, root);
        let f = check_file(&label, &path);
        if secs >= 5.0 {
            assert!(
                f.bpm.is_some() && f.key_camelot.is_some(),
                "{label}: {:?}",
                f.bpm
            );
        }
    }
}

/// `ffmpeg` が PATH にあって起動できるか。
fn ffmpeg_available() -> bool {
    std::process::Command::new("ffmpeg")
        .arg("-version")
        .output()
        .is_ok_and(|o| o.status.success())
}

/// 圧縮形式 (パケット長がまちまちで変換バッファの使い回しが効く経路) でも一致する。
/// ffmpeg があれば合成信号を変換して比べ、無ければその旨を出して飛ばす
/// (コミット済みの小さなファイルは [`golden_committed_fixtures_match_legacy`] が常に見る)。
#[test]
fn golden_compressed_formats_match_legacy() {
    if !ffmpeg_available() {
        eprintln!("golden: ffmpeg が無いので変換して比べるテストは飛ばす (testdata の固定ファイルは別テストで確認)");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let wav = dir.path().join("src.wav");
    write_wav(&wav, 44_100, 2, Fmt::I16, 20.0, 126.0, 220.0);
    let mut checked = 0;
    for ext in ["mp3", "flac", "m4a", "ogg"] {
        match ffmpeg_encode(&wav, ext) {
            Some(p) => {
                check_file(ext, &p);
                checked += 1;
            }
            None => eprintln!("golden: ffmpeg で {ext} を作れないので飛ばす"),
        }
    }
    eprintln!("golden: compressed formats checked = {checked}");
    assert!(checked >= 1, "ffmpeg はあるのに 1 形式も変換できなかった");
}

/// コミット済みの小さな圧縮ファイル (`testdata/tone.*`) でも旧/新が一致する。ffmpeg の無い CI 用。
#[test]
fn golden_committed_fixtures_match_legacy() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/analyzer/testdata");
    for name in ["tone.mp3", "tone.flac", "tone.m4a", "tone.ogg"] {
        let f = check_file(name, &dir.join(name));
        assert!(
            f.key_camelot.is_some(),
            "{name}: スペクトル系まで通っていない"
        );
    }
}

/// 並列ランナー経由でも逐次の結果と同じ (スレッド間で状態を共有していない)。
#[test]
fn golden_parallel_runner_matches_sequential() {
    let dir = tempfile::tempdir().unwrap();
    let mut jobs = Vec::new();
    for i in 0..6 {
        let p = dir.path().join(format!("p{i}.wav"));
        write_wav(
            &p,
            44_100,
            2,
            Fmt::I16,
            8.0,
            100.0 + i as f64 * 9.0,
            180.0 + i as f64 * 20.0,
        );
        jobs.push(parallel::Job {
            path: p.to_string_lossy().to_string(),
            track_id: i,
            duration_ms: Some(8_000),
            sample_rate_hz: Some(44_100),
        });
    }
    let mut got: Vec<Option<Features>> = (0..jobs.len()).map(|_| None).collect();
    parallel::run_with(
        &jobs,
        4,
        |j| decode::decode_mono(&j.path).map(|(pcm, rate)| features::extract(pcm, rate)),
        |idx, r| got[idx] = Some(r.unwrap()),
    );
    for (i, j) in jobs.iter().enumerate() {
        let (pcm, rate) = legacy::decode_mono(&j.path).unwrap();
        let old = legacy::extract(&pcm, rate);
        assert_same_features(&format!("job {i}"), &old, got[i].as_ref().unwrap());
    }
}

/// 長尺 (既定 20 分、`CF_GOLDEN_MINUTES` で変更) でも一致する。重いので ignore。
#[test]
#[ignore]
fn golden_long_mix_matches_legacy() {
    let minutes: f64 = std::env::var("CF_GOLDEN_MINUTES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(20.0);
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("long.wav");
    write_wav(&p, 44_100, 2, Fmt::I16, minutes * 60.0, 126.0, 220.0);
    let f = check_file(&format!("long {minutes}min"), &p);
    eprintln!(
        "golden long {minutes}min: bpm={:?} key={:?}",
        f.bpm, f.key_camelot
    );
}

/// このプロセスの最大常駐メモリ (VmHWM, KiB)。Linux 以外は `None`。
fn peak_rss_kib() -> Option<u64> {
    let s = std::fs::read_to_string("/proc/self/status").ok()?;
    s.lines()
        .find(|l| l.starts_with("VmHWM:"))?
        .split_whitespace()
        .nth(1)?
        .parse()
        .ok()
}

/// 長尺 1 本の解析時間と最大 RSS を測る (`CF_BENCH_MODE=legacy|new`)。
/// WAV 生成は子プロセスに見立てて先に済ませ、解析前後の VmHWM を出す。
#[test]
#[ignore]
fn bench_long_mix_peak_memory() {
    let mode = std::env::var("CF_BENCH_MODE").unwrap_or_else(|_| "new".into());
    let minutes: f64 = std::env::var("CF_BENCH_MINUTES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(60.0);
    let path = match std::env::var("CF_BENCH_FILE") {
        Ok(p) => PathBuf::from(p),
        Err(_) => {
            let p = std::env::temp_dir().join(format!("cf_bench_{minutes}min.wav"));
            if !p.exists() {
                write_wav(&p, 44_100, 2, Fmt::I16, minutes * 60.0, 126.0, 220.0);
            }
            p
        }
    };
    let before = peak_rss_kib();
    let t = Instant::now();
    let p = path.to_str().unwrap();
    let f = if mode == "legacy" {
        let (pcm, rate) = legacy::decode_mono(p).unwrap();
        legacy::extract(&pcm, rate)
    } else {
        let (pcm, rate) = decode::decode_mono(p).unwrap();
        features::extract(pcm, rate)
    };
    let secs = t.elapsed().as_secs_f64();
    eprintln!(
        "BENCH long mode={mode} minutes={minutes} elapsed={secs:.2}s peak_rss_before={:?}KiB peak_rss={:?}KiB bpm={:?} key={:?}",
        before,
        peak_rss_kib(),
        f.bpm,
        f.key_camelot
    );
}

/// 複数曲の一括解析スループットを測る: 旧 (逐次) / 新 (逐次) / 新 (並列)。
/// `CF_BENCH_TRACKS` 曲 × `CF_BENCH_TRACK_SECS` 秒 (既定 24 曲 × 180 秒)。
#[test]
#[ignore]
fn bench_batch_throughput() {
    let n: usize = std::env::var("CF_BENCH_TRACKS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(24);
    let secs: f64 = std::env::var("CF_BENCH_TRACK_SECS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(180.0);
    let dir = tempfile::tempdir().unwrap();
    let mut jobs = Vec::new();
    for i in 0..n {
        let p = dir.path().join(format!("b{i}.wav"));
        write_wav(
            &p,
            44_100,
            2,
            Fmt::I16,
            secs,
            110.0 + i as f64,
            200.0 + i as f64 * 7.0,
        );
        let p = match ffmpeg_encode(&p, "mp3") {
            Some(mp3) => {
                let _ = std::fs::remove_file(&p);
                mp3
            }
            None => p,
        };
        jobs.push(parallel::Job {
            path: p.to_string_lossy().to_string(),
            track_id: i as i64,
            duration_ms: Some((secs * 1000.0) as i64),
            sample_rate_hz: Some(44_100),
        });
    }
    let ext = Path::new(&jobs[0].path)
        .extension()
        .unwrap()
        .to_string_lossy()
        .to_string();

    let t = Instant::now();
    for j in &jobs {
        let (pcm, rate) = legacy::decode_mono(&j.path).unwrap();
        let _ = legacy::extract(&pcm, rate);
    }
    let legacy_secs = t.elapsed().as_secs_f64();

    let new_run = |threads: usize| {
        let t = Instant::now();
        let mut ok = 0;
        parallel::run_with(
            &jobs,
            threads,
            |j| decode::decode_mono(&j.path).map(|(pcm, rate)| features::extract(pcm, rate)),
            |_, r| {
                r.unwrap();
                ok += 1;
            },
        );
        assert_eq!(ok, jobs.len());
        t.elapsed().as_secs_f64()
    };
    let new_seq = new_run(1);
    let threads = super::analysis_threads();
    let new_par = new_run(threads);
    let rate = |s: f64| n as f64 / s;
    eprintln!(
        "BENCH batch {n} x {secs}s {ext}: legacy(seq)={legacy_secs:.2}s ({:.2} tracks/s) new(seq)={new_seq:.2}s ({:.2} tracks/s) new(par,{threads} threads)={new_par:.2}s ({:.2} tracks/s) cpus={:?}",
        rate(legacy_secs),
        rate(new_seq),
        rate(new_par),
        std::thread::available_parallelism().map(|n| n.get())
    );
}

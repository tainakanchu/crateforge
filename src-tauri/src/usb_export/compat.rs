//! 「古い機種」向け書き出しの事前見積もり (純粋関数。ファイルは開かない)。
//!
//! rbxport (rbl-audio `compatibility::inspect`) が互換変換 (`options.convert`) の対象にするかを、
//! DB に入っている技術メタデータ (コーデック・サンプルレート・ビット深度・チャンネル数) と
//! 拡張子だけで推定する。rbxport の判定:
//! - `.mp3` (MP3): 変換しない (レートは問わない)。
//! - `.wav`: 整数 PCM 16 / 24 bit なら変換しない (レートは問わない)。
//! - `.aif` / `.aiff`: 整数 PCM 16 / 24 bit かつ 44.1 / 48 kHz なら変換しない。
//! - いずれもモノラル / ステレオのみ。それ以外 (FLAC・m4a (AAC / ALAC)・Ogg など) は変換する。
//!
//! 分からない値は「変換しない」側に倒す (拡張子が上の 3 つなら変換しない見込み)。
//! 変換後は AIFF・ステレオで、44.1 / 48 kHz はそのまま、48 kHz 超は 48 kHz、それ以外は
//! 44.1 kHz。17 bit 以上は 24 bit、それ以外は 16 bit。

use serde::Serialize;

/// 変換の見込み (`BuildReport.conversion`。古い機種のときだけ)。
#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ConversionEstimate {
    /// AIFF に変換される見込みの曲 (ファイルが見つかった曲だけ。同じファイルは 1 曲)。
    pub tracks: usize,
    /// 変換で増える見込みのバイト数 (変換後のサイズ − 元のサイズの合計。0 未満は 0)。
    /// 長さ / サイズが分からない曲は含めない。
    pub added_bytes: u64,
}

/// 推定に使う曲の情報。
#[derive(Debug, Clone, Copy, Default)]
pub struct AudioFacts<'a> {
    pub path: &'a str,
    pub codec: Option<&'a str>,
    pub sample_rate_hz: Option<i64>,
    pub bit_depth: Option<i64>,
    pub channels: Option<i64>,
    pub duration_ms: Option<i64>,
    pub file_size: Option<u64>,
}

fn extension(path: &str) -> String {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => ext.to_ascii_lowercase(),
        _ => String::new(),
    }
}

fn codec_is(codec: Option<&str>, expected: &[&str]) -> bool {
    codec.is_none_or(|c| expected.iter().any(|e| c.eq_ignore_ascii_case(e)))
}

/// rbxport が AIFF に変換する見込みか。
pub fn needs_conversion(f: &AudioFacts<'_>) -> bool {
    let channels_ok = f.channels.is_none_or(|c| matches!(c, 1 | 2));
    let pcm_bits_ok = f.bit_depth.is_none_or(|b| matches!(b, 16 | 24));
    let compatible = match extension(f.path).as_str() {
        "mp3" => codec_is(f.codec, &["MP3"]),
        "wav" => codec_is(f.codec, &["WAV"]) && pcm_bits_ok,
        "aif" | "aiff" => {
            codec_is(f.codec, &["AIFF"])
                && pcm_bits_ok
                && f.sample_rate_hz
                    .is_none_or(|r| matches!(r, 44_100 | 48_000))
        }
        _ => false,
    };
    !(compatible && channels_ok)
}

/// 変換後の AIFF のおおよそのサイズ (長さが分からなければ None)。
pub fn converted_size(f: &AudioFacts<'_>) -> Option<u64> {
    let ms = f.duration_ms.filter(|ms| *ms > 0)? as u64;
    let rate: u64 = match f.sample_rate_hz {
        Some(r @ (44_100 | 48_000)) => r as u64,
        Some(r) if r > 48_000 => 48_000,
        _ => 44_100,
    };
    let bytes_per_sample: u64 = if f.bit_depth.is_some_and(|b| b > 16) {
        3
    } else {
        2
    };
    Some(ms * rate / 1000 * 2 * bytes_per_sample)
}

/// 曲ごとの見込みを積み上げる。
#[derive(Debug, Default)]
pub struct ConversionTally {
    tracks: usize,
    added: i128,
}

impl ConversionTally {
    pub fn add(&mut self, f: &AudioFacts<'_>) {
        if !needs_conversion(f) {
            return;
        }
        self.tracks += 1;
        if let (Some(out), Some(src)) = (converted_size(f), f.file_size) {
            self.added += i128::from(out) - i128::from(src);
        }
    }

    pub fn finish(self) -> ConversionEstimate {
        ConversionEstimate {
            tracks: self.tracks,
            added_bytes: u64::try_from(self.added.max(0)).unwrap_or(u64::MAX),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts<'a>(path: &'a str, codec: Option<&'a str>) -> AudioFacts<'a> {
        AudioFacts {
            path,
            codec,
            ..Default::default()
        }
    }

    // covers: usbExport.olderPlayersConvertAndPlanNotes
    #[test]
    fn classifies_like_rbxport() {
        // 変換しない: MP3、整数 PCM の WAV (レート不問)、44.1/48 kHz の AIFF。
        assert!(!needs_conversion(&facts("/m/a.mp3", Some("MP3"))));
        let wav96 = AudioFacts {
            sample_rate_hz: Some(96_000),
            bit_depth: Some(24),
            ..facts("/m/a.WAV", Some("WAV"))
        };
        assert!(!needs_conversion(&wav96));
        let aiff48 = AudioFacts {
            sample_rate_hz: Some(48_000),
            bit_depth: Some(16),
            channels: Some(2),
            ..facts("/m/a.aif", Some("AIFF"))
        };
        assert!(!needs_conversion(&aiff48));
        // 変換する: FLAC、m4a (AAC / ALAC)、96 kHz の AIFF、32 bit (float) の WAV、5.1ch、Ogg。
        assert!(needs_conversion(&facts("/m/a.flac", Some("FLAC"))));
        assert!(needs_conversion(&facts("/m/a.m4a", Some("ALAC"))));
        assert!(needs_conversion(&facts("/m/a.m4a", Some("AAC"))));
        assert!(needs_conversion(&facts("/m/a.ogg", None)));
        assert!(needs_conversion(&AudioFacts {
            sample_rate_hz: Some(96_000),
            ..aiff48
        }));
        assert!(needs_conversion(&AudioFacts {
            bit_depth: Some(32),
            ..wav96
        }));
        assert!(needs_conversion(&AudioFacts {
            channels: Some(6),
            ..aiff48
        }));
        // 拡張子とコーデックが食い違う (中身が AAC の .mp3 など) は変換する。
        assert!(needs_conversion(&facts("/m/a.mp3", Some("AAC"))));
        // 分からない値は変換しない側 (拡張子だけで判断)。
        assert!(!needs_conversion(&facts("C:\\m\\a.aiff", None)));
        assert!(needs_conversion(&facts("/m/noext", None)));
    }

    // covers: usbExport.olderPlayersConvertAndPlanNotes
    #[test]
    fn estimates_added_size() {
        // 60 秒・44.1 kHz・16 bit → 60 × 44100 × 2ch × 2 = 10,584,000 バイト。
        let flac = AudioFacts {
            sample_rate_hz: Some(44_100),
            bit_depth: Some(16),
            duration_ms: Some(60_000),
            file_size: Some(4_000_000),
            ..facts("/m/a.flac", Some("FLAC"))
        };
        assert_eq!(converted_size(&flac), Some(10_584_000));
        // 96 kHz / 24 bit → 48 kHz / 24 bit。
        let hi = AudioFacts {
            sample_rate_hz: Some(96_000),
            bit_depth: Some(24),
            ..flac
        };
        assert_eq!(converted_size(&hi), Some(60 * 48_000 * 2 * 3));
        // 長さ不明は None。
        assert_eq!(
            converted_size(&AudioFacts {
                duration_ms: None,
                ..flac
            }),
            None
        );

        let mut t = ConversionTally::default();
        t.add(&flac);
        t.add(&facts("/m/b.mp3", Some("MP3"))); // 数えない
        t.add(&facts("/m/c.m4a", Some("AAC"))); // 数えるがサイズ不明
        assert_eq!(
            t.finish(),
            ConversionEstimate {
                tracks: 2,
                added_bytes: 10_584_000 - 4_000_000,
            }
        );
    }
}
